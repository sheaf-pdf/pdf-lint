//! Internal object-following and typed dictionary-entry helpers.

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink, map_sink};
use pdf_objects::limits::{Budget, HOPS};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Span, Str, Unreadable, Value, Why, text};

use crate::error::Error;
use crate::fault::Fault;

/// An array reached through an entry, with the object it was read within.
pub(crate) type ArrayAt<'o> = (&'o [Object], Option<ObjectId>);
/// A dictionary reached through an entry, with its own number when indirect.
pub(crate) type DictAt<'o> = (&'o Dict, Option<ObjectId>);
/// An object reached through an entry, with the object it was read within.
pub(crate) type EntryAt<'o> = (&'o Object, Option<ObjectId>);

pub(crate) struct Reader<'s, R, S: ?Sized> {
    pub(crate) objects: R,
    pub(crate) rules: Rules,
    pub(crate) budget: &'s mut Budget,
    pub(crate) sink: &'s mut S,
}

impl<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Reader<'_, R, S> {
    #[inline]
    pub(crate) fn say(&mut self, within: Option<ObjectId>, span: Option<Span>, fault: Fault) {
        if self.sink.wants() {
            self.sink.fault(Place::new(within, span), fault);
        }
    }

    /// Follows `value` through its references to what it names: `None` for
    /// `null`, a dangling reference, a damaged object, or a loop of
    /// references; a chain past `pdf_objects::limits::HOPS` is
    /// [`Error::Unreadable`]. The second value is the object the result was
    /// read within: its own number when it was reached by reference, else
    /// `within`.
    pub(crate) fn reached(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<(&'o Object, Option<ObjectId>)>, Error> {
        let reached = self.reached_at(value, within)?;
        Ok(reached.map(|reached| (reached.object, reached.owner)))
    }

    /// Follows `value` as [`reached`](Self::reached) does, saying how many
    /// references it followed too.
    pub(crate) fn reached_at(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<access::Reached<'o>>, Error> {
        let reached = self.followed(value, within)?;
        Ok(reached.filter(|reached| !reached.object.is_null()))
    }

    /// Follows `value` as [`reached`](Self::reached) does, but gives a `null`
    /// it comes to as the object it is: `None` for a dangling reference, a
    /// damaged object, or a loop of references alone.
    ///
    /// It's `pdf_objects::access::follow_with`, which says what doesn't read
    /// for a reason that's the caller's ([`Error::Unreadable`]), a chain past
    /// `pdf_objects::limits::HOPS` among them (`Why::Capped`), its faults
    /// told as this crate's, where `value` is: a damaged object as
    /// [`Fault::DamagedObject`], a loop as [`Fault::ReferenceLoop`].
    fn followed(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<access::Reached<'o>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let here = Place::new(within, value.at());
        let mut told = map_sink(&mut *self.sink, |_, fault| match fault {
            access::Fault::Damaged { id } => Some((here, Fault::DamagedObject(id))),
            access::Fault::Loop { .. } => Some((here, Fault::ReferenceLoop)),
            _ => None,
        });
        // A value goes through `HOPS - 1` references at most to its object.
        Ok(access::follow_with(
            objects,
            value,
            within,
            HOPS - 1,
            &mut told,
        )?)
    }

    pub(crate) fn entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<(&'o Object, Option<ObjectId>)>, Error> {
        match dict.get(key.as_bytes()) {
            Some(raw) => self.reached(raw, within),
            None => Ok(None),
        }
    }

    pub(crate) fn dict_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<DictAt<'o>>, Error> {
        let Some((obj, id)) = self.entry(dict, within, key)? else {
            return Ok(None);
        };
        // A dictionary held directly has no number of its own.
        let own = dict
            .get(key.as_bytes())
            .is_some_and(|raw| raw.as_reference().is_some())
            .then_some(id)
            .flatten();
        match obj.as_dict() {
            Some(d) => Ok(Some((d, own))),
            None => {
                self.say(id, obj.at(), Fault::WrongType { key });
                Ok(None)
            }
        }
    }

    pub(crate) fn array_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<ArrayAt<'o>>, Error> {
        let Some((obj, id)) = self.entry(dict, within, key)? else {
            return Ok(None);
        };
        match obj.as_array() {
            Some(arr) => Ok(Some((arr, id))),
            None => {
                self.say(id, obj.at(), Fault::WrongType { key });
                Ok(None)
            }
        }
    }

    pub(crate) fn name_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<&'o [u8]>, Error> {
        let Some((obj, id)) = self.entry(dict, within, key)? else {
            return Ok(None);
        };
        match obj.as_name() {
            Some(name) => Ok(Some(name)),
            None => {
                self.say(id, obj.at(), Fault::WrongType { key });
                Ok(None)
            }
        }
    }

    /// A text string entry, decoded to be kept: what it decodes to is
    /// charged to the budget's memory, as [`decoded`](Self::decoded) does.
    pub(crate) fn text_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<String>, Error> {
        match self.bytes_entry(dict, within, key)? {
            Some(bytes) => Ok(Some(self.decoded(bytes)?)),
            None => Ok(None),
        }
    }

    /// The text string `bytes` decoded to be kept, its text charged to the
    /// budget's memory: a string many items or fields reach by reference is
    /// decoded and kept once for each, so what's kept is charged as each is
    /// decoded, not as the file holds it.
    pub(crate) fn decoded(&mut self, bytes: &[u8]) -> Result<String, Error> {
        let text = text::decode_str(bytes, self.rules);
        self.budget.charge_memory(text.len())?;
        Ok(text)
    }

    pub(crate) fn bytes_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<&'o [u8]>, Error> {
        let Some((obj, id)) = self.entry(dict, within, key)? else {
            return Ok(None);
        };
        match obj.value() {
            Value::String(Str::Bytes(bytes), _) => Ok(Some(bytes.as_slice())),
            Value::String(Str::Encrypted(_), _) => Err(locked_string(id, key)),
            _ => {
                self.say(id, obj.at(), Fault::WrongType { key });
                Ok(None)
            }
        }
    }

    pub(crate) fn bool_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<bool>, Error> {
        let Some((obj, id)) = self.entry(dict, within, key)? else {
            return Ok(None);
        };
        match obj.as_bool() {
            Some(b) => Ok(Some(b)),
            None => {
                self.say(id, obj.at(), Fault::WrongType { key });
                Ok(None)
            }
        }
    }

    /// An integer entry. Under [`Rules::Pdfium`] a finite real is taken too,
    /// truncated, as PDFium reads it; either way a real is a
    /// [`Fault::WrongType`].
    pub(crate) fn int_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<i64>, Error> {
        Ok(self.held_int_entry(dict, within, key)?.flatten())
    }

    /// An integer entry as [`int_entry`](Self::int_entry) reads it, told
    /// apart from one that reaches no object: `None` where the entry is
    /// absent or reaches no object (a reference to none, or to a damaged one,
    /// or a chain past `pdf_objects::limits::HOPS`), `Some(None)` where it reaches
    /// `null`, held directly or by the object a reference names, or an object
    /// that gives no integer.
    pub(crate) fn held_int_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<Option<i64>>, Error> {
        let Some(raw) = dict.get(key.as_bytes()) else {
            return Ok(None);
        };
        let Some(access::Reached {
            object: obj,
            owner: id,
            ..
        }) = self.followed(raw, within)?
        else {
            return Ok(None);
        };
        if obj.is_null() {
            return Ok(Some(None));
        }
        if let Some(n) = obj.as_integer() {
            return Ok(Some(Some(n)));
        }
        self.say(id, obj.at(), Fault::WrongType { key });
        match obj.as_number() {
            Some(v) if self.rules == Rules::Pdfium && v.is_finite() => Ok(Some(Some(v as i64))),
            _ => Ok(Some(None)),
        }
    }
}

pub(crate) fn locked_string(id: Option<ObjectId>, key: &str) -> Error {
    let id = id.unwrap_or(ObjectId::new(0, 0));
    Error::Unreadable(Unreadable::new(
        id,
        Why::Locked,
        format!("{id} R holds /{key} as ciphertext: it takes a password"),
    ))
}
