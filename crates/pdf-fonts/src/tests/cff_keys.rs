//! The probes of what a CFF program's charset, encoding and CIDs draw
//! ([`key_programs`]): written among PDFium's oracle's programs for its cases
//! (`tests/pdfium/cases.py`, `cff_keys`), held to their builders, and each read by
//! cff-font's strict reading of Technical Note #5176, so a probe is what it says it
//! is; and the CFF programs the oracle had before them, read the same way. With
//! `programs`, each probe read by this crate as PDFium reads it, a CIDFont's glyphs
//! found by CID and an accented character's components by a table read at open, and
//! a program's keys read within the budget.

use std::path::PathBuf;

use crate::fixture::key_programs;

fn programs_folder() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pdfium/programs")
}

/// A program's CFF: an OpenType font's `CFF ` table, else the program.
#[cfg(any(feature = "programs", feature = "embed"))]
fn cff_of(program: &[u8]) -> &[u8] {
    if !program.starts_with(b"OTTO") {
        return program;
    }
    let word = |at: usize| u16::from_be_bytes([program[at], program[at + 1]]);
    let long = |at: usize| u32::from_be_bytes(program[at..at + 4].try_into().unwrap());
    let record = (0..usize::from(word(4)))
        .map(|t| 12 + 16 * t)
        .find(|&r| &program[r..r + 4] == b"CFF ")
        .expect("an OpenType font's CFF table");
    let (at, len) = (long(record + 8) as usize, long(record + 12) as usize);
    &program[at..at + len]
}

/// Whether a program's file ends where its CFF does.
#[cfg(feature = "programs")]
fn ends(program: &[u8]) -> bool {
    cff_of(program).as_ptr_range().end == program.as_ptr_range().end
}

/// Probe `name`'s program, `cff-keys-` aside.
#[cfg(feature = "programs")]
fn probe(name: &str) -> Vec<u8> {
    let name = format!("cff-keys-{name}");
    let mut programs = key_programs().into_iter();
    programs.find(|(n, _)| *n == name).expect("a probe").1
}

/// Writes the probes into `tests/pdfium/programs`: run it when a probe's builder
/// changes, then `just pdfium-answers` (`pdfium-oracle cases --write`).
#[test]
#[ignore = "writes into the source tree"]
fn the_key_programs_are_written() {
    std::fs::create_dir_all(programs_folder()).unwrap();
    for (name, program) in key_programs() {
        std::fs::write(programs_folder().join(name), program).unwrap();
    }
}

/// The oracle's probes are what the builders build. A package holds no such folder.
#[test]
fn the_key_programs_are_the_builders() {
    if !programs_folder().exists() {
        return;
    }
    for (name, program) in key_programs() {
        let written = std::fs::read(programs_folder().join(&name)).unwrap();
        assert!(
            written == program,
            "{name}: run the_key_programs_are_written"
        );
    }
}

/// What cff-font's strict reading (`FontSet::font`, Technical Note #5176) tells of each
/// probe and of each CFF program the oracle had before them.
#[cfg(any(feature = "programs", feature = "embed"))]
mod strict {
    use cff_font::{Budget, EncodingFormat, Error, Fault, FontSet, Limits, Place};

    use super::*;

    /// An error as told here: its variant, and where it's about a structure, the
    /// structure and what's wrong, never the offset.
    fn said(error: &Error) -> String {
        match error {
            Error::Malformed { place, why } => format!("Malformed {:?} {why:?}", place.structure),
            Error::Truncated { place } => format!("Truncated {:?}", place.structure),
            Error::NoGlyphs { .. } => "NoGlyphs".to_string(),
            Error::NoFontDicts { .. } => "NoFontDicts".to_string(),
            Error::Missing { operator } => format!("Missing {}", operator.name()),
            Error::Charstring { why, .. } => format!("Charstring {why:?}"),
            other => format!("{other:?}"),
        }
    }

    /// What cff-font's strict reading tells of font 0 of `cff`: the error that stops it,
    /// or its faults, each glyph's SID or CID, its encoding's format and each code's
    /// glyph, and each `seac`'s components or what refuses it; each part on its own
    /// line, a list of names or codes of more than 16 its first eight, how many, and its
    /// last two.
    fn told(cff: &[u8]) -> String {
        let mut budget = Budget::new(Limits::DEFAULT);
        let mut faults: Vec<(Place, Fault)> = Vec::new();
        let font = FontSet::read(cff, &mut budget, &mut faults)
            .and_then(|set| set.font(0, &mut budget, &mut faults));
        let font = match font {
            Ok(font) => font,
            Err(error) => return format!("error {}", said(&error)),
        };
        let glyphs = font.glyph_count() as u16;
        let charset = font.charset();
        // A list of more than 16, its first eight, how many, and its last two.
        let short = |items: Vec<String>| match items.len() {
            0..=16 => items,
            n => [&items[..8], &[format!("({n})")], &items[n - 2..]].concat(),
        };
        let names: Vec<String> = (0..glyphs)
            .map(|gid| match font.is_cid() {
                true => charset.cid(gid).map_or("-".into(), |cid| cid.to_string()),
                false => charset
                    .sid(gid)
                    .map_or("-".into(), |sid| sid.get().to_string()),
            })
            .collect();
        let names = short(names);
        let encoding = match font.encoding() {
            None => "none".to_string(),
            Some(encoding) => {
                let format = match encoding.format() {
                    EncodingFormat::Predefined(p) => format!("{p:?}"),
                    other => format!("{other:?}"),
                };
                let codes = (0..=255u8)
                    .filter_map(|code| encoding.gid(code).map(|gid| format!("{code:02x}:{gid}")));
                [format]
                    .into_iter()
                    .chain(short(codes.collect()))
                    .collect::<Vec<_>>()
                    .join(" ")
            }
        };
        let mut seacs = Vec::new();
        for gid in 0..glyphs {
            let mut ignored: Vec<(Place, Fault)> = Vec::new();
            match font.glyph(gid, &mut budget, &mut ignored) {
                Ok(glyph) => {
                    if let Some(c) = glyph.components() {
                        seacs.push(format!("{gid}:{}+{}", c.base, c.accent));
                    }
                }
                Err(error) => seacs.push(format!("{gid}:{}", said(&error))),
            }
        }
        let faults: Vec<String> = faults.iter().map(|(_, f)| format!("{f:?}")).collect();
        let keyed = match font.is_cid() {
            true => "cid",
            false => "name",
        };
        font.release(&mut budget);
        format!(
            "faults {}\n{keyed} {}\nencoding {encoding}\nseac {}",
            faults.join(" "),
            names.join(" "),
            seacs.join(" ")
        )
    }

    /// Each probe as cff-font's strict reading tells it.
    const PROBES: &[(&str, &str)] = &[
        (
            "enc0-twice",
            "faults RepeatedCode(65)\nname 0 34 35 36\nencoding Format0 41:1 43:3\nseac ",
        ),
        (
            "enc1-overlap",
            "faults RepeatedCode(66)\nname 0 34 35 36 37\nencoding Format1 41:1 42:2 43:4\nseac ",
        ),
        (
            "sup-main",
            "faults RepeatedCode(65)\nname 0 34 35 36\nencoding Format0 41:1 42:2 43:3\nseac ",
        ),
        (
            "sup-new",
            "faults \nname 0 34 35 36\nencoding Format0 41:1 42:2 43:3 61:2\nseac ",
        ),
        (
            "sup-sid-twice",
            "faults RepeatedGlyph(36)\nname 0 34 36 36\nencoding Format0 41:1 42:2 43:3 61:2\nseac ",
        ),
        (
            "std-twice",
            "faults RepeatedGlyph(34)\nname 0 34 35 34\nencoding Standard 41:1 42:2\nseac ",
        ),
        (
            "std-string",
            "faults \nname 0 35 391 36\nencoding Standard 42:1 43:3\nseac ",
        ),
        (
            "expert",
            "faults \nname 0 253 274 239\nencoding Expert 30:3 41:1 61:2\nseac ",
        ),
        (
            "past-glyphs",
            "faults CodePastGlyphs\nname 0 34 35\nencoding Format0 41:1 42:2\nseac ",
        ),
        (
            "no-codes",
            "faults \nname 0 34 35 36\nencoding Format0\nseac ",
        ),
        (
            "sup-twice",
            "faults RepeatedCode(97)\nname 0 34 35 36\nencoding Format0 41:1 42:2 43:3 61:2\nseac ",
        ),
        (
            "no-codes-sup",
            "faults \nname 0 34 35 36\nencoding Format0 41:1\nseac ",
        ),
        (
            "no-codes-padded",
            "faults \nname 0 34 35 36\nencoding Format0\nseac ",
        ),
        (
            "enc0-fewer",
            "faults \nname 0 34 35 36\nencoding Format0 41:1\nseac ",
        ),
        (
            "enc1-no-ranges",
            "faults \nname 0 34 35 36\nencoding Format1\nseac ",
        ),
        (
            "enc1-no-ranges-cab",
            "faults \nname 0 36 34 35\nencoding Format1\nseac ",
        ),
        (
            "enc1-no-ranges-sup",
            "faults \nname 0 34 35 36\nencoding Format1 61:2\nseac ",
        ),
        (
            "enc1-no-ranges-padded",
            "faults \nname 0 34 35 36\nencoding Format1\nseac ",
        ),
        (
            "sup-unknown",
            "faults UnknownGlyph(Sid(100))\nname 0 34 35 36\nencoding Format0 41:1 42:2 43:3\nseac ",
        ),
        (
            "enc1-past-255",
            "faults CodeRange\nname 0 34 35 36 37 38\nencoding Format1 41:5 fe:1 ff:2\nseac ",
        ),
        (
            "enc0-code-zero",
            "faults \nname 0 34 35\nencoding Format0 00:1 42:2\nseac ",
        ),
        (
            "std-none",
            "faults \nname 0 391 392 393\nencoding Standard\nseac ",
        ),
        (
            "sid-past",
            "faults NoString(Sid(400))\nname 0 34 400\nencoding Format0 41:1 42:2\nseac ",
        ),
        (
            "std-none-latin",
            "faults \nname 0 171 207 170\nencoding Standard\nseac ",
        ),
        (
            "expert-none-latin",
            "faults \nname 0 171 207 170\nencoding Expert\nseac ",
        ),
        (
            "enc1-no-ranges-quotes",
            "faults \nname 0 104 8 124\nencoding Format1\nseac ",
        ),
        (
            "sup-notdef",
            "faults UnknownGlyph(Sid(0))\nname 0 34 35 36\nencoding Format0 41:1 42:2 43:3\nseac ",
        ),
        (
            "enc1-sup-notdef",
            "faults UnknownGlyph(Sid(0))\nname 0 34 35 36\nencoding Format1 41:1\nseac ",
        ),
        (
            "seac",
            "faults \nname 0 34 124 174\nencoding Format0 41:1 c0:3 c1:2\nseac 3:1+2",
        ),
        (
            "seac-twice",
            "faults RepeatedGlyph(34)\nname 0 34 124 174 34\nencoding Format0 41:1 42:4 c0:3 c1:2\nseac 3:1+2",
        ),
        (
            "seac-unencoded",
            "faults \nname 0 34 124 174\nencoding Format0 41:1 c0:3 c1:2\nseac 3:Charstring SeacCode { code: Fixed(0) }",
        ),
        (
            "seac-string",
            "faults \nname 0 391 124 174\nencoding Format0 41:1 c0:3 c1:2\nseac 3:Charstring SeacGlyph { sid: Sid(34) }",
        ),
        ("enc-short", "error Truncated Encoding"),
        ("charset-short", "error Truncated Charset"),
        ("enc-format", "error Malformed Encoding Format(2)"),
        ("synthetic", "error Synthetic { base: Some(0) }"),
        (
            "two-fonts",
            "faults NamesUnsorted\nname 0 34 35 36\nencoding Format0 41:1 42:2 43:3\nseac ",
        ),
        ("index-zero", "error Malformed StringIndex FirstOffset(0)"),
        (
            "no-private",
            "faults NoPrivate\nname 0 34 35 36\nencoding Format0 41:1 42:2 43:3\nseac ",
        ),
        (
            "fdarray-only",
            "faults Misplaced(FdArray) Misplaced(FdSelect)\nname 0 34 35 36\nencoding Format0 41:1 42:2 43:3\nseac ",
        ),
        ("ros-only", "error Missing FDArray"),
        (
            "cid-encoding",
            "faults CidFontEncoding\ncid 0 1 2 3\nencoding none\nseac ",
        ),
        (
            "cid-isoadobe",
            "faults CidFontPredefinedCharset\ncid 0 1 2 3\nencoding none\nseac ",
        ),
        (
            "cid-no-charset",
            "faults CidFontPredefinedCharset\ncid 0 1 2 3\nencoding none\nseac ",
        ),
        (
            "charset-long",
            "faults CharsetLong\ncid 0 10 11 12\nencoding none\nseac ",
        ),
        (
            "fdselect-empty",
            "faults EmptyRange\ncid 0 1 2 3\nencoding none\nseac ",
        ),
        ("fdselect-gap", "error Malformed FdSelect FirstRange(1)"),
        (
            "seac-cid",
            "faults \ncid 0 34 65 124 193 500\nencoding none\nseac 5:Charstring SeacInCidFont",
        ),
        (
            "otto-enc0-twice",
            "faults RepeatedCode(65)\nname 0 34 35 36\nencoding Format0 41:1 43:3\nseac ",
        ),
        (
            "otto-std-twice",
            "faults RepeatedGlyph(34)\nname 0 34 35 34\nencoding Standard 41:1 42:2\nseac ",
        ),
        (
            "otto-std-string",
            "faults \nname 0 35 391 36\nencoding Standard 42:1 43:3\nseac ",
        ),
        (
            "cid-otto-names",
            "faults \ncid 0 391 392 393\nencoding none\nseac ",
        ),
        (
            "otto-no-codes",
            "faults \nname 0 34 35 36\nencoding Format0\nseac ",
        ),
        (
            "otto-no-codes-last",
            "faults \nname 0 34 35 36\nencoding Format0\nseac ",
        ),
        (
            "otto-no-codes-last-padded",
            "faults \nname 0 34 35 36\nencoding Format0\nseac ",
        ),
        (
            "charset1-past-max",
            "faults CharsetRange SidPastMax(Sid(65534)) NoString(Sid(65534)) SidPastMax(Sid(65535)) NoString(Sid(65535))\nname 0 65534 65535 - - 34 35\nencoding Standard 41:5 42:6\nseac ",
        ),
        (
            "charset2-past-max",
            "faults CharsetRange SidPastMax(Sid(65534)) NoString(Sid(65534)) SidPastMax(Sid(65535)) NoString(Sid(65535))\nname 0 65534 65535 - - 34 35\nencoding Standard 41:5 42:6\nseac ",
        ),
        (
            "cid-charset1-past-max",
            "faults CharsetRange CidPastCount(65534) CidPastCount(65535)\ncid 0 65534 65535 - - 34 35\nencoding none\nseac ",
        ),
        (
            "isoadobe-230",
            "faults CharsetShort { named: 229, glyphs: 230 }\nname 0 1 2 3 4 5 6 7 (230) 228 -\nencoding Standard 20:1 21:2 22:3 23:4 24:5 25:6 26:7 27:8 (149) fa:148 fb:149\nseac ",
        ),
        (
            "isoadobe-229",
            "faults \nname 0 1 2 3 4 5 6 7 (229) 227 228\nencoding Standard 20:1 21:2 22:3 23:4 24:5 25:6 26:7 27:8 (149) fa:148 fb:149\nseac ",
        ),
        (
            "expert-167",
            "faults CharsetShort { named: 166, glyphs: 167 }\nname 0 1 229 230 231 232 233 234 (167) 378 -\nencoding Expert 20:1 21:2 22:3 24:4 25:5 26:6 27:7 28:8 (165) fe:164 ff:165\nseac ",
        ),
        (
            "expertsubset-88",
            "faults CharsetShort { named: 87, glyphs: 88 }\nname 0 1 231 232 235 236 237 238 (88) 346 -\nencoding Expert 20:1 24:2 25:3 28:4 29:5 2a:6 2b:7 2c:8 (86) de:85 df:86\nseac ",
        ),
        (
            "cid-isoadobe-230",
            "faults CidFontPredefinedCharset CharsetShort { named: 229, glyphs: 230 }\ncid 0 1 2 3 4 5 6 7 (230) 228 -\nencoding none\nseac ",
        ),
    ];

    /// Each CFF program the oracle had before the probes, as cff-font's strict reading
    /// tells it.
    const PROGRAMS: &[(&str, &str)] = &[
        (
            "cff",
            "faults \nname 0 1 34 72\nencoding Standard 20:1 41:2 67:3\nseac ",
        ),
        (
            "cff-moving-6",
            "faults \nname 0 1 34\nencoding Standard 20:1 41:2\nseac ",
        ),
        (
            "cff-moving-7",
            "faults \nname 0 1 34\nencoding Standard 20:1 41:2\nseac ",
        ),
        (
            "cid-cff",
            "faults RepeatedGlyph(5)\ncid 0 5 5 7\nencoding none\nseac ",
        ),
        (
            "cid-cff-both-one",
            "faults RepeatedGlyph(5)\ncid 0 5 5 7\nencoding none\nseac ",
        ),
        (
            "cid-cff-both-sheared",
            "faults RepeatedGlyph(5)\ncid 0 5 5 7\nencoding none\nseac ",
        ),
        (
            "cid-cff-both-two",
            "faults RepeatedGlyph(5)\ncid 0 5 5 7\nencoding none\nseac ",
        ),
        (
            "cid-cff-font",
            "faults RepeatedGlyph(5)\ncid 0 5 5 7\nencoding none\nseac ",
        ),
        (
            "cid-cff-one-both",
            "faults RepeatedGlyph(5)\ncid 0 5 5 7\nencoding none\nseac ",
        ),
        (
            "cid-cff-top",
            "faults RepeatedGlyph(5)\ncid 0 5 5 7\nencoding none\nseac ",
        ),
        (
            "cid-otto",
            "faults RepeatedGlyph(5)\ncid 0 5 5 7\nencoding none\nseac ",
        ),
        (
            "cid-otto-no-cmap",
            "faults RepeatedGlyph(5)\ncid 0 5 5 7\nencoding none\nseac ",
        ),
        (
            "cid-otto-post-names",
            "faults RepeatedGlyph(5)\ncid 0 5 5 7\nencoding none\nseac ",
        ),
        (
            "otto",
            "faults \nname 0 1 34 72\nencoding Standard 20:1 41:2 67:3\nseac ",
        ),
        (
            "otto-no-cmap",
            "faults \nname 0 1 34 72\nencoding Standard 20:1 41:2 67:3\nseac ",
        ),
        (
            "otto-post-names",
            "faults \nname 0 1 34 72\nencoding Standard 20:1 41:2 67:3\nseac ",
        ),
        (
            "otto-post-names-no-cmap",
            "faults \nname 0 1 34 72\nencoding Standard 20:1 41:2 67:3\nseac ",
        ),
    ];

    #[test]
    fn each_probe_reads_as_it_says() {
        let mut wrong = Vec::new();
        let programs = key_programs();
        for (name, program) in &programs {
            let told = told(cff_of(program));
            match PROBES.iter().find(|p| format!("cff-keys-{}", p.0) == *name) {
                Some((_, expected)) if *expected == told => {}
                _ => wrong.push(format!(
                    "(\"{}\", \"{}\"),",
                    &name[9..],
                    told.escape_default()
                )),
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert_eq!(PROBES.len(), programs.len(), "a probe for each program");
    }

    #[test]
    fn the_oracle_s_cff_programs_read_as_they_do() {
        if !programs_folder().exists() {
            return;
        }
        let mut wrong = Vec::new();
        let mut names: Vec<String> = std::fs::read_dir(programs_folder())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| {
                let cff = n.starts_with("cff") || n.starts_with("cid-cff");
                let otto = n.starts_with("otto") || n.starts_with("cid-otto");
                let probe = ["cff-keys-", "cff-draw-", "cff-open-", "cff-takes-"];
                (cff || otto) && !probe.iter().any(|family| n.starts_with(family))
            })
            .collect();
        names.sort();
        for name in &names {
            let program = std::fs::read(programs_folder().join(name)).unwrap();
            let told = told(cff_of(&program));
            match PROGRAMS.iter().find(|p| p.0 == name) {
                Some((_, expected)) if *expected == told => {}
                _ => wrong.push(format!("(\"{name}\", \"{}\"),", told.escape_default())),
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert_eq!(PROGRAMS.len(), names.len(), "each program told");
    }
}

#[cfg(feature = "programs")]
mod draw;

#[cfg(feature = "programs")]
mod open;

#[cfg(feature = "programs")]
mod takes;

#[cfg(feature = "programs")]
mod matrix;

/// Each probe read by this crate as a font's program, as PDFium reads it (the recorded
/// cases `program-cff-keys-*`), a glyph found by its CID or as an accented character's
/// component in a table read at open, and a CFF program's keys read within the budget:
/// its work one unit short capping the program, its memory a byte short failing the
/// read, what it keeps charged by its rows' sizes, and a departure told once.
#[cfg(feature = "programs")]
mod read {
    use std::collections::BTreeMap;
    use std::mem::size_of;

    use pdf_objects::fault::{Place, Sink};
    use pdf_objects::limits::{Bounds, Budget, BudgetExhausted};
    use pdf_objects::object::Stream;
    use pdf_objects::{Dict, Object, ObjectId, Rules, Unreadable, Why, WithStreams, dict};

    use super::*;
    use crate::fixture::{
        KeyedCff, OpenType, cff_program, cid_cff_program, keyed_cff, opentype,
        opentype_cid_program, opentype_program, seac_cff_program,
    };
    use crate::font::DRAWN as DRAWN_ENTRY;
    use crate::fuzz::digest;
    use crate::program::charstrings::NUMBERS_BYTES;
    use crate::program::keys::{CID_BYTES, Keys, ROW_BYTES};
    use crate::type1::Refusal;
    use crate::{Error, Fault, Font, FontProgram, GlyphBox};

    /// How a program is drawn, as the oracle's cases draw a probe.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Kind {
        /// A symbolic Type 1 font with no `/Encoding`: by the program's own encoding.
        Symbolic,
        /// A nonsymbolic Type 1 font in WinAnsiEncoding: by its glyphs' names.
        WinAnsi,
        /// A Type 0 font over a CIDFontType0, by Identity-H: each code its CID.
        Cid,
    }
    use Kind::{Cid, Symbolic, WinAnsi};

    /// The program's stream.
    const PROGRAM: ObjectId = ObjectId::new(1, 0);

    /// A font of `kind` embedding `program` as its `/FontFile3`, as the oracle's cases
    /// build one: its objects, the program 1, its descriptor 2 and a CIDFont 3; and its
    /// dictionary.
    fn objects(program: &[u8], kind: Kind) -> (BTreeMap<ObjectId, Object>, Dict) {
        let descriptor = ObjectId::new(2, 0);
        let flags = match kind {
            WinAnsi => 32,
            Symbolic | Cid => 4,
        };
        let mut objects = BTreeMap::from([
            (
                PROGRAM,
                Object::from(Stream::new(dict! {}, program.to_vec())),
            ),
            (
                descriptor,
                Object::from(dict! {
                    "Type" => Object::name("FontDescriptor"), "FontName" => Object::name("Probe"),
                    "Flags" => flags, "ItalicAngle" => 0, "Ascent" => 800, "Descent" => -200,
                    "CapHeight" => 700, "StemV" => 80, "FontFile3" => PROGRAM,
                    "FontBBox" => [0, -200, 700, 800].map(Object::from).to_vec(),
                }),
            ),
        ]);
        let font = match kind {
            Cid => {
                let descendant = ObjectId::new(3, 0);
                objects.insert(
                    descendant,
                    Object::from(dict! {
                        "Type" => Object::name("Font"), "Subtype" => Object::name("CIDFontType0"),
                        "BaseFont" => Object::name("Probe"), "FontDescriptor" => descriptor,
                        "DW" => 500,
                    }),
                );
                dict! {
                    "Type" => Object::name("Font"), "Subtype" => Object::name("Type0"),
                    "BaseFont" => Object::name("Probe"), "Encoding" => Object::name("Identity-H"),
                    "DescendantFonts" => vec![Object::from(descendant)],
                }
            }
            Symbolic | WinAnsi => {
                let mut font = dict! {
                    "Type" => Object::name("Font"), "Subtype" => Object::name("Type1"),
                    "BaseFont" => Object::name("Probe"), "FirstChar" => 0, "LastChar" => 255,
                    "Widths" => vec![Object::from(500); 256], "FontDescriptor" => descriptor,
                };
                if kind == WinAnsi {
                    font.set("Encoding", Object::name("WinAnsiEncoding"));
                }
                font
            }
        };
        (objects, font)
    }

    /// A font of `kind` embedding `program`, read within `budget`, its faults to `faults`.
    fn read_as<S: Sink<Fault> + ?Sized>(
        program: &[u8],
        kind: Kind,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Font, Error> {
        let (objects, font) = objects(program, kind);
        let streams = WithStreams::new(&objects, |id, _| {
            let data = objects.get(&id).and_then(Object::as_stream);
            let data = data
                .and_then(|stream| stream.data.bytes())
                .map(<[u8]>::to_vec);
            data.ok_or_else(|| Unreadable::new(id, Why::Damaged, "no such stream"))
        });
        Font::read(streams, &font, Rules::Pdfium, budget, faults)
    }

    /// Which of a probe's glyphs `code` draws in `font`, by its box: glyph g is 100 + 20g
    /// wide from its origin ([`keyed_cff`]). None where it draws none, or none known.
    fn glyph(font: &Font, code: u32) -> Option<u16> {
        let drawn = font.char_box(code)?;
        let width = drawn.x1 - drawn.x0;
        let from_origin = drawn.x0 == 0.0 && drawn.y0 == 0.0;
        let of_a_glyph = width >= 100.0 && (width - 100.0) % 20.0 == 0.0;
        (from_origin && of_a_glyph).then_some(((width - 100.0) / 20.0) as u16)
    }

    /// A probe's codes, each with the glyph it draws.
    type Drawn = &'static [(u32, Option<u16>)];

    /// Each probe as PDFium draws it, a code and the glyph it draws by its box: the
    /// recorded `program-cff-keys-<probe>` (symbolic), `-winansi` and, of a CIDFont, the
    /// probe's own.
    const DRAWN: &[(&str, Kind, Drawn)] = &[
        // A code given twice draws the last glyph given it, a supplement's after the
        // main table's.
        ("enc0-twice", Symbolic, &[(0x41, Some(2)), (0x43, Some(3))]),
        ("enc1-overlap", Symbolic, &[(0x42, Some(3))]),
        ("sup-main", Symbolic, &[(0x41, Some(2))]),
        ("sup-twice", Symbolic, &[(0x61, Some(3))]),
        ("sup-new", Symbolic, &[(0x61, Some(2))]),
        ("sup-sid-twice", Symbolic, &[(0x61, Some(2))]),
        ("sup-sid-twice", WinAnsi, &[(0x43, Some(2))]),
        // The Standard Encoding by SID, the first glyph of a name given twice.
        ("std-twice", Symbolic, &[(0x41, Some(1)), (0x42, Some(2))]),
        ("std-twice", WinAnsi, &[(0x41, Some(1))]),
        ("otto-std-twice", Symbolic, &[(0x41, Some(1))]),
        ("std-string", Symbolic, &[(0x41, Some(0)), (0x42, Some(1))]),
        ("std-string", WinAnsi, &[(0x41, Some(2))]),
        ("otto-std-string", WinAnsi, &[(0x41, Some(2))]),
        (
            "expert",
            Symbolic,
            &[(0x30, Some(3)), (0x41, Some(1)), (0x61, Some(2))],
        ),
        ("std-none", Symbolic, &[(0x41, Some(0))]),
        ("std-none", WinAnsi, &[(0x41, Some(0))]),
        // An encoding of the font's own of no codes draws .notdef for every code.
        (
            "past-glyphs",
            Symbolic,
            &[(0x41, Some(1)), (0x42, Some(2)), (0x43, Some(0))],
        ),
        (
            "no-codes-padded",
            Symbolic,
            &[(0x41, Some(0)), (0x42, Some(0))],
        ),
        (
            "no-codes-sup",
            Symbolic,
            &[(0x41, Some(1)), (0x42, Some(0))],
        ),
        ("enc0-fewer", Symbolic, &[(0x41, Some(1)), (0x42, Some(0))]),
        // A format 1 table of no ranges makes no charmap, nor a predefined encoding
        // that gives none of the glyphs a code: drawn by the glyphs' names' Unicode
        // values, a supplement's code too.
        (
            "enc1-no-ranges",
            Symbolic,
            &[(0x41, Some(1)), (0x43, Some(3))],
        ),
        (
            "enc1-no-ranges-cab",
            Symbolic,
            &[(0x41, Some(2)), (0x43, Some(1))],
        ),
        ("enc1-no-ranges-sup", Symbolic, &[(0x61, Some(0))]),
        (
            "enc1-no-ranges-quotes",
            Symbolic,
            &[(0x27, Some(1)), (0x60, Some(3)), (0xC1, Some(0))],
        ),
        (
            "std-none-latin",
            Symbolic,
            &[
                (0xC1, Some(1)),
                (0xE9, Some(2)),
                (0xA9, Some(3)),
                (0x41, Some(0)),
            ],
        ),
        (
            "expert-none-latin",
            Symbolic,
            &[
                (0xC1, Some(1)),
                (0xE9, Some(2)),
                (0xA9, Some(3)),
                (0x41, Some(0)),
            ],
        ),
        // A supplement of `.notdef` takes its code's glyph away; a format 1 table of a
        // range makes a charmap though it then gives none.
        ("sup-notdef", Symbolic, &[(0x41, Some(0)), (0x42, Some(2))]),
        (
            "enc1-sup-notdef",
            Symbolic,
            &[(0x41, Some(0)), (0x42, Some(0))],
        ),
        ("enc1-sup-notdef", WinAnsi, &[(0x41, Some(1))]),
        // A format 0 table of no codes that ends the `CFF ` table but not the file.
        (
            "otto-no-codes",
            Symbolic,
            &[(0x41, Some(0)), (0x42, Some(0))],
        ),
        (
            "otto-no-codes",
            WinAnsi,
            &[(0x41, Some(1)), (0x42, Some(2))],
        ),
        ("otto-no-codes-last-padded", Symbolic, &[(0x41, Some(0))]),
        ("otto-no-codes-last-padded", WinAnsi, &[(0x41, Some(1))]),
        ("sup-unknown", Symbolic, &[(0x61, Some(0))]),
        (
            "enc1-past-255",
            Symbolic,
            &[(0xFE, Some(1)), (0xFF, Some(2)), (0x41, Some(5))],
        ),
        (
            "enc0-code-zero",
            Symbolic,
            &[(0x00, Some(1)), (0x42, Some(2))],
        ),
        // A SID past the String INDEX names nothing.
        ("sid-past", Symbolic, &[(0x42, Some(2))]),
        ("sid-past", WinAnsi, &[(0x41, Some(1)), (0x42, Some(0))]),
        // A CIDFont's glyph named by its CID read as a SID, the String INDEX's too.
        (
            "cid-otto-names",
            Symbolic,
            &[(0x41, Some(3)), (0x42, Some(0))],
        ),
        ("cid-otto-names", WinAnsi, &[(0x41, Some(3))]),
        // A CIDFont's CID draws the first glyph its charset gives it, its predefined
        // charset's SIDs its CIDs, a range past the glyphs cut; none past the last.
        ("cid-encoding", Cid, &[(1, Some(1)), (3, Some(3))]),
        (
            "cid-isoadobe",
            Cid,
            &[(1, Some(1)), (3, Some(3)), (4, None)],
        ),
        (
            "cid-no-charset",
            Cid,
            &[(1, Some(1)), (3, Some(3)), (4, None)],
        ),
        (
            "charset-long",
            Cid,
            &[
                (10, Some(1)),
                (11, Some(2)),
                (12, Some(3)),
                (13, None),
                (19, None),
            ],
        ),
        ("fdselect-empty", Cid, &[(1, Some(1)), (3, Some(3))]),
        // An FDArray with no ROS is a name-keyed font's, drawn by its glyphs' numbers.
        (
            "fdarray-only",
            Symbolic,
            &[
                (0x01, Some(0)),
                (0x41, Some(1)),
                (0x43, Some(3)),
                (0x44, Some(0)),
            ],
        ),
        ("fdarray-only", WinAnsi, &[(0x41, Some(1)), (0x43, Some(3))]),
        (
            "fdarray-only",
            Cid,
            &[(1, Some(1)), (3, Some(3)), (4, None)],
        ),
        // A charset's range past 65,535 ends there, the next naming the glyph after.
        (
            "charset1-past-max",
            Symbolic,
            &[
                (0x41, Some(3)),
                (0x42, Some(4)),
                (0x61, Some(5)),
                (0x62, Some(6)),
            ],
        ),
        (
            "charset1-past-max",
            WinAnsi,
            &[(0x41, Some(3)), (0x62, Some(6))],
        ),
        (
            "charset2-past-max",
            Symbolic,
            &[
                (0x41, Some(3)),
                (0x42, Some(4)),
                (0x61, Some(5)),
                (0x62, Some(6)),
            ],
        ),
        (
            "cid-charset1-past-max",
            Cid,
            &[
                (34, Some(3)),
                (35, Some(4)),
                (66, Some(5)),
                (67, Some(6)),
                (65_534, Some(1)),
                (65_535, Some(2)),
            ],
        ),
        // A predefined charset that names each glyph.
        (
            "isoadobe-229",
            Symbolic,
            &[(0x41, Some(34)), (0x44, Some(37))],
        ),
        // A departure read past.
        ("two-fonts", Symbolic, &[(0x41, Some(1))]),
        ("no-private", Symbolic, &[(0x41, Some(1))]),
    ];

    /// Each probe's codes as PDFium draws them, each glyph by its box.
    #[test]
    fn each_probe_draws_as_pdfium_does() {
        let mut wrong = Vec::new();
        for &(name, kind, codes) in DRAWN {
            let program = probe(name);
            let font = read_as(&program, kind, &mut Budget::default(), &mut ()).unwrap();
            assert_eq!(font.program(), FontProgram::Read, "{name}");
            for &(code, pdfium) in codes {
                let drawn = glyph(&font, code);
                if drawn != pdfium {
                    wrong.push(format!(
                        "{name} {kind:?} {code:#x}: {drawn:?}, PDFium's {pdfium:?}"
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Each accented character (`seac`) of a probe as PDFium draws it, by the box of its
    /// code: its base's right edge and its accent's top (each glyph's box its own, the
    /// accent at (-400, 600), a CIDFont's top raised by a 64th).
    const ACCENTED: &[(&str, Kind, u32, [f32; 4])] = &[
        // Its components by their Standard Encoding codes' SIDs, the first glyph of a
        // name given twice.
        ("seac", Symbolic, 0xC0, [-399.0, 0.0, 120.0, 1120.0]),
        ("seac", WinAnsi, 0xC0, [-399.0, 0.0, 120.0, 1120.0]),
        ("seac-twice", Symbolic, 0xC0, [-399.0, 0.0, 120.0, 1120.0]),
        ("seac-twice", WinAnsi, 0xC0, [-399.0, 0.0, 120.0, 1120.0]),
        // In a CIDFont, the glyph of the SID's number as a CID.
        ("seac-cid", Cid, 500, [-399.0, 0.0, 120.0, 1147.0]),
        // A code the Standard Encoding leaves out is `.notdef`.
        (
            "seac-unencoded",
            Symbolic,
            0xC0,
            [-399.0, 0.0, 100.0, 1120.0],
        ),
        (
            "seac-unencoded",
            WinAnsi,
            0xC0,
            [-399.0, 0.0, 100.0, 1120.0],
        ),
    ];

    /// An accented character's components are found as PDFium finds them; one named by
    /// a string alone, no standard string's SID, isn't, and the glyph isn't drawn: its
    /// box is -1 on every side, as PDFium's is.
    #[test]
    fn an_accented_character_draws_as_pdfium_does() {
        let mut wrong = Vec::new();
        for &(name, kind, code, [x0, y0, x1, y1]) in ACCENTED {
            let font = read_as(&probe(name), kind, &mut Budget::default(), &mut ()).unwrap();
            let drawn = font.char_box(code);
            if drawn != Some(GlyphBox::new(x0, y0, x1, y1)) {
                wrong.push(format!("{name} {kind:?} {code:#x}: {drawn:?}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        for kind in [Symbolic, WinAnsi] {
            let font = read_as(&probe("seac-string"), kind, &mut Budget::default(), &mut ());
            let undrawn = Some(GlyphBox::new(-1.0, -1.0, -1.0, -1.0));
            assert_eq!(font.unwrap().char_box(0xC0), undrawn, "{kind:?}");
        }
    }

    /// A bare CIDFont's glyph is found by its CID: the first its charset gives a CID
    /// given more than one, none for one it gives none, nor past the last it gives. An
    /// OpenType font's CIDs are its glyphs.
    #[test]
    fn a_cid_font_s_glyph_is_found_by_its_cid() {
        // Glyphs 1 to 3 given CIDs 5, 5 and 7.
        let bare = keyed_cff(&KeyedCff::keyed(&[5, 5, 7]));
        let keys = Keys::read(&bare, true, true, &mut Budget::default())
            .ok()
            .unwrap();
        let cids = [Some(0), None, None, None, None, Some(1), None, Some(3)];
        assert_eq!(keys.cids(), Some(&cids[..]));
        let font = read_as(&bare, Cid, &mut Budget::default(), &mut ()).unwrap();
        for (cid, drawn) in [
            (0, Some(0)),
            (1, None),
            (5, Some(1)),
            (6, None),
            (7, Some(3)),
            (8, None),
        ] {
            assert_eq!(glyph(&font, cid), drawn, "CID {cid}");
        }
        let of = OpenType {
            post_names: false,
            cmap: false,
        };
        let otto = opentype(bare, of);
        let keys = Keys::read(cff_of(&otto), false, ends(&otto), &mut Budget::default());
        assert_eq!(keys.ok().unwrap().cids(), None);
        let font = read_as(&otto, Cid, &mut Budget::default(), &mut ()).unwrap();
        for (cid, drawn) in [(1, Some(1)), (3, Some(3)), (5, None), (7, None)] {
            assert_eq!(glyph(&font, cid), drawn, "CID {cid}");
        }
    }

    /// An accented character's components are found in a table read at open, not by a
    /// walk of the charset: in a font of 10 glyphs and in one of 65,535, its components
    /// the last two, it's drawn the same, base and accent, for the same fuel, each
    /// component's charstring; and the keys' work at open is cff-font's reading's, a
    /// unit a glyph, 256 units for the encoding, what cff-font's handle on the
    /// charstrings takes, the 256 units of the components' table among it, and a unit
    /// a byte of the DICTs read for the numbers a glyph is placed by, the Top DICT's
    /// three times over and the Private DICT's once.
    #[test]
    fn an_accented_character_s_components_are_found_by_a_table() {
        let mut drawn = Vec::new();
        for glyphs in [10, 65_535] {
            let program = seac_cff_program(glyphs);
            let mut read = cff_font::Budget::new(cff_font::Limits::DEFAULT);
            let set = cff_font::FontSet::read(&program, &mut read, &mut ()).unwrap();
            let font = (set.font_as(0, cff_font::Reading::Pdfium, &mut read, &mut ())).unwrap();
            assert_eq!(font.glyph_count(), usize::from(glyphs));
            let before = read.work_used();
            let outlines = font.outlines(&mut read).unwrap();
            // A name-keyed font's handle: the components' table, and its one
            // Private DICT.
            assert_eq!(read.work_used() - before, 256 + 1, "{glyphs}");
            let private = font.private(0).unwrap().dict().bytes().len();
            let dicts = 3 * font.top_dict().bytes().len() + private;
            outlines.release(&mut read);
            font.release(&mut read);
            let mut budget = Budget::default();
            assert!(Keys::read(&program, true, true, &mut budget).is_ok());
            let keys = u64::from(glyphs) + 256 + dicts as u64;
            assert_eq!(budget.work_used(), read.work_used() + keys, "{glyphs}");
            // Drawn by its name, `Agrave`, and as a CIDFont's CID 1.
            let font = read_as(&program, WinAnsi, &mut Budget::default(), &mut ()).unwrap();
            let named = font.char_box(0xC0);
            let font = read_as(&program, Cid, &mut Budget::default(), &mut ()).unwrap();
            let mut charged = Budget::default();
            font.charge_outlines(&[0, 1], |_| true, &mut charged)
                .unwrap();
            drawn.push((named, font.char_box(1), charged.memory_used()));
        }
        assert_eq!(drawn[0], drawn[1]);
        let (named, as_cid, fuel) = drawn[0];
        assert_eq!(named, Some(GlyphBox::new(-399.0, 0.0, 120.0, 1120.0)));
        assert_eq!(as_cid, Some(GlyphBox::new(-399.0, 0.0, 120.0, 1137.0)));
        // Its own charstring, of 8 bytes, and its components', 14 each, a unit a byte
        // run; and a unit for the glyph and for each component, as cff-font counts a
        // drawing's work.
        assert_eq!(fuel, (8 + 1) + (14 + 1) + (14 + 1) + DRAWN_ENTRY);
    }

    /// The text of a code a symbolic font's own encoding maps is its glyph's name's, as
    /// PDFium reads it: the glyph the code draws, the last of a code given twice.
    #[test]
    fn a_code_s_text_is_its_glyph_s_name() {
        for (name, code, text) in [
            ("enc0-twice", 0x41, "B"),
            ("sup-main", 0x41, "B"),
            ("enc1-overlap", 0x42, "C"),
            ("sup-twice", 0x61, "C"),
            ("std-twice", 0x41, "A"),
        ] {
            let font = read_as(&probe(name), Symbolic, &mut Budget::default(), &mut ()).unwrap();
            assert_eq!(font.code_text(code).as_deref(), Some(text), "{name}");
        }
    }

    /// The probes read as no program, as PDFium reads all but the last, which it
    /// draws (the recorded difference), its answers for the others saying it draws in
    /// no embedded program (`embedded 0`, which `tests/pdfium.rs` holds this crate's
    /// reading to): cff-font refuses a charset or an encoding cut
    /// short, an encoding's format the note hasn't, ROS without an FDArray, an INDEX
    /// whose first offset is 0, and a predefined charset short of the font's glyphs;
    /// and a format 0 encoding of no codes that ends the file, bare or in an OpenType
    /// font, is refused here.
    const NO_PROGRAM: &[(&str, Kind)] = &[
        ("enc-short", Symbolic),
        ("charset-short", Symbolic),
        ("enc-format", Symbolic),
        ("no-codes", Symbolic),
        ("otto-no-codes-last", Symbolic),
        ("isoadobe-230", Symbolic),
        ("expert-167", Symbolic),
        ("expertsubset-88", Symbolic),
        ("cid-isoadobe-230", Cid),
        ("ros-only", Cid),
        ("index-zero", Symbolic),
    ];

    /// A program cff-font refuses reads as none, told so, and charges the budget no
    /// memory but its stream's.
    #[test]
    fn a_program_cff_font_refuses_reads_as_none() {
        for &(name, kind) in NO_PROGRAM {
            let program = probe(name);
            let mut faults = Vec::new();
            let font = read_as(&program, kind, &mut Budget::default(), &mut faults).unwrap();
            assert_eq!(font.program(), FontProgram::Malformed, "{name}");
            assert!(
                (faults.iter())
                    .any(|(p, f)| (p.object, *f) == (Some(PROGRAM), Fault::ProgramMalformed)),
                "{name}: {faults:?}"
            );
            assert_eq!(font.cost(), program.len(), "{name}");
        }
    }

    /// Programs a font reads: bare and in an OpenType font, name-keyed and CIDFonts, of
    /// a departure and of none.
    fn programs() -> Vec<(&'static str, Vec<u8>, Kind)> {
        let of = OpenType {
            post_names: false,
            cmap: false,
        };
        vec![
            ("cff", cff_program(), Symbolic),
            ("otto", opentype_program(of), Symbolic),
            ("enc0-twice", probe("enc0-twice"), Symbolic),
            ("cid-cff", cid_cff_program(), Cid),
            ("cid-otto", opentype_cid_program(of), Cid),
        ]
    }

    /// A CFF program's keys are read within the budget's work: within all the work its
    /// reading took, the program is read; a unit short, it's capped, as a Type 1
    /// program past its work is, told so, all the work spent and no memory kept but
    /// its stream's.
    #[test]
    fn a_cff_program_past_its_work_is_capped() {
        for (name, program, kind) in programs() {
            let font = read_as(&program, kind, &mut Budget::default(), &mut ()).unwrap();
            assert_eq!(font.program(), FontProgram::Read, "{name}");
            let work = font.work();
            assert!(work > 0, "{name}");
            let mut just = Bounds::DEFAULT.with_work(work).budget();
            let font = read_as(&program, kind, &mut just, &mut ()).unwrap();
            assert_eq!(font.program(), FontProgram::Read, "{name}");
            let mut short = Bounds::DEFAULT.with_work(work - 1).budget();
            let mut faults = Vec::new();
            let font = read_as(&program, kind, &mut short, &mut faults).unwrap();
            assert_eq!(font.program(), FontProgram::Capped, "{name}");
            let capped = (Some(PROGRAM), Fault::ProgramCapped);
            assert!(
                faults.iter().any(|(p, f)| (p.object, *f) == capped),
                "{name}: {faults:?}"
            );
            assert_eq!(short.work_remaining(), 0, "{name}");
            assert_eq!(font.cost(), program.len(), "{name}");
        }
    }

    /// What a CFF program's keys keep is charged to the budget's memory, each table by
    /// its rows' size, and the copies a face's charmaps make of its names and codes:
    /// each name's row, its entry by name and its bytes in each, and the 256 codes; a
    /// bare CIDFont's entry for each CID to the last its charset gives; the 256
    /// components' glyphs. A byte short of what reading them takes, they're refused.
    #[test]
    fn a_cff_program_s_keys_are_charged_by_their_size() {
        let copy = size_of::<(u32, Vec<u8>)>() + size_of::<(Vec<u8>, u32)>();
        let codes = size_of::<[u32; 256]>();
        assert_eq!(CID_BYTES, 4);
        // .notdef, space, A and g, of 14 bytes, and the Standard Encoding.
        let mut budget = Budget::default();
        let keys = Keys::read(&cff_program(), true, true, &mut budget)
            .ok()
            .unwrap();
        assert_eq!(keys.named(&cff_program()).len(), 4);
        assert_eq!(keys.cids(), None);
        let kept = 4 * ROW_BYTES + codes + drawing(&cff_program());
        let copies = 4 * copy + 2 * 14 + codes;
        assert_eq!(budget.memory_used(), kept + copies);
        assert!(least_memory(&cff_program(), true) >= kept + copies);
        // A bare CIDFont of CIDs 0, 5, 5 and 7: no names and no encoding, a CID's
        // entry for each of 0 to 7.
        let mut budget = Budget::default();
        let keys = Keys::read(&cid_cff_program(), true, true, &mut budget)
            .ok()
            .unwrap();
        assert!(keys.is_cid() && keys.named(&cid_cff_program()).is_empty());
        assert_eq!(keys.cids().map(<[_]>::len), Some(8));
        let charged = 8 * CID_BYTES + drawing(&cid_cff_program());
        assert!(least_memory(&cid_cff_program(), true) >= charged);
        // In an OpenType font, its glyphs named by their CIDs, 0 5 5 7, read as SIDs:
        // .notdef, dollar, dollar, ampersand, 28 bytes.
        let of = OpenType {
            post_names: false,
            cmap: false,
        };
        let program = opentype_cid_program(of);
        let mut budget = Budget::default();
        let keys = Keys::read(cff_of(&program), false, ends(&program), &mut budget)
            .ok()
            .unwrap();
        let named = keys.named(cff_of(&program));
        let names: Vec<&[u8]> = named.iter().map(|(_, name)| &name[..]).collect();
        assert_eq!(names, [&b".notdef"[..], b"dollar", b"dollar", b"ampersand"]);
        assert!(keys.encoding().is_none() && keys.cids().is_none());
        let charged = 4 * ROW_BYTES + 4 * copy + 2 * 28 + drawing(cff_of(&program));
        assert_eq!(budget.memory_used(), charged);
        assert!(least_memory(cff_of(&program), false) >= charged);
    }

    /// A bare CIDFont's table of CIDs is at most 65,536 entries, to CID 65,535: a
    /// program of two glyphs, the second CID 65,535, has each entry charged before it's
    /// kept, some 1,800 times the program's own bytes; its glyph is found by that CID,
    /// and a byte short of what reading it takes, it's refused.
    #[test]
    fn a_bare_cid_font_s_largest_table_is_charged_before_it_s_kept() {
        let bare = keyed_cff(&KeyedCff::keyed(&[u16::MAX]));
        let mut budget = Budget::default();
        let keys = Keys::read(&bare, true, true, &mut budget).ok().unwrap();
        let cids = keys.cids().unwrap();
        assert_eq!(cids.len(), 1 << 16);
        assert_eq!((cids[0], cids[usize::from(u16::MAX)]), (Some(0), Some(1)));
        assert!(cids[1..usize::from(u16::MAX)].iter().all(Option::is_none));
        let charged = (1 << 16) * CID_BYTES + drawing(&bare);
        assert_eq!(budget.memory_used(), charged);
        assert!(charged > 1_000 * bare.len());
        assert!(least_memory(&bare, true) >= charged);
        let font = read_as(&bare, Cid, &mut Budget::default(), &mut ()).unwrap();
        assert_eq!(glyph(&font, u32::from(u16::MAX)), Some(1));
        assert_eq!(glyph(&font, u32::from(u16::MAX) - 1), None);
    }

    /// What the CFF `program`'s charstrings hold to be drawn by, which its keys are
    /// charged with their own: cff-font's handle on them, the 256 components' glyphs
    /// and a byte a glyph of a CIDFont's Font DICTs among it, and an entry of numbers
    /// a Font DICT, one for a name-keyed font.
    fn drawing(program: &[u8]) -> usize {
        let mut read = cff_font::Budget::new(cff_font::Limits::DEFAULT);
        let set = cff_font::FontSet::read(program, &mut read, &mut ()).unwrap();
        let font = (set.font_as(0, cff_font::Reading::Pdfium, &mut read, &mut ())).unwrap();
        let outlines = font.outlines(&mut read).unwrap();
        // The components' table at the least.
        assert!(outlines.held() >= size_of::<[Option<u16>; 256]>());
        outlines.held() + font.fd_count() * NUMBERS_BYTES
    }

    /// The least memory `program`'s keys read within, bare where `bare` says: they read
    /// within it, and a byte short they're refused for the memory, the budget as it was.
    fn least_memory(program: &[u8], bare: bool) -> usize {
        let reads = |memory: usize| Keys::read(program, bare, bare, &mut bytes(memory)).is_ok();
        let (mut short, mut enough) = (0, 1 << 24);
        assert!(reads(enough));
        while short + 1 < enough {
            let half = short + (enough - short) / 2;
            match reads(half) {
                true => enough = half,
                false => short = half,
            }
        }
        let mut budget = bytes(enough - 1);
        let refused = Keys::read(program, bare, bare, &mut budget).err();
        assert!(
            matches!(
                refused,
                Some(Refusal::Budget(BudgetExhausted::Memory { .. }))
            ),
            "{refused:?}"
        );
        assert_eq!(budget.memory_used(), 0);
        enough
    }

    fn bytes(memory: usize) -> Budget {
        Bounds::DEFAULT.with_memory(memory).budget()
    }

    /// A CFF program whose keys would hold past what's left of the budget's memory fails
    /// the font's read with the budget's error, the budget as it was; a byte more and
    /// it reads.
    #[test]
    fn a_cff_program_s_keys_past_the_memory_fail_the_read() {
        for (name, program, kind) in programs() {
            let least = least_memory(cff_of(&program), !program.starts_with(b"OTTO"));
            let mut budget = bytes(program.len() + least - 1);
            let read = read_as(&program, kind, &mut budget, &mut ());
            assert!(
                matches!(read, Err(Error::Budget(BudgetExhausted::Memory { .. }))),
                "{name}: {read:?}"
            );
            assert_eq!((budget.memory_used(), budget.work_used()), (0, 0), "{name}");
        }
    }

    /// A font whose glyphs all name one long string is refused by the budget, not
    /// copied: its names' copies would be a MiB a glyph, twice, past a budget that
    /// holds the program four times over.
    #[test]
    fn a_font_of_long_names_is_refused_not_copied() {
        static LONG: [u8; 1 << 20] = [b'a'; 1 << 20];
        let glyphs = 50;
        let keys = KeyedCff {
            strings: vec![&LONG[..]],
            ..KeyedCff::named(&[391; 50])
        };
        let program = keyed_cff(&keys);
        let memory = 4 * program.len();
        let copies = glyphs * 2 * LONG.len();
        assert!(copies > 10 * memory);
        let mut budget = bytes(memory);
        let read = read_as(&program, Symbolic, &mut budget, &mut ());
        assert!(
            matches!(read, Err(Error::Budget(BudgetExhausted::Memory { requested, .. }))
                if requested > copies),
            "{read:?}"
        );
        assert_eq!(budget.memory_used(), 0);
    }

    /// A program read past a departure from its format is told so once, at its stream,
    /// and read the same with no sink; one of none is told nothing. Among them the two
    /// cff-font reads on as PDFium draws them and its strict reading refuses: a
    /// synthetic font, by its own entries, and an FDSelect whose first range begins
    /// after glyph 0, the glyphs before it by the first Font DICT.
    #[test]
    fn a_departure_is_told_once_a_program() {
        let departing = [
            ("enc0-twice", Symbolic),
            ("sup-twice", Symbolic),
            ("two-fonts", Symbolic),
            ("cid-encoding", Cid),
            ("synthetic", Symbolic),
            ("fdselect-gap", Cid),
        ];
        let departing = (departing.into_iter()).map(|(name, kind)| (probe(name), kind));
        for (program, kind) in departing.chain([(cid_cff_program(), Cid)]) {
            let mut faults = Vec::new();
            let font = read_as(&program, kind, &mut Budget::default(), &mut faults).unwrap();
            assert_eq!(font.program(), FontProgram::Read);
            let told: Vec<&(Place, Fault)> = (faults.iter())
                .filter(|(_, f)| *f == Fault::ProgramDeparture)
                .collect();
            assert_eq!(told.len(), 1, "{faults:?}");
            assert_eq!(told[0].0.object, Some(PROGRAM));
            let quiet = read_as(&program, kind, &mut Budget::default(), &mut ()).unwrap();
            assert_eq!(digest(&font), digest(&quiet));
        }
        for (name, program, kind) in programs() {
            if name.contains("cid") || name == "enc0-twice" {
                continue;
            }
            let mut faults = Vec::new();
            read_as(&program, kind, &mut Budget::default(), &mut faults).unwrap();
            assert!(!faults.iter().any(|(_, f)| *f == Fault::ProgramDeparture));
        }
    }
}

/// Writes the keys of each program `PDF_FONTS_CFF_KEYS_FONTS` lists, a path a line (a
/// bare CFF, or an OpenType font), into `PDF_FONTS_CFF_KEYS_OUT`, a file each by its
/// line's number: its path; whether it's a CIDFont; each glyph's name, in hex; its
/// encoding's charmap and each code's glyph; a bare CIDFont's glyph of each CID; each
/// Standard Encoding code's glyph, an accented character's component; whether it
/// departs; what it charged.
#[cfg(feature = "programs")]
#[test]
#[ignore = "reads fonts installed on the machine; run by hand"]
fn the_machines_cff_keys_are_written() {
    use std::fmt::Write;
    let list = std::env::var("PDF_FONTS_CFF_KEYS_FONTS").expect("a list of fonts");
    let out = PathBuf::from(std::env::var("PDF_FONTS_CFF_KEYS_OUT").expect("a folder"));
    std::fs::create_dir_all(&out).unwrap();
    let list = std::fs::read_to_string(list).unwrap();
    let paths = list.lines().map(str::trim).filter(|l| !l.is_empty());
    for (i, path) in paths.enumerate() {
        let program = std::fs::read(path).unwrap();
        let cff = cff_of(&program);
        let mut budget = pdf_objects::limits::Budget::default();
        let mut text = format!("path\t{path}\n");
        match crate::program::keys::Keys::read(
            cff,
            !program.starts_with(b"OTTO"),
            ends(&program),
            &mut budget,
        ) {
            Err(refusal) => writeln!(text, "refused\t{refusal:?}").unwrap(),
            Ok(keys) => {
                writeln!(text, "cid\t{}", u8::from(keys.is_cid())).unwrap();
                for (gid, name) in keys.named(cff) {
                    let hex: String = name.iter().map(|b| format!("{b:02x}")).collect();
                    writeln!(text, "name\t{gid}\t{hex}").unwrap();
                }
                if let Some((id, codes)) = keys.encoding() {
                    writeln!(text, "encoding\t{id}").unwrap();
                    for (code, gid) in codes.iter().enumerate().filter(|(_, g)| **g != 0) {
                        writeln!(text, "code\t{code}\t{gid}").unwrap();
                    }
                }
                let cids = keys.cids().unwrap_or_default().iter().enumerate();
                for (cid, gid) in cids.filter_map(|(cid, gid)| Some((cid, (*gid)?))) {
                    writeln!(text, "cidglyph\t{cid}\t{gid}").unwrap();
                }
                for code in 0..=255 {
                    if let Some(gid) = keys.seac(code) {
                        writeln!(text, "seac\t{code}\t{gid}").unwrap();
                    }
                }
                writeln!(text, "departs\t{}", u8::from(keys.departs())).unwrap();
            }
        }
        let (work, memory) = (budget.work_used(), budget.memory_used());
        writeln!(text, "charged\t{work}\t{memory}").unwrap();
        std::fs::write(out.join(format!("{i}.tsv")), text).unwrap();
    }
}
