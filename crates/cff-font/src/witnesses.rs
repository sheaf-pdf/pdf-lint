//! Outside witnesses for the format's fixed tables, for the fonts the tests
//! build, and for real fonts' CFF data a folder of the caller's holds:
//! read-fonts' own (MIT OR Apache-2.0), typed and read apart from the
//! crate's, held to them entry by entry; and its charstring evaluator, held
//! to the analysis glyph by glyph: each glyph's width, its stem hints and
//! its masks.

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
        Rcurveline => [1, (count - 2) / 6],
        Rlinecurve => [(count - 6) / 2, 1],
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
    // of the glyph names its components and its closure refuses them.
    let expected = [
        "cid-font-dict-no-private glyph 2: no subfont",
        "cid-font-dict-no-private glyph 3: no subfont",
        "charstring-fault-a-get glyph 1: InvalidOperation",
        "charstring-seac-nested glyph 4: LimitExceeded",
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
