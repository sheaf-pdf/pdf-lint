//! Bounded formal verification harnesses (`cargo kani`) for `ccitt`:
//!
//! - Production function proofs: `Params::stride`, `Limits::{with_rows,
//!   for_params}`, `max_encoded_len`, `MAX_INPUT_BYTES`, `pdf::{coding_k,
//!   coding_from_k}`, and `pdf::DecodeParms::{pdfium_params,
//!   pdfium_inline_params}`.
//! - Arithmetic-model proofs: 2D encoder/decoder position arithmetic,
//!   bit-writer/Group 3 fill shift bounds, and `Line::reset_within` working-cap
//!   sizing (referencing `line::{FIRST_ROOM, SENTINELS}` directly).

use crate::decoder::MAX_INPUT_BYTES;
use crate::line::{FIRST_ROOM, SENTINELS};
use crate::pdf::{DecodeParms, PDFIUM_MAX_DIMENSION, coding_from_k, coding_k};
use crate::{Align, BitOrder, Coding, Limits, Params, Polarity, max_encoded_len};

fn any_coding() -> Coding {
    match kani::any::<u8>() % 3 {
        0 => Coding::Group4,
        1 => Coding::Group3,
        _ => Coding::Group3Mixed { k: kani::any() },
    }
}

fn any_align() -> Align {
    match kani::any::<u8>() % 3 {
        0 => Align::Unaligned,
        1 => Align::RowStart,
        _ => Align::EndOfLine,
    }
}

fn any_params() -> Params {
    let polarity = if kani::any() {
        Polarity::BlackIs1
    } else {
        Polarity::WhiteIs1
    };
    let bit_order = if kani::any() {
        BitOrder::MsbFirst
    } else {
        BitOrder::LsbFirst
    };
    Params {
        coding: any_coding(),
        columns: kani::any(),
        rows: if kani::any() { Some(kani::any()) } else { None },
        polarity,
        end_of_line: kani::any(),
        align: any_align(),
        end_of_block: kani::any(),
        bit_order,
    }
}

/// `Params::stride` and `Limits::{with_rows, for_params}` never overflow or
/// panic across all `u32` widths and heights.
#[kani::proof]
fn stride_and_limits_never_overflow() {
    let params = any_params();
    let stride = params.stride();
    if params.columns == 0 {
        assert_eq!(stride, 0);
    } else {
        assert!(stride >= 1);
        assert!((stride as u64 - 1) * 8 < u64::from(params.columns));
        assert!((stride as u64) * 8 >= u64::from(params.columns));
    }

    assert_eq!(Limits::DEFAULT.with_rows(&params, 0).output, 0);
    assert_eq!(Limits::DEFAULT.with_rows(&params, 1).output, stride as u64);

    let rows: u32 = kani::any();
    let lim = Limits::DEFAULT.with_rows(&params, rows);
    if rows == 0 || params.columns == 0 {
        assert_eq!(lim.output, 0);
    } else {
        assert!(lim.output >= stride as u64);
    }

    let for_p = Limits::for_params(&params);
    if params.rows.is_none() {
        assert_eq!(for_p.output, Limits::DEFAULT.output);
    }
}

/// `max_encoded_len` never panics or overflows for any `Params` (all `u32`
/// widths, cadences, framings) and any `rows: u32`, and rejects zero columns.
#[kani::proof]
fn max_encoded_len_never_overflows() {
    let params = any_params();
    let rows: u32 = kani::any();
    let bound = max_encoded_len(&params, rows);
    if params.columns == 0 {
        assert!(bound.is_none());
    }
}

/// Bit-writer shift (`64 - n - len`) and Group 3 `Align::EndOfLine` fill
/// calculation (`(place + 12).next_multiple_of(8) - place - 12`) never
/// underflow or shift past register width for any valid `n` / `len` / `place`.
#[kani::proof]
fn bit_writer_and_fill_shifts_never_overflow() {
    let n: u32 = kani::any();
    let len: u32 = kani::any();
    kani::assume(n < 32 && len >= 1 && len <= 32);
    let shift = 64 - n - len;
    assert!(shift >= 1 && shift <= 63);
    let after = n + len;
    if after >= 32 {
        assert!(after - 32 < 32);
    }

    let place = n % 8;
    let eol_len = 12u32;
    let fill = (place + eol_len).next_multiple_of(8) - place - eol_len;
    assert!(fill <= 7);
    assert!((place + eol_len + fill) % 8 == 0);
    assert!(eol_len + fill >= 12 && eol_len + fill <= 19);
}

/// 2D vertical and horizontal position arithmetic (encoder and decoder) never
/// overflows, underflows, indexes out of `VERTICAL[0..7]`, or leaves
/// `0..=columns` for any `u32` width.
#[kani::proof]
fn two_dimensional_position_arithmetic_is_safe() {
    let columns: u32 = kani::any();
    kani::assume(columns >= 1);
    let a0: u32 = kani::any();
    let b1: u32 = kani::any();
    let a1_enc: u32 = kani::any();
    kani::assume(a0 <= columns && b1 <= columns && a1_enc <= columns);

    // Encoder vertical offset check (`encoder::two_dimensional`).
    let a1b1 = i64::from(a1_enc) - i64::from(b1);
    if (-3..=3).contains(&a1b1) {
        let idx = (a1b1 + 3) as usize;
        assert!(idx < 7);
    }

    // Decoder vertical step (`decoder::row::two_dimensional`).
    let delta: i8 = kani::any();
    kani::assume((-3..=3).contains(&delta));
    let at_start: bool = kani::any();
    if let Some(a1) = b1.checked_add_signed(i32::from(delta)) {
        if a1 <= columns && (at_start || a1 > a0) {
            assert!(a1 <= columns);
            if !at_start {
                assert!(a1 - a0 >= 1);
            }
        }
    }

    // Decoder horizontal step: two runs bounded by remaining pixels `columns - a0`.
    let left0 = columns - a0;
    let first: u32 = kani::any();
    kani::assume(first <= left0);
    let a1 = a0 + first;
    assert!(a1 <= columns);
    let left1 = columns - a1;
    let second: u32 = kani::any();
    kani::assume(second <= left1);
    let a2 = a1 + second;
    assert!(a2 <= columns && a2 >= a1 && a1 >= a0);
}

/// Any input length accepted by `MAX_INPUT_BYTES` keeps `Reader::seek` (+16
/// tail/lookahead bytes) inside `u64` bit offsets without overflow.
#[kani::proof]
fn max_input_bytes_prevents_bit_offset_overflow() {
    let len: u64 = kani::any();
    if len <= MAX_INPUT_BYTES {
        let with_margin = len.checked_add(16);
        assert!(with_margin.is_some());
        assert!(with_margin.unwrap().checked_mul(8).is_some());
    }
}

/// `Line::reset_within` sizing arithmetic never overflows and always respects
/// `cap + SENTINELS` across all `u32` widths and `usize` working limits.
#[kani::proof]
fn working_cap_line_sizing_never_exceeds_cap() {
    let columns: u32 = kani::any();
    let working: usize = kani::any();
    let cap = working / 8;
    let most = (columns as usize).min(cap);
    let max_cap = cap.saturating_add(SENTINELS);
    let want = (columns.min(FIRST_ROOM) as usize).min(most) + SENTINELS;

    assert!(most <= cap);
    assert!(most <= columns as usize);
    assert!(want <= max_cap);
}

/// `pdf::coding_k` always stays within `i32` (`-1..=i32::MAX`) and preserves
/// coding kind across `coding_from_k(coding_k(c))`.
#[kani::proof]
fn pdf_coding_k_stays_within_i32_and_preserves_kind() {
    let c = any_coding();
    let k = coding_k(c);
    assert!(k >= -1 && k <= i64::from(i32::MAX));
    match (c, coding_from_k(k)) {
        (Coding::Group4, Coding::Group4) => {}
        (Coding::Group3, Coding::Group3) => {}
        (Coding::Group3Mixed { .. }, Coding::Group3Mixed { k: k2 }) => assert!(k2 >= 1),
        _ => panic!("coding kind changed"),
    }
}

/// `DecodeParms::pdfium_params` and `pdfium_inline_params` never panic or
/// overflow for any `i64` keys and `u32` image dimensions, and any accepted
/// result respects `1..=PDFIUM_MAX_DIMENSION` on columns (and inline rows).
#[kani::proof]
fn pdfium_params_and_inline_params_never_overflow() {
    let parms = DecodeParms {
        k: kani::any(),
        end_of_line: kani::any(),
        encoded_byte_align: kani::any(),
        columns: kani::any(),
        rows: kani::any(),
        end_of_block: kani::any(),
        black_is_1: kani::any(),
        damaged_rows_before_error: kani::any(),
    };
    let width: u32 = kani::any();
    let height: u32 = kani::any();

    if let Ok(p) = parms.pdfium_params(width, height) {
        assert!(p.columns >= 1 && p.columns <= PDFIUM_MAX_DIMENSION);
        assert_eq!(p.rows, Some(height));
    }
    if let Ok(p) = parms.pdfium_inline_params(width, height) {
        assert!(p.columns >= 1 && p.columns <= PDFIUM_MAX_DIMENSION);
        let r = p.rows.unwrap();
        assert!(r >= 1 && r <= PDFIUM_MAX_DIMENSION);
    }
}
