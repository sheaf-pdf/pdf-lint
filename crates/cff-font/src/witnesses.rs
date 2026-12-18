//! Outside witnesses for the format's fixed tables, for the fonts the tests
//! build, and for real fonts' CFF data a folder of the caller's holds:
//! read-fonts' own (MIT OR Apache-2.0), typed and read apart from the
//! crate's, held to them entry by entry; and its charstring evaluator, held
//! to the analysis glyph by glyph: each glyph's width, its stem hints and
//! its masks.

use std::collections::BTreeMap;
use std::format;
use std::string::String;
use std::vec::Vec;

use read_fonts::ps;
use read_fonts::ps::cff::charset::Charset;
use read_fonts::ps::charstring::CommandSink;
use read_fonts::types::{Fixed, GlyphId};
use read_fonts::{FontData, FontRead};

use crate::charstring::{self, Heard, Recording, Width};
use crate::dict::Operator;
use crate::{
    Budget, EncodingFormat, Error, Fault, Font, FontSet, Place, PredefinedCharset,
    PredefinedEncoding, Sid,
};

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

/// What [`held_to_read_fonts`] compared, counted over the font sets it's
/// given.
#[derive(Default)]
struct Compared {
    /// The font sets.
    sets: usize,
    /// The fonts of the sets.
    fonts: usize,
    /// The CIDFonts among them.
    cid_fonts: usize,
    /// The Private DICTs: a name-keyed font's own, and each Font DICT's.
    subfonts: usize,
    /// The charsets, one a font.
    charsets: usize,
    /// Each name-keyed font's encoding's format, and whether it has
    /// supplements.
    encodings: Vec<(EncodingFormat, bool)>,
    /// The glyphs both read whose widths were compared.
    widths: usize,
    /// Those whose charstrings state their widths.
    stated: usize,
    /// The glyphs whose stems and masks were compared: both read, no
    /// `seac`.
    glyphs: usize,
    /// The glyphs both read whose `endchar` is a `seac`'s, whose stems and
    /// masks weren't compared.
    seac: usize,
    /// The masks compared.
    masks: usize,
    /// The lines and curves compared, of the glyphs whose stems and masks
    /// were compared and whose analysis met no fault.
    segments: [usize; 2],
    /// The closures of every glyph of a font made and released.
    closures: usize,
    /// The glyphs read-fonts refuses that the crate reads, each `NAME glyph
    /// GID: ERROR`.
    refused: Vec<String>,
}

/// What read-fonts' evaluator tells of a glyph: each `hstem` and `vstem`
/// call, a stem each, each mask's bytes, a hint mask's `true`, and its lines
/// and curves.
#[derive(Default)]
struct Told {
    /// The stem calls.
    stems: usize,
    /// The masks, in order.
    masks: Vec<(bool, Vec<u8>)>,
    /// The lines and the curves.
    segments: [usize; 2],
}

impl CommandSink for Told {
    fn move_to(&mut self, _: Fixed, _: Fixed) {}
    fn line_to(&mut self, _: Fixed, _: Fixed) {
        self.segments[0] += 1;
    }
    fn curve_to(&mut self, _: Fixed, _: Fixed, _: Fixed, _: Fixed, _: Fixed, _: Fixed) {
        self.segments[1] += 1;
    }
    fn close(&mut self) {}
    fn hstem(&mut self, _: Fixed, _: Fixed) {
        self.stems += 1;
    }
    fn vstem(&mut self, _: Fixed, _: Fixed) {
        self.stems += 1;
    }
    fn hint_mask(&mut self, mask: &[u8]) {
        self.masks.push((true, mask.to_vec()));
    }
    fn counter_mask(&mut self, mask: &[u8]) {
        self.masks.push((false, mask.to_vec()));
    }
}

/// The lines and curves a path operator given `count` arguments draws, as
/// its pattern in Technical Note #5177's §4.1 reads them, for a count the
/// pattern takes: a line a pair of `rlineto`'s and a number of `hlineto`'s
/// and `vlineto`'s; a curve six numbers of `rrcurveto`'s, four of the
/// aligned and turning curves' (the odd one an end's); `rcurveline`'s
/// curves and a line, `rlinecurve`'s lines and a curve; two curves a flex.
fn segments(operator: charstring::Operator, count: usize) -> [usize; 2] {
    use charstring::Operator::*;
    match operator {
        Rlineto => [count / 2, 0],
        Hlineto | Vlineto => [count, 0],
        Rrcurveto => [0, count / 6],
        Hhcurveto | Vvcurveto | Hvcurveto | Vhcurveto => [0, count / 4],
        Rcurveline => [1, count.saturating_sub(2) / 6],
        Rlinecurve => [count.saturating_sub(6) / 2, 1],
        Flex | Hflex | Hflex1 | Flex1 => [0, 2],
        _ => [0, 0],
    }
}

/// Holds read-fonts' evaluation of each glyph of `ours`, font `index` of
/// `data`, to the crate's analysis, where both read it (a glyph read-fonts
/// refuses that the crate reads is listed in `compared.refused`; one the
/// crate refuses is left out): its stem hints and its masks' bytes, in
/// order, but for a glyph whose `endchar` is a `seac`, whose components
/// read-fonts runs into the same sink; and, with `widths`, its width.
///
/// What read-fonts means by them, as its `ps/charstring.rs` reads: it calls
/// `hstem` or `vstem` once for each pair of a hint operator's arguments
/// after the width, and once more for an odd one left, padded with 0, where
/// the analysis counts the pairs alone, as read-fonts' own count of stems
/// for a mask's bytes does: so its calls are the glyph's stems and one more
/// for each hint operator and mask the recording heard given an odd count;
/// its `endchar` runs a `seac` where it's given 2 arguments or more after
/// the width; and its width is `nominalWidthX` with the number the
/// charstring gives, or `defaultWidthX`, `None` where the Private DICT
/// writes none (read as 0), each Private width floored to an integer first,
/// so compared as `floor(nominal) + delta` and `floor(default)`.
fn glyphs_held_to_read_fonts(
    name: &str,
    data: &[u8],
    index: usize,
    ours: &Font<'_>,
    widths: bool,
    compared: &mut Compared,
) {
    use read_fonts::ps::cff::CffFontRef;
    let Ok(theirs) = CffFontRef::new_cff(data, u32::try_from(index).unwrap(), None) else {
        return;
    };
    for gid in 0..u16::try_from(ours.glyph_count()).unwrap() {
        let mut recording = Recording::default();
        let mut budget = Budget::default();
        let mut fault: Option<(Place, Fault)> = None;
        let Ok(run) = ours.analyse(gid, &mut recording, &mut budget, &mut fault) else {
            continue;
        };
        let glyph = GlyphId::new(u32::from(gid));
        let subfont = theirs
            .subfont_index(glyph)
            .map(|fd| theirs.subfont(fd, &[]));
        let Some(Ok(subfont)) = subfont else {
            compared
                .refused
                .push(format!("{name} glyph {gid}: no subfont"));
            continue;
        };
        let mut told = Told::default();
        let width = match theirs.evaluate_charstring(&subfont, glyph, &[], &mut told) {
            Ok(width) => width,
            Err(error) => {
                compared
                    .refused
                    .push(format!("{name} glyph {gid}: {error:?}"));
                continue;
            }
        };
        let name = format!("{name} glyph {gid}");
        if widths {
            let floored = |number: crate::dict::Number| number.to_f64().floor();
            let ours = match run.glyph.width() {
                Width::Default(width) => floored(width),
                Width::Stated { nominal, delta } => {
                    compared.stated += 1;
                    floored(nominal) + delta.to_f64()
                }
            };
            let theirs = width.map_or(0.0, Fixed::to_f64);
            assert_eq!(theirs, ours, "{name}: width");
            compared.widths += 1;
        }
        let hint = |operator| {
            use charstring::Operator::*;
            matches!(
                operator,
                Hstem | Vstem | Hstemhm | Vstemhm | Hintmask | Cntrmask
            )
        };
        let mut odd = 0;
        let mut masks = Vec::new();
        let mut seac = false;
        let mut drawn = [0, 0];
        for heard in &recording.heard {
            match heard {
                Heard::Operator(charstring::Operator::Endchar, arguments) => {
                    seac |= arguments.len() >= 2;
                }
                Heard::Operator(operator, arguments) if hint(*operator) => {
                    odd += arguments.len() % 2;
                }
                Heard::Operator(operator, arguments) => {
                    let [lines, curves] = segments(*operator, arguments.len());
                    drawn = [drawn[0] + lines, drawn[1] + curves];
                }
                Heard::Mask(operator, bytes) => {
                    masks.push((*operator == charstring::Operator::Hintmask, bytes.clone()));
                }
            }
        }
        if seac {
            compared.seac += 1;
            continue;
        }
        assert_eq!(told.stems, run.glyph.stems() + odd, "{name}: stems");
        assert_eq!(told.masks, masks, "{name}: masks");
        compared.glyphs += 1;
        compared.masks += masks.len();
        // The lines and curves of a glyph read with no fault, each path
        // operator's arguments cut by its pattern as read-fonts cuts them.
        if fault.is_none() {
            assert_eq!(told.segments, drawn, "{name}: lines and curves");
            compared.segments[0] += drawn[0];
            compared.segments[1] += drawn[1];
        }
    }
}

/// Holds read-fonts' reading of a font set to the crate's, which reads it with
/// no error and no fault: the set's names and every SID's string (`v1::Cff`),
/// and each font's glyph count, kind, charstrings and global subrs, its Font
/// DICTs' count and each glyph's, its charset's name of each GID and glyph of
/// each SID or CID a `u16` holds, a name-keyed font's encoding's glyph of each
/// code, and each Private DICT's local subrs and widths (`CffFontRef`, its
/// `num_subfonts`, `subfont_index`, `charset`, `encoding` and `subfont`);
/// and each glyph's analysis, with no fault, its width, its stems and its
/// masks ([`glyphs_held_to_read_fonts`]); and the closure of every glyph of
/// each font, made with no error and no fault, every glyph in it, holding
/// its sets alone until its release gives them back. Gives the work the
/// reading took, the most working memory a font held, and the most work a
/// font's closure took.
///
/// What read-fonts means by them, as its `ps/cff/font.rs` reads: a font is
/// CID-keyed there by its FDArray, not its ROS, and every CIDFont read here has
/// both; a name-keyed font has one subfont, its own Private DICT's;
/// `subfont_index` gives a Font DICT for a GID past the last glyph of a
/// name-keyed font, and of a CIDFont whose FDSelect is of format 0, whose
/// table it reads to the data's end, where the crate gives `None`, so GIDs
/// are compared below the glyph count; `Subfont::subrs_offset` counts from
/// the data's first byte, the Private DICT's offset added, and is 0 without
/// a `Subrs`; `default_width` is `None` without `defaultWidthX`, and both
/// widths are floored to integers, as FreeType does; a subr INDEX's bias
/// (`subr_bias`) is §16's for Type 2 charstrings, which every font's here
/// are; a charset's `string_id` is a name-keyed font's SID or a CIDFont's
/// CID, `glyph_id` a glyph's below the glyph count, the first of its name;
/// and `encoding` is `Some` for a CIDFont too, the Standard Encoding by
/// default, so a name-keyed font's alone is compared, and its `map` gives
/// `.notdef`, GID 0, for a code a predefined encoding doesn't encode, where
/// the crate gives `None`, as no code shows `.notdef`.
fn held_to_read_fonts(name: &str, data: &[u8], compared: &mut Compared) -> (u64, usize, u64) {
    use read_fonts::ps::cff::CffFontRef;
    use read_fonts::ps::cff::index::Index;
    use read_fonts::ps::cff::v1::Cff;

    let mut budget = Budget::default();
    let mut faults: Vec<(Place, Fault)> = Vec::new();
    let set = (FontSet::read(data, &mut budget, &mut faults))
        .unwrap_or_else(|error| panic!("{name}: {error}"));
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
    let mut most_held = 0;
    let mut most_closed = 0;
    for index in 0..set.font_count() {
        let ours = (set.font(index, &mut budget, &mut faults))
            .unwrap_or_else(|error| panic!("{name} font {index}: {error}"));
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
        compared.charsets += 1;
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
            (compared.encodings).push((encoding.format(), encoding.has_supplements()));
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
            compared.subfonts += 1;
        }
        for gid in 0..u16::try_from(ours.glyph_count()).unwrap() {
            let mut glyph_budget = Budget::default();
            let glyph = ours.glyph(gid, &mut glyph_budget, &mut faults);
            glyph.unwrap_or_else(|error| panic!("{name} glyph {gid}: {error}"));
        }
        glyphs_held_to_read_fonts(name, data, index, &ours, true, compared);
        let gids: Vec<u16> = (0..u16::try_from(ours.glyph_count()).unwrap()).collect();
        let mut closure_budget = Budget::default();
        let closure = (ours.closure(&gids, &mut closure_budget, &mut faults))
            .unwrap_or_else(|error| panic!("{name} font {index}'s closure: {error}"));
        assert!(closure.glyphs().eq(gids.iter().copied()), "{name}");
        assert_eq!(closure_budget.working_used(), closure.held(), "{name}");
        closure.release(&mut closure_budget);
        assert_eq!(closure_budget.working_used(), 0, "{name}");
        most_closed = most_closed.max(closure_budget.work_used());
        compared.closures += 1;
        compared.cid_fonts += usize::from(ours.is_cid());
        most_held = most_held.max(ours.held());
        ours.release(&mut budget);
        compared.fonts += 1;
    }
    assert_eq!(faults, [], "{name}");
    assert_eq!(budget.working_used(), 0, "{name}");
    compared.sets += 1;
    (budget.work_used(), most_held, most_closed)
}

/// read-fonts reads each clean seed as the crate does ([`held_to_read_fonts`]).
#[test]
fn read_fonts_reads_each_clean_seed_as_the_crate_does() {
    let mut compared = Compared::default();
    for seed in crate::fuzz::seeds().into_iter().filter(|seed| seed.clean) {
        held_to_read_fonts(seed.name, &seed.data, &mut compared);
    }
    // The 34 clean seeds hold 37 fonts: two of two, and one of three; six
    // CIDFonts among them, of 2, 2, 1, 256, 2 and 2 Font DICTs. Each font's
    // charset is compared, and each name-keyed font's encoding: of both
    // predefined ones, and of the font's own of each format, with
    // supplements and without.
    let Compared {
        sets,
        fonts,
        cid_fonts,
        subfonts,
        charsets,
        encodings,
        widths,
        stated,
        glyphs,
        seac,
        masks,
        segments,
        closures,
        refused,
    } = compared;
    assert!(sets >= 34, "{sets} sets compared");
    assert!(fonts >= 37, "{fonts} fonts compared");
    assert!(cid_fonts >= 6, "{cid_fonts} CIDFonts compared");
    assert!(subfonts >= 31 + 265, "{subfonts} Private DICTs compared");
    assert_eq!(charsets, fonts);
    assert_eq!(closures, fonts);
    assert_eq!(encodings.len(), fonts - cid_fonts);
    // Every glyph of each clean seed read by both, its width, stems and
    // masks compared, the widths each Note 4 operator gives and the values
    // of §4.4-4.6's operators among them; a `seac`'s width alone, two
    // `seac`s among them.
    std::println!(
        "{widths} widths ({stated} stated), {glyphs} glyphs and {seac} seacs, {masks} masks, \
         {segments:?} lines and curves; refused {refused:?}"
    );
    assert_eq!(refused, Vec::<String>::new());
    assert_eq!(widths, glyphs + seac);
    assert!(seac >= 2, "{seac} seacs compared");
    assert!(stated >= 34, "{stated} stated widths compared");
    assert!(masks >= 6, "{masks} masks compared");
    // Each line, curve and flex operator's segments at each count its
    // pattern takes, the paths seed's 29 lines and 52 curves among them.
    assert!(
        segments[0] >= 29 && segments[1] >= 52,
        "{segments:?} compared"
    );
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

/// read-fonts reads each real font's bare CFF data as the crate does
/// ([`held_to_read_fonts`]): every file ending `.cff` in the folder
/// `CFF_FONT_TABLES` names, by an absolute path (a test runs in its crate's
/// folder), each the bytes of an OpenType font's `CFF ` table or of a PDF's
/// `/FontFile3` stream, read with no error and no fault, every glyph
/// analysed so, its width, its stems and its masks read-fonts', and the
/// closure of all its glyphs made so and released. The fonts aren't the
/// crate's, so none is named or kept here: the caller gives the folder. It
/// fails where the variable is unset or the folder holds no table, so a run
/// that read nothing can't pass; with `--no-capture`, it says what each
/// table's reading and closure took.
#[test]
#[ignore = "reads every bare CFF table in the folder CFF_FONT_TABLES names"]
fn read_fonts_reads_the_real_tables_as_the_crate_does() {
    let folder = std::env::var_os("CFF_FONT_TABLES")
        .expect("CFF_FONT_TABLES names a folder of bare CFF tables, each a .cff file");
    let folder = std::path::Path::new(&folder);
    assert!(
        folder.is_absolute(),
        "CFF_FONT_TABLES is an absolute path, as a test runs in its crate's folder"
    );
    let entries =
        std::fs::read_dir(folder).unwrap_or_else(|error| panic!("{}: {error}", folder.display()));
    let mut tables: Vec<std::path::PathBuf> = entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "cff"))
        .collect();
    tables.sort_unstable();
    assert!(
        !tables.is_empty(),
        "{} holds no .cff table",
        folder.display()
    );
    let mut compared = Compared::default();
    for path in &tables {
        let data = std::fs::read(path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        let (work, held, closed) = held_to_read_fonts(&name, &data, &mut compared);
        std::println!(
            "{name}: {} bytes, work {work}, held {held}, the closure's work {closed}",
            data.len()
        );
    }
    assert_eq!(compared.sets, tables.len());
    assert_eq!(compared.charsets, compared.fonts);
    std::println!(
        "{} tables, {} fonts, {} CIDFonts, {} Private DICTs, {} encodings; \
         {} widths ({} stated), {} glyphs' stems, {} masks, {:?} lines and curves; {} closures",
        compared.sets,
        compared.fonts,
        compared.cid_fonts,
        compared.subfonts,
        compared.encodings.len(),
        compared.widths,
        compared.stated,
        compared.glyphs,
        compared.masks,
        compared.segments,
        compared.closures,
    );
    assert_eq!(compared.refused, Vec::<String>::new());
    assert_eq!(compared.widths, compared.glyphs + compared.seac);
    assert_eq!(compared.closures, compared.fonts);
}

/// read-fonts reads each seed's glyphs' stem hints and masks as the crate
/// does ([`glyphs_held_to_read_fonts`]), every seed's, clean or not, where
/// both read the glyph without an error: the tokens' witness, a mask's
/// bytes read by the stems before it.
#[test]
fn read_fonts_reads_each_seeds_stems_and_masks_as_the_crate_does() {
    let mut compared = Compared::default();
    let mut sets = 0;
    for seed in crate::fuzz::seeds() {
        let mut budget = Budget::default();
        let Ok(set) = FontSet::read(&seed.data, &mut budget, ()) else {
            continue;
        };
        for index in 0..set.font_count() {
            let Ok(font) = set.font(index, &mut budget, ()) else {
                continue;
            };
            glyphs_held_to_read_fonts(seed.name, &seed.data, index, &font, false, &mut compared);
            font.release(&mut budget);
        }
        sets += 1;
    }
    let Compared {
        glyphs,
        masks,
        refused,
        ..
    } = compared;
    std::println!("{sets} sets, {glyphs} glyphs, {masks} masks; refused {refused:?}");
    assert!(glyphs >= 1200, "{glyphs} glyphs compared");
    assert!(masks >= 8, "{masks} masks compared");
    // What read-fonts refuses that the crate reads: a CIDFont whose second
    // Font DICT has no Private DICT, which read-fonts' `subfont` requires
    // (the crate reads its glyphs with no local subroutines and the default
    // widths, a fault where the font is read); a `get` of an element a
    // `get` gave, which read-fonts' stack keeps as a 16.16 number and its
    // `get` refuses to take as an index, where §4.5 takes any number's
    // integer part; and a `seac` whose component is a `seac` itself,
    // which read-fonts runs and refuses, nested, where the crate's analysis
    // of the glyph names its components and its closure refuses them; and
    // a subroutine's number and an `index`'s element written as a whole
    // number of the 255 form, which read-fonts' stack keeps as 16.16.
    let expected = [
        "cid-font-dict-no-private glyph 2: no subfont",
        "cid-font-dict-no-private glyph 3: no subfont",
        "charstring-fault-a-get glyph 1: InvalidOperation",
        "charstring-seac-nested glyph 4: LimitExceeded",
        "outline-pdfium glyph 4: InvalidOperation",
        "outline-pdfium glyph 5: InvalidOperation",
    ];
    assert_eq!(refused, expected);
}

/// read-fonts nests calls as deep as the crate does: a glyph 10 calls deep
/// read by both, and one 11 deep refused by both, the crate's `TooDeep`,
/// read-fonts' `LimitExceeded`.
#[test]
fn read_fonts_nests_calls_as_deep_as_the_crate_does() {
    use read_fonts::model::Error as Theirs;
    use read_fonts::ps::cff::CffFontRef;
    let seeds = crate::fuzz::seeds();
    for (name, deep) in [("charstring-ten-deep", 10), ("charstring-too-deep", 11)] {
        let seed = seeds.iter().find(|seed| seed.name == name).unwrap();
        let mut budget = Budget::default();
        let set = FontSet::read(&seed.data, &mut budget, ()).unwrap();
        let font = set.font(0, &mut budget, ()).unwrap();
        let ours = font.glyph(1, &mut Budget::default(), ());
        let theirs = CffFontRef::new_cff(&seed.data, 0, None).unwrap();
        let subfont = theirs.subfont(0, &[]).unwrap();
        let theirs =
            theirs.evaluate_charstring(&subfont, GlyphId::new(1), &[], &mut Told::default());
        match deep {
            10 => assert!(ours.is_ok() && theirs.is_ok(), "{ours:?} {theirs:?}"),
            _ => {
                let why = match ours {
                    Err(Error::Charstring { why, .. }) => why,
                    other => panic!("{other:?}"),
                };
                assert_eq!(why, crate::Refusal::TooDeep);
                assert!(matches!(theirs, Err(Theirs::LimitExceeded)), "{theirs:?}");
            }
        }
    }
}

/// What read-fonts' evaluator draws of a glyph: every command it gives, in
/// order, each value's 16.16 bits.
#[derive(Debug, Default, PartialEq, Eq, Hash)]
struct Drawn(Vec<Command>);

/// A command read-fonts' evaluator gives.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Command {
    /// A move, to its point.
    Move([i32; 2]),
    /// A line, to its point.
    Line([i32; 2]),
    /// A curve, by its two control points to its end.
    Curve([i32; 6]),
    /// A path closed.
    Close,
    /// A horizontal stem, its edge and its width.
    Hstem([i32; 2]),
    /// A vertical stem.
    Vstem([i32; 2]),
    /// A hint mask's bytes.
    HintMask(Vec<u8>),
    /// A counter mask's bytes.
    CounterMask(Vec<u8>),
}

impl CommandSink for Drawn {
    fn move_to(&mut self, x: Fixed, y: Fixed) {
        self.0.push(Command::Move([x, y].map(Fixed::to_bits)));
    }
    fn line_to(&mut self, x: Fixed, y: Fixed) {
        self.0.push(Command::Line([x, y].map(Fixed::to_bits)));
    }
    fn curve_to(&mut self, x1: Fixed, y1: Fixed, x2: Fixed, y2: Fixed, x: Fixed, y: Fixed) {
        let points = [x1, y1, x2, y2, x, y].map(Fixed::to_bits);
        self.0.push(Command::Curve(points));
    }
    fn close(&mut self) {
        self.0.push(Command::Close);
    }
    fn hstem(&mut self, y: Fixed, dy: Fixed) {
        self.0.push(Command::Hstem([y, dy].map(Fixed::to_bits)));
    }
    fn vstem(&mut self, x: Fixed, dx: Fixed) {
        self.0.push(Command::Vstem([x, dx].map(Fixed::to_bits)));
    }
    fn hint_mask(&mut self, mask: &[u8]) {
        self.0.push(Command::HintMask(mask.to_vec()));
    }
    fn counter_mask(&mut self, mask: &[u8]) {
        self.0.push(Command::CounterMask(mask.to_vec()));
    }
}

/// What read-fonts draws of a glyph: its width's bits and its commands; or
/// its error, with the commands it gave before it.
type Drawing = Result<(Option<i32>, Drawn), (String, Drawn)>;

/// read-fonts' drawing of glyph `gid` of `font`, by its Font DICT's
/// subfont.
fn draw(font: &read_fonts::ps::cff::CffFontRef<'_>, gid: u16) -> Drawing {
    let glyph = GlyphId::new(u32::from(gid));
    let mut drawn = Drawn::default();
    let subfont = match font.subfont_index(glyph).map(|fd| font.subfont(fd, &[])) {
        Some(Ok(subfont)) => subfont,
        Some(Err(error)) => return Err((format!("{error:?}"), drawn)),
        None => return Err((String::from("no subfont"), drawn)),
    };
    match font.evaluate_charstring(&subfont, glyph, &[], &mut drawn) {
        Ok(width) => Ok((width.map(Fixed::to_bits), drawn)),
        Err(error) => Err((format!("{error:?}"), drawn)),
    }
}

/// What [`subset_drawn_as_source`] compared, counted.
#[derive(Debug, Default)]
struct Drawings {
    /// The subsets read-fonts read.
    subsets: usize,
    /// The subsets the crate refused to write.
    refused: usize,
    /// The glyphs drawn alike, an error on both among them.
    glyphs: usize,
    /// The commands drawn alike.
    commands: usize,
    /// The glyphs read-fonts can't draw in the source, nor so in the
    /// subset, each `NAME glyph GID: ERROR`.
    errors: Vec<String>,
    /// The subsets keyed by CIDs held to the programs' bytes of the subset
    /// of the same glyphs under the font's own keying, drawn already.
    alike: usize,
}

/// Subsets `font` to `asked`, keyed as `keying` says, on a work budget of
/// 2^24 units (a seed that spends the default's in its closure is refused
/// at once), and holds read-fonts' drawing of each kept glyph in the subset
/// to its drawing of the source glyph, `known`'s, from `source`: the same
/// commands, point for point, and the same width; or the same error, after
/// the same commands.
fn subset_drawn_as_source(
    name: &str,
    font: &Font<'_>,
    asked: &[u16],
    keying: crate::Keying<'_>,
    source: &read_fonts::ps::cff::CffFontRef<'_>,
    known: &mut dyn FnMut(u16) -> Drawing,
    drawings: &mut Drawings,
) {
    use read_fonts::ps::cff::CffFontRef;
    let mut out = Vec::new();
    let mut budget = Budget::new(crate::Limits::DEFAULT.with_work(1 << 24));
    let subset = match font.subset(asked, keying, &mut budget, (), &mut out) {
        Ok(subset) => subset,
        Err(_) => {
            drawings.refused += 1;
            return;
        }
    };
    let written = CffFontRef::new_cff(&out, 0, None).unwrap_or_else(|error| {
        panic!("{name}: read-fonts reads no subset of {asked:?}: {error:?}")
    });
    for (new, &gid) in subset.glyphs().iter().enumerate() {
        // A subset's glyph count is a Card16's.
        let new = new as u16;
        let theirs = known(gid);
        let ours = draw(&written, new);
        if ours != theirs {
            // A drawing told apart by its hash, drawn again to be shown.
            assert_eq!(
                ours,
                draw(source, gid),
                "{name} glyph {gid}, the subset's {new}"
            );
        }
        match &theirs {
            Ok((_, drawn)) => drawings.commands += drawn.0.len(),
            Err((error, _)) => {
                let error = format!("{name} glyph {gid}: {error}");
                if !drawings.errors.contains(&error) {
                    drawings.errors.push(error);
                }
            }
        }
        drawings.glyphs += 1;
    }
    drawings.subsets += 1;
    subset.release(&mut budget);
}

/// read-fonts draws each glyph of every subset of the fixtures and the fuzz
/// seeds as it draws the source glyph ([`subset_drawn_as_source`]), each
/// font subset to one glyph, a few, half and all, under its own keying and
/// keyed by CIDs, its GIDs and a seeded map: the subroutines a subset
/// keeps are the closure's, renumbered and their calls written anew, so a
/// call that reached another subroutine, or a program cut short, would
/// draw another outline, or another width; and a glyph of a name-keyed
/// font keyed by CIDs is drawn by its one Font DICT's Private DICT.
#[test]
fn read_fonts_draws_each_subset_glyph_as_its_source() {
    use crate::{Cids, Collection, Keying};
    use read_fonts::ps::cff::CffFontRef;
    let mut drawings = Drawings::default();
    let fixtures = crate::subset::tests::fixtures();
    let fixtures = fixtures.iter().map(|(name, data)| (*name, data.as_slice()));
    // But the seed whose glyph runs its leaf subroutine 8^8 times: each
    // subset of it spends its budget, seconds before it's refused.
    let seeds = crate::fuzz::seeds();
    let seeds = (seeds.iter())
        .filter(|seed| seed.name != "charstring-computing-dag")
        .map(|seed| (seed.name, seed.data.as_slice()));
    for (name, data) in fixtures.chain(seeds) {
        let mut budget = Budget::default();
        let Ok(set) = FontSet::read(data, &mut budget, ()) else {
            continue;
        };
        for index in 0..set.font_count() {
            let Ok(font) = set.font(index, &mut budget, ()) else {
                continue;
            };
            let Ok(source) = CffFontRef::new_cff(data, index as u32, None) else {
                continue;
            };
            let count = font.glyph_count() as u16;
            let map = crate::subset::tests::seeded_map(usize::from(count), u16::MAX, 7);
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
            for set in crate::subset::tests::sets(count) {
                let asked: Vec<u16> = set.into_iter().filter(|&gid| gid < count).collect();
                for keying in keyings {
                    let mut known = |gid| draw(&source, gid);
                    let drawings = &mut drawings;
                    subset_drawn_as_source(
                        name, &font, &asked, keying, &source, &mut known, drawings,
                    );
                }
            }
        }
    }
    std::println!("{drawings:?}");
    let Drawings {
        subsets,
        refused,
        glyphs,
        commands,
        errors,
        ..
    } = drawings;
    assert!(subsets >= 1300, "{subsets} subsets drawn");
    // The seeds the closure refuses, about 150 a keying, a `seac` among
    // them keyed by CIDs and a glyph without a name under a name-keyed
    // font's own keying.
    assert!(refused <= 500, "{refused} subsets refused");
    assert!(glyphs >= 6500, "{glyphs} glyphs drawn");
    assert!(commands >= 7000, "{commands} commands drawn");
    // The glyphs read-fonts can't draw in their sources, as the stems'
    // witness lists them, drawn alike in each subset.
    for error in &errors {
        assert!(
            error.starts_with("cid-font-dict-no-private ")
                || error.starts_with("charstring-fault-a-get ")
                || error.starts_with("charstring-seac-nested "),
            "{error}"
        );
    }
}

/// The glyphs a real table is subset to, for each font of `count` glyphs:
/// one glyph, a word's twelve, half and all, chosen by a fixed seed.
fn seeded_sets(count: u16, seed: u64) -> [Vec<u16>; 4] {
    let mut state = seed | 1;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let count64 = u64::from(count.max(1));
    let one = std::vec![(next() % count64) as u16];
    let mut word: Vec<u16> = (0..12).map(|_| (next() % count64) as u16).collect();
    word.sort_unstable();
    let half = (0..count).filter(|_| next() & 1 == 1).collect();
    [one, word, half, (0..count).collect()]
}

/// read-fonts draws each glyph of each real table's subsets as it draws the
/// source glyph ([`subset_drawn_as_source`]): every file ending `.cff` in
/// the folder `CFF_FONT_TABLES` names, by an absolute path, each font
/// subset to one glyph, a word's twelve, half and all, chosen by a fixed
/// seed; each source glyph drawn once, kept by its drawing's hash. Keyed by
/// CIDs too, its GIDs and a seeded map: the one-glyph and the word's
/// subsets drawn so, and the half and the whole held to the subsets of the
/// same glyphs under the font's own keying, drawn already, by their
/// programs' bytes, which are the same under every keying. With
/// `--no-capture`, it says what each table's subsets drew.
#[test]
#[ignore = "subsets every bare CFF table in the folder CFF_FONT_TABLES names"]
fn read_fonts_draws_the_real_tables_subsets_as_their_sources() {
    use crate::{Cids, Collection, Keying};
    use core::hash::{Hash, Hasher};
    use read_fonts::ps::cff::CffFontRef;
    use std::collections::HashMap;
    let folder = std::env::var_os("CFF_FONT_TABLES")
        .expect("CFF_FONT_TABLES names a folder of bare CFF tables, each a .cff file");
    let folder = std::path::Path::new(&folder);
    assert!(folder.is_absolute(), "CFF_FONT_TABLES is an absolute path");
    let entries =
        std::fs::read_dir(folder).unwrap_or_else(|error| panic!("{}: {error}", folder.display()));
    let mut tables: Vec<std::path::PathBuf> = entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "cff"))
        .collect();
    tables.sort_unstable();
    assert!(
        !tables.is_empty(),
        "{} holds no .cff table",
        folder.display()
    );
    let mut drawings = Drawings::default();
    for path in &tables {
        let data = std::fs::read(path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        let mut budget = Budget::default();
        let set = FontSet::read(&data, &mut budget, ()).unwrap();
        let before = (drawings.subsets, drawings.glyphs, drawings.commands);
        for index in 0..set.font_count() {
            let font = set.font(index, &mut budget, ()).unwrap();
            let source = CffFontRef::new_cff(&data, index as u32, None).unwrap();
            // Each source glyph's drawing, by its hash; a mismatch's drawn
            // again in full.
            let mut hashes: HashMap<u16, u64> = HashMap::new();
            let hash = |drawing: &Drawing| {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                drawing.hash(&mut hasher);
                hasher.finish()
            };
            let count = font.glyph_count() as u16;
            let map = crate::subset::tests::seeded_map(usize::from(count), u16::MAX, 0x5EED);
            let keyings = [
                Keying::Cid {
                    cids: Cids::Gid,
                    collection: Collection::ADOBE_IDENTITY,
                },
                Keying::Cid {
                    cids: Cids::Map(&map),
                    collection: Collection::new(b"Adobe", b"Japan1", 7),
                },
            ];
            let sets = seeded_sets(count, 0xC0DE_CAFE ^ u64::from(count));
            for (i, asked) in sets.into_iter().enumerate() {
                let subset_of = |keying| {
                    let mut out = Vec::new();
                    let mut budget = Budget::default();
                    let subset = font
                        .subset(&asked, keying, &mut budget, (), &mut out)
                        .unwrap_or_else(|error| panic!("{name}: {error}"));
                    let glyphs = subset.glyphs().to_vec();
                    subset.release(&mut budget);
                    (out, glyphs)
                };
                let (out, glyphs) = subset_of(Keying::Source);
                // Under the font's keying each set is drawn; keyed by CIDs,
                // the one-glyph and the word's.
                let mut drawn = std::vec![(out.clone(), glyphs.clone())];
                for keying in keyings {
                    let (keyed, keyed_glyphs) = subset_of(keying);
                    match i {
                        0 | 1 => drawn.push((keyed, keyed_glyphs)),
                        _ => {
                            let what = std::format!("{name} set {i}, {keying:?}");
                            let source = (out.as_slice(), glyphs.as_slice());
                            let keyed = (keyed.as_slice(), keyed_glyphs.as_slice());
                            crate::subset::tests::programs_alike(source, keyed, &what);
                            drawings.alike += 1;
                        }
                    }
                }
                for (out, glyphs) in drawn {
                    let written = CffFontRef::new_cff(&out, 0, None).unwrap();
                    for (new, &gid) in glyphs.iter().enumerate() {
                        let new = new as u16;
                        let theirs = *hashes
                            .entry(gid)
                            .or_insert_with(|| hash(&draw(&source, gid)));
                        let ours = draw(&written, new);
                        if hash(&ours) != theirs {
                            assert_eq!(ours, draw(&source, gid), "{name} glyph {gid}");
                        }
                        match &ours {
                            Ok((_, drawn)) => drawings.commands += drawn.0.len(),
                            Err((error, _)) => {
                                drawings.errors.push(format!("{name} glyph {gid}: {error}"))
                            }
                        }
                        drawings.glyphs += 1;
                    }
                    drawings.subsets += 1;
                }
            }
            font.release(&mut budget);
        }
        std::println!(
            "{name}: {} subsets, {} glyphs, {} commands drawn alike",
            drawings.subsets - before.0,
            drawings.glyphs - before.1,
            drawings.commands - before.2
        );
    }
    std::println!(
        "{} tables: {} subsets, {} glyphs, {} commands drawn alike, {} subsets keyed by CIDs held to their programs' bytes; errors {:?}",
        tables.len(),
        drawings.subsets,
        drawings.glyphs,
        drawings.commands,
        drawings.alike,
        drawings.errors
    );
    assert_eq!(drawings.errors, Vec::<String>::new());
    assert!(drawings.subsets >= 8 * tables.len());
    assert!(drawings.alike >= 4 * tables.len());
}

/// What [`Font::outline`] tells a path, as the commands read-fonts'
/// evaluator gives its sink.
#[derive(Debug, Default)]
struct Outlined(Vec<Command>);

impl crate::Path for Outlined {
    fn move_to(&mut self, to: crate::Point) {
        self.0.push(Command::Move([to.x.to_bits(), to.y.to_bits()]));
    }
    fn line_to(&mut self, to: crate::Point) {
        self.0.push(Command::Line([to.x.to_bits(), to.y.to_bits()]));
    }
    fn curve_to(&mut self, c1: crate::Point, c2: crate::Point, to: crate::Point) {
        let points = [c1.x, c1.y, c2.x, c2.y, to.x, to.y].map(charstring::Fixed::to_bits);
        self.0.push(Command::Curve(points));
    }
    fn close(&mut self) {
        self.0.push(Command::Close);
    }
    fn hint_mask(&mut self, mask: &[u8]) {
        self.0.push(Command::HintMask(mask.to_vec()));
    }
    fn counter_mask(&mut self, mask: &[u8]) {
        self.0.push(Command::CounterMask(mask.to_vec()));
    }
}

/// The subpaths of `commands`, each from its move to its close, sorted, a
/// stem left out; and the masks, in order.
fn subpaths(commands: &[Command]) -> (Vec<Vec<Command>>, Vec<Command>) {
    let (mut paths, mut masks) = (Vec::new(), Vec::new());
    let mut open: Vec<Command> = Vec::new();
    for command in commands {
        match command {
            Command::Hstem(_) | Command::Vstem(_) => {}
            Command::HintMask(_) | Command::CounterMask(_) => masks.push(command.clone()),
            Command::Move(_) => {
                if !open.is_empty() {
                    paths.push(core::mem::take(&mut open));
                }
                open.push(command.clone());
            }
            Command::Line(_) | Command::Curve(_) => open.push(command.clone()),
            Command::Close => {
                open.push(Command::Close);
                paths.push(core::mem::take(&mut open));
            }
        }
    }
    if !open.is_empty() {
        paths.push(open);
    }
    paths.sort_unstable();
    (paths, masks)
}

/// `command`, its points moved by `by`, each sum wrapping as 16.16.
fn moved(command: &Command, by: [i32; 2]) -> Command {
    let pair = |[x, y]: [i32; 2]| [x.wrapping_add(by[0]), y.wrapping_add(by[1])];
    match command {
        Command::Move(to) => Command::Move(pair(*to)),
        Command::Line(to) => Command::Line(pair(*to)),
        Command::Curve([a, b, c, d, e, f]) => {
            let ([a, b], [c, d], [e, f]) = (pair([*a, *b]), pair([*c, *d]), pair([*e, *f]));
            Command::Curve([a, b, c, d, e, f])
        }
        other => other.clone(),
    }
}

/// What [`outlines_held_to_read_fonts`] compared, counted.
#[derive(Debug, Default)]
struct Outlines {
    /// The glyphs both drew, command for command.
    glyphs: usize,
    /// The commands of those glyphs.
    commands: usize,
    /// The glyphs both drew whose `endchar` is a `seac`'s, compared as
    /// subpaths.
    seacs: usize,
    /// Those of them whose own program left the current point away from
    /// the origin, their bases compared moved by it.
    moved: usize,
    /// The glyphs both drew that the crate read past a count a pattern
    /// doesn't take, their paths not compared.
    cut: usize,
    /// The glyphs neither drew.
    neither: usize,
    /// The glyphs the crate refuses that read-fonts draws, each `NAME glyph
    /// GID: REFUSAL`.
    ours: Vec<String>,
    /// The glyphs read-fonts refuses that the crate draws, each `NAME glyph
    /// GID: ERROR`.
    theirs: Vec<String>,
    /// The faults the crate told of the glyphs both drew.
    faults: usize,
}

/// Holds read-fonts' drawing of each glyph of `ours`, font `index` of
/// `data`, to [`Font::outline`]'s, where both draw it: the same moves,
/// lines, curves, closes and masks, in order, point for point in 16.16.
///
/// What read-fonts means by them, as its `ps/charstring.rs` reads, and the
/// four places the comparison allows for, each by name: it tells a move
/// where it's read, closes a subpath before the next move and at the end,
/// and opens one at the current point for a line before any move, as the
/// crate does; it tells its stems, which a path isn't told, left out here;
/// a **`seac`**'s accent it draws before the base, into the same sink, so a
/// `seac` glyph's subpaths are compared sorted, and its masks sorted, and
/// its **base it draws from the current point** the glyph's own program
/// left, where the crate draws it from the glyph's origin, so the crate's
/// drawing of the base is compared moved by that point; a
/// **count a pattern doesn't take** it cuts its own way (an `rlineto` of
/// three draws a second line with a number it hasn't), so a glyph read past
/// `Fault::Arguments` is counted and its path not compared; and a **call's
/// number** that a whole number written before the call isn't it refuses,
/// its stack telling a whole number from a 16.16 one, where a drawing here
/// calls the subroutine the number's integer part names: listed in
/// `counted.theirs` with whatever else it refuses.
fn outlines_held_to_read_fonts(
    name: &str,
    data: &[u8],
    index: usize,
    ours: &Font<'_>,
    counted: &mut Outlines,
) {
    use read_fonts::ps::cff::CffFontRef;
    let Ok(theirs) = CffFontRef::new_cff(data, u32::try_from(index).unwrap(), None) else {
        return;
    };
    for gid in 0..u16::try_from(ours.glyph_count()).unwrap() {
        let name = format!("{name} glyph {gid}");
        let mut path = Outlined::default();
        let mut faults = Vec::new();
        let mut budget = Budget::new(crate::Limits::DEFAULT.with_work(1 << 22));
        let glyph = ours.outline(gid, &mut path, &mut budget, &mut faults);
        assert_eq!(budget.working_peak(), 0, "{name}");
        match (glyph, draw(&theirs, gid)) {
            (Ok(glyph), Ok((_, drawn))) => {
                counted.faults += faults.len();
                let cut = |&(_, fault): &(Place, Fault)| matches!(fault, Fault::Arguments { .. });
                if faults.iter().any(cut) {
                    counted.cut += 1;
                } else if let Some(components) = glyph.components() {
                    // Its own program's path, before its components', and
                    // where that left the current point.
                    let alone = |gid| {
                        let mut path = Outlined::default();
                        ours.outline(gid, &mut path, &mut Budget::default(), ())
                            .unwrap_or_else(|error| panic!("{name}: {error}"));
                        path.0
                    };
                    let (base, accent) = (alone(components.base), alone(components.accent));
                    let (own, parts) = path.0.split_at(path.0.len() - base.len() - accent.len());
                    let at = own.iter().rev().find_map(|command| match command {
                        Command::Move(to) | Command::Line(to) => Some(*to),
                        Command::Curve([.., x, y]) => Some([*x, *y]),
                        _ => None,
                    });
                    let expected = match at {
                        None | Some([0, 0]) => path.0.clone(),
                        Some(at) => {
                            let base = base.iter().map(|command| moved(command, at));
                            counted.moved += 1;
                            let accent = &parts[base.len()..];
                            (own.iter().cloned().chain(base))
                                .chain(accent.iter().cloned())
                                .collect()
                        }
                    };
                    assert_eq!(subpaths(&expected), subpaths(&drawn.0), "{name}");
                    let sorted = |commands: &[Command]| {
                        let (_, mut masks) = subpaths(commands);
                        masks.sort_unstable();
                        masks
                    };
                    assert_eq!(sorted(&path.0), sorted(&drawn.0), "{name}: masks");
                    counted.seacs += 1;
                } else {
                    let stem = |command: &Command| {
                        matches!(command, Command::Hstem(_) | Command::Vstem(_))
                    };
                    let theirs: Vec<Command> = drawn
                        .0
                        .into_iter()
                        .filter(|command| !stem(command))
                        .collect();
                    assert_eq!(path.0, theirs, "{name}");
                    counted.glyphs += 1;
                    counted.commands += theirs.len();
                }
            }
            (Ok(_), Err((error, _))) => counted.theirs.push(format!("{name}: {error}")),
            (Err(Error::Charstring { why, .. }), Ok(_)) => {
                counted.ours.push(format!("{name}: {why:?}"));
            }
            (Err(error), Ok(_)) => counted.ours.push(format!("{name}: {error:?}")),
            (Err(_), Err(_)) => counted.neither += 1,
        }
    }
}

/// read-fonts draws each glyph of every seed as the crate does
/// ([`outlines_held_to_read_fonts`]), clean or not, where both draw it: each
/// path operator at each count its pattern takes, the flexes, the masks
/// where they stand, a `seac`'s components, a coordinate that wraps, a
/// subroutine a number carried in calls, and the glyphs read past a fault.
#[test]
fn read_fonts_draws_each_seed_as_the_crate_does() {
    let mut counted = Outlines::default();
    for seed in crate::fuzz::seeds() {
        let mut budget = Budget::default();
        let Ok(set) = FontSet::read(&seed.data, &mut budget, ()) else {
            continue;
        };
        for index in 0..set.font_count() {
            let Ok(font) = set.font(index, &mut budget, ()) else {
                continue;
            };
            outlines_held_to_read_fonts(seed.name, &seed.data, index, &font, &mut counted);
            font.release(&mut budget);
        }
    }
    std::println!("{counted:?}");
    let Outlines {
        glyphs,
        commands,
        seacs,
        moved,
        cut,
        ours,
        theirs,
        ..
    } = counted;
    assert!(glyphs >= 1300, "{glyphs} glyphs drawn alike");
    assert!(commands >= 300, "{commands} commands drawn alike");
    assert!(seacs >= 6 && moved >= 1, "{seacs} seacs, {moved} moved");
    assert!(cut >= 4, "{cut} glyphs cut");
    // What the crate refuses that read-fonts draws, each a refusal of the
    // analysis too: a reserved operator, which read-fonts skips; the
    // forty-ninth argument, of read-fonts' stack of 513; an operator
    // short of its arguments, a transient element past the 32 and a
    // `return` in a glyph's own program, each read past there; `random`;
    // bytes after a call whose subroutine ended the glyph; a count of
    // arguments PDFium draws nothing of the glyph at, and a stem hint or a
    // mask's arguments after the moveto or a `hintmask`, each read past
    // there; `index` past the stack; and a `seac` of a code the Standard
    // Encoding doesn't encode.
    let expected = [
        "charstring-arguments-refused glyph 1: Arguments { operator: Rlineto, count: 3 }",
        "charstring-hint-order-refused glyph 1: HintOrder { operator: Hstem }",
        "charstring-reserved-escaped glyph 1: Reserved { escaped: true, code: 38 }",
        "charstring-stack-overflow glyph 1: StackOverflow",
        "charstring-stack-underflow glyph 1: StackUnderflow { operator: Sub }",
        "charstring-transient-index glyph 1: TransientIndex { index: 32 }",
        "charstring-return-in-glyph glyph 1: ReturnInGlyph",
        "charstring-random glyph 1: Random",
        "charstring-after-ending-call glyph 1: AfterEndingCall",
        "outline-refused glyph 1: Arguments { operator: Rlineto, count: 5 }",
        "outline-refused glyph 2: Arguments { operator: Hflex, count: 6 }",
        "outline-refused glyph 3: Arguments { operator: Rmoveto, count: 1 }",
        "outline-refused glyph 4: Arguments { operator: Endchar, count: 2 }",
        "outline-refused glyph 5: HintOrder { operator: Hstem }",
        "outline-refused glyph 6: HintOrder { operator: Hintmask }",
        "outline-refused glyph 7: Arguments { operator: Rlinecurve, count: 7 }",
        "outline-pdfium glyph 2: OutOfRange { operator: Index }",
        "outline-pdfium glyph 3: AfterEndingCall",
        "outline-pdfium-seac glyph 3: SeacCode { code: Fixed(0) }",
    ];
    assert_eq!(ours, expected);
    // What read-fonts refuses that the crate draws: the stems' witness's
    // two, a Font DICT without a Private DICT and a `get` of an element a
    // `get` gave; and each call of a number that isn't a whole one written
    // before it, computed, carried in, or with a fraction, which a drawing
    // calls by its integer part, as an `index` takes its element. (A whole
    // number carried in from the caller, or copied by `dup`, it calls, and
    // draws as the crate does.)
    let expected = [
        "cid-font-dict-no-private glyph 2: MissingResource",
        "cid-font-dict-no-private glyph 3: MissingResource",
        "charstring-fault-a-get glyph 1: InvalidOperation",
        "charstring-computed-add glyph 1: InvalidOperation",
        "charstring-computed-dup glyph 1: InvalidOperation",
        "charstring-computed-index glyph 1: InvalidOperation",
        "charstring-computed-get glyph 1: InvalidOperation",
        "charstring-computed-ifelse glyph 1: InvalidOperation",
        "charstring-fractional-subr glyph 1: InvalidOperation",
        "outline-pdfium glyph 4: InvalidOperation",
        "outline-pdfium glyph 5: InvalidOperation",
        "outline-computed glyph 1: InvalidOperation",
        "outline-computed glyph 2: InvalidOperation",
    ];
    assert_eq!(theirs, expected);
}

/// The files ending `.cff` in the folder `CFF_FONT_TABLES` names, by an
/// absolute path (a test runs in its crate's folder), sorted: it fails
/// where the variable is unset or the folder holds none, so a run that
/// read nothing can't pass.
fn real_tables() -> Vec<std::path::PathBuf> {
    let folder = std::env::var_os("CFF_FONT_TABLES")
        .expect("CFF_FONT_TABLES names a folder of bare CFF tables, each a .cff file");
    let folder = std::path::Path::new(&folder);
    assert!(folder.is_absolute(), "CFF_FONT_TABLES is an absolute path");
    let entries =
        std::fs::read_dir(folder).unwrap_or_else(|error| panic!("{}: {error}", folder.display()));
    let mut tables: Vec<std::path::PathBuf> = entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "cff"))
        .collect();
    tables.sort_unstable();
    assert!(
        !tables.is_empty(),
        "{} holds no .cff table",
        folder.display()
    );
    tables
}

/// read-fonts draws each real font's glyphs as the crate does
/// ([`outlines_held_to_read_fonts`]): every file ending `.cff` in the
/// folder `CFF_FONT_TABLES` names, by an absolute path, every glyph of each
/// drawn by both, with no fault, none cut, command for command, a `seac`'s
/// by its subpaths. With `--no-capture`, it says what each table drew.
#[test]
#[ignore = "draws every bare CFF table in the folder CFF_FONT_TABLES names"]
fn read_fonts_draws_the_real_tables_as_the_crate_does() {
    let tables = real_tables();
    let mut counted = Outlines::default();
    let mut all = 0;
    for path in &tables {
        let data = std::fs::read(path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        let mut budget = Budget::default();
        let set = FontSet::read(&data, &mut budget, ()).unwrap();
        let before = (counted.glyphs, counted.seacs, counted.commands);
        for index in 0..set.font_count() {
            let font = set.font(index, &mut budget, ()).unwrap();
            outlines_held_to_read_fonts(&name, &data, index, &font, &mut counted);
            all += font.glyph_count();
            font.release(&mut budget);
        }
        std::println!(
            "{name}: {} glyphs and {} seacs drawn alike, {} commands",
            counted.glyphs - before.0,
            counted.seacs - before.1,
            counted.commands - before.2
        );
    }
    std::println!(
        "{} tables, {all} glyphs: {} drawn alike and {} seacs, {} commands; {} faults, {} cut, \
         {} neither drew; the crate refused {:?}, read-fonts {:?}",
        tables.len(),
        counted.glyphs,
        counted.seacs,
        counted.commands,
        counted.faults,
        counted.cut,
        counted.neither,
        counted.ours,
        counted.theirs
    );
    assert_eq!(counted.ours, Vec::<String>::new());
    assert_eq!(counted.theirs, Vec::<String>::new());
    assert_eq!((counted.faults, counted.cut, counted.neither), (0, 0, 0));
    assert_eq!(counted.glyphs + counted.seacs, all);
}

/// The FNV-1a hash of `text`, 64 bits.
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    })
}

/// What a path is told as one line of text, for a comparison outside the
/// crate: its moves, lines, curves and closes joined by `;`, each `M x y`,
/// `L x y`, `C x1 y1 x2 y2 x y` or `Z`, a coordinate its 16.16 bits in
/// decimal; a mask left out. And how many there are.
fn canonical(commands: &[Command]) -> (String, usize) {
    let join = |letter: &str, bits: &[i32]| {
        let numbers: Vec<String> = bits.iter().map(|n| format!("{n}")).collect();
        format!("{letter} {}", numbers.join(" "))
    };
    let verbs: Vec<String> = (commands.iter())
        .filter_map(|command| match command {
            Command::Move(to) => Some(join("M", to)),
            Command::Line(to) => Some(join("L", to)),
            Command::Curve(points) => Some(join("C", points)),
            Command::Close => Some(String::from("Z")),
            _ => None,
        })
        .collect();
    (verbs.join(";"), verbs.len())
}

/// Writes the crate's outline of every glyph of the first font of each
/// real table, for a comparison outside the crate: every file ending `.cff`
/// in the folder `CFF_FONT_TABLES` names, by an absolute path, each to a
/// file of its name and `.tsv` in the folder `CFF_FONT_OUT` names, a line a
/// glyph in glyph order, `GID`, its outline's hash, its verbs' count, its
/// width and `-`, tab between: the hash is the FNV-1a 64 of the outline's
/// text ([`canonical`]) in 16 hex digits, and the width the advance's 16.16
/// bits in decimal, rounded half to even; or `GID`, three `-` and the
/// refusal's name where the glyph isn't drawn. With `CFF_FONT_TEXT` set, a
/// file ending `.txt` has each glyph's text too, `GID`, a tab and the text.
#[test]
#[ignore = "writes every glyph's outline of the tables in the folder CFF_FONT_TABLES names"]
fn the_real_tables_outlines_are_written() {
    use std::io::Write;
    let tables = real_tables();
    let out = std::env::var_os("CFF_FONT_OUT").expect("CFF_FONT_OUT names a folder to write to");
    let out = std::path::Path::new(&out);
    assert!(out.is_absolute(), "CFF_FONT_OUT is an absolute path");
    std::fs::create_dir_all(out).unwrap();
    let text = std::env::var_os("CFF_FONT_TEXT").is_some();
    let (mut glyphs, mut refused) = (0, 0);
    for path in &tables {
        let data = std::fs::read(path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        let mut budget = Budget::default();
        let set = FontSet::read(&data, &mut budget, ()).unwrap();
        let font = set.font(0, &mut budget, ()).unwrap();
        let mut lines = Vec::new();
        let mut texts = Vec::new();
        for gid in 0..u16::try_from(font.glyph_count()).unwrap() {
            let mut path = Outlined::default();
            let mut budget = Budget::default();
            glyphs += 1;
            match font.outline(gid, &mut path, &mut budget, ()) {
                Ok(glyph) => {
                    let (said, verbs) = canonical(&path.0);
                    let width = (glyph.width().to_f64() * 65_536.0).round_ties_even();
                    let hash = fnv(&said);
                    writeln!(lines, "{gid}\t{hash:016x}\t{verbs}\t{width}\t-").unwrap();
                    writeln!(texts, "{gid}\t{said}").unwrap();
                }
                Err(error) => {
                    let why = match error {
                        Error::Charstring { why, .. } => format!("{why:?}"),
                        other => format!("{other:?}"),
                    };
                    let kind = why.split([' ', '{', '(']).next().unwrap_or_default();
                    writeln!(lines, "{gid}\t-\t-\t-\t{kind}").unwrap();
                    refused += 1;
                }
            }
        }
        std::fs::write(out.join(format!("{name}.tsv")), lines).unwrap();
        if text {
            std::fs::write(out.join(format!("{name}.txt")), texts).unwrap();
        }
        font.release(&mut budget);
    }
    std::println!(
        "{} tables, {glyphs} glyphs written to {}, {refused} of them refused",
        tables.len(),
        out.display()
    );
}

/// The fixed-seed generator of [`read_fonts_agrees_on_generated_fonts`]'s
/// fonts: xorshift64.
struct Rng(u64);

impl Rng {
    /// The next 64 bits.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number below `n`.
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// One of `from`.
    fn pick<V: Copy>(&mut self, from: &[V]) -> V {
        from[self.below(from.len() as u64) as usize]
    }

    /// A number of `low` to `high`.
    fn within(&mut self, low: i32, high: i32) -> i32 {
        low + self.below(u64::from((high - low + 1).unsigned_abs())) as i32
    }
}

/// The local subroutines each generated font has, and its global ones.
const GENERATED_SUBRS: [usize; 2] = [4, 3];

/// A generated program of one to seven fragments, each a piece of the
/// charstring language taken at random: stem hints of one to three pairs,
/// a width before them at times; a mask, its implicit stems before it at
/// times, and zero to two bytes after it whatever the stems count; a
/// moveto, a width before it at times; a path operator at a count its
/// pattern takes, or at times one more; a call of a local subroutine
/// numbered above `subr`'s own (none recurses), or from a glyph of a
/// global one, which calls none; an arithmetic or storage operator with
/// its arguments; `dotsection`; an operator's byte alone; or a number.
/// Then a subroutine's `return`, or `endchar`, or neither; a glyph's
/// `endchar`, or at times nothing. `random` is left out: its number is the
/// interpreter's own; and `sqrt` is given a square: the note gives no rule
/// for a root's last unit, which the crate floors and read-fonts rounds.
fn generated(rng: &mut Rng, subr: Option<usize>) -> Vec<u8> {
    use crate::fixture::charstring::T::{self, N, Op, Raw};
    use charstring::Operator as C;
    let mut tokens: Vec<T> = Vec::new();
    let [locals, globals] = GENERATED_SUBRS;
    let floor = subr.map_or(0, |s| s + 1);
    for _ in 0..=rng.below(7) {
        match rng.below(22) {
            0..=2 => {
                for _ in 0..2 * (rng.below(3) + 1) {
                    tokens.push(N(rng.within(0, 39)));
                }
                if rng.below(12) == 0 {
                    tokens.push(N(7));
                }
                tokens.push(Op(rng.pick(&[C::Hstem, C::Vstem, C::Hstemhm, C::Vstemhm])));
            }
            3..=4 => {
                if rng.below(4) == 0 {
                    tokens.extend([N(3), N(4)]);
                }
                tokens.push(Op(rng.pick(&[C::Hintmask, C::Cntrmask])));
                for _ in 0..rng.below(3) {
                    tokens.push(Raw(std::vec![
                        rng.pick(&[0x80, 0x00, 0xC0, 0x20, 0x0A, 0x8B, 0x0E])
                    ]));
                }
            }
            5..=7 => {
                if rng.below(8) == 0 {
                    tokens.push(N(50));
                }
                match rng.below(3) {
                    0 => tokens.extend([N(1), N(2), Op(C::Rmoveto)]),
                    1 => tokens.extend([N(1), Op(C::Hmoveto)]),
                    _ => tokens.extend([N(1), Op(C::Vmoveto)]),
                }
            }
            8..=11 => {
                let (operator, count) = match rng.below(12) {
                    0 => (C::Rlineto, 2),
                    1 => (C::Hlineto, 1 + rng.below(3)),
                    2 => (C::Vlineto, 2),
                    3 => (C::Rrcurveto, 6),
                    4 => (C::Hhcurveto, 4 + rng.below(2)),
                    5 => (C::Vvcurveto, 4),
                    6 => (C::Hvcurveto, 4 + rng.below(2)),
                    7 => (C::Vhcurveto, 8 + rng.below(2)),
                    8 => (C::Rcurveline, 8),
                    9 => (C::Rlinecurve, 8),
                    10 => (C::Hflex, 7),
                    _ => (C::Flex, 13),
                };
                let count = count + u64::from(rng.below(15) == 0);
                for _ in 0..count {
                    tokens.push(N(rng.within(-15, 14)));
                }
                tokens.push(Op(operator));
            }
            12..=14 => {
                let global = rng.below(3) == 0;
                let (count, low) = match global {
                    true => (globals, 0),
                    false => (locals, floor),
                };
                // A global subroutine is called by a glyph alone.
                if (global && subr.is_some()) || low >= count {
                    tokens.push(N(5));
                    continue;
                }
                let target = low + rng.below((count - low) as u64) as usize;
                tokens.push(N(target as i32 - 107));
                tokens.push(Op(if global { C::Callgsubr } else { C::Callsubr }));
            }
            15..=17 => {
                let (a, b) = (rng.within(1, 9), rng.within(1, 9));
                let (operands, operator): (&[i32], C) = match rng.below(18) {
                    0 => (&[a, b], C::Add),
                    1 => (&[a, b], C::Sub),
                    2 => (&[a, b], C::Mul),
                    3 => (&[a, b], C::Div),
                    4 => (&[a], C::Neg),
                    5 => (&[a], C::Abs),
                    // A square's: the crate floors a root, read-fonts
                    // rounds it, each by a rule of its own.
                    6 => (&[a * a], C::Sqrt),
                    7 => (&[a], C::Dup),
                    8 => (&[a, b], C::Exch),
                    9 => (&[a], C::Drop),
                    10 => (&[a, b, 1], C::Index),
                    11 => (&[a, b, 2, 1], C::Roll),
                    12 => {
                        tokens.extend([N(a), N(b % 4), Op(C::Put), N(b % 4)]);
                        (&[], C::Get)
                    }
                    13 => (&[a, b, 1, 2], C::Ifelse),
                    14 => (&[a, b], C::Eq),
                    15 => (&[a, b], C::And),
                    16 => (&[a], C::Not),
                    _ => (&[a, b], C::Or),
                };
                tokens.extend(operands.iter().map(|&n| N(n)));
                tokens.push(Op(operator));
            }
            18 => tokens.push(Op(C::Dotsection)),
            19 => tokens.push(Raw(std::vec![
                rng.pick(&[1, 3, 4, 5, 10, 11, 14, 18, 19, 21, 22, 29])
            ])),
            _ => tokens.push(N(rng.within(-150, 149))),
        }
    }
    match (subr.is_some(), rng.below(10)) {
        (true, 0..=5) => tokens.push(Op(C::Return)),
        (true, 6..=7) | (false, 0..=8) => tokens.push(Op(C::Endchar)),
        _ => {}
    }
    crate::fixture::charstring::program(&tokens)
}

/// A generated font: name-keyed, or one time in four a CIDFont of two
/// Font DICTs, each glyph taking one in turn and both the same local
/// subroutines ([`crate::fixture::charstring::cid_font`]); `.notdef` an
/// `endchar` and one to three glyphs, and [`GENERATED_SUBRS`]' local and
/// global subroutines, each program [`generated`].
fn generated_font(rng: &mut Rng) -> Vec<u8> {
    use crate::fixture::charstring::{cid_font, font};
    let [locals, globals] = GENERATED_SUBRS;
    let local: Vec<Vec<u8>> = (0..locals).map(|i| generated(rng, Some(i))).collect();
    let global = (0..globals).map(|_| generated(rng, Some(locals))).collect();
    let mut glyphs = std::vec![std::vec![14]];
    for _ in 0..=rng.below(3) {
        glyphs.push(generated(rng, None));
    }
    let built = match rng.below(4) {
        0 => cid_font(glyphs, local, global),
        _ => font(glyphs, local, global),
    };
    built.build().data
}

/// The fonts [`read_fonts_agrees_on_generated_fonts`] generates: as many
/// as it reads in about ten seconds, and no fewer than 100,000.
const GENERATED: usize = 100_000;
const _: () = assert!(GENERATED >= 100_000);

/// A tally of classes, each with how many and its first example.
type Classes = BTreeMap<String, (usize, String)>;

/// Counts `told`, each `NAME glyph GID: WHAT`, by its kind, the first word
/// of `WHAT`, the example the first of the kind.
fn classed(classes: &mut Classes, told: &mut Vec<String>, font: usize) {
    for told in told.drain(..) {
        let (glyph, what) = told.split_once(": ").unwrap();
        let kind = what.split([' ', '{', '(']).next().unwrap();
        let class = classes.entry(String::from(kind)).or_default();
        class.0 += 1;
        if class.1.is_empty() {
            class.1 = format!("font {font}{glyph}: {what}");
        }
    }
}

/// read-fonts agrees with the crate on [`GENERATED`] fonts made from a
/// fixed seed ([`generated_font`]), name-keyed and CIDFonts, their
/// glyphs' and subroutines' programs taken at random from the charstring
/// language: each glyph's outline, where both draw it, the crate's
/// note's drawing ([`outlines_held_to_read_fonts`], whose comparison names
/// the places read-fonts' drawing differs by a rule of its own); and each
/// subset of the glyphs the crate analyses, read by read-fonts, draws each
/// kept glyph as read-fonts draws its source glyph, the same commands and
/// width, or the same error after the same commands.
///
/// The glyphs only one of the two draws are counted by the kind of what
/// stops the other, each kind named here with why: a kind that's not, or
/// one named that none of the fonts meets, fails it.
#[test]
fn read_fonts_agrees_on_generated_fonts() {
    use read_fonts::ps::cff::CffFontRef;
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut counted = Outlines::default();
    let (mut ours, mut theirs) = (Classes::new(), Classes::new());
    let (mut subsets, mut drawn, mut refused) = (0, 0, Classes::new());
    for i in 0..GENERATED {
        let data = generated_font(&mut rng);
        let mut budget = Budget::default();
        let set = FontSet::read(&data, &mut budget, ()).unwrap();
        let font = set.font(0, &mut budget, ()).unwrap();
        outlines_held_to_read_fonts("", &data, 0, &font, &mut counted);
        classed(&mut ours, &mut counted.ours, i);
        classed(&mut theirs, &mut counted.theirs, i);
        // The subset of the glyphs the crate analyses, drawn by read-fonts.
        let count = u16::try_from(font.glyph_count()).unwrap();
        let limits = crate::Limits::DEFAULT.with_work(1 << 22);
        let analysed = |&gid: &u16| font.glyph(gid, &mut Budget::new(limits), ()).is_ok();
        let asked: Vec<u16> = (0..count).filter(analysed).collect();
        let mut out = Vec::new();
        let mut budget = Budget::new(limits);
        let subset = match font.subset(&asked, crate::Keying::Source, &mut budget, (), &mut out) {
            Ok(subset) => subset,
            Err(Error::Charstring { why, .. }) => {
                let mut told = std::vec![format!(" subset: {why:?}")];
                classed(&mut refused, &mut told, i);
                continue;
            }
            Err(error) => panic!("font {i}: {error}"),
        };
        let source = CffFontRef::new_cff(&data, 0, None).unwrap();
        let written = CffFontRef::new_cff(&out, 0, None).unwrap();
        for (new, &gid) in (0..).zip(subset.glyphs()) {
            let (theirs, ours) = (draw(&source, gid), draw(&written, new));
            assert_eq!(ours, theirs, "font {i} glyph {gid}, the subset's {new}");
            drawn += 1;
        }
        subset.release(&mut budget);
        subsets += 1;
    }
    let Outlines {
        glyphs,
        commands,
        seacs,
        cut,
        neither,
        ..
    } = counted;
    std::println!(
        "{GENERATED} fonts: {glyphs} glyphs drawn alike, {commands} commands, {seacs} seacs, \
         {cut} cut, {neither} by neither; {subsets} subsets, {drawn} glyphs drawn alike"
    );
    let sides = [
        ("the crate refuses", &ours),
        ("read-fonts refuses", &theirs),
        ("the subset refuses", &refused),
    ];
    for (side, classes) in sides {
        for (kind, (count, example)) in classes {
            std::println!("{side} {kind}: {count}, e.g. {example}");
        }
    }
    assert!(
        glyphs >= 100_000 && drawn >= 100_000,
        "{glyphs} and {drawn} drawn"
    );
    assert!(subsets >= GENERATED - 1_000, "{subsets} subsets");
    let kinds = |classes: &Classes| classes.keys().cloned().collect::<Vec<String>>();
    // What the crate refuses that read-fonts draws, by kind, each read
    // past by read-fonts: bytes after a call whose subroutine ended the
    // glyph, which read-fonts returns from and runs on; a count of
    // arguments the note doesn't give the operator; a stem hint after the
    // first moveto or mask; `index` past the stack; a reserved operator,
    // which read-fonts skips; a `return` in a glyph's own program; a
    // `seac` of a code the Standard Encoding doesn't encode, or in a
    // CIDFont, which read-fonts draws without its components; and an
    // operator short of its arguments, which read-fonts gives the stack's
    // first element.
    let expected = [
        "AfterEndingCall",
        "Arguments",
        "HintOrder",
        "OutOfRange",
        "Reserved",
        "ReturnInGlyph",
        "SeacCode",
        "SeacInCidFont",
        "StackUnderflow",
    ];
    assert_eq!(kinds(&ours), expected);
    // What read-fonts refuses that the crate draws: nothing.
    assert_eq!(kinds(&theirs), [""; 0]);
    // What the subset refuses of the glyphs the crate analyses: a
    // subroutine whose mask two calls read at two widths, whose bytes
    // can't be renumbered for both.
    assert_eq!(kinds(&refused), ["MaskWidths"]);
}

mod round_trip;
