//! Once it's made, the encoder allocates nothing for a row of up to 4,092
//! changes, given an output buffer with room: what it holds is two rows'
//! changes, each made with room for that many. A row with more grows them,
//! to no more than a change for each of a row's pixels.
//!
//! A test binary of its own, since the counter it uses is the process's
//! global allocator.

use allocation_counter::measure;
use pdf_ccitt::{Encoder, Params, Polarity, encode};

/// Bytes of no pattern, from `seed`.
fn noise(seed: &mut u64, len: usize) -> Vec<u8> {
    (0..len)
        .map(|_| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            *seed as u8
        })
        .collect()
}

/// A page 2,550 pixels wide of 96 rows: white rows, rows of noise (about
/// 1,275 changes each), and rows of noise thinned to a few changes, eight
/// rows of each in turn.
fn page() -> Vec<u8> {
    let stride = 319;
    let mut seed = 0x6a09_e667_f3bc_c908;
    let mut pixels = Vec::new();
    for band in 0..12 {
        for _ in 0..8 {
            let row = match band % 3 {
                0 => vec![0; stride],
                1 => noise(&mut seed, stride),
                _ => (noise(&mut seed, stride).into_iter())
                    .map(|b| if b < 0xf0 { 0 } else { b })
                    .collect(),
            };
            pixels.extend(row);
        }
    }
    pixels
}

#[test]
fn nothing_is_allocated_after_the_encoder_is_made() {
    let pixels = page();
    let params = Params::group4(2550, Polarity::BlackIs1);
    let mut out = Vec::with_capacity(1 << 20);
    let mut encoder = Encoder::new(&params).unwrap();
    let info = measure(|| {
        for band in pixels.chunks(319 * 8) {
            encoder.push(band, &mut out).unwrap();
        }
        let written = encoder.finish(&mut out).unwrap();
        assert_eq!(written.rows, Some(96));
    });
    assert_eq!(info.count_total, 0, "{info:?}");

    // The same bytes as `encode`, whose allocations are the encoder's two
    // rows, each under 16 KiB, and freed by its end.
    let mut at_once = Vec::with_capacity(1 << 20);
    let info = measure(|| {
        encode(&pixels, &params, &mut at_once).unwrap();
    });
    assert_eq!(at_once, out);
    assert_eq!(info.count_total, 2, "{info:?}");
    assert_eq!(info.count_current, 0, "{info:?}");
    assert!(info.bytes_total <= 2 * 16 * 1024, "{info:?}");
}

/// Rows that change at every pixel, a change to black first: at 4,092
/// columns their 4,092 changes fit the room the encoder made, and at 4,093
/// they don't, so that there the test sees the rows grow.
#[test]
fn a_row_of_4092_changes_fits_the_room_made_and_one_more_grows_it() {
    for (columns, grows) in [(4092, false), (4093, true)] {
        let params = Params::group4(columns, Polarity::BlackIs1);
        let pixels = vec![0b1010_1010; 2 * params.stride()];
        let mut out = Vec::with_capacity(1 << 16);
        let mut encoder = Encoder::new(&params).unwrap();
        let info = measure(|| {
            encoder.push(&pixels, &mut out).unwrap();
            encoder.finish(&mut out).unwrap();
        });
        assert_eq!(info.count_total > 0, grows, "{columns}: {info:?}");
    }
}

/// Rows wider than the room made that change at every pixel: the encoder
/// comes to hold two rows' changes, 4 bytes for each pixel of each and 16
/// for its end, which is 64 bytes for each of a row's bytes, and never
/// more than three rows' while one grows.
#[test]
fn rows_that_change_at_every_pixel_take_64_bytes_for_each_of_theirs() {
    for columns in [4093, 8200, 65_536, 70_000] {
        let params = Params::group4(columns, Polarity::BlackIs1);
        let stride = params.stride();
        let a_row = 4 * (u64::from(columns) + 4);
        let pixels = vec![0b1010_1010; 3 * stride];
        let mut out = Vec::with_capacity(8 * pixels.len());
        let mut kept = None;
        let info = measure(|| {
            let mut encoder = Encoder::new(&params).unwrap();
            encoder.push(&pixels, &mut out).unwrap();
            kept = Some(encoder);
        });
        assert_eq!(info.bytes_current, 2 * a_row as i64, "{columns}: {info:?}");
        assert!(info.bytes_max <= 3 * a_row, "{columns}: {info:?}");
        assert!(a_row <= 32 * stride as u64 + 16, "{columns}");
        let written = kept.unwrap().finish(&mut out).unwrap();
        assert_eq!(written.rows, Some(3));
    }
}
