//! Signed files, for tests: a file or an incremental update with a signature
//! dictionary whose `/ByteRange` is every byte but its `/Contents`, filled
//! from what a closure makes of those bytes; updates that write objects
//! again, or point a number at an older one; and a CMS signature around a
//! digest, as plain DER.
//!
//! Nothing here hashes or signs: the caller does, or gives any bytes where a
//! test reads no signature's value.

use pdf_objects::ObjectId;
use pdf_objects::object::{Dict, Object};

use crate::fixture::{self, Body, Xref};

/// `/ByteRange` as it's written before the file is laid out, as wide as any
/// that replaces it.
const RANGE: [i64; 4] = [0, 1_111_111_111, 2_222_222_222, 3_333_333_333];
/// The byte `/Contents` is written of before it's filled, twice the room.
const FILL: char = '~';

/// A signature dictionary's object in the objects given, and the bytes its
/// `/Contents` has room for.
#[derive(Debug, Clone, Copy)]
pub struct Slot {
    /// The object's number, generation 0: its dictionary is given a
    /// `/ByteRange` and a `/Contents`.
    pub object: u32,
    /// How many bytes `/Contents` holds: what's made of the file is padded
    /// with zeros to it, as a signer that reserves room for it does.
    pub room: usize,
}

/// `objects` under `trailer`, written as [`fixture::file`] writes them with a
/// table, the dictionary at `slot` signing the whole file: `contents` is
/// given the bytes its `/ByteRange` names, and gives its `/Contents`.
pub fn signed(
    objects: &[(u32, Body)],
    trailer: Dict,
    slot: Slot,
    contents: impl FnOnce(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let objects = with_slot(objects, slot);
    let file = fixture::file("1.7", &objects, trailer, Xref::Table);
    filled(file, slot, contents)
}

/// `file` with an incremental update (ISO 32000-2, 7.5.6) of `objects` and a
/// section that points each of `moved`'s numbers at the offset given, under
/// `trailer`, which is given `/Size` and `/Prev`.
pub fn updated(
    file: &[u8],
    objects: &[(u32, Body)],
    moved: &[(u32, usize)],
    trailer: Dict,
) -> Vec<u8> {
    let mut out = file.to_vec();
    let mut rows: Vec<(u32, usize)> = moved.to_vec();
    for (n, body) in objects {
        rows.push((*n, out.len()));
        fixture::indirect(&mut out, *n, body);
    }
    rows.sort_unstable();
    let last = rows.iter().map(|(n, _)| i64::from(*n) + 1).max();
    let size = number_after(file, b"/Size ").max(last.unwrap_or(0));
    let section = out.len();
    out.extend_from_slice(b"xref\n");
    for (n, offset) in rows {
        out.extend_from_slice(format!("{n} 1\n{offset:010} 00000 n \n").as_bytes());
    }
    let mut trailer = trailer;
    trailer.set("Size", size);
    trailer.set("Prev", number_after(file, b"startxref\n"));
    out.extend_from_slice(b"trailer\n");
    fixture::value(&mut out, &trailer.into());
    out.extend_from_slice(format!("\nstartxref\n{section}\n%%EOF\n").as_bytes());
    out
}

/// `file` with an incremental update of `objects`, the dictionary at `slot`
/// signing the whole of it, as [`signed`] has it.
pub fn signed_update(
    file: &[u8],
    objects: &[(u32, Body)],
    trailer: Dict,
    slot: Slot,
    contents: impl FnOnce(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let objects = with_slot(objects, slot);
    filled(updated(file, &objects, &[], trailer), slot, contents)
}

/// Where the last object numbered `number` begins in `file`: its older ones
/// by a prefix of it.
///
/// # Panics
///
/// Where there's none.
pub fn offset_of(file: &[u8], number: u32) -> usize {
    let head = format!("\n{number} 0 obj\n");
    rfind(file, head.as_bytes()).expect("the file has the object") + 1
}

/// The bytes a `/ByteRange` of offsets and lengths names, joined.
pub fn covered(file: &[u8], range: &[i64]) -> Vec<u8> {
    let at = |n: i64| usize::try_from(n).expect("an offset in the file");
    (range.as_chunks::<2>().0.iter())
        .flat_map(|[from, len]| &file[at(*from)..at(from + len)])
        .copied()
        .collect()
}

fn with_slot(objects: &[(u32, Body)], slot: Slot) -> Vec<(u32, Body)> {
    let mut objects = objects.to_vec();
    let body = (objects.iter_mut()).find(|(n, _)| *n == slot.object);
    let Some((_, Body::Object(object))) = body else {
        panic!("{} is no object given", slot.object);
    };
    let dict = object.as_dict_mut().expect("a signature is a dictionary");
    dict.set("ByteRange", RANGE.map(Object::from).to_vec());
    let fill = String::from(FILL).repeat(2 * slot.room);
    dict.set("Contents", Object::text(&fill));
    objects
}

/// `file`'s last placeholders written over: `/ByteRange` by its numbers, and
/// `/Contents` by what `contents` makes of the bytes they name, in
/// hexadecimal.
fn filled(mut file: Vec<u8>, slot: Slot, contents: impl FnOnce(&[u8]) -> Vec<u8>) -> Vec<u8> {
    let fill = String::from(FILL).repeat(2 * slot.room);
    let start = rfind(&file, format!("({fill})").as_bytes()).expect("the place of /Contents");
    let end = start + fill.len() + 2;

    let before = format!("[{} {} {} {}]", RANGE[0], RANGE[1], RANGE[2], RANGE[3]);
    let at = rfind(&file, before.as_bytes()).expect("the place of /ByteRange");
    let range = [0, start, end, file.len() - end].map(|n| n as i64);
    let numbers = format!("{} {} {} {}", range[0], range[1], range[2], range[3]);
    let after = format!("[{numbers:<0$}]", before.len() - 2);
    file[at..at + before.len()].copy_from_slice(after.as_bytes());

    let mut value = contents(&covered(&file, &range));
    assert!(value.len() <= slot.room, "{} bytes", value.len());
    value.resize(slot.room, 0);
    let hex: String = value.iter().map(|b| format!("{b:02x}")).collect();
    file[start..end].copy_from_slice(format!("<{hex}>").as_bytes());
    file
}

fn rfind(file: &[u8], wanted: &[u8]) -> Option<usize> {
    file.windows(wanted.len()).rposition(|w| w == wanted)
}

/// The number after the last `key` in `file`.
fn number_after(file: &[u8], key: &[u8]) -> i64 {
    let at = rfind(file, key).expect("a file this writes") + key.len();
    (file[at..].iter())
        .take_while(|b| b.is_ascii_digit())
        .fold(0, |n, b| n * 10 + i64::from(b - b'0'))
}

/// A reference to object `number`, generation 0.
pub fn reference(number: u32) -> Object {
    Object::from(ObjectId::new(number, 0))
}

/// `contents` as a DER value of `tag` (X.690, 8.1).
pub fn der(tag: u8, contents: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match contents.len() {
        short @ 0..=0x7F => out.push(short as u8),
        long => {
            let bytes = long.to_be_bytes();
            let skip = bytes.iter().take_while(|&&b| b == 0).count();
            out.push(0x80 | (bytes.len() - skip) as u8);
            out.extend_from_slice(&bytes[skip..]);
        }
    }
    out.extend_from_slice(contents);
    out
}

/// A detached CMS SignedData (RFC 5652, 5.1) of one signer, whose signed
/// attributes hold `digest` as the SHA-256 digest of what's signed. It has no
/// certificate, and its signature is 64 zeros, which no key made: it's for
/// what's read of a digest, and verifies as nothing.
pub fn detached_cms(digest: &[u8; 32]) -> Vec<u8> {
    const SEQUENCE: u8 = 0x30;
    const SET: u8 = 0x31;
    const OID: u8 = 0x06;
    const OCTETS: u8 = 0x04;
    let seq = |parts: &[Vec<u8>]| der(SEQUENCE, &parts.concat());
    let integer = |n: u8| der(0x02, &[n]);
    // 1.2.840.113549.1.7 and .1.9: PKCS #7's types and PKCS #9's attributes.
    let pkcs7 = |n: u8| der(OID, &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 7, n]);
    let pkcs9 = |n: u8| der(OID, &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 9, n]);
    let attribute = |id: Vec<u8>, value: Vec<u8>| seq(&[id, der(SET, &value)]);

    let sha256 = seq(&[der(OID, &[0x60, 0x86, 0x48, 0x01, 0x65, 3, 4, 2, 1])]);
    let rsa = seq(&[
        der(OID, &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 1, 1]),
        der(0x05, &[]),
    ]);
    let attributes = [
        // contentType: data.
        attribute(pkcs9(3), pkcs7(1)),
        // messageDigest.
        attribute(pkcs9(4), der(OCTETS, digest)),
    ];
    let signer = seq(&[
        integer(1),
        // An issuer of no name, serial 1.
        seq(&[seq(&[]), integer(1)]),
        sha256.clone(),
        der(0xA0, &attributes.concat()),
        rsa,
        der(OCTETS, &[0; 64]),
    ]);
    let signed_data = seq(&[
        integer(1),
        der(SET, &sha256),
        seq(&[pkcs7(1)]),
        der(SET, &signer),
    ]);
    seq(&[pkcs7(2), der(0xA0, &signed_data)])
}

#[cfg(test)]
mod tests {
    use pdf_objects::dict;
    use pdf_structure::read::{Options, Reading};

    use super::*;

    fn slot(object: u32) -> Slot {
        Slot { object, room: 300 }
    }

    /// The signature dictionary at object 1, as `file` reads now: its range,
    /// and its value.
    fn read(file: &[u8]) -> (Vec<i64>, Vec<u8>) {
        let reading = Reading::open(file, &Options::DEFAULT).unwrap();
        assert!(reading.revisions().iter().all(|r| r.end.is_some()));
        let signature = reading.get(ObjectId::new(1, 0)).unwrap();
        let dict = signature.as_dict().unwrap();
        let range = dict.get("ByteRange").unwrap().as_array().unwrap();
        (
            range.iter().map(|n| n.as_integer().unwrap()).collect(),
            dict.get("Contents").unwrap().as_bytes().unwrap().to_vec(),
        )
    }

    /// A signature's range is the file but its value, delimiters among it,
    /// and stays so under an update; the next one's is the longer file.
    #[test]
    fn a_signed_files_range_leaves_out_its_value_alone() {
        let trailer = || dict! { "Root" => reference(2) };
        let objects: [(u32, Body); 2] = [
            (1, dict! { "Type" => Object::name("Sig") }.into()),
            (2, dict! { "Type" => Object::name("Catalog") }.into()),
        ];
        let seen = std::cell::RefCell::new(Vec::new());
        let sign = |bytes: &[u8]| {
            *seen.borrow_mut() = bytes.to_vec();
            detached_cms(&[7; 32])
        };
        let file = signed(&objects, trailer(), slot(1), sign);
        let (range, value) = read(&file);
        assert_eq!(value.len(), 300);
        assert!(value.starts_with(&detached_cms(&[7; 32])));
        assert_eq!(covered(&file, &range), *seen.borrow());
        let gap = &file[range[1] as usize..range[2] as usize];
        assert_eq!((gap.first(), gap.last()), (Some(&b'<'), Some(&b'>')));
        assert_eq!(range[2] + range[3], file.len() as i64);

        // An update leaves it as it was; one that signs is a longer range.
        let later = updated(&file, &objects[1..], &[], trailer());
        assert_eq!(read(&later).0, range);
        let again = signed_update(&later, &objects[..1], trailer(), slot(1), sign);
        let (longer, _) = read(&again);
        assert_eq!(longer[2] + longer[3], again.len() as i64);
        assert!(again.starts_with(&later));
        // The number pointed back at the first.
        let back = [(1, offset_of(&file, 1))];
        assert_eq!(
            read(&updated(&again, &[], &back, trailer())).0,
            range,
            "the older object"
        );
    }

    /// The CMS is DER to its end: each value's length what it holds.
    #[test]
    fn the_cms_nests_as_its_lengths_say() {
        fn values(mut bytes: &[u8]) -> usize {
            let mut count = 0;
            while let [tag, first, rest @ ..] = bytes {
                let (len, rest) = match *first {
                    short @ 0..=0x7F => (usize::from(short), rest),
                    long => {
                        let (len, rest) = rest.split_at(usize::from(long & 0x7F));
                        (len.iter().fold(0, |n, b| n << 8 | usize::from(*b)), rest)
                    }
                };
                let (inside, after) = rest.split_at(len);
                count += 1;
                if tag & 0x20 != 0 {
                    count += values(inside);
                }
                bytes = after;
            }
            assert!(bytes.is_empty());
            count
        }
        assert_eq!(values(&detached_cms(&[1; 32])), 31);
        assert_eq!(der(0x04, &[0; 300])[..4], [0x04, 0x82, 0x01, 0x2C]);
    }
}
