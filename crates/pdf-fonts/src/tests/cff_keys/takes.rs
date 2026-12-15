//! The operand-count probes: bare CFFs that ask how many operands PDFium, as of
//! chromium/8152, reads each operator of a DICT with ([`takes_probes`]), each recorded
//! with whether PDFium draws in its program (the cases `program-cff-takes-*`). The
//! counts the probes are built by are held to those answers, and cff-font's reading as
//! PDFium reads, which refuses a font by them, to both.

use std::collections::BTreeMap;

use cff_font::{Budget, Error, FontSet, Limits, Reading, Structure};

use super::draw::read_as;
use super::programs_folder;
use crate::FontProgram;
use crate::fixture::{TakesDict, takes, takes_operators, takes_probes};

/// Writes the probes into `tests/pdfium/programs`: run it when a probe's builder
/// changes, then `just pdfium-answers` (`pdfium-oracle cases --write`).
#[test]
#[ignore = "writes into the source tree"]
fn the_takes_programs_are_written() {
    std::fs::create_dir_all(programs_folder()).unwrap();
    for probe in takes_probes() {
        std::fs::write(programs_folder().join(probe.name), probe.program).unwrap();
    }
}

/// The oracle's probes are what the builders build, and no other file of the folder
/// has their names' start, which the cases are made by. A package holds no such
/// folder.
#[test]
fn the_takes_programs_are_the_builders() {
    if !programs_folder().exists() {
        return;
    }
    let probes = takes_probes();
    for probe in &probes {
        let written = std::fs::read(programs_folder().join(&probe.name));
        let written = written.unwrap_or_else(|_| panic!("{}: no such program", probe.name));
        assert!(
            written == probe.program,
            "{}: run the_takes_programs_are_written",
            probe.name
        );
    }
    let mut written: Vec<String> = (std::fs::read_dir(programs_folder()).unwrap())
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("cff-takes-"))
        .collect();
    written.sort();
    let mut built: Vec<&str> = probes.iter().map(|probe| &probe.name[..]).collect();
    built.sort_unstable();
    assert_eq!(written, built, "the folder's probes, and the builders'");
}

/// Whether PDFium drew in each probe's program, by the probe's name: its recorded
/// answer's `embedded`. None where no answers are recorded here (a package holds
/// none).
fn recorded() -> Option<BTreeMap<String, bool>> {
    let folder = programs_folder().parent()?.to_path_buf();
    let text = std::fs::read_to_string(folder.join("chromium-8152.txt")).ok()?;
    let mut answers = BTreeMap::new();
    for line in text.lines() {
        let Some((case, answer)) = line.split_once('\t') else {
            continue;
        };
        let Some(probe) = case.strip_prefix("program-cff-takes-") else {
            continue;
        };
        let embedded = match answer.rsplit_once("embedded ") {
            Some((_, "1")) => true,
            Some((_, "0")) => false,
            _ => panic!("{case}: no `embedded` in its answer"),
        };
        answers.insert(format!("cff-takes-{probe}"), embedded);
    }
    Some(answers)
}

/// Every operator of each kind of DICT is probed: one a count says of is in the
/// probe of every operator, at that count, and has a probe of its own an operand
/// short where the count is one or more; the few no count says of are those the
/// builders name.
#[test]
fn every_operator_is_probed_at_its_count() {
    let probes = takes_probes();
    for dict in TakesDict::ALL {
        let all = format!("cff-takes-{}-all", dict.word());
        let all = probes.iter().find(|probe| probe.name == all).unwrap();
        assert!(all.loads && all.dict == dict);
        let mut unsaid = Vec::new();
        for code in takes_operators() {
            let Some(takes) = takes(dict, code) else {
                unsaid.push(code);
                continue;
            };
            let exact = all.entries.contains(&(code, takes));
            // `ROS` makes a CIDFont of a name-keyed font: short in a Top DICT too,
            // and at its count in a Font DICT alone.
            assert_eq!(
                exact,
                (dict, code) != (TakesDict::Top, 0x0c1e),
                "{code:#06x}"
            );
            let short = (probes.iter())
                .filter(|probe| probe.dict == dict && !probe.loads)
                .filter(|probe| probe.entries.iter().any(|entry| entry.0 == code));
            let short: Vec<&[(u16, usize)]> = short.map(|probe| &probe.entries[..]).collect();
            match takes {
                0 => assert!(short.is_empty(), "{code:#06x}"),
                takes => assert_eq!(short, [&[(code, takes - 1)][..]], "{code:#06x}"),
            }
        }
        let expected: &[u16] = match dict {
            TakesDict::Private => &[19],
            TakesDict::Top | TakesDict::Font => &[0x0c18],
        };
        assert_eq!(unsaid, expected, "{dict:?}");
    }
    assert_eq!(takes_operators().count(), 60);
}

/// Each count the probes are built by is PDFium's, by its recorded answers: it
/// loads no program of a font whose entry is an operand short of the count, and
/// loads one whose DICT has every operator at its count. cff-font's reading as
/// PDFium reads opens each as PDFium does, refusing the short entry at its
/// operator, by the same counts; and so this crate reads a program of each or none.
#[test]
fn each_operand_count_is_pdfium_s() {
    let Some(recorded) = recorded() else {
        return;
    };
    let probes = takes_probes();
    let names: Vec<&str> = probes.iter().map(|probe| &probe.name[..]).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert!(
        recorded.keys().map(|name| &name[..]).eq(sorted),
        "the probes recorded, and the builders'"
    );
    let mut wrong = Vec::new();
    for probe in &probes {
        let name = &probe.name;
        if recorded[name] != probe.loads {
            wrong.push(format!("{name}: PDFium loads {}", recorded[name]));
        }
        let keyed = probe.dict == TakesDict::Font;
        let read = read_as(&probe.program, keyed).program() == FontProgram::Read;
        if read != probe.loads {
            wrong.push(format!("{name}: read here {read}"));
        }
        let mut budget = Budget::new(Limits::DEFAULT);
        let font = FontSet::read(&probe.program, &mut budget, &mut ())
            .and_then(|set| set.font_as(0, Reading::Pdfium, &mut budget, &mut ()));
        let structure = match probe.dict {
            TakesDict::Top => Structure::TopDictIndex,
            TakesDict::Font => Structure::FontDictIndex,
            TakesDict::Private => Structure::PrivateDict,
        };
        let told = match (&font, probe.loads, &probe.entries[..]) {
            (Ok(_), true, _) => true,
            (
                Err(Error::Operands {
                    place,
                    operator,
                    operands,
                    takes: least,
                }),
                false,
                &[(code, short)],
            ) => {
                let said = (place.structure, *operator, *operands, Some(*least));
                said == (structure, code, short, takes(probe.dict, code))
            }
            _ => false,
        };
        if !told {
            wrong.push(format!("{name}: cff-font {:?}", font.err()));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
