//! What a signature permits after it, read from the revision it signed.

use std::collections::HashSet;

use pdf_objects::fault::Sink;
use pdf_objects::limits::{Budget, WORK_BYTES};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, ObjectId, Resolve};

use crate::error::Error;
use crate::fault::Fault;
use crate::lock::Lock;
use crate::read::{Found, Reader};
use crate::signature::{SigDict, Signature};
use crate::signatures::Signatures;

/// What a signature permits after it ([`Signature::permits_in`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Permits {
    /// What may be done to the document: the strictest of its DocMDP
    /// references' `/P` (ISO 32000-2, Table 257) and its fields' `/Lock /P`
    /// (Table 236). None for an approval signature that says neither, for
    /// which the standard gives no rule.
    pub access: Option<Access>,
    /// The fields it locks: its FieldMDP references' and its fields'
    /// `/Lock`s, each of them holding.
    pub locks: Vec<Lock>,
    /// Whether it certified the revision it signed; none where that isn't
    /// known ([`why_nothing`](Self::why_nothing)), so that a certification
    /// whose revision can't be had isn't taken for an approval.
    pub certifies: Option<bool>,
    /// Why it permits nothing, where that's for want of proof and not what it
    /// says: `access` is then [`Access::Nothing`] and `locks` hold
    /// [`Lock::All`]. A signer's own `/P` of 1 is no want of proof, and one
    /// that doesn't read, or is no number the standard has, is.
    pub why_nothing: Option<Unproven>,
}

impl Permits {
    /// What a signature permits where what it says can't be known: nothing,
    /// for `why`, and whether it certifies isn't known either.
    #[must_use]
    pub fn nothing(why: Unproven) -> Self {
        Self {
            access: Some(Access::Nothing),
            locks: vec![Lock::All],
            certifies: None,
            why_nothing: Some(why),
        }
    }

    /// Whether one of its locks locks the field named `name`
    /// ([`Lock::locks`]).
    #[must_use]
    pub fn locks(&self, name: &str) -> bool {
        self.locks.iter().any(|lock| lock.locks(name))
    }

    /// Holds it to `access` too.
    fn hold_to(&mut self, access: Access) {
        self.access = Some(self.access.map_or(access, |held| held.min(access)));
    }

    /// Holds it to nothing, as what it says doesn't read.
    fn unread(&mut self) {
        self.hold_to(Access::Nothing);
        self.locks.push(Lock::All);
        self.why_nothing = Some(Unproven::Terms);
    }

    /// Holds it to nothing, for a reference that doesn't read, which may be
    /// one that certifies.
    fn reference_unread(&mut self) {
        self.unread();
        self.certifies = self.certifies.filter(|&certifies| certifies);
    }
}

/// What a signature lets be done to a document after it, the least first
/// (DocMDP's `/P`, ISO 32000-2, Table 257). Exhaustive on purpose: the
/// standard has these three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Access {
    /// 1: no change. Validation data and document timestamps added are none
    /// (12.8.2.2.2).
    Nothing,
    /// 2: filling in forms, instantiating page templates, and signing.
    Fill,
    /// 3: those, and annotations made, changed and deleted.
    Annotate,
}

/// Why what a signature says it permits isn't known, so that it permits
/// nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Unproven {
    /// The revision it signed isn't to be had.
    #[error("the revision the signature signed isn't known")]
    NoRevision,
    /// Its dictionary doesn't read.
    #[error("the signature doesn't read")]
    Unreadable,
    /// It has no `/ByteRange` or no `/Contents` that read, which tell it in
    /// the revision it signed.
    #[error("the signature has no /ByteRange or no /Contents")]
    NoRange,
    /// The revision given has no signature of the same `/ByteRange` and
    /// `/Contents`.
    #[error("the revision given doesn't have the signature")]
    NotInRevision,
    /// The revision it signed has it, and what it permits there doesn't read,
    /// is there twice, or isn't said where a certification is to say it.
    #[error("what the signature permits doesn't read")]
    Terms,
}

/// The dictionaries met, each as what: one that's a field and its own
/// `/Lock` is read as both.
type Seen = HashSet<(&'static str, *const Dict)>;

impl<'o> Signature<'o> {
    /// What it permits after it, read from the revision of the file that it
    /// signed: `signed`, that revision's own signatures, read from `objects`,
    /// a resolver over that revision.
    ///
    /// **The latest revision isn't to be asked.** An update can write a
    /// signature's dictionary again with its `/ByteRange` and `/Contents` and
    /// looser permissions, put another object where the signed one names its
    /// field's `/Lock`, or hang the signature on another field, and the
    /// signed bytes still match. So the signature is found in the revision
    /// given by what it is, the same `/ByteRange` and the same `/Contents`,
    /// and never by the number of its object or its field; and of what's
    /// found there, each dictionary's DocMDP and FieldMDP references and the
    /// `/Lock` of every field that holds it count, the strictest of them.
    ///
    /// It permits nothing, and says why ([`Permits::why_nothing`]), where it
    /// doesn't read, where that revision doesn't have it, and where what it
    /// says there doesn't read or is there twice, as another reader may take
    /// the other value (ISO 32000-2, 7.3.7). Where the revision itself can't
    /// be had, the caller's answer is [`Permits::nothing`]. A usage rights
    /// signature isn't looked for among that revision's usage rights, so
    /// asked of one this permits nothing: [`rights_in`](Self::rights_in) says
    /// what it grants.
    ///
    /// **It doesn't check that `signed` is that revision,** nor that the
    /// signed bytes match: that's the caller's to have asked first. Given the
    /// latest revision, it says what the latest revision says.
    ///
    /// ```
    /// use pdf_signatures::pdf_forms::Form;
    /// use pdf_signatures::pdf_objects::limits::Budget;
    /// use pdf_signatures::pdf_objects::pdf_tokenizer::Rules;
    /// use pdf_signatures::pdf_objects::{Dict, Resolve};
    /// use pdf_signatures::{Error, Permits, Signature, Signatures};
    ///
    /// /// What `signature` permits, `objects` and `catalog` the revision it
    /// /// signed: the file's bytes up to where its `/ByteRange` ends, read as
    /// /// a file.
    /// fn permits<'s>(
    ///     signature: &Signature<'_>,
    ///     objects: impl Resolve<'s> + Copy,
    ///     catalog: &'s Dict,
    /// ) -> Result<Permits, Box<dyn std::error::Error>> {
    ///     let (rules, mut budget) = (Rules::Iso, Budget::default());
    ///     let form = Form::read(objects, catalog, rules, &mut budget)?;
    ///     let form = form.as_ref();
    ///     let signed = Signatures::read(objects, catalog, form, rules, &mut budget, &mut ())?;
    ///     Ok(signature.permits_in(objects, &signed, rules, &mut budget, &mut ())?)
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where the signatures compared or the names read are
    /// past what's left of the budget, and [`Error::Unreadable`] where an
    /// object doesn't read for a reason that's the caller's.
    pub fn permits_in<'s, R: Resolve<'s>, S: Sink<Fault> + ?Sized>(
        &self,
        objects: R,
        signed: &Signatures<'s>,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Permits, Error> {
        let mut reader = Reader::new(objects, rules, budget, sink);
        let found = match self.found_in(signed.signed(), reader.budget)? {
            Ok(found) => found,
            Err(why) => return Ok(Permits::nothing(why)),
        };
        let mut permits = Permits {
            access: None,
            locks: Vec::new(),
            certifies: Some(false),
            why_nothing: None,
        };
        // A dictionary, a field or a lock that several of them have is read
        // once as what it is: it says the same each time.
        let mut seen: Seen = HashSet::new();
        for (there, read) in found {
            if there.certifies {
                permits.certifies = Some(true);
                if !read.doc_mdp {
                    permits.unread();
                }
            }
            if reader.first(&mut seen, "V", read.dict)? {
                reader.terms(read, &mut permits)?;
            }
            for (field, within) in there.holders.into_iter().flatten() {
                if !reader.first(&mut seen, "Fields", field)? {
                    continue;
                }
                if reader.twice(field, within, &["Lock"])? {
                    permits.unread();
                }
                match reader.by_iso(|reader| reader.dict(field, within, "Lock"))? {
                    Found::Absent => {}
                    Found::Unread => permits.unread(),
                    Found::Read((lock, at)) => {
                        if reader.first(&mut seen, "Lock", lock)? {
                            let (lock, reads) =
                                reader.by_iso(|reader| reader.field_lock(lock, at))?;
                            permits.locks.push(lock.lock);
                            if let Some(access) = lock.access {
                                permits.hold_to(access);
                            }
                            if !reads {
                                permits.unread();
                            }
                        }
                    }
                }
            }
        }
        Ok(permits)
    }

    /// Those of `among` that are this signature: the same `/ByteRange` and
    /// the same `/Contents`. Or why none is.
    #[expect(clippy::type_complexity, reason = "one caller's pairs, or why not")]
    pub(crate) fn found_in<'a, 's>(
        &self,
        among: impl IntoIterator<Item = &'a Signature<'s>>,
        budget: &mut Budget,
    ) -> Result<Result<Vec<(&'a Signature<'s>, SigDict<'s>)>, Unproven>, Error>
    where
        's: 'a,
    {
        let Some(own) = self.read else {
            return Ok(Err(Unproven::Unreadable));
        };
        let (Some(range), Some(contents)) = (own.range, own.contents) else {
            return Ok(Err(Unproven::NoRange));
        };
        let mut found = Vec::new();
        for there in among {
            budget.charge_work(1)?;
            let Some(read) = there.read else {
                continue;
            };
            let (Some(other_range), Some(other_contents)) = (read.range, read.contents) else {
                continue;
            };
            if range.len() != other_range.len() || contents.len() != other_contents.len() {
                continue;
            }
            budget.charge_work(range.len() as u64)?;
            let mut pairs = range.iter().zip(other_range);
            if !pairs.all(|(a, b)| a.as_integer() == b.as_integer()) {
                continue;
            }
            budget.charge_work(contents.len() as u64 / WORK_BYTES)?;
            if contents == other_contents {
                budget.charge_memory(size_of::<(&Signature<'_>, SigDict<'_>)>())?;
                found.push((there, read));
            }
        }
        Ok(if found.is_empty() {
            Err(Unproven::NotInRevision)
        } else {
            Ok(found)
        })
    }
}

impl<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Reader<'_, R, S> {
    /// Whether `dict` is met for the first time as what `role` says.
    fn first(&mut self, seen: &mut Seen, role: &'static str, dict: &Dict) -> Result<bool, Error> {
        let met = (role, std::ptr::from_ref(dict));
        if !seen.insert(met) {
            return Ok(false);
        }
        self.budget.charge_memory(size_of_val(&met))?;
        Ok(true)
    }

    /// Holds `permits` to what the signature dictionary `read` says: each
    /// DocMDP reference's `/P`, and what each FieldMDP reference locks. A
    /// reference that doesn't read may be either, so it's held to nothing.
    fn terms(&mut self, read: SigDict<'o>, permits: &mut Permits) -> Result<(), Error> {
        self.references(read.dict, read.within, |reader, method, params| {
            match (method, params) {
                (None, _) => permits.reference_unread(),
                (Some(b"DocMDP"), Found::Unread) => permits.unread(),
                (Some(b"DocMDP"), Found::Absent) => permits.hold_to(Access::Fill),
                (Some(b"DocMDP"), Found::Read((params, at))) => {
                    reader.tell_references(params, at, &["P", "V"]);
                    if reader.twice(params, at, &["P"])? {
                        permits.unread();
                    }
                    match reader.access(params, at)? {
                        Found::Read(access) => permits.hold_to(access),
                        Found::Absent => permits.hold_to(Access::Fill),
                        Found::Unread => permits.unread(),
                    }
                }
                (Some(b"FieldMDP"), Found::Read((params, at))) => {
                    reader.tell_references(params, at, &["Action", "Fields", "V"]);
                    if reader.twice(params, at, &["Action", "Fields"])? {
                        permits.unread();
                    }
                    let lock = reader.by_iso(|reader| reader.lock(params, at))?;
                    permits.locks.push(lock);
                }
                (Some(b"FieldMDP"), Found::Absent | Found::Unread) => {
                    permits.locks.push(Lock::All);
                }
                _ => {}
            }
            Ok(())
        })
    }

    /// `dict`'s `/P`, of 1 to 3; another number is one that doesn't read, told.
    /// By ISO's rules it's any number equal to one of them, `2.0` among them,
    /// as a `/Lock`'s is a number (Table 236) and a certification's was before
    /// it was an integer (Table 257); by PDFium's, as `GetIntegerFor` reads it.
    pub(crate) fn access(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
    ) -> Result<Found<Access>, Error> {
        let p = match self.rules {
            Rules::Iso => self.number(dict, within, "P")?,
            _ => (self.integer(dict, within, "P")?).try_map(|p| Ok(f64::from(p)))?,
        };
        Ok(match p {
            Found::Absent => Found::Absent,
            Found::Unread => Found::Unread,
            Found::Read(1.0) => Found::Read(Access::Nothing),
            Found::Read(2.0) => Found::Read(Access::Fill),
            Found::Read(3.0) => Found::Read(Access::Annotate),
            Found::Read(_) => {
                let at = dict.get("P").and_then(|p| p.at());
                self.say(within, at, Fault::BadValue { key: "P" });
                Found::Unread
            }
        })
    }
}
