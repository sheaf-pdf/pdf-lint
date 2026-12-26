//! One signature, as its dictionary has it.

use std::fmt;

use pdf_objects::fault::{Sink, quote_max};
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, access};

use crate::error::Error;
use crate::fault::Fault;
use crate::read::{DictAt, Found, Reader};
use crate::shape::{Gap, contents_at, twice};

/// How many bytes of a file's text a `Debug` prints.
pub(crate) const SHOWN: usize = 64;

/// One of a file's signatures ([`Signatures`](crate::Signatures)): a
/// signature dictionary (ISO 32000-2, Table 255) at the field that holds it.
///
/// Everything here is what the file says, and nothing of it says that the
/// signature is good: that takes the signed bytes, the signer's certificate
/// and whom you trust, none of which a dictionary's words can stand for.
///
/// `Debug` prints numbers, kinds and counts.
#[derive(Clone)]
pub struct Signature<'o> {
    pub(crate) field: Option<usize>,
    pub(crate) field_id: Option<ObjectId>,
    pub(crate) id: Option<ObjectId>,
    pub(crate) read: Option<SigDict<'o>>,
    /// The field, and the one over it whose `/V` it inherits: each may have a
    /// `/Lock`.
    pub(crate) holders: [Option<DictAt<'o>>; 2],
    pub(crate) certifies: bool,
}

/// A signature dictionary, and what's read of it once for every field that
/// holds it.
#[derive(Clone, Copy)]
pub(crate) struct SigDict<'o> {
    pub(crate) dict: &'o Dict,
    /// The object it's read within: its own, or its field's.
    pub(crate) within: Option<ObjectId>,
    kind: SignatureKind,
    pub(crate) sub_filter: Option<SubFilter<'o>>,
    /// The signer's certificate in `/Cert`, of an `adbe.x509.rsa_sha1`
    /// signature alone: any other has none there (ISO 32000-2, Table 255).
    pub(crate) certificate: Option<&'o [u8]>,
    /// `/ByteRange`, where it's an array of integers written in place.
    pub(crate) range: Option<&'o [Object]>,
    /// It has `/ByteRange` more than once.
    pub(crate) range_twice: bool,
    /// `/Contents`.
    pub(crate) contents: Option<&'o [u8]>,
    /// Where `/Contents` starts and ends in the file, or what its gap is for
    /// want of a place.
    pub(crate) contents_at: Result<(u64, u64), Gap>,
    /// It has a reference dictionary whose transform method is DocMDP.
    pub(crate) doc_mdp: bool,
}

impl<'o> Signature<'o> {
    /// The index of the field that holds it, in the form's
    /// [`fields`](pdf_forms::Form::fields); none for a certification that
    /// `/Perms /DocMDP` names and no field holds, and for usage rights, which
    /// no field is to hold. Several fields that hold one dictionary are a
    /// signature each, with one [`id`](Self::id).
    #[must_use]
    pub const fn field(&self) -> Option<usize> {
        self.field
    }

    /// The object of the field that holds it.
    #[must_use]
    pub const fn field_id(&self) -> Option<ObjectId> {
        self.field_id
    }

    /// The object its dictionary is, or, of one that doesn't read, the object
    /// its entry names; none for one written in its field.
    ///
    /// It names the signature in this revision of the file alone: a later
    /// update can put another dictionary at the number.
    #[must_use]
    pub const fn id(&self) -> Option<ObjectId> {
        self.id
    }

    /// Its dictionary; none for one that doesn't read: its field's `/V` is
    /// there, and no dictionary, or damaged. That's a signature still, and
    /// permits nothing.
    #[must_use]
    pub fn dict(&self) -> Option<&'o Dict> {
        self.read.map(|read| read.dict)
    }

    /// Whether it's a signature or a document timestamp, by its `/Type`;
    /// [`SignatureKind::Signature`] of one that doesn't read.
    #[must_use]
    pub fn kind(&self) -> SignatureKind {
        self.read.map_or(SignatureKind::Signature, |read| read.kind)
    }

    /// How its value is encoded (`/SubFilter`); none where it doesn't say.
    #[must_use]
    pub fn sub_filter(&self) -> Option<SubFilter<'o>> {
        self.read.and_then(|read| read.sub_filter)
    }

    /// Whether this revision of the file has it as a certification: its
    /// dictionary has a DocMDP reference (ISO 32000-2, 12.8.2.2), or `/Perms
    /// /DocMDP` names it. A later update can change either.
    #[must_use]
    pub const fn certifies(&self) -> bool {
        self.certifies
    }

    /// What the signer wrote beside the signature, for a person to read. A
    /// signature that doesn't read claims nothing.
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where the text is past what's left of the budget,
    /// and [`Error::Unreadable`] for a string that takes a password, or an
    /// object that doesn't read for another reason that's the caller's.
    pub fn claims<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &self,
        objects: R,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Claims, Error> {
        let Some(SigDict { dict, within, .. }) = self.read else {
            return Ok(Claims::default());
        };
        let mut reader = Reader::new(objects, rules, budget, sink);
        reader.open(dict)?;
        Ok(Claims {
            name: (reader.by_iso(|reader| reader.text(dict, within, "Name"))?).ok(),
            reason: reader.text(dict, within, "Reason")?.ok(),
            location: (reader.by_iso(|reader| reader.text(dict, within, "Location"))?).ok(),
            contact: (reader.by_iso(|reader| reader.text(dict, within, "ContactInfo"))?).ok(),
            date: reader.text(dict, within, "M")?.ok(),
        })
    }
}

impl fmt::Debug for Signature<'_> {
    /// Bounded: the dictionary prints as its count of entries.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signature")
            .field("field", &self.field)
            .field("field_id", &self.field_id)
            .field("id", &self.id)
            .field("entries", &self.dict().map(Dict::len))
            .field("kind", &self.kind())
            .field("sub_filter", &self.sub_filter())
            .field("certifies", &self.certifies)
            .finish()
    }
}

/// What a signature dictionary is for (`/Type`, ISO 32000-2, Table 255).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SignatureKind {
    /// `/Sig`, which a dictionary that doesn't say is too: a certification,
    /// an approval, or usage rights.
    Signature,
    /// `/DocTimeStamp` (12.8.5): it says when the file was, not who signed.
    DocTimeStamp,
}

/// How a signature's value is encoded (`/SubFilter`, ISO 32000-2, Tables 255
/// and 260).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SubFilter<'o> {
    /// `adbe.x509.rsa_sha1` (12.8.3.2): an RSA signature alone, its
    /// certificate in `/Cert`. Deprecated in PDF 2.0.
    X509RsaSha1,
    /// `adbe.pkcs7.detached` (12.8.3.3): a CMS signature of the file's bytes.
    Pkcs7Detached,
    /// `adbe.pkcs7.sha1` (12.8.3.3): a CMS signature that holds the SHA-1
    /// digest of the file's bytes. Deprecated in PDF 2.0.
    Pkcs7Sha1,
    /// `ETSI.CAdES.detached` (12.8.3.4): a CMS signature as PAdES has them.
    CadesDetached,
    /// `ETSI.RFC3161` (12.8.5): a timestamp token.
    Rfc3161,
    /// Any other name, a handler's own.
    Other(&'o [u8]),
}

impl<'o> SubFilter<'o> {
    fn from_name(name: &'o [u8]) -> Self {
        match name {
            b"adbe.x509.rsa_sha1" => Self::X509RsaSha1,
            b"adbe.pkcs7.detached" => Self::Pkcs7Detached,
            b"adbe.pkcs7.sha1" => Self::Pkcs7Sha1,
            b"ETSI.CAdES.detached" => Self::CadesDetached,
            b"ETSI.RFC3161" => Self::Rfc3161,
            other => Self::Other(other),
        }
    }

    /// The name as `/SubFilter` has it.
    #[must_use]
    pub const fn name(&self) -> &'o [u8] {
        match self {
            Self::X509RsaSha1 => b"adbe.x509.rsa_sha1",
            Self::Pkcs7Detached => b"adbe.pkcs7.detached",
            Self::Pkcs7Sha1 => b"adbe.pkcs7.sha1",
            Self::CadesDetached => b"ETSI.CAdES.detached",
            Self::Rfc3161 => b"ETSI.RFC3161",
            Self::Other(name) => name,
        }
    }
}

impl fmt::Debug for SubFilter<'_> {
    /// Bounded: the name's first 64 bytes, escaped.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SubFilter({})", quote_max(self.name(), SHOWN))
    }
}

/// What a signer wrote beside a signature ([`Signature::claims`]).
///
/// **Claimed, never checked:** whoever made the file wrote these, and a
/// signature whose bytes match says only that they weren't changed since.
/// Who signed is what the signer's certificate says, once it's checked.
#[derive(Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Claims {
    /// `/Name`: who signed, by their own word.
    pub name: Option<String>,
    /// `/Reason`: why.
    pub reason: Option<String>,
    /// `/Location`: where.
    pub location: Option<String>,
    /// `/ContactInfo`: how to reach the signer.
    pub contact: Option<String>,
    /// `/M`: when, by the signer's clock, as written: a date's text
    /// (ISO 32000-2, 7.9.4), `D:20261224120000Z`.
    pub date: Option<String>,
}

impl fmt::Debug for Claims {
    /// Bounded: the first 64 bytes of each, escaped.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Claims")
            .field("name", &shown(&self.name))
            .field("reason", &shown(&self.reason))
            .field("location", &shown(&self.location))
            .field("contact", &shown(&self.contact))
            .field("date", &shown(&self.date))
            .finish()
    }
}

/// `text` for a `Debug`, bounded and escaped.
pub(crate) fn shown(text: &Option<String>) -> Option<pdf_objects::fault::Quoted<'_>> {
    (text.as_deref()).map(|text| quote_max(text.as_bytes(), SHOWN))
}

/// The entries of a signature dictionary, each to be direct (12.8.1).
const KEYS: [&str; 18] = [
    "Type",
    "Filter",
    "SubFilter",
    "Contents",
    "Cert",
    "ByteRange",
    "Reference",
    "Changes",
    "Name",
    "M",
    "Location",
    "Reason",
    "ContactInfo",
    "R",
    "V",
    "Prop_Build",
    "Prop_AuthTime",
    "Prop_AuthType",
];

impl<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Reader<'_, R, S> {
    /// Tells each of `keys` whose value in `dict` is a reference
    /// ([`Fault::NotDirect`]).
    pub(crate) fn tell_references(
        &mut self,
        dict: &Dict,
        within: Option<ObjectId>,
        keys: &[&'static str],
    ) {
        if !self.sink.wants() {
            return;
        }
        for &key in keys {
            if let Some(value) = dict.get(key)
                && value.as_reference().is_some()
            {
                self.say(within, value.at(), Fault::NotDirect { key });
            }
        }
    }

    /// Reads the signature dictionary `dict`, in the object `within`.
    pub(crate) fn sig_dict(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
    ) -> Result<SigDict<'o>, Error> {
        self.open(dict)?;
        self.tell_references(dict, within, &KEYS);
        let kind = match self.by_iso(|reader| reader.name(dict, within, "Type"))? {
            Found::Read(b"DocTimeStamp") => SignatureKind::DocTimeStamp,
            _ => SignatureKind::Signature,
        };
        let sub_filter = self.name(dict, within, "SubFilter")?.ok();
        let sub_filter = sub_filter.map(SubFilter::from_name);
        let certificate = match sub_filter {
            Some(SubFilter::X509RsaSha1) => {
                self.by_iso(|reader| reader.certificate(dict, within))?
            }
            _ => None,
        };
        let range = self.array(dict, within, "ByteRange")?.ok();
        let range = range.and_then(|(items, owner)| {
            let stray = items.iter().find(|item| item.as_integer().is_none());
            if let Some(stray) = stray {
                self.say(owner, stray.at(), Fault::WrongType { key: "ByteRange" });
                return None;
            }
            Some(items)
        });
        let contents = match dict.get("Contents") {
            Some(raw) => self.string_of(raw, within, "Contents")?.ok(),
            None => None,
        };
        let mut doc_mdp = false;
        self.references(dict, within, |_, method, _| {
            doc_mdp |= method == Some(b"DocMDP");
            Ok(())
        })?;
        Ok(SigDict {
            dict,
            within,
            kind,
            sub_filter,
            certificate,
            range,
            range_twice: twice(dict, "ByteRange"),
            contents,
            contents_at: contents_at(dict, contents.is_some()),
            doc_mdp,
        })
    }

    /// `dict`'s `/Cert`, or the first of an array of them, which is the
    /// signer's.
    fn certificate(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
    ) -> Result<Option<&'o [u8]>, Error> {
        const KEY: &str = "Cert";
        let Some(raw) = dict.get(KEY) else {
            return Ok(None);
        };
        // Looked at quietly, to know which it is: what's wrong with it is
        // told as it's read.
        let objects: &dyn Resolve<'o> = &self.objects;
        let reached = access::follow_with(objects, raw, within, &mut ())?;
        if reached.is_some_and(|reached| reached.object.as_array().is_some()) {
            let array = self.array(dict, within, KEY)?.ok();
            let Some((Some(first), owner)) = array.map(|(items, at)| (items.first(), at)) else {
                return Ok(None);
            };
            return Ok(self.string_of(first, owner, KEY)?.ok());
        }
        Ok(self.string_of(raw, within, KEY)?.ok())
    }

    /// Gives `each` every signature reference dictionary of `dict` (ISO
    /// 32000-2, Table 256): its transform method and its transform
    /// parameters. One that doesn't read, or whose method doesn't, is one of
    /// no method, as is a `/Reference` that isn't an array of them; and where
    /// any of these entries is there twice, one of no method is given beside
    /// what's read of the last.
    pub(crate) fn references(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        mut each: impl FnMut(&mut Self, Option<&'o [u8]>, Found<DictAt<'o>>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.twice(dict, within, &["Reference"])? {
            each(self, None, Found::Unread)?;
        }
        let (items, owner) = match self.array(dict, within, "Reference")? {
            Found::Absent => return Ok(()),
            Found::Unread => return each(self, None, Found::Unread),
            Found::Read(array) => array,
        };
        for item in items {
            if item.as_reference().is_some() {
                self.say(owner, item.at(), Fault::NotDirect { key: "Reference" });
            }
            let Found::Read((reference, at)) = self.dict_of(item, owner, "Reference")? else {
                each(self, None, Found::Unread)?;
                continue;
            };
            const KEYS: [&str; 2] = ["TransformMethod", "TransformParams"];
            if self.twice(reference, at, &KEYS)? {
                each(self, None, Found::Unread)?;
            }
            // `/Data` is one by rule.
            self.tell_references(reference, at, &KEYS);
            let method = self.name(reference, at, "TransformMethod")?.ok();
            let params = self.dict(reference, at, "TransformParams")?;
            each(self, method, params)?;
        }
        Ok(())
    }
}
