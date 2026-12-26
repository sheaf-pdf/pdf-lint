//! A form's XFA copy, read and never written (`xfa`): the packets of the
//! form's `/XFA`, and what the template and datasets packets hold
//! (ISO 32000-1, §12.7.8; ISO 32000-2, §12.7.3, Table 224, and Annex K, which
//! deprecates it).
//!
//! A hybrid form holds each field twice: in `/AcroForm /Fields`, which
//! [`Form`](crate::Form) reads, and in XFA's own XML, a template and its data.
//! [`Packets::read`] finds the packets, each an XML document or a piece of
//! one, by name, and decodes none until its [`data`](Packet::data) is asked
//! for. [`Xfa::read`] reads two of them: the template's [fields](Xfa::fields),
//! each by the [full name](Xfa::full_name) the AcroForm has it under, which
//! [`Xfa::find`] looks one up by, and the datasets as [`Datasets`], the data's
//! groups and values, each at its path. [`Xfa::value`] binds the one to the
//! other: what the data holds for a field, or why there's nothing known. And
//! [`Xfa::compare`] says whether that's what the AcroForm has for it, as far
//! as that can be told ([`Agreement`]).
//!
//! What isn't there, what couldn't be read, and what was read in part are
//! told apart ([`Part`]), so a form with no data is never taken for one whose
//! data doesn't read. Recoverable departures are [`Fault`]s too.
//!
//! Which packets there are goes by the [`Rules`] given: by
//! [`Rules::Pdfium`], those `FPDF_GetXFAPacketCount` counts as of
//! chromium/8152. What's in them is read one way whatever the rules, as
//! PDFium without its XFA engine reads none of it.
//!
//! Nothing is laid out, no script is run, and nothing is fetched: a DOCTYPE
//! is passed over, and an entity it declares isn't expanded.
//!
//! ```
//! use pdf_forms::Form;
//! use pdf_forms::pdf_objects::limits::Budget;
//! use pdf_forms::pdf_objects::pdf_tokenizer::Rules;
//! use pdf_forms::pdf_objects::{Object, ObjectId, WithStreams, dict, resolve_fn};
//! use pdf_forms::xfa::{Agreement, Found, Part, Xfa, XfaValue};
//!
//! let template = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
//!   <subform name="form1">
//!     <field name="name"><assist><toolTip>Your name</toolTip></assist></field>
//!     <subform name="row"><field name="n"/></subform>
//!   </subform>
//! </template>"#;
//! let datasets = r#"<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/">
//!   <xfa:data><form1><name>Ada</name><row><n>1</n></row><row><n>2</n></row></form1></xfa:data>
//! </xfa:datasets>"#;
//! let stream = Object::stream(dict! {});
//! let objects = resolve_fn(|id: ObjectId| matches!(id.number, 5 | 6).then_some(&stream));
//! let file = WithStreams::new(objects, |id: ObjectId, _: usize| {
//!     Ok(if id.number == 5 { template } else { datasets }.as_bytes().to_vec())
//! });
//! let name = dict! {
//!     "T" => Object::text("form1[0].name[0]"),
//!     "FT" => Object::name("Tx"),
//!     "V" => Object::text("Grace"),
//! };
//! let catalog = dict! { "AcroForm" => dict! {
//!     "Fields" => vec![Object::from(name)],
//!     "XFA" => vec![
//!         Object::text("template"),
//!         Object::reference(5),
//!         Object::text("datasets"),
//!         Object::reference(6),
//!     ],
//! } };
//!
//! let budget = &mut Budget::default();
//! let xfa = Xfa::read(file, &catalog, Rules::Pdfium, budget, &mut ()).unwrap().unwrap();
//! assert_eq!(xfa.template(), &Part::Read { stopped: None });
//! assert_eq!(xfa.full_name(0).as_deref(), Some("form1[0].name[0]"));
//! assert_eq!(xfa.find("form1[0].name[0]"), Some(Found::Exact(0)));
//! assert_eq!(xfa.fields()[0].tooltip(), Some("Your name"));
//! // The AcroForm's second row is the template's one row, repeated.
//! assert_eq!(xfa.find("form1[0].row[1].n[0]"), Some(Found::OtherInstance(1)));
//!
//! assert_eq!(xfa.datasets(), &Part::Read { stopped: None });
//! let data = xfa.data();
//! assert_eq!(data.get("form1.name").unwrap().text(), Some("Ada"));
//! assert_eq!(data.get("form1.row[1].n").unwrap().text(), Some("2"));
//!
//! assert_eq!(xfa.value(0), Some(XfaValue::Text("Ada")));
//! assert_eq!(xfa.value(1), Some(XfaValue::Text("1")));
//! // The AcroForm's copy was changed, and the XFA's wasn't.
//! let form = Form::read(file, &catalog, Rules::Pdfium, budget).unwrap().unwrap();
//! assert_eq!(xfa.compare(&form, 0, budget).unwrap(), Some(Agreement::Differs));
//! ```

use std::fmt;

use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{self, Budget, Refused};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, ObjectId, Resolve, Streams, Unreadable, Why};

use crate::error::Error;
use crate::fault::Fault;
use crate::limits::Caps;
use crate::phases::phase;

mod compare;
mod datasets;
#[cfg(any(test, fuzzing))]
pub(crate) mod fuzz;
mod names;
mod packets;
mod template;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_compare;
#[cfg(test)]
mod tests_template;
#[cfg(test)]
mod tests_values;
mod values;
mod xml;

pub use compare::{Agreement, Untold};
pub use datasets::{DataKind, DataNode, Datasets};
pub use packets::{Packet, Packets};
pub use template::{Bind, Found, Presence, XfaField, XfaFieldKind};
pub use values::{NoValue, XfaItems, XfaValue};

use packets::gone_without;
use template::Fields;
use values::Bound;
use xml::{Element, Halt, Item, Xml};

/// The names of the packets that hold the form's template and its data.
const TEMPLATE: &str = "template";
const DATASETS: &str = "datasets";

/// The most bytes of a name a `Debug` prints.
const SHOWN: usize = 64;

/// A form's XFA copy as one read gives it: its packets, the fields its
/// template has, and the data its datasets hold.
///
/// `Debug` prints counts, and no text of the packets'.
#[derive(Clone)]
pub struct Xfa<'o> {
    packets: Packets<'o>,
    template: Part,
    fields: Fields,
    datasets: Part,
    data: Datasets,
    /// What each field is bound to in the data.
    values: Vec<Bound>,
}

impl<'o> Xfa<'o> {
    /// Reads the XFA of the document whose catalog is `catalog`; none where
    /// its form holds none ([`Packets::read`], whose words say what `rules`
    /// change).
    ///
    /// The template and the datasets are the first packets named `template`
    /// and `datasets`, or are both in the one stream that holds the whole; a
    /// second of either is told ([`Fault::XfaPacketTwice`]), and one of
    /// another name isn't looked in, whatever it holds. A packet's root
    /// is the part itself, or an `xdp` one of whose children is: a `template`
    /// in a namespace of XFA's templates whatever its version, or in none, and
    /// `datasets` in one of XFA's data. Another root is told
    /// ([`Fault::XfaUnread`]).
    ///
    /// Only UTF-8 is read, with a byte order mark or without. A packet that
    /// begins as UTF-16 or UTF-32 does, or whose declaration names an encoding
    /// but UTF-8 and US-ASCII, is told as unread, and one whose bytes stop
    /// being UTF-8 is read as far as that.
    ///
    /// The XML is read to its first error, to
    /// [`XFA_DEPTH`](crate::XFA_DEPTH) levels, and with
    /// [`XFA_BINDINGS`](crate::XFA_BINDINGS) namespaces bound at once, what
    /// came before kept and the [`Stop`] told ([`Fault::XfaStopped`]). An
    /// attribute that doesn't read is told ([`Fault::XfaAttribute`]) and the
    /// tag's others read, but a namespace bound after it isn't bound. How a
    /// field binds isn't taken for what it is with no such attribute
    /// ([`NoValue::AttributeUnread`]).
    ///
    /// A packet's bytes are work, and memory while it's read; each element,
    /// attribute and reference is a unit of work, and what's kept of them is
    /// memory. So is binding the fields to the data ([`value`](Self::value)): a
    /// unit of work each object of the template and each node, and each group
    /// one is looked for in.
    ///
    /// # Errors
    ///
    /// As [`Packets::read`]'s; and [`Error::Unreadable`] where a packet's data
    /// doesn't read for a reason that's the caller's, but for one past a
    /// stream's bound, which is [`Unread::TooLong`].
    pub fn read<O: Resolve<'o> + Streams, S: Sink<Fault> + ?Sized>(
        objects: O,
        catalog: &'o Dict,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<Self>, Error> {
        Self::read_under(objects, catalog, rules, &Caps::DEFAULT, budget, sink)
    }

    /// [`read`](Self::read), held to `caps`.
    pub(crate) fn read_under<O: Resolve<'o> + Streams, S: Sink<Fault> + ?Sized>(
        objects: O,
        catalog: &'o Dict,
        rules: Rules,
        caps: &Caps,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<Self>, Error> {
        let resolver: &dyn Resolve<'o> = &objects;
        let Some(packets) = Packets::read(resolver, catalog, rules, budget, sink)? else {
            return Ok(None);
        };
        phase!(DEBUG, "xfa", packets = packets.len());
        let mut parts = Parts::default();
        // What there is of a name with no stream, and what there isn't.
        let none = |name| match packets.lacks(name) {
            true => Part::Unread(Unread::NoStream),
            false => Part::Absent,
        };
        // One stream, or none where that has no number.
        let whole = packets.iter().next().filter(|_| packets.whole);
        let (template, datasets) = if let Some(packet) = whole {
            let end = parts.read(&objects, packet.stream(), None, caps, budget, sink)?;
            (end.of_template(&parts), end.of_datasets(&parts))
        } else {
            let mut read = |name: &'static str, sink: &mut S| {
                let mut named = packets.named(name).map(Packet::stream);
                let first = named.next();
                if let Some(twice) = named.next()
                    && sink.wants()
                {
                    let at = Place::new(Some(twice), None);
                    sink.fault(at, Fault::XfaPacketTwice(name));
                }
                first
                    .map(|stream| parts.read(&objects, stream, Some(name), caps, budget, sink))
                    .transpose()
            };
            let template = read(TEMPLATE, sink)?;
            let datasets = read(DATASETS, sink)?;
            (
                template.map_or_else(|| none(TEMPLATE), |end| end.of_template(&parts)),
                datasets.map_or_else(|| none(DATASETS), |end| end.of_datasets(&parts)),
            )
        };
        let (fields, outline) = parts.template.finish(budget);
        let data = parts.datasets.finish(budget)?;
        let values = values::bind(&fields, &outline, &template, &data, &datasets, budget)?;
        budget.release_memory(template::outlined(&outline));
        Ok(Some(Xfa {
            packets,
            template,
            fields,
            datasets,
            data,
            values,
        }))
    }

    /// The packets the XFA is in.
    #[must_use]
    pub const fn packets(&self) -> &Packets<'o> {
        &self.packets
    }

    /// Whether there's a template, and how far it read.
    #[must_use]
    pub const fn template(&self) -> &Part {
        &self.template
    }

    /// Whether there are datasets, and how far they read.
    #[must_use]
    pub const fn datasets(&self) -> &Part {
        &self.datasets
    }

    /// The data the datasets hold: empty where there are none, where they
    /// don't read, and where they hold none, which
    /// [`datasets`](Self::datasets) tells apart.
    #[must_use]
    pub const fn data(&self) -> &Datasets {
        &self.data
    }

    /// The template's fields, in its order: each `field`, and each `exclGroup`,
    /// the radio buttons in which are its own and no fields. Empty where
    /// there's no template, where it doesn't read, and where it has none,
    /// which [`template`](Self::template) tells apart.
    ///
    /// They're those in the template's subforms, areas, sets of subforms and
    /// pages; a prototype (`proto`) is no part of the form. An element is read
    /// in any version of the template's namespace, or in none, as one template
    /// may hold several.
    #[must_use]
    pub fn fields(&self) -> &[XfaField] {
        self.fields.list()
    }

    /// The full name an AcroForm gives the field at `index` in
    /// [`fields`](Self::fields), made when it's asked for: the names from the
    /// template's own subform down to it, joined with periods, each with its
    /// place (`form1[0].Row[1].cell[0]`), a period in a name written `\.`.
    ///
    /// It's the name Adobe's designer writes. A named object's place is among
    /// those of its name, and one with no name is `#` and its kind
    /// (`#subform[1]`), placed among all of that kind, named or not. They're
    /// counted in the object they're in; but an area (`area`), a set of
    /// subforms (`subformSet`), and any object with no name but a set of pages
    /// (`pageSet`) counts nothing of its own, what's in it counted as if
    /// beside it. What's drawn (`draw`) and a content area are counted too,
    /// and aren't fields.
    ///
    /// A subform the form repeats has the name of its first alone, as the
    /// template has it once.
    #[must_use]
    pub fn full_name(&self, index: usize) -> Option<String> {
        self.fields.full_name(index)
    }

    /// The template's field that an AcroForm's field of the full name `name`
    /// ([`Form::full_name`](crate::Form::full_name)) is: the one of that
    /// [full name](Self::full_name), the first if a template not made as the
    /// designer makes one has two; else the only one of that name without
    /// places (`form1.Row.cell` for `form1[0].Row[3].cell[0]`), where one
    /// field alone has it. None where there's no such field, or several could
    /// be it.
    ///
    /// Where the [`template`](Self::template) was read in part, one it has
    /// further on may have been the field too.
    ///
    /// It takes time as `name` is long, however many fields there are.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<Found> {
        self.fields.find(name)
    }
}

impl fmt::Debug for Xfa<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Xfa")
            .field("packets", &self.packets)
            .field("template", &self.template)
            .field("fields", &self.fields().len())
            .field("datasets", &self.datasets)
            .field("data", &self.data)
            .finish()
    }
}

/// Whether one part of the XFA, its template or its datasets, is there, and how
/// much of it was read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Part {
    /// The XFA has no such packet: none of its name, `template` or `datasets`,
    /// or, where it's one stream, no such element in it. An array's packet of
    /// another name isn't looked in, though it hold the whole.
    #[default]
    Absent,
    /// There's a packet, and nothing of the part was read.
    Unread(Unread),
    /// It was read: whole, or as far as a stop, with what came before kept.
    Read {
        /// What stopped the read inside the part.
        stopped: Option<Stop>,
    },
}

/// Why nothing of a part was read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unread {
    /// It has no stream: what its name comes with, or `/XFA` itself, is
    /// missing, damaged or something else, which [`Fault::XfaPairSkipped`],
    /// or [`Fault::DamagedObject`] or [`Fault::WrongType`], tells.
    NoStream,
    /// The packet's stream is damaged or through a filter that isn't decoded,
    /// which [`Fault::DamagedObject`] or [`Fault::Undecoded`] tells.
    Undecoded,
    /// The packet is longer than the call's bound on a stream, or than 4 GiB.
    TooLong,
    /// The packet isn't UTF-8.
    Encoding(Encoding),
    /// The packet's root element isn't the part's, nor one that holds it, or
    /// there is none.
    Root,
    /// The read stopped before the part began.
    Stopped(Stop),
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoStream => f.write_str("it has no stream"),
            Self::Undecoded => f.write_str("its stream doesn't decode"),
            Self::TooLong => f.write_str("it's longer than is read"),
            Self::Encoding(encoding) => write!(f, "it's in {encoding}, and only UTF-8 is read"),
            Self::Root => f.write_str("its root element is another"),
            Self::Stopped(stop) => write!(f, "{stop}"),
        }
    }
}

/// The encoding of a packet that isn't read, as its first bytes or its XML
/// declaration say.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Encoding {
    /// UTF-16, by its byte order mark or its zero bytes.
    Utf16,
    /// UTF-32, by its byte order mark or its zero bytes.
    Utf32,
    /// The one the declaration names, where that's a name an encoding may
    /// have: ASCII letters, digits, `.`, `_` and `-`, at most 40 of them.
    Declared(Box<str>),
    /// One that can't be told: a declaration that names none so, or a zero
    /// byte at the start where neither UTF-16 nor UTF-32 has it.
    Unknown,
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Utf16 => f.write_str("UTF-16"),
            Self::Utf32 => f.write_str("UTF-32"),
            Self::Declared(name) => write!(f, "{name}"),
            Self::Unknown => f.write_str("an unknown encoding"),
        }
    }
}

/// Where the read of a packet stopped, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Stop {
    /// The packet's stream.
    pub stream: ObjectId,
    /// The offset in the packet's decoded data.
    pub at: usize,
    /// What stopped it.
    pub why: StopWhy,
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { stream, at, why } = self;
        write!(
            f,
            "the XFA packet {stream} reads no further than byte {at}: {why}"
        )
    }
}

/// What stops the read of a packet's XML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum StopWhy {
    /// What's there isn't well-formed XML: an end tag that closes no element
    /// open, say.
    Syntax,
    /// The packet ends inside an element or its markup.
    EndsEarly,
    /// The bytes stop being UTF-8.
    NotUtf8,
    /// An element deeper than [`XFA_DEPTH`](crate::XFA_DEPTH).
    TooDeep,
    /// More namespaces bound at once than
    /// [`XFA_BINDINGS`](crate::XFA_BINDINGS).
    TooManyBindings,
}

impl fmt::Display for StopWhy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Syntax => "it isn't well-formed XML there",
            Self::EndsEarly => "it ends with an element open",
            Self::NotUtf8 => "its bytes aren't UTF-8 there",
            Self::TooDeep => "it nests deeper than is read",
            Self::TooManyBindings => "it binds more namespaces at once than are read",
        })
    }
}

/// The namespace of the `xdp` element that holds every packet.
const XDP: &[u8] = b"http://ns.adobe.com/xdp/";

/// The parts a read gathers.
#[derive(Default)]
struct Parts {
    template: template::Builder,
    datasets: datasets::Builder,
}

/// How the read of a packet ended.
enum End {
    /// Nothing of it was read, which is told.
    Unread(Unread),
    /// It was read, to its root's end or a stop.
    Read(Option<Stop>),
}

impl End {
    fn of_template(&self, parts: &Parts) -> Part {
        self.part(parts.template.begun(), parts.template.ended())
    }

    fn of_datasets(&self, parts: &Parts) -> Part {
        self.part(parts.datasets.begun(), parts.datasets.ended())
    }

    /// How far a part of the packet read, which began and ended as said.
    fn part(&self, begun: bool, ended: bool) -> Part {
        match self {
            Self::Unread(why) => Part::Unread(why.clone()),
            // A stop past the part's end cuts nothing of it.
            Self::Read(stopped) if begun => Part::Read {
                stopped: stopped.filter(|_| !ended),
            },
            Self::Read(Some(stop)) => Part::Unread(Unread::Stopped(*stop)),
            Self::Read(None) => Part::Absent,
        }
    }
}

impl Parts {
    /// Reads the packet `stream`: the part it's `named` for, or, where it's
    /// the whole of the XFA and has no name, both.
    fn read<S: Sink<Fault> + ?Sized>(
        &mut self,
        streams: &impl Streams,
        stream: ObjectId,
        named: Option<&'static str>,
        caps: &Caps,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<End, Error> {
        let whole = Place::new(Some(stream), None);
        let packet = match limits::decoded_charged(streams, stream, budget) {
            Ok(packet) => packet,
            Err(Refused::Unreadable(Unreadable {
                why: Why::Limit, ..
            })) => return Ok(unread(named, whole, Unread::TooLong, sink)),
            Err(refused) => {
                gone_without(stream, refused, sink)?;
                return Ok(End::Unread(Unread::Undecoded));
            }
        };
        phase!(DEBUG, "xfa_packet", bytes = packet.len());
        // Offsets and counts are kept in 32 bits.
        let end = match u32::try_from(packet.len()) {
            Ok(_) => self.packet(&packet, stream, named, caps, budget, sink),
            Err(_) => Ok(unread(named, whole, Unread::TooLong, sink)),
        };
        budget.release_memory(packet.len());
        end
    }

    /// [`read`](Self::read), of the packet's decoded bytes.
    fn packet<S: Sink<Fault> + ?Sized>(
        &mut self,
        packet: &[u8],
        stream: ObjectId,
        named: Option<&'static str>,
        caps: &Caps,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<End, Error> {
        let within = |start, end| Place::in_decoded(Some(stream), start, end);
        let read = Xml::open(packet, stream, caps, budget)
            .and_then(|mut xml| self.top(&mut xml, named, budget, sink));
        match read {
            Ok(true) => Ok(End::Read(None)),
            Ok(false) => Ok(unread(named, within(0, packet.len()), Unread::Root, sink)),
            Err(Halt::Budget(exhausted)) => Err(exhausted.into()),
            Err(Halt::Encoding(encoding, at)) => {
                let at = within(at.start, at.end);
                Ok(unread(named, at, Unread::Encoding(encoding), sink))
            }
            Err(Halt::Stop(stop)) => {
                if sink.wants() {
                    sink.fault(within(stop.at, stop.at), Fault::XfaStopped(stop));
                }
                Ok(End::Read(Some(stop)))
            }
        }
    }

    /// Reads a packet from its start through its root element's end, and
    /// what's there of the part it's `named` for, or of both: the root, or an
    /// `xdp`'s child. What follows the root isn't read. Whether the packet is
    /// what it should be: one that holds the part it's named for, or any of
    /// XFA's roots.
    fn top<S: Sink<Fault> + ?Sized>(
        &mut self,
        xml: &mut Xml<'_>,
        named: Option<&'static str>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<bool, Halt> {
        let tag = loop {
            match xml.next(budget, sink)? {
                Item::Start(tag) => break tag,
                Item::Done => return Ok(false),
                _ => {}
            }
        };
        let root = xml.element(&tag);
        if let Some(part) = part_of(&root) {
            if named.is_some_and(|named| named != part) {
                return Ok(false);
            }
            self.child(part, xml, named, budget, sink)?;
        } else if root.is(b"xdp", XDP) {
            while xml.level() > 0 {
                let Item::Start(tag) = xml.next(budget, sink)? else {
                    continue;
                };
                match part_of(&xml.element(&tag)) {
                    Some(part) => self.child(part, xml, named, budget, sink)?,
                    None => xml.skip(budget, sink)?,
                }
            }
        } else {
            return Ok(false);
        }
        Ok(match named {
            None => true,
            Some(TEMPLATE) => self.template.begun(),
            Some(_) => self.datasets.begun(),
        })
    }

    /// Reads the element that just started, which is `part`: the first of it,
    /// where the packet is read for it.
    fn child<S: Sink<Fault> + ?Sized>(
        &mut self,
        part: &'static str,
        xml: &mut Xml<'_>,
        named: Option<&'static str>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<(), Halt> {
        if named.is_some_and(|named| named != part) {
            return xml.skip(budget, sink);
        }
        if part == TEMPLATE && !self.template.begun() {
            return self.template.read(xml, budget, sink);
        }
        if part == DATASETS && !self.datasets.begun() {
            return self.datasets.read(xml, budget, sink);
        }
        xml.tell(sink, Fault::XfaPacketTwice(part));
        xml.skip(budget, sink)
    }
}

/// The part of the XFA `element` is, by its name.
fn part_of(element: &Element<'_>) -> Option<&'static str> {
    if element.is(b"datasets", datasets::NAMESPACE) {
        return Some(DATASETS);
    }
    let template = element.local == b"template" && template::is_templates(element);
    template.then_some(TEMPLATE)
}

/// Tells, and gives, that nothing of the packet `named` so was read.
fn unread<S: Sink<Fault> + ?Sized>(
    named: Option<&'static str>,
    at: Place,
    why: Unread,
    sink: &mut S,
) -> End {
    if sink.wants() {
        let fault = Fault::XfaUnread {
            packet: named,
            why: why.clone(),
        };
        sink.fault(at, fault);
    }
    End::Unread(why)
}
