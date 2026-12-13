//! Form XObjects, placed Image XObjects / inline images, and painted shadings
//! (`CPDF_StreamContentParser::Handle_ExecuteXObject`, `Handle_ShadeFill`).
//!
//! Images are inspected from their stream dictionary or inline `BI..ID` header
//! alone—pixel samples are never decoded.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use pdf_content_streams::InlineImage;
use pdf_objects::fault::Sink;
use pdf_objects::limits::{Budget, BudgetExhausted, HOPS};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Streams, Unreadable, Why, access, resolve_fn};

use crate::error::Error;
use crate::fault::Fault;
use crate::geom::{Matrix, Quad, Rect};
use crate::reader::ObjReader;

/// Transparency group attributes (`/Group << /S /Transparency ... >>`,
/// ISO 32000-2 §11.4.5–§11.4.7) on a Form XObject or page dictionary.
///
/// Its `Debug` implementation reports flags without printing raw `/CS` object
/// contents.
#[derive(Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct TransparencyGroup<'a> {
    /// `/I`: whether the group is isolated (`false` when absent).
    pub isolated: bool,
    /// `/K`: whether the group is a knockout group (`false` when absent).
    pub knockout: bool,
    /// `/CS`: optional group blending color space object (which may be an
    /// indirect [`Object::as_reference`] requiring resolution via [`Resolve`]).
    pub color_space: Option<&'a Object>,
}

impl fmt::Debug for TransparencyGroup<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransparencyGroup")
            .field("isolated", &self.isolated)
            .field("knockout", &self.knockout)
            .field("has_color_space", &self.color_space.is_some())
            .finish()
    }
}

impl<'o> TransparencyGroup<'o> {
    /// Parses `/Group` on a page or Form XObject dictionary `dict` when its
    /// `/S` entry is `/Transparency`: none where it has none, or another. Each
    /// entry is read as PDFium's getter for it reads it (`GetDictFor`,
    /// `GetByteStringFor`, and `/I` as `GetIntegerFor`, so a number other than
    /// 0 is true), through `pdf_objects::access`: an object that's damaged, or
    /// a reference to a reference where a value is read, is none. `/K`, which
    /// PDFium never reads, is read as ISO 32000-2 reads it, a boolean through
    /// its chain of references (7.3.10).
    ///
    /// # Errors
    ///
    /// Where an object it reads doesn't read for a reason that's the caller's,
    /// as the read triage has it ([`Unreadable::triage`]): a group that
    /// couldn't be read isn't read as none.
    pub fn from_dict<R: Resolve<'o>>(
        objects: R,
        dict: &'o Dict,
    ) -> Result<Option<TransparencyGroup<'o>>, Unreadable> {
        let objects: &dyn Resolve<'o> = &objects;
        // Nothing is told of a group: a caller reads it only to draw by it.
        let quiet = &mut ();
        let pdfium = Rules::Pdfium;
        let Some((group, _)) =
            access::dict_for_with(objects, dict, None, b"Group", pdfium, HOPS, quiet)?
        else {
            return Ok(None);
        };
        let subtype =
            access::byte_string_for_with(objects, group, None, b"S", pdfium, HOPS, quiet)?;
        if subtype.as_deref() != Some(b"Transparency") {
            return Ok(None);
        }
        let isolated =
            access::integer_for_with(objects, group, None, b"I", 0, pdfium, HOPS, quiet)?;
        let knockout = access::bool_for_with(objects, group, None, b"K", Rules::Iso, HOPS, quiet)?;
        Ok(Some(TransparencyGroup {
            isolated: isolated != 0,
            knockout: knockout.unwrap_or(false),
            color_space: group.get(b"CS"),
        }))
    }
}

/// Stable path of `Do` byte offsets from the page's content stream down to a
/// specific Form XObject invocation.
///
/// Repeated identical runs over the same content produce equal [`UseId`]s, and
/// two invocations of the same Form XObject at different `Do` call sites have
/// distinct [`UseId`]s.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UseId(Arc<[u32]>);

impl UseId {
    pub(crate) fn new(path: &[u32]) -> Self {
        Self(path.into())
    }

    /// Byte offset of each `Do` operator from outermost (in the page's content
    /// stream) to innermost.
    #[must_use]
    pub fn path(&self) -> &[u32] {
        &self.0
    }

    /// Form nesting depth (`1` for a Form XObject drawn directly by the page).
    #[must_use]
    pub fn depth(&self) -> usize {
        self.0.len()
    }
}

/// Metadata for an active Form XObject invocation (`Do`), emitted with
/// [`Kind::FormBegin`](crate::Kind::FormBegin) and
/// [`Kind::FormEnd`](crate::Kind::FormEnd).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct FormUse<'e> {
    /// Indirect object ID of the Form XObject stream.
    pub form: ObjectId,
    /// Call-site path identifying this specific invocation.
    pub id: &'e UseId,
    /// Form space onto PageSpace (`form_matrix.then(caller_ctm)`).
    pub matrix: Matrix,
    /// Form `/BBox` in form space, if present as an array (`None` when absent
    /// or not an array).
    pub bbox: Option<Rect>,
    /// Optional content group or membership dictionary (`/OC`) referenced by
    /// the Form XObject dictionary, if any.
    pub oc: Option<ObjectId>,
    /// Transparency group attributes (`/Group`), when `/S` is `/Transparency`:
    /// where [`group_unread`](Self::group_unread) is set, what's left of it
    /// with each object that doesn't read taken for none.
    pub group: Option<TransparencyGroup<'e>>,
    /// Why the form's `/Group` didn't read, where an object of it doesn't for
    /// a reason that's the caller's ([`TransparencyGroup::from_dict`]'s
    /// error): the interpretation goes on all the same, as only drawing reads
    /// a group, and a caller that draws by [`group`](Self::group) fails on
    /// this, as on a page's group that doesn't read.
    pub group_unread: Option<&'e Unreadable>,
}

/// A Form XObject's header (ISO 32000-2, 8.10.2): where its content is
/// placed, what clips it, what it draws with and what shows it, read from
/// its stream's dictionary as `rules` read them. Its transparency group isn't
/// among them: that's [`TransparencyGroup::from_dict`]'s.
///
/// Each is read through `pdf_objects::access`' accessors, by `rules`.
///
/// Under [`Rules::Pdfium`] it's what PDFium's `GetMatrixFor`, `GetRectFor`
/// and `GetDictFor` give, which is what [`interpret`](crate::interpret)
/// draws a form by: an array and each number of it followed through one
/// reference, a reference to a reference none; a `/Matrix` that isn't an
/// array of exactly six the identity, and a `/BBox` that's an array of
/// another length than four an empty box, so nothing of the form shows; what
/// isn't a number in either, a whole number past 32 bits, or one that isn't
/// finite as a float, 0; and `/Resources` a dictionary through two
/// references, a stream's too.
///
/// Under [`Rules::Iso`] a `/Matrix` is an array of exactly six numbers and a
/// `/BBox` one of exactly four, each finite, and a chain of references is
/// followed to what it names (7.3.10), `/Resources`' too; anything else is
/// the identity, and no box.
///
/// Its only bound is [`HOPS`](pdf_objects::limits::HOPS), a chain of
/// references followed no further; it takes no budget.
///
/// Its `Debug` says whether there are resources, not what they hold: a
/// dictionary of them is as large as a file makes it.
///
/// ```
/// use pdf_gfx::{FormHeader, Matrix, Rect};
/// use pdf_objects::pdf_tokenizer::Rules;
/// use pdf_objects::{Object, dict, resolve_fn};
///
/// let numbers = |values: &[i64]| values.iter().map(|&n| Object::from(n)).collect::<Vec<_>>();
/// let form = dict! {
///     "Subtype" => Object::name("Form"),
///     "BBox" => numbers(&[20, 10, 0, 0]),
///     "Matrix" => numbers(&[2, 0, 0, 2, 10, 20, 99]),
/// };
/// let objects = resolve_fn(|_| None);
/// let header = FormHeader::read(&objects, &form, Rules::Pdfium).unwrap();
/// // The box's corners in order; seven numbers are no matrix.
/// assert_eq!(header.bbox, Some(Rect::new(0.0, 0.0, 20.0, 10.0)));
/// assert_eq!(header.matrix, Matrix::IDENTITY);
/// assert_eq!((header.resources, header.oc), (None, None));
/// ```
#[derive(Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct FormHeader<'o> {
    /// `/Matrix`: form space onto the space of what draws the form; the
    /// identity where there's none that reads.
    pub matrix: Matrix,
    /// `/BBox` in form space, its corners put in order: none where it isn't an
    /// array, and under [`Rules::Iso`] where it isn't four numbers.
    pub bbox: Option<Rect>,
    /// `/Resources` as written, a reference staying one, where it reads as a
    /// dictionary.
    pub resources: Option<&'o Object>,
    /// The optional content group or membership dictionary `/OC` names by
    /// reference, if any.
    pub oc: Option<ObjectId>,
}

impl fmt::Debug for FormHeader<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FormHeader")
            .field("matrix", &self.matrix)
            .field("bbox", &self.bbox)
            .field("has_resources", &self.resources.is_some())
            .field("oc", &self.oc)
            .finish()
    }
}

impl<'o> FormHeader<'o> {
    /// Reads the header of the Form XObject whose stream's dictionary is
    /// `form`, as `rules` read it, telling nothing: an object the file
    /// damaged is none, as one that isn't there is.
    ///
    /// # Errors
    ///
    /// Where an object it reads doesn't read for a reason that's the caller's,
    /// as the read triage has it ([`Unreadable::triage`]).
    pub fn read<R: Resolve<'o>>(
        objects: R,
        form: &'o Dict,
        rules: Rules,
    ) -> Result<FormHeader<'o>, Unreadable> {
        FormHeader::read_with(objects, form, rules, &mut ())
    }

    /// [`FormHeader::read`], telling `sink` each object the file damaged
    /// ([`Fault::Damaged`], at the object), as an interpretation that draws
    /// the form tells it.
    ///
    /// # Errors
    ///
    /// As [`FormHeader::read`] fails.
    pub fn read_with<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        objects: R,
        form: &'o Dict,
        rules: Rules,
        sink: &mut S,
    ) -> Result<FormHeader<'o>, Unreadable> {
        let reader = ObjReader::new(objects, sink);
        let header = form_header(&reader, form, rules);
        match reader.take_failure() {
            Some(unreadable) => Err(unreadable),
            None => Ok(header),
        }
    }

    /// The form's frame alone, `/Matrix` and `/BBox`, read from its stream's
    /// dictionary `form` as [`FormHeader::read`] reads them and given as its
    /// [`matrix`](Self::matrix) and [`bbox`](Self::bbox) are, telling
    /// nothing: for a caller that places a form or clips by it and reads
    /// what it draws with itself, or nothing of it, as an annotation's
    /// appearance is placed on its rectangle and a soft mask's group is
    /// placed before it's known to show. Nothing else of the header is read,
    /// so a `/Resources` that doesn't read for the caller's reason, which
    /// fails [`FormHeader::read`], doesn't fail this.
    ///
    /// # Errors
    ///
    /// Where an object of the matrix or the box doesn't read for a reason
    /// that's the caller's, as the read triage has it
    /// ([`Unreadable::triage`]).
    pub fn read_frame<R: Resolve<'o>>(
        objects: R,
        form: &'o Dict,
        rules: Rules,
    ) -> Result<(Matrix, Option<Rect>), Unreadable> {
        let mut quiet = ();
        let reader = ObjReader::new(objects, &mut quiet);
        let frame = form_frame(&reader, form, rules);
        match reader.take_failure() {
            Some(unreadable) => Err(unreadable),
            None => Ok(frame),
        }
    }
}

/// A form's header read through `reader`, which is told what the file
/// damaged and holds what doesn't read for the caller's reason: the one
/// reader of it, an interpretation's with its own reader
/// ([`XObject::read`]) and [`FormHeader::read_with`]'s.
fn form_header<'o, O: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &ObjReader<'_, O, S>,
    dict: &'o Dict,
    rules: Rules,
) -> FormHeader<'o> {
    let (matrix, bbox) = form_frame(reader, dict, rules);
    // A dictionary as `rules` read one: by PDFium's as `GetDictFor` reads it,
    // through two references, a stream's dictionary too; by ISO 32000-2's a
    // dictionary through its chain of references.
    let resources = dict.get(b"Resources").filter(|written| {
        reader
            .read(|objects, sink| access::dict_of_with(objects, written, None, rules, HOPS, sink))
            .is_some()
    });
    FormHeader {
        matrix,
        bbox,
        resources,
        oc: dict.get(b"OC").and_then(Object::as_reference),
    }
}

/// A form's `/Matrix` and `/BBox` read through `reader`, in that order: the
/// header's first reads ([`form_header`]), and the whole of
/// [`FormHeader::read_frame`]'s.
fn form_frame<'o, O: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &ObjReader<'_, O, S>,
    dict: &'o Dict,
    rules: Rules,
) -> (Matrix, Option<Rect>) {
    let matrix = numbers::<6, _, _>(reader, dict, b"Matrix", rules).map(Matrix::from_array);
    // PDFium's reading, and any other's as ISO 32000-2 has it.
    let bbox = if matches!(rules, Rules::Pdfium) {
        reader
            .array_for(dict, b"BBox")
            .map(|written| rect_of(reader, written))
    } else {
        numbers::<4, _, _>(reader, dict, b"BBox", rules)
    };
    (
        matrix.unwrap_or(Matrix::IDENTITY),
        bbox.map(|[a, b, c, d]| Rect::new(a, b, c, d)),
    )
}

/// `dict`'s `key` as an array of exactly `N` numbers as `rules` read one
/// ([`access::numbers_for_with`]): by PDFium's, its `GetMatrixFor`'s and
/// `GetRectFor`'s, what isn't a number 0; by ISO 32000-2's, each a number
/// through its chain of references. Held as floats: by PDFium's rules one
/// that isn't finite is 0, by any other's the array is none.
fn numbers<'o, const N: usize, O: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &ObjReader<'_, O, S>,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
) -> Option<[f32; N]> {
    let read = reader.read(|objects, sink| {
        access::numbers_for_with::<N, _, _>(objects, dict, None, key, rules, HOPS, sink)
    })?;
    let mut numbers = [0.0; N];
    for (number, read) in numbers.iter_mut().zip(read) {
        let read = read as f32;
        *number = match (read.is_finite(), rules) {
            (true, _) => read,
            (false, Rules::Pdfium) => 0.0,
            (false, _) => return None,
        };
    }
    Some(numbers)
}

/// Reason a Form XObject invocation (`Do`) was not entered
/// ([`Kind::FormRefused`](crate::Kind::FormRefused)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Refused {
    /// Recursive `Do` cycle: `form` is already active on the current Form
    /// XObject call chain.
    Cycle,
    /// Nesting depth reached
    /// [`FORM_DEPTH`](pdf_content_streams::FORM_DEPTH) (PDFium's
    /// `kMaxFormLevel`, 40).
    Depth,
}

/// Where a placed image's encoded data lives.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ImageOf {
    /// An indirect Image XObject stream invoked via `Do`.
    XObject(ObjectId),
    /// An inline image (`BI` .. `ID` .. `EI`) in the active content stream.
    Inline {
        /// Byte range of the inline image's data within [`At::content`](crate::At::content).
        data: Range<usize>,
    },
}

/// A placed Image XObject (`Do`) or inline image (`BI..EI`), without decoding
/// pixel data.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ImageDrawn {
    /// Source of the image (`XObject` stream or `Inline` byte range).
    pub of: ImageOf,
    /// Placed unit square (`[0, 1] × [0, 1]`) transformed into PageSpace by the
    /// active CTM (`FPDFPageObj_GetRotatedBounds`).
    pub quad: Quad,
    /// Intrinsic pixel width (`/Width` or `/W`), when a positive integer.
    pub width: Option<u32>,
    /// Intrinsic pixel height (`/Height` or `/H`), when a positive integer.
    pub height: Option<u32>,
    /// Bits per color component (`/BitsPerComponent` or `/BPC`), when `1..=32`.
    pub bits_per_component: Option<u8>,
    /// Interpolation hint (`/Interpolate` or `/I`; default `false`).
    pub interpolate: bool,
    /// `true` where PDFium draws the image as a 1-bit stencil mask painted in
    /// the current fill color: its `/ImageMask` (or `/IM`) `true`, or its
    /// dictionary naming no `/ColorSpace` (or `/CS`) where its last filter
    /// isn't `JPXDecode` (`CPDF_DIB::LoadColorInfo`).
    pub stencil: bool,
    /// Indirect `/SMask` soft-mask image reference, if any.
    pub smask: Option<ObjectId>,
    /// Indirect `/Mask` stencil image stream reference, if any (color-key array
    /// masks are inline on the image dictionary and leave `mask: None`).
    pub mask: Option<ObjectId>,
    /// Optional content reference (`/OC`) on an Image XObject, if any.
    pub oc: Option<ObjectId>,
}

impl ImageDrawn {
    pub(crate) fn new(of: ImageOf, facts: &ImageFacts, ctm: Matrix) -> Self {
        Self {
            of,
            quad: ctm.apply_quad(Rect::UNIT),
            width: facts.width,
            height: facts.height,
            bits_per_component: facts.bits_per_component,
            interpolate: facts.interpolate,
            stencil: facts.stencil,
            smask: facts.smask,
            mask: facts.mask,
            oc: facts.oc,
        }
    }

    /// Effective horizontal and vertical resolution in dots per inch (`DPI`)
    /// assuming default user unit `1.0` (`1/72` inch).
    ///
    /// Returns `None` if `width` or `height` is missing/zero or if the placed
    /// `quad` has zero width or height.
    #[must_use]
    pub fn dpi(&self) -> Option<(f32, f32)> {
        self.dpi_with_unit(1.0)
    }

    /// Effective horizontal and vertical resolution in dots per inch (`DPI`)
    /// accounting for page `/UserUnit` (`user_unit = 1.0` -> `1/72` inch).
    #[must_use]
    pub fn dpi_with_unit(&self, user_unit: f32) -> Option<(f32, f32)> {
        if !(user_unit > 0.0 && user_unit.is_finite()) {
            return None;
        }
        let (w, h) = (self.width? as f32, self.height? as f32);
        let inches_x = self.quad.baseline_len() * user_unit / 72.0;
        let inches_y = self.quad.side_len() * user_unit / 72.0;
        if !(inches_x > 0.0 && inches_y > 0.0) {
            return None;
        }
        let (dx, dy) = (w / inches_x, h / inches_y);
        (dx.is_finite() && dy.is_finite()).then_some((dx, dy))
    }
}

/// A shading painted by `sh` (`ISO 32000-2`, §8.7.4.2).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ShadingDrawn {
    /// Indirect object ID of the shading dictionary/stream when bound by
    /// reference in `/Resources/Shading`.
    pub shading: Option<ObjectId>,
    /// Conservative axis-aligned bounding box in PageSpace: the intersection of
    /// `State::clip_bounds` and the shading's `/BBox` transformed by the CTM,
    /// or `None` when neither bounds it (the shading fills the entire page).
    pub bounds: Option<Rect>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ImageFacts {
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    pub(crate) bits_per_component: Option<u8>,
    pub(crate) interpolate: bool,
    pub(crate) stencil: bool,
    pub(crate) smask: Option<ObjectId>,
    pub(crate) mask: Option<ObjectId>,
    pub(crate) oc: Option<ObjectId>,
}

impl ImageFacts {
    /// An inline image's header as PDFium reads it, by the getters
    /// [`read_image_xobject`] reads an image XObject's by: `/Width`,
    /// `/Height`, `/BitsPerComponent` and `/Interpolate` integers as
    /// `GetIntegerFor` reads them ([`access::pdfium_integer_of`]: a real cut
    /// toward 0, `true` 1, what's no number 0), `/ImageMask` a boolean. An
    /// inline image's dictionary holds no reference, so each is read as
    /// written.
    pub(crate) fn from_inline(image: &InlineImage<'_>) -> Self {
        let integer = |full: &[u8]| -> i32 {
            image
                .entry(full)
                .and_then(|o| o.object())
                .map_or(0, |o| access::pdfium_integer_of(&o))
        };
        let positive =
            |full: &[u8]| -> Option<u32> { u32::try_from(integer(full)).ok().filter(|&v| v > 0) };
        let bpc = u8::try_from(integer(b"BitsPerComponent"))
            .ok()
            .filter(|&v| (1..=32).contains(&v));
        let image_mask = image
            .entry(b"ImageMask")
            .and_then(|o| o.object())
            .and_then(|o| o.as_bool())
            == Some(true);
        let filter = image.entry(b"Filter").and_then(|o| o.object());
        let last_filter = filter.as_ref().map(|filter| match filter.as_array() {
            Some(filters) => filters
                .last()
                .and_then(|last| last.as_name())
                .unwrap_or_default(),
            None => filter.as_name().unwrap_or_default(),
        });
        let stencil = is_mask(
            image_mask,
            image.entry(b"ColorSpace").is_some(),
            last_filter,
        );
        Self {
            width: positive(b"Width"),
            height: positive(b"Height"),
            bits_per_component: bpc,
            interpolate: integer(b"Interpolate") != 0,
            stencil,
            smask: None,
            mask: None,
            oc: None,
        }
    }
}

pub(crate) struct Form<'o> {
    pub(crate) data: Vec<u8>,
    pub(crate) matrix: Matrix,
    pub(crate) bbox: Option<Rect>,
    pub(crate) resources: Option<&'o Object>,
    pub(crate) oc: Option<ObjectId>,
    pub(crate) group: Option<TransparencyGroup<'o>>,
    /// Why the group didn't read, where it didn't for the caller's reason.
    pub(crate) group_unread: Option<Unreadable>,
}

pub(crate) enum XObject<'o> {
    Form(Form<'o>),
    SkippedForm,
    Image(ImageFacts),
    Other,
    None,
}

impl<'o> XObject<'o> {
    pub(crate) fn read<O: Resolve<'o> + Streams, S: Sink<Fault> + ?Sized>(
        reader: &ObjReader<'_, O, S>,
        id: ObjectId,
        budget: &mut Budget,
        decode_forms: bool,
    ) -> Result<XObject<'o>, Error> {
        let Some(obj) = reader.resolve(id) else {
            return match reader.take_failure() {
                Some(unreadable) => Err(Error::Unreadable(unreadable)),
                None => Ok(XObject::None),
            };
        };
        let Some(stream) = obj.as_stream() else {
            return Ok(XObject::None);
        };
        let dict = &stream.dict;
        // As PDFium's `GetByteStringFor` reads it.
        let subtype = reader.byte_string_for(dict, b"Subtype");
        if let Some(unreadable) = reader.take_failure() {
            return Err(Error::Unreadable(unreadable));
        }
        match subtype.as_deref() {
            Some(b"Form") if !decode_forms => return Ok(XObject::SkippedForm),
            Some(b"Form") => {}
            Some(b"Image") => {
                let facts = read_image_xobject(reader, dict);
                if let Some(unreadable) = reader.take_failure() {
                    return Err(Error::Unreadable(unreadable));
                }
                return Ok(XObject::Image(facts));
            }
            _ => return Ok(XObject::Other),
        }

        // A form's stream is asked for within what's left of the budget's
        // memory and its `stream_bytes`: past the one, the budget runs out; past
        // the other, the form alone is refused, as a stream past a cap.
        let limit = budget.stream_limit();
        let past = |budget: &Budget, unreadable: Option<Unreadable>| {
            if budget.memory_remaining() <= budget.stream_bytes() {
                Error::Budget(BudgetExhausted::Memory {
                    used: budget.memory_used(),
                    requested: budget.memory_remaining().saturating_add(1),
                    limit: budget.memory_limit(),
                })
            } else {
                Error::FormStream {
                    form: id,
                    source: unreadable.unwrap_or_else(|| {
                        Unreadable::new(
                            id,
                            Why::Limit,
                            format!("{id} R decodes past {limit} bytes"),
                        )
                    }),
                }
            }
        };
        let decoded = match reader.objects.decoded(id, limit) {
            Ok(d) if d.len() > limit => return Err(past(budget, None)),
            Ok(d) => {
                budget.charge_memory(d.len())?;
                d.into_owned()
            }
            Err(unreadable) if unreadable.why == Why::Limit => {
                return Err(past(budget, Some(unreadable)));
            }
            // What the file broke, the form goes without (the use rule for
            // stream data).
            Err(unreadable) if unreadable.goes_without() => {
                return Err(Error::FormStream {
                    form: id,
                    source: unreadable,
                });
            }
            Err(unreadable) => return Err(Error::Unreadable(unreadable)),
        };

        // The interpreter follows PDFium throughout, so the header is read by
        // its rules, through the interpretation's own reader: a damaged
        // object of it is told as the interpretation tells one.
        let header = form_header(reader, dict, Rules::Pdfium);
        if let Some(unreadable) = reader.take_failure() {
            return Err(Error::Unreadable(unreadable));
        }
        // Only drawing reads the group, and what the interpretation returns,
        // tells and fails with never rests on what only drawing reads: so it's
        // read beside the reader, which is told and fails nothing. Read once
        // as it is, and where that fails for the caller's reason, why is kept
        // for a caller that draws, and the group read again quietly, as the
        // reader's `quiet` reads `/BC` and `/TR`: each object that doesn't
        // read is none where it's read, so a group whose `/I` or `/K` doesn't
        // read is kept, that flag false, as one without it is; through this
        // resolver `from_dict` fails only on an `/S` it can't read for the
        // caller's reason (a string not decrypted), which is no group here.
        let objects: &dyn Resolve<'o> = &reader.objects;
        let (group, group_unread) = match TransparencyGroup::from_dict(objects, dict) {
            Ok(group) => (group, None),
            Err(unreadable) => {
                let quiet = resolve_fn(|id| reader.objects.resolve(id).ok().flatten());
                let group = TransparencyGroup::from_dict(quiet, dict).ok().flatten();
                (group, Some(unreadable))
            }
        };
        Ok(XObject::Form(Form {
            data: decoded,
            matrix: header.matrix,
            bbox: header.bbox,
            resources: header.resources,
            oc: header.oc,
            group,
            group_unread,
        }))
    }
}

/// An image's header as PDFium's `CPDF_Image` and `CPDF_DIB` read it, each
/// entry by its getter: `/Width`, `/Height` and `/BitsPerComponent` by
/// `GetIntegerFor` (a real cut toward 0, 0 for what's no number, so none
/// here), `/ImageMask` by `GetBooleanFor` (a boolean written in place), and
/// a mask too where the dictionary has no `/ColorSpace` and the image isn't
/// a JPEG 2000 one, as `CPDF_DIB::LoadColorInfo` has it ([`is_mask`]),
/// `/Interpolate` by `GetIntegerFor` (true where that isn't 0), and `/Mask` a
/// stream through one reference (`GetDirectObjectFor`). `/SMask` and `/OC`
/// are the numbers they're written as, which a caller that draws reads.
fn read_image_xobject<'o, O: Resolve<'o> + Streams, S: Sink<Fault> + ?Sized>(
    reader: &ObjReader<'_, O, S>,
    dict: &'o Dict,
) -> ImageFacts {
    let positive = |key: &[u8]| -> Option<u32> {
        u32::try_from(reader.integer_for(dict, key, 0))
            .ok()
            .filter(|&v| v > 0)
    };
    let bpc = u8::try_from(reader.integer_for(dict, b"BitsPerComponent", 0))
        .ok()
        .filter(|&v| (1..=32).contains(&v));
    let last_filter = dict
        .get(b"Filter")
        .and_then(|written| reader.seen(written))
        .map(|filter| match filter.as_array() {
            Some(filters) => reader.byte_string_at(filters, filters.len().wrapping_sub(1)),
            None => reader.byte_string_of(filter).unwrap_or_default(),
        });
    let stencil = is_mask(
        reader.bool_for(dict, b"ImageMask") == Some(true),
        dict.get(b"ColorSpace").is_some(),
        last_filter.as_deref(),
    );
    let interpolate = reader.integer_for(dict, b"Interpolate", 0) != 0;
    let smask = dict.get(b"SMask").and_then(Object::as_reference);
    let mask = dict
        .get(b"Mask")
        .and_then(|written| reader.stream_of(written))
        .map(|(id, _)| id);
    let oc = dict.get(b"OC").and_then(Object::as_reference);
    ImageFacts {
        width: positive(b"Width"),
        height: positive(b"Height"),
        bits_per_component: bpc,
        interpolate,
        stencil,
        smask,
        mask,
        oc,
    }
}

/// Whether PDFium draws an image as a stencil mask (`CPDF_DIB::LoadColorInfo`,
/// and `CPDF_Image`'s `IsMask`): where `/ImageMask` is true, and where the
/// dictionary has no `/ColorSpace` and its last filter isn't `JPXDecode`,
/// whose data says its colors.
fn is_mask(image_mask: bool, has_color_space: bool, last_filter: Option<&[u8]>) -> bool {
    image_mask || (!has_color_space && last_filter != Some(&b"JPXDecode"[..]))
}

/// The rectangle PDFium's `GetRect` reads of `array`: its four numbers as
/// `GetFloatAt` reads each, one that isn't finite 0, and an empty box for an
/// array of another length than four.
pub(crate) fn rect_of<'o, O: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &ObjReader<'_, O, S>,
    array: &'o [Object],
) -> [f32; 4] {
    if array.len() != 4 {
        return [0.0; 4];
    }
    let finite_at = |i: usize| {
        let v = reader.float_at(array, i);
        if v.is_finite() { v } else { 0.0 }
    };
    [finite_at(0), finite_at(1), finite_at(2), finite_at(3)]
}
