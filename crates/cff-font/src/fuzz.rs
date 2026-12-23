//! What the fuzz bodies check, which the unit tests check too: a budget's
//! promises under any series of charges and releases, the format's fixed
//! tables' answers for any number, a real's decimal for any sign, significand
//! and exponent, a font set's and its fonts' reading of any bytes, a font of
//! any shape read back as it was built, a glyph's analysis of any
//! charstrings ([`charstrings`], [`programs`]), a glyph's drawing of any
//! charstrings ([`outlines`]), and a subset of any font, of
//! any glyphs, keyed any way ([`subset`]). It's compiled only for tests and
//! under `--cfg cff_font_fuzzing`, which the crate's own fuzz builds set
//! beside cargo-fuzz's `--cfg fuzzing`: a crate that fuzzes its own code
//! builds this one as a caller does.

use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use core::hash::{Hash, Hasher};
use core::mem::size_of;

use crate::dict::{Decimal, Dict, Number, Operands, Operator, Table, VARIANTS};
use crate::fixture::{self, Font, Operand, Set, entry, entry_of, int, op, real};
use crate::font::{CHARSET_ROW_BYTES, FONT_DICT_BYTES};
use crate::limits::Caps;
use crate::{
    Budget, CharsetFormat, DICT_OPERANDS, EncodingFormat, Error, Exhausted, FONT_DICTS, Fault,
    FontSet, Index, Limits, Place, PredefinedCharset, PredefinedEncoding, Private, Reading, Ros,
    Sid, Sink, Structure, Subrs,
};

pub(crate) mod charstring;
pub(crate) mod outline;
pub(crate) mod subset;

pub use charstring::{CHARSTRINGS_WORK, Reached, charstrings, program_seeds, programs};
pub use outline::{Drew, OUTLINES_WORK, outlines};
pub use subset::{SUBSET_OUTPUT, SUBSET_WORK, SubsetSeed, Wrote, subset, subset_seeds};

/// A font set's reading of any bytes keeps its promises: it doesn't panic; it
/// reads the same set, or fails the same way, with the same work, whatever its
/// sink (`()`, an `Option` or a `Vec`), and the `Vec` holds no more faults than
/// the units of work charged; it holds no working memory; a budget of the work
/// it took reads the same, and one unit less is refused for the work, as is a
/// budget taken from the input's first two bytes exactly where the reading
/// took more; and every lookup of the set it reads is inside the data and
/// inside its INDEX: each object where the one before it ends, the last where
/// its INDEX does, and each INDEX where the one before it ends.
///
/// And the fonts of a set it reads that the input picks ([`Pick`]), up to
/// [`FONTS`] of them, from any of the set's, under the default caps or under
/// a cap on a DICT's operands from the input's last byte, by each
/// [`Reading`], each under what's left of [`FONTS_WORK`] ([`fonts`]), keep
/// the same promises ([`font`]): faults no more than its work; its memory
/// held as long as the font is, and given back by `release`, or by the call
/// itself where it fails; every lookup of the font inside the data, each
/// DICT's entries what their operators take and of their DICT's own, each
/// glyph's Font DICT one the font has and its Private DICT that Font DICT's,
/// its charset's lookups each other's inverse ([`charset_views`]), and its
/// encoding's codes each a glyph from 1 below the glyph count, a CIDFont
/// having none ([`encoding_views`]); where the input picks it, the same
/// font, or the same error, and the same work and memory, whatever the sink;
/// and where the input picks it, its work and memory limits exactly the
/// read's, and one unit short of either refused, as is a budget from the
/// input where the read took more. And its two readings tell the same
/// faults, and read the same font, or refuse it the same way, for the same
/// work, but where [`Reading::Pdfium`] reads its encoding or charset
/// otherwise ([`alike`]).
///
/// Each input so takes a few reads of a font, and the inputs together take
/// every check; gives what it took ([`Took`]).
#[must_use]
pub fn container(data: &[u8]) -> Took {
    contained(data, Checks::Picked)
}

/// Which of [`container`]'s checks it makes of a set's fonts: those the input
/// picks ([`Pick::of`]), or every one, of the first [`FONTS`] fonts under
/// each caps, as the unit tests make them of their inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Checks {
    /// Those the input picks.
    Picked,
    /// Every one.
    #[cfg(test)]
    Every,
}

/// [`container`]'s checks of `data`, those `checks` says.
fn contained(data: &[u8], checks: Checks) -> Took {
    let mut took = Took::default();
    let (quiet, budget) = read(data, Limits::DEFAULT, ());
    let mut first: Option<(Place, Fault)> = None;
    let (one, first_budget) = read(data, Limits::DEFAULT, &mut first);
    let mut every: Vec<(Place, Fault)> = Vec::new();
    let (all, every_budget) = read(data, Limits::DEFAULT, &mut every);
    same(&quiet, &one);
    same(&quiet, &all);
    assert_eq!(first_budget, budget, "the work moved with the sink");
    assert_eq!(every_budget, budget, "the work moved with the sink");
    assert_eq!(first, every.first().copied());
    let used = budget.work_used();
    assert!(used >= 1, "the header is a unit of work");
    assert!(
        every.len() as u64 <= used,
        "{} faults on {used} units of work",
        every.len()
    );
    assert_eq!(budget.working_used(), 0, "a set holds no memory");
    for (place, _) in &every {
        assert!(place.offset <= data.len(), "{place:?}");
    }
    if let Ok(set) = &quiet {
        views(set, data);
        took.sets += 1;
        let picks = match checks {
            Checks::Picked => &[Pick::of(data)][..],
            #[cfg(test)]
            Checks::Every => &Pick::EVERY,
        };
        for &pick in picks {
            let caps = match pick.capped {
                false => Caps::DEFAULT,
                true => {
                    let operands = data.last().copied().unwrap_or(0);
                    Caps::DEFAULT.with_dict_operands(usize::from(operands) % (DICT_OPERANDS + 1))
                }
            };
            let set = FontSet::read_with(data, caps, &mut Budget::default(), ());
            let set = set.expect("the set read once");
            fonts(&set, caps, data, FONTS_WORK, pick, &mut took);
        }
    }

    // A budget of the work the reading took reads the same, with no working
    // memory at all; one unit less is refused.
    let exact = Limits::DEFAULT.with_work(used).with_working(0);
    let (at_limit, exact) = read(data, exact, ());
    same(&at_limit, &quiet);
    assert_eq!(exact.work_used(), used);
    let (short, _) = read(data, Limits::DEFAULT.with_work(used - 1), ());
    assert!(
        matches!(short, Err(Error::Exhausted(Exhausted::Work { .. }))),
        "{short:?}"
    );

    // A small budget from the input's first two bytes: refused exactly where
    // the reading took more work, the same reading where it didn't.
    let small = u64::from(u16::from_be_bytes([
        data.first().copied().unwrap_or(0),
        data.get(1).copied().unwrap_or(0),
    ]));
    let (small_read, small_budget) = read(data, Limits::DEFAULT.with_work(small), ());
    match small_read {
        Err(Error::Exhausted(Exhausted::Work { .. })) => assert!(used > small),
        other => {
            assert!(used <= small);
            same(&other, &quiet);
            assert_eq!(small_budget.work_used(), used);
        }
    }
    took
}

/// What [`container`] took of the checks an input may pick: the sets it read
/// whole, the fonts it read of them, each by both readings, and how many of
/// those under each caps, through each sink and compared or not, and at their
/// limits or not. Added over many inputs ([`Took::merge`]), it says whether
/// they took every check.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Took {
    /// The sets read whole, whose fonts it read.
    pub sets: u64,
    /// The fonts read, each by both readings, up to the first refused for
    /// [`FONTS_WORK`].
    pub fonts: u64,
    /// Those after the first of their set.
    pub later: u64,
    /// The furthest of them into its set: its index.
    pub furthest: usize,
    /// Those read under the default caps, and under a cap on a DICT's
    /// operands.
    pub caps: [u64; 2],
    /// Those read through every sink and compared, and those read through a
    /// `Vec` alone.
    pub sinks: [u64; 2],
    /// Those read again at their limits, one short of each and under a
    /// budget from the input, and those not.
    pub limits: [u64; 2],
}

impl Took {
    /// What `self` and `other` took, together.
    pub fn merge(&mut self, other: &Took) {
        self.sets += other.sets;
        self.fonts += other.fonts;
        self.later += other.later;
        self.furthest = self.furthest.max(other.furthest);
        for (all, more) in [
            (&mut self.caps, &other.caps),
            (&mut self.sinks, &other.sinks),
            (&mut self.limits, &other.limits),
        ] {
            all[0] += more[0];
            all[1] += more[1];
        }
    }

    /// Whether every check was taken: a set read, a font after the first of
    /// its set where `later`, and each side of each choice.
    pub fn every(&self, later: bool) -> bool {
        let sides = [self.caps, self.sinks, self.limits];
        self.sets > 0
            && self.fonts > 0
            && (!later || self.later > 0)
            && sides.iter().flatten().all(|&n| n > 0)
    }
}

/// What [`container`] reads of a set's fonts, and how, chosen by the input's
/// hash ([`Pick::of`]): the fonts from `start`, `stride` apart, up to
/// [`FONTS`] of them, each taken modulo the set's count, so that any font of
/// a set is reached; under the default caps or under a cap on a DICT's
/// operands; through every sink and compared, or through a `Vec` alone; and
/// read again at its limits, or not. So an input takes a few reads, and
/// every check is taken by about an eighth of the inputs or more, whatever
/// their bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pick {
    /// The first font read, modulo the set's count.
    start: usize,
    /// How far each font read is from the one before it, modulo the set's
    /// count, and one more.
    stride: usize,
    /// Whether the fonts are read under a cap on a DICT's operands.
    capped: bool,
    /// Whether each read is made through each sink and compared.
    sinks: bool,
    /// Whether each read is made again at its limits, one short of each, and
    /// under a budget from the input.
    limits: bool,
}

impl Pick {
    /// Every check of the first [`FONTS`] fonts, under the default caps and
    /// under a cap on a DICT's operands ([`Checks::Every`]).
    #[cfg(test)]
    const EVERY: [Pick; 2] = [
        Pick {
            start: 0,
            stride: 0,
            capped: false,
            sinks: true,
            limits: true,
        },
        Pick {
            start: 0,
            stride: 0,
            capped: true,
            sinks: true,
            limits: true,
        },
    ];

    /// What `data` picks: by the bits of its hash, so that inputs alike but
    /// for a byte pick apart, and the seeds, many of them one font changed a
    /// little, pick every way among them. Half are capped, an eighth
    /// compared through every sink, and an eighth read at their limits:
    /// reads that, taken on every input, would take most of its time, as a
    /// font's read through each sink, at its limits and one short of each
    /// is six reads more than its own.
    fn of(data: &[u8]) -> Pick {
        let mut hasher = Fnv::new();
        hasher.write(data);
        let bits = mix(hasher.finish());
        Pick {
            start: (bits >> 8) as u16 as usize,
            stride: (bits >> 24) as u16 as usize,
            capped: bits & 1 == 1,
            sinks: (bits >> 1) & 7 == 0,
            limits: (bits >> 4) & 7 == 0,
        }
    }

    /// The fonts picked of a set of `count`, by their indexes.
    fn indexes(self, count: usize) -> impl Iterator<Item = usize> {
        let (start, stride) = match count {
            0 => (0, 1),
            _ => (self.start % count, 1 + self.stride % count),
        };
        (start..count).step_by(stride).take(FONTS)
    }
}

/// FNV-1a, a hash of bytes, for [`Pick::of`] and [`hash`]: any hasher will
/// do, as two values that hash apart under one aren't equal.
struct Fnv(u64);

impl Fnv {
    /// FNV-1a's offset basis.
    fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

/// A 64-bit hash's bits mixed, MurmurHash3's finalizer, so that every bit of
/// [`Fnv`]'s hash, whose low bits are each the low bits of the input's alone,
/// turns on every byte.
fn mix(mut bits: u64) -> u64 {
    bits ^= bits >> 33;
    bits = bits.wrapping_mul(0xff51_afd7_ed55_8ccd);
    bits ^= bits >> 33;
    bits = bits.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    bits ^ bits >> 33
}

/// Reads `data`'s set under `limits` with `faults`, giving the budget back.
fn read<S: crate::Sink<Fault>>(
    data: &[u8],
    limits: Limits,
    faults: S,
) -> (Result<FontSet<'_>, Error>, Budget) {
    let mut budget = Budget::new(limits);
    let set = FontSet::read(data, &mut budget, faults);
    (set, budget)
}

/// Asserts two readings of one data are the same: the same error, or sets of
/// the same header and INDEXes.
fn same(a: &Result<FontSet<'_>, Error>, b: &Result<FontSet<'_>, Error>) {
    match (a, b) {
        (Ok(a), Ok(b)) => {
            assert!(core::ptr::eq(a.data(), b.data()));
            assert_eq!(a.header(), b.header());
            for (a, b) in indexes(a).into_iter().zip(indexes(b)) {
                assert_eq!(
                    (a.start(), a.end(), a.len(), a.offset_size()),
                    (b.start(), b.end(), b.len(), b.offset_size())
                );
            }
        }
        (Err(a), Err(b)) => assert_eq!(a, b),
        (a, b) => panic!("{a:?} and {b:?}"),
    }
}

/// The set's four INDEXes, in the data's order.
fn indexes<'a, 'b>(set: &'b FontSet<'a>) -> [&'b Index<'a>; 4] {
    [
        set.names(),
        set.top_dicts(),
        set.strings(),
        set.global_subrs(),
    ]
}

/// What [`container`] holds of a set it read: every lookup inside the data
/// and its INDEX, each INDEX after the one before it, and the names and
/// strings the INDEXes'.
fn views(set: &FontSet<'_>, data: &[u8]) {
    assert!(core::ptr::eq(set.data(), data));
    let header = set.header();
    assert_eq!(
        [
            header.major,
            header.minor,
            header.header_size,
            header.offset_size
        ],
        data[..4]
    );
    assert_eq!(header.major, 1);
    let mut at = usize::from(header.header_size);
    assert!(at >= 4);
    for index in indexes(set) {
        assert_eq!(index.start(), at, "{index:?}");
        assert!(index.end() <= data.len(), "{index:?}");
        let mut object = match index.is_empty() {
            true => {
                assert_eq!(index.offset_size(), 0);
                index.start() + 2
            }
            false => {
                assert!((1..=4).contains(&index.offset_size()), "{index:?}");
                index.start() + 3 + (index.len() + 1) * usize::from(index.offset_size())
            }
        };
        assert_eq!(index.iter().len(), index.len());
        for (i, item) in index.iter().enumerate() {
            assert_eq!(index.offset(i), Some(object), "{index:?} object {i}");
            assert_eq!(index.get(i), Some(item));
            assert_eq!(&data[object..object + item.len()], item);
            object += item.len();
        }
        assert_eq!(object, index.end(), "{index:?}");
        assert_eq!(index.get(index.len()), None);
        assert_eq!(index.offset(index.len()), None);
        at = index.end();
    }

    let fonts = set.font_count();
    assert!(fonts >= 1);
    assert_eq!(fonts, set.names().len().min(set.top_dicts().len()));
    for font in 0..fonts {
        assert_eq!(set.name(font), set.names().get(font));
    }
    assert_eq!(set.name(fonts), None);

    let strings = set.strings().len();
    let last = Sid::STANDARD_STRINGS as usize + strings;
    let named = [0, 1, 390, 391, last.saturating_sub(1), last, 64_999, 65_535];
    let from_data = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&n| u16::from_be_bytes(n));
    for n in named
        .into_iter()
        .filter_map(|n| u16::try_from(n).ok())
        .chain(from_data.take(64))
    {
        let sid = Sid::new(n);
        let string = set.string(sid);
        match sid.string_index() {
            None => assert_eq!(string, sid.standard()),
            Some(i) => assert_eq!(string, set.strings().get(usize::from(i))),
        }
        assert_eq!(string.is_some(), usize::from(n) < last, "SID {n}");
    }
}

/// The working memory a budget holds before a font's read, so that what the
/// read gives back is seen to be its own.
const HELD: usize = 7;

/// How many fonts of a set [`container`] reads at the most, of those the
/// input picks ([`Pick`]): a set's fonts are read alike, so more add time and
/// no code reached. Each is read once to seven times by each reading
/// (through a `Vec`, and where the input picks them, through the other two
/// sinks, at the limits it took and one short of each, under a budget from
/// the input), and the fonts of a set may share their structures, so without
/// it a set of 4,096 bytes, of a hundred CIDFonts that share one Font DICT
/// INDEX of 256 Font DICTs, half a megabyte of working memory a read, takes
/// the fuzz build past libFuzzer's ten seconds, though each font reads well
/// inside the default limits.
const FONTS: usize = 8;

/// The work [`container`] gives the fonts it reads under one caps, all of
/// them by both readings together: each read is under what's left, and those
/// after the first it refuses are left unread, so that an input's time is
/// bounded however large it is.
const FONTS_WORK: u64 = 1 << 21;

/// [`container`]'s reading of `set`'s fonts under `caps`: those `pick`
/// picks, each by [`Reading::Strict`] and then by [`Reading::Pdfium`], each
/// read under what's left of `work` ([`FONTS_WORK`]), up to and with the
/// first its limits refuse; and of a font both read, the two alike
/// ([`alike`]), told to `took`. Giving how many fonts it read, and the work
/// the reads it didn't refuse took.
fn fonts(
    set: &FontSet<'_>,
    caps: Caps,
    data: &[u8],
    work: u64,
    pick: Pick,
    took: &mut Took,
) -> (usize, u64) {
    let mut left = work;
    let mut read = 0;
    'fonts: for index in pick.indexes(set.font_count()) {
        read += 1;
        let mut told = Vec::new();
        for reading in [Reading::Strict, Reading::Pdfium] {
            let limits = Limits::DEFAULT.with_work(left);
            match font(set, index, reading, caps, data, limits, pick) {
                // Within what was left, as the budget holds it.
                Some(one) => {
                    left -= one.work;
                    told.push(one);
                }
                None => break 'fonts,
            }
        }
        alike(&told[0], &told[1], data);
        took.fonts += 1;
        took.later += u64::from(index > 0);
        took.furthest = took.furthest.max(index);
        took.caps[usize::from(pick.capped)] += 1;
        took.sinks[usize::from(!pick.sinks)] += 1;
        took.limits[usize::from(!pick.limits)] += 1;
    }
    (read, work - left)
}

/// What one reading of a font told [`container`]: the work it took, its
/// parts or its error, and its faults.
struct Told<'a> {
    work: u64,
    read: Result<Parts<'a>, Error>,
    faults: Vec<(Place, Fault)>,
}

/// What [`container`] holds of a font's two readings, `strict` and `pdfium`:
/// the same faults; the same error, for the same work; or the same parts,
/// for the same work, but for the encoding's codes. Its format, whether it
/// has supplements and how many entries it has are the same; a format 1
/// encoding of no ranges gives no code by [`Reading::Pdfium`]; and any other
/// gives each code the same glyph by both, but a code a fault says was given
/// twice, or given `.notdef` by a supplement. A font whose charset has a
/// range past 65,535 ([`Fault::CharsetRange`]) is read on by each reading
/// as its own; and one whose predefined charset is short of its glyphs
/// ([`Fault::CharsetShort`]) is refused by [`Reading::Pdfium`] there, its
/// faults the strict reading's to there, for no more work.
///
/// And where one reading refuses a font the other reads on, the one that
/// stops first tells the other's faults to there, for no more work
/// ([`parted`]).
fn alike(strict: &Told<'_>, pdfium: &Told<'_>, data: &[u8]) {
    let told = |fault: fn(&Fault) -> bool| strict.faults.iter().any(|(_, f)| fault(f));
    if told(|fault| *fault == Fault::CharsetRange) {
        return;
    }
    if parted(strict, pdfium) {
        return;
    }
    if let Err(Error::CharsetShort { .. }) = pdfium.read {
        assert!(told(|fault| matches!(fault, Fault::CharsetShort { .. })));
        assert!(strict.faults.starts_with(&pdfium.faults));
        assert!(pdfium.work <= strict.work);
        return;
    }
    assert_eq!(
        pdfium.faults, strict.faults,
        "the readings told other faults"
    );
    assert_eq!(pdfium.work, strict.work);
    let (strict_parts, pdfium_parts) = match (&strict.read, &pdfium.read) {
        (Ok(strict), Ok(pdfium)) => (strict, pdfium),
        (Err(strict_error), Err(pdfium_error)) => {
            assert_eq!(pdfium_error, strict_error);
            return;
        }
        (strict, pdfium) => panic!("refused by one reading: {strict:?} and {pdfium:?}"),
    };
    let (mut strict_rest, mut pdfium_rest) = (strict_parts.clone(), pdfium_parts.clone());
    let (strict_encoding, pdfium_encoding) =
        (strict_rest.encoding.take(), pdfium_rest.encoding.take());
    assert_eq!(pdfium_rest, strict_rest);
    let (Some(strict_encoding), Some(pdfium_encoding)) = (strict_encoding, pdfium_encoding) else {
        return;
    };
    let read = |(format, supplements, entries, _): &Encoded| (*format, *supplements, *entries);
    assert_eq!(read(&pdfium_encoding), read(&strict_encoding));
    if (strict_encoding.0, strict_encoding.2) == (EncodingFormat::Format1, 0) {
        assert!(pdfium_encoding.3.iter().all(Option::is_none));
        return;
    }
    // The codes a supplement gave `.notdef`, by its code's byte.
    let notdef = |code: u8| {
        (strict.faults.iter()).any(|&(place, fault)| {
            fault == Fault::UnknownGlyph(Sid::NOTDEF)
                && place.structure == Structure::Encoding
                && data.get(place.offset) == Some(&code)
        })
    };
    let codes = strict_encoding.3.iter().zip(&pdfium_encoding.3);
    for (code, (strict_gid, pdfium_gid)) in (0..=u8::MAX).zip(codes) {
        let repeated = (strict.faults.iter()).any(|&(_, fault)| fault == Fault::RepeatedCode(code));
        if !repeated && !notdef(code) {
            assert_eq!(strict_gid, pdfium_gid, "code {code}");
        }
    }
}

/// Whether a font's two readings part at a rule that has one refuse what
/// the other reads on, holding what [`alike`] holds of them where they do.
///
/// A synthetic font is refused by the strict reading at its Top DICT, and
/// read by PDFium's by its own entries ([`Fault::Synthetic`]), unless
/// PDFium's refuses that DICT. An FDSelect whose first range begins after
/// glyph 0 is refused by the strict reading there, and read on by PDFium's
/// ([`Fault::FirstRange`]). A DICT with an entry short of the operands
/// PDFium reads it with, or that ends in an escape byte, is refused by
/// PDFium's ([`Error::Operands`], [`Malformed::Escape`](crate::Malformed::Escape))
/// after its entries' faults; so is data whose header's offSize is past 4,
/// before its Top DICT; and so is a CIDFont of one Font DICT and no
/// FDSelect, which the strict reading reads ([`Fault::NoFdSelect`]). The
/// reading that stops first tells the other's faults to there, for no more
/// work.
fn parted(strict: &Told<'_>, pdfium: &Told<'_>) -> bool {
    let first = |first: &Told<'_>, other: &Told<'_>| {
        assert!(other.faults.starts_with(&first.faults));
        assert!(first.work <= other.work);
    };
    let told =
        |told: &Told<'_>, fault: fn(&Fault) -> bool| told.faults.iter().any(|(_, f)| fault(f));
    // Where PDFium's reading refused by a rule of its own for a DICT or the
    // header.
    let refused = |error: &Error| match error {
        Error::Operands { place, .. } => Some(place.structure),
        Error::Malformed { place, why } => match (why, place.structure) {
            (crate::Malformed::Escape, structure) => Some(structure),
            (crate::Malformed::OffsetSize(_), Structure::Header) => Some(Structure::Header),
            _ => None,
        },
        _ => None,
    };
    let by_the_top = |error: &Error| {
        let at = refused(error);
        at == Some(Structure::Header) || at == Some(Structure::TopDictIndex)
    };
    match (&strict.read, &pdfium.read) {
        (Err(Error::Synthetic { .. }), Err(error)) if by_the_top(error) => {
            first(pdfium, strict);
        }
        (Err(Error::Synthetic { .. }), _) => {
            assert!(told(pdfium, |fault| *fault == Fault::Synthetic));
            first(strict, pdfium);
        }
        (_, Err(error)) if refused(error).is_some() => first(pdfium, strict),
        (
            Err(Error::Malformed {
                why: crate::Malformed::FirstRange(_),
                ..
            }),
            _,
        ) => {
            assert!(told(pdfium, |fault| matches!(fault, Fault::FirstRange(_))));
            first(strict, pdfium);
        }
        // Whatever the strict reading made of the font after it.
        (_, Err(Error::Missing { operator }))
            if told(strict, |fault| *fault == Fault::NoFdSelect) =>
        {
            assert_eq!(*operator, Operator::FdSelect);
            first(pdfium, strict);
        }
        _ => return false,
    }
    true
}

/// Reads `set`'s font `index` by `reading` with `faults`, on a budget of
/// `limits` that holds [`HELD`] bytes already, giving the budget back.
fn read_font<'a, S: Sink<Fault>>(
    set: &FontSet<'a>,
    index: usize,
    reading: Reading,
    limits: Limits,
    faults: S,
) -> (Result<crate::Font<'a>, Error>, Budget) {
    let mut budget = Budget::new(limits);
    budget.charge_working(HELD).expect("the limits hold it");
    let font = set.font_as(index, reading, &mut budget, faults);
    (font, budget)
}

/// What a font's read gave, to compare two reads: the font's parts by where
/// they are and what they hold, or the error.
#[derive(Clone, Debug, PartialEq)]
struct Parts<'a> {
    index: usize,
    name: &'a [u8],
    cid: bool,
    ros: Option<Ros>,
    top: Entries,
    charstrings: (usize, usize, usize),
    global_subrs: SubrsAt,
    font_dicts: Vec<Entries>,
    privates: Vec<(Entries, Option<SubrsAt>)>,
    fds: Vec<Option<u8>>,
    charset: (CharsetFormat, Vec<Option<u16>>),
    encoding: Option<Encoded>,
    held: usize,
}

/// A DICT's place, length and kept entries.
type Entries = (usize, usize, Vec<(Operator, Vec<Number>)>);

/// A Subr INDEX's place, count and bias.
type SubrsAt = (usize, usize, u16);

/// An encoding's format, whether it has supplements, its entries, and each
/// code's glyph, for [`Parts`].
type Encoded = (EncodingFormat, bool, usize, Vec<Option<u16>>);

/// What `dict` holds, for [`Parts`].
fn entries(dict: &Dict<'_>) -> Entries {
    let kept = dict
        .iter()
        .map(|(operator, operands)| (operator, operands.to_vec()));
    (dict.offset(), dict.bytes().len(), kept.collect())
}

/// What `subrs` is, for [`Parts`].
fn subrs_at(subrs: Subrs<'_>) -> SubrsAt {
    (subrs.index().start(), subrs.index().len(), subrs.bias())
}

/// What a font's read gave, for comparing.
fn parts<'a>(read: &Result<crate::Font<'a>, Error>) -> Result<Parts<'a>, Error> {
    let font = read.as_ref().map_err(Clone::clone)?;
    let charstrings = font.charstrings();
    let fds = 0..=font.fd_count();
    let private = |private: &Private<'_>| {
        let local = private.local_subrs().map(subrs_at);
        (entries(private.dict()), local)
    };
    // Each glyph's Font DICT and name, and one past the last glyph's.
    let gids = (0..=font.glyph_count()).filter_map(|gid| u16::try_from(gid).ok());
    let charset = font.charset();
    let name = |gid| charset.sid(gid).map(Sid::get).or(charset.cid(gid));
    Ok(Parts {
        index: font.index(),
        name: font.name(),
        cid: font.is_cid(),
        ros: font.ros(),
        top: entries(font.top_dict()),
        charstrings: (charstrings.start(), charstrings.end(), charstrings.len()),
        global_subrs: subrs_at(font.global_subrs()),
        font_dicts: fds
            .clone()
            .filter_map(|fd| font.font_dict(fd))
            .map(entries)
            .collect(),
        privates: fds.filter_map(|fd| font.private(fd)).map(private).collect(),
        fds: gids.clone().map(|gid| font.fd_index(gid)).collect(),
        charset: (charset.format(), gids.map(name).collect()),
        encoding: font.encoding().map(|encoding| {
            let gids = (0..=u8::MAX).map(|code| encoding.gid(code));
            let supplements = encoding.has_supplements();
            (
                encoding.format(),
                supplements,
                encoding.entries(),
                gids.collect(),
            )
        }),
        held: font.held(),
    })
}

/// What [`container`] holds of `set`'s font `index`, read by `reading` under
/// `caps` and `limits`, through a `Vec`, and where `pick` says, through the
/// other sinks and at its limits: giving what the read told, or `None` where
/// `limits` refused it.
fn font<'a>(
    set: &FontSet<'a>,
    index: usize,
    reading: Reading,
    caps: Caps,
    data: &[u8],
    limits: Limits,
    pick: Pick,
) -> Option<Told<'a>> {
    let mut every: Vec<(Place, Fault)> = Vec::new();
    let (all, budget) = read_font(set, index, reading, limits, &mut every);
    let read = parts(&all);
    let work = budget.work_used();
    assert!(
        every.len() as u64 <= work,
        "{} faults on {work} units",
        every.len()
    );
    for (place, _) in &every {
        assert!(place.offset <= data.len(), "{place:?}");
    }
    let held = read.as_ref().map_or(0, |read| read.held);
    assert_eq!(budget.working_used(), HELD + held);
    if pick.sinks {
        let (quiet, quiet_budget) = read_font(set, index, reading, limits, ());
        let mut first: Option<(Place, Fault)> = None;
        let (one, one_budget) = read_font(set, index, reading, limits, &mut first);
        assert_eq!(parts(&quiet), read);
        assert_eq!(parts(&one), read);
        assert_eq!(quiet_budget, budget, "the work moved with the sink");
        assert_eq!(one_budget, budget, "the work moved with the sink");
        assert_eq!(first, every.first().copied());
        for font in [quiet, one].into_iter().flatten() {
            assert_eq!(font.held(), held);
            assert_eq!(font.reading(), reading);
        }
    }
    match all {
        Ok(font) => {
            assert_eq!(font.held(), held);
            assert_eq!(font.reading(), reading);
            font_views(set, &font, index, caps, data, &every);
            let mut budget = budget;
            font.release(&mut budget);
            assert_eq!(
                budget.working_used(),
                HELD,
                "release gives back what it held"
            );
        }
        // The limits refused it: there's no limit it reads at.
        Err(Error::Exhausted(_)) => return None,
        Err(_) => {}
    }
    if !pick.limits {
        return Some(Told {
            work,
            read,
            faults: every,
        });
    }

    // At the limits the read took it reads the same; one unit short of
    // either, it's refused, and gives back what it charged. A read that
    // fails holds nothing after, but held its DICTs' operands for a while,
    // so its memory is left at the default's.
    let working = match &read {
        Ok(_) => HELD + held,
        Err(_) => limits.working,
    };
    let exact = limits.with_work(work).with_working(working);
    let (at_limit, exact_budget) = read_font(set, index, reading, exact, ());
    assert_eq!(parts(&at_limit), read);
    assert_eq!(exact_budget.work_used(), work);
    drop(at_limit);
    if work > 0 {
        let (short, budget) = read_font(set, index, reading, exact.with_work(work - 1), ());
        assert!(
            matches!(short, Err(Error::Exhausted(Exhausted::Work { .. }))),
            "{short:?}"
        );
        assert_eq!(budget.working_used(), HELD);
    }
    if held > 0 {
        let working = exact.with_working(HELD + held - 1);
        let (short, budget) = read_font(set, index, reading, working, ());
        let refused = matches!(short, Err(Error::Exhausted(Exhausted::Working { .. })));
        assert!(refused, "{short:?}");
        assert_eq!(budget.working_used(), HELD);
    }

    // A budget from the input: refused where the read took more, the same
    // read where it didn't.
    let byte = |i: usize| data.get(i % data.len()).copied().unwrap_or(0);
    let small = u64::from(u16::from_be_bytes([byte(index), byte(index + 1)]));
    let (small_read, small_budget) = read_font(set, index, reading, limits.with_work(small), ());
    match small_read {
        Err(Error::Exhausted(Exhausted::Work { .. })) => {
            assert!(work > small);
            assert_eq!(small_budget.working_used(), HELD);
        }
        other => {
            assert!(work <= small);
            assert_eq!(parts(&other), read);
        }
    }
    Some(Told {
        work,
        read,
        faults: every,
    })
}

/// What [`container`] holds of a font it read with the faults `every`: every
/// part where the DICTs say and inside the data, each DICT's entries what
/// their operators take, and the memory it holds its kept operands' and its
/// tables'.
fn font_views(
    set: &FontSet<'_>,
    font: &crate::Font<'_>,
    index: usize,
    caps: Caps,
    data: &[u8],
    every: &[(Place, Fault)],
) {
    assert_eq!(font.index(), index);
    assert_eq!(Some(font.name()), set.name(index));
    let top = font.top_dict();
    assert_eq!(Some(top.bytes()), set.top_dicts().get(index));
    assert_eq!(Some(top.offset()), set.top_dicts().offset(index));
    let cap = caps.dict_operands.min(DICT_OPERANDS);
    let mut kept = dict_views(top, cap, data);
    // The kind of font is its operator's being there, kept or set aside.
    assert_eq!(font.is_cid(), top.written(Operator::Ros).is_some());
    // A synthetic font is read by PDFium's reading alone, which tells it.
    let synthetic = top.written(Operator::SyntheticBase).is_some();
    let told = every.iter().any(|&(_, fault)| fault == Fault::Synthetic);
    assert_eq!(synthetic, told);
    assert!(!synthetic || font.reading() == Reading::Pdfium);
    for (operator, _) in top.iter() {
        assert_ne!(operator.table(), Table::PrivateDict, "{operator:?}");
        if operator.table() == Table::CidFont {
            assert!(font.is_cid(), "{operator:?}");
        }
    }
    let _ = (font.font_matrix(), font.font_bbox());
    for n in [0, 390, 391, 392, 65_535] {
        assert_eq!(font.string(Sid::new(n)), set.string(Sid::new(n)));
    }

    // An offset the font's read reads is kept, or not written at all: one
    // set aside is refused.
    let offsets = match font.is_cid() {
        true => [
            Operator::Charset,
            Operator::CharStrings,
            Operator::FdArray,
            Operator::FdSelect,
        ],
        false => [
            Operator::Charset,
            Operator::Encoding,
            Operator::CharStrings,
            Operator::Private,
        ],
    };
    for operator in offsets {
        let kept = top.get(operator).is_some();
        assert_eq!(kept, top.written(operator).is_some(), "{operator:?}");
    }
    let charstrings = font.charstrings();
    let at = top.integer(Operator::CharStrings).map(usize::try_from);
    assert_eq!(at, Some(Ok(charstrings.start())));
    assert!(charstrings.end() <= data.len());
    let glyphs = font.glyph_count();
    assert!(glyphs >= 1);
    assert_eq!(glyphs, charstrings.len());
    for gid in [0, glyphs - 1, glyphs] {
        if let Ok(gid) = u16::try_from(gid) {
            assert_eq!(font.charstring(gid), charstrings.get(usize::from(gid)));
        }
    }
    let charstring_type = font.charstring_type();
    let global = font.global_subrs();
    assert_eq!(global.index().start(), set.global_subrs().start());
    assert_eq!(global.index().len(), set.global_subrs().len());
    subrs_views(global, charstring_type);

    // Each glyph's Font DICT is one the font has, and its Private DICT that
    // Font DICT's; past the last glyph, none.
    let fd_count = font.fd_count();
    assert!((1..=FONT_DICTS).contains(&fd_count), "{fd_count}");
    assert!(font.private(fd_count).is_none() && font.font_dict(fd_count).is_none());
    for gid in (0..glyphs).filter_map(|gid| u16::try_from(gid).ok()) {
        let fd = font.fd_index(gid).expect("a glyph's Font DICT");
        assert!(
            usize::from(fd) < fd_count,
            "glyph {gid}'s {fd} of {fd_count}"
        );
        let private = font.private(usize::from(fd));
        assert!(core::ptr::eq(
            font.private_for(gid).unwrap(),
            private.unwrap()
        ));
    }
    if let Ok(past) = u16::try_from(glyphs) {
        assert_eq!(font.fd_index(past), None);
        assert!(font.private_for(past).is_none());
    }
    let mut held = 0;
    if font.is_cid() {
        // Its ROS where the entry was kept; none where it was set aside.
        let ros = top.get(Operator::Ros).map(|ros| match *ros {
            [
                Number::Integer(registry),
                Number::Integer(ordering),
                supplement,
            ] => Ros {
                registry: Sid::new(u16::try_from(registry).unwrap()),
                ordering: Sid::new(u16::try_from(ordering).unwrap()),
                supplement,
            },
            ref other => panic!("{other:?}"),
        });
        assert_eq!(font.ros(), ros);
        assert!(top.integer(Operator::FdArray).is_some());
        // The Font DICTs, each a DICT of the data, of no Private DICT's
        // operator, and its Private DICT where it says; two that name the
        // same bytes share one, whose operands are held once.
        for fd in 0..fd_count {
            let dict = font.font_dict(fd).expect("a CIDFont's Font DICT");
            let bytes = data.get(dict.offset()..dict.offset() + dict.bytes().len());
            assert_eq!(bytes, Some(dict.bytes()));
            kept += dict_views(dict, cap, data);
            for (operator, _) in dict.iter() {
                assert_ne!(operator.table(), Table::PrivateDict, "{operator:?}");
            }
            let private = font.private(fd).expect("a Font DICT's Private");
            let own = private_views(dict, private, cap, data, charstring_type);
            let same_range = dict.get(Operator::Private).is_some_and(|given| {
                (0..fd).any(|earlier| {
                    font.font_dict(earlier).unwrap().get(Operator::Private) == Some(given)
                })
            });
            let shared =
                (0..fd).any(|earlier| core::ptr::eq(font.private(earlier).unwrap(), private));
            assert_eq!(shared, same_range);
            if !shared {
                kept += own;
            }
        }
        held += fd_count * FONT_DICT_BYTES;
        // FDSelect's table, a byte a glyph, where the font has one; a font
        // of one Font DICT may not.
        match top.integer(Operator::FdSelect) {
            Some(_) => held += glyphs,
            None => assert_eq!(fd_count, 1),
        }
    } else {
        assert_eq!(font.ros(), None);
        assert_eq!(fd_count, 1);
        assert!(font.font_dict(0).is_none());
        let private = font.private(0).expect("a name-keyed font's Private");
        kept += private_views(top, private, cap, data, charstring_type);
    }
    held += charset_views(font, every, data);
    encoding_views(font, every, data);
    assert_eq!(font.held(), kept * size_of::<Number>() + held);
}

/// What [`container`] holds of a font's charset, read with the faults
/// `every`: the format its Top DICT's `charset` says; each glyph named by a
/// SID, or a CIDFont's by a CID, alone, GID 0 by 0, a predefined charset's
/// glyph by its SID, and a name-keyed glyph's name its SID's string; each
/// glyph's name naming it, or a glyph before it of the same name with a
/// fault; a glyph unnamed only with a fault that says why, and none past the
/// last; a name the data or the ends give naming a glyph of that name, or
/// none; and a SID's faults a name-keyed font's alone, a CID's a CIDFont's.
/// Giving the working memory the charset holds.
fn charset_views(font: &crate::Font<'_>, every: &[(Place, Fault)], data: &[u8]) -> usize {
    let charset = font.charset();
    let glyphs = font.glyph_count();
    assert_eq!(charset.glyph_count(), glyphs);
    let cid = font.is_cid();
    let operand = font.top_dict().integer(Operator::Charset);
    let operand = operand.and_then(|operand| usize::try_from(operand).ok());
    let operand = operand.expect("the read holds charset to a whole number");
    let predefined = PredefinedCharset::from_id(operand);
    let held = match predefined {
        Some(predefined) => {
            assert_eq!(charset.format(), CharsetFormat::Predefined(predefined));
            0
        }
        None => {
            let formats = [
                CharsetFormat::Format0,
                CharsetFormat::Format1,
                CharsetFormat::Format2,
            ];
            assert_eq!(
                Some(charset.format()),
                formats.get(usize::from(data[operand])).copied()
            );
            glyphs * CHARSET_ROW_BYTES
        }
    };
    let name = |gid: u16| match cid {
        true => charset.cid(gid),
        false => charset.sid(gid).map(Sid::get),
    };
    let glyph = |name: u16| match cid {
        true => charset.cid_to_gid(name),
        false => charset.sid_to_gid(Sid::new(name)),
    };
    let mut repeated: Vec<u16> = (every.iter())
        .filter_map(|&(_, fault)| match fault {
            Fault::RepeatedGlyph(name) => Some(name),
            _ => None,
        })
        .collect();
    repeated.sort_unstable();
    let unnamed = every.iter().any(|&(_, fault)| match predefined {
        Some(_) => matches!(fault, Fault::CharsetShort { .. }),
        None => fault == Fault::CharsetRange,
    });
    for gid in (0..glyphs).filter_map(|gid| u16::try_from(gid).ok()) {
        match cid {
            true => assert_eq!((charset.sid(gid), font.glyph_name(gid)), (None, None)),
            false => assert_eq!(charset.cid(gid), None),
        }
        let Some(named) = name(gid) else {
            assert!(gid > 0 && unnamed, "glyph {gid} unnamed with no fault");
            continue;
        };
        if let Some(predefined) = predefined {
            assert_eq!(predefined.sid(gid), Some(Sid::new(named)));
        }
        assert!(gid > 0 || named == 0, "GID 0 is {named}");
        let first = glyph(named).expect("a glyph's name names a glyph");
        assert!(first <= gid, "{named} names {first}, not {gid} before it");
        assert_eq!(name(first), Some(named));
        if first < gid {
            assert!(repeated.binary_search(&named).is_ok(), "{named} twice");
        }
        if !cid {
            assert_eq!(font.glyph_name(gid), font.string(Sid::new(named)));
        }
    }
    if let Ok(past) = u16::try_from(glyphs) {
        assert_eq!((charset.sid(past), charset.cid(past)), (None, None));
        assert_eq!(font.glyph_name(past), None);
    }
    let ends = [
        0, 1, 228, 229, 390, 391, 8_719, 8_720, 64_999, 65_000, 65_535,
    ];
    let from_data = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&n| u16::from_be_bytes(n));
    for n in ends.into_iter().chain(from_data.take(64)) {
        if let Some(gid) = glyph(n) {
            assert!(usize::from(gid) < glyphs);
            assert_eq!(name(gid), Some(n));
        }
        match cid {
            true => assert_eq!(charset.sid_to_gid(Sid::new(n)), None),
            false => assert_eq!(charset.cid_to_gid(n), None),
        }
    }
    for &(place, fault) in every {
        match fault {
            Fault::SidPastMax(_) | Fault::NoString(_) if place.structure == Structure::Charset => {
                assert!(!cid, "{fault:?} in a CIDFont's charset");
            }
            Fault::CidPastCount(_) => assert!(cid, "{fault:?} in a name-keyed font"),
            _ => {}
        }
    }
    held
}

/// What [`container`] holds of a font's encoding, read with the faults
/// `every`: a CIDFont has none, nor its Top DICT an `Encoding`, nor an
/// encoding's fault; a name-keyed font's is the one its Top DICT's
/// `Encoding` says, a predefined one by its ID, or the Standard Encoding
/// without one, each code then showing the glyph the charset names by the
/// code's SID, with no fault; or one of the font's own, of the format its
/// format byte says, its faults placed after it; every code's glyph is from 1
/// to below the glyph count; and of the font's own without supplements, no
/// two codes show one glyph, and where no fault clipped or kept a code from
/// one, the glyphs shown are each from GID 1 to the last shown. Read by
/// [`Reading::Pdfium`], one of the font's own of format 1 and no ranges
/// gives no code. Its entries are its count's, none of a predefined one.
fn encoding_views(font: &crate::Font<'_>, every: &[(Place, Fault)], data: &[u8]) {
    let glyphs = font.glyph_count();
    let top = font.top_dict();
    let faults = || {
        every
            .iter()
            .filter(|(place, _)| place.structure == Structure::Encoding)
    };
    let Some(encoding) = font.encoding() else {
        assert!(font.is_cid(), "a name-keyed font with no encoding");
        assert_eq!(top.get(Operator::Encoding), None);
        assert_eq!(faults().count(), 0);
        return;
    };
    assert!(!font.is_cid(), "a CIDFont's encoding");
    let cid_fault = every
        .iter()
        .any(|&(_, fault)| fault == Fault::CidFontEncoding);
    assert!(!cid_fault, "a name-keyed font's CidFontEncoding");
    assert_eq!(encoding.clone(), *encoding);
    let mut gids = Vec::new();
    for code in 0..=u8::MAX {
        if let Some(gid) = encoding.gid(code) {
            let within = (1..glyphs).contains(&usize::from(gid));
            assert!(within, "code {code}'s glyph {gid} of {glyphs}");
            gids.push(gid);
        }
    }
    let operand = top.integer(Operator::Encoding).unwrap_or(0);
    let operand = usize::try_from(operand).expect("the read holds Encoding to a whole number");
    // The encoding `predefined` is, each code showing the glyph the charset
    // names by the code's SID.
    let predefined_views = |predefined: PredefinedEncoding| {
        assert_eq!(encoding.format(), EncodingFormat::Predefined(predefined));
        assert!(!encoding.has_supplements());
        let charset = font.charset();
        for code in 0..=u8::MAX {
            let sid = predefined.sid(code);
            let gid = charset.sid_to_gid(sid).filter(|&gid| gid > 0);
            assert_eq!(encoding.gid(code), gid, "code {code}");
        }
    };
    if let Some(predefined) = PredefinedEncoding::from_id(operand) {
        predefined_views(predefined);
        assert_eq!(encoding.entries(), 0);
        assert_eq!(faults().count(), 0);
        return;
    }
    let byte = data[operand];
    let formats = [EncodingFormat::Format0, EncodingFormat::Format1];
    let format = formats.get(usize::from(byte & 0x7F)).copied();
    for (place, fault) in faults() {
        assert!(place.offset > operand, "{fault:?} at {place:?}");
    }
    assert_eq!(Some(encoding.format()), format);
    assert_eq!(
        Some(encoding.entries()),
        data.get(operand + 1).map(|&n| n.into())
    );
    let pdfium = font.reading() == Reading::Pdfium;
    if pdfium && encoding.entries() == 0 && format == Some(EncodingFormat::Format1) {
        assert!(gids.is_empty(), "{gids:?}");
    }
    assert_eq!(encoding.has_supplements(), byte & 0x80 != 0);
    if !encoding.has_supplements() {
        gids.sort_unstable();
        assert!(gids.windows(2).all(|pair| pair[0] < pair[1]), "{gids:?}");
        let clipped =
            faults().any(|&(_, fault)| matches!(fault, Fault::CodeRange | Fault::RepeatedCode(_)));
        if !clipped {
            assert!(gids.iter().copied().eq(1..=gids.len() as u16), "{gids:?}");
        }
    }
}

/// What [`container`] holds of a Private DICT, `dict`'s, a Top DICT's or a
/// Font DICT's: where `dict`'s `Private` says, or of no bytes at 0 without
/// one, of a Private DICT's operators alone, and its Local Subrs where its
/// `Subrs` says; giving how many operands it keeps.
fn private_views(
    dict: &Dict<'_>,
    private: &Private<'_>,
    cap: usize,
    data: &[u8],
    charstring_type: i32,
) -> usize {
    let own = private.dict();
    match dict.get(Operator::Private) {
        Some(&[Number::Integer(size), Number::Integer(offset)]) => {
            let offset = usize::try_from(offset).unwrap();
            let size = usize::try_from(size).unwrap();
            assert_eq!((own.offset(), own.bytes().len()), (offset, size));
            assert_eq!(data.get(offset..offset + size), Some(own.bytes()));
        }
        other => {
            assert_eq!(other, None);
            assert_eq!(dict.written(Operator::Private), None, "set aside, and read");
            assert_eq!((own.offset(), own.bytes()), (0, &[][..]));
        }
    }
    let subrs = own.get(Operator::Subrs).is_some();
    assert_eq!(subrs, own.written(Operator::Subrs).is_some());
    let kept = dict_views(own, cap, data);
    for (operator, _) in own.iter() {
        assert_eq!(operator.table(), Table::PrivateDict, "{operator:?}");
    }
    match (own.integer(Operator::Subrs), private.local_subrs()) {
        (Some(offset), Some(local)) => {
            let offset = usize::try_from(offset).unwrap();
            assert_eq!(local.index().start(), own.offset() + offset);
            assert!(local.index().end() <= data.len());
            subrs_views(local, charstring_type);
        }
        (None, None) => {}
        other => panic!("{other:?}"),
    }
    let _ = (private.default_width_x(), private.nominal_width_x());
    kept
}

/// What [`container`] holds of a DICT: each entry what its operator takes,
/// within the cap, in the operators' order; giving how many operands it
/// keeps.
fn dict_views(dict: &Dict<'_>, cap: usize, data: &[u8]) -> usize {
    assert!(dict.offset() + dict.bytes().len() <= data.len());
    let mut kept = 0;
    let mut last = None;
    for (operator, operands) in dict.iter() {
        assert!(operator.takes(operands.len()), "{operator:?} {operands:?}");
        assert!(operands.len() <= cap, "{operator:?} of {}", operands.len());
        assert_eq!(dict.get(operator), Some(operands));
        assert!(last < Some(operator as usize));
        last = Some(operator as usize);
        kept += operands.len();
    }
    kept
}

/// What [`container`] holds of a Subr INDEX: §16's bias for its count, and
/// a subroutine by number at each end of the biased range, and none past.
fn subrs_views(subrs: Subrs<'_>, charstring_type: i32) {
    let index = subrs.index();
    let count = index.len();
    let bias = match (charstring_type, count) {
        (1, _) => 0,
        (_, 0..1240) => 107,
        (_, 1240..33_900) => 1131,
        _ => 32_768,
    };
    assert_eq!(subrs.bias(), bias);
    let bias = i64::from(bias);
    let count = i64::try_from(count).unwrap();
    for n in [-bias - 1, -bias, count - bias - 1, count - bias] {
        let n = i32::try_from(n).unwrap();
        let i = usize::try_from(i64::from(n) + bias).ok();
        assert_eq!(subrs.get(n), i.and_then(|i| index.get(i)), "{n}");
    }
    assert_eq!(subrs.get(i32::MIN), None);
    assert_eq!(subrs.get(i32::MAX), None);
}

/// A font of the input's shape, name-keyed or a CIDFont, reads back as it was
/// built, with no fault; and it, and it with bytes the input chooses changed,
/// keep [`container`]'s promises.
///
/// The input is read as a run of choices, a byte each and 0 past its end: the
/// header's size and the INDEXes' offset size; the set's strings and global
/// subrs; the glyphs' charstrings; whether it's a CIDFont; its charset: a
/// name-keyed font's the default, a predefined one or one of its own, a
/// CIDFont's its own, each of the font's own of format 0, 1 or 2 and of
/// distinct names, SIDs the set names or CIDs to 65,535, in runs of one to
/// four in order with gaps of up to three between them, the runs now and
/// then in reverse; a name-keyed font's encoding: the default, a predefined
/// one or one of its own of format 0 or 1, of distinct codes for glyphs from
/// GID 1, consecutive ones now and then, and up to three supplements, each
/// of a code the encoding hasn't for a glyph the font has (a CIDFont's
/// none); a CIDFont's `ROS`, its Font DICTs (1 to 4, now and then
/// 256), its FDSelect's format, 0 or 3, and each glyph's Font DICT; for each
/// operator of the Top DICT a
/// builder may give, whether it's given (a CIDFont's of Table 10 too), and its
/// operands: each an integer in the shortest form or the five-byte one, or a
/// real; a SID one the set names, a boolean 0 or 1, a count an integer (a
/// CIDFont's CIDCount past its charset's CIDs, and given where they pass the
/// default's), a matrix six, a box four, an array or a delta 1 to 48; and for
/// each Font
/// DICT, a name-keyed font's one Private DICT, its local subrs (now and then
/// 1,239 or 1,240 of them, either side of §16's first step), the same of its
/// own operators (a CIDFont's of Tables 9 and 10), and of its Private DICT's;
/// and then up to eight bytes changed. Gives what its two reads by
/// [`container`] took.
#[must_use]
pub fn built(data: &[u8]) -> Took {
    shaped(data, Checks::Picked)
}

/// [`built`]'s checks of `data`, its reads by [`container`] making those
/// `checks` says.
fn shaped(data: &[u8], checks: Checks) -> Took {
    let mut input = Choices { data, at: 0 };
    let shape = Shape::choose(&mut input);
    let font = shape.build();
    let mut faults: Vec<(Place, Fault)> = Vec::new();
    let mut budget = Budget::default();
    let set = FontSet::read(&font, &mut budget, &mut faults).expect("a built set reads");
    let read = set
        .font(0, &mut budget, &mut faults)
        .expect("a built font reads");
    assert_eq!(faults, [], "a built font departs nowhere");
    shape.holds(&set, &read);
    read.release(&mut budget);
    assert_eq!(budget.working_used(), 0);
    let mut took = contained(&font, checks);

    let mut damaged = font;
    for _ in 0..=input.byte() % 8 {
        let at = usize::from(input.u16()) % damaged.len();
        damaged[at] = input.byte();
    }
    took.merge(&contained(&damaged, checks));
    took
}

/// An input read as a run of choices.
struct Choices<'a> {
    data: &'a [u8],
    at: usize,
}

impl Choices<'_> {
    /// The next byte, or 0 past the end.
    fn byte(&mut self) -> u8 {
        let byte = self.data.get(self.at).copied().unwrap_or(0);
        self.at = self.at.saturating_add(1);
        byte
    }

    /// The next two bytes, big-endian.
    fn u16(&mut self) -> u16 {
        u16::from_be_bytes([self.byte(), self.byte()])
    }

    /// The next four bytes, big-endian.
    fn i32(&mut self) -> i32 {
        i32::from_be_bytes([self.byte(), self.byte(), self.byte(), self.byte()])
    }

    /// Up to `most` objects of up to 7 bytes each.
    fn objects(&mut self, least: usize, most: usize) -> Vec<Vec<u8>> {
        let count = least + usize::from(self.byte()) % (most - least + 1);
        let object = |input: &mut Self| {
            let len = input.byte() % 8;
            (0..len).map(|_| input.byte()).collect()
        };
        (0..count).map(|_| object(self)).collect()
    }

    /// A number: an integer in either form, or a real of at most 19 digits.
    fn number(&mut self) -> Operand {
        match self.byte() % 4 {
            0 => Operand::Int(i32::from(self.byte() as i8)),
            1 => Operand::Int(self.i32()),
            2 => Operand::Long(self.i32()),
            _ => {
                let negative = self.byte() % 2 == 1;
                let high = u64::from(self.u16()) << 48;
                let significand = (high | u64::from(self.i32() as u32)) % 10_u64.pow(19);
                let exponent = i32::from(self.u16() as i16) / 64;
                Operand::Real(Decimal::new(negative, significand, exponent))
            }
        }
    }

    /// An integer from 0 below `bound`, in either form.
    fn integer_below(&mut self, bound: u16) -> Operand {
        let n = i32::from(self.u16() % bound);
        self.integer(n)
    }

    /// An integer from `least` to `most`, in either form.
    fn integer_in(&mut self, least: u32, most: u32) -> Operand {
        let n = least + self.i32().cast_unsigned() % (most - least + 1);
        self.integer(i32::try_from(n).expect("an integer of the choices"))
    }

    /// `n` in either form.
    fn integer(&mut self, n: i32) -> Operand {
        match self.byte() % 2 {
            0 => Operand::Int(n),
            _ => Operand::Long(n),
        }
    }

    /// The names of `glyphs` glyphs past `.notdef`, distinct, from 1 to
    /// `last`: in runs of one to four names in order, with gaps of up to three
    /// before each, from the first `last` leaves room for, from anywhere, or
    /// from up to 256; and the runs now and then in reverse.
    fn names(&mut self, glyphs: usize, last: u16) -> Vec<u16> {
        // Each name takes up to four: itself and the gap before its run.
        let room = u32::from(last) + 1 - 4 * u32::try_from(glyphs).unwrap();
        let mut next = match self.byte() % 4 {
            0 => room,
            1 => 1 + u32::from(self.u16()) % room,
            _ => 1 + u32::from(self.byte()) % room,
        };
        let mut runs = Vec::new();
        let mut left = glyphs;
        while left > 0 {
            next += u32::from(self.byte() % 4);
            let count = (1 + usize::from(self.byte() % 4)).min(left);
            runs.push((next..).take(count));
            next += u32::try_from(count).unwrap();
            left -= count;
        }
        if self.byte() % 2 == 1 {
            runs.reverse();
        }
        let names = runs.into_iter().flatten();
        names.map(|name| u16::try_from(name).unwrap()).collect()
    }
}

/// A font's shape, as [`built`] chooses it.
struct Shape {
    header_size: u8,
    off_size: Option<u8>,
    strings: Vec<Vec<u8>>,
    global_subrs: Vec<Vec<u8>>,
    charstrings: Vec<Vec<u8>>,
    /// The Top DICT's entries, a CIDFont's `ROS` first.
    top: Chosen,
    /// A CIDFont's Font DICTs, or a name-keyed font's one, whose entries are
    /// its Top DICT's.
    font_dicts: Vec<FontDictShape>,
    /// A CIDFont's FDSelect: its format, 0 or 3, and each glyph's Font DICT.
    fd_select: Option<(u8, Vec<u8>)>,
    /// Its charset.
    charset: CharsetShape,
    /// Its encoding.
    encoding: EncodingShape,
}

/// A charset's shape.
#[derive(Clone, Debug, PartialEq, Eq)]
enum CharsetShape {
    /// No `charset` operator: ISOAdobe.
    Default,
    /// A predefined charset's ID.
    Predefined(PredefinedCharset),
    /// One of the font's own, by offset: its format, and each glyph's name
    /// from GID 1.
    Own(u8, Vec<u16>),
}

impl CharsetShape {
    /// Its format as the font's read gives it.
    fn format(&self) -> CharsetFormat {
        match *self {
            CharsetShape::Default => CharsetFormat::Predefined(PredefinedCharset::IsoAdobe),
            CharsetShape::Predefined(predefined) => CharsetFormat::Predefined(predefined),
            CharsetShape::Own(0, _) => CharsetFormat::Format0,
            CharsetShape::Own(1, _) => CharsetFormat::Format1,
            CharsetShape::Own(..) => CharsetFormat::Format2,
        }
    }

    /// Glyph `gid`'s name, of a font that has it.
    fn name(&self, gid: u16) -> u16 {
        let predefined = match *self {
            _ if gid == 0 => return 0,
            CharsetShape::Own(_, ref names) => return names[usize::from(gid) - 1],
            CharsetShape::Default => PredefinedCharset::IsoAdobe,
            CharsetShape::Predefined(predefined) => predefined,
        };
        predefined
            .sid(gid)
            .expect("a glyph the charset names")
            .get()
    }

    /// Its bytes where it's the font's own: format 0's names, or formats 1's
    /// and 2's ranges, each the longest run of names in order its nLeft holds.
    fn bytes(&self) -> Option<Vec<u8>> {
        let CharsetShape::Own(format, names) = self else {
            return None;
        };
        if *format == 0 {
            return Some(fixture::charset_0(names));
        }
        let most = match format {
            1 => u16::from(u8::MAX),
            _ => u16::MAX,
        };
        let mut ranges: Vec<(u16, u16)> = Vec::new();
        for &name in names {
            match ranges.last_mut() {
                Some((first, left))
                    if *left < most
                        && u32::from(*first) + u32::from(*left) + 1 == u32::from(name) =>
                {
                    *left += 1;
                }
                _ => ranges.push((name, 0)),
            }
        }
        Some(match format {
            1 => {
                let ranges = ranges
                    .iter()
                    .map(|&(first, left)| (first, u8::try_from(left).unwrap()));
                fixture::charset_1(&ranges.collect::<Vec<_>>())
            }
            _ => fixture::charset_2(&ranges),
        })
    }
}

/// An encoding's shape.
#[derive(Clone, Debug, PartialEq, Eq)]
enum EncodingShape {
    /// No `Encoding` operator: the Standard Encoding, or a CIDFont's none.
    Default,
    /// A predefined encoding's ID.
    Predefined(PredefinedEncoding),
    /// One of the font's own, by offset: its format, each glyph's code from
    /// GID 1, and its supplements, each a code and the glyph it gives.
    Own(u8, Vec<u8>, Vec<(u8, u16)>),
}

impl EncodingShape {
    /// The encoding of a font of `glyphs` glyphs: the default, a predefined
    /// one, or one of its own, of distinct codes.
    fn choose(input: &mut Choices<'_>, glyphs: usize) -> EncodingShape {
        let kind = input.byte() % 4;
        if kind == 0 {
            return EncodingShape::Default;
        }
        if kind == 1 {
            let id = usize::from(input.byte() % 2);
            return EncodingShape::Predefined(PredefinedEncoding::from_id(id).unwrap());
        }
        let mut given = [false; 256];
        // A code the encoding hasn't given: `code`, or the next one past it
        // that isn't given, wrapping; the font's glyphs are far fewer than
        // 256.
        let mut take = |code: u8| {
            let mut code = code;
            while given[usize::from(code)] {
                code = code.wrapping_add(1);
            }
            given[usize::from(code)] = true;
            code
        };
        let format = input.byte() % 2;
        let count = usize::from(input.byte()) % glyphs;
        let mut codes: Vec<u8> = Vec::new();
        for _ in 0..count {
            // Now and then the code after the last, for a range of more than
            // one.
            let next = match (codes.last(), input.byte() % 2) {
                (Some(&last), 0) => last.wrapping_add(1),
                _ => input.byte(),
            };
            codes.push(take(next));
        }
        let mut supplements = Vec::new();
        if glyphs > 1 {
            for _ in 0..input.byte() % 4 {
                let code = take(input.byte());
                let gid = 1 + input.u16() % u16::try_from(glyphs - 1).unwrap();
                supplements.push((code, gid));
            }
        }
        EncodingShape::Own(format, codes, supplements)
    }

    /// Its format as the font's read gives it.
    fn format(&self) -> EncodingFormat {
        match *self {
            EncodingShape::Default => EncodingFormat::Predefined(PredefinedEncoding::Standard),
            EncodingShape::Predefined(predefined) => EncodingFormat::Predefined(predefined),
            EncodingShape::Own(0, ..) => EncodingFormat::Format0,
            EncodingShape::Own(..) => EncodingFormat::Format1,
        }
    }

    /// Each code's glyph, of a font of `glyphs` glyphs named by `charset`.
    fn gids(&self, charset: &CharsetShape, glyphs: u16) -> Vec<Option<u16>> {
        let mut gids = vec![None; 256];
        let predefined = match *self {
            EncodingShape::Own(_, ref codes, ref supplements) => {
                for (gid, &code) in (1..).zip(codes) {
                    gids[usize::from(code)] = Some(gid);
                }
                for &(code, gid) in supplements {
                    gids[usize::from(code)] = Some(gid);
                }
                return gids;
            }
            EncodingShape::Default => PredefinedEncoding::Standard,
            EncodingShape::Predefined(predefined) => predefined,
        };
        for (code, gid) in (0..=u8::MAX).zip(&mut gids) {
            let sid = predefined.sid(code).get();
            *gid = (1..glyphs).find(|&gid| charset.name(gid) == sid);
        }
        gids
    }

    /// Its bytes where it's the font's own: format 0's codes, or format 1's
    /// ranges, each the longest run of codes in order; and its supplements,
    /// each glyph named by its SID in `charset`.
    fn bytes(&self, charset: &CharsetShape) -> Option<Vec<u8>> {
        let EncodingShape::Own(format, codes, supplements) = self else {
            return None;
        };
        let main = match format {
            0 => fixture::encoding_0(codes),
            _ => {
                let mut ranges: Vec<(u8, u8)> = Vec::new();
                for &code in codes {
                    match ranges.last_mut() {
                        Some((first, left))
                            if u16::from(*first) + u16::from(*left) + 1 == u16::from(code) =>
                        {
                            *left += 1;
                        }
                        _ => ranges.push((code, 0)),
                    }
                }
                fixture::encoding_1(&ranges)
            }
        };
        if supplements.is_empty() {
            return Some(main);
        }
        let named = supplements
            .iter()
            .map(|&(code, gid)| (code, charset.name(gid)));
        Some(fixture::supplemented(&main, &named.collect::<Vec<_>>()))
    }
}

/// A Font DICT's shape: its entries, its Private DICT's, and its local
/// subrs.
struct FontDictShape {
    entries: Chosen,
    private: Chosen,
    subrs: Vec<Vec<u8>>,
}

/// A shape's entries, each an operator and its operands.
type Chosen = Vec<(Operator, Vec<Operand>)>;

impl Shape {
    /// The Top DICT operators [`built`] may give: Table 9's, but those the
    /// builder writes itself and those whose operands are offsets or
    /// change what the font is.
    const NOT_CHOSEN: [Operator; 6] = [
        Operator::CharStrings,
        Operator::Private,
        Operator::Charset,
        Operator::Encoding,
        Operator::SyntheticBase,
        Operator::CharstringType,
    ];

    /// The operators of Table 10 [`built`] doesn't choose for a CIDFont's
    /// DICTs: `ROS`, which it gives each CIDFont first, and the offsets the
    /// builder writes itself.
    const CID_NOT_CHOSEN: [Operator; 3] = [Operator::Ros, Operator::FdArray, Operator::FdSelect];

    fn choose(input: &mut Choices<'_>) -> Shape {
        let header_size = 4 + input.byte() % 4;
        let off_size = [None, Some(3), Some(4)][usize::from(input.byte() % 3)];
        let strings = input.objects(0, 4);
        let global_subrs = input.objects(0, 4);
        let charstrings = input.objects(1, 8);
        let sids = u16::try_from(391 + strings.len()).unwrap();
        let cid = input.byte() % 2 == 1;
        let named = charstrings.len() - 1;
        let charset = match (cid, input.byte() % 4) {
            (false, 0) => CharsetShape::Default,
            (false, 1) => {
                let id = usize::from(input.byte() % 3);
                CharsetShape::Predefined(PredefinedCharset::from_id(id).unwrap())
            }
            // A name-keyed font's SIDs the set names, a CIDFont's CIDs any.
            _ => {
                let format = input.byte() % 3;
                let last = if cid { u16::MAX } else { sids - 1 };
                CharsetShape::Own(format, input.names(named, last))
            }
        };
        let encoding = match cid {
            false => EncodingShape::choose(input, charstrings.len()),
            true => EncodingShape::Default,
        };
        // A CIDFont's CIDCount takes its CIDs, and none of a Font DICT's.
        let cids = match &charset {
            CharsetShape::Own(_, names) if cid => {
                names.iter().max().map_or(1, |&most| u32::from(most) + 1)
            }
            _ => 0,
        };
        let dict = |tables: &[Table], cids: u32, input: &mut Choices<'_>| {
            let mut entries = Vec::new();
            for &operator in VARIANTS {
                let chosen = tables.contains(&operator.table())
                    && !Shape::NOT_CHOSEN.contains(&operator)
                    && !Shape::CID_NOT_CHOSEN.contains(&operator)
                    && operator != Operator::Subrs
                    && input.byte() % 2 == 1;
                if !chosen {
                    continue;
                }
                let operands = match (operator, operator.operands()) {
                    (_, Operands::Boolean) => vec![Operand::Int(i32::from(input.byte() % 2))],
                    (_, Operands::Sid) => vec![input.integer_below(sids)],
                    (Operator::CidCount, _) => vec![input.integer_in(cids, 65_536)],
                    (Operator::FontMatrix, _) => (0..6).map(|_| input.number()).collect(),
                    (Operator::FontBBox, _) => (0..4).map(|_| input.number()).collect(),
                    (_, Operands::Array | Operands::Delta) => {
                        let count = 1 + usize::from(input.byte()) % DICT_OPERANDS;
                        (0..count).map(|_| input.number()).collect()
                    }
                    _ => vec![input.number()],
                };
                entries.push((operator, operands));
            }
            entries
        };
        // The subrs first, then the DICTs, which may take the rest of the
        // input.
        let subrs = |input: &mut Choices<'_>| match input.byte() % 16 {
            15 => vec![vec![11]; 1239 + usize::from(input.byte() % 2)],
            n => {
                let count = usize::from(n % 9);
                (0..count).map(|_| vec![input.byte()]).collect()
            }
        };
        let (top, font_dicts, fd_select) = match cid {
            false => {
                let subrs = subrs(input);
                let top = dict(&[Table::TopDict], 0, input);
                let private = dict(&[Table::PrivateDict], 0, input);
                let font_dicts = vec![FontDictShape {
                    entries: Vec::new(),
                    private,
                    subrs,
                }];
                (top, font_dicts, None)
            }
            true => {
                let ros = vec![
                    input.integer_below(sids),
                    input.integer_below(sids),
                    input.number(),
                ];
                let count = match input.byte() % 16 {
                    15 => FONT_DICTS,
                    n => 1 + usize::from(n % 4),
                };
                let format = [0, 3][usize::from(input.byte() % 2)];
                let fd = |input: &mut Choices<'_>| (usize::from(input.byte()) % count) as u8;
                let fds = charstrings.iter().map(|_| fd(input)).collect();
                let tables = [Table::TopDict, Table::CidFont];
                let mut top = vec![(Operator::Ros, ros)];
                top.extend(dict(&tables, cids, input));
                // CIDs past the default CIDCount's take one of the font's.
                let given = top
                    .iter()
                    .any(|&(operator, _)| operator == Operator::CidCount);
                if cids > 8_720 && !given {
                    let count = input.integer_in(cids, 65_536);
                    top.push((Operator::CidCount, vec![count]));
                }
                let font_dicts = (0..count)
                    .map(|_| FontDictShape {
                        subrs: subrs(input),
                        entries: dict(&tables, 0, input),
                        private: dict(&[Table::PrivateDict], 0, input),
                    })
                    .collect();
                (top, font_dicts, Some((format, fds)))
            }
        };
        Shape {
            header_size,
            off_size,
            strings,
            global_subrs,
            charstrings,
            top,
            font_dicts,
            fd_select,
            charset,
            encoding,
        }
    }

    /// The font's data.
    fn build(&self) -> Vec<u8> {
        let entries = |entries: &[(Operator, Vec<Operand>)]| {
            let entry =
                |(operator, operands): &(Operator, Vec<Operand>)| entry_of(operands, *operator);
            entries.iter().map(entry).collect()
        };
        let set = Set {
            header_size: self.header_size,
            off_size: self.off_size,
            strings: self.strings.clone(),
            global_subrs: self.global_subrs.clone(),
            ..Font::default().set
        };
        let mut top: Vec<Vec<u8>> = entries(&self.top);
        if let CharsetShape::Predefined(predefined) = self.charset {
            top.push(entry(&[i32::from(predefined.id())], Operator::Charset));
        }
        if let EncodingShape::Predefined(predefined) = self.encoding {
            top.push(entry(&[i32::from(predefined.id())], Operator::Encoding));
        }
        let charstrings = self.charstrings.clone();
        let charset = self.charset.bytes();
        let font = match (&self.fd_select, &self.font_dicts[..]) {
            (None, [one]) => Font {
                set,
                top,
                charstrings,
                private: entries(&one.private),
                subrs: one.subrs.clone(),
                charset,
                encoding: self.encoding.bytes(&self.charset),
                ..Font::default()
            },
            (Some((format, fds)), font_dicts) => {
                let font_dicts = font_dicts.iter().map(|shape| fixture::FontDict {
                    entries: entries(&shape.entries),
                    ..fixture::FontDict::of(entries(&shape.private), shape.subrs.clone())
                });
                // The glyphs' Font DICTs, in ranges of one Font DICT each.
                let fd_select = match format {
                    0 => fixture::fd_select_0(fds),
                    _ => {
                        let mut ranges: Vec<(u16, u8)> = Vec::new();
                        for (gid, &fd) in (0..).zip(fds) {
                            if ranges.last().is_none_or(|&(_, last)| last != fd) {
                                ranges.push((gid, fd));
                            }
                        }
                        let sentinel = u16::try_from(fds.len()).unwrap();
                        fixture::fd_select_3(&ranges, sentinel)
                    }
                };
                Font {
                    set,
                    top,
                    charstrings,
                    charset,
                    private_entry: false,
                    private: Vec::new(),
                    cid: Some(fixture::Cid {
                        fd_array_entry: true,
                        font_dicts: font_dicts.collect(),
                        fd_select: Some(fd_select),
                    }),
                    ..Font::default()
                }
            }
            (None, _) => unreachable!("a name-keyed font's one Private DICT"),
        };
        font.build().data
    }

    /// Holds `font`, of `set`, to the shape.
    fn holds(&self, set: &FontSet<'_>, font: &crate::Font<'_>) {
        let numbers = |operands: &[Operand]| -> Vec<Number> {
            let number = |operand: &Operand| match *operand {
                Operand::Int(n) | Operand::Long(n) => Number::Integer(n),
                Operand::Real(decimal) => Number::Real(decimal),
            };
            operands.iter().map(number).collect()
        };
        // Each of `entries` in `dict`, and no more but `more`: giving how
        // many operands they are.
        let holds = |dict: &Dict<'_>, entries: &Chosen, more: usize| {
            let mut kept = 0;
            for (operator, operands) in entries {
                let read = dict.get(*operator);
                assert_eq!(read, Some(&numbers(operands)[..]), "{operator:?}");
                kept += operands.len();
            }
            assert_eq!(dict.iter().count(), entries.len() + more);
            kept
        };
        for (k, string) in self.strings.iter().enumerate() {
            let sid = Sid::new(u16::try_from(391 + k).unwrap());
            assert_eq!(set.string(sid), Some(&string[..]));
        }
        assert_eq!(font.is_cid(), self.fd_select.is_some());
        assert_eq!(font.glyph_count(), self.charstrings.len());
        for (gid, charstring) in self.charstrings.iter().enumerate() {
            let gid = u16::try_from(gid).unwrap();
            assert_eq!(font.charstring(gid), Some(&charstring[..]));
        }
        let global = font.global_subrs().index().iter();
        assert!(global.eq(self.global_subrs.iter().map(Vec::as_slice)));
        let mut held = 0;
        // charset and Encoding where they're given, CharStrings, and
        // Private's two or a CIDFont's FDSelect and FDArray.
        let charset = usize::from(self.charset != CharsetShape::Default);
        let charset = charset + usize::from(self.encoding != EncodingShape::Default);
        let (more, operands) = match self.fd_select {
            None => (2 + charset, 3 + charset),
            Some(_) => (3 + charset, 3 + charset),
        };
        let mut kept = holds(font.top_dict(), &self.top, more) + operands;
        assert_eq!(font.fd_count(), self.font_dicts.len());
        for (fd, shape) in self.font_dicts.iter().enumerate() {
            if self.fd_select.is_some() {
                let dict = font.font_dict(fd).expect("its Font DICT");
                // And Private's two.
                kept += holds(dict, &shape.entries, 1) + 2;
            }
            let private = font.private(fd).expect("its Private");
            let subrs = usize::from(!shape.subrs.is_empty());
            // And Subrs' one.
            kept += holds(private.dict(), &shape.private, subrs) + subrs;
            match private.local_subrs() {
                Some(local) => {
                    let read = local.index().iter();
                    assert!(read.eq(shape.subrs.iter().map(Vec::as_slice)));
                }
                None => assert!(shape.subrs.is_empty()),
            }
        }
        if let Some((_, fds)) = &self.fd_select {
            let operands = numbers(&self.top[0].1);
            let ros = font.ros().expect("its ROS");
            let read = [
                Number::Integer(ros.registry.get().into()),
                Number::Integer(ros.ordering.get().into()),
                ros.supplement,
            ];
            assert_eq!(read[..], operands[..]);
            for (gid, &fd) in (0..).zip(fds) {
                assert_eq!(font.fd_index(gid), Some(fd));
            }
            held += self.font_dicts.len() * FONT_DICT_BYTES + fds.len();
        }
        // Each glyph named as the shape names it, by its SID or its CID
        // alone, and its name naming it; none past the last.
        let charset = font.charset();
        assert_eq!(charset.format(), self.charset.format());
        let glyphs = u16::try_from(self.charstrings.len()).unwrap();
        for gid in 0..glyphs {
            let name = self.charset.name(gid);
            match font.is_cid() {
                true => {
                    assert_eq!((charset.cid(gid), charset.sid(gid)), (Some(name), None));
                    assert_eq!(charset.cid_to_gid(name), Some(gid));
                    assert_eq!(font.glyph_name(gid), None);
                }
                false => {
                    let sid = Sid::new(name);
                    assert_eq!((charset.sid(gid), charset.cid(gid)), (Some(sid), None));
                    assert_eq!(charset.sid_to_gid(sid), Some(gid));
                    let string = font.glyph_name(gid).expect("a string the set names");
                    assert_eq!(Some(string), set.string(sid));
                }
            }
        }
        assert_eq!((charset.sid(glyphs), charset.cid(glyphs)), (None, None));
        // Each code showing the glyph the shape gives it, a CIDFont none.
        match font.encoding() {
            Some(encoding) => {
                assert!(!font.is_cid());
                assert_eq!(encoding.format(), self.encoding.format());
                let supplements =
                    matches!(&self.encoding, EncodingShape::Own(_, _, sups) if !sups.is_empty());
                assert_eq!(encoding.has_supplements(), supplements);
                let gids = (0..=u8::MAX).map(|code| encoding.gid(code));
                let expected = self.encoding.gids(&self.charset, glyphs);
                assert!(gids.eq(expected), "{:?}", self.encoding);
            }
            None => assert!(font.is_cid() && self.encoding == EncodingShape::Default),
        }
        if let CharsetShape::Own(..) = self.charset {
            held += self.charstrings.len() * CHARSET_ROW_BYTES;
        }
        assert_eq!(font.held(), kept * size_of::<Number>() + held);
    }
}

/// A fixture the fuzzing begins from: [`seeds`]' items.
///
/// Its `Debug` gives its bytes as their length, as every type of the crate's
/// that holds data does.
pub struct Seed {
    /// What it is, a file name's stem.
    pub name: &'static str,
    /// Its bytes.
    pub data: Vec<u8>,
    /// Whether it departs from the format nowhere, so that a reader gives no
    /// fault and no error, and another reader of the format reads it whole.
    pub clean: bool,
}

impl core::fmt::Debug for Seed {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Seed")
            .field("name", &self.name)
            .field("data_len", &self.data.len())
            .field("clean", &self.clean)
            .finish()
    }
}

/// The font the README's first example reads, typed there byte by byte: a set
/// of one font, `Tiny`, of three glyphs, `.notdef`, `A` and `B`, named by a
/// charset of format 0 and coded by the Standard Encoding, each charstring an
/// `endchar`, its Private DICT `defaultWidthX` alone. A test holds the
/// README's bytes to these, so the fuzzer begins from it and the witnesses
/// read it with the other clean seeds.
const EXAMPLE: [u8; 47] = [
    1, 0, 4, 1, // the header
    0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', // the Name INDEX
    0, 1, 1, 1, 8, 168, 15, 173, 17, 142, 183, 18, // the Top DICT INDEX
    0, 0, // the String INDEX
    0, 0, // the Global Subr INDEX
    0, 0, 34, 0, 35, // the charset, at 29
    0, 3, 1, 1, 2, 3, 4, 14, 14, 14, // the CharStrings INDEX, at 34
    248, 136, 20, // the Private DICT, at 44
];

/// Every fixture the tests read, by name: fonts that depart from the format
/// nowhere, the README's first example's among them, and data with one
/// departure each, for each fault and each error the reader gives, and each
/// the analysis of a glyph's charstring gives: the charstring fixtures as
/// font sets, each with the caps the charstring body chooses after it
/// ([`program_seeds`] gives them in the programs body's form).
pub fn seeds() -> Vec<Seed> {
    let mut out = Vec::new();
    let mut seed = |name, data, clean| out.push(Seed { name, data, clean });
    let font = || Font::default();
    let with_set = |set: Set| Font { set, ..font() }.build().data;
    let default_set = || font().set;

    // Clean: the whole font, as Appendix D lays one out, in each offset size;
    // with a longer header, global subrs, two fonts, a deleted one, and
    // twelve, more than the container body reads of a set, which picks them.
    seed("font", font().build().data, true);
    for (name, off_size) in [
        ("font-offsets-2", 2),
        ("font-offsets-3", 3),
        ("font-offsets-4", 4),
    ] {
        let set = Set {
            off_size: Some(off_size),
            ..default_set()
        };
        seed(name, with_set(set), true);
    }
    let set = Set {
        header_size: 7,
        ..default_set()
    };
    seed("header-size-7", with_set(set), true);
    let set = Set {
        global_subrs: vec![vec![11], vec![139, 139, 11]],
        ..default_set()
    };
    seed("global-subrs", with_set(set), true);
    let names = |names: &[&[u8]]| Font {
        names: names.iter().map(|name| name.to_vec()).collect(),
        ..font()
    };
    seed(
        "two-fonts",
        names(&[b"Fixture-Bold", b"Fixture-Regular"]).build().data,
        true,
    );
    let deleted: [&[u8]; 3] = [b"Fixture-Bold", b"\0ixture-Light", b"Fixture-Regular"];
    seed("deleted-font", names(&deleted).build().data, true);
    let twelve: Vec<Vec<u8>> = (b'A'..=b'L')
        .map(|letter| [&b"Fixture-"[..], &[letter]].concat())
        .collect();
    let twelve: Vec<&[u8]> = twelve.iter().map(Vec::as_slice).collect();
    seed("twelve-fonts", names(&twelve).build().data, true);
    seed("example", EXAMPLE.to_vec(), true);

    // A fault each.
    for (name, offset_size) in [("header-offset-size-0", 0), ("header-offset-size-5", 5)] {
        let set = Set {
            offset_size: Some(offset_size),
            ..default_set()
        };
        seed(name, with_set(set), false);
    }
    seed(
        "names-unsorted",
        names(&[b"Fixture-Regular", b"Fixture-Bold"]).build().data,
        false,
    );
    let counts = Set {
        names: vec![b"A".to_vec(), b"B".to_vec()],
        top_dicts: vec![Vec::new()],
        ..Set::default()
    };
    seed("font-count", counts.build().data, false);

    // An error each.
    let set = Set {
        major: 2,
        ..default_set()
    };
    seed("version-2", with_set(set), false);
    let whole = font().build();
    seed("header-cut", whole.data[..3].to_vec(), false);
    let mut data = whole.data.clone();
    data[fixture::HEADER_SIZE] = 3;
    seed("header-size-3", data, false);
    let mut data = whole.data.clone();
    data[whole.set.names.offset_size] = 5;
    seed("name-offset-size-5", data, false);
    let mut data = whole.data.clone();
    fixture::set_offset(&mut data, &whole.set.top_dicts, 0, 0);
    seed("first-offset-0", data, false);
    let mut data = whole.data.clone();
    fixture::set_offset(&mut data, &whole.set.strings, 2, 2);
    seed("offsets-decreasing", data, false);
    let subrs = Set {
        names: vec![b"A".to_vec()],
        top_dicts: vec![Vec::new()],
        global_subrs: vec![vec![11], vec![139, 11]],
        ..Set::default()
    };
    // The data one byte short of the Global Subr INDEX's end: its last
    // object cut.
    let built = subrs.build();
    let data = built.data[..built.global_subrs.end - 1].to_vec();
    seed("object-cut", data, false);
    let no_name = Set {
        top_dicts: vec![Vec::new()],
        ..Set::default()
    };
    seed("no-name", no_name.build().data, false);
    let no_top_dict = Set {
        names: vec![b"A".to_vec()],
        ..Set::default()
    };
    seed("no-top-dict", no_top_dict.build().data, false);

    // Clean fonts of every DICT entry and of local subrs.
    let with_top = |entries: Vec<Vec<u8>>| {
        let mut font = font();
        font.top.extend(entries);
        font
    };
    let with_private = |entries: Vec<Vec<u8>>| {
        let mut font = font();
        font.private.extend(entries);
        font
    };
    let reals = |numbers: &[&str]| {
        numbers
            .iter()
            .map(|number| real(number))
            .collect::<Vec<_>>()
    };
    let top = with_top(vec![
        entry(&[392], Operator::Notice),
        entry(&[393], Operator::Copyright),
        entry(&[1], Operator::IsFixedPitch),
        [real("-12.5"), op(Operator::ItalicAngle)].concat(),
        entry(&[-100], Operator::UnderlinePosition),
        entry(&[50], Operator::UnderlineThickness),
        entry(&[0], Operator::PaintType),
        entry(&[2], Operator::CharstringType),
        [
            reals(&["0.001", "0", "0.000165", "0.001", "0", "0"]).concat(),
            op(Operator::FontMatrix),
        ]
        .concat(),
        entry_of(&[Operand::Long(4_000_000)], Operator::UniqueId),
        entry(&[1, 2, 3], Operator::Xuid),
        entry(&[0], Operator::StrokeWidth),
        entry(&[393], Operator::PostScript),
        entry(&[392], Operator::BaseFontName),
        entry(&[1, 2], Operator::BaseFontBlend),
    ]);
    seed("font-top-entries", top.build().data, true);
    let private = Font {
        private: vec![
            entry(&[-15, 15, 500, 15], Operator::BlueValues),
            entry(&[-250, 10], Operator::OtherBlues),
            entry(&[-15, 15, 500, 15], Operator::FamilyBlues),
            entry(&[-250, 10], Operator::FamilyOtherBlues),
            [real("0.0375"), op(Operator::BlueScale)].concat(),
            entry(&[7], Operator::BlueShift),
            entry(&[1], Operator::BlueFuzz),
            entry(&[40], Operator::StdHw),
            entry(&[90], Operator::StdVw),
            entry(&[40, 5], Operator::StemSnapH),
            entry(&[90, -5], Operator::StemSnapV),
            entry(&[0], Operator::ForceBold),
            entry(&[0], Operator::LanguageGroup),
            [real("0.06"), op(Operator::ExpansionFactor)].concat(),
            entry(&[0], Operator::InitialRandomSeed),
            entry(&[300], Operator::DefaultWidthX),
            entry(&[200], Operator::NominalWidthX),
        ],
        subrs: vec![vec![11], vec![139, 11], vec![140, 140, 11]],
        ..font()
    };
    seed("font-private-entries", private.build().data, true);
    let empty = Font {
        private: Vec::new(),
        ..font()
    };
    seed("font-private-empty", empty.build().data, true);
    let long = |entries: &[(&[i32], Operator)]| {
        let entry = |&(operands, operator): &(&[i32], Operator)| {
            let operands: Vec<Operand> = operands.iter().map(|&n| Operand::Long(n)).collect();
            entry_of(&operands, operator)
        };
        entries.iter().map(entry).collect::<Vec<_>>()
    };
    let five_bytes = Font {
        top: long(&[
            (&[391], Operator::Version),
            (&[392], Operator::FullName),
            (&[393], Operator::FamilyName),
            (&[-50, -200, 650, 800], Operator::FontBBox),
        ]),
        private: long(&[(&[40], Operator::StdHw), (&[300], Operator::DefaultWidthX)]),
        ..font()
    };
    seed("font-five-byte-integers", five_bytes.build().data, true);
    for (name, count) in [("font-subrs-1239", 1239), ("font-subrs-1240", 1240)] {
        let subrs = Font {
            subrs: vec![vec![11]; count],
            ..font()
        };
        seed(name, subrs.build().data, true);
    }

    // A DICT fault each.
    let faulty = [
        (
            "dict-reserved",
            with_private(vec![[int(40), vec![22], op(Operator::BlueShift)].concat()]),
        ),
        ("dict-truncated", with_private(vec![vec![28, 1]])),
        ("dict-trailing-operands", with_private(vec![int(7)])),
        (
            "dict-unknown-operator",
            with_private(vec![[int(4), vec![12, 16]].concat()]),
        ),
        (
            "dict-too-many-operands",
            with_private(vec![entry(&[1; 49], Operator::StemSnapH)]),
        ),
        (
            "dict-operands",
            with_top(vec![entry(&[1, 0, 0, 1, 0], Operator::FontMatrix)]),
        ),
        (
            "dict-repeated",
            with_private(vec![entry(&[41], Operator::StdHw)]),
        ),
        (
            "dict-misplaced",
            with_top(vec![entry(&[40], Operator::StdHw)]),
        ),
        (
            "dict-misplaced-cid",
            with_top(vec![entry(&[8720], Operator::CidCount)]),
        ),
        (
            "dict-real",
            with_private(vec![[real("1.2.3"), op(Operator::BlueScale)].concat()]),
        ),
        (
            "dict-decimal-digits",
            with_private(vec![
                [real("12345678901234567891"), op(Operator::BlueScale)].concat(),
            ]),
        ),
        (
            "dict-exponent",
            with_private(vec![
                [real("1E2147483648"), op(Operator::BlueScale)].concat(),
            ]),
        ),
        (
            "dict-sid-past-max",
            with_top(vec![entry(&[65_000], Operator::Notice)]),
        ),
        (
            "dict-no-string",
            with_top(vec![entry(&[400], Operator::Copyright)]),
        ),
        ("dict-not-first", {
            let mut font = Font::cid();
            font.top.swap(0, 1);
            font
        }),
        ("cid-ros-set-aside", {
            let mut font = Font::cid();
            font.top[0] = entry(&[391, 392], Operator::Ros);
            font
        }),
        (
            "no-private",
            Font {
                private_entry: false,
                ..font()
            },
        ),
    ];
    let mut order = font();
    order
        .private
        .insert(0, entry(&[-250, 10], Operator::OtherBlues));
    for (name, font) in faulty.into_iter().chain([("dict-order", order)]) {
        seed(name, font.build().data, false);
    }

    // A font's error each.
    let errors = [
        (
            "synthetic",
            with_top(vec![entry(&[0], Operator::SyntheticBase)]),
        ),
        (
            "synthetic-set-aside",
            with_top(vec![entry(&[-1], Operator::SyntheticBase)]),
        ),
        (
            "offset-set-aside",
            with_top(vec![entry(&[-1], Operator::Charset)]),
        ),
        (
            "no-charstrings",
            Font {
                charstrings_entry: false,
                ..font()
            },
        ),
        (
            "no-glyphs",
            Font {
                charstrings: Vec::new(),
                ..font()
            },
        ),
    ];
    for (name, font) in errors {
        seed(name, font.build().data, false);
    }
    // The CharStrings INDEX, the Private DICT and the Local Subrs past the
    // data's end, each by its offset, five bytes before its operator.
    let subrs = Font {
        subrs: vec![vec![11]],
        ..font()
    }
    .build();
    let past = |operator: Operator, nth: usize| {
        let mut data = subrs.data.clone();
        let code = op(operator);
        let at = (0..data.len())
            .filter(|&at| data[at..].starts_with(&code) && at >= 5 && data[at - 5] == 29)
            .nth(nth)
            .expect("the entry");
        let len = i32::try_from(data.len() + 1).unwrap();
        data[at - 4..at].copy_from_slice(&len.to_be_bytes());
        data
    };
    seed(
        "charstrings-past-data",
        past(Operator::CharStrings, 0),
        false,
    );
    seed("private-past-data", past(Operator::Private, 0), false);
    seed("subrs-past-data", past(Operator::Subrs, 0), false);
    let cut = subrs.data[..subrs.data.len() - 1].to_vec();
    seed("subrs-cut", cut, false);

    // Clean CIDFonts: FDSelect of each format, one Font DICT, and 256.
    let cid = |change: &dyn Fn(&mut fixture::Cid)| {
        let mut font = Font::cid();
        change(font.cid.as_mut().unwrap());
        font
    };
    let with_fd_select = |fd_select: Vec<u8>| cid(&|cid| cid.fd_select = Some(fd_select.clone()));
    seed("cid-fdselect-3", Font::cid().build().data, true);
    let fdselect_0 = with_fd_select(fixture::fd_select_0(&[0, 1, 1, 0]));
    seed("cid-fdselect-0", fdselect_0.build().data, true);
    let one = cid(&|cid| {
        cid.font_dicts.truncate(1);
        cid.fd_select = Some(fixture::fd_select_3(&[(0, 0)], 4));
    });
    seed("cid-one-font-dict", one.build().data, true);
    let font_dicts = |count: usize| {
        cid(&|cid| {
            let private = vec![entry(&[40], Operator::StdHw)];
            cid.font_dicts = vec![fixture::FontDict::of(private, Vec::new()); count];
            cid.fd_select = Some(fixture::fd_select_3(&[(0, 0), (1, 254), (3, 255)], 4));
        })
    };
    seed("cid-font-dicts-256", font_dicts(256).build().data, true);

    // A CIDFont's fault each.
    let faulty = [
        ("cid-font-dicts-257", font_dicts(257)),
        (
            "cid-empty-range",
            with_fd_select(fixture::fd_select_3(&[(0, 0), (2, 0), (2, 1)], 4)),
        ),
        (
            "cid-sentinel-past-glyphs",
            with_fd_select(fixture::fd_select_3(&[(0, 0), (2, 1)], 5)),
        ),
        (
            "cid-no-fdselect",
            cid(&|cid| {
                cid.font_dicts.truncate(1);
                cid.fd_select = None;
            }),
        ),
        (
            // And a charset the strict reading refuses after it.
            "cid-no-fdselect-charset-format",
            Font {
                charset: Some(vec![255]),
                ..cid(&|cid| {
                    cid.font_dicts.truncate(1);
                    cid.fd_select = None;
                })
            },
        ),
        (
            "cid-font-dict-misplaced",
            cid(&|cid| {
                cid.font_dicts[0]
                    .entries
                    .push(entry(&[40], Operator::StdHw))
            }),
        ),
        (
            "cid-font-dict-no-private",
            cid(&|cid| cid.font_dicts[1].private_entry = false),
        ),
    ];
    // A CIDFont's error each.
    let errors = [
        ("cid-no-fdarray", cid(&|cid| cid.fd_array_entry = false)),
        ("cid-no-font-dicts", cid(&|cid| cid.font_dicts.clear())),
        ("cid-no-fdselect-two", cid(&|cid| cid.fd_select = None)),
        (
            "cid-fdselect-format-4",
            with_fd_select(vec![4, 0, 1, 0, 0, 0, 0, 0, 0, 4]),
        ),
        (
            "cid-fdselect-first-range",
            with_fd_select(fixture::fd_select_3(&[(1, 0)], 4)),
        ),
        (
            "cid-fdselect-no-range",
            with_fd_select(fixture::fd_select_3(&[], 4)),
        ),
        (
            "cid-fdselect-ranges",
            with_fd_select(fixture::fd_select_3(&[(0, 0), (2, 1), (1, 0)], 4)),
        ),
        (
            "cid-fdselect-sentinel-short",
            with_fd_select(fixture::fd_select_3(&[(0, 0), (2, 1)], 3)),
        ),
        (
            "cid-fdselect-font-dict",
            with_fd_select(fixture::fd_select_0(&[0, 1, 2, 0])),
        ),
        (
            "cid-fdselect-range-font-dict",
            with_fd_select(fixture::fd_select_3(&[(0, 0), (2, 2)], 4)),
        ),
    ];
    for (name, font) in faulty.into_iter().chain(errors) {
        seed(name, font.build().data, false);
    }
    // The Font DICT INDEX past the data's end, and the last Font DICT's
    // Private DICT, each by its offset, five bytes before its operator; and
    // an FDSelect at the data's end cut in its ranges.
    let built = Font::cid().build().data;
    let point = |operator: Operator, nth: usize, to: usize, after: &[u8]| {
        let mut data = built.clone();
        let code = op(operator);
        let at = (0..data.len())
            .filter(|&at| data[at..].starts_with(&code) && at >= 5 && data[at - 5] == 29)
            .nth(nth)
            .expect("the entry");
        let to = i32::try_from(to).unwrap();
        data[at - 4..at].copy_from_slice(&to.to_be_bytes());
        data.extend_from_slice(after);
        data
    };
    let past = built.len() + 1;
    let fd_array = point(Operator::FdArray, 0, past, &[]);
    seed("cid-fdarray-past-data", fd_array, false);
    seed(
        "cid-private-past-data",
        point(Operator::Private, 1, past, &[]),
        false,
    );
    let cut = point(Operator::FdSelect, 0, built.len(), &[3, 0, 2, 0, 0, 0]);
    seed("cid-fdselect-cut", cut, false);

    // Clean charsets: a name-keyed font's of each format, naming a standard
    // string's glyphs and one of the set's own; each predefined one, of as
    // many glyphs as it names; and a CIDFont's of formats 1 and 2, to CID
    // 65,535.
    let named = |glyphs: usize, charset: Option<Vec<u8>>, top: Vec<Vec<u8>>| {
        let mut font = font();
        font.set.strings.push(b"Fixture.alt".to_vec());
        font.charstrings = vec![vec![14]; glyphs];
        font.charset = charset;
        font.top.extend(top);
        font
    };
    let ranges = [(34, 2), (394, 0), (66, 0)];
    let own = [
        ("charset-0", fixture::charset_0(&[34, 35, 36, 394, 66])),
        ("charset-1", fixture::charset_1(&ranges)),
        (
            "charset-2",
            fixture::charset_2(&ranges.map(|(first, left)| (first, left.into()))),
        ),
    ];
    for (name, charset) in own {
        seed(name, named(6, Some(charset), Vec::new()).build().data, true);
    }
    for (name, predefined) in [
        ("charset-iso-adobe", PredefinedCharset::IsoAdobe),
        ("charset-expert", PredefinedCharset::Expert),
        ("charset-expert-subset", PredefinedCharset::ExpertSubset),
    ] {
        let glyphs = usize::from(predefined.glyph_count());
        let id = entry(&[i32::from(predefined.id())], Operator::Charset);
        seed(name, named(glyphs, None, vec![id]).build().data, true);
    }
    let cid_charset = |cid_count: i32, charset: Vec<u8>| {
        let mut font = Font::cid();
        font.top[1] = entry(&[cid_count], Operator::CidCount);
        font.charset = Some(charset);
        font
    };
    let cid_1 = cid_charset(8_720, fixture::charset_1(&[(1_000, 2)]));
    seed("cid-charset-1", cid_1.build().data, true);
    let cid_2 = cid_charset(65_536, fixture::charset_2(&[(7, 0), (65_534, 1)]));
    seed("cid-charset-2", cid_2.build().data, true);

    // A charset's fault each.
    let faulty = [
        ("charset-cid-predefined", {
            let mut font = Font::cid();
            font.charset = None;
            font
        }),
        ("charset-short", named(230, None, Vec::new())),
        (
            "charset-long",
            named(2, Some(fixture::charset_1(&[(34, 5)])), Vec::new()),
        ),
        (
            "charset-range",
            cid_charset(65_536, fixture::charset_2(&[(65_534, 2)])),
        ),
        (
            "charset-repeated",
            cid_charset(4, fixture::charset_0(&[1, 1, 3])),
        ),
        (
            "charset-cid-past-count",
            cid_charset(4, fixture::charset_0(&[1, 2, 4])),
        ),
        (
            "charset-sid-past-max",
            named(2, Some(fixture::charset_0(&[65_000])), Vec::new()),
        ),
        (
            "charset-no-string",
            named(2, Some(fixture::charset_0(&[395])), Vec::new()),
        ),
    ];
    // A charset's error each: a format past 2; the data cut in format 0's
    // last entry, a name-keyed font's charset being its last structure; and
    // its offset past the data's end, five bytes before its operator.
    let errors = [(
        "charset-format-3",
        named(2, Some(vec![3, 0, 34]), Vec::new()),
    )];
    for (name, font) in faulty.into_iter().chain(errors) {
        seed(name, font.build().data, false);
    }
    let whole = named(3, Some(fixture::charset_0(&[34, 35])), Vec::new()).build();
    seed(
        "charset-cut",
        whole.data[..whole.data.len() - 1].to_vec(),
        false,
    );
    let mut data = whole.data.clone();
    let code = op(Operator::Charset);
    let at = (5..data.len())
        .find(|&at| data[at..].starts_with(&code) && data[at - 5] == 29)
        .expect("the charset entry");
    let past = i32::try_from(data.len() + 1).unwrap();
    data[at - 4..at].copy_from_slice(&past.to_be_bytes());
    seed("charset-past-data", data, false);

    // Clean encodings: of each format, with supplements and without, one
    // for a glyph the main table doesn't code among them; format 0 of no
    // code, ending the data and with a byte after it, and format 1 of no
    // range, with supplements and without, which PDFium's reading reads
    // otherwise; each over the ISOAdobe charset, so glyph g is named by SID
    // g; the
    // Standard Encoding by its ID over a charset of the font's own; and the
    // Expert Encoding by its ID over the Expert charset.
    let encoded = |glyphs: usize, encoding: Vec<u8>| {
        let mut font = named(glyphs, None, Vec::new());
        font.encoding = Some(encoding);
        font
    };
    let codes = fixture::encoding_0(&[65, 66, 67, 97, 98]);
    let ranges = fixture::encoding_1(&[(65, 2), (97, 1)]);
    let supplements = [(200, 1), (201, 6)];
    let clean = [
        ("encoding-0", codes.clone()),
        ("encoding-0-empty", fixture::encoding_0(&[])),
        ("encoding-0-empty-padded", vec![0, 0, 0]),
        ("encoding-1", ranges.clone()),
        ("encoding-1-empty", fixture::encoding_1(&[])),
        (
            "encoding-1-empty-supplements",
            fixture::supplemented(&fixture::encoding_1(&[]), &supplements),
        ),
        (
            "encoding-0-supplements",
            fixture::supplemented(&codes, &supplements),
        ),
        (
            "encoding-1-supplements",
            fixture::supplemented(&ranges, &supplements),
        ),
    ];
    for (name, encoding) in clean {
        seed(name, encoded(7, encoding).build().data, true);
    }
    let standard = named(
        6,
        Some(fixture::charset_0(&[34, 66, 394, 1, 35])),
        vec![entry(&[0], Operator::Encoding)],
    );
    seed("encoding-standard", standard.build().data, true);
    let expert = PredefinedCharset::Expert;
    let top = vec![
        entry(&[i32::from(expert.id())], Operator::Charset),
        entry(&[1], Operator::Encoding),
    ];
    let glyphs = usize::from(expert.glyph_count());
    seed(
        "encoding-expert",
        named(glyphs, None, top).build().data,
        true,
    );

    // An encoding's fault each: codes for glyphs past the font's, a code
    // given twice, a range past code 255, supplements of a SID no glyph has,
    // of `.notdef`'s, past 64,999 and of no string, and a CIDFont's
    // `Encoding`.
    let supplement = |sid: u16| fixture::supplemented(&fixture::encoding_0(&[65]), &[(66, sid)]);
    let mut cid = Font::cid();
    cid.top.push(entry(&[0], Operator::Encoding));
    let faulty = [
        (
            "encoding-past-glyphs",
            encoded(3, fixture::encoding_0(&[65, 66, 67])),
        ),
        (
            "encoding-repeated-code",
            encoded(4, fixture::encoding_0(&[65, 66, 65])),
        ),
        (
            "encoding-range",
            encoded(13, fixture::encoding_1(&[(250, 9), (10, 1)])),
        ),
        ("encoding-unknown-glyph", encoded(4, supplement(100))),
        ("encoding-notdef-supplement", encoded(4, supplement(0))),
        ("encoding-sid-past-max", encoded(4, supplement(65_000))),
        ("encoding-no-string", encoded(4, supplement(395))),
        ("encoding-cid", cid),
    ];
    // An encoding's error each: a format past 1, its high bit aside; the
    // data cut in its main table and in its supplements, a name-keyed font's
    // encoding being its last structure; and its offset past the data's end.
    let errors = [
        ("encoding-format-2", encoded(3, vec![2, 0])),
        (
            "encoding-format-2-supplements",
            encoded(3, vec![0x82, 0, 0]),
        ),
    ];
    for (name, font) in faulty.into_iter().chain(errors) {
        seed(name, font.build().data, false);
    }
    let cut = |encoding: Vec<u8>| {
        let data = encoded(4, encoding).build().data;
        data[..data.len() - 1].to_vec()
    };
    seed("encoding-cut", cut(fixture::encoding_0(&[65, 66])), false);
    let supplements = fixture::supplemented(&fixture::encoding_0(&[65]), &[(66, 2)]);
    seed("encoding-supplements-cut", cut(supplements), false);
    let mut data = encoded(4, fixture::encoding_0(&[65])).build().data;
    let code = op(Operator::Encoding);
    let at = (5..data.len())
        .find(|&at| data[at..].starts_with(&code) && data[at - 5] == 29)
        .expect("the Encoding entry");
    let past = i32::try_from(data.len() + 1).unwrap();
    data[at - 4..at].copy_from_slice(&past.to_be_bytes());
    seed("encoding-past-data", data, false);
    for programs in charstring::fixtures() {
        if programs.set_seed {
            seed(programs.name, programs.set(), programs.clean);
        }
    }
    out
}

/// A budget's promises under any series of charges and releases: none panics,
/// what's used never passes its limit, a charge within the limit is taken
/// whole, and a refused one changes nothing.
///
/// The first three bytes are the limits, small so that charges reach them:
/// the work, the working memory and the output. Each two bytes after them are
/// a step, what it does and how much: a charge of work or of working memory, a
/// release of working memory, or a charge of either within `u8::MAX` of the
/// largest a `u64` or a `usize` holds.
pub fn limits(data: &[u8]) {
    spend(data);
}

/// Which outcomes a run of [`limits`] met: a charge of work taken, one
/// refused, a charge of working memory taken, one refused.
type Met = [bool; 4];

/// [`limits`]' body, saying which outcomes it met, so that its test can hold
/// the seeded inputs to reaching each.
fn spend(data: &[u8]) -> Met {
    let (head, steps) = data.split_at(data.len().min(3));
    let limit = |i: usize| head.get(i).copied().unwrap_or(0);
    let limits = Limits::DEFAULT
        .with_work(u64::from(limit(0)))
        .with_working(usize::from(limit(1)))
        .with_output(usize::from(limit(2)));
    let mut budget = Budget::new(limits);
    let mut met = [false; 4];
    let (steps, _) = steps.as_chunks::<2>();
    for &[kind, amount] in steps {
        let before = budget.clone();
        match kind % 5 {
            0 => {
                let taken = work(&mut budget, &before, u64::from(amount));
                met[usize::from(!taken)] = true;
            }
            1 => {
                let taken = working(&mut budget, &before, usize::from(amount));
                met[2 + usize::from(!taken)] = true;
            }
            2 => {
                budget.release_working(usize::from(amount));
                assert_eq!(
                    budget.working_used(),
                    before.working_used().saturating_sub(usize::from(amount))
                );
                assert_eq!(budget.work_used(), before.work_used());
            }
            3 => {
                let taken = work(&mut budget, &before, u64::MAX - u64::from(amount));
                met[usize::from(!taken)] = true;
            }
            _ => {
                let taken = working(&mut budget, &before, usize::MAX - usize::from(amount));
                met[2 + usize::from(!taken)] = true;
            }
        }
        assert_eq!(budget.limits(), limits);
        assert!(budget.work_used() <= limits.work);
        assert!(budget.working_used() <= limits.working);
        assert_eq!(budget.work_remaining(), limits.work - budget.work_used());
        assert_eq!(
            budget.working_remaining(),
            limits.working - budget.working_used()
        );
    }
    met
}

/// Charges `units` of work, holds the budget to what it promises of it, and
/// says whether the charge was taken.
fn work(budget: &mut Budget, before: &Budget, units: u64) -> bool {
    let fits = before
        .work_used()
        .checked_add(units)
        .is_some_and(|next| next <= before.limits().work);
    match budget.charge_work(units) {
        Ok(()) => {
            assert!(fits, "a charge past the limit was taken");
            assert_eq!(budget.work_used(), before.work_used() + units);
            assert_eq!(budget.working_used(), before.working_used());
            true
        }
        Err(refused) => {
            assert!(!fits, "a charge within the limit was refused");
            assert_eq!(
                refused,
                Exhausted::Work {
                    used: before.work_used(),
                    requested: units,
                    limit: before.limits().work,
                }
            );
            assert_eq!(*budget, *before, "a refused charge changed the budget");
            false
        }
    }
}

/// Charges `bytes` of working memory, holds the budget to what it promises of
/// it, and says whether the charge was taken.
fn working(budget: &mut Budget, before: &Budget, bytes: usize) -> bool {
    let fits = before
        .working_used()
        .checked_add(bytes)
        .is_some_and(|next| next <= before.limits().working);
    match budget.charge_working(bytes) {
        Ok(()) => {
            assert!(fits, "a charge past the limit was taken");
            assert_eq!(budget.working_used(), before.working_used() + bytes);
            assert_eq!(budget.work_used(), before.work_used());
            true
        }
        Err(refused) => {
            assert!(!fits, "a charge within the limit was refused");
            assert_eq!(
                refused,
                Exhausted::Working {
                    used: before.working_used(),
                    requested: bytes,
                    limit: before.limits().working,
                }
            );
            assert_eq!(*budget, *before, "a refused charge changed the budget");
            false
        }
    }
}

/// The format's fixed tables answer for any number, and their answers agree:
/// a SID names a standard string or a string of the font's own, never both
/// and never neither, and the String INDEX's index of one is the SID less the
/// standard strings; a predefined charset's glyph and SID lead to each other,
/// both ways; a predefined encoding gives a code a standard string's SID,
/// one the charset of its name names; an ID names its charset or encoding,
/// and no other number names one; and a DICT operator's code leads back to
/// it, every one-byte code from 0 to 21 but the escape is one, and an
/// operator's default is one its operands' kind allows.
///
/// Each two bytes are a number, big-endian, taken as a SID, a GID, an ID and
/// an operator's code, and each of its bytes as a code of an encoding; an odd
/// last byte is left.
pub fn tables(data: &[u8]) {
    let (numbers, _) = data.as_chunks::<2>();
    for &number in numbers {
        let n = u16::from_be_bytes(number);
        sid(n);
        charsets(n);
        operator(n);
        for code in number {
            encodings(code);
        }
    }
}

/// What [`tables`] holds of SID `n`.
fn sid(n: u16) {
    let sid = Sid::new(n);
    assert_eq!(sid.get(), n);
    assert_eq!(Sid::from(n), sid);
    assert_eq!(u16::from(sid), n);
    match (sid.standard(), sid.string_index()) {
        (Some(string), None) => {
            assert!(
                n < Sid::STANDARD_STRINGS,
                "SID {n} is past the standard strings"
            );
            assert!(!string.is_empty(), "SID {n}'s standard string is empty");
        }
        (None, Some(index)) => {
            assert!(n >= Sid::STANDARD_STRINGS, "SID {n} is a standard string's");
            assert_eq!(index.checked_add(Sid::STANDARD_STRINGS), Some(n));
        }
        both => panic!("SID {n} is {both:?}"),
    }
}

/// What [`tables`] holds of the predefined charsets for number `n`, a GID, a
/// SID and an ID.
fn charsets(n: u16) {
    for charset in [
        PredefinedCharset::IsoAdobe,
        PredefinedCharset::Expert,
        PredefinedCharset::ExpertSubset,
    ] {
        match charset.sid(n) {
            Some(sid) => {
                assert!(n < charset.glyph_count(), "{charset:?} GID {n}");
                assert!(sid.standard().is_some(), "{charset:?} GID {n}");
                assert_eq!(charset.gid(sid), Some(n), "{charset:?} GID {n}");
            }
            None => assert!(n >= charset.glyph_count(), "{charset:?} GID {n}"),
        }
        if let Some(gid) = charset.gid(Sid::new(n)) {
            assert_eq!(charset.sid(gid), Some(Sid::new(n)), "{charset:?} SID {n}");
        }
        assert_eq!(charset.sid(0), Some(Sid::NOTDEF));
        assert_eq!(charset.gid(Sid::NOTDEF), Some(0));
    }
    match PredefinedCharset::from_id(usize::from(n)) {
        Some(charset) => assert_eq!(u16::from(charset.id()), n),
        None => assert!(n > 2, "charset ID {n}"),
    }
    match PredefinedEncoding::from_id(usize::from(n)) {
        Some(encoding) => assert_eq!(u16::from(encoding.id()), n),
        None => assert!(n > 1, "encoding ID {n}"),
    }
}

/// What [`tables`] holds of DICT operator code `n`.
fn operator(n: u16) {
    let [first, second] = n.to_be_bytes();
    let one_byte = first == 0 && second <= 21 && second != 12;
    let Some(operator) = Operator::from_code(n) else {
        assert!(!one_byte, "one-byte code {second} is no operator's");
        return;
    };
    assert_eq!(operator.code(), n, "{operator:?}");
    assert!(one_byte || first == 12, "{operator:?}'s code {n:#06x}");
    let name = operator.name();
    assert!(
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic()),
        "{operator:?}'s name {name:?}"
    );
    if let Some(default) = operator.default_operands() {
        match operator.operands() {
            Operands::Number | Operands::Boolean => assert_eq!(default.len(), 1, "{operator:?}"),
            Operands::Array => assert!(!default.is_empty(), "{operator:?}"),
            kind => panic!("{operator:?}, of kind {kind:?}, has a default"),
        }
    }
}

/// What [`tables`] holds of the predefined encodings for `code`.
fn encodings(code: u8) {
    for (encoding, charset) in [
        (PredefinedEncoding::Standard, PredefinedCharset::IsoAdobe),
        (PredefinedEncoding::Expert, PredefinedCharset::Expert),
    ] {
        let sid = encoding.sid(code);
        assert!(sid.standard().is_some(), "{encoding:?} code {code}");
        assert!(charset.gid(sid).is_some(), "{encoding:?} code {code}");
    }
}

/// A real's decimal keeps its promises for any sign, significand and
/// exponent: [`Decimal::new`] makes one, normalized and of the value it was
/// given; two of one value are equal and hash alike, and two of values apart
/// aren't equal; its `Display` writes at most 43 bytes, which read back as the
/// same decimal and which `core` parses to [`Decimal::to_f64`], bit for bit;
/// and where the significand is below 2^53 and the exponent within ±22,
/// `to_f64` is IEEE's one rounding of a product or quotient of two exact
/// `f64`s.
///
/// Each 13 bytes are a decimal: a byte of flags, the significand's 8 bytes
/// and the exponent's 4, big-endian; a shorter last chunk is left. The flags'
/// low bit is the sign; their next bit holds the exponent within ±400, so
/// that half the decimals are near an `f64`'s range and not mostly past it;
/// and their high bits are how many powers of ten the significand is
/// multiplied by, and the exponent less, to make the same value again.
pub fn decimal(data: &[u8]) {
    let (chunks, _) = data.as_chunks::<13>();
    for &[flags, s0, s1, s2, s3, s4, s5, s6, s7, e0, e1, e2, e3] in chunks {
        let negative = flags & 1 == 1;
        let significand = u64::from_be_bytes([s0, s1, s2, s3, s4, s5, s6, s7]);
        let mut exponent = i32::from_be_bytes([e0, e1, e2, e3]);
        if flags & 2 == 2 {
            exponent %= 401;
        }
        one_decimal(negative, significand, exponent, u32::from(flags >> 2) % 20);
    }
}

/// What [`decimal`] holds of the decimal ±`significand` × 10^`exponent`, made
/// again with its significand multiplied by 10^`scale`.
fn one_decimal(negative: bool, significand: u64, exponent: i32, scale: u32) {
    let decimal = Decimal::new(negative, significand, exponent);

    // Normalized, and of the value given: the significand's trailing zeros
    // in the exponent, as far as i32::MAX, and zero unsigned.
    match significand {
        0 => assert_eq!(
            (
                decimal.is_negative(),
                decimal.significand(),
                decimal.exponent()
            ),
            (false, 0, 0)
        ),
        _ => {
            assert_eq!(decimal.is_negative(), negative);
            assert!(
                !decimal.significand().is_multiple_of(10) || decimal.exponent() == i32::MAX,
                "{decimal:?}"
            );
            let moved = i64::from(decimal.exponent()) - i64::from(exponent);
            assert!((0..=19).contains(&moved), "{decimal:?}");
            assert_eq!(
                u128::from(decimal.significand()) * 10_u128.pow(moved as u32),
                u128::from(significand),
                "{decimal:?}"
            );
        }
    }

    // The same value made again is the same decimal, hashed alike.
    let again = 10_u64
        .checked_pow(scale)
        .and_then(|power| significand.checked_mul(power))
        .zip(exponent.checked_sub(scale as i32));
    if let Some((significand, exponent)) = again {
        let again = Decimal::new(negative, significand, exponent);
        assert_eq!(again, decimal);
        assert_eq!(hash(again), hash(decimal));
    }
    // Another value, by a sign or a unit of the significand, isn't.
    if significand != 0 {
        assert_ne!(Decimal::new(!negative, significand, exponent), decimal);
        let next = significand.wrapping_add(1).max(1);
        assert_ne!(Decimal::new(negative, next, exponent), decimal);
    }

    // Display: bounded, exact, and parsed by core as to_f64 is.
    let text = decimal.to_string();
    assert!(text.len() <= 43, "{decimal:?}: {text}");
    assert_eq!(read_back(&text), Some(decimal), "{text}");
    let value = decimal.to_f64();
    assert!(!value.is_nan(), "{decimal:?}");
    assert_eq!(
        value.is_sign_negative(),
        decimal.is_negative(),
        "{decimal:?}"
    );
    assert_eq!(
        text.parse::<f64>().map(f64::to_bits),
        Ok(value.to_bits()),
        "{text}"
    );

    // Within the exact fast path, IEEE's one rounding, which to_f64 doesn't
    // use: a significand below 2^53 and a power of ten up to 10^22 are each an
    // f64 exactly.
    if significand < 1 << 53 && (-22..=22).contains(&exponent) {
        // Below 2^53: exact.
        let exact = significand as f64;
        let power = (0..exponent.unsigned_abs()).fold(1.0_f64, |power, _| power * 10.0);
        let magnitude = match exponent < 0 {
            true => exact / power,
            false => exact * power,
        };
        let rounded = if decimal.is_negative() {
            -magnitude
        } else {
            magnitude
        };
        assert_eq!(value.to_bits(), rounded.to_bits(), "{decimal:?}");
    }
}

/// The decimal `Display` wrote as `text`: its sign, its digits with a point
/// among them or not, and an `E` form's exponent, read as written, with no
/// rounding; `None` where it isn't one.
fn read_back(text: &str) -> Option<Decimal> {
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (mantissa, mut exponent) = match text.split_once('E') {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i64>().ok()?),
        None => (text, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    exponent = exponent.checked_sub(i64::try_from(fraction.len()).ok()?)?;
    let mut digits: Vec<u8> = whole.bytes().chain(fraction.bytes()).collect();
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    while digits.len() > 1 && digits.last() == Some(&b'0') {
        digits.pop();
        exponent = exponent.checked_add(1)?;
    }
    let mut significand = 0_u64;
    for digit in digits {
        significand = significand
            .checked_mul(10)?
            .checked_add(u64::from(digit - b'0'))?;
    }
    // The zeros an exponent past i32::MAX holds go back on the significand.
    while exponent > i64::from(i32::MAX) && significand != 0 {
        significand = significand.checked_mul(10)?;
        exponent -= 1;
    }
    let exponent = match significand {
        0 => 0,
        _ => i32::try_from(exponent).ok()?,
    };
    Some(Decimal::new(negative, significand, exponent))
}

/// A decimal's hash, by [`Fnv`].
fn hash(decimal: Decimal) -> u64 {
    let mut hasher = Fnv::new();
    decimal.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    /// A plain generator: what's fuzzed only has to vary, and a seed gives the
    /// same inputs each run.
    fn xorshift(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    /// Every check [`container`] makes of `data`, whatever it picks: of its
    /// first [`FONTS`] fonts, under each caps, through each sink and at their
    /// limits ([`Checks::Every`]), as each test of the body makes them of its
    /// inputs.
    fn contained_every(data: &[u8]) {
        let took = contained(data, Checks::Every);
        assert_eq!([took.sinks[1], took.limits[1]], [0, 0], "every check");
    }

    #[test]
    fn the_limits_body_keeps_its_promises_on_seeded_inputs() {
        assert_eq!(spend(&[]), [false; 4]);
        limits(&[0, 0, 0]);
        let mut state = 0x0cff_f0e7_5eed_0001_u64;
        let mut met = [false; 4];
        for _ in 0..512 {
            let len = (xorshift(&mut state) % 64) as usize;
            let data: Vec<u8> = (0..len).map(|_| xorshift(&mut state) as u8).collect();
            for (all, one) in met.iter_mut().zip(spend(&data)) {
                *all |= one;
            }
        }
        assert_eq!(
            met, [true; 4],
            "the seeded inputs take and refuse charges of both kinds"
        );
    }

    #[test]
    fn the_tables_body_keeps_its_promises_on_seeded_inputs_and_every_number() {
        tables(&[]);
        tables(&[0xff]);
        let mut state = 0x0cff_7ab1_e5ee_d002_u64;
        for _ in 0..512 {
            let len = (xorshift(&mut state) % 64) as usize;
            let data: Vec<u8> = (0..len).map(|_| xorshift(&mut state) as u8).collect();
            tables(&data);
        }
        let every: Vec<u8> = (0..=u16::MAX).flat_map(u16::to_be_bytes).collect();
        tables(&every);
    }

    /// 512 seeded inputs, half of them behind a header of version 1, so that
    /// they reach the INDEXes.
    #[test]
    fn the_container_body_keeps_its_promises_on_seeded_inputs() {
        contained_every(&[]);
        let mut state = 0x0cff_5e75_eed0_0003_u64;
        for _ in 0..512 {
            let len = (xorshift(&mut state) % 96) as usize;
            let mut data: Vec<u8> = (0..len).map(|_| xorshift(&mut state) as u8).collect();
            if xorshift(&mut state).is_multiple_of(2) && len >= 6 {
                let small = xorshift(&mut state);
                data[..6].copy_from_slice(&[1, 0, 4, 1, 0, (small % 4) as u8]);
            }
            contained_every(&data);
        }
    }

    /// Every seed, and each byte of three small ones made 0, 255 and one more
    /// in turn.
    #[test]
    fn the_container_body_keeps_its_promises_on_every_seed_and_each_byte_changed() {
        let seeds = seeds();
        for seed in &seeds {
            contained_every(&seed.data);
        }
        for name in ["font", "two-fonts", "font-offsets-2"] {
            let seed = seeds.iter().find(|seed| seed.name == name).unwrap();
            for i in (0..seed.data.len()).step_by(5) {
                for byte in [0, 0xFF, seed.data[i].wrapping_add(1)] {
                    let mut data = seed.data.clone();
                    data[i] = byte;
                    contained_every(&data);
                }
            }
        }
    }

    /// Whether `font`'s glyphs' analysis departs from the format: any
    /// error, or a fault into `faults`; each glyph under 2^22 units of work;
    /// and where none does, the closure of every glyph, under 2^24, any
    /// error, or a fault.
    fn analysis_departs(font: &crate::Font<'_>, faults: &mut Vec<(Place, Fault)>) -> bool {
        let mut departs = false;
        let gids = 0..u16::try_from(font.glyph_count()).unwrap();
        for gid in gids.clone() {
            let mut budget = Budget::new(Limits::DEFAULT.with_work(1 << 22));
            departs |= font.glyph(gid, &mut budget, &mut *faults).is_err();
        }
        if departs || !faults.is_empty() {
            return true;
        }
        let mut budget = Budget::new(Limits::DEFAULT.with_work(1 << 24));
        let glyphs: Vec<u16> = gids.collect();
        match font.closure(&glyphs, &mut budget, &mut *faults) {
            Ok(closure) => closure.release(&mut budget),
            Err(_) => return true,
        }
        !faults.is_empty()
    }

    /// A clean seed's set and every font of it read with no fault and no
    /// error, and every glyph of each analysed so, and the closure of all
    /// of them made so; every other seed draws one or the other; the
    /// programs body's seeds built and analysed the same; and the seeds'
    /// names are distinct.
    #[test]
    fn a_clean_seed_reads_whole_and_every_other_departs() {
        let seeds = seeds();
        for seed in &seeds {
            let mut faults: Vec<(Place, Fault)> = Vec::new();
            let mut budget = Budget::default();
            let read = FontSet::read(&seed.data, &mut budget, &mut faults);
            let mut departs = read.is_err() || !faults.is_empty();
            if let Ok(set) = &read {
                for font in 0..set.font_count() {
                    let font = set.font(font, &mut budget, &mut faults);
                    departs |= font.is_err() || !faults.is_empty();
                    if let Ok(font) = &font {
                        departs |= analysis_departs(font, &mut faults);
                    }
                }
            }
            assert_eq!(departs, !seed.clean, "{}: {read:?} {faults:?}", seed.name);
        }
        let mut names: Vec<&str> = seeds.iter().map(|seed| seed.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), seeds.len());
        assert!(seeds.iter().any(|seed| seed.name == "font" && seed.clean));

        let fixtures = charstring::fixtures();
        for programs in &fixtures {
            let data = programs.font().build().data;
            let mut budget = Budget::default();
            let set = FontSet::read(&data, &mut budget, ()).unwrap();
            let font = set.font(0, &mut budget, ()).unwrap();
            let mut faults: Vec<(Place, Fault)> = Vec::new();
            let departs = analysis_departs(&font, &mut faults);
            assert_eq!(departs, !programs.clean, "{}: {faults:?}", programs.name);
            // Its cut form is read back as it was written.
            assert_eq!(
                charstring::Programs {
                    name: programs.name,
                    clean: programs.clean,
                    set_seed: programs.set_seed,
                    ..charstring::Programs::uncut(&programs.cut())
                },
                *programs
            );
        }
        let mut names: Vec<&str> = program_seeds().iter().map(|seed| seed.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), fixtures.len());
    }

    /// No seed of either form is longer than libFuzzer's default longest
    /// input, 4,096 bytes, which every seed would raise the fuzzer's to.
    #[test]
    fn every_seed_is_at_most_4096_bytes() {
        for seed in seeds().iter().chain(&program_seeds()) {
            assert!(
                seed.data.len() <= 4096,
                "{}: {}",
                seed.name,
                seed.data.len()
            );
        }
        for seed in subset_seeds() {
            let len = seed.data.len();
            assert!(len <= 4096, "{}: {len}", seed.stem());
        }
    }

    /// Both charstring bodies over their seeds, each byte of three of the
    /// programs body's changed, and 1,024 seeded inputs to each (random
    /// bytes cut as programs, and a charstring seed's set with a byte
    /// changed): they keep
    /// their promises, and what they reach among them is what the seeds are
    /// for: calls of both kinds; glyphs that state their width, and `seac`s;
    /// each refusal the default caps leave to a seed (all but `TooLong`, of
    /// 65,536 bytes), the call numbers a subsetter can't rewrite and the
    /// `seac`s that name no glyph among them, and the programs body's
    /// closures' own two; each cap's refusal under caps the input set
    /// small; each fault; and the programs body's closures made whole, one
    /// holding a shared global subroutine among them.
    #[test]
    fn the_charstring_bodies_keep_their_promises_on_seeded_inputs() {
        use crate::Refusal as R;
        use crate::charstring::Operator as O;
        let mut reached = [Reached::default(), Reached::default()];
        for seed in seeds() {
            reached[0].merge(&charstrings(&seed.data));
        }
        for seed in program_seeds() {
            reached[1].merge(&programs(&seed.data));
        }
        let underflow = R::StackUnderflow { operator: O::Sub };
        let refusals = [
            R::Truncated,
            R::Reserved {
                escaped: false,
                code: 0,
            },
            R::StackOverflow,
            underflow,
            R::TooDeep,
            R::ComputedSubr { by: None },
            R::FractionalSubr,
            R::NoSuchSubr { number: 0 },
            R::TransientIndex { index: 0 },
            R::OutOfRange { operator: O::Index },
            R::Random,
            R::ReturnInGlyph,
            R::AfterEndingCall,
            R::TooManyStems { stems: 0 },
            R::SeacInCidFont,
            R::SeacCode {
                code: crate::charstring::Fixed::ZERO,
            },
            R::SeacGlyph {
                sid: crate::Sid::NOTDEF,
            },
            R::Arguments {
                operator: O::Rlineto,
                count: 0,
            },
            R::HintOrder { operator: O::Hstem },
        ];
        let closures = [
            R::SeacNested { component: 0 },
            R::MaskWidths { first: 0, then: 0 },
        ];
        let capped = [
            R::StackOverflow,
            R::TooManyStems { stems: 0 },
            R::TooDeep,
            R::TooLong { bytes: 0 },
            R::TransientIndex { index: 0 },
        ];
        let faults = [
            Fault::AfterEnd,
            Fault::NoEnd,
            Fault::DivideByZero,
            Fault::NegativeSqrt,
            Fault::TransientUnset,
            Fault::Arguments {
                operator: O::Rlineto,
                count: 0,
            },
            Fault::NoMoveto,
            Fault::HintOrder { operator: O::Hstem },
            Fault::MaskWithoutStems,
            Fault::MaskBits,
        ];
        for (body, reached) in ["charstrings", "programs"].iter().zip(&reached) {
            assert!(reached.glyphs > 0, "{body}");
            assert!(reached.widths > 0, "{body}");
            assert!(reached.components > 0, "{body}");
            assert!(reached.calls[0] > 0 && reached.calls[1] > 0, "{body}");
            for why in &refusals {
                assert!(reached.refused(why, false), "{body}: {why:?}");
            }
            assert!(!reached.refused(&R::TooLong { bytes: 0 }, false), "{body}");
            for why in &capped {
                assert!(reached.refused(why, true), "{body}: {why:?} capped");
            }
            for fault in &faults {
                assert!(reached.faulted(fault), "{body}: {fault:?}");
            }
            // Closures made, of a shared global subroutine among them, and
            // refused as a glyph's analysis isn't; and analyses and closures
            // held to the memory they took.
            assert!(reached.closures > 0 && reached.shared > 0, "{body}");
            for why in &closures {
                assert!(reached.refused(why, false), "{body}: {why:?}");
            }
            assert!(reached.held > 0, "{body}");
        }
        assert!(reached[1].summarised > 0, "{:?}", reached[1]);

        for name in ["charstring-calls", "charstring-cid", "charstring-hints"] {
            let seed = program_seeds().into_iter().find(|seed| seed.name == name);
            let seed = seed.unwrap().data;
            for i in 0..seed.len() {
                for byte in [0, 0xFF, seed[i].wrapping_add(1)] {
                    let mut data = seed.clone();
                    data[i] = byte;
                    let _ = programs(&data);
                }
            }
        }
        let mut state = 0x0cff_c4a5_5eed_0008_u64;
        // The DAG's seed spends the bodies' whole work in every pass, the
        // slowest seed by far in a test's build, so it isn't changed and run
        // again.
        let sets: Vec<Seed> = seeds()
            .into_iter()
            .filter(|seed| seed.name.starts_with("charstring-"))
            .filter(|seed| seed.name != "charstring-computing-dag")
            .collect();
        for _ in 0..128 {
            let len = (xorshift(&mut state) % 160) as usize;
            let data: Vec<u8> = (0..len).map(|_| xorshift(&mut state) as u8).collect();
            let _ = programs(&data);
            let mut set = sets[xorshift(&mut state) as usize % sets.len()]
                .data
                .clone();
            let at = xorshift(&mut state) as usize % set.len();
            set[at] = xorshift(&mut state) as u8;
            let _ = charstrings(&set);
        }
    }

    /// The outline body over the seeds of both forms, each byte of three
    /// of the drawing seeds changed, and 1,024 seeded inputs (random bytes,
    /// and a charstring or drawing seed's set with a byte changed): it
    /// keeps its promises, and what it reaches among them is what the
    /// seeds are for: glyphs drawn whole, `seac`s with their components
    /// among them, their subpaths, lines, curves and masks; a coordinate
    /// that wrapped; glyphs drawn whose calls' numbers the analysis
    /// refuses, which no drawing is refused for; paths held to what their
    /// operators draw; each refusal a drawing meets under the default caps
    /// (all but `TooLong`, of 65,536 bytes), a nested `seac`'s among them;
    /// each cap's under caps the input set small; the work run out;
    /// glyphs drawn as PDFium draws, some otherwise than the note's reading
    /// or where it refuses, and glyphs PDFium draws nothing of; and
    /// through each font's handle, every drawing held to the font's, glyphs
    /// drawn over the data with a byte changed, and glyphs gone from it.
    #[test]
    fn the_outline_body_keeps_its_promises_on_seeded_inputs() {
        use crate::Refusal as R;
        use crate::charstring::Operator as O;
        let mut drew = Drew::default();
        for seed in seeds().iter().chain(&program_seeds()) {
            drew.merge(&outlines(&seed.data));
        }
        assert!(drew.glyphs > 0 && drew.components > 0, "{drew:?}");
        assert!(drew.subpaths > 0 && drew.lines > 0, "{drew:?}");
        assert!(drew.curves > 0 && drew.masks > 0, "{drew:?}");
        assert!(drew.wrapped > 0 && drew.computed > 0, "{drew:?}");
        assert!(drew.counted > 0 && drew.exhausted > 0, "{drew:?}");
        assert!(drew.short > 0, "{drew:?}");
        assert!(drew.kept > 0 && drew.changed > 0, "{drew:?}");
        assert!(drew.gone > 0, "{drew:?}");
        let refusals = [
            R::Truncated,
            R::Reserved {
                escaped: false,
                code: 0,
            },
            R::StackOverflow,
            R::StackUnderflow { operator: O::Sub },
            R::TooDeep,
            R::NoSuchSubr { number: 0 },
            R::TransientIndex { index: 0 },
            R::OutOfRange { operator: O::Index },
            R::Random,
            R::ReturnInGlyph,
            R::AfterEndingCall,
            R::TooManyStems { stems: 0 },
            R::SeacInCidFont,
            R::SeacCode {
                code: crate::charstring::Fixed::ZERO,
            },
            R::SeacGlyph {
                sid: crate::Sid::NOTDEF,
            },
            R::SeacNested { component: 0 },
            R::Arguments {
                operator: O::Rlineto,
                count: 0,
            },
            R::HintOrder { operator: O::Hstem },
        ];
        for why in &refusals {
            assert!(drew.refused(why, false), "{why:?}");
        }
        // As PDFium draws: glyphs drawn whole, some of them otherwise than
        // the note's reading draws or where it refuses, and glyphs PDFium
        // draws nothing of.
        assert!(drew.pdfium > 0 && drew.parted > 0, "{drew:?}");
        assert!(drew.undrawn > 0, "{drew:?}");
        let capped = [
            R::StackOverflow,
            R::TooManyStems { stems: 0 },
            R::TooDeep,
            R::TooLong { bytes: 0 },
            R::TransientIndex { index: 0 },
        ];
        for why in &capped {
            assert!(drew.refused(why, true), "{why:?} capped");
        }
        // And the two a drawing as PDFium draws gives, which are a glyph
        // PDFium draws nothing of, never a charstring's refusal.
        let never = [
            R::ComputedSubr { by: None },
            R::FractionalSubr,
            R::TooLong { bytes: 0 },
            R::Operand { operator: O::Index },
            R::TooManyOperations,
        ];
        for why in &never {
            assert!(!drew.refused(why, false), "{why:?}");
        }

        for name in [
            "outline-seac",
            "outline-counts",
            "outline-calls",
            "outline-pdfium",
        ] {
            let seed = program_seeds().into_iter().find(|seed| seed.name == name);
            let seed = seed.unwrap().data;
            for i in (0..seed.len()).step_by(7) {
                for byte in [0, 0xFF, seed[i].wrapping_add(1)] {
                    let mut data = seed.clone();
                    data[i] = byte;
                    let _ = outlines(&data);
                }
            }
        }
        let mut state = 0x0cff_d4a3_5eed_0009_u64;
        // But the DAG's seed, which spends the body's whole work in every
        // pass.
        let sets: Vec<Seed> = seeds()
            .into_iter()
            .filter(|seed| {
                seed.name.starts_with("charstring-") || seed.name.starts_with("outline-")
            })
            .filter(|seed| seed.name != "charstring-computing-dag")
            .collect();
        for _ in 0..128 {
            let len = (xorshift(&mut state) % 160) as usize;
            let data: Vec<u8> = (0..len).map(|_| xorshift(&mut state) as u8).collect();
            let _ = outlines(&data);
            let mut set = sets[xorshift(&mut state) as usize % sets.len()]
                .data
                .clone();
            let at = xorshift(&mut state) as usize % set.len();
            set[at] = xorshift(&mut state) as u8;
            let _ = outlines(&set);
        }
    }

    /// The subset body over its seeds, and 4,096 seeded inputs (a seed but
    /// a bound one, its head's bytes each drawn anew now and then and a
    /// byte of its font changed, or random bytes): it keeps its promises,
    /// and what it reaches among them is what the seeds are for: subsets
    /// written under each keying, of a frozen numbering among them, glyphs
    /// held to their source's recordings, subsets held to the source's
    /// keying's, subset again and held to the limits they took; each of a
    /// subset's own refusals, the map's three, a glyph without a name, one
    /// past the last, a subset too large and past its output, a `seac`
    /// keyed by CIDs and a program its calls' new numbers make too long;
    /// and the work run out. Each bound seed is written, a computing one
    /// taking all the work but a sixteenth at the most.
    #[test]
    fn the_subset_body_keeps_its_promises_on_seeded_inputs() {
        use crate::Refusal as R;
        let mut wrote = Wrote::default();
        let all = subset_seeds();
        let mut stems: Vec<std::string::String> = all.iter().map(SubsetSeed::stem).collect();
        stems.sort_unstable();
        stems.dedup();
        assert_eq!(stems.len(), all.len(), "a file a seed");
        for seed in &all {
            let reached = subset(&seed.data);
            if seed.bound {
                assert_eq!(reached.written.iter().sum::<u64>(), 1, "{}", seed.stem());
            }
            if seed.bound && seed.name == "bound-computing" {
                let most = SUBSET_WORK - SUBSET_WORK / 16;
                assert!(reached.work >= most, "{}: {}", seed.stem(), reached.work);
            }
            wrote.merge(&reached);
        }
        let mut state = 0x0cff_5b5e_75ee_d009_u64;
        let unbound: Vec<&SubsetSeed> = all.iter().filter(|seed| !seed.bound).collect();
        for _ in 0..512 {
            let data = match xorshift(&mut state) % 4 {
                0 => {
                    let len = (xorshift(&mut state) % 256) as usize;
                    (0..len).map(|_| xorshift(&mut state) as u8).collect()
                }
                _ => {
                    let seed = unbound[xorshift(&mut state) as usize % unbound.len()];
                    let mut data = seed.data.clone();
                    let head = subset::HEAD;
                    for byte in &mut data[..head] {
                        if xorshift(&mut state).is_multiple_of(8) {
                            *byte = xorshift(&mut state) as u8;
                        }
                    }
                    if data.len() > head && xorshift(&mut state).is_multiple_of(2) {
                        let at = head + xorshift(&mut state) as usize % (data.len() - head);
                        data[at] = xorshift(&mut state) as u8;
                    }
                    data
                }
            };
            wrote.merge(&subset(&data));
        }
        assert!(wrote.written.iter().all(|&n| n > 0), "{wrote:?}");
        assert!(wrote.frozen > 0, "{wrote:?}");
        assert!(wrote.recorded > 0 && wrote.partners > 0, "{wrote:?}");
        assert!(wrote.again > 0 && wrote.held > 0, "{wrote:?}");
        assert!(wrote.rewritten > 0, "{wrote:?}");
        // A subset whose numbers take three bytes under the bias 1,131.
        assert!(wrote.subrs >= 2_263, "{wrote:?}");
        let errors = [
            Error::CidMap { cids: 0, glyphs: 0 },
            Error::NotdefCid { cid: 0 },
            Error::CidTwice {
                cid: 0,
                glyphs: [0, 0],
            },
            Error::Unkeyed { glyph: 0 },
            Error::NoSuchGlyph {
                glyph: 0,
                glyphs: 0,
            },
            Error::TooLarge { bytes: 0 },
        ];
        for error in &errors {
            assert!(wrote.met(error), "{error:?}");
        }
        let output = Exhausted::Output { bytes: 0, limit: 0 };
        let work = Exhausted::Work {
            used: 0,
            requested: 0,
            limit: 0,
        };
        for exhausted in [output, work] {
            assert!(wrote.ran_out(&exhausted), "{exhausted:?}");
        }
        for why in [R::SeacInCidFont, R::TooLong { bytes: 0 }] {
            assert!(wrote.refused(&why), "{why:?}");
        }
    }

    /// 128 seeded inputs, and the ends: no input, and an input of every
    /// byte 0xFF, which chooses every entry; each font read with every
    /// check.
    #[test]
    fn the_built_body_keeps_its_promises_on_seeded_inputs() {
        let every = |data: &[u8]| {
            let took = shaped(data, Checks::Every);
            assert_eq!(took.limits[1], 0, "every check");
        };
        every(&[]);
        every(&[0xFF; 4096]);
        let mut state = 0x0cff_b1d7_5eed_0006_u64;
        for _ in 0..128 {
            let len = (xorshift(&mut state) % 512) as usize;
            let data: Vec<u8> = (0..len).map(|_| xorshift(&mut state) as u8).collect();
            every(&data);
        }
    }

    /// The built body's choices reach what it promises to choose: every
    /// operator it may give, each operand's form, the subrs either side of
    /// §16's first step, a CIDFont's FDSelect in both formats, a range of the
    /// last glyph alone among them, of 1, 4 and 256 Font DICTs; and a
    /// name-keyed font's charset of every kind, the default, each predefined
    /// one and each format of its own, a CIDFont's of each format, CIDs past
    /// 65,500 and past the default CIDCount's, ranges of more than one name,
    /// and runs in reverse; and a name-keyed font's encoding of every kind,
    /// the default, each predefined one and each format of its own, format 0
    /// of no code, format 1 of a range of more than one code, and
    /// supplements, and a CIDFont's none.
    #[test]
    fn the_built_bodys_choices_reach_every_entry_and_form() {
        let mut state = 0x0cff_c401_ce5e_ed07_u64;
        let mut operators = Vec::new();
        let mut forms = [false; 3];
        let mut subrs = Vec::new();
        let mut formats = [false; 2];
        let mut font_dict_counts = Vec::new();
        let mut one_glyph_last = false;
        let mut charsets = Vec::new();
        let mut cids = Vec::new();
        let (mut ranges, mut reversed) = (false, false);
        let mut encodings = Vec::new();
        let (mut no_code, mut code_ranges, mut supplemented) = (false, false, false);
        for _ in 0..1024 {
            let len = (xorshift(&mut state) % 512) as usize;
            let data: Vec<u8> = (0..len).map(|_| xorshift(&mut state) as u8).collect();
            let shape = Shape::choose(&mut Choices { data: &data, at: 0 });
            let cid = shape.fd_select.is_some();
            let kind = match &shape.charset {
                CharsetShape::Default => 0,
                CharsetShape::Predefined(predefined) => 1 + predefined.id(),
                CharsetShape::Own(format, names) => {
                    if cid {
                        cids.extend(names.iter().copied());
                    }
                    let pairs = names.windows(2);
                    ranges |= pairs
                        .clone()
                        .any(|pair| pair[0].checked_add(1) == Some(pair[1]));
                    reversed |= pairs.clone().any(|pair| pair[1] < pair[0]);
                    4 + format
                }
            };
            charsets.push((cid, kind));
            let kind = match &shape.encoding {
                EncodingShape::Default => 0,
                EncodingShape::Predefined(predefined) => 1 + predefined.id(),
                EncodingShape::Own(format, codes, supplements) => {
                    no_code |= *format == 0 && codes.is_empty();
                    code_ranges |= *format == 1
                        && (codes.windows(2)).any(|pair| pair[0].checked_add(1) == Some(pair[1]));
                    supplemented |= !supplements.is_empty();
                    3 + format
                }
            };
            encodings.push((cid, kind));
            let font_dicts = shape.font_dicts.iter();
            let dicts = font_dicts.flat_map(|shape| shape.entries.iter().chain(&shape.private));
            for (operator, operands) in shape.top.iter().chain(dicts) {
                operators.push(*operator);
                for operand in operands {
                    let form = match operand {
                        Operand::Int(_) => 0,
                        Operand::Long(_) => 1,
                        Operand::Real(_) => 2,
                    };
                    forms[form] = true;
                }
            }
            subrs.extend(shape.font_dicts.iter().map(|shape| shape.subrs.len()));
            match &shape.fd_select {
                Some((format, fds)) => {
                    formats[usize::from(*format == 3)] = true;
                    font_dict_counts.push(shape.font_dicts.len());
                    // A range of one glyph, the last glyph's.
                    let last = fds.len().checked_sub(2).map(|i| fds[i] != fds[i + 1]);
                    one_glyph_last |= *format == 3 && last == Some(true);
                }
                None => assert_eq!(shape.font_dicts.len(), 1),
            }
        }
        operators.sort_unstable_by_key(|&operator| operator as usize);
        operators.dedup();
        let choosable = VARIANTS.iter().filter(|&&operator| {
            (!Shape::NOT_CHOSEN.contains(&operator) || operator == Operator::Ros)
                && !Shape::CID_NOT_CHOSEN[1..].contains(&operator)
                && operator != Operator::Subrs
        });
        assert!(choosable.eq(operators.iter()));
        assert_eq!(forms, [true; 3]);
        assert!(subrs.contains(&1239) && subrs.contains(&1240) && subrs.contains(&0));
        assert_eq!(formats, [true; 2]);
        assert!(one_glyph_last);
        for count in [1, 4, FONT_DICTS] {
            assert!(font_dict_counts.contains(&count), "{count} Font DICTs");
        }
        charsets.sort_unstable();
        charsets.dedup();
        let every = (0..7).map(|kind| (false, kind));
        let expected: Vec<(bool, u8)> = every.chain((4..7).map(|kind| (true, kind))).collect();
        assert_eq!(charsets, expected);
        assert!(cids.iter().any(|&cid| cid > 65_500));
        assert!(cids.iter().any(|&cid| (8_720..=65_500).contains(&cid)));
        assert!(ranges && reversed);
        encodings.sort_unstable();
        encodings.dedup();
        let every = (0..5).map(|kind| (false, kind));
        let expected: Vec<(bool, u8)> = every.chain([(true, 0)]).collect();
        assert_eq!(encodings, expected);
        assert!(no_code && code_ranges && supplemented);
    }

    /// The seed of twelve fonts, each the default font.
    fn twelve_fonts() -> Vec<u8> {
        let seed = seeds().into_iter().find(|seed| seed.name == "twelve-fonts");
        seed.expect("the seed of twelve fonts").data
    }

    /// The container body reads the fonts it picks, at most [`FONTS`] of
    /// them, by each reading, each read under what's left of the work it
    /// gives them, and none after the first refused for it.
    #[test]
    fn the_container_body_reads_the_fonts_it_picks_within_their_work() {
        let data = &twelve_fonts();
        let set = FontSet::read(data, &mut Budget::default(), ()).unwrap();
        assert_eq!(set.font_count(), 12);
        let mut budget = Budget::default();
        let _ = set.font(0, &mut budget, ()).unwrap();
        let one = budget.work_used();
        let first = Pick::EVERY[0];
        let mut took = Took::default();
        let all = fonts(&set, Caps::DEFAULT, data, FONTS_WORK, first, &mut took);
        assert_eq!(all, (FONTS, FONTS as u64 * 2 * one));
        assert_eq!((took.fonts, took.later, took.furthest), (8, 7, 7));
        // Three reads' work and half another's: the first font read by both
        // readings, the second by the first and refused by the second, and no
        // more read.
        let mut took = Took::default();
        let some = fonts(
            &set,
            Caps::DEFAULT,
            data,
            3 * one + one / 2,
            first,
            &mut took,
        );
        assert_eq!(some, (2, 3 * one));
        assert_eq!(took.fonts, 1);
        // From the tenth, every other: the tenth and the twelfth.
        let pick = Pick {
            start: 9,
            stride: 1,
            ..first
        };
        let mut took = Took::default();
        let picked = fonts(&set, Caps::DEFAULT, data, FONTS_WORK, pick, &mut took);
        assert_eq!(picked, (2, 2 * 2 * one));
        assert_eq!((took.fonts, took.later, took.furthest), (2, 2, 11));
        assert_eq!(pick.indexes(12).collect::<Vec<_>>(), [9, 11]);
        // Taken modulo the count, and every font of a set of one.
        let pick = Pick {
            start: 12 + 5,
            stride: 12 + 2,
            ..first
        };
        assert_eq!(pick.indexes(12).collect::<Vec<_>>(), [5, 8, 11]);
        assert_eq!(pick.indexes(1).collect::<Vec<_>>(), [0]);
    }

    /// An input picks a font past the [`FONTS`] first of its set, and
    /// [`container`] reads it: a set of twelve fonts with a byte after it,
    /// the first byte whose hash picks a font from the ninth on.
    #[test]
    fn container_reads_a_font_past_the_eighth() {
        let set = twelve_fonts();
        let data = (0..=u8::MAX)
            .map(|byte| [&set[..], &[byte]].concat())
            .find(|data| Pick::of(data).start % 12 >= FONTS)
            .expect("a byte that picks a font past the eighth");
        let took = container(&data);
        assert_eq!(took.sets, 1);
        assert!(took.fonts >= 1, "{took:?}");
        assert!(took.furthest >= FONTS, "{took:?}");
    }

    /// The fuzz target's seeds take every check its bodies pick: read by
    /// [`container`] and by [`built`] as the `cff` target reads each seed of
    /// its folder (the seeds, the programs body's and the subset body's),
    /// they read a set whole and its fonts, each side of every choice, and
    /// [`container`] a font after the first of its set. So no check goes
    /// unmade for want of a seed that picks it.
    #[test]
    fn the_seeds_take_every_arm() {
        let mut inputs: Vec<Vec<u8>> = seeds().into_iter().map(|seed| seed.data).collect();
        inputs.extend(program_seeds().into_iter().map(|seed| seed.data));
        inputs.extend(subset_seeds().into_iter().map(|seed| seed.data));
        let (mut read, mut shaped) = (Took::default(), Took::default());
        for data in &inputs {
            read.merge(&container(data));
            shaped.merge(&built(data));
        }
        assert!(read.every(true), "{read:?}");
        assert!(shaped.every(false), "{shaped:?}");
    }

    /// Every seed's font damaged in each byte keeps the promises, for the
    /// seeds of local subrs and of every DICT entry, and an encoding's of
    /// ranges and supplements.
    #[test]
    fn the_container_body_keeps_its_promises_on_each_byte_of_the_entries_seeds_changed() {
        let seeds = seeds();
        let names = [
            "font-top-entries",
            "font-private-entries",
            "encoding-1-supplements",
        ];
        for name in names {
            let seed = seeds.iter().find(|seed| seed.name == name).unwrap();
            for i in (0..seed.data.len()).step_by(5) {
                let mut data = seed.data.clone();
                data[i] = data[i].wrapping_add(1);
                contained_every(&data);
            }
        }
    }

    /// A CIDFont whose Font DICTs share a non-empty Private DICT keeps its
    /// promises through [`container`]: the shared Private DICT's operands are
    /// counted once in [`Font::held`](crate::Font::held).
    #[test]
    fn the_container_body_counts_a_shared_private_dict_once() {
        let private = vec![entry(&[40], Operator::StdHw)];
        let built = Font {
            top: vec![entry(&[0, 0, 0], Operator::Ros)],
            charstrings: vec![vec![14], vec![14]],
            charset: Some(fixture::charset_0(&[1])),
            private_entry: false,
            private: Vec::new(),
            cid: Some(fixture::Cid {
                fd_array_entry: true,
                font_dicts: vec![
                    fixture::FontDict::of(private.clone(), Vec::new()),
                    fixture::FontDict::of(private, Vec::new()),
                ],
                fd_select: Some(fixture::fd_select_0(&[0, 1])),
            }),
            ..Font::default()
        }
        .build();
        let (at, next) = (built.font_dicts[0].private, built.font_dicts[1].private);
        let len = i32::try_from(next - at).unwrap();
        let at = i32::try_from(at).unwrap();
        let mut data = built.data;
        let private_entry = *built.font_dicts[1].entries.last().unwrap();
        let replacement = [fixture::int5(len), fixture::int5(at)].concat();
        data[private_entry..private_entry + 10].copy_from_slice(&replacement);
        contained_every(&data);
    }

    /// `CFF_FONT_FUZZ_SEEDS` names a folder: writes each seed there as
    /// `<name>.cff`, a clean one as `clean-<name>.cff`, for the fuzzer to begin
    /// from and another reader to judge; each of the programs body's as
    /// `programs-<name>.bin`; and each of the subset body's as
    /// `subset-<keying>-<reading>-<name>.bin`.
    #[test]
    #[ignore = "needs CFF_FONT_FUZZ_SEEDS, a folder to write the seeds to"]
    fn the_seeds_are_written() {
        let dir =
            std::env::var_os("CFF_FONT_FUZZ_SEEDS").expect("CFF_FONT_FUZZ_SEEDS names a folder");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for seed in seeds() {
            let name = match seed.clean {
                true => std::format!("clean-{}.cff", seed.name),
                false => std::format!("{}.cff", seed.name),
            };
            std::fs::write(dir.join(name), &seed.data).unwrap();
        }
        for seed in program_seeds() {
            let name = std::format!("programs-{}.bin", seed.name);
            std::fs::write(dir.join(name), &seed.data).unwrap();
        }
        for seed in subset_seeds() {
            let name = std::format!("{}.bin", seed.stem());
            std::fs::write(dir.join(name), &seed.data).unwrap();
        }
    }

    /// 4,096 seeded inputs, and the ends: every sign, a significand of 0, 1,
    /// 9, 10, 2^53 − 1, 2^53, 10^19 and `u64::MAX`, and an exponent of
    /// `i32::MIN`, ±400, ±22, ±1, 0 and `i32::MAX`, each scaled 0 to 19 times.
    #[test]
    fn the_decimal_body_keeps_its_promises_on_seeded_inputs_and_the_ends() {
        decimal(&[]);
        decimal(&[0; 12]);
        let mut state = 0x0cff_dec1_5eed_0005_u64;
        for _ in 0..512 {
            let len = (xorshift(&mut state) % 140) as usize;
            let data: Vec<u8> = (0..len).map(|_| xorshift(&mut state) as u8).collect();
            decimal(&data);
        }
        let significands = [
            0,
            1,
            9,
            10,
            (1 << 53) - 1,
            1 << 53,
            10_u64.pow(19),
            u64::MAX,
        ];
        let exponents = [i32::MIN, -400, -22, -1, 0, 1, 22, 400, i32::MAX];
        let mut ends = Vec::new();
        for scale in 0..20_u8 {
            for sign in 0..2 {
                for significand in significands {
                    for exponent in exponents {
                        ends.push(scale << 2 | sign);
                        ends.extend(significand.to_be_bytes());
                        ends.extend(exponent.to_be_bytes());
                    }
                }
            }
        }
        decimal(&ends);
    }

    #[test]
    fn the_decimal_bodys_read_back_reads_what_display_writes_and_no_more() {
        let decimal = Decimal::new(true, 225, -2);
        assert_eq!(read_back("-2.25"), Some(decimal));
        assert_eq!(read_back("-2.250"), Some(decimal));
        assert_eq!(read_back("-225E-2"), Some(decimal));
        assert_eq!(read_back("0"), Some(Decimal::new(false, 0, 0)));
        assert_eq!(
            read_back("1E2147483648"),
            Some(Decimal::new(false, 10, i32::MAX))
        );
        // 10^19 the most a significand holds past i32::MAX, so 10^20 is none.
        assert_eq!(
            read_back("1E2147483666"),
            Some(Decimal::new(false, 10_u64.pow(19), i32::MAX))
        );
        for text in [
            "",
            "-",
            ".",
            "E1",
            "2.x",
            "18446744073709551616",
            "1E2147483667",
        ] {
            assert_eq!(read_back(text), None, "{text}");
        }
    }

    #[test]
    fn the_largest_charges_are_refused_by_the_body_too() {
        // A step of kind 3 and one of kind 4, amount 0: `u64::MAX` and
        // `usize::MAX` against limits of 255.
        assert_eq!(
            spend(&[255, 255, 255, 3, 0, 4, 0]),
            [false, true, false, true]
        );
        // Kinds 0 and 1 at the limits exactly, then one past each.
        assert_eq!(
            spend(&[7, 9, 0, 0, 7, 1, 9, 0, 1, 1, 1]),
            [true, true, true, true]
        );
    }
}
