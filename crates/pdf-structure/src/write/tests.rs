//! What the writer writes, read back by the reader: cross-reference
//! sections that read as sound, tables and streams, a full write's and an
//! update's, placed past any bytes before the header; object streams,
//! their members read back through the sections that list them; an
//! encrypted file's objects, encrypted as they're written, read back by
//! their password, nothing the list encrypts in the clear; whole files and
//! updates, read, written and read again, the same objects, and what each
//! refuses; and copies, an object as read written as the bytes it was read
//! from, a test for each rule.

use std::borrow::Cow;
use std::sync::Arc;

use pdf_crypt::rand_core::SeedableRng;
use pdf_crypt::writer::{self, Kind, Settings};
use pdf_crypt::{Fault, Password, Protection};
use pdf_filters::{Backend, Filter, Level, Predictor};
use pdf_fixtures::fixture::{self, Body, Xref};
use pdf_objects::fault::Place;
use pdf_objects::object::{Data, Dict, Form, Object, ObjectId, Span, Str, Stream, Value};
use pdf_objects::serialize::{self, Encrypt, Refused};
use pdf_objects::{chain, dict};
use sha2::{Digest, Sha256};

use super::{Deflate, Encryptor, Entry, Error, Section, Unencryptable};
use crate::fuzz::Flipped;
use crate::read::{self, Bounds, ByteSource, Options, Reading, XrefEntry};
use crate::{Encryption, Record, Source, Unread, XrefKind, write};

fn open(bytes: &[u8]) -> Reading<Arc<[u8]>> {
    Reading::open(Arc::<[u8]>::from(bytes), &Options::DEFAULT).unwrap()
}

/// Whether `pdf` was read by its cross-reference sections, with nothing to
/// tell of.
fn sound(pdf: &Reading<Arc<[u8]>>) -> bool {
    pdf.trailer().unwritten.is_none() && pdf.faults().is_empty()
}

/// Whether `pdf`, of a file with `before` bytes before its header, was read
/// by its cross-reference sections, with nothing to tell of but where the
/// header is.
fn sound_past(pdf: &Reading<Arc<[u8]>>, before: usize) -> bool {
    let header = Place::new(None, Some(Span::new(None, before, before + 5)));
    let said = [(header, crate::Fault::HeaderAt { at: before })];
    pdf.trailer().unwritten.is_none() && pdf.faults() == said
}

/// `pdf`'s trailer's `/Size`.
fn size(pdf: &Reading<Arc<[u8]>>) -> u32 {
    let size = pdf
        .trailer()
        .dict()
        .get(b"Size")
        .and_then(Object::as_integer);
    u32::try_from(size.unwrap()).unwrap()
}

/// Where `pdf`'s newest section starts, and its kind.
fn newest(pdf: &Reading<Arc<[u8]>>) -> (usize, XrefKind) {
    pdf.facts().newest.unwrap()
}

/// `o` as built: every place it was written left out, a dictionary's keys'
/// too, its strings' forms kept.
fn unplaced(o: &Object) -> Object {
    let mut o = o.clone();
    let mut stack = vec![&mut o];
    while let Some(o) = stack.pop() {
        match o.value_mut() {
            Value::Array(a) => stack.extend(a.iter_mut()),
            Value::Dict(d) => {
                for entry in d.entries_mut() {
                    entry.clear_key_span();
                    stack.push(entry.value_mut());
                }
            }
            Value::Stream(s) => {
                for entry in s.dict.entries_mut() {
                    entry.clear_key_span();
                    stack.push(entry.value_mut());
                }
            }
            _ => {}
        }
    }
    o
}

/// Object `id` of `pdf`, as built.
fn value(pdf: &Reading<Arc<[u8]>>, id: ObjectId) -> Object {
    unplaced(pdf.get(id).unwrap())
}

/// Object `id` of `pdf`, as built, a stream's data as the reading hands it
/// out: what two files of the same objects read alike, wherever each put
/// them.
fn handed(pdf: &Reading<Arc<[u8]>>, id: ObjectId) -> Object {
    let mut o = value(pdf, id);
    if let Some(stream) = o.as_stream_mut() {
        stream.data = Data::Bytes(pdf.data(id).unwrap().into_owned());
    }
    o
}

/// `stream`'s data, inflated.
fn inflated(stream: &Stream) -> Vec<u8> {
    let flate = Filter::Flate {
        predictor: Predictor::None,
    };
    let data = stream.data.bytes().unwrap();
    pdf_filters::decode(data, &[flate], usize::MAX, Backend::MinizOxide).unwrap()
}

fn catalog() -> Object {
    Object::from(dict! { "Type" => Object::name("Catalog") })
}

/// A file the writer wrote: a catalog as object 1, then `objects`, and a
/// full table.
fn file(objects: &[(u32, Object)]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut section = Section::full(0);
    for (num, obj) in std::iter::once(&(1, catalog())).chain(objects) {
        let pos = serialize::indirect(&mut out, ObjectId::new(*num, 0), obj).unwrap();
        section.insert(
            *num,
            Entry::InUse {
                offset: pos,
                generation: 0,
            },
        );
    }
    let pos = out.len();
    section
        .table(&mut out, dict! { "Root" => ObjectId::new(1, 0) }, pos)
        .unwrap();
    out
}

/// A trailer that can't be written, as it holds a real that isn't a finite
/// number, is refused, and nothing is written: by a table, and by a
/// stream, whose dictionary it is.
#[test]
fn nan_and_infinities_in_a_trailer_are_refused() {
    for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut out = b"%PDF-1.7\n".to_vec();
        let trailer = dict! { "Root" => ObjectId::new(1, 0), "Odd" => x };
        assert_eq!(
            Section::full(2).table(&mut out, trailer.clone(), 9),
            Err(Error::Serialize(serialize::Error::NonFinite { id: None }))
        );
        assert_eq!(
            Section::full(2).stream(&mut out, 2, trailer, 9, Deflate::DEFAULT),
            Err(Error::Serialize(serialize::Error::NonFinite {
                id: Some(ObjectId::new(2, 0))
            }))
        );
        assert_eq!(out, b"%PDF-1.7\n", "nothing written");
    }
    assert_eq!(
        Error::Serialize(serialize::Error::NonFinite { id: None }).to_string(),
        "non-finite real number"
    );
}

#[test]
fn a_full_table_links_its_free_entries() {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut section = Section::full(4);
    let one = serialize::indirect(&mut out, ObjectId::new(1, 0), &catalog()).unwrap();
    section.insert(
        1,
        Entry::InUse {
            offset: one,
            generation: 0,
        },
    );
    let three = serialize::indirect(&mut out, ObjectId::new(3, 2), &Object::from(3)).unwrap();
    section.insert(
        3,
        Entry::InUse {
            offset: three,
            generation: 2,
        },
    );
    // 2 was deleted at generation 4, 4 was never used, and 5, deleted,
    // grows the section past the size it was given.
    section.insert(2, Entry::Free { generation: 5 });
    section.insert(5, Entry::Free { generation: 1 });
    let pos = out.len();
    section
        .table(&mut out, dict! { "Root" => ObjectId::new(1, 0) }, pos)
        .unwrap();
    let want = format!(
        "xref\n0 6\n\
         0000000002 65535 f \n\
         {one:010} 00000 n \n\
         0000000004 00005 f \n\
         {three:010} 00002 n \n\
         0000000005 00000 f \n\
         0000000000 00001 f \n\
         trailer\n<</Root 1 0 R/Size 6>>\nstartxref\n{pos}\n%%EOF\n"
    );
    assert_eq!(String::from_utf8_lossy(&out[pos..]), want);
    let pdf = open(&out);
    assert!(sound(&pdf));
    assert_eq!(newest(&pdf).1, XrefKind::Table);
    assert_eq!(size(&pdf), 6);
    assert_eq!(
        pdf.ids().collect::<Vec<_>>(),
        [ObjectId::new(1, 0), ObjectId::new(3, 2)]
    );
    assert_eq!(value(&pdf, ObjectId::new(3, 2)), Object::from(3));
}

#[test]
fn appended_runs_free_deleted_objects_with_the_next_generation() {
    let mut out = file(&[(2, Object::from(2)), (3, Object::from(3))]);
    let base = open(&out);
    let prev = newest(&base).0;
    let mut section = Section::append(size(&base), 0);
    let marked = Object::from(dict! { "Type" => Object::name("Catalog"), "Marked" => true });
    let one = serialize::indirect(&mut out, ObjectId::new(1, 0), &marked).unwrap();
    section.insert(
        1,
        Entry::InUse {
            offset: one,
            generation: 0,
        },
    );
    section.insert(3, Entry::Free { generation: 1 });
    let five = serialize::indirect(&mut out, ObjectId::new(5, 0), &Object::from(5)).unwrap();
    section.insert(
        5,
        Entry::InUse {
            offset: five,
            generation: 0,
        },
    );
    let pos = out.len();
    let trailer = dict! { "Root" => ObjectId::new(1, 0), "Prev" => prev as i64 };
    section.table(&mut out, trailer, pos).unwrap();
    let want = format!(
        "xref\n0 2\n\
         0000000003 65535 f \n\
         {one:010} 00000 n \n\
         3 1\n\
         0000000000 00001 f \n\
         5 1\n\
         {five:010} 00000 n \n\
         trailer\n<</Root 1 0 R/Prev {prev}/Size 6>>\nstartxref\n{pos}\n%%EOF\n"
    );
    assert_eq!(String::from_utf8_lossy(&out[pos..]), want);
    // The reader takes object 3 out, as PDFium and qpdf do: the newest
    // section frees it.
    let pdf = open(&out);
    assert!(sound(&pdf));
    assert_eq!(pdf.facts().sections, 2);
    assert_eq!(size(&pdf), 6);
    assert_eq!(value(&pdf, ObjectId::new(1, 0)), marked);
    assert_eq!(value(&pdf, ObjectId::new(2, 0)), Object::from(2));
    assert!(pdf.get(ObjectId::new(3, 0)).is_err());
    assert_eq!(value(&pdf, ObjectId::new(5, 0)), Object::from(5));
}

/// Read from its header, as the reader, PDFium, pdf.js and qpdf read
/// positions (ISO 32000-2, 7.5.2): an update to a file with bytes before
/// its header reads by its sections, with or without them, nothing told
/// but where the header is.
#[test]
fn positions_count_from_the_header() {
    let mut out = vec![b'~'; 100];
    out.extend(file(&[(2, Object::from(2))]));
    assert_eq!(open(&out).facts().header_offset, Some(100));
    let base = open(&out[100..]);
    let mut section = Section::append(size(&base), 100);
    let pos = serialize::indirect(&mut out, ObjectId::new(2, 0), &Object::from(22)).unwrap();
    section.insert(
        2,
        Entry::InUse {
            offset: pos,
            generation: 0,
        },
    );
    let pos = out.len();
    let trailer = dict! { "Root" => ObjectId::new(1, 0), "Prev" => newest(&base).0 as i64 };
    section.table(&mut out, trailer, pos).unwrap();
    assert!(out.ends_with(format!("startxref\n{}\n%%EOF\n", pos - 100).as_bytes()));
    let pdf = open(&out[100..]);
    assert!(sound(&pdf));
    assert_eq!(value(&pdf, ObjectId::new(2, 0)), Object::from(22));
    let prefixed = open(&out);
    assert!(sound_past(&prefixed, 100), "{:?}", prefixed.faults());
    assert_eq!(prefixed.facts().sections, 2);
    assert_eq!(value(&prefixed, ObjectId::new(2, 0)), Object::from(22));
    let record = prefixed.record(ObjectId::new(2, 0)).unwrap();
    assert_eq!(record.at.start(), pos_of_two(&out));
}

/// Where the last `2 0 obj` in `file` starts.
fn pos_of_two(file: &[u8]) -> usize {
    file.windows(7).rposition(|w| w == b"2 0 obj").unwrap()
}

#[test]
fn a_table_refuses_offsets_past_ten_digits() {
    let far = 10_000_000_000;
    let mut section = Section::full(0);
    section.insert(
        1,
        Entry::InUse {
            offset: far,
            generation: 0,
        },
    );
    let mut out = b"%PDF-1.7\n".to_vec();
    assert_eq!(
        section.table(&mut out, Dict::new(), far + 10),
        Err(Error::TooFar(far as u64))
    );
    assert_eq!(out, b"%PDF-1.7\n", "nothing written");
}

/// Cross-reference stream `id`'s `/Index` and its rows, each `[type,
/// field, generation]`, read by its `/W`. A full write's, which has no
/// `/Prev`, is deflated under the PNG Up predictor, a column for each
/// byte of a row; an append's is uncompressed.
fn rows(pdf: &Reading<Arc<[u8]>>, id: ObjectId) -> (Vec<i64>, Vec<i64>, Vec<[u64; 3]>) {
    let s = pdf.get(id).unwrap().as_stream().unwrap();
    assert_eq!(s.dict.type_name(), Some(&b"XRef"[..]));
    let ints = |key: &[u8]| -> Vec<i64> {
        let array = s.dict.get(key).unwrap().as_array().unwrap();
        array.iter().map(|o| o.as_integer().unwrap()).collect()
    };
    let (index, w) = (ints(b"Index"), ints(b"W"));
    let widths: Vec<usize> = w.iter().map(|&n| n as usize).collect();
    let columns: usize = widths.iter().sum();
    if s.dict.has(b"Prev") {
        assert!(!s.dict.has(b"Filter"), "an update's is uncompressed");
        assert!(!s.dict.has(b"DecodeParms"), "an update's has no predictor");
    } else {
        let flate = s.dict.get(b"Filter").and_then(Object::as_name);
        assert_eq!(flate, Some(&b"FlateDecode"[..]));
        let parms = s.dict.get(b"DecodeParms").unwrap().as_dict().unwrap();
        assert_eq!(
            parms.get(b"Predictor").and_then(Object::as_integer),
            Some(12)
        );
        assert_eq!(
            parms.get(b"Columns").and_then(Object::as_integer),
            Some(columns as i64)
        );
    }
    let rows = pdf
        .decoded_within(id, usize::MAX)
        .unwrap()
        .chunks(columns)
        .map(|row| {
            let mut fields = [0; 3];
            let mut at = 0;
            for (field, width) in fields.iter_mut().zip(&widths) {
                *field = row[at..at + width]
                    .iter()
                    .fold(0, |n, &b| n << 8 | u64::from(b));
                at += width;
            }
            fields
        })
        .collect();
    (index, w, rows)
}

#[test]
fn an_xref_stream_lists_its_index() {
    // A full write: three objects, and the stream as 4.
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut section = Section::full(0);
    let mut at = Vec::new();
    for (num, obj) in [(1, catalog()), (2, Object::from(2)), (3, Object::from(3))] {
        let pos = serialize::indirect(&mut out, ObjectId::new(num, 0), &obj).unwrap();
        section.insert(
            num,
            Entry::InUse {
                offset: pos,
                generation: 0,
            },
        );
        at.push(pos as u64);
    }
    let pos = out.len();
    section
        .stream(
            &mut out,
            4,
            dict! { "Root" => ObjectId::new(1, 0) },
            pos,
            Deflate::DEFAULT,
        )
        .unwrap();
    assert!(out.ends_with(format!("endobj\nstartxref\n{pos}\n%%EOF\n").as_bytes()));
    let base = open(&out);
    assert!(sound(&base));
    assert_eq!(newest(&base).1, XrefKind::Stream);
    assert_eq!(size(&base), 5);
    let (index, w, got) = rows(&base, ObjectId::new(4, 0));
    assert_eq!(index, [0, 5]);
    // As wide as the largest offset, the stream's own, needs.
    assert_eq!(w, [1, if pos < 256 { 1 } else { 2 }, 2]);
    let want = [
        [0, 0, 65535],
        [1, at[0], 0],
        [1, at[1], 0],
        [1, at[2], 0],
        [1, pos as u64, 0],
    ];
    assert_eq!(got, want);

    // An append: 2 rewritten, 3 deleted, and the stream as 5.
    let mut section = Section::append(size(&base), 0);
    let two = serialize::indirect(&mut out, ObjectId::new(2, 0), &Object::from(22)).unwrap();
    section.insert(
        2,
        Entry::InUse {
            offset: two,
            generation: 0,
        },
    );
    section.insert(3, Entry::Free { generation: 1 });
    let pos = out.len();
    let trailer = dict! { "Root" => ObjectId::new(1, 0), "Prev" => newest(&base).0 as i64 };
    section
        .stream(&mut out, 5, trailer, pos, Deflate::DEFAULT)
        .unwrap();
    let pdf = open(&out);
    assert!(sound(&pdf));
    assert_eq!(newest(&pdf).1, XrefKind::Stream);
    assert_eq!(pdf.facts().sections, 2);
    assert_eq!(size(&pdf), 6);
    let (index, _, got) = rows(&pdf, ObjectId::new(5, 0));
    assert_eq!(index, [0, 1, 2, 2, 5, 1]);
    let want = [
        [0, 3, 65535],
        [1, two as u64, 0],
        [0, 0, 1],
        [1, pos as u64, 0],
    ];
    assert_eq!(got, want);
    assert_eq!(value(&pdf, ObjectId::new(2, 0)), Object::from(22));
}

/// A full write's cross-reference stream is deflated under the PNG Up
/// predictor, into fewer bytes than its rows, and the reader reads it
/// back.
#[test]
fn a_full_xref_stream_is_compressed_with_the_up_predictor() {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut section = Section::full(0);
    let mut at = Vec::new();
    for num in 1..=200 {
        let obj = if num == 1 {
            catalog()
        } else {
            Object::from(num)
        };
        let pos = serialize::indirect(&mut out, ObjectId::new(num, 0), &obj).unwrap();
        section.insert(
            num,
            Entry::InUse {
                offset: pos,
                generation: 0,
            },
        );
        at.push(pos as u64);
    }
    let pos = out.len();
    section
        .stream(
            &mut out,
            201,
            dict! { "Root" => ObjectId::new(1, 0) },
            pos,
            Deflate::DEFAULT,
        )
        .unwrap();
    let pdf = open(&out);
    assert!(sound(&pdf));
    assert_eq!(size(&pdf), 202);
    let (index, w, got) = rows(&pdf, ObjectId::new(201, 0));
    assert_eq!(index, [0, 202]);
    assert_eq!(w, [1, 2, 2]);
    let want: Vec<[u64; 3]> = std::iter::once([0, 0, 65535])
        .chain(at.iter().map(|&pos| [1, pos, 0]))
        .chain([[1, pos as u64, 0]])
        .collect();
    assert_eq!(got, want);
    let stored = pdf.data(ObjectId::new(201, 0)).unwrap();
    assert!(
        stored.len() < got.len() * 5,
        "{} bytes for {} rows of 5",
        stored.len(),
        got.len()
    );
    for num in 2..=200 {
        assert_eq!(value(&pdf, ObjectId::new(num, 0)), Object::from(num));
    }
}

/// `members`, each its number and its object, as direct syntax.
fn as_members(members: &[(u32, Object)]) -> Vec<(u32, Vec<u8>)> {
    (members.iter())
        .map(|(num, obj)| {
            let mut bytes = Vec::new();
            serialize::write(&mut bytes, obj).unwrap();
            (*num, bytes)
        })
        .collect()
}

/// An object stream holding `members`, in order.
fn container(members: &[(u32, Object)]) -> Object {
    let stream = write::container(&as_members(members), Deflate::DEFAULT).unwrap();
    Object::from(stream.unwrap())
}

/// A file of a catalog, `container` as object `num` and a cross-reference
/// stream listing each of `members` in it, in order: for the reader to
/// read them from it.
fn packed(num: u32, container: &Stream, members: &[u32], deflate: Deflate) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut section = Section::full(0);
    let container = Object::from(container.clone());
    for (n, obj) in [(1, catalog()), (num, container)] {
        let pos = serialize::indirect(&mut out, ObjectId::new(n, 0), &obj).unwrap();
        section.insert(
            n,
            Entry::InUse {
                offset: pos,
                generation: 0,
            },
        );
    }
    for (index, &n) in (0..).zip(members) {
        section.insert(n, Entry::Compressed { stream: num, index });
    }
    let pos = out.len();
    let own = section.size();
    let trailer = dict! { "Root" => ObjectId::new(1, 0) };
    section
        .stream(&mut out, own, trailer, pos, deflate)
        .unwrap();
    out
}

/// Every exclusion of 7.5.7, and a signature's: streams (a
/// cross-reference stream's among them), a generation past 0, an
/// encryption dictionary, the linearization dictionary and a signature
/// dictionary, told after PDFium's tell. Everything else packs, a
/// signature field's widget with it: its `/Type /Annot` comes before its
/// `/FT /Sig`.
#[test]
fn packable_leaves_out_what_iso_7_5_7_does() {
    let dict = |d: Dict| Object::from(d);
    let stream = |d: Dict| Object::from(Stream::new(d, b"data".to_vec()));
    let bytes = |b: &[u8]| Object::hex(b);
    let never = [
        ("a stream", stream(dict! {})),
        (
            "a cross-reference stream",
            stream(dict! { "Type" => Object::name("XRef") }),
        ),
        (
            "an object stream",
            stream(dict! { "Type" => Object::name("ObjStm") }),
        ),
        (
            "an encryption dictionary",
            dict(dict! {
                "Filter" => Object::name("Standard"),
                "V" => 2,
                "O" => bytes(b"o"),
                "U" => bytes(b"u"),
            }),
        ),
        (
            "the linearization dictionary",
            dict(dict! { "Linearized" => 1, "L" => 1000 }),
        ),
        (
            "a signature",
            dict(
                dict! { "Type" => Object::name("Sig"), "Filter" => Object::name("Adobe.PPKLite") },
            ),
        ),
        (
            "a time stamp",
            dict(dict! { "Type" => Object::name("DocTimeStamp") }),
        ),
        (
            "a signature by /FT",
            dict(dict! { "FT" => Object::name("Sig") }),
        ),
        (
            "a signature without /Type",
            dict(dict! {
                "ByteRange" => vec![Object::from(0), Object::from(10)],
                "Contents" => bytes(b"sig"),
            }),
        ),
    ];
    for (what, obj) in &never {
        assert!(!write::packable(ObjectId::new(5, 0), obj), "{what}");
    }
    let catalog = catalog();
    assert!(write::packable(ObjectId::new(5, 0), &catalog));
    assert!(
        !write::packable(ObjectId::new(5, 1), &catalog),
        "generation 1"
    );
    let packs = [
        ("a catalog", catalog),
        ("an integer", Object::from(7)),
        ("null", Object::null()),
        ("a string", bytes(b"text")),
        (
            "an array",
            Object::from(vec![Object::from(ObjectId::new(2, 0)), Object::from(1.5)]),
        ),
        ("a reference", Object::from(ObjectId::new(3, 0))),
        (
            "a signature field's widget",
            dict(dict! {
                "Type" => Object::name("Annot"),
                "Subtype" => Object::name("Widget"),
                "FT" => Object::name("Sig"),
                "V" => ObjectId::new(9, 0),
            }),
        ),
        (
            "a button field",
            dict(dict! { "FT" => Object::name("Btn"), "V" => ObjectId::new(9, 0) }),
        ),
        (
            "a /Filter name alone",
            dict(dict! { "Filter" => Object::name("Standard"), "O" => bytes(b"o") }),
        ),
        (
            "/Contents without /ByteRange",
            dict(dict! { "Contents" => bytes(b"text") }),
        ),
    ];
    for (what, obj) in &packs {
        assert!(write::packable(ObjectId::new(5, 0), obj), "{what}");
    }
}

/// What 7.5.7 keeps out of an object stream, by what the object alone
/// tells, each by its tell: its value a stream, its generation, an
/// encryption dictionary's shape, `/Linearized`; a stream first, at any
/// generation. What only the file tells, an object stream's `/Length` or a
/// linearized file's catalog and pages, and a signature, which `packable`
/// keeps out but the clause doesn't, are none. Each says what it is.
#[test]
fn kept_out_tells_what_iso_7_5_7_keeps_out_by_the_object_alone() {
    use write::KeptOut;
    let dict = |d: Dict| Object::from(d);
    let stream = |d: Dict| Object::from(Stream::new(d, b"data".to_vec()));
    let bytes = |b: &[u8]| Object::hex(b);
    let encryption = dict(dict! {
        "Filter" => Object::name("Standard"),
        "V" => 2,
        "O" => bytes(b"o"),
        "U" => bytes(b"u"),
    });
    let linearization = dict(dict! { "Linearized" => 1, "L" => 1000 });
    let cases = [
        (ObjectId::new(5, 0), stream(dict! {}), Some(KeptOut::Stream)),
        (
            ObjectId::new(5, 0),
            stream(dict! { "Type" => Object::name("XRef") }),
            Some(KeptOut::Stream),
        ),
        (
            ObjectId::new(5, 0),
            stream(dict! { "Type" => Object::name("ObjStm") }),
            Some(KeptOut::Stream),
        ),
        (ObjectId::new(5, 2), stream(dict! {}), Some(KeptOut::Stream)),
        (ObjectId::new(5, 1), catalog(), Some(KeptOut::Generation)),
        (
            ObjectId::new(5, 1),
            encryption.clone(),
            Some(KeptOut::Generation),
        ),
        (ObjectId::new(5, 0), encryption, Some(KeptOut::Encryption)),
        (
            ObjectId::new(5, 0),
            linearization,
            Some(KeptOut::Linearization),
        ),
        (ObjectId::new(5, 0), catalog(), None),
        (ObjectId::new(5, 0), Object::from(7), None),
        (
            ObjectId::new(5, 0),
            dict(dict! { "Type" => Object::name("Page") }),
            None,
        ),
        (
            ObjectId::new(5, 0),
            dict(dict! { "Filter" => Object::name("Standard"), "O" => bytes(b"o") }),
            None,
        ),
        (
            ObjectId::new(5, 0),
            dict(
                dict! { "Type" => Object::name("Sig"), "Filter" => Object::name("Adobe.PPKLite") },
            ),
            None,
        ),
    ];
    for (id, obj, kept) in &cases {
        assert_eq!(write::kept_out(*id, obj), *kept, "{id:?} {obj:?}");
        if kept.is_some() {
            assert!(!write::packable(*id, obj), "{id:?} {obj:?}");
        }
    }
    let said = [
        (KeptOut::Stream, "a stream"),
        (
            KeptOut::Generation,
            "an object at a generation other than 0",
        ),
        (KeptOut::Encryption, "the file's encryption dictionary"),
        (KeptOut::Length, "what an object stream's /Length refers to"),
        (KeptOut::Linearization, "a linearization dictionary"),
        (KeptOut::Catalog, "a linearized file's catalog"),
        (KeptOut::Page, "a linearized file's page"),
    ];
    for (kept, words) in said {
        assert_eq!(kept.to_string(), words);
    }
}

/// A container's header gives each member's number and where it starts,
/// counted from `/First`, each member followed by a newline so numbers
/// side by side don't run together; it's deflated, the reader reads every
/// member back, and its `/Length` is written direct.
#[test]
fn a_container_lists_each_member_where_it_is() {
    let literal = |s: &[u8]| Object::new(Value::String(Str::bytes(s), Some(Form::Literal)));
    let members = [
        (4, Object::from(12)),
        (9, Object::from(13)),
        (2, Object::name("Name")),
        (3, literal(b"two\nlines (")),
        (
            7,
            Object::from(
                dict! { "Kids" => vec![Object::from(ObjectId::new(4, 0)), Object::null()] },
            ),
        ),
        (8, Object::from(-0.5)),
        (11, Object::from(true)),
    ];
    let bytes = as_members(&members);
    let stream = write::container(&bytes, Deflate::DEFAULT).unwrap().unwrap();
    let ints = |key: &[u8]| stream.dict.get(key).unwrap().as_integer().unwrap();
    assert_eq!(stream.dict.type_name(), Some(&b"ObjStm"[..]));
    assert_eq!(
        stream.dict.get(b"Filter").and_then(Object::as_name),
        Some(&b"FlateDecode"[..])
    );
    assert_eq!(ints(b"N"), 7);
    let data = inflated(&stream);
    let first = ints(b"First") as usize;
    let header = std::str::from_utf8(&data[..first]).unwrap();
    assert!(header.ends_with('\n'), "{header:?}");
    let pairs: Vec<usize> = (header.split_whitespace())
        .map(|n| n.parse().unwrap())
        .collect();
    assert_eq!(pairs.len(), 14);
    for (pair, (num, member)) in pairs.chunks(2).zip(&bytes) {
        assert_eq!(pair[0], *num as usize);
        let at = first + pair[1];
        assert_eq!(&data[at..at + member.len()], member.as_slice());
        assert_eq!(data[at + member.len()], b'\n');
    }
    assert_eq!(
        data.len(),
        first + bytes.iter().map(|(_, b)| b.len() + 1).sum::<usize>()
    );
    let numbers: Vec<u32> = members.iter().map(|&(num, _)| num).collect();
    let read = open(&packed(20, &stream, &numbers, Deflate::DEFAULT));
    let packed = (read.entries()).filter(|(_, _, e)| matches!(e, XrefEntry::Compressed { .. }));
    assert_eq!(packed.count(), 7);
    for (num, obj) in &members {
        assert_eq!(value(&read, ObjectId::new(*num, 0)), *obj, "object {num}");
    }

    let mut out = Vec::new();
    serialize::indirect(
        &mut out,
        ObjectId::new(20, 0),
        &Object::from(stream.clone()),
    )
    .unwrap();
    let length = format!("/Length {}>>", stream.data.bytes().unwrap().len());
    assert!(
        out.windows(length.len()).any(|w| w == length.as_bytes()),
        "{}",
        String::from_utf8_lossy(&out[..out.len().min(80)])
    );
    let reread = open(&file(&[(20, Object::from(stream))]));
    let length = reread
        .get(ObjectId::new(20, 0))
        .unwrap()
        .as_stream()
        .unwrap()
        .dict
        .get(b"Length");
    assert_eq!(
        length.and_then(Object::as_integer),
        Some(reread.data(ObjectId::new(20, 0)).unwrap().len() as i64)
    );
}

/// A container's data may be as large as the reader decodes a stream to,
/// and no larger: one a byte past it isn't made, told before anything is
/// copied or deflated (the member here is zeroed memory nothing touches).
#[test]
fn a_container_past_what_the_reader_takes_isn_t_made() {
    assert!(write::fits(write::MAX_DATA));
    assert!(!write::fits(write::MAX_DATA + 1));
    assert_eq!(write::MAX_DATA, Bounds::DEFAULT.stream_bytes);
    // "1 0\n", then the member and its newline: one byte too many.
    let member = vec![0; write::MAX_DATA - 4];
    let made = write::container(&[(1, member)], Deflate::DEFAULT).unwrap();
    assert!(made.is_none());
}

/// An object in an object stream is listed as its container's number and
/// its place there (7.5.8.3's type 2), and the reader finds it: in a full
/// write, and in an update after bytes before the header, which a
/// container's number isn't counted from.
#[test]
fn a_type_2_entry_is_written_as_its_container_and_place() {
    let five = Object::new(Value::String(Str::bytes(b"five"), Some(Form::Literal)));
    let six = Object::from(dict! { "Six" => 6 });
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut section = Section::full(0);
    let objects = [
        (1, catalog()),
        (7, container(&[(5, five.clone()), (6, six.clone())])),
    ];
    let mut at = Vec::new();
    for (num, obj) in objects {
        let pos = serialize::indirect(&mut out, ObjectId::new(num, 0), &obj).unwrap();
        section.insert(
            num,
            Entry::InUse {
                offset: pos,
                generation: 0,
            },
        );
        at.push(pos as u64);
    }
    for (num, index) in [(5, 0), (6, 1)] {
        section.insert(num, Entry::Compressed { stream: 7, index });
    }
    let pos = out.len();
    section
        .stream(
            &mut out,
            8,
            dict! { "Root" => ObjectId::new(1, 0) },
            pos,
            Deflate::DEFAULT,
        )
        .unwrap();
    let base = open(&out);
    assert!(sound(&base));
    let (index, _, got) = rows(&base, ObjectId::new(8, 0));
    assert_eq!(index, [0, 9]);
    let want = [
        [0, 2, 65535],
        [1, at[0], 0],
        [0, 3, 0],
        [0, 4, 0],
        [0, 0, 0],
        [2, 7, 0],
        [2, 7, 1],
        [1, at[1], 0],
        [1, pos as u64, 0],
    ];
    assert_eq!(got, want);
    for (id, obj) in [(ObjectId::new(5, 0), &five), (ObjectId::new(6, 0), &six)] {
        assert_eq!(value(&base, id), *obj);
    }

    // An update to the file with 100 bytes before its header: 6 again,
    // in container 10. Read from its header, as PDFium, pdf.js and qpdf
    // read positions.
    let mut out = [vec![b'~'; 100], out].concat();
    assert_eq!(open(&out).facts().header_offset, Some(100));
    let base = open(&out[100..]);
    let mut section = Section::append(size(&base), 100);
    let sixty = Object::from(dict! { "Six" => 60 });
    let pos = serialize::indirect(
        &mut out,
        ObjectId::new(10, 0),
        &container(&[(6, sixty.clone())]),
    )
    .unwrap();
    section.insert(
        10,
        Entry::InUse {
            offset: pos,
            generation: 0,
        },
    );
    section.insert(
        6,
        Entry::Compressed {
            stream: 10,
            index: 0,
        },
    );
    let pos = out.len();
    let trailer = dict! { "Root" => ObjectId::new(1, 0), "Prev" => newest(&base).0 as i64 };
    section
        .stream(&mut out, 11, trailer, pos, Deflate::DEFAULT)
        .unwrap();
    let pdf = open(&out[100..]);
    assert!(sound(&pdf));
    assert_eq!(pdf.facts().sections, 2);
    let (index, _, got) = rows(&pdf, ObjectId::new(11, 0));
    assert_eq!(index, [6, 1, 10, 2]);
    assert_eq!(got[0], [2, 10, 0]);
    assert_eq!(value(&pdf, ObjectId::new(5, 0)), five);
    assert_eq!(value(&pdf, ObjectId::new(6, 0)), sixty);
    // Read with them, the same.
    let prefixed = open(&out);
    assert!(sound_past(&prefixed, 100), "{:?}", prefixed.faults());
    assert_eq!(prefixed.facts().sections, 2);
    assert_eq!(value(&prefixed, ObjectId::new(5, 0)), five);
    assert_eq!(value(&prefixed, ObjectId::new(6, 0)), sixty);
}

/// A table can't list an object stream's member: it's refused, and
/// nothing is written.
#[test]
fn a_table_refuses_a_packed_entry() {
    let mut section = Section::full(0);
    section.insert(
        1,
        Entry::InUse {
            offset: 9,
            generation: 0,
        },
    );
    section.insert(
        5,
        Entry::Compressed {
            stream: 7,
            index: 0,
        },
    );
    let mut out = b"%PDF-1.7\n".to_vec();
    assert_eq!(
        section.table(&mut out, dict! { "Root" => ObjectId::new(1, 0) }, 20),
        Err(Error::Packed(5))
    );
    assert_eq!(out, b"%PDF-1.7\n", "nothing written");
    assert_eq!(
        Error::Packed(5).to_string(),
        "a cross-reference table can't list object 5, which is in an object stream"
    );
}

/// What a section lists each number as, given back: where each object
/// landed. Entry 0 is the section's own, the free list's head, so an
/// entry given for it is passed over.
#[test]
fn a_section_gives_back_what_it_lists_each_number_as() {
    let mut section = Section::full(3);
    let entries = [
        (
            1,
            Entry::InUse {
                offset: 9,
                generation: 0,
            },
        ),
        (4, Entry::Free { generation: 2 }),
        (
            6,
            Entry::Compressed {
                stream: 1,
                index: 3,
            },
        ),
    ];
    for (num, entry) in entries {
        section.insert(num, entry);
    }
    for (num, entry) in entries {
        assert!(section.lists(num));
        assert_eq!(section.get(num), Some(entry), "{num}");
    }
    assert_eq!(section.get(2), None, "written free, but not listed");
    assert_eq!(section.size(), 7);
    section.insert(0, Entry::Free { generation: 9 });
    assert!(!section.lists(0));
    assert_eq!(section.get(0), None);
    let mut append = Section::append(3, 0);
    append.insert(0, Entry::Free { generation: 9 });
    append.insert(
        2,
        Entry::InUse {
            offset: 9,
            generation: 0,
        },
    );
    let mut out = Vec::new();
    append.table(&mut out, Dict::new(), 20).unwrap();
    let want = "xref\n2 1\n0000000009 00000 n \ntrailer\n<</Size 3>>\nstartxref\n20\n%%EOF\n";
    assert_eq!(String::from_utf8_lossy(&out), want);
}

/// A position before the header, which positions are counted from, is
/// refused, the section's own or an object's, and nothing is written.
#[test]
fn a_position_before_the_header_is_refused() {
    let mut out = b"%PDF-1.7\n".to_vec();
    let before = Error::BeforeHeader {
        pos: 50,
        header: 100,
    };
    let section = Section::append(3, 100);
    assert_eq!(
        section.table(&mut out, Dict::new(), 50),
        Err(before.clone())
    );
    let stream = section
        .clone()
        .stream(&mut out, 3, Dict::new(), 50, Deflate::DEFAULT);
    assert_eq!(stream, Err(before.clone()));
    let mut section = section;
    section.insert(
        2,
        Entry::InUse {
            offset: 50,
            generation: 0,
        },
    );
    assert_eq!(
        section.table(&mut out, Dict::new(), 150),
        Err(before.clone())
    );
    let stream = section.stream(&mut out, 3, Dict::new(), 150, Deflate::DEFAULT);
    assert_eq!(stream, Err(before.clone()));
    assert_eq!(out, b"%PDF-1.7\n", "nothing written");
    assert_eq!(
        before.to_string(),
        "position 50 is before the header, at 100, which positions are counted from"
    );
}

/// A section that lists a number a written file may not use, at or past
/// `NUMBERS`, is refused when it's written, before a row is made, and so
/// is a whole file's whose `/Size` is past it, and a stream numbered 0 or
/// past it: nothing is written. An update's `/Size` may be past it, as its
/// file's may, so long as the numbers it lists aren't.
#[test]
fn a_section_past_the_numbers_a_file_may_use_is_refused() {
    let entry = Entry::InUse {
        offset: 9,
        generation: 0,
    };
    let mut out = b"%PDF-1.7\n".to_vec();
    let past = |n| Err(Error::Number(n));
    for mut section in [Section::full(1), Section::append(3, 0)] {
        for n in [write::NUMBERS, write::NUMBERS + 1, u32::MAX - 1] {
            let mut listing = section.clone();
            listing.insert(n, entry);
            assert_eq!(listing.table(&mut out, Dict::new(), 20), past(n));
            let written = listing.stream(&mut out, 4, Dict::new(), 20, Deflate::DEFAULT);
            assert_eq!(written, past(n));
        }
        section.insert(2, entry);
        for n in [0, write::NUMBERS, u32::MAX] {
            let written = section.stream(&mut out, n, Dict::new(), 20, Deflate::DEFAULT);
            assert_eq!(written, past(n));
        }
    }
    let wide = Section::full(write::NUMBERS + 1);
    assert_eq!(wide.table(&mut out, Dict::new(), 20), past(write::NUMBERS));
    assert_eq!(out, b"%PDF-1.7\n", "nothing written");
    let mut wide = Section::append(u32::MAX, 0);
    wide.insert(2, entry);
    wide.table(&mut out, Dict::new(), 20).unwrap();
    assert!(holds(&out, b"/Size 4294967295"));
}

/// A container's members are numbers a written file may use, each once:
/// one numbered 0 or at or past `NUMBERS`, or a number given twice, is
/// refused. More than 65,536, more than a cross-reference stream's place
/// in it says, make none, told before anything is copied.
#[test]
fn a_container_refuses_what_a_file_can_t_list() {
    let deflate = Deflate::DEFAULT;
    let one: &[u8] = b"1";
    for n in [0, write::NUMBERS, u32::MAX] {
        let made = write::container(&[(1, one), (n, one)], deflate);
        assert_eq!(made, Err(Error::Number(n)), "{n}");
    }
    let twice = write::container(&[(5, one), (6, one), (5, one)], deflate);
    assert_eq!(twice, Err(Error::Twice(5)));
    let many: Vec<(u32, &[u8])> = (1..=65_537).map(|n| (n, one)).collect();
    assert_eq!(write::container(&many, deflate), Ok(None));
    let most = &many[..65_536];
    let made = write::container(most, deflate).unwrap().unwrap();
    assert_eq!(
        made.dict.get(b"N").and_then(Object::as_integer),
        Some(65_536)
    );
}

/// A full write's cross-reference stream and a container, deflated on
/// either backend at any level, read back by the reader inflating on
/// either: the same objects each way. Compressed, the two backends' bytes
/// differ.
#[test]
fn deflated_on_either_backend_at_any_level_each_reads_back() {
    assert_eq!(
        Deflate::DEFAULT,
        Deflate {
            backend: Backend::MinizOxide,
            level: Level::DEFAULT
        }
    );
    assert_eq!(Deflate::default(), Deflate::DEFAULT);
    let members: Vec<(u32, Object)> = (2..300)
        .map(|n| {
            (
                n,
                Object::from(dict! { "N" => n, "Name" => Object::name("Same") }),
            )
        })
        .collect();
    let numbers: Vec<u32> = members.iter().map(|&(n, _)| n).collect();
    for level in [Level::NONE, Level::DEFAULT, Level::BEST] {
        let mut files = Vec::new();
        for backend in [Backend::MinizOxide, Backend::ZlibRs] {
            let mut deflate = Deflate::DEFAULT;
            deflate.backend = backend;
            deflate.level = level;
            let stream = write::container(&as_members(&members), deflate).unwrap();
            let file = packed(300, &stream.unwrap(), &numbers, deflate);
            for flate in [Backend::MinizOxide, Backend::ZlibRs] {
                let mut options = Options::DEFAULT;
                options.flate = flate;
                let pdf = Reading::open(&file[..], &options).unwrap();
                assert!(pdf.trailer().unwritten.is_none() && pdf.faults().is_empty());
                for (num, obj) in &members {
                    let read = unplaced(pdf.get(ObjectId::new(*num, 0)).unwrap());
                    assert_eq!(read, *obj, "{level:?} on {backend:?}, read on {flate:?}");
                }
            }
            files.push(file);
        }
        if level != Level::NONE {
            assert_ne!(files[0], files[1], "{level:?}");
        }
    }
}

// Encrypted while written: the objects of a plaintext file, written through
// an `Encrypting` by pdf-objects' writer into files assembled from a
// `Section`, read back by the reader by their password.

/// What [`plaintext`] holds in a string or a stream, each once.
pub(crate) const PAGE_STRING: &[u8] = b"a page's string";
pub(crate) const FORM_STRING: &[u8] = b"a form's string";
pub(crate) const CONTENT: &[u8] = b"q /Fx Do Q BT (the page's content) Tj ET";
pub(crate) const XMP: &[u8] = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">an XMP title</x:xmpmeta>";
pub(crate) const ATTACHMENT: &[u8] = b"an attachment's data";
pub(crate) const FIELD_NAME: &[u8] = b"a signature's field";
pub(crate) const TITLE: &[u8] = b"an Info title";

/// Every string and stream [`plaintext`] holds but a signature's
/// `/Contents`.
pub(crate) const SECRETS: [&[u8]; 7] = [
    PAGE_STRING,
    FORM_STRING,
    CONTENT,
    XMP,
    ATTACHMENT,
    FIELD_NAME,
    TITLE,
];

/// A signature's `/Contents`, which is never encrypted, and how it's
/// written.
const SIGNATURE: &[u8] = &[0x30, 0x82, 0x01, 0x0a, 0xde, 0xad, 0xbe, 0xef];
pub(crate) const SIGNATURE_WRITTEN: &[u8] = b"<3082010ADEADBEEF>";
/// The same of a signature dictionary with no `/Type`, which is optional
/// (ISO 32000-2 Table 255): told by its `/ByteRange` and `/Contents`.
const UNTYPED_SIGNATURE: &[u8] = &[0x30, 0x82, 0x02, 0x0b, 0xca, 0xfe, 0xba, 0xbe];
pub(crate) const UNTYPED_SIGNATURE_WRITTEN: &[u8] = b"<3082020BCAFEBABE>";

/// The first `/ID` element the tests' encryptions are made from.
pub(crate) const ID: &[u8] = b"0123456789abcdef";

/// Where the tests' sources keep their encryption dictionary: past every
/// object a plaintext file has.
const ENCRYPT: u32 = 40;

/// A literal string.
pub(crate) fn lit(text: &[u8]) -> Object {
    Object::new(Value::String(Str::bytes(text), Some(Form::Literal)))
}

/// A file to encrypt, built here, numbered from 1 and with its trailer: a
/// page with a string in its dictionary, whose content draws a form
/// XObject with strings in its stream's dictionary; XMP metadata; an
/// embedded file with its `/Params`; a signature, and one with no `/Type`,
/// each with its `/ByteRange`; an Info title; and the `/ID` the RC4 and
/// AES-128 keys are made from.
pub(crate) fn plaintext() -> (Vec<(u32, Object)>, Dict) {
    let piece = |private: &[u8]| {
        dict! { "Editor" => dict! {
            "LastModified" => lit(b"D:20261016120000Z"),
            "Private" => lit(private),
        } }
    };
    let r = Object::reference;
    let stream = |dict: Dict, data: &[u8]| Object::from(Stream::new(dict, data.to_vec()));
    let objects = vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(4)], "Count" => 1 },
            ),
        ),
        (
            2,
            stream(
                dict! {
                    "Type" => Object::name("XObject"),
                    "Subtype" => Object::name("Form"),
                    "BBox" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(100)],
                    "PieceInfo" => piece(FORM_STRING),
                    "LastModified" => lit(b"D:20261016120000Z"),
                },
                b"0 0 100 100 re f",
            ),
        ),
        (3, stream(dict! {}, CONTENT)),
        (
            4,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => r(1),
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(612), Object::from(792)],
                "Resources" => dict! { "XObject" => dict! { "Fx" => r(2) } },
                "Contents" => r(3),
                "PieceInfo" => piece(PAGE_STRING),
                "LastModified" => lit(b"D:20261016120000Z"),
            }),
        ),
        (
            5,
            stream(
                dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") },
                XMP,
            ),
        ),
        (
            6,
            stream(
                dict! {
                    "Type" => Object::name("EmbeddedFile"),
                    "Subtype" => Object::name("text/plain"),
                    "Params" => dict! {
                        "Size" => ATTACHMENT.len() as i64,
                        "ModDate" => lit(b"D:20261016120000Z"),
                        "CheckSum" => Object::hex([0x5a; 16]),
                    },
                },
                ATTACHMENT,
            ),
        ),
        (
            7,
            Object::from(dict! {
                "Type" => Object::name("Filespec"),
                "F" => lit(b"notes.txt"),
                "EF" => dict! { "F" => r(6) },
            }),
        ),
        (
            8,
            Object::from(dict! {
                "Type" => Object::name("Sig"),
                "Filter" => Object::name("Adobe.PPKLite"),
                "SubFilter" => Object::name("adbe.pkcs7.detached"),
                "ByteRange" => vec![Object::from(0), Object::from(10), Object::from(20), Object::from(30)],
                "Contents" => Object::hex(SIGNATURE),
                "M" => lit(b"D:20261016120000Z"),
            }),
        ),
        (
            9,
            Object::from(
                dict! { "FT" => Object::name("Sig"), "T" => lit(FIELD_NAME), "V" => r(8) },
            ),
        ),
        (
            10,
            Object::from(dict! {
                "Filter" => Object::name("Adobe.PPKLite"),
                "ByteRange" => vec![Object::from(0), Object::from(10), Object::from(20), Object::from(30)],
                "Contents" => Object::hex(UNTYPED_SIGNATURE),
            }),
        ),
        (
            11,
            Object::from(dict! { "FT" => Object::name("Sig"), "V" => r(10) }),
        ),
        (
            12,
            Object::from(dict! {
                "Type" => Object::name("Catalog"),
                "Pages" => r(1),
                "Metadata" => r(5),
                "Names" => dict! { "EmbeddedFiles" => dict! {
                    "Names" => vec![lit(b"notes.txt"), r(7)],
                } },
                "AcroForm" => dict! { "Fields" => vec![r(9), r(11)] },
            }),
        ),
        (13, Object::from(dict! { "Title" => lit(TITLE) })),
    ];
    let id = Object::hex(ID);
    let trailer = dict! { "Root" => r(12), "Info" => r(13), "ID" => vec![id.clone(), id] };
    (objects, trailer)
}

/// What [`listed`] holds beside [`plaintext`]'s, a string or a stream's
/// data each once, for each row of the list of what's encrypted: a page's
/// metadata stream, which `/EncryptMetadata false` doesn't leave in the
/// clear; a string in the document's metadata stream's dictionary, which
/// it doesn't either; a stream whose own crypt filter is `/Identity`, and
/// one whose own is the file's `/StdCF`; a `/Type /Sig` dictionary without
/// a `/ByteRange`, which isn't a signature's; a dictionary shaped as an
/// encryption dictionary that the trailer doesn't name; and a dictionary
/// typed `/XRef` that isn't a stream.
pub(crate) const PAGE_XMP: &[u8] = b"<x:xmpmeta>a page's XMP</x:xmpmeta>";
pub(crate) const METADATA_STRING: &[u8] = b"a metadata dictionary's string";
pub(crate) const OWN_IDENTITY: &[u8] = b"data its own crypt filter leaves";
pub(crate) const OWN_STDCF: &[u8] = b"data its own crypt filter encrypts";
pub(crate) const UNSIGNED: &[u8] = b"a /Sig without a /ByteRange";
pub(crate) const SHAPED: &[u8] = b"an /O of no encryption";
pub(crate) const XREF_DICT: &[u8] = b"an /XRef dictionary's string";

/// [`plaintext`] with the list's other rows ([`PAGE_XMP`] and the rest),
/// as objects 14 to 19, and the page's `/Metadata`.
pub(crate) fn listed() -> (Vec<(u32, Object)>, Dict) {
    let (mut objects, trailer) = plaintext();
    let stream = |dict: Dict, data: &[u8]| Object::from(Stream::new(dict, data.to_vec()));
    let crypt = |name: &str| {
        dict! {
            "Filter" => vec![Object::name("Crypt")],
            "DecodeParms" => vec![Object::from(dict! {
                "Type" => Object::name("CryptFilterDecodeParms"),
                "Name" => Object::name(name),
            })],
        }
    };
    for (num, obj) in &mut objects {
        match num {
            4 => obj
                .as_dict_mut()
                .unwrap()
                .set("Metadata", Object::reference(14)),
            5 => (obj.as_stream_mut().unwrap().dict).set("Note", lit(METADATA_STRING)),
            _ => {}
        }
    }
    objects.extend([
        (
            14,
            stream(dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") }, PAGE_XMP),
        ),
        (15, stream(crypt("Identity"), OWN_IDENTITY)),
        (16, stream(crypt("StdCF"), OWN_STDCF)),
        (
            17,
            Object::from(dict! { "Type" => Object::name("Sig"), "Contents" => lit(UNSIGNED) }),
        ),
        (
            18,
            Object::from(dict! {
                "Filter" => Object::name("Standard"), "V" => 2, "R" => 3, "O" => lit(SHAPED), "U" => lit(b"x"), "P" => -4,
            }),
        ),
        (
            19,
            Object::from(dict! { "Type" => Object::name("XRef"), "Note" => lit(XREF_DICT) }),
        ),
    ]);
    (objects, trailer)
}

/// The test writer's settings for `kind`, user `user`, owner `owner`, with
/// [`ID`].
fn settings(kind: Kind, encrypt_metadata: bool) -> Settings<'static> {
    Settings {
        kind,
        user: b"user",
        owner: b"owner",
        p: -4,
        id: ID,
        encrypt_metadata,
    }
}

/// The encryption dictionary the test writer writes for `kind`.
fn dictionary_of(kind: Kind, encrypt_metadata: bool) -> Dict {
    write::encryption(&writer::dictionary(&settings(kind, encrypt_metadata)), None)
}

/// A file to take an encryption from: a catalog, and `dict`, its
/// encryption dictionary, as object [`ENCRYPT`], or in the trailer when
/// `direct`, with [`ID`]. Its table lists those alone, in two
/// subsections, so that it lists no number free, which a whole file or an
/// update under its RC4 or AES-128 encryption would refuse an object at.
pub(crate) fn source(dict: Dict, direct: bool) -> Vec<u8> {
    let id = Object::hex(ID);
    let mut trailer = dict! { "Root" => Object::reference(1), "ID" => vec![id.clone(), id] };
    let mut out = b"%PDF-1.7\n".to_vec();
    let one = serialize::indirect(&mut out, ObjectId::new(1, 0), &catalog()).unwrap();
    let mut rows = format!("xref\n0 2\n0000000000 65535 f \n{one:010} 00000 n \n");
    match direct {
        true => trailer.set("Encrypt", dict),
        false => {
            let at = serialize::indirect(&mut out, ObjectId::new(ENCRYPT, 0), &Object::from(dict))
                .unwrap();
            rows += &format!("{ENCRYPT} 1\n{at:010} 00000 n \n");
            trailer.set("Encrypt", Object::reference(ENCRYPT));
        }
    }
    trailer.set("Size", i64::from(ENCRYPT + 1));
    let xref = out.len();
    out.extend_from_slice(rows.as_bytes());
    out.extend_from_slice(b"trailer\n");
    serialize::write(&mut out, &Object::from(trailer)).unwrap();
    out.extend_from_slice(format!("\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

/// `file` opened by `password`.
fn opened(file: &[u8], password: &str) -> Reading<Arc<[u8]>> {
    Reading::open(
        Arc::from(file),
        &Options {
            passwords: &[Password(password)],
            ..Options::DEFAULT
        },
    )
    .unwrap()
}

/// How `file`, opened by the user's password, is encrypted.
fn encryptor_of(file: &[u8]) -> Encryptor {
    Encryptor::of(&opened(file, "user")).unwrap().unwrap()
}

/// `encryptor`, each write under it taking the test writer's derived IVs
/// (pdf-crypt's `Ivs::derived`), so that two writes of the same objects are
/// the same bytes, as the tests that compare two writes need: under the
/// operating system's, its default, every AES ciphertext written anew
/// differs.
fn derived(encryptor: Encryptor) -> Encryptor {
    encryptor.with_test_ivs(pdf_crypt::Ivs::derived)
}

/// [`methods`], each encryptor [`derived`].
fn derived_methods() -> Vec<Method> {
    (methods().into_iter())
        .map(|m| Method {
            encryptor: derived(m.encryptor),
            ..m
        })
        .collect()
}

/// An encryption the tests write under, and what it leaves in the clear.
pub(crate) struct Method {
    pub(crate) name: &'static str,
    pub(crate) encryptor: Encryptor,
    /// Whether strings are encrypted.
    pub(crate) strings: bool,
    /// Whether streams are, but for these two.
    pub(crate) streams: bool,
    /// Whether an embedded file's data is.
    pub(crate) attachment: bool,
    /// Whether the document's metadata stream's data is.
    pub(crate) metadata: bool,
    /// Whether it has crypt filters (`/V` 4 and later), so that a stream's
    /// own `/Identity` leaves it in the clear: below, a stream is encrypted
    /// as streams are, whatever its own crypt filter's name.
    pub(crate) filters: bool,
}

/// Every encryption the writer writes under: RC4-40, RC4-128, AES-128,
/// AES-256 of revisions 5 and 6 (each a source's, by the test writer's
/// dictionary), a new one of revision 6 (`Encryptor::create`, from a
/// generator seeded 8); attachments alone (AES-128 by `/EFF`, `/StmF` and
/// `/StrF` `/Identity`); streams in the clear under encrypted strings
/// (AES-128, `/StmF /Identity`); and metadata in the clear (AES-128,
/// `/EncryptMetadata false`).
pub(crate) fn methods() -> Vec<Method> {
    use chacha20::ChaCha20Rng;
    use pdf_crypt::rand_core::SeedableRng;

    let of = |dict: Dict| encryptor_of(&source(dict, false));
    let all = |name: &'static str, encryptor| Method {
        name,
        encryptor,
        strings: true,
        streams: true,
        attachment: true,
        metadata: true,
        filters: !name.starts_with("RC4"),
    };
    let mut methods: Vec<Method> = [
        ("RC4-40", Kind::Rc4By40),
        ("RC4-128", Kind::Rc4By128),
        ("AES-128", Kind::Aes128),
        ("AES-256 R5", Kind::Aes256R5),
        ("AES-256 R6", Kind::Aes256),
    ]
    .into_iter()
    .map(|(name, kind)| all(name, of(dictionary_of(kind, true))))
    .collect();
    let prepared = Password("user").prepared().unwrap();
    let mut rng = ChaCha20Rng::seed_from_u64(8);
    let created = Encryptor::create_with(&Protection::new(&prepared), &mut rng).unwrap();
    methods.push(all("AES-256 created", created));
    let mut eff = dictionary_of(Kind::Aes128, true);
    eff.set("StmF", Object::name("Identity"));
    eff.set("StrF", Object::name("Identity"));
    eff.set("EFF", Object::name("StdCF"));
    methods.push(Method {
        name: "attachments alone",
        encryptor: of(eff),
        strings: false,
        streams: false,
        attachment: true,
        metadata: false,
        filters: true,
    });
    let mut identity = dictionary_of(Kind::Aes128, true);
    identity.set("StmF", Object::name("Identity"));
    methods.push(Method {
        name: "streams in the clear",
        encryptor: of(identity),
        strings: true,
        streams: false,
        attachment: false,
        metadata: false,
        filters: true,
    });
    methods.push(Method {
        name: "metadata in the clear",
        encryptor: of(dictionary_of(Kind::Aes128, false)),
        strings: true,
        streams: true,
        attachment: true,
        metadata: false,
        filters: true,
    });
    methods
}

/// Whether `pdf` is encrypted, and opened, by RC4: its strings', or its
/// streams'.
fn rc4(pdf: &Reading<Arc<[u8]>>) -> bool {
    let rc4 = |m: &Option<pdf_crypt::Method>| matches!(m, Some(pdf_crypt::Method::Rc4));
    match pdf.encryption() {
        Encryption::Opened {
            strings, streams, ..
        } => rc4(strings) || rc4(streams),
        _ => false,
    }
}

/// `objects` written through `encryptor`'s `Encrypting` by pdf-objects'
/// writer, then its encryption dictionary, as written, at its number (past
/// every object for a new one's) or in the trailer, as it was; with
/// `trailer`'s entries, `/ID` the encryptor's first, twice ([`ID`] for a
/// new one's); and a whole section of `kind`, a stream's numbered past
/// everything.
pub(crate) fn encrypted_by(
    encryptor: &Encryptor,
    objects: &[(u32, Object)],
    trailer: &Dict,
    kind: XrefKind,
) -> Vec<u8> {
    let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
        (objects.iter())
            .find(|(n, _)| ObjectId::new(*n, 0) == id)
            .map(|(_, o)| o)
    });
    let encrypting = encryptor.encrypting(trailer, &resolve).unwrap();
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut section = Section::full(0);
    for (num, obj) in objects {
        let pos =
            serialize::indirect_with(&mut out, ObjectId::new(*num, 0), obj, &encrypting).unwrap();
        section.insert(
            *num,
            Entry::InUse {
                offset: pos,
                generation: 0,
            },
        );
    }
    let last = objects.iter().map(|(n, _)| *n).max().unwrap_or(0);
    let mut trailer = trailer.clone();
    let dict = encryptor.dictionary().clone();
    match encryptor.direct() {
        true => trailer.set("Encrypt", dict),
        false => {
            let at = encryptor.at().unwrap_or(ObjectId::new(last + 1, 0));
            let pos = serialize::indirect(&mut out, at, &Object::from(dict)).unwrap();
            let generation = at.generation;
            section.insert(
                at.number,
                Entry::InUse {
                    offset: pos,
                    generation,
                },
            );
            trailer.set("Encrypt", Object::from(at));
        }
    }
    let id = Object::hex(encryptor.first_id().unwrap_or(ID));
    trailer.set("ID", vec![id.clone(), id]);
    let pos = out.len();
    let own = section.size().max(last + 2);
    match kind {
        XrefKind::Table => section.table(&mut out, trailer, pos),
        XrefKind::Stream => section.stream(&mut out, own, trailer, pos, Deflate::DEFAULT),
    }
    .unwrap();
    out
}

/// Whether `bytes` hold `text` anywhere.
pub(crate) fn holds(bytes: &[u8], text: &[u8]) -> bool {
    bytes.windows(text.len()).any(|w| w == text)
}

/// Whether `bytes` hold `text` where a reader finds it with no key: as it
/// is ([`holds`]) or in hex, as a string written `<…>` holds it, in either
/// case of digit; in the bytes, or in a stream's data that inflates, as an
/// object stream's members do, which a search of the bytes misses.
pub(crate) fn in_clear(bytes: &[u8], text: &[u8]) -> bool {
    let hex = |digits: &[u8; 16]| -> Vec<u8> {
        (text.iter())
            .flat_map(|&b| [digits[usize::from(b >> 4)], digits[usize::from(b & 15)]])
            .collect()
    };
    let forms = [
        text.to_vec(),
        hex(b"0123456789ABCDEF"),
        hex(b"0123456789abcdef"),
    ];
    let found = |hay: &[u8]| forms.iter().any(|form| holds(hay, form));
    // A stream's data: after `stream` and its end of line, to `endstream`.
    let data = |at: usize| {
        let data = &bytes[at..];
        let data = data.strip_prefix(b"\r").unwrap_or(data);
        let data = data.strip_prefix(b"\n")?;
        let end = data.windows(9).position(|w| w == b"endstream")?;
        Some(&data[..end])
    };
    // What inflates before an error: of encrypted data, nothing.
    let inflates_to_it = |data: &[u8]| found(&fixture::inflated(data));
    found(bytes)
        || (bytes.windows(6).enumerate())
            .filter(|&(at, w)| w == b"stream" && !bytes[..at].ends_with(b"end"))
            .filter_map(|(at, _)| data(at + 6))
            .any(inflates_to_it)
}

/// `d` as the writer writes it: what two readings of one dictionary, or a
/// reading and what it was built as, have the same.
fn as_written(d: &Dict) -> Vec<u8> {
    let mut out = Vec::new();
    serialize::write(&mut out, &Object::from(d.clone())).unwrap();
    out
}

/// `d` as built, but its `/Length`, which is its data's as written.
fn without_length(d: &Dict) -> Object {
    let mut d = d.clone();
    d.remove(b"Length");
    unplaced(&Object::from(d))
}

/// Whether `back`, read, is `plain`, as built: a stream's dictionary but
/// its `/Length`.
fn same(back: &Object, plain: &Object) -> bool {
    match (back.value(), plain.value()) {
        (Value::Stream(b), Value::Stream(p)) => without_length(&b.dict) == without_length(&p.dict),
        _ => unplaced(back) == *plain,
    }
}

/// `bytes`, opened by the user's password, are `objects`, object by
/// object, lazily and whole, each stream's data handed out as it was
/// built, with nothing to tell of; the trailer's `/ID`, [`ID`] twice, as
/// written, never decrypted. Gives the reading.
pub(crate) fn assert_decrypts_to(
    objects: &[(u32, Object)],
    bytes: &[u8],
    name: &str,
) -> Reading<Arc<[u8]>> {
    let reading = assert_reads_to(objects, bytes, true, name);
    // The trailer's /ID as written, [`ID`] twice in hex, never decrypted.
    let id = reading.trailer().dict().get(b"ID").map(unplaced);
    let written = Object::from(vec![Object::hex(ID), Object::hex(ID)]);
    assert_eq!(id, Some(written), "{name}: the trailer's /ID as written");
    reading
}

/// `bytes`, opened by the user's password, which opens them where
/// they're `encrypted`, are `objects`, object by object, lazily and
/// whole, each stream's data handed out as it was built, with nothing to
/// tell of: each at generation 0, but under RC4 at the generation its
/// entry gives, each reference to it so, as a whole file writes an object
/// anew past every generation its encryptor's file used of its number.
/// Gives the reading.
pub(crate) fn assert_reads_to(
    objects: &[(u32, Object)],
    bytes: &[u8],
    encrypted: bool,
    name: &str,
) -> Reading<Arc<[u8]>> {
    let reading = opened(bytes, "user");
    assert_eq!(
        matches!(reading.encryption(), Encryption::Opened { .. }),
        encrypted,
        "{name}: {:?}",
        reading.encryption()
    );
    let whole = read::document(
        bytes,
        &read::Options {
            passwords: &[Password("user")],
            ..read::Options::DEFAULT
        },
    );
    let rc4 = rc4(&reading);
    let at = |id: ObjectId| match rc4 {
        true => (reading.entries())
            .find(|&(n, ..)| n == id.number)
            .map_or(id, |(n, generation, _)| ObjectId::new(n, generation)),
        false => id,
    };
    for (num, plain) in objects {
        let id = at(ObjectId::new(*num, 0));
        let mut plain = Cow::Borrowed(plain);
        if rc4 {
            plain.to_mut().renumber(|id| Some(at(id)));
        }
        let plain = &*plain;
        let lazy = reading.get(id).unwrap();
        let eager = whole.get(id).unwrap();
        assert!(same(lazy, plain), "{name}, lazily: {id:?}: {lazy:?}");
        assert!(same(eager, plain), "{name}, whole: {id:?}: {eager:?}");
        if let Some(s) = plain.as_stream() {
            let data = reading.data(id).unwrap();
            assert_eq!(data.as_ref(), s.data.bytes().unwrap(), "{name}: {id:?}");
        }
    }
    assert!(sound(&reading), "{name}: {:?}", reading.faults());
    assert!(whole.faults().is_empty(), "{name}: {:?}", whole.faults());
    reading
}

#[test]
fn objects_encrypt_as_the_lazy_reader_decrypts() {
    let (plain, trailer) = plaintext();
    let mut eff = dictionary_of(Kind::Aes128, true);
    eff.set("StmF", Object::name("Identity"));
    eff.set("StrF", Object::name("Identity"));
    eff.set("EFF", Object::name("StdCF"));
    let states = [
        ("RC4-128", dictionary_of(Kind::Rc4By128, true)),
        ("AES-128", dictionary_of(Kind::Aes128, true)),
        ("AES-256", dictionary_of(Kind::Aes256, true)),
        ("attachment only", eff),
    ];
    for (name, state) in states {
        let strings = name != "attachment only";
        let crypt = encryptor_of(&source(state, false));
        for kind in [XrefKind::Table, XrefKind::Stream] {
            let bytes = encrypted_by(&crypt, &plain, &trailer, kind);
            let name = format!("{name}, {kind:?}");
            if strings {
                // Every string and stream is encrypted, those in a stream's
                // dictionary too, but a signature's /Contents.
                for text in SECRETS {
                    assert!(
                        !holds(&bytes, text),
                        "{name}: {:?}",
                        String::from_utf8_lossy(text)
                    );
                }
            } else {
                // Only the attachment's data is.
                assert!(!holds(&bytes, ATTACHMENT), "{name}");
                for text in SECRETS.into_iter().filter(|&text| text != ATTACHMENT) {
                    assert!(
                        holds(&bytes, text),
                        "{name}: {:?}",
                        String::from_utf8_lossy(text)
                    );
                }
            }
            assert!(holds(&bytes, SIGNATURE_WRITTEN), "{name}");
            // Each string in its own format.
            let lazy = assert_decrypts_to(&plain, &bytes, &name);
            // Its /Encrypt as stored, /P and all, and its /ID[0].
            let back = Encryptor::of(&lazy).unwrap().unwrap();
            let dictionaries = [back.dictionary(), crypt.dictionary()].map(as_written);
            assert_eq!(dictionaries[0], dictionaries[1], "{name}");
            assert_eq!(back.first_id(), crypt.first_id(), "{name}");
        }
    }
}

/// The same objects encrypt to the same bytes, twice and on two threads,
/// under the test writer's derived IVs; under the operating system's, an
/// AES object that holds a string or a stream to another's bytes each time
/// (its strings written in whichever form fits their bytes, so not always
/// the same length), an RC4 one to the same.
#[test]
fn objects_encrypt_alike_every_time() {
    let (plain, trailer) = plaintext();
    for kind in [Kind::Rc4By128, Kind::Aes128, Kind::Aes256] {
        let os = encryptor_of(&source(dictionary_of(kind, true), false));
        let crypt = derived(os.clone());
        let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
            (plain.iter())
                .find(|(n, _)| ObjectId::new(*n, 0) == id)
                .map(|(_, o)| o)
        });
        let encrypting = crypt.encrypting(&trailer, &resolve).unwrap();
        let encrypt = |num: u32, obj: &Object| {
            let mut out = Vec::new();
            serialize::indirect_with(&mut out, ObjectId::new(num, 0), obj, &encrypting).unwrap();
            out
        };
        // Every object, twice, and on two threads.
        let once: Vec<Vec<u8>> = plain.iter().map(|(num, obj)| encrypt(*num, obj)).collect();
        let again = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..2)
                .map(|_| {
                    scope.spawn(|| {
                        let all = plain.iter().map(|(num, obj)| encrypt(*num, obj));
                        all.collect::<Vec<Vec<u8>>>()
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(again, [once.clone(), once.clone()], "{kind:?}");
        let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
            (plain.iter())
                .find(|(n, _)| ObjectId::new(*n, 0) == id)
                .map(|(_, o)| o)
        });
        let [first, second] = [(); 2].map(|()| {
            let encrypting = os.encrypting(&trailer, &resolve).unwrap();
            (plain.iter())
                .map(|(num, obj)| {
                    let mut out = Vec::new();
                    let id = ObjectId::new(*num, 0);
                    serialize::indirect_with(&mut out, id, obj, &encrypting).unwrap();
                    out
                })
                .collect::<Vec<_>>()
        });
        let mut differing = 0;
        for (((num, _), a), (b, derived)) in plain.iter().zip(&first).zip(second.iter().zip(&once))
        {
            match kind {
                Kind::Rc4By128 => assert!(a == derived && b == derived, "{kind:?}: {num}"),
                // An object with nothing encrypted is the same from either.
                _ if a == derived => assert_eq!(b, derived, "{kind:?}: {num}"),
                _ => {
                    assert!(a != b && b != derived, "{kind:?}: {num}");
                    differing += 1;
                }
            }
        }
        assert_eq!(differing > 0, kind != Kind::Rc4By128, "{kind:?}");
    }
}

/// Every AES IV a file holds, as written: the first 16 bytes of each
/// string and each stream's data, read by no password, so as ciphertext;
/// but the encryption dictionary's and a signature's `/Contents`, left in
/// the clear.
fn ivs_written(bytes: &[u8]) -> Vec<[u8; 16]> {
    fn walk(o: &Object, file: &[u8], out: &mut Vec<[u8; 16]>) {
        match o.value() {
            Value::String(Str::Bytes(b) | Str::Encrypted(b), _) if b.len() >= 32 => {
                out.push(b[..16].try_into().unwrap());
            }
            Value::Array(a) => a.iter().for_each(|o| walk(o, file, out)),
            Value::Dict(d) => (d.iter())
                .filter(|(key, _)| !(*key == b"Contents" && d.get(b"ByteRange").is_some()))
                .for_each(|(_, o)| walk(o, file, out)),
            Value::Stream(s) => {
                s.dict.iter().for_each(|(_, o)| walk(o, file, out));
                let at = s
                    .data
                    .at()
                    .filter(|at| at.stream().is_none() && at.len() >= 32);
                if let Some(at) = at {
                    out.push(file[at.start()..at.start() + 16].try_into().unwrap());
                }
            }
            _ => {}
        }
    }
    let reading = open(bytes);
    assert_eq!(reading.encryption(), &Encryption::Locked);
    let encrypt = reading.trailer().object.as_dict().unwrap().get(b"Encrypt");
    let encrypt = encrypt.and_then(Object::as_reference);
    let mut out = Vec::new();
    for id in reading
        .ids()
        .filter(|&id| Some(id) != encrypt)
        .collect::<Vec<_>>()
    {
        if let Ok(object) = reading.get(id) {
            walk(object, bytes, &mut out);
        }
    }
    out
}

/// An encryptor, a reading's and a new one alike, draws each write's IVs
/// from the operating system unless a test sets others, whatever features
/// the build has: two whole writes of one file under it share no IV, nor
/// do two strings or streams of one write, and each reads back.
#[test]
fn an_encryptor_draws_each_writes_ivs_from_the_operating_system() {
    let (plain, trailer) = plaintext();
    let prepared = Password("user").prepared().unwrap();
    let created = Encryptor::create(&Protection::new(&prepared)).unwrap();
    let of = encryptor_of(&source(dictionary_of(Kind::Aes128, true), false));
    for (name, encryptor) in [("created", &created), ("a reading's", &of)] {
        let one = whole(&plain, &trailer, XrefKind::Table, Some(encryptor));
        let two = whole(&plain, &trailer, XrefKind::Table, Some(encryptor));
        let (a, b) = (ivs_written(&one), ivs_written(&two));
        assert!(a.len() > 10, "{name}: {}", a.len());
        assert_eq!(a.len(), b.len(), "{name}");
        let mut every: Vec<[u8; 16]> = a.iter().chain(&b).copied().collect();
        every.sort_unstable();
        every.dedup();
        assert_eq!(every.len(), a.len() + b.len(), "{name}: an IV twice");
        for file in [&one, &two] {
            assert_reads_to(&plain, file, true, name);
        }
    }
}

/// Under the test writer's derived IVs, an AES string's IV is the same for
/// the same object and value, every time it's written, and another at
/// another number, or for another value; under the operating system's,
/// another every time. Either way it decrypts, as the reader decrypts, by
/// the number it's at.
#[test]
fn ivs_are_keyed_by_what_the_object_is() {
    let (plain, trailer) = plaintext();
    for kind in [Kind::Aes128, Kind::Aes256R5, Kind::Aes256] {
        let os = encryptor_of(&source(dictionary_of(kind, true), false));
        let crypt = derived(os.clone());
        let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
            (plain.iter())
                .find(|(n, _)| ObjectId::new(*n, 0) == id)
                .map(|(_, o)| o)
        });
        let encrypting = crypt.encrypting(&trailer, &resolve).unwrap();
        let iv = |id: ObjectId, value: &[u8]| encrypting.string(id, value).unwrap()[..16].to_vec();
        let first = iv(ObjectId::new(5, 0), b"a value");
        assert_eq!(iv(ObjectId::new(5, 0), b"a value"), first, "{kind:?}");
        for other in [
            iv(ObjectId::new(6, 0), b"a value"),
            iv(ObjectId::new(5, 1), b"a value"),
            iv(ObjectId::new(5, 0), b"another value"),
        ] {
            assert_ne!(other, first, "{kind:?}");
        }
        let resolve_os = pdf_objects::resolve_fn(|id: ObjectId| {
            (plain.iter())
                .find(|(n, _)| ObjectId::new(*n, 0) == id)
                .map(|(_, o)| o)
        });
        let drawn = os.encrypting(&trailer, &resolve_os).unwrap();
        let os_iv = |value: &[u8]| drawn.string(ObjectId::new(5, 0), value).unwrap()[..16].to_vec();
        assert_ne!(os_iv(b"a value"), os_iv(b"a value"), "{kind:?}");
        // Decrypted as the reader decrypts: by the number it's at.
        let mut file = b"%PDF-1.7\n".to_vec();
        let mut section = Section::full(0);
        let objects = [(
            1,
            Object::from(dict! { "Type" => Object::name("Catalog"), "V" => lit(b"a value") }),
        )];
        for (num, obj) in &objects {
            let pos = serialize::indirect_with(&mut file, ObjectId::new(*num, 0), obj, &encrypting)
                .unwrap();
            section.insert(
                *num,
                Entry::InUse {
                    offset: pos,
                    generation: 0,
                },
            );
        }
        let at = crypt.at().unwrap();
        let pos = serialize::indirect(&mut file, at, &Object::from(crypt.dictionary().clone()));
        section.insert(
            at.number,
            Entry::InUse {
                offset: pos.unwrap(),
                generation: 0,
            },
        );
        let id = Object::hex(ID);
        let trailer =
            dict! { "Root" => ObjectId::new(1, 0), "Encrypt" => at, "ID" => vec![id.clone(), id] };
        let pos = file.len();
        section.table(&mut file, trailer, pos).unwrap();
        assert_decrypts_to(&objects, &file, &format!("{kind:?}"));
    }
}

#[test]
fn xref_streams_metadata_and_the_encrypt_dict_stay_plain() {
    let (plain, trailer) = listed();
    let crypt = encryptor_of(&source(dictionary_of(Kind::Aes128, false), false));
    let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
        (plain.iter())
            .find(|(n, _)| ObjectId::new(*n, 0) == id)
            .map(|(_, o)| o)
    });
    let encrypting = crypt.encrypting(&trailer, &resolve).unwrap();
    let written = |id: ObjectId, obj: &Object| {
        let mut out = Vec::new();
        serialize::indirect_with(&mut out, id, obj, &encrypting).unwrap();
        out
    };
    let stays = |id: ObjectId, obj: &Object| {
        let mut out = Vec::new();
        serialize::indirect(&mut out, id, obj).unwrap();
        assert_eq!(written(id, obj), out, "{id:?}");
    };
    let xref = Stream::new(
        dict! {
            "Type" => Object::name("XRef"),
            "ID" => vec![lit(b"an /ID"), lit(b"an /ID")],
        },
        vec![1, 0, 0, 0],
    );
    stays(ObjectId::new(20, 0), &Object::from(xref));
    let at = crypt.at().unwrap();
    let encrypt = Object::from(crypt.dictionary().clone());
    stays(at, &encrypt);
    // A dictionary shaped as the encryption dictionary at a number that
    // isn't one is encrypted: the list tells them by number.
    assert!(
        !holds(&written(ObjectId::new(21, 0), &encrypt), b"/O ("),
        "by number"
    );
    // The document's metadata stream's data under /EncryptMetadata false,
    // but not its dictionary's strings, nor a page's metadata.
    let (metadata, xmp) = (plain.iter())
        .find(|(n, _)| *n == 5)
        .map(|(n, o)| (ObjectId::new(*n, 0), o))
        .unwrap();
    let bytes = written(metadata, xmp);
    assert!(holds(&bytes, XMP) && !in_clear(&bytes, METADATA_STRING));
    let page_xmp = &plain.iter().find(|(n, _)| *n == 14).unwrap().1;
    assert!(!in_clear(
        &written(ObjectId::new(14, 0), page_xmp),
        PAGE_XMP
    ));
    // A signature's /Contents, but not its other strings.
    let signature = &plain.iter().find(|(n, _)| *n == 8).unwrap().1;
    let bytes = written(ObjectId::new(8, 0), signature);
    assert!(holds(&bytes, SIGNATURE_WRITTEN));
    assert!(!holds(&bytes, b"D:20261016120000Z"));

    // Written, the metadata is in the clear and reads as it was, and the
    // cross-reference stream's /ID is as written.
    for kind in [XrefKind::Table, XrefKind::Stream] {
        let bytes = encrypted_by(&crypt, &plain, &trailer, kind);
        assert!(holds(&bytes, XMP), "{kind:?}");
        assert_decrypts_to(&plain, &bytes, &format!("metadata in the clear, {kind:?}"));
    }
}

/// The metadata stream the writer leaves in the clear under
/// `/EncryptMetadata false` is the one ISO's rules find, the catalog's
/// `/Metadata` followed through its chain of references (ISO 32000-2,
/// 14.3.2, 7.3.10), as the writer writes ISO's file, whatever rules the
/// file was read by.
#[test]
fn metadata_behind_a_chain_of_references_is_written_in_the_clear() {
    let (mut plain, trailer) = listed();
    // The catalog's /Metadata a reference to a reference to stream 5.
    let catalog = plain.iter_mut().find(|(n, _)| *n == 12).unwrap();
    catalog
        .1
        .as_dict_mut()
        .unwrap()
        .set("Metadata", Object::reference(30));
    plain.push((30, Object::reference(5)));
    let crypt = encryptor_of(&source(dictionary_of(Kind::Aes128, false), false));
    let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
        (plain.iter())
            .find(|(n, _)| ObjectId::new(*n, 0) == id)
            .map(|(_, o)| o)
    });
    let encrypting = crypt.encrypting(&trailer, &resolve).unwrap();
    let xmp = &plain.iter().find(|(n, _)| *n == 5).unwrap().1;
    let mut bytes = Vec::new();
    serialize::indirect_with(&mut bytes, ObjectId::new(5, 0), xmp, &encrypting).unwrap();
    assert!(holds(&bytes, XMP) && !in_clear(&bytes, METADATA_STRING));
}

/// [`in_clear`] finds a string written in hex, in either case of digit,
/// on its own or in an object stream's member, deflated; not a string
/// that differs.
#[test]
fn in_clear_finds_a_string_written_in_hex() {
    let file = |form, case: fn(&mut Vec<u8>)| {
        let mut member = Vec::new();
        let value = Object::new(Value::String(Str::bytes(b"Ann Lee"), Some(form)));
        serialize::write(&mut member, &Object::from(dict! { "V" => value })).unwrap();
        case(&mut member);
        let container = write::container(&[(1, member.clone())], Deflate::DEFAULT).unwrap();
        let mut packed = Vec::new();
        serialize::indirect(
            &mut packed,
            ObjectId::new(2, 0),
            &Object::from(container.unwrap()),
        )
        .unwrap();
        [member, packed]
    };
    let [plain, packed] = file(Form::Hex, |_| {});
    assert!(holds(&plain, b"<416E6E204C6565>"));
    assert!(!holds(&packed, b"416E6E204C6565"));
    let [lower, lower_packed] = file(Form::Hex, |m| m.make_ascii_lowercase());
    for bytes in [plain, packed, lower, lower_packed] {
        assert!(in_clear(&bytes, b"Ann Lee"));
        assert!(!in_clear(&bytes, b"Ann Lea"));
    }
    let [literal, packed] = file(Form::Literal, |_| {});
    assert!(in_clear(&literal, b"Ann Lee") && in_clear(&packed, b"Ann Lee"));
}

/// Under every method, a file's objects written through its `Encrypting`,
/// with a table and with a stream, read back by its password as they were
/// built, and nothing the method encrypts is in the clear, as it is, in hex
/// or inflated, while what it leaves in the clear is as written: a row of
/// the list of what's encrypted each, both ways. In the clear: a
/// signature's `/Contents`, typed or not; the cross-reference stream's
/// strings, as the trailer's, never encrypted; the encryption dictionary,
/// as stored, which reads back as its encryption; a stream whose own crypt
/// filter is `/Identity`, from `/V` 4, below which there are no crypt
/// filters; and under `/EncryptMetadata false`, the
/// document's metadata stream's data, not its dictionary's strings or a
/// page's metadata. Encrypted where strings are: a `/Type /Sig` without
/// `/ByteRange`, a dictionary shaped as an encryption dictionary, and one
/// typed `/XRef` that isn't a stream. A stream whose own crypt filter is
/// the file's encrypted by it, its streams encrypted or not.
#[test]
fn each_method_writes_what_the_reader_decrypts_and_nothing_else_in_the_clear() {
    let (plain, trailer) = listed();
    for method in methods() {
        let crypt = &method.encryptor;
        for kind in [XrefKind::Table, XrefKind::Stream] {
            let name = format!("{}, {kind:?}", method.name);
            let bytes = encrypted_by(crypt, &plain, &trailer, kind);
            let strings = [
                PAGE_STRING,
                FORM_STRING,
                FIELD_NAME,
                TITLE,
                METADATA_STRING,
                UNSIGNED,
                SHAPED,
                XREF_DICT,
            ];
            let mut rows: Vec<(&[u8], bool)> = strings.map(|s| (s, method.strings)).to_vec();
            rows.extend([
                (CONTENT, method.streams),
                (PAGE_XMP, method.streams),
                (XMP, method.metadata),
                (ATTACHMENT, method.attachment),
                (OWN_STDCF, true),
                (OWN_IDENTITY, !method.filters),
                (SIGNATURE, false),
                (UNTYPED_SIGNATURE, false),
            ]);
            for (text, encrypted) in rows {
                let text_said = String::from_utf8_lossy(text);
                assert_eq!(in_clear(&bytes, text), !encrypted, "{name}: {text_said:?}");
            }
            assert!(holds(&bytes, SIGNATURE_WRITTEN), "{name}");
            assert!(holds(&bytes, UNTYPED_SIGNATURE_WRITTEN), "{name}");
            let reading = assert_decrypts_to(&plain, &bytes, &name);
            assert_eq!(reading.facts().newest.map(|(_, k)| k), Some(kind), "{name}");
            // Its /Encrypt as stored, where it was, and its /ID[0].
            let back = Encryptor::of(&reading).unwrap().unwrap();
            let dictionaries = [back.dictionary(), crypt.dictionary()].map(as_written);
            assert_eq!(dictionaries[0], dictionaries[1], "{name}");
            assert_eq!(
                back.first_id(),
                Some(crypt.first_id().unwrap_or(ID)),
                "{name}"
            );
            let last = (plain.len() + 1) as u32;
            assert_eq!(
                back.at(),
                Some(crypt.at().unwrap_or(ObjectId::new(last, 0))),
                "{name}"
            );
            assert_eq!(back.packs(), crypt.packs(), "{name}");
        }
    }
}

/// An object stream is encrypted whole, as a stream, under the methods
/// that pack, its members' strings with it, and its members read back
/// from it; none where streams are left in the clear and strings aren't.
#[test]
fn a_container_is_encrypted_whole_where_the_method_packs() {
    let members: Vec<(u32, Object)> = (2..6)
        .map(|n| (n, Object::from(dict! { "N" => n, "S" => lit(PAGE_STRING) })))
        .collect();
    for method in methods() {
        let packs = method.encryptor.packs();
        assert_eq!(packs, method.streams || !method.strings, "{}", method.name);
        if !packs {
            continue;
        }
        let trailer = dict! { "Root" => ObjectId::new(1, 0) };
        let objects = [(1, catalog())];
        let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
            (objects.iter())
                .find(|(n, _)| ObjectId::new(*n, 0) == id)
                .map(|(_, o)| o)
        });
        let encrypting = method.encryptor.encrypting(&trailer, &resolve).unwrap();
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut section = Section::full(0);
        let container = container(&members);
        for (num, obj) in [(1, catalog()), (9, container)] {
            let pos = serialize::indirect_with(&mut out, ObjectId::new(num, 0), &obj, &encrypting)
                .unwrap();
            section.insert(
                num,
                Entry::InUse {
                    offset: pos,
                    generation: 0,
                },
            );
        }
        for (index, (num, _)) in (0..).zip(&members) {
            section.insert(*num, Entry::Compressed { stream: 9, index });
        }
        let mut trailer = trailer.clone();
        let at = method.encryptor.at().unwrap_or(ObjectId::new(20, 0));
        let dict = Object::from(method.encryptor.dictionary().clone());
        let pos = serialize::indirect(&mut out, at, &dict).unwrap();
        section.insert(
            at.number,
            Entry::InUse {
                offset: pos,
                generation: 0,
            },
        );
        trailer.set("Encrypt", Object::from(at));
        let id = Object::hex(method.encryptor.first_id().unwrap_or(ID));
        trailer.set("ID", vec![id.clone(), id]);
        let pos = out.len();
        let own = section.size();
        section
            .stream(&mut out, own, trailer, pos, Deflate::DEFAULT)
            .unwrap();
        assert_eq!(
            in_clear(&out, PAGE_STRING),
            !method.streams,
            "{}",
            method.name
        );
        let reading = opened(&out, "user");
        for (num, obj) in &members {
            assert_eq!(
                value(&reading, ObjectId::new(*num, 0)),
                *obj,
                "{}",
                method.name
            );
        }
        assert!(sound(&reading), "{}: {:?}", method.name, reading.faults());
    }
}

/// `Encryptor::of` gives none for a file that isn't encrypted, and refuses
/// one no password opened, whether its strings and streams are encrypted
/// or not, and one whose security handler the reader can't open, each
/// saying why.
#[test]
fn an_encryptor_isnt_had_of_a_locked_plain_or_unsupported_reading() {
    let plain = fixture::file(
        "1.7",
        &[(1, Body::from(dict! { "Type" => Object::name("Catalog") }))],
        dict! { "Root" => ObjectId::new(1, 0) },
        Xref::Table,
    );
    assert!(Encryptor::of(&opened(&plain, "user")).unwrap().is_none());
    let locked = opened(&source(dictionary_of(Kind::Aes128, true), false), "wrong");
    assert_eq!(*locked.encryption(), Encryption::Locked);
    assert_eq!(Encryptor::of(&locked).unwrap_err(), Error::Locked);
    let mut identity = dictionary_of(Kind::Aes128, true);
    identity.set("StmF", Object::name("Identity"));
    identity.set("StrF", Object::name("Identity"));
    let plain_only = opened(&source(identity, false), "wrong");
    assert_eq!(*plain_only.encryption(), Encryption::Plain);
    assert_eq!(Encryptor::of(&plain_only).unwrap_err(), Error::Locked);
    let mut other = dictionary_of(Kind::Aes128, true);
    other.set("Filter", Object::name("Nonesuch"));
    let unsupported = opened(&source(other, false), "user");
    let Encryption::Unsupported(why) = unsupported.encryption().clone() else {
        panic!("{:?}", unsupported.encryption());
    };
    assert_eq!(
        Encryptor::of(&unsupported).unwrap_err(),
        Error::Unsupported(why.clone())
    );
    assert_eq!(
        Error::Locked.to_string(),
        "it's encrypted, and no password opened it, so there's no key to encrypt by"
    );
    assert_eq!(
        chain(&Error::Unsupported(why.clone())).to_string(),
        format!("it's encrypted by a security handler the reader can't open: {why}")
    );
}

/// An encryption dictionary in the trailer, which the reader opens, is the
/// encryptor's as it was, with no number; written so, direct in the
/// trailer, a file reads back by its password, with a table and with a
/// stream.
#[test]
fn a_direct_encryption_dictionary_is_its_own_with_no_number() {
    let (plain, trailer) = plaintext();
    for kind in [Kind::Rc4By128, Kind::Aes128, Kind::Aes256] {
        let dict = dictionary_of(kind, true);
        let crypt = encryptor_of(&source(dict.clone(), true));
        assert!(crypt.direct(), "{kind:?}");
        assert_eq!(crypt.at(), None, "{kind:?}");
        assert_eq!(
            as_written(crypt.dictionary()),
            as_written(&dict),
            "{kind:?}"
        );
        assert_eq!(crypt.first_id(), Some(ID), "{kind:?}");
        for xref in [XrefKind::Table, XrefKind::Stream] {
            let name = format!("{kind:?}, {xref:?}");
            let bytes = encrypted_by(&crypt, &plain, &trailer, xref);
            for text in SECRETS {
                assert!(!in_clear(&bytes, text), "{name}");
            }
            let reading = assert_decrypts_to(&plain, &bytes, &name);
            let back = Encryptor::of(&reading).unwrap().unwrap();
            assert!(back.direct() && back.at().is_none(), "{name}");
            assert_eq!(as_written(back.dictionary()), as_written(&dict), "{name}");
        }
    }
}

/// What can't be encrypted is refused, and nothing written: a stream whose
/// own crypt filter names one the dictionary hasn't; an embedded file's
/// data where `/EFF` isn't a name; and, asked of the encryptor alone, a
/// stream an encryption dictionary refers to. A new file's encryption
/// refuses a password that isn't prepared.
#[test]
fn what_cant_be_encrypted_is_refused_and_nothing_written() {
    let crypt = encryptor_of(&source(dictionary_of(Kind::Aes128, true), false));
    let trailer = dict! { "Root" => ObjectId::new(1, 0) };
    let resolve = pdf_objects::resolve_fn(|_: ObjectId| None);
    let encrypting = crypt.encrypting(&trailer, &resolve).unwrap();
    let unknown = dict! {
        "Filter" => Object::name("Crypt"),
        "DecodeParms" => dict! { "Name" => Object::name("Nonesuch") },
    };
    let mut out = b"%PDF-1.7\n".to_vec();
    let refused = serialize::indirect_stream_with(
        &mut out,
        ObjectId::new(3, 0),
        &unknown,
        b"data",
        &encrypting,
    );
    let fault = Fault::Method {
        name: b"Nonesuch".to_vec(),
    };
    let why = Unencryptable::Fault(fault);
    assert_eq!(
        refused,
        Err(Refused::Encrypt {
            id: ObjectId::new(3, 0),
            why: why.clone()
        })
    );
    assert_eq!(out, b"%PDF-1.7\n", "nothing written");
    let error = Error::from(refused.unwrap_err());
    assert_eq!(
        error,
        Error::Encrypt {
            id: ObjectId::new(3, 0),
            why
        }
    );
    assert_eq!(
        chain(&error).to_string(),
        "object 3 0 can't be encrypted: its crypt filter's method or name, /Nonesuch, isn't one"
    );
    // /EFF that isn't a name.
    let mut unsaid = dictionary_of(Kind::Aes128, true);
    unsaid.set("EFF", 5);
    let crypt = encryptor_of(&source(unsaid, false));
    let encrypting = crypt.encrypting(&trailer, &resolve).unwrap();
    let embedded = Object::from(Stream::new(
        dict! { "Type" => Object::name("EmbeddedFile") },
        b"data".to_vec(),
    ));
    let refused = serialize::indirect_with(&mut out, ObjectId::new(3, 0), &embedded, &encrypting);
    let why = Unencryptable::Unsaid;
    assert_eq!(
        refused,
        Err(Refused::Encrypt {
            id: ObjectId::new(3, 0),
            why: why.clone()
        })
    );
    assert_eq!(out, b"%PDF-1.7\n", "nothing written");
    assert_eq!(
        chain(&Error::Encrypt {
            id: ObjectId::new(3, 0),
            why
        })
        .to_string(),
        "object 3 0 can't be encrypted: it's an embedded file's data, and the encryption \
         dictionary's /EFF, which says how that's encrypted, isn't a name"
    );
    // A stream an encryption dictionary refers to, which the writer leaves
    // whole in the clear, as the reader does.
    let at = ObjectId::new(ENCRYPT, 0);
    assert!(encrypting.clear(at, Some(&dict! {}), true));
    let asked = encrypting.stream(at, &dict! {}, b"data");
    assert_eq!(asked, Err(Unencryptable::Dictionary));
    // A password not prepared; none; and permissions withheld under one
    // password, which the owner's being the user's would lift.
    let mut rng = chacha20::ChaCha20Rng::seed_from_u64(8);
    let unprepared = pdf_crypt::Encoded::verbatim(b"user");
    let refused = Encryptor::create_with(&Protection::new(&unprepared), &mut rng);
    let unprepared = pdf_crypt::Unusable::Unprepared(pdf_crypt::Encoding::Verbatim);
    assert_eq!(refused.err(), Some(unprepared));
    let refused = Encryptor::create_with(&Protection::DEFAULT, &mut rng);
    assert_eq!(refused.err(), Some(pdf_crypt::Unusable::NoPassword));
    let prepared = Password("user").prepared().unwrap();
    let mut one = Protection::new(&prepared);
    one.permissions = pdf_crypt::Permissions::NONE;
    let refused = Encryptor::create_with(&one, &mut rng);
    assert_eq!(refused.err(), Some(pdf_crypt::Unusable::Shared));
}

// Whole files and updates (`write::full`, `document`, `update`), read
// back by the reader, by their password, and against what each refuses.

/// Both kinds of section.
const KINDS: [XrefKind; 2] = [XrefKind::Table, XrefKind::Stream];

/// `objects`, each at its number, generation 0, as a write's bodies.
fn bodies(objects: &[(u32, Object)]) -> Vec<(ObjectId, write::Body<'_>)> {
    (objects.iter())
        .map(|(n, o)| (ObjectId::new(*n, 0), write::Body::from(o)))
        .collect()
}

/// A write's options: a section of `kind`, packed by `pack` when given.
fn options(kind: XrefKind, pack: Option<write::Pack<'_>>) -> write::Options<'_> {
    let mut options = write::Options::DEFAULT;
    options.kind = kind;
    options.pack = pack;
    options
}

/// `objects` written whole under `trailer`, a section of `kind`,
/// unpacked, encrypted by `encryptor` when given, its encryption
/// dictionary past every object.
fn whole(
    objects: &[(u32, Object)],
    trailer: &Dict,
    kind: XrefKind,
    encryptor: Option<&Encryptor>,
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut options = options(kind, None);
    options.encrypt_at = Some(past(objects));
    write::full(
        &mut out,
        bodies(objects),
        trailer,
        encryptor,
        None,
        &options,
    )
    .unwrap();
    out
}

/// The number past every one of `objects`'.
fn past(objects: &[(u32, Object)]) -> ObjectId {
    ObjectId::new(objects.iter().map(|(n, _)| n + 1).max().unwrap_or(1), 0)
}

/// `objects` written whole under `trailer` with a cross-reference stream,
/// packed, grouped by `groups` when given, else by number, encrypted by
/// `encryptor` when given, its encryption dictionary past every object.
fn whole_packed(
    objects: &[(u32, Object)],
    trailer: &Dict,
    encryptor: Option<&Encryptor>,
    groups: Option<&write::Groups<'_>>,
) -> Vec<u8> {
    let mut pack = write::Pack::DEFAULT;
    pack.groups = groups;
    let mut out = Vec::new();
    let mut options = options(XrefKind::Stream, Some(pack));
    options.encrypt_at = Some(past(objects));
    write::full(
        &mut out,
        bodies(objects),
        trailer,
        encryptor,
        None,
        &options,
    )
    .unwrap();
    out
}

/// `bytes` read back, by the user's password where they're `encrypted`.
fn read_back(bytes: &[u8], encrypted: bool) -> Reading<Arc<[u8]>> {
    match encrypted {
        true => opened(bytes, "user"),
        false => open(bytes),
    }
}

/// [`plaintext`]'s page.
const PAGE: ObjectId = ObjectId::new(4, 0);

/// `source`, opened by `password`, read whole, its page turned (its
/// `/Rotate` 90), and written whole under its own encryption, a section
/// of `kind`, packed when it's a stream, its streams' data read from the
/// reading.
fn rewrite(source: &[u8], password: &str, kind: XrefKind) -> Vec<u8> {
    let reading = opened(source, password);
    let mut doc = reading.to_document().unwrap();
    doc.get_dict_mut(PAGE).unwrap().set("Rotate", 90);
    let encryptor = Encryptor::of(&reading).unwrap();
    let pack = (kind == XrefKind::Stream).then_some(write::Pack::DEFAULT);
    let mut out = Vec::new();
    let options = options(kind, pack);
    write::document(&mut out, &doc, encryptor.as_ref(), Some(&reading), &options).unwrap();
    out
}

/// What `path`, key by key, reaches from `from` in `pdf`, each reference
/// followed: the last object a reference named, and what it reached.
fn reached(pdf: &Reading<Arc<[u8]>>, from: &Object, path: &[&[u8]]) -> (Option<ObjectId>, Object) {
    let follow = |o: &Object, id: Option<ObjectId>| match o.as_reference() {
        Some(at) => (Some(at), pdf.get(at).unwrap().clone()),
        None => (id, o.clone()),
    };
    let (mut id, mut obj) = follow(from, None);
    for key in path {
        let next = obj.as_dict().unwrap().get(key).unwrap().clone();
        (id, obj) = follow(&next, id);
    }
    (id, obj)
}

/// A rewrite of [`plaintext`], turned: its page's `/Rotate`, and what it
/// holds where [`plaintext`] put it: the Info title, the page's private
/// data, the XMP and the attachment's data.
fn rewritten(pdf: &Reading<Arc<[u8]>>) -> (i64, [Vec<u8>; 4]) {
    let trailer = Object::from(pdf.trailer().dict().clone());
    let (_, catalog) = reached(pdf, &trailer, &[b"Root"]);
    let (_, kids) = reached(pdf, &catalog, &[b"Pages", b"Kids"]);
    let page = kids.as_array().unwrap()[0].clone();
    let (_, files) = reached(pdf, &catalog, &[b"Names", b"EmbeddedFiles", b"Names"]);
    let text = |(_, o): (Option<ObjectId>, Object)| o.as_bytes().unwrap().to_vec();
    let data = |(id, _): (Option<ObjectId>, Object)| pdf.data(id.unwrap()).unwrap().into_owned();
    let held = [
        text(reached(pdf, &trailer, &[b"Info", b"Title"])),
        text(reached(pdf, &page, &[b"PieceInfo", b"Editor", b"Private"])),
        data(reached(pdf, &catalog, &[b"Metadata"])),
        data(reached(pdf, &files.as_array().unwrap()[1], &[b"EF", b"F"])),
    ];
    let (_, rotate) = reached(pdf, &page, &[b"Rotate"]);
    (rotate.as_integer().unwrap(), held)
}

/// What [`rewritten`] gives of every rewrite of [`plaintext`].
fn as_turned() -> (i64, [Vec<u8>; 4]) {
    (
        90,
        [TITLE, PAGE_STRING, XMP, ATTACHMENT].map(<[u8]>::to_vec),
    )
}

/// `pdf`'s object streams, by number.
fn object_streams_of(pdf: &Reading<Arc<[u8]>>) -> Vec<ObjectId> {
    let ids: Vec<ObjectId> = pdf.ids().collect();
    (ids.into_iter())
        .filter(|&id| {
            pdf.get(id)
                .is_ok_and(|o| o.as_stream().is_some_and(|s| s.dict.has_type(b"ObjStm")))
        })
        .collect()
}

/// The methods the tests encrypt a source by: RC4-40, RC4-128, AES-128,
/// and AES-256 of revisions 5 and 6.
fn standard(methods: &[Method]) -> impl Iterator<Item = &Method> {
    let names = ["RC4-40", "RC4-128", "AES-128", "AES-256 R5", "AES-256 R6"];
    methods.iter().filter(move |m| names.contains(&m.name))
}

/// `bytes` with their trailer's `/ID` cut to its first string, as some
/// writers write it, where it's [`ID`] twice in hex: RC4's and AES-128's
/// keys are made from that string all the same. Nothing before the
/// trailer moves, so the sections still say where each object is.
fn one_id(bytes: &[u8]) -> Vec<u8> {
    let hex: String = ID.iter().map(|b| format!("{b:02X}")).collect();
    let two = format!("/ID[<{hex}><{hex}>]");
    let one = format!("/ID[<{hex}>]");
    let at = (bytes.windows(two.len()).rposition(|w| w == two.as_bytes())).unwrap();
    [&bytes[..at], one.as_bytes(), &bytes[at + two.len()..]].concat()
}

/// [`plaintext`] encrypted by each of [`standard`]'s sources, with its
/// `/ID` of two strings and of one, a section of each kind: each with its
/// name, its kind and its method.
fn sources(methods: &[Method]) -> Vec<(String, XrefKind, &Method, Vec<u8>)> {
    let (plain, trailer) = plaintext();
    let mut sources = Vec::new();
    for method in standard(methods) {
        for kind in KINDS {
            let two = encrypted_by(&method.encryptor, &plain, &trailer, kind);
            let one = one_id(&two);
            for (ids, bytes) in [("/ID of two", two), ("/ID of one", one)] {
                let name = format!("{}, {kind:?}, {ids}", method.name);
                sources.push((name, kind, method, bytes));
            }
        }
    }
    sources
}

/// A whole write writes the same bytes every time, twice and on two
/// threads, plain and under RC4, AES-128 and AES-256, under the test
/// writer's derived IVs; under the operating system's, an AES file's bytes
/// another's each time, an RC4 file's the same, each read back soundly.
#[test]
fn full_writes_are_deterministic() {
    let (plain, trailer) = plaintext();
    for method in
        (methods().iter()).filter(|m| ["RC4-128", "AES-128", "AES-256 R6"].contains(&m.name))
    {
        for kind in KINDS {
            let write = || whole(&plain, &trailer, kind, Some(&method.encryptor));
            let (one, two) = (write(), write());
            let name = format!("{kind:?}, {}, from the operating system", method.name);
            assert_eq!(one == two, method.name == "RC4-128", "{name}");
            for file in [&one, &two] {
                let pdf = read_back(file, true);
                assert!(sound(&pdf), "{name}: {:?}", pdf.faults());
            }
        }
    }
    let methods = derived_methods();
    let encryptors = (methods.iter())
        .filter(|m| ["RC4-128", "AES-128", "AES-256 R6"].contains(&m.name))
        .map(|m| Some(&m.encryptor));
    for encryptor in std::iter::once(None).chain(encryptors) {
        for kind in KINDS {
            let name = format!("{kind:?}, encrypted: {}", encryptor.is_some());
            let write = || whole(&plain, &trailer, kind, encryptor);
            let once = write();
            let again = std::thread::scope(|scope| {
                let threads: Vec<_> = (0..2).map(|_| scope.spawn(write)).collect();
                (threads.into_iter())
                    .map(|t| t.join().unwrap())
                    .collect::<Vec<_>>()
            });
            assert_eq!(again, [once.clone(), once.clone()], "{name}");
            let pdf = read_back(&once, encryptor.is_some());
            assert!(sound(&pdf), "{name}: {:?}", pdf.faults());
            assert_eq!(newest(&pdf).1, kind, "{name}");
        }
    }
}

/// [`plaintext`]'s page apart, in an object stream of its own, then the
/// rest by number, [`write::MEMBERS`] each: as a grouping by the pages
/// that use each object puts page 1's first.
fn page_apart(page: u32) -> impl Fn(&[u32]) -> Vec<Vec<u32>> + Sync {
    move |numbers: &[u32]| {
        let rest: Vec<u32> = numbers.iter().copied().filter(|&n| n != page).collect();
        let mut groups = vec![vec![page]];
        groups.extend(rest.chunks(write::MEMBERS).map(<[u32]>::to_vec));
        groups
    }
}

/// A packed write lists what it packs as its object stream and its place
/// there (7.5.8.3's type 2), and the reader reads every object back as it
/// was, lazily and whole. A stream, an object of generation 1 and a
/// signature dictionary as `packable` tells one (typed, untyped, and a
/// field merged with its `/FT /Sig`) stay where they are, listed by their
/// offsets, and the page has an object stream of its own, first, as the
/// caller's groups say.
#[test]
fn type_2_entries_read_back_lazily_and_eagerly() {
    let (plain, trailer) = plaintext();
    let older = ObjectId::new(14, 1);
    let generation = Object::from(dict! { "Generation" => 1 });
    let mut given = bodies(&plain);
    given.push((older, write::Body::from(&generation)));
    let groups = page_apart(PAGE.number);
    let mut pack = write::Pack::DEFAULT;
    pack.groups = Some(&groups);
    let mut bytes = Vec::new();
    let options = options(XrefKind::Stream, Some(pack));
    write::full(&mut bytes, given, &trailer, None, None, &options).unwrap();
    let pdf = open(&bytes);
    assert!(sound(&pdf), "{:?}", pdf.faults());
    assert_eq!(newest(&pdf).1, XrefKind::Stream);
    let xref = pdf.facts().max_stream.unwrap();
    let (index, _, got) = rows(&pdf, ObjectId::new(xref, 0));
    assert_eq!(index, [0, i64::from(xref) + 1]);
    let eager = read::document(&bytes, &read::Options::DEFAULT);
    let mut stayed = std::collections::BTreeSet::new();
    let mut containers: std::collections::BTreeMap<u64, Vec<(u64, ObjectId)>> =
        std::collections::BTreeMap::new();
    let all = plain
        .iter()
        .map(|(n, o)| (ObjectId::new(*n, 0), o))
        .chain([(older, &generation)]);
    for (id, obj) in all.clone() {
        assert!(same(pdf.get(id).unwrap(), obj), "{id:?}");
        assert!(same(eager.get(id).unwrap(), obj), "whole: {id:?}");
        match got[id.number as usize] {
            [1, _, generation] => {
                assert_eq!(generation, u64::from(id.generation), "{id:?}");
                stayed.insert(id);
            }
            [2, container, index] => containers.entry(container).or_default().push((index, id)),
            row => panic!("{id:?}: {row:?}"),
        }
    }
    let streams = all.clone().filter(|(_, obj)| obj.as_stream().is_some());
    let signatures = all.filter(|(_, obj)| {
        matches!(obj.value(), Value::Dict(_))
            && obj.as_dict().is_some_and(|d| {
                let field = d.get(b"FT").and_then(Object::as_name) == Some(b"Sig");
                d.has_type(b"Sig") || d.has(b"ByteRange") || field
            })
    });
    let want: std::collections::BTreeSet<ObjectId> = (streams.chain(signatures).map(|(id, _)| id))
        .chain([older])
        .collect();
    assert_eq!(want.len(), 9);
    assert_eq!(stayed, want);
    // Two object streams: the page's, and the rest's.
    assert_eq!(containers.len(), 2);
    for (&container, members) in &containers {
        assert_eq!(got[container as usize][0], 1, "{container}");
        let stream = pdf
            .get(ObjectId::new(container as u32, 0))
            .unwrap()
            .as_stream()
            .unwrap();
        assert!(stream.dict.has_type(b"ObjStm"), "{container}");
        let n = stream.dict.get(b"N").unwrap().as_integer().unwrap();
        assert_eq!(n, members.len() as i64, "{container}");
        let places: Vec<u64> = members.iter().map(|&(index, _)| index).collect();
        assert_eq!(places, (0..n as u64).collect::<Vec<_>>(), "{container}");
    }
    let first = *containers.keys().next().unwrap();
    assert_eq!(
        got[PAGE.number as usize],
        [2, first, 0],
        "the page's is first"
    );
}

/// [`plaintext`] with `count` more objects, from 14, each a dictionary
/// with a string, its page naming the first quarter.
fn with_many(count: u32) -> (Vec<(u32, Object)>, Dict) {
    let (mut plain, trailer) = plaintext();
    let many: Vec<Object> = (14..14 + count).map(Object::reference).collect();
    for (n, obj) in &mut plain {
        if ObjectId::new(*n, 0) == PAGE {
            let quarter = many[..count as usize / 4].to_vec();
            obj.as_dict_mut().unwrap().set("Many", quarter);
        }
    }
    for n in 14..14 + count {
        let text = lit(format!("object {n}").as_bytes());
        plain.push((n, Object::from(dict! { "N" => n, "Text" => text })));
    }
    (plain, trailer)
}

/// A packed write writes the same bytes every time: twice and on two
/// threads, plain and under every method that packs, with eleven object
/// streams to build on a thread per core, under the test writer's derived
/// IVs; under the operating system's, another's bytes each time where AES
/// takes an IV, each read back soundly.
#[test]
fn packed_writes_are_deterministic() {
    let (plain, trailer) = with_many(1000);
    for method in methods().iter().filter(|m| m.encryptor.packs()) {
        let write = || whole_packed(&plain, &trailer, Some(&method.encryptor), None);
        let (one, two) = (write(), write());
        // RC4 takes no IV: its files are the same.
        let aes = !method.name.starts_with("RC4");
        assert_eq!(one != two, aes, "{}", method.name);
        for file in [&one, &two] {
            let pdf = read_back(file, true);
            assert!(sound(&pdf), "{}: {:?}", method.name, pdf.faults());
        }
    }
    let methods = derived_methods();
    let packing =
        (methods.iter().filter(|m| m.encryptor.packs())).map(|m| (m.name, Some(&m.encryptor)));
    for (name, encryptor) in std::iter::once(("plain", None)).chain(packing) {
        let write = || whole_packed(&plain, &trailer, encryptor, None);
        let once = write();
        let again = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..2).map(|_| scope.spawn(write)).collect();
            (threads.into_iter())
                .map(|t| t.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(again, [once.clone(), once.clone()], "{name}");
        let containers = once.windows(12).filter(|w| w == b"/Type/ObjStm").count();
        assert_eq!(containers, 11, "{name}");
        let pdf = read_back(&once, encryptor.is_some());
        assert!(sound(&pdf), "{name}: {:?}", pdf.faults());
        assert_eq!(object_streams_of(&pdf).len(), 11, "{name}");
    }
}

/// Object streams build the same on one thread as on eight, plain and
/// under every method that packs, under the test writer's derived IVs:
/// forty of them, on eight threads in eight runs of five. Stopped, neither
/// builds.
#[test]
fn containers_build_alike_on_one_thread_and_on_eight() {
    let objects: Vec<(ObjectId, Object)> = (1..=4000)
        .map(|n| {
            let text = lit(format!("object {n}").as_bytes());
            (
                ObjectId::new(n, 0),
                Object::from(dict! { "N" => n, "Text" => text }),
            )
        })
        .collect();
    let groups: Vec<(u32, Vec<(ObjectId, super::copy::Member<'_>)>)> = (5000..)
        .zip(objects.chunks(100))
        .map(|(n, part)| (n, part.iter().map(|(id, o)| (*id, o.into())).collect()))
        .collect();
    let trailer = dict! { "Root" => ObjectId::new(1, 0) };
    // The catalog given, which says which stream is the metadata where
    // `/EncryptMetadata false` leaves it in the clear.
    let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
        (objects.iter()).find(|(at, _)| *at == id).map(|(_, o)| o)
    });
    let methods = derived_methods();
    let encrypting: Vec<(&str, Option<write::Encrypting<'_>>)> = std::iter::once(("plain", None))
        .chain((methods.iter().filter(|m| m.encryptor.packs())).map(|m| {
            (
                m.name,
                Some(m.encryptor.encrypting(&trailer, &resolve).unwrap()),
            )
        }))
        .collect();
    for (name, encrypting) in &encrypting {
        let built = |threads, stop| {
            super::full::containers(
                &groups,
                None,
                encrypting.as_ref(),
                super::Numbering::NONE,
                Deflate::DEFAULT,
                threads,
                stop,
            )
        };
        let one = built(1, None).unwrap();
        assert_eq!(built(8, None).unwrap(), one, "{name}");
        assert_eq!(one.len(), 40, "{name}");
        for ((n, _), container) in groups.iter().zip(&one) {
            let container = container.as_ref().unwrap();
            assert!(
                container.starts_with(format!("{n} 0 obj\n").as_bytes()),
                "{name}: {n}"
            );
            assert!(holds(container, b"/Type/ObjStm/N 100"), "{name}: {n}");
        }
        let stop = std::sync::atomic::AtomicBool::new(true);
        for threads in [1, 8] {
            assert_eq!(built(threads, Some(&stop)), Err(Error::Stopped), "{name}");
        }
    }
}

/// Whether `method` encrypts `text`, one of [`plaintext`]'s.
fn encrypts(method: &Method, text: &[u8]) -> bool {
    match text {
        _ if text == CONTENT => method.streams,
        _ if text == XMP => method.metadata,
        _ if text == ATTACHMENT => method.attachment,
        _ => method.strings,
    }
}

/// A packed write under each method that packs encrypts each object
/// stream once, as a stream under its own number, and its members'
/// strings only with it: the reader reads every object back by the user's
/// password, and not without one; nothing is in the clear, even inflated,
/// but what the method leaves so and a signature's `/Contents`; the
/// `/Encrypt` dictionary and `/ID[0]` are the source's; and it writes the
/// same bytes twice under the test writer's derived IVs, and two another's
/// under the operating system's, each read back alike.
#[test]
fn containers_encrypt_once_as_the_reader_decrypts() {
    let (plain, trailer) = plaintext();
    for method in methods().iter().filter(|m| m.encryptor.packs()) {
        let name = method.name;
        let crypt = &method.encryptor;
        let bytes = whole_packed(&plain, &trailer, Some(crypt), None);
        assert!(holds(&bytes, b"/Type/ObjStm"), "{name}");
        for text in SECRETS {
            let text_said = String::from_utf8_lossy(text);
            assert_eq!(
                in_clear(&bytes, text),
                !encrypts(method, text),
                "{name}: {text_said:?}"
            );
        }
        assert!(holds(&bytes, SIGNATURE_WRITTEN), "{name}");
        let locked = open(&bytes);
        assert!(
            !matches!(locked.encryption(), Encryption::Opened { .. }),
            "{name}"
        );
        let pdf = assert_reads_to(&plain, &bytes, true, name);
        let xref = pdf.facts().max_stream.unwrap();
        let (_, _, got) = rows(&pdf, ObjectId::new(xref, 0));
        let packed = (plain.iter())
            .filter(|(n, _)| got[*n as usize][0] == 2)
            .count();
        // Under RC4 the catalog, at a number the encryptor's file used, is
        // written at its next generation, which an object stream can't hold.
        let rc4 = name.starts_with("RC4");
        assert_eq!(packed, if rc4 { 4 } else { 5 }, "{name}");
        let now = Encryptor::of(&pdf).unwrap().unwrap();
        let dictionaries = [now.dictionary(), crypt.dictionary()].map(as_written);
        assert_eq!(dictionaries[0], dictionaries[1], "{name}");
        if let Some(first) = crypt.first_id() {
            assert_eq!(now.first_id(), Some(first), "{name}");
        }
        let again = whole_packed(&plain, &trailer, Some(crypt), None);
        let encrypted = method.strings || method.streams || method.attachment;
        let differ = !name.starts_with("RC4") && encrypted;
        assert_eq!(again != bytes, differ, "{name}");
        assert_reads_to(&plain, &again, true, name);
        let crypt = derived(crypt.clone());
        let once = whole_packed(&plain, &trailer, Some(&crypt), None);
        let again = whole_packed(&plain, &trailer, Some(&crypt), None);
        assert_eq!(again, once, "{name}: derived");
    }
}

/// Under an encryption that leaves streams in the clear (`/StmF
/// /Identity`) but not strings, nothing is packed, so no string is in the
/// clear; with strings in the clear too, it packs.
#[test]
fn streams_in_the_clear_under_encrypted_strings_pack_nothing() {
    let (plain, trailer) = plaintext();
    let methods = methods();
    let by_name = |name| &methods.iter().find(|m| m.name == name).unwrap().encryptor;
    let crypt = by_name("streams in the clear");
    assert!(!crypt.packs());
    let bytes = whole_packed(&plain, &trailer, Some(crypt), None);
    assert!(!holds(&bytes, b"/ObjStm"));
    for text in [PAGE_STRING, TITLE, FIELD_NAME] {
        let text_said = String::from_utf8_lossy(text);
        assert!(!in_clear(&bytes, text), "{text_said:?}");
    }
    assert!(holds(&bytes, CONTENT));
    assert_reads_to(&plain, &bytes, true, "strings only");

    let crypt = by_name("attachments alone");
    assert!(crypt.packs());
    let bytes = whole_packed(&plain, &trailer, Some(crypt), None);
    assert!(holds(&bytes, b"/Type/ObjStm"));
    assert!(!in_clear(&bytes, ATTACHMENT));
    // Deflated in an object stream, a string a search of the bytes misses.
    assert!(!holds(&bytes, PAGE_STRING) && in_clear(&bytes, PAGE_STRING));
    assert_reads_to(&plain, &bytes, true, "attachment only");
}

/// A file's objects: a catalog (1), its page tree (2), a page (3) and its
/// content (4), and 250 dictionaries (10 to 259).
fn numbered() -> Vec<(u32, Object)> {
    let r = Object::reference;
    let mut objects = vec![
        (
            1,
            Object::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
        ),
        (
            2,
            Object::from(
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 },
            ),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"), "Parent" => r(2), "Contents" => r(4),
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(612), Object::from(792)],
            }),
        ),
        (
            4,
            Object::from(Stream::new(dict! {}, b"0 0 m 9 9 l S".to_vec())),
        ),
    ];
    for n in 10..260 {
        let text = lit(format!("object {n}").as_bytes());
        objects.push((n, Object::from(dict! { "Text" => text })));
    }
    objects
}

/// `objects` written whole with a cross-reference stream from
/// `xref_from`, packed with the page, 3, apart and object streams taking
/// `reuse`'s numbers first, encrypted with `encryptor` at object 6 when
/// given.
fn packed_from(
    objects: &[(u32, Object)],
    reuse: &[u32],
    xref_from: u32,
    encryptor: Option<&Encryptor>,
) -> Result<Vec<u8>, Error> {
    let id = Object::hex(ID);
    let trailer = dict! { "Root" => ObjectId::new(1, 0), "ID" => vec![id.clone(), id] };
    let groups = page_apart(3);
    let mut pack = write::Pack::DEFAULT;
    pack.groups = Some(&groups);
    pack.reuse = reuse;
    let mut options = options(XrefKind::Stream, Some(pack));
    options.encrypt_at = Some(ObjectId::new(6, 0));
    options.xref_from = xref_from;
    let mut out = Vec::new();
    write::full(
        &mut out,
        bodies(objects),
        &trailer,
        encryptor,
        None,
        &options,
    )?;
    Ok(out)
}

/// Object streams take the numbers given to reuse first, in order,
/// passing over 0, what the file lists (a stream it writes on its own, an
/// object it packs, the `/Encrypt` dictionary), one given already and one
/// past what a file may use; then from past the last object and the least
/// the cross-reference stream takes, which goes after them.
#[test]
fn containers_take_the_source_s_numbers_first() {
    let objects = numbered();
    let methods = methods();
    let crypt = &methods
        .iter()
        .find(|m| m.name == "AES-128")
        .unwrap()
        .encryptor;
    let reuse = [0, 4, 3, write::NUMBERS, 6, 8, 8, 5];
    let cases = [
        ("plain", &reuse[..], 300, None, [6, 8, 5, 300], 301),
        (
            "encrypted",
            &reuse[..],
            300,
            Some(crypt),
            [8, 5, 300, 301],
            302,
        ),
        ("none to reuse", &[][..], 1, None, [260, 261, 262, 263], 264),
    ];
    for (name, reuse, xref_from, crypt, want, xref) in cases {
        let bytes = packed_from(&objects, reuse, xref_from, crypt).unwrap();
        let pdf = read_back(&bytes, crypt.is_some());
        assert!(sound(&pdf), "{name}: {:?}", pdf.faults());
        assert_eq!(pdf.facts().max_stream, Some(xref), "{name}");
        assert_eq!(size(&pdf), xref + 1, "{name}");
        let (_, _, got) = rows(&pdf, ObjectId::new(xref, 0));
        // The page's object stream, then the rest's: 1, 2 and 10 to 107;
        // 108 to 207; and 208 to 259.
        let containers = [3, 1, 108, 208].map(|n| got[n][1] as u32);
        assert_eq!(containers, want, "{name}");
        for (n, first) in want.into_iter().zip([3, 1, 108, 208]) {
            assert_eq!(got[first], [2, u64::from(n), 0], "{name}: {first}");
            assert_eq!(got[n as usize][0], 1, "{name}: {n}");
        }
        assert_eq!(got[4][0], 1, "{name}: the stream");
        for (n, obj) in &objects {
            assert!(
                same(pdf.get(ObjectId::new(*n, 0)).unwrap(), obj),
                "{name}: {n}"
            );
        }
    }
}

/// Packing that would leave the cross-reference stream no number a file
/// may use writes every object on its own instead: four object streams
/// from the fifth number before the last leave it the last, and from the
/// fourth, none. Each whole section lists millions of numbers, deflated to
/// little, which the reader reads all of when it's told to: about 1.3 GB
/// at its peak.
#[test]
fn packing_runs_out_of_numbers_writes_plain() {
    let last = write::NUMBERS - 1;
    let objects = numbered();
    let open = |bytes: &[u8]| {
        let mut options = Options::DEFAULT;
        options.caps.entries = Some(write::NUMBERS as usize);
        Reading::open(Arc::<[u8]>::from(bytes), &options).unwrap()
    };
    let bytes = packed_from(&objects, &[], last - 4, None).unwrap();
    let pdf = open(&bytes);
    assert!(sound(&pdf), "{:?}", pdf.faults());
    assert_eq!(pdf.facts().max_stream, Some(last));
    let (_, _, got) = rows(&pdf, ObjectId::new(last, 0));
    assert_eq!(got[3], [2, u64::from(last - 4), 0]);
    assert_eq!(got[259], [2, u64::from(last - 1), 51]);

    // With no object stream, no object can be listed as in one.
    let bytes = packed_from(&objects, &[], last - 3, None).unwrap();
    assert!(!holds(&bytes, b"/ObjStm"));
    let pdf = open(&bytes);
    assert!(sound(&pdf), "{:?}", pdf.faults());
    assert_eq!(pdf.facts().max_stream, Some(last - 3));
    for (n, obj) in &objects {
        assert!(same(pdf.get(ObjectId::new(*n, 0)).unwrap(), obj), "{n}");
    }
}

/// An object stream whose data would be past what the reader takes isn't
/// made: its members are written on their own, its number left free, and
/// the other object streams are made as ever. Object 11, a string as long
/// as an object stream's data may be, is in the second, with 1, 2 and 10
/// to 107: about 1.3 GB at its peak.
#[test]
fn a_container_past_what_the_reader_takes_is_written_plain() {
    let mut objects = numbered();
    for (n, obj) in &mut objects {
        if *n == 11 {
            *obj = Object::new(Value::String(
                Str::bytes(vec![b'a'; write::MAX_DATA]),
                Some(Form::Literal),
            ));
        }
    }
    let bytes = packed_from(&objects, &[], 0, None).unwrap();
    let pdf = open(&bytes);
    assert!(sound(&pdf), "{:?}", pdf.faults());
    let xref = pdf.facts().max_stream.unwrap();
    assert_eq!(xref, 264);
    let (_, _, got) = rows(&pdf, ObjectId::new(xref, 0));
    for n in [1, 2].into_iter().chain(10..108) {
        assert_eq!(got[n][0], 1, "{n}");
    }
    assert_eq!(got[261][0], 0, "the second object stream's number");
    for (n, first) in [(260, 3), (262, 108), (263, 208)] {
        assert_eq!(got[n][0], 1, "{n}");
        assert_eq!(got[first], [2, n as u64, 0], "{first}");
    }
    assert_eq!(
        object_streams_of(&pdf),
        [
            ObjectId::new(260, 0),
            ObjectId::new(262, 0),
            ObjectId::new(263, 0)
        ]
    );
    for (n, obj) in &objects {
        assert!(same(pdf.get(ObjectId::new(*n, 0)).unwrap(), obj), "{n}");
    }
}

/// A cross-reference table can't list an object stream's members, so a
/// whole file with one, asked to pack, is refused.
#[test]
fn a_table_layout_refuses_to_pack() {
    let trailer = dict! { "Root" => ObjectId::new(1, 0) };
    let mut out = b"before".to_vec();
    let options = options(XrefKind::Table, Some(write::Pack::DEFAULT));
    let e = write::full(&mut out, [], &trailer, None, None, &options).unwrap_err();
    assert_eq!(e, Error::PackedTable);
    assert_eq!(
        e.to_string(),
        "a cross-reference table can't list objects in object streams"
    );
    assert_eq!(out, b"before");
}

#[test]
fn a_full_write_keeps_the_trailer_but_the_bases_sections() {
    let linearized = dict! { "Linearized" => 1, "L" => 1000 };
    let objstm = Stream::new(
        dict! { "Type" => Object::name("ObjStm"), "N" => 0, "First" => 0 },
        vec![],
    );
    let xref = Stream::new(
        dict! { "Type" => Object::name("XRef"), "W" => vec![Object::from(1)] },
        vec![],
    );
    let mut doc = crate::Document::new(pdf_objects::version::Version::new(1, 4), Dict::new());
    doc.insert(1, catalog());
    doc.insert(2, dict! { "Title" => Object::name("Info") });
    doc.insert(3, linearized);
    doc.insert(4, Object::from(objstm));
    doc.insert(5, Object::from(xref));
    doc.set(ObjectId::new(6, 2), Object::from(6));
    let id = Object::hex(ID);
    let mut base = dict! {
        "Root" => ObjectId::new(1, 0),
        "Info" => ObjectId::new(2, 0),
        "Custom" => Object::name("Kept"),
        "ID" => vec![id.clone(), id],
        "Encrypt" => ObjectId::new(9, 0),
    };
    for key in ["Prev", "XRefStm", "Size", "Length", "DL"] {
        base.set(key, 1000);
    }
    for key in [
        "Type",
        "W",
        "Index",
        "Filter",
        "DecodeParms",
        "F",
        "FFilter",
        "FDecodeParms",
    ] {
        base.set(key, Object::name("Stale"));
    }
    *doc.trailer.dict_mut() = base;
    for kind in KINDS {
        let mut options = options(kind, None);
        options.version = pdf_objects::version::Version::new(1, 4);
        let mut bytes = Vec::new();
        write::document(&mut bytes, &doc, None, None, &options).unwrap();
        assert!(
            bytes.starts_with(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n"),
            "{kind:?}"
        );
        let pdf = open(&bytes);
        assert!(sound(&pdf), "{kind:?}: {:?}", pdf.faults());
        assert_eq!(pdf.facts().sections, 1, "{kind:?}");
        // The linearization dictionary and the base's streams left out, and
        // the stream this section is, when it's one, listed.
        let (mut ids, own): (_, &[&[u8]]) = match kind {
            XrefKind::Table => (
                vec![
                    ObjectId::new(1, 0),
                    ObjectId::new(2, 0),
                    ObjectId::new(6, 2),
                ],
                &[b"Size"],
            ),
            XrefKind::Stream => (
                vec![
                    ObjectId::new(1, 0),
                    ObjectId::new(2, 0),
                    ObjectId::new(6, 2),
                    ObjectId::new(7, 0),
                ],
                &[
                    b"Size",
                    b"Type",
                    b"W",
                    b"Index",
                    b"Length",
                    b"Filter",
                    b"DecodeParms",
                ],
            ),
        };
        assert_eq!(pdf.ids().collect::<Vec<_>>(), ids, "{kind:?}");
        // The base's keys but its sections', and this section's own.
        let trailer = pdf.trailer().dict();
        let mut kept: Vec<&[u8]> = trailer.iter().map(|(k, _)| k).collect();
        kept.retain(|k| !own.contains(k));
        kept.sort_unstable();
        assert_eq!(
            kept,
            [b"Custom".as_slice(), b"ID", b"Info", b"Root"],
            "{kind:?}"
        );
        let past = ids.pop().unwrap().number + 1;
        assert_eq!(size(&pdf), past, "{kind:?}");
        assert_eq!(
            trailer.get(b"Custom").and_then(Object::as_name),
            Some(&b"Kept"[..])
        );
        // /ID[0] kept, and /ID[1] the first 16 bytes of SHA-256 of what
        // comes before the section.
        let (start, _) = newest(&pdf);
        let written = Sha256::digest(&bytes[..start]);
        let id = [ID, &written[..16]].map(|id| Object::hex(id.to_vec()));
        assert_eq!(
            trailer.get(b"ID").map(unplaced),
            Some(Object::from(id.to_vec()))
        );
    }
}

/// A file's `/ID` is its first string, kept, and the first 16 bytes of
/// SHA-256 of what's written, here of `abc` and of nothing, their digests
/// computed apart (FIPS 180-4's example for `abc`, and Python's hashlib):
/// the hash twice where an encrypted file has no first string, and none
/// where a file in the clear has none.
#[test]
fn a_files_second_id_string_is_sha_256s_first_16_bytes_of_whats_written() {
    // SHA-256 of `abc`:
    // ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.
    let abc = [
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22,
        0x23,
    ];
    // SHA-256 of no bytes:
    // e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855.
    let none = [
        0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f, 0xb9,
        0x24,
    ];
    for (written, hash) in [(&b"abc"[..], abc), (&b""[..], none)] {
        let kept = b"kept".to_vec();
        for encrypted in [false, true] {
            assert_eq!(
                write::file_id(Some(kept.clone()), encrypted, written),
                Some([kept.clone(), hash.to_vec()]),
                "{written:?}, {encrypted}"
            );
        }
        let hash = hash.to_vec();
        assert_eq!(
            write::file_id(None, true, written),
            Some([hash.clone(), hash]),
            "{written:?}"
        );
        assert_eq!(write::file_id(None, false, written), None, "{written:?}");
    }
}

/// A whole file's body, or its cross-reference stream, at a number past
/// what a file may use is refused before the section lists a row: it
/// lists every number from 0, so it would grow without bound. So is a
/// body at 0, which heads the free list, where no section lists it.
#[test]
fn a_number_past_what_a_file_may_use_isnt_written() {
    let trailer = dict! { "Root" => ObjectId::new(1, 0) };
    let catalog = catalog();
    let given = |at: u32| {
        [ObjectId::new(1, 0), ObjectId::new(at, 0)].map(|id| (id, write::Body::from(&catalog)))
    };
    let write = |at: u32, kind, xref_from| {
        let mut options = options(kind, None);
        options.xref_from = xref_from;
        let mut out = Vec::new();
        write::full(&mut out, given(at), &trailer, None, None, &options).map(|_| out)
    };
    for kind in KINDS {
        let e = write(write::NUMBERS, kind, 1).unwrap_err();
        assert_eq!(e, Error::Number(write::NUMBERS), "{kind:?}");
        assert!(e.to_string().contains("past the 8388607"), "{kind:?}: {e}");
        let e = write(0, kind, 1).unwrap_err();
        assert_eq!(e, Error::Number(0), "{kind:?}");
        let fits = write(2, kind, 1).unwrap();
        assert!(sound(&open(&fits)), "{kind:?}");
    }
    let stream = write(2, XrefKind::Stream, write::NUMBERS);
    assert_eq!(stream.unwrap_err(), Error::Number(write::NUMBERS));
}

/// An update lists only what it writes, in runs, its `/Size` past them,
/// and nothing when it writes nothing.
#[test]
fn an_update_lists_only_what_it_writes() {
    // Object 3 at generation 4; 2 rewritten, 4 added.
    let mut file = b"%PDF-1.7\n".to_vec();
    let mut full = Section::full(0);
    let objects = [
        (ObjectId::new(1, 0), catalog()),
        (ObjectId::new(2, 0), 2.into()),
        (ObjectId::new(3, 4), 3.into()),
    ];
    for (id, obj) in objects {
        let pos = serialize::indirect(&mut file, id, &obj).unwrap();
        let generation = id.generation;
        full.insert(
            id.number,
            Entry::InUse {
                offset: pos,
                generation,
            },
        );
    }
    let pos = file.len();
    full.table(&mut file, dict! { "Root" => ObjectId::new(1, 0) }, pos)
        .unwrap();
    let (twenty_two, four) = (Object::from(22), Object::from(4));
    let given = || {
        [
            (ObjectId::new(2, 0), &twenty_two),
            (ObjectId::new(4, 0), &four),
        ]
        .map(|(id, o)| (id, write::Body::from(o)))
    };
    for kind in KINDS {
        let mut base = write::Base::new(
            file.len(),
            newest(&open(&file)).0,
            4,
            kind,
            dict! { "Root" => ObjectId::new(1, 0) },
        );
        base.ends_line = true;
        let mut options = write::Options::DEFAULT;
        options.xref_from = 5;
        let mut out = file.clone();
        assert_eq!(
            write::update(&mut out, &base, [], None, None, &options),
            Ok(None)
        );
        assert_eq!(out, file);
        let update = (write::update(&mut out, &base, given(), None, None, &options))
            .unwrap()
            .unwrap();
        let pdf = open(&out);
        assert!(sound(&pdf), "{kind:?}: {:?}", pdf.faults());
        assert_eq!(newest(&pdf), (update.start, kind));
        assert_eq!(pdf.facts().sections, 2, "{kind:?}");
        assert_eq!(size(&pdf), update.size, "{kind:?}");
        assert_eq!(value(&pdf, ObjectId::new(2, 0)), Object::from(22));
        assert_eq!(value(&pdf, ObjectId::new(3, 4)), Object::from(3));
        assert_eq!(value(&pdf, ObjectId::new(4, 0)), Object::from(4));
        // Neither an /ID nor /Encrypt, with none to keep.
        let trailer = pdf.trailer().dict();
        assert!(!trailer.has(b"ID") && !trailer.has(b"Encrypt"));
        assert_eq!(update.id, None);
        match kind {
            XrefKind::Table => {
                assert_eq!(update.size, 5);
                let table = String::from_utf8_lossy(&out[file.len()..]);
                assert!(table.contains("xref\n2 1\n"), "{table}");
                assert!(table.contains("\n4 1\n"), "{table}");
            }
            XrefKind::Stream => {
                assert_eq!(update.size, 6);
                let (index, _, _) = rows(&pdf, ObjectId::new(5, 0));
                assert_eq!(index, [2, 1, 4, 2], "{kind:?}");
            }
        }
        // Where each landed, from the header, and the file as it is now.
        let landed = |n| match update.section.get(n) {
            Some(Entry::InUse { offset: pos, .. }) => pos,
            entry => panic!("{n}: {entry:?}"),
        };
        assert!(out[landed(2)..].starts_with(b"2 0 obj"));
        assert!(out[landed(4)..].starts_with(b"4 0 obj"));
        assert_eq!(update.base.len, out.len());
        assert_eq!(update.base.prev, update.start);
        assert!(update.base.holds(&out[..]).unwrap());
    }
}

/// Bytes some writers put before `%PDF-`.
const PREFIX: [u8; 100] = [b'~'; 100];

/// The update of a file with 100 bytes before its header counts its
/// positions from there, so past them it's the same update as the file's
/// without: described by `Base::of` of a reading of the file, as by
/// `Base::new` with its header there, and holding the file. Read back, the
/// reader reads it by its sections, as it reads the file without them,
/// nothing told but where the header is, and the same values; and the
/// update's own base holds what it wrote.
#[test]
fn a_file_with_a_100_byte_prefix_appends() {
    let (plain, trailer) = plaintext();
    for kind in KINDS {
        let file = whole(&plain, &trailer, kind, None);
        let prefixed = [&PREFIX[..], &file].concat();
        let reading = open(&file);
        let mut page = reading.get(PAGE).unwrap().clone();
        page.as_dict_mut().unwrap().set("Rotate", 90);
        let turned = [(PAGE, write::Body::from(&page))];
        let base = write::Base::of(&reading).unwrap();
        let mut appended = file.clone();
        write::update(
            &mut appended,
            &base,
            turned.clone(),
            None,
            None,
            &write::Options::DEFAULT,
        )
        .unwrap();
        let mut after = write::Base::new(
            prefixed.len(),
            base.prev,
            base.size,
            kind,
            base.trailer.clone(),
        );
        after.header = PREFIX.len();
        after.ends_line = true;
        // A reading of the file describes it so.
        let of = write::Base::of(&open(&prefixed)).unwrap();
        assert!(of.holds(&prefixed[..]).unwrap(), "{kind:?}");
        after.source = of.source;
        // The same trailer, its places in the bytes past the prefix.
        let trailer = |base: &write::Base| unplaced(&Object::from(base.trailer.clone()));
        assert_eq!(trailer(&of), trailer(&after), "{kind:?}");
        after.trailer = of.trailer.clone();
        assert_eq!(of, after, "{kind:?}");
        let mut after_new = prefixed.clone();
        let options = write::Options::DEFAULT;
        write::update(&mut after_new, &after, turned.clone(), None, None, &options).unwrap();
        let mut after_prefix = prefixed.clone();
        let written = write::update(&mut after_prefix, &of, turned, None, None, &options)
            .unwrap()
            .unwrap();
        assert!(after_prefix == after_new, "{kind:?}");
        assert!(written.base.holds(&after_prefix[..]).unwrap(), "{kind:?}");
        // Positions count from the header, so past the prefix it's the same
        // update.
        assert!(after_prefix[PREFIX.len()..] == appended[..], "{kind:?}");
        assert_eq!(written.start, newest(&open(&appended)).0, "{kind:?}");
        // Its section's positions are the file's, past the prefix, where
        // its start counts from the header.
        let Some(Entry::InUse { offset, .. }) = written.section.get(PAGE.number) else {
            panic!("{kind:?}: no page")
        };
        assert!(after_prefix[offset..].starts_with(b"4 0 obj"), "{kind:?}");
        let unprefixed = open(&appended);
        assert!(sound(&unprefixed), "{kind:?}: {:?}", unprefixed.faults());
        assert_eq!(unprefixed.facts().sections, 2, "{kind:?}");
        assert_eq!(rewritten(&unprefixed), as_turned(), "{kind:?}");
        let pdf = open(&after_prefix);
        assert_eq!(pdf.facts().header_offset, Some(PREFIX.len()), "{kind:?}");
        assert!(
            sound_past(&pdf, PREFIX.len()),
            "{kind:?}: {:?}",
            pdf.faults()
        );
        assert_eq!(pdf.facts().sections, 2, "{kind:?}");
        let newest = newest(&pdf).0;
        assert_eq!(newest, written.start + PREFIX.len(), "{kind:?}");
        for (n, _) in &plain {
            let id = ObjectId::new(*n, 0);
            assert_eq!(
                handed(&pdf, id),
                handed(&unprefixed, id),
                "{kind:?}: {id:?}"
            );
        }
        assert_eq!(rewritten(&pdf), as_turned(), "{kind:?}");
    }
}

/// What a mark's annotation says.
const NOTE: &[u8] = b"a mark's note";

/// An encrypted file appends encrypted, under each method, its `/ID` of
/// two strings and of one, after a section of each kind: its page turned
/// and marked (an annotation added at a new number). The page's string and
/// the mark's note are encrypted, but where the method leaves strings in
/// the clear; the update reads back, lazily and whole, its `/Encrypt`
/// where it was, as stored, `/ID[0]` kept and `/ID[1]` new; the same
/// bytes twice.
#[test]
fn encrypted_files_append_encrypted() {
    let methods = methods();
    let mut sources = sources(&methods);
    let (plain, trailer) = plaintext();
    let alone = methods
        .iter()
        .find(|m| m.name == "attachments alone")
        .unwrap();
    for kind in KINDS {
        let bytes = encrypted_by(&alone.encryptor, &plain, &trailer, kind);
        sources.push((format!("{}, {kind:?}", alone.name), kind, alone, bytes));
    }
    for (name, kind, method, source) in &sources {
        let reading = opened(source, "user");
        let mut doc = reading.to_document().unwrap();
        let note = doc.add(dict! {
            "Type" => Object::name("Annot"),
            "Subtype" => Object::name("Square"),
            "Contents" => lit(NOTE),
        });
        let page = doc.get_dict_mut(PAGE).unwrap();
        page.set("Rotate", 90);
        page.set("Annots", vec![Object::from(note)]);
        let base = write::Base::of(&reading).unwrap();
        let encryptor = Encryptor::of(&reading).unwrap();
        let given = || [PAGE, note].map(|id| (id, write::Body::from(doc.get(id).unwrap())));
        let update_under = |encryptor: Option<&Encryptor>| {
            let mut out = source.clone();
            let options = write::Options::DEFAULT;
            write::update(
                &mut out,
                &base,
                given(),
                encryptor,
                Some(&reading),
                &options,
            )
            .unwrap()
            .unwrap();
            out
        };
        let update = || update_under(encryptor.as_ref());
        let bytes = update();
        let again = update();
        assert!(again.starts_with(source), "{name}");
        let derived = encryptor.clone().map(derived);
        let once = update_under(derived.as_ref());
        assert_eq!(update_under(derived.as_ref()), once, "{name}: derived");
        assert!(bytes.starts_with(source), "{name}");
        let section = &bytes[source.len()..];
        for text in [PAGE_STRING, NOTE] {
            let text_said = String::from_utf8_lossy(text);
            assert_eq!(
                in_clear(section, text),
                !method.strings,
                "{name}: {text_said:?}"
            );
        }
        // The new revision, lazily and whole.
        let pdf = opened(&bytes, "user");
        assert!(sound(&pdf), "{name}: {:?}", pdf.faults());
        assert_eq!(newest(&pdf).1, *kind, "{name}");
        assert_eq!(pdf.facts().sections, 2, "{name}");
        assert_eq!(rewritten(&pdf), as_turned(), "{name}");
        let (_, annot) = reached(&pdf, &Object::from(PAGE), &[b"Annots"]);
        let (_, contents) = reached(&pdf, &annot.as_array().unwrap()[0], &[b"Contents"]);
        assert_eq!(contents.as_bytes(), Some(NOTE), "{name}");
        let eager = read::document(
            &bytes,
            &read::Options {
                passwords: &[Password("user")],
                ..read::Options::DEFAULT
            },
        );
        for id in pdf.ids() {
            assert_eq!(
                unplaced(eager.get(id).unwrap()),
                value(&pdf, id),
                "{name}: {id:?}"
            );
        }
        // Its /Encrypt where it was, as stored; /ID[0] kept and /ID[1] new.
        let encrypt = |pdf: &Reading<Arc<[u8]>>| pdf.trailer().dict().get(b"Encrypt").map(unplaced);
        assert_eq!(encrypt(&pdf), encrypt(&reading), "{name}");
        assert!(encrypt(&pdf).unwrap().as_reference().is_some(), "{name}");
        let now = Encryptor::of(&pdf).unwrap().unwrap();
        let was = encryptor.as_ref().unwrap();
        assert_eq!(
            as_written(now.dictionary()),
            as_written(was.dictionary()),
            "{name}"
        );
        let ids = |pdf: &Reading<Arc<[u8]>>| {
            let id = pdf
                .trailer()
                .dict()
                .get(b"ID")
                .unwrap()
                .as_array()
                .unwrap()
                .to_vec();
            id.iter()
                .map(|s| s.as_bytes().unwrap().to_vec())
                .collect::<Vec<_>>()
        };
        let (now, was) = (ids(&pdf), ids(&reading));
        assert_eq!(now[0], ID, "{name}");
        assert_eq!(now.len(), 2, "{name}");
        assert_ne!(now.get(1), was.get(1), "{name}");
    }
}

/// A file whose cross-reference stream is numbered 4,294,967,295, which
/// the reader takes: an update would have no number left past it for its
/// own, so it's refused, and nothing is written.
#[test]
fn a_base_numbered_to_the_last_number_isnt_appended_to() {
    let mut file = b"%PDF-1.7\n".to_vec();
    let mut rows = vec![0, 0, 0, 0, 0, 0xff, 0xff];
    let r = Object::reference;
    let media = vec![
        Object::from(0),
        Object::from(0),
        Object::from(200),
        Object::from(200),
    ];
    let objects = [
        dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) },
        dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 },
        dict! { "Type" => Object::name("Page"), "Parent" => r(2), "MediaBox" => media },
    ];
    for (num, dict) in (1..).zip(objects) {
        let pos = serialize::indirect(&mut file, ObjectId::new(num, 0), &dict.into()).unwrap();
        rows.push(1);
        rows.extend_from_slice(&(pos as u32).to_be_bytes());
        rows.extend_from_slice(&[0, 0]);
    }
    let start = file.len();
    let xref = dict! {
        "Type" => Object::name("XRef"),
        "Size" => 4,
        "W" => vec![Object::from(1), Object::from(4), Object::from(2)],
        "Index" => vec![Object::from(0), Object::from(4)],
        "Root" => r(1),
    };
    let stream = Object::from(Stream::new(xref, rows));
    serialize::indirect(&mut file, ObjectId::new(u32::MAX, 0), &stream).unwrap();
    file.extend_from_slice(format!("startxref\n{start}\n%%EOF\n").as_bytes());
    let reading = open(&file);
    assert_eq!(reading.facts().max_stream, Some(u32::MAX));
    let base = write::Base::of(&reading).unwrap();
    assert_eq!(base.size, u32::MAX);
    let mut page = reading.get(ObjectId::new(3, 0)).unwrap().clone();
    page.as_dict_mut().unwrap().set("Rotate", 90);
    let mut out = file.clone();
    let given = [(ObjectId::new(3, 0), write::Body::from(&page))];
    let refused = write::update(
        &mut out,
        &base,
        given,
        None,
        Some(&reading),
        &write::Options::DEFAULT,
    );
    let refused = refused.unwrap_err();
    assert_eq!(refused, Error::NoNumber(u32::MAX));
    assert!(
        refused.to_string().contains("no object number left"),
        "{refused}"
    );
    assert_eq!(out, file);
}

/// An encrypted file rewrites encrypted every way, packed when its source
/// has a cross-reference stream: nothing is in the clear, even inflated;
/// the empty password doesn't open it; it reads back as it was, turned;
/// its `/Encrypt` as stored and its `/ID[0]` are the source's.
#[test]
fn rewrites_stay_encrypted() {
    let methods = methods();
    for (name, kind, _, source) in sources(&methods) {
        let bytes = rewrite(&source, "user", kind);
        for text in SECRETS {
            let text_said = String::from_utf8_lossy(text);
            assert!(!in_clear(&bytes, text), "{name}: {text_said:?}");
        }
        let locked = open(&bytes);
        assert_eq!(locked.encryption(), &Encryption::Locked, "{name}");
        let pdf = opened(&bytes, "user");
        assert!(sound(&pdf), "{name}: {:?}", pdf.faults());
        assert_eq!(newest(&pdf).1, kind, "{name}");
        let packs = kind == XrefKind::Stream;
        assert_eq!(!object_streams_of(&pdf).is_empty(), packs, "{name}");
        assert_eq!(rewritten(&pdf), as_turned(), "{name}");
        let (was, now) = (encryptor_of(&source), Encryptor::of(&pdf).unwrap().unwrap());
        assert_eq!(
            as_written(now.dictionary()),
            as_written(was.dictionary()),
            "{name}"
        );
        assert_eq!(now.first_id(), Some(ID), "{name}");
        assert_eq!(now.at(), was.at(), "{name}");
        // Two strings, whatever the source had.
        let id = pdf.trailer().dict().get(b"ID").and_then(Object::as_array);
        assert_eq!(id.map(<[Object]>::len), Some(2), "{name}");
    }
}

/// A file whose `/EFF` encrypts its attachments alone rewrites with only
/// its attachment encrypted, packed when its source has a cross-reference
/// stream: every other string and stream is in the clear, if deflated in
/// an object stream.
#[test]
fn an_eff_file_rewrites_with_only_its_attachment_encrypted() {
    let (plain, trailer) = plaintext();
    let methods = methods();
    let alone = &methods
        .iter()
        .find(|m| m.name == "attachments alone")
        .unwrap()
        .encryptor;
    for kind in KINDS {
        let source = encrypted_by(alone, &plain, &trailer, kind);
        let bytes = rewrite(&source, "user", kind);
        assert!(!in_clear(&bytes, ATTACHMENT), "{kind:?}");
        for text in [TITLE, PAGE_STRING, FORM_STRING, CONTENT, XMP] {
            let text_said = String::from_utf8_lossy(text);
            assert!(in_clear(&bytes, text), "{kind:?}: {text_said:?}");
        }
        let pdf = opened(&bytes, "user");
        let packed = !object_streams_of(&pdf).is_empty();
        assert_eq!(packed, kind == XrefKind::Stream, "{kind:?}");
        assert_eq!(rewritten(&pdf), as_turned(), "{kind:?}");
        // Its /Encrypt as stored, /EFF and all.
        let now = Encryptor::of(&pdf).unwrap().unwrap();
        assert_eq!(
            as_written(now.dictionary()),
            as_written(alone.dictionary()),
            "{kind:?}"
        );
        assert!(now.dictionary().has(b"EFF"), "{kind:?}");
    }
}

/// A file whose objects are in an object stream encrypted whole reads
/// each as it was, lazily and whole, and rewrites encrypted and packed
/// again: each object stream encrypted whole, nothing in the clear, even
/// inflated.
#[test]
fn an_encrypted_object_stream_base_rewrites() {
    let (plain, trailer) = plaintext();
    let methods = methods();
    for method in standard(&methods) {
        let name = method.name;
        let base = whole_packed(&plain, &trailer, Some(&method.encryptor), None);
        let pdf = assert_reads_to(&plain, &base, true, name);
        assert!(!object_streams_of(&pdf).is_empty(), "{name}");
        let bytes = rewrite(&base, "user", XrefKind::Stream);
        for bytes in [&base, &bytes] {
            for text in SECRETS {
                let text_said = String::from_utf8_lossy(text);
                assert!(!in_clear(bytes, text), "{name}: {text_said:?}");
            }
        }
        let pdf = opened(&bytes, "user");
        assert!(!object_streams_of(&pdf).is_empty(), "{name}");
        assert!(sound(&pdf), "{name}: {:?}", pdf.faults());
        assert_eq!(newest(&pdf).1, XrefKind::Stream, "{name}");
        assert_eq!(rewritten(&pdf), as_turned(), "{name}");
        let now = Encryptor::of(&pdf).unwrap().unwrap();
        let dictionaries = [now.dictionary(), method.encryptor.dictionary()].map(as_written);
        assert_eq!(dictionaries[0], dictionaries[1], "{name}");
    }
}

/// [`plaintext`] under `encryptor`, which leaves streams in the clear and
/// strings not, as a writer that packs anyway writes it: every object but
/// the streams in one object stream, its members' strings in the clear in
/// it, as its stream method leaves it; and a cross-reference stream.
fn packed_in_the_clear(encryptor: &Encryptor) -> Vec<u8> {
    let (plain, trailer) = plaintext();
    let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
        (plain.iter())
            .find(|(n, _)| ObjectId::new(*n, 0) == id)
            .map(|(_, o)| o)
    });
    let encrypting = encryptor.encrypting(&trailer, &resolve).unwrap();
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut section = Section::full(0);
    let (streams, members): (Vec<_>, Vec<_>) =
        plain.iter().partition(|(_, o)| o.as_stream().is_some());
    for (num, obj) in streams {
        let pos =
            serialize::indirect_with(&mut out, ObjectId::new(*num, 0), obj, &encrypting).unwrap();
        section.insert(
            *num,
            Entry::InUse {
                offset: pos,
                generation: 0,
            },
        );
    }
    let members: Vec<(u32, Object)> = members.into_iter().cloned().collect();
    let container = container(&members);
    let pos =
        serialize::indirect_with(&mut out, ObjectId::new(20, 0), &container, &encrypting).unwrap();
    section.insert(
        20,
        Entry::InUse {
            offset: pos,
            generation: 0,
        },
    );
    for (index, (num, _)) in (0..).zip(&members) {
        section.insert(*num, Entry::Compressed { stream: 20, index });
    }
    let mut trailer = trailer.clone();
    let at = encryptor.at().unwrap();
    let pos =
        serialize::indirect(&mut out, at, &Object::from(encryptor.dictionary().clone())).unwrap();
    section.insert(
        at.number,
        Entry::InUse {
            offset: pos,
            generation: 0,
        },
    );
    trailer.set("Encrypt", Object::from(at));
    let pos = out.len();
    let own = section.size();
    section
        .stream(&mut out, own, trailer, pos, Deflate::DEFAULT)
        .unwrap();
    out
}

/// A file whose streams are in the clear and strings not (`/StmF
/// /Identity` under an encrypting `/StrF`) rewrites unpacked, whether it
/// has a table, a stream, or an object stream holding its members'
/// strings in the clear: no string is in the clear after.
#[test]
fn identity_stmf_under_an_encrypting_strf_isn_t_packed() {
    let (plain, trailer) = plaintext();
    let methods = methods();
    let crypt = &methods
        .iter()
        .find(|m| m.name == "streams in the clear")
        .unwrap()
        .encryptor;
    let stream = encrypted_by(crypt, &plain, &trailer, XrefKind::Stream);
    let packed = packed_in_the_clear(crypt);
    assert!(
        in_clear(&packed, PAGE_STRING),
        "the source's object stream is"
    );
    for (kind, base) in [("stream", stream), ("packed", packed)] {
        let out = rewrite(&base, "user", XrefKind::Stream);
        let pdf = opened(&out, "user");
        assert!(sound(&pdf), "{kind}: {:?}", pdf.faults());
        assert_eq!(newest(&pdf).1, XrefKind::Stream, "{kind}");
        assert_eq!(object_streams_of(&pdf), [], "{kind}");
        for text in [PAGE_STRING, TITLE, FIELD_NAME] {
            let text_said = String::from_utf8_lossy(text);
            assert!(!in_clear(&out, text), "{kind}: {text_said:?}");
        }
        assert!(holds(&out, CONTENT), "{kind}");
        assert_eq!(rewritten(&pdf), as_turned(), "{kind}");
    }
}

/// `file`, opened by `password`, read whole, and written whole three ways
/// (a table; a stream, unpacked and packed) and as an update of its
/// catalog with a key more, under its own encryption, its streams' data
/// read from the reading; each read back by the same password: sound,
/// encrypted as it was, every object a whole write keeps the same, spans
/// aside, a stream's data as handed out, and the update's catalog
/// changed. Each object read at an offset that a whole write writes on
/// its own is copied as the bytes it was read from, where the rules for a
/// copy hold of its record.
fn assert_rewrites(file: &[u8], password: &str, name: &str) {
    let reading = opened(file, password);
    let encryptor = Encryptor::of(&reading).unwrap();
    let encrypted = encryptor.is_some();
    let doc = reading.to_document().unwrap();
    let left_out = |o: &Object| {
        o.as_stream()
            .is_some_and(|s| s.dict.has_type(b"ObjStm") || s.dict.has_type(b"XRef"))
            || o.as_dict().is_some_and(|d| d.has(b"Linearized"))
    };
    let kept: Vec<ObjectId> = (doc.objects())
        .filter(|(_, o)| !left_out(o))
        .map(|(id, _)| id)
        .collect();
    assert!(!kept.is_empty(), "{name}");
    let ways = [
        (XrefKind::Table, None),
        (XrefKind::Stream, None),
        (XrefKind::Stream, Some(write::Pack::DEFAULT)),
    ];
    for (kind, pack) in ways {
        let name = format!("{name}, {kind:?}, packed: {}", pack.is_some());
        let mut out = Vec::new();
        let options = options(kind, pack);
        let written =
            write::document(&mut out, &doc, encryptor.as_ref(), Some(&reading), &options).unwrap();
        let back = opened(&out, password);
        assert!(sound(&back), "{name}: {:?}", back.faults());
        let opened = matches!(back.encryption(), Encryption::Opened { .. });
        assert_eq!(opened, encrypted, "{name}");
        assert_eq!(newest(&back).1, kind, "{name}");
        let encryption = (doc.trailer.dict().get(b"Encrypt")).and_then(Object::as_reference);
        let mut copies = 0;
        for &id in &kept {
            assert_eq!(handed(&back, id), handed(&reading, id), "{name}: {id:?}");
            // But the encryption dictionary, which the writer writes itself.
            if Some(id) == encryption {
                continue;
            }
            let record = doc.record(id).unwrap();
            let copied_ = copied(&out, &written, record, &reading, id);
            let at = matches!(written.section.get(id.number), Some(Entry::InUse { .. }));
            let copyable = record.origin == crate::Origin::File
                && record.endobj
                && (record.data).is_none_or(|d| d.declared && !d.indirect_length);
            assert_eq!(copied_, at && copyable, "{name}: {id:?} copied");
            copies += usize::from(copied_);
        }
        assert!(copies > 0 || pack.is_some(), "{name}: none copied");
    }
    let root = doc
        .trailer
        .dict()
        .get(b"Root")
        .and_then(Object::as_reference)
        .unwrap();
    let mut catalog = doc.get(root).unwrap().clone();
    catalog.as_dict_mut().unwrap().set("Changed", true);
    let base = write::Base::of(&reading).unwrap();
    let mut out = file.to_vec();
    let given = [(root, write::Body::from(&catalog))];
    let options = write::Options::DEFAULT;
    write::update(
        &mut out,
        &base,
        given,
        encryptor.as_ref(),
        Some(&reading),
        &options,
    )
    .unwrap();
    let back = opened(&out, password);
    let name = format!("{name}, updated");
    assert!(sound(&back), "{name}: {:?}", back.faults());
    assert_eq!(
        back.facts().sections,
        reading.facts().sections + 1,
        "{name}"
    );
    for &id in &kept {
        let (got, was) = (handed(&back, id), handed(&reading, id));
        match id == root {
            true => assert_eq!(
                got.as_dict()
                    .unwrap()
                    .get(b"Changed")
                    .and_then(Object::as_bool),
                Some(true),
                "{name}"
            ),
            false => assert_eq!(got, was, "{name}: {id:?}"),
        }
    }
}

/// The files qpdf wrote, committed, each by the empty password, and
/// [`plaintext`] under each method, each kind of section, packed or not,
/// by the user's: read, written whole and as an update, and read again,
/// the same objects.
#[test]
fn written_files_read_back_alike_whole_and_updated() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files");
    let mut fixtures: Vec<_> = (std::fs::read_dir(dir).unwrap())
        .map(|entry| entry.unwrap().path())
        .collect();
    fixtures.sort();
    assert_eq!(fixtures.len(), 8);
    for path in fixtures {
        let file = std::fs::read(&path).unwrap();
        assert_rewrites(&file, "", &path.display().to_string());
    }
    let (plain, trailer) = plaintext();
    for kind in KINDS {
        assert_rewrites(
            &whole(&plain, &trailer, kind, None),
            "",
            &format!("plain, {kind:?}"),
        );
    }
    assert_rewrites(
        &whole_packed(&plain, &trailer, None, None),
        "",
        "plain, packed",
    );
    for method in methods() {
        for kind in KINDS {
            let file = encrypted_by(&method.encryptor, &plain, &trailer, kind);
            assert_rewrites(&file, "user", &format!("{}, {kind:?}", method.name));
        }
        if method.encryptor.packs() {
            let file = whole_packed(&plain, &trailer, Some(&method.encryptor), None);
            assert_rewrites(&file, "user", &format!("{}, packed", method.name));
        }
    }
}

/// What each method leaves in the clear of [`listed`]'s strings and data:
/// each, and whether it's encrypted, as the list has it.
fn listed_rows(method: &Method) -> Vec<(&'static [u8], bool)> {
    let strings = [
        PAGE_STRING,
        FORM_STRING,
        FIELD_NAME,
        TITLE,
        METADATA_STRING,
        UNSIGNED,
        SHAPED,
        XREF_DICT,
    ];
    let mut rows: Vec<(&[u8], bool)> = strings.map(|s| (s, method.strings)).to_vec();
    rows.extend([
        (CONTENT, method.streams),
        (PAGE_XMP, method.streams),
        (XMP, method.metadata),
        (ATTACHMENT, method.attachment),
        (OWN_STDCF, true),
        (OWN_IDENTITY, !method.filters),
        (SIGNATURE, false),
        (UNTYPED_SIGNATURE, false),
    ]);
    rows
}

/// Under each method, [`listed`] written whole (a table, and a stream
/// packed) and as an update rewriting every object of a file of it, given
/// its reading, which holds what RC4 encrypted each with before, twice
/// each, the same bytes twice under the test writer's derived IVs; what
/// the list encrypts not in the clear, as it is, in hex or inflated, and
/// what it leaves so in the clear; and every object read back by the
/// user's password.
#[test]
fn each_method_writes_whole_packed_and_updated_with_nothing_in_the_clear() {
    let (plain, trailer) = listed();
    for method in methods() {
        let crypt = Some(&method.encryptor);
        let source = encrypted_by(&method.encryptor, &plain, &trailer, XrefKind::Table);
        let reading = opened(&source, "user");
        let base = write::Base::of(&reading).unwrap();
        let own = Encryptor::of(&reading).unwrap();
        let updated_under = |own: Option<&Encryptor>| {
            let mut out = source.clone();
            let options = write::Options::DEFAULT;
            let from: Option<&dyn write::ReadFrom> = Some(&reading);
            write::update(&mut out, &base, bodies(&plain), own, from, &options).unwrap();
            out
        };
        let updated = || updated_under(own.as_ref());
        let ways: [(&str, &dyn Fn() -> Vec<u8>); 3] = [
            ("whole", &|| whole(&plain, &trailer, XrefKind::Table, crypt)),
            ("packed", &|| whole_packed(&plain, &trailer, crypt, None)),
            ("updated", &updated),
        ];
        let (derived_crypt, derived_own) =
            (derived(method.encryptor.clone()), own.clone().map(derived));
        let derived_ways: [&dyn Fn() -> Vec<u8>; 3] = [
            &|| whole(&plain, &trailer, XrefKind::Table, Some(&derived_crypt)),
            &|| whole_packed(&plain, &trailer, Some(&derived_crypt), None),
            &|| updated_under(derived_own.as_ref()),
        ];
        for ((way, write), derived_write) in ways.into_iter().zip(derived_ways) {
            let name = format!("{}, {way}", method.name);
            let bytes = write();
            assert_eq!(derived_write(), derived_write(), "{name}: derived");
            let written = match way {
                "updated" => &bytes[source.len()..],
                _ => &bytes[..],
            };
            for (text, encrypted) in listed_rows(&method) {
                let text_said = String::from_utf8_lossy(text);
                assert_eq!(in_clear(written, text), !encrypted, "{name}: {text_said:?}");
            }
            assert_reads_to(&plain, &bytes, true, &name);
        }
    }
}

/// An encrypted file written whole without an encryptor is decrypted:
/// its values as they were, its data in the clear, no `/Encrypt`, its
/// encryption dictionary left out; and under a new encryption of
/// revision 6, it opens by the new password alone, nothing in the clear,
/// the source's dictionary left out too. An RC4 source's as an AES-256
/// one's.
#[test]
fn a_decrypting_write_and_a_new_revision_6_read_back() {
    use chacha20::ChaCha20Rng;

    let (plain, trailer) = plaintext();
    let methods = methods();
    let prepared = Password("new").prepared().unwrap();
    for method in methods
        .iter()
        .filter(|m| ["RC4-40", "AES-256 R6"].contains(&m.name))
    {
        let source = encrypted_by(&method.encryptor, &plain, &trailer, XrefKind::Table);
        let reading = opened(&source, "user");
        let doc = reading.to_document().unwrap();
        let encrypt = doc
            .trailer
            .dict()
            .get(b"Encrypt")
            .and_then(Object::as_reference);
        assert_eq!(encrypt, Some(ObjectId::new(ENCRYPT, 0)), "{}", method.name);
        let mut rng = ChaCha20Rng::seed_from_u64(9);
        let created = Encryptor::create_with(&Protection::new(&prepared), &mut rng).unwrap();
        for (way, encryptor) in [("decrypted", None), ("created", Some(&created))] {
            let name = format!("{}, {way}", method.name);
            let mut out = Vec::new();
            let options = options(XrefKind::Stream, Some(write::Pack::DEFAULT));
            write::document(&mut out, &doc, encryptor, Some(&reading), &options).unwrap();
            let back = match encryptor {
                Some(_) => opened(&out, "new"),
                None => open(&out),
            };
            assert!(sound(&back), "{name}: {:?}", back.faults());
            assert!(
                !back.ids().any(|id| id == ObjectId::new(ENCRYPT, 0)),
                "{name}"
            );
            for (n, obj) in &plain {
                let id = ObjectId::new(*n, 0);
                assert!(same(back.get(id).unwrap(), obj), "{name}: {id:?}");
                if let Some(s) = obj.as_stream() {
                    assert_eq!(
                        back.data(id).unwrap().as_ref(),
                        s.data.bytes().unwrap(),
                        "{name}"
                    );
                }
            }
            match encryptor {
                None => {
                    assert_eq!(back.encryption(), &Encryption::None, "{name}");
                    assert!(!back.trailer().dict().has(b"Encrypt"), "{name}");
                    assert!(holds(&out, CONTENT), "{name}");
                }
                Some(_) => {
                    assert!(
                        matches!(back.encryption(), Encryption::Opened { .. }),
                        "{name}"
                    );
                    assert!(!matches!(
                        opened(&out, "user").encryption(),
                        Encryption::Opened { .. }
                    ));
                    for text in SECRETS {
                        let text_said = String::from_utf8_lossy(text);
                        assert!(!in_clear(&out, text), "{name}: {text_said:?}");
                    }
                    // /ID[0] the document's, which the new key isn't made
                    // from, and /ID[1] of the bytes written.
                    let id = back
                        .trailer()
                        .dict()
                        .get(b"ID")
                        .and_then(Object::as_array)
                        .unwrap();
                    assert_eq!(id.len(), 2, "{name}");
                    assert_eq!(id[0].as_bytes(), Some(ID), "{name}");
                    assert_ne!(id[1].as_bytes(), Some(ID), "{name}");
                }
            }
        }
    }
}

/// The string `Title` of object 13 in `file`, as written: read with no
/// password, which opens none of the tests' files, so its ciphertext.
fn title_written(file: &[u8]) -> Vec<u8> {
    let locked = open(file);
    assert_eq!(locked.encryption(), &Encryption::Locked);
    let info = locked.get(ObjectId::new(13, 0)).unwrap().as_dict().unwrap();
    match info.get(b"Title").unwrap().value() {
        Value::String(Str::Encrypted(bytes), _) => bytes.to_vec(),
        other => panic!("{other:?}"),
    }
}

/// Under RC4, an update that writes an object again at its number and
/// generation, a string of it changed, would encrypt it with the keystream
/// its earlier version was, leaking the XOR of the two plaintexts to whoever
/// holds the file: refused, naming the object, nothing written, the words
/// steering to a whole file under a new encryption. Told to reuse
/// keystreams, it's written and listed, and the XOR of the two
/// ciphertexts, both in the file, is the XOR of the two plaintexts. Under
/// AES-128, it's written, and it isn't.
#[test]
fn an_rc4_update_changing_a_string_is_refused_and_told_to_reuse_leaks_its_xor() {
    const CHANGED: &[u8] = b"another title";
    assert_eq!(CHANGED.len(), TITLE.len());
    let (plain, trailer) = plaintext();
    let xor = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a ^ b).collect::<Vec<u8>>();
    let methods = methods();
    let info = ObjectId::new(13, 0);
    for method in methods
        .iter()
        .filter(|m| ["RC4-128", "AES-128"].contains(&m.name))
    {
        let name = method.name;
        let rc4 = name == "RC4-128";
        let source = encrypted_by(&method.encryptor, &plain, &trailer, XrefKind::Table);
        let reading = opened(&source, "user");
        let mut changed = reading.get(info).unwrap().clone();
        changed.as_dict_mut().unwrap().set("Title", lit(CHANGED));
        let base = write::Base::of(&reading).unwrap();
        let encryptor = Encryptor::of(&reading).unwrap().unwrap();
        let given = [(info, write::Body::from(&changed))];
        let options = write::Options::DEFAULT;
        let from: Option<&dyn write::ReadFrom> = Some(&reading);
        let mut out = source.clone();
        let written = write::update(
            &mut out,
            &base,
            given.clone(),
            Some(&encryptor),
            from,
            &options,
        );
        let encryptor = match rc4 {
            true => {
                let why = write::Unencryptable::Keystream;
                let refused = written.unwrap_err();
                assert_eq!(refused, Error::Encrypt { id: info, why }, "{name}");
                let said = chain(&refused).to_string();
                assert!(
                    said.starts_with("object 13 0 can't be encrypted: RC4"),
                    "{said}"
                );
                assert!(said.contains("Encryptor::create"), "{said}");
                assert_eq!(out, source, "{name}");
                encryptor.reusing_rc4_keystreams()
            }
            false => {
                let written = written.unwrap().unwrap();
                assert!(written.keystreams_reused.is_empty(), "{name}");
                out = source.clone();
                encryptor
            }
        };
        let written = write::update(&mut out, &base, given, Some(&encryptor), from, &options);
        let written = written.unwrap().unwrap();
        let reused: &[ObjectId] = if rc4 { &[info] } else { &[] };
        assert_eq!(written.keystreams_reused, reused, "{name}");
        let back = opened(&out, "user");
        assert_eq!(value(&back, info), unplaced(&changed), "{name}");
        let (was, now) = (title_written(&source), title_written(&out));
        let leaks = xor(&was, &now) == xor(TITLE, CHANGED);
        assert_eq!(leaks, rc4, "{name}");
    }
}

/// A file whose number 2 is listed free, to be used next at generation 1:
/// the test writer's objects 1 and 3 under `kind`, its encryption
/// dictionary at 4, number 2's row made `00001 f`.
fn freed_at_one(kind: Kind) -> Vec<u8> {
    let objects = [
        (1, Body::from(dict! { "Type" => Object::name("Catalog") })),
        (3, Body::from(dict! { "N" => 3 })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let mut file = fixture::encrypted(&settings(kind, true), &objects, root);
    let row: &[u8] = b"0000000000 00000 f \n";
    let at = file.windows(row.len()).position(|w| w == row).unwrap();
    file[at..at + row.len()].copy_from_slice(b"0000000000 00001 f \n");
    file
}

/// A number the file read lists past what a file may use ([`write::NUMBERS`]),
/// here listed free in a subsection of its own, isn't listed free in a whole
/// file written under its encryption, whose section can't list it, under
/// every method; a dropped one below it is, at its next generation.
#[test]
fn a_number_its_file_lists_past_what_a_file_may_use_is_left_off_the_free_list() {
    let objects = [
        (1, Body::from(dict! { "Type" => Object::name("Catalog") })),
        (2, Body::from(dict! { "Note" => lit(b"two") })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let far = write::NUMBERS;
    for kind in [Kind::Rc4By128, Kind::Aes128, Kind::Aes256] {
        let name = format!("{kind:?}");
        let mut file = fixture::encrypted(&settings(kind, true), &objects, root.clone());
        let at = file.windows(8).rposition(|w| w == b"trailer\n").unwrap();
        let row = format!("{far} 1\n0000000000 00001 f \n");
        file.splice(at..at, row.bytes());
        let reading = opened(&file, "user");
        assert!(reading.entries().any(|(n, ..)| n == far), "{name}");
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let doc = reading.to_document().unwrap();
        let left = write::encryption_objects(&doc, Some(&own));
        let bodies = (write::bodies(&doc)).filter(|(id, _)| !left.contains(id) && id.number != 2);
        let mut out = Vec::new();
        let options = write::Options::DEFAULT;
        let written = write::full(
            &mut out,
            bodies,
            doc.trailer.dict(),
            Some(&own),
            Some(&reading),
            &options,
        );
        let written = written.unwrap();
        assert_eq!(written.section.get(far), None, "{name}");
        assert_eq!(
            written.section.get(2),
            Some(Entry::Free { generation: 1 }),
            "{name}"
        );
        let back = opened(&out, "user");
        assert!(sound(&back), "{name}: {:?}", back.faults());
    }
}

/// An update's object at a number its file lists free, below the generation
/// the free entry gives, is refused under RC4 alone ([`Error::Free`]),
/// nothing written, as its keystream may be a deleted object's; at that
/// generation, a keystream unused, it's written, and read back. Told to
/// reuse keystreams, it's written below it too, and listed. Under AES-128,
/// whose IVs are random, and AES-256, it's written at either. A whole file
/// writes it at that generation under RC4, past every one used, and at the
/// one it's given under AES.
#[test]
fn under_rc4_an_update_below_a_free_number_s_generation_is_refused_and_at_it_written() {
    let two = Object::from(dict! { "New" => lit(b"a new object") });
    let catalog = catalog();
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let identity = |id| Some(id);
    for kind in [
        Kind::Rc4By40,
        Kind::Rc4By128,
        Kind::Aes128,
        Kind::Aes256R5,
        Kind::Aes256,
    ] {
        let rc4 = matches!(kind, Kind::Rc4By40 | Kind::Rc4By128);
        let file = freed_at_one(kind);
        let reading = opened(&file, "user");
        let listed: Vec<_> = reading.entries().filter(|&(n, ..)| n == 2).collect();
        assert_eq!(listed, [(2, 1, XrefEntry::Free)], "{kind:?}");
        let encryptor = Encryptor::of(&reading).unwrap().unwrap();
        let base = write::Base::of(&reading).unwrap();
        let from: Option<&dyn write::ReadFrom> = Some(&reading);
        let options = write::Options::DEFAULT;
        for generation in [0, 1] {
            let id = ObjectId::new(2, generation);
            let name = format!("{kind:?}, {id:?}");
            let given = [(id, write::Body::from(&two))];
            let mut out = file.clone();
            let updated = write::update(
                &mut out,
                &base,
                given.clone(),
                Some(&encryptor),
                from,
                &options,
            );
            let written = match rc4 && generation == 0 {
                true => {
                    assert_eq!(updated, Err(Error::Free(id)), "{name}");
                    assert_eq!(out, file, "{name}");
                    let reusing = encryptor.clone().reusing_rc4_keystreams();
                    let written =
                        write::update(&mut out, &base, given, Some(&reusing), from, &options);
                    let written = written.unwrap().unwrap();
                    assert_eq!(written.keystreams_reused, [id], "{name}");
                    written
                }
                false => updated.unwrap().unwrap(),
            };
            if !(rc4 && generation == 0) {
                assert!(written.keystreams_reused.is_empty(), "{name}");
            }
            assert_eq!(value(&opened(&out, "user"), id), two, "{name}");
            let mut whole = Vec::new();
            let bodies = [
                (ObjectId::new(1, 0), write::Body::from(&catalog)),
                (id, write::Body::from(&two)),
            ];
            let written = write::full(&mut whole, bodies, &root, Some(&encryptor), None, &options);
            let written = written.unwrap();
            let at = landed(&written.regenerated, &identity)(id).unwrap();
            let want = if rc4 { ObjectId::new(2, 1) } else { id };
            assert_eq!(at, want, "{name}: whole");
            assert_eq!(value(&opened(&whole, "user"), at), two, "{name}: whole");
        }
    }
}

/// A whole file refuses what's wrong with the numbering it's given before
/// it reads a copy, under every method: a number given twice, the first
/// time as read by another reading than the one written from, is refused
/// as given twice, under RC4, whose regeneration reads the copies first,
/// as under AES.
#[test]
fn a_whole_file_refuses_a_number_given_twice_before_a_copy_under_every_method() {
    let objects = [
        (1, Body::from(dict! { "Type" => Object::name("Catalog") })),
        (3, Body::from(dict! { "Note" => lit(b"three") })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let three = ObjectId::new(3, 0);
    for kind in [Kind::Rc4By40, Kind::Rc4By128, Kind::Aes128, Kind::Aes256] {
        let name = format!("{kind:?}");
        let file = fixture::encrypted(&settings(kind, true), &objects, root.clone());
        let mut other = file.clone();
        other.insert(0, b'%');
        let (reading, elsewhere) = (opened(&file, "user"), opened(&other, "user"));
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let doc = elsewhere.to_document().unwrap();
        let again = elsewhere.get(three).unwrap().clone();
        let mut bodies: Vec<_> = write::bodies(&doc).filter(|(id, _)| *id == three).collect();
        bodies.push((three, write::Body::from(&again)));
        let mut out = Vec::new();
        let options = write::Options::DEFAULT;
        let trailer = reading.trailer().dict();
        let written = write::full(
            &mut out,
            bodies,
            trailer,
            Some(&own),
            Some(&reading),
            &options,
        );
        assert_eq!(written.err(), Some(Error::Twice(3)), "{name}");
    }
}

/// Under RC4, an update after another, given that one's `Written::base`,
/// counts what the first wrote as used, though the reading its encryptor
/// was made of doesn't hold it: an object the first wrote at a free
/// number's own generation (2 1), or at the next generation of a number in
/// use (3 1), written there again with another plaintext, is refused,
/// nothing written; told to reuse keystreams, it's written and listed, and
/// the XOR of the two ciphertexts, both in the file, is the XOR of the two
/// plaintexts. One at the generation past it is written, a keystream
/// unused. Under AES-128 each is written, and nothing leaks.
#[test]
fn under_rc4_an_update_after_another_counts_what_the_first_wrote_as_used() {
    const FIRST: &[u8] = b"the first new text";
    const OTHER: &[u8] = b"some other new one";
    assert_eq!(FIRST.len(), OTHER.len());
    let note = |text: &[u8]| Object::from(dict! { "Note" => lit(text) });
    let xor = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a ^ b).collect::<Vec<u8>>();
    let written_note = |file: &[u8], at: ObjectId| {
        let locked = open(file);
        let object = locked.get(at).unwrap().as_dict().unwrap();
        match object.get(b"Note").unwrap().value() {
            Value::String(Str::Encrypted(bytes), _) => bytes.to_vec(),
            other => panic!("{other:?}"),
        }
    };
    let options = write::Options::DEFAULT;
    for kind in [Kind::Rc4By40, Kind::Rc4By128, Kind::Aes128] {
        let rc4 = matches!(kind, Kind::Rc4By40 | Kind::Rc4By128);
        let file = freed_at_one(kind);
        let reading = opened(&file, "user");
        let encryptor = Encryptor::of(&reading).unwrap().unwrap();
        let base = write::Base::of(&reading).unwrap();
        let from: Option<&dyn write::ReadFrom> = Some(&reading);
        for at in [ObjectId::new(2, 1), ObjectId::new(3, 1)] {
            let name = format!("{kind:?}, {at:?}");
            let (first, other) = (note(FIRST), note(OTHER));
            let mut out = file.clone();
            let given = [(at, write::Body::from(&first))];
            let written = write::update(&mut out, &base, given, Some(&encryptor), from, &options);
            let written = written.unwrap().unwrap();
            assert!(written.keystreams_reused.is_empty(), "{name}");
            let after_first = written.base;
            let once = out.clone();
            let given = [(at, write::Body::from(&other))];
            let again = |out: &mut Vec<u8>, encryptor: &Encryptor| {
                let given = given.clone();
                write::update(out, &after_first, given, Some(encryptor), from, &options)
            };
            let written = match rc4 {
                true => {
                    let why = write::Unencryptable::Keystream;
                    assert_eq!(
                        again(&mut out, &encryptor),
                        Err(Error::Encrypt { id: at, why }),
                        "{name}"
                    );
                    assert_eq!(out, once, "{name}");
                    let reusing = encryptor.clone().reusing_rc4_keystreams();
                    let written = again(&mut out, &reusing).unwrap().unwrap();
                    assert_eq!(written.keystreams_reused, [at], "{name}");
                    written
                }
                false => {
                    let written = again(&mut out, &encryptor).unwrap().unwrap();
                    assert!(written.keystreams_reused.is_empty(), "{name}");
                    written
                }
            };
            assert_eq!(value(&opened(&out, "user"), at), other, "{name}");
            let leaks = xor(&written_note(&once, at), &written_note(&out, at)) == xor(FIRST, OTHER);
            assert_eq!(leaks, rc4, "{name}");
            // Past both, a keystream unused.
            let past = ObjectId::new(at.number, at.generation + 1);
            let given = [(past, write::Body::from(&first))];
            let base = written.base;
            let written = write::update(&mut out, &base, given, Some(&encryptor), from, &options);
            assert!(
                written.unwrap().unwrap().keystreams_reused.is_empty(),
                "{name}"
            );
            assert_eq!(value(&opened(&out, "user"), past), first, "{name}");
        }
    }
}

/// A whole file written under its reading's encryption lists each number
/// the reading listed and it doesn't write free at the generation it's to
/// be used at next, under every method, so that a tool that follows its
/// free list takes none at a deleted object's key, or keystream: here 2,
/// free at generation 1, and 3, in use at 0 and dropped, free at 1, with a
/// table, a stream and packed, each read back so. Under RC4 alone, an
/// update refuses an object below 2's generation ([`Encryptor::free`]).
#[test]
fn a_whole_file_lists_its_reading_s_numbers_it_drops_free_at_their_next_generations() {
    for kind in [Kind::Rc4By40, Kind::Rc4By128, Kind::Aes128, Kind::Aes256] {
        let name = format!("{kind:?}");
        let rc4 = matches!(kind, Kind::Rc4By40 | Kind::Rc4By128);
        let file = freed_at_one(kind);
        let reading = opened(&file, "user");
        let listed: Vec<_> = reading.entries().filter(|&(n, ..)| n == 2).collect();
        assert_eq!(listed, [(2, 1, XrefEntry::Free)], "{name}");
        let encryptor = Encryptor::of(&reading).unwrap().unwrap();
        assert_eq!(encryptor.free(2), rc4.then_some(1), "{name}");
        let numbers: Vec<_> = encryptor.free_numbers().collect();
        assert_eq!(numbers, if rc4 { vec![(2, 1)] } else { vec![] }, "{name}");
        // Walked as the adapter over its map was, its size exact.
        crate::source::tests::walked_alike_forward(encryptor.free_numbers(), numbers.into_iter());
        let doc = reading.to_document().unwrap();
        let layouts = [
            (XrefKind::Table, None),
            (XrefKind::Stream, None),
            (XrefKind::Stream, Some(write::Pack::DEFAULT)),
        ];
        for (layout, pack) in layouts {
            let options = options(layout, pack);
            for drops in [false, true] {
                let name = format!("{name}, {layout:?}, 3 dropped: {drops}");
                let mut out = Vec::new();
                let left = write::encryption_objects(&doc, Some(&encryptor));
                let bodies = (write::bodies(&doc))
                    .filter(|(id, _)| !left.contains(id) && (!drops || id.number != 3));
                let trailer = doc.trailer.dict();
                let written = write::full(
                    &mut out,
                    bodies,
                    trailer,
                    Some(&encryptor),
                    Some(&reading),
                    &options,
                );
                assert!(written.unwrap().regenerated.is_empty(), "{name}");
                let back = opened(&out, "user");
                assert!(sound(&back), "{name}: {:?}", back.faults());
                let free: Vec<_> = back.entries().filter(|&(n, ..)| n == 2).collect();
                assert_eq!(free, [(2, 1, XrefEntry::Free)], "{name}");
                let three: Vec<_> = back.entries().filter(|&(n, ..)| n == 3).collect();
                match drops {
                    true => assert_eq!(three, [(3, 1, XrefEntry::Free)], "{name}"),
                    false => assert_eq!(
                        value(&back, ObjectId::new(3, 0)),
                        value(&reading, ObjectId::new(3, 0)),
                        "{name}"
                    ),
                }
            }
        }
    }
}

/// `Encryptor::laid_out`, as a caller laying a file out has it, refuses
/// as a whole file does where `/EncryptMetadata false` leaves the
/// document's metadata stream in the clear and the catalog, which says
/// which stream that is, doesn't resolve, rather than encrypt it.
#[test]
fn encrypting_without_the_catalog_where_metadata_is_in_the_clear_is_refused() {
    let methods = methods();
    let clear = (methods.iter())
        .find(|m| m.name == "metadata in the clear")
        .unwrap();
    let (plain, trailer) = plaintext();
    let root = trailer.get(b"Root").and_then(Object::as_reference).unwrap();
    let encryptor = &clear.encryptor;
    let none = pdf_objects::resolve_fn(|_: ObjectId| -> Option<&Object> { None });
    let refused = encryptor
        .laid_out(None, encryptor.at(), &trailer, &none)
        .err();
    assert_eq!(refused, Some(Error::Catalog(root)));
    let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
        (plain.iter())
            .find(|(n, _)| ObjectId::new(*n, 0) == id)
            .map(|(_, o)| o)
    });
    assert!(
        encryptor
            .laid_out(None, encryptor.at(), &trailer, &resolve)
            .is_ok()
    );
}

/// A caller laying a renumbered file out itself encrypts it as a whole file
/// does, through `Encryptor::laid_out`, given the renumbering, where the
/// dictionary goes, the trailer and what resolves in the numbers held:
/// under `/EncryptMetadata false`, the document's metadata stream (5) and
/// the page's content (3) swapped, the metadata stream written at 3 is in
/// the clear, and the content written at 5 encrypted, under AES-128 and
/// AES-256; laid out with no renumbering, given the same, it finds the
/// metadata stream at the number it's held at. Refused alike where the
/// catalog doesn't resolve.
#[test]
fn a_renumbered_file_laid_out_by_a_caller_leaves_its_metadata_in_the_clear() {
    for kind in [Kind::Aes128, Kind::Aes256] {
        let name = format!("{kind:?}");
        let source = written_otherwise(kind, false);
        let reading = opened(&source, "user");
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let doc = reading.to_document().unwrap();
        let swap = |id: ObjectId| match id {
            ObjectId {
                number: 5,
                generation: 0,
            } => Some(ObjectId::new(3, 0)),
            ObjectId {
                number: 3,
                generation: 0,
            } => Some(ObjectId::new(5, 0)),
            id => Some(id),
        };
        let at = own.at().and_then(swap);
        let (trailer, resolve) = (doc.trailer.dict(), &&doc);
        let renumbering = own.laid_out(Some(&swap), at, trailer, resolve);
        let encrypting = renumbering.unwrap();
        let dict_of = |n: u32| {
            doc.get(ObjectId::new(n, 0))
                .unwrap()
                .as_stream()
                .unwrap()
                .dict
                .clone()
        };
        let content = encrypting
            .stream(ObjectId::new(5, 0), &dict_of(3), CONTENT)
            .unwrap();
        let metadata = encrypting
            .stream(ObjectId::new(3, 0), &dict_of(5), XMP)
            .unwrap();
        assert_ne!(content.as_ref(), CONTENT, "{name}: the content, at 5");
        assert_eq!(metadata.as_ref(), XMP, "{name}: the metadata, at 3");
        let held = own.laid_out(None, own.at(), trailer, resolve).unwrap();
        let metadata = held.stream(ObjectId::new(5, 0), &dict_of(5), XMP).unwrap();
        assert_eq!(metadata.as_ref(), XMP, "{name}: the metadata, held at 5");
        let none = pdf_objects::resolve_fn(|_: ObjectId| -> Option<&Object> { None });
        let refused = own.laid_out(Some(&swap), at, trailer, &none).err();
        let root = trailer.get(b"Root").and_then(Object::as_reference);
        assert_eq!(refused, root.map(Error::Catalog), "{name}");
    }
}

/// Under RC4, what a caller lays out through `Encryptor::laid_out` is kept from
/// a keystream the file read used as a whole file is: a string written anew at
/// the number and generation its file had it at is refused, by pdf-objects'
/// writer and through `Parts` alike, nothing to tell it's unchanged; at the
/// next generation, a keystream unused, it's written. Told to reuse keystreams,
/// it's written and listed (`Encrypting::keystreams_reused`). Under AES-128,
/// it's written, and nothing is listed.
#[test]
fn under_rc4_what_a_caller_lays_out_at_a_used_keystream_is_refused_unless_told_to_reuse() {
    let (plain, trailer) = plaintext();
    let methods = methods();
    let info = ObjectId::new(13, 0);
    let next = ObjectId::new(13, 1);
    for method in methods
        .iter()
        .filter(|m| ["RC4-40", "RC4-128", "AES-128"].contains(&m.name))
    {
        let name = method.name;
        let rc4 = name.starts_with("RC4");
        let source = encrypted_by(&method.encryptor, &plain, &trailer, XrefKind::Table);
        let reading = opened(&source, "user");
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let doc = reading.to_document().unwrap();
        let mut changed = reading.get(info).unwrap().clone();
        changed
            .as_dict_mut()
            .unwrap()
            .set("Title", lit(b"another title"));
        let (trailer, resolve) = (doc.trailer.dict(), &&doc);
        let encrypting = own.laid_out(None, own.at(), trailer, resolve).unwrap();
        let why = Unencryptable::Keystream;
        let said = encrypting.string(info, b"another title");
        assert_eq!(said.is_err(), rc4, "{name}");
        if rc4 {
            assert_eq!(said, Err(why.clone()), "{name}");
        }
        let parts = write::Parts::new(&encrypting, Some(&reading)).unwrap();
        let mut out = Vec::new();
        let body = write::Body::from(&changed);
        let written = parts.body(&mut out, info, info, &body);
        match rc4 {
            true => assert_eq!(written, Err(Error::Encrypt { id: info, why }), "{name}"),
            false => assert!(written.is_ok(), "{name}"),
        }
        assert!(encrypting.string(next, b"another title").is_ok(), "{name}");
        assert!(encrypting.keystreams_reused().is_empty(), "{name}");
        let reusing = own.clone().reusing_rc4_keystreams();
        let encrypting = reusing.laid_out(None, own.at(), trailer, resolve).unwrap();
        let parts = write::Parts::new(&encrypting, Some(&reading)).unwrap();
        let mut out = Vec::new();
        parts.body(&mut out, info, info, &body).unwrap();
        let reused: &[ObjectId] = if rc4 { &[info] } else { &[] };
        assert_eq!(encrypting.keystreams_reused(), reused, "{name}");
    }
}

/// Under a new encryption that encrypts metadata, the document's metadata
/// stream with its own `/Identity` crypt filter, written by pdf-objects'
/// writer under what `Encryptor::laid_out` gives, is refused, as it would
/// be in the clear (`Unencryptable::Metadata`); through `Parts`, that
/// filter is taken out and it's encrypted. Under a new encryption that
/// doesn't encrypt metadata, it's written as it is, in the clear.
#[test]
fn a_caller_laying_out_writes_the_metadata_s_own_identity_crypt_through_parts_alone() {
    use chacha20::ChaCha20Rng;

    let r = Object::reference;
    let identity = || {
        Object::from(dict! {
            "Type" => Object::name("CryptFilterDecodeParms"),
            "Name" => Object::name("Identity"),
        })
    };
    let mut dict =
        dict! { "Filter" => vec![Object::name("Crypt")], "DecodeParms" => vec![identity()] };
    dict.set("Type", Object::name("Metadata"));
    dict.set("Subtype", Object::name("XML"));
    let objects = vec![
        (
            1,
            Object::from(dict! { "Type" => Object::name("Catalog"), "Metadata" => r(2) }),
        ),
        (2, Object::from(Stream::new(dict.clone(), XMP.to_vec()))),
    ];
    let trailer = dict! { "Root" => r(1) };
    let file = whole(&objects, &trailer, XrefKind::Table, None);
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let prepared = Password("new").prepared().unwrap();
    let metadata = ObjectId::new(2, 0);
    for encrypt_metadata in [true, false] {
        let name = format!("/EncryptMetadata {encrypt_metadata}");
        let mut protection = Protection::new(&prepared);
        protection.encrypt_metadata = encrypt_metadata;
        let mut rng = ChaCha20Rng::seed_from_u64(43);
        let created = Encryptor::create_with(&protection, &mut rng).unwrap();
        let (trailer, resolve) = (doc.trailer.dict(), &&doc);
        let encrypting = created.laid_out(None, None, trailer, resolve).unwrap();
        let mut out = Vec::new();
        let direct = serialize::indirect_stream_with(&mut out, metadata, &dict, XMP, &encrypting);
        match encrypt_metadata {
            true => {
                let why = Unencryptable::Metadata;
                let refused = Refused::Encrypt {
                    id: metadata,
                    why: why.clone(),
                };
                assert_eq!(direct.err(), Some(refused), "{name}");
                let said = chain(&Error::Encrypt { id: metadata, why }).to_string();
                assert_eq!(
                    said,
                    "object 2 0 can't be encrypted: it's the document's metadata stream, whose own \
                     /Identity crypt filter would leave it in the clear under an encryption that \
                     encrypts metadata: written through Parts, which takes that filter out, it's \
                     encrypted"
                );
            }
            false => assert!(direct.is_ok() && holds(&out, XMP), "{name}"),
        }
        let parts = write::Parts::new(&encrypting, Some(&reading)).unwrap();
        let mut out = Vec::new();
        let body = write::Body::from(doc.get(metadata).unwrap());
        parts.body(&mut out, metadata, metadata, &body).unwrap();
        assert_eq!(holds(&out, XMP), !encrypt_metadata, "{name}");
    }
}

/// A whole write under a reading's encryption that writes its encryption
/// dictionary at another number encrypts what it's given at the number
/// the dictionary had, as any object: it's no encryption dictionary's in
/// the file written. Under RC4 it's at the next generation of that number,
/// whose keystream at 0 the file read used.
#[test]
fn an_object_at_a_moved_encryption_dictionary_s_number_is_encrypted() {
    let methods = methods();
    for method in standard(&methods) {
        let name = method.name;
        assert_eq!(
            method.encryptor.at(),
            Some(ObjectId::new(ENCRYPT, 0)),
            "{name}"
        );
        let objects = [
            (1, catalog()),
            (
                ENCRYPT,
                Object::from(dict! { "Secret" => lit(PAGE_STRING) }),
            ),
        ];
        let mut options = write::Options::DEFAULT;
        options.encrypt_at = Some(ObjectId::new(50, 0));
        let mut out = Vec::new();
        let trailer = dict! { "Root" => ObjectId::new(1, 0) };
        let written = write::full(
            &mut out,
            bodies(&objects),
            &trailer,
            Some(&method.encryptor),
            None,
            &options,
        )
        .unwrap();
        let generation = u16::from(name.starts_with("RC4"));
        let at = ObjectId::new(ENCRYPT, generation);
        let to = |id| Some(id);
        assert_eq!(
            landed(&written.regenerated, &to)(ObjectId::new(ENCRYPT, 0)),
            Some(at),
            "{name}"
        );
        assert!(!in_clear(&out, PAGE_STRING), "{name}");
        let back = opened(&out, "user");
        assert_eq!(
            back.trailer()
                .dict()
                .get(b"Encrypt")
                .and_then(Object::as_reference),
            Some(ObjectId::new(50, 0))
        );
        assert_eq!(value(&back, at), objects[1].1, "{name}");
    }
}

/// A file whose encryption dictionary is in its trailer, direct, written
/// whole and as an update, keeps it there, and reads back by its
/// password.
#[test]
fn a_direct_encryption_dictionary_is_written_whole_and_updated_where_it_was() {
    let (plain, trailer) = plaintext();
    let direct = encryptor_of(&source(dictionary_of(Kind::Aes128, true), true));
    assert!(direct.direct());
    for kind in KINDS {
        let source = encrypted_by(&direct, &plain, &trailer, kind);
        let rewritten_whole = rewrite(&source, "user", kind);
        let reading = opened(&source, "user");
        let mut page = reading.get(PAGE).unwrap().clone();
        page.as_dict_mut().unwrap().set("Rotate", 90);
        let base = write::Base::of(&reading).unwrap();
        let encryptor = Encryptor::of(&reading).unwrap();
        let mut updated = source.clone();
        let given = [(PAGE, write::Body::from(&page))];
        let options = write::Options::DEFAULT;
        write::update(
            &mut updated,
            &base,
            given,
            encryptor.as_ref(),
            None,
            &options,
        )
        .unwrap();
        for (way, bytes) in [("whole", rewritten_whole), ("updated", updated)] {
            let name = format!("{kind:?}, {way}");
            let back = opened(&bytes, "user");
            assert!(sound(&back), "{name}: {:?}", back.faults());
            let encrypt = back.trailer().dict().get(b"Encrypt").unwrap();
            assert_eq!(
                as_written(encrypt.as_dict().unwrap()),
                as_written(direct.dictionary()),
                "{name}"
            );
            assert!(Encryptor::of(&back).unwrap().unwrap().direct(), "{name}");
            assert_eq!(rewritten(&back), as_turned(), "{name}");
            for text in SECRETS {
                let text_said = String::from_utf8_lossy(text);
                assert!(!in_clear(&bytes, text), "{name}: {text_said:?}");
            }
        }
    }
}

/// [`plaintext`] written whole with a table, then updated with its page
/// turned: both files, and where the first's section starts.
fn and_updated() -> (Vec<u8>, Vec<u8>, usize) {
    let (plain, trailer) = plaintext();
    let file = whole(&plain, &trailer, XrefKind::Table, None);
    let reading = open(&file);
    let mut page = reading.get(PAGE).unwrap().clone();
    page.as_dict_mut().unwrap().set("Rotate", 90);
    let base = write::Base::of(&reading).unwrap();
    let mut updated = file.clone();
    let given = [(PAGE, write::Body::from(&page))];
    write::update(
        &mut updated,
        &base,
        given,
        None,
        None,
        &write::Options::DEFAULT,
    )
    .unwrap();
    (file, updated, base.prev)
}

/// `Base::of` gives a reading's file as its last section describes it:
/// its length, whether its last line is ended, where its header is, its
/// last section, counted from the header, and its kind, its numbers past
/// `/Size`, every number listed and its cross-reference streams', its
/// `/ID[0]`, its trailer and its reading. It refuses a file read by
/// scanning, a trailer without `/Root`, and a reading as of an earlier
/// revision, but not one as of its last; with bytes before its header
/// alike, each section as of which it's read at its place in the bytes.
#[test]
fn a_base_is_a_reading_s_file_as_its_last_section_says() {
    let (file, updated, first) = and_updated();
    let reading = open(&updated);
    let base = write::Base::of(&reading).unwrap();
    assert_eq!(base.len, updated.len());
    assert!(base.ends_line);
    assert_eq!(base.header, 0);
    assert_eq!((base.prev, base.kind), newest(&reading));
    assert!(base.prev > file.len());
    assert_eq!(base.size, 14);
    assert_eq!(base.first_id.as_deref(), Some(ID));
    assert_eq!(base.trailer, *reading.trailer().dict());
    assert_eq!(base.source, Some(reading.id()));

    // Past every number listed, and a cross-reference stream's.
    let small = fixture::assembled(
        "1.7",
        &[(1, b"<< /Type /Catalog >>"), (5, b"5")],
        "<< /Size 2 /Root 1 0 R >>",
    );
    assert_eq!(write::Base::of(&open(&small)).unwrap().size, 6);
    let stream = fixture::file(
        "1.7",
        &[(1, Body::from(dict! { "Type" => Object::name("Catalog") }))],
        dict! { "Root" => ObjectId::new(1, 0) },
        Xref::Stream,
    );
    let reading = open(&stream);
    assert_eq!(reading.facts().max_stream, Some(2));
    assert_eq!(write::Base::of(&reading).unwrap().size, 3);
    // A last line not ended.
    let unended = [&small[..], b"%"].concat();
    assert!(!write::Base::of(&open(&unended)).unwrap().ends_line);

    // As of the last section, it's the file; as of the first, refused.
    let as_of = |section| {
        let mut options = Options::DEFAULT;
        options.section = Some(section);
        Reading::open(Arc::<[u8]>::from(&updated[..]), &options).unwrap()
    };
    let last = base.prev;
    let mut whole = write::Base::of(&as_of(last)).unwrap();
    whole.source = base.source;
    assert_eq!(whole, base);
    assert_eq!(write::Base::of(&as_of(first)), Err(Error::Earlier(first)));

    // Bytes before its header, a space or a hundred: the same file, its
    // header past them, its last section where its startxref says, from
    // the header, and so holding it; as of the last section, at its place
    // in the bytes, the same, and as of the first, refused.
    for before in [&b" "[..], &PREFIX[..]] {
        let by = before.len();
        let prefixed = [before, &updated[..]].concat();
        let reading = open(&prefixed);
        let of = write::Base::of(&reading).unwrap();
        assert_eq!((of.header, of.prev, of.len), (by, base.prev, base.len + by));
        assert_eq!(of.source, Some(reading.id()));
        assert!(of.holds(&prefixed[..]).unwrap());
        // The same trailer, its places in the bytes past the prefix.
        let trailer = |base: &write::Base| unplaced(&Object::from(base.trailer.clone()));
        assert_eq!(trailer(&of), trailer(&base));
        let mut moved = of.clone();
        (moved.header, moved.len, moved.source) = (0, base.len, base.source);
        moved.trailer = base.trailer.clone();
        assert_eq!(moved, base);
        let as_of_prefixed = |section| {
            let mut options = Options::DEFAULT;
            options.section = Some(section);
            Reading::open(Arc::<[u8]>::from(&prefixed[..]), &options).unwrap()
        };
        let mut whole = write::Base::of(&as_of_prefixed(last + by)).unwrap();
        whole.source = of.source;
        assert_eq!(whole, of);
        let earlier = write::Base::of(&as_of_prefixed(first + by));
        assert_eq!(earlier, Err(Error::Earlier(first + by)));
    }
    // Scanned, or with no catalog.
    let scanned =
        b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n";
    assert_eq!(write::Base::of(&open(scanned)), Err(Error::Unsound));
    let rootless = fixture::assembled("1.7", &[(1, b"<< /Type /Catalog >>")], "<< /Size 2 >>");
    assert_eq!(write::Base::of(&open(&rootless)), Err(Error::Rootless));
}

/// A base holds while its file is as long and ends in its last section:
/// not once a byte is appended, nor another section; and the update's own
/// base holds its file.
#[test]
fn a_base_holds_until_its_file_changes() {
    let (file, updated, _) = and_updated();
    let base = write::Base::of(&open(&file)).unwrap();
    assert!(base.holds(&file[..]).unwrap());
    assert!(!base.holds(&[&file[..], b"\n"].concat()[..]).unwrap());
    assert!(!base.holds(&updated[..]).unwrap());
    let after = write::Base::of(&open(&updated)).unwrap();
    assert!(after.holds(&updated[..]).unwrap());
    let mut moved = updated.clone();
    let at = moved.windows(9).rposition(|w| w == b"startxref").unwrap() + 10;
    moved[at] = if moved[at] == b'1' { b'2' } else { b'1' };
    assert!(!after.holds(&moved[..]).unwrap());
}

/// A second update goes after the first as its `Written::base` says,
/// without reading it again: the file has three sections, each object as
/// its last section wrote it, and the base's reading kept.
#[test]
fn a_second_update_goes_after_the_first_s_written_base() {
    let (plain, trailer) = plaintext();
    let file = whole(&plain, &trailer, XrefKind::Stream, None);
    let reading = open(&file);
    let base = write::Base::of(&reading).unwrap();
    let mut page = reading.get(PAGE).unwrap().clone();
    page.as_dict_mut().unwrap().set("Rotate", 90);
    let mut out = file.clone();
    let options = write::Options::DEFAULT;
    let given = [(PAGE, write::Body::from(&page))];
    let first = write::update(&mut out, &base, given, None, None, &options)
        .unwrap()
        .unwrap();
    assert_eq!(first.base.source, base.source);
    assert!(first.base.holds(&out[..]).unwrap());
    let info = Object::from(dict! { "Title" => lit(b"the second") });
    let given = [(ObjectId::new(13, 0), write::Body::from(&info))];
    let second = write::update(&mut out, &first.base, given, None, None, &options)
        .unwrap()
        .unwrap();
    assert_eq!(second.base.source, base.source);
    assert!(second.base.holds(&out[..]).unwrap());
    let pdf = open(&out);
    assert!(sound(&pdf), "{:?}", pdf.faults());
    assert_eq!(pdf.facts().sections, 3);
    assert_eq!(newest(&pdf), (second.start, XrefKind::Stream));
    assert_eq!(value(&pdf, ObjectId::new(13, 0)), info);
    assert_eq!(
        value(&pdf, PAGE)
            .as_dict()
            .unwrap()
            .get(b"Rotate")
            .and_then(Object::as_integer),
        Some(90)
    );
    // Its /ID[0] kept from the file's, each update's /ID[1] its own.
    let ids = [first.id.clone().unwrap(), second.id.clone().unwrap()];
    assert_eq!([&ids[0][0], &ids[1][0]], [ID, ID]);
    assert_ne!(ids[0][1], ids[1][1]);
}

/// A write's positions count from where it starts in `out`: a whole file
/// after other bytes is the same bytes as one alone, and says the same of
/// where each object is; an update into an empty `out` is the bytes an
/// update after the file in `out` appends.
#[test]
fn positions_count_from_where_the_write_starts_in_out() {
    let (plain, trailer) = plaintext();
    for kind in KINDS {
        let options = options(kind, None);
        let mut alone = Vec::new();
        let written =
            write::full(&mut alone, bodies(&plain), &trailer, None, None, &options).unwrap();
        let mut after = b"other bytes, before the file\n".to_vec();
        let before = after.len();
        let again =
            write::full(&mut after, bodies(&plain), &trailer, None, None, &options).unwrap();
        assert_eq!(after[before..], alone[..], "{kind:?}");
        assert_eq!(again, written, "{kind:?}");
        assert_eq!(written.base.len, alone.len(), "{kind:?}");
        assert!(written.base.holds(&alone[..]).unwrap(), "{kind:?}");

        let mut page = plain[3].1.clone();
        page.as_dict_mut().unwrap().set("Rotate", 90);
        let given = || [(PAGE, write::Body::from(&page))];
        let mut update = Vec::new();
        let options = write::Options::DEFAULT;
        let apart =
            write::update(&mut update, &written.base, given(), None, None, &options).unwrap();
        let mut file = alone.clone();
        let appended =
            write::update(&mut file, &written.base, given(), None, None, &options).unwrap();
        assert_eq!(file[alone.len()..], update[..], "{kind:?}");
        assert_eq!(apart, appended, "{kind:?}");
        let pdf = open(&file);
        assert!(sound(&pdf), "{kind:?}: {:?}", pdf.faults());
        assert_eq!(rewritten(&pdf), as_turned(), "{kind:?}");
    }
}

/// An update's trailer carries its file's newest trailer's entries but
/// its sections' own (ISO 32000-2, 7.5.6): `/Root`, `/Prev`, `/Info` and
/// `/ID` first, then the rest in the file's order, then `/Size`.
#[test]
fn an_update_carries_its_file_s_trailer_entries() {
    let (plain, mut trailer) = plaintext();
    trailer.set("Custom", Object::name("Kept"));
    trailer.set("Other", 7);
    for kind in KINDS {
        let file = whole(&plain, &trailer, kind, None);
        let reading = open(&file);
        let base = write::Base::of(&reading).unwrap();
        let mut out = file.clone();
        let given = [(PAGE, write::Body::from(&plain[3].1))];
        write::update(&mut out, &base, given, None, None, &write::Options::DEFAULT).unwrap();
        let pdf = open(&out);
        let keys: Vec<&[u8]> = pdf.trailer().dict().iter().map(|(k, _)| k).collect();
        let want: &[&[u8]] = match kind {
            XrefKind::Table => &[
                b"Root", b"Prev", b"Info", b"ID", b"Custom", b"Other", b"Size",
            ],
            XrefKind::Stream => &[
                b"Root", b"Prev", b"Info", b"ID", b"Custom", b"Other", b"Type", b"Size", b"W",
                b"Index", b"Length",
            ],
        };
        assert_eq!(keys, want, "{kind:?}");
        let custom = pdf
            .trailer()
            .dict()
            .get(b"Custom")
            .and_then(Object::as_name);
        assert_eq!(custom, Some(&b"Kept"[..]), "{kind:?}");
    }
}

/// A stream whose data is where it was written takes it from the reading
/// it was read in, at its own number: decrypted, and encrypted again as
/// the write is. At another number, from a reading of another file, or
/// with no reading, it's refused, and nothing is written.
#[test]
fn a_stream_s_data_where_it_was_written_is_its_own_reading_s_alone() {
    let (plain, trailer) = plaintext();
    let methods = methods();
    let aes = &methods
        .iter()
        .find(|m| m.name == "AES-128")
        .unwrap()
        .encryptor;
    let source = encrypted_by(aes, &plain, &trailer, XrefKind::Table);
    let reading = opened(&source, "user");
    let content = reading.get(ObjectId::new(3, 0)).unwrap().clone();
    assert!(content.as_stream().unwrap().data.at().is_some());
    let catalog = catalog();
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let given = |at: u32| {
        [
            (ObjectId::new(1, 0), write::Body::from(&catalog)),
            (ObjectId::new(at, 0), write::Body::from(&content)),
        ]
    };
    let options = write::Options::DEFAULT;
    for encryptor in [None, Encryptor::of(&reading).unwrap()] {
        let mut out = Vec::new();
        write::full(
            &mut out,
            given(3),
            &root,
            encryptor.as_ref(),
            Some(&reading),
            &options,
        )
        .unwrap();
        let back = read_back(&out, encryptor.is_some());
        assert_eq!(back.data(ObjectId::new(3, 0)).unwrap().as_ref(), CONTENT);
        assert_eq!(holds(&out, CONTENT), encryptor.is_none());
    }
    let other = whole(&plain, &trailer, XrefKind::Stream, None);
    let other = open(&other);
    let refusals: [(u32, Option<&dyn write::ReadFrom>); 3] =
        [(20, Some(&reading)), (3, Some(&other)), (3, None)];
    for (at, from) in refusals {
        let mut out = b"held".to_vec();
        let refused = write::full(&mut out, given(at), &root, None, from, &options);
        assert_eq!(refused, Err(Error::Placed(ObjectId::new(at, 0))));
        assert_eq!(out, b"held");
    }
}

/// A stream of another file, its data where it was written there, is
/// written from the reading given wherever its stream of that number has
/// its data at the same place: another file's bytes. Unplaced, it's
/// refused, nothing written; its data given first as its bytes, as its own
/// file's reading hands them out, it's written from them.
#[test]
fn a_stream_of_another_file_is_written_from_its_bytes_once_unplaced() {
    let stream = |data: &[u8]| Object::from(Stream::new(dict! {}, data.to_vec()));
    let (a, b) = (file(&[(3, stream(b"aaaa"))]), file(&[(3, stream(b"bbbb"))]));
    let (a, b) = (open(&a), open(&b));
    let content = a.get(ObjectId::new(3, 0)).unwrap().clone();
    let at = content.as_stream().unwrap().data.at();
    assert_eq!(
        at,
        b.get(ObjectId::new(3, 0))
            .unwrap()
            .as_stream()
            .unwrap()
            .data
            .at()
    );
    let catalog = catalog();
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let options = write::Options::DEFAULT;
    let written = |content: &Object, out: &mut Vec<u8>| {
        let bodies = [
            (ObjectId::new(1, 0), write::Body::from(&catalog)),
            (ObjectId::new(3, 0), write::Body::from(content)),
        ];
        write::full(out, bodies, &root, None, Some(&b), &options)
    };
    // As read: written from the other file's bytes, at the same place.
    let mut out = Vec::new();
    written(&content, &mut out).unwrap();
    assert_eq!(
        open(&out).data(ObjectId::new(3, 0)).unwrap().as_ref(),
        b"bbbb"
    );
    // Unplaced, it has no data to write.
    let mut unplaced = content.clone();
    unplaced.unplace();
    let mut out = b"held".to_vec();
    let refused = written(&unplaced, &mut out);
    let data = serialize::Error::Data {
        id: Some(ObjectId::new(3, 0)),
    };
    assert_eq!(refused, Err(Error::Serialize(data)));
    assert_eq!(out, b"held");
    // Its data given first as its bytes, from its own file's reading.
    let mut moved = content.clone();
    let bytes = a.data(ObjectId::new(3, 0)).unwrap().into_owned();
    moved.as_stream_mut().unwrap().set_bytes(bytes);
    moved.unplace();
    let mut out = Vec::new();
    written(&moved, &mut out).unwrap();
    assert_eq!(
        open(&out).data(ObjectId::new(3, 0)).unwrap().as_ref(),
        b"aaaa"
    );
}

/// A document built in memory is written whole, its objects at their
/// numbers, read back as built; with no `/ID`, as it had none.
#[test]
fn a_built_document_is_written_whole() {
    let mut doc = crate::Document::new(pdf_objects::version::Version::new(2, 0), Dict::new());
    let content = doc.add(Stream::new(dict! {}, b"0 0 m 9 9 l S".to_vec()));
    let pages = doc.new_id();
    let page =
        doc.add(dict! { "Type" => Object::name("Page"), "Parent" => pages, "Contents" => content });
    doc.set(
        pages,
        dict! { "Type" => Object::name("Pages"), "Kids" => vec![Object::from(page)], "Count" => 1 },
    );
    let catalog = doc.add(dict! { "Type" => Object::name("Catalog"), "Pages" => pages });
    doc.trailer.dict_mut().set("Root", catalog);
    let mut options = write::Options::DEFAULT;
    options.version = pdf_objects::version::Version::new(2, 0);
    let mut out = Vec::new();
    let written = write::document(&mut out, &doc, None, None, &options).unwrap();
    assert!(out.starts_with(b"%PDF-2.0\n"));
    assert_eq!(written.id, None);
    let pdf = open(&out);
    assert!(sound(&pdf), "{:?}", pdf.faults());
    for (id, obj) in doc.objects() {
        assert_eq!(handed(&pdf, id), unplaced(obj), "{id:?}");
    }
    assert!(!pdf.trailer().dict().has(b"ID"));
}

/// Every refusal of a whole file's and an update's writes nothing: `out`
/// is as it was, whatever the write had written before it refused.
#[test]
fn every_refusal_writes_nothing() {
    use std::sync::atomic::AtomicBool;

    let (plain, trailer) = plaintext();
    let methods = methods();
    let by_name = |name| &methods.iter().find(|m| m.name == name).unwrap().encryptor;
    let catalog = catalog();
    let nan = Object::from(dict! { "N" => f64::NAN });
    let unknown = Object::from(Stream::new(
        dict! {
            "Filter" => vec![Object::name("Crypt")],
            "DecodeParms" => vec![Object::from(dict! {
                "Type" => Object::name("CryptFilterDecodeParms"),
                "Name" => Object::name("Nonesuch"),
            })],
        },
        b"data".to_vec(),
    ));
    fn at(n: u32, o: &Object) -> (ObjectId, write::Body<'_>) {
        (ObjectId::new(n, 0), write::Body::from(o))
    }
    let stop = AtomicBool::new(true);
    let mut stopped = write::Options::DEFAULT;
    stopped.stop = Some(&stop);
    let not_packed = |_: &[u32]| vec![vec![1, 99]];
    let twice = |n: &[u32]| vec![n.to_vec(), n.to_vec()];
    fn packed<'g>(groups: &'g write::Groups<'g>) -> write::Options<'g> {
        let mut pack = write::Pack::DEFAULT;
        pack.groups = Some(groups);
        options(XrefKind::Stream, Some(pack))
    }
    let mut encrypt_at = write::Options::DEFAULT;
    encrypt_at.encrypt_at = Some(ObjectId::new(1, 0));
    /// A whole file's bodies, encryptor, options, and the refusal.
    type Whole<'a> = (
        Vec<(ObjectId, write::Body<'a>)>,
        Option<&'a Encryptor>,
        write::Options<'a>,
        Error,
    );
    let wholes: Vec<Whole<'_>> = vec![
        (
            vec![at(0, &catalog)],
            None,
            write::Options::DEFAULT,
            Error::Number(0),
        ),
        (
            vec![at(write::NUMBERS, &catalog)],
            None,
            write::Options::DEFAULT,
            Error::Number(write::NUMBERS),
        ),
        (
            vec![
                at(1, &catalog),
                (ObjectId::new(1, 1), write::Body::from(&catalog)),
            ],
            None,
            write::Options::DEFAULT,
            Error::Twice(1),
        ),
        (
            vec![at(1, &catalog)],
            Some(by_name("AES-256 created")),
            encrypt_at,
            Error::EncryptAt(1),
        ),
        (
            vec![at(1, &catalog)],
            None,
            options(XrefKind::Table, Some(write::Pack::DEFAULT)),
            Error::PackedTable,
        ),
        (
            vec![at(1, &catalog)],
            None,
            packed(&not_packed),
            Error::Group(99),
        ),
        (vec![at(1, &catalog)], None, packed(&twice), Error::Group(1)),
        (vec![at(1, &catalog)], None, stopped, Error::Stopped),
        (
            vec![at(1, &catalog), at(2, &nan)],
            None,
            write::Options::DEFAULT,
            Error::Serialize(serialize::Error::NonFinite {
                id: Some(ObjectId::new(2, 0)),
            }),
        ),
        (
            vec![at(1, &catalog), at(2, &nan)],
            None,
            packed(&|n: &[u32]| vec![n.to_vec()]),
            Error::Serialize(serialize::Error::NonFinite {
                id: Some(ObjectId::new(2, 0)),
            }),
        ),
        (
            vec![at(1, &catalog), at(2, &unknown)],
            Some(by_name("AES-128")),
            write::Options::DEFAULT,
            Error::Encrypt {
                id: ObjectId::new(2, 0),
                why: Unencryptable::Fault(Fault::Method {
                    name: b"Nonesuch".to_vec(),
                }),
            },
        ),
        (
            vec![at(1, &catalog)],
            Some(by_name("metadata in the clear")),
            write::Options::DEFAULT,
            Error::Catalog(ObjectId::new(12, 0)),
        ),
    ];
    for (given, encryptor, options, want) in wholes {
        let mut out = b"held".to_vec();
        let refused = write::full(&mut out, given, &trailer, encryptor, None, &options);
        assert_eq!(refused, Err(want.clone()), "{want}");
        assert_eq!(out, b"held", "{want}");
    }

    let file = whole(&plain, &trailer, XrefKind::Table, None);
    let reading = open(&file);
    let base = write::Base::of(&reading).unwrap();
    let rootless = write::Base::new(
        file.len(),
        base.prev,
        base.size,
        XrefKind::Table,
        Dict::new(),
    );
    let source = encrypted_by(by_name("AES-128"), &plain, &trailer, XrefKind::Table);
    let encrypted = write::Base::of(&opened(&source, "user")).unwrap();
    let aes = Encryptor::of(&opened(&source, "user")).unwrap();
    let mut last = base.clone();
    last.kind = XrefKind::Stream;
    last.size = write::NUMBERS;
    let page = &plain[3].1;
    let updates: Vec<(&write::Base, Option<&Encryptor>, write::Options<'_>, Error)> = vec![
        (&rootless, None, write::Options::DEFAULT, Error::Rootless),
        (&encrypted, None, write::Options::DEFAULT, Error::Unmatched),
        (
            &base,
            aes.as_ref(),
            write::Options::DEFAULT,
            Error::Unmatched,
        ),
        (
            &encrypted,
            Some(by_name("AES-256 created")),
            write::Options::DEFAULT,
            Error::Unmatched,
        ),
        (
            &last,
            None,
            write::Options::DEFAULT,
            Error::NoNumber(write::NUMBERS),
        ),
        (&base, None, stopped, Error::Stopped),
    ];
    for (base, encryptor, options, want) in updates {
        let mut out = file.clone();
        let given = [(PAGE, write::Body::from(page))];
        let refused = write::update(&mut out, base, given, encryptor, None, &options);
        assert_eq!(refused, Err(want.clone()), "{want}");
        assert_eq!(out, file, "{want}");
    }
}

/// An update's encryptor is its file's: another file's is refused, nothing
/// written, though its `/Encrypt` is at the same number (two of the test
/// writer's files, their `/ID`s other, under RC4, AES-128 and AES-256), or
/// direct (two files with one `/ID`, their dictionaries other), as its key
/// isn't the file's; one of another reading of the same bytes, by the
/// owner's password, writes a new object, and its update reads back by the
/// user's.
#[test]
fn an_update_under_another_file_s_encryptor_is_refused() {
    let objects = [
        (1, Body::from(dict! { "Type" => Object::name("Catalog") })),
        (2, Body::from(dict! { "Title" => lit(b"secret") })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let changed = Object::from(dict! { "Title" => lit(b"changed") });
    for kind in [Kind::Rc4By128, Kind::Aes128, Kind::Aes256] {
        let name = format!("{kind:?}");
        let mut other = settings(kind, true);
        other.id = b"another file's i";
        let a = fixture::encrypted(&settings(kind, true), &objects, root.clone());
        let b = fixture::encrypted(&other, &objects, root.clone());
        let (theirs, ours) = (encryptor_of(&b), encryptor_of(&a));
        assert_eq!(theirs.at(), ours.at(), "{name}");
        let base = write::Base::of(&opened(&a, "user")).unwrap();
        let given = [(ObjectId::new(2, 0), write::Body::from(&changed))];
        let mut out = a.clone();
        let options = &write::Options::DEFAULT;
        let refused = write::update(&mut out, &base, given.clone(), Some(&theirs), None, options);
        assert_eq!(refused, Err(Error::Unmatched), "{name}");
        assert_eq!(out, a, "{name}");
        let owner = Encryptor::of(&opened(&a, "owner")).unwrap();
        let at = ObjectId::new(base.size, 0);
        let given = [(at, write::Body::from(&changed))];
        write::update(&mut out, &base, given, owner.as_ref(), None, options).unwrap();
        assert_eq!(value(&opened(&out, "user"), at), changed, "{name}");
    }
    let catalog = Object::from(dict! { "Type" => Object::name("Catalog"), "Lang" => lit(b"en") });
    let a = source(dictionary_of(Kind::Aes128, true), true);
    let b = source(dictionary_of(Kind::Aes128, false), true);
    let theirs = encryptor_of(&b);
    assert!(theirs.direct());
    let reading = opened(&a, "user");
    let bases = [
        write::Base::of(&reading).unwrap(),
        write::Base::new(
            a.len(),
            newest(&reading).0,
            size(&reading),
            XrefKind::Table,
            reading.trailer().dict().clone(),
        ),
    ];
    for base in bases {
        let mut out = a.clone();
        let given = [(ObjectId::new(1, 0), write::Body::from(&catalog))];
        let options = &write::Options::DEFAULT;
        let refused = write::update(&mut out, &base, given, Some(&theirs), None, options);
        assert_eq!(refused, Err(Error::Unmatched));
        assert_eq!(out, a);
    }
}

/// An update's encryptor is matched to its file by the file's key too, by a
/// check of it (pdf-crypt's `KeyCheck`) that `Base::of` keeps: another
/// file's, its `/Encrypt` at the same number and its `/ID[0]` the same, is
/// refused though the base is told its dictionary (`Base::encryption`),
/// under RC4, AES-128 and AES-256, as its key is another; while the
/// encryptor of a reading of the same file by the owner's password, and a
/// clone, have the key.
#[test]
fn an_update_is_matched_to_its_file_by_the_key() {
    let objects = [
        (1, Body::from(dict! { "Type" => Object::name("Catalog") })),
        (2, Body::from(dict! { "Title" => lit(b"secret") })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let changed = Object::from(dict! { "Title" => lit(b"changed") });
    let given = [(ObjectId::new(2, 0), write::Body::from(&changed))];
    let options = &write::Options::DEFAULT;
    for kind in [Kind::Rc4By128, Kind::Aes128, Kind::Aes256] {
        let name = format!("{kind:?}");
        let mut other = settings(kind, true);
        other.owner = b"another owner";
        let a = fixture::encrypted(&settings(kind, true), &objects, root.clone());
        let b = fixture::encrypted(&other, &objects, root.clone());
        let (theirs, ours) = (encryptor_of(&b), encryptor_of(&a));
        assert_eq!(theirs.at(), ours.at(), "{name}");
        assert_eq!(theirs.first_id(), ours.first_id(), "{name}");
        let mut base = write::Base::of(&opened(&a, "user")).unwrap();
        let key = base.key.clone().unwrap();
        assert!(ours.has_key(&key) && ours.clone().has_key(&key), "{name}");
        let by_owner = Encryptor::of(&opened(&a, "owner")).unwrap().unwrap();
        assert!(by_owner.has_key(&key), "{name}");
        assert!(!theirs.has_key(&key), "{name}");
        // Told their dictionary, the base is theirs in all but the key.
        base.encryption = Some(theirs.dictionary().clone());
        let mut out = a.clone();
        let refused = write::update(&mut out, &base, given.clone(), Some(&theirs), None, options);
        assert_eq!(refused, Err(Error::Unmatched), "{name}");
        assert_eq!(out, a, "{name}");
    }
}

/// Of a file whose `/UE` is made to wrap another key than its `/OE`, a
/// reading by the user's password and one by the owner's, which its
/// dictionary and `/ID[0]` can't tell apart, are each refused the other's
/// base by the key's check, nothing written, and each written under its
/// own, read back by its password.
#[test]
fn an_update_by_one_password_isnt_taken_for_the_other_s_key() {
    let options = &write::Options::DEFAULT;
    // /UE wrapping another key: by the user's password, the file opens by
    // that one, which /Perms doesn't confirm; by the owner's, by the file's.
    let mut dict = dictionary_of(Kind::Aes256, true);
    let Some(Value::String(Str::Bytes(ue), _)) = dict.get(b"UE").map(Object::value) else {
        panic!("/UE is a string");
    };
    let mut ue = ue.to_vec();
    ue[0] ^= 1;
    dict.set("UE", Object::new(Value::String(Str::bytes(ue), None)));
    let file = source(dict, false);
    let readings = [
        ("user", opened(&file, "user")),
        ("owner", opened(&file, "owner")),
    ];
    let unconfirmed = |reading: &Reading<Arc<[u8]>>| matches!(reading.encryption(), Encryption::Opened { faults, .. } if faults == &[Fault::Unconfirmed]);
    assert!(unconfirmed(&readings[0].1) && !unconfirmed(&readings[1].1));
    let catalog = Object::from(dict! { "Type" => Object::name("Catalog"), "Lang" => lit(b"en") });
    for (by, reading) in &readings {
        let base = write::Base::of(reading).unwrap();
        for (with, other) in &readings {
            let encryptor = Encryptor::of(other).unwrap().unwrap();
            let mut out = file.clone();
            let given = [(ObjectId::new(1, 0), write::Body::from(&catalog))];
            let written = write::update(&mut out, &base, given, Some(&encryptor), None, options);
            match by == with {
                true => {
                    written.unwrap().unwrap();
                    let back = opened(&out, by);
                    assert_eq!(value(&back, ObjectId::new(1, 0)), catalog, "{by}");
                }
                false => {
                    assert_eq!(written, Err(Error::Unmatched), "{by} by {with}'s");
                    assert_eq!(out, file, "{by} by {with}'s");
                }
            }
        }
    }
}

/// A base described by hand (`Base::new`) of a file whose direct
/// `/Encrypt` has a `/UE` made to wrap another key than its `/OE` has no
/// check of the file's key, so an update after it takes the encryptor of a
/// reading by either password, whose dictionary and `/ID[0]` are the
/// file's; given the user's reading's check (`Base::keyed`), the owner's is
/// refused, nothing written, and the user's taken.
#[test]
fn a_base_by_hand_is_matched_by_the_key_it_is_given() {
    let options = &write::Options::DEFAULT;
    let mut dict = dictionary_of(Kind::Aes256, true);
    let Some(Value::String(Str::Bytes(ue), _)) = dict.get(b"UE").map(Object::value) else {
        panic!("/UE is a string");
    };
    let mut ue = ue.to_vec();
    ue[0] ^= 1;
    dict.set("UE", Object::new(Value::String(Str::bytes(ue), None)));
    let file = source(dict, true);
    let (user, owner) = (opened(&file, "user"), opened(&file, "owner"));
    let checked = write::Base::of(&user).unwrap().key.unwrap();
    let by_hand = || {
        let (prev, xref) = newest(&user);
        let trailer = user.trailer().dict().clone();
        write::Base::new(file.len(), prev, size(&user), xref, trailer)
    };
    let catalog = Object::from(dict! { "Type" => Object::name("Catalog"), "Lang" => lit(b"en") });
    let given = [(ObjectId::new(1, 0), write::Body::from(&catalog))];
    let (ours, theirs) = (encryptor_of(&file), Encryptor::of(&owner).unwrap().unwrap());
    let mut out = file.clone();
    let written = write::update(
        &mut out,
        &by_hand(),
        given.clone(),
        Some(&theirs),
        None,
        options,
    );
    assert!(written.is_ok());
    let keyed = by_hand().keyed(checked);
    let mut out = file.clone();
    let refused = write::update(
        &mut out,
        &keyed,
        given.clone(),
        Some(&theirs),
        None,
        options,
    );
    assert_eq!(refused, Err(Error::Unmatched));
    assert_eq!(out, file);
    write::update(&mut out, &keyed, given, Some(&ours), None, options).unwrap();
    assert_eq!(value(&opened(&out, "user"), ObjectId::new(1, 0)), catalog);
}

/// A base described by hand (`Base::new`) of a file whose `/Encrypt` is a
/// reference knows neither the dictionary stored there nor the file's key,
/// so an update after it is refused, nothing written, until
/// `Base::encryption` is set: then the file's encryptor writes a new object,
/// at a number past the file's, read back by the user's password, and
/// another file's, its `/Encrypt` at the same number and its `/ID[0]` the
/// same, is refused by the dictionary. Under RC4, AES-128 and AES-256.
#[test]
fn a_base_by_hand_of_a_dictionary_at_a_number_takes_an_update_once_told_it() {
    let objects = [
        (1, Body::from(dict! { "Type" => Object::name("Catalog") })),
        (2, Body::from(dict! { "Title" => lit(b"secret") })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let changed = Object::from(dict! { "Title" => lit(b"changed") });
    let options = &write::Options::DEFAULT;
    for kind in [Kind::Rc4By128, Kind::Aes128, Kind::Aes256] {
        let name = format!("{kind:?}");
        let mut other = settings(kind, true);
        other.owner = b"another owner";
        let a = fixture::encrypted(&settings(kind, true), &objects, root.clone());
        let theirs = encryptor_of(&fixture::encrypted(&other, &objects, root.clone()));
        let ours = encryptor_of(&a);
        let reading = opened(&a, "user");
        let (prev, xref) = newest(&reading);
        let trailer = reading.trailer().dict().clone();
        let at = ObjectId::new(size(&reading), 0);
        let given = [(at, write::Body::from(&changed))];
        let mut base = write::Base::new(a.len(), prev, size(&reading), xref, trailer);
        assert!(base.encryption.is_none(), "{name}");
        let mut out = a.clone();
        let refused = write::update(&mut out, &base, given.clone(), Some(&ours), None, options);
        assert_eq!(refused, Err(Error::Unmatched), "{name}");
        assert_eq!(out, a, "{name}");
        base.encryption = Some(ours.dictionary().clone());
        let refused = write::update(&mut out, &base, given.clone(), Some(&theirs), None, options);
        assert_eq!(refused, Err(Error::Unmatched), "{name}");
        assert_eq!(out, a, "{name}");
        write::update(&mut out, &base, given.clone(), Some(&ours), None, options).unwrap();
        let back = opened(&out, "user");
        assert_eq!(value(&back, at), changed, "{name}");
    }
}

/// An encrypted file's direct `/Info`, whose strings a trailer holds in the
/// clear, is written as an object at a fresh number, past every number the
/// file read lists, encrypted, the trailer naming it: whole, under the
/// file's own encryption (a table, a stream, packed) and under a new one,
/// and in an update, whose own trailer names it while the earlier one stays
/// as it was. Read back, it's the dictionary it was, and its strings are in
/// the clear nowhere the write wrote. In the clear, it stays direct.
#[test]
fn a_direct_info_is_written_encrypted_as_an_object() {
    use chacha20::ChaCha20Rng;

    let objects = [
        (1, Body::from(dict! { "Type" => Object::name("Catalog") })),
        (2, Body::from(dict! { "Title" => lit(b"a page") })),
    ];
    let info = Object::from(dict! { "Title" => lit(TITLE), "Producer" => lit(b"a producer") });
    let root = dict! { "Root" => ObjectId::new(1, 0), "Info" => info.clone() };
    let prepared = Password("new").prepared().unwrap();
    let mut rng = ChaCha20Rng::seed_from_u64(40);
    let created = Encryptor::create_with(&Protection::new(&prepared), &mut rng).unwrap();
    // The trailer's /Info of `back`, an object at a number past `past`.
    let moved = |back: &Reading<Arc<[u8]>>, past: u32, name: &str| {
        let at = (back.trailer().dict().get(b"Info"))
            .and_then(Object::as_reference)
            .unwrap_or_else(|| panic!("{name}: /Info is direct"));
        assert!(at.number >= past, "{name}: {at:?}");
        assert_eq!(unplaced(&value(back, at)), info, "{name}");
    };
    for kind in [Kind::Rc4By128, Kind::Aes128, Kind::Aes256] {
        let name = format!("{kind:?}");
        let source = fixture::encrypted(&settings(kind, true), &objects, root.clone());
        assert!(holds(&source, TITLE), "{name}: in the clear in the trailer");
        let reading = opened(&source, "user");
        let doc = reading.to_document().unwrap();
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let past = size(&reading);
        let layouts = [
            (XrefKind::Table, None),
            (XrefKind::Stream, None),
            (XrefKind::Stream, Some(write::Pack::DEFAULT)),
        ];
        for (layout, pack) in layouts {
            let name = format!("{name}, {layout:?}, packed {}", pack.is_some());
            let options = options(layout, pack);
            for (by, encryptor, password) in [("own", &own, "user"), ("new", &created, "new")] {
                let name = format!("{name}, {by}");
                let mut out = Vec::new();
                write::document(&mut out, &doc, Some(encryptor), Some(&reading), &options).unwrap();
                assert!(!in_clear(&out, TITLE), "{name}");
                let back = opened(&out, password);
                assert!(sound(&back), "{name}: {:?}", back.faults());
                moved(&back, if by == "own" { past } else { 3 }, &name);
            }
        }
        // An update: its own trailer names the object; the earlier one is
        // as it was. Its page's string is the one the file has, which under
        // RC4 is no new plaintext, the reading given.
        let base = write::Base::of(&reading).unwrap();
        let page = Object::from(dict! { "Title" => lit(b"a page"), "Rotate" => 90 });
        let given = [(ObjectId::new(2, 0), write::Body::from(&page))];
        let mut out = source.clone();
        let options = write::Options::DEFAULT;
        let from: Option<&dyn write::ReadFrom> = Some(&reading);
        let written = (write::update(&mut out, &base, given, Some(&own), from, &options))
            .unwrap()
            .unwrap();
        assert!(!in_clear(&out[source.len()..], TITLE), "{name}: the update");
        assert_eq!(&out[..source.len()], &source[..], "{name}: the file before");
        let back = opened(&out, "user");
        assert!(sound(&back), "{name}: {:?}", back.faults());
        moved(&back, past, &format!("{name}, updated"));
        assert!(
            written
                .base
                .trailer
                .get(b"Info")
                .unwrap()
                .as_reference()
                .is_some()
        );
    }
    // A whole file that drops the file's last object, past the encryption
    // dictionary, writes its /Info past that number too, which was under the
    // file's key, and under RC4 its keystream.
    let (mut plain, mut trailer) = plaintext();
    plain.push((50, Object::from(dict! { "Note" => lit(b"dropped") })));
    trailer.set("Info", info.clone());
    for method in methods()
        .iter()
        .filter(|m| ["RC4-128", "AES-128"].contains(&m.name))
    {
        let source = encrypted_by(&method.encryptor, &plain, &trailer, XrefKind::Table);
        let reading = opened(&source, "user");
        let doc = reading.to_document().unwrap();
        let own = Encryptor::of(&reading).unwrap().unwrap();
        assert_eq!(own.at(), Some(ObjectId::new(ENCRYPT, 0)), "{}", method.name);
        let left = write::encryption_objects(&doc, Some(&own));
        let bodies = write::bodies(&doc).filter(|(id, _)| id.number != 50 && !left.contains(id));
        let (mut out, options) = (Vec::new(), write::Options::DEFAULT);
        write::full(
            &mut out,
            bodies,
            doc.trailer.dict(),
            Some(&own),
            Some(&reading),
            &options,
        )
        .unwrap();
        let back = opened(&out, "user");
        assert!(sound(&back), "{}: {:?}", method.name, back.faults());
        moved(&back, 51, method.name);
    }
    // In the clear, the trailer's /Info is written as it is.
    let (plain, trailer) = plaintext();
    let mut trailer = trailer;
    trailer.set("Info", info.clone());
    let file = whole(&plain, &trailer, XrefKind::Table, None);
    let back = open(&file);
    assert_eq!(back.trailer().dict().get(b"Info").map(unplaced), Some(info));
}

/// Under a new encryption that encrypts metadata, the document's metadata
/// stream is encrypted as its `/EncryptMetadata` says: its own `/Crypt`
/// filter that would leave it in the clear, `/Identity` by name or by
/// default, as the one filter or before `/FlateDecode`, is taken out of
/// `/Filter` and `/DecodeParms` as it's written, and it reads back as it
/// was. Another stream's own `/Identity` is kept, its data in the clear; so
/// is the metadata stream's under a new encryption that doesn't encrypt
/// metadata, and under a reading's own encryption.
#[test]
fn a_new_encryption_drops_the_metadata_streams_own_identity_crypt() {
    use chacha20::ChaCha20Rng;

    let r = Object::reference;
    let crypt = || Object::name("Crypt");
    let identity = || {
        Object::from(dict! {
            "Type" => Object::name("CryptFilterDecodeParms"),
            "Name" => Object::name("Identity"),
        })
    };
    let shapes: [(&str, Dict, Vec<u8>); 3] = [
        (
            "by name",
            dict! { "Filter" => crypt(), "DecodeParms" => identity() },
            XMP.to_vec(),
        ),
        (
            "by default",
            dict! { "Filter" => vec![crypt()] },
            XMP.to_vec(),
        ),
        (
            "before /FlateDecode",
            dict! {
                "Filter" => vec![crypt(), Object::name("FlateDecode")],
                "DecodeParms" => vec![identity(), Object::null()],
            },
            fixture::zlib(XMP),
        ),
    ];
    let kept = || {
        let mut dict = dict! { "Filter" => vec![crypt()], "DecodeParms" => vec![identity()] };
        dict.set("Type", Object::name("Note"));
        Object::from(Stream::new(dict, OWN_IDENTITY.to_vec()))
    };
    let prepared = Password("new").prepared().unwrap();
    for (shape, filters, data) in shapes {
        let mut dict = filters.clone();
        dict.set("Type", Object::name("Metadata"));
        dict.set("Subtype", Object::name("XML"));
        let objects = vec![
            (
                1,
                Object::from(
                    dict! { "Type" => Object::name("Catalog"), "Metadata" => r(2), "Note" => r(3) },
                ),
            ),
            (2, Object::from(Stream::new(dict, data))),
            (3, kept()),
        ];
        let trailer = dict! { "Root" => r(1) };
        let file = whole(&objects, &trailer, XrefKind::Table, None);
        let reading = open(&file);
        let doc = reading.to_document().unwrap();
        for encrypt_metadata in [true, false] {
            let name = format!("{shape}, /EncryptMetadata {encrypt_metadata}");
            let mut protection = Protection::new(&prepared);
            protection.encrypt_metadata = encrypt_metadata;
            let mut rng = ChaCha20Rng::seed_from_u64(41);
            let created = Encryptor::create_with(&protection, &mut rng).unwrap();
            let mut out = Vec::new();
            let options = write::Options::DEFAULT;
            write::document(&mut out, &doc, Some(&created), Some(&reading), &options).unwrap();
            let back = opened(&out, "new");
            assert!(sound(&back), "{name}: {:?}", back.faults());
            let metadata = back.get(ObjectId::new(2, 0)).unwrap().as_stream().unwrap();
            let own = crate::filter::crypt_filter(&metadata.dict, None);
            assert_eq!(
                own.is_none(),
                encrypt_metadata,
                "{name}: {:?}",
                metadata.dict
            );
            assert_eq!(holds(&out, XMP), !encrypt_metadata, "{name}");
            assert_eq!(
                back.decoded_within(ObjectId::new(2, 0), usize::MAX)
                    .unwrap(),
                XMP,
                "{name}"
            );
            // Another stream's own /Identity: as it was.
            let note = back.get(ObjectId::new(3, 0)).unwrap().as_stream().unwrap();
            assert!(
                crate::filter::crypt_filter(&note.dict, None).is_some(),
                "{name}"
            );
            assert!(holds(&out, OWN_IDENTITY), "{name}");
        }
    }
    // Under a reading's own encryption, as it was read.
    let method = (methods().into_iter())
        .find(|m| m.name == "AES-128")
        .unwrap();
    let (_, filters, data) = (
        "by name",
        dict! { "Filter" => crypt(), "DecodeParms" => identity() },
        XMP.to_vec(),
    );
    let mut dict = filters;
    dict.set("Type", Object::name("Metadata"));
    dict.set("Subtype", Object::name("XML"));
    let objects = vec![
        (
            1,
            Object::from(dict! { "Type" => Object::name("Catalog"), "Metadata" => r(2) }),
        ),
        (2, Object::from(Stream::new(dict, data))),
    ];
    let id = Object::hex(ID);
    let trailer = dict! { "Root" => r(1), "ID" => vec![id.clone(), id] };
    let source = encrypted_by(&method.encryptor, &objects, &trailer, XrefKind::Table);
    assert!(
        holds(&source, XMP),
        "left in the clear by its own /Identity"
    );
    let reading = opened(&source, "user");
    let doc = reading.to_document().unwrap();
    let own = Encryptor::of(&reading).unwrap().unwrap();
    let mut out = Vec::new();
    write::document(
        &mut out,
        &doc,
        Some(&own),
        Some(&reading),
        &write::Options::DEFAULT,
    )
    .unwrap();
    let back = opened(&out, "user");
    let metadata = back.get(ObjectId::new(2, 0)).unwrap().as_stream().unwrap();
    assert!(crate::filter::crypt_filter(&metadata.dict, None).is_some());
    assert!(holds(&out, XMP));
}

/// `write::encryption` writes what pdf-crypt's values say, so that
/// `read::encryption` of what it writes is the values: of each committed
/// file qpdf encrypted, the test writer's every kind with and without
/// `/EncryptMetadata`, a new file's, and values naming their crypt filters
/// otherwise (two, one without `/CFM`, strings and streams by each), or
/// none, or without `/Filter`; with and without a crypt filter's
/// `/Length`. A new file's dictionary, and the test writer's, are the bytes
/// they were (their SHA-256 pinned).
#[test]
fn the_encryption_dictionary_is_written_as_its_values_say() {
    use chacha20::ChaCha20Rng;

    let read_back = |dict: &Dict| read::encryption(dict, &mut |_| None);
    let mut all: Vec<(String, pdf_crypt::Dictionary)> = Vec::new();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files");
    let mut files: Vec<_> = (std::fs::read_dir(dir).unwrap())
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    for path in &files {
        let file = std::fs::read(path).unwrap();
        let reading = opened(&file, "");
        let Some(stored) = reading.stored() else {
            continue;
        };
        let values = read::encryption(&stored.dict, &mut |id| {
            reading.get(id).ok().map(Cow::Borrowed)
        });
        all.push((path.display().to_string(), values));
    }
    assert_eq!(all.len(), 6, "the encrypted files");
    for kind in [
        Kind::Rc4By40,
        Kind::Rc4By128,
        Kind::Aes128,
        Kind::Aes256R5,
        Kind::Aes256,
    ] {
        for metadata in [true, false] {
            all.push((
                format!("{kind:?}, {metadata}"),
                writer::dictionary(&settings(kind, metadata)),
            ));
        }
    }
    let prepared = Password("user").prepared().unwrap();
    let (_, created) = writer::create(
        &Protection::new(&prepared),
        &mut ChaCha20Rng::seed_from_u64(36),
    )
    .unwrap();
    all.push(("created".into(), created.clone()));
    let mut named = writer::dictionary(&settings(Kind::Aes128, true));
    named.crypt_filters = vec![
        pdf_crypt::CryptFilter::default(),
        pdf_crypt::CryptFilter::default(),
    ];
    (named.crypt_filters[0].name, named.crypt_filters[0].method) =
        (b"Strings".to_vec(), Some(b"AESV2".to_vec()));
    named.crypt_filters[1].name = b"Unsaid".to_vec();
    (named.stm_f, named.str_f) = (Some(b"Unsaid".to_vec()), Some(b"Strings".to_vec()));
    all.push(("named otherwise".into(), named.clone()));
    let mut none = named.clone();
    (none.crypt_filters, none.stm_f, none.str_f) = (Vec::new(), None, None);
    none.filter = Vec::new();
    all.push(("no crypt filter, no /Filter".into(), none));
    for (name, values) in &all {
        for length in [None, Some(16)] {
            let written = write::encryption(values, length);
            assert_eq!(read_back(&written), *values, "{name}, {length:?}");
        }
    }
    let written = write::encryption(&named, None);
    let filters = written.get(b"CF").and_then(Object::as_dict).unwrap();
    let names: Vec<&[u8]> = filters.iter().map(|(name, _)| name).collect();
    assert_eq!(names, [&b"Strings"[..], b"Unsaid"]);
    assert!(
        !filters
            .get(b"Unsaid")
            .unwrap()
            .as_dict()
            .unwrap()
            .has(b"CFM")
    );
    // The bytes they were.
    let digest = |dict: &Dict| -> String {
        (Sha256::digest(as_written(dict)).iter())
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let mut protection = Protection::new(&prepared);
    protection.encrypt_metadata = false;
    let (_, unencrypted) =
        writer::create(&protection, &mut ChaCha20Rng::seed_from_u64(37)).unwrap();
    let pinned = [
        (
            write::encryption(&created, Some(32)),
            "65b7baab42fd4cbb7d7739dcaabc315efd8d445209f0717ace93ea00538d17ed",
        ),
        (
            write::encryption(&unencrypted, Some(32)),
            "4042fd79199b5056a6af3d434e228519df90497840be5c6a4073440f863433e5",
        ),
        (
            dictionary_of(Kind::Rc4By40, true),
            "361868f3b4a25b9a1aa68d4189eecc903eec1e1ca762282f48a53061c2d41fe3",
        ),
        (
            dictionary_of(Kind::Rc4By128, true),
            "af02398bfb684c770d501dc2764a9807654925117068127b4e5287c40acf602e",
        ),
        (
            dictionary_of(Kind::Aes128, true),
            "d8a64100bf2c04cd4e8f68b4c50c61dedc70810b31c1a722d27d890ba5713e3f",
        ),
        (
            dictionary_of(Kind::Aes128, false),
            "f772a3958f3cbd56607d2498d0b2048a97307c6856d0d8a72097afd976074984",
        ),
        (
            dictionary_of(Kind::Aes256R5, true),
            "a7fac63b97869a043f393ef67de3507065b7877cacb518464d5f595fdd064ed9",
        ),
        (
            dictionary_of(Kind::Aes256R5, false),
            "7faccbffeac87cdaf1c10f24b1e5da39009d1cbac431595dc560a7542b029ece",
        ),
        (
            dictionary_of(Kind::Aes256, true),
            "73aacb90c155ac27dfec391401e149f2e80a52b1ba9c4effefbda57d3c931c31",
        ),
        (
            dictionary_of(Kind::Aes256, false),
            "b65b6a8ded96d9dd5c7e9bcef8ac6f5362526905268ed599ad17d11b61a18ee6",
        ),
    ];
    for (i, (dict, want)) in pinned.iter().enumerate() {
        assert_eq!(digest(dict), *want, "{i}");
    }
}

/// What an encryption dictionary refers to is read before a reader has a
/// key, so a packed write leaves it out of its object streams, which are
/// encrypted: here `/CF`, a reference to object 41.
#[test]
fn an_encryption_dictionary_s_objects_stay_out_of_object_streams() {
    let mut dict = dictionary_of(Kind::Aes128, true);
    let filters = dict.remove(b"CF").unwrap();
    dict.set("CF", Object::reference(41));
    let id = Object::hex(ID);
    let trailer = dict! { "Root" => Object::reference(1), "ID" => vec![id.clone(), id] };
    // Objects 1, 40 and 41, listed in runs, so that none is listed free.
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut at = Vec::new();
    let objects = [
        (1, catalog()),
        (ENCRYPT, Object::from(dict)),
        (41, filters.clone()),
    ];
    for (num, obj) in &objects {
        at.push(serialize::indirect(&mut out, ObjectId::new(*num, 0), obj).unwrap());
    }
    let mut source_trailer = trailer.clone();
    source_trailer.set("Encrypt", Object::reference(ENCRYPT));
    source_trailer.set("Size", 42);
    let xref = out.len();
    let table = format!(
        "xref\n0 2\n0000000000 65535 f \n{:010} 00000 n \n40 2\n{:010} 00000 n \n{:010} 00000 n \ntrailer\n",
        at[0], at[1], at[2]
    );
    out.extend_from_slice(table.as_bytes());
    serialize::write(&mut out, &Object::from(source_trailer)).unwrap();
    out.extend_from_slice(format!("\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    let encryptor = encryptor_of(&out);
    assert!(encryptor.dictionary_object(ObjectId::new(41, 0)));
    // By its shape alone, it may go in one.
    assert!(write::packable(ObjectId::new(41, 0), &filters));

    let (mut plain, trailer) = plaintext();
    plain.push((41, filters));
    let bytes = whole_packed(&plain, &trailer, Some(&encryptor), None);
    let pdf = opened(&bytes, "user");
    assert!(matches!(pdf.encryption(), Encryption::Opened { .. }));
    assert!(sound(&pdf), "{:?}", pdf.faults());
    let xref = pdf.facts().max_stream.unwrap();
    let (_, _, got) = rows(&pdf, ObjectId::new(xref, 0));
    assert_eq!(got[41][0], 1, "on its own");
    assert_eq!(got[13][0], 2, "the Info dictionary is packed");
    assert_reads_to(&plain, &bytes, true, "/CF by reference");
}

/// A file whose earlier revision named another encryption dictionary, an
/// object the reader leaves in the clear as one, written whole: the file
/// written has one section, whose `/Encrypt` is the newest's alone, so the
/// earlier one is written encrypted, as any object is, and reads back as
/// it was; updated, it stays in the clear, as its file names it still.
#[test]
fn an_earlier_revision_s_encryption_dictionary_is_written_whole_as_any_object() {
    let dict = dictionary_of(Kind::Aes128, true);
    let mut file = source(dict.clone(), false);
    let earlier = open(&file);
    let base = write::Base::of(&earlier).unwrap();
    // An update that names the same dictionary, again, as object 41.
    let mut section = Section::append(base.size, 0);
    let pos = serialize::indirect(&mut file, ObjectId::new(41, 0), &Object::from(dict)).unwrap();
    section.insert(
        41,
        Entry::InUse {
            offset: pos,
            generation: 0,
        },
    );
    let mut trailer = base.trailer.clone();
    trailer.set("Prev", base.prev as i64);
    trailer.set("Encrypt", Object::reference(41));
    let pos = file.len();
    section.table(&mut file, trailer, pos).unwrap();

    let reading = opened(&file, "user");
    assert!(matches!(reading.encryption(), Encryption::Opened { .. }));
    let was = value(&reading, ObjectId::new(ENCRYPT, 0));
    let doc = reading.to_document().unwrap();
    let encryptor = Encryptor::of(&reading).unwrap();
    assert_eq!(
        encryptor.as_ref().and_then(Encryptor::at),
        Some(ObjectId::new(41, 0))
    );
    let mut whole = Vec::new();
    let options = write::Options::DEFAULT;
    write::document(
        &mut whole,
        &doc,
        encryptor.as_ref(),
        Some(&reading),
        &options,
    )
    .unwrap();
    let back = opened(&whole, "user");
    assert!(sound(&back), "{:?}", back.faults());
    assert_eq!(
        value(&back, ObjectId::new(ENCRYPT, 0)),
        was,
        "the earlier dictionary as it was"
    );
    // Its strings encrypted: what was in the clear isn't, as written.
    let o = |pdf: &Reading<Arc<[u8]>>| {
        pdf.get(ObjectId::new(ENCRYPT, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"O")
            .cloned()
    };
    let written = |bytes: &[u8]| {
        let locked = open(bytes);
        o(&locked).and_then(|o| match o.into_value() {
            Value::String(Str::Encrypted(bytes) | Str::Bytes(bytes), _) => Some(bytes),
            _ => None,
        })
    };
    assert_ne!(written(&whole), written(&file));

    // An update after the file keeps naming it, so leaves it in the clear.
    let base = write::Base::of(&reading).unwrap();
    let mut updated = file.clone();
    let given = [(ObjectId::new(ENCRYPT, 0), write::Body::from(&was))];
    write::update(
        &mut updated,
        &base,
        given,
        encryptor.as_ref(),
        None,
        &options,
    )
    .unwrap();
    let back = opened(&updated, "user");
    assert_eq!(value(&back, ObjectId::new(ENCRYPT, 0)), was);
    let mut clear = Vec::new();
    serialize::indirect(&mut clear, ObjectId::new(ENCRYPT, 0), &was).unwrap();
    assert!(holds(&updated[file.len()..], &clear), "written as it is");
}

/// A file whose trailer's `/Encrypt` is null isn't encrypted (ISO 32000-2,
/// 7.3.9: a null is no entry), so an update after it is written with no
/// encryption, and none is said of it.
#[test]
fn an_update_after_a_null_encrypt_is_unencrypted() {
    let (plain, mut trailer) = plaintext();
    trailer.set("Encrypt", Object::null());
    let file = whole(&plain, &trailer, XrefKind::Table, None);
    let mut nulled = file.clone();
    // The writer leaves /Encrypt out; a writer that doesn't writes it null.
    let at = (nulled.windows(8).rposition(|w| w == b"trailer\n")).unwrap() + 8;
    nulled.splice(at + 2..at + 2, b"/Encrypt null".iter().copied());
    let reading = open(&nulled);
    assert_eq!(reading.encryption(), &Encryption::None);
    assert!(
        reading
            .trailer()
            .dict()
            .get(b"Encrypt")
            .is_some_and(Object::is_null)
    );
    let base = write::Base::of(&reading).unwrap();
    let mut out = nulled.clone();
    let given = [(PAGE, write::Body::from(&plain[3].1))];
    write::update(&mut out, &base, given, None, None, &write::Options::DEFAULT).unwrap();
    let back = open(&out);
    assert!(sound(&back), "{:?}", back.faults());
    assert!(!back.trailer().dict().has(b"Encrypt"));
}

/// A reference to an object that isn't there reads as null (ISO 32000-2,
/// 7.3.10), and stays so: the writer's own objects (the object streams,
/// the cross-reference stream, a new encryption dictionary) pass over the
/// numbers what it writes refers to and doesn't hold, a trailer's
/// reference among them, which would otherwise come to name the
/// cross-reference stream itself.
#[test]
fn a_reference_to_no_object_names_none_of_the_writer_s_own() {
    use chacha20::ChaCha20Rng;

    let mut objects = numbered();
    let gone = vec![Object::reference(260), Object::reference(261)];
    objects[4].1.as_dict_mut().unwrap().set("Gone", gone);
    let trailer = dict! { "Root" => ObjectId::new(1, 0), "Missing" => Object::reference(262) };
    let bytes = whole_packed(&objects, &trailer, None, None);
    let pdf = open(&bytes);
    assert!(sound(&pdf), "{:?}", pdf.faults());
    assert_eq!(
        object_streams_of(&pdf),
        [
            ObjectId::new(263, 0),
            ObjectId::new(264, 0),
            ObjectId::new(265, 0)
        ]
    );
    assert_eq!(pdf.facts().max_stream, Some(266));
    for n in 260..263 {
        assert!(pdf.get(ObjectId::new(n, 0)).is_err(), "{n} is no object");
    }
    // A new encryption's dictionary, past every object, passes over them
    // too.
    let mut rng = ChaCha20Rng::seed_from_u64(11);
    let prepared = Password("user").prepared().unwrap();
    let created = Encryptor::create_with(&Protection::new(&prepared), &mut rng).unwrap();
    let mut out = Vec::new();
    let options = write::Options::DEFAULT;
    write::full(
        &mut out,
        bodies(&objects),
        &trailer,
        Some(&created),
        None,
        &options,
    )
    .unwrap();
    let pdf = opened(&out, "user");
    let encrypt = pdf
        .trailer()
        .dict()
        .get(b"Encrypt")
        .and_then(Object::as_reference);
    assert_eq!(encrypt, Some(ObjectId::new(263, 0)));
    // And an update's cross-reference stream.
    let file = whole(&objects, &trailer, XrefKind::Stream, None);
    let reading = open(&file);
    let base = write::Base::of(&reading).unwrap();
    assert_eq!(base.size, 264);
    let mut catalog = objects[0].1.clone();
    catalog
        .as_dict_mut()
        .unwrap()
        .set("Later", Object::reference(264));
    let mut updated = file.clone();
    let given = [(ObjectId::new(1, 0), write::Body::from(&catalog))];
    let written = write::update(&mut updated, &base, given, None, None, &options)
        .unwrap()
        .unwrap();
    assert!(
        written.section.get(265).is_some(),
        "past 264, which the catalog names"
    );
    let pdf = open(&updated);
    assert!(sound(&pdf), "{:?}", pdf.faults());
    assert!(pdf.get(ObjectId::new(264, 0)).is_err());
}

// Copies (`write::Body::Read`): an object as read, written as the bytes
// it was read from where the rules for a copy hold, each rule's test
// failing without it.

/// Objects spelled as a writer other than this one spells them, which this
/// one writes otherwise: odd spacing, a real `1.50`, a hex string, a
/// comment; and a stream, its `/Length` a number, its data as long.
const SPELLED: [(u32, &[u8]); 6] = [
    (1, b"<</Type /Catalog  /Pages 2 0 R>>"),
    (2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>"),
    (
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /UserUnit 1.50 /Resources <<>> /Contents 6 0 R>>",
    ),
    (4, b"<48656C6C6F>"),
    (5, b"[ 1   2 % a comment\n 3 ]"),
    (6, b"<</Length 11>>\nstream\n0 0 m 1.5 l\nendstream"),
];

/// `objects`, [`SPELLED`]'s or others, as a file with a table, its trailer
/// `/Root 1 0 R`.
fn spelled_as(objects: &[(u32, &[u8])]) -> Vec<u8> {
    let size = objects.iter().map(|(n, _)| n + 1).max().unwrap_or(1);
    fixture::assembled("1.7", objects, &format!("<< /Size {size} /Root 1 0 R >>"))
}

/// [`SPELLED`] as a file.
pub(crate) fn spelled() -> Vec<u8> {
    spelled_as(&SPELLED)
}

/// Whether object `id`, which `record` says `reading` read, is in `out` as
/// the bytes it was read from, where `written` lists it at an offset.
fn copied<S: ByteSource>(
    out: &[u8],
    written: &write::Written,
    record: &Record,
    reading: &Reading<S>,
    id: ObjectId,
) -> bool {
    let bytes = reading.written(record.at).unwrap();
    match written.section.get(id.number) {
        Some(Entry::InUse { offset: pos, .. }) => out[pos..].starts_with(&bytes),
        _ => false,
    }
}

/// An object as read, as `doc` has it: its value and its record.
fn read_as(doc: &crate::Document, id: ObjectId) -> write::Body<'_> {
    write::Body::Read {
        object: Cow::Borrowed(doc.get(id).unwrap()),
        record: Cow::Borrowed(doc.record(id).unwrap()),
    }
}

/// Every object of a document, each as read, is written as the bytes it was
/// read from, given the reading it was read in: odd spacing, a real
/// `1.50`, a comment and a stream as they were; with a table and with a
/// stream; read back, the same objects.
#[test]
fn an_object_as_read_is_copied_as_the_bytes_it_was_read_from() {
    let file = spelled();
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    assert!(sound(&reading), "{:?}", reading.faults());
    for kind in KINDS {
        let mut out = Vec::new();
        let options = options(kind, None);
        let written = write::document(&mut out, &doc, None, Some(&reading), &options).unwrap();
        for (n, _) in SPELLED {
            let record = doc.record(ObjectId::new(n, 0)).unwrap();
            assert!(
                copied(&out, &written, record, &reading, ObjectId::new(n, 0)),
                "{kind:?}: {n}"
            );
        }
        assert!(holds(&out, b"/UserUnit 1.50") && holds(&out, b"% a comment"));
        let back = open(&out);
        assert!(sound(&back), "{kind:?}: {:?}", back.faults());
        for (id, _) in doc.objects() {
            assert_eq!(handed(&back, id), handed(&reading, id), "{kind:?}: {id:?}");
        }
    }
}

/// Given no reading, an object as read is written anew, as nothing's read
/// to copy: the same objects, as this writer spells them.
#[test]
fn with_no_reading_given_an_object_as_read_is_written_anew() {
    let file = spelled();
    let reading = open(&file);
    let mut doc = reading.to_document().unwrap();
    // The stream's data given as bytes, as there's no reading to read it.
    let data = reading.data(ObjectId::new(6, 0)).unwrap().into_owned();
    let dict = doc
        .get(ObjectId::new(6, 0))
        .unwrap()
        .as_stream()
        .unwrap()
        .dict
        .clone();
    doc.set(ObjectId::new(6, 0), Stream::new(dict, data));
    assert!(
        SPELLED[..5]
            .iter()
            .all(|(n, _)| doc.record(ObjectId::new(*n, 0)).is_some())
    );
    let mut out = Vec::new();
    let options = options(XrefKind::Table, None);
    write::document(&mut out, &doc, None, None, &options).unwrap();
    assert!(!holds(&out, b"1.50") && !holds(&out, b"% a comment"));
    let back = open(&out);
    assert!(sound(&back), "{:?}", back.faults());
    for (id, _) in doc.objects() {
        assert_eq!(handed(&back, id), handed(&reading, id), "{id:?}");
    }
}

/// Rule 1: an object as read, its record another reading's than the one
/// given, refuses the write, whole or an update, nothing written: its
/// places are another file's, for all the writer knows. Two readings of
/// one file give records equal all the same, each its own reading's.
#[test]
fn a_record_of_another_reading_than_the_one_given_is_refused() {
    let file = spelled();
    let (first, second) = (open(&file), open(&file));
    let doc = first.to_document().unwrap();
    let again = second.to_document().unwrap();
    for (id, record) in doc.records() {
        let other = again.record(id).unwrap();
        assert_eq!(other, record, "{id:?}");
        assert_eq!((record.source, other.source), (first.id(), second.id()));
    }
    let options = options(XrefKind::Table, None);
    let mut out = Vec::new();
    let refused = write::document(&mut out, &doc, None, Some(&second), &options);
    assert_eq!(refused, Err(Error::Elsewhere(ObjectId::new(1, 0))));
    assert!(out.is_empty());
    let mut base = write::Base::of(&second).unwrap();
    base.source = None;
    let mut updated = file.clone();
    let refused = write::update(
        &mut updated,
        &base,
        write::bodies(&doc),
        None,
        Some(&second),
        &options,
    );
    assert_eq!(refused, Err(Error::Elsewhere(ObjectId::new(1, 0))));
    assert_eq!(updated, file);
    write::document(&mut out, &doc, None, Some(&first), &options).unwrap();
}

/// [`plaintext`] as the test writer encrypts it under `kind`, user `user`,
/// the document's metadata encrypted as `encrypt_metadata` says: spelled,
/// and its AES IVs drawn, otherwise than this writer's, so that a copy's
/// bytes are told from what this writer writes anew.
pub(crate) fn written_otherwise(kind: Kind, encrypt_metadata: bool) -> Vec<u8> {
    let (plain, trailer) = plaintext();
    let objects: Vec<(u32, fixture::Body)> = (plain.into_iter())
        .map(|(n, o)| match o.into_value() {
            Value::Stream(s) => (n, Body::Stream(s.dict, s.data.bytes().unwrap().to_vec())),
            value => (n, Body::Object(Object::new(value))),
        })
        .collect();
    fixture::encrypted(&settings(kind, encrypt_metadata), &objects, trailer)
}

/// The methods the test writer encrypts by.
pub(crate) const KINDS_ENCRYPTED: [Kind; 5] = [
    Kind::Rc4By40,
    Kind::Rc4By128,
    Kind::Aes128,
    Kind::Aes256R5,
    Kind::Aes256,
];

/// Rule 2: an object read at an offset is copied under an encryptor of
/// the reading it was read in, its ciphertext as it was; written anew
/// under another, a new one or another reading's of the same file (whose
/// key is the same, but which this writer can't tell is), and decrypted.
/// Read back alike every way, nothing in the clear but where it's
/// decrypted.
#[test]
fn objects_at_offsets_are_copied_under_their_own_reading_s_encryption_alone() {
    use chacha20::ChaCha20Rng;

    let (plain, _) = plaintext();
    let prepared = Password("new").prepared().unwrap();
    let mut rng = ChaCha20Rng::seed_from_u64(12);
    let created = Encryptor::create_with(&Protection::new(&prepared), &mut rng).unwrap();
    for kind in KINDS_ENCRYPTED {
        let source = written_otherwise(kind, true);
        let reading = opened(&source, "user");
        let doc = reading.to_document().unwrap();
        let own = Encryptor::of(&reading).unwrap();
        let other = Encryptor::of(&opened(&source, "user")).unwrap();
        let ways = [
            ("its own", own.as_ref(), "user", true),
            ("another reading's", other.as_ref(), "user", false),
            ("decrypted", None, "", false),
            ("created", Some(&created), "new", false),
        ];
        for (way, encryptor, password, copies) in ways {
            let name = format!("{kind:?}, {way}");
            let mut out = Vec::new();
            let options = options(XrefKind::Table, None);
            let written =
                write::document(&mut out, &doc, encryptor, Some(&reading), &options).unwrap();
            let back = opened(&out, password);
            assert!(sound(&back), "{name}: {:?}", back.faults());
            // Under RC4, what's written anew is at its number's next
            // generation.
            let identity = |id| Some(id);
            let to = landed(&written.regenerated, &identity);
            for (n, _) in &plain {
                let id = ObjectId::new(*n, 0);
                let record = doc.record(id).unwrap();
                let was = copied(&out, &written, record, &reading, id);
                assert_eq!(was, copies, "{name}: {id:?}");
                let at = to(id).unwrap();
                let mut want = handed(&reading, id);
                want.renumber(&to);
                assert_alike(&handed(&back, at), &want, &name);
            }
            if encryptor.is_some() {
                for text in SECRETS {
                    let said = String::from_utf8_lossy(text);
                    assert!(!in_clear(&out, text), "{name}: {said:?}");
                }
            }
        }
    }
}

/// What [`write::Parts`] copies follows from the one encryption it's given: a
/// reading in the clear, written encrypted, is written anew, none of it in the
/// clear; a reading encrypted, written under a new key, anew, none of the old
/// key's ciphertext; under its own encryption, renumbered or made whole or not, and
/// in the clear from a reading in the clear, copied.
#[test]
fn parts_copy_only_what_is_encrypted_under_the_key_it_was_read_under() {
    use chacha20::ChaCha20Rng;

    let prepared = Password("new").prepared().unwrap();
    let mut rng = ChaCha20Rng::seed_from_u64(14);
    let created = Encryptor::create_with(&Protection::new(&prepared), &mut rng).unwrap();

    // Written object by object, whether each is what it was read from.
    fn each_copied<'a, S: ByteSource + 'a>(
        reading: &'a Reading<S>,
        doc: &crate::Document,
        encrypting: Option<&'a write::Encrypting<'a>>,
    ) -> (Vec<u8>, Vec<bool>) {
        let from: &dyn write::ReadFrom = reading;
        let parts = match encrypting {
            Some(encrypting) => write::Parts::new(encrypting, Some(from)),
            None => write::Parts::plain(Some(from), None),
        };
        let parts = parts.unwrap();
        let (mut all, mut copied) = (Vec::new(), Vec::new());
        for (id, body) in write::bodies(doc) {
            let write::Body::Read { record, .. } = &body else {
                panic!("{id:?} is as read");
            };
            let mut out = Vec::new();
            parts.body(&mut out, id, id, &body).unwrap();
            copied.push(out.starts_with(&reading.written(record.at).unwrap()));
            all.extend_from_slice(&out);
        }
        (all, copied)
    }

    // In the clear, read and written: all copied.
    let plain = spelled();
    let reading = open(&plain);
    let doc = reading.to_document().unwrap();
    let (_, copied) = each_copied(&reading, &doc, None);
    assert!(copied.iter().all(|copied| *copied), "{copied:?}");

    // In the clear, written encrypted: none copied, and nothing to read.
    let held = &doc;
    let encrypting = created.encrypting(doc.trailer.dict(), &held).unwrap();
    let (out, copied) = each_copied(&reading, &doc, Some(&encrypting));
    assert!(!copied.iter().any(|copied| *copied), "{copied:?}");
    assert!(!holds(&out, b"48656C6C6F") && !holds(&out, b"0 0 m 1.5 l"));

    for kind in KINDS_ENCRYPTED {
        let source = written_otherwise(kind, true);
        let reading = opened(&source, "user");
        let doc = reading.to_document().unwrap();
        let held = &doc;
        let trailer = doc.trailer.dict();

        // Under a new key: nothing with a string or data in it copied.
        let encrypting = created.encrypting(trailer, &held).unwrap();
        let (out, _) = each_copied(&reading, &doc, Some(&encrypting));
        for text in SECRETS {
            assert!(!in_clear(&out, text), "{kind:?}");
        }
        for id in [ObjectId::new(2, 0), ObjectId::new(3, 0)] {
            let record = doc.record(id).unwrap();
            let read = reading.written(record.at).unwrap();
            assert!(!holds(&out, &read), "{kind:?}: {id:?}, the old key's");
        }

        // Under its own, laid out as a whole file's, as it's read: copied.
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let encrypting = own.laid_out(None, own.at(), trailer, &held).unwrap();
        let (_, copied) = each_copied(&reading, &doc, Some(&encrypting));
        assert!(copied.iter().any(|copied| *copied), "{kind:?}");

        // In the clear, from what's encrypted: none copied.
        let (out, copied) = each_copied(&reading, &doc, None);
        assert!(!copied.iter().any(|copied| *copied), "{kind:?}: {copied:?}");
        assert!(holds(&out, CONTENT), "{kind:?}");
    }
}

/// Rule 2, the list: under `/EncryptMetadata false`, the document's
/// metadata stream, its data in the clear, once the catalog names another
/// is written anew, encrypted, under the reading's own encryption: copied,
/// its data would be read back decrypted, as any stream's. The one the
/// catalog names now, new, is in the clear; what the list says the same of
/// is copied.
#[test]
fn an_object_the_list_says_otherwise_of_in_the_file_written_isn_t_copied() {
    const NEW_XMP: &[u8] = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">another</x:xmpmeta>";
    let source = written_otherwise(Kind::Aes128, false);
    assert!(holds(&source, XMP), "in the clear in the file read");
    let reading = opened(&source, "user");
    let mut doc = reading.to_document().unwrap();
    let root = (doc.trailer.dict().get(b"Root"))
        .and_then(Object::as_reference)
        .unwrap();
    let old = (doc.get_dict(root).unwrap().get(b"Metadata"))
        .and_then(Object::as_reference)
        .unwrap();
    let new = doc.new_id();
    let dict = dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") };
    doc.set(new, Stream::new(dict, NEW_XMP.to_vec()));
    (doc.get_dict_mut(root).unwrap()).set("Metadata", Object::from(new));
    let encryptor = Encryptor::of(&reading).unwrap();
    let mut out = Vec::new();
    let options = options(XrefKind::Table, None);
    let written =
        write::document(&mut out, &doc, encryptor.as_ref(), Some(&reading), &options).unwrap();
    let copies = |id| copied(&out, &written, doc.record(id).unwrap(), &reading, id);
    assert!(!copies(old), "the old metadata, written anew");
    assert!(copies(PAGE), "the page, copied");
    assert!(!in_clear(&out, XMP) && holds(&out, NEW_XMP));
    let back = opened(&out, "user");
    assert!(sound(&back), "{:?}", back.faults());
    assert_eq!(back.data(old).unwrap().as_ref(), XMP);
    assert_eq!(back.data(new).unwrap().as_ref(), NEW_XMP);
}

/// Rule 3: a copy is its number's, and its record's object's: an object as
/// read given at another number, or with another object's record, or one
/// read from an object stream given another's place there, refuses the
/// write, nothing written, under any encryption, a new one where nothing
/// at an offset is copied too; and an update after the reading's file,
/// which passes over what it holds, refuses one at another number rather
/// than pass it over. One an edit changed, which dropped its place, is
/// written anew with its record, the edit kept, and an update writes it.
#[test]
fn a_copy_is_of_its_own_number_and_object_or_refused() {
    use chacha20::ChaCha20Rng;

    let file = spelled();
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let trailer = doc.trailer.dict();
    let table = options(XrefKind::Table, None);
    let write = |given: Vec<(ObjectId, write::Body<'_>)>, options: &write::Options<'_>| {
        let mut out = Vec::new();
        let written = write::full(&mut out, given, trailer, None, Some(&reading), options);
        assert!(written.is_ok() || out.is_empty());
        written.map(|written| (out, written))
    };
    // At another number.
    let mut given: Vec<_> = write::bodies(&doc).collect();
    given.push((ObjectId::new(9, 0), read_as(&doc, ObjectId::new(4, 0))));
    assert_eq!(
        write(given.clone(), &table).err(),
        Some(Error::Elsewhere(ObjectId::new(9, 0)))
    );
    // So too under a new encryption, which copies nothing at an offset.
    let prepared = Password("user").prepared().unwrap();
    let mut rng = ChaCha20Rng::seed_from_u64(12);
    let created = Encryptor::create_with(&Protection::new(&prepared), &mut rng).unwrap();
    let mut out = Vec::new();
    let refused = write::full(
        &mut out,
        given,
        trailer,
        Some(&created),
        Some(&reading),
        &table,
    );
    assert_eq!(refused.err(), Some(Error::Elsewhere(ObjectId::new(9, 0))));
    assert!(out.is_empty());
    // And by an update after the reading's file, with or without it.
    let base = write::Base::of(&reading).unwrap();
    let from: &dyn write::ReadFrom = &reading;
    for from in [Some(from), None] {
        let mut out = file.clone();
        let given = [(ObjectId::new(9, 0), read_as(&doc, ObjectId::new(4, 0)))];
        let refused = write::update(&mut out, &base, given, None, from, &table);
        assert_eq!(refused, Err(Error::Elsewhere(ObjectId::new(9, 0))));
        assert_eq!(out, file);
    }
    // With another object's record.
    let given: Vec<_> = (write::bodies(&doc))
        .map(|(id, body)| match id {
            ObjectId {
                number: 4,
                generation: 0,
            } => {
                let object = Cow::Borrowed(doc.get(ObjectId::new(5, 0)).unwrap());
                let record = Cow::Borrowed(doc.record(ObjectId::new(4, 0)).unwrap());
                (id, write::Body::Read { object, record })
            }
            _ => (id, body),
        })
        .collect();
    assert_eq!(
        write(given, &table).err(),
        Some(Error::Elsewhere(ObjectId::new(4, 0)))
    );
    // Edited, written anew with the edit.
    let mut page = doc.get(ObjectId::new(3, 0)).unwrap().clone();
    page.as_dict_mut().unwrap().set("Rotate", 90);
    let given: Vec<_> = (write::bodies(&doc))
        .map(|(id, body)| match id {
            ObjectId {
                number: 3,
                generation: 0,
            } => {
                let record = Cow::Borrowed(doc.record(id).unwrap());
                let object = Cow::Borrowed(&page);
                (id, write::Body::Read { object, record })
            }
            _ => (id, body),
        })
        .collect();
    let (out, _) = write(given.clone(), &table).unwrap();
    assert!(!holds(&out, b"1.50"));
    let back = open(&out);
    assert_eq!(value(&back, ObjectId::new(3, 0)), unplaced(&page));
    let mut out = file.clone();
    let written = write::update(&mut out, &base, given, None, Some(&reading), &table);
    assert!(written.unwrap().unwrap().section.lists(3));
    assert_eq!(value(&open(&out), ObjectId::new(3, 0)), unplaced(&page));

    // In an object stream, given another member's place.
    let packed = members_spelled();
    let reading = open(&packed);
    let doc = reading.to_document().unwrap();
    let pack = options(XrefKind::Stream, Some(write::Pack::DEFAULT));
    let given: Vec<_> = (write::bodies(&doc))
        .map(|(id, body)| match id {
            ObjectId {
                number: 5,
                generation: 0,
            } => (id, read_as(&doc, ObjectId::new(4, 0))),
            _ => (id, body),
        })
        .collect();
    let mut out = Vec::new();
    let trailer = doc.trailer.dict();
    let refused = write::full(&mut out, given, trailer, None, Some(&reading), &pack);
    assert_eq!(refused, Err(Error::Elsewhere(ObjectId::new(5, 0))));
    assert!(out.is_empty());
}

/// Members spelled as a writer other than this one spells them, in an
/// object stream: a hex string, odd spacing, a real `1.50`.
const MEMBERS_SPELLED: [(u32, &[u8]); 3] = [
    (4, b"<48656C6C6F>"),
    (5, b"[ 1   2 3 ]"),
    (7, b"<</UserUnit 1.50>>"),
];

/// A file of a catalog, its page tree of a page, and an object stream,
/// number 20, of [`MEMBERS_SPELLED`], as they're spelled, listed in it by
/// a cross-reference stream.
pub(crate) fn members_spelled() -> Vec<u8> {
    members_spelled_as(&MEMBERS_SPELLED)
}

/// [`members_spelled`]'s file, its object stream of `members`, as they're
/// spelled.
fn members_spelled_as(members: &[(u32, &[u8])]) -> Vec<u8> {
    let members: Vec<(u32, Vec<u8>)> = (members.iter())
        .map(|(n, bytes)| (*n, bytes.to_vec()))
        .collect();
    let container = write::container(&members, Deflate::DEFAULT)
        .unwrap()
        .unwrap();
    let kids = vec![Object::reference(3)];
    let mediabox = [0, 0, 612, 792].map(Object::from).to_vec();
    let page = dict! {
        "Type" => Object::name("Page"),
        "Parent" => ObjectId::new(2, 0),
        "MediaBox" => mediabox,
        "Resources" => Dict::new(),
    };
    let objects = [
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => ObjectId::new(2, 0) },
            ),
        ),
        (
            2,
            Object::from(dict! { "Type" => Object::name("Pages"), "Kids" => kids, "Count" => 1 }),
        ),
        (3, Object::from(page)),
        (20, Object::from(container)),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut section = Section::full(0);
    for (n, obj) in &objects {
        let pos = serialize::indirect(&mut out, ObjectId::new(*n, 0), obj).unwrap();
        section.insert(
            *n,
            Entry::InUse {
                offset: pos,
                generation: 0,
            },
        );
    }
    for (index, (n, _)) in (0..).zip(&members) {
        let entry = Entry::Compressed { stream: 20, index };
        section.insert(*n, entry);
    }
    let pos = out.len();
    let own = section.size();
    let trailer = dict! { "Root" => ObjectId::new(1, 0) };
    section
        .stream(&mut out, own, trailer, pos, Deflate::DEFAULT)
        .unwrap();
    out
}

/// The decoded data of `pdf`'s object streams, one after another.
fn object_streams_data(pdf: &Reading<Arc<[u8]>>) -> Vec<u8> {
    (object_streams_of(pdf).into_iter())
        .flat_map(|id| pdf.decoded_within(id, usize::MAX).unwrap())
        .collect()
}

/// Rule 4: an object found by scanning, the file's sections not reading,
/// isn't copied: written anew, as this writer spells it.
#[test]
fn an_object_found_by_scanning_isn_t_copied() {
    let mut file = spelled();
    // `startxref` pointing at the header, which isn't a section.
    let at = (file.windows(10).rposition(|w| w == b"startxref\n")).unwrap() + 10;
    let digits = file[at..].iter().take_while(|b| b.is_ascii_digit()).count();
    file[at..at + digits].fill(b'0');
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    assert!(reading.trailer().unwritten.is_some());
    assert!(
        doc.records()
            .all(|(_, r)| r.origin == crate::Origin::Recovered)
    );
    let mut out = Vec::new();
    let options = options(XrefKind::Table, None);
    write::document(&mut out, &doc, None, Some(&reading), &options).unwrap();
    assert!(!holds(&out, b"1.50") && !holds(&out, b"% a comment"));
    let back = open(&out);
    assert!(sound(&back), "{:?}", back.faults());
    for (id, _) in doc.objects() {
        assert_eq!(handed(&back, id), handed(&reading, id), "{id:?}");
    }
}

/// Rule 5: an object `endobj` doesn't follow isn't copied: written anew,
/// with its `endobj`, the file read back sound.
#[test]
fn an_object_without_endobj_isn_t_copied() {
    let file = spelled();
    let comment = (file.windows(11).position(|w| w == b"% a comment")).unwrap();
    let endobj = comment + (file[comment..].windows(6).position(|w| w == b"endobj")).unwrap();
    let mut file = file;
    file[endobj..endobj + 6].fill(b' ');
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    assert!(!doc.record(ObjectId::new(5, 0)).unwrap().endobj);
    let mut out = Vec::new();
    let options = options(XrefKind::Table, None);
    let written = write::document(&mut out, &doc, None, Some(&reading), &options).unwrap();
    assert!(!holds(&out, b"% a comment"));
    assert!(copied(
        &out,
        &written,
        doc.record(ObjectId::new(4, 0)).unwrap(),
        &reading,
        ObjectId::new(4, 0)
    ));
    let back = open(&out);
    assert!(sound(&back), "{:?}", back.faults());
    assert_eq!(
        handed(&back, ObjectId::new(5, 0)),
        handed(&reading, ObjectId::new(5, 0))
    );
}

/// Rule 6: a stream whose `/Length` is a reference, or isn't how long its
/// data is, isn't copied: written anew, its `/Length` its data's, the file
/// read back sound, the data as it was.
#[test]
fn a_stream_whose_length_is_a_reference_or_wrong_isn_t_copied() {
    let by_reference: &[u8] = b"<</Length 7 0 R>>\nstream\n0 0 m 1.5 l\nendstream";
    let wrong: &[u8] = b"<</Length 99>>\nstream\n0 0 m 1.5 l\nendstream";
    for (name, stream, length) in [
        ("by reference", by_reference, &b"/Length 7 0 R"[..]),
        ("wrong", wrong, &b"/Length 99"[..]),
    ] {
        let mut objects = SPELLED.to_vec();
        objects[5].1 = stream;
        objects.push((7, b"11"));
        let file = spelled_as(&objects);
        let reading = open(&file);
        let doc = reading.to_document().unwrap();
        let data = doc.record(ObjectId::new(6, 0)).unwrap().data.unwrap();
        assert!(!data.declared || data.indirect_length, "{name}");
        let mut out = Vec::new();
        let options = options(XrefKind::Table, None);
        let written = write::document(&mut out, &doc, None, Some(&reading), &options).unwrap();
        assert!(!holds(&out, length), "{name}");
        assert!(copied(
            &out,
            &written,
            doc.record(ObjectId::new(3, 0)).unwrap(),
            &reading,
            ObjectId::new(3, 0)
        ));
        let back = open(&out);
        assert!(sound(&back), "{name}: {:?}", back.faults());
        let (got, was) = (
            handed(&back, ObjectId::new(6, 0)),
            handed(&reading, ObjectId::new(6, 0)),
        );
        assert_alike(&got, &was, name);
        let stream = got.as_stream().unwrap();
        let len = stream.data.bytes().unwrap().len() as i64;
        assert_eq!(
            stream.dict.get(b"Length"),
            Some(&Object::from(len)),
            "{name}"
        );
    }
}

/// `got` is `was`, each as [`handed`] gives an object: a stream's
/// dictionary but its `/Length`, which is its data's as written, and its
/// data as handed out.
fn assert_alike(got: &Object, was: &Object, name: &str) {
    assert!(same(got, was), "{name}: {got:?}");
    if let (Some(got), Some(was)) = (got.as_stream(), was.as_stream()) {
        assert_eq!(got.data, was.data, "{name}");
    }
}

/// Rule 7: an object read from an object stream goes in one of the
/// write's as the bytes it was read from there; written on its own, it's
/// written anew. Read back, the same objects.
#[test]
fn a_member_is_copied_into_an_object_stream_and_alone_written_anew() {
    let file = members_spelled();
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    assert!(sound(&reading), "{:?}", reading.faults());
    let ways = [
        (XrefKind::Stream, Some(write::Pack::DEFAULT)),
        (XrefKind::Stream, None),
        (XrefKind::Table, None),
    ];
    for (kind, pack) in ways {
        let name = format!("{kind:?}, packed: {}", pack.is_some());
        let mut out = Vec::new();
        let options = options(kind, pack);
        write::document(&mut out, &doc, None, Some(&reading), &options).unwrap();
        let back = open(&out);
        assert!(sound(&back), "{name}: {:?}", back.faults());
        for (n, _) in MEMBERS_SPELLED {
            assert_eq!(
                value(&back, ObjectId::new(n, 0)),
                value(&reading, ObjectId::new(n, 0)),
                "{name}: {n}"
            );
        }
        let data = object_streams_data(&back);
        for (n, bytes) in MEMBERS_SPELLED {
            assert_eq!(holds(&data, bytes), pack.is_some(), "{name}: {n}");
        }
        if pack.is_none() {
            assert!(
                !holds(&out, b"1.50") && !holds(&out, b"[ 1   2 3 ]"),
                "{name}"
            );
        }
    }
}

/// Rule 7, encrypted: a member's bytes, plaintext in any reading, are
/// copied into an object stream of the write's under any encryption: a
/// plain file's into one encrypted under each method that packs, and that
/// one's, decrypted, into a plain one and into one under a new encryption.
/// Each read back, the same objects, and nothing in the clear where it's
/// encrypted.
#[test]
fn members_are_copied_into_object_streams_under_any_encryption() {
    use chacha20::ChaCha20Rng;

    let file = members_spelled();
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let prepared = Password("new").prepared().unwrap();
    let mut rng = ChaCha20Rng::seed_from_u64(13);
    let created = Encryptor::create_with(&Protection::new(&prepared), &mut rng).unwrap();
    let pack = options(XrefKind::Stream, Some(write::Pack::DEFAULT));
    let assert_back = |out: &[u8], password: &str, name: &str| {
        let back = opened(out, password);
        assert!(sound(&back), "{name}: {:?}", back.faults());
        let data = object_streams_data(&back);
        for (n, bytes) in MEMBERS_SPELLED {
            assert_eq!(
                value(&back, ObjectId::new(n, 0)),
                value(&reading, ObjectId::new(n, 0)),
                "{name}: {n}"
            );
            assert!(holds(&data, bytes), "{name}: {n}");
        }
    };
    let methods = methods();
    for method in methods.iter().filter(|m| m.encryptor.packs() && m.streams) {
        let name = method.name;
        let mut encrypted = Vec::new();
        let encryptor = Some(&method.encryptor);
        write::document(&mut encrypted, &doc, encryptor, Some(&reading), &pack).unwrap();
        assert!(!in_clear(&encrypted, b"[ 1   2 3 ]"), "{name}");
        assert_back(&encrypted, "user", name);
        let again = opened(&encrypted, "user");
        let doc = again.to_document().unwrap();
        for (way, encryptor, password) in
            [("decrypted", None, ""), ("created", Some(&created), "new")]
        {
            let name = format!("{name}, {way}");
            let mut out = Vec::new();
            write::document(&mut out, &doc, encryptor, Some(&again), &pack).unwrap();
            assert_eq!(
                in_clear(&out, b"[ 1   2 3 ]"),
                encryptor.is_none(),
                "{name}"
            );
            assert_back(&out, password, &name);
        }
    }
}

/// Rule 8: a copy whose bytes changed since they were read refuses the
/// write, whole or an update, nothing written: a byte of the file, flipped
/// after it was read, in an object copied at an offset. One flipped where
/// nothing's copied refuses nothing.
#[test]
fn a_copy_whose_bytes_changed_since_they_were_read_is_refused() {
    let file = spelled();
    let source = Flipped::new(&file, 64);
    let reading = Reading::open(&source, &Options::DEFAULT).unwrap();
    let doc = reading.to_document().unwrap();
    let options = options(XrefKind::Table, None);
    let mut out = Vec::new();
    write::document(&mut out, &doc, None, Some(&reading), &options).unwrap();
    // `1.50`'s `5`, in the page.
    let at = (file.windows(4).position(|w| w == b"1.50")).unwrap() + 2;
    let page = doc.record(ObjectId::new(3, 0)).unwrap().at;
    assert!(page.start() < at && at < page.end());
    source.flip(at);
    let mut out = Vec::new();
    let refused = write::document(&mut out, &doc, None, Some(&reading), &options);
    assert_eq!(refused, Err(Error::Changed(Some(ObjectId::new(3, 0)))));
    assert!(out.is_empty());
    let mut base = write::Base::of(&reading).unwrap();
    base.source = None;
    let mut updated = file.clone();
    let given = write::bodies(&doc);
    let refused = write::update(&mut updated, &base, given, None, Some(&reading), &options);
    assert_eq!(refused, Err(Error::Changed(Some(ObjectId::new(3, 0)))));
    assert_eq!(updated, file);
    // A byte of the table, which nothing copied holds.
    let xref = (file.windows(5).rposition(|w| w == b"xref\n")).unwrap();
    source.flip(xref + 8);
    write::document(&mut out, &doc, None, Some(&reading), &options).unwrap();
    let (back, was) = (open(&out), open(&file));
    assert!(sound(&back), "{:?}", back.faults());
    for (id, _) in doc.objects() {
        assert_eq!(handed(&back, id), handed(&was, id), "{id:?}");
    }
}

/// A copy's bytes that aren't there to read again are refused by what
/// keeps them from the write, each in its words: a span past the end of
/// the file, or of an object stream's decoded data, or in an object stream
/// the reading has none of at that number ([`Error::Gone`]); an object
/// stream that doesn't read ([`Error::Uncontained`]), saying why, as the
/// reading says it of the stream's members; and bytes that hash otherwise
/// than they did ([`Error::Changed`]), as before. A whole write given a
/// record past the file's end is refused so, nothing written.
#[test]
fn a_copys_bytes_not_there_to_read_are_refused_each_in_its_words() {
    use super::sealed::Reads;

    let file = spelled();
    let reading = open(&file);
    let id = ObjectId::new(3, 0);
    let len = file.len();
    let past = Span::new(None, len - 4, len + 6);
    assert_eq!(
        Reads::written(&reading, id, past),
        Err(Error::Gone { id, at: past })
    );
    // In an object stream's decoded data: past it, in a stream that isn't
    // one of the reading's, or of another generation.
    let (compressed, _) = crate::read::tests::compressed(false);
    let reading = open(&compressed);
    let member = ObjectId::new(3, 0);
    reading.get(member).unwrap();
    let held = Source::held(&reading, ObjectId::new(4, 0)).unwrap().len();
    for at in [
        Span::new(Some(ObjectId::new(4, 0)), held - 2, held + 1),
        Span::new(Some(ObjectId::new(9, 0)), 0, 2),
        Span::new(Some(ObjectId::new(4, 1)), 0, 2),
    ] {
        assert_eq!(
            Reads::written(&reading, member, at),
            Err(Error::Gone { id: member, at })
        );
    }
    let inside = Span::new(Some(ObjectId::new(4, 0)), 0, 2);
    assert!(Reads::written(&reading, member, inside).is_ok());
    // An object stream that doesn't decode, its filter one the reader
    // doesn't take.
    let junk = crate::read::tests::filtered(false, " /Filter /JBIG2Decode", b"junk");
    let reading = open(&junk);
    let Err(read::Error::Unread(why)) = reading.get(member) else {
        panic!("its member doesn't read");
    };
    assert_eq!(
        Reads::written(&reading, member, inside),
        Err(Error::Uncontained { id: member, why })
    );
    // Each in its words.
    let gone = Error::Gone {
        id,
        at: Span::new(Some(ObjectId::new(4, 0)), 7, 12),
    };
    assert_eq!(
        gone.to_string(),
        "object 3 0's bytes, 7..12 of object stream 4's decoded data, aren't there to read: the file has changed since it was read"
    );
    assert_eq!(
        Error::Gone { id, at: past }.to_string(),
        format!(
            "object 3 0's bytes, {}..{} of the file, aren't there to read: the file has changed since it was read",
            len - 4,
            len + 6
        )
    );
    let why = Unread::Missing {
        id: ObjectId::new(4, 0),
    };
    assert_eq!(
        chain(&Error::Uncontained { id, why }).to_string(),
        "object 3 0's object stream doesn't read: 4 0 R isn't in the file"
    );
    // Through a whole write: the page given with a record past the end.
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let mut record = doc.record(id).unwrap().clone();
    record.at = Span::new(None, record.at.start(), len + 10);
    let object = doc.get(id).unwrap().clone();
    let bodies = (write::bodies(&doc)).map(|(at, body)| match at == id {
        true => (
            at,
            write::Body::Read {
                object: Cow::Borrowed(&object),
                record: Cow::Borrowed(&record),
            },
        ),
        false => (at, body),
    });
    let options = options(XrefKind::Table, None);
    let mut out = b"held".to_vec();
    let refused = write::full(
        &mut out,
        bodies,
        doc.trailer().dict(),
        None,
        Some(&reading),
        &options,
    );
    assert_eq!(refused, Err(Error::Gone { id, at: record.at }));
    assert_eq!(out, b"held");
}

/// An update refuses another object given at the number of one it passes
/// over, an object as read that the file holds there already, at any
/// generation, which it would replace without a word: renumbered or not
/// ([`Error::Twice`]), nothing written. One given there alone is written.
#[test]
fn an_update_refuses_an_object_given_where_one_it_passes_over_is() {
    let file = spelled();
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let base = write::Base::of(&reading).unwrap();
    let id = ObjectId::new(3, 0);
    let mut changed = doc.get(id).unwrap().clone();
    changed.as_dict_mut().unwrap().set("Changed", true);
    let options = options(XrefKind::Table, None);
    for at in [id, ObjectId::new(3, 1)] {
        let given = write::bodies(&doc).chain([(at, write::Body::from(&changed))]);
        let mut out = file.clone();
        let refused = write::update(&mut out, &base, given, None, Some(&reading), &options);
        assert_eq!(refused, Err(Error::Twice(3)), "{at}");
        assert_eq!(out, file, "{at}");
    }
    // In place of the one as read, it's written.
    let given = write::bodies(&doc).map(|(at, body)| match at == id {
        true => (at, write::Body::from(&changed)),
        false => (at, body),
    });
    let mut out = file.clone();
    write::update(&mut out, &base, given, None, Some(&reading), &options)
        .unwrap()
        .unwrap();
    let back = open(&out);
    assert_eq!(
        back.get(id)
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"Changed")
            .and_then(Object::as_bool),
        Some(true)
    );
}

/// A file read by position that changed since it was read, as another
/// program's update changes it, refuses a write given its reading before
/// a byte is written ([`ByteSource::unchanged`]), whole or an update,
/// though what's copied of it is as it was.
#[cfg(any(unix, windows))]
#[test]
fn a_file_changed_since_it_was_read_refuses_the_write_before_a_byte() {
    use std::io::Write as _;

    let file = spelled();
    let dir = (tempfile::Builder::new())
        .prefix("pdf-structure-changed-")
        .tempdir()
        .unwrap();
    let path = dir.path().join("changed.pdf");
    std::fs::write(&path, &file).unwrap();
    let source = crate::read::FileBytes::new(std::fs::File::open(&path).unwrap()).unwrap();
    let reading = Reading::open(source, &Options::DEFAULT).unwrap();
    let doc = reading.to_document().unwrap();
    let options = options(XrefKind::Table, None);
    let mut out = Vec::new();
    write::document(&mut out, &doc, None, Some(&reading), &options).unwrap();
    let appended = std::fs::OpenOptions::new().append(true).open(&path);
    appended.unwrap().write_all(b"\n").unwrap();
    assert!(!ByteSource::unchanged(reading.source()).unwrap());
    let mut out = Vec::new();
    let refused = write::document(&mut out, &doc, None, Some(&reading), &options);
    assert_eq!(refused, Err(Error::Changed(None)));
    assert!(out.is_empty());
    let mut base = write::Base::of(&reading).unwrap();
    base.source = None;
    let mut updated = file.clone();
    let given = write::bodies(&doc);
    let refused = write::update(&mut updated, &base, given, None, Some(&reading), &options);
    assert_eq!(refused, Err(Error::Changed(None)));
    assert_eq!(updated, file);
    // Given no reading, nothing's read of it, so nothing's asked.
    let given = [(
        ObjectId::new(1, 0),
        write::Body::from(doc.get(ObjectId::new(1, 0)).unwrap()),
    )];
    let trailer = doc.trailer.dict();
    write::full(&mut out, given, trailer, None, None, &options).unwrap();
}

/// An update after a reading's file passes over each object as that
/// reading read it, which the file holds: given a document's bodies, it
/// writes what was built or changed since, and nothing where nothing was.
/// A second, after the first's `Written::base`, passes over them too, and
/// writes what was changed since the reading, which the first wrote and
/// one more. Read back with three sections, each object as last written.
#[test]
fn an_update_writes_what_of_a_document_changed_since_it_was_read() {
    let file = spelled();
    let reading = open(&file);
    let mut doc = reading.to_document().unwrap();
    let base = write::Base::of(&reading).unwrap();
    let options = write::Options::DEFAULT;
    let mut out = file.clone();
    let none = write::update(
        &mut out,
        &base,
        write::bodies(&doc),
        None,
        Some(&reading),
        &options,
    );
    assert_eq!(none, Ok(None));
    assert_eq!(out, file);
    let listed = |w: &write::Written| (1..8).filter(|&n| w.section.lists(n)).collect::<Vec<u32>>();
    doc.get_dict_mut(ObjectId::new(3, 0))
        .unwrap()
        .set("Rotate", 90);
    let first = write::update(
        &mut out,
        &base,
        write::bodies(&doc),
        None,
        Some(&reading),
        &options,
    )
    .unwrap()
    .unwrap();
    assert_eq!(listed(&first), [3]);
    let array = doc
        .get_mut(ObjectId::new(5, 0))
        .unwrap()
        .as_array_mut()
        .unwrap();
    array.push(Object::from(4));
    let second = write::bodies(&doc);
    let second = write::update(
        &mut out,
        &first.base,
        second,
        None,
        Some(&reading),
        &options,
    )
    .unwrap()
    .unwrap();
    assert_eq!(listed(&second), [3, 5]);
    let back = open(&out);
    assert!(sound(&back), "{:?}", back.faults());
    assert_eq!(back.facts().sections, 3);
    for (id, object) in doc.objects() {
        let stream = object.as_stream().is_some();
        let want = match stream {
            true => handed(&reading, id),
            false => unplaced(object),
        };
        assert_eq!(handed(&back, id), want, "{id:?}");
    }
}

// Whole files under a renumbering (`write::Options::renumber`): each object
// at the number it gives, each reference named as it names it, null where
// it names none, the trailer's too; encrypted in the numbers written, the
// list of what's left in the clear among them; copied, its header and the
// references that move written anew in place.

/// A renumbering, each object to where it's written: a reference to one it
/// doesn't map is written null.
type Map = std::collections::BTreeMap<ObjectId, ObjectId>;

/// `map` as the writer's renumbering.
fn by(map: &Map) -> impl Fn(ObjectId) -> Option<ObjectId> + Sync + '_ {
    |id| map.get(&id).copied()
}

/// Where a whole file put each object it was given, and what a reference to
/// one names: where `to` puts it, but where the writer moved it under RC4,
/// as `regenerated` says ([`write::Written::regenerated`]), past every
/// generation the file its encryptor was read from used of its number.
fn landed<'a>(
    regenerated: &'a [(ObjectId, ObjectId)],
    to: &'a dyn Fn(ObjectId) -> Option<ObjectId>,
) -> impl Fn(ObjectId) -> Option<ObjectId> + 'a {
    move |id| match regenerated.binary_search_by_key(&id, |&(given, _)| given) {
        Ok(i) => Some(regenerated[i].1),
        Err(_) => to(id),
    }
}

/// Every one of `ids`, ascending, at the number of the one as far from the
/// end as it is from the start, at its own generation.
fn reversed(ids: &[ObjectId]) -> Map {
    let numbers = ids.iter().rev().map(|id| id.number);
    (ids.iter().zip(numbers))
        .map(|(&id, n)| (id, ObjectId::new(n, id.generation)))
        .collect()
}

/// Every one of `ids` `past` on.
fn shifted(ids: &[ObjectId], past: u32) -> Map {
    ids.iter()
        .map(|&id| (id, ObjectId::new(id.number + past, id.generation)))
        .collect()
}

/// `ids`, ascending, numbered from 1 at generation 0, one `alike` gives an
/// earlier one for at that one's number, each passing over `free`: as a
/// writer that numbers a file's objects densely does, two streams written
/// alike sharing a number.
fn dense(
    ids: &[ObjectId],
    alike: impl Fn(ObjectId) -> Option<ObjectId>,
    free: &std::collections::BTreeSet<u32>,
) -> Map {
    let mut map = Map::new();
    let mut next = 1;
    for &id in ids {
        if let Some(first) = alike(id) {
            let at = map[&first];
            map.insert(id, at);
            continue;
        }
        while free.contains(&next) {
            next += 1;
        }
        map.insert(id, ObjectId::new(next, 0));
        next += 1;
    }
    map
}

/// Each stream of `ids` in `pdf` that's alike, as handed out, one before
/// it, with the first it's alike.
fn alike_streams(pdf: &Reading<Arc<[u8]>>, ids: &[ObjectId]) -> Map {
    let mut seen: Vec<(ObjectId, Object)> = Vec::new();
    let mut alike = Map::new();
    for &id in ids {
        let o = handed(pdf, id);
        if o.as_stream().is_none() {
            continue;
        }
        match seen.iter().find(|(_, was)| *was == o) {
            Some((first, _)) => {
                alike.insert(id, *first);
            }
            None => seen.push((id, o)),
        }
    }
    alike
}

/// `back` holds each of `ids`, as `pdf` reads it, at the number `to` gives
/// it, its references as `to` names them, null where it names none: its
/// value as built, a stream's dictionary but its `/Length`, and its data as
/// handed out.
fn assert_moved(
    pdf: &Reading<Arc<[u8]>>,
    back: &Reading<Arc<[u8]>>,
    ids: &[ObjectId],
    to: &dyn Fn(ObjectId) -> Option<ObjectId>,
    name: &str,
) {
    for &id in ids {
        let mut want = handed(pdf, id);
        want.renumber(to);
        let at = to(id).unwrap();
        let got = handed(back, at);
        assert_alike(&got, &want, &format!("{name}: {id:?} at {at:?}"));
    }
}

/// `pdf`'s objects a whole file of its document writes under its own
/// encryption: but object streams, cross-reference streams, a
/// linearization dictionary and its encryption dictionary.
fn written_of(doc: &crate::Document) -> Vec<ObjectId> {
    let encrypt = (doc.trailer.dict().get(b"Encrypt")).and_then(Object::as_reference);
    (doc.objects())
        .filter(|(id, o)| {
            let left_out = o
                .as_stream()
                .is_some_and(|s| s.dict.has_type(b"ObjStm") || s.dict.has_type(b"XRef"))
                || o.as_dict().is_some_and(|d| d.has(b"Linearized"));
            !left_out && Some(*id) != encrypt
        })
        .map(|(id, _)| id)
        .collect()
}

/// [`SPELLED`] with a seventh object, a stream alike its sixth, both the
/// page's content: two streams a dense renumbering puts at one number.
fn shared() -> Vec<u8> {
    let page: &[u8] = b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources <<>> /Contents [6 0 R 7 0 R]>>";
    let mut objects = SPELLED.to_vec();
    objects[2].1 = page;
    objects.push((7, SPELLED[5].1));
    spelled_as(&objects)
}

/// Every test file (qpdf's committed ones, by the empty password,
/// [`spelled`], [`members_spelled`] and [`shared`]) written whole by its
/// document and reading, under its own encryption, a table and a
/// stream packed, under each renumbering, and read back. Under the
/// identity, given, it's the bytes written without one, copies and all.
/// Reversed, shifted past every number, and dense (from 1, a stream alike
/// one before it at that one's number, given through `full` with the later
/// left out, which `document`, giving every object, refuses), each object
/// is the source's at its number, its references renumbered, the trailer's
/// `/Root` too, and the write said renumbered. And moved down from past
/// [`write::NUMBERS`], decrypted, written anew, the same. Under the test
/// writer's derived IVs, so that two writes are the same bytes.
#[test]
fn every_test_file_is_written_whole_under_each_renumbering_and_read_back_alike() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files");
    let mut paths: Vec<_> = (std::fs::read_dir(dir).unwrap())
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    assert_eq!(paths.len(), 8);
    let mut files: Vec<(String, Vec<u8>)> = (paths.iter())
        .map(|p| (p.display().to_string(), std::fs::read(p).unwrap()))
        .collect();
    files.push(("spelled".into(), spelled()));
    files.push(("members spelled".into(), members_spelled()));
    files.push(("shared".into(), shared()));
    let mut sharing = 0;
    let mut copies = 0;
    for (file, bytes) in &files {
        let reading = opened(bytes, "");
        let encryptor = Encryptor::of(&reading).unwrap().map(derived);
        let encrypted = encryptor.is_some();
        let doc = reading.to_document().unwrap();
        let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
        let kept = written_of(&doc);
        let free: std::collections::BTreeSet<u32> = (encryptor.iter())
            .flat_map(|e| e.free_numbers().map(|(n, _)| n))
            .collect();
        let top = (ids.iter().map(|id| id.number))
            .chain(free.iter().copied())
            .max()
            .unwrap()
            + 1;
        let alike = alike_streams(&reading, &kept);
        sharing += alike.len();
        let maps = [
            ("reversed", reversed(&ids)),
            ("shifted", shifted(&ids, top)),
            ("dense", dense(&kept, |id| alike.get(&id).copied(), &free)),
        ];
        let root = doc
            .trailer
            .dict()
            .get(b"Root")
            .and_then(Object::as_reference);
        let ways = [
            (XrefKind::Table, None),
            (XrefKind::Stream, Some(write::Pack::DEFAULT)),
        ];
        let per_object = encryptor.as_ref().is_some_and(Encryptor::per_object);
        for (kind, pack) in ways {
            let name = format!("{file}, {kind:?}, packed: {}", pack.is_some());
            let enc = encryptor.as_ref();
            let (unrenumbered, unrenumbered_written) = {
                let mut out = Vec::new();
                let options = options(kind, pack);
                let written =
                    write::document(&mut out, &doc, enc, Some(&reading), &options).unwrap();
                (out, written)
            };
            let identity = |id| Some(id);
            let mut options = options(kind, pack);
            options.renumber = Some(&identity);
            let mut out = Vec::new();
            let written = write::document(&mut out, &doc, enc, Some(&reading), &options).unwrap();
            assert_eq!(out, unrenumbered, "{name}: under the identity");
            assert!(written.base.renumbered, "{name}");
            for (way, map) in &maps {
                let name = format!("{name}, {way}");
                let to = by(map);
                let mut options = options;
                options.renumber = Some(&to);
                let shares = *way == "dense" && !alike.is_empty();
                let given = |(id, _): &(ObjectId, write::Body<'_>)| {
                    kept.contains(id) && !(shares && alike.contains_key(id))
                };
                let mut out = Vec::new();
                let trailer = doc.trailer.dict();
                let bodies = write::bodies(&doc).filter(given);
                let written =
                    write::full(&mut out, bodies, trailer, enc, Some(&reading), &options).unwrap();
                assert!(written.base.renumbered, "{name}");
                // Under RC4, what's written anew at a number the file read
                // used is at its next generation.
                let to = landed(&written.regenerated, &to);
                // Each object at an offset copied without a renumbering is
                // copied under it, where its key isn't made of its number or
                // it stays, its header and references spliced.
                for (id, body) in write::bodies(&doc).filter(given) {
                    let write::Body::Read { object, record } = &body else {
                        continue;
                    };
                    let was = copied(&unrenumbered, &unrenumbered_written, record, &reading, id);
                    let at = to(id).unwrap();
                    let Some(Entry::InUse { offset, .. }) = written.section.get(at.number) else {
                        continue;
                    };
                    if was && (at == id || !per_object) {
                        let copy = copy_of(&reading, record, object, at, &to);
                        assert!(out[offset..].starts_with(&copy), "{name}: {id:?} at {at:?}");
                        copies += usize::from(at != id);
                    }
                }
                let back = opened(&out, "");
                assert!(sound(&back), "{name}: {:?}", back.faults());
                let opens = matches!(back.encryption(), Encryption::Opened { .. });
                assert_eq!(opens, encrypted, "{name}");
                assert_moved(&reading, &back, &kept, &to, &name);
                let back_root = back.trailer().dict().get(b"Root");
                assert_eq!(
                    back_root.and_then(Object::as_reference),
                    root.and_then(&to),
                    "{name}"
                );
                // Through `document`, every object given: the same, but
                // where two share a number.
                let mut again = Vec::new();
                let through = write::document(&mut again, &doc, enc, Some(&reading), &options);
                match shares {
                    false => assert_eq!(again, out, "{name}: through document"),
                    true => {
                        let later = alike.keys().next().unwrap();
                        let twice = Error::WrittenTwice(map[later].number);
                        assert_eq!(through, Err(twice), "{name}");
                        assert!(again.is_empty(), "{name}");
                    }
                }
            }
            // Moved down from past the numbers a file may use: given as
            // built, its data as bytes, decrypted.
            let left = |id: &ObjectId| {
                let encrypt = (doc.trailer.dict().get(b"Encrypt")).and_then(Object::as_reference);
                let referred = encrypt
                    .and_then(|e| doc.get(e).ok())
                    .is_some_and(|e| e.references().any(|r| r == *id));
                Some(*id) == encrypt || referred
            };
            let plain: Vec<ObjectId> = kept.iter().copied().filter(|id| !left(id)).collect();
            let up = |id: ObjectId| Some(ObjectId::new(id.number + write::NUMBERS, id.generation));
            let given: Vec<(ObjectId, Object)> = (plain.iter())
                .map(|&id| {
                    let mut o = handed(&reading, id);
                    o.renumber(up);
                    (up(id).unwrap(), o)
                })
                .collect();
            let mut trailer = Object::from(doc.trailer.dict().clone());
            trailer.renumber(up);
            let trailer = trailer.as_dict().unwrap().clone();
            let down = |id: ObjectId| {
                (id.number.checked_sub(write::NUMBERS)).map(|n| ObjectId::new(n, id.generation))
            };
            let mut moved = options;
            moved.renumber = Some(&down);
            let mut out = Vec::new();
            let bodies = given.iter().map(|(id, o)| (*id, write::Body::from(o)));
            write::full(&mut out, bodies, &trailer, None, None, &moved).unwrap();
            let back = open(&out);
            let name = format!("{name}, moved down");
            assert!(sound(&back), "{name}: {:?}", back.faults());
            for &id in &plain {
                assert_alike(&handed(&back, id), &handed(&reading, id), &name);
            }
        }
    }
    assert!(sharing > 0, "a file with two streams alike");
    assert!(copies > 0, "copies at new numbers");
}

/// [`SPELLED`]'s objects and a seventh naming others, as another writer
/// spells them: a reference with a comment between its tokens, one in an
/// array, a string that reads as one, and one to object 9, which nothing
/// holds.
const NAMING: (u32, &[u8]) = (
    7,
    b"<</A 2 % between\n0 R /B [3 0 R] /C (2 0 R) /D 4 0 R /E 9 0 R>>",
);

/// The bytes `written` lists object number `n` at in `out`, to its end.
fn listed_at<'o>(out: &'o [u8], written: &write::Written, n: u32) -> &'o [u8] {
    match written.section.get(n) {
        Some(Entry::InUse { offset, .. }) => &out[offset..],
        other => panic!("{n} isn't at an offset: {other:?}"),
    }
}

/// Under a renumbering, an object as read is copied as the bytes it was
/// read from, but its header where it's written at another number and each
/// reference the renumbering names otherwise, `null` where it names none,
/// written where its bytes had it: odd spacing, a real `1.50`, a hex
/// string, a comment, a stream's data and a string that reads as a
/// reference as they were, and a comment between a changed reference's
/// tokens gone. With a table and with a stream; read back, the objects
/// renumbered.
#[test]
fn a_copy_under_a_renumbering_is_its_bytes_but_its_header_and_the_references_moved() {
    let mut objects = SPELLED.to_vec();
    objects.push(NAMING);
    let file = spelled_as(&objects);
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
    // 2, 4, 6 and 7 move ten on; 1, 3 and 5 stay; 9 is no object's.
    let moves = |n: u32| n.is_multiple_of(2) || n == 7;
    let map: Map = (ids.iter())
        .map(|&id| {
            (
                id,
                ObjectId::new(
                    if moves(id.number) {
                        id.number + 10
                    } else {
                        id.number
                    },
                    id.generation,
                ),
            )
        })
        .collect();
    let to = by(&map);
    let want: [(u32, &[u8]); 7] = [
        (1, b"1 0 obj\n<</Type /Catalog  /Pages 12 0 R>>\nendobj\n"),
        (12, b"12 0 obj\n<</Type /Pages /Kids [3 0 R] /Count 1>>\nendobj\n"),
        (
            3,
            b"3 0 obj\n<</Type /Page /Parent 12 0 R /MediaBox [0 0 612 792] /UserUnit 1.50 /Resources <<>> /Contents 16 0 R>>\nendobj\n",
        ),
        (14, b"14 0 obj\n<48656C6C6F>\nendobj\n"),
        (5, b"5 0 obj\n[ 1   2 % a comment\n 3 ]\nendobj\n"),
        (
            16,
            b"16 0 obj\n<</Length 11>>\nstream\n0 0 m 1.5 l\nendstream\nendobj\n",
        ),
        (
            17,
            b"17 0 obj\n<</A 12 0 R /B [3 0 R] /C (2 0 R) /D 14 0 R /E null>>\nendobj\n",
        ),
    ];
    for kind in KINDS {
        let mut options = options(kind, None);
        options.renumber = Some(&to);
        let mut out = Vec::new();
        let written = write::document(&mut out, &doc, None, Some(&reading), &options).unwrap();
        for (n, bytes) in want {
            let at = listed_at(&out, &written, n);
            let got = String::from_utf8_lossy(&at[..bytes.len().min(at.len())]);
            assert!(at.starts_with(bytes), "{kind:?}: {n}: {got:?}");
        }
        for n in [2, 4, 6, 7] {
            assert!(!written.section.lists(n), "{kind:?}: {n}");
        }
        let back = open(&out);
        assert!(sound(&back), "{kind:?}: {:?}", back.faults());
        assert_moved(&reading, &back, &ids, &to, &format!("{kind:?}"));
    }
}

/// A whole file under a renumbering is refused, nothing written: an object
/// it gives no number, by the number given; two it writes at one number,
/// by that number; a number given twice; an object written at 0 or past
/// [`write::NUMBERS`], or at the encryption dictionary's number, by the
/// number written. Through `document`, which gives every object, a
/// renumbering that puts two at one number is refused. One given past
/// [`write::NUMBERS`] and written below it is written.
#[test]
fn a_renumbering_that_writes_an_object_nowhere_or_twice_is_refused() {
    let catalog = catalog();
    let three = Object::from(dict! { "N" => 3 });
    let trailer = dict! { "Root" => ObjectId::new(1, 0) };
    let at = |n: u32, o| (ObjectId::new(n, 0), write::Body::from(o));
    let methods = methods();
    let created = &methods
        .iter()
        .find(|m| m.name == "AES-256 created")
        .unwrap();
    let mut encrypt_at = write::Options::DEFAULT;
    encrypt_at.encrypt_at = Some(ObjectId::new(7, 0));
    let cases: Vec<(Map, Vec<_>, Option<&Encryptor>, write::Options<'_>, Error)> = vec![
        (
            Map::from([(ObjectId::new(1, 0), ObjectId::new(1, 0))]),
            vec![at(1, &catalog), at(3, &three)],
            None,
            write::Options::DEFAULT,
            Error::Unnumbered(ObjectId::new(3, 0)),
        ),
        (
            Map::from([
                (ObjectId::new(1, 0), ObjectId::new(1, 0)),
                (ObjectId::new(3, 0), ObjectId::new(1, 0)),
            ]),
            vec![at(1, &catalog), at(3, &three)],
            None,
            write::Options::DEFAULT,
            Error::WrittenTwice(1),
        ),
        (
            Map::from([
                (ObjectId::new(1, 0), ObjectId::new(1, 0)),
                (ObjectId::new(1, 1), ObjectId::new(2, 0)),
            ]),
            vec![
                at(1, &catalog),
                (ObjectId::new(1, 1), write::Body::from(&three)),
            ],
            None,
            write::Options::DEFAULT,
            Error::Twice(1),
        ),
        (
            Map::from([
                (ObjectId::new(1, 0), ObjectId::new(1, 0)),
                (ObjectId::new(3, 0), ObjectId::new(0, 0)),
            ]),
            vec![at(1, &catalog), at(3, &three)],
            None,
            write::Options::DEFAULT,
            Error::Number(0),
        ),
        (
            Map::from([
                (ObjectId::new(1, 0), ObjectId::new(1, 0)),
                (ObjectId::new(3, 0), ObjectId::new(write::NUMBERS, 0)),
            ]),
            vec![at(1, &catalog), at(3, &three)],
            None,
            write::Options::DEFAULT,
            Error::Number(write::NUMBERS),
        ),
        (
            Map::from([
                (ObjectId::new(1, 0), ObjectId::new(1, 0)),
                (ObjectId::new(3, 0), ObjectId::new(7, 0)),
            ]),
            vec![at(1, &catalog), at(3, &three)],
            Some(&created.encryptor),
            encrypt_at,
            Error::EncryptAt(7),
        ),
    ];
    for (map, given, encryptor, mut options, want) in cases {
        let to = by(&map);
        options.renumber = Some(&to);
        let mut out = b"held".to_vec();
        let refused = write::full(&mut out, given, &trailer, encryptor, None, &options);
        assert_eq!(refused, Err(want.clone()), "{want}");
        assert_eq!(out, b"held", "{want}");
    }
    assert_eq!(
        Error::Unnumbered(ObjectId::new(3, 0)).to_string(),
        "object 3 0 is given, and the renumbering gives it no number to be written at"
    );
    assert_eq!(Error::Twice(1).to_string(), "object 1 is given twice");
    assert_eq!(
        Error::WrittenTwice(1).to_string(),
        "two objects would be written at object number 1"
    );
    // Given past the numbers a file may use, written below them.
    let far = ObjectId::new(write::NUMBERS + 5, 0);
    let mut moved = catalog.clone();
    moved.as_dict_mut().unwrap().set("Far", Object::from(far));
    let map = Map::from([
        (ObjectId::new(1, 0), ObjectId::new(1, 0)),
        (far, ObjectId::new(2, 0)),
    ]);
    let to = by(&map);
    let mut options = write::Options::DEFAULT;
    options.renumber = Some(&to);
    let mut out = Vec::new();
    let given = [at(1, &moved), (far, write::Body::from(&three))];
    write::full(&mut out, given, &trailer, None, None, &options).unwrap();
    let back = open(&out);
    assert_eq!(value(&back, ObjectId::new(2, 0)), three);
    let named = back
        .get(ObjectId::new(1, 0))
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Far");
    assert_eq!(
        named.and_then(Object::as_reference),
        Some(ObjectId::new(2, 0))
    );
    // Through `document`, two alike streams at one number.
    let file = shared();
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
    let alike = alike_streams(&reading, &ids);
    assert_eq!(
        alike,
        Map::from([(ObjectId::new(7, 0), ObjectId::new(6, 0))])
    );
    let map = dense(&ids, |id| alike.get(&id).copied(), &Default::default());
    let to = by(&map);
    let mut options = write::Options::DEFAULT;
    options.renumber = Some(&to);
    let mut out = Vec::new();
    let refused = write::document(&mut out, &doc, None, Some(&reading), &options);
    assert_eq!(refused, Err(Error::WrittenTwice(6)));
    assert!(out.is_empty());
}

/// A reference to an object the renumbering names none of is written
/// `null`, as a reference to no object reads (ISO 32000-2, 7.3.10): in an
/// object, in a stream's dictionary, in an object stream's member, and in
/// the trailer; and the writer's own objects (the object streams, the
/// cross-reference stream, a new encryption dictionary) pass over a number
/// the renumbering gives a reference to an object not written.
#[test]
fn a_reference_the_renumbering_names_none_of_is_written_null() {
    use chacha20::ChaCha20Rng;

    let objects = [
        (
            1,
            Object::from(dict! {
                "Type" => Object::name("Catalog"),
                "Gone" => ObjectId::new(9, 0),
                "Kept" => ObjectId::new(30, 0),
            }),
        ),
        (
            2,
            Object::from(Stream::new(
                dict! { "Gone" => ObjectId::new(9, 0) },
                b"data".to_vec(),
            )),
        ),
        (3, Object::from(vec![Object::reference(9), Object::from(3)])),
    ];
    let trailer = dict! { "Root" => ObjectId::new(1, 0), "Info" => ObjectId::new(9, 0) };
    // 1 to 3 stay; 30, which nothing holds, is written as 4; 9 is no
    // object's.
    let map: Map = [1, 2, 3]
        .map(|n| (ObjectId::new(n, 0), ObjectId::new(n, 0)))
        .into_iter()
        .chain([(ObjectId::new(30, 0), ObjectId::new(4, 0))])
        .collect();
    let to = by(&map);
    let mut rng = ChaCha20Rng::seed_from_u64(14);
    let prepared = Password("user").prepared().unwrap();
    let created = Encryptor::create_with(&Protection::new(&prepared), &mut rng).unwrap();
    for (kind, pack, encryptor) in [
        (XrefKind::Table, None, None),
        (XrefKind::Stream, Some(write::Pack::DEFAULT), None),
        (XrefKind::Table, None, Some(&created)),
    ] {
        let name = format!("{kind:?}, packed: {}", pack.is_some());
        let mut options = options(kind, pack);
        options.renumber = Some(&to);
        let mut out = Vec::new();
        let written = write::full(
            &mut out,
            bodies(&objects),
            &trailer,
            encryptor,
            None,
            &options,
        )
        .unwrap();
        let back = opened(&out, "user");
        assert!(sound(&back), "{name}: {:?}", back.faults());
        let catalog = back.get(ObjectId::new(1, 0)).unwrap().as_dict().unwrap();
        assert!(catalog.get(b"Gone").unwrap().is_null(), "{name}");
        assert_eq!(
            catalog.get(b"Kept").and_then(Object::as_reference),
            Some(ObjectId::new(4, 0)),
            "{name}"
        );
        let stream = back.get(ObjectId::new(2, 0)).unwrap().as_stream().unwrap();
        assert!(stream.dict.get(b"Gone").unwrap().is_null(), "{name}");
        let array = back.get(ObjectId::new(3, 0)).unwrap().as_array().unwrap();
        assert!(array[0].is_null(), "{name}");
        let info = back.trailer().dict().get(b"Info").unwrap();
        assert!(info.is_null(), "{name}: {info:?}");
        assert!(
            written.base.trailer.get(b"Info").unwrap().is_null(),
            "{name}"
        );
        // 4, named and not written, taken by none of the writer's own.
        assert!(back.get(ObjectId::new(4, 0)).is_err(), "{name}");
        assert!(!written.section.lists(4), "{name}");
        if encryptor.is_some() {
            let encrypt = back.trailer().dict().get(b"Encrypt").unwrap();
            assert_eq!(encrypt.as_reference(), Some(ObjectId::new(5, 0)), "{name}");
        }
        if pack.is_some() {
            assert_eq!(object_streams_of(&back), [ObjectId::new(5, 0)], "{name}");
            assert_eq!(back.facts().max_stream, Some(6), "{name}");
        }
    }
}

/// An object written anew under a renumbering is the bytes its value
/// renumbered in memory writes at its new number, and so is the file: plain
/// and under RC4, AES-128 and AES-256 (the test writer's derived IVs), a
/// table reversed and a stream packed shifted (packed by number, which
/// shifting keeps in order).
#[test]
fn written_anew_renumbered_is_the_value_renumbered_written() {
    let (plain, trailer) = plaintext();
    let methods = derived_methods();
    let encryptors = (methods.iter())
        .filter(|m| ["RC4-128", "AES-128", "AES-256 R6"].contains(&m.name))
        .map(|m| (m.name, Some(&m.encryptor)));
    let ids: Vec<ObjectId> = (plain.iter().map(|(n, _)| ObjectId::new(*n, 0)))
        .chain([ObjectId::new(ENCRYPT, 0)])
        .collect();
    for (name, encryptor) in std::iter::once(("plain", None)).chain(encryptors) {
        let ways = [
            (XrefKind::Table, None, reversed(&ids)),
            (
                XrefKind::Stream,
                Some(write::Pack::DEFAULT),
                shifted(&ids, ENCRYPT + 1),
            ),
        ];
        for (kind, pack, map) in ways {
            let name = format!("{name}, {kind:?}");
            let to = by(&map);
            let mut options = options(kind, pack);
            options.renumber = Some(&to);
            let mut out = Vec::new();
            write::full(
                &mut out,
                bodies(&plain),
                &trailer,
                encryptor,
                None,
                &options,
            )
            .unwrap();
            // The same objects renumbered in memory, written at their
            // numbers, under the encryptor in the numbers written.
            let moved: Vec<(ObjectId, Object)> = (plain.iter())
                .map(|(n, o)| {
                    let mut o = o.clone();
                    o.renumber(&to);
                    (to(ObjectId::new(*n, 0)).unwrap(), o)
                })
                .collect();
            let mut held = Object::from(trailer.clone());
            held.renumber(&to);
            let held = held.as_dict().unwrap().clone();
            let renumbered = encryptor.map(|e| e.renumbered(&to));
            let mut options = self::options(kind, pack);
            options.encrypt_at = None;
            let mut want = Vec::new();
            let given = moved.iter().map(|(id, o)| (*id, write::Body::from(o)));
            write::full(
                &mut want,
                given,
                &held,
                renumbered.as_deref(),
                None,
                &options,
            )
            .unwrap();
            assert_eq!(out, want, "{name}");
        }
    }
}

/// [`Pack::groups`](write::Pack::groups) is given the numbers the packed
/// objects are given at, under a renumbering as without, and a group that
/// names a number they're written at instead is refused by it.
#[test]
fn groups_are_given_the_numbers_objects_are_given_at() {
    let (plain, trailer) = with_many(20);
    let ids: Vec<ObjectId> = plain.iter().map(|(n, _)| ObjectId::new(*n, 0)).collect();
    let map = shifted(&ids, 100);
    let to = by(&map);
    let seen = std::sync::Mutex::new(Vec::new());
    let groups = |numbers: &[u32]| {
        seen.lock().unwrap().push(numbers.to_vec());
        vec![numbers.to_vec()]
    };
    let mut pack = write::Pack::DEFAULT;
    pack.groups = Some(&groups);
    let mut options = options(XrefKind::Stream, Some(pack));
    options.renumber = Some(&to);
    let mut out = Vec::new();
    write::full(&mut out, bodies(&plain), &trailer, None, None, &options).unwrap();
    let packed: Vec<u32> = (plain.iter())
        .filter(|(n, o)| write::packable(ObjectId::new(*n, 0), o))
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(*seen.lock().unwrap(), std::slice::from_ref(&packed));
    let back = open(&out);
    assert!(sound(&back), "{:?}", back.faults());
    assert_moved(
        &open(&whole(&plain, &trailer, XrefKind::Table, None)),
        &back,
        &ids,
        &to,
        "",
    );
    let written = |numbers: &[u32]| vec![vec![numbers[0] + 100]];
    let mut pack = write::Pack::DEFAULT;
    pack.groups = Some(&written);
    options.pack = Some(pack);
    let mut out = Vec::new();
    let refused = write::full(&mut out, bodies(&plain), &trailer, None, None, &options);
    assert_eq!(refused, Err(Error::Group(packed[0] + 100)));
}

/// After a whole file written under a renumbering, what it wrote says so,
/// its trailer and its encryption dictionary in the numbers written; an
/// update after it given a document's objects as read, or a reading, is
/// refused, nothing written, as each would be written over another object
/// (in a plain file, where nothing else would refuse it); given an object
/// built at a number written, plain and under each method, by the
/// encryptor in the numbers written, it's written, and read back; the
/// encryptor as read is refused there, its dictionary elsewhere. Under RC4
/// the numbers written are those the whole file says it moved to
/// ([`write::Written::regenerated`]), and a string changed there is a new
/// plaintext under a keystream the file used: refused, but where the
/// encryptor is told to reuse keystreams, which writes it, saying so.
#[test]
fn an_update_after_a_renumbered_whole_file_is_given_its_numbers() {
    let file = spelled();
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
    let map = reversed(&ids);
    let to = by(&map);
    let mut options = write::Options::DEFAULT;
    options.renumber = Some(&to);
    let mut out = Vec::new();
    let written = write::document(&mut out, &doc, None, Some(&reading), &options).unwrap();
    let base = &written.base;
    assert!(base.renumbered);
    assert_eq!(
        base.trailer.get(b"Root").and_then(Object::as_reference),
        Some(map[&ObjectId::new(1, 0)])
    );
    let plain = write::Options::DEFAULT;
    for from in [Some(&reading as &dyn write::ReadFrom), None] {
        let mut updated = out.clone();
        let refused = write::update(&mut updated, base, write::bodies(&doc), None, from, &plain);
        assert_eq!(refused, Err(Error::Renumbered));
        assert_eq!(updated, out);
    }
    let built = Object::from(dict! { "Built" => true });
    let mut updated = out.clone();
    let given = [(ObjectId::new(3, 0), write::Body::from(&built))];
    let refused = write::update(
        &mut updated,
        base,
        given.clone(),
        None,
        Some(&reading),
        &plain,
    );
    assert_eq!(refused, Err(Error::Renumbered));
    assert_eq!(updated, out);
    let second = write::update(&mut updated, base, given, None, None, &plain).unwrap();
    assert!(second.unwrap().base.renumbered);
    let back = open(&updated);
    assert!(sound(&back), "{:?}", back.faults());
    assert_eq!(value(&back, ObjectId::new(3, 0)), built);
    assert_moved(
        &reading,
        &back,
        &[ObjectId::new(1, 0), ObjectId::new(2, 0)],
        &to,
        "updated",
    );
    assert_eq!(
        Error::Renumbered.to_string(),
        "the file was written under a renumbering, so an update after it is given objects at its \
         numbers, built or edited, and no reading"
    );

    // Encrypted: the encryption dictionary moved with the rest.
    let (plain_objects, trailer) = plaintext();
    let methods = methods();
    for method in standard(&methods) {
        let name = method.name;
        let source = encrypted_by(&method.encryptor, &plain_objects, &trailer, XrefKind::Table);
        let reading = opened(&source, "user");
        let doc = reading.to_document().unwrap();
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
        let map = reversed(&ids);
        let to = by(&map);
        let mut options = write::Options::DEFAULT;
        options.renumber = Some(&to);
        let mut out = Vec::new();
        let written =
            write::document(&mut out, &doc, Some(&own), Some(&reading), &options).unwrap();
        let to = landed(&written.regenerated, &to);
        let rc4 = name.starts_with("RC4");
        assert_eq!(written.regenerated.is_empty(), !rc4, "{name}");
        let renumbered = own.renumbered(&to).into_owned();
        assert_eq!(
            renumbered.at(),
            Some(map[&ObjectId::new(ENCRYPT, 0)]),
            "{name}"
        );
        assert_eq!(
            written.base.encryption.as_ref().map(as_written),
            Some(as_written(renumbered.dictionary())),
            "{name}"
        );
        let mut info = handed(&reading, ObjectId::new(13, 0));
        info.as_dict_mut()
            .unwrap()
            .set("Title", lit(b"a title updated"));
        let at = to(ObjectId::new(13, 0)).unwrap();
        let given = [(at, write::Body::from(&info))];
        let mut refused = out.clone();
        let wrong = write::update(
            &mut refused,
            &written.base,
            given.clone(),
            Some(&own),
            None,
            &plain,
        );
        assert_eq!(wrong, Err(Error::Unmatched), "{name}");
        assert_eq!(refused, out, "{name}");
        let encryptor = match rc4 {
            true => {
                let wrong = write::update(
                    &mut refused,
                    &written.base,
                    given.clone(),
                    Some(&renumbered),
                    None,
                    &plain,
                );
                let why = write::Unencryptable::Keystream;
                assert_eq!(wrong, Err(Error::Encrypt { id: at, why }), "{name}");
                assert_eq!(refused, out, "{name}");
                renumbered.reusing_rc4_keystreams()
            }
            false => renumbered,
        };
        let mut updated = out.clone();
        let second = write::update(
            &mut updated,
            &written.base,
            given,
            Some(&encryptor),
            None,
            &plain,
        )
        .unwrap()
        .unwrap();
        let reused: &[ObjectId] = if rc4 { &[at] } else { &[] };
        assert_eq!(second.keystreams_reused, reused, "{name}");
        assert!(!in_clear(&updated, b"a title updated"), "{name}");
        let back = opened(&updated, "user");
        assert!(sound(&back), "{name}: {:?}", back.faults());
        assert_eq!(value(&back, at), info, "{name}");
        assert_moved(
            &reading,
            &back,
            &[ObjectId::new(4, 0), ObjectId::new(5, 0)],
            &to,
            name,
        );
    }
}

/// [`listed`] under each method, its encryption dictionary at [`ENCRYPT`],
/// written whole by its document and reading under its own encryption, a
/// table and, where it packs, a stream packed, under each renumbering:
/// reversed, shifted, dense (passing over the numbers it lists free), and
/// the encryption dictionary's number swapped with the Info's, so that a
/// string is written where the dictionary was, the rest copied. Read back
/// by each password that opens the source, every object is the source's
/// at its number; what the list encrypts isn't in the clear, and what it
/// leaves in the clear is, the document's metadata moved among them under
/// `/EncryptMetadata false`, and its dictionary's string not.
#[test]
fn each_method_writes_whole_renumbered_with_nothing_in_the_clear() {
    let (plain, trailer) = listed();
    for method in methods() {
        let source = encrypted_by(&method.encryptor, &plain, &trailer, XrefKind::Table);
        let reading = opened(&source, "user");
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let doc = reading.to_document().unwrap();
        let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
        let kept = written_of(&doc);
        let free: std::collections::BTreeSet<u32> = own.free_numbers().map(|(n, _)| n).collect();
        let mut swapped: Map = ids.iter().map(|&id| (id, id)).collect();
        swapped.insert(ObjectId::new(ENCRYPT, 0), ObjectId::new(13, 0));
        swapped.insert(ObjectId::new(13, 0), ObjectId::new(ENCRYPT, 0));
        let maps = [
            ("reversed", reversed(&ids)),
            ("shifted", shifted(&ids, ENCRYPT + 1)),
            ("dense", dense(&kept, |_| None, &free)),
            ("swapped", swapped),
        ];
        let passwords: Vec<&str> = ["user", "owner"]
            .into_iter()
            .filter(|p| matches!(opened(&source, p).encryption(), Encryption::Opened { .. }))
            .collect();
        for (way, map) in &maps {
            let to = by(map);
            let mut ways = vec![(XrefKind::Table, None)];
            if own.packs() {
                ways.push((XrefKind::Stream, Some(write::Pack::DEFAULT)));
            }
            for (kind, pack) in ways {
                let name = format!("{}, {way}, {kind:?}", method.name);
                let mut options = options(kind, pack);
                options.renumber = Some(&to);
                let mut out = Vec::new();
                let written =
                    write::document(&mut out, &doc, Some(&own), Some(&reading), &options).unwrap();
                let to = landed(&written.regenerated, &to);
                for (text, encrypted) in listed_rows(&method) {
                    let said = String::from_utf8_lossy(text);
                    assert_eq!(in_clear(&out, text), !encrypted, "{name}: {said:?}");
                }
                for password in &passwords {
                    let back = opened(&out, password);
                    let name = format!("{name}, by {password}");
                    assert!(sound(&back), "{name}: {:?}", back.faults());
                    assert_moved(&reading, &back, &kept, &to, &name);
                }
            }
        }
    }
}

/// [`plaintext`] as the test writer encrypts it, under each method it
/// encrypts by, the document's metadata encrypted and not, written whole
/// by its document and reading reversed, a table and a stream packed: read
/// back by the user's and the owner's password, the same objects, renumbered,
/// nothing in the clear but the metadata where it's left so (from `/V` 4).
#[test]
fn written_otherwise_files_write_whole_renumbered() {
    for kind in KINDS_ENCRYPTED {
        for encrypt_metadata in [true, false] {
            let source = written_otherwise(kind, encrypt_metadata);
            let reading = opened(&source, "user");
            let own = Encryptor::of(&reading).unwrap().unwrap();
            let doc = reading.to_document().unwrap();
            let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
            let kept = written_of(&doc);
            let map = reversed(&ids);
            let to = by(&map);
            for (xref, pack) in [
                (XrefKind::Table, None),
                (XrefKind::Stream, Some(write::Pack::DEFAULT)),
            ] {
                let name = format!("{kind:?}, metadata encrypted: {encrypt_metadata}, {xref:?}");
                let mut options = options(xref, pack);
                options.renumber = Some(&to);
                let mut out = Vec::new();
                let written =
                    write::document(&mut out, &doc, Some(&own), Some(&reading), &options).unwrap();
                let to = landed(&written.regenerated, &to);
                // `/EncryptMetadata` is `/V` 4's and later's.
                let filters = !matches!(kind, Kind::Rc4By40 | Kind::Rc4By128);
                for text in SECRETS {
                    let clear = text == XMP && !encrypt_metadata && filters;
                    let said = String::from_utf8_lossy(text);
                    assert_eq!(in_clear(&out, text), clear, "{name}: {said:?}");
                }
                for password in ["user", "owner"] {
                    let back = opened(&out, password);
                    assert!(sound(&back), "{name}: {:?}", back.faults());
                    assert_moved(&reading, &back, &kept, &to, &format!("{name}, {password}"));
                }
            }
        }
    }
}

/// A note in the crypt filters [`with_filters_by_reference`]'s encryption
/// dictionary refers to.
const CF_NOTE: &[u8] = b"a crypt filter's note";

/// [`plaintext`] encrypted under `kind` by a dictionary whose `/CF` is
/// object 41, with a note ([`CF_NOTE`]), which a reader reads before it
/// has a key: the dictionary at [`ENCRYPT`], or direct in the trailer.
fn with_filters_by_reference(kind: Kind, direct: bool) -> Vec<u8> {
    let (mut plain, trailer) = plaintext();
    let mut dict = dictionary_of(kind, true);
    let mut filters = dict.remove(b"CF").unwrap();
    filters.as_dict_mut().unwrap().set("Note", lit(CF_NOTE));
    dict.set("CF", Object::reference(41));
    // A source of that dictionary, with its /CF as object 41.
    let id = Object::hex(ID);
    let mut source_trailer = dict! { "Root" => Object::reference(1), "ID" => vec![id.clone(), id] };
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut section = Section::full(0);
    let mut objects = vec![(1, catalog()), (41, filters.clone())];
    match direct {
        true => source_trailer.set("Encrypt", dict.clone()),
        false => {
            objects.push((ENCRYPT, Object::from(dict.clone())));
            source_trailer.set("Encrypt", Object::reference(ENCRYPT));
        }
    }
    for (n, o) in &objects {
        let pos = serialize::indirect(&mut out, ObjectId::new(*n, 0), o).unwrap();
        section.insert(
            *n,
            Entry::InUse {
                offset: pos,
                generation: 0,
            },
        );
    }
    let pos = out.len();
    section.table(&mut out, source_trailer, pos).unwrap();
    let encryptor = encryptor_of(&out);
    assert!(
        encryptor.dictionary_object(ObjectId::new(41, 0)),
        "{kind:?}"
    );
    plain.retain(|(n, _)| *n != 41);
    plain.push((41, filters));
    encrypted_by(&encryptor, &plain, &trailer, XrefKind::Table)
}

/// What the encryption dictionary refers to, read before a reader has a
/// key, stays in the clear at the number it's written at, and what's
/// written at the number it had is encrypted, as any object: here its
/// `/CF`, by reference, with a note, moved, and the Info, with its title,
/// put at its number; under AES-128 and AES-256, with the dictionary at a
/// number and direct in the trailer, where it stays, its `/CF` renumbered;
/// with a table, and packed, the `/CF` on its own, out of object streams.
#[test]
fn an_encryption_dictionary_s_referent_moves_in_the_clear() {
    for (kind, direct) in [
        (Kind::Aes128, false),
        (Kind::Aes256, false),
        (Kind::Aes128, true),
        (Kind::Aes256, true),
    ] {
        let name = format!("{kind:?}, direct: {direct}");
        let source = with_filters_by_reference(kind, direct);
        let reading = opened(&source, "user");
        let own = Encryptor::of(&reading).unwrap().unwrap();
        assert_eq!(own.direct(), direct, "{name}");
        let doc = reading.to_document().unwrap();
        let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
        let mut map: Map = ids.iter().map(|&id| (id, id)).collect();
        map.insert(ObjectId::new(41, 0), ObjectId::new(50, 0));
        map.insert(ObjectId::new(13, 0), ObjectId::new(41, 0));
        let to = by(&map);
        for (kind, pack) in [
            (XrefKind::Table, None),
            (XrefKind::Stream, Some(write::Pack::DEFAULT)),
        ] {
            let name = format!("{name}, {kind:?}");
            let mut options = options(kind, pack);
            options.renumber = Some(&to);
            let mut out = Vec::new();
            write::document(&mut out, &doc, Some(&own), Some(&reading), &options).unwrap();
            assert!(!in_clear(&out, TITLE), "{name}: the Info at 41");
            assert!(holds(&out, CF_NOTE), "{name}: /CF at 50, on its own");
            let back = opened(&out, "user");
            assert!(sound(&back), "{name}: {:?}", back.faults());
            assert_moved(&reading, &back, &written_of(&doc), &to, &name);
            let encrypt = back.trailer().dict().get(b"Encrypt").unwrap();
            let stored = match direct {
                true => encrypt.as_dict().unwrap().clone(),
                false => {
                    let at = encrypt.as_reference().unwrap();
                    back.get(at).unwrap().as_dict().unwrap().clone()
                }
            };
            let cf = stored.get(b"CF").and_then(Object::as_reference);
            assert_eq!(cf, Some(ObjectId::new(50, 0)), "{name}");
            let direct_back = Encryptor::of(&back).unwrap().unwrap().direct();
            assert_eq!(direct_back, direct, "{name}");
        }
    }
}

/// A whole file under a renumbering that puts another object at the
/// number of what the encryption dictionary refers to is refused, nothing
/// written ([`Error::Moved`], naming that by the number it's given at): its
/// `/CF`, by reference, and the Info given one number, the Info given and
/// the `/CF` not, which would leave the Info's title in the clear where a
/// reader reads the `/CF`; under AES-128 and AES-256, the dictionary at a
/// number and direct, with a table and packed. Given the `/CF` there
/// instead, it's written, in the clear, the Info's title nowhere.
#[test]
fn a_renumbering_that_puts_an_object_at_a_referent_s_number_is_refused() {
    for (kind, direct) in [
        (Kind::Aes128, false),
        (Kind::Aes256, false),
        (Kind::Aes128, true),
        (Kind::Aes256, true),
    ] {
        let source = with_filters_by_reference(kind, direct);
        let reading = opened(&source, "user");
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let doc = reading.to_document().unwrap();
        let mut map: Map = doc.objects().map(|(id, _)| (id, id)).collect();
        map.insert(ObjectId::new(41, 0), ObjectId::new(50, 0));
        map.insert(ObjectId::new(13, 0), ObjectId::new(50, 0));
        let to = by(&map);
        for (xref, pack) in [
            (XrefKind::Table, None),
            (XrefKind::Stream, Some(write::Pack::DEFAULT)),
        ] {
            let name = format!("{kind:?}, direct: {direct}, {xref:?}");
            let mut options = options(xref, pack);
            options.renumber = Some(&to);
            // Each left out, and what's then written.
            let cases = [
                ([41, ENCRYPT], Err(Error::Moved(ObjectId::new(41, 0)))),
                ([13, ENCRYPT], Ok(())),
            ];
            for (left, want) in cases {
                let bodies = write::bodies(&doc).filter(|(id, _)| !left.contains(&id.number));
                let mut out = b"held".to_vec();
                let trailer = doc.trailer.dict();
                let written = write::full(
                    &mut out,
                    bodies,
                    trailer,
                    Some(&own),
                    Some(&reading),
                    &options,
                );
                assert_eq!(written.map(|_| ()), want, "{name}: {left:?} left out");
                match want {
                    Err(_) => assert_eq!(out, b"held", "{name}"),
                    Ok(()) => {
                        assert!(holds(&out, CF_NOTE), "{name}: /CF at 50, in the clear");
                        assert!(!in_clear(&out, TITLE), "{name}");
                    }
                }
            }
        }
    }
}

/// No object of the writer's own, an object stream, the cross-reference
/// stream or a new encryption dictionary, is numbered at the number of
/// what an encryption dictionary refers to, which a reader reads in the
/// clear, whether it's given or not: the `/CF` by reference left out,
/// packed, under AES-128 and AES-256, at its own number with no
/// renumbering and under the identity, and moved to the first number past
/// every object and to the next, where the object stream and the
/// cross-reference stream would go; the Info's title nowhere in the clear.
#[test]
fn no_object_of_the_writer_s_own_is_at_a_referent_s_number() {
    for kind in [Kind::Aes128, Kind::Aes256] {
        let source = with_filters_by_reference(kind, false);
        let reading = opened(&source, "user");
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let doc = reading.to_document().unwrap();
        let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
        for moved in [None, Some(41), Some(42)] {
            let name = format!("{kind:?}, /CF at {moved:?}");
            let mut map: Map = ids.iter().map(|&id| (id, id)).collect();
            if let Some(n) = moved {
                map.insert(ObjectId::new(41, 0), ObjectId::new(n, 0));
            }
            let to = by(&map);
            let mut options = options(XrefKind::Stream, Some(write::Pack::DEFAULT));
            if moved.is_some() {
                options.renumber = Some(&to);
            }
            let bodies =
                write::bodies(&doc).filter(|(id, _)| id.number != 41 && id.number != ENCRYPT);
            let mut out = Vec::new();
            let trailer = doc.trailer.dict();
            let written = write::full(
                &mut out,
                bodies,
                trailer,
                Some(&own),
                Some(&reading),
                &options,
            );
            let written = written.unwrap();
            let at = moved.unwrap_or(41);
            // Listed free, at its next generation, where the file read
            // listed it and this one writes nothing there.
            let free = Entry::Free { generation: 1 };
            let listed = (moved != Some(42)).then_some(free);
            assert_eq!(written.section.get(at), listed, "{name}");
            assert!(!in_clear(&out, TITLE), "{name}");
        }
    }
}

/// A whole file renumbered onto a number its file lists free, to be used
/// next at generation 1, writes the object there under every method: under
/// RC4 at that generation, as its keystream at 0 may be a deleted object's,
/// listed regenerated, the catalog copied at its own; under AES at the
/// generation the renumbering gives, nothing regenerated.
#[test]
fn a_renumbering_onto_a_free_number_writes_past_its_generation_under_rc4() {
    for kind in [
        Kind::Rc4By40,
        Kind::Rc4By128,
        Kind::Aes128,
        Kind::Aes256R5,
        Kind::Aes256,
    ] {
        let name = format!("{kind:?}");
        let rc4 = matches!(kind, Kind::Rc4By40 | Kind::Rc4By128);
        let file = freed_at_one(kind);
        let reading = opened(&file, "user");
        let encryptor = Encryptor::of(&reading).unwrap();
        let doc = reading.to_document().unwrap();
        let map = Map::from([
            (ObjectId::new(1, 0), ObjectId::new(1, 0)),
            (ObjectId::new(3, 0), ObjectId::new(2, 0)),
        ]);
        let to = by(&map);
        let mut options = write::Options::DEFAULT;
        options.renumber = Some(&to);
        let mut out = Vec::new();
        let written = write::document(&mut out, &doc, encryptor.as_ref(), Some(&reading), &options);
        let written = written.unwrap();
        let regenerated = [(ObjectId::new(3, 0), ObjectId::new(2, 1))];
        let want: &[(ObjectId, ObjectId)] = if rc4 { &regenerated } else { &[] };
        assert_eq!(written.regenerated, want, "{name}");
        let to = landed(&written.regenerated, &to);
        let back = opened(&out, "user");
        assert!(sound(&back), "{name}: {:?}", back.faults());
        let at = to(ObjectId::new(3, 0)).unwrap();
        assert_eq!(
            value(&back, at),
            value(&reading, ObjectId::new(3, 0)),
            "{name}"
        );
    }
}

/// Under RC4, a whole file renumbered writes each object it moves onto a
/// number another object had in the file read at that number's next
/// generation, so under a keystream the file read didn't use: here two
/// titles of one length swapped, written at 3 1 and 2 1, listed
/// regenerated, read back so, and the XOR of the ciphertexts at number 2,
/// the file read's and the file written's, not that of the two titles.
/// An update so moving them, which can't, is refused, nothing written;
/// told to reuse keystreams, it's written, each listed, and the XOR of the
/// two at 2, both in the file, is the XOR of the two titles. Under AES-128,
/// nothing moves past the renumbering, and nothing leaks.
#[test]
fn under_rc4_a_renumbering_moves_onto_fresh_generations_and_an_update_onto_used_ones_is_refused() {
    const ONE: &[u8] = b"the first title";
    const TWO: &[u8] = b"a second title!";
    assert_eq!(ONE.len(), TWO.len());
    let objects = [
        (1, Body::from(dict! { "Type" => Object::name("Catalog") })),
        (2, Body::from(dict! { "Title" => lit(ONE) })),
        (3, Body::from(dict! { "Title" => lit(TWO) })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let xor = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a ^ b).collect::<Vec<u8>>();
    let title = |file: &[u8], id: ObjectId| {
        let locked = open(file);
        let dict = locked.get(id).unwrap().as_dict().unwrap().clone();
        match dict.get(b"Title").unwrap().value() {
            Value::String(Str::Encrypted(bytes), _) => bytes.to_vec(),
            other => panic!("{other:?}"),
        }
    };
    let (two, three) = (ObjectId::new(2, 0), ObjectId::new(3, 0));
    for kind in [Kind::Rc4By128, Kind::Aes128] {
        let rc4 = kind == Kind::Rc4By128;
        let file = fixture::encrypted(&settings(kind, true), &objects, root.clone());
        let reading = opened(&file, "user");
        let encryptor = Encryptor::of(&reading).unwrap().unwrap();
        let doc = reading.to_document().unwrap();
        let map = Map::from([
            (ObjectId::new(1, 0), ObjectId::new(1, 0)),
            (two, three),
            (three, two),
        ]);
        let to = by(&map);
        let mut options = write::Options::DEFAULT;
        options.renumber = Some(&to);
        let mut out = Vec::new();
        let written =
            write::document(&mut out, &doc, Some(&encryptor), Some(&reading), &options).unwrap();
        let moved = [(two, ObjectId::new(3, 1)), (three, ObjectId::new(2, 1))];
        let want: &[(ObjectId, ObjectId)] = if rc4 { &moved } else { &[] };
        assert_eq!(written.regenerated, want, "{kind:?}");
        assert!(written.base.renumbered, "{kind:?}");
        let landed = landed(&written.regenerated, &to);
        let at = landed(three).unwrap();
        let back = opened(&out, "user");
        assert_eq!(value(&back, at), value(&reading, three), "{kind:?}");
        let leaks = xor(&title(&file, two), &title(&out, at)) == xor(ONE, TWO);
        assert!(!leaks, "{kind:?}: whole");
        // An update, the encryption dictionary where it is: refused under
        // RC4, but where it's told to reuse keystreams.
        let base = write::Base::of(&reading).unwrap();
        let swapped = moving(&reading, &[(2, 3), (3, 2)]);
        let to = by(&swapped);
        let mut options = write::Options::DEFAULT;
        options.renumber = Some(&to);
        let from: Option<&dyn write::ReadFrom> = Some(&reading);
        let mut updated = file.clone();
        let given = write::bodies(&doc);
        let refused = write::update(&mut updated, &base, given, Some(&encryptor), from, &options);
        let encryptor = match rc4 {
            true => {
                let why = write::Unencryptable::Keystream;
                // Named where it would be written: the first title at 3.
                assert_eq!(refused, Err(Error::Encrypt { id: three, why }), "{kind:?}");
                assert_eq!(updated, file, "{kind:?}");
                encryptor.reusing_rc4_keystreams()
            }
            false => {
                updated = file.clone();
                encryptor
            }
        };
        let given = write::bodies(&doc);
        let written = write::update(&mut updated, &base, given, Some(&encryptor), from, &options);
        let written = written.unwrap().unwrap();
        let reused: &[ObjectId] = if rc4 { &[two, three] } else { &[] };
        assert_eq!(written.keystreams_reused, reused, "{kind:?}");
        let back = opened(&updated, "user");
        assert_eq!(value(&back, two), value(&reading, three), "{kind:?}");
        let leaks = xor(&title(&file, two), &title(&updated, two)) == xor(ONE, TWO);
        assert_eq!(leaks, rc4, "{kind:?}, updated");
    }
}

/// An RC4 file whose sections list more of its numbers than its newest
/// entries say: the test writer's objects 1 to 6 and 9 (a catalog, its page
/// tree, a page with a string and its contents, a stream, two dictionaries
/// with a string each), its encryption dictionary at 10, number 7 listed
/// free to be used next at generation 3 and 8 at 0; then an update, told to
/// reuse keystreams, rewriting 4 with another string, writing 6 again at
/// generation 1, and a new object at 11.
pub(crate) fn rc4_revised() -> Vec<u8> {
    let r = Object::reference;
    let page = dict! {
        "Type" => Object::name("Page"), "Parent" => r(2), "Contents" => r(5), "Title" => lit(b"a page"),
        "Resources" => Dict::new(),
    };
    let media = vec![
        Object::from(0),
        Object::from(0),
        Object::from(100),
        Object::from(100),
    ];
    let pages = dict! {
        "Type" => Object::name("Pages"),
        "Kids" => vec![r(3)],
        "Count" => 1,
        "MediaBox" => media,
    };
    let objects = [
        (
            1,
            Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
        ),
        (2, Body::from(pages)),
        (3, Body::from(page)),
        (4, Body::from(dict! { "Title" => lit(b"four") })),
        (5, Body::stream(Dict::new(), b"(a secret stream) Tj")),
        (6, Body::from(dict! { "Note" => lit(b"six") })),
        (9, Body::from(dict! { "Note" => lit(b"nine") })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let mut file = fixture::encrypted(&settings(Kind::Rc4By128, true), &objects, root);
    // 7's row, the first free one after 0's.
    let row: &[u8] = b"0000000000 00000 f \n";
    let at = file.windows(row.len()).position(|w| w == row).unwrap();
    file[at..at + row.len()].copy_from_slice(b"0000000000 00003 f \n");
    let reading = opened(&file, "user");
    let encryptor = Encryptor::of(&reading).unwrap().unwrap();
    let encryptor = encryptor.reusing_rc4_keystreams();
    let base = write::Base::of(&reading).unwrap();
    let four = Object::from(dict! { "Title" => lit(b"four, again") });
    let six = Object::from(dict! { "Note" => lit(b"six, anew") });
    let eleven = Object::from(dict! { "Note" => lit(b"eleven") });
    let given = [
        (ObjectId::new(4, 0), write::Body::from(&four)),
        (ObjectId::new(6, 1), write::Body::from(&six)),
        (ObjectId::new(11, 0), write::Body::from(&eleven)),
    ];
    let options = write::Options::DEFAULT;
    let from: Option<&dyn write::ReadFrom> = Some(&reading);
    let written = write::update(&mut file, &base, given, Some(&encryptor), from, &options);
    let reused = written.unwrap().unwrap().keystreams_reused;
    assert_eq!(reused, [ObjectId::new(4, 0)]);
    file
}

/// Each row every section of `pdf` lists: its number, its generation and
/// what it says.
fn every_row(pdf: &Reading<Arc<[u8]>>) -> Vec<(u32, u16, XrefEntry)> {
    let sections = pdf.sections().unwrap();
    (sections.sections.iter())
        .flat_map(|section| &section.rows)
        .filter_map(|row| Some((row.number, row.generation, row.entry?)))
        .collect()
}

/// Whether RC4's keystream at `at` is one none of `rows` shows used: no row
/// of its number in use at an offset at its generation or past it, nor free
/// past it.
fn unused_by(rows: &[(u32, u16, XrefEntry)], at: ObjectId) -> bool {
    (rows.iter().filter(|(n, ..)| *n == at.number)).all(|&(_, g, entry)| match entry {
        XrefEntry::InUse { .. } => at.generation > g,
        XrefEntry::Compressed { .. } => true,
        _ => at.generation >= g,
    })
}

/// Under RC4, a whole file writes each object it writes anew at a number and
/// generation no section of the file read lists in use, at or past it, nor
/// free past it: an earlier revision's rows count beside the newest's, an
/// object written over and a generation used before among them; and what it
/// copies keeps its own number and generation; one as read it packs is
/// encrypted with its object stream, at a keystream unused. With a table and
/// a stream, packed and not, and renumbered, a body moved onto a number
/// listed free at generation 3, and not; each listed regenerated, read back
/// by the reader, each object the document's at the number the write says,
/// and nothing in the clear.
#[test]
fn under_rc4_a_whole_file_writes_what_it_writes_anew_past_every_generation_any_section_lists() {
    let file = rc4_revised();
    let reading = opened(&file, "user");
    let own = Encryptor::of(&reading).unwrap().unwrap();
    let rows = every_row(&reading);
    // More than the newest entries say: 4 and 6 at 0 in the first section.
    assert!(
        rows.iter()
            .any(|&(n, g, e)| (n, g) == (6, 0) && e != XrefEntry::Free)
    );
    assert!(rows.contains(&(7, 3, XrefEntry::Free)));
    let mut doc = reading.to_document().unwrap();
    doc.catalog_mut().unwrap().set("Edited", true);
    let (page, six) = (ObjectId::new(3, 0), ObjectId::new(6, 1));
    doc.get_dict_mut(page)
        .unwrap()
        .set("Title", lit(b"a page, edited"));
    doc.get_dict_mut(six)
        .unwrap()
        .set("Note", lit(b"six, edited"));
    let edited = [ObjectId::new(1, 0), page, six];
    let kept = written_of(&doc);
    let mut map: Map = kept.iter().map(|&id| (id, id)).collect();
    map.insert(ObjectId::new(9, 0), ObjectId::new(7, 0));
    let to = by(&map);
    let identity = |id| Some(id);
    let want = |id: ObjectId, landed: &dyn Fn(ObjectId) -> Option<ObjectId>| {
        let mut o = unplaced(doc.get(id).unwrap());
        if let Some(stream) = o.as_stream_mut() {
            stream.data = Data::Bytes(reading.data(id).unwrap().into_owned());
        }
        o.renumber(landed);
        o
    };
    let layouts = [
        (XrefKind::Table, None),
        (XrefKind::Stream, None),
        (XrefKind::Stream, Some(write::Pack::DEFAULT)),
    ];
    let mut copies = 0;
    for renumbered in [false, true] {
        for (kind, pack) in layouts {
            let name = format!(
                "{kind:?}, packed {}, renumbered {renumbered}",
                pack.is_some()
            );
            let mut options = options(kind, pack);
            let caller: &dyn Fn(ObjectId) -> Option<ObjectId> = match renumbered {
                true => &to,
                false => &identity,
            };
            if renumbered {
                options.renumber = Some(&to);
            }
            let mut out = Vec::new();
            let written =
                write::document(&mut out, &doc, Some(&own), Some(&reading), &options).unwrap();
            assert!(written.base.renumbered, "{name}");
            assert!(written.keystreams_reused.is_empty(), "{name}");
            for &(given, at) in &written.regenerated {
                let was = caller(given).unwrap();
                assert!(
                    !unused_by(&rows, was),
                    "{name}: {given:?} moved from {was:?}"
                );
                assert_eq!(at.number, was.number, "{name}: {given:?}");
            }
            let landed = landed(&written.regenerated, caller);
            let moved: Vec<ObjectId> = written.regenerated.iter().map(|&(g, _)| g).collect();
            for want_moved in edited {
                assert!(moved.contains(&want_moved), "{name}: {want_moved:?}");
            }
            if renumbered {
                let nine = landed(ObjectId::new(9, 0));
                assert_eq!(nine, Some(ObjectId::new(7, 3)), "{name}");
            }
            for id in &kept {
                let at = landed(*id).unwrap();
                match written.section.get(at.number) {
                    Some(Entry::InUse { offset, generation }) => {
                        assert_eq!(generation, at.generation, "{name}: {id:?}");
                        // As read, its references spliced as they're named.
                        let copy = (doc.record(*id)).is_some_and(|record| {
                            let object = reading.get(*id).unwrap();
                            let copy = copy_of(&reading, record, object, at, &landed);
                            out[offset..].starts_with(&copy)
                        });
                        match copy {
                            true => {
                                assert_eq!(at, *id, "{name}: a copy keeps its own");
                                copies += 1;
                            }
                            false => assert!(unused_by(&rows, at), "{name}: {id:?} at {at:?}"),
                        }
                    }
                    // In an object stream, encrypted with it under its
                    // keystream, unused: at its own number as read, or one
                    // unused, so that it's unused where it's written on its
                    // own instead.
                    Some(Entry::Compressed { stream, .. }) => {
                        let as_read = !edited.contains(id) && at == *id;
                        assert!(as_read || unused_by(&rows, at), "{name}: {id:?} at {at:?}");
                        let container = ObjectId::new(stream, 0);
                        assert!(unused_by(&rows, container), "{name}: {container:?}");
                    }
                    other => panic!("{name}: {id:?} at {at:?}: {other:?}"),
                }
            }
            let back = opened(&out, "user");
            assert!(sound(&back), "{name}: {:?}", back.faults());
            for id in &kept {
                let at = landed(*id).unwrap();
                assert_alike(&handed(&back, at), &want(*id, &landed), &name);
            }
            for text in [
                &b"a page, edited"[..],
                b"six, edited",
                b"nine",
                b"a secret stream",
            ] {
                assert!(
                    !in_clear(&out, text),
                    "{name}: {:?}",
                    String::from_utf8_lossy(text)
                );
            }
        }
    }
    assert!(copies > 0, "copies at their own");
}

/// Under RC4, an object written anew whose number's generations are spent,
/// one in use at 65,534 whose next would be 65,535, a free entry's last,
/// goes to a number past every one the file read lists, at generation 0,
/// every reference to it with it, and listed regenerated; its own number
/// is listed free at 65,535, never to be used again. Read back so.
#[test]
fn under_rc4_an_object_whose_generations_are_spent_moves_to_a_fresh_number() {
    let r = Object::reference;
    let objects = [
        (
            1,
            Body::from(dict! { "Type" => Object::name("Catalog"), "Two" => r(2) }),
        ),
        (2, Body::from(dict! { "Note" => lit(b"two") })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let mut file = fixture::encrypted(&settings(Kind::Rc4By128, true), &objects, root);
    let reading = opened(&file, "user");
    let own = Encryptor::of(&reading).unwrap().unwrap();
    let base = write::Base::of(&reading).unwrap();
    let spent = ObjectId::new(2, 65534);
    let catalog =
        Object::from(dict! { "Type" => Object::name("Catalog"), "Two" => Object::from(spent) });
    let two = Object::from(dict! { "Note" => lit(b"two, at its last") });
    let given = [
        (ObjectId::new(1, 0), write::Body::from(&catalog)),
        (spent, write::Body::from(&two)),
    ];
    let from: Option<&dyn write::ReadFrom> = Some(&reading);
    let options = write::Options::DEFAULT;
    write::update(&mut file, &base, given, Some(&own), from, &options).unwrap();
    let reading = opened(&file, "user");
    let past = size(&reading);
    let mut doc = reading.to_document().unwrap();
    doc.get_dict_mut(spent)
        .unwrap()
        .set("Note", lit(b"two, edited"));
    let own = Encryptor::of(&reading).unwrap().unwrap();
    let mut out = Vec::new();
    let written = write::document(&mut out, &doc, Some(&own), Some(&reading), &options).unwrap();
    let [(given, at)] = written.regenerated[..] else {
        panic!("{:?}", written.regenerated);
    };
    assert_eq!(given, spent);
    assert_eq!(at.generation, 0);
    assert!(at.number >= past, "{at:?} past {past}");
    assert_eq!(
        written.section.get(2),
        Some(Entry::Free { generation: 65535 })
    );
    let back = opened(&out, "user");
    assert!(sound(&back), "{:?}", back.faults());
    let catalog = back.get(ObjectId::new(1, 0)).unwrap().as_dict().unwrap();
    assert_eq!(catalog.get(b"Two").and_then(Object::as_reference), Some(at));
    let note = Object::from(dict! { "Note" => lit(b"two, edited") });
    assert_eq!(value(&back, at), note);
}

/// A whole file under RC4 of a reading as of an earlier section
/// (`Options::section`) writes what it writes anew past every generation
/// the file's later sections list too: here 3, which the first section
/// lists at 0 and a later update wrote at 1, goes to 2, not 1. Where the
/// file's sections from its last `startxref` don't read as far as that
/// section, any keystream may be one a later revision used: refused, naming
/// the first object RC4 would encrypt written anew, nothing written; told
/// to reuse keystreams, written, it listed.
#[test]
fn under_rc4_a_whole_file_as_of_an_earlier_section_writes_past_what_later_ones_used() {
    let objects = [
        (1, Body::from(dict! { "Type" => Object::name("Catalog") })),
        (2, Body::from(dict! { "Note" => lit(b"two") })),
        (3, Body::from(dict! { "Note" => lit(b"three") })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let mut file = fixture::encrypted(&settings(Kind::Rc4By128, true), &objects, root);
    let first = file.len();
    let reading = opened(&file, "user");
    let (section, _) = newest(&reading);
    let own = Encryptor::of(&reading).unwrap().unwrap();
    let base = write::Base::of(&reading).unwrap();
    let anew = Object::from(dict! { "Note" => lit(b"three, at 1") });
    let given = [(ObjectId::new(3, 1), write::Body::from(&anew))];
    let options = write::Options::DEFAULT;
    write::update(&mut file, &base, given, Some(&own), None, &options).unwrap();
    let edited = Object::from(dict! { "Note" => lit(b"three, edited") });
    let identity = |id| Some(id);
    for broken in [false, true] {
        let name = format!("later sections broken: {broken}");
        let mut file = file.clone();
        if broken {
            let at = first + file[first..].windows(4).position(|w| w == b"xref").unwrap();
            file[at..at + 4].copy_from_slice(b"xreg");
        }
        let passwords = [Password("user")];
        let options = Options {
            passwords: &passwords,
            section: Some(section),
            ..Options::DEFAULT
        };
        let reading = Reading::open(Arc::<[u8]>::from(&file[..]), &options).unwrap();
        let listed: Vec<_> = reading.entries().filter(|&(n, ..)| n == 3).collect();
        assert!(
            matches!(listed[..], [(3, 0, XrefEntry::InUse { .. })]),
            "{name}"
        );
        let mut doc = reading.to_document().unwrap();
        *doc.get_dict_mut(ObjectId::new(3, 0)).unwrap() = edited.as_dict().unwrap().clone();
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let mut out = Vec::new();
        let options = write::Options::DEFAULT;
        let from: Option<&dyn write::ReadFrom> = Some(&reading);
        let written = write::document(&mut out, &doc, Some(&own), from, &options);
        let at = ObjectId::new(3, 2);
        let written = match broken {
            false => written.unwrap(),
            true => {
                let why = Unencryptable::Keystream;
                assert_eq!(written, Err(Error::Encrypt { id: at, why }), "{name}");
                assert!(out.is_empty(), "{name}");
                let reusing = own.reusing_rc4_keystreams();
                let written = write::document(&mut out, &doc, Some(&reusing), from, &options);
                let written = written.unwrap();
                assert_eq!(written.keystreams_reused, [at], "{name}");
                written
            }
        };
        let landed = landed(&written.regenerated, &identity);
        assert_eq!(landed(ObjectId::new(3, 0)), Some(at), "{name}");
        let back = opened(&out, "user");
        assert!(sound(&back), "{name}: {:?}", back.faults());
        assert_eq!(value(&back, at), edited, "{name}");
    }
}

/// Under RC4, an update that changes no plaintext RC4 encrypts, a page
/// tree's `/Count`, which holds no string, is written, given the reading
/// and given none, nothing listed; one changing a string to the start of
/// the one the file has is written too, given the reading.
#[test]
fn an_rc4_update_changing_no_plaintext_is_written() {
    let r = Object::reference;
    let objects = [
        (
            1,
            Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
        ),
        (
            2,
            Body::from(
                dict! { "Type" => Object::name("Pages"), "Kids" => Vec::<Object>::new(), "Count" => 0 },
            ),
        ),
        (3, Body::from(dict! { "Title" => lit(b"a long title") })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let file = fixture::encrypted(&settings(Kind::Rc4By128, true), &objects, root);
    let reading = opened(&file, "user");
    let own = Encryptor::of(&reading).unwrap().unwrap();
    let base = write::Base::of(&reading).unwrap();
    let pages = Object::from(
        dict! { "Type" => Object::name("Pages"), "Kids" => Vec::<Object>::new(), "Count" => 1 },
    );
    let shorter = Object::from(dict! { "Title" => lit(b"a long"), "Rotate" => 90 });
    let options = write::Options::DEFAULT;
    let ways: [(&str, Option<&dyn write::ReadFrom>, ObjectId, &Object); 3] = [
        (
            "pages, the reading given",
            Some(&reading),
            ObjectId::new(2, 0),
            &pages,
        ),
        ("pages, none given", None, ObjectId::new(2, 0), &pages),
        (
            "a title's start",
            Some(&reading),
            ObjectId::new(3, 0),
            &shorter,
        ),
    ];
    for (name, from, id, object) in ways {
        let mut out = file.clone();
        let given = [(id, write::Body::from(object))];
        let written = write::update(&mut out, &base, given, Some(&own), from, &options);
        let written = written.unwrap().unwrap();
        assert!(written.keystreams_reused.is_empty(), "{name}");
        assert_eq!(value(&opened(&out, "user"), id), unplaced(object), "{name}");
    }
}

/// Under RC4, an update changing a string back to what an earlier revision
/// had at that number and generation puts no new plaintext under its
/// keystream: the versions the file holds are read in each revision, as of
/// its end (`Reading::prefix`), so it's written, nothing listed; and so is
/// one changing it to that one's start. Given no reading, nothing says what
/// the file holds, so it's refused, nothing written.
#[test]
fn an_rc4_update_changing_a_string_back_to_an_earlier_revision_s_is_written() {
    let objects = [
        (1, Body::from(dict! { "Type" => Object::name("Catalog") })),
        (2, Body::from(dict! { "Title" => lit(b"the first") })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let mut file = fixture::encrypted(&settings(Kind::Rc4By128, true), &objects, root);
    let two = ObjectId::new(2, 0);
    let reading = opened(&file, "user");
    let own = Encryptor::of(&reading).unwrap().unwrap();
    let base = write::Base::of(&reading).unwrap();
    let second = Object::from(dict! { "Title" => lit(b"the second") });
    let options = write::Options::DEFAULT;
    let reusing = own.reusing_rc4_keystreams();
    let from: Option<&dyn write::ReadFrom> = Some(&reading);
    let given = [(two, write::Body::from(&second))];
    let written = write::update(&mut file, &base, given, Some(&reusing), from, &options);
    assert_eq!(written.unwrap().unwrap().keystreams_reused, [two]);
    let reading = opened(&file, "user");
    assert_eq!(reading.revisions().len(), 2);
    assert_eq!(value(&reading, two), second);
    let own = Encryptor::of(&reading).unwrap().unwrap();
    let base = write::Base::of(&reading).unwrap();
    for title in [&b"the first"[..], b"the fir"] {
        let name = String::from_utf8_lossy(title).into_owned();
        let back_to = Object::from(dict! { "Title" => lit(title) });
        let given = [(two, write::Body::from(&back_to))];
        let mut out = file.clone();
        let from: Option<&dyn write::ReadFrom> = Some(&reading);
        let written = write::update(&mut out, &base, given.clone(), Some(&own), from, &options);
        assert!(
            written.unwrap().unwrap().keystreams_reused.is_empty(),
            "{name}"
        );
        assert_eq!(value(&opened(&out, "user"), two), back_to, "{name}");
        let mut out = file.clone();
        let refused = write::update(&mut out, &base, given, Some(&own), None, &options);
        let why = Unencryptable::Keystream;
        assert_eq!(
            refused,
            Err(Error::Encrypt { id: two, why }),
            "{name}: no reading"
        );
        assert_eq!(out, file, "{name}");
    }
}

/// Under RC4, an update after a whole file that moved what it wrote anew
/// ([`write::Written::regenerated`]) is given its objects at the numbers
/// written: a page tree moved there with no string changed is written, and
/// a new object past every number; a string changed of one moved there is
/// a new plaintext under a keystream the file used, which nothing read says
/// is there already: refused, nothing written.
#[test]
fn an_rc4_update_after_a_regenerated_whole_file_is_given_its_written_ids() {
    let r = Object::reference;
    let objects = [
        (
            1,
            Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
        ),
        (
            2,
            Body::from(
                dict! { "Type" => Object::name("Pages"), "Kids" => Vec::<Object>::new(), "Count" => 0 },
            ),
        ),
        (3, Body::from(dict! { "Title" => lit(b"three") })),
    ];
    let root = dict! { "Root" => ObjectId::new(1, 0) };
    let file = fixture::encrypted(&settings(Kind::Rc4By128, true), &objects, root);
    let reading = opened(&file, "user");
    let own = Encryptor::of(&reading).unwrap().unwrap();
    let mut doc = reading.to_document().unwrap();
    doc.get_dict_mut(ObjectId::new(2, 0))
        .unwrap()
        .set("Count", 1);
    doc.get_dict_mut(ObjectId::new(3, 0))
        .unwrap()
        .set("Title", lit(b"three, edited"));
    let options = write::Options::DEFAULT;
    let mut out = Vec::new();
    let written = write::document(&mut out, &doc, Some(&own), Some(&reading), &options).unwrap();
    let (pages, three) = (ObjectId::new(2, 1), ObjectId::new(3, 1));
    let moved = [(ObjectId::new(2, 0), pages), (ObjectId::new(3, 0), three)];
    assert_eq!(written.regenerated, moved);
    assert!(written.base.renumbered);
    let back = opened(&out, "user");
    let catalog = back.get(ObjectId::new(1, 0)).unwrap().as_dict().unwrap();
    assert_eq!(
        catalog.get(b"Pages").and_then(Object::as_reference),
        Some(pages)
    );
    let base = &written.base;
    let tree = Object::from(
        dict! { "Type" => Object::name("Pages"), "Kids" => Vec::<Object>::new(), "Count" => 2 },
    );
    let new = ObjectId::new(base.size, 0);
    let note = Object::from(dict! { "Note" => lit(b"a new one") });
    let given = [
        (pages, write::Body::from(&tree)),
        (new, write::Body::from(&note)),
    ];
    let mut updated = out.clone();
    let second = write::update(&mut updated, base, given, Some(&own), None, &options);
    assert!(second.unwrap().unwrap().keystreams_reused.is_empty());
    let back = opened(&updated, "user");
    assert!(sound(&back), "{:?}", back.faults());
    assert_eq!(value(&back, pages), tree);
    assert_eq!(value(&back, new), note);
    let title = Object::from(dict! { "Title" => lit(b"three, again") });
    let given = [(three, write::Body::from(&title))];
    let mut refused = out.clone();
    let wrong = write::update(&mut refused, base, given, Some(&own), None, &options);
    let why = Unencryptable::Keystream;
    assert_eq!(wrong, Err(Error::Encrypt { id: three, why }));
    assert_eq!(refused, out);
}

// Copies under a renumbering: an object as read written as the bytes it was
// read from, its header and the references that move written anew in place
// (rule 9); at another number only where its key isn't made of its number
// (rule 2).

/// What a copy of `object`, read as `record` in `reading`, written at `at`
/// under the renumbering `to` is: the bytes it was read from, but its header,
/// `n g obj`, of the number written where that's another, and each reference
/// `to` names otherwise, `n g R` or `null`, in place of the bytes its place
/// names. Made here as the writer doesn't make it, a reference's place found
/// by recursing.
fn copy_of<S: ByteSource>(
    reading: &Reading<S>,
    record: &Record,
    object: &Object,
    at: ObjectId,
    to: &dyn Fn(ObjectId) -> Option<ObjectId>,
) -> Vec<u8> {
    fn placed(o: &Object, out: &mut Vec<(ObjectId, Span)>) {
        match o.value() {
            Value::Ref(id) => out.push((*id, o.at().unwrap())),
            Value::Array(array) => array.iter().for_each(|o| placed(o, out)),
            Value::Dict(dict) => dict.entries().iter().for_each(|e| placed(e.value(), out)),
            Value::Stream(stream) => {
                (stream.dict.entries().iter()).for_each(|e| placed(e.value(), out))
            }
            _ => {}
        }
    }
    let bytes = reading.written(record.at).unwrap();
    let mut runs: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    if record.origin == crate::Origin::File && at != record.id {
        let header = bytes.windows(3).position(|w| w == b"obj").unwrap() + 3;
        runs.push((0, header, format!("{at} obj").into_bytes()));
    }
    let mut references = Vec::new();
    placed(object, &mut references);
    for (id, span) in references {
        let named = to(id);
        if named != Some(id) {
            let text = match named {
                Some(id) => format!("{id} R"),
                None => "null".to_string(),
            };
            let run = (
                span.start() - record.at.start(),
                span.end() - record.at.start(),
            );
            runs.push((run.0, run.1, text.into_bytes()));
        }
    }
    let mut out = Vec::new();
    let mut from = 0;
    for (start, end, text) in runs {
        out.extend_from_slice(&bytes[from..start]);
        out.extend_from_slice(&text);
        from = end;
    }
    out.extend_from_slice(&bytes[from..]);
    out
}

/// Members naming others, spelled as another writer spells them: a
/// reference in an array, one with a comment between its tokens, and one to
/// object 9, which nothing holds.
const MEMBERS_NAMING: [(u32, &[u8]); 3] = [
    (4, b"<48656C6C6F>"),
    (5, b"[ 1   2 3 0 R ]"),
    (7, b"<</UserUnit 1.50 /Up 2 % between\n0 R /Gone 9 0 R>>"),
];

/// Under a renumbering, a member's bytes go into an object stream of the
/// write's as they were read but each reference the renumbering names
/// otherwise, `null` where it names none, and the comment between a changed
/// reference's tokens gone, at the number written, under any encryption: a
/// plain file's written plain and under each method that packs, and that
/// one's, read by its password, renumbered again under its own encryption,
/// decrypted and under a new encryption. Each read back, the objects
/// renumbered, nothing in the clear where it's encrypted.
#[test]
fn members_are_copied_renumbered_into_object_streams_under_any_encryption() {
    use chacha20::ChaCha20Rng;

    let file = members_spelled_as(&MEMBERS_NAMING);
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
    let kept = written_of(&doc);
    let map = shifted(&ids, 100);
    let to = by(&map);
    let prepared = Password("new").prepared().unwrap();
    let mut rng = ChaCha20Rng::seed_from_u64(15);
    let created = Encryptor::create_with(&Protection::new(&prepared), &mut rng).unwrap();
    let mut pack = options(XrefKind::Stream, Some(write::Pack::DEFAULT));
    pack.renumber = Some(&to);
    // Its members' bytes, renumbered `by` on, in the object streams written.
    let members = |by: u32| -> [Vec<u8>; 3] {
        [
            b"<48656C6C6F>".to_vec(),
            format!("[ 1   2 {} 0 R ]", 3 + by).into_bytes(),
            format!("<</UserUnit 1.50 /Up {} 0 R /Gone null>>", 2 + by).into_bytes(),
        ]
    };
    let assert_back = |out: &[u8], password: &str, by: u32, name: &str| {
        let back = opened(out, password);
        assert!(sound(&back), "{name}: {:?}", back.faults());
        let data = object_streams_data(&back);
        for bytes in members(by) {
            assert!(
                holds(&data, &bytes),
                "{name}: {:?}",
                String::from_utf8_lossy(&bytes)
            );
        }
        back
    };
    let mut out = Vec::new();
    write::document(&mut out, &doc, None, Some(&reading), &pack).unwrap();
    let back = assert_back(&out, "", 100, "plain");
    assert_moved(&reading, &back, &kept, &to, "plain");
    let methods = methods();
    for method in methods.iter().filter(|m| m.encryptor.packs() && m.streams) {
        let name = method.name;
        let mut encrypted = Vec::new();
        let encryptor = Some(&method.encryptor);
        write::document(&mut encrypted, &doc, encryptor, Some(&reading), &pack).unwrap();
        for bytes in members(100) {
            assert!(!in_clear(&encrypted, &bytes), "{name}");
        }
        let back = assert_back(&encrypted, "user", 100, name);
        assert_moved(&reading, &back, &kept, &to, name);
        // Read by its password, and renumbered again, as it was read.
        let again = opened(&encrypted, "user");
        let doc = again.to_document().unwrap();
        let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
        let kept = written_of(&doc);
        let map = shifted(&ids, 100);
        let to = by(&map);
        let mut pack = pack;
        pack.renumber = Some(&to);
        let own = Encryptor::of(&again).unwrap().unwrap();
        for (way, encryptor, password) in [
            ("its own", Some(&own), "user"),
            ("decrypted", None, ""),
            ("created", Some(&created), "new"),
        ] {
            let name = format!("{name}, {way}");
            let mut out = Vec::new();
            write::document(&mut out, &doc, encryptor, Some(&again), &pack).unwrap();
            for bytes in members(200) {
                assert_eq!(in_clear(&out, &bytes), encryptor.is_none(), "{name}");
            }
            let back = assert_back(&out, password, 200, &name);
            assert_moved(&again, &back, &kept, &to, &name);
        }
    }
}

/// A stream whose data, and a string in its dictionary, read as a
/// reference, which its dictionary's `/Ref` is.
const DATA_NAMING: (u32, &[u8]) = (
    8,
    b"<</Length 5 /Big (15 0 R) /Ref 5 0 R>>\nstream\n5 0 R\nendstream",
);

/// Rule 9: under a renumbering, an object as read whose references aren't
/// where its bytes have them refuses the write, nothing written, as it
/// isn't what its bytes say: a reference with no place, one the
/// renumbering moves and one it doesn't, and one put in (keeping the
/// object's own span via `with_span`); two whose places are
/// swapped, so out of the order walked; one placed past the object's bytes;
/// one whose place reads as another reference; one placed on bytes that
/// read as it inside a string's token, and inside a stream's data; and a
/// member's with no place. Without a renumbering, nothing of it is asked:
/// copied as the bytes it was read from.
#[test]
fn a_copy_whose_references_aren_t_where_its_bytes_have_them_is_refused() {
    let mut objects = SPELLED.to_vec();
    objects.extend([NAMING, DATA_NAMING]);
    let file = spelled_as(&objects);
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
    // 5, 6 and 7 move; 9 is no object's.
    let mut map: Map = ids.iter().map(|&id| (id, id)).collect();
    map.extend([5, 6, 7].map(|n| (ObjectId::new(n, 0), ObjectId::new(n + 10, 0))));
    let to = by(&map);
    let mut renumbered = options(XrefKind::Table, None);
    renumbered.renumber = Some(&to);
    let plain = options(XrefKind::Table, None);
    let set_span = |o: &mut Object, at: Span| {
        *o = std::mem::replace(o, Object::null()).with_span(at);
    };
    // Object `n` as read, but as `edit` changes its dictionary's places
    // while explicitly re-attaching the outer span to simulate a forged copy.
    let edited = |n: u32, edit: &dyn Fn(&mut Dict)| {
        let mut object = doc.get(ObjectId::new(n, 0)).unwrap().clone();
        let at = object.at().unwrap();
        match object.value_mut() {
            Value::Dict(dict) => edit(dict),
            Value::Stream(stream) => edit(&mut stream.dict),
            other => panic!("{other:?}"),
        }
        set_span(&mut object, at);
        assert!(object.at().is_some());
        object
    };
    let span_of = |n: u32, key: &[u8]| -> Span {
        let object = doc.get(ObjectId::new(n, 0)).unwrap();
        let value = object.as_dict().unwrap().get(key).unwrap();
        match value.value() {
            Value::Array(array) => array[0].at().unwrap(),
            _ => value.at().unwrap(),
        }
    };
    let past = doc.record(ObjectId::new(3, 0)).unwrap().at.end();
    let data = doc.record(ObjectId::new(8, 0)).unwrap().data.unwrap().at;
    let string = (file.windows(8).position(|w| w == b"(15 0 R)")).unwrap() + 2;
    let inside = Span::new(None, string, string + 5);
    let cases: Vec<(&str, u32, Object)> = vec![
        (
            "a moved one with no place",
            3,
            edited(3, &|d| d.get_mut(b"Contents").unwrap().clear_span()),
        ),
        (
            "one kept with no place",
            3,
            edited(3, &|d| d.get_mut(b"Parent").unwrap().clear_span()),
        ),
        (
            "one put in",
            1,
            edited(1, &|d| d.push("Added", Object::reference(3))),
        ),
        (
            "two swapped",
            7,
            edited(7, &|d| {
                let (b, dd) = (span_of(7, b"B"), span_of(7, b"D"));
                let array_obj = d.get_mut(b"B").unwrap();
                let array_at = array_obj.at().unwrap();
                match array_obj.value_mut() {
                    Value::Array(array) => set_span(&mut array[0], dd),
                    other => panic!("{other:?}"),
                }
                set_span(array_obj, array_at);
                set_span(d.get_mut(b"D").unwrap(), b);
            }),
        ),
        (
            "one past its bytes",
            3,
            edited(3, &|d| {
                let at = Span::new(None, past + 4, past + 9);
                set_span(d.get_mut(b"Contents").unwrap(), at);
            }),
        ),
        (
            "one that reads as another",
            3,
            edited(3, &|d| {
                let entry = d.get_mut(b"Contents").unwrap();
                let at = entry.at().unwrap();
                *entry.value_mut() = Value::Ref(ObjectId::new(7, 0));
                set_span(entry, at);
            }),
        ),
        (
            "one inside a string",
            8,
            edited(8, &|d| set_span(d.get_mut(b"Ref").unwrap(), inside)),
        ),
        (
            "one in its stream's data",
            8,
            edited(8, &|d| set_span(d.get_mut(b"Ref").unwrap(), data)),
        ),
    ];
    for (name, n, object) in &cases {
        let given = |object: &Object| -> Vec<(ObjectId, write::Body<'_>)> {
            let record = Cow::Borrowed(doc.record(ObjectId::new(*n, 0)).unwrap());
            (write::bodies(&doc))
                .map(|(id, body)| match id == ObjectId::new(*n, 0) {
                    true => (
                        id,
                        write::Body::Read {
                            object: Cow::Owned(object.clone()),
                            record: record.clone(),
                        },
                    ),
                    false => (id, body),
                })
                .collect()
        };
        let trailer = doc.trailer.dict();
        let mut out = Vec::new();
        let refused = write::full(
            &mut out,
            given(object),
            trailer,
            None,
            Some(&reading),
            &renumbered,
        );
        assert_eq!(
            refused,
            Err(Error::Elsewhere(ObjectId::new(*n, 0))),
            "{name}"
        );
        assert!(out.is_empty(), "{name}");
        // Without a renumbering, copied as it was read.
        let written = write::full(
            &mut out,
            given(object),
            trailer,
            None,
            Some(&reading),
            &plain,
        )
        .unwrap();
        let record = doc.record(ObjectId::new(*n, 0)).unwrap();
        assert!(
            copied(&out, &written, record, &reading, ObjectId::new(*n, 0)),
            "{name}"
        );
    }

    // A member's, with no place.
    let file = members_spelled_as(&MEMBERS_NAMING);
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
    let map = shifted(&ids, 100);
    let to = by(&map);
    let mut pack = options(XrefKind::Stream, Some(write::Pack::DEFAULT));
    pack.renumber = Some(&to);
    let mut member = doc.get(ObjectId::new(5, 0)).unwrap().clone();
    let member_at = member.at().unwrap();
    match member.value_mut() {
        Value::Array(array) => array[2].clear_span(),
        other => panic!("{other:?}"),
    }
    set_span(&mut member, member_at);
    let given = (write::bodies(&doc)).map(|(id, body)| match id {
        ObjectId {
            number: 5,
            generation: 0,
        } => (
            id,
            write::Body::Read {
                object: Cow::Borrowed(&member),
                record: Cow::Borrowed(doc.record(id).unwrap()),
            },
        ),
        _ => (id, body),
    });
    let mut out = Vec::new();
    let trailer = doc.trailer.dict();
    let refused = write::full(&mut out, given, trailer, None, Some(&reading), &pack);
    assert_eq!(refused, Err(Error::Elsewhere(ObjectId::new(5, 0))));
    assert!(out.is_empty());
}

/// Rule 2 under a renumbering, for each method the test writer encrypts by,
/// the document's metadata encrypted and not: [`plaintext`] as it spells it
/// and draws its IVs, written whole by its document and reading under its
/// own encryption, a table and a stream packed, under three renumberings:
/// every object shifted, every other number kept, and the encryption
/// dictionary's number swapped with the Info's. An object at an offset is
/// copied at a new number where no key is made of its number (AES-256, its
/// ciphertext the source's), and else written anew, as its key would be
/// another's; at its own number it's copied, its references spliced. Read
/// back by the user's and the owner's password, every object the source's
/// at its number, nothing in the clear but the metadata where it's left so.
#[test]
fn copies_go_to_new_numbers_where_keys_aren_t_made_of_them() {
    let mut moved = 0;
    for kind in KINDS_ENCRYPTED {
        let per_object = !matches!(kind, Kind::Aes256R5 | Kind::Aes256);
        for encrypt_metadata in [true, false] {
            let source = written_otherwise(kind, encrypt_metadata);
            let reading = opened(&source, "user");
            let own = Encryptor::of(&reading).unwrap().unwrap();
            assert_eq!(own.per_object(), per_object, "{kind:?}");
            let doc = reading.to_document().unwrap();
            let ids: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
            let kept = written_of(&doc);
            let top = ids.iter().map(|id| id.number).max().unwrap() + 1;
            let halved: Map = (ids.iter())
                .map(|&id| {
                    (
                        id,
                        if id.number % 2 == 0 {
                            id
                        } else {
                            ObjectId::new(id.number + top, id.generation)
                        },
                    )
                })
                .collect();
            let encrypt = (doc.trailer.dict().get(b"Encrypt"))
                .and_then(Object::as_reference)
                .unwrap();
            let mut swapped: Map = ids.iter().map(|&id| (id, id)).collect();
            swapped.insert(encrypt, ObjectId::new(13, 0));
            swapped.insert(ObjectId::new(13, 0), encrypt);
            let maps = [
                ("shifted", shifted(&ids, top)),
                ("halved", halved),
                ("swapped", swapped),
            ];
            for (way, map) in &maps {
                let to = by(map);
                for (xref, pack) in [
                    (XrefKind::Table, None),
                    (XrefKind::Stream, Some(write::Pack::DEFAULT)),
                ] {
                    let name = format!(
                        "{kind:?}, metadata encrypted: {encrypt_metadata}, {way}, {xref:?}"
                    );
                    let mut options = options(xref, pack);
                    options.renumber = Some(&to);
                    let mut out = Vec::new();
                    let written =
                        write::document(&mut out, &doc, Some(&own), Some(&reading), &options)
                            .unwrap();
                    // Under RC4, what's written anew at a number the file
                    // used is at its next generation.
                    let to = landed(&written.regenerated, &to);
                    for (id, body) in write::bodies(&doc).filter(|(id, _)| kept.contains(id)) {
                        let write::Body::Read { object, record } = &body else {
                            continue;
                        };
                        let at = to(id).unwrap();
                        let Some(Entry::InUse { offset, .. }) = written.section.get(at.number)
                        else {
                            continue;
                        };
                        let copy = copy_of(&reading, record, object, at, &to);
                        let copied = out[offset..].starts_with(&copy);
                        assert_eq!(copied, at == id || !per_object, "{name}: {id:?} at {at:?}");
                        moved += usize::from(copied && at != id);
                    }
                    let filters = !matches!(kind, Kind::Rc4By40 | Kind::Rc4By128);
                    for text in SECRETS {
                        let clear = text == XMP && !encrypt_metadata && filters;
                        let said = String::from_utf8_lossy(text);
                        assert_eq!(in_clear(&out, text), clear, "{name}: {said:?}");
                    }
                    for password in ["user", "owner"] {
                        let back = opened(&out, password);
                        assert!(sound(&back), "{name}: {:?}", back.faults());
                        assert_moved(&reading, &back, &kept, &to, &format!("{name}, {password}"));
                    }
                }
            }
        }
    }
    assert!(moved > 0, "AES-256's copied at new numbers");
}

// Updates under a renumbering (`write::Options::renumber` given to
// `write::update`): what it's given in its file's numbers; what moves, or
// names what does, written at its number, copied where the rules hold;
// what doesn't, passed over; the carried trailer renumbered; the
// encryption dictionary and what it refers to where the file has them.

/// Every number of `pdf`'s at its own, but those `moves` gives another:
/// a renumbering of an update that names each object of its file, so that
/// no reference is written null.
fn moving(pdf: &Reading<Arc<[u8]>>, moves: &[(u32, u32)]) -> Map {
    let mut map: Map = pdf.ids().map(|id| (id, id)).collect();
    for &(from, to) in moves {
        map.insert(ObjectId::new(from, 0), ObjectId::new(to, 0));
    }
    map
}

/// `bodies` given to an update after `base` under `map`, from `from`: the
/// file and the update after it, and what it wrote.
fn updated_under<'a>(
    file: &[u8],
    base: &write::Base,
    bodies: impl IntoIterator<Item = (ObjectId, write::Body<'a>)>,
    encryptor: Option<&Encryptor>,
    from: Option<&dyn write::ReadFrom>,
    map: &Map,
) -> (Vec<u8>, write::Written) {
    let to = by(map);
    let mut options = write::Options::DEFAULT;
    options.renumber = Some(&to);
    let mut out = file.to_vec();
    let written = write::update(&mut out, base, bodies, encryptor, from, &options)
        .unwrap()
        .unwrap();
    (out, written)
}

/// The numbers an update lists, ascending, but its cross-reference
/// stream's, the last, where it's one.
fn listed_numbers(written: &write::Written) -> Vec<u32> {
    let mut listed: Vec<u32> = (1..written.size)
        .filter(|&n| written.section.lists(n))
        .collect();
    if written.base.kind == XrefKind::Stream {
        listed.pop();
    }
    listed
}

/// [`SPELLED`] and [`NAMING`] as a file with a table, its trailer naming
/// the hex string too (`/Custom`), and as its document written whole with a
/// stream, each updated under a renumbering that moves the catalog, the
/// page and the hex string past every number, given every object of its
/// document as read and its reading. Written, at the numbers
/// the renumbering gives them: what moves, and what names what does (the
/// pages, naming the page; the seventh, naming the pages, the page and the
/// string, and object 9, which nothing holds, null; the stream file's
/// cross-reference stream, an object of its document whose dictionary
/// names the catalog); each copied, its header and the references that
/// move written anew in place. Passed over: the array and the stream, which
/// neither move nor name what does. Read back with two sections, `/Root`
/// the catalog's new number and `/Custom` the string's, each object the
/// source's at its number, its references renumbered, and what moved still
/// at its old number, as the file had it.
#[test]
fn an_update_under_a_renumbering_writes_what_moves_and_what_names_it() {
    let mut objects = SPELLED.to_vec();
    objects.push(NAMING);
    let trailer = "<< /Size 8 /Root 1 0 R /Custom 4 0 R >>";
    let table = fixture::assembled("1.7", &objects, trailer);
    let stream = {
        let reading = open(&table);
        let doc = reading.to_document().unwrap();
        let mut out = Vec::new();
        let options = options(XrefKind::Stream, None);
        write::document(&mut out, &doc, None, Some(&reading), &options).unwrap();
        out
    };
    for (name, file) in [("table", table), ("stream", stream)] {
        let reading = open(&file);
        let doc = reading.to_document().unwrap();
        let base = write::Base::of(&reading).unwrap();
        let top = base.size;
        let map = moving(&reading, &[(1, top), (3, top + 1), (4, top + 2)]);
        let to = by(&map);
        let (out, written) = updated_under(
            &file,
            &base,
            write::bodies(&doc),
            None,
            Some(&reading),
            &map,
        );
        // The stream file's cross-reference stream.
        let xref: Vec<u32> = (doc.objects())
            .filter(|(_, o)| o.as_stream().is_some_and(|s| s.dict.has_type(b"XRef")))
            .map(|(id, _)| id.number)
            .collect();
        let want = [&[2, 7][..], &xref, &[top, top + 1, top + 2]].concat();
        assert_eq!(listed_numbers(&written), want, "{name}");
        for (id, body) in write::bodies(&doc) {
            let write::Body::Read { object, record } = &body else {
                panic!("{name}: {id:?} is as read");
            };
            let at = to(id).unwrap();
            if !written.section.lists(at.number) {
                continue;
            }
            let copy = copy_of(&reading, record, object, at, &to);
            let got = listed_at(&out, &written, at.number);
            assert!(got.starts_with(&copy), "{name}: {id:?} at {at:?}");
        }
        assert!(written.base.renumbered, "{name}");
        let root = written
            .base
            .trailer
            .get(b"Root")
            .and_then(Object::as_reference);
        assert_eq!(root, Some(ObjectId::new(top, 0)), "{name}");
        let back = open(&out);
        assert!(sound(&back), "{name}: {:?}", back.faults());
        assert_eq!(back.facts().sections, 2, "{name}");
        let named = |key: &[u8]| {
            back.trailer()
                .dict()
                .get(key)
                .and_then(Object::as_reference)
        };
        assert_eq!(named(b"Root"), Some(ObjectId::new(top, 0)), "{name}");
        assert_eq!(named(b"Custom"), Some(ObjectId::new(top + 2, 0)), "{name}");
        let ids: Vec<ObjectId> = (doc.objects())
            .filter(|(_, o)| o.as_stream().is_none_or(|s| !s.dict.has_type(b"XRef")))
            .map(|(id, _)| id)
            .collect();
        assert_moved(&reading, &back, &ids, &to, name);
        for id in [
            ObjectId::new(1, 0),
            ObjectId::new(3, 0),
            ObjectId::new(4, 0),
        ] {
            assert_eq!(handed(&back, id), handed(&reading, id), "{name}: {id:?}");
        }
    }
}

/// The test writer's files under each of its methods, the document's
/// metadata encrypted and not, each updated under a renumbering that moves
/// the catalog, the page, the metadata stream and the Info past every
/// number, given every object of its document as read and its reading.
/// Written, those and what names them (the pages, naming the page), and
/// nothing else: under AES-256 each copied, its ciphertext the source's;
/// under RC4 and AES-128, which make keys of the number, what moves written
/// anew and the pages copied at its own number, its reference written anew
/// in place. Read back by the user's and the owner's password, `/Root` and
/// `/Info` follow, every object is the source's at its number, the
/// encryption dictionary where it was; nothing the update writes is in the
/// clear but the metadata where it's left so, at its new number.
#[test]
fn each_method_updates_renumbered_copying_where_keys_aren_t_made_of_numbers() {
    let mut moved = 0;
    for kind in KINDS_ENCRYPTED {
        let per_object = !matches!(kind, Kind::Aes256R5 | Kind::Aes256);
        for encrypt_metadata in [true, false] {
            let name = format!("{kind:?}, metadata encrypted: {encrypt_metadata}");
            let source = written_otherwise(kind, encrypt_metadata);
            let reading = opened(&source, "user");
            let own = Encryptor::of(&reading).unwrap().unwrap();
            let doc = reading.to_document().unwrap();
            let base = write::Base::of(&reading).unwrap();
            let top = base.size;
            let moves = [(12, top), (4, top + 1), (5, top + 2), (13, top + 3)];
            let map = moving(&reading, &moves);
            let to = by(&map);
            let (out, written) = updated_under(
                &source,
                &base,
                write::bodies(&doc),
                Some(&own),
                Some(&reading),
                &map,
            );
            assert_eq!(
                listed_numbers(&written),
                [1, top, top + 1, top + 2, top + 3],
                "{name}"
            );
            for (id, body) in write::bodies(&doc) {
                let write::Body::Read { object, record } = &body else {
                    continue;
                };
                let at = to(id).unwrap();
                if !written.section.lists(at.number) {
                    continue;
                }
                let copy = copy_of(&reading, record, object, at, &to);
                let copied = listed_at(&out, &written, at.number).starts_with(&copy);
                assert_eq!(copied, at == id || !per_object, "{name}: {id:?} at {at:?}");
                moved += usize::from(copied && at != id);
            }
            let filters = !matches!(kind, Kind::Rc4By40 | Kind::Rc4By128);
            for text in SECRETS {
                let clear = text == XMP && !encrypt_metadata && filters;
                let said = String::from_utf8_lossy(text);
                assert_eq!(
                    in_clear(&out[source.len()..], text),
                    clear,
                    "{name}: {said:?}"
                );
            }
            let encrypt = doc.trailer.dict().get(b"Encrypt").cloned();
            for password in ["user", "owner"] {
                let name = format!("{name}, {password}");
                let back = opened(&out, password);
                assert!(sound(&back), "{name}: {:?}", back.faults());
                let trailer = back.trailer().dict();
                let named = |key: &[u8]| trailer.get(key).and_then(Object::as_reference);
                assert_eq!(named(b"Root"), Some(ObjectId::new(top, 0)), "{name}");
                assert_eq!(named(b"Info"), Some(ObjectId::new(top + 3, 0)), "{name}");
                assert_eq!(
                    trailer.get(b"Encrypt").map(unplaced),
                    encrypt.as_ref().map(unplaced)
                );
                assert_moved(&reading, &back, &written_of(&doc), &to, &name);
            }
        }
    }
    assert!(moved > 0, "AES-256's copied at new numbers");
}

/// [`listed`] under each method, its encryption dictionary at [`ENCRYPT`],
/// updated under a renumbering that moves every object but the encryption
/// dictionary past every number, given its document's objects as read and
/// its reading, so that each is written: what the list encrypts isn't in
/// the clear in the update, and what it leaves in the clear is, the
/// document's metadata at its new number among them under
/// `/EncryptMetadata false`; read back by the user's password, every object
/// is the source's at its number.
#[test]
fn each_method_updates_renumbered_with_nothing_in_the_clear() {
    let (plain, trailer) = listed();
    for method in methods() {
        let name = method.name;
        let source = encrypted_by(&method.encryptor, &plain, &trailer, XrefKind::Table);
        let reading = opened(&source, "user");
        let own = Encryptor::of(&reading).unwrap().unwrap();
        let doc = reading.to_document().unwrap();
        let base = write::Base::of(&reading).unwrap();
        let encrypt = own.at().unwrap();
        let moves: Vec<(u32, u32)> = (reading.ids())
            .filter(|&id| id != encrypt)
            .map(|ObjectId { number: n, .. }| (n, n + base.size))
            .collect();
        let map = moving(&reading, &moves);
        let to = by(&map);
        let (out, written) = updated_under(
            &source,
            &base,
            write::bodies(&doc),
            Some(&own),
            Some(&reading),
            &map,
        );
        assert!(!written.section.lists(encrypt.number), "{name}");
        for (text, encrypted) in listed_rows(&method) {
            let said = String::from_utf8_lossy(text);
            assert_eq!(
                in_clear(&out[source.len()..], text),
                !encrypted,
                "{name}: {said:?}"
            );
        }
        let back = opened(&out, "user");
        assert!(sound(&back), "{name}: {:?}", back.faults());
        assert_moved(&reading, &back, &written_of(&doc), &to, name);
    }
}

/// An update given the identity, every number named as it is, is the
/// update given none, byte for byte: of [`SPELLED`] and [`NAMING`] written
/// with a table and with a stream, and of [`plaintext`] under each method
/// (the test writer's derived IVs), a table and a stream, given its
/// document's objects as read, one changed, and its reading, it passes over
/// the rest as with none; and what it writes says it was renumbered.
#[test]
fn an_update_under_the_identity_is_the_update_under_none() {
    let mut objects = SPELLED.to_vec();
    objects.push(NAMING);
    let spelled = spelled_as(&objects);
    let (plain, trailer) = plaintext();
    let mut sources: Vec<(String, Vec<u8>, &str, ObjectId)> = Vec::new();
    for kind in KINDS {
        let reading = open(&spelled);
        let doc = reading.to_document().unwrap();
        let mut out = Vec::new();
        write::document(&mut out, &doc, None, Some(&reading), &options(kind, None)).unwrap();
        sources.push((format!("spelled, {kind:?}"), out, "", ObjectId::new(3, 0)));
    }
    let methods = methods();
    for method in &methods {
        for kind in KINDS {
            let file = encrypted_by(&method.encryptor, &plain, &trailer, kind);
            sources.push((format!("{}, {kind:?}", method.name), file, "user", PAGE));
        }
    }
    for (name, file, password, changed) in sources {
        let reading = opened(&file, password);
        let own = Encryptor::of(&reading).unwrap().map(derived);
        let mut doc = reading.to_document().unwrap();
        doc.get_dict_mut(changed).unwrap().set("Rotate", 90);
        let base = write::Base::of(&reading).unwrap();
        let to = |id| Some(id);
        let mut ways = Vec::new();
        for renumber in [None, Some(&to as &(dyn serialize::Renumber + Sync))] {
            let mut options = write::Options::DEFAULT;
            options.renumber = renumber;
            let mut out = file.clone();
            let written = write::update(
                &mut out,
                &base,
                write::bodies(&doc),
                own.as_ref(),
                Some(&reading),
                &options,
            )
            .unwrap()
            .unwrap();
            assert_eq!(listed_numbers(&written), [changed.number], "{name}");
            assert_eq!(written.base.renumbered, renumber.is_some(), "{name}");
            ways.push(out);
        }
        assert_eq!(ways[0], ways[1], "{name}");
    }
}

/// A second update after one under a renumbering goes after its
/// `Written::base`, which says it was renumbered: given an object as read,
/// or a reading, it's refused, nothing written; given objects in the
/// file's numbers now, built or edited, under a renumbering of its own and
/// the file's own encryptor, it writes them, `/Root` following the catalog
/// again. Read back with three sections, each object at its last number,
/// what each moved still at its old one. Plain, and under AES-128 and
/// AES-256.
#[test]
fn a_second_update_after_a_renumbered_one_is_given_the_numbers_it_wrote() {
    let mut sources = vec![("plain".to_string(), spelled(), "", ObjectId::new(1, 0))];
    for kind in [Kind::Aes128, Kind::Aes256] {
        sources.push((
            format!("{kind:?}"),
            written_otherwise(kind, true),
            "user",
            ObjectId::new(12, 0),
        ));
    }
    for (name, file, password, catalog) in sources {
        let reading = opened(&file, password);
        let own = Encryptor::of(&reading).unwrap();
        let doc = reading.to_document().unwrap();
        let base = write::Base::of(&reading).unwrap();
        let top = base.size;
        let first_map = moving(&reading, &[(catalog.number, top)]);
        let (first_out, first) = updated_under(
            &file,
            &base,
            write::bodies(&doc),
            own.as_ref(),
            Some(&reading),
            &first_map,
        );
        assert!(first.base.renumbered, "{name}");
        assert_eq!(first.base.source, base.source, "{name}");
        let plain = write::Options::DEFAULT;
        for from in [Some(&reading as &dyn write::ReadFrom), None] {
            let mut refused = first_out.clone();
            let given = write::bodies(&doc);
            let got = write::update(&mut refused, &first.base, given, own.as_ref(), from, &plain);
            assert_eq!(got, Err(Error::Renumbered), "{name}");
            assert_eq!(refused, first_out, "{name}");
        }
        // The catalog as the file has it now, at its number there, edited.
        let after = opened(&first_out, password);
        let mut edited = after.get(ObjectId::new(top, 0)).unwrap().clone();
        edited.as_dict_mut().unwrap().set("Lang", lit(b"en"));
        let next = first.base.size;
        let second_map = moving(&after, &[(top, next)]);
        let given = [(ObjectId::new(top, 0), write::Body::from(&edited))];
        let (out, second) = updated_under(
            &first_out,
            &first.base,
            given,
            own.as_ref(),
            None,
            &second_map,
        );
        assert!(second.base.renumbered, "{name}");
        assert_eq!(listed_numbers(&second), [next], "{name}");
        let back = opened(&out, password);
        assert!(sound(&back), "{name}: {:?}", back.faults());
        assert_eq!(back.facts().sections, 3, "{name}");
        let root = back
            .trailer()
            .dict()
            .get(b"Root")
            .and_then(Object::as_reference);
        assert_eq!(root, Some(ObjectId::new(next, 0)), "{name}");
        let mut want = handed(&reading, catalog);
        want.as_dict_mut().unwrap().set("Lang", lit(b"en"));
        assert_alike(&handed(&back, ObjectId::new(next, 0)), &want, &name);
        assert_eq!(handed(&back, catalog), handed(&reading, catalog), "{name}");
        assert_eq!(
            handed(&back, ObjectId::new(top, 0)),
            handed(&after, ObjectId::new(top, 0)),
            "{name}"
        );
    }
}

/// [`plaintext`] under `kind`, its encryption dictionary at [`ENCRYPT`]
/// with its `/CF` by reference, as object 41, the Info at 13: a file whose
/// encryption dictionary refers to an object.
fn with_cf_at_41(kind: Kind) -> Vec<u8> {
    let (mut plain, trailer) = plaintext();
    let mut dict = dictionary_of(kind, true);
    let filters = dict.remove(b"CF").unwrap();
    dict.set("CF", Object::reference(41));
    let id = Object::hex(ID);
    let mut source_trailer = dict! { "Root" => Object::reference(1), "ID" => vec![id.clone(), id] };
    source_trailer.set("Encrypt", Object::reference(ENCRYPT));
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut section = Section::full(0);
    let objects = [
        (1, catalog()),
        (41, filters.clone()),
        (ENCRYPT, Object::from(dict)),
    ];
    for (n, o) in &objects {
        let pos = serialize::indirect(&mut out, ObjectId::new(*n, 0), o).unwrap();
        let entry = Entry::InUse {
            offset: pos,
            generation: 0,
        };
        section.insert(*n, entry);
    }
    let pos = out.len();
    section.table(&mut out, source_trailer, pos).unwrap();
    let encryptor = encryptor_of(&out);
    assert!(encryptor.dictionary_object(ObjectId::new(41, 0)));
    plain.push((41, filters));
    encrypted_by(&encryptor, &plain, &trailer, XrefKind::Table)
}

/// An update under a renumbering is refused, nothing written: one that
/// moves the encryption dictionary, or moves what it refers to (its `/CF`,
/// object 41), each by its number, and one that names either none, given
/// without it (given, it's an object given no number; and the dictionary,
/// given while its `/CF` moves, is written again, at its own number); one
/// that writes another object at 41, given without it, by that number, or
/// at the dictionary's; one that writes another object where one it passes
/// over is, by that number; one that gives an object given no number; and
/// one given at the number of one it passes over, though it's written
/// elsewhere. Under AES-128 and AES-256, and plain.
#[test]
fn an_update_that_moves_what_stays_where_it_is_is_refused() {
    let encrypt = ObjectId::new(ENCRYPT, 0);
    for kind in [Kind::Aes128, Kind::Aes256] {
        let file = with_cf_at_41(kind);
        let reading = opened(&file, "user");
        let own = Encryptor::of(&reading).unwrap();
        let doc = reading.to_document().unwrap();
        let base = write::Base::of(&reading).unwrap();
        let top = base.size;
        let all = || write::bodies(&doc).collect::<Vec<_>>();
        let without = |numbers: &[u32]| {
            (write::bodies(&doc).filter(|(id, _)| !numbers.contains(&id.number)))
                .collect::<Vec<_>>()
        };
        // The Info moved too, so that something's written.
        let mut nameless = moving(&reading, &[(13, top)]);
        nameless.remove(&encrypt);
        let mut cf_nameless = moving(&reading, &[(13, top)]);
        cf_nameless.remove(&ObjectId::new(41, 0));
        let cases = [
            (
                "the dictionary moved",
                moving(&reading, &[(ENCRYPT, top)]),
                all(),
                Error::Moved(encrypt),
            ),
            (
                "the dictionary named none",
                nameless,
                without(&[ENCRYPT]),
                Error::Moved(encrypt),
            ),
            (
                "its /CF moved",
                moving(&reading, &[(41, top)]),
                without(&[ENCRYPT]),
                Error::Moved(ObjectId::new(41, 0)),
            ),
            (
                "its /CF moved, it given",
                moving(&reading, &[(41, top)]),
                all(),
                Error::EncryptAt(ENCRYPT),
            ),
            (
                "its /CF named none",
                cf_nameless,
                without(&[ENCRYPT, 41]),
                Error::Moved(ObjectId::new(41, 0)),
            ),
            (
                "the Info at its /CF's",
                moving(&reading, &[(13, 41)]),
                without(&[41]),
                Error::Moved(ObjectId::new(41, 0)),
            ),
            (
                "the Info at its number",
                moving(&reading, &[(13, ENCRYPT)]),
                without(&[ENCRYPT]),
                Error::EncryptAt(ENCRYPT),
            ),
            (
                "the Info at its /CF's, given",
                moving(&reading, &[(13, 41)]),
                all(),
                Error::WrittenTwice(41),
            ),
        ];
        for (case, map, given, want) in cases {
            let name = format!("{kind:?}, {case}");
            let to = by(&map);
            let mut options = write::Options::DEFAULT;
            options.renumber = Some(&to);
            let mut out = file.clone();
            let got = write::update(
                &mut out,
                &base,
                given,
                own.as_ref(),
                Some(&reading),
                &options,
            );
            assert_eq!(got, Err(want), "{name}");
            assert_eq!(out, file, "{name}");
        }
    }
    let file = spelled();
    let reading = open(&file);
    let doc = reading.to_document().unwrap();
    let base = write::Base::of(&reading).unwrap();
    let mut unnumbered = moving(&reading, &[]);
    unnumbered.remove(&ObjectId::new(3, 0));
    let mut elsewhere = moving(&reading, &[]);
    elsewhere.insert(ObjectId::new(5, 1), ObjectId::new(base.size, 0));
    // Each case's renumbering, and the array given again, at a generation.
    let cases = [
        (
            "the page at the array's",
            moving(&reading, &[(3, 5)]),
            None,
            Error::WrittenTwice(5),
        ),
        (
            "the page named none",
            unnumbered,
            None,
            Error::Unnumbered(ObjectId::new(3, 0)),
        ),
        (
            "the array given twice, moved",
            elsewhere,
            Some(1),
            Error::Twice(5),
        ),
    ];
    let again = Object::from(vec![Object::from(4)]);
    for (case, map, generation, want) in cases {
        let to = by(&map);
        let mut options = write::Options::DEFAULT;
        options.renumber = Some(&to);
        let mut given: Vec<_> = write::bodies(&doc).collect();
        if let Some(generation) = generation {
            given.push((ObjectId::new(5, generation), write::Body::from(&again)));
        }
        let mut out = file.clone();
        let got = write::update(&mut out, &base, given, None, Some(&reading), &options);
        assert_eq!(got, Err(want), "{case}");
        assert_eq!(out, file, "{case}");
    }
}

// A document read whole, taken by a reading of its file opened again
// (`Reading::adopt`): each record that reading's where it reads each object
// alike and the document is encrypted as its file is, so that it's written
// as a document made beside the reading is; else left as it was.

/// What `doc`, a document of `file`, writes through `reading`, a reading
/// of `file`, under that reading's own encryption, the test writer's
/// derived IVs, so that two are the same bytes: whole, with a table and
/// with a stream, packed; and as an update after the file, under no
/// renumbering and under `map`; each with what the writer moved under RC4
/// ([`write::Written::regenerated`]). And how many objects the table copied
/// as the bytes they were read from.
#[allow(clippy::type_complexity)]
fn written_through<S: ByteSource>(
    doc: &crate::Document,
    reading: &Reading<S>,
    file: &[u8],
    map: &Map,
) -> (Vec<(Vec<u8>, Vec<(ObjectId, ObjectId)>)>, usize) {
    let encryptor = Encryptor::of(reading).unwrap().map(derived);
    let encryptor = encryptor.as_ref();
    let mut outs = Vec::new();
    let mut copies = 0;
    let ways = [
        (XrefKind::Table, None),
        (XrefKind::Stream, Some(write::Pack::DEFAULT)),
    ];
    for (kind, pack) in ways {
        let mut out = Vec::new();
        let options = options(kind, pack);
        let written = write::document(&mut out, doc, encryptor, Some(reading), &options).unwrap();
        if pack.is_none() {
            for (id, body) in write::bodies(doc) {
                if let write::Body::Read { record, .. } = &body {
                    copies += usize::from(copied(&out, &written, record, reading, id));
                }
            }
        }
        outs.push((out, written.regenerated));
    }
    let base = write::Base::of(reading).unwrap();
    let mut out = file.to_vec();
    let defaults = write::Options::DEFAULT;
    let given = write::bodies(doc);
    write::update(&mut out, &base, given, encryptor, Some(reading), &defaults).unwrap();
    outs.push((out, Vec::new()));
    let given = write::bodies(doc);
    let (out, _) = updated_under(file, &base, given, encryptor, Some(reading), map);
    outs.push((out, Vec::new()));
    (outs, copies)
}

/// `doc` taken by `reading` ([`Reading::adopt`]): each record, the same
/// many, that reading's, the document otherwise as it was; and what it then
/// writes through it ([`written_through`]).
#[allow(clippy::type_complexity)]
fn taken_through<S: ByteSource>(
    doc: &crate::Document,
    reading: &Reading<S>,
    file: &[u8],
    map: &Map,
    name: &str,
) -> (Vec<(Vec<u8>, Vec<(ObjectId, ObjectId)>)>, usize) {
    let mut taken = doc.clone();
    reading.adopt(&mut taken).unwrap();
    assert_eq!(taken, *doc, "{name}");
    assert_eq!(taken.records().count(), doc.records().count(), "{name}");
    let source = reading.id();
    assert!(taken.records().all(|(_, r)| r.source == source), "{name}");
    written_through(&taken, reading, file, map)
}

/// Every test file (qpdf's committed ones, [`spelled`], [`members_spelled`],
/// and the test writer's under each of its methods, the document's
/// metadata encrypted and not) read whole by the user's password and by
/// the owner's (`read::document`; a reading made a document,
/// `Reading::into_document`), its catalog given a key. Written
/// through a reading of its file opened again by the other password, it's
/// refused, its records another reading's ([`Error::Elsewhere`]). Taken by
/// that reading, in memory and by position (`FileBytes`), each record but
/// the catalog's, which its edit dropped, is that reading's, the document
/// otherwise as it was; and it writes what a document made beside that
/// reading ([`Reading::to_document`]), its catalog given the key too,
/// writes: whole, with a table and with a stream, packed, and as an update
/// after the file, under no renumbering and one that moves the catalog and
/// a stream past every number, the same bytes, the same copies among them.
/// Read back, each object is the file's at its number, the catalog with
/// its key.
#[cfg(any(unix, windows))]
#[test]
fn a_document_read_whole_is_written_through_a_reading_that_takes_it() {
    let qpdf = [
        "qpdf-plain",
        "qpdf-compressed",
        "qpdf-rc4-40",
        "qpdf-rc4-128",
        "qpdf-aes-128",
        "qpdf-aes-256-r5",
        "qpdf-aes-256",
        "qpdf-aes-256-unpacked",
    ];
    let mut files: Vec<(String, Vec<u8>, [&str; 2])> = (qpdf.iter())
        .map(|name| (name.to_string(), read::lazy::fixture(name), ["", "owner"]))
        .collect();
    assert_eq!(files.len(), 8);
    files.push(("spelled".into(), spelled(), ["", ""]));
    files.push(("members spelled".into(), members_spelled(), ["", ""]));
    for kind in KINDS_ENCRYPTED {
        for encrypt_metadata in [true, false] {
            let name = format!("{kind:?}, metadata encrypted: {encrypt_metadata}");
            let file = written_otherwise(kind, encrypt_metadata);
            files.push((name, file, ["user", "owner"]));
        }
    }
    let dir = (tempfile::Builder::new())
        .prefix("pdf-structure-taken-")
        .tempdir()
        .unwrap();
    let path = dir.path().join("taken.pdf");
    let (mut taken, mut copies) = (0, 0);
    for (name, file, [user, owner]) in &files {
        std::fs::write(&path, file).unwrap();
        for (read_by, taken_by) in [(*user, *owner), (*owner, *user)] {
            let name = format!("{name}, read by {read_by:?}, taken by {taken_by:?}");
            let passwords = [Password(read_by)];
            let mut doc = match read_by == *user {
                true => read::document(
                    file,
                    &read::Options {
                        passwords: &passwords,
                        ..read::Options::DEFAULT
                    },
                ),
                false => (Reading::open(
                    &file[..],
                    &Options {
                        passwords: &passwords,
                        ..Options::DEFAULT
                    },
                ))
                .unwrap()
                .into_document()
                .unwrap(),
            };
            let reading = opened(file, taken_by);
            let mut own = reading.to_document().unwrap();
            for d in [&mut doc, &mut own] {
                d.catalog_mut().unwrap().set("Taken", true);
            }
            let root = doc.trailer.dict().get(b"Root");
            let root = root.and_then(Object::as_reference).unwrap();
            let stream = (written_of(&doc).into_iter())
                .find(|&id| doc.get(id).unwrap().as_stream().is_some());
            let base = write::Base::of(&reading).unwrap();
            let moves: Vec<(u32, u32)> = ([Some(root), stream].into_iter().flatten())
                .zip(base.size..)
                .map(|(id, n)| (id.number, n))
                .collect();
            let map = moving(&reading, &moves);
            // Before it's taken, its records are another reading's.
            let encryptor = Encryptor::of(&reading).unwrap();
            let mut out = Vec::new();
            let options = options(XrefKind::Table, None);
            let refused =
                write::document(&mut out, &doc, encryptor.as_ref(), Some(&reading), &options);
            assert!(
                matches!(refused, Err(Error::Elsewhere(_))),
                "{name}: {refused:?}"
            );
            assert!(out.is_empty(), "{name}");
            let (want, own_copies) = written_through(&own, &reading, file, &map);
            let (got, got_copies) = taken_through(&doc, &reading, file, &map, &name);
            assert!(got == want, "{name}: in memory");
            assert_eq!(got_copies, own_copies, "{name}");
            let source = crate::read::FileBytes::new(std::fs::File::open(&path).unwrap());
            let passwords = [Password(taken_by)];
            let by_position = Reading::open(
                source.unwrap(),
                &Options {
                    passwords: &passwords,
                    ..Options::DEFAULT
                },
            );
            let (got, _) = taken_through(&doc, &by_position.unwrap(), file, &map, &name);
            assert!(got == want, "{name}: by position");
            (taken, copies) = (taken + 1, copies + own_copies);
            // Read back: whole, the update under none, and under the map.
            let identity = |id| Some(id);
            let to = by(&map);
            let tos: [&dyn Fn(ObjectId) -> Option<ObjectId>; 4] =
                [&identity, &identity, &identity, &to];
            let kept: Vec<ObjectId> = (written_of(&doc).into_iter())
                .filter(|&id| id != root)
                .collect();
            for ((out, regenerated), to) in want.iter().zip(tos) {
                let back = opened(out, taken_by);
                assert!(sound(&back), "{name}: {:?}", back.faults());
                let to = landed(regenerated, to);
                assert_moved(&reading, &back, &kept, &to, &name);
                let catalog = handed(&back, to(root).unwrap());
                let key = catalog.as_dict().and_then(|d| d.get(b"Taken"));
                assert_eq!(key.and_then(Object::as_bool), Some(true), "{name}");
            }
        }
    }
    assert_eq!(taken, 2 * files.len(), "each file taken both ways");
    assert!(copies > 0, "copies of documents taken");
}

/// Each of `doc`'s records' reading, by number.
fn sources_of(doc: &crate::Document) -> Vec<(ObjectId, read::SourceId)> {
    (doc.records())
        .map(|(id, record)| (id, record.source))
        .collect()
}

/// `reading` doesn't take `doc`, as `why` says: the object it doesn't read
/// alike ([`read::Error::Unlike`]), or none for the encryption
/// ([`read::Error::UnlikeEncryption`]); and leaves it as it was, its
/// records their own reading's.
fn not_taken<S: ByteSource>(
    reading: &Reading<S>,
    doc: &crate::Document,
    why: Option<ObjectId>,
    name: &str,
) {
    let mut left = doc.clone();
    let got = reading.adopt(&mut left);
    let unlike = match why {
        Some(why) => matches!(got, Err(read::Error::Unlike { id }) if id == why),
        None => matches!(got, Err(read::Error::UnlikeEncryption)),
    };
    assert!(unlike, "{name}: {got:?}");
    assert_eq!(left, *doc, "{name}");
    assert_eq!(sources_of(&left), sources_of(doc), "{name}");
}

/// A document isn't taken by a reading that doesn't read each of its
/// objects alike, or whose file isn't encrypted as it is, and is left as it
/// was: another file; the file changed since, a byte of an object's
/// flipped, or an update appended that writes the page again; a reading as
/// of the revision before that update, the document read as of the newest,
/// and the other way; under each method the test writer encrypts by, the
/// same objects' bytes under another `/ID[0]`, every object read alike but
/// the key made of another, which the user's password then opens under
/// AES-256 alone, whose key isn't made of it; the same encryption
/// dictionary at two numbers, every object read alike, the trailer naming
/// the one, then the other, which the reader leaves in the clear; and a
/// direct encryption dictionary with another `/P`. The file as it was, and
/// a reading as of the revision the document was read as of, take it, and
/// so does a file whose `/Encrypt` is null or names no object, which isn't
/// encrypted.
#[test]
fn a_document_a_reading_doesn_t_read_alike_isn_t_taken() {
    let file = spelled();
    let doc = read::document(&file, &read::Options::DEFAULT);
    not_taken(
        &open(&members_spelled()),
        &doc,
        Some(ObjectId::new(1, 0)),
        "another file",
    );
    // A byte of an object flipped: its real, `1.50`, now `1.51`.
    let at = file.windows(4).position(|w| w == b"1.50").unwrap() + 3;
    let mut flipped = file.clone();
    flipped[at] = b'1';
    not_taken(
        &open(&flipped),
        &doc,
        Some(ObjectId::new(3, 0)),
        "a byte flipped",
    );
    open(&file).adopt(&mut doc.clone()).unwrap();
    // Not encrypted, as the reader reads a null `/Encrypt` and one naming no
    // object.
    for encrypt in ["null", "99 0 R"] {
        let trailer = format!("<< /Size 7 /Root 1 0 R /Encrypt {encrypt} >>");
        let file = fixture::assembled("1.7", &SPELLED, &trailer);
        let reading = open(&file);
        assert!(
            matches!(reading.encryption(), Encryption::None),
            "{encrypt}"
        );
        reading
            .adopt(&mut read::document(&file, &read::Options::DEFAULT))
            .unwrap();
    }
    // An update appended that writes the page again; and its file read as
    // of the revision before it, and as of the newest.
    let (first, updated, previous) = and_updated();
    let doc = read::document(&first, &read::Options::DEFAULT);
    not_taken(&open(&updated), &doc, Some(PAGE), "an update appended");
    open(&first).adopt(&mut doc.clone()).unwrap();
    let mut before = Options::DEFAULT;
    before.section = Some(previous);
    let as_of = Reading::open(Arc::<[u8]>::from(&updated[..]), &before).unwrap();
    let newest = read::document(&updated, &read::Options::DEFAULT);
    not_taken(&as_of, &newest, Some(PAGE), "as of the revision before");
    let doc = read::document(
        &updated,
        &read::Options {
            section: Some(previous),
            ..read::Options::DEFAULT
        },
    );
    not_taken(&open(&updated), &doc, Some(PAGE), "as of the newest");
    as_of.adopt(&mut doc.clone()).unwrap();
    // The same objects' bytes under another /ID[0]: the trailer's first
    // string, read backward.
    for kind in KINDS_ENCRYPTED {
        let name = format!("{kind:?}");
        let file = written_otherwise(kind, true);
        let trailer = file.windows(7).rposition(|w| w == b"trailer").unwrap();
        let at = trailer
            + file[trailer..]
                .windows(ID.len())
                .position(|w| w == ID)
                .unwrap();
        let mut other = file.clone();
        other[at..at + ID.len()].reverse();
        let doc = read::document(
            &file,
            &read::Options {
                passwords: &[Password("user")],
                ..read::Options::DEFAULT
            },
        );
        let reading = opened(&other, "user");
        for (id, record) in doc.records() {
            let (_, own) = reading.object_unkept(id).unwrap();
            assert_eq!(own, *record, "{name}: {id:?}");
        }
        let per_object = !matches!(kind, Kind::Aes256R5 | Kind::Aes256);
        let opens = matches!(reading.encryption(), Encryption::Opened { .. });
        assert_eq!(opens, !per_object, "{name}");
        not_taken(&reading, &doc, None, &name);
        opened(&file, "owner").adopt(&mut doc.clone()).unwrap();
    }
    // The dictionary at two numbers, the trailer naming one, then the other.
    for kind in KINDS_ENCRYPTED {
        let name = format!("{kind:?}, at another number");
        let dict = Object::from(dictionary_of(kind, true));
        let named = |n: u32| {
            let mut out = b"%PDF-1.7\n".to_vec();
            let one = serialize::indirect(&mut out, ObjectId::new(1, 0), &catalog()).unwrap();
            let first = serialize::indirect(&mut out, ObjectId::new(ENCRYPT, 0), &dict).unwrap();
            let second =
                serialize::indirect(&mut out, ObjectId::new(ENCRYPT + 1, 0), &dict).unwrap();
            let xref = out.len();
            out.extend_from_slice(
                format!(
                    "xref\n0 2\n0000000000 65535 f \n{one:010} 00000 n \n\
                     {ENCRYPT} 2\n{first:010} 00000 n \n{second:010} 00000 n \ntrailer\n"
                )
                .as_bytes(),
            );
            let id = Object::hex(ID);
            let trailer = dict! {
                "Size" => i64::from(ENCRYPT + 2),
                "Root" => Object::reference(1),
                "Encrypt" => Object::reference(n),
                "ID" => vec![id.clone(), id],
            };
            serialize::write(&mut out, &Object::from(trailer)).unwrap();
            out.extend_from_slice(format!("\nstartxref\n{xref}\n%%EOF\n").as_bytes());
            out
        };
        let (file, other) = (named(ENCRYPT), named(ENCRYPT + 1));
        let doc = read::document(
            &file,
            &read::Options {
                passwords: &[Password("user")],
                ..read::Options::DEFAULT
            },
        );
        let reading = opened(&other, "user");
        for (id, record) in doc.records() {
            let (_, own) = reading.object_unkept(id).unwrap();
            assert_eq!(own, *record, "{name}: {id:?}");
        }
        not_taken(&reading, &doc, None, &name);
        opened(&file, "owner").adopt(&mut doc.clone()).unwrap();
    }
    // A direct encryption dictionary with another /P.
    for kind in KINDS_ENCRYPTED {
        let name = format!("{kind:?}, direct");
        let dict = dictionary_of(kind, true);
        let file = source(dict.clone(), true);
        let mut changed = dict;
        changed.set("P", -8);
        let doc = read::document(
            &file,
            &read::Options {
                passwords: &[Password("user")],
                ..read::Options::DEFAULT
            },
        );
        assert!(doc.records().count() > 0, "{name}");
        not_taken(&opened(&source(changed, true), "user"), &doc, None, &name);
        opened(&file, "user").adopt(&mut doc.clone()).unwrap();
    }
}

/// A document isn't taken by a reading not opened as it was read, and is
/// left as it was: under each method the test writer encrypts by, its user
/// password not empty, with a table and packed (its object streams
/// encrypted whole), read whole by no password and by a wrong one, which
/// don't open it (its strings ciphertext, its object streams' members
/// unread), by a reading opened by the user's password, which would write
/// it without them; and read by the user's password, by a reading that no
/// password opened. Each is taken by a reading opened as it was read, and
/// writes then what that reading's own document writes, refused or not.
/// Nor is a document that holds unread what the reading reads: read under a
/// parser's limit that its pages and page nest past, by a reading under the
/// default caps; one under the same limit takes it.
#[test]
fn a_document_isn_t_taken_by_a_reading_opened_otherwise() {
    for kind in KINDS_ENCRYPTED {
        let table = written_otherwise(kind, true);
        let reading = opened(&table, "user");
        let encryptor = Encryptor::of(&reading).unwrap();
        let encryptor = encryptor.as_ref();
        let doc = reading.to_document().unwrap();
        let options = options(XrefKind::Stream, Some(write::Pack::DEFAULT));
        let mut packed = Vec::new();
        write::document(&mut packed, &doc, encryptor, Some(&reading), &options).unwrap();
        for (way, file) in [("a table", &table), ("packed", &packed)] {
            let name = format!("{kind:?}, {way}");
            let user = opened(file, "user");
            let locked = open(file);
            assert!(matches!(locked.encryption(), Encryption::Locked), "{name}");
            for password in [None, Some("wrong")] {
                let name = format!("{name}, read by {password:?}");
                let doc = match password {
                    None => read::document(file, &read::Options::DEFAULT),
                    Some(password) => read::document(
                        file,
                        &read::Options {
                            passwords: &[Password(password)],
                            ..read::Options::DEFAULT
                        },
                    ),
                };
                assert!(matches!(doc.encryption, Encryption::Locked), "{name}");
                assert_eq!(doc.unread().count() > 0, way == "packed", "{name}");
                not_taken(&user, &doc, None, &name);
                // Taken by a reading no password opened, as it was read.
                let mut taken = doc.clone();
                locked.adopt(&mut taken).unwrap();
                let own = locked.to_document().unwrap();
                let defaults = write::Options::DEFAULT;
                let written = [taken, own].map(|doc| {
                    let mut out = Vec::new();
                    let got = write::document(&mut out, &doc, None, Some(&locked), &defaults);
                    (got.map(|written| written.size), out)
                });
                assert!(written[0] == written[1], "{name}: {:?}", written[0].0);
            }
            let doc = read::document(
                file,
                &read::Options {
                    passwords: &[Password("user")],
                    ..read::Options::DEFAULT
                },
            );
            not_taken(&locked, &doc, None, &format!("{name}, read by the user's"));
            user.adopt(&mut doc.clone()).unwrap();
        }
    }
    // Read under a parser's nesting of 1: the pages and the page, which nest
    // deeper, unread.
    let file = spelled();
    let mut shallow = Options::DEFAULT;
    shallow.caps.parser.nesting = 1;
    let under = |options| Reading::open(Arc::<[u8]>::from(&file[..]), options).unwrap();
    let doc = under(&shallow).into_document().unwrap();
    let unread: Vec<ObjectId> = doc.unread().map(|(id, _)| id).collect();
    assert_eq!(unread, [ObjectId::new(2, 0), ObjectId::new(3, 0)]);
    not_taken(
        &open(&file),
        &doc,
        Some(ObjectId::new(2, 0)),
        "nested past a limit",
    );
    under(&shallow).adopt(&mut doc.clone()).unwrap();
}

/// A reading by position whose file was cut short after it was opened
/// doesn't take a document, as it can't read the objects to compare
/// ([`read::Error::Io`]), and leaves it as it was; the file as it was
/// again, asked again, it reads them again, and takes it.
#[cfg(any(unix, windows))]
#[test]
fn a_document_isn_t_taken_where_its_file_doesn_t_read() {
    let file = spelled();
    let dir = (tempfile::Builder::new())
        .prefix("pdf-structure-cut-")
        .tempdir()
        .unwrap();
    let path = dir.path().join("cut.pdf");
    std::fs::write(&path, &file).unwrap();
    let source = crate::read::FileBytes::new(std::fs::File::open(&path).unwrap()).unwrap();
    let reading = Reading::open(source, &Options::DEFAULT).unwrap();
    let doc = read::document(&file, &read::Options::DEFAULT);
    std::fs::write(&path, &file[..20]).unwrap();
    let mut left = doc.clone();
    let got = reading.adopt(&mut left);
    assert!(matches!(got, Err(read::Error::Io(_))), "{got:?}");
    assert_eq!(left, doc);
    assert_eq!(sources_of(&left), sources_of(&doc));
    std::fs::write(&path, &file).unwrap();
    reading.adopt(&mut left).unwrap();
    assert!(left.records().all(|(_, r)| r.source == reading.id()));
}

/// A document's bodies walk as the adapter they were, both ways: each
/// object that reads, as read with its record while it is, else anew; over
/// a document read whole, one edited, and one built.
#[test]
fn a_documents_bodies_walk_as_they_did() {
    let file = fixture::assembled(
        "1.7",
        &[
            (1, &b"<< /Type /Catalog >>"[..]),
            (2, b"<< /A 1 >>"),
            (3, b"<< /Unended ("),
            (4, b"42"),
        ],
        "<< /Size 5 /Root 1 0 R >>",
    );
    let read = read::document(&file, &Options::DEFAULT);
    let mut edited = read.clone();
    edited.get_mut(ObjectId::new(2, 0));
    edited.insert(7, 7);
    let mut built = crate::Document::new(pdf_objects::version::Version::new(1, 7), Dict::new());
    built.insert(1, dict! { "Type" => Object::name("Catalog") });
    // The adapter as it was: each that reads, with its record, then its body.
    fn body<'d>(
        (&id, held): (&ObjectId, &'d crate::source::Held),
    ) -> Option<(ObjectId, write::Body<'d>)> {
        let (object, record) = held.as_ref().ok()?;
        let object = Cow::Borrowed(object);
        let body = match record {
            Some(record) => write::Body::Read {
                object,
                record: Cow::Borrowed(record),
            },
            None => write::Body::New(object),
        };
        Some((id, body))
    }
    for doc in [&read, &edited, &built] {
        let old = doc.held_objects().filter_map(body);
        crate::source::tests::walked_alike(write::bodies(doc), old);
    }
    let read_ones = write::bodies(&read).filter(|(_, b)| matches!(b, write::Body::Read { .. }));
    assert_eq!(read_ones.count(), 3);
}

/// [`write::Writer`] streams whole files byte-for-byte equal to [`write::full`]
/// across cross-reference tables and streams, `/ID` omission and incremental
/// SHA-256 computation, dangling references, verified raw copies, renumbering,
/// and deterministic-IV encryption.
#[test]
fn streaming_writer_matches_full_byte_for_byte() {
    use std::sync::atomic::AtomicBool;

    use chacha20::ChaCha20Rng;

    let (plain, base_trailer) = plaintext();
    let mut id_trailer = base_trailer.clone();
    id_trailer.set("ID", vec![Object::hex(ID), Object::hex(b"old")]);
    let mut dangling_trailer = id_trailer.clone();
    dangling_trailer.set("DanglingRef", Object::reference(17));

    // Unencrypted whole files: with and without /ID[0], dangling references in
    // bodies and trailer, across Table and Stream xref sections.
    for kind in KINDS {
        for (label, trailer) in [
            ("no_id", &base_trailer),
            ("with_id", &id_trailer),
            ("dangling", &dangling_trailer),
        ] {
            let mut objects = plain.clone();
            // Add a dangling reference at the number immediately past the highest body so
            // an xref stream must skip over it identically to `write::full`.
            let next_num = objects.iter().map(|(n, _)| n + 1).max().unwrap();
            objects.push((
                next_num,
                Object::from(dict! {
                    "DanglingBodyRef" => Object::reference(next_num + 1),
                }),
            ));
            let opts = options(kind, None);

            let mut batch = Vec::new();
            let batch_written =
                write::full(&mut batch, bodies(&objects), trailer, None, None, &opts).unwrap();

            let mut streamed = Vec::new();
            let mut writer = write::Writer::begin(&mut streamed, None, &opts).unwrap();
            assert!(writer.bytes_written() > 0);
            assert_eq!(writer.bytes_written(), writer.next_offset());
            for (n, obj) in &objects {
                let expected_off = writer.next_offset();
                let pos = writer
                    .push(ObjectId::new(*n, 0), write::Body::from(obj))
                    .unwrap();
                assert_eq!(pos, expected_off, "{kind:?}/{label}");
            }
            let (out_ref, streamed_written) = writer.finish_into(trailer).unwrap();
            let _ = out_ref;

            assert_eq!(streamed, batch, "{kind:?}/{label}");
            assert_eq!(streamed_written, batch_written, "{kind:?}/{label}");
            assert_eq!(
                streamed_written.id,
                write::file_id(
                    write::first_id(trailer),
                    false,
                    &streamed[..streamed_written.start],
                ),
                "{kind:?}/{label}"
            );
            assert!(sound(&open(&streamed)), "{kind:?}/{label}");
        }
    }

    // Verified `Body::Read` copies and renumbering from an open `Reading`.
    let source_bytes = whole(&plain, &id_trailer, XrefKind::Table, None);
    let reading = open(&source_bytes);
    let mut doc = reading.to_document().unwrap();
    doc.get_dict_mut(PAGE).unwrap().set("Rotate", 90);
    let shift = |id: ObjectId| Some(ObjectId::new(id.number + 10, id.generation));
    for kind in KINDS {
        for renumber in [false, true] {
            let mut opts = options(kind, None);
            if renumber {
                opts.renumber = Some(&shift);
            }
            let left = write::encryption_objects(&doc, None);
            let doc_bodies = || {
                write::bodies(&doc)
                    .filter(|(id, body)| !write::left_out(body.object()) && !left.contains(id))
            };

            let mut batch = Vec::new();
            let batch_written = write::full(
                &mut batch,
                doc_bodies(),
                doc.trailer.dict(),
                None,
                Some(&reading),
                &opts,
            )
            .unwrap();

            let mut streamed = Vec::new();
            let mut writer = write::Writer::begin(&mut streamed, Some(&reading), &opts).unwrap();
            for (id, body) in doc_bodies() {
                writer.push(id, body).unwrap();
            }
            let streamed_written = writer.finish(doc.trailer.dict()).unwrap();

            assert_eq!(streamed, batch, "{kind:?}/renumber={renumber}");
            assert_eq!(
                streamed_written, batch_written,
                "{kind:?}/renumber={renumber}"
            );
        }
    }

    // Encrypted whole files: new AES-256 (`Encryptor::create_with` + direct `/Info` promotion)
    // and existing non-RC4 encrypted readings (`derived_methods`), compared byte-for-byte via
    // `derived` IVs.
    let prepared = Password("user").prepared().unwrap();
    for encrypt_metadata in [true, false] {
        let mut protection = Protection::new(&prepared);
        protection.encrypt_metadata = encrypt_metadata;
        let mut rng = ChaCha20Rng::seed_from_u64(77);
        let created = derived(Encryptor::create_with(&protection, &mut rng).unwrap());
        let mut direct_info_trailer = base_trailer.clone();
        direct_info_trailer.set("Info", dict! { "Title" => lit(TITLE) });
        for kind in KINDS {
            let opts = options(kind, None);
            let mut batch = Vec::new();
            let batch_written = write::full(
                &mut batch,
                bodies(&plain),
                &direct_info_trailer,
                Some(&created),
                None,
                &opts,
            )
            .unwrap();

            let resolve = pdf_objects::resolve_fn(|id: ObjectId| {
                plain
                    .iter()
                    .find(|(n, _)| ObjectId::new(*n, 0) == id)
                    .map(|(_, o)| o)
            });
            let encrypting = created
                .laid_out(None, None, &direct_info_trailer, &resolve)
                .unwrap();
            let mut streamed = Vec::new();
            let streamed_written = {
                let mut writer =
                    write::Writer::begin_encrypted(&mut streamed, &encrypting, None, &opts)
                        .unwrap();
                for (n, obj) in &plain {
                    writer
                        .push(ObjectId::new(*n, 0), write::Body::from(obj))
                        .unwrap();
                }
                writer.finish(&direct_info_trailer).unwrap()
            };

            assert_eq!(
                streamed, batch,
                "created/{kind:?}/metadata={encrypt_metadata}"
            );
            assert_eq!(
                streamed_written, batch_written,
                "created/{kind:?}/metadata={encrypt_metadata}"
            );
            let pdf = opened(&streamed, "user");
            assert!(sound(&pdf), "created/{kind:?}/metadata={encrypt_metadata}");
        }
    }

    for method in derived_methods().iter().filter(|m| !m.encryptor.rc4()) {
        for kind in KINDS {
            let source = whole(&plain, &id_trailer, kind, Some(&method.encryptor));
            let reading = opened(&source, "user");
            let doc = reading.to_document().unwrap();
            let enc = derived(Encryptor::of(&reading).unwrap().unwrap());
            let opts = options(kind, None);
            let left = write::encryption_objects(&doc, Some(&enc));
            let doc_bodies = || {
                write::bodies(&doc)
                    .filter(|(id, body)| !write::left_out(body.object()) && !left.contains(id))
            };

            let mut batch = Vec::new();
            let batch_written = write::full(
                &mut batch,
                doc_bodies(),
                doc.trailer.dict(),
                Some(&enc),
                Some(&reading),
                &opts,
            )
            .unwrap();

            let doc_ref = &doc;
            let encrypting = enc
                .laid_out(None, enc.at(), doc.trailer.dict(), &doc_ref)
                .unwrap();
            let mut streamed = Vec::new();
            let streamed_written = {
                let mut writer = write::Writer::begin_encrypted(
                    &mut streamed,
                    &encrypting,
                    Some(&reading),
                    &opts,
                )
                .unwrap();
                for (id, body) in doc_bodies() {
                    writer.push(id, body).unwrap();
                }
                writer.finish(doc.trailer.dict()).unwrap()
            };

            assert_eq!(streamed, batch, "{}/{kind:?}", method.name);
            assert_eq!(streamed_written, batch_written, "{}/{kind:?}", method.name);
        }
    }

    // Refusals: packed options, unusable object numbers, duplicates, encrypt_at collision, stop.
    let mut sink = Vec::new();
    assert_eq!(
        write::Writer::begin(
            &mut sink,
            None,
            &options(XrefKind::Table, Some(write::Pack::DEFAULT))
        )
        .unwrap_err(),
        Error::PackedTable
    );
    assert_eq!(
        write::Writer::begin(
            &mut sink,
            None,
            &options(XrefKind::Stream, Some(write::Pack::DEFAULT))
        )
        .unwrap_err(),
        Error::PackedStream
    );

    let stop = AtomicBool::new(false);
    let mut opts = write::Options::DEFAULT;
    opts.stop = Some(&stop);
    let mut buf = Vec::new();
    let mut writer = write::Writer::begin(&mut buf, None, &opts).unwrap();
    assert_eq!(
        writer
            .push(ObjectId::new(0, 0), write::Body::from(&catalog()))
            .unwrap_err(),
        Error::Number(0)
    );
    assert_eq!(
        writer
            .push(
                ObjectId::new(write::NUMBERS, 0),
                write::Body::from(&catalog())
            )
            .unwrap_err(),
        Error::Number(write::NUMBERS)
    );
    writer
        .push(ObjectId::new(1, 0), write::Body::from(&catalog()))
        .unwrap();
    assert_eq!(
        writer
            .push(ObjectId::new(1, 0), write::Body::from(&catalog()))
            .unwrap_err(),
        Error::Twice(1)
    );
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        writer
            .push(ObjectId::new(2, 0), write::Body::from(&catalog()))
            .unwrap_err(),
        Error::Stopped
    );
}

/// [`write::UpdateWriter`] streams incremental updates byte-for-byte equal to
/// [`write::update`] across tables and streams, bases with and without trailing
/// newlines, prefixes, unchanged pass-throughs (writing zero bytes), chained
/// revisions, duplicate refusals, and encrypted updates.
#[test]
fn streaming_update_writer_matches_update_byte_for_byte() {
    let (plain, trailer) = plaintext();
    let mut id_trailer = trailer.clone();
    id_trailer.set("ID", vec![Object::hex(ID), Object::hex(b"old")]);

    for kind in KINDS {
        let initial = whole(&plain, &id_trailer, kind, None);
        // Test both trailing `\n` (`ends_line == true`) and stripped trailing `\n`
        // (`ends_line == false`), plus a 100-byte prefix before `%PDF-`.
        let trimmed = initial.strip_suffix(b"\n").unwrap().to_vec();
        let prefixed = [&PREFIX[..], &initial].concat();

        for (label, source) in [
            ("newline", initial),
            ("no_newline", trimmed),
            ("prefixed", prefixed),
        ] {
            let reading = open(&source);
            let base = write::Base::of(&reading).unwrap();

            // 1. Passing only unchanged `Body::Read` entries (or nothing) writes 0 bytes
            // even when `!base.ends_line`.
            let doc = reading.to_document().unwrap();
            let mut untouched = Vec::new();
            let mut uw = write::Writer::begin_update(
                &mut untouched,
                &base,
                Some(&reading),
                &write::Options::DEFAULT,
            )
            .unwrap();
            for (id, body) in write::bodies(&doc).filter(|(_, b)| !write::left_out(b.object())) {
                assert_eq!(uw.push(id, body).unwrap(), None, "{kind:?}/{label}");
            }
            assert_eq!(uw.bytes_written(), 0, "{kind:?}/{label}");
            assert_eq!(uw.finish().unwrap(), None, "{kind:?}/{label}");
            assert!(untouched.is_empty(), "{kind:?}/{label}");

            // 2. Modifying a page and adding an annotation matches `write::update` byte-for-byte,
            // and `next_offset()` predicts the exact file offset (including pending `\n`).
            let mut edited = reading.to_document().unwrap();
            let note = edited.add(dict! {
                "Type" => Object::name("Annot"),
                "Subtype" => Object::name("Text"),
                "Contents" => lit(NOTE),
            });
            let page = edited.get_dict_mut(PAGE).unwrap();
            page.set("Rotate", 90);
            page.set("Annots", vec![Object::from(note)]);

            let update_bodies =
                || write::bodies(&edited).filter(|(_, b)| !write::left_out(b.object()));

            let mut batch = source.clone();
            let batch_written = write::update(
                &mut batch,
                &base,
                update_bodies(),
                None,
                Some(&reading),
                &write::Options::DEFAULT,
            )
            .unwrap()
            .unwrap();

            let mut streamed = source.clone();
            let mut uw = write::UpdateWriter::begin(
                &mut streamed,
                &base,
                Some(&reading),
                &write::Options::DEFAULT,
            )
            .unwrap();
            for (id, body) in update_bodies() {
                let predicted = uw.next_offset();
                if let Some(pos) = uw.push(id, body).unwrap() {
                    assert_eq!(pos, predicted, "{kind:?}/{label}/{id:?}");
                }
            }
            let streamed_written = uw.finish().unwrap().unwrap();

            assert_eq!(streamed, batch, "{kind:?}/{label}");
            assert_eq!(streamed_written, batch_written, "{kind:?}/{label}");

            // 3. Chained second incremental revision on `streamed_written.base`.
            let rev2_obj = Object::from(dict! { "Type" => Object::name("Annot"), "F" => 4 });
            let rev2_id = ObjectId::new(streamed_written.size + 2, 0);
            let mut batch2 = batch.clone();
            let batch2_written = write::update(
                &mut batch2,
                &batch_written.base,
                [(rev2_id, write::Body::from(&rev2_obj))],
                None,
                Some(&reading),
                &write::Options::DEFAULT,
            )
            .unwrap()
            .unwrap();

            let mut streamed2 = streamed.clone();
            let mut uw2 = write::UpdateWriter::begin(
                &mut streamed2,
                &streamed_written.base,
                Some(&reading),
                &write::Options::DEFAULT,
            )
            .unwrap();
            uw2.push(rev2_id, write::Body::from(&rev2_obj)).unwrap();
            let streamed2_written = uw2.finish().unwrap().unwrap();
            assert_eq!(streamed2, batch2, "{kind:?}/{label}/rev2");
            assert_eq!(streamed2_written, batch2_written, "{kind:?}/{label}/rev2");
        }
    }

    // Duplicate number refusal between passed-over `Body::Read` and modified `Body::New` in both orders.
    let initial = whole(&plain, &id_trailer, XrefKind::Table, None);
    let reading = open(&initial);
    let base = write::Base::of(&reading).unwrap();
    let doc = reading.to_document().unwrap();
    let read_cat = write::bodies(&doc)
        .find(|(id, _)| *id == ObjectId::new(1, 0))
        .unwrap()
        .1;

    let mut sink = Vec::new();
    let mut uw =
        write::UpdateWriter::begin(&mut sink, &base, Some(&reading), &write::Options::DEFAULT)
            .unwrap();
    assert_eq!(
        uw.push(ObjectId::new(1, 0), read_cat.clone()).unwrap(),
        None
    );
    assert_eq!(
        uw.push(ObjectId::new(1, 0), write::Body::from(&catalog()))
            .unwrap_err(),
        Error::Twice(1)
    );

    let mut sink = Vec::new();
    let mut uw =
        write::UpdateWriter::begin(&mut sink, &base, Some(&reading), &write::Options::DEFAULT)
            .unwrap();
    uw.push(ObjectId::new(1, 0), write::Body::from(&catalog()))
        .unwrap();
    assert_eq!(
        uw.push(ObjectId::new(1, 0), read_cat).unwrap_err(),
        Error::Twice(1)
    );

    // Encrypted incremental updates across all methods (with deterministic IVs).
    let methods = methods();
    for (name, _kind, _method, source) in sources(&methods) {
        let reading = opened(&source, "user");
        let mut edited = reading.to_document().unwrap();
        let note = edited.add(dict! {
            "Type" => Object::name("Annot"),
            "Subtype" => Object::name("Square"),
            "Contents" => lit(NOTE),
        });
        let page = edited.get_dict_mut(PAGE).unwrap();
        page.set("Rotate", 90);
        page.set("Annots", vec![Object::from(note)]);

        let base = write::Base::of(&reading).unwrap();
        let encryptor = derived(Encryptor::of(&reading).unwrap().unwrap());
        let given = || [PAGE, note].map(|id| (id, write::Body::from(edited.get(id).unwrap())));

        let mut batch = source.clone();
        let batch_written = write::update(
            &mut batch,
            &base,
            given(),
            Some(&encryptor),
            Some(&reading),
            &write::Options::DEFAULT,
        )
        .unwrap()
        .unwrap();

        let mut streamed = source.clone();
        let edited_ref = &edited;
        let streamed_written = {
            let mut uw = write::Writer::begin_update_encrypted(
                &mut streamed,
                &base,
                &encryptor,
                &edited_ref,
                Some(&reading),
                &write::Options::DEFAULT,
            )
            .unwrap();
            for (id, body) in given() {
                uw.push(id, body).unwrap();
            }
            uw.finish().unwrap().unwrap()
        };

        assert_eq!(streamed, batch, "{name}");
        assert_eq!(streamed_written, batch_written, "{name}");
        let pdf = opened(&streamed, "user");
        assert!(sound(&pdf), "{name}: {:?}", pdf.faults());
    }
}

/// [`write::Writer`] and [`write::UpdateWriter`] require only `std::io::Write`
/// (no `Seek`), shrink their per-body scratch buffer back to `<= 64 KiB` so
/// streaming hundreds of megabytes keeps memory bounded by a single body,
/// surface sink failures as [`Error::WriteIo`], and never include plaintext in
/// `Debug` output.
#[test]
fn streaming_writers_bound_memory_and_propagate_write_io_errors() {
    use std::io;

    struct CountingSink {
        bytes: usize,
    }

    impl io::Write for CountingSink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes += buf.len();
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct FailingSink {
        fail_after: usize,
        written: usize,
    }

    impl io::Write for FailingSink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.written + buf.len() > self.fail_after {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "sink closed"));
            }
            self.written += buf.len();
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[cfg(target_os = "linux")]
    fn current_rss_kib() -> Option<usize> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
        line.split_whitespace().nth(1)?.parse().ok()
    }

    // Stream 128 x 4 MiB = 512 MiB through `Writer` into a non-`Seek` sink while keeping peak
    // scratch capacity <= 64 KiB after every object. Process-wide `VmRSS` is checked in an
    // isolated single-test child process so concurrent sibling tests in `cargo test` cannot
    // inflate `/proc/self/status` during the measurement.
    const CHUNK: usize = 4 * 1024 * 1024;
    const COUNT: u32 = 128;

    #[cfg(target_os = "linux")]
    let isolated_rss_child = std::env::var_os("PDF_STRUCTURE_RSS_ISOLATED").is_some();
    #[cfg(target_os = "linux")]
    let rss_before = isolated_rss_child.then(current_rss_kib).flatten();

    let mut sink = CountingSink { bytes: 0 };
    let mut writer = write::Writer::begin(&mut sink, None, &write::Options::DEFAULT).unwrap();
    writer
        .push(
            ObjectId::new(1, 0),
            write::Body::from(&Object::from(dict! {
                "Type" => Object::name("Catalog"),
                "Secret" => lit(b"TOP_SECRET_SENTINEL_PAYLOAD"),
            })),
        )
        .unwrap();
    let writer_dbg = format!("{writer:?}");
    assert!(!writer_dbg.contains("TOP_SECRET_SENTINEL_PAYLOAD"));

    for i in 0..COUNT {
        let id = ObjectId::new(2 + i, 0);
        let stream = Object::from(Stream::new(
            dict! { "Type" => Object::name("XObject"), "Subtype" => Object::name("Image") },
            vec![(i & 0xff) as u8; CHUNK],
        ));
        writer
            .push(id, write::Body::New(Cow::Owned(stream)))
            .unwrap();
        assert!(
            writer.scratch_capacity() <= 64 * 1024,
            "scratch capacity {} exceeded 64 KiB after body {i}",
            writer.scratch_capacity()
        );
    }

    #[cfg(target_os = "linux")]
    let rss_after_pushes = isolated_rss_child.then(current_rss_kib).flatten();

    let trailer = dict! {
        "Root" => Object::reference(1),
        "ID" => vec![Object::hex(ID), Object::hex(ID)],
    };
    let written = writer.finish(&trailer).unwrap();
    assert_eq!(sink.bytes, written.base.len);
    assert!(sink.bytes > (COUNT as usize) * CHUNK);
    assert!(written.id.is_some());

    #[cfg(target_os = "linux")]
    if isolated_rss_child {
        let (Some(before), Some(after)) = (rss_before, rss_after_pushes) else {
            panic!("expected /proc/self/status VmRSS on Linux");
        };
        let growth_kib = after.saturating_sub(before);
        assert!(
            growth_kib < 64 * 1024,
            "streaming 512 MiB grew VmRSS by {growth_kib} KiB (before={before} KiB, after={after} KiB)"
        );
        return;
    }

    #[cfg(all(target_os = "linux", not(miri)))]
    {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .env("PDF_STRUCTURE_RSS_ISOLATED", "1")
            .args([
                "--exact",
                "write::tests::streaming_writers_bound_memory_and_propagate_write_io_errors",
                "--test-threads=1",
                "--nocapture",
            ])
            .output()
            .expect("spawn isolated VmRSS child test");
        assert!(
            output.status.success(),
            "isolated VmRSS child failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }

    // Same scratch bound and Debug hygiene on `UpdateWriter`.
    let initial = file(&[]);
    let reading = open(&initial);
    let base = write::Base::of(&reading).unwrap();
    let mut update_sink = CountingSink { bytes: 0 };
    let mut uw = write::UpdateWriter::begin(
        &mut update_sink,
        &base,
        Some(&reading),
        &write::Options::DEFAULT,
    )
    .unwrap();
    let big_stream = Object::from(Stream::new(
        dict! { "Secret" => lit(b"UPDATE_SECRET_SENTINEL") },
        vec![0xAB; CHUNK],
    ));
    uw.push(
        ObjectId::new(2, 0),
        write::Body::New(Cow::Owned(big_stream)),
    )
    .unwrap();
    assert!(uw.scratch_capacity() <= 64 * 1024);
    assert!(!format!("{uw:?}").contains("UPDATE_SECRET_SENTINEL"));
    uw.finish().unwrap().unwrap();
    assert!(update_sink.bytes > CHUNK);

    // `Error::WriteIo` propagation on header write, mid-`push`, leading `\n`, and `finish`.
    let header_err = write::Writer::begin(
        FailingSink {
            fail_after: 0,
            written: 0,
        },
        None,
        &write::Options::DEFAULT,
    )
    .unwrap_err();
    assert!(
        matches!(
            header_err,
            Error::WriteIo {
                kind: io::ErrorKind::BrokenPipe,
                ..
            }
        ),
        "{header_err:?}"
    );

    let mut mid_writer = write::Writer::begin(
        FailingSink {
            fail_after: 20,
            written: 0,
        },
        None,
        &write::Options::DEFAULT,
    )
    .unwrap();
    let push_err = mid_writer
        .push(ObjectId::new(1, 0), write::Body::from(&catalog()))
        .unwrap_err();
    assert!(
        matches!(
            push_err,
            Error::WriteIo {
                kind: io::ErrorKind::BrokenPipe,
                ..
            }
        ),
        "{push_err:?}"
    );

    let mut finish_writer = write::Writer::begin(
        FailingSink {
            fail_after: 60,
            written: 0,
        },
        None,
        &write::Options::DEFAULT,
    )
    .unwrap();
    finish_writer
        .push(ObjectId::new(1, 0), write::Body::from(&catalog()))
        .unwrap();
    let finish_err = finish_writer
        .finish(&dict! { "Root" => Object::reference(1) })
        .unwrap_err();
    assert!(
        matches!(
            finish_err,
            Error::WriteIo {
                kind: io::ErrorKind::BrokenPipe,
                ..
            }
        ),
        "{finish_err:?}"
    );

    let trimmed = initial.strip_suffix(b"\n").unwrap();
    let trimmed_reading = open(trimmed);
    let trimmed_base = write::Base::of(&trimmed_reading).unwrap();
    let mut newline_uw = write::UpdateWriter::begin(
        FailingSink {
            fail_after: 0,
            written: 0,
        },
        &trimmed_base,
        Some(&trimmed_reading),
        &write::Options::DEFAULT,
    )
    .unwrap();
    let nl_err = newline_uw
        .push(ObjectId::new(1, 0), write::Body::from(&catalog()))
        .unwrap_err();
    assert!(
        matches!(
            nl_err,
            Error::WriteIo {
                kind: io::ErrorKind::BrokenPipe,
                ..
            }
        ),
        "{nl_err:?}"
    );
}

/// Preserving an existing file's encryption (`Encryptor::of`) under a
/// renumbering that leaves `/Encrypt` unmapped (`None`) allocates a new
/// `/Encrypt` object number without treating the encryption as newly created,
/// so a `/Metadata` stream carrying its own `/Identity` `/Crypt` filter keeps
/// that filter intact through both `write::full` and `write::Parts`.
#[test]
fn renumbering_away_encrypt_preserves_metadata_identity_crypt_filter() {
    let methods = methods();
    let trailer = dict! { "Root" => Object::reference(1) };
    for method in standard(&methods) {
        if !method.filters {
            continue;
        }
        let name = method.name;
        let identity = Object::from(dict! {
            "Type" => Object::name("CryptFilterDecodeParms"),
            "Name" => Object::name("Identity"),
        });
        let meta_dict = dict! {
            "Type" => Object::name("Metadata"),
            "Subtype" => Object::name("XML"),
            "Filter" => vec![Object::name("Crypt")],
            "DecodeParms" => vec![identity],
        };
        let objects = [
            (
                1,
                Object::from(dict! {
                    "Type" => Object::name("Catalog"),
                    "Metadata" => Object::reference(2),
                }),
            ),
            (2, Object::from(Stream::new(meta_dict, XMP.to_vec()))),
        ];
        let src_bytes = encrypted_by(&method.encryptor, &objects, &trailer, XrefKind::Table);
        let reading = opened(&src_bytes, "user");
        let own = Encryptor::of(&reading).unwrap().unwrap();
        assert!(!own.writes_metadata_anew(), "{name}");
        let doc = reading.to_document().unwrap();

        // Map catalog `1 -> 10` and metadata `2 -> 20`, leaving `/Encrypt` (`ENCRYPT`) unmapped.
        let map = |id: ObjectId| match (id.number, id.generation) {
            (1, 0) => Some(ObjectId::new(10, 0)),
            (2, 0) => Some(ObjectId::new(20, 0)),
            _ => None,
        };
        let renumbered_own = own.renumbered(&map);
        assert!(!renumbered_own.writes_metadata_anew(), "{name}");

        let mut opts = write::Options::DEFAULT;
        opts.renumber = Some(&map);
        let mut out = Vec::new();
        write::document(&mut out, &doc, Some(&own), Some(&reading), &opts).unwrap();
        assert!(
            holds(&out, XMP),
            "{name}: XMP stays in the clear under /Crypt Identity"
        );
        let reopened = opened(&out, "user");
        assert_eq!(
            reopened
                .decoded_within(ObjectId::new(20, 0), usize::MAX)
                .unwrap(),
            XMP,
            "{name}"
        );

        let resolve = &doc;
        let encrypting = own
            .laid_out(Some(&map), None, doc.trailer.dict(), &resolve)
            .unwrap();
        let parts = write::Parts::new(&encrypting, Some(&reading)).unwrap();
        let mut part_out = Vec::new();
        let body = write::Body::Read {
            object: Cow::Borrowed(doc.get(ObjectId::new(2, 0)).unwrap()),
            record: Cow::Borrowed(doc.record(ObjectId::new(2, 0)).unwrap()),
        };
        parts
            .body(
                &mut part_out,
                ObjectId::new(2, 0),
                ObjectId::new(20, 0),
                &body,
            )
            .unwrap();
        assert!(holds(&part_out, XMP), "{name}");
    }
}

#[test]
fn copy_inspection_helpers_report_per_object_keys_offsets_and_refusals() {
    let methods = methods();
    for method in standard(&methods) {
        let want_per_object = !method.name.starts_with("AES-256");
        assert_eq!(
            method.encryptor.per_object(),
            want_per_object,
            "{}",
            method.name
        );
    }

    let plain = spelled();
    let reading = open(&plain);
    let doc = reading.to_document().unwrap();
    let id3 = ObjectId::new(3, 0);
    let rec3 = doc.record(id3).unwrap();
    assert!(rec3.copies_at_offset());
    let body_read = write::Body::Read {
        object: Cow::Borrowed(doc.get(id3).unwrap()),
        record: Cow::Borrowed(rec3),
    };
    let body_new = write::Body::from(doc.get(id3).unwrap());
    let parts = write::Parts::plain(Some(&reading), None).unwrap();
    assert!(parts.copies(id3, id3, &body_read).unwrap());
    assert!(!parts.copies(id3, id3, &body_new).unwrap());
    let parts_none = write::Parts::plain(None, None).unwrap();
    assert!(!parts_none.copies(id3, id3, &body_read).unwrap());

    let packed = members_spelled();
    let packed_doc = open(&packed).to_document().unwrap();
    assert!(
        !packed_doc
            .record(ObjectId::new(4, 0))
            .unwrap()
            .copies_at_offset()
    );

    assert!(Error::Elsewhere(id3).is_copy_refusal());
    assert!(Error::Changed(Some(id3)).is_copy_refusal());
    assert!(
        Error::Gone {
            id: id3,
            at: rec3.at,
        }
        .is_copy_refusal()
    );
    assert!(Error::Placed(id3).is_copy_refusal());
    assert!(
        Error::Data {
            id: id3,
            why: "damaged".into(),
        }
        .is_copy_refusal()
    );
    assert!(!Error::Locked.is_copy_refusal());
    assert!(!Error::Rootless.is_copy_refusal());
    assert!(!Error::Stopped.is_copy_refusal());
}
