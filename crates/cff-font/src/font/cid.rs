//! A CIDFont's own structures (Technical Note #5176, §§18, 19): its Font
//! DICTs, each with its Private DICT and Local Subrs, and its FDSelect, which
//! gives each glyph the Font DICT it takes.

use alloc::vec::Vec;
use core::fmt;
use core::mem::size_of;
use core::ops::Range;

use super::{Private, Subrs, local_subrs, offset_in, offset_operand, private_in, private_range};
use crate::dict::{Context, Dict, Kind, Operator};
use crate::error::{Error, Malformed};
use crate::fault::{Fault, Place, Sink, Structure};
use crate::index::Index;
use crate::limits::{Budget, FONT_DICTS};
use crate::reading::Reading;

/// A CIDFont's Font DICTs, and the Font DICT each glyph takes.
pub(super) struct Cid<'a> {
    /// Its Font DICTs: its Font DICT INDEX's, the first [`FONT_DICTS`].
    font_dicts: Vec<FontDict<'a>>,
    /// Each glyph's Font DICT, by GID, one byte a glyph; empty where every
    /// glyph takes the first, a CIDFont of one Font DICT without FDSelect.
    fds: Vec<u8>,
    /// The working memory it holds: its two tables, and its DICTs' kept
    /// operands.
    held: usize,
}

/// The working memory a Font DICT takes in a CIDFont's table of them, its
/// DICTs' operands aside: what the fuzz bodies hold a font's to.
#[cfg(any(test, cff_font_fuzzing))]
pub(crate) const FONT_DICT_BYTES: usize = size_of::<FontDict<'static>>();

/// A Font DICT (§18), and the Private DICT it gives.
#[derive(Debug)]
struct FontDict<'a> {
    /// The Font DICT.
    dict: Dict<'a>,
    /// Where its Private DICT is in the data; `None` where it gives none.
    range: Option<Range<usize>>,
    /// Its Private DICT and Local Subrs.
    private: Held<'a>,
}

/// A Font DICT's Private DICT: its own, or an earlier Font DICT's, which
/// gives the same bytes. Unboxed: the Font DICTs' table is charged by its
/// size, at most [`FONT_DICTS`] of it, where a box a Font DICT would be an
/// allocation of its own.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
enum Held<'a> {
    /// Read for it.
    Own(Private<'a>),
    /// Font DICT `fd`'s, read for that, the first to give the same bytes.
    Shared(usize),
}

impl<'a> FontDict<'a> {
    /// Its own Private DICT's Local Subrs, where their INDEX begins at `at`
    /// in the data: the INDEX read there, which another Private DICT that
    /// gives the same offset takes without reading it again.
    fn subrs_at(&self, at: usize) -> Option<Subrs<'a>> {
        match &self.private {
            Held::Own(private) => {
                let subrs = private.local_subrs?;
                (subrs.index.start() == at).then_some(subrs)
            }
            Held::Shared(_) => None,
        }
    }
}

impl<'a> Cid<'a> {
    /// Reads the CIDFont's Font DICTs, where `top`, its Top DICT, gives its
    /// Font DICT INDEX (`FDArray`), each with its Private DICT and Local
    /// Subrs, the bias theirs for `charstring_type`; and its FDSelect, which
    /// gives each of its `glyphs` a Font DICT.
    ///
    /// It charges `budget` for each INDEX and DICT as [`super::read`] does;
    /// the working memory its Font DICTs take, [`FontDict`]'s size each,
    /// before they're allocated; and for FDSelect a unit of work for its
    /// format, one for each entry of format 0 and each range of format 3 and
    /// its sentinel, and a unit and a byte of working memory for each glyph's
    /// row of its table, before it's allocated. It holds what it charged, and
    /// a call that fails leaves it to its caller to give back.
    pub(super) fn read<S: Sink<Fault>>(
        data: &'a [u8],
        top: &Dict<'a>,
        glyphs: usize,
        charstring_type: i32,
        context: Context,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Cid<'a>, Error> {
        let (font_dicts, mut held) =
            font_dicts(data, top, charstring_type, context, budget, faults)?;
        let reading = context.reading;
        let fds = fd_select(data, top, glyphs, font_dicts.len(), reading, budget, faults)?;
        // FDSelect's table, a byte a glyph as charged, where it gave one.
        if !fds.is_empty() {
            held += glyphs;
        }
        Ok(Cid {
            font_dicts,
            fds,
            held,
        })
    }

    /// How many Font DICTs it has.
    pub(super) fn fd_count(&self) -> usize {
        self.font_dicts.len()
    }

    /// The Font DICT glyph `gid` takes, a GID below the glyph count.
    pub(super) fn fd_index(&self, gid: u16) -> u8 {
        self.fds.get(usize::from(gid)).copied().unwrap_or(0)
    }

    /// Font DICT `fd`.
    pub(super) fn font_dict(&self, fd: usize) -> Option<&Dict<'a>> {
        self.font_dicts.get(fd).map(|font_dict| &font_dict.dict)
    }

    /// Font DICT `fd`'s Private DICT.
    pub(super) fn private(&self, fd: usize) -> Option<&Private<'a>> {
        let owner = match &self.font_dicts.get(fd)?.private {
            Held::Own(private) => return Some(private),
            Held::Shared(owner) => *owner,
        };
        match &self.font_dicts.get(owner)?.private {
            Held::Own(private) => Some(private),
            Held::Shared(_) => None,
        }
    }

    /// Each glyph's Font DICT, by GID: empty where every glyph takes the
    /// first.
    pub(super) fn fds(&self) -> &[u8] {
        &self.fds
    }

    /// The working memory it holds.
    pub(super) const fn held(&self) -> usize {
        self.held
    }
}

/// Its Font DICTs, and its FDSelect's table by its length: never a byte of
/// the data.
impl fmt::Debug for Cid<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cid")
            .field("font_dicts", &self.font_dicts)
            .field("fds_len", &self.fds.len())
            .field("held", &self.held)
            .finish()
    }
}

/// Reads the Font DICTs `top`'s `FDArray` gives (§18), the first
/// [`FONT_DICTS`] of them, each with its Private DICT and Local Subrs; and
/// says the working memory they hold.
///
/// A Private DICT two Font DICTs give, the same bytes, is read once, for the
/// first, its faults told once; and the Private DICTs read take no more of
/// the data in all than it has, [`Malformed::Privates`] at the entry of the
/// Font DICT whose Private DICT would: so no byte is read as a Private DICT
/// more often than Private DICTs that overlap make it, and reading them is
/// no more work than the data's length, whatever the Font DICTs ask.
/// A Local Subr INDEX two Private DICTs give, the same offset in the data,
/// is read once too, for the first, and its offsets charged once: so the
/// Local Subrs are no more work than their offsets in the data, however
/// many Private DICTs name one INDEX. Finding a Font DICT's Private DICT,
/// or its Private DICT's Local Subr INDEX, among those read compares it
/// with each Font DICT before it, at most `FONT_DICTS²/2` each, uncharged.
fn font_dicts<'a, S: Sink<Fault>>(
    data: &'a [u8],
    top: &Dict<'a>,
    charstring_type: i32,
    context: Context,
    budget: &mut Budget,
    faults: &mut S,
) -> Result<(Vec<FontDict<'a>>, usize), Error> {
    let Some(offset) = offset_operand(top, Operator::FdArray)? else {
        let operator = Operator::FdArray;
        return Err(Error::Missing { operator });
    };
    let at = offset_in(data, offset, top, Operator::FdArray)?;
    let index = Index::read(data, at, Structure::FontDictIndex, budget)?;
    let place = Place::new(Structure::FontDictIndex, index.start());
    if index.is_empty() {
        return Err(Error::NoFontDicts { place });
    }
    let mut context = context;
    if index.len() > FONT_DICTS {
        let count = index.len();
        faults.fault(place, Fault::FontDicts { count });
        // PDFium reads none of the Font DICTs of a font with more than it
        // takes, so its rule for a DICT's entries isn't held to them.
        context = context.strict();
    }
    let count = index.len().min(FONT_DICTS);
    // At most 256 of a few kilobytes: no overflow.
    let mut held = count * size_of::<FontDict<'a>>();
    budget.charge_working(held)?;
    let mut font_dicts: Vec<FontDict<'a>> = Vec::with_capacity(count);
    // The bytes of the Private DICTs read, those of one shared once.
    let mut read = 0usize;
    for i in 0..count {
        let (Some(bytes), Some(offset)) = (index.get(i), index.offset(i)) else {
            break;
        };
        let place = Place::new(Structure::FontDictIndex, offset);
        let dict = Dict::read(bytes, place, Kind::Font, context, budget, faults)?;
        let range = private_range(data, &dict)?;
        let shared = range.as_ref().and_then(|range| {
            let same = |font_dict: &FontDict<'_>| font_dict.range.as_ref() == Some(range);
            font_dicts.iter().position(same)
        });
        let private = match shared {
            Some(owner) => Held::Shared(owner),
            None => {
                // At most the data's length each: no overflow.
                read += range.as_ref().map_or(0, ExactSizeIterator::len);
                if read > data.len() {
                    let place = dict.entry(Operator::Private).unwrap_or(dict.place());
                    let why = Malformed::Privates;
                    return Err(Error::Malformed { place, why });
                }
                let (private, subrs) =
                    private_in(data, &dict, range.clone(), context, budget, faults)?;
                let local_subrs = match subrs {
                    None => None,
                    // The INDEX an earlier Private DICT gave at the same
                    // offset is this one's, read then.
                    Some(at) => Some(match font_dicts.iter().find_map(|read| read.subrs_at(at)) {
                        Some(read) => read,
                        None => local_subrs(data, at, charstring_type, budget)?,
                    }),
                };
                let private = Private {
                    dict: private,
                    local_subrs,
                };
                held += private.held();
                Held::Own(private)
            }
        };
        held += dict.held();
        font_dicts.push(FontDict {
            dict,
            range,
            private,
        });
    }
    Ok((font_dicts, held))
}

/// Reads the FDSelect `top`'s `FDSelect` gives (§19), the Font DICT each of
/// `glyphs` takes, each below `fd_count`: a table of a byte a glyph, or none
/// where every glyph takes the first, the font having one Font DICT and no
/// FDSelect ([`Fault::NoFdSelect`]), which [`Reading::Pdfium`] refuses as it
/// does a font of more ([`Error::Missing`]), as PDFium loads no program of
/// a CIDFont without one. A format 3's first range after GID 0 is refused
/// too, but by [`Reading::Pdfium`], which gives the glyphs before it the
/// first Font DICT ([`Fault::FirstRange`]).
fn fd_select<S: Sink<Fault>>(
    data: &[u8],
    top: &Dict<'_>,
    glyphs: usize,
    fd_count: usize,
    reading: Reading,
    budget: &mut Budget,
    faults: &mut S,
) -> Result<Vec<u8>, Error> {
    let Some(offset) = offset_operand(top, Operator::FdSelect)? else {
        if fd_count == 1 && reading == Reading::Strict {
            faults.fault(top.place(), Fault::NoFdSelect);
            return Ok(Vec::new());
        }
        let operator = Operator::FdSelect;
        return Err(Error::Missing { operator });
    };
    let at = offset_in(data, offset, top, Operator::FdSelect)?;
    budget.charge_work(1)?;
    let Some(&format) = data.get(at) else {
        return Err(truncated(at));
    };
    let select = Select {
        data,
        at,
        glyphs,
        fd_count,
        reading,
    };
    match format {
        0 => select.format_0(budget),
        3 => select.format_3(budget, faults),
        _ => Err(malformed(at, Malformed::Format(format))),
    }
}

/// An FDSelect being read: the data, where it begins, and what its Font
/// DICTs are held to.
struct Select<'d> {
    /// The data.
    data: &'d [u8],
    /// Where the FDSelect begins, its format byte.
    at: usize,
    /// The font's glyph count.
    glyphs: usize,
    /// How many Font DICTs the font has.
    fd_count: usize,
    /// The reading the font is read by.
    reading: Reading,
}

impl Select<'_> {
    /// Format 0 (Table 27): a Card8 a glyph, `.notdef`'s included.
    fn format_0(&self, budget: &mut Budget) -> Result<Vec<u8>, Error> {
        // The format byte is in the data, so `first` is no further than its
        // end.
        let first = self.at + 1;
        budget.charge_work(self.glyphs as u64)?;
        let Some(fds) = (first.checked_add(self.glyphs)).and_then(|end| self.data.get(first..end))
        else {
            return Err(truncated(self.data.len()));
        };
        let mut table = table(self.glyphs, budget)?;
        for (gid, &fd) in fds.iter().enumerate() {
            if usize::from(fd) >= self.fd_count {
                return Err(malformed(first + gid, Malformed::FontDict(fd)));
            }
            table.push(fd);
        }
        Ok(table)
    }

    /// Format 3 (Tables 28 and 29): ranges of glyphs, each its first GID and
    /// its Font DICT, by increasing first GID from 0, and a sentinel, the
    /// glyph count.
    fn format_3<S: Sink<Fault>>(
        &self,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Vec<u8>, Error> {
        let count_at = self.at + 1;
        let Some(&[high, low]) = self.data.get(count_at..).and_then(|rest| rest.get(..2)) else {
            return Err(truncated(count_at));
        };
        let count = usize::from(u16::from_be_bytes([high, low]));
        // The ranges and the sentinel.
        budget.charge_work(count as u64 + 1)?;
        if count == 0 {
            return Err(malformed(count_at, Malformed::Ranges));
        }
        // The count is in the data, so the ranges' first byte is no further
        // than its end; a range or the sentinel past it is the first cut.
        let ranges_at = count_at + 2;
        let sentinel_at = ranges_at + 3 * count;
        let (Some(ranges), Some(&[high, low])) = (
            self.data
                .get(ranges_at..)
                .and_then(|rest| rest.get(..3 * count)),
            (self.data.get(sentinel_at..)).and_then(|rest| rest.get(..2)),
        ) else {
            let whole = (self.data.len() - ranges_at) / 3;
            return Err(truncated(ranges_at + 3 * whole.min(count)));
        };
        let sentinel = usize::from(u16::from_be_bytes([high, low]));
        let (ranges, _) = ranges.as_chunks::<3>();
        let mut table = table(self.glyphs, budget)?;
        for (i, &[high, low, fd]) in ranges.iter().enumerate() {
            let first = u16::from_be_bytes([high, low]);
            let range_at = ranges_at + 3 * i;
            if i == 0 && first != 0 {
                if self.reading == Reading::Strict {
                    return Err(malformed(range_at, Malformed::FirstRange(first)));
                }
                // As PDFium reads it: the glyphs before the first range take
                // the first Font DICT, which the font has. No more than the
                // glyphs the table was charged for.
                faults.fault(place(range_at), Fault::FirstRange(first));
                table.resize(usize::from(first).min(self.glyphs), 0);
            }
            let first = usize::from(first);
            let (next, next_at) = match ranges.get(i + 1) {
                Some(&[high, low, _]) => {
                    (usize::from(u16::from_be_bytes([high, low])), range_at + 3)
                }
                None => (sentinel, sentinel_at),
            };
            if next < first {
                return Err(malformed(next_at, Malformed::Ranges));
            }
            if next == first {
                faults.fault(place(range_at), Fault::EmptyRange);
                continue;
            }
            // A range past the last glyph is left, as the sentinel says.
            if first >= self.glyphs {
                continue;
            }
            if usize::from(fd) >= self.fd_count {
                return Err(malformed(range_at + 2, Malformed::FontDict(fd)));
            }
            // Each range begins where the one before it ends, from 0, so the
            // table holds the glyphs before `first`; and it holds no more
            // than the glyphs it was charged for.
            table.resize(next.min(self.glyphs), fd);
        }
        if sentinel < self.glyphs {
            return Err(malformed(sentinel_at, Malformed::Ranges));
        }
        if sentinel > self.glyphs {
            faults.fault(place(sentinel_at), Fault::SentinelPastGlyphs);
        }
        Ok(table)
    }
}

/// A table of `glyphs` rows of a byte, its work and memory charged before
/// it's allocated.
fn table(glyphs: usize, budget: &mut Budget) -> Result<Vec<u8>, Error> {
    budget.charge_work(glyphs as u64)?;
    budget.charge_working(glyphs)?;
    Ok(Vec::with_capacity(glyphs))
}

/// The place `offset` in the FDSelect.
const fn place(offset: usize) -> Place {
    Place::new(Structure::FdSelect, offset)
}

/// The data ending inside the FDSelect, at `offset`.
const fn truncated(offset: usize) -> Error {
    Error::Truncated {
        place: place(offset),
    }
}

/// The FDSelect malformed at `offset`.
const fn malformed(offset: usize, why: Malformed) -> Error {
    Error::Malformed {
        place: place(offset),
        why,
    }
}

#[cfg(test)]
mod tests {
    use core::mem::size_of;
    use core::ptr;
    use std::format;
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::dict::Number;
    use crate::fixture::{
        self, Font as Built, FontAt, FontDict as BuiltDict, entry, fd_select_0, fd_select_3, int5,
    };
    use crate::font::{CHARSET_ROW_BYTES, Privates};
    use crate::limits::{Exhausted, Limits};
    use crate::strings::Sid;
    use crate::{Font, FontSet, Ros};

    /// Reads `data`'s set, then its first font, on one budget of `limits`:
    /// the font or its error, the faults of both, and the budget after.
    fn read_font(
        data: &[u8],
        limits: Limits,
    ) -> (Result<Font<'_>, Error>, Vec<(Place, Fault)>, Budget) {
        let mut budget = Budget::new(limits);
        let mut faults = Vec::new();
        let set = FontSet::read(data, &mut budget, &mut faults).unwrap();
        let font = set.font(0, &mut budget, &mut faults);
        (font, faults, budget)
    }

    /// Reads `data`'s first font under the default limits, with no fault.
    fn clean(data: &[u8]) -> Font<'_> {
        let (font, faults, _) = read_font(data, Limits::DEFAULT);
        assert_eq!(faults, []);
        font.unwrap()
    }

    /// The default CIDFont, its Font DICTs and FDSelect changed.
    fn cid(change: impl FnOnce(&mut fixture::Cid)) -> FontAt {
        let mut font = Built::cid();
        change(font.cid.as_mut().unwrap());
        font.build()
    }

    /// The default CIDFont with `fd_select`'s bytes put after the data's end
    /// and its Top DICT's FDSelect pointing at them: the data, and where
    /// they begin.
    fn fd_select_last(fd_select: &[u8]) -> (Vec<u8>, usize) {
        let built = Built::cid().build();
        let mut data = built.data.clone();
        let at = data.len();
        data.extend_from_slice(fd_select);
        let entry = built.top_entries[5];
        data[entry..entry + 5].copy_from_slice(&int5(i32::try_from(at).unwrap()));
        (data, at)
    }

    /// An FDSelect's place, `offset` bytes into the default CIDFont's.
    fn in_fd_select(built: &FontAt, offset: usize) -> Place {
        Place::new(Structure::FdSelect, built.fd_select.unwrap() + offset)
    }

    /// A CIDFont's FDSelect table as read, which holds a row a glyph, no
    /// more, as it was charged for.
    fn table<'f>(font: &'f Font<'_>) -> &'f [u8] {
        match &font.privates {
            Privates::Cid(cid) => &cid.fds,
            Privates::Name(_) => panic!("a name-keyed font"),
        }
    }

    /// The default CIDFont whole: its ROS, its two Font DICTs and their
    /// Private DICTs and Local Subrs, and its FDSelect of format 3, each
    /// where the builder put it, and the memory it holds.
    #[test]
    fn a_cid_font_reads_its_font_dicts_their_private_dicts_and_its_fdselect() {
        let built = Built::cid().build();
        let (font, faults, budget) = read_font(&built.data, Limits::DEFAULT);
        assert_eq!(faults, []);
        let font = font.unwrap();
        assert!(font.is_cid());
        let ros = Ros {
            registry: Sid::new(391),
            ordering: Sid::new(392),
            supplement: Number::Integer(0),
        };
        assert_eq!(font.ros(), Some(ros));
        assert_eq!(font.string(ros.registry), Some(&b"Adobe"[..]));
        assert_eq!(font.string(ros.ordering), Some(&b"Identity"[..]));
        assert_eq!(font.fd_count(), 2);
        let fds: Vec<Option<u8>> = (0..5).map(|gid| font.fd_index(gid)).collect();
        assert_eq!(fds, [Some(0), Some(0), Some(1), Some(1), None]);
        let fd_array = built.fd_array.as_ref().unwrap();
        for (fd, at) in built.font_dicts.iter().enumerate() {
            let dict = font.font_dict(fd).unwrap();
            assert_eq!(dict.offset(), at.at);
            assert_eq!(dict.offset(), fd_array.objects[fd]);
            let name = Sid::new(393 + u16::try_from(fd).unwrap());
            assert_eq!(dict.sid(Operator::FontName), Some(name));
            assert_eq!(font.string(name), Some(Built::CID_STRINGS[2 + fd]));
            assert_eq!(dict.entry(Operator::Private).unwrap().offset, at.entries[1]);
            assert_eq!(font.private(fd).unwrap().dict().offset(), at.private);
        }
        assert!(font.font_dict(2).is_none() && font.private(2).is_none());
        let one = font.private(0).unwrap();
        assert_eq!(one.dict().integer(Operator::StdHw), Some(40));
        assert_eq!(one.default_width_x(), Number::Integer(500));
        assert!(one.local_subrs().is_none());
        assert!(ptr::eq(font.private_for(1).unwrap(), one));
        let two = font.private_for(3).unwrap();
        assert!(ptr::eq(two, font.private(1).unwrap()));
        assert_eq!(
            (two.default_width_x(), two.nominal_width_x()),
            (Number::Integer(1000), Number::Integer(200))
        );
        let subrs = two.local_subrs().unwrap();
        let built_subrs = built.font_dicts[1].subrs.as_ref().unwrap();
        assert_eq!(subrs.index().start(), built_subrs.start);
        assert_eq!((subrs.index().len(), subrs.bias()), (2, 107));
        assert_eq!(subrs.get(-106), Some(&[139, 11][..]));
        assert!(font.private_for(4).is_none());
        // The Top DICT keeps 12 operands (ROS 3, CIDCount, FontBBox 4,
        // charset, CharStrings, FDSelect, FDArray); the Font DICTs 3 each;
        // their Private DICTs 6 and 4. And two Font DICTs, a byte a glyph,
        // and the charset's rows.
        let held =
            28 * size_of::<Number>() + 2 * size_of::<FontDict<'_>>() + 4 + 4 * CHARSET_ROW_BYTES;
        assert_eq!(font.held(), held);
        assert_eq!(budget.working_used(), held);
    }

    /// FDSelect's two formats give one font's glyphs the same Font DICTs: a
    /// range of one glyph, the first's, and the last glyph's alone.
    #[test]
    fn formats_0_and_3_give_a_fonts_glyphs_the_same_font_dicts() {
        let fds = [0, 1, 1, 0, 0, 1];
        let ranges = fd_select_3(&[(0, 0), (1, 1), (3, 0), (5, 1)], 6);
        for fd_select in [fd_select_0(&fds), ranges] {
            let mut font = Built::cid();
            font.charstrings = vec![vec![14]; 6];
            font.top[1] = entry(&[6], Operator::CidCount);
            font.charset = Some(fixture::charset_0(&[1, 2, 3, 4, 5]));
            font.cid.as_mut().unwrap().fd_select = Some(fd_select);
            let built = font.build();
            let font = clean(&built.data);
            let read: Vec<u8> = (0..6).map(|gid| font.fd_index(gid).unwrap()).collect();
            assert_eq!(read, fds);
            assert_eq!(table(&font), fds);
            for (gid, &fd) in (0..).zip(&fds) {
                let private = font.private(usize::from(fd)).unwrap();
                assert!(ptr::eq(font.private_for(gid).unwrap(), private));
            }
            assert_eq!(font.fd_index(6), None);
        }
    }

    /// FDSelect charges a unit for its format, one for each entry of format
    /// 0 or each range and the sentinel of format 3, and a unit and a byte
    /// for each glyph's row of its table.
    #[test]
    fn fdselect_charges_its_format_its_entries_or_ranges_and_its_rows() {
        let glyphs = 6;
        // Six glyphs named by CIDs 0 to 5, so nothing but FDSelect differs.
        let six = || {
            let mut font = Built::cid();
            font.charstrings = vec![vec![14]; glyphs];
            font.top[1] = entry(&[6], Operator::CidCount);
            font.charset = Some(fixture::charset_0(&[1, 2, 3, 4, 5]));
            font
        };
        let read = |fd_select: Vec<u8>| {
            let mut font = six();
            font.cid.as_mut().unwrap().fd_select = Some(fd_select);
            let built = font.build();
            let (font, faults, budget) = read_font(&built.data, Limits::DEFAULT);
            assert_eq!(faults, []);
            let held = font.unwrap().held();
            (budget.work_used(), held)
        };
        let (zero, zero_held) = read(fd_select_0(&[0, 0, 0, 1, 1, 1]));
        let (three, three_held) = read(fd_select_3(&[(0, 0), (3, 1)], 6));
        // Format 0: its glyphs' entries; format 3: its two ranges and its
        // sentinel. The format and the rows are the same.
        assert_eq!(zero - three, (glyphs - 3) as u64);
        assert_eq!(zero_held, three_held);
        // One Font DICT without FDSelect has no table: no format, no
        // entries, no rows, and no byte a glyph.
        let one = |fd_select: Option<Vec<u8>>| {
            let mut font = six();
            let cid = font.cid.as_mut().unwrap();
            cid.font_dicts.truncate(1);
            cid.fd_select = fd_select;
            let built = font.build();
            let (font, _, budget) = read_font(&built.data, Limits::DEFAULT);
            (budget.work_used(), font.unwrap().held())
        };
        let (without, without_held) = one(None);
        let (with, with_held) = one(Some(fd_select_3(&[(0, 0)], 6)));
        // Its FDSelect entry's seven bytes and kept operand, then FDSelect's
        // format, its range and sentinel, and its rows.
        let entry = 7 + 1;
        assert_eq!(with - without, entry + 1 + 2 + glyphs as u64);
        assert_eq!(with_held - without_held, size_of::<Number>() + glyphs);
    }

    /// A CIDFont's first 256 Font DICTs are read, and one past them is a
    /// fault, whatever their count.
    #[test]
    fn two_hundred_and_fifty_six_font_dicts_are_read_and_the_257th_a_fault() {
        for count in [256, 257, 300] {
            let built = cid(|cid| {
                cid.font_dicts = (0..count)
                    .map(|fd| BuiltDict::of(vec![entry(&[fd], Operator::StdHw)], Vec::new()))
                    .collect();
                cid.fd_select = Some(fd_select_0(&[0, 1, 254, 255]));
            });
            let (font, faults, budget) = read_font(&built.data, Limits::DEFAULT);
            let font = font.unwrap();
            let start = built.fd_array.as_ref().unwrap().start;
            let place = Place::new(Structure::FontDictIndex, start);
            let count = usize::try_from(count).unwrap();
            match count > FONT_DICTS {
                true => assert_eq!(faults, [(place, Fault::FontDicts { count })]),
                false => assert_eq!(faults, []),
            }
            assert_eq!(font.fd_count(), 256);
            let std_hw = |fd: usize| font.private(fd).unwrap().dict().integer(Operator::StdHw);
            assert_eq!((std_hw(0), std_hw(255)), (Some(0), Some(255)));
            assert!(font.private(256).is_none() && font.font_dict(256).is_none());
            assert_eq!(font.fd_index(3), Some(255));
            assert_eq!(
                font.private_for(3).unwrap().dict().integer(Operator::StdHw),
                Some(255)
            );
            assert_eq!(budget.working_used(), font.held());
        }
    }

    /// An FDSelect of a format but 0 and 3 is malformed, format 4 among
    /// them, which is CFF2's.
    #[test]
    fn an_fdselect_of_format_4_is_malformed() {
        for format in [1, 2, 4, 5, 255] {
            let built = cid(|cid| cid.fd_select = Some(vec![format, 0, 1, 0, 0, 0, 0, 4]));
            let (font, _, budget) = read_font(&built.data, Limits::DEFAULT);
            let error = Error::Malformed {
                place: in_fd_select(&built, 0),
                why: Malformed::Format(format),
            };
            assert_eq!(font.unwrap_err(), error);
            assert_eq!(budget.working_used(), 0, "what it charged is given back");
        }
    }

    /// Each error of a CIDFont's, at its place, and what it charged given
    /// back.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn a_cid_fonts_errors_are_at_their_places() {
        let built = Built::cid().build();
        let len = built.data.len();
        let set_int5 = |data: &mut Vec<u8>, at: usize, value: usize| {
            data[at..at + 5].copy_from_slice(&int5(i32::try_from(value).unwrap()));
        };
        // The Top DICT's entries: ROS, CIDCount, FontBBox, charset,
        // CharStrings, FDSelect and FDArray.
        let (fd_select_entry, fd_array_entry) = (built.top_entries[5], built.top_entries[6]);
        let top = |at| Place::new(Structure::TopDictIndex, at);
        let fd_select = |at| Place::new(Structure::FdSelect, at);
        let malformed = |place, why| Error::Malformed { place, why };
        let truncated = |place| Error::Truncated { place };
        let mut cases: Vec<(Vec<u8>, Error)> = Vec::new();

        let built_without = cid(|cid| cid.fd_array_entry = false);
        let operator = Operator::FdArray;
        cases.push((built_without.data, Error::Missing { operator }));
        let built_without = cid(|cid| cid.fd_select = None);
        let operator = Operator::FdSelect;
        cases.push((built_without.data, Error::Missing { operator }));

        let mut data = built.data.clone();
        set_int5(&mut data, fd_array_entry, len + 1);
        cases.push((data, malformed(top(fd_array_entry), Malformed::Offset)));
        let mut data = built.data.clone();
        set_int5(&mut data, fd_array_entry, len);
        let place = Place::new(Structure::FontDictIndex, len);
        cases.push((data, truncated(place)));
        let mut data = built.data.clone();
        set_int5(&mut data, fd_select_entry, len + 1);
        cases.push((data, malformed(top(fd_select_entry), Malformed::Offset)));

        // FDSelect cut: its format, format 0's entries, format 3's count, a
        // range and the sentinel.
        let (data, at) = fd_select_last(&[]);
        cases.push((data, truncated(fd_select(at))));
        let (data, at) = fd_select_last(&[0, 0, 0]);
        cases.push((data, truncated(fd_select(at + 3))));
        let (data, at) = fd_select_last(&[3, 0]);
        cases.push((data, truncated(fd_select(at + 1))));
        let (data, at) = fd_select_last(&[3, 0, 2, 0, 0, 0, 0, 2]);
        cases.push((data, truncated(fd_select(at + 6))));
        let (data, at) = fd_select_last(&[3, 0, 1, 0, 0, 0, 0]);
        cases.push((data, truncated(fd_select(at + 6))));
        // Format 3 cut in its third range, at it: past its two whole ones.
        let (data, at) = fd_select_last(&[3, 0, 3, 0, 0, 0, 0, 2, 1, 0]);
        cases.push((data, truncated(fd_select(at + 9))));

        // Format 3's ranges: none; a first not 0; decreasing, by a range
        // and by the sentinel; the sentinel short of the glyphs; a Font
        // DICT past the font's. And format 0's Font DICT past them.
        let ranges = |fd_select: Vec<u8>, offset: usize, why: Malformed| {
            let built = cid(|cid| cid.fd_select = Some(fd_select));
            let place = in_fd_select(&built, offset);
            (built.data, malformed(place, why))
        };
        cases.push(ranges(fd_select_3(&[], 4), 1, Malformed::Ranges));
        cases.push(ranges(
            fd_select_3(&[(2, 0)], 4),
            3,
            Malformed::FirstRange(2),
        ));
        let decreasing = fd_select_3(&[(0, 0), (2, 1), (1, 0)], 4);
        cases.push(ranges(decreasing, 3 + 6, Malformed::Ranges));
        let sentinel = fd_select_3(&[(0, 0), (2, 1)], 1);
        cases.push(ranges(sentinel, 3 + 6, Malformed::Ranges));
        let short = fd_select_3(&[(0, 0), (2, 1)], 3);
        cases.push(ranges(short, 3 + 6, Malformed::Ranges));
        let past = fd_select_3(&[(0, 0), (2, 2)], 4);
        cases.push(ranges(past, 3 + 3 + 2, Malformed::FontDict(2)));
        let past = fd_select_0(&[0, 1, 0, 7]);
        cases.push(ranges(past, 1 + 3, Malformed::FontDict(7)));

        // A Font DICT's Private DICT past the data, and cut by its end; and
        // its Local Subrs past it.
        let second = &built.font_dicts[1];
        let private_entry = *second.entries.last().unwrap();
        let mut data = built.data.clone();
        set_int5(&mut data, private_entry + 5, len + 1);
        let place = Place::new(Structure::FontDictIndex, private_entry);
        cases.push((data, malformed(place, Malformed::Offset)));
        let mut data = built.data.clone();
        set_int5(&mut data, private_entry, len - second.private + 1);
        let place = Place::new(Structure::PrivateDict, second.private);
        cases.push((data, truncated(place)));
        let subrs_entry = *second.private_entries.last().unwrap();
        let mut data = built.data.clone();
        set_int5(&mut data, subrs_entry, len - second.private + 1);
        let place = Place::new(Structure::PrivateDict, subrs_entry);
        cases.push((data, malformed(place, Malformed::Offset)));

        for (data, error) in cases {
            let (font, _, budget) = read_font(&data, Limits::DEFAULT);
            assert_eq!(font.unwrap_err(), error);
            assert_eq!(budget.working_used(), 0, "{error}");
        }
    }

    /// A CIDFont read that fails at its last Font DICT's Private DICT gives
    /// back what it charged for the Font DICTs before it, and nothing else.
    #[test]
    fn a_failed_read_gives_back_the_font_dicts_before_it() {
        let built = Built::cid().build();
        let mut data = built.data.clone();
        let private_entry = *built.font_dicts[1].entries.last().unwrap();
        let past = i32::try_from(data.len() + 1).unwrap();
        data[private_entry + 5..private_entry + 10].copy_from_slice(&int5(past));
        let mut budget = Budget::default();
        let kept = FontSet::read(&built.data, &mut budget, ()).unwrap();
        let kept = kept.font(0, &mut budget, ()).unwrap();
        let before = budget.working_used();
        assert_eq!(before, kept.held());
        let set = FontSet::read(&data, &mut budget, ()).unwrap();
        let error = set.font(0, &mut budget, ()).unwrap_err();
        let place = Place::new(Structure::FontDictIndex, private_entry);
        let why = Malformed::Offset;
        assert_eq!(error, Error::Malformed { place, why });
        assert_eq!(budget.working_used(), before);
        kept.release(&mut budget);
        assert_eq!(budget.working_used(), 0);
    }

    /// An empty range, in the middle and last; a sentinel past the glyphs,
    /// the ranges past them left with their Font DICTs unheld; and one Font
    /// DICT without FDSelect.
    #[test]
    fn a_cid_fonts_faults_are_read_past() {
        let read = |fd_select: Vec<u8>| {
            let built = cid(|cid| cid.fd_select = Some(fd_select));
            let (font, faults, budget) = read_font(&built.data, Limits::DEFAULT);
            let font = font.unwrap();
            let fds: Vec<u8> = (0..4).map(|gid| font.fd_index(gid).unwrap()).collect();
            assert_eq!(table(&font), fds, "a row a glyph");
            assert_eq!(budget.working_used(), font.held());
            (fds, faults, built)
        };
        let (fds, faults, built) = read(fd_select_3(&[(0, 0), (2, 0), (2, 1)], 4));
        assert_eq!(fds, [0, 0, 1, 1]);
        assert_eq!(faults, [(in_fd_select(&built, 3 + 3), Fault::EmptyRange)]);
        let (fds, faults, built) = read(fd_select_3(&[(0, 0), (2, 1), (4, 0)], 4));
        assert_eq!(fds, [0, 0, 1, 1]);
        assert_eq!(faults, [(in_fd_select(&built, 3 + 6), Fault::EmptyRange)]);
        let (fds, faults, built) = read(fd_select_3(&[(0, 0), (2, 1), (4, 9)], 9));
        assert_eq!(fds, [0, 0, 1, 1]);
        let sentinel = in_fd_select(&built, 3 + 9);
        assert_eq!(faults, [(sentinel, Fault::SentinelPastGlyphs)]);
        let (fds, faults, built) = read(fd_select_3(&[(0, 0), (3, 1)], 600));
        assert_eq!(fds, [0, 0, 0, 1]);
        let sentinel = in_fd_select(&built, 3 + 6);
        assert_eq!(faults, [(sentinel, Fault::SentinelPastGlyphs)]);

        let built = cid(|cid| {
            cid.font_dicts.truncate(1);
            cid.fd_select = None;
        });
        let (font, faults, budget) = read_font(&built.data, Limits::DEFAULT);
        let font = font.unwrap();
        let top = Place::new(Structure::TopDictIndex, built.top);
        assert_eq!(faults, [(top, Fault::NoFdSelect)]);
        assert_eq!(font.fd_count(), 1);
        let fds: Vec<Option<u8>> = (0..5).map(|gid| font.fd_index(gid)).collect();
        assert_eq!(fds, [Some(0), Some(0), Some(0), Some(0), None]);
        assert_eq!(table(&font), [], "no table");
        assert_eq!(budget.working_used(), font.held());
    }

    /// A Font DICT without `Private` is read with one of no bytes; and one
    /// with a Private DICT's operator sets it aside.
    #[test]
    fn a_font_dicts_faults_are_at_its_place() {
        let built = cid(|cid| {
            cid.font_dicts[0].private_entry = false;
            let std_hw = entry(&[40], Operator::StdHw);
            cid.font_dicts[1].entries.push(std_hw);
        });
        let (font, faults, _) = read_font(&built.data, Limits::DEFAULT);
        let font = font.unwrap();
        let first = Place::new(Structure::FontDictIndex, built.font_dicts[0].at);
        let misplaced = Place::new(Structure::FontDictIndex, built.font_dicts[1].entries[1]);
        assert_eq!(
            faults,
            [
                (first, Fault::NoPrivate),
                (misplaced, Fault::Misplaced(Operator::StdHw))
            ]
        );
        let private = font.private(0).unwrap();
        assert_eq!(
            (private.dict().offset(), private.dict().bytes()),
            (0, &[][..])
        );
        assert_eq!(font.font_dict(1).unwrap().get(Operator::StdHw), None);
    }

    /// `data`, `built`'s, with Font DICT `fd`'s `Private` entry giving a
    /// Private DICT of `len` bytes at `at`.
    fn give_private(data: &mut [u8], built: &FontAt, fd: usize, len: usize, at: usize) {
        let entry = *built.font_dicts[fd].entries.last().unwrap();
        let int = |n: usize| int5(i32::try_from(n).unwrap());
        data[entry..entry + 10].copy_from_slice(&[int(len), int(at)].concat());
    }

    /// A Private DICT that Font DICTs share, giving the same bytes, is read
    /// once, for the first: its faults told once, its operands held once and
    /// its bytes charged once; each Font DICT's is that one.
    #[test]
    fn a_private_dict_font_dicts_share_is_read_once() {
        let built = cid(|cid| {
            let private = vec![
                entry(&[40], Operator::StdHw),
                entry(&[2], Operator::CharstringType),
            ];
            cid.font_dicts = (0..4)
                .map(|_| BuiltDict::of(private.clone(), Vec::new()))
                .collect();
            cid.fd_select = Some(fd_select_0(&[0, 1, 2, 3]));
        });
        let (at, next) = (built.font_dicts[0].private, built.font_dicts[1].private);
        let mut data = built.data.clone();
        for fd in 1..4 {
            give_private(&mut data, &built, fd, next - at, at);
        }
        let (own, own_faults, own_budget) = read_font(&built.data, Limits::DEFAULT);
        let (font, faults, budget) = read_font(&data, Limits::DEFAULT);
        let (own, font) = (own.unwrap(), font.unwrap());
        let misplaced = |fd: usize| {
            let at = built.font_dicts[fd].private_entries[1];
            let place = Place::new(Structure::PrivateDict, at);
            (place, Fault::Misplaced(Operator::CharstringType))
        };
        assert_eq!(own_faults, (0..4).map(misplaced).collect::<Vec<_>>());
        assert_eq!(faults, [misplaced(0)]);
        let one = font.private(0).unwrap();
        assert_eq!(one.dict().integer(Operator::StdHw), Some(40));
        for fd in 0..4 {
            assert!(ptr::eq(font.private(fd).unwrap(), one));
            assert!(ptr::eq(font.private_for(fd as u16).unwrap(), one));
            let own = own.private(fd).unwrap().dict();
            assert_eq!(own.integer(Operator::StdHw), Some(40));
        }
        assert_eq!(font.held() + 3 * one.held(), own.held());
        assert_eq!(budget.working_used(), font.held());
        // Three fewer reads of the Private DICT, a unit a byte and one for
        // the operand it keeps.
        let fewer = own_budget.work_used() - budget.work_used();
        assert_eq!(fewer, 3 * ((next - at) as u64 + 1));
    }

    /// Font DICTs whose Private DICTs overlap, of more bytes in all than the
    /// data has, are malformed at the `Private` entry of the first whose
    /// Private DICT would go past, before it's read, the reading's work
    /// below the data's length twice: 256 Font DICTs, each giving a Private
    /// DICT two bytes into the one before's, of 300 entries `0
    /// defaultWidthX`. All 256 giving the first's, the same bytes, read.
    #[test]
    fn private_dicts_of_more_bytes_than_the_data_are_malformed() {
        let built = cid(|cid| {
            let private = vec![entry(&[0], Operator::DefaultWidthX); 300];
            cid.font_dicts = (0..256)
                .map(|fd| {
                    BuiltDict::of(
                        if fd == 0 { private.clone() } else { Vec::new() },
                        Vec::new(),
                    )
                })
                .collect();
            cid.fd_select = Some(fd_select_0(&[0, 1, 2, 255]));
        });
        let (at, len) = (built.font_dicts[0].private, 600);
        let mut overlapping = built.data.clone();
        let mut shared = built.data.clone();
        for fd in 1..256 {
            give_private(&mut overlapping, &built, fd, len - 2 * fd, at + 2 * fd);
            give_private(&mut shared, &built, fd, len, at);
        }
        let past = (1..256)
            .scan(len, |read, fd| {
                *read += len - 2 * fd;
                Some((fd, *read))
            })
            .find(|&(_, read)| read > built.data.len())
            .map(|(fd, _)| fd)
            .unwrap();
        let (font, _, budget) = read_font(&overlapping, Limits::DEFAULT);
        let entry = *built.font_dicts[past].entries.last().unwrap();
        let place = Place::new(Structure::FontDictIndex, entry);
        let why = Malformed::Privates;
        assert_eq!(font.unwrap_err(), Error::Malformed { place, why });
        assert!(budget.work_used() < 2 * built.data.len() as u64);
        let (font, _, budget) = read_font(&shared, Limits::DEFAULT);
        let font = font.unwrap();
        assert!(ptr::eq(
            font.private(255).unwrap(),
            font.private(0).unwrap()
        ));
        assert!(budget.work_used() < 2 * built.data.len() as u64);
        // Each of the 256 its own, one apart, are read.
        let (font, _, _) = read_font(&built.data, Limits::DEFAULT);
        assert_eq!(font.unwrap().fd_count(), 256);
    }

    /// Private DICTs of exactly as many bytes in all as the data has are
    /// read: those of the test before, each two bytes into the one before's,
    /// up to the one that would pass the data's length, which is given the
    /// bytes left to it instead, and every Font DICT after it the first's.
    #[test]
    fn private_dicts_of_as_many_bytes_as_the_data_are_read() {
        let built = cid(|cid| {
            let private = vec![entry(&[0], Operator::DefaultWidthX); 300];
            cid.font_dicts = (0..256)
                .map(|fd| {
                    BuiltDict::of(
                        if fd == 0 { private.clone() } else { Vec::new() },
                        Vec::new(),
                    )
                })
                .collect();
            cid.fd_select = Some(fd_select_0(&[0, 1, 2, 255]));
        });
        let (at, len) = (built.font_dicts[0].private, 600);
        let mut data = built.data.clone();
        let (mut read, mut fd) = (len, 1);
        while read + len - 2 * fd <= built.data.len() {
            give_private(&mut data, &built, fd, len - 2 * fd, at + 2 * fd);
            read += len - 2 * fd;
            fd += 1;
        }
        let left = built.data.len() - read;
        assert!(left > 0 && fd < 255, "{left} bytes left at Font DICT {fd}");
        give_private(&mut data, &built, fd, left, at + 2 * fd);
        for shared in fd + 1..256 {
            give_private(&mut data, &built, shared, len, at);
        }
        let (font, _, _) = read_font(&data, Limits::DEFAULT);
        assert_eq!(font.unwrap().fd_count(), 256);
    }

    /// A CIDFont of 256 Font DICTs, each with a Private DICT of its own
    /// bytes whose one entry is `entry`, an operator after an offset of
    /// five bytes, and the last's with 1,000 local subrs after it, the last
    /// structure of the data: the font laid down, and where the subrs are.
    fn dicts_before_one_subrs(operator: Operator) -> (FontAt, usize) {
        let built = cid(|cid| {
            let entry = [int5(0), fixture::op(operator)].concat();
            cid.font_dicts = (0..256)
                .map(|fd| match fd {
                    255 => BuiltDict::of(Vec::new(), vec![vec![11]; 1000]),
                    _ => BuiltDict::of(vec![entry.clone()], Vec::new()),
                })
                .collect();
            cid.fd_select = Some(fd_select_0(&[0, 1, 2, 255]));
        });
        let subrs = built.font_dicts[255].subrs.as_ref().unwrap().start;
        (built, subrs)
    }

    /// A Local Subr INDEX that Private DICTs share, each giving the same
    /// place in the data, is read once, for the first, and its offsets
    /// charged once: 256 Font DICTs, each with a Private DICT of its own,
    /// each of them naming the one INDEX of 1,000 subroutines, are read
    /// for the work of 255 whose Private DICTs name none and one that has
    /// it, well below the 256,256 units of reading it for each; and each
    /// Font DICT's Local Subrs are that INDEX, with its bias.
    #[test]
    fn a_local_subr_index_private_dicts_share_is_read_once() {
        let (built, subrs) = dicts_before_one_subrs(Operator::Subrs);
        let mut data = built.data.clone();
        for dict in &built.font_dicts[..255] {
            let offset = int5(i32::try_from(subrs - dict.private).unwrap());
            let entry = dict.private_entries[0];
            data[entry..entry + 5].copy_from_slice(&offset);
        }
        let (font, faults, budget) = read_font(&data, Limits::DEFAULT);
        let font = font.unwrap();
        assert_eq!(faults, []);
        assert_eq!(font.fd_count(), 256);
        let last = font.private(255).unwrap().local_subrs().unwrap();
        assert_eq!((last.index().start(), last.index().len()), (subrs, 1000));
        for fd in 0..256 {
            let private = font.private(fd).unwrap();
            assert!(!ptr::eq(private, font.private((fd + 1) % 256).unwrap()));
            assert_eq!(
                private.local_subrs().map(|subrs| subrs.place()),
                Some(last.place())
            );
        }
        // The same data but that 255 of its Private DICTs give a number
        // that isn't an offset, in the same bytes: the work is the same,
        // the INDEX's 1,001 units charged once in each.
        let (unshared, _) = dicts_before_one_subrs(Operator::StdHw);
        let (own, _, own_budget) = read_font(&unshared.data, Limits::DEFAULT);
        assert_eq!(
            own.unwrap().private(0).unwrap().local_subrs().map(|_| ()),
            None
        );
        assert_eq!(budget.work_used(), own_budget.work_used());
        assert!(budget.work_used() < 2 * data.len() as u64);
        // The handle of its charstrings keeps one place of the INDEX for
        // each Font DICT, for a unit each.
        let mut budget = Budget::default();
        let outlines = font.outlines(&mut budget).unwrap();
        assert_eq!(budget.work_used(), 256 + 256 + 4);
        for fd in 0..=255 {
            let local = outlines.taken(fd, &data).unwrap().local.unwrap();
            assert_eq!(local.place(), last.place());
        }
    }

    /// 256 Font DICTs sharing one Private DICT, the same bytes, and so its
    /// one Local Subr INDEX of 1,000 subroutines, are read within a small
    /// work, the Private DICT and the INDEX once each; and the handle of
    /// their charstrings is made for a unit a Font DICT.
    #[test]
    fn font_dicts_sharing_a_private_dict_and_its_subrs_open_within_a_small_work() {
        let (built, subrs) = dicts_before_one_subrs(Operator::StdHw);
        let (at, len) = (built.font_dicts[255].private, 6);
        let mut data = built.data.clone();
        for fd in 0..255 {
            give_private(&mut data, &built, fd, len, at);
        }
        let (font, faults, budget) = read_font(&data, Limits::DEFAULT);
        let font = font.unwrap();
        assert_eq!(faults, []);
        let one = font.private(0).unwrap();
        assert!(ptr::eq(font.private(255).unwrap(), one));
        let local = one.local_subrs().unwrap();
        assert_eq!((local.index().start(), local.index().len()), (subrs, 1000));
        let (own, _, own_budget) = read_font(&built.data, Limits::DEFAULT);
        assert_eq!(own.unwrap().fd_count(), 256);
        // 255 fewer Private DICTs of six bytes and an operand kept are
        // read, and no INDEX more.
        assert_eq!(own_budget.work_used() - budget.work_used(), 255 * 7);
        assert!(budget.work_used() < 2 * data.len() as u64);
        let mut budget = Budget::default();
        let outlines = font.outlines(&mut budget).unwrap();
        assert_eq!(budget.work_used(), 256 + 256 + 4);
        let exact = Limits::DEFAULT
            .with_work(budget.work_used())
            .with_working(outlines.held());
        let mut budget = Budget::new(exact);
        assert_eq!(
            font.outlines(&mut budget).map(|outlines| outlines.held()),
            Ok(exact.working)
        );
        for fd in 0..=255 {
            let taken = outlines.taken(fd, &data).unwrap().local.unwrap();
            assert_eq!(taken.place(), local.place());
        }
    }

    /// The work and the memory a CIDFont's read used under an ample budget
    /// are limits it reads at, and one unit less of either refuses.
    #[test]
    fn work_and_working_at_their_limits_through_a_cid_font() {
        for built in [
            Built::cid().build(),
            cid(|cid| cid.fd_select = Some(fd_select_0(&[0, 0, 1, 1]))),
        ] {
            let (font, _, budget) = read_font(&built.data, Limits::DEFAULT);
            let held = font.unwrap().held();
            let work = budget.work_used();
            let exact = Limits::DEFAULT.with_work(work).with_working(held);
            let (font, _, budget) = read_font(&built.data, exact);
            assert_eq!(font.map(|font| font.held()), Ok(held));
            assert_eq!((budget.work_used(), budget.working_used()), (work, held));
            let (font, _, budget) = read_font(&built.data, exact.with_work(work - 1));
            assert!(matches!(
                font,
                Err(Error::Exhausted(Exhausted::Work { .. }))
            ));
            assert_eq!(budget.working_used(), 0);
            let (font, _, budget) = read_font(&built.data, exact.with_working(held - 1));
            assert!(matches!(
                font,
                Err(Error::Exhausted(Exhausted::Working { .. }))
            ));
            assert_eq!(budget.working_used(), 0);
        }
    }

    /// A name-keyed font has no Font DICT, and each of its glyphs takes its
    /// one Private DICT.
    #[test]
    fn a_name_keyed_fonts_glyphs_each_take_its_private_dict() {
        let font = Built {
            charstrings: vec![vec![14]; 5],
            ..Built::default()
        };
        let built = font.build();
        let font = clean(&built.data);
        assert!(!font.is_cid() && font.ros().is_none());
        assert_eq!(font.fd_count(), 1);
        assert!(font.font_dict(0).is_none());
        let private = font.private(0).unwrap();
        for gid in 0..5 {
            assert_eq!(font.fd_index(gid), Some(0));
            assert!(ptr::eq(font.private_for(gid).unwrap(), private));
        }
        assert_eq!((font.fd_index(5), font.fd_index(u16::MAX)), (None, None));
    }

    /// Its `Debug` gives its Font DICTs where they are and its FDSelect by
    /// its length: never a byte of the data.
    #[test]
    fn its_debug_holds_no_byte_of_the_data() {
        let marker = b"Qz7Marker";
        let mut font = Built::cid();
        font.names = vec![marker.to_vec()];
        font.set.strings = vec![marker.to_vec(); 4];
        font.charstrings = vec![marker.to_vec(); 4];
        font.cid.as_mut().unwrap().font_dicts[1].subrs = vec![marker.to_vec()];
        let built = font.build();
        let font = clean(&built.data);
        for text in [format!("{font:?}"), format!("{font:#?}")] {
            fixture::assert_holds_no(&text, marker);
            assert!(
                text.contains("fds_len: 4") || text.contains("fds_len: 4,"),
                "{text}"
            );
        }
    }
}
