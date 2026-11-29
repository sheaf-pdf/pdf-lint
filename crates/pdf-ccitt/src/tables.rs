//! Every table the coders use, built by `const fn` from the code words in
//! `codes` and checked as the crate is compiled, so that a mistyped word
//! doesn't build.
//!
//! For encoding: each color's run codes by run length, and the mode codes.
//! For decoding: the mode codes by the next [`MODE_BITS`] bits, and each
//! color's run codes by the next [`RUN_BITS`], through a root table and
//! sub-tables behind one lookup a color ([`white_run`], [`black_run`]).
//! The decode tables are total: every window of bits gives a code or the
//! zeros that begin none, never "no such code".

use crate::codes::{self, Code, MAX_LEN, Mode};

/// The bits a run lookup takes: the longest run code's.
pub(crate) const RUN_BITS: u32 = MAX_LEN;

/// The bits a mode lookup takes: the longest mode code's, and the
/// two-dimensional extension prefix's.
pub(crate) const MODE_BITS: u32 = 7;

/// A run length and its code.
type Run = (u16, Code);

/// The run codes of a color: 64 terminating codes, 27 make-up codes and
/// the 13 that both colors share (T.4, Tables 2, 3a and 3b).
const RUN_CODES: usize = 104;

/// No code, the value of a slot not yet filled.
const NONE: Code = Code { bits: 0, len: 0 };

/// A color's run codes, as one list: its terminating codes, its make-up
/// codes, then the shared make-up codes, each in its table's order.
const fn runs(terminating: &[(u16, &[u8])], make_up: &[(u16, &[u8])]) -> [Run; RUN_CODES] {
    let shared = codes::SHARED_MAKE_UP;
    assert!(
        terminating.len() + make_up.len() + shared.len() == RUN_CODES,
        "a color's run codes aren't 104"
    );
    let mut list = [(0, NONE); RUN_CODES];
    let mut i = 0;
    while i < RUN_CODES {
        let (run, digits) = if i < terminating.len() {
            terminating[i]
        } else if i < terminating.len() + make_up.len() {
            make_up[i - terminating.len()]
        } else {
            shared[i - terminating.len() - make_up.len()]
        };
        list[i] = (run, codes::code(digits));
        i += 1;
    }
    list
}

const WHITE_RUNS: [Run; RUN_CODES] = runs(codes::WHITE_TERMINATING, codes::WHITE_MAKE_UP);
const BLACK_RUNS: [Run; RUN_CODES] = runs(codes::BLACK_TERMINATING, codes::BLACK_MAKE_UP);

// The run lengths are the tables' own: Table 2's row `i` is the run `i`,
// Table 3a's row `i` the run 64 (i + 1), and Table 3b's go on from 1792 by
// 64 to 2560 (T.4, Tables 2, 3a and 3b).
const _: () = {
    rows_are_their_runs(codes::WHITE_TERMINATING, codes::WHITE_MAKE_UP);
    rows_are_their_runs(codes::BLACK_TERMINATING, codes::BLACK_MAKE_UP);
    let shared = codes::SHARED_MAKE_UP;
    assert!(shared.len() == 13, "Table 3b's rows aren't 13");
    let mut i = 0;
    while i < shared.len() {
        assert!(
            shared[i].0 as usize == 1792 + 64 * i,
            "a row of Table 3b isn't its run"
        );
        i += 1;
    }
    assert!(shared[12].0 == 2560, "Table 3b doesn't end at 2560");
};

/// Asserts that a color's terminating rows are the runs 0 to 63 and its
/// make-up rows the runs 64 to 1728 by 64, in order.
const fn rows_are_their_runs(terminating: &[(u16, &[u8])], make_up: &[(u16, &[u8])]) {
    assert!(terminating.len() == 64, "Table 2's rows aren't 64 a color");
    let mut i = 0;
    while i < terminating.len() {
        assert!(
            terminating[i].0 as usize == i,
            "a row of Table 2 isn't its run"
        );
        i += 1;
    }
    assert!(make_up.len() == 27, "Table 3a's rows aren't 27 a color");
    let mut i = 0;
    while i < make_up.len() {
        assert!(
            make_up[i].0 as usize == 64 * (i + 1),
            "a row of Table 3a isn't its run"
        );
        i += 1;
    }
}

// Each color's 104 run codes are 2 to 13 bits long and prefix-free, and
// their Kraft sum is 255/256: what's missing is the 1/256 that begins with
// eight zeros, where no run code is (the bound below). So every window of
// 13 bits begins with exactly one run code or with eight zeros.
//
// Every code has a one. No run code has more than 7 leading or 3 trailing
// zeros, and no mode code, nor the two-dimensional extension prefix, more
// than 6 leading or 1 trailing. A two-dimensional row sets modes beside
// runs, so across code words set one after another, within a row and from
// a row to the next where rows aren't padded, at most ten zeros run, and
// there eleven zeros begin an end-of-line code alone (T.4, 4.1.2).
//
// Where each row starts on a byte, the bound doesn't hold across rows: up
// to seven pad bits come before a row and join its first code's leading
// zeros, so after a code that ends in three zeros as many as seventeen
// zeros run with no end-of-line code among them. A reader of such rows
// skips to the byte before it looks for an end-of-line code.
//
// The one-dimensional extension prefix, eight zeros and a one, is outside
// the bound: after a code that ends in three zeros it reads as an
// end-of-line code, which T.4's Table 4, Note 4, cautions of. It begins
// uncompressed mode, which nothing here writes.
//
// The nine mode codes and the two-dimensional extension prefix are
// prefix-free with a Kraft sum of 127/128, the 1/128 missing being seven
// zeros: every window of 7 bits begins with exactly one of them or is
// seven zeros.
const _: () = {
    let white = codes_of(&WHITE_RUNS);
    let black = codes_of(&BLACK_RUNS);
    let modes = mode_codes();
    assert!(lengths_within(&white, 2, 13), "a white run code's length");
    assert!(lengths_within(&black, 2, 13), "a black run code's length");
    assert!(prefix_free(&white), "white's run codes aren't prefix-free");
    assert!(prefix_free(&black), "black's run codes aren't prefix-free");
    assert!(
        kraft(&white, RUN_BITS) == 255 << (RUN_BITS - 8),
        "white's run codes don't sum to 255/256"
    );
    assert!(
        kraft(&black, RUN_BITS) == 255 << (RUN_BITS - 8),
        "black's run codes don't sum to 255/256"
    );
    assert!(zeros_within(&white, 7, 3), "a white run code's zeros");
    assert!(zeros_within(&black, 7, 3), "a black run code's zeros");

    assert!(codes::MODES.len() == 9, "Table 4's mode codes aren't 9");
    assert!(lengths_within(&modes, 1, MODE_BITS), "a mode code's length");
    assert!(prefix_free(&modes), "the mode codes aren't prefix-free");
    assert!(
        kraft(&modes, MODE_BITS) == 127,
        "the mode codes don't sum to 127/128"
    );
    assert!(zeros_within(&modes, 6, 1), "a mode code's zeros");

    let one_d = codes::code(codes::EXTENSION_1D);
    assert!(
        one_d.len == 9 && one_d.bits == 1,
        "the one-dimensional extension prefix isn't eight zeros and a one"
    );
    assert!(
        END_OF_LINE.len == 12 && END_OF_LINE.bits == 1,
        "the end-of-line code isn't eleven zeros and a one"
    );
};

/// The codes of a list, without their runs.
const fn codes_of<const N: usize>(list: &[Run; N]) -> [Code; N] {
    let mut codes = [NONE; N];
    let mut i = 0;
    while i < N {
        codes[i] = list[i].1;
        i += 1;
    }
    codes
}

/// Table 4's nine mode codes and the two-dimensional extension prefix.
const fn mode_codes() -> [Code; 10] {
    let mut list = [codes::code(codes::EXTENSION_2D); 10];
    let mut i = 0;
    while i < codes::MODES.len() {
        list[i] = codes::code(codes::MODES[i].1);
        i += 1;
    }
    list
}

/// Whether every code of `list` is `min` to `max` bits long.
const fn lengths_within(list: &[Code], min: u32, max: u32) -> bool {
    let mut i = 0;
    while i < list.len() {
        let len = list[i].len as u32;
        if len < min || len > max {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether `a` begins `b`: `b` is at least as long, and its first bits are
/// `a`'s.
const fn begins(a: Code, b: Code) -> bool {
    a.len <= b.len && b.bits >> (b.len - a.len) == a.bits
}

/// Whether no code of `list` begins another.
const fn prefix_free(list: &[Code]) -> bool {
    let mut i = 0;
    while i < list.len() {
        let mut j = 0;
        while j < list.len() {
            if i != j && begins(list[i], list[j]) {
                return false;
            }
            j += 1;
        }
        i += 1;
    }
    true
}

/// The Kraft sum of `list`, in units of 2^-`width`: the windows of `width`
/// bits that begin with one of its codes, counted once for each.
const fn kraft(list: &[Code], width: u32) -> u32 {
    let mut sum = 0;
    let mut i = 0;
    while i < list.len() {
        sum += 1 << (width - list[i].len as u32);
        i += 1;
    }
    sum
}

/// Whether every code of `list` has a one, and none begins with more than
/// `leading` zeros or ends with more than `trailing`.
const fn zeros_within(list: &[Code], leading: u32, trailing: u32) -> bool {
    let mut i = 0;
    while i < list.len() {
        let Code { bits, len } = list[i];
        if bits == 0 {
            return false;
        }
        let first = len as u32 - (u16::BITS - bits.leading_zeros());
        if first > leading || bits.trailing_zeros() > trailing {
            return false;
        }
        i += 1;
    }
    true
}

/// A color's run codes for the encoder, by run length.
pub(crate) struct RunCodes {
    /// The terminating code of each run of 0 to 63.
    pub(crate) terminating: [Code; 64],
    /// The make-up code of each run of 64 `n`, at `n`, from 1 to 40. At 0,
    /// no code (its length is 0).
    pub(crate) make_up: [Code; 41],
}

/// The encoder's table of a color's run codes, each slot filled once.
const fn run_codes(list: &[Run; RUN_CODES]) -> RunCodes {
    let mut codes = RunCodes {
        terminating: [NONE; 64],
        make_up: [NONE; 41],
    };
    let mut i = 0;
    while i < RUN_CODES {
        let (run, code) = list[i];
        let run = run as usize;
        let slot = if run < 64 {
            &mut codes.terminating[run]
        } else {
            assert!(run.is_multiple_of(64), "a make-up code's run isn't 64 n");
            assert!(run <= 2560, "a make-up code's run past 2560");
            &mut codes.make_up[run / 64]
        };
        assert!(slot.len == 0, "two codes for one run");
        *slot = code;
        i += 1;
    }
    let mut run = 0;
    while run < 64 {
        assert!(codes.terminating[run].len != 0, "a run without its code");
        run += 1;
    }
    let mut n = 1;
    while n < 41 {
        assert!(codes.make_up[n].len != 0, "a run without its code");
        n += 1;
    }
    codes
}

/// White's run codes, by run length.
pub(crate) static WHITE_ENCODE: RunCodes = run_codes(&WHITE_RUNS);

/// Black's run codes, by run length.
pub(crate) static BLACK_ENCODE: RunCodes = run_codes(&BLACK_RUNS);

/// The code of `mode`, which Table 4 has once.
const fn mode_code(mode: Mode) -> Code {
    let mut found = NONE;
    let mut i = 0;
    while i < codes::MODES.len() {
        let (each, digits) = codes::MODES[i];
        let same = match (each, mode) {
            (Mode::Pass, Mode::Pass) | (Mode::Horizontal, Mode::Horizontal) => true,
            (Mode::Vertical(a), Mode::Vertical(b)) => a == b,
            _ => false,
        };
        if same {
            assert!(found.len == 0, "a mode with two codes");
            found = codes::code(digits);
        }
        i += 1;
    }
    assert!(found.len != 0, "a mode without its code");
    found
}

/// The pass mode's code.
pub(crate) const PASS: Code = mode_code(Mode::Pass);

/// The horizontal mode's code, which two run codes follow.
pub(crate) const HORIZONTAL: Code = mode_code(Mode::Horizontal);

/// The vertical modes' codes, the code of `a1b1` at `a1b1 + 3`.
pub(crate) const VERTICAL: [Code; 7] = {
    let mut codes = [NONE; 7];
    let mut i = 0;
    while i < 7 {
        codes[i] = mode_code(Mode::Vertical(i as i8 - 3));
        i += 1;
    }
    codes
};

/// The end-of-line code (T.4, 4.1.2).
pub(crate) const END_OF_LINE: Code = codes::code(codes::END_OF_LINE);

/// Puts `entry` in each slot of `table` from `start` whose `width` bits
/// begin with `code`, and marks it in `filled`, which it mustn't be yet.
const fn fill<T: Copy>(
    table: &mut [T],
    filled: &mut [bool],
    start: usize,
    code: Code,
    width: u32,
    entry: T,
) {
    let len = code.len as u32;
    assert!(len <= width, "a code longer than its table's window");
    let first = start + ((code.bits as usize) << (width - len));
    let mut i = 0;
    while i < 1 << (width - len) {
        assert!(!filled[first + i], "a decode table's slot filled twice");
        table[first + i] = entry;
        filled[first + i] = true;
        i += 1;
    }
}

/// Whether every slot is filled.
const fn all(filled: &[bool]) -> bool {
    let mut i = 0;
    while i < filled.len() {
        if !filled[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// What a mode lookup gives for the next [`MODE_BITS`] bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModeCode {
    /// One of the nine mode codes, `len` bits long.
    Mode { mode: Mode, len: u8 },
    /// The two-dimensional extension prefix, its three bits after it.
    Extension,
    /// Seven zeros, which begin no mode code: an end-of-line code, the
    /// one-dimensional extension prefix, or no code.
    Zeros,
}

// A mode table's entry is a byte: what it is in the high four bits, the
// code's length in the low four. Seven zeros are the byte 0.
const MODE_ZEROS: u8 = 0;
const MODE_PASS: u8 = 1;
const MODE_HORIZONTAL: u8 = 2;
const MODE_EXTENSION: u8 = 3;
/// A vertical mode's `a1b1` plus this, 4 to 10.
const MODE_VERTICAL: u8 = 7;

/// The decoder's mode table, by the next [`MODE_BITS`] bits: each mode
/// code, the extension prefix and the seven zeros each fill their slots,
/// every slot once.
const fn mode_table() -> [u8; 1 << MODE_BITS] {
    let mut table = [MODE_ZEROS; 1 << MODE_BITS];
    let mut filled = [false; 1 << MODE_BITS];
    let mut i = 0;
    while i < codes::MODES.len() {
        let (mode, digits) = codes::MODES[i];
        let code = codes::code(digits);
        let kind = match mode {
            Mode::Pass => MODE_PASS,
            Mode::Horizontal => MODE_HORIZONTAL,
            Mode::Vertical(a1b1) => {
                assert!(-3 <= a1b1 && a1b1 <= 3, "a vertical mode past 3");
                (MODE_VERTICAL as i8 + a1b1) as u8
            }
        };
        fill(
            &mut table,
            &mut filled,
            0,
            code,
            MODE_BITS,
            kind << 4 | code.len,
        );
        i += 1;
    }
    let extension = codes::code(codes::EXTENSION_2D);
    let entry = MODE_EXTENSION << 4 | extension.len;
    fill(&mut table, &mut filled, 0, extension, MODE_BITS, entry);
    let zeros = Code { bits: 0, len: 7 };
    fill(&mut table, &mut filled, 0, zeros, MODE_BITS, MODE_ZEROS);
    assert!(all(&filled), "a slot of the mode table not filled");
    table
}

static MODE_DECODE: [u8; 1 << MODE_BITS] = mode_table();

/// The mode code, the extension prefix or the zeros that `window`, the
/// next [`MODE_BITS`] bits, begins with. Bits above them are ignored.
// Only the tests and the fuzz module look codes up yet: the decoder, which
// will, takes the allowance off, here and on the two run lookups below. The
// decode tables and their builders are used through these three.
#[cfg_attr(not(any(test, fuzzing)), allow(dead_code))]
#[inline]
pub(crate) fn mode(window: u32) -> ModeCode {
    let entry = MODE_DECODE[(window & ((1 << MODE_BITS) - 1)) as usize];
    let len = entry & 0xf;
    match entry >> 4 {
        MODE_ZEROS => ModeCode::Zeros,
        MODE_PASS => ModeCode::Mode {
            mode: Mode::Pass,
            len,
        },
        MODE_HORIZONTAL => ModeCode::Mode {
            mode: Mode::Horizontal,
            len,
        },
        MODE_EXTENSION => ModeCode::Extension,
        kind => ModeCode::Mode {
            mode: Mode::Vertical(kind as i8 - MODE_VERTICAL as i8),
            len,
        },
    }
}

/// What a run lookup gives for the next [`RUN_BITS`] bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunCode {
    /// A terminating code, `len` bits long: the run ends with it.
    Terminating { run: u16, len: u8 },
    /// A make-up code, `len` bits long: more of the run follows, in a
    /// terminating code or another make-up code (T.4, 4.1.1, and the note
    /// to Table 3b).
    MakeUp { run: u16, len: u8 },
    /// Eight zeros, which begin no run code: an end-of-line code, the
    /// one-dimensional extension prefix, or no code.
    Zeros,
}

// A run table's entry is a `u16`. A code's is its run above its length,
// `run << 4 | len`, the length 2 to 13. Eight zeros are 0. A link to a
// sub-table has 15 where a length would be, the bits the sub-table is
// looked up by above it (3 bits), and its first slot above them (9 bits).
const RUN_ZEROS: u16 = 0;
const LINK: u16 = 0xf;

/// The eight zeros that begin no run code.
const EIGHT_ZEROS: Code = Code { bits: 0, len: 8 };

/// A run table's entry for the `i`th code of `list`, or for the eight
/// zeros after the last.
const fn run_entry(list: &[Run; RUN_CODES], i: usize) -> (Code, u16) {
    if i == RUN_CODES {
        return (EIGHT_ZEROS, RUN_ZEROS);
    }
    let (run, code) = list[i];
    assert!(run < 1 << 12, "a run too long for its entry");
    (code, run << 4 | code.len as u16)
}

/// A color's run table for the decoder: a root table by the first
/// `log2(ROOT)` of the next [`RUN_BITS`] bits, each entry a code, the eight
/// zeros, or a link to a sub-table of `sub` by as many of the bits after
/// as its longest code needs.
pub(crate) struct RunTable<const ROOT: usize, const SUB: usize> {
    root: [u16; ROOT],
    sub: [u16; SUB],
}

/// For each slot of a root table of `ROOT` slots, the bits its sub-table
/// is looked up by, or 0 for a slot that has no sub-table.
const fn sub_widths<const ROOT: usize>(list: &[Run; RUN_CODES]) -> [u32; ROOT] {
    assert!(ROOT.is_power_of_two(), "a root table of 2^n slots");
    let root_bits = ROOT.trailing_zeros();
    let mut widths = [0; ROOT];
    let mut i = 0;
    while i <= RUN_CODES {
        let (code, _) = run_entry(list, i);
        let len = code.len as u32;
        if len > root_bits {
            let slot = (code.bits >> (len - root_bits)) as usize;
            if len - root_bits > widths[slot] {
                widths[slot] = len - root_bits;
            }
        }
        i += 1;
    }
    widths
}

/// The slots the sub-tables of a root table of `ROOT` slots need together.
const fn sub_len<const ROOT: usize>(list: &[Run; RUN_CODES]) -> usize {
    let widths = sub_widths::<ROOT>(list);
    let mut len = 0;
    let mut slot = 0;
    while slot < ROOT {
        if widths[slot] != 0 {
            len += 1 << widths[slot];
        }
        slot += 1;
    }
    len
}

/// The decoder's run table of a color: its links first, in the root's
/// order, then each code and the eight zeros in their slots, every slot
/// once.
const fn run_table<const ROOT: usize, const SUB: usize>(
    list: &[Run; RUN_CODES],
) -> RunTable<ROOT, SUB> {
    let root_bits = ROOT.trailing_zeros();
    let widths = sub_widths::<ROOT>(list);
    let mut table = RunTable {
        root: [RUN_ZEROS; ROOT],
        sub: [RUN_ZEROS; SUB],
    };
    let mut root_filled = [false; ROOT];
    let mut sub_filled = [false; SUB];
    let mut starts = [0; ROOT];
    let mut next = 0;
    let mut slot = 0;
    while slot < ROOT {
        if widths[slot] != 0 {
            assert!(widths[slot] < 8, "a sub-table too wide for its link");
            assert!(next < 1 << 9, "a sub-table starts past a link's reach");
            starts[slot] = next;
            let link = (next as u16) << 7 | (widths[slot] as u16) << 4 | LINK;
            let at = Code {
                bits: slot as u16,
                len: root_bits as u8,
            };
            fill(&mut table.root, &mut root_filled, 0, at, root_bits, link);
            next += 1 << widths[slot];
        }
        slot += 1;
    }
    assert!(next == SUB, "the sub-tables aren't the length given");
    let mut i = 0;
    while i <= RUN_CODES {
        let (code, entry) = run_entry(list, i);
        let len = code.len as u32;
        if len <= root_bits {
            fill(&mut table.root, &mut root_filled, 0, code, root_bits, entry);
        } else {
            let rest = len - root_bits;
            let slot = (code.bits >> rest) as usize;
            let tail = Code {
                bits: code.bits & ((1 << rest) - 1),
                len: rest as u8,
            };
            let (start, width) = (starts[slot], widths[slot]);
            fill(&mut table.sub, &mut sub_filled, start, tail, width, entry);
        }
        i += 1;
    }
    assert!(all(&root_filled), "a slot of a root table not filled");
    assert!(all(&sub_filled), "a slot of a sub-table not filled");
    table
}

impl<const ROOT: usize, const SUB: usize> RunTable<ROOT, SUB> {
    /// The run code or the zeros that `window`, the next [`RUN_BITS`]
    /// bits, begins with. Bits above them are ignored.
    #[inline]
    fn lookup(&self, window: u32) -> RunCode {
        let window = window & ((1 << RUN_BITS) - 1);
        let rest = RUN_BITS - ROOT.trailing_zeros();
        let mut entry = self.root[(window >> rest) as usize];
        if entry & 0xf == LINK {
            let width = u32::from(entry >> 4 & 0x7);
            let start = usize::from(entry >> 7);
            let slot = (window >> (rest - width)) & ((1 << width) - 1);
            entry = self.sub[start + slot as usize];
        }
        let (run, len) = (entry >> 4, (entry & 0xf) as u8);
        if len == 0 {
            RunCode::Zeros
        } else if run < 64 {
            RunCode::Terminating { run, len }
        } else {
            RunCode::MakeUp { run, len }
        }
    }
}

/// White's root table is by 9 bits, which hold every white code but the
/// shared make-up codes.
const WHITE_ROOT: usize = 1 << 9;
const WHITE_SUB: usize = sub_len::<WHITE_ROOT>(&WHITE_RUNS);
static WHITE_DECODE: RunTable<WHITE_ROOT, WHITE_SUB> = run_table(&WHITE_RUNS);

/// Black's root table is by 7 bits, which hold its codes for runs of 1 to
/// 12.
const BLACK_ROOT: usize = 1 << 7;
const BLACK_SUB: usize = sub_len::<BLACK_ROOT>(&BLACK_RUNS);
static BLACK_DECODE: RunTable<BLACK_ROOT, BLACK_SUB> = run_table(&BLACK_RUNS);

/// The white run code, or the zeros, that `window`, the next [`RUN_BITS`]
/// bits, begins with.
#[cfg_attr(not(any(test, fuzzing)), allow(dead_code))]
#[inline]
pub(crate) fn white_run(window: u32) -> RunCode {
    WHITE_DECODE.lookup(window)
}

/// The black run code, or the zeros, that `window`, the next [`RUN_BITS`]
/// bits, begins with.
#[cfg_attr(not(any(test, fuzzing)), allow(dead_code))]
#[inline]
pub(crate) fn black_run(window: u32) -> RunCode {
    BLACK_DECODE.lookup(window)
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec::Vec;

    use super::*;
    use crate::codes::{
        BLACK_MAKE_UP, BLACK_TERMINATING, EXTENSION_1D, EXTENSION_2D, MODES, SHARED_MAKE_UP,
        WHITE_MAKE_UP, WHITE_TERMINATING, code,
    };

    type Rows = &'static [(u16, &'static [u8])];

    /// A color as the tests take it: its rows as `codes` has them, its
    /// encode table and its lookup.
    struct Color {
        name: &'static str,
        rows: [Rows; 3],
        encode: &'static RunCodes,
        lookup: fn(u32) -> RunCode,
    }

    fn colors() -> [Color; 2] {
        [
            Color {
                name: "white",
                rows: [WHITE_TERMINATING, WHITE_MAKE_UP, SHARED_MAKE_UP],
                encode: &WHITE_ENCODE,
                lookup: white_run,
            },
            Color {
                name: "black",
                rows: [BLACK_TERMINATING, BLACK_MAKE_UP, SHARED_MAKE_UP],
                encode: &BLACK_ENCODE,
                lookup: black_run,
            },
        ]
    }

    /// What the code of `run`, `len` bits long, is to decode as.
    fn decoded(run: u16, len: u8) -> RunCode {
        if run < 64 {
            RunCode::Terminating { run, len }
        } else {
            RunCode::MakeUp { run, len }
        }
    }

    /// The windows of `width` bits that begin with `code`.
    fn windows(code: Code, width: u32) -> impl Iterator<Item = u32> {
        let free = width - u32::from(code.len);
        let first = u32::from(code.bits) << free;
        first..first + (1 << free)
    }

    /// A reference lookup: a plain scan of a color's rows for the code
    /// that `window`, 13 bits, begins with. A window that begins with no
    /// code must begin with eight zeros.
    fn scan_runs(color: &Color, window: u32) -> RunCode {
        let mut found = Vec::new();
        for &(run, digits) in color.rows.iter().flat_map(|rows| rows.iter()) {
            let code = code(digits);
            if window >> (RUN_BITS - u32::from(code.len)) == u32::from(code.bits) {
                found.push(decoded(run, code.len));
            }
        }
        match found[..] {
            [] => {
                assert_eq!(window >> (RUN_BITS - 8), 0, "{window:013b} begins no code");
                RunCode::Zeros
            }
            [one] => one,
            _ => panic!("{window:013b} begins {found:?}"),
        }
    }

    /// A reference lookup: a plain scan of Table 4's rows and the extension
    /// prefix for the one that `window`, 7 bits, begins with. A window that
    /// begins with none must be seven zeros.
    fn scan_modes(window: u32) -> ModeCode {
        let mut found = Vec::new();
        for &(mode, digits) in MODES {
            let code = code(digits);
            if window >> (MODE_BITS - u32::from(code.len)) == u32::from(code.bits) {
                found.push(ModeCode::Mode {
                    mode,
                    len: code.len,
                });
            }
        }
        let extension = code(EXTENSION_2D);
        if window >> (MODE_BITS - u32::from(extension.len)) == u32::from(extension.bits) {
            found.push(ModeCode::Extension);
        }
        match found[..] {
            [] => {
                assert_eq!(window, 0, "{window:07b} begins no code");
                ModeCode::Zeros
            }
            [one] => one,
            _ => panic!("{window:07b} begins {found:?}"),
        }
    }

    #[test]
    fn each_run_code_is_what_the_encode_table_has_for_its_run() {
        for color in colors() {
            let [terminating, make_up, shared] = color.rows;
            for &(run, digits) in terminating {
                let at = &color.encode.terminating[usize::from(run)];
                assert_eq!(*at, code(digits), "{} {run}", color.name);
            }
            for &(run, digits) in make_up.iter().chain(shared) {
                let at = &color.encode.make_up[usize::from(run / 64)];
                assert_eq!(*at, code(digits), "{} {run}", color.name);
            }
            assert_eq!(color.encode.make_up[0].len, 0, "{}", color.name);
        }
    }

    #[test]
    fn each_mode_code_is_what_the_encode_tables_have() {
        for &(mode, digits) in MODES {
            let at = match mode {
                Mode::Pass => PASS,
                Mode::Horizontal => HORIZONTAL,
                Mode::Vertical(a1b1) => VERTICAL[(a1b1 + 3) as usize],
            };
            assert_eq!(at, code(digits), "{mode:?}");
        }
        assert_eq!(END_OF_LINE, code(codes::END_OF_LINE));
    }

    #[test]
    fn each_run_code_decodes_under_every_window_it_begins() {
        for color in colors() {
            for &(run, digits) in color.rows.iter().flat_map(|rows| rows.iter()) {
                let code = code(digits);
                for window in windows(code, RUN_BITS) {
                    let found = (color.lookup)(window);
                    assert_eq!(
                        found,
                        decoded(run, code.len),
                        "{} {window:013b}",
                        color.name
                    );
                }
            }
        }
    }

    #[test]
    fn each_mode_code_decodes_under_every_window_it_begins() {
        for &(mode, digits) in MODES {
            let code = code(digits);
            for window in windows(code, MODE_BITS) {
                let len = code.len;
                assert_eq!(
                    super::mode(window),
                    ModeCode::Mode { mode, len },
                    "{window:07b}"
                );
            }
        }
        for window in windows(code(EXTENSION_2D), MODE_BITS) {
            assert_eq!(super::mode(window), ModeCode::Extension, "{window:07b}");
        }
    }

    #[test]
    fn every_run_window_is_what_a_scan_of_the_rows_finds() {
        for color in colors() {
            for window in 0..1 << RUN_BITS {
                let expected = scan_runs(&color, window);
                assert_eq!(
                    (color.lookup)(window),
                    expected,
                    "{} {window:013b}",
                    color.name
                );
                // The bits above the window change nothing.
                let above = window | u32::MAX << RUN_BITS;
                assert_eq!((color.lookup)(above), expected, "{} {above:b}", color.name);
            }
        }
    }

    #[test]
    fn every_mode_window_is_what_a_scan_of_the_rows_finds() {
        for window in 0..1 << MODE_BITS {
            let expected = scan_modes(window);
            assert_eq!(super::mode(window), expected, "{window:07b}");
            let above = window | u32::MAX << MODE_BITS;
            assert_eq!(super::mode(above), expected, "{above:b}");
        }
    }

    /// The end-of-line code and the one-dimensional extension prefix begin
    /// with the zeros that begin no run code nor mode code, where a decoder
    /// looks for them.
    #[test]
    fn the_end_of_line_code_and_the_extension_prefix_read_as_zeros() {
        for digits in [codes::END_OF_LINE, EXTENSION_1D] {
            let code = code(digits);
            let bits = u32::from(code.bits) << (16 - code.len);
            for color in colors() {
                let window = bits >> (16 - RUN_BITS);
                assert_eq!((color.lookup)(window), RunCode::Zeros, "{}", color.name);
            }
            assert_eq!(super::mode(bits >> (16 - MODE_BITS)), ModeCode::Zeros);
        }
    }

    /// The decode tables together are 1,824 bytes as built here, and may be
    /// no more than 4,096.
    #[test]
    fn the_decode_tables_take_at_most_4096_bytes() {
        let size =
            size_of_val(&MODE_DECODE) + size_of_val(&WHITE_DECODE) + size_of_val(&BLACK_DECODE);
        assert!(size <= 4096, "{size} bytes");
        // The size as built: a change to it is seen here, and said above.
        assert_eq!(size, 1824);
    }
}
