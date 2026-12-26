# pdf-signatures

PDF digital signatures (ISO 32000-2, §12.8): which signatures a file has, what each one's dictionary says, what it permits after it, how much of the file it's over, and whether those bytes are still the ones it holds the digest of, read under ISO 32000-2's rules or as PDFium reads the same objects.

**Nothing here says a signature is valid, or whom to trust.** A signature dictionary is words in a file anyone can write, the digest in its value among them: this crate reads them, and names what it reads as what the file says. Whether the signer's key signed that digest, whose certificate it is, and whether you trust it are questions the crate doesn't answer yet.

It works over borrowed `pdf-objects` values and any `pdf_objects::Resolve` provider, on a form `pdf-forms` has read. It does no file I/O, uses no network, and takes no private key.

## What It Does

- **Finds a file's signatures (`Signatures::read`):** the form's signature fields that have a value, their own or inherited, in the order of its fields; then a certification `/Perms /DocMDP` names and no field holds; and usage rights (`/Perms /UR3`, or the older `/UR`) apart from them (`Signatures::usage_rights`).
  - **A signature that doesn't read is one still.** A field whose `/V` is there and damaged, in a loop of references, or no dictionary is listed with none (`Signature::dict`), whatever value it would inherit, and told (`Fault::UnreadableSignature`). `null`, and a reference to no object, is no value; nor is an empty string, which the root of some forms passes down to every field, those nobody signed among them (told as `Fault::WrongType` alone).
  - **None found isn't told as none where the file says otherwise.** `Signatures::missing` says where the form's `/SigFlags` says it has a signature field and it has none, or its `/AcroForm` is there and doesn't read; and a file that takes a password is `Error::Unreadable`.
  - A field on a page and in no `/Fields` is found where the form was read with its pages (`pdf_forms::Form::read_on`) under `Rules::Pdfium`, which makes it the form's. Under `Rules::Iso` it's no field of the form: that read tells it, and `missing` says so where `/SigFlags` does.
- **Says what a signature is:** its field and its object's number, whether it's a signature or a document timestamp (`SignatureKind`), how its value is encoded (`SubFilter`), and whether this revision has it as a certification (`Signature::certifies`).
- **Says what a signature permits after it (`Signature::permits_in`):** the document's access by its DocMDP reference (`Access`: nothing, filling in, annotations too; ISO 32000-2, Table 257), and the fields its FieldMDP references and its field's `/Lock` lock (`Lock`, whose names are looked up and not held to each). The strictest of all that apply holds.
  - **It's read from the revision that was signed.** An update can write a signature's dictionary again with its `/ByteRange` and `/Contents` and looser permissions, replace the object its field's `/Lock` names, or hang it on another field, and the signed bytes still match. So the caller gives that revision's own signatures, and the signature is found among them by its `/ByteRange` and `/Contents`, never by a number.
  - **Without that revision it permits nothing** (`Permits::nothing`, `Unproven`), as it does where it doesn't read or its terms don't: a `/P` of no number the standard has, or an entry that says what it permits written twice, whose value another reader may take to be the other (ISO 32000-2, §7.3.7). Where whether it certified that revision isn't known either, it isn't told as no (`Permits::certifies`). The caller says which revision that is, and has the signed bytes checked: the crate does neither. `pdfs`' `Pdf::check_signatures` (its `signatures` feature) does both, for a file it opens, and its `Pdf::signature_permits` the first alone, with nothing hashed.
- **Says how much of the file a signature is over (`Signature::shape`, `Shape`):** two answers, each its own.
  - **What its `/ByteRange` leaves out (`Gap`):** `/Contents`, its delimiters among it, and not a byte more (ISO 32000-2, §12.8.3.3.1), by where the parser found the value; or something else, and how (`GapFault`). A `/Contents` in an object stream, by reference, or written twice is never an exact gap.
  - **Where it ends (`End`):** with the file; with one of its revisions, the line end after the `%%EOF` taken or left; at an `%%EOF` that ends no revision the reader found, which is never taken for one that does; elsewhere; or past the file's end.
  - **`Shape::covers` answers only where the gap is exact and the end is the file's or a revision's.** A range can end with a revision and leave out anything before.
  - Where bytes come before the file's header, some files count their offsets from the header and some from the first byte. The answer says which it holds by (`Origin`), and `Signature::shape_at` asks of one.
  - The caller gives the file's bytes by range (`SignedFile`, which `[u8]` and `Vec<u8>` are, and a pointer to one) and where its header is and its revisions end (`Layout`). At most nine bytes are read. **Whether the bytes a range covers were changed since is another question,** and a range's shape is no answer to it.
- **Says whether those bytes are as they were signed (`Signature::integrity`, `Integrity`):** `Intact`, they hash to the digest the signature's value holds; `Broken`, they don't; or `Unknown`, with why (`Unchecked`).
  - **`Intact` isn't valid.** Anyone can change a file, hash it again and write the new digest in it, or sign it anew with a key of their own. Where the value has signed attributes, as nearly all do, the signature over them isn't checked at all: a value no key ever made is `Intact` like any other, while the digest beside it is right. It leaves unasked, too, who signed, and whether the range covers the file: `/ByteRange [0 0 0 0]` names no byte, and can be intact. Ask `Signature::shape` beside it, at the origin that was checked (`Shape::same_bytes`).
  - **`Broken` is never a guess.** It takes a digest that was found, of an algorithm that's computed here, over a range that's in the file. A range that runs past the file's end, a value that isn't a signature's or has two signers, content of the signature's own, or an algorithm that isn't computed (RIPEMD-160, SHA-3, SHAKE256, GOST) is `Unknown`.
  - The digest is a CMS signature's messageDigest attribute, or the imprint in a document timestamp's token, whose own messageDigest has to be of the content the imprint is in: a token whose imprint was written over is `Unknown`. A signature with no signed attributes has it in its RSA value alone, which is opened with the key of the certificate it names (512 to 8192 bits, PKCS#1 v1.5): anyone could have put that certificate there. The value is read as BER, as signers write it.
  - The two encodings PDF 2.0 deprecates are read too: `adbe.pkcs7.sha1`, whose content is the bytes' SHA-1 digest, and `adbe.x509.rsa_sha1`, an RSA value alone with its certificate in `/Cert`.
  - MD5 and SHA-1 are checked like the SHA-2 digests and named as weak (`Digest::is_weak`). Bytes made by a known attack to share their SHA-1 digest with others are `Unknown`, whatever they match.
  - The digests and the RSA are RustCrypto's crates', and so is the parsing of the value.
- **Says what usage rights grant (`Signature::rights_in`, `Rights`)**, read from the revision they signed in the same way (ISO 32000-2, §12.8.2.3; deprecated in PDF 2.0).
- **Says what a change made after it would do to a signature (`sig_impact`, `Impact`):** nothing (`Allowed`), or something a viewer is expected to tell (`Noted`) or to flag (`Flagged`), or it breaks it (`Breaks`), by what the signature permits and a change the caller describes (`Change`: how it's written, its kinds, and the fields it changes; one that fills or signs and names no field is taken to change one that's locked, where any is). `UsageRights::allow` asks the same of usage rights.
  - An update that adds only validation data (a `/DSS`, a document timestamp) is allowed by every signature whose permissions are known, those that permit no change among them (ISO 32000-2, §12.8.2.2.2 and §12.8.5.3). A signature whose permissions aren't known may be broken by any change, and it's said so.
  - **It's the standard's answer only where the standard has one:** for a signature with a DocMDP or `/Lock` access. For an approval signature that says none, it's what viewers are taken to do. None of it was checked against Acrobat.
  - It keeps no one from making the change, and nothing here consults it.
- **Says what a signature field asks of a signature made in it, signed or not:** its seed values (`SeedValue`, all of ISO 32000-2's Tables 237 and 238, with which are required) and what signing it would lock (`Lock::read`, `FieldLock`). `SeedValue::unread` says where something was there that doesn't read. Nothing here holds a signer to them.
- **Gives what the signer wrote, as a claim (`Signature::claims`):** `/Name`, `/Reason`, `/Location`, `/ContactInfo` and `/M`. Nothing checks them: who signed is what the signer's certificate says, once it's checked.
- **Tells what departs from the standard (`Fault`)** to a `pdf_objects::fault::Sink`, a value of a signature dictionary written as a reference among it (ISO 32000-2, §12.8.1 wants each direct, as an update can put another object at that number and leave the signed bytes as they were). `&mut ()` collects none and reads the same.

Every read ends within the caller's `pdf_objects::limits::Budget`, a dictionary many fields hold read once and a value many inherit climbed to once; no input makes one panic.

## What It Doesn't Answer

An `Intact` signature that covers the file, and permits nothing after it, can still be worthless. These are for the caller to ask elsewhere:

- **Whether the signer's key made it,** but for a value with no signed attributes, which opens only with its certificate's key.
- **Whose key that is, and whether to trust it:** the certificate and its chain, what it may be used for, when it was good, and whether it was revoked. A timestamp's authority is no more checked than a signer.
- **What was changed after it was signed,** and whether it permits that. `Shape::covers` says that a signature is over an earlier revision, not what the later ones did.
- **Whether a document may be changed.** `sig_impact` says what a change would do; nothing here refuses one.

It doesn't sign either, or write anything.

## Example

```rust
use std::collections::BTreeMap;

use pdf_signatures::pdf_forms::Form;
use pdf_signatures::pdf_objects::limits::Budget;
use pdf_signatures::pdf_objects::pdf_tokenizer::Rules;
use pdf_signatures::pdf_objects::{Object, ObjectId, dict};
use pdf_signatures::{Signatures, SubFilter};

let (field, signature) = (ObjectId::new(2, 0), ObjectId::new(3, 0));
let mut objects = BTreeMap::new();
objects.insert(
    field,
    Object::from(dict! {
        "T" => Object::text("approval"),
        "FT" => Object::name("Sig"),
        "V" => signature,
    }),
);
objects.insert(
    signature,
    Object::from(dict! {
        "Type" => Object::name("Sig"),
        "SubFilter" => Object::name("adbe.pkcs7.detached"),
        "Reason" => Object::text("I approve"),
    }),
);
let catalog = dict! {
    "AcroForm" => dict! { "Fields" => vec![Object::from(field)], "SigFlags" => 3 },
};

// What the reads may spend: the defaults of `pdf_objects::limits::Bounds`.
let mut budget = Budget::default();
let rules = Rules::Iso;
let form = Form::read(&objects, &catalog, rules, &mut budget).unwrap();
let signatures =
    Signatures::read(&objects, &catalog, form.as_ref(), rules, &mut budget, &mut ()).unwrap();

let [approval] = signatures.signed() else { panic!("one field is signed") };
assert_eq!(approval.id(), Some(signature));
assert_eq!(approval.sub_filter(), Some(SubFilter::Pkcs7Detached));
assert!(!approval.certifies());

// The signer's own words, which nothing has checked.
let claims = approval.claims(&objects, rules, &mut budget, &mut ()).unwrap();
assert_eq!(claims.reason.as_deref(), Some("I approve"));
```

## Reading as PDFium Does

Under `Rules::Pdfium` each entry that PDFium reads of a signature (`/SubFilter`, `/Contents`, `/ByteRange`, `/Reason`, `/M`, and a DocMDP reference) is read as its getters read it as of chromium/8152 (`pdf_objects::access`), one it never reads as ISO 32000-2 has it, and a field's value as `pdf-forms` holds it: a `null` stops the inheritance, and a `/V` that's a reference to a reference is a signature that doesn't read, as the form gives it no value. What a signature is stays the same under both.

## Minimum supported Rust version

Rust 1.92.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE) or [MIT license](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT) at your option.
