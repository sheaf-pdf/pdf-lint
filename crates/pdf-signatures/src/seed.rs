//! A signature field's seed values (`/SV`, ISO 32000-2, 12.7.5.5): what the
//! document's author asks of a signature made there.

use std::fmt;
use std::ops::BitOr;

use pdf_forms::{Field, FieldType};
use pdf_objects::access;
use pdf_objects::fault::{Sink, quote_max};
use pdf_objects::limits::{Budget, WORK_BYTES};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Name, Object, ObjectId, Resolve};

use crate::error::Error;
use crate::fault::Fault;
use crate::permits::Access;
use crate::read::{Found, Reader};
use crate::signature::{SHOWN, shown};

/// What a signature field asks of a signature made in it (`/SV`, ISO 32000-2,
/// Table 237).
///
/// **It's what the file asks, and nothing here holds a signer to it.** Each
/// entry is a recommendation but where [`required`](Self::required) says
/// otherwise; one that isn't there asks nothing, and is none here, told from
/// a list that's there and empty.
///
/// `Debug` prints a list as its count, and a text's or a name's first 64
/// bytes, escaped.
#[derive(Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct SeedValue {
    /// Which of the entries are required, and not recommended (`/Ff`).
    pub required: SeedFlags,
    /// The signature handler to sign with (`/Filter`).
    pub handler: Option<Name>,
    /// The encodings to sign with, as `/SubFilter` names them, the first a
    /// signer has being the one to use.
    pub sub_filters: Option<Vec<Name>>,
    /// The digest algorithms to sign with, in no order (`/DigestMethod`).
    pub digests: Option<Vec<Name>>,
    /// The least a reader of these is to know (`/V`): 1 for those of PDF 1.5,
    /// 2 for PDF 1.7's, and 3 for PDF 2.0's.
    pub version: Option<i32>,
    /// What the signer's certificate is to be (`/Cert`).
    pub cert: Option<CertSeed>,
    /// The reasons to give for signing (`/Reasons`). None given, or `.`
    /// alone, where reasons are required, asks that the signature give none.
    pub reasons: Option<Vec<String>>,
    /// Whether the signature is to certify the document, and what it's then
    /// to permit (`/MDP`).
    pub kind: Option<SeedKind>,
    /// The server to ask for a timestamp (`/TimeStamp`).
    pub time_stamp: Option<TimeStampSeed>,
    /// The attestations about the document's content to choose among
    /// (`/LegalAttestation`).
    pub legal_attestations: Option<Vec<String>>,
    /// Whether the certificate's revocation is to be checked as the signature
    /// is made, and what was learned put in it (`/AddRevInfo`); it isn't
    /// where this is none.
    pub revocation_info: Option<bool>,
    /// Whether signing is to lock the document (`/LockDocument`); the
    /// signer's software decides where this is none.
    pub lock_document: Option<LockDocument>,
    /// The name of the appearance to sign with (`/AppearanceFilter`).
    pub appearance: Option<String>,
    /// Whether something was there that doesn't read: `/SV` itself, an entry,
    /// or an element of one, which is left out here. What it asked isn't
    /// known, so a signer can't say it keeps to these.
    pub unread: bool,
}

/// The entries of a [`SeedValue`] that are required (`/Ff`, ISO 32000-2,
/// Table 237).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SeedFlags(u32);

impl SeedFlags {
    /// Bit 1: [`SeedValue::handler`].
    pub const FILTER: Self = Self(1);
    /// Bit 2: [`SeedValue::sub_filters`].
    pub const SUB_FILTER: Self = Self(1 << 1);
    /// Bit 3: [`SeedValue::version`].
    pub const VERSION: Self = Self(1 << 2);
    /// Bit 4: [`SeedValue::reasons`].
    pub const REASONS: Self = Self(1 << 3);
    /// Bit 5: [`SeedValue::legal_attestations`].
    pub const LEGAL_ATTESTATION: Self = Self(1 << 4);
    /// Bit 6: [`SeedValue::revocation_info`].
    pub const REVOCATION_INFO: Self = Self(1 << 5);
    /// Bit 7: [`SeedValue::digests`].
    pub const DIGEST_METHOD: Self = Self(1 << 6);
    /// Bit 8: [`SeedValue::lock_document`] (PDF 2.0).
    pub const LOCK_DOCUMENT: Self = Self(1 << 7);
    /// Bit 9: [`SeedValue::appearance`] (PDF 2.0).
    pub const APPEARANCE: Self = Self(1 << 8);
}

/// What the certificate to sign with is to be (`/Cert`, ISO 32000-2, Table
/// 238).
///
/// `Debug` prints each list as its count.
#[derive(Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct CertSeed {
    /// Which of the entries are required (`/Ff`).
    pub required: CertFlags,
    /// The certificates to sign with, each as DER, not looked into here
    /// (`/Subject`).
    pub subjects: Option<Vec<Vec<u8>>>,
    /// The certificates of the issuers to sign under, likewise (`/Issuer`).
    pub issuers: Option<Vec<Vec<u8>>>,
    /// The certificate policies to sign under, each as `/OID` writes it:
    /// `2.16.840.1.113733.1.7.1.1`. It's for a list of issuers that isn't
    /// empty.
    pub policies: Option<Vec<String>>,
    /// The subjects' distinguished names (`/SubjectDN`), each the attributes
    /// it's to have: a name or an OID, and a value.
    pub subject_names: Option<Vec<Vec<(Name, String)>>>,
    /// The key usages to sign with, each as `/KeyUsage` writes it: a `0`, `1`
    /// or `X` for each usage in their order (RFC 5280), from
    /// digitalSignature on.
    pub key_usages: Option<Vec<String>>,
    /// Where to enroll for a certificate, or another use of
    /// [`url_type`](Self::url_type)'s (`/URL`).
    pub url: Option<String>,
    /// What [`url`](Self::url) is for (`/URLType`): `Browser`, to be shown in
    /// one, where this is none.
    pub url_type: Option<Name>,
    /// The signature policy to sign under (PDF 2.0).
    pub signature_policy: Option<PolicySeed>,
}

/// The entries of a [`CertSeed`] that are required (`/Ff`, ISO 32000-2, Table
/// 238).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CertFlags(u32);

impl CertFlags {
    /// Bit 1: [`CertSeed::subjects`].
    pub const SUBJECT: Self = Self(1);
    /// Bit 2: [`CertSeed::issuers`].
    pub const ISSUER: Self = Self(1 << 1);
    /// Bit 3: [`CertSeed::policies`].
    pub const POLICY: Self = Self(1 << 2);
    /// Bit 4: [`CertSeed::subject_names`].
    pub const SUBJECT_NAME: Self = Self(1 << 3);
    /// Bit 6: [`CertSeed::key_usages`].
    pub const KEY_USAGE: Self = Self(1 << 5);
    /// Bit 7: [`CertSeed::url`], but for a URL to be shown in a browser.
    pub const URL: Self = Self(1 << 6);
}

/// The two sets of flags alike.
macro_rules! flags {
    ($flags:ident) => {
        impl $flags {
            /// The flags `/Ff` holds.
            #[must_use]
            pub const fn from_bits(bits: u32) -> Self {
                Self(bits)
            }

            /// The flags as `/Ff` holds them.
            #[must_use]
            pub const fn bits(self) -> u32 {
                self.0
            }

            /// Whether every flag of `other` is set.
            #[must_use]
            pub const fn contains(self, other: Self) -> bool {
                self.0 & other.0 == other.0
            }
        }

        impl BitOr for $flags {
            type Output = Self;

            fn bitor(self, rhs: Self) -> Self {
                Self(self.0 | rhs.0)
            }
        }

        impl fmt::Debug for $flags {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($flags), "({:#x})"), self.0)
            }
        }
    };
}

flags!(SeedFlags);
flags!(CertFlags);

/// The kind of signature a field asks for (`/MDP`'s `/P`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SeedKind {
    /// 0: an approval signature.
    Approval,
    /// 1 to 3: one that certifies the document and permits this after it.
    Certification(Access),
}

/// Whether signing is to lock the document (`/LockDocument`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LockDocument {
    /// `/true`: it's to.
    Lock,
    /// `/false`: it isn't to.
    Leave,
    /// `/auto`: the signer's software decides.
    Auto,
}

/// The server to ask for a timestamp (`/TimeStamp`).
#[derive(Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct TimeStampSeed {
    /// Where it is (`/URL`).
    pub url: Option<String>,
    /// Whether the signature is to have a timestamp (`/Ff` 1).
    pub required: bool,
}

/// The signature policy to sign under (`/SignaturePolicyOID` and the entries
/// about it, ISO 32000-2, Table 238; PDF 2.0).
#[derive(Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct PolicySeed {
    /// Its object identifier, as written.
    pub oid: String,
    /// Its digest (`/SignaturePolicyHashValue`).
    pub hash: Option<Vec<u8>>,
    /// The digest's algorithm (`/SignaturePolicyHashAlgorithm`).
    pub hash_algorithm: Option<Name>,
    /// The commitments to choose among (`/SignaturePolicyCommitmentType`):
    /// any of the policy's where this is none, or has an empty one.
    pub commitments: Option<Vec<String>>,
}

impl SeedValue {
    /// What the signature field `field` asks of a signature made in it: its
    /// own `/SV`, whether it's signed or not. None where it has none, and for
    /// a field of another type.
    ///
    /// PDFium reads no seed values, so `rules` say how texts are decoded, and
    /// the entries are read as ISO 32000-2 has them by either.
    ///
    /// ```
    /// use std::collections::BTreeMap;
    /// use pdf_signatures::pdf_forms::Form;
    /// use pdf_signatures::pdf_objects::limits::Budget;
    /// use pdf_signatures::pdf_objects::pdf_tokenizer::Rules;
    /// use pdf_signatures::pdf_objects::{Object, ObjectId, dict};
    /// use pdf_signatures::{SeedFlags, SeedValue};
    ///
    /// let sv = dict! { "Reasons" => vec![Object::text("I approve")], "Ff" => 8 };
    /// let field = dict! { "T" => Object::text("sig"), "FT" => Object::name("Sig"), "SV" => sv };
    /// let objects = BTreeMap::from([(ObjectId::new(1, 0), Object::from(field))]);
    /// let fields = vec![Object::from(ObjectId::new(1, 0))];
    /// let catalog = dict! { "AcroForm" => dict! { "Fields" => fields } };
    ///
    /// let (rules, mut budget) = (Rules::Iso, Budget::default());
    /// let form = Form::read(&objects, &catalog, rules, &mut budget).unwrap().unwrap();
    /// let seed = SeedValue::read(&objects, &form.fields()[0], rules, &mut budget, &mut ());
    /// let seed = seed.unwrap().unwrap();
    /// assert!(seed.required.contains(SeedFlags::REASONS));
    /// assert_eq!(seed.reasons.unwrap(), ["I approve"]);
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where the lists are past what's left of the budget,
    /// and [`Error::Unreadable`] where an object doesn't read for a reason
    /// that's the caller's.
    pub fn read<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        objects: R,
        field: &Field<'o>,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<Self>, Error> {
        if field.field_type() != Some(FieldType::Signature) {
            return Ok(None);
        }
        let mut reader = Reader::new(objects, rules, budget, sink);
        reader.open(field.dict())?;
        reader.by_iso(|reader| {
            let (dict, within) = match reader.dict(field.dict(), field.id(), "SV")? {
                Found::Absent => return Ok(None),
                Found::Unread => {
                    let unread = true;
                    return Ok(Some(Self {
                        unread,
                        ..Self::default()
                    }));
                }
                Found::Read(at) => at,
            };
            reader.open(dict)?;
            let mut seeds = Seeds {
                reader,
                dict,
                within,
                unread: false,
            };
            seeds.value().map(Some)
        })
    }
}

/// A seed value dictionary being read, or one in it.
struct Seeds<'r, 's, 'o, R, S: ?Sized> {
    reader: &'r mut Reader<'s, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    /// Something was there and didn't read.
    unread: bool,
}

impl<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Seeds<'_, '_, 'o, R, S> {
    /// The value `found` gave, noting one that didn't read.
    fn some<T>(&mut self, found: Found<T>) -> Option<T> {
        self.unread |= matches!(found, Found::Unread);
        found.ok()
    }

    /// Notes and tells an entry with a value the standard doesn't give it.
    fn bad<T>(&mut self, key: &'static str) -> Option<T> {
        self.unread = true;
        let at = self.dict.get(key).and_then(Object::at);
        self.reader.say(self.within, at, Fault::BadValue { key });
        None
    }

    fn integer(&mut self, key: &'static str) -> Result<Option<i32>, Error> {
        let found = self.reader.integer(self.dict, self.within, key)?;
        Ok(self.some(found))
    }

    /// `/Ff`, 0 where it isn't there.
    fn flags(&mut self) -> Result<u32, Error> {
        Ok(self.integer("Ff")?.unwrap_or(0).cast_unsigned())
    }

    fn name(&mut self, key: &'static str) -> Result<Option<Name>, Error> {
        let found = self.reader.name(self.dict, self.within, key)?;
        let Some(name) = self.some(found) else {
            return Ok(None);
        };
        self.reader.budget.charge_memory(name.len())?;
        Ok(Some(Name::new(name)))
    }

    fn text(&mut self, key: &'static str) -> Result<Option<String>, Error> {
        let found = self.reader.text(self.dict, self.within, key)?;
        Ok(self.some(found))
    }

    /// `key`'s array, each element by `read`: those that read.
    fn list<T>(
        &mut self,
        key: &'static str,
        mut read: impl FnMut(&mut Self, &'o Object, Option<ObjectId>) -> Result<Found<T>, Error>,
    ) -> Result<Option<Vec<T>>, Error> {
        let found = self.reader.array(self.dict, self.within, key)?;
        let Some((items, owner)) = self.some(found) else {
            return Ok(None);
        };
        let mut list = Vec::new();
        for item in items {
            match read(self, item, owner)? {
                Found::Read(value) => {
                    self.reader.budget.charge_memory(size_of::<T>())?;
                    list.push(value);
                }
                Found::Unread => self.unread = true,
                Found::Absent => {
                    self.unread = true;
                    (self.reader).say(owner, item.at(), Fault::WrongType { key });
                }
            }
        }
        Ok(Some(list))
    }

    fn names(&mut self, key: &'static str) -> Result<Option<Vec<Name>>, Error> {
        self.list(key, |seeds, item, owner| {
            let name = seeds
                .reader
                .found(item, owner, key, |objects, rules, sink| {
                    access::name_of_with(objects, item, owner, rules, sink)
                })?;
            Ok(match name {
                Found::Read(name) => {
                    seeds.reader.budget.charge_memory(name.len())?;
                    Found::Read(Name::new(name))
                }
                Found::Absent => Found::Absent,
                Found::Unread => Found::Unread,
            })
        })
    }

    fn texts(&mut self, key: &'static str) -> Result<Option<Vec<String>>, Error> {
        self.list(key, |seeds, item, owner| {
            seeds.reader.text_of(item, owner, key)
        })
    }

    /// `item`'s bytes, kept.
    fn bytes(
        &mut self,
        item: &'o Object,
        owner: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Found<Vec<u8>>, Error> {
        Ok(match self.reader.string_of(item, owner, key)? {
            Found::Read(bytes) => {
                let budget = &mut *self.reader.budget;
                budget.charge_work(bytes.len() as u64 / WORK_BYTES)?;
                budget.charge_memory(bytes.len())?;
                Found::Read(bytes.to_vec())
            }
            Found::Absent => Found::Absent,
            Found::Unread => Found::Unread,
        })
    }

    fn strings(&mut self, key: &'static str) -> Result<Option<Vec<Vec<u8>>>, Error> {
        self.list(key, |seeds, item, owner| seeds.bytes(item, owner, key))
    }

    /// `key`'s dictionary read by `read`, what didn't read there noted here.
    fn within<T>(
        &mut self,
        key: &'static str,
        read: impl FnOnce(&mut Seeds<'_, '_, 'o, R, S>) -> Result<T, Error>,
    ) -> Result<Option<T>, Error> {
        let found = self.reader.dict(self.dict, self.within, key)?;
        let Some((dict, within)) = self.some(found) else {
            return Ok(None);
        };
        self.reader.open(dict)?;
        let mut inner = Seeds {
            reader: &mut *self.reader,
            dict,
            within,
            unread: false,
        };
        let value = read(&mut inner)?;
        self.unread |= inner.unread;
        Ok(Some(value))
    }

    /// The seed value dictionary (Table 237).
    fn value(&mut self) -> Result<SeedValue, Error> {
        let revocation_info = match self.dict.get("AddRevInfo") {
            None => None,
            Some(raw) => {
                let within = self.within;
                let found =
                    self.reader
                        .found(raw, within, "AddRevInfo", |objects, rules, sink| {
                            access::bool_of_with(objects, raw, within, rules, sink)
                        })?;
                self.some(found)
            }
        };
        let lock_document = match self.name("LockDocument")?.as_deref() {
            None => None,
            Some(b"true") => Some(LockDocument::Lock),
            Some(b"false") => Some(LockDocument::Leave),
            Some(b"auto") => Some(LockDocument::Auto),
            Some(_) => self.bad("LockDocument"),
        };
        let kind = self.within("MDP", |mdp| {
            Ok(match mdp.integer("P")? {
                None => None,
                Some(0) => Some(SeedKind::Approval),
                Some(1) => Some(SeedKind::Certification(Access::Nothing)),
                Some(2) => Some(SeedKind::Certification(Access::Fill)),
                Some(3) => Some(SeedKind::Certification(Access::Annotate)),
                Some(_) => mdp.bad("P"),
            })
        })?;
        let time_stamp = self.within("TimeStamp", |stamp| {
            Ok(TimeStampSeed {
                url: stamp.text("URL")?,
                required: match stamp.integer("Ff")? {
                    None | Some(0) => false,
                    Some(1) => true,
                    Some(_) => stamp.bad("Ff").unwrap_or(false),
                },
            })
        })?;
        Ok(SeedValue {
            required: SeedFlags(self.flags()?),
            handler: self.name("Filter")?,
            sub_filters: self.names("SubFilter")?,
            digests: self.names("DigestMethod")?,
            version: self.integer("V")?,
            cert: self.within("Cert", |cert| cert.cert())?,
            reasons: self.texts("Reasons")?,
            kind: kind.flatten(),
            time_stamp,
            legal_attestations: self.texts("LegalAttestation")?,
            revocation_info,
            lock_document,
            appearance: self.text("AppearanceFilter")?,
            unread: self.unread,
        })
    }

    /// The certificate seed value dictionary (Table 238).
    fn cert(&mut self) -> Result<CertSeed, Error> {
        // The rest of a policy says nothing without its identifier.
        let signature_policy = match self.text("SignaturePolicyOID")? {
            None => None,
            Some(oid) => Some(PolicySeed {
                oid,
                hash: match self.dict.get("SignaturePolicyHashValue") {
                    None => None,
                    Some(raw) => {
                        let found = self.bytes(raw, self.within, "SignaturePolicyHashValue")?;
                        self.some(found)
                    }
                },
                hash_algorithm: self.name("SignaturePolicyHashAlgorithm")?,
                commitments: self.texts("SignaturePolicyCommitmentType")?,
            }),
        };
        let subject_names = self.list("SubjectDN", |seeds, item, owner| {
            let (dict, at) = match seeds.reader.dict_of(item, owner, "SubjectDN")? {
                Found::Read(at) => at,
                Found::Absent => return Ok(Found::Absent),
                Found::Unread => return Ok(Found::Unread),
            };
            seeds.reader.open(dict)?;
            let mut attributes = Vec::new();
            for (key, value) in dict.iter() {
                let found = seeds.reader.text_of(value, at, "SubjectDN")?;
                if let Some(value) = seeds.some(found) {
                    let kept = size_of::<(Name, String)>() + key.len();
                    seeds.reader.budget.charge_memory(kept)?;
                    attributes.push((Name::new(key), value));
                }
            }
            Ok(Found::Read(attributes))
        })?;
        Ok(CertSeed {
            required: CertFlags(self.flags()?),
            subjects: self.strings("Subject")?,
            issuers: self.strings("Issuer")?,
            policies: self.texts("OID")?,
            subject_names,
            key_usages: self.texts("KeyUsage")?,
            url: self.text("URL")?,
            url_type: self.name("URLType")?,
            signature_policy,
        })
    }
}

/// A list as its count.
fn count<T>(list: &Option<Vec<T>>) -> Option<usize> {
    list.as_ref().map(Vec::len)
}

/// A name's first 64 bytes, escaped.
fn named(name: &Option<Name>) -> Option<pdf_objects::fault::Quoted<'_>> {
    name.as_ref().map(|name| quote_max(name, SHOWN))
}

impl fmt::Debug for SeedValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeedValue")
            .field("required", &self.required)
            .field("handler", &named(&self.handler))
            .field("sub_filters", &count(&self.sub_filters))
            .field("digests", &count(&self.digests))
            .field("version", &self.version)
            .field("cert", &self.cert)
            .field("reasons", &count(&self.reasons))
            .field("kind", &self.kind)
            .field("time_stamp", &self.time_stamp)
            .field("legal_attestations", &count(&self.legal_attestations))
            .field("revocation_info", &self.revocation_info)
            .field("lock_document", &self.lock_document)
            .field("appearance", &shown(&self.appearance))
            .field("unread", &self.unread)
            .finish()
    }
}

impl fmt::Debug for CertSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CertSeed")
            .field("required", &self.required)
            .field("subjects", &count(&self.subjects))
            .field("issuers", &count(&self.issuers))
            .field("policies", &count(&self.policies))
            .field("subject_names", &count(&self.subject_names))
            .field("key_usages", &count(&self.key_usages))
            .field("url", &shown(&self.url))
            .field("url_type", &named(&self.url_type))
            .field("signature_policy", &self.signature_policy)
            .finish()
    }
}

impl fmt::Debug for TimeStampSeed {
    /// Bounded: the first 64 bytes of its address, escaped.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimeStampSeed")
            .field("url", &shown(&self.url))
            .field("required", &self.required)
            .finish()
    }
}

impl fmt::Debug for PolicySeed {
    /// Bounded: a digest as its length, a list as its count.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PolicySeed")
            .field("oid", &quote_max(self.oid.as_bytes(), SHOWN))
            .field("hash_bytes", &count(&self.hash))
            .field("hash_algorithm", &named(&self.hash_algorithm))
            .field("commitments", &count(&self.commitments))
            .finish()
    }
}
