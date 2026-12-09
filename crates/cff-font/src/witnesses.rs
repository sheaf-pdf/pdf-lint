//! Outside witnesses for the format's fixed tables, and for the fonts the
//! tests build: read-fonts' own (MIT OR Apache-2.0), typed and read apart
//! from the crate's, held to them entry by entry.

use read_fonts::ps;
use read_fonts::ps::cff::charset::Charset;
use read_fonts::types::GlyphId;
use read_fonts::{FontData, FontRead};

use crate::dict::Operator;
use crate::{Budget, FontSet, PredefinedCharset, PredefinedEncoding, Sid};

/// read-fonts' `Sid::resolve_standard` gives a standard string's bytes, or the
/// String INDEX's index past them: the same as [`Sid::standard`] and
/// [`Sid::string_index`] for every SID a `u16` holds.
#[test]
fn read_fonts_standard_strings_are_the_crates() {
    for n in 0..=u16::MAX {
        let sid = Sid::new(n);
        let ours = match (sid.standard(), sid.string_index()) {
            (Some(string), None) => Ok(string),
            (None, Some(index)) => Err(usize::from(index)),
            both => panic!("SID {n} is {both:?}"),
        };
        let theirs = ps::Sid::new(n).resolve_standard();
        assert_eq!(theirs, ours, "SID {n}");
        assert_eq!(ps::Sid::new(n).to_u16(), sid.get());
    }
}

/// read-fonts' `PredefinedEncoding::sid` gives each code of the Standard and
/// Expert Encodings the same SID as [`PredefinedEncoding::sid`], `.notdef`'s
/// where a code isn't encoded.
#[test]
fn read_fonts_predefined_encodings_are_the_crates() {
    let pairs = [
        (
            PredefinedEncoding::Standard,
            ps::PredefinedEncoding::Standard,
        ),
        (PredefinedEncoding::Expert, ps::PredefinedEncoding::Expert),
    ];
    for (ours, theirs) in pairs {
        for code in 0..=u8::MAX {
            assert_eq!(
                theirs.sid(code).map(ps::Sid::to_u16),
                Some(ours.sid(code).get()),
                "{ours:?} code {code}"
            );
        }
    }
}

/// read-fonts' predefined charsets, asked for 65,536 glyphs so that its own
/// tables' ends are what's compared, give each GID a `u16` holds the same SID
/// as [`PredefinedCharset::sid`], and each SID the same glyph as
/// [`PredefinedCharset::gid`].
#[test]
fn read_fonts_predefined_charsets_are_the_crates() {
    for ours in [
        PredefinedCharset::IsoAdobe,
        PredefinedCharset::Expert,
        PredefinedCharset::ExpertSubset,
    ] {
        let theirs = Charset::new(FontData::new(&[]), usize::from(ours.id()), 65_536)
            .expect("a predefined charset reads no data");
        for n in 0..=u16::MAX {
            assert_eq!(
                theirs
                    .string_id(GlyphId::new(u32::from(n)))
                    .map(ps::Sid::to_u16),
                ours.sid(n).map(Sid::get),
                "{ours:?} GID {n}"
            );
            assert_eq!(
                theirs.glyph_id(ps::Sid::new(n)).map(GlyphId::to_u32),
                ours.gid(Sid::new(n)).map(u32::from),
                "{ours:?} SID {n}"
            );
        }
    }
}

/// read-fonts reads each clean seed as the crate does: the set's names and
/// every SID's string (`v1::Cff`), and each font's glyph count, kind,
/// charstrings and global subrs, and its Private DICT's local subrs and
/// widths (`CffFontRef` and its `subfont(0)`).
///
/// What read-fonts means by them, as its `ps/cff/font.rs` reads: a font is
/// CID-keyed there by its FDArray, not its ROS, so only name-keyed seeds are
/// compared (a CIDFont's are a later version's); `Subfont::subrs_offset`
/// counts from the data's first byte, the Private DICT's offset added, and
/// is 0 without a `Subrs`; `default_width` is `None` without
/// `defaultWidthX`, and both widths are floored to integers, as FreeType
/// does; and a subr INDEX's bias (`subr_bias`) is §16's for Type 2
/// charstrings, which every seed's are.
#[test]
fn read_fonts_reads_each_clean_seed_as_the_crate_does() {
    use read_fonts::ps::cff::CffFontRef;
    use read_fonts::ps::cff::index::Index;
    use read_fonts::ps::cff::v1::Cff;

    let mut fonts = 0;
    for seed in crate::fuzz::seeds().into_iter().filter(|seed| seed.clean) {
        let data = &seed.data[..];
        let name = seed.name;
        let mut budget = Budget::default();
        let set = FontSet::read(data, &mut budget, ()).unwrap();
        let cff = Cff::read(FontData::new(data)).unwrap();
        assert_eq!(cff.names().count() as usize, set.names().len(), "{name}");
        for i in 0..=set.names().len() {
            assert_eq!(cff.name(i), set.names().get(i), "{name} name {i}");
        }
        for n in 0..=u16::MAX {
            assert_eq!(
                cff.string(ps::Sid::new(n)),
                set.string(Sid::new(n)),
                "{name} SID {n}"
            );
        }
        for index in 0..set.font_count() {
            let ours = set.font(index, &mut budget, ()).unwrap();
            let theirs = CffFontRef::new_cff(data, u32::try_from(index).unwrap(), None).unwrap();
            assert!(!ours.is_cid() && !theirs.is_cid(), "{name}");
            assert_eq!(theirs.num_glyphs() as usize, ours.glyph_count(), "{name}");
            for gid in 0..=ours.glyph_count() {
                let ours = u16::try_from(gid).ok().and_then(|gid| ours.charstring(gid));
                assert_eq!(theirs.charstrings().get(gid), ours, "{name} glyph {gid}");
            }
            let (global, their_global) = (ours.global_subrs(), theirs.global_subrs());
            assert_eq!(
                their_global.count() as usize,
                global.index().len(),
                "{name}"
            );
            assert_eq!(their_global.subr_bias(), i32::from(global.bias()), "{name}");
            for i in 0..=global.index().len() {
                assert_eq!(
                    their_global.get(i),
                    global.index().get(i),
                    "{name} global {i}"
                );
            }

            let subfont = theirs.subfont(0, &[]).unwrap();
            let private = ours.private(0).unwrap();
            match private.local_subrs() {
                Some(local) => {
                    let offset = subfont.subrs_offset() as usize;
                    assert_eq!(offset, local.index().start(), "{name}");
                    let theirs = Index::new(&data[offset..], false).unwrap();
                    assert_eq!(theirs.count() as usize, local.index().len(), "{name}");
                    assert_eq!(theirs.subr_bias(), i32::from(local.bias()), "{name}");
                    for i in 0..=local.index().len() {
                        assert_eq!(theirs.get(i), local.index().get(i), "{name} subr {i}");
                    }
                }
                None => assert_eq!(subfont.subrs_offset(), 0, "{name}"),
            }
            let floored = |number: crate::dict::Number| number.to_f64().floor();
            let default = private
                .dict()
                .get(Operator::DefaultWidthX)
                .map(|_| floored(private.default_width_x()));
            assert_eq!(
                subfont.default_width().map(|width| width.to_f64()),
                default,
                "{name}"
            );
            let nominal = floored(private.nominal_width_x());
            assert_eq!(subfont.nominal_width().to_f64(), nominal, "{name}");
            ours.release(&mut budget);
            fonts += 1;
        }
    }
    // The 14 clean seeds hold 17 fonts: two of two, and one of three.
    assert!(fonts >= 17, "{fonts} fonts compared");
}
