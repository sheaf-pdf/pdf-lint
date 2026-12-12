//! Internal object-following and typed dictionary-entry helpers.

use std::borrow::Cow;

use pdf_gfx::{Point, Quad, Rect};
use pdf_objects::access;
use pdf_objects::fault::{Place, Sink, map_sink};
use pdf_objects::limits::{Budget, HOPS};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Span, text};
use pdf_semantics::date::Date;
use pdf_semantics::info::Dated;

use crate::error::Error;
use crate::fault::Fault;

/// An object reached through an entry or an element, with the object it was
/// read within.
pub(crate) type EntryAt<'o> = (&'o Object, Option<ObjectId>);

/// Raw 8-float quadrilateral `[x1, y1, x2, y2, x3, y3, x4, y4]` from a
/// `/QuadPoints` array (ISO 32000-2 §12.5.6.10).
///
/// Exhaustive on purpose: a quadrilateral in `/QuadPoints` always holds four
/// `(x, y)` pairs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuadPoints(pub [f32; 8]);

impl QuadPoints {
    /// Returns the four points `(p1, p2, p3, p4)` in the exact order written in
    /// `/QuadPoints`.
    #[must_use]
    pub const fn points(self) -> [Point; 4] {
        let [x1, y1, x2, y2, x3, y3, x4, y4] = self.0;
        [
            Point::new(x1, y1),
            Point::new(x2, y2),
            Point::new(x3, y3),
            Point::new(x4, y4),
        ]
    }

    /// Axis-aligned bounding [`Rect`] enclosing all four points regardless of
    /// whether the writer used Z-order or perimeter order.
    #[must_use]
    pub fn bounds(self) -> Rect {
        let pts = self.points();
        let x0 = pts[0].x.min(pts[1].x).min(pts[2].x).min(pts[3].x);
        let y0 = pts[0].y.min(pts[1].y).min(pts[2].y).min(pts[3].y);
        let x1 = pts[0].x.max(pts[1].x).max(pts[2].x).max(pts[3].x);
        let y1 = pts[0].y.max(pts[1].y).max(pts[2].y).max(pts[3].y);
        Rect::new(x0, y0, x1, y1)
    }

    /// Converts a perimeter-ordered [`Quad`] (`[bottom_left, bottom_right,
    /// top_right, top_left]`) into Z-order `/QuadPoints`
    /// (`[top_left, top_right, bottom_left, bottom_right]`), matching Acrobat
    /// and PDFium's `/QuadPoints` vertex convention and round-tripping through
    /// [`Self::to_quad`] for any non-degenerate convex quad.
    #[must_use]
    pub const fn from_quad(Quad([bl, br, tr, tl]): Quad) -> Self {
        Self([tl.x, tl.y, tr.x, tr.y, bl.x, bl.y, br.x, br.y])
    }

    /// Converts an axis-aligned [`Rect`] into Z-order `/QuadPoints`.
    #[must_use]
    pub const fn from_rect(r: Rect) -> Self {
        Self::from_quad(Quad::from_rect(r))
    }

    /// Converts these points into a perimeter-ordered [`Quad`]
    /// (`[bottom_left, bottom_right, top_right, top_left]`).
    ///
    /// Detects crossed Z-order (`(tl, tr, bl, br)` from ISO 32000-1's diagram,
    /// where segments `p1..p2` and `p3..p4` are parallel and `p2..p3` crosses
    /// the interior) and uncrosses the last two vertices so downstream geometry
    /// receives a non-self-intersecting quad.
    #[must_use]
    pub fn to_quad(self) -> Quad {
        let [p1, p2, p3, p4] = self.points();
        if segments_cross(p1, p4, p2, p3) {
            // Z-order `(tl, tr, bl, br)` -> perimeter `(bl, br, tr, tl)`.
            Quad([p3, p4, p2, p1])
        } else {
            Quad([p1, p2, p3, p4])
        }
    }
}

impl From<Quad> for QuadPoints {
    fn from(q: Quad) -> Self {
        Self::from_quad(q)
    }
}

impl From<Rect> for QuadPoints {
    fn from(r: Rect) -> Self {
        Self::from_rect(r)
    }
}

fn segments_cross(a: Point, b: Point, c: Point, d: Point) -> bool {
    let cross =
        |o: Point, u: Point, v: Point| (u.x - o.x) * (v.y - o.y) - (u.y - o.y) * (v.x - o.x);
    let d1 = cross(a, b, c);
    let d2 = cross(a, b, d);
    let d3 = cross(c, d, a);
    let d4 = cross(c, d, b);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

/// What a fault of `pdf_objects::access` is told as here, where a read of an
/// entry or of an element of one meets it: a damaged object as
/// [`Fault::DamagedObject`], a loop of references as [`Fault::ReferenceLoop`],
/// and a value that is no value of the type read (another type; a reference
/// to a reference, where the rules follow one; an integer past 32 bits; a
/// stream where a dictionary is read) as `wrong`, the reader's own kind of
/// fault for the entry, or nothing where `wrong` is none, the reader telling
/// its own. Every read of the crate tells `access`' faults through it.
pub(crate) fn told(fault: access::Fault, wrong: Option<&Fault>) -> Option<Fault> {
    match fault {
        access::Fault::Damaged { id } => Some(Fault::DamagedObject(id)),
        access::Fault::Loop { .. } => Some(Fault::ReferenceLoop),
        access::Fault::Chained { .. }
        | access::Fault::WrongType
        | access::Fault::OutOfRange
        | access::Fault::StreamAsDict => wrong.cloned(),
        // A kind `access` gains is told nowhere until it's placed above,
        // which the test over every kind asks for.
        _ => None,
    }
}

/// `sink`, told `access`' faults as this crate's ([`told`]), each at the
/// place `access` gives it.
fn telling<S: Sink<Fault> + ?Sized>(
    sink: &mut S,
    wrong: Option<Fault>,
) -> impl Sink<access::Fault> + '_ {
    map_sink(sink, move |at, fault| {
        told(fault, wrong.as_ref()).map(|fault| (at, fault))
    })
}

/// `sink`, told `access`' faults as [`telling`] tells them, but for a
/// reference to a reference, which a dictionary's read by PDFium's rules
/// (`access::dict_for_with`, as `GetDictFor` reads it) follows once more and
/// reads on from: where it's met, its place is kept in `chained`, for the
/// reader to tell as its own wrong type only where no dictionary was read.
fn telling_unchained<'s, S: Sink<Fault> + ?Sized>(
    sink: &'s mut S,
    wrong: Fault,
    chained: &'s mut Option<Place>,
) -> impl Sink<access::Fault> + 's {
    map_sink(sink, move |at, fault| match fault {
        access::Fault::Chained { .. } => {
            *chained = Some(at);
            None
        }
        fault => told(fault, Some(&wrong)).map(|fault| (at, fault)),
    })
}

pub(crate) struct Reader<'s, R, S: ?Sized> {
    pub(crate) objects: R,
    pub(crate) rules: Rules,
    /// What what's read and kept spends.
    pub(crate) budget: &'s mut Budget,
    pub(crate) sink: &'s mut S,
}

impl<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Reader<'_, R, S> {
    #[inline]
    pub(crate) fn say(&mut self, within: Option<ObjectId>, span: Option<Span>, fault: Fault) {
        if self.sink.wants() {
            self.sink.fault(Place::new(within, span), fault);
        }
    }

    /// `count` of what's kept, `each` bytes each, charged to the budget's
    /// memory before room is made for them.
    pub(crate) fn charge(&mut self, count: usize, each: usize) -> Result<(), Error> {
        let bytes = count.saturating_mul(each);
        Ok(self.budget.charge_memory(bytes)?)
    }

    /// `text`, decoded to be kept, its bytes charged to the budget's memory.
    fn kept(&mut self, text: String) -> Result<String, Error> {
        self.budget.charge_memory(text.len())?;
        Ok(text)
    }

    /// Object `id` followed through its references to what it names, with
    /// the number of the object it's read from: `None` for `null`, an object
    /// that isn't there, a damaged one (told as [`Fault::DamagedObject`]), or
    /// a loop of references (told as [`Fault::ReferenceLoop`], in the object
    /// that holds the reference met again).
    ///
    /// It's `pdf_objects::access::follow_id_with`, which says what doesn't
    /// read for a reason that's the caller's ([`Error::Unreadable`]), a chain
    /// of more than `pdf_objects::limits::HOPS` references among them
    /// (`Why::Capped`), its faults told as this crate's ([`told`]).
    pub(crate) fn resolve_id(
        &mut self,
        id: ObjectId,
    ) -> Result<Option<(&'o Object, Option<ObjectId>)>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, None);
        let reached = access::follow_id_with(objects, id, HOPS, &mut sink)?;
        Ok(reached
            .filter(|reached| !reached.object.is_null())
            .map(|reached| (reached.object, reached.owner)))
    }

    /// `value`, in the object `within`, followed through its references to
    /// what it names, with the object it was read within: its own number
    /// where it was reached by reference, else `within`. `None` for `null`,
    /// a reference to an object that isn't there, a damaged one (told as
    /// [`Fault::DamagedObject`]), or a loop of references (told as
    /// [`Fault::ReferenceLoop`]). For a value a walk reads as a structure,
    /// under either rules; an entry of a type is read by its own reader.
    ///
    /// It's `pdf_objects::access::follow_non_null_with`, which says what
    /// doesn't read for a reason that's the caller's
    /// ([`Error::Unreadable`]), a chain of more than `HOPS` references among
    /// them (`Why::Capped`), its faults told as this crate's ([`told`]).
    pub(crate) fn reached(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<(&'o Object, Option<ObjectId>)>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, None);
        let reached = access::follow_non_null_with(objects, value, within, HOPS, &mut sink)?;
        Ok(reached.map(|reached| (reached.object, reached.owner)))
    }

    /// `value`, an element of an array in the object `within`, followed as
    /// the rules follow a value read as it's written: under [`Rules::Iso`]
    /// through its chain of references, under [`Rules::Pdfium`] through one,
    /// as PDFium's `GetDirectObjectAt` reads an element (`as of
    /// chromium/8152`). `None` for `null` and what names no object, told by
    /// the caller, and under PDFium's rules for a reference to a reference,
    /// told here as `wrong`: the second value says whether `wrong` was told.
    pub(crate) fn element(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
        wrong: Fault,
    ) -> Result<(Option<EntryAt<'o>>, bool), Error> {
        if self.rules == Rules::Iso {
            return Ok((self.reached(value, within)?, false));
        }
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut said = false;
        let reached = {
            let mut sink = map_sink(&mut *self.sink, |at, fault| {
                let fault = told(fault, Some(&wrong))?;
                said |= fault == wrong;
                Some((at, fault))
            });
            access::direct_with(objects, value, within, &mut sink)?
        };
        let reached = reached
            .filter(|reached| !reached.object.is_null())
            .map(|reached| (reached.object, reached.owner));
        Ok((reached, said))
    }

    /// `key`'s entry as the rules reach it, a `null` held kept: under
    /// [`Rules::Iso`] through its chain of references, under
    /// [`Rules::Pdfium`] as `GetDirectObjectFor` holds it, one reference
    /// followed and a second held (`access::entry_for_with`). For an entry
    /// of more than one type, matched by the caller.
    pub(crate) fn entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<access::Reached<'o>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        Ok(access::entry_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            self.rules,
            HOPS,
            &mut sink,
        )?)
    }

    /// Whether `key`'s entry reaches a stream as the rules follow it
    /// ([`entry`](Self::entry)), read with no sink: for an entry of a text
    /// or a stream whose text is read alone, by a reader that tells what
    /// it finds on the way.
    pub(crate) fn holds_stream(
        &self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<bool, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let reached = access::entry_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            self.rules,
            HOPS,
            &mut (),
        )?;
        Ok(reached.is_some_and(|reached| reached.object.as_stream().is_some()))
    }

    /// `key`'s entry as a dictionary (`access::dict_for_with`): under
    /// [`Rules::Pdfium`] as `GetDictFor` reads it, through two references
    /// and a stream's dictionary among them, the second reference told only
    /// where no dictionary is read ([`telling_unchained`]).
    pub(crate) fn dict_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<access::DictAt<'o>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut chained = None;
        let found = {
            let wrong = Fault::WrongType { key };
            let mut sink = telling_unchained(&mut *self.sink, wrong, &mut chained);
            access::dict_for_with(
                objects,
                dict,
                within,
                key.as_bytes(),
                self.rules,
                HOPS,
                &mut sink,
            )?
        };
        if found.is_none()
            && let Some(at) = chained
        {
            self.sink.fault(at, Fault::WrongType { key });
        }
        Ok(found)
    }

    /// `key`'s entry as an array (`access::array_for_with`), what isn't one
    /// told as `wrong`.
    pub(crate) fn array_as(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
        wrong: Fault,
    ) -> Result<Option<access::ArrayAt<'o>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(wrong));
        Ok(access::array_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            self.rules,
            HOPS,
            &mut sink,
        )?)
    }

    /// `value`, an element of an array in the object `within`, as an array
    /// (`access::array_of_with`): under [`Rules::Pdfium`] as `GetArrayAt`
    /// reads one, through one reference; what isn't one told as `wrong`.
    pub(crate) fn array_value(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
        wrong: Fault,
    ) -> Result<Option<access::ArrayAt<'o>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(wrong));
        Ok(access::array_of_with(
            objects, value, within, self.rules, HOPS, &mut sink,
        )?)
    }

    /// `key`'s entry as an array (`access::array_for_with`): under
    /// [`Rules::Pdfium`] as `GetArrayFor` reads it, through one reference.
    pub(crate) fn array_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<access::ArrayAt<'o>>, Error> {
        self.array_as(dict, within, key, Fault::WrongType { key })
    }

    /// `key`'s entry as a name: under [`Rules::Iso`] a name through its
    /// chain of references (`access::name_for_with`); under
    /// [`Rules::Pdfium`] as `GetByteStringFor` reads it
    /// (`access::byte_string_for_with`), as PDFium's drawing and flattening
    /// read an annotation's names (`/Subtype`, `/AS`, a border style's
    /// `/S`): through one reference, a name's or a string's bytes, and a
    /// number's text.
    pub(crate) fn name_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<Cow<'o, [u8]>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        let (key, rules) = (key.as_bytes(), self.rules);
        Ok(if rules == Rules::Iso {
            access::name_for_with(objects, dict, within, key, rules, HOPS, &mut sink)?
                .map(Cow::Borrowed)
        } else {
            access::byte_string_for_with(objects, dict, within, key, rules, HOPS, &mut sink)?
        })
    }

    /// `value`, an element of `key`'s array in the object `within`, as a
    /// name, as [`name_entry`](Self::name_entry) reads one: under
    /// [`Rules::Pdfium`] as `GetByteStringAt` reads it.
    pub(crate) fn name_value(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<Cow<'o, [u8]>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        let rules = self.rules;
        Ok(if rules == Rules::Iso {
            access::name_of_with(objects, value, within, rules, HOPS, &mut sink)?.map(Cow::Borrowed)
        } else {
            access::byte_string_of_with(objects, value, within, rules, HOPS, &mut sink)?
        })
    }

    /// The number of the stream `key`'s entry names (`access::stream_of_with`):
    /// under [`Rules::Pdfium`] through one reference, as `GetStreamFor`
    /// reads one.
    pub(crate) fn stream_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<ObjectId>, Error> {
        let Some(raw) = dict.get(key.as_bytes()) else {
            return Ok(None);
        };
        self.stream_value(raw, within, key)
    }

    /// The number of the stream `value`, in `key`'s entry in the object
    /// `within`, names, as [`stream_entry`](Self::stream_entry) reads one.
    pub(crate) fn stream_value(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<ObjectId>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        let stream = access::stream_of_with(objects, value, within, self.rules, HOPS, &mut sink)?;
        Ok(stream.map(|(id, _)| id))
    }

    /// `key`'s entry as a text string, decoded to be kept, its text charged
    /// to the budget (`access::string_for_with`): under [`Rules::Iso`] a
    /// string through its chain of references; under [`Rules::Pdfium`] as
    /// `GetUnicodeTextFor` reads it, a string's or a name's text through one
    /// reference.
    pub(crate) fn text_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<String>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let bytes = {
            let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
            access::string_for_with(
                objects,
                dict,
                within,
                key.as_bytes(),
                self.rules,
                HOPS,
                &mut sink,
            )?
        };
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        Ok(Some(self.kept(text::decode_str(bytes, self.rules))?))
    }

    /// `key`'s entry as a byte string, as a default appearance string is
    /// read: under [`Rules::Iso`] a string through its chain of references
    /// (`access::string_for_with`); under [`Rules::Pdfium`] as
    /// `GetByteStringFor` reads it (`access::byte_string_for_with`).
    pub(crate) fn byte_string_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<Cow<'o, [u8]>>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        let (key, rules) = (key.as_bytes(), self.rules);
        Ok(if rules == Rules::Iso {
            access::string_for_with(objects, dict, within, key, rules, HOPS, &mut sink)?
                .map(Cow::Borrowed)
        } else {
            access::byte_string_for_with(objects, dict, within, key, rules, HOPS, &mut sink)?
        })
    }

    /// `key`'s entry as a date ([`text_entry`](Self::text_entry)'s text,
    /// parsed): one that doesn't parse is kept as its text and told as
    /// [`Fault::MalformedDate`] where the string is.
    pub(crate) fn dated_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<Dated>, Error> {
        let Some(s) = self.text_entry(dict, within, key)? else {
            return Ok(None);
        };
        match Date::read(&s) {
            Ok(d) => Ok(Some(Dated::Date(d))),
            Err(_) => {
                // Where the string is, the way to it read again with no
                // sink: what was told of it is told once.
                let objects: &dyn Resolve<'o> = &self.objects;
                let reached = access::entry_for_with(
                    objects,
                    dict,
                    within,
                    key.as_bytes(),
                    self.rules,
                    HOPS,
                    &mut (),
                )?;
                let (id, span) = reached.map_or((within, None), |reached| {
                    (reached.owner, reached.object.at())
                });
                self.say(id, span, Fault::MalformedDate { key });
                Ok(Some(Dated::Text(s)))
            }
        }
    }

    /// `key`'s entry as a boolean (`access::bool_for_with`): under
    /// [`Rules::Pdfium`] as `GetBooleanFor` reads it, written in place.
    pub(crate) fn bool_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<bool>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        Ok(access::bool_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            self.rules,
            HOPS,
            &mut sink,
        )?)
    }

    /// `key`'s entry as an integer of 32 bits (`access::integer_of_with`),
    /// none where it's absent: under [`Rules::Iso`] an integer through its
    /// chain of references, none past 32 bits; under [`Rules::Pdfium`] as
    /// `GetIntegerFor` reads it, always one where the entry is there (`0`
    /// for what gives none, a real cut toward zero, `true` 1, an integer
    /// past 32 bits as PDFium holds it).
    pub(crate) fn int_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<i32>, Error> {
        let Some(raw) = dict.get(key.as_bytes()) else {
            return Ok(None);
        };
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
        Ok(access::integer_of_with(
            objects, raw, within, self.rules, HOPS, &mut sink,
        )?)
    }

    /// `key`'s entry as a word of 32 one-bit flags, none where it's absent:
    /// under [`Rules::Pdfium`] as `GetIntegerFor` reads it
    /// ([`int_entry`](Self::int_entry)), its 32 bits, an integer past
    /// `i32::MAX` not told, as a word of flags written unsigned is held so,
    /// and one past `u32::MAX` 0; under [`Rules::Iso`] an integer through
    /// its chain of references (`access::i64_of_with`) from `i32::MIN` to
    /// `u32::MAX`, its 32 bits, as a word of flags is written signed or
    /// unsigned, and none for one past them, told as [`Fault::WrongType`].
    pub(crate) fn flags_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<u32>, Error> {
        let Some(raw) = dict.get(key.as_bytes()) else {
            return Ok(None);
        };
        let objects: &dyn Resolve<'o> = &self.objects;
        if self.rules != Rules::Iso {
            let wrong = Fault::WrongType { key };
            let mut sink = map_sink(&mut *self.sink, |at, fault| match fault {
                access::Fault::OutOfRange => None,
                fault => told(fault, Some(&wrong)).map(|fault| (at, fault)),
            });
            let read = access::integer_of_with(objects, raw, within, self.rules, HOPS, &mut sink)?;
            return Ok(read.map(|n| n as u32));
        }
        let read = {
            let mut sink = telling(&mut *self.sink, Some(Fault::WrongType { key }));
            access::i64_of_with(objects, raw, within, self.rules, HOPS, &mut sink)?
        };
        Ok(match read {
            Some(n) if (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&n) => {
                Some(access::pdfium_i32(n) as u32)
            }
            Some(_) => {
                self.say(within, raw.at(), Fault::WrongType { key });
                None
            }
            None => None,
        })
    }

    /// `key`'s entry as a number, held as an `f32` (`access::f32_of_with`),
    /// none where it's absent: under [`Rules::Iso`] a number through its
    /// chain of references; under [`Rules::Pdfium`] as `GetFloatFor` reads
    /// it, `0` for what's no number. One too large for an `f32` is none, as
    /// what's no number is under ISO's rules, told as [`Fault::WrongType`].
    pub(crate) fn float_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<f32>, Error> {
        let Some(raw) = dict.get(key.as_bytes()) else {
            return Ok(None);
        };
        self.number(raw, within, Fault::WrongType { key }, false)
    }

    /// `item`, an element of an array in the object `within`, as a number
    /// as [`float_entry`](Self::float_entry) reads one (under
    /// [`Rules::Pdfium`] as `GetFloatAt` reads it, `0` for what's no
    /// number): what isn't a number, `null` among them, told once as
    /// `wrong`.
    pub(crate) fn number_at(
        &mut self,
        item: &'o Object,
        within: Option<ObjectId>,
        wrong: Fault,
    ) -> Result<Option<f32>, Error> {
        self.number(item, within, wrong, true)
    }

    fn number(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
        wrong: Fault,
        element: bool,
    ) -> Result<Option<f32>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        let mut said = false;
        let read = {
            let mut sink = map_sink(&mut *self.sink, |at, fault| {
                let fault = told(fault, Some(&wrong))?;
                said |= fault == wrong;
                Some((at, fault))
            });
            access::f32_of_with(objects, value, within, self.rules, HOPS, &mut sink)?
        };
        match read {
            Some(v) if v.is_finite() => Ok(Some(v)),
            // Past an `f32`'s range: no number to place anything by.
            Some(_) => {
                self.say(within, value.at(), wrong);
                Ok(None)
            }
            None => {
                if element && !said {
                    self.say(within, value.at(), wrong);
                }
                Ok(None)
            }
        }
    }

    /// A dash array's first 32 numbers in the object `within`, each as
    /// [`number_at`](Self::number_at) reads it, what isn't one told as
    /// [`Fault::WrongType`] for `key`; those below 0 are left out.
    pub(crate) fn dashes(
        &mut self,
        items: &'o [Object],
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Vec<f32>, Error> {
        let mut dashes = Vec::with_capacity(items.len().min(32));
        for item in items.iter().take(32) {
            if let Some(v) = self.number_at(item, within, Fault::WrongType { key })?
                && v >= 0.0
            {
                dashes.push(v);
            }
        }
        Ok(dashes)
    }

    /// `key`'s entry as an array of four numbers (`access::numbers_for_with`),
    /// as its numbers are written and as a box in order: under PDFium's
    /// rules as `GetRectFor` reads one, exactly four, each as `GetFloatAt`
    /// reads it. What isn't one is told as [`Fault::InvalidRect`] for
    /// `/Rect`, else as [`Fault::WrongType`]; a number too large for an
    /// `f32` is none, as what's no number is, under ISO's rules, and `0`
    /// under PDFium's.
    pub(crate) fn rect4(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<([f32; 4], Rect)>, Error> {
        let wrong = if key == "Rect" {
            Fault::InvalidRect
        } else {
            Fault::WrongType { key }
        };
        let objects: &dyn Resolve<'o> = &self.objects;
        let read = {
            let mut sink = telling(&mut *self.sink, Some(wrong.clone()));
            access::numbers_for_with::<4, _, _>(
                objects,
                dict,
                within,
                key.as_bytes(),
                self.rules,
                HOPS,
                &mut sink,
            )?
        };
        let Some(numbers) = read else {
            return Ok(None);
        };
        let nums = numbers.map(|n| n as f32);
        if nums.iter().any(|n| !n.is_finite()) {
            self.say(within, dict.get(key.as_bytes()).and_then(Object::at), wrong);
            if self.rules == Rules::Iso {
                return Ok(None);
            }
        }
        let nums = nums.map(|n| if n.is_finite() { n } else { 0.0 });
        let [a, b, c, d] = nums;
        Ok(Some((nums, Rect::new(a, b, c, d))))
    }

    /// A line annotation's `/L`, its two points as written: under
    /// [`Rules::Iso`] an array of exactly four numbers, as
    /// [`rect4`](Self::rect4) reads one; under [`Rules::Pdfium`] as
    /// `FPDFAnnot_GetLine` reads it (`as of chromium/8152`), an array of four
    /// or more through one reference, its first four as `GetFloatAt` reads
    /// each, an element that isn't a number told as [`Fault::InvalidPoints`].
    /// None where there's none, told by the caller.
    pub(crate) fn line(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
    ) -> Result<Option<[f32; 4]>, Error> {
        let objects: &dyn Resolve<'o> = &self.objects;
        if self.rules == Rules::Iso {
            let mut sink = telling(&mut *self.sink, None);
            let read = access::numbers_for_with::<4, _, _>(
                objects, dict, within, b"L", self.rules, HOPS, &mut sink,
            )?;
            let nums = read.map(|numbers| numbers.map(|n| n as f32));
            return Ok(nums.filter(|nums| nums.iter().all(|n| n.is_finite())));
        }
        let read = {
            let mut sink = telling(&mut *self.sink, None);
            access::array_for_with(objects, dict, within, b"L", self.rules, HOPS, &mut sink)?
        };
        let Some((items, id, _)) = read.filter(|(items, ..)| items.len() >= 4) else {
            return Ok(None);
        };
        let mut nums = [0.0f32; 4];
        for (slot, item) in nums.iter_mut().zip(items) {
            *slot = self
                .number_at(item, id, Fault::InvalidPoints { key: "L" })?
                .unwrap_or(0.0);
        }
        Ok(Some(nums))
    }

    pub(crate) fn quad_points(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
    ) -> Result<Option<Vec<QuadPoints>>, Error> {
        let Some((arr, id, at)) =
            self.array_as(dict, within, "QuadPoints", Fault::InvalidQuadPoints)?
        else {
            return Ok(None);
        };
        let quad_count = arr.len() / 8;
        self.charge(quad_count, size_of::<QuadPoints>())?;
        if arr.is_empty() || !arr.len().is_multiple_of(8) {
            self.say(id, at, Fault::InvalidQuadPoints);
            if self.rules == Rules::Iso || quad_count == 0 {
                return Ok(None);
            }
        }
        let mut out = Vec::with_capacity(quad_count);
        for chunk in arr.as_chunks::<8>().0 {
            let mut vals = [0.0f32; 8];
            for (slot, item) in vals.iter_mut().zip(chunk) {
                match self.number_at(item, id, Fault::InvalidQuadPoints)? {
                    Some(v) => *slot = v,
                    None if self.rules == Rules::Pdfium => *slot = 0.0,
                    None => return Ok(None),
                }
            }
            out.push(QuadPoints(vals));
        }
        Ok(Some(out))
    }

    pub(crate) fn point_pairs(
        &mut self,
        arr: &'o [Object],
        within: Option<ObjectId>,
        span: Option<Span>,
        key: &'static str,
    ) -> Result<Option<Vec<Point>>, Error> {
        let pair_count = arr.len() / 2;
        self.charge(pair_count, size_of::<Point>())?;
        if !arr.len().is_multiple_of(2) {
            self.say(within, span, Fault::InvalidPoints { key });
            if self.rules == Rules::Iso {
                return Ok(None);
            }
        }
        let mut pts = Vec::with_capacity(pair_count);
        for chunk in arr.as_chunks::<2>().0 {
            let mut xy = [0.0f32; 2];
            for (slot, item) in xy.iter_mut().zip(chunk) {
                match self.number_at(item, within, Fault::InvalidPoints { key })? {
                    Some(v) => *slot = v,
                    None if self.rules == Rules::Pdfium => *slot = 0.0,
                    None => return Ok(None),
                }
            }
            pts.push(Point::new(xy[0], xy[1]));
        }
        Ok(Some(pts))
    }

    pub(crate) fn dest(
        &mut self,
        raw: &'o Object,
        within: Option<ObjectId>,
        local: bool,
    ) -> Result<Option<pdf_semantics::dest::Dest>, Error> {
        let mut fwd = SemanticsSink(self.sink);
        let r: &dyn Resolve<'o> = &self.objects;
        Ok(pdf_semantics::dest::read(
            r, raw, within, local, self.rules, &mut fwd,
        )?)
    }

    pub(crate) fn action_chain(
        &mut self,
        raw: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Vec<pdf_semantics::action::Action>, Error> {
        let mut fwd = SemanticsSink(self.sink);
        let r: &dyn Resolve<'o> = &self.objects;
        let chain = pdf_semantics::action::read_chain(r, raw, within, self.rules, &mut fwd)?;
        self.charge(chain.len(), size_of::<pdf_semantics::action::Action>())?;
        Ok(chain)
    }

    pub(crate) fn additional_actions(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
    ) -> Result<Option<pdf_semantics::action::AdditionalActions>, Error> {
        let mut fwd = SemanticsSink(self.sink);
        let r: &dyn Resolve<'o> = &self.objects;
        let actions =
            pdf_semantics::action::read_additional(r, dict, within, self.rules, &mut fwd)?;
        if actions.is_some() {
            self.charge(1, size_of::<pdf_semantics::action::AdditionalActions>())?;
        }
        Ok(actions)
    }

    pub(crate) fn file_spec(
        &mut self,
        raw: &'o Object,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<String>, Error> {
        let mut fwd = SemanticsSink(self.sink);
        let r: &dyn Resolve<'o> = &self.objects;
        let name =
            pdf_semantics::action::read_file_spec(r, raw, within, key, self.rules, &mut fwd)?;
        name.map(|name| self.kept(name)).transpose()
    }
}

struct SemanticsSink<'a, S: ?Sized>(&'a mut S);

impl<S: Sink<Fault> + ?Sized> Sink<pdf_semantics::Fault> for SemanticsSink<'_, S> {
    fn wants(&self) -> bool {
        self.0.wants()
    }

    fn fault(&mut self, place: Place, fault: pdf_semantics::Fault) {
        self.0.fault(place, Fault::Semantics(fault));
    }
}
