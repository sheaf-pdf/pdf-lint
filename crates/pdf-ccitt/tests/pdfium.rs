//! The decoder's two readings held to PDFium's own answers, case by case.
//! Each case is in `tests/pdfium` (`cases.tsv`, its bytes in `cases/`,
//! written by `cases.py`): an image's dictionary entries as written
//! (`.dict`) and its `/CCITTFaxDecode` data (`.fax`), with PDFium's answer
//! for it recorded beside it at the pinned build (`chromium-N.txt`, by the
//! repository's `oracle/pdfium.py`, which `oracle/README.md` describes,
//! `fax`): the rows PDFium decodes of the image as an XObject, whether the
//! page draws them, and, as an inline image, how many bytes it keeps and
//! the rows it decodes of them.
//!
//! **The strict reading**, [`Reading::Iso`]: [`decode_into_with`] under
//! the case's `/DecodeParms` and nothing an image's layer would settle (a
//! `/Columns` of 0 stays 0), is held to the record wherever it is clean,
//! as [`decode`] means it: not refused, no fault, and complete. A clean
//! reading agrees where PDFium's XObject rows are its rows, the page draws
//! them, the inline image's rows are its rows too, and the inline image
//! keeps no more bytes than the reading read, and as many where no
//! end-of-block pattern is promised, which PDFium never reads. Each case is
//! in one of three classes, each held:
//! - clean and agreeing: in neither file under `iso`;
//! - clean and read otherwise than PDFium: in `differ.tsv`, with why, and
//!   in `readings.tsv`, with the rows the strict reading gives, its end and
//!   the bytes it read;
//! - not clean: in `readings.tsv`, with what the strict reading makes of
//!   it.
//!
//! **PDFium's reading**, [`Reading::Pdfium`], is held to the record in
//! every part, on every case: the decoder under [`Params::pdfium`], and
//! under [`Params::pdfium_inline`] where an inline image's end is found,
//! with what PDFium's image layer and page parser do around it done here, by
//! a shim of the test's own ([`Image`], [`kept`]). A case it reads otherwise
//! than PDFium in any part is in `differ.tsv`, with why. A case it reads
//! with a fault, short of the rows asked, refused, or otherwise than PDFium
//! is in `readings.tsv`, with what it makes of it: the XObject's decode,
//! and every part where the case is in `differ.tsv`. And pdf-content-streams'
//! own record of where PDFium ends an inline image of fax data, its `ccf-`
//! cases, is held here too.
//!
//! Reading a dictionary is a caller's, so the test's: each reading is given
//! a case's `/DecodeParms` as it reads them ([`Written`]), which differ
//! where a case writes an integer with a plus sign, a real, or a number
//! where a flag is, the forms PDFium reads its own way.
//!
//! A line of `readings.tsv` is compared whole with what the test writes of
//! the case, so that the list changes only knowingly. A line of either
//! file names, after the case, the reading it is of: `iso`, the strict
//! reading, or `pdfium`; any other word fails.
//!
//! A case named `clean-...` is data the crate's encoder writes too: each
//! is clean and agrees under either reading, and the encoder writes its
//! bytes from the rows read, under the case's parameters, with each
//! end-of-line code ended on a byte where the name has `-fill`
//! ([`Align::EndOfLine`]), which `/DecodeParms` can't say.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use pdf_ccitt::{
    Align, DecodeParms, Decoded, Fault, Options, Params, Polarity, Reading, decode,
    decode_into_with, encode, scan,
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

/// The word a list names PDFium's reading by.
const PDFIUM: &str = "pdfium";

/// What the oracle puts after an inline image's data (`oracle/pdfium.py`,
/// `FAX_TAIL`): so where PDFium ends the image shows in what it keeps.
const TAIL: &[u8] = b" EI 0 0 m 9 9 l S EI 5 5 m 7 7 l S";

/// How many of pdf-content-streams' cases are of fax data, `ccf-...`.
const CCF: usize = 23;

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

/// The answers recorded at the pinned build for the set in `set`: its one
/// `chromium-N.txt`, whatever the build, so that a set with no record, or
/// with two, fails here and says so.
fn recorded(set: &Path) -> HashMap<String, String> {
    let files: Vec<PathBuf> = (fs::read_dir(set).unwrap())
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("chromium-") && name.ends_with(".txt")
        })
        .collect();
    assert_eq!(
        files.len(),
        1,
        "one recorded answer file in {}: {files:?}",
        set.display()
    );
    (rows(&files[0]).into_iter())
        .map(|r| (r[0].clone(), r[1].clone()))
        .collect()
}

/// A case: its name, data, `/DecodeParms` as each reading is given them,
/// whether its `/Decode` is `[1 0]`, and the image's size.
struct Case {
    name: String,
    data: Vec<u8>,
    /// As written, for the strict reading ([`Written::strictly`]).
    parms: DecodeParms,
    /// As PDFium reads the dictionary ([`Written::as_pdfium`]), for
    /// [`Params::pdfium`] and [`Params::pdfium_inline`].
    pdfium: DecodeParms,
    inverted: bool,
    width: u32,
    height: u32,
}

/// A value of `/DecodeParms` as a `.dict` writes it, read for each reading.
/// Reading the dictionary is the caller's, not the crate's, and the two
/// readings part on the forms a few cases ask about: an integer written
/// with a plus sign, a real, and a number where a flag is.
struct Written<'w> {
    case: &'w str,
    key: &'w str,
    value: &'w str,
}

impl Written<'_> {
    /// The integer written, a sign or none before it; `None` for a real,
    /// which is no integer.
    fn integer(&self) -> Option<i64> {
        if self.value.contains('.') {
            let real: f64 = self.value.parse().unwrap_or_else(|_| self.unread());
            assert!(
                real.is_finite(),
                "{}: {} {}",
                self.case,
                self.key,
                self.value
            );
            return None;
        }
        Some(self.value.parse().unwrap_or_else(|_| self.unread()))
    }

    fn unread<T>(&self) -> T {
        panic!("{}: {} {} isn't a number", self.case, self.key, self.value)
    }

    /// An integer key read strictly: the integer written, whatever its
    /// sign; and a real, which Table 11 doesn't have there, as the key left
    /// out (`default`), which is this test's choice of what a strict
    /// caller makes of it.
    fn strictly(&self, default: i64) -> i64 {
        self.integer().unwrap_or(default)
    }

    /// A flag read strictly: `true` or `false`; and a number, which is no
    /// boolean, as the key left out, by the same choice.
    fn flag_strictly(&self, default: bool) -> bool {
        match self.value {
            "true" => true,
            "false" => false,
            _ => {
                self.integer();
                default
            }
        }
    }

    /// An integer key as PDFium reads it into the dictionary's integer,
    /// before [`Params::pdfium`] holds it in 32 bits: one written with no
    /// sign as it is; one written with a sign as it is where a signed
    /// 32-bit integer holds it, and else 0; a real, its integer part,
    /// toward 0.
    fn as_pdfium(&self) -> i64 {
        match self.integer() {
            Some(n) if self.value.starts_with(['+', '-']) => i32::try_from(n).map_or(0, i64::from),
            Some(n) => n,
            None => {
                let whole = self.value.parse::<f64>().unwrap().trunc();
                assert!(
                    whole.abs() < 2_147_483_648.0,
                    "{}: {} {}: a real no case has asked of PDFium",
                    self.case,
                    self.key,
                    self.value
                );
                whole as i64
            }
        }
    }

    /// A flag as PDFium reads it: `true`, or a number whose integer, read
    /// as [`as_pdfium`](Written::as_pdfium) reads it, isn't 0.
    fn flag_as_pdfium(&self) -> bool {
        match self.value {
            "true" => true,
            "false" => false,
            _ => self.as_pdfium() != 0,
        }
    }
}

/// Every case, as `cases.tsv` lists them.
fn cases() -> Vec<Case> {
    let cases: Vec<Case> = (rows(&set().join("cases.tsv")).iter())
        .map(|row| {
            let name = row[0].clone();
            assert_eq!(row[1], "fax", "{name}: a case of another kind");
            let read = |ext: &str| fs::read(set().join("cases").join(format!("{name}.{ext}")));
            let dict = String::from_utf8(read("dict").unwrap()).unwrap();
            let data = read("fax").unwrap();
            dictionary(name, &dict, data)
        })
        .collect();
    assert!(!cases.is_empty());
    cases
}

/// A `.dict` line read by its words, as `cases.py` writes it: `/Width W
/// /Height H`, `/Decode [ 1 0 ]` where it's there, and `/DecodeParms`
/// where it's there, each key in it set and each left out Table 11's
/// default ([`DecodeParms::default`]), once as written and once as PDFium
/// reads its values ([`Written`]). The strict reading is of the data and
/// its parameters alone; PDFium's reads the image's size too.
fn dictionary(name: String, dict: &str, data: Vec<u8>) -> Case {
    let words: Vec<&str> = dict.split(' ').collect();
    let mut parms = DecodeParms::default();
    let mut pdfium = DecodeParms::default();
    let mut inverted = false;
    let (mut width, mut height) = (None, None);
    let mut i = 0;
    while i < words.len() {
        let value = words.get(i + 1).copied().unwrap_or_default();
        let written = Written {
            case: &name,
            key: words[i],
            value,
        };
        let size = || -> u32 {
            (value.parse()).unwrap_or_else(|_| panic!("{name}: {} {value} isn't a size", words[i]))
        };
        // A key's field in each reading's parameters, set as that reading
        // reads the value.
        macro_rules! integer {
            ($field:ident) => {{
                parms.$field = written.strictly(parms.$field);
                pdfium.$field = written.as_pdfium();
            }};
        }
        macro_rules! flag {
            ($field:ident) => {{
                parms.$field = written.flag_strictly(parms.$field);
                pdfium.$field = written.flag_as_pdfium();
            }};
        }
        match words[i] {
            "/Width" => width = Some(size()),
            "/Height" => height = Some(size()),
            "/Decode" => {
                assert_eq!(words[i + 1..i + 5], ["[", "1", "0", "]"], "{name}: /Decode");
                inverted = true;
                i += 3;
            }
            "/DecodeParms" => assert_eq!(value, "<<", "{name}: /DecodeParms"),
            "/K" => integer!(k),
            "/Columns" => integer!(columns),
            "/Rows" => integer!(rows),
            "/EndOfLine" => flag!(end_of_line),
            "/EncodedByteAlign" => flag!(encoded_byte_align),
            "/EndOfBlock" => flag!(end_of_block),
            "/BlackIs1" => flag!(black_is_1),
            "/DamagedRowsBeforeError" => integer!(damaged_rows_before_error),
            ">>" => {
                i += 1;
                continue;
            }
            other => panic!("{name}: {other} in its .dict"),
        }
        i += 2;
    }
    let (Some(width), Some(height)) = (width, height) else {
        panic!("{name}: no /Width or /Height in its .dict");
    };
    Case {
        name,
        data,
        parms,
        pdfium,
        inverted,
        width,
        height,
    }
}

/// Rows `columns` wide as the oracle writes an image: `WxH`, then each row
/// `r` and its bytes in hex, a 1 bit where the pixel shows dark, the bits
/// past the width 0, or past [`LONG`] bytes `r#`, its length, `:` and its
/// hash; a row equal to the rows before it folded into theirs as `*N`. A
/// sample of 0 shows dark, but under `/Decode [1 0]`, where a 1 does.
fn shown(columns: u32, pixels: &[u8], inverted: bool) -> String {
    let stride = (columns as usize).div_ceil(8);
    let rows: Vec<Vec<u8>> = (pixels.chunks(stride))
        .map(|row| {
            let mut dark: Vec<u8> = row.iter().map(|&b| if inverted { b } else { !b }).collect();
            let past = columns % 8;
            if past != 0 {
                *dark.last_mut().unwrap() &= 0xff << (8 - past);
            }
            dark
        })
        .collect();
    let mut out = format!("{}x{}", columns, rows.len());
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
enum Strict {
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

impl Strict {
    fn of(case: &Case) -> Strict {
        let params = Params::from(case.parms);
        let options = Options::DEFAULT.with_damaged_rows(case.parms.damaged_rows());
        let mut pixels = Vec::new();
        let mut faults: Vec<Fault> = Vec::new();
        let reading =
            match decode_into_with(&case.data, &params, &options, &mut pixels, &mut faults) {
                Err(refused) => Strict::Refused(format!("refused {refused:?}")),
                Ok(decoded) => Strict::Read {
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
            Strict::Refused(_) => false,
            Strict::Read {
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
            Strict::Refused(refused) => refused.clone(),
            Strict::Read {
                params,
                pixels,
                decoded,
                faults,
            } => {
                let end = format!("{:?}", decoded.end);
                let end = end.split('(').next().unwrap();
                let mut out = format!("{} rows; end {end}", decoded.rows);
                if self.is_clean() {
                    let rows = shown(params.columns, pixels, case.inverted);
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
    let ours = shown(params.columns, pixels, case.inverted);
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
    let recorded = recorded(&set());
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
        let reading = Strict::of(case);
        let outcome = reading.outcome(case);
        let in_differ = differ.iso.contains_key(name);
        let listed = readings.iso.get(name);
        let line = format!("{name}\t{ISO}\t{outcome}");
        match &reading {
            Strict::Read {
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
                        shown(params.columns, pixels, case.inverted),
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
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// PDFium's image layer around its fax decoder, for an image `width` by
/// `height`, as the record shows it does for any filter, and as an image
/// layer over this crate does it (the test's shim of it): no image of no
/// data, nor where the decoder isn't made ([`Params::pdfium`] refuses), nor
/// where the decoder's row is fewer bytes than the image's; the decoder
/// asked for the image's height of rows, whatever `/Rows` counts, which are
/// the rows [`Params::pdfium`] states; each row the image's width, a wider
/// one cut and a narrower one white from where it ends; and rows that never
/// came sample 0, under either polarity.
struct Image<'c> {
    case: &'c Case,
}

/// What PDFium's reading makes of a case's data, as an image: the decode
/// and the faults met, and the image's rows where it has any.
struct Drawn {
    decoded: Decoded,
    faults: Vec<Fault>,
    /// The image's rows as [`shown`] writes them, or `None` where PDFium
    /// would make no image.
    rows: Option<String>,
}

impl Image<'_> {
    /// The image of `data` under PDFium's reading, or the refusal where no
    /// decoder is made of the case's parameters.
    fn of(&self, data: &[u8]) -> Result<Drawn, String> {
        let case = self.case;
        let params = Params::pdfium(case.pdfium, case.width, case.height)
            .map_err(|refused| format!("refused {refused:?}"))?;
        let options = Options::DEFAULT.with_reading(Reading::Pdfium);
        let mut pixels = Vec::new();
        let mut faults: Vec<Fault> = Vec::new();
        let decoded = decode_into_with(data, &params, &options, &mut pixels, &mut faults)
            .map_err(|refused| format!("refused {refused:?}"))?;
        let narrow = params.stride() < (case.width as usize).div_ceil(8);
        let rows = (!data.is_empty() && !narrow)
            .then(|| shown(case.width, &self.rows(&params, &pixels), case.inverted));
        Ok(Drawn {
            decoded,
            faults,
            rows,
        })
    }

    /// The decoder's rows made the image's: its width of each, and its
    /// height of them.
    fn rows(&self, params: &Params, pixels: &[u8]) -> Vec<u8> {
        let (width, height) = (self.case.width as usize, self.case.height as usize);
        let stride = width.div_ceil(8);
        let mut image = vec![0; stride * height];
        let white = match params.polarity {
            Polarity::WhiteIs1 => 1,
            Polarity::BlackIs1 => 0,
        };
        let columns = params.columns as usize;
        for (y, row) in pixels.chunks(params.stride()).enumerate().take(height) {
            for x in 0..width {
                let bit = if x < columns {
                    row[x / 8] >> (7 - x % 8) & 1
                } else {
                    white
                };
                image[y * stride + x / 8] |= bit << (7 - x % 8);
            }
        }
        image
    }
}

/// Where PDFium's page parser ends an inline image whose fax decoder
/// stopped at byte `read` of `content`, everything after `ID`: at the end
/// of the last word before the next `EI` from there, and never before
/// `read`; or nowhere, no image, where no `EI` follows. Its white-space is
/// PDFium's, 0x80 and 0xFF among it.
fn kept(content: &[u8], read: usize) -> Option<usize> {
    const WHITE_SPACE: &[u8] = b"\x00\x09\x0a\x0c\x0d\x20\x80\xff";
    const DELIMITERS: &[u8] = b"()<>[]{}/%";
    let (mut at, mut last) = (read, read);
    while at < content.len() {
        if WHITE_SPACE.contains(&content[at]) {
            at += 1;
            continue;
        }
        let start = at;
        at += 1;
        if !DELIMITERS.contains(&content[start]) || content[start] == b'/' {
            while at < content.len()
                && !WHITE_SPACE.contains(&content[at])
                && !DELIMITERS.contains(&content[at])
            {
                at += 1;
            }
        }
        if &content[start..at] == b"EI" {
            return Some(last);
        }
        last = at;
    }
    None
}

/// Where PDFium ends an inline image of fax data, of `parms` and of an
/// image `width` by `height`, followed in the page's content by `content`:
/// the bytes it keeps, or `None` where it makes no image. Its decoder reads
/// the rows it's made with ([`Params::pdfium_inline`]) of everything after
/// `ID`.
fn inline_end(parms: DecodeParms, width: u32, height: u32, content: &[u8]) -> Option<usize> {
    let params = Params::pdfium_inline(parms, width, height).ok()?;
    let options = Options::DEFAULT.with_reading(Reading::Pdfium);
    let decoded = scan(content, &params, &options).unwrap();
    kept(content, decoded.read)
}

/// What PDFium's reading makes of a case, each of the record's three
/// parts as the record words it (without the paths drawn after the inline
/// image, which are the page parser's), and the XObject's decode.
struct Answer {
    /// The XObject's image, its rows or `no-bitmap`.
    xobject: String,
    /// Whether the page draws it: `same` where there's an image, `nothing`
    /// where there's none.
    drawn: &'static str,
    /// The inline image: `end N` and its rows, or `none`.
    inline: String,
    /// What `readings.tsv` says of the XObject's decode: `refused` and why,
    /// or its rows, its end, the bytes it read and each fault and its row.
    decode: String,
    /// Whether the decode is refused, met a fault or is short of the rows
    /// asked: so it's in `readings.tsv` whatever the record says.
    listed: bool,
}

impl Answer {
    fn of(case: &Case) -> Answer {
        let image = Image { case };
        let (xobject, decode, listed) = match image.of(&case.data) {
            Err(refused) => (None, refused, true),
            Ok(Drawn {
                decoded,
                faults,
                rows,
            }) => {
                let end = format!("{:?}", decoded.end);
                let end = end.split('(').next().unwrap();
                let mut out = format!("{} rows; end {end}; read {}", decoded.rows, decoded.read);
                for (i, f) in faults.iter().enumerate() {
                    let then = if i == 0 { "; " } else { ", " };
                    write!(out, "{then}{:?} in row {}", f.kind, f.row).unwrap();
                }
                let listed = !faults.is_empty() || !decoded.is_complete();
                (rows, out, listed)
            }
        };
        let content = [case.data.as_slice(), TAIL].concat();
        let inline = match inline_end(case.pdfium, case.width, case.height, &content) {
            None => "none".to_string(),
            Some(n) => {
                let rows = match image.of(&content[..n]) {
                    Ok(Drawn {
                        rows: Some(rows), ..
                    }) => rows,
                    _ => "no-bitmap".to_string(),
                };
                format!("end {n} {rows}")
            }
        };
        Answer {
            drawn: if xobject.is_some() { "same" } else { "nothing" },
            xobject: xobject.unwrap_or_else(|| "no-bitmap".to_string()),
            inline,
            decode,
            listed,
        }
    }

    /// Where it parts from PDFium's `answer`, each part named; none where
    /// it's the same in every part.
    fn parts_from(&self, name: &str, answer: &str) -> Vec<String> {
        let parts: Vec<&str> = answer.split(" ; ").collect();
        let [xobject, drawn, inline] = parts[..] else {
            panic!("{name}: a record of other than three parts: {answer}");
        };
        let mut wrong = Vec::new();
        if xobject.strip_prefix("xobject ") != Some(self.xobject.as_str()) {
            wrong.push(format!("the XObject's rows ({xobject})"));
        }
        if drawn.strip_prefix("drawn ") != Some(self.drawn) {
            wrong.push(format!("the page's drawing ({drawn})"));
        }
        let inline = (inline.strip_prefix("inline "))
            .and_then(|i| i.rsplit_once(" paths "))
            .map(|(i, _)| i);
        if inline != Some(self.inline.as_str()) {
            wrong.push(format!("the inline image ({})", inline.unwrap_or("?")));
        }
        wrong
    }

    /// The whole of it, as `readings.tsv` says it of a case in
    /// `differ.tsv`.
    fn whole(&self) -> String {
        format!(
            "{}; xobject {}; drawn {}; inline {}",
            self.decode, self.xobject, self.drawn, self.inline
        )
    }
}

#[test]
fn pdfiums_reading_is_held_to_pdfiums_own() {
    let recorded = recorded(&set());
    let mut wrong = Vec::new();
    let differ = listed(&set().join("differ.tsv"), &mut wrong);
    let readings = listed(&set().join("readings.tsv"), &mut wrong);
    for case in &cases() {
        let name = &case.name;
        let Some(answer) = recorded.get(name) else {
            wrong.push(format!("{name}: no answer recorded"));
            continue;
        };
        let ours = Answer::of(case);
        let parts = ours.parts_from(name, answer);
        let in_differ = differ.pdfium.contains_key(name);
        let listed = readings.pdfium.get(name);
        let here = format!(
            "xobject {}; drawn {}; inline {}",
            ours.xobject, ours.drawn, ours.inline
        );
        match (parts.is_empty(), in_differ) {
            (true, false) => {
                let line = ours.listed.then_some(&ours.decode);
                if listed != line {
                    wrong.push(format!(
                        "{name}: read as PDFium reads it, and readings.tsv has {listed:?} where \
                         it is to have {line:?}: in readings.tsv it is\n{name}\t{PDFIUM}\t{}",
                        ours.decode
                    ));
                }
            }
            (true, true) => wrong.push(format!(
                "{name}: read as PDFium reads it, but in differ.tsv under {PDFIUM}"
            )),
            (false, false) => wrong.push(format!(
                "{name}: read otherwise than PDFium, in {}: PDFium {answer}; here {here}; in \
                 readings.tsv it is\n{name}\t{PDFIUM}\t{}",
                parts.join(", "),
                ours.whole()
            )),
            (false, true) => {
                if listed != Some(&ours.whole()) {
                    wrong.push(format!(
                        "{name}: read otherwise than PDFium, and readings.tsv has {listed:?} \
                         where the reading is\n{name}\t{PDFIUM}\t{}",
                        ours.whole()
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// pdf-content-streams' set, where PDFium's ends of inline images are
/// recorded.
fn content_streams() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../pdf-content-streams/tests/pdfium")
}

/// An oracle's word for bytes back as the bytes (`oracle/pdfium.py`,
/// `esc`): printable ASCII as it is, any other byte `%XX`, none `%`; past
/// [`LONG`] bytes, `#` its length `:` its hash, which is compared as that.
fn unescaped(word: &str) -> Vec<u8> {
    if word == "%" {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut bytes = word.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex: String = bytes.by_ref().take(2).map(char::from).collect();
            out.push(u8::from_str_radix(&hex, 16).unwrap());
        } else {
            out.push(b);
        }
    }
    out
}

/// Bytes as the oracle's word for them, past [`LONG`] bytes: `#` their
/// length, `:` and their FNV-1a 64 hash.
fn hashed(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    format!("#{}:{h:016x}", bytes.len())
}

/// An inline image's dictionary as pdf-content-streams' `ccf-` cases write
/// it, read by its words: `/W`, `/H`, `/BPC 1`, `/CS /G`, `/F /CCF` or `/F
/// [/CCF]`, and `/DP << ... >>` or `/DP [<< ... >>]`, its keys those of a
/// `.dict`. Any other word fails, by the case's name.
fn inline_dictionary(name: &str, words: &str) -> (DecodeParms, u32, u32) {
    let words: Vec<&str> = (words.split_ascii_whitespace())
        .map(|w| w.trim_start_matches('[').trim_end_matches(']'))
        .filter(|w| !w.is_empty())
        .collect();
    assert_eq!(words.first(), Some(&"BI"), "{name}: no BI");
    let mut parms = DecodeParms::default();
    let (mut width, mut height) = (None, None);
    let mut i = 1;
    while i < words.len() {
        let value = words.get(i + 1).copied().unwrap_or_default();
        let int = || -> i64 { value.parse().unwrap_or_else(|_| panic!("{name}: {value}")) };
        let flag = || match value {
            "true" => true,
            "false" => false,
            _ => panic!("{name}: {} {value} isn't true or false", words[i]),
        };
        match words[i] {
            "/W" => width = Some(int() as u32),
            "/H" => height = Some(int() as u32),
            "/BPC" => assert_eq!(value, "1", "{name}: /BPC"),
            "/CS" => assert_eq!(value, "/G", "{name}: /CS"),
            "/F" => assert_eq!(value, "/CCF", "{name}: /F"),
            "/DP" => assert_eq!(value, "<<", "{name}: /DP"),
            ">>" => {
                i += 1;
                continue;
            }
            "/K" => parms.k = int(),
            "/Columns" => parms.columns = int(),
            "/Rows" => parms.rows = int(),
            "/EndOfLine" => parms.end_of_line = flag(),
            "/EncodedByteAlign" => parms.encoded_byte_align = flag(),
            "/EndOfBlock" => parms.end_of_block = flag(),
            "/BlackIs1" => parms.black_is_1 = flag(),
            other => panic!("{name}: {other} in its inline image's dictionary"),
        }
        i += 2;
    }
    (parms, width.unwrap(), height.unwrap())
}

/// pdf-content-streams' record of where PDFium ends each inline image of
/// fax data, its `ccf-` cases, held to PDFium's reading and the page
/// parser's rule ([`kept`]): the bytes kept are those recorded, or none
/// where no image is.
#[test]
fn pdfiums_reading_ends_the_content_streams_inline_images_where_pdfium_does() {
    let set = content_streams();
    let record = recorded(&set);
    let names: Vec<String> = (rows(&set.join("cases.tsv")).into_iter())
        .map(|r| r[0].clone())
        .filter(|name| name.starts_with("ccf-"))
        .collect();
    assert_eq!(names.len(), CCF, "pdf-content-streams' ccf- cases");
    let mut wrong = Vec::new();
    for name in &names {
        let content = fs::read(set.join("cases").join(format!("{name}.content"))).unwrap();
        let at = (content.windows(4).position(|w| w == b" ID "))
            .unwrap_or_else(|| panic!("{name}: no ID"));
        let (words, after) = (&content[..at], &content[at + 4..]);
        let (parms, width, height) = inline_dictionary(name, &String::from_utf8_lossy(words));
        let ours = inline_end(parms, width, height, after).map(|n| &after[..n]);
        let Some(answer) = record.get(name) else {
            wrong.push(format!("{name}: no answer recorded"));
            continue;
        };
        let raw = (answer.strip_prefix("image matrix "))
            .and_then(|rest| rest.split(" raw ").nth(1))
            .map(|rest| rest.split(' ').next().unwrap());
        let same = match (raw, ours) {
            (None, None) => true,
            (Some(raw), Some(ours)) if raw.starts_with('#') => raw == hashed(ours),
            (Some(raw), Some(ours)) => unescaped(raw) == ours,
            _ => false,
        };
        if !same {
            wrong.push(format!(
                "{name}: PDFium keeps {raw:?}, and here {:?}",
                ours.map(String::from_utf8_lossy)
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
        let reading = Strict::of(case);
        if !reading.is_clean() {
            wrong.push(format!("{name}: not clean: {}", reading.outcome(case)));
        }
        let Strict::Read { params, pixels, .. } = reading else {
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
