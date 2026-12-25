//! A file's signatures through the facade: found on its form and its pages,
//! held to its bytes, and each one's permissions read from the revision it
//! signed.

use std::borrow::Cow;
use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use pdf_fixtures::fixture::{self, Body};
use pdf_fixtures::signed::{
    Slot, covered, detached_cms, offset_of, reference, signed, signed_update, updated,
};
use pdfs::Error;
use pdfs::crypt::writer::{Kind, Settings};
use pdfs::objects::limits::Bounds;
use pdfs::objects::{Dict, Object, ObjectId, Why, dict};
use pdfs::prelude::{Options, Pdf, Rules};
use pdfs::signatures::{
    Access, Covered, End, Fault, Gap, GapFault, Integrity, Lock, Origin, Permits, Rights,
    Signature, SignatureKind, Signatures, Unchecked, Unproven, UsageRights,
};
use pdfs::structure::Source as _;
use pdfs::structure::read::ByteSource;
use sha2::Digest as _;

/// The signature dictionary [`file`] signs with.
const SLOT: Slot = Slot {
    object: 4,
    room: 300,
};

fn cms(signed: &[u8]) -> Vec<u8> {
    detached_cms(&sha2::Sha256::digest(signed).into())
}

fn trailer() -> Dict {
    dict! { "Root" => reference(1) }
}

/// A signature dictionary of `references`.
fn sig(references: Vec<Object>) -> Dict {
    let mut sig = dict! {
        "Type" => Object::name("Sig"),
        "Filter" => Object::name("Adobe.PPKLite"),
        "SubFilter" => Object::name("adbe.pkcs7.detached"),
    };
    if !references.is_empty() {
        sig.set("Reference", references);
    }
    sig
}

/// A reference that certifies, permitting `p`.
fn doc_mdp(p: i64) -> Object {
    let params = dict! { "Type" => Object::name("TransformParams"), "P" => p };
    dict! { "TransformMethod" => Object::name("DocMDP"), "TransformParams" => params }.into()
}

fn field(name: &str, more: Dict) -> Body {
    let mut field = dict! { "T" => Object::text(name), "FT" => Object::name("Sig") };
    for (key, value) in more.iter() {
        field.set(key, value.clone());
    }
    field.into()
}

/// The catalog of a page, 2 and 3, and a form of the fields numbered
/// `fields`.
fn catalog(fields: &[u32], flags: i64) -> Dict {
    let fields: Vec<Object> = fields.iter().map(|&n| reference(n)).collect();
    dict! {
        "Type" => Object::name("Catalog"),
        "Pages" => reference(2),
        "AcroForm" => dict! { "Fields" => fields, "SigFlags" => flags },
    }
}

/// The objects of a file of a page, its catalog, a signature dictionary, 4,
/// and `more`, which may be other than those of its numbers.
fn objects(catalog: Dict, sig: Dict, more: &[(u32, Body)]) -> Vec<(u32, Body)> {
    let pages = dict! {
        "Type" => Object::name("Pages"), "Kids" => vec![reference(3)], "Count" => 1,
    };
    let page = dict! { "Type" => Object::name("Page"), "Parent" => reference(2) };
    let mut objects: Vec<(u32, Body)> = vec![
        (1, catalog.into()),
        (2, pages.into()),
        (3, page.into()),
        (4, sig.into()),
    ];
    objects.retain(|(n, _)| !more.iter().any(|(m, _)| m == n));
    objects.extend_from_slice(more);
    objects.sort_by_key(|(n, _)| *n);
    objects
}

/// A file object 4 signs, of `entries`, held by the field 5, "a".
fn file(entries: Dict) -> Vec<u8> {
    let own = (5, field("a", dict! { "V" => reference(4) }));
    let objects = objects(catalog(&[5], 3), entries, &[own]);
    signed(&objects, trailer(), SLOT, cms)
}

/// `file` signed again by an update: object 6, held by the field 7, "b".
fn again(file: &[u8], entries: Dict) -> Vec<u8> {
    let more: [(u32, Body); 3] = [
        (1, catalog(&[5, 7], 3).into()),
        (6, entries.into()),
        (7, field("b", dict! { "V" => reference(6) })),
    ];
    let slot = Slot { object: 6, ..SLOT };
    signed_update(file, &more, trailer(), slot, cms)
}

/// `file` with its page turned by an update.
fn later(file: &[u8]) -> Vec<u8> {
    let page = dict! {
        "Type" => Object::name("Page"), "Parent" => reference(2), "Rotate" => 90,
    };
    updated(file, &[(3, page.into())], &[], trailer())
}

fn open(file: &[u8]) -> Pdf<&[u8]> {
    pdfs::from_bytes(file).unwrap()
}

/// `file` read by each rules.
fn each(file: &[u8]) -> [Pdf<&[u8]>; 2] {
    [Rules::Iso, Rules::Pdfium].map(|rules| {
        let mut options = Options::DEFAULT;
        options.rules = rules;
        options.from_bytes(file).unwrap()
    })
}

/// Each signature's field, its number, and whether its dictionary reads.
fn listed(signatures: &Signatures<'_>) -> Vec<(Option<usize>, Option<u32>, bool)> {
    let row = |s: &Signature<'_>| (s.field(), s.id().map(|id| id.number), s.dict().is_some());
    signatures.signed().iter().map(row).collect()
}

/// What each signature of `pdf` covers, whether its bytes match, and what it
/// permits: the same asked of each alone.
fn checked<S: ByteSource>(pdf: &Pdf<S>) -> Vec<(Option<Covered>, bool, Permits)> {
    let signatures = pdf.signatures().unwrap();
    let checks = pdf.check_signatures(&signatures).unwrap();
    assert_eq!(checks.len(), signatures.signed().len());
    // What each permits, asked with nothing hashed.
    let permits = pdf.signature_permits(&signatures).unwrap();
    assert_eq!(permits.len(), checks.len());
    for (permits, check) in permits.iter().zip(&checks) {
        assert_eq!(
            (permits.shape, &permits.permits),
            (check.shape, &check.permits)
        );
    }
    let row = |(check, signature): (&Arc<pdfs::SignatureCheck>, &Signature<'_>)| {
        assert_eq!(pdf.check_signature(signature).unwrap(), **check);
        let intact = matches!(check.integrity, Integrity::Intact(_));
        (check.shape.covers(), intact, check.permits.clone())
    };
    checks.iter().zip(signatures.signed()).map(row).collect()
}

/// A signature is found at its field, one it inherits, two that share it, on
/// its page alone, and in `/Perms` where no field holds it; one that doesn't
/// read is one still; and usage rights are apart.
#[test]
fn a_files_signatures_are_found() {
    let written = |catalog: Dict, more: &[(u32, Body)]| {
        let objects = objects(catalog, sig(vec![]), more);
        signed(&objects, trailer(), SLOT, cms)
    };
    let value = || dict! { "V" => reference(4) };
    let mut certified = catalog(&[], 0);
    certified.set("Perms", dict! { "DocMDP" => reference(4) });
    let mut granted = catalog(&[], 0);
    granted.set("Perms", dict! { "UR3" => reference(4) });
    let kids = dict! { "Kids" => vec![reference(6)], "V" => reference(4) };
    let kid = (6, field("kid", dict! { "Parent" => reference(5) }));
    let four = |field| (field, Some(4), true);

    let files = [
        (
            written(catalog(&[5], 3), &[(5, field("a", value()))]),
            vec![four(Some(0))],
        ),
        (
            written(catalog(&[5], 3), &[(5, field("over", kids)), kid]),
            vec![four(Some(0)), four(Some(1))],
        ),
        (
            written(
                catalog(&[5, 6], 3),
                &[(5, field("a", value())), (6, field("b", value()))],
            ),
            vec![four(Some(0)), four(Some(1))],
        ),
        (written(certified, &[]), vec![four(None)]),
        (written(granted, &[]), vec![]),
        (
            written(
                catalog(&[5], 3),
                &[(5, field("a", dict! { "V" => reference(3) }))],
            ),
            vec![(Some(0), Some(3), true)],
        ),
        (
            written(catalog(&[5], 3), &[(5, field("a", dict! { "V" => 7 }))]),
            vec![(Some(0), None, false)],
        ),
    ];
    for (n, (file, wanted)) in files.iter().enumerate() {
        for pdf in each(file) {
            let signatures = pdf.signatures().unwrap();
            assert_eq!(&listed(&signatures), wanted, "{n}, {:?}", pdf.rules());
            assert!(!signatures.missing());
            assert_eq!(signatures.usage_rights().is_some(), n == 4);
            let mut told: Vec<(_, Fault)> = Vec::new();
            assert_eq!(
                listed(&pdf.signatures_with(&mut told).unwrap()),
                listed(&signatures)
            );
            let unread = told
                .iter()
                .any(|(_, fault)| *fault == Fault::UnreadableSignature);
            assert_eq!(unread, n == 6, "{told:?}");
        }
    }

    // One that doesn't read permits nothing, and says why.
    let check = &open(&files[6].0);
    let check = check
        .check_signature(&check.signatures().unwrap().signed()[0])
        .unwrap();
    assert_eq!(check.shape.covers(), None);
    assert!(matches!(
        check.integrity,
        Integrity::Unknown(Unchecked::Unplaced(_))
    ));
    assert_eq!(check.permits, Permits::nothing(Unproven::NoRevision));
}

/// A signature on its page alone is the form's by PDFium's rules, the
/// facade's own; by ISO 32000-2's it's no field's, which the form's flag then
/// says something of.
#[test]
fn a_signature_on_its_page_alone_is_found_or_said_to_be_missing() {
    let widget = dict! {
        "Subtype" => Object::name("Widget"),
        "Rect" => vec![Object::from(0); 4],
        "V" => reference(4),
    };
    let page = dict! {
        "Type" => Object::name("Page"),
        "Parent" => reference(2),
        "Annots" => vec![reference(5)],
    };
    let more = [(3, page.into()), (5, field("alone", widget))];
    let objects = objects(catalog(&[], 3), sig(vec![doc_mdp(1)]), &more);
    let file = signed(&objects, trailer(), SLOT, cms);
    let later = later(&file);
    let [iso, pdfium] = each(&file);
    assert_eq!(
        listed(&pdfium.signatures().unwrap()),
        [(Some(0), Some(4), true)]
    );
    let signatures = iso.signatures().unwrap();
    assert!(signatures.signed().is_empty() && signatures.missing());

    // The update leaves the page without it: gone from the file as it is.
    assert!(open(&later).signatures().unwrap().missing());
    let annots = dict! {
        "Type" => Object::name("Page"),
        "Parent" => reference(2),
        "Annots" => vec![reference(5)],
        "Rotate" => 90,
    };
    let kept = updated(&file, &[(3, annots.into())], &[], trailer());
    let [(covers, intact, permits)] = &checked(&open(&kept))[..] else {
        panic!("one signature");
    };
    assert_eq!((*covers, *intact), (Some(Covered::Revision(0)), true));
    // Found on its page in the revision it signed.
    assert_eq!(
        (permits.access, permits.why_nothing),
        (Some(Access::Nothing), None)
    );
}

/// Each signature is held to the file or the revision it covers, and permits
/// what that revision says.
#[test]
fn a_signature_is_checked_against_the_revision_it_signed() {
    let first = file(sig(vec![doc_mdp(2)]));
    let twice = again(&first, sig(vec![]));
    let changed = {
        let mut file = twice.clone();
        // A byte the first signature signed, of a comment's worth.
        let at = offset_of(&file, 3) + b"3 0 obj".len();
        assert_eq!(file[at], b'\n');
        file[at] = b' ';
        file
    };
    let file_ = Some(Covered::File);
    let revision = |n| Some(Covered::Revision(n));
    let certified = (Some(Access::Fill), Some(true), None);
    let approved = (None, Some(false), None);
    for (name, file, wanted) in [
        ("signed", first.clone(), vec![(file_, true, certified)]),
        (
            "updated since",
            later(&first),
            vec![(revision(0), true, certified)],
        ),
        (
            "signed twice",
            twice.clone(),
            vec![(revision(0), true, certified), (file_, true, approved)],
        ),
        (
            "and updated since",
            later(&twice),
            vec![
                (revision(0), true, certified),
                (revision(1), true, approved),
            ],
        ),
        (
            "changed where both signed",
            changed,
            vec![(revision(0), false, certified), (file_, false, approved)],
        ),
        (
            "with bytes before its header",
            [&b"junk\n"[..], &later(&first)].concat(),
            vec![(revision(0), true, certified)],
        ),
    ] {
        for pdf in each(&file) {
            let checked: Vec<_> = checked(&pdf)
                .into_iter()
                .map(|(covers, intact, p)| (covers, intact, (p.access, p.certifies, p.why_nothing)))
                .collect();
            assert_eq!(checked, wanted, "{name}, {:?}", pdf.rules());
        }
    }
}

/// What an update says of a signature isn't what it permits: a `/Lock` put
/// where the signed one was; and its own object written again with looser
/// words, whose value is then outside what its range leaves out, permits
/// nothing.
#[test]
fn an_update_does_not_loosen_what_was_signed() {
    let locked = [
        (
            5,
            field("a", dict! { "V" => reference(4), "Lock" => reference(6) }),
        ),
        (6, dict! { "Action" => Object::name("All") }.into()),
    ];
    let objects = objects(catalog(&[5], 3), sig(vec![doc_mdp(1)]), &locked);
    let file = signed(&objects, trailer(), SLOT, cms);
    let include = dict! {
        "Action" => Object::name("Include"), "Fields" => vec![Object::text("z")],
    };
    let looser = updated(&file, &[(6, include.into())], &[], trailer());
    for pdf in each(&looser) {
        let [(covers, true, permits)] = &checked(&pdf)[..] else {
            panic!("one signature, intact");
        };
        assert_eq!(*covers, Some(Covered::Revision(0)));
        assert_eq!(permits.access, Some(Access::Nothing));
        assert_eq!(
            (&permits.locks[..], permits.why_nothing),
            (&[Lock::All][..], None)
        );
    }

    let [pdf, _] = each(&file);
    let mut own = pdf.signatures().unwrap().signed()[0]
        .dict()
        .unwrap()
        .clone();
    own.set("Reference", vec![doc_mdp(3)]);
    let rewritten = updated(&file, &[(4, own.into())], &[], trailer());
    for pdf in each(&rewritten) {
        let signatures = pdf.signatures().unwrap();
        let check = pdf.check_signature(&signatures.signed()[0]).unwrap();
        assert!(matches!(check.integrity, Integrity::Intact(_)));
        assert_eq!(check.shape.gap, Gap::Wrong(GapFault::Contents));
        assert_eq!(check.shape.end, End::Revision(0));
        assert_eq!(check.permits, Permits::nothing(Unproven::NoRevision));
    }
}

/// A range that leaves out the value counted from the header, and whose
/// digest matches the bytes counted from the file's first, says nothing of
/// what the file is: the shape is asked where the digest matched.
#[test]
fn a_shape_is_of_the_bytes_the_digest_matched() {
    let before = b"junk\n";
    let file = [&before[..], &file(sig(vec![]))].concat();
    let pdf = open(&file);
    let signatures = pdf.signatures().unwrap();
    let dict = signatures.signed()[0].dict().unwrap();
    let range = dict.get("ByteRange").unwrap().as_array().unwrap();
    let range: Vec<i64> = range.iter().map(|n| n.as_integer().unwrap()).collect();
    let [_, start, _, _] = range[..] else {
        panic!("two pairs");
    };
    // The end of the value, its padding, is among those bytes and stays.
    let value: String = (cms(&covered(&file, &range)).iter())
        .map(|b| format!("{b:02x}"))
        .collect();
    let at = before.len() + start as usize + 1;
    let mut other = file.clone();
    other[at..at + value.len()].copy_from_slice(value.as_bytes());

    let pdf = open(&other);
    let signatures = pdf.signatures().unwrap();
    let check = pdf.check_signature(&signatures.signed()[0]).unwrap();
    let Integrity::Intact(by) = &check.integrity else {
        panic!("{:?}", check.integrity);
    };
    assert_eq!(
        (by.origin, check.shape.origin),
        (Origin::Start, Origin::Start)
    );
    assert_eq!(check.shape.covers(), None);
    assert_eq!(check.permits, Permits::nothing(Unproven::NoRevision));
}

/// Spoils the `startxref` of the first revision of `file`, which its update
/// doesn't go by.
fn damage_first_startxref(file: &mut [u8]) {
    let key = b"startxref\n";
    let at = file.windows(key.len()).position(|w| w == key).unwrap() + key.len();
    file[at..at + 3].copy_from_slice(b"000");
}

/// A revision that opens only by a scan for its objects isn't known to be
/// the one signed, so nothing's proven by it, whatever it says.
#[test]
fn a_revision_read_by_scanning_permits_nothing() {
    let file = later(&file(sig(vec![doc_mdp(3)])));
    let mut damaged = file.clone();
    damage_first_startxref(&mut damaged);
    for (file, access) in [(&file, Access::Annotate), (&damaged, Access::Nothing)] {
        for pdf in each(file) {
            let signatures = pdf.signatures().unwrap();
            let check = pdf.check_signature(&signatures.signed()[0]).unwrap();
            assert_eq!(check.shape.covers(), Some(Covered::Revision(0)));
            assert_eq!(check.permits.access, Some(access), "{:?}", pdf.rules());
            let proven = check.permits.why_nothing.is_none();
            assert_eq!(proven, access == Access::Annotate);
        }
    }
}

/// Several fields that hold one signature share its answer.
#[test]
fn a_shared_signature_is_checked_once() {
    let value = || dict! { "V" => reference(4) };
    let more = [(5, field("a", value())), (6, field("b", value()))];
    let objects = objects(catalog(&[5, 6], 3), sig(vec![]), &more);
    let file = signed(&objects, trailer(), SLOT, cms);
    let pdf = open(&file);
    let checks = pdf.check_signatures(&pdf.signatures().unwrap()).unwrap();
    assert_eq!(checks.len(), 2);
    assert!(Arc::ptr_eq(&checks[0], &checks[1]));
}

/// Bytes read by position, each range asked for kept, and failing once told
/// to.
struct Watched {
    bytes: Vec<u8>,
    asked: Mutex<Vec<Range<usize>>>,
    fails: AtomicBool,
}

impl Watched {
    fn new(bytes: Vec<u8>) -> Watched {
        Watched {
            bytes,
            asked: Mutex::default(),
            fails: AtomicBool::new(false),
        }
    }
}

impl ByteSource for Watched {
    fn len(&self) -> usize {
        self.bytes.len()
    }

    fn read_at(&self, at: Range<usize>) -> io::Result<Cow<'_, [u8]>> {
        if self.fails.load(Ordering::Relaxed) {
            return Err(io::Error::other("the disk is gone"));
        }
        self.asked.lock().unwrap().push(at.clone());
        Ok(Cow::Borrowed(&self.bytes[at]))
    }
}

/// `file` with the dictionary of object 6, which has a `/ByteRange` of
/// [`WIDE`] and a `/Contents` of `mark`, covering the file but its own value.
fn covering(mut file: Vec<u8>, mark: &str) -> Vec<u8> {
    let find = |file: &[u8], key: &str| {
        let key = key.as_bytes();
        file.windows(key.len()).rposition(|w| w == key).unwrap()
    };
    let value = format!("({mark})");
    let start = find(&file, &value);
    let end = start + value.len();
    let written = WIDE.map(|n| n.to_string()).join(" ");
    let at = find(&file, &written);
    let range = format!("0 {start} {end} {}", file.len() - end);
    let range = format!("{range:<0$}", written.len());
    file[at..at + range.len()].copy_from_slice(range.as_bytes());
    file
}

/// Numbers as wide as any a `/ByteRange` here has.
const WIDE: [i64; 4] = [7_111_111, 7_222_222, 7_333_333, 7_444_444];

/// A revision is opened once however many signatures cover it, and each
/// other once more: a file read by position is read back from its end as it's
/// opened, so each opening is reads of the bytes up to there.
#[test]
fn each_revision_is_opened_once() {
    let mut other = sig(vec![]);
    other.set("ByteRange", WIDE.map(Object::from).to_vec());
    other.set("Contents", Object::text("the other's"));
    let more = [
        (5, field("a", dict! { "V" => reference(4) })),
        (6, other.into()),
        (7, field("b", dict! { "V" => reference(6) })),
    ];
    let objects = objects(catalog(&[5, 7], 3), sig(vec![]), &more);
    // Two of one revision, each leaving out its own value.
    let first = covering(signed(&objects, trailer(), SLOT, cms), "the other's");
    let third: [(u32, Body); 3] = [
        (1, catalog(&[5, 7, 9], 3).into()),
        (8, sig(vec![]).into()),
        (9, field("c", dict! { "V" => reference(8) })),
    ];
    let slot = Slot { object: 8, ..SLOT };
    let second = signed_update(&first, &third, trailer(), slot, cms);
    let ends = [first.len(), second.len()];
    let pdf = pdfs::from_bytes(Watched::new(later(&second))).unwrap();
    let signatures = pdf.signatures().unwrap();
    let checks = pdf.check_signatures(&signatures).unwrap();
    let covers: Vec<_> = checks.iter().map(|check| check.shape.covers()).collect();
    let revision = |n| Some(Covered::Revision(n));
    assert_eq!(covers, [revision(0), revision(0), revision(1)]);
    assert!(
        checks
            .iter()
            .all(|check| check.permits.why_nothing.is_none())
    );

    let source = pdf.reading().source();
    // How many of the reads `run` makes end where each revision does.
    let opened = |run: &dyn Fn()| {
        source.asked.lock().unwrap().clear();
        run();
        let asked = source.asked.lock().unwrap();
        ends.map(|end| asked.iter().filter(|at| at.end == end).count())
    };
    let [first, other, third] = [0, 1, 2].map(|at| {
        let signature = &signatures.signed()[at];
        opened(&|| drop(pdf.check_signature(signature).unwrap()))
    });
    assert!(first[0] > 1 && other[0] > 1 && third[1] > 1);
    assert_eq!([first[1], other[1], third[0]], [0; 3]);
    // The other's value is no message, so nothing is hashed for it, and it
    // adds no read to the first's where the revision is opened once.
    let all = opened(&|| drop(pdf.check_signatures(&signatures).unwrap()));
    assert_eq!(all, [first[0], third[1]]);
}

/// What a signature permits is asked without hashing what it covers: few of
/// a file's bytes are read, and work that doesn't hash them is enough.
#[test]
fn what_is_permitted_is_asked_without_hashing() {
    const FILLER: usize = 4_000_000;
    let more = [
        (5, field("a", dict! { "V" => reference(4) })),
        (8, Body::stream(dict! {}, " ".repeat(FILLER).as_bytes())),
    ];
    let objects = objects(catalog(&[5], 3), sig(vec![doc_mdp(1)]), &more);
    let file = signed(&objects, trailer(), SLOT, cms);
    let mut options = Options::DEFAULT;
    // Half of what hashing it takes.
    options.bounds = Bounds::DEFAULT.with_work(FILLER as u64 / 64 / 2);
    let pdf = options.from_bytes(Watched::new(file)).unwrap();
    let signatures = pdf.signatures().unwrap();
    pdf.reading().source().asked.lock().unwrap().clear();
    let permits = pdf.signature_permits(&signatures).unwrap();
    assert_eq!(permits[0].shape.covers(), Some(Covered::File));
    assert_eq!(permits[0].permits.access, Some(Access::Nothing));
    let asked = pdf.reading().source().asked.lock().unwrap();
    let read: usize = asked.iter().map(Range::len).sum();
    assert!(read < FILLER / 10, "{read} bytes read");
    drop(asked);
    let error = pdf.check_signatures(&signatures).unwrap_err();
    assert!(error.budget().is_some(), "{error:?}");
}

/// Usage rights are what the revision they signed grants, and not what an
/// update says of them; and nothing where that revision isn't proven.
#[test]
fn usage_rights_are_read_from_the_revision_they_signed() {
    let grants = |names: &[&str]| -> (u32, Body) {
        let names: Vec<Object> = names.iter().map(|&name| Object::name(name)).collect();
        let params = dict! { "V" => Object::name("2.2"), "Form" => names };
        let ur3 = dict! { "TransformMethod" => Object::name("UR3"), "TransformParams" => params };
        (6, ur3.into())
    };
    let mut granted = catalog(&[], 0);
    granted.set("Perms", dict! { "UR3" => reference(4) });
    let entries = sig(vec![reference(6)]);
    let objects = objects(granted, entries, &[grants(&["FillIn"])]);
    let first = signed(&objects, trailer(), SLOT, cms);
    let looser = updated(&first, &[grants(&["FillIn", "Add"])], &[], trailer());
    for file in [&first, &looser] {
        for pdf in each(file) {
            let signatures = pdf.signatures().unwrap();
            let rights = pdf.usage_rights(&signatures).unwrap().unwrap();
            assert_eq!(rights.granted, Rights::FORM_FILL_IN, "{:?}", pdf.rules());
            assert_eq!(rights.why_none, None);
            // It's none of the signatures, and its own bytes are checked.
            assert!(pdf.signature_permits(&signatures).unwrap().is_empty());
            let own = pdf.check_signature(signatures.usage_rights().unwrap());
            assert!(matches!(own.unwrap().integrity, Integrity::Intact(_)));
        }
    }

    let mut damaged = looser;
    damage_first_startxref(&mut damaged);
    let pdf = open(&damaged);
    let rights = pdf.usage_rights(&pdf.signatures().unwrap()).unwrap();
    assert_eq!(rights, Some(UsageRights::none(Unproven::NoRevision)));
    let none = file(sig(vec![]));
    let pdf = open(&none);
    assert_eq!(pdf.usage_rights(&pdf.signatures().unwrap()).unwrap(), None);
}

/// A form that's read already gives the signatures it gives when it's read
/// for them, and names their fields.
#[test]
fn a_form_read_already_names_its_signatures() {
    let twice = again(&file(sig(vec![])), sig(vec![]));
    for pdf in each(&twice) {
        let form = pdf.form().unwrap().unwrap();
        let mut told: Vec<(_, Fault)> = Vec::new();
        let signatures = pdf.signatures_in(Some(&form), &mut told).unwrap();
        assert_eq!(listed(&signatures), listed(&pdf.signatures().unwrap()));
        let names = signatures
            .signed()
            .iter()
            .map(|s| form.full_name(s.field().unwrap()));
        let names: Vec<String> = names.map(Option::unwrap).collect();
        assert_eq!(names, ["a", "b"]);
        // Without its form the file is one that says it has one.
        assert!(pdf.signatures_in(None, &mut ()).unwrap().missing());
    }
}

/// What a check takes is within the file's bounds or an error the finders
/// find: the bytes hashed, a revision's length, and what's read of it.
#[test]
fn a_check_past_the_bounds_is_an_error() {
    let file = later(&file(sig(vec![doc_mdp(1)])));
    let whole = checked(&open(&file));
    let with = |bounds| {
        let mut options = Options::DEFAULT;
        options.bounds = bounds;
        options.from_bytes(&file[..]).unwrap()
    };
    let (mut fits, mut own) = (None, 0);
    for work in 0.. {
        let pdf = with(Bounds::DEFAULT.with_work(work));
        let checks = pdf
            .signatures()
            .and_then(|signatures| pdf.check_signatures(&signatures).map(|_| ()));
        match checks {
            Ok(()) => {
                fits = Some(work);
                assert_eq!(checked(&pdf), whole);
                break;
            }
            Err(error) => {
                assert!(error.budget().is_some(), "{work}: {error:?}");
                assert!(error.unreadable().is_none());
                own += usize::from(matches!(error, Error::Signatures(_)));
            }
        }
    }
    assert!(own > 0, "the crate's own error, kept as it gives it");
    // The revision's bytes, and its objects', at the least.
    let least = file.len() as u64 / 16 + 64 * 5;
    assert!(fits > Some(least), "{fits:?}, {least}");

    let pdf = with(Bounds::DEFAULT.with_memory(256));
    let error = pdf.signatures().unwrap_err();
    assert!(error.budget().is_some(), "{error:?}");
}

/// What opening a revision costs is work of the call that opened it: its
/// length, its objects, its pages, and what its object streams decode to,
/// however few bytes they're written in. Each file here has a revision made
/// mostly of one of them, and doesn't fit the work that one alone is charged:
/// a unit for 8 bytes, 64 an object, and 8 a page.
#[test]
fn what_a_revision_costs_is_charged() {
    const TEXT: usize = 400_000;
    let own = (5, field("a", dict! { "V" => reference(4) }));
    let of = |more: &[(u32, Body)]| {
        let more = [std::slice::from_ref(&own), more].concat();
        let objects = objects(catalog(&[5], 3), sig(vec![]), &more);
        later(&signed(&objects, trailer(), SLOT, cms))
    };
    let filler: (u32, Body) = (8, dict! { "X" => Object::text(&"a".repeat(TEXT)) }.into());
    let small: Vec<(u32, Body)> = (8..2_008).map(|n| (n, dict! {}.into())).collect();
    let kids = dict! {
        "Type" => Object::name("Pages"), "Kids" => vec![reference(3); 20_000], "Count" => 20_000,
    };

    // Saved whole, its objects are in object streams.
    let clear = objects(catalog(&[], 0), sig(vec![]), std::slice::from_ref(&filler));
    let clear = fixture::file("1.7", &clear, trailer(), fixture::Xref::Table);
    let packed = open(&clear).edit().unwrap().to_bytes().unwrap();
    let more: [(u32, Body); 3] = [
        (1, catalog(&[5], 3).into()),
        (4, sig(vec![]).into()),
        own.clone(),
    ];
    let packed = later(&signed_update(&packed, &more, trailer(), SLOT, cms));
    assert!(packed.len() < TEXT / 50, "{} bytes", packed.len());

    for (what, file, least) in [
        ("bytes", of(&[filler]), TEXT as u64 / 8),
        ("objects", of(&small), 64 * 2_000),
        ("pages", of(&[(2, kids.into())]), 8 * 20_000),
        ("decoded", packed, TEXT as u64 / 8),
    ] {
        let within = |work| {
            let mut options = Options::DEFAULT;
            options.bounds = Bounds::DEFAULT.with_work(work);
            let pdf = options.from_bytes(&file[..]).unwrap();
            let signatures = pdf.signatures().unwrap();
            pdf.check_signatures(&signatures)
        };
        let error = within(least).unwrap_err();
        assert!(error.budget().is_some(), "{what}: {error:?}");
        let checks = within(least * 3 / 2).unwrap();
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].permits.why_nothing, None, "{what}");
    }
}

/// The settings of a file encrypted by a password.
fn settings() -> Settings<'static> {
    Settings {
        kind: Kind::Aes256,
        user: b"user",
        owner: b"owner",
        p: -4,
        id: b"0123456789abcdef",
        encrypt_metadata: true,
    }
}

/// A file no password opened is an error, and never one with no signature.
#[test]
fn a_locked_file_is_an_error() {
    let mut value = sig(vec![]);
    value.set("Name", Object::text("Ada"));
    let own = (5, field("a", dict! { "V" => reference(4) }));
    let objects = objects(catalog(&[5], 3), value, &[own]);
    let file = fixture::encrypted(&settings(), &objects, trailer());
    let pdf = open(&file);
    let error = pdf.signatures().unwrap_err();
    assert_eq!(error.unreadable().map(|u| u.why), Some(Why::Locked));

    let pdf = pdf
        .unlock(&pdfs::prelude::Password("user").encodings())
        .unwrap();
    assert_eq!(
        listed(&pdf.signatures().unwrap()),
        [(Some(0), Some(4), true)]
    );
}

/// A revision that takes a password where the file after it takes none can't
/// be read, so what signed it permits nothing, and the file is no error.
#[test]
fn a_locked_revision_permits_nothing() {
    let values = pdfs::crypt::writer::dictionary(&settings());
    let encrypt = pdfs::structure::write::encryption(&values, None);
    let more = [
        (5, field("a", dict! { "V" => reference(4) })),
        (8, encrypt.into()),
    ];
    let objects = objects(catalog(&[5], 3), sig(vec![doc_mdp(3)]), &more);
    let id = Object::text("0123456789abcdef");
    let locked = dict! {
        "Root" => reference(1), "Encrypt" => reference(8), "ID" => vec![id.clone(), id],
    };
    let first = signed(&objects, locked, SLOT, cms);
    assert!(open(&first).signatures().is_err());
    for pdf in each(&later(&first)) {
        let [(covers, true, permits)] = &checked(&pdf)[..] else {
            panic!("one signature, intact");
        };
        assert_eq!(*covers, Some(Covered::Revision(0)));
        assert_eq!(*permits, Permits::nothing(Unproven::NoRevision));
    }
}

/// A source that stops giving its bytes is the reading's error, its cause
/// kept, and never that a signature is broken.
#[test]
fn a_source_that_fails_is_no_verdict() {
    let pdf = pdfs::from_bytes(Watched::new(file(sig(vec![])))).unwrap();
    let signatures = pdf.signatures().unwrap();
    pdf.reading().source().fails.store(true, Ordering::Relaxed);
    let error = pdf.check_signatures(&signatures).unwrap_err();
    assert!(matches!(&error, Error::Read(_)), "{error:?}");
    let said = pdfs::objects::chain(&error).to_string();
    assert!(said.contains("the disk is gone"), "{said}");
}

/// A document is saved the same whether or not its file's signatures were
/// read and checked, whole and as an update.
#[test]
fn checking_moves_nothing_that_is_saved() {
    let file = later(&again(&file(sig(vec![doc_mdp(1)])), sig(vec![])));
    let saved = |pdf: &Pdf<&[u8]>| {
        let mut doc = pdf.edit().unwrap();
        let page = ObjectId::new(3, 0);
        let mut turned = doc.structure().get(page).unwrap().clone();
        turned.as_dict_mut().unwrap().set("Rotate", 180);
        doc.structure_mut().set(page, turned);
        let mut update = Vec::new();
        doc.save_update_to(&mut update).unwrap();
        (doc.to_bytes().unwrap(), update)
    };
    let before = saved(&open(&file));
    let pdf = open(&file);
    let mut doc = pdf.edit().unwrap();
    assert_eq!(checked(&pdf).len(), 2);
    assert_eq!(saved(&pdf), before);
    assert!(!before.1.is_empty());
    // One opened to edit before, too.
    let kept = doc.to_bytes().unwrap();
    assert_eq!(kept, open(&file).edit().unwrap().to_bytes().unwrap());
}

/// A document timestamp is one of the signatures, and says it is.
#[test]
fn a_document_timestamp_is_listed_as_one() {
    let mut stamp = sig(vec![]);
    stamp.set("Type", Object::name("DocTimeStamp"));
    stamp.set("SubFilter", Object::name("ETSI.RFC3161"));
    let file = file(stamp);
    let pdf = open(&file);
    let signatures = pdf.signatures().unwrap();
    assert_eq!(signatures.signed()[0].kind(), SignatureKind::DocTimeStamp);
}
