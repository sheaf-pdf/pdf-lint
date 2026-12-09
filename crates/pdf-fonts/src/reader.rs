//! What a font's reading goes through for what it reads of the file: objects and
//! streams, each with its reference followed, what doesn't read kept for the
//! reading's end, and faults told.

use std::cell::{Cell, RefCell};

use pdf_content_streams::{ErrorKind, Operation, ResCx, operations};
use pdf_objects::access;
use pdf_objects::fault::{Place, Sink, map_sink};
use pdf_objects::limits::Budget;
use pdf_objects::object::{Stream, Value};
use pdf_objects::{Dict, Object, ObjectId, Resolve, Streams, Triage, Unreadable, Why};

use crate::limits::{Caps, past};
use crate::{Error, Fault};

/// One font's reading: its objects, its constants and its sink, the first object
/// that didn't read for a reason that's the caller's to know, and whether what it
/// spent of its budget cut what it read.
///
/// Where something fails to read the reading goes on as if it weren't there, and
/// its failure is what the reading comes to in the end ([`Reader::failure`]), so
/// that one path through it does for both, and whatever a reading of the same
/// objects comes to it comes to by the same steps. Nothing is told after it: what
/// would be is of a font without what didn't read, and every stream after it, which
/// is no font of the file's, and the failure is the whole answer.
pub(crate) struct Reader<'c, O, S: ?Sized> {
    objects: O,
    pub(crate) caps: &'c Caps,
    sink: RefCell<&'c mut S>,
    failed: RefCell<Option<Unreadable>>,
    cut: Cell<bool>,
}

impl<'c, O, S: Sink<Fault> + ?Sized> Reader<'c, O, S> {
    pub(crate) fn new(objects: O, caps: &'c Caps, sink: &'c mut S) -> Reader<'c, O, S> {
        Reader {
            objects,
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
    /// Object `id`, the reader's own read of it, as the read triage has it
    /// ([`Unreadable::triage`]): None where it isn't there; None too where it doesn't
    /// read, told as [`Fault::Damaged`] where that's the file's damage, and otherwise
    /// the reading's failure ([`Reader::failure`]).
    fn resolve(&self, id: ObjectId) -> Option<&'o Object> {
        match self.objects.try_resolve(id).map_err(Unreadable::triage) {
            Ok(found) => found,
            Err(Triage::Damaged(_)) => {
                self.tell(Some(id), None, Fault::Damaged { id });
                None
            }
            Err(Triage::Limit(unreadable) | Triage::Propagate(unreadable)) => {
                self.fail(unreadable);
                None
            }
        }
    }

    /// `value` after one reference: PDFium's `GetDirect`, which is none for a
    /// reference to nothing, and which a reference to a reference leaves at a
    /// reference. It's the reader's own: [`access::direct`] reads a reference to a
    /// reference as none.
    pub(crate) fn hop(&self, value: &'o Object) -> Option<&'o Object> {
        match value.as_reference() {
            Some(id) => self.resolve(id),
            None => Some(value),
        }
    }

    /// `value` as a number's or a string's accessor sees it (`GetInteger`,
    /// `GetNumber`, `GetString`): a reference followed once, and no further, one to
    /// a reference being none and told ([`Fault::Chained`]), as [`access::direct`]
    /// reads it. What it tells is told as the reader tells its own, in the object
    /// that doesn't read, or that holds the second reference, and nothing once the
    /// reading has failed.
    fn seen(&self, value: &'o Object) -> Option<&'o Object> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let failed = &self.failed;
        let mut sink = self.sink.borrow_mut();
        let mut told = map_sink(&mut **sink, |_, fault| {
            if failed.borrow().is_some() {
                return None;
            }
            match fault {
                access::Fault::Damaged { id } => {
                    Some((Place::new(Some(id), None), Fault::Damaged { id }))
                }
                access::Fault::Chained { id } => Some((Place::new(Some(id), None), Fault::Chained)),
                _ => None,
            }
        });
        match access::direct_with(objects, value, None, &mut told) {
            Ok(reached) => reached.map(|reached| reached.object),
            Err(unreadable) => {
                self.fail(unreadable);
                None
            }
        }
    }

    /// What PDFium's integer accessor reads of `value` ([`integer_of`]), told where
    /// it's no number, and in `object` where that's said.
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

    /// [`Reader::integer`] of `value`, and whether that's a number, not what PDFium
    /// reads of what's no number.
    pub(crate) fn integer_and_whether_a_number(&self, value: &'o Object) -> (i32, bool) {
        let seen = self.seen(value);
        (
            seen.map_or(0, integer_of),
            seen.and_then(Object::as_number).is_some(),
        )
    }

    /// What PDFium's float accessor reads of `value` ([`float_of`]), told where it's
    /// no number as being in `object`.
    pub(crate) fn float(&self, value: &'o Object, object: Option<ObjectId>) -> f32 {
        let seen = self.seen(value);
        if seen.and_then(Object::as_number).is_none() {
            self.tell(object, Some(value), Fault::NotANumber);
        }
        seen.map_or(0.0, float_of)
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
    /// what's no number, a reference to a reference, and an object that doesn't read,
    /// for any reason, are `absent` unsaid. Quiet on purpose: what a font reads as,
    /// tells and fails with never rests on a hint PDFium's loader doesn't read.
    pub(crate) fn quiet_integer_for(&self, dict: &'o Dict, key: &[u8], absent: i32) -> i32 {
        let Some(raw) = dict.get(key) else {
            return absent;
        };
        let seen = match raw.as_reference() {
            // Quiet on purpose, as the doc says. A reference to a reference is no
            // number, so it's `absent` too.
            Some(id) => self.objects.try_resolve(id).ok().flatten(),
            None => Some(raw),
        };
        seen.filter(|o| o.as_number().is_some())
            .map_or(absent, integer_of)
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

    /// The bytes of the name or the string `dict`'s `key` is, as PDFium's
    /// `GetByteStringFor`; none of anything else, which it reads as bytes of its
    /// own text, none a font's reader looks for.
    pub(crate) fn byte_string(&self, dict: &'o Dict, key: &[u8]) -> Option<&'o [u8]> {
        let seen = self.seen(dict.get(key)?)?;
        seen.as_name().or_else(|| seen.as_bytes())
    }

    /// The bytes PDFium's `GetByteStringAt` reads of `array`'s element `i`: a name's
    /// or a string's, `true` or `false`, a number as PDFium writes it, each through a
    /// reference once and no further; none of anything else, or past its end.
    pub(crate) fn byte_string_at(&self, array: &'o [Object], i: usize) -> Vec<u8> {
        let Some(seen) = array.get(i).and_then(|value| self.seen(value)) else {
            return Vec::new();
        };
        match seen.value() {
            Value::Bool(true) => b"true".to_vec(),
            Value::Bool(false) => b"false".to_vec(),
            Value::Integer(_) => integer_of(seen).to_string().into_bytes(),
            Value::Real(_) => real_text(float_of(seen)).into_bytes(),
            _ => (seen.as_name().or_else(|| seen.as_bytes()))
                .unwrap_or_default()
                .to_vec(),
        }
    }

    /// The dictionary `value` is, as PDFium's `GetDict` of a value's direct object: a
    /// stream's among them, its reference followed, and one more where that's to a
    /// reference.
    pub(crate) fn dict_of_value(&self, value: &'o Object) -> Option<&'o Dict> {
        let object = self.hop(value)?;
        if let Some(id) = object.as_reference() {
            self.tell(Some(id), None, Fault::Chained);
        }
        own_dict(self.seen(object)?)
    }

    /// The dictionary `dict`'s `key` is ([`Reader::dict_of_value`]), as PDFium's
    /// `GetDictFor`.
    pub(crate) fn dict(&self, dict: &'o Dict, key: &[u8]) -> Option<&'o Dict> {
        self.dict_of_value(dict.get(key)?)
    }

    /// The dictionary element `value` of an array is, as PDFium's `GetDictAt`: a
    /// stream's among them, its reference followed, and no further.
    pub(crate) fn dict_at(&self, value: &'o Object) -> Option<&'o Dict> {
        own_dict(self.hop(value)?)
    }

    /// The array `value` is, as PDFium's `GetArrayFor`: its reference followed, and
    /// no further.
    pub(crate) fn array(&self, value: &'o Object) -> Option<&'o [Object]> {
        let object = self.hop(value)?;
        if let Some(id) = object.as_reference() {
            self.tell(Some(id), None, Fault::Chained);
        }
        object.as_array()
    }

    /// The array `dict`'s `key` is ([`Reader::array`]).
    pub(crate) fn array_for(&self, dict: &'o Dict, key: &[u8]) -> Option<&'o [Object]> {
        self.array(dict.get(key)?)
    }

    /// The stream object `id` is, with its own number, which is what its data is
    /// asked for by; none where it's anything else, a reference among them.
    pub(crate) fn stream(&self, id: ObjectId) -> Option<(ObjectId, &'o Stream)> {
        Some((id, self.resolve(id)?.as_stream()?))
    }

    /// The content of the stream object `id` is, decompressed within `budget`,
    /// charged to it ([`Reader::charged`]): None where it isn't a stream, or doesn't
    /// read.
    pub(crate) fn decompressed(
        &self,
        id: ObjectId,
        budget: &mut Budget,
    ) -> Result<Option<Vec<u8>>, Error> {
        match self.stream(id) {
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
                budget.charge_bytes(data.len())?;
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

/// The dictionary `object` holds: its own, or a stream's, as PDFium's `GetDict`.
fn own_dict(object: &Object) -> Option<&Dict> {
    match object.value() {
        Value::Dict(dict) => Some(dict),
        Value::Stream(stream) => Some(&stream.dict),
        _ => None,
    }
}

/// An integer as PDFium's parser holds it: one with no sign in 32 bits unsigned, a
/// negative one in 32 bits signed, and past those 0. A positive one with a sign is
/// held by the first rule here, as an [`Object`] doesn't keep the sign; PDFium's has
/// only 31 bits.
fn held(n: i64) -> Number32 {
    if let Ok(unsigned) = u32::try_from(n) {
        Number32::Unsigned(unsigned)
    } else if let Ok(signed) = i32::try_from(n) {
        Number32::Signed(signed)
    } else {
        Number32::Unsigned(0)
    }
}

/// An integer as [`held`] holds it.
#[derive(Clone, Copy)]
enum Number32 {
    Unsigned(u32),
    Signed(i32),
}

/// What PDFium's integer accessor reads of `object`, itself no reference: an
/// integer as it holds it, past 31 bits with no sign wrapping to a negative; a real
/// cut from its 32-bit float, saturating; `true` as 1; anything else 0.
pub(crate) fn integer_of(object: &Object) -> i32 {
    match object.value() {
        Value::Integer(n) => match held(*n) {
            Number32::Unsigned(n) => n as i32,
            Number32::Signed(n) => n,
        },
        Value::Real(real) => *real as f32 as i32,
        Value::Bool(true) => 1,
        _ => 0,
    }
}

/// What PDFium's float accessor reads of `object`, itself no reference: a number's
/// 32-bit float, anything else 0, `true` too.
///
/// An [`Object`]'s real is an `f64`, parsed by the reader's rules, where PDFium parses
/// the bytes to a float itself: a real of many digits can round otherwise.
pub(crate) fn float_of(object: &Object) -> f32 {
    match object.value() {
        Value::Integer(n) => match held(*n) {
            Number32::Unsigned(n) => n as f32,
            Number32::Signed(n) => n as f32,
        },
        Value::Real(real) => *real as f32,
        _ => 0.0,
    }
}

/// A 32-bit float as PDFium writes one (`WriteFloat`): the shortest decimal that
/// reads back to it, with no exponent and no 0 before its point (`.5`); `0` for
/// either zero and for no number, and an infinity as the largest float of its sign.
fn real_text(value: f32) -> String {
    if value.is_nan() || value == 0.0 {
        return "0".into();
    }
    let value = match value.is_infinite() {
        true => f32::MAX.copysign(value),
        false => value,
    };
    // Rust's `Display` writes the same shortest digits, with no exponent either.
    let text = value.abs().to_string();
    let digits = text.strip_prefix('0').unwrap_or(&text);
    match value < 0.0 {
        true => format!("-{digits}"),
        false => digits.to_string(),
    }
}
