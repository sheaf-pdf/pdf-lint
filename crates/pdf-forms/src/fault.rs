//! Non-fatal ISO 32000-2 departures reported while reading a form, a field's
//! font, its default appearance string, or the form's XFA.

use std::fmt;

use pdf_objects::{ObjectId, Unreadable};

/// Recoverable specification departure reported to a
/// [`pdf_objects::fault::Sink`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fault {
    /// A chain of indirect references met one of its references again: a
    /// loop, which names no object. (A chain longer than pdf-objects'
    /// `HOPS` is an `Unreadable` error, `Why::Capped`.)
    ReferenceLoop,
    /// An indirect object could not be parsed (`Why::Damaged`).
    DamagedObject(ObjectId),
    /// A stream's data is through a filter the reader doesn't take
    /// (`Why::Filter`): a text field's value given as a text stream so,
    /// which is read as no text, as a damaged one is; or an XFA packet.
    Undecoded(ObjectId),
    /// A dictionary entry did not have the type required by ISO 32000-2.
    WrongType {
        /// Dictionary key name (e.g. `"Fields"`, `"Kids"`, `"Ff"`, `"Q"`).
        key: &'static str,
    },
    /// An entry of `/Fields` or `/Kids` is not a dictionary; it is left out.
    FieldNotDict,
    /// A field in `/Fields` or `/Kids` is written as a direct dictionary rather
    /// than an indirect reference.
    DirectField,
    /// The same field is reached a second time (a cycle through `/Kids`, or one
    /// field listed twice); the second is left out.
    FieldLoop(ObjectId),
    /// A field's `/Kids` is an array another field has too, whose kids are
    /// that field's: it's told once at the field, not for each kid, and only
    /// kids written in place in the array are the field's as well.
    KidsShared,
    /// A field lies deeper than [`FIELD_DEPTH`](crate::FIELD_DEPTH); it and
    /// its descendants are left out.
    TooDeep,
    /// A terminal field, or one with a widget among its kids, has no `/FT`, its
    /// own or inherited, or one that names no field type.
    MissingFieldType,
    /// A field's `/Parent` is absent or doesn't name the field whose `/Kids`
    /// lists it.
    ParentMismatch,
    /// A field without `/Kids` at the top of the tree has no partial name
    /// (`/T`).
    MissingName,
    /// A widget annotation of a page the form was read with
    /// ([`Form::read_on`](crate::Form::read_on)) is no widget of a field
    /// `/Fields` reaches, told once for a widget that's listed more than once,
    /// and also of one [`Rules::Pdfium`](pdf_objects::pdf_tokenizer::Rules)
    /// adopts ([`Widget::is_adopted`](crate::Widget::is_adopted)).
    WidgetInNoField,
    /// A page's `/Annots`, an element of it, or what makes one a field's
    /// widget, doesn't read, for a reason that's its own (a cap, a bound, a
    /// filter the reader doesn't take). The form is read without it: a widget
    /// there is given no place, or, under
    /// [`Rules::Pdfium`](pdf_objects::pdf_tokenizer::Rules), may not be
    /// adopted ([`Form::read_on`](crate::Form::read_on)).
    AnnotUnread(Unreadable),
    /// An element of the form's `/CO` names no field of the form
    /// ([`Form::calculation_order`](crate::Form::calculation_order)); it is
    /// left out.
    CalculationNoField,
    /// Underlying departure reported by `pdf-annots` while a widget was read,
    /// or of an action of a field's, which is told as a widget's own is
    /// (`pdf_annots::Fault::Semantics`).
    Annot(pdf_annots::Fault),
    /// Underlying departure reported by `pdf-gfx` while a field's default
    /// appearance string (`/DA`), its own, inherited, or the form's, was
    /// parsed for a widget's appearance, with its byte offset in the string
    /// where it has one. A widget's own is parsed by `pdf-annots`, which tells
    /// what departs in it ([`Fault::Annot`]).
    DefaultAppearance(pdf_gfx::Fault),
    /// A text field has no `/DA`, its own, inherited, or the form's, or one
    /// with no `Tf`: its text is drawn in Helvetica at an automatic size, as
    /// PDFium draws it (ISO 32000-2 §12.7.4.3 requires one with a `Tf`). A
    /// widget's own `/DA` with no `Tf` is told by `pdf-annots` instead, once
    /// ([`Fault::Annot`], `pdf_annots::Fault::DefaultAppearance`).
    MissingDefaultAppearance,
    /// The default resources (`/DR /Font`) have no font dictionary by the name
    /// a `/DA` string gives; a standard 14 font chosen by that name draws the
    /// text instead, and the caller adds it to `/DR`.
    FontNotInResources,
    /// Underlying departure reported by `pdf-fonts` while a field's font was
    /// read from the default resources.
    Font(pdf_fonts::Fault),
    /// A pair of `/XFA`'s array, at this place among them, isn't a string and
    /// a stream, or is a last item with no pair; it's passed over
    /// ([`Packets::read`](crate::xfa::Packets::read)).
    #[cfg(feature = "xfa")]
    XfaPairSkipped(usize),
    /// The XFA has a second packet of this name; the first is read.
    #[cfg(feature = "xfa")]
    XfaPacketTwice(&'static str),
    /// Nothing of an XFA packet was read, for a reason of its own. (One with no
    /// stream is [`XfaPairSkipped`](Self::XfaPairSkipped), one whose stream
    /// doesn't decode [`DamagedObject`](Self::DamagedObject) or
    /// [`Undecoded`](Self::Undecoded), and one that stopped before the part
    /// began [`XfaStopped`](Self::XfaStopped).)
    #[cfg(feature = "xfa")]
    XfaUnread {
        /// The packet's name; none for the one stream that holds the whole.
        packet: Option<&'static str>,
        /// Why it wasn't read.
        why: crate::xfa::Unread,
    },
    /// The read of an XFA packet stopped; what came before is kept.
    #[cfg(feature = "xfa")]
    XfaStopped(crate::xfa::Stop),
    /// An attribute in an XFA packet doesn't read: it has no quotes or no
    /// value, or an entity that isn't known in one that's read. The element's
    /// others are read.
    #[cfg(feature = "xfa")]
    XfaAttribute,
    /// A value of the XFA's data, or a text its template gives for a field,
    /// holds a reference that stands for nothing known, or an `&` that starts
    /// none, so it isn't given.
    #[cfg(feature = "xfa")]
    XfaValue,
    /// An object of the XFA's template that's read, or a piece of one that is
    /// (its `bind` or its `items`, say), is based on a prototype (`use` or
    /// `usehref`), which isn't followed: what it has from there, fields among
    /// it, isn't read.
    #[cfg(feature = "xfa")]
    XfaPrototype,
}

impl From<pdf_annots::Fault> for Fault {
    fn from(value: pdf_annots::Fault) -> Self {
        Self::Annot(value)
    }
}

impl From<pdf_fonts::Fault> for Fault {
    fn from(value: pdf_fonts::Fault) -> Self {
        Self::Font(value)
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReferenceLoop => f.write_str("indirect reference loop"),
            Self::DamagedObject(id) => write!(f, "object {id} is damaged"),
            Self::Undecoded(id) => write!(f, "object {id}'s data is through a filter not decoded"),
            Self::WrongType { key } => write!(f, "form /{key} has an unexpected value type"),
            Self::FieldNotDict => f.write_str("a field entry is not a dictionary"),
            Self::DirectField => f.write_str("a field is a direct dictionary"),
            Self::FieldLoop(id) => write!(f, "field {id} is reached more than once"),
            Self::KidsShared => f.write_str("a field's /Kids is another field's too"),
            Self::TooDeep => f.write_str("the field tree is deeper than the depth limit"),
            Self::MissingFieldType => f.write_str("a field has no field type"),
            Self::ParentMismatch => f.write_str("a field's /Parent doesn't name its parent"),
            Self::MissingName => f.write_str("a top-level field has no partial name"),
            Self::WidgetInNoField => {
                f.write_str("a page's widget is in no field the form's /Fields reaches")
            }
            Self::AnnotUnread(unread) => {
                write!(f, "a page's annotation is passed over: {unread}")
            }
            Self::CalculationNoField => {
                f.write_str("an element of the form's /CO names no field of the form")
            }
            Self::Annot(inner) => write!(f, "{inner}"),
            // Its `/DA` departures in `pdf_gfx::Fault`'s own words, as
            // `pdf-annots` words them in a widget's own.
            Self::DefaultAppearance(inner) => write!(f, "{inner}"),
            Self::MissingDefaultAppearance => {
                f.write_str("a text field has no default appearance with a font")
            }
            Self::FontNotInResources => {
                f.write_str("the default resources have no font by the name /DA gives")
            }
            Self::Font(inner) => write!(f, "{inner}"),
            #[cfg(feature = "xfa")]
            Self::XfaPairSkipped(index) => {
                write!(f, "pair {index} of /XFA is not a name and a stream")
            }
            #[cfg(feature = "xfa")]
            Self::XfaPacketTwice(packet) => write!(f, "/XFA has more than one {packet} packet"),
            #[cfg(feature = "xfa")]
            Self::XfaUnread {
                packet: Some(packet),
                why,
            } => write!(f, "/XFA's {packet} packet isn't read: {why}"),
            #[cfg(feature = "xfa")]
            Self::XfaUnread { packet: None, why } => write!(f, "/XFA isn't read: {why}"),
            #[cfg(feature = "xfa")]
            Self::XfaStopped(stop) => write!(f, "{stop}"),
            #[cfg(feature = "xfa")]
            Self::XfaAttribute => f.write_str("an attribute in an XFA packet doesn't read"),
            #[cfg(feature = "xfa")]
            Self::XfaValue => f.write_str("a text of the XFA holds a reference to nothing known"),
            #[cfg(feature = "xfa")]
            Self::XfaPrototype => {
                f.write_str("an object of the XFA's template is based on a prototype, not read")
            }
        }
    }
}
