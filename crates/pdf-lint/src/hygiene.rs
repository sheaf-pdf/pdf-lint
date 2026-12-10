//! What the crate's own errors print: each message one line for a person.
//! What a hold, exempt or allowances file of its user's gives a message is
//! quoted by `{:?}`, escaped and not cut, as the file is its user's own; a
//! second allowance's key and file, which aren't quoted, are escaped as the
//! text report escapes a file's text ([`escaped`](crate::check::escaped)).
//! A path its user gave is said as given. What the text report writes of a
//! file is `check::shown`'s, and the command line's tests'.

use pdf_objects::chain;

use crate::check::escapes;
use crate::grammar::LoadError;
use crate::{Allowances, Exempt, Hold, Model, OpenError, VersionError};

/// Panics unless `words` are one line for a person: no control or format
/// character, line or paragraph separator, which the text report escapes.
fn one_line(words: &str) {
    assert!(!words.contains(escapes), "{words:?}");
}

/// Each of the crate's errors is said on one line: what a file of the
/// user's gives it, given ESC, `"`, `\`, a right-to-left override and DEL,
/// quoted escaped and whole, or escaped where it isn't quoted; a path as
/// given.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    // No white space, no delimiter of a name: one word, one name.
    let given = "a\u{1b}\"\\\u{202e}\u{7f}b";
    let quoted = format!("{given:?}");

    let held = [
        format!("{given} 0 built"),
        format!("1 {given} built"),
        format!("1 0 {given}"),
    ];
    for text in held {
        let words = chain(&Hold::parse(&text).unwrap_err()).to_string();
        assert!(
            words.starts_with(&format!("line 1: {quoted} isn't ")),
            "{words}"
        );
        one_line(&words);
    }
    let held = ["1 0 built 2", "1 0 built\n1 0 merged"];
    for text in held {
        one_line(&Hold::parse(text).unwrap_err().to_string());
    }

    let exempt = [
        given.to_string(),
        format!("/{given}#4"),
        format!("/{given}#00"),
        format!("/{given}\n/{given}"),
    ];
    // The line quoted whole, its `/` among it.
    let inside = &quoted[1..quoted.len() - 1];
    for text in exempt {
        let words = chain(&Exempt::parse(&text).unwrap_err()).to_string();
        assert!(words.contains(inside), "{words}");
        one_line(&words);
    }
    one_line(&Exempt::parse("/").unwrap_err().to_string());

    let rows = [
        format!("{given}\tKey\ttype\t*\t*\twhy"),
        format!("Catalog\tKey\t{given}\t*\t*\twhy"),
        format!("Catalog\tKey\ttype\t*\t{given}\twhy"),
    ];
    for row in rows {
        let words =
            chain(&Allowances::parse(&format!("# h\n{row}\n"), Model::embedded()).unwrap_err())
                .to_string();
        assert!(
            words.starts_with(&format!("line 2: {quoted} isn't ")),
            "{words}"
        );
        one_line(&words);
    }
    // A second row, its key and file escaped, a CR among them.
    let row = format!("Catalog\t{given}\r\ttype\t{given}\t*\twhy");
    let error = Allowances::parse(&format!("# h\n{row}\n{row}\n"), Model::embedded()).unwrap_err();
    let escaped = "a\\u{1b}\"\\\\u{202e}\\u{7f}b";
    assert_eq!(
        error.to_string(),
        format!("line 3: Catalog/{escaped}\\u{{d}} type in {escaped} from * is on line 2 already")
    );
    let others = [
        "",
        "# h\nCatalog\tKey\n",
        "# h\nCatalog\t\ttype\t*\t*\twhy\n",
        "# h\nCatalog\tKey\ttype\t\t*\twhy\n",
        "# h\nCatalog\tKey\ttype\t*\t*\t \n",
        "# h\nCatalog\tKey\ttype\t*\t*\twhy\n# among\n",
    ];
    for text in others {
        one_line(
            &Allowances::parse(text, Model::embedded())
                .unwrap_err()
                .to_string(),
        );
    }

    // A path as given; what's wrong at it after.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("allow.tsv");
    let row = format!("{given}\tKey\ttype\t*\t*\twhy");
    std::fs::write(&path, format!("# h\n{row}\n")).unwrap();
    let words = chain(&Allowances::read(&path, Model::embedded()).unwrap_err()).to_string();
    let at = format!("{}: line 2: {quoted} isn't ", path.display());
    assert!(words.starts_with(&at), "{words}");
    one_line(&words);
    let gone = dir.path().join("gone.tsv");
    let words = chain(&Allowances::read(&gone, Model::embedded()).unwrap_err()).to_string();
    assert!(
        words.starts_with(&format!("reading {}: ", gone.display())),
        "{words}"
    );
    one_line(&words);

    let empty = tempfile::tempdir().unwrap();
    let words = chain(&Model::load(empty.path()).unwrap_err()).to_string();
    assert_eq!(words, format!("{} has no tables", empty.path().display()));
    let lacks = LoadError::Lacks {
        table: "FileTrailer",
    };
    one_line(&lacks.to_string());
    // Why a file isn't checked, and a version that isn't one: words of
    // the crate's own, with nothing of a file's in them.
    for error in [
        OpenError::Locked { given: false },
        OpenError::Locked { given: true },
        OpenError::NoUpdate,
    ] {
        one_line(&error.to_string());
    }
    one_line(&"3.0".parse::<crate::Version>().unwrap_err().to_string());
    one_line(&VersionError.to_string());
}
