//! Finding a file's signatures: its form's fields, and `/Perms`.

use std::collections::HashMap;
use std::fmt;

use pdf_forms::{FieldType, FieldValue, Form};
use pdf_objects::fault::Sink;
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Value, access};

use crate::error::Error;
use crate::fault::Fault;
use crate::read::{DictAt, Found, Reader};
use crate::signature::{SigDict, Signature};

/// `/SigFlags`' bit 1: the form has a signature field (ISO 32000-2, Table
/// 225).
const SIGNATURES_EXIST: u32 = 1;

/// A file's signatures, as one revision of it has them.
///
/// `Debug` prints counts.
#[derive(Clone)]
pub struct Signatures<'o> {
    signed: Vec<Signature<'o>>,
    usage_rights: Option<Signature<'o>>,
    missing: bool,
}

impl<'o> Signatures<'o> {
    /// Reads the signatures of the document `catalog` is the catalog of, from
    /// `form`, its form already read by the same `rules`, none where it has
    /// none.
    ///
    /// They're the form's signature fields that have a value, their own or
    /// inherited, in the order of its fields; then a certification `/Perms
    /// /DocMDP` names and no field holds. A field on a page and in no
    /// `/Fields` is found where the form was read with its pages by
    /// [`Rules::Pdfium`], which makes it the form's
    /// ([`Form::read_on`]); by [`Rules::Iso`] it's no field of the form, and
    /// that read tells it.
    ///
    /// A value that's there and doesn't read is a signature all the same,
    /// told as [`Fault::UnreadableSignature`]. `null`, or a reference to no
    /// object, is none; and so is an empty string, which some forms' root
    /// passes down to all its fields, those never signed among them.
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where the fields, or what their dictionaries hold,
    /// are past what's left of the budget; and [`Error::Unreadable`] where an
    /// object doesn't read for a reason that's the caller's: a file that
    /// takes a password isn't one with no signature.
    pub fn read<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        objects: R,
        catalog: &'o Dict,
        form: Option<&Form<'o>>,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Self, Error> {
        let mut finder = Finder {
            reader: Reader::new(objects, rules, budget, sink),
            form,
            climbed: HashMap::new(),
            dicts: HashMap::new(),
            signed: Vec::new(),
        };
        finder.reader.open(catalog)?;
        finder.fields()?;
        let usage_rights = finder.perms(catalog)?;
        let missing = finder.signed.is_empty() && finder.said(catalog)?;
        if missing {
            finder.reader.say(None, None, Fault::MissingSignatures);
        }
        Ok(Self {
            signed: finder.signed,
            usage_rights,
            missing,
        })
    }

    /// The signatures: the fields' in the order of the form's fields, then a
    /// certification no field holds.
    #[must_use]
    pub fn signed(&self) -> &[Signature<'o>] {
        &self.signed
    }

    /// The usage rights signature (`/Perms /UR3`, or the older `/UR`), which
    /// no field holds (ISO 32000-2, 12.8.2.3; deprecated in PDF 2.0).
    #[must_use]
    pub const fn usage_rights(&self) -> Option<&Signature<'o>> {
        self.usage_rights.as_ref()
    }

    /// Whether the file says it has signatures and none was found: the form's
    /// `/SigFlags` says it has a signature field and it has none, or its
    /// `/AcroForm` is there and gave no form. So a file whose form is damaged,
    /// or cut off by a limit, isn't taken for one that was never signed.
    #[must_use]
    pub const fn missing(&self) -> bool {
        self.missing
    }
}

impl fmt::Debug for Signatures<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signatures")
            .field("signed", &self.signed.len())
            .field("usage_rights", &self.usage_rights.is_some())
            .field("missing", &self.missing)
            .finish()
    }
}

/// What an entry that's to be a signature dictionary is.
#[derive(Clone, Copy)]
enum Held<'o> {
    /// No entry, or a reference to no object.
    Nothing,
    /// `null`, or a reference to it.
    Null,
    /// An empty string, with the object it names. In a field's `/V` it's a
    /// value that signs nothing.
    Empty(Option<ObjectId>),
    /// Something else, and no dictionary that reads, with the object it names.
    Unreadable(Option<ObjectId>),
    /// A dictionary, with its number where a reference reached it.
    Dict(&'o Dict, Option<ObjectId>),
}

struct Finder<'a, 's, 'o, R, S: ?Sized> {
    reader: Reader<'s, R, S>,
    form: Option<&'a Form<'o>>,
    /// What the nearest `/V` over each field gone through is, by the field's
    /// index, and the field that has it, so a deep tree is climbed once.
    climbed: HashMap<usize, (Held<'o>, Option<usize>)>,
    /// Each signature dictionary read, by where it is, so one that many
    /// fields hold is read once.
    dicts: HashMap<*const Dict, SigDict<'o>>,
    signed: Vec<Signature<'o>>,
}

impl<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Finder<'_, '_, 'o, R, S> {
    /// Lists the signature fields that have a value.
    fn fields(&mut self) -> Result<(), Error> {
        let Some(form) = self.form else {
            return Ok(());
        };
        self.reader.budget.charge_work(form.fields().len() as u64)?;
        for (index, field) in form.fields().iter().enumerate() {
            if field.field_type() != Some(FieldType::Signature) {
                continue;
            }
            // The entry itself is looked at, as the form gives no value, or an
            // ancestor's, where the field's own is damaged or no dictionary.
            // What the form inherited from over the fields it lists is its
            // value alone.
            let (held, holder) = self.held(form, index)?;
            let held = match (held, field.value()) {
                (Held::Unreadable(id), _) => Held::Unreadable(id),
                (_, Some(FieldValue::Dict(dict, id))) => Held::Dict(dict, *id),
                (Held::Dict(_, id), _) => Held::Unreadable(id),
                (Held::Empty(_), _) => continue,
                (_, Some(_)) => Held::Unreadable(None),
                (Held::Nothing | Held::Null, None) => continue,
            };
            let over = holder.filter(|&over| over != index);
            let over = over.and_then(|over| form.fields().get(over));
            let holders = [Some(field), over].map(|field| Some((field?.dict(), field?.id())));
            self.list(Some(index), holders, held, false)?;
        }
        Ok(())
    }

    /// What field `index` holds as its `/V`: its own, or the nearest
    /// ancestor's. By ISO's rules `null` is no entry (7.3.9), and by PDFium's
    /// it's one with no value, which stops the inheritance.
    /// With the field that has it.
    fn held(&mut self, form: &Form<'o>, index: usize) -> Result<(Held<'o>, Option<usize>), Error> {
        let mut path = Vec::new();
        let mut at = Some(index);
        let held = loop {
            let Some(node) = at else {
                break (Held::Nothing, None);
            };
            if let Some(&held) = self.climbed.get(&node) {
                break held;
            }
            let Some(field) = form.fields().get(node) else {
                break (Held::Nothing, None);
            };
            let entry = size_of::<(usize, (Held<'_>, Option<usize>))>();
            self.reader.budget.charge_memory(entry)?;
            // Marked as it's come to, should the parents loop.
            self.climbed.insert(node, (Held::Nothing, None));
            path.push(node);
            self.reader.open(field.dict())?;
            if let Some(raw) = field.dict().get("V") {
                match self.signature(raw, field.id(), "V")? {
                    Held::Nothing => {}
                    Held::Null if self.reader.rules == Rules::Iso => {}
                    held => break (held, Some(node)),
                }
            }
            at = field.parent();
        };
        for node in path {
            self.climbed.insert(node, held);
        }
        Ok(held)
    }

    /// What `raw`, `key`'s value in the object `within`, holds where a
    /// signature dictionary belongs.
    fn signature(
        &mut self,
        raw: &'o Object,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Held<'o>, Error> {
        if raw.is_null() {
            return Ok(Held::Null);
        }
        let found = self
            .reader
            .found(raw, within, key, |objects, rules, sink| {
                match rules {
                    Rules::Iso => access::follow_with(objects, raw, within, sink),
                    // As the form holds a field's value: one reference followed.
                    _ => access::direct_with(objects, raw, within, sink),
                }
            })?;
        let reached = match found {
            Found::Absent => return Ok(Held::Nothing),
            Found::Unread => return Ok(Held::Unreadable(raw.as_reference())),
            Found::Read(reached) => reached,
        };
        Ok(match reached.object.value() {
            Value::Dict(dict) => Held::Dict(dict, reached.owner.filter(|_| reached.hops > 0)),
            Value::Null => Held::Null,
            _ => {
                let fault = Fault::WrongType { key };
                self.reader.say(reached.owner, reached.object.at(), fault);
                let id = raw.as_reference();
                match reached.object.as_bytes() {
                    Some([]) => Held::Empty(id),
                    _ => Held::Unreadable(id),
                }
            }
        })
    }

    /// What `raw`, `/Perms`' `key`, names ([`signature`](Self::signature)):
    /// by ISO's rules, as PDFium reads no `/Perms`. Nothing passes an empty
    /// string down to it, so one there is a signature that doesn't read.
    fn named(
        &mut self,
        raw: &'o Object,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Held<'o>, Error> {
        let rules = std::mem::replace(&mut self.reader.rules, Rules::Iso);
        let held = self.signature(raw, within, key);
        self.reader.rules = rules;
        Ok(match held? {
            Held::Empty(id) => Held::Unreadable(id),
            held => held,
        })
    }

    /// The signature `held` is at `field`, where it's one.
    fn made(
        &mut self,
        field: Option<usize>,
        holders: [Option<DictAt<'o>>; 2],
        held: Held<'o>,
        certifies: bool,
    ) -> Result<Option<Signature<'o>>, Error> {
        let field_id = holders[0].and_then(|(_, id)| id);
        let (read, id) = match held {
            Held::Nothing | Held::Null | Held::Empty(_) => return Ok(None),
            Held::Unreadable(id) => {
                let at = field_id.or(id);
                self.reader.say(at, None, Fault::UnreadableSignature);
                (None, id)
            }
            Held::Dict(dict, id) => {
                let key = std::ptr::from_ref(dict);
                let read = match self.dicts.get(&key) {
                    Some(&read) => read,
                    None => {
                        let read = self.reader.sig_dict(dict, id.or(field_id))?;
                        let entry = size_of::<(*const Dict, SigDict<'_>)>();
                        self.reader.budget.charge_memory(entry)?;
                        self.dicts.insert(key, read);
                        read
                    }
                };
                (Some(read), id)
            }
        };
        Ok(Some(Signature {
            field,
            field_id,
            id,
            read,
            holders,
            certifies: certifies || read.is_some_and(|read| read.doc_mdp),
        }))
    }

    /// Lists the signature `held` is at `field`, where it's one.
    fn list(
        &mut self,
        field: Option<usize>,
        holders: [Option<DictAt<'o>>; 2],
        held: Held<'o>,
        certifies: bool,
    ) -> Result<(), Error> {
        if let Some(signature) = self.made(field, holders, held, certifies)? {
            (self.reader.budget).charge_memory(size_of::<Signature<'_>>())?;
            self.signed.push(signature);
        }
        Ok(())
    }

    /// Reads the catalog's `/Perms` (ISO 32000-2, Table 263): marks each
    /// signature `/DocMDP` names as a certification, listing one no field
    /// holds, and gives the usage rights.
    fn perms(&mut self, catalog: &'o Dict) -> Result<Option<Signature<'o>>, Error> {
        let perms = (self.reader).by_iso(|reader| reader.dict(catalog, None, "Perms"))?;
        let Found::Read((perms, within)) = perms else {
            return Ok(None);
        };
        self.reader.open(perms)?;
        if let Some(raw) = perms.get("DocMDP") {
            let named = self.named(raw, within, "DocMDP")?;
            (self.reader.budget).charge_work(self.signed.len() as u64)?;
            let mut held = false;
            for signature in &mut self.signed {
                let same = match named {
                    Held::Nothing | Held::Null | Held::Empty(_) => false,
                    Held::Unreadable(id) => {
                        id.is_some() && signature.read.is_none() && signature.id == id
                    }
                    Held::Dict(dict, id) => (signature.dict()).is_some_and(|held| {
                        std::ptr::eq(held, dict) || (id.is_some() && signature.id == id)
                    }),
                };
                signature.certifies |= same;
                held |= same;
            }
            if !held {
                self.list(None, [None; 2], named, true)?;
            }
        }
        for key in ["UR3", "UR"] {
            if let Some(raw) = perms.get(key) {
                let named = self.named(raw, within, key)?;
                if let Some(rights) = self.made(None, [None; 2], named, false)? {
                    return Ok(Some(rights));
                }
            }
        }
        Ok(None)
    }

    /// Whether the file says it has a signature field, or has a form that
    /// didn't read, asked where no signature was found.
    fn said(&mut self, catalog: &'o Dict) -> Result<bool, Error> {
        let Some(form) = self.form else {
            let Some(raw) = catalog.get("AcroForm") else {
                return Ok(false);
            };
            let found = self
                .reader
                .found(raw, None, "AcroForm", |objects, _, sink| {
                    access::follow_with(objects, raw, None, sink)
                })?;
            return Ok(match found {
                Found::Absent => false,
                Found::Unread => true,
                Found::Read(reached) => !reached.object.is_null(),
            });
        };
        let mut fields = form.fields().iter();
        Ok(form.sig_flags() & SIGNATURES_EXIST != 0
            && !fields.any(|field| field.field_type() == Some(FieldType::Signature)))
    }
}
