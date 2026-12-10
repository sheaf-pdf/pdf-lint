//! What the crate's messages print: each error's message one line for a
//! person, the model's text it quotes escaped as `{:?}` escapes it, and not
//! cut, as the model is a folder its caller trusts. What a file gives is
//! never in a message; its `Debug`s are bounded (`extension::tests` and
//! `predicate::tests`, each `a_debug_..._is_bounded`).

use std::path::PathBuf;

use pdf_objects::chain;

use crate::grammar::{Error, TableError};

/// Panics unless `words` are one line for a person: no character Rust's `{:?}`
/// escapes, as a quote escapes the file's text, but `"`, `'` and `\`: no
/// control or format character (a line break, and a character that turns the
/// text's direction, among them), no line or paragraph separator and no space
/// but U+0020.
fn one_line(words: &str) {
    let stray = |c: char| !matches!(c, '"' | '\'' | '\\') && c.escape_debug().len() > 1;
    assert!(!words.contains(stray), "{words:?}");
}

/// Each rule a table breaks is said one line after its file and line, the
/// model's text it quotes, given ESC, CR, LF, `"`, `\` and a right-to-left
/// override, escaped and whole; and a table's name that holds a tab or a
/// line break is said escaped.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    let text = || "a\u{1b}[2J\r\n\"\\\u{202e}b".to_string();
    let escaped = "a\\u{1b}[2J\\r\\n\\\"\\\\\\u{202e}b";
    let quoting = [
        TableError::Wrap { item: text() },
        TableError::Type { name: text() },
        TableError::Inheritable { cell: text() },
        TableError::Group {
            column: "Link",
            group: text(),
        },
        TableError::EmptyItem { list: text() },
        TableError::OutOfPlace {
            text: text(),
            found: ')',
        },
        TableError::Open { text: text() },
    ];
    let others = [
        TableError::Unended,
        TableError::Crlf,
        TableError::Header,
        TableError::SecondRow { key: "Type".into() },
        TableError::NoRows,
        TableError::Repeating,
        TableError::Link {
            table: "Catalog".into(),
        },
        TableError::Fields { count: 3 },
        TableError::Missing { column: "Type" },
        TableError::Count {
            column: "Link",
            items: 2,
            types: 3,
        },
    ];
    let said = |error: TableError| {
        let error = Error::Table {
            file: PathBuf::from("Catalog.tsv"),
            line: Some(2),
            error,
        };
        chain(&error).to_string()
    };
    for error in quoting {
        let words = said(error);
        assert!(words.contains(escaped), "{words}");
        one_line(&words);
    }
    for error in others {
        let words = said(error);
        assert!(words.starts_with("Catalog.tsv: line 2: "), "{words}");
        one_line(&words);
    }
    let separator = Error::Separator {
        path: PathBuf::from("Cata\tlog\r\n.tsv"),
    };
    one_line(&separator.to_string());
    let repeated = Error::Repeated {
        name: "Cata\u{1b}log\u{202e}".to_string(),
        first: PathBuf::from("a\r\n.tsv"),
        second: PathBuf::from("b\u{2028}.tsv"),
    };
    one_line(&repeated.to_string());
}
