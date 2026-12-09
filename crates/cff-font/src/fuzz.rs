//! What the fuzz bodies check, which the unit tests check too: a budget's
//! promises under any series of charges and releases, and the format's fixed
//! tables' answers for any number. It's compiled only for tests and under
//! cargo-fuzz's `--cfg fuzzing`.

use crate::dict::{Operands, Operator};
use crate::{Budget, Exhausted, Limits, PredefinedCharset, PredefinedEncoding, Sid};

/// A budget's promises under any series of charges and releases: none panics,
/// what's used never passes its limit, a charge within the limit is taken
/// whole, and a refused one changes nothing.
///
/// The first three bytes are the limits, small so that charges reach them:
/// the work, the working memory and the output. Each two bytes after them are
/// a step, what it does and how much: a charge of work or of working memory, a
/// release of working memory, or a charge of either within `u8::MAX` of the
/// largest a `u64` or a `usize` holds.
pub fn limits(data: &[u8]) {
    spend(data);
}

/// Which outcomes a run of [`limits`] met: a charge of work taken, one
/// refused, a charge of working memory taken, one refused.
type Met = [bool; 4];

/// [`limits`]' body, saying which outcomes it met, so that its test can hold
/// the seeded inputs to reaching each.
fn spend(data: &[u8]) -> Met {
    let (head, steps) = data.split_at(data.len().min(3));
    let limit = |i: usize| head.get(i).copied().unwrap_or(0);
    let limits = Limits::DEFAULT
        .with_work(u64::from(limit(0)))
        .with_working(usize::from(limit(1)))
        .with_output(usize::from(limit(2)));
    let mut budget = Budget::new(limits);
    let mut met = [false; 4];
    let (steps, _) = steps.as_chunks::<2>();
    for &[kind, amount] in steps {
        let before = budget.clone();
        match kind % 5 {
            0 => {
                let taken = work(&mut budget, &before, u64::from(amount));
                met[usize::from(!taken)] = true;
            }
            1 => {
                let taken = working(&mut budget, &before, usize::from(amount));
                met[2 + usize::from(!taken)] = true;
            }
            2 => {
                budget.release_working(usize::from(amount));
                assert_eq!(
                    budget.working_used(),
                    before.working_used().saturating_sub(usize::from(amount))
                );
                assert_eq!(budget.work_used(), before.work_used());
            }
            3 => {
                let taken = work(&mut budget, &before, u64::MAX - u64::from(amount));
                met[usize::from(!taken)] = true;
            }
            _ => {
                let taken = working(&mut budget, &before, usize::MAX - usize::from(amount));
                met[2 + usize::from(!taken)] = true;
            }
        }
        assert_eq!(budget.limits(), limits);
        assert!(budget.work_used() <= limits.work);
        assert!(budget.working_used() <= limits.working);
        assert_eq!(budget.work_remaining(), limits.work - budget.work_used());
        assert_eq!(
            budget.working_remaining(),
            limits.working - budget.working_used()
        );
    }
    met
}

/// Charges `units` of work, holds the budget to what it promises of it, and
/// says whether the charge was taken.
fn work(budget: &mut Budget, before: &Budget, units: u64) -> bool {
    let fits = before
        .work_used()
        .checked_add(units)
        .is_some_and(|next| next <= before.limits().work);
    match budget.charge_work(units) {
        Ok(()) => {
            assert!(fits, "a charge past the limit was taken");
            assert_eq!(budget.work_used(), before.work_used() + units);
            assert_eq!(budget.working_used(), before.working_used());
            true
        }
        Err(refused) => {
            assert!(!fits, "a charge within the limit was refused");
            assert_eq!(
                refused,
                Exhausted::Work {
                    used: before.work_used(),
                    requested: units,
                    limit: before.limits().work,
                }
            );
            assert_eq!(*budget, *before, "a refused charge changed the budget");
            false
        }
    }
}

/// Charges `bytes` of working memory, holds the budget to what it promises of
/// it, and says whether the charge was taken.
fn working(budget: &mut Budget, before: &Budget, bytes: usize) -> bool {
    let fits = before
        .working_used()
        .checked_add(bytes)
        .is_some_and(|next| next <= before.limits().working);
    match budget.charge_working(bytes) {
        Ok(()) => {
            assert!(fits, "a charge past the limit was taken");
            assert_eq!(budget.working_used(), before.working_used() + bytes);
            assert_eq!(budget.work_used(), before.work_used());
            true
        }
        Err(refused) => {
            assert!(!fits, "a charge within the limit was refused");
            assert_eq!(
                refused,
                Exhausted::Working {
                    used: before.working_used(),
                    requested: bytes,
                    limit: before.limits().working,
                }
            );
            assert_eq!(*budget, *before, "a refused charge changed the budget");
            false
        }
    }
}

/// The format's fixed tables answer for any number, and their answers agree:
/// a SID names a standard string or a string of the font's own, never both
/// and never neither, and the String INDEX's index of one is the SID less the
/// standard strings; a predefined charset's glyph and SID lead to each other,
/// both ways; a predefined encoding gives a code a standard string's SID,
/// one the charset of its name names; an ID names its charset or encoding,
/// and no other number names one; and a DICT operator's code leads back to
/// it, every one-byte code from 0 to 21 but the escape is one, and an
/// operator's default is one its operands' kind allows.
///
/// Each two bytes are a number, big-endian, taken as a SID, a GID, an ID and
/// an operator's code, and each of its bytes as a code of an encoding; an odd
/// last byte is left.
pub fn tables(data: &[u8]) {
    let (numbers, _) = data.as_chunks::<2>();
    for &number in numbers {
        let n = u16::from_be_bytes(number);
        sid(n);
        charsets(n);
        operator(n);
        for code in number {
            encodings(code);
        }
    }
}

/// What [`tables`] holds of SID `n`.
fn sid(n: u16) {
    let sid = Sid::new(n);
    assert_eq!(sid.get(), n);
    assert_eq!(Sid::from(n), sid);
    assert_eq!(u16::from(sid), n);
    match (sid.standard(), sid.string_index()) {
        (Some(string), None) => {
            assert!(
                n < Sid::STANDARD_STRINGS,
                "SID {n} is past the standard strings"
            );
            assert!(!string.is_empty(), "SID {n}'s standard string is empty");
        }
        (None, Some(index)) => {
            assert!(n >= Sid::STANDARD_STRINGS, "SID {n} is a standard string's");
            assert_eq!(index.checked_add(Sid::STANDARD_STRINGS), Some(n));
        }
        both => panic!("SID {n} is {both:?}"),
    }
}

/// What [`tables`] holds of the predefined charsets for number `n`, a GID, a
/// SID and an ID.
fn charsets(n: u16) {
    for charset in [
        PredefinedCharset::IsoAdobe,
        PredefinedCharset::Expert,
        PredefinedCharset::ExpertSubset,
    ] {
        match charset.sid(n) {
            Some(sid) => {
                assert!(n < charset.glyph_count(), "{charset:?} GID {n}");
                assert!(sid.standard().is_some(), "{charset:?} GID {n}");
                assert_eq!(charset.gid(sid), Some(n), "{charset:?} GID {n}");
            }
            None => assert!(n >= charset.glyph_count(), "{charset:?} GID {n}"),
        }
        if let Some(gid) = charset.gid(Sid::new(n)) {
            assert_eq!(charset.sid(gid), Some(Sid::new(n)), "{charset:?} SID {n}");
        }
        assert_eq!(charset.sid(0), Some(Sid::NOTDEF));
        assert_eq!(charset.gid(Sid::NOTDEF), Some(0));
    }
    match PredefinedCharset::from_id(usize::from(n)) {
        Some(charset) => assert_eq!(u16::from(charset.id()), n),
        None => assert!(n > 2, "charset ID {n}"),
    }
    match PredefinedEncoding::from_id(usize::from(n)) {
        Some(encoding) => assert_eq!(u16::from(encoding.id()), n),
        None => assert!(n > 1, "encoding ID {n}"),
    }
}

/// What [`tables`] holds of DICT operator code `n`.
fn operator(n: u16) {
    let [first, second] = n.to_be_bytes();
    let one_byte = first == 0 && second <= 21 && second != 12;
    let Some(operator) = Operator::from_code(n) else {
        assert!(!one_byte, "one-byte code {second} is no operator's");
        return;
    };
    assert_eq!(operator.code(), n, "{operator:?}");
    assert!(one_byte || first == 12, "{operator:?}'s code {n:#06x}");
    let name = operator.name();
    assert!(
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic()),
        "{operator:?}'s name {name:?}"
    );
    if let Some(default) = operator.default_operands() {
        match operator.operands() {
            Operands::Number | Operands::Boolean => assert_eq!(default.len(), 1, "{operator:?}"),
            Operands::Array => assert!(!default.is_empty(), "{operator:?}"),
            kind => panic!("{operator:?}, of kind {kind:?}, has a default"),
        }
    }
}

/// What [`tables`] holds of the predefined encodings for `code`.
fn encodings(code: u8) {
    for (encoding, charset) in [
        (PredefinedEncoding::Standard, PredefinedCharset::IsoAdobe),
        (PredefinedEncoding::Expert, PredefinedCharset::Expert),
    ] {
        let sid = encoding.sid(code);
        assert!(sid.standard().is_some(), "{encoding:?} code {code}");
        assert!(charset.gid(sid).is_some(), "{encoding:?} code {code}");
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    /// A plain generator: what's fuzzed only has to vary, and a seed gives the
    /// same inputs each run.
    fn xorshift(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    #[test]
    fn the_limits_body_keeps_its_promises_on_seeded_inputs() {
        assert_eq!(spend(&[]), [false; 4]);
        limits(&[0, 0, 0]);
        let mut state = 0x0cff_f0e7_5eed_0001_u64;
        let mut met = [false; 4];
        for _ in 0..4096 {
            let len = (xorshift(&mut state) % 64) as usize;
            let data: Vec<u8> = (0..len).map(|_| xorshift(&mut state) as u8).collect();
            for (all, one) in met.iter_mut().zip(spend(&data)) {
                *all |= one;
            }
        }
        assert_eq!(
            met, [true; 4],
            "the seeded inputs take and refuse charges of both kinds"
        );
    }

    #[test]
    fn the_tables_body_keeps_its_promises_on_seeded_inputs_and_every_number() {
        tables(&[]);
        tables(&[0xff]);
        let mut state = 0x0cff_7ab1_e5ee_d002_u64;
        for _ in 0..4096 {
            let len = (xorshift(&mut state) % 64) as usize;
            let data: Vec<u8> = (0..len).map(|_| xorshift(&mut state) as u8).collect();
            tables(&data);
        }
        let every: Vec<u8> = (0..=u16::MAX).flat_map(u16::to_be_bytes).collect();
        tables(&every);
    }

    #[test]
    fn the_largest_charges_are_refused_by_the_body_too() {
        // A step of kind 3 and one of kind 4, amount 0: `u64::MAX` and
        // `usize::MAX` against limits of 255.
        assert_eq!(
            spend(&[255, 255, 255, 3, 0, 4, 0]),
            [false, true, false, true]
        );
        // Kinds 0 and 1 at the limits exactly, then one past each.
        assert_eq!(
            spend(&[7, 9, 0, 0, 7, 1, 9, 0, 1, 1, 1]),
            [true, true, true, true]
        );
    }
}
