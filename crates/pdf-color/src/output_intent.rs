//! A document's output intent: the profile its device colors are drawn
//! through (`/OutputIntents`; ISO 32000-2, §14.11.5).

use std::borrow::Cow;
use std::fmt;

use pdf_objects::limits::{self, Budget, Refused};
use pdf_objects::{Dict, ObjectId, Resolve, Rules, Streams, Unreadable, Why, access};

use crate::limits::OUTPUT_INTENTS;

/// The profile a document's output intents give to draw device colors
/// through, and the profiles passed over on the way to it ([`output_intent`]).
///
/// `Debug` prints the profile's stream and its length, not its bytes, which
/// are the file's data and as long as it wrote them.
#[derive(Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct OutputIntent<'s> {
    /// The first output intent's profile that decodes: the stream its
    /// `/DestOutputProfile` names, and its data, charged to the budget's
    /// memory. None where no output intent looked at has one that decodes,
    /// and under [`Rules::Pdfium`].
    pub profile: Option<(ObjectId, Cow<'s, [u8]>)>,
    /// The profiles before it gone without, in the order they were met, each
    /// as the reader says why: its data broken in the file or through a
    /// filter the reader doesn't take ([`Unreadable::goes_without`]), or
    /// past what the budget allows one stream ([`Why::Limit`]), its
    /// `stream_bytes` or what's left of its memory, as its words say. A
    /// caller with a sink tells them; none is charged.
    pub passed: Vec<Unreadable>,
}

impl fmt::Debug for OutputIntent<'_> {
    /// The profile by its stream and its length; not its bytes, which are
    /// the file's data.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct Len(usize);
        impl fmt::Debug for Len {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{} bytes", self.0)
            }
        }
        let profile = (self.profile.as_ref()).map(|(id, data)| (id, Len(data.len())));
        f.debug_struct("OutputIntent")
            .field("profile", &profile)
            .field("passed", &self.passed)
            .finish()
    }
}

/// Reads the profile `catalog`'s `/OutputIntents` give to draw device colors
/// through (ISO 32000-2, §14.11.5), for
/// [`EvalOptions::output_intent_profile`](crate::EvalOptions::output_intent_profile):
/// the first of the array's first [`OUTPUT_INTENTS`] entries whose
/// `/DestOutputProfile` names a stream whose data decodes.
///
/// Under [`Rules::Pdfium`] there's none, and nothing is read: PDFium draws
/// device colors without a document's output intents, as
/// [`EvalOptions::rules`](crate::EvalOptions::rules) says.
///
/// The array, each entry and each profile are followed through their chains of
/// references (ISO 32000-2, 7.3.10), as far as [`HOPS`](pdf_objects::limits::HOPS)
/// ([`access::array_for_with`], [`access::dict_of_with`]): one that names
/// nothing, isn't an array or a dictionary, is on a loop, or doesn't read for
/// the file's own damage ([`Why::Damaged`]) is none, and the next entry is
/// looked at. A profile is the stream its chain ends in, or, where that ends in
/// none, the one its reference names, whose data then says why. A profile is
/// decoded within what `budget` allows one stream ([`Budget::stream_limit`])
/// and charged to its memory, for the caller to give back once it lets the
/// profile go ([`Budget::release_memory`]), more than that limit distrusted
/// ([`limits::decoded_charged`]). One whose data the file broke, or that's
/// through a filter the reader doesn't take, or past that limit, its
/// `stream_bytes` or what's left of its memory, is gone without, kept in
/// [`OutputIntent::passed`] with why, and the next entry is looked at. The entries looked at are few, so looking charges no
/// work.
///
/// ```
/// use pdf_color::pdf_objects::limits::Budget;
/// use pdf_color::pdf_objects::{Object, ObjectId, Rules, Unreadable, Why, WithStreams, dict};
/// use pdf_color::{output_intent, pdf_objects::resolve_fn};
///
/// // Two output intents: the first's profile doesn't decode.
/// let catalog = dict! { "OutputIntents" => vec![
///     Object::from(dict! { "DestOutputProfile" => Object::reference(4) }),
///     Object::from(dict! { "DestOutputProfile" => Object::reference(5) }),
/// ] };
/// let nothing = resolve_fn(|_: ObjectId| None::<&Object>);
/// let file = WithStreams::new(nothing, |id: ObjectId, _: usize| match id.number {
///     5 => Ok(vec![0; 128]),
///     _ => Err(Unreadable::new(id, Why::Damaged, "it doesn't decode")),
/// });
/// let mut budget = Budget::default();
/// let intent = output_intent(&file, &catalog, Rules::Iso, &mut budget).unwrap();
/// let (profile, data) = intent.profile.unwrap();
/// assert_eq!((profile.number, data.len()), (5, 128));
/// assert_eq!(intent.passed[0].id.number, 4);
/// assert_eq!(budget.memory_used(), 128);
///
/// let intent = output_intent(&file, &catalog, Rules::Pdfium, &mut budget).unwrap();
/// assert!(intent.profile.is_none() && intent.passed.is_empty());
/// ```
///
/// # Errors
///
/// [`Unreadable`] where the array or an entry doesn't read for any reason
/// but [`Why::Damaged`], and where a profile's data doesn't for any but
/// [`Why::Damaged`], [`Why::Filter`] and [`Why::Limit`]: past the reading's
/// bounds or a constant cap, a chain of references past [`HOPS`](pdf_objects::limits::HOPS)
/// ([`Why::Capped`]), behind a password, or bytes the source didn't give.
/// Nothing is charged then, as no profile was taken.
pub fn output_intent<'o, 's, O>(
    objects: &'s O,
    catalog: &'o Dict,
    rules: Rules,
    budget: &mut Budget,
) -> Result<OutputIntent<'s>, Unreadable>
where
    O: Resolve<'o> + Streams,
{
    let mut found = OutputIntent::default();
    if rules != Rules::Iso {
        return Ok(found);
    }
    let resolver: &dyn Resolve<'o> = objects;
    // What's looked at here tells nothing: a caller reads the catalog whole.
    let read = access::array_for_with(
        resolver,
        catalog,
        None,
        b"OutputIntents",
        Rules::Iso,
        &mut (),
    )?;
    let Some((intents, _, _)) = read else {
        return Ok(found);
    };
    for intent in intents.iter().take(OUTPUT_INTENTS) {
        let read = access::dict_of_with(resolver, intent, None, Rules::Iso, &mut ())?;
        let Some((intent, _)) = read else {
            continue;
        };
        let profile = intent.get(b"DestOutputProfile");
        let Some(written) = profile.filter(|profile| profile.as_reference().is_some()) else {
            continue;
        };
        let id = match access::follow_with(resolver, written, None, &mut ())? {
            Some(reached) if reached.hops > 0 => reached.owner,
            _ => written.as_reference(),
        };
        let Some(id) = id else {
            continue;
        };
        match limits::decoded_charged(objects, id, budget) {
            Ok(data) => {
                found.profile = Some((id, data));
                return Ok(found);
            }
            // Past what's left of the memory, it's gone without as one past the stream's limit
            // is, as pdf-color goes without what any of the budget's limits refuses, its words
            // saying which ran out.
            Err(Refused::Budget(exhausted)) => {
                let words = format!("{id} R: {exhausted}");
                found.passed.push(Unreadable::new(id, Why::Limit, words));
            }
            Err(Refused::Unreadable(unreadable))
                if unreadable.goes_without() || unreadable.why == Why::Limit =>
            {
                found.passed.push(unreadable);
            }
            Err(Refused::Unreadable(unreadable)) => return Err(unreadable),
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use pdf_objects::limits::Bounds;
    use pdf_objects::{Object, Stream, dict};

    use super::*;

    /// Objects held in memory, all but one read as they are: `object`, which
    /// doesn't read for `why`, or `data`, whose stream's data doesn't. Each
    /// stream asked for is kept in `asked`, with the limit it was asked
    /// within; `over` gives a stream's data whatever the limit.
    struct Failing<'s> {
        objects: &'s BTreeMap<ObjectId, Object>,
        object: Option<(ObjectId, Why)>,
        data: Option<(ObjectId, Why)>,
        over: bool,
        asked: RefCell<Vec<(u32, usize)>>,
    }

    impl<'s> Failing<'s> {
        fn new(objects: &'s BTreeMap<ObjectId, Object>) -> Failing<'s> {
            Failing {
                objects,
                object: None,
                data: None,
                over: false,
                asked: RefCell::new(Vec::new()),
            }
        }
    }

    impl<'s> Resolve<'s> for Failing<'s> {
        fn resolve(&self, id: ObjectId) -> Result<Option<&'s Object>, Unreadable> {
            match self.object {
                Some((bad, why)) if bad == id => Err(Unreadable::new(id, why, "probe")),
                _ => Ok(self.objects.get(&id)),
            }
        }
    }

    impl Streams for Failing<'_> {
        fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
            self.asked.borrow_mut().push((id.number, limit));
            if let Some((bad, why)) = self.data
                && bad == id
            {
                return Err(Unreadable::new(id, why, "probe"));
            }
            let data = (self.objects.get(&id))
                .and_then(Object::as_stream)
                .and_then(|stream| stream.data.bytes())
                .ok_or_else(|| Unreadable::new(id, Why::Damaged, "no stream"))?;
            if data.len() > limit && !self.over {
                return Err(Unreadable::new(id, Why::Limit, "past the limit"));
            }
            Ok(Cow::Borrowed(data))
        }
    }

    const EVERY_WHY: [Why; 8] = [
        Why::Damaged,
        Why::Limit,
        Why::Bounds,
        Why::Capped,
        Why::Locked,
        Why::Source,
        Why::Filter,
        Why::Detached,
    ];

    fn id(number: u32) -> ObjectId {
        ObjectId::new(number, 0)
    }

    fn intent(profile: u32) -> Object {
        Object::from(dict! {
            "S" => Object::name("GTS_PDFA1"),
            "DestOutputProfile" => Object::reference(profile),
        })
    }

    fn profile(data: Vec<u8>) -> Object {
        Object::from(Stream::new(dict! { "N" => 3 }, data))
    }

    /// The profile found, by its stream and its data, and each one passed
    /// over, by its stream and why.
    type Found = (Option<(u32, Vec<u8>)>, Vec<(u32, Why)>);

    fn found(intent: OutputIntent<'_>) -> Found {
        let profile = intent
            .profile
            .map(|(id, data)| (id.number, data.into_owned()));
        let passed = intent.passed.iter().map(|e| (e.id.number, e.why));
        (profile, passed.collect())
    }

    /// A catalog's output intents: an array or an entry of it that's damaged
    /// is none, and a profile the file broke, through a filter the reader
    /// doesn't take, or past the limit is gone without and kept with why, the
    /// next one taken; any other reason is the call's error.
    #[test]
    fn an_output_intent_that_doesnt_read_is_none_gone_without_or_the_error() {
        let objects: BTreeMap<ObjectId, Object> = [
            (id(2), Object::from(vec![Object::reference(3), intent(5)])),
            (id(3), intent(4)),
            (id(4), profile(vec![1])),
            (id(5), profile(vec![2])),
        ]
        .into_iter()
        .collect();
        let catalog = dict! { "OutputIntents" => Object::reference(2) };
        let load = |object, data| {
            let mut failing = Failing::new(&objects);
            (failing.object, failing.data) = (object, data);
            let mut budget = Budget::default();
            let read = output_intent(&failing, &catalog, Rules::Iso, &mut budget).map(found);
            // The profile taken is what's charged, and nothing else.
            let taken = read.as_ref().ok().and_then(|(profile, _)| profile.as_ref());
            assert_eq!(
                budget.memory_used(),
                taken.map_or(0, |(_, data)| data.len())
            );
            assert_eq!(budget.work_used(), 0);
            read
        };
        assert_eq!(load(None, None).unwrap(), (Some((4, vec![1])), Vec::new()));
        for why in EVERY_WHY {
            let said = |result: Result<Found, Unreadable>, at: u32| match result {
                Err(unreadable) => {
                    assert_eq!((unreadable.id, unreadable.why), (id(at), why));
                    assert_eq!(unreadable.to_string(), "probe");
                    None
                }
                Ok(read) => Some(read),
            };
            // The array, and its first entry.
            let damaged = why == Why::Damaged;
            assert_eq!(
                said(load(Some((id(2), why)), None), 2),
                damaged.then_some((None, Vec::new()))
            );
            let next = damaged.then_some((Some((5, vec![2])), Vec::new()));
            assert_eq!(said(load(Some((id(3), why)), None), 3), next);
            // The first entry's profile.
            let gone = matches!(why, Why::Damaged | Why::Filter | Why::Limit);
            let next = gone.then_some((Some((5, vec![2])), vec![(4, why)]));
            assert_eq!(said(load(None, Some((id(4), why))), 4), next);
        }
    }

    /// What's no output intent is passed by, unsaid: an array or an entry on a
    /// loop of references, an entry that's no dictionary, one with no profile,
    /// and one whose profile is written in place, which no stream of a file
    /// is. No array is no output intent. An array, an entry or a profile
    /// reached through two references is read through them (ISO 32000-2,
    /// 7.3.10).
    #[test]
    fn what_is_no_output_intent_is_passed_by() {
        let in_place = Object::from(dict! { "DestOutputProfile" => profile(vec![9]) });
        let objects: BTreeMap<ObjectId, Object> = [
            (id(2), Object::reference(3)),
            (id(3), Object::from(vec![intent(5)])),
            (id(5), profile(vec![2])),
            (id(6), Object::reference(7)),
            (id(7), intent(5)),
            (id(10), Object::reference(5)),
            (id(11), Object::reference(12)),
            (id(12), Object::reference(11)),
        ]
        .into_iter()
        .collect();
        let read = |intents: Object| {
            let catalog = dict! { "OutputIntents" => intents };
            let failing = Failing::new(&objects);
            let read = output_intent(&failing, &catalog, Rules::Iso, &mut Budget::default());
            found(read.unwrap())
        };
        let none = (None, Vec::new());
        let taken = (Some((5, vec![2])), Vec::new());
        assert_eq!(read(Object::reference(2)), taken);
        assert_eq!(read(Object::from(vec![Object::reference(6)])), taken);
        assert_eq!(read(Object::from(vec![intent(10)])), taken);
        assert_eq!(read(Object::reference(11)), none);
        assert_eq!(read(Object::reference(99)), none);
        assert_eq!(read(Object::null()), none);
        assert_eq!(read(intent(5)), none);
        assert_eq!(read(Object::from(Vec::new())), none);
        let passed_by = vec![
            Object::reference(11),
            Object::reference(99),
            Object::null(),
            Object::from(7),
            Object::from(dict! { "S" => Object::name("GTS_PDFA1") }),
            in_place,
            Object::from(dict! { "DestOutputProfile" => Object::reference(99) }),
            intent(5),
        ];
        // The profile that names nothing is gone without, as the reader says
        // a stream that isn't there is damaged.
        assert_eq!(
            read(Object::from(passed_by)),
            (Some((5, vec![2])), vec![(99, Why::Damaged)])
        );
        // A catalog with no `/OutputIntents`.
        let (failing, catalog) = (Failing::new(&objects), dict! {});
        let read = output_intent(&failing, &catalog, Rules::Iso, &mut Budget::default());
        assert_eq!(found(read.unwrap()), none);
    }

    /// The first [`OUTPUT_INTENTS`] entries are looked at and no more: the
    /// last of them has its profile taken, and the one after isn't asked
    /// for.
    #[test]
    fn output_intents_are_looked_at_as_far_as_output_intents() {
        let objects: BTreeMap<ObjectId, Object> = [(id(5), profile(vec![2; 8]))].into();
        let read = |before: usize| {
            let mut intents =
                vec![Object::from(dict! { "S" => Object::name("GTS_PDFA1") }); before];
            intents.push(intent(5));
            let catalog = dict! { "OutputIntents" => intents };
            let failing = Failing::new(&objects);
            let mut budget = Budget::default();
            let read = output_intent(&failing, &catalog, Rules::Iso, &mut budget).unwrap();
            (
                found(read).0,
                failing.asked.borrow().len(),
                budget.memory_used(),
            )
        };
        assert_eq!(OUTPUT_INTENTS, 16);
        assert_eq!(read(OUTPUT_INTENTS - 1), (Some((5, vec![2; 8])), 1, 8));
        assert_eq!(read(OUTPUT_INTENTS), (None, 0, 0));
    }

    /// Under PDFium's rules there's no output intent, and nothing is read:
    /// neither the array, which here doesn't read, nor a profile.
    #[test]
    fn there_is_no_output_intent_under_pdfiums_rules() {
        let objects: BTreeMap<ObjectId, Object> = [
            (id(2), Object::from(vec![intent(5)])),
            (id(5), profile(vec![2])),
        ]
        .into();
        let catalog = dict! { "OutputIntents" => Object::reference(2) };
        let mut failing = Failing::new(&objects);
        failing.object = Some((id(2), Why::Locked));
        let mut budget = Budget::default();
        let read = output_intent(&failing, &catalog, Rules::Pdfium, &mut budget).unwrap();
        assert_eq!(read, OutputIntent::default());
        assert!(failing.asked.borrow().is_empty());
        assert_eq!(budget.memory_used(), 0);
        let read = output_intent(&failing, &catalog, Rules::Iso, &mut budget);
        assert_eq!(read.unwrap_err().why, Why::Locked);
    }

    /// A profile is asked for within what the budget allows one stream as it
    /// stands, its `stream_bytes` or what's left of its memory where that's
    /// less, and charged to its memory; one past that is gone without, kept
    /// as past the limit, whether the reader refuses it or gives more than
    /// it was asked for, and nothing is charged for it.
    #[test]
    fn a_profile_is_decoded_within_the_budgets_stream_limit_and_charged() {
        let objects: BTreeMap<ObjectId, Object> = [
            (id(4), profile(vec![1; 9])),
            (id(5), profile(vec![2; 4])),
            (id(6), profile(vec![3; 5])),
        ]
        .into();
        let catalog = dict! { "OutputIntents" => vec![intent(4), intent(5), intent(6)] };
        let load = |bounds: Bounds, held: usize, over: bool| {
            let mut failing = Failing::new(&objects);
            failing.over = over;
            let mut budget = bounds.budget();
            budget.charge_memory(held).unwrap();
            let read = output_intent(&failing, &catalog, Rules::Iso, &mut budget).unwrap();
            let asked = failing.asked.borrow().clone();
            (found(read), asked, budget.memory_used() - held)
        };
        let whole = Bounds::DEFAULT.with_stream_bytes(16).with_memory(64);
        let (read, asked, charged) = load(whole, 0, false);
        assert_eq!(read, (Some((4, vec![1; 9])), Vec::new()));
        assert_eq!((asked, charged), (vec![(4, 16)], 9));
        // Past `stream_bytes`, and past what's left of the memory.
        for (bounds, held) in [(whole.with_stream_bytes(8), 0), (whole, 56)] {
            for over in [false, true] {
                let (read, asked, charged) = load(bounds, held, over);
                assert_eq!(read, (Some((5, vec![2; 4])), vec![(4, Why::Limit)]));
                assert_eq!((asked, charged), (vec![(4, 8), (5, 8)], 4), "{over}");
            }
        }
        // None fits: each is kept, and nothing is charged.
        let (read, asked, charged) = load(whole, 61, false);
        let passed = vec![(4, Why::Limit), (5, Why::Limit), (6, Why::Limit)];
        assert_eq!(read, (None, passed));
        assert_eq!((asked, charged), (vec![(4, 3), (5, 3), (6, 3)], 0));

        // Which ran out is said: the stream's limit in the reader's words, or
        // the family's where it gave more; the memory as the budget says it.
        let said = |bounds: Bounds, held: usize, over: bool| {
            let mut failing = Failing::new(&objects);
            failing.over = over;
            let mut budget = bounds.budget();
            budget.charge_memory(held).unwrap();
            let read = output_intent(&failing, &catalog, Rules::Iso, &mut budget).unwrap();
            read.passed[0].to_string()
        };
        let narrow = whole.with_stream_bytes(8);
        assert_eq!(said(narrow, 0, false), "past the limit");
        assert_eq!(said(narrow, 0, true), "4 0 R decodes past 8 bytes");
        for over in [false, true] {
            assert_eq!(
                said(whole, 56, over),
                "4 0 R: memory budget exceeded (56 + 9 > 64 bytes)"
            );
        }
    }
}
