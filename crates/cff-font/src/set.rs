//! A font set (Technical Note #5176, §§6-10): the header, and the four
//! INDEXes that follow it, the Name INDEX, the Top DICT INDEX, the String
//! INDEX and the Global Subr INDEX, which "occupy fixed locations" (§2).

use core::fmt;

use crate::error::{Error, Malformed};
use crate::fault::{Fault, Place, Sink, Structure};
use crate::font::{self, Font};
use crate::index::Index;
use crate::limits::{Budget, Caps};
use crate::reading::Reading;
use crate::strings::Sid;

/// The header CFF data begins with (§6, Table 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Header {
    /// The format's major version, 1 for the data this reader reads.
    pub major: u8,
    /// The format's minor version: a later one adds only what a reader of an
    /// earlier one needn't see (§6).
    pub minor: u8,
    /// The header's size in bytes, 4 at the least: where the Name INDEX
    /// begins, a later version's header perhaps longer (§6).
    pub header_size: u8,
    /// The size of offsets counted from the data's first byte (Table 8),
    /// which no field of the format is sized by: a DICT gives its offsets as
    /// DICT numbers. Outside 1 to 4 it's a fault
    /// ([`Fault::HeaderOffsetSize`]) and read on.
    pub offset_size: u8,
}

/// One CFF data's font set: its header and its four fixed INDEXes (§2), read
/// as views of the data.
///
/// A set holds one font or more (§7), each a name in the Name INDEX and a Top
/// DICT in the Top DICT INDEX. The String INDEX holds the strings the fonts
/// name things by past the 391 standard ones ([`FontSet::string`]), and the
/// Global Subr INDEX the subroutines every font's charstrings may call.
///
/// Its `Debug` gives the data's length, the header and where each INDEX is,
/// never the data's bytes.
///
/// ```
/// use cff_font::{Budget, Fault, FontSet, Place, Sid, Structure};
///
/// let data = [
///     1, 0, 4, 1, // the header: version 1.0, 4 bytes, offsets of 1 byte
///     0, 1, 1, 1, 5, b'F', b'o', b'n', b't', // Name INDEX: "Font"
///     0, 1, 1, 1, 1, // Top DICT INDEX: one Top DICT, empty
///     0, 1, 1, 1, 6, b'M', b'e', b'd', b'i', b'a', // String INDEX: "Media"
///     0, 0, // Global Subr INDEX: empty
/// ];
/// let mut budget = Budget::default();
/// let mut faults: Vec<(Place, Fault)> = Vec::new();
/// let set = FontSet::read(&data, &mut budget, &mut faults).unwrap();
/// assert!(faults.is_empty());
///
/// assert_eq!(set.header().major, 1);
/// assert_eq!(set.font_count(), 1);
/// assert_eq!(set.name(0), Some(b"Font".as_slice()));
/// assert_eq!(set.top_dicts().get(0), Some(b"".as_slice()));
/// // SID 391 is the String INDEX's first string; SID 388 a standard one.
/// assert_eq!(set.string(Sid::new(391)), Some(b"Media".as_slice()));
/// assert_eq!(set.string(Sid::new(388)), Some(b"Regular".as_slice()));
/// assert_eq!(set.string(Sid::new(392)), None);
/// assert!(set.global_subrs().is_empty());
/// // The header, each INDEX's count and one, its offsets, and the name's
/// // four bytes.
/// assert_eq!(budget.work_used(), 1 + 2 + 4 + 2 + 2 + 1);
/// ```
#[derive(Clone)]
pub struct FontSet<'a> {
    data: &'a [u8],
    header: Header,
    names: Index<'a>,
    top_dicts: Index<'a>,
    strings: Index<'a>,
    global_subrs: Index<'a>,
    /// The caps it was read under, which its fonts are read under too.
    caps: Caps,
}

impl<'a> FontSet<'a> {
    /// Reads the font set `data` holds: its header, then its Name INDEX at
    /// the header's size, its Top DICT INDEX, its String INDEX and its Global
    /// Subr INDEX, each where the one before it ends (§2). Each departure it
    /// reads past goes to `faults`, at its place.
    ///
    /// It charges `budget` a unit of work for the header and one for each
    /// offset of each INDEX, its count and one, before it's read, and one for
    /// each byte of the Name INDEX's names, which it walks for their order;
    /// and holds no working memory: the set is a view of `data`. It does the
    /// same work and gives the same set whatever `faults` is; where `faults`
    /// wants none, it skips what's done only to find one (the names' order),
    /// charged all the same.
    ///
    /// # Errors
    ///
    /// - [`Error::Version`] where the major version isn't 1;
    /// - [`Error::Truncated`] where the data ends inside the header or an
    ///   INDEX, at the field or object it ends inside;
    /// - [`Error::Malformed`] where the header's size is less than 4
    ///   ([`Malformed::HeaderSize`]), or an INDEX's offsets can't be read:
    ///   their size outside 1 to 4 ([`Malformed::OffsetSize`]), the first not
    ///   1 ([`Malformed::FirstOffset`]), or one less than the one before it
    ///   ([`Malformed::Offsets`]);
    /// - [`Error::NoFont`] where the Name INDEX or the Top DICT INDEX is
    ///   empty;
    /// - [`Error::Exhausted`] where `budget` refuses the work.
    ///
    /// # Faults
    ///
    /// [`Fault::HeaderOffsetSize`], [`Fault::NamesUnsorted`] and
    /// [`Fault::FontCount`], each read past as its docs say.
    pub fn read(
        data: &'a [u8],
        budget: &mut Budget,
        faults: impl Sink<Fault>,
    ) -> Result<FontSet<'a>, Error> {
        FontSet::read_with(data, Caps::DEFAULT, budget, faults)
    }

    /// [`FontSet::read`] under `caps`, which the set's fonts are read under
    /// too: the tests and the fuzz bodies set them small.
    pub(crate) fn read_with(
        data: &'a [u8],
        caps: Caps,
        budget: &mut Budget,
        mut faults: impl Sink<Fault>,
    ) -> Result<FontSet<'a>, Error> {
        // The header, a unit of work, charged before a fault can be found in
        // it.
        budget.charge_work(1)?;
        let Some(&[major, minor, header_size, offset_size]) = data.get(..4) else {
            return Err(Error::Truncated {
                place: Place::new(Structure::Header, data.len()),
            });
        };
        if major != 1 {
            return Err(Error::Version { major, minor });
        }
        if header_size < 4 {
            return Err(Error::Malformed {
                place: Place::new(Structure::Header, 2),
                why: Malformed::HeaderSize(header_size),
            });
        }
        if !(1..=4).contains(&offset_size) {
            faults.fault(
                Place::new(Structure::Header, 3),
                Fault::HeaderOffsetSize(offset_size),
            );
        }
        let header = Header {
            major,
            minor,
            header_size,
            offset_size,
        };

        // The hdrSize field must be used when locating the Name INDEX (§6).
        let at = usize::from(header_size);
        let names = Index::read(data, at, Structure::NameIndex, budget)?;
        if names.is_empty() {
            return Err(Error::NoFont);
        }
        // The names' bytes, which the order check walks where the sink wants
        // faults: charged whatever the sink, so the work is the same.
        let first = names.offset(0).unwrap_or(names.end());
        budget.charge_work(names.end().saturating_sub(first) as u64)?;
        if faults.wants() {
            sorted(&names, &mut faults);
        }
        let top_dicts = Index::read(data, names.end(), Structure::TopDictIndex, budget)?;
        if top_dicts.is_empty() {
            return Err(Error::NoFont);
        }
        if names.len() != top_dicts.len() {
            faults.fault(
                Place::new(Structure::TopDictIndex, top_dicts.start()),
                Fault::FontCount {
                    names: names.len(),
                    top_dicts: top_dicts.len(),
                },
            );
        }
        let strings = Index::read(data, top_dicts.end(), Structure::StringIndex, budget)?;
        let at = strings.end();
        let global_subrs = Index::read(data, at, Structure::GlobalSubrIndex, budget)?;
        Ok(FontSet {
            data,
            header,
            names,
            top_dicts,
            strings,
            global_subrs,
            caps,
        })
    }

    /// The data the set was read from, whole.
    #[must_use]
    pub const fn data(&self) -> &'a [u8] {
        self.data
    }

    /// The header (§6).
    #[must_use]
    pub const fn header(&self) -> Header {
        self.header
    }

    /// The Name INDEX (§7): each font's name, sorted, as stored, a deleted
    /// font's included ([`FontSet::name`]).
    #[must_use]
    pub const fn names(&self) -> &Index<'a> {
        &self.names
    }

    /// The Top DICT INDEX (§8): each font's Top DICT, in the Name INDEX's
    /// order.
    #[must_use]
    pub const fn top_dicts(&self) -> &Index<'a> {
        &self.top_dicts
    }

    /// The String INDEX (§10): the strings the set's fonts name things by
    /// past the standard ones, SID 391 the first ([`FontSet::string`]).
    #[must_use]
    pub const fn strings(&self) -> &Index<'a> {
        &self.strings
    }

    /// The Global Subr INDEX (§16): the subroutines every font's charstrings
    /// may call, by a number a font's bias is added to.
    #[must_use]
    pub const fn global_subrs(&self) -> &Index<'a> {
        &self.global_subrs
    }

    /// How many fonts the set holds: one for each name with a Top DICT, the
    /// lesser of the two INDEXes' counts where they differ
    /// ([`Fault::FontCount`]), and one at the least.
    #[must_use]
    pub fn font_count(&self) -> usize {
        self.names.len().min(self.top_dicts.len())
    }

    /// Font `font`'s name, its PostScript FontName or CIDFontName, as the
    /// Name INDEX stores it: bytes, which the format asks to be printable
    /// ASCII but needn't be (§7). A font deleted from the set without its data
    /// being taken out has a name whose first byte is 0, NUL (§7); it's given
    /// as stored. `None` for a `font` past [`FontSet::font_count`].
    #[must_use]
    pub fn name(&self, font: usize) -> Option<&'a [u8]> {
        match font < self.font_count() {
            true => self.names.get(font),
            false => None,
        }
    }

    /// The string `sid` names (§10): a standard string ([`Sid::standard`]),
    /// or the String INDEX's string at the SID less 391
    /// ([`Sid::string_index`]); `None` for a SID past the String INDEX.
    #[must_use]
    pub fn string(&self, sid: Sid) -> Option<&'a [u8]> {
        match sid.standard() {
            Some(string) => Some(string),
            None => self.strings.get(usize::from(sid.string_index()?)),
        }
    }

    /// Reads font `font` of the set whole: its Top DICT (§9), its CharStrings
    /// INDEX (§14), its charset (§13), and a name-keyed font's encoding
    /// (§12), Private DICT (§15) and Local Subrs (§16); or a CIDFont's (§18),
    /// which has no encoding, and whose Top DICT has
    /// `ROS`: its Font DICT INDEX, the first [`FONT_DICTS`] of its Font DICTs,
    /// each with its Private DICT and Local Subrs, and its FDSelect (§19).
    /// Each departure it reads past goes to `faults`, at its place.
    ///
    /// It charges `budget` a unit of work for each byte of a DICT before it
    /// reads it, a unit for each operand a DICT keeps, a unit for each offset
    /// of an INDEX, its count and one; for a charset of the font's own a unit
    /// for its format, one for each entry of format 0 or range of formats 1
    /// and 2, one for each glyph's rows of its tables, and ⌈log2 n⌉ for each
    /// of the n rows of its inverse, which it sorts in place; for an encoding
    /// of the font's own a unit for its format, one for each entry of format
    /// 0 or range of format 1, one for each code it gives one of the font's
    /// glyphs and three for each supplement, and for a predefined encoding
    /// one for each of its 256 codes; and for an
    /// FDSelect a unit for its format, one for each entry of format 0 or each
    /// range of format 3 and its sentinel, and one for each glyph's row of
    /// its table; and the working memory a DICT's kept operands take
    /// ([`Number`]'s size each), a charset's tables, eight bytes a glyph
    /// (none for a predefined charset), a CIDFont's table of its Font DICTs,
    /// and its FDSelect's table, a byte a glyph, each before it's allocated,
    /// which the font holds ([`Font::held`]) until [`Font::release`] gives it
    /// back. A call that
    /// fails gives back what it charged before it returns its error. It does
    /// the same work and gives the same font whatever `faults` is.
    ///
    /// [`FONT_DICTS`]: crate::FONT_DICTS
    ///
    /// [`Number`]: crate::dict::Number
    ///
    /// # Errors
    ///
    /// - [`Error::NoSuchFont`] where `font` isn't less than
    ///   [`FontSet::font_count`];
    /// - [`Error::Synthetic`] where the font is a synthetic font (§17), whose
    ///   Top DICT has `SyntheticBase`;
    /// - [`Error::Missing`] where its Top DICT has no `CharStrings`; or a
    ///   CIDFont's no `FDArray`, or, of more than one Font DICT, no
    ///   `FDSelect`;
    /// - [`Error::Malformed`] where an offset a DICT gives reaches past the
    ///   data's end, or its entry was set aside for a fault
    ///   ([`Malformed::Offset`]), placed at the DICT entry; where
    ///   the CharStrings, a Local Subr or the Font DICT INDEX can't be read;
    ///   where a charset is of a format past 2, or an encoding past 1, its
    ///   high bit aside ([`Malformed::Format`]); or
    ///   where an FDSelect is of a format but 0 and 3
    ///   ([`Malformed::Format`]), its ranges don't begin at glyph 0
    ///   ([`Malformed::FirstRange`]), they're none, out of order or short of
    ///   the glyphs ([`Malformed::Ranges`]), or a glyph's Font DICT is past
    ///   the font's ([`Malformed::FontDict`]); or where a CIDFont's Private
    ///   DICTs, one Font DICTs share counted once, are of more bytes in all
    ///   than the data has ([`Malformed::Privates`]);
    /// - [`Error::Truncated`] where the data ends inside the CharStrings
    ///   INDEX, a Private DICT, a Local Subr INDEX, the Font DICT INDEX, the
    ///   charset, before it names each glyph, the encoding, its supplements
    ///   among it, or the FDSelect;
    /// - [`Error::NoGlyphs`] where the CharStrings INDEX is empty;
    /// - [`Error::NoFontDicts`] where a CIDFont's Font DICT INDEX is empty;
    /// - [`Error::Exhausted`] where `budget` refuses the work or the memory.
    ///
    /// # Faults
    ///
    /// A DICT's, each read past as its docs say: [`Fault::Reserved`],
    /// [`Fault::DictTruncated`], [`Fault::TrailingOperands`],
    /// [`Fault::UnknownOperator`], [`Fault::TooManyOperands`],
    /// [`Fault::Operands`], [`Fault::Repeated`], [`Fault::Misplaced`],
    /// [`Fault::Order`], [`Fault::Real`], [`Fault::DecimalDigits`],
    /// [`Fault::SidPastMax`], [`Fault::NoString`] and [`Fault::NotFirst`];
    /// a name-keyed font's or a Font DICT's [`Fault::NoPrivate`]; a CIDFont's
    /// [`Fault::FontDicts`], [`Fault::EmptyRange`],
    /// [`Fault::SentinelPastGlyphs`] and [`Fault::NoFdSelect`]; and a
    /// charset's: [`Fault::CidFontPredefinedCharset`],
    /// [`Fault::CharsetShort`], [`Fault::CharsetLong`],
    /// [`Fault::CharsetRange`], [`Fault::RepeatedGlyph`], a CIDFont's
    /// [`Fault::CidPastCount`], and a name-keyed font's [`Fault::SidPastMax`]
    /// and [`Fault::NoString`]; and an encoding's: a CIDFont's
    /// [`Fault::CidFontEncoding`], and a name-keyed font's
    /// [`Fault::CodePastGlyphs`], [`Fault::RepeatedCode`],
    /// [`Fault::CodeRange`], [`Fault::UnknownGlyph`], and a supplement's
    /// [`Fault::SidPastMax`] and [`Fault::NoString`].
    ///
    /// It reads the font as the note has it, [`Reading::Strict`];
    /// [`FontSet::font_as`] reads it by the reading the caller chooses.
    pub fn font(
        &self,
        font: usize,
        budget: &mut Budget,
        faults: impl Sink<Fault>,
    ) -> Result<Font<'a>, Error> {
        self.font_as(font, Reading::Strict, budget, faults)
    }

    /// Reads font `font` of the set whole, as [`FontSet::font`] does, by
    /// `reading`: [`Reading::Strict`], [`FontSet::font`]'s, or
    /// [`Reading::Pdfium`], which reads a font's encoding and charset as
    /// PDFium does where the two part, by the rules its docs give.
    ///
    /// Either reading reads the same structures, tells the same faults,
    /// holds the same working memory ([`Font::held`]) and charges what
    /// [`FontSet::font`] charges, but where [`Reading::Pdfium`]'s charset
    /// rules say otherwise: of a charset whose range runs past 65,535, the
    /// ranges after it, and their faults and work, are each reading's own.
    /// [`Font::reading`] says which reading a font was read by.
    ///
    /// # Errors
    ///
    /// [`FontSet::font`]'s, by either reading, but that [`Reading::Pdfium`]
    /// reads a synthetic font ([`Fault::Synthetic`]) and a format 3
    /// FDSelect whose first range begins after GID 0
    /// ([`Fault::FirstRange`]); and by [`Reading::Pdfium`],
    /// [`Error::CharsetShort`] where a predefined charset names fewer glyphs
    /// than the font has, [`Error::Operands`] where a DICT's entry has fewer
    /// operands than PDFium reads its operator with, [`Error::Malformed`]
    /// where a DICT ends in an escape byte ([`Malformed::Escape`]) or the
    /// header's offSize is past 4 ([`Malformed::OffsetSize`]), and
    /// [`Error::Missing`] for a CIDFont of one Font DICT without FDSelect.
    ///
    /// # Faults
    ///
    /// [`FontSet::font`]'s, the same by either reading to where one refuses
    /// the font; and by [`Reading::Pdfium`], [`Fault::Synthetic`] and
    /// [`Fault::FirstRange`] where it reads on.
    pub fn font_as(
        &self,
        font: usize,
        reading: Reading,
        budget: &mut Budget,
        mut faults: impl Sink<Fault>,
    ) -> Result<Font<'a>, Error> {
        font::read(self, font, reading, budget, &mut faults)
    }

    /// The caps it was read under.
    pub(crate) const fn caps(&self) -> Caps {
        self.caps
    }
}

/// Where the data and each INDEX are, never the data's bytes.
impl fmt::Debug for FontSet<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontSet")
            .field("data_len", &self.data.len())
            .field("header", &self.header)
            .field("names", &self.names)
            .field("top_dicts", &self.top_dicts)
            .field("strings", &self.strings)
            .field("global_subrs", &self.global_subrs)
            .finish()
    }
}

/// Gives [`Fault::NamesUnsorted`] for each name that sorts before the one
/// before it, a deleted font's name, NUL first, left out (§7), while `faults`
/// wants them. It charges nothing itself: it walks the names' bytes, each
/// twice at the most, which [`FontSet::read`] charged a unit each whatever
/// the sink, and only where the sink wants faults, so that the work is the
/// same whatever the sink.
fn sorted(names: &Index<'_>, faults: &mut impl Sink<Fault>) {
    let mut before: Option<&[u8]> = None;
    for (i, name) in names.iter().enumerate() {
        if !faults.wants() {
            return;
        }
        if name.first() == Some(&0) {
            continue;
        }
        if let Some(before) = before
            && name < before
            && let Some(offset) = names.offset(i)
        {
            faults.fault(
                Place::new(Structure::NameIndex, offset),
                Fault::NamesUnsorted,
            );
        }
        before = Some(name);
    }
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::string::ToString;
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::fixture::{self, Font, Set};
    use crate::{Exhausted, Limits};

    /// Reads `data` under `limits`, keeping every fault, and says the work it
    /// took.
    fn read_with(
        data: &[u8],
        limits: Limits,
    ) -> (Result<FontSet<'_>, Error>, Vec<(Place, Fault)>, u64) {
        let mut budget = Budget::new(limits);
        let mut faults = Vec::new();
        let read = FontSet::read(data, &mut budget, &mut faults);
        assert_eq!(budget.working_used(), 0, "a set holds no memory");
        (read, faults, budget.work_used())
    }

    fn read(data: &[u8]) -> (Result<FontSet<'_>, Error>, Vec<(Place, Fault)>, u64) {
        read_with(data, Limits::DEFAULT)
    }

    fn names(names: &[&[u8]]) -> Set {
        Set {
            names: names.iter().map(|name| name.to_vec()).collect(),
            top_dicts: vec![Vec::new(); names.len()],
            ..Set::default()
        }
    }

    #[test]
    fn a_whole_font_reads_as_a_set_of_one() {
        let font = Font::default().build();
        let (set, faults, work) = read(&font.data);
        let set = set.unwrap();
        assert_eq!(faults, []);
        assert_eq!(work, 1 + 2 + Font::NAME.len() as u64 + 2 + 4 + 1);
        assert!(core::ptr::eq(set.data(), font.data.as_slice()));
        assert_eq!(
            set.header(),
            Header {
                major: 1,
                minor: 0,
                header_size: 4,
                offset_size: 1
            }
        );
        assert_eq!(set.font_count(), 1);
        assert_eq!(set.name(0), Some(Font::NAME));
        assert_eq!(set.name(1), None);
        assert_eq!(set.top_dicts().get(0), Some(font.top_dict.as_slice()));
        let at = &font.set;
        for (index, laid) in [
            (set.names(), &at.names),
            (set.top_dicts(), &at.top_dicts),
            (set.strings(), &at.strings),
            (set.global_subrs(), &at.global_subrs),
        ] {
            assert_eq!((index.start(), index.end()), (laid.start, laid.end));
        }
        assert_eq!(set.names().start(), 4);
        assert_eq!(set.global_subrs().end(), font.charstrings.start);
        // The font's own strings, then a standard one.
        for (i, string) in Font::STRINGS.iter().enumerate() {
            assert_eq!(set.string(Sid::new(391 + i as u16)), Some(*string));
        }
        assert_eq!(set.string(Sid::new(391 + 3)), None);
        assert_eq!(set.string(Sid::new(u16::MAX)), None);
        assert_eq!(set.string(Sid::new(1)), Some(&b"space"[..]));
        assert!(set.global_subrs().is_empty());
    }

    #[test]
    fn each_offset_size_reads_the_same_set() {
        for off_size in 1..=4 {
            let font = Font {
                set: Set {
                    off_size: Some(off_size),
                    global_subrs: vec![b"gsubr".to_vec(), vec![11]],
                    ..Font::default().set
                },
                ..Font::default()
            }
            .build();
            let (set, faults, _) = read(&font.data);
            let set = set.unwrap();
            assert_eq!(faults, []);
            for index in [
                set.names(),
                set.top_dicts(),
                set.strings(),
                set.global_subrs(),
            ] {
                assert_eq!(index.offset_size(), off_size);
            }
            assert_eq!(set.name(0), Some(Font::NAME));
            assert_eq!(set.global_subrs().get(0), Some(&b"gsubr"[..]));
            assert_eq!(set.global_subrs().get(1), Some(&[11][..]));
        }
    }

    /// hdrSize says where the Name INDEX begins, past bytes a later version
    /// may put after the four this one knows (§6).
    #[test]
    fn a_header_longer_than_4_bytes_is_stepped_over() {
        let font = Font {
            set: Set {
                header_size: 7,
                ..Font::default().set
            },
            ..Font::default()
        }
        .build();
        assert_eq!(font.data[4..7], [fixture::FILL; 3]);
        let (set, faults, _) = read(&font.data);
        let set = set.unwrap();
        assert_eq!(faults, []);
        assert_eq!(set.header().header_size, 7);
        assert_eq!(set.names().start(), font.set.names.start);
        assert_eq!(set.names().start(), 7);
        assert_eq!(set.name(0), Some(Font::NAME));
    }

    #[test]
    fn a_version_but_1_is_refused_and_any_minor_read() {
        for (major, minor) in [(0, 0), (2, 0), (2, 5), (255, 255)] {
            let data = Set {
                major,
                minor,
                ..names(&[b"A"])
            }
            .build()
            .data;
            assert_eq!(read(&data).0.unwrap_err(), Error::Version { major, minor });
        }
        let data = Set {
            minor: 9,
            ..names(&[b"A"])
        }
        .build()
        .data;
        assert_eq!(read(&data).0.unwrap().header().minor, 9);
    }

    #[test]
    fn a_header_the_data_ends_inside_is_placed_at_its_first_missing_byte() {
        let data = names(&[b"A"]).build().data;
        for len in 0..4 {
            let (set, faults, work) = read(&data[..len]);
            assert_eq!(
                set.unwrap_err(),
                Error::Truncated {
                    place: Place::new(Structure::Header, len)
                }
            );
            assert_eq!((faults, work), (vec![], 1));
        }
    }

    #[test]
    fn a_header_size_below_4_is_malformed() {
        for header_size in [0, 3] {
            let mut data = names(&[b"A"]).build().data;
            data[fixture::HEADER_SIZE] = header_size;
            assert_eq!(
                read(&data).0.unwrap_err(),
                Error::Malformed {
                    place: Place::new(Structure::Header, fixture::HEADER_SIZE),
                    why: Malformed::HeaderSize(header_size)
                }
            );
        }
        // A header size past the data's end: the Name INDEX's count is past it.
        let mut data = names(&[b"A"]).build().data;
        data[fixture::HEADER_SIZE] = 200;
        assert_eq!(
            read(&data).0.unwrap_err(),
            Error::Truncated {
                place: Place::new(Structure::NameIndex, 200)
            }
        );
    }

    #[test]
    fn a_header_offset_size_outside_1_to_4_is_a_fault_read_past() {
        for offset_size in [0, 5, 255] {
            let font = Font {
                set: Set {
                    offset_size: Some(offset_size),
                    ..Font::default().set
                },
                ..Font::default()
            }
            .build();
            let (set, faults, _) = read(&font.data);
            assert_eq!(set.unwrap().header().offset_size, offset_size);
            assert_eq!(
                faults,
                [(
                    Place::new(Structure::Header, fixture::OFFSET_SIZE),
                    Fault::HeaderOffsetSize(offset_size)
                )]
            );
        }
    }

    #[test]
    fn names_in_order_draw_no_fault() {
        let data = names(&[b"", b"A", b"AB", b"Ab", b"B", b"B", b"\xff"])
            .build()
            .data;
        let (set, faults, _) = read(&data);
        assert_eq!(set.unwrap().font_count(), 7);
        assert_eq!(faults, []);
    }

    #[test]
    fn a_name_before_the_one_before_it_is_a_fault_at_its_place() {
        let set = names(&[b"Bravo", b"Alpha", b"Charlie", b"AB", b"A"]).build();
        let (font_set, faults, _) = read(&set.data);
        assert_eq!(font_set.unwrap().name(1), Some(&b"Alpha"[..]));
        let at = |i: usize| Place::new(Structure::NameIndex, set.names.objects[i]);
        assert_eq!(
            faults,
            [
                (at(1), Fault::NamesUnsorted),
                (at(3), Fault::NamesUnsorted),
                (at(4), Fault::NamesUnsorted)
            ]
        );
    }

    /// A deleted font's name, NUL first, is left out of the order (§7): the
    /// names either side of it are compared.
    #[test]
    fn a_deleted_name_out_of_order_is_no_fault() {
        let set = names(&[b"Alpha", b"\0eleted", b"Bravo"]).build();
        let (font_set, faults, _) = read(&set.data);
        let font_set = font_set.unwrap();
        assert_eq!(faults, []);
        assert_eq!(font_set.font_count(), 3);
        assert_eq!(font_set.name(1), Some(&b"\0eleted"[..]), "as stored");
        // And it's no name to compare with: Bravo after it is compared with
        // Alpha, and Alpha after it with Bravo.
        let set = names(&[b"Bravo", b"\0", b"Alpha"]).build();
        let (_, faults, _) = read(&set.data);
        assert_eq!(
            faults,
            [(
                Place::new(Structure::NameIndex, set.names.objects[2]),
                Fault::NamesUnsorted
            )]
        );
    }

    /// The order is checked only where the sink wants faults: an `Option`
    /// stops it at the first, and `()` skips it, with the same work.
    #[test]
    fn the_names_are_compared_only_for_a_sink_that_wants_faults() {
        let set = names(&[b"C", b"B", b"A"]).build();
        let mut budget = Budget::default();
        let mut first = None;
        FontSet::read(&set.data, &mut budget, &mut first).unwrap();
        assert_eq!(
            first,
            Some((
                Place::new(Structure::NameIndex, set.names.objects[1]),
                Fault::NamesUnsorted
            ))
        );
        let mut quiet = Budget::default();
        FontSet::read(&set.data, &mut quiet, ()).unwrap();
        assert_eq!(quiet, budget);
    }

    /// The names' bytes are charged a unit each, whatever the sink, before
    /// their order is checked: two names of 4 KiB, alike but for the last
    /// byte, are 8 KiB of work, and one unit short is refused with `()` as
    /// with a `Vec`.
    #[test]
    fn the_names_bytes_are_charged_whatever_the_sink() {
        let long = |last: u8| [vec![b'A'; 4095], vec![last]].concat();
        let set = names(&[&long(b'B'), &long(b'A')]).build();
        let (read_set, faults, work) = read(&set.data);
        read_set.unwrap();
        let at = Place::new(Structure::NameIndex, set.names.objects[1]);
        assert_eq!(faults, [(at, Fault::NamesUnsorted)]);
        // The header, the Name INDEX's three offsets and 8 KiB of names, then
        // the Top DICT INDEX's three, and the two empty INDEXes' one each.
        assert_eq!(work, 1 + 3 + 8192 + 3 + 1 + 1);
        let mut quiet = Budget::default();
        FontSet::read(&set.data, &mut quiet, ()).unwrap();
        assert_eq!(quiet.work_used(), work);
        let short = Limits::DEFAULT.with_work(1 + 3 + 8191);
        let (refused, _, _) = read_with(&set.data, short);
        let exhausted = |read: &Result<FontSet<'_>, Error>| {
            matches!(read, Err(Error::Exhausted(Exhausted::Work { .. })))
        };
        assert!(exhausted(&refused), "{refused:?}");
        let mut quiet = Budget::new(short);
        assert!(exhausted(&FontSet::read(&set.data, &mut quiet, ())));
    }

    #[test]
    fn counts_that_differ_are_a_fault_and_the_lesser_the_fonts() {
        for (names, top_dicts) in [(3, 2), (1, 4)] {
            let built = Set {
                names: (0..names).map(|i| vec![b'A' + i]).collect(),
                top_dicts: vec![Vec::new(); usize::from(top_dicts)],
                ..Set::default()
            }
            .build();
            let (set, faults, _) = read(&built.data);
            let set = set.unwrap();
            let fonts = usize::from(names.min(top_dicts));
            assert_eq!(set.font_count(), fonts);
            assert_eq!(set.name(fonts - 1), Some(&[b'A' + fonts as u8 - 1][..]));
            assert_eq!(set.name(fonts), None);
            assert_eq!(
                faults,
                [(
                    Place::new(Structure::TopDictIndex, built.top_dicts.start),
                    Fault::FontCount {
                        names: usize::from(names),
                        top_dicts: usize::from(top_dicts)
                    }
                )]
            );
        }
    }

    #[test]
    fn a_set_without_a_name_or_a_top_dict_has_no_font() {
        let no_name = Set {
            top_dicts: vec![Vec::new()],
            ..Set::default()
        };
        let no_top_dict = Set {
            names: vec![b"A".to_vec()],
            ..Set::default()
        };
        for set in [no_name, no_top_dict, Set::default()] {
            assert_eq!(read(&set.build().data).0.unwrap_err(), Error::NoFont);
        }
    }

    #[test]
    fn an_index_that_cant_be_read_is_an_error_placed_in_its_structure() {
        let font = Font::default().build();
        let at = &font.set;
        for (structure, laid) in [
            (Structure::NameIndex, &at.names),
            (Structure::TopDictIndex, &at.top_dicts),
            (Structure::StringIndex, &at.strings),
        ] {
            let mut data = font.data.clone();
            data[laid.offset_size] = 5;
            assert_eq!(
                read(&data).0.unwrap_err(),
                Error::Malformed {
                    place: Place::new(structure, laid.offset_size),
                    why: Malformed::OffsetSize(5)
                }
            );
        }
        // The empty Global Subr INDEX cut short.
        let data = &font.data[..at.global_subrs.start + 1];
        assert_eq!(
            read(data).0.unwrap_err(),
            Error::Truncated {
                place: Place::new(Structure::GlobalSubrIndex, at.global_subrs.start)
            }
        );
    }

    /// The work a reading takes is its limit: it reads at the limit exactly,
    /// and one unit short is refused, with what's used left as it was.
    #[test]
    fn the_work_reads_at_its_limit_exactly_and_not_one_short() {
        let font = Font::default().build();
        let (_, _, work) = read(&font.data);
        let (set, _, used) = read_with(&font.data, Limits::DEFAULT.with_work(work));
        assert!(set.is_ok());
        assert_eq!(used, work);
        let (set, faults, used) = read_with(&font.data, Limits::DEFAULT.with_work(work - 1));
        assert_eq!(
            set.unwrap_err(),
            Error::Exhausted(Exhausted::Work {
                used: work - 1,
                requested: 1,
                limit: work - 1
            })
        );
        assert_eq!((faults, used), (vec![], work - 1));
        // And the set holds no working memory: none is needed.
        let (set, _, _) = read_with(&font.data, Limits::DEFAULT.with_working(0));
        assert!(set.is_ok());
    }

    #[test]
    fn its_debug_says_where_things_are_and_never_a_byte_of_the_data() {
        let marker = b"Qz7Marker";
        let font = Font {
            names: vec![marker.to_vec()],
            set: Set {
                strings: vec![marker.to_vec(), marker.to_vec(), marker.to_vec()],
                global_subrs: vec![marker.to_vec()],
                ..Font::default().set
            },
            charstrings: vec![marker.to_vec(), marker.to_vec()],
            ..Font::default()
        }
        .build();
        let set = read(&font.data).0.unwrap();
        assert_eq!(set.name(0), Some(&marker[..]));
        for text in [format!("{set:?}"), format!("{set:#?}")] {
            fixture::assert_holds_no(&text, marker);
            assert!(text.contains("data_len"), "{text}");
        }
        let header = set.header();
        for text in [format!("{header:?}"), format!("{header:#?}")] {
            fixture::assert_holds_no(&text, marker);
        }
        // An error and a fault say no byte either.
        let errors = [
            Error::NoFont,
            Error::Version { major: 2, minor: 0 },
            Error::Truncated {
                place: Place::new(Structure::NameIndex, 4),
            },
        ];
        for error in errors {
            fixture::assert_holds_no(&format!("{error:?} {error}"), marker);
        }
    }

    #[test]
    fn errors_and_faults_say_what_and_where() {
        let truncated = Error::Truncated {
            place: Place::new(Structure::NameIndex, 9),
        };
        assert_eq!(
            truncated.to_string(),
            "the data ends inside the Name INDEX at offset 9"
        );
        let malformed = Error::Malformed {
            place: Place::new(Structure::TopDictIndex, 30),
            why: Malformed::FirstOffset(0),
        };
        assert_eq!(
            malformed.to_string(),
            "malformed Top DICT INDEX at offset 30: a first offset of 0, where it's always 1"
        );
        assert_eq!(
            Error::Version { major: 2, minor: 0 }.to_string(),
            "CFF version 2.0, where this reader reads major version 1"
        );
        assert_eq!(
            Fault::FontCount {
                names: 2,
                top_dicts: 1
            }
            .to_string(),
            "2 names and 1 Top DICTs, where each font has one of each"
        );
    }
}
