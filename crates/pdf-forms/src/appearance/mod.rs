//! Appearances made for fields that have none (`text-layout`).
//!
//! A text widget with a value, a button, or a choice field's widget with no
//! appearance stream (`/AP`) shows nothing in a viewer that doesn't make one.
//! This module makes it, as PDFium as of chromium/8152 makes it for the same
//! field (a check box's or radio button's mark aside, which is drawn in
//! ZapfDingbats), from plain data.
//!
//! - [`text`] makes a text field's appearance from plain data: a
//!   [`TextField`] (its text, flags, maximum length, and quadding), a
//!   [`WidgetLook`] (the widget's box, colors, rotation, and border), its
//!   parsed default appearance string, and a font. It gives an
//!   [`Appearance`], or why one couldn't be made ([`Unmade`]).
//! - [`check_box`] and [`radio_button`] make a check box's and a radio
//!   button's from plain data (a [`ToggleButton`], a [`WidgetLook`], the
//!   parsed default appearance, and the resource ZapfDingbats is drawn
//!   under): the normal and the down appearance of its on state and of
//!   `Off` ([`ToggleAppearances`]), its mark the ZapfDingbats glyph its
//!   caption names ([`Mark`]), and no `Off` where it would paint nothing;
//!   [`push_button`] makes a push button's normal, rollover, and down
//!   appearances ([`PushAppearances`]) from a [`PushButton`] in a font or
//!   [`pdf_gfx::FontSet`].
//!   [`widget_toggle`] and [`widget_push`] read a widget of a
//!   [`Form`](crate::Form)'s buttons into that data, and
//!   [`toggle_for_widget`] and [`push_for_widget`] make one widget's.
//! - [`combo_box`] and [`list_box`] make a combo box's and a list box's
//!   from plain data: a [`ComboBox`] (the text it shows, and whether its
//!   drop button is drawn) or a [`ListBox`] (its options' labels, those
//!   selected, and the one at its top), a [`WidgetLook`], the parsed default
//!   appearance, and a font or [`pdf_gfx::FontSet`]; [`field_choice`] reads what a
//!   [`Form`](crate::Form)'s choice field shows into that data, once for
//!   all its widgets ([`FieldChoice`]), [`widget_choice`] reads a widget's
//!   box beside it, and [`choice_for_widget`] makes one widget's.
//! - [`FieldFont`] is the font a field's text is drawn in: the default
//!   resources' font (`/DR /Font`) its default appearance string names, read
//!   through the caller's `pdf_fonts::Fonts`, so the fields and pages that
//!   draw in one font read it once, or a standard 14 font chosen by that name
//!   where the resources have none. It's shared across widgets and threads;
//!   [`FieldFont::layout`] gives what `pdf-gfx`'s text layout measures and
//!   encodes with.
//! - [`widget_text`] reads a widget of a [`Form`](crate::Form)'s text field
//!   into that plain data, and [`WidgetText::make`] draws it in a font the
//!   caller keeps; [`text_for_widget`] does both and reads the font, for one
//!   widget.
//!
//! The functions that read a widget take the objects first, then the form,
//! the field and the widget, the caller's fonts where a font is read,
//! `Rules`, what to show, the budget, and the sink last, each leaving out
//! what it doesn't take.
//! - With `embed`, `text_with_fallback` draws the text in the field's font
//!   and a TrueType program the caller gives (`Fallback`), for what that font
//!   can't draw, and returns the program's glyphs it drew
//!   (`MadeWithFallback`), which the caller embeds once for every appearance;
//!   `WidgetText::make_with_fallback` does it for a widget read.
//!   `combo_box_with_fallback`, `list_box_with_fallback`, and
//!   `push_button_with_fallback` (whose three appearances give one set of
//!   glyphs, `PushWithFallback`) do the same for a choice field and a push
//!   button, and `WidgetChoice` and `WidgetPush` have a `make_with_fallback`
//!   too.
//!
//! One widget's appearance made and bound, with [`text_for_widget`]:
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use pdf_forms::appearance::text_for_widget;
//! use pdf_forms::pdf_content_streams::ResBody;
//! use pdf_forms::pdf_fonts::{Fonts, Std14};
//! use pdf_forms::pdf_gfx::Matrix;
//! use pdf_forms::pdf_objects::pdf_tokenizer::Rules;
//! use pdf_forms::Form;
//! use pdf_forms::pdf_objects::limits::Budget;
//! use pdf_forms::pdf_objects::{Object, ObjectId, Unreadable, Why, WithStreams, dict};
//!
//! let (name, helv) = (ObjectId::new(2, 0), ObjectId::new(3, 0));
//! let mut objects = BTreeMap::new();
//! // A text field that is its own widget, with a value and no `/AP`.
//! objects.insert(
//!     name,
//!     Object::from(dict! {
//!         "T" => Object::text("name"),
//!         "FT" => Object::name("Tx"),
//!         "V" => Object::text("Ada"),
//!         "DA" => Object::text("/Helv 12 Tf 0 g"),
//!         "Subtype" => Object::name("Widget"),
//!         "Rect" => vec![Object::from(72), Object::from(700), Object::from(172), Object::from(720)],
//!     }),
//! );
//! objects.insert(helv, Object::from(Std14::Helvetica.dict()));
//! let catalog = dict! {
//!     "AcroForm" => dict! {
//!         "Fields" => vec![Object::from(name)],
//!         "DR" => dict! { "Font" => dict! { "Helv" => helv } },
//!     },
//! };
//! // A font's streams are read through the same source; these objects have none.
//! let source = WithStreams::new(&objects, |id: ObjectId, _| -> Result<Vec<u8>, Unreadable> {
//!     Err(Unreadable::new(id, Why::Damaged, "no streams".to_string()))
//! });
//!
//! let mut budget = Budget::default();
//! let form = Form::read(&source, &catalog, Rules::Iso, &mut budget).unwrap().unwrap();
//! let field = &form.fields()[form.find("name").unwrap()];
//! let widget = &field.widgets()[0];
//! // The document's fonts, each read once for every field and page drawn in it.
//! let fonts = Fonts::default();
//! let made = text_for_widget(
//!     &source, &form, field, widget, &fonts, Rules::Iso, None, &mut budget, &mut (),
//! )
//! .unwrap();
//!
//! // The form XObject to write as the widget's `/AP /N`: its `/BBox`, its
//! // `/Matrix`, its content, and in its `/Resources` each resource the content
//! // names, here the default resources' own font, by its object number.
//! let appearance = &made.appearance;
//! assert_eq!((appearance.bbox.width(), appearance.bbox.height()), (100.0, 20.0));
//! assert_eq!(appearance.matrix, Matrix::IDENTITY);
//! let mut resources = dict! {};
//! for need in &appearance.needs.0 {
//!     match need.res.body() {
//!         ResBody::Written(id) => resources.set(need.name.clone(), *id),
//!         // A fallback font's dictionary, which the caller writes as an object.
//!         other => panic!("not an object of the file: {other:?}"),
//!     }
//! }
//! assert_eq!(resources.len(), 1);
//! assert!(appearance.content.ends_with(b"(Ada) Tj\nET\nQ\nEMC\n"));
//! // The font was found in `/DR` under the name `/DA` gives, so `/DR` is whole.
//! assert!(!made.font.is_fallback());
//! assert_eq!(made.font_name.as_deref(), Some(&b"Helv"[..]));
//! ```

mod button;
mod choice;
mod font;
mod frame;
mod read;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_buttons;
#[cfg(test)]
mod tests_choices;
mod text;
mod widget;

pub use button::{
    Mark, PushAppearances, PushButton, ToggleAppearances, ToggleButton, check_box, push_button,
    radio_button,
};
#[cfg(feature = "embed")]
pub use button::{PushWithFallback, push_button_with_fallback};
pub use choice::{ComboBox, ListBox, combo_box, list_box};
#[cfg(feature = "embed")]
pub use choice::{combo_box_with_fallback, list_box_with_fallback};
pub use font::{FieldFont, FieldLayoutFont};
pub use frame::{Appearance, Unmade, WidgetLook};
pub use read::{
    FieldChoice, MadePush, MadeToggle, WidgetChoice, WidgetPush, WidgetToggle, choice_for_widget,
    field_choice, push_for_widget, toggle_for_widget, widget_choice, widget_push, widget_toggle,
};
#[cfg(any(test, fuzzing))]
pub(crate) use text::REACH;
#[cfg(any(test, fuzzing))]
pub(crate) use text::text_under;
#[cfg(all(feature = "embed", any(test, fuzzing)))]
pub(crate) use text::text_with_fallback_under;
#[cfg(feature = "embed")]
pub use text::{Fallback, MadeWithFallback, text_with_fallback};
pub use text::{TextField, text};
pub use widget::{MadeText, WidgetText, text_for_widget, widget_text};
