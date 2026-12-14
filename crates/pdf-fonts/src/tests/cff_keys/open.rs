//! The open probes: bare CFFs that ask whether a program opens at all, each built by
//! hand ([`open_programs`]) and recorded with what PDFium, as of chromium/8152, makes
//! of it (the cases `program-cff-open-*`: whether it draws in the program, and the
//! boxes of what it draws). Each is read here as [`PROBES`] says, with what cff-font
//! tells of it by the note's reading and by PDFium's.

use cff_font::{Budget, Error, Fault, FontSet, Limits, Place, Reading};

use super::draw::read_as;
use super::programs_folder;
use crate::FontProgram;
use crate::fixture::open_programs;

/// Writes the probes into `tests/pdfium/programs`: run it when a probe's builder
/// changes, then `just pdfium-answers` (`pdfium-oracle cases --write`).
#[test]
#[ignore = "writes into the source tree"]
fn the_open_programs_are_written() {
    std::fs::create_dir_all(programs_folder()).unwrap();
    for (name, program) in open_programs() {
        std::fs::write(programs_folder().join(name), program).unwrap();
    }
}

/// The oracle's probes are what the builders build. A package holds no such folder.
#[test]
fn the_open_programs_are_the_builders() {
    if !programs_folder().exists() {
        return;
    }
    for (name, program) in open_programs() {
        let written = std::fs::read(programs_folder().join(&name));
        let written = written.unwrap_or_else(|_| panic!("{name}: no such program"));
        assert!(
            written == program,
            "{name}: run the_open_programs_are_written"
        );
    }
}

/// Whether PDFium draws in a probe's program, and whether this crate reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opens {
    /// PDFium draws in the program, and it's read here.
    Both,
    /// PDFium loads no program, and none is read here.
    Neither,
    /// PDFium draws in the program, and none is read here: a recorded difference.
    Pdfium,
}

/// Each probe: whether it's a CIDFont; whether it opens; what cff-font's strict
/// reading tells of its font, its error or its faults; and what its reading as
/// PDFium reads tells, where that's otherwise.
///
/// What PDFium draws past and cff-font refuses by either reading, with what PDFium
/// draws of it (the cases' boxes):
///
/// - `no-glyphs`: no glyph, every code's failing.
/// - `charstrings-back`: glyph 1, whose end is before its start, and glyph 2, which
///   begins there, as glyphs of no bytes; glyph 3 as it is.
/// - `strings-back`: every glyph.
/// - `subrs-back`: a Local Subr INDEX read as one whose offset that goes back is the
///   one before it.
/// - `fdselect-font-dict`: nothing of the glyph whose Font DICT the font hasn't, and
///   every other.
/// - `fdselect-ranges`: the glyphs past the sentinel by the first Font DICT.
/// - `no-font-dicts`: nothing of any glyph.
/// - `font-dicts-257-private`, `-size`, `-subrs`: nothing of any glyph, as of
///   `font-dicts-257` and `-operands`, sound but for its Font DICT's short entry,
///   which are read here and drawn: PDFium reads none of the Font DICTs of a font
///   with more than 256.
const PROBES: &[(&str, bool, Opens, &str, &str)] = &[
    (
        "no-glyphs",
        false,
        Opens::Pdfium,
        "NoGlyphs CharStringsIndex",
        "",
    ),
    (
        "charstrings-back",
        false,
        Opens::Pdfium,
        "Malformed CharStringsIndex Offsets",
        "",
    ),
    (
        "strings-back",
        false,
        Opens::Pdfium,
        "Malformed StringIndex Offsets",
        "",
    ),
    (
        "subrs-back",
        false,
        Opens::Pdfium,
        "Malformed LocalSubrIndex Offsets",
        "",
    ),
    (
        "fdselect-font-dict",
        true,
        Opens::Pdfium,
        "Malformed FdSelect FontDict(2)",
        "",
    ),
    (
        "fdselect-ranges",
        true,
        Opens::Pdfium,
        "Malformed FdSelect Ranges",
        "",
    ),
    (
        "no-font-dicts",
        true,
        Opens::Pdfium,
        "NoFontDicts FontDictIndex",
        "",
    ),
    (
        "font-dicts-257",
        true,
        Opens::Both,
        "FontDicts { count: 257 }",
        "",
    ),
    (
        "font-dicts-257-private",
        true,
        Opens::Pdfium,
        "Malformed FontDictIndex Offset",
        "",
    ),
    (
        "font-dicts-257-size",
        true,
        Opens::Pdfium,
        "Truncated PrivateDict",
        "",
    ),
    (
        "font-dicts-257-subrs",
        true,
        Opens::Pdfium,
        "Malformed PrivateDict Offset",
        "",
    ),
    (
        "font-dicts-257-operands",
        true,
        Opens::Both,
        "FontDicts { count: 257 } Operands(FontName)",
        "",
    ),
    ("blues-16", false, Opens::Both, "", ""),
    ("stemsnap-13", false, Opens::Both, "", ""),
    (
        "operands",
        false,
        Opens::Neither,
        "Operands(StdHw)",
        "Operands PrivateDict 0x000a 0 of 1",
    ),
    (
        "font-dict-operands",
        true,
        Opens::Neither,
        "Operands(FontName)",
        "Operands FontDictIndex 0x0c26 0 of 1",
    ),
    (
        "escape",
        false,
        Opens::Neither,
        "DictTruncated",
        "Malformed PrivateDict Escape",
    ),
    (
        "offsize-5",
        false,
        Opens::Neither,
        "HeaderOffsetSize(5)",
        "Malformed Header OffsetSize(5)",
    ),
    (
        "no-fdselect",
        true,
        Opens::Neither,
        "NoFdSelect",
        "Missing FdSelect",
    ),
    (
        "subrs-operands",
        false,
        Opens::Neither,
        "Malformed PrivateDict Offset",
        "",
    ),
];

/// What cff-font tells of `program`'s first font read by `reading`: its faults, the
/// set's among them, each kind once; or the error that stops it.
fn told(program: &[u8], reading: Reading) -> Result<String, String> {
    let mut budget = Budget::new(Limits::DEFAULT);
    let mut faults: Vec<(Place, Fault)> = Vec::new();
    let font = FontSet::read(program, &mut budget, &mut faults)
        .and_then(|set| set.font_as(0, reading, &mut budget, &mut faults));
    let error = match font {
        Ok(_) => {
            let mut kinds: Vec<String> = Vec::new();
            for (_, fault) in &faults {
                let kind = format!("{fault:?}");
                if !kinds.contains(&kind) {
                    kinds.push(kind);
                }
            }
            return Ok(kinds.join(" "));
        }
        Err(error) => error,
    };
    Err(match error {
        Error::Malformed { place, why } => format!("Malformed {:?} {why:?}", place.structure),
        Error::Truncated { place } => format!("Truncated {:?}", place.structure),
        Error::NoGlyphs { place } => format!("NoGlyphs {:?}", place.structure),
        Error::NoFontDicts { place } => format!("NoFontDicts {:?}", place.structure),
        Error::Missing { operator } => format!("Missing {operator:?}"),
        Error::Operands {
            place,
            operator,
            operands,
            takes,
        } => format!(
            "Operands {:?} {operator:#06x} {operands} of {takes}",
            place.structure
        ),
        other => format!("{other:?}"),
    })
}

/// Each probe opens as [`PROBES`] says, and cff-font tells of it what the table
/// says, by each reading: a probe PDFium loads no program of is refused by the
/// reading as PDFium reads, which this crate reads a program by, and read past with
/// a fault by the strict one.
#[test]
fn each_probe_opens_as_listed() {
    let programs = open_programs();
    assert_eq!(programs.len(), PROBES.len(), "each probe listed");
    let mut wrong = Vec::new();
    for (name, program) in &programs {
        let probe = name.strip_prefix("cff-open-").unwrap();
        let listed = PROBES.iter().find(|p| p.0 == probe);
        let Some(&(_, keyed, opens, strict, pdfium)) = listed else {
            wrong.push(format!("{probe}: not listed"));
            continue;
        };
        let read = read_as(program, keyed).program() == FontProgram::Read;
        if read != (opens == Opens::Both) {
            wrong.push(format!("{probe}: read {read}"));
        }
        let as_pdfium = told(program, Reading::Pdfium);
        // A program is read here where cff-font's reading as PDFium reads opens it.
        assert_eq!(read, as_pdfium.is_ok(), "{probe}");
        let said = |told: Result<String, String>| told.unwrap_or_else(|error| error);
        let (told_strict, told_pdfium) = (said(told(program, Reading::Strict)), said(as_pdfium));
        let otherwise = match told_pdfium == told_strict {
            true => "",
            false => &told_pdfium[..],
        };
        if (strict, pdfium) != (&told_strict[..], otherwise) {
            wrong.push(format!("{probe}: {told_strict:?}, {otherwise:?}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
