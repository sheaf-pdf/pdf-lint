//! A builder of CFF data for the tests and the fuzz bodies' seeds, laying the
//! format's structures down as Technical Note #5176 has them, each builder
//! giving back where it put what, so that a test finds a fault's place from
//! the builder and never types an offset.
//!
//! It's the tests' own, written for them: what it lays down is what the
//! reader is held to read, and fontTools reads its fonts too, by the seeds
//! they're written as.

use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use crate::dict::{Decimal, Operator};

// Named by its path, so that a file that includes this one by its own path
// (the benchmarks') finds it beside this one, and not its own `charstring`.
#[path = "fixture/charstring.rs"]
pub(crate) mod charstring;

/// Where the header's hdrSize is (§6, Table 8).
pub(crate) const HEADER_SIZE: usize = 2;

/// Where the header's offSize is (§6, Table 8).
pub(crate) const OFFSET_SIZE: usize = 3;

/// The byte laid between the header's four and its hdrSize, where a header is
/// longer.
pub(crate) const FILL: u8 = 0xBE;

/// An INDEX laid down (§5, Table 7): where each of its fields and objects
/// begins, from the data's first byte.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct IndexAt {
    /// Its count's first byte.
    pub(crate) start: usize,
    /// Its offSize's byte, where an empty INDEX's would be.
    pub(crate) offset_size: usize,
    /// The size of its offsets, 0 for an empty INDEX.
    pub(crate) size: usize,
    /// Each of its offsets, its count and one; none for an empty INDEX.
    pub(crate) offsets: Vec<usize>,
    /// Where each of its objects begins.
    pub(crate) objects: Vec<usize>,
    /// One past its last byte.
    pub(crate) end: usize,
}

impl IndexAt {
    /// The same INDEX laid down `by` bytes further into its data.
    fn moved(mut self, by: usize) -> IndexAt {
        for at in [&mut self.start, &mut self.offset_size, &mut self.end]
            .into_iter()
            .chain(&mut self.offsets)
            .chain(&mut self.objects)
        {
            *at += by;
        }
        self
    }
}

/// Lays an INDEX of `items` down at the end of `data`, its offsets of
/// `off_size` bytes, and says where its parts are. An empty INDEX is its count
/// alone (§5), whatever `off_size` is.
///
/// # Panics
///
/// Where `items` are more than an INDEX counts, or an offset doesn't fit in
/// `off_size` bytes: the builder lays down only what it's asked to, and a test
/// asking for an INDEX the format can't write asks wrongly.
pub(crate) fn index(data: &mut Vec<u8>, items: &[&[u8]], off_size: u8) -> IndexAt {
    let start = data.len();
    let count = u16::try_from(items.len()).expect("an INDEX counts 65,535 objects at the most");
    data.extend(count.to_be_bytes());
    if items.is_empty() {
        return IndexAt {
            start,
            offset_size: start + 2,
            end: start + 2,
            ..IndexAt::default()
        };
    }
    data.push(off_size);
    let size = usize::from(off_size);
    let offsets_at = start + 3;
    let objects_at = offsets_at + (items.len() + 1) * size;
    let mut offset = 1;
    let mut offsets = Vec::new();
    let mut objects = Vec::new();
    for item in items.iter().map(|item| item.len()).chain([0]) {
        offsets.push(data.len());
        objects.push(objects_at + offset - 1);
        put(data, offset, size);
        offset += item;
    }
    objects.pop();
    for item in items {
        data.extend_from_slice(item);
    }
    IndexAt {
        start,
        offset_size: start + 2,
        size,
        offsets,
        objects,
        end: data.len(),
    }
}

/// Writes `value` over the INDEX's offset `i`, in its offsets' size.
///
/// # Panics
///
/// Where the INDEX has no offset `i`, or `value` doesn't fit.
pub(crate) fn set_offset(data: &mut [u8], at: &IndexAt, i: usize, value: u32) {
    let mut bytes = Vec::new();
    put(&mut bytes, usize::try_from(value).unwrap(), at.size);
    data[at.offsets[i]..at.offsets[i] + at.size].copy_from_slice(&bytes);
}

/// Pushes `value` as `size` bytes, big-endian.
fn put(data: &mut Vec<u8>, value: usize, size: usize) {
    let value = u32::try_from(value).expect("an offset of 32 bits at the most");
    let bytes = value.to_be_bytes();
    assert!(
        bytes[..4 - size].iter().all(|&byte| byte == 0),
        "{value} doesn't fit in {size} bytes"
    );
    data.extend_from_slice(&bytes[4 - size..]);
}

/// The least offSize that holds `largest`.
fn least_size(largest: usize) -> u8 {
    match largest {
        0..=0xFF => 1,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFF_FFFF => 3,
        _ => 4,
    }
}

/// An integer operand in the shortest of Table 3's forms (§4).
pub(crate) fn int(value: i32) -> Vec<u8> {
    match value {
        -107..=107 => vec![(value + 139) as u8],
        108..=1131 => {
            let v = value - 108;
            vec![(v / 256 + 247) as u8, (v % 256) as u8]
        }
        -1131..=-108 => {
            let v = -value - 108;
            vec![(v / 256 + 251) as u8, (v % 256) as u8]
        }
        -32768..=32767 => {
            let [high, low] = (value as i16).to_be_bytes();
            vec![28, high, low]
        }
        _ => [&[29][..], &value.to_be_bytes()].concat(),
    }
}

/// An integer operand in Table 3's five-byte form, whatever its value: an
/// offset written before it's known, the DICT's length not changing with it.
pub(crate) fn int5(value: i32) -> Vec<u8> {
    [&[29][..], &value.to_be_bytes()].concat()
}

/// An operator's bytes (§4): its byte, or the escape, 12, and its second.
pub(crate) fn op(operator: Operator) -> Vec<u8> {
    match operator.code().to_be_bytes() {
        [0, code] => vec![code],
        [_, code] => vec![12, code],
    }
}

/// A DICT entry of integers: `operands`, then `operator`.
pub(crate) fn entry(operands: &[i32], operator: Operator) -> Vec<u8> {
    let mut out: Vec<u8> = operands.iter().flat_map(|&n| int(n)).collect();
    out.extend(op(operator));
    out
}

/// An operand as the builder writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operand {
    /// An integer in the shortest of Table 3's forms.
    Int(i32),
    /// An integer in Table 3's five-byte form.
    Long(i32),
    /// A real, in Table 5's nibbles of its text as `Display` writes it.
    Real(Decimal),
}

impl Operand {
    /// The operand's bytes.
    pub(crate) fn bytes(self) -> Vec<u8> {
        match self {
            Operand::Int(value) => int(value),
            Operand::Long(value) => int5(value),
            Operand::Real(decimal) => real(&decimal.to_string()),
        }
    }
}

/// A DICT entry: `operands`, then `operator`.
pub(crate) fn entry_of(operands: &[Operand], operator: Operator) -> Vec<u8> {
    let mut out: Vec<u8> = operands.iter().flat_map(|&n| n.bytes()).collect();
    out.extend(op(operator));
    out
}

/// A real operand (§4, Table 5): 30, then `text`'s nibbles, each digit its
/// own, `.` a point, `E-` and `E` an exponent, negative or not, `-` a minus
/// and `d` the reserved nibble; then the end, `f`, and a pad of `f` where
/// the nibbles are odd.
///
/// # Panics
///
/// Where `text` holds another character.
pub(crate) fn real(text: &str) -> Vec<u8> {
    let mut nibbles = Vec::new();
    let mut chars = text.bytes().peekable();
    while let Some(c) = chars.next() {
        nibbles.push(match c {
            b'0'..=b'9' => c - b'0',
            b'.' => 0xA,
            b'E' if chars.peek() == Some(&b'-') => {
                chars.next();
                0xC
            }
            b'E' => 0xB,
            b'd' => 0xD,
            b'-' => 0xE,
            _ => panic!("{c} isn't a real's"),
        });
    }
    nibbles.push(0xF);
    if nibbles.len() % 2 == 1 {
        nibbles.push(0xF);
    }
    let mut out = vec![30];
    out.extend(
        nibbles
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[high, low]| high << 4 | low),
    );
    out
}

/// A font set's parts (§§6-10), for [`Set::build`]: its header's fields, its
/// four fixed INDEXes' objects, and the bytes after them.
#[derive(Clone, Debug)]
pub(crate) struct Set {
    /// The header's major version.
    pub(crate) major: u8,
    /// The header's minor version.
    pub(crate) minor: u8,
    /// The header's hdrSize: past 4, [`FILL`] laid down up to it.
    pub(crate) header_size: u8,
    /// The header's offSize, or the least that holds the data's length.
    pub(crate) offset_size: Option<u8>,
    /// The Name INDEX's names.
    pub(crate) names: Vec<Vec<u8>>,
    /// The Top DICT INDEX's DICTs.
    pub(crate) top_dicts: Vec<Vec<u8>>,
    /// The String INDEX's strings.
    pub(crate) strings: Vec<Vec<u8>>,
    /// The Global Subr INDEX's subroutines.
    pub(crate) global_subrs: Vec<Vec<u8>>,
    /// Every INDEX's offSize, or for each the least that holds its offsets.
    pub(crate) off_size: Option<u8>,
    /// The bytes after the Global Subr INDEX: a font's structures.
    pub(crate) tail: Vec<u8>,
}

impl Default for Set {
    /// Version 1.0, a header of 4 bytes, and nothing in the INDEXes.
    fn default() -> Set {
        Set {
            major: 1,
            minor: 0,
            header_size: 4,
            offset_size: None,
            names: Vec::new(),
            top_dicts: Vec::new(),
            strings: Vec::new(),
            global_subrs: Vec::new(),
            off_size: None,
            tail: Vec::new(),
        }
    }
}

/// A font set laid down: its data, and where each INDEX's parts are.
#[derive(Clone, Debug)]
pub(crate) struct SetAt {
    /// The data, whole.
    pub(crate) data: Vec<u8>,
    /// The Name INDEX.
    pub(crate) names: IndexAt,
    /// The Top DICT INDEX.
    pub(crate) top_dicts: IndexAt,
    /// The String INDEX.
    pub(crate) strings: IndexAt,
    /// The Global Subr INDEX.
    pub(crate) global_subrs: IndexAt,
    /// Where the tail begins.
    pub(crate) tail: usize,
}

impl Set {
    /// Lays the set down: the header, [`FILL`] up to its hdrSize, the four
    /// INDEXes in order (§2), and the tail.
    pub(crate) fn build(&self) -> SetAt {
        let mut data = vec![self.major, self.minor, self.header_size, 0];
        data.resize(usize::from(self.header_size).max(4), FILL);
        let lay = |items: &[Vec<u8>], data: &mut Vec<u8>| {
            let items: Vec<&[u8]> = items.iter().map(Vec::as_slice).collect();
            let largest = 1 + items.iter().map(|item| item.len()).sum::<usize>();
            let off_size = self.off_size.unwrap_or_else(|| least_size(largest));
            index(data, &items, off_size)
        };
        let names = lay(&self.names, &mut data);
        let top_dicts = lay(&self.top_dicts, &mut data);
        let strings = lay(&self.strings, &mut data);
        let global_subrs = lay(&self.global_subrs, &mut data);
        let tail = data.len();
        data.extend_from_slice(&self.tail);
        data[OFFSET_SIZE] = self.offset_size.unwrap_or_else(|| least_size(data.len()));
        SetAt {
            data,
            names,
            top_dicts,
            strings,
            global_subrs,
            tail,
        }
    }
}

/// A whole font in Appendix D's layout, with names of the tests' own: a set
/// of it (one font, or several of one Top DICT), then its CharStrings INDEX,
/// its Private DICT and its Local Subr INDEX; its charset and its encoding,
/// where it gives them by offset; and a CIDFont's FDSelect, Font DICT INDEX,
/// and each Font DICT's Private DICT and Local Subr INDEX after them. Its Top
/// DICT is its entries, then its charset, Encoding, CharStrings, FDSelect,
/// FDArray and Private, where it gives them, each with offsets in Table 3's
/// five-byte form; and a Private DICT its entries, then its Subrs where it
/// has local subrs. The default is a name-keyed font that names its version,
/// full name, family name and weight by SID, gives its FontBBox, and has no
/// charset or Encoding operator, so takes the ISOAdobe charset and the
/// Standard Encoding by default (Table 9); [`Font::cid`] is a CIDFont's.
#[derive(Clone, Debug)]
pub(crate) struct Font {
    /// Its names, the set's Name INDEX: one font a name, each of the one Top
    /// DICT.
    pub(crate) names: Vec<Vec<u8>>,
    /// The set around it: its strings and global subrs, header, offSizes. Its
    /// names, Top DICTs and tail are the font's.
    pub(crate) set: Set,
    /// Its Top DICT's entries, each an entry's bytes, before those the
    /// builder writes.
    pub(crate) top: Vec<Vec<u8>>,
    /// Whether its Top DICT gives its CharStrings.
    pub(crate) charstrings_entry: bool,
    /// Whether its Top DICT gives its Private.
    pub(crate) private_entry: bool,
    /// Its glyphs' charstrings, `.notdef` first (§14).
    pub(crate) charstrings: Vec<Vec<u8>>,
    /// Its Private DICT's entries, each an entry's bytes, before Subrs.
    pub(crate) private: Vec<Vec<u8>>,
    /// Its local subrs: where there are any, the Private DICT ends with a
    /// Subrs entry, and the Local Subr INDEX follows it.
    pub(crate) subrs: Vec<Vec<u8>>,
    /// Its charset's bytes, the format byte first, where its Top DICT gives
    /// one by offset.
    pub(crate) charset: Option<Vec<u8>>,
    /// Its encoding's bytes, the format byte first, where its Top DICT gives
    /// one by offset ([`encoding_0`], [`encoding_1`], [`supplemented`]).
    pub(crate) encoding: Option<Vec<u8>>,
    /// A CIDFont's Font DICTs and FDSelect.
    pub(crate) cid: Option<Cid>,
}

/// A CIDFont's own structures (§§18, 19), for [`Font::cid`].
#[derive(Clone, Debug)]
pub(crate) struct Cid {
    /// Whether its Top DICT gives its FDArray.
    pub(crate) fd_array_entry: bool,
    /// Its Font DICTs, the Font DICT INDEX's.
    pub(crate) font_dicts: Vec<FontDict>,
    /// Its FDSelect's bytes, the format byte first ([`fd_select_0`],
    /// [`fd_select_3`]); `None` where its Top DICT gives no FDSelect.
    pub(crate) fd_select: Option<Vec<u8>>,
}

/// One of a CIDFont's Font DICTs: its entries, its Private DICT's and its
/// local subrs.
#[derive(Clone, Debug, Default)]
pub(crate) struct FontDict {
    /// Its entries, each an entry's bytes, before Private.
    pub(crate) entries: Vec<Vec<u8>>,
    /// Whether it gives its Private.
    pub(crate) private_entry: bool,
    /// Its Private DICT's entries, before Subrs.
    pub(crate) private: Vec<Vec<u8>>,
    /// Its local subrs, after its Private DICT, which ends with Subrs where
    /// there are any.
    pub(crate) subrs: Vec<Vec<u8>>,
}

impl FontDict {
    /// A Font DICT giving its Private, a DICT of `private`'s entries, and
    /// `subrs`.
    pub(crate) fn of(private: Vec<Vec<u8>>, subrs: Vec<Vec<u8>>) -> FontDict {
        FontDict {
            entries: Vec::new(),
            private_entry: true,
            private,
            subrs,
        }
    }

    /// The Font DICT, its Private DICT of `private_len` bytes at `private`;
    /// and where each entry begins in it.
    fn dict(&self, private_len: usize, private: usize) -> (Vec<u8>, Vec<usize>) {
        let mut dict = Vec::new();
        let mut entries = Vec::new();
        for entry in &self.entries {
            entries.push(dict.len());
            dict.extend_from_slice(entry);
        }
        if self.private_entry {
            entries.push(dict.len());
            dict.extend(private_entry(private_len, private));
        }
        (dict, entries)
    }
}

/// An FDSelect of format 0 (§19, Table 27): each glyph's Font DICT.
pub(crate) fn fd_select_0(fds: &[u8]) -> Vec<u8> {
    [&[0][..], fds].concat()
}

/// An FDSelect of format 3 (§19, Tables 28 and 29): its ranges, each a first
/// GID and its Font DICT, and its sentinel.
pub(crate) fn fd_select_3(ranges: &[(u16, u8)], sentinel: u16) -> Vec<u8> {
    let count = u16::try_from(ranges.len()).expect("a Card16's ranges");
    let mut out = vec![3];
    out.extend(count.to_be_bytes());
    for &(first, fd) in ranges {
        out.extend(first.to_be_bytes());
        out.push(fd);
    }
    out.extend(sentinel.to_be_bytes());
    out
}

/// A charset of format 0 (§13, Table 17): each glyph's SID or CID from GID
/// 1, `.notdef` left out.
pub(crate) fn charset_0(keys: &[u16]) -> Vec<u8> {
    let mut out = vec![0];
    out.extend(keys.iter().flat_map(|key| key.to_be_bytes()));
    out
}

/// A charset of format 1 (§13, Tables 18 and 19): its ranges, each its first
/// SID or CID and how many follow it.
pub(crate) fn charset_1(ranges: &[(u16, u8)]) -> Vec<u8> {
    let mut out = vec![1];
    for &(first, left) in ranges {
        out.extend(first.to_be_bytes());
        out.push(left);
    }
    out
}

/// A charset of format 2 (§13, Tables 20 and 21): format 1's ranges, each
/// with a Card16 of how many follow it.
pub(crate) fn charset_2(ranges: &[(u16, u16)]) -> Vec<u8> {
    let mut out = vec![2];
    for &(first, left) in ranges {
        out.extend(first.to_be_bytes());
        out.extend(left.to_be_bytes());
    }
    out
}

/// An encoding of format 0 (§12, Table 11): each glyph's code from GID 1,
/// `.notdef` left out.
///
/// # Panics
///
/// Where `codes` are more than a Card8 counts.
pub(crate) fn encoding_0(codes: &[u8]) -> Vec<u8> {
    let count = u8::try_from(codes.len()).expect("a Card8's codes");
    [&[0, count][..], codes].concat()
}

/// An encoding of format 1 (§12, Tables 12 and 13): its ranges, each its
/// first code and how many follow it, coding the glyphs in order from GID 1.
///
/// # Panics
///
/// Where `ranges` are more than a Card8 counts.
pub(crate) fn encoding_1(ranges: &[(u8, u8)]) -> Vec<u8> {
    let count = u8::try_from(ranges.len()).expect("a Card8's ranges");
    let mut out = vec![1, count];
    for &(first, left) in ranges {
        out.extend([first, left]);
    }
    out
}

/// `encoding`, of format 0 or 1, with supplements (§12, Tables 14 and 15):
/// its format byte's high bit set, and after its main table their count and
/// each its code and the SID of the glyph it gives.
///
/// # Panics
///
/// Where `supplements` are more than a Card8 counts.
pub(crate) fn supplemented(encoding: &[u8], supplements: &[(u8, u16)]) -> Vec<u8> {
    let count = u8::try_from(supplements.len()).expect("a Card8's supplements");
    let mut out = encoding.to_vec();
    out[0] |= 0x80;
    out.push(count);
    for &(code, sid) in supplements {
        out.push(code);
        out.extend(sid.to_be_bytes());
    }
    out
}

/// A `Private` entry: its size and offset in Table 3's five-byte form.
fn private_entry(len: usize, at: usize) -> Vec<u8> {
    let offset = |n: usize| int5(i32::try_from(n).unwrap());
    [offset(len), offset(at), op(Operator::Private)].concat()
}

/// A Private DICT of `entries`, then a Subrs entry where there are `subrs`,
/// an offset from its own first byte to the INDEX right after it; and where
/// each entry begins in it.
fn private_dict(entries: &[Vec<u8>], subrs: &[Vec<u8>]) -> (Vec<u8>, Vec<usize>) {
    let mut dict = Vec::new();
    let mut at = Vec::new();
    for entry in entries {
        at.push(dict.len());
        dict.extend_from_slice(entry);
    }
    if !subrs.is_empty() {
        at.push(dict.len());
        let offset = i32::try_from(dict.len() + 6).unwrap();
        dict.extend([int5(offset), op(Operator::Subrs)].concat());
    }
    (dict, at)
}

/// Where the builder put a Top DICT's offsets, for [`Font::top_dict`].
#[derive(Clone, Copy, Default)]
struct Offsets {
    charset: usize,
    encoding: usize,
    charstrings: usize,
    fd_select: usize,
    fd_array: usize,
    private_len: usize,
    private: usize,
}

/// A whole font laid down: its data, its set's parts, and where its Top
/// DICT, CharStrings INDEX, Private DICT and Local Subr INDEX are, and a
/// CIDFont's charset, FDSelect, Font DICT INDEX and Font DICTs.
#[derive(Clone, Debug)]
pub(crate) struct FontAt {
    /// The data, whole.
    pub(crate) data: Vec<u8>,
    /// The set's INDEXes.
    pub(crate) set: SetAt,
    /// The Top DICT's bytes.
    #[cfg(test)]
    pub(crate) top_dict: Vec<u8>,
    /// Where the first font's Top DICT begins.
    #[cfg(test)]
    pub(crate) top: usize,
    /// Where each of its entries begins: the font's, then charset,
    /// CharStrings, FDSelect, FDArray and Private where it gives them.
    #[cfg(test)]
    pub(crate) top_entries: Vec<usize>,
    /// The CharStrings INDEX.
    #[cfg(test)]
    pub(crate) charstrings: IndexAt,
    /// Where the Private DICT begins.
    #[cfg(test)]
    pub(crate) private: usize,
    /// Where each of its entries begins: the font's, then Subrs where it has
    /// local subrs.
    #[cfg(test)]
    pub(crate) private_entries: Vec<usize>,
    /// The Local Subr INDEX, where it has local subrs.
    #[cfg(test)]
    pub(crate) subrs: Option<IndexAt>,
    /// Where its charset begins, where its Top DICT gives one by offset.
    #[cfg(test)]
    pub(crate) charset: Option<usize>,
    /// Where its encoding begins, where its Top DICT gives one by offset.
    #[cfg(test)]
    pub(crate) encoding: Option<usize>,
    /// Where a CIDFont's FDSelect begins.
    #[cfg(test)]
    pub(crate) fd_select: Option<usize>,
    /// A CIDFont's Font DICT INDEX.
    #[cfg(test)]
    pub(crate) fd_array: Option<IndexAt>,
    /// A CIDFont's Font DICTs.
    #[cfg(test)]
    pub(crate) font_dicts: Vec<FontDictAt>,
}

/// A Font DICT laid down: where it, its entries, its Private DICT and its
/// entries, and its Local Subr INDEX are.
#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct FontDictAt {
    /// Where it begins.
    pub(crate) at: usize,
    /// Where each of its entries begins, its Private last where it gives one.
    pub(crate) entries: Vec<usize>,
    /// Where its Private DICT begins.
    pub(crate) private: usize,
    /// Where each of its Private DICT's entries begins.
    pub(crate) private_entries: Vec<usize>,
    /// Its Local Subr INDEX, where it has local subrs.
    pub(crate) subrs: Option<IndexAt>,
}

impl Font {
    /// The default font's name.
    pub(crate) const NAME: &[u8] = b"Fixture-Regular";

    /// The default font's strings: its version, full name and family name,
    /// SIDs 391 to 393.
    pub(crate) const STRINGS: [&[u8]; 3] = [b"001.000", b"Fixture Regular", b"Fixture"];

    /// The CIDFont's strings: its registry and ordering, SIDs 391 and 392,
    /// and its Font DICTs' FontNames, 393 and 394.
    pub(crate) const CID_STRINGS: [&[u8]; 4] = [
        b"Adobe",
        b"Identity",
        b"Fixture-CID-One",
        b"Fixture-CID-Two",
    ];

    /// A CIDFont of four glyphs, CIDs 0 to 3 by a charset of format 0, `ROS`
    /// Adobe-Identity-0 first in its Top DICT and its CIDCount, two Font
    /// DICTs each with its FontName and a Private DICT, the second's with
    /// local subrs, and an FDSelect of format 3 giving glyphs 0 and 1 the
    /// first and 2 and 3 the second.
    pub(crate) fn cid() -> Font {
        let one = FontDict {
            entries: vec![entry(&[393], Operator::FontName)],
            ..FontDict::of(
                vec![
                    entry(&[-15, 15, 500, 15], Operator::BlueValues),
                    entry(&[40], Operator::StdHw),
                    entry(&[500], Operator::DefaultWidthX),
                ],
                Vec::new(),
            )
        };
        let two = FontDict {
            entries: vec![entry(&[394], Operator::FontName)],
            ..FontDict::of(
                vec![
                    entry(&[90], Operator::StdVw),
                    entry(&[1000], Operator::DefaultWidthX),
                    entry(&[200], Operator::NominalWidthX),
                ],
                vec![vec![11], vec![139, 11]],
            )
        };
        Font {
            names: vec![b"Fixture-CID".to_vec()],
            set: Set {
                strings: Font::CID_STRINGS.iter().map(|s| s.to_vec()).collect(),
                ..Set::default()
            },
            top: vec![
                entry(&[391, 392, 0], Operator::Ros),
                entry(&[4], Operator::CidCount),
                entry(&[-50, -200, 1000, 900], Operator::FontBBox),
            ],
            private_entry: false,
            charstrings: vec![vec![14]; 4],
            private: Vec::new(),
            charset: Some(charset_0(&[1, 2, 3])),
            cid: Some(Cid {
                fd_array_entry: true,
                font_dicts: vec![one, two],
                fd_select: Some(fd_select_3(&[(0, 0), (2, 1)], 4)),
            }),
            ..Font::default()
        }
    }

    /// The Top DICT, of each offset at `offsets`, each in Table 3's
    /// five-byte form, so that its length is the same before they're known;
    /// and where each entry begins in it.
    fn top_dict(&self, offsets: Offsets) -> (Vec<u8>, Vec<usize>) {
        let offset = |n: usize| int5(i32::try_from(n).unwrap());
        let mut dict = Vec::new();
        let mut entries = Vec::new();
        let mut put = |bytes: Vec<u8>| {
            entries.push(dict.len());
            dict.extend(bytes);
        };
        for entry in &self.top {
            put(entry.clone());
        }
        if self.charset.is_some() {
            put([offset(offsets.charset), op(Operator::Charset)].concat());
        }
        if self.encoding.is_some() {
            put([offset(offsets.encoding), op(Operator::Encoding)].concat());
        }
        if self.charstrings_entry {
            put([offset(offsets.charstrings), op(Operator::CharStrings)].concat());
        }
        if let Some(cid) = &self.cid {
            if cid.fd_select.is_some() {
                put([offset(offsets.fd_select), op(Operator::FdSelect)].concat());
            }
            if cid.fd_array_entry {
                put([offset(offsets.fd_array), op(Operator::FdArray)].concat());
            }
        }
        if self.private_entry {
            put(private_entry(offsets.private_len, offsets.private));
        }
        (dict, entries)
    }

    /// Lays the font down.
    pub(crate) fn build(&self) -> FontAt {
        let (own_private, private_entries) = private_dict(&self.private, &self.subrs);
        let (blank, _) = self.top_dict(Offsets::default());
        let mut set = Set {
            names: self.names.clone(),
            top_dicts: vec![blank; self.names.len()],
            ..self.set.clone()
        };
        let base = set.build().tail;
        let lay = |tail: &mut Vec<u8>, items: &[Vec<u8>]| {
            let items: Vec<&[u8]> = items.iter().map(Vec::as_slice).collect();
            let largest = 1 + items.iter().map(|item| item.len()).sum::<usize>();
            let off_size = set.off_size.unwrap_or_else(|| least_size(largest));
            index(tail, &items, off_size)
        };
        // The tail, from `base` on: each structure where the one before it
        // ends.
        let mut tail = Vec::new();
        let charstrings = lay(&mut tail, &self.charstrings).moved(base);
        let mut offsets = Offsets {
            charstrings: base,
            private_len: own_private.len(),
            private: base + tail.len(),
            ..Offsets::default()
        };
        tail.extend_from_slice(&own_private);
        let subrs = (!self.subrs.is_empty()).then(|| lay(&mut tail, &self.subrs).moved(base));
        if let Some(charset) = &self.charset {
            offsets.charset = base + tail.len();
            tail.extend_from_slice(charset);
        }
        if let Some(encoding) = &self.encoding {
            offsets.encoding = base + tail.len();
            tail.extend_from_slice(encoding);
        }
        let mut fd_array = None;
        let mut font_dicts = Vec::new();
        if let Some(cid) = &self.cid {
            if let Some(fd_select) = &cid.fd_select {
                offsets.fd_select = base + tail.len();
                tail.extend_from_slice(fd_select);
            }
            // The Font DICT INDEX, whose length is known before its Private
            // DICTs' offsets are, then each Private DICT and its subrs.
            offsets.fd_array = base + tail.len();
            let blanks: Vec<Vec<u8>> = cid.font_dicts.iter().map(|fd| fd.dict(0, 0).0).collect();
            let mut next = offsets.fd_array + lay(&mut Vec::new(), &blanks).end;
            let mut dicts = Vec::new();
            let mut after = Vec::new();
            for fd in &cid.font_dicts {
                let (private, private_entries) = private_dict(&fd.private, &fd.subrs);
                let (dict, entries) = fd.dict(private.len(), next);
                dicts.push(dict);
                after.extend_from_slice(&private);
                let mut subrs = Vec::new();
                let subrs_at = (!fd.subrs.is_empty())
                    .then(|| lay(&mut subrs, &fd.subrs).moved(next + private.len()));
                after.extend_from_slice(&subrs);
                font_dicts.push((next, entries, private_entries, subrs_at));
                next += private.len() + subrs.len();
            }
            fd_array = Some(lay(&mut tail, &dicts).moved(base));
            tail.extend_from_slice(&after);
            assert_eq!(base + tail.len(), next, "a Font DICT's Private moved");
        }
        let (top_dict, top_entries) = self.top_dict(offsets);
        set.top_dicts = vec![top_dict.clone(); self.names.len()];
        set.tail = tail;
        let built = set.build();
        assert_eq!(built.tail, base, "the Top DICT's length moved");
        #[cfg(not(test))]
        let _ = (top_entries, private_entries, subrs, top_dict, charstrings);
        #[cfg(not(test))]
        let _ = (fd_array, font_dicts);
        #[cfg(test)]
        let top = built.top_dicts.objects.first().copied().unwrap_or(0);
        #[cfg(test)]
        let font_dicts = (font_dicts.into_iter().enumerate())
            .map(|(i, (private, entries, private_entries, subrs))| {
                let at = fd_array.as_ref().expect("a CIDFont's").objects[i];
                FontDictAt {
                    at,
                    entries: entries.iter().map(|e| at + e).collect(),
                    private,
                    private_entries: private_entries.iter().map(|e| private + e).collect(),
                    subrs,
                }
            })
            .collect();
        FontAt {
            data: built.data.clone(),
            set: built,
            #[cfg(test)]
            top_entries: top_entries.iter().map(|at| top + at).collect(),
            #[cfg(test)]
            top,
            #[cfg(test)]
            top_dict,
            #[cfg(test)]
            charstrings,
            #[cfg(test)]
            private: offsets.private,
            #[cfg(test)]
            private_entries: (private_entries.iter())
                .map(|at| offsets.private + at)
                .collect(),
            #[cfg(test)]
            subrs,
            #[cfg(test)]
            charset: self.charset.as_ref().map(|_| offsets.charset),
            #[cfg(test)]
            encoding: self.encoding.as_ref().map(|_| offsets.encoding),
            #[cfg(test)]
            fd_select: (self.cid.as_ref())
                .and_then(|cid| cid.fd_select.as_ref())
                .map(|_| offsets.fd_select),
            #[cfg(test)]
            fd_array,
            #[cfg(test)]
            font_dicts,
        }
    }
}

impl Default for Font {
    /// A font of two glyphs, `.notdef` and `space` by the ISOAdobe charset,
    /// each an `endchar`, its Private DICT giving BlueValues, StdHW, StdVW and
    /// defaultWidthX, as Appendix D's does, and no local subrs.
    fn default() -> Font {
        Font {
            names: vec![Font::NAME.to_vec()],
            set: Set {
                strings: Font::STRINGS.iter().map(|s| s.to_vec()).collect(),
                ..Set::default()
            },
            top: vec![
                entry(&[391], Operator::Version),
                entry(&[392], Operator::FullName),
                entry(&[393], Operator::FamilyName),
                entry(&[388], Operator::Weight),
                entry(&[-50, -200, 650, 800], Operator::FontBBox),
            ],
            charstrings_entry: true,
            private_entry: true,
            charstrings: vec![vec![14], vec![14]],
            private: vec![
                entry(&[-15, 15, 500, 15], Operator::BlueValues),
                entry(&[40], Operator::StdHw),
                entry(&[90], Operator::StdVw),
                entry(&[300], Operator::DefaultWidthX),
            ],
            subrs: Vec::new(),
            charset: None,
            encoding: None,
            cid: None,
        }
    }
}

/// Asserts that `text`, a value's `Debug` or `Display`, holds no byte of
/// `marker`'s: neither the marker as text, nor its bytes as `Debug` prints a
/// slice of them.
#[cfg(test)]
pub(crate) fn assert_holds_no(text: &str, marker: &[u8]) {
    use alloc::format;
    let as_text = core::str::from_utf8(marker).unwrap();
    let as_list = format!("{marker:?}");
    let as_list = as_list.trim_start_matches('[').trim_end_matches(']');
    assert!(!text.contains(as_text), "{text}");
    assert!(!text.contains(as_list), "{text}");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Table 4's examples, as the builder writes them in the shortest form.
    #[test]
    fn integers_are_written_in_the_shortest_of_table_3s_forms() {
        assert_eq!(int(0), [0x8b]);
        assert_eq!(int(100), [0xef]);
        assert_eq!(int(-100), [0x27]);
        assert_eq!(int(1000), [0xfa, 0x7c]);
        assert_eq!(int(-1000), [0xfe, 0x7c]);
        assert_eq!(int(10000), [0x1c, 0x27, 0x10]);
        assert_eq!(int(-10000), [0x1c, 0xd8, 0xf0]);
        assert_eq!(int(100000), [0x1d, 0x00, 0x01, 0x86, 0xa0]);
        assert_eq!(int(-100000), [0x1d, 0xff, 0xfe, 0x79, 0x60]);
        assert_eq!(int5(94), [29, 0, 0, 0, 94]);
    }

    /// Table 5's two examples, as the builder writes them.
    #[test]
    fn reals_are_written_in_table_5s_nibbles() {
        assert_eq!(real("-2.25"), [0x1e, 0xe2, 0xa2, 0x5f]);
        assert_eq!(
            real("0.140541E-3"),
            [0x1e, 0x0a, 0x14, 0x05, 0x41, 0xc3, 0xff]
        );
        assert_eq!(real("1E5"), [0x1e, 0x1b, 0x5f]);
        let decimal = Decimal::new(false, 39625, -6);
        assert_eq!(Operand::Real(decimal).bytes(), real("0.039625"));
        assert_eq!(Operand::Long(1).bytes(), [29, 0, 0, 0, 1]);
        assert_eq!(Operand::Int(1).bytes(), [140]);
    }

    /// A font with local subrs: its Private DICT ends with Subrs, whose
    /// offset, from the DICT's first byte, is the INDEX right after it.
    #[test]
    fn local_subrs_follow_the_private_dict() {
        let font = Font {
            subrs: vec![vec![11], vec![139, 11]],
            ..Font::default()
        }
        .build();
        let subrs = font.subrs.clone().unwrap();
        let subrs_entry = *font.private_entries.last().unwrap();
        assert_eq!(font.data[subrs_entry + 5], 19);
        assert_eq!(subrs.start, subrs_entry + 6);
        assert_eq!(
            font.data[subrs_entry..subrs_entry + 5],
            int5((subrs.start - font.private) as i32)
        );
        assert_eq!(subrs.end, font.data.len());
    }

    #[test]
    fn operators_are_one_byte_or_the_escape_and_one() {
        assert_eq!(op(Operator::CharStrings), [17]);
        assert_eq!(op(Operator::BlueScale), [12, 9]);
        assert_eq!(entry(&[1, 2], Operator::Private), [140, 141, 18]);
    }

    #[test]
    fn an_index_is_laid_down_as_table_7_has_it() {
        let mut data = vec![9];
        let at = index(&mut data, &[b"ab", b"", b"c"], 2);
        assert_eq!(data, [9, 0, 3, 2, 0, 1, 0, 3, 0, 3, 0, 4, b'a', b'b', b'c']);
        assert_eq!(at.start, 1);
        assert_eq!(at.offset_size, 3);
        assert_eq!(at.offsets, [4, 6, 8, 10]);
        assert_eq!(at.objects, [12, 14, 14]);
        assert_eq!(at.end, 15);
        let mut data = Vec::new();
        let empty = index(&mut data, &[], 3);
        assert_eq!(data, [0, 0]);
        assert_eq!((empty.start, empty.end, empty.offsets.len()), (0, 2, 0));
    }

    /// The default font is Appendix D's layout: each structure where the one
    /// before it ends, and the Top DICT's offsets the CharStrings INDEX's and
    /// the Private DICT's.
    #[test]
    fn the_default_font_is_laid_out_as_appendix_d() {
        let font = Font::default().build();
        let set = &font.set;
        assert_eq!(&font.data[..4], [1, 0, 4, 1]);
        assert_eq!(set.names.start, 4);
        assert_eq!(set.top_dicts.start, set.names.end);
        assert_eq!(set.strings.start, set.top_dicts.end);
        assert_eq!(set.global_subrs.start, set.strings.end);
        assert_eq!(font.charstrings.start, set.global_subrs.end);
        assert_eq!(font.private, font.charstrings.end);
        let private_len: usize = Font::default().private.iter().map(Vec::len).sum();
        assert_eq!(font.data.len(), font.private + private_len);
        assert_eq!(font.top, set.top_dicts.objects[0]);
        assert_eq!(font.top_entries.len(), 7);
        assert_eq!(font.private_entries.len(), 4);
        assert_eq!(font.subrs, None);
        let charstrings = int5(font.charstrings.start as i32);
        let at = font
            .top_dict
            .windows(6)
            .position(|w| w[..5] == charstrings[..] && w[5] == 17);
        assert!(at.is_some(), "the CharStrings operator's offset");
        assert_eq!(font.data[font.charstrings.objects[1]], 14);
    }
}
