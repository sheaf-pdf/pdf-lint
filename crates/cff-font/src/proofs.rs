//! Proofs by Kani's model checker (`cargo kani -p cff-font`) of the crate's
//! own arithmetic, over every value its types hold, where a test can try
//! only some: a DICT integer written in each of Technical Note #5176's
//! Table 3 forms and read back; a [`Budget`]'s charges and releases; an
//! INDEX's offsets (§5); and a Subr INDEX's bias (§16) and the subset's
//! renumbering by it. Kani also proves each harness free of panics and of
//! arithmetic overflow, the crate's code included.

use crate::dict::{Number, Token, token};
use crate::fault::Structure;
use crate::font::bias;
use crate::index::Index;
use crate::limits::{Budget, Exhausted, Limits};
use crate::subset::{reorder, size};
use crate::write::{self, Out};

/// A writer's output in an array, as long as Table 3's longest form, so
/// that a proof needs no heap.
#[derive(Default)]
struct Written {
    /// The bytes written, the first `len` of them.
    bytes: [u8; 5],
    /// How many.
    len: usize,
}

impl Out for Written {
    fn put(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.bytes[self.len] = byte;
            self.len += 1;
        }
    }
}

/// Every `i32` written as a DICT integer in a form of each width, 1, 2, 3
/// and 5 bytes, is written in that form where it holds the value and in
/// Table 3's five-byte form where it doesn't, and reads back as that
/// integer, the reader ending where the writer did. The width the writer
/// picks at the least holds every value, and a Type 2 charstring's integer
/// is written by the same forms (#5177's Table 1).
#[kani::proof]
#[kani::unwind(7)]
fn every_dict_integer_reads_back_in_each_form() {
    let value: i32 = kani::any();
    let width: u8 = kani::any();
    kani::assume(matches!(width, 1 | 2 | 3 | 5));
    assert!(write::holds(write::int_width(value), value));
    let mut out = Written::default();
    write::int_at(&mut out, value, width);
    let expected = if write::holds(width, value) { width } else { 5 };
    assert!(out.len == usize::from(expected));
    match token(&out.bytes[..out.len], 0) {
        Some((Token::Operand(Number::Integer(read), false), end)) => {
            assert!(read == value);
            assert!(end == out.len);
        }
        _ => panic!("a written integer reads back as another token"),
    }
}

/// A [`Budget`] under any limits, charged and given back any amounts in
/// any order, three times: a charge it grants adds exactly what was asked,
/// one it refuses changes nothing and says so with what was held and
/// asked; a release gives back no more than is held; what's used never
/// passes its limit, and what remains is the limit less what's used.
#[kani::proof]
#[kani::unwind(4)]
fn a_budget_holds_to_its_limits() {
    let limits = Limits::DEFAULT
        .with_working(kani::any())
        .with_work(kani::any());
    let mut budget = Budget::new(limits);
    for _ in 0..3 {
        let (working, work) = (budget.working_used(), budget.work_used());
        match kani::any::<u8>() % 3 {
            0 => {
                let bytes: usize = kani::any();
                let fits = working
                    .checked_add(bytes)
                    .is_some_and(|n| n <= limits.working);
                match budget.charge_working(bytes) {
                    Ok(()) => assert!(fits && budget.working_used() == working + bytes),
                    Err(Exhausted::Working {
                        used,
                        requested,
                        limit,
                    }) => {
                        assert!(!fits && budget.working_used() == working);
                        assert!((used, requested, limit) == (working, bytes, limits.working));
                    }
                    Err(_) => panic!("a charge of memory refused as another"),
                }
            }
            1 => {
                let bytes: usize = kani::any();
                budget.release_working(bytes);
                assert!(budget.working_used() == working.saturating_sub(bytes));
            }
            _ => {
                let units: u64 = kani::any();
                let fits = work.checked_add(units).is_some_and(|n| n <= limits.work);
                match budget.charge_work(units) {
                    Ok(()) => assert!(fits && budget.work_used() == work + units),
                    Err(Exhausted::Work {
                        used,
                        requested,
                        limit,
                    }) => {
                        assert!(!fits && budget.work_used() == work);
                        assert!((used, requested, limit) == (work, units, limits.work));
                    }
                    Err(_) => panic!("a charge of work refused as another"),
                }
            }
        }
        assert!(budget.working_used() <= limits.working);
        assert!(budget.working_remaining() == limits.working - budget.working_used());
        assert!(budget.work_used() <= limits.work);
        assert!(budget.work_remaining() == limits.work - budget.work_used());
    }
}

/// The longest data the INDEX proof reads: long enough for an INDEX of
/// each offSize, and of up to eight objects, short enough to check in a few
/// minutes (16 bytes take more than twice as long).
const INDEX_DATA: usize = 12;

/// An INDEX read at any place in any data of up to [`INDEX_DATA`] bytes,
/// its count any of 65,536 and its offSize any byte: its count, offSize and
/// offsets reach no arithmetic that overflows, whatever they are; where it
/// reads, it ends within the data, and each of its objects is within it,
/// the same by each lookup. Over any other bytes of the same length, which
/// nothing held to the format, a lookup still gives nothing outside them.
#[kani::proof]
#[kani::unwind(14)]
fn an_index_reads_within_its_data() {
    let data: [u8; INDEX_DATA] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= INDEX_DATA);
    let data = &data[..len];
    let at: usize = kani::any();
    let mut budget = Budget::default();
    let Ok(index) = Index::read(data, at, Structure::CharStringsIndex, &mut budget) else {
        return;
    };
    assert!(index.start() == at && index.end() <= data.len());
    let i: usize = kani::any();
    kani::assume(i < index.len());
    let (bytes, begins) = index.object(i).unwrap();
    assert!(index.get(i) == Some(bytes) && index.offset(i) == Some(begins));
    assert!(begins + bytes.len() <= index.end());
    let other: [u8; INDEX_DATA] = kani::any();
    let other = &other[..len];
    let over = index.place().over(other);
    if let Some((bytes, begins)) = over.object(i) {
        assert!(begins + bytes.len() <= other.len());
        assert!(over.get(i) == Some(bytes));
    }
}

/// A Subr INDEX of any count up to 65,536 takes §16's bias for its count,
/// and every subroutine of it is called by a number that's an `i16`, which
/// a charstring writes as an integer (#5177 §3.2), and that the bias brings
/// back to it. The subset's renumbering by the bias places each of the
/// count's ordered subroutines at a place of its own below the count, the
/// most called at the shortest numbers: the first 215 at one byte's, the
/// next 2,048 at two bytes', the rest at three.
#[kani::proof]
fn every_subroutine_is_numbered_within_its_bias() {
    let count: usize = kani::any();
    kani::assume(count <= 65_536);
    let bias = bias(count);
    let expected = match count {
        0..1_240 => 107,
        1_240..33_900 => 1_131,
        _ => 32_768,
    };
    assert!(bias == expected);
    let i: usize = kani::any();
    kani::assume(i < count);
    let number = i as i64 - i64::from(bias);
    assert!(i16::try_from(number).is_ok());
    assert!(usize::try_from(number + i64::from(bias)) == Ok(i));
    let ordered: usize = kani::any();
    kani::assume(ordered < count);
    let place = reorder(ordered, bias);
    assert!(place < count);
    let other: usize = kani::any();
    kani::assume(other < count && other != ordered);
    assert!(reorder(other, bias) != place);
    let bytes = size(place as i32 - i32::from(bias));
    let shortest = match ordered {
        0..215 => 1,
        215..2_263 => 2,
        _ => 3,
    };
    assert!(bytes == shortest);
}
