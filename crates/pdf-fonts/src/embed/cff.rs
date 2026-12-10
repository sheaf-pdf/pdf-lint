//! A program whose outlines are CFF's, an OpenType font's `CFF ` table (Adobe's
//! Technical Note #5176), read, checked and cut by cff-font within the call's
//! [`Budget`]: each glyph kept under a CID that's its own number in the program, of
//! the collection Adobe-Identity-0, so that a code drawn is its glyph's number, as a
//! TrueType program's is, whatever a cut keeps.
//!
//! cff-font is given what's left of the budget as its own limits at each call: the
//! work left as its work, and the memory left as its working memory and, where the cut
//! is a scratch no one gets ([`check`]), as its output's cap, each apart; where the cut
//! is the stream written ([`cut`]), or the one every write of a program whose licence
//! asks it to be embedded whole writes ([`check`] of it), its output's cap is the
//! budget's stream limit, so a cut past the budget's `stream_bytes` is refused alone.
//! The work it does is charged back on every path, a refusal's too, and the stream
//! written is charged as memory; its working memory is given back by the time it
//! returns. Its errors are said in this crate's words ([`said`]), so that none of its
//! types is this crate's API.

use cff_font::dict::{Dict, Number, Operator};
use cff_font::{
    Cids, Collection, Exhausted, Fault, Font, FontSet, Keying, Limits, OUTPUT_BYTES, Place, Refusal,
};
use pdf_objects::limits::{Budget, BudgetExhausted};

use super::Error;
use super::subset::Subset;

/// How a program is cut: each glyph by a CID that's its own number in the program, of
/// Adobe-Identity-0, so that the cut's charset gives each its number, its CIDFont maps
/// a CID to its glyph with no `/CIDToGIDMap` (ISO 32000-2, 9.7.4.2), and a name-keyed
/// program is written as a CIDFont of one Font DICT.
const KEYING: Keying<'static> = Keying::Cid {
    cids: Cids::Gid,
    collection: Collection::ADOBE_IDENTITY,
};

/// What a program's `CFF ` table that doesn't read, or reads with a fault, is refused
/// as.
const MALFORMED: Error = Error::Malformed { table: "CFF " };

/// What [`Error::Charstring`] says of a program past the 65,535 bytes a charstring may
/// be, as it's read or once its calls are renumbered: which a cut of a program
/// [`check`] took may still come to, where its calls' numbers are written anew, and
/// which [`cut`] then writes whole.
pub(crate) const TOO_LONG: &str =
    "its program, or a subroutine it calls, is past the 65,535 bytes a charstring may be";

/// How far the scale a program's `FontMatrix` draws its glyphs at may be from one over
/// its units per em, as a share of it: a part in 65,536, which a scale written to six
/// digits is within, and which moves a box of an em's side by a 65th of a thousandth.
const MATRIX_SCALE: f64 = 1.0 / 65_536.0;

/// Table 9's `FontMatrix`, `0.001 0 0 0.001 0 0`: a font's that gives none.
const DEFAULT_MATRIX: [f64; 6] = [0.001, 0.0, 0.0, 0.001, 0.0, 0.0];

/// The `FontMatrix` that draws a glyph as its charstring has it.
const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// The scale `font`'s glyphs are drawn at as its `CFF ` given bare is drawn, which is
/// how the font written of it is: where the `FontMatrix` in effect for every glyph is
/// one scale alone, the same across and up, its other terms and its offsets 0. A
/// name-keyed font's is its Top DICT's, or Table 9's where it gives none. A CIDFont's,
/// for each Font DICT a glyph takes, is the Top DICT's where the Font DICT gives none,
/// the Font DICT's where the Top DICT gives none, Table 9's where neither does, and the
/// Top DICT's where the Font DICT's is the identity, as PDFium draws each of these as of
/// chromium/8152. None for any other: two matrices that aren't, which PDFium draws as no
/// product of them, Font DICTs of two scales, or a matrix that turns, slants, flips or
/// moves.
pub(crate) fn scale(font: &Font<'_>) -> Option<f64> {
    let given = |dict: &Dict<'_>| -> Option<[f64; 6]> {
        let numbers: [Number; 6] = dict.get(Operator::FontMatrix)?.try_into().ok()?;
        Some(numbers.map(Number::to_f64))
    };
    let top = given(font.top_dict());
    let alone =
        |[a, b, c, d, e, f]: [f64; 6]| (a > 0.0 && a == d && [b, c, e, f] == [0.0; 4]).then_some(a);
    if !font.is_cid() {
        return alone(top.unwrap_or(DEFAULT_MATRIX));
    }
    // The Font DICTs its glyphs take, which a cut keeps.
    let mut taken = [false; 256];
    for glyph in 0..u16::try_from(font.glyph_count()).ok()? {
        taken[usize::from(font.fd_index(glyph)?)] = true;
    }
    let mut scale = None;
    for fd in (0..taken.len()).filter(|&fd| taken[fd]) {
        let own = font.font_dict(fd).and_then(given);
        let in_effect = match (top, own) {
            (None, None) => DEFAULT_MATRIX,
            (Some(matrix), None) | (None, Some(matrix)) => matrix,
            (Some(top), Some(own)) if own == IDENTITY => top,
            (Some(_), Some(_)) => return None,
        };
        let this = alone(in_effect)?;
        match scale {
            Some(scale) if scale != this => return None,
            _ => scale = Some(this),
        }
    }
    scale
}

/// Whether `font`'s glyphs are drawn at `upem` units an em ([`scale`]), as a reader of
/// the program given draws them, by its `head`'s units per em, whatever its matrix:
/// so that the font written of it, drawn by its matrix, draws the program's glyphs at
/// the program's size, and its `/W` and descriptor, in thousandths of the `head`'s em,
/// fit them.
fn drawn_at(font: &Font<'_>, upem: u16) -> bool {
    scale(font).is_some_and(|scale| (scale * f64::from(upem) - 1.0).abs() <= MATRIX_SCALE)
}

/// Where cff-font is called: opening a program, whose cut is a scratch, or one whose
/// licence asks it to be embedded whole, whose cut is what every write of it writes, or
/// writing one, whose cut is the stream written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// [`check`]: the whole program cut, and the bytes let go.
    Open,
    /// [`check`] of a program whose licence asks it to be embedded whole: the whole
    /// program cut as every write of it is, held to what a stream may be as they are,
    /// and the bytes let go.
    OpenWhole,
    /// [`cut`]: the program cut to the glyphs drawn, the stream written.
    Write,
}

/// cff-font's limits for a call at `stage`, from what's left of `budget`: its work and
/// its memory, and the output's cap the memory at `open`, where it's a scratch, and
/// the stream limit when writing, or opening a program every write of which is whole.
fn limits(budget: &Budget, stage: Stage) -> Limits {
    let output = match stage {
        Stage::Open => budget.memory_remaining(),
        Stage::OpenWhole | Stage::Write => budget.stream_limit(),
    };
    Limits::DEFAULT
        .with_work(budget.work_remaining())
        .with_working(budget.memory_remaining())
        .with_output(output)
}

/// Charges `budget` the work cff-font did within `cff`, which was given what was left
/// of it, so all of it is charged.
fn charge_back(budget: &mut Budget, cff: &cff_font::Budget) {
    debug_assert_eq!(cff.working_used(), 0, "cff-font holds nothing after a call");
    let used = cff.work_used().min(budget.work_remaining());
    let _ = budget.charge_work(used);
}

/// Refused unless `table`, a program's `CFF `, is one font that reads with no fault,
/// of `glyphs` glyphs, as its `maxp` says, drawn at the `upem` units an em its `head`
/// gives ([`drawn_at`]), and is cut whole, every glyph by its own number ([`KEYING`]):
/// so that every cut of it is a part of that one, and refused for nothing it holds.
/// Where it's `whole_only`, its licence asking it to be embedded whole, the cut is held
/// to `budget`'s stream limit, as every write of it is. The work charged to `budget`,
/// the cut let go.
pub(crate) fn check(
    table: &[u8],
    glyphs: u16,
    upem: u16,
    whole_only: bool,
    budget: &mut Budget,
) -> Result<(), Error> {
    let stage = match whole_only {
        true => Stage::OpenWhole,
        false => Stage::Open,
    };
    let mut cff = cff_font::Budget::new(limits(budget, stage));
    let mut first = None;
    let checked = checked(table, (glyphs, upem), stage, budget, &mut cff, &mut first);
    charge_back(budget, &cff);
    checked
}

/// [`check`] at `stage` within `cff`, of a program of `glyphs` glyphs and `upem` units
/// an em, the first fault in `first`: refused at the first fault, once a step that
/// heard it ends.
fn checked(
    table: &[u8],
    (glyphs, upem): (u16, u16),
    stage: Stage,
    outer: &Budget,
    cff: &mut cff_font::Budget,
    first: &mut Option<(Place, Fault)>,
) -> Result<(), Error> {
    let say = |error| said(error, outer, stage);
    let set = FontSet::read(table, cff, &mut *first).map_err(say)?;
    // An OpenType font's `CFF ` holds one font, and a `/FontFile3` one (9.9.1).
    if first.is_some() || set.font_count() != 1 {
        return Err(MALFORMED);
    }
    let font = set.font(0, cff, &mut *first).map_err(say)?;
    let whole = match (first.is_some(), font.glyph_count() == usize::from(glyphs)) {
        (true, _) => Err(MALFORMED),
        // OpenType has a `CFF `'s glyphs and its `maxp`'s the same.
        (false, false) => Err(Error::Malformed { table: "maxp" }),
        (false, true) if !drawn_at(&font, upem) => Err(MALFORMED),
        (false, true) => {
            let all: Vec<u16> = (0..glyphs).collect();
            let mut scratch = Vec::new();
            font.subset(&all, KEYING, cff, &mut *first, &mut scratch)
                .map(|subset| subset.release(cff))
                .map_err(say)
        }
    };
    font.release(cff);
    whole?;
    match first {
        Some(_) => Err(MALFORMED),
        None => Ok(()),
    }
}

/// `table`, a program's `CFF ` of `count` glyphs that [`check`] took, cut to `glyphs`,
/// the glyphs of it to keep (`.notdef` kept whatever they are), and its name, its Name
/// INDEX's: the cut within `budget`'s stream limit, its bytes charged to its memory,
/// the work charged. Where a glyph's charstring, its subroutines' numbers written anew
/// for the cut, would be past the 65,535 bytes a charstring may be, which `check`'s
/// whole cut can't have found, the program is cut whole instead, every glyph, which
/// `check` proved is written so, the work of both charged: and whether it was.
pub(crate) fn cut<'a>(
    table: &'a [u8],
    glyphs: &[u16],
    count: u16,
    budget: &mut Budget,
) -> Result<(Subset, &'a [u8], bool), Error> {
    match cut_once(table, glyphs, budget) {
        Ok((cut, name)) => return Ok((cut, name, false)),
        Err(Short::Refused(error)) => return Err(error),
        Err(Short::TooLong { .. }) => {}
    }
    let all: Vec<u16> = (0..count).collect();
    match cut_once(table, &all, budget) {
        Ok((cut, name)) => Ok((cut, name, true)),
        Err(Short::Refused(error)) => Err(error),
        // Not of a program `check` took, but said as it would be.
        Err(Short::TooLong { glyph }) => Err(Error::Charstring {
            glyph,
            why: TOO_LONG,
        }),
    }
}

/// Why a cut ([`cut_once`]) wasn't made: a glyph's charstring too long once its
/// subroutines' numbers are written anew for it, or anything else, said in this
/// crate's words.
enum Short {
    /// The glyph, by its number in the program.
    TooLong {
        glyph: u16,
    },
    Refused(Error),
}

/// [`cut`] to `glyphs` alone, within `budget`.
fn cut_once<'a>(
    table: &'a [u8],
    glyphs: &[u16],
    budget: &mut Budget,
) -> Result<(Subset, &'a [u8]), Short> {
    let mut cff = cff_font::Budget::new(limits(budget, Stage::Write));
    let mut first = None;
    let mut program = Vec::new();
    let made = cut_in(table, glyphs, &mut cff, &mut first, &mut program);
    // Said within what was left of `budget` as cff-font was called, before its work
    // is charged.
    let made = made.map_err(|error| match error {
        cff_font::Error::Charstring {
            glyph,
            why: Refusal::TooLong { .. },
            ..
        } => Short::TooLong { glyph },
        error => Short::Refused(said(error, budget, Stage::Write)),
    });
    charge_back(budget, &cff);
    let (glyphs, name) = made?;
    // The program read with no fault at `open`, and so every cut of it.
    debug_assert!(
        first.is_none(),
        "a fault cutting a program opened: {first:?}"
    );
    if first.is_some() {
        return Err(Short::Refused(MALFORMED));
    }
    // Within the stream limit, so within what's left.
    budget
        .charge_memory(program.len())
        .map_err(|exhausted| Short::Refused(exhausted.into()))?;
    Ok((Subset { program, glyphs }, name))
}

/// [`cut_once`] within `cff`, the first fault in `first`, the cut appended to `out`:
/// the glyphs kept, by their numbers in the program, and its name.
fn cut_in<'a>(
    table: &'a [u8],
    glyphs: &[u16],
    cff: &mut cff_font::Budget,
    first: &mut Option<(Place, Fault)>,
    out: &mut Vec<u8>,
) -> Result<(Vec<u16>, &'a [u8]), cff_font::Error> {
    let set = FontSet::read(table, cff, &mut *first)?;
    let font = set.font(0, cff, &mut *first)?;
    let name = font.name();
    let subset = font.subset(glyphs, KEYING, cff, &mut *first, out);
    font.release(cff);
    let subset = subset?;
    let kept = subset.glyphs().to_vec();
    subset.release(cff);
    Ok((kept, name))
}

/// cff-font's `error`, met at `stage` within what was left of `outer`, in this crate's
/// words: its budget's running out as `outer`'s ([`Error::Budget`]), but for a cut
/// past the stream limit where that's `outer`'s `stream_bytes`, or past what a CFF can
/// hold, refused alone ([`Error::Limit`]); a glyph's charstring refused as
/// [`Error::Charstring`], with why; and anything else, the table's structure, its
/// charstrings' type, or what a keying by the glyphs' own numbers can't meet, as a
/// malformed `CFF `.
pub(crate) fn said(error: cff_font::Error, outer: &Budget, stage: Stage) -> Error {
    use cff_font::Error as Cff;

    match error {
        Cff::Exhausted(exhausted) => ran_out(exhausted, outer, stage),
        Cff::TooLarge { bytes } if bytes > OUTPUT_BYTES => Error::Limit {
            bytes,
            limit: OUTPUT_BYTES,
        },
        // The cut's memory not given.
        Cff::TooLarge { bytes } => memory(outer, bytes),
        Cff::Charstring { glyph, why, .. } => Error::Charstring {
            glyph,
            why: phrase(why),
        },
        _ => MALFORMED,
    }
}

/// cff-font's budget's running out, at `stage`, as `outer`'s: what it used beside
/// what `outer` had used.
fn ran_out(exhausted: Exhausted, outer: &Budget, stage: Stage) -> Error {
    match exhausted {
        Exhausted::Work {
            used, requested, ..
        } => Error::Budget(BudgetExhausted::Work {
            used: outer.work_used().saturating_add(used),
            requested,
            limit: outer.work_limit(),
        }),
        Exhausted::Working {
            used, requested, ..
        } => Error::Budget(BudgetExhausted::Memory {
            used: outer.memory_used().saturating_add(used),
            requested,
            limit: outer.memory_limit(),
        }),
        // Past the stream limit, the item alone where that's the stream's cap.
        Exhausted::Output { bytes, .. }
            if stage != Stage::Open && outer.memory_remaining() > outer.stream_bytes() =>
        {
            Error::Limit {
                bytes,
                limit: outer.stream_bytes(),
            }
        }
        Exhausted::Output { bytes, .. } => memory(outer, bytes),
        // A kind of running out cff-font may come to have: the memory's, at least a
        // byte past what's left.
        _ => memory(outer, outer.memory_remaining().saturating_add(1)),
    }
}

/// `outer`'s memory run out by `requested` bytes more.
fn memory(outer: &Budget, requested: usize) -> Error {
    Error::Budget(BudgetExhausted::Memory {
        used: outer.memory_used(),
        requested,
        limit: outer.memory_limit(),
    })
}

/// Why a glyph's charstring is refused, in a phrase of this crate's, for a message.
fn phrase(why: Refusal) -> &'static str {
    match why {
        Refusal::Truncated => "a number, an escape or a mask runs past its program's end",
        Refusal::Reserved { .. } => "it holds an operator Type 2 charstrings reserve",
        Refusal::TooLong { .. } => TOO_LONG,
        Refusal::StackOverflow => "it pushes past the 48 arguments the stack holds",
        Refusal::StackUnderflow { .. } => "an operator takes more arguments than the stack holds",
        Refusal::TooDeep => "its subroutine calls nest past 10 deep",
        Refusal::ComputedSubr { .. } => "a subroutine's number is computed as it runs",
        Refusal::FractionalSubr => "a subroutine's number has a fraction",
        Refusal::NoSuchSubr { .. } => "it calls a subroutine the program hasn't",
        Refusal::TransientIndex { .. } => "it puts or gets an element past the transient array",
        Refusal::OutOfRange { .. } => "it indexes or rolls elements the stack hasn't",
        Refusal::Random => "it uses `random`, whose numbers no subset can keep",
        Refusal::ReturnInGlyph => "it returns from its own program, which no call made",
        Refusal::AfterEndingCall => "it has bytes after a call whose subroutine ended it",
        Refusal::TooManyStems { .. } => "it declares past the 96 stem hints a glyph may",
        Refusal::SeacInCidFont => {
            "it's an accented glyph by `seac`, which a CID-keyed font can't name"
        }
        Refusal::SeacCode { .. } => "its `seac` gives a code the Standard Encoding hasn't",
        Refusal::SeacGlyph { .. } => "its `seac` names a glyph the program hasn't",
        Refusal::SeacNested { .. } => "its `seac` names a glyph that's a `seac` itself",
        Refusal::MaskWidths { .. } => "a subroutine's hint mask is read at two widths",
        _ => "its charstring is one no subset keeps",
    }
}
