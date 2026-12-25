# Changelog

## 0.1.0-alpha.1 (unreleased)

First release. Until `0.1.0` stabilizes, alpha releases may include breaking API changes documented here; depend on the exact version (`=0.1.0-alpha.1`).

### Added

- `Signatures` and `Signatures::read`: a file's signatures, from its catalog and its form as `pdf-forms` read it: the signature fields that have a value, their own or inherited, a certification `/Perms /DocMDP` names and no field holds, and the usage rights apart (`Signatures::usage_rights`). A value that's there and doesn't read is a signature still, with no dictionary, but for an empty string, which signs nothing; and `Signatures::missing` says where the file says it has signatures and none was found.
- `Signature`: its field, its object's number, its dictionary, `SignatureKind`, `SubFilter`, and whether it certifies; and `Signature::claims`, what the signer wrote beside it (`Claims`), which nothing checks.
- `Signature::permits_in` and `Permits`: what a signature permits after it, `Access` by its DocMDP references and its fields' `/Lock`, and the fields it locks (`Lock`, `Names`), the strictest of all that hold it, read from the revision it signed, where it's found by its `/ByteRange` and `/Contents`. Where that can't be known, an entry of it written twice among them, it permits nothing, and `Unproven` says why; and whether it certified that revision is none where that isn't known.
- `Signature::rights_in`, `UsageRights` and `Rights`: what a usage rights signature grants, read from the revision it signed.
- `SeedValue::read` and `Lock::read`: what a signature field asks of a signature made in it, its `/SV` (`SeedValue`, `CertSeed`, and what they hold) and its `/Lock` (`FieldLock`), whether it's signed or not.
- `SignedFile`, `FileError`, `Layout` and `RevisionEnd`: a signed file as its caller gives it, its bytes by range (`[u8]` is one), and where its header is and its revisions end. A file that doesn't give its bytes is `Error::File`.
- `Signature::shape`, `Signature::shape_at` and `Shape`: whether a signature's `/ByteRange` leaves out its `/Contents` and nothing else (`Gap`, `GapFault`), and whether it ends with the file, a revision, an end-of-file mark that no revision has, or elsewhere (`End`), what its offsets count from (`Origin`), and why either can't be told (`Unplaced`). `Shape::covers` gives what the range covers whole (`Covered`), only where the gap is exact.
- `Signature::integrity` and `Integrity`: whether the bytes a signature's `/ByteRange` names hash to the digest its value holds, a CMS signature's messageDigest, a timestamp token's imprint, or, of a signature with no signed attributes, what its RSA PKCS#1 v1.5 value opens to, the deprecated `adbe.pkcs7.sha1` and `adbe.x509.rsa_sha1` among them: intact, broken, or not to be told, and why (`Unchecked`); with the digest they were held to (`Checked`, `Digest`), and what the offsets were counted from (`Shape::same_bytes`). It doesn't say a signature is valid: the signature over a value's signed attributes isn't checked.
- `sig_impact` and `Impact`: what a change to a file (`Change`: `Written`, `Changes`, and the fields changed) would do to a signature, by what it permits: `Allowed`, `Noted`, `Flagged` or `Breaks`. Validation data and document timestamps are allowed by any signature whose permissions are known. `Impact::given` says where a signature's bytes don't match already (`ImpactGiven`), and `UsageRights::allow` whether usage rights outlast a change. It wasn't checked against Acrobat.
- `Fault`, told to a `pdf_objects::fault::Sink`, and `Error`.
- What isn't here: whether the signer's key made a signature, its certificate and whom to trust, timestamps' authorities, revocation, what was changed since it was signed, and signing.
