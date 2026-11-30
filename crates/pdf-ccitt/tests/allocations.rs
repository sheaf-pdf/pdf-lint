//! Once it's made, the encoder allocates nothing for a row of up to 4,092
//! changes, given an output buffer with room: what it holds is two rows'
//! changes, each made with room for that many. A row with more grows them,
//! to no more than a change for each of a row's pixels. The decoder too
//! allocates nothing once it's made for rows of up to 4,092 changes, given
//! a buffer with room, and none at all to count rows; it holds no more than
//! its working cap allows, and grows a caller's buffer to no more than the
//! output cap.
//!
//! A test binary of its own, since the counter it uses is the process's
//! global allocator, which counts a `Vec`'s growth as a block allocated
//! beside the old one and the old one freed.

use allocation_counter::measure;
use pdf_ccitt::{
    Cap, Decoder, Encoder, End, Limits, Options, Params, Polarity, decode_into, encode, scan,
};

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

/// A row's changes are 4 bytes each, and a line of the decoder's holds four
/// sentinels after them.
const CHANGE: u64 = 4;
const SENTINELS: u64 = 4 * CHANGE;

/// [`page`] as the decoder gives it back: the two bits past the width in
/// each row's last byte 0.
fn decoded_page() -> Vec<u8> {
    let mut pixels = page();
    for row in pixels.chunks_mut(319) {
        row[318] &= 0xfc;
    }
    pixels
}

/// One bits with no count stated are white rows, one a bit, which a block
/// codes without end: under an output cap that isn't a power of two times
/// a row's bytes, where a buffer grown by doubling alone would pass it, the
/// decode ends at the cap, and the caller's buffer is grown to no more than
/// it. What's held after is that buffer alone, the decoder's lines freed;
/// and at the peak, the counter holding a growth beside the room it grew
/// from, no more than the buffer, the room before its last growth, and the
/// decoder's two lines.
#[test]
fn one_bits_without_end_grow_the_buffer_to_the_output_cap_and_no_further() {
    let params = Params::group4(1728, Polarity::WhiteIs1);
    let stride = params.stride();
    let cap = 1000 * stride + 100;
    let options = Options::new(Limits::DEFAULT.with_output(cap));
    let ones = vec![0xff; 4096];
    let mut out = Vec::new();
    let mut decoded = None;
    let info = measure(|| {
        decoded = Some(decode_into(&ones, &params, &options, &mut out).unwrap());
    });
    let decoded = decoded.unwrap();
    assert_eq!(decoded.end, End::Cap(Cap::Output));
    assert_eq!(decoded.rows, 1000);
    assert_eq!(out.len(), 1000 * stride);
    assert!(out.capacity() <= cap, "{} past {cap}", out.capacity());
    // A buffer doubled from a row's room would come to 1,024 rows', past
    // the cap; doubled to the cap, its room before the last growth.
    assert!(512 * stride < cap && cap < 1024 * stride);
    let mut before = stride;
    while 2 * before < cap {
        before *= 2;
    }
    let line = CHANGE * 1728 + SENTINELS;
    let (cap, before) = (cap as u64, before as u64);
    assert!(info.bytes_current as u64 <= cap, "{info:?}");
    assert_eq!(info.bytes_current as usize, out.capacity(), "{info:?}");
    assert!(info.bytes_max <= cap + before + 2 * line, "{info:?}");
}

/// A page whose rows have up to 1,275 changes, decoded a row at a time by a
/// `Decoder` already made, each row appended to a buffer with room for
/// them all, allocates nothing; so does counting its rows; and `decode_into`
/// and `scan` allocate the decoder's two lines alone, each under 16 KiB,
/// freed by their end.
#[test]
fn nothing_is_allocated_after_the_decoder_is_made() {
    let pixels = page();
    let params = Params::group4(2550, Polarity::BlackIs1);
    let mut coded = Vec::new();
    let written = encode(&pixels, &params, &mut coded).unwrap();
    let options = Options::DEFAULT;

    let mut out = Vec::with_capacity(pixels.len());
    let mut decoder = Decoder::new(&coded, &written, &options).unwrap();
    let info = measure(|| {
        while let Some(row) = decoder.next_row() {
            row.append_to(&mut out);
        }
    });
    assert_eq!(info.count_total, 0, "{info:?}");
    assert!(out == decoded_page(), "the rows appended");
    assert!(decoder.finish().is_complete());

    let mut into = Vec::with_capacity(pixels.len());
    let info = measure(|| {
        let decoded = decode_into(&coded, &written, &options, &mut into).unwrap();
        assert_eq!(decoded.rows, 96);
    });
    assert!(into == decoded_page(), "the rows decoded");
    assert_eq!(info.count_total, 2, "{info:?}");
    assert_eq!(info.count_current, 0, "{info:?}");
    assert!(info.bytes_total <= 2 * 16 * 1024, "{info:?}");
}

/// Counting a page's rows with no pixel made, by a `Decoder` already made,
/// allocates nothing; by `scan`, the decoder's two lines alone.
#[test]
fn counting_rows_allocates_nothing_after_the_decoder_is_made() {
    let pixels = page();
    let params = Params::group4(2550, Polarity::BlackIs1);
    let mut coded = Vec::new();
    let written = encode(&pixels, &params, &mut coded).unwrap();
    let options = Options::DEFAULT;

    let mut decoder = Decoder::new(&coded, &written, &options).unwrap();
    let mut rows = 0;
    let info = measure(|| {
        while decoder.next_row().is_some() {
            rows += 1;
        }
    });
    assert_eq!(info.count_total, 0, "{info:?}");
    assert_eq!(rows, 96);

    let info = measure(|| {
        let decoded = scan(&coded, &written, &options).unwrap();
        assert_eq!(decoded.rows, 96);
    });
    assert_eq!(info.count_total, 2, "{info:?}");
    assert_eq!(info.count_current, 0, "{info:?}");
    assert!(info.bytes_total <= 2 * 16 * 1024, "{info:?}");
}

/// Under a working cap of 1 KiB, 128 changes in each of its two lines, a
/// page whose ninth row (row 8) has more than that ends the decode at that
/// row, and the decoder, made and run, has allocated no more than the cap
/// and its lines' sentinels: it makes each line no wider than the cap
/// allows, not as wide as the row.
#[test]
fn the_working_cap_bounds_the_decoders_lines_from_the_start() {
    let pixels = page();
    let params = Params::group4(2550, Polarity::BlackIs1);
    let mut coded = Vec::new();
    let written = encode(&pixels, &params, &mut coded).unwrap();
    let working = 1024;
    let options = Options::new(Limits::DEFAULT.with_working(working));
    let mut decoded = None;
    let info = measure(|| {
        decoded = Some(scan(&coded, &written, &options).unwrap());
    });
    let decoded = decoded.unwrap();
    assert_eq!(decoded.end, End::Cap(Cap::Working));
    assert_eq!(decoded.rows, 8);
    assert!(
        info.bytes_total <= working as u64 + 2 * SENTINELS,
        "{info:?}"
    );
    assert_eq!(info.count_current, 0, "{info:?}");
}

/// Rows that change at every pixel, under a working cap of exactly the
/// changes they have: each line grows from its first room to the cap's.
/// What the decoder holds once it has run is the cap and its lines'
/// sentinels; at the peak, the counter holding a growth beside the room it
/// grew from, it's more than the cap, and no more than half as much again.
#[test]
fn a_line_that_grows_holds_no_more_than_half_as_much_again_as_the_working_cap() {
    let columns = 20_000;
    let params = Params::group4(columns, Polarity::BlackIs1);
    let pixels = vec![0b1010_1010; 4 * params.stride()];
    let mut coded = Vec::new();
    let written = encode(&pixels, &params, &mut coded).unwrap();
    let working = 8 * columns as usize;
    let options = Options::new(Limits::DEFAULT.with_working(working));
    let mut kept = None;
    let info = measure(|| {
        let mut decoder = Decoder::new(&coded, &written, &options).unwrap();
        while decoder.next_row().is_some() {}
        kept = Some(decoder);
    });
    let decoded = kept.unwrap().finish();
    assert_eq!((decoded.rows, decoded.end), (4, End::EndOfBlock));
    let working = working as u64;
    assert_eq!(
        info.bytes_current as u64,
        working + 2 * SENTINELS,
        "{info:?}"
    );
    assert!(info.bytes_max > working + 2 * SENTINELS, "{info:?}");
    assert!(
        info.bytes_max <= working + working / 2 + 2 * SENTINELS,
        "{info:?}"
    );
}
