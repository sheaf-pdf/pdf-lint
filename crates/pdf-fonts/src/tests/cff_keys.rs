//! The probes of what a CFF program's charset, encoding and CIDs draw
//! ([`key_programs`]): written among PDFium's oracle's programs for its cases
//! (`tests/pdfium/cases.py`, `cff_keys`), held to their builders, and each read by
//! cff-font's strict reading of Technical Note #5176, so a probe is what it says it
//! is; and the CFF programs the oracle had before them, read the same way.

use std::path::PathBuf;

use crate::fixture::key_programs;

fn programs_folder() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pdfium/programs")
}

/// Writes the probes into `tests/pdfium/programs`: run it when a probe's builder
/// changes, then `oracle/pdfium.py cases --write`.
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
#[cfg(feature = "embed")]
mod strict {
    use cff_font::{Budget, EncodingFormat, Error, Fault, FontSet, Limits, Place};

    use super::*;

    /// A program's CFF: an OpenType font's `CFF ` table, else the program.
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
    /// line.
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
        let names: Vec<String> = (0..glyphs)
            .map(|gid| match font.is_cid() {
                true => charset.cid(gid).map_or("-".into(), |cid| cid.to_string()),
                false => charset
                    .sid(gid)
                    .map_or("-".into(), |sid| sid.get().to_string()),
            })
            .collect();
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
                    .chain(codes)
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
                (cff || otto) && !n.starts_with("cff-keys-")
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
