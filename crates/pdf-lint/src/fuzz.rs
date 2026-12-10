//! What the fuzz target checks, which a unit test checks too: on any
//! bytes, a file is read beside its reading, so that its content is read
//! too, and checked without a panic, in the same way twice, once as the
//! walk's entry checks a reading and once as the crate's `check` checks
//! the bytes, which opens them itself, or says that the file is locked;
//! its text report holding no control or format character, line or
//! paragraph separator but its lines' ends, with every finding's bytes
//! inside what was read, the file or a stream's decoded data, an object
//! stream's as the document holds it and a content stream's or the
//! metadata stream's as the reading decodes it again, and shown as the
//! text report shows them ([`Snippets`]), escaped; what its content finds,
//! what its fonts' streams say of their text and what their reads find,
//! what its catalog's XMP packet tells where the reading decodes it, what
//! an earlier revision's objects that a later one wrote over or freed
//! tell, read as that revision was written, and what a linearized file's
//! linearization is, or was before an update voided it, moving nothing
//! else a check of its document alone finds, which reads no stream's data
//! but a packet in plain view, no earlier revision and no linearization,
//! under the extensions the reading's check declares too ([`alone`],
//! [`reading_alone`]); and its newest update alone set against its
//! previous revision, read as it was written, when it has an incremental
//! update, as the crate's `check` does it ([`Options::last_update`]). It
//! reads under small limits ([`options`], and 4 MiB of content and 4 MiB
//! of fonts' streams in [`setting`]), so that a run tries more inputs.
//! It's compiled only for tests and under cargo-fuzz's `--cfg fuzzing`;
//! the files for the fuzzer to begin from, [`seeds`], only for the tests,
//! which write them.
//!
//! It checks against the embedded model
//! ([`Model::embedded`](crate::Model::embedded)), which its options name
//! as the binary's do by default, and which keeps what it parses of the
//! model's predicates for the process:
//! the predicates of the model's own rows, parsed from its cells, never an
//! input's text, so what a run finds of one input rests on none before it.

use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
use pdf_structure::pdf_crypt;
#[cfg(test)]
use pdf_structure::pdf_crypt::writer::{Kind, Settings};
#[cfg(test)]
use pdf_structure::write;

use crate::bytes::{self, WithReading};
use crate::check::own::{Own, Version};
use crate::check::{
    CHECKSUM, Exempt, Finding, Hold, Made, OpenError, Options, Report, Rule, Snippets, Unchecked,
    UnlistedIn, WRITTEN_OVER, check as check_bytes, check_source as check, check_with_reading,
    checksummed, escapes,
};
#[cfg(test)]
use crate::object::Object;
use crate::object::{ObjectId, Span};
use crate::source::{Document, Encryption, Source};

/// How many bytes a stream decodes to at most as the fuzz target reads a
/// file: 1 MiB.
const STREAM_BYTES: usize = 1 << 20;

/// How many bytes of decoded streams a reading keeps at most in the fuzz
/// target: 4 MiB.
const MEMORY: usize = 4 << 20;

/// The bounds the fuzz target reads under: a stream decodes to at most
/// 1 MiB, and a reading's streams to 4 MiB, as [`setting`]'s options have
/// the crate's check read a file too; and the rules the tool reads by, ISO
/// 32000-2's, whose recovery is the verified one.
pub fn options() -> bytes::Options<'static> {
    let mut options = bytes::Options::DEFAULT;
    options.bounds.stream_bytes = STREAM_BYTES;
    options.bounds.memory = MEMORY;
    options.rules = bytes::Rules::Iso;
    options
}

/// `file` read whole under [`options`], its reading kept beside it, as of
/// the cross-reference section at `section` when there's one.
fn read(file: &[u8], section: Option<usize>) -> WithReading<&[u8]> {
    let mut options = options();
    options.section = section;
    WithReading::new(file, &options).expect("a file in memory reads")
}

/// The fuzz target's body: `data`'s first two bytes choose how the file
/// after them is held and checked ([`setting`]), and the rest is the file,
/// read under [`options`].
pub fn check_file(data: &[u8]) {
    let (choice, file) = match data {
        [a, b, file @ ..] => (u16::from_le_bytes([*a, *b]), file),
        _ => (0, data),
    };
    let doc = read(file, None);
    let (hold, options) = setting(choice, doc.document());
    let report = check_with_reading(&doc, &hold, &options);
    // The crate's check of the bytes, which reads them itself, as this
    // read them, under the bounds its options give: the same, or that the
    // file is locked, with no password given.
    let locked = *doc.document().encryption() == Encryption::Locked;
    match check_bytes(file, &hold, &options) {
        Ok(again) => {
            assert!(!locked, "a locked file is checked");
            assert_eq!(report, again, "a check is the same twice");
        }
        Err(error) => {
            assert!(locked, "a file that opens isn't checked: {error}");
            let needs = matches!(error, OpenError::Locked { given: false });
            assert!(needs, "a locked file, no password given: {error:?}");
        }
    }
    let (alone, again) = alone(&doc, &hold, &options, &report);
    reading_alone(again.as_ref().unwrap_or(&report), &alone);
    let mut lengths = BTreeMap::new();
    let mut snippets = Snippets::new(file, &options);
    // Each finding's code is its rule's name, or that, `/` and a kind's,
    // and one of those a finding can have, as every check holds its own
    // report to; held here too, as the oracle of the codes.
    crate::check::codes_held(&report.findings);
    // What a finding's bytes aren't shown as: all but printable ASCII and
    // the mark of a cut.
    let unshown = |c: char| !matches!(c, ' '..='~' | '…');
    for finding in &report.findings {
        if let Some(at) = finding.at {
            assert!(
                within(&doc, file, at.lower(), &mut lengths),
                "{finding}: its bytes are out of what was read"
            );
        }
        // Its bytes as the text report shows them: there where it has
        // bytes, and printable ASCII but the mark of a cut.
        let line = snippets.line(finding);
        assert_eq!(line.is_some(), finding.at.is_some(), "{finding}");
        if let Some(line) = line.filter(|line| line.contains(unshown)) {
            panic!("{finding}: its bytes are shown unescaped: {line:?}");
        }
    }
    // The text report writes no control or format character, line or
    // paragraph separator of the file's: each of its lines is one line. A
    // control character as std's own table has it too, so this doesn't
    // rest on the escape's reading alone.
    let text = report.to_string();
    let stray = |c: char| c.is_control() || escapes(c);
    if let Some(line) = text.split('\n').find(|line| line.contains(stray)) {
        panic!("a line of the text report holds what it escapes: {line:?}");
    }
    let _ = report.objects();
    // Its newest update alone, set against the revision before it, read
    // as it was written, as the crate's check does both.
    if doc.document().update().is_some() && !locked {
        let options = Options {
            paths: true,
            last_update: true,
            ..options
        };
        let report = check_bytes(file, &hold, &options)
            .unwrap_or_else(|error| panic!("a file with an update: {error}"));
        let before = (report.before.as_deref()).expect("the revision before the update");
        assert_eq!(before.before, None);
        // The revision before's findings have their bytes too, read from
        // it: shown as the update's are.
        let mut snippets = Snippets::before(file, &options);
        for finding in &before.findings {
            let line = snippets.line(finding);
            assert_eq!(line.is_some(), finding.at.is_some(), "{finding}");
            if let Some(line) = line.filter(|line| line.contains(unshown)) {
                panic!("{finding}: its bytes are shown unescaped: {line:?}");
            }
        }
        let _ = report.since(before);
        let _ = report.by_path(before);
        let _ = report.beyond(&[before]);
    }
}

/// How `choice`'s bits hold and check `doc`: every object built or merged,
/// or only every other one; as one table an object; deprecations found;
/// unlisted keys found in built objects, all or none; at the file's version,
/// 1.0's or 2.0's; with paths recorded; under some extensions; with keys
/// exempt; unused resources found; a linearization's departures found. Its
/// content within 4 MiB decoded, and its fonts' streams within 4 MiB, so
/// that a check keeps within the fuzz target's time for an input.
pub fn setting(choice: u16, doc: &Document) -> (Hold, Options) {
    let bit = |n: u16| choice & (1 << n) != 0;
    let made = if bit(0) { Made::Built } else { Made::Merged };
    let hold = match bit(1) {
        false => Hold::All(made),
        true => Hold::Only(
            doc.ids()
                .into_iter()
                .step_by(2)
                .map(|id| (id.own(), made))
                .collect(),
        ),
    };
    let names = ["ADBE_Extn3", "ETSI_PAdES", "Malforms", "ISO_19005_3"];
    let options = Options {
        version: match (choice >> 6) & 3 {
            1 => Some(Version::new(1, 0)),
            2 => Some(Version::new(2, 0)),
            _ => None,
        },
        exempt: match bit(8) {
            false => Vec::new(),
            true => vec![Exempt {
                name: b"Writer".to_vec(),
                prefix: true,
            }],
        },
        paths: bit(9),
        one_table: bit(2),
        unlisted: match (choice >> 4) & 3 {
            1 => UnlistedIn::All,
            2 => UnlistedIn::Never,
            _ => UnlistedIn::Built,
        },
        deprecations: bit(3),
        unused: bit(11),
        departures: bit(12),
        extensions: match bit(10) {
            false => BTreeSet::new(),
            true => names.iter().map(|name| name.to_string()).collect(),
        },
        content_budget: Some(4 << 20),
        font_budget: Some(4 << 20),
        stream_bytes: Some(STREAM_BYTES),
        memory: Some(MEMORY),
        ..Options::default()
    };
    (hold, options)
}

/// `doc`'s document checked alone, holding what `hold` does, under
/// `options` and the extensions `beside`, its check beside its reading,
/// declares, so that the two walks read the model alike where a packet
/// only the reading decodes, filtered or encrypted, declares one; and,
/// where the document alone declares more still, as a packet it holds in
/// plain view that the reading doesn't read whole does (one past the
/// reading's cap on a stream's data), the check beside its reading again
/// under those, else none.
fn alone(
    doc: &WithReading<&[u8]>,
    hold: &Hold,
    options: &Options,
    beside: &Report,
) -> (Report, Option<Report>) {
    let under = |extensions: &BTreeSet<String>| Options {
        extensions: options.extensions.union(extensions).cloned().collect(),
        ..options.clone()
    };
    let alone = check(doc.document(), hold, &under(&beside.extensions));
    let again = (alone.extensions != beside.extensions)
        .then(|| check_with_reading(doc, hold, &under(&alone.extensions)));
    (alone, again)
}

/// The rules that find what's in content, and nothing else.
const CONTENT: [Rule; 7] = [
    Rule::Balance,
    Rule::Marked,
    Rule::Operator,
    Rule::Operands,
    Rule::Resource,
    Rule::Unused,
    Rule::Content,
];

/// Whether `finding` is a font descriptor's `/CapHeight` missing: what
/// the model's `fn:FontHasLatinChars()` decides, which a font's
/// `/ToUnicode` can, read beside a reading alone.
fn cap_height(finding: &Finding) -> bool {
    finding.rule == Rule::Missing
        && finding.key == "CapHeight"
        && finding.table.starts_with("FontDescriptor")
}

/// Whether `row` is one `fn:FontHasLatinChars()` stood in the way of.
fn latin_row(row: &Unchecked) -> bool {
    row.why == "fn:FontHasLatinChars"
}

/// Whether `row` is the catalog's XMP packet's: not read whole, or at all,
/// or what it tells not placed.
fn packet_row(row: &Unchecked) -> bool {
    (row.column, row.table.as_str(), row.key.as_str()) == ("-", "Metadata", "-")
}

/// That `beside`, a check of a file beside its reading
/// ([`check_with_reading`]), is `alone`, a check of its document alone,
/// which reads no stream's data, no earlier revision's objects and no
/// linearization, and what those tell.
///
/// What streams' data tells: content's own, what a font's `/ToUnicode`,
/// embedded CMap or glyphs say of whether it has Latin characters, and what
/// the read of a font that asks one finds, which alone doesn't read; that a
/// content or metadata stream's Flate checksum doesn't match, which the
/// content pass and the packet's read, reading it whole past that
/// ([`checksummed`]), find in the reader's words, a [`Rule::Reader`]
/// finding, where the reader tells it only of an object stream it decodes;
/// and what the catalog's XMP packet tells, which the reading decodes,
/// filtered or encrypted, where alone reads one only in plain view, and so
/// one past the reading's cap on a stream's data that the reading doesn't:
/// its [`Rule::Xmp`] findings, and its rows not checked (`Metadata`, `-`
/// and `-`), either way. What it declares, `alone` is checked under too
/// ([`alone`]). The same findings but content's rules', `font`'s, a font
/// descriptor's `missing CapHeight`, the checksum's and `xmp`'s, in the
/// same order, and alone's `missing CapHeight` and checksum beside too; the
/// same rows not checked, but content's and the fonts', their column `-`,
/// added, the packet's either way, and `fn:FontHasLatinChars`'s, as many or
/// fewer; and the same counts, but units of content read and unused
/// resources, which `alone` has none of. Nor color spaces, which no
/// stream's data says.
///
/// What an earlier revision's objects that a later revision wrote over or
/// freed tell, read as that revision had them, only in an earlier trailer,
/// where alone counts a check not made for that ([`WRITTEN_OVER`]): at a
/// table and key where alone counts one, the findings in an earlier
/// trailer, the other rows not checked and the keys deprecated or ignored
/// may be others, the object read checked as its row asks; and those rows
/// as many or fewer. A key no row lists, counted unlisted alone, is
/// unlisted beside too, its finding the object's value, not the reference,
/// but where the walk checks that object as a metadata stream or as
/// associated files, which no row lists either (`Metadata`, `AF`): there
/// it's a key checked, not unlisted. So the keys checked are as many, but
/// one more for each of those, and at most one fewer for each reference
/// read, as a null is no entry.
///
/// What a linearized file's linearization is: its findings
/// ([`Rule::Linearization`]), that an update voided it
/// ([`Rule::Updated`]), its rows not checked, their column `-`, its
/// departures counted and its verdict, of which alone has none.
fn reading_alone(beside: &Report, alone: &Report) {
    // Where alone counts an earlier revision's object not read, by table
    // and key, and how many references to one it counts so.
    let over: BTreeSet<(&str, &str)> = (alone.unchecked.keys())
        .filter(|row| row.why == WRITTEN_OVER)
        .map(|row| (row.table.as_str(), row.key.as_str()))
        .collect();
    let read_at = |table: &str, key: &str| over.contains(&(table, key));
    let references = |report: &Report| -> usize {
        (report.unchecked.iter())
            .filter(|(row, _)| row.why == WRITTEN_OVER && row.column == "Type")
            .map(|(_, &n)| n)
            .sum()
    };
    // The keys the walk checks a value of as a table no row names.
    let unrowed = |key: &str| ["Metadata", "AF"].contains(&key);
    let earlier = |f: &Finding| {
        f.revision.is_some() && (read_at(&f.table, &f.key) || f.rule == Rule::Unlisted)
    };
    // A stream's checksum, the reader's words for it.
    let checksum = CHECKSUM.to_string();
    let checksum = |f: &Finding| f.rule == Rule::Reader && f.value == checksum;
    let others = |report: &Report| -> Vec<Finding> {
        (report.findings.iter())
            .filter(|f| !CONTENT.contains(&f.rule) && f.rule != Rule::Font && !cap_height(f))
            .filter(|f| !checksum(f) && f.rule != Rule::Xmp)
            .filter(|f| !matches!(f.rule, Rule::Linearization | Rule::Updated))
            .filter(|f| !earlier(f))
            .cloned()
            .collect()
    };
    assert_eq!(
        others(beside),
        others(alone),
        "streams' data and earlier revisions' objects move no other finding"
    );
    let unlisted = |report: &Report| -> Vec<(Option<usize>, String, String, String)> {
        (report.findings.iter())
            .filter(|f| f.revision.is_some() && f.rule == Rule::Unlisted)
            .map(|f| (f.revision, f.path.clone(), f.table.clone(), f.key.clone()))
            .collect()
    };
    let (now, was) = (unlisted(beside), unlisted(alone));
    let rowed = |found: &[(Option<usize>, String, String, String)]| -> Vec<_> {
        found.iter().filter(|f| !unrowed(&f.3)).cloned().collect()
    };
    assert_eq!(
        rowed(&now),
        rowed(&was),
        "an earlier trailer's keys are unlisted alike"
    );
    for f in now.iter().filter(|f| unrowed(&f.3)) {
        let times = |found: &[_]| found.iter().filter(|g| *g == f).count();
        assert!(times(&now) <= times(&was), "{f:?} unlisted beside");
    }
    assert!(
        (alone.findings.iter()).all(|f| !CONTENT.contains(&f.rule)),
        "content found where none is read"
    );
    for finding in alone.findings.iter().filter(|f| cap_height(f)) {
        assert!(
            beside.findings.contains(finding),
            "{finding}: found alone, where the fonts' streams aren't read"
        );
    }
    for finding in alone.findings.iter().filter(|f| checksum(f)) {
        assert!(
            beside.findings.contains(finding),
            "{finding}: the reader's, found alone and not beside"
        );
    }
    assert_eq!(
        (alone.content, alone.unused.len()),
        (0, 0),
        "none read alone"
    );
    assert!(
        (alone.findings.iter()).all(|f| !matches!(f.rule, Rule::Linearization | Rule::Updated))
            && alone.departures.is_empty()
            && alone.linearized.is_none(),
        "a linearization judged where no reading is"
    );
    for (row, &n) in &beside.unchecked {
        let was = alone.unchecked.get(row).copied().unwrap_or(0);
        if latin_row(row) || row.why == WRITTEN_OVER {
            assert!(n <= was, "{row:?} not checked more times");
            continue;
        }
        if read_at(&row.table, &row.key) {
            continue;
        }
        assert!(n >= was, "{row:?} not checked fewer times");
        assert!(
            n == was || row.column == "-",
            "{row:?} not checked for content or a font"
        );
    }
    for row in alone.unchecked.keys() {
        assert!(
            beside.unchecked.contains_key(row)
                || latin_row(row)
                || packet_row(row)
                || row.why == WRITTEN_OVER
                || read_at(&row.table, &row.key),
            "{row:?} not checked alone"
        );
    }
    let elsewhere = |counts: &BTreeMap<(String, String), usize>| -> Vec<((String, String), usize)> {
        (counts.iter())
            .filter(|((table, key), _)| !read_at(table, key))
            .map(|(at, &n)| (at.clone(), n))
            .collect()
    };
    assert_eq!(
        elsewhere(&beside.deprecated),
        elsewhere(&alone.deprecated),
        "earlier revisions' objects move no other deprecation"
    );
    assert_eq!(
        elsewhere(&beside.ignored),
        elsewhere(&alone.ignored),
        "earlier revisions' objects move no other key ignored"
    );
    let mut checked = 0;
    for (key, &n) in &alone.unlisted {
        let now = beside.unlisted.get(key).copied().unwrap_or(0);
        assert!(
            now == n || (now < n && unrowed(&key.key)),
            "{key:?} unlisted {now} times, not {n}"
        );
        checked += n - now;
    }
    for key in beside.unlisted.keys() {
        assert!(alone.unlisted.contains_key(key), "{key:?} unlisted beside");
    }
    let read = (references(alone)).checked_sub(references(beside));
    let read = read.expect("references to earlier revisions' objects read, not more not read");
    let most = alone.keys + checked;
    assert!(
        beside.keys <= most && beside.keys + read >= most,
        "{} keys checked, not {most} or up to {read} fewer",
        beside.keys
    );
    let rest = |report: &Report| Report {
        findings: Vec::new(),
        unchecked: BTreeMap::new(),
        keys: 0,
        unlisted: BTreeMap::new(),
        deprecated: BTreeMap::new(),
        ignored: BTreeMap::new(),
        content: 0,
        unused: BTreeMap::new(),
        departures: BTreeMap::new(),
        linearized: None,
        ..report.clone()
    };
    assert_eq!(
        rest(beside),
        rest(alone),
        "streams' data and earlier revisions' objects move no other count"
    );
}

/// Whether `at` is inside what was read of `source`, the file read beside
/// its reading as the check read it: the file, or the data of the stream
/// it's in, which is read one of two ways: an object stream's as `source`
/// holds it ([`Source::held`]); else as `source` decodes it
/// ([`Source::decoded_within`]), as content and the catalog's XMP packet
/// are read, one whose only fault is its Flate checksum whole
/// ([`checksummed`]), each stream's length kept in `lengths` once it's
/// decoded. The packet's data is asked for no further than a byte past
/// what's read of one (16 MiB), which is past the reading's own cap on a
/// stream's data here ([`options`]), so it's this data. A file encrypted by
/// a security handler the reader can't open, whose encryption dictionary
/// says its metadata isn't encrypted, has its packet so too: the reader
/// leaves the catalog's metadata stream in the clear, where every other
/// stream is refused.
fn within(
    source: &dyn Source,
    file: &[u8],
    at: Span,
    lengths: &mut BTreeMap<ObjectId, Option<usize>>,
) -> bool {
    let len = match at.stream() {
        None => Some(file.len()),
        Some(stream) => source.held(stream).map(<[u8]>::len).or_else(|| {
            *lengths.entry(stream).or_insert_with(|| {
                let decoded = source.decoded_within(stream, usize::MAX);
                let data = decoded.and_then(|decoded| decoded.or_else(checksummed).ok());
                data.map(|data| data.len())
            })
        }),
    };
    len.is_some_and(|len| at.start() <= at.end() && at.end() <= len)
}

/// Files for the fuzzer to begin from, each with its name, made for it: a
/// page with an annotation and its appearance; an interactive form with a
/// field merged with its widget, a radio group and a hide action; a
/// structure tree, a name tree and a number tree; a page tree with each
/// fault the walk can't say that ISO's reading of it tells, but a tree of
/// no pages; a page tree a viewer reads otherwise, by its count, a page and
/// a page's box; a name tree whose keys are out of order; XMP metadata
/// declaring PDF/A-3 with an attribute that doesn't read, in plain view and
/// through filters, which only a reading decodes; a color space, a font, a
/// DeviceN space and a halftone with something in each for the color space
/// and font rules to find, and the model's functions of colorants and Latin
/// characters; content of each kind the check reads, two pages sharing an
/// array of streams, a form, a pattern and a Type 3 font's glyphs, with
/// something in it for each rule of content to find, a page's content
/// encrypted, and a page's content whose Flate checksum doesn't match, read
/// whole; a cross-reference stream with extensions declared and XMP
/// metadata; an object stream whose header starts two objects inside
/// another's bytes; an incremental update, and one that writes again the
/// information dictionary the earlier trailer names; the page linearized,
/// its linearization holding, and then updated, which voids it; a file
/// whose security handler isn't known but whose metadata is in plain view,
/// with XML that doesn't read; and encrypted files, one of them with an
/// object stream whose data isn't encrypted, so that its objects' strings
/// are in the clear. Each begins with the two bytes that choose how it's
/// checked, all clear, as the `check` and `structure` targets take them;
/// the `write` target's take a third ([`write_seeds`]).
#[cfg(test)]
pub fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let page = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
         /Resources << /Font << /F1 6 0 R >> >> /Contents 5 0 R /Annots [4 0 R] >>"
            .to_string(),
        "<< /Type /Annot /Subtype /Text /Rect [10 10 30 30] /Contents (A note) \
         /AP << /N 7 0 R >> >>"
            .to_string(),
        stream("", "BT /F1 12 Tf 72 720 Td (Hi) Tj ET"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
            "0 0 m 20 20 l S",
        ),
    ];
    let form = [
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 5 0 R] \
         /DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv 7 0 R >> \
         /Encoding << /PDFDocEncoding << /Type /Encoding /Differences [24 /breve] >> >> >> >> >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [4 0 R 6 0 R] >>",
        "<< /Type /Annot /Subtype /Widget /Rect [10 10 110 30] /P 3 0 R /FT /Tx \
         /T (name) /DA (/Helv 12 Tf 0 g) /V (Ann) /MaxLen 8 /Ff 4096 \
         /AA << /K << /S /JavaScript /JS (AFNumber_Keystroke\\(2\\);) >> \
         /E << /S /JavaScript /JS (e\\(\\)) >> >> \
         /A << /S /Hide /T (group.a) /H false >> /DR << /Font << /Helv 7 0 R >> >> >>",
        "<< /FT /Btn /Ff 49152 /T (group) /V /Off /Kids [6 0 R] >>",
        "<< /Type /Annot /Subtype /Widget /Rect [10 40 30 60] /P 3 0 R /Parent 5 0 R \
         /T (a) /AS /Off /MK << /CA (l) >> >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Name /Helv >>",
    ]
    .map(String::from);
    let structure = [
        "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 6 0 R /MarkInfo << /Marked true >> \
         /Names << /Dests << /Kids [5 0 R 8 0 R] >> >> /OpenAction << /S /GoTo /D (top) >> >>"
            .to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /StructParents 0 \
         /Contents 4 0 R /Tabs /S >>"
            .to_string(),
        stream("", "/P << /MCID 0 >> BDC 0 0 m 1 1 l S EMC"),
        "<< /Limits [(a) (b)] /Names [(b) [3 0 R /Fit]] >>".to_string(),
        "<< /Type /StructTreeRoot /K 7 0 R /ParentTree << /Nums [0 [7 0 R]] >> \
         /RoleMap << /Para /P >> >>"
            .to_string(),
        "<< /Type /StructElem /S /Para /P 6 0 R /Pg 3 0 R /K 0 >>".to_string(),
        "<< /Limits [(top) (top)] /Names [(top) [3 0 R /XYZ 0 792 null]] >>".to_string(),
    ];
    let encrypted = [
        "<< /Type /Catalog /Pages 2 0 R /Lang <a5b3> >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
        "<< /Filter /Standard /V 4 /R 4 /Length 128 /P -4 \
         /CF << /StdCF << /CFM /AESV2 /AuthEvent /DocOpen /Length 16 >> >> \
         /StmF /StdCF /StrF /StdCF \
         /O <0ba3835f88f90388e74e54584125ce142be0de24c6b0d37746e075b891756671> \
         /U <c537d2828205039ff59b444fcf97f0f10021446990b9e4114071a4d9104984c1> >>",
    ]
    .map(String::from);
    let leaf = |parent: &str| {
        format!("<< /Type /Page /Parent {parent} /MediaBox [0 0 612 792] /Resources << >> >>")
    };
    let page_tree = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Parent 2 0 R /Kids [3 0 R 3 0 R 4 0 R 5 0 R 7 0 R] /Count 9 >>"
            .to_string(),
        leaf("2 0 R"),
        "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 6 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /Kids [8 0 R] /Count 1 >>".to_string(),
        leaf("2 0 R"),
        "9 0 R".to_string(),
        leaf("5 0 R"),
        leaf("2 0 R"),
    ];
    // A viewer counts 3, has no page where the null is, and reads the first
    // page's null box as none, not the root's.
    let viewer = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R null 4 0 R] /Count 3 /MediaBox [0 0 595 842] >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox null /Resources << >> >>".to_string(),
        leaf("2 0 R"),
    ];
    let name_tree = [
        "<< /Type /Catalog /Pages 2 0 R /Names << /Dests 4 0 R >> >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        leaf("2 0 R"),
        "<< /Names [(b) [3 0 R /Fit] (a) [3 0 R /XYZ 0 792 null]] >>".to_string(),
    ];
    let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" pdfaid:part="3" pdfaid:conformance=B/></rdf:RDF></x:xmpmeta>"#;
    let metadata = [
        "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        leaf("2 0 R"),
        stream("/Type /Metadata /Subtype /XML", xmp),
    ];
    // The same packet through Flate, in ASCIIHexDecode's hex, which only a
    // reading decodes: beside it, PDF/A-3 is declared, and its attribute
    // that doesn't read found; alone, neither.
    let deflated = hex(&pdf_fixtures::fixture::zlib(xmp.as_bytes())) + ">";
    let filtered_metadata = [
        "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        leaf("2 0 R"),
        stream(
            "/Type /Metadata /Subtype /XML /Filter [/ASCIIHexDecode /FlateDecode]",
            &deflated,
        ),
    ];
    // A TrueType font of 94 widths for 95 codes, drawing Latin letters,
    // whose descriptor lacks /CapHeight; an Indexed space's table of 3
    // bytes for 6; an NChannel space of a spot colorant without /Colorants;
    // and a Type 5 halftone with /All among its colorants.
    let widths = vec!["500"; 94].join(" ");
    let screen =
        "<< /Type /Halftone /HalftoneType 1 /Frequency 60 /Angle 45 /SpotFunction /Round >>";
    let graphics = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << \
         /Font << /F1 4 0 R >> /ColorSpace << /CS0 [/Indexed /DeviceRGB 1 <000000>] \
         /CS1 [/DeviceN [/Spot1] /DeviceCMYK 6 0 R << /Subtype /NChannel >>] >> \
         /ExtGState << /GS0 << /Type /ExtGState /HT 7 0 R >> >> >> >>"
            .to_string(),
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FirstChar 32 /LastChar 126 \
             /Widths [{widths}] /Encoding /WinAnsiEncoding /FontDescriptor 5 0 R >>"
        ),
        "<< /Type /FontDescriptor /FontName /Arial /Flags 32 /FontBBox [-200 -200 1000 900] \
         /ItalicAngle 0 /Ascent 900 /Descent -200 /StemV 80 >>"
            .to_string(),
        "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 1 1 1] /N 1 >>".to_string(),
        format!("<< /Type /Halftone /HalftoneType 5 /Default {screen} /All {screen} >>"),
    ];
    // A file encrypted by a security handler the reader can't open, whose
    // encryption dictionary says its metadata isn't encrypted: the XMP is
    // read, in plain view, and as the reading decodes it, which leaves it in
    // the clear, its attribute that doesn't read found, where every other
    // stream is refused.
    let locked_metadata = [
        "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        leaf("2 0 R"),
        stream("/Type /Metadata /Subtype /XML", xmp),
        "<< /Filter /NotStandard /V 4 /R 4 /Length 128 /P -4 /EncryptMetadata false \
         /CF << /StdCF << /CFM /AESV2 /AuthEvent /DocOpen /Length 16 >> >> \
         /StmF /StdCF /StrF /StdCF \
         /O <0ba3835f88f90388e74e54584125ce142be0de24c6b0d37746e075b891756671> \
         /U <c537d2828205039ff59b444fcf97f0f10021446990b9e4114071a4d9104984c1> >>"
            .to_string(),
    ];
    let id = "<0123456789abcdef0123456789abcdef>";
    let (linearized, linearized_updated) = linearized(&page);
    let mut seeds = vec![
        ("page", file(&page, "").0),
        ("form", file(&form, "").0),
        ("structure", file(&structure, "").0),
        ("page-tree", file(&page_tree, "").0),
        ("viewer", file(&viewer, "").0),
        ("name-tree", file(&name_tree, "").0),
        ("xmp", file(&metadata, "").0),
        ("xmp-filtered", file(&filtered_metadata, "").0),
        ("graphics", file(&graphics, "").0),
        ("content", content()),
        ("content-encrypted", encrypted_content()),
        ("content-checksummed", checksummed_content()),
        ("xref-stream", xref_stream()),
        ("object-streams", object_streams(true)),
        ("object-streams-lzw", object_streams(false)),
        ("object-streams-overlapping", overlapping()),
        ("update", update()),
        ("update-info", info_written_again()),
        ("linearized", linearized),
        ("linearized-updated", linearized_updated),
        (
            "encrypted",
            file(&encrypted, &format!("/Encrypt 4 0 R /ID [{id} {id}]")).0,
        ),
        (
            "locked-plain-metadata",
            file(&locked_metadata, &format!("/Encrypt 5 0 R /ID [{id} {id}]")).0,
        ),
        ("encrypted-rc4-40", opens(Kind::Rc4By40, Packing::Streams)),
        ("encrypted-rc4-128", opens(Kind::Rc4By128, Packing::Streams)),
        ("encrypted-aes-128", opens(Kind::Aes128, Packing::Streams)),
        (
            "encrypted-aes-256-r5",
            opens(Kind::Aes256R5, Packing::Streams),
        ),
        ("encrypted-aes-256", opens(Kind::Aes256, Packing::Streams)),
        ("encrypted-own-crypt", opens(Kind::Aes128, Packing::Own)),
        (
            "encrypted-in-the-clear",
            opens(Kind::Aes128, Packing::Clear),
        ),
    ];
    for (_, seed) in &mut seeds {
        seed.splice(0..0, [0, 0]);
    }
    seeds
}

/// [`seeds`] for pdf-structure's `write` target, whose input has a third
/// byte after the two that choose how it's written, before the file: which
/// renumbering the whole file is written under, of five, and, its top bit
/// set, whether its document is read whole and taken by the reading. Each
/// seed once with each, named for it, so each way is fuzzed from the
/// start.
#[cfg(test)]
pub fn write_seeds() -> Vec<(String, Vec<u8>)> {
    let mut written = Vec::new();
    for (name, seed) in seeds() {
        for third in (0..5).chain(0x80..0x85) {
            let mut seed = seed.clone();
            seed.insert(2, third);
            written.push((format!("{name}-{third:02x}"), seed));
        }
    }
    written
}

/// A stream's object: its dictionary's `entries` and its `data`, with the
/// `/Length` it has.
#[cfg(test)]
fn stream(entries: &str, data: &str) -> String {
    format!(
        "<< {entries} /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

/// A file of these objects' bodies, numbered from 1, with a table, and
/// `trailer`'s entries in the trailer too; and where its table is.
#[cfg(test)]
fn file(objects: &[impl AsRef<[u8]>], trailer: &str) -> (Vec<u8>, usize) {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let offsets = body(&mut out, objects, 1);
    let at = out.len();
    table(&mut out, 1, &offsets);
    let size = objects.len() + 1;
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R {trailer} >>\nstartxref\n{at}\n%%EOF\n")
            .as_bytes(),
    );
    (out, at)
}

/// Writes `objects`, numbered from `first`, and gives where each began.
#[cfg(test)]
fn body(out: &mut Vec<u8>, objects: &[impl AsRef<[u8]>], first: usize) -> Vec<usize> {
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", first + i).as_bytes());
        out.extend_from_slice(object.as_ref());
        out.extend_from_slice(b"\nendobj\n");
    }
    offsets
}

/// Writes a cross-reference table of `offsets`, the first object's number
/// `first`, and before them object 0's free entry when `first` is 1.
#[cfg(test)]
fn table(out: &mut Vec<u8>, first: usize, offsets: &[usize]) {
    let free = first == 1;
    let start = if free { 0 } else { first };
    let count = offsets.len() + usize::from(free);
    out.extend_from_slice(format!("xref\n{start} {count}\n").as_bytes());
    if free {
        out.extend_from_slice(b"0000000000 65535 f \n");
    }
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
}

/// A file whose cross-reference section is a stream, unfiltered, and whose
/// catalog declares Adobe's extension level and, in its XMP metadata,
/// PDF/A-3.
#[cfg(test)]
fn xref_stream() -> Vec<u8> {
    let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" pdfaid:part="3" pdfaid:conformance="B"/></rdf:RDF></x:xmpmeta>"#;
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R \
         /Extensions << /ADBE << /BaseVersion /1.7 /ExtensionLevel 8 >> >> >>"
            .to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Tabs /W >>".to_string(),
        stream("/Type /Metadata /Subtype /XML", xmp),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let offsets = body(&mut out, &objects, 1);
    let at = out.len();
    let mut rows = vec![0u8, 0, 0, 0, 0, 0xff, 0xff];
    for offset in offsets.iter().chain([&at]) {
        rows.push(1);
        rows.extend_from_slice(&u32::try_from(*offset).unwrap_or(0).to_be_bytes());
        rows.extend_from_slice(&[0, 0]);
    }
    let n = objects.len() + 1;
    let dict = format!(
        "<< /Type /XRef /Size {} /W [1 4 2] /Root 1 0 R /Length {} >>",
        n + 1,
        rows.len()
    );
    out.extend_from_slice(format!("{n} 0 obj\n{dict}\nstream\n").as_bytes());
    out.extend_from_slice(&rows);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
    out
}

/// A file whose page tree, page, font and annotations are in an object
/// stream, and whose cross-reference stream is PNG-predicted: with
/// `flate`, both compressed (the object stream with dynamic Huffman
/// codes), else the object stream through LZW and hex, the
/// cross-reference stream as it is.
#[cfg(test)]
fn object_streams(flate: bool) -> Vec<u8> {
    // The object stream's data, its header and five objects, as Python's
    // zlib.compress gives it at level 9.
    const DEFLATED: &[u8] = b"\x78\xda\x7d\x50\x4d\x6b\xc3\x30\x0c\xbd\xef\x57\xbc\xe3\x7a\x72\xec\xa4\x29\x85\x12\x68\x0b\x63\x63\xec\x83\x76\xb7\xb0\x83\xdb\x6a\x5b\x46\x63\x77\xb6\x33\xba\x7f\x3f\x29\x61\xb0\x5c\x0a\x0f\x23\xc9\x7a\xef\x49\x32\xc8\x90\xa3\x30\x98\x42\x4f\xe7\x28\x61\x74\x81\x19\xf2\xbc\xc0\x62\x01\xf5\xf2\x73\x22\xa8\x67\xfb\x4e\x11\xea\xbe\x39\x44\xd4\x39\x33\x36\xaf\x50\x6b\xdf\xb9\x04\x8d\xaa\xba\x1a\x77\xca\x1b\x88\xff\x8c\x74\x42\x3d\xd0\xa1\xb1\x2b\x7f\x46\x9d\x71\xa1\xd4\x06\xb3\xb9\x61\x81\x0d\x45\xdf\x85\x3d\x2b\x0b\xff\xc6\x33\xa3\x0f\x34\xcf\x22\xc4\xaa\x12\xa8\xa5\x73\x3e\xb1\x6f\xd9\x17\x67\x83\xfb\xc8\xb4\xa7\xaa\x6d\xb7\x4b\x7d\x2a\x45\x0d\xb5\xb2\x91\x86\x9f\x5b\x3a\x7e\x53\x6a\xf6\x76\x4c\xeb\x85\xff\xf3\xe8\x9c\x64\xaa\x7d\x42\xad\x33\x30\x72\x41\xbf\xaa\x4b\xbc\x50\xc4\xf5\x12\xcc\x21\x34\x0e\xd6\xc1\xef\x3e\xa5\x39\xa6\x40\xb6\x9d\x40\x3d\x9d\xc8\xe1\xcd\x1e\x23\x8b\x3d\xda\x96\x84\xd8\xb6\x72\x89\x8b\xbe\xdb\xaf\x8e\xef\xf5\xe7\x5c\x64\x60\xcc\x05\xe2\xcc\xa3\xf0\xc6\x12\xde\xad\x87\x03\x6a\x8e\x57\x3e\x1c\x28\x0c\xb9\x19\x0f\xc8\xda\x1f\x14\x26\x62\xf9\x0b\x2a\x30\x86\x09";
    let (data, filter) = match flate {
        true => (DEFLATED.to_vec(), "/FlateDecode"),
        false => {
            let objects = pdf_fixtures::fixture::inflated(DEFLATED);
            let hex: String = pdf_fixtures::fixture::lzw(&objects)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            (
                format!("{hex}>").into_bytes(),
                "[/ASCIIHexDecode /LZWDecode]",
            )
        }
    };
    let mut out = b"%PDF-1.7\n".to_vec();
    let one = out.len();
    out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    let four = out.len();
    let dict = format!(
        "<< /Type /ObjStm /N 5 /First 27 /Filter {filter} /Length {} >>",
        data.len()
    );
    out.extend_from_slice(format!("4 0 obj\n{dict}\nstream\n").as_bytes());
    out.extend_from_slice(&data);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    let eight = out.len();
    let row = |kind: u8, field: usize, index: u8| {
        let [high, low] = u16::try_from(field).unwrap_or(0).to_be_bytes();
        [kind, high, low, index]
    };
    let rows = [
        row(0, 0, 255),
        row(1, one, 0),
        row(2, 4, 0),
        row(2, 4, 1),
        row(1, four, 0),
        row(2, 4, 2),
        row(2, 4, 3),
        row(2, 4, 4),
        row(1, eight, 0),
    ];
    // Each row by PNG's Up: its difference from the row above.
    let mut above = [0u8; 4];
    let mut predicted = Vec::new();
    for row in rows {
        predicted.push(2);
        predicted.extend(row.iter().zip(above).map(|(b, a)| b.wrapping_sub(a)));
        above = row;
    }
    let (rows, filter) = match flate {
        true => (
            pdf_fixtures::fixture::zlib(&predicted),
            " /Filter /FlateDecode",
        ),
        false => (rows.concat(), ""),
    };
    let parms = match flate {
        true => " /DecodeParms << /Predictor 12 /Columns 4 >>",
        false => "",
    };
    let dict = format!(
        "<< /Type /XRef /Size 9 /W [1 2 1] /Root 1 0 R{filter}{parms} /Length {} >>",
        rows.len()
    );
    out.extend_from_slice(format!("8 0 obj\n{dict}\nstream\n").as_bytes());
    out.extend_from_slice(&rows);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{eight}\n%%EOF\n").as_bytes());
    out
}

/// A file whose page tree and pages are in an object stream, unfiltered,
/// whose header starts the second page where the first starts, and the
/// page tree's resources inside the first page, at its own resources.
#[cfg(test)]
fn overlapping() -> Vec<u8> {
    let pages = "<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 /Resources 5 0 R >>";
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
                /Resources << /ProcSet [/PDF] >> >>";
    let three = pages.len() + 1;
    let five = three + page.find("<< /ProcSet").unwrap_or(0);
    let header = format!("2 0 3 {three} 6 {three} 5 {five} ");
    let data = format!("{header}{pages} {page}");
    let mut out = b"%PDF-1.7\n".to_vec();
    let one = out.len();
    out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    let four = out.len();
    let dict = format!(
        "<< /Type /ObjStm /N 4 /First {} /Length {} >>",
        header.len(),
        data.len()
    );
    out.extend_from_slice(
        format!("4 0 obj\n{dict}\nstream\n{data}\nendstream\nendobj\n").as_bytes(),
    );
    let seven = out.len();
    let row = |kind: u8, field: usize, index: u8| {
        let [high, low] = u16::try_from(field).unwrap_or(0).to_be_bytes();
        [kind, high, low, index]
    };
    let rows = [
        row(0, 0, 255),
        row(1, one, 0),
        row(2, 4, 0),
        row(2, 4, 1),
        row(1, four, 0),
        row(2, 4, 3),
        row(2, 4, 2),
        row(1, seven, 0),
    ]
    .concat();
    let dict = format!(
        "<< /Type /XRef /Size 8 /W [1 2 1] /Root 1 0 R /Length {} >>",
        rows.len()
    );
    out.extend_from_slice(format!("7 0 obj\n{dict}\nstream\n").as_bytes());
    out.extend_from_slice(&rows);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{seven}\n%%EOF\n").as_bytes());
    out
}

/// What encrypts the object stream of [`opens`]'s file.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Packing {
    /// The file's crypt filter for streams.
    Streams,
    /// Its own `/Crypt` filter, the file's for streams `/Identity`.
    Own,
    /// Nothing: the file's crypt filter for streams `/Identity`, and none
    /// of its own, so that its objects' strings are in the clear, where
    /// the file's are encrypted.
    Clear,
}

/// A file encrypted as `kind` with the empty user password, so that it
/// opens: its catalog's /Lang encrypted, its page tree and page in an
/// object stream compressed, and encrypted as `packing` says (by a crypt
/// filter only where `kind` has them).
#[cfg(test)]
fn opens(kind: Kind, packing: Packing) -> Vec<u8> {
    let id = ID;
    let (values, handler) = encryption(kind);
    let lang =
        pdf_crypt::writer::encrypt_string(&handler, (1, 0), b"en", [1; 16]).unwrap_or_default();
    let objects = "2 0 3 42 << /Type /Pages /Kids [3 0 R] /Count 1 >>\n\
                   << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [<< /Type /Annot /Subtype /Text /Rect [0 0 9 9] /Contents (In plain view) >>] >>";
    let first = objects.find("<<").unwrap_or(0);
    let deflated = pdf_fixtures::fixture::zlib(objects.as_bytes());
    let crypt = (packing == Packing::Own).then(|| handler.named(b"StdCF"));
    let data = match packing {
        Packing::Clear => deflated,
        _ => {
            pdf_crypt::writer::encrypt_stream(&handler, (4, 0), &deflated, crypt.as_ref(), [4; 16])
                .unwrap_or_default()
        }
    };
    let filter = match packing {
        Packing::Own => "/Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /StdCF >> null]",
        _ => "/Filter /FlateDecode",
    };
    let mut out = b"%PDF-1.7\n".to_vec();
    let one = out.len();
    out.extend_from_slice(
        format!(
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R /Lang <{}> >>\nendobj\n",
            hex(&lang)
        )
        .as_bytes(),
    );
    let four = out.len();
    let dict = format!(
        "<< /Type /ObjStm /N 2 /First {first} {filter} /Length {} >>",
        data.len()
    );
    out.extend_from_slice(format!("4 0 obj\n{dict}\nstream\n").as_bytes());
    out.extend_from_slice(&data);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    let five = out.len();
    let row = |kind: u8, field: usize, index: u8| {
        let [high, low] = u16::try_from(field).unwrap_or(0).to_be_bytes();
        [kind, high, low, index]
    };
    let rows = [
        row(0, 0, 255),
        row(1, one, 0),
        row(2, 4, 0),
        row(2, 4, 1),
        row(1, four, 0),
        row(1, five, 0),
    ]
    .concat();
    let streams = match packing {
        Packing::Streams => "/StdCF",
        _ => "/Identity",
    };
    let entries = entries(&values, streams);
    let dict = format!(
        "<< /Type /XRef /Size 6 /W [1 2 1] /Root 1 0 R /Encrypt << {entries} >> /ID [<{0}> <{0}>] /Length {1} >>",
        hex(id),
        rows.len()
    );
    out.extend_from_slice(format!("5 0 obj\n{dict}\nstream\n").as_bytes());
    out.extend_from_slice(&rows);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{five}\n%%EOF\n").as_bytes());
    out
}

/// The file identifier the encrypted seeds are written with.
#[cfg(test)]
const ID: &[u8; 16] = b"0123456789abcdef";

/// The encryption dictionary's values for `kind` with the empty user
/// password, and the handler that opens it, under [`ID`].
#[cfg(test)]
fn encryption(kind: Kind) -> (pdf_crypt::Dictionary, pdf_crypt::Handler) {
    let settings = Settings {
        kind,
        user: b"",
        owner: b"owner",
        p: -4,
        id: ID,
        encrypt_metadata: true,
    };
    let values = pdf_crypt::writer::dictionary(&settings);
    let handler = pdf_crypt::Handler::open(&values, ID, &[]).expect("the writer's opens");
    (values, handler)
}

/// Bytes in hex.
#[cfg(test)]
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// An encryption dictionary's entries for `values`, its crypt filter, where
/// it has one, `/StdCF` for strings and `streams` for streams.
#[cfg(test)]
fn entries(values: &pdf_crypt::Dictionary, streams: &str) -> String {
    let mut entries = format!("/Filter /Standard /V {} /R {} /P -4", values.v, values.r);
    if let Some(length) = values.length {
        entries.push_str(&format!(" /Length {length}"));
    }
    let strings = [
        ("O", &values.o),
        ("U", &values.u),
        ("OE", &values.oe),
        ("UE", &values.ue),
        ("Perms", &values.perms),
    ];
    for (name, value) in strings {
        if let Some(value) = value {
            entries.push_str(&format!(" /{name} <{}>", hex(value)));
        }
    }
    if let Some(filter) = values.crypt_filters.first() {
        let method = String::from_utf8_lossy(filter.method.as_deref().unwrap_or_default());
        entries.push_str(&format!(
            " /CF << /StdCF << /CFM /{method} >> >> /StmF {streams} /StrF /StdCF"
        ));
    }
    entries
}

/// A file whose two pages share their content, an array of two streams
/// that `q` and marked content run across, under the resources the page
/// tree gives them: a form XObject drawn, a tiling pattern painted with, a
/// Type 3 font's two glyphs shown, an inline image, an ExtGState nothing
/// uses; and something for each rule of content to find: in the form a
/// name its resources lack and a `q` left open, in the pattern an `EMC`
/// ending none, in a glyph a `d0` of one operand and an `EX` with no `BX`
/// open, and a byte 0x80 that reads as white-space.
#[cfg(test)]
fn content() -> Vec<u8> {
    let stream = |entries: &str, data: &[u8]| -> Vec<u8> {
        let mut out = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream");
        out
    };
    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /Resources << \
          /Font << /F1 9 0 R /T3 10 0 R >> /XObject << /Fm 7 0 R >> \
          /Pattern << /P1 8 0 R >> /ExtGState << /G0 << /CA 0.5 >> >> >> >>"
            .to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents [5 0 R 6 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents [5 0 R 6 0 R] >>".to_vec(),
        stream(
            "",
            b"q /Pattern cs /P1 scn 0 0 m 9 9 l S BT /F1 12 Tf 72 720 Td (Hi) Tj ET \
              /Span <</MCID 0>> BDC",
        ),
        stream(
            "",
            b"EMC /Fm Do BT /T3 9 Tf (ab) Tj ET\x80BI /W 2 /H 1 /BPC 8 /CS /G ID ab EI Q",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << /XObject << /Im1 11 0 R >> >>",
            b"q /Im1 Do Q /Gone gs 0 0 9 9 re f q",
        ),
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9 /Resources << >>",
            b"0 0 9 9 re f EMC",
        ),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 9 9] /FontMatrix [0.001 0 0 0.001 0 0] \
          /CharProcs << /a 12 0 R /b 13 0 R >> /Encoding << /Type /Encoding /Differences [97 /a /b] >> \
          /FirstChar 97 /LastChar 98 /Widths [9 9] /Resources << >> >>"
            .to_vec(),
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
            b"x",
        ),
        stream("", b"9 0 0 0 9 9 d1 0 0 9 9 re f"),
        stream("", b"9 d0 EX"),
    ];
    file(&objects, "").0
}

/// `data` as Flate data whose Adler-32 checksum is one off, in
/// `ASCIIHexDecode`'s hex, ended by `>`: data for `/Filter [/ASCIIHexDecode
/// /FlateDecode]` that decodes whole, its checksum the one fault.
#[cfg(test)]
pub(crate) fn checksum_off(data: &str) -> String {
    let mut deflated = pdf_fixtures::fixture::zlib(data.as_bytes());
    if let Some(last) = deflated.last_mut() {
        *last ^= 1;
    }
    hex(&deflated) + ">"
}

/// A file whose page's content is Flate data whose checksum doesn't match
/// ([`checksum_off`]), read whole, a `q` left open among it.
#[cfg(test)]
fn checksummed_content() -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> \
         /Contents 4 0 R >>"
            .to_string(),
        stream(
            "/Filter [/ASCIIHexDecode /FlateDecode]",
            &checksum_off("q 0 0 9 9 re f"),
        ),
    ];
    file(&objects, "").0
}

/// A file encrypted as AES-128 with the empty user password, so that it
/// opens, whose page's content is compressed and encrypted, a `Q` with
/// nothing saved among it.
#[cfg(test)]
fn encrypted_content() -> Vec<u8> {
    let (values, handler) = encryption(Kind::Aes128);
    let content = b"q 0 0 1 rg 0 0 9 9 re f BT /F1 9 Tf (In secret) Tj ET Q Q";
    let deflated = pdf_fixtures::fixture::zlib(content);
    let data = pdf_crypt::writer::encrypt_stream(&handler, (4, 0), &deflated, None, [4; 16])
        .unwrap_or_default();
    let mut stream = format!(
        "<< /Filter /FlateDecode /Length {} >>\nstream\n",
        data.len()
    )
    .into_bytes();
    stream.extend_from_slice(&data);
    stream.extend_from_slice(b"\nendstream");
    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
          /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        format!("<< {} >>", entries(&values, "/StdCF")).into_bytes(),
    ];
    let trailer = format!("/Encrypt 6 0 R /ID [<{0}> <{0}>]", hex(ID));
    file(&objects, &trailer).0
}

/// A file and an incremental update of it, which rewrites its page and
/// adds an annotation.
#[cfg(test)]
fn update() -> Vec<u8> {
    let original = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /WriterMark 1 >>",
    ]
    .map(String::from);
    let (mut out, previous) = file(&original, "");
    let updated = [
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [4 0 R] /Rotat 90 >>",
        "<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /IC [1 0 0] >>",
    ]
    .map(String::from);
    let offsets = body(&mut out, &updated, 3);
    let at = out.len();
    table(&mut out, 3, &offsets);
    out.extend_from_slice(
        format!("trailer\n<< /Size 5 /Root 1 0 R /Prev {previous} >>\nstartxref\n{at}\n%%EOF\n")
            .as_bytes(),
    );
    out
}

/// A file whose first revision's trailer names an information dictionary,
/// and an incremental update that writes that dictionary again: so that the
/// earlier trailer's `/Info` is read as its revision had it.
#[cfg(test)]
fn info_written_again() -> Vec<u8> {
    let original = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
        "<< /Title (First) >>",
    ];
    let (mut out, previous) = file(&original, "/Info 4 0 R");
    let offsets = body(&mut out, &["<< /Title (Second) /Author (A) >>"], 4);
    let at = out.len();
    table(&mut out, 4, &offsets);
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size 5 /Root 1 0 R /Info 4 0 R /Prev {previous} >>\nstartxref\n{at}\n%%EOF\n"
        )
        .as_bytes(),
    );
    out
}

/// A file of `objects` linearized by pdf-linearize, its linearization
/// holding; and that file with an incremental update after it, by
/// pdf-structure's writer, its catalog written again with a `/PageLayout`,
/// which voids the linearization as first written.
#[cfg(test)]
fn linearized(objects: &[impl AsRef<[u8]>]) -> (Vec<u8>, Vec<u8>) {
    let (plain, _) = file(objects, "");
    let options = pdf_linearize::family::Options::DEFAULT;
    let linearized =
        pdf_linearize::family::linearize_bytes(&plain, &options).expect("the seed linearizes");
    let reading = bytes::Reading::open(&linearized[..], &bytes::Options::DEFAULT)
        .expect("a file in memory reads");
    let root = (reading.trailer().dict().get(b"Root"))
        .and_then(Object::as_reference)
        .expect("it has a catalog");
    let mut catalog = reading.get(root).expect("its catalog reads").clone();
    if let Some(dict) = catalog.as_dict_mut() {
        dict.set("PageLayout", Object::name("SinglePage"));
    }
    let base = write::Base::of(&reading).expect("it can be updated");
    let mut updated = linearized.clone();
    let bodies = [(root, write::Body::from(&catalog))];
    write::update(
        &mut updated,
        &base,
        bodies,
        None,
        None,
        &write::Options::DEFAULT,
    )
    .expect("the update is written");
    (linearized, updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::Linearized;
    use crate::check::own::ObjectRef;

    /// The rules that find what's in the common structures: name and number
    /// trees, the page tree, a viewer's pages, and XMP metadata.
    const STRUCTURES: [Rule; 4] = [Rule::Tree, Rule::PageTree, Rule::Viewer, Rule::Xmp];

    /// A small, fast generator of bytes, the same each run.
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next() % n.max(1) as u64).unwrap_or(0)
        }
    }

    /// Its metadata declares PDF/A-3, so a mutation of it reaches what's under
    /// that, as one of a file whose prefix isn't bound doesn't.
    #[test]
    fn the_xref_stream_seed_declares_its_extensions() {
        let declared =
            crate::extension::declared(&bytes::document(&xref_stream(), &bytes::Options::DEFAULT));
        assert_eq!(
            declared.into_iter().collect::<Vec<_>>(),
            ["ADBE_Extn3", "ISO_19005_3"]
        );
    }

    #[test]
    fn the_seeds_read_and_check_as_written() {
        for (name, seed) in seeds() {
            let doc = bytes::document(&seed[2..], &bytes::Options::DEFAULT);
            assert!(
                doc.trailer().unwritten.is_none(),
                "{name}: {:?}",
                doc.trailer()
            );
            // But where objects start inside another's bytes, the second
            // page and the page tree's resources, inside the first page; and
            // the file whose security handler isn't known warns of it once.
            let inside: &[_] = match name {
                "object-streams-overlapping" => {
                    &[Some(ObjectId::new(6, 0)), Some(ObjectId::new(5, 0))]
                }
                "locked-plain-metadata" => &[None],
                _ => &[],
            };
            let on: Vec<_> = doc.faults().iter().map(|(place, _)| place.object).collect();
            assert_eq!(on, inside, "{name}: {:?}", doc.faults());
            let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
            assert!(report.objects() > 3, "{name}: {report}");
            // The common structures' seeds find what they're made to, and
            // the rest nothing of theirs.
            let structures: BTreeSet<&str> = (report.findings.iter())
                .filter(|f| STRUCTURES.contains(&f.rule))
                .map(|f| f.rule.name())
                .collect();
            let made: &[_] = match name {
                "page-tree" => &["page-tree"],
                "viewer" => &["page-tree", "viewer"],
                "name-tree" => &["tree"],
                "xmp" | "locked-plain-metadata" => &["xmp"],
                _ => &[],
            };
            assert_eq!(
                structures.into_iter().collect::<Vec<_>>(),
                made,
                "{name}: {report}"
            );
            // The graphics' seed finds what it's made to, of the color
            // space and font rules and of the model's functions, and the
            // rest nothing of theirs.
            let graphics: BTreeSet<(&str, String)> = (report.findings.iter())
                .filter(|f| {
                    matches!(f.rule, Rule::ColorSpace | Rule::Font)
                        || (f.rule == Rule::Missing
                            && ["CapHeight", "Colorants"].contains(&&*f.key))
                        || (f.rule == Rule::Special && f.table == "HalftoneType5")
                })
                .map(|f| (f.rule.name(), format!("{}/{}", f.table, f.key)))
                .collect();
            let made: &[(&str, &str)] = match name {
                "graphics" => &[
                    ("color-space", "IndexedColorSpace/3"),
                    ("font", "FontTrueType/Widths"),
                    ("missing", "DeviceNDict/Colorants"),
                    ("missing", "FontDescriptorTrueType/CapHeight"),
                    ("special", "HalftoneType5/All"),
                ],
                _ => &[],
            };
            let made: BTreeSet<(&str, String)> = made
                .iter()
                .map(|&(rule, at)| (rule, at.to_string()))
                .collect();
            assert_eq!(graphics, made, "{name}: {report}");
            // A document alone has no reading, so no linearization is
            // judged, nor is an earlier revision's object that a later one
            // wrote again read: the information dictionary and the catalog
            // the updates write again, which their earlier trailers name,
            // are counted as not checked.
            let judged = (report.findings.iter())
                .any(|f| matches!(f.rule, Rule::Linearization | Rule::Updated));
            assert!(!judged && report.linearized.is_none(), "{name}: {report}");
            let over: Vec<_> = (report.unchecked.iter())
                .filter(|(row, _)| row.why == WRITTEN_OVER)
                .map(|(row, &n)| (row.column, row.key.as_str(), n))
                .collect();
            let counted: &[_] = match name {
                "update-info" => &[("Type", "Info", 1)],
                "linearized-updated" => &[("Required", "Info", 1), ("Type", "Root", 1)],
                _ => &[],
            };
            assert_eq!(over, counted, "{name}: {report}");
            check_file(&seed);
        }
        // Those that open, open, and their object stream reads.
        for (name, seed) in seeds()
            .into_iter()
            .filter(|(n, _)| n.starts_with("encrypted-"))
        {
            let doc = bytes::document(&seed[2..], &bytes::Options::DEFAULT);
            let opened = matches!(
                doc.encryption(),
                crate::source::Encryption::Opened { owner: false, .. }
            );
            assert!(opened, "{name}: {:?}", doc.encryption());
            assert_eq!(
                doc.get(ObjectId::new(3, 0))
                    .map(|o| o.at().and_then(|at| at.stream())),
                Ok(Some(ObjectId::new(4, 0))),
                "{name}"
            );
            let lang = doc
                .get(ObjectId::new(1, 0))
                .ok()
                .and_then(|o| o.as_dict()?.get(b"Lang").cloned());
            let en = crate::object::Value::String(
                crate::object::Str::bytes(b"en"),
                Some(crate::object::Form::Hex),
            );
            assert_eq!(lang.map(|l| l.into_value()), Some(en), "{name}");
            // The one whose object stream leaves its annotation's string in
            // the clear is recorded so, and found.
            let clear = name == "encrypted-in-the-clear";
            let left: BTreeSet<_> = clear.then_some(ObjectId::new(4, 0)).into_iter().collect();
            let held: BTreeSet<_> = (doc.ids().into_iter())
                .filter(|&id| doc.in_the_clear(id))
                .collect();
            assert_eq!(held, left, "{name}");
            let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
            let packed: Vec<_> = (report.findings.iter())
                .filter(|f| f.rule == crate::check::Rule::Packed)
                .map(|f| f.value.as_str())
                .collect();
            let found: &[_] = match clear {
                true => &[
                    "1 string in the clear: its data isn't encrypted, where the file's strings are",
                ],
                false => &[],
            };
            assert_eq!(packed, found, "{name}: {report}");
        }
        let update = &seeds().into_iter().find(|(n, _)| *n == "update").unwrap().1;
        assert!(
            bytes::document(&update[2..], &bytes::Options::DEFAULT)
                .update()
                .is_some(),
            "the update is one"
        );
    }

    /// Each seed read beside its reading is the whole read, as
    /// `bytes::document` reads it, and under the fuzz target's limits as a
    /// reading taken whole reads it; and checked beside its reading
    /// ([`check_with_reading`]), its streams' data read, a check finds what
    /// one of its document alone finds, under the extensions it declares
    /// ([`alone`]), and content's own, what its fonts' streams say and what
    /// a packet only the reading decodes tells ([`reading_alone`]), and says
    /// how many units of content it read, where one of its document alone
    /// reads none. The content seeds' content has each rule of content
    /// finding something; the XMP seeds' packet, read beside the reading
    /// whether filtered or not, declares PDF/A-3 and has an attribute that
    /// doesn't read, which the document alone of the filtered one neither
    /// declares nor finds; the rest is clean. Beside its reading, the
    /// linearized seed holds, the one updated after has that found, and the
    /// earlier trailers' objects written again since are read as their
    /// revisions had them.
    #[test]
    fn the_seeds_read_alike_beside_their_readings() {
        for (name, seed) in seeds() {
            let file = &seed[2..];
            let opened = WithReading::new(file, &bytes::Options::DEFAULT).unwrap();
            assert_eq!(
                *opened.document(),
                bytes::document(file, &bytes::Options::DEFAULT),
                "{name}"
            );
            let whole = bytes::Reading::open(file, &options())
                .and_then(bytes::Reading::into_document)
                .unwrap();
            assert_eq!(*read(file, None).document(), whole, "{name}");
            let hold = Hold::All(Made::Merged);
            let options = Options {
                unused: true,
                ..Options::default()
            };
            let beside = check_with_reading(&opened, &hold, &options);
            let (alone, again) = alone(&opened, &hold, &options, &beside);
            assert!(again.is_none(), "{name}: {alone}");
            // The page's content and its annotation's appearance; the
            // structure's page; the two pages' one unit, the form, the
            // pattern and the two glyphs; the encrypted page; the page whose
            // checksum doesn't match.
            let read = match name {
                "page" | "linearized" | "linearized-updated" => 2,
                "structure" | "content-encrypted" | "content-checksummed" => 1,
                "content" => 5,
                _ => 0,
            };
            assert_eq!((beside.content, alone.content), (read, 0), "{name}");
            reading_alone(&beside, &alone);
            // The linearized seed holds, and nothing of its linearization
            // is found; updated, that the update voids it is, once, and the
            // linearization as first written holds; and what an earlier
            // trailer names that a later revision wrote again is read as
            // its revision had it, none counted as not checked.
            let linearized = match name {
                "linearized" => Some(Linearized::Holds),
                "linearized-updated" => Some(Linearized::Updated { held: true }),
                _ => None,
            };
            assert_eq!(beside.linearized, linearized, "{name}: {beside}");
            let judged: Vec<_> = (beside.findings.iter())
                .filter(|f| matches!(f.rule, Rule::Linearization | Rule::Updated))
                .map(|f| f.rule)
                .collect();
            let voided: &[_] = match name {
                "linearized-updated" => &[Rule::Updated],
                _ => &[],
            };
            assert_eq!(judged, voided, "{name}: {beside}");
            let over = (beside.unchecked.keys()).any(|row| row.why == WRITTEN_OVER);
            assert!(!over, "{name}: {beside}");
            let found: BTreeSet<&str> = (beside.findings.iter())
                .filter(|f| CONTENT.contains(&f.rule))
                .map(|f| f.rule.name())
                .collect();
            let want: &[_] = match name {
                "content" => &[
                    "balance", "content", "marked", "operands", "operator", "resource", "unused",
                ],
                "content-encrypted" | "content-checksummed" => &["balance"],
                _ => &[],
            };
            assert_eq!(
                found.into_iter().collect::<Vec<_>>(),
                want,
                "{name}: {beside}"
            );
            // The packet, whether it's filtered or not, read beside the
            // reading; the filtered one not by the document alone.
            let xmp = |report: &Report| {
                (report.findings.iter())
                    .filter(|f| f.rule == Rule::Xmp)
                    .map(|f| f.value.clone())
                    .collect::<Vec<_>>()
            };
            let a3 = |report: &Report| report.extensions.contains("ISO_19005_3");
            let attribute = ["an attribute in XMP metadata doesn't read".to_string()];
            let packets = ["xmp", "xmp-filtered", "locked-plain-metadata"];
            if packets.contains(&name) {
                assert!(a3(&beside) && a3(&alone), "{name}: {beside}");
                assert_eq!(xmp(&beside), attribute, "{name}: {beside}");
            }
            let declared = crate::extension::declared(opened.document());
            let filtered = name == "xmp-filtered";
            assert_eq!(
                declared.contains("ISO_19005_3"),
                packets.contains(&name) && !filtered || name == "xref-stream",
                "{name}"
            );
            if filtered {
                assert_eq!(xmp(&alone), Vec::<String>::new(), "{name}: {alone}");
                assert!(crate::extension::declared(&opened).contains("ISO_19005_3"));
            }
        }
    }

    /// A Type 0 font's `/ToUnicode`, read beside its reading, says its text
    /// is Latin, so its descriptor's `/CapHeight` is missing; its document
    /// alone reads no stream's data, so there it can't be told, and is
    /// counted beside another's that has no `/ToUnicode`, counted both
    /// ways: what [`reading_alone`] sets aside, and nothing else moves.
    #[test]
    fn a_font_s_text_read_beside_its_reading_and_alone() {
        use pdf_fixtures::fixture::{self, Body, Xref};
        use pdf_objects::dict;

        use crate::object::Object;

        let r = Object::reference;
        let numbers =
            |n: &[i64]| Object::from(n.iter().map(|&n| Object::from(n)).collect::<Vec<_>>());
        // A Type 0 font, object `n`, its CIDFont `n + 1`, its descriptor
        // `n + 2`, and its `/ToUnicode` `n + 3`, mapping a code to `A`,
        // where it has one.
        let type0 = |n: u32, to_unicode: bool| {
            let mut font = dict! {
                "Type" => Object::name("Font"),
                "Subtype" => Object::name("Type0"),
                "BaseFont" => Object::name("Batang"),
                "Encoding" => Object::name("Identity-H"),
                "DescendantFonts" => vec![r(n + 1)],
            };
            let info = dict! {
                "Registry" => Object::text("Adobe"),
                "Ordering" => Object::text("Identity"),
                "Supplement" => 0,
            };
            let cid_font = dict! {
                "Type" => Object::name("Font"),
                "Subtype" => Object::name("CIDFontType2"),
                "BaseFont" => Object::name("Batang"),
                "CIDSystemInfo" => info,
                "FontDescriptor" => r(n + 2),
                "CIDToGIDMap" => Object::name("Identity"),
            };
            let descriptor = dict! {
                "Type" => Object::name("FontDescriptor"),
                "FontName" => Object::name("Batang"),
                "Flags" => 4,
                "FontBBox" => numbers(&[-200, -200, 1000, 900]),
                "ItalicAngle" => 0,
                "Ascent" => 900,
                "Descent" => -200,
                "StemV" => 80,
            };
            let mut objects = Vec::new();
            if to_unicode {
                font.set("ToUnicode", r(n + 3));
                let cmap = b"1 begincodespacerange <0000> <FFFF> endcodespacerange \
                             1 beginbfchar <0001> <0041> endbfchar";
                objects.push((n + 3, Body::stream(dict! {}, cmap)));
            }
            objects.extend([
                (n, font.into()),
                (n + 1, cid_font.into()),
                (n + 2, descriptor.into()),
            ]);
            objects
        };
        let fonts = dict! { "F1" => r(4), "F2" => r(8) };
        let mut objects: Vec<(u32, Body)> = vec![
            (
                1,
                dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }.into(),
            ),
            (
                2,
                dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![r(3)],
                    "Count" => 1,
                }
                .into(),
            ),
            (
                3,
                dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => r(2),
                    "MediaBox" => numbers(&[0, 0, 612, 792]),
                    "Resources" => dict! { "Font" => fonts },
                }
                .into(),
            ),
        ];
        objects.extend(type0(4, true));
        objects.extend(type0(8, false));
        let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);
        let read = WithReading::new(&file[..], &bytes::Options::DEFAULT).unwrap();
        let (hold, options) = (Hold::All(Made::Merged), Options::default());
        let (beside, alone) = (
            check_with_reading(&read, &hold, &options),
            check(read.document(), &hold, &options),
        );
        let missing = |report: &Report| -> Vec<Option<ObjectRef>> {
            let found = report.findings.iter().filter(|f| cap_height(f));
            found.map(|f| f.object).collect()
        };
        let latin = |report: &Report| -> Vec<(String, usize)> {
            let rows = report.unchecked.iter().filter(|(row, _)| latin_row(row));
            rows.map(|(row, &n)| (row.table.clone(), n)).collect()
        };
        let table = "FontDescriptorCIDType2".to_string();
        assert_eq!(missing(&beside), [Some(ObjectRef::new(6, 0))]);
        assert_eq!(latin(&beside), [(table.clone(), 1)]);
        assert_eq!(missing(&alone), []);
        assert_eq!(latin(&alone), [(table, 2)]);
        reading_alone(&beside, &alone);
    }

    /// A Type 3 font's `/FirstChar` past a byte's codes is found beside its
    /// reading; its document alone gives no glyph's data, so there the font
    /// isn't read, and nothing of it is found: what [`reading_alone`] sets
    /// aside, and nothing else moves.
    #[test]
    fn a_type_3_font_read_beside_its_reading_and_alone() {
        let glyph = stream("", "1000 0 d0");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
             /Resources << /Font << /T3 4 0 R >> >> >>",
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> \
             /Encoding << /Type /Encoding /Differences [97 /a] >> \
             /FirstChar 300 /LastChar 300 /Widths [1000] /Resources << >> >>",
            &glyph,
        ];
        let (file, _) = file(&objects, "");
        let read = WithReading::new(&file[..], &bytes::Options::DEFAULT).unwrap();
        let (hold, options) = (Hold::All(Made::Merged), Options::default());
        let (beside, alone) = (
            check_with_reading(&read, &hold, &options),
            check(read.document(), &hold, &options),
        );
        let fonts = |report: &Report| -> Vec<(Option<ObjectRef>, String)> {
            let found = report.findings.iter().filter(|f| f.rule == Rule::Font);
            found
                .map(|f| (f.object, format!("{}/{}", f.table, f.key)))
                .collect()
        };
        assert_eq!(
            fonts(&beside),
            [(
                Some(ObjectRef::new(4, 0)),
                "FontType3/FirstChar".to_string()
            )],
            "{beside}"
        );
        assert_eq!(fonts(&alone), [], "{alone}");
        reading_alone(&beside, &alone);
    }

    /// A file's newest update checked alone, as the crate's `check` does
    /// with [`Options::last_update`], is the walk of the file holding what
    /// the update wrote, an object the revision before had as merged and a
    /// new one as built, whatever hold is given, at the file's version; and
    /// its `before` the walk of the revision before, its bytes up to where
    /// it ends, every object held as merged, at that version too and with
    /// no key exempt, so that only the update's findings take the exempt
    /// keys: a key the revision before wrote that's exempt is found there,
    /// where unlisted keys are found in merged objects.
    #[test]
    fn an_updates_check_is_what_it_wrote_set_against_the_revision_before() {
        let third = |made| (ObjectRef::new(3, 0), made);
        let fourth = |made| (ObjectRef::new(4, 0), made);
        for (file, held, marked) in [
            (
                update(),
                vec![third(Made::Merged), fourth(Made::Built)],
                true,
            ),
            (info_written_again(), vec![fourth(Made::Merged)], false),
        ] {
            let read = WithReading::new(&file[..], &bytes::Options::DEFAULT).unwrap();
            let update = read.document().update().cloned().expect("an update");
            let revisions = read.document().revisions();
            let end = (revisions.iter().find(|r| r.at == update.previous))
                .and_then(|r| r.end)
                .expect("where the revision before ends")
                .line();
            let before = WithReading::new(&file[..end], &bytes::Options::DEFAULT).unwrap();
            let made = |id| match before.document().contains(id) {
                true => Made::Merged,
                false => Made::Built,
            };
            let hold = Hold::Only(
                (update.objects.iter())
                    .map(|&id| (id.own(), made(id)))
                    .collect(),
            );
            assert_eq!(hold, Hold::Only(held.into_iter().collect()));
            let exempt = |name: &[u8]| Exempt {
                name: name.to_vec(),
                prefix: false,
            };
            let options = Options {
                unlisted: UnlistedIn::All,
                exempt: vec![exempt(b"Rotat"), exempt(b"WriterMark")],
                ..Options::default()
            };
            let at_version = Options {
                version: Some(crate::check::file_version_of(&read).own()),
                ..options.clone()
            };
            let merged = Options {
                exempt: Vec::new(),
                ..at_version.clone()
            };
            let mut expected = check_with_reading(&read, &hold, &at_version);
            let earlier = check_with_reading(&before, &Hold::All(Made::Merged), &merged);
            let exempted = check_with_reading(&before, &Hold::All(Made::Merged), &at_version);
            assert_eq!(earlier != exempted, marked, "{earlier}");
            expected.before = Some(Box::new(earlier));
            let newest = Options {
                last_update: true,
                ..options
            };
            let report = crate::check(&file, &Hold::All(Made::Built), &newest).unwrap();
            assert_eq!(report, expected);
            // What the update carried from the revision before is left
            // out by number, and what it wrote is kept.
            let kept = report.since(report.before.as_deref().unwrap());
            assert!(kept.len() <= report.findings.len());
            assert!(kept.iter().all(|f| f.object.is_some()), "{report}");
        }
    }

    /// An earlier revision's `/Info`, an array that a later revision wrote
    /// again as a dictionary, is a `type` finding in its trailer beside the
    /// file's reading, read as that revision was written, and alone is
    /// counted as not checked: what [`reading_alone`] sets aside, and
    /// nothing else moves. The fuzz target's checks hold of it under each
    /// hold, its revision before read as it was written.
    #[test]
    fn an_earlier_revisions_object_read_beside_its_reading_and_alone() {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            "[1 2]",
        ];
        let (mut file, previous) = file(&objects, "/Info 4 0 R");
        let offsets = body(&mut file, &["<< /Title (New) >>"], 4);
        let at = file.len();
        table(&mut file, 4, &offsets);
        file.extend_from_slice(
            format!(
                "trailer\n<< /Size 5 /Root 1 0 R /Info 4 0 R /Prev {previous} >>\nstartxref\n{at}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let read = WithReading::new(&file[..], &bytes::Options::DEFAULT).unwrap();
        let (hold, options) = (Hold::All(Made::Merged), Options::default());
        let (beside, alone) = (
            check_with_reading(&read, &hold, &options),
            check(read.document(), &hold, &options),
        );
        let earlier = |report: &Report| -> Vec<(Rule, String, String)> {
            let found = report.findings.iter().filter(|f| f.revision.is_some());
            found
                .map(|f| (f.rule, f.path.clone(), f.value.clone()))
                .collect()
        };
        let info = (Rule::Type, "trailer 1".to_string(), "[1 2]".to_string());
        assert_eq!(earlier(&beside), [info], "{beside}");
        assert_eq!(earlier(&alone), [], "{alone}");
        let over = |report: &Report| -> usize {
            let rows = report
                .unchecked
                .iter()
                .filter(|(row, _)| row.why == WRITTEN_OVER);
            rows.map(|(_, &n)| n).sum()
        };
        assert_eq!((over(&beside), over(&alone)), (0, 1));
        reading_alone(&beside, &alone);
        for choice in [0u16, 1, 2, 3, 1 << 9] {
            check_file(&[&choice.to_le_bytes()[..], &file].concat());
        }
    }

    /// A file linearized by pdf-linearize, its `/E` written wrong: beside
    /// its reading, a `linearization` finding and the verdict that it
    /// fails; alone, neither, which is what [`reading_alone`] sets aside,
    /// and nothing else moves. The fuzz target's checks hold of it under
    /// each setting, departures found among them.
    #[test]
    fn a_linearization_read_beside_its_reading_and_alone() {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
        ];
        let (plain, _) = file(&objects, "");
        let options = pdf_linearize::family::Options::DEFAULT;
        let mut linearized = pdf_linearize::family::linearize_bytes(&plain, &options).unwrap();
        let e = (linearized.windows(3).position(|w| w == b"/E ")).unwrap() + 3;
        let digits = linearized[e..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        linearized[e] = b'1';
        linearized[e + 1..e + digits].fill(b'0');
        let read = WithReading::new(&linearized[..], &bytes::Options::DEFAULT).unwrap();
        let (hold, options) = (Hold::All(Made::Merged), Options::default());
        let (beside, alone) = (
            check_with_reading(&read, &hold, &options),
            check(read.document(), &hold, &options),
        );
        let found = |report: &Report| -> Vec<String> {
            let found = report
                .findings
                .iter()
                .filter(|f| f.rule == Rule::Linearization);
            found.map(|f| f.key.clone()).collect()
        };
        assert_eq!(found(&beside), ["E"], "{beside}");
        assert_eq!(beside.linearized, Some(crate::check::Linearized::Fails));
        assert_eq!((found(&alone), alone.linearized), (vec![], None));
        reading_alone(&beside, &alone);
        for choice in [0u16, 1, 2, 3, 1 << 9, 1 << 12, 1 << 12 | 1] {
            check_file(&[&choice.to_le_bytes()[..], &linearized].concat());
        }
    }

    /// A packet in plain view past the reading's own cap on a stream's data
    /// (1 MiB here) is read by the document alone and not beside the
    /// reading, which counts it as not checked: what alone finds of it, its
    /// rows and what it declares, are what streams' data tells
    /// ([`reading_alone`]), and the check beside the reading is made again
    /// under what alone declares ([`alone`]), so the two walks read the
    /// model alike.
    #[test]
    fn a_packet_past_the_readings_cap_is_read_alone_and_not_beside_it() {
        let claim = "<rdf:Description xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" \
                     pdfaid:part=\"3\"/>";
        let (open, close) = ("<e>".repeat(300), "</e>".repeat(300));
        let packet = format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">{claim}{}{open}{close}</x:xmpmeta>",
            " ".repeat(2 << 20)
        );
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>".to_string(),
            stream("/Type /Metadata /Subtype /XML", &packet),
        ];
        let file = file(&objects, "").0;
        let doc = read(&file, None);
        let (hold, options) = setting(0, doc.document());
        let beside = check_with_reading(&doc, &hold, &options);
        let (alone, again) = alone(&doc, &hold, &options, &beside);
        let rows = |report: &Report| -> Vec<String> {
            (report.unchecked.keys())
                .filter(|row| packet_row(row))
                .map(|row| row.why.clone())
                .collect()
        };
        let capped = "a metadata stream decoded past a cap it's read under";
        let deep = "a packet nested deeper than it's read";
        assert_eq!(rows(&beside), [capped], "{beside}");
        assert_eq!(rows(&alone), [deep], "{alone}");
        assert!(!beside.extensions.contains("ISO_19005_3"), "{beside}");
        assert!(alone.extensions.contains("ISO_19005_3"), "{alone}");
        let again = again.expect("checked again under what alone declares");
        assert_eq!(again.extensions, alone.extensions);
        assert_eq!(rows(&again), [capped], "{again}");
        reading_alone(&again, &alone);
        check_file(&[&[0, 0][..], &file].concat());
    }

    /// The body holds the text report to its escape: a file whose keys, a
    /// string and a name hold ESC, a CR and an LF, a line separator and a
    /// right-to-left override, which its findings hold as the file gives
    /// them, checks through the body under each setting of its first bits,
    /// the text report holding none of them.
    #[test]
    fn a_files_control_characters_reach_the_text_report_escaped() {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R /A#1B#5B31m 1 /A#1B#5B31m 2 /B#0D#0A 3 >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Resources << >> \
             /Tabs <0D0AE280A8E280AE> /Rotate /#E2#80#A8#E2#80#AE >>",
        ];
        let (file, _) = file(&objects, "");
        let report = check(
            &bytes::document(&file, &bytes::Options::DEFAULT),
            &Hold::All(Made::Built),
            &Options::default(),
        );
        let held = |c: char| {
            report
                .findings
                .iter()
                .any(|f| f.key.contains(c) || f.value.contains(c))
        };
        for c in ['\u{1b}', '\r', '\n', '\u{2028}', '\u{202e}'] {
            assert!(held(c), "{c:?}: {report:?}");
        }
        for choice in 0..1 << 4 {
            check_file(&[&u16::to_le_bytes(choice)[..], &file].concat());
        }
    }

    /// The fuzz target's checks on the seeds, each mutated many times as a
    /// fuzzer might: bytes changed, cut, repeated, and moved, under every
    /// setting in turn.
    #[test]
    fn mutated_files_check_within_their_bytes_the_same_twice() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        let fragments: &[&[u8]] = &[
            b"<<",
            b">>",
            b"[",
            b"]",
            b"(",
            b")",
            b"/",
            b" ",
            b"\n",
            b"\r",
            b"0",
            b"9",
            b"-1",
            b"R",
            b"obj",
            b"endobj",
            b"stream",
            b"endstream",
            b"null",
            b"/Kids",
            b"/Parent",
            b"/Type",
            b"/Subtype",
            b"/Length",
            b"/Prev",
            b"1 0 R",
            b"%%EOF",
            b"xref",
            b"trailer",
            b"startxref",
            b"\xff",
        ];
        for (n, (_, seed)) in seeds().into_iter().cycle().take(2000).enumerate() {
            let mut file = seed;
            file[0] = n as u8;
            file[1] = (n >> 8) as u8;
            for _ in 0..1 + random.below(6) {
                let at = 2 + random.below(file.len() - 2);
                match random.below(5) {
                    0 => file[at] = random.next() as u8,
                    1 => {
                        let end = (at + random.below(16)).min(file.len());
                        file.drain(at..end);
                    }
                    2 => {
                        let fragment = fragments[random.below(fragments.len())];
                        file.splice(at..at, fragment.iter().copied());
                    }
                    3 => {
                        let end = (at + random.below(64)).min(file.len());
                        let piece = file[at..end].to_vec();
                        file.splice(at..at, piece);
                    }
                    _ => {
                        let to = 2 + random.below(file.len() - 2);
                        let end = (at + random.below(32)).min(file.len());
                        let piece: Vec<u8> = file.drain(at..end).collect();
                        let to = to.min(file.len());
                        file.splice(to..to, piece);
                    }
                }
                if file.len() < 3 {
                    break;
                }
            }
            check_file(&file);
        }
    }

    /// With PDF_LINT_FUZZ_SEEDS naming a folder, writes the seeds there,
    /// for the fuzzer to begin from (`just fuzz check`).
    #[test]
    #[ignore = "needs PDF_LINT_FUZZ_SEEDS, a folder to write the seeds to"]
    fn the_seeds_are_written() {
        let dir =
            std::env::var_os("PDF_LINT_FUZZ_SEEDS").expect("PDF_LINT_FUZZ_SEEDS names a folder");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for (name, seed) in seeds() {
            std::fs::write(dir.join(format!("{name}.pdf")), seed).unwrap();
        }
    }

    /// With PDF_LINT_FUZZ_SEEDS naming a folder, writes the `write`
    /// target's seeds there ([`write_seeds`], `just fuzz write`).
    #[test]
    #[ignore = "needs PDF_LINT_FUZZ_SEEDS, a folder to write the seeds to"]
    fn the_write_seeds_are_written() {
        let dir =
            std::env::var_os("PDF_LINT_FUZZ_SEEDS").expect("PDF_LINT_FUZZ_SEEDS names a folder");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for (name, seed) in write_seeds() {
            std::fs::write(dir.join(format!("{name}.pdf")), seed).unwrap();
        }
    }

    /// The `write` target's seeds are the seeds, each with a third byte
    /// for each of its ways, the file after it as it was: so each file
    /// read whole is the seed's.
    #[test]
    fn the_write_seeds_are_the_seeds_with_a_third_byte() {
        let (seeds, written) = (seeds(), write_seeds());
        assert_eq!(written.len(), 10 * seeds.len());
        for ((name, seed), ways) in seeds.iter().zip(written.chunks(10)) {
            let thirds: Vec<u8> = ways.iter().map(|(_, w)| w[2]).collect();
            assert_eq!(thirds, [0, 1, 2, 3, 4, 0x80, 0x81, 0x82, 0x83, 0x84]);
            for (_, way) in ways {
                assert_eq!(way[..2], seed[..2], "{name}");
                assert_eq!(way[3..], seed[2..], "{name}");
                assert!(way[3..].starts_with(b"%PDF-"), "{name}");
            }
        }
    }
}
