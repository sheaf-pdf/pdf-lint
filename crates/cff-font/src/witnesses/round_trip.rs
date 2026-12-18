//! Every operator, DICT entry and predefined table through a subset and
//! back: each of the 52 DICT operators of Technical Note #5176's Tables 9,
//! 10 and 23; each of the 48 charstring operators of Technical Note #5177's
//! Appendix A, in a glyph's own program and in a local and a global
//! subroutine; every glyph of the three predefined charsets and every code
//! of the two predefined encodings; and Subr INDEXes at each edge of §16's
//! bias. The notes' counts are typed here, each with its table, so a test
//! that walked another number fails.
//!
//! Each subset is held to its source by the crate's reader
//! ([`held_to_keyed`]: every DICT entry, name, code, closure, and each
//! glyph's analysis and recording) and by read-fonts', an outside one: its
//! DICTs entry for entry, its glyphs' names and its codes' glyphs, and each
//! kept glyph drawn as its source glyph ([`subset_drawn_as_source`]).

use std::collections::BTreeSet;
use std::format;
use std::string::String;
use std::vec;
use std::vec::Vec;

use read_fonts::ps;
use read_fonts::ps::cff::CffFontRef;
use read_fonts::ps::cff::dict::{Operator as R, Token};
use read_fonts::ps::cff::index::Index as TheirIndex;
use read_fonts::ps::cff::v1::Cff;
use read_fonts::types::GlyphId;
use read_fonts::{FontData, FontRead};

use super::{Command, Drawings, Outlined, draw, subset_drawn_as_source};
use crate::charstring::{OPERATORS, Operator as C};
use crate::dict::{Operator as D, Table, VARIANTS};
use crate::fixture::charstring::{self as cs, T, program};
use crate::fixture::{
    Cid, Font as Built, FontAt, FontDict, Operand, charset_0, encoding_0, entry, entry_of,
    fd_select_3, int, op, real,
};
use crate::subset::tests::{held_to_keyed, read, subset_keyed};
use crate::{
    Budget, CharsetFormat, Cids, Collection, EncodingFormat, Error, Font, FontSet, Keying,
    PredefinedCharset, PredefinedEncoding, Reading, Refusal, Sid,
};

use T::{N, Op as O, Raw};

/// The keying by CIDs each DICT font is subset under too: its GIDs,
/// Adobe-Identity-0.
const BY_GID: Keying<'static> = Keying::Cid {
    cids: Cids::Gid,
    collection: Collection::ADOBE_IDENTITY,
};

/// What the round trips held, counted.
#[derive(Debug, Default)]
struct Held {
    /// The subsets held to their sources.
    subsets: usize,
    /// What read-fonts drew of them.
    drawn: Drawings,
    /// The subsets whose DICTs read-fonts read, entry for entry.
    dicts: usize,
    /// The names and codes read-fonts read of name-keyed subsets.
    names: usize,
}

/// Subsets font 0 of `data`, read by `reading`, to `asked`, keyed as
/// `keying`, and holds the subset to it: by the crate's reader, read as
/// the note reads it, where `reading` is that ([`held_to_keyed`]), and by
/// read-fonts', each kept glyph drawn as its source glyph
/// ([`subset_drawn_as_source`]) and a name-keyed subset's names and codes
/// ([`names_held_by_read_fonts`]). Gives the subset's bytes and glyphs.
fn round_trip(
    name: &str,
    data: &[u8],
    reading: Reading,
    asked: &[u16],
    keying: Keying<'_>,
    held: &mut Held,
) -> (Vec<u8>, Vec<u16>) {
    let mut budget = Budget::default();
    let mut faults = Vec::new();
    let set = FontSet::read(data, &mut budget, &mut faults).unwrap();
    let font = set.font_as(0, reading, &mut budget, &mut faults).unwrap();
    let (out, map) = subset_keyed(&font, asked, keying);
    if reading == Reading::Strict {
        assert_eq!(faults, [], "{name}");
        let unrecorded = held_to_keyed(&font, &faults, &out, &map, asked, true, keying);
        assert_eq!(unrecorded, 0, "{name}: every glyph recorded");
    }
    let theirs = CffFontRef::new_cff(data, 0, None).unwrap();
    let mut known = |gid| draw(&theirs, gid);
    subset_drawn_as_source(
        name,
        &font,
        asked,
        keying,
        &theirs,
        &mut known,
        &mut held.drawn,
    );
    if !font.is_cid() && matches!(keying, Keying::Source) {
        names_held_by_read_fonts(name, data, &out, &map);
        held.names += 1;
    }
    held.subsets += 1;
    (out, map)
}

/// A name-keyed glyph's name as read-fonts reads it: its charset's SID's
/// string.
fn their_name<'a>(font: &CffFontRef<'a>, gid: u16) -> Option<&'a [u8]> {
    let sid = font.charset()?.string_id(GlyphId::new(u32::from(gid)))?;
    font.string(sid)
}

/// The glyph read-fonts gives code `code` of a name-keyed font, `None`
/// for `.notdef`, which no code shows.
fn their_glyph(font: &CffFontRef<'_>, code: u8) -> Option<u16> {
    let gid = font.encoding()?.map(code)?.to_u32();
    u16::try_from(gid).ok().filter(|&gid| gid != 0)
}

/// Holds a name-keyed subset `out` of `data`, whose glyphs are `map`, to
/// its source as read-fonts reads both: each glyph's name its source
/// glyph's, and each code's glyph the source code's, where the subset kept
/// it, and none where it didn't.
fn names_held_by_read_fonts(name: &str, data: &[u8], out: &[u8], map: &[u16]) {
    let source = CffFontRef::new_cff(data, 0, None).unwrap();
    let subset = CffFontRef::new_cff(out, 0, None).unwrap();
    for (new, &gid) in (0..).zip(map) {
        let names = (their_name(&subset, new), their_name(&source, gid));
        assert_eq!(names.0, names.1, "{name}: glyph {gid}'s name");
        assert!(names.0.is_some(), "{name}: glyph {gid} named");
    }
    for code in 0..=u8::MAX {
        let kept = their_glyph(&source, code)
            .and_then(|gid| map.iter().position(|&g| g == gid))
            .map(|new| new as u16);
        assert_eq!(their_glyph(&subset, code), kept, "{name}: code {code}");
    }
}

/// The DICT operators read-fonts reads as offsets, which a subset writes
/// anew.
const THEIR_OFFSETS: [R; 7] = [
    R::Charset,
    R::Encoding,
    R::CharstringsOffset,
    R::PrivateDictRange,
    R::FdArrayOffset,
    R::FdSelectOffset,
    R::SubrsOffset,
];

/// An operand as read-fonts reads it: a SID's as the string it names, and
/// any other as its token, a real with its digits.
#[derive(Debug, PartialEq)]
enum Their {
    /// A SID's string; `None` where it names none.
    String(Option<Vec<u8>>),
    /// Another operand's token.
    Token(Token),
}

/// A DICT's entries as read-fonts reads them.
type Entries = Vec<(R, Vec<Their>)>;

/// The integer an operand token reads as, by read-fonts' own `Display`.
fn integer(token: &Token) -> i64 {
    match token {
        Token::Operand(number, None) => format!("{number}").parse().unwrap(),
        other => panic!("{other:?} isn't an integer"),
    }
}

/// The entries of `dict` in `cff`, read by read-fonts' tokenizer
/// (`dict::tokens`): each operator with its operands, a SID operand
/// (Tables 9 and 10's `SID`s) given as its string.
fn their_entries(cff: &Cff<'_>, dict: &[u8]) -> Entries {
    let mut entries = Vec::new();
    let mut operands = Vec::new();
    for token in read_fonts::ps::cff::dict::tokens(dict) {
        match token.unwrap() {
            Token::Operator(operator) => {
                let sids: &[usize] = match operator {
                    R::Version
                    | R::Notice
                    | R::Copyright
                    | R::FullName
                    | R::FamilyName
                    | R::Weight
                    | R::PostScript
                    | R::BaseFontName
                    | R::FontName => &[0],
                    R::Ros => &[0, 1],
                    _ => &[],
                };
                let values = (operands.drain(..).enumerate())
                    .map(|(i, token)| match sids.contains(&i) {
                        true => {
                            let sid = u16::try_from(integer(&token)).unwrap();
                            Their::String(cff.string(ps::Sid::new(sid)).map(<[u8]>::to_vec))
                        }
                        false => Their::Token(token),
                    })
                    .collect();
                entries.push((operator, values));
            }
            token @ Token::Operand(..) => operands.push(token),
            other => panic!("read-fonts reads no operator of {other:?}"),
        }
    }
    assert!(operands.is_empty(), "operands after the last operator");
    entries
}

/// A font's DICTs as read-fonts reads them: its Top DICT; its Private
/// DICT, a name-keyed font's; and a CIDFont's Font DICTs, each with its
/// Private DICT.
struct TheirDicts {
    /// The Top DICT.
    top: Entries,
    /// A name-keyed font's Private DICT.
    private: Option<Entries>,
    /// A CIDFont's Font DICTs and their Private DICTs.
    font_dicts: Vec<(Entries, Option<Entries>)>,
}

/// The operands of `operator` in `entries`, as integers.
fn integers(entries: &Entries, operator: R) -> Option<Vec<usize>> {
    let (_, operands) = entries.iter().find(|(o, _)| *o == operator)?;
    let integer = |their: &Their| match their {
        Their::Token(token) => usize::try_from(integer(token)).unwrap(),
        Their::String(_) => panic!("an offset that's a SID"),
    };
    Some(operands.iter().map(integer).collect())
}

/// `data`'s first font's DICTs, read by read-fonts.
fn their_dicts(data: &[u8]) -> TheirDicts {
    let cff = Cff::read(FontData::new(data)).unwrap();
    let top = their_entries(&cff, cff.top_dicts().get(0).unwrap());
    let private = |entries: &Entries| -> Option<Entries> {
        let range = integers(entries, R::PrivateDictRange)?;
        let [len, at] = range[..] else {
            panic!("Private's two operands");
        };
        Some(their_entries(&cff, &data[at..at + len]))
    };
    let font_dicts = match integers(&top, R::FdArrayOffset) {
        Some(at) => {
            let index = TheirIndex::new(&data[at[0]..], false).unwrap();
            (0..index.count() as usize)
                .map(|i| {
                    let fd = their_entries(&cff, index.get(i).unwrap());
                    let private = private(&fd);
                    (fd, private)
                })
                .collect()
        }
        None => Vec::new(),
    };
    TheirDicts {
        private: private(&top),
        top,
        font_dicts,
    }
}

/// Holds `entries` to `source`'s, but for each's operators `left` out:
/// each operator the source gives the subset gives, with the same
/// operands, and no other.
fn entries_held(source: &Entries, out: &Entries, left: &[R], what: &str) {
    let kept = |entries: &Entries| -> Vec<String> {
        let mut kept: Vec<String> = (entries.iter())
            .filter(|(operator, _)| !THEIR_OFFSETS.contains(operator) && !left.contains(operator))
            .map(|entry| format!("{entry:?}"))
            .collect();
        kept.sort_unstable();
        kept
    };
    assert_eq!(kept(out), kept(source), "{what}");
}

/// Holds subset `out` of `data`, whose glyphs are `map`, keyed as `keying`,
/// to its source as read-fonts reads both ([`their_dicts`]): its Top DICT
/// the source's but for the offsets and `top_left`, and keyed by CIDs its
/// `ROS` and `CIDCount`, which the crate's own check holds; each kept
/// glyph's Private DICT its source glyph's but `Subrs`; and each kept
/// glyph's Font DICT its source glyph's but `Private`, and keyed by CIDs
/// `UniqueID`, `XUID` and `UIDBase`, a name-keyed font's written with its
/// `Private` alone.
fn dicts_held_by_read_fonts(
    data: &[u8],
    out: &[u8],
    map: &[u16],
    keying: Keying<'_>,
    top_left: &[R],
) {
    let (source, subset) = (their_dicts(data), their_dicts(out));
    let (source_font, subset_font) = (
        CffFontRef::new_cff(data, 0, None).unwrap(),
        CffFontRef::new_cff(out, 0, None).unwrap(),
    );
    let by_cid = matches!(keying, Keying::Cid { .. });
    let added: &[R] = match by_cid {
        true => &[R::Ros, R::CidCount],
        false => &[],
    };
    let left = [top_left, added].concat();
    entries_held(&source.top, &subset.top, &left, "the Top DICT");
    let fd = |font: &CffFontRef<'_>, gid: u16| {
        let fd = font.subfont_index(GlyphId::new(u32::from(gid))).unwrap();
        usize::from(fd)
    };
    let uids: &[R] = match by_cid {
        true => &[R::UniqueId, R::Xuid, R::UidBase],
        false => &[],
    };
    for (new, &gid) in (0..).zip(map) {
        let (written, given) = (fd(&subset_font, new), fd(&source_font, gid));
        let what = format!("glyph {gid}");
        let source_private = match &source.private {
            Some(private) => private,
            None => source.font_dicts[given].1.as_ref().unwrap(),
        };
        let subset_private = match &subset.private {
            Some(private) => private,
            None => {
                let (dict, private) = &subset.font_dicts[written];
                match source.font_dicts.get(given) {
                    Some((source_dict, _)) => entries_held(source_dict, dict, uids, &what),
                    None => entries_held(&Vec::new(), dict, &[], &what),
                }
                private.as_ref().unwrap()
            }
        };
        entries_held(source_private, subset_private, &[], &what);
    }
}

/// Table 9's operators, as many as the note's table has, typed from it.
const TABLE_9: usize = 25;

/// Table 10's.
const TABLE_10: usize = 9;

/// Table 23's.
const TABLE_23: usize = 18;

/// The fonts the DICT round trip writes every DICT operator into: SIDs from
/// 391 their strings, in order.
const DICT_STRINGS: [&[u8]; 11] = [
    b"001.002",
    b"A notice",
    b"A copyright",
    b"Fixture Full",
    b"Fixture",
    b"/OrigFontType /Type1 def",
    b"Fixture-Base",
    b"Adobe",
    b"Japan1",
    b"Fixture-FD-One",
    b"Fixture-FD-Two",
];

/// Table 9's entries a name-keyed font's Top DICT and a CIDFont's both
/// write, each operand in a form of its own: Table 3's one-, two-, three-
/// and five-byte integers, a five-byte integer of a value a shorter form
/// holds, and Table 5's reals.
fn table_9() -> Vec<Vec<u8>> {
    let long = |n| Operand::Long(n);
    vec![
        entry(&[391], D::Version),
        entry_of(&[long(392)], D::Notice),
        entry(&[393], D::Copyright),
        entry(&[394], D::FullName),
        entry(&[395], D::FamilyName),
        entry(&[388], D::Weight),
        entry(&[1], D::IsFixedPitch),
        [real("-12.5"), op(D::ItalicAngle)].concat(),
        entry(&[-100], D::UnderlinePosition),
        entry_of(&[long(50)], D::UnderlineThickness),
        entry(&[0], D::PaintType),
        entry(&[2], D::CharstringType),
        [
            real("0.001"),
            int(0),
            int(0),
            real("0.001"),
            int(0),
            int(0),
            op(D::FontMatrix),
        ]
        .concat(),
        entry_of(&[long(4_000_000)], D::UniqueId),
        entry(&[-1131, -108, 1132, 32_767], D::FontBBox),
        entry(&[1131], D::StrokeWidth),
        entry_of(
            &[
                Operand::Int(1),
                Operand::Int(2000),
                long(100_000),
                Operand::Int(-107),
            ],
            D::Xuid,
        ),
        entry(&[396], D::PostScript),
        entry(&[397], D::BaseFontName),
        entry(&[10, -5, 1000], D::BaseFontBlend),
    ]
}

/// Table 23's entries, every one but `Subrs`, which the builder writes
/// before the local subroutines.
fn table_23() -> Vec<Vec<u8>> {
    let long = |n| Operand::Long(n);
    vec![
        entry(&[-15, 15, 500, 15], D::BlueValues),
        entry(&[-250, 10], D::OtherBlues),
        entry(&[-15, 15, 500, 15], D::FamilyBlues),
        entry(&[-250, 10], D::FamilyOtherBlues),
        [real("0.039625"), op(D::BlueScale)].concat(),
        entry(&[7], D::BlueShift),
        entry(&[1], D::BlueFuzz),
        entry(&[40], D::StdHw),
        entry_of(&[long(90)], D::StdVw),
        entry(&[40, 10, 1200], D::StemSnapH),
        entry(&[90, 5], D::StemSnapV),
        entry(&[1], D::ForceBold),
        entry(&[1], D::LanguageGroup),
        [real("0.06"), op(D::ExpansionFactor)].concat(),
        entry_of(&[long(123_456)], D::InitialRandomSeed),
        entry(&[500], D::DefaultWidthX),
        [real("-20.25"), op(D::NominalWidthX)].concat(),
    ]
}

/// The glyphs of the DICT fonts: `.notdef`, and two that call the local
/// subroutine, so that a subset keeps `Subrs`.
fn dict_glyphs() -> Vec<Vec<u8>> {
    let call = program(&[
        N(0),
        N(0),
        O(C::Rmoveto),
        N(-107),
        O(C::Callsubr),
        O(C::Endchar),
    ]);
    vec![program(&[O(C::Endchar)]), call.clone(), call]
}

/// The DICT fonts' local subroutine: a line.
fn dict_subrs() -> Vec<Vec<u8>> {
    vec![program(&[N(10), N(20), O(C::Rlineto), O(C::Return)])]
}

/// A name-keyed font of every Table 9 operator but `SyntheticBase`, its
/// `charset`, `Encoding`, `CharStrings` and `Private` written by the
/// builder, and a Private DICT of every Table 23 operator, `Subrs` among
/// them; with `SyntheticBase` first where `synthetic`.
fn dict_named(synthetic: bool) -> FontAt {
    let base = match synthetic {
        true => vec![entry(&[0], D::SyntheticBase)],
        false => Vec::new(),
    };
    let default = Built::default();
    Built {
        set: crate::fixture::Set {
            strings: DICT_STRINGS.iter().map(|s| s.to_vec()).collect(),
            ..default.set.clone()
        },
        top: [base, table_9()].concat(),
        charstrings: dict_glyphs(),
        private: table_23(),
        subrs: dict_subrs(),
        charset: Some(charset_0(&[34, 35])),
        encoding: Some(encoding_0(&[65, 66])),
        ..default
    }
    .build()
}

/// A CIDFont of every Table 10 operator, `ROS` first and `FontName` in
/// each Font DICT, its `FDArray`, `FDSelect`, `charset` and `CharStrings`
/// written by the builder; every Table 9 operator a CIDFont's Top DICT
/// has; and two Font DICTs, each with a Private DICT of every Table 23
/// operator and the local subroutine.
fn dict_cid() -> FontAt {
    let long = |n| Operand::Long(n);
    let top = vec![
        entry(&[398, 399, 7], D::Ros),
        [real("1.5"), op(D::CidFontVersion)].concat(),
        entry(&[2], D::CidFontRevision),
        entry(&[0], D::CidFontType),
        entry_of(&[long(20_000)], D::CidCount),
        entry_of(&[long(4_100_000)], D::UidBase),
    ];
    let font_dict = |name: i32| FontDict {
        entries: vec![entry(&[name], D::FontName)],
        ..FontDict::of(table_23(), dict_subrs())
    };
    let cid = Built::cid();
    Built {
        set: crate::fixture::Set {
            strings: DICT_STRINGS.iter().map(|s| s.to_vec()).collect(),
            ..cid.set.clone()
        },
        top: [top, table_9()].concat(),
        charstrings: [dict_glyphs(), dict_glyphs()].concat(),
        charset: Some(charset_0(&[1, 2, 3, 4, 5])),
        cid: Some(Cid {
            fd_array_entry: true,
            font_dicts: vec![font_dict(400), font_dict(401)],
            fd_select: Some(fd_select_3(&[(0, 0), (3, 1)], 6)),
        }),
        ..cid
    }
    .build()
}

/// The DICT fonts, each a name, its data, the reading it's subset by, and
/// the Top DICT entries the subset leaves out of it: the name-keyed one,
/// the CIDFont, and the name-keyed one made synthetic, read as PDFium reads
/// it.
fn dict_fonts() -> [(&'static str, Vec<u8>, Reading, &'static [D]); 3] {
    [
        ("dict-named", dict_named(false).data, Reading::Strict, &[]),
        ("dict-cid", dict_cid().data, Reading::Strict, &[]),
        (
            "dict-synthetic",
            dict_named(true).data,
            Reading::Pdfium,
            &[D::SyntheticBase],
        ),
    ]
}

/// Every DICT operator of Technical Note #5176's Tables 9, 10 and 23 (its
/// codes Appendix H's), written into a built font, subset, and read back:
/// a name-keyed font of every Table 9 operator and a Private DICT of every
/// Table 23 operator, a CIDFont of every Table 10 operator, and the
/// name-keyed font made synthetic, each subset to every glyph under its
/// own keying and keyed by its GIDs.
///
/// A kept entry keeps its operands as written, each integer in the form
/// it's in and each real with its digits (the crate's [`held_to_keyed`],
/// by the bytes, and read-fonts', by its tokens). What a subset writes
/// anew, it writes as its docs say, and the crate's check and read-fonts'
/// hold it to that: the offsets (`charset`, `Encoding`, `CharStrings`,
/// `Private`, `FDArray`, `FDSelect`, `Subrs`) to its own structures; a
/// SID's entry (Tables 9 and 10's `SID`s, `ROS`'s two) renumbered, the
/// same string; and keyed by CIDs, `ROS` the collection and `CIDCount` by
/// its rule. What it leaves out, it leaves out for a reason of its own,
/// listed in `LEFT` here.
#[test]
fn every_dict_operator_survives_a_subset() {
    /// The entries a subset leaves out, each with why.
    const LEFT: [(D, &str); 6] = [
        (
            D::SyntheticBase,
            "a synthetic font read by its own entries is written as the font they make",
        ),
        (
            D::UniqueId,
            "keyed by CIDs, the subset is a font of its own",
        ),
        (D::Xuid, "keyed by CIDs, the subset is a font of its own"),
        (D::UidBase, "keyed by CIDs, the subset is a font of its own"),
        (
            D::Encoding,
            "keyed by CIDs, the subset is a CIDFont, which has none",
        ),
        (
            D::Private,
            "keyed by CIDs, a name-keyed font's Private DICT is its one Font DICT's",
        ),
    ];
    let mut held = Held::default();
    let mut walked: BTreeSet<u16> = BTreeSet::new();
    for (name, data, reading, left) in dict_fonts() {
        let mut budget = Budget::default();
        let set = FontSet::read(&data, &mut budget, ()).unwrap();
        // Read as the note reads it, a synthetic font is refused.
        let strict = set.font(0, &mut budget, ());
        if reading == Reading::Pdfium {
            assert_eq!(strict.err(), Some(Error::Synthetic { base: Some(0) }));
        }
        let font = set.font_as(0, reading, &mut budget, ()).unwrap();
        let mut walk = |dict: &crate::dict::Dict<'_>| {
            walked.extend(dict.iter().map(|(operator, _)| operator.code()));
        };
        walk(font.top_dict());
        for fd in 0..font.fd_count() {
            if font.is_cid() {
                walk(font.font_dict(fd).unwrap());
            }
            walk(font.private(fd).unwrap().dict());
        }
        let all: Vec<u16> = (0..font.glyph_count() as u16).collect();
        for keying in [Keying::Source, BY_GID] {
            let what = format!("{name} {keying:?}");
            let (out, map) = round_trip(&what, &data, reading, &all, keying, &mut held);
            let mut top_left: Vec<R> = Vec::new();
            for (operator, _) in LEFT {
                let leaves = match operator {
                    D::SyntheticBase => left.contains(&operator),
                    _ => matches!(keying, Keying::Cid { .. }),
                };
                if leaves {
                    let (subset, _) = read(&out);
                    assert!(
                        subset.top_dict().get(operator).is_none(),
                        "{what}: {operator:?}"
                    );
                    top_left.push(match operator {
                        D::SyntheticBase => R::SyntheticBase,
                        D::UniqueId => R::UniqueId,
                        D::Xuid => R::Xuid,
                        D::UidBase => R::UidBase,
                        D::Encoding => R::Encoding,
                        _ => R::PrivateDictRange,
                    });
                }
            }
            dicts_held_by_read_fonts(&data, &out, &map, keying, &top_left);
            held.dicts += 1;
            // The synthetic font is written as the font its entries make:
            // the same bytes as the same font without `SyntheticBase`.
            if !left.is_empty() {
                let twin = dict_named(false).data;
                let (twin, _) = read(&twin);
                let (written, _) = subset_keyed(&twin, &all, keying);
                assert_eq!(out, written, "{what}");
            }
        }
    }
    // Every operator of the three tables walked, the notes' counts.
    let table = |table: Table| VARIANTS.iter().filter(move |o| o.table() == table);
    assert_eq!(table(Table::TopDict).count(), TABLE_9);
    assert_eq!(table(Table::CidFont).count(), TABLE_10);
    assert_eq!(table(Table::PrivateDict).count(), TABLE_23);
    let every: BTreeSet<u16> = VARIANTS.iter().map(|o| o.code()).collect();
    assert_eq!(walked, every, "every operator written");
    assert_eq!(walked.len(), TABLE_9 + TABLE_10 + TABLE_23);
    assert_eq!((held.subsets, held.dicts), (6, 6));
    std::println!("{held:?}");
}

/// Technical Note #5177 Appendix A's one-byte operators, counted from the
/// note: `escape` and `shortint` aside, which begin an operator and a
/// number.
const ONE_BYTE: usize = 23;

/// Its two-byte operators, and `dotsection`, 12 0, which its note 1 says
/// is deprecated.
const TWO_BYTE: usize = 24 + 1;

/// Where an operator's case is run: in the glyph's own program, or in a
/// local or a global subroutine the glyph calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Within {
    /// The glyph's own program.
    Glyph,
    /// Local subroutine.
    Local,
    /// Global subroutine.
    Global,
}

/// The three places a case is run.
const WITHIN: [Within; 3] = [Within::Glyph, Within::Local, Within::Global];

/// One operator's case: what a glyph runs before it; its own tokens, the
/// operator with its arguments, which a subroutine holds in its place;
/// and what the glyph runs after.
struct Case {
    /// The operator, or `Endchar` for the `seac`.
    operator: C,
    /// The tokens before.
    before: Vec<T>,
    /// Its own.
    own: Vec<T>,
    /// The tokens after.
    after: Vec<T>,
}

/// The width each case gives, an argument more of its first stack-clearing
/// operator.
const WIDTH: i32 = 50;

/// `numbers` as tokens.
fn numbers(numbers: &[i32]) -> Vec<T> {
    numbers.iter().map(|&n| N(n)).collect()
}

/// `operator`'s case: the operator given a count of arguments it takes, and
/// where it must come (a stem hint before the first moveto, a mask after
/// the stems, a path operator after a moveto), drawing a line where it
/// computes a number so that what it gives is drawn.
fn case(operator: C) -> Case {
    let moved = || vec![N(WIDTH), N(0), N(0), O(C::Rmoveto)];
    let line = || vec![N(10), N(10), O(C::Rlineto)];
    let end = || vec![O(C::Endchar)];
    let path = |own: Vec<T>| (moved(), own, end());
    let drawn = |own: Vec<T>| path([own, vec![N(5), O(C::Rlineto)]].concat());
    let pair = |own: Vec<T>| path([own, vec![O(C::Rlineto)]].concat());
    let with = |args: &[i32], operator| [numbers(args), vec![O(operator)]].concat();
    let (before, own, after) = match operator {
        C::Hstem | C::Vstem | C::Hstemhm | C::Vstemhm => (
            Vec::new(),
            with(&[WIDTH, 10, 20], operator),
            [numbers(&[0, 0]), vec![O(C::Rmoveto)], line(), end()].concat(),
        ),
        C::Vmoveto | C::Hmoveto => (
            Vec::new(),
            with(&[WIDTH, 30], operator),
            [line(), end()].concat(),
        ),
        C::Rmoveto => (
            Vec::new(),
            with(&[WIDTH, 30, -20], operator),
            [line(), end()].concat(),
        ),
        C::Hintmask | C::Cntrmask => (
            [
                with(&[WIDTH, 10, 20], C::Hstemhm),
                with(&[30, 40], C::Vstemhm),
            ]
            .concat(),
            vec![O(operator), Raw(vec![0xC0])],
            [
                with(&[0, 0], C::Rmoveto),
                line(),
                vec![O(operator), Raw(vec![0x40])],
                line(),
                end(),
            ]
            .concat(),
        ),
        C::Endchar => ([moved(), line()].concat(), end(), Vec::new()),
        C::Return => path(vec![O(C::Return)]),
        C::Callsubr | C::Callgsubr => path(vec![N(-107), O(operator)]),
        C::Rlineto => path(with(&[10, 20, 30, -5], operator)),
        C::Hlineto => path(with(&[10, 20, 30], operator)),
        C::Vlineto => path(with(&[10, 20, 30, 40], operator)),
        C::Rrcurveto => path(with(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], operator)),
        C::Rcurveline => path(with(&[1, 2, 3, 4, 5, 6, 7, 8], operator)),
        C::Rlinecurve => path(with(&[1, 2, 3, 4, 5, 6, 7, 8], operator)),
        C::Vvcurveto | C::Hhcurveto => path(with(&[5, 10, 20, 30, 40], operator)),
        C::Vhcurveto => path(with(&[10, 20, 30, 40, 50, 60, 70, 80], operator)),
        C::Hvcurveto => path(with(&[10, 20, 30, 40, 50, 60, 70, 80, 90], operator)),
        C::Hflex => path(with(&[10, 20, 30, 40, 50, 60, 70], operator)),
        C::Flex => path(with(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 50], operator)),
        C::Hflex1 => path(with(&[1, 2, 3, 4, 5, 6, 7, 8, 9], operator)),
        C::Flex1 => path(with(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11], operator)),
        C::Dotsection => path([vec![O(C::Dotsection)], line(), vec![O(C::Dotsection)]].concat()),
        C::And | C::Or | C::Eq | C::Add | C::Sub | C::Div | C::Mul => {
            drawn(with(&[10, 4], operator))
        }
        C::Not | C::Abs | C::Neg | C::Sqrt => drawn(with(&[16], operator)),
        C::Drop => pair(with(&[1, 2, 3], operator)),
        C::Dup => pair(with(&[4], operator)),
        C::Exch => pair(with(&[1, 2], operator)),
        C::Put => drawn([with(&[5, 0], C::Put), numbers(&[6])].concat()),
        C::Get => drawn([with(&[9, 3], C::Put), with(&[3], C::Get)].concat()),
        C::Ifelse => drawn(with(&[10, 20, 1, 2], operator)),
        C::Random => drawn(vec![O(operator)]),
        C::Index => drawn(with(&[3, 4, 0], operator)),
        C::Roll => drawn([numbers(&[1, 2, 3]), with(&[3, 1], operator)].concat()),
    };
    Case {
        operator,
        before,
        own,
        after,
    }
}

/// A `seac`, an `endchar` of four arguments and the width: `A` (code 65)
/// and `acute` (194) of the Standard Encoding, glyphs 1 and 2.
fn seac() -> Case {
    Case {
        operator: C::Endchar,
        before: Vec::new(),
        own: [numbers(&[WIDTH, 0, 0, 65, 194]), vec![O(C::Endchar)]].concat(),
        after: Vec::new(),
    }
}

/// Every operator's case, in Appendix A's order, then the `seac`.
fn cases() -> Vec<Case> {
    let mut cases: Vec<Case> = OPERATORS.iter().map(|&operator| case(operator)).collect();
    cases.push(seac());
    cases
}

/// The cases the crate refuses, each where it's run and the refusal
/// typed: `random`, whose number is the interpreter's own (§4.4), and a
/// `return` in a glyph's own program, which no call made.
const REFUSED: [(C, Within, Refusal); 4] = [
    (C::Return, Within::Glyph, Refusal::ReturnInGlyph),
    (C::Random, Within::Glyph, Refusal::Random),
    (C::Random, Within::Local, Refusal::Random),
    (C::Random, Within::Global, Refusal::Random),
];

/// The glyph of case `i` run `within`: `.notdef`, `A` and `acute` first.
fn case_gid(i: usize, within: Within) -> u16 {
    let at = WITHIN.iter().position(|&w| w == within).unwrap();
    u16::try_from(3 + 3 * i + at).unwrap()
}

/// The font of every case run in each place: its glyphs `.notdef`, `A`
/// and `acute`, then each case's three, named by SIDs from 200; its local
/// and global subroutines each a line first, then each case's own tokens,
/// with a `return` where they don't end so; its Private DICT the fixture's.
fn operator_font() -> FontAt {
    let cases = cases();
    let subroutine = |own: &[T]| {
        let ends = matches!(own.last(), Some(O(C::Return | C::Endchar)));
        let tail = if ends { Vec::new() } else { vec![O(C::Return)] };
        program(&[own, &tail].concat())
    };
    let line = program(&[N(7), N(9), O(C::Rlineto), O(C::Return)]);
    let mut local = vec![line.clone()];
    let mut global = vec![line];
    let mut glyphs = vec![
        program(&[O(C::Endchar)]),
        program(&[
            N(0),
            N(0),
            O(C::Rmoveto),
            N(100),
            N(200),
            O(C::Rlineto),
            O(C::Endchar),
        ]),
        program(&[
            N(30),
            N(250),
            O(C::Rmoveto),
            N(40),
            N(40),
            O(C::Rlineto),
            O(C::Endchar),
        ]),
    ];
    for (i, case) in cases.iter().enumerate() {
        local.push(subroutine(&case.own));
        global.push(subroutine(&case.own));
        let number = i32::try_from(i).unwrap() + 1 - 107;
        for within in WITHIN {
            let own = match within {
                Within::Glyph => case.own.clone(),
                Within::Local => vec![N(number), O(C::Callsubr)],
                Within::Global => vec![N(number), O(C::Callgsubr)],
            };
            glyphs.push(program(&[&case.before[..], &own, &case.after].concat()));
        }
    }
    let count = u16::try_from(glyphs.len()).unwrap();
    let sids: Vec<u16> = [34, 125].into_iter().chain(200..200 + count - 3).collect();
    Built {
        charset: Some(charset_0(&sids)),
        ..cs::font(glyphs, local, global)
    }
    .build()
}

/// Glyph `gid`'s outline, read by `reading`: its commands, its width, its
/// stems and the faults it was drawn with; or its error.
fn outline(data: &[u8], reading: Reading, gid: u16) -> Result<(Vec<Command>, String), Error> {
    let mut budget = Budget::default();
    let set = FontSet::read(data, &mut budget, ()).unwrap();
    let font = set.font_as(0, reading, &mut budget, ()).unwrap();
    let mut path = Outlined::default();
    let mut faults = Vec::new();
    let glyph = font.outline(gid, &mut path, &mut budget, &mut faults)?;
    let faults: Vec<_> = faults.into_iter().map(|(_, fault)| fault).collect();
    let told = format!("{:?} {} {faults:?}", glyph.width(), glyph.stems());
    Ok((path.0, told))
}

/// Each of Technical Note #5177 Appendix A's 48 operators (its 23 one-byte
/// operators, `escape` and `shortint` aside; its 24 two-byte ones; and
/// `dotsection`, deprecated), and a `seac`, run in a glyph's own program
/// and in a local and a global subroutine it calls, each glyph subset alone.
///
/// The subset is held to its source by the crate ([`held_to_keyed`]: the
/// same closure, analysis, width, stems and recording) and by read-fonts,
/// which draws each kept glyph as its source glyph; and its glyph draws the
/// same outline, width and stems as the source's under both readings, the
/// note's and PDFium's. A case the crate refuses is held to its refusal,
/// typed in [`REFUSED`], so "every" has no gap the test doesn't name.
#[test]
fn every_charstring_operator_survives_a_subset() {
    let built = operator_font();
    let data = &built.data;
    let (font, faults) = read(data);
    assert_eq!(faults, []);
    let cases = cases();
    let mut held = Held::default();
    let mut refused = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        for within in WITHIN {
            let gid = case_gid(i, within);
            let what = format!("{:?} in the {within:?}, glyph {gid}", case.operator);
            let mut budget = Budget::default();
            let mut out = Vec::new();
            match font.subset(&[gid], Keying::Source, &mut budget, (), &mut out) {
                Ok(subset) => subset.release(&mut budget),
                Err(Error::Charstring { why, .. }) => {
                    refused.push((case.operator, within, why));
                    continue;
                }
                Err(other) => panic!("{what}: {other}"),
            }
            let (out, map) = round_trip(
                &what,
                data,
                Reading::Strict,
                &[gid],
                Keying::Source,
                &mut held,
            );
            let new = map.iter().position(|&g| g == gid).unwrap() as u16;
            for reading in [Reading::Strict, Reading::Pdfium] {
                // Each case drawn with no fault, as the note has it.
                let source = outline(data, reading, gid);
                let (_, told) = source.as_ref().unwrap_or_else(|e| panic!("{what}: {e}"));
                assert!(told.ends_with(" []"), "{what} {reading:?}: {told}");
                assert_eq!(outline(&out, reading, new), source, "{what} {reading:?}");
            }
        }
    }
    assert_eq!(refused, REFUSED);
    // Every operator run, the note's counts.
    let one = OPERATORS.iter().filter(|o| !o.is_escaped()).count();
    assert_eq!((one, OPERATORS.len() - one), (ONE_BYTE, TWO_BYTE));
    let run: BTreeSet<String> = cases.iter().map(|c| format!("{:?}", c.operator)).collect();
    assert_eq!(run.len(), ONE_BYTE + TWO_BYTE);
    assert_eq!(held.subsets, 3 * cases.len() - REFUSED.len());
    std::println!("{held:?}");
}

/// The predefined charsets with the glyphs each names, `.notdef` among
/// them, as Technical Note #5176's Appendix C lists them.
const CHARSETS: [(PredefinedCharset, u16); 3] = [
    (PredefinedCharset::IsoAdobe, 229),
    (PredefinedCharset::Expert, 166),
    (PredefinedCharset::ExpertSubset, 87),
];

/// The predefined encodings with the codes each encodes, as Appendix B
/// lists them.
const ENCODINGS: [(PredefinedEncoding, usize); 2] = [
    (PredefinedEncoding::Standard, 149),
    (PredefinedEncoding::Expert, 165),
];

/// A glyph of a line its GID places, so that no two of a font draw alike.
fn placed(gid: u16) -> Vec<u8> {
    let (x, y) = (i32::from(gid % 200) - 100, i32::from(gid / 200) + 1);
    program(&[
        N(0),
        N(0),
        O(C::Rmoveto),
        N(x),
        N(y),
        O(C::Rlineto),
        O(C::Endchar),
    ])
}

/// A name-keyed font of every glyph predefined charset `charset` names,
/// by its ID; ISOAdobe's by default, with no `charset` operator.
fn charset_font(charset: PredefinedCharset, count: u16) -> FontAt {
    let default = Built::default();
    let entry = match charset {
        PredefinedCharset::IsoAdobe => Vec::new(),
        _ => vec![entry(&[i32::from(charset.id())], D::Charset)],
    };
    Built {
        top: [default.top.clone(), entry].concat(),
        charstrings: (0..count).map(placed).collect(),
        ..default
    }
    .build()
}

/// A name-keyed font of a glyph for each code predefined encoding
/// `encoding` encodes, named as it names the code, in the codes' order;
/// the encoding by its ID, the Standard Encoding's by default, with no
/// `Encoding` operator.
fn encoding_font(encoding: PredefinedEncoding) -> FontAt {
    let sids: Vec<u16> = (0..=u8::MAX)
        .map(|code| encoding.sid(code))
        .filter(|&sid| sid != Sid::NOTDEF)
        .map(Sid::get)
        .collect();
    let default = Built::default();
    let entry = match encoding {
        PredefinedEncoding::Standard => Vec::new(),
        _ => vec![entry(&[i32::from(encoding.id())], D::Encoding)],
    };
    let count = u16::try_from(sids.len()).unwrap() + 1;
    Built {
        top: [default.top.clone(), entry].concat(),
        charstrings: (0..count).map(placed).collect(),
        charset: Some(charset_0(&sids)),
        ..default
    }
    .build()
}

/// The predefined tables' fonts: a name, its data, and the table it's of.
fn predefined_fonts() -> Vec<(
    String,
    Vec<u8>,
    Result<PredefinedCharset, PredefinedEncoding>,
)> {
    let charsets = CHARSETS.iter().map(|&(charset, count)| {
        let name = format!("charset-{charset:?}");
        (name, charset_font(charset, count).data, Ok(charset))
    });
    let encodings = ENCODINGS.iter().map(|&(encoding, _)| {
        let name = format!("encoding-{encoding:?}");
        (name, encoding_font(encoding).data, Err(encoding))
    });
    charsets.chain(encodings).collect()
}

/// The name of the glyph a name-keyed font's encoding gives `code`.
fn code_name<'a>(font: &Font<'a>, code: u8) -> Option<&'a [u8]> {
    let gid = font.encoding()?.gid(code)?;
    font.glyph_name(gid)
}

/// Every glyph of each predefined charset (§13, Appendix C: ISOAdobe,
/// Expert and ExpertSubset) and every code of each predefined encoding
/// (§12, Appendix B: Standard and Expert), the counts typed from the note:
/// each glyph's name and each code's glyph read back the same, by the
/// crate and by read-fonts ([`names_held_by_read_fonts`]), from a subset
/// of all the glyphs, which keeps the table by its ID, and from a subset of
/// each glyph alone.
#[test]
fn every_predefined_glyph_and_code_survives_a_subset() {
    let mut held = Held::default();
    for (&(charset, count), (name, data, _)) in CHARSETS.iter().zip(predefined_fonts()) {
        assert_eq!(charset.glyph_count(), count, "{charset:?}");
        let all: Vec<u16> = (0..count).collect();
        let (out, _) = round_trip(
            &name,
            &data,
            Reading::Strict,
            &all,
            Keying::Source,
            &mut held,
        );
        let (subset, _) = read(&out);
        let format = subset.charset().format();
        assert_eq!(format, CharsetFormat::Predefined(charset), "{name}");
        let (font, _) = read(&data);
        for gid in 0..count {
            assert_eq!(font.charset().sid(gid), charset.sid(gid), "{name} {gid}");
            assert_eq!(subset.glyph_name(gid), font.glyph_name(gid), "{name} {gid}");
        }
        for gid in 1..count {
            let what = format!("{name} glyph {gid}");
            let (out, _) = round_trip(
                &what,
                &data,
                Reading::Strict,
                &[gid],
                Keying::Source,
                &mut held,
            );
            let (subset, _) = read(&out);
            assert_eq!(subset.glyph_name(1), font.glyph_name(gid), "{what}");
        }
    }
    let encodings = predefined_fonts().into_iter().skip(CHARSETS.len());
    for (&(encoding, codes), (name, data, _)) in ENCODINGS.iter().zip(encodings) {
        let (font, _) = read(&data);
        let count = font.glyph_count() as u16;
        assert_eq!(usize::from(count) - 1, codes, "{name}");
        let all: Vec<u16> = (0..count).collect();
        let (out, _) = round_trip(
            &name,
            &data,
            Reading::Strict,
            &all,
            Keying::Source,
            &mut held,
        );
        let (subset, _) = read(&out);
        let format = subset.encoding().unwrap().format();
        assert_eq!(format, EncodingFormat::Predefined(encoding), "{name}");
        let glyph = code_name;
        let mut encoded = 0;
        for code in 0..=u8::MAX {
            let name_of = glyph(&font, code);
            assert_eq!(glyph(&subset, code), name_of, "{name} code {code}");
            assert_eq!(name_of.is_some(), encoding.sid(code) != Sid::NOTDEF);
            encoded += usize::from(name_of.is_some());
        }
        assert_eq!(encoded, codes, "{name}");
        for gid in 1..count {
            let what = format!("{name} glyph {gid}");
            let (out, _) = round_trip(
                &what,
                &data,
                Reading::Strict,
                &[gid],
                Keying::Source,
                &mut held,
            );
            let (subset, _) = read(&out);
            for code in 0..=u8::MAX {
                let kept = font.encoding().unwrap().gid(code) == Some(gid);
                let expected = kept.then(|| font.glyph_name(gid)).flatten();
                assert_eq!(glyph(&subset, code), expected, "{what} code {code}");
            }
        }
    }
    let glyphs: usize = CHARSETS.iter().map(|&(_, n)| usize::from(n)).sum();
    let codes: usize = ENCODINGS.iter().map(|&(_, n)| n).sum();
    assert_eq!(
        held.subsets,
        CHARSETS.len() + glyphs - 3 + ENCODINGS.len() + codes
    );
    std::println!("{held:?}");
}

/// The counts of a Subr INDEX at each edge of §16's bias, its Tables 24
/// to 26: 1,239 and 1,240, where it goes from 107 to 1,131; 33,899 and
/// 33,900, where it goes to 32,768; and 65,535, the most an INDEX counts.
const EDGES: [(usize, i32); 5] = [
    (1_239, 107),
    (1_240, 1_131),
    (33_899, 1_131),
    (33_900, 32_768),
    (65_535, 32_768),
];

/// The most calls a glyph of the bias fonts makes, each of 4 bytes at the
/// most, so that its program is shorter than 65,535 bytes.
const CALLS: usize = 16_000;

/// The subroutines a bias font's last glyph calls, each beside an edge of
/// a bias's numbers, those below `count`.
fn edge_subrs(count: usize) -> Vec<usize> {
    let near = [
        0, 1, 106, 107, 108, 1_130, 1_131, 1_132, 1_238, 1_239, 1_240, 32_767, 32_768, 32_769,
        33_898, 33_899, 33_900, 65_534,
    ];
    near.into_iter().filter(|&i| i < count).collect()
}

/// A name-keyed font of `count` subroutines, its Global Subrs where
/// `global`, else its Local Subrs, each a line of its own, `(i / 256, i %
/// 256)`; glyphs that call them all, in runs of [`CALLS`], by the bias of
/// the count; and a last that calls those beside the edges
/// ([`edge_subrs`]).
fn bias_font(count: usize, bias: i32, global: bool) -> FontAt {
    let subrs: Vec<Vec<u8>> = (0..count)
        .map(|i| {
            let i = i32::try_from(i).unwrap();
            program(&[N(i / 256), N(i % 256), O(C::Rlineto), O(C::Return)])
        })
        .collect();
    let operator = if global { C::Callgsubr } else { C::Callsubr };
    let calls = |subrs: &[usize]| -> Vec<u8> {
        let calls = subrs
            .iter()
            .flat_map(|&i| [N(i32::try_from(i).unwrap() - bias), O(operator)]);
        let tokens: Vec<T> = [N(0), N(0), O(C::Rmoveto)]
            .into_iter()
            .chain(calls)
            .chain([O(C::Endchar)])
            .collect();
        program(&tokens)
    };
    let all: Vec<usize> = (0..count).collect();
    let mut glyphs = vec![program(&[O(C::Endchar)])];
    glyphs.extend(all.chunks(CALLS).map(calls));
    glyphs.push(calls(&edge_subrs(count)));
    let (local, global) = match global {
        true => (Vec::new(), subrs),
        false => (subrs, Vec::new()),
    };
    cs::font(glyphs, local, global).build()
}

/// The bias fonts: a name, its data, its count and bias, and whether its
/// subroutines are global.
fn bias_fonts() -> Vec<(String, Vec<u8>, usize, i32, bool)> {
    let mut fonts = Vec::new();
    for (count, bias) in EDGES {
        for global in [false, true] {
            let name = format!("bias-{count}-{}", if global { "global" } else { "local" });
            fonts.push((
                name,
                bias_font(count, bias, global).data,
                count,
                bias,
                global,
            ));
        }
    }
    fonts
}

/// A Subr INDEX at each edge of §16's bias (Tables 24-26), its count
/// 1,239 and 1,240, 33,899 and 33,900, and 65,535, local and global, its
/// bias the crate's and read-fonts' as the note gives it: subset to every
/// glyph, which keeps every subroutine, renumbered in the subset's own
/// order at the same count and bias; and to a glyph alone that calls those
/// beside each edge, renumbered to a few at a bias of 107. Each subset's
/// renumbered calls reach the same subroutine: read-fonts draws each glyph
/// as its source glyph, each subroutine a line of its own, and the crate
/// records the same calls.
#[test]
fn each_subr_count_at_its_bias_edge() {
    let mut held = Held::default();
    for (name, data, count, bias, global) in bias_fonts() {
        let biases = |data: &[u8]| {
            let (font, _) = read(data);
            let subrs = match global {
                true => font.global_subrs(),
                false => font.private(0).unwrap().local_subrs().unwrap(),
            };
            let theirs = CffFontRef::new_cff(data, 0, None).unwrap();
            let their_bias = match global {
                true => theirs.global_subrs().subr_bias(),
                false => {
                    let subfont = theirs.subfont(0, &[]).unwrap();
                    let at = subfont.subrs_offset() as usize;
                    TheirIndex::new(&data[at..], false).unwrap().subr_bias()
                }
            };
            (subrs.index().len(), i32::from(subrs.bias()), their_bias)
        };
        assert_eq!(biases(&data), (count, bias, bias), "{name}");
        let (font, _) = read(&data);
        let glyphs = font.glyph_count() as u16;
        let all: Vec<u16> = (0..glyphs).collect();
        let (out, _) = round_trip(
            &name,
            &data,
            Reading::Strict,
            &all,
            Keying::Source,
            &mut held,
        );
        assert_eq!(
            biases(&out),
            (count, bias, bias),
            "{name}: every subroutine kept"
        );
        let edges = edge_subrs(count).len();
        let what = format!("{name}'s edges");
        let (out, _) = round_trip(
            &what,
            &data,
            Reading::Strict,
            &[glyphs - 1],
            Keying::Source,
            &mut held,
        );
        assert_eq!(biases(&out), (edges, 107, 107), "{what}");
    }
    assert_eq!(held.subsets, 2 * 2 * EDGES.len());
    std::println!("{held:?}");
}

/// Writes every subset the round trips make, each beside its source and its
/// glyph table, to the folder `CFF_FONT_SUBSETS` names, and a manifest of
/// them, a line each, in the form `subset::tests::the_subsets_are_written`
/// writes: for a judge outside the crate to read back. A DICT font's
/// subset keyed by its GIDs names its partner, the subset of the same
/// glyphs under its own keying; and the synthetic font's table names the
/// entry the subset leaves out, `"left"`.
#[test]
#[ignore = "writes the round trips' subsets to the folder CFF_FONT_SUBSETS names"]
fn the_round_trips_subsets_are_written() {
    use std::io::Write;
    let folder = std::env::var_os("CFF_FONT_SUBSETS")
        .expect("CFF_FONT_SUBSETS names a folder to write the subsets to");
    let folder = std::path::Path::new(&folder);
    assert!(folder.is_absolute(), "CFF_FONT_SUBSETS is an absolute path");
    std::fs::create_dir_all(folder).unwrap();
    let mut manifest = std::fs::File::create(folder.join("manifest.tsv")).unwrap();
    let numbers = |list: &[u16]| -> String {
        let list: Vec<String> = list.iter().map(|n| format!("{n}")).collect();
        list.join(", ")
    };
    let mut written = 0;
    let mut write = |name: &str,
                     data: &[u8],
                     reading: Reading,
                     sets: Vec<(String, Vec<u16>)>,
                     by_gid: bool,
                     left: &str| {
        let source = folder.join(format!("{name}.source.cff"));
        std::fs::write(&source, data).unwrap();
        let mut budget = Budget::default();
        let set = FontSet::read(data, &mut budget, ()).unwrap();
        let font = set.font_as(0, reading, &mut budget, ()).unwrap();
        for (label, asked) in sets {
            let mut keyings = vec![("source", Keying::Source)];
            if by_gid {
                keyings.push(("gid", BY_GID));
            }
            let mut partner: Option<(std::path::PathBuf, std::path::PathBuf)> = None;
            for (keyed, keying) in keyings {
                let (out, map) = subset_keyed(&font, &asked, keying);
                let stem = format!("{name}.{label}.{keyed}");
                let at = (
                    folder.join(format!("{stem}.cff")),
                    folder.join(format!("{stem}.json")),
                );
                std::fs::write(&at.0, &out).unwrap();
                let json = match keying {
                    Keying::Source => {
                        format!("{{\"glyphs\": [{}], \"left\": [{left}]}}\n", numbers(&map))
                    }
                    Keying::Cid { .. } => format!(
                        "{{\"glyphs\": [{0}], \"cids\": [{0}], \"collection\": [\"Adobe\", \"Identity\", 0], \"keying\": \"gid\", \"left\": [{left}]}}\n",
                        numbers(&map)
                    ),
                };
                std::fs::write(&at.1, json).unwrap();
                let paths = [&source, &at.0, &at.1].map(|path| format!("{}", path.display()));
                let line = match &partner {
                    None => format!("{}\t{keyed}\t{stem}\n", paths.join("\t")),
                    Some((cff, json)) => format!(
                        "{}\t{keyed}\t{stem}\t{}\t{}\n",
                        paths.join("\t"),
                        cff.display(),
                        json.display()
                    ),
                };
                manifest.write_all(line.as_bytes()).unwrap();
                written += 1;
                partner.get_or_insert(at);
            }
        }
    };
    for (name, data, reading, left) in dict_fonts() {
        let mut budget = Budget::default();
        let set = FontSet::read(&data, &mut budget, ()).unwrap();
        let count = set
            .font_as(0, reading, &mut budget, ())
            .unwrap()
            .glyph_count();
        let all = vec![(String::from("all"), (0..count as u16).collect())];
        let left = left
            .iter()
            .map(|o| format!("\"{}\"", o.name()))
            .collect::<Vec<_>>()
            .join(", ");
        write(name, &data, reading, all, true, &left);
    }
    let cases = cases();
    let built = operator_font();
    let mut sets = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        for within in WITHIN {
            let gid = case_gid(i, within);
            let refused = REFUSED
                .iter()
                .any(|&(o, w, _)| o == case.operator && w == within);
            if !refused {
                let label = format!("{:?}-{i}-{within:?}", case.operator);
                sets.push((label, vec![gid]));
            }
        }
    }
    write("operators", &built.data, Reading::Strict, sets, false, "");
    for (name, data, _) in predefined_fonts() {
        let (font, _) = read(&data);
        let count = font.glyph_count() as u16;
        let mut sets = vec![(String::from("all"), (0..count).collect())];
        sets.extend((1..count).map(|gid| (format!("glyph-{gid}"), vec![gid])));
        write(&name, &data, Reading::Strict, sets, false, "");
    }
    for (name, data, ..) in bias_fonts() {
        let (font, _) = read(&data);
        let count = font.glyph_count() as u16;
        let sets = vec![
            (String::from("all"), (0..count).collect()),
            (String::from("edges"), vec![count - 1]),
        ];
        write(&name, &data, Reading::Strict, sets, false, "");
    }
    std::println!("{written} subsets written to {}", folder.display());
}
