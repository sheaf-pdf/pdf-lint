//! What the crate's messages print of a file: each fault's and error's
//! message one line for a person, a lower crate's fault in that crate's
//! words, what they quote escaped and cut. Each `Debug` is bounded, pixels
//! by their count and a font's name never whole
//! (`doc_tests::debug_gives_pixels_by_length_and_a_font_name_bounded`).

use std::collections::BTreeMap;

use pdf_content_streams::Concat;
use pdf_gfx::{PageGeom, Rect, Rotation};
use pdf_objects::fault::Place;
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Object, ObjectId, Unreadable, Why, WithStreams, chain, dict};

use crate::fuzz::one_line;
use crate::{Error, Fault, LimitKind, RenderCache, RenderOpts, render_content_with};

/// A word a file might give a message to quote: ESC and a terminal's
/// sequence, CR, LF, `"`, `\`, a right-to-left override, and past 40 bytes,
/// with `é` across the 40th.
const WORD: &str = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné and on";

/// [`WORD`] as a message quotes it: each of those escaped as `{:?}`
/// escapes them, then cut before the `é` that runs past 40 bytes, marked.
fn quoted() -> String {
    format!("\\u{{1b}}[2J\\r\\n\\\"\\\\\\u{{202e}}{}…", "n".repeat(28))
}

/// A lower crate's fault is said in its words after the crate's; a missing
/// resource's name, given [`WORD`], quoted escaped and cut, as rendering
/// content that draws an image of that name tells it; and every other
/// fault's and error's message is one line, saying no more than numbers and
/// the crate's own words.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    assert_eq!(WORD.len(), 48);
    let missing = pdf_gfx::Fault::MissingResource {
        category: "XObject",
        name: WORD.as_bytes().to_vec(),
    };
    let words = format!(
        "graphics fault: the resources' /XObject has no /{}",
        quoted()
    );
    assert_eq!(Fault::Gfx(missing).to_string(), words);
    assert_eq!(
        Fault::Annot(pdf_annots::Fault::InvalidRect).to_string(),
        format!("annotation fault: {}", pdf_annots::Fault::InvalidRect)
    );
    assert_eq!(
        Fault::Form(pdf_forms::Fault::MissingName).to_string(),
        format!("form fault: {}", pdf_forms::Fault::MissingName)
    );

    let objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let provider = WithStreams::new(&objects, |id, _| {
        Err(Unreadable::new(id, Why::Damaged, "none"))
    });
    // `WORD` written as a name: what would end it, and what isn't printable
    // ASCII, by its code.
    let name = format!(
        "/#1B#5B2J#0D#0A\"\\#E2#80#AE{}#C3#A9#20and#20on",
        "n".repeat(28)
    );
    let content = format!("{name} Do");
    let content = [content.as_bytes()];
    let concat = Concat::new(&content);
    let resources = Object::from(dict! { "XObject" => dict! {} });
    let geom = PageGeom::new(Rect::new(0.0, 0.0, 8.0, 8.0), None, Rotation::R0);
    let mut opts = RenderOpts::page_width(8);
    opts.rules = Rules::Iso;
    let mut told: Vec<(Place, Fault)> = Vec::new();
    render_content_with(
        provider,
        &concat,
        Some(&resources),
        &geom,
        &RenderCache::new(),
        None,
        &opts,
        &mut Budget::default(),
        &mut told,
    )
    .unwrap();
    let said: Vec<String> = told.iter().map(|(_, fault)| fault.to_string()).collect();
    assert!(said.contains(&words), "{said:?}");

    let mut said = said;
    let faults = [
        Fault::InvalidPattern,
        Fault::InvalidShading,
        Fault::UnsupportedShading { shading_type: 6 },
        Fault::InvalidSoftMask,
        Fault::LayerDepthExceeded,
        Fault::SkippedImage,
        Fault::OversizedImage {
            width: 70_000,
            height: 1,
        },
        Fault::SkippedStream,
        Fault::DenseDash,
        Fault::UnsupportedBlendMode,
        Fault::ApproximatedGroup,
        Fault::SubstitutedFont,
        Fault::Color(pdf_color::Fault::NotASpace),
        Fault::Image(pdf_images::Fault::ShortStream),
    ];
    said.extend(faults.iter().map(ToString::to_string));
    // Why a widget's skipped, a character of the file's that turns the
    // text's direction among it.
    #[cfg(feature = "text-layout")]
    said.push({
        use pdf_forms::appearance::Unmade;
        let character = pdf_gfx::UnencodableChar {
            at: 0,
            character: '\u{202e}',
        };
        Fault::SkippedWidget(Unmade::Unencodable(character)).to_string()
    });
    let id = ObjectId::new(4, 0);
    let errors = [
        Error::Unreadable(Unreadable::new(id, Why::Locked, "4 0 R doesn't read")),
        Error::InvalidViewport("a side of zero"),
        Error::BufferLength {
            actual: 3,
            expected: 4,
        },
        Error::Limit(LimitKind::Dimensions),
        Error::Limit(LimitKind::Pixels),
        Error::Limit(LimitKind::LayerDepth),
        Error::Cancelled,
        Error::RasterizerPanic,
    ];
    said.extend(errors.iter().map(|error| chain(error).to_string()));
    for words in &said {
        one_line(words);
    }
}
