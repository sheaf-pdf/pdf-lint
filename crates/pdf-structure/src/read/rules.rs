//! The rules a file is read by ([`Options::rules`]), as each read takes
//! them: its objects' tokens read by them, and its streams' filters decoded
//! by them, by a reading, a reading beside its document, and a document
//! alone, read so or given them; and what a stream handed out says of its
//! data, whole or not.

use pdf_fixtures::fixture;
use pdf_objects::{Streams, dict};

use super::*;
use crate::source::Document;

/// A catalog, its page tree of one page, and object 5, `body`.
fn with(body: &[u8]) -> Vec<u8> {
    let objects: [(u32, &[u8]); 4] = [
        (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] >>"),
        (5, body),
    ];
    fixture::assembled("1.7", &objects, "<< /Size 6 /Root 1 0 R >>")
}

/// LZW codes 256 (clear), 65, 66, 260 and 257 (the end), nine bits each:
/// after 66 the table's next entry is 259, so 260 is past it. qpdf's
/// reading stops there, `AB` decoded (pdf-filters' `Fault::Code`); PDFium's
/// reads it as that entry, the last code's bytes and their first byte
/// again, `ABBB` (`Fault::AsNext`).
fn past_the_table() -> Vec<u8> {
    let bits = [256u64, 65, 66, 260, 257]
        .iter()
        .fold(0, |bits, &code| bits << 9 | code);
    (bits << 3).to_be_bytes()[2..].to_vec()
}

/// An object's tokens are read by the rules the file is read by: `--5` is
/// a keyword by ISO 32000-2's (7.3.3), where a value goes, so the
/// dictionary doesn't parse, and by PDFium's it's the integer 0.
#[test]
fn an_objects_tokens_are_read_by_the_files_rules() {
    let file = with(b"<< /N --5 >>");
    let five = ObjectId::new(5, 0);
    for rules in [Rules::Iso, Rules::Pdfium] {
        let options = Options {
            rules,
            ..Options::DEFAULT
        };
        let reading = Reading::open(&file[..], &options).unwrap();
        assert_eq!(reading.rules(), rules);
        let read = reading.get(five);
        match rules {
            Rules::Iso => {
                let Err(Error::Unread(Unread::Parse(error))) = read else {
                    panic!("{read:?}")
                };
                assert!(
                    matches!(error.kind(), parse::ErrorKind::Keyword { .. }),
                    "{error:?}"
                );
            }
            _ => {
                let object = read.unwrap();
                let n = object.as_dict().and_then(|d| d.get(b"N"));
                assert_eq!(n.and_then(Object::as_integer), Some(0));
            }
        }
    }
}

/// A stream's filters decode by the rules the file is read by: qpdf's
/// reading under [`Rules::Iso`], PDFium's under [`Rules::Pdfium`]
/// ([`past_the_table`]). So a reading decodes it, and a reading beside its
/// document; a document read so has them, and one that holds a stream's
/// data decodes it by those it has. Either reading says a fault, so what's
/// handed out through [`Streams`] is partial.
#[test]
fn a_streams_filters_decode_by_the_files_rules() {
    let data = past_the_table();
    let stream = [
        format!("<< /Filter /LZWDecode /Length {} >>\nstream\n", data.len()).as_bytes(),
        &data,
        b"\nendstream",
    ]
    .concat();
    let file = with(&stream);
    let five = ObjectId::new(5, 0);
    for (rules, decoded) in [(Rules::Iso, &b"AB"[..]), (Rules::Pdfium, b"ABBB")] {
        let options = Options {
            rules,
            ..Options::DEFAULT
        };
        let reading = Reading::open(&file[..], &options).unwrap();
        let Err(Error::Decode(error)) = reading.decoded_within(five, usize::MAX) else {
            panic!("{rules:?}: decoded cleanly")
        };
        assert_eq!(error.data, decoded, "{rules:?}");
        let given = Streams::decoded_standard(&reading, five, usize::MAX).unwrap();
        assert_eq!((&*given.data, given.is_partial()), (decoded, true));
        let beside = WithReading::new(&file[..], &options).unwrap();
        assert_eq!(beside.rules(), rules);
        let given = Streams::decoded_standard(&beside, five, usize::MAX).unwrap();
        assert_eq!((&*given.data, given.is_partial()), (decoded, true));
        assert_eq!(document(&file, &options).rules(), rules);
    }
    // A document holds a stream's data as bytes it's given, decoded by its rules:
    // ISO 32000-2's, made anew, else those it's given.
    let mut doc = Document::new(Version::new(1, 7), Dict::new());
    assert_eq!(doc.rules(), Rules::Iso);
    let five = doc.add(pdf_objects::object::Stream::new(
        dict! { "Filter" => Object::name("LZWDecode") },
        data,
    ));
    for (rules, decoded) in [(Rules::Iso, &b"AB"[..]), (Rules::Pdfium, b"ABBB")] {
        doc.set_rules(rules);
        assert_eq!(doc.rules(), rules);
        let held = &doc;
        let given = Streams::decoded_standard(&held, five, usize::MAX).unwrap();
        assert_eq!((&*given.data, given.is_partial()), (decoded, true));
    }
}

/// What [`Streams::decoded_standard`] hands out says whether it decoded
/// whole: a stream whose Flate data decodes cleanly is intact, and one
/// whose data lacks its checksum's last byte, which decodes whole but says
/// a fault, is partial.
#[test]
fn a_stream_handed_out_says_whether_it_decoded_whole() {
    let plain = b"0 0 m 99 99 l S";
    let zlib = fixture::zlib(plain);
    for (data, partial) in [(&zlib[..], false), (&zlib[..zlib.len() - 1], true)] {
        let stream = [
            format!(
                "<< /Filter /FlateDecode /Length {} >>\nstream\n",
                data.len()
            )
            .as_bytes(),
            data,
            b"\nendstream",
        ]
        .concat();
        let file = with(&stream);
        let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
        let given = Streams::decoded_standard(&reading, ObjectId::new(5, 0), usize::MAX).unwrap();
        assert_eq!(&*given.data, plain);
        assert_eq!(given.is_partial(), partial);
        assert_eq!(given.is_intact(), !partial);
    }
}
