//! Fuzz body and seeds for the `signatures` target, compiled for tests and
//! under `--cfg fuzzing`.
//!
//! [`check`] parses a catalog and objects 1, 2, … split on `0xFF`, reads its
//! form and its signatures by each rules, and holds what the crate promises,
//! the input itself the file they sign, or, where it starts as a SEQUENCE or
//! an OCTET STRING, the value of a signature by each encoding; [`over`] does the same of a PDF file
//! read by pdf-structure:
//!
//! 1. A read is the same whatever the sink, spends the same, and ends within
//!    the bounds, small ones, or as [`Error::Budget`].
//! 2. A signature at a field is one of the form's signature fields, at the
//!    fields' order, and one that doesn't read is told; none is missing where
//!    one was found; and one held by no field certifies.
//! 3. Given the revision it's in, a signature with a range and a value is
//!    found there, but for the usage rights', which is apart from them; one
//!    that permits nothing for want of proof permits none of it, and any
//!    change breaks it; and a lock answers for a name as each it lists would,
//!    a change of a field it locks never within what's permitted.
//! 4. What each field asks of a signature is the same whatever the sink, in
//!    the memory charged for it, and is of signature fields alone.
//! 5. A signature's shape is what its range's numbers say, added up apart:
//!    an exact gap is a string in the file, by one origin alone; an end is at
//!    the mark or the revision named; what's covered is every byte up to the
//!    end but the gap; and no byte past the file's end is asked for.
//! 6. A signature's integrity is the same asked twice, gives back the memory it
//!    took, and ends within the bounds or as [`Error::Budget`]; and where it's
//!    told, every byte its range names is in the file, counted from the origin
//!    it says.
//! 7. No `Debug` runs past what a bounded one prints, and a claim is no more
//!    than the budget's memory.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;

use pdf_forms::pdf_objects;
use pdf_forms::{Field, FieldType, Form};
use pdf_objects::access;
use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::parse::{Limits, Parser};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Unreadable, Value, dict};

use crate::ber::Header;
use crate::{
    Access, Change, Changes, Covered, End, Error, Fault, FileError, Gap, Impact, Integrity, Layout,
    Lock, Origin, Permits, RevisionEnd, SeedValue, Shape, Signature, Signatures, SignedFile,
    Unplaced, Unproven, Written, sig_impact,
};

/// What each call of the body may spend.
const ROOM: Bounds = Bounds::DEFAULT
    .with_stream_bytes(1 << 16)
    .with_memory(1 << 20)
    .with_work(1 << 16);

/// Built-in seed inputs: a catalog, then objects 1, 2, … split on `0xFF`.
/// Whole files are written beside them by a test (`the_seeds_are_written`).
pub const SEEDS: &[&[u8]] = &[
    b"",
    // A signature of each part, a certification by its reference and by
    // `/Perms`, and usage rights.
    b"<< /AcroForm << /Fields [1 0 R] /SigFlags 3 >> /Perms << /DocMDP 2 0 R /UR3 3 0 R >> >>\xff<< /T (sig) /FT /Sig /V 2 0 R >>\xff<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange [0 10 20 30] /Contents <3000> /Name (Ada) /Reason (I approve) /Location (Trenton) /ContactInfo (ada@example.com) /M (D:20261224120000Z) /Reference [<< /Type /SigRef /TransformMethod /DocMDP /TransformParams << /Type /TransformParams /P 2 /V /1.2 >> >>] >>\xff<< /Type /Sig /ByteRange [0 1 2 3] /Contents <30> /Reference [<< /TransformMethod /UR3 /TransformParams << /V /2.2 /Form [/FillIn] >> >>] >>",
    // A value inherited, one two fields share, one damaged, one no
    // dictionary, one a reference to nothing, and one to `null`.
    b"<< /AcroForm << /Fields [1 0 R 3 0 R 4 0 R 5 0 R 6 0 R 7 0 R] >> >>\xff<< /T (top) /V 8 0 R /Kids [2 0 R] >>\xff<< /T (kid) /Parent 1 0 R /FT /Sig >>\xff<< /T (a) /FT /Sig /V 8 0 R >>\xff<< /T (b) /FT /Sig /V 9 0 R >>\xff<< /T (c) /FT /Sig /V 7 >>\xff<< /T (d) /FT /Sig /V 20 0 R >>\xff<< /T (e) /FT /Sig /V 10 0 R >>\xff<< /Type /DocTimeStamp /SubFilter /ETSI.RFC3161 >>\xff<< /Broken\xffnull",
    // What's permitted, each entry of it there twice, and a certification
    // whose /P is a real.
    b"<< /AcroForm << /Fields [1 0 R 2 0 R] >> /Perms << /DocMDP 3 0 R /UR3 5 0 R >> >>\xff<< /T (a) /FT /Sig /V 3 0 R /Lock << /Action /All /P 1 /P 3 >> /Lock 4 0 R >>\xff<< /T (b) /FT /Sig /V 6 0 R /Lock 4 0 R >>\xff<< /Type /Sig /ByteRange [0 1 2 3] /Contents <30> /Reference [<< /TransformMethod /DocMDP /TransformParams << /P 1 /P 3 >> >>] >>\xff<< /Action /All /Action /Include /Fields [] /Fields [(a)] >>\xff<< /Type /Sig /ByteRange [0 1 2 3] /Contents <31> /Reference [<< /TransformMethod /UR3 /TransformParams << /V /2.2 /Form [/FillIn] /Form [/Add] >> >>] >>\xff<< /Type /Sig /ByteRange [0 1 2 3] /Contents <32> /Reference [<< /TransformMethod /DocMDP /TransformParams << /P 2.0 >> >>] >>",
    // What's permitted by a reference and by fields' `/Lock`s: names in and
    // out of order, one under another, and a `/P` of no meaning.
    b"<< /AcroForm << /Fields [1 0 R 2 0 R] >> >>\xff<< /T (a) /FT /Sig /V 3 0 R /Lock << /Type /SigFieldLock /Action /Include /Fields [(b) (a.b) (a) (a-b)] /P 3 >> >>\xff<< /T (b) /FT /Sig /V 3 0 R /Lock 4 0 R >>\xff<< /Type /Sig /ByteRange [0 1 2 3] /Contents <30> /Reference [<< /TransformMethod /FieldMDP /TransformParams << /Action /Exclude /Fields [(b) (a.b)] >> >> << /TransformMethod /DocMDP /TransformParams << /P 3 >> >>] >>\xff<< /Action /All /P 9 >>",
    // What a field asks of a signature: every entry, then some of them
    // damaged, null or of another type.
    b"<< /AcroForm << /Fields [1 0 R 2 0 R 4 0 R] >> >>\xff<< /T (a) /FT /Sig /Lock 3 0 R /SV << /Type /SV /Ff 511 /Filter /Adobe.PPKLite /SubFilter [/ETSI.CAdES.detached] /DigestMethod [/SHA256] /V 3 /Reasons [(I approve)] /MDP << /P 2 >> /TimeStamp << /URL (http://example.com) /Ff 1 >> /LegalAttestation [(None)] /AddRevInfo true /LockDocument /auto /AppearanceFilter (Plain) /Cert << /Ff 127 /Subject [<30>] /Issuer [<30>] /OID [(2.16.840)] /SubjectDN [<< /CN (Ada) >>] /KeyUsage [(1X0)] /URL (http://example.com) /URLType /Browser /SignaturePolicyOID (1.2) /SignaturePolicyHashValue <00> /SignaturePolicyHashAlgorithm /SHA256 /SignaturePolicyCommitmentType [()] >> >> >>\xff<< /T (b) /FT /Sig /SV << /Ff (x) /SubFilter [7 null] /Reasons 7 /MDP << /P 4 >> /Cert << /SubjectDN [<< /CN 7 >>] >> /LockDocument true >> >>\xff<< /Action /Exclude /Fields [(b)] /P 2 >>\xff<< /T (c) /FT /Sig /SV 5 0 R /Lock 5 0 R >>\xff<< /Broken",
    // Empty strings, one passed down to a field that's signed and to one that
    // isn't.
    b"<< /AcroForm << /Fields [1 0 R 4 0 R] >> >>\xff<< /T (form1) /V () /Kids [2 0 R 3 0 R] >>\xff<< /T (a) /Parent 1 0 R /FT /Sig >>\xff<< /T (b) /Parent 1 0 R /FT /Sig /V 5 0 R >>\xff<< /T (c) /FT /Sig /V 6 0 R >>\xff<< /Type /Sig >>\xff()",
    // A flag with nothing to show for it; a certification no field holds.
    b"<< /AcroForm << /Fields [] /SigFlags 1 >> >>",
    b"<< /Perms << /DocMDP 1 0 R >> /AcroForm 2 0 R >>\xff<< /SubFilter /adbe.x509.rsa_sha1 /Reference 3 0 R >>\xff3 0 R\xff2 0 R",
    // Usage rights that a certification's reference is in.
    b"<< /Perms << /UR3 1 0 R >> >>\xff<< /ByteRange [0 1 2 3] /Contents <30> /Reference [<< /TransformMethod /DocMDP >>] >>",
    // Ranges around their values: up to the input's end, counted from its
    // first byte, header or none, and from the header; up to a mark that's a
    // revision's, and one that's none's; and one a byte short.
    b"<< /AcroForm << /Fields [1 0 R] >> >>\xff<< /T (a) /FT /Sig /V << /ByteRange [0 0103 0109 0006] /Contents <3000> >> >>",
    b"<< /AcroForm << /Fields [1 0 R] >> >>%PDF-\xff<< /T (a) /FT /Sig /V << /ByteRange [0 0108 0114 0006] /Contents <3000> >> >>",
    b"<< /AcroForm << /Fields [1 0 R] >> >>%PDF-\xff<< /T (a) /FT /Sig /V << /ByteRange [0 0071 0077 0006] /Contents <3000> >> >>",
    b"<< /AcroForm << /Fields [1 0 R] >> >>\xff<< /T (a) /FT /Sig /V << /ByteRange [0 0103 0109 0013] /Contents <3000> >> >>%%EOF\r\n\xffnull%%EOF\n\xffnull",
    b"<< /AcroForm << /Fields [1 0 R] >> >>\xff<< /T (a) /FT /Sig /V << /ByteRange [0 0103 0109 0024] /Contents <3000> >> >>%%EOF\r\n\xffnull%%EOF\n\xffnull",
    b"<< /AcroForm << /Fields [1 0 R] >> >>\xff<< /T (a) /FT /Sig /V << /ByteRange [0 0103 0108 0007] /Contents <3000> >> >>",
];

/// Reads the signatures of a catalog and objects split on `0xFF`, and checks
/// what the module's docs list.
pub fn check(data: &[u8]) {
    // A CMS SignedData, or an RSA value alone.
    if let Some(0x30 | 0x04) = data.first() {
        return value(data);
    }
    let mut start = 0;
    let mut parts = data.split(|&b| b == 0xFF).map(|part| {
        let at = start..start + part.len();
        start = at.end + 1;
        at
    });
    let mut limits = Limits::DEFAULT;
    limits.nesting = 16;
    limits.values = 512;
    // Each where it is in the input, which is the file they're of.
    let parse = |at: Range<usize>| {
        Parser::at(&data[..at.end], at.start)
            .rules(Rules::Pdfium)
            .limits(limits)
            .value(&mut ())
            .ok()
    };
    let Some(Value::Dict(catalog)) = parts.next().and_then(parse).map(Object::into_value) else {
        return;
    };
    let mut objects = BTreeMap::new();
    let mut damaged = Vec::new();
    for (index, at) in parts.take(24).enumerate() {
        let id = ObjectId::new(index as u32 + 1, 0);
        match parse(at) {
            Some(object) => {
                objects.insert(id, object);
            }
            None => damaged.push(id),
        }
    }
    let (header, revisions) = laid(data);
    let layout = Layout {
        header,
        revisions: &revisions,
    };
    let resolver = Damaged {
        objects: &objects,
        damaged: &damaged,
    };
    read(&resolver, &catalog, data, &layout);
}

/// Reads `contents` as the value of a signature of a few bytes: past a
/// `/Contents`' own syntax, which hides a value's from a change of a byte.
fn value(contents: &[u8]) {
    // Of an RSA value alone, what comes after it is its certificate.
    let end = Header::read(contents).and_then(|header| header.len.checked_add(header.length?));
    let certificate = end.and_then(|end| contents.get(end..)).unwrap_or_default();
    let field = |sub_filter: &str| {
        let range = [0, 5, 5, 3].map(Object::from).to_vec();
        let signature = dict! {
            "SubFilter" => Object::name(sub_filter),
            "ByteRange" => range,
            "Contents" => Object::hex(contents),
            "Cert" => Object::hex(certificate),
        };
        Object::from(dict! {
            "T" => Object::text("a"),
            "FT" => Object::name("Sig"),
            "V" => signature,
        })
    };
    let fields = [
        "adbe.pkcs7.detached",
        "adbe.pkcs7.sha1",
        "adbe.x509.rsa_sha1",
    ]
    .map(field);
    let catalog = dict! { "AcroForm" => dict! { "Fields" => fields.to_vec() } };
    read(&BTreeMap::new(), &catalog, SIGNED, &Layout::default());
}

/// What the seeds that are a signature's value sign.
const SIGNED: &[u8] = b"%PDF-2.0";

/// Where `data`'s header is and its revisions end, taken as a file: every
/// other mark a revision's.
fn laid(data: &[u8]) -> (u64, Vec<Option<RevisionEnd>>) {
    let marks = data.windows(5).enumerate().filter(|(_, w)| w == b"%%EOF");
    let ends = marks.enumerate().map(|(n, (at, _))| {
        let eof = at as u64 + 5;
        let line = eof + line_end(&data[at + 5..]) as u64;
        (n % 2 == 0).then_some(RevisionEnd { eof, line })
    });
    let header = data.windows(5).position(|w| w == b"%PDF-");
    (header.unwrap_or(0) as u64, ends.collect())
}

/// Reads the signatures of `file`, whose objects and trailer are `objects`
/// and `trailer` and whose header and revisions `layout` places, and checks
/// what the module's docs list.
pub fn over<'o, R: Resolve<'o> + Copy>(
    objects: R,
    trailer: &'o Dict,
    file: &[u8],
    layout: &Layout<'_>,
) {
    let root = access::dict_for_with(objects, trailer, None, b"Root", Rules::Iso, &mut ());
    if let Ok(Some((catalog, _))) = root {
        read(objects, catalog, file, layout);
    }
}

/// Objects, and those that don't parse, which are damaged and not absent.
struct Damaged<'a> {
    objects: &'a BTreeMap<ObjectId, Object>,
    damaged: &'a [ObjectId],
}

impl<'a> Resolve<'a> for &Damaged<'a> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'a Object>, Unreadable> {
        if self.damaged.contains(&id) {
            let why = pdf_objects::Why::Damaged;
            return Err(Unreadable::new(id, why, format!("{id} R doesn't parse")));
        }
        Ok(self.objects.get(&id))
    }
}

fn read<'o, R: Resolve<'o> + Copy>(
    objects: R,
    catalog: &'o Dict,
    file: &[u8],
    layout: &Layout<'_>,
) {
    for rules in [Rules::Iso, Rules::Pdfium] {
        let Ok(form) = Form::read(objects, catalog, rules, &mut ROOM.budget()) else {
            continue;
        };
        let mut told: Vec<(Place, Fault)> = Vec::new();
        let mut budget = ROOM.budget();
        let read = Signatures::read(
            objects,
            catalog,
            form.as_ref(),
            rules,
            &mut budget,
            &mut told,
        );
        let mut quiet = ROOM.budget();
        let again = Signatures::read(objects, catalog, form.as_ref(), rules, &mut quiet, &mut ());
        assert_eq!(budget.work_used(), quiet.work_used());
        assert_eq!(budget.memory_used(), quiet.memory_used());
        let signatures = match (read, again) {
            (Ok(read), Ok(again)) => {
                assert_eq!(
                    format!("{:?}", read.signed()),
                    format!("{:?}", again.signed())
                );
                assert_eq!(format!("{read:?}"), format!("{again:?}"));
                read
            }
            (read, again) => {
                assert_eq!(read.unwrap_err(), again.unwrap_err());
                continue;
            }
        };
        listed(&signatures, form.as_ref(), &told);
        for field in form.iter().flat_map(|form| form.fields()).take(8) {
            asked(objects, field, rules);
        }
        for signature in signatures.signed().iter().chain(signatures.usage_rights()) {
            assert!(format!("{signature:?}").len() < 1 << 10);
            claims(objects, signature, rules);
            permits(objects, signature, &signatures, rules);
            shape(signature, file, layout);
            integrity(signature, file, layout);
        }
        // Half of what it took runs out, and as that.
        let mut half = ROOM.with_work(budget.work_used() / 2).budget();
        let short = Signatures::read(objects, catalog, form.as_ref(), rules, &mut half, &mut ());
        if budget.work_used() > 1 {
            assert!(matches!(short, Err(Error::Budget(_))), "{short:?}");
        }
    }
}

/// Where each signature is, and that one that doesn't read is told.
fn listed(signatures: &Signatures<'_>, form: Option<&Form<'_>>, told: &[(Place, Fault)]) {
    let signed = signatures.signed();
    assert!(!signatures.missing() || signed.is_empty());
    let tells = |fault: &Fault| told.iter().any(|(_, said)| said == fault);
    assert_eq!(signatures.missing(), tells(&Fault::MissingSignatures));
    let fields: Vec<usize> = signed.iter().filter_map(Signature::field).collect();
    assert!(fields.is_sorted_by(|a, b| a < b), "{fields:?}");
    for (at, signature) in signed.iter().enumerate() {
        match (signature.field(), form) {
            (Some(index), Some(form)) => {
                let field = &form.fields()[index];
                assert_eq!(field.field_type(), Some(FieldType::Signature));
                assert_eq!(field.id(), signature.field_id());
            }
            (Some(_), None) => panic!("a field of no form"),
            (None, _) => {
                assert!(signature.certifies());
                assert_eq!(at, signed.len() - 1);
            }
        }
        if signature.dict().is_none() {
            assert!(tells(&Fault::UnreadableSignature));
            assert_eq!(signature.sub_filter(), None);
        }
    }
}

/// What a signature claims, the same whatever the sink, within the memory
/// charged for it.
fn claims<'o, R: Resolve<'o> + Copy>(objects: R, signature: &Signature<'o>, rules: Rules) {
    let read = |budget: &mut Budget, told: &mut Vec<(Place, Fault)>| {
        signature.claims(objects, rules, budget, told)
    };
    let mut budget = ROOM.budget();
    let claims = read(&mut budget, &mut Vec::new());
    assert_eq!(
        claims,
        signature.claims(objects, rules, &mut ROOM.budget(), &mut ())
    );
    if let Ok(claims) = claims {
        let texts = [
            &claims.name,
            &claims.reason,
            &claims.location,
            &claims.contact,
            &claims.date,
        ];
        let bytes: usize = texts.into_iter().flatten().map(String::len).sum();
        assert_eq!(bytes, budget.memory_used());
        assert!(format!("{claims:?}").len() < 1 << 12);
    }
}

/// What a signature permits and grants by the revision it's in, the same
/// whatever the sink.
fn permits<'o, R: Resolve<'o> + Copy>(
    objects: R,
    signature: &Signature<'o>,
    signatures: &Signatures<'o>,
    rules: Rules,
) {
    let told: &mut Vec<(Place, Fault)> = &mut Vec::new();
    let read = signature.permits_in(objects, signatures, rules, &mut ROOM.budget(), told);
    let quiet = signature.permits_in(objects, signatures, rules, &mut ROOM.budget(), &mut ());
    assert_eq!(read, quiet);
    if let Ok(read) = read {
        // Usage rights are apart from the signatures looked through, even
        // where they say they certify.
        let rights = (signatures.usage_rights()).is_some_and(|own| std::ptr::eq(own, signature));
        let found = !matches!(read.why_nothing, Some(Unproven::NotInRevision));
        assert!(found || rights);
        assert_eq!(
            signature.dict().is_none(),
            read.why_nothing == Some(Unproven::Unreadable)
        );
        if read.why_nothing.is_some() {
            assert_eq!(read.access, Some(Access::Nothing));
            assert!(read.locks.contains(&Lock::All));
            let validation = changed(Changes::VALIDATION, &[]);
            assert_eq!(sig_impact(&read, &validation), Impact::Breaks);
        }
        locks(&read);
        assert!(format!("{read:?}").len() < 1 << 12 || read.locks.len() > 20);
    }

    let rights = signature.rights_in(objects, signatures, rules, &mut ROOM.budget(), told);
    let quiet = signature.rights_in(objects, signatures, rules, &mut ROOM.budget(), &mut ());
    assert_eq!(rights, quiet);
    if let Ok(rights) = rights {
        assert!(rights.why_none.is_none() || rights.granted.is_empty());
    }
}

/// A file that gives no byte it wasn't to be asked for, and no more than so
/// many at once.
struct Held<'a>(&'a [u8], u64);

impl SignedFile for Held<'_> {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&self, range: Range<u64>) -> Result<Cow<'_, [u8]>, FileError> {
        assert!(range.start <= range.end && range.end <= self.len());
        assert!(range.end - range.start <= self.1);
        self.0.read_at(range)
    }
}

/// How long the line end is that `bytes` starts with.
fn line_end(bytes: &[u8]) -> usize {
    match bytes {
        [b'\r', b'\n', ..] => 2,
        [b'\r' | b'\n', ..] => 1,
        _ => 0,
    }
}

/// A signature's shape by itself and by each origin, and that each is so.
fn shape(signature: &Signature<'_>, file: &[u8], layout: &Layout<'_>) {
    let held = Held(file, 9);
    let Ok(own) = signature.shape(&held, layout, &mut ROOM.budget()) else {
        assert!(layout.revisions.len() as u64 >= ROOM.work);
        return;
    };
    let at = |origin| {
        let shape = signature.shape_at(origin, &held, layout, &mut ROOM.budget());
        let shape = shape.expect("what the first was told within");
        said(signature, &shape, file, layout);
        shape
    };
    let (header, start) = (at(Origin::Header), at(Origin::Start));
    assert_eq!(header.origin, Origin::Header);
    if layout.header == 0 {
        assert_eq!(header, start);
        assert_eq!(own, header);
    } else {
        assert_eq!(start.origin, Origin::Start);
        assert!(header.gap != Gap::Exact || start.gap != Gap::Exact);
        let expected = if start.gap == Gap::Exact {
            start
        } else {
            header
        };
        assert_eq!(own, expected);
    }
}

/// A signature's integrity, the same twice, and what it says of its range.
fn integrity(signature: &Signature<'_>, file: &[u8], layout: &Layout<'_>) {
    let held = Held(file, 256 << 10);
    let read = |budget: &mut Budget| {
        let read = signature.integrity(&held, layout, budget);
        assert_eq!(budget.memory_used(), 0);
        read
    };
    let mut budget = ROOM.budget();
    let own = read(&mut budget);
    assert_eq!(own, read(&mut ROOM.budget()));
    match &own {
        Ok(Integrity::Intact(checked) | Integrity::Broken(checked)) => {
            let origin = signature.shape_at(checked.origin, &held, layout, &mut ROOM.budget());
            let shape = origin.expect("few revisions");
            assert!(shape.same_bytes(checked));
            assert!(!matches!(shape.end, End::PastEnd | End::Unknown(_)));
            // A unit less is less than it takes.
            let work = budget.work_used();
            let short = read(&mut ROOM.with_work(work - 1).budget());
            assert!(matches!(short, Err(Error::Budget(_))), "{short:?}");
        }
        Ok(Integrity::Unknown(why)) => assert!(why.to_string().len() < 200),
        Err(error) => assert!(matches!(error, Error::Budget(_)), "{error}"),
    }
}

/// That what `shape` says is so of the numbers of the signature's range and
/// of `file`'s bytes.
fn said(signature: &Signature<'_>, shape: &Shape, file: &[u8], layout: &Layout<'_>) {
    let range = signature.read.and_then(|read| read.range);
    let Some(range) = range else {
        assert!(matches!(shape.gap, Gap::Unknown(_)));
        assert!(matches!(shape.end, End::Unknown(_)));
        return;
    };
    let numbers: Vec<i128> = (range.iter())
        .filter_map(|n| n.as_integer().map(i128::from))
        .collect();
    let base = match shape.origin {
        Origin::Header => i128::from(layout.header),
        Origin::Start => 0,
    };
    let len = file.len() as i128;
    if shape.gap == Gap::Exact {
        let [first, length, second, _] = numbers[..] else {
            panic!("an exact gap of {} numbers", numbers.len());
        };
        assert_eq!(first, 0);
        assert!(base + second <= len);
        let gap = &file[(base + length) as usize..(base + second) as usize];
        assert!(matches!(gap.first(), Some(b'<' | b'(')), "{gap:?}");
    }
    if let End::Unknown(why) = shape.end {
        assert!(matches!(why, Unplaced::BadRange | Unplaced::Twice));
        assert_eq!(shape.covers(), None);
        return;
    }
    let pairs = numbers.as_chunks::<2>().0.iter();
    let named = pairs.filter(|[_, length]| *length > 0);
    let end = named.map(|[offset, length]| base + offset + length).max();
    let Some(end) = end else {
        assert_eq!(shape.end, End::Elsewhere);
        return;
    };
    assert_eq!(shape.end == End::PastEnd, end > len);
    let marked = |end: i128| {
        let end = end as usize;
        (0..=2.min(end)).any(|taken| {
            let (before, after) = file.split_at(end - taken);
            before.ends_with(b"%%EOF") && taken <= line_end(after)
        })
    };
    match shape.end {
        End::File if end == len => {}
        End::File => assert!(marked(end) && len - end == line_end(&file[end as usize..]) as i128),
        End::Revision(index) => {
            let revision = layout.revisions[index].expect("an end that's known");
            assert!((revision.eof..=revision.line).contains(&(end as u64)));
        }
        End::StrayEnd => assert!(marked(end)),
        End::Elsewhere => assert!(!marked(end) && end < len),
        End::PastEnd | End::Unknown(_) => {}
    }
    if let Some(covered) = shape.covers() {
        assert_eq!(covered == Covered::File, shape.end == End::File);
        let lengths = numbers[1] + numbers[3];
        assert_eq!(lengths, end - base - (numbers[2] - numbers[1]));
    }
}

/// What a field asks of a signature made in it.
fn asked<'o, R: Resolve<'o> + Copy>(objects: R, field: &Field<'o>, rules: Rules) {
    let told: &mut Vec<(Place, Fault)> = &mut Vec::new();
    let is_one = field.field_type() == Some(FieldType::Signature);

    let mut budget = ROOM.budget();
    let seed = SeedValue::read(objects, field, rules, &mut budget, told);
    let quiet = SeedValue::read(objects, field, rules, &mut ROOM.budget(), &mut ());
    assert_eq!(seed, quiet);
    if let Ok(Some(seed)) = seed {
        assert!(is_one && field.dict().has("SV"));
        assert!(format!("{seed:?}").len() < 1 << 12);
        let texts = [&seed.reasons, &seed.legal_attestations];
        let kept: usize = (texts.into_iter().flatten().flatten())
            .map(|text| size_of::<String>() + text.len())
            .sum();
        assert!(kept <= budget.memory_used());
        // Nothing left out in silence.
        assert!(!seed.unread || !told.is_empty());
    }

    let lock = Lock::read(objects, field, rules, &mut ROOM.budget(), told);
    let quiet = Lock::read(objects, field, rules, &mut ROOM.budget(), &mut ());
    assert_eq!(lock, quiet);
    if let Ok(Some(_)) = lock {
        assert!(is_one && field.dict().has("Lock"));
    }
}

fn changed<'a>(what: Changes, fields: &'a [&'a str]) -> Change<'a> {
    Change::new(Written::Appended, what, fields)
}

/// That each lock answers for the names it lists, the nodes about them, and
/// one it doesn't, as going through its names one by one would.
fn locks(permits: &Permits) {
    let within = |name: &str, of: &str| {
        (name.strip_prefix(of)).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    for lock in permits.locks.iter().take(8) {
        let (names, include) = match lock {
            Lock::All => continue,
            Lock::Include(names) => (names, true),
            Lock::Exclude(names) => (names, false),
        };
        let names: Vec<&str> = names.iter().collect();
        let mut asked = vec![String::new(), "a.b".to_owned()];
        for name in names.iter().take(16) {
            asked.push((*name).to_owned());
            asked.push(format!("{name}.a"));
            asked.push(format!("{name}a"));
            asked.push(
                name.rsplit_once('.')
                    .map_or("", |(over, _)| over)
                    .to_owned(),
            );
        }
        for name in &asked {
            let held = names.iter().any(|of| within(name, of));
            let under = names.iter().any(|of| within(of, name));
            assert_eq!(
                lock.locks(name),
                if include { held || under } else { !held }
            );
            let filled = sig_impact(permits, &changed(Changes::FILL, &[name]));
            let is_within = matches!(filled, Impact::Allowed | Impact::Noted);
            assert!(!is_within || !permits.locks(name));
            // A field that isn't named is no less than any that is.
            let unnamed = sig_impact(permits, &changed(Changes::FILL, &[]));
            assert!(unnamed >= filled);
        }
    }
}

#[cfg(test)]
mod tests {
    use pdf_structure::read::{Options, Reading};

    use super::*;
    use crate::GapFault;

    /// The seeds, and the whole files the crate's tests read.
    #[test]
    fn the_seeds_keep_every_promise() {
        for seed in SEEDS {
            check(seed);
        }
        for value in crate::tests::integrity::values(SIGNED) {
            check(&value);
        }
        for file in crate::tests::files() {
            check(&file);
            let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
            let revisions = crate::tests::shape::ends(&reading);
            let layout = Layout {
                header: reading.facts().header_offset.unwrap() as u64,
                revisions: &revisions,
            };
            over(&reading, reading.trailer().dict(), &file, &layout);
        }
    }

    /// The seeds of ranges around their values are what they're to be, so that
    /// a run begins from each shape.
    #[test]
    fn the_seeds_have_ranges_that_fit() {
        let exact = |end, origin| Shape {
            gap: Gap::Exact,
            end,
            origin,
        };
        let short = Shape {
            gap: Gap::Wrong(GapFault::Contents),
            ..exact(End::File, Origin::Header)
        };
        let shapes = [
            exact(End::File, Origin::Header),
            exact(End::File, Origin::Start),
            exact(End::File, Origin::Header),
            exact(End::Revision(0), Origin::Header),
            exact(End::StrayEnd, Origin::Header),
            short,
        ];
        for (seed, expected) in SEEDS[SEEDS.len() - shapes.len()..].iter().zip(shapes) {
            let at = seed.iter().position(|&b| b == 0xFF).unwrap() + 1;
            let field = Parser::at(seed, at).value(&mut ()).unwrap();
            let objects = BTreeMap::from([(ObjectId::new(1, 0), field)]);
            let fields = vec![Object::from(ObjectId::new(1, 0))];
            let catalog = dict! { "AcroForm" => dict! { "Fields" => fields } };
            let budget = &mut ROOM.budget();
            let form = Form::read(&objects, &catalog, Rules::Iso, budget).unwrap();
            let form = form.as_ref();
            let read = Signatures::read(&objects, &catalog, form, Rules::Iso, budget, &mut ());
            let read = read.unwrap();
            let (header, revisions) = laid(seed);
            let layout = Layout {
                header,
                revisions: &revisions,
            };
            let shape = read.signed()[0].shape(&seed[..], &layout, budget);
            assert_eq!(shape, Ok(expected), "{}", seed.escape_ascii());
        }
    }

    /// Each seed with its bytes changed, one place at a time, by a fixed
    /// walk.
    #[test]
    fn mutated_seeds_keep_every_promise() {
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let values = crate::tests::integrity::values(SIGNED);
        let seeds = SEEDS.iter().map(|seed| seed.to_vec()).chain(values);
        for seed in seeds.filter(|seed| !seed.is_empty()) {
            for _ in 0..400 {
                let mut input = seed.clone();
                for _ in 0..3 {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    let at = state as usize % input.len();
                    let from = (state >> 20) as usize % input.len();
                    input[at] = input[from];
                }
                check(&input);
            }
        }
    }

    /// `PDF_SIGNATURES_FUZZ_SEEDS` names a folder: writes the seed inputs
    /// there for `just fuzz signatures` to begin from.
    #[test]
    #[ignore = "needs PDF_SIGNATURES_FUZZ_SEEDS, a folder to write the seeds to"]
    fn the_seeds_are_written() {
        let dir = std::env::var_os("PDF_SIGNATURES_FUZZ_SEEDS")
            .expect("PDF_SIGNATURES_FUZZ_SEEDS names a folder");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for (i, seed) in SEEDS.iter().enumerate() {
            std::fs::write(dir.join(format!("seed-{i}")), seed).unwrap();
        }
        for (i, value) in crate::tests::integrity::values(SIGNED).iter().enumerate() {
            std::fs::write(dir.join(format!("seed-value-{i}")), value).unwrap();
        }
        for (i, file) in crate::tests::files().iter().enumerate() {
            std::fs::write(dir.join(format!("seed-file-{i}")), file).unwrap();
        }
    }
}
