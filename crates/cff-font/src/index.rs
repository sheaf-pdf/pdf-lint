//! The INDEX (Technical Note #5176, §5, Table 7): an array of objects of any
//! length, read as a view of the data, its offsets checked once, at the read.

use core::fmt;
use core::iter::FusedIterator;

use crate::error::{Error, Malformed};
use crate::fault::{Place, Structure};
use crate::limits::Budget;

/// An INDEX (§5, Table 7): a count of objects, the size of its offsets, the
/// offsets, and the objects' bytes, which the offsets divide. It's a view of
/// the data, holding nothing of its own, read by the call that reads the
/// structure it's part of ([`FontSet::read`](crate::FontSet::read)).
///
/// Every offset was read once, at the read, and held to the format there: the
/// first is 1 (the offsets count from the byte before the objects), none is
/// less than the one before it, and the last reaches no further than the data.
/// So a lookup can't fail on the data: [`Index::get`] gives each object's
/// bytes, and `None` only for an object the INDEX hasn't.
///
/// Its `Debug` gives where it is and its counts, never the data's bytes.
#[derive(Clone, Copy)]
pub struct Index<'a> {
    /// The data the INDEX is in, the whole of it.
    data: &'a [u8],
    /// The structure the INDEX is.
    structure: Structure,
    /// Where its count is.
    start: usize,
    /// Its count.
    count: u16,
    /// Its offSize, 1 to 4; 0 for an empty INDEX, which has none.
    off_size: u8,
    /// The byte before the objects' bytes, from which the offsets count.
    base: usize,
    /// One past its last byte.
    end: usize,
}

/// Where an INDEX is, without the data it's in: what an [`Index`] keeps of
/// its read but the bytes, for a handle that's given the data again at each
/// call ([`Outlines`](crate::Outlines)). [`IndexPlace::over`] makes the
/// [`Index`] of it over data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IndexPlace {
    /// The structure the INDEX is.
    structure: Structure,
    /// Where its count is.
    start: usize,
    /// Its count.
    count: u16,
    /// Its offSize, 1 to 4; 0 for an empty INDEX, which has none.
    off_size: u8,
    /// The byte before the objects' bytes, from which the offsets count.
    base: usize,
    /// One past its last byte.
    end: usize,
}

impl IndexPlace {
    /// How many objects the INDEX holds, its count.
    pub(crate) const fn len(self) -> usize {
        self.count as usize
    }

    /// The INDEX there in `data`: the one it was taken from
    /// ([`Index::place`]) where `data` is the data that was read. Over
    /// other bytes nothing was held to the format, so each lookup reads its
    /// offsets as it finds them, checked: [`Index::get`] gives `None` for
    /// an object whose offsets are out of order or reach past the data, and
    /// never bytes outside it; [`Index::offset`] says where an offset
    /// reaches, wherever that is, so a caller takes it only beside the
    /// object's bytes.
    pub(crate) const fn over(self, data: &[u8]) -> Index<'_> {
        Index {
            data,
            structure: self.structure,
            start: self.start,
            count: self.count,
            off_size: self.off_size,
            base: self.base,
            end: self.end,
        }
    }
}

impl<'a> Index<'a> {
    /// Where it is, without its data ([`IndexPlace`]).
    pub(crate) const fn place(&self) -> IndexPlace {
        IndexPlace {
            structure: self.structure,
            start: self.start,
            count: self.count,
            off_size: self.off_size,
            base: self.base,
            end: self.end,
        }
    }

    /// The data it's in, the whole of it.
    pub(crate) const fn data(&self) -> &'a [u8] {
        self.data
    }

    /// Where object `i`'s first offset is written, of the two it lies
    /// between, as an offset from the data's first byte: for an `i` below
    /// its count, inside the data it was read from.
    pub(crate) const fn entry(&self, i: usize) -> usize {
        self.start + 3 + i * self.off_size as usize
    }

    /// Reads the INDEX at `at` in `data`, the structure `structure`, charging
    /// `budget` a unit of work for each of its offsets, its count and one
    /// more, before they're read (one for an empty INDEX).
    ///
    /// The errors are placed in `structure`: [`Error::Truncated`] where the
    /// data ends before its count, its offSize, its offsets or an object;
    /// [`Error::Malformed`] where its offSize is outside 1 to 4
    /// ([`Malformed::OffsetSize`]), its first offset isn't 1
    /// ([`Malformed::FirstOffset`]) or an offset is less than the one before
    /// it ([`Malformed::Offsets`]); and [`Error::Exhausted`] where the budget
    /// refuses the offsets' work.
    pub(crate) fn read(
        data: &'a [u8],
        at: usize,
        structure: Structure,
        budget: &mut Budget,
    ) -> Result<Index<'a>, Error> {
        let truncated = |offset| Error::Truncated {
            place: Place::new(structure, offset),
        };
        let malformed = |offset, why| Error::Malformed {
            place: Place::new(structure, offset),
            why,
        };
        let count = match bytes(data, at, 2) {
            Some(&[high, low]) => u16::from_be_bytes([high, low]),
            _ => return Err(truncated(at)),
        };
        budget.charge_work(u64::from(count) + 1)?;
        if count == 0 {
            // An empty INDEX is its count alone (§5).
            return Ok(Index {
                data,
                structure,
                start: at,
                count,
                off_size: 0,
                base: at + 2,
                end: at + 2,
            });
        }
        // The count's two bytes are in the data, so `at + 2` is too.
        let off_size_at = at + 2;
        let off_size = match data.get(off_size_at) {
            Some(&size) => size,
            None => return Err(truncated(off_size_at)),
        };
        if !(1..=4).contains(&off_size) {
            return Err(malformed(off_size_at, Malformed::OffsetSize(off_size)));
        }
        let size = usize::from(off_size);
        // The offSize's byte is in the data, so `at + 3`, where the offsets
        // begin, is no further than its end; and the offsets are 65,536 of 4
        // bytes at the most, so their length can't overflow.
        let offsets_at = at + 3;
        let offsets = (usize::from(count) + 1) * size;
        let Some(objects_at) = offsets_at
            .checked_add(offsets)
            .filter(|&end| end <= data.len())
        else {
            // The first offset the data ends inside, or before.
            let whole = (data.len() - offsets_at) / size;
            return Err(truncated(offsets_at + whole * size));
        };
        // At least two offsets precede the objects, so this is at least 4.
        let base = objects_at - 1;

        // Each offset, read once, in order: the first 1, the rest never less
        // than the one before, and the first object the data ends inside noted
        // where it's found, so that a later offset less than the one before
        // it is said first.
        let mut previous = 0;
        let mut cut = None;
        for i in 0..=usize::from(count) {
            let place = offsets_at + i * size;
            let Some(offset) = read_offset(data, place, off_size) else {
                return Err(truncated(place));
            };
            if i == 0 {
                if offset != 1 {
                    return Err(malformed(place, Malformed::FirstOffset(offset)));
                }
            } else if offset < previous {
                return Err(malformed(place, Malformed::Offsets));
            } else if cut.is_none() && reach(base, offset).is_none_or(|end| end > data.len()) {
                // Object i - 1 begins at the previous offset, which the
                // data reaches.
                cut = Some(base + to_usize(previous));
            }
            previous = offset;
        }
        if let Some(object) = cut {
            return Err(truncated(object));
        }
        // The last offset reaches no further than the data's end.
        let end = base + to_usize(previous);
        Ok(Index {
            data,
            structure,
            start: at,
            count,
            off_size,
            base,
            end,
        })
    }

    /// How many objects it holds, its count.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count as usize
    }

    /// Whether it holds no object: an empty INDEX, two bytes long (§5).
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Object `i`'s bytes, `None` for an `i` past the last.
    #[must_use]
    #[inline]
    pub fn get(&self, i: usize) -> Option<&'a [u8]> {
        if i >= self.len() {
            return None;
        }
        self.data.get(self.bound(i)?..self.bound(i + 1)?)
    }

    /// Where object `i` begins, as an offset from the data's first byte (the
    /// INDEX's own offsets count from the byte before its objects); `None`
    /// for an `i` past the last.
    #[must_use]
    #[inline]
    pub fn offset(&self, i: usize) -> Option<usize> {
        if i >= self.len() {
            return None;
        }
        self.bound(i)
    }

    /// Object `i`'s bytes and where it begins: [`Index::get`]'s and
    /// [`Index::offset`]'s, its two offsets, which lie together, read at
    /// once.
    #[inline]
    pub(crate) fn object(&self, i: usize) -> Option<(&'a [u8], usize)> {
        if i >= self.len() {
            return None;
        }
        let size = usize::from(self.off_size);
        // Two offsets of 1 to 4 bytes (§5), each size's pair read at once.
        let (begins, ends) = match *bytes(self.data, self.entry(i), 2 * size)? {
            [a, b] => (u32::from(a), u32::from(b)),
            [a, b, c, d] => (
                u32::from_be_bytes([0, 0, a, b]),
                u32::from_be_bytes([0, 0, c, d]),
            ),
            [a, b, c, d, e, f] => (
                u32::from_be_bytes([0, a, b, c]),
                u32::from_be_bytes([0, d, e, f]),
            ),
            [a, b, c, d, e, f, g, h] => (
                u32::from_be_bytes([a, b, c, d]),
                u32::from_be_bytes([e, f, g, h]),
            ),
            ref pair => {
                let (begins, ends) = pair.split_at_checked(size)?;
                (offset(begins), offset(ends))
            }
        };
        let begins = reach(self.base, begins)?;
        Some((self.data.get(begins..reach(self.base, ends)?)?, begins))
    }

    /// Where its offset `k` reaches, from the data's first byte: object `k`'s
    /// beginning, or for `k` its count, the last object's end. Read from the
    /// offsets the read checked, so `None` only for a `k` past them; over
    /// other bytes than were read ([`IndexPlace::over`]), read as they're
    /// found, wherever that reaches, which its callers check.
    #[inline]
    fn bound(&self, k: usize) -> Option<usize> {
        reach(
            self.base,
            read_offset(self.data, self.entry(k), self.off_size)?,
        )
    }

    /// Where it begins, its count's first byte, as an offset from the data's
    /// first byte.
    #[must_use]
    pub const fn start(&self) -> usize {
        self.start
    }

    /// One past its last byte, as an offset from the data's first byte: where
    /// the structure after it begins, if one does (§5, Note 2).
    #[must_use]
    pub const fn end(&self) -> usize {
        self.end
    }

    /// The size of its offsets, 1 to 4 bytes; 0 for an empty INDEX, which has
    /// none.
    #[must_use]
    pub const fn offset_size(&self) -> u8 {
        self.off_size
    }

    /// Its bytes, whole, its count's first to its last object's last: what
    /// the tests hold a copied INDEX to.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> &'a [u8] {
        self.data.get(self.start..self.end).unwrap_or_default()
    }

    /// Its objects' bytes, in order.
    pub fn iter(
        &self,
    ) -> impl ExactSizeIterator<Item = &'a [u8]> + FusedIterator + Clone + use<'a> {
        let index = *self;
        (0..self.len()).map(move |i| index.get(i).unwrap_or_default())
    }
}

/// Where it is, its count and the size of its offsets, never the data's
/// bytes.
impl fmt::Debug for Index<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Index")
            .field("structure", &self.structure)
            .field("start", &self.start)
            .field("end", &self.end)
            .field("count", &self.count)
            .field("offset_size", &self.off_size)
            .finish()
    }
}

/// The `n` bytes at `at` in `data`, if the data holds them.
#[inline]
fn bytes(data: &[u8], at: usize, n: usize) -> Option<&[u8]> {
    data.get(at..at.checked_add(n)?)
}

/// The offset of `size` bytes, big-endian, at `at` in `data`, if the data
/// holds them.
#[inline]
fn read_offset(data: &[u8], at: usize, size: u8) -> Option<u32> {
    Some(offset(bytes(data, at, usize::from(size))?))
}

/// The offset `bytes` are, big-endian.
#[inline]
fn offset(bytes: &[u8]) -> u32 {
    // An INDEX's offsets are 1 to 4 bytes (§5), each size read at once.
    match *bytes {
        [a] => u32::from(a),
        [a, b] => u32::from_be_bytes([0, 0, a, b]),
        [a, b, c] => u32::from_be_bytes([0, a, b, c]),
        [a, b, c, d] => u32::from_be_bytes([a, b, c, d]),
        ref bytes => bytes
            .iter()
            .fold(0, |offset, &byte| offset << 8 | u32::from(byte)),
    }
}

/// Where `offset` reaches from `base`: `None` where the sum passes a `usize`,
/// which a 32-bit target's can.
#[inline]
fn reach(base: usize, offset: u32) -> Option<usize> {
    base.checked_add(to_usize(offset))
}

/// An offset as a `usize`, which the crate holds to 32 bits at the least.
#[inline]
const fn to_usize(offset: u32) -> usize {
    offset as usize
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::fixture;

    /// Reads `data`'s INDEX at `at` as the Global Subr INDEX, under the default
    /// limits, saying the work it took.
    fn read(data: &[u8], at: usize) -> (Result<Index<'_>, Error>, u64) {
        let mut budget = Budget::default();
        let read = Index::read(data, at, Structure::GlobalSubrIndex, &mut budget);
        assert_eq!(budget.working_used(), 0, "an INDEX holds no memory");
        (read, budget.work_used())
    }

    fn place(offset: usize) -> Place {
        Place::new(Structure::GlobalSubrIndex, offset)
    }

    const ITEMS: [&[u8]; 4] = [b"one", b"", b"three", b"\x00\xff"];

    #[test]
    fn an_index_of_each_offset_size_gives_its_objects_back() {
        for off_size in 1..=4 {
            let mut data = vec![0xEE; 5];
            let at = fixture::index(&mut data, &ITEMS, off_size);
            data.extend(b"after");
            let (index, work) = read(&data, at.start);
            let index = index.unwrap();
            assert_eq!(work, 5, "count + 1 offsets");
            assert_eq!(index.len(), 4);
            assert!(!index.is_empty());
            assert_eq!(index.offset_size(), off_size);
            assert_eq!((index.start(), index.end()), (at.start, at.end));
            for (i, item) in ITEMS.iter().enumerate() {
                assert_eq!(index.get(i), Some(*item), "offSize {off_size}");
                assert_eq!(index.offset(i), Some(at.objects[i]));
                assert_eq!(index.object(i), Some((*item, at.objects[i])));
            }
            assert_eq!(index.get(4), None);
            assert_eq!(index.offset(4), None);
            assert_eq!(index.object(4), None);
            assert_eq!(index.get(usize::MAX), None);
            assert_eq!(index.offset(usize::MAX), None);
            assert_eq!(index.object(usize::MAX), None);
            assert_eq!(index.iter().len(), 4);
            assert!(index.iter().eq(ITEMS.iter().copied()));
        }
    }

    /// An object's bytes and its beginning read at once are what
    /// [`Index::get`] and [`Index::offset`] read apart, over bytes nothing
    /// was held to as over the data read: an INDEX of each offset size
    /// over its data cut at each length, and with each of its bytes
    /// changed, each way.
    #[test]
    fn an_object_read_at_once_is_its_bytes_and_its_offset() {
        let mut held = [0_usize; 2];
        for off_size in 1..=4 {
            let mut data = vec![0xEE; 5];
            let at = fixture::index(&mut data, &ITEMS, off_size);
            data.extend(b"after");
            let place = read(&data, at.start).0.unwrap().place();
            let cuts = (0..=data.len()).map(|cut| data[..cut].to_vec());
            let changed = (at.start..at.end).flat_map(|byte| {
                let mut other = data.clone();
                [0x01, 0x80, 0xFF].map(|bits| {
                    other[byte] = data[byte] ^ bits;
                    other.clone()
                })
            });
            for other in cuts.chain(changed) {
                let index = place.over(&other);
                for i in 0..=ITEMS.len() {
                    let apart = index.get(i).map(|bytes| (bytes, index.offset(i).unwrap()));
                    assert_eq!(index.object(i), apart, "offSize {off_size}, object {i}");
                    held[usize::from(apart.is_some())] += 1;
                }
            }
        }
        assert!(held[0] > 500 && held[1] > 500, "{held:?}");
    }

    #[test]
    fn an_empty_index_is_its_count_alone() {
        let mut data = vec![1, 2, 3];
        let at = fixture::index(&mut data, &[] as &[&[u8]], 1);
        data.extend(b"next");
        assert_eq!(at.end - at.start, 2);
        let (index, work) = read(&data, at.start);
        let index = index.unwrap();
        assert_eq!(work, 1);
        assert!(index.is_empty());
        assert_eq!(index.len(), 0);
        assert_eq!(index.offset_size(), 0);
        assert_eq!((index.start(), index.end()), (3, 5));
        assert_eq!(index.get(0), None);
        assert_eq!(index.offset(0), None);
        assert_eq!(index.iter().next(), None);
    }

    #[test]
    fn the_last_object_may_end_where_the_data_does_and_not_one_past() {
        let mut data = Vec::new();
        let at = fixture::index(&mut data, &ITEMS, 1);
        assert_eq!(at.end, data.len());
        let index = read(&data, 0).0.unwrap();
        assert_eq!(index.end(), data.len());
        assert_eq!(index.get(3), Some(&b"\x00\xff"[..]));

        // One byte short: the data ends inside the last object.
        data.pop();
        assert_eq!(
            read(&data, 0).0.unwrap_err(),
            Error::Truncated {
                place: place(at.objects[3])
            }
        );
    }

    #[test]
    fn the_data_ending_inside_an_index_is_placed_at_what_it_ends_inside() {
        let mut whole = Vec::new();
        let at = fixture::index(&mut whole, &ITEMS, 2);
        let cut = |len: usize| read(&whole[..len], 0).0.unwrap_err();
        let truncated = |offset| Error::Truncated {
            place: place(offset),
        };
        // No count, or half of one.
        assert_eq!(cut(0), truncated(at.start));
        assert_eq!(cut(1), truncated(at.start));
        // A count, and no offSize.
        assert_eq!(cut(2), truncated(at.offset_size));
        // The offsets: the first the data ends inside, or before.
        assert_eq!(cut(3), truncated(at.offsets[0]));
        assert_eq!(cut(4), truncated(at.offsets[0]));
        assert_eq!(cut(at.offsets[4] + 1), truncated(at.offsets[4]));
        // Every offset, and the objects cut: the first object the data ends
        // inside, the empty one before it reached.
        assert_eq!(cut(at.objects[0]), truncated(at.objects[0]));
        assert_eq!(cut(at.objects[2] + 1), truncated(at.objects[2]));
        // A read from past the data's end.
        assert_eq!(
            read(&whole, whole.len() + 7).0.unwrap_err(),
            truncated(whole.len() + 7)
        );
        assert_eq!(
            read(&whole, usize::MAX).0.unwrap_err(),
            truncated(usize::MAX)
        );
    }

    #[test]
    fn an_offset_size_outside_1_to_4_is_malformed() {
        for off_size in [0, 5, 0xFF] {
            let mut data = Vec::new();
            let at = fixture::index(&mut data, &ITEMS, 1);
            data[at.offset_size] = off_size;
            assert_eq!(
                read(&data, 0).0.unwrap_err(),
                Error::Malformed {
                    place: place(at.offset_size),
                    why: Malformed::OffsetSize(off_size)
                }
            );
        }
    }

    /// Table 7's first offset is always 1: 0 and 2 are malformed, each at the
    /// first offset, in an offset of 3 bytes too.
    #[test]
    fn the_first_offset_is_1() {
        for (off_size, first) in [(1, 0), (1, 2), (3, 0x01_00_01)] {
            let mut data = Vec::new();
            let at = fixture::index(&mut data, &ITEMS, off_size);
            fixture::set_offset(&mut data, &at, 0, first);
            assert_eq!(
                read(&data, 0).0.unwrap_err(),
                Error::Malformed {
                    place: place(at.offsets[0]),
                    why: Malformed::FirstOffset(first)
                }
            );
        }
    }

    #[test]
    fn an_offset_less_than_the_one_before_is_malformed_where_it_is() {
        let mut data = Vec::new();
        let at = fixture::index(&mut data, &ITEMS, 2);
        // Offsets 1 4 4 9 11: the third made 3.
        fixture::set_offset(&mut data, &at, 3, 3);
        assert_eq!(
            read(&data, 0).0.unwrap_err(),
            Error::Malformed {
                place: place(at.offsets[3]),
                why: Malformed::Offsets
            }
        );
        // An offset equal to the one before is an empty object, and fine.
        let mut data = Vec::new();
        let at = fixture::index(&mut data, &ITEMS, 2);
        fixture::set_offset(&mut data, &at, 2, 4);
        assert!(read(&data, 0).0.is_ok());
    }

    /// An offset less than the one before is said before the data ending
    /// inside an earlier object: it's the more basic fault, and found by the
    /// same pass.
    #[test]
    fn a_decreasing_offset_is_said_before_an_object_past_the_end() {
        let mut data = Vec::new();
        let at = fixture::index(&mut data, &ITEMS, 1);
        fixture::set_offset(&mut data, &at, 1, 200);
        fixture::set_offset(&mut data, &at, 2, 199);
        assert_eq!(
            read(&data, 0).0.unwrap_err(),
            Error::Malformed {
                place: place(at.offsets[2]),
                why: Malformed::Offsets
            }
        );
    }

    /// An offset past what a sum with the base can hold, on a 32-bit target,
    /// or past the data, is the data ending inside the object.
    #[test]
    fn an_offset_of_the_largest_u32_is_past_the_data() {
        let mut data = Vec::new();
        let at = fixture::index(&mut data, &ITEMS, 4);
        fixture::set_offset(&mut data, &at, 4, u32::MAX);
        assert_eq!(
            read(&data, 0).0.unwrap_err(),
            Error::Truncated {
                place: place(at.objects[3])
            }
        );
    }

    #[test]
    fn the_work_is_the_count_and_one_charged_before_the_offsets_are_read() {
        let mut data = Vec::new();
        let at = fixture::index(&mut data, &ITEMS, 1);
        let reads = |work| {
            let mut budget = Budget::new(crate::Limits::DEFAULT.with_work(work));
            let read = Index::read(&data, at.start, Structure::NameIndex, &mut budget);
            (read.map(|index| index.len()), budget.work_used())
        };
        assert_eq!(reads(5), (Ok(4), 5));
        assert_eq!(
            reads(4),
            (
                Err(Error::Exhausted(crate::Exhausted::Work {
                    used: 0,
                    requested: 5,
                    limit: 4
                })),
                0
            )
        );
        // The largest count: 65,536 units, charged before its offSize is read.
        let mut budget = Budget::default();
        let read = Index::read(&[0xFF, 0xFF], 0, Structure::NameIndex, &mut budget);
        assert_eq!(
            read.unwrap_err(),
            Error::Truncated {
                place: Place::new(Structure::NameIndex, 2)
            }
        );
        assert_eq!(budget.work_used(), 65_536);
    }

    #[test]
    fn its_debug_says_where_it_is_and_never_a_byte_of_it() {
        let mut data = Vec::new();
        let marker: &[u8] = b"Qz7Marker";
        fixture::index(&mut data, &[marker, marker], 1);
        let index = read(&data, 0).0.unwrap();
        for text in [format!("{index:?}"), format!("{index:#?}")] {
            fixture::assert_holds_no(&text, marker);
            assert!(text.contains("GlobalSubrIndex"), "{text}");
        }
        assert_eq!(
            format!("{index:?}"),
            "Index { structure: GlobalSubrIndex, start: 0, end: 24, count: 2, offset_size: 1 }"
        );
    }
}
