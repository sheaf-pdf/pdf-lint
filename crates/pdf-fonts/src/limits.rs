//! What a font is read under, and the strings content shows: the call's
//! [`Budget`], and the constants reading stops at whatever it's given.
//!
//! A font's reading spends the budget it's given
//! ([`Font::read`](crate::Font::read)): what its streams decompress to, and what
//! drawing its glyphs costs, of its memory, in bytes; what scanning a Type 1
//! program reads, a unit of work each [`WORK_BYTES`] bytes read as tokens or names
//! looked for, and what reading a CFF program's charset and encoding does, past
//! what's left of which the program is refused before it's read
//! ([`FontProgram::Capped`](crate::FontProgram::Capped)), what that reading keeps
//! charged to its memory; and what lexing its CMaps
//! and CharProcs spends as content's lexing does (pdf-content-streams'). A stream
//! is asked for within the budget's stream limit
//! ([`Budget::stream_limit`]): one past its
//! [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes) is refused alone, as
//! a stream past a cap of what gives it is
//! ([`Why::Limit`]), and one past what's left of its
//! memory is the budget's running out ([`Error::Budget`]).
//! [`shown`](fn@crate::shown) spends a unit of work each form it draws, and the
//! form's content's bytes of memory each time it's drawn.
//!
//! What nests or chains stops at a constant: [`CMAPS`], [`COMPOSITE_GLYPHS`] and
//! [`COMPOSITE_DEPTH`], and a form drawn
//! [`FORM_DEPTH`](pdf_content_streams::FORM_DEPTH) deep, PDFium's; what a
//! glyph's charstring may evaluate, its share of [`FONT_FUEL`] and no less than
//! [`GLYPH_FUEL`], is fixed by its program, so its box is the program's own, the
//! same whichever call draws it first; and what an outline of a CFF glyph keeps,
//! [`OUTLINE_COMMANDS`].

use pdf_objects::limits::{Budget, BudgetExhausted, WORK_BYTES};
use pdf_objects::{ObjectId, Unreadable, Why};

use crate::Error;

/// How long a CMap's chain by `/UseCMap` may be: past it, what's read of it is
/// guessed, and told as [`Fault::TooManyCMaps`](crate::Fault::TooManyCMaps). A
/// number of ours (kind 4, as [`pdf_objects::limits`] has the kinds), which ISO
/// 32000-2 doesn't set and PDFium, which uses none of the chain, has none of.
pub const CMAPS: usize = 512;

/// How much charstring a program's glyphs may evaluate, shared out between them:
/// each glyph its share, but no less than [`GLYPH_FUEL`]. Past its share, a glyph's
/// box is none ([`Font::char_box`](crate::Font::char_box)), and nothing's told. A
/// number of ours (kind 4), fixed so that a glyph's box is its program's, drawn
/// once and kept in the font whoever asks first. A real glyph evaluates a few
/// hundred.
///
/// A CFF glyph's is counted in cff-font's work: a unit a byte of charstring run,
/// each time it's run, one a subroutine call, one the glyph and each component of
/// an accented character, and one a fault. Its fuel is its only bound on what it
/// runs; apart from it, an outline keeps no more than [`OUTLINE_COMMANDS`] path
/// commands.
/// A Type 1 glyph's is counted in bytes of charstring, and read-fonts' evaluator,
/// which runs it, has a bound of its own that no fuel raises: a glyph past a
/// million operations, each number and operator one, is unknown.
pub const FONT_FUEL: usize = 1 << 24;

/// The least charstring a glyph may evaluate, whatever its share of
/// [`FONT_FUEL`], in that fuel's units: a number of ours (kind 4). It doesn't raise
/// read-fonts' million operations, a Type 1 glyph's.
pub const GLYPH_FUEL: usize = 1 << 14;

/// The most path commands an outline of a CFF glyph may keep (its moves, lines,
/// curves and closes, a verb each at the most): past it the outline is past its
/// budget ([`OutlineOutcome::BudgetExceeded`](crate::OutlineOutcome)), whatever its
/// fuel, so what one outline holds is bounded by a number of its own. A number of
/// ours (kind 4): PDFium has none, and a glyph's box, which keeps no verb, isn't
/// held to it.
pub const OUTLINE_COMMANDS: usize = 1 << 20;

/// The most glyphs a TrueType glyph's composites may draw, itself and empty ones
/// counted, past which its box is none, and nothing's told: itself and 2,048
/// components, as skrifa draws no more components than that, empty ones aside, so
/// none is drawn past it (kind 4). A real composite draws a few.
pub const COMPOSITE_GLYPHS: u64 = 2049;

/// How deep a TrueType glyph's composites may nest, past which its box is none, and
/// nothing's told: a number of ours (kind 4). skrifa draws none nested deeper than
/// 64.
pub const COMPOSITE_DEPTH: u8 = 32;

/// The constants a font is read under, as a value of the crate's own: the public
/// paths read under [`Caps::DEFAULT`], and the crate's tests and fuzz body set them
/// small to reach what's past them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caps {
    /// [`CMAPS`].
    pub(crate) cmaps: usize,
    /// [`FONT_FUEL`].
    pub(crate) font_fuel: usize,
    /// [`GLYPH_FUEL`].
    pub(crate) glyph_fuel: usize,
    /// [`COMPOSITE_GLYPHS`].
    pub(crate) composite_glyphs: u64,
    /// [`COMPOSITE_DEPTH`].
    pub(crate) composite_depth: u8,
    /// [`OUTLINE_COMMANDS`].
    pub(crate) outline_commands: usize,
}

impl Caps {
    /// The constants themselves.
    pub(crate) const DEFAULT: Caps = Caps {
        cmaps: CMAPS,
        font_fuel: FONT_FUEL,
        glyph_fuel: GLYPH_FUEL,
        composite_glyphs: COMPOSITE_GLYPHS,
        composite_depth: COMPOSITE_DEPTH,
        outline_commands: OUTLINE_COMMANDS,
    };
}

/// Why stream `id`, asked for within `budget`'s stream limit
/// ([`Budget::stream_limit`]), wasn't given whole: where what's left of the
/// budget's memory was the lesser, or as much, its running out, at least a byte
/// more than that asked for; else the stream past the budget's `stream_bytes`
/// alone, as `unreadable` says, or as a stream past a cap of what gives it is
/// ([`Why::Limit`]) where none's given.
pub(crate) fn past(budget: &Budget, id: ObjectId, unreadable: Option<Unreadable>) -> Error {
    if budget.memory_remaining() <= budget.stream_bytes() {
        return Error::Budget(BudgetExhausted::Memory {
            used: budget.memory_used(),
            requested: budget.memory_remaining().saturating_add(1),
            limit: budget.memory_limit(),
        });
    }
    let past = || {
        let cap = budget.stream_bytes();
        Unreadable::new(id, Why::Limit, format!("{id} R decodes past {cap} bytes"))
    };
    Error::Unreadable(unreadable.unwrap_or_else(past))
}

/// What scanning `spent` bytes, read as tokens or names looked for, costs of a
/// budget's work: a unit each [`WORK_BYTES`], rounded up once.
pub(crate) fn scan_units(spent: usize) -> u64 {
    u64::try_from(spent)
        .unwrap_or(u64::MAX)
        .div_ceil(WORK_BYTES)
}

/// How many bytes scanning may read within what's left of `budget`'s work:
/// [`WORK_BYTES`] a unit.
pub(crate) fn scan_room(budget: &Budget) -> usize {
    let bytes = budget.work_remaining().saturating_mul(WORK_BYTES);
    usize::try_from(bytes).unwrap_or(usize::MAX)
}
