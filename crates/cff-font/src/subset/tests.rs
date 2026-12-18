//! The subset's tests: hand-typed bytes, fixtures of each keying subset to
//! one glyph, a few, half and all and read back equal, each cap reached at
//! its edge, and the layout against a brute-force search.

use core::mem::{Discriminant, discriminant};
use std::collections::BTreeMap;
use std::format;
use std::string::String;
use std::vec;
use std::vec::Vec;

use super::*;
use crate::charstring::Glyph;
use crate::charstring::{Heard, Operator as C, Recording};
use crate::dict::{Number, Operator as D};
use crate::fault::Place;
use crate::fixture::charstring::{T, program};
use crate::fixture::{
    Cid, Font as Built, FontAt, FontDict, Operand as Op, Set, charset_0, charset_2, encoding_0,
    encoding_1, entry, entry_of, fd_select_3, supplemented,
};
use crate::limits::{Caps, Limits};
use crate::{CharsetFormat, Error, FontSet, Index, Private};

use T::{N, Op as O, Raw};

/// The README's `Tiny`: `.notdef`, `A` and `B`, each an `endchar`.
const TINY: &[u8] = &[
    1, 0, 4, 1, // header
    0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', // Name INDEX
    0, 1, 1, 1, 8, // Top DICT INDEX, 7 bytes:
    168, 15, // charset at 29
    173, 17, // CharStrings at 34
    142, 183, 18, // Private 3 bytes at 44
    0, 0, // String INDEX empty
    0, 0, // Global Subr INDEX empty
    0, 0, 34, 0, 35, // charset format 0: SIDs 34, 35
    0, 3, 1, 1, 2, 3, 4, 14, 14, 14, // CharStrings INDEX
    248, 136, 20, // Private: defaultWidthX 500
];

/// Reads `data`'s first font under the default limits, with its set's and
/// its own faults.
pub(crate) fn read(data: &[u8]) -> (Font<'_>, Vec<(Place, Fault)>) {
    read_with(data, Caps::DEFAULT, &mut Budget::default())
}

/// Reads `data`'s first font under `caps` on `budget`, with its faults.
fn read_with<'a>(
    data: &'a [u8],
    caps: Caps,
    budget: &mut Budget,
) -> (Font<'a>, Vec<(Place, Fault)>) {
    let mut faults = Vec::new();
    let set = FontSet::read_with(data, caps, budget, &mut faults).unwrap();
    let font = set.font(0, budget, &mut faults).unwrap();
    (font, faults)
}

/// `font`'s subset of `glyphs` under the default limits: its bytes and its
/// glyphs' source GIDs. The call holds no memory after but the subset's
/// table, which is released.
fn subset_of(font: &Font<'_>, glyphs: &[u16]) -> (Vec<u8>, Vec<u16>) {
    subset_keyed(font, glyphs, Keying::Source)
}

/// [`subset_of`], keyed as `keying` says.
pub(crate) fn subset_keyed(
    font: &Font<'_>,
    glyphs: &[u16],
    keying: Keying<'_>,
) -> (Vec<u8>, Vec<u16>) {
    let mut budget = Budget::default();
    let mut out = Vec::new();
    let subset = font.subset(glyphs, keying, &mut budget, (), &mut out);
    let subset = subset.unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(budget.working_used(), subset.held());
    assert_eq!(subset.held(), 2 * subset.glyph_count());
    let map = subset.glyphs().to_vec();
    subset.release(&mut budget);
    assert_eq!(budget.working_used(), 0);
    (out, map)
}

/// The variants of `faults`.
fn variants(faults: &[(Place, Fault)]) -> Vec<Discriminant<Fault>> {
    faults
        .iter()
        .map(|(_, fault)| discriminant(fault))
        .collect()
}

/// A DICT's kept entries' bytes, by operator.
fn spans<'a>(dict: &Dict<'a>) -> BTreeMap<u16, &'a [u8]> {
    (dict.spans())
        .map(|(operator, span)| (operator.code(), span))
        .collect()
}

/// The offsets a subset writes for its own structures.
const OFFSETS: [D; 7] = [
    D::Charset,
    D::Encoding,
    D::CharStrings,
    D::Private,
    D::FdArray,
    D::FdSelect,
    D::Subrs,
];

/// The string `number`, a SID, names in `font`, where it's one a subset
/// writes.
fn string<'a>(font: &Font<'a>, number: Number) -> Option<&'a [u8]> {
    let sid = Sid::new(u16::try_from(number.integer()?).ok()?);
    font.string(sid).filter(|_| sid <= Sid::MAX)
}

/// Holds `out`'s DICT to `source`'s: each entry of the source's but those
/// `left` and the offsets, its operands equal, a SID's string the same and
/// any other entry's bytes the same; and no entry of the output's that the
/// source hasn't, but its offsets. `ROS` is the source's, its strings and
/// its supplement's token.
fn dict_held(source: (&Font<'_>, &Dict<'_>), out: (&Font<'_>, &Dict<'_>), left: &[D], what: &str) {
    dict_held_but(source, out, left, &[], what);
}

/// [`dict_held`], but for the entries `skip`, which the caller holds and
/// the output may write where the source doesn't.
pub(crate) fn dict_held_but(
    source: (&Font<'_>, &Dict<'_>),
    out: (&Font<'_>, &Dict<'_>),
    left: &[D],
    skip: &[D],
    what: &str,
) {
    let ((sfont, sdict), (ofont, odict)) = (source, out);
    let (sspans, ospans) = (spans(sdict), spans(odict));
    for (operator, operands) in sdict.iter() {
        if skip.contains(&operator) {
            continue;
        }
        if left.contains(&operator) {
            assert!(
                odict.get(operator).is_none(),
                "{what}: {operator:?} not left"
            );
            continue;
        }
        if OFFSETS.contains(&operator) {
            continue;
        }
        match operator.operands() {
            Operands::Sid => {
                let given = string(sfont, operands[0]);
                let written = odict.get(operator).map(|o| string(ofont, o[0]).unwrap());
                assert_eq!(written, given, "{what}: {operator:?}");
            }
            Operands::SidSidNumber => {
                let o = odict.get(operator).unwrap();
                if string(sfont, operands[0]).is_some() && string(sfont, operands[1]).is_some() {
                    assert_eq!(string(ofont, o[0]), string(sfont, operands[0]), "{what}");
                    assert_eq!(string(ofont, o[1]), string(sfont, operands[1]), "{what}");
                    let supplement = sdict.tokens(operator).nth(2);
                    assert_eq!(odict.tokens(operator).nth(2), supplement, "{what}");
                    assert_eq!(o[2], operands[2], "{what}");
                }
            }
            _ => {
                assert_eq!(odict.get(operator), Some(operands), "{what}: {operator:?}");
                let code = operator.code();
                let bytes = (ospans.get(&code), sspans.get(&code));
                assert_eq!(bytes.0, bytes.1, "{what}: {operator:?}'s bytes");
            }
        }
    }
    for (operator, _) in odict.iter() {
        let own = OFFSETS.contains(&operator) || operator == D::Ros || skip.contains(&operator);
        assert!(
            own || sdict.get(operator).is_some(),
            "{what}: {operator:?} added"
        );
    }
}

/// Glyph `gid`'s recording, run with no summary on a budget of its own:
/// `None` where it spends it.
fn recording(font: &Font<'_>, gid: u16) -> Option<Vec<Heard>> {
    let mut recording = Recording::default();
    let mut budget = Budget::default();
    let run = font.analyse(gid, &mut recording, &mut budget, &mut ());
    match run {
        Ok(_) => Some(recording.heard),
        Err(Error::Exhausted(_)) => None,
        Err(error) => panic!("glyph {gid}: {error}"),
    }
}

/// The Font DICT glyph `gid` of `font` takes.
fn font_dict<'f, 'a>(font: &'f Font<'a>, gid: u16) -> &'f Dict<'a> {
    font.font_dict(usize::from(font.fd_index(gid).unwrap()))
        .unwrap()
}

/// A Private DICT's Local Subr INDEX's count, 0 where it has none.
fn local_count(private: &Private<'_>) -> usize {
    private.local_subrs().map_or(0, |subrs| subrs.index().len())
}

/// Holds a subset's Subr INDEX of `written` subroutines to the closure's
/// `kept` of its source's `source`: exactly the closure's, or, where the
/// closure has a shared global subroutine (`frozen`), the source's own
/// count, each subroutine the closure doesn't keep a lone `return`.
fn subrs_held(written: Option<Index<'_>>, kept: &[u16], source: usize, frozen: bool, what: &str) {
    let count = written.map_or(0, |index| index.len());
    if count == kept.len() {
        return;
    }
    assert!(
        frozen,
        "{what}: {count} subroutines, the closure's {}",
        kept.len()
    );
    assert_eq!(count, source, "{what}: frozen, the source's count");
    let index = written.unwrap();
    for i in 0..count {
        if !kept.contains(&(i as u16)) {
            assert_eq!(index.get(i), Some(&[11][..]), "{what}: {i} a lone return");
        }
    }
}

/// What a glyph's analysis tells, its GID aside, its components as GIDs
/// of the subset of `map`.
fn told(glyph: &Glyph, map: &[u16]) -> impl PartialEq + core::fmt::Debug {
    let new = |gid: u16| map.iter().position(|&g| g == gid);
    let components = glyph
        .components()
        .map(|c| (new(c.base), new(c.accent), c.adx, c.ady));
    (glyph.stems(), glyph.width(), components)
}

/// Subsets `source`'s font to `asked` and holds the subset to it, read
/// back ([`held_to`]); a fixture's every glyph's recording compared.
/// Gives the subset's bytes and glyphs.
fn held_to_source(source: &[u8], asked: &[u16], clean: bool) -> (Vec<u8>, Vec<u16>) {
    let (font, source_faults) = read(source);
    let (out, map) = subset_of(&font, asked);
    let unrecorded = held_to(&font, &source_faults, &out, &map, asked, clean);
    assert_eq!(unrecorded, 0, "every fixture glyph's recording is compared");
    (out, map)
}

/// Holds `out`, `font`'s subset of `asked` whose glyphs are `map`, to
/// `font`, read with `source_faults`: its glyphs the closure of `asked` and
/// `.notdef` in source order; its faults of the variants the source's read
/// gave; its name and kind; its Top DICT, each glyph's Font DICT and
/// Private DICT and its Local Subrs the source glyph's; each glyph's name
/// or CID; a name-keyed font's encoding by the promise (each code the
/// subset gives a glyph the source gives it, and for a `clean` source each
/// code the source gives a glyph kept, the subset gives it); and each
/// glyph's analysis and recording the source glyph's, its components
/// mapped. Says how many glyphs' recordings spent their budget, compared
/// no further.
pub(crate) fn held_to(
    font: &Font<'_>,
    source_faults: &[(Place, Fault)],
    out: &[u8],
    map: &[u16],
    asked: &[u16],
    clean: bool,
) -> usize {
    held_to_keyed(font, source_faults, out, map, asked, clean, Keying::Source)
}

/// [`held_to`], of a subset keyed as `keying` says: keyed by CIDs
/// ([`Keying::Cid`]), the subset is a CIDFont of the glyphs in the order of
/// their CIDs, each glyph's CID the caller's, found by its charset's
/// `cid_to_gid`, its `ROS` the caller's collection and its `CIDCount` by
/// its rule; its Top DICT the source's but for those, a name-keyed font's
/// `Encoding` and `Private`, and `UniqueID`, `XUID` and `UIDBase`; a
/// CIDFont's Font DICTs the source's but for those three, and a name-keyed
/// font's one Font DICT its `Private` alone; and no encoding.
pub(crate) fn held_to_keyed(
    font: &Font<'_>,
    source_faults: &[(Place, Fault)],
    out: &[u8],
    map: &[u16],
    asked: &[u16],
    clean: bool,
    keying: Keying<'_>,
) -> usize {
    let mut budget = Budget::default();
    let closure = font.closure(&[&[0], asked].concat(), &mut budget, ());
    let closure = closure.unwrap();
    let by_cid = match keying {
        Keying::Source => None,
        Keying::Cid { cids, collection } => Some((cids, collection)),
    };
    let mut order: Vec<u16> = closure.glyphs().collect();
    if let Some((cids, _)) = by_cid {
        order.sort_by_key(|&gid| cids.cid(gid));
    }
    assert_eq!(map, order, "the closure, in order");
    let frozen = closure.shared_global_subrs().next().is_some();
    let kept_global: Vec<u16> = closure.global_subrs().collect();
    let kept_local = |fd: usize| -> Vec<u16> { closure.local_subrs(fd).collect() };

    let (subset, out_faults) = read(out);
    let known = variants(source_faults);
    for (place, fault) in &out_faults {
        let known = known.contains(&discriminant(fault));
        assert!(known, "{fault:?} at {place}, not the source's");
    }
    assert_eq!(subset.glyph_count(), map.len());
    assert_eq!(subset.name(), font.name());
    assert_eq!(subset.is_cid(), font.is_cid() || by_cid.is_some());
    assert_eq!(subset.charstring_type(), 2);
    let cid = font.is_cid();
    let top_left: &[D] = match (cid, by_cid) {
        (true, None) => &[D::Private],
        (false, None) => &[],
        (_, Some(_)) => &[D::Private, D::Encoding, D::UniqueId, D::Xuid, D::UidBase],
    };
    let tops = ((font, font.top_dict()), (&subset, subset.top_dict()));
    let skip: &[D] = match by_cid {
        Some(_) => &[D::Ros, D::CidCount],
        None => &[],
    };
    dict_held_but(tops.0, tops.1, top_left, skip, "Top DICT");
    if let Some((cids, collection)) = by_cid {
        cid::cids_held(font, &subset, map, cids, collection);
    } else if cid {
        let ros = subset.ros().unwrap();
        let source = font.ros().map(|ros| (ros.registry, ros.ordering));
        let (registry, ordering) = match source {
            Some((r, o)) if font.string(r).is_some() && font.string(o).is_some() => {
                (font.string(r), font.string(o))
            }
            _ => (Some(b"Adobe".as_slice()), Some(b"Identity".as_slice())),
        };
        assert_eq!(subset.string(ros.registry), registry);
        assert_eq!(subset.string(ros.ordering), ordering);
    }

    let mut unrecorded = 0;
    for (new, &gid) in (0..).zip(map) {
        // Its name: under a keying by CIDs, [`cid::cids_held`]'s.
        match (cid, by_cid) {
            (_, Some(_)) => {}
            (true, None) => {
                let cids = (font.charset().cid(gid), subset.charset().cid(new));
                assert_eq!(cids.1, cids.0, "glyph {gid}'s CID");
            }
            (false, None) => {
                let names = (font.glyph_name(gid), subset.glyph_name(new));
                assert_eq!(names.1, names.0, "glyph {gid}'s name");
            }
        }
        // Its Font DICT and Private DICT, and its Local Subrs, whole.
        if cid {
            let (sfd, ofd) = (font_dict(font, gid), font_dict(&subset, new));
            let left: &[D] = &[
                D::Charset,
                D::Encoding,
                D::CharStrings,
                D::FdArray,
                D::FdSelect,
                D::Ros,
            ];
            let uids: &[D] = match by_cid {
                Some(_) => &[D::UniqueId, D::Xuid, D::UidBase],
                None => &[],
            };
            let left = [left, uids].concat();
            dict_held((font, sfd), (&subset, ofd), &left, "Font DICT");
        } else if by_cid.is_some() {
            // The one Font DICT a name-keyed font is written with: its
            // Private DICT, one of no bytes where the font has none.
            let ofd = font_dict(&subset, new);
            let operators: Vec<D> = ofd.iter().map(|(operator, _)| operator).collect();
            assert_eq!(operators, [D::Private], "its Font DICT");
            assert_eq!(subset.fd_count(), 1);
            if font.top_dict().get(D::Private).is_none() {
                assert_eq!(
                    ofd.get(D::Private).map(|operands| operands[0]),
                    Some(Number::Integer(0))
                );
            }
        }
        let (sp, op) = (
            font.private_for(gid).unwrap(),
            subset.private_for(new).unwrap(),
        );
        dict_held((font, sp.dict()), (&subset, op.dict()), &[], "Private DICT");
        let fd = usize::from(font.fd_index(gid).unwrap_or(0));
        let written = op.local_subrs().map(|subrs| *subrs.index());
        let what = format!("glyph {gid}'s Local Subrs");
        subrs_held(written, &kept_local(fd), local_count(sp), frozen, &what);
        // Its analysis, its components mapped, and its recording.
        let source = font.glyph(gid, &mut budget, ()).unwrap();
        let written = subset.glyph(new, &mut budget, ()).unwrap();
        assert_eq!(written.gid(), new);
        assert_eq!(
            told(&written, &(0..map.len() as u16).collect::<Vec<_>>()),
            told(&source, map)
        );
        match (recording(font, gid), recording(&subset, new)) {
            (Some(source), Some(written)) => assert_eq!(source, written, "glyph {gid}"),
            (None, None) => unrecorded += 1,
            _ => panic!("glyph {gid} recorded in one alone"),
        }
    }
    let written = Some(*subset.global_subrs().index());
    let source = font.global_subrs().index().len();
    subrs_held(written, &kept_global, source, false, "the Global Subrs");
    closure.release(&mut budget);
    // The subset's own closure of all its glyphs keeps every subroutine it
    // has, but a frozen INDEX's lone `return`s.
    let all: Vec<u16> = (0..map.len() as u16).collect();
    let own = subset.closure(&all, &mut budget, ()).unwrap();
    let count = subset.global_subrs().index().len();
    assert_eq!(
        own.global_subrs().count(),
        count,
        "the subset's globals all called"
    );
    if !frozen {
        for fd in 0..subset.fd_count() {
            let count = subset.private(fd).map_or(0, local_count);
            assert_eq!(
                own.local_subrs(fd).count(),
                count,
                "the subset's locals all called"
            );
        }
    }
    own.release(&mut budget);

    if by_cid.is_some() {
        assert!(subset.encoding().is_none(), "a CIDFont's, with no encoding");
    }
    if let (Some(source), Some(written)) = (font.encoding(), subset.encoding()) {
        for code in 0..=u8::MAX {
            if let Some(new) = written.gid(code) {
                let gid = map[usize::from(new)];
                assert_eq!(source.gid(code), Some(gid), "code {code}");
            }
            let kept = source
                .gid(code)
                .and_then(|gid| map.binary_search(&gid).ok());
            if clean && let Some(new) = kept {
                assert_eq!(written.gid(code), Some(new as u16), "code {code}");
            }
        }
    }
    unrecorded
}

/// The SIDs of the standard strings the fixtures name glyphs by.
const SPACE: u16 = 1;
const A: u16 = 34;
const B: u16 = 35;
const CEE: u16 = 36;
const ACUTE: u16 = 125;
const AACUTE: u16 = 171;

/// A name-keyed font of nine glyphs and their programs, which call local
/// and global subroutines (a global one calling a local one), declare stems
/// and a mask, and one of which is a `seac` of `A` and `acute`: by a charset
/// of format 0, names standard and its own (SIDs 394 and 395, with 396 a
/// string no glyph names); and an encoding of format 0 of five codes, with
/// two supplements, one a second code of `A`'s and one `C`'s only.
pub(crate) fn named() -> FontAt {
    named_font().build()
}

/// [`named`], not yet laid down.
fn named_font() -> Built {
    let local = vec![
        program(&[N(10), N(20), O(C::Rlineto), O(C::Return)]),
        program(&[N(-5), N(5), O(C::Rlineto), O(C::Return)]),
    ];
    let global = vec![
        program(&[N(30), N(0), O(C::Rlineto), O(C::Return)]),
        program(&[N(-106), O(C::Callsubr), O(C::Return)]),
    ];
    let glyphs = vec![
        program(&[O(C::Endchar)]),
        // A
        program(&[
            N(50),
            N(10),
            O(C::Hstem),
            N(100),
            N(200),
            O(C::Rmoveto),
            N(-107),
            O(C::Callsubr),
            O(C::Endchar),
        ]),
        // B
        program(&[
            N(0),
            N(20),
            N(50),
            N(30),
            O(C::Hstemhm),
            O(C::Hintmask),
            Raw(vec![0xC0]),
            N(10),
            N(10),
            O(C::Rmoveto),
            N(-107),
            O(C::Callgsubr),
            O(C::Endchar),
        ]),
        // alpha
        program(&[
            N(5),
            N(5),
            O(C::Rmoveto),
            N(-106),
            O(C::Callgsubr),
            O(C::Endchar),
        ]),
        // space
        program(&[N(250), O(C::Endchar)]),
        // beta
        program(&[
            N(1),
            N(2),
            O(C::Rmoveto),
            N(-106),
            O(C::Callsubr),
            N(-107),
            O(C::Callsubr),
            O(C::Endchar),
        ]),
        // Aacute, a seac of A (code 65) and acute (code 194)
        program(&[N(0), N(0), N(65), N(194), O(C::Endchar)]),
        // acute
        program(&[
            N(0),
            N(300),
            O(C::Rmoveto),
            N(20),
            N(20),
            O(C::Rlineto),
            O(C::Endchar),
        ]),
        // C
        program(&[N(300), N(0), N(0), O(C::Rmoveto), O(C::Endchar)]),
    ];
    let base = crate::fixture::charstring::font(glyphs, local, global);
    let mut strings = base.set.strings.clone();
    strings.extend([b"alpha".to_vec(), b"beta".to_vec(), b"unused".to_vec()]);
    Built {
        set: Set {
            strings,
            ..base.set.clone()
        },
        charset: Some(charset_0(&[A, B, 394, SPACE, 395, AACUTE, ACUTE, CEE])),
        encoding: Some(supplemented(
            &encoding_0(&[65, 66, 200, 32, 201]),
            &[(97, A), (67, CEE)],
        )),
        ..base
    }
}

/// The glyph sets each fixture is subset to: one, a few, half and all.
pub(crate) fn sets(glyphs: u16) -> [Vec<u16>; 4] {
    let few = [1, glyphs / 2, glyphs - 1];
    [
        vec![1],
        few.to_vec(),
        (1..glyphs).step_by(2).collect(),
        (0..glyphs).collect(),
    ]
}

/// A CIDFont of eight glyphs and three Font DICTs, each with a FontName and
/// a Private DICT, the first two with Local Subrs: FDSelect of format 3,
/// glyphs 0-2 the first, 3-5 the third and 6-7 the second; CIDs with gaps,
/// by a charset of format 2; its Top DICT `ROS`, a `Notice` (a string of its
/// own, with one no DICT names), CIDCount and FontBBox.
pub(crate) fn cid() -> FontAt {
    cid_font().build()
}

/// [`cid`], not yet laid down.
fn cid_font() -> Built {
    let fd = |name: i32, private: Vec<Vec<u8>>, subrs| FontDict {
        entries: vec![entry(&[name], D::FontName)],
        ..FontDict::of(private, subrs)
    };
    let one = fd(
        393,
        vec![
            entry(&[-15, 15, 500, 15], D::BlueValues),
            entry(&[500], D::DefaultWidthX),
        ],
        vec![program(&[N(10), N(20), O(C::Rlineto), O(C::Return)])],
    );
    let two = fd(
        394,
        vec![
            entry(&[90], D::StdVw),
            entry(&[1000], D::DefaultWidthX),
            entry(&[200], D::NominalWidthX),
        ],
        vec![
            program(&[N(1), N(1), O(C::Rlineto), O(C::Return)]),
            program(&[N(2), N(2), O(C::Rlineto), O(C::Return)]),
        ],
    );
    let three = fd(
        395,
        vec![entry_of(
            &[Op::Real(crate::dict::Decimal::new(false, 2505, -1))],
            D::DefaultWidthX,
        )],
        Vec::new(),
    );
    let glyphs = vec![
        program(&[O(C::Endchar)]),
        program(&[
            N(100),
            N(200),
            O(C::Rmoveto),
            N(-107),
            O(C::Callsubr),
            O(C::Endchar),
        ]),
        program(&[
            N(0),
            N(20),
            O(C::Hstem),
            N(5),
            N(5),
            O(C::Rmoveto),
            N(-107),
            O(C::Callgsubr),
            O(C::Endchar),
        ]),
        program(&[N(400), N(10), N(10), O(C::Rmoveto), O(C::Endchar)]),
        program(&[
            N(0),
            N(20),
            N(50),
            N(30),
            O(C::Hstemhm),
            O(C::Hintmask),
            Raw(vec![0x40]),
            N(3),
            N(3),
            O(C::Rmoveto),
            O(C::Endchar),
        ]),
        program(&[O(C::Endchar)]),
        program(&[
            N(1),
            N(1),
            O(C::Rmoveto),
            N(-106),
            O(C::Callsubr),
            O(C::Endchar),
        ]),
        program(&[
            N(1),
            N(1),
            O(C::Rmoveto),
            N(-107),
            O(C::Callsubr),
            N(-107),
            O(C::Callgsubr),
            O(C::Endchar),
        ]),
    ];
    let base = Built::cid();
    let mut strings = base.set.strings.clone();
    strings.extend([
        b"Fixture-CID-Three".to_vec(),
        b"unused".to_vec(),
        b"A notice".to_vec(),
    ]);
    Built {
        set: Set {
            strings,
            global_subrs: vec![program(&[N(30), N(0), O(C::Rlineto), O(C::Return)])],
            ..base.set.clone()
        },
        top: vec![
            entry(&[391, 392, 0], D::Ros),
            entry(&[397], D::Notice),
            entry(&[3000], D::CidCount),
            entry(&[-50, -200, 1000, 900], D::FontBBox),
        ],
        charstrings: glyphs,
        charset: Some(charset_2(&[(5, 1), (100, 2), (1000, 0), (2000, 0)])),
        cid: Some(Cid {
            fd_array_entry: true,
            font_dicts: vec![one, two, three],
            fd_select: Some(fd_select_3(&[(0, 0), (3, 2), (6, 1)], 8)),
        }),
        ..base
    }
}

/// The README's `Tiny`, subset to `B`, typed by hand: `.notdef` and `B`,
/// the charset of format 0 naming `B` alone, the rest the font's.
#[test]
fn tiny_subset_to_b_is_the_bytes_typed_by_hand() {
    let (font, faults) = read(TINY);
    assert_eq!(faults, []);
    let (out, map) = subset_of(&font, &[2]);
    #[rustfmt::skip]
    let typed: &[u8] = &[
        1, 0, 4, 1, // the header: offsets of 1 byte
        0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', // the Name INDEX: the font's name
        0, 1, 1, 1, 8, // the Top DICT INDEX: one DICT, of 7 bytes:
        168, 15, // the charset at 29,
        171, 17, // the CharStrings INDEX at 32,
        142, 179, 18, // and the Private DICT, of 3 bytes, at 40
        0, 0, // the String INDEX, empty
        0, 0, // the Global Subr INDEX, the font's
        0, 0, 35, // the charset, format 0: glyph 1 is `B`, SID 35
        0, 2, 1, 1, 2, 3, 14, 14, // the CharStrings INDEX: two `endchar`s
        248, 136, 20, // the Private DICT, the font's
    ];
    assert_eq!(out, typed);
    assert_eq!(map, [0, 2]);
    held_to_source(TINY, &[2], true);
}

/// A name-keyed font subset to one glyph, a few, half and all, each held
/// to its source; a `seac` keeps its components.
#[test]
fn a_name_keyed_font_subset_reads_back_as_its_source() {
    let font = named();
    let (read_font, faults) = read(&font.data);
    assert_eq!(faults, [], "a clean source");
    assert_eq!(read_font.glyph_count(), 9);
    for set in sets(9) {
        held_to_source(&font.data, &set, true);
    }
    // The seac's components, A and acute, come with it.
    let (_, map) = held_to_source(&font.data, &[6], true);
    assert_eq!(map, [0, 1, 6, 7]);
}

/// A CIDFont subset to one glyph, a few, half and all, each held to its
/// source: its Font DICTs those its glyphs take, in source order.
#[test]
fn a_cid_font_subset_reads_back_as_its_source() {
    let font = cid();
    let (source, faults) = read(&font.data);
    assert_eq!(faults, [], "a clean source");
    assert_eq!(source.fd_count(), 3);
    for set in sets(8) {
        held_to_source(&font.data, &set, true);
    }
    // Glyphs of the first and the second Font DICTs: the third left out.
    let (out, map) = held_to_source(&font.data, &[1, 7], true);
    assert_eq!(map, [0, 1, 7]);
    let (subset, _) = read(&out);
    assert_eq!(subset.fd_count(), 2);
    assert_eq!((subset.fd_index(1), subset.fd_index(2)), (Some(0), Some(1)));
    fn name<'a>(font: &Font<'a>, fd: usize) -> Option<&'a [u8]> {
        font.string(font.font_dict(fd).unwrap().sid(D::FontName).unwrap())
    }
    assert_eq!(name(&subset, 1), Some(b"Fixture-CID-Two".as_slice()));
    // Glyphs of the third alone, with .notdef's.
    let (out, _) = held_to_source(&font.data, &[3], true);
    let (subset, _) = read(&out);
    assert_eq!(subset.fd_count(), 2);
    assert_eq!(name(&subset, 1), Some(b"Fixture-CID-Three".as_slice()));
}

/// `.notdef` is glyph 0 whatever is asked, and an empty ask keeps it alone;
/// a glyph asked twice is kept once.
#[test]
fn notdef_is_glyph_0_and_an_empty_ask_keeps_it_alone() {
    for font in [named(), cid()] {
        let (out, map) = held_to_source(&font.data, &[], true);
        assert_eq!(map, [0]);
        let (subset, _) = read(&out);
        assert_eq!(subset.glyph_count(), 1);
        let (_, map) = held_to_source(&font.data, &[3, 0, 3, 1], true);
        assert_eq!(map, [0, 1, 3]);
    }
}

/// The strings the subset writes are those its structures name, in the
/// source's order: the Top DICT's, the kept glyphs' names past the
/// standard ones, a kept Font DICT's FontName; never one nothing names.
#[test]
fn the_strings_are_those_the_subset_names() {
    let strings = |data: &[u8]| -> Vec<Vec<u8>> {
        let mut budget = Budget::default();
        let set = FontSet::read(data, &mut budget, ()).unwrap();
        set.strings().iter().map(<[u8]>::to_vec).collect()
    };
    let font = named();
    let (out, _) = held_to_source(&font.data, &[1], true);
    let top: [&[u8]; 3] = [b"001.000", b"Fixture Regular", b"Fixture"];
    assert_eq!(strings(&out), top);
    let (out, _) = held_to_source(&font.data, &[5], true);
    assert_eq!(strings(&out), [&top[..], &[b"beta".as_slice()]].concat());
    let (out, _) = held_to_source(&font.data, &[3, 5], true);
    let alpha: [&[u8]; 2] = [b"alpha", b"beta"];
    assert_eq!(strings(&out), [&top[..], &alpha[..]].concat());
    let cid = cid();
    let (out, _) = held_to_source(&cid.data, &[3], true);
    let kept: [&[u8]; 4] = [
        b"Adobe",
        b"Identity",
        b"Fixture-CID-One",
        b"Fixture-CID-Three",
    ];
    assert_eq!(
        strings(&out),
        [&kept[..], &[b"A notice".as_slice()]].concat()
    );
}

/// `font` with a global subroutine more, `.notdef` calling it, of `pad`
/// `dotsection`s (2 bytes each, operators that do nothing) and a `return`,
/// which moves every structure after the Global Subr INDEX on.
fn padded(mut font: Built, pad: usize) -> FontAt {
    let index = font.set.global_subrs.len();
    let number = index as i32 - i32::from(crate::font::bias(index + 1));
    let filler = [12, 0].repeat(pad);
    font.set.global_subrs.push([filler, vec![11]].concat());
    font.charstrings[0] = program(&[N(number), O(C::Callgsubr), O(C::Endchar)]);
    font.build()
}

/// The least layout of `font`'s subset of `glyphs` by a search of every
/// width (1, 2, 3 or 5) of each offset it writes: the widths that hold
/// their places, the least size of them, and whether those are the
/// layout's own; and the first offset's place, the one each threshold is
/// put at.
fn brute(font: &Font<'_>, glyphs: &[u16]) -> (bool, u64) {
    let mut budget = Budget::default();
    let (kept, programs) = kept(font, glyphs, None, &mut budget, &mut ()).unwrap();
    let mut plan = Plan::new(font, &kept.glyphs, &programs, None, &mut budget).unwrap();
    let laid = plan.lay_out(&mut budget).unwrap();
    let laid_fds: Vec<u8> = plan.font_dicts.iter().map(|fd| fd.width).collect();
    let cid = font.is_cid();
    let written = [
        matches!(plan.encoding, Some(Err(_))),
        plan.charset.is_err(),
        cid,
        true,
        cid,
        !cid && !plan.privates.is_empty(),
    ];
    let fds: Vec<usize> = (0..plan.font_dicts.len())
        .filter(|&i| plan.font_dicts[i].private.is_some())
        .collect();
    let k = written.iter().filter(|&&w| w).count() + fds.len();
    let widths = [1, 2, 3, 5];
    let mut least: Option<(u64, Vec<u8>)> = None;
    for combination in 0..4_usize.pow(k as u32) {
        let mut digits = (0..k).map(|i| widths[combination / 4_usize.pow(i as u32) % 4]);
        let mut places = Places::NARROW;
        let offsets = [
            &mut places.encoding,
            &mut places.charset,
            &mut places.fd_select,
            &mut places.charstrings,
            &mut places.fd_array,
            &mut places.private,
        ];
        let mut chosen = Vec::new();
        for (offset, &written) in offsets.into_iter().zip(&written) {
            if written {
                offset.width = digits.next().unwrap();
                chosen.push(offset.width);
            }
        }
        for &i in &fds {
            plan.font_dicts[i].width = digits.next().unwrap();
            chosen.push(plan.font_dicts[i].width);
        }
        let placed = plan.place(&places);
        let offsets = [
            placed.encoding,
            placed.charset,
            placed.fd_select,
            placed.charstrings,
            placed.fd_array,
            placed.private,
        ];
        let mut holds = (offsets.iter().zip(&written))
            .filter(|&(_, &written)| written)
            .all(|(offset, _)| write::holds(offset.width, int(offset.value)));
        let mut private = placed.privates;
        for font_dict in &plan.font_dicts {
            if let Some(i) = font_dict.private {
                holds &= write::holds(font_dict.width, int(private));
                private += plan.privates[i].size();
            }
        }
        if holds
            && least
                .as_ref()
                .is_none_or(|(total, _)| placed.total < *total)
        {
            least = Some((placed.total, chosen));
        }
    }
    let (total, chosen) = least.unwrap();
    let offsets = [
        laid.encoding,
        laid.charset,
        laid.fd_select,
        laid.charstrings,
        laid.fd_array,
        laid.private,
    ];
    let mut own: Vec<u8> = (offsets.iter().zip(&written))
        .filter(|&(_, &written)| written)
        .map(|(offset, _)| offset.width)
        .collect();
    own.extend(fds.iter().map(|&i| laid_fds[i]));
    let first = offsets
        .iter()
        .zip(&written)
        .find(|&(_, &w)| w)
        .unwrap()
        .0
        .value;
    (laid.total == total && own == chosen, first)
}

/// Where the layout of `font`'s subset of `glyphs` puts its first offset.
fn first_offset(font: &Font<'_>, glyphs: &[u16]) -> u64 {
    let mut budget = Budget::default();
    let (kept, programs) = kept(font, glyphs, None, &mut budget, &mut ()).unwrap();
    let mut plan = Plan::new(font, &kept.glyphs, &programs, None, &mut budget).unwrap();
    let laid = plan.lay_out(&mut budget).unwrap();
    let offsets = [
        laid.encoding,
        laid.charset,
        laid.fd_select,
        laid.charstrings,
    ];
    let written = [
        matches!(plan.encoding, Some(Err(_))),
        plan.charset.is_err(),
        font.is_cid(),
        true,
    ];
    offsets
        .iter()
        .zip(written)
        .find(|&(_, w)| w)
        .unwrap()
        .0
        .value
}

/// The layout's widths are the least that hold every offset, as a search
/// of every width finds them, where the first offset is put on each side
/// of each threshold of Table 3's forms, 108, 1,132 and 32,768, by a
/// global subroutine of a growing length before it: a small font's charset
/// first, past each; a name-keyed font's four offsets and a CIDFont's
/// seven, past each the font's own structures before them allow.
#[test]
fn the_offsets_are_the_least_widths_a_search_finds_at_every_threshold() {
    let small = Built {
        charset: Some(charset_0(&[A])),
        top: Vec::new(),
        ..Built::default()
    };
    let fonts = [
        (small, vec![1]),
        (named_font(), vec![1, 3, 5, 8]),
        (cid_font(), (0..8).collect()),
    ];
    let mut crossed = BTreeMap::new();
    for (font, glyphs) in fonts {
        let first = |pad| {
            let built = padded(font.clone(), pad);
            let (read, _) = read(&built.data);
            brute(&read, &glyphs)
        };
        let laid = |pad| {
            let built = padded(font.clone(), pad);
            let (read, _) = read(&built.data);
            first_offset(&read, &glyphs)
        };
        let base = laid(0);
        for threshold in [108_u64, 1132, 32768].into_iter().filter(|&t| t > base + 4) {
            // The least padding that puts the first offset past the
            // threshold: its place grows with the padding.
            let (mut low, mut high) = (0, threshold as usize);
            while low < high {
                let middle = (low + high) / 2;
                match laid(middle) >= threshold {
                    true => high = middle,
                    false => low = middle + 1,
                }
            }
            let mut sides = [false; 2];
            for pad in low.saturating_sub(4)..low + 4 {
                let (least, at) = first(pad);
                assert!(least, "the least widths, padded {pad}");
                sides[usize::from(at >= threshold)] = true;
            }
            assert_eq!(sides, [true; 2], "both sides of {threshold}");
            *crossed.entry(threshold).or_insert(0) += 1;
        }
    }
    assert_eq!(crossed, BTreeMap::from([(108, 1), (1132, 3), (32768, 3)]));
}

/// A real filler of `len` bytes, `1` then zeros, Table 5's nibbles.
fn filler(len: usize) -> Vec<u8> {
    let zeros = (2 * len).saturating_sub(4);
    let text: String = core::iter::once('1')
        .chain(core::iter::repeat_n('0', zeros))
        .collect();
    let real = crate::fixture::real(&text);
    assert_eq!(real.len(), len);
    real
}

/// A Private DICT's `Subrs` offset is its own length, its Local Subr INDEX
/// right after it: at each edge of a width, the DICT before it 105 to 107
/// and 1,127 to 1,130 bytes, the offset in the least form that holds the
/// length it makes, as a search finds it, and the Local Subrs, which
/// glyph 1 calls, read back.
#[test]
fn a_privates_subrs_offset_is_its_own_length_at_each_width() {
    for before in (104..=108).chain(1126..=1131) {
        let entry = [filler(before - 2), crate::fixture::op(D::BlueScale)].concat();
        assert_eq!(entry.len(), before);
        let calls = [-107, -106, -105].map(|n| [N(n), O(C::Callsubr)]).concat();
        let font = Built {
            private: vec![entry],
            subrs: vec![program(&[O(C::Return)]); 3],
            charstrings: vec![vec![14], program(&[calls, vec![O(C::Endchar)]].concat())],
            ..Built::default()
        }
        .build();
        let (out, _) = held_to_source(&font.data, &[1], false);
        let (subset, _) = read(&out);
        let private = subset.private(0).unwrap();
        let len = private.dict().bytes().len();
        let width = [1, 2, 3, 5]
            .into_iter()
            .find(|&w| write::holds(w, (before + usize::from(w) + 1) as i32))
            .unwrap();
        assert_eq!(
            len,
            before + usize::from(width) + 1,
            "{before} bytes before Subrs"
        );
        assert_eq!(private.dict().integer(D::Subrs), Some(len as i32));
        let token = private.dict().tokens(D::Subrs).next().unwrap();
        assert_eq!(token.len(), usize::from(width));
        let (source, _) = read(&font.data);
        let written = private.local_subrs().unwrap();
        let local = source.private(0).unwrap().local_subrs().unwrap();
        assert_eq!(written.index().bytes(), local.index().bytes());
    }
}

/// The subset's bytes past `Limits::output` are refused, `out` and the
/// budget as they were; at it, written.
#[test]
fn the_output_cap_is_reached_at_its_byte() {
    for font in [named(), cid()] {
        let (source, _) = read(&font.data);
        let (bytes, _) = subset_of(&source, &[1, 2]);
        let len = bytes.len();
        for limit in [len - 1, len] {
            let mut budget = Budget::new(Limits::DEFAULT.with_output(limit));
            let (read, _) = read_with(&font.data, Caps::DEFAULT, &mut budget);
            let mut out = vec![0xEE; 3];
            let made = read.subset(&[1, 2], Keying::Source, &mut budget, (), &mut out);
            match limit < len {
                true => {
                    let refused = Exhausted::Output { bytes: len, limit };
                    assert_eq!(made.unwrap_err(), Error::Exhausted(refused));
                    assert_eq!(out, [0xEE; 3]);
                    assert_eq!(budget.working_used(), read.held());
                }
                false => {
                    made.unwrap().release(&mut budget);
                    assert_eq!(out, [&[0xEE; 3][..], &bytes].concat());
                    assert_eq!(budget.working_used(), read.held());
                }
            }
        }
    }
}

/// A subset past `OUTPUT_BYTES`, set small through the caps, is refused,
/// `out` as it was; at it, written.
#[test]
fn output_bytes_are_reached_through_the_caps() {
    let font = named();
    let (source, _) = read(&font.data);
    let (bytes, _) = subset_of(&source, &[3]);
    let len = bytes.len();
    for cap in [len - 1, len] {
        let mut budget = Budget::default();
        let caps = Caps::DEFAULT.with_output_bytes(cap);
        let (read, _) = read_with(&font.data, caps, &mut budget);
        let mut out = Vec::new();
        let made = read.subset(&[3], Keying::Source, &mut budget, (), &mut out);
        match cap < len {
            true => {
                assert_eq!(made.unwrap_err(), Error::TooLarge { bytes: len });
                assert!(out.is_empty());
                assert_eq!(budget.working_used(), read.held());
            }
            false => {
                assert_eq!(made.map(|s| s.glyph_count()), Ok(2));
                assert_eq!(out, bytes);
            }
        }
    }
}

/// What a subset of `glyphs` spends, the font's read with it: the work in
/// all, and the most working memory held at once.
fn spends(data: &[u8], glyphs: &[u16]) -> (u64, usize, Vec<u8>) {
    let mut budget = Budget::default();
    let (font, _) = read_with(data, Caps::DEFAULT, &mut budget);
    let read_peak = budget.working_peak();
    let mut out = Vec::new();
    let made = font.subset(glyphs, Keying::Source, &mut budget, (), &mut out);
    made.unwrap().release(&mut budget);
    assert!(
        budget.working_peak() > read_peak,
        "the subset's peak is its own"
    );
    (budget.work_used(), budget.working_peak(), out)
}

/// The work and the working memory a subset spends are held to a unit:
/// one short of either is refused, `out` as it was and the working memory
/// back to the font's; at them, the same bytes.
#[test]
fn work_and_working_memory_are_held_to_a_unit() {
    for (font, glyphs) in [(named(), vec![6, 3]), (cid(), vec![1, 3, 7])] {
        let (work, peak, bytes) = spends(&font.data, &glyphs);
        let limits = [
            Limits::DEFAULT.with_work(work - 1),
            Limits::DEFAULT.with_working(peak - 1),
            Limits::DEFAULT.with_work(work).with_working(peak),
        ];
        for (i, limits) in limits.into_iter().enumerate() {
            let mut budget = Budget::new(limits);
            let (read, _) = read_with(&font.data, Caps::DEFAULT, &mut budget);
            let mut out = vec![7];
            let made = read.subset(&glyphs, Keying::Source, &mut budget, (), &mut out);
            match (i, made) {
                (0, Err(Error::Exhausted(Exhausted::Work { .. })))
                | (1, Err(Error::Exhausted(Exhausted::Working { .. }))) => {
                    assert_eq!(out, [7]);
                    assert_eq!(budget.working_used(), read.held());
                }
                (2, Ok(subset)) => {
                    subset.release(&mut budget);
                    assert_eq!(out, [&[7][..], &bytes].concat());
                }
                (i, made) => panic!("limits {i}: {made:?}"),
            }
        }
    }
}

/// What a subset of `glyphs` of `data`'s font keyed as `keying` spends, on
/// a budget of its own: its work, its peak of working memory, the working
/// memory it charged in all (each charge once, released or not), and the
/// bytes it wrote.
fn spent(data: &[u8], glyphs: &[u16], keying: Keying<'_>) -> [u64; 4] {
    let (font, _) = read(data);
    let mut budget = Budget::default();
    let mut out = Vec::new();
    let made = font.subset(glyphs, keying, &mut budget, (), &mut out);
    made.unwrap_or_else(|error| panic!("{error}"))
        .release(&mut budget);
    assert_eq!(budget.working_used(), 0);
    let peak = budget.working_peak() as u64;
    let charged = budget.working_charged() as u64;
    [budget.work_used(), peak, charged, out.len() as u64]
}

/// A subset's work, its peak of working memory and the working memory it
/// charged in all, pinned on [`named`] and [`cid`], each subset to one
/// glyph, a few, half and all (all but `Aacute`, a `seac`, by CIDs) under
/// its own keying, by GIDs and by a map of CIDs, and on a font whose
/// glyphs 1 and 3 share a name, subset to 2 and 3, and one of the
/// Standard Encoding whose glyphs 1 and 2 share one, subset to both (the
/// encoding kept) and to 2 (one of its own written), and one of 256 coded
/// glyphs whose last shares the first's name, subset whole (the last's
/// name looked up, its first kept): so a charge the docs state, left out
/// or changed, moves a number here. Its bytes' count is pinned beside
/// them.
#[test]
fn a_subsets_charges_are_as_they_were() {
    let shared = Built {
        charset: Some(charset_0(&[A, SPACE, A])),
        encoding: Some(encoding_0(&[65, 65, 66])),
        charstrings: vec![vec![14]; 4],
        ..Built::default()
    }
    .build();
    let mut got = Vec::new();
    for built in [named(), cid()] {
        let count = read(&built.data).0.glyph_count();
        let map = cid::seeded_map(count, 40, 7);
        let keyings = [
            Keying::Source,
            Keying::Cid {
                cids: Cids::Gid,
                collection: Collection::ADOBE_IDENTITY,
            },
            Keying::Cid {
                cids: Cids::Map(&map),
                collection: Collection::new(b"Adobe", b"Japan1", 7),
            },
        ];
        for keying in keyings {
            for mut set in sets(count as u16) {
                if keying != Keying::Source && !read(&built.data).0.is_cid() {
                    set.retain(|&gid| gid != 6);
                }
                got.push(spent(&built.data, &set, keying));
            }
        }
    }
    got.push(spent(&shared.data, &[2, 3], Keying::Source));
    let standard = Built {
        charset: Some(charset_0(&[A, A])),
        charstrings: vec![vec![14]; 3],
        ..Built::default()
    }
    .build();
    got.push(spent(&standard.data, &[1, 2], Keying::Source));
    got.push(spent(&standard.data, &[2], Keying::Source));
    // 256 glyphs coded in 131 ranges, the last named as the first is: the
    // last's code stays in the main table, as its name finds the first.
    let swapped = (0..65_u8).flat_map(|pair| [2 * pair + 1, 2 * pair]);
    let codes: Vec<(u8, u8)> = swapped.map(|code| (code, 0)).chain([(130, 125)]).collect();
    let sids: Vec<u16> = (1..=255).chain([1]).collect();
    let wide = Built {
        charset: Some(charset_0(&sids)),
        encoding: Some(encoding_1(&codes)),
        charstrings: vec![vec![14]; 257],
        ..Built::default()
    }
    .build();
    let all: Vec<u16> = (0..257).collect();
    got.push(spent(&wide.data, &all, Keying::Source));
    // Work, peak, charged in all and bytes: `named`'s by its keys, by GIDs
    // and by a map, each of its four sets; `cid`'s the same; the shared
    // name's; the Standard Encoding's, kept and replaced; and the 256
    // codes'.
    let pinned: [[u64; 4]; 28] = [
        [638, 730, 1050, 151],
        [672, 730, 1062, 169],
        [730, 882, 1284, 209],
        [821, 958, 1404, 259],
        [928, 730, 1090, 182],
        [955, 730, 1102, 199],
        [1009, 882, 1324, 227],
        [1072, 958, 1438, 257],
        [930, 730, 1090, 180],
        [963, 730, 1102, 197],
        [1024, 882, 1324, 225],
        [1096, 958, 1438, 263],
        [143, 829, 1435, 160],
        [218, 989, 1863, 271],
        [224, 989, 1869, 271],
        [306, 1141, 2071, 312],
        [949, 829, 1435, 160],
        [1018, 989, 1863, 271],
        [1023, 989, 1869, 271],
        [1101, 1141, 2071, 303],
        [936, 829, 1435, 157],
        [1026, 989, 1863, 269],
        [1038, 989, 1869, 269],
        [1126, 1141, 2071, 312],
        [615, 256, 320, 132],
        [90, 248, 312, 123],
        [589, 242, 306, 123],
        [3397, 3830, 3932, 1160],
    ];
    assert_eq!(got, pinned);
}

/// The fixtures every subset test and witness reads, by name: the README's
/// `Tiny`, [`named`], [`cid`], the default font of each kind, and two whose
/// subroutines a subset renumbers: [`subrs::renumbered`]'s, called by
/// seeded glyphs, and [`subrs::shared`]'s, whose global subroutine calls
/// the Local Subrs of two Font DICTs.
pub(crate) fn fixtures() -> [(&'static str, Vec<u8>); 7] {
    [
        ("tiny", TINY.to_vec()),
        ("named", named().data),
        ("cid", cid().data),
        ("default", Built::default().build().data),
        ("default-cid", Built::cid().build().data),
        ("renumbered", subrs::renumbered().data),
        ("shared", subrs::shared().data),
    ]
}

/// A subset of all a subset's glyphs is the same bytes: the strings in the
/// same order, an entry the source lacked where the subset put it, each
/// form the same, each subroutine at its place.
#[test]
fn a_subset_of_a_subsets_every_glyph_is_the_same_bytes() {
    for (_, data) in fixtures() {
        let (source, _) = read(&data);
        let count = source.glyph_count() as u16;
        for set in sets(count) {
            let (first, map) = subset_of(&source, &set);
            let (subset, _) = read(&first);
            let all: Vec<u16> = (0..map.len() as u16).collect();
            let (second, _) = subset_of(&subset, &all);
            assert_eq!(second, first, "{set:?}");
        }
    }
}

/// A CIDFont's Top DICT's own `Private`, and a Font DICT's `charset`,
/// `CharStrings` and `ROS`, are left out: the subset writes no structure
/// they could name.
#[test]
fn offsets_to_no_structure_the_subset_writes_are_left_out() {
    let mut font = Built::cid();
    font.top.push(entry(&[5, 100], D::Private));
    let cid = font.cid.as_mut().unwrap();
    cid.font_dicts[0].entries.extend([
        entry(&[391, 392, 0], D::Ros),
        entry(&[0], D::Charset),
        entry(&[40], D::CharStrings),
    ]);
    let font = font.build();
    let (source, _) = read(&font.data);
    assert!(source.top_dict().get(D::Private).is_some());
    assert!(source.font_dict(0).unwrap().get(D::CharStrings).is_some());
    for set in sets(4) {
        let (out, _) = held_to_source(&font.data, &set, true);
        let (subset, _) = read(&out);
        assert_eq!(subset.top_dict().get(D::Private), None);
        for fd in 0..subset.fd_count() {
            let dict = subset.font_dict(fd).unwrap();
            for operator in [D::Charset, D::CharStrings, D::Ros, D::Encoding] {
                assert_eq!(dict.get(operator), None, "{operator:?}");
            }
            assert!(dict.get(D::Private).is_some());
        }
    }
}

/// A CIDFont whose `ROS` didn't read, its entry set aside or a SID of it
/// naming no string, is written `Adobe`, `Identity` and 0, a CIDFont still.
#[test]
fn a_cid_fonts_unread_ros_is_written_adobe_identity_0() {
    let aside = entry_of(
        &[
            Op::Real(crate::dict::Decimal::new(false, 15, -1)),
            Op::Int(392),
            Op::Int(0),
        ],
        D::Ros,
    );
    let nameless = entry(&[391, 600, 2], D::Ros);
    for ros in [aside, nameless] {
        let mut font = Built::cid();
        font.top[0] = ros;
        let font = font.build();
        let (source, faults) = read(&font.data);
        assert!(source.is_cid() && !faults.is_empty());
        let (out, _) = held_to_source(&font.data, &[1, 3], false);
        let (subset, faults) = read(&out);
        assert_eq!(faults, [], "the subset's ROS reads");
        let ros = subset.ros().unwrap();
        assert_eq!(subset.string(ros.registry), Some(b"Adobe".as_slice()));
        assert_eq!(subset.string(ros.ordering), Some(b"Identity".as_slice()));
        assert_eq!(ros.supplement, Number::Integer(0));
        assert_eq!(subset.top_dict().spans().next().unwrap().0, D::Ros, "first");
    }
}

/// `ROS`'s supplement is copied as its token, a real of 20 digits too,
/// which a `Decimal` doesn't hold.
#[test]
fn a_ros_supplement_keeps_its_tokens_bytes() {
    let real = crate::fixture::real("12345678901234567890");
    let ros = [
        crate::fixture::int(391),
        crate::fixture::int(392),
        real.clone(),
        crate::fixture::op(D::Ros),
    ]
    .concat();
    let mut font = Built::cid();
    font.top[0] = ros;
    let font = font.build();
    let (out, _) = held_to_source(&font.data, &[2], true);
    let (subset, _) = read(&out);
    assert_eq!(
        subset.top_dict().tokens(D::Ros).nth(2),
        Some(real.as_slice())
    );
}

/// A glyph kept that the charset gives no name a subset can write is
/// refused, the subset of the same font without it written: a SID naming
/// no string, a SID past 64,999, a predefined charset's glyph past those
/// it names, and a CIDFont's glyph past CID 65,535.
#[test]
fn a_glyph_without_a_name_is_unkeyed() {
    let nameless = Built {
        charset: Some(charset_0(&[A, 999, 65_000])),
        charstrings: vec![vec![14]; 4],
        ..Built::default()
    };
    let short = Built {
        top: [Built::default().top, vec![entry(&[2], D::Charset)]].concat(),
        charstrings: vec![vec![14]; 90],
        ..Built::default()
    };
    let mut ranged = Built::cid();
    ranged.charset = Some(charset_2(&[(65_534, 2)]));
    let cases = [
        (nameless, vec![2, 3]),
        (short, vec![88, 89]),
        (ranged, vec![3]),
    ];
    for (font, unkeyed) in cases {
        let font = font.build();
        let (source, faults) = read(&font.data);
        assert!(!faults.is_empty());
        for &glyph in &unkeyed {
            let mut budget = Budget::default();
            let mut out = vec![1];
            let made = source.subset(&[1, glyph], Keying::Source, &mut budget, (), &mut out);
            assert_eq!(made.unwrap_err(), Error::Unkeyed { glyph });
            assert_eq!((out, budget.working_used()), (vec![1], 0));
        }
        held_to_source(&font.data, &[1], false);
    }
}

/// The encoding's promise on damaged sources: a code given twice, a
/// range past code 255, two glyphs of one name, the second's code a
/// supplement that would find the first and so left out, or written where
/// the first isn't kept; and 255 supplements, a Card8's, written.
#[test]
fn the_encodings_promise_holds_on_damaged_sources() {
    let named = |charset: Option<Vec<u8>>, encoding: Vec<u8>, glyphs| {
        Built {
            charset,
            encoding: Some(encoding),
            charstrings: vec![vec![14]; glyphs],
            ..Built::default()
        }
        .build()
    };
    // A code given twice: glyph 2 has none.
    let twice = named(None, encoding_0(&[65, 65, 66]), 4);
    for set in sets(4) {
        held_to_source(&twice.data, &set, true);
    }
    // A range past 255: glyphs 7 to 10 have none.
    let ranged = named(None, encoding_1(&[(250, 9)]), 11);
    for set in [vec![2, 4, 9], vec![9, 10], (0..11).collect()] {
        held_to_source(&ranged.data, &set, true);
    }
    // Glyphs 1 and 3 both `A`, glyph 2's code given twice: glyph 3's code
    // 66 is a supplement in a subset that keeps 1 and 2, by its name, `A`,
    // which finds glyph 1 there; so it's left out. Where 1 isn't kept, the
    // name finds 3, and it's written.
    let shared = named(
        Some(charset_0(&[A, SPACE, A])),
        encoding_0(&[65, 65, 66]),
        4,
    );
    let (source, _) = read(&shared.data);
    assert_eq!(source.encoding().unwrap().gid(66), Some(3));
    let (out, _) = held_to_source(&shared.data, &[1, 2, 3], false);
    let (subset, _) = read(&out);
    assert_eq!(subset.encoding().unwrap().gid(66), None);
    assert_eq!(subset.encoding().unwrap().gid(65), Some(1));
    let (out, map) = held_to_source(&shared.data, &[2, 3], true);
    let (subset, _) = read(&out);
    assert_eq!(map, [0, 2, 3]);
    assert_eq!(subset.encoding().unwrap().gid(66), Some(2));
    assert!(subset.encoding().unwrap().has_supplements());
    // 257 glyphs, each named by its own SID; glyph 2's code given twice, so
    // a subset that keeps glyphs 2 to 257 writes its 255 codes, codes 1 to
    // 255, as supplements, every one.
    let sids: Vec<u16> = (1..=257).collect();
    let ranges = encoding_1(&[(0, 0), (0, 0), (1, 254)]);
    let many = named(Some(charset_0(&sids)), ranges, 258);
    let (out, _) = held_to_source(&many.data, &(2..258).collect::<Vec<_>>(), true);
    let (subset, _) = read(&out);
    let encoding = subset.encoding().unwrap();
    assert!(encoding.has_supplements());
    assert_eq!(
        (1..=255)
            .filter(|&code| encoding.gid(code).is_some())
            .count(),
        255
    );
}

/// 256 codes, a glyph's each, are every code, which format 1 alone holds
/// in one main table: written so where that's the smallest form, in one
/// range (the source's own four bytes) or 129 (260 bytes); and where 255
/// of them in format 0 and a supplement for the last are smaller (261
/// bytes), in 130 ranges or 200, or where format 1 can't hold them, in 256,
/// written so. Each code finds its glyph, and a subset of the subset is the
/// same bytes.
#[test]
fn an_encoding_of_256_codes_is_written_in_its_smallest_form() {
    let sids: Vec<u16> = (1..=257).collect();
    let font = |encoding: Vec<u8>| {
        Built {
            charset: Some(charset_0(&sids)),
            encoding: Some(encoding),
            charstrings: vec![vec![14]; 258],
            ..Built::default()
        }
        .build()
    };
    // The 256 codes in `r` ranges, descending so that none joins the
    // next: one of 257 - r codes, then r - 1 of one.
    let ranged = |r: usize| {
        let mut ranges = Vec::new();
        let mut next = 256;
        for i in 0..r {
            let len = if i == 0 { 257 - r } else { 1 };
            next -= len;
            ranges.push((next as u8, (len - 1) as u8));
        }
        assert_eq!(next, 0);
        encoding_1(&ranges)
    };
    let descending: Vec<u8> = (1..=255).rev().collect();
    let each = supplemented(&encoding_0(&descending), &[(0, 256)]);
    let cases = [
        (1, ranged(1)),
        (129, ranged(129)),
        (130, ranged(130)),
        (200, ranged(200)),
        (256, each),
    ];
    let all: Vec<u16> = (1..258).collect();
    for (ranges, encoding) in cases {
        let source = font(encoding.clone());
        let (font, faults) = read(&source.data);
        assert_eq!(faults, [], "{ranges} ranges, a clean source");
        let codes = font.encoding().unwrap();
        let (out, map) = held_to_source(&source.data, &all, true);
        assert_eq!(map, (0..258).collect::<Vec<_>>());
        let (subset, faults) = read(&out);
        assert_eq!(faults, [], "{ranges} ranges");
        let written = subset.encoding().unwrap();
        assert!((0..=255).all(|code| written.gid(code) == codes.gid(code)));
        assert!((0..=255).all(|code| written.gid(code).is_some()));
        let at = subset.top_dict().integer(D::Encoding).unwrap() as usize;
        match ranges <= 129 {
            true => {
                assert_eq!(written.format(), EncodingFormat::Format1, "{ranges}");
                assert!(!written.has_supplements());
                assert_eq!(out[at..at + 2 + 2 * ranges], encoding[..]);
            }
            false => {
                assert_eq!(written.format(), EncodingFormat::Format0, "{ranges}");
                assert_eq!(out[at..at + 2], [0x80, 255]);
                // One supplement: glyph 256's code, by its SID, 256.
                let last = (0..=255).find(|&c| written.gid(c) == Some(256)).unwrap();
                assert_eq!(out[at + 257..at + 261], [1, last, 1, 0]);
            }
        }
        let (again, _) = subset_of(&subset, &(0..258).collect::<Vec<_>>());
        assert_eq!(again, out, "{ranges}: the subset of a subset");
    }
}

/// A predefined encoding stays, by its ID, where each of its codes finds
/// the glyph it found in the source; where a glyph kept shares its name
/// with an earlier one left out, which the code would now find, the subset
/// writes an encoding of its own from the codes.
#[test]
fn a_predefined_encoding_stays_where_its_codes_find_their_glyphs() {
    let expert = Built {
        top: [Built::default().top, vec![entry(&[1], D::Encoding)]].concat(),
        ..Built::default()
    }
    .build();
    let (out, _) = held_to_source(&expert.data, &[1], true);
    let (subset, _) = read(&out);
    let format = subset.encoding().unwrap().format();
    assert_eq!(
        format,
        EncodingFormat::Predefined(PredefinedEncoding::Expert)
    );
    let shared = Built {
        charset: Some(charset_0(&[A, A])),
        charstrings: vec![vec![14]; 3],
        ..Built::default()
    }
    .build();
    let (out, _) = held_to_source(&shared.data, &[1, 2], true);
    let (subset, _) = read(&out);
    let standard = EncodingFormat::Predefined(PredefinedEncoding::Standard);
    assert_eq!(subset.encoding().unwrap().format(), standard);
    assert_eq!(subset.encoding().unwrap().gid(65), Some(1));
    let (out, _) = held_to_source(&shared.data, &[2], true);
    let (subset, _) = read(&out);
    assert_eq!(subset.encoding().unwrap().format(), EncodingFormat::Format0);
    assert_eq!(subset.encoding().unwrap().gid(65), None);
}

/// A name-keyed subset's charset is a predefined one where its names are
/// that charset's first, in order, each by its ID, ISOAdobe's 0 too, which
/// a reader would imply without it; else its own, of the smallest format.
#[test]
fn a_predefined_charset_is_written_where_the_names_are_its_first() {
    let expert_second = PredefinedCharset::Expert.sid(2).unwrap().get();
    let font = Built {
        charset: Some(charset_0(&[SPACE, 2, expert_second, 3])),
        charstrings: vec![vec![14]; 5],
        ..Built::default()
    }
    .build();
    let cases = [
        (
            vec![1, 2],
            CharsetFormat::Predefined(PredefinedCharset::IsoAdobe),
        ),
        (
            vec![1, 3],
            CharsetFormat::Predefined(PredefinedCharset::Expert),
        ),
        (
            vec![1, 2, 4],
            CharsetFormat::Predefined(PredefinedCharset::IsoAdobe),
        ),
        (vec![2], CharsetFormat::Format0),
        (vec![1, 2, 3, 4], CharsetFormat::Format0),
        (
            Vec::new(),
            CharsetFormat::Predefined(PredefinedCharset::IsoAdobe),
        ),
    ];
    for (set, format) in cases {
        let (out, _) = held_to_source(&font.data, &set, true);
        let (subset, _) = read(&out);
        assert_eq!(subset.charset().format(), format, "{set:?}");
        let entry = subset.top_dict().get(D::Charset);
        match format {
            CharsetFormat::Predefined(p) => {
                assert_eq!(entry, Some([Number::Integer(i32::from(p.id()))].as_slice()));
            }
            _ => assert!(entry.is_some()),
        }
        // ISOAdobe's entry is two bytes, 0 and the operator.
        if format == CharsetFormat::Predefined(PredefinedCharset::IsoAdobe) {
            let spans = spans(subset.top_dict());
            assert_eq!(spans.get(&D::Charset.code()), Some(&[0x8b, 15].as_slice()));
        }
    }
}

/// A sort of n is charged n·⌈log2 n⌉, as the docs give it: nothing for
/// one or none, and at a power of two its logarithm, not one more.
#[test]
fn a_sort_is_charged_n_times_the_ceiling_of_its_logarithm() {
    let charged = [0, 1, 2, 3, 4, 5, 8, 9, 1024, 1025, 65_535, 65_536].map(sort_work);
    let ceilings = [0, 0, 1, 2, 2, 3, 3, 4, 10, 11, 16, 16];
    let n = [0, 1, 2, 3, 4, 5, 8, 9, 1024, 1025, 65_535, 65_536];
    for ((n, charged), ceiling) in n.into_iter().zip(charged).zip(ceilings) {
        assert_eq!(charged, n * ceiling, "{n}");
    }
}

/// A subset's `Debug` gives its counts, never its table.
#[test]
fn a_subsets_debug_gives_its_counts() {
    let (font, _) = read(TINY);
    let mut budget = Budget::default();
    let mut out = Vec::new();
    let subset = font
        .subset(&[2], Keying::Source, &mut budget, (), &mut out)
        .unwrap();
    assert_eq!(format!("{subset:?}"), "Subset { glyph_count: 2, held: 4 }");
    assert_eq!(subset.glyphs(), [0, 2]);
    subset.release(&mut budget);
    assert_eq!(budget.working_used(), font.held() - font.held());
    assert_eq!(format!("{:?}", Keying::Source), "Source");
}

/// Writes the clean fixtures' subsets, to one glyph, a few, half and all,
/// with their sources and their glyph tables, to the folder
/// `CFF_FONT_SUBSETS` names, and a manifest of them, a line each: the
/// source, the subset, its table and its keying, for a judge outside the
/// crate to read back. Keyed by CIDs too, `gid` (its GIDs, `Adobe`,
/// `Identity`, 0) and `map` (a seeded map, its own file, `Adobe`, `Japan1`,
/// 7), each glyph table giving each glyph's CID and the collection, and the
/// line naming the subset of the same glyphs under the source's keying and
/// its table; a `seac` refused under them is left out.
#[test]
#[ignore = "writes the fixtures' subsets to the folder CFF_FONT_SUBSETS names"]
fn the_subsets_are_written() {
    use crate::{Cids, Collection};
    use std::io::Write;
    let folder = std::env::var_os("CFF_FONT_SUBSETS")
        .expect("CFF_FONT_SUBSETS names a folder to write the subsets to");
    let folder = std::path::Path::new(&folder);
    assert!(folder.is_absolute(), "CFF_FONT_SUBSETS is an absolute path");
    std::fs::create_dir_all(folder).unwrap();
    let mut manifest = std::fs::File::create(folder.join("manifest.tsv")).unwrap();
    let mut written = 0;
    let numbers = |list: &[u16]| -> String {
        let list: Vec<String> = list.iter().map(|n| format!("{n}")).collect();
        list.join(", ")
    };
    let latin = |bytes: &[u8]| -> String { bytes.iter().map(|&b| char::from(b)).collect() };
    for (name, data) in fixtures() {
        let source = folder.join(format!("{name}.source.cff"));
        std::fs::write(&source, &data).unwrap();
        let (font, _) = read(&data);
        let count = font.glyph_count();
        let cid_map = seeded_map(count, u16::MAX, count as u64 ^ 0x5EED);
        let json = format!("{{\"map\": [{}]}}\n", numbers(&cid_map));
        std::fs::write(folder.join(format!("{name}.map.json")), json).unwrap();
        let keyings = [
            ("gid", Cids::Gid, Collection::ADOBE_IDENTITY),
            (
                "map",
                Cids::Map(&cid_map),
                Collection::new(b"Adobe", b"Japan1", 7),
            ),
        ];
        let labels = ["one", "few", "half", "all"];
        for (set, label) in sets(count as u16).iter().zip(labels) {
            let (out, map) = subset_of(&font, set);
            let output = folder.join(format!("{name}.{label}.source.cff"));
            let table = folder.join(format!("{name}.{label}.source.json"));
            std::fs::write(&output, &out).unwrap();
            let json = format!("{{\"glyphs\": [{}]}}\n", numbers(&map));
            std::fs::write(&table, json).unwrap();
            let line = [&source, &output, &table].map(|path| format!("{}", path.display()));
            let line = format!("{}\tsource\t{name}.{label}\n", line.join("\t"));
            manifest.write_all(line.as_bytes()).unwrap();
            written += 1;
            for (keyed, cids, collection) in keyings {
                let keying = Keying::Cid { cids, collection };
                let mut budget = Budget::default();
                let mut bytes = Vec::new();
                let subset = match font.subset(set, keying, &mut budget, (), &mut bytes) {
                    Ok(subset) => subset,
                    Err(Error::Charstring {
                        why: crate::Refusal::SeacInCidFont,
                        ..
                    }) => continue,
                    Err(error) => panic!("{name} {label} {keyed}: {error}"),
                };
                let glyphs = subset.glyphs().to_vec();
                subset.release(&mut budget);
                let stem = format!("{name}.{label}.{keyed}");
                let at = (
                    folder.join(format!("{stem}.cff")),
                    folder.join(format!("{stem}.json")),
                );
                std::fs::write(&at.0, &bytes).unwrap();
                let cid_list: Vec<u16> = glyphs.iter().map(|&gid| cids.cid(gid)).collect();
                let json = format!(
                    "{{\"glyphs\": [{}], \"cids\": [{}], \"collection\": [\"{}\", \"{}\", {}], \"keying\": \"{keyed}\"}}\n",
                    numbers(&glyphs),
                    numbers(&cid_list),
                    latin(collection.registry),
                    latin(collection.ordering),
                    collection.supplement
                );
                std::fs::write(&at.1, json).unwrap();
                let paths = [&source, &at.0, &at.1].map(|path| format!("{}", path.display()));
                let partner = [&output, &table].map(|path| format!("{}", path.display()));
                let line = format!(
                    "{}\t{keyed}\t{stem}\t{}\n",
                    paths.join("\t"),
                    partner.join("\t")
                );
                manifest.write_all(line.as_bytes()).unwrap();
                written += 1;
            }
        }
    }
    std::println!("{written} subsets written to {}", folder.display());
}

mod cid;
mod subrs;

pub(crate) use cid::{programs_alike, seeded_map};
