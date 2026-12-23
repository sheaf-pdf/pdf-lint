//! A font's read as PDFium opens it ([`Reading::Pdfium`]), as of
//! chromium/8152: each rule it refuses a font by where PDFium loads no
//! program, and each it reads one on by where PDFium draws, held to its
//! shape; and a font it reads on held to every lookup and to its subset.

use std::vec;
use std::vec::Vec;

use crate::dict::Operator;
use crate::fixture::{self, Font as Built, FontDict, Set, entry, op};
use crate::{Budget, Error, Fault, Font, FontSet, Keying, Malformed, Place, Reading, Structure};

/// A format 3 FDSelect's ranges, each its first GID and its Font DICT.
type Ranges = &'static [(u16, u8)];

/// What a read of font 0 gives: the font or its error, and its faults.
type Read<'a> = (Result<Font<'a>, Error>, Vec<(Place, Fault)>);

/// Reads font 0 of `data` by `reading`, with the font's faults, the set's
/// aside.
fn read(data: &[u8], reading: Reading) -> Read<'_> {
    let mut budget = Budget::default();
    let set = FontSet::read(data, &mut budget, ()).unwrap();
    let mut faults = Vec::new();
    let font = set.font_as(0, reading, &mut budget, &mut faults);
    if let Ok(font) = &font {
        // What the read holds is what it charged.
        assert_eq!(budget.working_used(), font.held());
    }
    (font, faults)
}

/// The faults alone, of a font the reading reads.
fn told(data: &[u8], reading: Reading) -> Vec<Fault> {
    let (font, faults) = read(data, reading);
    let _ = font.unwrap();
    faults.into_iter().map(|(_, fault)| fault).collect()
}

/// A CIDFont of the fixture's, changed.
fn cid(change: impl Fn(&mut fixture::Cid)) -> Built {
    let mut font = Built::cid();
    change(font.cid.as_mut().unwrap());
    font
}

/// Each lookup of `font` is `twin`'s, a font of the same glyphs read without
/// the damage: its glyphs, each one's name or CID, its Font DICT and Private
/// DICT's widths, what its charstring is read as, and each code's glyph.
fn alike(font: &Font<'_>, twin: &Font<'_>) {
    assert_eq!(font.glyph_count(), twin.glyph_count());
    assert_eq!(font.is_cid(), twin.is_cid());
    let mut budget = Budget::default();
    // Past the last glyph too.
    for gid in 0..=font.glyph_count() as u16 {
        assert_eq!(font.charset().sid(gid), twin.charset().sid(gid));
        assert_eq!(font.charset().cid(gid), twin.charset().cid(gid));
        assert_eq!(font.glyph_name(gid), twin.glyph_name(gid));
        assert_eq!(font.fd_index(gid), twin.fd_index(gid));
        let widths = |font: &Font<'_>| {
            let private = font.private_for(gid)?;
            Some((private.default_width_x(), private.nominal_width_x()))
        };
        assert_eq!(widths(font), widths(twin));
        assert_eq!(
            widths(font).is_some(),
            usize::from(gid) < font.glyph_count()
        );
        let glyph = font.glyph(gid, &mut budget, ());
        assert_eq!(glyph, twin.glyph(gid, &mut budget, ()));
        assert_eq!(glyph.is_ok(), usize::from(gid) < font.glyph_count());
    }
    for code in 0..=u8::MAX {
        let gid = |font: &Font<'_>| font.encoding().map(|encoding| encoding.gid(code));
        assert_eq!(gid(font), gid(twin));
    }
}

/// The subset of every glyph of `font`, keyed as its source is: read by the
/// strict reading with no fault of a font's read.
fn subset(font: &Font<'_>) -> Vec<u8> {
    let glyphs: Vec<u16> = (0..font.glyph_count() as u16).collect();
    let mut budget = Budget::default();
    let mut out = Vec::new();
    let _ = (font.subset(&glyphs, Keying::Source, &mut budget, (), &mut out)).unwrap();
    let (read, faults) = read(&out, Reading::Strict);
    assert_eq!(read.unwrap().glyph_count(), glyphs.len());
    assert_eq!(faults, []);
    out
}

/// Data whose header's offSize is past 4 is refused by PDFium's reading at
/// the field; to 4, and 0, it's read by both, as no field is sized by it.
#[test]
fn a_headers_offsize_past_4_is_refused_by_pdfiums_reading() {
    for offset_size in [0, 1, 4, 5, 27, 255] {
        let built = Built {
            set: Set {
                offset_size: Some(offset_size),
                ..Built::default().set
            },
            ..Built::default()
        }
        .build();
        let (strict, _) = read(&built.data, Reading::Strict);
        let _ = strict.unwrap();
        let (pdfium, faults) = read(&built.data, Reading::Pdfium);
        match offset_size {
            0..=4 => {
                let _ = pdfium.unwrap();
            }
            _ => {
                let place = Place::new(Structure::Header, 3);
                let why = Malformed::OffsetSize(offset_size);
                assert_eq!(pdfium.unwrap_err(), Error::Malformed { place, why });
            }
        }
        assert_eq!(faults, []);
    }
}

/// An entry short of the operands PDFium reads it with refuses the font by
/// PDFium's reading whichever DICT it's in: the Top DICT, a name-keyed
/// font's Private DICT, a CIDFont's Font DICT or its Private DICT, used by
/// a glyph or not. The strict reading sets the entry aside and reads on.
#[test]
fn a_short_entry_refuses_the_font_whichever_dict_has_it() {
    let default = Built::default();
    let top = Built {
        top: [vec![op(Operator::Version)], default.top.clone()].concat(),
        ..Built::default()
    };
    let private = Built {
        private: [vec![op(Operator::StdHw)], default.private.clone()].concat(),
        ..Built::default()
    };
    // The second Font DICT, which the last two glyphs take; and with every
    // glyph given the first.
    let font_dict = |cid: &mut fixture::Cid| {
        cid.font_dicts[1].entries.insert(0, op(Operator::FontName));
    };
    let font_private = |cid: &mut fixture::Cid| {
        cid.font_dicts[1].private.insert(0, op(Operator::StdVw));
    };
    let unused = |cid: &mut fixture::Cid| {
        font_dict(cid);
        cid.fd_select = Some(fixture::fd_select_0(&[0, 0, 0, 0]));
    };
    let cases = [
        (top, Structure::TopDictIndex, Operator::Version),
        (private, Structure::PrivateDict, Operator::StdHw),
        (cid(font_dict), Structure::FontDictIndex, Operator::FontName),
        (cid(font_private), Structure::PrivateDict, Operator::StdVw),
        (cid(unused), Structure::FontDictIndex, Operator::FontName),
    ];
    for (built, structure, operator) in cases {
        let data = built.build().data;
        let strict = told(&data, Reading::Strict);
        assert!(strict.contains(&Fault::Operands(operator)), "{strict:?}");
        let (pdfium, faults) = read(&data, Reading::Pdfium);
        let Err(Error::Operands {
            place,
            operator: code,
            operands: 0,
            takes: 1,
        }) = pdfium
        else {
            panic!("{operator:?}: {pdfium:?}");
        };
        assert_eq!((place.structure, code), (structure, operator.code()));
        // The DICT's entries' faults, told before it's refused.
        let faults: Vec<Fault> = faults.into_iter().map(|(_, fault)| fault).collect();
        assert_eq!(faults, [Fault::Operands(operator)]);
    }
}

/// PDFium reads none of the Font DICTs of a CIDFont with more than 256, so
/// its rules for a DICT aren't held to them, nor to their Private DICTs:
/// PDFium's reading reads such a font as the strict one does. With 256, the
/// most it reads, a short entry in any refuses the font.
#[test]
fn the_font_dicts_of_a_font_with_more_than_256_arent_held_to_pdfiums_rules() {
    let many = |count: usize, change: fn(&mut FontDict)| {
        cid(|cid| {
            cid.font_dicts = vec![FontDict::of(Vec::new(), Vec::new()); count];
            change(&mut cid.font_dicts[200]);
            cid.fd_select = Some(fixture::fd_select_0(&[0, 1, 1, 0]));
        })
        .build()
        .data
    };
    let changes: [fn(&mut FontDict); 3] = [
        |font_dict| font_dict.entries.push(op(Operator::FontName)),
        |font_dict| font_dict.private.push(op(Operator::StdVw)),
        // Its last byte an escape: it gives no Private DICT.
        |font_dict| {
            font_dict.private_entry = false;
            font_dict.entries.push(vec![12]);
        },
    ];
    for change in changes {
        let data = many(257, change);
        let strict = told(&data, Reading::Strict);
        assert_eq!(strict[0], Fault::FontDicts { count: 257 });
        assert_eq!(told(&data, Reading::Pdfium), strict);
        let data = many(256, change);
        let (pdfium, _) = read(&data, Reading::Pdfium);
        let refused = match pdfium.unwrap_err() {
            Error::Operands { .. } => true,
            Error::Malformed { why, .. } => why == Malformed::Escape,
            _ => false,
        };
        assert!(refused);
    }
}

/// A CIDFont with no FDSelect is refused by PDFium's reading, of one Font
/// DICT as of more; the strict reading gives the glyphs of a font of one
/// its Font DICT.
#[test]
fn a_cid_font_with_no_fdselect_is_refused_by_pdfiums_reading() {
    for font_dicts in [1, 2] {
        let data = cid(|cid| {
            cid.font_dicts.truncate(font_dicts);
            cid.fd_select = None;
        })
        .build()
        .data;
        let (pdfium, faults) = read(&data, Reading::Pdfium);
        let operator = Operator::FdSelect;
        assert_eq!(pdfium.unwrap_err(), Error::Missing { operator });
        assert_eq!(faults, []);
        let (strict, faults) = read(&data, Reading::Strict);
        match font_dicts {
            1 => {
                let _ = strict.unwrap();
                assert_eq!(faults.len(), 1);
                assert_eq!(faults[0].1, Fault::NoFdSelect);
            }
            _ => assert_eq!(strict.unwrap_err(), Error::Missing { operator }),
        }
    }
}

/// A name-keyed font of three glyphs with an encoding of its own and local
/// subrs, with `first` before its Top DICT's entries.
fn keyed(first: Vec<Vec<u8>>) -> Built {
    let default = Built::default();
    Built {
        top: [first, default.top.clone()].concat(),
        // `rmoveto`, a call of the first local subr, and `endchar`; plain.
        charstrings: vec![
            vec![14],
            vec![239, 239, 21, 32, 10, 14],
            vec![239, 239, 21, 239, 239, 5, 14],
        ],
        // 100 `hlineto`, `return`.
        subrs: vec![vec![239, 6, 11]],
        charset: Some(fixture::charset_0(&[34, 35])),
        encoding: Some(fixture::encoding_0(&[0x41, 0x42])),
        ..default
    }
}

/// A synthetic font is read by PDFium's reading by its own entries,
/// whatever its `SyntheticBase` entry has, told at the entry: each lookup
/// is that of the font without the entry, and so is its subset, byte for
/// byte, which doesn't write the entry. An entry of no operand is short
/// of what PDFium reads it with; and the strict reading refuses each.
#[test]
fn a_synthetic_font_is_read_by_its_own_entries_by_pdfiums_reading() {
    let twin = keyed(Vec::new()).build().data;
    let (twin, _) = read(&twin, Reading::Pdfium);
    let twin = twin.unwrap();
    let real = [fixture::real("1.5"), op(Operator::SyntheticBase)].concat();
    let entries = [
        (entry(&[0], Operator::SyntheticBase), Some(0), vec![]),
        (entry(&[5], Operator::SyntheticBase), Some(5), vec![]),
        // Set aside for what it has, and synthetic still.
        (
            entry(&[0, 1], Operator::SyntheticBase),
            None,
            vec![Fault::Operands(Operator::SyntheticBase)],
        ),
        (real, None, vec![Fault::Operands(Operator::SyntheticBase)]),
    ];
    for (entry, base, aside) in entries {
        let built = keyed(vec![entry]).build();
        let (strict, faults) = read(&built.data, Reading::Strict);
        assert_eq!(strict.unwrap_err(), Error::Synthetic { base });
        let strict_faults: Vec<Fault> = faults.into_iter().map(|(_, fault)| fault).collect();
        assert_eq!(strict_faults, aside);
        let (font, faults) = read(&built.data, Reading::Pdfium);
        let font = font.unwrap();
        let place = Place::new(Structure::TopDictIndex, built.top);
        assert_eq!(faults.last(), Some(&(place, Fault::Synthetic)));
        assert_eq!(faults.len(), aside.len() + 1);
        alike(&font, &twin);
        let written = subset(&font);
        assert_eq!(written, subset(&twin));
        assert_eq!(told(&written, Reading::Pdfium), []);
    }
    let none = keyed(vec![op(Operator::SyntheticBase)]).build().data;
    let (pdfium, _) = read(&none, Reading::Pdfium);
    assert!(matches!(pdfium, Err(Error::Operands { takes: 1, .. })));
    // A CIDFont's too.
    let mut synthetic = Built::cid();
    synthetic.top.push(entry(&[0], Operator::SyntheticBase));
    let data = synthetic.build().data;
    let (font, _) = read(&data, Reading::Pdfium);
    let twin = Built::cid().build().data;
    let (twin, _) = read(&twin, Reading::Pdfium);
    alike(&font.unwrap(), &twin.unwrap());
}

/// The glyphs before a format 3 FDSelect's first range take the first Font
/// DICT by PDFium's reading, told at the range: each lookup is that of the
/// font whose first range begins at glyph 0 with that Font DICT, and so is
/// its subset, byte for byte. The first range may be past the font's
/// glyphs. What else is wrong with the FDSelect is refused as it was; and
/// the strict reading refuses each.
#[test]
fn the_glyphs_before_an_fdselects_first_range_take_the_first_font_dict() {
    let select = |ranges: &[(u16, u8)], sentinel: u16| {
        let select = fixture::fd_select_3(ranges, sentinel);
        cid(|cid| cid.fd_select = Some(select.clone())).build()
    };
    let cases: [(Ranges, u16, Ranges, [u8; 4]); 5] = [
        (&[(1, 1)], 4, &[(0, 0), (1, 1)], [0, 1, 1, 1]),
        (&[(2, 1)], 4, &[(0, 0), (2, 1)], [0, 0, 1, 1]),
        (
            &[(1, 1), (3, 0)],
            4,
            &[(0, 0), (1, 1), (3, 0)],
            [0, 1, 1, 0],
        ),
        // At the last glyph's end, and past it: no glyph is in the range.
        (&[(4, 1)], 4, &[(0, 0)], [0; 4]),
        (&[(9, 1)], 9, &[(0, 0)], [0; 4]),
    ];
    for (ranges, sentinel, whole, fds) in cases {
        let built = select(ranges, sentinel);
        let (strict, _) = read(&built.data, Reading::Strict);
        let first = Place::new(Structure::FdSelect, built.fd_select.unwrap() + 3);
        let why = Malformed::FirstRange(ranges[0].0);
        assert_eq!(strict.unwrap_err(), Error::Malformed { place: first, why });
        let (font, faults) = read(&built.data, Reading::Pdfium);
        let font = font.unwrap();
        assert_eq!(faults[0], (first, Fault::FirstRange(ranges[0].0)));
        let read_fds: Vec<Option<u8>> = (0..5).map(|gid| font.fd_index(gid)).collect();
        let expected: Vec<Option<u8>> = fds.iter().map(|&fd| Some(fd)).chain([None]).collect();
        assert_eq!(read_fds, expected);
        let twin = select(whole, 4).data;
        let (twin, _) = read(&twin, Reading::Pdfium);
        let twin = twin.unwrap();
        alike(&font, &twin);
        assert_eq!(subset(&font), subset(&twin));
    }
    // A later range that goes back, a sentinel short of the glyphs, and a
    // Font DICT the font hasn't.
    let refused: [(Ranges, u16, Malformed); 3] = [
        (&[(2, 1), (1, 0)], 4, Malformed::Ranges),
        (&[(1, 1)], 3, Malformed::Ranges),
        (&[(1, 5)], 4, Malformed::FontDict(5)),
    ];
    for (ranges, sentinel, why) in refused {
        let built = select(ranges, sentinel);
        let (pdfium, _) = read(&built.data, Reading::Pdfium);
        assert!(matches!(pdfium, Err(Error::Malformed { why: found, .. }) if found == why));
    }
}
