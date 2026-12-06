//! The decoder, of Group 4 and both Group 3 codings: [`decode`],
//! [`decode_into`] and [`scan`] a block at once, [`Decoder`] a row at a
//! time; the caps on a decode, [`Limits`] in [`Options`], and whose
//! reading it takes, [`Reading`]; what it refuses, [`Refused`]; what can
//! be wrong with coded data, [`FaultKind`] and [`Fault`], and the [`Sink`]
//! a decoder gives each fault to; how a decode ended, [`End`] and
//! [`Decoded`]. Under them, for the strict reading, the framing a PDF's
//! filter allows around the rows (ISO 32000-2, 7.4.6), Group 4's here and
//! Group 3's in `group3`, and the row decoders, which read a row's codes
//! into its changes, one coded against the row above in `row` and one
//! coded alone in `runs`; and for PDFium's, its framing and its two row
//! decoders, apart from those, in `pdfium`.

use alloc::vec::Vec;
use core::fmt;

use crate::bits::Reader;
use crate::line::{self, Line};
use crate::params::{Align, Coding, Params, Polarity};
use crate::scratch::Scratch;

mod group3;
mod pdfium;
mod row;
mod runs;

use row::Stop;

/// The zeros an end-of-line code has before its one (T.4, 4.1.2): so many
/// or more at a row's start, then a one, are one, fill before it among them
/// (4.1.3).
const END_OF_LINE_ZEROS: u32 = 11;

/// The caps on a decode, each the caller's, with defaults
/// ([`Limits::DEFAULT`]). A decode that would pass one ends before the row
/// that would, and says so ([`End::Cap`]): a cap is never guessed past, and
/// is no fault, as nothing is wrong with the data.
///
/// `#[non_exhaustive]`, so that a cap it gains breaks no caller: outside the
/// crate, one is made from [`Limits::DEFAULT`] or [`Limits::for_params`] by
/// the `with_` methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Limits {
    /// The most bytes of rows a decode gives, each row counted as its
    /// [`Params::stride`] whether it's painted or not, so that [`scan`] ends
    /// where [`decode_into`] would. A white row codes in one bit in Group
    /// 4, and in two in Group 3's mixed coding, so it's this, not the
    /// data's length, that bounds what comes out: 4 KiB of one bits are
    /// 32,768 Group 4 rows. [`decode_into`] gives the caller's buffer
    /// room for no more than this; for the moment the buffer grows, an
    /// allocator that can't grow a block where it is holds its old room
    /// beside the new, each within this, as for any `Vec` that grows.
    pub output: u64,
    /// The most room the decoder's own rows are given, in bytes: 8 for each
    /// change in the two rows it keeps, a change being 4 bytes. A row with
    /// more changes than that allows ends the decode ([`Cap::Working`]).
    /// Nothing is reserved from the width: the rows' room starts at no more
    /// than 4,092 changes each and grows, by doubling, only for a row with
    /// more. For the moment a row's room grows, an allocator that can't
    /// grow a block where it is holds the old room beside the new: so the
    /// decoder can hold up to half as much again as this, and the 32 bytes
    /// of the two rows' ends. Where damaged rows are tolerated
    /// ([`Options::damaged_rows`]) it can keep a third row, of no more
    /// changes than the other two, from the first time it reads rows
    /// ahead: half as much again as this then, and the same more for the
    /// moment a row's room grows.
    pub working: usize,
}

impl Limits {
    /// 256 MiB of rows, and 16 MiB of working memory, which no row of up to
    /// 2,097,152 columns can pass.
    pub const DEFAULT: Limits = Limits {
        output: 256 << 20,
        working: 16 << 20,
    };

    /// [`Limits::DEFAULT`], with the output cap fitted to [`Params::rows`]
    /// where a row count is stated (`Limits::DEFAULT.with_rows(params, rows)`),
    /// and [`Limits::DEFAULT`] where none is.
    #[must_use]
    pub const fn for_params(params: &Params) -> Limits {
        match params.rows {
            Some(rows) => Limits::DEFAULT.with_rows(params, rows),
            None => Limits::DEFAULT,
        }
    }

    /// These, with no more than `bytes` of rows given.
    #[must_use]
    pub const fn with_output(mut self, bytes: u64) -> Limits {
        self.output = bytes;
        self
    }

    /// These, with the output cap fitted to `rows` of `params`
    /// (`rows as u64 * params.stride() as u64`).
    ///
    /// Because `rows` and [`Params::columns`] are `u32`, the product is below
    /// `2^61` on every target, including 32-bit platforms.
    #[must_use]
    pub const fn with_rows(mut self, params: &Params, rows: u32) -> Limits {
        self.output = rows as u64 * params.stride() as u64;
        self
    }

    /// These, with no more than `bytes` of working memory.
    #[must_use]
    pub const fn with_working(mut self, bytes: usize) -> Limits {
        self.working = bytes;
        self
    }
}

impl Default for Limits {
    /// [`Limits::DEFAULT`].
    fn default() -> Limits {
        Limits::DEFAULT
    }
}

/// Whose reading of coded data a decoder takes ([`Options::reading`]).
///
/// All three read sound data alike: every block the encoder writes, its rows
/// stated and no wider nor taller than [`PDFIUM_MAX_DIMENSION`], is read
/// as its pixels under any of them, with no fault. They part on what isn't
/// sound, and on the framing around the rows.
///
/// `#[non_exhaustive]`, so that a reading it gains breaks no caller.
///
/// [`PDFIUM_MAX_DIMENSION`]: crate::pdf::PDFIUM_MAX_DIMENSION
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Reading {
    /// The strict reading, the default: ITU-T T.4 and T.6 (and ISO 32000-2's
    /// `/CCITTFaxDecode` filter, 7.4.6, Table 11), which corrects nothing. A
    /// row that can't be read ends the decode, the rows before it standing
    /// (but where damaged rows are tolerated, [`Options::damaged_rows`]); the
    /// end-of-block pattern ends the data; and each departure from the
    /// standards is said ([`FaultKind`]).
    #[default]
    Strict,
    /// TIFF 6.0's reading (sections 10 and 11, and RFC 2306 Class F), paired
    /// with [`crate::tiff::TiffParams`].
    ///
    /// Matches [`Reading::Strict`] for Group 3 with end-of-line codes
    /// (Compression 3) and Group 4 (Compression 4), including damaged-row
    /// recovery under [`Options::damaged_rows`] and
    /// [`Options::damaged_row_policy`]. For TIFF Compression 2 (Modified
    /// Huffman: [`Coding::Group3`], `end_of_line: false`,
    /// [`Align::RowStart`]), enforces TIFF 6.0 section 10's strict framing:
    ///
    /// - No end-of-line codes or return-to-control patterns are recognized or
    ///   consumed at row boundaries (eleven zeros and a one at a row's start
    ///   fail as [`FaultKind::ShortRow`] rather than being skipped as an EOL
    ///   or ending cleanly as an RTC).
    /// - Unused bits padding a row to the next byte boundary are ignored
    ///   ("don't care") and do not report [`FaultKind::Fill`].
    Tiff,
    /// PDFium's reading, as of chromium/8152: the rows its fax decoder
    /// gives of any data, and where it stops, so that a caller draws what a
    /// viewer built on PDFium draws, and finds where PDFium ends an inline
    /// image. A row count is required ([`Params::rows`]), as PDFium's
    /// decoder is always asked for one, and no more than 65,535 columns
    /// ([`Refused::Pdfium`]);
    /// [`DecodeParms::pdfium_params`](crate::pdf::DecodeParms::pdfium_params)
    /// makes the parameters PDFium draws an image under from its
    /// `/DecodeParms`, the image's height of rows stated, and
    /// [`DecodeParms::pdfium_inline_params`](crate::pdf::DecodeParms::pdfium_inline_params)
    /// those it finds the end of an inline image's data with.
    ///
    /// A row is read as far as its codes go and given as painted so far,
    /// whatever ends it: bits that are no code, a run or a vertical code
    /// past the width or left of the one before, a pass with nothing to
    /// pass, the data's end. No fault ends a decode, and nothing is
    /// corrected: what follows a damaged row is read as the next, from
    /// where the row ended. Before each row eleven zeros or more and the one
    /// after them are taken, wherever they are, and nothing where a one
    /// comes sooner; after it, the same where end-of-line codes are promised
    /// ([`Params::end_of_line`]), and where rows start on a byte
    /// ([`Align::RowStart`]) the bits to it, where they're zeros, and where
    /// they aren't, no row is put on a byte again. In the mixed coding a tag
    /// bit opens every row. No end-of-block pattern is ever read, promised
    /// or not, so its codes are read as rows, or what comes of them; and
    /// `/DamagedRowsBeforeError` applies to nothing. It stops after the last
    /// row stated, at the data's end, or at a cap.
    ///
    /// Faults are noted by the strict reading's names for the same bits,
    /// where a row ends early, where bits are taken that are no code, where
    /// rows stop being put on a byte, and where the data runs out
    /// ([`FaultKind`]); nothing it doesn't look at is.
    Pdfium,
}

/// What pixels stand in for a damaged Group 3 row when damaged rows are
/// tolerated ([`Options::damaged_rows`]).
///
/// `#[non_exhaustive]`, so that a strategy it gains breaks no caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Replacement {
    /// The row before it where that row decoded sound, or a white row where
    /// that row was itself a replacement or there is none: ISO 32000-2
    /// Table 11's rule. The default.
    #[default]
    PreviousIfSoundElseWhite,
    /// The last row that decoded sound, repeated across consecutive damaged
    /// rows, or a white row where no row has decoded sound yet.
    RepeatPrevious,
    /// Always a white row.
    White,
    /// The runs decoded before the fault, with the remainder of the row white
    /// (matching `libtiff`'s partial-row behavior on damaged Group 3 lines).
    KeepPartial,
}

/// How [`Options::damaged_rows`] bounds damaged rows in Group 3.
///
/// `#[non_exhaustive]`, so that a scope it gains breaks no caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DamagedRowScope {
    /// Total damaged rows across the whole decode (ISO 32000-2
    /// `/DamagedRowsBeforeError`). The default.
    #[default]
    Total,
    /// Consecutive damaged rows in a run (TIFF Class F
    /// `ConsecutiveBadFaxLines`): every sound row resets the consecutive count
    /// to 0.
    Consecutive,
}

/// How the decoder recovers from damaged Group 3 rows when
/// [`Options::damaged_rows`] is above 0: what pixels stand in for a damaged
/// row ([`Replacement`]) and whether [`Options::damaged_rows`] bounds total or
/// consecutive damaged rows ([`DamagedRowScope`]).
///
/// `#[non_exhaustive]`, so that a field it gains breaks no caller: outside the
/// crate, one is made from [`DamagedRowPolicy::DEFAULT`] or
/// [`DamagedRowPolicy::new`] and adjusted with its `with_` methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DamagedRowPolicy {
    /// What pixels stand in for a replaced row.
    pub replacement: Replacement,
    /// Whether [`Options::damaged_rows`] bounds total or consecutive damaged
    /// rows.
    pub scope: DamagedRowScope,
}

impl DamagedRowPolicy {
    /// ISO 32000-2 Table 11's policy: [`Replacement::PreviousIfSoundElseWhite`]
    /// bounded by [`DamagedRowScope::Total`].
    pub const DEFAULT: DamagedRowPolicy = DamagedRowPolicy::new(
        Replacement::PreviousIfSoundElseWhite,
        DamagedRowScope::Total,
    );

    /// A policy with `replacement` pixels and `scope` counting.
    #[must_use]
    pub const fn new(replacement: Replacement, scope: DamagedRowScope) -> DamagedRowPolicy {
        DamagedRowPolicy { replacement, scope }
    }

    /// This policy, replacing damaged rows with `replacement`.
    #[must_use]
    pub const fn with_replacement(mut self, replacement: Replacement) -> DamagedRowPolicy {
        self.replacement = replacement;
        self
    }

    /// This policy, bounding [`Options::damaged_rows`] by `scope`.
    #[must_use]
    pub const fn with_scope(mut self, scope: DamagedRowScope) -> DamagedRowPolicy {
        self.scope = scope;
        self
    }
}

impl Default for DamagedRowPolicy {
    /// [`DamagedRowPolicy::DEFAULT`].
    fn default() -> DamagedRowPolicy {
        DamagedRowPolicy::DEFAULT
    }
}

/// What a decoder is given beside the data and its parameters: its caps,
/// how many damaged rows it tolerates, and whose reading it takes.
///
/// `#[non_exhaustive]`, so that an option it gains breaks no caller:
/// outside the crate, one is made by [`Options::new`] or
/// [`Options::for_params`], or is [`Options::DEFAULT`], and changed by its
/// `with_` methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Options {
    /// The caps on a decode.
    pub limits: Limits,
    /// How many damaged rows [`Reading::Strict`] and [`Reading::Tiff`] tolerate
    /// before a damaged row ends a decode, a PDF's `/DamagedRowsBeforeError`
    /// ([`DecodeParms::damaged_rows`](crate::pdf::DecodeParms::damaged_rows)).
    /// 0, the default, tolerates none: a damaged row ends the decode, the
    /// rows before it standing. Under [`Reading::Pdfium`] it applies to
    /// nothing, as PDFium never reads the key and no fault ends a decode
    /// there.
    ///
    /// Above 0 it applies only where ISO 32000-2's Table 11 has it apply
    /// (7.4.6): in Group 3, either coding, with end-of-line codes promised
    /// ([`Params::end_of_line`]). There a damaged row, one whose decode
    /// meets a fault a row can't be read past ([`FaultKind`]), is said, its
    /// end is looked for at the first end-of-line code from the row's first
    /// bit, and [`Options::damaged_row_policy`] ([`DamagedRowPolicy`]) chooses
    /// both how the row is replaced ([`Replacement`]) and how this budget is
    /// counted ([`DamagedRowScope`]). By default ([`DamagedRowPolicy::DEFAULT`]),
    /// matching ISO 32000-2 Table 11, the row is given as the row before it
    /// where that row was decoded sound else white, and the budget counts
    /// replacements over the whole decode. Each replacement is said
    /// ([`FaultKind::Replaced`]), marked ([`Row::is_replacement`]), and
    /// counted ([`Decoded::replaced`], [`Decoded::max_consecutive_replaced`]),
    /// so a caller can put something else there. Reading goes on at that code.
    /// The row's fault is named by its own bits, to that code's end, and not
    /// by the bits after it ([`FaultKind::Extension`] has the one case that
    /// changes). Once the budget is exhausted (total or consecutive per
    /// [`DamagedRowPolicy::scope`]), the next damaged row ends the decode at
    /// its fault; so does a damaged row with no end-of-line code after it.
    ///
    /// Under it a row is a line, what lies between two end-of-line codes,
    /// where the data has lines: a code with a row before it and row data
    /// after it shows that it has. There a row whose codes come to the
    /// width and are followed by more before the next code is damaged too,
    /// [`FaultKind::Overrun`] after its last code, and replaced with what
    /// follows it, where with no tolerance it stands and what follows is
    /// read as the next row. So a code missing between two sound rows
    /// makes one replacement of both, and every row after them a row up on
    /// where it is with no tolerance; and where no code follows such a row
    /// before the data's end, it stands, and no code is looked for again:
    /// a damaged row then ends the decode at its fault.
    ///
    /// Data flagged as having codes that has none between its rows has no
    /// lines, whatever codes end it, the end-of-block pattern among them:
    /// its rows stand one after another, each after the first said to have
    /// no code before it ([`FaultKind::NoEndOfLine`]), as with no
    /// tolerance. So until a code between rows is met, what follows a row
    /// with no code after it is read ahead as rows, as far as a code, the
    /// rows stated or a cap: where those are whole and the code after them
    /// ends the data, or the rows stated or a cap end them, they stand;
    /// where row data follows that code, it's a line's end, and the row
    /// and what follows it to that code are one line, damaged; and a row
    /// followed at once by what is no row is damaged with it either way.
    /// The last row stated is never looked past. A line with no data, two
    /// codes one after another, is no row, as with no tolerance
    /// ([`FaultKind::RepeatedEndOfLine`]), so the rows after it are a row
    /// up on where a row for each line would have them; but in the mixed
    /// coding after a code tagged 0, where it's an empty row coded against
    /// the row above, damaged and replaced.
    ///
    /// The look for a damaged row's end, or for a code after a row whole at
    /// the width, reads on to the next end-of-line code, and where none
    /// comes, to the data's end: once in a decode at the most, and only
    /// under this rule, which so costs what follows the rows where no code
    /// does. The rows read ahead are read once more as they're given, and
    /// are held in a third row's changes ([`Limits::working`]). `u32::MAX`
    /// tolerates every damaged row; each replacement is a row like any
    /// other under the output cap.
    ///
    /// **Bytes after the block.** The look doesn't know where a block ends.
    /// Where a row's end is looked for, a damaged row's or, in data that
    /// has lines, a row's with no code after it, and the block's own bytes
    /// hold no end-of-line code after it, a code in the bytes that follow
    /// is taken for it: the row is replaced, where the block alone ends at
    /// its fault or lets it stand, and the decode goes on into those
    /// bytes, its rows, its faults, [`Decoded::replaced`] and
    /// [`Decoded::read`] then not the block's alone. (In data that has
    /// shown no line, with the rows stated, rows whole as far as the last
    /// of them stand whatever follows.) So a caller that tolerates damaged
    /// rows gives the decoder the block's own bytes, and one that looks
    /// for where a block ends in data that runs on looks with none
    /// tolerated.
    ///
    /// ```
    /// use ccitt::{Coding, End, FaultKind, Options, Params, Polarity, decode_into_with};
    ///
    /// // Three rows of 8 pixels coded alone, an end-of-line code before each:
    /// // white 2, black 4, white 2 (0111 011 0111); then ten zeros and a one,
    /// // which are no code; then white 8 (10011); then the last row's own code.
    /// let coded = [0x00, 0x17, 0x6e, 0x00, 0x20, 0x04, 0x00, 0x66, 0x00, 0x20];
    /// let params = Params::new(Coding::Group3, 8, Polarity::BlackIs1)
    ///     .with_rows(3)
    ///     .with_end_of_line(true)
    ///     .with_end_of_block(false);
    ///
    /// // With none tolerated, the second row ends the decode.
    /// let mut pixels = Vec::new();
    /// let mut faults = Vec::new();
    /// let decoded =
    ///     decode_into_with(&coded, &params, &Options::DEFAULT, &mut pixels, &mut faults).unwrap();
    /// assert_eq!((decoded.rows, pixels.as_slice()), (1, &[0b0011_1100][..]));
    /// assert!(matches!(decoded.end, End::Fault(_)));
    ///
    /// // With one, it's given as the row before it, and the third row is read.
    /// let options = Options::DEFAULT.with_damaged_rows(1);
    /// let (mut pixels, mut faults) = (Vec::new(), Vec::new());
    /// let decoded = decode_into_with(&coded, &params, &options, &mut pixels, &mut faults).unwrap();
    /// assert_eq!(pixels, [0b0011_1100, 0b0011_1100, 0b0000_0000]);
    /// assert_eq!((decoded.rows, decoded.replaced, decoded.end), (3, 1, End::Rows));
    /// let kinds: Vec<FaultKind> = faults.iter().map(|fault| fault.kind).collect();
    /// assert_eq!(kinds, [FaultKind::Code, FaultKind::Replaced]);
    /// ```
    pub damaged_rows: u32,
    /// How damaged Group 3 rows are replaced and counted when
    /// [`damaged_rows`](Options::damaged_rows) is above 0. Defaults to
    /// [`DamagedRowPolicy::DEFAULT`] (ISO 32000-2 Table 11: previous row if
    /// sound else white, total count). Ignored when `damaged_rows == 0` or
    /// under [`Reading::Pdfium`].
    pub damaged_row_policy: DamagedRowPolicy,
    /// Whose reading of the data the decode takes: the strict reading,
    /// [`Reading::Strict`], by default; TIFF 6.0's, [`Reading::Tiff`]; or
    /// PDFium's, [`Reading::Pdfium`].
    pub reading: Reading,
}

impl Options {
    /// The default caps, [`Limits::DEFAULT`], no damaged row tolerated,
    /// [`DamagedRowPolicy::DEFAULT`], and the strict reading.
    pub const DEFAULT: Options = Options::new(Limits::DEFAULT);

    /// A decode under `limits`, tolerating no damaged row, with
    /// [`DamagedRowPolicy::DEFAULT`], read strictly.
    #[must_use]
    pub const fn new(limits: Limits) -> Options {
        Options {
            limits,
            damaged_rows: 0,
            damaged_row_policy: DamagedRowPolicy::DEFAULT,
            reading: Reading::Strict,
        }
    }

    /// A decode under [`Limits::for_params`], tolerating no damaged row, read
    /// strictly: its output cap fits [`Params::rows`] where a row count is
    /// stated, and stays [`Limits::DEFAULT`] where none is.
    #[must_use]
    pub const fn for_params(params: &Params) -> Options {
        Options::new(Limits::for_params(params))
    }

    /// These, tolerating `rows` damaged rows
    /// ([`damaged_rows`](Options::damaged_rows)).
    #[must_use]
    pub const fn with_damaged_rows(mut self, rows: u32) -> Options {
        self.damaged_rows = rows;
        self
    }

    /// These, applying `policy` when damaged rows are tolerated
    /// ([`damaged_row_policy`](Options::damaged_row_policy)).
    #[must_use]
    pub const fn with_damaged_row_policy(mut self, policy: DamagedRowPolicy) -> Options {
        self.damaged_row_policy = policy;
        self
    }

    /// These, under `reading` ([`reading`](Options::reading)).
    #[must_use]
    pub const fn with_reading(mut self, reading: Reading) -> Options {
        self.reading = reading;
        self
    }
}

impl Default for Options {
    /// [`Options::DEFAULT`].
    fn default() -> Options {
        Options::DEFAULT
    }
}

/// Why nothing was decoded: the parameters, or the data's length, never
/// what the data holds, which is no error ([`End`], [`Fault`]). Each is
/// found before a bit is read or a byte allocated.
///
/// `#[non_exhaustive]`, so that a refusal it gains breaks no caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Refused {
    /// A row of no pixels: [`Params::columns`] is 0.
    #[error("a row has no pixels")]
    Columns,
    /// Parameters this crate doesn't read or convert. [`Decoder::new`] reads
    /// every [`Coding`], [`Align`], and [`BitOrder`](crate::BitOrder), so it
    /// doesn't return this variant today; [`TiffParams`](crate::tiff::TiffParams)
    /// returns it for unsupported TIFF uncompressed mode (bit 1 of `T4Options` /
    /// `T6Options`) or non-canonical TIFF strip layouts.
    #[error("parameters the decoder doesn't read")]
    Format,
    /// Data of more than 2⁶¹ − 17 bytes (`u64::MAX / 8 - 16`), whose bits and
    /// lookahead a `u64` can't count.
    #[error("more data than its bits can be counted")]
    Input,
    /// What PDFium makes no fax decoder of: from
    /// [`DecodeParms::pdfium_params`](crate::pdf::DecodeParms::pdfium_params)
    /// and
    /// [`DecodeParms::pdfium_inline_params`](crate::pdf::DecodeParms::pdfium_inline_params),
    /// columns, or the rows PDFium's decoder is made with, below 1 or past
    /// [`PDFIUM_MAX_DIMENSION`](crate::pdf::PDFIUM_MAX_DIMENSION); and under
    /// [`Reading::Pdfium`], no row count stated ([`Params::rows`]) or
    /// columns past that. [`Columns`](Refused::Columns) and
    /// [`Input`](Refused::Input) are said first, under any reading.
    #[error("parameters PDFium makes no decoder of")]
    Pdfium,
}

/// Which cap ended a decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Cap {
    /// [`Limits::output`]: the next row's bytes would pass it. No code of
    /// that row was read.
    Output,
    /// [`Limits::working`]: a row has more changes than it allows. The row
    /// isn't given.
    Working,
    /// The most rows a `u32` counts, 4,294,967,295, were given where no
    /// count is stated, and the data goes on.
    Rows,
}

impl fmt::Display for Cap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Cap::Output => "the output cap was reached",
            Cap::Working => "the working cap was reached",
            Cap::Rows => "4,294,967,295 rows were given, the most a u32 counts",
        })
    }
}

/// Why decoding ended where it did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum End {
    /// At the end-of-block pattern, which was read: in Group 4 T.6's
    /// end-of-facsimile block, two end-of-line codes one after the other
    /// (2.4.1.1); in Group 3 T.4's return to control, six (4.1.4), each
    /// followed in the mixed coding by a tag bit of 1 (4.2.4). Never under
    /// [`Reading::Pdfium`], which reads no pattern.
    EndOfBlock,
    /// At the rows stated ([`Params::rows`]). After the last row nothing
    /// was read but the codes that are the block's own, where they were
    /// next: in Group 3 the last row's own end-of-line code, or, where the
    /// pattern is promised, codes short of it. The pattern itself, where
    /// it's promised and next, is [`End::EndOfBlock`]. Under
    /// [`Reading::Pdfium`], what was read after the last row is what's read
    /// after any: a code where codes are promised, and the bits to a byte
    /// where rows are still put on one.
    Rows,
    /// At the data's end, between rows: fewer than 8 bits were left, all of
    /// them zeros, the pad to its last byte's end (ISO 32000-2, 7.4.6).
    /// Under [`Reading::Pdfium`], before a row, whatever was left: zeros,
    /// which the look for a code took, or nothing.
    Data,
    /// At a cap of the caller's. Rows may follow; nothing is wrong with the
    /// data.
    Cap(Cap),
    /// At a fault a row can't be read past ([`FaultKind`]): the last a sink
    /// is given. The rows before it stand; its own row isn't given. Where
    /// damaged rows are tolerated ([`Options::damaged_rows`]), a damaged row
    /// ends the decode only once the count is used up, or where no
    /// end-of-line code follows it. Never under [`Reading::Pdfium`], where
    /// no fault ends a decode.
    Fault(Fault),
    /// Nowhere yet: a [`Decoder`] finished before the call that gives no
    /// row; under [`Reading::Pdfium`], before the last row stated, which
    /// ends the decode as it's given ([`End::Rows`]), as stating no rows
    /// ends it as it's made.
    Unfinished,
}

impl fmt::Display for End {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            End::EndOfBlock => f.write_str("ended at the end-of-block pattern"),
            End::Rows => f.write_str("ended at the rows stated"),
            End::Data => f.write_str("ended at the data's end"),
            End::Cap(cap) => cap.fmt(f),
            End::Fault(fault) => fault.fmt(f),
            End::Unfinished => f.write_str("not yet finished"),
        }
    }
}

/// What a decode came to: how many rows, how far it read, and why it ended.
/// The faults went to the sink, so whether it was also clean is the sink's
/// to know: no fault came.
///
/// `Debug` prints counts and places, never a byte of the data or a pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[must_use]
pub struct Decoded {
    /// The rows given: whole rows only, but under [`Reading::Pdfium`], which
    /// gives a row as far as its codes went.
    pub rows: u32,
    /// The bytes of the data read: to the last bit of the last code taken,
    /// rounded up to a byte, as a filter at the end of its data skips to the
    /// next byte boundary (ISO 32000-2, 7.4.6); never the bytes looked at
    /// ahead, nor past the data's end. After [`End::Fault`], to the bit the
    /// fault names.
    ///
    /// Under [`Reading::Pdfium`], where PDFium's fax decoder stops: after
    /// the last row given, what's read after any row (a code where codes
    /// are promised, the bits to a byte where rows are still put on one);
    /// at the data's end where it ran out first. Data that runs on into
    /// bytes that aren't its own is read into for as many rows as are
    /// stated, as PDFium reads an inline image short of its rows into the
    /// content after it.
    pub read: usize,
    /// Why it ended.
    pub end: End,
    /// How many of the rows given are replacements for damaged rows, where
    /// damaged rows are tolerated ([`Options::damaged_rows`]; TIFF tag 326,
    /// `BadFaxLines`); 0 where none is, and under [`Reading::Pdfium`]. Each
    /// was said ([`FaultKind::Replaced`]), so a decode with any isn't clean.
    pub replaced: u32,
    /// The longest run of consecutive rows that were replacements for damaged
    /// rows (TIFF tag 328, `ConsecutiveBadFaxLines`); 0 where none was
    /// replaced, and under [`Reading::Pdfium`]. Always at most
    /// [`replaced`](Decoded::replaced).
    pub max_consecutive_replaced: u32,
    /// [`Decoded::is_complete`].
    complete: bool,
}

impl Decoded {
    /// Whether the block marked its own end before the data ran out: at its
    /// end-of-block pattern or at the rows stated ([`End::EndOfBlock`],
    /// [`End::Rows`]). The bytes after [`read`](Decoded::read) then aren't
    /// its own, so data that runs on into other bytes, an inline image's,
    /// ends there; but where damaged rows are tolerated, under which a
    /// row's end can be found in bytes after the block
    /// ([`Options::damaged_rows`]). Under [`Reading::Pdfium`] it's the rows
    /// stated alone, after which nothing more is read than after any row.
    ///
    /// It isn't whether the decode finished: at the data's end
    /// ([`End::Data`]) it's false, though every row may have come
    /// ([`Decoded::is_complete`]).
    #[must_use]
    pub const fn ended(&self) -> bool {
        matches!(self.end, End::EndOfBlock | End::Rows)
    }

    /// Whether every row stated was given or, where no count is stated, the
    /// data ended of itself, at its end-of-block pattern or its end
    /// ([`End::EndOfBlock`], [`End::Data`]): faults or not.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.complete
    }
}

/// Why [`decode`] didn't give clean rows.
///
/// `#[non_exhaustive]`, and [`Error::Unclean`] too, so that a reason or a
/// field it gains breaks no caller: only [`decode`] makes one.
///
/// `Debug` gives the pixels by their length, never their bytes.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The parameters were refused: nothing was read.
    #[error("{0}")]
    Refused(Refused),
    /// The data didn't decode cleanly: not every row came, or a fault was
    /// met. The message says the first fault met and, where another ended
    /// decoding or a cap did, that after it. Under [`Reading::Pdfium`] no
    /// fault ends a decode, so the rows are every row the reading gave.
    #[error("the data didn't decode cleanly, {given} given: {why}", given = Given(decoded.rows), why = Why(decoded, fault))]
    #[non_exhaustive]
    Unclean {
        /// The rows that decoded, as [`decode`] gives them: whole rows only,
        /// but under [`Reading::Pdfium`], every row it gave, as painted.
        pixels: Vec<u8>,
        /// How far it went and why it ended.
        decoded: Decoded,
        /// The first fault met, where one was.
        fault: Option<Fault>,
    },
}

impl fmt::Debug for Error {
    /// The pixels by their length.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Refused(refused) => f.debug_tuple("Refused").field(refused).finish(),
            Error::Unclean {
                pixels,
                decoded,
                fault,
            } => f
                .debug_struct("Unclean")
                .field("pixels", &format_args!("{} bytes", pixels.len()))
                .field("decoded", decoded)
                .field("fault", fault)
                .finish(),
        }
    }
}

/// The rows given in [`Error::Unclean`]'s message: "1 row", "2 rows".
struct Given(u32);

impl fmt::Display for Given {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            1 => f.write_str("1 row"),
            rows => write!(f, "{rows} rows"),
        }
    }
}

/// The reason in [`Error::Unclean`]'s message: the first fault, then what
/// ended the decode where that's another fault or a cap.
struct Why<'e>(&'e Decoded, &'e Option<Fault>);

impl fmt::Display for Why<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let first = *self.1;
        let then = if first.is_some() { "; then " } else { "" };
        if let Some(fault) = first {
            write!(f, "{fault}")?;
        }
        match self.0.end {
            End::Fault(last) if first != Some(last) => write!(f, "{then}{last}"),
            End::Cap(cap) => write!(f, "{then}{cap}"),
            _ if first.is_none() => f.write_str("its rows aren't all there"),
            _ => Ok(()),
        }
    }
}

/// `data` decoded at once as `params` say, under `options`' caps: whole
/// rows of [`Params::stride`] bytes, one bit a pixel, the leftmost in the
/// high bit of a row's first byte, black the bit value [`Params::polarity`]
/// says, and the bits past `columns` in a row's last byte 0.
///
/// The rows are those [`decode_into`] gives; it's that, asked whether every
/// row came and no fault was met.
///
/// # Errors
///
/// [`Error::Refused`] where the parameters are refused, before anything is
/// read. Else [`Error::Unclean`] unless the decode is complete
/// ([`Decoded::is_complete`]) with no fault: the rows that did decode, the
/// [`Decoded`], and the first fault met; so a decode with rows replaced
/// ([`Options::damaged_rows`]) is unclean, its rows as replaced. A caller
/// who'd take data with a fault that loses nothing, a missing end-of-block
/// pattern say, calls [`decode_into_with`] and looks. Under
/// [`Reading::Pdfium`], where no fault ends a decode, the rows it holds are
/// every row the reading gave, a damaged one as PDFium paints it; and clean
/// is as that reading looks, which looks at less than the strict one (no
/// pattern, no code promised and missing, no tag), so data it calls clean
/// may not be clean strictly.
pub fn decode(data: &[u8], params: &Params, options: &Options) -> Result<Vec<u8>, Error> {
    // The first fault alone: once it has one, the work for the rest is
    // skipped.
    let mut first: Option<Fault> = None;
    let mut pixels = Vec::new();
    let decoded =
        decode_into_with(data, params, options, &mut pixels, &mut first).map_err(Error::Refused)?;
    match first {
        None if decoded.is_complete() => Ok(pixels),
        fault => Err(Error::Unclean {
            pixels,
            decoded,
            fault,
        }),
    }
}

pub(crate) fn decode_in_scratch(
    data: &[u8],
    params: &Params,
    options: &Options,
    scratch: &mut Scratch,
) -> Result<Vec<u8>, Error> {
    let mut first: Option<Fault> = None;
    let mut pixels = Vec::new();
    let decoded = decode_into_in_scratch(data, params, options, &mut pixels, &mut first, scratch)
        .map_err(Error::Refused)?;
    match first {
        None if decoded.is_complete() => Ok(pixels),
        fault => Err(Error::Unclean {
            pixels,
            decoded,
            fault,
        }),
    }
}

/// `data` decoded as `params` say, under `options`' caps, its rows appended
/// to `out` as [`decode`] gives them: [`decode_into_with`] with no sink, so
/// that no work is done for faults.
///
/// # Errors
///
/// [`Refused`], as [`decode_into_with`].
pub fn decode_into(
    data: &[u8],
    params: &Params,
    options: &Options,
    out: &mut Vec<u8>,
) -> Result<Decoded, Refused> {
    decode_into_with(data, params, options, out, &mut ())
}

/// `data` decoded as `params` say, under `options`' caps and in the reading
/// they say ([`Options::reading`]), its rows appended to `out` as [`decode`]
/// gives them, each fault given to `sink` as it's met.
///
/// Rows that didn't decode aren't made up: `out` grows by the rows given and
/// no more. Where it lacks room for the next row, it's grown to twice what
/// this call has appended, or by a row where that's more, and to no more
/// than the output cap leaves nor than the rows still stated need: so
/// nothing is reserved past the cap, nor for rows not yet decoded (what's
/// held for the moment `out` grows is [`Limits::output`]'s to say). A
/// caller who wants a whole image makes its rows of zeros after, from where
/// `out` stood before the call (`out.resize(start + rows * stride, 0)`),
/// and the rows that never came are sample 0, under either polarity.
///
/// `data` may run on into bytes that aren't its own: nothing after the last
/// row stated is read but the codes that are the block's own, where
/// they're next ([`Decoded::read`]): the end-of-block pattern where it's
/// promised, and in Group 3 the last row's own end-of-line code where the
/// data has codes ([`Params::rows`]), each code looked for in 32 bits and
/// no further. So what a call costs follows the bits read and the bytes
/// painted, not the slice's length; but where damaged rows are tolerated,
/// the look for a damaged row's end, which reads on to the next
/// end-of-line code, or to the data's end once at the most, and takes a
/// code in the bytes after a block for a row's end where the block has
/// none ([`Options::damaged_rows`]). Under [`Reading::Pdfium`] nothing
/// after the last row stated is read but what's read after any row, and
/// short of them the decode reads on into whatever follows, as PDFium does:
/// so a caller that draws an image gives its own bytes, and one that looks
/// for where an inline image ends gives everything after `ID`.
///
/// # Errors
///
/// [`Refused`], before a bit is read or a byte allocated. Damage is never
/// an error here: it's in [`Decoded::end`], and each fault goes to the sink.
pub fn decode_into_with<S: Sink + ?Sized>(
    data: &[u8],
    params: &Params,
    options: &Options,
    out: &mut Vec<u8>,
    sink: &mut S,
) -> Result<Decoded, Refused> {
    let decoder = Decoder::with_sink(data, params, options, sink)?;
    Ok(drive_decode_into(decoder, params, options, out))
}

pub(crate) fn decode_into_in_scratch<S: Sink + ?Sized>(
    data: &[u8],
    params: &Params,
    options: &Options,
    out: &mut Vec<u8>,
    sink: &mut S,
    scratch: &mut Scratch,
) -> Result<Decoded, Refused> {
    let decoder = Decoder::with_sink_and_scratch(data, params, options, sink, scratch)?;
    Ok(drive_decode_into(decoder, params, options, out))
}

fn drive_decode_into<S: Sink>(
    mut decoder: Decoder<'_, S>,
    params: &Params,
    options: &Options,
    out: &mut Vec<u8>,
) -> Decoded {
    let stride = params.stride();
    let start = out.len();
    while decoder.advance() {
        if out.capacity() - out.len() < stride {
            let appended = out.len() - start;
            // The decoder counted this row within the cap, so the cap
            // leaves it a row at least.
            let rem =
                usize::try_from(options.limits.output - appended as u64).unwrap_or(usize::MAX);
            let mut more = appended.max(stride).min(rem);
            if let Some(stated) = params.rows {
                // This row and those after it.
                let rows = u64::from(stated - decoder.rows + 1);
                let bytes = rows.saturating_mul(stride as u64);
                more = more.min(usize::try_from(bytes).unwrap_or(usize::MAX));
            }
            let max_grow = (isize::MAX as usize).saturating_sub(out.len());
            if max_grow >= stride {
                more = more.min(max_grow);
            }
            out.reserve_exact(more);
        }
        let at = out.len();
        out.resize(at + stride, 0);
        line::paint(
            &decoder.scratch.get().reference,
            params.columns,
            params.polarity,
            &mut out[at..],
        );
    }
    decoder.finish()
}

/// `data` read as [`decode_into`] reads it, with no pixel made, under any
/// reading ([`Options::reading`]): how many rows, how far it reads and why
/// it ends, the same as [`decode_into`] gives for the same arguments.
/// [`scan_with`] with no sink.
///
/// Under [`Reading::Pdfium`] and the rows PDFium's decoder is made with
/// ([`DecodeParms::pdfium_inline_params`](crate::pdf::DecodeParms::pdfium_inline_params)),
/// it reads what that decoder reads of an
/// inline image's data, everything after `ID`: [`Decoded::read`] is where
/// PDFium's decoder stops, where the decode ends at the rows stated
/// ([`End::Rows`]) or the data's end ([`End::Data`]). A cap ends it sooner
/// ([`End::Cap`]), where PDFium, which has none, reads on:
/// [`Limits::output`] counts each row though none is made, so a caller that
/// looks for PDFium's stop fits the cap to the rows stated
/// ([`Options::for_params`], under 512 MiB at the most), or takes a decode a
/// cap ended as a stop not found.
///
/// # Errors
///
/// [`Refused`], as [`decode_into`].
pub fn scan(data: &[u8], params: &Params, options: &Options) -> Result<Decoded, Refused> {
    scan_with(data, params, options, &mut ())
}

/// `data` read as [`decode_into_with`] reads it, with no pixel made, each
/// fault given to `sink` as it's met: the same faults, and the same
/// [`Decoded`], as [`decode_into_with`] for the same arguments.
///
/// # Errors
///
/// [`Refused`], as [`decode_into`].
pub fn scan_with<S: Sink + ?Sized>(
    data: &[u8],
    params: &Params,
    options: &Options,
    sink: &mut S,
) -> Result<Decoded, Refused> {
    let mut decoder = Decoder::with_sink(data, params, options, sink)?;
    while decoder.advance() {}
    Ok(decoder.finish())
}

pub(crate) fn scan_in_scratch<S: Sink + ?Sized>(
    data: &[u8],
    params: &Params,
    options: &Options,
    sink: &mut S,
    scratch: &mut Scratch,
) -> Result<Decoded, Refused> {
    let mut decoder = Decoder::with_sink_and_scratch(data, params, options, sink, scratch)?;
    while decoder.advance() {}
    Ok(decoder.finish())
}

/// Either owned line buffers (for standalone [`Decoder::new`] /
/// [`Decoder::with_sink`]) or borrowed from a caller-owned [`Scratch`] (for
/// zero-allocation multi-strip / tiled decoding).
enum Buffers<'d> {
    Owned(Scratch),
    Borrowed(&'d mut Scratch),
}

impl Buffers<'_> {
    #[inline]
    pub(crate) fn get(&self) -> &Scratch {
        match self {
            Buffers::Owned(scratch) => scratch,
            Buffers::Borrowed(scratch) => scratch,
        }
    }

    #[inline]
    pub(crate) fn get_mut(&mut self) -> &mut Scratch {
        match self {
            Buffers::Owned(scratch) => scratch,
            Buffers::Borrowed(scratch) => scratch,
        }
    }
}

/// A decoder that gives one row at a time, of any [`Coding`] and under any
/// reading ([`Options::reading`]), for a caller that paints rows into a
/// layout of its own, or stops when it has the rows it wants.
/// [`decode_into`] and [`scan`] are this, driven to the end.
///
/// Each [`next_row`](Decoder::next_row) reads the codes of one row and no
/// more, and gives it, to be painted into a buffer of the caller's
/// ([`Row::paint`]); where damaged rows are tolerated, it may look ahead
/// for the next end-of-line code first, and read ahead the rows before
/// it, and a row it replaces reads to that code
/// ([`Options::damaged_rows`]). Under [`Reading::Pdfium`] it reads with a
/// row what that reading reads after it: a code where codes are promised,
/// and the bits to a byte where rows are still put on one. It holds two
/// rows' changes, the row given and the one being decoded, whatever the
/// image's height, each with room for no more than [`Limits::working`]
/// allows, and allocates nothing once they have room for its densest row;
/// where damaged rows are tolerated, a third row's, made the first time
/// rows are read ahead. Its sink, `S`, is given each fault as it's met:
/// `()`, the default, wants none.
///
/// `Debug` prints its parameters, the data's length, how far it has read
/// and its row count, never a byte of the data or a pixel.
#[must_use = "a decoder reads nothing until its rows are asked for"]
pub struct Decoder<'d, S = ()> {
    reader: Reader<'d>,
    params: Params,
    /// The most changes a line may hold: the working cap's.
    most: usize,
    /// The bytes of rows the output cap leaves.
    left: u64,
    /// The row buffers (`reference`, `coding`, and optional lookahead `spare`),
    /// either owned or borrowed from a [`Scratch`].
    scratch: Buffers<'d>,
    /// The rows given.
    rows: u32,
    /// The bits read: to the end of the last code taken, or to the bit a
    /// fault that ended decoding names.
    read: u64,
    /// Why decoding ended, once it has.
    end: Option<End>,
    /// Whether the data has end-of-line codes: they're promised, or the
    /// data opens with one. Only Group 3's framing reads it.
    has_codes: bool,
    /// How many damaged rows the decode tolerates
    /// ([`Options::damaged_rows`]), or 0 where the rule doesn't apply:
    /// Group 4, or no end-of-line codes promised. Only Group 3's framing
    /// reads it, and what follows.
    damaged_rows: u32,
    /// How damaged Group 3 rows are replaced and counted.
    damaged_row_policy: DamagedRowPolicy,
    /// The rows given that are replacements for damaged rows.
    replaced: u32,
    /// Consecutive replaced rows ending at the last row given.
    consecutive_replaced: u32,
    /// Longest run of consecutive replaced rows given so far.
    max_consecutive_replaced: u32,
    /// Whether the last row given was a replacement.
    replacement: bool,
    /// Whether a look for an end-of-line code ahead has read to the data's
    /// end and found none, so that none is looked for again.
    no_code_ahead: bool,
    /// Whether the data has shown that its rows are lines: a row after
    /// the first began after an end-of-line code, so the row before it
    /// ended at one. Until then what follows a row whole at the width with
    /// no code after it is read ahead, to see whether the row stands.
    lines: bool,
    /// The bit the rows read ahead and found sound run to, before any row
    /// has ended at a code: no code is looked for after a row that ends at
    /// or before it.
    whole_to: u64,
    /// Whose reading it takes ([`Options::reading`]).
    reading: Reading,
    /// Under [`Reading::Pdfium`], whether rows are still put on a byte:
    /// where [`Params::align`] says so, until bits to the byte after a row
    /// aren't zeros. The strict reading doesn't read it.
    aligned: bool,
    /// The furthest bit a look ahead has reached, which its work is held to
    /// beside the bits taken.
    #[cfg(any(test, fuzzing))]
    looked: u64,
    sink: S,
}

impl<'d> Decoder<'d> {
    /// A decoder of `data` as `params` say, under `options`' caps, that
    /// gives no fault to anyone: [`Decoder::with_sink`] given `()`. Nothing
    /// is read yet.
    ///
    /// # Errors
    ///
    /// [`Refused`], as [`Decoder::with_sink`].
    pub fn new(data: &'d [u8], params: &Params, options: &Options) -> Result<Decoder<'d>, Refused> {
        Decoder::with_sink(data, params, options, ())
    }

    /// A decoder of `data` reusing `scratch`'s internal row buffers and giving
    /// no fault to anyone: [`Decoder::with_sink_and_scratch`] given `()`.
    /// Equivalent to [`Scratch::decoder`].
    ///
    /// # Errors
    ///
    /// [`Refused`], as [`Decoder::with_sink`], leaving `scratch` unchanged.
    pub fn with_scratch(
        data: &'d [u8],
        params: &Params,
        options: &Options,
        scratch: &'d mut Scratch,
    ) -> Result<Decoder<'d>, Refused> {
        Decoder::with_sink_and_scratch(data, params, options, (), scratch)
    }
}

/// The most bytes of coded data a decoder takes (`2⁶¹ − 17`): [`Reader::seek`]
/// may seek 64 bits past [`Reader::data_bits`] and refill up to 7 tail bytes,
/// advancing `pos` by up to 15 bytes past `data.len()`, so `pos <= u64::MAX / 8`
/// keeps `pos as u64 * 8` inside a `u64`.
pub(crate) const MAX_INPUT_BYTES: u64 = u64::MAX / 8 - 16;
const _: () = assert!((MAX_INPUT_BYTES + 16).checked_mul(8).is_some());

#[inline]
const fn accepts_input_len(len: u64) -> bool {
    len <= MAX_INPUT_BYTES
}

fn validate_decoder(
    data: &[u8],
    params: &Params,
    options: &Options,
) -> Result<(usize, usize, bool), Refused> {
    if params.columns == 0 {
        return Err(Refused::Columns);
    }
    if !accepts_input_len(data.len() as u64) {
        return Err(Refused::Input);
    }
    let pdfium = matches!(options.reading, Reading::Pdfium);
    if pdfium && (params.rows.is_none() || params.columns > crate::pdf::PDFIUM_MAX_DIMENSION) {
        return Err(Refused::Pdfium);
    }
    let cap = options.limits.working / 8;
    let most = (params.columns as usize).min(cap);
    // Table 11: only where end-of-line codes are promised and `/K` isn't
    // below 0; and never under PDFium's reading.
    let tolerant = params.end_of_line && !matches!(params.coding, Coding::Group4) && !pdfium;
    Ok((most, cap, tolerant))
}

impl<'d, S: Sink> Decoder<'d, S> {
    /// A decoder of `data` as `params` say, under `options`' caps, that
    /// gives each fault to `sink` as it's met. Nothing is read yet. `data`
    /// may run on into bytes that aren't its own; where damaged rows are
    /// tolerated, [`Options::damaged_rows`] says what those can change.
    ///
    /// The sink is the decoder's from here: [`Decoder::sink`] looks at it
    /// between rows and [`Decoder::finish_with_sink`] gives it back, or it's
    /// given as `&mut` of a sink the caller keeps.
    ///
    /// It allocates its two rows' changes here, each with room for 4,092
    /// changes (16 KiB), or for a row's every pixel where that's fewer, or
    /// for what [`Limits::working`] allows where that's fewer again.
    ///
    /// # Errors
    ///
    /// [`Refused::Columns`] for no columns, and [`Refused::Input`] for data
    /// whose bits a `u64` can't count; then, under [`Reading::Pdfium`],
    /// [`Refused::Pdfium`] for no row count stated or more than
    /// [`PDFIUM_MAX_DIMENSION`](crate::pdf::PDFIUM_MAX_DIMENSION) columns: each
    /// before anything is read or allocated. [`Refused::Format`] is for
    /// parameters it doesn't read, and none is refused that way today.
    pub fn with_sink(
        data: &'d [u8],
        params: &Params,
        options: &Options,
        sink: S,
    ) -> Result<Decoder<'d, S>, Refused> {
        let (most, _, tolerant) = validate_decoder(data, params, options)?;
        Ok(Decoder::build(
            data,
            params,
            options,
            most,
            tolerant,
            Buffers::Owned(Scratch::for_decoder(params.columns, most)),
            sink,
        ))
    }

    /// A decoder of `data` with fault `sink`, reusing `scratch`'s internal row
    /// buffers. Equivalent to [`Scratch::decoder_with_sink`].
    ///
    /// When the decoder finishes or is dropped, `scratch` keeps its row
    /// allocations for the next strip or tile. If `scratch`'s buffers exceed
    /// `options.limits.working`, they are resized down so
    /// [`Limits::working`] is strictly enforced.
    ///
    /// # Errors
    ///
    /// [`Refused`], as [`Decoder::with_sink`], leaving `scratch` unchanged.
    pub fn with_sink_and_scratch(
        data: &'d [u8],
        params: &Params,
        options: &Options,
        sink: S,
        scratch: &'d mut Scratch,
    ) -> Result<Decoder<'d, S>, Refused> {
        let (most, cap, tolerant) = validate_decoder(data, params, options)?;
        scratch.prepare_decoder(params.columns, most, cap);
        Ok(Decoder::build(
            data,
            params,
            options,
            most,
            tolerant,
            Buffers::Borrowed(scratch),
            sink,
        ))
    }

    fn build(
        data: &'d [u8],
        params: &Params,
        options: &Options,
        most: usize,
        tolerant: bool,
        scratch: Buffers<'d>,
        sink: S,
    ) -> Decoder<'d, S> {
        Decoder {
            reader: Reader::with_order(data, params.bit_order),
            params: *params,
            most,
            left: options.limits.output,
            scratch,
            rows: 0,
            read: 0,
            end: None,
            has_codes: params.end_of_line,
            damaged_rows: if tolerant { options.damaged_rows } else { 0 },
            damaged_row_policy: options.damaged_row_policy,
            replaced: 0,
            consecutive_replaced: 0,
            max_consecutive_replaced: 0,
            replacement: false,
            no_code_ahead: false,
            lines: false,
            whole_to: 0,
            reading: options.reading,
            aligned: matches!(params.align, Align::RowStart),
            #[cfg(any(test, fuzzing))]
            looked: 0,
            sink,
        }
    }

    /// The next row, or `None` once decoding has ended
    /// ([`Decoder::finish`] says why). The row borrows the decoder until the
    /// next is asked for.
    ///
    /// After the last row stated, the call that gives `None` is the one
    /// that reads what follows it where that's the block's own
    /// ([`Params::rows`]): the end-of-block pattern where it's promised, and
    /// in Group 3 the last row's own end-of-line code. So a decoder finished
    /// before it is [`End::Unfinished`], its bits read to the last row's
    /// last code. Under [`Reading::Pdfium`] nothing is left to read then, as
    /// what follows a row is read with it: the decode has ended once the
    /// last row stated is given ([`End::Rows`]), and a decoder finished
    /// there is finished whole.
    pub fn next_row(&mut self) -> Option<Row<'_>> {
        if !self.advance() {
            return None;
        }
        Some(Row {
            line: &self.scratch.get().reference,
            index: self.rows - 1,
            columns: self.params.columns,
            polarity: self.params.polarity,
            replacement: self.replacement,
        })
    }

    /// The rows given so far.
    #[must_use]
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// The bits of the data read so far, as [`Decoded::read`] counts them,
    /// before it rounds them up to a byte: after a row, to the last bit of
    /// its last code, whatever was looked at ahead; after a replacement for
    /// a damaged row ([`Options::damaged_rows`]), to the last bit of the
    /// end-of-line code that ends it. Under [`Reading::Pdfium`], after a
    /// row, to the last bit read with it, and never past the data's end.
    #[must_use]
    pub fn bits_read(&self) -> u64 {
        self.read
    }

    /// The turns its loops have taken, which the tests and the fuzz bodies
    /// hold to the bits it has taken ([`Decoder::bits_taken`]): each takes a
    /// bit or more, or passes a change of the row above, which a bit of the
    /// row before put there.
    #[cfg(any(test, fuzzing))]
    pub(crate) fn steps(&self) -> u64 {
        self.reader.steps()
    }

    /// The bits its reader has taken, those of a row not given and past the
    /// data's end among them, or the furthest a look for an end-of-line
    /// code ahead has read, where that's further: what its work is held to.
    #[cfg(any(test, fuzzing))]
    pub(crate) fn bits_taken(&self) -> u64 {
        self.reader.bits_read().max(self.looked)
    }

    /// Whether a look for an end-of-line code ahead read to the data's end
    /// and found none, for the fuzz bodies: then what follows the data could
    /// have been read as a code ([`Options::damaged_rows`]).
    #[cfg(any(test, fuzzing))]
    pub(crate) fn found_no_code_ahead(&self) -> bool {
        self.no_code_ahead
    }

    /// The sink it was given, with the faults given to it so far.
    #[must_use]
    pub fn sink(&self) -> &S {
        &self.sink
    }

    /// What the decode came to; [`End::Unfinished`] where it hadn't ended:
    /// under [`Reading::Strict`] and [`Reading::Tiff`] a decode ends at the
    /// call that gives no row ([`Decoder::next_row`]), and under
    /// [`Reading::Pdfium`] at that call or with the last row stated, whichever
    /// is first. The sink goes with the decoder: [`Decoder::finish_with_sink`]
    /// gives it back.
    pub fn finish(self) -> Decoded {
        self.finish_with_sink().0
    }

    /// What the decode came to, as [`Decoder::finish`] gives it, and the
    /// sink it was given, with every fault it took.
    pub fn finish_with_sink(self) -> (Decoded, S) {
        let end = match self.end {
            Some(end) => end,
            // Under PDFium's reading the last row stated ends the decode as
            // it's given, and none stated as the decoder is made: the call
            // that would say so has nothing to read.
            None if matches!(self.reading, Reading::Pdfium)
                && self.params.rows == Some(self.rows) =>
            {
                End::Rows
            }
            None => End::Unfinished,
        };
        let complete = match end {
            End::Rows => true,
            End::EndOfBlock | End::Data => match self.params.rows {
                Some(stated) => self.rows == stated,
                None => true,
            },
            _ => false,
        };
        let decoded = Decoded {
            rows: self.rows,
            // No more than the data's bits, so inside a `usize`.
            read: self.read.div_ceil(8) as usize,
            end,
            replaced: self.replaced,
            max_consecutive_replaced: self.max_consecutive_replaced,
            complete,
        };
        (decoded, self.sink)
    }

    /// Decodes the next row into `reference`, and gives whether there was
    /// one: once there isn't, `end` says why. The reading is chosen here,
    /// once a row: each has its own framing and row decoders.
    fn advance(&mut self) -> bool {
        if self.end.is_some() {
            return false;
        }
        let next = match self.reading {
            Reading::Strict | Reading::Tiff => self.next_or_end(),
            Reading::Pdfium => self.next_or_end_of_pdfium(),
        };
        match next {
            Ok(()) => true,
            Err(end) => {
                self.end = Some(end);
                false
            }
        }
    }

    /// The next row decoded into `reference`, or why there's none: Group 3's
    /// by its own framing
    /// ([`next_or_end_of_group_3`](Decoder::next_or_end_of_group_3)), and
    /// Group 4's here. At a Group 4 row's start, in this order: the pad
    /// skipped where rows start on a byte; the end-of-line codes that are
    /// next read, two of them being the end-of-block pattern; then, where
    /// neither the pattern nor the data's end has been met, the caps
    /// tested; then the row. After the last row stated, none of that:
    /// [`after_rows`](Decoder::after_rows).
    fn next_or_end(&mut self) -> Result<(), End> {
        if !matches!(self.params.coding, Coding::Group4) {
            return self.next_or_end_of_group_3();
        }
        if self.params.rows == Some(self.rows) {
            return Err(self.after_rows());
        }
        let eols = self.start_of_row()?;
        let stride = self.params.stride() as u64;
        if self.left < stride {
            return Err(End::Cap(Cap::Output));
        }
        if self.rows == u32::MAX {
            return Err(End::Cap(Cap::Rows));
        }
        if self.params.end_of_line && eols == 0 && self.rows > 0 && self.sink.wants() {
            let bit = self.reader.bits_read();
            self.give(FaultKind::NoEndOfLine, bit);
        }
        let buf = self.scratch.get_mut();
        let got = row::two_dimensional(
            &mut self.reader,
            &buf.reference,
            &mut buf.coding,
            self.params.columns,
            self.most,
            self.rows,
            &mut self.sink,
        );
        match got {
            Ok(()) => {
                core::mem::swap(&mut buf.reference, &mut buf.coding);
                self.rows += 1;
                self.left -= stride;
                self.read = self.reader.bits_read();
                Ok(())
            }
            Err(Stop::Fault(fault)) => {
                if self.sink.wants() {
                    self.sink.fault(fault);
                }
                self.read = fault.bit;
                Err(End::Fault(fault))
            }
            Err(Stop::Working) => Err(End::Cap(Cap::Working)),
        }
    }

    /// A Group 4 row's start: where rows start on a byte, the bits to it
    /// skipped, whatever they are (ISO 32000-2, 7.4.6, Table 11), and
    /// [`FaultKind::Fill`] where they aren't zeros; then the end-of-line
    /// codes that are next, which Table 11 has a reader always take,
    /// whatever [`Params::end_of_line`] says. Gives how many were read
    /// where a row is next, or the end: at two, the end-of-block pattern; or
    /// the data's end, or zeros that run to it.
    ///
    /// The pad is skipped before the look for a code: up to 7 pad bits, and
    /// up to 5 leading zeros of the mode code after them, can be eleven
    /// zeros or more then a one, and are no end-of-line code. There's no
    /// second skip after a code: a code read is what begins on the byte, and
    /// the row follows it.
    fn start_of_row(&mut self) -> Result<u32, End> {
        if matches!(self.params.align, Align::RowStart) {
            let at = self.reader.bits_read();
            if !self.reader.skip_to_byte() && self.sink.wants() {
                self.give(FaultKind::Fill, at);
            }
        }
        let start = self.reader.bits_read();
        let mut eols = 0;
        while self.reader.peek(END_OF_LINE_ZEROS) == 0 {
            self.reader.step();
            match zeros(&mut self.reader) {
                Zeros::EndOfLine => {
                    eols += 1;
                    self.read = self.reader.bits_read();
                    if eols == 2 {
                        return Err(self.at_pattern(start));
                    }
                }
                Zeros::End => return Err(self.at_data_end()),
                Zeros::Truncated => {
                    let fault = Fault {
                        kind: FaultKind::Truncated,
                        row: self.rows,
                        bit: self.reader.data_bits(),
                    };
                    if self.sink.wants() {
                        self.sink.fault(fault);
                    }
                    self.read = fault.bit;
                    return Err(End::Fault(fault));
                }
            }
        }
        Ok(eols)
    }

    /// The end-of-block pattern, read at a row's start from bit `start`:
    /// the data's end all the same where it wasn't promised
    /// ([`FaultKind::StrayEndOfBlock`]), and before the rows stated
    /// ([`FaultKind::MissingRows`]).
    #[cold]
    #[inline(never)]
    fn at_pattern(&mut self, start: u64) -> End {
        if !self.params.end_of_block && self.sink.wants() {
            self.give(FaultKind::StrayEndOfBlock, start);
        }
        if self.params.rows.is_some() && self.sink.wants() {
            // Before the last row stated, as the pattern after it is looked
            // for by `after_rows`.
            self.give(FaultKind::MissingRows, start);
        }
        End::EndOfBlock
    }

    /// The data's end, met at a row's start: before the rows stated
    /// ([`FaultKind::MissingRows`]), or with no count stated where the
    /// end-of-block pattern was promised ([`FaultKind::NoEndOfBlock`]).
    #[cold]
    #[inline(never)]
    fn at_data_end(&mut self) -> End {
        if self.sink.wants() {
            let bit = self.reader.bits_read();
            if self.params.rows.is_some() {
                self.give(FaultKind::MissingRows, bit);
            } else if self.params.end_of_block {
                self.give(FaultKind::NoEndOfBlock, bit);
            }
        }
        End::Data
    }

    /// After the last Group 4 row stated: where the end-of-block pattern is
    /// promised and is next (after the pad, where rows start on a byte),
    /// it's read; else nothing is. Each of the pattern's two codes is
    /// looked for in 32 bits and no further ([`end_of_line_in_32`]), so the
    /// look costs the same whatever follows the rows. A pattern promised
    /// and not next is [`FaultKind::NoEndOfBlock`] where the data ends
    /// there, fewer than 8 bits left and all of them zeros, and
    /// [`FaultKind::DataAfterRows`] where anything else is left; and where
    /// rows start on a byte, a pad after the last row that isn't zeros is
    /// [`FaultKind::Fill`], as before a row, whatever follows it. Finding
    /// those faults reads nothing, and is done only for a sink that wants
    /// them.
    fn after_rows(&mut self) -> End {
        if !self.params.end_of_block {
            return End::Rows;
        }
        let mut look = self.reader.clone();
        let pad = look.bits_read();
        if matches!(self.params.align, Align::RowStart) && !look.skip_to_byte() && self.sink.wants()
        {
            self.give(FaultKind::Fill, pad);
        }
        let mut pattern = look.clone();
        if end_of_line_in_32(&mut pattern) && end_of_line_in_32(&mut pattern) {
            self.reader = pattern;
            self.read = self.reader.bits_read();
            return End::EndOfBlock;
        }
        if self.sink.wants() {
            let left = look.bits_left();
            // Fewer than 8, so a peek's width.
            let kind = if left < 8 && look.peek(left as u32) == 0 {
                FaultKind::NoEndOfBlock
            } else {
                FaultKind::DataAfterRows
            };
            self.give(kind, look.bits_read());
        }
        End::Rows
    }

    /// Gives the sink a fault of `kind` in the next row, at `bit`.
    #[cold]
    #[inline(never)]
    fn give(&mut self, kind: FaultKind, bit: u64) {
        let row = self.rows;
        self.sink.fault(Fault { kind, row, bit });
    }
}

impl<S> fmt::Debug for Decoder<'_, S> {
    /// Its parameters, the data's length, how far it has read and its row
    /// count, never a byte of the data or a pixel.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("params", &self.params)
            .field(
                "data",
                &format_args!("{} bytes", self.reader.data_bits() / 8),
            )
            .field("bits_read", &self.read)
            .field("rows", &self.rows)
            .finish_non_exhaustive()
    }
}

/// What eleven zeros next at a row's start are.
enum Zeros {
    /// An end-of-line code, which was taken.
    EndOfLine,
    /// Fewer than 8 to the data's end: the pad to its last byte's end.
    End,
    /// 8 or more to the data's end: the data ends inside a row, or inside
    /// an end-of-line code.
    Truncated,
}

/// What the zeros next in `reader`, eleven of them where they're looked at
/// (those past the data's end among them), are ([`Zeros`]): then a one in
/// the data, an end-of-line code (T.4, 4.1.2), fill zeros before it among
/// them (4.1.3), which is taken; or the data's end among them, and nothing
/// is. Fewer than eleven zeros then a one never come here: they're a row's
/// first code, or bits that are no code, and the row decoder's. The zeros
/// are counted inside the data alone, on a copy of the reader.
#[cold]
#[inline(never)]
fn zeros(reader: &mut Reader<'_>) -> Zeros {
    let mut look = reader.clone();
    let zeros = look.skip_zeros();
    if look.bits_left() == 0 {
        return if zeros < 8 {
            Zeros::End
        } else {
            Zeros::Truncated
        };
    }
    debug_assert!(
        zeros >= u64::from(END_OF_LINE_ZEROS),
        "{zeros} zeros then a one, looked at as an end-of-line code's"
    );
    look.consume(1);
    *reader = look;
    Zeros::EndOfLine
}

/// Whether an end-of-line code is within the next 32 bits of `reader`,
/// which takes it where it is: eleven to 31 zeros then a one, so with no
/// more than 20 fill zeros before it. After the last row stated the codes
/// that are the block's own, the end-of-block pattern's and Group 3's last
/// row's own, are looked for this way, and not by counting zeros to the
/// next one as at a row's start: there the zeros counted are read, or end
/// the decode, and here they'd be neither, so a look would cost what
/// follows the rows, which may not be the block's own. T.6's
/// end-of-facsimile block has no fill at all (2.4.1.1); the 32 bits let a
/// writer start a code on a byte, or end it on one.
fn end_of_line_in_32(reader: &mut Reader<'_>) -> bool {
    // Bits past the data's end are zeros, so a one is a bit of the data.
    let zeros = reader.peek(32).leading_zeros();
    if !(END_OF_LINE_ZEROS..32).contains(&zeros) {
        return false;
    }
    reader.consume(zeros + 1);
    true
}

/// A row a [`Decoder`] gave, borrowed from it until the next is asked for:
/// its pixels painted into the caller's buffer, in the decoder's polarity.
///
/// `Debug` prints its index, its bytes' count and whether it's a
/// replacement, never a pixel.
#[derive(Clone, Copy)]
pub struct Row<'r> {
    pub(crate) line: &'r Line,
    index: u32,
    pub(crate) columns: u32,
    polarity: Polarity,
    replacement: bool,
}

impl<'r> Row<'r> {
    /// Which row of the data it is, from 0.
    #[must_use]
    pub fn index(&self) -> u32 {
        self.index
    }

    /// The width of this row in pixels ([`Params::columns`]).
    #[must_use]
    pub fn columns(&self) -> u32 {
        self.columns
    }

    /// Whether it stands in for a damaged row, where damaged rows are
    /// tolerated ([`Options::damaged_rows`]): its pixels follow
    /// [`Options::damaged_row_policy`] (by default the row before it, or white;
    /// or the partial prefix under [`Replacement::KeepPartial`]), and a caller
    /// may put something else there. Its fault and [`FaultKind::Replaced`]
    /// were said. Never under [`Reading::Pdfium`], which gives each row as
    /// painted.
    #[must_use]
    pub fn is_replacement(&self) -> bool {
        self.replacement
    }

    /// The bytes [`Row::paint`] writes: [`Params::stride`].
    #[must_use]
    pub fn stride(&self) -> usize {
        (self.columns as usize).div_ceil(8)
    }

    /// The row's pixels written over `row`, a buffer of [`Row::stride`]
    /// bytes, as [`decode`] gives them: black the bit value the polarity
    /// says, the bits past the width 0. Each byte is written once, whatever
    /// it held: the buffer needn't be cleared first.
    ///
    /// # Errors
    ///
    /// [`WrongLength`] where `row` isn't [`Row::stride`] bytes, and then
    /// nothing is written.
    pub fn paint(&self, row: &mut [u8]) -> Result<(), WrongLength> {
        let expected = self.stride();
        if row.len() != expected {
            return Err(WrongLength {
                expected,
                actual: row.len(),
            });
        }
        line::paint(self.line, self.columns, self.polarity, row);
        Ok(())
    }

    /// The row's pixels appended to `out`, as [`Row::paint`] writes them.
    pub fn append_to(&self, out: &mut Vec<u8>) {
        let at = out.len();
        out.resize(at + self.stride(), 0);
        line::paint(self.line, self.columns, self.polarity, &mut out[at..]);
    }

    /// The row as its changes, the line the row decoder made, for the tests
    /// and the fuzz bodies: they hold it to what a line promises and to an
    /// outside decoder's rows, with nothing painted, whatever the width.
    #[cfg(any(test, fuzzing))]
    pub(crate) fn line(&self) -> &'r Line {
        self.line
    }
}

impl fmt::Debug for Row<'_> {
    /// Its index, its bytes' count and whether it's a replacement, never a
    /// pixel.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Row")
            .field("index", &self.index)
            .field("stride", &self.stride())
            .field("replacement", &self.replacement)
            .finish()
    }
}

/// A buffer given to [`Row::paint`] that isn't a row's bytes.
///
/// Exhaustive on purpose: two lengths, built by a literal and compared by
/// `==`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[error("{actual} bytes given for a row of {expected}")]
pub struct WrongLength {
    /// A row's bytes ([`Row::stride`]).
    pub expected: usize,
    /// The bytes given.
    pub actual: usize,
}

/// What's wrong with coded data. The first seven kinds are damage a row
/// can't be read past, and each ends the decode it's met in, of any
/// coding: the rows end with the last whole row before the fault, as ISO
/// 32000-2 has a filter correct nothing (7.4.6), and the row it's met in
/// isn't given, its pixels being a guess. But where damaged rows are
/// tolerated ([`Options::damaged_rows`], Group 3 alone), the exception
/// 7.4.6 makes, one is followed at once by [`Replaced`](FaultKind::Replaced)
/// of its row, and the decode goes on. The rest end nothing: the pixels, or
/// where the block ends, are determined all the same. Two are met only in a
/// row coded against the row above, [`Pass`](FaultKind::Pass) and
/// [`Backwards`](FaultKind::Backwards); two only in Group 3's framing,
/// [`FirstRow`](FaultKind::FirstRow) and
/// [`RepeatedEndOfLine`](FaultKind::RepeatedEndOfLine); and one only under
/// the damaged-row rule, [`Replaced`](FaultKind::Replaced).
///
/// Whether a fault ended a decode is the decode's to say, not the kind's:
/// it's the one in [`End::Fault`], and the last its sink was given.
///
/// That's the strict reading's ([`Reading::Strict`]). Under PDFium's
/// ([`Reading::Pdfium`]) no fault ends a decode: where a row can't be read
/// past, the row ends there, is given as painted so far, and what follows
/// is read as the next. It notes faults by the strict reading's names for
/// the same bits, each said below where its meaning there differs:
/// [`Code`](FaultKind::Code), [`ShortRow`](FaultKind::ShortRow),
/// [`Truncated`](FaultKind::Truncated), [`Overrun`](FaultKind::Overrun),
/// [`Backwards`](FaultKind::Backwards), [`ZeroRun`](FaultKind::ZeroRun),
/// [`Pass`](FaultKind::Pass), [`Extension`](FaultKind::Extension),
/// [`Uncompressed`](FaultKind::Uncompressed), [`Fill`](FaultKind::Fill) and
/// [`MissingRows`](FaultKind::MissingRows); and nothing it doesn't look at:
/// a code promised and missing, a pattern, the mixed coding's cadence, a
/// first row tagged 0, a run of no pixels in a horizontal pair.
///
/// `#[non_exhaustive]`, so that a kind it gains breaks no caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum FaultKind {
    /// Bits that are no code word: seven to ten zeros then a one where a
    /// mode code is to begin, nine or ten where a run's code is, in a
    /// horizontal pair or a row coded alone. Under [`Reading::Pdfium`],
    /// seven zeros where a mode code is, or eight where a run's code is,
    /// fewer than eleven: twelve bits are taken, thirteen for a black run,
    /// and the row ends; in a row coded alone, the bits through the next
    /// one too.
    #[error("bits that are no code word")]
    Code,
    /// The entrance to uncompressed mode, an extension code whose three
    /// bits are 111 (T.6, 2.3.1 and 2.4.1.3; T.4, Table 4), where a mode
    /// code or a run's code is to begin: the two-dimensional prefix where a
    /// mode code is, and the one-dimensional where a run's code is, in a
    /// horizontal pair or a row coded alone. This crate doesn't decode that
    /// mode. Under [`Reading::Pdfium`], the two-dimensional prefix alone:
    /// it and its three bits are taken, and the row goes on.
    #[error("the entrance to uncompressed mode, which isn't decoded")]
    Uncompressed,
    /// Any other extension code (T.6, 2.4.1.3; T.4, Table 4), whose meaning
    /// the Recommendations leave undefined. And where damaged rows are
    /// tolerated ([`Options::damaged_rows`]), a replaced row's
    /// one-dimensional prefix after a code word that ends in three zeros,
    /// the two the end-of-line code its end was found at (T.4, Table 4,
    /// note 4), whatever bits follow it: they're the next row's, or past
    /// the block, and a row's fault is named by its own bits. Under
    /// [`Reading::Pdfium`], the two-dimensional prefix alone, as
    /// [`Uncompressed`](FaultKind::Uncompressed) is, and the row goes on;
    /// the one-dimensional one is a run's lookup that finds no code
    /// ([`Code`](FaultKind::Code)).
    #[error("an extension code")]
    Extension,
    /// A change past the row's width: a vertical code's, or a run's whose
    /// sum passes what's left of the row. And where damaged rows are
    /// tolerated ([`Options::damaged_rows`]), under which a row is what
    /// lies between two end-of-line codes where the data has lines, codes
    /// after a row whole at the width before the next code: a line longer
    /// than a row, at the first bit after the row's last code. Under
    /// [`Reading::Pdfium`], a run's sum past the width, which ends the row
    /// at the code that passes; a run's end past it, which ends the row as
    /// read, at the run's last code, once in a horizontal pair; or a
    /// vertical code's, which ends the row, a black run open at a0 painted
    /// to the width.
    #[error("a change past the row's end")]
    Overrun,
    /// A change left of the one before it, or left of the row's start: a
    /// vertical code's. Under [`Reading::Pdfium`] it ends the row there, a
    /// black run open at a0 painted to a0.
    #[error("a change left of the one before it")]
    Backwards,
    /// The data ends inside a row, or inside a code. Under
    /// [`Reading::Pdfium`] the row is given as painted to there.
    #[error("the data ends inside a row")]
    Truncated,
    /// An end-of-line code, eleven zeros or more then a one, inside a row:
    /// in Group 3's mixed coding, one where a row tagged as coded against
    /// the row above is to begin among them, an empty row; and under
    /// [`Reading::Tiff`] in Compression 2 (`Coding::Group3`, `!end_of_line`,
    /// `Align::RowStart`), an EOL or RTC code appearing at row start as well.
    /// Under [`Reading::Pdfium`], eleven zeros where a mode code or a run's
    /// code is to begin, taken as [`Code`](FaultKind::Code)'s bits are.
    #[error("an end-of-line code inside a row")]
    ShortRow,
    /// Bits that aren't zeros where a row is to start on a byte: before a
    /// row, which is read from the byte all the same, as ISO 32000-2 has
    /// the filter skip to it (7.4.6, Table 11), and after the last row
    /// stated, where a promised end-of-block pattern is looked for from
    /// the byte. In Group 3, where the data has end-of-line codes, zeros
    /// before a code are its fill and aren't skipped: the pad is skipped,
    /// and said, only where no code is next. Under [`Reading::Tiff`] in
    /// Compression 2 (`Coding::Group3`, `!end_of_line`, `Align::RowStart`),
    /// non-zero row-end pad bits are ignored per TIFF 6.0 section 10 and do
    /// not emit `Fill`. Under [`Reading::Pdfium`], after a row: the bits to
    /// the byte, which aren't taken, and no row is put on a byte again; said
    /// once, in the row before them.
    #[error("bits before an aligned row that aren't zeros")]
    Fill,
    /// A pass code with nothing to pass: no change, or one alone, right of
    /// a0 on the row above. The row ends there, in a0's color: under
    /// [`Reading::Pdfium`] too.
    #[error("a pass code with nothing to pass")]
    Pass,
    /// A run of no pixels where none belongs: anywhere but a row's first
    /// white run and the second run of a horizontal pair that ends the
    /// row, a vertical code that lands on a0 among them. It cancels the
    /// change before it where that's on the same pixel, and is a change of
    /// its own where not (after a pass). Under [`Reading::Pdfium`], a
    /// vertical code on a0 alone, which ends the row there: a black run
    /// that opened on a0 is none.
    #[error("a run of no pixels")]
    ZeroRun,
    /// No end-of-line code between two rows where the parameters promise
    /// them.
    #[error("no end-of-line code between rows")]
    NoEndOfLine,
    /// Fewer rows than stated: the data ended between rows before them, or
    /// an end-of-block pattern did. Under [`Reading::Pdfium`], at the data's
    /// end.
    #[error("fewer rows than stated")]
    MissingRows,
    /// No end-of-block pattern where the parameters promise one: the data
    /// ends after the rows stated or, with no count stated, between rows.
    #[error("no end-of-block pattern after the rows")]
    NoEndOfBlock,
    /// Data after the rows stated where the parameters promise the
    /// end-of-block pattern, and the pattern isn't next, each of its codes
    /// within 32 bits: after the codes short of it that were read, in
    /// Group 3. None of it is read.
    #[error("data after the rows other than the end-of-block pattern")]
    DataAfterRows,
    /// An end-of-block pattern where the parameters promise none. It ends
    /// the data all the same.
    #[error("an end-of-block pattern that wasn't promised")]
    StrayEndOfBlock,
    /// In Group 3's mixed coding, the first row tagged as coded against the
    /// row above it, where T.4 has the tag before it say a row coded alone
    /// (4.2.2). It's read against a white row, as T.6 has above a page's
    /// first row (2.2.1), so its pixels are determined.
    #[error("the first row coded against a row above it")]
    FirstRow,
    /// In Group 3, two to five end-of-line codes one after another, where
    /// six are the end-of-block pattern, T.4's return to control (4.1.4,
    /// 4.2.4): they're no pattern, and end nothing. They're read as codes
    /// that repeat, and the rows after them decode; where the data or the
    /// rows stated end after them, a promised pattern is said to be missing
    /// too. So a line with no data, two codes one after another, is no row,
    /// where damaged rows are tolerated too. At the first code's bit.
    ///
    /// Its one field is all there is to it, and it isn't
    /// `#[non_exhaustive]`: it's built by a literal and compared by `==`,
    /// as the [`Fault`] that holds it is.
    #[error(
        "{codes} end-of-line codes one after another, short of the six of an end-of-block pattern"
    )]
    RepeatedEndOfLine {
        /// How many: 2 to 5.
        codes: u8,
    },
    /// Where damaged rows are tolerated ([`Options::damaged_rows`]), the
    /// damaged row the fault just before this names, replaced according to
    /// [`Options::damaged_row_policy`] (by default the row before it if sound
    /// else white; [`Row::is_replacement`]). At the first bit of the
    /// end-of-line code its end was found at, where reading went on: that
    /// can be up to three bits before the code its fault names, where that
    /// code began inside the end-of-line code, a code that ends in zeros
    /// before more of them (T.4, Table 4, note 4).
    #[error("a damaged row given as the row before it, or as a white row")]
    Replaced,
}

/// Whether a fault of `kind` is damage a row can't be read past, for the
/// tests and the fuzz bodies, which hold that such a fault is the decode's
/// end and the last its sink is given or, where damaged rows are
/// tolerated, followed at once by [`FaultKind::Replaced`] of its row: the
/// seven kinds.
#[cfg(any(test, fuzzing))]
pub(crate) const fn damage(kind: FaultKind) -> bool {
    matches!(
        kind,
        FaultKind::Code
            | FaultKind::Uncompressed
            | FaultKind::Extension
            | FaultKind::Overrun
            | FaultKind::Backwards
            | FaultKind::Truncated
            | FaultKind::ShortRow
    )
}

/// A fault in coded data: what's wrong, and where.
///
/// Exhaustive on purpose: built by a literal and compared by `==`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[error("{kind}, in row {row} at bit {bit}")]
pub struct Fault {
    /// What's wrong.
    pub kind: FaultKind,
    /// The row it was met in, from 0: also how many rows were given before
    /// it, each whole but under [`Reading::Pdfium`].
    pub row: u32,
    /// The bit of the data its code begins at, from 0; for
    /// [`Truncated`](FaultKind::Truncated), the data's end. A fault of what
    /// comes between rows is at the bit where the next row, or the
    /// end-of-block pattern, would begin, or where the data ends;
    /// [`Fill`](FaultKind::Fill) is at the first bit skipped, or not
    /// taken;
    /// [`RepeatedEndOfLine`](FaultKind::RepeatedEndOfLine) at the first of
    /// its codes, where the zeros before its one begin;
    /// [`FirstRow`](FaultKind::FirstRow) at the row's tag bit; and
    /// [`Replaced`](FaultKind::Replaced) at the first bit of the
    /// end-of-line code its row's end was found at, so that faults are in
    /// the order met, by row, and by bit within a row but for that one.
    pub bit: u64,
}

impl Fault {
    /// The byte of the data its code begins in; for a fault at the data's
    /// end, the data's length.
    #[must_use]
    pub const fn byte(&self) -> usize {
        (self.bit / 8) as usize
    }
}

/// What a decoder gives each fault to, as it's met and in order.
///
/// A sink that doesn't [want](Sink::wants) faults is given none, and the
/// decoder skips the work that only finds a fault or works out its place;
/// the rows decoded, and how decoding ends, are the same whatever the sink.
/// `()` is that sink. `&mut S` forwards to `S`. An `Option<Fault>` keeps
/// the first fault given and wants none after it; a `Vec<Fault>` keeps
/// every one, in order.
pub trait Sink {
    /// Takes `fault`.
    fn fault(&mut self, fault: Fault);

    /// Whether the sink wants faults: true unless it says otherwise.
    #[must_use]
    fn wants(&self) -> bool {
        true
    }
}

/// Takes no fault and wants none, so that a decoder does no work for them.
impl Sink for () {
    #[inline]
    fn fault(&mut self, _: Fault) {}

    #[inline]
    fn wants(&self) -> bool {
        false
    }
}

impl<S: Sink + ?Sized> Sink for &mut S {
    #[inline]
    fn fault(&mut self, fault: Fault) {
        (**self).fault(fault);
    }

    #[inline]
    fn wants(&self) -> bool {
        (**self).wants()
    }
}

/// Keeps the first fault given, and wants none after it, so that a decoder
/// skips the work for the rest: 16 bytes, whatever the data holds. With
/// [`Decoded::is_complete`], `None` after a decode is what [`decode`] asks:
/// every row came and no fault was met.
impl Sink for Option<Fault> {
    #[inline]
    fn fault(&mut self, fault: Fault) {
        if self.is_none() {
            *self = Some(fault);
        }
    }

    #[inline]
    fn wants(&self) -> bool {
        self.is_none()
    }
}

/// Keeps each fault given, in the order met: for data that's trusted, or
/// short. Every fault is given and no cap bounds them, so this grows with
/// the faults in the data, 16 bytes for each, and data can be made to hold
/// one for each bit read (128 bytes of faults for a byte of data): where
/// end-of-line codes are promised and none is there, every row after the
/// first is a fault, and a white row is one bit in Group 4 (two in Group
/// 3's mixed coding, a tag and a `V(0)`). Where damaged rows are tolerated
/// ([`Options::damaged_rows`]) each replaced row is two faults, its own
/// and [`FaultKind::Replaced`], and 13 bits at the least (in the mixed
/// coding an end-of-line code and a tag of 0, then the next code where the
/// row should begin), so under 20 bytes of faults a byte. A caller who
/// wants a bound keeps the first alone (`Option<Fault>`) or, say, the
/// first of each kind, in a sink of its own.
impl Sink for Vec<Fault> {
    #[inline]
    fn fault(&mut self, fault: Fault) {
        self.push(fault);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    extern crate std;

    use std::format;
    use std::string::ToString;
    use std::vec;
    use std::vec::Vec;

    use super::row::tests::Stream;
    use super::*;
    use crate::encode;
    use crate::fuzz::{Read, cut_at, every_call, framed, holds_a_row, noise, promises};
    use crate::tables::END_OF_LINE;

    /// Each kind, whether it ends a Group 4 decode, and its message.
    pub(crate) const KINDS: [(FaultKind, bool, &str); 15] = [
        (FaultKind::Code, true, "bits that are no code word"),
        (
            FaultKind::Uncompressed,
            true,
            "the entrance to uncompressed mode, which isn't decoded",
        ),
        (FaultKind::Extension, true, "an extension code"),
        (FaultKind::Overrun, true, "a change past the row's end"),
        (
            FaultKind::Backwards,
            true,
            "a change left of the one before it",
        ),
        (FaultKind::Truncated, true, "the data ends inside a row"),
        (
            FaultKind::ShortRow,
            true,
            "an end-of-line code inside a row",
        ),
        (
            FaultKind::Fill,
            false,
            "bits before an aligned row that aren't zeros",
        ),
        (FaultKind::Pass, false, "a pass code with nothing to pass"),
        (FaultKind::ZeroRun, false, "a run of no pixels"),
        (
            FaultKind::NoEndOfLine,
            false,
            "no end-of-line code between rows",
        ),
        (FaultKind::MissingRows, false, "fewer rows than stated"),
        (
            FaultKind::NoEndOfBlock,
            false,
            "no end-of-block pattern after the rows",
        ),
        (
            FaultKind::DataAfterRows,
            false,
            "data after the rows other than the end-of-block pattern",
        ),
        (
            FaultKind::StrayEndOfBlock,
            false,
            "an end-of-block pattern that wasn't promised",
        ),
    ];

    /// The kinds Group 3's framing and the damaged-row rule add, whether
    /// each is damage that ends a decode, and its message: none is, as the
    /// row's pixels are determined.
    pub(crate) const GROUP_3_KINDS: [(FaultKind, bool, &str); 3] = [
        (
            FaultKind::FirstRow,
            false,
            "the first row coded against a row above it",
        ),
        (
            FaultKind::RepeatedEndOfLine { codes: 2 },
            false,
            "2 end-of-line codes one after another, short of the six of an end-of-block pattern",
        ),
        (
            FaultKind::Replaced,
            false,
            "a damaged row given as the row before it, or as a white row",
        ),
    ];

    #[test]
    fn each_group_3_kind_says_whether_it_ends_decoding_and_what_it_is() {
        for (kind, ending, message) in GROUP_3_KINDS {
            assert_eq!(damage(kind), ending, "{kind:?}");
            assert_eq!(kind.to_string(), message, "{kind:?}");
            assert!(KINDS.iter().all(|&(other, ..)| other != kind), "{kind:?}");
        }
        for codes in 2..=5 {
            let kind = FaultKind::RepeatedEndOfLine { codes };
            assert_eq!(
                kind.to_string(),
                format!(
                    "{codes} end-of-line codes one after another, short of the six of an \
                     end-of-block pattern"
                )
            );
        }
        let fault = Fault {
            kind: FaultKind::RepeatedEndOfLine { codes: 3 },
            row: 1,
            bit: 12,
        };
        assert_eq!(
            fault.to_string(),
            "3 end-of-line codes one after another, short of the six of an end-of-block \
             pattern, in row 1 at bit 12"
        );
    }

    /// A fault is 16 bytes, a kind's count among them, so that a sink that
    /// keeps every fault holds 16 bytes for each.
    #[test]
    fn a_fault_is_16_bytes() {
        assert_eq!(size_of::<FaultKind>(), 2);
        assert_eq!(size_of::<Fault>(), 16);
    }

    #[test]
    fn each_kind_says_whether_it_ends_decoding_and_what_it_is() {
        for (kind, ending, message) in KINDS {
            assert_eq!(damage(kind), ending, "{kind:?}");
            assert_eq!(kind.to_string(), message, "{kind:?}");
        }
        // The seven that end it come first.
        assert!(KINDS.iter().take(7).all(|&(kind, ..)| damage(kind)));
    }

    #[test]
    fn a_fault_says_its_kind_row_and_bit_and_its_byte() {
        let fault = Fault {
            kind: FaultKind::ZeroRun,
            row: 7,
            bit: 4_099,
        };
        assert_eq!(
            fault.to_string(),
            "a run of no pixels, in row 7 at bit 4099"
        );
        assert_eq!(fault.byte(), 512);
        let at_the_end = Fault {
            kind: FaultKind::Truncated,
            row: 0,
            bit: 24,
        };
        assert_eq!(at_the_end.byte(), 3);
        assert_eq!(Fault { bit: 0, ..fault }.byte(), 0);
    }

    /// Gives `sink` `fault`, and says whether it wanted it.
    fn give<S: Sink>(mut sink: S, fault: Fault) -> bool {
        let wants = sink.wants();
        sink.fault(fault);
        wants
    }

    /// `()` takes none and wants none; a `Vec` keeps each in order and
    /// wants them; an `Option` keeps the first and wants none after it;
    /// `&mut S` forwards both, whatever `S`, a `dyn Sink` too.
    #[test]
    fn each_sink_takes_what_it_says() {
        let faults = [
            Fault {
                kind: FaultKind::Pass,
                row: 0,
                bit: 3,
            },
            Fault {
                kind: FaultKind::ZeroRun,
                row: 2,
                bit: 90,
            },
        ];
        assert!(!give((), faults[0]));
        assert!(!give(&mut (), faults[0]));
        assert!(!give(&mut &mut (), faults[1]));
        assert!(!give(&mut () as &mut dyn Sink, faults[1]));

        let mut kept = Vec::new();
        assert!(give(&mut kept, faults[0]));
        assert!(give(&mut &mut kept, faults[1]));
        assert!(give(&mut kept as &mut dyn Sink, faults[0]));
        assert_eq!(kept, vec![faults[0], faults[1], faults[0]]);

        let mut first = None;
        assert!(give(&mut first, faults[1]));
        assert!(!give(&mut first, faults[0]));
        assert!(!give(&mut first as &mut dyn Sink, faults[0]));
        assert_eq!(first, Some(faults[1]));
    }

    #[test]
    fn every_decoding_type_can_be_sent_and_shared_between_threads() {
        fn holds<T: Send + Sync>() {}
        holds::<Fault>();
        holds::<FaultKind>();
        holds::<Decoder<'static>>();
        holds::<Decoder<'static, Vec<Fault>>>();
        holds::<Decoder<'static, &mut Vec<Fault>>>();
        holds::<Decoder<'static, Option<Fault>>>();
        holds::<Row<'static>>();
        holds::<Decoded>();
        holds::<End>();
        holds::<Cap>();
        holds::<Error>();
        holds::<Refused>();
        holds::<Options>();
        holds::<Reading>();
        holds::<Limits>();
        holds::<WrongLength>();
    }

    /// Three rows of 16 pixels, packed, a 1 bit black: a white row, then
    /// two of black runs at 2 to 6 and 12 to 16.
    const PAGE: [u8; 6] = [0x00, 0x00, 0x3c, 0x0f, 0x3c, 0x0f];

    /// `PAGE` coded, then the end-of-facsimile block: the rows end at bit
    /// 25, the pattern at 49.
    const WITH_PATTERN: [u8; 7] = [0x97, 0x67, 0x9f, 0x80, 0x08, 0x00, 0x80];

    /// `PAGE` coded alone, the zeros to a byte after it.
    const WITHOUT: [u8; 4] = [0x97, 0x67, 0x9f, 0x80];

    /// Where `PAGE`'s rows end, in bits.
    const ROWS_END: u64 = 25;

    /// 16 wide, black 1, rows not known, the pattern promised.
    fn sixteen() -> Params {
        Params::group4(16, Polarity::BlackIs1)
    }

    fn fault(kind: FaultKind, row: u32, bit: u64) -> Fault {
        Fault { kind, row, bit }
    }

    /// What `data` decodes to under `params` and `options`, every call held
    /// to the one answer and that answer to what a caller can rely on of any
    /// decode ([`every_call`]).
    fn read(data: &[u8], params: &Params, options: &Options) -> Read {
        every_call(data, params, options)
    }

    /// `read` under the default caps.
    fn read_as(data: &[u8], params: &Params) -> Read {
        read(data, params, &Options::DEFAULT)
    }

    /// The `Decoded` a decode is to come to.
    fn came_to(rows: u32, read: usize, end: End, complete: bool) -> Decoded {
        Decoded {
            rows,
            read,
            end,
            replaced: 0,
            max_consecutive_replaced: 0,
            complete,
        }
    }

    /// The first example's block, decoded back to its pixels under the
    /// parameters the encoder gives, by every call.
    #[test]
    fn what_the_encoder_writes_decodes_back() {
        let mut coded = Vec::new();
        let written = encode(&PAGE, &sixteen(), &mut coded).unwrap();
        assert_eq!(coded, WITH_PATTERN);
        let got = read_as(&coded, &written);
        assert_eq!(got.pixels, PAGE);
        assert_eq!(got.decoded, came_to(3, 7, End::EndOfBlock, true));
        assert_eq!(got.faults, []);
        assert_eq!(decode(&coded, &written, &Options::DEFAULT).unwrap(), PAGE);
    }

    /// The rows stated, then the pattern: the pattern is read, and the
    /// decode is complete.
    #[test]
    fn the_rows_stated_then_the_pattern_end_at_the_pattern() {
        let got = read_as(&WITH_PATTERN, &sixteen().with_rows(3));
        assert_eq!(got.pixels, PAGE);
        assert_eq!(got.decoded, came_to(3, 7, End::EndOfBlock, true));
        assert!(got.decoded.ended());
        assert_eq!(got.faults, []);
    }

    /// The rows stated, the pattern promised, and the data's end after
    /// them: complete at the rows, and the pattern said to be missing.
    #[test]
    fn the_rows_stated_then_the_datas_end_say_the_pattern_is_missing() {
        let got = read_as(&WITHOUT, &sixteen().with_rows(3));
        assert_eq!(got.pixels, PAGE);
        assert_eq!(got.decoded, came_to(3, 4, End::Rows, true));
        assert!(got.decoded.ended());
        assert_eq!(got.faults, [fault(FaultKind::NoEndOfBlock, 3, ROWS_END)]);
    }

    /// After the rows stated, with the pattern promised and not next, the
    /// data's end is told from other data by what's left, none of it read:
    /// fewer than 8 bits, all zeros, is the end; spare bits of the last byte
    /// that aren't zeros, a byte more of zeros, or one end-of-line code then
    /// other bits, are data after the rows, the code among them unread.
    #[test]
    fn the_datas_end_after_the_rows_is_told_from_data_after_them() {
        let params = sixteen().with_rows(3);
        let mut spare_bits_set = WITHOUT;
        spare_bits_set[3] |= 0x01;
        let zero_byte_after = [&WITHOUT[..], &[0x00]].concat();
        let other_data = [&WITHOUT[..], &[0xff, 0x12]].concat();
        // The last byte's 7 spare zeros, 4 more and a one are an end-of-line
        // code, bits 25 to 36; ones after it.
        let one_code_then_ones = [&WITHOUT[..], &[0x0f, 0xff]].concat();
        for (data, kind, read) in [
            (&WITHOUT[..], FaultKind::NoEndOfBlock, 4),
            (&spare_bits_set[..], FaultKind::DataAfterRows, 4),
            (&zero_byte_after[..], FaultKind::DataAfterRows, 4),
            (&other_data[..], FaultKind::DataAfterRows, 4),
            (&one_code_then_ones[..], FaultKind::DataAfterRows, 4),
        ] {
            let got = read_as(data, &params);
            assert_eq!(got.pixels, PAGE, "{data:02x?}");
            assert_eq!(
                got.decoded,
                came_to(3, read, End::Rows, true),
                "{data:02x?}"
            );
            assert_eq!(got.faults, [fault(kind, 3, ROWS_END)], "{data:02x?}");
        }
    }

    /// The pattern before the rows stated ends them short.
    #[test]
    fn the_pattern_before_the_rows_stated_ends_them_short() {
        let got = read_as(&WITH_PATTERN, &sixteen().with_rows(4));
        assert_eq!(got.pixels, PAGE);
        assert_eq!(got.decoded, came_to(3, 7, End::EndOfBlock, false));
        assert!(got.decoded.ended());
        assert_eq!(got.faults, [fault(FaultKind::MissingRows, 3, ROWS_END)]);
    }

    /// With no pattern promised, nothing after the rows stated is read,
    /// whatever it is: the pattern itself among it.
    #[test]
    fn with_no_pattern_promised_nothing_after_the_rows_stated_is_read() {
        let params = sixteen().with_rows(3).with_end_of_block(false);
        let after = [&WITHOUT[..], &[0xff, 0x00, 0x12]].concat();
        for data in [&WITHOUT[..], &WITH_PATTERN[..], &after[..]] {
            let got = read_as(data, &params);
            assert_eq!(got.pixels, PAGE, "{data:02x?}");
            assert_eq!(got.decoded, came_to(3, 4, End::Rows, true), "{data:02x?}");
            assert_eq!(got.faults, [], "{data:02x?}");
        }
    }

    /// A pattern that wasn't promised, before the rows stated, ends them.
    #[test]
    fn a_pattern_not_promised_before_the_rows_stated_ends_them() {
        let params = sixteen().with_rows(4).with_end_of_block(false);
        let got = read_as(&WITH_PATTERN, &params);
        assert_eq!(got.pixels, PAGE);
        assert_eq!(got.decoded, came_to(3, 7, End::EndOfBlock, false));
        assert_eq!(
            got.faults,
            [
                fault(FaultKind::StrayEndOfBlock, 3, ROWS_END),
                fault(FaultKind::MissingRows, 3, ROWS_END)
            ]
        );
    }

    /// The data's end before the rows stated ends them short, the pattern
    /// promised or not.
    #[test]
    fn the_datas_end_before_the_rows_stated_ends_them_short() {
        for end_of_block in [true, false] {
            let params = sixteen().with_rows(4).with_end_of_block(end_of_block);
            let got = read_as(&WITHOUT, &params);
            assert_eq!(got.pixels, PAGE);
            assert_eq!(got.decoded, came_to(3, 4, End::Data, false));
            assert!(!got.decoded.ended());
            assert_eq!(got.faults, [fault(FaultKind::MissingRows, 3, ROWS_END)]);
        }
    }

    /// With no count stated, the pattern ends the rows.
    #[test]
    fn with_no_count_the_pattern_ends_the_rows() {
        let got = read_as(&WITH_PATTERN, &sixteen());
        assert_eq!(got.pixels, PAGE);
        assert_eq!(got.decoded, came_to(3, 7, End::EndOfBlock, true));
        assert_eq!(got.faults, []);
    }

    /// With no count stated and the pattern promised, the data's end is
    /// complete, and the pattern is said to be missing.
    #[test]
    fn with_no_count_the_datas_end_where_the_pattern_was_promised_says_so() {
        let got = read_as(&WITHOUT, &sixteen());
        assert_eq!(got.pixels, PAGE);
        assert_eq!(got.decoded, came_to(3, 4, End::Data, true));
        assert!(!got.decoded.ended());
        assert_eq!(got.faults, [fault(FaultKind::NoEndOfBlock, 3, ROWS_END)]);
    }

    /// With no count stated and no pattern promised, the data's end ends
    /// the rows, and is clean.
    #[test]
    fn with_no_count_and_no_pattern_the_datas_end_ends_the_rows() {
        let got = read_as(&WITHOUT, &sixteen().with_end_of_block(false));
        assert_eq!(got.pixels, PAGE);
        assert_eq!(got.decoded, came_to(3, 4, End::Data, true));
        assert_eq!(got.faults, []);
    }

    /// A pattern that wasn't promised ends the data all the same, with rows
    /// after it among the bytes that follow.
    #[test]
    fn a_pattern_not_promised_ends_the_data_all_the_same() {
        let params = sixteen().with_end_of_block(false);
        // Two white rows after the pattern, a V(0) each.
        let rows_after = [&WITH_PATTERN[..], &[0xc0]].concat();
        for data in [&WITH_PATTERN[..], &rows_after[..]] {
            let got = read_as(data, &params);
            assert_eq!(got.pixels, PAGE);
            assert_eq!(got.decoded, came_to(3, 7, End::EndOfBlock, true));
            assert_eq!(got.faults, [fault(FaultKind::StrayEndOfBlock, 3, ROWS_END)]);
        }
        // Read on, with no pattern between, they're rows.
        let more = read_as(&[0xc0], &params);
        assert_eq!(more.pixels, [0, 0, 0, 0]);
    }

    /// No rows stated reads as rows stated: the pattern alone, nothing, or
    /// other bytes, none of which is read where no pattern is promised.
    #[test]
    fn no_rows_stated_is_read_as_any_count() {
        let pattern = [0x00, 0x10, 0x01];
        let params = sixteen().with_rows(0);
        // The data, whether the pattern is promised, and what it comes to.
        type Case<'c> = (&'c [u8], bool, usize, End, &'c [Fault]);
        let cases: [Case<'_>; 6] = [
            (&pattern, true, 3, End::EndOfBlock, &[]),
            (
                &[],
                true,
                0,
                End::Rows,
                &[fault(FaultKind::NoEndOfBlock, 0, 0)],
            ),
            (
                &[0xff],
                true,
                0,
                End::Rows,
                &[fault(FaultKind::DataAfterRows, 0, 0)],
            ),
            (&pattern, false, 0, End::Rows, &[]),
            (&[], false, 0, End::Rows, &[]),
            (&[0xff], false, 0, End::Rows, &[]),
        ];
        for (data, end_of_block, bytes, end, faults) in cases {
            let got = read_as(data, &params.with_end_of_block(end_of_block));
            let what = format!("{data:02x?} {end_of_block}");
            assert_eq!(got.pixels, [], "{what}");
            assert_eq!(got.decoded, came_to(0, bytes, end, true), "{what}");
            assert_eq!(got.faults, faults, "{what}");
        }
    }

    /// A row that would pass the output cap isn't begun, no code of it read,
    /// the first row's too: the end-of-line codes before it are read, and
    /// nothing in it is met, a fault that would end decoding or one that
    /// wouldn't.
    #[test]
    fn a_row_past_the_output_cap_isnt_begun() {
        for rows in [None, Some(3)] {
            let mut params = sixteen();
            params.rows = rows;
            let capped = |bytes| Options::new(Limits::DEFAULT.with_output(bytes));
            let got = read(&WITH_PATTERN, &params, &capped(5));
            assert_eq!(got.pixels, PAGE[..4]);
            assert_eq!(got.decoded, came_to(2, 3, End::Cap(Cap::Output), false));
            assert_eq!(got.faults, []);
            let mut decoder = Decoder::new(&WITH_PATTERN, &params, &capped(5)).unwrap();
            while decoder.next_row().is_some() {}
            assert_eq!(decoder.bits_read(), 21, "no code of the third row read");
            let got = read(&WITH_PATTERN, &params, &capped(1));
            assert_eq!(got.decoded, came_to(0, 0, End::Cap(Cap::Output), false));
            let got = read(&WITH_PATTERN, &params, &capped(0));
            assert_eq!(got.decoded, came_to(0, 0, End::Cap(Cap::Output), false));
        }
        // An end-of-line code before the third row, then the cap.
        let mut stream = Stream::new();
        stream.v(0).h().run(true, 2).run(false, 4).h().run(true, 6);
        stream.run(false, 4).code(END_OF_LINE).v(0).v(0).v(0).v(0);
        let data = stream.bytes();
        let capped = Options::new(Limits::DEFAULT.with_output(4));
        let got = read(&data, &sixteen(), &capped);
        assert_eq!(got.decoded, came_to(2, 5, End::Cap(Cap::Output), false));
        let mut decoder = Decoder::new(&data, &sixteen(), &capped).unwrap();
        while decoder.next_row().is_some() {}
        assert_eq!(decoder.bits_read(), 33, "the code read, nothing after");
        // The first example's block with a bit of its third row cleared,
        // `Code` in row 2 at bit 26 when read: the cap comes first.
        let damaged = [0x97, 0x67, 0x9e, 0x80, 0x08, 0x00, 0x80];
        let got = read(&damaged, &sixteen().with_rows(3), &capped);
        assert_eq!(got.pixels, PAGE[..4]);
        assert_eq!(got.decoded, came_to(2, 3, End::Cap(Cap::Output), false));
        assert_eq!(got.faults, []);
        // A white row, then a pass with nothing to pass, `Pass` when read.
        let data = Stream::new().v(0).pass().bytes();
        let params = Params::group4(8, Polarity::BlackIs1).with_end_of_block(false);
        let one_row = Options::new(Limits::DEFAULT.with_output(1));
        let got = read(&data, &params, &one_row);
        assert_eq!(got.decoded, came_to(1, 1, End::Cap(Cap::Output), false));
        assert_eq!(got.faults, []);
    }

    /// Rows that come to the output cap exactly, then the pattern or the
    /// data's end, end as they would under any cap: never at the cap.
    #[test]
    fn rows_that_come_to_the_output_cap_exactly_end_as_under_any() {
        let capped = Options::new(Limits::DEFAULT.with_output(PAGE.len() as u64));
        for end_of_block in [true, false] {
            for data in [&WITH_PATTERN[..], &WITHOUT[..]] {
                let params = sixteen().with_end_of_block(end_of_block);
                let at_the_cap = read(data, &params, &capped);
                let under_any = read_as(data, &params);
                let what = format!("{data:02x?} {end_of_block}");
                assert_eq!(at_the_cap.decoded, under_any.decoded, "{what}");
                assert_eq!(at_the_cap.faults, under_any.faults, "{what}");
                assert_eq!(at_the_cap.pixels, PAGE, "{what}");
                assert!(at_the_cap.decoded.is_complete(), "{what}");
            }
        }
    }

    /// A row with more changes than the working cap holds isn't given; the
    /// lines' room is no more than the cap from the start.
    #[test]
    fn a_row_with_more_changes_than_the_working_cap_isnt_given() {
        // A white row, then one of eight changes.
        let mut pixels = vec![0; 16];
        pixels[8..12].copy_from_slice(&[0x0f; 4]);
        let params = Params::group4(64, Polarity::BlackIs1);
        let mut coded = Vec::new();
        encode(&pixels, &params, &mut coded).unwrap();
        for (working, rows, end) in [
            (0, 1, End::Cap(Cap::Working)),
            (8 * 7, 1, End::Cap(Cap::Working)),
            (8 * 8, 2, End::EndOfBlock),
            (8 * 8 + 7, 2, End::EndOfBlock),
        ] {
            let options = Options::new(Limits::DEFAULT.with_working(working));
            let got = read(&coded, &params, &options);
            assert_eq!(got.decoded.rows, rows, "{working}");
            assert_eq!(got.decoded.end, end, "{working}");
            assert_eq!(got.pixels, pixels[..8 * rows as usize], "{working}");
            if end == End::Cap(Cap::Working) {
                assert_eq!(got.decoded.read, 1, "{working}: to the row given");
            }
            let decoder = Decoder::new(&coded, &params, &options).unwrap();
            assert_eq!(
                decoder.scratch.get().reference.room(),
                working / 8,
                "{working}"
            );
            assert_eq!(
                decoder.scratch.get().coding.room(),
                working / 8,
                "{working}"
            );
        }
        // A wide row's room starts at 4,092 changes, the width's below it.
        let options = Options::DEFAULT;
        let wide = Decoder::new(&[], &Params::group4(u32::MAX, Polarity::BlackIs1), &options);
        assert_eq!(wide.unwrap().scratch.get().reference.room(), 4092);
        let narrow = Decoder::new(&[], &Params::group4(100, Polarity::BlackIs1), &options);
        assert_eq!(narrow.unwrap().scratch.get().coding.room(), 100);
    }

    /// With no count stated, a decode that has given `u32::MAX` rows ends
    /// there if the data goes on; with that count stated, it's the count.
    /// Where the data ends after that row, or its pattern follows, that's
    /// the end, complete: the cap is tested only where a row is there to
    /// begin.
    #[test]
    fn past_u32_max_rows_with_no_count_the_rows_cap_ends_it() {
        let ones = [0xff; 2];
        let params = Params::group4(8, Polarity::BlackIs1);
        for (stated, end) in [(None, End::Cap(Cap::Rows)), (Some(u32::MAX), End::Rows)] {
            let mut with = params;
            with.rows = stated;
            let mut decoder = Decoder::new(&ones, &with, &Options::DEFAULT).unwrap();
            decoder.rows = u32::MAX - 1;
            let row = decoder.next_row().expect("a row more");
            assert_eq!(row.index(), u32::MAX - 1);
            assert!(decoder.next_row().is_none());
            let decoded = decoder.finish();
            assert_eq!(decoded.rows, u32::MAX);
            assert_eq!(decoded.read, 1);
            assert_eq!(decoded.end, end);
            assert_eq!(decoded.is_complete(), stated.is_some());
        }
        // A white row, then zeros to the byte's end, or then the pattern.
        let pattern_after = [0x80, 0x08, 0x00, 0x80];
        for (data, end) in [
            (&[0x80][..], End::Data),
            (&pattern_after[..], End::EndOfBlock),
        ] {
            let mut decoder = Decoder::new(data, &params, &Options::DEFAULT).unwrap();
            decoder.rows = u32::MAX - 1;
            assert!(decoder.next_row().is_some());
            assert!(decoder.next_row().is_none());
            let decoded = decoder.finish();
            assert_eq!(decoded, came_to(u32::MAX, data.len(), end, true));
        }
    }

    /// A row that can't be read ends decoding, the rows before it standing
    /// and its own not given.
    #[test]
    fn a_row_that_cant_be_read_ends_decoding_with_the_rows_before_it() {
        let got = read_as(&WITH_PATTERN[..3], &sixteen().with_rows(3));
        let truncated = fault(FaultKind::Truncated, 2, 24);
        assert_eq!(got.pixels, PAGE[..4]);
        assert_eq!(got.decoded, came_to(2, 3, End::Fault(truncated), false));
        assert_eq!(got.faults, [truncated]);
    }

    /// A `Decoder` finished before the call that gives no row is
    /// unfinished, its `read` to the last row's last code; once that call is
    /// made, it's the end, and every call after gives no row.
    #[test]
    fn a_decoder_finished_early_is_unfinished_and_late_is_the_end() {
        let params = sixteen().with_rows(3);
        for (rows, bits) in [(0, 0), (1, 1), (2, 21), (3, ROWS_END)] {
            let mut decoder = Decoder::new(&WITH_PATTERN, &params, &Options::DEFAULT).unwrap();
            for _ in 0..rows {
                decoder.next_row().expect("a row");
            }
            assert_eq!(decoder.bits_read(), bits);
            let decoded = decoder.finish();
            let read = bits.div_ceil(8) as usize;
            assert_eq!(decoded, came_to(rows, read, End::Unfinished, false));
            assert!(!decoded.ended());
        }
        let mut decoder = Decoder::new(&WITH_PATTERN, &params, &Options::DEFAULT).unwrap();
        while decoder.next_row().is_some() {}
        for _ in 0..3 {
            assert!(decoder.next_row().is_none());
        }
        assert_eq!(decoder.bits_read(), 49);
        assert_eq!(decoder.finish(), came_to(3, 7, End::EndOfBlock, true));
    }

    /// A clean block cut at every byte gives its rows up to the cut, whole
    /// rows only, and a fault unless the cut is the whole block; on blocks
    /// with the rows stated, the pattern promised, or both. Cut at a bit,
    /// the rest of its byte zeros, those zeros are data of the cut's own:
    /// the rows whose codes end at or before the cut are the block's, and
    /// one more at most, which the zeros may complete otherwise (`011`, a
    /// V(1), cut to `01` is `010`, a V(-1)); where they don't, a fault
    /// unless the cut changes no byte of the block.
    #[test]
    fn a_block_cut_at_any_byte_or_bit_gives_whole_rows_and_a_fault() {
        let mut seed = 0x0bad_5eed_0bad_5eed;
        let columns = 21;
        let mut pixels = noise(&mut seed, 3 * 12);
        // Runs, not noise alone, so that every mode is coded.
        for (i, byte) in pixels.iter_mut().enumerate() {
            if i % 6 < 3 {
                *byte &= 0xf0;
            }
        }
        let mut otherwise = 0;
        for (stated, end_of_block) in [(true, true), (true, false), (false, true)] {
            let mut params = Params::group4(columns, Polarity::WhiteIs1);
            params.end_of_block = end_of_block;
            if stated {
                params.rows = Some(12);
            }
            let mut block = Vec::new();
            encode(&pixels, &params, &mut block).unwrap();
            let whole = read_as(&block, &params);
            assert_eq!(whole.decoded.rows, 12);
            assert_eq!(whole.faults, []);
            // Where each row's codes end.
            let mut ends = Vec::new();
            let mut decoder = Decoder::new(&block, &params, &Options::DEFAULT).unwrap();
            while decoder.next_row().is_some() {
                ends.push(decoder.bits_read());
            }
            for bit in 0..=block.len() as u64 * 8 {
                let cut = cut_at(&block, bit);
                let got = read_as(&cut, &params);
                let what = format!("{stated} {end_of_block} cut at {bit}");
                let rows = got.decoded.rows as usize;
                let before = ends.iter().filter(|&&end| end <= bit).count();
                assert_eq!(
                    got.pixels[..before * 3],
                    whole.pixels[..before * 3],
                    "{what}"
                );
                if bit.is_multiple_of(8) || rows == before {
                    assert_eq!(rows, before, "{what}");
                    assert_eq!(got.pixels, whole.pixels[..rows * 3], "{what}");
                    if cut == block {
                        assert_eq!(got.decoded, whole.decoded, "{what}");
                        assert_eq!(got.faults, [], "{what}");
                    } else {
                        assert_ne!(got.faults, [], "{what}: no fault");
                    }
                } else {
                    assert_eq!(rows, before + 1, "{what}");
                    otherwise +=
                        usize::from(got.pixels[before * 3..] != whole.pixels[before * 3..rows * 3]);
                }
            }
        }
        // The zeros of some cut complete a row otherwise.
        assert!(otherwise > 0);
    }

    /// A change past the width ends decoding at its code: a horizontal pair
    /// that sums past it, and a vertical code past it.
    #[test]
    fn a_change_past_the_width_ends_decoding_at_its_code() {
        // A white row, then a pair of 5 and 5 in a row of 8.
        let mut pair = Stream::new();
        pair.v(0).h().run(true, 5);
        let at = pair.at();
        let data = pair.run(false, 5).bytes();
        let params = Params::group4(8, Polarity::BlackIs1);
        let got = read_as(&data, &params);
        let overrun = fault(FaultKind::Overrun, 1, at);
        assert_eq!(got.decoded, came_to(1, 1, End::Fault(overrun), false));
        assert_eq!(got.pixels, [0]);
        // A row black from 4, then VR3 at 7 and VR3 past the width.
        let mut vertical = Stream::new();
        vertical.h().run(true, 4).run(false, 4).v(3);
        let at = vertical.at();
        let data = vertical.v(3).bytes();
        let got = read_as(&data, &params);
        let overrun = fault(FaultKind::Overrun, 1, at);
        assert_eq!(got.decoded, came_to(1, 3, End::Fault(overrun), false));
        assert_eq!(got.pixels, [0x0f]);
    }

    /// Runs of no pixels where none belongs are each said and change no
    /// pixel, the line not growing: a flood of pairs of them at a row's
    /// start and mid-row, under a working cap of the two changes the rows
    /// have. Where one belongs, none is said.
    #[test]
    fn runs_of_no_pixels_are_said_and_change_nothing() {
        let mut flood = Stream::new();
        let mut want = Vec::new();
        // At the row's start a white run of none is the row starting black,
        // and the black one after it cancels that.
        for _ in 0..1000 {
            flood.h().run(true, 0);
            want.push(fault(FaultKind::ZeroRun, 0, flood.at()));
            flood.run(false, 0);
        }
        flood.v(0);
        // Mid-row, after a pair to 4 and 8: each run of a pair is one. The
        // line holds the row's two changes and never more.
        flood.h().run(true, 4).run(false, 4);
        for _ in 0..1001 {
            flood.h();
            want.push(fault(FaultKind::ZeroRun, 1, flood.at()));
            flood.run(true, 0);
            want.push(fault(FaultKind::ZeroRun, 1, flood.at()));
            flood.run(false, 0);
        }
        let data = flood.v(0).bytes();
        let params = Params::group4(16, Polarity::BlackIs1).with_end_of_block(false);
        let one_change = Options::new(Limits::DEFAULT.with_working(8 * 2));
        let got = read(&data, &params, &one_change);
        assert_eq!(got.pixels, [0, 0, 0x0f, 0]);
        assert_eq!(got.decoded.end, End::Data);
        assert_eq!(got.faults, want);

        // Where one belongs: a row starting black, and the second run of a
        // pair that ends the row, from its start and from mid-row.
        let mut legal = Stream::new();
        legal.h().run(true, 0).run(false, 4).v(0);
        legal.h().run(true, 16).run(false, 0);
        legal
            .h()
            .run(true, 4)
            .run(false, 4)
            .h()
            .run(true, 8)
            .run(false, 0);
        let got = read_as(&legal.bytes(), &params);
        assert_eq!(got.pixels, [0xf0, 0x00, 0, 0, 0x0f, 0x00]);
        assert_eq!(got.faults, []);
    }

    /// A vertical code left of a0, or left of the row's start, ends
    /// decoding; one that lands on a0 is a run of no pixels, which cancels
    /// the change there.
    #[test]
    fn a_change_left_of_a0_ends_decoding_and_one_on_it_doesnt() {
        let params = Params::group4(16, Polarity::BlackIs1).with_end_of_block(false);
        // Above: black from 8 to 10.
        let row_above = [0x00, 0xc0];

        let mut left = Stream::new();
        left.h().run(true, 8).run(false, 2).v(0).v(0);
        let at = left.at();
        let got = read_as(&left.v(-3).bytes(), &params);
        let backwards = fault(FaultKind::Backwards, 1, at);
        assert_eq!(got.decoded, came_to(1, 2, End::Fault(backwards), false));
        assert_eq!(got.pixels, row_above);

        // Above: black from 2 to 4; then VL3 from the row's start, below 0.
        let mut below = Stream::new();
        below.h().run(true, 2).run(false, 2).v(0);
        let at = below.at();
        let got = read_as(&below.v(-3).bytes(), &params);
        let backwards = fault(FaultKind::Backwards, 1, at);
        assert_eq!(got.decoded, came_to(1, 2, End::Fault(backwards), false));
        assert_eq!(got.pixels, [0x30, 0x00]);

        // V(0) to 8, then VL2 back onto it: a white row.
        let mut on = Stream::new();
        on.h().run(true, 8).run(false, 2).v(0).v(0);
        let at = on.at();
        let got = read_as(&on.v(-2).v(0).bytes(), &params);
        assert_eq!(got.pixels, [0x00, 0xc0, 0x00, 0x00]);
        assert_eq!(got.decoded.end, End::Data);
        assert_eq!(got.faults, [fault(FaultKind::ZeroRun, 1, at)]);
    }

    /// A pass code with nothing to pass ends its row white, and the rows go
    /// on.
    #[test]
    fn a_pass_with_nothing_to_pass_is_a_white_row() {
        let data = Stream::new().pass().v(0).pass().bytes();
        let params = Params::group4(8, Polarity::WhiteIs1).with_end_of_block(false);
        let got = read_as(&data, &params);
        assert_eq!(got.pixels, [0xff, 0xff, 0xff]);
        assert_eq!(got.decoded, came_to(3, 2, End::Data, true));
        assert_eq!(
            got.faults,
            [fault(FaultKind::Pass, 0, 0), fault(FaultKind::Pass, 2, 5)]
        );
    }

    /// Bits that are no code word end decoding at the bit they begin at:
    /// seven to ten zeros then a one where a mode code begins, at a row's
    /// start and mid-row, and nine or ten where either color's run does;
    /// eleven or more mid-row are an end-of-line code inside the row.
    #[test]
    fn bits_that_are_no_code_end_decoding_where_they_begin() {
        let params = Params::group4(16, Polarity::BlackIs1);
        for zeros in 7..=14 {
            // At the second row's start.
            let mut start = Stream::new();
            start.v(0);
            let at = start.at();
            let data = start.zeros(zeros).ones(1).bytes();
            let got = read_as(&data, &params);
            if zeros < 11 {
                let no_code = fault(FaultKind::Code, 1, at);
                assert_eq!(got.decoded.end, End::Fault(no_code), "{zeros}");
            } else {
                // An end-of-line code, then the data's end.
                assert_eq!(got.decoded.end, End::Data, "{zeros}");
                assert_eq!(got.decoded.rows, 1, "{zeros}");
            }
            // Mid-row, after VL3.
            let mut mid = Stream::new();
            mid.v(0).v(-3);
            let at = mid.at();
            let data = mid.zeros(zeros).ones(1).zeros(8).bytes();
            let kind = if zeros < 11 {
                FaultKind::Code
            } else {
                FaultKind::ShortRow
            };
            let got = read_as(&data, &params);
            assert_eq!(got.decoded.end, End::Fault(fault(kind, 1, at)), "{zeros}");
            assert_eq!(got.pixels, [0, 0], "{zeros}");
        }
        for zeros in [9, 10, 11, 20] {
            let kind = if zeros < 11 {
                FaultKind::Code
            } else {
                FaultKind::ShortRow
            };
            // A white run's place, then a black run's.
            for white in [true, false] {
                let mut run = Stream::new();
                run.v(0).h();
                if !white {
                    run.run(true, 2);
                }
                let at = run.at();
                let data = run.zeros(zeros).ones(1).zeros(8).bytes();
                let got = read_as(&data, &params);
                let what = format!("{zeros} {white}");
                assert_eq!(got.decoded.end, End::Fault(fault(kind, 1, at)), "{what}");
            }
        }
    }

    /// The extension codes end decoding: 111 after either prefix is the
    /// entrance to uncompressed mode, any other three bits an extension.
    #[test]
    fn extension_codes_end_decoding() {
        let params = Params::group4(16, Polarity::BlackIs1);
        for bits in 0..8u64 {
            let kind = if bits == 0b111 {
                FaultKind::Uncompressed
            } else {
                FaultKind::Extension
            };
            // Where a mode code begins: 0000001, then the three.
            let mut mode = Stream::new();
            mode.v(0);
            let at = mode.at();
            let data = mode.bits(0b000_0001, 7).bits(bits, 3).ones(4).bytes();
            let got = read_as(&data, &params);
            assert_eq!(got.decoded.end, End::Fault(fault(kind, 1, at)), "{bits}");
            // Where a run's code begins: 000000001, then the three.
            let mut run = Stream::new();
            run.v(0).h();
            let at = run.at();
            let data = run.bits(0b0_0000_0001, 9).bits(bits, 3).ones(4).bytes();
            let got = read_as(&data, &params);
            assert_eq!(got.decoded.end, End::Fault(fault(kind, 1, at)), "{bits}");
        }
    }

    /// A chain of make-up codes ends at the one whose sum first passes the
    /// width, `read` there, never at the chain's end; zeros without end are
    /// the data's end inside a row, with no rows.
    #[test]
    fn make_up_codes_and_zeros_without_end_stop_where_they_pass_the_row() {
        for (columns, nth) in [(16u32, 0u64), (1000, 15)] {
            let mut chain = Stream::new();
            chain.h();
            let at = chain.at() + 5 * nth;
            for _ in 0..4000 {
                chain.make_up(true, 64);
            }
            let data = chain.bytes();
            let params = Params::group4(columns, Polarity::BlackIs1);
            let got = read_as(&data, &params);
            let overrun = fault(FaultKind::Overrun, 0, at);
            let read = at.div_ceil(8) as usize;
            assert_eq!(got.decoded, came_to(0, read, End::Fault(overrun), false));
            assert!(read < data.len() / 100, "{columns}");
        }
        let zeros = vec![0; 4096];
        let got = read_as(&zeros, &sixteen());
        let truncated = fault(FaultKind::Truncated, 0, 4096 * 8);
        assert_eq!(got.decoded, came_to(0, 4096, End::Fault(truncated), false));
    }

    /// One bits without end are white rows, one a bit: they stop at the
    /// output cap, which bounds what's reserved for them too, under a cap
    /// that doubling from nothing would pass; and they come to 256 MiB at
    /// 65,535 columns from 4 KiB, the default cap exactly, then end.
    #[test]
    fn one_bits_without_end_stop_at_the_output_cap() {
        let ones = vec![0xff; 4096];
        let params = Params::group4(65_535, Polarity::BlackIs1);
        for (cap, rows) in [(3 * 8192 + 100, 3), (1 << 20, 128)] {
            let options = Options::new(Limits::DEFAULT.with_output(cap as u64));
            let mut out = Vec::new();
            let decoded = decode_into(&ones, &params, &options, &mut out).unwrap();
            let read = (rows as usize).div_ceil(8);
            assert_eq!(decoded, came_to(rows, read, End::Cap(Cap::Output), false));
            assert_eq!(out.len(), rows as usize * 8192);
            assert!(out.capacity() <= cap, "{cap}: {} reserved", out.capacity());
            assert!(out.iter().all(|&b| b == 0));
            assert_eq!(scan(&ones, &params, &options), Ok(decoded));
        }
        let decoded = scan(&ones, &params, &Options::DEFAULT).unwrap();
        assert_eq!(decoded, came_to(32_768, 4096, End::Data, true));
    }

    /// The decode's growth of `out` is bounded by the rows stated as well
    /// as the cap: a page into an empty buffer has no more room than it.
    #[test]
    fn nothing_is_reserved_past_the_rows_stated() {
        let params = Params::group4(1000, Polarity::BlackIs1);
        let mut pixels = vec![0; 125 * 7];
        pixels[125 * 3] = 0x18;
        let mut coded = Vec::new();
        let written = encode(&pixels, &params, &mut coded).unwrap();
        let mut out = Vec::new();
        let decoded = decode_into(&coded, &written, &Options::DEFAULT, &mut out).unwrap();
        assert!(decoded.is_complete());
        assert_eq!(out, pixels);
        assert_eq!(out.capacity(), pixels.len());
    }

    /// A cut inside a code, and between two codes of a row, is the data's
    /// end inside the row.
    #[test]
    fn a_cut_inside_a_row_is_the_datas_end_inside_it() {
        let params = sixteen().with_rows(3);
        // Inside the second row's white run of 2, 0111, and after its
        // first pair.
        for bit in [6, 11] {
            let got = read_as(&cut_at(&WITH_PATTERN, bit), &params);
            let at = bit.div_ceil(8) * 8;
            let truncated = fault(FaultKind::Truncated, 1, at);
            assert_eq!(got.decoded.end, End::Fault(truncated), "{bit}");
            assert_eq!(got.pixels, [0, 0], "{bit}");
        }
    }

    /// Rows that start on a byte have the bits before them skipped,
    /// whatever they are, and those that aren't zeros said; a pad and the
    /// next row's leading zeros are no end-of-line code, however many.
    #[test]
    fn aligned_rows_skip_their_pad_whatever_it_holds() {
        let aligned = sixteen().with_align(Align::RowStart);
        let block = framed(&PAGE, 16, Polarity::BlackIs1, true, false, true);
        assert_eq!(block, [0x80, 0x2e, 0xcf, 0x30, 0xf0, 0x00, 0x10, 0x01]);
        let got = read_as(&block, &aligned);
        assert_eq!(got.pixels, PAGE);
        assert_eq!(got.decoded, came_to(3, 8, End::EndOfBlock, true));
        assert_eq!(got.faults, []);
        // Ones in each pad: before the second row, before the third, and
        // before the pattern, which with no count stated could have been a
        // row's, and with three stated is no row's: said either way.
        let mut filled = block.clone();
        filled[0] |= 0x7f;
        filled[3] |= 0x0f;
        filled[4] |= 0x0f;
        let fills = [
            fault(FaultKind::Fill, 1, 1),
            fault(FaultKind::Fill, 2, 28),
            fault(FaultKind::Fill, 3, 36),
        ];
        let got = read_as(&filled, &aligned);
        assert_eq!(got.pixels, PAGE);
        assert_eq!(got.decoded, came_to(3, 8, End::EndOfBlock, true));
        assert_eq!(got.faults, fills);
        let got = read_as(&filled, &aligned.with_rows(3));
        assert_eq!(got.pixels, PAGE);
        assert_eq!(got.decoded, came_to(3, 8, End::EndOfBlock, true));
        assert_eq!(got.faults, fills);
        // A white row in one bit, ones where the pad is, the pattern on the
        // byte: the same fault, and so the same answer from `decode`,
        // whether or not the row is stated.
        let ones_in_the_pad = [0xff, 0x00, 0x10, 0x01];
        let eight = Params::group4(8, Polarity::BlackIs1).with_align(Align::RowStart);
        for params in [eight, eight.with_rows(1)] {
            let got = read_as(&ones_in_the_pad, &params);
            assert_eq!(got.decoded, came_to(1, 4, End::EndOfBlock, true));
            assert_eq!(got.faults, [fault(FaultKind::Fill, 1, 1)]);
            assert!(decode(&ones_in_the_pad, &params, &Options::DEFAULT).is_err());
        }
        // Where the pattern isn't there, the pad after the last row stated
        // is said all the same, and nothing of it is read: then the data's
        // end, or data after the rows.
        let got = read_as(&ones_in_the_pad[..1], &eight.with_rows(1));
        assert_eq!(got.decoded, came_to(1, 1, End::Rows, true));
        assert_eq!(
            got.faults,
            [
                fault(FaultKind::Fill, 1, 1),
                fault(FaultKind::NoEndOfBlock, 1, 8)
            ]
        );
        let got = read_as(&ones_in_the_pad[..2], &eight.with_rows(1));
        assert_eq!(got.decoded, came_to(1, 1, End::Rows, true));
        assert_eq!(
            got.faults,
            [
                fault(FaultKind::Fill, 1, 1),
                fault(FaultKind::DataAfterRows, 1, 8)
            ]
        );
        // A white row, the pad, then VL3: twelve zeros before a one.
        let got = read_as(&[0x80, 0x05], &aligned.with_end_of_block(false));
        assert_eq!(got.pixels, [0, 0, 0x00, 0x07]);
        assert_eq!(got.decoded, came_to(2, 2, End::Data, true));
        assert_eq!(got.faults, []);
        // Rows that don't start on a byte read as if they did: the second
        // row is taken from the byte after its start, where VR1 passes the
        // width.
        let got = read_as(&WITH_PATTERN, &aligned);
        assert_eq!(got.pixels, [0, 0]);
        assert_eq!(
            got.faults,
            [
                fault(FaultKind::Fill, 1, 1),
                fault(FaultKind::Overrun, 1, 8)
            ]
        );
        assert_eq!(got.decoded.end, End::Fault(fault(FaultKind::Overrun, 1, 8)));
    }

    /// End-of-line codes between rows are taken whether or not they're
    /// promised, fill before one among them; promised, one missing between
    /// two rows is said, and none before the first or after the last is.
    #[test]
    fn end_of_line_codes_are_taken_and_a_missing_one_said() {
        let row_1 = |s: &mut Stream| {
            s.h()
                .run(true, 2)
                .run(false, 4)
                .h()
                .run(true, 6)
                .run(false, 4);
        };
        let row_2 = |s: &mut Stream| {
            s.v(0).v(0).v(0).v(0);
        };
        let mut every = Stream::new();
        every.code(END_OF_LINE).v(0).zeros(5).code(END_OF_LINE);
        row_1(&mut every);
        every.code(END_OF_LINE);
        row_2(&mut every);
        let data = every.code(END_OF_LINE).code(END_OF_LINE).bytes();
        for end_of_line in [false, true] {
            let got = read_as(&data, &sixteen().with_end_of_line(end_of_line));
            assert_eq!(got.pixels, PAGE, "{end_of_line}");
            assert_eq!(got.decoded.end, End::EndOfBlock, "{end_of_line}");
            assert_eq!(got.faults, [], "{end_of_line}");
        }
        // None before the first row, nor between the second and third.
        let mut some = Stream::new();
        some.v(0).code(END_OF_LINE);
        row_1(&mut some);
        let at = some.at();
        row_2(&mut some);
        let data = some.bytes();
        let got = read_as(&data, &sixteen().with_end_of_line(true));
        assert_eq!(got.pixels, PAGE);
        assert_eq!(
            got.faults,
            [
                fault(FaultKind::NoEndOfLine, 2, at),
                fault(FaultKind::NoEndOfBlock, 3, some.at())
            ]
        );
        let got = read_as(&data, &sixteen().with_rows(3).with_end_of_line(true));
        assert_eq!(got.faults[0], fault(FaultKind::NoEndOfLine, 2, at));
    }

    /// Group 3 data, one-dimensional with its end-of-line codes, read as
    /// Group 4 ends in a fault: two rows of 1,728 white pixels, each its
    /// end-of-line code then white 1728 and white 0, and the return to
    /// control, six end-of-line codes.
    #[test]
    fn group_3_data_read_as_group_4_ends_in_a_fault() {
        let group_3 = [
            0x00, 0x14, 0xd9, 0xa8, 0x00, 0xa6, 0xcd, 0x40, 0x04, 0x00, 0x40, 0x04, 0x00, 0x40,
            0x04, 0x00, 0x40,
        ];
        let params = Params::group4(1728, Polarity::WhiteIs1);
        let got = read_as(&group_3, &params);
        assert_eq!(got.decoded.rows, 0);
        // The end-of-line code is taken; then VL1 to 1,727, and VR1 past
        // the width.
        assert_eq!(
            got.decoded.end,
            End::Fault(fault(FaultKind::Overrun, 0, 15))
        );
    }

    /// The narrowest widths and the widest: 1 column; none, refused; no
    /// data; 70,000 columns; `u32::MAX` columns, whose rows `scan` reads
    /// past any cap and `decode_into`'s default cap stops before the first.
    #[test]
    fn the_narrowest_and_widest_widths() {
        let one = [0x00, 0x80, 0x80, 0x00, 0x80];
        let params = Params::group4(1, Polarity::BlackIs1);
        let mut coded = Vec::new();
        let written = encode(&one, &params, &mut coded).unwrap();
        assert_eq!(read_as(&coded, &written).pixels, one);

        let none = Params::group4(0, Polarity::BlackIs1);
        assert_eq!(
            scan(&coded, &none, &Options::DEFAULT),
            Err(Refused::Columns)
        );

        let got = read_as(&[], &sixteen());
        assert_eq!(got.decoded, came_to(0, 0, End::Data, true));
        assert_eq!(got.faults, [fault(FaultKind::NoEndOfBlock, 0, 0)]);
        let got = read_as(&[], &sixteen().with_rows(2));
        assert_eq!(got.decoded, came_to(0, 0, End::Data, false));
        assert_eq!(got.faults, [fault(FaultKind::MissingRows, 0, 0)]);

        let mut seed = 0x7000_0000_0000_0007;
        let wide = Params::group4(70_000, Polarity::WhiteIs1);
        let pixels = noise(&mut seed, 8750 * 4);
        let mut coded = Vec::new();
        let written = encode(&pixels, &wide, &mut coded).unwrap();
        let got = read_as(&coded, &written);
        assert_eq!(got.pixels, pixels);
        assert_eq!(got.faults, []);

        // VL3 to 2³² − 4, then V(0); a white run of 2³² − 1 and black 0;
        // a pair to 2³² − 4 and 2³² − 2; a pass past both; then the
        // pattern.
        let top = u32::MAX;
        let mut widest = Stream::new();
        widest.v(-3).v(0);
        widest.h().run(true, top).run(false, 0);
        widest.h().run(true, top - 3).run(false, 2).v(0);
        widest.pass().v(0);
        let data = widest.code(END_OF_LINE).code(END_OF_LINE).bytes();
        let params = Params::group4(top, Polarity::BlackIs1);
        let any = Options::new(Limits::DEFAULT.with_output(u64::MAX));
        let mut faults = Vec::new();
        let decoded = scan_with(&data, &params, &any, &mut faults).unwrap();
        assert_eq!(decoded, came_to(4, data.len(), End::EndOfBlock, true));
        assert_eq!(faults, []);
        let mut decoder = Decoder::new(&data, &params, &any).unwrap();
        let mut rows = Vec::new();
        while let Some(row) = decoder.next_row() {
            holds_a_row(row.line, top);
            rows.push(row.line.with_sentinels()[..row.line.len()].to_vec());
        }
        let rows: Vec<&[u32]> = rows.iter().map(Vec::as_slice).collect();
        assert_eq!(rows, [&[top - 3][..], &[], &[top - 3, top - 1], &[]]);
        let mut out = Vec::new();
        let decoded = decode_into(&data, &params, &Options::DEFAULT, &mut out).unwrap();
        assert_eq!(decoded, came_to(0, 0, End::Cap(Cap::Output), false));
        assert_eq!(out.capacity(), 0);
    }

    /// What isn't read is refused before anything is: no columns, in
    /// Group 4 and in Group 3, by every call, `out` left as it was.
    #[test]
    fn what_isnt_read_is_refused_before_anything_is() {
        let cases = [
            (Params::group4(0, Polarity::BlackIs1), Refused::Columns),
            (
                Params::new(Coding::Group3, 0, Polarity::BlackIs1),
                Refused::Columns,
            ),
        ];
        let options = Options::DEFAULT;
        for (params, refused) in cases {
            let mut out = vec![0xa5];
            assert_eq!(
                decode_into(&WITH_PATTERN, &params, &options, &mut out),
                Err(refused)
            );
            let mut faults = Vec::new();
            let got = decode_into_with(&WITH_PATTERN, &params, &options, &mut out, &mut faults);
            assert_eq!(got, Err(refused));
            assert_eq!((out, faults), (vec![0xa5], vec![]));
            assert_eq!(scan(&WITH_PATTERN, &params, &options), Err(refused));
            assert_eq!(
                Decoder::new(&WITH_PATTERN, &params, &options).err(),
                Some(refused)
            );
            assert_eq!(
                decode(&WITH_PATTERN, &params, &options),
                Err(Error::Refused(refused))
            );
        }
    }

    /// The cut block read into a whole image of zeros, by `Row::paint` and
    /// by `decode_into` then a resize: the row that never came is zeros,
    /// sample 0, under either polarity.
    #[test]
    fn rows_that_never_came_are_left_as_the_zeros_they_were() {
        let cut = &WITH_PATTERN[..3];
        for polarity in [Polarity::BlackIs1, Polarity::WhiteIs1] {
            let params = Params::group4(16, polarity).with_rows(3);
            let rows = match polarity {
                Polarity::BlackIs1 => [0x00, 0x00, 0x3c, 0x0f],
                Polarity::WhiteIs1 => [0xff, 0xff, 0xc3, 0xf0],
            };
            let mut image = vec![0; 3 * params.stride()];
            let mut decoder = Decoder::new(cut, &params, &Options::DEFAULT).unwrap();
            while let Some(row) = decoder.next_row() {
                let at = row.index() as usize * row.stride();
                row.paint(&mut image[at..at + row.stride()]).unwrap();
            }
            assert_eq!(image[..4], rows, "{polarity:?}");
            assert_eq!(image[4..], [0, 0], "{polarity:?}");
            let mut out = Vec::new();
            let decoded = decode_into(cut, &params, &Options::DEFAULT, &mut out).unwrap();
            out.resize(3 * params.stride(), 0);
            assert_eq!(decoded.rows, 2, "{polarity:?}");
            assert_eq!(out, image, "{polarity:?}");
        }
    }

    /// `Row::paint` writes each byte of a buffer a row's length, whatever it
    /// held, and nothing of one that isn't.
    #[test]
    fn a_row_paints_a_buffer_of_its_length_alone() {
        let params = Params::group4(12, Polarity::WhiteIs1);
        let data = Stream::new().h().run(true, 3).run(false, 5).v(0).bytes();
        let mut decoder = Decoder::new(&data, &params, &Options::DEFAULT).unwrap();
        let row = decoder.next_row().unwrap();
        assert_eq!(row.stride(), 2);
        for len in [0, 1, 3, 100] {
            let mut buffer = vec![0x5a; len];
            assert_eq!(
                row.paint(&mut buffer),
                Err(WrongLength {
                    expected: 2,
                    actual: len
                })
            );
            assert!(buffer.iter().all(|&b| b == 0x5a), "{len}");
        }
        for dirty in [0x00, 0xff, 0x5a] {
            let mut buffer = [dirty; 2];
            row.paint(&mut buffer).unwrap();
            assert_eq!(buffer, [0xe0, 0xf0], "{dirty:#x}");
        }
        let mut out = vec![1];
        row.append_to(&mut out);
        assert_eq!(out, [1, 0xe0, 0xf0]);
    }

    /// Each error's message is the whole of it.
    #[test]
    fn every_message_says_the_whole_of_it() {
        for (refused, message) in [
            (Refused::Columns, "a row has no pixels"),
            (Refused::Format, "parameters the decoder doesn't read"),
            (Refused::Input, "more data than its bits can be counted"),
            (Refused::Pdfium, "parameters PDFium makes no decoder of"),
        ] {
            assert_eq!(refused.to_string(), message);
            assert_eq!(Error::Refused(refused).to_string(), message);
        }
        let wrong = WrongLength {
            expected: 319,
            actual: 320,
        };
        assert_eq!(wrong.to_string(), "320 bytes given for a row of 319");
        let pass = fault(FaultKind::Pass, 1, 9);
        for (end, first, message) in [
            (
                End::Fault(fault(FaultKind::Truncated, 2, 24)),
                Some(fault(FaultKind::Truncated, 2, 24)),
                "the data didn't decode cleanly, 2 rows given: the data ends inside a row, \
                 in row 2 at bit 24",
            ),
            (
                End::Fault(fault(FaultKind::Code, 2, 30)),
                Some(pass),
                "the data didn't decode cleanly, 2 rows given: a pass code with nothing to \
                 pass, in row 1 at bit 9; then bits that are no code word, in row 2 at bit 30",
            ),
            (
                End::Fault(fault(FaultKind::Code, 2, 30)),
                None,
                "the data didn't decode cleanly, 2 rows given: bits that are no code word, \
                 in row 2 at bit 30",
            ),
            (
                End::EndOfBlock,
                Some(pass),
                "the data didn't decode cleanly, 2 rows given: a pass code with nothing to \
                 pass, in row 1 at bit 9",
            ),
            (
                End::Cap(Cap::Output),
                None,
                "the data didn't decode cleanly, 2 rows given: the output cap was reached",
            ),
            (
                End::Cap(Cap::Working),
                Some(pass),
                "the data didn't decode cleanly, 2 rows given: a pass code with nothing to \
                 pass, in row 1 at bit 9; then the working cap was reached",
            ),
            (
                End::Cap(Cap::Rows),
                None,
                "the data didn't decode cleanly, 2 rows given: 4,294,967,295 rows were given, \
                 the most a u32 counts",
            ),
            (
                End::Data,
                None,
                "the data didn't decode cleanly, 2 rows given: its rows aren't all there",
            ),
        ] {
            let unclean = Error::Unclean {
                pixels: vec![0x5a; 4],
                decoded: came_to(2, 3, end, false),
                fault: first,
            };
            assert_eq!(unclean.to_string(), message);
            assert!(core::error::Error::source(&unclean).is_none());
        }
        assert!(core::error::Error::source(&Error::Refused(Refused::Format)).is_none());

        for (cap, message) in [
            (Cap::Output, "the output cap was reached"),
            (Cap::Working, "the working cap was reached"),
            (
                Cap::Rows,
                "4,294,967,295 rows were given, the most a u32 counts",
            ),
        ] {
            assert_eq!(cap.to_string(), message);
            assert_eq!(End::Cap(cap).to_string(), message);
        }
        for (end, message) in [
            (End::EndOfBlock, "ended at the end-of-block pattern"),
            (End::Rows, "ended at the rows stated"),
            (End::Data, "ended at the data's end"),
            (
                End::Fault(pass),
                "a pass code with nothing to pass, in row 1 at bit 9",
            ),
            (End::Unfinished, "not yet finished"),
        ] {
            assert_eq!(end.to_string(), message);
        }

        // From `decode` itself: a pass code with nothing to pass, which
        // loses nothing, a V(0), then eight zeros and a one, which end
        // decoding; and one row, in the singular.
        let params = sixteen().with_rows(3);
        let unclean = decode(&[0x18, 0x07, 0xf8], &params, &Options::DEFAULT).unwrap_err();
        assert_eq!(
            unclean.to_string(),
            "the data didn't decode cleanly, 2 rows given: a pass code with nothing to pass, \
             in row 0 at bit 0; then bits that are no code word, in row 2 at bit 5"
        );
        let unclean = decode(&[0x80, 0x40], &sixteen(), &Options::DEFAULT).unwrap_err();
        assert_eq!(
            unclean.to_string(),
            "the data didn't decode cleanly, 1 row given: bits that are no code word, in \
             row 1 at bit 1"
        );
        let none = Error::Unclean {
            pixels: vec![],
            decoded: came_to(0, 0, End::Cap(Cap::Output), false),
            fault: None,
        };
        assert_eq!(
            none.to_string(),
            "the data didn't decode cleanly, 0 rows given: the output cap was reached"
        );
    }

    /// A decoder gives its sink back when it's finished, with every fault
    /// it took, and shows it between rows; `finish` gives the same
    /// `Decoded` and drops it.
    #[test]
    fn a_decoder_gives_its_sink_back() {
        // A pass with nothing to pass, a white row, then no code.
        let data = [0x18, 0x07, 0xf8];
        let params = sixteen().with_rows(3);
        let pass = fault(FaultKind::Pass, 0, 0);
        let no_code = fault(FaultKind::Code, 2, 5);
        let options = Options::DEFAULT;
        let mut decoder = Decoder::with_sink(&data, &params, &options, Vec::new()).unwrap();
        assert_eq!(decoder.sink(), &[]);
        assert!(decoder.next_row().is_some());
        assert_eq!(decoder.sink(), &[pass]);
        while decoder.next_row().is_some() {}
        let (decoded, faults) = decoder.finish_with_sink();
        assert_eq!(decoded, came_to(2, 1, End::Fault(no_code), false));
        assert_eq!(faults, [pass, no_code]);

        let mut decoder = Decoder::with_sink(&data, &params, &options, None).unwrap();
        while decoder.next_row().is_some() {}
        assert_eq!(decoder.sink(), &Some(pass));
        assert_eq!(decoder.finish(), decoded);
    }

    /// After the last row stated, each code of a promised pattern is looked
    /// for in 32 bits and no further: up to 20 fill zeros before either are
    /// taken with it, and past that, with fewer than eleven zeros before a
    /// one, or with zeros to the data's end, the pattern isn't next and
    /// nothing is read, whatever the zeros' count.
    #[test]
    fn the_pattern_after_the_rows_stated_is_looked_for_in_32_bits_a_code() {
        let params = sixteen().with_rows(3);
        // `PAGE`'s rows, `before` zeros, a code, `between` zeros, a code.
        let block = |before: u32, between: u32| {
            let mut stream = Stream::new();
            stream.v(0).h().run(true, 2).run(false, 4).h().run(true, 6);
            stream.run(false, 4).v(0).v(0).v(0).v(0);
            assert_eq!(stream.at(), ROWS_END);
            stream.zeros(before).code(END_OF_LINE);
            stream.zeros(between).code(END_OF_LINE);
            (stream.at(), stream.bytes())
        };
        for (before, between) in [(0, 0), (7, 0), (0, 4), (20, 0), (0, 20), (20, 20)] {
            let (end, data) = block(before, between);
            let got = read_as(&data, &params);
            let what = format!("{before} {between}");
            let read = end.div_ceil(8) as usize;
            assert_eq!(got.pixels, PAGE, "{what}");
            assert_eq!(
                got.decoded,
                came_to(3, read, End::EndOfBlock, true),
                "{what}"
            );
            assert_eq!(got.faults, [], "{what}");
        }
        for (before, between) in [(21, 0), (0, 21), (40, 0), (0, 500), (5000, 5000)] {
            let (_, data) = block(before, between);
            let got = read_as(&data, &params);
            let what = format!("{before} {between}");
            assert_eq!(got.pixels, PAGE, "{what}");
            assert_eq!(got.decoded, came_to(3, 4, End::Rows, true), "{what}");
            assert_eq!(
                got.faults,
                [fault(FaultKind::DataAfterRows, 3, ROWS_END)],
                "{what}"
            );
            // With no count stated the zeros are read, and the pattern.
            let unstated = read_as(&data, &sixteen());
            assert_eq!(unstated.decoded.end, End::EndOfBlock, "{what}");
            assert_eq!(unstated.decoded.read, data.len(), "{what}");
        }
        // Ten zeros then a one are no end-of-line code, in either place.
        for short in [0, 1] {
            let mut stream = Stream::new();
            stream.v(0).h().run(true, 2).run(false, 4).h().run(true, 6);
            stream.run(false, 4).v(0).v(0).v(0).v(0);
            for code in 0..2 {
                if code == short {
                    stream.zeros(10).ones(1);
                } else {
                    stream.code(END_OF_LINE);
                }
            }
            let got = read_as(&stream.bytes(), &params);
            assert_eq!(got.decoded, came_to(3, 4, End::Rows, true), "{short}");
            assert_eq!(
                got.faults,
                [fault(FaultKind::DataAfterRows, 3, ROWS_END)],
                "{short}"
            );
        }
        // Zeros to the data's end, a megabyte of them, are data after the
        // rows like any other, none of them read.
        let zeros_after = [&WITHOUT[..], &vec![0; 1 << 20][..]].concat();
        let got = read_as(&zeros_after, &params);
        assert_eq!(got.decoded, came_to(3, 4, End::Rows, true));
        assert_eq!(got.faults, [fault(FaultKind::DataAfterRows, 3, ROWS_END)]);
    }

    /// `Debug` of every type of the decoder's prints counts and places,
    /// never a byte of the data nor a pixel.
    #[test]
    fn debug_holds_no_byte_of_the_data_nor_a_pixel() {
        let params = sixteen().with_rows(3);
        let mut decoder = Decoder::new(&WITH_PATTERN, &params, &Options::DEFAULT).unwrap();
        let row = decoder.next_row().unwrap();
        assert_eq!(
            format!("{row:?}"),
            "Row { index: 0, stride: 2, replacement: false }"
        );
        assert_eq!(
            format!("{decoder:?}"),
            format!("Decoder {{ params: {params:?}, data: 7 bytes, bits_read: 1, rows: 1, .. }}")
        );
        let decoded = decoder.finish();
        assert_eq!(
            format!("{decoded:?}"),
            "Decoded { rows: 1, read: 1, end: Unfinished, replaced: 0, \
             max_consecutive_replaced: 0, complete: false }"
        );
        let unclean = Error::Unclean {
            pixels: vec![0x5a; 4],
            decoded,
            fault: Some(fault(FaultKind::Pass, 0, 0)),
        };
        assert_eq!(
            format!("{unclean:?}"),
            "Unclean { pixels: 4 bytes, decoded: Decoded { rows: 1, read: 1, end: Unfinished, \
             replaced: 0, max_consecutive_replaced: 0, complete: false }, \
             fault: Some(Fault { kind: Pass, row: 0, bit: 0 }) }"
        );
        assert_eq!(
            format!("{:?}", Error::Refused(Refused::Columns)),
            "Refused(Columns)"
        );
        assert_eq!(
            format!("{:?}", Options::DEFAULT),
            "Options { limits: Limits { output: 268435456, working: 16777216 }, damaged_rows: 0, \
             damaged_row_policy: DamagedRowPolicy { replacement: PreviousIfSoundElseWhite, \
             scope: Total }, reading: Strict }"
        );
        assert_eq!(
            format!("{:?}", Options::DEFAULT.with_reading(Reading::Tiff).reading),
            "Tiff"
        );
        assert_eq!(
            format!(
                "{:?}",
                Options::DEFAULT.with_reading(Reading::Pdfium).reading
            ),
            "Pdfium"
        );
        assert_eq!(
            format!("{:?}", End::Fault(fault(FaultKind::Code, 2, 7))),
            "Fault(Fault { kind: Code, row: 2, bit: 7 })"
        );
        assert_eq!(format!("{:?}", End::Cap(Cap::Working)), "Cap(Working)");
        let wrong = WrongLength {
            expected: 2,
            actual: 3,
        };
        assert_eq!(
            format!("{wrong:?}"),
            "WrongLength { expected: 2, actual: 3 }"
        );
    }

    /// The defaults, and each `with_` setting its cap alone.
    #[test]
    fn the_caps_default_and_are_set_one_at_a_time() {
        assert_eq!(Limits::DEFAULT.output, 256 << 20);
        assert_eq!(Limits::DEFAULT.working, 16 << 20);
        assert_eq!(Limits::default(), Limits::DEFAULT);
        assert_eq!(Options::default(), Options::DEFAULT);
        assert_eq!(Options::DEFAULT.limits, Limits::DEFAULT);
        let set = Limits::DEFAULT.with_output(5).with_working(9);
        assert_eq!((set.output, set.working), (5, 9));
        assert_eq!(Limits::DEFAULT.with_output(5).working, 16 << 20);
        assert_eq!(Limits::DEFAULT.with_working(9).output, 256 << 20);
        assert_eq!(Options::new(set).limits, set);
        // The strict reading by default, and the reading set alone.
        assert_eq!(Reading::default(), Reading::Strict);
        assert_eq!(Options::DEFAULT.reading, Reading::Strict);
        assert_eq!(Options::new(set).reading, Reading::Strict);
        let pdfium = Options::new(set)
            .with_damaged_rows(3)
            .with_reading(Reading::Pdfium);
        assert_eq!(pdfium.reading, Reading::Pdfium);
        assert_eq!((pdfium.limits, pdfium.damaged_rows), (set, 3));

        // Fitted caps (`with_rows`, `for_params`) and the input byte guard.
        let unstated = Params::group4(65_535, Polarity::BlackIs1);
        assert_eq!(Limits::for_params(&unstated), Limits::DEFAULT);
        assert_eq!(Options::for_params(&unstated), Options::DEFAULT);

        let zero = unstated.with_rows(0).with_end_of_block(false);
        assert_eq!(Limits::for_params(&zero).output, 0);
        assert_eq!(
            scan(&[0xff], &zero, &Options::for_params(&zero)).unwrap(),
            came_to(0, 0, End::Rows, true)
        );
        let zero_eob = unstated.with_rows(0);
        let eob = Stream::new().code(END_OF_LINE).code(END_OF_LINE).bytes();
        assert_eq!(
            scan(&eob, &zero_eob, &Options::for_params(&zero_eob)).unwrap(),
            came_to(0, eob.len(), End::EndOfBlock, true)
        );

        let max_pdfium = unstated.with_rows(65_535);
        assert_eq!(Limits::for_params(&max_pdfium).output, 65_535 * 8_192);
        let ones = vec![0xff; 9_000];
        let opts = Options::for_params(&max_pdfium).with_reading(Reading::Pdfium);
        assert_eq!(
            scan(&ones, &max_pdfium, &opts).unwrap(),
            came_to(65_535, 8_192, End::Rows, true)
        );

        // Above `u32::MAX` row bytes (`524,289 * 8,192 = 4,294,975,488 > u32::MAX`),
        // exact on 32-bit and 64-bit targets alike.
        let tall_rows = 524_289_u32;
        let tall = unstated.with_rows(tall_rows).with_end_of_block(false);
        let fitted = Options::for_params(&tall);
        assert_eq!(fitted.limits.output, 4_294_975_488);
        assert!(fitted.limits.output > u64::from(u32::MAX));
        let tall_ones = vec![0xff; (tall_rows as usize).div_ceil(8)];
        assert_eq!(
            scan(&tall_ones, &tall, &fitted).unwrap(),
            came_to(tall_rows, tall_ones.len(), End::Rows, true)
        );
        let u32_capped = Options::new(Limits::DEFAULT.with_output(u64::from(u32::MAX)));
        assert_eq!(
            scan(&tall_ones, &tall, &u32_capped).unwrap(),
            came_to(524_287, 65_536, End::Cap(Cap::Output), false)
        );

        let widest = Params::group4(u32::MAX, Polarity::BlackIs1);
        assert_eq!(
            Limits::DEFAULT.with_rows(&widest, u32::MAX).output,
            u64::from(u32::MAX) * (1 << 29)
        );

        assert_eq!(MAX_INPUT_BYTES, (1u64 << 61) - 17);
        assert!(accepts_input_len(0));
        assert!(accepts_input_len(MAX_INPUT_BYTES));
        assert!(!accepts_input_len(MAX_INPUT_BYTES + 1));
        assert!(!accepts_input_len(u64::MAX / 8));
        assert!(!accepts_input_len(u64::MAX));
    }

    /// Small xorshift steps, the seeded inputs' source.
    fn step(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    /// Code words a seed chooses, written one after another: vertical,
    /// pass and horizontal codes with runs of any length to past the
    /// width, end-of-line codes, fill and pads, the extension prefixes, and
    /// bits of no pattern.
    fn words(seed: &mut u64, columns: u32, count: u64) -> Vec<u8> {
        let mut stream = Stream::new();
        for _ in 0..count {
            let pick = step(seed);
            let len = (pick >> 8) as u32 % (columns + 3);
            match pick % 16 {
                0..=4 => {
                    stream.v((pick >> 4) as i8 % 4 * if pick & 8 == 0 { 1 } else { -1 });
                }
                5 => {
                    stream.pass();
                }
                6..=8 => {
                    stream.h().run(pick & 16 == 0, len);
                    stream.run(pick & 32 == 0, len / 2);
                }
                9 => {
                    stream.code(END_OF_LINE);
                }
                10 => {
                    stream.zeros(1 + (pick >> 4) as u32 % 14);
                }
                11 => {
                    stream.pad();
                }
                12 => {
                    stream.bits(0b000_0001, 7).bits(pick >> 4 & 7, 3);
                }
                13 => {
                    stream.bits(0b0_0000_0001, 9).bits(pick >> 4 & 7, 3);
                }
                _ => {
                    stream.bits(pick >> 4, 1 + (pick >> 40) as u32 % 16);
                }
            }
        }
        stream.bytes()
    }

    /// The promises on seeded inputs: blocks the encoder writes, as a
    /// writer that frames them would, each cut, flipped or run on; code
    /// words of every kind; and bytes of no pattern; under parameters and
    /// caps of every kind. Each holds every call to the one answer and that
    /// answer to its bounds, and the promises that compare one decode with
    /// another ([`promises`]): the other polarity, the rows before a fault
    /// that ended decoding, and bytes after a decode that met its data's
    /// end. The run reaches every end but the rows' cap and an unfinished
    /// one, every kind of fault, and blocks of more than 8 rows.
    #[test]
    fn the_promises_hold_on_seeded_inputs() {
        let mut seed = 0x5eed_0fde_c0de_u64;
        let mut ends = Vec::new();
        let mut kinds = Vec::new();
        let mut most_rows = 0;
        for i in 0..4000u32 {
            let pick = step(&mut seed);
            let columns = match pick % 8 {
                0 => [63, 64, 65, 127, 128, 129][(pick >> 3) as usize % 6],
                _ => 1 + (pick >> 3) as u32 % 40,
            };
            let polarity = Polarity::from_black_is_1(pick >> 10 & 1 == 0);
            let mut params = Params::group4(columns, polarity)
                .with_end_of_block(pick >> 11 & 3 != 0)
                .with_end_of_line(pick >> 13 & 3 == 0);
            if pick >> 15 & 3 == 0 {
                params = params.with_align(Align::RowStart);
            }
            let stride = params.stride();
            let rows = (pick >> 17) as usize % 14;
            let data = match i % 4 {
                0 | 1 => {
                    let mut pixels = noise(&mut seed, rows * stride);
                    for byte in pixels.iter_mut().skip(pick as usize >> 30 & 1) {
                        if !step(&mut seed).is_multiple_of(3) {
                            *byte = if *byte & 1 == 0 { 0 } else { 0xff };
                        }
                    }
                    let align = params.align == Align::RowStart;
                    let eols = params.end_of_line;
                    let mut block =
                        framed(&pixels, columns, polarity, align, eols, params.end_of_block);
                    match pick >> 32 & 7 {
                        0 if !block.is_empty() => {
                            let bit = step(&mut seed) % (block.len() as u64 * 8);
                            block = cut_at(&block, bit);
                        }
                        1 if !block.is_empty() => {
                            let bit = step(&mut seed) % (block.len() as u64 * 8);
                            block[(bit / 8) as usize] ^= 0x80 >> (bit % 8);
                        }
                        2 => block.extend(noise(&mut seed, 3)),
                        _ => {}
                    }
                    match pick >> 35 & 3 {
                        0 => params.rows = Some(rows as u32),
                        1 => params.rows = Some((pick >> 37) as u32 % 16),
                        _ => {}
                    }
                    block
                }
                2 => {
                    if pick >> 35 & 1 == 0 {
                        params.rows = Some((pick >> 37) as u32 % 6);
                    }
                    words(&mut seed, columns, (pick >> 40) % 40)
                }
                _ => noise(&mut seed, (pick >> 40) as usize % 24),
            };
            let limits = match pick >> 45 & 7 {
                0 => Limits::DEFAULT.with_rows(&params, (pick >> 48) as u32 % 6),
                1 => Limits::DEFAULT.with_working(8 * ((pick >> 48) as usize % 6)),
                _ => Limits::DEFAULT,
            };
            let options = Options::new(limits);
            let after = noise(&mut seed, 1 + (pick >> 50) as usize % 4);
            let got = promises(&data, &params, &options, &after);
            ends.push(got.decoded.end);
            kinds.extend(got.faults.iter().map(|f| f.kind));
            most_rows = most_rows.max(got.decoded.rows);
        }
        for end in [
            End::EndOfBlock,
            End::Rows,
            End::Data,
            End::Cap(Cap::Output),
            End::Cap(Cap::Working),
        ] {
            assert!(ends.contains(&end), "{end:?} never reached");
        }
        assert!(ends.iter().any(|end| matches!(end, End::Fault(_))));
        for (kind, ..) in KINDS {
            assert!(kinds.contains(&kind), "{kind:?} never met");
        }
        assert!(most_rows > 8, "{most_rows} rows at most");
    }
}
