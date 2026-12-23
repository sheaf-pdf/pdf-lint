//! The font a field's text is drawn in: the default resources' font a `/DA`
//! string names, read with `pdf-fonts`, or a standard 14 font chosen by that
//! name where the resources have none.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

use pdf_content_streams::Res;
use pdf_fonts::{Font, FontKind, FontMetrics, Fonts, Std14};
use pdf_gfx::{FontEncoder, LayoutFont};
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Streams, Unreadable, Value, Why, access};

use crate::error::Error;
use crate::fault::Fault;
use crate::read::Reader;

/// The font a field's text is drawn in, read once: a `pdf_fonts::Font`, the
/// resource an appearance names it by, and the heights and widths its lines
/// are measured by.
///
/// A form's widgets share a handful of fonts, so a caller keeps one
/// `FieldFont` for each `/DA` font name and takes [`layout`](Self::layout) once
/// for a run of widgets. It owns all it holds, so it can be shared across
/// threads.
///
/// `Debug` prints what kind of font it is and numbers, never its name or the
/// name a `/DA` string gave.
pub struct FieldFont {
    font: Arc<Font>,
    res: Option<Res>,
    /// The font's dictionary, kept where no resource can name it (`res` is
    /// `None`).
    direct: Option<Dict>,
    fallback: bool,
    /// The standard 14 font its name names, whose widths [`pdfium_width`]
    /// gives where the font's own are guessed.
    face: Option<Std14>,
    /// The heights lines are measured by, in glyph units, and the box comb
    /// text at an automatic size is fitted to, none for a standard font.
    metrics: FontMetrics,
}

impl FieldFont {
    /// The font `name`, a `/DA` string's font resource name, names in
    /// `resources`, the default resources' font dictionary (`/DR /Font`) with
    /// its object number when it is indirect, its entry's references followed
    /// as `rules` reads them; else the standard 14 font that name falls
    /// back to ([`standard`](Self::standard)), told as
    /// [`Fault::FontNotInResources`]. [`Form::field_font`](crate::Form::field_font)
    /// passes the form's own.
    ///
    /// A font found is read through `fonts`, the caller's
    /// (`pdf_fonts::Fonts::get_with`), within `budget`, the call's: an object
    /// is read once for every field and page that draws in it, and what its
    /// streams decompress to is charged to `budget`'s memory at each use, as
    /// `Fonts` charges it. Its departures are told to `sink` as
    /// [`Fault::Font`], each time it's found, in the font's object where
    /// `pdf-fonts` places one nowhere; what's read, and what's charged, is
    /// the same whatever the sink. A font held directly, or at the end of
    /// a reference to a reference, is read anew. What's read of it is what
    /// `fonts` reads: its program too, where `fonts` reads programs, for its
    /// heights. Its codes are its encoding's (WinAnsiEncoding,
    /// MacRomanEncoding, a built-in encoding with `/Differences`, each by
    /// glyph name), its widths its `/Widths`, or Adobe's metrics for a
    /// standard 14 font without them, but for the few characters PDFium's own
    /// faces draw at another width ([`layout`](Self::layout)).
    ///
    /// A name the resources lack, or whose entry isn't a dictionary, falls
    /// back by name: one `pdf_fonts::Std14::named` knows (`Helvetica`, `Arial`,
    /// `ArialMT`, `Times-Roman`, `CourierNew,Bold`, …); else one of the
    /// abbreviations forms give the standard 14 (`Helv`, `HeBo`, `TiRo`,
    /// `Cour`, `ZaDb`, …); else the family its name begins with (`Tim`:
    /// Times, `Cour`: Courier, any other: Helvetica) in the face its name says
    /// (`Bold`, and `Italic` or `Oblique`, in any case), so
    /// `HelveticaLTStd-Bold` draws in Helvetica-Bold. PDFium draws its own
    /// Helvetica for every one of them.
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where what the font costs, what its streams
    /// decompress to among it, is past what's left of `budget`'s memory;
    /// [`Error::Unreadable`] on locked, I/O, or reader-cap failures, or for a
    /// stream past `budget`'s `stream_bytes` on its own; [`Error::Fonts`] for
    /// an error of `pdf-fonts` of another kind.
    pub fn find<'o, R, S>(
        objects: R,
        resources: Option<(&'o Dict, Option<ObjectId>)>,
        name: &[u8],
        fonts: &Fonts,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<FieldFont, Error>
    where
        R: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        let within = resources.and_then(|(_, id)| id);
        let mut found = None;
        if let Some(raw) = resources.and_then(|(dict, _)| dict.get(name)) {
            let mut reader = Reader {
                objects,
                rules,
                budget,
                sink: &mut *sink,
            };
            if let Some(reached) = reader.reached_at(raw, within)? {
                let object = reached.object;
                let own = raw
                    .as_reference()
                    .is_some()
                    .then_some(reached.owner)
                    .flatten();
                // What the cache is given: the entry where it's the dictionary
                // or one reference to it, which the cache keeps by its object;
                // else the dictionary a chain of references comes to, read
                // anew.
                let written = match reached.hops {
                    0 | 1 => raw,
                    _ => object,
                };
                found = object.as_dict().map(|dict| (dict, own, written));
            }
        }
        let Some((dict, own, written)) = found else {
            if sink.wants() {
                sink.fault(Place::new(within, None), Fault::FontNotInResources);
            }
            return Ok(FieldFont::standard(fallback(name)));
        };

        let mut lifted = Lift {
            sink,
            within: own.or(within),
        };
        // The entry is a dictionary, held or by reference, so the cache reads
        // one.
        let Some(font) = fonts.get_with(objects, written, budget, &mut lifted)? else {
            return Ok(FieldFont::standard(fallback(name)));
        };
        let res = match own {
            Some(id) => Some(Res::written(id)),
            // A reference held in a resource's objects names one of them
            // (`ResBody::Objects`), not the file's object: such a font is
            // named by the caller that writes it.
            None if holds_reference(dict) => None,
            None => Res::dict(dict.clone()).ok(),
        };
        let direct = res.is_none().then(|| dict.clone());
        // Read again as the font read it, one reference followed, so it
        // reads; a damaged one, or a reference to a reference, is none, as
        // PDFium's `GetDirect` reads it.
        let face = match dict.get("BaseFont") {
            Some(raw) => access::direct(objects, raw)?.map(|reached| reached.object),
            None => None,
        }
        .and_then(Object::as_name)
        .and_then(Std14::named);
        let mut metrics = measured(&font, face);
        if face.is_some()
            && matches!(font.kind(), FontKind::Type1 | FontKind::MMType1)
            && !embeds_program(dict, objects)?
        {
            metrics.bbox = None;
        }
        Ok(FieldFont {
            font,
            res,
            direct,
            fallback: false,
            face,
            metrics,
        })
    }

    /// The font `name` names in the default resources of the form `catalog`
    /// names (`/AcroForm /DR /Font`), as [`find`](Self::find) gives it, read
    /// through `fonts`, with nothing else of the form read: for a caller that
    /// reads the field tree itself, or draws one widget. Where the catalog has
    /// no form, or the form no default resources or no fonts in them, the font
    /// is the fallback for the name. A wrong type on the way is told to `sink`
    /// as [`Form::read_with`](crate::Form::read_with) tells it.
    ///
    /// # Errors
    ///
    /// As [`find`](Self::find).
    pub fn find_in_catalog<'o, R, S>(
        objects: R,
        catalog: &'o Dict,
        name: &[u8],
        fonts: &Fonts,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<FieldFont, Error>
    where
        R: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        let mut reader = Reader {
            objects,
            rules,
            budget,
            sink: &mut *sink,
        };
        let resources = crate::form::catalog_fonts(&mut reader, catalog)?;
        Self::find(objects, resources, name, fonts, rules, budget, sink)
    }

    /// The standard 14 font `font`, as a field whose `/DA` font the default
    /// resources lack is drawn in: read from the dictionary it is written as
    /// (`pdf_fonts::Std14::dict`: not embedded, WinAnsiEncoding for the twelve
    /// Latin faces, Symbol's and ZapfDingbats' own encodings), so the codes and
    /// widths a layout measures are the ones a reader of the written font gets.
    /// It's a fallback: the caller adds it to the default resources.
    #[must_use]
    pub fn standard(font: Std14) -> FieldFont {
        let dict = font.dict();
        // Read as the cache reads a field's font, by PDFium's rules: the
        // dictionary is written in place and names no object, so ISO 32000-2's
        // would read it alike.
        let read = Font::read(
            NoObjects,
            &dict,
            Rules::Pdfium,
            &mut Budget::default(),
            &mut (),
        )
        .expect("a font by name alone has no stream to decompress");
        let mut metrics = measured(&read, Some(font));
        metrics.bbox = None;
        FieldFont {
            font: Arc::new(read),
            res: Res::dict(dict).ok(),
            direct: None,
            fallback: true,
            face: Some(font),
            metrics,
        }
    }

    /// The resource an appearance names the font by: the font's object, for
    /// one the default resources hold by reference; its dictionary, for one
    /// held directly that holds no reference at any depth, and for a fallback.
    /// `None` for a direct font dictionary that holds a reference (to its
    /// descriptor, say), which a copy of the dictionary would name wrongly: a
    /// caller that writes the font as an object of its own
    /// ([`direct`](Self::direct) is what it writes) names it by
    /// `Res::written`.
    #[must_use]
    pub fn res(&self) -> Option<Res> {
        self.res.clone()
    }

    /// The font's dictionary as the default resources hold it, exactly where
    /// no resource names it ([`res`](Self::res) is `None`): a direct
    /// dictionary that holds a reference, whose references are the file's. A
    /// caller writes it as an object of its own, each reference in it as it
    /// writes the file's objects, and names the font by that object. `None`
    /// for every font `res` names.
    #[must_use]
    pub const fn direct(&self) -> Option<&Dict> {
        self.direct.as_ref()
    }

    /// Whether the default resources lack the font, so the caller adds it to
    /// them ([`Fault::FontNotInResources`]) under the name the default
    /// appearance string gives. A font made by [`standard`](Self::standard)
    /// is one whatever it's made for: where it stands in for a default
    /// appearance string that names no font, the caller writes the field a
    /// `/DA` naming the entry it adds too.
    #[must_use]
    pub const fn is_fallback(&self) -> bool {
        self.fallback
    }

    /// The font, as `pdf-fonts` read it.
    #[must_use]
    pub fn font(&self) -> &Font {
        &self.font
    }

    /// What text is laid out in it with: its codes and widths, indexed once,
    /// and its heights. A font whose descriptor gives its ascent and descent
    /// with a `/FontBBox` that isn't all 0 has them as given, past the box or
    /// not (`pdf_fonts::Font::descriptor_heights`), as PDFium as of
    /// chromium/8152 measures a field's lines by them. A standard 14 font
    /// whose heights neither a program read nor such a descriptor gives has
    /// the ascent and descent of the face PDFium draws it in, not Adobe's
    /// metrics' (where a descriptor with a box gives both as 0, PDFium
    /// measures its face's `A` and `g`, for which the face's ascent and
    /// descent stand in); any other font its own (`pdf_fonts::Font::metrics`).
    ///
    /// A standard 14 font with neither a program nor `/Widths` is measured by
    /// Adobe's metrics, but for the characters the face PDFium draws it in
    /// has at another width: the Euro in Helvetica and Times (667 in
    /// Helvetica, where Adobe's metrics say 556), and `«`, `»`, `@`, `5` and
    /// `ø` in some of Helvetica's faces, each at that face's.
    ///
    /// Its box is the font's own, but a standard 14 Type 1 font that embeds
    /// no program has none: the face it's drawn in is the viewer's, and
    /// PDFium sizes comb text in it by its table of sizes, where it fits comb
    /// text in any other font to a cell by the font's box
    /// (`fpdfsdk/pwl/cpwl_edit.cpp`, `GetCharArrayAutoFontSize`).
    #[must_use]
    pub fn layout(&self) -> FieldLayoutFont<'_> {
        FieldLayoutFont {
            encoder: FontEncoder::new(&self.font),
            font: &self.font,
            face: self.face,
            metrics: self.metrics,
        }
    }
}

impl fmt::Debug for FieldFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FieldFont")
            .field("fallback", &self.fallback)
            .field("bindable", &self.res.is_some())
            .field("metrics", &self.metrics)
            .field("font", &self.font)
            .finish()
    }
}

/// A [`FieldFont`] as `pdf-gfx`'s text layout takes it: a
/// `pdf_gfx::LayoutFont` over its codes, widths, and heights
/// ([`FieldFont::layout`]).
///
/// It borrows its `FieldFont`. `Debug` prints counts and numbers alone.
#[derive(Debug, Clone)]
pub struct FieldLayoutFont<'a> {
    encoder: FontEncoder<'a>,
    font: &'a Font,
    face: Option<Std14>,
    metrics: FontMetrics,
}

impl LayoutFont for FieldLayoutFont<'_> {
    fn font_metrics(&self) -> FontMetrics {
        self.metrics
    }

    fn char_advance(&self, ch: char) -> Option<f32> {
        let advance = self.encoder.char_advance(ch)?;
        let Some(width) = self.face.and_then(|face| pdfium_width(face, ch)) else {
            return Some(advance);
        };
        // The face's width stands in for a guessed one alone: a font with
        // `/Widths`, or a program, says how wide its glyphs are.
        let mut code = Vec::new();
        let guessed = self.encoder.encode_char(ch, &mut code)
            && matches!(code[..], [code] if self.font.width_guessed(u32::from(code)));
        Some(if guessed { width } else { advance })
    }

    fn encode_char(&self, ch: char, out: &mut Vec<u8>) -> bool {
        self.encoder.encode_char(ch, out)
    }
}

/// The heights `font` is measured by, `face` the standard 14 font its name
/// names: its descriptor's as given, where it gives them with a `/FontBBox`
/// that isn't all 0, as PDFium takes a font's ascent and descent
/// (`core/fpdfapi/font/cpdf_font.cpp`, `LoadFontDescriptor`), not held within
/// the box as `pdf-fonts` holds them to bound a character. Else its own, but
/// for a simple font PDFium draws in a standard face of its own, whose
/// heights `pdf-fonts` guesses: no descriptor gives them with a `/FontBBox`,
/// and no program read does. PDFium takes those from its face
/// (`CheckFontMetrics`), so they're its face's ([`pdfium_heights`]). A Type
/// 3 font draws in no face.
fn measured(font: &Font, face: Option<Std14>) -> FontMetrics {
    let metrics = font.metrics();
    if let Some((ascent, descent)) = font.descriptor_heights() {
        return FontMetrics::new(ascent, descent, metrics.bbox);
    }
    let simple = matches!(
        font.kind(),
        FontKind::Type1 | FontKind::MMType1 | FontKind::TrueType
    );
    match face {
        Some(face) if simple && font.approx().heights => {
            let (ascent, descent) = pdfium_heights(face);
            FontMetrics::new(ascent, descent, metrics.bbox)
        }
        _ => metrics,
    }
}

/// The ascent and descent, in glyph units, of the face PDFium as of
/// chromium/8152 draws a standard 14 font in when the file embeds none: its
/// own built-in faces' ascender and descender, the same with the machine's
/// fonts hidden. Each pair was measured from the appearances PDFium makes for
/// a text field at 100 points, a single line giving their sum and a
/// multiline field's first line the ascent. Symbol and ZapfDingbats were
/// measured on ASCII text, which their encodings draw as their own glyphs.
const fn pdfium_heights(face: Std14) -> (f32, f32) {
    match face {
        Std14::Helvetica => (945.0, -224.0),
        Std14::HelveticaBold => (962.0, -227.0),
        Std14::HelveticaOblique => (951.0, -224.0),
        Std14::HelveticaBoldOblique => (962.0, -227.0),
        Std14::Courier | Std14::CourierOblique => (803.0, -248.0),
        Std14::CourierBold | Std14::CourierBoldOblique => (811.0, -248.0),
        Std14::TimesRoman => (878.0, -249.0),
        Std14::TimesBold => (889.0, -249.0),
        Std14::TimesItalic => (868.0, -249.0),
        Std14::TimesBoldItalic => (869.0, -249.0),
        Std14::Symbol => (1010.0, -293.0),
        Std14::ZapfDingbats => (826.0, -163.0),
    }
}

/// The width, in glyph units, of `ch` in the face PDFium as of chromium/8152
/// draws a standard 14 font in when the file embeds none, where it isn't
/// Adobe's: of the characters WinAnsiEncoding holds, those PDFium draws in
/// that face, and not in another font it finds on the machine, each measured
/// from where PDFium sets it right-justified at 100 points. Times-Italic's and
/// Courier's are all Adobe's.
const fn pdfium_width(face: Std14, ch: char) -> Option<f32> {
    Some(match (face, ch) {
        (Std14::Helvetica, '\u{20ac}') => 667.0,
        (Std14::Helvetica, '\u{ab}' | '\u{bb}') => 612.0,
        (Std14::HelveticaBold, '\u{20ac}') => 722.0,
        (Std14::HelveticaBold, '@') => 1072.0,
        (Std14::HelveticaOblique, '\u{20ac}') => 667.0,
        (Std14::HelveticaOblique, '@') => 1116.0,
        (Std14::HelveticaBoldOblique, '\u{20ac}') => 722.0,
        (Std14::HelveticaBoldOblique, '@') => 1072.0,
        (Std14::HelveticaBoldOblique, '5') => 528.0,
        (Std14::HelveticaBoldOblique, '\u{f8}') => 519.0,
        (Std14::TimesRoman | Std14::TimesBold, '\u{20ac}') => 722.0,
        (Std14::TimesBoldItalic, '\u{20ac}') => 667.0,
        _ => return None,
    })
}

/// The abbreviations forms give the standard 14 in their default resources,
/// matched as written: `HeBo` and `HeBO` are two faces.
const ABBREVIATIONS: [(&str, Std14); 14] = [
    ("Helv", Std14::Helvetica),
    ("HeBo", Std14::HelveticaBold),
    ("HeOb", Std14::HelveticaOblique),
    ("HeBO", Std14::HelveticaBoldOblique),
    ("Cour", Std14::Courier),
    ("CoBo", Std14::CourierBold),
    ("CoOb", Std14::CourierOblique),
    ("CoBO", Std14::CourierBoldOblique),
    ("TiRo", Std14::TimesRoman),
    ("TiBo", Std14::TimesBold),
    ("TiIt", Std14::TimesItalic),
    ("TiBI", Std14::TimesBoldItalic),
    ("Symb", Std14::Symbol),
    ("ZaDb", Std14::ZapfDingbats),
];

/// The standard 14 font a `/DA` font name the resources lack falls back to
/// ([`FieldFont::find`]).
fn fallback(name: &[u8]) -> Std14 {
    if let Some(face) = Std14::named(name) {
        return face;
    }
    if let Some(&(_, face)) = ABBREVIATIONS.iter().find(|(a, _)| a.as_bytes() == name) {
        return face;
    }
    let name = match name.iter().position(|&c| c == b'+') {
        Some(6) => &name[7..],
        _ => name,
    };
    let lower = name.to_ascii_lowercase();
    let has = |word: &[u8]| lower.windows(word.len()).any(|w| w == word);
    // Each family's faces: plain, bold, slanted, both.
    let faces = if lower.starts_with(b"tim") {
        [
            Std14::TimesRoman,
            Std14::TimesBold,
            Std14::TimesItalic,
            Std14::TimesBoldItalic,
        ]
    } else if lower.starts_with(b"cour") {
        [
            Std14::Courier,
            Std14::CourierBold,
            Std14::CourierOblique,
            Std14::CourierBoldOblique,
        ]
    } else {
        [
            Std14::Helvetica,
            Std14::HelveticaBold,
            Std14::HelveticaOblique,
            Std14::HelveticaBoldOblique,
        ]
    };
    let bold = has(b"bold");
    let slanted = has(b"italic") || has(b"oblique");
    faces[usize::from(bold) + 2 * usize::from(slanted)]
}

/// Whether the font `dict`'s descriptor holds a program (`/FontFile`,
/// `/FontFile2`, or `/FontFile3`), the descriptor followed once if it's a
/// reference, as the font read it: a damaged one, or a reference to a
/// reference, holds none, as PDFium's `GetDirect` reads it.
fn embeds_program<'o, R: Resolve<'o>>(dict: &'o Dict, objects: R) -> Result<bool, Error> {
    let descriptor = match dict.get("FontDescriptor") {
        Some(raw) => access::direct(objects, raw)?.map(|reached| reached.object),
        None => None,
    };
    Ok(descriptor.and_then(Object::as_dict).is_some_and(|d| {
        ["FontFile", "FontFile2", "FontFile3"]
            .iter()
            .any(|key| d.get(key.as_bytes()).is_some())
    }))
}

/// Whether a value of `dict`, at any depth, is an indirect reference.
fn holds_reference(dict: &Dict) -> bool {
    let mut left: Vec<&Object> = dict.iter().map(|(_, value)| value).collect();
    while let Some(object) = left.pop() {
        match object.value() {
            Value::Ref(_) => return true,
            Value::Array(items) => left.extend(items),
            Value::Dict(inner) => left.extend(inner.iter().map(|(_, value)| value)),
            Value::Stream(stream) => left.extend(stream.dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
    false
}

/// Passes `pdf-fonts`' faults on as this crate's, a fault in the font
/// dictionary itself placed in the object it's read within.
struct Lift<'s, S: ?Sized> {
    sink: &'s mut S,
    within: Option<ObjectId>,
}

impl<S: Sink<Fault> + ?Sized> Sink<pdf_fonts::Fault> for Lift<'_, S> {
    fn fault(&mut self, at: Place, fault: pdf_fonts::Fault) {
        let at = match (at.object, self.within) {
            (None, Some(id)) => at.in_object(id),
            _ => at,
        };
        self.sink.fault(at, Fault::Font(fault));
    }

    fn wants(&self) -> bool {
        self.sink.wants()
    }
}

/// No objects and no streams: what a font written by name alone is read
/// over.
#[derive(Clone, Copy)]
struct NoObjects;

impl<'o> Resolve<'o> for NoObjects {
    fn resolve(&self, _: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        Ok(None)
    }
}

impl Streams for NoObjects {
    fn decoded(&self, id: ObjectId, _: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        Err(Unreadable::new(
            id,
            Why::Damaged,
            format!("{id} R isn't there"),
        ))
    }
}
