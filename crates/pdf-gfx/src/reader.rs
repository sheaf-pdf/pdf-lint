//! Zero-I/O reads of the file's objects over [`Resolve`], each through
//! `pdf_objects::access`.

use std::borrow::Cow;
use std::cell::RefCell;

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink, map_sink};
use pdf_objects::limits::HOPS;
use pdf_objects::object::{Stream, Value};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Unreadable};

use crate::fault::Fault;

/// `access`' `fault` as the crate tells it, where it tells it: an object the
/// file damaged as [`Fault::Damaged`], at the object, as every read of the
/// crate tells one. Every read of the crate tells `access`' faults through it.
///
/// The rest are told nothing, each read as PDFium's getter reads it, which
/// says nothing of it either: a reference to a reference, which a getter
/// reads as none, and a loop of references, which names no object, are each
/// read as a reference to no object is, which the crate doesn't tell; a value
/// of another type than the read's, a number out of range and a stream read
/// as a dictionary are read as the getter's default, or as what it reads of
/// them.
pub(crate) fn told(fault: access::Fault) -> Option<(Place, Fault)> {
    match fault {
        access::Fault::Damaged { id } => Some((Place::new(Some(id), None), Fault::Damaged { id })),
        access::Fault::Chained { .. }
        | access::Fault::Loop { .. }
        | access::Fault::WrongType
        | access::Fault::OutOfRange
        | access::Fault::StreamAsDict => None,
        // A kind `access` gains is told nowhere until it's placed above, which
        // the test over every kind asks for.
        _ => None,
    }
}

/// The crate's reader of the file's objects over `O: Resolve`, each read one
/// of `pdf_objects::access`' accessors: under [`Rules::Pdfium`] for what the
/// interpreter reads, which reads as PDFium's getters do (`GetDirect`,
/// `GetDict`, `GetArray`, `GetNumber`, `GetInteger`, `GetString`), and under
/// the caller's rules where a caller gives them ([`FormHeader`]). An object
/// the file damaged (`Why::Damaged`) is none and told to the `Sink<Fault>`
/// ([`told`]); one that doesn't read for the caller's reason (`Why::Locked`,
/// `Why::Bounds`, `Why::Capped`, `Why::Source`, `Why::Detached`) is none too,
/// and the reading's failure ([`ObjReader::take_failure`]), as the read
/// triage has it ([`Unreadable::triage`]).
///
/// [`FormHeader`]: crate::FormHeader
pub(crate) struct ObjReader<'c, O, S: ?Sized> {
    pub(crate) objects: O,
    sink: RefCell<&'c mut S>,
    failed: RefCell<Option<Unreadable>>,
}

impl<'c, O, S: Sink<Fault> + ?Sized> ObjReader<'c, O, S> {
    pub(crate) fn new(objects: O, sink: &'c mut S) -> Self {
        Self {
            objects,
            sink: RefCell::new(sink),
            failed: RefCell::new(None),
        }
    }

    pub(crate) fn sink_wants(&self) -> bool {
        self.sink.borrow().wants() && self.failed.borrow().is_none()
    }

    pub(crate) fn emit_place(&self, place: Place, fault: Fault) {
        let mut sink = self.sink.borrow_mut();
        if sink.wants() && self.failed.borrow().is_none() {
            sink.fault(place, fault);
        }
    }

    pub(crate) fn take_failure(&self) -> Option<Unreadable> {
        self.failed.borrow_mut().take()
    }

    fn fail(&self, unreadable: Unreadable) {
        self.failed.borrow_mut().get_or_insert(unreadable);
    }
}

impl<'o, O: Resolve<'o>, S: Sink<Fault> + ?Sized> ObjReader<'_, O, S> {
    /// What `read`, a read of `access`', gives of the reader's objects, its
    /// faults told as the crate's ([`told`]), and nothing once the reading has
    /// failed: none where it doesn't read, which is the reading's failure
    /// ([`ObjReader::take_failure`]).
    pub(crate) fn read<T>(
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
            let mut telling = map_sink(&mut **sink, |_, fault| {
                if failed.borrow().is_some() {
                    return None;
                }
                told(fault)
            });
            read(objects, &mut telling)
        };
        read.unwrap_or_else(|unreadable| {
            self.fail(unreadable);
            None
        })
    }

    /// What `read`, a read of `access`', gives of the reader's objects, told
    /// nothing and failing nothing: none where anything on its way doesn't
    /// read, for any reason. Quiet on purpose, for what only drawing reads
    /// (a soft mask's `/BC` and `/TR`): what an interpretation returns, tells
    /// and fails with never rests on a key only drawing reads, so a caller
    /// that draws nothing reads a page alike whatever these are.
    pub(crate) fn quiet<T>(
        &self,
        read: impl FnOnce(&dyn Resolve<'o>, &mut ()) -> Result<Option<T>, Unreadable>,
    ) -> Option<T> {
        let objects: &dyn Resolve<'o> = &self.objects;
        // Quiet on purpose, as the doc says.
        read(objects, &mut ()).ok().flatten()
    }

    /// Object `id`, one reference: none where it isn't there, or where it
    /// doesn't read ([`ObjReader::read`]).
    pub(crate) fn resolve(&self, id: ObjectId) -> Option<&'o Object> {
        self.read(|objects, sink| access::resolve_with(objects, id, None, None, sink))
    }

    /// `dict`'s `key` as PDFium's `GetDirectObjectFor` reaches it: through one
    /// reference, where that names another reference the second reference,
    /// held as PDFium holds it, which every getter reads as no value
    /// ([`access::entry_for_with`]). A `null` is kept as what it is.
    pub(crate) fn entry(&self, dict: &'o Dict, key: &[u8]) -> Option<&'o Object> {
        self.read(|objects, sink| {
            access::entry_for_with(objects, dict, None, key, Rules::Pdfium, HOPS, sink)
        })
        .map(|reached| reached.object)
    }

    /// `value` followed through one reference and no further, as PDFium's
    /// scalar getters follow it ([`access::direct_with`]): none where that
    /// names a reference.
    pub(crate) fn seen(&self, value: &'o Object) -> Option<&'o Object> {
        self.read(|objects, sink| access::direct_with(objects, value, None, sink))
            .map(|reached| reached.object)
    }

    /// The dictionary of `value`, a stream's included, through two references
    /// at most, as PDFium's `GetDict` reads a value's direct object
    /// ([`access::dict_of_with`]).
    pub(crate) fn dict_of(&self, value: &'o Object) -> Option<&'o Dict> {
        self.read(|objects, sink| {
            access::dict_of_with(objects, value, None, Rules::Pdfium, HOPS, sink)
        })
        .map(|(dict, _)| dict)
    }

    /// [`ObjReader::dict_of`] of `dict`'s `key`, PDFium's `GetDictFor`.
    pub(crate) fn dict_for(&self, dict: &'o Dict, key: &[u8]) -> Option<&'o Dict> {
        self.dict_of(dict.get(key)?)
    }

    /// The array `value` is, through one reference, as PDFium's `GetArrayFor`
    /// and `GetArrayAt` read one ([`access::array_of_with`]).
    pub(crate) fn array_of(&self, value: &'o Object) -> Option<&'o [Object]> {
        self.read(|objects, sink| {
            access::array_of_with(objects, value, None, Rules::Pdfium, HOPS, sink)
        })
        .map(|(items, _, _)| items)
    }

    /// [`ObjReader::array_of`] of `dict`'s `key`, PDFium's `GetArrayFor`.
    pub(crate) fn array_for(&self, dict: &'o Dict, key: &[u8]) -> Option<&'o [Object]> {
        self.array_of(dict.get(key)?)
    }

    /// `value` as a number, as PDFium's `GetNumber` reads an entry's value
    /// ([`access::f32_of_with`]): through one reference, and 0 for what's no
    /// number, a reference to nothing and one to a reference.
    pub(crate) fn float_of(&self, value: &'o Object) -> f32 {
        self.read(|objects, sink| {
            access::f32_of_with(objects, value, None, Rules::Pdfium, HOPS, sink)
        })
        .unwrap_or(0.0)
    }

    /// [`ObjReader::float_of`] of `array`'s element `i`, as PDFium's
    /// `GetFloatAt`: 0 past its end.
    pub(crate) fn float_at(&self, array: &'o [Object], i: usize) -> f32 {
        array.get(i).map_or(0.0, |value| self.float_of(value))
    }

    /// `value` as an integer, as PDFium's `GetInteger` reads an entry's value
    /// ([`access::integer_of_with`]): through one reference, a real cut toward
    /// 0, `true` 1, and 0 for anything else, a reference to nothing and one to
    /// a reference.
    pub(crate) fn integer_of(&self, value: &'o Object) -> i32 {
        self.read(|objects, sink| {
            access::integer_of_with(objects, value, None, Rules::Pdfium, HOPS, sink)
        })
        .unwrap_or(0)
    }

    /// `dict`'s `key` as an integer, as PDFium's `GetIntegerFor` reads it
    /// ([`access::integer_for_with`]): `absent` where it has no such key.
    pub(crate) fn integer_for(&self, dict: &'o Dict, key: &[u8], absent: i32) -> i32 {
        self.read(|objects, sink| {
            access::integer_for_with(objects, dict, None, key, absent, Rules::Pdfium, HOPS, sink)
                .map(Some)
        })
        .unwrap_or(absent)
    }

    /// `dict`'s `key` as a boolean, as PDFium's `GetBooleanFor` reads it
    /// ([`access::bool_for_with`]): one written in place, and none for
    /// anything else.
    pub(crate) fn bool_for(&self, dict: &'o Dict, key: &[u8]) -> Option<bool> {
        self.read(|objects, sink| {
            access::bool_for_with(objects, dict, None, key, Rules::Pdfium, HOPS, sink)
        })
    }

    /// `value`'s text, as PDFium's `GetString` reads an entry's value
    /// ([`access::byte_string_of_with`]): a name's or a string's bytes, a
    /// number's or a boolean's text as PDFium writes it, through one
    /// reference; none for anything else.
    pub(crate) fn byte_string_of(&self, value: &'o Object) -> Option<Cow<'o, [u8]>> {
        self.read(|objects, sink| {
            access::byte_string_of_with(objects, value, None, Rules::Pdfium, HOPS, sink)
        })
    }

    /// [`ObjReader::byte_string_of`] of `dict`'s `key`, PDFium's
    /// `GetByteStringFor`.
    pub(crate) fn byte_string_for(&self, dict: &'o Dict, key: &[u8]) -> Option<Cow<'o, [u8]>> {
        self.byte_string_of(dict.get(key)?)
    }

    /// [`ObjReader::byte_string_of`] of `array`'s element `i`, as PDFium's
    /// `GetByteStringAt`: empty where there's none.
    pub(crate) fn byte_string_at(&self, array: &'o [Object], i: usize) -> Cow<'o, [u8]> {
        array
            .get(i)
            .and_then(|value| self.byte_string_of(value))
            .unwrap_or_default()
    }

    /// The stream `value` names through one reference, with its number, as
    /// PDFium's `GetStreamFor` reads one ([`access::stream_of_with`]).
    pub(crate) fn stream_of(&self, value: &'o Object) -> Option<(ObjectId, &'o Stream)> {
        self.read(|objects, sink| {
            access::stream_of_with(objects, value, None, Rules::Pdfium, HOPS, sink)
        })
    }
}

/// `object` as PDFium's `ToDictionary` takes it: a dictionary, and not a
/// stream's.
pub(crate) fn plain_dict(object: &Object) -> Option<&Dict> {
    match object.value() {
        Value::Dict(dict) => Some(dict),
        _ => None,
    }
}
