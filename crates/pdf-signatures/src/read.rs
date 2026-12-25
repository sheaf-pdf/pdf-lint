//! Reading an entry through `pdf_objects::access`, telling one that's absent
//! from one that's there and doesn't read.

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Budget, WORK_BYTES};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Span, Unreadable, text};

use crate::error::Error;
use crate::fault::Fault;

/// A dictionary, with the number of the object it was read within: its own
/// where a reference reached it.
pub(crate) type DictAt<'o> = (&'o Dict, Option<ObjectId>);
/// An array's elements, with the object they were read within.
pub(crate) type ArrayAt<'o> = (&'o [Object], Option<ObjectId>);

/// What an entry gave. One that's there and doesn't read is never the same as
/// one that isn't: a signature permits nothing by the first, and what the
/// standard says by default by the second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Found<T> {
    /// No entry, `null`, or a reference to no object (ISO 32000-2, 7.3.9 and
    /// 7.3.10).
    Absent,
    /// An entry of another type, damaged, or in a loop of references.
    Unread,
    /// Its value.
    Read(T),
}

impl<T> Found<T> {
    pub(crate) fn ok(self) -> Option<T> {
        match self {
            Found::Read(value) => Some(value),
            Found::Absent | Found::Unread => None,
        }
    }

    /// Its value as `read` has it; what's absent, or doesn't read, stays so.
    pub(crate) fn try_map<U>(
        self,
        read: impl FnOnce(T) -> Result<U, Error>,
    ) -> Result<Found<U>, Error> {
        Ok(match self {
            Found::Read(value) => Found::Read(read(value)?),
            Found::Absent => Found::Absent,
            Found::Unread => Found::Unread,
        })
    }
}

/// `access`' faults told to `sink` as this crate's, one of the wrong type as
/// `wrong`, and whether any was, whatever the sink wants: what's read doesn't
/// depend on who listens.
pub(crate) struct Telling<'a, S: ?Sized> {
    sink: &'a mut S,
    wrong: Fault,
    pub(crate) told: bool,
}

impl<S: Sink<Fault> + ?Sized> Sink<access::Fault> for Telling<'_, S> {
    fn fault(&mut self, at: Place, fault: access::Fault) {
        self.told = true;
        if self.sink.wants() {
            self.sink.fault(at, told(fault, &self.wrong));
        }
    }
}

/// A fault of `access` as this crate's: every kind but a damaged object and a
/// loop is a value of another type than the one read, `wrong`.
fn told(fault: access::Fault, wrong: &Fault) -> Fault {
    match fault {
        access::Fault::Damaged { id } => Fault::DamagedObject(id),
        access::Fault::Loop { .. } => Fault::ReferenceLoop,
        _ => wrong.clone(),
    }
}

pub(crate) struct Reader<'s, R, S: ?Sized> {
    pub(crate) objects: R,
    /// How entries are read: the caller's, or ISO's for a key PDFium never
    /// reads ([`by_iso`](Self::by_iso)).
    pub(crate) rules: Rules,
    /// How a text string is decoded: the caller's whatever the key, as the
    /// form's names are.
    text: Rules,
    pub(crate) budget: &'s mut Budget,
    pub(crate) sink: &'s mut S,
}

impl<'s, 'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Reader<'s, R, S> {
    pub(crate) fn new(objects: R, rules: Rules, budget: &'s mut Budget, sink: &'s mut S) -> Self {
        Self {
            objects,
            rules,
            text: rules,
            budget,
            sink,
        }
    }

    /// Reads by [`Rules::Iso`] what no getter of PDFium's reads, as nothing
    /// says how it would.
    pub(crate) fn by_iso<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        let rules = std::mem::replace(&mut self.rules, Rules::Iso);
        let value = read(self);
        self.rules = rules;
        value
    }

    pub(crate) fn say(&mut self, within: Option<ObjectId>, span: Option<Span>, fault: Fault) {
        if self.sink.wants() {
            self.sink.fault(Place::new(within, span), fault);
        }
    }

    /// Charges looking `dict` through: a unit, and one each of its entries,
    /// as a key is found by going through them.
    pub(crate) fn open(&mut self, dict: &Dict) -> Result<(), Error> {
        Ok(self.budget.charge_work(1 + dict.len() as u64)?)
    }

    /// Whether `dict` has one of `keys` more than once, each that it has told
    /// ([`Fault::Twice`]): entries that say what a signature permits, whose
    /// value another reader may take to be the other.
    pub(crate) fn twice(
        &mut self,
        dict: &Dict,
        within: Option<ObjectId>,
        keys: &[&'static str],
    ) -> Result<bool, Error> {
        self.open(dict)?;
        let mut met = vec![false; keys.len()];
        let mut twice = false;
        for entry in dict.entries() {
            let Some(at) = (keys.iter()).position(|key| key.as_bytes() == entry.key()) else {
                continue;
            };
            if std::mem::replace(&mut met[at], true) {
                twice = true;
                let fault = Fault::Twice { key: keys[at] };
                self.say(within, entry.value().at(), fault);
            }
        }
        Ok(twice)
    }

    /// Reads `raw`, `key`'s value or an element of it, by `read`, which gives
    /// none for what's absent and for what doesn't read, telling a fault of
    /// the second alone.
    pub(crate) fn found<T>(
        &mut self,
        raw: &'o Object,
        within: Option<ObjectId>,
        key: &'static str,
        read: impl FnOnce(&dyn Resolve<'o>, Rules, &mut Telling<'_, S>) -> Result<Option<T>, Unreadable>,
    ) -> Result<Found<T>, Error> {
        if raw.is_null() {
            return Ok(Found::Absent);
        }
        let mut sink = Telling {
            sink: &mut *self.sink,
            wrong: Fault::WrongType { key },
            told: false,
        };
        let value = read(&self.objects, self.rules, &mut sink)?;
        let told = sink.told;
        Ok(match value {
            Some(value) => Found::Read(value),
            None if told => Found::Unread,
            None => {
                self.say(within, raw.at(), Fault::NamesNothing { key });
                Found::Absent
            }
        })
    }

    /// `value` as a dictionary (`access::dict_of_with`): under
    /// [`Rules::Pdfium`] as `GetDictFor` reads it.
    pub(crate) fn dict_of(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Found<DictAt<'o>>, Error> {
        self.found(value, within, key, |objects, rules, sink| {
            access::dict_of_with(objects, value, within, rules, sink)
        })
    }

    /// `key`'s entry as a dictionary ([`dict_of`](Self::dict_of)).
    pub(crate) fn dict(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Found<DictAt<'o>>, Error> {
        match dict.get(key) {
            Some(raw) => self.dict_of(raw, within, key),
            None => Ok(Found::Absent),
        }
    }

    /// `key`'s entry as an array (`access::array_of_with`): under
    /// [`Rules::Pdfium`] as `GetArrayFor` reads it. A unit of work is charged
    /// each element.
    pub(crate) fn array(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Found<ArrayAt<'o>>, Error> {
        let Some(raw) = dict.get(key) else {
            return Ok(Found::Absent);
        };
        let found = self.found(raw, within, key, |objects, rules, sink| {
            access::array_of_with(objects, raw, within, rules, sink)
        })?;
        found.try_map(|(items, owner, _)| {
            self.budget.charge_work(items.len() as u64)?;
            Ok((items, owner))
        })
    }

    /// `key`'s entry as a name (`access::name_of_with`): under
    /// [`Rules::Pdfium`] as `GetNameFor` reads it, written in place alone.
    pub(crate) fn name(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Found<&'o [u8]>, Error> {
        let Some(raw) = dict.get(key) else {
            return Ok(Found::Absent);
        };
        self.found(raw, within, key, |objects, rules, sink| {
            access::name_of_with(objects, raw, within, rules, sink)
        })
    }

    /// `key`'s entry as an integer of 32 bits (`access::integer_of_with`):
    /// under [`Rules::Pdfium`] as `GetIntegerFor` reads it.
    pub(crate) fn integer(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Found<i32>, Error> {
        let Some(raw) = dict.get(key) else {
            return Ok(Found::Absent);
        };
        self.found(raw, within, key, |objects, rules, sink| {
            access::integer_of_with(objects, raw, within, rules, sink)
        })
    }

    /// `key`'s entry as a number, whole or not (`access::number_of_with`).
    pub(crate) fn number(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Found<f64>, Error> {
        let Some(raw) = dict.get(key) else {
            return Ok(Found::Absent);
        };
        self.found(raw, within, key, |objects, rules, sink| {
            access::number_of_with(objects, raw, within, rules, sink)
        })
    }

    /// `value`'s bytes as a string (`access::string_of_with`): under
    /// [`Rules::Pdfium`] a name's too. An encrypted one is
    /// [`Error::Unreadable`], for the password it takes.
    pub(crate) fn string_of(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Found<&'o [u8]>, Error> {
        self.found(value, within, key, |objects, rules, sink| {
            access::string_of_with(objects, value, within, rules, sink)
        })
    }

    /// `value` as a text string, decoded to be kept (ISO 32000-2, 7.9.2.2):
    /// its bytes charged as work, its text as memory.
    pub(crate) fn text_of(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Found<String>, Error> {
        self.string_of(value, within, key)?.try_map(|bytes| {
            self.budget.charge_work(bytes.len() as u64 / WORK_BYTES)?;
            let text = text::decode_str(bytes, self.text);
            self.budget.charge_memory(text.len())?;
            Ok(text)
        })
    }

    /// `key`'s entry as a text string ([`text_of`](Self::text_of)).
    pub(crate) fn text(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Found<String>, Error> {
        match dict.get(key) {
            Some(raw) => self.text_of(raw, within, key),
            None => Ok(Found::Absent),
        }
    }
}
