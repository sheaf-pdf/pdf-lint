//! Fonts, read through pdf-fonts (ISO 32000-2, 9.5 to 9.10): each the walk
//! reached in the newest revision as one of the model's font tables, in the
//! order it reached them, read again by [`Font::read_for_text`], as fonts
//! made for text are, no program read, under pdf-fonts' caps and ISO
//! 32000-2's rules, so each entry through its chain of references (7.3.10). Its objects
//! are the file's as the predicates resolve them (a `&dyn Source`, as
//! pdf-structure resolves one), and its
//! streams' data, a `/ToUnicode`, an embedded CMap and those it uses, a
//! Type 3 font's glyphs, comes decoded from the source as a viewer takes
//! it ([`Streams::decoded`]), as a font reads a reading's ([`decoded`]),
//! the file's fonts' within one budget. A document alone gives the streams
//! it holds as bytes, as one made in memory holds them, though it gives no
//! content; a stream whose data is where its file wrote it, as a document
//! read from a file has every stream but the object streams it decoded
//! whole, it doesn't give, which leaves a font that asks one unread. What
//! the read tells is kept ([`Kept`]), each read run to its end, or to where
//! an object or a stream it reads doesn't read for what isn't the file's
//! fault, a password or a cap, after which pdf-fonts tells nothing
//! ([`Font::read`]'s errors).
//!
//! Of what it tells, what the walk can't say is a [`Rule::Font`] finding,
//! where the walk found nothing by the model's rules in that object at that
//! key, nor at a reference to the object it's of as a whole, nor, for a
//! `/DescendantFonts` that's not one CIDFont, at or inside the array
//! ([`Walk::find_told`]): each kind once in each object, whichever font's
//! read tells it, at its first place there, its value pdf-fonts' words
//! with how many times it's told there, what the walk found among them,
//! and its code the kind's ([`code`]); in the fault's object, a descriptor,
//! a CIDFont, an encoding, a CMap, else the font's, else the one the font
//! is written in, held where that is. What the check does with each kind
//! is its placement ([`placement`]). Its key is the font dictionary's key
//! the kind is about, where it's one ([`Placement::key`]), as the model's
//! `missing` is at the key, and any other at the entry or element whose
//! value holds its bytes ([`holding`]). Its path and table are those of
//! the dictionary or array its key is written in, in place too, where the
//! walk first visited it as a font table or one of what a font holds
//! ([`PARTS`]), else the object's, else the font's
//! ([`Walk::path_and_table`]). Never told: an object that doesn't read, the
//! reader's and the model's `unresolved`, or a loop of references, nor
//! what's told of a value that refers to one ([`Walk::of_the_unread`]); a
//! reference to a reference, which only PDFium's rules tell; a stream
//! through filters the reader doesn't take, as a `/ToUnicode` that doesn't
//! decode or a CMap chain that can't be read whole, which is counted; a `/UseCMap` to what
//! isn't a stream the file has, which the walk says at the `/UseCMap`; a
//! predefined CMap the reading hasn't, a name no CMap has being the model's
//! `value`; and a program's fault, as none is read. Nor is a font read
//! whose `/Subtype` names no kind of font as ISO 32000-2 and pdf-fonts both
//! read it, which pdf-fonts would read as a Type 1 font, a guess
//! ([`of_a_kind`]). What stops a font being read whole that isn't the
//! file's fault (an object that takes a password or is past a cap, streams
//! past the budget, a stream through filters the reader doesn't take, a
//! CMap chain longer than is read) is counted as not checked, once a font
//! for each, where the font, or what it's written in, is held; what was
//! read before it is found all the same.
//!
//! Before the walk, the fonts the model's `fn:FontHasLatinChars()` asks of
//! are read ([`latin`]): what a font descriptor's `/CapHeight` is required
//! by (ISO 32000-2, 9.8.1, Table 120) only a reader of its fonts can say,
//! and the predicates are given it ([`FileCx::latin`]) before any row is
//! evaluated. What's read then is the pass's after the walk, each font read
//! once.
//!
//! [`FileCx::latin`]: crate::predicate::FileCx::latin

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::mem;
use std::ops::RangeInclusive;
use std::ptr;

use pdf_arlington::Latin;
use pdf_fonts::{Error, Fault, FaultKind, Font};
use pdf_objects::limits::Budget;
use pdf_objects::{Rules, Streams, Unreadable, Why, WithStreams, access};
use unicode_script::{Script, UnicodeScript};

use super::content::times;
use super::kept::Kept;
use super::own::Own;
use super::told::{Keyed, Told, holding, written_at};
use super::{Code, Finding, Graphic, Made, NESTING, Rule, Walk};
use crate::object::{Dict, Object, ObjectId, Span, Value};
use crate::source::Source;

/// The model's font tables: what the walk reaches as one is a font, read
/// again after it. A Type 0 font's CIDFont, descriptor and CMap are read as
/// its parts, and so are a simple font's descriptor and encoding.
pub(super) const FONTS: [&str; 5] = [
    "FontType1",
    "FontTrueType",
    "FontMultipleMaster",
    "FontType3",
    "FontType0",
];

/// The model's tables of what a font holds: a descriptor of each kind, a
/// Type 0 font's descendants, its CIDFont, the CIDFont's widths and its
/// CMap, a simple font's encoding, its differences and its widths, and a
/// `/ToUnicode`. Where the walk first visits an object as one of them, or
/// as a font, is the path and table of what's found in it.
pub(super) const PARTS: [&str; 15] = [
    "FontDescriptorType1",
    "FontDescriptorTrueType",
    "FontDescriptorType3",
    "FontDescriptorCIDType0",
    "FontDescriptorCIDType2",
    "ArrayOfDescendantFonts",
    "FontCIDType0",
    "FontCIDType2",
    "ArrayOfCIDGlyphMetricsW",
    "ArrayOfCIDGlyphMetricsW2",
    "CMapStream",
    "Encoding",
    "ArrayOfDifferences",
    "ArrayOfNumbersGeneral",
    "ToUnicodeCMapStream",
];

/// The kinds of font a font dictionary's `/Subtype` names (ISO 32000-2,
/// 9.5).
const KINDS: [&[u8]; 5] = [b"Type1", b"MMType1", b"TrueType", b"Type3", b"Type0"];

/// Why a font isn't read whole, other than for the file's faults: an object
/// of it takes a password the reader wasn't given.
const LOCKED: &str = "a font with an object that takes a password";

/// Why a font isn't read whole: an object of it is past a cap the reader
/// reads under.
const CAPPED: &str = "a font with an object past a cap it's read under";

/// Why a font isn't read whole: the source didn't give an object's bytes.
const UNGIVEN: &str = "a font with an object whose bytes the source didn't give";

/// Why a font isn't read whole: an object of it doesn't read, for another
/// reason a reader gives.
const UNREAD: &str = "a font with an object that doesn't read";

/// Why a font isn't read whole: its streams decode past what's left of the
/// file's budget for fonts ([`FONT_BUDGET`]), or reading them runs out of its
/// work.
///
/// [`FONT_BUDGET`]: super::FONT_BUDGET
const BUDGET: &str = "a font whose streams decode past the file's budget for fonts' streams";

/// Why a font isn't read whole: a CMap's `/UseCMap` chain is longer than
/// pdf-fonts reads ([`CMAPS`](pdf_fonts::CMAPS)), which ISO 32000-2 doesn't
/// set.
const CMAPS: &str = "a font with a CMap chain longer than is read";

/// Why a font isn't read whole: a stream of it, a `/ToUnicode`, a CMap or a
/// glyph, is through filters the reader doesn't take ([`decoded`]).
const UNFILTERED: &str = "a font with a stream through filters the reader doesn't take";

/// Why a font isn't read whole, given what stopped its read.
fn unread(error: &Error) -> &'static str {
    match error {
        Error::Budget(_) => BUDGET,
        Error::Unreadable(unreadable) => match unreadable.why {
            Why::Locked => LOCKED,
            Why::Limit | Why::Capped | Why::Bounds => CAPPED,
            Why::Source | Why::Detached => UNGIVEN,
            _ => UNREAD,
        },
        _ => UNREAD,
    }
}

/// What the check does with a kind of pdf-fonts' fault ([`placement`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Placement {
    /// Counted as not checked, for this reason: a cap of the read's, which
    /// says nothing of the file.
    Stop(&'static str),
    /// Not found: an object that doesn't read, or a loop of references,
    /// which is the reader's, and the walk says (`unresolved`); a predefined
    /// CMap the build hasn't, which reads none, or that PDFium hasn't, of
    /// which a name that's no CMap's is the model's `value`; a program's,
    /// which isn't read; and a reference to a reference, which only PDFium's
    /// rules tell, as ISO 32000-2's, which a font is read by here, follow it
    /// (7.3.10).
    Dropped,
    /// Found at this key of the font dictionary, which the kind is about,
    /// whether or not the key is written: a fault of a key absent is told
    /// at no bytes, where the model's `missing` is at the key.
    Key(&'static str),
    /// Found at this key, as [`Placement::Key`], and of what the array at
    /// it is as a whole, not one CIDFont: what the walk finds of the
    /// array's elements, or of its count, says it ([`Told::inside`]).
    Elements(&'static str),
    /// In what a `/UseCMap` names: found as [`Placement::Bytes`], but
    /// where that's not a stream the file has, which the walk says at the
    /// `/UseCMap`, or is through filters the reader doesn't take, which is
    /// counted.
    UseCMap,
    /// Found at the entry or element whose value holds the bytes it's told
    /// at ([`holding`]).
    Bytes,
    /// A kind no arm of [`placement`] names, which a test fails on: found
    /// as [`Placement::Bytes`].
    Unplaced,
}

impl Placement {
    /// The key of a font dictionary the kind is about, where it's about
    /// one. None for the rest, told at the bytes they're of.
    fn key(self) -> Option<&'static str> {
        match self {
            Placement::Key(key) | Placement::Elements(key) => Some(key),
            _ => None,
        }
    }

    /// Whether a finding is made of the kind: of all but what's counted
    /// and what's dropped.
    fn found(self) -> bool {
        !matches!(self, Placement::Stop(_) | Placement::Dropped)
    }
}

/// What the check does with `kind`, each kind of pdf-fonts' faults named:
/// one its list gains is [`Placement::Unplaced`] until it's named here.
pub(super) fn placement(kind: FaultKind) -> Placement {
    use FaultKind as K;
    match kind {
        K::TooManyCMaps => Placement::Stop(CMAPS),
        K::Damaged
        | K::ReferenceLoop
        | K::Chained
        | K::PredefinedUnknown
        | K::PredefinedNotBuilt
        | K::ProgramMalformed
        | K::ProgramCapped
        | K::ProgramDeparture => Placement::Dropped,
        K::NoWidths | K::WidthsLength => Placement::Key("Widths"),
        K::FirstChar => Placement::Key("FirstChar"),
        K::Subtype => Placement::Key("Subtype"),
        K::ToUnicode => Placement::Key("ToUnicode"),
        K::CMap => Placement::Key("Encoding"),
        K::DescendantFonts => Placement::Elements("DescendantFonts"),
        K::UseCMap => Placement::UseCMap,
        K::NotANumber | K::Encoding | K::Differences | K::W | K::W2 => Placement::Bytes,
        _ => Placement::Unplaced,
    }
}

/// The code of a finding of `kind`: `font/` and the kind's name.
fn code(kind: FaultKind) -> Code {
    Code::kind(Rule::Font, kind.name())
}

/// The code of a finding of `kind`, where the check makes one
/// ([`placement`]).
pub(super) fn found(kind: FaultKind) -> Option<Code> {
    placement(kind).found().then(|| code(kind))
}

/// The name `font`'s `/Subtype` is, as ISO 32000-2 and pdf-fonts, by its
/// rules, both read it: written in place, or through its chain of references
/// (7.3.10; [`access::name_for_with`]). None where it's absent or no name, a
/// string among them, or on a loop of references; `Err` where a reference
/// leads to an object that doesn't read for what isn't the file's fault, as
/// the read triage has it ([`Unreadable::triage`]), or the chain is longer
/// than [`HOPS`](pdf_objects::limits::HOPS): a damaged object is none, as pdf-fonts reads it.
fn subtype<'a>(source: &'a dyn Source, font: &'a Dict) -> Result<Option<&'a [u8]>, Unreadable> {
    access::name_for_with(source, font, None, b"Subtype", Rules::Iso, &mut ())
}

/// Whether `font` is read: where its `/Subtype` names a kind of font
/// ([`KINDS`]) as ISO 32000-2 and pdf-fonts both read it ([`subtype`]).
/// pdf-fonts reads a font whose `/Subtype` is absent or no font's as a
/// Type 1 font, as PDFium does, and so one whose `/Subtype` is a string or
/// on a loop of references. What it tells of either is of a kind it guessed, not
/// of the font the walk took it for, whose `/Subtype` the walk says: of a
/// Type 0 font, its `/Widths` missing and its CMap no encoding. Where the
/// reference leads to an object that doesn't read for what isn't the
/// file's fault, the font is read, which stops there, and is counted.
fn of_a_kind(source: &dyn Source, font: &Dict) -> bool {
    match subtype(source, font) {
        Ok(kind) => kind.is_some_and(|kind| KINDS.contains(&kind)),
        Err(_) => true,
    }
}

/// What a font's read asked of a source's streams that what it read
/// rests on ([`decoded`]): whether the source gave no stream's data, and
/// which streams it gave none of for filters the reader doesn't take.
#[derive(Default)]
struct Asked {
    ungiven: Cell<bool>,
    unfiltered: RefCell<HashSet<ObjectId>>,
}

/// Stream `id`'s data, at most `limit` bytes of it, as `source` gives it
/// as a viewer takes it ([`Streams::decoded`]): a stream that decodes in
/// part is what decoded, as PDFium takes it, unless what stopped it is the
/// limit; and why it gives none, which a font reads as it reads a
/// pdf-structure `Reading`'s, as the predicates' resolver says of an object
/// that doesn't read (a `&dyn Source`, as pdf-structure resolves one). A
/// stream through filters the reader
/// doesn't take ([`Why::Filter`]) a font reads as none, which `asked`
/// notes, so that what's read without it isn't taken for the file's; and a
/// stream whose data the source doesn't hold, as a document read from a
/// file doesn't ([`Why::Detached`]), or not these bytes ([`Why::Source`]),
/// is noted too, as what a font reads then isn't the file's font.
fn decoded(
    source: &dyn Source,
    id: ObjectId,
    limit: usize,
    asked: &Asked,
) -> Result<Vec<u8>, Unreadable> {
    let decoded = Streams::decoded(source, id, limit).map(Cow::into_owned);
    match decoded.as_ref().map_err(|unreadable| unreadable.why) {
        Err(Why::Filter) => {
            asked.unfiltered.borrow_mut().insert(id);
        }
        Err(Why::Source | Why::Detached) => asked.ungiven.set(true),
        _ => {}
    }
    decoded
}

/// A font's read ([`read`]): what it gave, what it told, kept, and the
/// streams it asked for whose filters the reader doesn't take, which it
/// read on without.
pub(super) struct Taken {
    font: Result<Font, Error>,
    kept: Kept<Fault>,
    unfiltered: HashSet<ObjectId>,
}

/// `font`, a font dictionary of `source`'s, read for text within what's
/// left of `budget`, what it tells kept, up to where an object or a stream
/// it reads doesn't read for what isn't the file's fault, after which
/// pdf-fonts tells nothing ([`Font::read`]'s errors); none where it asked a
/// stream's data of a source that gives none ([`decoded`]), as what it read
/// then isn't the file's font.
fn read<'a>(source: &'a dyn Source, font: &'a Dict, budget: &mut Budget) -> Option<Taken> {
    let asked = Asked::default();
    let streams = WithStreams::new(source, |id, limit| decoded(source, id, limit, &asked));
    let mut kept = Kept::default();
    let read = Font::read_for_text(streams, font, Rules::Iso, budget, &mut kept);
    (!asked.ungiven.get()).then(|| Taken {
        font: read,
        kept,
        unfiltered: asked.unfiltered.into_inner(),
    })
}

/// A font as it's kept once read: by its number, where it's an indirect
/// object, else by where it's kept, which the walk reaches it as too, the
/// source keeping each object it gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Key {
    /// The indirect object it is.
    Id(ObjectId),
    /// The dictionary, written in place.
    Kept(*const Object),
}

/// The fonts [`latin`] read, each by its [`Key`], with what its read told,
/// for the pass after the walk; none where it asked a stream's data of a
/// source that gives none.
pub(super) type Read = HashMap<Key, Option<Taken>>;

/// Which font descriptors' fonts have Latin characters, as the model's
/// `fn:FontHasLatinChars()` reads it, of each descriptor it's asked of,
/// one without `/CapHeight` (ISO 32000-2, 9.8.1, Table 120); and what was
/// read for it ([`Read`]). Every object `source` lists is looked in, and
/// each dictionary written in one, no deeper than [`NESTING`]: each
/// TrueType font, and each Type 0 font, by its first descendant's
/// descriptor; not a Type 3 font's, which Table 120 doesn't ask, nor a Type
/// 1 font's, which the model doesn't. Each is read once, by
/// [`Font::read_for_text`], within what's left of `budget`. Its font has
/// Latin characters where a code it draws has a letter of the Latin script
/// in its text ([`latin_in`]), and hasn't where a code it draws has text
/// and none has one; nothing is said of it where no code has text, the
/// read fails, or a stream it asked for is through filters the reader
/// doesn't take, so the function can't be told. A descriptor two fonts
/// name has them where either has.
pub(super) fn latin(source: &dyn Source, budget: &mut Budget) -> (Latin, Read) {
    let (mut latin, mut read) = (Latin::default(), Read::new());
    for id in source.ids() {
        let Ok(object) = source.get(id) else {
            continue;
        };
        let mut stack = vec![(object, 0)];
        while let Some((o, depth)) = stack.pop() {
            let inside = match o.value() {
                Value::Dict(d) => {
                    if let Some((descriptor, descriptor_id, composite)) = asked(source, d) {
                        let key = match depth {
                            0 => Key::Id(id),
                            _ => Key::Kept(ptr::from_ref(o)),
                        };
                        let font =
                            (read.entry(key)).or_insert_with(|| self::read(source, d, budget));
                        if let Some(Taken {
                            font: Ok(font),
                            unfiltered,
                            ..
                        }) = font
                            && unfiltered.is_empty()
                            && let Some(has) = latin_in(source, d, font, composite)
                        {
                            latin.insert(descriptor_id, descriptor.at(), has);
                        }
                    }
                    d
                }
                Value::Stream(s) => &s.dict,
                Value::Array(a) if depth < NESTING => {
                    stack.extend(a.iter().rev().map(|e| (e, depth + 1)));
                    continue;
                }
                _ => continue,
            };
            if depth < NESTING {
                stack.extend(inside.iter().rev().map(|(_, v)| (v, depth + 1)));
            }
        }
    }
    (latin, read)
}

/// The descriptor `font` is asked `fn:FontHasLatinChars()` of, where it's
/// a font whose descriptor is, and lacks `/CapHeight`, absent or null: a
/// TrueType font's own, or a Type 0 font's first descendant's, its kind
/// by its `/Subtype` as ISO 32000-2 and pdf-fonts both read it
/// ([`subtype`]); with the number its references end at, where it's an
/// indirect object, and whether the font is a Type 0 one.
fn asked<'a>(
    source: &'a dyn Source,
    font: &'a Dict,
) -> Option<(&'a Object, Option<ObjectId>, bool)> {
    // A `/Subtype` that doesn't read for what isn't the file's fault is no
    // kind here, so nothing is asked of the descriptor: the font is read,
    // which stops there, and is counted (`of_a_kind`).
    let (holder, composite) = match subtype(source, font).ok().flatten()? {
        b"TrueType" => (font, false),
        b"Type0" => {
            let (_, descendants) = through(source, font.get(b"DescendantFonts")?)?;
            let (_, first) = through(source, descendants.as_array()?.first()?)?;
            (first.as_dict()?, true)
        }
        _ => return None,
    };
    let (id, descriptor) = through(source, holder.get(b"FontDescriptor")?)?;
    let cap_height = descriptor.as_dict()?.get(b"CapHeight");
    match cap_height.and_then(|value| through(source, value)) {
        Some(_) => None,
        None => Some((descriptor, id, composite)),
    }
}

/// `value` through its chain of references, as ISO 32000-2 reads a value
/// (7.3.10), through [`HOPS`](pdf_objects::limits::HOPS) of them at most
/// ([`access::follow_non_null`]): the number of the last, none where
/// it's written in place, and what it comes to; none for null, a
/// reference to what the file hasn't, which is null, or to what doesn't
/// read, a loop of them, or a chain past
/// [`HOPS`](pdf_objects::limits::HOPS).
fn through<'a>(
    source: &'a dyn Source,
    value: &'a Object,
) -> Option<(Option<ObjectId>, &'a Object)> {
    let reached = access::follow_non_null(source, value).ok().flatten()?;
    Some((reached.owner, reached.object))
}

/// Whether `read`, the font `font` reads as, has Latin characters: a letter
/// of the Latin script, by Unicode's Script property, in the text of a code
/// it draws ([`Font::code_text`]); none where no code it draws has text. A
/// simple font draws the codes from `/FirstChar` that its `/Widths` gives
/// a width that isn't 0, as far as `/LastChar` ([`Font::width`]), or every
/// code where it has no `/Widths`; a Type 0 font (`composite`) every code
/// of two bytes, whose text is its `/ToUnicode`'s, a predefined CMap's
/// being one the build hasn't. ISO 32000-2 doesn't say what a font has;
/// without its program, a font says it only by the codes it gives widths
/// and text.
fn latin_in(source: &dyn Source, font: &Dict, read: &Font, composite: bool) -> Option<bool> {
    let (codes, widths) = match (composite, given_widths(source, font)) {
        (true, _) => (0..=0xffff, false),
        (false, Some(codes)) => (codes, true),
        (false, None) => (0..=255, false),
    };
    let mut text = false;
    for code in codes {
        if widths && read.width(code) == 0.0 {
            continue;
        }
        let Some(said) = read.code_text(code) else {
            continue;
        };
        if said.chars().any(|c| c.script() == Script::Latin) {
            return Some(true);
        }
        text |= !said.is_empty();
    }
    text.then_some(false)
}

/// The codes a simple font's `/Widths` gives widths for: from its
/// `/FirstChar`, 0 where it has none, as many as `/Widths` has, as far as
/// its `/LastChar` where that's within them and above 0, as PDFium reads
/// them, no code past 255; none where it has no `/Widths`. Each is read as
/// ISO 32000-2 reads a value, through its chain of references
/// ([`access::i64_for_with`], [`access::array_for_with`]): an integer, an
/// array.
fn given_widths(source: &dyn Source, font: &Dict) -> Option<RangeInclusive<u32>> {
    let integer = |key: &[u8]| {
        let read = access::i64_for_with(source, font, None, key, Rules::Iso, &mut ());
        read.ok().flatten()
    };
    let widths = access::array_for_with(source, font, None, b"Widths", Rules::Iso, &mut ());
    let (widths, ..) = widths.ok().flatten()?;
    let first = integer(b"FirstChar").unwrap_or(0);
    let end = first.saturating_add(widths.len() as i64);
    let last = match integer(b"LastChar") {
        Some(last) if last > 0 && last < end => last,
        _ => end.saturating_sub(1),
    };
    // None where the first is below 0, which is past any code, as PDFium
    // reads it into a `size_t`, or the last is.
    let (first, last) = match (u32::try_from(first), u32::try_from(last.min(255))) {
        (Ok(first), Ok(last)) => (first, last),
        _ => (1, 0),
    };
    Some(first..=last)
}

/// Whether `value`, or what's written in place in it no deeper than
/// [`NESTING`], is a reference to an object `unread` says doesn't read as
/// ISO 32000-2 reads it.
fn refers(value: &Object, unread: impl Fn(ObjectId) -> bool) -> bool {
    let mut stack = vec![(value, 0)];
    while let Some((o, depth)) = stack.pop() {
        match o.value() {
            Value::Ref(id) if unread(*id) => return true,
            Value::Array(a) if depth < NESTING => stack.extend(a.iter().map(|e| (e, depth + 1))),
            Value::Dict(d) if depth < NESTING => {
                stack.extend(d.iter().map(|(_, v)| (v, depth + 1)))
            }
            _ => {}
        }
    }
    false
}

impl<'a> Walk<'a> {
    /// Reads each font the walk reached, in the order it reached them, within
    /// what's left of `budget`, but those [`latin`] read already, which are
    /// as it read them, and finds what each read tells that the walk can't
    /// say: see the module's documentation.
    pub(super) fn fonts(&mut self, budget: Budget) {
        let fonts = mem::take(&mut self.fonts);
        let mut read = mem::take(&mut self.fonts_read);
        let mut left = budget;
        // What each read tells, in order: found once all are read, against
        // the walk's findings.
        let mut tells: Vec<Told<FaultKind>> = Vec::new();
        for font in &fonts {
            let Some(dict) = font.object.as_dict() else {
                continue;
            };
            // Of a kind pdf-fonts would guess: not read, nor counted.
            if !of_a_kind(self.source, dict) {
                continue;
            }
            let key = match font.id {
                Some(id) => Key::Id(id),
                None => Key::Kept(ptr::from_ref(font.object)),
            };
            let taken = match read.remove(&key) {
                Some(taken) => taken,
                None => self::read(self.source, dict, &mut left),
            };
            // Not read, as it asked a stream's data of a source that gives
            // none: not checked, as content isn't there.
            let Some(Taken {
                font: result,
                kept,
                unfiltered,
            }) = taken
            else {
                continue;
            };
            let stopped = result.err().map(|error| unread(&error));
            let mut stops: Vec<&str> = stopped.into_iter().collect();
            if !unfiltered.is_empty() {
                stops.push(UNFILTERED);
            }
            // What doesn't read, and what the reader doesn't decode, which
            // what's told of it is of.
            let damaged: HashSet<ObjectId> = (kept.told().iter())
                .filter_map(|(_, fault, _)| match fault {
                    Fault::Damaged { id } => Some(*id),
                    _ => None,
                })
                .chain(unfiltered.iter().copied())
                .collect();
            for &(place, fault, n) in kept.told() {
                match placement(fault.kind()) {
                    Placement::Stop(why) => stops.push(why),
                    // The reader's, which the walk says (`unresolved`); a
                    // predefined CMap the build hasn't, which reads none, or
                    // that PDFium hasn't, of which a name that's no CMap's
                    // is the model's `value`; a program's, which isn't read.
                    Placement::Dropped => {}
                    // In what a /UseCMap names: where that's not a stream
                    // the file has, the walk says so at the /UseCMap; where
                    // it's through filters the reader doesn't take, it's
                    // counted.
                    Placement::UseCMap
                        if !self.a_stream(place.object)
                            || place.object.is_some_and(|id| unfiltered.contains(&id)) => {}
                    _ => {
                        let object = place.object.or(font.id).or(font.holder);
                        if self.of_the_unread(object, place.at(), &damaged) {
                            continue;
                        }
                        if let Some(made) = self.made(object) {
                            tells.push(self.font_told(font, object, made, place.at(), fault, n));
                        }
                    }
                }
            }
            if self.made(font.id.or(font.holder)).is_some() {
                stops.sort_unstable();
                stops.dedup();
                for why in stops {
                    self.unchecked("-", why.to_string(), font.table, "-");
                }
            }
        }
        self.find_told(tells);
    }

    /// Whether `object` is a stream the source has.
    fn a_stream(&self, object: Option<ObjectId>) -> bool {
        object.is_some_and(|id| (self.source.get(id)).is_ok_and(|o| o.as_stream().is_some()))
    }

    /// Whether what's written at `at` in `object` is, or holds in place, a
    /// reference to an object of `damaged`, which the read told doesn't
    /// read or the reader doesn't decode: what's told of it is the reader's,
    /// which the walk says (`unresolved`) or which is counted.
    fn of_the_unread(
        &self,
        object: Option<ObjectId>,
        at: Option<Span>,
        damaged: &HashSet<ObjectId>,
    ) -> bool {
        let Some(there) = self
            .written(object)
            .zip(at)
            .and_then(|(written, at)| written_at(written, at))
        else {
            return false;
        };
        refers(there, |id| damaged.contains(&id))
    }

    /// What `fault` is, told `n` times by `font`'s read, in `object`, made
    /// as `made`, at `at`, as its kind is placed ([`placement`]): at the key
    /// the kind is about, and any other at the key [`holding`] gives, in
    /// its object, `-` where none holds it; its path and table those of
    /// what that key is written in, as the walk visited it as a font or
    /// one of [`PARTS`], else the font's ([`Walk::path_and_table`]).
    fn font_told(
        &self,
        font: &Graphic<'a>,
        object: Option<ObjectId>,
        made: Made,
        at: Option<Span>,
        fault: Fault,
        n: usize,
    ) -> Told<FaultKind> {
        let (kind, placed) = (fault.kind(), placement(fault.kind()));
        let written = self.written(object);
        let held = written
            .zip(at)
            .map(|(written, at)| (holding(written, at), written, at));
        let (key, keyed) = match placed.key() {
            Some(key) => (key.to_string(), Keyed::Entry(key)),
            None => match held.as_ref().and_then(|(held, ..)| held.as_ref()) {
                Some((key, _)) => (key.clone(), Keyed::Holding),
                None => ("-".to_string(), Keyed::Holding),
            },
        };
        let whole = object.filter(|_| {
            held.as_ref()
                .is_some_and(|(held, written, at)| held.is_none() && written.at() == Some(*at))
        });
        let first = object.and_then(|id| self.fonts_at.get(&id));
        let (path, table) = self.path_and_table(object, written, at, keyed, first, font);
        // Not one CIDFont: what the walk finds of the array's elements, or
        // of its count, says it.
        let inside = match placed {
            Placement::Elements(_) => self.value_at(object, at),
            _ => None,
        };
        let finding = Finding {
            object: object.own(),
            made,
            path,
            table: table.to_string(),
            key,
            rule: Rule::Font,
            code: code(kind),
            value: times(&fault.to_string(), n),
            at: at.own(),
            revision: None,
        };
        Told {
            finding,
            kind,
            whole,
            family: None,
            inside,
        }
    }
}

#[cfg(test)]
mod tests {
    //! What a font is given of a stream's data, from a reading and from a
    //! document alone; what's read of the fonts the walk reaches; and which
    //! fonts have Latin characters, as a descriptor's `/CapHeight` asks.

    use std::borrow::Cow;
    use std::io;
    use std::ops::Range;
    use std::sync::atomic::{AtomicBool, Ordering};

    use pdf_fixtures::fixture::{self, Body, Xref};
    use pdf_objects::dict;
    use pdf_objects::limits::{Bounds, BudgetExhausted};
    use pdf_structure::pdf_crypt::writer::{Kind, Settings};

    use super::*;
    use crate::bytes::{self, ByteSource, Options, WithReading};
    use crate::check::own::ObjectRef;
    use crate::check::{Hold, Made, Report, Rule, check_source as check};
    use crate::source::Document;
    use crate::version::Version;

    /// A `/ToUnicode`'s data, as each stream here holds it.
    const PLAIN: &[u8] = b"1 beginbfchar <41> <0041> endbfchar";

    /// A font past the reading's bounds is told in the words of one past a
    /// constant cap, or past the caller's limit.
    #[test]
    fn past_the_readings_bounds_is_said_as_past_a_cap() {
        for why in [Why::Limit, Why::Bounds, Why::Capped] {
            let error = Error::Unreadable(Unreadable::new(ObjectId::new(4, 0), why, "past"));
            assert_eq!(unread(&error), CAPPED, "{why:?}");
        }
    }

    /// What [`decoded`] gives of stream `id` of `source`, within `limit`,
    /// its data or why there's none, and whether it noted that the source
    /// gives no stream's data.
    fn asked(source: &dyn Source, id: ObjectId, limit: usize) -> (Result<Vec<u8>, Why>, bool) {
        let asked = Asked::default();
        let decoded = decoded(source, id, limit, &asked).map_err(|unreadable| {
            assert_eq!(unreadable.id, id);
            unreadable.why
        });
        (decoded, asked.ungiven.get())
    }

    /// Whether [`decoded`] noted stream `id` of `source` as through filters
    /// the reader doesn't take.
    fn unfiltered(source: &dyn Source, id: ObjectId) -> bool {
        let asked = Asked::default();
        let _ = decoded(source, id, 100, &asked);
        asked.unfiltered.into_inner().contains(&id)
    }

    /// A font, object 1, its `/ToUnicode` object 2, and its data through
    /// Flate, object 3.
    fn objects() -> Vec<(u32, Body)> {
        vec![
            (
                1,
                dict! {
                    "Subtype" => Object::name("Type1"),
                    "BaseFont" => Object::name("Helvetica"),
                    "ToUnicode" => Object::reference(2),
                }
                .into(),
            ),
            (2, Body::stream(dict! {}, PLAIN)),
            (
                3,
                Body::stream(
                    dict! { "Filter" => Object::name("FlateDecode") },
                    &fixture::zlib(PLAIN),
                ),
            ),
        ]
    }

    /// Every table the walk names a font by is the model's, so a font
    /// reached as one is read.
    #[test]
    fn each_font_table_is_the_model_s() {
        for name in FONTS {
            assert!(
                crate::Model::embedded().grammar().table(name).is_some(),
                "{name}"
            );
        }
    }

    /// A stream within its limit is its data, with filters or without, and
    /// past it past a cap, by a byte; the file's document alone gives none,
    /// detached, noted, and a font that asks it isn't read, where a font
    /// that asks none is.
    #[test]
    fn a_stream_s_data_within_its_limit_and_past_it() {
        let file = fixture::file("1.7", &objects(), dict! {}, Xref::Table);
        let read = WithReading::new(&file[..], &Options::DEFAULT).unwrap();
        for id in [ObjectId::new(2, 0), ObjectId::new(3, 0)] {
            let at = PLAIN.len();
            assert_eq!(asked(&read, id, at), (Ok(PLAIN.to_vec()), false), "{id:?}");
            assert_eq!(asked(&read, id, at - 1), (Err(Why::Limit), false));
            assert_eq!(asked(read.document(), id, at), (Err(Why::Detached), true));
        }
        // Not a stream, or not there, from a reading or a document alone:
        // damaged, which a font reads as none, and nothing noted, as no
        // stream's data is asked for.
        for source in [&read as &dyn Source, read.document()] {
            for n in [1, 9] {
                let not = asked(source, ObjectId::new(n, 0), 100);
                assert_eq!(not, (Err(Why::Damaged), false), "{n}");
            }
        }

        let font = read.get(ObjectId::new(1, 0)).unwrap().as_dict().unwrap();
        let within = |memory| Bounds::DEFAULT.with_memory(memory).budget();
        let mut budget = within(PLAIN.len());
        let taken = super::read(&read, font, &mut budget).unwrap();
        assert_eq!(taken.font.unwrap().code_text(0x41).as_deref(), Some("A"));
        assert!(taken.kept.told().is_empty());
        assert!(taken.unfiltered.is_empty());
        assert_eq!(budget.memory_remaining(), 0);
        let mut budget = within(PLAIN.len() - 1);
        let too_large = super::read(&read, font, &mut budget).unwrap();
        assert!(matches!(
            too_large.font.err(),
            Some(Error::Budget(BudgetExhausted::Memory { used: 0, limit, .. }))
                if limit == PLAIN.len() - 1
        ));
        let mut budget = within(PLAIN.len());
        assert!(super::read(read.document(), font, &mut budget).is_none());
        let plain = dict! {
            "Subtype" => Object::name("Type1"),
            "BaseFont" => Object::name("Helvetica"),
        };
        assert!(super::read(read.document(), &plain, &mut budget).is_some());
    }

    /// A font stopped by a stream's data not given is noted as such, the
    /// source's, not the file's: where a document read from a file has
    /// nothing to read it from, as where a source failed to give its bytes.
    #[test]
    fn a_font_stopped_by_data_not_given_is_ungiven() {
        let file = fixture::file("1.7", &objects(), dict! {}, Xref::Table);
        let read = WithReading::new(&file[..], &Options::DEFAULT).unwrap();
        let id = ObjectId::new(2, 0);
        let alone = Streams::decoded(read.document(), id, PLAIN.len()).unwrap_err();
        assert_eq!(alone.why, Why::Detached);
        assert_eq!(unread(&Error::Unreadable(alone)), UNGIVEN);
        let failed = Unreadable::new(id, Why::Source, "no bytes");
        assert_eq!(unread(&Error::Unreadable(failed)), UNGIVEN);
        let damaged = Unreadable::new(id, Why::Damaged, "damaged");
        assert_eq!(unread(&Error::Unreadable(damaged)), UNREAD);
    }

    /// A stream that decodes in part is what decoded; damaged where nothing
    /// did; through filters the reader doesn't take, which is noted, and
    /// past the reader's cap on filters, a cap's, each saying so.
    #[test]
    fn a_stream_that_doesn_t_decode_whole() {
        let many: Vec<Object> = (0..26).map(|_| Object::name("ASCIIHexDecode")).collect();
        let objects = vec![
            (
                1,
                Body::stream(
                    dict! { "Filter" => Object::name("ASCIIHexDecode") },
                    b"4142 zz",
                ),
            ),
            (
                2,
                Body::stream(dict! { "Filter" => Object::name("ASCIIHexDecode") }, b"zz"),
            ),
            (
                3,
                Body::stream(dict! { "Filter" => Object::name("JBIG2Decode") }, b"data"),
            ),
            (5, Body::stream(dict! { "Filter" => many }, b"41>")),
        ];
        let file = fixture::file("1.7", &objects, dict! {}, Xref::Table);
        let read = WithReading::new(&file[..], &Options::DEFAULT).unwrap();
        let data = b"AB".to_vec();
        assert_eq!(asked(&read, ObjectId::new(1, 0), 100), (Ok(data), false));
        let given = [2, 3, 5].map(|n| asked(&read, ObjectId::new(n, 0), 100));
        let why = [Why::Damaged, Why::Filter, Why::Capped].map(|why| (Err(why), false));
        assert_eq!(given, why);
        let noted: Vec<bool> = [1, 2, 3, 5]
            .map(|n| unfiltered(&read, ObjectId::new(n, 0)))
            .into();
        assert_eq!(noted, [false, false, true, false]);
    }

    /// A locked file's stream takes a password, whether it's an object of
    /// an object stream that doesn't read or its data that doesn't decrypt;
    /// a font that asks it isn't read, and its budget is as it was.
    #[test]
    fn a_locked_file_s_streams() {
        let settings = Settings {
            kind: Kind::Aes256,
            user: b"user",
            owner: b"owner",
            p: -4,
            id: b"0123456789abcdef",
            encrypt_metadata: true,
        };
        let file = fixture::encrypted(&settings, &objects(), dict! {});
        let locked = WithReading::new(&file[..], &Options::DEFAULT).unwrap();
        assert!(matches!(
            locked.decoded_within(ObjectId::new(2, 0), 100),
            Some(Err(bytes::Error::Locked))
        ));
        let given = asked(&locked, ObjectId::new(2, 0), 100);
        assert_eq!(given, (Err(Why::Locked), false));
        let font = locked.get(ObjectId::new(1, 0)).unwrap().as_dict().unwrap();
        let mut budget = Bounds::DEFAULT.with_memory(100).budget();
        let font_read = super::read(&locked, font, &mut budget).unwrap().font;
        let Err(Error::Unreadable(unreadable)) = font_read else {
            panic!("{font_read:?}");
        };
        assert_eq!(
            (unreadable.id, unreadable.why),
            (ObjectId::new(2, 0), Why::Locked)
        );
        assert_eq!(budget.memory_used(), 0);
    }

    /// A file read by position, whose source fails once it's told to.
    struct Failing {
        bytes: Vec<u8>,
        failing: AtomicBool,
    }

    impl ByteSource for Failing {
        fn len(&self) -> usize {
            self.bytes.len()
        }

        fn read_at(&self, range: Range<usize>) -> io::Result<Cow<'_, [u8]>> {
            match self.failing.load(Ordering::Relaxed) {
                true => Err(io::Error::other("no bytes")),
                false => Ok(Cow::Borrowed(&self.bytes[range])),
            }
        }

        fn first_window(&self) -> usize {
            64
        }
    }

    /// A source that fails to give a stream's data is the source's, noted
    /// as a source that gives none is, and a font that asks it isn't read;
    /// given them again, the data's read, and so is the font.
    #[test]
    fn a_source_that_fails() {
        let source = Failing {
            bytes: fixture::file("1.7", &objects(), dict! {}, Xref::Table),
            failing: AtomicBool::new(false),
        };
        let read = WithReading::new(&source, &Options::DEFAULT).unwrap();
        let font = read.get(ObjectId::new(1, 0)).unwrap().as_dict().unwrap();
        source.failing.store(true, Ordering::Relaxed);
        assert!(matches!(
            read.decoded_within(ObjectId::new(2, 0), 100),
            Some(Err(bytes::Error::Io(_)))
        ));
        let given = asked(&read, ObjectId::new(2, 0), 100);
        assert_eq!(given, (Err(Why::Source), true));
        assert!(super::read(&read, font, &mut Bounds::DEFAULT.with_memory(100).budget()).is_none());
        source.failing.store(false, Ordering::Relaxed);
        let given = asked(&read, ObjectId::new(2, 0), 100);
        assert_eq!(given, (Ok(PLAIN.to_vec()), false));
        let taken =
            super::read(&read, font, &mut Bounds::DEFAULT.with_memory(100).budget()).unwrap();
        assert_eq!(taken.font.unwrap().code_text(0x41).as_deref(), Some("A"));
    }

    fn r(n: u32) -> Object {
        Object::reference(n)
    }

    fn numbers(n: &[i64]) -> Object {
        let numbers: Vec<Object> = n.iter().map(|&n| Object::from(n)).collect();
        numbers.into()
    }

    /// The catalog, object 1, its page tree, 2, and its page, 3, whose
    /// resources' fonts are `fonts`; and `more`.
    fn on_a_page(fonts: Dict, more: Vec<(u32, Body)>) -> Vec<(u32, Body)> {
        let page = dict! {
            "Type" => Object::name("Page"),
            "Parent" => r(2),
            "MediaBox" => numbers(&[0, 0, 612, 792]),
            "Resources" => dict! { "Font" => fonts },
        };
        let mut objects = vec![
            (
                1,
                dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }.into(),
            ),
            (
                2,
                dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![r(3)],
                    "Count" => 1,
                }
                .into(),
            ),
            (3, page.into()),
        ];
        objects.extend(more);
        objects
    }

    /// A font descriptor of `flags` (32 nonsymbolic, 4 symbolic), with a
    /// `/CapHeight` where `cap_height`.
    fn descriptor(flags: i64, cap_height: bool) -> Dict {
        let mut descriptor = dict! {
            "Type" => Object::name("FontDescriptor"),
            "FontName" => Object::name("Arial"),
            "Flags" => flags,
            "FontBBox" => numbers(&[-200, -200, 1000, 900]),
            "ItalicAngle" => 0,
            "Ascent" => 900,
            "Descent" => -200,
            "StemV" => 80,
        };
        if cap_height {
            descriptor.set("CapHeight", 700);
        }
        descriptor
    }

    /// A TrueType font, of `encoding` where it has one, its `/Widths` from
    /// code `first`, its descriptor `descriptor`.
    fn truetype(encoding: Option<Object>, first: i64, widths: &[i64], descriptor: Object) -> Dict {
        let mut font = dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name("TrueType"),
            "BaseFont" => Object::name("Arial"),
            "FirstChar" => first,
            "LastChar" => first + widths.len() as i64 - 1,
            "Widths" => numbers(widths),
            "FontDescriptor" => descriptor,
        };
        if let Some(encoding) = encoding {
            font.set("Encoding", encoding);
        }
        font
    }

    /// A TrueType font in WinAnsiEncoding drawing the codes from the space
    /// to `~`, its descriptor `descriptor`: Latin letters among them.
    fn win_ansi(descriptor: Object) -> Dict {
        truetype(
            Some(Object::name("WinAnsiEncoding")),
            32,
            &[500; 95],
            descriptor,
        )
    }

    /// A TrueType font drawing only the codes past `z` it names `uni4E00`,
    /// `uni4E01` and `uni4E02` in its `/Differences`, all Han: the letters
    /// its base encoding names at other codes it gives no width.
    fn han(descriptor: Object) -> Dict {
        let names = ["uni4E00", "uni4E01", "uni4E02"].map(Object::name);
        let mut differences = vec![Object::from(123)];
        differences.extend(names);
        let encoding = dict! {
            "Type" => Object::name("Encoding"),
            "Differences" => differences,
        };
        truetype(Some(encoding.into()), 123, &[1000; 3], descriptor)
    }

    /// A Type 0 font in Identity-H, its CIDFont object `cid_font`, and its
    /// `/ToUnicode` where it has one.
    fn type0(cid_font: u32, to_unicode: Option<Object>) -> Dict {
        let mut font = dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name("Type0"),
            "BaseFont" => Object::name("Batang"),
            "Encoding" => Object::name("Identity-H"),
            "DescendantFonts" => vec![r(cid_font)],
        };
        if let Some(to_unicode) = to_unicode {
            font.set("ToUnicode", to_unicode);
        }
        font
    }

    /// A CIDFont of TrueType glyphs, its descriptor object `descriptor`.
    fn cid_font(descriptor: u32) -> Dict {
        let info = dict! {
            "Registry" => Object::text("Adobe"),
            "Ordering" => Object::text("Identity"),
            "Supplement" => 0,
        };
        dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name("CIDFontType2"),
            "BaseFont" => Object::name("Batang"),
            "CIDSystemInfo" => info,
            "FontDescriptor" => r(descriptor),
            "CIDToGIDMap" => Object::name("Identity"),
        }
    }

    /// A `/ToUnicode` CMap mapping codes 1 and up, of two bytes, to each
    /// of `text` in turn.
    fn to_unicode(text: &[u16]) -> Body {
        let mut data = String::from("1 begincodespacerange <0000> <FFFF> endcodespacerange\n");
        data += &format!("{} beginbfchar\n", text.len());
        for (i, unit) in text.iter().enumerate() {
            data += &format!("<{:04X}> <{unit:04X}>\n", i + 1);
        }
        data += "endbfchar\n";
        Body::stream(dict! {}, data.as_bytes())
    }

    /// `objects`, the catalog object 1 among them, written at `version` and
    /// checked beside its reading, every object held as built.
    fn checked(version: &str, objects: &[(u32, Body)]) -> Report {
        let file = fixture::file(version, objects, dict! { "Root" => r(1) }, Xref::Table);
        let read = WithReading::new(&file[..], &Options::DEFAULT).unwrap();
        check(
            &read,
            &Hold::All(Made::Built),
            &crate::check::Options::default(),
        )
    }

    /// What a report says of fonts' `/CapHeight`s: each `missing` finding's
    /// object and table; and each table's rows not made for
    /// `fn:FontHasLatinChars`, with how many.
    type CapHeight = (Vec<(Option<u32>, String)>, Vec<(String, usize)>);

    /// [`CapHeight`] of `report`.
    fn cap_height(report: &Report) -> CapHeight {
        let missing = (report.findings.iter())
            .filter(|f| f.key == "CapHeight")
            .inspect(|f| assert_eq!(f.rule, Rule::Missing, "{f}"))
            .map(|f| (f.object.map(|id| id.number), f.table.clone()))
            .collect();
        let unmade = (report.unchecked.iter())
            .filter(|(u, _)| u.why == "fn:FontHasLatinChars")
            .inspect(|(u, _)| assert_eq!((u.column, u.key.as_str()), ("Required", "CapHeight")))
            .map(|(u, &n)| (u.table.clone(), n))
            .collect();
        (missing, unmade)
    }

    /// `missing CapHeight` in object `n` of `table`, and no row unmade.
    fn missing(n: u32, table: &str) -> CapHeight {
        (vec![(Some(n), table.to_string())], Vec::new())
    }

    /// Nothing missing, and no row unmade.
    fn made() -> CapHeight {
        (Vec::new(), Vec::new())
    }

    /// A row of `table` not made, and nothing missing.
    fn unmade(table: &str) -> CapHeight {
        (Vec::new(), vec![(table.to_string(), 1)])
    }

    /// A TrueType font's descriptor without `/CapHeight` is found where a
    /// code the font draws, one its `/Widths` gives a width that isn't 0,
    /// has a Latin letter in its text, and not where it has one; it isn't
    /// where the codes it draws have text and none has one, though its
    /// encoding names Latin letters at codes it gives no width, or a width
    /// of 0; and where no code has text, a symbolic font that embeds its
    /// program, without an encoding or a `/ToUnicode`, it can't be told, as
    /// before, nor where it draws no code, or its `/ToUnicode` is through a
    /// filter the reader doesn't take.
    #[test]
    fn a_truetype_font_without_cap_height_is_found_where_it_draws_latin_letters() {
        let a_font = |font: Dict, flags, with_cap_height| {
            let objects = on_a_page(
                dict! { "F1" => r(4) },
                vec![
                    (4, font.into()),
                    (5, descriptor(flags, with_cap_height).into()),
                ],
            );
            cap_height(&checked("1.7", &objects))
        };
        let truetype_table = "FontDescriptorTrueType";
        assert_eq!(
            a_font(win_ansi(r(5)), 32, false),
            missing(5, truetype_table)
        );
        assert_eq!(a_font(win_ansi(r(5)), 32, true), made());
        assert_eq!(a_font(han(r(5)), 32, false), made());
        // A symbolic font that embeds its program, without an encoding,
        // leaves its codes' text to the program, which isn't read: as
        // before. One that embeds none reads in WinAnsiEncoding, as PDFium
        // reads it.
        let symbolic = |embedded| {
            let mut descriptor = descriptor(4, false);
            if embedded {
                descriptor.set("FontFile2", r(6));
            }
            let objects = on_a_page(
                dict! { "F1" => r(4) },
                vec![
                    (4, truetype(None, 32, &[500; 95], r(5)).into()),
                    (5, descriptor.into()),
                    (6, Body::stream(dict! {}, b"not read")),
                ],
            );
            cap_height(&checked("1.7", &objects))
        };
        assert_eq!(symbolic(true), unmade(truetype_table));
        assert_eq!(symbolic(false), missing(5, truetype_table));
        // Its letters given a width of 0 aren't drawn: its digits and
        // punctuation have text, and no Latin letter.
        let widths: Vec<i64> = (32..127u8)
            .map(|code| match code.is_ascii_alphabetic() {
                true => 0,
                false => 500,
            })
            .collect();
        let no_letters = truetype(Some(Object::name("WinAnsiEncoding")), 32, &widths, r(5));
        assert_eq!(a_font(no_letters, 32, false), made());
        // A /CapHeight of null is absent (ISO 32000-2, 7.3.7).
        let mut null = descriptor(32, false);
        null.set("CapHeight", Object::null());
        let objects = on_a_page(
            dict! { "F1" => r(4) },
            vec![(4, win_ansi(r(5)).into()), (5, null.into())],
        );
        assert_eq!(
            cap_height(&checked("1.7", &objects)),
            missing(5, truetype_table)
        );
        // No /Widths: every code drawn, Latin letters among them.
        let mut no_widths = han(r(5));
        no_widths.remove(b"Widths");
        assert_eq!(a_font(no_widths, 32, false), missing(5, truetype_table));
        // A /FirstChar the least of 64 bits, no /LastChar, and no width in
        // its /Widths: no code drawn, so it can't be told.
        let mut least = truetype(Some(Object::name("WinAnsiEncoding")), 0, &[], r(5));
        least.set("FirstChar", i64::MIN);
        least.remove(b"LastChar");
        assert_eq!(a_font(least, 32, false), unmade(truetype_table));
        // A /ToUnicode through a filter the reader doesn't take: what's
        // read without it isn't the font's text, so it can't be told.
        let mut unfiltered = win_ansi(r(5));
        unfiltered.set("ToUnicode", r(6));
        let objects = on_a_page(
            dict! { "F1" => r(4) },
            vec![
                (4, unfiltered.into()),
                (5, descriptor(32, false).into()),
                (
                    6,
                    Body::stream(dict! { "Filter" => Object::name("JBIG2Decode") }, b"data"),
                ),
            ],
        );
        assert_eq!(
            cap_height(&checked("1.7", &objects)),
            unmade(truetype_table)
        );
    }

    /// A Type 0 font's descendant's descriptor without `/CapHeight` is
    /// found where its `/ToUnicode` gives a code a Latin letter, and not
    /// where it gives text of Han alone; without a `/ToUnicode`, its codes
    /// have no text, and it can't be told, as before.
    #[test]
    fn a_type_0_font_without_cap_height_is_found_where_its_text_is_latin() {
        let a_font = |to_unicode_of: Option<&[u16]>| {
            let mut more = vec![(5, cid_font(6).into()), (6, descriptor(4, false).into())];
            if let Some(text) = to_unicode_of {
                more.push((7, to_unicode(text)));
            }
            let font = type0(5, to_unicode_of.map(|_| r(7)));
            more.push((4, font.into()));
            cap_height(&checked("1.7", &on_a_page(dict! { "F1" => r(4) }, more)))
        };
        let table = "FontDescriptorCIDType2";
        assert_eq!(a_font(Some(&[0x4e00, 0x4e01])), made());
        assert_eq!(a_font(Some(&[0x4e00, 0x41])), missing(6, table));
        assert_eq!(a_font(None), unmade(table));
    }

    /// A Type 3 font's descriptor isn't answered, as ISO 32000-2 asks no
    /// `/CapHeight` of it (9.8.1, Table 120): its row stays not made, as
    /// before, though its glyphs' names are Latin letters.
    #[test]
    fn a_type_3_font_s_descriptor_is_asked_nothing_of() {
        let font = dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name("Type3"),
            "FontBBox" => numbers(&[0, 0, 1000, 1000]),
            "FontMatrix" => vec![
                Object::from(0.001), Object::from(0), Object::from(0),
                Object::from(0.001), Object::from(0), Object::from(0),
            ],
            "CharProcs" => dict! { "a" => r(6) },
            "Encoding" => dict! {
                "Type" => Object::name("Encoding"),
                "Differences" => vec![Object::from(97), Object::name("a")],
            },
            "FirstChar" => 97,
            "LastChar" => 97,
            "Widths" => numbers(&[1000]),
            "FontDescriptor" => r(5),
            "Resources" => dict! {},
        };
        let mut type3 = descriptor(32, false);
        type3.remove(b"FontBBox");
        let objects = on_a_page(
            dict! { "F1" => r(4) },
            vec![
                (4, font.into()),
                (5, type3.into()),
                (6, Body::stream(dict! {}, b"1000 0 d0")),
            ],
        );
        assert_eq!(
            cap_height(&checked("1.7", &objects)),
            unmade("FontDescriptorType3")
        );
    }

    /// A descriptor two fonts name has Latin characters where either font
    /// has, whichever comes first: found once.
    #[test]
    fn a_descriptor_two_fonts_share_is_found_where_either_is_latin() {
        let objects = on_a_page(
            dict! { "F1" => r(4), "F2" => r(5) },
            vec![
                (4, han(r(6)).into()),
                (5, win_ansi(r(6)).into()),
                (6, descriptor(32, false).into()),
            ],
        );
        assert_eq!(
            cap_height(&checked("1.7", &objects)),
            missing(6, "FontDescriptorTrueType")
        );
    }

    /// A font written in place in its resources is read as one of its own
    /// is, and so is a descriptor written in place in its font, known by
    /// where it was written: each found, in the object it's written in.
    #[test]
    fn a_font_or_a_descriptor_written_in_place_is_read() {
        let in_place = on_a_page(
            dict! { "F1" => win_ansi(r(5)) },
            vec![(5, descriptor(32, false).into())],
        );
        assert_eq!(
            cap_height(&checked("1.7", &in_place)),
            missing(5, "FontDescriptorTrueType")
        );
        let its_descriptor = on_a_page(
            dict! { "F1" => r(4) },
            vec![(4, win_ansi(descriptor(32, false).into()).into())],
        );
        assert_eq!(
            cap_height(&checked("1.7", &its_descriptor)),
            missing(4, "FontDescriptorTrueType")
        );
    }

    /// A document made in memory holds its streams as bytes, which it gives
    /// a font as a viewer takes them, and gives no account of a stream's
    /// decode, which content is read from: its font's `/ToUnicode` is read,
    /// the text Latin, so its descriptor's `/CapHeight` is missing; and its
    /// page's content isn't read. Its objects written to a file and read
    /// back as a document hold no stream's data but where the file wrote
    /// it: the font asks one and isn't read, so `/CapHeight` can't be told,
    /// and no content is read; and beside its reading, both are.
    #[test]
    fn a_document_made_in_memory_gives_its_fonts_streams_and_no_content() {
        let mut objects = on_a_page(
            dict! { "F1" => r(4) },
            vec![
                (4, type0(5, Some(r(7))).into()),
                (5, cid_font(6).into()),
                (6, descriptor(4, false).into()),
                (7, to_unicode(&[0x41])),
                (8, Body::stream(dict! {}, b"BT /F1 12 Tf <0001> Tj ET")),
            ],
        );
        if let Body::Object(page) = &mut objects[2].1 {
            page.as_dict_mut().unwrap().set("Contents", r(8));
        }
        let trailer = dict! { "Root" => r(1) };
        let mut made = Document::new(Version::new(1, 7), trailer.clone());
        for (n, body) in &objects {
            let object = match body {
                Body::Object(object) => object.clone(),
                Body::Stream(dict, data) => {
                    crate::object::Stream::new(dict.clone(), data.clone()).into()
                }
            };
            made.insert(*n, object);
        }
        let held = Hold::All(Made::Built);
        let options = crate::check::Options::default();
        let report = check(&made, &held, &options);
        assert_eq!(cap_height(&report), missing(6, "FontDescriptorCIDType2"));
        assert_eq!(report.content, 0, "{report}");
        let file = fixture::file("1.7", &objects, trailer, Xref::Table);
        let read = WithReading::new(&file[..], &Options::DEFAULT).unwrap();
        let alone = check(read.document(), &held, &options);
        assert_eq!(cap_height(&alone), unmade("FontDescriptorCIDType2"));
        assert_eq!(alone.content, 0, "{alone}");
        let beside = check(&read, &held, &options);
        assert_eq!(cap_height(&beside), missing(6, "FontDescriptorCIDType2"));
        assert_eq!(beside.content, 1, "{beside}");
    }

    /// A font whose `/ToUnicode` takes a password that wasn't given isn't
    /// read, and its descriptor's `/CapHeight` can't be told, as before.
    #[test]
    fn a_font_whose_stream_takes_a_password_isn_t_told() {
        let settings = Settings {
            kind: Kind::Aes256,
            user: b"user",
            owner: b"owner",
            p: -4,
            id: b"0123456789abcdef",
            encrypt_metadata: true,
        };
        let objects = on_a_page(
            dict! { "F1" => r(4) },
            vec![
                (4, type0(5, Some(r(7))).into()),
                (5, cid_font(6).into()),
                (6, descriptor(4, false).into()),
                (7, to_unicode(&[0x41])),
            ],
        );
        let file = fixture::encrypted(&settings, &objects, dict! { "Root" => r(1) });
        let locked = WithReading::new(&file[..], &Options::DEFAULT).unwrap();
        let report = check(
            &locked,
            &Hold::All(Made::Built),
            &crate::check::Options::default(),
        );
        assert_eq!(cap_height(&report), unmade("FontDescriptorCIDType2"));
        // Its read is counted as not checked, and what it tells once the
        // stream doesn't read, a /ToUnicode as if it didn't decode, isn't
        // found.
        assert_eq!(unread_fonts(&report), [(LOCKED, "FontType0", 1)]);
        assert!(
            report.findings.iter().all(|f| f.rule != Rule::Font),
            "{report}"
        );
    }

    /// Every table the walk names what a font holds by is the model's, so a
    /// fault in an object first visited as one has its path.
    #[test]
    fn each_part_table_is_the_model_s() {
        for name in PARTS {
            assert!(
                crate::Model::embedded().grammar().table(name).is_some(),
                "{name}"
            );
        }
    }

    /// A file at `version` of a catalog, object 1, its page tree, 2, and
    /// its page, 3, whose `/Font` resources hold `fonts` as written, and
    /// `objects` besides, each its number and as written.
    fn fonts(version: &str, fonts: &str, objects: &[(u32, &str)]) -> Vec<u8> {
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << \
             {fonts} >> >> >>"
        );
        let mut all: Vec<(u32, &[u8])> = vec![
            (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (3, page.as_bytes()),
        ];
        all.extend(objects.iter().map(|&(n, body)| (n, body.as_bytes())));
        let size = all.iter().map(|&(n, _)| n).max().unwrap_or(0) + 1;
        fixture::assembled(version, &all, &format!("<< /Size {size} /Root 1 0 R >>"))
    }

    /// A stream of `entries` and `data`, as written.
    fn stream(entries: &str, data: &str) -> String {
        let length = data.len();
        format!("<< {entries} /Length {length} >>\nstream\n{data}\nendstream")
    }

    /// Every object held, as merged.
    const ALL: Hold = Hold::All(Made::Merged);

    /// `file` read beside its reading and checked, holding what `hold`
    /// does, under `options`.
    fn report_with(file: &[u8], hold: &Hold, options: &crate::check::Options) -> Report {
        let read = WithReading::new(file, &Options::DEFAULT).unwrap();
        check(&read, hold, options)
    }

    /// [`report_with`] the default options.
    fn report(file: &[u8], hold: &Hold) -> Report {
        report_with(file, hold, &crate::check::Options::default())
    }

    /// A font finding, as [`found`] gives it.
    type Found = (Option<u32>, String, String, String, String, String);

    /// Each font finding of `report`, of `file`: its object's number, path,
    /// table and key, value, the bytes it's at in the file or a stream's
    /// data, `-` there, and its code.
    fn found_in(file: &[u8], report: &Report) -> Vec<Found> {
        (report.findings.iter())
            .filter(|f| f.rule == Rule::Font)
            .map(|f| {
                let at = match f.at {
                    Some(at) if at.stream().is_none() => {
                        String::from_utf8_lossy(&file[at.start()..at.end()]).into_owned()
                    }
                    Some(_) => "-".to_string(),
                    None => String::new(),
                };
                (
                    f.object.map(|id| id.number),
                    f.path.clone(),
                    format!("{}/{}", f.table, f.key),
                    f.value.clone(),
                    at,
                    f.code.to_string(),
                )
            })
            .collect()
    }

    /// [`found_in`] `file`'s check, holding what `hold` does.
    fn found(file: &[u8], hold: &Hold) -> Vec<Found> {
        found_in(file, &report(file, hold))
    }

    /// A finding of [`found`]'s, in object `n`, at the path from the page's
    /// `/Font` (`F1/Widths`), of the row `table`, of `fault` told once, at
    /// `bytes`, its code its kind's.
    fn told(n: u32, path: &str, table: &str, fault: Fault, bytes: &str) -> Found {
        (
            Some(n),
            format!("Root/Pages/Kids[0]/Resources/Font/{path}"),
            table.to_string(),
            fault.to_string(),
            bytes.to_string(),
            code(fault.kind()).to_string(),
        )
    }

    /// The model's findings of `file`'s check, every object held: each
    /// one's object's number, table and key, and rule.
    fn model(file: &[u8]) -> Vec<(Option<u32>, String, Rule)> {
        let report = report(file, &ALL);
        (report.findings.iter())
            .filter(|f| f.rule != Rule::Font)
            .map(|f| {
                (
                    f.object.map(|id| id.number),
                    format!("{}/{}", f.table, f.key),
                    f.rule,
                )
            })
            .collect()
    }

    /// The rows a check counts as not checked for a font: why, its table,
    /// and how many.
    fn unread_fonts(report: &Report) -> Vec<(&str, &str, usize)> {
        (report.unchecked.iter())
            .filter(|(u, _)| u.column == "-" && u.key == "-" && u.why.starts_with("a font"))
            .map(|(u, &n)| (u.why.as_str(), u.table.as_str(), n))
            .collect()
    }

    /// A descriptor, object 5, with a `/CapHeight`, so that nothing is
    /// asked of its font's text.
    const DESCRIPTOR: (u32, &str) = (
        5,
        "<< /Type /FontDescriptor /FontName /Calibri /Flags 32 /FontBBox [0 0 1000 1000] \
         /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 >>",
    );

    /// A font of `subtype` named Calibri, which isn't one of the standard
    /// 14, its descriptor [`DESCRIPTOR`], and `entries` besides.
    fn calibri(subtype: &str, entries: &str) -> String {
        format!(
            "<< /Type /Font /Subtype /{subtype} /BaseFont /Calibri /FontDescriptor 5 0 R \
             {entries} >>"
        )
    }

    /// Three codes from the space, with a width each.
    const WIDTHS: &str = "/FirstChar 32 /LastChar 34 /Widths [500 500 500]";

    /// A Type 0 font, object 4, in `encoding`, of CIDFont object 6, its
    /// descriptor 7; and the CIDFont with `entries` besides.
    fn written_type0(encoding: &str, entries: &str) -> Vec<(u32, String)> {
        vec![
            (
                4,
                format!(
                    "<< /Type /Font /Subtype /Type0 /BaseFont /Batang /Encoding {encoding} \
                     /DescendantFonts [6 0 R] >>"
                ),
            ),
            (
                6,
                format!(
                    "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Batang /CIDSystemInfo \
                     << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
                     /FontDescriptor 7 0 R /CIDToGIDMap /Identity {entries} >>"
                ),
            ),
            (
                7,
                "<< /Type /FontDescriptor /FontName /Batang /Flags 4 /FontBBox [0 0 1000 1000] \
                 /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 >>"
                    .to_string(),
            ),
        ]
    }

    /// A CMap stream named `name`, of codes of two bytes, `/UseCMap`
    /// `uses` where it's given.
    fn cmap(name: &str, uses: Option<&str>) -> String {
        let uses = uses.map(|u| format!("/UseCMap {u}")).unwrap_or_default();
        cmap_of(
            name,
            &uses,
            "1 begincodespacerange <0000> <FFFF> endcodespacerange",
        )
    }

    /// A CMap stream named `name`, with `entries` besides, of `data`.
    fn cmap_of(name: &str, entries: &str, data: &str) -> String {
        stream(
            &format!(
                "/Type /CMap /CMapName /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering \
                 (Identity) /Supplement 0 >> {entries}"
            ),
            data,
        )
    }

    /// `objects`, made of what [`written_type0`] and the like give.
    fn borrowed(objects: &[(u32, String)]) -> Vec<(u32, &str)> {
        objects.iter().map(|(n, o)| (*n, o.as_str())).collect()
    }

    /// What pdf-fonts tells of a font that the walk can't say is found
    /// once, at its key and in its object: the font's number, its
    /// CIDFont's, its encoding's, a CMap's, the array a chain leads to; its
    /// path and table those of what its key is written in, an array written
    /// in place too, as the walk first visited it as a font or as what a
    /// font holds, else the font's.
    #[test]
    fn what_a_font_s_read_tells_that_the_walk_can_t_is_found_once_at_its_key() {
        let one = |font: String, more: &[(u32, &str)]| {
            let mut objects = vec![(4, font.as_str()), DESCRIPTOR];
            objects.extend_from_slice(more);
            found(&fonts("1.7", "/F1 4 0 R", &objects), &ALL)
        };
        // A TrueType font with no /Widths, which the model asks only of a
        // Type 1 font, at 1.7.
        assert_eq!(
            one(calibri("TrueType", ""), &[]),
            [told(4, "F1", "FontTrueType/Widths", Fault::NoWidths, "")]
        );
        // A TrueType font's /Widths of another length than its codes.
        assert_eq!(
            one(
                calibri("TrueType", "/FirstChar 32 /LastChar 34 /Widths [500 500]"),
                &[]
            ),
            [told(
                4,
                "F1",
                "FontTrueType/Widths",
                Fault::WidthsLength,
                "[500 500]"
            )]
        );
        // A /FirstChar past a byte's codes.
        assert_eq!(
            one(
                calibri("TrueType", "/FirstChar 300 /LastChar 300 /Widths [500]"),
                &[]
            ),
            [told(
                4,
                "F1",
                "FontTrueType/FirstChar",
                Fault::FirstChar,
                "300"
            )]
        );
        // A /Differences name past 255, in its encoding's object.
        let encoding = "<< /Type /Encoding /Differences [300 /A] >>";
        assert_eq!(
            one(
                calibri("TrueType", &format!("{WIDTHS} /Encoding 6 0 R")),
                &[(6, encoding)]
            ),
            [told(
                6,
                "F1/Encoding/Differences",
                "ArrayOfDifferences/1",
                Fault::Differences,
                "/A"
            )]
        );
        // A /ToUnicode that doesn't decode.
        let broken = stream("/Filter /ASCIIHexDecode", "zz");
        assert_eq!(
            one(
                calibri("TrueType", &format!("{WIDTHS} /ToUnicode 6 0 R")),
                &[(6, &broken)]
            ),
            [told(
                4,
                "F1",
                "FontTrueType/ToUnicode",
                Fault::ToUnicode,
                "6 0 R"
            )]
        );
        // A reference to a reference at /Widths, read through, as ISO
        // 32000-2 reads one (7.3.10): the widths read, nothing told. Of an
        // array one short, the array's length is told, at the array the
        // chain leads to.
        assert_eq!(
            one(
                calibri("TrueType", "/FirstChar 32 /LastChar 34 /Widths 6 0 R"),
                &[(6, "7 0 R"), (7, "[500 500 500]")]
            ),
            []
        );
        assert_eq!(
            one(
                calibri("TrueType", "/FirstChar 32 /LastChar 34 /Widths 6 0 R"),
                &[(6, "7 0 R"), (7, "[500 500]")]
            ),
            [told(
                4,
                "F1",
                "FontTrueType/Widths",
                Fault::WidthsLength,
                "6 0 R"
            )]
        );

        let cid = |encoding: &str, entries: &str, more: &[(u32, String)]| {
            let mut objects = written_type0(encoding, entries);
            objects.extend_from_slice(more);
            found(&fonts("1.7", "/F1 4 0 R", &borrowed(&objects)), &ALL)
        };
        // A /DescendantFonts of two.
        let mut two = written_type0("/Identity-H", "");
        two[0].1 = two[0].1.replace("[6 0 R]", "[6 0 R 6 0 R]");
        assert_eq!(
            found(&fonts("1.7", "/F1 4 0 R", &borrowed(&two)), &ALL),
            [told(
                4,
                "F1",
                "FontType0/DescendantFonts",
                Fault::DescendantFonts,
                "[6 0 R 6 0 R]"
            )]
        );
        // A /W and a /W2 cut short by an array where a range's last CID
        // goes, at that array, in the CIDFont; a /W2 is read where the font
        // writes vertically.
        assert_eq!(
            cid("/Identity-H", "/W [1 2 [500]]", &[]),
            [told(
                6,
                "F1/DescendantFonts[0]/W",
                "ArrayOfCIDGlyphMetricsW/2",
                Fault::W,
                "[500]"
            )]
        );
        assert_eq!(
            cid("/Identity-V", "/W2 [1 2 [-1000 500 880]]", &[]),
            [told(
                6,
                "F1/DescendantFonts[0]/W2",
                "ArrayOfCIDGlyphMetricsW2/2",
                Fault::W2,
                "[-1000 500 880]"
            )]
        );
        // A CMap chain that loops, in the CMap it comes back to.
        assert_eq!(
            cid(
                "8 0 R",
                "",
                &[
                    (8, cmap("Eight", Some("9 0 R"))),
                    (9, cmap("Nine", Some("8 0 R")))
                ]
            ),
            [told(8, "F1/Encoding", "CMapStream/-", Fault::UseCMap, "")]
        );
        // A CMap a /UseCMap names that doesn't decode, in it: the model
        // links a /UseCMap's stream to no table of a font's, so its path
        // and table are the font's.
        let broken = cmap_of("Nine", "/Filter /ASCIIHexDecode", "zz");
        assert_eq!(
            cid(
                "8 0 R",
                "",
                &[(8, cmap("Eight", Some("9 0 R"))), (9, broken)]
            ),
            [told(9, "F1", "FontType0/-", Fault::UseCMap, "")]
        );
    }

    /// What the walk says of a font by the model's rules isn't told again,
    /// at the key it's at, in place or through a reference: a Type 1 font's
    /// `/Widths` or `/FirstChar` missing, or its `/Widths` of another
    /// length, and a TrueType font's `/Widths` missing at 2.0; a Type 0
    /// font's `/DescendantFonts` missing, or empty, of a number or of a
    /// reference to nothing, which the walk finds at its element, written
    /// in place or an object of its own, or, where a key the model doesn't
    /// list is a finding, of two; an `/Encoding` or `/BaseEncoding` that's
    /// no encoding's name, by a reference too; a `/Differences` value
    /// that's a string; a metric that's no number in a `/W`; a `/ToUnicode`
    /// that's no stream; a `/UseCMap` to nothing or to a dictionary, which
    /// pdf-fonts tells in what it names; a CIDFont's `/Subtype` that's no
    /// CIDFont's; a name that's no predefined CMap's; and what's told of a
    /// value that refers to an object that doesn't read. A predefined CMap
    /// the build hasn't is nobody's.
    #[test]
    fn what_the_walk_says_of_a_font_is_found_by_it_alone() {
        let simple = |version: &str, font: String, more: &[(u32, &str)]| {
            let mut objects = vec![(4, font.as_str()), DESCRIPTOR];
            objects.extend_from_slice(more);
            fonts(version, "/F1 4 0 R", &objects)
        };
        let cid = |encoding: &str, entries: &str, more: &[(u32, String)]| {
            let mut objects = written_type0(encoding, entries);
            objects.extend_from_slice(more);
            fonts("1.7", "/F1 4 0 R", &borrowed(&objects))
        };
        // A Type 0 font whose /DescendantFonts is `entry`.
        let descendants = |entry: &str| {
            let mut objects = written_type0("/Identity-H", "");
            objects[0].1 = objects[0].1.replace("/DescendantFonts [6 0 R]", entry);
            fonts("1.7", "/F1 4 0 R", &borrowed(&objects))
        };
        // Each file, and the object, table and key, and rule of what the
        // walk finds there.
        type Said<'a> = (Option<u32>, &'a str, Rule);
        let encoding = |entries: &str| format!("<< /Type /Encoding {entries} >>");
        let to_nothing = cmap("Eight", Some("9 0 R"));
        let cases: Vec<(Vec<u8>, Said)> = vec![
            (
                simple("1.7", calibri("Type1", ""), &[]),
                (Some(4), "FontType1/Widths", Rule::Missing),
            ),
            (
                simple(
                    "1.7",
                    calibri("Type1", "/LastChar 34 /Widths [500 500 500]"),
                    &[],
                ),
                (Some(4), "FontType1/FirstChar", Rule::Missing),
            ),
            (
                simple("2.0", calibri("TrueType", ""), &[]),
                (Some(4), "FontTrueType/Widths", Rule::Missing),
            ),
            (
                simple(
                    "1.7",
                    calibri("Type1", "/FirstChar 32 /LastChar 34 /Widths [500 500]"),
                    &[],
                ),
                (Some(4), "FontType1/Widths", Rule::Special),
            ),
            (
                simple(
                    "1.7",
                    calibri("TrueType", &format!("{WIDTHS} /Encoding /Foo")),
                    &[],
                ),
                (Some(4), "FontTrueType/Encoding", Rule::Value),
            ),
            (
                simple(
                    "1.7",
                    calibri("TrueType", &format!("{WIDTHS} /Encoding 6 0 R")),
                    &[(6, "/Foo")],
                ),
                (Some(4), "FontTrueType/Encoding", Rule::Value),
            ),
            (
                simple(
                    "1.7",
                    calibri("TrueType", &format!("{WIDTHS} /Encoding 6 0 R")),
                    &[(6, &encoding("/BaseEncoding /Foo"))],
                ),
                (Some(6), "Encoding/BaseEncoding", Rule::Value),
            ),
            (
                simple(
                    "1.7",
                    calibri("TrueType", &format!("{WIDTHS} /Encoding 6 0 R")),
                    &[(6, &encoding("/Differences [32 (x)]"))],
                ),
                (Some(6), "ArrayOfDifferences/1", Rule::Type),
            ),
            (
                simple(
                    "1.7",
                    calibri("TrueType", &format!("{WIDTHS} /ToUnicode /Identity-H")),
                    &[],
                ),
                (Some(4), "FontTrueType/ToUnicode", Rule::Type),
            ),
            (
                cid("/Identity-H", "/W [1 [500 (x)]]", &[]),
                (Some(6), "ArrayOfNumbersGeneral/1", Rule::Type),
            ),
            (
                cid("8 0 R", "", &[(8, to_nothing.clone())]),
                (Some(8), "CMapStream/UseCMap", Rule::Unresolved),
            ),
            (
                cid(
                    "8 0 R",
                    "",
                    &[(8, to_nothing.clone()), (9, "<< >>".to_string())],
                ),
                (Some(8), "CMapStream/UseCMap", Rule::Type),
            ),
            (
                {
                    let mut objects = written_type0("/Identity-H", "");
                    objects[1].1 = objects[1].1.replace("/CIDFontType2", "/CIDFontType9");
                    fonts("1.7", "/F1 4 0 R", &borrowed(&objects))
                },
                (Some(6), "FontCIDType0/Subtype", Rule::Value),
            ),
            (
                cid("/Foo", "", &[]),
                (Some(4), "FontType0/Encoding", Rule::Value),
            ),
            (
                descendants(""),
                (Some(4), "FontType0/DescendantFonts", Rule::Missing),
            ),
            (
                descendants("/DescendantFonts []"),
                (Some(4), "ArrayOfDescendantFonts/0", Rule::Missing),
            ),
            (
                descendants("/DescendantFonts [5]"),
                (Some(4), "ArrayOfDescendantFonts/0", Rule::Type),
            ),
            (
                descendants("/DescendantFonts [99 0 R]"),
                (Some(4), "ArrayOfDescendantFonts/0", Rule::Unresolved),
            ),
            (
                {
                    let mut objects = written_type0("/Identity-H", "");
                    objects[0].1 = objects[0].1.replace("[6 0 R]", "8 0 R");
                    objects.push((8, "[]".to_string()));
                    fonts("1.7", "/F1 4 0 R", &borrowed(&objects))
                },
                (Some(8), "ArrayOfDescendantFonts/0", Rule::Missing),
            ),
        ];
        for (i, (file, said)) in cases.iter().enumerate() {
            let (object, key, rule) = *said;
            let said = (object, key.to_string(), rule);
            let report = report(file, &ALL);
            assert!(model(file).contains(&said), "case {i}: {report}");
            assert_eq!(found(file, &ALL), [], "case {i}: {report}");
        }

        // A /DescendantFonts of two, which the model lists one of: the
        // walk's alone where a key it doesn't list is a finding, as of an
        // object built, and found where it isn't.
        let two = descendants("/DescendantFonts [6 0 R 6 0 R]");
        let built = Hold::All(Made::Built);
        let checked = report(&two, &built);
        let unlisted = |f: &Finding| f.rule == Rule::Unlisted && f.key == "1";
        assert!(checked.findings.iter().any(unlisted), "{checked}");
        assert_eq!(found(&two, &built), [], "{checked}");
        assert_eq!(found(&two, &ALL).len(), 1);

        // A predefined CMap the build hasn't: nothing found, by either.
        let gbk = cid("/GBK-EUC-H", "", &[]);
        let checked = report(&gbk, &ALL);
        assert_eq!(found(&gbk, &ALL), [], "{checked}");
        assert!(
            (checked.findings.iter()).all(|f| f.key != "Encoding"),
            "{checked}"
        );

        // A CIDFont that doesn't read: the reader's, and what's told of the
        // /DescendantFonts naming it, not one CIDFont, isn't told either.
        let mut objects = written_type0("/Identity-H", "");
        objects[1].1 = "]".to_string();
        let damaged = fonts("1.7", "/F1 4 0 R", &borrowed(&objects));
        let said = (
            Some(4),
            "ArrayOfDescendantFonts/0".to_string(),
            Rule::Unresolved,
        );
        assert!(
            model(&damaged).contains(&said),
            "{}",
            report(&damaged, &ALL)
        );
        assert_eq!(found(&damaged, &ALL), []);
    }

    /// A `/ToUnicode` or an embedded CMap through filters the reader
    /// doesn't take isn't told as one that doesn't decode, nor its chain as
    /// one that can't be read whole, whether the walk finds its `/Filter`
    /// no filter's name or one the reader doesn't decode: the font is
    /// counted as not checked. Through a filter it takes whose data doesn't
    /// decode, it's told, and isn't counted.
    #[test]
    fn a_font_s_stream_through_filters_the_reader_doesn_t_take_is_counted() {
        let to_unicode = |filter: &str, data: &str| {
            let font = calibri("TrueType", &format!("{WIDTHS} /ToUnicode 6 0 R"));
            let to_unicode = stream(&format!("/Filter /{filter}"), data);
            fonts(
                "1.7",
                "/F1 4 0 R",
                &[(4, &font), DESCRIPTOR, (6, &to_unicode)],
            )
        };
        let cmap = |filter: &str| {
            let mut objects = written_type0("8 0 R", "");
            let data = "1 begincodespacerange <0000> <FFFF> endcodespacerange";
            objects.push((8, cmap_of("Eight", &format!("/Filter /{filter}"), data)));
            fonts("1.7", "/F1 4 0 R", &borrowed(&objects))
        };
        let plain = "1 beginbfchar <41> <0041> endbfchar";
        let cases = [
            (to_unicode("FooDecode", plain), "FontTrueType"),
            (to_unicode("JBIG2Decode", plain), "FontTrueType"),
            (cmap("FooDecode"), "FontType0"),
            (cmap("JBIG2Decode"), "FontType0"),
        ];
        for (i, (file, table)) in cases.iter().enumerate() {
            let checked = report(file, &ALL);
            assert_eq!(found_in(file, &checked), [], "case {i}: {checked}");
            assert_eq!(
                unread_fonts(&checked),
                [(UNFILTERED, *table, 1)],
                "case {i}: {checked}"
            );
        }
        let said = (
            Some(6),
            "ToUnicodeCMapStream/Filter".to_string(),
            Rule::Value,
        );
        assert!(model(&cases[0].0).contains(&said));
        let said = (Some(8), "CMapStream/Filter".to_string(), Rule::Value);
        assert!(model(&cases[2].0).contains(&said));

        let broken = to_unicode("ASCIIHexDecode", "zz");
        let checked = report(&broken, &ALL);
        assert_eq!(
            found_in(&broken, &checked),
            [told(
                4,
                "F1",
                "FontTrueType/ToUnicode",
                Fault::ToUnicode,
                "6 0 R"
            )]
        );
        assert_eq!(unread_fonts(&checked), []);
    }

    /// A font whose `/Subtype` names no kind of font as ISO 32000-2 and
    /// pdf-fonts both read it isn't read, nor counted, so nothing of the
    /// kind pdf-fonts would read it as is found: a Type 0 font whose
    /// `/Subtype` is misspelt or absent, where its read as a Type 1 font
    /// would tell its `/Widths` missing and `/Identity-H` no encoding; a
    /// dictionary that's no font at all, written in place or an object of
    /// its own; and a string, which it would read as a TrueType font where
    /// the walk takes a Type 3 one; each beside what the walk says of the
    /// `/Subtype`. Nor one through a reference to a reference, which ISO
    /// 32000-2 follows to a TrueType font's and pdf-fonts doesn't, so what
    /// would be found of that is missed, and its descriptor's `/CapHeight`
    /// can't be told. Through one reference it's read; where that leads to
    /// a damaged object, it names no kind, as pdf-fonts reads it (the read
    /// triage); and where it leads to an object that takes a password, it's
    /// read and counted.
    #[test]
    fn a_font_whose_subtype_names_no_kind_of_font_isn_t_read() {
        // A Type 0 font, its /Subtype as `subtype` writes it, its CIDFont's
        // /W cut short.
        let type0 = |subtype: &str| {
            let mut objects = written_type0("/Identity-H", "/W [1 2 [500]]");
            objects[0].1 = objects[0].1.replace("/Subtype /Type0", subtype);
            fonts("1.7", "/F1 4 0 R", &borrowed(&objects))
        };
        assert_eq!(
            found(&type0("/Subtype /Type0"), &ALL),
            [told(
                6,
                "F1/DescendantFonts[0]/W",
                "ArrayOfCIDGlyphMetricsW/2",
                Fault::W,
                "[500]"
            )]
        );
        // A string where a name goes, which pdf-fonts reads as the name it
        // spells, as PDFium does, where the walk takes the font for a Type
        // 3 one: a /FirstChar past a byte's codes is what its read would
        // tell.
        let string = calibri("TrueType", "/FirstChar 300 /LastChar 300 /Widths [500]")
            .replace("/Subtype /TrueType", "/Subtype (TrueType)");
        type Said<'a> = (Option<u32>, &'a str, Rule);
        let cases: Vec<(Vec<u8>, Said)> = vec![
            (
                type0("/Subtype /TypeO"),
                (Some(4), "FontType0/Subtype", Rule::Value),
            ),
            (type0(""), (Some(4), "FontType0/Subtype", Rule::Missing)),
            (
                fonts("1.7", "/F1 << >>", &[]),
                (Some(3), "FontType1/Subtype", Rule::Missing),
            ),
            (
                fonts("1.7", "/F1 4 0 R", &[(4, "<< /Value 1 >>")]),
                (Some(4), "FontType1/Subtype", Rule::Missing),
            ),
            (
                fonts("1.7", "/F1 4 0 R", &[(4, &string), DESCRIPTOR]),
                (Some(4), "FontType3/Subtype", Rule::Type),
            ),
        ];
        for (i, (file, said)) in cases.iter().enumerate() {
            let (object, key, rule) = *said;
            let said = (object, key.to_string(), rule);
            let checked = report(file, &ALL);
            assert!(model(file).contains(&said), "case {i}: {checked}");
            assert_eq!(found_in(file, &checked), [], "case {i}: {checked}");
            assert_eq!(unread_fonts(&checked), [], "case {i}: {checked}");
        }

        // A TrueType font with no /Widths at 1.7, its /Subtype `subtype`,
        // and `more` besides.
        let truetype = |subtype: &str, more: &[(u32, &str)]| {
            let font = calibri("TrueType", "").replace("/Subtype /TrueType", subtype);
            let mut objects = vec![(4, font.as_str()), DESCRIPTOR];
            objects.extend_from_slice(more);
            fonts("1.7", "/F1 4 0 R", &objects)
        };
        let no_widths = [told(4, "F1", "FontTrueType/Widths", Fault::NoWidths, "")];
        assert_eq!(
            found(&truetype("/Subtype 8 0 R", &[(8, "/TrueType")]), &ALL),
            no_widths
        );
        // Through a chain of references, as ISO 32000-2 reads it (7.3.10),
        // and pdf-fonts by its rules: the same.
        let chained = truetype("/Subtype 8 0 R", &[(8, "9 0 R"), (9, "/TrueType")]);
        let checked = report(&chained, &ALL);
        assert_eq!(found_in(&chained, &checked), no_widths, "{checked}");
        assert_eq!(unread_fonts(&checked), [], "{checked}");
        // On a loop of references, no name: not read.
        let looped = truetype("/Subtype 8 0 R", &[(8, "9 0 R"), (9, "8 0 R")]);
        let checked = report(&looped, &ALL);
        assert_eq!(found_in(&looped, &checked), [], "{checked}");
        assert_eq!(unread_fonts(&checked), [], "{checked}");
        // Through one reference to an object that doesn't parse: damaged,
        // which pdf-fonts reads as no /Subtype, so it names no kind of font
        // and isn't read, nor counted, though as a Type 1 font, as the walk
        // and pdf-fonts would both take it, its /FirstChar is past a byte's
        // codes.
        let past = calibri("TrueType", "/FirstChar 300 /LastChar 300 /Widths [500]")
            .replace("/Subtype /TrueType", "/Subtype 8 0 R");
        let objects = [(4, past.as_str()), DESCRIPTOR, (8, "<< /X ) >>")];
        let damaged = fonts("1.7", "/F1 4 0 R", &objects);
        let checked = report(&damaged, &ALL);
        assert_eq!(found_in(&damaged, &checked), [], "{checked}");
        assert_eq!(unread_fonts(&checked), [], "{checked}");

        // Its descriptor without /CapHeight, the font drawing A in
        // WinAnsiEncoding.
        let descriptor = DESCRIPTOR.1.replace("/CapHeight 700 ", "");
        let latin = |subtype: &str, more: &[(u32, &str)]| {
            let entries = "/FirstChar 65 /LastChar 65 /Widths [500] /Encoding /WinAnsiEncoding";
            let font = calibri("TrueType", entries).replace("/Subtype /TrueType", subtype);
            let mut objects = vec![(4, font.as_str()), (5, descriptor.as_str())];
            objects.extend_from_slice(more);
            cap_height(&report(&fonts("1.7", "/F1 4 0 R", &objects), &ALL))
        };
        let table = "FontDescriptorTrueType";
        assert_eq!(
            latin("/Subtype 8 0 R", &[(8, "/TrueType")]),
            missing(5, table)
        );
        // Through a chain, as ISO 32000-2 reads it (7.3.10), the same.
        assert_eq!(
            latin("/Subtype 8 0 R", &[(8, "9 0 R"), (9, "/TrueType")]),
            missing(5, table)
        );
        // On a loop, no kind of font, to the walk too: no descriptor of a
        // TrueType font is asked of.
        assert_eq!(
            latin("/Subtype 8 0 R", &[(8, "9 0 R"), (9, "8 0 R")]),
            made()
        );

        // Its /Subtype in an object stream of a file the reader can't open.
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << \
                    /Font << /F1 4 0 R >> >> >>";
        let font = calibri("TrueType", WIDTHS).replace("/Subtype /TrueType", "/Subtype 8 0 R");
        let objects = [
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (3, page),
            (4, &font),
            DESCRIPTOR,
        ];
        let trailer = "/Root 1 0 R /Encrypt << /Filter /Standard /V 2 >>";
        let locked = super::super::color::tests::packed(&objects, &[(8, "/TrueType")], trailer);
        let checked = report(&locked, &ALL);
        assert_eq!(found_in(&locked, &checked), [], "{checked}");
        assert_eq!(
            unread_fonts(&checked),
            [(LOCKED, "FontType1", 1)],
            "{checked}"
        );
    }

    /// What a font's read tells after an object or a stream of it doesn't
    /// read for what isn't the file's fault isn't found: pdf-fonts tells
    /// nothing once its read fails so, which this crate keeps as told. A
    /// TrueType font read in the order of its `/Differences`, its
    /// `/ToUnicode` and its `/FirstChar`, past 255, so that what's wrong with
    /// the last is told only by a read that gets past the second: whose
    /// `/ToUnicode` is an object in an object stream no key opens (an
    /// object's answer, locked), a stream through more filters than the
    /// reader takes (a stream's, past a cap), or a stream of a file no key
    /// opens (a stream's, locked); each counted as not checked, and what was
    /// read before it found. With a `/ToUnicode` that reads, both are found.
    #[test]
    fn a_font_s_read_tells_nothing_after_what_doesnt_read() {
        let font = calibri(
            "TrueType",
            "/FirstChar 300 /LastChar 300 /Widths [500] /Encoding 6 0 R /ToUnicode 11 0 R",
        );
        let encoding = "<< /Type /Encoding /Differences [300 /A] >>";
        let plain = stream("", "1 beginbfchar <41> <0041> endbfchar");
        let before = told(
            6,
            "F1/Encoding/Differences",
            "ArrayOfDifferences/1",
            Fault::Differences,
            "/A",
        );
        // The /ToUnicode reads: what's wrong with /FirstChar is told too.
        let objects = [(4, font.as_str()), DESCRIPTOR, (6, encoding), (11, &plain)];
        let clean = fonts("1.7", "/F1 4 0 R", &objects);
        let read = found(&clean, &ALL);
        assert_eq!(read.len(), 2, "{read:?}");
        assert_eq!(read[0], before);
        let after = read[1].clone();
        assert_eq!(unread_fonts(&report(&clean, &ALL)), []);
        // An object's answer: the /ToUnicode in an object stream no key opens.
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << \
                    /Font << /F1 4 0 R >> >> >>";
        let objects = [
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (3, page),
            (4, &font),
            DESCRIPTOR,
            (6, encoding),
        ];
        let locked = "/Root 1 0 R /Encrypt << /Filter /Standard /V 2 >>";
        let object = super::super::color::tests::packed(&objects, &[(11, &plain)], locked);
        // A stream's, past a cap: 26 filters, where the reader takes 25.
        let filters = format!("/Filter [{}]", ["/AHx"; 26].join(" "));
        let past = stream(&filters, "41>");
        let objects = [(4, font.as_str()), DESCRIPTOR, (6, encoding), (11, &past)];
        let capped = fonts("1.7", "/F1 4 0 R", &objects);
        // A stream's, locked: the same font, its /ToUnicode written in a
        // file no key opens.
        let mut all: Vec<(u32, &[u8])> = vec![
            (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (3, page.as_bytes()),
            (4, font.as_bytes()),
            (DESCRIPTOR.0, DESCRIPTOR.1.as_bytes()),
            (6, encoding.as_bytes()),
            (11, plain.as_bytes()),
        ];
        all.sort_by_key(|&(n, _)| n);
        let trailer = format!("<< /Size 12 {locked} >>");
        let stream_locked = fixture::assembled("1.7", &all, &trailer);
        for (file, why) in [(object, LOCKED), (capped, CAPPED), (stream_locked, LOCKED)] {
            let checked = report(&file, &ALL);
            assert_eq!(
                unread_fonts(&checked),
                [(why, "FontTrueType", 1)],
                "{checked}"
            );
            let found = found_in(&file, &checked);
            assert_eq!(found, std::slice::from_ref(&before), "{after:?}");
        }
    }

    /// A font not read whole for what isn't the file's fault is counted as
    /// not checked, once, its table the font's, where the font or what it's
    /// written in is held, and what was read of it before is found all the
    /// same: one whose `/ToUnicode` is in an object stream of a file the
    /// reader can't open, whose read stops there, and nothing after it
    /// found; a CMap chain past 512; and fonts past the file's budget for
    /// their streams, those before it read.
    #[test]
    fn a_font_not_read_whole_for_what_isnt_the_file_s_fault_is_counted() {
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << \
                    /Font << /F1 4 0 R >> >> >>";
        // Its /Differences read before its /ToUnicode, and its /FirstChar
        // after.
        let font = calibri(
            "TrueType",
            "/FirstChar 300 /LastChar 300 /Widths [500] /Encoding 6 0 R /ToUnicode 11 0 R",
        );
        let objects = [
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (3, page),
            (4, &font),
            DESCRIPTOR,
            (6, "<< /Type /Encoding /Differences [300 /A] >>"),
        ];
        let trailer = "/Root 1 0 R /Encrypt << /Filter /Standard /V 2 >>";
        let to_unicode = stream("", "1 beginbfchar <41> <0041> endbfchar");
        let locked = super::super::color::tests::packed(&objects, &[(11, &to_unicode)], trailer);
        let checked = report(&locked, &ALL);
        assert_eq!(
            unread_fonts(&checked),
            [(LOCKED, "FontTrueType", 1)],
            "{checked}"
        );
        assert_eq!(
            found(&locked, &ALL),
            [told(
                6,
                "F1/Encoding/Differences",
                "ArrayOfDifferences/1",
                Fault::Differences,
                "/A"
            )]
        );
        let only = |n| Hold::Only([(ObjectRef::new(n, 0), Made::Merged)].into());
        assert_eq!(unread_fonts(&report(&locked, &only(4))).len(), 1);
        assert_eq!(unread_fonts(&report(&locked, &only(3))), []);

        // CMaps 8 to 520, each using the next.
        let chain: Vec<(u32, String)> = (8..521)
            .map(|n| (n, cmap(&format!("C{n}"), Some(&format!("{} 0 R", n + 1)))))
            .collect();
        let mut objects = written_type0("8 0 R", "");
        objects.extend(chain);
        let long = fonts("1.7", "/F1 4 0 R", &borrowed(&objects));
        let checked = report(&long, &ALL);
        assert_eq!(
            unread_fonts(&checked),
            [(CMAPS, "FontType0", 1)],
            "{checked}"
        );
        assert_eq!(found_in(&long, &checked), []);

        // Two fonts, each a /ToUnicode of 36 bytes and a /Differences name
        // past 255, within 40 bytes: the second's read stops at its
        // /ToUnicode, after its /Differences.
        let differences = "/Encoding << /Differences [300 /A] >>";
        let font = |to_unicode: u32| {
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica {differences} /ToUnicode \
                 {to_unicode} 0 R >>"
            )
        };
        let (first, second) = (font(6), font(7));
        let to_unicode = stream("", "1 beginbfchar <41> <0041> endbfchar");
        let two = fonts(
            "1.7",
            "/F1 4 0 R /F2 5 0 R",
            &[
                (4, &first),
                (5, &second),
                (6, &to_unicode),
                (7, &to_unicode),
            ],
        );
        let options = crate::check::Options {
            font_budget: Some(40),
            ..crate::check::Options::default()
        };
        let checked = report_with(&two, &ALL, &options);
        assert_eq!(
            unread_fonts(&checked),
            [(BUDGET, "FontType1", 1)],
            "{checked}"
        );
        let past = |n, font: &str| {
            let path = format!("{font}/Encoding/Differences");
            told(n, &path, "ArrayOfDifferences/1", Fault::Differences, "/A")
        };
        assert_eq!(found_in(&two, &checked), [past(4, "F1"), past(5, "F2")]);
        // Within the budget, both read.
        assert_eq!(unread_fonts(&report(&two, &ALL)), []);

        // A /ToUnicode through more filters than the reader takes, past a
        // cap it reads under: past a cap, not the budget.
        let filters = format!("/Filter [{}]", ["/AHx"; 26].join(" "));
        let to_unicode = stream(&filters, "41>");
        let capped = fonts("1.7", "/F1 4 0 R", &[(4, &font(5)), (5, &to_unicode)]);
        let checked = report(&capped, &ALL);
        assert_eq!(
            unread_fonts(&checked),
            [(CAPPED, "FontType1", 1)],
            "{checked}"
        );
    }

    /// A Type 0 font named by a predefined CMap, as its `/Encoding` or as
    /// what its CMap uses, is found nothing of: this build reads no
    /// predefined CMap, and pdf-fonts tells each as one it hasn't, or as one
    /// PDFium hasn't (CNS-EUC-H), neither the font's.
    #[test]
    fn a_font_by_a_predefined_cmap_is_found_nothing_of() {
        for encoding in ["/UniJIS-UCS2-H", "/90ms-RKSJ-V", "/CNS-EUC-H", "8 0 R"] {
            let mut objects = written_type0(encoding, "");
            let uses = "1 begincodespacerange <0000> <FFFF> endcodespacerange\n/GBK-EUC-H usecmap";
            objects.push((8, cmap_of("Eight", "", uses)));
            let file = fonts("1.7", "/F1 4 0 R", &borrowed(&objects));
            let checked = report(&file, &ALL);
            assert_eq!(found_in(&file, &checked), [], "{encoding}");
            assert_eq!(unread_fonts(&checked), [], "{encoding}");
        }
    }

    /// What two fonts' reads tell in one object is told once, by the first:
    /// an encoding two fonts share, and a font two pages share, which the
    /// walk reaches and reads once.
    #[test]
    fn what_two_reads_tell_in_one_object_is_told_once() {
        let page = |fonts: &str| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font \
                 << {fonts} >> >> >>"
            )
        };
        let (first, second) = (page("/F1 4 0 R /F2 6 0 R"), page("/F1 4 0 R"));
        let font = calibri("TrueType", &format!("{WIDTHS} /Encoding 7 0 R"));
        let objects: [(u32, &[u8]); 8] = [
            (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
            (2, b"<< /Type /Pages /Kids [3 0 R 8 0 R] /Count 2 >>"),
            (3, first.as_bytes()),
            (8, second.as_bytes()),
            (4, font.as_bytes()),
            (6, font.as_bytes()),
            (DESCRIPTOR.0, DESCRIPTOR.1.as_bytes()),
            (7, b"<< /Type /Encoding /Differences [300 /A] >>"),
        ];
        let file = fixture::assembled("1.7", &objects, "<< /Size 9 /Root 1 0 R >>");
        assert_eq!(
            found(&file, &ALL),
            [told(
                7,
                "F1/Encoding/Differences",
                "ArrayOfDifferences/1",
                Fault::Differences,
                "/A"
            )]
        );
    }

    /// A font's finding is found where its object is held: a font of its
    /// own, held or not, whatever holds its page; one written in place,
    /// where its page is.
    #[test]
    fn a_font_s_finding_is_held_where_its_object_is() {
        let only = |n| Hold::Only([(ObjectRef::new(n, 0), Made::Merged)].into());
        let short = "/FirstChar 32 /LastChar 34 /Widths [500 500]";
        let font = calibri("TrueType", short);
        let own = fonts("1.7", "/F1 4 0 R", &[(4, &font), DESCRIPTOR]);
        let length = Fault::WidthsLength;
        let told_at = |n| told(n, "F1", "FontTrueType/Widths", length, "[500 500]");
        assert_eq!(found(&own, &only(4)), [told_at(4)]);
        assert_eq!(found(&own, &only(3)), []);
        let in_place = fonts("1.7", &format!("/F1 {font}"), &[DESCRIPTOR]);
        assert_eq!(found(&in_place, &only(3)), [told_at(3)]);
        assert_eq!(found(&in_place, &only(2)), []);
    }

    /// A font finding is carried by a like one, whose count differs: by
    /// number, by path and from a source; one of a kind the earlier report
    /// hasn't is the file's own.
    #[test]
    fn a_font_finding_is_carried_whatever_its_count() {
        let report = |names: &str, widths: &str| {
            let options = crate::check::Options {
                paths: true,
                ..crate::check::Options::default()
            };
            let font = calibri(
                "TrueType",
                &format!("{widths} /Encoding << /Differences [300 {names}] >>"),
            );
            let file = fonts("1.7", "/F1 4 0 R", &[(4, &font), DESCRIPTOR]);
            report_with(&file, &ALL, &options)
        };
        fn values(found: Vec<&Finding>) -> Vec<&str> {
            (found.into_iter())
                .filter(|f| f.rule == Rule::Font)
                .map(|f| f.value.as_str())
                .collect()
        }
        let differences = Fault::Differences.to_string();
        let none = Fault::NoWidths.to_string();
        let before = report("/A /B", "");
        let after = report("/A", WIDTHS);
        let twice = format!("{differences}, 2 times");
        assert_eq!(
            values(before.findings.iter().collect()),
            [twice.as_str(), &none],
            "{before}"
        );
        assert_eq!(
            values(after.findings.iter().collect()),
            [differences.as_str()],
            "{after}"
        );
        assert_eq!(values(after.since(&before)), Vec::<&str>::new());
        assert_eq!(values(after.by_path(&before)), Vec::<&str>::new());
        assert_eq!(values(after.beyond(&[&before])), Vec::<&str>::new());
        assert_eq!(values(before.since(&after)), [none.as_str()]);
        assert_eq!(values(before.by_path(&after)), [none.as_str()]);
        assert_eq!(values(before.beyond(&[&after])), [none.as_str()]);
    }

    /// A font read before the walk, as its descriptor lacks `/CapHeight`,
    /// isn't read again after it: its streams decode within the budget
    /// once, its `/ToUnicode` giving a code it draws a Latin letter, and
    /// what its read tells is found once.
    #[test]
    fn a_font_read_before_the_walk_isn_t_read_again() {
        let descriptor = DESCRIPTOR.1.replace("/CapHeight 700 ", "");
        let font = calibri(
            "TrueType",
            "/FirstChar 32 /LastChar 34 /Widths [500 500] /Encoding /WinAnsiEncoding \
             /ToUnicode 6 0 R",
        );
        let to_unicode = stream("", "1 beginbfchar <20> <0041> endbfchar");
        let file = fonts(
            "1.7",
            "/F1 4 0 R",
            &[(4, &font), (5, &descriptor), (6, &to_unicode)],
        );
        let options = crate::check::Options {
            font_budget: Some(36),
            ..crate::check::Options::default()
        };
        let checked = report_with(&file, &ALL, &options);
        assert_eq!(unread_fonts(&checked), [], "{checked}");
        assert_eq!(cap_height(&checked), missing(5, "FontDescriptorTrueType"));
        assert_eq!(
            found_in(&file, &checked),
            [told(
                4,
                "F1",
                "FontTrueType/Widths",
                Fault::WidthsLength,
                "[500 500]"
            )]
        );
    }
}
