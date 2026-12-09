//! A builder of CFF data for the tests and the fuzz bodies' seeds, laying the
//! format's structures down as Technical Note #5176 has them, each builder
//! giving back where it put what, so that a test finds a fault's place from
//! the builder and never types an offset.
//!
//! It's the tests' own, written for them: what it lays down is what the
//! reader is held to read, and fontTools reads its fonts too, by the seeds
//! they're written as.

use alloc::vec;
use alloc::vec::Vec;

use crate::dict::Operator;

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
    #[cfg(test)]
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

/// A whole name-keyed font in Appendix D's layout, with names of the tests'
/// own: a set of it (one font, or several of one Top DICT), then its
/// CharStrings INDEX and its Private DICT. Its Top DICT names its version,
/// full name, family name and weight by SID, gives its FontBBox, and has no
/// charset or Encoding operator, so takes the ISOAdobe charset and the
/// Standard Encoding by default (Table 9).
#[derive(Clone, Debug)]
pub(crate) struct Font {
    /// Its names, the set's Name INDEX: one font a name, each of the one Top
    /// DICT.
    pub(crate) names: Vec<Vec<u8>>,
    /// The set around it: its strings and global subrs, header, offSizes. Its
    /// names, Top DICTs and tail are the font's.
    pub(crate) set: Set,
    /// Its glyphs' charstrings, `.notdef` first (§14).
    pub(crate) charstrings: Vec<Vec<u8>>,
    /// Its Private DICT's bytes.
    pub(crate) private: Vec<u8>,
}

/// A whole font laid down: its data, its set's parts, its Top DICT, and where
/// its CharStrings INDEX and its Private DICT are.
#[derive(Clone, Debug)]
pub(crate) struct FontAt {
    /// The data, whole.
    pub(crate) data: Vec<u8>,
    /// The set's INDEXes.
    pub(crate) set: SetAt,
    /// The Top DICT's bytes.
    #[cfg(test)]
    pub(crate) top_dict: Vec<u8>,
    /// The CharStrings INDEX.
    #[cfg(test)]
    pub(crate) charstrings: IndexAt,
    /// Where the Private DICT begins.
    #[cfg(test)]
    pub(crate) private: usize,
}

impl Font {
    /// The default font's name.
    pub(crate) const NAME: &[u8] = b"Fixture-Regular";

    /// The default font's strings: its version, full name and family name,
    /// SIDs 391 to 393.
    pub(crate) const STRINGS: [&[u8]; 3] = [b"001.000", b"Fixture Regular", b"Fixture"];

    /// The Top DICT, its CharStrings at `charstrings` and its Private DICT of
    /// `private_len` bytes at `private`: each offset in Table 3's five-byte
    /// form, so that its length is the same before they're known.
    fn top_dict(charstrings: usize, private_len: usize, private: usize) -> Vec<u8> {
        let offset = |n: usize| int5(i32::try_from(n).unwrap());
        [
            entry(&[391], Operator::Version),
            entry(&[392], Operator::FullName),
            entry(&[393], Operator::FamilyName),
            entry(&[388], Operator::Weight),
            entry(&[-50, -200, 650, 800], Operator::FontBBox),
            offset(charstrings),
            op(Operator::CharStrings),
            offset(private_len),
            offset(private),
            op(Operator::Private),
        ]
        .concat()
    }

    /// Lays the font down.
    pub(crate) fn build(&self) -> FontAt {
        let mut set = Set {
            names: self.names.clone(),
            top_dicts: vec![Font::top_dict(0, 0, 0); self.names.len()],
            ..self.set.clone()
        };
        let charstrings_at = set.build().tail;
        let mut tail = Vec::new();
        let items: Vec<&[u8]> = self.charstrings.iter().map(Vec::as_slice).collect();
        let largest = 1 + items.iter().map(|item| item.len()).sum::<usize>();
        let off_size = set.off_size.unwrap_or_else(|| least_size(largest));
        let charstrings = index(&mut tail, &items, off_size);
        let private = charstrings_at + charstrings.end;
        tail.extend_from_slice(&self.private);
        let top_dict = Font::top_dict(charstrings_at, self.private.len(), private);
        set.top_dicts = vec![top_dict.clone(); self.names.len()];
        set.tail = tail;
        let built = set.build();
        assert_eq!(built.tail, charstrings_at, "the Top DICT's length moved");
        FontAt {
            data: built.data.clone(),
            set: built,
            #[cfg(test)]
            top_dict,
            #[cfg(test)]
            charstrings: charstrings.moved(charstrings_at),
            #[cfg(test)]
            private,
        }
    }
}

impl Default for Font {
    /// A font of two glyphs, `.notdef` and `space` by the ISOAdobe charset,
    /// each an `endchar`, its Private DICT giving BlueValues, StdHW, StdVW and
    /// defaultWidthX, as Appendix D's does.
    fn default() -> Font {
        Font {
            names: vec![Font::NAME.to_vec()],
            set: Set {
                strings: Font::STRINGS.iter().map(|s| s.to_vec()).collect(),
                ..Set::default()
            },
            charstrings: vec![vec![14], vec![14]],
            private: [
                entry(&[-15, 15, 500, 15], Operator::BlueValues),
                entry(&[40], Operator::StdHw),
                entry(&[90], Operator::StdVw),
                entry(&[300], Operator::DefaultWidthX),
            ]
            .concat(),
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
        assert_eq!(
            font.data.len(),
            font.private + Font::default().private.len()
        );
        let charstrings = int5(font.charstrings.start as i32);
        let at = font
            .top_dict
            .windows(6)
            .position(|w| w[..5] == charstrings[..] && w[5] == 17);
        assert!(at.is_some(), "the CharStrings operator's offset");
        assert_eq!(font.data[font.charstrings.objects[1]], 14);
    }
}
