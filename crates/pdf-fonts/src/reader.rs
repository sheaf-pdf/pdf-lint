//! What a font's reading goes through for what it reads of the file: objects and
//! streams, each with its reference followed, what doesn't read kept for the
//! reading's end, and faults told.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};

use pdf_content_streams::{ErrorKind, Operation, ResCx, operations};
use pdf_objects::access::{self, Reached};
use pdf_objects::fault::{Place, Sink, map_sink};
use pdf_objects::limits::{Budget, HOPS};
use pdf_objects::object::{Stream, Value};
use pdf_objects::{Dict, Object, ObjectId, Resolve, Rules, Streams, Unreadable, Why};

use crate::limits::{Caps, past};
use crate::{Error, Fault};

/// What a fault of `pdf_objects::access` is told as here, where a read of a font's
/// entry or of an element of one meets it: a damaged object as [`Fault::Damaged`], in
/// it; a reference to a reference, which PDFium's rules don't follow, as
/// [`Fault::Chained`], in the object the second reference names; and a loop of
/// references as [`Fault::ReferenceLoop`], at the reference met again. A value of
/// another type than the read's, a number out of range and a stream read as a
/// dictionary are told as nothing: the reader tells its own fault of what it read,
/// at its own place, where there's one. Every read of the crate tells `access`'
/// faults through it.
pub(crate) fn told(at: Place, fault: access::Fault) -> Option<(Place, Fault)> {
    match fault {
        access::Fault::Damaged { id } => Some((Place::new(Some(id), None), Fault::Damaged { id })),
        access::Fault::Chained { id } => Some((Place::new(Some(id), None), Fault::Chained)),
        access::Fault::Loop { id } => Some((at, Fault::ReferenceLoop { id })),
        access::Fault::WrongType | access::Fault::OutOfRange | access::Fault::StreamAsDict => None,
        // A kind `access` gains is told nowhere until it's placed above, which the
        // test over every kind asks for.
        _ => None,
    }
}

/// One font's reading: its objects, the rules it reads them by, its constants and
/// its sink, the first object that didn't read for a reason that's the caller's to
/// know, and whether what it spent of its budget cut what it read.
///
/// Where something fails to read the reading goes on as if it weren't there, and
/// its failure is what the reading comes to in the end ([`Reader::failure`]), so
/// that one path through it does for both, and whatever a reading of the same
/// objects comes to it comes to by the same steps. Nothing is told after it: what
/// would be is of a font without what didn't read, and every stream after it, which
/// is no font of the file's, and the failure is the whole answer.
///
/// What it reads of the file it reads through `pdf_objects::access`, by its rules:
/// under ISO 32000-2's, each value through its chain of references (7.3.10), as far
/// as [`HOPS`], and of the type ISO 32000-2 gives it; under PDFium's, as the getter
/// PDFium reads it with reads it.
pub(crate) struct Reader<'c, O, S: ?Sized> {
    objects: O,
    pub(crate) rules: Rules,
    pub(crate) caps: &'c Caps,
    sink: RefCell<&'c mut S>,
    failed: RefCell<Option<Unreadable>>,
    cut: Cell<bool>,
}

impl<'c, O, S: Sink<Fault> + ?Sized> Reader<'c, O, S> {
    pub(crate) fn new(
        objects: O,
        rules: Rules,
        caps: &'c Caps,
        sink: &'c mut S,
    ) -> Reader<'c, O, S> {
        Reader {
            objects,
            rules,
            caps,
            sink: RefCell::new(sink),
            failed: RefCell::new(None),
            cut: Cell::new(false),
        }
    }

    /// `fault`, in `object` where that's said, at where `value` was written where
    /// there's one.
    pub(crate) fn tell(&self, object: Option<ObjectId>, value: Option<&Object>, fault: Fault) {
        self.tell_with(object, value, || fault);
    }

    /// [`Reader::tell`] of what `fault` gives, which is asked only where the sink
    /// wants faults: for a fault whose kind takes a look-up to pick. Nothing once
    /// the reading has failed.
    pub(crate) fn tell_with(
        &self,
        object: Option<ObjectId>,
        value: Option<&Object>,
        fault: impl FnOnce() -> Fault,
    ) {
        let mut sink = self.sink.borrow_mut();
        if sink.wants() && self.failed.borrow().is_none() {
            let at = value.and_then(Object::at);
            sink.fault(Place::new(object, at), fault());
        }
    }

    /// The first failure it met, for the end of a reading.
    pub(crate) fn failure(&self) -> Option<Unreadable> {
        self.failed.borrow_mut().take()
    }

    fn fail(&self, unreadable: Unreadable) {
        self.failed.borrow_mut().get_or_insert(unreadable);
    }
}

impl<'o, O: Resolve<'o> + Streams, S: Sink<Fault> + ?Sized> Reader<'_, O, S> {
    /// What `read`, a read of `access`', gives of the reader's objects, its faults
    /// told as the crate's ([`told`]), and nothing once the reading has failed: none
    /// where it doesn't read, which is the reading's failure ([`Reader::failure`]).
    fn read<T>(
        &self,
        read: impl FnOnce(
            &dyn Resolve<'o>,
            &mut dyn Sink<access::Fault>,
        ) -> Result<Option<T>, Unreadable>,
    ) -> Option<T> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let failed = &self.failed;
        let read = {
            let mut sink = self.sink.borrow_mut();
            let mut telling = map_sink(&mut **sink, |at, fault| {
                if failed.borrow().is_some() {
                    return None;
                }
                told(at, fault)
            });
            read(objects, &mut telling)
        };
        read.unwrap_or_else(|unreadable| {
            self.fail(unreadable);
            None
        })
    }

    /// `value` reached as PDFium's `GetDirect` reaches it under PDFium's rules, one
    /// reference followed, which a reference to a reference leaves at that reference
    /// (none where it names nothing, or what the file damaged, told
    /// [`Fault::Damaged`]); and under ISO 32000-2's, through its chain of references
    /// (none where it names nothing, a damaged object, or a loop, told
    /// [`Fault::ReferenceLoop`]). A `null` is kept as what it is.
    pub(crate) fn hop(&self, value: &'o Object) -> Option<&'o Object> {
        if self.rules == Rules::Iso {
            return self
                .read(|objects, sink| access::follow_with(objects, value, None, HOPS, sink))
                .map(|reached| reached.object);
        }
        match value.as_reference() {
            Some(id) => {
                self.read(|objects, sink| access::resolve_with(objects, id, None, value.at(), sink))
            }
            None => Some(value),
        }
    }

    /// `value` as a number's accessor sees it: under PDFium's rules as its getters
    /// (`GetInteger`, `GetNumber`) see it, a reference followed once, and no further,
    /// one to a reference being none and told ([`Fault::Chained`]),
    /// as [`access::direct_with`] reads it; under ISO 32000-2's, through its chain of
    /// references, a `null` none.
    fn seen(&self, value: &'o Object) -> Option<&'o Object> {
        self.read(|objects, sink| {
            let reached: Result<Option<Reached<'o>>, Unreadable> = if self.rules == Rules::Iso {
                access::follow_non_null_with(objects, value, None, HOPS, sink)
            } else {
                access::direct_with(objects, value, None, sink)
            };
            reached
        })
        .map(|reached| reached.object)
    }

    /// What a font reads of `value` as an integer, told where it's no number, and in
    /// `object` where that's said.
    pub(crate) fn integer(&self, value: &'o Object, object: Option<ObjectId>) -> i32 {
        self.integer_telling(value, object, Fault::NotANumber)
    }

    /// [`Reader::integer`], `fault` what's told where it's no number.
    pub(crate) fn integer_telling(
        &self,
        value: &'o Object,
        object: Option<ObjectId>,
        fault: Fault,
    ) -> i32 {
        let (integer, number) = self.integer_and_whether_a_number(value);
        if !number {
            self.tell(object, Some(value), fault);
        }
        integer
    }

    /// [`Reader::integer`] of `value`, and whether that's a number. Under PDFium's
    /// rules it's what PDFium's integer accessor reads ([`access::pdfium_integer_of`]),
    /// of what's no number too; under ISO 32000-2's, a number held as PDFium holds it,
    /// and 0 for what's no number. Whether a number is the integer ISO 32000-2 gives
    /// for a key is the type of the key's value, which isn't the font's to say.
    pub(crate) fn integer_and_whether_a_number(&self, value: &'o Object) -> (i32, bool) {
        let seen = self.seen(value);
        let number = seen.and_then(Object::as_number).is_some();
        let integer = match seen {
            Some(seen) if number || self.rules != Rules::Iso => access::pdfium_integer_of(seen),
            _ => 0,
        };
        (integer, number)
    }

    /// What a font reads of `value` as a number: under PDFium's rules what its float
    /// accessor reads ([`access::pdfium_float_of`]), under ISO 32000-2's a number held
    /// as PDFium holds it, 0 for what's no number, told as being in `object`.
    pub(crate) fn float(&self, value: &'o Object, object: Option<ObjectId>) -> f32 {
        let seen = self.seen(value);
        if seen.and_then(Object::as_number).is_none() {
            self.tell(object, Some(value), Fault::NotANumber);
        }
        seen.map_or(0.0, access::pdfium_float_of)
    }

    /// [`Reader::integer`] of `dict`'s `key`, as PDFium's `GetIntegerFor`: `absent`
    /// where it has no such key, whatever the key holds being read otherwise.
    pub(crate) fn integer_for(
        &self,
        dict: &'o Dict,
        key: &[u8],
        absent: i32,
        object: Option<ObjectId>,
    ) -> i32 {
        dict.get(key)
            .map_or(absent, |value| self.integer(value, object))
    }

    /// Reads `dict`'s `key` as an integer without reporting any faults or reader
    /// failures, for auxiliary style hints that PDFium's font loader does not inspect:
    /// an integer as the reading's rules read one ([`access::integer_for_with`]),
    /// `absent` where it has no such key, and `absent` unsaid too where an object on
    /// the way doesn't read, for any reason. Quiet on purpose: what a font reads as,
    /// tells and fails with never rests on a hint PDFium's loader doesn't read.
    pub(crate) fn quiet_integer_for(&self, dict: &'o Dict, key: &[u8], absent: i32) -> i32 {
        let objects: &dyn Resolve<'o> = &self.objects;
        // Quiet on purpose, as the doc says: none of its faults told, and a failure
        // read as `absent`.
        access::integer_for_with(objects, dict, None, key, absent, self.rules, HOPS, &mut ())
            .ok()
            .unwrap_or(absent)
    }

    /// [`Reader::integer`] of `array`'s element `i`, as PDFium's `GetIntegerAt`: 0
    /// past its end.
    pub(crate) fn integer_at(
        &self,
        array: &'o [Object],
        i: usize,
        object: Option<ObjectId>,
    ) -> i32 {
        array.get(i).map_or(0, |value| self.integer(value, object))
    }

    /// [`Reader::float`] of `array`'s element `i`, as PDFium's `GetFloatAt`: 0 past
    /// its end.
    pub(crate) fn float_at(&self, array: &'o [Object], i: usize, object: Option<ObjectId>) -> f32 {
        array.get(i).map_or(0.0, |value| self.float(value, object))
    }

    /// The name `dict`'s `key` is: under PDFium's rules the bytes its
    /// `GetByteStringFor` reads ([`access::byte_string_for_with`]), a string's
    /// too and a number's text as PDFium writes it; under ISO 32000-2's a name's
    /// ([`access::name_for_with`]).
    pub(crate) fn name(&self, dict: &'o Dict, key: &[u8]) -> Option<Cow<'o, [u8]>> {
        self.read(|objects, sink| match self.rules == Rules::Iso {
            true => Ok(
                access::name_for_with(objects, dict, None, key, Rules::Iso, HOPS, sink)?
                    .map(Cow::Borrowed),
            ),
            false => access::byte_string_for_with(objects, dict, None, key, self.rules, HOPS, sink),
        })
    }

    /// The string `dict`'s `key` is: under PDFium's rules the bytes its
    /// `GetByteStringFor` reads, as [`Reader::name`]'s; under ISO 32000-2's a
    /// string's ([`access::string_for_with`]).
    pub(crate) fn string(&self, dict: &'o Dict, key: &[u8]) -> Option<Cow<'o, [u8]>> {
        self.read(|objects, sink| match self.rules == Rules::Iso {
            true => Ok(
                access::string_for_with(objects, dict, None, key, Rules::Iso, HOPS, sink)?
                    .map(Cow::Borrowed),
            ),
            false => access::byte_string_for_with(objects, dict, None, key, self.rules, HOPS, sink),
        })
    }

    /// The bytes of `array`'s element `i` ([`access::byte_string_of_with`]): under
    /// PDFium's rules what its `GetByteStringAt` reads, a name's or a string's, `true`
    /// or `false`, a number as PDFium writes it, each through a reference once and no
    /// further; under ISO 32000-2's a name's or a string's, through its chain of
    /// references. None of anything else, or past its end.
    pub(crate) fn byte_string_at(&self, array: &'o [Object], i: usize) -> Vec<u8> {
        let Some(value) = array.get(i) else {
            return Vec::new();
        };
        self.read(|objects, sink| {
            access::byte_string_of_with(objects, value, None, self.rules, HOPS, sink)
        })
        .map(Cow::into_owned)
        .unwrap_or_default()
    }

    /// The dictionary `value` is ([`access::dict_of_with`]): under PDFium's rules as
    /// its `GetDict` of a value's direct object reads it, a stream's among them, its
    /// reference followed, and one more where that's to a reference, told
    /// [`Fault::Chained`]; under ISO 32000-2's a dictionary, through its chain of
    /// references.
    pub(crate) fn dict_of_value(&self, value: &'o Object) -> Option<&'o Dict> {
        self.read(|objects, sink| {
            access::dict_of_with(objects, value, None, self.rules, HOPS, sink)
        })
        .map(|(dict, _)| dict)
    }

    /// The dictionary `dict`'s `key` is ([`Reader::dict_of_value`]), as PDFium's
    /// `GetDictFor`.
    pub(crate) fn dict(&self, dict: &'o Dict, key: &[u8]) -> Option<&'o Dict> {
        self.dict_of_value(dict.get(key)?)
    }

    /// The dictionary element `value` of an array is: under PDFium's rules as its
    /// `GetDictAt` reads it, a stream's among them, its reference followed, and no
    /// further ([`access::own_dict`]); under ISO 32000-2's as
    /// [`Reader::dict_of_value`] reads it.
    pub(crate) fn dict_at(&self, value: &'o Object) -> Option<&'o Dict> {
        match self.rules == Rules::Iso {
            true => self.dict_of_value(value),
            false => access::own_dict(self.hop(value)?),
        }
    }

    /// The array `value` is ([`access::array_of_with`]): under PDFium's rules as its
    /// `GetArrayFor` reads it, its reference followed, and no further, one to a
    /// reference told [`Fault::Chained`]; under ISO 32000-2's through its chain of
    /// references.
    pub(crate) fn array(&self, value: &'o Object) -> Option<&'o [Object]> {
        self.read(|objects, sink| {
            access::array_of_with(objects, value, None, self.rules, HOPS, sink)
        })
        .map(|(array, _, _)| array)
    }

    /// The array `dict`'s `key` is ([`Reader::array`]).
    pub(crate) fn array_for(&self, dict: &'o Dict, key: &[u8]) -> Option<&'o [Object]> {
        self.array(dict.get(key)?)
    }

    /// The stream `value` refers to, with its own number, which is what its data is
    /// asked for by ([`access::stream_of_with`]): under PDFium's rules as its
    /// `GetStreamFor` reads it, one reference followed, one to a reference told
    /// [`Fault::Chained`]; under ISO 32000-2's through its chain of references. None
    /// where it's anything else.
    pub(crate) fn stream_of(&self, value: &'o Object) -> Option<(ObjectId, &'o Stream)> {
        self.stream_by(value, self.rules)
    }

    /// [`Reader::stream_of`] by `rules`, whatever the reader's: for a key PDFium never
    /// reads, which is read by ISO 32000-2's rules under either.
    pub(crate) fn stream_by(
        &self,
        value: &'o Object,
        rules: Rules,
    ) -> Option<(ObjectId, &'o Stream)> {
        self.read(|objects, sink| access::stream_of_with(objects, value, None, rules, HOPS, sink))
    }

    /// The content of the stream `value` refers to ([`Reader::stream_of`]),
    /// decompressed within `budget`, charged to it ([`Reader::charged`]): None where
    /// it isn't a stream, or doesn't read.
    pub(crate) fn decompressed(
        &self,
        value: &'o Object,
        budget: &mut Budget,
    ) -> Result<Option<Vec<u8>>, Error> {
        match self.stream_of(value) {
            Some((id, _)) => self.charged(id, budget),
            None => Ok(None),
        }
    }

    /// The content of stream `id`, its own number, decompressed within `budget`'s
    /// stream limit ([`Budget::stream_limit`]) and charged to its memory: every
    /// stream a font reads goes through here. None where the file broke it, as the use
    /// rule for stream data has it ([`Unreadable::goes_without`]): its decode fails
    /// before it gives a byte, or it isn't there ([`Why::Damaged`]), or its filters are
    /// ones the reader doesn't decode ([`Why::Filter`]), what the font makes of having
    /// none being what's told. Past the limit ([`Why::Limit`]), whatever gave it, the
    /// budget's running out where what's left of its memory was the lesser, else the
    /// stream past its `stream_bytes` alone ([`limits::past`](crate::limits::past)).
    /// None too where it doesn't read for a reason that's the caller's, past a cap of
    /// what gives it ([`Why::Bounds`], [`Why::Capped`]) among them, which is the
    /// reading's failure, as an object's is ([`Reader::failure`]).
    pub(crate) fn charged(
        &self,
        id: ObjectId,
        budget: &mut Budget,
    ) -> Result<Option<Vec<u8>>, Error> {
        // What's read after a failure counts for nothing: it needn't be decoded.
        if self.failed.borrow().is_some() {
            return Ok(None);
        }
        let limit = budget.stream_limit();
        match self.objects.decoded(id, limit) {
            // What gave it is distrusted: past the limit is past it.
            Ok(data) if data.len() > limit => Err(past(budget, id, None)),
            Ok(data) => {
                budget.charge_memory(data.len())?;
                Ok(Some(data.into_owned()))
            }
            Err(unreadable) if unreadable.why == Why::Limit => {
                Err(past(budget, id, Some(unreadable)))
            }
            Err(unreadable) if unreadable.goes_without() => Ok(None),
            Err(unreadable) => {
                self.fail(unreadable);
                Ok(None)
            }
        }
    }
}

impl<O, S: ?Sized> Reader<'_, O, S> {
    /// Whether the budget it was read within ran out before something it read was
    /// read whole: a Type 1 program refused past its work, or a CMap or a CharProc
    /// lexed no further. What it read is then what that budget allowed, and isn't
    /// kept as the font's own ([`Fonts`](crate::Fonts)).
    pub(crate) fn cut(&self) -> bool {
        self.cut.get()
    }

    /// Says what it read was cut by its budget ([`Reader::cut`]).
    pub(crate) fn cut_by_budget(&self) {
        self.cut.set(true);
    }

    /// `data`, a CMap's or a CharProc's content, lexed with no resources, each
    /// operation handed to `each` in order as far as it lexes, spending `budget` as
    /// content's lexing does (pdf-content-streams'), which holds it while it lexes
    /// and gives it back. Where the budget stopped the lexing, finding an inline
    /// image's end past what's left of its work ([`ErrorKind::ImageEnds`]) or an
    /// inline image's data past its `stream_bytes` ([`ErrorKind::InlineImageSize`]),
    /// or sized an inline image's space short of what it holds
    /// ([`InlineImage::capped`]), what's read is cut ([`Reader::cut`]).
    ///
    /// [`InlineImage::capped`]: pdf_content_streams::InlineImage::capped
    pub(crate) fn lex(&self, data: &[u8], budget: &mut Budget, mut each: impl FnMut(&Operation)) {
        let none = ResCx::none();
        let mut steps = operations(data, &none, budget.take());
        for operation in &mut steps {
            let operation = match operation {
                Ok(operation) => operation,
                Err(error) => {
                    if matches!(
                        error.kind,
                        ErrorKind::ImageEnds | ErrorKind::InlineImageSize
                    ) {
                        self.cut_by_budget();
                    }
                    break;
                }
            };
            if operation.inline_image().is_some_and(|image| image.capped()) {
                self.cut_by_budget();
            }
            each(&operation);
        }
        *budget = steps.into_budget();
    }
}

/// The dictionary `object` is: no stream's, as PDFium's `ToDictionary`.
pub(crate) fn dict_of(object: &Object) -> Option<&Dict> {
    match object.value() {
        Value::Dict(dict) => Some(dict),
        _ => None,
    }
}
