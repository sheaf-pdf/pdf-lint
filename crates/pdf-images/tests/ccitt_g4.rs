//! `encode_ccitt_g4`, through the public API alone: the dictionary it writes, its bytes beside
//! pdf-ccitt's own, the samples read back by this crate's decoder, what the image shows in each
//! polarity and kind, the same image as a Flate encoding of the same samples shows, and what it
//! refuses; and images whose `/Columns` or `/Rows` state a size past PDFium's fax limit, read
//! back under ISO 32000-2's rules and refused under PDFium's, a `/Columns` and a `/Rows` past
//! it as each rules read them, and an inline image's fax data read to where each rules end it.

use std::collections::BTreeMap;
use std::error::Error as _;

use pdf_images::pdf_ccitt::{self, Coding, FaultKind, Params, Polarity, Unencodable};
use pdf_images::pdf_content_streams::{CodedEnds, ImageStream, ResCx, operations};
use pdf_images::pdf_filters::Level;
use pdf_images::pdf_objects::fault::Place;
use pdf_images::pdf_objects::{
    Dict, Object, ObjectId, Resolve, Stream, Streams, Unreadable, Why, WithStreams, dict,
};
use pdf_images::{
    Bilevel, DecodeOptions, EncodeError, Error, Fault, ImageCodec, LimitKind, Limits, RgbaImage,
    SampleData, decode_inline_raw_with, decode_stream, decode_stream_raw_with, encode_ccitt_g4,
    encode_raw_flate,
};

const KINDS: [Bilevel; 2] = [Bilevel::Gray, Bilevel::Stencil];
const POLARITIES: [Polarity; 2] = [Polarity::WhiteIs1, Polarity::BlackIs1];

fn no_streams(objects: &BTreeMap<ObjectId, Object>) -> impl Resolve<'_> + Streams + Copy {
    WithStreams::new(objects, |id, _| {
        Err(Unreadable::new(id, Why::Damaged, "no indirect streams"))
    })
}

/// The bytes of each row of `width` pixels.
fn stride(width: u32) -> usize {
    (width as usize).div_ceil(8)
}

/// `samples` with the bits past `width` in each row's last byte cleared, as a decoder gives
/// them back.
fn pad_cleared(samples: &[u8], width: u32) -> Vec<u8> {
    let stride = stride(width);
    let mut out = samples.to_vec();
    let tail = width % 8;
    if tail != 0 {
        let mask = !(0xff_u8 >> tail);
        for row in out.chunks_mut(stride) {
            row[stride - 1] &= mask;
        }
    }
    out
}

/// A page of text-like marks: short black runs among long white ones, each row drawn from a
/// seeded generator, black the bit value `polarity` says, the pad bits set.
fn page(width: u32, height: u32, polarity: Polarity, seed: u64) -> Vec<u8> {
    let stride = stride(width);
    let mut state = seed | 1;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut out = vec![0_u8; stride * height as usize];
    for row in out.chunks_mut(stride) {
        let mut x = 0_u32;
        let mut black = false;
        while x < width {
            let run = if black {
                1 + (next() % 6) as u32
            } else {
                1 + (next() % 40) as u32
            };
            for at in x..(x + run).min(width) {
                if black {
                    row[(at / 8) as usize] |= 0x80 >> (at % 8);
                }
            }
            x = x.saturating_add(run);
            black = !black;
        }
        // Drawn black as 1; a 0 is black under `WhiteIs1`.
        if polarity == Polarity::WhiteIs1 {
            for byte in row.iter_mut() {
                *byte = !*byte;
            }
        }
        // The bits past the width aren't pixels: set, so that the encoder is seen not to read
        // them.
        let tail = width % 8;
        if tail != 0 {
            row[stride - 1] |= 0xff >> tail;
        }
    }
    out
}

/// `image` decoded to its samples under `options` and `limits`, and the faults given to the
/// sink, or why it isn't.
fn read(
    image: &Stream,
    options: &DecodeOptions<'_>,
    limits: &Limits,
) -> Result<(Vec<u8>, Vec<Fault>), Error> {
    let objects = BTreeMap::new();
    let mut faults: Vec<(Place, Fault)> = Vec::new();
    let raw = decode_stream_raw_with(
        no_streams(&objects),
        image,
        None,
        options,
        limits,
        &mut faults,
    )?;
    let faults = faults.into_iter().map(|(_, fault)| fault).collect();
    match raw.samples() {
        SampleData::Packed {
            bpc: 1,
            stride: s,
            data,
        } => {
            assert_eq!(*s, stride(raw.width()));
            Ok((data.clone(), faults))
        }
        other => panic!("not 1-bit packed samples: {other:?}"),
    }
}

/// `image` decoded to its samples under `options` and `limits`, with no fault given to the sink,
/// or why it isn't.
fn read_back_or_why(
    image: &Stream,
    options: &DecodeOptions<'_>,
    limits: &Limits,
) -> Result<Vec<u8>, Error> {
    let (samples, faults) = read(image, options, limits)?;
    assert!(faults.is_empty(), "{faults:?}");
    Ok(samples)
}

/// `encode_ccitt_g4`'s image decoded to its samples under `options` and `limits`, with no fault
/// given to the sink.
fn read_back(image: &Stream, options: &DecodeOptions<'_>, limits: &Limits) -> Vec<u8> {
    read_back_or_why(image, options, limits).unwrap()
}

/// What `image` shows, as `RGBA8`.
fn shown(image: &Stream, options: &DecodeOptions<'_>, limits: &Limits) -> RgbaImage {
    let objects = BTreeMap::new();
    decode_stream(no_streams(&objects), image, None, options, limits).unwrap()
}

/// What a fax image's decoder said in failing under ISO rules (`Error::Codec`).
fn fax_codec_error(read: Result<Vec<u8>, Error>) -> String {
    match read {
        Err(Error::Codec {
            codec: ImageCodec::CcittFax,
            detail,
        }) => detail,
        Ok(samples) => panic!("read, {} bytes", samples.len()),
        Err(other) => panic!("not Error::Codec for CcittFax: {other:?}"),
    }
}

/// Asserts that `read` was refused under PDFium's rules as `Error::Refused`.
fn assert_pdfium_refused(read: Result<Vec<u8>, Error>, context: &str) {
    match read {
        Err(Error::Refused {
            codec: ImageCodec::CcittFax,
            detail,
        }) => assert!(!detail.is_empty(), "{context}"),
        Ok(samples) => panic!("{context}: read, {} bytes", samples.len()),
        Err(other) => panic!("{context}: expected Error::Refused, got {other:?}"),
    }
}

/// The default limits, the width and the height raised to `side`.
fn sides_to(side: u32) -> Limits {
    let mut limits = Limits::DEFAULT;
    limits.max_width = side;
    limits.max_height = side;
    limits
}

/// Every limit an image's size meets raised as far as it goes.
fn every_limit_raised() -> Limits {
    let mut limits = sides_to(u32::MAX);
    limits.max_pixels = u64::MAX;
    limits.max_sample_bytes = usize::MAX;
    limits
}

/// `image` with `/Width` and `/Height` set, and in its `/DecodeParms` each of `parms`.
fn restated(image: &Stream, width: i64, height: i64, parms: &[(&str, i64)]) -> Stream {
    let mut image = image.clone();
    image.dict.set("Width", width);
    image.dict.set("Height", height);
    let mut decode_parms = image
        .dict
        .get("DecodeParms")
        .and_then(Object::as_dict)
        .unwrap()
        .clone();
    for &(key, value) in parms {
        decode_parms.set(key, value);
    }
    image.dict.set("DecodeParms", decode_parms);
    image
}

#[test]
fn the_dictionary_is_each_entry_in_order_and_nothing_else() {
    let samples = [0x00, 0x00, 0x3c, 0x0f, 0x3c, 0x0f];
    for kind in KINDS {
        for polarity in POLARITIES {
            let image = encode_ccitt_g4(&samples, 16, 3, kind, polarity).unwrap();

            let mut expected = dict! {
                "Type" => Object::name("XObject"),
                "Subtype" => Object::name("Image"),
                "Width" => 16_i64,
                "Height" => 3_i64,
            };
            match kind {
                Bilevel::Gray => expected.set("ColorSpace", Object::name("DeviceGray")),
                Bilevel::Stencil => expected.set("ImageMask", true),
                _ => unreachable!(),
            }
            expected.set("BitsPerComponent", 1_i64);
            if polarity == Polarity::BlackIs1 {
                expected.set("Decode", vec![Object::from(1_i64), Object::from(0_i64)]);
            }
            expected.set("Filter", Object::name("CCITTFaxDecode"));
            let mut parms = dict! {
                "K" => -1_i64,
                "Columns" => 16_i64,
                "Rows" => 3_i64,
            };
            if polarity == Polarity::BlackIs1 {
                parms.set("BlackIs1", true);
            }
            expected.set("DecodeParms", parms);
            // A stream's own, which `Stream::new` writes.
            let mut coded = Vec::new();
            let written = pdf_ccitt::encode(
                &samples,
                &Params::group4(16, polarity).with_rows(3),
                &mut coded,
            )
            .unwrap();
            expected.set("Length", coded.len() as i64);

            let keys = |d: &Dict| -> Vec<String> {
                d.iter()
                    .map(|(k, _)| String::from_utf8_lossy(k).into_owned())
                    .collect()
            };
            assert_eq!(keys(&image.dict), keys(&expected), "{kind:?} {polarity:?}");
            assert_eq!(image.dict, expected, "{kind:?} {polarity:?}");

            // The parameters are what the codec says read its block back, and the keys at
            // their defaults aren't written.
            let said = written.decode_parms();
            let parms = image
                .dict
                .get("DecodeParms")
                .and_then(Object::as_dict)
                .unwrap();
            let int = |key: &str| parms.get(key).and_then(Object::as_integer);
            assert_eq!(int("K"), Some(said.k));
            assert_eq!(int("Columns"), Some(said.columns));
            assert_eq!(int("Rows"), Some(said.rows));
            assert_eq!(
                parms
                    .get("BlackIs1")
                    .and_then(Object::as_bool)
                    .unwrap_or(false),
                said.black_is_1
            );
            for absent in [
                "EndOfBlock",
                "EndOfLine",
                "EncodedByteAlign",
                "DamagedRowsBeforeError",
            ] {
                assert!(parms.get(absent).is_none(), "{absent}");
            }
            assert!(said.end_of_block && !said.end_of_line && !said.encoded_byte_align);
        }
    }

    // `/Columns` is written at its default width too.
    let image = encode_ccitt_g4(&[0xff; 216], 1728, 1, Bilevel::Gray, Polarity::WhiteIs1).unwrap();
    let parms = image.dict.get("DecodeParms").and_then(Object::as_dict);
    let columns = parms
        .and_then(|p| p.get("Columns"))
        .and_then(Object::as_integer);
    assert_eq!(columns, Some(1728));
}

#[test]
fn the_bytes_are_the_codecs_for_the_same_rows() {
    // pdf-ccitt's own first example: three rows of 16 pixels, a 1 bit black.
    let rows = [0x00, 0x00, 0x3c, 0x0f, 0x3c, 0x0f];
    let seven = [0x97, 0x67, 0x9f, 0x80, 0x08, 0x00, 0x80];
    for kind in KINDS {
        let image = encode_ccitt_g4(&rows, 16, 3, kind, Polarity::BlackIs1).unwrap();
        assert_eq!(image.data.bytes(), Some(&seven[..]));
    }

    for (width, height) in [(1, 1), (9, 5), (1728, 40), (2550, 16)] {
        for polarity in POLARITIES {
            let samples = page(width, height, polarity, u64::from(width * 31 + height));
            let mut coded = Vec::new();
            pdf_ccitt::encode(
                &samples,
                &Params::group4(width, polarity).with_rows(height),
                &mut coded,
            )
            .unwrap();
            for kind in KINDS {
                let image = encode_ccitt_g4(&samples, width, height, kind, polarity).unwrap();
                assert_eq!(image.data.bytes(), Some(&coded[..]), "{width}x{height}");
            }

            // The page's complement under the other polarity is the same page.
            let other = match polarity {
                Polarity::WhiteIs1 => Polarity::BlackIs1,
                Polarity::BlackIs1 => Polarity::WhiteIs1,
            };
            let complement: Vec<u8> = samples.iter().map(|b| !b).collect();
            let image = encode_ccitt_g4(&complement, width, height, Bilevel::Gray, other).unwrap();
            assert_eq!(image.data.bytes(), Some(&coded[..]), "{width}x{height}");

            // The pad bits, set or cleared, aren't read.
            let cleared = pad_cleared(&samples, width);
            let image = encode_ccitt_g4(&cleared, width, height, Bilevel::Gray, polarity).unwrap();
            assert_eq!(image.data.bytes(), Some(&coded[..]), "{width}x{height}");
        }
    }
}

#[test]
fn every_small_image_reads_back_as_it_was_given() {
    let limits = Limits::DEFAULT;
    let mut images = 0;
    // Every row to 10 pixels wide, and every pair of rows to 5, the pad bits set.
    for (height, widest) in [(1_u32, 10_u32), (2, 5)] {
        for width in 1..=widest {
            let pixels = width * height;
            for bits in 0..(1_u32 << pixels) {
                let stride = stride(width);
                let mut samples = vec![0_u8; stride * height as usize];
                for y in 0..height {
                    for x in 0..width {
                        if (bits >> (y * width + x)) & 1 != 0 {
                            samples[y as usize * stride + (x / 8) as usize] |= 0x80 >> (x % 8);
                        }
                    }
                    if width % 8 != 0 {
                        samples[(y as usize + 1) * stride - 1] |= 0xff >> (width % 8);
                    }
                }
                for polarity in POLARITIES {
                    let image =
                        encode_ccitt_g4(&samples, width, height, Bilevel::Gray, polarity).unwrap();
                    assert_eq!(
                        read_back(&image, &DecodeOptions::PDFIUM, &limits),
                        pad_cleared(&samples, width),
                        "{width}x{height} {bits:#b} {polarity:?}"
                    );
                    images += 1;
                }
            }
        }
    }
    assert_eq!(images, 2 * (2046 + 1364));
}

#[test]
fn pages_to_65_535_a_side_read_back_as_they_were_given() {
    let mut limits = Limits::DEFAULT;
    limits.max_width = 65_535;
    limits.max_height = 65_535;
    let sizes = [
        (1, 4),
        (7, 4),
        (8, 4),
        (9, 4),
        (1728, 4),
        (2550, 4),
        (65_535, 4),
        (8, 65_535),
    ];
    for (width, height) in sizes {
        for polarity in POLARITIES {
            let samples = page(width, height, polarity, u64::from(width ^ (height << 8)));
            let expected = pad_cleared(&samples, width);
            for kind in KINDS {
                let image = encode_ccitt_g4(&samples, width, height, kind, polarity).unwrap();
                for options in [DecodeOptions::ISO, DecodeOptions::PDFIUM] {
                    assert!(
                        read_back(&image, &options, &limits) == expected,
                        "{width}x{height} {kind:?} {polarity:?} {:?}",
                        options.color.rules
                    );
                }
            }
        }
    }
}

#[test]
fn black_shows_black_in_each_polarity_and_kind() {
    // Black where `x + y` is a multiple of 3, on a page 11 by 4.
    let (width, height) = (11_u32, 4_u32);
    let is_black = |x: u32, y: u32| (x + y).is_multiple_of(3);
    let stencil = [200, 30, 60, 255];
    for polarity in POLARITIES {
        let mut samples = vec![0_u8; stride(width) * height as usize];
        for y in 0..height {
            for x in 0..width {
                let one = is_black(x, y) == (polarity == Polarity::BlackIs1);
                if one {
                    samples[y as usize * stride(width) + (x / 8) as usize] |= 0x80 >> (x % 8);
                }
            }
        }
        for kind in KINDS {
            let image = encode_ccitt_g4(&samples, width, height, kind, polarity).unwrap();
            for mut options in [DecodeOptions::ISO, DecodeOptions::PDFIUM] {
                options.stencil_color = stencil;
                let rgba = shown(&image, &options, &Limits::DEFAULT);
                for y in 0..height {
                    for x in 0..width {
                        let shown = match (kind, is_black(x, y)) {
                            (Bilevel::Gray, true) => [0, 0, 0, 255],
                            (Bilevel::Gray, false) => [255, 255, 255, 255],
                            (_, true) => stencil,
                            (_, false) => [0, 0, 0, 0],
                        };
                        assert_eq!(
                            rgba.pixel(x, y),
                            Some(shown),
                            "({x}, {y}) {kind:?} {polarity:?} {:?}",
                            options.color.rules
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn the_image_shows_what_its_flate_twins_show() {
    let (width, height) = (37_u32, 9_u32);
    let limits = Limits::DEFAULT;
    for polarity in POLARITIES {
        let samples = page(width, height, polarity, 0x5eed);
        for kind in KINDS {
            let image = encode_ccitt_g4(&samples, width, height, kind, polarity).unwrap();
            for options in [DecodeOptions::ISO, DecodeOptions::PDFIUM] {
                let fax = shown(&image, &options, &limits);

                // Re-encoded with Flate from what was read back.
                let objects = BTreeMap::new();
                let mut faults: Vec<(Place, Fault)> = Vec::new();
                let raw = decode_stream_raw_with(
                    no_streams(&objects),
                    &image,
                    None,
                    &options,
                    &limits,
                    &mut faults,
                )
                .unwrap();
                assert!(faults.is_empty(), "{faults:?}");
                let flate = encode_raw_flate(&raw, None, Level::DEFAULT).unwrap();
                assert!(flate.smask.is_none());
                let twin = shown(&flate.stream, &options, &limits);
                assert_eq!(twin, fax, "{kind:?} {polarity:?}");

                // And the caller's own samples, unfiltered, under the same dictionary.
                let mut dict = Dict::new();
                for (key, value) in image.dict.iter() {
                    if key != b"Filter" && key != b"DecodeParms" {
                        dict.set(key, value.clone());
                    }
                }
                let plain = Stream::new(dict, samples.clone());
                assert_eq!(
                    shown(&plain, &options, &limits),
                    fax,
                    "{kind:?} {polarity:?}"
                );
            }
        }
    }
}

#[test]
fn a_size_of_none_or_samples_of_the_wrong_length_are_refused() {
    for kind in KINDS {
        for polarity in POLARITIES {
            for (width, height) in [(0, 3), (16, 0), (0, 0)] {
                assert_eq!(
                    encode_ccitt_g4(&[], width, height, kind, polarity),
                    Err(EncodeError::Dimensions { width, height })
                );
            }
            // 13 pixels wide is two bytes a row: 6 bytes for 3 rows.
            for given in [5, 7, 4, 0] {
                let samples = vec![0xff; given];
                assert_eq!(
                    encode_ccitt_g4(&samples, 13, 3, kind, polarity),
                    Err(EncodeError::BufferLength {
                        actual: given,
                        expected: 6,
                    })
                );
            }
            // Rows of whole bytes and none to spare: a wide row's bytes rounded up.
            assert_eq!(
                encode_ccitt_g4(&[0; 8191], 65_529, 1, kind, polarity),
                Err(EncodeError::BufferLength {
                    actual: 8191,
                    expected: 8192,
                })
            );
        }
    }

    // The codec's own refusal, wrapped, says the codec's words and is its whole message.
    let error = EncodeError::from(Unencodable::Columns);
    assert_eq!(error, EncodeError::Fax(Unencodable::Columns));
    assert_eq!(error.to_string(), Unencodable::Columns.to_string());
    assert!(error.source().is_none());
}

#[test]
fn images_past_65_535_read_back_under_iso_rules_where_limits_allow() {
    assert_eq!(pdf_ccitt::PDFIUM_MAX_DIMENSION, 65_535);
    for (width, height) in [(70_000_u32, 16_u32), (16, 70_000), ((1 << 20) + 5, 2)] {
        let raised = sides_to(width.max(height));
        let over = if width > height {
            Error::Limit {
                kind: LimitKind::Width,
                value: u64::from(width),
                max: 32_768,
            }
        } else {
            Error::Limit {
                kind: LimitKind::Height,
                value: u64::from(height),
                max: 32_768,
            }
        };
        for polarity in POLARITIES {
            let samples = page(width, height, polarity, u64::from(width ^ (height << 4)));
            let expected = pad_cleared(&samples, width);
            for kind in KINDS {
                let image = encode_ccitt_g4(&samples, width, height, kind, polarity).unwrap();
                let at = format!("{width}x{height} {kind:?} {polarity:?}");

                // Under ISO 32000-2's rules, the limits are the bound.
                let read = read_back_or_why(&image, &DecodeOptions::ISO, &raised);
                assert!(read.as_ref().is_ok_and(|back| *back == expected), "{at}");

                // Under PDFium's, PDFium's fax limit is: it makes no decoder of `/Columns` or
                // `/Rows` past it, and these state the image's own size, so it draws nothing.
                assert_pdfium_refused(
                    read_back_or_why(&image, &DecodeOptions::PDFIUM, &raised),
                    &at,
                );

                // Under the default limits, a limit under either, as before.
                for options in [DecodeOptions::ISO, DecodeOptions::PDFIUM] {
                    let read = read_back_or_why(&image, &options, &Limits::DEFAULT);
                    assert_eq!(read.err().as_ref(), Some(&over), "{at}");
                }
            }
        }
    }
}

/// A row with more changes than the fax decoder's own default holds, 2,097,152 of them in its
/// 16 MiB of working rows, is read where the limits allow: the decoder's working cap is the
/// image's, 8 bytes a column, a third row's 4 more where damaged rows are tolerated, and the
/// sample budget counts it with the image's bytes.
#[test]
fn a_row_of_more_changes_than_2_097_152_reads_back_where_limits_allow() {
    // One row of alternating pixels, a change at every column.
    let width = (1_u32 << 21) + 64;
    let samples = vec![0x55_u8; stride(width)];
    let image = encode_ccitt_g4(&samples, width, 1, Bilevel::Gray, Polarity::WhiteIs1).unwrap();
    let read = read_back_or_why(&image, &DecodeOptions::ISO, &every_limit_raised());
    assert!(read.is_ok_and(|back| back == samples));

    // The budget that holds it is its bytes and its working rows; a byte less refuses it, in
    // the limit's own error, before anything is decoded.
    let bytes = stride(width) + 8 * width as usize;
    let mut tight = every_limit_raised();
    tight.max_sample_bytes = bytes;
    let read = read_back_or_why(&image, &DecodeOptions::ISO, &tight);
    assert!(read.is_ok_and(|back| back == samples));
    tight.max_sample_bytes = bytes - 1;
    let read = read_back_or_why(&image, &DecodeOptions::ISO, &tight);
    assert_eq!(
        read.err(),
        Some(Error::Limit {
            kind: LimitKind::SampleBytes,
            value: bytes as u64,
            max: bytes as u64 - 1,
        })
    );

    // Under the default limits the working rows are a small part of the budget: 256 KiB at
    // the widest image they allow, and 12 bytes a column only where `/DamagedRowsBeforeError`
    // applies (Group 3 with `/EndOfLine` under `Rules::Iso`), never in Group 4 or under PDFium.
    let white = encode_ccitt_g4(&[0xff; 6], 16, 3, Bilevel::Gray, Polarity::WhiteIs1).unwrap();
    for damaged in [0, 1] {
        let bytes = 6 + 8 * 16;
        let image = restated(&white, 16, 3, &[("DamagedRowsBeforeError", damaged)]);
        let mut tight = Limits::DEFAULT;
        tight.max_sample_bytes = bytes;
        let read = read_back_or_why(&image, &DecodeOptions::ISO, &tight);
        assert_eq!(read, Ok(vec![0xff; 6]), "Group 4, {damaged}");
        tight.max_sample_bytes = bytes - 1;
        let read = read_back_or_why(&image, &DecodeOptions::ISO, &tight);
        assert_eq!(
            read.err(),
            Some(Error::Limit {
                kind: LimitKind::SampleBytes,
                value: bytes as u64,
                max: bytes as u64 - 1,
            }),
            "Group 4, {damaged}"
        );
    }

    let mut g3_coded = Vec::new();
    let g3_params = Params::new(Coding::Group3, 16, Polarity::WhiteIs1)
        .with_rows(3)
        .with_end_of_line(true);
    pdf_ccitt::encode(&[0xff; 6], &g3_params, &mut g3_coded).unwrap();
    let mut g3_no_eol = Vec::new();
    let no_eol_params = Params::new(Coding::Group3, 16, Polarity::WhiteIs1).with_rows(3);
    pdf_ccitt::encode(&[0xff; 6], &no_eol_params, &mut g3_no_eol).unwrap();
    for (options, eol, coded, damaged, bytes) in [
        (&DecodeOptions::ISO, true, &g3_coded, 0, 6 + 8 * 16),
        (&DecodeOptions::ISO, true, &g3_coded, 1, 6 + 12 * 16),
        (&DecodeOptions::ISO, false, &g3_no_eol, 1, 6 + 8 * 16),
        (&DecodeOptions::PDFIUM, true, &g3_coded, 1, 6 + 8 * 16),
    ] {
        let g3 = Stream::new(
            dict! {
                "Subtype" => Object::name("Image"),
                "Width" => 16_i64,
                "Height" => 3_i64,
                "ColorSpace" => Object::name("DeviceGray"),
                "BitsPerComponent" => 1_i64,
                "Filter" => Object::name("CCITTFaxDecode"),
                "DecodeParms" => dict! {
                    "K" => 0_i64,
                    "Columns" => 16_i64,
                    "Rows" => 3_i64,
                    "EndOfLine" => eol,
                    "DamagedRowsBeforeError" => damaged,
                },
            },
            coded.clone(),
        );
        let mut tight = Limits::DEFAULT;
        tight.max_sample_bytes = bytes;
        let read = read_back_or_why(&g3, options, &tight);
        assert_eq!(
            read,
            Ok(vec![0xff; 6]),
            "Group 3 eol={eol} {damaged} {:?}",
            options.color.rules
        );
        tight.max_sample_bytes = bytes - 1;
        let read = read_back_or_why(&g3, options, &tight);
        assert_eq!(
            read.err(),
            Some(Error::Limit {
                kind: LimitKind::SampleBytes,
                value: bytes as u64,
                max: bytes as u64 - 1,
            }),
            "Group 3 eol={eol} {damaged} {:?}",
            options.color.rules
        );
    }
}

#[test]
fn the_two_rules_read_alike_to_65_535_a_side_and_part_at_65_536() {
    let limits = sides_to(65_536);
    for (width, height) in [(65_535, 3), (3, 65_535), (65_536, 3), (3, 65_536)] {
        for polarity in POLARITIES {
            let samples = page(width, height, polarity, u64::from(width + height));
            let expected = pad_cleared(&samples, width);
            let image = encode_ccitt_g4(&samples, width, height, Bilevel::Gray, polarity).unwrap();
            let at = format!("{width}x{height} {polarity:?}");
            let iso = read_back_or_why(&image, &DecodeOptions::ISO, &limits);
            assert!(iso.is_ok_and(|back| back == expected), "{at}");
            let pdfium = read_back_or_why(&image, &DecodeOptions::PDFIUM, &limits);
            if width.max(height) <= 65_535 {
                assert!(pdfium.is_ok_and(|back| back == expected), "{at}");
            } else {
                // `/Columns` or `/Rows` of 65,536, which the encoder writes from the size.
                assert_pdfium_refused(pdfium, &at);
            }
        }
    }
}

#[test]
fn a_columns_past_65_535_is_read_as_each_rules_say() {
    // Rows coded at a width, in an image 16 wide: the decoder reads each row whole, and the
    // image holds its first 16 pixels.
    for coded in [65_535_u32, 65_536, 70_000] {
        let rows = 4;
        let samples = page(coded, rows, Polarity::BlackIs1, u64::from(coded));
        let image =
            encode_ccitt_g4(&samples, coded, rows, Bilevel::Gray, Polarity::BlackIs1).unwrap();
        let narrow = restated(&image, 16, i64::from(rows), &[]);
        let parms = narrow.dict.get("DecodeParms").and_then(Object::as_dict);
        let columns = parms
            .and_then(|p| p.get("Columns"))
            .and_then(Object::as_integer);
        assert_eq!(columns, Some(i64::from(coded)));
        let expected: Vec<u8> = samples
            .chunks(stride(coded))
            .flat_map(|row| &row[..2])
            .copied()
            .collect();

        let raised = sides_to(coded);
        let iso = read_back_or_why(&narrow, &DecodeOptions::ISO, &raised);
        assert!(iso.is_ok_and(|back| back == expected), "{coded}");
        let pdfium = read_back_or_why(&narrow, &DecodeOptions::PDFIUM, &raised);
        if coded <= 65_535 {
            assert!(pdfium.is_ok_and(|back| back == expected), "{coded}");
        } else {
            assert_pdfium_refused(pdfium, &coded.to_string());
        }

        // Under the default limits, the columns are held to the width's limit under ISO
        // 32000-2's rules, and refused by PDFium's limit, which comes first, under PDFium's.
        let held = Error::Limit {
            kind: LimitKind::Width,
            value: u64::from(coded),
            max: 32_768,
        };
        let iso = read_back_or_why(&narrow, &DecodeOptions::ISO, &Limits::DEFAULT);
        assert_eq!(iso.err().as_ref(), Some(&held));
        let pdfium = read_back_or_why(&narrow, &DecodeOptions::PDFIUM, &Limits::DEFAULT);
        if coded <= 65_535 {
            assert_eq!(pdfium.err().as_ref(), Some(&held));
        } else {
            assert_pdfium_refused(pdfium, &coded.to_string());
        }
    }
}

/// `image` with `/Rows` set in its `/DecodeParms`, and `/EndOfBlock false` beside it unless
/// `end_of_block`.
fn with_rows(image: &Stream, rows: i64, end_of_block: bool) -> Stream {
    let mut image = image.clone();
    let parms = image.dict.get("DecodeParms").and_then(Object::as_dict);
    let mut parms = parms.unwrap().clone();
    parms.set("Rows", rows);
    if !end_of_block {
        parms.set("EndOfBlock", false);
    }
    image.dict.set("DecodeParms", parms);
    image
}

/// What a fault says, the fax decoder's by its kind and its row, without the bit.
#[derive(Debug, PartialEq)]
enum Said {
    Fax(FaultKind, u32),
    Image(Fault),
}

/// What `faults` say, in order.
fn said(faults: &[Fault]) -> Vec<Said> {
    faults
        .iter()
        .map(|fault| match fault {
            Fault::Fax(fax) => Said::Fax(fax.kind, fax.row),
            other => Said::Image(*other),
        })
        .collect()
}

#[test]
fn a_rows_past_65_535_is_the_rows_said_under_iso_rules() {
    // 16 by 70,000, white to its 65,535th row and black from the 65,536th on: 4,465 black rows.
    let (width, height, white_rows) = (16_u32, 70_000_u32, 65_535_u32);
    let mut samples = vec![0xff_u8; 2 * height as usize];
    samples[2 * white_rows as usize..].fill(0x00);
    let tall = encode_ccitt_g4(&samples, width, height, Bilevel::Gray, Polarity::WhiteIs1).unwrap();
    let limits = sides_to(height);
    let black_rows = |back: &[u8]| back.chunks(2).filter(|row| *row == [0, 0]).count();

    for end_of_block in [true, false] {
        // A count short of the image's height is where the data is said to end: the rows to it
        // are read, the rest left white, and the image reported cut short; where the data is
        // said to end in its end-of-block pattern, the rows that follow in its place are said
        // too. 65,535 and 65,536 are a count like any other.
        for (rows, black) in [
            (100, 0),
            (65_535, 0),
            (65_536, 1),
            (66_000, 465),
            (69_999, 4_464),
        ] {
            let stated = with_rows(&tall, rows, end_of_block);
            let (back, faults) = read(&stated, &DecodeOptions::ISO, &limits).unwrap();
            let at = format!("/Rows {rows}, /EndOfBlock {end_of_block}");
            assert_eq!(black_rows(&back), black, "{at}");
            assert_eq!(
                back[..2 * rows as usize],
                samples[..2 * rows as usize],
                "{at}"
            );
            let row = u32::try_from(rows).unwrap();
            let mut reported = vec![Said::Image(Fault::TruncatedFax)];
            if end_of_block {
                reported.insert(0, Said::Fax(FaultKind::DataAfterRows, row));
            }
            assert_eq!(said(&faults), reported, "{at}");
        }
        // The height, or no count, reads the image whole.
        for rows in [i64::from(height), 0, -1] {
            let stated = with_rows(&tall, rows, end_of_block);
            let read = read_back_or_why(&stated, &DecodeOptions::ISO, &limits);
            assert!(read.is_ok_and(|back| back == samples), "/Rows {rows}");
        }
        // A count past the height reads it whole too, its height of rows. The data's
        // end-of-block pattern ends it short of the count, which is said, as is the pattern
        // where the data is said to have none.
        for rows in [80_000, 1 << 32, i64::MAX] {
            let stated = with_rows(&tall, rows, end_of_block);
            let (back, faults) = read(&stated, &DecodeOptions::ISO, &limits).unwrap();
            assert!(back == samples, "/Rows {rows}");
            let mut reported = vec![Said::Fax(FaultKind::MissingRows, height)];
            if !end_of_block {
                reported.insert(0, Said::Fax(FaultKind::StrayEndOfBlock, height));
            }
            let at = format!("/Rows {rows}, /EndOfBlock {end_of_block}");
            assert_eq!(said(&faults), reported, "{at}");
        }
    }

    // Under PDFium's rules an image is drawn from its height of rows, whatever `/Rows` says, as
    // PDFium asks its decoder for that many: 16 by 8, its last four rows black, the data said to
    // have no end-of-block pattern, so that under ISO 32000-2's rules a count past the height is
    // reported, and under PDFium's nothing is, the image whole at any count.
    let mut samples = vec![0xff_u8; 2 * 8];
    samples[8..].fill(0x00);
    let small = encode_ccitt_g4(&samples, 16, 8, Bilevel::Gray, Polarity::WhiteIs1).unwrap();
    for (rows, iso, pdfium) in [
        (5, (1, true), (4, false)),
        (8, (4, false), (4, false)),
        (9, (4, true), (4, false)),
        (65_535, (4, true), (4, false)),
        (65_536, (4, true), (4, false)),
        (i64::MAX, (4, true), (4, false)),
    ] {
        let stated = with_rows(&small, rows, false);
        for (options, (black, reported)) in
            [(DecodeOptions::ISO, iso), (DecodeOptions::PDFIUM, pdfium)]
        {
            let (back, faults) = read(&stated, &options, &Limits::DEFAULT).unwrap();
            let at = format!("/Rows {rows} under {:?}", options.color.rules);
            assert_eq!(black_rows(&back), black, "{at}");
            assert_eq!(!faults.is_empty(), reported, "{at}: {faults:?}");
        }
    }
}

#[test]
fn columns_no_u32_or_limit_holds_are_refused_before_anything_is_made() {
    // Three white rows 16 wide: each row a single code, which reads to the row's end at any
    // width, so that the decoder would be given each row whole.
    let white = encode_ccitt_g4(&[0xff; 6], 16, 3, Bilevel::Gray, Polarity::WhiteIs1).unwrap();
    let mut budgeted = every_limit_raised();
    budgeted.max_sample_bytes = Limits::DEFAULT.max_sample_bytes;

    // A `/Columns` no `u32` holds is refused in its own words under ISO 32000-2's rules, before
    // the decoder is made. Under PDFium's it's held in 32 bits, as PDFium holds an integer: one
    // below 0 there, as -1 and 2^32 - 1 are, makes no decoder; one past 32 bits is 0, which is the
    // image's width, so the image reads.
    for limits in [Limits::DEFAULT, every_limit_raised()] {
        for columns in [1 << 32, i64::MAX, -1, i64::MIN] {
            let image = restated(&white, 16, 3, &[("Columns", columns)]);
            let iso = fax_codec_error(read_back_or_why(&image, &DecodeOptions::ISO, &limits));
            assert_eq!(iso, format!("invalid /Columns ({columns})"));
            let pdfium = read_back_or_why(&image, &DecodeOptions::PDFIUM, &limits);
            if columns == -1 {
                assert_pdfium_refused(pdfium, "/Columns -1");
            } else {
                assert_eq!(pdfium, Ok(vec![0xff; 6]), "/Columns {columns}");
            }
        }
    }

    // Under ISO 32000-2's rules the decoder takes any `u32` of columns, so what holds a row is
    // the limits: the width's, then the sample budget, which counts with the image's bytes the
    // decoder's row, where `/Columns` isn't the width, and its working rows, 8 bytes a column. A
    // row of 2^24 columns, 2 MiB, and 128 MiB of working rows, is read where they allow it, and
    // refused at a byte of budget less.
    let wide_row = restated(&white, 16, 3, &[("Columns", 1 << 24)]);
    let read = read_back_or_why(&wide_row, &DecodeOptions::ISO, &every_limit_raised());
    assert_eq!(read, Ok(vec![0xff; 6]));
    let bytes = 6 + (1 << 21) + (8 << 24);
    let mut tight = every_limit_raised();
    tight.max_sample_bytes = bytes;
    let read = read_back_or_why(&wide_row, &DecodeOptions::ISO, &tight);
    assert_eq!(read, Ok(vec![0xff; 6]));
    tight.max_sample_bytes = bytes - 1;
    let read = read_back_or_why(&wide_row, &DecodeOptions::ISO, &tight);
    assert_eq!(
        read.err(),
        Some(Error::Limit {
            kind: LimitKind::SampleBytes,
            value: bytes as u64,
            max: bytes as u64 - 1,
        })
    );
    let read = read_back_or_why(&wide_row, &DecodeOptions::ISO, &Limits::DEFAULT);
    assert_eq!(
        read.err(),
        Some(Error::Limit {
            kind: LimitKind::Width,
            value: 1 << 24,
            max: 32_768,
        })
    );

    // `/Columns` 4,294,967,295, a row of 512 MiB and working rows of 8 bytes a column: the
    // width's limit under the default limits, and the sample budget's with the width's raised,
    // each before anything is allocated; -1 in 32 bits under PDFium's rules, which makes no
    // decoder.
    let widest = restated(&white, 16, 3, &[("Columns", i64::from(u32::MAX))]);
    let read = read_back_or_why(&widest, &DecodeOptions::ISO, &Limits::DEFAULT);
    assert_eq!(
        read.err(),
        Some(Error::Limit {
            kind: LimitKind::Width,
            value: u64::from(u32::MAX),
            max: 32_768,
        })
    );
    let read = read_back_or_why(&widest, &DecodeOptions::ISO, &budgeted);
    assert_eq!(
        read.err(),
        Some(Error::Limit {
            kind: LimitKind::SampleBytes,
            value: (1 << 29) + 6 + 8 * u64::from(u32::MAX),
            max: 256 << 20,
        })
    );
    for limits in [Limits::DEFAULT, budgeted] {
        assert_pdfium_refused(
            read_back_or_why(&widest, &DecodeOptions::PDFIUM, &limits),
            "/Columns u32::MAX",
        );
    }

    // An image that wide, its `/Columns` 0 for its width: its own row is 512 MiB, past the
    // default budget with or without the decoder's working rows, and refused before anything is
    // allocated; and columns past PDFium's limit under PDFium's rules.
    let wide = restated(
        &white,
        i64::from(u32::MAX),
        1,
        &[("Columns", 0), ("Rows", 1)],
    );
    let iso = read_back_or_why(&wide, &DecodeOptions::ISO, &budgeted);
    assert_eq!(
        iso.err(),
        Some(Error::Limit {
            kind: LimitKind::SampleBytes,
            value: (1 << 29) + 8 * u64::from(u32::MAX),
            max: 256 << 20,
        })
    );
    for limits in [every_limit_raised(), budgeted] {
        assert_pdfium_refused(
            read_back_or_why(&wide, &DecodeOptions::PDFIUM, &limits),
            "/Width u32::MAX",
        );
    }
}

/// What an inline fax image, 8 by 1 in Group 4 with `data` between its `ID` and ` EI`, reads as
/// under `options`, its end found as `ends` say: the bytes of the stream PDFium keeps of it, its
/// samples, and the faults given.
fn inline_fax(
    data: &[u8],
    ends: CodedEnds,
    options: &DecodeOptions<'_>,
) -> (usize, Vec<u8>, Vec<Fault>) {
    let mut content = b"BI /W 8 /H 1 /BPC 1 /CS /G /F /CCF /DP << /K -1 /Columns 8 >> ID ".to_vec();
    content.extend_from_slice(data);
    content.extend_from_slice(b" EI");
    let mut limits = Limits::DEFAULT;
    limits.content.coded_ends = ends;
    let op = operations(&content, &ResCx::none(), &limits.content)
        .next()
        .unwrap()
        .unwrap();
    let inline = op.inline_image().unwrap();
    let ImageStream::Data(kept) = inline.stream() else {
        panic!("no stream kept");
    };
    let objects = BTreeMap::new();
    let mut faults: Vec<(Place, Fault)> = Vec::new();
    let raw = decode_inline_raw_with(
        no_streams(&objects),
        &inline,
        &content,
        None,
        options,
        &limits,
        &mut faults,
    )
    .unwrap();
    let SampleData::Packed { data: samples, .. } = raw.samples() else {
        panic!("not packed samples");
    };
    let faults = faults.into_iter().map(|(_, fault)| fault).collect();
    (kept.len(), samples.clone(), faults)
}

/// Under ISO 32000-2's rules an inline image's fax data is read to the white-space before its
/// `EI` (8.9.7), not to the end of the stream PDFium keeps, which cuts the end-of-block pattern
/// where one of its bytes is white-space to PDFium: so a conforming image is said to have no
/// fault however its end is found, and one that lacks its pattern is said to.
#[test]
fn an_inline_images_fax_data_is_read_to_its_own_end_under_iso_rules() {
    // One white row and Group 4's end-of-block pattern, as the encoder writes them. PDFium's
    // decoder stops after the row, in the first byte, and its tokenizer reads 0x00 and 0x80 as
    // white-space: the stream it keeps is two bytes, the pattern cut.
    let mut whole = Vec::new();
    let params = Params::group4(8, Polarity::WhiteIs1).with_rows(1);
    pdf_ccitt::encode(&[0xff], &params, &mut whole).unwrap();
    assert_eq!(whole, [0x80, 0x08, 0x00, 0x80]);
    for (ends, kept) in [(CodedEnds::Decoded, 2), (CodedEnds::StandIn, 4)] {
        for options in [DecodeOptions::ISO, DecodeOptions::PDFIUM] {
            let at = format!("{ends:?} under {:?}", options.color.rules);
            assert_eq!(
                inline_fax(&whole, ends, &options),
                (kept, vec![0xff], vec![]),
                "{at}"
            );
        }
    }

    // The same data without the pattern's second code: the pattern is missing in the file, and
    // under ISO 32000-2's rules that is said, at the same bit however the end is found; under
    // PDFium's nothing is, as its decoder reads no pattern.
    let cut = &whole[..2];
    let mut said = Vec::new();
    for ends in [CodedEnds::Decoded, CodedEnds::StandIn] {
        let (_, samples, faults) = inline_fax(cut, ends, &DecodeOptions::ISO);
        assert_eq!(samples, [0xff], "{ends:?}");
        let [Fault::Fax(fault)] = faults[..] else {
            panic!("{ends:?}: {faults:?}");
        };
        assert_eq!(
            (fault.kind, fault.row),
            (FaultKind::DataAfterRows, 1),
            "{ends:?}"
        );
        said.push(fault);
        let (_, samples, faults) = inline_fax(cut, ends, &DecodeOptions::PDFIUM);
        assert_eq!((samples, faults), (vec![0xff], vec![]), "{ends:?}");
    }
    assert_eq!(said[0], said[1]);
}

/// When `/Columns` differs from `/Width`, `height * stride` can exceed `u32::MAX` while the
/// image's own samples, single-row scratch buffer, and working rows fit comfortably inside
/// `Limits::DEFAULT.max_sample_bytes`: fitting `pdf_ccitt::Limits` via `with_rows` (`u64`) decodes
/// every row without saturating at 4 GiB, under both `Rules::Iso` and `Rules::Pdfium`.
#[test]
fn wide_columns_whose_row_stride_passes_u32_max_decode_every_row() {
    // A row with column 0 black (`[0..1)` black, `[1..columns)` white) encodes identically in
    // Group 4 for any `columns >= 2`: row 0 is `H`, white 0, black 1, `V(0)` (`b1 == columns`),
    // and every subsequent row is three `V(0)` codes (`b1` at 0, 1, and `columns`). Under
    // `BlackIs1`, a decoded row is `0x80` while an unreached row filled white is `0x00`.
    let black_col0 = |rows: u32, end_of_block: bool| -> Vec<u8> {
        let pixels = [0x80_u8, 0x00].repeat(rows as usize);
        let params = Params::group4(16, Polarity::BlackIs1)
            .with_rows(rows)
            .with_end_of_block(end_of_block);
        let mut coded = Vec::new();
        pdf_ccitt::encode(&pixels, &params, &mut coded).unwrap();
        coded
    };
    let make_stream = |height: u32, columns: u32, rows: u32, coded: Vec<u8>| -> Stream {
        Stream::new(
            dict! {
                "Subtype" => Object::name("Image"),
                "Width" => 1_i64,
                "Height" => i64::from(height),
                "ColorSpace" => Object::name("DeviceGray"),
                "BitsPerComponent" => 1_i64,
                "Decode" => vec![Object::from(1_i64), Object::from(0_i64)],
                "Filter" => Object::name("CCITTFaxDecode"),
                "DecodeParms" => dict! {
                    "K" => -1_i64,
                    "Columns" => i64::from(columns),
                    "Rows" => i64::from(rows),
                    "BlackIs1" => true,
                },
            },
            coded,
        )
    };

    // Under `Rules::Iso`: `width = 1`, `height = 2,049`, `/Columns = 1 << 24` (`stride = 2 MiB`,
    // `height * stride = 4,297,064,448 > u32::MAX`, while `2,049 + 2 MiB + 128 MiB < 256 MiB`).
    let iso_columns = 1_u32 << 24;
    let iso_height = 2_049_u32;
    assert!(u64::from(iso_height) * (iso_columns.div_ceil(8) as u64) > u64::from(u32::MAX));
    let mut iso_limits = Limits::DEFAULT;
    iso_limits.max_width = iso_columns;
    let want_iso = vec![0x80_u8; iso_height as usize];

    // 1. `/Rows == height` with EOFB: clean decode of all 2,049 rows.
    let clean = make_stream(
        iso_height,
        iso_columns,
        iso_height,
        black_col0(iso_height, true),
    );
    assert_eq!(
        read(&clean, &DecodeOptions::ISO, &iso_limits).unwrap(),
        (want_iso.clone(), vec![])
    );

    // 2. `/Rows == height` without EOFB: `after_rows` still runs after row 2,049 (`left == 0`).
    let no_eob = make_stream(
        iso_height,
        iso_columns,
        iso_height,
        black_col0(iso_height, false),
    );
    let (back, faults) = read(&no_eob, &DecodeOptions::ISO, &iso_limits).unwrap();
    assert_eq!(back, want_iso);
    assert_eq!(
        said(&faults),
        [Said::Fax(FaultKind::NoEndOfBlock, iso_height)]
    );

    // 3. `/Rows == height + 100` with 2,149 coded rows: capped cleanly at `height` (no fault).
    let capped = make_stream(
        iso_height,
        iso_columns,
        iso_height + 100,
        black_col0(iso_height + 100, true),
    );
    assert_eq!(
        read(&capped, &DecodeOptions::ISO, &iso_limits).unwrap(),
        (want_iso.clone(), vec![])
    );

    // 4. `/Rows == height + 100` with only 2,049 coded rows + EOFB: `MissingRows` still fires.
    let short_of_stated = make_stream(
        iso_height,
        iso_columns,
        iso_height + 100,
        black_col0(iso_height, true),
    );
    let (back, faults) = read(&short_of_stated, &DecodeOptions::ISO, &iso_limits).unwrap();
    assert_eq!(back, want_iso);
    assert_eq!(
        said(&faults),
        [Said::Fax(FaultKind::MissingRows, iso_height)]
    );

    // Under `Rules::Pdfium`: `width = 1`, `height = 524,289`, `/Columns = 65,535`, `/Rows = 65,535`
    // (`height * stride = 524,289 * 8,192 = 4,294,975,488 > u32::MAX`, RAM < 1.1 MiB).
    let pdfium_height = 524_289_u32;
    assert!(u64::from(pdfium_height) * 8_192 > u64::from(u32::MAX));
    let mut pdfium_limits = Limits::DEFAULT;
    pdfium_limits.max_width = 65_535;
    pdfium_limits.max_height = pdfium_height;
    let tall_pdfium = make_stream(
        pdfium_height,
        65_535,
        65_535,
        black_col0(pdfium_height, true),
    );
    let (back, faults) = read(&tall_pdfium, &DecodeOptions::PDFIUM, &pdfium_limits).unwrap();
    assert_eq!(faults, []);
    assert_eq!(back.len(), pdfium_height as usize);
    assert!(back.iter().all(|&b| b == 0x80));
}
