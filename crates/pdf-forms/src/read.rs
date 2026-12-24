//! Internal object-following and typed dictionary-entry helpers.

use std::borrow::Cow;

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink, map_sink};
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Span, Unreadable, Why, text};

use crate::error::Error;
use crate::fault::Fault;

/// An array reached through an entry, with the object it was read within.
pub(crate) type ArrayAt<'o> = (&'o [Object], Option<ObjectId>);
/// A dictionary reached through an entry, with its own number when indirect.
pub(crate) type DictAt<'o> = (&'o Dict, Option<ObjectId>);
/// An object reached through an entry, with the object it was read within.
pub(crate) type EntryAt<'o> = (&'o Object, Option<ObjectId>);

/// What a fault of `pdf_objects::access` is told as here, where a read of an
/// entry or of an element of one meets it: a damaged object as
/// [`Fault::DamagedObject`], a loop of references as [`Fault::ReferenceLoop`],
/// and a value that is no value of the type read (another type; a reference
/// to a reference, where the rules follow one; an integer past 32 bits; a
/// stream where a dictionary is read) as `wrong`, the reader's own kind of
/// fault for the entry, or nothing where `wrong` is none, the reader telling
/// its own. Every read of the crate tells `access`' faults through it.
pub(crate) fn told(fault: access::Fault, wrong: Option<&Fault>) -> Option<Fault> {
    match fault {
        access::Fault::Damaged { id } => Some(Fault::DamagedObject(id)),
        access::Fault::Loop { .. } => Some(Fault::ReferenceLoop),
        access::Fault::Chained { .. }
        | access::Fault::WrongType
        | access::Fault::OutOfRange
        | access::Fault::StreamAsDict => wrong.cloned(),
        // A kind `access` gains is told nowhere until it's placed above,
        // which the test over every kind asks for.
        _ => None,
    }
}

/// `sink`, told `access`' faults as this crate's ([`told`]), each at the
/// place `access` gives it.
fn telling<S: Sink<Fault> + ?Sized>(
    sink: &mut S,
    wrong: Option<Fault>,
) -> impl Sink<access::Fault> + '_ {
    map_sink(sink, move |at, fault| {
        told(fault, wrong.as_ref()).map(|fault| (at, fault))
    })
}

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

    /// What `read` reads over the same objects and rules, within the same
    /// budget, telling nothing.
    ///
    /// The objects' lifetime is named, as Rust 1.92 otherwise takes `'o` to
    /// outlive every choice of it, `'static` among them.
    pub(crate) fn quietly<'q, T>(
        &'q mut self,
        read: impl FnOnce(&mut Reader<'_, &'q (dyn Resolve<'o> + 'q), ()>) -> T,
    ) -> T
    where
        'o: 'q,
    {
        read(&mut Reader {
            objects: &self.objects,
            rules: self.rules,
            budget: &mut *self.budget,
            sink: &mut (),
        })
    }

    /// Follows `value` through its references to what it names: `None` for
    /// `null`, a dangling reference, a damaged object, or a loop of
    /// references; a chain past `pdf_objects::limits::HOPS` is
    /// [`Error::Unreadable`]. The second value is the object the result was
    /// read within: its own number when it was reached by reference, else
    /// `within`. For a value a walk reads as a structure, under either
    /// rules; an entry of a type is read by its own reader.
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

    /// What `value`, an element of an array, is or names through one
    /// reference, as PDFium's `GetDirectObjectAt` gives it (`as of
    /// chromium/8152`), a reference to a reference given as one; `None` as
    /// [`reached`](Self::reached) has it.
    pub(crate) fn direct(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<(&'o Object, Option<ObjectId>)>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, None);
        let reached = access::direct_with(objects, value, within, &mut sink)?;
        Ok(reached
            .filter(|reached| !reached.object.is_null())
            .map(|reached| (reached.object, reached.owner)))
    }

    /// Follows `value` as [`reached`](Self::reached) does, but gives a `null`
    /// it comes to as the object it is: `None` for a dangling reference, a
    /// damaged object, or a loop of references alone.
    ///
    /// It's `pdf_objects::access::follow_with`, which says what doesn't read
    /// for a reason that's the caller's ([`Error::Unreadable`]), a chain past
    /// `pdf_objects::limits::HOPS` among them (`Why::Capped`), its faults
    /// told as this crate's ([`told`]).
    fn followed(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<access::Reached<'o>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, None);
        Ok(access::follow_with(objects, value, within, &mut sink)?)
    }

    /// The dictionary `value`, an element of an array in the object `within`,
    /// is or names, with its own number where a reference reached it: under
    /// [`Rules::Iso`] through its chain of references, under
    /// [`Rules::Pdfium`] through one, as `GetDictAt` reads an element (`as of
    /// chromium/8152`), though a stream is none here. Nothing is told of an
    /// element that's no dictionary.
    pub(crate) fn dict_element(
        &self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<DictAt<'o>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let reached = match self.rules {
            Rules::Iso => access::follow_with(objects, value, within, &mut ())?,
            _ => access::direct_with(objects, value, within, &mut ())?,
        };
        Ok(reached.and_then(|reached| {
            let dict = reached.object.as_dict()?;
            Some((dict, reached.owner.filter(|_| reached.hops > 0)))
        }))
    }

    /// `key`'s entry as the rules reach it (`access::entry_for_with`): under
    /// [`Rules::Iso`] through its chain of references, under
    /// [`Rules::Pdfium`] as `GetDirectObjectFor` holds it, one reference
    /// followed and a second held. `None` for `null`, as for an entry
    /// that's absent. For an entry of more than one type, matched by the
    /// caller.
    pub(crate) fn entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<EntryAt<'o>>, Error> {
        let wrong = Fault::WrongType { key };
        Ok(self
            .held(dict, within, key, Some(wrong))?
            .filter(|reached| !reached.object.is_null())
            .map(|reached| (reached.object, reached.owner)))
    }

    /// `key`'s entry as [`entry`](Self::entry) reaches it, a `null` held
    /// kept, a reference to a reference held told as `wrong`.
    fn held(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
        wrong: Option<Fault>,
    ) -> Result<Option<access::Reached<'o>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, wrong);
        Ok(access::entry_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            self.rules,
            &mut sink,
        )?)
    }

    /// A field's own `key`, an attribute its kids inherit where they have
    /// none, as the rules tell one held from one absent: under
    /// [`Rules::Iso`] the entry through its chain of references, `null` and
    /// what names no object absent (ISO 32000-2, §7.3.9); under
    /// [`Rules::Pdfium`] as PDFium's `GetFieldAttr` holds it (`as of
    /// chromium/8152`, `core/fpdfdoc/cpdf_formfield.cpp`), the entry as
    /// `GetDirectObjectFor` gives it, a `null` held among it, so the
    /// inheritance stops there. The attribute's value is read from what's
    /// held by the value forms (`int_of`, `bytes_of`, `name_of`, `flags_of`),
    /// which follow the one more reference PDFium's `GetString` and
    /// `GetInteger` follow from a reference held, so a reference held is
    /// told by them alone, where it leads to another.
    pub(crate) fn attribute(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<access::Reached<'o>>, Error> {
        let held = self.held(dict, within, key, None)?;
        Ok(match self.rules {
            Rules::Iso => held.filter(|held| !held.object.is_null()),
            _ => held,
        })
    }

    /// `key`'s entry as a dictionary (`access::dict_for_with`): under
    /// [`Rules::Pdfium`] as `GetDictFor` reads it, through two references
    /// and a stream's dictionary among them, a third told as the entry's
    /// wrong type. With its own number where a reference reached it.
    pub(crate) fn dict_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<DictAt<'o>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let found = {
            let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
            access::dict_for_with(objects, dict, within, key.as_bytes(), self.rules, &mut sink)?
        };
        // A dictionary held directly has no number of its own.
        let by_reference = dict
            .get(key.as_bytes())
            .is_some_and(|raw| raw.as_reference().is_some());
        Ok(found.map(|(dict, id)| (dict, id.filter(|_| by_reference))))
    }

    /// `key`'s entry as an array (`access::array_for_with`): under
    /// [`Rules::Pdfium`] as `GetArrayFor` reads it, through one reference.
    /// With the object it was read within; the array's own place isn't
    /// kept, as no fault here is told of the array as a whole.
    pub(crate) fn array_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<ArrayAt<'o>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        let found =
            access::array_for_with(objects, dict, within, key.as_bytes(), self.rules, &mut sink)?;
        Ok(found.map(|(items, owner, _)| (items, owner)))
    }

    /// What `held` holds of `key` as a name: under [`Rules::Iso`] a name
    /// (`access::name_of_with`); under [`Rules::Pdfium`] a name's or a
    /// string's bytes, through the one more reference a reference held
    /// follows, as `GetString` gives them (`access::string_of_with`). The
    /// text `GetString` makes of a number or a boolean names nothing a field
    /// is read for, so it's none here, told as [`Fault::WrongType`].
    pub(crate) fn name_of(
        &mut self,
        held: access::Reached<'o>,
        key: &'static str,
    ) -> Result<Option<&'o [u8]>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        let (value, within, rules) = (held.object, held.owner, self.rules);
        Ok(if rules == Rules::Iso {
            access::name_of_with(objects, value, within, rules, &mut sink)?
        } else {
            access::string_of_with(objects, value, within, rules, &mut sink)?
        })
    }

    /// `key`'s entry as a text string, decoded to be kept, its text charged
    /// to the budget's memory as [`decoded`](Self::decoded) does
    /// (`access::string_for_with`): under [`Rules::Iso`] a string through
    /// its chain of references; under [`Rules::Pdfium`] as
    /// `GetUnicodeTextFor` reads it, a string's or a name's text through one
    /// reference.
    pub(crate) fn text_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<String>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let bytes = {
            let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
            access::string_for_with(objects, dict, within, key.as_bytes(), self.rules, &mut sink)?
        };
        match bytes {
            Some(bytes) => Ok(Some(self.decoded(bytes)?)),
            None => Ok(None),
        }
    }

    /// `key`'s entry, a reference, read as PDFium's form loader copies a
    /// terminal field's `/T` in place before any name is asked (`as of
    /// chromium/8152`, `core/fpdfdoc/cpdf_interactiveform.cpp`,
    /// `AddTerminalField`, by `CloneDirectObject`): through its whole chain
    /// of references (`access::follow_with`), a string's text, and none for
    /// anything else, told as [`Fault::WrongType`].
    pub(crate) fn copied_text(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<String>, Error> {
        let Some(raw) = dict.get(key.as_bytes()) else {
            return Ok(None);
        };
        let Some(reached) = self.reached_at(raw, within)? else {
            return Ok(None);
        };
        let objects: &dyn Resolve<'o> = &self.objects;
        let bytes = {
            let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
            access::string_of_with(
                objects,
                reached.object,
                reached.owner,
                Rules::Iso,
                &mut sink,
            )?
        };
        match bytes {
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

    /// `key`'s entry as a byte string, as a default appearance string is
    /// read: under [`Rules::Iso`] a string through its chain of references
    /// (`access::string_for_with`); under [`Rules::Pdfium`] as
    /// `GetByteStringFor` reads it (`access::byte_string_for_with`), a
    /// name's bytes and a number's text among it.
    pub(crate) fn bytes_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<Cow<'o, [u8]>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        let (key, rules) = (key.as_bytes(), self.rules);
        Ok(if rules == Rules::Iso {
            access::string_for_with(objects, dict, within, key, rules, &mut sink)?
                .map(Cow::Borrowed)
        } else {
            access::byte_string_for_with(objects, dict, within, key, rules, &mut sink)?
        })
    }

    /// What `held` holds of `key` as [`bytes_entry`](Self::bytes_entry)
    /// reads an entry: under [`Rules::Pdfium`] as `GetString` reads it.
    pub(crate) fn bytes_of(
        &mut self,
        held: access::Reached<'o>,
        key: &'static str,
    ) -> Result<Option<Cow<'o, [u8]>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        let (value, within, rules) = (held.object, held.owner, self.rules);
        Ok(if rules == Rules::Iso {
            access::string_of_with(objects, value, within, rules, &mut sink)?.map(Cow::Borrowed)
        } else {
            access::byte_string_of_with(objects, value, within, rules, &mut sink)?
        })
    }

    /// `key`'s entry as a boolean (`access::bool_for_with`): under
    /// [`Rules::Pdfium`] as `GetBooleanFor` reads it, written in place.
    pub(crate) fn bool_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<bool>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        Ok(access::bool_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            self.rules,
            &mut sink,
        )?)
    }

    /// `key`'s entry as an integer of 32 bits (`access::integer_of_with`),
    /// none where it's absent: under [`Rules::Iso`] an integer through its
    /// chain of references, none past 32 bits; under [`Rules::Pdfium`] as
    /// `GetIntegerFor` reads it, always one where the entry is there (`0`
    /// for what gives none, a real cut toward zero, `true` 1).
    pub(crate) fn int_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<i32>, Error> {
        let Some(raw) = dict.get(key.as_bytes()) else {
            return Ok(None);
        };
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        Ok(access::integer_of_with(
            objects, raw, within, self.rules, &mut sink,
        )?)
    }

    /// What `held` holds of `key` as an integer, as
    /// [`int_entry`](Self::int_entry) reads an entry: under
    /// [`Rules::Pdfium`] as `GetInteger` reads it, through the one more
    /// reference a reference held follows, `0` for what holds no integer
    /// (a `null` held among it), told.
    pub(crate) fn int_of(
        &mut self,
        held: access::Reached<'o>,
        key: &'static str,
    ) -> Result<Option<i32>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        Ok(access::integer_of_with(
            objects,
            held.object,
            held.owner,
            self.rules,
            &mut sink,
        )?)
    }

    /// What `held` holds of `key` as a word of 32 flags: under
    /// [`Rules::Pdfium`] as `GetInteger` reads it
    /// ([`int_of`](Self::int_of)), its 32 bits, an integer past `i32::MAX`
    /// not told, as a word of flags written unsigned is held so, and one past
    /// `u32::MAX` 0; under [`Rules::Iso`] an integer
    /// (`access::i64_of_with`) from `i32::MIN` to `u32::MAX`, its 32 bits, a
    /// field's flags being an unsigned 32-bit integer (ISO 32000-2,
    /// §12.7.4.1), and none for one past them, told as [`Fault::WrongType`].
    pub(crate) fn flags_of(
        &mut self,
        held: access::Reached<'o>,
        key: &'static str,
    ) -> Result<Option<u32>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        if self.rules != Rules::Iso {
            let wrong = Fault::WrongType { key };
            let mut sink = map_sink(&mut *self.sink, |at, fault| match fault {
                access::Fault::OutOfRange => None,
                fault => told(fault, Some(&wrong)).map(|fault| (at, fault)),
            });
            let read =
                access::integer_of_with(objects, held.object, held.owner, self.rules, &mut sink)?;
            return Ok(read.map(|n| n as u32));
        }
        let read = {
            let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
            access::i64_of_with(objects, held.object, held.owner, self.rules, &mut sink)?
        };
        Ok(match read {
            Some(n) if (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&n) => {
                Some(access::pdfium_i32(n) as u32)
            }
            Some(_) => {
                self.say(held.owner, held.object.at(), Fault::WrongType { key });
                None
            }
            None => None,
        })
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
