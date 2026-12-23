//! What a call may spend, [`Limits`] through a [`Budget`], and the numbers
//! reading stops at whatever it's given, the Technical Notes' own.
//!
//! The crate's docs say the four kinds of limit the crate keeps, in its
//! "Bounds" section: this module is private, so rustdoc shows its docs nowhere.
//! The first kind is the caller's, here. The third kind's constants are here
//! too, each with what its reader does past it, and the crate-private `Caps`
//! seam that the tests and the fuzz bodies set small; and the fourth kind's,
//! [`DECIMAL_DIGITS`]. The second comes with its reader.

/// What one call may spend: the caller's bounds on what hostile input may cost.
///
/// Made from [`Limits::DEFAULT`] and the `with_*` builders, and spent through a
/// [`Budget`] ([`Budget::new`]).
///
/// ```
/// use cff_font::Limits;
///
/// let limits = Limits::DEFAULT.with_work(1 << 20).with_working(16 << 20);
/// assert_eq!(limits.work, 1 << 20);
/// assert_eq!(limits.output, Limits::DEFAULT.output);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Limits {
    /// The most bytes one output the crate writes may come to, a subset
    /// ([`Font::subset`](crate::Font::subset)): a cap on each output alone,
    /// not a charge on the budget. The output's size is known before a byte
    /// of it is written, and one past the cap is refused
    /// ([`Exhausted::Output`]), so no more than it is ever allocated.
    pub output: usize,
    /// The most bytes of working memory a call may hold at once: the tables,
    /// maps and sets a reader builds beside the data, charged as they're made
    /// ([`Budget::charge_working`]) and given back as they're let go
    /// ([`Budget::release_working`]). The data itself, which the caller holds,
    /// isn't charged.
    pub working: usize,
    /// The most units of work a call may do in all ([`Budget::charge_work`]): a
    /// bound on its time, which a font's loops and subroutine calls could
    /// otherwise make as long as they liked. A unit's time varies with what's
    /// run: an analysis whose subroutines each do next to nothing, so that
    /// its work is mostly calls made and summarised, takes some eight times
    /// as long a unit as a drawing or a subset. Set it by the slowest.
    pub work: u64,
}

impl Limits {
    /// The default limits: 64 MiB an output, 128 MiB of working memory, and
    /// 2^26 units of work. An output has room for a large CJK font's CFF data,
    /// 24.5 MB for one of 65,535 glyphs, twice over and more; reading such a
    /// font takes some 1.3 million units of work, a fiftieth of the default,
    /// and 630 KB of working memory; and the closure of all its glyphs
    /// ([`Font::closure`](crate::Font::closure)) some 27 million more and
    /// 9 MB, its sets and its summaries: the two under half the default
    /// work. A subset of all its glyphs
    /// ([`Font::subset`](crate::Font::subset)) takes some 34 million and
    /// 24 MB, the closure's among them: with the read, just over half.
    pub const DEFAULT: Limits = Limits {
        output: 64 << 20,
        working: 128 << 20,
        work: 1 << 26,
    };

    /// Sets [`Limits::output`] to `bytes`.
    #[must_use]
    pub const fn with_output(mut self, bytes: usize) -> Limits {
        self.output = bytes;
        self
    }

    /// Sets [`Limits::working`] to `bytes`.
    #[must_use]
    pub const fn with_working(mut self, bytes: usize) -> Limits {
        self.working = bytes;
        self
    }

    /// Sets [`Limits::work`] to `units`.
    #[must_use]
    pub const fn with_work(mut self, units: u64) -> Limits {
        self.work = units;
        self
    }
}

impl Default for Limits {
    fn default() -> Limits {
        Limits::DEFAULT
    }
}

/// What one call has spent of its [`Limits`]: the working memory it holds now,
/// and the units of work it has done.
///
/// One is made a call and handed down as `&mut Budget` through its parts, so
/// that what they spend together stays under one ceiling; a caller that wants
/// one ceiling across calls passes the same one to each. It's `Clone` and not
/// `Copy`, so that a budget is never charged as a copy by mistake, the
/// caller's left unspent.
///
/// ```
/// use cff_font::{Budget, Exhausted, Limits};
///
/// let mut budget = Budget::new(Limits::DEFAULT.with_working(1024));
/// budget.charge_working(1000).unwrap();
/// assert_eq!(
///     budget.charge_working(25),
///     Err(Exhausted::Working { used: 1000, requested: 25, limit: 1024 }),
/// );
/// budget.release_working(1000);
/// assert_eq!(budget.working_remaining(), 1024);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Budget {
    limits: Limits,
    working: usize,
    work: u64,
    /// The most working memory held at once, for the tests and the fuzz
    /// bodies, which hold a call to it and to a byte less.
    #[cfg(any(test, cff_font_fuzzing))]
    peak: usize,
    /// The working memory charged in all, each charge granted counted once
    /// however long it's held, for the tests that pin a call's charges.
    #[cfg(test)]
    charged: usize,
}

impl Budget {
    /// A budget with nothing spent of `limits`.
    #[must_use]
    pub const fn new(limits: Limits) -> Budget {
        Budget {
            limits,
            working: 0,
            work: 0,
            #[cfg(any(test, cff_font_fuzzing))]
            peak: 0,
            #[cfg(test)]
            charged: 0,
        }
    }

    /// The limits it's spent against.
    #[must_use]
    pub const fn limits(&self) -> Limits {
        self.limits
    }

    /// Charges `units` of work.
    ///
    /// # Errors
    ///
    /// [`Exhausted::Work`] where the work used and `units` would pass
    /// [`Limits::work`], or overflow a `u64`; what's used is left as it was.
    #[inline]
    pub fn charge_work(&mut self, units: u64) -> Result<(), Exhausted> {
        match self.work.checked_add(units) {
            Some(next) if next <= self.limits.work => {
                self.work = next;
                Ok(())
            }
            _ => Err(Exhausted::Work {
                used: self.work,
                requested: units,
                limit: self.limits.work,
            }),
        }
    }

    /// Charges `units` of work that the caller found left
    /// ([`Budget::work_remaining`]): [`Budget::charge_work`]'s charge, with
    /// no refusal to give, for a reader that asks once for a run of tokens
    /// and charges what it read of it.
    #[inline]
    pub(crate) fn charge_work_left(&mut self, units: u64) {
        debug_assert!(units <= self.work_remaining(), "{units} units aren't left");
        self.work = self.work.saturating_add(units);
    }

    /// Charges `bytes` of working memory, held until they're released
    /// ([`Budget::release_working`]).
    ///
    /// # Errors
    ///
    /// [`Exhausted::Working`] where the bytes held and `bytes` would pass
    /// [`Limits::working`], or overflow a `usize`; what's held is left as it
    /// was.
    pub fn charge_working(&mut self, bytes: usize) -> Result<(), Exhausted> {
        match self.working.checked_add(bytes) {
            Some(next) if next <= self.limits.working => {
                self.working = next;
                #[cfg(any(test, cff_font_fuzzing))]
                {
                    self.peak = self.peak.max(next);
                }
                #[cfg(test)]
                {
                    self.charged = self.charged.saturating_add(bytes);
                }
                Ok(())
            }
            _ => Err(Exhausted::Working {
                used: self.working,
                requested: bytes,
                limit: self.limits.working,
            }),
        }
    }

    /// Gives back `bytes` of working memory charged for something let go, down
    /// to none held at the least: a release of more than is held gives back
    /// what is.
    pub fn release_working(&mut self, bytes: usize) {
        self.working = self.working.saturating_sub(bytes);
    }

    /// The most working memory held at once so far, for the tests and the
    /// fuzz bodies.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn working_peak(&self) -> usize {
        self.peak
    }

    /// The working memory charged so far in all, every charge granted
    /// counted once, released or not, for the tests.
    #[cfg(test)]
    pub(crate) const fn working_charged(&self) -> usize {
        self.charged
    }

    /// The units of work charged so far.
    #[must_use]
    pub const fn work_used(&self) -> u64 {
        self.work
    }

    /// The units of work left before [`Budget::charge_work`] refuses.
    #[must_use]
    pub const fn work_remaining(&self) -> u64 {
        self.limits.work.saturating_sub(self.work)
    }

    /// The bytes of working memory held now.
    #[must_use]
    pub const fn working_used(&self) -> usize {
        self.working
    }

    /// The bytes of working memory left before [`Budget::charge_working`]
    /// refuses.
    #[must_use]
    pub const fn working_remaining(&self) -> usize {
        self.limits.working.saturating_sub(self.working)
    }
}

impl Default for Budget {
    fn default() -> Budget {
        Budget::new(Limits::DEFAULT)
    }
}

/// A charge a [`Budget`] refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Exhausted {
    /// The call's work ran out ([`Budget::charge_work`]).
    #[error("work budget exceeded ({used} + {requested} > {limit} units)")]
    Work {
        /// The units already charged.
        used: u64,
        /// The units asked for.
        requested: u64,
        /// The call's work ([`Limits::work`]).
        limit: u64,
    },
    /// The call's working memory ran out ([`Budget::charge_working`]).
    #[error("working memory budget exceeded ({used} + {requested} > {limit} bytes)")]
    Working {
        /// The bytes already held.
        used: usize,
        /// The bytes asked for.
        requested: usize,
        /// The call's working memory ([`Limits::working`]).
        limit: usize,
    },
    /// The output would pass its cap ([`Limits::output`]): found from its
    /// size before a byte of it is written, so nothing was.
    #[error("output budget exceeded ({bytes} > {limit} bytes)")]
    Output {
        /// The output's size.
        bytes: usize,
        /// The cap ([`Limits::output`]).
        limit: usize,
    },
}

/// The most operands a DICT operator may take (Technical Note #5176, §4: "An
/// operator may be preceded by up to a maximum of 48 operands"), a limit of
/// the third kind, where the note stops.
///
/// An entry of more is set aside whole, with
/// [`Fault::TooManyOperands`](crate::Fault::TooManyOperands): its operator
/// takes its default, if it has one, as if the DICT lacked it. No operator
/// takes more than six numbers but an array or a delta, whose length is its
/// operands' count (§4).
pub const DICT_OPERANDS: usize = 48;

/// The most significant digits of a real a DICT writes (§4, Table 5) that the
/// reader keeps, 19, a limit of the fourth kind, what the code can't do: the
/// digits a `u64` always holds, as a [`Decimal`](crate::dict::Decimal)'s
/// significand is one.
///
/// A real of more keeps its first 19 and drops the rest, toward zero, with
/// [`Fault::DecimalDigits`](crate::Fault::DecimalDigits) where a digit it
/// drops isn't 0; zeros past them only move the decimal point.
pub const DECIMAL_DIGITS: usize = 19;

/// The most Font DICTs a CIDFont's glyphs can take (Technical Note #5176,
/// §19), 256, a limit of the third kind, where the note stops: FDSelect
/// gives a glyph its Font DICT by an index of one byte, a Card8 (Tables 27
/// and 29), so a Font DICT past the 256th is one no glyph can take.
///
/// A CIDFont whose Font DICT INDEX holds more has its first 256 read and the
/// rest left, with [`Fault::FontDicts`](crate::Fault::FontDicts).
pub const FONT_DICTS: usize = 256;

/// The most arguments a Type 2 charstring's argument stack holds (Technical
/// Note #5177, §3 and Appendix B), 48, a limit of the third kind, where the
/// note stops.
///
/// A number pushed onto a full stack, or a result an operator pushes there,
/// is refused: [`Error::Charstring`](crate::Error::Charstring) with
/// [`Refusal::StackOverflow`](crate::Refusal::StackOverflow).
pub const ARGUMENT_STACK: usize = 48;

/// The most stem hints a Type 2 charstring declares, horizontal and vertical
/// together (Technical Note #5177, Appendix B), 96, a limit of the third
/// kind: a mask is a bit a stem, so 12 bytes at the most.
///
/// A hint operator, or a mask's implicit `vstem`s, that brings the count past
/// it is refused: [`Error::Charstring`](crate::Error::Charstring) with
/// [`Refusal::TooManyStems`](crate::Refusal::TooManyStems).
pub const STEM_HINTS: usize = 96;

/// How deep a Type 2 charstring's subroutine calls nest (Technical Note
/// #5177, §4.7 and Appendix B), 10, a limit of the third kind: ten calls
/// nested are read, the glyph's own program at depth 0 and the tenth call's
/// subroutine at 10.
///
/// A call that would nest an eleventh is refused:
/// [`Error::Charstring`](crate::Error::Charstring) with
/// [`Refusal::TooDeep`](crate::Refusal::TooDeep).
pub const SUBR_DEPTH: usize = 10;

/// The most bytes a Type 2 charstring is (Technical Note #5177, Appendix B),
/// 65,535, a limit of the third kind, a glyph's program's and a
/// subroutine's.
///
/// A font's read reads a CharStrings or Subr INDEX of objects of any length;
/// the analyzer refuses a program longer when it's first read:
/// [`Error::Charstring`](crate::Error::Charstring) with
/// [`Refusal::TooLong`](crate::Refusal::TooLong).
pub const CHARSTRING_BYTES: usize = 65_535;

/// The elements of a Type 2 charstring's transient array (Technical Note
/// #5177, §4.5 and Appendix B), 32, a limit of the third kind.
///
/// A `put` or a `get` of an element outside 0 to 31 is refused:
/// [`Error::Charstring`](crate::Error::Charstring) with
/// [`Refusal::TransientIndex`](crate::Refusal::TransientIndex).
pub const TRANSIENT_ARRAY: usize = 32;

/// How deep PDFium, as of chromium/8152, nests a Type 2 charstring's
/// subroutine calls, 16, a limit of the third kind, where PDFium stops:
/// measured, sixteen calls nested are drawn and a seventeenth draws nothing
/// of the glyph, local calls and global ones alike. A drawing of a font
/// read as PDFium reads one nests its calls so deep, past [`SUBR_DEPTH`]
/// with a fault a call
/// ([`Fault::ReadPast`](crate::Fault::ReadPast)), and refuses a
/// seventeenth: [`Refusal::TooDeep`](crate::Refusal::TooDeep).
pub(crate) const PDFIUM_SUBR_DEPTH: usize = 16;

/// The numbers and operators at which PDFium, as of chromium/8152, stops
/// running a glyph, 20,000,000, a limit of the third kind, where PDFium
/// stops: measured, a glyph of 19,999,999 is drawn and one of 20,000,000
/// isn't, each number one and each operator one, through every call. A
/// drawing of a font read as PDFium reads one refuses a glyph, or a
/// `seac`'s component, at its 20,000,000th:
/// [`Refusal::TooManyOperations`](crate::Refusal::TooManyOperations). The
/// call's work bounds a run whatever this is.
pub(crate) const PDFIUM_OPERATIONS: u64 = 20_000_000;

/// The most bytes a subset the crate writes may be
/// ([`Font::subset`](crate::Font::subset)), 2^31 − 1, a limit of the third
/// kind, where Technical Note #5176 stops: a DICT gives a structure's offset
/// as an integer, and its largest is Table 3's five-byte form's, 2^31 − 1, so
/// a structure can begin no further on.
///
/// A subset of more is refused, whatever [`Limits::output`] allows:
/// [`Error::TooLarge`](crate::Error::TooLarge).
pub const OUTPUT_BYTES: usize = i32::MAX as usize;

/// The Technical Notes' limits as a value of the crate's own: the public paths
/// read under [`Caps::DEFAULT`], and the tests and fuzz bodies set them small
/// to reach what's past them. A font set keeps the caps it was read with, for
/// its fonts, and a font for its charstrings' analysis. Each is the lesser of
/// its constant and what's set, as a reader's fixed arrays are the
/// constant's size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Caps {
    /// [`DICT_OPERANDS`], at most: a DICT's reader takes the lesser of the
    /// two.
    pub(crate) dict_operands: usize,
    /// [`ARGUMENT_STACK`], at most.
    pub(crate) argument_stack: usize,
    /// [`STEM_HINTS`], at most.
    pub(crate) stem_hints: usize,
    /// [`SUBR_DEPTH`], at most.
    pub(crate) subr_depth: usize,
    /// [`CHARSTRING_BYTES`], at most.
    pub(crate) charstring_bytes: usize,
    /// [`TRANSIENT_ARRAY`], at most.
    pub(crate) transient_array: usize,
    /// [`OUTPUT_BYTES`], at most.
    pub(crate) output_bytes: usize,
    /// [`PDFIUM_SUBR_DEPTH`], at most: a drawing's as PDFium draws, in
    /// place of `subr_depth`.
    pub(crate) pdfium_subr_depth: usize,
    /// [`PDFIUM_OPERATIONS`], at most: a drawing's as PDFium draws.
    pub(crate) pdfium_operations: u64,
    /// Whether a charstring's tokens are each read alone, never a run of
    /// them at once: the reading the tests and the fuzz bodies hold a
    /// run's to, which gives the same of every glyph.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) token_by_token: bool,
}

impl Caps {
    /// The constants themselves.
    pub(crate) const DEFAULT: Caps = Caps {
        dict_operands: DICT_OPERANDS,
        argument_stack: ARGUMENT_STACK,
        stem_hints: STEM_HINTS,
        subr_depth: SUBR_DEPTH,
        charstring_bytes: CHARSTRING_BYTES,
        transient_array: TRANSIENT_ARRAY,
        output_bytes: OUTPUT_BYTES,
        pdfium_subr_depth: PDFIUM_SUBR_DEPTH,
        pdfium_operations: PDFIUM_OPERATIONS,
        #[cfg(any(test, cff_font_fuzzing))]
        token_by_token: false,
    };

    /// The caps with `dict_operands` set to `operands`.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn with_dict_operands(mut self, operands: usize) -> Caps {
        self.dict_operands = operands;
        self
    }

    /// The caps with `argument_stack` set to `arguments`.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn with_argument_stack(mut self, arguments: usize) -> Caps {
        self.argument_stack = arguments;
        self
    }

    /// The caps with `stem_hints` set to `stems`.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn with_stem_hints(mut self, stems: usize) -> Caps {
        self.stem_hints = stems;
        self
    }

    /// The caps with `subr_depth` set to `depth`.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn with_subr_depth(mut self, depth: usize) -> Caps {
        self.subr_depth = depth;
        self
    }

    /// The caps with `charstring_bytes` set to `bytes`.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn with_charstring_bytes(mut self, bytes: usize) -> Caps {
        self.charstring_bytes = bytes;
        self
    }

    /// The caps with `transient_array` set to `elements`.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn with_transient_array(mut self, elements: usize) -> Caps {
        self.transient_array = elements;
        self
    }

    /// The caps with `output_bytes` set to `bytes`.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn with_output_bytes(mut self, bytes: usize) -> Caps {
        self.output_bytes = bytes;
        self
    }

    /// The caps with a charstring's tokens each read alone.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn with_token_by_token(mut self) -> Caps {
        self.token_by_token = true;
        self
    }

    /// The caps with `pdfium_subr_depth` set to `depth`.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn with_pdfium_subr_depth(mut self, depth: usize) -> Caps {
        self.pdfium_subr_depth = depth;
        self
    }

    /// The caps with `pdfium_operations` set to `operations`.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn with_pdfium_operations(mut self, operations: u64) -> Caps {
        self.pdfium_operations = operations;
        self
    }
}

#[cfg(test)]
mod tests {
    use std::string::ToString;

    use super::*;

    #[test]
    fn work_is_charged_to_its_limit_and_refused_past_it() {
        let mut budget = Budget::new(Limits::DEFAULT.with_work(10));
        budget.charge_work(4).unwrap();
        budget.charge_work(6).unwrap();
        assert_eq!(budget.work_used(), 10);
        assert_eq!(budget.work_remaining(), 0);
        let before = budget.clone();
        assert_eq!(
            budget.charge_work(1),
            Err(Exhausted::Work {
                used: 10,
                requested: 1,
                limit: 10
            })
        );
        assert_eq!(budget, before, "a refused charge changes nothing");
        budget.charge_work(0).unwrap();
        assert_eq!(budget, before, "a charge of nothing is taken at the limit");
    }

    #[test]
    fn work_found_left_is_charged_as_any_work_is() {
        let (mut left, mut asked) = (Budget::default(), Budget::default());
        for units in [0, 1, 242, 1 << 20] {
            assert!(units <= left.work_remaining());
            left.charge_work_left(units);
            asked.charge_work(units).unwrap();
            assert_eq!(left, asked, "{units} units");
        }
        let mut whole = Budget::new(Limits::DEFAULT.with_work(7));
        whole.charge_work_left(7);
        assert_eq!((whole.work_used(), whole.work_remaining()), (7, 0));
    }

    #[test]
    fn working_memory_is_charged_to_its_limit_and_refused_past_it() {
        let mut budget = Budget::new(Limits::DEFAULT.with_working(100));
        budget.charge_working(100).unwrap();
        assert_eq!(budget.working_used(), 100);
        assert_eq!(budget.working_remaining(), 0);
        let before = budget.clone();
        assert_eq!(
            budget.charge_working(1),
            Err(Exhausted::Working {
                used: 100,
                requested: 1,
                limit: 100
            })
        );
        assert_eq!(budget, before, "a refused charge changes nothing");

        // One past the limit from nothing held is refused too.
        let mut fresh = Budget::new(Limits::DEFAULT.with_working(100));
        assert!(fresh.charge_working(101).is_err());
        assert_eq!(fresh.working_used(), 0);
    }

    /// The peak is the most held at once: a release lowers what's held and
    /// not the peak, and a refused charge moves neither. What's charged in
    /// all counts each charge granted, released or not, and no refused one.
    #[test]
    fn the_peak_is_the_most_working_memory_held_at_once() {
        let mut budget = Budget::new(Limits::DEFAULT.with_working(100));
        budget.charge_working(60).unwrap();
        budget.release_working(50);
        budget.charge_working(30).unwrap();
        assert_eq!((budget.working_used(), budget.working_peak()), (40, 60));
        assert!(budget.charge_working(61).is_err());
        assert_eq!((budget.working_used(), budget.working_peak()), (40, 60));
        assert_eq!(budget.working_charged(), 90);
        budget.charge_working(60).unwrap();
        assert_eq!(budget.working_peak(), 100);
        assert_eq!(budget.working_charged(), 150);
    }

    #[test]
    fn the_largest_charges_are_refused_without_overflow() {
        // Past the limit with nothing used.
        let mut budget = Budget::default();
        let before = budget.clone();
        assert_eq!(
            budget.charge_work(u64::MAX),
            Err(Exhausted::Work {
                used: 0,
                requested: u64::MAX,
                limit: Limits::DEFAULT.work
            })
        );
        assert_eq!(
            budget.charge_working(usize::MAX),
            Err(Exhausted::Working {
                used: 0,
                requested: usize::MAX,
                limit: Limits::DEFAULT.working
            })
        );
        assert_eq!(budget, before);

        // Where the limits are the largest, a sum that overflows is refused.
        let mut open = Budget::new(Limits::DEFAULT.with_work(u64::MAX).with_working(usize::MAX));
        open.charge_work(1).unwrap();
        open.charge_working(1).unwrap();
        let before = open.clone();
        assert_eq!(
            open.charge_work(u64::MAX),
            Err(Exhausted::Work {
                used: 1,
                requested: u64::MAX,
                limit: u64::MAX
            })
        );
        assert_eq!(
            open.charge_working(usize::MAX),
            Err(Exhausted::Working {
                used: 1,
                requested: usize::MAX,
                limit: usize::MAX
            })
        );
        assert_eq!(open, before);
        open.charge_work(u64::MAX - 1).unwrap();
        open.charge_working(usize::MAX - 1).unwrap();
        assert_eq!(open.work_remaining(), 0);
        assert_eq!(open.working_remaining(), 0);
    }

    #[test]
    fn a_release_past_what_is_held_leaves_none_held() {
        let mut budget = Budget::new(Limits::DEFAULT.with_working(64));
        budget.charge_working(40).unwrap();
        budget.release_working(15);
        assert_eq!(budget.working_used(), 25);
        assert_eq!(budget.working_remaining(), 39);
        budget.release_working(usize::MAX);
        assert_eq!(budget.working_used(), 0);
        assert_eq!(budget.working_remaining(), 64);
        budget.release_working(1);
        assert_eq!(budget.working_used(), 0);
        // What's given back may be charged again.
        budget.charge_working(64).unwrap();
        assert_eq!(budget.working_remaining(), 0);
    }

    #[test]
    fn the_defaults_are_the_constants() {
        assert_eq!(Limits::default(), Limits::DEFAULT);
        assert_eq!(Limits::DEFAULT.output, 64 << 20);
        assert_eq!(Limits::DEFAULT.working, 128 << 20);
        assert_eq!(Limits::DEFAULT.work, 1 << 26);
        assert_eq!(Budget::default(), Budget::new(Limits::DEFAULT));
        let budget = Budget::default();
        assert_eq!(budget.limits(), Limits::DEFAULT);
        assert_eq!(budget.work_used(), 0);
        assert_eq!(budget.working_used(), 0);
        assert_eq!(budget.work_remaining(), Limits::DEFAULT.work);
        assert_eq!(budget.working_remaining(), Limits::DEFAULT.working);
    }

    #[test]
    fn each_builder_sets_its_own_field_alone() {
        let d = Limits::DEFAULT;
        let output = d.with_output(7);
        assert_eq!(
            (output.output, output.working, output.work),
            (7, d.working, d.work)
        );
        let working = d.with_working(8);
        assert_eq!(
            (working.output, working.working, working.work),
            (d.output, 8, d.work)
        );
        let work = d.with_work(9);
        assert_eq!(
            (work.output, work.working, work.work),
            (d.output, d.working, 9)
        );
        let all = d.with_output(1).with_working(2).with_work(3);
        assert_eq!((all.output, all.working, all.work), (1, 2, 3));
        assert_eq!(Budget::new(all).limits(), all);
    }

    #[test]
    fn the_caps_are_the_technical_notes_numbers() {
        assert_eq!(DICT_OPERANDS, 48);
        assert_eq!(DECIMAL_DIGITS, 19);
        assert_eq!(FONT_DICTS, 256);
        assert_eq!(FONT_DICTS, usize::from(u8::MAX) + 1, "a Card8's values");
        assert_eq!(ARGUMENT_STACK, 48);
        assert_eq!(STEM_HINTS, 96);
        assert_eq!(SUBR_DEPTH, 10);
        assert_eq!(CHARSTRING_BYTES, 65_535);
        assert_eq!(TRANSIENT_ARRAY, 32);
        assert_eq!(OUTPUT_BYTES, (1 << 31) - 1, "Table 3's largest integer");
        let caps = Caps::DEFAULT;
        assert_eq!(caps.dict_operands, 48);
        assert_eq!(caps.argument_stack, 48);
        assert_eq!(caps.stem_hints, 96);
        assert_eq!(caps.subr_depth, 10);
        assert_eq!(caps.charstring_bytes, 65_535);
        assert_eq!(caps.transient_array, 32);
        assert_eq!(caps.output_bytes, OUTPUT_BYTES);
        // PDFium's two, measured.
        assert_eq!(PDFIUM_SUBR_DEPTH, 16);
        assert_eq!(PDFIUM_OPERATIONS, 20_000_000);
        assert_eq!(caps.pdfium_subr_depth, 16);
        assert_eq!(caps.pdfium_operations, 20_000_000);
    }

    #[test]
    fn a_refusal_says_its_numbers() {
        let work = Exhausted::Work {
            used: 3,
            requested: 5,
            limit: 7,
        };
        assert_eq!(work.to_string(), "work budget exceeded (3 + 5 > 7 units)");
        let working = Exhausted::Working {
            used: 11,
            requested: 13,
            limit: 17,
        };
        assert_eq!(
            working.to_string(),
            "working memory budget exceeded (11 + 13 > 17 bytes)"
        );
        let output = Exhausted::Output {
            bytes: 19,
            limit: 18,
        };
        assert_eq!(output.to_string(), "output budget exceeded (19 > 18 bytes)");
    }
}
