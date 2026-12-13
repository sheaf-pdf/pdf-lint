//! What the fuzz target checks, which unit tests check too: the promises the
//! count, a resources dictionary's names, a typed space and a catalog's
//! output intent make, on any input.
//! It's compiled only for tests and under cargo-fuzz's `--cfg fuzzing`.

use std::cell::Cell;
use std::collections::BTreeMap;

use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::parse::Parser;
use pdf_objects::{
    Dict, Object, ObjectId, Resolve, Rules, Streams, Unreadable, Why, WithStreams, resolve_fn,
};

use crate::count::{counted, counted_under};
use crate::limits::Caps;
use crate::{
    EvalOptions, Family, Fault, FaultKind, Function, OutputIntent, PreparedSpace, Space, Spaces,
    components, output_intent,
};

/// How many values of an input are read as objects.
const OBJECTS: usize = 4096;

/// How many of them are each counted, and each read as resources, as a run of
/// the target shouldn't take the square of its input.
const VALUES: usize = 32;

/// How many failed starts an input may have, each a byte on from the last.
const STARTS: usize = 512;

/// How many numbers of a file are read, from 1 on, whatever its `/Size` says.
const NUMBERS: u32 = 256;

/// The work each reading here is given: far more than any space written
/// honestly looks up, and little enough that one whose lookups grow as an
/// exponent stops soon.
const WORK: u64 = 4096;

/// A fresh budget of [`WORK`].
fn budget() -> Budget {
    Bounds::DEFAULT.with_work(WORK).budget()
}

/// `data` as a series of values, the `n`th of them object `n`, read by
/// pdf-objects' parser, a dictionary with a `/Length` as a stream with no data,
/// as no value's a stream by itself; a value that doesn't read is passed a byte
/// at a time.
fn values(data: &[u8]) -> BTreeMap<ObjectId, Object> {
    let mut objects = BTreeMap::new();
    let (mut at, mut failed) = (0, 0);
    let mut next = 1;
    while at < data.len() && objects.len() < OBJECTS && failed < STARTS {
        let mut parser = Parser::at(data, at);
        match parser.value(&mut ()) {
            Ok(value) => {
                let stream = (value.as_dict())
                    .filter(|dict| dict.has(b"Length"))
                    .map(|dict| Object::stream(dict.clone()));
                objects.insert(ObjectId::new(next, 0), stream.unwrap_or(value));
                next += 1;
                at = parser.offset();
            }
            Err(_) => {
                failed += 1;
                at += 1;
            }
        }
    }
    objects
}

/// A resolver that counts what it's asked.
#[derive(Clone, Copy)]
struct Counting<'c, R> {
    objects: R,
    asked: &'c Cell<usize>,
}

impl<'o, R: Resolve<'o>> Resolve<'o> for Counting<'_, R> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        self.asked.set(self.asked.get() + 1);
        self.objects.resolve(id)
    }
}

/// A resolver that notes whether an object it gives is a reference: a chain of
/// references, which [`Space::read`] follows (ISO 32000-2, 7.3.10) and PDFium's
/// count doesn't.
#[derive(Clone, Copy)]
struct Chaining<'c, R> {
    objects: R,
    chained: &'c Cell<bool>,
}

impl<'o, R: Resolve<'o>> Resolve<'o> for Chaining<'_, R> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        let read = self.objects.resolve(id);
        if let Ok(Some(object)) = &read
            && object.as_reference().is_some()
        {
            self.chained.set(true);
        }
        read
    }
}

/// A resolver that fails every lookup for `why`, and one that has nothing.
#[derive(Clone, Copy)]
struct Failing {
    why: Option<Why>,
}

impl<'o> Resolve<'o> for Failing {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        match self.why {
            Some(why) => Err(Unreadable::new(id, why, "made to fail")),
            None => Ok(None),
        }
    }
}

/// The constants with [`SPACE_DEPTH`](crate::SPACE_DEPTH) at `space_depth`.
fn depth(space_depth: usize) -> Caps {
    Caps {
        space_depth,
        ..Caps::DEFAULT
    }
}

/// A fresh budget of `units` of work.
fn work(units: u64) -> Budget {
    Bounds::DEFAULT.with_work(units).budget()
}

/// `value`, counted over `objects`, a closure over `data`'s values so nothing to
/// fail, and held to its promises: a count from 1 to the most it could be, within
/// every cap; none only for a reference to nothing; no looks past a cap; what
/// a cap met says nothing of, and what no cap met is the same under larger and
/// smaller caps; a failing resolver's reasons kept.
fn a_value<'o, R: Resolve<'o> + Copy>(objects: R, value: &'o Object, most: u32) {
    let asked = Cell::new(0);
    let counting = Counting {
        objects,
        asked: &asked,
    };
    let mut given = budget();
    let read = counted(counting, value, &mut given).expect("nothing fails");
    let (count, capped) = (read.count, read.capped);
    assert!(asked.get() <= WORK as usize);
    // A unit a lookup, and one for each subfunction written in place.
    assert!(
        given.work_used() >= asked.get() as u64,
        "{value:?}: a lookup unspent"
    );
    match count {
        Some(count) => assert!((1..=most.max(17)).contains(&count), "{count} of {value:?}"),
        None => {
            let id = value
                .as_reference()
                .expect("only a reference leads to nothing");
            assert_eq!(objects.resolve(id).ok().flatten(), None, "{value:?}");
        }
    }
    assert_eq!(components(objects, value, &mut budget()), Ok(count));
    if !capped {
        let larger = counted_under(objects, value, depth(256), &mut work(WORK * 4));
        assert_eq!(larger.map(|read| read.count), Ok(count), "{value:?}");
    }

    for (levels, visits) in [(0, 0), (1, 1), (2, 8), (3, 64)] {
        let asked = Cell::new(0);
        let counting = Counting {
            objects,
            asked: &asked,
        };
        let small = depth(levels);
        let read = counted_under(counting, value, small, &mut work(visits)).expect("nothing fails");
        let (under, met) = (read.count, read.capped);
        assert!(
            asked.get() as u64 <= visits,
            "{} of {visits} on {value:?}",
            asked.get()
        );
        if !met {
            assert_eq!(under, count, "{value:?} under {small:?} and {visits}");
        }
    }

    // What a resolver can't read: `Why::Damaged` as nothing there, as a
    // resolver with nothing has it; any other, the `Err`, if it's asked at all.
    let nothing = components(Failing { why: None }, value, &mut budget());
    let damaged = Failing {
        why: Some(Why::Damaged),
    };
    assert_eq!(
        components(damaged, value, &mut budget()),
        nothing,
        "{value:?}"
    );
    // Each other kind a resolver gives, `Why::Filter` for an object in an object
    // stream through a filter the reader doesn't take among them: `Why::Detached`
    // only a stream's data is.
    for why in [
        Why::Bounds,
        Why::Capped,
        Why::Locked,
        Why::Source,
        Why::Filter,
    ] {
        let failing = Failing { why: Some(why) };
        let asked = Cell::new(0);
        let counting = Counting {
            objects: failing,
            asked: &asked,
        };
        let read = components(counting, value, &mut budget());
        match (read, asked.get()) {
            (Err(error), 0) => panic!("an error with nothing asked: {error:?}"),
            (Err(error), _) => assert_eq!(error.why, why),
            (Ok(_), 0) => {}
            (Ok(_), _) => panic!("a failed read let by: {value:?}"),
        }
    }
}

/// A resolver over `objects` that fails, for `why`, each number `every` divides.
#[derive(Clone, Copy)]
struct FailingSome<R> {
    objects: R,
    every: u32,
    why: Why,
}

impl<'o, R: Resolve<'o>> Resolve<'o> for FailingSome<R> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        if id.number.is_multiple_of(self.every) {
            return Err(Unreadable::new(id, self.why, "made to fail"));
        }
        self.objects.resolve(id)
    }
}

/// Holds each of `faults` to its kind: one [`FaultKind::ALL`] lists, named
/// as the variant the fault's `Debug` begins with.
fn of_their_kinds(faults: &[(Place, Fault)]) {
    for (_, fault) in faults {
        let kind = fault.kind();
        assert!(FaultKind::ALL.contains(&kind), "{fault:?}: {kind:?}");
        let (said, variant) = (format!("{fault:?}"), format!("{kind:?}"));
        assert!(said.starts_with(&variant), "{said}: {variant}");
    }
}

/// A sink that wants nothing, and that's told nothing.
struct Unwanted;

impl Sink<Fault> for Unwanted {
    fn fault(&mut self, _: Place, fault: Fault) {
        panic!("told {fault:?}, wanting none");
    }

    fn wants(&self) -> bool {
        false
    }
}

/// `value` as a typed space, over `objects`, and held to its promises: the same
/// whatever the sink, and spending the same of its budget; what `()` looks up
/// within the work it's given and a sink's within twice that, its checks'
/// allowance apart; a space or none with a fault told; and, the one between the
/// two readings,
/// a space with no fault told, read through no chain of references, counts by
/// [`Space::components`] as [`components`] does, where no cap ended a branch of
/// that, but for a Pattern space over more than 16. And failing reads, of some
/// objects or all, alike under every sink.
fn a_space<'o, R: Resolve<'o> + Copy>(objects: R, value: &'o Object) {
    let asked = Cell::new(0);
    let counting = Counting {
        objects,
        asked: &asked,
    };
    let mut given = budget();
    let plain = Space::read(counting, value, &mut given, &mut ()).expect("nothing fails");
    assert!(asked.get() <= WORK as usize, "{value:?}");
    let spent = given.work_used();
    asked.set(0);
    let mut faults = Vec::new();
    let mut given = budget();
    let told = Space::read(counting, value, &mut given, &mut faults).expect("nothing fails");
    assert!(asked.get() <= 2 * WORK as usize, "{value:?}");
    assert_eq!(told, plain, "{value:?}");
    assert_eq!(given.work_used(), spent, "{value:?}: a check charged");
    of_their_kinds(&faults);
    let unwanted = Space::read(objects, value, &mut budget(), &mut Unwanted);
    assert_eq!(unwanted.as_ref(), Ok(&plain), "{value:?}");
    let by_dyn: &mut dyn Sink<Fault> = &mut ();
    assert_eq!(
        Space::read(objects, value, &mut budget(), by_dyn),
        Ok(plain.clone())
    );

    let chained = Cell::new(false);
    let chaining = Chaining {
        objects,
        chained: &chained,
    };
    // A sink that wants faults, so the checks look up what they read.
    let _ = Space::read(chaining, value, &mut budget(), &mut Vec::new());
    if faults.is_empty() && !chained.get() {
        let space = plain.as_ref().expect("no space without a fault");
        let read = counted(objects, value, &mut budget()).expect("nothing fails");
        let (count, capped) = (read.count, read.capped);
        let over = |under: &Space<'o>| under.components().is_some_and(|n| n > 16);
        if !capped && !matches!(space, Space::Pattern(Some(under)) if over(under)) {
            assert!(space.components().is_some(), "{value:?}");
            assert_eq!(space.components(), count, "the promise: {value:?}");
        }
    }
    if let Some(space) = &plain {
        let family = space.family();
        assert!(family.is_device() ^ family.is_cie() ^ family.is_special());
        match space {
            Space::Separation(_) => assert!(space.colorants().count() <= 1),
            Space::DeviceN(device_n) => {
                let named = device_n.names.iter().flatten().count();
                assert_eq!(space.colorants().count(), named);
                let most = device_n.components.map_or(0, |n| n as usize);
                assert!(device_n.names.len() <= most, "{value:?}");
            }
            _ => assert_eq!(space.colorants().count(), 0),
        }
    }

    for (levels, visits) in [(0, 0), (1, 1), (2, 8), (3, 64)] {
        let small = depth(levels);
        asked.set(0);
        let mut given = work(visits);
        let under =
            Space::read_under(counting, value, small, &mut given, &mut ()).expect("nothing fails");
        assert!(
            asked.get() as u64 <= visits,
            "{} of {visits} on {value:?}",
            asked.get()
        );
        let mut told = Vec::new();
        asked.set(0);
        let mut by_sink_given = work(visits);
        let by_sink = Space::read_under(counting, value, small, &mut by_sink_given, &mut told)
            .expect("nothing fails");
        assert!(
            asked.get() as u64 <= 2 * visits,
            "{} of 2 x {visits} on {value:?}",
            asked.get()
        );
        assert_eq!(by_sink, under, "{value:?} under {small:?} and {visits}");
        assert_eq!(
            by_sink_given, given,
            "{value:?} under {small:?} and {visits}"
        );
    }

    // Each kind a resolver gives, `Why::Filter` for an object in an object stream
    // through a filter the reader doesn't take among them: `Why::Detached` only a
    // stream's data is.
    for why in [
        Why::Damaged,
        Why::Bounds,
        Why::Capped,
        Why::Locked,
        Why::Source,
        Why::Filter,
    ] {
        for every in [1, 2, 3] {
            let failing = FailingSome {
                objects,
                every,
                why,
            };
            let plain = Space::read(failing, value, &mut budget(), &mut ());
            let mut faults = Vec::new();
            let told = Space::read(failing, value, &mut budget(), &mut faults);
            assert_eq!(told, plain, "{value:?} by {why:?}");
            let unwanted = Space::read(failing, value, &mut budget(), &mut Unwanted);
            assert_eq!(unwanted, plain, "{value:?} by {why:?}");
            if let Err(error) = plain {
                assert!(why != Why::Damaged, "{error:?}");
                assert_eq!(error.why, why);
            }
        }
    }
}

/// What a resources dictionary names, each with what it counts as, or why a
/// lookup failed; or why looking for the dictionary did.
pub type Names<'o> = Result<Option<Vec<(&'o [u8], Result<Option<u32>, Why>)>>, Why>;

/// `resources` read for what it names: the same by [`Spaces::iter`] as by
/// [`Spaces::get`], each once and none with an empty key, and at most four
/// objects looked up to find them; and the first of them counted by
/// [`Spaces::components`], the same names in the same order, each with what
/// [`counted`] gives for its value alone, or a failure for the same reason, its
/// upper bound [`Spaces::iter`]'s, and all of them under one budget spending
/// what each alone does, together.
fn a_resources<'o, R: Resolve<'o> + Copy>(objects: R, resources: Option<&'o Object>) -> Names<'o> {
    let asked = Cell::new(0);
    let counting = Counting {
        objects,
        asked: &asked,
    };
    let spaces = Spaces::read(counting, resources).map_err(|unreadable| unreadable.why);
    assert!(asked.get() <= 4);
    let Some(spaces) = spaces? else {
        return Ok(None);
    };
    for (at, named) in spaces.iter().enumerate() {
        assert_eq!(spaces.get(named.key), Some(named), "{:?}", named.key);
        assert!(!named.key.is_empty());
        let first = spaces.iter().position(|other| other.key == named.key);
        assert_eq!(first, Some(at));
    }
    assert_eq!(spaces.get(b""), None);

    // Enough for every name to count as alone, so each does.
    let mut all = work(WORK * VALUES as u64);
    let each = spaces.components(objects, &mut all);
    assert_eq!(each.size_hint().1, spaces.iter().size_hint().1);
    let mut names = spaces.iter().take(VALUES);
    let mut counts = Vec::new();
    let mut spent = 0;
    for (named, read) in each.take(VALUES) {
        assert_eq!(Some(named), names.next(), "{:?}", named.key);
        let read = read.map_err(|unreadable| unreadable.why);
        let mut alone_given = budget();
        let alone = counted(objects, named.value, &mut alone_given);
        let alone = alone.map_err(|unreadable| unreadable.why);
        assert_eq!(read, alone, "{:?}", named.key);
        spent += alone_given.work_used();
        counts.push((named.key, read.map(|read| read.count)));
    }
    assert_eq!(names.next(), None, "a name not counted");
    assert_eq!(all.work_used(), spent);
    Ok(Some(counts))
}

/// `value` read and evaluated as a §7.10 [`Function`] and a [`PreparedSpace`] under both
/// [`Rules::Iso`] and [`Rules::Pdfium`]: sink-independent (`()` vs `Vec` vs `Unwanted`, what's
/// read and what's spent), bounded under tight constants and a small budget, and panic-free on
/// arbitrary sample inputs.
fn an_eval<'o, O>(objects: O, value: &'o Object)
where
    O: Resolve<'o> + Streams + Copy,
{
    let small = Caps {
        space_depth: 8,
        postscript_ops: 128,
        postscript_stack: 32,
    };
    // 64 lookups, a stream of 16 KiB, and memory for one such stream and 512
    // samples kept, less what the functions read keep besides.
    let tight = Bounds::DEFAULT
        .with_work(64)
        .with_stream_bytes(16 * 1024)
        .with_memory(16 * 1024 + 512 * 4);

    let sample_inputs = [0.0_f32, 0.25, 0.5, 1.0, -0.5, 50.0, f32::NAN, f32::INFINITY];

    for rules in [Rules::Iso, Rules::Pdfium] {
        let read = |sink: &mut dyn Sink<Fault>| {
            let mut given = tight.budget();
            let read = Function::read_under(objects, value, rules, small, &mut given, sink);
            (read.expect("no hard err"), given)
        };
        let (fn_plain, spent) = read(&mut ());
        let mut fn_faults = Vec::new();
        let told = read(&mut fn_faults);
        of_their_kinds(&fn_faults);
        assert_eq!(
            (&told.0, &told.1),
            (&fn_plain, &spent),
            "{value:?} under {rules:?}"
        );
        let unwanted = read(&mut Unwanted);
        assert_eq!(
            (&unwanted.0, &unwanted.1),
            (&fn_plain, &spent),
            "{value:?} under {rules:?}"
        );

        if let Some(func) = &fn_plain {
            assert!(
                spent.memory_used() >= func.kept(),
                "{value:?}: kept uncharged"
            );
            let _dbg = format!("{func:?}");
            let m = func.inputs() as usize;
            let mut ins = vec![0.5_f32; m];
            for (dst, &src) in ins.iter_mut().zip(&sample_inputs) {
                *dst = src;
            }
            let _ = func.eval_vec(&ins);
        }

        let opts = match rules {
            Rules::Iso => EvalOptions::ISO,
            _ => EvalOptions::PDFIUM,
        };
        let prepare = |sink: &mut dyn Sink<Fault>| {
            let mut given = tight.budget();
            PreparedSpace::prepare_under(objects, value, &opts, small, &mut given, sink)
                .expect("no hard err")
        };
        let sp_plain = prepare(&mut ());
        let mut sp_faults = Vec::new();
        let sp_told = prepare(&mut sp_faults);
        of_their_kinds(&sp_faults);
        let sp_unwanted = prepare(&mut Unwanted);
        assert_eq!(
            sp_plain.as_ref().map(|s| (s.family(), s.components())),
            sp_told.as_ref().map(|s| (s.family(), s.components())),
        );
        assert_eq!(
            sp_plain.as_ref().map(|s| (s.family(), s.components())),
            sp_unwanted.as_ref().map(|s| (s.family(), s.components())),
        );

        if let Some(prep) = &sp_plain {
            let _dbg = format!("{prep:?}");
            let _ = prep.default_decode(8);
            let n = prep.components() as usize;
            let mut comps = vec![0.5_f32; n];
            for (dst, &src) in comps.iter_mut().zip(&sample_inputs) {
                *dst = src;
            }
            let _ = prep.eval(&comps);
            let _ = prep.eval_with_rules(&comps, Rules::Iso);
            let _ = prep.eval_with_rules(&comps, Rules::Pdfium);
        }
    }
}

/// The fuzz target's body for what's held in memory: `data` as objects
/// ([`values`]), the first of them each counted, each read as a typed space,
/// each evaluated as a function and prepared color space, and each read as
/// resources, its names counted as they're given.
pub fn counts(data: &[u8]) {
    let objects = values(data);
    let resolve = resolve_fn(|id: ObjectId| objects.get(&id));
    let with_streams = WithStreams::new(resolve, |id: ObjectId, limit: usize| {
        let start = (id.number as usize).min(data.len());
        let slice = &data[start..data.len().min(start + limit)];
        Ok(slice.to_vec())
    });
    let longest = objects.values().map(longest_array).max().unwrap_or(0);
    let most = u32::try_from(longest).unwrap_or(u32::MAX);
    for value in objects.values().take(VALUES) {
        a_value(resolve, value, most);
        a_space(resolve, value);
        an_eval(with_streams, value);
        if let Ok(Some(sp)) = Space::read(resolve, value, &mut budget(), &mut ()) {
            let _ = sp.default_decode(resolve, 8, &mut budget());
            if let Space::Indexed(idx) = &sp {
                let _ = idx.lookup_bytes(&with_streams, 256);
            }
        }
        a_resources(resolve, Some(value)).expect("nothing fails");
        if let Some(catalog) = value.as_dict() {
            an_intent(&with_streams, catalog).expect("nothing fails");
        }
    }
    if data.len() <= 16 * 1024 {
        let mut oi_opts = EvalOptions::ISO;
        oi_opts.output_intent_profile = Some(data);
        for dev in [Space::DeviceGray, Space::DeviceRGB, Space::DeviceCMYK] {
            if let Ok(Some(prep)) =
                PreparedSpace::from_space(with_streams, &dev, &oi_opts, &mut budget(), &mut ())
            {
                let _ = prep.eval(&[0.2, 0.4, 0.6, 0.1]);
            }
        }
    }
    assert_eq!(a_resources(resolve, None), Ok(None));
}

/// What `catalog`'s output intents give under ISO's rules
/// ([`output_intent`]): the profile's stream and its length, and each
/// profile passed over with why; or why the read failed. Under PDFium's
/// rules there's none and nothing is asked for. A profile is within what the
/// budget allowed one stream and is all that's charged; one passed over is
/// one the file broke or one past that; no more are met than
/// [`OUTPUT_INTENTS`](crate::OUTPUT_INTENTS); a read that fails charges
/// nothing and isn't for the file's damage; with no memory left no profile
/// with data is taken; and a second read gives the same.
fn an_intent<'o, O>(objects: &O, catalog: &'o Dict) -> Result<Intent, Why>
where
    O: Resolve<'o> + Streams,
{
    /// The most a profile may come to here.
    const PROFILE: usize = 1 << 16;
    let bounds = Bounds::DEFAULT.with_stream_bytes(PROFILE);
    let read = |budget: &mut Budget| {
        let found = output_intent(objects, catalog, Rules::Iso, budget);
        let found = found.map_err(|unreadable| unreadable.why)?;
        let profile = found.profile.map(|(id, data)| (id, data.len()));
        let passed: Vec<_> = (found.passed.iter())
            .map(|passed| {
                assert!(passed.goes_without() || passed.why == Why::Limit);
                (passed.id, passed.why)
            })
            .collect();
        let met = passed.len() + usize::from(profile.is_some());
        assert!(met <= crate::OUTPUT_INTENTS, "{met}");
        Ok((profile, passed))
    };
    let mut pdfium = bounds.budget();
    let none = output_intent(objects, catalog, Rules::Pdfium, &mut pdfium);
    assert_eq!(none, Ok(OutputIntent::default()));
    assert_eq!(pdfium.memory_used(), 0);

    let mut budget = bounds.budget();
    let found: Result<Intent, Why> = read(&mut budget);
    match &found {
        Ok((profile, _)) => {
            let held = profile.map_or(0, |(_, len)| len);
            assert!(held <= PROFILE);
            assert_eq!(budget.memory_used(), held);
        }
        Err(why) => {
            assert_ne!(*why, Why::Damaged);
            assert_eq!(budget.memory_used(), 0);
        }
    }
    assert_eq!(budget.work_used(), 0);
    assert_eq!(read(&mut bounds.budget()), found);
    let mut spent = bounds.with_memory(0).budget();
    if let Ok((profile, _)) = read(&mut spent) {
        assert!(profile.is_none_or(|(_, len)| len == 0));
    }
    found
}

/// What a catalog's output intents give ([`an_intent`]): the profile's
/// stream and its length, and each profile passed over with why.
pub type Intent = (Option<(ObjectId, usize)>, Vec<(ObjectId, Why)>);

/// The output intent of a file's catalog, its `trailer`'s `/Root`, as
/// [`an_intent`] reads and checks it; none where there's no catalog to read.
pub fn intent<'o, O>(objects: &O, trailer: &'o Dict) -> Option<Result<Intent, Why>>
where
    O: Resolve<'o> + Streams,
{
    let root = trailer.get(b"Root").and_then(Object::as_reference)?;
    let catalog = objects.resolve(root).ok().flatten()?.as_dict()?;
    Some(an_intent(objects, catalog))
}

/// The longest array in `value`.
fn longest_array(value: &Object) -> usize {
    match value.value() {
        pdf_objects::Value::Array(parts) => {
            let inner = parts.iter().map(longest_array).max().unwrap_or(0);
            inner.max(parts.len())
        }
        pdf_objects::Value::Dict(dict) => dict
            .iter()
            .map(|(_, v)| longest_array(v))
            .max()
            .unwrap_or(0),
        _ => 0,
    }
}

/// A typed space's family and count, and what's told of it. A fault's place isn't
/// here: it's what a reader has and a document needn't.
#[derive(Debug, PartialEq)]
pub struct Typed {
    /// Its family and count, if it's a space.
    pub space: Option<(Family, Option<u32>)>,
    /// What's told of it.
    pub faults: Vec<Fault>,
}

/// What a file's objects count as: for each number, its object, if it reads, as
/// a value and as resources, and what it holds under `/Resources`.
#[derive(Debug, PartialEq)]
pub struct Counted<'o> {
    /// The object's number.
    pub number: u32,
    /// What it counts as a value, or why a lookup of it failed.
    pub count: Result<Option<u32>, Why>,
    /// What it says as a typed space, or why a lookup of it failed.
    pub space: Result<Typed, Why>,
    /// What it names, read as resources.
    pub spaces: Names<'o>,
    /// What it names under its `/Resources`.
    pub named: Names<'o>,
}

/// `object` as a typed space, as [`Counted::space`] has it.
fn typed<'o, R: Resolve<'o> + Copy>(objects: R, object: &'o Object) -> Result<Typed, Why> {
    let mut faults = Vec::new();
    let space = Space::read(objects, object, &mut budget(), &mut faults);
    let space = space.map_err(|unreadable| unreadable.why)?;
    of_their_kinds(&faults);
    Ok(Typed {
        space: space.map(|space| (space.family(), space.components())),
        faults: faults.into_iter().map(|(_, fault)| fault).collect(),
    })
}

/// Every object of a file numbered up to its `trailer`'s `/Size`, to [`NUMBERS`],
/// counted and typed, and its resources read: what each gave, for a caller to set
/// beside the same file through another resolver.
pub fn over<'o, R: Resolve<'o> + Copy>(objects: R, trailer: &'o Dict) -> Vec<Counted<'o>> {
    let size = trailer
        .get(b"Size")
        .and_then(Object::as_integer)
        .unwrap_or(0);
    let top = u32::try_from(size).unwrap_or(0).min(NUMBERS);
    let mut counted = Vec::new();
    for number in 1..top {
        match objects.resolve(ObjectId::new(number, 0)) {
            Ok(Some(object)) => {
                let holds = object.as_dict().and_then(|dict| dict.get(b"Resources"));
                counted.push(Counted {
                    number,
                    count: components(objects, object, &mut budget()).map_err(|e| e.why),
                    space: typed(objects, object),
                    spaces: a_resources(objects, Some(object)),
                    named: a_resources(objects, holds),
                });
            }
            Ok(None) => {}
            Err(unreadable) => counted.push(Counted {
                number,
                count: Err(unreadable.why),
                space: Err(unreadable.why),
                spaces: Ok(None),
                named: Ok(None),
            }),
        }
    }
    counted
}

/// Objects the fuzzer begins from, and the tests run on: a series of values, the
/// `n`th of them object `n`, each family well-formed and otherwise, as a file too
/// where its first is a trailer.
pub fn fixtures() -> Vec<Vec<u8>> {
    let series = [
        // Every family, as a resources dictionary names them.
        "<< /Root 2 0 R /Size 20 >> \
         << /Pages 3 0 R >> \
         << /Kids [4 0 R] /Count 1 >> \
         << /Type /Page /Parent 3 0 R /Resources 5 0 R >> \
         << /ColorSpace 6 0 R >> \
         << /A /DeviceGray /B [/CalRGB << /WhitePoint [0.9 1 1.1] >>] /C [/Lab << /WhitePoint [1 1 1] >>] \
            /D [/ICCBased 7 0 R] /E [/Indexed /DeviceRGB 1 <000000FFFFFF>] \
            /F [/Separation /Spot /DeviceCMYK 8 0 R] /G [/DeviceN [/A /B] /DeviceGray 9 0 R] \
            /H [/Pattern /DeviceRGB] /I 10 0 R /J [[/G]] /K [/I /RGB 1 (ab)] >> \
         << /Length 0 /N 3 /Alternate /DeviceRGB >> \
         << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [1 1 1 1] >> \
         << /FunctionType 3 /Domain [0 1] /Functions [11 0 R 12 0 R] /Bounds [0.5] /Encode [0 1 0 1] >> \
         /DeviceCMYK \
         << /FunctionType 2 /Domain [0 1] /N 1 >> \
         << /Length 0 /FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8 >>",
        // Loops: of references, of arrays of one, of bases, of subfunctions, of
        // resources.
        "1 0 R \
         [2 0 R] \
         [/Pattern 3 0 R] \
         [/Indexed 5 0 R 1 <00>] \
         [/Separation /A 4 0 R] \
         [/DeviceN [/A] /G 7 0 R] \
         << /FunctionType 3 /Domain [0 1] /Functions [7 0 R] /Bounds [] /Encode [0 1] >> \
         9 0 R \
         8 0 R \
         << /ColorSpace 10 0 R >>",
        // Deep: a chain of arrays of one, and of stitching functions.
        "2 0 R 3 0 R 4 0 R 5 0 R [6 0 R] [7 0 R] [8 0 R] [9 0 R] [[[[[[[[/G]]]]]]]] \
         [/DeviceN [/A] /G 11 0 R] \
         << /FunctionType 3 /Domain [0 1] /Functions [12 0 R 12 0 R] /Bounds [0] /Encode [0 1 0 1] >> \
         << /FunctionType 3 /Domain [0 1] /Functions [13 0 R 13 0 R] /Bounds [0] /Encode [0 1 0 1] >> \
         << /FunctionType 3 /Domain [0 1] /Functions [14 0 R 14 0 R] /Bounds [0] /Encode [0 1 0 1] >> \
         << /FunctionType 2 /Domain [0 1] /N 1 >>",
        // What a typed space reads and checks: each parameter by reference, an
        // NChannel space's attributes, and each of them at fault.
        "<< /Root 2 0 R /Size 24 >> \
         << /Pages 3 0 R >> \
         << /Kids [4 0 R] /Count 1 >> \
         << /Type /Page /Parent 3 0 R /Resources << /ColorSpace 5 0 R >> >> \
         << /A 6 0 R /B [/DeviceN 7 0 R 8 0 R 9 0 R 10 0 R] /C [/CalRGB 11 0 R] /D [/Lab 12 0 R] \
            /E [/Indexed /CalGray 256 (short)] /F [/ICCBased 13 0 R] /G [/DeviceN [/All /A /A] 14 0 R 9 0 R << /Subtype /NChannel >>] \
            /H [/Separation /Cyan /Pattern 15 0 R] /I [/DeviceN [/None] /DeviceCMYK 9 0 R << /Subtype /NChannel /Colorants << /X /DeviceGray >> >>] \
            /J [/Pattern /Pattern] /K /RGB >> \
         [/Separation 16 0 R /DeviceCMYK 15 0 R] \
         [16 0 R /Black /None] \
         /DeviceGray \
         << /Length 0 /FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1] >> \
         << /Subtype /NChannel /Colorants 17 0 R /Process 18 0 R /MixingHints << /Solidities << /Default 1 >> >> >> \
         << /WhitePoint [19 0 R 1 1] /BlackPoint [0 0 -1] /Gamma [1 1] /Matrix [1 0 0] >> \
         << /WhitePoint [1 1 1] /Range [1 0 0 1] >> \
         << /Length 0 /N 3 /Alternate [/ICCBased 13 0 R] /Range [0 1] >> \
         [/DeviceGray 1] \
         << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [1 1 1 1] >> \
         /Spot \
         << /Spot [/Separation /Spot /DeviceGray 20 0 R] /Other [/Separation /Wrong /DeviceGray 20 0 R] >> \
         << /ColorSpace /DeviceCMYK /Components [/Cyan /Magenta /Yellow 21 0 R] >> \
         22 0 R \
         << /FunctionType 2 /Domain [0 1] /N 1 >> \
         /Black \
         0.9",
        // What PDFium's accessors read, a shape each.
        "<< /Length 0 /N 4.7 >> [/ICCBased 1 0 R] << /Length 0 /N true >> [/ICCBased 3 0 R] \
         [/CalGray << /WhitePoint [1 0.99999999 1] >>] [/CalGrayX << /WhitePoint [1 1 1] >>] \
         [/CalGray 7] [(Pattern) /RGB] [/DeviceCMYK [/A] /G << /FunctionType 2.5 /Domain [0 1 0] /N 1 >>] \
         << /Length 0 /Domain [0 1] /Range [0 1] /Size [536870912] /BitsPerSample 32 >> \
         [/DeviceN [/A] /G 10 0 R] [/Pattern [/DeviceN [/A /B /C /D /E /F /G /H /I /J /K /L /M /N /O /P /Q] /G 12 0 R]] \
         << /FunctionType 2 /Domain [0 1] /N 1 >>",
        // A catalog's output intents: a profile that's no stream, an entry by
        // reference whose profile names nothing, one by two references, one
        // that's no dictionary, and one whose profile is a stream.
        "<< /Root 2 0 R /Size 9 >> \
         << /Pages 3 0 R /OutputIntents 4 0 R >> \
         << /Kids [] /Count 0 >> \
         [<< /S /GTS_PDFA1 /DestOutputProfile 3 0 R >> 5 0 R 6 0 R 7 << /S /GTS_PDFX /DestOutputProfile 8 0 R >>] \
         << /S /GTS_PDFA1 /DestOutputProfile 99 0 R >> \
         5 0 R \
         /DeviceRGB \
         << /Length 0 /N 3 >>",
    ];
    series.iter().map(|text| text.as_bytes().to_vec()).collect()
}

#[cfg(test)]
mod tests {
    use pdf_fixtures::fixture::{self, Body, Xref};
    use pdf_objects::dict;
    use pdf_structure::read::{Options, Reading};

    use super::*;

    /// A mutation of `seed`, from `random`, as a fuzzer might make it.
    fn mutated(seed: &[u8], random: &mut impl FnMut() -> usize) -> Vec<u8> {
        const PIECES: [&[u8]; 28] = [
            b"[",
            b"]",
            b"<<",
            b">>",
            b"/ColorSpace",
            b"/Resources",
            b"/DeviceN",
            b"/Separation",
            b"/Indexed",
            b"/Pattern",
            b"/ICCBased",
            b"/CalGray",
            b"/Lab",
            b"/WhitePoint",
            b"/FunctionType",
            b"/Functions",
            b"/Domain",
            b"/Range",
            b"/Size",
            b"/N",
            b"1 0 R",
            b"2 0 R",
            b"3 0 R",
            b"null",
            b"true",
            b"(a)",
            b"7",
            b"1.5",
        ];
        let mut data = seed.to_vec();
        for _ in 0..1 + random() % 4 {
            let at = random() % (data.len() + 1);
            let end = match random() % 3 {
                0 => at,
                _ => data.len().min(at + 1 + random() % 8),
            };
            let piece: &[u8] = match random() % 3 {
                1 => &[],
                _ => PIECES[random() % PIECES.len()],
            };
            data.splice(at..end, piece.iter().copied());
        }
        data
    }

    fn generator(mut state: u64) -> impl FnMut() -> usize {
        move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as usize
        }
    }

    #[test]
    fn mutated_seeds_keep_every_promise() {
        let mut random = generator(0x5EED);
        for seed in fixtures() {
            counts(&seed);
            for _ in 0..200 {
                counts(&mutated(&seed, &mut random));
            }
        }
    }

    #[test]
    fn random_bytes_keep_every_promise() {
        let mut random = generator(0xB17E5);
        for _ in 0..2_000 {
            let data: Vec<u8> = (0..random() % 64).map(|_| random() as u8).collect();
            counts(&data);
        }
    }

    #[test]
    fn regression_oversized_indexed_lookup_string_under_tight_stream_limit() {
        let crash: &[u8] = &[
            60, 60, 32, 47, 76, 101, 110, 103, 116, 55, 32, 48, 32, 82, 93, 32, 47, 69, 32, 91, 47,
            73, 110, 100, 101, 120, 101, 100, 32, 47, 68, 101, 118, 105, 99, 101, 82, 71, 66, 32,
            49, 32, 40, 92, 48, 48, 48, 92, 48, 48, 48, 52, 50, 57, 52, 57, 54, 55, 50, 57, 54, 92,
            48, 48, 48, 92, 51, 51, 55, 55, 92, 55, 55, 92, 51, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 120, 114, 101, 102, 10,
            48, 32, 49, 51, 10, 48, 48, 175, 0, 0, 0, 0, 0, 0, 0, 48, 48, 48, 48, 48, 48, 48, 48,
            48, 32, 54, 53, 53, 51, 53, 32, 102, 32, 10, 48, 48, 48, 48, 48, 48, 48, 48, 48, 32,
            102, 32, 10, 48, 48, 48, 48, 48, 48, 48, 101, 80, 111, 105, 110, 116, 32, 91, 49, 57,
            32, 48, 32, 82, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92,
            92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92,
            92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 10, 49, 48, 48, 56, 10, 37, 37,
            69, 79, 70, 10, 48, 32, 82, 93, 32, 91, 49, 54, 32, 48, 32, 82, 32, 47, 66, 108, 97,
            99, 107, 32, 47, 78, 111, 110, 101, 93, 32, 47, 68, 101, 118, 105, 99, 101, 71, 114,
            97, 121, 32, 60, 60, 32, 47, 76, 101, 110, 103, 116, 104, 87, 0, 0, 0, 0, 0, 0, 0, 32,
            48, 32, 47, 70, 117, 110, 99, 116, 105, 111, 110, 84, 121, 112, 101, 32, 52, 32, 47,
            68, 57, 57, 57, 57, 57, 32, 12, 0, 0, 0, 0, 0, 0, 0, 49, 93, 32, 62, 62, 93, 32, 91,
            47, 67, 97, 108, 32, 91, 47, 67, 97, 108, 71, 114, 97, 121, 75, 32, 91, 47, 65, 93, 32,
            47, 71, 32, 255, 255, 255, 72, 101, 80, 111, 105, 110, 116, 32, 91, 49, 32, 49, 16, 16,
            0, 64, 32, 49, 93, 32, 58, 62, 93, 32, 91, 47, 67, 97, 108, 71, 114, 97, 121, 41, 55,
            93, 32, 91, 40, 80, 97, 116, 91, 101, 114, 110, 41, 32, 47, 82, 0, 9, 71, 66, 108, 71,
            114, 97, 121, 53, 32, 118, 105, 99, 101, 67, 77, 89, 75, 32, 91, 47, 32, 47, 78, 32,
            49, 32, 62, 62, 47, 78, 32, 49, 32, 62, 62,
        ];
        counts(crash);
    }

    /// A seed's objects, the first its trailer, as a file; a seed that's no
    /// such thing as it is.
    fn file_of(seed: &[u8]) -> Vec<u8> {
        let objects = values(seed);
        let Some(trailer) = objects.get(&ObjectId::new(1, 0)).and_then(Object::as_dict) else {
            return seed.to_vec();
        };
        let bodies: Vec<(u32, Body)> = (objects.iter())
            .skip(1)
            .map(|(id, object)| {
                let body = match object.as_stream() {
                    Some(stream) => Body::stream(stream.dict.clone(), b""),
                    None => Body::Object(object.clone()),
                };
                (id.number, body)
            })
            .collect();
        let root = trailer.get(b"Root").cloned().unwrap_or_else(Object::null);
        fixture::file("1.7", &bodies, dict! { "Root" => root }, Xref::Table)
    }

    /// What the target does with `data` as a file, under the default options
    /// where it has caps of its own: [`over`] through a reading and through the
    /// document it makes, the same; how many names it counted.
    fn a_file(data: &[u8]) -> usize {
        let Ok(reading) = Reading::open(data, &Options::DEFAULT) else {
            return 0;
        };
        let read = over(&reading, reading.trailer().dict());
        let _ = intent(&&reading, reading.trailer().dict());
        let document = reading
            .to_document()
            .expect("bytes in memory make a document");
        assert_eq!(over(&document, document.trailer().dict()), read);
        let _ = intent(&&document, document.trailer().dict());
        let named = read
            .iter()
            .filter_map(|counted| counted.named.as_ref().ok()?.as_ref());
        named.map(Vec::len).sum()
    }

    #[test]
    fn files_read_alike_through_a_reading_and_its_document() {
        let mut named = 0;
        let mut random = generator(0xF11E5);
        for seed in fixtures() {
            let file = file_of(&seed);
            named += a_file(&file);
            for _ in 0..50 {
                a_file(&mutated(&file, &mut random));
            }
        }
        assert!(named > 10, "the seeds' files name spaces: {named}");
    }

    /// The last seed's file has output intents: through a reading, the two
    /// profiles that are no stream's data are passed over, and the one an
    /// entry reached by two references names, through its chain (ISO 32000-2,
    /// 7.3.10), again; one that's no dictionary is passed by, and the profile
    /// that is a stream taken. Through the document the reading
    /// makes, which alone holds no data of the file's streams, the read fails
    /// at that profile, saying why, and takes it for none no more than the
    /// reading does.
    #[test]
    fn a_seeds_output_intent_is_read_through_a_reading_and_its_document() {
        let id = |number| ObjectId::new(number, 0);
        let file = file_of(fixtures().last().unwrap());
        let reading = Reading::open(&file, &Options::DEFAULT).unwrap();
        let passed = vec![
            (id(3), Why::Damaged),
            (id(99), Why::Damaged),
            (id(99), Why::Damaged),
        ];
        let found = Some(Ok((Some((id(8), 0)), passed)));
        assert_eq!(intent(&&reading, reading.trailer().dict()), found);
        let document = reading.to_document().unwrap();
        let detached = Some(Err(Why::Detached));
        assert_eq!(intent(&&document, document.trailer().dict()), detached);
        // Every other seed's file has a catalog with none.
        let files = fixtures().len();
        for seed in fixtures().iter().take(files - 1) {
            let file = file_of(seed);
            let Ok(reading) = Reading::open(&file, &Options::DEFAULT) else {
                continue;
            };
            let found = intent(&&reading, reading.trailer().dict());
            assert!(found.is_none_or(|found| found == Ok((None, Vec::new()))));
        }
    }

    /// `PDF_COLOR_FUZZ_SEEDS` names a folder: writes the seeds there, each also
    /// as a file, for the fuzzer to begin from (`just fuzz color`).
    #[test]
    #[ignore = "needs PDF_COLOR_FUZZ_SEEDS, a folder to write the seeds to"]
    fn the_seeds_are_written() {
        let dir =
            std::env::var_os("PDF_COLOR_FUZZ_SEEDS").expect("PDF_COLOR_FUZZ_SEEDS names a folder");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for (i, seed) in fixtures().into_iter().enumerate() {
            std::fs::write(dir.join(format!("file-{i}")), file_of(&seed)).unwrap();
            std::fs::write(dir.join(format!("objects-{i}")), seed).unwrap();
        }
    }
}
