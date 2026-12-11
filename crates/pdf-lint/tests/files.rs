//! Files another writer made, qpdf, read and checked by pdf-lint alone:
//! each as committed in pdf-structure's `tests/files`, written once from a
//! clean file (its qpdf.rs's `the_fixtures_are_written`). The reader is
//! named as itself, pdf-structure, which pdf-lint's API gives nothing of:
//! pdf-lint checks a file's bytes.

use std::path::{Path, PathBuf};
use std::process::Command;

use pdf_crypt::{Encoding, Password};
use pdf_lint::{Hold, Made, OpenError, Options, Version, check, file_version};
use pdf_objects::{Form, Object, Str, Value};
use pdf_structure::read as bytes;
use pdf_structure::{Document, Encryption};

/// `data` read whole, opened by `passwords` where it's encrypted.
fn read_by(data: &[u8], passwords: &[Password]) -> Document {
    let mut options = bytes::Options::DEFAULT;
    options.passwords = passwords;
    bytes::document(data, &options)
}

/// Each fixture's name, whether its dictionaries are in object streams,
/// and whether it's encrypted, with the empty user password and `owner`
/// the owner's.
const FIXTURES: [(&str, bool, bool); 8] = [
    ("qpdf-plain", false, false),
    ("qpdf-compressed", true, false),
    ("qpdf-rc4-40", true, true),
    ("qpdf-rc4-128", true, true),
    ("qpdf-aes-128", true, true),
    ("qpdf-aes-256-r5", true, true),
    ("qpdf-aes-256", true, true),
    ("qpdf-aes-256-unpacked", false, true),
];

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pdf-structure/tests/files")
        .join(format!("{name}.pdf"))
}

/// The text annotation, which every fixture has, with its `/Contents`.
fn annotation(doc: &Document) -> &Object {
    (doc.objects().map(|(_, o)| o))
        .find(|o| {
            o.as_dict()
                .is_some_and(|d| d.get(b"Subtype").and_then(Object::as_name) == Some(b"Text"))
        })
        .expect("the annotation reads")
}

#[test]
fn each_file_qpdf_wrote_reads_whole_by_the_reader_alone() {
    for (name, packed, encrypted) in FIXTURES {
        let data = std::fs::read(fixture(name)).unwrap();
        let doc = read_by(&data, &[]);
        let opened = match encrypted {
            true => matches!(doc.encryption(), Encryption::Opened { owner: false, .. }),
            false => *doc.encryption() == Encryption::None,
        };
        assert!(opened, "{name}: {:?}", doc.encryption());
        assert_eq!(doc.trailer().unwritten, None, "{name}");
        assert!(doc.faults().is_empty(), "{name}: {:?}", doc.faults());
        assert_eq!(doc.unread().next(), None, "{name}");
        let annotation = annotation(&doc);
        assert_eq!(
            annotation.at().unwrap().stream().is_some(),
            packed,
            "{name}: in an object stream or not"
        );
        let contents = annotation.as_dict().unwrap().get(b"Contents").unwrap();
        // As qpdf wrote it: literal, but ciphertext outside an object
        // stream, which it writes as a hex string.
        let form = match encrypted && !packed {
            true => Form::Hex,
            false => Form::Literal,
        };
        assert_eq!(
            *contents.value(),
            Value::String(Str::bytes(b"A note"), Some(form)),
            "{name}"
        );
        // Clean, but for what the model finds of the encryption itself
        // (qpdf writes revision 6 in a PDF 1.7 file).
        let report = check(&data, &Hold::All(Made::Merged), &Options::default()).unwrap();
        let others: Vec<_> = (report.findings.iter())
            .filter(|f| !f.table.starts_with("Encryption") && !f.table.starts_with("CryptFilter"))
            .collect();
        assert!(others.is_empty(), "{name}: {report}");
        // The owner's password opens it too, to the same.
        if encrypted {
            let owned = read_by(&data, &[Password("owner")]);
            let opened = matches!(owned.encryption(), Encryption::Opened { owner: true, .. });
            assert!(opened, "{name}: {:?}", owned.encryption());
            assert!(owned.objects().eq(doc.objects()), "{name}");
            assert!(owned.unread().eq(doc.unread()), "{name}");
        }
    }
}

/// The file whose dictionaries are in object streams checks clean from
/// its bytes, as the command line checks it: its text annotation checked
/// once, and its object stream too, and its content, its annotation's
/// appearance. Its version is its header's, as its report says too.
#[test]
fn the_compressed_file_checks_clean() {
    let data = std::fs::read(fixture("qpdf-compressed")).unwrap();
    let options = Options::default();
    let report = check(&data, &Hold::All(Made::Merged), &options).unwrap();
    assert_eq!(report.findings, [], "{report}");
    assert_eq!(report.checked.get("AnnotText"), Some(&1), "{report}");
    assert_eq!(report.checked.get("ObjectStream"), Some(&1), "{report}");
    assert_eq!(report.content, 1, "{report}");
    let header = std::str::from_utf8(&data[5..8]).unwrap();
    let version: Version = header.parse().unwrap();
    assert_eq!(report.version, version);
    assert_eq!(file_version(&data, &options).unwrap(), version);
    assert_eq!(report.before, None);
    // It has no incremental update, so its newest alone isn't checked.
    let mut newest = Options::default();
    newest.last_update = true;
    let none = check(&data, &Hold::All(Made::Merged), &newest);
    assert!(matches!(none, Err(OpenError::NoUpdate)), "{none:?}");
}

/// The options' bounds are what the file is read under: the compressed
/// file's streams, its object stream and its cross-reference stream, cut
/// off by a reading that decodes fewer bytes of a stream than they hold
/// ([`Options::stream_bytes`]), or keeps fewer decoded in all
/// ([`Options::memory`]), are the reader's findings, in its words, and
/// the objects past the cut aren't read; under bounds that hold them, the
/// report is the default's.
#[test]
fn the_compressed_file_is_read_under_the_options_bounds() {
    let data = std::fs::read(fixture("qpdf-compressed")).unwrap();
    let hold = Hold::All(Made::Merged);
    let default = check(&data, &hold, &Options::default()).unwrap();
    assert_eq!(default.findings, [], "{default}");
    let mut roomy = Options::default();
    (roomy.stream_bytes, roomy.memory) = (Some(1 << 20), Some(1 << 20));
    assert_eq!(check(&data, &hold, &roomy).unwrap(), default);
    let (mut short, mut few) = (Options::default(), Options::default());
    short.stream_bytes = Some(16);
    few.memory = Some(16);
    for options in [short, few] {
        let cut = check(&data, &hold, &options).unwrap();
        let over: Vec<_> = (cut.findings.iter())
            .filter(|f| f.code.as_str() == "reader/decode")
            .filter(|f| f.value.contains("its output is over the limit"))
            .map(|f| f.object.map(|id| id.number))
            .collect();
        assert_eq!(over, [Some(7), Some(1)], "{cut}");
        assert_eq!(cut.checked.get("AnnotText"), None, "{cut}");
    }
}

#[test]
fn each_file_qpdf_wrote_checks_through_the_command_line() {
    for (name, _, encrypted) in FIXTURES {
        let path = fixture(name);
        let out = Command::new(env!("CARGO_BIN_EXE_pdf-lint"))
            .arg(&path)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        // Encrypted, a finding or more on the encryption dictionary, by
        // the version qpdf writes; else clean.
        let code = if encrypted { [0, 1] } else { [0, 0] };
        assert!(
            out.status.code().is_some_and(|c| code.contains(&c)),
            "{name}: {stdout}"
        );
        assert!(!stdout.contains("unresolved"), "{name}: {stdout}");
    }
}

/// The AES-256 file, whose user password is empty: a wrong password, which
/// is tried in the empty one's place, leaves it unread, said as ever; the
/// owner's opens it as the owner's, by its first password's UTF-8, and it's
/// checked. The library says the same of each: that no password given
/// opens it, and, by the owner's, the report the empty one's gives.
#[test]
fn a_wrong_password_on_a_file_any_password_opens_leaves_it_unread() {
    let path = fixture("qpdf-aes-256");
    let data = std::fs::read(&path).unwrap();
    let wrong = read_by(&data, &[Password("wrong")]);
    assert_eq!(*wrong.encryption(), Encryption::Locked);
    let owned = read_by(&data, &[Password("owner")]);
    let by = Some((0, Encoding::Utf8));
    let opened =
        matches!(owned.encryption(), Encryption::Opened { owner: true, by: b, .. } if *b == by);
    assert!(opened, "{:?}", owned.encryption());
    let given = |password: &str| {
        let mut options = Options::default();
        options.passwords = vec![pdf_lint::Password::new(password.to_string())];
        options
    };
    let hold = Hold::All(Made::Merged);
    let locked = |error: OpenError| matches!(error, OpenError::Locked { given: true });
    assert!(locked(check(&data, &hold, &given("wrong")).unwrap_err()));
    assert!(locked(file_version(&data, &given("wrong")).unwrap_err()));
    let by_owner = check(&data, &hold, &given("owner")).unwrap();
    let by_none = check(&data, &hold, &Options::default()).unwrap();
    assert_eq!(by_owner, by_none);
    let run = |password: &str| {
        Command::new(env!("CARGO_BIN_EXE_pdf-lint"))
            .args(["--password", password])
            .arg(&path)
            .output()
            .unwrap()
    };
    let out = run("wrong");
    assert_eq!(out.status.code(), Some(2));
    let said = format!(
        "{}: the password --password gives doesn't open it\n",
        path.display()
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), said);
    let out = run("owner");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.code().is_some_and(|c| c < 2), "{stdout}");
    assert!(
        out.stderr.is_empty() && stdout.contains(" objects checked"),
        "{stdout}"
    );
}
