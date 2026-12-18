//! A font's encoding (Technical Note #5176, §§11, 12): the glyph each of the
//! 256 one-byte codes shows, read once, at the read, by the font's
//! [`Reading`], into a table the encoding holds inline.

use core::num::NonZeroU16;

use super::{Charset, offset_in, offset_operand};
use crate::dict::{Dict, Operator};
use crate::encodings::PredefinedEncoding;
use crate::error::{Error, Malformed};
use crate::fault::{Fault, Place, Sink, Structure};
use crate::limits::Budget;
use crate::reading::Reading;
use crate::strings::Sid;

/// A name-keyed font's encoding (§12): the glyph each of the 256 one-byte
/// codes shows, or none. A CIDFont has no encoding (§18).
///
/// An encoding is one of the two the format predefines
/// ([`EncodingFormat::Predefined`]), which a font names by its ID or, for
/// the Standard Encoding, by having no `Encoding` operator; or one of the
/// font's own, of format 0, a code for each glyph from GID 1, or format 1,
/// ranges of codes in order for the glyphs in order from GID 1, either with
/// supplements, more codes each for a glyph named by its SID. A predefined
/// encoding gives each code a SID, and the code shows the glyph the font's
/// charset names by it; one of the font's own gives each code a glyph (§12,
/// Note 4). No code shows glyph 0, `.notdef`, which is unencoded (§11); and a
/// glyph an encoding doesn't give a code is unencoded.
///
/// It's read once, at the font's read, into a table of each code's glyph,
/// held inline (256 codes, no working memory), so [`Encoding::gid`] is an
/// index whatever the encoding's format. Of a code given two glyphs
/// ([`Fault::RepeatedCode`]), the table keeps the first; read by
/// [`Reading::Pdfium`], the last, a supplement of `.notdef` takes its code's
/// glyph away, and a format 1 encoding of no ranges gives no code a glyph,
/// as that reading's docs say.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Encoding {
    /// Its format, or the predefined encoding it is.
    format: EncodingFormat,
    /// Whether it has supplements.
    supplements: bool,
    /// How many entries its main table writes: format 0's codes, format 1's
    /// ranges; none for a predefined one.
    entries: u8,
    /// Each code's glyph, by code.
    gids: [Option<NonZeroU16>; 256],
}

/// What an encoding is (§12): one of the two predefined ones, or one of the
/// font's own in one of its two formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EncodingFormat {
    /// A predefined encoding (Table 16), which the font names by its ID in
    /// place of an offset, or the Standard Encoding, where it has no
    /// `Encoding` operator.
    Predefined(PredefinedEncoding),
    /// Format 0 (Table 11): each glyph's code, from GID 1.
    Format0,
    /// Format 1 (Tables 12, 13): ranges of codes in order, each its first
    /// and how many follow it, for the glyphs in order from GID 1.
    Format1,
}

impl Encoding {
    /// What the encoding is: a predefined one, or the format of the font's
    /// own.
    #[must_use]
    pub const fn format(&self) -> EncodingFormat {
        self.format
    }

    /// Whether the font's own encoding has supplements (Tables 14, 15), more
    /// codes for glyphs it names by SID; `false` for a predefined one.
    #[must_use]
    pub const fn has_supplements(&self) -> bool {
        self.supplements
    }

    /// How many entries the font's own encoding's main table writes (Tables
    /// 11, 12): format 0's codes, `nCodes`, or format 1's ranges, `nRanges`,
    /// whatever glyphs they give; 0 for a predefined one, which writes none.
    #[must_use]
    pub const fn entries(&self) -> usize {
        self.entries as usize
    }

    /// The glyph `code` shows: its GID, from 1 and below the font's glyph
    /// count, never 0. `None` for a code that shows no glyph, as a code a
    /// predefined encoding doesn't encode, or encodes by a SID the font's
    /// charset names no glyph by, does.
    #[must_use]
    pub const fn gid(&self, code: u8) -> Option<u16> {
        match self.gids[code as usize] {
            Some(gid) => Some(gid.get()),
            None => None,
        }
    }

    /// Reads the encoding `top`, a name-keyed font's Top DICT, gives (§12),
    /// whose codes show the glyphs `charset` names, the set's String INDEX
    /// holding `strings` strings, by `reading`.
    ///
    /// A predefined encoding takes nothing from the data, and a unit of work
    /// for each of its 256 codes, whose glyphs are looked up by SID in
    /// `charset`. One of the font's own charges `budget` a unit for its
    /// format, one for each entry of format 0 or range of format 1, before
    /// it reads them, and one for each code an entry or range gives one of
    /// the font's glyphs, before it's written to the table; then three for
    /// each supplement, a unit a byte, before it reads them; by either
    /// reading. No encoding holds working memory. A call that fails leaves it
    /// to its caller to give back what the font's read charged before it.
    pub(super) fn read<S: Sink<Fault>>(
        data: &[u8],
        top: &Dict<'_>,
        charset: &Charset,
        strings: usize,
        reading: Reading,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Encoding, Error> {
        // The read held the operand to an integer of 0 or more; without it,
        // its default is 0, the Standard Encoding, and one set aside is an
        // error.
        let operand = offset_operand(top, Operator::Encoding)?.unwrap_or(0);
        let predefined = usize::try_from(operand)
            .ok()
            .and_then(PredefinedEncoding::from_id);
        if let Some(predefined) = predefined {
            return Encoding::predefined(predefined, charset, budget);
        }
        let start = offset_in(data, operand, top, Operator::Encoding)?;
        budget.charge_work(1)?;
        let Some(&byte) = data.get(start) else {
            return Err(truncated(start));
        };
        // The high bit says supplements follow the main table (§12).
        let (format, size) = match byte & 0x7F {
            0 => (EncodingFormat::Format0, 1),
            1 => (EncodingFormat::Format1, 2),
            _ => return Err(malformed(start, Malformed::Format(byte))),
        };
        let supplements = byte & 0x80 != 0;
        // The format byte is in the data, so each field after it is no
        // further than one past the data's end.
        let count_at = start + 1;
        let Some(&entries) = data.get(count_at) else {
            return Err(truncated(count_at));
        };
        let mut encoding = Encoding {
            format,
            supplements,
            entries,
            gids: [None; 256],
        };
        // Each code some entry, range or supplement gave a glyph, whatever
        // the reading kept: what tells a code given twice by either alike.
        let mut given = [false; 256];
        let count = usize::from(entries);
        budget.charge_work(count as u64)?;
        let main_at = count_at + 1;
        let main = items(data, main_at, size, count)?;
        let glyphs = charset.glyph_count();
        // Each entry or range codes the glyphs from where the one before it
        // ended, from GID 1 (§11).
        let mut gid = 1;
        let mut past = false;
        for (i, item) in main.chunks_exact(size).enumerate() {
            let at = place(main_at + size * i);
            // Format 0's entry is a code; format 1's range a code and nLeft.
            let (first, count) = match *item {
                [code] => (usize::from(code), 1),
                [first, left] => (usize::from(first), usize::from(left) + 1),
                _ => continue,
            };
            if !past && gid + count > glyphs {
                faults.fault(at, Fault::CodePastGlyphs);
                past = true;
            }
            // The run's glyphs the font has, and the codes they're given
            // within 255.
            let coded = count.min(glyphs.saturating_sub(gid));
            if first + coded > 256 {
                faults.fault(at, Fault::CodeRange);
            }
            let written = coded.min(256 - first);
            budget.charge_work(written as u64)?;
            for k in 0..written {
                // Below 256 and below the glyph count, a Card16's, from 1.
                let (Ok(code), Some(glyph)) = (
                    u8::try_from(first + k),
                    u16::try_from(gid + k).ok().and_then(NonZeroU16::new),
                ) else {
                    continue;
                };
                encoding.give(code, glyph, at, reading, &mut given, faults);
            }
            gid += count;
        }
        if supplements {
            let sups_at = main_at + size * count;
            let Some(&sups) = data.get(sups_at) else {
                return Err(truncated(sups_at));
            };
            let sups = usize::from(sups);
            budget.charge_work(3 * sups as u64)?;
            let first_at = sups_at + 1;
            let (bytes, _) = items(data, first_at, 3, sups)?.as_chunks::<3>();
            for (i, &[code, high, low]) in bytes.iter().enumerate() {
                let at = place(first_at + 3 * i);
                let sid = Sid::new(u16::from_be_bytes([high, low]));
                // A fault-only check, skipped where the sink wants none.
                if faults.wants() {
                    if sid > Sid::MAX {
                        faults.fault(at, Fault::SidPastMax(sid));
                    }
                    let index = sid.string_index();
                    if index.is_some_and(|index| usize::from(index) >= strings) {
                        faults.fault(at, Fault::NoString(sid));
                    }
                }
                // No code shows `.notdef`, GID 0 (§11), which no SID but its
                // own names.
                match charset.sid_to_gid(sid) {
                    Some(gid) => match NonZeroU16::new(gid) {
                        Some(glyph) => encoding.give(code, glyph, at, reading, &mut given, faults),
                        None => encoding.unencode(code, at, sid, reading, faults),
                    },
                    None => faults.fault(at, Fault::UnknownGlyph(sid)),
                }
            }
        }
        // PDFium reads no code of a format 1 encoding of no ranges, as of
        // chromium/8152 (`program-cff-keys-enc1-no-ranges-sup`, whose
        // supplement's code shows nothing): its supplements were read, and
        // their faults told, as the strict reading reads and tells them.
        if reading == Reading::Pdfium && format == EncodingFormat::Format1 && count == 0 {
            encoding.gids = [None; 256];
        }
        Ok(encoding)
    }

    /// A predefined encoding over `charset`: each code's SID's glyph.
    fn predefined(
        predefined: PredefinedEncoding,
        charset: &Charset,
        budget: &mut Budget,
    ) -> Result<Encoding, Error> {
        budget.charge_work(256)?;
        let mut gids = [None; 256];
        for (code, gid) in (0..=u8::MAX).zip(&mut gids) {
            // A code the encoding doesn't encode has `.notdef`'s SID, which
            // names GID 0 or none: unencoded either way, and not looked up.
            let sid = predefined.sid(code);
            *gid = match sid == Sid::NOTDEF {
                true => None,
                false => charset.sid_to_gid(sid).and_then(NonZeroU16::new),
            };
        }
        Ok(Encoding {
            format: EncodingFormat::Predefined(predefined),
            supplements: false,
            entries: 0,
            gids,
        })
    }

    /// Gives `code` glyph `glyph`, where nothing gave it one yet (`given`
    /// says); and where something has (§12 says nothing of a code given
    /// twice), tells [`Fault::RepeatedCode`] at `at` and keeps what it shows,
    /// or by [`Reading::Pdfium`] gives `code` `glyph`, as PDFium shows a code
    /// given twice the glyph given last, as of chromium/8152.
    fn give<S: Sink<Fault>>(
        &mut self,
        code: u8,
        glyph: NonZeroU16,
        at: Place,
        reading: Reading,
        given: &mut [bool; 256],
        faults: &mut S,
    ) {
        let code = usize::from(code);
        if given[code] {
            faults.fault(at, Fault::RepeatedCode(code as u8));
            if reading == Reading::Strict {
                return;
            }
        }
        given[code] = true;
        self.gids[code] = Some(glyph);
    }

    /// A supplement at `at` of `code` and `sid`, `.notdef`'s, which names
    /// GID 0, which no code shows (§11): told as [`Fault::UnknownGlyph`], and
    /// by [`Reading::Pdfium`] taking away the glyph something gave `code`, as
    /// PDFium shows such a code `.notdef`, as of chromium/8152
    /// (`program-cff-keys-sup-notdef`). It gives the code nothing, so a code
    /// given after it is given once more only where something gave it before.
    fn unencode<S: Sink<Fault>>(
        &mut self,
        code: u8,
        at: Place,
        sid: Sid,
        reading: Reading,
        faults: &mut S,
    ) {
        faults.fault(at, Fault::UnknownGlyph(sid));
        if reading == Reading::Pdfium {
            self.gids[usize::from(code)] = None;
        }
    }
}

/// The `count` items of `size` bytes at `at`, each wholly in the data; or
/// [`Error::Truncated`] at the first that isn't.
fn items(data: &[u8], at: usize, size: usize, count: usize) -> Result<&[u8], Error> {
    // `at` is no further than one past the data's end, which an item's size
    // and count, a Card8's, can't take past a `usize`.
    let rest = data.get(at..).unwrap_or(&[]);
    match rest.get(..size * count) {
        Some(items) => Ok(items),
        None => Err(truncated(at + size * (rest.len() / size))),
    }
}

/// The place `offset` in the encoding.
const fn place(offset: usize) -> Place {
    Place::new(Structure::Encoding, offset)
}

/// The data ending inside the encoding, at `offset`.
const fn truncated(offset: usize) -> Error {
    Error::Truncated {
        place: place(offset),
    }
}

/// The encoding malformed at `offset`.
const fn malformed(offset: usize, why: Malformed) -> Error {
    Error::Malformed {
        place: place(offset),
        why,
    }
}

#[cfg(test)]
mod tests {
    use core::mem::size_of;
    use std::format;
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::PredefinedCharset;
    use crate::charstring::Operator as Cs;
    use crate::dict::Number;
    use crate::fixture::charstring::{Form, T, number, program};
    use crate::fixture::{
        Font as Built, FontAt, Operand, Set, charset_0, charset_1, charset_2, encoding_0,
        encoding_1, entry, entry_of, int5, op, supplemented,
    };
    use crate::limits::{Exhausted, Limits};
    use crate::{Font, FontSet, Keying};

    /// Reads `data`'s set, then its first font, on one budget of `limits`:
    /// the font or its error, the faults of both, and the budget after.
    fn read_font(
        data: &[u8],
        limits: Limits,
    ) -> (Result<Font<'_>, Error>, Vec<(Place, Fault)>, Budget) {
        read_as(data, Reading::Strict, limits)
    }

    /// [`read_font`] by `reading`.
    fn read_as(
        data: &[u8],
        reading: Reading,
        limits: Limits,
    ) -> (Result<Font<'_>, Error>, Vec<(Place, Fault)>, Budget) {
        let mut budget = Budget::new(limits);
        let mut faults = Vec::new();
        let set = FontSet::read(data, &mut budget, &mut faults).unwrap();
        let font = set.font_as(0, reading, &mut budget, &mut faults);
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

    /// The default name-keyed font of `glyphs` glyphs, of the ISOAdobe
    /// charset, so that glyph `g` is named by SID `g`; with `encoding`, by
    /// offset, and `top` after its Top DICT's own entries.
    fn named(glyphs: usize, encoding: Option<Vec<u8>>, top: Vec<Vec<u8>>) -> FontAt {
        let mut font = Built {
            charstrings: vec![vec![14]; glyphs],
            encoding,
            ..Built::default()
        };
        font.top.extend(top);
        font.build()
    }

    /// Each code's glyph, from 0 to 255.
    fn gids(encoding: &Encoding) -> Vec<Option<u16>> {
        (0..=u8::MAX).map(|code| encoding.gid(code)).collect()
    }

    /// 256 codes of no glyph, but each of `coded`, a code and its glyph.
    fn expected(coded: &[(u8, u16)]) -> Vec<Option<u16>> {
        let mut gids = vec![None; 256];
        for &(code, gid) in coded {
            gids[usize::from(code)] = Some(gid);
        }
        gids
    }

    /// The place `offset` bytes into `built`'s encoding.
    fn in_encoding(built: &FontAt, offset: usize) -> Place {
        place(built.encoding.unwrap() + offset)
    }

    /// Formats 0 and 1 give the same codes the same glyphs, from GID 1, each
    /// with no supplements and with one, a code more for glyph 2.
    #[test]
    fn each_format_gives_codes_their_glyphs_from_gid_1() {
        let coded = [(65, 1), (66, 2), (67, 3), (97, 4), (98, 5)];
        let encodings = [
            (EncodingFormat::Format0, encoding_0(&[65, 66, 67, 97, 98])),
            (EncodingFormat::Format1, encoding_1(&[(65, 2), (97, 1)])),
        ];
        for (format, bytes) in encodings {
            let built = named(6, Some(bytes.clone()), Vec::new());
            let font = clean(&built.data);
            let encoding = font.encoding().unwrap();
            assert_eq!(encoding.format(), format);
            assert!(!encoding.has_supplements());
            assert_eq!(gids(encoding), expected(&coded), "{format:?}");

            let bytes = supplemented(&bytes, &[(200, 2)]);
            let built = named(6, Some(bytes), Vec::new());
            let font = clean(&built.data);
            let encoding = font.encoding().unwrap();
            assert_eq!(
                (encoding.format(), encoding.has_supplements()),
                (format, true)
            );
            let mut more = coded.to_vec();
            more.push((200, 2));
            assert_eq!(gids(encoding), expected(&more), "{format:?}");
        }
    }

    /// Format 0 of no code, as a real font's custom encoding is: every code
    /// unencoded, and no fault.
    #[test]
    fn format_0_of_no_code_encodes_nothing() {
        let built = named(4, Some(encoding_0(&[])), Vec::new());
        let font = clean(&built.data);
        let encoding = font.encoding().unwrap();
        assert_eq!(encoding.format(), EncodingFormat::Format0);
        assert_eq!(gids(encoding), expected(&[]));
    }

    /// A range of format 1 past code 255 gives codes up to 255, leaves the
    /// glyphs past it unencoded, and still counts them, so the next range's
    /// glyphs are the format's; and a range whose codes pass 255 only for
    /// glyphs the font hasn't is past the glyphs, not past 255.
    #[test]
    fn a_range_past_255_is_clipped_and_still_counts_its_glyphs() {
        let built = named(13, Some(encoding_1(&[(250, 9), (10, 1)])), Vec::new());
        let (font, faults) = faulty(&built.data);
        assert_eq!(faults, [(in_encoding(&built, 2), Fault::CodeRange)]);
        let mut coded: Vec<(u8, u16)> = (250..=255).zip(1..).collect();
        coded.extend([(10, 11), (11, 12)]);
        assert_eq!(gids(font.encoding().unwrap()), expected(&coded));

        let built = named(4, Some(encoding_1(&[(253, 5)])), Vec::new());
        let (font, faults) = faulty(&built.data);
        assert_eq!(faults, [(in_encoding(&built, 2), Fault::CodePastGlyphs)]);
        let coded = [(253, 1), (254, 2), (255, 3)];
        assert_eq!(gids(font.encoding().unwrap()), expected(&coded));
    }

    /// A code given twice, in format 0's entries or format 1's ranges, shows
    /// the first glyph, with a fault at each later entry or range.
    #[test]
    fn a_code_given_twice_keeps_the_first() {
        let built = named(4, Some(encoding_0(&[65, 66, 65])), Vec::new());
        let (font, faults) = faulty(&built.data);
        let later = in_encoding(&built, 2 + 2);
        assert_eq!(faults, [(later, Fault::RepeatedCode(65))]);
        assert_eq!(
            gids(font.encoding().unwrap()),
            expected(&[(65, 1), (66, 2)])
        );

        let built = named(6, Some(encoding_1(&[(65, 2), (66, 1)])), Vec::new());
        let (font, faults) = faulty(&built.data);
        let later = in_encoding(&built, 2 + 2);
        assert_eq!(
            faults,
            [
                (later, Fault::RepeatedCode(66)),
                (later, Fault::RepeatedCode(67))
            ]
        );
        assert_eq!(
            gids(font.encoding().unwrap()),
            expected(&[(65, 1), (66, 2), (67, 3)])
        );
    }

    /// An encoding of more glyphs than the font has: the codes of those it
    /// hasn't are set aside, with one fault, at the first entry or range
    /// that codes one.
    #[test]
    fn codes_of_glyphs_past_the_fonts_are_set_aside() {
        let built = named(3, Some(encoding_0(&[65, 66, 67, 68])), Vec::new());
        let (font, faults) = faulty(&built.data);
        let at = in_encoding(&built, 2 + 2);
        assert_eq!(faults, [(at, Fault::CodePastGlyphs)]);
        assert_eq!(
            gids(font.encoding().unwrap()),
            expected(&[(65, 1), (66, 2)])
        );

        let built = named(
            3,
            Some(encoding_1(&[(65, 0), (70, 3), (80, 0)])),
            Vec::new(),
        );
        let (font, faults) = faulty(&built.data);
        let at = in_encoding(&built, 2 + 2);
        assert_eq!(faults, [(at, Fault::CodePastGlyphs)]);
        assert_eq!(
            gids(font.encoding().unwrap()),
            expected(&[(65, 1), (70, 2)])
        );
    }

    /// Supplements: one for a glyph the main table codes, and one for a
    /// glyph it doesn't, are read with no fault; one of a SID no glyph has,
    /// and one of `.notdef`'s, are set aside; and one of a code the main
    /// table gave keeps the main table's glyph.
    #[test]
    fn supplements_give_more_codes_by_sid() {
        // ISOAdobe: glyph g's SID is g. GIDs 1 to 3 coded, 4 and 5 not.
        let main = encoding_0(&[65, 66, 67]);
        let had = supplemented(&main, &[(200, 1), (201, 4)]);
        let built = named(6, Some(had), Vec::new());
        let font = clean(&built.data);
        let coded = [(65, 1), (66, 2), (67, 3), (200, 1), (201, 4)];
        assert_eq!(gids(font.encoding().unwrap()), expected(&coded));

        let set_aside = supplemented(&main, &[(202, 100), (203, 0), (65, 5)]);
        let built = named(6, Some(set_aside), Vec::new());
        let (font, faults) = faulty(&built.data);
        let supplement = |i: usize| in_encoding(&built, 2 + 3 + 1 + 3 * i);
        assert_eq!(
            faults,
            [
                (supplement(0), Fault::UnknownGlyph(Sid::new(100))),
                (supplement(1), Fault::UnknownGlyph(Sid::NOTDEF)),
                (supplement(2), Fault::RepeatedCode(65)),
            ]
        );
        let coded = [(65, 1), (66, 2), (67, 3)];
        assert_eq!(gids(font.encoding().unwrap()), expected(&coded));
    }

    /// A supplement's SID past 64,999, or of no string, is a fault, and it
    /// still names its glyph by the charset: here none, so it's set aside
    /// too; and one the charset does name gives its code that glyph.
    #[test]
    fn a_supplements_sid_is_held_to_the_strings() {
        let mut font = Built {
            charstrings: vec![vec![14]; 3],
            charset: Some(charset_0(&[65_000, 395])),
            ..Built::default()
        };
        font.set.strings.push(b"Fixture.alt".to_vec());
        let bytes = supplemented(&encoding_0(&[]), &[(1, 65_000), (2, 395), (3, 65_001)]);
        font.encoding = Some(bytes);
        let built = font.build();
        let (font, faults) = faulty(&built.data);
        let supplement = |i: usize| in_encoding(&built, 2 + 1 + 3 * i);
        let charset = |i: usize| Place::new(Structure::Charset, built.charset.unwrap() + 1 + 2 * i);
        let (past, none, more) = (Sid::new(65_000), Sid::new(395), Sid::new(65_001));
        assert_eq!(
            faults,
            [
                (charset(0), Fault::SidPastMax(past)),
                (charset(0), Fault::NoString(past)),
                (charset(1), Fault::NoString(none)),
                (supplement(0), Fault::SidPastMax(past)),
                (supplement(0), Fault::NoString(past)),
                (supplement(1), Fault::NoString(none)),
                (supplement(2), Fault::SidPastMax(more)),
                (supplement(2), Fault::NoString(more)),
                (supplement(2), Fault::UnknownGlyph(more)),
            ]
        );
        assert_eq!(gids(font.encoding().unwrap()), expected(&[(1, 1), (2, 2)]));
    }

    /// 64,999, the last SID of a string (Table 2), is no SID past it, in a
    /// supplement as in the charset: it names no string here, and its code
    /// shows the glyph the charset names by it.
    #[test]
    fn a_supplements_sid_of_64_999_is_no_sid_past_the_last() {
        let mut font = Built {
            charstrings: vec![vec![14]; 2],
            charset: Some(charset_0(&[64_999])),
            ..Built::default()
        };
        font.encoding = Some(supplemented(&encoding_0(&[]), &[(1, 64_999)]));
        let built = font.build();
        let (font, faults) = faulty(&built.data);
        let supplement = in_encoding(&built, 2 + 1);
        let charset = Place::new(Structure::Charset, built.charset.unwrap() + 1);
        assert_eq!(
            faults,
            [
                (charset, Fault::NoString(Sid::MAX)),
                (supplement, Fault::NoString(Sid::MAX)),
            ]
        );
        assert_eq!(gids(font.encoding().unwrap()), expected(&[(1, 1)]));
    }

    /// The Standard Encoding over a charset of the font's own: each code
    /// shows the glyph the charset names by the code's SID (Note 4), and a
    /// code whose SID the charset doesn't name shows none.
    #[test]
    fn the_standard_encoding_gives_codes_the_charsets_glyphs_by_sid() {
        // A, a, the set's own Fixture.alt, space, B.
        let mut font = Built {
            charstrings: vec![vec![14]; 6],
            charset: Some(charset_0(&[34, 66, 394, 1, 35])),
            ..Built::default()
        };
        font.set.strings.push(b"Fixture.alt".to_vec());
        for top in [Vec::new(), vec![entry(&[0], Operator::Encoding)]] {
            let mut font = font.clone();
            font.top.extend(top);
            let built = font.build();
            let font = clean(&built.data);
            let encoding = font.encoding().unwrap();
            let standard = PredefinedEncoding::Standard;
            assert_eq!(encoding.format(), EncodingFormat::Predefined(standard));
            assert!(!encoding.has_supplements());
            let coded = [(65, 1), (97, 2), (32, 4), (66, 5)];
            assert_eq!(gids(encoding), expected(&coded));
        }
        // The default font, of the ISOAdobe charset by default: `space`.
        let built = Built::default().build();
        let font = clean(&built.data);
        assert_eq!(gids(font.encoding().unwrap()), expected(&[(32, 1)]));
    }

    /// The Expert Encoding, by ID 1, over the Expert charset: each code
    /// shows the glyph the charset names by its SID, `space` and
    /// `exclamsmall` the first two.
    #[test]
    fn the_expert_encoding_by_id_1() {
        let expert = PredefinedCharset::Expert;
        let glyphs = usize::from(expert.glyph_count());
        let top = vec![
            entry(&[1], Operator::Charset),
            entry(&[1], Operator::Encoding),
        ];
        let built = named(glyphs, None, top);
        let font = clean(&built.data);
        let encoding = font.encoding().unwrap();
        let predefined = PredefinedEncoding::Expert;
        assert_eq!(encoding.format(), EncodingFormat::Predefined(predefined));
        assert_eq!((encoding.gid(32), encoding.gid(33)), (Some(1), Some(2)));
        let mut encoded = 0;
        for code in 0..=u8::MAX {
            let sid = predefined.sid(code);
            let gid = expert.gid(sid).filter(|&gid| gid > 0);
            assert_eq!(encoding.gid(code), gid, "code {code}");
            encoded += usize::from(gid.is_some());
        }
        assert_eq!(encoded, 165, "each code the Expert Encoding encodes");
        assert_eq!(encoding.gid(0), None);
    }

    /// A CIDFont has no encoding: its Top DICT's `Encoding` is set aside,
    /// with a fault, and what it points at isn't read; the Standard
    /// Encoding, the operator's default, isn't applied, with the operator
    /// or without it.
    #[test]
    fn a_cid_font_has_no_encoding() {
        let built = Built::cid().build();
        let font = clean(&built.data);
        assert!(font.encoding().is_none());

        let mut by_id = Built::cid();
        by_id.top.push(entry(&[0], Operator::Encoding));
        let built = by_id.build();
        let (font, faults) = faulty(&built.data);
        let at = Place::new(Structure::TopDictIndex, built.top_entries[3]);
        assert_eq!(faults, [(at, Fault::CidFontEncoding)]);
        assert!(font.encoding().is_none());
        assert_eq!(font.top_dict().get(Operator::Encoding), None);
        // Nor does its Top DICT give the operator's default: a CIDFont's
        // isn't given `Encoding`.
        assert_eq!(font.top_dict().integer(Operator::Encoding), None);

        // By offset, to bytes no reader could read: never read.
        let mut by_offset = Built::cid();
        by_offset.encoding = Some(vec![5]);
        let built = by_offset.build();
        let (font, faults) = faulty(&built.data);
        let at = Place::new(Structure::TopDictIndex, built.top_entries[4]);
        assert_eq!(faults, [(at, Fault::CidFontEncoding)]);
        assert!(font.encoding().is_none());
    }

    /// An encoding charges a unit for its format, one for each entry or
    /// range and one for each code it gives a glyph of the font, and three
    /// for each supplement; a predefined one, a unit for each of its 256
    /// codes; and none holds working memory.
    #[test]
    fn an_encoding_charges_its_format_entries_codes_and_supplements() {
        let read = |built: FontAt| {
            let (font, _, budget) = read_font(&built.data, Limits::DEFAULT);
            let held = font.unwrap().held();
            (budget.work_used(), held)
        };
        let (standard, held) = read(named(6, None, Vec::new()));
        // A predefined encoding by its ID: the entry's two bytes and its
        // operand kept, and its 256 codes as by default.
        for id in [0, 1] {
            let (work, by_id) = read(named(6, None, vec![entry(&[id], Operator::Encoding)]));
            assert_eq!(work - standard, 3);
            assert_eq!(by_id, held + size_of::<Number>());
        }
        // By offset: the entry's five bytes of offset, its operator and its
        // operand kept; then no 256 codes, but the encoding's own.
        let offset = 5 + 1 + 1;
        let own = |bytes: Vec<u8>| {
            let (work, own) = read(named(6, Some(bytes), Vec::new()));
            assert_eq!(own, held + size_of::<Number>());
            work + 256 - standard - offset
        };
        assert_eq!(own(encoding_0(&[65, 66, 67])), 1 + 3 + 3);
        assert_eq!(own(encoding_0(&[])), 1);
        assert_eq!(own(encoding_1(&[(65, 2), (97, 0)])), 1 + 2 + 4);
        // Codes for glyphs past the font's, and past 255, aren't written.
        assert_eq!(own(encoding_0(&[1, 2, 3, 4, 5, 6, 7])), 1 + 7 + 5);
        assert_eq!(own(encoding_1(&[(254, 4)])), 1 + 1 + 2);
        let sups = supplemented(&encoding_0(&[65]), &[(66, 2), (67, 3)]);
        assert_eq!(own(sups), 1 + 1 + 1 + 3 * 2);
    }

    /// The work a font of an encoding of its own takes is a limit it reads
    /// at, and one unit short is refused in its supplements, the read's last
    /// charge, and what the read charged given back.
    #[test]
    fn the_work_reaches_the_encodings_last_charge() {
        let sups = supplemented(&encoding_1(&[(65, 2)]), &[(97, 1), (98, 2)]);
        let built = named(4, Some(sups), Vec::new());
        let (font, _, budget) = read_font(&built.data, Limits::DEFAULT);
        let held = font.unwrap().held();
        let work = budget.work_used();
        let exact = Limits::DEFAULT.with_work(work).with_working(held);
        let (font, _, budget) = read_font(&built.data, exact);
        assert_eq!(font.map(|font| font.held()), Ok(held));
        assert_eq!(budget.work_used(), work);
        let (font, _, budget) = read_font(&built.data, exact.with_work(work - 1));
        let refused = Exhausted::Work {
            used: work - 6,
            requested: 6,
            limit: work - 1,
        };
        assert_eq!(font.unwrap_err(), Error::Exhausted(refused));
        assert_eq!(budget.working_used(), 0);
    }

    /// Each error of an encoding's, at its place, and what the read charged
    /// given back. A name-keyed font's encoding is its last structure, so
    /// the data cut short cuts it.
    #[test]
    fn an_encodings_errors_are_at_their_places() {
        let mut cases: Vec<(Vec<u8>, Error)> = Vec::new();
        // 0x40, 0x41 and 0xC0: the format is the low seven bits, not six.
        for byte in [2, 0x7F, 0x82, 0x40, 0x41, 0xC0] {
            let built = named(4, Some(vec![byte, 0]), Vec::new());
            let why = Malformed::Format(byte);
            let at = in_encoding(&built, 0);
            cases.push((built.data, Error::Malformed { place: at, why }));
        }
        // Its offset past the data, and at its end, where the format byte
        // would be.
        let built = named(4, Some(encoding_0(&[65])), Vec::new());
        let len = built.data.len();
        let entry = built.top_entries[5];
        let at_offset = |offset: usize| {
            let mut data = built.data.clone();
            let offset = i32::try_from(offset).unwrap();
            data[entry..entry + 5].copy_from_slice(&int5(offset));
            data
        };
        let at = Place::new(Structure::TopDictIndex, entry);
        let why = Malformed::Offset;
        cases.push((at_offset(len + 1), Error::Malformed { place: at, why }));
        cases.push((at_offset(len), Error::Truncated { place: place(len) }));
        // Cut at each field: the count, an entry, a range, the supplements'
        // count, and a supplement.
        let cut = |bytes: Vec<u8>, keep: usize, at: usize| {
            let built = named(6, Some(bytes), Vec::new());
            let start = built.encoding.unwrap();
            let data = built.data[..start + keep].to_vec();
            (
                data,
                Error::Truncated {
                    place: place(start + at),
                },
            )
        };
        cases.push(cut(encoding_0(&[65, 66]), 1, 1));
        cases.push(cut(encoding_0(&[65, 66, 67]), 4, 2 + 2));
        cases.push(cut(encoding_1(&[(65, 1), (70, 1)]), 5, 2 + 2));
        let sups = supplemented(&encoding_0(&[65]), &[(66, 2), (67, 3)]);
        cases.push(cut(sups.clone(), 3, 3));
        cases.push(cut(sups, 3 + 1 + 3 + 2, 3 + 1 + 3));
        for (data, error) in cases {
            let (font, _, budget) = read_font(&data, Limits::DEFAULT);
            assert_eq!(font.unwrap_err(), error);
            assert_eq!(budget.working_used(), 0, "{error}");
        }
    }

    /// Its `Debug` gives its format, its supplements, its entries and each
    /// code's glyph, a GID; a font's gives its encoding's format alone.
    #[test]
    fn its_debug_gives_its_format_and_glyphs() {
        let built = named(3, Some(encoding_0(&[65])), Vec::new());
        let font = clean(&built.data);
        let text = format!("{:?}", font.encoding().unwrap());
        assert!(
            text.starts_with(
                "Encoding { format: Format0, supplements: false, entries: 1, gids: [None, "
            ),
            "{text}"
        );
        assert!(text.contains("Some(1)"), "{text}");
        let text = format!("{font:?}");
        assert!(text.contains("encoding: Some(Format0)"), "{text}");
        assert!(text.contains("reading: Strict"), "{text}");
        let text = format!("{:?}", clean(&Built::cid().build().data));
        assert!(text.contains("encoding: None"), "{text}");
    }

    /// Standard strings' SIDs the probes name glyphs by (Appendix A).
    const A: u16 = 34;
    const B: u16 = 35;
    const C: u16 = 36;
    const GRAVE: u16 = 124;
    const AGRAVE: u16 = 174;
    const QUOTERIGHT: u16 = 8;
    const QUOTESINGLE: u16 = 104;
    const COPYRIGHT: u16 = 170;
    const AACUTE: u16 = 171;
    const EACUTE: u16 = 207;

    /// A font laid out as the probes of PDFium's reading are, the programs
    /// of this crate's PDFium set (`tests/pdfium/programs/cff-keys-<probe>`,
    /// PDFium's answers for which it records as the cases
    /// `program-cff-keys-<probe>`): one font, `Fix`, of
    /// `glyphs` glyphs, the header's and every INDEX's offsets of four bytes,
    /// its Top DICT its `FontBBox` in three-byte integers, then the offsets
    /// the builder writes; glyph g a rectangle 100 + 20g wide and 500 + 10g
    /// tall, so that the box PDFium drew for a code says its glyph; its
    /// Private DICT `nominalWidthX` 0 alone; and `charset` and `encoding`,
    /// the data's last structures.
    fn probe(glyphs: u16, charset: Vec<u8>, encoding: Option<Vec<u8>>) -> Built {
        let short = |n: i32| number(n, Form::Short);
        let bbox = [short(0), short(-200), short(1200), short(1300)].concat();
        let rectangle = |g: i32| {
            let (w, h) = (100 + 20 * g, 500 + 10 * g);
            program(&[
                T::N(0),
                T::N(0),
                T::Op(Cs::Rmoveto),
                T::N(w),
                T::N(0),
                T::N(0),
                T::N(h),
                T::N(-w),
                T::N(0),
                T::Op(Cs::Rlineto),
                T::Op(Cs::Endchar),
            ])
        };
        Built {
            names: vec![b"Fix".to_vec()],
            set: Set {
                offset_size: Some(4),
                off_size: Some(4),
                ..Set::default()
            },
            top: vec![[bbox, op(Operator::FontBBox)].concat()],
            charstrings: (0..i32::from(glyphs)).map(rectangle).collect(),
            private: vec![entry(&[0], Operator::NominalWidthX)],
            charset: Some(charset),
            encoding,
            ..Built::default()
        }
    }

    /// [`probe`] of glyphs named by `sids` after `.notdef`, by a charset of
    /// format 0, and `encoding`.
    fn keyed_by(sids: &[u16], encoding: Option<Vec<u8>>) -> Built {
        let glyphs = u16::try_from(sids.len() + 1).unwrap();
        probe(glyphs, charset_0(sids), encoding)
    }

    /// Glyph 3 of `font` a `seac` (Technical Note #5177, Appendix C) of the
    /// Standard Encoding's codes `base` and `accent`, the accent placed at
    /// (-400, 600).
    fn with_seac(mut font: Built, base: u8, accent: u8) -> Built {
        font.charstrings[3] = program(&[
            T::N(-400),
            T::N(600),
            T::N(i32::from(base)),
            T::N(i32::from(accent)),
            T::Op(Cs::Endchar),
        ]);
        font
    }

    /// One of PDFium's probes rebuilt, and what PDFium and the note's
    /// strict reading read of it.
    struct Probe {
        /// Its name: the oracle's program is `cff-keys-<name>`, and its case
        /// `program-cff-keys-<name>`, a simple font of no `/Encoding` and
        /// `/Flags 4`, symbolic, so that PDFium shows each code the glyph
        /// the program's own encoding gives it.
        name: &'static str,
        /// The font, laid down.
        built: FontAt,
        /// The oracle's program's length and FNV-1a, where the builder lays
        /// the probe out byte for byte; `None` where it can't.
        pin: Option<(usize, u64)>,
        /// What PDFium did with the case, as of chromium/8152.
        pdfium: Pdfium,
        /// What [`Reading::Strict`] reads of it.
        strict: Strictly,
    }

    /// What PDFium did with a probe's case.
    enum Pdfium {
        /// Showed each code of the case's string the glyph given, by the
        /// glyph's box: 0 for `.notdef`, a code given no glyph. A `seac`
        /// glyph's code is left out, its box its components'.
        Drew(&'static [(u8, u16)]),
        /// Made no charmap of the encoding, and showed each code of the
        /// case's string the glyph its name's Unicode value gives, as it does
        /// for a font of no encoding: the glyph given by its box, 0 for
        /// `.notdef`. [`Reading::Pdfium`] gives no code a glyph, so that a
        /// caller tells it from an encoding that gives none (format 0 of no
        /// codes) by its format and entries ([`Encoding::entries`]), or, of a
        /// predefined one, its giving none.
        ByNames(&'static [(u8, u16)]),
        /// Read no program, and drew the string in a face of its own.
        NoProgram,
        /// Read no program, as the encoding, of format 0 and no codes, ends
        /// the file PDFium read: which this crate leaves to its caller, who
        /// has the file, by the encoding's format, entries and place.
        NoProgramAtTheEnd,
    }

    /// What [`Reading::Strict`] reads of a probe.
    enum Strictly {
        /// What [`Reading::Pdfium`] reads.
        Alike,
        /// Each code given and its glyph, 0 for none, otherwise than PDFium.
        Codes(&'static [(u8, u16)]),
        /// Refused, for a structure that isn't its encoding's: a synthetic
        /// font (§17), which [`Reading::Pdfium`] reads by its own entries,
        /// as PDFium showed its codes.
        Synthetic,
    }

    /// The probes of a name-keyed font's encoding, each as the oracle has it
    /// and its answers as recorded.
    fn probes() -> Vec<Probe> {
        let abc = || encoding_0(&[0x41, 0x42, 0x43]);
        let with = |sups: &[(u8, u16)]| keyed_by(&[A, B, C], Some(supplemented(&abc(), sups)));
        let accented = |base: u16, bchar: u8, strings: &[&[u8]]| {
            let mut font = keyed_by(
                &[base, GRAVE, AGRAVE],
                Some(encoding_0(&[0x41, 0xC1, 0xC0])),
            );
            font.set.strings = strings.iter().map(|s| s.to_vec()).collect();
            with_seac(font, bchar, 0xC1)
        };
        let mut std_string = keyed_by(&[B, 391, C], None);
        std_string.set.strings = vec![b"A".to_vec()];
        let mut std_none = keyed_by(&[391, 392, 393], None);
        std_none.set.strings = vec![b"g1".to_vec(), b"g2".to_vec(), b"g3".to_vec()];
        let mut expert_latin = keyed_by(&[AACUTE, EACUTE, COPYRIGHT], None);
        expert_latin
            .top
            .push(entry_of(&[Operand::Long(1)], Operator::Encoding));
        let mut expert = keyed_by(&[253, 274, 239], None);
        expert
            .top
            .push(entry_of(&[Operand::Long(1)], Operator::Encoding));
        let seac_twice = keyed_by(
            &[A, GRAVE, AGRAVE, A],
            Some(encoding_0(&[0x41, 0xC1, 0xC0, 0x42])),
        );
        let seac_twice = with_seac(seac_twice, 0x41, 0xC1);
        // `SyntheticBase` 0, before the `FontBBox`.
        let mut synthetic = keyed_by(&[A, B, C], Some(abc()));
        synthetic.top.insert(0, vec![139, 12, 20]);
        let mut two_fonts = keyed_by(&[A, B, C], Some(abc()));
        two_fonts.names.push(b"Abc".to_vec());
        let mut no_private = keyed_by(&[A, B, C], Some(abc()));
        no_private.private_entry = false;
        no_private.private = Vec::new();
        let cut = |font: Built, by: usize| {
            let mut built = font.build();
            built.data.truncate(built.data.len() - by);
            built
        };
        let enc1_none = || Some(encoding_1(&[]));
        vec![
            Probe {
                name: "enc0-twice",
                built: keyed_by(&[A, B, C], Some(encoding_0(&[0x41, 0x41, 0x43]))).build(),
                pin: Some((166, 0xc76e_545e_a95e_a054)),
                pdfium: Pdfium::Drew(&[(0x41, 2), (0x42, 0), (0x43, 3), (0x44, 0)]),
                strict: Strictly::Codes(&[(0x41, 1), (0x42, 0), (0x43, 3), (0x44, 0)]),
            },
            Probe {
                name: "enc1-overlap",
                built: probe(
                    5,
                    charset_1(&[(A, 3)]),
                    Some(encoding_1(&[(0x41, 1), (0x42, 1)])),
                )
                .build(),
                pin: Some((182, 0x2904_699c_b18e_d067)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 3), (0x43, 4), (0x44, 0), (0x45, 0)]),
                strict: Strictly::Codes(&[(0x41, 1), (0x42, 2), (0x43, 4), (0x44, 0), (0x45, 0)]),
            },
            Probe {
                name: "sup-main",
                built: with(&[(0x41, B)]).build(),
                pin: Some((170, 0xc362_8b1f_4cc3_10b4)),
                pdfium: Pdfium::Drew(&[(0x41, 2), (0x42, 2), (0x43, 3), (0x44, 0)]),
                strict: Strictly::Codes(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x44, 0)]),
            },
            Probe {
                name: "sup-new",
                built: with(&[(0x61, B)]).build(),
                pin: Some((170, 0xd891_ab1f_e9c2_7954)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x61, 2), (0x62, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "sup-sid-twice",
                built: keyed_by(&[A, C, C], Some(supplemented(&abc(), &[(0x61, C)]))).build(),
                pin: Some((170, 0x466a_7d74_5463_411a)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x61, 2), (0x62, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "std-twice",
                built: keyed_by(&[A, B, A], None).build(),
                pin: Some((155, 0xbc9c_3aa1_ef62_753e)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 2), (0x43, 0), (0x44, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "std-string",
                built: std_string.build(),
                pin: Some((165, 0x580b_7c26_23dd_61c7)),
                pdfium: Pdfium::Drew(&[(0x41, 0), (0x42, 1), (0x43, 3), (0x44, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                // The oracle's Top DICT has the encoding's ID after the
                // charset's offset, where the builder writes the font's own
                // entries first.
                name: "expert",
                built: expert.build(),
                pin: None,
                pdfium: Pdfium::Drew(&[(0x30, 3), (0x41, 1), (0x61, 2), (0x42, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "past-glyphs",
                built: keyed_by(&[A, B], Some(encoding_0(&[0x41, 0x42, 0x43, 0x44]))).build(),
                pin: Some((147, 0xf73c_fb45_6f40_a88d)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 2), (0x43, 0), (0x44, 0), (0x45, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "no-codes",
                built: keyed_by(&[A, B, C], Some(encoding_0(&[]))).build(),
                pin: Some((163, 0x5810_f806_428e_cc74)),
                pdfium: Pdfium::NoProgramAtTheEnd,
                strict: Strictly::Alike,
            },
            Probe {
                name: "sup-twice",
                built: with(&[(0x61, B), (0x61, C)]).build(),
                pin: Some((173, 0xef1d_1261_c96c_4352)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x61, 3), (0x62, 0)]),
                strict: Strictly::Codes(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x61, 2), (0x62, 0)]),
            },
            Probe {
                name: "no-codes-sup",
                built: keyed_by(
                    &[A, B, C],
                    Some(supplemented(&encoding_0(&[]), &[(0x41, A)])),
                )
                .build(),
                pin: Some((167, 0x3ea9_90c9_ed3b_f394)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 0), (0x43, 0), (0x44, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "no-codes-padded",
                built: keyed_by(&[A, B, C], Some(vec![0, 0, 0, 0])).build(),
                pin: Some((165, 0x6184_0322_e111_9a94)),
                pdfium: Pdfium::Drew(&[(0x41, 0), (0x42, 0), (0x43, 0), (0x44, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "enc0-fewer",
                built: keyed_by(&[A, B, C], Some(encoding_0(&[0x41]))).build(),
                pin: Some((164, 0x33a5_8ba3_18a8_b752)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 0), (0x43, 0), (0x44, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "enc1-no-ranges",
                built: keyed_by(&[A, B, C], enc1_none()).build(),
                pin: Some((163, 0x5814_5e06_4291_af9d)),
                pdfium: Pdfium::ByNames(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x44, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "enc1-no-ranges-padded",
                built: keyed_by(&[A, B, C], Some(vec![1, 0, 0, 0])).build(),
                pin: Some((165, 0x017e_af2b_3747_5725)),
                pdfium: Pdfium::ByNames(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x44, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "enc1-no-ranges-cab",
                built: keyed_by(&[C, A, B], enc1_none()).build(),
                pin: Some((163, 0xb9c8_9d4f_e293_d9d5)),
                pdfium: Pdfium::ByNames(&[(0x41, 2), (0x42, 3), (0x43, 1), (0x44, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "enc1-no-ranges-sup",
                built: keyed_by(
                    &[A, B, C],
                    Some(supplemented(&encoding_1(&[]), &[(0x61, B)])),
                )
                .build(),
                pin: Some((167, 0x568a_75ef_4991_6dfa)),
                pdfium: Pdfium::ByNames(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x61, 0), (0x62, 0)]),
                strict: Strictly::Codes(&[(0x41, 0), (0x42, 0), (0x43, 0), (0x61, 2), (0x62, 0)]),
            },
            Probe {
                name: "sup-unknown",
                built: with(&[(0x61, 100)]).build(),
                pin: Some((170, 0xd891_6a1f_e9c2_0ae1)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x61, 0), (0x62, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "enc1-past-255",
                built: probe(
                    6,
                    charset_2(&[(A, 4)]),
                    Some(encoding_1(&[(0xFE, 3), (0x41, 0)])),
                )
                .build(),
                pin: Some((201, 0x5791_080d_9425_a3aa)),
                pdfium: Pdfium::Drew(&[(0xFE, 1), (0xFF, 2), (0x41, 5), (0x42, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "enc0-code-zero",
                built: keyed_by(&[A, B], Some(encoding_0(&[0x00, 0x42]))).build(),
                pin: Some((145, 0x6c0f_b77d_7745_0941)),
                pdfium: Pdfium::Drew(&[(0x00, 1), (0x41, 0), (0x42, 2), (0x43, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "std-none",
                built: std_none.build(),
                pin: Some((178, 0x5b52_7bb1_7954_2203)),
                pdfium: Pdfium::Drew(&[(0x41, 0), (0x42, 0), (0x61, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                // The Standard Encoding, which names none of the glyphs.
                name: "std-none-latin",
                built: keyed_by(&[AACUTE, EACUTE, COPYRIGHT], None).build(),
                pin: Some((155, 0x168c_3d8f_bc07_72e5)),
                pdfium: Pdfium::ByNames(&[(0xC1, 1), (0xE9, 2), (0xA9, 3), (0x41, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                // The Expert Encoding, which names none of the glyphs.
                name: "expert-none-latin",
                built: expert_latin.build(),
                pin: None,
                pdfium: Pdfium::ByNames(&[(0xC1, 1), (0xE9, 2), (0xA9, 3), (0x41, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                // Names whose Unicode values and the Standard Encoding's
                // codes part: `quoteright` is the Standard Encoding's 0x27,
                // `grave` its 0xC1, and `quotesingle` none of its codes.
                name: "enc1-no-ranges-quotes",
                built: keyed_by(&[QUOTESINGLE, QUOTERIGHT, GRAVE], enc1_none()).build(),
                pin: Some((163, 0x1226_3f5c_d0b3_b716)),
                pdfium: Pdfium::ByNames(&[(0x27, 1), (0x60, 3), (0xC1, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "sup-notdef",
                built: with(&[(0x41, 0)]).build(),
                pin: Some((170, 0xc362_6e1f_4cc2_df6d)),
                pdfium: Pdfium::Drew(&[(0x41, 0), (0x42, 2), (0x43, 3), (0x44, 0)]),
                strict: Strictly::Codes(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x44, 0)]),
            },
            Probe {
                // A range, whose code a supplement of `.notdef` takes away.
                name: "enc1-sup-notdef",
                built: keyed_by(
                    &[A, B, C],
                    Some(supplemented(&encoding_1(&[(0x41, 0)]), &[(0x41, 0)])),
                )
                .build(),
                pin: Some((169, 0x69ee_e1b1_ac13_ea6d)),
                pdfium: Pdfium::Drew(&[(0x41, 0), (0x42, 0), (0x43, 0), (0x44, 0)]),
                strict: Strictly::Codes(&[(0x41, 1), (0x42, 0), (0x43, 0), (0x44, 0)]),
            },
            Probe {
                name: "sid-past",
                built: keyed_by(&[A, 400], Some(encoding_0(&[0x41, 0x42]))).build(),
                pin: Some((145, 0xd9f8_b567_1326_002c)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 2), (0x43, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "seac",
                built: accented(A, 0x41, &[]).build(),
                pin: Some((160, 0x804b_f994_df43_1343)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0xC1, 2), (0x42, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "seac-twice",
                built: seac_twice.build(),
                pin: Some((181, 0x83f3_b65f_b2cc_3971)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0xC1, 2), (0x42, 4), (0x43, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "seac-unencoded",
                built: accented(A, 0, &[]).build(),
                pin: Some((160, 0xa52d_de06_6ebc_652c)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0xC1, 2), (0x42, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "seac-string",
                built: accented(391, 0x41, &[b"A"]).build(),
                pin: Some((170, 0xea5f_2965_186f_f5a4)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0xC1, 2), (0x42, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "enc-short",
                built: cut(keyed_by(&[A, B, C], Some(abc())), 2),
                pin: Some((164, 0x33ac_57a3_18ae_7da4)),
                pdfium: Pdfium::NoProgram,
                strict: Strictly::Alike,
            },
            Probe {
                name: "charset-short",
                built: cut(keyed_by(&[A, B, C], None), 3),
                pin: Some((152, 0x01cb_2c2e_0fca_988b)),
                pdfium: Pdfium::NoProgram,
                strict: Strictly::Alike,
            },
            Probe {
                name: "enc-format",
                built: keyed_by(&[A, B, C], Some(vec![2, 3, 0x41, 0x42, 0x43])).build(),
                pin: Some((166, 0x5f23_be92_49ab_758d)),
                pdfium: Pdfium::NoProgram,
                strict: Strictly::Alike,
            },
            Probe {
                // A synthetic font (§17), which the strict reading doesn't
                // read.
                name: "synthetic",
                built: synthetic.build(),
                pin: Some((169, 0x4c0e_f05b_db9f_17a1)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x44, 0)]),
                strict: Strictly::Synthetic,
            },
            Probe {
                name: "two-fonts",
                built: two_fonts.build(),
                pin: Some((219, 0xcaae_3e23_64e9_13db)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x44, 0)]),
                strict: Strictly::Alike,
            },
            Probe {
                name: "no-private",
                built: no_private.build(),
                pin: Some((153, 0x17d1_0a9b_7082_e69f)),
                pdfium: Pdfium::Drew(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x44, 0)]),
                strict: Strictly::Alike,
            },
        ]
    }

    /// The probe `name`.
    fn probe_named(name: &str) -> Probe {
        let mut probes = probes().into_iter();
        probes.find(|probe| probe.name == name).unwrap()
    }

    /// FNV-1a, of 64 bits, of `data`.
    fn fnv(data: &[u8]) -> u64 {
        data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    }

    /// Each code of `codes` and the glyph `font`'s encoding shows it, 0 for
    /// none.
    fn shown(font: &Font<'_>, codes: &[(u8, u16)]) -> Vec<(u8, u16)> {
        let encoding = font.encoding().expect("a name-keyed font's encoding");
        let shown = |&(code, _): &(u8, u16)| (code, encoding.gid(code).unwrap_or(0));
        codes.iter().map(shown).collect()
    }

    /// The builder lays each probe out byte for byte as the oracle's program
    /// is, but `expert` and `expert-none-latin`, whose Top DICT's entries it
    /// orders otherwise: so what PDFium drew of each is an answer about these
    /// bytes.
    #[test]
    fn the_probes_are_the_oracles_programs_byte_for_byte() {
        let probes = probes();
        for probe in &probes {
            let data = &probe.built.data;
            if let Some(pin) = probe.pin {
                assert_eq!((data.len(), fnv(data)), pin, "{}", probe.name);
            }
        }
        let unpinned: Vec<&str> = (probes.iter())
            .filter(|probe| probe.pin.is_none())
            .map(|probe| probe.name)
            .collect();
        assert_eq!(unpinned, ["expert", "expert-none-latin"]);
    }

    /// Where the PDFium set's programs are at hand (`tests/pdfium/programs`,
    /// which the package leaves out), each pin is its program's: the length
    /// and digest of `cff-keys-<probe>` there, every probe's file there. So a
    /// program written anew, and its answers recorded anew, fails here until
    /// the pin is its own.
    #[test]
    fn each_pin_is_the_oracles_program_where_its_at_hand() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pdfium/programs");
        if !folder.is_dir() {
            return;
        }
        for probe in probes() {
            let path = folder.join(std::format!("cff-keys-{}", probe.name));
            let file = std::fs::read(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
            if let Some(pin) = probe.pin {
                assert_eq!((file.len(), fnv(&file)), pin, "{}", probe.name);
            }
        }
    }

    /// Each probe read by [`Reading::Pdfium`] shows each code the glyph
    /// PDFium drew for it, as of chromium/8152, gives none where PDFium made
    /// no charmap of the encoding, and is refused where PDFium read no
    /// program, but of an encoding that ends the file, which it reads; and
    /// read by [`Reading::Strict`], as the note has it: the same, but where a
    /// rule of PDFium's reads it otherwise.
    #[test]
    fn each_reading_reads_each_probe_as_pdfium_drew_it_or_as_the_note_has_it() {
        for probe in probes() {
            let (name, data) = (probe.name, &probe.built.data);
            let (pdfium, _, _) = read_as(data, Reading::Pdfium, Limits::DEFAULT);
            let (strict, _, _) = read_as(data, Reading::Strict, Limits::DEFAULT);
            let font = || pdfium.as_ref().unwrap_or_else(|e| panic!("{name}: {e}"));
            match probe.pdfium {
                Pdfium::Drew(codes) => assert_eq!(shown(font(), codes), codes, "{name}"),
                Pdfium::ByNames(codes) => {
                    let none = shown(font(), codes).iter().all(|&(_, gid)| gid == 0);
                    assert!(none, "{name}");
                    let encoding = font().encoding().unwrap();
                    assert_eq!(gids(encoding), expected(&[]), "{name}");
                    let format = encoding.format();
                    let predefined = matches!(format, EncodingFormat::Predefined(_));
                    let read = (format, encoding.entries());
                    assert!(predefined || read == (EncodingFormat::Format1, 0), "{name}");
                }
                Pdfium::NoProgramAtTheEnd => {
                    let encoding = font().encoding().unwrap();
                    let read = (encoding.format(), encoding.entries());
                    assert_eq!(read, (EncodingFormat::Format0, 0), "{name}");
                    assert!(!encoding.has_supplements(), "{name}");
                    let at = font().top_dict().integer(Operator::Encoding);
                    let at = at.and_then(|at| usize::try_from(at).ok());
                    assert_eq!(at.map(|at| at + 2), Some(data.len()), "{name}");
                }
                Pdfium::NoProgram => assert!(pdfium.is_err(), "{name}"),
            }
            match (probe.strict, &pdfium, &strict) {
                (Strictly::Codes(codes), _, Ok(font)) => {
                    assert_eq!(shown(font, codes), codes, "{name}");
                }
                (Strictly::Alike, Ok(pdfium), Ok(strict)) => {
                    let (pdfium, strict) = (pdfium.encoding(), strict.encoding());
                    assert_eq!(pdfium, strict, "{name}");
                }
                (Strictly::Alike, Err(pdfium), Err(strict)) => assert_eq!(pdfium, strict, "{name}"),
                (Strictly::Synthetic, Ok(_), Err(Error::Synthetic { base: Some(0) })) => {}
                (_, pdfium, strict) => panic!("{name}: {pdfium:?} and {strict:?}"),
            }
        }
    }

    /// Either reading of each probe tells the same faults, holds the same
    /// memory, none after a refusal, and charges the same work; but of a
    /// synthetic font, which the strict reading refuses at its Top DICT, and
    /// PDFium's reads on, telling it.
    #[test]
    fn either_reading_tells_the_same_faults_and_holds_the_same_memory() {
        let held = |font: &Result<Font<'_>, Error>| font.as_ref().map_or(0, Font::held);
        for probe in probes() {
            let (name, data) = (probe.name, &probe.built.data);
            let (strict, strict_faults, strict_budget) =
                read_as(data, Reading::Strict, Limits::DEFAULT);
            let (pdfium, pdfium_faults, pdfium_budget) =
                read_as(data, Reading::Pdfium, Limits::DEFAULT);
            let work = (strict_budget.work_used(), pdfium_budget.work_used());
            if let Err(Error::Synthetic { .. }) = strict {
                let told: Vec<Fault> = pdfium_faults.iter().map(|&(_, fault)| fault).collect();
                assert_eq!((strict_faults, told), (vec![], vec![Fault::Synthetic]));
                assert!(work.0 < work.1, "{name}");
                continue;
            }
            assert_eq!(pdfium_faults, strict_faults, "{name}");
            assert_eq!(strict_budget.working_used(), held(&strict), "{name}");
            assert_eq!(pdfium_budget.working_used(), held(&pdfium), "{name}");
            if let (Ok(strict), Ok(pdfium)) = (&strict, &pdfium) {
                assert_eq!(pdfium.held(), strict.held(), "{name}");
                let readings = (strict.reading(), pdfium.reading());
                assert_eq!(readings, (Reading::Strict, Reading::Pdfium));
            }
            assert_eq!(work.1, work.0, "{name}");
        }
    }

    /// A code given twice, by format 0's codes (`program-cff-keys-enc0-twice`),
    /// by format 1's ranges (`-enc1-overlap`), by a supplement over the main
    /// table (`-sup-main`) and by two supplements (`-sup-twice`): the note's
    /// strict reading shows the glyph given first, PDFium the glyph given
    /// last, as of chromium/8152; and each tells the code's fault, at the
    /// later.
    #[test]
    fn pdfium_shows_a_code_given_twice_the_glyph_given_last() {
        type Coded = &'static [(u8, u16)];
        let cases: [(&str, usize, u8, Coded, Coded); 4] = [
            (
                "enc0-twice",
                2 + 1,
                0x41,
                &[(0x41, 1), (0x43, 3)],
                &[(0x41, 2), (0x43, 3)],
            ),
            (
                "enc1-overlap",
                2 + 2,
                0x42,
                &[(0x41, 1), (0x42, 2), (0x43, 4)],
                &[(0x41, 1), (0x42, 3), (0x43, 4)],
            ),
            (
                "sup-main",
                2 + 3 + 1,
                0x41,
                &[(0x41, 1), (0x42, 2), (0x43, 3)],
                &[(0x41, 2), (0x42, 2), (0x43, 3)],
            ),
            (
                "sup-twice",
                2 + 3 + 1 + 3,
                0x61,
                &[(0x41, 1), (0x42, 2), (0x43, 3), (0x61, 2)],
                &[(0x41, 1), (0x42, 2), (0x43, 3), (0x61, 3)],
            ),
        ];
        for (name, later, code, first, last) in cases {
            let probe = probe_named(name);
            let fault = (in_encoding(&probe.built, later), Fault::RepeatedCode(code));
            for (reading, coded) in [(Reading::Strict, first), (Reading::Pdfium, last)] {
                let (font, faults, _) = read_as(&probe.built.data, reading, Limits::DEFAULT);
                assert_eq!(faults, [fault], "{name}");
                let font = font.unwrap();
                let encoding = font.encoding().unwrap();
                assert_eq!(gids(encoding), expected(coded), "{name} {reading:?}");
            }
        }
    }

    /// Format 1 of no ranges (`program-cff-keys-enc1-no-ranges`, with bytes
    /// after it, `-padded`, over a charset in another order, `-cab` and
    /// `-quotes`, and with a supplement, `-sup`): the note's strict reading
    /// gives no code a glyph but by its supplements; PDFium makes no charmap
    /// of it, as of chromium/8152, drawing each code by its glyph's name, so
    /// its reading gives no code a glyph, its supplements' neither, and says
    /// it's format 1 of no entries. And a supplement's faults are told by
    /// both.
    #[test]
    fn pdfium_reads_no_code_of_format_1_of_no_ranges() {
        let cases = [
            ("enc1-no-ranges", false, expected(&[])),
            ("enc1-no-ranges-padded", false, expected(&[])),
            ("enc1-no-ranges-cab", false, expected(&[])),
            ("enc1-no-ranges-quotes", false, expected(&[])),
            ("enc1-no-ranges-sup", true, expected(&[(0x61, 2)])),
        ];
        for (name, supplements, strict) in cases {
            let data = &probe_named(name).built.data;
            for (reading, coded) in [(Reading::Strict, strict), (Reading::Pdfium, expected(&[]))] {
                let (font, faults, _) = read_as(data, reading, Limits::DEFAULT);
                assert_eq!(faults, [], "{name}");
                let font = font.unwrap();
                let encoding = font.encoding().unwrap();
                let read = (encoding.format(), encoding.entries());
                assert_eq!(read, (EncodingFormat::Format1, 0), "{name}");
                assert_eq!(encoding.has_supplements(), supplements, "{name}");
                assert_eq!(gids(encoding), coded, "{name} {reading:?}");
            }
        }

        // Supplements of a SID no glyph has, and a code given twice.
        let sups = supplemented(&encoding_1(&[]), &[(0x61, 100), (0x62, B), (0x62, C)]);
        let built = keyed_by(&[A, B, C], Some(sups)).build();
        let supplement = |i: usize| in_encoding(&built, 2 + 1 + 3 * i);
        let told = [
            (supplement(0), Fault::UnknownGlyph(Sid::new(100))),
            (supplement(2), Fault::RepeatedCode(0x62)),
        ];
        let (font, faults, _) = read_as(&built.data, Reading::Strict, Limits::DEFAULT);
        assert_eq!(faults, told);
        assert_eq!(
            gids(font.unwrap().encoding().unwrap()),
            expected(&[(0x62, 2)])
        );
        let (font, faults, _) = read_as(&built.data, Reading::Pdfium, Limits::DEFAULT);
        assert_eq!(faults, told);
        assert_eq!(gids(font.unwrap().encoding().unwrap()), expected(&[]));
    }

    /// A supplement of `.notdef`, SID 0, for a code the main table gave
    /// (`program-cff-keys-sup-notdef`, of format 0, and `-enc1-sup-notdef`,
    /// of format 1): the note's strict reading keeps the main table's glyph;
    /// PDFium shows the code `.notdef`, as of chromium/8152; and each tells
    /// the supplement's fault. A code given after it is given twice only
    /// where the main table gave it.
    #[test]
    fn pdfium_takes_a_supplement_of_notdef_s_code_away() {
        for (name, main) in [("sup-notdef", 2 + 3), ("enc1-sup-notdef", 2 + 2)] {
            let probe = probe_named(name);
            let fault = (
                in_encoding(&probe.built, main + 1),
                Fault::UnknownGlyph(Sid::NOTDEF),
            );
            let (font, faults, _) = read_as(&probe.built.data, Reading::Strict, Limits::DEFAULT);
            assert_eq!(faults, [fault], "{name}");
            assert_eq!(font.unwrap().encoding().unwrap().gid(0x41), Some(1));
            let (font, faults, _) = read_as(&probe.built.data, Reading::Pdfium, Limits::DEFAULT);
            assert_eq!(faults, [fault], "{name}");
            let font = font.unwrap();
            let encoding = font.encoding().unwrap();
            assert_eq!(encoding.gid(0x41), None, "{name}");
            assert!(encoding.entries() > 0, "{name}");
        }

        // `.notdef` for a code no table gave, then a glyph for it: given
        // once, by either reading.
        let sups = supplemented(&encoding_0(&[0x41]), &[(0x61, 0), (0x61, C)]);
        let built = keyed_by(&[A, B, C], Some(sups)).build();
        let notdef = (in_encoding(&built, 3 + 1), Fault::UnknownGlyph(Sid::NOTDEF));
        for reading in [Reading::Strict, Reading::Pdfium] {
            let (font, faults, _) = read_as(&built.data, reading, Limits::DEFAULT);
            assert_eq!(faults, [notdef], "{reading:?}");
            let font = font.unwrap();
            let coded = expected(&[(0x41, 1), (0x61, 3)]);
            assert_eq!(gids(font.encoding().unwrap()), coded, "{reading:?}");
        }
        // And for a code the main table gave, then a glyph for it, given
        // twice: the last, by PDFium's reading.
        let sups = supplemented(&encoding_0(&[0x41]), &[(0x41, 0), (0x41, C)]);
        let built = keyed_by(&[A, B, C], Some(sups)).build();
        let told = [
            (in_encoding(&built, 3 + 1), Fault::UnknownGlyph(Sid::NOTDEF)),
            (in_encoding(&built, 3 + 4), Fault::RepeatedCode(0x41)),
        ];
        for (reading, glyph) in [(Reading::Strict, 1), (Reading::Pdfium, 3)] {
            let (font, faults, _) = read_as(&built.data, reading, Limits::DEFAULT);
            assert_eq!(faults, told, "{reading:?}");
            assert_eq!(font.unwrap().encoding().unwrap().gid(0x41), Some(glyph));
        }
    }

    /// Format 0 of no codes that ends the data
    /// (`program-cff-keys-no-codes`), of which PDFium reads no program as of
    /// chromium/8152, where the data is the file it read: both readings give
    /// no code a glyph, and say so, with its place, for a caller who has the
    /// file to tell. With bytes after it (`-no-codes-padded`), or with
    /// supplements (`-no-codes-sup`), the same, but the supplements' codes;
    /// and with supplements whose count is cut off, both refuse it.
    #[test]
    fn either_reading_reads_format_0_of_no_codes_that_ends_the_data() {
        let read = [
            ("no-codes", false, expected(&[])),
            ("no-codes-padded", false, expected(&[])),
            ("no-codes-sup", true, expected(&[(0x41, 1)])),
        ];
        for (name, supplements, coded) in read {
            let data = &probe_named(name).built.data;
            for reading in [Reading::Strict, Reading::Pdfium] {
                let (font, faults, _) = read_as(data, reading, Limits::DEFAULT);
                assert_eq!(faults, [], "{name}");
                let font = font.unwrap();
                let encoding = font.encoding().unwrap();
                let read = (encoding.format(), encoding.entries());
                assert_eq!(read, (EncodingFormat::Format0, 0), "{name}");
                assert_eq!(encoding.has_supplements(), supplements, "{name}");
                assert_eq!(gids(encoding), coded, "{name}");
            }
        }

        // With supplements whose count is cut off: refused alike.
        let built = keyed_by(&[A, B, C], Some(vec![0x80, 0])).build();
        let at = place(built.data.len());
        for reading in [Reading::Strict, Reading::Pdfium] {
            let (font, _, _) = read_as(&built.data, reading, Limits::DEFAULT);
            assert_eq!(font.unwrap_err(), Error::Truncated { place: at });
        }
    }

    /// A CIDFont has no encoding by either reading: its `Encoding` is set
    /// aside with the same fault, for the same work.
    #[test]
    fn a_cid_font_has_no_encoding_by_either_reading() {
        let mut by_offset = Built::cid();
        by_offset.encoding = Some(encoding_1(&[]));
        let built = by_offset.build();
        let at = Place::new(Structure::TopDictIndex, built.top_entries[4]);
        let mut work = Vec::new();
        for reading in [Reading::Strict, Reading::Pdfium] {
            let (font, faults, budget) = read_as(&built.data, reading, Limits::DEFAULT);
            assert_eq!(faults, [(at, Fault::CidFontEncoding)]);
            assert!(font.unwrap().encoding().is_none());
            work.push(budget.work_used());
        }
        assert_eq!(work[0], work[1]);
    }

    /// A subset of a font writes the codes its font was read with: the
    /// glyph given a code last, read by [`Reading::Pdfium`], and no code of a
    /// format 1 encoding of no ranges read so, whose supplement the strict
    /// reading writes.
    #[test]
    fn a_subset_writes_the_codes_its_font_was_read_with() {
        let cut = |data: &[u8], reading: Reading| {
            let (font, _, mut budget) = read_as(data, reading, Limits::DEFAULT);
            let font = font.unwrap();
            let glyphs: Vec<u16> = (0..u16::try_from(font.glyph_count()).unwrap()).collect();
            let mut out = Vec::new();
            let subset = font.subset(&glyphs, Keying::Source, &mut budget, (), &mut out);
            assert_eq!(subset.unwrap().glyphs(), glyphs);
            out
        };
        let twice = &probe_named("enc0-twice").built.data;
        for (reading, coded) in [
            (Reading::Strict, [(0x41, 1), (0x43, 3)]),
            (Reading::Pdfium, [(0x41, 2), (0x43, 3)]),
        ] {
            let subset = cut(twice, reading);
            let (font, _, _) = read_font(&subset, Limits::DEFAULT);
            let gids = gids(font.unwrap().encoding().unwrap());
            assert_eq!(gids, expected(&coded), "{reading:?}");
        }
        let sup = &probe_named("enc1-no-ranges-sup").built.data;
        for (reading, coded) in [
            (Reading::Strict, expected(&[(0x61, 2)])),
            (Reading::Pdfium, expected(&[])),
        ] {
            let subset = cut(sup, reading);
            let font = clean(&subset);
            let encoding = font.encoding().unwrap();
            assert!(!matches!(encoding.format(), EncodingFormat::Predefined(_)));
            assert_eq!(gids(encoding), coded, "{reading:?}");
        }
    }
}
