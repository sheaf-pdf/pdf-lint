//! Object stores ([`ObjectStore`]): where a writer puts the objects it makes and the ones it
//! changes, and reads them back, with no I/O.
//!
//! A store is value-oriented: a writer reads an object ([`ObjectStore::lookup`]), clones what it
//! changes, and puts the whole object back ([`ObjectStore::put`]); nothing hands out a
//! `&mut Object`. So a store may share what it holds between versions (a copy-on-write store),
//! take puts into a transaction it commits or drops (a transactional store), or keep each put as a
//! step it can undo (an undo-history store), and a writer over the trait writes into each alike.
//! The trait is policy-free and bounds-free, as [`Resolve`] is: no [`Rules`](crate::Rules), no
//! [`Budget`](crate::Budget), no sink. What a writer reads it reads by [`Unreadable::triage`], and
//! what it limits it limits itself.
//!
//! [`Stored`] reads a store as a [`Resolve`], so a writer reads what it puts through every
//! accessor ([`access`]) a resolver has. [`Overlay`] is a store over any resolver,
//! its puts held beside it and never written into it: a writer's tests write into one, and a
//! caller that wants a writer's puts all or none writes into one over its store
//! (`Overlay::new(Stored::new(&store), largest)`, numbered past the largest number the store
//! holds, or [`Overlay::searching`] where that isn't known) and commits its
//! [`puts`](Overlay::into_puts) with [`put`](ObjectStore::put), which takes them at their numbers
//! as it takes any: the store's [`reserve`](ObjectStore::reserve) gives none of them after. A
//! reader draws what's put in one over a file's reading, read as a resolver and its streams
//! ([`Streams`] for `Stored<Overlay>`), numbered apart from the file's
//! ([`Overlay::searching_from`]), and drops it.
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use pdf_objects::store::{ObjectStore, Overlay, Stored};
//! use pdf_objects::{Object, ObjectId, Resolve, dict};
//!
//! let page = ObjectId::new(3, 0);
//! let file = BTreeMap::from([(page, Object::from(dict! { "Type" => Object::name("Page") }))]);
//!
//! // New objects are numbered past the file's, and the file is never changed.
//! let mut edit = Overlay::new(&file, 3);
//! let mut changed = edit.lookup(page).unwrap().unwrap().clone();
//! let note = edit.add(Object::from(dict! { "Subtype" => Object::name("Text") }));
//! changed.as_dict_mut().unwrap().set("Annots", vec![Object::from(note)]);
//! edit.put(page, changed);
//! assert_eq!(note, ObjectId::new(4, 0));
//! assert!(file[&page].as_dict().unwrap().get(b"Annots").is_none());
//!
//! // Read as a resolver, it holds what was put.
//! let annots = Stored::new(&edit).resolve(page).unwrap().unwrap().as_dict().unwrap().get(b"Annots");
//! assert_eq!(annots.unwrap().as_array().unwrap()[0].as_reference(), Some(note));
//! assert_eq!(edit.puts().len(), 2);
//! ```

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

use crate::object::{Dict, Object, ObjectId, Value};
use crate::{DecodedStream, Resolve, Streams, Triage, Unreadable, Why, access};

/// Where a writer puts the objects it makes and the ones it changes, read back by number
/// (the [module](self)'s doc says what it's for).
///
/// Value-oriented: an object is read whole ([`lookup`](ObjectStore::lookup)), and put back whole
/// ([`put`](ObjectStore::put)), never lent to change in place, so a store may share its objects
/// between versions, hold puts in a transaction, or keep them as an undo history. Its puts and its
/// numbers can't fail: a store that may refuse what it's given (a commit, a compression) refuses
/// at its own boundary, after the writer's call. It removes nothing, as no writer needs it to.
///
/// It's object-safe, so a writer that takes `S: ObjectStore + ?Sized` is called with a store of
/// one type, monomorphized, or with a `&mut dyn ObjectStore`.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_objects::store::{ObjectStore, Overlay};
/// use pdf_objects::{Object, ObjectId};
///
/// /// What a writer puts: an array of the numbers it reserved.
/// fn write(store: &mut dyn ObjectStore) -> ObjectId {
///     let first = store.reserve();
///     let second = store.add(Object::from(first));
///     store.put(first, Object::from(vec![Object::from(second)]));
///     first
/// }
///
/// let base = BTreeMap::new();
/// let mut store = Overlay::new(&base, 0);
/// let first = write(&mut store);
/// assert_eq!(first, ObjectId::new(1, 0));
/// let array = store.lookup(first).unwrap().unwrap().as_array().unwrap();
/// assert_eq!(array[0].as_reference(), Some(ObjectId::new(2, 0)));
/// ```
pub trait ObjectStore {
    /// Object `id`, as [`Resolve::resolve`] gives it: none where the store has none at `id`,
    /// which reads as null (ISO 32000-2, 7.3.10), and why where it holds one that doesn't read,
    /// which [`Unreadable::triage`] sorts.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] where the store holds an object at `id` that doesn't read.
    fn lookup(&self, id: ObjectId) -> Result<Option<&Object>, Unreadable>;

    /// A number for a new object, generation 0: one the store holds no object at, at any
    /// generation, and no call gave before. Each call gives another while there's one to give: a
    /// store that has given every number, 4,294,967,295 of them, may give again one nothing was
    /// put at since.
    fn reserve(&mut self) -> ObjectId;

    /// Puts `object` at `id`, whole, in place of what's there. Any number is taken: one
    /// [`reserve`](ObjectStore::reserve) gave, one the store holds an object at, to change it, or
    /// another, as an [`Overlay`]'s puts are committed; either way the store holds an object
    /// there, so [`reserve`](ObjectStore::reserve) never gives it after.
    fn put(&mut self, id: ObjectId, object: Object);

    /// Puts `object` at a number of its own ([`reserve`](ObjectStore::reserve), then
    /// [`put`](ObjectStore::put)), and gives the number.
    fn add(&mut self, object: Object) -> ObjectId {
        let id = self.reserve();
        self.put(id, object);
        id
    }
}

/// A store read as a [`Resolve`]: each object as [`ObjectStore::lookup`] gives it. It's a
/// reference, `Copy`, so a writer reads what's in its store through every reader and accessor
/// ([`access`]) that takes a resolver, between its puts.
///
/// It's a view, not a blanket `Resolve` for every `&S`, which would be the second of two
/// implementations for a store that's a resolver already.
///
/// Its `Debug` prints nothing of its store, by the bounded-output rule: a store holds a
/// document's objects.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_objects::store::{ObjectStore, Overlay, Stored};
/// use pdf_objects::{Object, ObjectId, access};
///
/// let base = BTreeMap::new();
/// let mut store = Overlay::new(&base, 0);
/// let seven = store.add(Object::from(7));
/// let chained = store.add(Object::from(seven));
/// let read = access::follow_id(Stored::new(&store), chained).unwrap().unwrap();
/// assert_eq!(read.object.as_integer(), Some(7));
/// ```
pub struct Stored<'s, S: ?Sized> {
    store: &'s S,
}

impl<'s, S: ?Sized> Stored<'s, S> {
    /// `store`, read as a [`Resolve`].
    #[must_use]
    pub const fn new(store: &'s S) -> Stored<'s, S> {
        Stored { store }
    }
}

impl<S: ?Sized> Clone for Stored<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: ?Sized> Copy for Stored<'_, S> {}

impl<'s, S: ObjectStore + ?Sized> Resolve<'s> for Stored<'s, S> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'s Object>, Unreadable> {
        self.store.lookup(id)
    }
}

impl<S: ?Sized> fmt::Debug for Stored<'_, S> {
    /// Nothing of its store, which holds a document's objects (the bounded-output rule).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stored").finish_non_exhaustive()
    }
}

/// Object `id` of `store`, read whole, and the dictionary it is, or its stream's: the object a
/// writer that targets number `id` (a page, a catalog) changes and puts back whole there. None
/// where `store` holds no object at `id`, one that's no dictionary or stream, or one the file
/// damaged ([`Why::Damaged`]), which the caller says in its own words (a number that holds no
/// page, no catalog). It follows no reference: the number is the object's own.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_objects::store::{self, Overlay};
/// use pdf_objects::{Object, ObjectId, dict};
///
/// let (page, seven) = (ObjectId::new(3, 0), ObjectId::new(7, 0));
/// let file = BTreeMap::from([
///     (page, Object::from(dict! { "Type" => Object::name("Page") })),
///     (seven, Object::from(7)),
/// ]);
/// let store = Overlay::new(&file, 7);
/// let (_, dict) = store::dict_at(&store, page).unwrap().unwrap();
/// assert!(dict.has(b"Type"));
/// assert_eq!(store::dict_at(&store, seven), Ok(None));
/// ```
///
/// # Errors
///
/// [`Unreadable`] where object `id` doesn't read for the caller's reason
/// ([`Unreadable::triage`]): past a limit or a cap, behind a password, through a filter not
/// taken, or whose source didn't give its bytes, which is never read as none.
pub fn dict_at<S: ObjectStore + ?Sized>(
    store: &S,
    id: ObjectId,
) -> Result<Option<(&Object, &Dict)>, Unreadable> {
    let object = match store.lookup(id) {
        Ok(object) => object,
        Err(unreadable) => match unreadable.triage() {
            Triage::Damaged(_) => None,
            Triage::Limit(unreadable) | Triage::Propagate(unreadable) => return Err(unreadable),
        },
    };
    Ok(object.and_then(|object| Some((object, object.as_dict()?))))
}

/// The dictionary `value` is, or that a chain of references from it names in `store`, copied
/// out to change, with the number of the object it's in where a reference reached it
/// ([`Copied`]). The chain is followed as ISO 32000-2 reads a value (7.3.10), through
/// [`HOPS`](crate::limits::HOPS) references at most ([`access::follow`]), each object on it read
/// by the read triage ([`Unreadable::triage`]). There's none for anything else: no value, one
/// that's no dictionary, a reference to none, a loop of references, or one that ends at an
/// object the file damaged; [`Copied::into_dict`] gives a new dictionary for it.
///
/// A writer that changes a dictionary a reference names puts the object back at its number, or
/// sets the copy in the object that held the value, as its own, so a dictionary other objects
/// name is never changed.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_objects::store::{self, Overlay};
/// use pdf_objects::{Object, ObjectId, dict};
///
/// let (fonts, chained) = (ObjectId::new(5, 0), ObjectId::new(6, 0));
/// let file = BTreeMap::from([
///     (fonts, Object::from(dict! { "F1" => Object::reference(9) })),
///     (chained, Object::from(fonts)),
/// ]);
/// let store = Overlay::new(&file, 9);
///
/// // Through a chain of references, the number at its end.
/// let copied = store::copied(&store, Some(&Object::from(chained))).unwrap();
/// assert_eq!(copied.at, Some(fonts));
/// assert!(copied.dict().unwrap().has(b"F1"));
/// // A dictionary of its own, and none, a new one to change.
/// let own = Object::from(dict! { "F2" => Object::reference(9) });
/// assert_eq!(store::copied(&store, Some(&own)).unwrap().at, None);
/// assert!(store::copied(&store, None).unwrap().into_dict().is_empty());
/// ```
///
/// # Errors
///
/// [`Unreadable`] where the chain reaches an object that doesn't read for the caller's reason
/// ([`Unreadable::triage`]), or runs past [`HOPS`](crate::limits::HOPS) references
/// ([`Why::Capped`]), which is never read as none.
pub fn copied<S: ObjectStore + ?Sized>(
    store: &S,
    value: Option<&Object>,
) -> Result<Copied, Unreadable> {
    let Some(value) = value else {
        return Ok(Copied::default());
    };
    let reached = access::follow(Stored::new(store), value)?;
    Ok(
        match reached.filter(|reached| reached.object.as_dict().is_some()) {
            Some(reached) => Copied {
                at: reached.owner,
                object: Some(reached.object.clone()),
            },
            None => Copied::default(),
        },
    )
}

/// A dictionary copied out of a store to change ([`copied`]): the object it is, or whose
/// stream's dictionary it is, a copy, whole, and that object's number where a chain of
/// references reached it, at which a writer puts it back changed.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Copied {
    /// The number of the object the dictionary is in, the last of the chain of references that
    /// reached it: none where the value is the dictionary itself, or there's none.
    pub at: Option<ObjectId>,
    /// The object that is the dictionary, or the stream whose dictionary it is, a copy, its data
    /// and all: none where the value is or names no dictionary.
    pub object: Option<Object>,
}

impl Copied {
    /// The dictionary: none where the value is or names none.
    #[must_use]
    pub fn dict(&self) -> Option<&Dict> {
        self.object.as_ref()?.as_dict()
    }

    /// The dictionary, to change and set as the own of the object that held the value, or a new
    /// one where the value is or names none.
    #[must_use]
    pub fn into_dict(self) -> Dict {
        match self.object.map(Object::into_value) {
            Some(Value::Dict(dict)) => dict,
            Some(Value::Stream(stream)) => stream.dict,
            _ => Dict::new(),
        }
    }
}

/// A store over a resolver, `base`, whose puts are held beside it and never written into it: an
/// object put here is read here, and every other is read from `base`. So a writer's puts can be
/// read, compared, committed or dropped whole ([`Overlay::puts`], [`Overlay::into_puts`]), and the
/// resolver is never changed: a file's reading, a document a host keeps, or a map.
///
/// New numbers start after the number the caller gives ([`Overlay::new`]), the largest `base`
/// holds (`pdf_structure::Document`'s `max_id` says it for a document), as `base` isn't asked:
/// one past it, then each the next, and past any number put at. So it keeps
/// [`ObjectStore::reserve`]'s word where the number given is at least the largest `base` holds.
/// Where that isn't known, they're found by search ([`Overlay::searching`], or from above a
/// number given, [`Overlay::searching_from`]). Past 4,294,967,295, the largest number, each is
/// found so too, above the last given, from 1 again after the largest, so a number reserved and
/// not put since may be given again once every number has been; and there's one, as no base
/// holds every number.
///
/// Its `Debug` gives how many objects are put and the next number, never an object or `base`,
/// by the bounded-output rule.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_objects::store::{ObjectStore, Overlay};
/// use pdf_objects::{Object, ObjectId};
///
/// let five = ObjectId::new(5, 0);
/// let base = BTreeMap::from([(five, Object::from(5))]);
/// let mut overlay = Overlay::new(&base, 5);
/// overlay.put(five, Object::from(50));
/// assert_eq!(overlay.add(Object::from(6)), ObjectId::new(6, 0));
/// assert_eq!(overlay.lookup(five).unwrap().and_then(Object::as_integer), Some(50));
/// assert_eq!(base[&five].as_integer(), Some(5));
/// let puts = overlay.into_puts();
/// assert_eq!(puts.keys().copied().collect::<Vec<_>>(), [five, ObjectId::new(6, 0)]);
/// ```
pub struct Overlay<'o, O> {
    base: O,
    /// What's put, by number.
    puts: BTreeMap<ObjectId, Object>,
    /// The next number a reserve gives, counting up; none where numbers are found by search, as
    /// they are once past the largest.
    next: Option<u32>,
    /// The last number a reserve gave: where the next is looked for above, once past the
    /// largest.
    last: u32,
    read: PhantomData<&'o Object>,
}

impl<'o, O: Resolve<'o>> Overlay<'o, O> {
    /// A store over `base` with nothing put, new numbers starting after `after`, the largest
    /// number `base` holds.
    #[must_use]
    pub fn new(base: O, after: u32) -> Overlay<'o, O> {
        Overlay {
            base,
            puts: BTreeMap::new(),
            next: after.checked_add(1),
            last: after,
            read: PhantomData,
        }
    }

    /// A store over `base` with nothing put, new numbers found by search, for a caller that
    /// doesn't know the largest number `base` holds: each the first above the last given, from 1,
    /// that nothing put here holds, at any generation, and `base` has no object at, generation 0.
    /// Each number tried costs a read of `base`. An object `base` holds at another generation, a
    /// number a file's update freed and used again, isn't seen, and its number may be given: an
    /// overlay over a base that may hold one is numbered past its largest ([`Overlay::new`]).
    ///
    /// ```
    /// use std::collections::BTreeMap;
    ///
    /// use pdf_objects::store::{ObjectStore, Overlay};
    /// use pdf_objects::{Object, ObjectId};
    ///
    /// let base = BTreeMap::from([(ObjectId::new(1, 0), Object::from(1)), (ObjectId::new(3, 0), Object::from(3))]);
    /// let mut overlay = Overlay::searching(&base);
    /// assert_eq!(overlay.reserve(), ObjectId::new(2, 0));
    /// assert_eq!(overlay.reserve(), ObjectId::new(4, 0));
    /// ```
    #[must_use]
    pub fn searching(base: O) -> Overlay<'o, O> {
        Overlay::searching_from(base, 0)
    }

    /// A store over `base` with nothing put, new numbers found by search as
    /// [`Overlay::searching`] finds them, but from above `after` rather than from 1: for a caller
    /// that wants its new objects apart from a range of numbers. One above
    /// [`limits::NUMBERS`](crate::limits::NUMBERS), below which the family's writer numbers what
    /// it writes, numbers objects apart from those of a file it wrote, and each number tried is
    /// still asked of `base`, so an object a file holds up there (ISO 32000-2 sets no limit on
    /// the numbers) isn't shadowed; past the largest number, they're found from 1 again, as
    /// [`Overlay::searching`]'s are.
    ///
    /// ```
    /// use std::collections::BTreeMap;
    ///
    /// use pdf_objects::limits::NUMBERS;
    /// use pdf_objects::store::{ObjectStore, Overlay};
    /// use pdf_objects::{Object, ObjectId};
    ///
    /// // A file's object above the numbers the family's writer uses.
    /// let base = BTreeMap::from([(ObjectId::new(NUMBERS + 1, 0), Object::from(1))]);
    /// let mut overlay = Overlay::searching_from(&base, NUMBERS);
    /// assert_eq!(overlay.reserve(), ObjectId::new(NUMBERS + 2, 0));
    /// ```
    #[must_use]
    pub fn searching_from(base: O, after: u32) -> Overlay<'o, O> {
        Overlay {
            base,
            puts: BTreeMap::new(),
            next: None,
            last: after,
            read: PhantomData,
        }
    }

    /// The resolver it's over, as it was given.
    #[must_use]
    pub const fn base(&self) -> &O {
        &self.base
    }

    /// What's put, by number: each object as last put.
    #[must_use]
    pub const fn puts(&self) -> &BTreeMap<ObjectId, Object> {
        &self.puts
    }

    /// What's put, by number, to commit: each object as last put.
    #[must_use]
    pub fn into_puts(self) -> BTreeMap<ObjectId, Object> {
        self.puts
    }

    /// Whether number `n` is free: nothing put holds it at any generation, and `base` has no
    /// object at `n`, generation 0.
    fn free(&self, n: u32) -> bool {
        let held = (self
            .puts
            .range(ObjectId::new(n, 0)..=ObjectId::new(n, u16::MAX)))
        .next()
        .is_some();
        !held && matches!(self.base.resolve(ObjectId::new(n, 0)), Ok(None))
    }

    /// The first free number above `last`, none to the largest.
    fn free_after(&self, last: u32) -> Option<u32> {
        (last.checked_add(1)?..=u32::MAX).find(|&n| self.free(n))
    }
}

impl<'o, O: Resolve<'o>> ObjectStore for Overlay<'o, O> {
    fn lookup(&self, id: ObjectId) -> Result<Option<&Object>, Unreadable> {
        match self.puts.get(&id) {
            Some(object) => Ok(Some(object)),
            None => self.base.resolve(id),
        }
    }

    fn reserve(&mut self) -> ObjectId {
        let n = match self.next {
            Some(n) => {
                self.next = n.checked_add(1);
                n
            }
            // There's one free, as no base holds every number: an object at each would take
            // more than 700 GB.
            None => (self.free_after(self.last))
                .or_else(|| self.free_after(0))
                .unwrap_or(1),
        };
        self.last = n;
        ObjectId::new(n, 0)
    }

    fn put(&mut self, id: ObjectId, object: Object) {
        if let Some(next) = self.next
            && id.number >= next
        {
            self.next = id.number.checked_add(1);
        }
        self.puts.insert(id, object);
    }
}

/// An overlay's streams, read as a [`Resolve`] over a base that gives its own: so a reader of
/// streams reads what's put, a made appearance's resources say, beside the file's. A number
/// the overlay holds nothing at is the base's, as [`Streams`] for it gives that. What's put
/// there is never passed to the base, whose stream at that number may be another by now:
///
/// - A stream whose data is held in memory and whose dictionary names no filter (no `/Filter`,
///   or a `null` or an empty array) is that data, and past `limit` [`Why::Limit`].
/// - One that names a filter is [`Why::Filter`], which a reader goes without, telling it
///   ([`Unreadable::goes_without`]): the overlay decodes no filter, as the crate takes no
///   filter's backend.
/// - One whose data isn't held in memory (a stream of a file's copied and put, its data a span
///   of that file) is [`Why::Detached`], as a document alone says of one.
/// - What's put and is no stream is [`Why::Damaged`], as a reading says of what isn't a stream.
///
/// [`Streams::decoded_standard`] is [`Streams::decoded`]'s, no filter left, for what's put.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_objects::store::{ObjectStore, Overlay, Stored};
/// use pdf_objects::{Object, ObjectId, Stream, Streams, Unreadable, Why, WithStreams, dict};
///
/// // A file whose stream 1 its reader can't decode.
/// let file = BTreeMap::from([(ObjectId::new(1, 0), Object::from(Stream::new(dict! {}, vec![])))]);
/// let base = WithStreams::new(&file, |id: ObjectId, _: usize| {
///     Err(Unreadable::new(id, Why::Locked, "behind a password"))
/// });
/// let mut overlay = Overlay::new(base, 1);
/// let plain = overlay.add(Object::from(Stream::new(dict! {}, b"0 0 m".to_vec())));
/// let deflated = dict! { "Filter" => Object::name("FlateDecode") };
/// let filtered = overlay.add(Object::from(Stream::new(deflated, vec![0x78, 0x9c])));
/// let streams = Stored::new(&overlay);
/// assert_eq!(&*streams.decoded(plain, 64).unwrap(), b"0 0 m");
/// assert_eq!(streams.decoded(plain, 4).unwrap_err().why, Why::Limit);
/// assert_eq!(streams.decoded(filtered, 64).unwrap_err().why, Why::Filter);
/// assert_eq!(streams.decoded(ObjectId::new(1, 0), 64).unwrap_err().why, Why::Locked);
/// ```
impl<'o, O: Resolve<'o> + Streams> Streams for Stored<'_, Overlay<'o, O>> {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        match self.store.puts.get(&id) {
            Some(object) => put_data(id, object, limit).map(Cow::Borrowed),
            None => self.store.base.decoded(id, limit),
        }
    }

    fn decoded_standard(
        &self,
        id: ObjectId,
        limit: usize,
    ) -> Result<DecodedStream<'_>, Unreadable> {
        match self.store.puts.get(&id) {
            Some(object) => put_data(id, object, limit)
                .map(|data| DecodedStream::new(Cow::Borrowed(data), None)),
            None => self.store.base.decoded_standard(id, limit),
        }
    }
}

/// The data of `object`, put at `id`, as [`Streams`] for an overlay gives it: its bytes where
/// it's a stream that holds them and names no filter, within `limit`.
fn put_data(id: ObjectId, object: &Object, limit: usize) -> Result<&[u8], Unreadable> {
    let Some(stream) = object.as_stream() else {
        return Err(Unreadable::new(
            id,
            Why::Damaged,
            format!("{id} R isn't a stream"),
        ));
    };
    let filtered = match stream.dict.get(b"Filter").map(Object::value) {
        None | Some(Value::Null) => false,
        Some(Value::Array(filters)) => !filters.is_empty(),
        Some(_) => true,
    };
    if filtered {
        return Err(Unreadable::new(
            id,
            Why::Filter,
            format!("{id} R names a filter, and what's put is decoded through none"),
        ));
    }
    let Some(data) = stream.data.bytes() else {
        return Err(Unreadable::new(
            id,
            Why::Detached,
            format!("{id} R's data isn't held in memory"),
        ));
    };
    if data.len() > limit {
        return Err(Unreadable::new(
            id,
            Why::Limit,
            format!("{id} R's data is past the limit of {limit} bytes"),
        ));
    }
    Ok(data)
}

impl<O> fmt::Debug for Overlay<'_, O> {
    /// How many objects are put and the next number, never an object or the base (the
    /// bounded-output rule).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Overlay")
            .field("puts", &self.puts.len())
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
