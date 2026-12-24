# Changelog

## 0.1.0-alpha.1 (unreleased)

First release. Until `0.1.0` stabilizes, alpha releases may include breaking API changes documented here; depend on the exact version (`=0.1.0-alpha.1`).

### Added

- `Signatures` and `Signatures::read`: a file's signatures, from its catalog and its form as `pdf-forms` read it: the signature fields that have a value, their own or inherited, a certification `/Perms /DocMDP` names and no field holds, and the usage rights apart (`Signatures::usage_rights`). A value that's there and doesn't read is a signature still, with no dictionary, and `Signatures::missing` says where the file says it has signatures and none was found.
- `Signature`: its field, its object's number, its dictionary, `SignatureKind`, `SubFilter`, and whether it certifies; and `Signature::claims`, what the signer wrote beside it (`Claims`), which nothing checks.
- `Fault`, told to a `pdf_objects::fault::Sink`, and `Error`.
