//! A font's charset (Technical Note #5176, §§11, 13): each glyph's name, a
//! SID, or a CIDFont's CID, by GID; read once, at the read, into a table of
//! each glyph's and its inverse, each name's first glyph.

use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use core::mem::size_of;

use super::{offset_in, offset_operand};
use crate::charsets::PredefinedCharset;
use crate::dict::{Dict, Operator};
use crate::error::{Error, Malformed};
use crate::fault::{Fault, Place, Sink, Structure};
use crate::limits::Budget;
use crate::reading::Reading;
use crate::strings::Sid;

/// A font's charset (§13): the name of each of its glyphs, by GID, and the
/// glyph of each name.
///
/// A name-keyed font's glyphs are named by SID, a CIDFont's (§18) by CID,
/// each a number of 0 to 65,535 that names one glyph (§11). GID 0 is
/// `.notdef`, named 0 in every charset. A charset is one of the three the
/// format predefines ([`CharsetFormat::Predefined`]), which a font names by
/// its ID or, for ISOAdobe, by having no `charset` operator; or one of the
/// font's own, of format 0, a name a glyph, or 1 or 2, ranges of names in
/// order.
///
/// It's read once, at the font's read, into a table of each glyph's name
/// and the inverse, each name and its glyphs in order, so [`Charset::sid`]
/// and [`Charset::cid`] are an index and [`Charset::sid_to_gid`] and
/// [`Charset::cid_to_gid`] a binary search, whatever the charset's format.
/// Of a name given two glyphs ([`Fault::RepeatedGlyph`]), the inverse gives
/// the first, the lower GID. A glyph a charset leaves unnamed (a predefined
/// one's past those it names, [`Fault::CharsetShort`], and one of a range
/// past 65,535, [`Fault::CharsetRange`]) has no name, and no name gives it;
/// read by [`Reading::Pdfium`], the first is refused and the second named by
/// the ranges after, as that reading's docs say.
///
/// It isn't `Clone`: a charset of the font's own holds working memory the
/// font's read charged. Its `Debug` gives its format and counts, not its
/// tables.
pub struct Charset {
    /// Its format, or the predefined charset it is.
    format: CharsetFormat,
    /// Whether its names are CIDs, a CIDFont's.
    cid: bool,
    /// The font's glyph count.
    glyphs: usize,
    /// A charset of the font's own: each glyph's name, by GID, `None` where
    /// it's unnamed. Empty for a predefined one.
    keys: Vec<Option<u16>>,
    /// A charset of the font's own: each named glyph's name and GID, sorted,
    /// so that a name's glyphs follow each other, the first the lowest.
    /// Empty for a predefined one.
    by_key: Vec<(u16, u16)>,
}

/// What a charset is (§13): one of the three predefined ones, or one of the
/// font's own in one of its three formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CharsetFormat {
    /// A predefined charset (Table 22), which the font names by its ID in
    /// place of an offset, or ISOAdobe, where it has no `charset` operator.
    Predefined(PredefinedCharset),
    /// Format 0 (Table 17): each glyph's name, from GID 1.
    Format0,
    /// Format 1 (Tables 18, 19): ranges of names in order, each its first
    /// and how many follow it, up to 255.
    Format1,
    /// Format 2 (Tables 20, 21): format 1's ranges, up to 65,535 following
    /// each first.
    Format2,
}

/// The working memory each glyph's rows of a charset of the font's own take:
/// its name, and its name and GID in the inverse.
pub(crate) const ROW_BYTES: usize = size_of::<Option<u16>>() + size_of::<(u16, u16)>();

impl Charset {
    /// What the charset is: a predefined one, or the format of the font's
    /// own.
    #[must_use]
    pub const fn format(&self) -> CharsetFormat {
        self.format
    }

    /// How many glyphs the font has, its CharStrings INDEX's count, which
    /// the charset names from GID 0.
    #[must_use]
    pub const fn glyph_count(&self) -> usize {
        self.glyphs
    }

    /// The SID a name-keyed font's charset names glyph `gid` by: 0,
    /// `.notdef`'s, for GID 0. `None` for a glyph the charset leaves
    /// unnamed, for a GID past the last, and in a CIDFont's charset, whose
    /// names are CIDs ([`Charset::cid`]).
    ///
    /// A SID is kept as the charset gives it, one past [`Sid::MAX`] or
    /// naming no string included ([`Fault::SidPastMax`],
    /// [`Fault::NoString`]).
    #[must_use]
    pub fn sid(&self, gid: u16) -> Option<Sid> {
        match self.cid {
            true => None,
            false => self.key(gid).map(Sid::new),
        }
    }

    /// The CID a CIDFont's charset gives glyph `gid`: 0 for GID 0. `None`
    /// for a glyph the charset leaves unnamed, for a GID past the last, and
    /// in a name-keyed font's charset, whose names are SIDs
    /// ([`Charset::sid`]). A CIDFont of a predefined charset
    /// ([`Fault::CidFontPredefinedCharset`]) has its SIDs as its CIDs.
    #[must_use]
    pub fn cid(&self, gid: u16) -> Option<u16> {
        match self.cid {
            true => self.key(gid),
            false => None,
        }
    }

    /// The glyph a name-keyed font's charset names by `sid`, the first
    /// where it names more than one: GID 0 for [`Sid::NOTDEF`]. `None` for
    /// a SID it names no glyph of the font by, and in a CIDFont's charset.
    ///
    /// It's looked up in the inverse the read built, never by a walk of the
    /// charset.
    #[must_use]
    pub fn sid_to_gid(&self, sid: Sid) -> Option<u16> {
        match self.cid {
            true => None,
            false => self.gid(sid.get()),
        }
    }

    /// The glyph a CIDFont's charset gives `cid`, the first where it gives
    /// more than one: GID 0 for CID 0. `None` for a CID it gives no glyph of
    /// the font, and in a name-keyed font's charset.
    ///
    /// It's looked up in the inverse the read built, never by a walk of the
    /// charset.
    #[must_use]
    pub fn cid_to_gid(&self, cid: u16) -> Option<u16> {
        match self.cid {
            true => self.gid(cid),
            false => None,
        }
    }

    /// Glyph `gid`'s name, a SID or a CID.
    fn key(&self, gid: u16) -> Option<u16> {
        if usize::from(gid) >= self.glyphs {
            return None;
        }
        match self.format {
            CharsetFormat::Predefined(predefined) => predefined.sid(gid).map(Sid::get),
            _ => self.keys.get(usize::from(gid)).copied().flatten(),
        }
    }

    /// The first glyph named `key`, a SID or a CID.
    fn gid(&self, key: u16) -> Option<u16> {
        match self.format {
            CharsetFormat::Predefined(predefined) => {
                let gid = predefined.gid(Sid::new(key))?;
                (usize::from(gid) < self.glyphs).then_some(gid)
            }
            _ => {
                let first = self.by_key.partition_point(|&(named, _)| named < key);
                match self.by_key.get(first) {
                    Some(&(named, gid)) if named == key => Some(gid),
                    _ => None,
                }
            }
        }
    }

    /// How many glyphs it names, `.notdef` among them.
    fn named(&self) -> usize {
        match self.format {
            CharsetFormat::Predefined(predefined) => {
                self.glyphs.min(usize::from(predefined.glyph_count()))
            }
            _ => self.by_key.len(),
        }
    }

    /// The working memory it holds: [`ROW_BYTES`] a glyph for a charset of
    /// the font's own, none for a predefined one.
    pub(super) const fn held(&self) -> usize {
        match self.format {
            CharsetFormat::Predefined(_) => 0,
            _ => self.glyphs * ROW_BYTES,
        }
    }

    /// Reads the charset `top`, a font's Top DICT, gives (§13), for a font of
    /// `glyphs` glyphs, a CIDFont's where `cid` is, the set's String INDEX
    /// holding `strings` strings, by `reading`.
    ///
    /// A predefined charset takes nothing from the data, and no work nor
    /// memory. For one of the font's own, it charges `budget` a unit of work
    /// for its format, one for each entry of format 0 or range of formats 1
    /// and 2, before it reads it, and a unit and [`ROW_BYTES`] of working
    /// memory for each glyph's rows, before they're allocated; then
    /// ⌈log2 n⌉ units for each of the inverse's n rows, before it's sorted,
    /// in place. It holds what it charged, and a call that fails leaves it
    /// to its caller to give back.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn read<S: Sink<Fault>>(
        data: &[u8],
        top: &Dict<'_>,
        glyphs: usize,
        cid: bool,
        strings: usize,
        reading: Reading,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Charset, Error> {
        // The read held the operand to an integer of 0 or more; without it,
        // its default is 0, ISOAdobe, and one set aside is an error.
        let operand = offset_operand(top, Operator::Charset)?.unwrap_or(0);
        let names = Names {
            cid,
            cid_count: top.integer(Operator::CidCount).unwrap_or(0),
            strings,
        };
        let predefined = usize::try_from(operand)
            .ok()
            .and_then(PredefinedCharset::from_id);
        if let Some(predefined) = predefined {
            let place = top.entry(Operator::Charset).unwrap_or(top.place());
            return Charset::predefined(predefined, place, glyphs, names, reading, faults);
        }
        let start = offset_in(data, operand, top, Operator::Charset)?;
        budget.charge_work(1)?;
        let Some(&format) = data.get(start) else {
            return Err(truncated(start));
        };
        let (format, size) = match format {
            0 => (CharsetFormat::Format0, 2),
            1 => (CharsetFormat::Format1, 3),
            2 => (CharsetFormat::Format2, 4),
            _ => return Err(malformed(start, Malformed::Format(format))),
        };
        // The font has 65,535 glyphs at the most, a Card16's count: no
        // overflow.
        budget.charge_work(glyphs as u64)?;
        budget.charge_working(glyphs * ROW_BYTES)?;
        let mut keys = vec![None; glyphs];
        let mut by_key = Vec::with_capacity(glyphs);
        // `.notdef`, GID 0, is named 0 and listed in no charset (§11).
        if let Some(notdef) = keys.first_mut() {
            *notdef = Some(0);
            by_key.push((0, 0));
        }
        let runs = Runs {
            data,
            at: start + 1,
            size,
            gid: 1,
            glyphs,
            trimmed: reading == Reading::Pdfium,
        };
        for run in runs.clone() {
            budget.charge_work(1)?;
            let run = run?;
            let place = place(run.at);
            if run.gid + run.count > glyphs {
                faults.fault(place, Fault::CharsetLong);
            }
            if run.past_max(glyphs) {
                faults.fault(place, Fault::CharsetRange);
            }
            for (gid, key) in run.named(glyphs) {
                // Each GID is below the glyph count, a Card16's, and each
                // pushed once, so neither the table nor the inverse grows.
                if let (Some(slot), Ok(gid)) = (keys.get_mut(gid), u16::try_from(gid)) {
                    *slot = Some(key);
                    by_key.push((key, gid));
                }
            }
        }
        let rows = by_key.len();
        let log2 = rows.next_power_of_two().trailing_zeros();
        budget.charge_work(rows as u64 * u64::from(log2))?;
        // In place, so nothing is allocated that the budget doesn't count;
        // the rows are distinct, so the order is the same however it sorts.
        by_key.sort_unstable();
        let charset = Charset {
            format,
            cid,
            glyphs,
            keys,
            by_key,
        };
        // A fault-only walk of what the first read, skipped where the sink
        // wants none: each glyph's name held to its kind, and to the inverse.
        // The inverse holds each glyph the walk gives, `.notdef` with them,
        // sorted, so where no name in it is given two glyphs, each glyph is
        // its name's first, and isn't looked up.
        if faults.wants() {
            let repeated = (charset.by_key.windows(2)).any(|rows| rows[0].0 == rows[1].0);
            for run in runs.map_while(Result::ok) {
                for (gid, key) in run.named(glyphs) {
                    let first = match repeated {
                        true => charset.gid(key),
                        false => u16::try_from(gid).ok(),
                    };
                    names.faults(key, gid, first, place(run.at), faults);
                }
            }
        }
        Ok(charset)
    }

    /// A predefined charset, at `place`, the Top DICT's `charset` entry or
    /// the Top DICT, with its faults; refused by [`Reading::Pdfium`] where it
    /// names fewer glyphs than the font has ([`Error::CharsetShort`]), its
    /// faults told first.
    fn predefined<S: Sink<Fault>>(
        predefined: PredefinedCharset,
        place: Place,
        glyphs: usize,
        names: Names,
        reading: Reading,
        faults: &mut S,
    ) -> Result<Charset, Error> {
        if names.cid {
            faults.fault(place, Fault::CidFontPredefinedCharset);
        }
        let named = usize::from(predefined.glyph_count());
        if glyphs > named {
            faults.fault(place, Fault::CharsetShort { named, glyphs });
            // PDFium loads no program of such a font, as of chromium/8152
            // (`program-cff-keys-isoadobe-230`, `-expert-167`,
            // `-expertsubset-88`, `-cid-isoadobe-230`).
            if reading == Reading::Pdfium {
                return Err(Error::CharsetShort {
                    place,
                    named,
                    glyphs,
                });
            }
        }
        // A fault-only walk: a CIDFont's CIDs, the charset's SIDs, held to
        // its CIDCount. Its names are each a glyph's, and standard strings.
        if names.cid && faults.wants() {
            let gids = (1..glyphs.min(named)).filter_map(|gid| u16::try_from(gid).ok());
            for gid in gids {
                if let Some(cid) = predefined.sid(gid) {
                    names.faults(cid.get(), usize::from(gid), Some(gid), place, faults);
                }
            }
        }
        Ok(Charset {
            format: CharsetFormat::Predefined(predefined),
            cid: names.cid,
            glyphs,
            keys: Vec::new(),
            by_key: Vec::new(),
        })
    }
}

/// Its format, whether its names are CIDs, and its counts: not its tables.
impl fmt::Debug for Charset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Charset")
            .field("format", &self.format)
            .field("cid", &self.cid)
            .field("glyphs", &self.glyphs)
            .field("named", &self.named())
            .finish()
    }
}

/// What a glyph's name is held to: a SID, to the strings it may name; a
/// CID, to the CIDFont's CIDCount.
#[derive(Clone, Copy)]
struct Names {
    /// Whether the names are CIDs.
    cid: bool,
    /// A CIDFont's CIDCount (Table 10).
    cid_count: i32,
    /// How many strings the set's String INDEX holds.
    strings: usize,
}

impl Names {
    /// Gives glyph `gid`'s name's faults, at `place`: `key`, whose first
    /// glyph is `first`.
    fn faults<S: Sink<Fault>>(
        self,
        key: u16,
        gid: usize,
        first: Option<u16>,
        place: Place,
        faults: &mut S,
    ) {
        if self.cid {
            if i32::from(key) >= self.cid_count {
                faults.fault(place, Fault::CidPastCount(key));
            }
        } else {
            let sid = Sid::new(key);
            if sid > Sid::MAX {
                faults.fault(place, Fault::SidPastMax(sid));
            }
            let index = sid.string_index();
            if index.is_some_and(|index| usize::from(index) >= self.strings) {
                faults.fault(place, Fault::NoString(sid));
            }
        }
        if first.is_some_and(|first| usize::from(first) < gid) {
            faults.fault(place, Fault::RepeatedGlyph(key));
        }
    }
}

/// The runs of glyphs a charset of the font's own names, in GID order, from
/// GID 1 until every glyph is: format 0's entries, of a glyph each, or
/// formats 1's and 2's ranges, each from the glyph after the last the range
/// before it counts; or, `trimmed`, after the last it names, a range past
/// 65,535 ending there ([`Reading::Pdfium`]).
#[derive(Clone)]
struct Runs<'d> {
    /// The data.
    data: &'d [u8],
    /// Where the next run's bytes begin.
    at: usize,
    /// How many bytes a run is: 2, a SID or CID; 3, with a Card8 nLeft; or
    /// 4, with a Card16 nLeft.
    size: usize,
    /// The next run's first GID.
    gid: usize,
    /// The font's glyph count.
    glyphs: usize,
    /// Whether a range past 65,535 ends there, the next run naming the glyph
    /// after its last name, 65,535's.
    trimmed: bool,
}

/// A run of glyphs named in order: its first GID, how many it names, its
/// first's name, and where its bytes begin.
#[derive(Clone, Copy)]
struct Run {
    gid: usize,
    count: usize,
    key: u16,
    at: usize,
}

impl Run {
    /// How many of its glyphs the font has.
    fn within(self, glyphs: usize) -> usize {
        self.count.min(glyphs.saturating_sub(self.gid))
    }

    /// Each of its glyphs the font has whose name is no more than 65,535,
    /// with it.
    fn named(self, glyphs: usize) -> impl Iterator<Item = (usize, u16)> {
        let keys = self.key..=u16::MAX;
        (self.gid..).zip(keys).take(self.within(glyphs))
    }

    /// Whether it would name one of its glyphs the font has past 65,535,
    /// the last name a Card16 holds.
    fn past_max(self, glyphs: usize) -> bool {
        usize::from(self.key) + self.within(glyphs) > 1 << 16
    }
}

impl Iterator for Runs<'_> {
    type Item = Result<Run, Error>;

    fn next(&mut self) -> Option<Result<Run, Error>> {
        if self.gid >= self.glyphs {
            return None;
        }
        let bytes = (self.data.get(self.at..)).and_then(|rest| rest.get(..self.size));
        let Some((&[high, low], left)) = bytes.and_then(<[u8]>::split_first_chunk::<2>) else {
            // Nothing after the data's end: the runs end with the error.
            self.gid = self.glyphs;
            return Some(Err(truncated(self.at)));
        };
        // nLeft, a Card8 or a Card16, big-endian; none in format 0.
        let left = (left.iter()).fold(0, |left, &byte| left << 8 | usize::from(byte));
        let run = Run {
            gid: self.gid,
            count: left + 1,
            key: u16::from_be_bytes([high, low]),
            at: self.at,
        };
        // The run is in the data, so its end is no further than the data's;
        // a GID grows by 65,536 at the most a run, from below 65,536, and by
        // one at the least: a name is 65,535 at the most.
        self.at += self.size;
        self.gid += match self.trimmed {
            // PDFium names the glyph after a range's name 65,535 by the next
            // range's first, as of chromium/8152
            // (`program-cff-keys-charset1-past-max`, `-charset2-past-max`,
            // `-cid-charset1-past-max`).
            true => run.count.min((1 << 16) - usize::from(run.key)),
            false => run.count,
        };
        Some(Ok(run))
    }
}

/// The place `offset` in the charset.
const fn place(offset: usize) -> Place {
    Place::new(Structure::Charset, offset)
}

/// The data ending inside the charset, at `offset`.
const fn truncated(offset: usize) -> Error {
    Error::Truncated {
        place: place(offset),
    }
}

/// The charset malformed at `offset`.
const fn malformed(offset: usize, why: Malformed) -> Error {
    Error::Malformed {
        place: place(offset),
        why,
    }
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::fixture::{
        self, Font as Built, FontAt, charset_0, charset_1, charset_2, entry, int5,
    };
    use crate::limits::{Exhausted, Limits};
    use crate::{Font, FontSet};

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

    /// Reads `data`'s first font under the default limits, giving its
    /// faults.
    fn faulty(data: &[u8]) -> (Font<'_>, Vec<(Place, Fault)>) {
        let (font, faults, _) = read_font(data, Limits::DEFAULT);
        (font.unwrap(), faults)
    }

    /// The default name-keyed font of `glyphs` glyphs, its set holding a
    /// fourth string, `Fixture.alt`, SID 394; with `charset`, by offset, and
    /// `top` after its Top DICT's own entries.
    fn named(glyphs: usize, charset: Option<Vec<u8>>, top: Vec<Vec<u8>>) -> FontAt {
        let mut font = Built {
            charstrings: vec![vec![14]; glyphs],
            charset,
            ..Built::default()
        };
        font.set.strings.push(b"Fixture.alt".to_vec());
        font.top.extend(top);
        font.build()
    }

    /// The default CIDFont of `glyphs` glyphs, each taking its first Font
    /// DICT, its CIDCount `cid_count`, with `charset`, by offset.
    fn cid(glyphs: usize, cid_count: i32, charset: Option<Vec<u8>>) -> FontAt {
        let mut font = Built::cid();
        font.charstrings = vec![vec![14]; glyphs];
        font.top[1] = entry(&[cid_count], Operator::CidCount);
        font.charset = charset;
        let sentinel = u16::try_from(glyphs).unwrap();
        font.cid.as_mut().unwrap().fd_select = Some(fixture::fd_select_3(&[(0, 0)], sentinel));
        font.build()
    }

    /// The place `offset` bytes into `built`'s charset.
    fn in_charset(built: &FontAt, offset: usize) -> Place {
        place(built.charset.unwrap() + offset)
    }

    /// The working memory a font holds but for its charset's.
    fn dicts_held(font: &Font<'_>) -> usize {
        font.held() - font.charset().held()
    }

    /// Each glyph's name as `charset` gives it, from GID 0 to one past the
    /// last.
    fn keys(charset: &Charset) -> Vec<Option<u16>> {
        let gids = 0..=u16::try_from(charset.glyph_count()).unwrap();
        gids.map(|gid| charset.sid(gid).map(Sid::get).or(charset.cid(gid)))
            .collect()
    }

    /// A, B, C, the set's own `Fixture.alt`, and a.
    const SIDS: [u16; 5] = [34, 35, 36, 394, 66];

    /// Formats 0, 1 and 2 name a name-keyed font's glyphs the same, each
    /// glyph by its SID and each SID by its glyph, and hold a table's rows a
    /// glyph.
    #[test]
    fn each_format_names_a_name_keyed_fonts_glyphs_the_same() {
        let charsets = [
            (CharsetFormat::Format0, charset_0(&SIDS)),
            (
                CharsetFormat::Format1,
                charset_1(&[(34, 2), (394, 0), (66, 0)]),
            ),
            (
                CharsetFormat::Format2,
                charset_2(&[(34, 2), (394, 0), (66, 0)]),
            ),
        ];
        for (format, bytes) in charsets {
            let built = named(6, Some(bytes), Vec::new());
            let font = clean(&built.data);
            let charset = font.charset();
            assert_eq!((charset.format(), charset.glyph_count()), (format, 6));
            let mut expected = vec![Some(0)];
            expected.extend(SIDS.map(Some));
            expected.push(None);
            assert_eq!(keys(charset), expected, "{format:?}");
            for (gid, sid) in (1..).zip(SIDS) {
                assert_eq!(charset.sid_to_gid(Sid::new(sid)), Some(gid));
                assert_eq!((charset.cid(gid), charset.cid_to_gid(sid)), (None, None));
            }
            assert_eq!(charset.sid_to_gid(Sid::NOTDEF), Some(0));
            assert_eq!(charset.sid_to_gid(Sid::new(37)), None);
            assert_eq!(charset.sid_to_gid(Sid::new(u16::MAX)), None);
            let names: Vec<Option<&[u8]>> = (0..7).map(|gid| font.glyph_name(gid)).collect();
            assert_eq!(
                names,
                [
                    Some(&b".notdef"[..]),
                    Some(b"A"),
                    Some(b"B"),
                    Some(b"C"),
                    Some(b"Fixture.alt"),
                    Some(b"a"),
                    None
                ]
            );
            let private = font.private(0).unwrap();
            let dicts = font.top_dict().held() + private.held();
            assert_eq!(font.held(), dicts + 6 * ROW_BYTES);
        }
    }

    /// CIDs from 7 to 8,000.
    const CIDS: [u16; 5] = [1000, 1001, 1002, 7, 8000];

    /// Formats 0, 1 and 2 give a CIDFont's glyphs the same CIDs, and no
    /// glyph a SID or a name.
    #[test]
    fn each_format_gives_a_cid_fonts_glyphs_the_same_cids() {
        let charsets = [
            (CharsetFormat::Format0, charset_0(&CIDS)),
            (
                CharsetFormat::Format1,
                charset_1(&[(1000, 2), (7, 0), (8000, 0)]),
            ),
            (
                CharsetFormat::Format2,
                charset_2(&[(1000, 2), (7, 0), (8000, 0)]),
            ),
        ];
        for (format, bytes) in charsets {
            let built = cid(6, 8720, Some(bytes));
            let font = clean(&built.data);
            let charset = font.charset();
            assert_eq!(charset.format(), format);
            let mut expected = vec![Some(0)];
            expected.extend(CIDS.map(Some));
            expected.push(None);
            assert_eq!(keys(charset), expected, "{format:?}");
            for (gid, cid) in (1..).zip(CIDS) {
                assert_eq!(charset.cid_to_gid(cid), Some(gid));
                assert_eq!(charset.sid(gid), None);
                assert_eq!(charset.sid_to_gid(Sid::new(cid)), None);
                assert_eq!(font.glyph_name(gid), None);
            }
            assert_eq!(charset.cid_to_gid(0), Some(0));
            assert_eq!(charset.cid_to_gid(1003), None);
            assert_eq!(font.held(), dicts_held(&font) + 6 * ROW_BYTES);
        }
    }

    /// A last range that names glyphs past the font's: the excess is set
    /// aside, and its names give no glyph.
    #[test]
    fn a_range_past_the_glyphs_has_its_excess_set_aside() {
        for (bytes, size) in [
            (charset_1(&[(34, 1), (66, 5)]), 3),
            (charset_2(&[(34, 1), (66, 5)]), 4),
        ] {
            let built = named(4, Some(bytes), Vec::new());
            let (font, faults) = faulty(&built.data);
            let range = in_charset(&built, 1 + size);
            assert_eq!(faults, [(range, Fault::CharsetLong)]);
            let charset = font.charset();
            assert_eq!(keys(charset), [Some(0), Some(34), Some(35), Some(66), None]);
            assert_eq!(charset.sid_to_gid(Sid::new(66)), Some(3));
            assert_eq!(charset.sid_to_gid(Sid::new(67)), None);
            assert_eq!(font.held(), dicts_held(&font) + 4 * ROW_BYTES);
        }
    }

    /// A range from CID 65,530 of ten glyphs names six, up to 65,535, and
    /// leaves four unnamed, still counting them, so the next range names
    /// the glyphs after them; and a range of the font's last glyph that
    /// would run past 65,535 past the glyphs is long, not past 65,535.
    #[test]
    fn a_range_past_65535_leaves_its_glyphs_past_it_unnamed() {
        for (bytes, size) in [
            (charset_1(&[(65_530, 9), (100, 1)]), 3),
            (charset_2(&[(65_530, 9), (100, 1)]), 4),
        ] {
            let built = cid(13, 65_536, Some(bytes));
            let (font, faults) = faulty(&built.data);
            assert_eq!(faults, [(in_charset(&built, 1), Fault::CharsetRange)]);
            let charset = font.charset();
            let mut expected = vec![Some(0)];
            expected.extend((65_530..=65_535).map(Some));
            expected.extend([None; 4]);
            expected.extend([Some(100), Some(101), None]);
            assert_eq!(keys(charset), expected, "range size {size}");
            assert_eq!(charset.cid_to_gid(65_535), Some(6));
            assert_eq!(charset.cid_to_gid(100), Some(11));
            assert_eq!(charset.cid_to_gid(4), None, "65,540 doesn't wrap to 4");
        }
        let built = cid(3, 65_536, Some(charset_2(&[(1, 0), (65_535, 2)])));
        let (font, faults) = faulty(&built.data);
        assert_eq!(faults, [(in_charset(&built, 1 + 4), Fault::CharsetLong)]);
        assert_eq!(keys(font.charset()), [Some(0), Some(1), Some(65_535), None]);
    }

    /// Read as PDFium reads it, a range past 65,535 ends there, and the next
    /// range names the glyph after its last name, 65,535's, with the same
    /// fault, the next ranges' faults and work its own: so the probes'
    /// charsets (`program-cff-keys-charset1-past-max`, `-charset2-past-max`,
    /// `-cid-charset1-past-max`), a range of four from 65,534, then two,
    /// then two, name the glyphs as PDFium does, as of chromium/8152.
    #[test]
    fn pdfium_ends_a_range_past_65535_there() {
        let read = |data: &[u8], reading: Reading| {
            let mut budget = Budget::new(Limits::DEFAULT);
            let mut faults = Vec::new();
            let set = FontSet::read(data, &mut budget, &mut faults).unwrap();
            let font = set.font_as(0, reading, &mut budget, &mut faults).unwrap();
            let charset = keys(font.charset());
            (charset, faults, budget.work_used())
        };
        for (bytes, size) in [
            (charset_1(&[(65_534, 3), (34, 1), (66, 1)]), 3),
            (charset_2(&[(65_534, 3), (34, 1), (66, 1)]), 4),
        ] {
            for built in [
                named(7, Some(bytes.clone()), Vec::new()),
                cid(7, 65_536, Some(bytes.clone())),
            ] {
                // A name-keyed font's SIDs past 64,999 are faults of their own.
                let past = (in_charset(&built, 1), Fault::CharsetRange);
                let (strict, faults, strict_work) = read(&built.data, Reading::Strict);
                assert_eq!(faults.first(), Some(&past), "range size {size}");
                let first = [Some(0), Some(65_534), Some(65_535)];
                let expected = [&first[..], &[None, None, Some(34), Some(35), None]].concat();
                assert_eq!(strict, expected, "range size {size}");
                let (pdfium, pdfium_faults, pdfium_work) = read(&built.data, Reading::Pdfium);
                assert_eq!(pdfium_faults, faults, "range size {size}");
                let next = [Some(34), Some(35), Some(66), Some(67), None];
                assert_eq!(pdfium, [&first[..], &next].concat(), "range size {size}");
                // A unit for the third range, and ⌈log2 7⌉ for each of the two
                // more rows the inverse sorts, of seven where the strict
                // reading's five took as many.
                assert_eq!(pdfium_work, strict_work + 1 + 2 * 3, "range size {size}");
            }
        }
        // A range that ends at 65,535 exactly is read alike.
        let built = named(4, Some(charset_1(&[(65_533, 2)])), Vec::new());
        let (strict, _, _) = read(&built.data, Reading::Strict);
        assert_eq!(read(&built.data, Reading::Pdfium).0, strict);
    }

    /// Read as PDFium reads it, a font whose predefined charset names fewer
    /// glyphs than it has is refused, after the fault the strict reading
    /// tells, as PDFium loads no program of it, as of chromium/8152
    /// (`program-cff-keys-isoadobe-230`, `-expert-167`, `-expertsubset-88`,
    /// `-cid-isoadobe-230`); with one fewer, it's read.
    #[test]
    fn pdfium_refuses_a_predefined_charset_short_of_the_glyphs() {
        let by_id = |id: i32| vec![entry(&[id], Operator::Charset)];
        let fonts = [
            (named(230, None, Vec::new()), 229, None),
            (named(167, None, by_id(1)), 166, Some(5)),
            (named(88, None, by_id(2)), 87, Some(5)),
            (cid(230, 65_536, None), 229, None),
        ];
        for (built, named, entry) in fonts {
            let glyphs = named + 1;
            let at = match entry {
                Some(entry) => Place::new(Structure::TopDictIndex, built.top_entries[entry]),
                None => Place::new(Structure::TopDictIndex, built.top),
            };
            let mut budget = Budget::new(Limits::DEFAULT);
            let mut faults = Vec::new();
            let set = FontSet::read(&built.data, &mut budget, &mut faults).unwrap();
            let font = set.font_as(0, Reading::Pdfium, &mut budget, &mut faults);
            let refused = Error::CharsetShort {
                place: at,
                named,
                glyphs,
            };
            assert_eq!(font.unwrap_err(), refused);
            let short = (at, Fault::CharsetShort { named, glyphs });
            assert_eq!(faults.last(), Some(&short), "{glyphs}");
            let (strict, strict_faults, _) = read_font(&built.data, Limits::DEFAULT);
            assert!(strict.is_ok() && strict_faults.starts_with(&faults));
        }
        for built in [
            named(229, None, Vec::new()),
            named(166, None, by_id(1)),
            named(87, None, by_id(2)),
        ] {
            let mut budget = Budget::new(Limits::DEFAULT);
            let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
            assert!(set.font_as(0, Reading::Pdfium, &mut budget, ()).is_ok());
        }
    }

    /// A predefined charset of fewer glyphs than it names is no fault, and
    /// one of more names those it has, with a fault, the rest unnamed;
    /// either holds no table, and gives no glyph past the font's.
    #[test]
    fn a_predefined_charset_names_the_fonts_glyphs_it_names() {
        let subset = PredefinedCharset::ExpertSubset;
        let fewer = named(10, None, vec![entry(&[2], Operator::Charset)]);
        let font = clean(&fewer.data);
        let charset = font.charset();
        assert_eq!(charset.format(), CharsetFormat::Predefined(subset));
        for gid in 0..10 {
            assert_eq!(charset.sid(gid), subset.sid(gid));
            assert_eq!(charset.sid_to_gid(subset.sid(gid).unwrap()), Some(gid));
        }
        assert_eq!(charset.sid(10), None);
        assert_eq!(charset.sid_to_gid(subset.sid(10).unwrap()), None);
        assert_eq!(font.glyph_name(2), subset.sid(2).unwrap().standard());
        assert_eq!(font.held(), dicts_held(&font));
        assert_eq!(font.charset().held(), 0);

        let more = named(90, None, vec![entry(&[2], Operator::Charset)]);
        let (font, faults) = faulty(&more.data);
        let at = Place::new(Structure::TopDictIndex, more.top_entries[5]);
        let short = Fault::CharsetShort {
            named: 87,
            glyphs: 90,
        };
        assert_eq!(faults, [(at, short)]);
        let charset = font.charset();
        assert_eq!(charset.sid(86), subset.sid(86));
        assert_eq!((charset.sid(87), charset.sid(89)), (None, None));
        assert_eq!(font.glyph_name(87), None);

        // ISOAdobe by default: 229 glyphs read clean, 230 not, the fault at
        // the Top DICT, which has no charset operator.
        for (glyphs, expected) in [(229, Vec::new()), (230, vec![()])] {
            let built = named(glyphs, None, Vec::new());
            let (font, faults) = faulty(&built.data);
            let at = Place::new(Structure::TopDictIndex, built.top);
            let short = Fault::CharsetShort { named: 229, glyphs };
            let expected: Vec<(Place, Fault)> = expected.iter().map(|()| (at, short)).collect();
            assert_eq!(faults, expected);
            let iso_adobe = PredefinedCharset::IsoAdobe;
            assert_eq!(
                font.charset().format(),
                CharsetFormat::Predefined(iso_adobe)
            );
            assert_eq!(font.charset().sid(228), Some(Sid::new(228)));
            assert_eq!(font.charset().sid(229), None);
        }
        let expert = named(166, None, vec![entry(&[1], Operator::Charset)]);
        let _ = clean(&expert.data);
    }

    /// Two glyphs given one CID, as some CIDFonts give them: the glyph of
    /// the CID is the first, and the later is a fault, still named by it.
    #[test]
    fn two_glyphs_of_one_cid_give_the_lower_gid() {
        let built = cid(4, 8720, Some(charset_0(&[5, 2, 5])));
        let (font, faults) = faulty(&built.data);
        let later = in_charset(&built, 1 + 4);
        assert_eq!(faults, [(later, Fault::RepeatedGlyph(5))]);
        let charset = font.charset();
        assert_eq!(keys(charset), [Some(0), Some(5), Some(2), Some(5), None]);
        assert_eq!(charset.cid_to_gid(5), Some(1));
        assert_eq!(charset.cid_to_gid(2), Some(2));
        // In ranges, the later range is the fault's place: CIDs 4 and 5,
        // then 3 and 4.
        let built = cid(5, 8720, Some(charset_1(&[(4, 1), (3, 1)])));
        let (font, faults) = faulty(&built.data);
        let later = in_charset(&built, 1 + 3);
        assert_eq!(faults, [(later, Fault::RepeatedGlyph(4))]);
        let charset = font.charset();
        assert_eq!(
            keys(charset),
            [Some(0), Some(4), Some(5), Some(3), Some(4), None]
        );
        assert_eq!(
            (charset.cid_to_gid(4), charset.cid_to_gid(3)),
            (Some(1), Some(3))
        );
    }

    /// `.notdef`'s SID, 0, at GID 5 too: GID 0 is still the glyph SID 0
    /// names, and glyph 5 is named `.notdef`, with a fault.
    #[test]
    fn notdefs_sid_at_gid_5_is_a_repeated_glyph() {
        let built = named(6, Some(charset_0(&[34, 35, 36, 37, 0])), Vec::new());
        let (font, faults) = faulty(&built.data);
        let at = in_charset(&built, 1 + 8);
        assert_eq!(faults, [(at, Fault::RepeatedGlyph(0))]);
        let charset = font.charset();
        assert_eq!(charset.sid(5), Some(Sid::NOTDEF));
        assert_eq!(charset.sid_to_gid(Sid::NOTDEF), Some(0));
        assert_eq!(font.glyph_name(5), Some(&b".notdef"[..]));
        // At GID 1 of a font of no other glyph: every name is `.notdef`'s.
        let built = named(2, Some(charset_0(&[0])), Vec::new());
        let (_, faults) = faulty(&built.data);
        assert_eq!(faults, [(in_charset(&built, 1), Fault::RepeatedGlyph(0))]);
    }

    /// A CIDFont with no charset operator takes ISOAdobe's SIDs as its
    /// CIDs, and so does one of a predefined charset's ID, with a fault at
    /// the Top DICT or at the entry.
    #[test]
    fn a_cid_fonts_predefined_charset_is_read_as_given() {
        let absent = cid(4, 8720, None);
        let (font, faults) = faulty(&absent.data);
        let top = Place::new(Structure::TopDictIndex, absent.top);
        assert_eq!(faults, [(top, Fault::CidFontPredefinedCharset)]);
        let charset = font.charset();
        let iso_adobe = PredefinedCharset::IsoAdobe;
        assert_eq!(charset.format(), CharsetFormat::Predefined(iso_adobe));
        assert_eq!(keys(charset), [Some(0), Some(1), Some(2), Some(3), None]);
        assert_eq!(charset.cid_to_gid(3), Some(3));
        assert_eq!(
            (charset.sid(1), charset.sid_to_gid(Sid::new(1))),
            (None, None)
        );
        assert_eq!(font.charset().held(), 0);

        let mut font = Built::cid();
        font.charset = None;
        font.top[1] = entry(&[8720], Operator::CidCount);
        font.top.push(entry(&[2], Operator::Charset));
        let given = font.build();
        let (font, faults) = faulty(&given.data);
        let at = Place::new(Structure::TopDictIndex, given.top_entries[3]);
        assert_eq!(faults, [(at, Fault::CidFontPredefinedCharset)]);
        let subset = PredefinedCharset::ExpertSubset;
        assert_eq!(font.charset().cid(3), subset.sid(3).map(Sid::get));
        // Its CIDs are held to its CIDCount, as any CIDFont's.
        let mut small = Built::cid();
        small.charset = None;
        small.top[1] = entry(&[2], Operator::CidCount);
        let small = small.build();
        let (_, faults) = faulty(&small.data);
        let top = Place::new(Structure::TopDictIndex, small.top);
        assert_eq!(
            faults,
            [
                (top, Fault::CidFontPredefinedCharset),
                (top, Fault::CidPastCount(2)),
                (top, Fault::CidPastCount(3)),
            ]
        );
    }

    /// A CID is no SID: 65,000 draws no SID fault where the CIDFont's
    /// CIDCount takes it, and a fault of its own where it doesn't; a
    /// name-keyed font's SID 65,000 and 395 draw the SID faults.
    #[test]
    fn a_cid_is_held_to_the_cid_count_and_a_sid_to_the_strings() {
        let built = cid(4, 65_001, Some(charset_0(&[65_000, 1, 2])));
        let font = clean(&built.data);
        assert_eq!(font.charset().cid_to_gid(65_000), Some(1));
        let built = cid(4, 65_000, Some(charset_0(&[65_000, 1, 2])));
        let (_, faults) = faulty(&built.data);
        let at = in_charset(&built, 1);
        assert_eq!(faults, [(at, Fault::CidPastCount(65_000))]);
        // CIDCount's default, 8,720.
        let mut font = Built::cid();
        font.top.remove(1);
        font.charset = Some(charset_0(&[8719, 8720, 2]));
        let built = font.build();
        let (_, faults) = faulty(&built.data);
        let at = in_charset(&built, 1 + 2);
        assert_eq!(faults, [(at, Fault::CidPastCount(8720))]);

        let built = named(4, Some(charset_0(&[65_000, 395, 394])), Vec::new());
        let (font, faults) = faulty(&built.data);
        let (first, second) = (in_charset(&built, 1), in_charset(&built, 3));
        assert_eq!(
            faults,
            [
                (first, Fault::SidPastMax(Sid::new(65_000))),
                (first, Fault::NoString(Sid::new(65_000))),
                (second, Fault::NoString(Sid::new(395))),
            ]
        );
        let charset = font.charset();
        assert_eq!(charset.sid(1), Some(Sid::new(65_000)));
        assert_eq!(charset.sid_to_gid(Sid::new(395)), Some(2));
        assert_eq!((font.glyph_name(1), font.glyph_name(2)), (None, None));
        assert_eq!(font.glyph_name(3), Some(&b"Fixture.alt"[..]));
        // 64,999, the last SID of a string (Table 2), is no SID past it.
        let built = named(4, Some(charset_0(&[64_999, 395, 394])), Vec::new());
        let (font, faults) = faulty(&built.data);
        let (first, second) = (in_charset(&built, 1), in_charset(&built, 3));
        assert_eq!(
            faults,
            [
                (first, Fault::NoString(Sid::MAX)),
                (second, Fault::NoString(Sid::new(395))),
            ]
        );
        assert_eq!(font.charset().sid_to_gid(Sid::MAX), Some(1));
    }

    /// A charset of the font's own charges a unit for its format, one for
    /// each entry or range, one for each glyph's rows, and ⌈log2 n⌉ for
    /// each of the inverse's n rows; a predefined one, nothing.
    #[test]
    fn a_charset_charges_its_format_entries_rows_and_sort() {
        let work = |built: FontAt| {
            let (font, _, budget) = read_font(&built.data, Limits::DEFAULT);
            let _ = font.unwrap();
            budget.work_used()
        };
        let absent = work(named(6, None, Vec::new()));
        // The Top DICT's entry: five bytes of offset, its operator and its
        // operand kept.
        let entry = 5 + 1 + 1;
        let zero = work(named(6, Some(charset_0(&SIDS)), Vec::new()));
        assert_eq!(zero - absent, entry + 1 + 5 + 6 + 6 * 3);
        let ranges = charset_2(&[(34, 2), (394, 0), (66, 0)]);
        let two = work(named(6, Some(ranges), Vec::new()));
        assert_eq!(two - absent, entry + 1 + 3 + 6 + 6 * 3);
        // Its entry's two bytes and its operand kept, and nothing else.
        let predefined = work(named(
            6,
            None,
            vec![fixture::entry(&[0], Operator::Charset)],
        ));
        assert_eq!(predefined - absent, 3);
        // A charset of the one glyph `.notdef`: its format, a row, and no
        // range or sort.
        let one = work(named(1, Some(charset_1(&[])), Vec::new()));
        assert_eq!(one - work(named(1, None, Vec::new())), entry + 1 + 1);
    }

    /// The work and the memory a font of a charset of its own takes are
    /// limits it reads at; and one byte short of its memory, the charset's
    /// tables are refused, the last charge of the read, and what was charged
    /// given back.
    #[test]
    fn the_tables_charge_reaches_working() {
        let built = cid(6, 8720, Some(charset_0(&CIDS)));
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
        let rows = 6 * ROW_BYTES;
        let refused = Exhausted::Working {
            used: held - rows,
            requested: rows,
            limit: held - 1,
        };
        assert_eq!(font.unwrap_err(), Error::Exhausted(refused));
        assert_eq!(budget.working_used(), 0);
    }

    /// Each error of a charset's, at its place, and what the read charged
    /// given back.
    #[test]
    fn a_charsets_errors_are_at_their_places() {
        let set_int5 = |data: &mut Vec<u8>, at: usize, value: usize| {
            data[at..at + 5].copy_from_slice(&int5(i32::try_from(value).unwrap()));
        };
        let mut cases: Vec<(Vec<u8>, Error)> = Vec::new();
        let format_3 = named(
            6,
            Some([&[3][..], &charset_0(&SIDS)[1..]].concat()),
            Vec::new(),
        );
        let why = Malformed::Format(3);
        let at = in_charset(&format_3, 0);
        cases.push((format_3.data, Error::Malformed { place: at, why }));

        // Its offset past the data, and at its end, where the format byte
        // would be. A name-keyed font's charset is its last structure.
        let built = named(6, Some(charset_0(&SIDS)), Vec::new());
        let len = built.data.len();
        let entry = built.top_entries[5];
        let mut data = built.data.clone();
        set_int5(&mut data, entry, len + 1);
        let at = Place::new(Structure::TopDictIndex, entry);
        let why = Malformed::Offset;
        cases.push((data, Error::Malformed { place: at, why }));
        let mut data = built.data.clone();
        set_int5(&mut data, entry, len);
        cases.push((data, Error::Truncated { place: place(len) }));

        // Format 0's last entry cut, and format 1's and 2's last range.
        let cut = built.data[..len - 1].to_vec();
        let at = in_charset(&built, 1 + 8);
        cases.push((cut, Error::Truncated { place: at }));
        for (bytes, size) in [
            (charset_1(&[(34, 2), (394, 0), (66, 0)]), 3),
            (charset_2(&[(34, 2), (394, 0), (66, 0)]), 4),
        ] {
            let built = named(6, Some(bytes), Vec::new());
            let cut = built.data[..built.data.len() - 1].to_vec();
            let at = in_charset(&built, 1 + 2 * size);
            cases.push((cut, Error::Truncated { place: at }));
        }
        for (data, error) in cases {
            let (font, _, budget) = read_font(&data, Limits::DEFAULT);
            assert_eq!(font.unwrap_err(), error);
            assert_eq!(budget.working_used(), 0, "{error}");
        }
    }

    /// Its `Debug` gives its format, kind and counts: never a name.
    #[test]
    fn its_debug_gives_its_format_and_counts() {
        let built = named(
            6,
            Some(charset_1(&[(34, 2), (394, 0), (66, 0)])),
            Vec::new(),
        );
        let font = clean(&built.data);
        assert_eq!(
            format!("{:?}", font.charset()),
            "Charset { format: Format1, cid: false, glyphs: 6, named: 6 }"
        );
        let built = named(300, None, Vec::new());
        let (font, _) = faulty(&built.data);
        assert_eq!(
            format!("{:?}", font.charset()),
            "Charset { format: Predefined(IsoAdobe), cid: false, glyphs: 300, named: 229 }"
        );
    }

    /// A charset of the font's own holds what it's charged: its table of
    /// names and its inverse, a row of each a glyph, as they're allocated.
    #[test]
    fn a_charsets_charge_is_its_tables() {
        let built = named(6, Some(charset_0(&[34, 394, 66, 67, 68])), Vec::new());
        let font = clean(&built.data);
        let charset = font.charset();
        let tables = charset.keys.capacity() * size_of::<Option<u16>>()
            + charset.by_key.capacity() * size_of::<(u16, u16)>();
        assert_eq!((charset.held(), tables), (6 * 8, 6 * 8));
    }
}
