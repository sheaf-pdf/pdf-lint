//! What the fuzz bodies check, which the unit tests check too: a budget's
//! promises under any series of charges and releases, the format's fixed
//! tables' answers for any number, and a font set's reading of any bytes. It's
//! compiled only for tests and under cargo-fuzz's `--cfg fuzzing`.

use alloc::vec;
use alloc::vec::Vec;

use crate::dict::{Operands, Operator};
use crate::fixture::{self, Font, Set};
use crate::{
    Budget, Error, Exhausted, Fault, FontSet, Index, Limits, Place, PredefinedCharset,
    PredefinedEncoding, Sid,
};

/// A font set's reading of any bytes keeps its promises: it doesn't panic; it
/// reads the same set, or fails the same way, with the same work, whatever its
/// sink (`()`, an `Option` or a `Vec`), and the `Vec` holds no more faults than
/// the units of work charged; it holds no working memory; a budget of the work
/// it took reads the same, and one unit less is refused for the work, as is a
/// budget taken from the input's first two bytes exactly where the reading
/// took more; and every lookup of the set it reads is inside the data and
/// inside its INDEX: each object where the one before it ends, the last where
/// its INDEX does, and each INDEX where the one before it ends.
pub fn container(data: &[u8]) {
    let (quiet, budget) = read(data, Limits::DEFAULT, ());
    let mut first: Option<(Place, Fault)> = None;
    let (one, first_budget) = read(data, Limits::DEFAULT, &mut first);
    let mut every: Vec<(Place, Fault)> = Vec::new();
    let (all, every_budget) = read(data, Limits::DEFAULT, &mut every);
    same(&quiet, &one);
    same(&quiet, &all);
    assert_eq!(first_budget, budget, "the work moved with the sink");
    assert_eq!(every_budget, budget, "the work moved with the sink");
    assert_eq!(first, every.first().copied());
    let used = budget.work_used();
    assert!(used >= 1, "the header is a unit of work");
    assert!(
        every.len() as u64 <= used,
        "{} faults on {used} units of work",
        every.len()
    );
    assert_eq!(budget.working_used(), 0, "a set holds no memory");
    for (place, _) in &every {
        assert!(place.offset <= data.len(), "{place:?}");
    }
    if let Ok(set) = &quiet {
        views(set, data);
    }

    // A budget of the work the reading took reads the same, with no working
    // memory at all; one unit less is refused.
    let exact = Limits::DEFAULT.with_work(used).with_working(0);
    let (at_limit, exact) = read(data, exact, ());
    same(&at_limit, &quiet);
    assert_eq!(exact.work_used(), used);
    let (short, _) = read(data, Limits::DEFAULT.with_work(used - 1), ());
    assert!(
        matches!(short, Err(Error::Exhausted(Exhausted::Work { .. }))),
        "{short:?}"
    );

    // A small budget from the input's first two bytes: refused exactly where
    // the reading took more work, the same reading where it didn't.
    let small = u64::from(u16::from_be_bytes([
        data.first().copied().unwrap_or(0),
        data.get(1).copied().unwrap_or(0),
    ]));
    let (small_read, small_budget) = read(data, Limits::DEFAULT.with_work(small), ());
    match small_read {
        Err(Error::Exhausted(Exhausted::Work { .. })) => assert!(used > small),
        other => {
            assert!(used <= small);
            same(&other, &quiet);
            assert_eq!(small_budget.work_used(), used);
        }
    }
}

/// Reads `data`'s set under `limits` with `faults`, giving the budget back.
fn read<S: crate::Sink<Fault>>(
    data: &[u8],
    limits: Limits,
    faults: S,
) -> (Result<FontSet<'_>, Error>, Budget) {
    let mut budget = Budget::new(limits);
    let set = FontSet::read(data, &mut budget, faults);
    (set, budget)
}

/// Asserts two readings of one data are the same: the same error, or sets of
/// the same header and INDEXes.
fn same(a: &Result<FontSet<'_>, Error>, b: &Result<FontSet<'_>, Error>) {
    match (a, b) {
        (Ok(a), Ok(b)) => {
            assert!(core::ptr::eq(a.data(), b.data()));
            assert_eq!(a.header(), b.header());
            for (a, b) in indexes(a).into_iter().zip(indexes(b)) {
                assert_eq!(
                    (a.start(), a.end(), a.len(), a.offset_size()),
                    (b.start(), b.end(), b.len(), b.offset_size())
                );
            }
        }
        (Err(a), Err(b)) => assert_eq!(a, b),
        (a, b) => panic!("{a:?} and {b:?}"),
    }
}

/// The set's four INDEXes, in the data's order.
fn indexes<'a, 'b>(set: &'b FontSet<'a>) -> [&'b Index<'a>; 4] {
    [
        set.names(),
        set.top_dicts(),
        set.strings(),
        set.global_subrs(),
    ]
}

/// What [`container`] holds of a set it read: every lookup inside the data
/// and its INDEX, each INDEX after the one before it, and the names and
/// strings the INDEXes'.
fn views(set: &FontSet<'_>, data: &[u8]) {
    assert!(core::ptr::eq(set.data(), data));
    let header = set.header();
    assert_eq!(
        [
            header.major,
            header.minor,
            header.header_size,
            header.offset_size
        ],
        data[..4]
    );
    assert_eq!(header.major, 1);
    let mut at = usize::from(header.header_size);
    assert!(at >= 4);
    for index in indexes(set) {
        assert_eq!(index.start(), at, "{index:?}");
        assert!(index.end() <= data.len(), "{index:?}");
        let mut object = match index.is_empty() {
            true => {
                assert_eq!(index.offset_size(), 0);
                index.start() + 2
            }
            false => {
                assert!((1..=4).contains(&index.offset_size()), "{index:?}");
                index.start() + 3 + (index.len() + 1) * usize::from(index.offset_size())
            }
        };
        assert_eq!(index.iter().len(), index.len());
        for (i, item) in index.iter().enumerate() {
            assert_eq!(index.offset(i), Some(object), "{index:?} object {i}");
            assert_eq!(index.get(i), Some(item));
            assert_eq!(&data[object..object + item.len()], item);
            object += item.len();
        }
        assert_eq!(object, index.end(), "{index:?}");
        assert_eq!(index.get(index.len()), None);
        assert_eq!(index.offset(index.len()), None);
        at = index.end();
    }

    let fonts = set.font_count();
    assert!(fonts >= 1);
    assert_eq!(fonts, set.names().len().min(set.top_dicts().len()));
    for font in 0..fonts {
        assert_eq!(set.name(font), set.names().get(font));
    }
    assert_eq!(set.name(fonts), None);

    let strings = set.strings().len();
    let last = Sid::STANDARD_STRINGS as usize + strings;
    let named = [0, 1, 390, 391, last.saturating_sub(1), last, 64_999, 65_535];
    let from_data = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&n| u16::from_be_bytes(n));
    for n in named
        .into_iter()
        .filter_map(|n| u16::try_from(n).ok())
        .chain(from_data.take(64))
    {
        let sid = Sid::new(n);
        let string = set.string(sid);
        match sid.string_index() {
            None => assert_eq!(string, sid.standard()),
            Some(i) => assert_eq!(string, set.strings().get(usize::from(i))),
        }
        assert_eq!(string.is_some(), usize::from(n) < last, "SID {n}");
    }
}

/// A fixture the fuzzing begins from: [`seeds`]' items.
pub struct Seed {
    /// What it is, a file name's stem.
    pub name: &'static str,
    /// Its bytes.
    pub data: Vec<u8>,
    /// Whether it departs from the format nowhere, so that a reader gives no
    /// fault and no error, and another reader of the format reads it whole.
    pub clean: bool,
}

/// Every fixture the tests read, by name: fonts that depart from the format
/// nowhere, and data with one departure each, for each fault and each error
/// the reader gives.
pub fn seeds() -> Vec<Seed> {
    let mut out = Vec::new();
    let mut seed = |name, data, clean| out.push(Seed { name, data, clean });
    let font = || Font::default();
    let with_set = |set: Set| Font { set, ..font() }.build().data;
    let default_set = || font().set;

    // Clean: the whole font, as Appendix D lays one out, in each offset size;
    // with a longer header, global subrs, two fonts, and a deleted one.
    seed("font", font().build().data, true);
    for (name, off_size) in [
        ("font-offsets-2", 2),
        ("font-offsets-3", 3),
        ("font-offsets-4", 4),
    ] {
        let set = Set {
            off_size: Some(off_size),
            ..default_set()
        };
        seed(name, with_set(set), true);
    }
    let set = Set {
        header_size: 7,
        ..default_set()
    };
    seed("header-size-7", with_set(set), true);
    let set = Set {
        global_subrs: vec![vec![11], vec![139, 139, 11]],
        ..default_set()
    };
    seed("global-subrs", with_set(set), true);
    let names = |names: &[&[u8]]| Font {
        names: names.iter().map(|name| name.to_vec()).collect(),
        ..font()
    };
    seed(
        "two-fonts",
        names(&[b"Fixture-Bold", b"Fixture-Regular"]).build().data,
        true,
    );
    let deleted: [&[u8]; 3] = [b"Fixture-Bold", b"\0ixture-Light", b"Fixture-Regular"];
    seed("deleted-font", names(&deleted).build().data, true);

    // A fault each.
    for (name, offset_size) in [("header-offset-size-0", 0), ("header-offset-size-5", 5)] {
        let set = Set {
            offset_size: Some(offset_size),
            ..default_set()
        };
        seed(name, with_set(set), false);
    }
    seed(
        "names-unsorted",
        names(&[b"Fixture-Regular", b"Fixture-Bold"]).build().data,
        false,
    );
    let counts = Set {
        names: vec![b"A".to_vec(), b"B".to_vec()],
        top_dicts: vec![Vec::new()],
        ..Set::default()
    };
    seed("font-count", counts.build().data, false);

    // An error each.
    let set = Set {
        major: 2,
        ..default_set()
    };
    seed("version-2", with_set(set), false);
    let whole = font().build();
    seed("header-cut", whole.data[..3].to_vec(), false);
    let mut data = whole.data.clone();
    data[fixture::HEADER_SIZE] = 3;
    seed("header-size-3", data, false);
    let mut data = whole.data.clone();
    data[whole.set.names.offset_size] = 5;
    seed("name-offset-size-5", data, false);
    let mut data = whole.data.clone();
    fixture::set_offset(&mut data, &whole.set.top_dicts, 0, 0);
    seed("first-offset-0", data, false);
    let mut data = whole.data.clone();
    fixture::set_offset(&mut data, &whole.set.strings, 2, 2);
    seed("offsets-decreasing", data, false);
    let subrs = Set {
        names: vec![b"A".to_vec()],
        top_dicts: vec![Vec::new()],
        global_subrs: vec![vec![11], vec![139, 11]],
        ..Set::default()
    };
    // The data one byte short of the Global Subr INDEX's end: its last
    // object cut.
    let built = subrs.build();
    let data = built.data[..built.global_subrs.end - 1].to_vec();
    seed("object-cut", data, false);
    let no_name = Set {
        top_dicts: vec![Vec::new()],
        ..Set::default()
    };
    seed("no-name", no_name.build().data, false);
    let no_top_dict = Set {
        names: vec![b"A".to_vec()],
        ..Set::default()
    };
    seed("no-top-dict", no_top_dict.build().data, false);
    out
}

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

    /// 4,096 seeded inputs, half of them behind a header of version 1, so that
    /// they reach the INDEXes.
    #[test]
    fn the_container_body_keeps_its_promises_on_seeded_inputs() {
        container(&[]);
        let mut state = 0x0cff_5e75_eed0_0003_u64;
        for _ in 0..4096 {
            let len = (xorshift(&mut state) % 96) as usize;
            let mut data: Vec<u8> = (0..len).map(|_| xorshift(&mut state) as u8).collect();
            if xorshift(&mut state).is_multiple_of(2) && len >= 6 {
                let small = xorshift(&mut state);
                data[..6].copy_from_slice(&[1, 0, 4, 1, 0, (small % 4) as u8]);
            }
            container(&data);
        }
    }

    /// Every seed, and each byte of three small ones made 0, 255 and one more
    /// in turn.
    #[test]
    fn the_container_body_keeps_its_promises_on_every_seed_and_each_byte_changed() {
        let seeds = seeds();
        for seed in &seeds {
            container(&seed.data);
        }
        for name in ["font", "two-fonts", "font-offsets-2"] {
            let seed = seeds.iter().find(|seed| seed.name == name).unwrap();
            for i in 0..seed.data.len() {
                for byte in [0, 0xFF, seed.data[i].wrapping_add(1)] {
                    let mut data = seed.data.clone();
                    data[i] = byte;
                    container(&data);
                }
            }
        }
    }

    /// A clean seed reads with no fault and no error; every other draws one
    /// or the other; and the seeds' names are distinct.
    #[test]
    fn a_clean_seed_reads_whole_and_every_other_departs() {
        let seeds = seeds();
        for seed in &seeds {
            let mut faults: Vec<(Place, Fault)> = Vec::new();
            let read = FontSet::read(&seed.data, &mut Budget::default(), &mut faults);
            let departs = read.is_err() || !faults.is_empty();
            assert_eq!(departs, !seed.clean, "{}: {read:?} {faults:?}", seed.name);
        }
        let mut names: Vec<&str> = seeds.iter().map(|seed| seed.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), seeds.len());
        assert!(seeds.iter().any(|seed| seed.name == "font" && seed.clean));
    }

    /// `CFF_FONT_FUZZ_SEEDS` names a folder: writes each seed there as
    /// `<name>.cff`, a clean one as `clean-<name>.cff`, for the fuzzer to begin
    /// from and another reader to judge.
    #[test]
    #[ignore = "needs CFF_FONT_FUZZ_SEEDS, a folder to write the seeds to"]
    fn the_seeds_are_written() {
        let dir =
            std::env::var_os("CFF_FONT_FUZZ_SEEDS").expect("CFF_FONT_FUZZ_SEEDS names a folder");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for seed in seeds() {
            let name = match seed.clean {
                true => std::format!("clean-{}.cff", seed.name),
                false => std::format!("{}.cff", seed.name),
            };
            std::fs::write(dir.join(name), &seed.data).unwrap();
        }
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
