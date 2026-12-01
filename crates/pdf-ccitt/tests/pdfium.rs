//! The strict decoder's readings held to PDFium's own, case by case. Each
//! case is in `tests/pdfium` (`cases.tsv`, its bytes in `cases/`, written
//! by `cases.py`): an image's dictionary entries as written (`.dict`) and
//! its `/CCITTFaxDecode` data (`.fax`), with PDFium's answer for it
//! recorded beside it at the pinned build (`chromium-N.txt`, by the
//! repository's `oracle/pdfium.py`, which `oracle/README.md` describes,
//! `fax`): the rows PDFium decodes of the image as an XObject, whether the
//! page draws them, and, as an inline image, how many bytes it keeps and
//! the rows it decodes of them.
//!
//! The crate reads no data as PDFium does: here the strict reading,
//! [`decode_into_with`] under the case's `/DecodeParms` and nothing an
//! image's layer would settle (a `/Columns` of 0 stays 0), is held to the
//! record wherever it is clean, as [`decode`] means it: not refused, no
//! fault, and complete. A clean reading agrees where PDFium's XObject rows
//! are its rows, the page draws them, the inline image's rows are its rows
//! too, and the inline image keeps no more bytes than the reading read, and
//! as many where no end-of-block pattern is promised, which PDFium never
//! reads. Each case is in one of three classes, each held:
//! - clean and agreeing: in neither file;
//! - clean and read otherwise than PDFium: in `differ.tsv`, with why, and
//!   in `readings.tsv`, with the rows the strict reading gives, its end and
//!   the bytes it read;
//! - not clean: in `readings.tsv`, with what the strict reading makes of
//!   it.
//!
//! A line of `readings.tsv` is compared whole with what the test writes of
//! the case, so that the list changes only knowingly. A line of either
//! file names, after the case, the reading it is of: `iso`, the strict
//! reading, or `pdfium`, a reading as PDFium's, which the crate doesn't
//! make, so that no line may have it yet; any other word fails.
//!
//! A case named `clean-...` is data the crate's encoder writes too: each
//! is clean and agrees, and the encoder writes its bytes from the rows
//! read, under the case's parameters, with each end-of-line code ended on
//! a byte where the name has `-fill` ([`Align::EndOfLine`]), which
//! `/DecodeParms` can't say.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use pdf_ccitt::{
    Align, DecodeParms, Decoded, Fault, Options, Params, decode, decode_into_with, encode,
};

/// A row longer than this is written by its length and FNV-1a 64 hash, as
/// the oracle writes it.
const LONG: usize = 64;

/// How many cases are named `clean-...`, so that one renamed isn't
/// dropped from the encoder's test in silence.
const CLEAN: usize = 22;

/// What the oracle answers of an inline image where PDFium finds no image
/// and neither path after it: the rest of the page was lost to a byte of
/// the data that PDFium left unread and then read as content, the start of
/// a string, a hex string, an array or a comment that never ends. It says
/// nothing of the fax data, so the cases keep such bytes out of theirs
/// (`cases.py`), and it is recorded for the one case that asks it.
const CONTENT_LOST: &str = "inline none paths 0";

/// The case with such a byte after its rows.
const UNREAD_STRING: &str = "unread-open-string";

/// The set's folder.
fn set() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pdfium")
}

/// A file's lines that aren't comments, each cut at its tabs.
fn rows(path: &Path) -> Vec<Vec<String>> {
    let text = fs::read_to_string(path).unwrap_or_default();
    (text.lines())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

/// The word a list names the strict reading by.
const ISO: &str = "iso";

/// The word a list names a reading as PDFium's by, which the crate doesn't
/// make: no test holds a line of it.
const PDFIUM: &str = "pdfium";

/// A list's lines under each reading, by the case's name: what each says
/// of the case.
struct Listed {
    file: String,
    iso: BTreeMap<String, String>,
    pdfium: BTreeMap<String, String>,
}

impl Listed {
    /// Whether the case has a line under either reading.
    fn names(&self, name: &str) -> bool {
        self.iso.contains_key(name) || self.pdfium.contains_key(name)
    }
}

/// A file's lines that aren't comments, each a case's name, the reading
/// it is of and what it says of it. A line with nothing after its name, of
/// a reading that is neither [`ISO`] nor [`PDFIUM`], or with nothing after
/// its reading, and a name listed twice under one reading, are said in
/// `wrong`.
fn listed(path: &Path, wrong: &mut Vec<String>) -> Listed {
    let file = path.file_name().unwrap().to_string_lossy().into_owned();
    let mut lines = Listed {
        file: file.clone(),
        iso: BTreeMap::new(),
        pdfium: BTreeMap::new(),
    };
    for row in rows(path) {
        let name = &row[0];
        let reading = row.get(1).map_or("", String::as_str);
        let rest = row.get(2..).map(|rest| rest.join("\t")).unwrap_or_default();
        let under = match reading {
            "" => {
                wrong.push(format!("{name}: in {file} with nothing after its name"));
                continue;
            }
            ISO => &mut lines.iso,
            PDFIUM => &mut lines.pdfium,
            other => {
                wrong.push(format!(
                    "{name}: in {file} under {other:?}, which is neither {ISO} nor {PDFIUM}"
                ));
                continue;
            }
        };
        if rest.trim().is_empty() {
            wrong.push(format!(
                "{name}: in {file} under {reading} with nothing after it"
            ));
        }
        if under.insert(name.clone(), rest).is_some() {
            wrong.push(format!("{name}: twice under {reading} in {file}"));
        }
    }
    lines
}

/// The answers recorded at the pinned build: the set's one
/// `chromium-N.txt`.
fn recorded() -> HashMap<String, String> {
    let files: Vec<PathBuf> = (fs::read_dir(set()).unwrap())
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("chromium-") && name.ends_with(".txt")
        })
        .collect();
    assert_eq!(files.len(), 1, "one recorded answer file: {files:?}");
    (rows(&files[0]).into_iter())
        .map(|r| (r[0].clone(), r[1].clone()))
        .collect()
}

/// A case: its name, data, `/DecodeParms` and whether its `/Decode` is
/// `[1 0]`.
struct Case {
    name: String,
    data: Vec<u8>,
    parms: DecodeParms,
    inverted: bool,
}

/// Every case, as `cases.tsv` lists them.
fn cases() -> Vec<Case> {
    let cases: Vec<Case> = (rows(&set().join("cases.tsv")).iter())
        .map(|row| {
            let name = row[0].clone();
            assert_eq!(row[1], "fax", "{name}: a case of another kind");
            let read = |ext: &str| fs::read(set().join("cases").join(format!("{name}.{ext}")));
            let dict = String::from_utf8(read("dict").unwrap()).unwrap();
            let (parms, inverted) = dictionary(&name, &dict);
            Case {
                data: read("fax").unwrap(),
                name,
                parms,
                inverted,
            }
        })
        .collect();
    assert!(!cases.is_empty());
    cases
}

/// A `.dict` line read by its words, as `cases.py` writes it: `/Width W
/// /Height H`, `/Decode [ 1 0 ]` where it's there, and `/DecodeParms`
/// where it's there, each key in it set and each left out Table 11's
/// default ([`DecodeParms::default`]). The image's size isn't read: the
/// strict reading is of the data and its parameters alone.
fn dictionary(name: &str, dict: &str) -> (DecodeParms, bool) {
    let words: Vec<&str> = dict.split(' ').collect();
    let mut parms = DecodeParms::default();
    let mut inverted = false;
    let mut i = 0;
    while i < words.len() {
        let value = words.get(i + 1).copied().unwrap_or_default();
        let int = || -> i64 {
            (value.parse())
                .unwrap_or_else(|_| panic!("{name}: {} {value} isn't an integer", words[i]))
        };
        let flag = || match value {
            "true" => true,
            "false" => false,
            _ => panic!("{name}: {} {value} isn't true or false", words[i]),
        };
        match words[i] {
            "/Width" | "/Height" => _ = int(),
            "/Decode" => {
                assert_eq!(words[i + 1..i + 5], ["[", "1", "0", "]"], "{name}: /Decode");
                inverted = true;
                i += 3;
            }
            "/DecodeParms" => assert_eq!(value, "<<", "{name}: /DecodeParms"),
            "/K" => parms.k = int(),
            "/Columns" => parms.columns = int(),
            "/Rows" => parms.rows = int(),
            "/EndOfLine" => parms.end_of_line = flag(),
            "/EncodedByteAlign" => parms.encoded_byte_align = flag(),
            "/EndOfBlock" => parms.end_of_block = flag(),
            "/BlackIs1" => parms.black_is_1 = flag(),
            "/DamagedRowsBeforeError" => parms.damaged_rows_before_error = int(),
            ">>" => {
                i += 1;
                continue;
            }
            other => panic!("{name}: {other} in its .dict"),
        }
        i += 2;
    }
    (parms, inverted)
}

/// Rows as the oracle writes an image: `WxH`, then each row `r` and its
/// bytes in hex, a 1 bit where the pixel shows dark, the bits past the
/// width 0, or past [`LONG`] bytes `r#`, its length, `:` and its hash; a
/// row equal to the rows before it folded into theirs as `*N`. A sample of
/// 0 shows dark, but under `/Decode [1 0]`, where a 1 does.
fn shown(params: &Params, pixels: &[u8], inverted: bool) -> String {
    let stride = params.stride();
    let rows: Vec<Vec<u8>> = (pixels.chunks(stride))
        .map(|row| {
            let mut dark: Vec<u8> = row.iter().map(|&b| if inverted { b } else { !b }).collect();
            let past = params.columns % 8;
            if past != 0 {
                *dark.last_mut().unwrap() &= 0xff << (8 - past);
            }
            dark
        })
        .collect();
    let mut out = format!("{}x{}", params.columns, rows.len());
    let mut i = 0;
    while i < rows.len() {
        let j = i + rows[i..].iter().take_while(|row| **row == rows[i]).count();
        out.push_str(" r");
        if rows[i].len() > LONG {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for &b in &rows[i] {
                h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
            }
            write!(out, "#{}:{h:016x}", rows[i].len()).unwrap();
        } else {
            for b in &rows[i] {
                write!(out, "{b:02x}").unwrap();
            }
        }
        if j - i > 1 {
            write!(out, "*{}", j - i).unwrap();
        }
        i = j;
    }
    out
}

/// What the strict reading makes of a case.
enum Reading {
    /// Refused: `refused` and the refusal.
    Refused(String),
    /// Read: the parameters, the rows given, the decode and every fault.
    Read {
        params: Params,
        pixels: Vec<u8>,
        decoded: Decoded,
        faults: Vec<Fault>,
    },
}

impl Reading {
    fn of(case: &Case) -> Reading {
        let params = Params::from(case.parms);
        let options = Options::DEFAULT.with_damaged_rows(case.parms.damaged_rows());
        let mut pixels = Vec::new();
        let mut faults: Vec<Fault> = Vec::new();
        let reading =
            match decode_into_with(&case.data, &params, &options, &mut pixels, &mut faults) {
                Err(refused) => Reading::Refused(format!("refused {refused:?}")),
                Ok(decoded) => Reading::Read {
                    params,
                    pixels,
                    decoded,
                    faults,
                },
            };
        // Clean is what `decode` means by `Ok`.
        assert_eq!(
            decode(&case.data, &params, &options).is_ok(),
            reading.is_clean(),
            "{}: decode's Ok isn't the reading's being clean",
            case.name
        );
        reading
    }

    /// Not refused, no fault, and complete.
    fn is_clean(&self) -> bool {
        match self {
            Reading::Refused(_) => false,
            Reading::Read {
                decoded, faults, ..
            } => faults.is_empty() && decoded.is_complete(),
        }
    }

    /// What the reading makes of the case, as `readings.tsv` says it:
    /// `refused` and the refusal; or the rows given and the decode's end
    /// by its name, then, where the reading is clean, the bytes read and
    /// the rows as [`shown`] writes them, and else each fault and its row
    /// in the order given, where any came.
    fn outcome(&self, case: &Case) -> String {
        match self {
            Reading::Refused(refused) => refused.clone(),
            Reading::Read {
                params,
                pixels,
                decoded,
                faults,
            } => {
                let end = format!("{:?}", decoded.end);
                let end = end.split('(').next().unwrap();
                let mut out = format!("{} rows; end {end}", decoded.rows);
                if self.is_clean() {
                    let rows = shown(params, pixels, case.inverted);
                    write!(out, "; read {}; {rows}", decoded.read).unwrap();
                } else if !faults.is_empty() {
                    let faults: Vec<String> = (faults.iter())
                        .map(|f| format!("{:?} in row {}", f.kind, f.row))
                        .collect();
                    write!(out, "; {}", faults.join(", ")).unwrap();
                }
                out
            }
        }
    }
}

/// Where a clean reading of `case` parts from PDFium's `answer`, each part
/// of it named; none where they agree.
fn parts_from(
    case: &Case,
    params: &Params,
    pixels: &[u8],
    read: usize,
    answer: &str,
) -> Vec<String> {
    let ours = shown(params, pixels, case.inverted);
    let parts: Vec<&str> = answer.split(" ; ").collect();
    let [xobject, drawn, inline] = parts[..] else {
        panic!(
            "{}: a record of other than three parts: {answer}",
            case.name
        );
    };
    let mut wrong = Vec::new();
    if xobject.strip_prefix("xobject ") != Some(ours.as_str()) {
        wrong.push(format!("the XObject's rows ({xobject})"));
    }
    if drawn != "drawn same" {
        wrong.push(format!("the page's drawing ({drawn})"));
    }
    let words: Vec<&str> = inline.split(' ').collect();
    match words[..] {
        ["inline", "end", n, ref image @ .., "paths", _] => {
            if image.join(" ") != ours {
                wrong.push(format!("the inline image's rows ({})", image.join(" ")));
            }
            let n: usize = n.parse().unwrap();
            if n > read || (!case.parms.end_of_block && n != read) {
                wrong.push(format!(
                    "the inline image's end ({n} where {read} were read)"
                ));
            }
        }
        _ => wrong.push(format!("no inline image ({inline})")),
    }
    wrong
}

#[test]
fn the_strict_reading_is_held_to_pdfiums_where_it_is_clean() {
    let recorded = recorded();
    let mut wrong = Vec::new();
    let differ = listed(&set().join("differ.tsv"), &mut wrong);
    let readings = listed(&set().join("readings.tsv"), &mut wrong);
    let cases = cases();
    for case in &cases {
        let name = &case.name;
        let Some(answer) = recorded.get(name) else {
            wrong.push(format!("{name}: no answer recorded"));
            continue;
        };
        if answer.ends_with(CONTENT_LOST) != (name == UNREAD_STRING) {
            wrong.push(format!(
                "{name}: {CONTENT_LOST:?} is recorded for {UNREAD_STRING} and no other case"
            ));
        }
        let reading = Reading::of(case);
        let outcome = reading.outcome(case);
        let in_differ = differ.iso.contains_key(name);
        let listed = readings.iso.get(name);
        let line = format!("{name}\t{ISO}\t{outcome}");
        match &reading {
            Reading::Read {
                params,
                pixels,
                decoded,
                ..
            } if reading.is_clean() => {
                let parts = parts_from(case, params, pixels, decoded.read, answer);
                match (parts.is_empty(), in_differ) {
                    (true, false) => {
                        if listed.is_some() {
                            wrong.push(format!(
                                "{name}: read as PDFium reads it, but in readings.tsv"
                            ));
                        }
                    }
                    (true, true) => {
                        wrong.push(format!("{name}: read as PDFium reads it, but in differ.tsv"))
                    }
                    (false, false) => wrong.push(format!(
                        "{name}: read otherwise than PDFium, in {}: PDFium {answer}; here {}, {} bytes read; in readings.tsv it is\n{line}",
                        parts.join(", "),
                        shown(params, pixels, case.inverted),
                        decoded.read
                    )),
                    (false, true) => {
                        if listed != Some(&outcome) {
                            wrong.push(format!(
                                "{name}: clean and read otherwise than PDFium, and readings.tsv has {listed:?} where the strict reading is\n{line}"
                            ));
                        }
                    }
                }
            }
            _ => {
                if in_differ {
                    wrong.push(format!("{name}: not clean, but in differ.tsv"));
                }
                if listed != Some(&outcome) {
                    wrong.push(format!(
                        "{name}: not clean, and readings.tsv has {listed:?} where the strict reading is\n{line}"
                    ));
                }
            }
        }
    }
    for list in [&differ, &readings] {
        for name in list.iso.keys().chain(list.pdfium.keys()) {
            if !cases.iter().any(|c| &c.name == name) {
                wrong.push(format!("{name}: in {} but no case", list.file));
            }
        }
        for name in list.pdfium.keys() {
            wrong.push(format!(
                "{name}: under {PDFIUM} in {}, a reading the crate doesn't make",
                list.file
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_encoder_writes_the_clean_cases() {
    let mut wrong = Vec::new();
    let differ = listed(&set().join("differ.tsv"), &mut wrong);
    let readings = listed(&set().join("readings.tsv"), &mut wrong);
    let cases = cases();
    let clean: Vec<&Case> = cases
        .iter()
        .filter(|c| c.name.starts_with("clean-"))
        .collect();
    assert_eq!(clean.len(), CLEAN, "the cases named clean-...");
    for case in clean {
        let name = &case.name;
        if differ.names(name) || readings.names(name) {
            wrong.push(format!(
                "{name}: a clean case in differ.tsv or readings.tsv"
            ));
        }
        let reading = Reading::of(case);
        if !reading.is_clean() {
            wrong.push(format!("{name}: not clean: {}", reading.outcome(case)));
        }
        let Reading::Read { params, pixels, .. } = reading else {
            continue;
        };
        // Fill that ends each code on a byte is `/EncodedByteAlign false`,
        // which reads it.
        let written = if name.contains("-fill") {
            params.with_align(Align::EndOfLine)
        } else {
            params
        };
        let mut out = Vec::new();
        match encode(&pixels, &written, &mut out) {
            Ok(_) if out == case.data => {}
            Ok(_) => wrong.push(format!(
                "{name}: encoded as {out:02x?}, where the case is {:02x?}",
                case.data
            )),
            Err(refused) => wrong.push(format!("{name}: the encoder refuses it: {refused:?}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
