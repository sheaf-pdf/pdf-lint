//! What the crate's messages and `Debug`s print of a file: each fault's
//! and error's message one line for a person, a filter's name it quotes
//! escaped and cut (pdf-objects' [`fault::quote`](pdf_objects::fault::quote)),
//! a codec's error in the codec's words; and each `Debug` bounded, a
//! filter's name never whole past 64 bytes and samples by their count
//! (`doc_tests::debug_redacts_pixel_samples_and_buffers`).

use std::collections::BTreeMap;

use pdf_objects::limits::Budget;
use pdf_objects::{Dict, Object, ObjectId, Stream, Unreadable, Why, WithStreams, chain, dict};

use crate::fuzz::one_line;
use crate::{DecodeOptions, Error, Fault, ImageCodec, decode_stream_raw};

/// A word a file might give a message to quote: ESC and a terminal's
/// sequence, CR, LF, `"`, `\`, a right-to-left override, and past 40 bytes,
/// with `é` across the 40th.
const WORD: &str = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné and on";

/// [`WORD`] as a message quotes it: each of those escaped as `{:?}`
/// escapes them, then cut before the `é` that runs past 40 bytes, marked.
fn quoted() -> String {
    format!("\\u{{1b}}[2J\\r\\n\\\"\\\\\\u{{202e}}{}…", "n".repeat(28))
}

/// An image of one gray sample of `bits`, its filters `filters`, its data
/// `data`.
fn image(filters: Vec<Object>, bits: i64, data: &[u8]) -> Stream {
    let dict: Dict = dict! {
        "Subtype" => Object::name("Image"), "Width" => 1, "Height" => 1,
        "BitsPerComponent" => bits, "ColorSpace" => Object::name("DeviceGray"),
        "Filter" => filters,
    };
    Stream::new(dict, data.to_vec())
}

/// What decoding `stream` fails with, over no objects.
fn refused(stream: &Stream) -> Error {
    let objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let provider = WithStreams::new(&objects, |id, _| {
        Err(Unreadable::new(id, Why::Damaged, "none"))
    });
    let options = DecodeOptions::ISO;
    decode_stream_raw(provider, stream, None, &options, &mut Budget::default()).unwrap_err()
}

/// A filter's name, given [`WORD`], is said one line, quoted escaped and
/// cut; a codec is named by its filter's name; a codec's own error is said
/// in its words; and every other message says no more than numbers and the
/// crate's own words. So does decoding an image after whose codec a filter
/// named [`WORD`] follows, and images a JBIG2 or a JPEG 2000 decoder can't
/// read.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    assert_eq!(WORD.len(), 48);
    let unsupported = Error::UnsupportedFilter {
        filter: WORD.as_bytes().to_vec(),
    };
    let words = format!("unsupported image filter /{}", quoted());
    assert_eq!(unsupported.to_string(), words);
    let named = [
        (ImageCodec::Raw, "raw"),
        (ImageCodec::Dct, "DCT"),
        (ImageCodec::CcittFax, "CCITTFax"),
        (ImageCodec::Jbig2, "JBIG2"),
        (ImageCodec::Jpx, "JPX"),
    ];
    for (codec, name) in named {
        assert_eq!(codec.to_string(), name);
    }
    let codec = Error::Codec {
        codec: ImageCodec::Jpx,
        detail: "it ends early".into(),
    };
    assert_eq!(codec.to_string(), "JPX decode failed: it ends early");
    let refusal = Error::Refused {
        codec: ImageCodec::CcittFax,
        detail: "/Columns 0".into(),
    };
    assert_eq!(
        refusal.to_string(),
        "CCITTFax image refused under PDFium's rules: /Columns 0"
    );

    let after = image(
        vec![Object::name("DCTDecode"), Object::name(WORD)],
        8,
        b"\xff\xd8",
    );
    let error = refused(&after);
    assert!(
        matches!(error, Error::UnsupportedFilter { .. }),
        "{error:?}"
    );
    assert_eq!(error.to_string(), words);

    let mut said = vec![unsupported.to_string(), codec.to_string()];
    for (filter, bits) in [("JBIG2Decode", 1), ("JPXDecode", 8)] {
        let error = refused(&image(
            vec![Object::name(filter)],
            bits,
            &[0x97, 0x4a, 0x42, 0x32],
        ));
        assert!(matches!(error, Error::Codec { .. }), "{filter}: {error:?}");
        said.push(chain(&error).to_string());
    }
    let id = ObjectId::new(4, 0);
    let errors = [
        Error::Unreadable(Unreadable::new(id, Why::Locked, "4 0 R doesn't read")),
        Error::NotAnImage,
        Error::TooLarge { bytes: 9, max: 8 },
        Error::MissingColorSpace,
        Error::InvalidBitsPerComponent { bpc: -3 },
    ];
    said.extend(errors.iter().map(|error| chain(error).to_string()));
    let faults = [
        Fault::ShortStream,
        Fault::TrailingBytes,
        Fault::DimensionMismatch,
        Fault::ComponentMismatch,
        Fault::InvalidDecode,
        Fault::StencilHasColorSpace,
        Fault::InvalidMask,
        Fault::InvalidSMask,
        Fault::InvalidMatte,
        Fault::TruncatedFax,
        Fault::InvalidBitsPerComponent,
        Fault::Damaged { id },
        Fault::Color(pdf_color::Fault::NotASpace),
    ];
    said.extend(faults.iter().map(ToString::to_string));
    for words in &said {
        one_line(words);
    }
}

/// An error's `Debug` gives a filter's name of 2,000 bytes as a name's
/// `Debug` does, its first 64 bytes, never whole.
#[test]
fn each_debug_and_message_is_bounded() {
    let long = format!("{}STRING_END", "s".repeat(1990));
    let error = refused(&image(
        vec![Object::name("DCTDecode"), Object::name(long.as_str())],
        8,
        b"\xff\xd8",
    ));
    for shown in [format!("{error:?}"), error.to_string()] {
        assert!(shown.len() < 2048, "{} bytes: {shown}", shown.len());
        assert!(!shown.contains("STRING_END"), "{shown}");
    }
}
