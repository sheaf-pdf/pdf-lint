//! An RSA PKCS#1 v1.5 signature's value, opened with its signer's public key
//! into the digest it's of (RFC 8017, 8.2.2). The arithmetic is `rsa`'s, and
//! so is the check that a value is a signature of a digest.

use cms::cert::x509::Certificate;
use cms::cert::x509::ext::pkix::SubjectKeyIdentifier;
use cms::signed_data::{SignerIdentifier, SignerInfo};
use der::asn1::{ObjectIdentifier, OctetString, UintRef};
use der::{Any, EncodingRules, Reader, SliceReader, Tag, Tagged};
use pdf_objects::limits::Budget;
use rsa::traits::PublicKeyParts;
use rsa::{BoxedUint, Pkcs1v15Sign, PublicKey};

use crate::ber;
use crate::integrity::{Digest, Stop, Unchecked};
use crate::signed::{digest_info, reader};

/// rsaEncryption, as a key's algorithm and as a signature's.
const RSA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");

/// A signature by a digest's name and RSA PKCS#1 v1.5 (RFC 8017, A.2.4): MD5,
/// SHA-1, and SHA-256, 384, 512, 224, 512/224 and 512/256.
const RSA_PKCS1: [ObjectIdentifier; 8] = [
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.4"),
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.5"),
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.11"),
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.12"),
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.13"),
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.14"),
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.15"),
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.16"),
];

/// How many bits a key's modulus may have: from what the oldest signers used,
/// to the most `rsa` takes by default. Reading a short one isn't trusting it.
const BITS: std::ops::RangeInclusive<usize> = 512..=8192;

/// The units of work an operation with a public key is charged for each byte
/// of its modulus: past what the dearest exponent `rsa` takes costs.
const WORK: u64 = 64;

/// A signature's value and the public key it opens with, which takes it to be
/// of a digest only by `rsa`'s own check ([`Value::signs`]).
pub(crate) struct Value {
    key: PublicKey,
    signature: Vec<u8>,
}

impl Value {
    /// `signer`'s value, with the key of its certificate among `certificates`,
    /// a SignedData's.
    pub(crate) fn of_signer(signer: &SignerInfo, certificates: Option<&Any>) -> Result<Self, Stop> {
        let algorithm = &signer.signature_algorithm.oid;
        if *algorithm != RSA && !RSA_PKCS1.contains(algorithm) {
            return Err(Unchecked::Algorithm(algorithm.to_string().into()).into());
        }
        let certificate = named(&signer.sid, certificates.ok_or(Unchecked::Key)?.value())?;
        Self::new(&certificate, signer.signature.as_bytes())
    }

    /// The value `contents`, an `adbe.x509.rsa_sha1` signature's, is: an OCTET
    /// STRING alone, and its certificate beside it, in the signature's `/Cert`
    /// (ISO 32000-2, 12.8.3.2).
    pub(crate) fn alone(contents: &[u8], certificate: Option<&[u8]>) -> Result<Self, Stop> {
        let signature: OctetString = reader(contents)?.decode()?;
        let certificate = certificate.ok_or(Unchecked::Key)?;
        let certificate = reader(certificate).and_then(|mut read| Ok(read.decode()?));
        let certificate: Certificate = certificate.map_err(|_| Unchecked::Key)?;
        Self::new(&certificate, signature.as_bytes())
    }

    /// `signature`, with `certificate`'s key.
    fn new(certificate: &Certificate, signature: &[u8]) -> Result<Self, Stop> {
        let key = certificate.tbs_certificate().subject_public_key_info();
        if key.algorithm.oid != RSA {
            return Err(Unchecked::Key.into());
        }
        let key = key.subject_public_key.as_bytes().ok_or(Unchecked::Key)?;
        let key = public_key(key).ok_or(Unchecked::Key)?;
        // One as long as the modulus and under it: a value that isn't would
        // be opened as another's, reduced by it.
        let under = signature.len() == key.size()
            && number(signature).is_some_and(|value| value < **key.n());
        if !under {
            return Err(Unchecked::Value.into());
        }
        Ok(Self {
            key,
            signature: signature.to_vec(),
        })
    }

    /// The digest it says it's of, and its algorithm, by the key alone: that
    /// it's a signature of it is [`signs`](Self::signs)' to say.
    pub(crate) fn opened(&self, budget: &mut Budget) -> Result<(ObjectIdentifier, Vec<u8>), Stop> {
        self.charge(budget)?;
        let value = number(&self.signature).ok_or(Unchecked::Value)?;
        let opened = rsa::hazmat::rsa_encrypt(&self.key, &value).map_err(|_| Unchecked::Value)?;
        let bytes = opened.to_be_bytes();
        // The number is as many bytes as the modulus' own words are.
        let block = &bytes[bytes.len() - self.key.size()..];
        let info = unpadded(block).ok_or(Unchecked::Value)?;
        let read = SliceReader::new(info).and_then(|mut info| {
            let read = info.sequence(digest_info)?;
            info.finish()?;
            Ok(read)
        });
        let (named, digest) = read.map_err(|_| Unchecked::Value)?;
        Ok((named, digest.as_bytes().to_vec()))
    }

    /// Whether it's a signature of `hash`, a digest by `digest`, by its key.
    pub(crate) fn signs(
        &self,
        digest: Digest,
        hash: &[u8],
        budget: &mut Budget,
    ) -> Result<bool, Stop> {
        self.charge(budget)?;
        let scheme = match digest {
            Digest::Md5 => Pkcs1v15Sign::new::<md5::Md5>(),
            Digest::Sha1 => Pkcs1v15Sign::new::<sha1_checked::Sha1>(),
            Digest::Sha224 => Pkcs1v15Sign::new::<sha2::Sha224>(),
            Digest::Sha256 => Pkcs1v15Sign::new::<sha2::Sha256>(),
            Digest::Sha384 => Pkcs1v15Sign::new::<sha2::Sha384>(),
            Digest::Sha512 => Pkcs1v15Sign::new::<sha2::Sha512>(),
            Digest::Sha512_224 => Pkcs1v15Sign::new::<sha2::Sha512_224>(),
            Digest::Sha512_256 => Pkcs1v15Sign::new::<sha2::Sha512_256>(),
        };
        Ok(self.key.verify(scheme, hash, &self.signature).is_ok())
    }

    fn charge(&self, budget: &mut Budget) -> Result<(), Stop> {
        Ok(budget.charge_work(WORK * self.key.size() as u64)?)
    }
}

/// The big-endian number `bytes` are.
fn number(bytes: &[u8]) -> Option<BoxedUint> {
    BoxedUint::from_be_slice(bytes, u32::try_from(8 * bytes.len()).ok()?).ok()
}

/// An RSAPublicKey (RFC 8017, A.1.1), of a size that's read here.
fn public_key(ber: &[u8]) -> Option<PublicKey> {
    if !ber::is_shallow(ber) {
        return None;
    }
    let mut key = SliceReader::new_with_encoding_rules(ber, EncodingRules::Ber).ok()?;
    let read = key.sequence(|key| Ok::<_, der::Error>((key.decode()?, key.decode()?)));
    let (modulus, exponent): (UintRef<'_>, UintRef<'_>) = read.ok()?;
    let (modulus, exponent) = (number(modulus.as_bytes())?, number(exponent.as_bytes())?);
    PublicKey::new_with_size_limits(modulus, exponent, BITS).ok()
}

/// What `block` pads (EMSA-PKCS1-v1_5, RFC 8017, 9.2): `00 01`, eight bytes
/// of `FF` or more, and `00` come before it.
fn unpadded(block: &[u8]) -> Option<&[u8]> {
    let padded = block.strip_prefix(&[0, 1])?;
    let padding = padded.iter().take_while(|&&b| b == 0xFF).count();
    if padding < 8 {
        return None;
    }
    padded[padding..].strip_prefix(&[0])
}

/// The certificate `signer` names among `certificates`, a set of them
/// (RFC 5652, 10.2.3), each read apart: what isn't an X.509 certificate is
/// passed over.
fn named(signer: &SignerIdentifier, certificates: &[u8]) -> Result<Certificate, Stop> {
    let mut certificates = reader(certificates)?;
    while !certificates.is_finished() {
        let choice: Any = certificates.decode()?;
        if choice.tag() != Tag::Sequence {
            continue;
        }
        let Ok(certificate) = choice.decode_as_encoding::<Certificate>(EncodingRules::Ber) else {
            continue;
        };
        let held = certificate.tbs_certificate();
        let named = match signer {
            SignerIdentifier::IssuerAndSerialNumber(id) => {
                held.issuer() == &id.issuer && held.serial_number() == &id.serial_number
            }
            SignerIdentifier::SubjectKeyIdentifier(id) => {
                let own = held.get_extension::<SubjectKeyIdentifier>();
                own.is_ok_and(|own| own.is_some_and(|(_, own)| own == *id))
            }
        };
        if named {
            return Ok(certificate);
        }
    }
    Err(Unchecked::Key.into())
}
