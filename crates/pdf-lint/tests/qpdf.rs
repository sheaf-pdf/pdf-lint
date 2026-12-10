//! Files qpdf, a second writer, linearizes, checked by pdf-lint from their
//! bytes: the linearization holds, and an update that voids it is found.
//! qpdf is pdf-fixtures', as pdf-structure's tests run it. What qpdf reads,
//! a document and not a file's bytes, is checked by the library's unit
//! tests.

use std::path::{Path, PathBuf};

use pdf_fixtures::qpdf::Qpdf;
use pdf_lint::{Hold, Linearized, Made, Options, Rule, check};
use pdf_objects::Object;
use pdf_structure::read as bytes;
use pdf_structure::write;

/// qpdf, which these tests need: `PDF_LINT_QPDF`, else `qpdf` on the
/// `PATH`. They're ignored, so that `cargo test` needs no qpdf, and run by
/// `just test-qpdf` against the pinned one; its absence then fails them,
/// rather than passing them unrun.
fn qpdf(file: &Path) -> Qpdf {
    let qpdf = Qpdf::new(file);
    if let Err(why) = qpdf.version() {
        panic!("these tests need qpdf ({why}): install it, or name it in PDF_LINT_QPDF");
    }
    qpdf
}

/// A committed fixture's path, by name: the files qpdf wrote, in
/// pdf-structure's `tests/files`.
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pdf-structure/tests/files")
        .join(format!("{name}.pdf"))
}

/// What qpdf linearizes, with object streams and without, holds by the
/// check pdf-lint makes of its bytes: it's linearized, and no
/// error of its linearization is found.
#[test]
#[ignore = "needs qpdf: just test-qpdf"]
fn what_qpdf_linearizes_holds() {
    let dir = tempfile::tempdir().unwrap();
    let program = std::env::var_os("PDF_LINT_QPDF").unwrap_or_else(|| "qpdf".into());
    for test in ["qpdf-plain", "qpdf-compressed"] {
        let path = fixture(test);
        qpdf(&path);
        for streams in ["disable", "generate"] {
            let out = dir.path().join(format!("{test}-{streams}.pdf"));
            let status = std::process::Command::new(&program)
                .arg("--linearize")
                .arg(format!("--object-streams={streams}"))
                .args([&path, &out])
                .status()
                .unwrap();
            assert!(status.success(), "{test}, {streams}: qpdf {status}");
            let data = std::fs::read(&out).unwrap();
            let report = check(&data, &Hold::All(Made::Merged), &Options::default()).unwrap();
            let found: Vec<_> = (report.findings.iter())
                .filter(|f| f.rule == Rule::Linearization)
                .collect();
            assert!(found.is_empty(), "{test}, {streams}: {report}");
            assert_eq!(
                report.linearized,
                Some(Linearized::Holds),
                "{test}, {streams}"
            );
        }
    }
}

/// What qpdf linearizes, with object streams and without, then updated by
/// pdf-structure's writer, its catalog written again: that the update voids
/// the linearization is found, once, and the file as first written holds,
/// so nothing of its linearization is.
#[test]
#[ignore = "needs qpdf: just test-qpdf"]
fn what_qpdf_linearizes_then_updated_is_found_so() {
    let dir = tempfile::tempdir().unwrap();
    let program = std::env::var_os("PDF_LINT_QPDF").unwrap_or_else(|| "qpdf".into());
    for test in ["qpdf-plain", "qpdf-compressed"] {
        let path = fixture(test);
        qpdf(&path);
        for streams in ["disable", "generate"] {
            let out = dir.path().join(format!("{test}-{streams}.pdf"));
            let status = std::process::Command::new(&program)
                .arg("--linearize")
                .arg(format!("--object-streams={streams}"))
                .args([&path, &out])
                .status()
                .unwrap();
            assert!(status.success(), "{test}, {streams}: qpdf {status}");
            let data = std::fs::read(&out).unwrap();
            let reading = bytes::Reading::open(&data[..], &bytes::Options::DEFAULT).unwrap();
            let root = (reading.trailer().dict().get(b"Root"))
                .and_then(|r| r.as_reference())
                .unwrap();
            let mut catalog = reading.get(root).unwrap().clone();
            catalog
                .as_dict_mut()
                .unwrap()
                .set("PageLayout", Object::name("SinglePage"));
            let base = write::Base::of(&reading).unwrap();
            let bodies = [(root, write::Body::from(&catalog))];
            let options = write::Options::DEFAULT;
            let mut updated = data.clone();
            write::update(&mut updated, &base, bodies, None, None, &options).unwrap();
            let report = check(&updated, &Hold::All(Made::Merged), &Options::default()).unwrap();
            let found: Vec<_> = (report.findings.iter())
                .filter(|f| matches!(f.rule, Rule::Linearization | Rule::Updated))
                .map(|f| f.rule)
                .collect();
            assert_eq!(found, [Rule::Updated], "{test}, {streams}: {report}");
            assert_eq!(
                report.linearized,
                Some(Linearized::Updated { held: true }),
                "{test}, {streams}"
            );
        }
    }
}
