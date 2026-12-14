//! What the fuzz targets check, which unit tests check too: the promises a Type 1
//! program's scan, a glyph's or a font's name, text written in a standard 14 font, a
//! font's reading, its program's included, and the strings content shows make, on any
//! input; and, with `embed`, those a TrueType or CFF-outline OpenType program opened for
//! embedding and the font written of it make. It's compiled only for tests and under
//! cargo-fuzz's `--cfg fuzzing`.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use pdf_content_streams::{Concat, ResCx};
use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::object::Stream;
use pdf_objects::parse::Parser;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Rules, Streams, Unreadable, Why, dict};

use crate::fixture::draw_programs;
use crate::fixture::{
    OpenType, cff_program, cid_cff_program, composite_bomb_program, composite_of_program,
    doubled_sign_type1_program, heavy_cff_program, key_programs, loca_past_end_program,
    long_cff_program, moving_cff_program, opentype_cid_program, opentype_program,
    rolling_type1_program, truetype_program, type1_accents_program, type1_integers_program,
    type1_lookups_program, type1_program,
};
use crate::limits::Caps;
#[cfg(feature = "programs")]
use crate::limits::OUTLINE_COMMANDS;
use crate::predefined::{Collection, scheme};
#[cfg(feature = "programs")]
use crate::program::CidGlyphs;
#[cfg(feature = "programs")]
use crate::program::Face;
#[cfg(feature = "programs")]
use crate::program::keys::{Name, Seen};
use crate::type1::{Refusal, scan};
use crate::{
    Encoding, Error, Fault, FaultKind, Font, Fonts, Shown, Std14, Unread, cp1252, glyph_text,
    name_code_point,
};
#[cfg(feature = "programs")]
use crate::{GlyphBox, OutlineOutcome, OutlineVerb};

/// How many of an input's words are read as names, as a run of the target
/// shouldn't take the square of its input.
const NAMES: usize = 64;

/// How many of an input's bytes are read as codes: there are only 256 of them, so
/// more finds nothing more.
const CODES: usize = 4;

/// `data` as a Type 1 program: what's held no more than what's given; and a budget's
/// work refuses a program and never reads it otherwise, by the scan alone, never
/// read-fonts, whose work under more is what the work bounds. A program read within
/// some work is read the same within more, and charged the same, one malformed within
/// some is malformed within more, charged the same, and one past some work is past all
/// less, all of it charged: the scan's fuel says when it stops, never what it reads.
pub fn type1(data: &[u8]) {
    let read = scan(data, &mut Budget::default());
    if let Some(charstrings) = &read {
        assert!(charstrings.contains_key(&b".notdef"[..]));
        let held: usize = charstrings.values().flatten().map(Vec::len).sum();
        // The one `.notdef` a program may have made up for it is 5 bytes.
        assert!(held <= data.len() + 5, "{held} of {}", data.len());
    }
    // From the most work to none, each what the scan comes to and what it charged.
    let work = Bounds::DEFAULT.work;
    let works = [2 * work, work, 4, 1, 0];
    let scanned = works.map(|work| {
        let mut budget = Bounds::DEFAULT.with_work(work).budget();
        let read = crate::type1::read(data, &mut budget).map(|scanned| scanned.charstrings);
        if read == Err(Refusal::Capped) {
            assert_eq!(budget.work_remaining(), 0);
        }
        assert_eq!(budget.memory_used(), 0);
        (read, budget.work_used())
    });
    assert_eq!(scanned[1].0.as_ref().ok(), read.as_ref());
    for (i, smaller) in scanned.iter().enumerate() {
        for larger in &scanned[..i] {
            match smaller.0 {
                Ok(_) | Err(Refusal::Malformed) => assert_eq!(larger, smaller),
                Err(Refusal::Capped) => {}
                Err(Refusal::Budget(_)) => panic!("a Type 1 scan holds no memory"),
            }
            if larger.0 == Err(Refusal::Capped) {
                assert_eq!(smaller.0, larger.0);
            }
        }
    }
}

/// `data`'s words, and the whole of it, each as a glyph's name and a font's, and
/// its bytes as codes: never a panic, each reading what it says.
pub fn names(data: &[u8]) {
    let words = data.split(|c| c.is_ascii_whitespace()).take(NAMES);
    for name in words.chain([data]) {
        a_name(name);
    }
    for &code in data.iter().take(CODES) {
        codes(code);
    }
}

fn a_name(name: &[u8]) {
    if let Some((point, period)) = name_code_point(name) {
        assert!(point <= 0xFF_FFFF, "{point:#x}");
        assert!(!period || name.contains(&b'.'));
    }
    if let Ok(text) = std::str::from_utf8(name) {
        for dingbats in [false, true] {
            let read = glyph_text(text, dingbats);
            assert!(read.as_ref().is_none_or(|t| !t.is_empty()));
            // What follows a period is passed over.
            let before = text.split('.').next().unwrap_or_default();
            assert_eq!(glyph_text(before, dingbats), read);
        }
    }
    if let Some(font) = Std14::named(name) {
        // In any case, and after a subset's tag, where it hasn't one.
        assert_eq!(Std14::named(&name.to_ascii_lowercase()), Some(font));
        if !name.contains(&b'+') {
            let tagged = [&b"ABCDEF+"[..], name].concat();
            assert_eq!(Std14::named(&tagged), Some(font));
        }
    }
    if Encoding::named(name).is_some() {
        assert!(name.ends_with(b"Encoding"));
    }
    if let Some(read) = scheme(name) {
        // A code's first byte, any, says one or two.
        let _ = read.split.leads(name.first().copied().unwrap_or(0));
    }
    let _ = Collection::ordered(name);
    #[cfg(feature = "predefined-cmaps")]
    if let Some(cmap) = crate::predefined::bundled(name) {
        let _ = cmap.metadata();
    }
    // The bundle's names, had in every build, are what it has; and a CMap the build
    // hasn't is the build's only where the bundle has it and the build is without it.
    let bundles = crate::predefined::bundles(name);
    #[cfg(feature = "predefined-cmaps")]
    assert_eq!(crate::predefined::bundled(name).is_some(), bundles);
    if crate::predefined::missing(name) == Fault::PredefinedNotBuilt {
        assert!(bundles && !cfg!(feature = "predefined-cmaps"));
    }
}

/// A code in every encoding: its text is its glyph's, or Windows-1252's where that
/// has one.
fn codes(code: u8) {
    use Encoding::{MacRoman, Standard, Symbol, WinAnsi, ZapfDingbats};
    for encoding in [Standard, WinAnsi, MacRoman, Symbol, ZapfDingbats] {
        let (glyph, text) = (encoding.glyph(code), encoding.text(code));
        if encoding == WinAnsi {
            let glyph_s = glyph.and_then(|name| glyph_text(name, false));
            assert_eq!(text, cp1252(code).map(String::from).or(glyph_s));
        } else {
            assert_eq!(glyph.is_none(), text.is_none(), "{encoding:?} {code:#x}");
        }
    }
}

/// How many of an input's bytes are written as text in each standard 14 font: past
/// what an encoding has, more finds nothing more.
const TEXT: usize = 512;

/// `data` as text written in each standard 14 font ([`Std14::codes`]): its bytes as
/// UTF-8, as Latin-1, and each as the text its code is in the font's encoding. The
/// codes read back as the text in the font its dictionary is ([`Std14::dict`]), one a
/// character; or the first character with no code is refused where it is, and what's
/// before it is written and reads back.
pub fn written(data: &[u8]) {
    static READ: OnceLock<Vec<Font>> = OnceLock::new();
    let read = READ.get_or_init(|| {
        let read = |font: Std14| {
            let (dict, none) = (font.dict(), crate::fonts::NoObjects);
            let mut nothing = Bounds::DEFAULT.with_memory(0).with_work(0).budget();
            let read = Font::read(none, &dict, Rules::Pdfium, &mut nothing, &mut ());
            read.expect("a font by name alone has no stream to decompress")
        };
        Std14::ALL.map(read).into()
    });
    let data = &data[..data.len().min(TEXT)];
    let utf8 = String::from_utf8_lossy(data);
    let latin1: String = data.iter().copied().map(char::from).collect();
    for (font, read) in Std14::ALL.into_iter().zip(read) {
        let encoding = font.written_in();
        let own = data.iter().filter_map(|&code| encoding.text(code));
        let own: String = own.collect();
        for text in [&utf8[..], &latin1, &own] {
            let codes = match font.codes(text) {
                Ok(codes) => codes,
                Err(refused) => {
                    assert_eq!(refused.font, font);
                    let at = &text[refused.at..];
                    assert_eq!(at.chars().next(), Some(refused.character));
                    assert_eq!(encoding.code(refused.character), None);
                    let before = &text[..refused.at];
                    let codes = font.codes(before).expect("what's before it is drawn");
                    assert_eq!(read.text(&codes).as_deref(), Some(before), "{font:?}");
                    continue;
                }
            };
            assert_eq!(codes.len(), text.chars().count(), "one a character");
            assert_eq!(read.text(&codes).as_deref(), Some(text), "{font:?}");
        }
    }
}

/// What splits a font's input into its parts ([`fonts`]).
pub const FONT_PART: &[u8] = b"\n%%font\n";

/// How many numbers of a file are read as fonts, from what [`over`] is given, as a
/// run of the target shouldn't take the square of its input.
const NUMBERS: usize = 32;

/// How many values of a part are read as objects, past its first.
const VALUES: usize = 16;

/// What a font is read within here: enough for what an input may hold, and little
/// enough for a run to try many.
const BUDGET: Bounds = Bounds::DEFAULT.with_memory(1 << 20);

/// The small bounds the checks read under, so that reading stops early: a
/// font's streams past a KiB, its CMaps and CharProcs lexed, a Type 1 program
/// scanned, a CFF one's keys read and forms drawn within little work, and what
/// a reading keeps within the memory each check gives.
const SMALL: Bounds = Bounds::DEFAULT.with_stream_bytes(1 << 10).with_work(8);

/// `data` split at each [`FONT_PART`], into six parts at most.
fn font_parts(data: &[u8]) -> Vec<&[u8]> {
    let mut parts = Vec::new();
    let mut rest = data;
    while parts.len() < 5 {
        let at = rest.windows(FONT_PART.len()).position(|w| w == FONT_PART);
        let Some(at) = at else {
            break;
        };
        parts.push(&rest[..at]);
        rest = &rest[at + FONT_PART.len()..];
    }
    parts.push(rest);
    parts
}

/// The values of `part`, read by pdf-objects' parser, the first as `first` and those
/// after it each from `rest` on; a value that doesn't read ends them.
fn values(part: &[u8], first: u32, rest: u32, objects: &mut BTreeMap<ObjectId, Object>) {
    let mut parser = Parser::at(part, 0);
    for i in 0..=VALUES as u32 {
        let Ok(value) = parser.value(&mut ()) else {
            return;
        };
        let n = if i == 0 { first } else { rest + i };
        objects.insert(ObjectId::new(n, 0), value);
    }
}

/// `data`'s parts as a file's objects, each where it's there: its font dictionary, 1,
/// and its descendant's, 2, each with values after it, from 10 and from 30, for
/// either to refer to; a `/ToUnicode`, 3; a CMap or a CharProc, 4, which uses 6 by
/// its `/UseCMap`; a program, 5; and a CMap or a `/CIDToGIDMap`, 6. A
/// reference at 9 to the font.
fn objects_of(data: &[u8]) -> BTreeMap<ObjectId, Object> {
    let parts = font_parts(data);
    let mut objects = BTreeMap::new();
    let part = |i: usize| parts.get(i).copied().unwrap_or_default();
    values(part(0), 1, 10, &mut objects);
    values(part(1), 2, 30, &mut objects);
    let mut stream = |n: u32, dict: Dict, part: &[u8]| {
        objects.insert(ObjectId::new(n, 0), Stream::new(dict, part.to_vec()).into());
    };
    stream(3, dict! {}, part(2));
    stream(4, dict! { "UseCMap" => Object::reference(6) }, part(3));
    stream(5, dict! {}, part(4));
    stream(6, dict! {}, part(5));
    objects.insert(ObjectId::new(9, 0), Object::reference(1));
    objects
}

/// A file's objects in a map.
#[derive(Clone, Copy)]
struct Map<'m>(&'m BTreeMap<ObjectId, Object>);

impl<'m> Resolve<'m> for Map<'m> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'m Object>, Unreadable> {
        Ok(self.0.get(&id))
    }
}

impl Streams for Map<'_> {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        let Some(stream) = self.0.get(&id).and_then(Object::as_stream) else {
            return Err(Unreadable::new(id, Why::Damaged, "no such stream"));
        };
        let data = stream.data.bytes().unwrap_or_default();
        match data.len() > limit {
            true => Err(Unreadable::new(id, Why::Limit, "past the limit")),
            false => Ok(Cow::Borrowed(data)),
        }
    }
}

/// Objects and streams that count what they're asked: one, for each object and each
/// stream.
#[derive(Clone, Copy)]
struct Counting<'c, O> {
    objects: O,
    asked: &'c Cell<usize>,
}

impl<'o, O: Resolve<'o>> Resolve<'o> for Counting<'_, O> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        self.asked.set(self.asked.get() + 1);
        self.objects.resolve(id)
    }
}

impl<O: Streams> Streams for Counting<'_, O> {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        self.asked.set(self.asked.get() + 1);
        self.objects.decoded(id, limit)
    }
}

/// Objects and streams that fail for `why`: the first object asked, or the first
/// stream, and whether they did.
#[derive(Clone, Copy)]
struct FailingFirst<'c, O> {
    objects: O,
    why: Why,
    streams: bool,
    failed: &'c Cell<bool>,
}

impl<O> FailingFirst<'_, O> {
    fn fails(&self, id: ObjectId) -> Option<Unreadable> {
        (!self.failed.replace(true)).then(|| Unreadable::new(id, self.why, "made to fail"))
    }
}

impl<'o, O: Resolve<'o>> Resolve<'o> for FailingFirst<'_, O> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        if !self.streams
            && let Some(unreadable) = self.fails(id)
        {
            return Err(unreadable);
        }
        self.objects.resolve(id)
    }
}

impl<O: Streams> Streams for FailingFirst<'_, O> {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        if self.streams
            && let Some(unreadable) = self.fails(id)
        {
            return Err(unreadable);
        }
        self.objects.decoded(id, limit)
    }
}

/// Streams that give more than they're asked for, and what asked.
#[derive(Clone, Copy)]
struct Overgiving<'c, O> {
    objects: O,
    asked: &'c Cell<bool>,
}

impl<'o, O: Resolve<'o>> Resolve<'o> for Overgiving<'_, O> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        self.objects.resolve(id)
    }
}

impl<O> Streams for Overgiving<'_, O> {
    fn decoded(&self, _: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        self.asked.set(true);
        Ok(Cow::Owned(vec![0; limit + 1]))
    }
}

/// What a font's accessors say of every code of a byte, a sample of those of more, and
/// a short string, each holding what it promises of the others.
pub(crate) fn digest(font: &Font) -> String {
    const SAMPLE: [u32; 8] = [
        0x100,
        0x4141,
        0x8140,
        0x8200,
        0xffff,
        0x10000,
        0xd800_0000,
        u32::MAX,
    ];
    let s = b"\x00\x41 \x81\x41\xa0\xff\x81";
    let extent = font.extent();
    assert!(extent >= 0.0, "{extent}");
    let by_code = |code: u32| {
        let width = font.width(code);
        assert!(width.is_nan() || width.abs() <= extent, "{width} {extent}");
        if code > 255 {
            assert!(!font.width_guessed(code));
        }
        let char_box = font.char_box(code);
        if let Some(r) = char_box {
            for side in [r.x0, r.y0, r.x1, r.y1] {
                assert!(side.is_nan() || side.abs() <= extent, "{side} {extent}");
            }
        }
        // None says what no program read, or what a program's boxes aren't known to be
        // PDFium's: what's past a CIDFont's map draws nothing, whatever its program.
        if !font.outlined() || font.approx().boxes && font.byte_widths().is_some() {
            assert_eq!(char_box, None);
        }
        format!(
            "{:?} {width:?} {:?} {:?} {char_box:?} {:?} {:?} {:?} {:?}\n",
            font.cid(code),
            font.width_guessed(code),
            font.vertical(code),
            font.glyph_box(code),
            font.code_text(code),
            font.word_spaced(code, 1),
            font.word_spaced(code, 2),
        )
    };
    let mut out: String = (0..=255).chain(SAMPLE).map(by_code).collect();
    if let Some(widths) = font.byte_widths() {
        for (code, width) in widths.iter().enumerate() {
            assert_eq!(width.to_bits(), font.width(code as u32).to_bits());
        }
    }
    let mut at = 0;
    let mut split = Vec::new();
    let (fewest, most) = font.codes(s).size_hint();
    for (range, code) in font.codes(s) {
        assert_eq!(range.start, at);
        assert!(range.end > at && range.end <= s.len(), "{range:?}");
        assert!(range.len() <= 4, "{range:?}");
        at = range.end;
        out.push_str(&by_code(code));
        split.push((range, code));
    }
    assert_eq!(at, s.len());
    // Its hint holds how many codes there are.
    assert!(fewest <= split.len() && most.is_some_and(|most| split.len() <= most));
    assert_eq!(
        font.width_guessed_in(s),
        font.codes(s).any(|(_, code)| font.width_guessed(code))
    );
    assert_eq!(font.is_vertical(), font.vertical(0x41).is_some());
    let read = font.program() == crate::FontProgram::Read;
    assert!(read || !font.outlined());
    assert!(cfg!(feature = "programs") || font.program() == crate::FontProgram::None);
    // Showing what's drawn already costs what its first charge says, and nothing after.
    let mut none = Bounds::DEFAULT.with_memory(0).budget();
    let (mut all, mut most) = (Budget::unlimited(), Budget::unlimited());
    assert_eq!(font.charge_outlines(s, |_| false, &mut none), Ok(()));
    assert_eq!(font.charge_outlines(s, |_| true, &mut all), Ok(()));
    let mut seen = std::collections::HashSet::new();
    assert_eq!(
        font.charge_outlines(s, |glyph| seen.insert(glyph), &mut most),
        Ok(())
    );
    let (all, most) = (all.memory_used(), most.memory_used());
    assert!(none.memory_used() == 0 && most <= all && (font.outlined() || all == 0));
    let more = format!(
        "{} {:?} {:?} {:?} {extent:?} {:?} {:?} {:?} {:?} {:?} {}\n",
        font.loaded(),
        font.kind(),
        font.approx(),
        font.metrics(),
        font.cost(),
        split,
        font.text(s),
        font.program(),
        font.outlined(),
        all,
    );
    out.push_str(&more);
    out
}

/// Whether `data` is a Type 1 program as FreeType tells one apart: its header, bare or
/// in a PFB's first segment.
fn type1_by_its_bytes(data: &[u8]) -> bool {
    let header = |d: &[u8]| d.starts_with(b"%!PS-AdobeFont") || d.starts_with(b"%!FontType");
    header(data) || data.starts_with(&[0x80, 0x01]) && data.get(6..).is_some_and(header)
}

/// Whether `data` may be a CFF program as FreeType tells one apart: a bare CFF's major
/// version, 1, or an OpenType font's tag, `OTTO`, alone or first in a collection.
fn cff_by_its_bytes(data: &[u8]) -> bool {
    data.first() == Some(&1) || data.starts_with(b"OTTO") || data.starts_with(b"ttcf")
}

/// What was read, as what can be held the same: a font's digest and its id, or why it
/// wasn't.
fn said(read: &Result<Font, Error>) -> Result<String, Error> {
    match read {
        Ok(font) => Ok(digest(font)),
        Err(error) => Err(error.clone()),
    }
}

/// `font` read over `objects`, every promise of a reading held: it never panics; the
/// budget never falls, and what's charged to its memory is the font's cost, or nothing
/// where it fails; a sink changes nothing; `Fonts` read it the same, twice, charged
/// alike; a font `Fonts::get` kept is read once more for a sink that wants its faults
/// (`Fonts::get_with`), and never again, and tells what a reading tells at each use,
/// each use charged what reading it cost whatever the sink, and a budget short of a use
/// fails alike, reading and telling nothing; smaller caps and a smaller budget do no
/// more work; a `Streams` that gives more than it's asked runs the budget out; and it
/// fails only for what was made to fail, as it was made to, telling nothing after it.
/// `by_number` is what refers to it, where the file has one. Whether it read.
fn a_font<'o, O>(
    objects: O,
    font: &'o Object,
    by_number: Option<&'o Object>,
    failing_is_all: bool,
) -> bool
where
    O: Resolve<'o> + Streams + Copy,
{
    let Some(dict) = font.as_dict() else {
        return false;
    };
    by_iso(objects, dict, failing_is_all);
    let asked = Cell::new(0);
    let counting = Counting {
        objects,
        asked: &asked,
    };
    let mut budget = BUDGET.budget();
    let read = Font::read(counting, dict, Rules::Pdfium, &mut budget, &mut ());
    let work = asked.get();
    match &read {
        Ok(read) => assert_eq!(budget.memory_used(), read.cost()),
        Err(_) => assert_eq!(spent(&budget), (0, 0)),
    }
    if failing_is_all {
        // These objects and streams don't fail, so only the budget can stop it.
        assert!(matches!(&read, Ok(_) | Err(Error::Budget(_))), "{read:?}");
    }
    let first = said(&read);

    // The same with a sink: what's read, what it costs and what's looked up.
    asked.set(0);
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let mut kept = BUDGET.budget();
    let with_sink = Font::read(counting, dict, Rules::Pdfium, &mut kept, &mut told);
    assert_eq!(said(&with_sink), first);
    assert_eq!((spent(&kept), asked.get()), (spent(&budget), work));
    // PDFium's rules go into no chain far enough to meet a loop.
    let looped = |(_, fault): &(Place, Fault)| matches!(fault, Fault::ReferenceLoop { .. });
    assert!(!told.iter().any(looped), "{told:?}");
    // Each says something, and is of a kind the list has, named as the variant its
    // `Debug` begins with.
    for (_, fault) in &told {
        assert!(!fault.to_string().is_empty());
        let kind = fault.kind();
        assert!(FaultKind::ALL.contains(&kind), "{fault:?}: {kind:?}");
        let (said, variant) = (format!("{fault:?}"), format!("{kind:?}"));
        assert!(said.starts_with(&variant), "{said}: {variant}");
    }
    // A predefined CMap the build hasn't, never in a build that has the bundle, and the
    // codes it would have read guessed.
    let not_built = told.iter().any(|(_, f)| *f == Fault::PredefinedNotBuilt);
    assert!(!not_built || !cfg!(feature = "predefined-cmaps"));
    if not_built && let Ok(font) = &with_sink {
        assert!(font.approx().codes);
    }
    // A program refused for a cap is a Type 1 program, whose scan alone has one that
    // refuses it, or a CFF one, bare or in an OpenType font, whose keys' reading does,
    // and it's what the font says of its program.
    let mut capped = false;
    for (place, _) in told.iter().filter(|(_, f)| *f == Fault::ProgramCapped) {
        let data = place
            .object
            .and_then(|id| objects.decoded(id, BUDGET.memory).ok());
        assert!(
            data.is_some_and(|data| type1_by_its_bytes(&data) || cff_by_its_bytes(&data)),
            "{place:?}"
        );
        capped = true;
    }
    if let Ok(font) = &with_sink {
        assert_eq!(capped, font.program() == crate::FontProgram::Capped);
    }
    // A program read past a departure from its format is told so once, and is read.
    let departs = told.iter().filter(|(_, f)| *f == Fault::ProgramDeparture);
    let departs = departs.count();
    assert!(departs <= 1, "{departs}");
    if let Ok(font) = &with_sink
        && departs == 1
    {
        assert_eq!(font.program(), crate::FontProgram::Read);
    }

    // Written in the resources, read anew each time and charged each time; by number,
    // once, and charged each time.
    let fonts = Fonts::default();
    let (mut one, mut two) = (BUDGET.budget(), BUDGET.budget());
    let once = fonts.get(objects, font, &mut one);
    let twice = fonts.get(objects, font, &mut two);
    assert_eq!(spent(&one), spent(&two));
    let digests = |got: &Result<Option<Arc<Font>>, Error>| match got {
        Ok(font) => Ok(font.as_deref().map(digest)),
        Err(error) => Err(error.clone()),
    };
    assert_eq!(digests(&once), digests(&twice));
    if let Some(by_number) = by_number {
        let (mut one, mut two) = (BUDGET.budget(), BUDGET.budget());
        let once = fonts.get(objects, by_number, &mut one);
        let twice = fonts.get(objects, by_number, &mut two);
        assert_eq!(spent(&one), spent(&two));
        if let (Ok(Some(once)), Ok(Some(twice))) = (&once, &twice) {
            assert!(Arc::ptr_eq(once, twice));
        }
        assert_eq!(digests(&once).is_ok(), digests(&twice).is_ok());

        // Kept by `get`, without its faults, it's read once more for a sink that wants
        // them, which is told what a reading tells; and after, without a read. Each use
        // is charged what reading it cost, whatever the sink, as one for `()` is.
        let fonts = Fonts::default();
        asked.set(0);
        let first = fonts.get(counting, by_number, &mut BUDGET.budget());
        let once = asked.get();
        // Short of what a use costs, of memory or of work, a sink that wants faults runs
        // out where `()` does, the same, reading and telling nothing.
        if let Ok(Some(first)) = &first
            && !first.cut()
        {
            let shorts = [
                first.cost().checked_sub(1).map(|n| BUDGET.with_memory(n)),
                first.work().checked_sub(1).map(|n| BUDGET.with_work(n)),
            ];
            for short in shorts.into_iter().flatten() {
                let (mut quiet, mut loud) = (short.budget(), short.budget());
                let mut told_short = Vec::new();
                let used = fonts.get(counting, by_number, &mut quiet);
                let wanted = fonts.get_with(counting, by_number, &mut loud, &mut told_short);
                assert!(matches!(&used, Err(Error::Budget(_))), "{used:?}");
                assert_eq!(used.as_ref().err(), wanted.as_ref().err());
                assert!(told_short.is_empty());
                assert_eq!(spent(&loud), (0, 0));
            }
            assert_eq!(asked.get(), once, "nothing read short of a use");
        }
        let (mut one, mut two, mut three) = (BUDGET.budget(), BUDGET.budget(), BUDGET.budget());
        let (mut told_once, mut told_twice) = (Vec::new(), Vec::new());
        let wanted = fonts.get_with(counting, by_number, &mut one, &mut told_once);
        let again = asked.get();
        let kept = fonts.get_with(counting, by_number, &mut two, &mut told_twice);
        let used = fonts.get(counting, by_number, &mut three);
        if let (Ok(Some(first)), Ok(Some(wanted)), Ok(Some(kept))) = (&first, &wanted, &kept)
            && !first.cut()
        {
            assert_eq!(told_once, told);
            assert_eq!(told_twice, told);
            assert_eq!(again, 2 * once, "read once more");
            assert_eq!(asked.get(), again, "and no more");
            assert!(Arc::ptr_eq(first, wanted) && Arc::ptr_eq(first, kept));
            assert!(matches!(&used, Ok(Some(used)) if Arc::ptr_eq(first, used)));
            assert_eq!(spent(&one), spent(&two));
            assert_eq!(spent(&one), spent(&three));
            assert_eq!(spent(&one), (first.cost(), first.work()));
        }
    }

    // Smaller caps and a smaller budget: no more work, and a font or the budget run
    // out. A font cut short by it is never kept as whole.
    let small = Caps {
        cmaps: 1,
        ..Caps::DEFAULT
    };
    asked.set(0);
    let mut budget = SMALL.with_memory(16).budget();
    let under = Font::read_as(
        counting,
        dict,
        Rules::Pdfium,
        &small,
        &mut budget,
        &mut (),
        true,
    );
    assert!(asked.get() <= work, "{} past {work}", asked.get());
    if let Ok(under) = &under {
        digest(under);
    }
    if failing_is_all {
        assert!(matches!(&under, Ok(_) | Err(Error::Budget(_))), "{under:?}");
    }
    if let Some(by_number) = by_number {
        let fonts = Fonts::default();
        let mut little = SMALL.with_memory(BUDGET.memory).budget();
        let cut = fonts.get(objects, by_number, &mut little);
        let whole = fonts.get(objects, by_number, &mut BUDGET.budget());
        if let (Ok(Some(cut)), Ok(Some(whole))) = (&cut, &whole) {
            assert_eq!(Arc::ptr_eq(cut, whole), !cut.cut(), "kept only where whole");
        }
    }

    // Streams that give past what's asked.
    let gave = Cell::new(false);
    let overgiving = Overgiving {
        objects,
        asked: &gave,
    };
    let mut budget = BUDGET.budget();
    let over = Font::read(overgiving, dict, Rules::Pdfium, &mut budget, &mut ());
    if gave.get() && !matches!(&over, Err(Error::Unreadable(_))) {
        assert!(matches!(&over, Err(Error::Budget(_))), "{over:?}");
        assert_eq!(spent(&budget), (0, 0));
    }

    // Made to fail, each way: the first object asked, and the first stream; a stream
    // through a filter the reader doesn't decode, and an object in an object stream
    // through one, which a resolver says is `Why::Filter` too; and a stream a reader
    // holds no data of and has nothing to read from, which only a stream's data is, as
    // a resolver never says `Why::Detached`.
    let objects_fail = [
        Why::Damaged,
        Why::Bounds,
        Why::Capped,
        Why::Locked,
        Why::Source,
        Why::Filter,
    ]
    .map(|why| (why, false));
    let streams_fail = [
        Why::Damaged,
        Why::Limit,
        Why::Bounds,
        Why::Capped,
        Why::Locked,
        Why::Source,
        Why::Filter,
        Why::Detached,
    ];
    for (why, streams) in objects_fail
        .into_iter()
        .chain(streams_fail.map(|why| (why, true)))
    {
        let failed = Cell::new(false);
        let failing = FailingFirst {
            objects,
            why,
            streams,
            failed: &failed,
        };
        let mut budget = BUDGET.budget();
        let mut failing_told: Vec<(Place, Fault)> = Vec::new();
        let read = Font::read(failing, dict, Rules::Pdfium, &mut budget, &mut failing_told);
        if read.is_err() {
            assert_eq!(spent(&budget), (0, 0));
        }
        // A damaged object or stream reads as none, and so does a stream through a
        // filter the reader doesn't decode; an object through one is the reader's.
        let as_none = why == Why::Damaged || (streams && why == Why::Filter);
        // What fails is the whole answer: up to it the reading is the one that didn't
        // fail, and it tells nothing after it. Not so where it's read as none.
        if !as_none {
            assert!(
                told.starts_with(&failing_told),
                "{why:?}: {failing_told:?} against {told:?}"
            );
        }
        if failing_is_all {
            match &read {
                // What fails first is the first thing that's met.
                Err(Error::Unreadable(unreadable)) => {
                    assert_eq!(unreadable.why, why);
                    assert!(!as_none, "{why:?}, streams {streams}");
                    assert!(failed.get());
                }
                Err(_) => {}
                // A stream that's damaged, or through a filter the reader doesn't
                // decode, is read as none, and so is an object that's damaged.
                Ok(_) => assert!(!failed.get() || as_none, "{why:?}, streams {streams}"),
            }
            // A stream past the budget runs it out, and one past a cap of what gives
            // it, the reading's bounds or a constant, is the caller's to know, as an
            // object past one is.
            if streams && failed.get() {
                match why {
                    Why::Limit => assert!(matches!(&read, Err(Error::Budget(_))), "{read:?}"),
                    Why::Bounds | Why::Capped => assert!(
                        matches!(&read, Err(Error::Unreadable(u)) if u.why == why),
                        "{read:?}"
                    ),
                    _ => {}
                }
            }
        }
    }
    first.is_ok()
}

/// `dict` read over `objects` by ISO 32000-2's rules, the promises of either rules'
/// reading held: it never panics; what's charged to the budget's memory is the font's
/// cost, or nothing where it fails; a sink changes nothing, what's read, what it costs
/// or what's looked up; it fails only for the budget where nothing's made to fail, or
/// for a chain of references longer than is followed; and a reference to a reference
/// is never told, as ISO 32000-2's rules follow it (7.3.10).
fn by_iso<'o, O>(objects: O, dict: &'o Dict, failing_is_all: bool)
where
    O: Resolve<'o> + Streams + Copy,
{
    let asked = Cell::new(0);
    let counting = Counting {
        objects,
        asked: &asked,
    };
    let mut budget = BUDGET.budget();
    let read = Font::read(counting, dict, Rules::Iso, &mut budget, &mut ());
    let work = asked.get();
    match &read {
        Ok(read) => assert_eq!(budget.memory_used(), read.cost()),
        Err(_) => assert_eq!(spent(&budget), (0, 0)),
    }
    if failing_is_all {
        let capped = |e: &Error| matches!(e, Error::Unreadable(u) if u.why == Why::Capped);
        assert!(
            matches!(&read, Ok(_) | Err(Error::Budget(_))) || read.as_ref().is_err_and(capped),
            "{read:?}"
        );
    }
    asked.set(0);
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let mut kept = BUDGET.budget();
    let with_sink = Font::read(counting, dict, Rules::Iso, &mut kept, &mut told);
    assert_eq!(said(&with_sink), said(&read));
    assert_eq!((spent(&kept), asked.get()), (spent(&budget), work));
    assert!(!told.iter().any(|(_, f)| *f == Fault::Chained), "{told:?}");
}

/// `data` as a font's parts ([`FONT_PART`], [`objects_of`]): the font each makes, every
/// promise of a reading held ([`a_font`]), by PDFium's rules and ISO 32000-2's. Whether
/// it read.
pub fn fonts(data: &[u8]) -> bool {
    let objects = objects_of(data);
    let Some(font) = objects.get(&ObjectId::new(1, 0)) else {
        return false;
    };
    a_font(Map(&objects), font, objects.get(&ObjectId::new(9, 0)), true)
}

/// The objects of `ids` that are dictionaries with a `/Subtype`, read over `objects`, a
/// file's, every promise of a reading held but that it only fails as it's made to, as
/// a file's objects can say anything. How many read.
pub fn over<'o, O>(objects: O, ids: impl Iterator<Item = ObjectId>) -> usize
where
    O: Resolve<'o> + Streams + Copy,
{
    let mut fonts = 0;
    let mut tried = 0;
    for id in ids {
        let Ok(Some(object)) = objects.resolve(id) else {
            continue;
        };
        if !object.as_dict().is_some_and(|dict| dict.has(b"Subtype")) {
            continue;
        }
        fonts += usize::from(a_font(objects, object, None, false));
        tried += 1;
        if tried == NUMBERS {
            break;
        }
    }
    fonts
}

/// `data` as a page's content, drawn with the fonts its parts make ([`objects_of`]),
/// Helvetica, two forms, one of `data` too, which may draw itself, and one with no
/// resources of its own, and two graphics states, one picking a font by its name and
/// one by a reference, which PDFium reads as the stock Helvetica: what it shows
/// ([`shown`](crate::shown)), every promise held. It never panics. The budget never
/// falls. It's the same twice, the second time over the fonts the first read and kept,
/// and charged alike. Nothing fails to read for the caller's reason, as nothing is
/// made to, but a stream past the budget's `stream_bytes`. When the baseline walk
/// finishes without running its budget out, what's shown within a smaller budget is a
/// subsequence of what's shown within the default. How many strings it shows.
pub fn shown(data: &[u8]) -> usize {
    let mut objects = objects_of(data);
    let resources = Object::from(dict! {
        "Font" => dict! {
            "F1" => Object::reference(9), "F2" => Object::reference(1),
            "H" => dict! {
                "Subtype" => Object::name("Type1"), "BaseFont" => Object::name("Helvetica"),
            },
        },
        "XObject" => dict! { "X" => Object::reference(7), "Y" => Object::reference(8) },
        "ExtGState" => dict! {
            "G" => dict! { "Font" => vec![Object::name("F2"), Object::from(9)] },
            "R" => dict! { "Font" => vec![Object::reference(9), Object::from(9)] },
        },
    });
    let form = |resources: Option<&Object>, content: &[u8]| {
        let mut dict = dict! { "Subtype" => Object::name("Form") };
        if let Some(resources) = resources {
            dict.set("Resources", resources.clone());
        }
        Object::from(Stream::new(dict, content.to_vec()))
    };
    objects.insert(ObjectId::new(7, 0), form(Some(&resources), data));
    objects.insert(ObjectId::new(8, 0), form(None, b"(Y) Tj /F2 9 Tf (y) Tj"));
    let file = Map(&objects);
    let content = Concat::new(&[data]);
    let walk = |fonts: &Fonts, bounds: Bounds| {
        let mut budget = bounds.budget();
        let read = crate::shown(
            file,
            fonts,
            Some(&resources),
            &content,
            &ResCx::none(),
            &mut budget,
        );
        for unread in &read.unread {
            let failed = match unread {
                Unread::Form { error, .. }
                | Unread::Font { error, .. }
                | Unread::State { error, .. }
                | Unread::Strings { error, .. }
                | Unread::Steps { error, .. } => error,
                _ => continue,
            };
            let past = |u: &Unreadable| u.why == Why::Limit;
            assert!(
                matches!(failed, Error::Budget(_))
                    || matches!(failed, Error::Unreadable(u) if past(u)),
                "nothing was made to fail: {failed:?}"
            );
        }
        let _ = read.text();
        (said_of(&read), spent(&budget))
    };
    let fonts = Fonts::default();
    let (read, used) = walk(&fonts, SHOWN_BUDGET);
    assert_eq!(walk(&fonts, SHOWN_BUDGET), (read.clone(), used));
    assert_eq!(walk(&Fonts::default(), SHOWN_BUDGET), (read.clone(), used));
    let fewer = [
        walk(&fonts, SMALL.with_memory(SHOWN_BUDGET.memory)).0,
        walk(&fonts, SHOWN_BUDGET.with_memory(used.0 / 2)).0,
    ];
    // Subsequence monotonicity (`within(&fewer, &read)`) holds when the baseline walk did
    // not run out its budget. If `read` ran it out while descending an earlier branch,
    // stopping that branch earlier within less work (or skipping a larger form within
    // half the memory) leaves budget for a later sibling branch that `read` never
    // entered.
    let read_hit_shared_cap = read.1.iter().any(|u| {
        matches!(
            u,
            Unread::Many { .. }
                | Unread::Form { .. }
                | Unread::Font { .. }
                | Unread::State { .. }
                | Unread::Strings { .. }
                | Unread::Steps { .. }
        )
    });
    if !read_hit_shared_cap {
        for fewer in fewer {
            assert!(
                within(&fewer.0, &read.0),
                "{} of {}",
                fewer.0.len(),
                read.0.len()
            );
        }
    }
    read.0.len()
}

/// What content is read within here ([`shown`]): a form drawn within itself twice is
/// drawn until this memory is spent on what it shows, or this work on its draws where
/// it shows nothing, which a run spends in a few milliseconds.
const SHOWN_BUDGET: Bounds = Bounds::DEFAULT.with_memory(1 << 16).with_work(1 << 16);

/// What's been spent of `budget`: its memory and its work.
fn spent(budget: &Budget) -> (usize, u64) {
    (budget.memory_used(), budget.work_used())
}

/// A string shown, as what can be held the same across fonts read apart: its bytes,
/// its form, where it's written, its font's object and its text.
type Said = (
    Vec<u8>,
    Option<ObjectId>,
    Range<usize>,
    Option<ObjectId>,
    Option<String>,
);

/// What's shown, said ([`Said`]), and what wasn't read.
fn said_of(shown: &Shown) -> (Vec<Said>, Vec<Unread>) {
    let strings = shown
        .strings
        .iter()
        .map(|s| (s.bytes.clone(), s.form, s.at.clone(), s.font.id(), s.text()));
    (strings.collect(), shown.unread.clone())
}

/// Whether `fewer` is `all` with none or some of its strings left out, the rest in
/// the same order. A string left out isn't shown where something wasn't read, which
/// shows nothing in its place; a string shown is the same, as each is shown by what
/// was read before it.
fn within(fewer: &[Said], all: &[Said]) -> bool {
    let mut all = all.iter();
    fewer.iter().all(|said| all.any(|other| other == said))
}

/// A page's content, as the fuzzer's first inputs: each operator the walk reads, the
/// forms it draws, and a font's parts after it.
fn content_fixtures() -> Vec<Vec<u8>> {
    vec![
        b"BT /F1 12 Tf (Hello) Tj [(W) -20 (orld)] TJ 14 TL (a) ' 1 2 (b) \" ET".to_vec(),
        b"/H 9 Tf q /F2 9 Tf (A) Tj Q (A) Tj Q Q /Y Do /F9 9 Tf (A) Tj".to_vec(),
        b"/H 9 Tf (A) Tj /X Do".to_vec(),
        b"/G gs (A) Tj q /R gs (A) Tj Q (A) Tj /H 9 Tf (A) Tj /G gs [(A) 9 (B)] TJ".to_vec(),
        parts(&[
            b"<< /Subtype /Type1 /BaseFont /Courier /ToUnicode 3 0 R >>",
            b"",
            b"1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <41> <0042> endbfchar",
            b"/F2 9 Tf (A) Tj /Y Do",
        ]),
    ]
}

/// A font's parts as one input.
fn parts(parts: &[&[u8]]) -> Vec<u8> {
    parts.join(FONT_PART)
}

/// A font of each kind, as the fuzzer's first inputs.
fn font_fixtures() -> Vec<Vec<u8>> {
    let to_unicode: &[u8] = b"/CIDInit /ProcSet findresource begin\n\
        1 begincodespacerange <00> <FF> endcodespacerange\n\
        2 beginbfchar <41> <0041> <42> /B endbfchar\n\
        2 beginbfrange <61> <7a> <0061> <80> <82> [<0041> <0042> <D83DDE00>] endbfrange\n";
    let cmap: &[u8] = b"/CIDInit /ProcSet findresource begin begincmap /WMode 1 def\n\
        2 begincodespacerange <00> <7F> <8000> <FFFF> endcodespacerange\n\
        1 begincidchar <41> 500 endcidchar\n\
        1 begincidrange <8140> <8142> 1000 endcidrange endcmap\n";
    let descendant: &[u8] = b"<< /Subtype /CIDFontType0 /W [1 [500 600] 10 20 700 15 [900]] \
        /W2 [1 [-900 300 800] 5 9 -800 250 700] /DW 900 /DW2 [900 -1100] \
        /FontDescriptor << /FontBBox [0 -200 1000 900] /Ascent 900 /Descent -200 >> \
        /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) >> >>";
    vec![
        parts(&[b"<< /Subtype /Type1 /BaseFont /Helvetica /Encoding << \
            /BaseEncoding /WinAnsiEncoding /Differences [1 /A /B 300 /C /uni0416] >> >>"]),
        parts(&[b"<< /Subtype /Type1 /BaseFont /ABCDEF+Symbol /Encoding /WinAnsiEncoding >>"]),
        parts(&[
            b"<< /Subtype /TrueType /BaseFont /Foo /FirstChar 65 /LastChar 66 /Widths 10 0 R \
              /FontDescriptor 11 0 R /ToUnicode 3 0 R >>\n\
              [600 700.9]\n\
              << /MissingWidth 500 /FontBBox [0 -200 1000 800] /Ascent 800 /Descent -200 >>",
            b"",
            to_unicode,
        ]),
        parts(&[
            b"<< /Subtype /Type3 /FontMatrix [0.001 0 0 0.001 0 0] /FontBBox [0 0 1000 1000] \
              /FirstChar 97 /Widths [500] /Encoding << /Differences [97 /a /b 65 /c] >> \
              /CharProcs << /a 4 0 R /b 4 0 R /c 6 0 R >> >>",
            b"",
            b"",
            b"100 0 0 0 100 100 d1 0 0 100 100 re f",
            b"",
            b"100 0 d0 q Q",
        ]),
        parts(&[
            b"<< /Subtype /Type0 /Encoding /Identity-V /DescendantFonts [2 0 R] >>",
            descendant,
        ]),
        parts(&[
            b"<< /Subtype /Type0 /Encoding 4 0 R /DescendantFonts [2 0 R] /ToUnicode 3 0 R >>",
            descendant,
            to_unicode,
            cmap,
            b"",
            b"/Identity-H usecmap 1 begincidchar <0041> 7 endcidchar",
        ]),
        parts(&[
            b"<< /Subtype /Type0 /Encoding /90ms-RKSJ-V /DescendantFonts [2 0 R] >>",
            descendant,
        ]),
        parts(&[
            b"<< /Subtype /Type0 /Encoding /UniJIS-UTF16-H /DescendantFonts [2 0 R] >>",
            descendant,
        ]),
        parts(&[
            b"<< /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [2 0 R] >>",
            b"<< /Subtype /CIDFontType2 /W [0 2147483647 500 0 4294967295 7] >>",
        ]),
    ]
    .into_iter()
    .chain(program_fixtures())
    .collect()
}

/// A font over each of the programs built by hand, simple and a CIDFont's, and over
/// each probe of a CFF program's keys ([`key_programs`]).
fn program_fixtures() -> Vec<Vec<u8>> {
    let names = OpenType {
        post_names: true,
        cmap: false,
    };
    let programs: [(&str, &str, Vec<u8>); 17] = [
        ("TrueType", "FontFile2", truetype_program()),
        ("Type1", "FontFile3", cff_program()),
        ("Type1", "FontFile3", cid_cff_program()),
        ("Type1", "FontFile3", opentype_program(names)),
        ("Type1", "FontFile3", opentype_cid_program(names)),
        ("Type1", "FontFile", type1_program()),
        ("Type1", "FontFile3", heavy_cff_program(4)),
        ("Type1", "FontFile3", moving_cff_program(3)),
        ("Type1", "FontFile3", long_cff_program(8)),
        ("TrueType", "FontFile2", composite_bomb_program()),
        ("TrueType", "FontFile2", composite_of_program(1, 1, 1)),
        ("Type1", "FontFile3", loca_past_end_program()),
        ("MMType1", "FontFile", type1_integers_program(8)),
        ("Type1", "FontFile", type1_accents_program(4, 4)),
        ("Type1", "FontFile", type1_lookups_program(16)),
        ("Type1", "FontFile", doubled_sign_type1_program()),
        ("Type1", "FontFile", rolling_type1_program()),
    ];
    let mut out = Vec::new();
    for (subtype, key, program) in programs {
        for flags in [32, 4] {
            let font = format!(
                "<< /Subtype /{subtype} /BaseFont /Fix /FirstChar 32 /Widths [250 300] \
                 /Encoding << /Differences [65 /A /g] >> /FontDescriptor \
                 << /Flags {flags} /{key} 5 0 R >> /ToUnicode 3 0 R >>"
            );
            out.push(parts(&[font.as_bytes(), b"", b"", b"", &program, b""]));
        }
        let descendant = format!(
            "<< /Subtype /CIDFontType2 /BaseFont /Fix /W [1 [500]] /CIDToGIDMap 6 0 R \
             /FontDescriptor << /Flags 4 /{key} 5 0 R >> >>"
        );
        out.push(parts(&[
            b"<< /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [2 0 R] >>",
            descendant.as_bytes(),
            b"",
            b"",
            &program,
            b"\0\x01\0\x02",
        ]));
    }
    // The probes of a CFF program's keys and of how its charstrings draw, each as
    // PDFium's cases read it: a name-keyed one as a symbolic simple font, drawn by the
    // program's own encoding, and a CIDFont, whose registry and ordering are its first
    // strings, as a CIDFontType0 under Identity-H, by its CIDs.
    let descriptor = "/FontDescriptor << /Flags 4 /FontFile3 5 0 R >>";
    for (_, program) in key_programs().into_iter().chain(draw_seeds()) {
        if !program.windows(13).any(|w| w == b"AdobeIdentity") {
            let simple = format!("<< /Subtype /Type1 /BaseFont /Fix {descriptor} >>");
            out.push(parts(&[simple.as_bytes(), b"", b"", b"", &program, b""]));
            continue;
        }
        let descendant =
            format!("<< /Subtype /CIDFontType0 /BaseFont /Fix /DW 500 {descriptor} >>");
        out.push(parts(&[
            b"<< /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [2 0 R] >>",
            descendant.as_bytes(),
            b"",
            b"",
            &program,
        ]));
    }
    out
}

/// The probes of how a CFF program's charstrings draw ([`draw_programs`]) that the
/// fuzzer begins from: those of no more than [`SEED_BYTES`], and not the two that
/// run some twenty million numbers and operators (`operations-*`), which every run
/// of a seed and of each change to it would draw again.
fn draw_seeds() -> impl Iterator<Item = (String, Vec<u8>)> {
    (draw_programs().into_iter()).filter(|(name, program)| {
        program.len() <= SEED_BYTES && !name.starts_with("cff-draw-operations-")
    })
}

/// The most bytes of a draw probe's program among the seeds ([`draw_seeds`]): the
/// fuzzer makes inputs as long as its longest seed, and the others are under 6 KiB,
/// so the probe of 1,240 subroutines (`bias`) and the two of a charstring of 65,535
/// bytes and more (`length-*`) are left out, where they'd make every input's run
/// longer.
const SEED_BYTES: usize = 1 << 12;

/// The CFF programs built by hand, each as it is, for [`cff_keys`]: the probes of a
/// program's keys ([`key_programs`]) and of how its charstrings draw
/// ([`draw_seeds`]), and the fixtures', bare and in OpenType fonts.
fn cff_fixtures() -> Vec<Vec<u8>> {
    let names = OpenType {
        post_names: true,
        cmap: false,
    };
    let fixtures = [
        cff_program(),
        cid_cff_program(),
        opentype_program(names),
        opentype_cid_program(names),
        heavy_cff_program(4),
        moving_cff_program(3),
        long_cff_program(8),
    ];
    let probes = key_programs().into_iter().chain(draw_seeds());
    probes.map(|(_, program)| program).chain(fixtures).collect()
}

/// What the fuzzer begins from, and the tests run on: Type 1 programs, as written
/// and in a PFB's segments, integers in a row, names of each kind, a font of each
/// kind in its parts, and CFF programs as they are.
pub fn fixtures() -> Vec<Vec<u8>> {
    let program = type1_program();
    let eexec = program.windows(6).position(|w| w == b"eexec\n").unwrap() + 6;
    let segment = |tag: u8, data: &[u8]| {
        let mut out = vec![0x80, tag];
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    };
    let pfb = [
        segment(1, &program[..eexec]),
        segment(2, &program[eexec..]),
        vec![0x80, 3],
    ]
    .concat();
    let hex: Vec<u8> = (program[eexec..].iter())
        .flat_map(|b| format!("{b:02x}").into_bytes())
        .collect();
    vec![
        program.clone(),
        pfb,
        [&program[..eexec], &hex[..]].concat(),
        type1_integers_program(8),
        b"%!PS-AdobeFont-1.0: F\n/N { { { } } } def\n(a(b)\\)) <41> << >> [ ] % c\n\
          8#17 2#1 currentfile eexec\n"
            .to_vec(),
        b"A a20 f_i a.alt uni0416 uni00410042 u1F600 uniD800 .notdef space uni\xe2\x82\xac\xe2\x82\xac\xe2\x82\xac\xe2\x82\xac\n\
          Helvetica ABCDEF+ArialMT arialmt Arial,Bold TimesNewRomanPS-BoldItalicMT SymbolMT\n\
          StandardEncoding WinAnsiEncoding MacRomanEncoding MacExpertEncoding\n\
          90ms-RKSJ-H UniJIS-UTF16-V H V GBK2K-H CNS-EUC-H Identity-H Adobe-Japan1-UCS2\n"
            .to_vec(),
    ]
    .into_iter()
    .chain(font_fixtures())
    .chain(content_fixtures())
    .chain(cff_fixtures())
    .collect()
}

/// The tables an input's bytes may be spliced into [`truetype_program`] as ([`embed`]),
/// in place of its own of the tag or beside them: its eight; `name`, `OS/2` and the
/// hinting tables, which it hasn't; and those that say a program's outlines aren't
/// TrueType's.
#[cfg(feature = "embed")]
pub const TABLES: [[u8; 4]; 18] = [
    *b"cmap", *b"glyf", *b"head", *b"hhea", *b"hmtx", *b"loca", *b"maxp", *b"post", *b"name",
    *b"OS/2", *b"cvt ", *b"fpgm", *b"prep", *b"CFF ", *b"CFF2", *b"EBDT", *b"CBDT", *b"sbix",
];

/// How many bytes before an input's program say how it's read ([`embed`]).
#[cfg(feature = "embed")]
pub const HEADER: usize = 4;

/// How many of an input's last bytes are read as a text ([`embed`]): drawn, and the
/// text of the glyph it names.
#[cfg(feature = "embed")]
const TAIL: usize = 32;

/// How many of the characters a program's `cmap` maps are drawn ([`embed`]): those of a
/// few of its segments, and few enough for a run to try many programs.
#[cfg(feature = "embed")]
const MAPPINGS: usize = 64;

/// What's drawn in every program ([`embed`]): the fixture programs' characters (Latin,
/// a composite of two glyphs and one of composites among them, Hebrew, Arabic and
/// Chinese letters, and one past the Basic Multilingual Plane), and what a program has
/// no glyph for, or may have: a noncharacter, a control character, a line feed and a
/// variation selector.
#[cfg(feature = "embed")]
const DRAWN: &str =
    "ABC g Ag H\u{C4}\u{1DE}\u{A8}\u{AF} שלום سلام 中文世界 𝄞 \u{FFFF}\u{0}\n\u{FE0F}";

/// What a font written for embedding is read back within ([`embed`]): more than any
/// program an input can be cut to.
#[cfg(feature = "embed")]
const EMBEDDED_BUDGET: usize = 1 << 26;

/// The licences a program around an input's `CFF ` table is given ([`embedded`]): no
/// `OS/2`, and one whose `fsType` asks to be embedded whole, restricts it to its
/// owner's leave, or to its bitmaps.
#[cfg(feature = "embed")]
const LICENCES: [Option<u16>; 4] = [None, Some(0x0100), Some(0x0002), Some(0x0200)];

/// The work a program is opened and written within ([`bounds`]): 2^20 units, some
/// eighty times what pdf-fixtures' CFF programs take to open, so that a seed's is
/// opened; 2^14, which opens each of them and leaves less than a cut of some needs;
/// 2^13, which opens some; and 2^11, which opens none.
#[cfg(feature = "embed")]
const WORKS: [u64; 4] = [1 << 20, 1 << 14, 1 << 13, 1 << 11];

/// The memory a program is opened and written within ([`bounds`]): a MiB, some forty
/// times what pdf-fixtures' CFF programs hold at once as they're opened; 32 KiB,
/// which opens each of them; 8 KiB, which opens some; and 1 KiB, which opens none.
#[cfg(feature = "embed")]
const MEMORIES: [usize; 4] = [1 << 20, 1 << 15, 1 << 13, 1 << 10];

/// The bytes a stream written may be ([`bounds`]): a MiB, as much as the memory at
/// most; 2 KiB, which some of pdf-fixtures' CFF programs cut whole are past; 512,
/// which they all are, and some of their cuts; and none, which every cut is past.
#[cfg(feature = "embed")]
const STREAMS: [usize; 4] = [1 << 20, 1 << 11, 1 << 9, 0];

/// The bounds the program `data` is opened and written within ([`embed`]), from its
/// first byte's upper six bits: from the lowest, two for the work ([`WORKS`]), two for
/// the memory ([`MEMORIES`]) and two for the bytes a stream may be ([`STREAMS`]), each
/// pair a choice of four, the first the most.
#[cfg(feature = "embed")]
fn bounds(data: &[u8]) -> Bounds {
    let mode = data.first().copied().unwrap_or(0);
    let level = |shift: u8| usize::from((mode >> shift) & 3);
    Bounds::DEFAULT
        .with_work(WORKS[level(2)])
        .with_memory(MEMORIES[level(4)])
        .with_stream_bytes(STREAMS[level(6)])
}

/// The program `data` is ([`embed`]), and the face of it asked for. Past its [`HEADER`],
/// as its first byte's two lowest bits say: where they're 0 or 2, its bytes, whole, face
/// 0 to 3 as its second byte says; where they're 1, its bytes as one table of
/// [`truetype_program`]'s, the one of [`TABLES`] its second byte picks, put in its
/// place or among them, so that what's mutated is one table of a program whose others
/// read; and where they're 3, its bytes as the `CFF ` table of an OpenType program made
/// to fit it ([`opentype_around`](crate::fixture::opentype_around)), of as many glyphs
/// as cff-font reads it to hold and, where its second byte's lowest bit is 0, of the
/// units an em its `FontMatrix` draws it at ([`cff_shape`]), and where it's 1, of
/// 1,000, so that a matrix of another scale is given a `head` it disagrees with; and of
/// the licence its next two bits pick ([`LICENCES`]): so that what's mutated is a
/// `CFF ` whose program reads but for it.
#[cfg(feature = "embed")]
fn embedded(data: &[u8]) -> (Vec<u8>, u32) {
    let (mode, pick) = (data.first().copied(), data.get(1).copied().unwrap_or(0));
    let rest = data.get(HEADER..).unwrap_or_default();
    match mode.unwrap_or(0) % 4 {
        0 | 2 => (rest.to_vec(), u32::from(pick % 4)),
        1 => {
            let tag = TABLES[usize::from(pick) % TABLES.len()];
            let mut tables = crate::fixture::truetype_tables();
            match tables.iter_mut().find(|table| table.0 == tag) {
                Some(table) => table.1 = rest.to_vec(),
                None => tables.push((tag, rest.to_vec())),
            }
            (crate::fixture::sfnt(&mut tables), 0)
        }
        _ => {
            let (glyphs, drawn_at) = cff_shape(rest);
            let units = [drawn_at, 1000][usize::from(pick & 1)];
            let licence = LICENCES[usize::from((pick >> 1) & 3)];
            let program = crate::fixture::opentype_around(rest.to_vec(), glyphs, units, licence);
            (program, 0)
        }
    }
}

/// How many glyphs cff-font reads `cff`, a `CFF ` table, to hold, its first font's,
/// and the units an em its `FontMatrix` draws them at
/// ([`scale`](crate::embed::cff::scale)), within OpenType's 16 to 16,384, for the
/// program made to fit it ([`embedded`]): one glyph where it reads none, and 1,000
/// units where it isn't drawn at one scale within that range.
#[cfg(feature = "embed")]
fn cff_shape(cff: &[u8]) -> (u16, u16) {
    let mut budget = cff_font::Budget::default();
    let Ok(set) = cff_font::FontSet::read(cff, &mut budget, ()) else {
        return (1, 1000);
    };
    let Ok(font) = set.font(0, &mut budget, ()) else {
        return (1, 1000);
    };
    let glyphs = u16::try_from(font.glyph_count()).unwrap_or(u16::MAX);
    let units = crate::embed::cff::scale(&font)
        .map(|scale| (1.0 / scale).round())
        .filter(|units| (16.0..=16_384.0).contains(units))
        .map_or(1000, |units| units as u16);
    font.release(&mut budget);
    (glyphs, units)
}

/// `data` as a TrueType or CFF-outline OpenType program embedded ([`crate::embed`]), as
/// [`embedded`] reads it: opened within the [`bounds`] its first byte says, or refused,
/// saying why, the memory opening held given back, and its work, where it ran out,
/// what the budget charged ([`as_charged`]). Opened: a TrueType program's opening spending
/// nothing; its widths whole thousandths, none past its glyphs, and its heights
/// finite. A fixed text, the input's last [`TAIL`] bytes as text and the first
/// characters its `cmap` maps drawn in it: each character its glyph's code, or, where
/// it has none, refused where it is, nothing of the text kept, and what's after it
/// drawn on; the glyphs kept the same whatever order the texts are drawn in.
///
/// The font of what's drawn written under each choice of
/// [`Options`](crate::embed::Options), each within a fresh budget of the same bounds,
/// and refused only where the program's licence restricts it and the right isn't
/// given, as every glyph of a program opened is cut, or, for a CFF program, where a
/// cut is past the bytes a stream may be and they're less than the memory, refused
/// alone, or where a cut written whole, as a cut would hold a charstring too long,
/// runs out of the work after it: what's spent by each no more than opening spent, the
/// whole program's cut the same, but for a cut written whole so, which is the whole's,
/// and spends opening's and no more again; and the stream written charged to the
/// memory ([`fresh`]). Within the default bounds, each the same, but the stream
/// refused alone written, as long as it was refused for, and the work run out
/// written.
/// Within what opening left of its budget, the font written as within a fresh one, or
/// refused for the work alone, where opening's and the write's are past the bounds'.
/// The right changing nothing else, a `/CIDSet` one more object and nothing else, and
/// a program whose licence asks to be embedded whole the same cut or not.
///
/// Each font written read back by [`Font::read`] with no fault, as a CFF program read
/// with one isn't opened: each glyph's width the program's, and its text the one the
/// [`Glyphs`](crate::embed::Glyphs) kept, so each string's text its glyphs'; with
/// `programs`, its program read, and each glyph's box the same cut as whole, and as the
/// program given reads it, where it reads one ([`given`]). Then the glyph the input's
/// third and fourth bytes name drawn too, its text the tail: refused where it's past
/// the program's glyphs, else written within a fresh budget and read back so. How many
/// fonts were written and read back.
///
/// # Errors
///
/// Why the program wasn't opened.
#[cfg(feature = "embed")]
pub fn embed(data: &[u8]) -> Result<usize, crate::embed::Error> {
    use crate::embed::{Error as Refused, Glyphs, Kind, Level, Options, Program, write_within};
    use pdf_objects::limits::BudgetExhausted;

    let (bytes, index) = embedded(data);
    let bounds = bounds(data);
    let mut budget = bounds.budget();
    let opened = Program::open_within(bytes, index, &mut budget);
    assert_eq!(budget.memory_used(), 0, "what opening held, given back");
    let program = match opened {
        Ok(program) => program,
        Err(error) => {
            assert!(!error.to_string().is_empty());
            as_charged(&error, &budget, &bounds);
            return Err(error);
        }
    };
    let cff = program.outlines != Kind::TrueType;
    let opening = budget.work_used();
    assert!(
        cff || opening == 0,
        "a TrueType program's opening spends nothing"
    );
    let count = program.glyph_count();
    assert!(count > 0);
    for glyph in [0, 1, count - 1, count, u16::MAX] {
        let width = program.width(glyph);
        assert!(width >= 0.0 && width.fract() == 0.0, "{glyph}: {width}");
        assert!(glyph < count || width == 0.0, "{glyph}: {width}");
    }
    let metrics = program.metrics();
    let bbox = metrics.bbox.unwrap_or_default();
    for v in [
        metrics.ascent,
        metrics.descent,
        bbox.x0,
        bbox.y0,
        bbox.x1,
        bbox.y1,
    ] {
        assert!(v.is_finite(), "{metrics:?}");
    }

    let tail = String::from_utf8_lossy(&data[data.len().saturating_sub(TAIL)..]);
    let mapped = mapped(&program, index);
    let mut glyphs = Glyphs::new();
    let mut strings = Vec::new();
    for text in [DRAWN, &*tail, &*mapped] {
        strings.extend(drawn(&program, &mut glyphs, text));
    }
    // Drawn in another order, the same glyphs and texts.
    let mut again = Glyphs::new();
    for text in [&*mapped, &*tail, DRAWN] {
        drawn(&program, &mut again, text);
    }
    assert_eq!(again.texts, glyphs.texts);

    let embedding = program.embedding();
    let restricted = embedding.level == Level::Restricted || embedding.bitmaps_only;
    let options = |bits: usize| Options {
        cid_set: bits & 1 != 0,
        whole: bits & 2 != 0,
        licensed: bits & 4 != 0,
    };
    let written: [(Result<Vec<Object>, Refused>, u64); 8] = std::array::from_fn(|bits| {
        let options = options(bits);
        let (written, work) = fresh(&program, &glyphs, &options, &bounds, opening);
        assert_eq!(embedding.allows(&options), !restricted || options.licensed);
        match &written {
            Err(Refused::Restricted(refused)) => {
                assert!(restricted && !options.licensed, "{options:?}");
                assert_eq!(*refused, embedding);
            }
            Err(Refused::Glyph { .. }) => panic!("{options:?}: {written:?}"),
            Err(_) => {}
            Ok(_) => assert!(!restricted || options.licensed, "{options:?}"),
        }
        (written, work)
    });
    let works = written.each_ref().map(|(_, work)| *work);
    let fonts = written.map(|(font, _)| font);
    for bits in 0..8 {
        // The right to embed a restricted program changes nothing else.
        if bits & 4 == 0 && !matches!(fonts[bits], Err(Refused::Restricted(_))) {
            assert_eq!(fonts[bits], fonts[bits | 4]);
        }
        // A program whose licence asks to be embedded whole is, either way.
        if bits & 2 == 0 && !embedding.subsetting {
            assert_eq!(fonts[bits], fonts[bits | 2]);
        }
        // A `/CIDSet` is one more object, its descriptor naming it, and nothing else.
        if bits & 1 == 0 {
            match (&fonts[bits], &fonts[bits | 1]) {
                (Ok(without), Ok(with)) => with_cid_set(without, with),
                (without, with) => assert_eq!(without.as_ref().err(), with.as_ref().err()),
            }
        }
    }
    // Within what opening left of its budget, as within a fresh one, or refused for
    // the work alone, where opening's and the write's are past the bounds': the memory
    // opening held it gave back.
    let left = write_within(&program, &glyphs, &options(0), &mut budget);
    let past = opening + works[0] > bounds.work;
    match &left {
        Err(error @ Refused::Budget(BudgetExhausted::Work { .. })) => {
            assert!(cff && past, "{error:?}");
            as_charged(error, &budget, &bounds);
            assert_eq!(budget.memory_used(), 0);
        }
        _ => {
            assert!(!past, "{left:?}");
            assert_eq!(left, fonts[0]);
            assert_eq!(budget.work_used(), opening + works[0]);
            assert_eq!(budget.memory_used(), left.as_deref().map_or(0, file_bytes));
        }
    }

    let mut read = 0;
    let mut cut_and_whole = [None, None];
    for (bits, font) in fonts.iter().enumerate() {
        let Ok(objects) = font else {
            continue;
        };
        let font = read_back(&program, &glyphs, &strings, objects);
        if bits == 0 {
            digest(&font);
        }
        if bits < 4 && bits & 1 == 0 {
            cut_and_whole[bits / 2] = Some(font);
        }
        read += 1;
    }
    // Each glyph's box the same cut as whole, with `programs`: the cut's glyphs the
    // program's, by the reader's own outlines. Without, neither has one.
    if let [Some(cut), Some(whole)] = &cut_and_whole {
        for &glyph in glyphs.texts.keys() {
            let code = u32::from(glyph);
            assert_eq!(cut.char_box(code), whole.char_box(code), "glyph {glyph}");
        }
    }
    // And the program's as given, where it draws one with an area: so a table the cut
    // takes from it and writes wrong shows, which it doesn't between two cuts. A glyph
    // drawn as nothing, or none, may be one of the program's whose bytes the cut keeps
    // only as far as they're a glyph's, which the reader, as FreeType, takes otherwise.
    #[cfg(feature = "programs")]
    if let (Some(cut), Ok(written)) = (&cut_and_whole[0], &fonts[6])
        && let Some(given) = given(&program, index, written)
    {
        for &glyph in glyphs.texts.keys() {
            let code = u32::from(glyph);
            let given = given
                .char_box(code)
                .filter(|b| *b != crate::GlyphBox::default());
            if let Some(given) = given {
                assert_eq!(cut.char_box(code), Some(given), "glyph {glyph} given");
            }
        }
    }

    // A glyph the input names, its tail its text; refused where it's past the glyphs.
    let named = u16::from_be_bytes([data.get(2), data.get(3)].map(|b| b.copied().unwrap_or(0)));
    glyphs.insert(named, &tail);
    let right = Options {
        licensed: true,
        ..Options::default()
    };
    let (written, _) = fresh(&program, &glyphs, &right, &bounds, opening);
    match &written {
        _ if named >= count => {
            let (&glyph, _) = glyphs.texts.last_key_value().unwrap();
            assert_eq!(written, Err(Refused::Glyph { glyph, count }));
        }
        Ok(objects) => {
            read_back(&program, &glyphs, &strings, objects);
            read += 1;
        }
        Err(Refused::Restricted(_) | Refused::Glyph { .. }) => panic!("{written:?}"),
        Err(_) => {}
    }
    Ok(read)
}

/// `glyphs` of `program`, which opening within `bounds` took `opening` of their work
/// for, written as `options` say within a fresh budget of `bounds` ([`embed`]): refused
/// before anything is spent where the program's licence restricts it, or a glyph is
/// past its glyphs; else, for a CFF program but one whose licence asks it to be
/// embedded whole, whose whole cut opening held to them, where the cut is past the
/// bytes a stream may be, where they're less than the memory, refused alone, the work
/// of finding it so spent, or, where a cut written whole as it would hold a charstring
/// too long runs
/// out of work, which only twice opening's can; and for nothing else. The work spent
/// no more than opening's, the whole program's cut opening's itself, and a cut's
/// written whole so more than opening's, no more than twice it, and the whole's
/// written; and the stream written charged to the memory, a TrueType program's
/// nothing. Within the default bounds, the same, but for the stream refused alone and
/// the work run out, written, the stream as long as it was refused for. What was
/// written, and the work it took.
#[cfg(feature = "embed")]
fn fresh(
    program: &crate::embed::Program,
    glyphs: &crate::embed::Glyphs,
    options: &crate::embed::Options,
    bounds: &Bounds,
    opening: u64,
) -> (Result<Vec<Object>, crate::embed::Error>, u64) {
    use crate::embed::{Error as Refused, Kind, Options, write, write_within};
    use pdf_objects::limits::BudgetExhausted;

    let cff = program.outlines != Kind::TrueType;
    let whole = options.whole || !program.embedding().subsetting;
    let mut budget = bounds.budget();
    let written = write_within(program, glyphs, options, &mut budget);
    let work = budget.work_used();
    // A cut written whole as it was too long: the only write that spends more.
    let written_whole = work > opening;
    assert!(
        !written_whole || cff && !whole && work <= opening.saturating_mul(2),
        "{options:?}: a cut's work {work}, the whole's {opening}"
    );
    match &written {
        Ok(objects) => {
            assert_eq!(budget.memory_used(), file_bytes(objects), "{options:?}");
            assert!(
                !whole || work == opening,
                "{options:?}: {work} of {opening}"
            );
            if written_whole {
                let as_whole = Options {
                    whole: true,
                    ..*options
                };
                assert_eq!(write(program, glyphs, &as_whole).as_ref(), Ok(objects));
            }
        }
        Err(Refused::Restricted(_) | Refused::Glyph { .. }) => assert_eq!(work, 0),
        // Not of a program whose licence asks it to be embedded whole, whose whole cut
        // opening held to the stream.
        Err(error @ Refused::Limit { limit, .. }) if cff && program.embedding().subsetting => {
            assert!(
                *limit == bounds.stream_bytes && *limit < bounds.memory,
                "{error:?}"
            );
            as_charged(error, &budget, bounds);
            assert_eq!(budget.memory_used(), 0);
        }
        Err(error @ Refused::Budget(BudgetExhausted::Work { .. }))
            if cff && !whole && opening.saturating_mul(2) > bounds.work =>
        {
            as_charged(error, &budget, bounds);
            assert_eq!(budget.memory_used(), 0);
        }
        Err(other) => panic!("{options:?}: {other:?}"),
    }
    let within_default = write(program, glyphs, options);
    match (&written, &within_default) {
        (Err(Refused::Limit { bytes, .. }), Ok(objects)) => {
            assert_eq!(file_bytes(objects), *bytes, "{options:?}");
        }
        (Err(Refused::Budget(_)), Ok(_)) => {}
        _ => assert_eq!(within_default, written, "{options:?}"),
    }
    (written, work)
}

/// How many bytes a font written charges to the memory: its `/FontFile3`'s, a CFF
/// program's cut; a TrueType program's charge none.
#[cfg(feature = "embed")]
fn file_bytes(objects: &[Object]) -> usize {
    let file = objects[3]
        .as_stream()
        .expect("a font's program is a stream");
    match file.dict.get("Subtype").and_then(Object::as_name) {
        Some(b"CIDFontType0C") => file.data.bytes().map_or(0, |data| data.len()),
        _ => 0,
    }
}

/// `error`, why a program wasn't opened or written within `budget` of `bounds`, holds
/// what the budget says ([`embed`]): its work run out where what was spent and what
/// was asked for pass the bounds', what was spent what the budget was charged; its
/// memory where what was held and what was asked for pass the bounds'; a program cut
/// past what a stream may be, or a CFF may place, by as much as it says.
#[cfg(feature = "embed")]
fn as_charged(error: &crate::embed::Error, budget: &Budget, bounds: &Bounds) {
    use crate::embed::Error as Refused;
    use pdf_objects::limits::BudgetExhausted;

    match *error {
        Refused::Budget(BudgetExhausted::Work {
            used,
            requested,
            limit,
        }) => {
            assert_eq!(
                (used, limit),
                (budget.work_used(), bounds.work),
                "{error:?}"
            );
            assert!(used.saturating_add(requested) > limit, "{error:?}");
        }
        Refused::Budget(BudgetExhausted::Memory {
            used,
            requested,
            limit,
        }) => {
            assert_eq!(limit, bounds.memory, "{error:?}");
            assert!(used.saturating_add(requested) > limit, "{error:?}");
        }
        Refused::Limit { bytes, limit } => {
            assert!(bytes > limit, "{error:?}");
            assert!(limit == bounds.stream_bytes || limit == cff_font::OUTPUT_BYTES);
        }
        _ => assert!(budget.work_used() <= bounds.work),
    }
}

/// The font `written`, `program` written whole, is with its program as it's given,
/// read: a TrueType program's as `/FontFile2`, a CFF one's as `/FontFile3` of subtype
/// `/OpenType`, its CIDs its glyphs' numbers. None where it's face `index` of a
/// collection, where a CFF program's is a CIDFont's, whose CIDs aren't its glyphs'
/// numbers, or where a TrueType program's `loca`'s format is one read-fonts, and so
/// this crate's reader, reads otherwise than the subsetter and FreeType (any but 0 or
/// 1), or a composite of it has a component flagged for a 24-bit glyph
/// ([`wide_component`]), as then it's the cut that's read as they read it.
#[cfg(all(feature = "embed", feature = "programs"))]
fn given(program: &crate::embed::Program, index: u32, written: &[Object]) -> Option<Font> {
    use crate::embed::Kind;
    use skrifa::raw::{FontRef, TableProvider};

    if index != 0 {
        return None;
    }
    let data = program.data.to_vec();
    let file = match program.outlines {
        Kind::TrueType => {
            let font = FontRef::new(&program.data).ok()?;
            let format = font.head().ok()?.index_to_loc_format();
            if !matches!(format, 0 | 1) || wide_component(&font) {
                return None;
            }
            Stream::new(dict! { "Length1" => data.len() as i64 }, data)
        }
        Kind::Cff { .. } => {
            let table = program.outlines.cff(&program.data)?;
            let mut budget = cff_font::Budget::default();
            let set = cff_font::FontSet::read(table, &mut budget, ()).ok()?;
            let font = set.font(0, &mut budget, ()).ok()?;
            let cid = font.is_cid();
            font.release(&mut budget);
            if cid {
                return None;
            }
            Stream::new(dict! { "Subtype" => Object::name("OpenType") }, data)
        }
    };
    let mut objects = written.to_vec();
    objects[3] = Object::from(file);
    let objects = numbered(&objects);
    let dict = objects[&ObjectId::new(1, 0)].as_dict()?;
    let mut budget = Bounds::DEFAULT.with_memory(EMBEDDED_BUDGET).budget();
    let read = Font::read(Map(&objects), dict, Rules::Pdfium, &mut budget, &mut ());
    read.ok()
}

/// Whether a composite glyph of `font` has a component flagged for a 24-bit glyph: bit
/// 13 of its flags, reserved until ISO/IEC 14496-22:2026 (5.2.8) gave it that meaning.
/// read-fonts, and so this crate's reader, then takes three bytes for the component's
/// glyph, where the subsetter takes two whatever the bit, and FreeType two in a `glyf`
/// table (three in a `GLYF` table alone): the components after it are read from
/// another byte, and a composite the subsetter cuts where its own reading ends can be
/// one component short as read-fonts reads the cut. The first such component is found
/// by either reading, the bytes before it being read alike.
#[cfg(all(feature = "embed", feature = "programs"))]
fn wide_component(font: &skrifa::raw::FontRef<'_>) -> bool {
    use skrifa::GlyphId;
    use skrifa::raw::TableProvider;
    use skrifa::raw::tables::glyf::{CompositeGlyphFlags, Glyph};

    let Some((loca, glyf)) = font.loca(None).ok().zip(font.glyf().ok()) else {
        return false;
    };
    let count = font.maxp().map_or(0, |maxp| maxp.num_glyphs());
    (0..u32::from(count)).any(|gid| match loca.get_glyf(GlyphId::new(gid), &glyf) {
        Ok(Some(Glyph::Composite(composite))) => composite
            .component_glyphs_and_flags()
            .any(|(_, flags)| flags.contains(CompositeGlyphFlags::GID_IS_24_BIT)),
        _ => false,
    })
}

/// The characters `program`'s `cmap`, face `index`'s, maps first: at most [`MAPPINGS`].
#[cfg(feature = "embed")]
fn mapped(program: &crate::embed::Program, index: u32) -> String {
    use skrifa::MetadataProvider;
    use skrifa::raw::FontRef;

    let Ok(font) = FontRef::from_index(&program.data, index) else {
        return String::new();
    };
    let mappings = font.charmap().mappings().take(MAPPINGS);
    mappings.filter_map(|(c, _)| char::from_u32(c)).collect()
}

/// `text` drawn in `program`, its glyphs kept in `glyphs`: each run of characters the
/// program has glyphs for, its codes each character's glyph; each character it hasn't
/// refused where it is, as the first of what's left, nothing of that kept. Each run's
/// codes.
#[cfg(feature = "embed")]
fn drawn(
    program: &crate::embed::Program,
    glyphs: &mut crate::embed::Glyphs,
    text: &str,
) -> Vec<Vec<u8>> {
    let mut strings = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let kept = glyphs.texts.clone();
        let refused = match glyphs.add(program, rest) {
            Ok(codes) => {
                assert_eq!(program.codes(rest).as_ref(), Ok(&codes));
                let pairs = codes.as_chunks::<2>().0;
                assert_eq!(pairs.len(), rest.chars().count(), "a code a character");
                for (c, &code) in rest.chars().zip(pairs) {
                    let glyph = u16::from_be_bytes(code);
                    assert_eq!(program.glyph(c), Some(glyph));
                    let text = glyphs.texts.get(&glyph).map(String::as_str);
                    assert!(text.is_some_and(|text| text <= &*c.encode_utf8(&mut [0; 4])));
                }
                strings.push(codes);
                break;
            }
            Err(refused) => refused,
        };
        assert_eq!(glyphs.texts, kept, "nothing of a text refused kept");
        assert_eq!(program.codes(rest), Err(refused));
        assert_eq!(rest[refused.at..].chars().next(), Some(refused.character));
        assert_eq!(program.glyph(refused.character), None);
        let (run, after) = rest.split_at(refused.at);
        if !run.is_empty() {
            strings.push(glyphs.add(program, run).expect("what's before it is drawn"));
        }
        rest = &after[refused.character.len_utf8()..];
    }
    strings
}

/// `with`, a font written with a `/CIDSet`, holds what `without` does, the same font
/// written without one, and the `/CIDSet` after it, its descriptor naming it.
#[cfg(feature = "embed")]
fn with_cid_set(without: &[Object], with: &[Object]) {
    assert_eq!(with.len(), without.len() + 1);
    for (i, (with, without)) in with.iter().zip(without).enumerate() {
        if i != 2 {
            assert_eq!(with, without, "object {i}");
        }
    }
    let mut descriptor = without[2].as_dict().unwrap().clone();
    descriptor.push("CIDSet", Object::reference(without.len() as u32));
    assert_eq!(with[2].as_dict(), Some(&descriptor));
    assert!(with.last().and_then(Object::as_stream).is_some());
}

/// `objects`, a font as [`write`](crate::embed::write) gives it, numbered from 1: each
/// reference `(i, 0)` among them made `(i + 1, 0)`.
#[cfg(feature = "embed")]
fn numbered(objects: &[Object]) -> BTreeMap<ObjectId, Object> {
    fn renumber(object: &mut Object) {
        match object.value_mut() {
            pdf_objects::Value::Ref(id) => *id = ObjectId::new(id.number + 1, 0),
            pdf_objects::Value::Array(items) => items.iter_mut().for_each(renumber),
            pdf_objects::Value::Dict(dict) => dict.iter_mut().for_each(|(_, o)| renumber(o)),
            pdf_objects::Value::Stream(stream) => {
                stream.dict.iter_mut().for_each(|(_, o)| renumber(o));
            }
            _ => {}
        }
    }
    (1..)
        .zip(objects)
        .map(|(n, object)| {
            let mut object = object.clone();
            renumber(&mut object);
            (ObjectId::new(n, 0), object)
        })
        .collect()
}

/// `objects`, a font written of `glyphs` in `program`, read: without a fault; each
/// glyph's width `program`'s, and its text the one `glyphs` keeps, where it keeps one,
/// but U+FFFF alone, which PDFium, and so this crate's reader, takes for no text; each
/// of `strings`, codes drawn, the texts of its glyphs; its program read, with `programs`.
#[cfg(feature = "embed")]
fn read_back(
    program: &crate::embed::Program,
    glyphs: &crate::embed::Glyphs,
    strings: &[Vec<u8>],
    objects: &[Object],
) -> Font {
    let objects = numbered(objects);
    let dict = objects[&ObjectId::new(1, 0)].as_dict().unwrap();
    let mut budget = Bounds::DEFAULT.with_memory(EMBEDDED_BUDGET).budget();
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let font = Font::read(Map(&objects), dict, Rules::Pdfium, &mut budget, &mut told);
    let font = font.expect("a font written reads");
    assert!(told.is_empty(), "{told:?}");
    let text_of = |glyph: u16| {
        let text = glyphs.texts.get(&glyph).map(String::as_str);
        text.filter(|text| !matches!(*text, "" | "\u{FFFF}"))
    };
    for &glyph in glyphs.texts.keys() {
        let code = u32::from(glyph);
        assert_eq!(font.width(code), program.width(glyph), "glyph {glyph}");
        if let Some(text) = text_of(glyph) {
            assert_eq!(font.code_text(code).as_deref(), Some(text), "glyph {glyph}");
        }
    }
    for codes in strings {
        let pairs = codes.as_chunks::<2>().0.iter();
        let text: Option<String> = pairs
            .map(|&code| text_of(u16::from_be_bytes(code)))
            .collect();
        if let Some(text) = text {
            assert_eq!(font.text(codes), Some(text));
        }
    }
    let read = match cfg!(feature = "programs") {
        true => crate::FontProgram::Read,
        false => crate::FontProgram::None,
    };
    assert_eq!(font.program(), read);
    font
}

/// The work a CFF program is opened within as an input's last byte picks
/// ([`keys_bounds`]): 2^20 units, far more than the programs built by hand take, each
/// under 1,500, the most a draw probe of 50 glyphs; 2,048, which opens each of them;
/// 512, which opens some; and 256, which opens none.
#[cfg(feature = "programs")]
const KEYS_WORKS: [u64; 4] = [1 << 20, 1 << 11, 1 << 9, 1 << 8];

/// The memory a CFF program is opened within as an input's last byte picks
/// ([`keys_bounds`]): a MiB; 512 KiB, which opens each of the programs built by hand,
/// the most some 257 KiB, a bare CIDFont's table of CIDs to 65,535, the others under
/// 28 KiB; 4 KiB, which opens some; and 1 KiB, which opens none.
#[cfg(feature = "programs")]
const KEYS_MEMORIES: [usize; 4] = [1 << 20, 1 << 19, 1 << 12, 1 << 10];

/// The most a CFF program is opened within by [`cff_keys`], first: the default bounds
/// but 2^20 units of work and 64 MiB of memory, which each program built by hand opens
/// well within, and a font of 65,535 glyphs ([`seac_cff_program`]) doesn't, some 1.4
/// million units. A program refused past them is opened within the small bounds alone
/// ([`keys_bounds`]), its other promises left, so that an input's time is bounded
/// however large it is, where within the default bounds' 2^30 units it could be many
/// seconds.
///
/// [`seac_cff_program`]: crate::fixture::seac_cff_program
#[cfg(feature = "programs")]
const KEYS_MOST: Bounds = Bounds::DEFAULT.with_work(1 << 20).with_memory(1 << 26);

/// The small bounds a CFF program is opened within ([`cff_keys`]) as `mode`, an input's
/// last byte, picks: its two lowest bits the work ([`KEYS_WORKS`]) and the two above
/// them the memory ([`KEYS_MEMORIES`]), each the first the most.
#[cfg(feature = "programs")]
fn keys_bounds(mode: u8) -> Bounds {
    let level = |shift: u8| usize::from((mode >> shift) & 3);
    Bounds::DEFAULT
        .with_work(KEYS_WORKS[level(0)])
        .with_memory(KEYS_MEMORIES[level(2)])
}

/// How many of a CFF program's glyphs [`cff_keys`] draws, its first: a bare CIDFont's
/// by their CIDs, any other program's by their numbers. Each costs no more than its
/// fuel, so a run's time is bounded however many glyphs a program has.
#[cfg(feature = "programs")]
const DRAWN_GLYPHS: u32 = 16;

/// The fuel a CFF program's glyphs are drawn within as an input's last byte picks
/// ([`draw_caps`]), beside the fuel the program's own glyphs have
/// ([`FONT_FUEL`](crate::limits::FONT_FUEL), [`GLYPH_FUEL`](crate::limits::GLYPH_FUEL)):
/// 1,024 units and 64, each of which draws all but a few glyphs of the programs built
/// by hand; 16, which draws some; and 1, which draws none.
#[cfg(feature = "programs")]
const DRAW_FUELS: [usize; 4] = [1 << 10, 1 << 6, 1 << 4, 1];

/// The most path commands an outline of a glyph drawn within a small fuel keeps, as
/// an input's last byte picks ([`draw_caps`]): the crate's own
/// ([`OUTLINE_COMMANDS`]); 64, which keeps all but a few outlines of the programs
/// built by hand; 4, one fewer than a rectangle's five, which keeps some; and none,
/// which keeps only an outline of no command.
#[cfg(feature = "programs")]
const DRAW_COMMANDS: [usize; 4] = [OUTLINE_COMMANDS, 1 << 6, 1 << 2, 0];

/// The small fuel a CFF program's glyphs are drawn within ([`cff_keys`]) and the most
/// path commands an outline of one then keeps, as `mode`, an input's last byte, picks:
/// its bits 4 and 5 the fuel ([`DRAW_FUELS`]) and the two above them the commands
/// ([`DRAW_COMMANDS`]), each the first the most.
#[cfg(feature = "programs")]
fn draw_caps(mode: u8) -> (usize, usize) {
    let level = |shift: u8| usize::from((mode >> shift) & 3);
    (DRAW_FUELS[level(4)], DRAW_COMMANDS[level(6)])
}

/// What drawing a program's glyphs came to ([`drawn_alike`]), counted a glyph: those
/// whose outline was drawn within the program's own fuel, `whole`; of those, the ones
/// drawn the same within a small fuel and its commands, `within`, the ones whose
/// charstring was past the small fuel, `short`, and the ones whose charstring was
/// within it and whose outline was past the commands it may keep, `capped`.
#[cfg(feature = "programs")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Draws {
    whole: usize,
    within: usize,
    short: usize,
    capped: usize,
}

/// `data` as a CFF program, its keys read as it's opened ([`Face::open`]) and its
/// first glyphs drawn: bare, and as the `CFF ` table of an OpenType font of four
/// glyphs around it, with no `cmap` ([`opentype`](crate::fixture::opentype)), each
/// within the body's most ([`KEYS_MOST`]) and within the small bounds its last byte
/// picks ([`keys_bounds`]), its glyphs within their own fuel and within the small
/// fuel and commands that byte picks ([`draw_caps`]), every promise held
/// ([`a_cff_program`]). Bytes whose first isn't a CFF's major version, 1, are neither,
/// and are opened only where they're an OpenType font, as its own program. How many of
/// its programs opened within the small bounds.
#[cfg(feature = "programs")]
pub fn cff_keys(data: &[u8]) -> usize {
    let mode = data.last().copied().unwrap_or(0);
    let (small, caps) = ([keys_bounds(mode)], [draw_caps(mode)]);
    let opened = keys_within(data, &small, &caps, &mut Draws::default());
    opened
        .iter()
        .flatten()
        .filter(|opened| opened.is_ok())
        .count()
}

/// [`cff_keys`] within each of `smalls`, its glyphs drawn within each of `caps`: what
/// each of `data`'s programs came to within each of `smalls`, and what drawing their
/// glyphs came to, added to `draws`.
#[cfg(feature = "programs")]
fn keys_within(
    data: &[u8],
    smalls: &[Bounds],
    caps: &[(usize, usize)],
    draws: &mut Draws,
) -> Vec<Vec<Result<(), Refusal>>> {
    if data.first() != Some(&1) {
        return match data.starts_with(b"OTTO") || data.starts_with(b"ttcf") {
            true => vec![a_cff_program(data, smalls, caps, draws)],
            false => Vec::new(),
        };
    }
    let of = OpenType {
        post_names: false,
        cmap: false,
    };
    let otto = crate::fixture::opentype(data.to_vec(), of);
    vec![
        a_cff_program(data, smalls, caps, draws),
        a_cff_program(&otto, smalls, caps, draws),
    ]
}

/// `program` opened as a font's program ([`Face::open`]), every promise held. It never
/// panics. Within any bounds it spends no more than they hold; refused, it holds no
/// memory, and refused for the work, it has spent all of it ([`opened`]). Within each
/// of `smalls` it opens as within [`KEYS_MOST`], charged the same, or is refused as it
/// was there, charged the same, or for the budget. Past [`KEYS_MOST`], that's all;
/// within it, read as a font's `/FontFile3`, it's read the same with a sink and with
/// none, and as it was opened, told so ([`told_alike`]). Opened as a CFF program, its
/// keys are what cff-font reads of it ([`as_its_font`]); within the work it spent it
/// opens the same, charged the same, and a unit short it's refused for the work; and a
/// byte short of the memory its keys hold, it's refused for the memory; and its first
/// glyphs are drawn, the same by it and by itself opened again, and within each of
/// `caps` the same or past them ([`drawn_alike`]), counted in `draws`. What it came to
/// within each of `smalls`.
#[cfg(feature = "programs")]
fn a_cff_program(
    program: &[u8],
    smalls: &[Bounds],
    caps: &[(usize, usize)],
    draws: &mut Draws,
) -> Vec<Result<(), Refusal>> {
    let (face, used) = opened(program, KEYS_MOST);
    let past = matches!(face, Err(Refusal::Capped | Refusal::Budget(_)));
    if !past {
        told_alike(program, &face);
    }
    let mut came = Vec::new();
    for &small in smalls {
        let (under, under_used) = opened(program, small);
        match (&face, &under) {
            (_, Err(Refusal::Capped | Refusal::Budget(_))) => {}
            (Ok(_), Ok(_)) => {
                assert_eq!(seen_of(&under), seen_of(&face));
                assert_eq!(under_used, used);
            }
            (Err(refused), Err(Refusal::Malformed)) => {
                assert_eq!(*refused, Refusal::Malformed);
                assert_eq!(under_used, used);
            }
            _ => panic!(
                "within {small:?}, {:?}, where it was {:?}",
                under.as_ref().err(),
                face.as_ref().err()
            ),
        }
        came.push(under.map(|_| ()));
    }
    let Some((keys, cff)) = face.as_ref().ok().and_then(Face::keys) else {
        return came;
    };
    let seen = keys.seen();
    as_its_font(&seen, cff, face.as_ref().is_ok_and(|face| !face.is_sfnt()));
    let (memory, work) = used;
    assert!(memory > 0 && work > 0, "{used:?}");
    let (just, just_used) = opened(program, Bounds::DEFAULT.with_work(work));
    assert_eq!((seen_of(&just), just_used), (Some(seen), used));
    let (short, _) = opened(program, Bounds::DEFAULT.with_work(work - 1));
    assert_eq!(short.as_ref().err(), Some(&Refusal::Capped));
    let (less, _) = opened(program, Bounds::DEFAULT.with_memory(memory - 1));
    let less = less.as_ref().err();
    assert!(
        matches!(
            less,
            Some(Refusal::Budget(
                pdf_objects::limits::BudgetExhausted::Memory { .. }
            ))
        ),
        "{less:?}"
    );
    if let (Ok(face), Ok(again)) = (face, just) {
        drawn_alike(program, face, again, caps, draws);
    }
    came
}

/// The first glyphs ([`DRAWN_GLYPHS`]) of `program`, a CFF program that opened as `face` and
/// again as `again`, drawn, each by its box and by its unhinted outline, as a
/// CIDFont's with no `/CIDToGIDMap` draws them ([`Font::char_box`],
/// [`Font::outline_unhinted`]). It never panics. Within the fuel its own glyphs have,
/// each draws the same by `face` and by `again` ([`drew`]). Within each of `caps`, a
/// small fuel and the most commands an outline keeps, a glyph's box and its cost are
/// what they were within its own fuel wherever its charstring was within the small
/// one, and past it the glyph cost more within its own, or nothing where it fails
/// there; and its outline is what it was within its own fuel, or past its budget.
/// What each glyph drawn within its own fuel came to within each of `caps` is added
/// to `draws`.
#[cfg(feature = "programs")]
fn drawn_alike(
    program: &[u8],
    face: Face,
    again: Face,
    caps: &[(usize, usize)],
    draws: &mut Draws,
) {
    let fuel_within = |face: &Face, caps: &Caps| {
        let glyphs = (face.keys()).map_or(1, |(keys, _)| keys.charstrings().glyphs().max(1));
        (caps.glyph_fuel).max(caps.font_fuel / glyphs as usize)
    };
    let fuel = fuel_within(&face, &Caps::DEFAULT);
    let whole = drew(face, fuel, OUTLINE_COMMANDS);
    assert_eq!(drew(again, fuel, OUTLINE_COMMANDS), whole);
    for &(small, commands) in caps {
        let caps = Caps {
            font_fuel: small,
            glyph_fuel: small,
            outline_commands: commands,
            ..Caps::DEFAULT
        };
        let (under, _) = opened_under(program, KEYS_MOST, &caps);
        let under = under.expect("it opens under any fuel, which only a drawing spends");
        assert_eq!(fuel_within(&under, &caps), small);
        let under = drew(under, small, commands);
        for (cid, (under, whole)) in under.iter().zip(&whole).enumerate() {
            let (found, cost, outcome, verbs) = under;
            let short = found.is_none() && *cost == small;
            match short {
                false => assert_eq!((found, cost), (&whole.0, &whole.1), "CID {cid}"),
                true => assert!(whole.1 == 0 || whole.1 > small, "CID {cid}: {whole:?}"),
            }
            match outcome {
                OutlineOutcome::BudgetExceeded => {}
                _ => assert_eq!((outcome, verbs), (&whole.2, &whole.3), "CID {cid}"),
            }
            if whole.2 == OutlineOutcome::Drawn {
                draws.whole += 1;
                match (outcome, short) {
                    (OutlineOutcome::BudgetExceeded, true) => draws.short += 1,
                    (OutlineOutcome::BudgetExceeded, false) => draws.capped += 1,
                    _ => draws.within += 1,
                }
            }
        }
    }
}

/// What drawing a glyph came to: its box, what drawing that cost, and its unhinted
/// outline's outcome and verbs.
#[cfg(feature = "programs")]
type Drew = (Option<GlyphBox>, usize, OutlineOutcome, Vec<OutlineVerb>);

/// The first glyphs ([`DRAWN_GLYPHS`]) of `face`, a CFF program whose glyphs have `fuel` and
/// whose outlines keep at most `commands` path commands, as the constants it was
/// opened under have them ([`Caps`]), each drawn by its box and by
/// its unhinted outline. A box costs no more than the fuel. An outline that's drawn
/// has no more verbs than the commands it may keep, and its glyph has a box wherever
/// the face's boxes are PDFium's; one that isn't has none; and one past its budget is
/// of a glyph whose box was past the fuel, all of it spent, or whose box cost more
/// than the commands, each a unit of it. Asked again, each is the same, from what the
/// face keeps.
#[cfg(feature = "programs")]
fn drew(face: Face, fuel: usize, commands: usize) -> Vec<Drew> {
    let exact = face.exact();
    let glyphs = CidGlyphs::new(face, None);
    let draw = |cid: u32| -> Drew {
        let (_, found, cost) = glyphs.drawn(cid);
        assert_eq!(glyphs.char_box(cid), found);
        let mut verbs = Vec::new();
        let outcome = glyphs.outline_status(cid, None, &mut verbs);
        (found, cost, outcome, verbs)
    };
    let all: Vec<Drew> = (0..DRAWN_GLYPHS).map(draw).collect();
    for (cid, drew) in (0..DRAWN_GLYPHS).zip(&all) {
        let (found, cost, outcome, verbs) = drew;
        assert!(*cost <= fuel, "CID {cid}: {cost} of {fuel}");
        match outcome {
            OutlineOutcome::Drawn => {
                assert!(verbs.len() <= commands, "CID {cid}: {}", verbs.len());
                assert!(found.is_some() || !exact, "CID {cid}");
            }
            OutlineOutcome::BudgetExceeded => {
                assert!(verbs.is_empty(), "CID {cid}");
                let past = (found.is_none() && *cost == fuel) || *cost > commands;
                assert!(past || !exact, "CID {cid}: {found:?} {cost}");
            }
            _ => assert!(verbs.is_empty(), "CID {cid}"),
        }
        assert_eq!(draw(cid), *drew, "CID {cid}");
    }
    all
}

/// `program` opened within `bounds` ([`Face::open`]), and what it spent of them, its
/// memory and its work: no more than they hold; refused, none of the memory, and
/// refused for the work, all of it.
#[cfg(feature = "programs")]
fn opened(program: &[u8], bounds: Bounds) -> (Result<Face, Refusal>, (usize, u64)) {
    opened_under(program, bounds, &Caps::DEFAULT)
}

/// [`opened`], under `caps`.
#[cfg(feature = "programs")]
fn opened_under(
    program: &[u8],
    bounds: Bounds,
    caps: &Caps,
) -> (Result<Face, Refusal>, (usize, u64)) {
    let mut budget = bounds.budget();
    let face = Face::open(program.to_vec(), b"Fix", caps, &mut budget);
    let used = spent(&budget);
    assert!(used.0 <= bounds.memory && used.1 <= bounds.work, "{used:?}");
    match &face {
        Ok(_) => {}
        Err(Refusal::Capped) => assert_eq!(used, (0, bounds.work)),
        Err(refused) => assert_eq!(used.0, 0, "{refused:?}"),
    }
    (face, used)
}

/// What `face`'s keys hold, where it opened as a CFF program.
#[cfg(feature = "programs")]
fn seen_of(face: &Result<Face, Refusal>) -> Option<Seen<'_>> {
    let (keys, _) = face.as_ref().ok()?.keys()?;
    Some(keys.seen())
}

/// `program` as a symbolic simple font's `/FontFile3`, read within the default bounds
/// with a sink and with none: the same font, charged the same, its cost what's charged
/// to the memory; or the same error, nothing charged. Its program is read where `face`,
/// its opening alone, opened, and refused as that was; `ProgramDeparture` is told once
/// where the face departs, and never else.
#[cfg(feature = "programs")]
fn told_alike(program: &[u8], face: &Result<Face, Refusal>) {
    let font = dict! {
        "Subtype" => Object::name("Type1"), "BaseFont" => Object::name("Fix"),
        "FontDescriptor" => dict! { "Flags" => 4, "FontFile3" => Object::reference(5) },
    };
    let stream = Stream::new(dict! {}, program.to_vec());
    let objects = BTreeMap::from([
        (ObjectId::new(1, 0), Object::from(font)),
        (ObjectId::new(5, 0), Object::from(stream)),
    ]);
    let dict = objects[&ObjectId::new(1, 0)].as_dict().unwrap();
    let (mut quiet, mut heard) = (Budget::default(), Budget::default());
    let unheard = Font::read(Map(&objects), dict, Rules::Pdfium, &mut quiet, &mut ());
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let read = Font::read(Map(&objects), dict, Rules::Pdfium, &mut heard, &mut told);
    assert_eq!(said(&read), said(&unheard));
    assert_eq!(spent(&heard), spent(&quiet));
    match &read {
        Ok(font) => assert_eq!(heard.memory_used(), font.cost()),
        Err(_) => assert_eq!(spent(&heard), (0, 0)),
    }
    let program = read.as_ref().map(Font::program);
    match face {
        Ok(_) => assert_eq!(program, Ok(crate::FontProgram::Read)),
        Err(Refusal::Malformed) => assert_eq!(program, Ok(crate::FontProgram::Malformed)),
        Err(Refusal::Capped) => assert_eq!(program, Ok(crate::FontProgram::Capped)),
        Err(Refusal::Budget(_)) => assert!(matches!(program, Err(Error::Budget(_)))),
    }
    let departs = told.iter().filter(|(_, f)| *f == Fault::ProgramDeparture);
    let departs = departs.count();
    assert_eq!(departs, usize::from(face.as_ref().is_ok_and(Face::departs)));
}

/// `seen`, the keys read of `cff` (bare where `bare` says), against cff-font's own
/// reading of it as PDFium's, within the default bounds: a CIDFont where that is one,
/// departing where it told a fault; each glyph's name its glyph's, a standard string or
/// one within `cff`, a name-keyed glyph's by its SID and a CIDFont's by its CID read as
/// one, but a bare CIDFont's, which have none; an encoding's charmap for a name-keyed
/// font alone, where PDFium makes one, its ID Adobe's for it and each code's glyph
/// cff-font's; a bare CIDFont's table of CIDs, each its first glyph,
/// and none else; each Standard Encoding code's component the first glyph named by
/// its SID, a CIDFont's given it as a CID; and every code's, CID's and component's
/// glyph one the font has.
#[cfg(feature = "programs")]
fn as_its_font(seen: &Seen<'_>, cff: &[u8], bare: bool) {
    use cff_font::{FontSet, Reading, Sid};
    let mut within = cff_font::Budget::new(crate::cff::limits(&Budget::default()));
    let mut first = None;
    let set = FontSet::read(cff, &mut within, &mut first).expect("its keys were read");
    let font = set.font_as(0, Reading::Pdfium, &mut within, &mut first);
    let font = font.expect("its keys were read");
    let (charset, glyphs) = (font.charset(), font.glyph_count());
    assert_eq!(seen.keyed, font.is_cid());
    assert_eq!(seen.departs, first.is_some());
    let by_cid = bare && seen.keyed;
    let name = |gid: u16| match (by_cid, seen.keyed) {
        (true, _) => None,
        (false, true) => font.string(Sid::new(charset.cid(gid)?)),
        (false, false) => font.glyph_name(gid),
    };
    let gids = 0..u16::try_from(glyphs).unwrap_or(u16::MAX);
    let named: Vec<(u32, &[u8])> = gids
        .filter_map(|gid| Some((u32::from(gid), name(gid)?)))
        .collect();
    let kept: Vec<(u32, &[u8])> = (seen.names.iter())
        .map(|&(gid, name)| match name {
            Name::Standard(sid) => (gid, sid.standard().expect("a standard string")),
            Name::At { at, len } => {
                let name = cff.get(at..at.saturating_add(len));
                (gid, name.expect("a name within the program"))
            }
        })
        .collect();
    assert_eq!(kept, named);
    let below = |gid: u32| usize::try_from(gid).is_ok_and(|gid| gid < glyphs);
    // The encoding's charmap, where PDFium makes one: of format 0 always, of format 1
    // of a range or more, and of a predefined encoding that gives a code a glyph; its
    // ID the predefined one's, else 2; each code's glyph cff-font's.
    match (font.encoding(), seen.encoding) {
        (Some(encoding), kept) => {
            assert!(!seen.keyed);
            let gid = |code: u8| encoding.gid(code).map_or(0, u32::from);
            let (charmapped, id) = match encoding.format() {
                cff_font::EncodingFormat::Format0 => (true, 2),
                cff_font::EncodingFormat::Format1 => (encoding.entries() > 0, 2),
                cff_font::EncodingFormat::Predefined(predefined) => (
                    (0..=u8::MAX).any(|code| gid(code) != 0),
                    predefined.id().into(),
                ),
                other => panic!("{other:?}"),
            };
            let made = kept.map(|(id, codes)| (id, codes.to_vec()));
            let codes: Vec<u32> = (0..=u8::MAX).map(gid).collect();
            assert_eq!(made, charmapped.then_some((id, codes)));
            if let Some((_, codes)) = kept {
                assert!(codes.iter().all(|&gid| below(gid)), "{codes:?}");
            }
        }
        (None, kept) => assert!(seen.keyed && kept.is_none()),
    }
    match seen.cids {
        Some(cids) => {
            assert!(by_cid && cids.len() <= 1 << 16);
            assert!(
                cids.last().is_some_and(Option::is_some),
                "to the last CID given"
            );
            for (cid, &gid) in cids.iter().enumerate() {
                assert_eq!(gid, charset.cid_to_gid(cid as u16), "CID {cid}");
                assert!(gid.is_none_or(|gid| below(gid.into())));
            }
        }
        None => assert!(!by_cid),
    }
    for (code, &gid) in seen.seac.iter().enumerate() {
        let sid = cff_font::PredefinedEncoding::Standard.sid(code as u8);
        let first = match seen.keyed {
            true => charset.cid_to_gid(sid.get()),
            false => charset.sid_to_gid(sid),
        };
        assert_eq!(gid, first, "code {code}'s component");
        assert!(gid.is_none_or(|gid| below(gid.into())));
    }
    font.release(&mut within);
}

#[cfg(test)]
mod tests {
    use pdf_fixtures::fixture::{self, Body, Xref};

    use super::*;

    /// A mutation of `seed`, from `random`, as a fuzzer might make it.
    fn mutated(seed: &[u8], random: &mut impl FnMut() -> usize) -> Vec<u8> {
        const PIECES: [&[u8]; 32] = [
            b"[",
            b"]",
            b"<<",
            b">>",
            b"/Widths",
            b"/FirstChar",
            b"/Differences",
            b"/DescendantFonts",
            b"/ToUnicode",
            b"/UseCMap",
            b"/W",
            b"/CharProcs",
            b"/Encoding",
            b"begincodespacerange",
            b"endcidrange",
            b"3 0 R",
            b"{",
            b"}",
            b"(",
            b")",
            b"<",
            b">",
            b"[",
            b"/",
            b"%",
            b" ",
            b"\n",
            b"1 ",
            b"eexec",
            b"/CharStrings",
            b" RD ",
            b"/lenIV",
        ];
        let mut data = seed.to_vec();
        for _ in 0..1 + random() % 4 {
            let at = random() % (data.len() + 1);
            let end = match random() % 3 {
                0 => at,
                _ => data.len().min(at + 1 + random() % 8),
            };
            let piece: &[u8] = match random() % 3 {
                1 => &[],
                _ => PIECES[random() % PIECES.len()],
            };
            data.splice(at..end, piece.iter().copied());
        }
        data
    }

    fn generator(mut state: u64) -> impl FnMut() -> usize {
        move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as usize
        }
    }

    #[test]
    fn mutated_seeds_keep_every_promise() {
        let mut random = generator(0x5EED);
        let mut found = 0;
        for seed in fixtures() {
            found += usize::from(scan(&seed, &mut Budget::default()).is_some());
            type1(&seed);
            names(&seed);
            written(&seed);
            fonts(&seed);
            shown(&seed);
            for _ in 0..50 {
                let data = mutated(&seed, &mut random);
                type1(&data);
                names(&data);
                written(&data);
                fonts(&data);
                shown(&data);
            }
        }
        assert!(found >= 4, "the seeds hold programs that read: {found}");
    }

    /// Each kind of font among the seeds reads.
    #[test]
    fn the_fonts_among_the_seeds_read() {
        for seed in font_fixtures() {
            assert!(fonts(&seed), "{}", seed.escape_ascii());
        }
    }

    /// What each page's content among the seeds shows: strings, in each font.
    #[test]
    fn the_contents_among_the_seeds_show_strings() {
        let shows: Vec<usize> = content_fixtures().iter().map(|seed| shown(seed)).collect();
        assert_eq!(shows, [5, 5, 41, 6, 3]);
    }

    /// A self-recursive form with two `/X Do` calls that exhausts `SHOWN_BUDGET` along the
    /// first branch still leaves budget for the second branch within less; `shown` must
    /// not assert subsequence monotonicity in that case. Its memory, beside the form's
    /// content and the steps, held once, is spent on the strings, `A`s and `B`s as it
    /// goes down and back up the first branches, until a string past it stops the walk.
    #[test]
    fn shown_recursive_form_exhausting_budget_keeps_every_promise() {
        let mut content = b"/H 9 Tf (A) Tj /X Do (B) Tj /X Do ".to_vec();
        content.resize(3_181, b' ');
        assert_eq!(shown(&content), 953);
    }

    /// A form drawn within itself twice that shows nothing, which no memory it keeps
    /// bounds, is drawn until `SHOWN_BUDGET`'s work is spent.
    #[test]
    fn shown_recursive_form_showing_nothing_ends_on_the_work() {
        assert_eq!(shown(b"/X Do /X Do "), 0);
    }

    /// A seed's objects as a file, each stream's data as it is; a seed that's no such
    /// thing as it is.
    fn file_of(seed: &[u8]) -> Vec<u8> {
        let bodies: Vec<(u32, Body)> = (objects_of(seed).iter())
            .map(|(id, object)| {
                let body = match object.as_stream() {
                    Some(Stream { dict, data, .. }) => {
                        Body::stream(dict.clone(), data.bytes().unwrap_or_default())
                    }
                    None => Body::Object(object.clone()),
                };
                (id.number, body)
            })
            .collect();
        fixture::file("1.7", &bodies, dict! {}, Xref::Table)
    }

    /// Each kind of font among the seeds, as a file over a reading, reads as it does in a
    /// map; and the same bytes after a mutation keep every promise.
    #[test]
    fn files_read_alike_through_a_reading_and_a_map() {
        use pdf_structure::read::{Options, Reading};

        let mut random = generator(0xF11E5);
        for seed in font_fixtures() {
            let objects = objects_of(&seed);
            let dict = objects[&ObjectId::new(1, 0)].as_dict().unwrap();
            let mut budget = BUDGET.budget();
            let in_map = Font::read(Map(&objects), dict, Rules::Pdfium, &mut budget, &mut ());

            let file = file_of(&seed);
            let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
            let dict = reading.get(ObjectId::new(1, 0)).unwrap().as_dict().unwrap();
            let mut read = BUDGET.budget();
            let in_file = Font::read(&reading, dict, Rules::Pdfium, &mut read, &mut ());
            assert_eq!(said(&in_file), said(&in_map), "{}", seed.escape_ascii());
            assert_eq!(spent(&read), spent(&budget));
            assert!(
                over(&reading, reading.ids()) >= 1,
                "{}",
                seed.escape_ascii()
            );

            for _ in 0..20 {
                let data = mutated(&file, &mut random);
                if let Ok(reading) = Reading::open(&data[..], &Options::DEFAULT) {
                    over(&reading, reading.ids());
                }
            }
        }
    }

    /// A font whose Type 1 program is past its budget's work keeps every promise, its
    /// program refused for the budget and told so, and the program itself keeps the
    /// scan's.
    #[cfg(feature = "programs")]
    #[test]
    fn a_program_past_its_cap_keeps_every_promise() {
        let program = type1_lookups_program(3000);
        let font: &[u8] = b"<< /Subtype /Type1 /BaseFont /Fix /FirstChar 32 /Widths [250 300] \
            /FontDescriptor << /Flags 32 /FontFile 5 0 R >> >>";
        let seed = parts(&[font, b"", b"", b"", &program, b""]);
        assert!(fonts(&seed));
        type1(&program);
        let objects = objects_of(&seed);
        let dict = objects[&ObjectId::new(1, 0)].as_dict().unwrap();
        let mut budget = BUDGET.with_work(1 << 16).budget();
        let mut told = Vec::new();
        let read = Font::read(Map(&objects), dict, Rules::Pdfium, &mut budget, &mut told);
        assert_eq!(read.unwrap().program(), crate::FontProgram::Capped);
        let told: Vec<Fault> = told.into_iter().map(|(_, fault)| fault).collect();
        assert_eq!(told, [Fault::ProgramCapped]);
    }

    /// The CFF keys body ([`cff_keys`]) keeps every promise on the CFF programs built by
    /// hand, the probes of a program's keys and of how its charstrings draw among them,
    /// and on an accented character's font, within each of the sixteen small bounds an
    /// input's last byte picks, which come to each outcome: opened, refused as
    /// malformed, and refused for the work and for the memory, as [`KEYS_WORKS`] and
    /// [`KEYS_MEMORIES`] say; their glyphs drawn within each of the sixteen small fuels
    /// and commands that byte picks, which come to each outcome too: drawn the same,
    /// past the fuel, and past the commands an outline keeps, as [`DRAW_FUELS`] and
    /// [`DRAW_COMMANDS`] say; and on their bytes changed.
    #[cfg(feature = "programs")]
    #[test]
    fn the_cff_keys_body_keeps_its_promises() {
        let smalls: Vec<Bounds> = (0..16).map(keys_bounds).collect();
        let caps: Vec<(usize, usize)> = (0..16).map(|level| draw_caps(level << 4)).collect();
        let (mut came, mut opened_in) = ([0; 4], [0; 16]);
        let mut draws = Draws::default();
        let programs = cff_fixtures()
            .into_iter()
            .chain([crate::fixture::seac_cff_program(8)]);
        let programs: Vec<Vec<u8>> = programs.collect();
        for program in &programs {
            for outcomes in keys_within(program, &smalls, &caps, &mut draws) {
                // What opens within the most of each opens within 2,048 units of work and
                // 512 KiB, and nothing within the least work or the least memory.
                assert_eq!(outcomes[0b0101].is_ok(), outcomes[0].is_ok());
                assert!(outcomes[0b0011].is_err() && outcomes[0b1100].is_err());
                for (mode, outcome) in outcomes.into_iter().enumerate() {
                    opened_in[mode] += usize::from(outcome.is_ok());
                    came[match outcome {
                        Ok(()) => 0,
                        Err(Refusal::Malformed) => 1,
                        Err(Refusal::Capped) => 2,
                        Err(Refusal::Budget(_)) => 3,
                    }] += 1;
                }
            }
        }
        assert!(came.iter().all(|&n| n > 0), "{came:?}");
        // Some, not all, within 512 units of work, and within 4 KiB.
        for some in [0b0010, 0b1000] {
            assert!(
                (1..opened_in[0]).contains(&opened_in[some]),
                "{opened_in:?}"
            );
        }
        // Each glyph drawn within its own fuel came to one of the three within each of
        // the small fuels and commands, and each of the three was come to.
        let Draws {
            whole,
            within,
            short,
            capped,
        } = draws;
        assert_eq!(whole, within + short + capped, "{draws:?}");
        assert!(within > 0 && short > 0 && capped > 0, "{draws:?}");
        let mut random = generator(0xCFF_4E75);
        let mut opened = 0;
        for program in &programs {
            for _ in 0..8 {
                let mut data = program.clone();
                for _ in 0..1 + random() % 4 {
                    let at = random() % data.len();
                    data[at] = random() as u8;
                }
                if random().is_multiple_of(4) {
                    data.truncate(random() % data.len());
                }
                opened += cff_keys(&data);
            }
        }
        assert!(opened > 0);
    }

    /// A program past the CFF keys body's most ([`KEYS_MOST`]), a font of 65,535
    /// glyphs, is refused there for the work, and the body opens it within its small
    /// bounds alone, and within none of them.
    #[cfg(feature = "programs")]
    #[test]
    fn the_cff_keys_body_opens_no_program_past_its_most() {
        let program = crate::fixture::seac_cff_program(u16::MAX);
        let (face, used) = opened(&program, KEYS_MOST);
        assert_eq!(face.err(), Some(Refusal::Capped));
        assert_eq!(used, (0, KEYS_MOST.work));
        let (face, _) = opened(&program, Bounds::DEFAULT.with_work(KEYS_MOST.work * 2));
        assert!(face.is_ok());
        assert_eq!(cff_keys(&program), 0);
    }

    #[test]
    fn random_bytes_keep_every_promise() {
        let mut random = generator(0xB17E5);
        for _ in 0..2_000 {
            let data: Vec<u8> = (0..random() % 64).map(|_| random() as u8).collect();
            type1(&data);
            names(&data);
            written(&data);
            fonts(&data);
            shown(&data);
        }
    }

    /// `PDF_FONTS_FUZZ_SEEDS` names a folder: writes the seeds there, a font's also as
    /// a file, for the fuzzer to begin from (`just fuzz fonts`).
    #[test]
    #[ignore = "needs PDF_FONTS_FUZZ_SEEDS, a folder to write the seeds to"]
    fn the_seeds_are_written() {
        let dir =
            std::env::var_os("PDF_FONTS_FUZZ_SEEDS").expect("PDF_FONTS_FUZZ_SEEDS names a folder");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for (i, seed) in fixtures().into_iter().enumerate() {
            std::fs::write(dir.join(format!("seed-{i}")), seed).unwrap();
        }
        for (i, seed) in font_fixtures().into_iter().enumerate() {
            std::fs::write(dir.join(format!("file-{i}")), file_of(&seed)).unwrap();
        }
    }

    /// An input of `program` whole, face `face`, naming `glyph` ([`embed`]).
    #[cfg(feature = "embed")]
    fn whole(program: &[u8], face: u8, glyph: u16) -> Vec<u8> {
        [&[0, face][..], &glyph.to_be_bytes(), program].concat()
    }

    /// An input of `table` as the fixture program's table `tag`, naming `glyph`
    /// ([`embed`]).
    #[cfg(feature = "embed")]
    fn spliced(tag: &[u8; 4], table: &[u8], glyph: u16) -> Vec<u8> {
        let pick = TABLES.iter().position(|t| t == tag).unwrap() as u8;
        [&[1, pick][..], &glyph.to_be_bytes(), table].concat()
    }

    /// An input of `cff` as the `CFF ` of a program made to fit it, of the units an em
    /// its matrix draws it at and [`LICENCES`]' licence `licence`, naming `glyph`
    /// ([`embed`]).
    #[cfg(feature = "embed")]
    fn as_cff(cff: &[u8], licence: u8, glyph: u16) -> Vec<u8> {
        [&[3, licence << 1][..], &glyph.to_be_bytes(), cff].concat()
    }

    /// [`as_cff`], its program of 1,000 units an em whatever the `CFF `'s matrix says.
    #[cfg(feature = "embed")]
    fn as_cff_at_1000(cff: &[u8], licence: u8, glyph: u16) -> Vec<u8> {
        [&[3, 1 | licence << 1][..], &glyph.to_be_bytes(), cff].concat()
    }

    /// `input` within the bounds of the levels given ([`bounds`]): its work's, its
    /// memory's and a stream's bytes', each 0, the most, to 3.
    #[cfg(feature = "embed")]
    fn within(mut input: Vec<u8>, work: u8, memory: u8, stream: u8) -> Vec<u8> {
        input[0] |= work << 2 | memory << 4 | stream << 6;
        input
    }

    /// pdf-fonts' bare CFF of four glyphs, `.notdef`, the space, `A` and `g`, the
    /// space's and `A`'s charstrings `space` and `a`, its local subroutines `subrs`,
    /// its Top DICT's first entries `first` and its set of `fonts` fonts.
    #[cfg(feature = "embed")]
    fn bare_cff(space: &[u8], a: &[u8], subrs: &[Vec<u8>], first: &[u8], fonts: usize) -> Vec<u8> {
        use crate::fixture::{cff_with, cs};
        let line = [cs(&[0, 0]), vec![21], cs(&[10, 10]), vec![5, 14]].concat();
        let charstrings = [vec![14], space.to_vec(), a.to_vec(), line];
        cff_with(&charstrings, &[1, 34, 72], subrs, first, fonts)
    }

    /// `outcome`, a budget's running out but for the counts it gives, which hold to the
    /// bounds it names ([`embed`]'s own promise): the seeds' outcomes name the bound.
    #[cfg(feature = "embed")]
    fn bound(outcome: Result<usize, crate::embed::Error>) -> Result<usize, crate::embed::Error> {
        use crate::embed::Error::Budget;
        use pdf_objects::limits::BudgetExhausted::{Memory, Work};
        match outcome {
            Err(Budget(Work { limit, .. })) => Err(Budget(Work {
                used: 0,
                requested: 0,
                limit,
            })),
            Err(Budget(Memory { limit, .. })) => Err(Budget(Memory {
                used: 0,
                requested: 0,
                limit,
            })),
            outcome => outcome,
        }
    }

    /// The fixture program's table `tag`.
    #[cfg(feature = "embed")]
    fn fixture_table(tag: &[u8; 4]) -> Vec<u8> {
        let tables = crate::fixture::truetype_tables();
        tables.into_iter().find(|t| &t.0 == tag).unwrap().1
    }

    /// `font`'s program with its table `tag` made what `change` makes of it.
    #[cfg(feature = "embed")]
    fn changed(
        font: &pdf_fixtures::font::TrueType,
        tag: &[u8; 4],
        change: impl FnOnce(&mut Vec<u8>),
    ) -> Vec<u8> {
        use pdf_fixtures::font::{TRUETYPE, sfnt};
        let mut tables = font.tables();
        let table = tables.iter_mut().find(|t| &t.0 == tag).unwrap();
        change(&mut table.1);
        sfnt(TRUETYPE, &tables)
    }

    /// The programs the embedding's fuzzing begins from ([`embed`]), each named, with
    /// what it comes to: pdf-fixtures' programs and this crate's, whole, each of the
    /// fixture program's tables, and the sample's it hasn't, spliced; and programs built
    /// to be hostile, each refused for what it holds or cut where it can be.
    #[cfg(feature = "embed")]
    fn embed_seeds() -> Vec<(&'static str, Vec<u8>, Result<usize, crate::embed::Error>)> {
        use crate::embed::Error::*;
        use pdf_fixtures::font::{self, Glyph, Os2, TrueType};

        let sample = font::sample(1000);
        let with = |change: &dyn Fn(&mut TrueType)| {
            let mut font = font::sample(1000);
            change(&mut font);
            font.build()
        };
        let licence = |fs_type: u16| {
            with(&|font| {
                let mut os2 = Os2::new(1000);
                os2.fs_type = fs_type;
                font.os2 = Some(os2);
            })
        };
        // Text after the program, which the input's tail is.
        let text = "Ag \u{1DE} \u{4E2D}\u{1D11E}".as_bytes();
        let mut seeds = vec![
            (
                "sample",
                [&whole(&sample.build(), 0, 2), text].concat(),
                Ok(9),
            ),
            (
                "sample-2048",
                whole(&font::sample(2048).build(), 0, 320),
                Ok(9),
            ),
            (
                "format-4",
                whole(&with(&|font| font.format_12 = false), 0, 0),
                Ok(9),
            ),
            (
                "format-12",
                whole(&with(&|font| font.format_4 = false), 0, 6),
                Ok(9),
            ),
            (
                "named-glyphs",
                whole(
                    &with(&|font| {
                        font.post.names = true;
                        font.long_loca = true;
                        font.hinting = false;
                    }),
                    0,
                    8,
                ),
                Ok(9),
            ),
            ("restricted", whole(&licence(0x0002), 0, 2), Ok(5)),
            ("whole", whole(&licence(0x0100), 0, 2), Ok(9)),
            ("bitmaps-only", whole(&licence(0x0200), 0, 2), Ok(5)),
            (
                "no-os2",
                whole(
                    &with(&|font| {
                        font.os2 = None;
                        font.mac_style = 2;
                        font.post.fixed_pitch = true;
                        font.post.italic_angle = -12 << 16;
                    }),
                    0,
                    3,
                ),
                Ok(9),
            ),
            (
                "old-os2",
                whole(
                    &with(&|font| {
                        let mut os2 = Os2::new(1000);
                        (os2.version, os2.weight, os2.family_class) = (1, 700, 0x0105);
                        font.os2 = Some(os2);
                    }),
                    0,
                    4,
                ),
                Ok(9),
            ),
            (
                "fewer-metrics",
                whole(&with(&|font| font.long_metrics = Some(3)), 0, 300),
                Ok(9),
            ),
            (
                "collection",
                whole(
                    &font::collection(&[sample.build(), font::sample(2048).build()]),
                    1,
                    2,
                ),
                Ok(9),
            ),
            ("past-the-glyphs", whole(&sample.build(), 0, 321), Ok(8)),
            ("past-the-most", whole(&sample.build(), 0, u16::MAX), Ok(8)),
            ("fixture", whole(&truetype_program(), 0, 5), Ok(9)),
            (
                "composite-bomb",
                whole(&composite_bomb_program(), 0, 1),
                Ok(9),
            ),
            (
                "composite-of",
                whole(&composite_of_program(2, 3, 2), 0, 2),
                Ok(9),
            ),
            (
                "opentype",
                whole(
                    &opentype_program(OpenType {
                        post_names: false,
                        cmap: true,
                    }),
                    0,
                    1,
                ),
                Ok(9),
            ),
            // Its `CFF `'s four glyphs where its `maxp` counts the TrueType program's.
            (
                "loca-past-end",
                whole(&loca_past_end_program(), 0, 1),
                Err(Malformed { table: "maxp" }),
            ),
        ];

        // A composite naming every glyph number, in a program of 65,535 glyphs.
        let mut most = TrueType::new(1000);
        let mut composite = vec![0xFF, 0xFF, 0, 0, 0, 0, 0, 100, 0, 100];
        for glyph in 0..=u16::MAX {
            let flags: u16 = if glyph < u16::MAX { 0x0022 } else { 0x0002 };
            composite.extend(flags.to_be_bytes());
            composite.extend(glyph.to_be_bytes());
            composite.extend([0, 0]);
        }
        most.glyph(Glyph::Raw(composite), 500);
        while most.glyphs.len() < 65_535 {
            most.glyph(Glyph::Empty, 500);
        }
        let malformed = |table| Err(Malformed { table });
        seeds.push((
            "every-component",
            whole(&most.build(), 0, 1),
            malformed("glyf"),
        ));

        // `name` tables a subset couldn't write: a record past 65,535 bytes, more
        // records than a table holds, and strings past 65,535 bytes together.
        let storage: Vec<u8> = (0..=0xFFFFu32).map(|i| (i % 251) as u8).collect();
        let kept = |id: u16, length: u16, offset: u16| [3, 1, 0x409, id, length, offset];
        let names = [
            ("past-the-end", vec![kept(1, 1, 0xFFFF)], &storage[..]),
            ("records", [kept(1, 2, 0)].repeat(5461), &storage[..2]),
            (
                "strings",
                vec![kept(1, 40_000, 0), kept(4, 30_000, 35_535)],
                &storage[..],
            ),
        ];
        for (name, records, storage) in names {
            let table = font::name_table(&records, storage);
            seeds.push((name, spliced(b"name", &table, 1), malformed("name")));
        }

        // A `loca` placing every even glyph on all of `glyf`, every odd one backwards.
        let glyf = fixture_table(b"glyf").len() as u32;
        let zigzag: Vec<u8> = (0..7u32)
            .flat_map(|i| (if i % 2 == 0 { 0 } else { glyf }).to_be_bytes())
            .collect();
        seeds.push(("zigzag", spliced(b"loca", &zigzag, 1), malformed("loca")));
        // A `loca` out of order, `A`'s end before its start, so that the glyphs on
        // each side of it take its bytes too.
        let backwards = changed(&sample, b"loca", |loca| {
            loca.as_chunks_mut::<2>().0.swap(2, 3)
        });
        seeds.push((
            "loca-out-of-order",
            whole(&backwards, 0, 3),
            malformed("loca"),
        ));
        // `loca` placing the glyphs past `B` past the end of `glyf`, and `.notdef`'s
        // start past its end, which no cut could take.
        let past = changed(&sample, b"loca", |loca| {
            let past = (u16::MAX / 2).to_be_bytes();
            loca.as_chunks_mut::<2>().0[10..].fill(past);
        });
        seeds.push(("glyf-past-the-table", whole(&past, 0, 2), malformed("loca")));
        let notdef = changed(&sample, b"loca", |loca| {
            let end = u16::from_be_bytes([loca[2], loca[3]]);
            loca[..2].copy_from_slice(&(end + 1).to_be_bytes());
        });
        seeds.push(("notdef-reversed", whole(&notdef, 0, 2), malformed("loca")));

        // Tables a cut rewrites wrong, or refuses for some glyph: an `hmtx` without
        // the last glyph's side bearing, an `hhea` past its 36 bytes, a `maxp` of
        // version 0.5, a `post` naming three glyphs; and that `post` naming them all.
        let mut fewer = font::sample(1000);
        fewer.long_metrics = Some(3);
        let bearings = changed(&fewer, b"hmtx", |hmtx| hmtx.truncate(hmtx.len() - 2));
        seeds.push(("no-bearing", whole(&bearings, 0, 320), malformed("hmtx")));
        let long = changed(&sample, b"hhea", |hhea| hhea.extend([0; 4]));
        seeds.push(("long-hhea", whole(&long, 0, 300), malformed("hhea")));
        let count = &fixture_table(b"maxp")[4..6];
        let mut maxp = 0x0000_5000u32.to_be_bytes().to_vec();
        maxp.extend(count);
        seeds.push(("maxp-0.5", spliced(b"maxp", &maxp, 1), malformed("maxp")));
        let count = u16::from_be_bytes([count[0], count[1]]);
        let post = |named: u16| {
            let mut post = 0x0002_0000u32.to_be_bytes().to_vec();
            post.extend([0; 28]);
            post.extend(named.to_be_bytes());
            post.extend((0..named).flat_map(u16::to_be_bytes));
            post
        };
        let short = post(count - 1);
        seeds.push(("post-short", spliced(b"post", &short, 1), malformed("post")));
        seeds.push(("post-names", spliced(b"post", &post(count), 1), Ok(9)));

        // Units per em outside OpenType's range, of which FreeType loads no program,
        // and each end of it.
        for (name, units, outcome) in [
            ("units-per-em-15", 15u16, malformed("head")),
            ("units-per-em-16", 16, Ok(9)),
            ("units-per-em-16384", 16_384, Ok(9)),
            ("units-per-em-16385", 16_385, malformed("head")),
        ] {
            let program = changed(&sample, b"head", |head| {
                head[18..20].copy_from_slice(&units.to_be_bytes());
            });
            seeds.push((name, whole(&program, 0, 2), outcome));
        }

        // `hhea` with no advance in `hmtx`, and one cut short.
        let mut no_advances = fixture_table(b"hhea");
        no_advances[34..36].fill(0);
        seeds.push((
            "no-advances",
            spliced(b"hhea", &no_advances, 1),
            malformed("hhea"),
        ));
        let short = &fixture_table(b"hhea")[..30];
        seeds.push(("cut-short", spliced(b"hhea", short, 1), malformed("hhea")));

        // A format 12 `cmap` claiming 2^32 - 1 groups, of which it holds one.
        let mut cmap = [0u16, 1, 3, 10].map(u16::to_be_bytes).concat();
        cmap.extend(12u32.to_be_bytes());
        cmap.extend([12u16, 0].map(u16::to_be_bytes).concat());
        cmap.extend(
            [28, 0, u32::MAX, 0x41, 0x5A, 1]
                .map(u32::to_be_bytes)
                .concat(),
        );
        seeds.push(("groups", spliced(b"cmap", &cmap, 1), Ok(9)));

        // A collection whose one face is the collection itself.
        let mut ring = b"ttcf".to_vec();
        ring.extend([0x0001_0000u32, 1, 0].map(u32::to_be_bytes).concat());
        seeds.push(("collection-loop", whole(&ring, 0, 1), Err(NotSfnt)));

        // Each of the fixture program's tables as itself, and the sample's others.
        for (tag, table) in crate::fixture::truetype_tables() {
            seeds.push(("fixture", spliced(&tag, &table, 2), Ok(9)));
        }
        for (tag, table) in sample.tables() {
            if [*b"name", *b"OS/2", *b"cvt ", *b"fpgm", *b"prep"].contains(&tag) {
                seeds.push(("sample", spliced(&tag, &table, 2), Ok(9)));
            }
        }

        // The fixture's glyph 2 a composite whose first component is flagged for a
        // 24-bit glyph: glyph 0 scaled to nothing, then glyph 0 as it is, as the
        // subsetter and FreeType read it, two bytes a glyph, in 26 bytes, which the cut
        // keeps. read-fonts takes three for the first's glyph and so the second from a
        // byte on, a component placed by matching points, whose last byte the cut hasn't:
        // the program given draws two components read so, and the cut one. The words:
        // a composite, its box unused; bit 13, more to come, a scale, words, x and y,
        // of glyph 0; and the last, x and y in bytes, of glyph 0, then padding.
        let mut glyf = fixture_table(b"glyf");
        let wide: [u16; 15] = [0xFFFF, 0, 0, 0, 0, 0x202B, 0, 0, 0, 0, 0x0002, 0, 0, 0, 0];
        glyf.splice(68..98, wide.iter().flat_map(|word| word.to_be_bytes()));
        glyf[98..108].fill(0);
        seeds.push(("wide-component", spliced(b"glyf", &glyf, 2), Ok(9)));
        seeds.extend(cff_seeds());
        seeds
    }

    /// The seeds whose outlines are CFF's ([`embed_seeds`]): pdf-fixtures' programs,
    /// each keying, with subroutines and without, their `FontMatrix` in the Top DICT
    /// and in the Font DICTs, as a `CFF ` table and some whole, and this crate's; each
    /// licence; each bound reached at `open` or at a write; a `FontMatrix` drawing at
    /// other than the `head`'s units per em; and programs built to be hostile, each
    /// refused for what it holds, or for the work it would take.
    #[cfg(feature = "embed")]
    fn cff_seeds() -> Vec<(&'static str, Vec<u8>, Result<usize, crate::embed::Error>)> {
        use crate::embed::Error::{self as Refused, Charstring, Malformed};
        use crate::embed::{Glyphs, Options, Program, write};
        use crate::fixture::cs;
        use pdf_fixtures::font::{self, Cff, CffKeying, OTTO};
        use pdf_objects::limits::BudgetExhausted::{Memory, Work};

        let table = |font: &font::TrueType, keying, subrs| {
            let tables = font.cff_tables(Cff { keying, subrs });
            tables.into_iter().find(|t| &t.0 == b"CFF ").unwrap().1
        };
        let cids = |matrix_in_font_dicts| CffKeying::Cids {
            font_dicts: 2,
            matrix_in_font_dicts,
        };
        let mut seeds = Vec::new();
        for (name, font) in [
            ("cff-sample", font::sample(1000)),
            ("cff-sample-2048", font::sample(2048)),
            ("cff-latin", font::latin(1000)),
        ] {
            let mut keyings = vec![CffKeying::Names, cids(false)];
            if font.units_per_em != 1000 {
                keyings.push(cids(true));
            }
            for keying in keyings {
                for subrs in [false, true] {
                    let cff = table(&font, keying, subrs);
                    seeds.push((name, as_cff(&cff, 0, 2), Ok(9)));
                }
            }
        }
        let sample = font::sample(1000);
        let names = table(&sample, CffKeying::Names, true);
        let text = "Ag \u{1DE} \u{4E2D}\u{1D11E}".as_bytes();
        let build = |keying, subrs| sample.build_cff(Cff { keying, subrs });
        let cff_collection = font::collection(&[
            build(CffKeying::Names, true),
            font::sample(2048).build_cff(Cff {
                keying: cids(true),
                subrs: false,
            }),
        ]);
        seeds.extend([
            (
                "cff-sample-whole",
                [&whole(&build(CffKeying::Names, true), 0, 2), text].concat(),
                Ok(9),
            ),
            (
                "cff-sample-cids-whole",
                whole(&build(cids(false), false), 0, 320),
                Ok(9),
            ),
            // A collection of two faces whose outlines are CFF's, each face of it.
            ("cff-collection-0", whole(&cff_collection, 0, 2), Ok(9)),
            ("cff-collection-1", whole(&cff_collection, 1, 2), Ok(9)),
            ("cff-program", as_cff(&cff_program(), 0, 3), Ok(9)),
            (
                "cff-program-names",
                whole(
                    &opentype_program(OpenType {
                        post_names: true,
                        cmap: true,
                    }),
                    0,
                    2,
                ),
                Ok(9),
            ),
            // A CIDFont whose charset gives two glyphs one CID: read with a fault.
            (
                "cid-twice",
                whole(
                    &opentype_cid_program(OpenType {
                        post_names: false,
                        cmap: true,
                    }),
                    0,
                    1,
                ),
                Err(Malformed { table: "CFF " }),
            ),
            (
                "cid-twice-cff",
                as_cff(&cid_cff_program(), 0, 1),
                Err(Malformed { table: "CFF " }),
            ),
            // Its licence: embedded whole, then restricted to its owner's leave and to
            // its bitmaps, which only the right writes.
            ("cff-whole-licence", as_cff(&names, 1, 2), Ok(9)),
            ("cff-restricted", as_cff(&names, 2, 2), Ok(5)),
            ("cff-bitmaps-only", as_cff(&names, 3, 2), Ok(5)),
        ]);

        // A `FontMatrix` that draws the glyphs at other than the `head`'s units per em:
        // 2,048 units, in the Top DICT and in the Font DICTs, under a `head` of 1,000;
        // the default's 1,000 under one of 2,000. And the default's under 1,000 itself.
        let mismatched = Err(Malformed { table: "CFF " });
        let large = font::sample(2048);
        for keying in [CffKeying::Names, cids(true)] {
            let cff = table(&large, keying, false);
            seeds.push((
                "cff-2048-head-1000",
                as_cff_at_1000(&cff, 0, 2),
                mismatched.clone(),
            ));
        }
        let glyphs = sample.glyphs.len() as u16;
        let at_2000 = crate::fixture::opentype_around(names.clone(), glyphs, 2000, None);
        seeds.extend([
            ("cff-1000-head-2000", whole(&at_2000, 0, 2), mismatched),
            ("cff-1000-head-1000", as_cff_at_1000(&names, 0, 2), Ok(9)),
        ]);

        // Each bound: the work and the memory opening it within, and the bytes its
        // cut whole is past, or every cut is: pdf-fixtures' latin program's whole cut,
        // with subroutines, is past 2 KiB and its cuts aren't.
        let at = |work, memory, stream| within(as_cff(&names, 0, 2), work, memory, stream);
        let latin = table(&font::latin(1000), CffKeying::Names, true);
        let work = |limit| {
            let exhausted = Work {
                used: 0,
                requested: 0,
                limit,
            };
            Err(Refused::Budget(exhausted))
        };
        let memory = |limit| {
            let exhausted = Memory {
                used: 0,
                requested: 0,
                limit,
            };
            Err(Refused::Budget(exhausted))
        };
        // The licence asking it to be embedded whole, opened only within a stream.
        let whole_only = as_cff(&names, 1, 2);
        let opened = Program::open(embedded(&whole_only).0, 0).unwrap();
        let written = write(&opened, &Glyphs::new(), &Options::default()).unwrap();
        let limit = Err(Refused::Limit {
            bytes: file_bytes(&written),
            limit: STREAMS[2],
        });
        seeds.extend([
            (
                "cff-whole-licence-stream-1",
                within(whole_only.clone(), 0, 0, 1),
                Ok(9),
            ),
            (
                "cff-whole-licence-stream-2",
                within(whole_only, 0, 0, 2),
                limit,
            ),
        ]);
        seeds.extend([
            ("cff-work-1", at(1, 0, 0), Ok(9)),
            ("cff-work-2", at(2, 0, 0), work(WORKS[2])),
            ("cff-work-3", at(3, 0, 0), work(WORKS[3])),
            ("cff-memory-1", at(0, 1, 0), Ok(9)),
            ("cff-memory-2", at(0, 2, 0), memory(MEMORIES[2])),
            ("cff-memory-3", at(0, 3, 0), memory(MEMORIES[3])),
            ("cff-stream-1", at(0, 0, 1), Ok(9)),
            (
                "cff-stream-1-latin",
                within(as_cff(&latin, 0, 2), 0, 0, 1),
                Ok(5),
            ),
            ("cff-stream-2", at(0, 0, 2), Ok(0)),
            ("cff-stream-3", at(0, 0, 3), Ok(0)),
        ]);

        // Glyphs a cut can't keep: `A` using `random`, calling a subroutine by a number
        // computed as it runs, and the space an accented glyph by `seac`.
        let line =
            |end: &[u8]| [cs(&[0, 0]), vec![21], cs(&[10, 10]), vec![5], end.to_vec()].concat();
        let random = line(&[12, 23, 12, 18, 14]);
        let computed = [cs(&[0, 0]), vec![21], cs(&[-107, 0]), vec![12, 10, 10, 14]].concat();
        let subr = [cs(&[10, 10]), vec![5, 11]].concat();
        let seac = [cs(&[0, 0, 65, 103]), vec![14]].concat();
        let charstring = |glyph, why| Err(Charstring { glyph, why });
        let malformed = Err(Malformed { table: "CFF " });
        let ends = line(&[14]);
        seeds.extend([
            (
                "cff-random",
                as_cff(&bare_cff(&[14], &random, &[], &[], 1), 0, 2),
                charstring(2, "it uses `random`, whose numbers no subset can keep"),
            ),
            (
                "cff-computed-subr",
                as_cff(&bare_cff(&[14], &computed, &[subr], &[], 1), 0, 2),
                charstring(2, "a subroutine's number is computed as it runs"),
            ),
            (
                "cff-seac",
                as_cff(&bare_cff(&seac, &ends, &[], &[], 1), 0, 1),
                charstring(
                    1,
                    "it's an accented glyph by `seac`, which a CID-keyed font can't name",
                ),
            ),
            // Charstrings of Type 1; two fonts; `A` without `endchar`, read with a fault.
            (
                "cff-type-1",
                as_cff(&bare_cff(&[14], &ends, &[], &[140, 12, 6], 1), 0, 2),
                malformed.clone(),
            ),
            (
                "cff-two-fonts",
                as_cff(&bare_cff(&[14], &ends, &[], &[], 2), 0, 2),
                malformed.clone(),
            ),
            (
                "cff-no-endchar",
                as_cff(&bare_cff(&[14], &line(&[]), &[], &[], 1), 0, 2),
                malformed.clone(),
            ),
        ]);

        // A `CFF ` of 321 glyphs where its `maxp` counts 320.
        let cff = Cff {
            keying: CffKeying::Names,
            subrs: false,
        };
        let mut tables = sample.cff_tables(cff);
        let mut maxp = 0x0000_5000u32.to_be_bytes().to_vec();
        maxp.extend(320u16.to_be_bytes());
        font::set(&mut tables, *b"maxp", maxp);
        let fewer = font::sfnt(OTTO, &tables);
        seeds.push((
            "cff-more-than-maxp",
            whole(&fewer, 0, 2),
            Err(Malformed { table: "maxp" }),
        ));

        // A CIDFont's one Font DICT made empty, so with no Private DICT: its INDEX's
        // last offset its first.
        let one = CffKeying::Cids {
            font_dicts: 1,
            matrix_in_font_dicts: false,
        };
        let mut cff = table(&sample, one, false);
        let mut budget = cff_font::Budget::default();
        let set = cff_font::FontSet::read(&cff, &mut budget, ()).unwrap();
        let top = set.font(0, &mut budget, ()).unwrap();
        let operator = cff_font::dict::Operator::FdArray;
        let at = top.top_dict().integer(operator).unwrap() as usize;
        drop(top);
        let size = usize::from(cff[at + 2]);
        let last = at + 3 + size;
        cff[last..last + size - 1].fill(0);
        cff[last + size - 1] = 1;
        seeds.push(("cff-no-private", as_cff(&cff, 0, 2), malformed));

        // `A` calling a subroutine that calls the next eight times, eight deep, the
        // last running arithmetic, which no run is summed up for: 8^7 runs of it,
        // more work than an input is given.
        let leaf = [cs(&[1, 1]), vec![12, 10, 12, 18, 11]].concat();
        let subrs: Vec<Vec<u8>> = (0..8)
            .map(|k| match k {
                7 => leaf.clone(),
                _ => [[cs(&[k - 106]), vec![10]].concat().repeat(8), vec![11]].concat(),
            })
            .collect();
        let a = [
            cs(&[0, 0]),
            vec![21],
            cs(&[-107]),
            vec![10],
            cs(&[10, 10]),
            vec![5, 14],
        ];
        let chain = bare_cff(&[14], &a.concat(), &subrs, &[], 1);
        seeds.push(("cff-chain", as_cff(&chain, 0, 2), work(WORKS[0])));

        // A cut too long once its subroutines are renumbered for it: the glyphs drawn,
        // which the `cmap` maps, the 95 after `.notdef`, glyph 1's among them, without
        // the 96th, which the whole keeps. Written whole.
        let past = crate::fixture::renumbered_past_cff(97);
        seeds.push(("cff-renumbered-past", as_cff(&past, 0, 1), Ok(9)));
        seeds
    }

    /// Each program among the embedding's seeds comes to what it's built for: each
    /// fixture program written under every choice, its named glyph too, and read back,
    /// fewer where its licence restricts it or the glyph it names is past its own; each
    /// hostile one, and each a cut couldn't take whole, refused for what it holds.
    #[cfg(feature = "embed")]
    #[test]
    fn the_embed_seeds_come_to_what_they_hold() {
        for (i, (name, seed, outcome)) in embed_seeds().into_iter().enumerate() {
            assert_eq!(bound(embed(&seed)), outcome, "{i} {name}");
        }
    }

    /// `seed` changed as a fuzzer might change a program past its header: a byte set, a
    /// word set to a value at an edge, a run cut out or doubled, or its end cut off.
    #[cfg(feature = "embed")]
    fn flipped(seed: &[u8], random: &mut impl FnMut() -> usize) -> Vec<u8> {
        const WORDS: [u16; 6] = [0, 1, 0x7FFF, 0x8000, 0xFFFE, 0xFFFF];
        let mut data = seed.to_vec();
        for _ in 0..1 + random() % 3 {
            let at = HEADER + random() % data.len().saturating_sub(HEADER).max(1);
            let at = at.min(data.len());
            let end = data.len().min(at + 1 + random() % 64);
            match random() % 5 {
                0 if at < data.len() => data[at] = random() as u8,
                1 if at + 2 <= data.len() => {
                    let word = WORDS[random() % WORDS.len()].to_be_bytes();
                    data[at..at + 2].copy_from_slice(&word);
                }
                2 => drop(data.drain(at..end)),
                3 => {
                    let run = data[at..end].to_vec();
                    data.splice(at..at, run);
                }
                _ => data.truncate(at),
            }
        }
        data
    }

    /// A name-keyed CFF program as given, as `/FontFile3 /OpenType` beside the font
    /// written of it, draws each glyph as the cut does, so that [`embed`] holds a cut's
    /// boxes to it; a CIDFont's isn't given, its CIDs not its glyphs' numbers.
    #[cfg(all(feature = "embed", feature = "programs"))]
    #[test]
    fn a_name_keyed_cff_program_given_draws_as_its_cut() {
        use crate::embed::{Glyphs, Options, Program, write};
        use pdf_fixtures::font::{Cff, CffKeying, sample};

        for (keying, given_one) in [
            (CffKeying::Names, true),
            (
                CffKeying::Cids {
                    font_dicts: 2,
                    matrix_in_font_dicts: false,
                },
                false,
            ),
        ] {
            let font = sample(2048);
            let program = Program::open(
                font.build_cff(Cff {
                    keying,
                    subrs: true,
                }),
                0,
            )
            .unwrap();
            let mut glyphs = Glyphs::new();
            let strings = drawn(&program, &mut glyphs, "Ag H\u{C4}");
            let licensed = Options {
                licensed: true,
                ..Options::default()
            };
            let cut = write(&program, &glyphs, &licensed).unwrap();
            let cut = read_back(&program, &glyphs, &strings, &cut);
            let whole = Options {
                whole: true,
                ..licensed
            };
            let written = write(&program, &glyphs, &whole).unwrap();
            let Some(given) = given(&program, 0, &written) else {
                assert!(!given_one, "{keying:?}");
                continue;
            };
            assert!(given_one, "{keying:?}");
            // `A`, `g`, `H` and `Ä`, each with an area; the space, none.
            let mut drawn = 0;
            for &glyph in glyphs.texts.keys() {
                let code = u32::from(glyph);
                let given = given.char_box(code).unwrap();
                assert_eq!(cut.char_box(code), Some(given), "glyph {glyph}");
                drawn += usize::from(given != crate::GlyphBox::default());
            }
            assert_eq!(drawn, 4);
        }
    }

    /// The embedding's seeds of a few KiB, mutated, keep every promise ([`embed`]).
    #[cfg(feature = "embed")]
    #[test]
    fn mutated_programs_keep_every_promise() {
        let mut random = generator(0xE3BED);
        let mut opened = 0;
        for (_, seed, _) in embed_seeds() {
            if seed.len() > 16 << 10 {
                continue;
            }
            for _ in 0..16 {
                opened += usize::from(embed(&flipped(&seed, &mut random)).is_ok());
            }
        }
        assert!(opened >= 100, "the mutations reach what's opened: {opened}");
    }

    /// `PDF_FONTS_FUZZ_SEEDS` names a folder: writes the embedding's seeds there, each
    /// by its number and its name, and a table's by its tag too, for the fuzzer to begin
    /// from (`just fuzz embed`).
    #[cfg(feature = "embed")]
    #[test]
    #[ignore = "needs PDF_FONTS_FUZZ_SEEDS, a folder to write the seeds to"]
    fn the_embed_seeds_are_written() {
        let dir =
            std::env::var_os("PDF_FONTS_FUZZ_SEEDS").expect("PDF_FONTS_FUZZ_SEEDS names a folder");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for (i, (name, seed, _)) in embed_seeds().into_iter().enumerate() {
            let file = match seed[0] % 4 {
                1 => {
                    let tag = TABLES[usize::from(seed[1]) % TABLES.len()];
                    let tag = String::from_utf8_lossy(&tag).replace(['/', ' '], "");
                    format!("{i:02}-{tag}-{name}")
                }
                _ => format!("{i:02}-{name}"),
            };
            std::fs::write(dir.join(file), seed).unwrap();
        }
    }
}
