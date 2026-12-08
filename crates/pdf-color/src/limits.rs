//! What a color space is read under: the call's
//! [`Budget`](pdf_objects::limits::Budget), and the constants a reading stops
//! at whatever it's given.
//!
//! A space's reading spends the call's budget: one unit of work for each
//! object looked up and each subfunction written in place that's read, and
//! of memory what it keeps, a lookup table's bytes, a sampled function's
//! values and what each function read keeps of its own. A profile's stream,
//! a sampled function's and a PostScript program's are charged to the memory
//! while they're held, given back once what's kept is made of them, and to
//! the work, a unit each [`WORK_BYTES`](pdf_objects::limits::WORK_BYTES)
//! bytes. One stream may come to the budget's
//! [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes).
//! Past what's left, what's left of the space doesn't load, as what doesn't
//! load in the file wouldn't, and a fault says so ([`Fault::TooManyVisits`],
//! [`Fault::TooManySamples`], [`Fault::TooManyOps`], [`Fault::TooMuchKept`]).
//!
//! [`Fault::TooManyVisits`]: crate::Fault::TooManyVisits
//! [`Fault::TooManySamples`]: crate::Fault::TooManySamples
//! [`Fault::TooManyOps`]: crate::Fault::TooManyOps
//! [`Fault::TooMuchKept`]: crate::Fault::TooMuchKept

/// How deep a space nests: an array of one, a base, an alternate, a tint
/// function or a stitching function's subfunction, each a level below what
/// holds it, and in a typed [`Space`](crate::Space) a profile's `/Alternate`,
/// a process dictionary's `/ColorSpace` and an entry of `/Colorants` too, each
/// reference on the way down taking a level of its own; and how deep a
/// PostScript function's procedures nest. A number of ours, to keep the stack
/// small, and not PDFium's (kind 4, as [`pdf_objects::limits`] has the kinds).
/// PDFium has only its stack by reference, so past this they part. What's
/// written in place PDFium's parser stops reading at 64 levels from the
/// object's root, its page and dictionaries among them, a stitching function
/// costing two, and this counts levels of a space from the value, so short of
/// this they can part too (`tests/pdfium/differ.tsv`).
pub const SPACE_DEPTH: usize = 64;

/// How many tokens a PostScript calculator function (7.10.5) may hold, and so
/// how many operations one evaluation of it may run, as a Type 4 program has
/// no loops: a number of ours (kind 4). Past it, the function doesn't load
/// ([`Fault::TooManyOps`](crate::Fault::TooManyOps)). It's checked as the
/// function is read, so [`Function::eval`](crate::Function::eval) is bounded
/// with no budget of its own.
pub const POSTSCRIPT_OPS: usize = 4096;

/// How many operands a PostScript calculator function's stack holds, as
/// PostScript's and PDFium's operand stack does (kind 3): past it, an
/// evaluation fails.
pub const POSTSCRIPT_STACK: usize = 100;

/// How many entries of a document's `/OutputIntents` are looked at for a
/// profile to draw device colors through: a number of ours (kind 4).
pub const OUTPUT_INTENTS: usize = 16;

/// The constants a reading stops at, as a value of the crate's own: the public
/// paths read under [`Caps::DEFAULT`], and the crate's tests and fuzz body set
/// them small to reach what's past them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caps {
    /// [`SPACE_DEPTH`].
    pub(crate) space_depth: usize,
    /// [`POSTSCRIPT_OPS`].
    pub(crate) postscript_ops: usize,
    /// [`POSTSCRIPT_STACK`].
    pub(crate) postscript_stack: usize,
}

impl Caps {
    /// The constants themselves.
    pub(crate) const DEFAULT: Caps = Caps {
        space_depth: SPACE_DEPTH,
        postscript_ops: POSTSCRIPT_OPS,
        postscript_stack: POSTSCRIPT_STACK,
    };
}

/// `work` units as a count of visits, all of them where a `usize` can't hold
/// them.
pub(crate) fn as_visits(work: u64) -> usize {
    usize::try_from(work).unwrap_or(usize::MAX)
}
