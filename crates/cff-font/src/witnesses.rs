//! Outside witnesses for the format's fixed tables: read-fonts' own (MIT OR
//! Apache-2.0), typed apart from the crate's, held to them entry by entry.

use read_fonts::FontData;
use read_fonts::ps;
use read_fonts::ps::cff::charset::Charset;
use read_fonts::types::GlyphId;

use crate::{PredefinedCharset, PredefinedEncoding, Sid};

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
