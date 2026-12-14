//! Subsets keyed by CIDs: the caller's CIDs, a font's GIDs as CIDs, and a
//! name-keyed font written as a CIDFont of one Font DICT; each read back
//! equal to its source, each refusal reached, `CIDCount` at each case, and
//! the kept programs the same bytes under every keying.

use std::collections::BTreeMap;
use std::format;
use std::string::ToString;
use std::vec;
use std::vec::Vec;

use super::*;
use crate::{CharsetFormat, Cids, Collection, Refusal, Structure};

/// `cids` of the collection `Adobe`, `Identity`, 0.
fn keyed(cids: Cids<'_>) -> Keying<'_> {
    Keying::Cid {
        cids,
        collection: Collection::ADOBE_IDENTITY,
    }
}

/// A map of CIDs for a font of `glyphs`, `.notdef` 0 and every other a CID
/// of its own from 1 to `largest`, chosen by an xorshift seeded with `seed`:
/// a partial shuffle of those CIDs.
pub(crate) fn seeded_map(glyphs: usize, largest: u16, seed: u64) -> Vec<u16> {
    assert!(glyphs <= usize::from(largest) + 1, "a CID each");
    let mut state = seed | 1;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut cids: Vec<u16> = (1..=largest).collect();
    for i in 0..glyphs.saturating_sub(1) {
        let j = i + (next() % (cids.len() - i) as u64) as usize;
        cids.swap(i, j);
    }
    let mut map = vec![0];
    map.extend_from_slice(&cids[..glyphs.saturating_sub(1)]);
    map
}

/// Holds a subset keyed by `cids` of `collection` to its glyphs, `map`,
/// and its source, `font`: each glyph's CID the caller's, ascending, and
/// the glyph `cid_to_gid` finds by it; a charset of its own; its `ROS`,
/// first, the collection; and its `CIDCount` the source's entry, copied,
/// where it counts every CID written, none where the source has none and
/// the default, 8,720, counts them, and else the largest CID and one.
pub(super) fn cids_held(
    font: &Font<'_>,
    subset: &Font<'_>,
    map: &[u16],
    cids: Cids<'_>,
    collection: Collection<'_>,
) {
    let charset = subset.charset();
    assert!(
        !matches!(charset.format(), CharsetFormat::Predefined(_)),
        "a CIDFont's charset is its own"
    );
    let mut last = None;
    // The slice first, so the range ends with it: a font of 65,535 glyphs
    // numbers its last 65,534.
    for (&gid, new) in map.iter().zip(0_u16..) {
        let cid = cids.cid(gid);
        assert_eq!(charset.cid(new), Some(cid), "glyph {gid}'s CID");
        assert_eq!(charset.cid_to_gid(cid), Some(new), "CID {cid}'s glyph");
        assert!(last < Some(cid), "the CIDs ascend");
        last = Some(cid);
    }
    let top = subset.top_dict();
    assert_eq!(
        top.spans().next().map(|(operator, _)| operator),
        Some(D::Ros)
    );
    let ros = subset.ros().unwrap();
    assert_eq!(subset.string(ros.registry), Some(collection.registry));
    assert_eq!(subset.string(ros.ordering), Some(collection.ordering));
    assert_eq!(ros.supplement, Number::Integer(collection.supplement));
    let largest = i32::from(cids.cid(*map.last().unwrap()));
    let source = match font.is_cid() {
        true => font.top_dict().get(D::CidCount),
        false => None,
    };
    let code = D::CidCount.code();
    match source {
        Some(&[Number::Integer(count)]) if largest < count => {
            let spans = (spans(top), spans(font.top_dict()));
            assert_eq!(spans.0.get(&code), spans.1.get(&code), "CIDCount copied");
        }
        None if largest < 8720 => assert_eq!(top.get(D::CidCount), None, "CIDCount's default"),
        _ => assert_eq!(top.integer(D::CidCount), Some(largest + 1), "CIDCount"),
    }
}

/// Subsets `data`'s font to `asked`, keyed as `keying` says, and holds it to
/// the font ([`held_to_keyed`]), every glyph recorded; gives its bytes and
/// its glyphs.
fn held_keyed(data: &[u8], asked: &[u16], keying: Keying<'_>) -> (Vec<u8>, Vec<u16>) {
    let (font, faults) = read(data);
    let (out, map) = subset_keyed(&font, asked, keying);
    let unrecorded = held_to_keyed(&font, &faults, &out, &map, asked, true, keying);
    assert_eq!(unrecorded, 0, "every fixture glyph's recording is compared");
    (out, map)
}

/// Holds a subset keyed by CIDs, `keyed`, whose glyphs are `keyed_map`, to
/// the subset of the same glyphs under the source's keying, `source`, whose
/// glyphs are `source_map`: each glyph's program the same bytes as its
/// source glyph's there, in the same Font DICT, and the Global Subr INDEX
/// and each Font DICT's Local Subr INDEX the same bytes: the numbering
/// reads the calls, never the keying.
pub(crate) fn programs_alike(source: (&[u8], &[u16]), keyed: (&[u8], &[u16]), what: &str) {
    let (s, _) = read(source.0);
    let (k, _) = read(keyed.0);
    let mut glyphs = keyed.1.to_vec();
    glyphs.sort_unstable();
    assert_eq!(glyphs, source.1, "{what}: the same glyphs");
    for (&gid, new) in keyed.1.iter().zip(0_u16..) {
        let at = source.1.binary_search(&gid).unwrap() as u16;
        assert_eq!(k.charstring(new), s.charstring(at), "{what}: glyph {gid}");
        assert_eq!(
            k.fd_index(new),
            s.fd_index(at),
            "{what}: glyph {gid}'s Font DICT"
        );
    }
    let globals = (s.global_subrs(), k.global_subrs());
    assert_eq!(
        globals.1.index().bytes(),
        globals.0.index().bytes(),
        "{what}: Global Subrs"
    );
    assert_eq!(k.fd_count(), s.fd_count(), "{what}: the Font DICTs");
    for fd in 0..s.fd_count() {
        let local = |font: &Font<'_>| {
            let private = font.private(fd).unwrap();
            private
                .local_subrs()
                .map(|subrs| subrs.index().bytes().to_vec())
        };
        assert_eq!(local(&k), local(&s), "{what}: Font DICT {fd}'s Local Subrs");
    }
}

/// The README's `Tiny` subset to `B`, keyed by its GIDs, typed by hand: a
/// CIDFont of `.notdef` and `B`, CID 2, whose `ROS` is `Adobe`, `Identity`
/// and 0, of one Font DICT that holds the font's Private DICT.
#[test]
fn tiny_keyed_by_its_gids_is_the_bytes_typed_by_hand() {
    let (font, faults) = read(TINY);
    assert_eq!(faults, []);
    let (out, map) = subset_keyed(&font, &[2], keyed(Cids::Gid));
    #[rustfmt::skip]
    let typed: &[u8] = &[
        1, 0, 4, 1, // the header: offsets of 1 byte
        0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', // the Name INDEX: the font's name
        0, 1, 1, 1, 18, // the Top DICT INDEX: one DICT, of 17 bytes:
        248, 27, 248, 28, 139, 12, 30, // ROS: SIDs 391 and 392, and 0,
        195, 15, // the charset at 56,
        201, 17, // the CharStrings INDEX at 62,
        209, 12, 36, // the Font DICT INDEX at 70,
        198, 12, 37, // and the FDSelect at 59
        0, 2, 1, 1, 6, 14, // the String INDEX, two strings:
        b'A', b'd', b'o', b'b', b'e', // 391, `Adobe`,
        b'I', b'd', b'e', b'n', b't', b'i', b't', b'y', // and 392, `Identity`
        0, 0, // the Global Subr INDEX, empty
        0, 0, 2, // the charset, format 0: glyph 1 is CID 2
        0, 0, 0, // the FDSelect, format 0: each glyph takes Font DICT 0
        0, 2, 1, 1, 2, 3, 14, 14, // the CharStrings INDEX: two `endchar`s
        0, 1, 1, 1, 4, // the Font DICT INDEX: one DICT, of 3 bytes:
        142, 217, 18, // its Private DICT, of 3 bytes, at 78
        248, 136, 20, // the Private DICT, the font's
    ];
    assert_eq!(out, typed);
    assert_eq!(map, [0, 2]);
    held_keyed(TINY, &[2], keyed(Cids::Gid));
}

/// [`named`]'s glyph sets, but its `seac`, glyph 6, which a keying by CIDs
/// refuses.
fn named_sets() -> Vec<Vec<u16>> {
    let sets = sets(9).into_iter();
    sets.map(|set| set.into_iter().filter(|&gid| gid != 6).collect())
        .collect()
}

/// A name-keyed font keyed by CIDs, its GIDs and a seeded map, is a CIDFont
/// of one Font DICT, which holds the font's Private DICT, entry for entry;
/// with no encoding, `ROS` the caller's, each glyph's analysis and
/// recording the source glyph's, and each glyph found by its CID.
#[test]
fn a_name_keyed_font_keyed_by_cids_reads_back_as_a_cidfont_of_one_font_dict() {
    let font = named();
    let (source, faults) = read(&font.data);
    assert_eq!(faults, [], "a clean source");
    let small = seeded_map(9, 40, 9);
    let large = seeded_map(9, u16::MAX, 10);
    for set in named_sets() {
        for cids in [Cids::Gid, Cids::Map(&small), Cids::Map(&large)] {
            let (out, map) = held_keyed(&font.data, &set, keyed(cids));
            let (subset, faults) = read(&out);
            assert_eq!(faults, [], "{set:?}, {cids:?}: a clean read");
            assert!(subset.is_cid());
            assert_eq!(subset.fd_count(), 1);
            let fd = subset.font_dict(0).unwrap();
            assert_eq!(fd.iter().count(), 1, "the Private alone");
            let private = (subset.private(0).unwrap(), source.private(0).unwrap());
            let entries = |p: &Private<'_>| -> Vec<D> {
                p.dict().iter().map(|(operator, _)| operator).collect()
            };
            let without_subrs = |p: &Private<'_>| -> Vec<D> {
                entries(p)
                    .into_iter()
                    .filter(|&op| op != D::Subrs)
                    .collect()
            };
            assert_eq!(without_subrs(private.0), without_subrs(private.1));
            assert_eq!(map[0], 0);
        }
    }
}

/// A name-keyed font without a Private DICT, read with a fault, keyed by
/// CIDs is given one of no bytes, which its one Font DICT names, as §18
/// asks of a Font DICT: read back with no fault; and under its own keying
/// is written without one, as it was.
#[test]
fn a_name_keyed_font_without_a_private_dict_keyed_by_cids_is_given_one_of_no_bytes() {
    let font = Built {
        private_entry: false,
        ..Built::default()
    }
    .build();
    let (source, faults) = read(&font.data);
    let variants: Vec<_> = faults.iter().map(|(_, fault)| fault).collect();
    assert_eq!(variants, [&crate::Fault::NoPrivate]);
    let (out, _) = held_keyed(&font.data, &[1], keyed(Cids::Gid));
    let (subset, faults) = read(&out);
    assert_eq!(faults, []);
    let fd = subset.font_dict(0).unwrap();
    let private = fd.get(D::Private).unwrap();
    assert_eq!(private[0], Number::Integer(0));
    assert_eq!(private[1], Number::Integer(out.len() as i32), "at the end");
    assert_eq!(subset.private(0).unwrap().dict().iter().count(), 0);
    let (out, _) = subset_of(&source, &[1]);
    let (subset, faults) = read(&out);
    assert_eq!(subset.top_dict().get(D::Private), None);
    let variants: Vec<_> = faults.iter().map(|(_, fault)| fault).collect();
    assert_eq!(variants, [&crate::Fault::NoPrivate]);
}

/// A CIDFont keyed by CIDs, its GIDs and a seeded map, keeps its Font DICTs
/// those the kept glyphs take, each glyph's its source glyph's, and names
/// its glyphs by the caller's CIDs in a charset of the smallest format.
#[test]
fn a_cid_font_keyed_by_cids_reads_back_with_its_font_dicts() {
    let font = cid();
    let small = seeded_map(8, 20, 8);
    let large = seeded_map(8, u16::MAX, 80);
    for set in sets(8) {
        for cids in [Cids::Gid, Cids::Map(&small), Cids::Map(&large)] {
            let (out, map) = held_keyed(&font.data, &set, keyed(cids));
            let (subset, faults) = read(&out);
            assert_eq!(faults, [], "{set:?}, {cids:?}: a clean read");
            // The charset's format, the smallest: format 0, two bytes a
            // glyph; 1, three bytes a range of up to 256; 2, four a range.
            let keys: Vec<u16> = map.iter().skip(1).map(|&gid| cids.cid(gid)).collect();
            let ranges = |most: usize| {
                let mut ranges = 0;
                let mut run = 0;
                for (i, &key) in keys.iter().enumerate() {
                    let follows = i > 0 && keys[i - 1].checked_add(1) == Some(key);
                    if follows && run < most {
                        run += 1;
                    } else {
                        ranges += 1;
                        run = 1;
                    }
                }
                ranges
            };
            let sizes = [2 * keys.len(), 3 * ranges(256), 4 * ranges(65_536)];
            let least = (0..3).min_by_key(|&f| (sizes[f], f)).unwrap();
            let formats = [
                CharsetFormat::Format0,
                CharsetFormat::Format1,
                CharsetFormat::Format2,
            ];
            assert_eq!(subset.charset().format(), formats[least], "{keys:?}");
            // The Font DICTs, in source order: each the source's of its
            // glyphs.
            let mut stands = BTreeMap::new();
            for (&gid, new) in map.iter().zip(0_u16..) {
                let fd = subset.fd_index(new).unwrap();
                let was = stands.insert(fd, source_fd(&font.data, gid));
                assert!(was.is_none_or(|was| was == source_fd(&font.data, gid)));
            }
            let order: Vec<u8> = stands.values().copied().collect();
            assert!(order.is_sorted(), "{order:?}");
            assert_eq!(stands.len(), subset.fd_count());
        }
    }
}

/// Glyph `gid`'s Font DICT in `data`'s font.
fn source_fd(data: &[u8], gid: u16) -> u8 {
    read(data).0.fd_index(gid).unwrap()
}

/// What a refused subset leaves: the error, `out` as it was and the budget's
/// working memory the font's.
fn refused(data: &[u8], asked: &[u16], keying: Keying<'_>) -> Error {
    let mut budget = Budget::default();
    let (font, _) = read_with(data, Caps::DEFAULT, &mut budget);
    let mut out = vec![0xAB; 5];
    let made = font.subset(asked, keying, &mut budget, (), &mut out);
    assert_eq!(out, [0xAB; 5], "out as it was");
    assert_eq!(budget.working_used(), font.held(), "nothing held");
    made.unwrap_err()
}

/// Each refusal of a keying by CIDs, reached: a map one short of the
/// font's glyphs (at its length, written), one that gives `.notdef` a CID,
/// two glyphs kept of one CID (0 among them), and a `seac`, at its
/// `endchar`, with its glyph.
#[test]
fn each_refusal_of_a_keying_by_cids_is_reached() {
    let font = cid();
    let full: Vec<u16> = (0..8).map(|gid| 10 * gid).collect();
    let made = refused(&font.data, &[1], keyed(Cids::Map(&full[..7])));
    assert_eq!(made, Error::CidMap { cids: 7, glyphs: 8 });
    held_keyed(&font.data, &[1], keyed(Cids::Map(&full)));
    let longer = [&full[..], &[5, 5, 5]].concat();
    held_keyed(&font.data, &[1, 7], keyed(Cids::Map(&longer)));

    let notdef = [&[3][..], &full[1..]].concat();
    let made = refused(&font.data, &[1], keyed(Cids::Map(&notdef)));
    assert_eq!(made, Error::NotdefCid { cid: 3 });

    let twice = [0, 10, 20, 30, 40, 20, 60, 0];
    let made = refused(&font.data, &[2, 4, 5], keyed(Cids::Map(&twice)));
    let cid = Error::CidTwice {
        cid: 20,
        glyphs: [2, 5],
    };
    assert_eq!(made, cid);
    let made = refused(&font.data, &[7, 1], keyed(Cids::Map(&twice)));
    let cid = Error::CidTwice {
        cid: 0,
        glyphs: [0, 7],
    };
    assert_eq!(made, cid);
    // Glyphs of one CID, but not both kept: written.
    held_keyed(&font.data, &[2, 4], keyed(Cids::Map(&twice)));

    // A `seac`, glyph 6 of [`named`], whose `endchar` is its program's
    // sixth byte: refused under a keying by CIDs, kept under its own.
    let named = named();
    let endchar = named.charstrings.objects[6] + 5;
    assert_eq!(named.data[endchar], 14);
    let seac = Error::Charstring {
        glyph: 6,
        subr: None,
        place: Place::new(Structure::CharStringsIndex, endchar).with_glyph(6),
        why: Refusal::SeacInCidFont,
    };
    let map: Vec<u16> = (0..9).collect();
    for cids in [Cids::Gid, Cids::Map(&map)] {
        assert_eq!(refused(&named.data, &[1, 6], keyed(cids)), seac);
    }
    // Its message holds for a name-keyed font keyed by CIDs as for a
    // CIDFont: the glyphs are named by CID.
    let message = seac.to_string();
    assert!(message.contains("named by CID"), "{message}");
    assert!(!message.contains("CIDFont"), "{message}");
    held_to_source(&named.data, &[1, 6], true);
}

/// `CIDCount` at each case: none where a name-keyed font's CIDs end at
/// 8,719, the default's last, and 8,721 where they end at 8,720; a
/// CIDFont's own, copied, where it counts every CID, and the largest and
/// one where it's short; and a CIDFont's without one at the default's
/// edges.
#[test]
fn cid_count_is_the_sources_where_it_counts_every_cid_else_the_largest_and_one() {
    let count = |data: &[u8], asked: &[u16], map: &[u16]| {
        let (out, _) = held_keyed(data, asked, keyed(Cids::Map(map)));
        let (subset, _) = read(&out);
        subset
            .top_dict()
            .get(D::CidCount)
            .map(|operands| operands[0])
    };
    let integer = |n: i32| Some(Number::Integer(n));
    // A name-keyed font: the default.
    let default = Built::default().build();
    assert_eq!(count(&default.data, &[1], &[0, 8719]), None);
    assert_eq!(count(&default.data, &[1], &[0, 8720]), integer(8721));
    assert_eq!(
        D::CidCount.default_operands(),
        Some(&[Number::Integer(8720)][..])
    );
    // A CIDFont of CIDCount 3,000.
    let font = cid();
    let mut map: Vec<u16> = (0..8).collect();
    map[7] = 2999;
    assert_eq!(count(&font.data, &[7], &map), integer(3000));
    map[7] = 3000;
    assert_eq!(count(&font.data, &[7], &map), integer(3001));
    map[7] = 2999;
    assert_eq!(count(&font.data, &[1], &map), integer(3000), "the source's");
    // A CIDFont without one: the default.
    let mut none = Built::cid();
    none.top.retain(|entry| !entry.ends_with(&[12, 34]));
    let none = none.build();
    assert_eq!(read(&none.data).0.top_dict().get(D::CidCount), None);
    assert_eq!(count(&none.data, &[3], &[0, 1, 2, 8719]), None);
    assert_eq!(count(&none.data, &[3], &[0, 1, 2, 8720]), integer(8721));
}

/// `UniqueID`, `XUID` and `UIDBase`, a Top DICT's and a Font DICT's, are
/// left out of a subset keyed by CIDs, whose glyphs' keys are new, and
/// kept under the source's keying.
#[test]
fn the_ids_a_cache_keys_glyphs_by_are_left_out_keyed_by_cids() {
    let ids = [entry(&[4_000_000], D::UniqueId), entry(&[1, 2, 3], D::Xuid)];
    let mut named = Built::default();
    named.top.extend(ids.iter().cloned());
    let mut cid = Built::cid();
    cid.top.extend(ids.iter().cloned());
    cid.top.push(entry(&[9000], D::UidBase));
    cid.cid.as_mut().unwrap().font_dicts[1]
        .entries
        .push(entry(&[17], D::UniqueId));
    for font in [named.build(), cid.build()] {
        let (source, _) = read(&font.data);
        let asked = [1, source.glyph_count() as u16 - 1];
        let (out, _) = held_to_source(&font.data, &asked, true);
        let (subset, _) = read(&out);
        assert!(subset.top_dict().get(D::UniqueId).is_some());
        assert!(subset.top_dict().get(D::Xuid).is_some());
        for keying in [keyed(Cids::Gid), keyed(Cids::Map(&[0, 9, 8, 7]))] {
            let (out, _) = held_keyed(&font.data, &asked, keying);
            let (subset, _) = read(&out);
            for operator in [D::UniqueId, D::Xuid, D::UidBase] {
                assert_eq!(subset.top_dict().get(operator), None, "{operator:?}");
                for fd in 0..subset.fd_count() {
                    let dict = subset.font_dict(fd).unwrap();
                    assert_eq!(dict.get(operator), None, "{operator:?}");
                }
            }
        }
    }
}

/// The collection's strings are found by their bytes among the standard
/// strings and those the subset keeps, else added after the kept: `Adobe`
/// and `Identity` added; the font's family name found among the kept,
/// where `unused`, a string of the font's that nothing the subset writes
/// names, is added; `Regular`, a standard string, found there; and a
/// registry and ordering of one string, added once.
#[test]
fn the_collections_strings_are_found_among_the_kept_or_added() {
    let font = named();
    let kept: [&[u8]; 3] = [b"001.000", b"Fixture Regular", b"Fixture"];
    let strings = |out: &[u8]| -> Vec<Vec<u8>> {
        let mut budget = Budget::default();
        let set = FontSet::read(out, &mut budget, ()).unwrap();
        set.strings().iter().map(<[u8]>::to_vec).collect()
    };
    // A collection, the strings it adds, and the SIDs of its registry and
    // ordering.
    type Case<'a> = (Collection<'a>, &'a [&'a [u8]], [u16; 2]);
    let cases: [Case<'_>; 4] = [
        (
            Collection::ADOBE_IDENTITY,
            &[b"Adobe", b"Identity"],
            [394, 395],
        ),
        (
            Collection::new(b"Fixture", b"unused", 3),
            &[b"unused"],
            [393, 394],
        ),
        (
            Collection::new(b"Regular", b"Fixture Regular", -1),
            &[],
            [388, 392],
        ),
        (
            Collection::new(b"Xyzzy", b"Xyzzy", 1),
            &[b"Xyzzy"],
            [394, 394],
        ),
    ];
    for (collection, added, sids) in cases {
        let keying = Keying::Cid {
            cids: Cids::Gid,
            collection,
        };
        let (out, _) = held_keyed(&font.data, &[1, 3], keying);
        assert_eq!(strings(&out), [&kept[..], added].concat());
        let (subset, _) = read(&out);
        let ros = subset.ros().unwrap();
        assert_eq!([ros.registry.get(), ros.ordering.get()], sids);
    }
}

/// The fixtures' subsets keyed by CIDs, their GIDs and a seeded map: each
/// glyph's program and each Subr INDEX the same bytes as the subset of the
/// same glyphs under the source's keying; and a subset of all of one's
/// glyphs under the source's keying is the same bytes. A `seac` asked is
/// refused, and counted.
#[test]
fn a_keying_by_cids_keeps_the_programs_and_a_subset_of_it_is_the_same() {
    let mut written = 0;
    let mut seacs = 0;
    for (name, data) in fixtures() {
        let (font, _) = read(&data);
        let count = font.glyph_count();
        let map = seeded_map(count, u16::MAX, count as u64);
        for set in sets(count as u16) {
            let (source, source_map) = subset_of(&font, &set);
            for cids in [Cids::Gid, Cids::Map(&map)] {
                let mut budget = Budget::default();
                let mut out = Vec::new();
                let made = font.subset(&set, keyed(cids), &mut budget, (), &mut out);
                let subset = match made {
                    Ok(subset) => subset,
                    Err(Error::Charstring {
                        why: Refusal::SeacInCidFont,
                        ..
                    }) => {
                        seacs += 1;
                        continue;
                    }
                    Err(error) => panic!("{name} {set:?}: {error}"),
                };
                let what = format!("{name} {set:?} {cids:?}");
                programs_alike((&source, &source_map), (&out, subset.glyphs()), &what);
                let (keyed, _) = read(&out);
                let all: Vec<u16> = (0..subset.glyph_count() as u16).collect();
                let (again, _) = subset_of(&keyed, &all);
                assert_eq!(again, out, "{what}: a subset of it");
                subset.release(&mut budget);
                written += 1;
            }
        }
    }
    // [`named`]'s whole set holds its `seac`, under each keying by CIDs.
    assert_eq!(seacs, 2);
    assert_eq!(written, 2 * 4 * fixtures().len() - seacs);
}

/// A keying by CIDs and its parts print what they are, a map by its
/// length.
#[test]
fn a_keyings_debug_gives_a_maps_length() {
    let map = [0, 3, 4];
    let keying = Keying::Cid {
        cids: Cids::Map(&map),
        collection: Collection::new(b"A", b"B", 2),
    };
    assert_eq!(
        format!("{keying:?}"),
        "Cid { cids: Map { len: 3 }, collection: Collection { registry: [65], ordering: [66], supplement: 2 } }"
    );
    assert_eq!(format!("{:?}", Cids::Gid), "Gid");
    let identity = Collection::ADOBE_IDENTITY;
    assert_eq!(
        (identity.registry, identity.ordering, identity.supplement),
        (b"Adobe".as_slice(), b"Identity".as_slice(), 0)
    );
}

/// A font's metrics, its matrices and its hints are kept under every
/// keying: a name-keyed font whose Top DICT has every entry that sizes or
/// slants its glyphs (a `FontMatrix` of reals, `ItalicAngle`, a real, the
/// underline's, `PaintType`, `StrokeWidth`, `IsFixedPitch`, `FontBBox`)
/// and whose Private DICT has every entry Table 23 gives, two of them
/// reals; and a CIDFont whose Top DICT has a `FontMatrix` and whose Font
/// DICTs have each one of its own, of reals, and a `PaintType`. Each
/// subset to one glyph, a few, half and all, under its own keying and by
/// CIDs, has each entry where it was, its bytes the source's: the Top
/// DICT's in the Top DICT (a name-keyed font's one Font DICT keyed by CIDs
/// holds its Private alone), each Font DICT's in the Font DICT of the
/// glyphs that take it, and each Private DICT entry in its Private DICT.
#[test]
fn a_fonts_metrics_matrices_and_hints_are_kept_under_every_keying() {
    use crate::fixture::{op, real};
    let reals = |numbers: &[&str], operator: D| -> Vec<u8> {
        let operands: Vec<Vec<u8>> = numbers.iter().map(|number| real(number)).collect();
        [operands.concat(), op(operator)].concat()
    };
    let mut named = Built::default();
    named.top.extend([
        entry(&[1], D::IsFixedPitch),
        reals(&["-12.5"], D::ItalicAngle),
        entry(&[-100], D::UnderlinePosition),
        entry(&[50], D::UnderlineThickness),
        entry(&[0], D::PaintType),
        entry(&[2], D::CharstringType),
        reals(
            &["0.001", "0", "0.000165", "0.001", "0", "0"],
            D::FontMatrix,
        ),
        entry(&[1, 2, 3], D::Xuid),
        entry(&[3], D::StrokeWidth),
    ]);
    named.private = vec![
        entry(&[-15, 15, 500, 15], D::BlueValues),
        entry(&[-250, 10], D::OtherBlues),
        entry(&[-15, 15, 500, 15], D::FamilyBlues),
        entry(&[-250, 10], D::FamilyOtherBlues),
        reals(&["0.0375"], D::BlueScale),
        entry(&[7], D::BlueShift),
        entry(&[1], D::BlueFuzz),
        entry(&[40], D::StdHw),
        entry(&[90], D::StdVw),
        entry(&[40, 5], D::StemSnapH),
        entry(&[90, -5], D::StemSnapV),
        entry(&[1], D::ForceBold),
        entry(&[1], D::LanguageGroup),
        reals(&["0.06"], D::ExpansionFactor),
        entry(&[0], D::InitialRandomSeed),
        entry(&[300], D::DefaultWidthX),
        entry(&[200], D::NominalWidthX),
    ];
    let stem = program(&[
        N(10),
        N(20),
        O(C::Hstem),
        N(0),
        N(0),
        O(C::Rmoveto),
        O(C::Endchar),
    ]);
    named.charstrings = vec![vec![14], stem.clone(), vec![14], stem.clone()];
    let mut cid = Built::cid();
    cid.top.extend([
        entry(&[1, 0, 0, 1, 0, 0], D::FontMatrix),
        reals(&["-9.5"], D::ItalicAngle),
        entry(&[-120], D::UnderlinePosition),
    ]);
    let matrices = [
        ["0.001", "0", "0", "0.001", "0", "0"],
        ["0.0005", "0", "0.0001", "0.0005", "0", "0"],
    ];
    let font_dicts = &mut cid.cid.as_mut().unwrap().font_dicts;
    for (fd, matrix) in font_dicts.iter_mut().zip(matrices) {
        fd.entries
            .extend([reals(&matrix, D::FontMatrix), entry(&[0], D::PaintType)]);
    }
    cid.charstrings = vec![vec![14], stem.clone(), stem, vec![14]];
    let top = [
        D::FontMatrix,
        D::ItalicAngle,
        D::UnderlinePosition,
        D::UnderlineThickness,
        D::PaintType,
        D::StrokeWidth,
        D::IsFixedPitch,
        D::FontBBox,
    ];
    // Glyph `gid`'s Private DICT's entries but `Subrs`, an offset, and the
    // subset's to write where it keeps a subroutine.
    fn private<'a>(font: &Font<'a>, gid: u16) -> BTreeMap<u16, &'a [u8]> {
        let fd = usize::from(font.fd_index(gid).unwrap());
        let mut entries = spans(font.private(fd).unwrap().dict());
        entries.remove(&D::Subrs.code());
        entries
    }
    // The `FontMatrix` of the Font DICT glyph `gid` takes.
    fn matrix<'a>(font: &Font<'a>, gid: u16) -> Option<&'a [u8]> {
        spans(font_dict(font, gid))
            .get(&D::FontMatrix.code())
            .copied()
    }
    let map = [0, 7, 3, 12];
    for built in [named.build(), cid.build()] {
        let (font, faults) = read(&built.data);
        assert_eq!(faults, []);
        let sources = spans(font.top_dict());
        let held = top
            .iter()
            .filter(|operator| sources.contains_key(&operator.code()));
        assert!(held.count() >= 3, "a fixture of matrices and metrics");
        for keying in [Keying::Source, keyed(Cids::Gid), keyed(Cids::Map(&map))] {
            for set in sets(4) {
                let (out, glyphs) = held_keyed(&built.data, &set, keying);
                let (subset, _) = read(&out);
                let written = spans(subset.top_dict());
                for operator in top {
                    let code = operator.code();
                    assert_eq!(written.get(&code), sources.get(&code), "{operator:?}");
                }
                for (new, &gid) in (0..).zip(&glyphs) {
                    assert_eq!(private(&subset, new), private(&font, gid), "{gid}");
                    if font.is_cid() {
                        assert!(matrix(&font, gid).is_some());
                        assert_eq!(matrix(&subset, new), matrix(&font, gid), "{gid}");
                    }
                }
            }
        }
    }
}
