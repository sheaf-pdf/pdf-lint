//! What the crate's messages and `Debug`s print of a file: each fault's
//! and error's message one line for a person, quoting none of a file's
//! names, and each space's `Debug` bounded, its names never whole past 64
//! bytes. A profile's, a lookup's and a function's data are held by their
//! length (`eval::tests::debug_output_is_bounded_for_large_profiles_and_spaces`).

use std::collections::BTreeMap;

use pdf_objects::limits::Budget;
use pdf_objects::{Object, ObjectId, Unreadable, Why, chain, dict};

use crate::{Fault, LookupError, OutputIntent, Space, Spaces};

/// Panics unless `words` are one line for a person: no character Rust's `{:?}`
/// escapes, as a quote escapes the file's text, but `"`, `'` and `\`: no
/// control or format character (a line break, and a character that turns the
/// text's direction, among them), no line or paragraph separator and no space
/// but U+0020.
fn one_line(words: &str) {
    let stray = |c: char| !matches!(c, '"' | '\'' | '\\') && c.escape_debug().len() > 1;
    assert!(!words.contains(stray), "{words:?}");
}

/// A word a file might give: ESC and a terminal's sequence, CR, LF, `"`,
/// `\`, a right-to-left override, and past 40 bytes, with `é` across the
/// 40th.
const WORD: &str = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné and on";

/// Each fault's and error's message is one line and quotes none of a
/// file: an element's place, an object's number. So are those reading
/// spaces whose family, colorants and alternates are named [`WORD`] tells.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    assert_eq!(WORD.len(), 48);
    let id = ObjectId::new(4, 0);
    let faults = [
        Fault::NotASpace,
        Fault::UnknownFamily,
        Fault::Abbreviated,
        Fault::ExtraElements,
        Fault::Missing { element: 2 },
        Fault::WhitePoint,
        Fault::BlackPoint,
        Fault::Gamma,
        Fault::Matrix,
        Fault::LabRange,
        Fault::IccNotStream,
        Fault::IccComponents,
        Fault::IccAlternate,
        Fault::IccRange,
        Fault::BaseSpecial,
        Fault::Hival,
        Fault::LookupKind,
        Fault::LookupLength,
        Fault::ColorantName,
        Fault::AlternateSpecial,
        Fault::TintNotFunction,
        Fault::TintShape,
        Fault::NamesNotArray,
        Fault::NamesEmpty,
        Fault::ColorantRepeated,
        Fault::AllInDeviceN,
        Fault::NoneInNChannel,
        Fault::AttributesSubtype,
        Fault::ColorantNotSeparation,
        Fault::ColorantUndefined,
        Fault::ProcessSpace,
        Fault::ProcessComponents,
        Fault::UnderlyingPattern,
        Fault::NotADictionary,
        Fault::Chained,
        Fault::Loop,
        Fault::TooDeep,
        Fault::TooManyVisits,
        Fault::Damaged { id },
        Fault::NotAFunction,
        Fault::FunctionType,
        Fault::FunctionNotStream,
        Fault::FunctionStream,
        Fault::FunctionDomain,
        Fault::FunctionRange,
        Fault::SampleSize,
        Fault::BitsPerSample,
        Fault::SampleOrder,
        Fault::FunctionEncode,
        Fault::SampleDecode,
        Fault::SampleDataLength,
        Fault::TooManySamples,
        Fault::Exponent,
        Fault::ExponentialEndpoints,
        Fault::StitchFunctions,
        Fault::StitchBounds,
        Fault::PostScriptSyntax,
        Fault::TooManyOps,
        Fault::IccProfile,
        Fault::TooMuchKept,
    ];
    assert_eq!(faults.len(), 60);
    let mut said: Vec<String> = faults.iter().map(ToString::to_string).collect();
    let unreadable = Unreadable::new(id, Why::Locked, "4 0 R doesn't read");
    for error in [
        LookupError::Limit,
        LookupError::Locked,
        LookupError::Unreadable(unreadable),
    ] {
        said.push(chain(&error).to_string());
    }

    // Spaces named in such words: a family no space has, a separation and
    // a DeviceN space whose colorant and alternate are, a colorant named
    // twice, an Indexed space over one.
    let word = || Object::name(WORD);
    let tint = Object::from(
        dict! { "FunctionType" => 2, "Domain" => vec![Object::from(0), Object::from(1)], "N" => 1 },
    );
    let spaces = [
        word(),
        Object::from(vec![word()]),
        Object::from(vec![
            Object::name("Separation"),
            word(),
            word(),
            tint.clone(),
        ]),
        Object::from(vec![
            Object::name("DeviceN"),
            Object::from(vec![word(), word()]),
            word(),
            tint,
        ]),
        Object::from(vec![
            Object::name("Indexed"),
            word(),
            Object::from(1),
            Object::text(WORD),
        ]),
    ];
    let none: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let mut told = Vec::new();
    for space in &spaces {
        let _ = Space::read(&none, space, &mut Budget::default(), &mut told);
    }
    assert!(told.len() >= spaces.len(), "{told:?}");
    said.extend(told.iter().map(|(_, fault): &(_, Fault)| fault.to_string()));
    for words in &said {
        one_line(words);
        assert!(!words.contains("nnnn"), "{words}");
    }
}

/// A name as long as a file may give, past the 64 bytes a `Debug` shows,
/// its end marked.
fn long() -> String {
    format!("{}STRING_END", "s".repeat(1990))
}

/// The most a `Debug` or a message below may print: a space prints its
/// family and parts, its names bounded.
const MOST: usize = 2048;

/// That `shown`, what `what` prints, is under [`MOST`] bytes and holds no
/// long name's end; and holds something.
fn bounded(what: &str, shown: &str) {
    assert!(!shown.is_empty(), "{what} prints nothing");
    assert!(shown.len() < MOST, "{what}: {} bytes: {shown}", shown.len());
    assert!(
        !shown.contains("STRING_END"),
        "{what} prints a long name whole: {shown}"
    );
}

/// The `Debug` of a space read, a separation's and a DeviceN space's whose
/// colorants, process components and `/Colorants` keys are named in 2,000
/// bytes, of their colorants, of a `/Colorants` entry read, of a resources
/// dictionary's name, and of the faults reading them tells, is under 2 KiB
/// and holds no name whole; so is each fault's message, and the `Debug` of a
/// document's output intent, which holds none of its profile's 8 KiB.
#[test]
fn each_debug_and_message_is_bounded() {
    let long = long();
    let at = |tag: &str| format!("{tag}{long}");
    let name = |tag: &str| Object::name(at(tag));
    let tint = Object::from(
        dict! { "FunctionType" => 2, "Domain" => vec![Object::from(0), Object::from(1)], "N" => 1 },
    );
    let separation = Object::from(vec![
        Object::name("Separation"),
        name("S"),
        Object::name("DeviceGray"),
        tint.clone(),
    ]);
    let attributes = dict! {
        "Colorants" => dict! { at("D").as_str() => separation.clone() },
        "Process" => dict! {
            "ColorSpace" => Object::name("DeviceCMYK"),
            "Components" => vec![name("P"), name("Q")],
        },
    };
    let device_n = Object::from(vec![
        Object::name("DeviceN"),
        Object::from(vec![name("C"), name("M"), name("C")]),
        Object::name("DeviceCMYK"),
        tint,
        Object::from(attributes),
    ]);
    let spaces = [separation, device_n, Object::from(vec![name("F")])];
    let none: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let mut told = Vec::new();
    let mut entries = 0;
    for space in &spaces {
        let read = Space::read(&none, space, &mut Budget::default(), &mut told).unwrap();
        bounded("Space", &format!("{read:?}"));
        let Some(read) = read else { continue };
        bounded("Colorants", &format!("{:?}", read.colorants()));
        if let Space::DeviceN(device_n) = &read {
            let attributes = device_n.attributes.as_ref().unwrap();
            bounded("Process", &format!("{:?}", attributes.process));
            let separations = attributes
                .separations(&none, &mut Budget::default(), &mut told)
                .unwrap();
            entries += separations.len();
            for entry in &separations {
                bounded("ColorantSpace", &format!("{entry:?}"));
            }
        }
    }
    assert_eq!(entries, 1);
    assert!(!told.is_empty());
    for (_, fault) in &told {
        bounded("Fault", &format!("{fault:?}"));
        bounded("Fault's message", &fault.to_string());
    }
    let resources =
        Object::from(dict! { "ColorSpace" => dict! { at("N").as_str() => spaces[0].clone() } });
    let named = Spaces::read(&none, Some(&resources)).unwrap().unwrap();
    let named: Vec<_> = named.iter().collect();
    assert_eq!(named.len(), 1);
    bounded("Named", &format!("{:?}", named[0]));

    // A document's output intent: its profile by its stream and its length,
    // and a profile passed over as the reader says why.
    let profile = format!("{}STRING_END", "p".repeat(8182)).into_bytes();
    let stream = ObjectId::new(7, 0);
    let why = Unreadable::new(ObjectId::new(6, 0), Why::Damaged, "it doesn't decode");
    let intent = OutputIntent {
        profile: Some((stream, profile.into())),
        passed: vec![why],
    };
    let shown = format!("{intent:?}");
    bounded("OutputIntent", &shown);
    assert!(shown.contains("8192 bytes") && shown.contains("it doesn't decode"));
}
