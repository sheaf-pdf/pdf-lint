//! Whether a field of the AcroForm and the XFA's copy of it hold the same.

use std::fmt;

use pdf_objects::limits::{Budget, BudgetExhausted, WORK_BYTES};

use super::template::{XfaField, XfaFieldKind};
use super::{Found, NoValue, Part, Xfa, XfaValue};
use crate::error::Error;
use crate::field::{Field, FieldKind, FieldValue};
use crate::form::Form;

/// Whether the two copies of a field's value agree
/// ([`Xfa::compare`](super::Xfa::compare)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Agreement {
    /// They're the same.
    Same,
    /// They aren't.
    Differs,
    /// It can't be told, and why.
    Untold(Untold),
}

/// Why it can't be told whether the two copies of a field's value agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Untold {
    /// None of the template was read
    /// ([`Part::Unread`](super::Part::Unread)), so whether it has the field
    /// isn't known.
    NoTemplate,
    /// The AcroForm's field has no place in the template: it's of a row, say,
    /// that the form has more of than the template
    /// ([`Found::OtherInstance`](super::Found::OtherInstance)), or that the
    /// template has several of.
    OtherInstance,
    /// Something before the field in the template, or that it's in, may be in
    /// the form more than once, or not at all, or binds in a way that isn't
    /// wholly known: so a field of its name may be another, or its value
    /// another's.
    AfterRepeat,
    /// The XFA has no value for it that's known.
    NoValue(NoValue),
    /// They differ as written, and the field has a picture, which may have one
    /// of them written another way.
    Formatted,
    /// They differ as written, and the data's is rich text, whose paragraphs
    /// and the white space between them the AcroForm's has otherwise.
    RichText,
    /// They differ as written, and there may be more to the field than was
    /// read: it's based on a prototype, or may be by an attribute that doesn't
    /// read, or the read of the template stopped in it.
    PartlyRead,
    /// They're a button's, and which state one of them is of isn't known: no
    /// item of the template's has its name, or the AcroForm's is a place in the
    /// button's `/Opt`.
    State,
    /// They aren't of kinds that are compared: a signature, a push button, a
    /// list of items, a value in a stream, a `/V` that comes to no value,
    /// though it be by a reference to no object, or a button where the other
    /// has a text.
    Kind,
}

impl fmt::Display for Untold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoTemplate => "the XFA's template wasn't read",
            Self::OtherInstance => "the template doesn't have the field at its own place",
            Self::AfterRepeat => "what comes before the field may repeat, or bind otherwise",
            Self::NoValue(why) => return why.fmt(f),
            Self::Formatted => "the values differ and the field has a picture",
            Self::RichText => "the values differ and the data's is rich text",
            Self::PartlyRead => "the values differ and the field wasn't wholly read",
            Self::State => "the button's state isn't known",
            Self::Kind => "the values aren't of kinds that are compared",
        })
    }
}

impl Xfa<'_> {
    /// Whether the field at `index` in `form`'s fields
    /// ([`Form::fields`](crate::Form::fields)), the AcroForm's, has the value
    /// the XFA's data has for it ([`value`](Self::value)); none where `form`
    /// has no such field, or the template, read whole or not there, has none
    /// of its name ([`find`](Self::find)). Of a template that wasn't read, or
    /// not to its end, that's [`Untold::NoTemplate`] or
    /// [`NoValue::Stopped`], and of one with several of the name without its
    /// places [`Untold::OtherInstance`].
    ///
    /// A text, or a choice, is compared as written, but for how its lines end;
    /// no `/V` is an empty value. A check box, whose AcroForm may call its on
    /// state otherwise than the data does, is compared by whether it's on, as
    /// far as its template's items say; and a set of radio buttons by which is
    /// on, where both name one of its items. Wherever that doesn't settle it,
    /// it's [`Agreement::Untold`], never [`Differs`](Agreement::Differs).
    ///
    /// That they're the [`Same`](Agreement::Same) says nothing of what a viewer
    /// shows, or a signer saw: no script is run, nor is a picture applied, and
    /// a field's appearance may be of neither value.
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where `budget` runs out: the AcroForm's name is made to
    /// look the field up by, and it and the values are work, a unit each 64
    /// bytes, as are the items gone through.
    pub fn compare(
        &self,
        form: &Form<'_>,
        index: usize,
        budget: &mut Budget,
    ) -> Result<Option<Agreement>, Error> {
        let Some(field) = form.fields().get(index) else {
            return Ok(None);
        };
        // The name's length, and whether there's a `/V`, which a field may
        // inherit.
        let (mut length, mut has_value) = (0, false);
        let mut at = Some(index);
        while let Some(field) = at.and_then(|at| form.fields().get(at)) {
            budget.charge_work(1)?;
            length += field.partial_name().map_or(0, |name| name.len() + 1);
            has_value |= field.dict().get("V").is_some_and(|value| !value.is_null());
            at = field.parent();
        }
        charge(length, budget)?;
        budget.charge_memory(length)?;
        let found =
            (form.full_name(index)).map(|name| self.find(&name).ok_or_else(|| self.lacks(&name)));
        budget.release_memory(length);
        let at = match found {
            None => return Ok(None),
            Some(Err(why)) => return Ok(why.map(Agreement::Untold)),
            Some(Ok(Found::OtherInstance(_))) => {
                return Ok(Some(Agreement::Untold(Untold::OtherInstance)));
            }
            Some(Ok(Found::Exact(at))) => at,
        };
        if self.values[at].unsure {
            return Ok(Some(Agreement::Untold(Untold::AfterRepeat)));
        }
        let value = match field.value() {
            // One that doesn't read isn't none.
            None if has_value => Err(Untold::Kind),
            None => Ok(""),
            Some(FieldValue::Text(text)) => Ok(&**text),
            // A name's bytes are told as they are.
            Some(FieldValue::State(name)) => std::str::from_utf8(name).map_err(|_| Untold::State),
            Some(FieldValue::Items(_) | FieldValue::Dict(..) | FieldValue::Stream(_)) => {
                Err(Untold::Kind)
            }
        };
        let data = match self.value(at) {
            None => return Ok(None),
            Some(XfaValue::None(why)) => {
                return Ok(Some(Agreement::Untold(Untold::NoValue(why))));
            }
            Some(XfaValue::Text(text)) => Ok(text),
            Some(XfaValue::List(_)) => Err(Untold::Kind),
        };
        let (value, data) = match (value, data) {
            (Ok(value), Ok(data)) => (value, data),
            (Err(why), _) | (_, Err(why)) => return Ok(Some(Agreement::Untold(why))),
        };
        charge(value.len() + data.len(), budget)?;
        let node = self.values[at].node.ok();
        let is_rich = node.is_some_and(|node| self.data.kept()[node as usize].rich);
        let of = (&self.fields()[at], is_rich);
        let told = agree(field, of, value, data, budget)?;
        Ok(Some(told.map_or_else(
            Agreement::Untold,
            |same| match same {
                true => Agreement::Same,
                false => Agreement::Differs,
            },
        )))
    }

    /// Why it isn't known whether the template has a field of the full name
    /// `name`, which none is found by; none where it has none.
    fn lacks(&self, name: &str) -> Option<Untold> {
        if self.fields.is_holders(name) {
            return None;
        }
        if self.fields.is_several(name) {
            return Some(Untold::OtherInstance);
        }
        match self.template {
            Part::Absent | Part::Read { stopped: None } => None,
            Part::Unread(_) => Some(Untold::NoTemplate),
            Part::Read { stopped: Some(_) } => Some(Untold::NoValue(NoValue::Stopped)),
        }
    }
}

/// Whether `value`, the AcroForm's for `field`, and `data`, the XFA's for the
/// template's field `of`, are the same; and whether the data's is rich text.
fn agree(
    field: &Field<'_>,
    (of, is_rich): (&XfaField, bool),
    value: &str,
    data: &str,
    budget: &mut Budget,
) -> Result<Result<bool, Untold>, BudgetExhausted> {
    let is_state = matches!(field.value(), Some(FieldValue::State(_)));
    let kind = match (field.kind(), of.kind()) {
        (Some(FieldKind::CheckBox | FieldKind::Radio), kind) => kind,
        (Some(FieldKind::Text | FieldKind::Combo | FieldKind::List), XfaFieldKind::Field)
            if !is_state =>
        {
            return Ok(match lines(value).eq(lines(data)) {
                true => Ok(true),
                false if of.is_pictured() => Err(Untold::Formatted),
                false if is_rich => Err(Untold::RichText),
                false if of.is_partly_read() => Err(Untold::PartlyRead),
                false => Ok(false),
            });
        }
        _ => return Ok(Err(Untold::Kind)),
    };
    let is_off = matches!(value, "" | "Off");
    // With an `/Opt`, the name of one that's on is a place in it, and not the
    // button's value (ISO 32000-2, 12.7.5.2.3).
    if !is_off && (field.options.own.is_some() || field.options.entry.is_some()) {
        return Ok(Err(Untold::State));
    }
    // Which of the items each is, counted from 1, and 0 for off, which an
    // empty one is whatever they are.
    let (mut of_value, mut of_data) = (None, None);
    for (item, at) in of.items().iter().zip(1_u32..) {
        charge(item.len(), budget)?;
        of_value = of_value.or((**item == *value).then_some(at));
        of_data = of_data.or((**item == *data).then_some(at));
    }
    // A check box's second item, and its third, aren't on.
    let state = |at: Option<u32>| match kind {
        XfaFieldKind::Field => at.map(|at| u32::from(at == 1)),
        XfaFieldKind::ExclGroup => at,
    };
    let of_value = if is_off { Some(0) } else { state(of_value) };
    let of_data = if data.is_empty() {
        Some(0)
    } else {
        state(of_data)
    };
    Ok(match (of_value, of_data) {
        (Some(value), Some(data)) if value == data => Ok(true),
        (Some(_), Some(_)) if is_rich => Err(Untold::RichText),
        // A button read in part may have a state of either's name.
        (Some(_), Some(_)) if of.is_partly_read() => Err(Untold::PartlyRead),
        (Some(_), Some(_)) => Ok(false),
        _ if value == data => Ok(true),
        _ => Err(Untold::State),
    })
}

/// The characters of `text`, each end of a line one line feed.
fn lines(text: &str) -> impl Iterator<Item = char> {
    let mut was_return = false;
    text.chars().filter_map(move |c| {
        let is_second = std::mem::replace(&mut was_return, c == '\r') && c == '\n';
        (!is_second).then_some(if c == '\r' { '\n' } else { c })
    })
}

/// Charges a pass over `length` bytes.
fn charge(length: usize, budget: &mut Budget) -> Result<(), BudgetExhausted> {
    budget.charge_work(1 + length as u64 / WORK_BYTES)
}
