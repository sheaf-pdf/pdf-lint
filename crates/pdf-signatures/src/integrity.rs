//! Whether the bytes a signature's `/ByteRange` names are still the ones its
//! value holds the digest of.

use std::ops::Range;

use pdf_objects::limits::{Budget, BudgetExhausted, WORK_BYTES};
use sha2::Digest as _;

use crate::error::Error;
use crate::file::{Layout, SignedFile, read};
use crate::shape::{Gap, Origin, Shape, Unplaced};
use crate::signature::{Signature, SubFilter};
use crate::signed::{Claim, Signed};
use crate::value::Value;

/// How many bytes of a file are asked for at a time.
const PIECE: u64 = 256 << 10;

/// How many bytes parsing a `/Contents` may take in memory, for each of its
/// own. A hostile one takes 50: an attribute's values, of two bytes each at
/// the least, are 32 each parsed, in a vector that's held at its old length
/// and at twice that as it grows, beside two copies of the bytes.
pub(crate) const PARSED: usize = 56;

/// Whether the bytes a signature's `/ByteRange` names are the ones it signed
/// ([`Signature::integrity`]), by the digest its value holds.
///
/// **[`Intact`](Self::Intact) isn't valid, and isn't trusted.** It's one
/// question of several, and leaves these unasked:
///
/// - whether the signer's key made the signature over that digest: anyone can
///   change a file and write the new digest in it, or sign it anew with a key
///   of their own. Where the value has signed attributes, as nearly all do,
///   the signature over them isn't checked, and may be no key's at all;
/// - who signed, and whether their certificate was good, or anyone's you
///   trust;
/// - whether the range covers the file: `/ByteRange [0 0 0 0]` names no byte,
///   and matches the digest of none. [`Signature::shape`] says that, and is to
///   be asked beside this, at the same [`Origin`] ([`Shape::same_bytes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Integrity {
    /// The bytes named hash to the digest the signature holds.
    Intact(Checked),
    /// They don't: something it signed was changed, or was never as it says.
    /// It's said only of a digest that was found, of an algorithm that's
    /// computed here, over a range that's in the file.
    Broken(Checked),
    /// It can't be told, and why. Never the same as either.
    Unknown(Unchecked),
}

/// How a signature's bytes were checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Checked {
    /// The digest they were held to. A weak one is checked like any other
    /// ([`Digest::is_weak`]), and proves less: whoever signed may have made
    /// two files with it.
    pub digest: Digest,
    /// What the range's offsets were counted from.
    pub origin: Origin,
}

/// A digest algorithm that's computed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Digest {
    /// MD5 (RFC 1321), weak.
    Md5,
    /// SHA-1 (FIPS 180-4), weak.
    Sha1,
    /// SHA-224 (FIPS 180-4), as are those below.
    Sha224,
    /// SHA-256.
    Sha256,
    /// SHA-384.
    Sha384,
    /// SHA-512.
    Sha512,
    /// SHA-512/224.
    Sha512_224,
    /// SHA-512/256.
    Sha512_256,
}

impl Digest {
    /// Whether two files of one digest have been made: the bytes that match it
    /// may not be the only ones that do. ISO 32000-2 deprecates SHA-1 and
    /// doesn't list MD5 (Table 260).
    #[must_use]
    pub const fn is_weak(self) -> bool {
        matches!(self, Self::Md5 | Self::Sha1)
    }

    /// Its name, as its standard has it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Md5 => "MD5",
            Self::Sha1 => "SHA-1",
            Self::Sha224 => "SHA-224",
            Self::Sha256 => "SHA-256",
            Self::Sha384 => "SHA-384",
            Self::Sha512 => "SHA-512",
            Self::Sha512_224 => "SHA-512/224",
            Self::Sha512_256 => "SHA-512/256",
        }
    }

    /// How many bytes one is.
    pub(crate) const fn len(self) -> usize {
        match self {
            Self::Md5 => 16,
            Self::Sha1 => 20,
            Self::Sha224 | Self::Sha512_224 => 28,
            Self::Sha256 | Self::Sha512_256 => 32,
            Self::Sha384 => 48,
            Self::Sha512 => 64,
        }
    }
}

/// Why a signature's [`Integrity`] can't be told.
#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Unchecked {
    /// Its dictionary, its `/ByteRange` or its `/Contents` isn't there or
    /// doesn't read.
    #[error(transparent)]
    Unplaced(Unplaced),
    /// Its `/ByteRange` names a byte past the file's end: the file was cut
    /// short, or the range was never its own.
    #[error("the /ByteRange runs past the file's end")]
    PastEnd,
    /// Its `/ByteRange` names more bytes than the file has, some of them
    /// twice.
    #[error("the /ByteRange names more bytes than the file has")]
    Overlaps,
    /// Its `/Contents` is longer than one item may be, or than what's left of
    /// the caller's memory lets it be parsed in
    /// ([`Bounds`](pdf_objects::limits::Bounds)): larger bounds read it.
    #[error("the signature's /Contents is past the caller's limits")]
    Limit,
    /// Its `/Contents` isn't a signature's value: no CMS SignedData, or one
    /// that isn't encoded as it's to be.
    #[error("the signature's /Contents isn't a CMS signature that reads")]
    Malformed,
    /// It has no signer, or more than one, whose digests may differ: a PDF
    /// signature has one (ISO 32000-2, 12.8.3.4.3).
    #[error("the signature hasn't one signer")]
    Signers,
    /// It signs no attributes, so that the digest is in its value alone, and
    /// that takes its signer's RSA key: the certificate it names isn't in it,
    /// or holds no such key of 512 to 8192 bits.
    #[error("the signature's own RSA key isn't there, or isn't one that's read")]
    Key,
    /// Its value isn't an RSA PKCS#1 v1.5 signature by the key its certificate
    /// holds, of any digest.
    #[error("the signature's value isn't one its certificate's key makes")]
    Value,
    /// It holds no digest, more than one, or one of another length than its
    /// algorithm's.
    #[error("the signature hasn't one digest of its algorithm's length")]
    NoDigest,
    /// An algorithm that isn't computed here, by its object identifier.
    #[error("the signature's algorithm, {0}, isn't one that's checked here")]
    Algorithm(Box<str>),
    /// It holds content of its own, and its digest isn't the file's: it may
    /// be that content's. Or, in an `adbe.pkcs7.sha1` signature or a timestamp
    /// token, whose content holds the file's digest, it isn't that content's:
    /// the content was changed since, or was never what was signed.
    #[error("the signature holds content of its own, and its digest isn't told to be the file's")]
    Encapsulated,
    /// The bytes named, or some of them, were made to have the SHA-1 digest
    /// of others, by an attack that's known: a match would prove nothing.
    #[error("the bytes signed were made to share their SHA-1 digest with others")]
    Collision,
}

/// What ends a check early.
pub(crate) enum Stop {
    /// This signature's can't be told.
    Unchecked(Unchecked),
    /// The call's.
    Error(Error),
}

impl From<Unchecked> for Stop {
    fn from(why: Unchecked) -> Self {
        Self::Unchecked(why)
    }
}

impl From<der::Error> for Stop {
    fn from(_: der::Error) -> Self {
        Self::Unchecked(Unchecked::Malformed)
    }
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

impl From<BudgetExhausted> for Stop {
    fn from(exhausted: BudgetExhausted) -> Self {
        Self::Error(exhausted.into())
    }
}

impl Shape {
    /// Whether this and `checked`, of one signature, are of the same bytes:
    /// both count its offsets from one [`Origin`]. Where they aren't, neither
    /// says anything of the other, and [`Signature::shape_at`] asks at the
    /// origin that was checked.
    #[must_use]
    pub fn same_bytes(&self, checked: &Checked) -> bool {
        self.origin == checked.origin
    }
}

impl Signature<'_> {
    /// Whether the bytes its `/ByteRange` names in `file`, the file it was
    /// read from, hash to the digest its value holds.
    ///
    /// **It doesn't say the signature is valid** ([`Integrity`]).
    ///
    /// The digest is the one the signature's signed attributes hold (RFC
    /// 5652, 11.2), or a timestamp token's imprint (RFC 3161, 2.4.2), where
    /// the token's attributes hold the digest of the content it's in. A
    /// signature that signs no attributes has it in its value alone, which is
    /// opened with the RSA key of the certificate it names: whose that is, it
    /// doesn't say, and anyone could have put it there. The two deprecated
    /// encodings are read as they are ([`SubFilter`]): `adbe.pkcs7.sha1` holds
    /// the bytes' SHA-1 digest as its content, which its own digest is of, and
    /// `adbe.x509.rsa_sha1` is an RSA value alone, its certificate in `/Cert`.
    /// Any other is read by what its value holds, not by its name. Where
    /// bytes come before the file's header the range is counted from the
    /// header, then from the first byte ([`Origin`]), and either that matches
    /// is intact.
    ///
    /// ```
    /// use pdf_signatures::pdf_objects::limits::Budget;
    /// use pdf_signatures::{Covered, Error, Integrity, Layout, Signature, SignedFile};
    ///
    /// /// Whether `file` is, but for `signature`'s own value, the bytes the
    /// /// signature holds the digest of. Not whether the signature is good.
    /// fn unchanged<F: SignedFile + ?Sized>(
    ///     signature: &Signature<'_>,
    ///     file: &F,
    ///     layout: &Layout<'_>,
    /// ) -> Result<bool, Error> {
    ///     let budget = &mut Budget::default();
    ///     let Integrity::Intact(checked) = signature.integrity(file, layout, budget)? else {
    ///         return Ok(false);
    ///     };
    ///     // The digest can be of any bytes: ask which, counted the same way.
    ///     let shape = signature.shape_at(checked.origin, file, layout, budget)?;
    ///     Ok(shape.covers() == Some(Covered::File) && !checked.digest.is_weak())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where the bytes to hash, a unit of work each 64, or
    /// the value to parse, a unit each byte, or to open with an RSA key, 128
    /// for each byte of it, are past what's left of the
    /// budget; and [`Error::File`] where the file doesn't give its bytes.
    pub fn integrity<F: SignedFile + ?Sized>(
        &self,
        file: &F,
        layout: &Layout<'_>,
        budget: &mut Budget,
    ) -> Result<Integrity, Error> {
        match self.checked(file, layout, budget) {
            Ok(integrity) => Ok(integrity),
            Err(Stop::Unchecked(why)) => Ok(Integrity::Unknown(why)),
            Err(Stop::Error(error)) => Err(error),
        }
    }

    fn checked<F: SignedFile + ?Sized>(
        &self,
        file: &F,
        layout: &Layout<'_>,
        budget: &mut Budget,
    ) -> Result<Integrity, Stop> {
        budget.charge_work(1)?;
        let pairs = self.pairs().map_err(Unchecked::Unplaced)?;
        let by_header = spans(&pairs, layout.header, file.len());
        let by_start = (layout.header > 0).then(|| spans(&pairs, 0, file.len()));
        // With no range in the file there's nothing to hold a digest to.
        if !by_start.as_ref().is_some_and(Result::is_ok) {
            by_header.as_ref().map_err(Clone::clone)?;
        }
        let claim = self.claim(budget)?;

        let mut header = None;
        let origins = [(Origin::Header, Some(by_header)), (Origin::Start, by_start)];
        for (origin, spans) in origins {
            let read = match spans {
                Some(Ok(spans)) => {
                    let checked = Checked {
                        digest: claim.digest,
                        origin,
                    };
                    let hash = hashed(claim.digest, file, &spans, budget)?;
                    if hash == claim.value {
                        if let Some(value) = &claim.opened
                            && !value.signs(claim.digest, &hash, budget)?
                        {
                            return Err(Unchecked::Value.into());
                        }
                        return Ok(Integrity::Intact(checked));
                    }
                    if claim.encapsulated {
                        Integrity::Unknown(Unchecked::Encapsulated)
                    } else {
                        Integrity::Broken(checked)
                    }
                }
                Some(Err(why)) => Integrity::Unknown(why),
                None => continue,
            };
            // Offsets are the header's by the standard, so where neither
            // matches the answer is the header's.
            header.get_or_insert(read);
        }
        Ok(header.expect("the header is always asked"))
    }

    /// What its value says it's over: parsed within the call's memory, which
    /// is given back.
    fn claim(&self, budget: &mut Budget) -> Result<Claim, Stop> {
        let read = self.read.ok_or(Unchecked::Unplaced(Unplaced::Unreadable))?;
        if let Err(Gap::Unknown(why @ (Unplaced::Twice | Unplaced::NoContents))) = read.contents_at
        {
            return Err(Unchecked::Unplaced(why).into());
        }
        let contents = (read.contents).ok_or(Unchecked::Unplaced(Unplaced::NoContents))?;
        // Its certificate, which is beside it where it's an RSA value alone.
        let certificate = read.certificate.unwrap_or_default();
        let length = contents.len().saturating_add(certificate.len());
        let memory = length.saturating_mul(PARSED);
        if length > budget.stream_bytes() || memory > budget.memory_remaining() {
            return Err(Unchecked::Limit.into());
        }
        budget.charge_work(length as u64)?;
        budget.charge_memory(memory)?;
        let claim = match read.sub_filter {
            Some(SubFilter::X509RsaSha1) => Value::alone(contents, read.certificate)
                .and_then(|value| Claim::opened(value, budget)),
            Some(SubFilter::Pkcs7Sha1) => {
                Signed::read(contents).and_then(|signed| signed.sha1_claim(budget))
            }
            // By what it holds, whatever name it goes by.
            _ => Signed::read(contents).and_then(|signed| signed.claim(budget)),
        };
        budget.release_memory(memory);
        claim
    }
}

/// The bytes `pairs` name in a file `len` bytes long, their offsets counted
/// from the byte `base`: in the order they're given, as they're hashed. A pair
/// of no length names none, wherever it is.
fn spans(pairs: &[(u64, u64)], base: u64, len: u64) -> Result<Vec<Range<u64>>, Unchecked> {
    let mut left = len;
    let mut spans = Vec::with_capacity(pairs.len());
    for &(offset, length) in pairs.iter().filter(|(_, length)| *length > 0) {
        let start = base.checked_add(offset).ok_or(Unchecked::PastEnd)?;
        let end = start.checked_add(length).ok_or(Unchecked::PastEnd)?;
        if end > len {
            return Err(Unchecked::PastEnd);
        }
        left = left.checked_sub(length).ok_or(Unchecked::Overlaps)?;
        spans.push(start..end);
    }
    Ok(spans)
}

/// The digest of `spans` of `file`, one after another; or
/// [`Unchecked::Collision`], where they're half of a SHA-1 collision.
pub(crate) fn hashed<F: SignedFile + ?Sized>(
    digest: Digest,
    file: &F,
    spans: &[Range<u64>],
    budget: &mut Budget,
) -> Result<Vec<u8>, Stop> {
    fn of<D: sha2::Digest>(
        each: impl FnOnce(&mut dyn FnMut(&[u8])) -> Result<(), Error>,
    ) -> Result<Vec<u8>, Stop> {
        let mut hash = D::new();
        each(&mut |bytes| hash.update(bytes))?;
        Ok(hash.finalize().to_vec())
    }
    let mut each = |give: &mut dyn FnMut(&[u8])| pieces(file, spans, budget, give);
    match digest {
        Digest::Md5 => of::<md5::Md5>(each),
        Digest::Sha1 => {
            let mut hash = sha1_checked::Sha1::new();
            each(&mut |bytes| hash.update(bytes))?;
            let hash = hash.try_finalize();
            if hash.has_collision() {
                return Err(Unchecked::Collision.into());
            }
            Ok(hash.hash().to_vec())
        }
        Digest::Sha224 => of::<sha2::Sha224>(each),
        Digest::Sha256 => of::<sha2::Sha256>(each),
        Digest::Sha384 => of::<sha2::Sha384>(each),
        Digest::Sha512 => of::<sha2::Sha512>(each),
        Digest::Sha512_224 => of::<sha2::Sha512_224>(each),
        Digest::Sha512_256 => of::<sha2::Sha512_256>(each),
    }
}

/// Gives `give` the bytes of `spans` of `file` in turn, each piece's work
/// charged before it's read.
fn pieces<F: SignedFile + ?Sized>(
    file: &F,
    spans: &[Range<u64>],
    budget: &mut Budget,
    give: &mut dyn FnMut(&[u8]),
) -> Result<(), Error> {
    for span in spans {
        let mut at = span.start;
        while at < span.end {
            let end = span.end.min(at.saturating_add(PIECE));
            budget.charge_work((end - at).div_ceil(WORK_BYTES))?;
            give(&read(file, at..end)?);
            at = end;
        }
    }
    Ok(())
}
