//! What a signature's `/Contents` says it's over: the digest a CMS SignedData
//! (RFC 5652) holds, or a timestamp token's (RFC 3161).
//!
//! It's read as BER, which real signatures take (indefinite lengths, a string
//! in pieces), and only as far as the digest needs: a certificate for a signer
//! with no signed attributes alone, one at a time, and revocation lists never.

use std::slice;

use cms::content_info::ContentInfo;
use cms::signed_data::{EncapsulatedContentInfo, SignedAttributes, SignerInfo};
use der::asn1::{ObjectIdentifier, OctetString};
use der::{Any, AnyRef, EncodingRules, Reader as _, SliceReader, Tag, TagNumber, Tagged};
use pdf_objects::limits::Budget;

use crate::ber;
use crate::integrity::{Digest, Stop, Unchecked, hashed};
use crate::value::Value;

/// id-signedData (RFC 5652, 5.1).
const SIGNED_DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.2");
/// id-messageDigest (RFC 5652, 11.2).
const MESSAGE_DIGEST: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.4");
/// id-ct-TSTInfo (RFC 3161, 2.4.2).
const TST_INFO: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.1.4");

/// The digests computed here by their own names (RFC 8017, appendix B.1), then
/// by those of an RSA signature with each (appendix A.2.4), which some signers
/// give where the digest's belongs.
const DIGESTS: [(ObjectIdentifier, Digest); 14] = {
    const fn named(oid: &str, digest: Digest) -> (ObjectIdentifier, Digest) {
        (ObjectIdentifier::new_unwrap(oid), digest)
    }
    [
        named("1.2.840.113549.2.5", Digest::Md5),
        named("1.3.14.3.2.26", Digest::Sha1),
        named("2.16.840.1.101.3.4.2.4", Digest::Sha224),
        named("2.16.840.1.101.3.4.2.1", Digest::Sha256),
        named("2.16.840.1.101.3.4.2.2", Digest::Sha384),
        named("2.16.840.1.101.3.4.2.3", Digest::Sha512),
        named("2.16.840.1.101.3.4.2.5", Digest::Sha512_224),
        named("2.16.840.1.101.3.4.2.6", Digest::Sha512_256),
        named("1.2.840.113549.1.1.4", Digest::Md5),
        named("1.2.840.113549.1.1.5", Digest::Sha1),
        named("1.2.840.113549.1.1.14", Digest::Sha224),
        named("1.2.840.113549.1.1.11", Digest::Sha256),
        named("1.2.840.113549.1.1.12", Digest::Sha384),
        named("1.2.840.113549.1.1.13", Digest::Sha512),
    ]
};

/// The digest `oid` names; [`Unchecked::Algorithm`] for one that isn't
/// computed here.
fn digest_named(oid: &ObjectIdentifier) -> Result<Digest, Unchecked> {
    (DIGESTS.iter().find(|(named, _)| named == oid))
        .map(|&(_, digest)| digest)
        .ok_or_else(|| Unchecked::Algorithm(oid.to_string().into()))
}

/// What a signature's value says it's over.
pub(crate) struct Claim {
    pub(crate) digest: Digest,
    /// The digest itself, as long as `digest`'s are.
    pub(crate) value: Vec<u8>,
    /// It holds content of its own, which the digest may be of.
    pub(crate) encapsulated: bool,
    /// The signature's value it was opened from, where no signed attribute
    /// holds the digest.
    pub(crate) opened: Option<Value>,
}

impl Claim {
    fn new(digest: Digest, value: &[u8]) -> Result<Self, Unchecked> {
        if value.len() != digest.len() {
            return Err(Unchecked::NoDigest);
        }
        Ok(Self {
            digest,
            value: value.to_vec(),
            encapsulated: false,
            opened: None,
        })
    }

    /// What `value` opens to with its own key.
    pub(crate) fn opened(value: Value, budget: &mut Budget) -> Result<Self, Stop> {
        let (named, digest) = value.opened(budget)?;
        Ok(Self {
            opened: Some(value),
            ..Self::new(digest_named(&named)?, &digest)?
        })
    }
}

/// A SignedData, as far as it's read.
pub(crate) struct Signed {
    content: EncapsulatedContentInfo,
    /// Its certificates, as they're written.
    certificates: Option<Any>,
    signer: SignerInfo,
}

impl Signed {
    /// The first value in `contents`, a signature's `/Contents`: the zeros a
    /// signer that reserved room for it leaves after it are passed over.
    pub(crate) fn read(contents: &[u8]) -> Result<Self, Stop> {
        let whole: ContentInfo = reader(contents)?.decode()?;
        if whole.content_type != SIGNED_DATA || whole.content.tag() != Tag::Sequence {
            return Err(Unchecked::Malformed.into());
        }
        let mut parts = reader(whole.content.value())?;
        // The version, and the digests its signers use.
        let _: (AnyRef<'_>, AnyRef<'_>) = (parts.decode()?, parts.decode()?);
        let content = parts.decode()?;
        // The certificates and the revocation lists.
        let mut certificates = None;
        while Tag::peek(&parts)?.is_context_specific() {
            let set: Any = parts.decode()?;
            if set.tag().number() == TagNumber(0) {
                certificates = Some(set);
            }
        }
        let signers: Any = parts.decode()?;
        signers.tag().assert_eq(Tag::Set)?;
        // One alone is read: of more, only that they're there.
        let mut signers = reader(signers.value())?;
        if signers.is_finished() {
            return Err(Unchecked::Signers.into());
        }
        let signer = signers.decode()?;
        if !signers.is_finished() {
            return Err(Unchecked::Signers.into());
        }
        Ok(Self {
            content,
            certificates,
            signer,
        })
    }

    /// The digest it says the file's bytes have: of a timestamp token, its
    /// imprint, once the token's own digest is held to the content the imprint
    /// is in (RFC 5652, 5.4).
    pub(crate) fn claim(&self, budget: &mut Budget) -> Result<Claim, Stop> {
        if self.content.econtent_type == TST_INFO {
            let info = self.content.econtent.as_ref();
            let info = octets(info.ok_or(Unchecked::Malformed)?)?;
            let claim = imprint(&info)?;
            self.hold(&info, budget)?;
            return Ok(claim);
        }
        Ok(Claim {
            encapsulated: self.content.econtent.is_some(),
            ..self.content_digest(budget)?
        })
    }

    /// What an `adbe.pkcs7.sha1` signature says (ISO 32000-2, 12.8.3.3.1): its
    /// content is the SHA-1 digest of the file's bytes, and its own digest is
    /// of that content, which is held to it here. One whose content is
    /// anything else is read as any other signature.
    pub(crate) fn sha1_claim(&self, budget: &mut Budget) -> Result<Claim, Stop> {
        let content = match &self.content.econtent {
            Some(content) if content.tag() == Tag::OctetString => content,
            _ => return self.claim(budget),
        };
        let length = Digest::Sha1.len();
        // As it's written, or in pieces, which are longer than it is.
        let content = match content.value() {
            whole if whole.len() == length => whole.to_vec(),
            _ => octets(content)?,
        };
        if content.len() != length {
            return self.claim(budget);
        }
        self.hold(&content, budget)?;
        Ok(Claim::new(Digest::Sha1, &content)?)
    }

    /// Holds its own digest to `content`, its content:
    /// [`Unchecked::Encapsulated`] where it's of something else, so that what
    /// the content says of the file isn't what was signed.
    fn hold(&self, content: &[u8], budget: &mut Budget) -> Result<(), Stop> {
        let own = self.content_digest(budget)?;
        let whole = 0..content.len() as u64;
        let hash = hashed(own.digest, content, slice::from_ref(&whole), budget)?;
        let signed = match &own.opened {
            Some(value) => value.signs(own.digest, &hash, budget)?,
            None => true,
        };
        if hash != own.value || !signed {
            return Err(Unchecked::Encapsulated.into());
        }
        Ok(())
    }

    /// The digest of its content: what its signed attributes hold, or, of one
    /// that signs none, what its value is of (RFC 5652, 5.4).
    fn content_digest(&self, budget: &mut Budget) -> Result<Claim, Stop> {
        match &self.signer.signed_attrs {
            Some(attributes) => self.message_digest(attributes),
            None => Claim::opened(
                Value::of_signer(&self.signer, self.certificates.as_ref())?,
                budget,
            ),
        }
    }

    /// The digest its signed attributes hold.
    fn message_digest(&self, attributes: &SignedAttributes) -> Result<Claim, Stop> {
        let digest = digest_named(&self.signer.digest_alg.oid)?;
        let mut held = attributes.iter().filter(|a| a.oid == MESSAGE_DIGEST);
        let (Some(attribute), None) = (held.next(), held.next()) else {
            return Err(Unchecked::NoDigest.into());
        };
        let [value] = attribute.values.as_slice() else {
            return Err(Unchecked::NoDigest.into());
        };
        let value: OctetString = value.decode_as_encoding(EncodingRules::Ber)?;
        Ok(Claim::new(digest, value.as_bytes())?)
    }
}

/// `ber`, walked before anything reads it.
pub(crate) fn reader(ber: &[u8]) -> Result<SliceReader<'_>, Stop> {
    if !ber.is_empty() && !ber::is_shallow(ber) {
        return Err(Unchecked::Malformed.into());
    }
    Ok(SliceReader::new_with_encoding_rules(
        ber,
        EncodingRules::Ber,
    )?)
}

/// A timestamp token's messageImprint, out of its content, the TSTInfo `info`
/// (RFC 3161, 2.4.2).
fn imprint(info: &[u8]) -> Result<Claim, Stop> {
    let (named, value) = reader(info)?.sequence(|info| {
        // The version, and the authority's policy.
        let _: (AnyRef<'_>, AnyRef<'_>) = (info.decode()?, info.decode()?);
        let imprint = info.sequence(digest_info)?;
        while !info.is_finished() {
            let _: AnyRef<'_> = info.decode()?;
        }
        Ok::<_, Stop>(imprint)
    })?;
    Ok(Claim::new(digest_named(&named)?, value.as_bytes())?)
}

/// A digest beside its algorithm: a MessageImprint, or a DigestInfo.
pub(crate) fn digest_info(
    info: &mut SliceReader<'_>,
) -> der::Result<(ObjectIdentifier, OctetString)> {
    let named = info.sequence(|algorithm| {
        let named = algorithm.decode()?;
        // Its parameters, which no digest's change.
        let _: Option<AnyRef<'_>> = algorithm.decode()?;
        Ok::<_, der::Error>(named)
    })?;
    Ok((named, info.decode()?))
}

/// The bytes of `content`, an OCTET STRING that holds a SEQUENCE: joined where
/// it's in pieces, which is where it starts as an OCTET STRING itself, as the
/// parser gives the pieces as they're written.
fn octets(content: &Any) -> Result<Vec<u8>, Stop> {
    content.tag().assert_eq(Tag::OctetString)?;
    let value = content.value();
    if value.first() != Some(&0x04) {
        return Ok(value.to_vec());
    }
    let mut pieces = reader(value)?;
    let mut joined = Vec::with_capacity(value.len());
    while !pieces.is_finished() {
        let piece: OctetString = pieces.decode()?;
        joined.extend_from_slice(piece.as_bytes());
    }
    Ok(joined)
}
