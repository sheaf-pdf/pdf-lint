//! What a signature's range leaves out and where it ends, over files
//! pdf-fixtures writes and bytes parsed where they are.

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;

use pdf_objects::parse::Parser;

use super::*;
use crate::{
    Covered, End, FileError, Gap, GapFault, Layout, Origin, RevisionEnd, Shape, SignedFile,
    Unplaced,
};

/// A file that holds the crate to asking for bytes it has, and few.
struct Held<'a> {
    bytes: &'a [u8],
    given: Cell<u64>,
}

impl SignedFile for Held<'_> {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&self, range: Range<u64>) -> Result<Cow<'_, [u8]>, FileError> {
        assert!(range.start <= range.end && range.end <= self.len());
        self.given.set(self.given.get() + range.end - range.start);
        self.bytes.read_at(range)
    }
}

/// The ends of `reading`'s revisions, as a [`Layout`] takes them.
pub(crate) fn ends(reading: &Reading<&[u8]>) -> Vec<Option<RevisionEnd>> {
    let end = |end: pdf_structure::RevisionEnd| RevisionEnd {
        eof: end.eof() as u64,
        line: end.line() as u64,
    };
    (reading.revisions().iter())
        .map(|r| r.end.map(end))
        .collect()
}

/// Each signature of the PDF file `file`, whose catalog is object 1, given
/// with the file's layout as it reads.
pub(super) fn each(file: &[u8], mut given: impl FnMut(&Signature<'_>, &Layout<'_>)) {
    let reading = Reading::open(file, &Options::DEFAULT).unwrap();
    let revisions = ends(&reading);
    let layout = Layout {
        header: reading.facts().header_offset.unwrap() as u64,
        revisions: &revisions,
    };
    let root = reading.get(id(1)).unwrap().as_dict().unwrap();
    let (signatures, _) = read(&reading, root, Rules::Iso);
    for signature in signatures.signed() {
        given(signature, &layout);
    }
}

fn shape(signature: &Signature<'_>, file: &[u8], layout: &Layout<'_>) -> Shape {
    let file = Held {
        bytes: file,
        given: Cell::new(0),
    };
    let shape = signature.shape(&file, layout, &mut Budget::default());
    assert!(file.given.get() <= 9);
    shape.unwrap()
}

/// The shape of each signature of `file`.
fn shapes(file: &[u8]) -> Vec<Shape> {
    let mut shapes = Vec::new();
    each(file, |signature, layout| {
        shapes.push(shape(signature, file, layout));
    });
    shapes
}

fn made(gap: Gap, end: End) -> Shape {
    Shape {
        gap,
        end,
        origin: Origin::Header,
    }
}

const fn wrong(gap: GapFault) -> Gap {
    Gap::Wrong(gap)
}

/// A file of one signature, field 5's, and where its `/Contents` is.
fn one() -> (Vec<u8>, i64, i64) {
    let own = (5, field("a", dict! { "V" => reference(4) }).into());
    let file = signed_file(&[5], approval(), &[own]);
    let (start, end) = value_of(&file);
    (file, start, end)
}

/// Where the last `/Contents` of `file` starts and ends, by its bytes.
fn value_of(file: &[u8]) -> (i64, i64) {
    let key = b"/Contents ";
    let at = (file.windows(key.len()))
        .rposition(|w| w == key)
        .expect("a /Contents");
    let start = at + key.len();
    let len = file[start..].iter().position(|&b| b == b'>').unwrap() + 1;
    (start as i64, (start + len) as i64)
}

/// `file` with the numbers of its last `/ByteRange` written over, its length
/// as it was.
fn ranged(file: &[u8], numbers: &[i64]) -> Vec<u8> {
    let key = b"/ByteRange [";
    let at = file.windows(key.len()).rposition(|w| w == key).unwrap() + key.len();
    let width = file[at..].iter().position(|&b| b == b']').unwrap();
    let numbers: Vec<String> = numbers.iter().map(i64::to_string).collect();
    let numbers = format!("{:<width$}", numbers.join(" "));
    assert_eq!(numbers.len(), width);
    let mut file = file.to_vec();
    file[at..at + width].copy_from_slice(numbers.as_bytes());
    file
}

/// The page written again: an update that signs nothing.
fn later(file: &[u8]) -> Vec<u8> {
    let page = dict! { "Type" => Object::name("Page"), "Parent" => reference(2) };
    updated(file, &[(3, page.into())], &[], trailer())
}

/// A range that leaves out `/Contents`, and those that nearly do: what's left
/// out and where the range ends are each their own answer, and only an exact
/// one covers anything.
#[test]
fn a_range_leaves_out_contents_or_something_else() {
    use GapFault::{Contents, Order, Pairs, Start};
    let (file, s, e) = one();
    let n = file.len() as i64;
    let file_end = End::File;
    let none = End::Unknown(Unplaced::BadRange);
    let cases: [(&str, &[i64], Gap, End); 21] = [
        ("exact", &[0, s, e, n - e], Gap::Exact, file_end),
        // A byte wide or short, on each side.
        (
            "wide before",
            &[0, s - 1, e, n - e],
            wrong(Contents),
            file_end,
        ),
        (
            "short before",
            &[0, s + 1, e, n - e],
            wrong(Contents),
            file_end,
        ),
        (
            "wide after",
            &[0, s, e + 1, n - e - 1],
            wrong(Contents),
            file_end,
        ),
        (
            "short after",
            &[0, s, e - 1, n - e + 1],
            wrong(Contents),
            file_end,
        ),
        ("elsewhere", &[0, 10, 20, n - 20], wrong(Contents), file_end),
        ("no gap", &[0, s, s, n - s], wrong(Contents), file_end),
        ("late", &[1, s - 1, e, n - e], wrong(Start), file_end),
        ("overlapping", &[0, e, s, n - s], wrong(Order), file_end),
        ("backwards", &[0, n, 0, 9], wrong(Order), file_end),
        ("swapped", &[e, n - e, 0, s], wrong(Start), file_end),
        // Past the end, by a byte and by as many as there are.
        ("past", &[0, s, e, n - e + 1], Gap::Exact, End::PastEnd),
        ("far past", &[0, s, e, i64::MAX], Gap::Exact, End::PastEnd),
        ("all past", &[0, i64::MAX, 0, 1], wrong(Order), End::PastEnd),
        // An empty pair names no byte, so it ends nothing.
        ("none after", &[0, s, e, 0], wrong(Pairs), End::Elsewhere),
        ("none before", &[0, 0, e, n - e], wrong(Pairs), file_end),
        ("empty", &[0, 0, 0, 0], wrong(Pairs), End::Elsewhere),
        (
            "empty, at the end",
            &[0, 0, n, 0],
            wrong(Pairs),
            End::Elsewhere,
        ),
        ("one pair", &[0, n], wrong(Pairs), file_end),
        (
            "three pairs",
            &[0, s, e, 1, e + 1, n - e - 1],
            wrong(Pairs),
            file_end,
        ),
        ("below 0", &[0, s, e, -1], wrong(Pairs), none),
    ];
    for (what, range, gap, end) in cases {
        let shapes = shapes(&ranged(&file, range));
        assert_eq!(shapes, [made(gap, end)], "{what}");
        let covers = (what == "exact").then_some(Covered::File);
        assert_eq!(shapes[0].covers(), covers, "{what}");
    }
}

/// Numbers that aren't pairs, and more pairs than are read.
#[test]
fn a_range_is_a_few_pairs() {
    let of = |numbers: Vec<Object>, header| {
        let mut sig = approval();
        sig.set("ByteRange", numbers);
        sig.set("Contents", Object::text("value"));
        let store = Store::new([(1, field("a", dict! { "V" => sig }))]);
        let catalog = catalog(&[1], 3);
        let (signatures, _) = read(&store, &catalog, Rules::Iso);
        let layout = Layout {
            header,
            revisions: &[],
        };
        shape(&signatures.signed()[0], &[b'x'; 9], &layout)
    };
    let pairs = |count: usize| {
        [0, 9]
            .repeat(count)
            .into_iter()
            .map(Object::from)
            .collect::<Vec<_>>()
    };
    let bad = End::Unknown(Unplaced::BadRange);
    for (numbers, end) in [
        (vec![], bad),
        (vec![0.into(), 9.into(), 9.into()], bad),
        (pairs(1), End::File),
        (pairs(8), End::File),
        (pairs(9), bad),
    ] {
        assert_eq!(of(numbers, 0), made(wrong(GapFault::Pairs), end));
    }
    // Past any number of 64 bits by the length alone, and by the offset.
    for numbers in [[0, 9], [5, 5]] {
        let numbers = numbers.map(Object::from).to_vec();
        let past = made(wrong(GapFault::Pairs), End::PastEnd);
        assert_eq!(of(numbers, u64::MAX), past);
    }
    let mut real = pairs(2);
    real[1] = Object::from(9.0);
    let none = Unplaced::NoRange;
    assert_eq!(of(real, 0), made(Gap::Unknown(none), End::Unknown(none)));
    // No file wrote the value, so it's nowhere in one.
    let shape = of([0, 1, 8, 1].map(Object::from).to_vec(), 0);
    assert_eq!(shape, made(Gap::Unknown(Unplaced::NoPlace), End::File));
}

/// The shape of the signature dictionary `written` has, at byte 0 of what
/// comes of it, in the object stream `stream` where it's in one: `RANGE` in
/// it is a range that's exact around `gap`.
fn parsed(
    written: &str,
    gap: &str,
    stream: Option<ObjectId>,
    rules: Rules,
    more: &[(u32, Object)],
) -> Shape {
    let numbers = |s, e, n: usize| format!("[{:<20}]", format!("0 {s} {e} {}", n - e));
    let wide = written.replace("RANGE", &numbers(0, 0, 0));
    let start = wide.find(gap).unwrap();
    let bytes = written.replace("RANGE", &numbers(start, start + gap.len(), wide.len()));
    let mut parser = Parser::at(bytes.as_bytes(), 0).rules(rules);
    if let Some(stream) = stream {
        parser = parser.in_stream(stream);
    }
    let sig = parser.value(&mut ()).unwrap();
    let mut store = Store::new([(1, field("a", dict! { "V" => reference(2) })), (2, sig)]);
    store.objects.extend(more.iter().cloned());
    let catalog = catalog(&[1], 3);
    let (signatures, _) = read(&store, &catalog, rules);
    shape(
        &signatures.signed()[0],
        bytes.as_bytes(),
        &Layout::default(),
    )
}

/// Whose value a range is around counts, and not that it's around one: a
/// value in an object stream, by reference, written twice, or no string has
/// no exact gap, though the numbers fit.
#[test]
fn only_a_value_written_in_its_dictionary_fits() {
    let own = "<< /ByteRange RANGE /Contents <3000> >>";
    let twice = "<< /Contents <30> /ByteRange RANGE /Contents <3000> >>";
    let ranges = "<< /ByteRange [0 1 2 3] /ByteRange RANGE /Contents <3000> >>";
    // Object 7, read where the range leaves it out.
    let apart = "<< /ByteRange RANGE /Contents 7 0 R >> <3000> %";
    let laid = apart.replace("RANGE", &" ".repeat(22));
    let at = laid.find("<3000>").unwrap();
    let seven = Parser::at(laid.as_bytes(), at).value(&mut ()).unwrap();
    let seven = (7, seven);

    for rules in RULES {
        let of = |written: &str, gap: &str| parsed(written, gap, None, rules, &[]);
        let gap = |gap| made(gap, End::File);
        assert_eq!(of(own, "<3000>"), gap(Gap::Exact));
        assert_eq!(of(own, "3000"), gap(wrong(GapFault::Contents)));
        let literal = "<< /ByteRange RANGE /Contents (\\060\\)) >>";
        assert_eq!(of(literal, "(\\060\\))"), gap(Gap::Exact));
        let compressed = parsed(own, "<3000>", Some(id(9)), rules, &[]);
        assert_eq!(compressed, gap(wrong(GapFault::Compressed)));
        for value in ["<30>", "<3000>"] {
            let shape = of(twice, value);
            assert_eq!(shape, gap(Gap::Unknown(Unplaced::Twice)));
        }
        let both = made(Gap::Unknown(Unplaced::Twice), End::Unknown(Unplaced::Twice));
        assert_eq!(of(ranges, "<3000>"), both);
        let by_reference = parsed(apart, "<3000>", None, rules, std::slice::from_ref(&seven));
        assert_eq!(by_reference, gap(wrong(GapFault::NotDirect)));
        for no_string in [
            "/Contents /Name",
            "/Contents 77",
            "/Contents null",
            "/Other <30>",
        ] {
            let written = format!("<< /ByteRange RANGE {no_string} >>");
            let value = no_string.split_once(' ').unwrap().1;
            let shape = of(&written, value);
            assert_eq!(
                shape,
                gap(Gap::Unknown(Unplaced::NoContents)),
                "{no_string}"
            );
        }
        let none = Unplaced::NoRange;
        assert_eq!(
            of("<< /Contents <3000> >>", "<3000>"),
            made(Gap::Unknown(none), End::Unknown(none))
        );
    }
}

/// One that doesn't read has no shape.
#[test]
fn an_unreadable_signature_has_no_shape() {
    let store = Store::new([(1, field("a", dict! { "V" => 7 }))]);
    let catalog = catalog(&[1], 3);
    let (signatures, _) = read(&store, &catalog, Rules::Iso);
    let why = Unplaced::Unreadable;
    let shape = shape(&signatures.signed()[0], b"%%EOF", &Layout::default());
    assert_eq!(shape, made(Gap::Unknown(why), End::Unknown(why)));
    assert_eq!(shape.covers(), None);
}

/// With bytes before the header, offsets counted from it or from the first
/// byte both fit, each named; and the gap and the end are told by one of
/// them, never one by each.
#[test]
fn offsets_count_from_the_header_or_the_first_byte() {
    let (file, s, e) = one();
    let n = file.len() as i64;
    let before = b"\xEF\xBB\xBF\r\n";
    let by = before.len() as i64;
    let put = |file: &[u8]| [before, file].concat();
    let mut asked = 0;
    let from_header = put(&file);
    let from_start = put(&ranged(&file, &[0, s + by, e + by, n - e]));
    for (file, origin, other, end) in [
        (&from_header, Origin::Header, Origin::Start, End::Elsewhere),
        (&from_start, Origin::Start, Origin::Header, End::PastEnd),
    ] {
        each(file, |signature, layout| {
            assert_eq!(layout.header, by as u64);
            let shape = shape(signature, file, layout);
            assert_eq!(
                shape,
                Shape {
                    gap: Gap::Exact,
                    end: End::File,
                    origin
                }
            );
            assert_eq!(shape.covers(), Some(Covered::File));
            let budget = &mut Budget::default();
            let at =
                |origin, budget: &mut Budget| signature.shape_at(origin, &file[..], layout, budget);
            assert_eq!(at(origin, budget), Ok(shape));
            let apart = Shape {
                gap: wrong(GapFault::Contents),
                end,
                origin: other,
            };
            assert_eq!(at(other, budget), Ok(apart));
            asked += 1;
        });
    }
    // By neither: the header's is the answer.
    each(&put(&ranged(&file, &[0, 1, 2, 3])), |signature, layout| {
        let shape = shape(signature, &put(&file), layout);
        assert_eq!(shape, made(wrong(GapFault::Contents), End::Elsewhere));
        // A header no file has is no overflow.
        let far = Layout {
            header: u64::MAX,
            ..*layout
        };
        let shape = signature.shape(&file[..], &far, &mut Budget::default());
        assert_eq!(shape, Ok(made(wrong(GapFault::Contents), End::PastEnd)));
        asked += 1;
    });
    // With none before it there's one origin.
    each(&file, |signature, layout| {
        let budget = &mut Budget::default();
        let shape = signature.shape_at(Origin::Start, &file[..], layout, budget);
        assert_eq!(shape, Ok(made(Gap::Exact, End::File)));
        asked += 1;
    });
    assert_eq!(asked, 4);
}

/// `one`'s file, its last line ended by `line`, its range ending `short` of
/// the file.
fn ending(line: &str, short: usize) -> Vec<u8> {
    let (mut file, s, e) = one();
    file.truncate(file.len() - 1);
    assert!(file.ends_with(b"%%EOF"));
    file.extend_from_slice(line.as_bytes());
    let end = (file.len() - short) as i64;
    ranged(&file, &[0, s, e, end - e])
}

/// A range that ends with a revision, the line end after its mark taken or
/// left or, of two bytes, split, is over that revision; and so is one over
/// the file.
#[test]
fn an_end_is_the_files_or_a_revisions() {
    for line in ["", "\n", "\r", "\r\n"] {
        for short in 0..=line.len() {
            let file = ending(line, short);
            assert_eq!(shapes(&file), [made(Gap::Exact, End::File)]);
            if line.is_empty() {
                continue;
            }
            let file = later(&file);
            let [shape] = shapes(&file)[..] else { panic!() };
            assert_eq!(
                shape,
                made(Gap::Exact, End::Revision(0)),
                "{line:?} {short}"
            );
            assert_eq!(shape.covers(), Some(Covered::Revision(0)));
        }
    }
    // A byte short of the mark, and one past its line.
    let (file, s, e) = one();
    let n = file.len() as i64;
    let file = later(&file);
    for end in [n - 2, n + 1] {
        let file = ranged(&file, &[0, s, e, end - e]);
        assert_eq!(shapes(&file), [made(Gap::Exact, End::Elsewhere)]);
    }

    // Two signatures and an update: each the revision it signed.
    let [_, _, twice] = &files()[..] else {
        panic!()
    };
    let first = made(Gap::Exact, End::Revision(0));
    assert_eq!(shapes(twice), [first, made(Gap::Exact, End::File)]);
    let second = made(Gap::Exact, End::Revision(1));
    assert_eq!(shapes(&later(twice)), [first, second]);
}

/// A range that ends with a revision and leaves out more than `/Contents`
/// before it says where it ends and covers nothing.
#[test]
fn an_end_is_not_what_is_covered() {
    let (file, s, e) = one();
    let n = file.len() as i64;
    for file in [
        ranged(&file, &[0, s - 3, e, n - e]),
        ranged(&file, &[0, 1, e, n - e]),
    ] {
        let [shape] = shapes(&later(&file))[..] else {
            panic!()
        };
        assert_eq!(shape, made(wrong(GapFault::Contents), End::Revision(0)));
        assert_eq!(shape.covers(), None);
    }
}

/// A signature an update wrote again, its range and its value with it, has
/// its value elsewhere than its range leaves out: only the one that was
/// signed is exact.
#[test]
fn a_signature_written_again_is_not_in_its_gap() {
    let (file, ..) = one();
    let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
    let mut again = reading.get(id(4)).unwrap().clone();
    let entries = again.as_dict_mut().unwrap();
    entries.set("Reason", Object::text("another"));
    let file = updated(&file, &[(4, again.into())], &[], trailer());
    let [shape] = shapes(&file)[..] else { panic!() };
    assert_eq!(shape, made(wrong(GapFault::Contents), End::Revision(0)));
    assert_eq!(shape.covers(), None);
}

/// An empty second pair makes no gap of what it's past: the last byte named
/// is before `/Contents` then, at a mark in the dictionary itself here, which
/// a reader might take for a revision's end.
#[test]
fn a_value_after_the_last_byte_named_is_not_covered() {
    let bytes = b"<< /ByteRange [0 42 48 0] /Contents %%EOF\n<3000> >>";
    let sig = Parser::at(bytes, 0).value(&mut ()).unwrap();
    let at = sig.as_dict().unwrap().get("Contents").unwrap().at();
    assert_eq!(at.unwrap().range(), 42..48);
    let store = Store::new([(1, field("a", dict! { "V" => reference(2) })), (2, sig)]);
    let catalog = catalog(&[1], 3);
    let (signatures, _) = read(&store, &catalog, Rules::Iso);
    let layout = Layout {
        header: 0,
        revisions: &[Some(RevisionEnd { eof: 41, line: 42 })],
    };
    let shape = shape(&signatures.signed()[0], bytes, &layout);
    assert_eq!(shape, made(wrong(GapFault::Pairs), End::Revision(0)));
    assert_eq!(shape.covers(), None);
}

/// An end-of-file mark that ends no revision the reader found is its own
/// answer, and covers nothing.
#[test]
fn an_end_at_a_mark_of_no_revision_is_told_apart() {
    let stray = made(Gap::Exact, End::StrayEnd);
    assert_eq!(stray.covers(), None);
    for line in ["\n", "\r", "\r\n"] {
        for short in 0..=line.len() {
            // A second mark after the revision's own.
            let (first, s, e) = one();
            let file = [&first[..], b"%%EOF", line.as_bytes()].concat();
            let end = (file.len() - short) as i64;
            let file = later(&ranged(&file, &[0, s, e, end - e]));
            assert_eq!(shapes(&file), [stray], "{line:?} {short}");

            // A revision whose end the reader doesn't find, or none found,
            // its index the reader's all the same.
            let file = later(&ending(line, short));
            each(&file, |signature, layout| {
                let mut ends = layout.revisions.to_vec();
                ends[0] = None;
                for revisions in [&ends[..], &[]] {
                    let layout = Layout {
                        revisions,
                        ..*layout
                    };
                    assert_eq!(shape(signature, &file, &layout), stray);
                }
                let ends = [&[None, None], layout.revisions].concat();
                let layout = Layout {
                    revisions: &ends,
                    ..*layout
                };
                let shape = shape(signature, &file, &layout);
                assert_eq!(shape.end, End::Revision(2));
                // Of two that end there, the later.
                let ends = layout.revisions.repeat(2);
                let layout = Layout {
                    revisions: &ends,
                    ..layout
                };
                let shape = self::shape(signature, &file, &layout);
                assert_eq!(shape.end, End::Revision(6));
            });
            // With no revision known, the file's end is still its own.
            let file = ending(line, short);
            each(&file, |signature, _| {
                let shape = shape(signature, &file, &Layout::default());
                assert_eq!(shape, made(Gap::Exact, End::File));
            });
        }
    }

    // A comment before the mark: the reader finds no end, and says none.
    let (first, s, e) = one();
    let cut = first.len() - 6;
    let file = [&first[..cut], b"% ours\n%%EOF\n"].concat();
    let end = file.len() as i64;
    let file = later(&ranged(&file, &[0, s, e, end - e]));
    each(&file, |_, layout| assert_eq!(layout.revisions[0], None));
    assert_eq!(shapes(&file), [stray]);

    // Marks that are cut or run on past a line end are none.
    for (tail, end) in [
        ("%%EO\n", End::Elsewhere),
        ("%%EOF ", End::Elsewhere),
        ("%%EOF\n\n", End::Elsewhere),
        ("%%EOF\n\r", End::Elsewhere),
        ("%EOF\r\n", End::Elsewhere),
        ("%%EOF", End::StrayEnd),
    ] {
        let bytes = [&first[..], tail.as_bytes()].concat();
        let end_at = bytes.len() as i64;
        let file = [&ranged(&bytes, &[0, s, e, end_at - e])[..], b"x"].concat();
        each(&file, |signature, layout| {
            assert_eq!(shape(signature, &file, layout).end, end, "{tail:?}");
        });
    }
}

/// The revisions are looked at within the budget, and a file that doesn't
/// give its bytes is an error, not an answer.
#[test]
fn a_shape_is_told_within_the_budget_or_not_at_all() {
    let (file, ..) = one();
    let file = later(&file);
    each(&file, |signature, _| {
        let revisions = vec![None; 1000];
        let layout = Layout {
            header: 0,
            revisions: &revisions,
        };
        let mut budget = Bounds::DEFAULT.with_work(1001).budget();
        let first = signature.shape(&file[..], &layout, &mut budget);
        assert_eq!(first.unwrap().end, End::StrayEnd);
        assert_eq!(budget.work_used(), 1001);
        let again = signature.shape(&file[..], &layout, &mut budget);
        assert!(matches!(again, Err(Error::Budget(_))));

        let said = FileError::new("the disk failed");
        for (gives, said) in [
            (Err(said.clone()), said),
            (
                Ok(3),
                FileError::new("the file gave 3 bytes of the 9 asked for"),
            ),
            (
                Ok(10),
                FileError::new("the file gave 10 bytes of the 9 asked for"),
            ),
        ] {
            let failing = Failing {
                len: file.len() as u64,
                gives,
            };
            let shape = signature.shape(&failing, &layout, &mut Budget::default());
            assert_eq!(shape, Err(Error::File(said)));
        }
    });
}

/// A file that gives no bytes, or another number of them than asked.
struct Failing {
    len: u64,
    gives: Result<usize, FileError>,
}

impl SignedFile for Failing {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, _: Range<u64>) -> Result<Cow<'_, [u8]>, FileError> {
        self.gives.clone().map(|len| Cow::Owned(vec![b'x'; len]))
    }
}
