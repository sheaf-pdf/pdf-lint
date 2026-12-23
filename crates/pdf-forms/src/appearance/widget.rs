//! A widget's appearance from what the read layer gives: its field's text,
//! flags, and default appearance, and the widget's box, border, and `/MK`.

use std::borrow::Cow;
use std::fmt;

use pdf_annots::{Annot, BorderStyle, Quadding, TypedAnnot};
use pdf_content_streams::{Color, Res};
use pdf_fonts::{Fonts, Std14};
use pdf_gfx::{BoxBorder, BoxBorderStyle, DefaultAppearance, FontSet};
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{self, Budget, Refused};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{ObjectId, Resolve, Streams, Why, text};

use super::font::FieldFont;
use super::frame::{Appearance, Unmade, WidgetLook};
use super::text::TextField;
#[cfg(feature = "embed")]
use super::text::{Fallback, MadeWithFallback};
use crate::fault::Fault;
use crate::field::{Field, FieldFlags, FieldKind, FieldValue, Widget};
use crate::form::Form;
use crate::read::Reader;

/// One widget of a text field, read for its appearance: the text, the
/// field's flags, maximum length, and quadding, the widget's box, border,
/// and `/MK`, and the default appearance string parsed. No font is read:
/// [`font_name`](Self::font_name) names the one to draw in, and
/// [`make`](Self::make) draws in a font the caller keeps, so a form's
/// widgets share a handful of fonts, each read once.
///
/// `Debug` prints lengths and numbers, never the text or the font's name.
#[derive(Clone)]
pub struct WidgetText<'a> {
    text: Cow<'a, str>,
    flags: FieldFlags,
    max_len: Option<u32>,
    quadding: Quadding,
    width: f32,
    height: f32,
    background: Option<Color>,
    border_color: Option<Color>,
    rotation: i32,
    border_width: f32,
    border_style: BoxBorderStyle,
    dash: Vec<f32>,
    da: DefaultAppearance,
}

impl WidgetText<'_> {
    /// The field as [`text`](super::text) takes it: the text, flags, maximum
    /// length, and quadding read.
    #[must_use]
    pub fn field(&self) -> TextField<'_> {
        TextField {
            text: &self.text,
            flags: self.flags,
            max_len: self.max_len,
            quadding: self.quadding,
        }
    }

    /// The widget's box, colors, rotation, and border as
    /// [`text`](super::text) takes them.
    #[must_use]
    pub fn look(&self) -> WidgetLook<'_> {
        WidgetLook {
            width: self.width,
            height: self.height,
            background: self.background,
            border_color: self.border_color,
            rotation: self.rotation,
            border: BoxBorder::new(self.border_width, self.border_style).with_dash(&self.dash),
        }
    }

    /// The default appearance string parsed: empty where there is none, or
    /// it can't be read.
    #[must_use]
    pub const fn default_appearance(&self) -> &DefaultAppearance {
        &self.da
    }

    /// The font resource name the default appearance string gives (`Tf`),
    /// for the caller's own map of fonts; `None` where it gives none, and the
    /// text is drawn in Helvetica ([`Fault::MissingDefaultAppearance`]).
    #[must_use]
    pub fn font_name(&self) -> Option<&[u8]> {
        self.da.font_name.as_deref()
    }

    /// Makes the widget's appearance in `font`, named by `font_res`:
    /// [`text`](super::text) on what was read.
    ///
    /// # Errors
    ///
    /// As [`text`](super::text).
    pub fn make<F: FontSet + ?Sized>(
        &self,
        font_res: Res,
        font: &F,
        budget: &mut Budget,
    ) -> Result<Appearance, Unmade> {
        super::text(
            &self.field(),
            &self.look(),
            &self.da,
            font_res,
            font,
            budget,
        )
    }

    /// Makes the widget's appearance in `font`, named by `font_res`, and
    /// `fallback` for what `font` can't draw:
    /// [`text_with_fallback`](super::text_with_fallback) on what was read
    /// (`embed`).
    ///
    /// # Errors
    ///
    /// As [`text_with_fallback`](super::text_with_fallback).
    #[cfg(feature = "embed")]
    pub fn make_with_fallback<F: FontSet + ?Sized>(
        &self,
        font_res: Res,
        font: &F,
        fallback: &Fallback<'_>,
        budget: &mut Budget,
    ) -> Result<MadeWithFallback, Unmade> {
        super::text_with_fallback(
            &self.field(),
            &self.look(),
            &self.da,
            font_res,
            font,
            fallback,
            budget,
        )
    }
}

impl fmt::Debug for WidgetText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WidgetText")
            .field("field", &self.field())
            .field("look", &self.look())
            .field("da", &self.da)
            .finish()
    }
}

/// Reads `widget` of `field`, a text field, for its appearance, under
/// `rules`, departures told to `sink`; `display` is the text to show, or
/// `None` for the field's value.
///
/// - **The widget** is read as an annotation (`Widget::annot_with`): its
///   rectangle, border (its border style dictionary's, else `/Border`'s),
///   and `/MK`'s background, border color, and rotation.
/// - **The default appearance string** is the widget's own `/DA`, as
///   `pdf-annots` parses it reading the widget, what departs in it told by
///   `pdf-annots` ([`Fault::Annot`]); else the field's effective one (its
///   own, an ancestor's, or the form's), parsed once within `budget`, as
///   `pdf-annots` parses one, what it passes over told as
///   [`Fault::DefaultAppearance`] in the object it was read from. A widget's
///   own of a dictionary that isn't a widget annotation's (no `/Subtype
///   /Widget`), which `pdf-annots` doesn't parse, is parsed here as the
///   field's is. Under [`Rules::Pdfium`] a `/DA` the widget's dictionary has
///   is its own whatever it holds, read through one reference, and an empty
///   string where that's none (`null`, a value of another type, a reference
///   to no object or to another reference). Where the string reads empty,
///   the color is black and the size automatic, and the font is the one
///   PDFium's font map names: that of the nearest `/DA` from the widget up
///   that names an object, read through two references, and of the form's
///   where that's empty too. Where there is none, or it names no font, the text
///   is drawn in Helvetica at an automatic size, as PDFium draws it, and
///   [`Fault::MissingDefaultAppearance`] is told, once: where the string is
///   the widget's own that `pdf-annots` parsed, it's told by `pdf-annots`,
///   as a string that names no font.
/// - **The quadding** is the widget's own `/Q`, else the field's.
/// - **The value:** a text string as it is; a text stream's data (ISO
///   32000-2, §12.7.5.3) decoded within what's left of `budget`, its bytes
///   charged to it, and read as a text string under `rules`; any other value is no text, told as
///   [`Fault::WrongType`] for `V` (a damaged stream as
///   [`Fault::DamagedObject`], and one through a filter the reader doesn't
///   take as [`Fault::Undecoded`], whose data is gone without by the use
///   rule, where PDFium reads the data before such a filter as the text).
///
/// # Errors
///
/// [`Unmade::NotText`] for a field that isn't a text field;
/// [`Unmade::Limit`] for one of `pdf-annots`' constants passed;
/// [`Unmade::Budget`] where what the widget keeps as an annotation, or a
/// value's stream, is past what's left of `budget`; [`Unmade::Unreadable`]
/// on locked, I/O, or reader-cap failures, or for a value's stream that
/// decodes past `budget`'s `stream_bytes` on its own ([`Why::Limit`]);
/// [`Unmade::Annots`] for an error of `pdf-annots` of another kind.
pub fn widget_text<'a, 'o: 'a, R, S>(
    objects: R,
    field: &'a Field<'o>,
    widget: &Widget<'o>,
    rules: Rules,
    display: Option<&'a str>,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<WidgetText<'a>, Unmade>
where
    R: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    if field.kind() != Some(FieldKind::Text) {
        return Err(Unmade::NotText);
    }
    let annot = widget.annot_with(objects, rules, budget, &mut *sink)?;
    let (mk, own_quadding) = match annot.typed() {
        TypedAnnot::Widget(typed) => (typed.appearance_chars.as_ref(), typed.quadding),
        _ => (None, None),
    };
    let border = annot.border();
    let border_style = match border.style {
        BorderStyle::Dashed => BoxBorderStyle::Dashed,
        BorderStyle::Beveled => BoxBorderStyle::Beveled,
        BorderStyle::Inset => BoxBorderStyle::Inset,
        BorderStyle::Underline => BoxBorderStyle::Underline,
        _ => BoxBorderStyle::Solid,
    };

    let da = widget_da(objects, field, widget, &annot, rules, budget, sink)?;
    let (at, no_font_told) = (da.at, da.no_font_told());
    let da = da.parsed.unwrap_or_default();
    if da.font_name.is_none() && !no_font_told && sink.wants() {
        sink.fault(Place::new(at, None), Fault::MissingDefaultAppearance);
    }

    let text = match display {
        Some(display) => Cow::Borrowed(display),
        None => value_text(field, objects, rules, budget, sink)?,
    };
    let rect = annot.rect();
    Ok(WidgetText {
        text,
        flags: field.flags(),
        max_len: field.max_len(),
        quadding: own_quadding.unwrap_or(field.quadding()),
        width: rect.width(),
        height: rect.height(),
        background: mk
            .and_then(|mk| mk.background_color)
            .and_then(|c| c.to_content_color()),
        border_color: mk
            .and_then(|mk| mk.border_color)
            .and_then(|c| c.to_content_color()),
        rotation: mk.map_or(0, |mk| mk.rotation),
        border_width: border.width,
        border_style,
        dash: border.dash.clone(),
        da,
    })
}

/// A widget's default appearance string, as [`widget_da`] reads it.
pub(super) struct WidgetDa {
    /// The string parsed: none where there is none, or it doesn't lex.
    pub(super) parsed: Option<DefaultAppearance>,
    /// Whether there's a string at all: the widget's, its field's, an
    /// ancestor's, or the form's; by PDFium's rules, one that isn't empty.
    pub(super) given: bool,
    /// The object it's read from.
    pub(super) at: Option<ObjectId>,
    /// Whether it's the widget's own, which `pdf-annots` parsed, and told
    /// what departs in it.
    by_annots: bool,
}

impl WidgetDa {
    /// Whether the string names no font and `pdf-annots` told so already
    /// (`pdf_gfx::Fault::DefaultAppearanceNoFont`): it's the widget's own,
    /// and parsed.
    pub(super) fn no_font_told(&self) -> bool {
        self.by_annots
            && self
                .parsed
                .as_ref()
                .is_some_and(|parsed| parsed.font_name.is_none())
    }
}

/// The default appearance string of `widget` of `field`, `annot` the widget
/// read as an annotation: the widget's own `/DA`, else the field's effective
/// one (its own, an ancestor's, or the form's), each with the object it's
/// read from.
///
/// Under [`Rules::Pdfium`] the string is read twice, as PDFium reads it. The
/// color and the size are `CPDF_FormControl::GetDefaultAppearance`'s (as of
/// chromium/8152): a `/DA` the widget's dictionary has stops the lookup
/// whatever it holds, read through one reference, so `null`, an array, a
/// reference to no object and a reference to a reference are each an empty
/// string, black at an automatic size. The font is the string's too, but
/// where that's empty the font map's ([`font_map_font`]). Under
/// [`Rules::Iso`] one string gives all three, a `null` is no entry (ISO
/// 32000-2, §7.3.9), and a chain of references is followed (§7.3.10).
///
/// The widget's own is the one `pdf-annots` parsed reading `annot`, which
/// told what departs in it, so it's told once; where `annot` isn't a
/// widget annotation (no `/Subtype /Widget`), `pdf-annots` parsed none, and
/// it's parsed here, as the field's is: within `budget`, what departs in it
/// told as [`Fault::DefaultAppearance`] in the object it's read from, but a
/// string with no font, which its caller says as it says it
/// ([`Fault::MissingDefaultAppearance`]).
pub(super) fn widget_da<'o, R, S>(
    objects: R,
    field: &Field<'o>,
    widget: &Widget<'o>,
    annot: &Annot<'o>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<WidgetDa, Unmade>
where
    R: Resolve<'o> + Copy,
    S: Sink<Fault> + ?Sized,
{
    let pdfium = rules != Rules::Iso;
    // The widget's own as a string, its faults told as the widget was read;
    // by PDFium's rules one that's held and gives none is an empty string.
    let own = Reader {
        objects,
        rules,
        budget: &mut *budget,
        sink: &mut (),
    }
    .bytes_entry(widget.dict(), widget.id(), "DA")?
    .or_else(|| (pdfium && widget.dict().get(b"DA").is_some()).then_some(Cow::Borrowed(b"")));
    let by_annots = match annot.typed() {
        TypedAnnot::Widget(typed) if own.is_some() => Some(typed.da.clone()),
        _ => None,
    };
    let (da, at) = match own {
        Some(own) => (Some(own), widget.id().or(field.id())),
        None => (field.default_appearance().map(Cow::Borrowed), field.id()),
    };
    let empty = da.as_deref().is_none_or(<[u8]>::is_empty);
    let mut read = WidgetDa {
        given: if pdfium { !empty } else { da.is_some() },
        at,
        by_annots: by_annots.is_some(),
        parsed: match by_annots {
            Some(parsed) => parsed,
            None => da.as_deref().and_then(|da| {
                DefaultAppearance::parse_with(
                    da,
                    budget,
                    &mut DaFaults {
                        sink: &mut *sink,
                        at,
                    },
                )
            }),
        },
    };
    if pdfium
        && empty
        && let Some(font_name) = font_map_font(objects, field, widget, rules, budget)?
    {
        read.parsed
            .get_or_insert_with(DefaultAppearance::default)
            .font_name = Some(font_name);
    }
    Ok(read)
}

/// The font resource name PDFium's font map draws `widget` of `field` in
/// where the string its color and size are read from is empty
/// (`CPDF_BAFontMap::GetAnnotDefaultFont`, as of chromium/8152): the one
/// named by the first `/DA` held from the widget up (`GetFieldAttr`, which a
/// reference to no object isn't, and `null` is), read as `GetString` reads
/// it, through one more reference than the other read follows; and by the
/// form's where that's empty.
fn font_map_font<'o, R: Resolve<'o> + Copy>(
    objects: R,
    field: &Field<'o>,
    widget: &Widget<'o>,
    rules: Rules,
    budget: &mut Budget,
) -> Result<Option<Vec<u8>>, Unmade> {
    let mut reader = Reader {
        objects,
        rules,
        budget: &mut *budget,
        sink: &mut (),
    };
    let nearest = match reader.attribute(widget.dict(), widget.id(), "DA")? {
        Some(held) => reader.bytes_of(held, "DA")?,
        None => field.default_appearance().map(Cow::Borrowed),
    };
    Ok(nearest
        .as_deref()
        .filter(|da| !da.is_empty())
        .or(field.form_da.as_deref())
        .and_then(|da| DefaultAppearance::parse(da, budget))
        .and_then(|da| da.font_name))
}

/// A text widget's appearance made from what the read layer gives
/// ([`text_for_widget`]), with the font it's drawn in and the name the
/// default appearance string gives it.
///
/// Where the font is a fallback ([`FieldFont::is_fallback`]), the caller
/// adds it to the default resources (`/DR /Font`) under
/// [`font_name`](Self::font_name), so a viewer that makes the appearance
/// anew finds it. With no name, no default appearance string names a font
/// at all ([`Fault::MissingDefaultAppearance`]): an entry in the default
/// resources repairs nothing by itself, and the caller writes the field a
/// `/DA` naming the entry it adds as well.
///
/// `Debug` prints the name's length, never the name.
#[non_exhaustive]
pub struct MadeText {
    /// The appearance.
    pub appearance: Appearance,
    /// The font it's drawn in.
    pub font: FieldFont,
    /// The font resource name the default appearance string gives (`Tf`),
    /// which the font is, or is to be, in the default resources under;
    /// `None` where it gives none, and the text is drawn in Helvetica.
    pub font_name: Option<Vec<u8>>,
}

impl fmt::Debug for MadeText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MadeText")
            .field("appearance", &self.appearance)
            .field("font", &self.font)
            .field("font_name_len", &self.font_name.as_ref().map(Vec::len))
            .finish()
    }
}

/// Makes the appearance of `widget` of `field`, a text field of `form`:
/// [`widget_text`], then the font its default appearance names from the
/// form's default resources ([`Form::field_font`], read through `fonts`, or
/// Helvetica where it names none), then [`WidgetText::make`] in it.
/// Departures are told to `sink`; `display` is the text to show, or `None`
/// for the field's value.
///
/// Its font is read once for all the widgets drawn in it, as `fonts` keeps
/// it; a caller making many widgets may call [`widget_text`] for each and keep
/// a [`FieldFont`] for each font name.
///
/// Text fields alone are made, as the name says: a button's or a choice
/// field's widget is [`Unmade::NotText`].
///
/// # Errors
///
/// As [`widget_text`], [`Form::field_font`], and [`WidgetText::make`];
/// [`Unmade::FontNotBindable`] for a font the appearance's resources can't
/// name ([`FieldFont::res`]).
#[allow(clippy::too_many_arguments)]
pub fn text_for_widget<'o, R, S>(
    objects: R,
    form: &Form<'o>,
    field: &Field<'o>,
    widget: &Widget<'o>,
    fonts: &Fonts,
    rules: Rules,
    display: Option<&str>,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<MadeText, Unmade>
where
    R: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let read = widget_text(objects, field, widget, rules, display, budget, sink)?;
    let font = match read.font_name() {
        Some(name) => form.field_font(objects, name, fonts, rules, budget, sink)?,
        None => FieldFont::standard(Std14::Helvetica),
    };
    let res = font.res().ok_or(Unmade::FontNotBindable)?;
    let appearance = read.make(res, &font.layout(), budget)?;
    Ok(MadeText {
        appearance,
        font,
        font_name: read.da.font_name,
    })
}

/// The text a text field's value gives: a text string's, or a text stream's
/// data read as one; none for any other value, told.
fn value_text<'a, 'o: 'a, R, S>(
    field: &'a Field<'o>,
    objects: R,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Cow<'a, str>, Unmade>
where
    R: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let fault = match field.value() {
        None => return Ok(Cow::Borrowed("")),
        Some(FieldValue::Text(text)) => return Ok(Cow::Borrowed(text)),
        // Asked for within the budget's stream limit, more than that
        // distrusted, and charged: past its `stream_bytes` the one stream
        // isn't read, past what's left of its memory the budget's run out.
        Some(FieldValue::Stream(Some(id))) => {
            match limits::decoded_charged(&objects, *id, budget) {
                Ok(data) => return Ok(Cow::Owned(text::decode_str(&data, rules))),
                Err(Refused::Budget(exhausted)) => return Err(Unmade::Budget(exhausted)),
                // Gone without where the file broke it, as stream data a
                // reader uses is: no text, told.
                Err(Refused::Unreadable(unreadable)) if unreadable.why == Why::Damaged => {
                    Fault::DamagedObject(*id)
                }
                Err(Refused::Unreadable(unreadable)) if unreadable.goes_without() => {
                    Fault::Undecoded(*id)
                }
                Err(Refused::Unreadable(unreadable)) => return Err(Unmade::Unreadable(unreadable)),
            }
        }
        Some(_) => Fault::WrongType { key: "V" },
    };
    if sink.wants() {
        sink.fault(Place::new(field.id(), None), fault);
    }
    Ok(Cow::Borrowed(""))
}

/// Passes a default appearance string's faults on as this crate's, placed
/// in the object the string was read from; one with no font is said by
/// [`Fault::MissingDefaultAppearance`] instead.
pub(super) struct DaFaults<'s, S: ?Sized> {
    pub(super) sink: &'s mut S,
    pub(super) at: Option<ObjectId>,
}

impl<S: Sink<Fault> + ?Sized> Sink<pdf_gfx::Fault> for DaFaults<'_, S> {
    fn fault(&mut self, place: Place, fault: pdf_gfx::Fault) {
        if matches!(fault, pdf_gfx::Fault::DefaultAppearanceNoFont) {
            return;
        }
        let place = match (place.object, self.at) {
            (None, Some(id)) => place.in_object(id),
            _ => place,
        };
        self.sink.fault(place, Fault::DefaultAppearance(fault));
    }

    fn wants(&self) -> bool {
        self.sink.wants()
    }
}
