//! Once it's made, the encoder allocates nothing for a row of up to 4,092
//! changes, given an output buffer with room, in Group 4 and in each
//! framing it writes in Group 3: what it holds is two rows' changes, each
//! made with room for that many. A row with more grows them, to no more
//! than a change for each of a row's pixels; in Group 3's one-dimensional
//! coding it grows one, the other left as it was made. The decoder too
//! allocates nothing once it's made for rows of up to 4,092 changes, given
//! a buffer with room, and none at all to count rows, in Group 4 and in
//! Group 3's two codings, damaged rows replaced among them, but a third
//! line made once where damaged rows are tolerated and rows are read
//! ahead; it holds no more than its working cap allows, and grows a
//! caller's buffer to no more than the output cap. Under PDFium's reading
//! too it allocates nothing a row, on sound data and damaged.
//!
//! A test binary of its own, since the counter it uses is the process's
//! global allocator, which counts a `Vec`'s growth as a block allocated
//! beside the old one and the old one freed.

use allocation_counter::measure;
use ccitt::{
    Align, BitOrder, Cap, Coding, DamagedRowPolicy, DamagedRowScope, Decoder, Encoder, End, Limits,
    Options, Params, Polarity, Reading, Replacement, Scratch, decode_into, encode, scan,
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

/// The twelve framings the encoder writes in Group 3, `columns` wide, the
/// mixed coding's by a cadence of 4: in the one-dimensional coding rows one
/// after another, each on a byte, each after an end-of-line code, and each
/// after a code that ends on a byte; in the mixed coding the last two; each
/// without the return to control and with it.
fn group3_written(columns: u32) -> Vec<Params> {
    let mut all = Vec::new();
    for coding in [Coding::Group3, Coding::Group3Mixed { k: 4 }] {
        for (codes, align) in [
            (false, Align::Unaligned),
            (false, Align::RowStart),
            (true, Align::Unaligned),
            (true, Align::EndOfLine),
        ] {
            if coding != Coding::Group3 && !codes {
                continue;
            }
            for end_of_block in [false, true] {
                let params = Params::new(coding, columns, Polarity::BlackIs1)
                    .with_end_of_line(codes)
                    .with_align(align)
                    .with_end_of_block(end_of_block);
                all.push(params);
            }
        }
    }
    assert_eq!(all.len(), 12);
    all
}

/// In each framing it writes in Group 3, the encoder allocates nothing once
/// it's made for [`page`]'s rows, given an output buffer with room; and
/// `encode` gives the same bytes, allocating the encoder's two rows alone,
/// each under 16 KiB, freed by its end.
#[test]
fn nothing_is_allocated_after_the_encoder_is_made_in_group_3() {
    let pixels = page();
    for params in group3_written(2550) {
        let mut out = Vec::with_capacity(1 << 20);
        let mut encoder = Encoder::new(&params).unwrap();
        let info = measure(|| {
            for band in pixels.chunks(319 * 8) {
                encoder.push(band, &mut out).unwrap();
            }
            let written = encoder.finish(&mut out).unwrap();
            assert_eq!(written.rows, Some(96));
        });
        assert_eq!(info.count_total, 0, "{params:?}: {info:?}");

        let mut at_once = Vec::with_capacity(1 << 20);
        let info = measure(|| {
            encode(&pixels, &params, &mut at_once).unwrap();
        });
        assert_eq!(at_once, out, "{params:?}");
        assert_eq!(info.count_total, 2, "{params:?}: {info:?}");
        assert_eq!(info.count_current, 0, "{params:?}: {info:?}");
        assert!(info.bytes_total <= 2 * 16 * 1024, "{params:?}: {info:?}");
    }
}

/// Rows wider than the room made that change at every pixel, in Group 3.
/// Coded alone, they're found into one row's changes, which grows to 4
/// bytes for each pixel and 16 for its end, 32 bytes for each of a row's
/// bytes, while the other is never used and stays as it was made, with
/// room for 4,092; and never more is held than the one at its two last
/// sizes and the other. In the mixed coding both grow, as in Group 4: 64
/// bytes for each of a row's bytes, and never more than three rows' while
/// one grows.
#[test]
fn rows_that_change_at_every_pixel_take_32_bytes_for_each_of_theirs_coded_alone_and_64_mixed() {
    let made = 4 * (4092 + 4);
    for columns in [4093, 8200, 65_536, 70_000] {
        for coding in [Coding::Group3, Coding::Group3Mixed { k: 2 }] {
            let params = Params::new(coding, columns, Polarity::BlackIs1).with_end_of_line(true);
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
            let what = format!("{columns} {coding:?}: {info:?}");
            if coding == Coding::Group3 {
                assert_eq!(info.bytes_current, (a_row + made) as i64, "{what}");
                assert!(info.bytes_max <= 2 * a_row + made, "{what}");
            } else {
                assert_eq!(info.bytes_current, 2 * a_row as i64, "{what}");
                assert!(info.bytes_max <= 3 * a_row, "{what}");
            }
            assert!(a_row <= 32 * stride as u64 + 16, "{columns}");
            let written = kept.unwrap().finish(&mut out).unwrap();
            assert_eq!(written.rows, Some(3));
        }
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
    let options = Options::new(Limits::DEFAULT.with_output(cap as u64));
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

/// The Group 3 blocks' width: 2,000 pixels, 250 bytes a row.
const WIDTH: u32 = 2000;

/// The code words the Group 3 blocks are written in, set out here as T.4
/// prints them: each a run's color and length and its digits, from Table 2
/// (terminating codes), Table 3b (the make-up codes both colors share) and
/// Table 4 (the mixed coding's), and the end-of-line code (4.1.2).
const WHITE_1: &str = "000111";
const WHITE_16: &str = "101010";
const WHITE_36: &str = "00010101";
const BLACK_1: &str = "010";
const BLACK_8: &str = "000101";
const MAKE_UP_1920: &str = "00000001101";
const MAKE_UP_1984: &str = "000000010010";
const END_OF_LINE: &str = "000000000001";
/// Nine zeros and a one, which begin no code where a run's is to begin
/// (Tables 2 and 3): a damaged row.
const NO_CODE: &str = "0000000001";
/// `V(0)`, a change straight under the row above's (Table 4).
const V0: &str = "1";

/// Three rows 2,000 wide, each as its runs, white first, and its code
/// words: a white row, a make-up code and a terminating one (1984 and 16);
/// a row that changes at every pixel, 1,999 changes, white 1 and black 1 a
/// thousand times; and a row of a few runs, white 36, black 8, then white
/// 1956 as 1920 and 36. Each row's codes as `V(0)` codes against itself,
/// one for each change and one for its end.
fn rows() -> [(Vec<u32>, Vec<&'static str>, usize); 3] {
    let every: Vec<u32> = vec![1; 2000];
    let mut alternating = Vec::new();
    for _ in 0..1000 {
        alternating.extend([WHITE_1, BLACK_1]);
    }
    [
        (vec![2000], vec![MAKE_UP_1984, WHITE_16], 1),
        (every, alternating, 2000),
        (
            vec![36, 8, 1956],
            vec![WHITE_36, BLACK_8, MAKE_UP_1920, WHITE_36],
            3,
        ),
    ]
}

/// A row of runs, white first, packed: a 1 bit black.
fn row_of(runs: &[u32]) -> Vec<u8> {
    let mut row = vec![0; WIDTH as usize / 8];
    let (mut x, mut black) = (0, false);
    for &run in runs {
        if black {
            for at in x..x + run as usize {
                row[at / 8] |= 0x80 >> (at % 8);
            }
        }
        x += run as usize;
        black = !black;
    }
    assert_eq!(x, WIDTH as usize, "{runs:?}");
    row
}

/// `digits`, each a `0` or a `1`, as bytes, the last filled with zeros.
fn bytes(digits: &[&str]) -> Vec<u8> {
    let bits: Vec<bool> = digits
        .iter()
        .flat_map(|d| d.bytes())
        .map(|d| d == b'1')
        .collect();
    (bits.chunks(8))
        .map(|byte| (0..8).fold(0, |b, i| b << 1 | u8::from(byte.get(i) == Some(&true))))
        .collect()
}

/// A Group 3 block of 96 rows, [`rows`] in turn, written from the code
/// words set out above: in the one-dimensional coding each row's runs, and
/// in the mixed coding each row coded alone, tag 1, then again against
/// itself, tag 0; an end-of-line code before each row, and the return to
/// control, six, after the last (T.4, 4.1.4; in the mixed coding each with
/// a tag of 1, 4.2.4). Its bytes, its parameters, and the pixels it was
/// built from.
fn group3_block(mixed: bool) -> (Vec<u8>, Params, Vec<u8>) {
    let rows = rows();
    let mut digits: Vec<&'static str> = Vec::new();
    let mut pixels = Vec::new();
    let tag = |digits: &mut Vec<&'static str>, alone: bool| {
        if mixed {
            digits.push(if alone { "1" } else { "0" });
        }
    };
    for i in 0..96 {
        let (runs, codes, changes) = &rows[i / (1 + usize::from(mixed)) % 3];
        let alone = !mixed || i % 2 == 0;
        digits.push(END_OF_LINE);
        tag(&mut digits, alone);
        if alone {
            digits.extend(codes);
        } else {
            digits.extend(std::iter::repeat_n(V0, *changes));
        }
        pixels.extend(row_of(runs));
    }
    for _ in 0..6 {
        digits.push(END_OF_LINE);
        tag(&mut digits, true);
    }
    let coding = if mixed {
        Coding::Group3Mixed { k: 2 }
    } else {
        Coding::Group3
    };
    let params = Params::new(coding, WIDTH, Polarity::BlackIs1)
        .with_rows(96)
        .with_end_of_line(true);
    (bytes(&digits), params, pixels)
}

/// A one-dimensional and a mixed Group 3 block, rows of up to 1,999
/// changes, decoded a row at a time by a `Decoder` already made, each row
/// appended to a buffer with room for them all, allocate nothing, and give
/// the pixels the blocks were written from, clean, to the return to
/// control; so does counting their rows; and `decode_into` and `scan`
/// allocate the decoder's two lines alone, each under 16 KiB, freed by
/// their end.
#[test]
fn nothing_is_allocated_after_the_decoder_is_made_in_group_3() {
    for mixed in [false, true] {
        let (coded, params, pixels) = group3_block(mixed);
        let options = Options::DEFAULT;
        assert!(
            ccitt::decode(&coded, &params, &options) == Ok(pixels.clone()),
            "{mixed}: the rows written"
        );

        let mut out = Vec::with_capacity(pixels.len());
        let mut decoder = Decoder::new(&coded, &params, &options).unwrap();
        let info = measure(|| {
            while let Some(row) = decoder.next_row() {
                row.append_to(&mut out);
            }
        });
        assert_eq!(info.count_total, 0, "{mixed}: {info:?}");
        assert!(out == pixels, "{mixed}: the rows appended");
        let decoded = decoder.finish();
        assert_eq!(
            (decoded.rows, decoded.end),
            (96, End::EndOfBlock),
            "{mixed}"
        );

        let mut decoder = Decoder::new(&coded, &params, &options).unwrap();
        let mut rows = 0;
        let info = measure(|| {
            while decoder.next_row().is_some() {
                rows += 1;
            }
        });
        assert_eq!(info.count_total, 0, "{mixed}: {info:?}");
        assert_eq!(rows, 96, "{mixed}");

        let mut into = Vec::with_capacity(pixels.len());
        let info = measure(|| {
            let decoded = decode_into(&coded, &params, &options, &mut into).unwrap();
            assert_eq!(decoded.rows, 96);
        });
        assert!(into == pixels, "{mixed}: the rows decoded");
        let info_scan = measure(|| {
            let decoded = scan(&coded, &params, &options).unwrap();
            assert_eq!(decoded.rows, 96);
        });
        for info in [info, info_scan] {
            assert_eq!(info.count_total, 2, "{mixed}: {info:?}");
            assert_eq!(info.count_current, 0, "{mixed}: {info:?}");
            assert!(info.bytes_total <= 2 * 16 * 1024, "{mixed}: {info:?}");
        }
    }
}

/// A Group 3 block of 96 lines, [`rows`] in turn, each row coded alone, in
/// the mixed coding with a tag of 1, an end-of-line code before each, and
/// the return to control after the last; but lines 3, 11 and so on, eight
/// apart, and 4, 20 and so on, sixteen apart, are [`NO_CODE`], damaged
/// rows. Its bytes, its parameters, and the pixels it decodes to with
/// damaged rows tolerated (ISO 32000-2, 7.4.6, Table 11): a damaged row
/// after a sound one is that one again, and after a damaged one white.
fn damaged_block(mixed: bool) -> (Vec<u8>, Params, Vec<u8>) {
    let rows = rows();
    let mut digits: Vec<&'static str> = Vec::new();
    let mut pixels: Vec<u8> = Vec::new();
    let stride = WIDTH as usize / 8;
    let mut damaged_before = false;
    // An end-of-line code, and in the mixed coding its tag of 1.
    let code: &[&'static str] = if mixed {
        &[END_OF_LINE, "1"]
    } else {
        &[END_OF_LINE]
    };
    for i in 0..96 {
        let (runs, codes, _) = &rows[i % 3];
        digits.extend(code);
        let damaged = i % 8 == 3 || i % 16 == 4;
        if damaged {
            digits.push(NO_CODE);
            let row = if damaged_before {
                vec![0; stride]
            } else {
                pixels[pixels.len() - stride..].to_vec()
            };
            pixels.extend(row);
        } else {
            digits.extend(codes);
            pixels.extend(row_of(runs));
        }
        damaged_before = damaged;
    }
    for _ in 0..6 {
        digits.extend(code);
    }
    let coding = if mixed {
        Coding::Group3Mixed { k: 2 }
    } else {
        Coding::Group3
    };
    let params = Params::new(coding, WIDTH, Polarity::BlackIs1)
        .with_rows(96)
        .with_end_of_line(true);
    (bytes(&digits), params, pixels)
}

/// Group 3 blocks with damaged rows, tolerated, each replaced by the row
/// before it or by a white row: a `Decoder` already made, each row
/// appended to a buffer with room for them all, allocates nothing for a
/// replacement, as for any row; nor does counting the rows; and
/// `decode_into` and `scan` allocate the decoder's two lines alone.
#[test]
fn nothing_is_allocated_for_a_replaced_row() {
    for mixed in [false, true] {
        let (coded, params, pixels) = damaged_block(mixed);
        let options = Options::DEFAULT.with_damaged_rows(u32::MAX);
        let mut out = Vec::with_capacity(pixels.len());
        let mut decoder = Decoder::new(&coded, &params, &options).unwrap();
        let mut replaced = 0;
        let info = measure(|| {
            while let Some(row) = decoder.next_row() {
                row.append_to(&mut out);
                replaced += u32::from(row.is_replacement());
            }
        });
        assert_eq!(info.count_total, 0, "{mixed}: {info:?}");
        assert!(out == pixels, "{mixed}: the rows appended");
        let decoded = decoder.finish();
        assert_eq!(
            (decoded.rows, decoded.end, decoded.replaced, replaced),
            (96, End::EndOfBlock, 18, 18),
            "{mixed}"
        );

        let mut decoder = Decoder::new(&coded, &params, &options).unwrap();
        let mut rows = 0;
        let info = measure(|| {
            while decoder.next_row().is_some() {
                rows += 1;
            }
        });
        assert_eq!(info.count_total, 0, "{mixed}: {info:?}");
        assert_eq!(rows, 96, "{mixed}");

        let mut into = Vec::with_capacity(pixels.len());
        let info = measure(|| {
            let decoded = decode_into(&coded, &params, &options, &mut into).unwrap();
            assert_eq!(decoded.replaced, 18);
        });
        assert!(into == pixels, "{mixed}: the rows decoded");
        let info_scan = measure(|| {
            let decoded = scan(&coded, &params, &options).unwrap();
            assert_eq!(decoded.rows, 96);
        });
        for info in [info, info_scan] {
            assert_eq!(info.count_total, 2, "{mixed}: {info:?}");
            assert_eq!(info.count_current, 0, "{mixed}: {info:?}");
            assert!(info.bytes_total <= 2 * 16 * 1024, "{mixed}: {info:?}");
        }
    }
}

/// A Group 3 block as [`group3_block`] writes it, but with no end-of-line
/// code between its rows, though its parameters promise them: only the
/// return to control after the last. Its bytes, its parameters, and the
/// pixels it was built from.
fn flagged_block(mixed: bool) -> (Vec<u8>, Params, Vec<u8>) {
    let rows = rows();
    let mut digits: Vec<&'static str> = Vec::new();
    let mut pixels = Vec::new();
    for i in 0..96 {
        let (runs, codes, changes) = &rows[i / (1 + usize::from(mixed)) % 3];
        let alone = !mixed || i % 2 == 0;
        if mixed {
            digits.push(if alone { "1" } else { "0" });
        }
        if alone {
            digits.extend(codes);
        } else {
            digits.extend(std::iter::repeat_n(V0, *changes));
        }
        pixels.extend(row_of(runs));
    }
    // The return to control: six codes, in the mixed coding each with its
    // tag of 1.
    let code: &[&'static str] = if mixed {
        &[END_OF_LINE, "1"]
    } else {
        &[END_OF_LINE]
    };
    for _ in 0..6 {
        digits.extend(code);
    }
    let coding = if mixed {
        Coding::Group3Mixed { k: 2 }
    } else {
        Coding::Group3
    };
    let params = Params::new(coding, WIDTH, Polarity::BlackIs1).with_end_of_line(true);
    (bytes(&digits), params, pixels)
}

/// Group 3 blocks flagged as having end-of-line codes that have none
/// between their rows, read with damaged rows tolerated: every row
/// stands, and a `Decoder` already made allocates once, a third line of
/// under 16 KiB, made when the rows after the first are read ahead and
/// kept. With none tolerated it allocates nothing, and gives the same
/// rows.
#[test]
fn rows_read_ahead_take_a_third_line_made_once() {
    for mixed in [false, true] {
        let (coded, params, pixels) = flagged_block(mixed);
        for (count, lines) in [(0, 0), (u32::MAX, 1)] {
            let options = Options::DEFAULT.with_damaged_rows(count);
            let mut out = Vec::with_capacity(pixels.len());
            let mut decoder = Decoder::new(&coded, &params, &options).unwrap();
            let info = measure(|| {
                while let Some(row) = decoder.next_row() {
                    row.append_to(&mut out);
                }
            });
            assert_eq!(info.count_total, lines, "{mixed} {count}: {info:?}");
            assert!(info.bytes_total <= 16 * 1024, "{mixed} {count}: {info:?}");
            assert!(out == pixels, "{mixed} {count}: the rows appended");
            let decoded = decoder.finish();
            assert_eq!(
                (decoded.rows, decoded.end, decoded.replaced),
                (96, End::EndOfBlock, 0),
                "{mixed} {count}"
            );
        }
    }
}

/// Under PDFium's reading, [`page`] coded by the encoder in Group 4 and in
/// each framing it writes in Group 3, and the Group 3 blocks with damaged
/// rows, which the reading reads through as it reads any row: decoded a
/// row at a time by a `Decoder` already made, each row appended to a buffer
/// with room for them all, each allocates nothing, the page's blocks giving
/// back its rows at the rows stated; so does counting their rows; and
/// `decode_into` and `scan` allocate the decoder's two lines alone, each
/// under 16 KiB, freed by their end.
#[test]
fn nothing_is_allocated_a_row_under_pdfiums_reading() {
    let pixels = page();
    let options = Options::DEFAULT.with_reading(Reading::Pdfium);
    let mut blocks = Vec::new();
    let group4 = Params::group4(2550, Polarity::BlackIs1);
    for params in std::iter::once(group4).chain(group3_written(2550)) {
        let mut coded = Vec::new();
        let written = encode(&pixels, &params, &mut coded).unwrap();
        blocks.push((coded, written, Some(decoded_page())));
    }
    for mixed in [false, true] {
        let (coded, params, _) = damaged_block(mixed);
        blocks.push((coded, params, None));
    }
    for (coded, params, page) in blocks {
        let what = format!("{params:?}");
        let mut out = Vec::with_capacity(96 * params.stride());
        let mut decoder = Decoder::new(&coded, &params, &options).unwrap();
        let info = measure(|| {
            while let Some(row) = decoder.next_row() {
                row.append_to(&mut out);
            }
        });
        assert_eq!(info.count_total, 0, "{what}: {info:?}");
        let decoded = decoder.finish();
        if let Some(page) = &page {
            assert!(out == *page, "{what}: the rows appended");
            assert_eq!((decoded.rows, decoded.end), (96, End::Rows), "{what}");
        }

        let mut decoder = Decoder::new(&coded, &params, &options).unwrap();
        let mut rows = 0;
        let info = measure(|| {
            while decoder.next_row().is_some() {
                rows += 1;
            }
        });
        assert_eq!(info.count_total, 0, "{what}: {info:?}");
        assert_eq!(rows, decoded.rows, "{what}");

        let mut into = Vec::with_capacity(96 * params.stride());
        let info = measure(|| {
            let got = decode_into(&coded, &params, &options, &mut into).unwrap();
            assert_eq!(got, decoded);
        });
        assert!(into == out, "{what}: the rows decoded");
        let info_scan = measure(|| {
            assert_eq!(scan(&coded, &params, &options), Ok(decoded));
        });
        for info in [info, info_scan] {
            assert_eq!(info.count_total, 2, "{what}: {info:?}");
            assert_eq!(info.count_current, 0, "{what}: {info:?}");
            assert!(info.bytes_total <= 2 * 16 * 1024, "{what}: {info:?}");
        }
    }
}

/// `BitOrder::LsbFirst`, `Reading::Tiff`, and all `DamagedRowPolicy`
/// replacement/scope combinations allocate nothing after the encoder or
/// decoder is made.
#[test]
fn nothing_is_allocated_for_lsb_first_tiff_reading_or_damaged_row_policies() {
    let pixels = page();
    // 1. LSB-first Group 4 & Modified Huffman (Reading::Tiff) encode + decode.
    for (params, reading) in [
        (
            Params::group4(2550, Polarity::BlackIs1).with_bit_order(BitOrder::LsbFirst),
            Reading::Tiff,
        ),
        (
            Params::new(Coding::Group3, 2550, Polarity::BlackIs1)
                .with_align(Align::RowStart)
                .with_end_of_block(false)
                .with_bit_order(BitOrder::LsbFirst),
            Reading::Tiff,
        ),
    ] {
        let mut coded = Vec::with_capacity(1 << 20);
        let mut encoder = Encoder::new(&params).unwrap();
        let info = measure(|| {
            for band in pixels.chunks(319 * 8) {
                encoder.push(band, &mut coded).unwrap();
            }
            encoder.finish(&mut coded).unwrap();
        });
        assert_eq!(info.count_total, 0, "encode {params:?}: {info:?}");

        let written = params.with_rows(96);
        let options = Options::DEFAULT.with_reading(reading);
        let mut out = Vec::with_capacity(pixels.len());
        let mut decoder = Decoder::new(&coded, &written, &options).unwrap();
        let info = measure(|| {
            while let Some(row) = decoder.next_row() {
                row.append_to(&mut out);
            }
        });
        assert_eq!(info.count_total, 0, "decode {params:?}: {info:?}");
        assert!(out == decoded_page(), "{params:?}");
        assert!(decoder.finish().is_complete());
    }

    // 2. All 4 Replacement strategies & Consecutive scope allocate nothing per row.
    for mixed in [false, true] {
        let (coded, params, _) = damaged_block(mixed);
        for replacement in [
            Replacement::PreviousIfSoundElseWhite,
            Replacement::RepeatPrevious,
            Replacement::White,
            Replacement::KeepPartial,
        ] {
            for scope in [DamagedRowScope::Total, DamagedRowScope::Consecutive] {
                let options = Options::DEFAULT
                    .with_reading(Reading::Tiff)
                    .with_damaged_rows(u32::MAX)
                    .with_damaged_row_policy(DamagedRowPolicy::new(replacement, scope));
                let mut out = Vec::with_capacity(96 * params.stride());
                let mut decoder = Decoder::new(&coded, &params, &options).unwrap();
                let info = measure(|| {
                    while let Some(row) = decoder.next_row() {
                        row.append_to(&mut out);
                    }
                });
                assert_eq!(
                    info.count_total, 0,
                    "{mixed} {replacement:?} {scope:?}: {info:?}"
                );
                let decoded = decoder.finish();
                assert_eq!(
                    (
                        decoded.rows,
                        decoded.replaced,
                        decoded.max_consecutive_replaced
                    ),
                    (96, 18, 2)
                );
            }
        }
    }
}

/// `Scratch` allocates nothing on creation, allocates once on strip 0, and
/// allocates nothing across strips 1..N for multi-strip encode, multi-strip
/// decode (including damaged lookahead and narrower edge tiles), and G3/MH -> G4
/// transcoding via `Encoder::push_row`; shrinking `Limits::working` on reuse
/// strictly enforces the smaller cap.
#[test]
fn scratch_allocates_nothing_after_first_strip_for_encode_decode_and_transcode() {
    // 0. `Scratch::new()` does zero heap allocations.
    let mut ws = None;
    let info = measure(|| {
        ws = Some(Scratch::new());
    });
    assert_eq!(info.count_total, 0, "Scratch::new: {info:?}");
    let mut ws = ws.unwrap();

    let pixels = page();
    let expected_pixels = decoded_page();
    let stride = 319usize;
    let strip_rows = 32u32;

    // 1. Multi-strip one-shot & streaming encode: 0 allocations after strip 0.
    let strip_params_list = [
        Params::group4(2550, Polarity::BlackIs1).with_rows(strip_rows),
        Params::group4(2550, Polarity::BlackIs1)
            .with_bit_order(BitOrder::LsbFirst)
            .with_rows(strip_rows),
        Params::new(Coding::Group3, 2550, Polarity::BlackIs1)
            .with_align(Align::RowStart)
            .with_end_of_block(false)
            .with_rows(strip_rows),
        Params::new(Coding::Group3Mixed { k: 4 }, 2550, Polarity::BlackIs1)
            .with_end_of_line(true)
            .with_end_of_block(false)
            .with_rows(strip_rows),
    ];

    // Warm `ws` on strip 0 (<= 2 allocations of <= 16 KiB).
    let mut strip_buf = Vec::with_capacity(1 << 20);
    let info = measure(|| {
        ws.encode(
            &pixels[..strip_rows as usize * stride],
            &strip_params_list[0],
            &mut strip_buf,
        )
        .unwrap();
    });
    assert_eq!(info.count_total, 2, "warm strip 0: {info:?}");
    assert!(info.bytes_total <= 2 * 16 * 1024, "warm strip 0: {info:?}");

    // Strips 1..N across all encodings & both one-shot and streaming `ws.encoder`: 0 allocs!
    let mut encoded_strips: Vec<(Params, Vec<Vec<u8>>)> = Vec::new();
    for params in strip_params_list {
        let mut one_shot_strips = Vec::with_capacity(3);
        let mut streaming_strips = Vec::with_capacity(3);
        for _ in 0..3 {
            one_shot_strips.push(Vec::with_capacity(1 << 18));
            streaming_strips.push(Vec::with_capacity(1 << 18));
        }
        let info = measure(|| {
            for (i, band) in pixels.chunks(strip_rows as usize * stride).enumerate() {
                ws.encode(band, &params, &mut one_shot_strips[i]).unwrap();
                let mut enc = ws.encoder(&params).unwrap();
                for sub in band.chunks(8 * stride) {
                    enc.push(sub, &mut streaming_strips[i]).unwrap();
                }
                enc.finish(&mut streaming_strips[i]).unwrap();
            }
        });
        assert_eq!(
            info.count_total, 0,
            "multi-strip encode {params:?}: {info:?}"
        );
        assert_eq!(one_shot_strips, streaming_strips, "{params:?}");
        encoded_strips.push((params, one_shot_strips));
    }

    // 2. Multi-strip decode (`decode_into`, `scan`, `decoder`) across all readings: 0 allocs!
    let mut decoded_out = Vec::with_capacity(pixels.len());
    for (params, strips) in &encoded_strips {
        for reading in [Reading::Strict, Reading::Tiff, Reading::Pdfium] {
            let options = Options::for_params(params).with_reading(reading);
            decoded_out.clear();
            let info = measure(|| {
                for strip in strips {
                    let got = ws
                        .decode_into(strip, params, &options, &mut decoded_out)
                        .unwrap();
                    assert_eq!(got.rows, strip_rows);
                    let scanned = ws.scan(strip, params, &options).unwrap();
                    assert_eq!(scanned, got);
                }
            });
            assert_eq!(
                info.count_total, 0,
                "multi-strip decode {params:?} {reading:?}: {info:?}"
            );
            assert!(decoded_out == expected_pixels, "{params:?} {reading:?}");

            decoded_out.clear();
            let info = measure(|| {
                for strip in strips {
                    let mut dec = ws.decoder(strip, params, &options).unwrap();
                    while let Some(row) = dec.next_row() {
                        row.append_to(&mut decoded_out);
                    }
                    assert_eq!(dec.finish().rows, strip_rows);
                }
            });
            assert_eq!(
                info.count_total, 0,
                "multi-strip streaming decoder {params:?} {reading:?}: {info:?}"
            );
            assert!(decoded_out == expected_pixels, "{params:?} {reading:?}");
        }
    }

    // 3. Narrower right-edge tiles (2550 -> 128 -> 2550): 0 allocations!
    let edge_params = Params::group4(128, Polarity::BlackIs1).with_rows(4);
    let edge_pixels = vec![0x5au8; 4 * edge_params.stride()];
    let mut edge_coded = Vec::with_capacity(1024);
    let mut edge_decoded = Vec::with_capacity(1024);
    let info = measure(|| {
        ws.encode(&edge_pixels, &edge_params, &mut edge_coded)
            .unwrap();
        let got = ws
            .decode_into(
                &edge_coded,
                &edge_params,
                &Options::DEFAULT,
                &mut edge_decoded,
            )
            .unwrap();
        assert!(got.is_complete());
    });
    assert_eq!(info.count_total, 0, "edge tile reuse: {info:?}");
    assert_eq!(edge_decoded, edge_pixels);

    // 4. Damaged Group 3 lookahead strips reuse `spare` with 0 allocations after strip 0!
    let (flagged_coded, flagged_params, flagged_pixels) = flagged_block(true);
    let flagged_opts = Options::DEFAULT.with_damaged_rows(u32::MAX);
    let mut flagged_ws = Scratch::new();
    let mut flagged_out = Vec::with_capacity(flagged_pixels.len());
    // Strip 0 warms `reference`, `coding`, and `spare` (3 allocations).
    let warm_flagged = measure(|| {
        let got = flagged_ws
            .decode_into(
                &flagged_coded,
                &flagged_params,
                &flagged_opts,
                &mut flagged_out,
            )
            .unwrap();
        assert_eq!(got.rows, 96);
    });
    assert_eq!(
        warm_flagged.count_total, 3,
        "warm lookahead: {warm_flagged:?}"
    );
    // Strips 1..3: 0 allocations!
    let info = measure(|| {
        for _ in 0..3 {
            flagged_out.clear();
            let got = flagged_ws
                .decode_into(
                    &flagged_coded,
                    &flagged_params,
                    &flagged_opts,
                    &mut flagged_out,
                )
                .unwrap();
            assert_eq!(got.rows, 96);
        }
    });
    assert_eq!(info.count_total, 0, "reused lookahead strips: {info:?}");
    assert_eq!(flagged_out, flagged_pixels);

    // 5. Multi-strip MH -> G4 transcoding via `Scratch` + `Encoder::push_row`: 0 allocs after warm!
    let (mh_params, mh_strips) = &encoded_strips[2];
    let g4_strip_params = Params::group4(2550, Polarity::BlackIs1).with_rows(strip_rows);
    let mut dec_ws = Scratch::new();
    let mut enc_ws = Scratch::new();
    let mut g4_out = Vec::with_capacity(1 << 20);
    // Warm both scratch buffers on strip 0.
    {
        let mut dec = dec_ws
            .decoder(
                &mh_strips[0],
                mh_params,
                &Options::DEFAULT.with_reading(Reading::Tiff),
            )
            .unwrap();
        let mut enc = enc_ws.encoder(&g4_strip_params).unwrap();
        while let Some(row) = dec.next_row() {
            enc.push_row(&row, &mut g4_out).unwrap();
        }
        assert!(dec.finish().is_complete());
        enc.finish(&mut g4_out).unwrap();
    }
    assert_eq!(g4_out, encoded_strips[0].1[0]);
    // Strips 1 and 2 transcode with 0 heap allocations!
    let info = measure(|| {
        for (mh_strip, g4_strip) in mh_strips[1..3].iter().zip(&encoded_strips[0].1[1..3]) {
            g4_out.clear();
            let mut dec = dec_ws
                .decoder(
                    mh_strip,
                    mh_params,
                    &Options::DEFAULT.with_reading(Reading::Tiff),
                )
                .unwrap();
            let mut enc = enc_ws.encoder(&g4_strip_params).unwrap();
            while let Some(row) = dec.next_row() {
                enc.push_row(&row, &mut g4_out).unwrap();
            }
            assert!(dec.finish().is_complete());
            enc.finish(&mut g4_out).unwrap();
            assert_eq!(g4_out, *g4_strip);
        }
    });
    assert_eq!(
        info.count_total, 0,
        "multi-strip push_row transcode: {info:?}"
    );

    // 6. Shrinking `Limits::working` on reuse strictly enforces the smaller cap and bounds memory.
    let dense_params = Params::group4(5000, Polarity::BlackIs1).with_rows(2);
    let dense_pixels = vec![0b1010_1010u8; 2 * dense_params.stride()];
    let mut dense_coded = Vec::new();
    let mut cap_ws = Scratch::new();
    cap_ws
        .encode(&dense_pixels, &dense_params, &mut dense_coded)
        .unwrap();
    let tight = Options::new(Limits::DEFAULT.with_working(80));
    let info = measure(|| {
        let got = cap_ws.scan(&dense_coded, &dense_params, &tight).unwrap();
        assert_eq!(got.end, End::Cap(Cap::Working));
        assert_eq!(got.rows, 0);
    });
    // Both oversized encoder buffers (~40 KiB total) are freed before allocating the
    // two shrunk 14-element buffers (112 bytes total), so net live bytes drop and
    // total allocated bytes stay within the tight working cap plus sentinels.
    assert_eq!(info.count_total, 2, "tight cap shrink: {info:?}");
    assert!(
        info.bytes_total <= 2 * (10 + 4) * (core::mem::size_of::<u32>() as u64),
        "tight cap shrink bytes: {info:?}"
    );
    assert!(
        info.bytes_current < 0,
        "tight cap frees oversized buffers: {info:?}"
    );
}
