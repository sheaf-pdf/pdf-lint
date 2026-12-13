//! Fuzzing entry points and seed corpus generator for `pdf-images`.

use std::collections::BTreeMap;

use pdf_content_streams::{ResCx, operations};
use pdf_filters::{Level, Reading as FilterReading};
use pdf_objects::fault::{DecodedSpan, Place};
use pdf_objects::limits::Bounds;
use pdf_objects::streams::DecodedStream;
use pdf_objects::{
    Dict, Object, ObjectId, Resolve, Rules, Stream, Streams, Unreadable, Value, Why, chain, dict,
};

use crate::inline_chain::decode_inline_standard;
use crate::{
    Bilevel, DecodeOptions, EncodeError, Error, Fault, ImageCodec, JpegCmyk, JpegColorSpace,
    SampleData, decode_inline_with, decode_stream_raw_with, decode_stream_with, decode_xobject_raw,
    decode_xobject_raw_with, decode_xobject_with, encode_ccitt_g4, encode_jpeg, encode_raw_flate,
    encode_rgba_flate, wrap_jpeg, wrap_jpeg_with,
};

struct FuzzStore {
    objects: BTreeMap<ObjectId, Object>,
}

impl<'o> Resolve<'o> for &'o FuzzStore {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, pdf_objects::Unreadable> {
        Ok(self.objects.get(&id))
    }
}

impl Streams for &FuzzStore {
    fn decoded(
        &self,
        id: ObjectId,
        limit: usize,
    ) -> Result<std::borrow::Cow<'_, [u8]>, Unreadable> {
        let ds = self.decoded_standard(id, limit)?;
        if ds.tail.is_some() {
            return Err(Unreadable::new(id, Why::Filter, "non-standard tail"));
        }
        Ok(ds.data)
    }

    fn decoded_standard(
        &self,
        id: ObjectId,
        limit: usize,
    ) -> Result<DecodedStream<'_>, Unreadable> {
        let Some(stream) = self.objects.get(&id).and_then(Object::as_stream) else {
            return Err(Unreadable::new(id, Why::Damaged, "not a stream"));
        };
        let Some(bytes) = stream.data.bytes() else {
            return Err(Unreadable::new(id, Why::Detached, "detached"));
        };
        decode_inline_standard(
            *self,
            &stream.dict,
            bytes,
            &Bounds::DEFAULT
                .with_stream_bytes(limit)
                .with_memory(limit)
                .budget(),
            FilterReading::Pdfium,
            Some(Place::new(Some(id), None)),
            &mut (),
        )
        .map_err(|e| match e {
            crate::Error::TooLarge { .. } | crate::Error::Budget(_) => {
                Unreadable::new(id, Why::Limit, "past limit")
            }
            crate::Error::UnsupportedFilter { .. } => {
                Unreadable::new(id, Why::Filter, "unsupported filter")
            }
            crate::Error::Unreadable(u) => u,
            _ => Unreadable::new(id, Why::Damaged, "damaged stream"),
        })
    }
}

/// Panics unless `words` are one line for a person: no character Rust's `{:?}`
/// escapes, as a quote escapes the file's text, but `"`, `'` and `\`: no
/// control or format character (a line break, and a character that turns the
/// text's direction, among them), no line or paragraph separator and no space
/// but U+0020.
pub(crate) fn one_line(words: &str) {
    let stray = |c: char| !matches!(c, '"' | '\'' | '\\') && c.escape_debug().len() > 1;
    assert!(!words.contains(stray), "{words:?}");
}

/// The bounds each decode's budget is made of: half a megabyte a buffer, 2 MiB in all.
const BOUNDS: Bounds = Bounds::DEFAULT
    .with_stream_bytes(512 << 10)
    .with_memory(2 << 20)
    .with_work(1 << 16);

/// Exercises all `pdf-images` codecs, standard filter chains, `/Mask`, `/SMask` + `/Matte`,
/// `/Decode`, inline images, scrubbing, re-encoders (the Group 4 encoder's round trip among
/// them), fax data in images past PDFium's fax limit, and fault-sink parity invariants (the same
/// result, and as much of the budget spent) on arbitrary `data` without panicking, and that
/// every message, a decode's error's and each fault's, is one line ([`one_line`]).
pub fn images(data: &[u8]) {
    if data.len() < 6 {
        return;
    }
    let mode = data[0];
    let w = i64::from((data[1] % 32).max(1));
    let h = i64::from((data[2] % 32).max(1));
    let bpc_choice = [1_i64, 2, 4, 8, 16][(data[3] as usize) % 5];
    let flags = data[4];
    let payload = &data[5..];

    let mut d = Dict::new();
    d.set("Subtype", Object::name("Image"));
    d.set("Width", w);
    d.set("Height", h);

    match mode % 7 {
        0 => {
            // Raw or Flate/ASCIIHex-filtered samples
            let (cs, comps) = match flags % 4 {
                0 => (Object::name("DeviceGray"), 1_usize),
                1 => (Object::name("DeviceRGB"), 3),
                2 => (Object::name("DeviceCMYK"), 4),
                _ => (
                    Object::from(vec![
                        Object::name("Indexed"),
                        Object::name("DeviceRGB"),
                        Object::from(3_i64),
                        Object::bytes(&b"\x00\x00\x00\xff\x00\x00\x00\xff\x00\x00\x00\xff"[..]),
                    ]),
                    1,
                ),
            };
            d.set("ColorSpace", cs);
            d.set("BitsPerComponent", bpc_choice);
            if flags & 0x04 != 0 {
                d.set("Filter", Object::name("FlateDecode"));
            } else if flags & 0x08 != 0 {
                d.set("Filter", Object::name("ASCIIHexDecode"));
            }
            if flags & 0x10 != 0 {
                let mut dec = Vec::with_capacity(comps * 2);
                for c in 0..comps {
                    if c & 1 == 0 {
                        dec.push(Object::from(1.0_f64));
                        dec.push(Object::from(0.0_f64));
                    } else {
                        dec.push(Object::from(-0.25_f64));
                        dec.push(Object::from(1.25_f64));
                    }
                }
                d.set("Decode", dec);
            }
        }
        1 => {
            d.set("ImageMask", true);
            d.set("BitsPerComponent", 1_i64);
            if flags & 1 != 0 {
                d.set("Decode", vec![Object::from(1_i64), Object::from(0_i64)]);
            }
        }
        2 => {
            d.set(
                "ColorSpace",
                Object::name(if flags & 1 == 0 {
                    "DeviceRGB"
                } else {
                    "DeviceCMYK"
                }),
            );
            d.set("BitsPerComponent", 8_i64);
            d.set("Filter", Object::name("DCTDecode"));
            d.set(
                "DecodeParms",
                dict! { "ColorTransform" => i64::from(flags & 1) },
            );
        }
        3 => {
            d.set("ColorSpace", Object::name("DeviceGray"));
            d.set("BitsPerComponent", 1_i64);
            d.set("Filter", Object::name("CCITTFaxDecode"));
            let k = match flags % 3 {
                0 => -1_i64,
                1 => 0_i64,
                _ => 1_i64,
            };
            d.set(
                "DecodeParms",
                dict! {
                    "K" => k,
                    "Columns" => w,
                    "Rows" => h,
                    "BlackIs1" => (flags & 4) != 0,
                },
            );
        }
        4 => {
            d.set("ColorSpace", Object::name("DeviceGray"));
            d.set("BitsPerComponent", 1_i64);
            d.set("Filter", Object::name("JBIG2Decode"));
            d.set(
                "DecodeParms",
                dict! { "JBIG2Globals" => ObjectId::new(2, 0) },
            );
        }
        5 => {
            if flags & 1 == 0 {
                d.set("ColorSpace", Object::name("DeviceRGB"));
            }
            d.set("Filter", Object::name("JPXDecode"));
            d.set("SMaskInData", i64::from(flags % 3));
        }
        _ => {
            let res = ResCx::none();
            let mut ops = operations(payload, &res, BOUNDS.budget());
            let empty_store = FuzzStore {
                objects: BTreeMap::new(),
            };
            while let Some(Ok(op)) = ops.next() {
                if let Some(inline) = op.inline_image() {
                    let mut faults: Vec<(Place, Fault)> = Vec::new();
                    let (mut spent1, mut spent2) = (BOUNDS.budget(), BOUNDS.budget());
                    let r1 = decode_inline_with(
                        &empty_store,
                        &inline,
                        payload,
                        None,
                        &DecodeOptions::PDFIUM,
                        &mut spent1,
                        &mut (),
                    );
                    let r2 = decode_inline_with(
                        &empty_store,
                        &inline,
                        payload,
                        None,
                        &DecodeOptions::PDFIUM,
                        &mut spent2,
                        &mut faults,
                    );
                    assert_eq!(r1, r2);
                    assert_eq!(spent1, spent2);
                    // What's told is placed in the content it's read from, where the image
                    // is, never as the file's bytes; a color space's faults, where pdf-color
                    // places them.
                    let at = inline.at();
                    let image = Some(DecodedSpan::new(None, at.start, at.end));
                    if let Err(error) = &r2 {
                        one_line(&chain(error).to_string());
                    }
                    for (place, fault) in &faults {
                        assert_eq!(place.at(), None, "{fault:?}");
                        if !matches!(fault, Fault::Color(_)) {
                            assert_eq!((place.object, place.decoded()), (None, image), "{fault:?}");
                        }
                        one_line(&fault.to_string());
                    }
                }
            }
            return;
        }
    }

    let mid = payload.len() / 2;
    let mut store = FuzzStore {
        objects: BTreeMap::new(),
    };
    if mode % 7 == 4 {
        store.objects.insert(
            ObjectId::new(2, 0),
            Object::from(Stream::new(Dict::new(), payload[..mid].to_vec())),
        );
    }

    // Exercise `/SMask` (+ optional `/Matte`), explicit stencil `/Mask`, and color-key `/Mask`.
    if mode % 7 != 1 {
        match (flags >> 5) & 0x03 {
            1 => {
                let mut sm_dict = dict! {
                    "Subtype" => Object::name("Image"),
                    "Width" => (w / 2).max(1),
                    "Height" => (h / 2).max(1),
                    "ColorSpace" => Object::name("DeviceGray"),
                    "BitsPerComponent" => 8_i64,
                };
                if flags & 0x80 != 0 {
                    sm_dict.set(
                        "Matte",
                        vec![
                            Object::from(0.2_f64),
                            Object::from(0.5_f64),
                            Object::from(0.8_f64),
                        ],
                    );
                }
                store.objects.insert(
                    ObjectId::new(3, 0),
                    Object::from(Stream::new(sm_dict, payload[..mid].to_vec())),
                );
                d.set("SMask", ObjectId::new(3, 0));
            }
            2 => {
                let mask_dict = dict! {
                    "Subtype" => Object::name("Image"),
                    "Width" => (w / 2).max(1),
                    "Height" => (h / 2).max(1),
                    "ImageMask" => true,
                    "BitsPerComponent" => 1_i64,
                };
                store.objects.insert(
                    ObjectId::new(4, 0),
                    Object::from(Stream::new(mask_dict, payload[..mid].to_vec())),
                );
                d.set("Mask", ObjectId::new(4, 0));
            }
            3 => {
                d.set(
                    "Mask",
                    vec![
                        Object::from(0_i64),
                        Object::from(2_i64),
                        Object::from(0_i64),
                        Object::from(2_i64),
                        Object::from(0_i64),
                        Object::from(2_i64),
                        Object::from(0_i64),
                        Object::from(2_i64),
                    ],
                );
            }
            _ => {}
        }
    }

    let id = ObjectId::new(1, 0);
    let main_stream = if mode % 7 == 4 {
        payload[mid..].to_vec()
    } else {
        payload.to_vec()
    };
    store
        .objects
        .insert(id, Object::from(Stream::new(d, main_stream)));

    for rules in [Rules::Pdfium, Rules::Iso] {
        let opts = DecodeOptions {
            color: pdf_color::EvalOptions::from_spaces(rules, None),
            stencil_color: [20, 40, 60, 255],
            apply_masks: true,
        };

        let mut faults_raw: Vec<(Place, Fault)> = Vec::new();
        let (mut spent_silent, mut spent_loud) = (BOUNDS.budget(), BOUNDS.budget());
        let raw_silent = decode_xobject_raw(&store, id, None, &opts, &mut spent_silent);
        let raw_loud =
            decode_xobject_raw_with(&store, id, None, &opts, &mut spent_loud, &mut faults_raw);
        assert_eq!(raw_silent.is_ok(), raw_loud.is_ok());
        assert_eq!(spent_silent, spent_loud);

        // `JBIG2Decode` ignores `Rules`; when raw decoding already fails, skip repeating the
        // same failing JBIG2 decode through the RGBA entry points and the second rule set.
        if mode % 7 == 4 && raw_silent.is_err() {
            break;
        }

        let mut faults_rgba: Vec<(Place, Fault)> = Vec::new();
        let (mut spent_silent, mut spent_loud) = (BOUNDS.budget(), BOUNDS.budget());
        let rgba_silent = decode_xobject_with(&store, id, None, &opts, &mut spent_silent, &mut ());
        let rgba_loud =
            decode_xobject_with(&store, id, None, &opts, &mut spent_loud, &mut faults_rgba);
        assert_eq!(rgba_silent, rgba_loud);
        assert_eq!(spent_silent, spent_loud);
        // Every message, an error's and each fault's, is one line for a person.
        let failed = [raw_loud.as_ref().err(), rgba_loud.as_ref().err()];
        for error in failed.into_iter().flatten() {
            one_line(&chain(error).to_string());
        }
        for (_, fault) in faults_raw.iter().chain(&faults_rgba) {
            one_line(&fault.to_string());
        }

        if let (Ok(mut raw), Ok(rgba)) = (raw_silent, rgba_silent) {
            let fill = [0_u16; 16];
            let _ = raw.fill_rect_raw(0, 0, 2, 2, &fill);
            let dec_fill = [0.5_f32; 16];
            let _ = raw.fill_rect_decoded(1, 1, 2, 2, &dec_fill);
            if raw.width() <= 32
                && raw.height() <= 32
                && matches!(
                    raw.meta().color_space,
                    None | Some(
                        pdf_color::Family::DeviceGray
                            | pdf_color::Family::DeviceRGB
                            | pdf_color::Family::DeviceCMYK
                    )
                )
                && let Ok(enc) = encode_raw_flate(&raw, None, Level::NONE)
            {
                let _ = decode_stream_with(
                    &store,
                    &enc.stream,
                    None,
                    &opts,
                    &mut BOUNDS.budget(),
                    &mut (),
                );
            }
            if rgba.width() <= 16 && rgba.height() <= 16 {
                let enc = encode_rgba_flate(&rgba, Level::NONE).unwrap();
                let _ = decode_stream_with(
                    &store,
                    &enc.stream,
                    None,
                    &opts,
                    &mut BOUNDS.budget(),
                    &mut (),
                );
                let _ = rgba.to_png().unwrap();
            }
        }
    }

    if payload.len() >= 12 {
        let jw = u32::from((data[1] % 8).max(1));
        let jh = u32::from((data[2] % 8).max(1));
        let jspace = match data[3] % 3 {
            0 => JpegColorSpace::Gray,
            1 => JpegColorSpace::Rgb,
            _ => JpegColorSpace::Cmyk,
        };
        let need = (jw as usize) * (jh as usize) * jspace.components();
        let mut pix = vec![0_u8; need];
        for (i, slot) in pix.iter_mut().enumerate() {
            *slot = payload[i % payload.len()];
        }
        let stream = encode_jpeg(&pix, jw, jh, jspace, data[4]).unwrap();
        let empty = FuzzStore {
            objects: BTreeMap::new(),
        };
        let decoded = decode_stream_with(
            &empty,
            &stream,
            None,
            &DecodeOptions::PDFIUM,
            &mut BOUNDS.budget(),
            &mut (),
        )
        .unwrap();
        assert_eq!(decoded.width(), jw);
        assert_eq!(decoded.height(), jh);

        // What the encoder wrote wraps unchanged. Told the samples are as a
        // PDF holds them, as the encoder's are in each space, the wrapped
        // stream is the encoder's own, so decodes to its pixels; left to
        // guess, it differs by the `/Decode` it gives CMYK alone, and
        // decodes to the same size.
        let bytes = stream.data.bytes().unwrap().to_vec();
        let as_stored = wrap_jpeg_with(bytes.clone(), JpegCmyk::AsStored).unwrap();
        assert_eq!(as_stored, stream);
        let wrapped = wrap_jpeg(bytes.clone()).unwrap();
        assert_eq!(wrapped.data.bytes(), Some(&bytes[..]));
        assert_eq!(
            wrapped.dict.get("Decode").is_some(),
            jspace == JpegColorSpace::Cmyk
        );
        assert_eq!(wrapped == stream, jspace != JpegColorSpace::Cmyk);
        let rewrapped = decode_stream_with(
            &empty,
            &wrapped,
            None,
            &DecodeOptions::PDFIUM,
            &mut BOUNDS.budget(),
            &mut (),
        )
        .unwrap();
        assert_eq!((rewrapped.width(), rewrapped.height()), (jw, jh));
    }

    // Rows from the input encoded in Group 4, at a width, a height, a kind and a polarity the
    // input picks: read back under each rules they're the rows given, the pad bits cleared, with
    // no fault, the same under both, black where the polarity said, and they show what their
    // Flate twin shows; and samples that aren't whole rows are refused before anything is coded.
    let fw = u32::from(data[1].max(1));
    let fh = u32::from((data[2] % 32).max(1));
    let kind = if data[3] & 1 == 0 {
        Bilevel::Gray
    } else {
        Bilevel::Stencil
    };
    let polarity = ccitt::Polarity::from_black_is_1(data[4] & 1 != 0);
    let stride = (fw as usize).div_ceil(8);
    let need = stride * fh as usize;
    let rows: Vec<u8> = (0..need).map(|i| payload[i % payload.len()]).collect();
    let fax = encode_ccitt_g4(&rows, fw, fh, kind, polarity).unwrap();
    let mut given = rows.clone();
    if fw % 8 != 0 {
        for row in given.chunks_mut(stride) {
            row[stride - 1] &= !(0xff_u8 >> (fw % 8));
        }
    }
    let empty = FuzzStore {
        objects: BTreeMap::new(),
    };
    let mut read_back = Vec::new();
    for rules in [Rules::Pdfium, Rules::Iso] {
        let opts = DecodeOptions {
            color: pdf_color::EvalOptions::from_spaces(rules, None),
            stencil_color: [20, 40, 60, 255],
            apply_masks: true,
        };
        let mut faults: Vec<(Place, Fault)> = Vec::new();
        let mut budget = BOUNDS.budget();
        let raw =
            decode_stream_raw_with(&empty, &fax, None, &opts, &mut budget, &mut faults).unwrap();
        assert!(faults.is_empty());
        assert!(matches!(
            raw.samples(),
            SampleData::Packed { bpc: 1, data: back, .. } if *back == given
        ));
        read_back.push(raw.samples().clone());
        let shown = raw.to_rgba8(&empty, &opts, &mut budget).unwrap();
        // Black where the polarity said: opaque black in a gray image, painted in a stencil.
        for y in 0..fh {
            for x in 0..fw {
                let bit = (given[y as usize * stride + (x / 8) as usize] >> (7 - x % 8)) & 1;
                let black = (bit == 1) == polarity.black_is_1();
                let expected = match (kind, black) {
                    (Bilevel::Gray, true) => [0, 0, 0, 255],
                    (Bilevel::Gray, false) => [255, 255, 255, 255],
                    (_, true) => opts.stencil_color,
                    (_, false) => [0, 0, 0, 0],
                };
                assert_eq!(shown.pixel(x, y), Some(expected));
            }
        }
        let twin = encode_raw_flate(&raw, None, Level::NONE).unwrap();
        let twin_shown = decode_stream_with(
            &empty,
            &twin.stream,
            None,
            &opts,
            &mut BOUNDS.budget(),
            &mut (),
        )
        .unwrap();
        assert_eq!(twin_shown, shown);
    }
    assert!(read_back[0] == read_back[1]);
    let mut longer = rows.clone();
    longer.push(payload[0]);
    for wrong in [&rows[1..], &longer[..]] {
        assert_eq!(
            encode_ccitt_g4(wrong, fw, fh, kind, polarity),
            Err(EncodeError::BufferLength {
                actual: wrong.len(),
                expected: need,
            })
        );
    }

    // The input's bytes as fax data in an image as wide as PDFium's fax limit or wider, at a
    // width and a `/Columns` from the edges past it or from 16 bits of the input, 1 to 4 rows,
    // a `/Rows` of the height, of none or past the limit, in each coding, read raw under bounds
    // that hold a buffer to half a megabyte. Under PDFium's rules
    // the limit is on the decoder's columns and rows, not on the image's size: where PDFium
    // makes no decoder of them (`ccitt::pdf::DecodeParms::pdfium_params`), or the decoder's row is fewer bytes
    // than the image's, there's no image. Under ISO 32000-2's the decoder takes any `u32` of
    // columns, so the budget is what bounds a row: an image whose bytes, with the decoder's own
    // row where `/Columns` isn't the width, pass the half megabyte is refused, as `u32::MAX`
    // columns, a row of 512 MiB, always are. Under PDFium's rules a width past 2,147,483,647 is
    // no image before that: its integer getter holds it below 0. The silent and the loud decode
    // agree.
    const EDGES: [u32; 6] = [65_535, 65_536, 70_000, 1 << 20, u32::MAX - 1, u32::MAX];
    let wide = 65_536 + u32::from(u16::from_le_bytes([data[2], data[3]]));
    let ww = EDGES.get(usize::from(data[1] & 7)).copied().unwrap_or(wide);
    let wcolumns = match (data[1] >> 3) % 9 {
        i @ 0..=5 => i64::from(EDGES[usize::from(i)]),
        6 => 0,
        7 => i64::from(ww),
        _ => i64::from(wide),
    };
    let wh = u32::from(data[4] & 3) + 1;
    let wrows = match (data[1] >> 3) / 9 {
        0 => i64::from(wh),
        1 => 0,
        2 => 65_536,
        _ => i64::MAX,
    };
    let wflags = data[4] >> 2;
    let wide_image = Stream::new(
        dict! {
            "Subtype" => Object::name("Image"),
            "Width" => i64::from(ww),
            "Height" => i64::from(wh),
            "ColorSpace" => Object::name("DeviceGray"),
            "BitsPerComponent" => 1_i64,
            "Filter" => Object::name("CCITTFaxDecode"),
            "DecodeParms" => dict! {
                "K" => [-1_i64, 0, 1][usize::from(wflags & 3) % 3],
                "Columns" => wcolumns,
                "Rows" => wrows,
                "BlackIs1" => wflags & 4 != 0,
                "EncodedByteAlign" => wflags & 8 != 0,
                "EndOfLine" => wflags & 16 != 0,
                "EndOfBlock" => wflags & 32 == 0,
            },
        },
        payload.to_vec(),
    );
    let given = if wcolumns == 0 {
        i64::from(ww)
    } else {
        wcolumns
    };
    let row_bytes = |columns: u64| columns.div_ceil(8);
    let decoder = ccitt::pdf::DecodeParms {
        columns: wcolumns,
        rows: wrows,
        ..ccitt::pdf::DecodeParms::default()
    };
    let past = decoder.pdfium_params(ww, wh).map_or(true, |params| {
        (params.stride() as u64) < row_bytes(u64::from(ww))
    });
    let own_row = if given == i64::from(ww) {
        0
    } else {
        u64::try_from(given).map_or(0, row_bytes)
    };
    let budget = row_bytes(u64::from(ww)) * u64::from(wh) + own_row;
    let past_budget = budget > BOUNDS.stream_bytes as u64;
    for rules in [Rules::Pdfium, Rules::Iso] {
        let opts = DecodeOptions {
            color: pdf_color::EvalOptions::from_spaces(rules, None),
            stencil_color: [20, 40, 60, 255],
            apply_masks: true,
        };
        let mut faults: Vec<(Place, Fault)> = Vec::new();
        let (mut spent_silent, mut spent_loud) = (BOUNDS.budget(), BOUNDS.budget());
        let silent =
            decode_stream_raw_with(&empty, &wide_image, None, &opts, &mut spent_silent, &mut ());
        let loud = decode_stream_raw_with(
            &empty,
            &wide_image,
            None,
            &opts,
            &mut spent_loud,
            &mut faults,
        );
        assert_eq!(spent_silent, spent_loud);
        match (&silent, &loud) {
            (Ok(quiet), Ok(heard)) => {
                assert!(quiet.samples() == heard.samples());
                assert_eq!((heard.width(), heard.height()), (ww, wh));
            }
            (Err(quiet), Err(heard)) => assert_eq!(quiet, heard),
            _ => panic!("the silent and the loud decode part"),
        }
        let within_caps = payload.len() <= BOUNDS.stream_bytes;
        if rules == Rules::Pdfium && i32::try_from(ww).is_err() {
            assert!(matches!(loud, Err(Error::NotAnImage)), "{loud:?}");
        } else if rules == Rules::Pdfium && (past || payload.is_empty()) {
            if within_caps {
                assert!(
                    matches!(
                        loud,
                        Err(Error::Refused {
                            codec: ImageCodec::CcittFax,
                            ..
                        })
                    ),
                    "{loud:?}"
                );
            } else {
                assert!(
                    matches!(loud, Err(Error::TooLarge { .. } | Error::Budget(_))),
                    "{loud:?}"
                );
            }
        }
        if rules == Rules::Iso && past_budget {
            assert!(loud.is_err());
        }
        if given == i64::from(u32::MAX) {
            assert!(loud.is_err());
        }
    }

    // Arbitrary bytes as a JPEG to wrap: taken or refused, never a panic; and
    // what's taken is the bytes given, with a frame's size and components.
    if let Ok(wrapped) = wrap_jpeg(payload.to_vec()) {
        assert_eq!(wrapped.data.bytes(), Some(payload));
        let size = |key: &str| wrapped.dict.get(key).and_then(Object::as_integer);
        assert!(matches!(size("Width"), Some(1..=65_535)));
        assert!(matches!(size("Height"), Some(1..=65_535)));
        let empty = FuzzStore {
            objects: BTreeMap::new(),
        };
        let _ = decode_stream_with(
            &empty,
            &wrapped,
            None,
            &DecodeOptions::PDFIUM,
            &mut BOUNDS.budget(),
            &mut (),
        );
    }
}

/// Walks indirect objects reachable from `trailer` in any `Resolve + Streams` provider, decoding
/// up to 32 Image XObjects under both `Rules::Pdfium` and `Rules::Iso` and checking sink parity.
pub fn over<'o, O>(objects: O, trailer: &'o Dict)
where
    O: Resolve<'o> + Streams + Copy,
{
    let mut stack: Vec<ObjectId> = trailer.iter().flat_map(|(_, v)| v.references()).collect();
    let mut visited = std::collections::BTreeSet::new();
    let mut images_checked = 0_usize;

    while let Some(id) = stack.pop() {
        if visited.len() >= 128 || !visited.insert(id) {
            continue;
        }
        let Ok(Some(obj)) = objects.resolve(id) else {
            continue;
        };
        if let Value::Stream(stream) = obj.value()
            && stream.dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Image")
        {
            for rules in [Rules::Pdfium, Rules::Iso] {
                let opts = DecodeOptions {
                    color: pdf_color::EvalOptions::from_spaces(rules, None),
                    stencil_color: [0, 0, 0, 255],
                    apply_masks: true,
                };
                let mut faults: Vec<(Place, Fault)> = Vec::new();
                let (mut spent_silent, mut spent_loud) = (BOUNDS.budget(), BOUNDS.budget());
                let silent =
                    decode_xobject_with(objects, id, None, &opts, &mut spent_silent, &mut ());
                let loud =
                    decode_xobject_with(objects, id, None, &opts, &mut spent_loud, &mut faults);
                assert_eq!(silent, loud);
                assert_eq!(spent_silent, spent_loud);
            }
            images_checked += 1;
            if images_checked >= 32 {
                break;
            }
        }
        stack.extend(obj.references().take(32));
    }
}

/// Returns deterministic seed inputs covering raw, stencil, DCT, CCITT Group 4, JBIG2, JPX,
/// inline, and soft-masked streams, rows for the Group 4 encoder, and Group 4 data wider than
/// PDFium's fax limit.
#[must_use]
pub fn seeds() -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    // 1. Raw RGB 4x4 with inverted /Decode
    let mut s0 = vec![0, 4, 4, 3, 0x11];
    s0.extend((0..48_u8).map(|i| i.wrapping_mul(5)));
    out.push(s0);

    // 2. Stencil 8x4
    out.push(vec![1, 8, 4, 0, 1, 0xAA, 0x55, 0xF0, 0x0F]);

    // 3. Synthetic RGB JPEG 4x4
    let jpeg_stream = encode_jpeg(&[120_u8; 48], 4, 4, JpegColorSpace::Rgb, 85).unwrap();
    let mut s2 = vec![2, 4, 4, 3, 0];
    s2.extend_from_slice(jpeg_stream.data.bytes().unwrap());
    out.push(s2);

    // 4. CCITT Group 4 (`K = -1`) 8x2 with EOFB (`000000000001000000000001`)
    let mut s3 = vec![3, 8, 2, 0, 0];
    s3.extend_from_slice(&[0x00, 0x10, 0x01, 0x00]);
    out.push(s3);

    // 5. Minimal JBIG2 embedded generic region header stub
    let mut s4 = vec![4, 8, 2, 0, 0];
    s4.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x00, 0x30, 0x00, 0x01, 0x00, 0x00, 0x00, 0x13, 0x00, 0x00, 0x00, 0x08,
        0x00, 0x00, 0x00, 0x02,
    ]);
    out.push(s4);

    // 6. Minimal JPX codestream SOC + SIZ header stub
    let mut s5 = vec![5, 4, 4, 3, 0];
    s5.extend_from_slice(&[
        0xFF, 0x4F, 0xFF, 0x51, 0x00, 0x29, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00,
        0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00,
        0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x07, 0x01, 0x01,
        0x07, 0x01, 0x01, 0x07, 0x01, 0x01, 0xFF, 0xD9,
    ]);
    out.push(s5);

    // 7. Raw RGB 4x4 with `/SMask` + `/Matte` (`flags = 0xA1`)
    let mut s_smask = vec![0, 4, 4, 3, 0xA1];
    s_smask.extend((0..64_u8).map(|i| i.wrapping_mul(7)));
    out.push(s_smask);

    // 8. Inline ASCIIHex grayscale image
    let mut s6 = vec![6, 2, 2, 3, 0];
    s6.extend_from_slice(b"BI /W 2 /H 2 /BPC 8 /CS /G /F /AHx ID 004080ff> EI");
    out.push(s6);

    // 9. Rows for the Group 4 encoder: a stencil 37x9 whose 1 bits are black, each row a few
    // short marks on white
    let mut s7 = vec![1, 37, 9, 1, 1];
    for row in 0..9_u8 {
        s7.extend_from_slice(&[0x00, 0x18 << (row % 3), 0x00, 0x81, row & 0x07]);
    }
    out.push(s7);

    // 10. Fax data 70,000 columns wide for the wide fax arm, past PDFium's fax limit: two rows
    // in Group 4 (`/Width` 70,000, `/Columns` the width, `/K -1`), each a mark across the limit
    // and one near the left
    let mut rows = vec![0_u8; 2 * 8_750];
    for (y, row) in rows.chunks_mut(8_750).enumerate() {
        row[100 + y] = 0x3c;
        row[8_191] = 0x0f;
        row[8_192] = 0xf0;
    }
    let mut s8 = vec![3, 2 | (7 << 3), 0, 0, 1];
    ccitt::encode(
        &rows,
        &ccitt::Params::group4(70_000, ccitt::Polarity::BlackIs1).with_rows(2),
        &mut s8,
    )
    .unwrap();
    out.push(s8);

    // 11. Four white rows at `u32::MAX - 1` columns in an image 65,535 wide (`/K -1`): each row
    // one code, which reads to its end at any width, but the decoder's row is 512 MiB, past
    // the arm's budget under ISO 32000-2's rules, and under PDFium's -2 in 32 bits, which PDFium
    // makes no decoder of
    let mut s9 = vec![3, 4 << 3, 0, 0, 3];
    ccitt::encode(
        &[0; 4 * 8_192],
        &ccitt::Params::group4(65_535, ccitt::Polarity::BlackIs1).with_rows(4),
        &mut s9,
    )
    .unwrap();
    out.push(s9);

    // 12. An inline image that tells faults, each placed where it is in the content: its
    // data a sample short of its size, and its `/Decode` a number short.
    let mut s10 = vec![6, 2, 2, 3, 0];
    s10.extend_from_slice(b"q BI /W 2 /H 2 /BPC 8 /CS /G /D [0] /F /AHx ID 0040> EI Q");
    out.push(s10);

    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    #[ignore = "writes fuzz seeds when PDF_IMAGES_FUZZ_SEEDS is set"]
    fn the_seeds_are_written() {
        let dir = std::env::var("PDF_IMAGES_FUZZ_SEEDS").expect("PDF_IMAGES_FUZZ_SEEDS");
        std::fs::create_dir_all(&dir).unwrap();
        for (i, seed) in seeds().into_iter().enumerate() {
            let path = std::path::Path::new(&dir).join(format!("seed-{i:03}"));
            std::fs::write(path, seed).unwrap();
        }
    }

    #[test]
    fn seeds_mutations_and_random_inputs_keep_every_promise() {
        for seed in seeds() {
            images(&seed);
            for idx in 0..seed.len().min(32) {
                let mut mutated = seed.clone();
                mutated[idx] ^= 0x5A;
                images(&mutated);
            }
        }
        // Deterministic pseudo-random inputs + `over` pass on a minimal in-memory PDF.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        for len in [8_usize, 24, 64, 160] {
            let mut buf = vec![0_u8; len];
            for b in &mut buf {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                *b = (state >> 24) as u8;
            }
            images(&buf);
        }

        let pdf_bytes = pdf_fixtures::fixture::file(
            "1.7",
            &[
                (
                    1,
                    pdf_fixtures::fixture::Body::Object(Object::from(dict! {
                        "Type" => Object::name("Catalog"),
                        "Im" => Object::reference(2),
                    })),
                ),
                (
                    2,
                    pdf_fixtures::fixture::Body::Stream(
                        dict! {
                            "Type" => Object::name("XObject"),
                            "Subtype" => Object::name("Image"),
                            "Width" => 2,
                            "Height" => 2,
                            "ColorSpace" => Object::name("DeviceGray"),
                            "BitsPerComponent" => 8,
                        },
                        vec![0, 85, 170, 255],
                    ),
                ),
            ],
            dict! { "Root" => Object::reference(1) },
            pdf_fixtures::fixture::Xref::Table,
        );
        let reading =
            pdf_structure::Reading::open(&pdf_bytes, &pdf_structure::Options::default()).unwrap();
        over(&reading, reading.trailer().dict());

        // Regression: JBIG2 SymbolDictionary with inflated new/exported symbol counts in a short
        // MQ arithmetic payload must be rejected quickly without timing out.
        let mut jbig2_bomb = vec![4, 0, 255, 0, 0];
        jbig2_bomb.extend_from_slice(&0x3200_0000_u32.to_be_bytes());
        jbig2_bomb.extend_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x3D]);
        jbig2_bomb.extend_from_slice(&[0x00, 0x00, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        jbig2_bomb.extend_from_slice(&1536_u32.to_be_bytes());
        jbig2_bomb.extend_from_slice(&25_964_u32.to_be_bytes());
        jbig2_bomb.extend(std::iter::repeat_n(0x25_u8, 41));
        jbig2_bomb.extend_from_slice(&[0xFF, 0xB2]);
        jbig2_bomb.extend(std::iter::repeat_n(0x25_u8, 88));
        images(&jbig2_bomb);
    }
}
