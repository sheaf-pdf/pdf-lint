//! PDF digital signatures (ISO 32000-2, 12.8): which signatures a file has,
//! what each one's dictionary says, what it permits after it, how much of the
//! file it's over, and whether those bytes are still the ones it holds the
//! digest of.
//!
//! **Nothing here says a signature is valid, or whom to trust.** A signature
//! dictionary is words in a file anyone can write, the digest in its value
//! among them. This crate reads them, and names what it reads as what the file
//! says.
//!
//! [`Signatures::read`] takes a document's catalog and its form, already read
//! ([`pdf_forms::Form`]), and gives each [`Signature`]: the fields that are
//! signed, and a certification no field holds. It works over any
//! [`pdf_objects::Resolve`] provider, does no file I/O, and never asks the
//! network for anything.
//!
//! - **A signature that doesn't read is one still.** A field whose value is
//!   there and damaged, or no dictionary, is listed with no dictionary
//!   ([`Signature::dict`]) and told. An empty string there is no value, as
//!   some forms pass one down to every field.
//! - **None found isn't told as none** where the file says otherwise: a file
//!   that takes a password is an error, and [`Signatures::missing`] says where
//!   the form has signature fields by its flags and none by its tree.
//! - **What a signature permits is read from the revision it signed**
//!   ([`Signature::permits_in`]): the certification's DocMDP, the fields
//!   FieldMDP and its field's `/Lock` lock ([`Permits`], [`Lock`]), and
//!   likewise what usage rights grant ([`Signature::rights_in`]). A later
//!   update can change any of them and leave the signed bytes as they were,
//!   so without that revision a signature permits nothing.
//! - **What a signature is over** ([`Signature::shape`]): whether its
//!   `/ByteRange` leaves out its own `/Contents` and nothing else ([`Gap`]),
//!   and whether it ends with the file, with one of its revisions, or
//!   elsewhere ([`End`]). Only both make a range that covers one of them
//!   ([`Shape::covers`]). The caller gives the bytes ([`SignedFile`]) and
//!   where the revisions end ([`Layout`]). It says nothing of whether those
//!   bytes were changed since.
//! - **Whether those bytes were changed since** ([`Signature::integrity`]):
//!   they hash to the digest the signature's value holds, they don't, or it
//!   can't be told, and why ([`Integrity`], [`Unchecked`]). Bytes that match
//!   are as whoever wrote that digest had them: not that the signer's key
//!   signed it, which isn't checked, not who that is, and not that the range
//!   covers the file.
//! - **What a change made after it would do to a signature** ([`sig_impact`]):
//!   nothing, or what a viewer would tell or flag, or break it ([`Impact`]), by
//!   what it permits; and whether usage rights allow it
//!   ([`UsageRights::allow`]). It answers for a change the caller describes,
//!   and keeps no one from making it.
//! - What a signature field asks of a signature made in it, whether it's
//!   signed or not: its seed values ([`SeedValue`]) and its `/Lock`
//!   ([`Lock::read`]). Nothing here holds a signer to them.
//! - **What a signer wrote is a claim** ([`Signature::claims`]): a name, a
//!   reason, a date, none of them checked.
//! - Objects are read under ISO 32000-2's rules or as PDFium reads them
//!   (`Rules`), as the form was. Every read ends within the caller's
//!   `pdf_objects::limits::Budget`. Recoverable departures go to a
//!   [`pdf_objects::fault::Sink`] as [`Fault`]s; `&mut ()` collects none and
//!   reads the same.
//! - `Debug` output is bounded: a dictionary prints as its count of entries,
//!   and a text as its first 64 bytes, escaped. A fault's message is one line
//!   and quotes nothing of the file.
//!
//! # Example
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use pdf_signatures::pdf_forms::Form;
//! use pdf_signatures::pdf_objects::limits::Budget;
//! use pdf_signatures::pdf_objects::pdf_tokenizer::Rules;
//! use pdf_signatures::pdf_objects::{Object, ObjectId, dict};
//! use pdf_signatures::{Signatures, SubFilter};
//!
//! let (field, signature) = (ObjectId::new(2, 0), ObjectId::new(3, 0));
//! let mut objects = BTreeMap::new();
//! objects.insert(
//!     field,
//!     Object::from(dict! {
//!         "T" => Object::text("approval"),
//!         "FT" => Object::name("Sig"),
//!         "V" => signature,
//!     }),
//! );
//! objects.insert(
//!     signature,
//!     Object::from(dict! {
//!         "Type" => Object::name("Sig"),
//!         "SubFilter" => Object::name("adbe.pkcs7.detached"),
//!         "Reason" => Object::text("I approve"),
//!     }),
//! );
//! let catalog = dict! {
//!     "AcroForm" => dict! { "Fields" => vec![Object::from(field)], "SigFlags" => 3 },
//! };
//!
//! // What the reads may spend: the defaults of `pdf_objects::limits::Bounds`.
//! let mut budget = Budget::default();
//! let rules = Rules::Iso;
//! let form = Form::read(&objects, &catalog, rules, &mut budget).unwrap();
//! let signatures =
//!     Signatures::read(&objects, &catalog, form.as_ref(), rules, &mut budget, &mut ()).unwrap();
//!
//! let [approval] = signatures.signed() else { panic!("one field is signed") };
//! assert_eq!(approval.id(), Some(signature));
//! assert_eq!(approval.sub_filter(), Some(SubFilter::Pkcs7Detached));
//! assert!(!approval.certifies());
//!
//! // The signer's own words, which nothing has checked.
//! let claims = approval.claims(&objects, rules, &mut budget, &mut ()).unwrap();
//! assert_eq!(claims.reason.as_deref(), Some("I approve"));
//! ```

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

mod ber;
mod error;
mod fault;
mod file;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
#[cfg(test)]
mod hygiene;
mod impact;
mod integrity;
mod lock;
mod permits;
mod read;
mod rights;
mod seed;
mod shape;
mod signature;
mod signatures;
mod signed;
#[cfg(test)]
mod tests;
mod value;

pub use error::Error;
pub use fault::Fault;
pub use file::{FileError, Layout, RevisionEnd, SignedFile};
pub use impact::{Change, Changes, Impact, ImpactGiven, Written, sig_impact};
pub use integrity::{Checked, Digest, Integrity, Unchecked};
pub use lock::{FieldLock, Lock, Names};
pub use permits::{Access, Permits, Unproven};
pub use rights::{Rights, UsageRights};
pub use seed::{
    CertFlags, CertSeed, LockDocument, PolicySeed, SeedFlags, SeedKind, SeedValue, TimeStampSeed,
};
pub use shape::{Covered, End, Gap, GapFault, Origin, Shape, Unplaced};
pub use signature::{Claims, Signature, SignatureKind, SubFilter};
pub use signatures::Signatures;

pub use {pdf_forms, pdf_objects};
