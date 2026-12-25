//! Whether signed bytes are held to be as they were signed: signed files with
//! a byte changed, a timestamp, ranges of every shape, what openssl signed,
//! what can't be told, and hostile values.

use std::cell::RefCell;

use pdf_fixtures::signed::der;
use pdf_objects::limits::{BudgetExhausted, WORK_BYTES};
use rsa::{BoxedUint, PublicKey};
use sha2::{Sha256, Sha512};

use super::openssl::{DATA, DETACHED, MODULUS, NO_ATTRIBUTES, PRIVATE, STREAMED, TOKEN};
use super::*;
use crate::ber::Header;
use crate::integrity::PARSED;
use crate::{
    Checked, Covered, Digest, FileError, Integrity, Layout, Origin, SignedFile, Unchecked, Unplaced,
};

const SEQUENCE: u8 = 0x30;
const SET: u8 = 0x31;
const OCTETS: u8 = 0x04;
const NULL: [u8; 2] = [0x05, 0];

const DATA_TYPE: &str = "1.2.840.113549.1.7.1";
const TST_INFO: &str = "1.2.840.113549.1.9.16.1.4";
const MESSAGE_DIGEST: &str = "1.2.840.113549.1.9.4";
const MD5: &str = "1.2.840.113549.2.5";
const SHA1: &str = "1.3.14.3.2.26";
const SHA256: &str = "2.16.840.1.101.3.4.2.1";
const SHA512: &str = "2.16.840.1.101.3.4.2.3";
/// Of 32 bytes, as SHA-256 is, and not computed here.
const GOST: &str = "1.2.643.7.1.1.2.2";
const RSA: &str = "1.2.840.113549.1.1.1";
const RSA_PSS: &str = "1.2.840.113549.1.1.10";
const ECDSA_SHA256: &str = "1.2.840.10045.4.3.2";
const EC_KEY: &str = "1.2.840.10045.2.1";

pub(super) fn hex(digits: &str) -> Vec<u8> {
    let nibble = |b: u8| char::from(b).to_digit(16).expect("hexadecimal") as u8;
    let (pairs, []) = digits.as_bytes().as_chunks::<2>() else {
        panic!("an odd digit");
    };
    pairs
        .iter()
        .map(|&[a, b]| nibble(a) << 4 | nibble(b))
        .collect()
}

/// An object identifier's DER.
fn oid(dotted: &str) -> Vec<u8> {
    let arcs: Vec<u32> = dotted.split('.').map(|arc| arc.parse().unwrap()).collect();
    let mut out = vec![];
    for arc in std::iter::once(arcs[0] * 40 + arcs[1]).chain(arcs[2..].iter().copied()) {
        let groups = (0..5).rev().map(|n| (arc >> (7 * n) & 0x7F) as u8);
        let mut groups = groups.skip_while(|&g| g == 0).peekable();
        if groups.peek().is_none() {
            out.push(0);
        }
        while let Some(group) = groups.next() {
            out.push(if groups.peek().is_some() {
                group | 0x80
            } else {
                group
            });
        }
    }
    der(0x06, &out)
}

fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
    der(SEQUENCE, &parts.concat())
}

/// An algorithm of no parameters.
fn algorithm(named: &str) -> Vec<u8> {
    seq(&[oid(named), NULL.to_vec()])
}

/// A CMS SignedData as these tests write it.
#[derive(Clone)]
struct Cms {
    content_type: &'static str,
    content: Option<Vec<u8>>,
    digest: &'static str,
    /// The values of each messageDigest attribute; none for no signed
    /// attributes.
    digests: Option<Vec<Vec<Vec<u8>>>>,
    signers: usize,
    /// How the signer names its certificate.
    signer: Vec<u8>,
    /// The certificates, one after another.
    certificates: Vec<u8>,
    /// The signature's algorithm, and its value.
    signed_by: &'static str,
    signature: Vec<u8>,
}

impl Cms {
    /// A detached signature of `value`, a digest by `digest`.
    fn new(digest: &'static str, value: &[u8]) -> Self {
        Self {
            content_type: DATA_TYPE,
            content: None,
            digest,
            digests: Some(vec![vec![der(OCTETS, value)]]),
            signers: 1,
            signer: seq(&[seq(&[]), der(0x02, &[1])]),
            certificates: seq(&[]),
            signed_by: RSA,
            signature: vec![0; 64],
        }
    }

    /// A timestamp token whose imprint is `value`, by `digest`: what its own
    /// signed attributes hold is the digest of the TSTInfo the imprint is in.
    fn token(digest: &'static str, value: &[u8]) -> Self {
        let info = tst_info(digest, value);
        Self {
            content_type: TST_INFO,
            digests: Self::new(SHA256, &sha256(&info)).digests,
            content: Some(info),
            ..Self::new(SHA256, &[])
        }
    }

    /// A signature of no signed attributes, whose value is `signature` by the
    /// key of `certificate`.
    fn valued(signature: Vec<u8>, certificate: Vec<u8>) -> Self {
        Self {
            digests: None,
            certificates: certificate,
            signature,
            ..Self::new(SHA256, &[])
        }
    }

    fn der(&self) -> Vec<u8> {
        let attributes = self.digests.as_ref().map(|digests| {
            let one =
                |values: &Vec<Vec<u8>>| seq(&[oid(MESSAGE_DIGEST), der(SET, &values.concat())]);
            der(0xA0, &digests.iter().map(one).collect::<Vec<_>>().concat())
        });
        let signer = seq(&[
            der(0x02, &[1]),
            self.signer.clone(),
            algorithm(self.digest),
            attributes.unwrap_or_default(),
            algorithm(self.signed_by),
            der(OCTETS, &self.signature),
        ]);
        let content = self.content.as_ref();
        let content = content.map(|content| der(0xA0, &der(OCTETS, content)));
        let signed = seq(&[
            der(0x02, &[1]),
            der(SET, &algorithm(self.digest)),
            seq(&[oid(self.content_type), content.unwrap_or_default()]),
            // Certificates, and a revocation list, which nothing reads.
            der(0xA0, &self.certificates),
            der(0xA1, &seq(&[])),
            der(SET, &signer.repeat(self.signers)),
        ]);
        seq(&[oid("1.2.840.113549.1.7.2"), der(0xA0, &signed)])
    }
}

/// A positive INTEGER's DER.
fn integer(bytes: &[u8]) -> Vec<u8> {
    der(
        0x02,
        &[&[0], bytes].concat()[usize::from(bytes[0] < 0x80)..],
    )
}

/// A certificate of the key `modulus` and `exponent`, by the algorithm `key`,
/// with the issuer and the serial number [`Cms::new`]'s signer has. Nothing
/// signed it.
fn certificate(key: &str, modulus: &[u8], exponent: &[u8]) -> Vec<u8> {
    let key_bits = seq(&[integer(modulus), integer(exponent)]);
    let time = der(0x17, b"261224120000Z");
    let held = seq(&[
        der(0xA0, &der(0x02, &[2])),
        der(0x02, &[1]),
        algorithm(SHA256),
        seq(&[]),
        seq(&[time.clone(), time]),
        seq(&[]),
        seq(&[algorithm(key), der(0x03, &[&[0][..], &key_bits].concat())]),
    ]);
    seq(&[held, algorithm(SHA256), der(0x03, &[0; 9])])
}

/// The test key's certificate.
fn own_certificate() -> Vec<u8> {
    certificate(RSA, &hex(MODULUS), &[1, 0, 1])
}

/// `block`, as many bytes as the test key's modulus, to the power of the test
/// key's private exponent.
fn raised(block: &[u8]) -> Vec<u8> {
    let number = |bytes: &[u8]| BoxedUint::from_be_slice(bytes, 1024).unwrap();
    let key = PublicKey::new_unchecked(number(&hex(MODULUS)), number(&hex(PRIVATE)));
    let raised = rsa::hazmat::rsa_encrypt(&key, &number(block)).unwrap();
    raised.to_be_bytes().to_vec()
}

/// The test key's signature of `info`, a DigestInfo.
fn value(info: &[u8]) -> Vec<u8> {
    let padding = vec![0xFF; 128 - 3 - info.len()];
    raised(&[&[0, 1][..], &padding, &[0], info].concat())
}

/// A DigestInfo of `digest`, by `named`.
fn info(named: &str, digest: &[u8]) -> Vec<u8> {
    seq(&[algorithm(named), der(OCTETS, digest)])
}

/// A TSTInfo whose messageImprint is `value`, by `digest`.
fn tst_info(digest: &str, value: &[u8]) -> Vec<u8> {
    seq(&[
        der(0x02, &[1]),
        oid("1.2.3.4"),
        seq(&[algorithm(digest), der(OCTETS, value)]),
        der(0x02, &[1]),
        der(0x18, b"20261224120000Z"),
    ])
}

fn sha256(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

/// A detached signature of `signed`.
fn detached(signed: &[u8]) -> Vec<u8> {
    Cms::new(SHA256, &sha256(signed)).der()
}

/// `der`, each constructed value's length made indefinite, as real signers
/// write.
fn indefinite(der: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < der.len() {
        let header = Header::read(&der[at..]).unwrap();
        let inside = at + header.len;
        let end = inside + header.length.unwrap();
        if header.constructed {
            out.extend([der[at], 0x80]);
            out.extend(indefinite(&der[inside..end]));
            out.extend([0, 0]);
        } else {
            out.extend(&der[at..end]);
        }
        at = end;
    }
    out
}

/// An `adbe.pkcs7.sha1` signature of `signed`: its content is the SHA-1
/// digest of it, and its messageDigest is of that content.
fn sha1_held(signed: &[u8]) -> Cms {
    let content = sha1_checked::Sha1::digest(signed).to_vec();
    Cms {
        content: Some(content.clone()),
        ..Cms::new(SHA256, &sha256(&content))
    }
}

/// [`DATA`] signed whole by `contents`, encoded as `sub_filter`, with
/// `/Cert` where there's one.
fn encoded(sub_filter: &str, contents: &[u8], certificate: Option<Object>) -> Object {
    let whole = made(&[0, DATA.len() as i64], contents);
    let mut dict = whole.as_dict().unwrap().clone();
    dict.set("SubFilter", Object::name(sub_filter));
    if let Some(certificate) = certificate {
        dict.set("Cert", certificate);
    }
    dict.into()
}

/// Values of a signature of `signed`, for the fuzz body to begin from.
pub(crate) fn values(signed: &[u8]) -> Vec<Vec<u8>> {
    let token = Cms::token(SHA512, &Sha512::digest(signed)).der();
    let encapsulated = Cms {
        content: Some(sha256(signed)),
        ..Cms::new(SHA256, &sha256(&sha256(signed)))
    };
    vec![
        Cms::valued(value(&info(SHA256, &sha256(signed))), own_certificate()).der(),
        detached(signed),
        indefinite(&detached(signed)),
        indefinite(&token),
        token,
        encapsulated.der(),
        sha1_held(signed).der(),
        // One alone, and the certificate the body gives it after it.
        [
            der(
                OCTETS,
                &value(&info(SHA1, &sha1_checked::Sha1::digest(signed))),
            ),
            own_certificate(),
        ]
        .concat(),
    ]
}

/// A signature of `range` whose `/Contents` is `contents`, in no file.
fn made(range: &[i64], contents: &[u8]) -> Object {
    let range: Vec<Object> = range.iter().map(|&n| n.into()).collect();
    dict! { "ByteRange" => range, "Contents" => Object::hex(contents) }.into()
}

/// The integrity over `file` of the signature whose dictionary is `value`.
fn over<F: SignedFile + ?Sized>(
    value: Object,
    file: &F,
    header: u64,
    budget: &mut Budget,
) -> Result<Integrity, Error> {
    let store = Store::new([(1, field("a", dict! { "V" => value }))]);
    let catalog = catalog(&[1], 3);
    let (signatures, _) = read(&store, &catalog, Rules::Iso);
    let layout = Layout {
        header,
        revisions: &[],
    };
    signatures.signed()[0].integrity(file, &layout, budget)
}

/// The integrity of [`DATA`] signed whole by `contents`.
fn of(contents: &[u8]) -> Integrity {
    let range = [0, DATA.len() as i64];
    over(made(&range, contents), DATA, 0, &mut Budget::default()).unwrap()
}

/// The integrity of each signature of the PDF file `file`, and its shape at
/// the origin that was checked.
fn whole(file: &[u8]) -> Vec<(Integrity, Option<Covered>)> {
    let mut read = Vec::new();
    shape::each(file, |signature, layout| {
        let budget = &mut Budget::default();
        let integrity = signature.integrity(file, layout, budget).unwrap();
        assert_eq!(budget.memory_used(), 0);
        let covered = match &integrity {
            Integrity::Intact(checked) | Integrity::Broken(checked) => {
                let shape = signature.shape_at(checked.origin, file, layout, budget);
                let shape = shape.unwrap();
                assert!(shape.same_bytes(checked));
                shape.covers()
            }
            Integrity::Unknown(_) => None,
        };
        read.push((integrity, covered));
    });
    read
}

const fn checked(digest: Digest) -> Checked {
    Checked {
        digest,
        origin: Origin::Header,
    }
}

const INTACT: Integrity = Integrity::Intact(checked(Digest::Sha256));
const BROKEN: Integrity = Integrity::Broken(checked(Digest::Sha256));

const fn unknown(why: Unchecked) -> Integrity {
    Integrity::Unknown(why)
}

/// A file with one signature, whose value `contents` makes.
fn signed_by(contents: impl FnOnce(&[u8]) -> Vec<u8>) -> Vec<u8> {
    let mut root = catalog(&[2], 3);
    root.set("Type", Object::name("Catalog"));
    let objects: [(u32, Body); 3] = [
        (1, root.into()),
        (2, field("a", dict! { "V" => reference(4) }).into()),
        (4, approval().into()),
    ];
    let slot = Slot {
        object: 4,
        room: 1_200,
    };
    signed(&objects, trailer(), slot, contents)
}

/// The place of `wanted` in `file`.
fn find(file: &[u8], wanted: &[u8]) -> usize {
    let mut windows = file.windows(wanted.len());
    windows.position(|w| w == wanted).expect("it's there")
}

/// A signed file is as it was signed until a byte of what's signed changes,
/// before or after the value: a byte of the value's own padding, in the gap,
/// changes nothing; and an update leaves what was signed as it was.
#[test]
fn a_signed_byte_changed_breaks_a_signature() {
    let file = signed_by(detached);
    assert_eq!(whole(&file), [(INTACT, Some(Covered::File))]);
    let flipped = |at: usize| {
        let mut file = file.clone();
        file[at] ^= 1;
        whole(&file)
    };
    let reason = find(&file, b"PPKLite");
    assert_eq!(flipped(reason), [(BROKEN, Some(Covered::File))]);
    let after = file.len() - 1;
    assert_eq!(flipped(after)[0].0, BROKEN);
    let gap = find(&file, b"0000>");
    assert_eq!(flipped(gap), [(INTACT, Some(Covered::File))]);

    let page = dict! { "Type" => Object::name("Page") };
    let later = updated(&file, &[(3, page.into())], &[], trailer());
    assert_eq!(whole(&later), [(INTACT, Some(Covered::Revision(0)))]);
}

/// Every digest computed is, and named as it is; the names of an RSA signature
/// by one name it too. The old two are read, and said to be weak.
#[test]
fn each_digest_is_computed() {
    use md5::Md5;
    use sha1_checked::Sha1;
    use sha2::{Sha224, Sha384, Sha512_224, Sha512_256};
    let rows: [(Digest, &[&str], Vec<u8>); 8] = [
        (
            Digest::Md5,
            &[MD5, "1.2.840.113549.1.1.4"],
            Md5::digest(DATA).to_vec(),
        ),
        (
            Digest::Sha1,
            &[SHA1, "1.2.840.113549.1.1.5"],
            Sha1::digest(DATA).to_vec(),
        ),
        (
            Digest::Sha224,
            &["2.16.840.1.101.3.4.2.4", "1.2.840.113549.1.1.14"],
            Sha224::digest(DATA).to_vec(),
        ),
        (
            Digest::Sha256,
            &[SHA256, "1.2.840.113549.1.1.11"],
            sha256(DATA),
        ),
        (
            Digest::Sha384,
            &["2.16.840.1.101.3.4.2.2", "1.2.840.113549.1.1.12"],
            Sha384::digest(DATA).to_vec(),
        ),
        (
            Digest::Sha512,
            &[SHA512, "1.2.840.113549.1.1.13"],
            Sha512::digest(DATA).to_vec(),
        ),
        (
            Digest::Sha512_224,
            &["2.16.840.1.101.3.4.2.5"],
            Sha512_224::digest(DATA).to_vec(),
        ),
        (
            Digest::Sha512_256,
            &["2.16.840.1.101.3.4.2.6"],
            Sha512_256::digest(DATA).to_vec(),
        ),
    ];
    for (digest, names, value) in rows {
        assert_eq!(value.len(), digest.len());
        for &name in names {
            let intact = Integrity::Intact(checked(digest));
            assert_eq!(of(&Cms::new(name, &value).der()), intact, "{name}");
            assert_eq!(of(&Cms::token(name, &value).der()), intact, "{name}");
            let mut other = value.clone();
            other[0] ^= 1;
            let broken = Integrity::Broken(checked(digest));
            assert_eq!(of(&Cms::new(name, &other).der()), broken, "{name}");
        }
        // Signed with no attributes, by its own name: rsa's writing of it.
        let signed = |digest| self::value(&info(names[0], digest));
        let valued = |digest| Cms::valued(signed(digest), own_certificate()).der();
        assert_eq!(of(&valued(&value)), Integrity::Intact(checked(digest)));
        let mut other = value.clone();
        other[0] ^= 1;
        assert_eq!(of(&valued(&other)), Integrity::Broken(checked(digest)));
        assert_eq!(digest.is_weak(), matches!(digest.name(), "MD5" | "SHA-1"));
    }
}

/// What openssl signed is as it signed it, and broken by a byte changed; or,
/// where it holds the bytes it signed, is still its own content's.
#[test]
fn what_openssl_signed_is_intact() {
    let encapsulated = unknown(Unchecked::Encapsulated);
    for (value, once_changed) in [
        (DETACHED, BROKEN),
        (NO_ATTRIBUTES, BROKEN),
        (TOKEN, BROKEN),
        (STREAMED, encapsulated),
    ] {
        let value = hex(value);
        assert_eq!(of(&value), INTACT);
        let mut changed = DATA.to_vec();
        changed[3] ^= 1;
        let range = [0, DATA.len() as i64];
        let budget = &mut Budget::default();
        let read = over(made(&range, &value), &changed[..], 0, budget);
        assert_eq!(read, Ok(once_changed));
    }
}

/// A signature of no attributes is opened with the key of the certificate it
/// names, by its issuer and number or by its key's identifier, whichever of
/// its certificates that is.
#[test]
fn a_value_is_opened_with_the_certificate_it_names() {
    let signed = value(&info(SHA256, &sha256(DATA)));
    let own = own_certificate();
    // One that doesn't read, an attribute certificate, another's.
    let others = [
        seq(&[]),
        der(0xA2, &seq(&[])),
        hex(DETACHED)[58..58 + 567].to_vec(),
        own.clone(),
    ];
    assert_eq!(
        of(&Cms::valued(signed.clone(), others.concat()).der()),
        INTACT
    );
    for name in ["1.2.840.113549.1.1.5", "1.2.840.113549.1.1.11"] {
        let cms = Cms {
            signed_by: name,
            ..Cms::valued(signed.clone(), own.clone())
        };
        assert_eq!(of(&cms.der()), INTACT, "{name}");
    }

    // openssl's certificate, of the same key, by its identifier.
    let theirs = &others[2];
    let at = find(theirs, &[0x04, 0x16, 0x04, 0x14]) + 4;
    let identifier = |bytes: &[u8]| Cms {
        signer: der(0x80, bytes),
        ..Cms::valued(signed.clone(), others[..3].concat())
    };
    assert_eq!(of(&identifier(&theirs[at..at + 20]).der()), INTACT);
    assert_eq!(of(&identifier(&[7; 20]).der()), unknown(Unchecked::Key));
    // It names no certificate there is by its issuer, nor one by its number.
    let mut numbered = own;
    let at = find(&numbered, &[0x02, 1, 2, 0x02, 1, 1]) + 5;
    numbered[at] = 2;
    for certificates in [others[..3].concat(), numbered] {
        let absent = Cms::valued(signed.clone(), certificates);
        assert_eq!(of(&absent.der()), unknown(Unchecked::Key));
    }
}

/// A value that isn't its key's of a digest is unknown, and so is one whose
/// key isn't read, whatever the bytes are.
#[test]
fn a_value_that_does_not_open_is_unknown() {
    let digest = sha256(DATA);
    let signed = value(&info(SHA256, &digest));
    let modulus = hex(MODULUS);
    let e = [1, 0, 1];
    let own = own_certificate();
    let key = |modulus: &[u8], exponent: &[u8]| certificate(RSA, modulus, exponent);
    let long = |bytes: usize| [&[0x80][..], &vec![0; bytes - 2], &[1]].concat();
    let mut even = modulus.clone();
    even[127] ^= 1;
    let mut other = modulus.clone();
    other[60] ^= 1;
    let short = &long(63);
    let keys = [
        ("none", vec![]),
        ("one that isn't RSA's", certificate(EC_KEY, &modulus, &e)),
        ("one of 504 bits", key(short, &e)),
        ("one of 8200 bits", key(&long(1_025), &e)),
        ("an even modulus", key(&even, &e)),
        ("an even exponent", key(&modulus, &[1, 0, 0])),
        ("an exponent of one", key(&modulus, &[1])),
        ("an exponent past 33 bits", key(&modulus, &[2, 0, 0, 0, 1])),
        ("an exponent past 64 bits", key(&modulus, &long(9))),
    ];
    for (what, certificate) in keys {
        let read = of(&Cms::valued(signed.clone(), certificate).der());
        assert_eq!(read, unknown(Unchecked::Key), "{what}");
    }

    let padded = |ones: usize, start: &[u8], info: &[u8]| {
        let mut block = [start, &vec![0xFF; ones], &[0], info].concat();
        block.resize(128, 0);
        raised(&block)
    };
    // A DigestInfo of so many bytes in all, its algorithm's parameters long.
    let long_info = |len: usize| {
        let parameters = der(OCTETS, &vec![0; len - 51]);
        let info = seq(&[seq(&[oid(SHA256), parameters]), der(OCTETS, &digest)]);
        assert_eq!(info.len(), len);
        info
    };
    let own_info = info(SHA256, &digest);
    let no_null = seq(&[seq(&[oid(SHA256)]), der(OCTETS, &digest)]);
    let values = [
        ("zeros", vec![0; 128]),
        ("a byte short", signed[..127].to_vec()),
        ("a byte long", [&[0][..], &signed].concat()),
        ("the modulus", modulus.clone()),
        (
            "seven bytes of padding",
            padded(7, &[0, 1], &long_info(118)),
        ),
        ("another block's type", padded(74, &[0, 2], &own_info)),
        ("bytes after its digest", padded(73, &[0, 1], &own_info)),
        ("no digest", value(&digest)),
    ];
    // Nor are other bytes broken by one: it says nothing of any.
    let mut changed = DATA.to_vec();
    changed[3] ^= 1;
    let both = |value: Vec<u8>| {
        let value = made(
            &[0, DATA.len() as i64],
            &Cms::valued(value, own.clone()).der(),
        );
        [DATA, &changed].map(|file| {
            let budget = &mut Budget::default();
            over(value.clone(), file, 0, budget).unwrap()
        })
    };
    for (what, value) in values {
        let neither = [unknown(Unchecked::Value), unknown(Unchecked::Value)];
        assert_eq!(both(value), neither, "{what}");
    }
    // These open to a digest, by an algorithm written as `rsa` doesn't have
    // it: enough to say that other bytes aren't it, and no more.
    for value in [value(&no_null), padded(8, &[0, 1], &long_info(117))] {
        assert_eq!(both(value), [unknown(Unchecked::Value), BROKEN]);
    }
    // Another key's certificate, of the same name.
    let read = of(&Cms::valued(signed.clone(), key(&other, &e)).der());
    assert_eq!(read, unknown(Unchecked::Value));

    let digests = [(GOST, &digest[..], Unchecked::Algorithm(GOST.into()))];
    let digests = digests
        .into_iter()
        .chain([(SHA256, &digest[1..], Unchecked::NoDigest)]);
    for (named, digest, why) in digests {
        let read = of(&Cms::valued(value(&info(named, digest)), own.clone()).der());
        assert_eq!(read, unknown(why));
    }
    for named in [RSA_PSS, ECDSA_SHA256] {
        let cms = Cms {
            signed_by: named,
            ..Cms::valued(signed.clone(), own.clone())
        };
        assert_eq!(of(&cms.der()), unknown(Unchecked::Algorithm(named.into())));
    }
}

/// A value as long as its key's modulus and past it is no signature, though
/// it's another's once the modulus is taken from it: nothing's said of the
/// bytes by it.
#[test]
fn a_value_past_its_modulus_is_unknown() {
    let modulus = hex(MODULUS);
    let past = (0..100_u32).find_map(|n| {
        let mut sum = value(&info(SHA256, &sha256(&n.to_be_bytes())));
        let mut carry = 0;
        for (byte, more) in sum.iter_mut().zip(&modulus).rev() {
            let added = u16::from(*byte) + u16::from(*more) + carry;
            (*byte, carry) = (added as u8, added >> 8);
        }
        (carry == 0).then_some(sum)
    });
    let cms = Cms::valued(past.expect("one is short enough"), own_certificate());
    assert_eq!(of(&cms.der()), unknown(Unchecked::Value));
}

/// An `adbe.pkcs7.sha1` signature's content is the SHA-1 digest of the file's
/// bytes, and its own digest, by any algorithm, is of that content (ISO
/// 32000-2, 12.8.3.3.1): both hold where it's intact.
#[test]
fn a_digest_held_as_content_is_the_bytes() {
    let of = |cms: &Cms, file: &[u8]| {
        let value = encoded("adbe.pkcs7.sha1", &cms.der(), None);
        over(value, file, 0, &mut Budget::default()).unwrap()
    };
    let intact = Integrity::Intact(checked(Digest::Sha1));
    let broken = Integrity::Broken(checked(Digest::Sha1));
    let held = sha1_held(DATA);
    assert_eq!(of(&held, DATA), intact);
    let mut changed = DATA.to_vec();
    changed[3] ^= 1;
    assert_eq!(of(&held, &changed), broken);

    // With no signed attributes, the value signs the content's digest.
    let content = held.content.clone().unwrap();
    let valued = |digest: &[u8]| Cms {
        content: Some(content.clone()),
        ..Cms::valued(value(&info(SHA256, digest)), own_certificate())
    };
    assert_eq!(of(&valued(&sha256(&content)), DATA), intact);
    assert_eq!(of(&valued(&sha256(&content)), &changed), broken);

    // A digest that isn't its content's says nothing of the bytes.
    let encapsulated = unknown(Unchecked::Encapsulated);
    let apart = Cms {
        content: Some(content.clone()),
        ..Cms::new(SHA256, &sha256(DATA))
    };
    assert_eq!(of(&apart, DATA), encapsulated);
    assert_eq!(of(&valued(&sha256(DATA)), DATA), encapsulated);
    // Nor does a value of it that isn't its key's.
    let unsigned = seq(&[seq(&[oid(SHA256)]), der(OCTETS, &sha256(&content))]);
    let unsigned = Cms {
        signature: value(&unsigned),
        ..valued(&[])
    };
    assert_eq!(of(&unsigned, DATA), encapsulated);

    // Content that's no SHA-1 digest is any signature's; none is detached.
    let other = Cms {
        content: Some(sha256(DATA)),
        ..Cms::new(SHA256, &sha256(&sha256(DATA)))
    };
    assert_eq!(of(&other, DATA), encapsulated);
    let beside = Cms {
        content: Some(sha256(DATA)),
        ..Cms::new(SHA256, &sha256(DATA))
    };
    assert_eq!(of(&beside, DATA), INTACT);
    assert_eq!(of(&Cms::new(SHA256, &sha256(DATA)), DATA), INTACT);
    // And by any other name the content is its own.
    assert_eq!(super::integrity::of(&held.der()), encapsulated);
}

/// A held digest is read in the pieces BER may have it in, and one that starts
/// as a piece would isn't taken for them.
#[test]
fn a_held_digest_is_read_whole_or_in_pieces() {
    let starts_as_a_piece = (0..5_000_u32)
        .map(u32::to_be_bytes)
        .find(|bytes| sha1_checked::Sha1::digest(bytes)[0] == OCTETS);
    let starts_as_a_piece = starts_as_a_piece.expect("one in 256 does");
    for signed in [DATA, &starts_as_a_piece] {
        let held = sha1_held(signed);
        let content = held.content.as_ref().unwrap();
        let ber = indefinite(&held.der());
        let at = find(&ber, &der(OCTETS, content));
        let (a, b) = content.split_at(7);
        let pieces = [&[0x24, 0x80][..], &der(OCTETS, a), &der(OCTETS, b), &[0, 0]].concat();
        let pieces = [&ber[..at], &pieces, &ber[at + 22..]].concat();
        for ber in [ber, pieces] {
            let mut dict = made(&[0, signed.len() as i64], &ber)
                .as_dict()
                .unwrap()
                .clone();
            dict.set("SubFilter", Object::name("adbe.pkcs7.sha1"));
            let read = over(dict.into(), signed, 0, &mut Budget::default());
            assert_eq!(read, Ok(Integrity::Intact(checked(Digest::Sha1))));
        }
    }
}

/// An `adbe.x509.rsa_sha1` signature is an RSA value alone, opened with the
/// certificate in `/Cert`: the only one, or the first of an array (ISO
/// 32000-2, 12.8.3.2, Table 255). Its digest needn't be SHA-1.
#[test]
fn a_value_alone_is_opened_with_the_certificate_beside_it() {
    let of = |contents: &[u8], certificate: Option<Object>, file: &[u8]| {
        let value = encoded("adbe.x509.rsa_sha1", contents, certificate);
        over(value, file, 0, &mut Budget::default()).unwrap()
    };
    let sha1 = sha1_checked::Sha1::digest(DATA);
    let alone = der(OCTETS, &value(&info(SHA1, &sha1)));
    let padded = [&alone[..], &[0; 40]].concat();
    let own = || Object::hex(own_certificate());
    let intact = Integrity::Intact(checked(Digest::Sha1));
    let broken = Integrity::Broken(checked(Digest::Sha1));
    let mut changed = DATA.to_vec();
    changed[3] ^= 1;
    let theirs = Object::hex(&hex(DETACHED)[58..58 + 567]);
    for certificate in [
        own(),
        vec![own()].into(),
        vec![own(), 7.into()].into(),
        theirs,
    ] {
        assert_eq!(of(&padded, Some(certificate.clone()), DATA), intact);
        assert_eq!(of(&padded, Some(certificate), &changed), broken);
    }
    let sha256 = der(OCTETS, &value(&info(SHA256, &sha256(DATA))));
    assert_eq!(of(&sha256, Some(own()), DATA), INTACT);

    let none: Vec<Object> = vec![];
    for certificate in [
        None,
        Some(7.into()),
        Some(none.into()),
        Some(vec![Object::from(7), own()].into()),
        Some(Object::hex(b"0")),
        Some(Object::hex([])),
    ] {
        assert_eq!(of(&alone, certificate, DATA), unknown(Unchecked::Key));
    }
    let malformed = unknown(Unchecked::Malformed);
    for contents in [&alone[..40], &detached(DATA), &[0; 40]] {
        assert_eq!(of(contents, Some(own()), DATA), malformed);
    }
    // The certificate is parsed within the same limits.
    let value = encoded("adbe.x509.rsa_sha1", &alone, Some(own()));
    let memory = PARSED * (alone.len() + own_certificate().len());
    let read = |memory| {
        let budget = &mut Bounds::DEFAULT.with_memory(memory).budget();
        over(value.clone(), DATA, 0, budget).unwrap()
    };
    assert_eq!(read(memory - 1), unknown(Unchecked::Limit));
    assert_eq!(read(memory), intact);
}

/// `/Cert` is read through references, in objects of their own.
#[test]
fn a_certificate_by_reference_is_read() {
    let sha1 = sha1_checked::Sha1::digest(DATA);
    let alone = der(OCTETS, &value(&info(SHA1, &sha1)));
    let signature = encoded("adbe.x509.rsa_sha1", &alone, Some(reference(3)));
    for third in [
        Object::hex(own_certificate()),
        vec![reference(4), reference(5)].into(),
    ] {
        let store = Store::new([
            (1, field("a", dict! { "V" => reference(2) })),
            (2, signature.clone()),
            (3, third),
            (4, Object::hex(own_certificate())),
        ]);
        let catalog = catalog(&[1], 3);
        for rules in [Rules::Iso, Rules::Pdfium] {
            let (signatures, _) = read(&store, &catalog, rules);
            let budget = &mut Budget::default();
            let read = signatures.signed()[0].integrity(DATA, &Layout::default(), budget);
            assert_eq!(read, Ok(Integrity::Intact(checked(Digest::Sha1))));
        }
    }
}

/// Each time a key opens or checks a value its work is charged first: 64 units
/// a byte of its modulus.
#[test]
fn a_key_is_charged_for() {
    let cms = Cms::valued(value(&info(SHA256, &sha256(DATA))), own_certificate()).der();
    let range = [0, DATA.len() as i64];
    let read = |work: u64| {
        let budget = &mut Bounds::DEFAULT.with_work(work).budget();
        let read = over(made(&range, &cms), DATA, 0, budget);
        assert_eq!(budget.memory_used(), 0);
        (read, budget.work_used())
    };
    let hashed = (DATA.len() as u64).div_ceil(WORK_BYTES);
    let opened = 1 + cms.len() as u64 + 64 * 128;
    let whole = opened + hashed + 64 * 128;
    assert_eq!(read(whole), (Ok(INTACT), whole));
    for (work, used) in [
        (whole - 1, opened + hashed),
        (opened - 1, 1 + cms.len() as u64),
    ] {
        let (read, spent) = read(work);
        assert!(matches!(
            read,
            Err(Error::Budget(BudgetExhausted::Work { .. }))
        ));
        assert_eq!(spent, used);
    }
}

/// A timestamp is checked by the imprint in its token, not by the digest its
/// signed attributes hold, which is of the token's own content, and is held to
/// that: an imprint written over in a token that was signed says nothing.
#[test]
fn a_timestamp_is_held_to_its_imprint() {
    let file = signed_by(|signed| Cms::token(SHA512, &Sha512::digest(signed)).der());
    let intact = Integrity::Intact(checked(Digest::Sha512));
    assert_eq!(whole(&file), [(intact, Some(Covered::File))]);
    let mut file = file;
    let at = find(&file, b"PPKLite");
    file[at] ^= 1;
    let broken = Integrity::Broken(checked(Digest::Sha512));
    assert_eq!(whole(&file)[0].0, broken);

    // The imprint made to match, and the digest of what it's in left as it
    // was: with signed attributes, and with a value alone.
    let honest = Cms::token(SHA256, &sha256(b"what was stamped"));
    let written_over = Cms {
        content: Some(tst_info(SHA256, &sha256(DATA))),
        ..honest.clone()
    };
    let encapsulated = unknown(Unchecked::Encapsulated);
    assert_eq!(of(&written_over.der()), encapsulated);
    assert_eq!(of(&indefinite(&written_over.der())), encapsulated);
    let broken = Integrity::Broken(checked(Digest::Sha256));
    assert_eq!(of(&honest.der()), broken);
    let valued = |content: &[u8]| Cms {
        content_type: TST_INFO,
        content: Some(tst_info(SHA256, &sha256(DATA))),
        ..Cms::valued(value(&info(SHA256, &sha256(content))), own_certificate())
    };
    let stamped = tst_info(SHA256, &sha256(DATA));
    assert_eq!(of(&valued(&stamped).der()), INTACT);
    assert_eq!(of(&valued(b"another").der()), encapsulated);
    // A digest of the content that isn't computed can't be held to it.
    let gost = Cms {
        digest: GOST,
        ..Cms::token(SHA256, &sha256(DATA))
    };
    assert_eq!(of(&gost.der()), unknown(Unchecked::Algorithm(GOST.into())));

    // A token of no content, and of content that's no TSTInfo.
    let token = Cms::token(SHA256, &sha256(DATA));
    let empty = Cms {
        content: None,
        ..token.clone()
    };
    assert_eq!(of(&empty.der()), unknown(Unchecked::Malformed));
    let other = Cms {
        content: Some(seq(&[oid(SHA256)])),
        ..token
    };
    assert_eq!(of(&other.der()), unknown(Unchecked::Malformed));
}

/// A value is read as BER, as real signers write it: lengths that are
/// indefinite, content in pieces, and the zeros of its room after it.
#[test]
fn ber_is_read() {
    let padded = |ber: Vec<u8>| [ber, vec![0; 64]].concat();
    assert_eq!(of(&padded(indefinite(&detached(DATA)))), INTACT);
    let token = Cms::token(SHA256, &sha256(DATA));
    let ber = indefinite(&token.der());
    assert_eq!(of(&padded(ber.clone())), INTACT);

    let info = token.content.as_ref().unwrap();
    let written = der(OCTETS, info);
    let (a, b) = info.split_at(30);
    let pieces = [vec![0x24, 0x80], der(OCTETS, a), der(OCTETS, b), vec![0, 0]].concat();
    let at = find(&ber, &written);
    let ber = [&ber[..at], &pieces, &ber[at + written.len()..]].concat();
    assert_eq!(of(&padded(ber)), INTACT);
}

/// What can't be told is said to be so, and why: nothing of it is broken.
#[test]
fn what_cannot_be_checked_is_unknown() {
    let good = Cms::new(SHA256, &sha256(DATA));
    let with = |digests: &[&[&[u8]]]| {
        let value = |value: &&[u8]| der(OCTETS, value);
        let digests = digests
            .iter()
            .map(|values| values.iter().map(value).collect());
        Cms {
            digests: Some(digests.collect()),
            ..good.clone()
        }
    };
    let digest = &sha256(DATA)[..];
    let content = |content: &[u8], digest: &[u8]| Cms {
        content: Some(content.to_vec()),
        ..Cms::new(SHA256, digest)
    };
    let signers = |signers| Cms {
        signers,
        ..good.clone()
    };
    let rows: [(&str, Cms, Unchecked); 9] = [
        ("no signer", signers(0), Unchecked::Signers),
        ("two signers", signers(2), Unchecked::Signers),
        ("no digest", with(&[]), Unchecked::NoDigest),
        (
            "two digests",
            with(&[&[digest], &[digest]]),
            Unchecked::NoDigest,
        ),
        (
            "a digest of two values",
            with(&[&[digest, digest]]),
            Unchecked::NoDigest,
        ),
        ("a digest of none", with(&[&[]]), Unchecked::NoDigest),
        (
            "a digest cut short",
            with(&[&[&digest[..20]]]),
            Unchecked::NoDigest,
        ),
        (
            "an algorithm that isn't computed",
            Cms::new(GOST, digest),
            Unchecked::Algorithm(GOST.into()),
        ),
        (
            "content that's what was signed",
            content(b"content", &sha256(b"content")),
            Unchecked::Encapsulated,
        ),
    ];
    for (what, cms, why) in rows {
        assert_eq!(of(&cms.der()), unknown(why), "{what}");
    }
    let gost = Cms::token(GOST, digest).der();
    assert_eq!(of(&gost), unknown(Unchecked::Algorithm(GOST.into())));
    let short = Cms::token(SHA256, &digest[1..]).der();
    assert_eq!(of(&short), unknown(Unchecked::NoDigest));
    // Content beside a digest that is the bytes': the bytes are as signed.
    assert_eq!(of(&content(b"content", digest).der()), INTACT);

    // No CMS: nothing, zeros, another value, another type, a value cut off.
    let whole = good.der();
    let other = seq(&[oid(DATA_TYPE), der(0xA0, &der(OCTETS, b"1"))]);
    let enveloped = {
        let signed = oid("1.2.840.113549.1.7.2");
        let at = find(&whole, &signed);
        let mut whole = whole.clone();
        whole[at + signed.len() - 1] = 3;
        whole
    };
    for contents in [
        &[][..],
        &[0; 40],
        b"signature",
        &other,
        &enveloped,
        &whole[..whole.len() - 1],
    ] {
        assert_eq!(of(contents), unknown(Unchecked::Malformed), "{contents:?}");
    }
}

/// What a dictionary hasn't is said as a shape's is; and a value written twice
/// is neither.
#[test]
fn a_dictionary_with_no_range_or_value_is_unknown() {
    let value = detached(DATA);
    let range = [0, DATA.len() as i64];
    let whole = made(&range, &value);
    let without = |key: &str| {
        let mut dict = whole.as_dict().unwrap().clone();
        dict.remove(key);
        Object::from(dict)
    };
    let with = |key: &str, value: Object| {
        let mut dict = whole.as_dict().unwrap().clone();
        dict.set(key, value);
        Object::from(dict)
    };
    let range_of = |numbers: &[i64]| made(numbers, &value);
    let nine: Vec<i64> = [0, 1].repeat(9);
    let rows = [
        (Object::from(7), Unplaced::Unreadable),
        (without("ByteRange"), Unplaced::NoRange),
        (
            with("ByteRange", vec![Object::from(0), Object::from(1.5)].into()),
            Unplaced::NoRange,
        ),
        (range_of(&[]), Unplaced::BadRange),
        (range_of(&[0, 1, 2]), Unplaced::BadRange),
        (range_of(&[0, -1]), Unplaced::BadRange),
        (range_of(&nine), Unplaced::BadRange),
        (without("Contents"), Unplaced::NoContents),
        (with("Contents", Object::from(7)), Unplaced::NoContents),
    ];
    for (value, why) in rows {
        let read = over(value, DATA, 0, &mut Budget::default());
        assert_eq!(read, Ok(unknown(Unchecked::Unplaced(why))), "{why}");
    }
    for key in ["Contents", "ByteRange"] {
        let mut dict = whole.as_dict().unwrap().clone();
        let again = dict.get(key).unwrap().clone();
        dict.push(key, again);
        let read = over(dict.into(), DATA, 0, &mut Budget::default());
        assert_eq!(read, Ok(unknown(Unchecked::Unplaced(Unplaced::Twice))));
    }
}

/// A `/ByteRange` is hashed as it's given, in its order, whatever its shape,
/// where every byte it names is in the file and none is hashed for nothing.
/// One that runs past the file's end is never broken, nor intact by the bytes
/// that are left.
#[test]
fn ranges_are_hashed_as_they_are_given() {
    let bytes: Vec<u8> = (0..100).collect();
    let b = &bytes[..];
    let far = i64::MAX;
    let past = || unknown(Unchecked::PastEnd);
    let rows: [(&[i64], Vec<u8>, Integrity); 16] = [
        // As a signer writes it.
        (&[0, 10, 20, 80], [&b[..10], &b[20..]].concat(), INTACT),
        (&[0, 10, 20, 80], b.to_vec(), BROKEN),
        // One run; two that aren't about a value; out of order.
        (&[0, 100], b.to_vec(), INTACT),
        (&[5, 10, 60, 3], [&b[5..15], &b[60..63]].concat(), INTACT),
        (&[60, 3, 5, 10], [&b[60..63], &b[5..15]].concat(), INTACT),
        (&[60, 3, 5, 10], [&b[5..15], &b[60..63]].concat(), BROKEN),
        // Overlapping, no more in all than the file has; and more.
        (&[0, 50, 25, 50], [&b[..50], &b[25..75]].concat(), INTACT),
        (
            &[0, 100, 0, 1],
            [b, &b[..1]].concat(),
            unknown(Unchecked::Overlaps),
        ),
        // No byte at all, which hashes too.
        (&[0, 0, 0, 0], vec![], INTACT),
        (&[0, 0, 0, 0], b.to_vec(), BROKEN),
        // A run of no byte is past nothing.
        (&[0, 100, 500, 0], b.to_vec(), INTACT),
        // Past the end, whether what's left would match or not.
        (&[0, 10, 20, 81], [&b[..10], &b[20..]].concat(), past()),
        (&[0, 10, 20, 200], b.to_vec(), past()),
        (&[0, 10, 500, 10], b[..10].to_vec(), past()),
        (&[far, far], vec![], past()),
        (&[far, 1], vec![], past()),
    ];
    for (range, signed, expected) in rows {
        let value = made(range, &detached(&signed));
        let read = over(value, b, 0, &mut Budget::default());
        assert_eq!(read, Ok(expected), "{range:?}");
    }
}

/// With bytes before the header, a range is counted from the header, then from
/// the first byte, and the answer says by which it holds.
#[test]
fn bytes_before_the_header_are_counted_or_not() {
    let file = b"abcdefghij";
    let at = |range: &[i64], signed: &[u8], header| {
        let value = made(range, &detached(signed));
        over(value, &file[..], header, &mut Budget::default()).unwrap()
    };
    let start = Checked {
        digest: Digest::Sha256,
        origin: Origin::Start,
    };
    assert_eq!(at(&[0, 4], b"defg", 3), INTACT);
    assert_eq!(at(&[0, 4], b"abcd", 3), Integrity::Intact(start));
    // By neither: the header's, as every offset is by the standard.
    assert_eq!(at(&[0, 4], b"bcde", 3), BROKEN);
    // Past the end by the header, and whole by the first byte.
    assert_eq!(at(&[0, 10], file, 3), Integrity::Intact(start));
    assert_eq!(at(&[0, 10], b"else", 3), unknown(Unchecked::PastEnd));
    assert_eq!(at(&[0, 11], file, 3), unknown(Unchecked::PastEnd));
    // Past any number there is, which is no smaller one.
    assert_eq!(at(&[5, 4], b"efgh", u64::MAX), unknown(Unchecked::PastEnd));
    let far = i64::MAX;
    assert_eq!(at(&[far, far], b"abcd", 6), unknown(Unchecked::PastEnd));
    // One origin, where the header is the first byte.
    assert_eq!(at(&[0, 10], file, 0), INTACT);
    assert_eq!(at(&[0, 4], b"defg", 0), BROKEN);
}

/// A range that fits its value counted one way, and whose digest matches
/// counted the other: neither answer covers for the other.
#[test]
fn a_gap_by_one_origin_and_a_digest_by_the_other_are_told_apart() {
    // Signed with its header first, by a digest of what the same offsets name
    // once three bytes are put before it.
    let mark = [0xEF, 0xBB, 0xBF];
    let other = signed_by(|_| vec![]);
    let range = {
        let gap = find(&other, b"/Contents <") + 10;
        let end = gap + 2 + 2 * 1_200;
        [0..gap, end..other.len()]
    };
    let shifted = [&mark[..], &other].concat();
    let named = range.map(|span| shifted[span].to_vec()).concat();
    let file = [&mark[..], &signed_by(|_| detached(&named))].concat();
    // The first run is as it was, and the second is now three bytes on.
    let (start, end) = (find(&file, b"/Contents <") + 10, file.len());
    let mut met = false;
    shape::each(&file, |signature, layout| {
        assert_eq!(layout.header, 3);
        let budget = &mut Budget::default();
        let shape = signature.shape(&file[..], layout, budget).unwrap();
        assert_eq!(
            (shape.covers(), shape.origin),
            (Some(Covered::File), Origin::Header)
        );
        let integrity = signature.integrity(&file[..], layout, budget).unwrap();
        let Integrity::Intact(checked) = integrity else {
            panic!("{integrity:?} of {start} to {end}");
        };
        assert_eq!(checked.origin, Origin::Start);
        assert!(!shape.same_bytes(&checked));
        let same = signature.shape_at(checked.origin, &file[..], layout, budget);
        let same = same.unwrap();
        assert!(same.same_bytes(&checked));
        assert_eq!(same.covers(), None);
        met = true;
    });
    assert!(met);
}

/// Bytes put before a signed file's header leave it as it was signed.
#[test]
fn a_file_with_bytes_before_its_header_is_read_as_it_was_signed() {
    let mark = [0xEF, 0xBB, 0xBF];
    let before = [&mark[..], &signed_by(detached)].concat();
    assert_eq!(whole(&before), [(INTACT, Some(Covered::File))]);
    let mut changed = before.clone();
    changed[find(&before, b"PPKLite")] ^= 1;
    assert_eq!(whole(&changed), [(BROKEN, Some(Covered::File))]);
}

/// A file that says what's asked of it, and gives as many bytes as it's told.
struct Given<'a> {
    bytes: &'a [u8],
    asked: RefCell<Vec<u64>>,
    short: u64,
}

impl SignedFile for Given<'_> {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(
        &self,
        range: std::ops::Range<u64>,
    ) -> Result<std::borrow::Cow<'_, [u8]>, FileError> {
        self.asked.borrow_mut().push(range.end - range.start);
        self.bytes.read_at(range.start..range.end - self.short)
    }
}

/// A file is asked for a piece at a time, each charged before it's read, a
/// unit each 64 bytes; and one that gives fewer bytes than it was asked for is
/// an error, not a signature that's broken.
#[test]
fn a_file_is_hashed_in_pieces_that_are_charged() {
    let bytes = vec![7; (600 << 10) + 1];
    let len = bytes.len() as u64;
    let value = detached(&bytes);
    let parsed = value.len() as u64;
    let given = |short| Given {
        bytes: &bytes,
        asked: RefCell::default(),
        short,
    };
    let signature = made(&[0, len as i64], &value);
    let file = given(0);
    let budget = &mut Budget::default();
    assert_eq!(over(signature.clone(), &file, 0, budget), Ok(INTACT));
    assert_eq!(*file.asked.borrow(), [256 << 10, 256 << 10, (88 << 10) + 1]);
    let units = 1 + parsed + len.div_ceil(WORK_BYTES);
    assert_eq!((budget.work_used(), budget.memory_used()), (units, 0));
    // One that's broken takes as much: with no byte before the header there's
    // no other origin to try.
    let broken = made(&[0, len as i64], &detached(b"other bytes"));
    let budget = &mut Budget::default();
    assert_eq!(over(broken, &given(0), 0, budget), Ok(BROKEN));
    assert_eq!(budget.work_used(), units);

    // What's short by a unit reads no byte it can't pay for.
    let file = given(0);
    let budget = &mut Bounds::DEFAULT.with_work(units - 1).budget();
    let spent = over(signature.clone(), &file, 0, budget);
    assert!(matches!(
        spent,
        Err(Error::Budget(BudgetExhausted::Work { .. }))
    ));
    assert_eq!(file.asked.borrow().len(), 2);

    let read = over(signature, &given(1), 0, &mut Budget::default());
    let words = "the file gave 262143 bytes of the 262144 asked for";
    assert_eq!(read, Err(Error::File(FileError::new(words))));
}

/// Thousands of signatures, each over the whole file: what they hash runs the
/// call's work out, and that's the error, after as many as it pays for.
#[test]
fn many_signatures_over_one_file_end_with_the_budget() {
    let bytes = vec![7; 64 << 10];
    let value = detached(&bytes);
    let each = 1 + value.len() as u64 + (64 << 10) / WORK_BYTES;
    let signature = made(&[0, 64 << 10], &value);
    let store = Store::new([(1, field("a", dict! { "V" => signature }))]);
    let catalog = catalog(&[1], 3);
    let (signatures, _) = read(&store, &catalog, Rules::Iso);
    let budget = &mut Bounds::DEFAULT.with_work(100 * each + 7).budget();
    let layout = Layout::default();
    let mut read = 0;
    let ended = (0..5_000).find_map(|_| {
        let checked = signatures.signed()[0].integrity(&bytes[..], &layout, budget);
        read += u64::from(checked == Ok(INTACT));
        checked.err()
    });
    assert!(matches!(ended, Some(Error::Budget(_))), "{ended:?}");
    assert_eq!(read, 100);
    assert!(budget.work_used() >= 100 * each);
}

/// A `/Contents` longer than an item may be, or than the memory left lets it
/// be parsed in, is that signature's alone, told before any of it is parsed;
/// and one past the work left is the call's.
#[test]
fn a_value_past_the_bounds_is_not_parsed() {
    let value = [detached(DATA), vec![0; 1_000]].concat();
    let range = [0, DATA.len() as i64];
    let read = |bounds: Bounds| {
        let budget = &mut bounds.budget();
        let read = over(made(&range, &value), DATA, 0, budget);
        assert_eq!(budget.memory_used(), 0);
        (read, budget.work_used())
    };
    let len = value.len();
    let limit = (Ok(unknown(Unchecked::Limit)), 1);
    assert_eq!(read(Bounds::DEFAULT.with_stream_bytes(len - 1)), limit);
    assert_eq!(read(Bounds::DEFAULT.with_stream_bytes(len)).0, Ok(INTACT));
    assert_eq!(read(Bounds::DEFAULT.with_memory(PARSED * len - 1)), limit);
    assert_eq!(
        read(Bounds::DEFAULT.with_memory(PARSED * len)).0,
        Ok(INTACT)
    );
    let (past, used) = read(Bounds::DEFAULT.with_work(len as u64));
    assert!(matches!(
        past,
        Err(Error::Budget(BudgetExhausted::Work { .. }))
    ));
    assert_eq!(used, 1);
}

/// Parsing is charged past the most it's known to take: an attribute's values,
/// two bytes each, in a vector of `n` as it grows to `2n`, beside two copies
/// of the bytes.
#[test]
fn parsing_is_charged_past_what_its_least_values_take() {
    let grown = 3 * size_of::<::der::Any>() / 2;
    assert!(PARSED > grown + 2, "{PARSED} for {grown} and two copies");
}

/// Bytes whose SHA-1 digest others have too: the first of the two messages
/// Gaëtan Leurent and Thomas Peyrin published ("SHA-1 is a
/// Shambles", 2020), as RustCrypto's `sha1-checked` has it among its tests
/// (`sha-mbles-1.bin`, copyright 2024-2025 The RustCrypto Project Developers,
/// MIT OR Apache-2.0).
const COLLIDES: &str = "\
    99040d047fe81780012000ff4b65792069732070617274206f66206120636f6c6c697369\
    6f6e212049742773206120747261702179c61af0afcc054515d9274e7307624b1dc7fb23\
    988bb8de8b575dba7b9eab31c1674b6d974378a827732ff5851c76a2e60772b5a47ce1ea\
    c40bb993c12d8c70e24a4f8d5fcdedc1b32c9cf19e31af2429759d42e4dfdb31719f5876\
    23ee552939b6dcdc459fca53553b70f87ede30a247ea3af6c759a2f20b320d760db64ff4\
    79084fd3ccb3cdd48362d96a9c430617caff6c36c637e53fde28417f626fec54ed7943a4\
    6e5f5730f2bb38fb1df6e0090010d00e24ad78bf92641993608e8d158a789f34c46fe1e6\
    027f35a4cbfb827076c50eca0e8b7cca69bb2c2b790259f9bf9570dd8d4437a3115faff7\
    c3cac09ad25266055c27104755178eaeff825a2caa2acfb5de64ce7641dc59a541a9fc9c\
    756756e2e23dc713c8c24c9790aa6b0e38a7f55f14452a1ca2850ddd9562fd9a18ad4249\
    6aa97008f74672f68ef461eb88b09933d626b4f918749cc027fddd6c425fc4216835d013\
    4d15285bab2cb784a4f7cbb4fb514d4bf0f6237cf00a9e9f132b9a066e6fd17f6c429874\
    78586ff651af96747fb426b9872b9a88e4063f59bb334cc00650f83a80c42751b71974d3\
    00fc2819a2e8f1e32c1b51cb18e6bfc4db9baef675d4aaf5b1574a047f8f6dd2ec153a93\
    412293974d928f88ced9363cfef97ce2e742bf34c96b8ef3875676fea5cca8e5f7dea0ba\
    b2413d4de00ee71ee01f162bdb6d1eafd925e6aebaae6a354ef17cf205a404fbdb12fc45\
    4d41fdd95cf2459664a2ad032d1da60a73264075d7f1e0d6c1403ae7a0d861df3fe57071\
    88dd5e07d1589b9f8b6630553f8fc352b3e0c27da80bddba4c64020d";

/// The fuzz body's values are what they're to be, so that a run begins from
/// each.
#[test]
fn the_seeds_are_of_what_they_sign() {
    let read: Vec<Integrity> = values(DATA).iter().map(|value| of(value)).collect();
    let sha512 = Integrity::Intact(checked(Digest::Sha512));
    let encapsulated = || unknown(Unchecked::Encapsulated);
    let mut expected = vec![INTACT, INTACT, INTACT, sha512.clone(), sha512];
    // The last two are read by the names the body gives a value as well.
    expected.extend([encapsulated(), encapsulated()]);
    expected.push(unknown(Unchecked::Malformed));
    assert_eq!(read, expected);
}

/// Bytes made to share their SHA-1 digest with others are neither intact nor
/// broken, whatever digest the signature holds.
#[test]
fn a_known_collision_is_unknown() {
    let bytes = hex(COLLIDES);
    let len = bytes.len() as i64;
    // Both messages', as their authors have it, and none's.
    for digest in ["8ac60ba76f1999a1ab70223f225aefdc78d4ddc0", &"07".repeat(20)] {
        for range in [&[0, len][..], &[0, 100, 100, len - 100]] {
            let value = made(range, &Cms::new(SHA1, &hex(digest)).der());
            let read = over(value, &bytes[..], 0, &mut Budget::default());
            assert_eq!(read, Ok(unknown(Unchecked::Collision)));
        }
    }
    // By another digest they're bytes like any others.
    let value = made(&[0, len], &detached(&bytes));
    let read = over(value, &bytes[..], 0, &mut Budget::default());
    assert_eq!(read, Ok(INTACT));
}

/// A hostile value ends as unknown, broken or intact, never in a panic: one
/// nested past what a stack holds, and real ones cut anywhere, and with any
/// byte changed.
#[test]
fn hostile_values_are_unknown_not_a_crash() {
    let deep = [[0x30, 0x80].repeat(200_000), vec![0; 400_000]].concat();
    assert_eq!(of(&deep), unknown(Unchecked::Malformed));
    // Nested past what's walked, where the parser would go on.
    let within = |depth: usize| {
        let deep = [[0x30, 0x80].repeat(depth), vec![0; 2 * depth]].concat();
        // The certificates' set, which holds an empty one here.
        let ber = indefinite(&detached(DATA));
        let at = find(&ber, &[0xA0, 0x80, 0x30, 0x80, 0, 0, 0, 0]);
        [&ber[..at + 2], &deep, &ber[at + 6..]].concat()
    };
    assert_eq!(of(&within(20)), INTACT);
    assert_eq!(of(&within(40)), unknown(Unchecked::Malformed));
    // Nested as deep inside a token's content, which is a string to what
    // reads the token.
    let token = Cms {
        content: Some([[0x30, 0x80].repeat(1_000), vec![0; 2_000]].concat()),
        ..Cms::token(SHA256, &[])
    };
    assert_eq!(of(&token.der()), unknown(Unchecked::Malformed));

    let token = indefinite(&Cms::token(SHA256, &sha256(DATA)).der());
    for value in [token, detached(DATA), hex(STREAMED)] {
        for cut in 0..value.len() {
            assert_eq!(of(&value[..cut]), unknown(Unchecked::Malformed), "{cut}");
        }
        for at in 0..value.len() {
            for flip in [0x01, 0x80, 0xFF] {
                let mut value = value.clone();
                value[at] ^= flip;
                let _ = of(&value);
            }
        }
    }
}
