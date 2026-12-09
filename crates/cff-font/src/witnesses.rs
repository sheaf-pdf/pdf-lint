//! Outside witnesses for the format's fixed tables, and for the fonts the
//! tests build: read-fonts' own (MIT OR Apache-2.0), typed and read apart
//! from the crate's, held to them entry by entry.

use std::format;
use std::vec::Vec;

use read_fonts::ps;
use read_fonts::ps::cff::charset::Charset;
use read_fonts::types::GlyphId;
use read_fonts::{FontData, FontRead};

use crate::dict::Operator;
use crate::{Budget, EncodingFormat, FontSet, PredefinedCharset, PredefinedEncoding, Sid};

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
/// charstrings and global subrs, its Font DICTs' count and each glyph's, its
/// charset's name of each GID and glyph of each SID or CID a `u16` holds, a
/// name-keyed font's encoding's glyph of each code, and each Private DICT's
/// local subrs and widths (`CffFontRef`, its `num_subfonts`, `subfont_index`,
/// `charset`, `encoding` and `subfont`).
///
/// What read-fonts means by them, as its `ps/cff/font.rs` reads: a font is
/// CID-keyed there by its FDArray, not its ROS, and every CIDFont seed has
/// both; a name-keyed font has one subfont, its own Private DICT's;
/// `subfont_index` gives a Font DICT for a GID past the last glyph of a
/// name-keyed font, and of a CIDFont whose FDSelect is of format 0, whose
/// table it reads to the data's end, where the crate gives `None`, so GIDs
/// are compared below the glyph count; `Subfont::subrs_offset` counts from
/// the data's first byte, the Private DICT's offset added, and is 0 without
/// a `Subrs`; `default_width` is `None` without `defaultWidthX`, and both
/// widths are floored to integers, as FreeType does; a subr INDEX's bias
/// (`subr_bias`) is §16's for Type 2 charstrings, which every seed's are;
/// a charset's `string_id` is a name-keyed font's SID or a CIDFont's
/// CID, `glyph_id` a glyph's below the glyph count, the first of its name;
/// and `encoding` is `Some` for a CIDFont too, the Standard Encoding by
/// default, so a name-keyed font's alone is compared, and its `map` gives
/// `.notdef`, GID 0, for a code a predefined encoding doesn't encode, where
/// the crate gives `None`, as no code shows `.notdef`.
#[test]
fn read_fonts_reads_each_clean_seed_as_the_crate_does() {
    use read_fonts::ps::cff::CffFontRef;
    use read_fonts::ps::cff::index::Index;
    use read_fonts::ps::cff::v1::Cff;

    let (mut fonts, mut cid_fonts, mut subfonts, mut charsets) = (0, 0, 0, 0);
    let mut encodings = Vec::new();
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
            assert_eq!(theirs.is_cid(), ours.is_cid(), "{name}");
            assert_eq!(theirs.num_glyphs() as usize, ours.glyph_count(), "{name}");
            let fd_count = ours.fd_count();
            assert_eq!(usize::from(theirs.num_subfonts()), fd_count, "{name}");
            for gid in 0..u16::try_from(ours.glyph_count()).unwrap() {
                let fd = ours.fd_index(gid).map(u16::from);
                let theirs = theirs.subfont_index(GlyphId::new(u32::from(gid)));
                assert_eq!(theirs, fd, "{name} glyph {gid}");
            }
            for gid in 0..=ours.glyph_count() {
                let ours = u16::try_from(gid).ok().and_then(|gid| ours.charstring(gid));
                assert_eq!(theirs.charstrings().get(gid), ours, "{name} glyph {gid}");
            }
            let (charset, their_charset) = (ours.charset(), theirs.charset().unwrap());
            for n in 0..=u16::MAX {
                let (named, glyph) = match ours.is_cid() {
                    true => (charset.cid(n), charset.cid_to_gid(n)),
                    false => (
                        charset.sid(n).map(Sid::get),
                        charset.sid_to_gid(Sid::new(n)),
                    ),
                };
                let their_name = their_charset.string_id(GlyphId::new(u32::from(n)));
                assert_eq!(their_name.map(ps::Sid::to_u16), named, "{name} GID {n}");
                let their_glyph = their_charset.glyph_id(ps::Sid::new(n));
                assert_eq!(
                    their_glyph.map(GlyphId::to_u32),
                    glyph.map(u32::from),
                    "{name} name {n}"
                );
            }
            charsets += 1;
            if let Some(encoding) = ours.encoding() {
                let their_encoding = theirs.encoding().unwrap();
                for code in 0..=u8::MAX {
                    let their_gid = their_encoding.map(code).map(GlyphId::to_u32);
                    assert_eq!(
                        their_gid.filter(|&gid| gid != 0),
                        encoding.gid(code).map(u32::from),
                        "{name} code {code}"
                    );
                }
                encodings.push((encoding.format(), encoding.has_supplements()));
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

            for fd in 0..fd_count {
                let subfont = theirs.subfont(u16::try_from(fd).unwrap(), &[]).unwrap();
                let private = ours.private(fd).unwrap();
                let name = format!("{name} Font DICT {fd}");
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
                subfonts += 1;
            }
            cid_fonts += usize::from(ours.is_cid());
            ours.release(&mut budget);
            fonts += 1;
        }
    }
    // The 33 clean seeds hold 36 fonts: two of two, and one of three; six
    // CIDFonts among them, of 2, 2, 1, 256, 2 and 2 Font DICTs. Each font's
    // charset is compared, and each name-keyed font's encoding: of both
    // predefined ones, and of the font's own of each format, with
    // supplements and without.
    assert!(fonts >= 36, "{fonts} fonts compared");
    assert!(cid_fonts >= 6, "{cid_fonts} CIDFonts compared");
    assert!(subfonts >= 30 + 265, "{subfonts} Private DICTs compared");
    assert_eq!(charsets, fonts);
    assert_eq!(encodings.len(), fonts - cid_fonts);
    let predefined = |predefined| (EncodingFormat::Predefined(predefined), false);
    for kind in [
        predefined(PredefinedEncoding::Standard),
        predefined(PredefinedEncoding::Expert),
        (EncodingFormat::Format0, false),
        (EncodingFormat::Format0, true),
        (EncodingFormat::Format1, false),
        (EncodingFormat::Format1, true),
    ] {
        assert!(encodings.contains(&kind), "no {kind:?} compared");
    }
}
