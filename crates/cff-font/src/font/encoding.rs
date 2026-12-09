//! A font's encoding (Technical Note #5176, §§11, 12): the glyph each of the
//! 256 one-byte codes shows, read once, at the read, into a table the
//! encoding holds inline.

use core::num::NonZeroU16;

use super::{Charset, offset_in, offset_operand};
use crate::dict::{Dict, Operator};
use crate::encodings::PredefinedEncoding;
use crate::error::{Error, Malformed};
use crate::fault::{Fault, Place, Sink, Structure};
use crate::limits::Budget;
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
/// ([`Fault::RepeatedCode`]), the table keeps the first.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Encoding {
    /// Its format, or the predefined encoding it is.
    format: EncodingFormat,
    /// Whether it has supplements.
    supplements: bool,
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
    /// holding `strings` strings.
    ///
    /// A predefined encoding takes nothing from the data, and a unit of work
    /// for each of its 256 codes, whose glyphs are looked up by SID in
    /// `charset`. One of the font's own charges `budget` a unit for its
    /// format, one for each entry of format 0 or range of format 1, before
    /// it reads them, and one for each code an entry or range gives one of
    /// the font's glyphs, before it's written to the table; then three for
    /// each supplement, a unit a byte, before it reads them. No encoding
    /// holds working memory. A call that fails leaves it to its caller to
    /// give back what the font's read charged before it.
    pub(super) fn read<S: Sink<Fault>>(
        data: &[u8],
        top: &Dict<'_>,
        charset: &Charset,
        strings: usize,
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
        let mut encoding = Encoding {
            format,
            supplements,
            gids: [None; 256],
        };
        // The format byte is in the data, so each field after it is no
        // further than one past the data's end.
        let count_at = start + 1;
        let Some(&count) = data.get(count_at) else {
            return Err(truncated(count_at));
        };
        let count = usize::from(count);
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
                encoding.give(code, glyph, at, faults);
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
                // No code shows `.notdef`, GID 0 (§11).
                match charset.sid_to_gid(sid).and_then(NonZeroU16::new) {
                    Some(glyph) => encoding.give(code, glyph, at, faults),
                    None => faults.fault(at, Fault::UnknownGlyph(sid)),
                }
            }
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
            // names GID 0: unencoded either way.
            let sid = predefined.sid(code);
            *gid = charset.sid_to_gid(sid).and_then(NonZeroU16::new);
        }
        Ok(Encoding {
            format: EncodingFormat::Predefined(predefined),
            supplements: false,
            gids,
        })
    }

    /// Gives `code` glyph `glyph`, where no glyph has it yet; and where one
    /// has, keeps that, with [`Fault::RepeatedCode`] at `at`.
    fn give<S: Sink<Fault>>(&mut self, code: u8, glyph: NonZeroU16, at: Place, faults: &mut S) {
        let slot = &mut self.gids[usize::from(code)];
        match slot {
            Some(_) => faults.fault(at, Fault::RepeatedCode(code)),
            None => *slot = Some(glyph),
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
    use crate::dict::Number;
    use crate::fixture::{
        Font as Built, FontAt, charset_0, encoding_0, encoding_1, entry, int5, supplemented,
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

    /// Its `Debug` gives its format, its supplements and each code's glyph,
    /// a GID; a font's gives its encoding's format alone.
    #[test]
    fn its_debug_gives_its_format_and_glyphs() {
        let built = named(3, Some(encoding_0(&[65])), Vec::new());
        let font = clean(&built.data);
        let text = format!("{:?}", font.encoding().unwrap());
        assert!(
            text.starts_with("Encoding { format: Format0, supplements: false, gids: [None, "),
            "{text}"
        );
        assert!(text.contains("Some(1)"), "{text}");
        let text = format!("{font:?}");
        assert!(text.contains("encoding: Some(Format0)"), "{text}");
        let text = format!("{:?}", clean(&Built::cid().build().data));
        assert!(text.contains("encoding: None"), "{text}");
    }
}
