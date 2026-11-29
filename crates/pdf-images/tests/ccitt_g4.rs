//! `encode_ccitt_g4`, through the public API alone: the dictionary it writes, its bytes beside
//! pdf-ccitt's own, the samples read back by this crate's decoder, what the image shows in each
//! polarity and kind, the same image as a Flate encoding of the same samples shows, and what it
//! refuses.

use std::collections::BTreeMap;
use std::error::Error as _;

use pdf_images::pdf_ccitt::{self, Params, Polarity, Unencodable};
use pdf_images::pdf_filters::Level;
use pdf_images::pdf_objects::fault::Place;
use pdf_images::pdf_objects::{
    Dict, Object, ObjectId, Resolve, Stream, Streams, Unreadable, Why, WithStreams, dict,
};
use pdf_images::{
    Bilevel, DecodeOptions, EncodeError, Fault, Limits, RgbaImage, SampleData, decode_stream,
    decode_stream_raw_with, encode_ccitt_g4, encode_raw_flate,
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

/// `encode_ccitt_g4`'s image decoded to its samples under `options` and `limits`, with no fault
/// given to the sink.
fn read_back(image: &Stream, options: &DecodeOptions<'_>, limits: &Limits) -> Vec<u8> {
    let objects = BTreeMap::new();
    let mut faults: Vec<(Place, Fault)> = Vec::new();
    let raw = decode_stream_raw_with(
        no_streams(&objects),
        image,
        None,
        options,
        limits,
        &mut faults,
    )
    .unwrap();
    assert!(faults.is_empty(), "{faults:?}");
    match raw.samples() {
        SampleData::Packed {
            bpc: 1,
            stride: s,
            data,
        } => {
            assert_eq!(*s, stride(raw.width()));
            data.clone()
        }
        other => panic!("not 1-bit packed samples: {other:?}"),
    }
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

/// What `image` shows, as `RGBA8`.
fn shown(image: &Stream, options: &DecodeOptions<'_>, limits: &Limits) -> RgbaImage {
    let objects = BTreeMap::new();
    decode_stream(no_streams(&objects), image, None, options, limits).unwrap()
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
