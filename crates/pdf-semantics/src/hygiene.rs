//! What the crate's messages and `Debug`s print of a file: each fault's
//! and error's message one line for a person, what it quotes escaped and
//! cut (pdf-objects' [`fault::quote`](pdf_objects::fault::quote)), and
//! each value's `Debug` bounded, its strings never whole past 64 bytes.

use pdf_objects::{Object, ObjectId, Unreadable, Why, chain, dict};

use crate::fault::Fault;
use crate::fuzz::one_line;
use crate::lim::{Lim, read_metadata, read_xmp};
use crate::xmp::{self, ClaimError, Claims, XmpWhy};
use crate::{action, date, dest, files, info, labels, ocg, outlines, pages, script, tree, viewer};

/// A word a file might give a message to quote: ESC and a terminal's
/// sequence, CR, LF, `"`, `\`, a right-to-left override, and past 40
/// bytes, with `é` across the 40th.
const WORD: &str = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné and on";

/// [`WORD`] as a message quotes it: each of those escaped as `{:?}`
/// escapes them, and cut before `é`, `…` after.
fn quoted() -> String {
    format!(r#"\u{{1b}}[2J\r\n\"\\\u{{202e}}{}…"#, "n".repeat(28))
}

/// Each message that quotes what a file or a caller gives, given [`WORD`],
/// is one line, and quotes it escaped and cut: a name tree's key given
/// twice and a claim's value; the XML reader's words, escaped and cut at
/// 160 bytes. An outline's `/Count` is said as a number, or none. So are
/// the words reading a packet whose names hold such bytes gives.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    assert_eq!(WORD.len(), 48);
    let value = WORD.to_string();
    let quoting = [
        tree::WriteError::RepeatedName {
            key: WORD.as_bytes().to_vec(),
        }
        .to_string(),
        ClaimError::Part {
            claim: "pdfaid:part",
            value: value.clone(),
        }
        .to_string(),
        ClaimError::Level { value }.to_string(),
    ];
    for words in &quoting {
        one_line(words);
        assert!(words.contains(&quoted()), "{words}");
    }
    assert_eq!(
        quoting[0],
        format!("the name tree's key {} is given twice", quoted())
    );
    assert_eq!(
        quoting[1],
        format!(r#"pdfaid:part "{}" isn't a number"#, quoted())
    );
    assert_eq!(
        quoting[2],
        format!(r#"pdfaid:conformance "{}" isn't a letter"#, quoted())
    );

    // The XML reader's words: whole to 160 bytes, escaped; past them cut
    // before a character, marked.
    let escaped = format!(r#"\u{{1b}}[2J\r\n\"\\\u{{202e}}{}é and on"#, "n".repeat(28));
    let xml = XmpWhy::Xml(WORD.to_string());
    assert_eq!(xml.to_string(), escaped);
    let long = XmpWhy::Xml(format!("{WORD}{}€ and on", "x".repeat(111)));
    let cut = format!("{escaped}{}…", "x".repeat(111));
    assert_eq!(long.to_string(), cut);
    let stopped = xmp::Error {
        read: Claims::default(),
        at: 7,
        why: xml,
    };
    let said = chain(&stopped).to_string();
    assert_eq!(
        said,
        format!("XMP metadata reads no further than byte 7: {escaped}")
    );

    // An outline's `/Count` as written, or none where it isn't an integer.
    let count = |count| Fault::OutlineCount { count, expected: 3 }.to_string();
    assert_eq!(
        count(Some(-2)),
        "an outline's /Count is -2, where 3 was expected"
    );
    assert_eq!(
        count(None),
        "an outline's /Count is none, where 3 was expected"
    );

    // The crate's other messages quote nothing of a file: a key's name,
    // object numbers, counts, a date's field.
    let id = ObjectId::new(4, 0);
    let unreadable = Unreadable::new(id, Why::Locked, "4 0 R doesn't read");
    let others = [
        Fault::Damaged { id }.to_string(),
        Fault::ReferenceLoop { id }.to_string(),
        Fault::Unchecked {
            id,
            why: Why::Bounds,
        }
        .to_string(),
        Fault::OutlineCount {
            count: Some(1),
            expected: 2,
        }
        .to_string(),
        Fault::InfoDate {
            key: "ModDate",
            error: date::Error::NoPrefix,
        }
        .to_string(),
        tree::WriteError::RepeatedNumber { key: -1 }.to_string(),
        tree::WriteError::StreamValue.to_string(),
        xmp::WriteError::Character {
            claim: "pdfaid:part",
            at: 2,
            character: '\u{1}',
        }
        .to_string(),
        chain(&dest::Error::Unreadable(unreadable.clone())).to_string(),
        chain(&action::Error::Unreadable(unreadable.clone())).to_string(),
        chain(&script::Error::Unreadable(unreadable.clone())).to_string(),
        chain(&outlines::Error::Unreadable(unreadable.clone())).to_string(),
        chain(&pages::Error::Unreadable(unreadable.clone())).to_string(),
        chain(&crate::Error::from(dest::Error::Unreadable(unreadable))).to_string(),
        labels::WriteError::NegativeStartPage { start_page: -1 }.to_string(),
        pages::WriteError::Fanout { fanout: 1 }.to_string(),
    ];
    for words in &others {
        one_line(words);
    }

    // What reading a packet gives where it stops: the reader's words,
    // escaped, an element's name with ESC and a right-to-left override in
    // them, and a `"` the reader looked for.
    let said = |packet: &str| {
        let packet = format!("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">{packet}</x:xmpmeta>");
        let error = read_xmp(packet.as_bytes(), None, &Lim::DEFAULT, &mut ()).unwrap_err();
        let said = chain(&error).to_string();
        one_line(&said);
        let again = read_metadata(packet.as_bytes(), None, &Lim::DEFAULT, &mut ());
        assert_eq!(chain(&again.unwrap_err()).to_string(), said);
        said
    };
    assert_eq!(
        said("<a\u{1b}\u{202e}b></c>"),
        r"XMP metadata reads no further than byte 44: ill-formed document: expected `</a\u{1b}\u{202e}b>`, but `</c>` was found"
    );
    assert_eq!(
        said("<a b=\"c></a>"),
        r#"XMP metadata reads no further than byte 36: syntax error: attribute value not closed: `\"` not found before end of input"#
    );
}

/// A string as long as a file may give, past the 64 bytes a `Debug`
/// shows, its end marked.
pub(crate) fn long() -> String {
    format!("{}STRING_END", "s".repeat(1990))
}

/// A stream's data, larger than any `Debug` shows, marked.
fn data() -> Vec<u8> {
    let mut data = vec![b'd'; 8192];
    data[..13].copy_from_slice(b"STREAM_MARKER");
    data
}

/// The most a `Debug` or a message below may print: a page's dictionary
/// and a written node's print in full, their strings bounded.
const MOST: usize = 2048;

/// That `shown`, what `what` prints, is under [`MOST`] bytes and holds
/// neither the stream's data nor the long string's end; and holds
/// something.
pub(crate) fn bounded(what: &str, shown: &str) {
    assert!(!shown.is_empty(), "{what} prints nothing");
    assert!(shown.len() < MOST, "{what}: {} bytes: {shown}", shown.len());
    assert!(
        !shown.contains("STREAM_MARKER") && !shown.contains("STRING_END"),
        "{what} prints a stream's data or a long string whole: {shown}"
    );
}

/// The `Debug` of each of the crate's public types that holds a file's
/// text or a caller's (a document's information and its XMP packet's, an
/// outline, a destination, an action, a page label, a file specification,
/// optional content, the catalog's view, a page and its tree, a name
/// tree's walk), and of each error and fault, built from strings and keys
/// of 2,000 bytes and a stream of 8 KiB, is under 2 KiB and holds neither
/// a string's end nor the stream's data; so is the message of each that
/// has one.
#[test]
fn each_debug_and_message_is_bounded() {
    let long = long();
    let bytes = || long.clone().into_bytes();
    let some = || Some(long.clone());
    let id = ObjectId::new(4, 0);
    let mut debugs: Vec<(&str, String)> = Vec::new();
    let mut messages: Vec<(&str, String)> = Vec::new();

    // XMP: the claims, their errors, the packet's metadata.
    let claims = Claims {
        pdfa_part: some(),
        pdfa_conformance: some(),
        pdfa_rev: some(),
        pdfua_part: some(),
        pdfua_rev: some(),
        pdfvt_version: some(),
    };
    let part = ClaimError::Part {
        claim: "pdfaid:part",
        value: long.clone(),
    };
    let level = ClaimError::Level {
        value: long.clone(),
    };
    let why = XmpWhy::Xml(long.clone());
    let stopped = xmp::Error {
        read: claims.clone(),
        at: 7,
        why: why.clone(),
    };
    let metadata = xmp::Metadata {
        claims: claims.clone(),
        pdfx_version: some(),
        pdfe_version: some(),
        title: some(),
        creators: vec![long.clone()],
        description: some(),
        subjects: vec![long.clone()],
        format: some(),
        creator_tool: some(),
        create_date: some(),
        modify_date: some(),
        metadata_date: some(),
        keywords: some(),
        producer: some(),
        trapped: some(),
    };
    let spaced = xmp::WriteError::Spaced {
        claim: "pdfaid:part",
    };
    debugs.push(("xmp::Claims", format!("{claims:?}")));
    debugs.push(("xmp::ClaimError", format!("{part:?} {level:?}")));
    debugs.push(("xmp::XmpWhy", format!("{why:?}")));
    debugs.push(("xmp::Error", format!("{stopped:?}")));
    debugs.push(("xmp::Metadata", format!("{metadata:?}")));
    debugs.push(("xmp::WriteError", format!("{spaced:?}")));
    messages.push(("xmp::ClaimError", format!("{part} {level}")));
    messages.push(("xmp::XmpWhy", why.to_string()));
    messages.push(("xmp::Error", chain(&stopped).to_string()));
    messages.push(("xmp::WriteError", spaced.to_string()));

    // The document's information.
    let information = info::Info {
        title: some(),
        author: some(),
        subject: some(),
        keywords: some(),
        creator: some(),
        producer: some(),
        created: Some(info::Dated::Text(long.clone())),
        modified: Some(info::Dated::Date(date::Date::new(2026).unwrap())),
        trapped: Some(info::Trapped::True),
    };
    debugs.push(("info::Info", format!("{information:?}")));
    debugs.push(("info::Dated", format!("{:?}", information.created)));
    let undated = date::Error::OutOfRange {
        field: date::Field::Month,
    };
    debugs.push(("date::Error", format!("{undated:?}")));
    messages.push(("date::Error", undated.to_string()));

    // Destinations, actions and outlines.
    let named = dest::Dest::Named {
        name: bytes(),
        kind: dest::DestNameKind::ByteString,
    };
    let actions = vec![
        action::Action::GoTo {
            dest: Some(named.clone()),
        },
        action::Action::GoToR {
            file: some(),
            dest: Some(named.clone()),
            new_window: None,
        },
        action::Action::GoToE {
            file: some(),
            dest: None,
        },
        action::Action::Uri {
            uri: bytes(),
            is_map: false,
        },
        action::Action::Named(action::NamedAction::Other(bytes().into())),
        action::Action::Launch {
            file: some(),
            new_window: None,
        },
        action::Action::SubmitForm {
            url: some(),
            flags: 0,
        },
        action::Action::Other(bytes().into()),
    ];
    let additional = action::AdditionalActions {
        enter: actions.clone(),
        ..action::AdditionalActions::default()
    };
    let opened = action::OpenAction::Actions(actions.clone());
    debugs.push(("dest::Dest", format!("{named:?}")));
    debugs.push((
        "dest::DestTable",
        format!("{:?}", dest::DestTable::default()),
    ));
    debugs.push(("action::Action", format!("{actions:?}")));
    debugs.push(("action::AdditionalActions", format!("{additional:?}")));
    debugs.push(("action::OpenAction", format!("{opened:?}")));
    // A script, a string and a stream, and the document's own by a name.
    let scripts = [Object::bytes(bytes()), Object::from(ObjectId::new(5, 0))]
        .map(|js| dict! { "S" => Object::name("JavaScript"), "JS" => js });
    let held = std::collections::BTreeMap::from([(
        ObjectId::new(5, 0),
        Object::from(pdf_objects::Stream::new(dict! {}, data())),
    )]);
    let listed: Vec<Object> = (scripts.into_iter())
        .flat_map(|action| [Object::bytes(bytes()), Object::from(action)])
        .collect();
    let catalog = dict! { "Names" => dict! { "JavaScript" => dict! { "Names" => listed } } };
    let mut budget = pdf_objects::limits::Budget::default();
    let rules = pdf_objects::Rules::Iso;
    let read = script::document(&held, &catalog, rules, &mut budget, &mut ()).unwrap();
    assert_eq!(read.len(), 2);
    for own in &read {
        debugs.push(("script::DocumentScript", format!("{own:?}")));
        debugs.push(("script::Script", format!("{:?}", own.script)));
    }
    let item = outlines::OutlineItem {
        id: Some(id),
        title: long.clone(),
        open: true,
        raw_count: Some(1),
        dest: Some(named.clone()),
        actions: actions[3..4].to_vec(),
        color: None,
        flags: outlines::OutlineFlags::default(),
        struct_elem: None,
        children: Vec::new(),
    };
    let item = outlines::OutlineItem {
        children: vec![item.clone()],
        ..item
    };
    let node = outlines::OutlineNode::new(long.clone())
        .with_uri(long.as_bytes())
        .with_children([outlines::OutlineNode::new(long.clone()).with_dest(named.clone())]);
    let target = outlines::OutlineTarget::Action(dict! { "URI" => Object::bytes(bytes()) });
    let written = outlines::WrittenOutlines {
        root: id,
        nodes: vec![(id, dict! { "Title" => Object::text(&long) })],
    };
    debugs.push(("outlines::OutlineItem", format!("{item:?}")));
    debugs.push(("outlines::OutlineNode", format!("{node:?}")));
    debugs.push(("outlines::OutlineTarget", format!("{target:?}")));
    debugs.push(("outlines::WrittenOutlines", format!("{written:?}")));

    // Page labels, files, optional content and the catalog's view.
    let range = labels::LabelRange::new(0, None).with_prefix(long.clone());
    let page_labels = labels::PageLabels::from_ranges(vec![range.clone(); 3]);
    debugs.push(("labels::LabelRange", format!("{range:?}")));
    debugs.push(("labels::PageLabels", format!("{page_labels:?}")));
    let other = files::AfRelationship::Other(bytes().into());
    let embedded = files::EmbeddedFile {
        stream_id: id,
        subtype: some(),
        size: Some(8192),
        created: Some(info::Dated::Text(long.clone())),
        modified: None,
        checksum: Some([7; 16]),
    };
    let spec = files::FileSpec {
        id: Some(id),
        tree_key: some(),
        name: long.clone(),
        unicode_file: some(),
        file: some(),
        description: some(),
        volatile: false,
        relationship: Some(other.clone()),
        embedded: Some(embedded.clone()),
    };
    let new = files::NewEmbeddedFile::new(long.clone(), 8192)
        .with_subtype(long.clone())
        .with_description(long.clone())
        .with_relationship(other.clone());
    let stream = dict! { "Subtype" => Object::name(bytes()), "Length" => 8192 };
    let written_file = files::WrittenEmbeddedFile {
        stream_dict: stream,
        filespec_dict: dict! { "UF" => Object::text(&long), "Desc" => Object::text(&long) },
    };
    debugs.push(("files::AfRelationship", format!("{other:?}")));
    debugs.push(("files::EmbeddedFile", format!("{embedded:?}")));
    debugs.push(("files::FileSpec", format!("{spec:?}")));
    debugs.push(("files::NewEmbeddedFile", format!("{new:?}")));
    debugs.push(("files::WrittenEmbeddedFile", format!("{written_file:?}")));
    let group = ocg::Ocg {
        id,
        name: long.clone(),
        intents: vec![bytes().into()],
        usage: ocg::OcUsage::default(),
    };
    let app = ocg::OcUsageApp {
        event: ocg::OcEvent::View,
        ocgs: vec![id],
        categories: vec![bytes().into()],
    };
    let config = ocg::OcConfig {
        name: some(),
        creator: some(),
        order: vec![ocg::OcOrderItem::Section {
            label: some(),
            items: vec![ocg::OcOrderItem::Group(id)],
        }],
        usage_apps: vec![app.clone()],
        ..ocg::OcConfig::default()
    };
    let properties = ocg::OcProperties {
        groups: vec![group.clone()],
        default_config: config.clone(),
        configs: vec![config.clone()],
    };
    debugs.push(("ocg::Ocg", format!("{group:?}")));
    debugs.push(("ocg::OcUsageApp", format!("{app:?}")));
    debugs.push(("ocg::OcConfig", format!("{config:?}")));
    debugs.push(("ocg::OcProperties", format!("{properties:?}")));
    let view = viewer::CatalogView {
        lang: some(),
        viewer_prefs: Some(viewer::ViewerPrefs::default()),
        ..viewer::CatalogView::default()
    };
    debugs.push(("viewer::CatalogView", format!("{view:?}")));

    // A page tree whose page holds a long string and a stream's data, and
    // a name tree whose key is long.
    let contents = pdf_objects::Stream::new(dict! {}, data());
    let objects: Vec<(ObjectId, Object)> = vec![
        (
            ObjectId::new(2, 0),
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
            }),
        ),
        (
            ObjectId::new(3, 0),
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Contents" => Object::reference(5),
                "PieceInfo" => dict! { "Note" => Object::bytes(bytes()) },
            }),
        ),
        (ObjectId::new(5, 0), Object::from(contents)),
    ];
    let objects: std::collections::BTreeMap<ObjectId, Object> = objects.into_iter().collect();
    let resolve = pdf_objects::resolve_fn(|id: ObjectId| objects.get(&id));
    let catalog = dict! { "Pages" => Object::reference(2) };
    let rules = pdf_objects::Rules::Iso;
    let tree = crate::lim::pages(resolve, &catalog, rules, &Lim::DEFAULT, &mut ()).unwrap();
    let table = pages::PageTable::from_pages(resolve, &tree);
    debugs.push(("pages::Pages", format!("{tree:?}")));
    debugs.push(("pages::Page", format!("{:?}", tree.get(0).unwrap())));
    debugs.push(("pages::PageTable", format!("{table:?}")));
    let root = Object::from(tree::write_names([(bytes(), Object::from(1))]).unwrap());
    let mut walk = crate::lim::names(resolve, &root, &Lim::DEFAULT, ());
    debugs.push(("tree::Names", format!("{walk:?}")));
    let (key, _) = walk.next().unwrap().unwrap();
    assert_eq!(key, long.as_bytes());
    debugs.push(("tree::Names read", format!("{walk:?}")));

    // Errors and faults.
    let repeated = tree::WriteError::RepeatedName { key: bytes() };
    let unreadable = Unreadable::new(id, Why::Locked, "4 0 R doesn't read");
    let errors: Vec<(&str, String, String)> = vec![
        (
            "tree::WriteError",
            format!("{repeated:?}"),
            repeated.to_string(),
        ),
        (
            "dest::Error",
            format!("{:?}", dest::Error::Unreadable(unreadable.clone())),
            dest::Error::Unreadable(unreadable.clone()).to_string(),
        ),
        (
            "action::Error",
            format!("{:?}", action::Error::Unreadable(unreadable.clone())),
            action::Error::Unreadable(unreadable.clone()).to_string(),
        ),
        (
            "script::Error",
            format!("{:?}", script::Error::Unreadable(unreadable.clone())),
            script::Error::Unreadable(unreadable.clone()).to_string(),
        ),
        (
            "outlines::Error",
            format!("{:?}", outlines::Error::Unreadable(unreadable.clone())),
            outlines::Error::Unreadable(unreadable.clone()).to_string(),
        ),
        (
            "pages::Error",
            format!("{:?}", pages::Error::Unreadable(unreadable.clone())),
            pages::Error::Unreadable(unreadable.clone()).to_string(),
        ),
        (
            "Error",
            format!(
                "{:?}",
                crate::Error::from(dest::Error::Unreadable(unreadable.clone()))
            ),
            crate::Error::from(dest::Error::Unreadable(unreadable)).to_string(),
        ),
        (
            "Fault",
            format!(
                "{:?}",
                Fault::OutlineCount {
                    count: None,
                    expected: 3
                }
            ),
            Fault::OutlineCount {
                count: None,
                expected: 3,
            }
            .to_string(),
        ),
    ];
    for (what, debug, message) in errors {
        debugs.push((what, debug));
        messages.push((what, message));
    }
    // The tree's key, as a string's bytes print.
    let shown = format!(
        "RepeatedName {{ key: b\"{}\"...(2000 bytes) }}",
        "s".repeat(64)
    );
    assert_eq!(format!("{repeated:?}"), shown);
    for (what, shown) in &debugs {
        bounded(what, shown);
    }
    for (what, said) in &messages {
        bounded(what, said);
        one_line(said);
    }
}
