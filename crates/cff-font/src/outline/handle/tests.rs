//! A font's handle: that it draws what its font draws, glyph for glyph, of
//! every seed and by either reading; that what it holds is charged before
//! it's made and given back; what it draws over data of another length and
//! over other bytes of the same length; and the glyph each `seac`
//! component code names by each reading, the note's held to Technical Note
//! #5176's Standard Encoding as typed here.

use core::mem::size_of;
use std::format;
use std::string::String;
use std::vec;
use std::vec::Vec;

use super::{Components, Kept, Outlines};
use crate::charstring::Glyph;
use crate::fixture::charstring::{self as cs, program, tokens};
use crate::fixture::{self, FontAt, charset_0, set_offset};
use crate::outline::tests::{Told, shaped};
use crate::{
    Budget, Error, Exhausted, Fault, Font, FontSet, Limits, Place, Reading, Refusal, Sid, Structure,
};

/// What a drawing gave: the glyph or the error, what the path was told, the
/// faults, and the work it took.
type Drawn = (Result<Glyph, Error>, Vec<String>, Vec<(Place, Fault)>, u64);

/// Glyph `gid` drawn by `font`, on a budget of `limits`.
fn by_font(font: &Font<'_>, gid: u16, limits: Limits) -> Drawn {
    let mut budget = Budget::new(limits);
    let (mut told, mut faults) = (Told::default(), Vec::new());
    let glyph = font.outline(gid, &mut told, &mut budget, &mut faults);
    (glyph, told.0, faults, budget.work_used())
}

/// Glyph `gid` drawn through `outlines` over `data`, on a budget of
/// `limits`: it holds no working memory, its path keeps its shape, and its
/// calls and its faults are no more than its work.
fn by_handle(outlines: &Outlines, data: &[u8], gid: u16, limits: Limits) -> Drawn {
    let mut budget = Budget::new(limits);
    let (mut told, mut faults) = (Told::default(), Vec::new());
    let glyph = outlines.draw(data, gid, &mut told, &mut budget, &mut faults);
    let work = budget.work_used();
    assert_eq!(budget.working_peak(), 0, "a drawing holds no memory");
    assert!(work <= limits.work, "{work} units of {}", limits.work);
    assert!(told.0.len() as u64 <= work, "{told:?} on {work} units");
    assert!(faults.len() as u64 <= work, "{faults:?} on {work} units");
    shaped(&told.0, glyph.is_ok());
    (glyph, told.0, faults, work)
}

/// The programs `texts` write, each as [`tokens`] reads it.
fn programs(texts: &[&str]) -> Vec<Vec<u8>> {
    texts.iter().map(|text| program(&tokens(text))).collect()
}

/// A name-keyed font of the charstrings `glyphs`, with `local` and `global`
/// subroutines, every INDEX with offsets of four bytes, which can say any
/// place.
fn wide(glyphs: &[&str], local: &[&str], global: &[&str]) -> FontAt {
    let mut font = cs::font(programs(glyphs), programs(local), programs(global));
    font.set.off_size = Some(4);
    font.build()
}

/// The handle of the first font of `data`, read by `reading`.
fn kept(data: &[u8], reading: Reading) -> Outlines {
    let mut budget = Budget::default();
    let set = FontSet::read(data, &mut budget, ()).unwrap();
    let font = set.font_as(0, reading, &mut budget, ()).unwrap();
    font.outlines(&mut budget).unwrap()
}

/// `calls`, each a `String`.
fn calls(calls: &[&str]) -> Vec<String> {
    calls.iter().map(|&call| call.into()).collect()
}

/// Every glyph of every font of every seed, and a GID past the last, is
/// drawn through the font's handle as the font draws it, by either
/// reading: the same glyph or error, path, faults and work, over a copy of
/// the data, the font gone. And the handle says of the font what the font
/// says.
#[test]
fn a_handle_draws_each_seed_as_its_font_does() {
    let limits = Limits::DEFAULT.with_work(200_000);
    let (mut fonts, mut glyphs, mut failed, mut told, mut faulted) = (0, 0, 0, 0, 0);
    for seed in crate::fuzz::seeds() {
        for reading in [Reading::Strict, Reading::Pdfium] {
            let mut budget = Budget::default();
            let Ok(set) = FontSet::read(&seed.data, &mut budget, ()) else {
                continue;
            };
            for index in 0..set.font_count() {
                let Ok(font) = set.font_as(index, reading, &mut budget, ()) else {
                    continue;
                };
                let outlines = font.outlines(&mut budget).unwrap();
                let count = font.glyph_count();
                assert_eq!(outlines.glyph_count(), count);
                assert_eq!(outlines.reading(), reading);
                assert_eq!(outlines.is_cid(), font.is_cid());
                let past = u16::try_from(count).unwrap_or(u16::MAX);
                let gids = || (0..past).chain([past, u16::MAX]);
                let mut own = Vec::new();
                for gid in gids() {
                    assert_eq!(outlines.fd_index(gid), font.fd_index(gid), "{}", seed.name);
                    own.push(by_font(&font, gid, limits));
                }
                font.release(&mut budget);
                let copy = seed.data.clone();
                for (gid, own) in gids().zip(own) {
                    let drawn = by_handle(&outlines, &copy, gid, limits);
                    assert_eq!(drawn, own, "{} glyph {gid} by {reading:?}", seed.name);
                    glyphs += 1;
                    failed += usize::from(drawn.0.is_err());
                    told += drawn.1.len();
                    faulted += usize::from(!drawn.2.is_empty());
                }
                outlines.release(&mut budget);
                assert_eq!(budget.working_used(), 0, "{}", seed.name);
                fonts += 1;
            }
        }
    }
    let counted = format!("{fonts} fonts, {glyphs} glyphs, {failed} failed");
    let counted = format!("{counted}, {told} calls, {faulted} faulted");
    assert!(fonts >= 200 && glyphs >= 2000, "{counted}");
    assert!(failed >= 200 && told >= 1000 && faulted >= 50, "{counted}");
}

/// What a handle holds is charged before it's made, the work first: a
/// budget of exactly its work and its memory makes it, one unit or one
/// byte short of either refuses with nothing held, and its release gives
/// back what it holds. A CIDFont's is its table of codes, an entry a Font
/// DICT and a byte a glyph; a name-keyed font's its table and one entry.
#[test]
fn what_a_handle_holds_is_charged_before_it_is_made_and_given_back() {
    let glyphs = || vec![vec![14]; 7];
    let cid = cs::cid_font(glyphs(), vec![], vec![]).build();
    let named = cs::font(glyphs(), vec![], vec![]).build();
    for (data, fds, rows) in [(&cid.data, 2, 7), (&named.data, 1, 0)] {
        let mut budget = Budget::default();
        let set = FontSet::read(data, &mut budget, ()).unwrap();
        let font = set.font(0, &mut budget, ()).unwrap();
        let held = size_of::<Components>() + fds * size_of::<Kept>() + rows;
        let work = 256 + fds as u64 + rows as u64;
        let exact = Limits::DEFAULT.with_work(work).with_working(held);
        let refused = |budget: &mut Budget| match font.outlines(budget) {
            Err(Error::Exhausted(short)) => short,
            other => panic!("{other:?}"),
        };

        let mut budget = Budget::new(exact);
        let outlines = font.outlines(&mut budget).unwrap();
        assert_eq!(outlines.held(), held);
        assert_eq!((budget.work_used(), budget.working_used()), (work, held));
        assert_eq!(budget.working_peak(), held);
        outlines.release(&mut budget);
        assert_eq!(budget.working_used(), 0);

        let mut budget = Budget::new(exact.with_working(held - 1));
        let short = Exhausted::Working {
            used: 0,
            requested: held,
            limit: held - 1,
        };
        assert_eq!(refused(&mut budget), short);
        assert_eq!((budget.working_used(), budget.working_peak()), (0, 0));

        let mut budget = Budget::new(exact.with_work(work - 1));
        let short = Exhausted::Work {
            used: 0,
            requested: work,
            limit: work - 1,
        };
        assert_eq!(refused(&mut budget), short);
        assert_eq!((budget.working_used(), budget.working_peak()), (0, 0));
    }
}

/// A handle's `Debug` gives its places and its tables, the table of a byte
/// a glyph by its length: as long for a CIDFont of 3,000 glyphs as for one
/// of 30, but for the digits of its numbers.
#[test]
fn a_handles_debug_gives_its_glyphs_table_by_its_length() {
    let text = |glyphs: usize| {
        let built = cs::cid_font(vec![vec![14]; glyphs], vec![], vec![]).build();
        let outlines = kept(&built.data, Reading::Strict);
        assert_eq!(outlines.fd_index(1), Some(1));
        let text = format!("{outlines:?}");
        assert!(text.contains(&format!("fds: {glyphs} rows")), "{text}");
        assert!(text.starts_with("Outlines { len: "), "{text}");
        text
    };
    let (small, large) = (text(30), text(3000));
    assert!(large.len() < small.len() + 40, "{} bytes", large.len());
}

/// Data of another length than the font's is refused before anything is
/// charged, told or drawn: shorter by a byte, longer by one, and none.
#[test]
fn data_of_another_length_is_refused() {
    let built = wide(&["endchar", "1 2 rmoveto 3 hlineto endchar"], &[], &[]);
    let outlines = kept(&built.data, Reading::Strict);
    let len = built.data.len();
    let longer = [&built.data[..], &[14]].concat();
    let others = [
        (&built.data[..len - 1], len - 1),
        (&longer[..], len + 1),
        (&[][..], 0),
    ];
    for (data, found) in others {
        let drawn = by_handle(&outlines, data, 1, Limits::DEFAULT);
        let expected = len;
        let other = Error::OtherData { expected, found };
        assert_eq!(drawn, (Err(other), vec![], vec![], 0));
    }
    let drawn = by_handle(&outlines, &built.data, 1, Limits::DEFAULT);
    assert_eq!(drawn.1, ["M 1 2", "L 4 2", "Z"]);
}

/// Over other bytes of the font's length, a glyph whose offsets in the
/// CharStrings INDEX no longer give bytes of the data is an error, placed
/// at the first of the two with the glyph, never a glyph of no path: an
/// end past the data, a beginning past its end, and an end as far as an
/// offset says. A `seac`'s component's is the same error, the component's,
/// after what was drawn before it. A glyph whose offsets still give bytes
/// draws what they say.
#[test]
fn a_glyph_that_no_longer_lies_in_the_data_is_truncated() {
    let glyphs = [
        "endchar",
        "1 2 rmoveto 3 hlineto 0 0 33 34 endchar",
        "5 hmoveto 6 vlineto endchar",
        "7 vmoveto 8 hlineto endchar",
    ];
    let built = wide(&glyphs, &[], &[]);
    let outlines = kept(&built.data, Reading::Strict);
    let at = &built.charstrings;
    let truncated = |gid: u16| {
        let place = Place::new(Structure::CharStringsIndex, at.offsets[usize::from(gid)]);
        Error::Truncated {
            place: place.with_glyph(gid),
        }
    };
    let draw = |data: &[u8], gid: u16| {
        let (glyph, told, ..) = by_handle(&outlines, data, gid, Limits::DEFAULT);
        (glyph.map(|_| ()), told)
    };
    let whole = calls(&[
        "M 1 2", "L 4 2", "Z", "M 5 0", "L 5 6", "Z", "M 0 7", "L 8 7", "Z",
    ]);
    assert_eq!(draw(&built.data, 1), (Ok(()), whole.clone()));
    let len = u32::try_from(built.data.len()).unwrap();

    // Glyph 2's end past the data: glyph 2 is gone, alone and as the
    // `seac`'s base, and glyph 3, which begins there, with it.
    let mut data = built.data.clone();
    set_offset(&mut data, at, 3, len);
    for gid in [2, 3] {
        assert_eq!(draw(&data, gid), (Err(truncated(gid)), vec![]));
    }
    assert_eq!(draw(&data, 1), (Err(truncated(2)), whole[..3].to_vec()));
    assert_eq!(draw(&data, 0), (Ok(()), vec![]));

    // Glyph 2's beginning where glyph 3 ends, past its own end: glyph 2's
    // offsets are out of order. Glyph 1, which ends there, is more bytes,
    // which draw what they say to its `endchar`, and glyph 3 is as it was.
    let mut data = built.data.clone();
    let end = data[at.offsets[4]..][..4].try_into().unwrap();
    set_offset(&mut data, at, 2, u32::from_be_bytes(end));
    assert_eq!(draw(&data, 2), (Err(truncated(2)), vec![]));
    assert_eq!(draw(&data, 1), (Err(truncated(2)), whole[..3].to_vec()));
    assert_eq!(draw(&data, 3), (Ok(()), whole[6..].to_vec()));

    // The last offset as far as an offset says: the last glyph is gone,
    // alone and as the accent, after the `seac`'s own path and its base's.
    let mut data = built.data.clone();
    set_offset(&mut data, at, 4, u32::MAX);
    assert_eq!(draw(&data, 3), (Err(truncated(3)), vec![]));
    assert_eq!(draw(&data, 1), (Err(truncated(3)), whole[..6].to_vec()));
}

/// Over other bytes of the font's length, a subroutine whose offsets no
/// longer give bytes of the data is one the font hasn't, refused at the
/// call: a local one and a global one, each with an end past the data, a
/// beginning past its end, and an end before its beginning.
#[test]
fn a_subroutine_that_no_longer_lies_in_the_data_is_one_the_font_hasnt() {
    let glyphs = [
        "endchar",
        "1 2 rmoveto -107 callsubr endchar",
        "-107 callgsubr endchar",
    ];
    let built = wide(&glyphs, &["3 hlineto return"], &["4 vmoveto return"]);
    let outlines = kept(&built.data, Reading::Strict);
    let whole = |gid| by_handle(&outlines, &built.data, gid, Limits::DEFAULT);
    assert_eq!(whole(1).1, ["M 1 2", "L 4 2", "Z"]);
    assert_eq!(whole(2).1, ["M 0 4", "Z"]);
    let refused = |gid: u16, offset: usize| {
        let at = built.charstrings.objects[usize::from(gid)] + offset;
        let place = Place::new(Structure::CharStringsIndex, at);
        Error::Charstring {
            glyph: gid,
            subr: None,
            place: place.with_glyph(gid),
            why: Refusal::NoSuchSubr { number: -107 },
        }
    };
    let subrs = [
        (built.subrs.as_ref().unwrap(), 1, 4, calls(&["M 1 2"])),
        (&built.set.global_subrs, 2, 1, vec![]),
    ];
    for (at, gid, call, told) in subrs {
        for (i, value) in [(1, u32::MAX), (0, u32::MAX - 1), (1, 0)] {
            let mut data = built.data.clone();
            set_offset(&mut data, at, i, value);
            let drawn = by_handle(&outlines, &data, gid, Limits::DEFAULT);
            assert_eq!((drawn.0, drawn.1), (Err(refused(gid, call)), told.clone()));
        }
    }
}

/// Over the font's data with any one byte changed, to each of four values,
/// every glyph is drawn or refused within its budget, with a path of the
/// shape every drawing keeps: a name-keyed font with subroutines and a
/// `seac`, and a CIDFont.
#[test]
fn a_handle_draws_within_its_bounds_over_bytes_that_changed() {
    let glyphs = [
        "endchar",
        "77 1 2 rmoveto -107 callsubr 0 0 33 34 endchar",
        "5 hmoveto -107 callgsubr endchar",
        "1 2 hstemhm hintmask #80 7 vmoveto 8 hlineto 1 2 3 4 5 6 rrcurveto endchar",
    ];
    let (local, global) = (["3 hlineto return"], ["4 vlineto return"]);
    let named = wide(&glyphs, &local, &global);
    let cid = cs::cid_font(programs(&glyphs), programs(&local), programs(&global)).build();
    let limits = Limits::DEFAULT.with_work(5000);
    let (mut drawn, mut failed) = (0, 0);
    for built in [named, cid] {
        let outlines = kept(&built.data, Reading::Strict);
        let mut data = built.data.clone();
        for at in 0..data.len() {
            let byte = data[at];
            for other in [0, 0xFF, byte ^ 1, byte ^ 0x80] {
                data[at] = other;
                for gid in 0..=4 {
                    let (glyph, ..) = by_handle(&outlines, &data, gid, limits);
                    drawn += usize::from(glyph.is_ok());
                    failed += usize::from(glyph.is_err());
                }
            }
            data[at] = byte;
        }
        assert_eq!(data, built.data);
    }
    assert!(
        drawn >= 2000 && failed >= 500,
        "{drawn} drawn, {failed} failed"
    );
}

/// The SID the Standard Encoding gives `code`, typed from Technical Note
/// #5176's Appendix B ("Standard Encoding (code / SID / name)") as the runs
/// of codes it gives names in order: 0, `.notdef`'s, for a code it doesn't
/// encode.
fn standard(code: u8) -> u16 {
    // The first code and the last of a run, and the first's SID.
    const RUNS: [(u8, u8, u16); 14] = [
        (32, 126, 1),    // space to asciitilde
        (161, 175, 96),  // exclamdown to fl
        (177, 180, 111), // endash to periodcentered
        (182, 189, 115), // paragraph to perthousand
        (191, 191, 123), // questiondown
        (193, 200, 124), // grave to dieresis
        (202, 203, 132), // ring, cedilla
        (205, 208, 134), // hungarumlaut to emdash
        (225, 225, 138), // AE
        (227, 227, 139), // ordfeminine
        (232, 235, 140), // Lslash to ordmasculine
        (241, 241, 144), // ae
        (245, 245, 145), // dotlessi
        (248, 251, 146), // lslash to germandbls
    ];
    let run = (RUNS.iter()).find(|&&(first, last, _)| (first..=last).contains(&code));
    run.map_or(0, |&(first, _, sid)| sid + u16::from(code - first))
}

/// A name-keyed font of 152 glyphs whose charset gives glyph `g`, of 1 to
/// 149, SID `150 - g`, the Standard Encoding's names backwards; glyph 150
/// `space` again, SID 1, which glyph 149 has; and glyph 151 a name of the
/// font's own, SID 391.
fn backwards() -> FontAt {
    let sids: Vec<u16> = (1..=149).rev().chain([1, 391]).collect();
    let font = fixture::Font {
        charset: Some(charset_0(&sids)),
        ..cs::font(vec![vec![14]; 152], vec![], vec![])
    };
    font.build()
}

/// The note's table, a font read strictly: each of the 256 codes names the
/// glyph of the name Appendix B gives it, the first glyph of a name two
/// have, and none where the Standard Encoding doesn't encode it, 107 of
/// them. A name the charset hasn't names none, and a CIDFont's code names
/// none at all.
#[test]
fn the_strict_table_is_the_notes_for_all_256_codes() {
    let outlines = kept(&backwards().data, Reading::Strict);
    assert_eq!(outlines.reading(), Reading::Strict);
    let mut unencoded = 0;
    for code in 0..=u8::MAX {
        let sid = standard(code);
        let encoded = crate::PredefinedEncoding::Standard.sid(code);
        assert_eq!(encoded, Sid::new(sid), "code {code}");
        let glyph = (sid != 0).then(|| 150 - sid);
        assert_eq!(outlines.component(code), glyph, "code {code}");
        unencoded += usize::from(sid == 0);
    }
    assert_eq!(unencoded, 107);
    assert_eq!(outlines.component(32), Some(149));
    // The default's charset, ISOAdobe: each glyph its SID, of the three
    // the font has.
    let three = cs::font(vec![vec![14]; 3], vec![], vec![]).build();
    let outlines = kept(&three.data, Reading::Strict);
    let named: Vec<_> = (30..36).map(|code| outlines.component(code)).collect();
    assert_eq!(named, [None, None, Some(1), Some(2), None, None]);
    let cid = cs::cid_font(vec![vec![14]; 200], vec![], vec![]).build();
    let outlines = kept(&cid.data, Reading::Strict);
    assert!(outlines.is_cid());
    assert!((0..=u8::MAX).all(|code| outlines.component(code).is_none()));
}

/// PDFium's table, a font read by [`Reading::Pdfium`]: a name-keyed font's
/// code names the first glyph of its name as the note's does, and one the
/// Standard Encoding doesn't encode names glyph 0, `.notdef`; a name the
/// charset hasn't names none. A CIDFont's code names the glyph whose CID
/// is the SID of the code's name, glyph 0 for a code that isn't encoded,
/// and none where no glyph has that CID.
#[test]
fn the_pdfium_table_is_pdfiums_for_all_256_codes() {
    let outlines = kept(&backwards().data, Reading::Pdfium);
    assert_eq!(outlines.reading(), Reading::Pdfium);
    for code in 0..=u8::MAX {
        let sid = standard(code);
        let glyph = if sid == 0 { 0 } else { 150 - sid };
        assert_eq!(outlines.component(code), Some(glyph), "code {code}");
    }
    let three = cs::font(vec![vec![14]; 3], vec![], vec![]).build();
    let outlines = kept(&three.data, Reading::Pdfium);
    let named: Vec<_> = (30..36).map(|code| outlines.component(code)).collect();
    assert_eq!(named, [Some(0), Some(0), Some(1), Some(2), None, None]);

    // A CIDFont of four glyphs, CIDs 0, 34, 2 and 1: `A`, 65, is SID 34;
    // `exclam`, 33, SID 2; `space`, 32, SID 1; and `quotedbl`, 34, SID 3.
    let font = fixture::Font {
        charset: Some(charset_0(&[34, 2, 1])),
        top: vec![
            fixture::entry(&[391, 392, 0], crate::dict::Operator::Ros),
            fixture::entry(&[35], crate::dict::Operator::CidCount),
        ],
        ..cs::cid_font(vec![vec![14]; 4], vec![], vec![])
    };
    let mut budget = Budget::default();
    let data = font.build().data;
    let set = FontSet::read(&data, &mut budget, ()).unwrap();
    let mut faults: Vec<(Place, Fault)> = Vec::new();
    let read = set.font_as(0, Reading::Pdfium, &mut budget, &mut faults);
    let outlines = read.unwrap().outlines(&mut budget).unwrap();
    assert_eq!(faults, []);
    assert!(outlines.is_cid());
    let named = [65, 33, 32, 34, 0, 201].map(|code| outlines.component(code));
    assert_eq!(named, [Some(1), Some(2), Some(3), None, Some(0), Some(0)]);
}

/// A drawing finds a `seac`'s components by its font's reading, as the
/// handle's table has them: by the note's, a code the Standard Encoding
/// doesn't encode is refused, and a CIDFont's `seac`; by PDFium's, the
/// first is glyph 0 and the second's codes name glyphs by CID, each read
/// past with a fault. An encoded code's glyph is the same by both. The
/// analysis is the note's under either.
#[test]
fn a_drawing_finds_a_seacs_components_by_its_fonts_reading() {
    let refusal = |drawn: Drawn| match drawn.0 {
        Err(Error::Charstring { why, .. }) => why,
        other => panic!("{other:?}"),
    };
    let glyphs = [
        "endchar",
        "0 0 33 34 endchar",
        "5 hmoveto 6 vlineto endchar",
        "7 vmoveto 8 hlineto endchar",
        "0 0 33 0 endchar",
    ];
    let built = wide(&glyphs, &[], &[]);
    let cid = cs::cid_font(programs(&glyphs), vec![], vec![]).build();
    let both = ["M 5 0", "L 5 6", "Z", "M 0 7", "L 8 7", "Z"];
    let code = crate::charstring::Fixed::from_i16(0);
    let kinds = |drawn: &Drawn| drawn.2.iter().map(|&(_, fault)| fault).collect::<Vec<_>>();
    for reading in [Reading::Strict, Reading::Pdfium] {
        let pdfium = reading == Reading::Pdfium;
        let outlines = kept(&built.data, reading);
        let drawn = by_handle(&outlines, &built.data, 1, Limits::DEFAULT);
        assert_eq!((&drawn.1[..], &drawn.2[..]), (&calls(&both)[..], &[][..]));
        let unencoded = by_handle(&outlines, &built.data, 4, Limits::DEFAULT);
        let why = Refusal::SeacCode { code };
        match pdfium {
            // The base, and glyph 0, which draws nothing.
            true => {
                assert_eq!(kinds(&unencoded), [Fault::ReadPast(why)]);
                assert_eq!(unencoded.1, both[..3]);
                let components = unencoded.0.unwrap().components().unwrap();
                assert_eq!((components.base, components.accent), (2, 0));
            }
            false => assert_eq!(refusal(unencoded), why),
        }
        assert_eq!(outlines.component(0), pdfium.then_some(0));

        let outlines = kept(&cid.data, reading);
        let drawn = by_handle(&outlines, &cid.data, 1, Limits::DEFAULT);
        let why = Refusal::SeacInCidFont;
        match pdfium {
            // `exclam` is SID 2 and `quotedbl` SID 3: the glyphs of those
            // CIDs.
            true => {
                assert_eq!(kinds(&drawn), [Fault::ReadPast(why)]);
                assert_eq!(drawn.1, both);
            }
            false => assert_eq!(refusal(drawn), why),
        }
        assert_eq!(outlines.component(33), pdfium.then_some(2));

        // The analysis, and so a closure and a subset, is the note's.
        for (data, gid, why) in [
            (&built.data, 4, Refusal::SeacCode { code }),
            (&cid.data, 1, Refusal::SeacInCidFont),
        ] {
            let mut budget = Budget::default();
            let set = FontSet::read(data, &mut budget, ()).unwrap();
            let font = set.font_as(0, reading, &mut budget, ()).unwrap();
            let analysed = font.glyph(gid, &mut budget, ());
            assert!(matches!(analysed, Err(Error::Charstring { why: w, .. }) if w == why));
        }
    }
}
