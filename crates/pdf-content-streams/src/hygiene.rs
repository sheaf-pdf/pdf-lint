//! What the crate's messages and `Debug`s print of content: each fault's
//! and error's message one line for a person, what it quotes escaped and
//! cut (pdf-objects' [`fault::quote`](pdf_objects::fault::quote)), and
//! each value's `Debug` bounded, an image's and a stream's data by its
//! length.

use pdf_objects::limits::BudgetExhausted;
use pdf_objects::{Object, ObjectId, Rules, dict, resolve_fn};

use crate::fault::Fault;
use crate::fuzz::{Collected, one_line};
use crate::lim::{Lim, Under, marked, operations, tokens, without_keys};
use crate::{
    Concat, ContentWriter, Error, ErrorKind, Join, MarkedNest, Pos, Properties, Props, Pushed, Res,
    ResCx, ResError, Reserved, SpanAcross, SpliceError, Tok, TooLarge, Unheld, contents,
};

/// A word content might give a message to quote: ESC and a terminal's
/// sequence, CR, LF, `"`, `\`, a right-to-left override, and past 40
/// bytes, with `é` across the 40th.
const WORD: &[u8] = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné and on".as_bytes();

/// [`WORD`] as a message quotes it: each of those escaped as `{:?}`
/// escapes them, and cut before `é`, `…` after.
fn quoted() -> String {
    format!(r#"\u{{1b}}[2J\r\n\"\\\u{{202e}}{}…"#, "n".repeat(28))
}

/// Each fault that quotes what's written, given [`WORD`], is one line, and
/// quotes it escaped and cut; every other fault and every error is one
/// line too, and quotes none of it. So are the faults reading content
/// that holds such words tells.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    assert_eq!(WORD.len(), 48);
    let written = WORD;
    let quoting = [
        Fault::Number { written },
        Fault::OutOfRange { written },
        Fault::HexString { written },
        Fault::Name {
            written,
            stray: true,
            nul: true,
        },
        Fault::StringCr { written },
        Fault::Long { written },
        Fault::Closer { written },
        Fault::Brace { written },
        Fault::Keyword { written },
        Fault::Key { written },
        Fault::NoValue { written },
        Fault::NestedArray { written },
        Fault::NoDict { written },
        Fault::Across { written },
        Fault::EscapedKey { written },
        Fault::BeforeEi { written },
        Fault::DictEnd { written },
        Fault::LoneBi { written },
    ];
    assert_eq!(quoting.len(), 18);
    for fault in quoting {
        let words = fault.to_string();
        one_line(&words);
        assert!(words.contains(&quoted()), "{words}");
    }
    // A byte by its number, a count, a key's name and lengths: none of
    // what's written.
    let others = [
        Fault::HighByte { written: b"\x80" },
        Fault::Trailing { count: 3 },
        Fault::Abbreviation {
            written,
            key: "ColorSpace",
        },
        Fault::ImageLength { given: 9, read: 8 },
        Fault::AfterId,
    ];
    let mut said: Vec<String> = others.iter().map(ToString::to_string).collect();
    let kinds = [
        ErrorKind::String,
        ErrorKind::HexString,
        ErrorKind::Array,
        ErrorKind::Dict,
        ErrorKind::InlineImage,
        ErrorKind::Depth,
        ErrorKind::Operands,
        ErrorKind::InlineImageSize,
        ErrorKind::ImageEnds,
        ErrorKind::Marked,
        ErrorKind::Emc,
        ErrorKind::MarkedSize,
    ];
    said.extend(kinds.map(|kind| Error { at: 7, kind }.to_string()));
    let span = SpanAcross {
        start: Pos { stream: 0, at: 2 },
        end: Pos { stream: 1, at: 13 },
    };
    let exhausted: BudgetExhausted = (pdf_objects::limits::Bounds::DEFAULT.budget())
        .charge_memory(usize::MAX)
        .unwrap_err();
    let splices = [
        SpliceError::Read(Error {
            at: 7,
            kind: ErrorKind::String,
        }),
        SpliceError::OutOfRange(span),
        SpliceError::Overlap(span),
        SpliceError::Unsafe(span),
        SpliceError::List(span),
        SpliceError::Capped(span),
        SpliceError::Budget(exhausted),
    ];
    said.extend(splices.iter().map(ToString::to_string));
    said.push(ResError::Empty.to_string());
    said.push(ResError::Unheld(Unheld { object: 1 }).to_string());
    let too_large = TooLarge { cap: 9 };
    said.push(too_large.to_string());
    said.push(Pushed::<ResError>::TooLarge(too_large).to_string());
    said.push(Pushed::Decode(ResError::Empty).to_string());
    for words in &said {
        one_line(words);
        assert!(!words.contains("nnnn"), "{words}");
    }

    // What reading content tells: a string with ESC and a CR in it, a name
    // past 40 bytes with ESC, `"`, `\`, a right-to-left isolate (U+2067,
    // whose bytes hold no 0x80, white-space to PDFium) and a stray `#`, and
    // a keyword with ESC and `"` in an array, told as the array is read.
    let content = [
        &b"(a\x1b\rb) Tj /A\x1b\"\\\xe2\x81\xa7"[..],
        &[b'n'; 40],
        b"#z 12 Tf [\x1b\"x] TJ",
    ]
    .concat();
    let mut kept = Collected::default();
    let none = ResCx::none();
    let read: Vec<_> = (operations(&content, &none, &Lim::DEFAULT).with_sink(&mut kept))
        .map(Result::unwrap)
        .collect();
    for operand in read.iter().flat_map(|op| op.operands()) {
        operand.faults_with(&mut kept);
    }
    let words: Vec<String> = kept.0.iter().map(|(_, fault)| fault.to_string()).collect();
    words.iter().for_each(|words| one_line(words));
    let name = format!(
        r#"the name /A\u{{1b}}\"\\\u{{2067}}{}… has a # without two hex digits after it, which readers read differently"#,
        "n".repeat(32)
    );
    assert_eq!(
        words,
        [
            r"the string (a\u{1b}\rb) has a CR written in it, read as written, where ISO 32000-2 reads LF",
            &name,
            r#"\u{1b}\"x is no object, where one is written"#,
        ]
    );
}

/// A string as long as content may give, its end marked.
fn long() -> String {
    format!("{}STRING_END", "s".repeat(1990))
}

/// An inline image's or a stream's data, larger than any `Debug` shows,
/// marked.
fn data() -> String {
    format!("STREAM_MARKER{}", "d".repeat(8192 - 13))
}

/// The most a `Debug` or a message below may print: an operation's
/// operands and an image's dictionary print their places, and a property
/// list in full, its strings bounded.
const MOST: usize = 2048;

/// That `shown`, what `what` prints, is under [`MOST`] bytes and holds
/// neither the data's marker nor the long string's end; and holds
/// something.
fn bounded(what: &str, shown: &str) {
    assert!(!shown.is_empty(), "{what} prints nothing");
    assert!(shown.len() < MOST, "{what}: {} bytes: {shown}", shown.len());
    assert!(
        !shown.contains("STREAM_MARKER") && !shown.contains("STRING_END"),
        "{what} prints the data or a long string whole: {shown}"
    );
}

/// The `Debug` of each of the crate's public types that holds content
/// (tokens and operations, what's read from them, a page's streams
/// joined, faults and errors, marked content and its property lists, a
/// list written again, resources and what the writer writes), built from
/// content with strings, a hex string and an operator of 2,000 bytes and an
/// inline image of 8 KiB, is under 2 KiB and holds neither the image's data
/// nor a string's end; so is the message of each fault and error.
#[test]
fn each_debug_and_message_is_bounded() {
    let (long, data) = (long(), data());
    let content = format!(
        "q /F1 12 Tf ({long}) Tj [({long}) -20 ({long})] TJ {long} \
         /Span <</ActualText ({long}) /Tool 1>> BDC EMC /Artifact /P0 BDC <{long}> Tj EMC \
         BI /W 8192 /H 1 /BPC 8 /CS /G ID {data} EI Q"
    );
    let s = content.as_bytes();
    let none = ResCx::none();
    let limits = Lim::DEFAULT;

    // Tokens, as they're read and each one.
    let mut read = tokens(s, &none, &limits);
    bounded("Tokens", &format!("{read:?}"));
    for token in read.by_ref() {
        bounded("Tok", &format!("{:?}", token.unwrap()));
    }
    bounded("Tokens read", &format!("{read:?}"));
    bounded("Tok::Op", &format!("{:?}", Tok::Op(long.as_bytes())));
    bounded(
        "Tok::Operand",
        &format!("{:?}", Tok::Operand(long.as_bytes())),
    );

    // Operations, their operands, an array's elements and an image.
    let mut ops = operations(s, &none, &limits);
    bounded("Operations", &format!("{ops:?}"));
    let mut images = 0;
    for op in ops.by_ref().map(Result::unwrap) {
        bounded("Operation", &format!("{op:?}"));
        bounded("iter::Operands", &format!("{:?}", op.operands()));
        for operand in op.operands() {
            bounded("Operand", &format!("{operand:?}"));
            let mut elements = operand.elements();
            bounded("Elements", &format!("{elements:?}"));
            for element in elements.by_ref() {
                bounded("an element", &format!("{element:?}"));
            }
        }
        if let Some(image) = op.inline_image() {
            images += 1;
            bounded("InlineImage", &format!("{image:?}"));
        }
    }
    assert_eq!(images, 1);
    bounded("Operations read", &format!("{ops:?}"));

    // Faults, among them a hex string's bytes that are no hex digits, and
    // their words.
    let mut kept = Collected::default();
    tokens(s, &none, &limits)
        .with_sink(&mut kept)
        .for_each(drop);
    assert!(
        kept.0
            .iter()
            .any(|(_, f)| matches!(f, Fault::HexString { .. }))
    );
    for (_, fault) in &kept.0 {
        bounded("Fault", &format!("{fault:?}"));
        bounded("Fault's message", &fault.to_string());
    }
    let error = tokens(b"(a", &none, &limits).last().unwrap().unwrap_err();
    bounded("Error", &format!("{error:?}"));

    // A page's streams, joined and as they're joined.
    let tail = format!("({long}) Tj");
    let page = Concat::new(&[s, tail.as_bytes()]);
    bounded("Concat", &format!("{page:?}"));
    let mut join = Join::new(&limits.bounds());
    join.push(s).unwrap();
    join.push(tail.as_bytes()).unwrap();
    bounded("Join", &format!("{join:?}"));

    // A page's `/Contents` listed: how many elements are left, none of
    // them, nor the objects they're read from.
    let held = Object::from(dict! { "Alt" => Object::bytes(long.clone()) });
    let objects = resolve_fn(|_: ObjectId| Some(&held));
    let written = Object::from(vec![Object::bytes(long.clone()); 4096]);
    let mut listed = contents(&objects, &written, Rules::Iso);
    assert_eq!(format!("{listed:?}"), "Contents { left: 4096, .. }");
    assert_eq!(listed.next(), Some(Ok(None)));
    assert_eq!(format!("{listed:?}"), "Contents { left: 4095, .. }");
    let alone = contents(&objects, &held, Rules::Iso);
    assert_eq!(format!("{alone:?}"), "Contents { left: 0, .. }");

    // Marked content, a named list, and what's stepped through.
    let stream = || {
        Object::from(pdf_objects::Stream::new(
            dict! {},
            data.clone().into_bytes(),
        ))
    };
    let named = dict! {
        "Alt" => Object::bytes(long.clone()),
        "Text" => Object::text(&long),
        "Data" => stream(),
    };
    let props = Properties::new([(b"P0".to_vec(), named)]);
    bounded("Properties", &format!("{props:?}"));
    bounded("iter::Lists", &format!("{:?}", props.lists()));
    let found = marked(&page, &props, &none, &limits).unwrap();
    assert!(matches!(found[0].props, Some(Props::Inline(_))));
    assert!(matches!(found[1].props, Some(Props::Named(_, Some(_)))));
    bounded("Marked", &format!("{found:?}"));
    for m in &found {
        bounded("Props", &format!("{:?}", m.props));
    }
    let mut nest = MarkedNest::new(&props).under(limits.caps());
    let mut budget = limits.budget();
    for op in page.operations_under(&none, &limits) {
        nest.step(&page, &op.unwrap(), &mut budget).unwrap();
    }
    bounded("MarkedNest", &format!("{nest:?}"));

    // A list written again, its strings kept.
    let keys: [&[u8]; 1] = [b"Tool"];
    let rewrite = without_keys(&page, &none, &limits, found[0].span, &keys).unwrap();
    bounded("Rewrite", &format!("{rewrite:?}"));

    // Resources: a string, text and data in memory, and the copies a
    // resources dictionary's names give.
    let res = Res::of([
        Object::from(dict! { "Alt" => Object::bytes(long.clone()), "Text" => Object::text(&long) }),
        stream(),
    ])
    .unwrap();
    bounded("Res", &format!("{res:?}"));
    bounded("ResBody", &format!("{:?}", res.body));
    assert!(format!("{res:?}").contains("Bytes(8192 bytes)"));
    let resources = Object::from(dict! {
        "Properties" => dict! { "ShAAAAAA" => dict! { "Alt" => Object::bytes(long.clone()) } },
    });
    let nothing = resolve_fn(|_: ObjectId| None);
    let reserved = Reserved::read(nothing, Some(&resources));
    bounded("Reserved", &format!("{reserved:?}"));

    // What the writer writes, and what it draws with.
    let mut w = ContentWriter::new();
    w.show(long.as_bytes());
    let list = Res::dict(dict! { "ActualText" => Object::bytes(long.clone()) }).unwrap();
    w.begin_marked("Span", list);
    w.end_marked();
    w.draw(res);
    bounded("ContentWriter", &format!("{w:?}"));
    let (written, needs) = w.finish(&reserved);
    assert!(written.windows(long.len()).any(|w| w == long.as_bytes()));
    bounded("ResourceNeeds", &format!("{needs:?}"));
    bounded("Need", &format!("{:?}", needs.0[0]));
}
