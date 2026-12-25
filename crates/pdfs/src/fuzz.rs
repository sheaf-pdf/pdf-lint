//! What the fuzz target checks, which unit tests check too: the promises the
//! facade's reading and writing make, on any input. It's compiled only for
//! tests and under cargo-fuzz's `--cfg fuzzing`.

#[cfg(any(test, feature = "insecure-test-writer"))]
use std::convert::Infallible;

use std::ops::{ControlFlow, Range};

use pdf_crypt::Password;
use pdf_linearize::check::Verdict;
use pdf_objects::version::Version;
use pdf_objects::{Bounds, Dict, Object, ObjectId, Why};
use pdf_semantics::info::Info;
use pdf_semantics::xmp::Claims;
use pdf_structure::Encryption;
use pdf_structure::read::{ByteSource, Faults};
use pdf_structure::write::{self, Encryptor};

use pdf_content_streams::Reserved;
use pdf_semantics::pages::PdfBox;
use pdf_structure::XrefKind;

#[cfg(feature = "embed")]
use std::collections::BTreeMap;

#[cfg(feature = "embed")]
use pdf_content_streams::ContentWriter;
#[cfg(feature = "embed")]
use pdf_fonts::embed;
#[cfg(feature = "embed")]
use pdf_objects::{Resolve, Streams};
#[cfg(feature = "embed")]
use pdf_semantics::pages::Inheritable;

use crate::{Document, Error, Options, Pdf};

/// The password of what [`read`] writes under a new encryption.
const PASSWORD: &str = "fuzz";

/// What a reading of an input gave, by its parts, compared by value: the
/// same reading under other options, or the same document written in the
/// clear and unlocked, gives the same. An error is its words.
#[derive(Debug, Clone, PartialEq)]
struct Answers {
    version: Result<Option<Version>, String>,
    catalog: Result<(), String>,
    info: Result<Option<Info>, String>,
    claims: Result<Option<Claims>, String>,
    pages: Result<Vec<Result<Content, String>>, String>,
    verdict: Result<Verdict, String>,
    form: Result<Option<usize>, String>,
    #[cfg(feature = "signatures")]
    signatures: Result<Vec<(Option<usize>, bool)>, String>,
}

/// What a page's content gave: its bytes, how many streams, and how many
/// operations read before the first that didn't, if one didn't; the fonts its
/// resources name, each whether it read; and its text.
#[derive(Debug, Clone, PartialEq)]
struct Content {
    bytes: Vec<u8>,
    streams: usize,
    operations: usize,
    stopped: bool,
    fonts: Result<Vec<(Vec<u8>, bool)>, String>,
    text: Text,
    geom: pdf_gfx::PageGeom,
    gfx: Result<pdf_gfx::Summary, String>,
    encoded: Result<(usize, usize), String>,
    annots: Result<usize, String>,
}

/// A page's text: each string shown ([`Said`]); and how many things weren't
/// read.
#[derive(Debug, Clone, PartialEq)]
struct Text {
    strings: Vec<Said>,
    unread: usize,
}

/// A string shown: its bytes, where it's written, its text and whether a form
/// shows it.
type Said = (Vec<u8>, Range<usize>, Option<String>, bool);

/// What [`read`] reached of an input, for the tests to say each promise was
/// met with.
#[derive(Debug, Clone, Copy, Default)]
pub struct Reached {
    /// Pages read under the default options.
    pub pages: usize,
    /// Pages whose content was joined there.
    pub contents: usize,
    /// Pages of the input written under a new encryption whose content,
    /// read with no password, was refused as locked.
    pub locked: usize,
    /// Inputs written under a new encryption that were unlocked by its
    /// password and read as written in the clear.
    pub unlocked: usize,
    /// Strings shown by pages read under the default options.
    pub strings: usize,
    /// Inputs edited, a page added, and saved whole.
    pub edited: usize,
    /// Inputs edited whose form was given a `/FreeText`'s font, under the
    /// name its `/DA` gives.
    pub registered: usize,
    /// Signatures checked under the default options that cover the file or a
    /// revision of it, what they permit read there.
    pub covering: usize,
}

/// `error`'s words, each of its causes' among them, as an answer keeps it;
/// and what the error's finders promise held of it. What [`Error::budget`]
/// or [`Error::unreadable`] finds is said in those words; and an error whose
/// `Debug` shows an `Unreadable`, each `Debug` on the way to it the derive's
/// or written as the derive's there, has one found, so that an arm or a
/// cause the finder doesn't reach fails here where an input reaches it.
fn words(error: Error) -> String {
    let words = pdf_objects::chain(&error).to_string();
    if let Some(spent) = error.budget() {
        assert!(
            words.contains(&spent.to_string()),
            "a budget found that {words:?} doesn't say: {spent:?}"
        );
    }
    let unreadable = error.unreadable();
    if let Some(unreadable) = unreadable {
        assert!(
            words.contains(&unreadable.to_string()),
            "an object found that {words:?} doesn't say: {unreadable:?}"
        );
    }
    assert!(
        unreadable.is_some() || !format!("{error:?}").contains("Unreadable {"),
        "an object that doesn't read isn't found in {error:?}"
    );
    words
}

/// `pdf`'s signatures, each its field and whether it reads; and each held to
/// the file, whose answers, a promise of [`Pdf::check_signatures`]' at a time,
/// are of the same bytes, permit nothing where they prove nothing, and are
/// those of a signature checked alone, and of one asked what it permits alone,
/// where both are of the same bytes; and what its usage rights grant, which is
/// nothing where that isn't proven. What a check says isn't compared
/// between a file and one written of it, whose bytes are others.
#[cfg(feature = "signatures")]
fn signatures<S: ByteSource>(
    pdf: &Pdf<S>,
    reached: &mut Reached,
) -> Result<Vec<(Option<usize>, bool)>, String> {
    use pdf_signatures::{Integrity, Signature, Signatures};

    let row = |signature: &Signature<'_>| (signature.field(), signature.dict().is_some());
    let rows = |signatures: &Signatures<'_>| signatures.signed().iter().map(row).collect();
    let read = pdf.signatures().map_err(words);
    let listed: Result<Vec<_>, String> = read.as_ref().map(rows).map_err(Clone::clone);
    let mut faults = Vec::new();
    let with = pdf.signatures_with(&mut faults).map_err(words);
    assert_eq!(
        listed,
        with.as_ref().map(rows).map_err(Clone::clone),
        "signatures fault sink invariance"
    );
    let signatures = read?;
    let Ok(checks) = pdf.check_signatures(&signatures).map_err(words) else {
        return listed;
    };
    assert_eq!(checks.len(), signatures.signed().len());
    for check in &checks {
        if let Integrity::Intact(checked) | Integrity::Broken(checked) = &check.integrity {
            assert!(check.shape.same_bytes(checked), "{check:?}");
        }
        let covers = check.shape.covers().is_some();
        assert!(
            covers || check.permits.why_nothing.is_some(),
            "permitted by nothing covered: {check:?}"
        );
        reached.covering += usize::from(covers && check.permits.why_nothing.is_none());
    }
    if let Ok(permits) = pdf.signature_permits(&signatures).map_err(words) {
        assert_eq!(permits.len(), checks.len());
        for (alone, check) in permits.iter().zip(&checks) {
            assert!(
                alone.shape != check.shape || alone.permits == check.permits,
                "{alone:?}, {check:?}"
            );
        }
    }
    if let Ok(rights) = pdf.usage_rights(&signatures).map_err(words) {
        assert_eq!(rights.is_some(), signatures.usage_rights().is_some());
        assert!(rights.is_none_or(|of| of.why_none.is_none() || of.granted.is_empty()));
    }
    for (signature, check) in signatures.signed().iter().zip(&checks).take(2) {
        if let Ok(alone) = pdf.check_signature(signature).map_err(words) {
            assert_eq!(alone, **check, "checked alone");
        }
    }
    listed
}

/// `pdf`'s answers, each page's content held within its bounds'
/// `stream_bytes` and its operations walked to their end.
fn answers<S: ByteSource>(pdf: &Pdf<S>, reached: &mut Reached) -> Answers {
    let oa1 = pdf.open_action().map_err(words);
    let mut oa_faults = Vec::new();
    let oa2 = pdf.open_action_with(&mut oa_faults).map_err(words);
    assert_eq!(oa1, oa2, "open_action fault sink invariance");
    let pages = pdf.pages().map_err(words).map(|pages| {
        let dt1 = pages.dests().map(|d| d.named_len()).map_err(words);
        let mut dt_faults = Vec::new();
        let dt2 = pages
            .dests_with(&mut dt_faults)
            .map(|d| d.named_len())
            .map_err(words);
        assert_eq!(dt1, dt2, "dests fault sink invariance");
        let cap = pdf.reading().bounds().stream_bytes;
        let read = |page: crate::Page<'_, S>| {
            let text = page.text().map_err(words);
            let content = page.content().map_err(words);
            assert_eq!(
                text.as_ref().err(),
                content.as_ref().err(),
                "the text's errors are its content's"
            );
            let (content, text) = (content?, text?);
            assert!(content.bytes().len() <= cap, "past the content's cap");
            let mut operations = 0;
            let mut stopped = false;
            for operation in content.operations() {
                match operation {
                    Ok(_) => operations += 1,
                    Err(_) => {
                        stopped = true;
                        break;
                    }
                }
            }
            let fonts = page.fonts().map_err(words).map(|fonts| {
                let read = |font: crate::NamedFont| (font.name, font.font.is_ok());
                fonts.into_iter().map(read).collect()
            });
            let strings = text.strings.iter().map(|string| {
                let form = string.form.is_some();
                (string.bytes.clone(), string.at.clone(), string.text(), form)
            });
            let _ = text.text();
            let geom = page.geom();
            let gfx = page
                .interpret(pdf_gfx::Opts::default(), |_| ControlFlow::Continue(()))
                .map_err(words);
            let mut gfx_faults = Vec::new();
            let gfx_with = page
                .interpret_with(pdf_gfx::Opts::default(), &mut gfx_faults, |_| {
                    ControlFlow::Continue(())
                })
                .map_err(words);
            assert_eq!(gfx, gfx_with, "gfx fault sink invariance");
            let encoded = page
                .encode()
                .map(|enc| (enc.content.len(), enc.forms.len()))
                .map_err(words);
            let mut enc_faults = Vec::new();
            let encoded_with = page
                .encode_with(&mut enc_faults)
                .map(|enc| (enc.content.len(), enc.forms.len()))
                .map_err(words);
            assert_eq!(encoded, encoded_with, "encode fault sink invariance");
            let annots = page.annots().map(|a| a.len()).map_err(words);
            let mut annot_faults = Vec::new();
            let annots_with = page
                .annots_with(&mut annot_faults)
                .map(|a| a.len())
                .map_err(words);
            assert_eq!(annots, annots_with, "annots fault sink invariance");
            let each = page.annots_each(&mut ()).map_err(words);
            if annots.is_ok() {
                let read = each.map(|each| each.iter().filter(|annot| annot.is_ok()).count());
                assert_eq!(read, annots, "each annotation of a page that reads");
            }
            let _ = page.plan_flatten(pdf_annots::FlattenOpts::DEFAULT);
            let opts = pdf_annots::FlattenOpts::DEFAULT.with_redactions(true);
            let _ = page.plan_flatten(opts.with_artifact(true));
            #[cfg(feature = "images")]
            if let Ok(imgs) = page.images() {
                for img in imgs.into_iter().take(4) {
                    if let pdf_gfx::ImageOf::XObject(img_id) = img.of {
                        let d1 = page.decode_image(img_id).map_err(words);
                        let mut d_faults = Vec::new();
                        let d2 = page.decode_image_with(img_id, &mut d_faults).map_err(words);
                        assert_eq!(d1, d2, "decode_image fault sink invariance");
                        let _ = page.decode_image_raw(img_id);
                    }
                }
            }
            #[cfg(feature = "raster")]
            {
                let ropts = pdf_raster::RenderOpts::page_width(16);
                let r1 = page.render(&ropts).map_err(words);
                let mut r_faults = Vec::new();
                let r2 = page.render_with(&ropts, &mut r_faults).map_err(words);
                assert_eq!(r1, r2, "render fault sink invariance");

                for vp in [
                    pdf_raster::Viewport::Dpi {
                        dpi: 18.0,
                        rotation: pdf_gfx::Rotation::R90,
                    },
                    pdf_raster::Viewport::Tile {
                        page_width: 24,
                        page_height: 24,
                        x: 8,
                        y: 8,
                        w: 16,
                        h: 16,
                        rotation: pdf_gfx::Rotation::R0,
                    },
                    pdf_raster::Viewport::Custom {
                        width: 16,
                        height: 16,
                        page_to_device: geom.to_view(),
                    },
                ] {
                    let _ = page.render_pixmap(&pdf_raster::RenderOpts::with_viewport(vp));
                }
            }
            #[cfg(feature = "text-layout")]
            {
                let tp1 = page
                    .text_page(pdf_gfx::TextPageOpts::default())
                    .map(|tp| tp.text().to_owned())
                    .map_err(words);
                let mut tp_faults = Vec::new();
                let tp2 = page
                    .text_page_with(pdf_gfx::TextPageOpts::default(), &mut tp_faults)
                    .map(|tp| tp.text().to_owned())
                    .map_err(words);
                assert_eq!(tp1, tp2, "text_page fault sink invariance");
            }
            Ok(Content {
                bytes: content.bytes().to_vec(),
                streams: content.concat().stream_count(),
                operations,
                stopped,
                fonts,
                text: Text {
                    strings: strings.collect(),
                    unread: text.unread.len(),
                },
                geom,
                gfx,
                encoded,
                annots,
            })
        };
        let pages: Vec<Result<Content, String>> = pages.iter().map(read).collect();
        reached.pages += pages.len();
        reached.contents += pages.iter().filter(|page| page.is_ok()).count();
        let shown = pages.iter().flatten().map(|page| page.text.strings.len());
        reached.strings += shown.sum::<usize>();
        pages
    });
    let verdict = pdf.linearized().map_err(words);
    if let Ok(verdict) = verdict {
        assert!(
            !verdict.holds || verdict.linearized,
            "holds, not linearized"
        );
        assert!(
            !verdict.judged_whole || verdict.linearized,
            "judged, not linearized"
        );
    }
    let meta = pdf.metadata().map_err(words);
    let mut meta_faults = Vec::new();
    assert_eq!(meta, pdf.metadata_with(&mut meta_faults).map_err(words));
    let ol = pdf.outlines().map_err(words);
    let mut ol_faults = Vec::new();
    assert_eq!(ol, pdf.outlines_with(&mut ol_faults).map_err(words));
    let lbls = pdf.page_labels().map_err(words);
    let mut lbl_faults = Vec::new();
    assert_eq!(lbls, pdf.page_labels_with(&mut lbl_faults).map_err(words));
    let ef = pdf.embedded_files().map_err(words);
    let mut ef_faults = Vec::new();
    assert_eq!(ef, pdf.embedded_files_with(&mut ef_faults).map_err(words));
    let own = pdf.document_scripts().map_err(words);
    let mut own_faults = Vec::new();
    let again = pdf.document_scripts_with(&mut own_faults);
    assert_eq!(own, again.map_err(words));
    for own in own.iter().flatten().take(16) {
        let mut budget = pdf.bounds().budget();
        let text = own
            .script
            .text(pdf.reading(), pdf.rules(), &mut budget, &mut ());
        let _ = text.map_err(|error| words(error.into()));
    }
    let af = pdf.associated_files().map_err(words);
    let mut af_faults = Vec::new();
    assert_eq!(af, pdf.associated_files_with(&mut af_faults).map_err(words));
    let ocp = pdf.optional_content().map_err(words);
    let mut ocp_faults = Vec::new();
    assert_eq!(
        ocp,
        pdf.optional_content_with(&mut ocp_faults).map_err(words)
    );
    let vw = pdf.catalog_view().map_err(words);
    let mut vw_faults = Vec::new();
    assert_eq!(vw, pdf.catalog_view_with(&mut vw_faults).map_err(words));
    let listed = pdf.pages().map_or(0, |pages| pages.len());
    let fields = |form: Option<pdf_forms::Form<'_>>| {
        form.map(|form| {
            // Each place on a page the file has.
            assert!(form.placed().iter().all(|place| place.page < listed));
            form.fields().len()
        })
    };
    let form = pdf.form().map(fields).map_err(words);
    let mut form_faults = Vec::new();
    let form_with = pdf.form_with(&mut form_faults).map(fields).map_err(words);
    assert_eq!(form, form_with, "form fault sink invariance");
    Answers {
        version: pdf.version().map_err(words),
        catalog: pdf.catalog().map(|_| ()).map_err(words),
        info: pdf.info().map_err(words),
        claims: pdf.claims().map_err(words),
        pages,
        verdict,
        form,
        #[cfg(feature = "signatures")]
        signatures: signatures(pdf, reached),
    }
}

/// `data` read as a file by the facade, every answer `Ok` or an error,
/// never a panic: opened from memory, which always opens; its version,
/// catalog, document information dictionary, claims, page tree, each page's
/// content joined within its bounds and its operations walked, its fonts and
/// its text, which fails only as its content does, its linearization's
/// verdict, which holds and is judged whole only where it's linearized, its
/// own scripts and their text, and its form's fields, counted, each of its
/// widgets' places on a page it has; and with `signatures`, its signatures,
/// each held to its bytes and permitting nothing it doesn't prove. With faults kept, every answer the same
/// as with none looked for, which finds none; and under small bounds, the same
/// promises. Its file edited, a page added to its page tree's root and a
/// `/FreeText` to a page whose font the form's default resources are to hold,
/// and saved whole: the annotation added or refused, and where it's added, the
/// font in the form's fonts under the name its `/DA` gives, every other font
/// kept, wherever and however the file holds the form; written or refused, and
/// what's written opens.
///
/// Then, where it isn't encrypted, its document written whole in the clear
/// and under a new encryption by a password: read with no password, each
/// page's content refused as locked or read as the clear file's; unlocked by
/// the password's encodings, by one of them, it reads as the clear file
/// does. Built with the test writer (`insecure-test-writer`, which the fuzz
/// target turns on, and for the crate's tests), the new encryption's key and
/// salts are drawn from the input and every AES IV derived from its object
/// and data, so an input writes the same bytes each time; built without it,
/// as a crate that fuzzes itself builds this one under `--cfg fuzzing`,
/// they're the operating system's.
pub fn read(data: &[u8]) -> Reached {
    let mut reached = Reached::default();
    let pdf = Options::DEFAULT
        .from_bytes(data)
        .expect("bytes in memory open");
    let off = answers(&pdf, &mut reached);
    assert!(
        pdf.faults().is_empty(),
        "faults told where none are looked for"
    );
    let mut kept = Options::DEFAULT;
    kept.faults = Faults::Kept;
    let pdf_kept = kept.from_bytes(data).expect("bytes in memory open");
    assert_eq!(
        answers(&pdf_kept, &mut Reached::default()),
        off,
        "faults kept"
    );

    let mut capped = Options::DEFAULT;
    // A stream, a page's content joined and an XMP packet of 64 bytes at
    // most, a call's walk of four nodes, items or units of work, and four
    // KiB of memory a call, which a page's fonts and text, the reading's own
    // cache among the rest, meet.
    capped.bounds = Bounds::DEFAULT
        .with_stream_bytes(64)
        .with_work(4)
        .with_memory(1 << 12);
    let pdf_capped = capped.from_bytes(data).expect("bytes in memory open");
    answers(&pdf_capped, &mut Reached::default());
    #[cfg(feature = "raster")]
    {
        use std::sync::Arc;

        use pdf_raster::RenderOpts;
        use pdf_structure::read::Segments;

        use crate::RenderBackend;
        // Drawn within work for a few dozen operators, glyphs and segments, as
        // the caps gave a page's drawing, where the walks above keep their four,
        // and memory for a few small layers and pattern cells, where a cell
        // drawn at the rasterizer's 2,048 pixels a side would be 16 MiB.
        let mut drawing = capped;
        drawing.bounds = capped.bounds.with_work(64).with_memory(1 << 20);
        let backend = crate::RustBackend::new().with_options(drawing);
        let opts = RenderOpts::page_width(16);
        let whole = backend.open(Arc::new(data.to_vec()), &[]);
        let drawn = match &whole {
            Ok(doc) if doc.page_count() > 0 => Some(doc.render_page(0, &opts)),
            _ => None,
        };
        // The same bytes as a source in two parts, read by position: opened
        // or failed the same way, with the same pages, the first drawn the
        // same. What a cap stops may differ, as a read by position reads an
        // object at a time where bytes in memory are read where they are.
        let cut = data.len() / 2;
        let parts = Segments::new(vec![Arc::from(&data[..cut]), Arc::from(&data[cut..])]);
        let in_parts = backend.open(Arc::new(parts), &[]);
        let capped = |err: &crate::BackendError| err.refusal().is_none();
        match (&whole, &in_parts) {
            (Ok(whole), Ok(in_parts)) => {
                assert_eq!(whole.page_count(), in_parts.page_count(), "pages in parts");
                if let Some(Ok((pixmap, _))) = &drawn
                    && let Ok((again, _)) = in_parts.render_page(0, &opts)
                {
                    assert_eq!(*pixmap, again, "a source in parts drawn");
                }
            }
            (Err(whole), Err(in_parts)) => assert!(
                whole.refusal() == in_parts.refusal() || capped(whole) || capped(in_parts),
                "refused as {whole}, in parts as {in_parts}"
            ),
            (Err(err), Ok(_)) | (Ok(_), Err(err)) => {
                assert!(capped(err), "opened one way and refused the other: {err}");
            }
        }
    }
    edited(&pdf, &mut reached);

    if *pdf.encryption() == Encryption::None {
        encrypted(data, &pdf, &mut reached);
    }
    reached
}

/// The arm of [`read`] that edits `pdf`'s file, adds a page to it and a
/// `/FreeText` to its first page whose font, a Courier, is to be the form's
/// (`BuiltAnnot::da_font`) under the name `Helv`, and saves it whole, its
/// pages counted onto its page tree's: the annotation added or refused (as
/// where the page's `/Annots` or the form doesn't read for the caller's
/// reason), and where it's added, its font in the form's fonts under the
/// name its `/DA` gives, every other font kept, the form's fonts read as
/// they're written; written or refused, never a panic, and what's written
/// opens.
fn edited<S: ByteSource>(pdf: &Pdf<S>, reached: &mut Reached) {
    let Ok(mut doc) = pdf.edit() else {
        return;
    };
    doc.add_page(PdfBox::LETTER);
    let first = doc
        .page_ids()
        .ok()
        .and_then(|ids| ids.into_iter().flatten().next());
    if let Some(page) = first {
        let da = pdf_annots::DefaultAppearance::new("Helv", 12.0, None);
        let rect = pdf_gfx::Rect::new(72.0, 72.0, 272.0, 112.0);
        let style = pdf_annots::PaintStyle::default();
        let quadding = pdf_annots::Quadding::Left;
        let mut built = pdf_annots::BuiltAnnot::free_text(rect, "fuzz", &da, quadding, &style);
        // Courier, so a `Helv` the file holds already is told from it.
        built.da_font = Some(crate::standard_font(pdf_fonts::Std14::Courier));
        let before = form_fonts(doc.structure()).cloned().unwrap_or_default();
        if let Ok(annot) = doc.add_annot(page, built) {
            registered(doc.structure(), annot, &before);
            reached.registered += 1;
        }
    }
    if let Ok(file) = doc.to_bytes() {
        let saved = Options::DEFAULT.from_bytes(&file[..]);
        let saved = saved.expect("bytes in memory open");
        let _ = saved.pages();
        reached.edited += 1;
    }
}

/// The font dictionary of the default resources of the form `doc`'s catalog
/// holds (`/AcroForm /DR /Font`), each followed as pdf-forms' `register`
/// follows it, 32 references deep (pdf-objects' `HOPS`), none where it
/// doesn't read.
fn form_fonts(doc: &pdf_structure::Document) -> Option<&Dict> {
    fn entry<'d>(doc: &'d pdf_structure::Document, dict: &'d Dict, key: &[u8]) -> Option<&'d Dict> {
        let reached = pdf_objects::access::follow(doc, dict.get(key)?);
        reached.ok().flatten()?.object.as_dict()
    }
    let form = entry(doc, doc.catalog()?, b"AcroForm")?;
    entry(doc, entry(doc, form, b"DR")?, b"Font")
}

/// The annotation `annot` of `doc`, added with a Courier for its form, whose
/// fonts were `before`: its `/DA` names a font, which the form the catalog
/// holds has in its fonts under that name, a Courier, every entry of
/// `before` but a `null` kept as it was.
fn registered(doc: &pdf_structure::Document, annot: ObjectId, before: &Dict) {
    let dict = doc.get_dict(annot).expect("the annotation added");
    let da = dict.get(b"DA").and_then(Object::as_bytes).expect("a /DA");
    let da = pdf_annots::DefaultAppearance::parse(da, &mut pdf_objects::limits::Budget::default());
    let name = da
        .and_then(|da| da.font_name)
        .expect("a /DA that names a font");
    let fonts = form_fonts(doc).expect("the form's fonts");
    let font = fonts.get(&name).and_then(Object::as_reference);
    let font = doc.get_dict(font.expect("the font under the /DA's name"));
    let base = font
        .and_then(|font| font.get(b"BaseFont"))
        .and_then(Object::as_name);
    assert_eq!(base, Some(&b"Courier"[..]), "the font registered");
    for (key, value) in before.iter().filter(|(_, value)| !value.is_null()) {
        let kept = fonts.get(key).is_some_and(|now| now.eq_value(value));
        assert!(kept, "another font's entry kept");
    }
}

/// The arm of [`read`] that writes `pdf`'s document, `data`'s, in the clear
/// and under a new encryption, and reads both back.
fn encrypted(data: &[u8], pdf: &Pdf<&[u8]>, reached: &mut Reached) {
    let reading = pdf.reading();
    let Ok(doc) = reading.to_document() else {
        return;
    };
    let Ok(password) = Password(PASSWORD).prepared() else {
        return;
    };
    let protection = pdf_crypt::Protection::new(&password);
    #[cfg(any(test, feature = "insecure-test-writer"))]
    let encryptor = Encryptor::create_with(&protection, &mut Drawn::over(data))
        .map(|encryptor| encryptor.with_test_ivs(pdf_crypt::Ivs::derived));
    #[cfg(not(any(test, feature = "insecure-test-writer")))]
    let encryptor = {
        let _ = data;
        Encryptor::create(&protection)
    };
    let Ok(encryptor) = encryptor else {
        return;
    };
    let mut options = write::Options::DEFAULT;
    options.threads = 1;
    let (mut clear, mut locked) = (Vec::new(), Vec::new());
    let from: &dyn write::ReadFrom = reading;
    if write::document(&mut clear, &doc, None, Some(from), &options).is_err()
        || write::document(&mut locked, &doc, Some(&encryptor), Some(from), &options).is_err()
    {
        return;
    }
    let clear = Options::DEFAULT
        .from_bytes(&clear[..])
        .expect("bytes in memory open");
    let wanted = answers(&clear, &mut Reached::default());
    let locked = Options::DEFAULT
        .from_bytes(&locked[..])
        .expect("bytes in memory open");
    assert_eq!(*locked.encryption(), Encryption::Locked);
    if let (Ok(wanted_pages), Ok(pages)) = (&wanted.pages, locked.pages()) {
        assert_eq!(pages.len(), wanted_pages.len(), "the locked file's pages");
        for (page, clear) in pages.iter().zip(wanted_pages) {
            match page.content() {
                Ok(content) => {
                    let clear = clear.as_ref().expect("read locked, not in the clear");
                    assert_eq!(
                        content.bytes(),
                        clear.bytes,
                        "read locked, not as in the clear"
                    );
                }
                Err(Error::Content(pdf_content_streams::Pushed::Decode(unreadable)))
                    if unreadable.why == Why::Locked =>
                {
                    reached.locked += 1;
                }
                Err(error) => {
                    let clear = clear
                        .as_ref()
                        .expect_err("refused locked, read in the clear");
                    assert_eq!(&words(error), clear, "refused otherwise locked");
                }
            }
        }
    }
    let encodings = Password(PASSWORD).encodings();
    let unlocked = match locked.unlock(&encodings) {
        Ok(unlocked) => unlocked,
        Err((_, refused)) => panic!("its own password refused: {refused}"),
    };
    let Encryption::Opened { by, .. } = unlocked.encryption() else {
        panic!("unlocked, not opened");
    };
    assert!(
        by.is_some_and(|(index, _)| index < encodings.len()),
        "by {by:?}"
    );
    let got = answers(&unlocked, &mut Reached::default());
    assert_eq!(got, wanted, "unlocked, not as in the clear");
    reached.unlocked += 1;
}

/// How many of an input's pages [`write`] writes a document of.
const WRITTEN: usize = 3;

/// How many characters of a page's text [`write`] draws in the font it
/// embeds, at most.
#[cfg(feature = "embed")]
const DRAWN: usize = 64;

/// How long a program [`write`] embeds is, at most, decoded.
#[cfg(feature = "embed")]
const PROGRAM: usize = 1 << 20;

/// What [`write`] wrote of an input, for the tests to say each kind was met.
#[derive(Debug, Clone, Copy, Default)]
pub struct Wrote {
    /// Pages written, of the input's.
    pub pages: usize,
    /// Files written of them and read back, of each kind.
    pub files: usize,
    /// Of those, written under a new encryption and unlocked by its
    /// password.
    pub unlocked: usize,
    /// Documents of no page, refused.
    pub refused: usize,
    /// Inputs whose own program a font was embedded from.
    pub fonts: usize,
    /// Pages that drew text in it, read back as drawn.
    pub embedded: usize,
}

/// A page read back: its box and its text, by its strings' text and how many
/// things weren't read.
type Back = (PdfBox, Result<(String, usize), String>);

/// A page [`write`] wrote: its content, and what it drew first in the font
/// embedded from the input's program, its codes and their text, where it
/// drew any.
#[derive(Debug)]
struct Written {
    content: Vec<u8>,
    embedded: Option<(Vec<u8>, String)>,
}

/// `data` read as a file by the facade, and a new document written of its
/// first pages, each of its box, a box not finite Letter's, and its content
/// written again by [`ContentWriter::operation`], each of its operations as it
/// reads; saved in each kind, whole as by default, with a table and nothing
/// packed, linearized, and under a new encryption by a password, and each
/// read back: its pages those written, each its content as written, and its
/// box and text the same in every kind; the linearized one holding, judged
/// whole; the encrypted one locked with no password, and unlocked by the
/// password as in the clear. A document of no page is refused, nothing
/// written. The new encryption is as [`read`]'s.
///
/// With `embed`, the first TrueType program its first pages' fonts embed
/// (`/FontFile2`, a simple font's or a Type 0 font's CIDFont's), decoded, is
/// embedded in the new document, whatever its licence says, and each page's
/// text, as much as it draws with glyphs of their own, drawn in it first on
/// the page by its codes: the font written at every save, as any program a
/// font is embedded from is cut, the document saved whole twice the same
/// bytes, and in each kind the first string each page shows its codes, read
/// back as the text drawn. A document of no page with a font embedded is
/// refused for its pages alone.
pub fn write(data: &[u8]) -> Wrote {
    let mut wrote = Wrote::default();
    let pdf = Options::DEFAULT
        .from_bytes(data)
        .expect("bytes in memory open");
    let mut doc = Document::new();
    let mut written = Vec::new();
    #[cfg(feature = "embed")]
    let mut font = Embedded::of(&pdf, &mut doc);
    #[cfg(feature = "embed")]
    {
        wrote.fonts = usize::from(font.is_some());
    }
    if let Ok(pages) = pdf.pages() {
        for page in pages.iter().take(WRITTEN) {
            let Ok(content) = page.content() else {
                continue;
            };
            let media_box = page.attributes().media_box().value;
            let finite = media_box.0.iter().all(|x| x.is_finite());
            let media_box = if finite { media_box } else { PdfBox::LETTER };
            let writer = doc.add_page(media_box);
            #[cfg(feature = "embed")]
            let embedded = font.as_mut().and_then(|font| font.draw(writer, page));
            #[cfg(not(feature = "embed"))]
            let embedded = None;
            for operation in content.operations() {
                let Ok(operation) = operation else {
                    break;
                };
                let operands = operation.operands().map(|operand| operand.bytes());
                match operation.inline_image() {
                    Some(image) => writer.operation(operands, &content.bytes()[image.at()]),
                    None => writer.operation(operands, operation.name()),
                }
            }
            let content = writer.named(&Reserved::default()).0;
            written.push(Written { content, embedded });
        }
    }
    wrote.pages = written.len();
    let mut out = b"before".to_vec();
    if written.is_empty() {
        let refused = doc.save_to(&mut out);
        assert!(
            matches!(
                refused,
                Err(Error::Semantics(pdf_semantics::Error::PagesWrite(_)))
            ),
            "{refused:?}"
        );
        assert_eq!(out, b"before", "nothing written");
        wrote.refused += 1;
        return wrote;
    }
    let whole = match doc.save_to(&mut out) {
        Ok(_) => out.split_off(b"before".len()),
        Err(error) => panic!("a document of pages is written: {error}"),
    };
    #[cfg(feature = "embed")]
    if font.is_some() {
        let again = doc.to_bytes().expect("a document written is written again");
        assert!(again == whole, "saved again otherwise");
    }
    let mut options = doc.save_options();
    options.kind = XrefKind::Table;
    options.pack = None;
    options.deflate = write::Deflate::DEFAULT;
    let mut table = Vec::new();
    doc.save_with_to(&mut table, &options)
        .expect("a document of pages is written with a table");
    let mut linearized = Vec::new();
    let options = doc.linearize_options();
    doc.save_linearized_to(&mut linearized, &options)
        .expect("a document of pages is linearized");
    let wanted = back(&whole, &written);
    for file in [&table, &linearized] {
        assert_eq!(back(file, &written), wanted, "read back otherwise");
    }
    wrote.embedded = written
        .iter()
        .filter(|page| page.embedded.is_some())
        .count();
    let verdict = Options::DEFAULT
        .from_bytes(&linearized[..])
        .unwrap()
        .linearized();
    let verdict = verdict.expect("bytes in memory give the check its bytes");
    assert!(verdict.holds && verdict.judged_whole, "{verdict:?}");
    wrote.files += 3;

    let Ok(password) = Password(PASSWORD).prepared() else {
        return wrote;
    };
    let protection = pdf_crypt::Protection::new(&password);
    #[cfg(any(test, feature = "insecure-test-writer"))]
    let encryptor = Encryptor::create_with(&protection, &mut Drawn::over(data))
        .map(|encryptor| encryptor.with_test_ivs(pdf_crypt::Ivs::derived));
    #[cfg(not(any(test, feature = "insecure-test-writer")))]
    let encryptor = Encryptor::create(&protection);
    let Ok(encryptor) = encryptor else {
        return wrote;
    };
    doc.encrypted_by(encryptor);
    let encrypted = doc.to_bytes().expect("a document of pages is encrypted");
    let locked = Options::DEFAULT.from_bytes(&encrypted[..]).unwrap();
    assert_eq!(*locked.encryption(), Encryption::Locked);
    let Ok(unlocked) = locked.unlock(&Password(PASSWORD).encodings()) else {
        panic!("its own password refused");
    };
    assert_eq!(read_back(&unlocked, &written), wanted, "unlocked otherwise");
    wrote.files += 1;
    wrote.unlocked += 1;
    wrote
}

/// `file`'s pages read back, held to have the content `written` is.
fn back(file: &[u8], written: &[Written]) -> Vec<Back> {
    let pdf = Options::DEFAULT
        .from_bytes(file)
        .expect("bytes in memory open");
    read_back(&pdf, written)
}

/// `pdf`'s pages read back, held to be as many as `written` and each its
/// content; a page that drew text in an embedded font first, its first
/// string those codes, read as the text drawn.
fn read_back<S: ByteSource>(pdf: &Pdf<S>, written: &[Written]) -> Vec<Back> {
    let pages = pdf.pages().expect("a page tree written reads");
    assert_eq!(pages.len(), written.len(), "the pages written");
    let read = |(page, written): (crate::Page<'_, S>, &Written)| {
        let content = page.content().expect("content written reads");
        assert_eq!(content.bytes(), &written.content[..], "the content written");
        let text = page
            .text()
            .map_err(|error| pdf_objects::chain(&error).to_string());
        if let Some((codes, drawn)) = &written.embedded {
            let shown = text.as_ref().expect("text drawn reads");
            let first = shown.strings.first().expect("the text drawn is shown");
            assert_eq!(&first.bytes, codes, "the codes drawn first");
            assert_eq!(
                first.text().as_ref(),
                Some(drawn),
                "read otherwise than drawn"
            );
        }
        let text = text.map(|text| (text.text(), text.unread.len()));
        (page.attributes().media_box().value, text)
    };
    pages.iter().zip(written).map(read).collect()
}

/// The font [`write`] draws an input's text in: the input's program
/// embedded in the document written, and the character each glyph drawn
/// draws, so that no other is drawn with it, as text is kept a glyph.
#[cfg(feature = "embed")]
struct Embedded {
    font: crate::EmbeddedFont,
    drawn: BTreeMap<u16, char>,
}

#[cfg(feature = "embed")]
impl Embedded {
    /// The program `pdf`'s first pages' fonts embed first, embedded in `doc`
    /// whatever its licence says; none where there's none, or it isn't one
    /// a font is embedded from.
    fn of<S: ByteSource>(pdf: &Pdf<S>, doc: &mut Document<'_>) -> Option<Embedded> {
        let program = program(pdf)?;
        let mut options = embed::Options::default();
        options.licensed = true;
        let font = doc.embed_font_with(program, 0, &options).ok()?;
        Some(Embedded {
            font,
            drawn: BTreeMap::new(),
        })
    }

    /// `page`'s text, its first [`DRAWN`] characters, as much as the program
    /// draws with glyphs no other character drew, drawn in the font on
    /// `writer`, which has nothing yet: the codes drawn and their text, none
    /// where nothing is. U+FFFF alone is left out, as it reads as no text.
    fn draw<S: ByteSource>(
        &mut self,
        writer: &mut ContentWriter,
        page: crate::Page<'_, S>,
    ) -> Option<(Vec<u8>, String)> {
        let text = page.text().ok()?.text();
        let program = self.font.program();
        let mut kept = String::new();
        for c in text.chars().take(DRAWN).filter(|&c| c != '\u{FFFF}') {
            let Some(glyph) = program.glyph(c) else {
                continue;
            };
            if *self.drawn.entry(glyph).or_insert(c) == c {
                kept.push(c);
            }
        }
        if kept.is_empty() {
            return None;
        }
        let codes = self.font.codes(&kept).expect("characters it maps drawn");
        writer.begin_text();
        writer.font(self.font.res(), 12.0);
        writer.show(&codes);
        writer.end_text();
        Some((codes, kept))
    }
}

/// The program the first of `pdf`'s first pages' fonts that embeds a
/// TrueType one (`/FontFile2`) embeds, decoded within [`PROGRAM`] bytes: a
/// simple font's descriptor's, or a Type 0 font's CIDFont's.
#[cfg(feature = "embed")]
fn program<S: ByteSource>(pdf: &Pdf<S>) -> Option<Vec<u8>> {
    let reading = pdf.reading();
    let pages = pdf.pages().ok()?;
    for page in pages.iter().take(WRITTEN) {
        let resources = page.attributes().attribute(Inheritable::Resources);
        let resources = resources.and_then(|resources| dict(reading, resources.written));
        let Some(fonts) = resources.and_then(|r| dict(reading, r.get(b"Font")?)) else {
            continue;
        };
        for (_, font) in fonts.iter() {
            let Some(mut font) = dict(reading, font) else {
                continue;
            };
            let descendants = font.get(b"DescendantFonts");
            let descendants = descendants.and_then(|d| followed(reading, d)?.as_array());
            if let Some(descendants) = descendants {
                match descendants.first().and_then(|cid| dict(reading, cid)) {
                    Some(cid) => font = cid,
                    None => continue,
                }
            }
            let descriptor = font.get(b"FontDescriptor");
            let descriptor = descriptor.and_then(|d| dict(reading, d));
            let file = descriptor.and_then(|d| d.get(b"FontFile2")?.as_reference());
            if let Some(file) = file
                && let Ok(program) = Streams::decoded(&reading, file, PROGRAM)
            {
                return Some(program.into_owned());
            }
        }
    }
    None
}

/// What `value` is, a reference followed through `objects` twice at most,
/// as PDFium reaches a font's dictionaries: none where one doesn't read,
/// whatever the reason, as [`program`] looks for the program a font of the
/// file embeds, and one it can't reach is none it compares.
#[cfg(feature = "embed")]
fn followed<'o>(objects: impl Resolve<'o>, value: &'o Object) -> Option<&'o Object> {
    let mut value = value;
    for _ in 0..2 {
        let Some(id) = value.as_reference() else {
            break;
        };
        value = objects.resolve(id).ok().flatten()?;
    }
    Some(value)
}

/// The dictionary `value` is, or names ([`followed`]).
#[cfg(feature = "embed")]
fn dict<'o>(objects: impl Resolve<'o>, value: &'o Object) -> Option<&'o Dict> {
    followed(objects, value)?.as_dict()
}

/// A random number generator for [`read`]'s new encryption alone: the
/// input's bytes, then a counter's. It's no cryptographic generator, but
/// says it is (`TryCryptoRng`) so that pdf-crypt's test writer takes it,
/// through `Encryptor::create_with`, which only a fuzz body and the tests may
/// do: it's compiled for nothing else, and only with the test writer.
#[cfg(any(test, feature = "insecure-test-writer"))]
struct Drawn<'a> {
    data: &'a [u8],
    counter: u8,
}

#[cfg(any(test, feature = "insecure-test-writer"))]
impl Drawn<'_> {
    /// `data`'s bytes, then a counter's.
    fn over(data: &[u8]) -> Drawn<'_> {
        Drawn { data, counter: 0 }
    }
}

#[cfg(any(test, feature = "insecure-test-writer"))]
impl pdf_crypt::rand_core::TryRng for Drawn<'_> {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        let mut bytes = [0; 4];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        let mut bytes = [0; 8];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        for byte in dst {
            *byte = match self.data.split_first() {
                Some((&first, rest)) => {
                    self.data = rest;
                    first
                }
                None => {
                    self.counter = self.counter.wrapping_add(1);
                    self.counter
                }
            };
        }
        Ok(())
    }
}

#[cfg(any(test, feature = "insecure-test-writer"))]
impl pdf_crypt::rand_core::TryCryptoRng for Drawn<'_> {}

#[cfg(test)]
mod tests {
    use pdf_linearize::family;
    use pdf_objects::dict;
    use pdf_objects::object::{Object, Stream, Value};
    use pdf_semantics::xmp;
    use pdf_structure::{Document, XrefKind};

    use super::*;

    fn r(n: u32) -> Object {
        Object::reference(n)
    }

    fn stream(data: &str) -> Object {
        Object::new(Value::Stream(Box::new(Stream::new(
            dict! {},
            data.as_bytes().to_vec(),
        ))))
    }

    /// One page drawing stream 4.
    fn one_page() -> Document {
        let mut doc = Document::new(Version::new(1, 7), dict! { "Root" => r(1) });
        doc.insert(
            1,
            dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) },
        );
        let media = vec![Object::from(0), 0.into(), 612.into(), 792.into()];
        let root = dict! {
            "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1, "MediaBox" => media,
        };
        doc.insert(2, root);
        let page = dict! {
            "Type" => Object::name("Page"), "Parent" => r(2), "Contents" => r(4), "Resources" => dict! {},
        };
        doc.insert(3, page);
        doc.insert(4, stream("0 0 m 9 9 l S"));
        doc
    }

    /// One page, as [`one_page`], and a form whose default resources and
    /// their fonts are each held by reference, its `Helv` a Helvetica and
    /// its `Helv1` null.
    fn with_a_form() -> Document {
        let mut doc = one_page();
        doc.catalog_mut().unwrap().set("AcroForm", r(5));
        doc.insert(5, dict! { "Fields" => Vec::<Object>::new(), "DR" => r(6) });
        doc.insert(6, dict! { "Font" => r(7) });
        doc.insert(7, dict! { "Helv" => r(8), "Helv1" => Object::null() });
        doc.insert(8, pdf_fonts::Std14::Helvetica.dict());
        doc
    }

    /// One page of two widgets, a text field's and a nameless one whose
    /// parent nothing else names, in a file with no form.
    fn with_widgets() -> Document {
        let mut doc = one_page();
        let rect = || [9, 9, 99, 30].map(Object::from).to_vec();
        let mut page = doc.get_dict(ObjectId::new(3, 0)).unwrap().clone();
        page.set("Annots", vec![r(5), r(6)]);
        doc.insert(3, page);
        let widget = dict! { "Subtype" => Object::name("Widget"), "Rect" => rect() };
        let mut named = widget.clone();
        named.set("FT", Object::name("Tx"));
        named.set("T", Object::text("a"));
        named.set("V", Object::text("Hi"));
        doc.insert(5, named);
        let mut nameless = widget;
        nameless.set("Parent", r(7));
        doc.insert(6, nameless);
        doc.insert(
            7,
            dict! { "T" => Object::text("b"), "FT" => Object::name("Btn") },
        );
        doc
    }

    /// Three pages under a root that gives them a color space: one drawing an
    /// inline image in it, one whose `/Contents` holds a stream, a reference
    /// to nothing and a dictionary, one with none; a title and two dates, one
    /// that doesn't read; a `/Version` past the header's; a packet of claims.
    fn three_pages() -> Document {
        let mut doc = Document::new(Version::new(1, 7), dict! { "Root" => r(1), "Info" => r(9) });
        let mut claims = xmp::Claims::default();
        claims.pdfa_part = Some("2".into());
        claims.pdfa_conformance = Some("B".into());
        let packet = xmp::write(&claims).unwrap();
        let metadata = Stream::new(
            dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") },
            packet.into_bytes(),
        );
        let catalog = dict! {
            "Type" => Object::name("Catalog"),
            "Pages" => r(2),
            "Version" => Object::name("2.0"),
            "Metadata" => r(10),
        };
        doc.insert(1, catalog);
        let resources = dict! {
            "ColorSpace" => dict! { "CS0" => Object::name("DeviceCMYK") },
            "Font" => dict! { "F1" => r(11) },
            "XObject" => dict! { "X" => r(13) },
        };
        let root = dict! {
            "Type" => Object::name("Pages"), "Kids" => vec![r(3), r(4), r(5)], "Count" => 3,
            "Resources" => resources,
        };
        doc.insert(2, root);
        let page = |contents: Option<Object>| {
            let mut page = dict! { "Type" => Object::name("Page"), "Parent" => r(2) };
            if let Some(contents) = contents {
                page.set("Contents", contents);
            }
            page
        };
        doc.insert(3, page(Some(r(6))));
        let elements = vec![r(7), r(99), Object::from(dict! { "A" => 1 })];
        doc.insert(4, page(Some(Object::from(elements))));
        doc.insert(5, page(None));
        doc.insert(6, stream("q BI /W 1 /H 1 /BPC 8 /CS /CS0 ID abcd EI Q"));
        doc.insert(7, stream("BT (text) Tj /F1 9 Tf (Text) Tj ET /X Do"));
        let font = dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name("Type1"),
            "BaseFont" => Object::name("Helvetica"),
            "Encoding" => Object::name("WinAnsiEncoding"),
            "ToUnicode" => r(12),
        };
        doc.insert(11, font);
        doc.insert(
            12,
            stream("1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <54> <0074> endbfchar"),
        );
        let form = Stream::new(
            dict! { "Subtype" => Object::name("Form") },
            b"(Form) Tj".to_vec(),
        );
        doc.insert(13, Object::new(Value::Stream(Box::new(form))));
        let info = dict! {
            "Title" => Object::text("A title"),
            "CreationDate" => Object::text("D:20261112093000Z"),
            "ModDate" => Object::text("last Tuesday"),
        };
        doc.insert(9, info);
        doc.insert(10, Object::new(Value::Stream(Box::new(metadata))));
        doc
    }

    /// What the font seeds show: a text in each script the sample program
    /// of pdf-fixtures draws, each character on a glyph of its own.
    #[cfg(feature = "embed")]
    const SCRIPTS: &str = "Ag H\u{C4}\u{1DE} \u{4E2D}\u{6587}\u{4E16}\u{754C} \u{5E9}\u{5DC}\u{5D5}\u{5DD} \u{633}\u{644}\u{627}\u{645} \u{1D11E}";

    /// A page that shows [`SCRIPTS`] in a Type 0 font over the sample program
    /// as it is, its `cmap` kept, where a font written for a file has none:
    /// a program [`write`] draws the text it reads in.
    #[cfg(feature = "embed")]
    fn embedded_whole() -> Document {
        use pdf_fonts::embed::{self, Glyphs, Program};

        let bytes = pdf_fixtures::font::sample(1000).build();
        let program = Program::open(bytes.clone(), 0).unwrap();
        let mut glyphs = Glyphs::new();
        let codes = glyphs.add(&program, SCRIPTS).unwrap();
        let mut options = embed::Options::default();
        options.whole = true;
        let mut objects = embed::write(&program, &glyphs, &options).unwrap();
        let length = bytes.len() as i64;
        let file = Stream::new(dict! { "Length1" => length }, bytes);
        objects[3] = Object::new(Value::Stream(Box::new(file)));
        let mut doc = one_page();
        let page = doc.get_dict_mut(pdf_objects::ObjectId::new(3, 0)).unwrap();
        page.set("Resources", dict! { "Font" => dict! { "F1" => r(10) } });
        let hex: String = codes.iter().map(|byte| format!("{byte:02X}")).collect();
        doc.insert(4, stream(&format!("BT /F1 12 Tf 72 700 Td <{hex}> Tj ET")));
        for (i, mut object) in (10..).zip(objects) {
            object.renumber(|to| Some(pdf_objects::ObjectId::new(10 + to.number, 0)));
            doc.insert(i, object);
        }
        doc
    }

    /// [`embedded_whole`] with its page's content one that doesn't read, its
    /// filters past the 25 a stream is read through: a document of no page,
    /// a font embedded in it, which [`write`] refuses for its pages.
    #[cfg(feature = "embed")]
    fn embedded_unread() -> Document {
        let mut doc = embedded_whole();
        let filters = vec![Object::name("ASCIIHexDecode"); 26];
        let content = Stream::new(dict! { "Filter" => filters }, b"<>".to_vec());
        doc.insert(4, Object::new(Value::Stream(Box::new(content))));
        doc
    }

    /// A file the facade writes, its page showing [`SCRIPTS`] in the sample
    /// program embedded: cut to the glyphs drawn, with no `cmap`, so
    /// [`write`] embeds it and draws nothing in it.
    #[cfg(feature = "embed")]
    fn embedded_subset() -> Vec<u8> {
        let mut doc = crate::Document::new();
        let font = doc.embed_font(pdf_fixtures::font::sample(1000).build());
        let font = font.unwrap();
        let page = doc.add_page(PdfBox::LETTER);
        page.begin_text();
        page.font(font.res(), 12.0);
        page.text_move(72.0, 700.0);
        page.show(&font.codes(SCRIPTS).unwrap());
        page.end_text();
        doc.to_bytes().unwrap()
    }

    /// `doc` written whole in `kind`, packed where asked, under `encryptor`.
    fn written(
        doc: &Document,
        kind: XrefKind,
        pack: bool,
        encryptor: Option<&Encryptor>,
    ) -> Vec<u8> {
        let mut options = write::Options::DEFAULT;
        options.kind = kind;
        options.pack = pack.then_some(write::Pack::DEFAULT);
        options.threads = 1;
        let mut out = Vec::new();
        write::document(&mut out, doc, encryptor, None, &options).unwrap();
        out
    }

    /// Files of what the facade reads apart: a page, pages with their
    /// `/Contents` of each shape, what a file says and claims, packed in
    /// object streams, linearized, and encrypted; with `embed`, a page
    /// drawn in a font over a TrueType program as it is, and one the facade
    /// wrote, drawn in a program it embedded, and a page drawn in one whose
    /// content doesn't read; then, a page and a form whose fonts are held by
    /// reference; and with `signatures`, a signed file and one updated since.
    fn seeds() -> Vec<Vec<u8>> {
        let one = written(&one_page(), XrefKind::Table, false, None);
        let three = written(&three_pages(), XrefKind::Table, false, None);
        let packed = written(&three_pages(), XrefKind::Stream, true, None);
        let linearized = family::linearize_bytes(&three, &family::Options::DEFAULT).unwrap();
        let password = Password(PASSWORD).prepared().unwrap();
        let protection = pdf_crypt::Protection::new(&password);
        let encryptor = Encryptor::create_with(&protection, &mut Drawn::over(b"a seed"))
            .unwrap()
            .with_test_ivs(pdf_crypt::Ivs::derived);
        let encrypted = written(&three_pages(), XrefKind::Table, false, Some(&encryptor));
        let seeds = vec![one, three, packed, linearized, encrypted];
        #[cfg(feature = "embed")]
        let whole = written(&embedded_whole(), XrefKind::Table, false, None);
        #[cfg(feature = "embed")]
        let unread = written(&embedded_unread(), XrefKind::Table, false, None);
        #[cfg(feature = "embed")]
        let seeds = [seeds, vec![whole, embedded_subset(), unread]].concat();
        // Last, so each seed before keeps its place.
        let form = written(&with_a_form(), XrefKind::Table, false, None);
        let widgets = written(&with_widgets(), XrefKind::Table, false, None);
        let seeds = [seeds, vec![form, widgets]].concat();
        #[cfg(feature = "signatures")]
        let seeds = [seeds, signed()].concat();
        seeds
    }

    /// A file certified by a signature over all of it, and the same with an
    /// update after it.
    #[cfg(feature = "signatures")]
    fn signed() -> Vec<Vec<u8>> {
        use pdf_fixtures::fixture::Body;
        use pdf_fixtures::signed::{Slot, detached_cms, signed, updated};
        use sha2::Digest as _;

        let mut doc = one_page();
        doc.catalog_mut().unwrap().set("AcroForm", r(5));
        let doc_mdp = dict! {
            "TransformMethod" => Object::name("DocMDP"),
            "TransformParams" => dict! { "P" => 2 },
        };
        let more = [
            (5, dict! { "Fields" => vec![r(6)], "SigFlags" => 3 }),
            (
                6,
                dict! { "FT" => Object::name("Sig"), "T" => Object::text("a"), "V" => r(7) },
            ),
            (
                7,
                dict! { "Type" => Object::name("Sig"), "Reference" => vec![Object::from(doc_mdp)] },
            ),
        ];
        let old = [1, 2, 3].map(|n| (n, doc.get_dict(ObjectId::new(n, 0)).unwrap().clone()));
        let mut objects: Vec<(u32, Body)> = (old.into_iter().chain(more))
            .map(|(n, dict)| (n, dict.into()))
            .collect();
        objects.insert(3, (4, Body::stream(dict! {}, b"0 0 m 9 9 l S")));
        let root = || dict! { "Root" => r(1) };
        let slot = Slot {
            object: 7,
            room: 300,
        };
        let cms = |bytes: &[u8]| detached_cms(&sha2::Sha256::digest(bytes).into());
        let file = signed(&objects, root(), slot, cms);
        let later = updated(&file, &[(8, dict! {}.into())], &[], root());
        vec![file, later]
    }

    /// A mutation of `seed`, from `random`, as a fuzzer might make it.
    fn mutated(seed: &[u8], random: &mut impl FnMut() -> usize) -> Vec<u8> {
        const PIECES: [&[u8]; 30] = [
            b"[",
            b"]",
            b"<<",
            b">>",
            b"obj",
            b"endobj",
            b"stream",
            b"endstream",
            b"/Contents",
            b"/Kids",
            b"/Pages",
            b"/Count",
            b"/Resources",
            b"/MediaBox",
            b"/Version",
            b"/Info",
            b"/Metadata",
            b"/Linearized",
            b"1 0 R",
            b"2 0 R",
            b"3 0 R",
            b"4 0 R",
            b"null",
            b"(a)",
            b"7",
            b"BT",
            b"Tj",
            b"BI",
            b"ID",
            b"Q",
        ];
        let mut data = seed.to_vec();
        for _ in 0..1 + random() % 4 {
            let at = random() % (data.len() + 1);
            let end = match random() % 3 {
                0 => at,
                _ => data.len().min(at + 1 + random() % 8),
            };
            let piece: &[u8] = match random() % 3 {
                1 => &[],
                _ => PIECES[random() % PIECES.len()],
            };
            data.splice(at..end, piece.iter().copied());
        }
        data
    }

    fn generator(mut state: u64) -> impl FnMut() -> usize {
        move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as usize
        }
    }

    /// Every seed keeps every promise, and between them each is met: pages
    /// read and joined, their strings shown, a locked file's content refused as
    /// locked, and a file written under a new encryption unlocked and read as
    /// in the clear.
    #[test]
    fn the_seeds_keep_every_promise_and_reach_each() {
        let mut all = Reached::default();
        for seed in seeds() {
            let reached = read(&seed);
            all.pages += reached.pages;
            all.contents += reached.contents;
            all.locked += reached.locked;
            all.unlocked += reached.unlocked;
            all.strings += reached.strings;
            all.edited += reached.edited;
            all.registered += reached.registered;
            all.covering += reached.covering;
        }
        assert!(all.pages >= 10 && all.contents >= 8, "{all:?}");
        assert!(all.edited >= 4 && all.registered >= 4, "{all:?}");
        assert!(all.strings >= 6, "{all:?}");
        assert!(all.locked >= 4 && all.unlocked >= 4, "{all:?}");
        let covering = if cfg!(feature = "signatures") { 2 } else { 0 };
        assert_eq!(all.covering, covering, "{all:?}");
    }

    /// Every seed's first pages are written as a document of each kind and
    /// read back as written, a document unlocked by its password among them;
    /// and a file of no page writes a document of none, refused. With
    /// `embed`, a seed's text is drawn in the program its font embeds, and
    /// read back as drawn, and a seed whose page doesn't read embeds its
    /// font in a document refused for its pages.
    #[test]
    fn the_seeds_write_documents_read_back_as_written() {
        let mut all = Wrote::default();
        for seed in seeds() {
            let wrote = write(&seed);
            all.pages += wrote.pages;
            all.files += wrote.files;
            all.unlocked += wrote.unlocked;
            all.refused += wrote.refused;
            all.fonts += wrote.fonts;
            all.embedded += wrote.embedded;
        }
        assert!(all.pages >= 10 && all.files >= 16, "{all:?}");
        assert!(all.unlocked >= 4, "{all:?}");
        #[cfg(feature = "embed")]
        assert!(all.fonts == 3 && all.embedded == 1, "{all:?}");
        #[cfg(feature = "embed")]
        {
            let unread = write(&seeds()[7]);
            let (pages, fonts, refused) = (unread.pages, unread.fonts, unread.refused);
            assert!(pages == 0 && fonts == 1 && refused == 1, "{unread:?}");
        }
        assert_eq!(write(b"%PDF-1.7\n%%EOF\n").refused, 1);
    }

    /// A page that doesn't read, drawn in a font whose program no cut could
    /// take whole, `.notdef`'s `loca` entries reversed: no font is embedded
    /// from it, and the document, of no page, is refused for its pages.
    #[cfg(feature = "embed")]
    #[test]
    fn a_page_unread_in_a_program_no_cut_takes_writes_nothing() {
        use pdf_fixtures::font::{self, TRUETYPE};

        let mut sample = font::sample(1000);
        sample.long_loca = true;
        let mut tables = sample.tables();
        let loca = &mut tables.iter_mut().find(|t| &t.0 == b"loca").unwrap().1;
        let end = u32::from_be_bytes([loca[4], loca[5], loca[6], loca[7]]);
        loca[..4].copy_from_slice(&(end + 2).to_be_bytes());
        let program = font::sfnt(TRUETYPE, &tables);
        let mut doc = embedded_unread();
        let length = program.len() as i64;
        let file = Stream::new(dict! { "Length1" => length }, program);
        doc.insert(13, Object::new(Value::Stream(Box::new(file))));
        let wrote = write(&written(&doc, XrefKind::Table, false, None));
        let (pages, fonts, refused) = (wrote.pages, wrote.fonts, wrote.refused);
        assert!(pages == 0 && fonts == 0 && refused == 1, "{wrote:?}");
    }

    #[test]
    fn mutated_seeds_keep_every_promise() {
        let mut random = generator(0x5EED);
        for seed in seeds() {
            for _ in 0..6 {
                let data = mutated(&seed, &mut random);
                read(&data);
                write(&data);
            }
        }
    }

    #[test]
    fn random_bytes_keep_every_promise() {
        let mut random = generator(0xB17E5);
        for _ in 0..64 {
            let data: Vec<u8> = (0..random() % 96).map(|_| random() as u8).collect();
            read(&data);
            write(&data);
        }
    }

    /// `PDFS_FUZZ_SEEDS` names a folder: writes the seeds there, for the
    /// fuzzer to begin from (`just fuzz pdfs`).
    #[test]
    #[ignore = "needs PDFS_FUZZ_SEEDS, a folder to write the seeds to"]
    fn the_seeds_are_written() {
        let dir = std::env::var_os("PDFS_FUZZ_SEEDS").expect("PDFS_FUZZ_SEEDS names a folder");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for (i, seed) in seeds().into_iter().enumerate() {
            std::fs::write(dir.join(format!("file-{i}")), seed).unwrap();
        }
    }
}
