//! A form's XFA copy, read and never written (`xfa`): the packets of the
//! form's `/XFA`, and what the datasets packet holds (ISO 32000-1, §12.7.8;
//! ISO 32000-2, §12.7.3, Table 224, and Annex K, which deprecates it).
//!
//! A hybrid form holds each field twice: in `/AcroForm /Fields`, which
//! [`Form`](crate::Form) reads, and in XFA's own XML, a template and its data.
//! [`Packets::read`] finds the packets, each an XML document or a piece of
//! one, by name, and decodes none until its [`data`](Packet::data) is asked
//! for. [`Xfa::read`] reads the datasets packet's XML as [`Datasets`]: the
//! data's groups and values, each at its path.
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
//! use pdf_forms::pdf_objects::limits::Budget;
//! use pdf_forms::pdf_objects::pdf_tokenizer::Rules;
//! use pdf_forms::pdf_objects::{Object, ObjectId, WithStreams, dict, resolve_fn};
//! use pdf_forms::xfa::{Part, Xfa};
//!
//! let packet = br#"<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/">
//!   <xfa:data><form1><name>Ada</name><row><n>1</n></row><row><n>2</n></row></form1></xfa:data>
//! </xfa:datasets>"#;
//! let stream = Object::stream(dict! {});
//! let objects = resolve_fn(|id: ObjectId| (id.number == 5).then_some(&stream));
//! let file = WithStreams::new(objects, |_: ObjectId, _: usize| Ok(packet.to_vec()));
//! let catalog = dict! { "AcroForm" => dict! {
//!     "XFA" => vec![Object::text("datasets"), Object::reference(5)],
//! } };
//!
//! let budget = &mut Budget::default();
//! let xfa = Xfa::read(file, &catalog, Rules::Pdfium, budget, &mut ()).unwrap().unwrap();
//! assert_eq!(xfa.datasets(), &Part::Read { stopped: None });
//! let data = xfa.data();
//! assert_eq!(data.get("form1.name").unwrap().text(), Some("Ada"));
//! assert_eq!(data.get("form1.row[1].n").unwrap().text(), Some("2"));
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

mod datasets;
#[cfg(any(test, fuzzing))]
pub(crate) mod fuzz;
mod names;
mod packets;
#[cfg(test)]
mod tests;
mod xml;

pub use datasets::{DataKind, DataNode, Datasets};
pub use packets::{Packet, Packets};

use packets::gone_without;
use xml::{Halt, Item, Xml};

/// The name of the packet that holds the form's data.
const DATASETS: &str = "datasets";

/// The most bytes of a name a `Debug` prints.
const SHOWN: usize = 64;

/// A form's XFA copy as one read gives it: its packets, and the data the
/// datasets packet holds.
///
/// `Debug` prints counts, and no text of the packets'.
#[derive(Debug, Clone)]
pub struct Xfa<'o> {
    packets: Packets<'o>,
    datasets: Part,
    data: Datasets,
}

impl<'o> Xfa<'o> {
    /// Reads the XFA of the document whose catalog is `catalog`; none where
    /// its form holds none ([`Packets::read`], whose words say what `rules`
    /// change).
    ///
    /// The datasets are the first packet named `datasets`, or are in the one
    /// stream that holds the whole; a second is told
    /// ([`Fault::XfaPacketTwice`]). The packet's root is `datasets`, or an
    /// `xdp` one of whose children is, in a namespace of XFA's data whatever
    /// its version. Another root is told ([`Fault::XfaUnread`]).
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
    /// tag's others read, but a namespace bound after it isn't bound.
    ///
    /// A packet's bytes are work, and memory while it's read; each element,
    /// attribute and reference is a unit of work, and what's kept of them is
    /// memory.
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
        let mut found: Vec<ObjectId> = match packets.whole {
            true => packets.iter().map(Packet::stream).collect(),
            false => (packets.named(DATASETS).take(2))
                .map(Packet::stream)
                .collect(),
        };
        if found.len() > 1
            && let Some(twice) = found.pop()
            && sink.wants()
        {
            let at = Place::new(Some(twice), None);
            sink.fault(at, Fault::XfaPacketTwice(DATASETS));
        }
        let mut data = Datasets::default();
        let datasets = match found.pop() {
            Some(stream) => {
                let whole = packets.whole;
                read_datasets(&objects, stream, whole, caps, &mut data, budget, sink)?
            }
            None => Part::Absent,
        };
        Ok(Some(Xfa {
            packets,
            datasets,
            data,
        }))
    }

    /// The packets the XFA is in.
    #[must_use]
    pub const fn packets(&self) -> &Packets<'o> {
        &self.packets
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
}

/// Whether one part of the XFA, such as its datasets, is there, and how much of
/// it was read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Part {
    /// The XFA has no such packet.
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
/// What the namespaces of a template begin with, the version after it.
const TEMPLATE: &[u8] = b"http://www.xfa.org/schema/xfa-template/";

/// Reads the datasets in the packet `stream` into `data`: that packet's, or,
/// where it's the `whole` of the XFA, one it may not have.
fn read_datasets<S: Sink<Fault> + ?Sized>(
    streams: &impl Streams,
    stream: ObjectId,
    whole: bool,
    caps: &Caps,
    data: &mut Datasets,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Part, Error> {
    let packet = match limits::decoded_charged(streams, stream, budget) {
        Ok(packet) => packet,
        Err(Refused::Unreadable(Unreadable {
            why: Why::Limit, ..
        })) => {
            return Ok(unread(
                Place::new(Some(stream), None),
                Unread::TooLong,
                sink,
            ));
        }
        Err(refused) => {
            gone_without(stream, refused, sink)?;
            return Ok(Part::Unread(Unread::Undecoded));
        }
    };
    phase!(DEBUG, "xfa_datasets", bytes = packet.len());
    // Offsets and counts are kept in 32 bits.
    let part = if u32::try_from(packet.len()).is_err() {
        Ok(unread(
            Place::new(Some(stream), None),
            Unread::TooLong,
            sink,
        ))
    } else {
        datasets_in(&packet, stream, whole, caps, data, budget, sink)
    };
    budget.release_memory(packet.len());
    part
}

/// [`read_datasets`], of the packet's decoded bytes.
fn datasets_in<S: Sink<Fault> + ?Sized>(
    packet: &[u8],
    stream: ObjectId,
    whole: bool,
    caps: &Caps,
    data: &mut Datasets,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Part, Error> {
    let mut builder = datasets::Builder::default();
    let read = Xml::open(packet, stream, caps, budget)
        .and_then(|mut xml| packet_top(&mut xml, &mut builder, budget, sink));
    let (begun, ended) = (builder.begun(), builder.ended());
    *data = builder.finish(budget)?;
    let within = |start, end| Place::in_decoded(Some(stream), start, end);
    let (root, stopped) = match read {
        Ok(root) => (root, None),
        Err(Halt::Budget(exhausted)) => return Err(exhausted.into()),
        Err(Halt::Encoding(encoding, at)) => {
            let at = within(at.start, at.end);
            return Ok(unread(at, Unread::Encoding(encoding), sink));
        }
        Err(Halt::Stop(stop)) => {
            if sink.wants() {
                sink.fault(within(stop.at, stop.at), Fault::XfaStopped(stop));
            }
            (Root::Other, Some(stop))
        }
    };
    Ok(match (begun, stopped) {
        // A stop past the part's end cuts nothing of it.
        (true, stopped) => Part::Read {
            stopped: stopped.filter(|_| !ended),
        },
        (false, Some(stop)) => Part::Unread(Unread::Stopped(stop)),
        (false, None) if whole && root == Root::Xfa => Part::Absent,
        (false, None) => unread(within(0, packet.len()), Unread::Root, sink),
    })
}

/// What a packet's root element is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Root {
    /// One of XFA's: an `xdp`, a `template`, or the `datasets`.
    Xfa,
    /// Another, or none.
    Other,
}

/// Tells, and gives, that nothing of the datasets was read.
fn unread<S: Sink<Fault> + ?Sized>(at: Place, why: Unread, sink: &mut S) -> Part {
    if sink.wants() {
        let fault = Fault::XfaUnread {
            packet: DATASETS,
            why: why.clone(),
        };
        sink.fault(at, fault);
    }
    Part::Unread(why)
}

/// Reads a packet from its start through its root element's end, giving the
/// datasets there, the root or an `xdp`'s child, to `builder`. What follows
/// the root isn't read.
fn packet_top<S: Sink<Fault> + ?Sized>(
    xml: &mut Xml<'_>,
    builder: &mut datasets::Builder,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Root, Halt> {
    let tag = loop {
        match xml.next(budget, sink)? {
            Item::Start(tag) => break tag,
            Item::Done => return Ok(Root::Other),
            _ => {}
        }
    };
    let root = xml.element(&tag);
    if root.is(b"datasets", datasets::NAMESPACE) {
        builder.read(xml, budget, sink)?;
        return Ok(Root::Xfa);
    }
    if root.is(b"template", TEMPLATE) || root.local == b"template" && root.namespace.is_none() {
        return Ok(Root::Xfa);
    }
    if !root.is(b"xdp", XDP) {
        return Ok(Root::Other);
    }
    while xml.level() > 0 {
        let Item::Start(tag) = xml.next(budget, sink)? else {
            continue;
        };
        if !xml.element(&tag).is(b"datasets", datasets::NAMESPACE) {
            xml.skip(budget, sink)?;
        } else if !builder.begun() {
            builder.read(xml, budget, sink)?;
        } else {
            xml.tell(sink, Fault::XfaPacketTwice(DATASETS));
            xml.skip(budget, sink)?;
        }
    }
    Ok(Root::Xfa)
}
