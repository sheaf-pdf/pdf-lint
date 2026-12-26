//! What a file's XMP metadata claims it conforms to (ISO 32000-2, 14.3.2):
//! PDF/A (ISO 19005), PDF/UA (ISO 14289) and PDF/VT (ISO 16612-2), each claim
//! an attribute or an element, under any prefix bound to its namespace.
//!
//! [`read`] reads a packet as XML, on quick-xml, for the first value of each
//! claim, as written, so one bad value doesn't lose another;
//! [`Claims::conformance`] reads PDF/A's and PDF/UA's as what they say.
//! [`metadata_stream`] says which stream holds a file's packet, for a caller
//! to decode: a reading's `decoded` gives its data, decrypted if a password
//! opened the file. [`read_from`] does both and reads the packet, through
//! what gives the file's objects and its streams' data (pdf-objects'
//! [`Streams`]).
//!
//! [`write()`] writes a packet of claims, which [`read`] reads back as they
//! are, for a file's `/Metadata` stream, and refuses a value that wouldn't
//! read back so ([`WriteError`]).
//!
//! A claim is the file's own word, and nothing here holds a file to it.
//!
//! The reader goes on past what it can: an attribute that doesn't read, a
//! value that doesn't, or one that holds an element beside its text, is a
//! [`Fault`] and the walk goes on, so a claim elsewhere still counts. Past
//! that, XML that stops making sense or a packet past its caps (the
//! budget's [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes),
//! [`XMP_DEPTH`](crate::XMP_DEPTH), [`XMP_BINDINGS`](crate::XMP_BINDINGS))
//! is an [`Error`], holding what was read before it. No DOCTYPE is read: an
//! entity it declares isn't expanded, and only the five XML predefines, and
//! character references, stand for anything.

use std::borrow::Cow;
use std::fmt;
use std::fmt::Write as _;

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink, quote, quote_max};
use pdf_objects::limits::{self, Budget, BudgetExhausted, Refused};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::ObjectStore;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Stream, Streams, Unreadable, Why, dict};
use quick_xml::NsReader;
use quick_xml::encoding::EncodingError;
use quick_xml::errors::Error as XmlError;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::{LocalName, Namespace, NamespaceError, ResolveResult};

use crate::info::{Len, len};
use crate::limits::Caps;
use crate::phases::phase;
use crate::{ByRef, Fault, telling};

mod metadata;
#[cfg(test)]
mod tests;

#[cfg(any(test, fuzzing))]
pub(crate) use metadata::read_metadata_under;
pub use metadata::{
    InfoField, Metadata, check_info_sync, date_to_xmp, read_metadata, read_metadata_from,
    write_metadata, xmp_to_date,
};

/// PDF/A's namespace, by which its claims are read, and which a packet
/// written binds.
const PDFA: &str = "http://www.aiim.org/pdfa/ns/id/";
/// PDF/UA's.
const PDFUA: &str = "http://www.aiim.org/pdfua/ns/id/";
/// PDF/VT's.
const PDFVT: &str = "http://www.npes.org/pdfvt/ns/id/";

/// What a packet claims: the first value of each, as written but for the
/// white space round it, and an attribute's value normalized as XML has it.
/// A packet's values needn't say anything, as `conformance=""` or `part="9"`,
/// so a value is held as it is, and [`Claims::conformance`] reads it. Its
/// `Debug` gives each value's length, not the value, which is the file's
/// metadata and may be decrypted.
#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Claims {
    /// `part` in PDF/A's namespace: 3 for PDF/A-3.
    pub pdfa_part: Option<String>,
    /// `conformance` in PDF/A's namespace: `B` for PDF/A-3b.
    pub pdfa_conformance: Option<String>,
    /// `rev` in PDF/A's namespace: the year of the part's edition.
    pub pdfa_rev: Option<String>,
    /// `part` in PDF/UA's namespace: 1 for PDF/UA-1.
    pub pdfua_part: Option<String>,
    /// `rev` in PDF/UA's namespace: the year of the part's edition.
    pub pdfua_rev: Option<String>,
    /// `GTS_PDFVTVersion` in PDF/VT's namespace: `PDF/VT-2` for PDF/VT-2.
    pub pdfvt_version: Option<String>,
}

/// One of the values [`Claims`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
    APart,
    AConformance,
    ARev,
    UaPart,
    UaRev,
    VtVersion,
}

impl Claim {
    /// Every claim, in the order [`Claims`] lists them.
    const ALL: [Claim; 6] = [
        Claim::APart,
        Claim::AConformance,
        Claim::ARev,
        Claim::UaPart,
        Claim::UaRev,
        Claim::VtVersion,
    ];

    /// The claim a name is, by its namespace; none for any other, or for a
    /// prefix bound to nothing, which isn't in a namespace.
    fn of(namespace: ResolveResult, name: LocalName) -> Option<Claim> {
        const A: &[u8] = PDFA.as_bytes();
        const UA: &[u8] = PDFUA.as_bytes();
        const VT: &[u8] = PDFVT.as_bytes();
        let ResolveResult::Bound(Namespace(namespace)) = namespace else {
            return None;
        };
        match (namespace, name.as_ref()) {
            (A, b"part") => Some(Claim::APart),
            (A, b"conformance") => Some(Claim::AConformance),
            (A, b"rev") => Some(Claim::ARev),
            (UA, b"part") => Some(Claim::UaPart),
            (UA, b"rev") => Some(Claim::UaRev),
            (VT, b"GTS_PDFVTVersion") => Some(Claim::VtVersion),
            _ => None,
        }
    }

    /// Its namespace, and its name as [`write()`] writes it, under the prefix
    /// it binds that namespace to: what [`Claim::of`] reads, backwards.
    const fn written(self) -> (&'static str, &'static str) {
        match self {
            Claim::APart => (PDFA, "pdfaid:part"),
            Claim::AConformance => (PDFA, "pdfaid:conformance"),
            Claim::ARev => (PDFA, "pdfaid:rev"),
            Claim::UaPart => (PDFUA, "pdfuaid:part"),
            Claim::UaRev => (PDFUA, "pdfuaid:rev"),
            Claim::VtVersion => (PDFVT, "pdfvtid:GTS_PDFVTVersion"),
        }
    }
}

impl Claims {
    /// `claim`'s value.
    fn value(&self, claim: Claim) -> Option<&str> {
        match claim {
            Claim::APart => self.pdfa_part.as_deref(),
            Claim::AConformance => self.pdfa_conformance.as_deref(),
            Claim::ARev => self.pdfa_rev.as_deref(),
            Claim::UaPart => self.pdfua_part.as_deref(),
            Claim::UaRev => self.pdfua_rev.as_deref(),
            Claim::VtVersion => self.pdfvt_version.as_deref(),
        }
    }

    /// Where `claim`'s value goes.
    fn slot(&mut self, claim: Claim) -> &mut Option<String> {
        match claim {
            Claim::APart => &mut self.pdfa_part,
            Claim::AConformance => &mut self.pdfa_conformance,
            Claim::ARev => &mut self.pdfa_rev,
            Claim::UaPart => &mut self.pdfua_part,
            Claim::UaRev => &mut self.pdfua_rev,
            Claim::VtVersion => &mut self.pdfvt_version,
        }
    }

    /// Holds `value`, trimmed, unless `claim` has its first value. Only
    /// ASCII's white space is taken off: a no-break space isn't XML's, and
    /// what's written with one isn't the value without it.
    fn set(&mut self, claim: Claim, value: &str) {
        let slot = self.slot(claim);
        if slot.is_none() {
            *slot = Some(value.trim_ascii().to_string());
        }
    }

    /// PDF/A's and PDF/UA's claims as what they say: a number for a part, a
    /// letter for a level. A level without a part is no PDF/A claim, though
    /// it's read. Any that says neither is an error here, where `Claims`
    /// still has the others.
    ///
    /// # Errors
    ///
    /// The first [`ClaimError`] of PDF/A's part, its level and PDF/UA's part,
    /// in that order: [`ClaimError::Part`] for a part that isn't a number,
    /// [`ClaimError::Level`] for a level that isn't one letter.
    pub fn conformance(&self) -> Result<Conformance, ClaimError> {
        let number = |claim, value: &Option<String>| {
            (value.as_deref())
                .map(|value| number(claim, value))
                .transpose()
        };
        let part = number("pdfaid:part", &self.pdfa_part)?;
        let level = self.pdfa_conformance.as_deref().map(letter).transpose()?;
        Ok(Conformance {
            pdfa: part.map(|part| PdfA { part, level }),
            pdfua: number("pdfuaid:part", &self.pdfua_part)?.map(PdfUa::new),
        })
    }
}

/// What a value of a part, of the claim named `claim`, says.
fn number(claim: &'static str, value: &str) -> Result<u32, ClaimError> {
    (value.parse()).map_err(|_| ClaimError::Part {
        claim,
        value: value.to_string(),
    })
}

/// A conformance level: one letter, upper case.
fn letter(value: &str) -> Result<char, ClaimError> {
    let mut chars = value.chars();
    (chars.next())
        .filter(|c| c.is_ascii_alphabetic() && chars.next().is_none())
        .map(|c| c.to_ascii_uppercase())
        .ok_or_else(|| ClaimError::Level {
            value: value.to_string(),
        })
}

/// A file's conformance claims, read ([`Claims::conformance`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Conformance {
    /// `pdfaid:part`, with its level.
    pub pdfa: Option<PdfA>,
    /// `pdfuaid:part`.
    pub pdfua: Option<PdfUa>,
}

/// A PDF/A claim: `pdfaid:part` and `pdfaid:conformance`. PDF/A-2b is part 2,
/// level `B`; PDF/A-4 may give no level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PdfA {
    /// The part.
    pub part: u32,
    /// The level, upper case.
    pub level: Option<char>,
}

impl PdfA {
    /// The claim of `part` and `level`, which is taken to upper case.
    #[must_use]
    pub fn new(part: u32, level: Option<char>) -> PdfA {
        PdfA {
            part,
            level: level.map(|level| level.to_ascii_uppercase()),
        }
    }
}

/// As the claim is named: "PDF/A-2b", "PDF/A-4".
impl fmt::Display for PdfA {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PDF/A-{}", self.part)?;
        match self.level {
            Some(level) => write!(f, "{}", level.to_ascii_lowercase()),
            None => Ok(()),
        }
    }
}

/// A PDF/UA claim: `pdfuaid:part`. PDF/UA-1 is part 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PdfUa {
    /// The part.
    pub part: u32,
}

impl PdfUa {
    /// The claim of `part`.
    #[must_use]
    pub const fn new(part: u32) -> PdfUa {
        PdfUa { part }
    }
}

/// As the claim is named: "PDF/UA-1".
impl fmt::Display for PdfUa {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PDF/UA-{}", self.part)
    }
}

/// A claim whose value doesn't say what it's for. Its `Debug` gives the
/// value's length, not the value, as [`Claims`]' does. Its words quote the
/// value as pdf-objects' [`quote`] does, escaped and cut at 40 bytes,
/// between quotation marks.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ClaimError {
    /// A part that isn't a number.
    #[error("{claim} {:?} isn't a number", quote(.value.as_bytes()))]
    Part {
        /// Which claim it is, as it's usually prefixed: `pdfaid:part` or
        /// `pdfuaid:part`.
        claim: &'static str,
        /// The value, as written.
        value: String,
    },
    /// A level that isn't one letter.
    #[error("pdfaid:conformance {:?} isn't a letter", quote(.value.as_bytes()))]
    Level {
        /// The value, as written.
        value: String,
    },
}

/// Why a packet was read no further. What it read up to there is the error's
/// [`read`](Error::read), for a caller to take or leave. Its `Debug` holds
/// none of the packet's text: [`Claims`]' and [`XmpWhy`]'s give lengths. Its
/// words say where it stopped, and its `source()` is why
/// ([`pdf_objects::chain`] writes both).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("XMP metadata reads no further than byte {at}")]
#[non_exhaustive]
pub struct Error {
    /// What it claimed before there.
    pub read: Claims,
    /// The offset in the packet where it stopped.
    pub at: usize,
    /// Why it stopped.
    #[source]
    pub why: XmpWhy,
}

/// What stopped a packet being read. Its `Debug` gives the XML reader's
/// words by their length, not the words, which quote the packet.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum XmpWhy {
    /// It's longer than the budget's
    /// [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes): the rest
    /// isn't read, or, read through a file's streams ([`read_from`]), none of
    /// it.
    #[error("it's longer than is read")]
    TooLong,
    /// The call's budget ran out ([`read_from`]): the packet is longer than
    /// the memory left, or what a decode of it that failed wrote is past the
    /// work left. Nothing is read.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// An element below [`XMP_DEPTH`](crate::XMP_DEPTH) levels.
    #[error("it nests deeper than is read")]
    TooDeep,
    /// More namespaces bound at once than
    /// [`XMP_BINDINGS`](crate::XMP_BINDINGS).
    #[error("it binds more namespaces at once than are read")]
    TooManyBindings,
    /// What isn't XML, in the XML reader's words, which quote the packet:
    /// held as the reader gave them, and said as pdf-objects'
    /// [`quote_max`] quotes them, escaped and cut at 160 bytes.
    #[error("{}", quote_max(.0.as_bytes(), XML_WORDS))]
    Xml(String),
    /// The way to the packet's stream, or the stream's data, doesn't read
    /// ([`read_from`]): an object on the way as the resolver says, or the
    /// data as what gives it says, their words and their `source()`.
    /// Nothing is read.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
}

/// The most of the XML reader's words [`XmpWhy::Xml`] says: they name
/// the packet's elements and attributes, so are longer than the 40 bytes
/// a message quotes of a file, and are cut past these.
const XML_WORDS: usize = 160;

impl fmt::Debug for Claims {
    /// Each value's length; not the values, which may be decrypted.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Claims")
            .field("pdfa_part", &len(&self.pdfa_part))
            .field("pdfa_conformance", &len(&self.pdfa_conformance))
            .field("pdfa_rev", &len(&self.pdfa_rev))
            .field("pdfua_part", &len(&self.pdfua_part))
            .field("pdfua_rev", &len(&self.pdfua_rev))
            .field("pdfvt_version", &len(&self.pdfvt_version))
            .finish()
    }
}

impl fmt::Debug for ClaimError {
    /// Which claim, and its value's length; not the value.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClaimError::Part { claim, value } => f
                .debug_struct("Part")
                .field("claim", claim)
                .field("value", &Len(value.len()))
                .finish(),
            ClaimError::Level { value } => f
                .debug_struct("Level")
                .field("value", &Len(value.len()))
                .finish(),
        }
    }
}

impl fmt::Debug for XmpWhy {
    /// Which, and the XML reader's words by their length; not the words.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            XmpWhy::TooLong => f.write_str("TooLong"),
            XmpWhy::Budget(spent) => f.debug_tuple("Budget").field(spent).finish(),
            XmpWhy::TooDeep => f.write_str("TooDeep"),
            XmpWhy::TooManyBindings => f.write_str("TooManyBindings"),
            XmpWhy::Xml(words) => f.debug_tuple("Xml").field(&Len(words.len())).finish(),
            XmpWhy::Unreadable(unreadable) => {
                f.debug_tuple("Unreadable").field(unreadable).finish()
            }
        }
    }
}

/// A claim's element being read, whose value is its text.
struct Open {
    claim: Claim,
    /// How many elements are open in it, its own among them, so its own
    /// text is what stands at that level.
    level: usize,
    /// Its own text, so far.
    text: String,
    /// Whether an element is in it.
    element: bool,
    /// Whether its value didn't read, which was said: nothing more is.
    lost: bool,
    /// Where its start tag begins.
    start: usize,
}

/// What `xml`, an XMP packet, claims: each claim's first value, as an
/// attribute or an element, under any prefix bound to its namespace.
///
/// An element's value is its text: what's written at its own level, its
/// references and CDATA among it, and comments and processing instructions
/// no part of it. Written as an empty element, `<pdfaid:part/>`, it's as
/// it is written open and closed, an empty value. An element in it makes it
/// RDF's other kind of value, not text: with text of its own beside it,
/// more than white space, its value is mixed, told, and with white space
/// alone, it's structured, not told; neither is taken, so a value after it
/// counts. What's in the element in it is no part of its value, but a claim
/// there is read as its own. A claim's element whose claim has its value,
/// when the element starts, isn't read.
///
/// `stream` is the stream `xml` is the decoded data of, as [`metadata_stream`]
/// gives it and [`read_from`] reads it. `sink` hears what's read past, each
/// [`Place`] in decoded data ([`Place::decoded`]): its offsets in `xml`, and
/// that stream, as its object and as the data's stream. Given none, a place
/// has the offsets in `xml` alone, and never one in the file
/// ([`Place::at`]):
///
/// - [`Fault::XmpNotUtf8`]: a packet whose first bytes say it isn't UTF-8,
///   as XML tells an encoding from them: a mark of UTF-16 or UTF-32, at the
///   mark, or a zero byte among the first four, at those. Nothing's read, so
///   with `()` as the sink it reads as a packet that claims nothing. A
///   caller that must tell the two apart passes a sink;
/// - [`Fault::XmpAttribute`]: an attribute that doesn't read, with no quotes
///   or no value or given twice. The tag's others are read, as XML's reader
///   can go on, but a namespace bound after one that doesn't read isn't bound;
/// - [`Fault::XmpValue`]: a claim's value that doesn't read, with an entity
///   that isn't one of XML's five, an `&` that starts no reference, or that
///   isn't UTF-8. It's as though it weren't written, so a value after it
///   counts, and nothing more is told of it. An `&` elsewhere in the
///   packet's text, as in a title or in an element in a claim's, is passed;
/// - [`Fault::XmpMixed`]: a claim's element holding an element beside text
///   of its own, from its start tag to its end tag.
///
/// A packet may end with elements still open, and an element's value counts
/// once it closes: one left open, at the end or where an error stops the
/// read, is neither taken nor told.
///
/// A claim elsewhere counts past an attribute that doesn't read, and a
/// comment claims nothing:
///
/// ```
/// use pdf_semantics::pdf_objects::limits::Budget;
/// use pdf_semantics::xmp::{self, PdfA};
///
/// let packet = br#"<rdf:Description xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
///     xmlns:a="http://www.aiim.org/pdfa/ns/id/" a:part="2" oops=1>
///     <a:conformance> b </a:conformance>
///     <!-- <a:part>3</a:part> -->
/// </rdf:Description>"#;
///
/// let claims = xmp::read(packet, None, &Budget::default(), &mut ()).unwrap();
/// assert_eq!(claims.pdfa_part.as_deref(), Some("2"));
/// assert_eq!(claims.pdfa_conformance.as_deref(), Some("b"));
///
/// let pdfa: PdfA = claims.conformance().unwrap().pdfa.unwrap();
/// assert_eq!(pdfa.to_string(), "PDF/A-2b");
/// ```
///
/// # Errors
///
/// An [`Error`] holding what was read before it and where it stopped:
/// [`XmpWhy::TooLong`] for a packet past `budget`'s
/// [`stream_bytes`](Budget::stream_bytes), read as far as that;
/// [`XmpWhy::TooDeep`] for an element below [`XMP_DEPTH`](crate::XMP_DEPTH)
/// levels; [`XmpWhy::TooManyBindings`] for more namespaces bound at once
/// than [`XMP_BINDINGS`](crate::XMP_BINDINGS); and [`XmpWhy::Xml`] for what
/// isn't XML, in the XML reader's words.
// A packet's read once a file, and its error holds what's read.
#[allow(clippy::result_large_err)]
pub fn read<S: Sink<Fault> + ?Sized>(
    xml: &[u8],
    stream: Option<ObjectId>,
    budget: &Budget,
    sink: &mut S,
) -> Result<Claims, Error> {
    read_under(xml, stream, &Caps::DEFAULT, budget.stream_bytes(), sink)
}

/// [`read`] under `caps`, `bytes` read at most.
#[allow(clippy::result_large_err)]
pub(crate) fn read_under<S: Sink<Fault> + ?Sized>(
    xml: &[u8],
    stream: Option<ObjectId>,
    caps: &Caps,
    bytes: usize,
    sink: &mut S,
) -> Result<Claims, Error> {
    phase!(DEBUG, "read", bytes = xml.len());
    read_as(xml, stream, caps, bytes, sink, false)
}

/// [`read_under`], and with `expand`, each empty element given by the XML
/// reader as a start tag and an end tag, which reads the same: the fuzz
/// body's check that the two forms are read alike.
#[allow(clippy::result_large_err)]
pub(crate) fn read_as<S: Sink<Fault> + ?Sized>(
    xml: &[u8],
    stream: Option<ObjectId>,
    caps: &Caps,
    bytes: usize,
    sink: &mut S,
    expand: bool,
) -> Result<Claims, Error> {
    let mut claims = Claims::default();
    if let Some(end) = not_utf8(xml) {
        tell(sink, stream, 0, end, Fault::XmpNotUtf8);
        return Ok(claims);
    }
    let cut = xml.len() > bytes;
    let data = &xml[..xml.len().min(bytes)];
    let mut reader = NsReader::from_reader(data);
    reader.config_mut().allow_dangling_amp = true;
    reader.config_mut().expand_empty_elements = expand;
    (reader.resolver_mut()).set_max_declarations_per_element(caps.xmp_bindings);
    let depth = caps.xmp_depth.min(usize::from(u16::MAX) - 1);
    // How many namespaces each element open has bound, and them all.
    let (mut levels, mut bindings): (Vec<usize>, usize) = (Vec::new(), 0);
    // The claims' elements open, innermost last: at most one a level.
    let mut open: Vec<Open> = Vec::new();
    loop {
        let start = reader.buffer_position() as usize;
        let stop = |read: Claims, at, why| Err(Error { read, at, why });
        let event = match reader.read_event() {
            Ok(event) => event,
            // A tag, or the like, is what a cut packet may end on.
            Err(XmlError::Syntax(_)) if cut => {
                return stop(claims, data.len(), XmpWhy::TooLong);
            }
            Err(XmlError::Namespace(NamespaceError::TooManyDeclarations(_))) => {
                return stop(claims, start, XmpWhy::TooManyBindings);
            }
            Err(error) => {
                let at = reader.error_position() as usize;
                return stop(claims, at, XmpWhy::Xml(error.to_string()));
            }
        };
        let end = reader.buffer_position() as usize;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                if levels.len() >= depth {
                    return stop(claims, start, XmpWhy::TooDeep);
                }
                let bound = bound(tag);
                if bindings + bound > caps.xmp_bindings {
                    return stop(claims, start, XmpWhy::TooManyBindings);
                }
                for attribute in tag.attributes() {
                    let Ok(attribute) = attribute else {
                        tell(sink, stream, start, end, Fault::XmpAttribute);
                        continue;
                    };
                    let (namespace, name) = reader.resolver().resolve_attribute(attribute.key);
                    let Some(claim) = Claim::of(namespace, name) else {
                        continue;
                    };
                    if claims.slot(claim).is_some() {
                        continue;
                    }
                    match attribute.normalized_value(quick_xml::XmlVersion::Implicit1_0) {
                        Ok(value) => claims.set(claim, &value),
                        Err(_) => tell(sink, stream, start, end, Fault::XmpValue),
                    }
                }
                // The innermost claim's element holds it; each outside that
                // holds the innermost's, marked when it started.
                if let Some(innermost) = open.last_mut() {
                    innermost.element = true;
                }
                let (namespace, name) = reader.resolver().resolve_element(tag.name());
                let claim =
                    Claim::of(namespace, name).filter(|claim| claims.slot(*claim).is_none());
                if matches!(event, Event::Start(_)) {
                    levels.push(bound);
                    bindings += bound;
                    open.extend(claim.map(|claim| Open {
                        claim,
                        level: levels.len(),
                        text: String::new(),
                        element: false,
                        lost: false,
                        start,
                    }));
                } else if let Some(claim) = claim {
                    // As it's written open and closed: an empty value.
                    claims.set(claim, "");
                }
            }
            // Text only starts with `&` where that starts no reference.
            Event::Text(text) => {
                if let Some(value) = own(&mut open, levels.len()) {
                    match text.starts_with(b"&") {
                        true => lose(value, sink, stream, start..end),
                        false => push(value, text.xml10_content(), sink, stream, start..end),
                    }
                }
            }
            Event::CData(text) => {
                if let Some(value) = own(&mut open, levels.len()) {
                    push(value, text.xml10_content(), sink, stream, start..end);
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(value) = own(&mut open, levels.len()) {
                    match character(reference) {
                        Some(character) => value.text.push_str(&character),
                        None => lose(value, sink, stream, start..end),
                    }
                }
            }
            Event::End(_) => {
                let level = levels.len();
                bindings -= levels.pop().unwrap_or(0);
                if let Some(value) = open.pop_if(|value| value.level == level) {
                    let Open {
                        claim,
                        text,
                        element,
                        lost,
                        start,
                        ..
                    } = value;
                    match (lost, element) {
                        // Said where it was lost.
                        (true, _) => {}
                        // Structured: elements and white space alone.
                        (false, true) if text.trim_ascii().is_empty() => {}
                        (false, true) => tell(sink, stream, start, end, Fault::XmpMixed),
                        (false, false) => claims.set(claim, &text),
                    }
                }
            }
            Event::Eof if cut => return stop(claims, data.len(), XmpWhy::TooLong),
            Event::Eof => return Ok(claims),
            _ => {}
        }
    }
}

/// Where `xml`'s first bytes say it isn't UTF-8, the end of those bytes, as
/// XML 1.0's Appendix F tells an encoding from them: a mark of UTF-32 or of
/// UTF-16, UTF-32LE's tried before UTF-16LE's, which begins it; or a zero
/// byte among the first four, as a `<` has in UTF-16 or UTF-32 without a
/// mark, and no UTF-8 XML has, XML having no U+0000. UTF-8's own mark is
/// read past.
fn not_utf8(xml: &[u8]) -> Option<usize> {
    const MARKS: [&[u8]; 4] = [
        &[0x00, 0x00, 0xFE, 0xFF],
        &[0xFF, 0xFE, 0x00, 0x00],
        &[0xFE, 0xFF],
        &[0xFF, 0xFE],
    ];
    if let Some(mark) = MARKS.iter().find(|mark| xml.starts_with(mark)) {
        return Some(mark.len());
    }
    let first = &xml[..xml.len().min(4)];
    first.contains(&0).then_some(first.len())
}

/// How many namespaces `tag` binds, as the XML reader counts them: up to its
/// first attribute that doesn't read.
fn bound(tag: &BytesStart) -> usize {
    let mut attributes = tag.attributes();
    attributes.with_checks(false);
    (attributes.map_while(Result::ok))
        .filter(|attribute| attribute.key.as_namespace_binding().is_some())
        .count()
}

/// The innermost claim's element, where what's read at `level` is its own
/// text and its value isn't lost: none elsewhere.
fn own(open: &mut [Open], level: usize) -> Option<&mut Open> {
    (open.last_mut()).filter(|value| value.level == level && !value.lost)
}

/// Adds `text` to the value being read; if it doesn't read, the value's lost.
fn push<S: Sink<Fault> + ?Sized>(
    value: &mut Open,
    text: Result<std::borrow::Cow<str>, EncodingError>,
    sink: &mut S,
    stream: Option<ObjectId>,
    at: std::ops::Range<usize>,
) {
    match text {
        Ok(text) => value.text.push_str(&text),
        Err(_) => lose(value, sink, stream, at),
    }
}

/// Loses the value being read, at bytes `at` that don't read, and says so.
fn lose<S: Sink<Fault> + ?Sized>(
    value: &mut Open,
    sink: &mut S,
    stream: Option<ObjectId>,
    at: std::ops::Range<usize>,
) {
    value.lost = true;
    value.text = String::new();
    tell(sink, stream, at.start, at.end, Fault::XmpValue);
}

/// What a reference in an element's text stands for: a character's, or one
/// of the five XML predefines. No other is known, as no DOCTYPE is read.
fn character(reference: &BytesRef) -> Option<String> {
    match reference.resolve_char_ref() {
        Ok(Some(character)) => Some(character.to_string()),
        Ok(None) => {
            let name = reference.decode().ok()?;
            resolve_predefined_entity(&name).map(str::to_string)
        }
        Err(_) => None,
    }
}

/// Tells `sink`, if it wants faults, of `fault` at bytes `start..end` of the
/// packet, which is the decoded data of `stream`, where that's known: a place
/// in decoded data ([`Place::in_decoded`]), never one in the file.
fn tell<S: Sink<Fault> + ?Sized>(
    sink: &mut S,
    stream: Option<ObjectId>,
    start: usize,
    end: usize,
    fault: Fault,
) {
    if sink.wants() {
        sink.fault(Place::in_decoded(stream, start, end), fault);
    }
}

/// The stream `catalog`'s `/Metadata` leads to (ISO 32000-2, 14.3.2), whose
/// decoded data is the file's packet: none where there's no `/Metadata`, or it
/// leads to no stream, or to an object the file damaged, or round a loop of
/// references. An object on the way that doesn't read for another reason
/// says why, so a failed read doesn't look like a file with no metadata.
///
/// # Errors
///
/// The resolver's [`Unreadable`] for an object on the way that doesn't read
/// but for the file's damage, and one of [`Why::Capped`] for a chain of more
/// than 32 references.
pub fn metadata_stream<'o, R: Resolve<'o>>(
    objects: R,
    catalog: &'o Dict,
) -> Result<Option<ObjectId>, Unreadable> {
    stream_of(&objects, catalog, &mut ())
}

/// [`metadata_stream`], through a resolver [`read_from`] holds, telling
/// `sink` of an object on the way the file damaged ([`Fault::Damaged`]) or
/// a loop ([`Fault::ReferenceLoop`]).
pub(crate) fn stream_of<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: &R,
    catalog: &'o Dict,
    sink: &mut S,
) -> Result<Option<ObjectId>, Unreadable> {
    let Some(written) = catalog.get(b"Metadata") else {
        return Ok(None);
    };
    let mut sink = telling(sink, None);
    let found = access::stream_of_with(ByRef(objects), written, None, Rules::Iso, &mut sink)?;
    Ok(found.map(|(id, _)| id))
}

/// What a file's packet claims: the stream `catalog`'s `/Metadata` leads to
/// ([`metadata_stream`]), its data as `objects` give it
/// ([`Streams::decoded`]), decrypted where a password opened the file and
/// decoded through its filters, read ([`read`]) as that stream's, so each
/// fault's [`Place`] names it. None where there's no such stream.
///
/// The data is asked for under `budget`'s
/// [`stream_limit`](Budget::stream_limit), its stream's bytes or the memory
/// it has left, whichever's less, and charged to its memory while it's read,
/// so a packet longer than that has nothing read, where [`read`], given its
/// bytes, reads as far as the cap. Data longer than was asked for, whatever
/// gave it, is past the cap too. pdf-structure's reading, by reference, gives both the
/// objects and the data, as its document does where it holds the data or
/// is read beside its reading; pdf-objects'
/// [`WithStreams`](pdf_objects::WithStreams) makes one of a resolver and a
/// function.
///
/// A packet that isn't UTF-8 is told and has nothing read, as [`read`] has
/// it, so with `()` as the sink it reads as one that claims nothing. The
/// result names neither the stream nor its data's length. A caller that
/// places what it reports by them takes the parts this is made of:
/// [`metadata_stream`], its data asked for under the cap
/// ([`Streams::decoded`]), and [`read`].
///
/// ```
/// use pdf_semantics::pdf_objects::limits::Budget;
/// use pdf_semantics::pdf_objects::{
///     Object, ObjectId, Unreadable, Why, WithStreams, dict, resolve_fn,
/// };
/// use pdf_semantics::xmp::{self, Claims};
///
/// let packet = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:a="http://www.aiim.org/pdfa/ns/id/"
///     a:part="4"/>"#;
/// let stream = Object::stream(dict! {
///     "Type" => Object::name("Metadata"),
///     "Subtype" => Object::name("XML"),
/// });
/// let objects = resolve_fn(|id: ObjectId| (id == ObjectId::new(5, 0)).then_some(&stream));
/// let file = WithStreams::new(objects, |id: ObjectId, _: usize| match id.number {
///     5 => Ok(packet.to_vec()),
///     _ => Err(Unreadable::new(id, Why::Damaged, format!("{id} R isn't in the file"))),
/// });
/// let catalog = dict! { "Type" => Object::name("Catalog"), "Metadata" => Object::reference(5) };
///
/// let claims = xmp::read_from(file, &catalog, &mut Budget::default(), &mut ()).unwrap();
/// assert_eq!(claims.unwrap().pdfa_part.as_deref(), Some("4"));
/// ```
///
/// # Errors
///
/// An [`Error`] at byte 0, holding no claim, where nothing's read:
/// [`XmpWhy::Unreadable`] where an object on the way to the stream doesn't
/// read, as `objects` say, or the stream's data doesn't, as they say
/// ([`Why::Locked`] in a file no password given opens, say);
/// [`XmpWhy::TooLong`] past the cap. Past those, [`read`]'s, holding what
/// was read.
// A packet's read once a file, and its error holds what's read.
#[allow(clippy::result_large_err)]
pub fn read_from<'o, O: Resolve<'o> + Streams, S: Sink<Fault> + ?Sized>(
    objects: O,
    catalog: &'o Dict,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Option<Claims>, Error> {
    read_from_under(objects, catalog, &Caps::DEFAULT, budget, sink)
}

/// [`read_from`], under `caps`.
#[allow(clippy::result_large_err)]
pub(crate) fn read_from_under<'o, O: Resolve<'o> + Streams, S: Sink<Fault> + ?Sized>(
    objects: O,
    catalog: &'o Dict,
    caps: &Caps,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Option<Claims>, Error> {
    phase!(DEBUG, "read_from");
    let unread = |why| Error {
        read: Claims::default(),
        at: 0,
        why,
    };
    let found = stream_of(&objects, catalog, sink);
    let Some(id) = found.map_err(|unreadable| unread(XmpWhy::Unreadable(unreadable)))? else {
        return Ok(None);
    };
    let data = packet(&objects, id, budget).map_err(unread)?;
    let read = read_under(&data, Some(id), caps, budget.stream_bytes(), sink).map(Some);
    budget.release_memory(data.len());
    read
}

/// The data of the packet in stream `id`, asked of `objects` under
/// `budget`'s [`stream_limit`](Budget::stream_limit) and charged to its
/// memory ([`limits::decoded_charged`]), which the caller gives back once
/// it's read; or why it isn't given: [`XmpWhy::TooLong`] past the budget's
/// `stream_bytes`; [`XmpWhy::Budget`] past what's left of its memory, or
/// where a decode that failed ran its work out, which it's charged to
/// ([`Budget::charge_failed`]); [`XmpWhy::Unreadable`] where it doesn't
/// read.
pub(crate) fn packet<'a, 'o, O: Resolve<'o> + Streams>(
    objects: &'a O,
    id: ObjectId,
    budget: &mut Budget,
) -> Result<Cow<'a, [u8]>, XmpWhy> {
    match limits::decoded_charged(objects, id, budget) {
        Ok(data) => Ok(data),
        Err(Refused::Budget(spent)) => Err(XmpWhy::Budget(spent)),
        Err(Refused::Unreadable(unreadable)) if unreadable.why == Why::Limit => {
            Err(XmpWhy::TooLong)
        }
        Err(Refused::Unreadable(unreadable)) => Err(XmpWhy::Unreadable(unreadable)),
    }
}

/// A packet claiming what `claims` hold, for a file's `/Metadata` stream
/// (ISO 32000-2, 14.3.2), which [`read`] reads back as the same claims,
/// under caps that take its length: UTF-8, in XMP's packet wrapper, its
/// fixed `id`, `end="w"` and no padding; one `rdf:Description` binding the
/// namespaces of the claims given; each claim that's `Some` an element, in
/// the order [`Claims`] lists them, an empty value written open and closed.
/// A value's `&`, `<` and `>` are escaped and a carriage return written as a
/// reference, so its text reads back as it's given.
///
/// The packet holds the claims alone. A PDF/A file's own rules may want
/// more beside them, as a schema describing a namespace its part doesn't
/// define, or the document information dictionary's entries mirrored,
/// which are the caller's to write; so is the stream that holds it, `/Type
/// /Metadata /Subtype /XML`, unfiltered where a PDF/A part wants it so.
///
/// ```
/// use pdf_semantics::pdf_objects::limits::Budget;
/// use pdf_semantics::xmp::{self, Claims, WriteError};
///
/// let mut claims = Claims::default();
/// claims.pdfa_part = Some("3".into());
/// claims.pdfa_conformance = Some("B".into());
/// let packet = xmp::write(&claims).unwrap();
/// assert!(packet.contains("<pdfaid:conformance>B</pdfaid:conformance>"));
/// assert_eq!(xmp::read(packet.as_bytes(), None, &Budget::default(), &mut ()), Ok(claims.clone()));
///
/// // Read back, a value is trimmed, so one with white space round it is refused.
/// claims.pdfua_part = Some(" 1".into());
/// let refused = WriteError::Spaced { claim: "pdfuaid:part" };
/// assert_eq!(xmp::write(&claims), Err(refused));
/// ```
///
/// # Errors
///
/// A [`WriteError`] where a value wouldn't read back as it is, the first in
/// the order [`Claims`] lists them, and nothing's written:
/// [`WriteError::Spaced`] for ASCII's white space at its start or its end,
/// which reading trims; [`WriteError::Character`] for a character XML 1.0
/// can't hold, written or by a reference.
pub fn write(claims: &Claims) -> Result<String, WriteError> {
    for claim in Claim::ALL {
        if let Some(value) = claims.value(claim) {
            refused(claim, value)?;
        }
    }
    let mut packet = String::from(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
         \x20<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         \x20 <rdf:Description rdf:about=\"\"",
    );
    let given = Claim::ALL.map(|claim| claims.value(claim).map(|value| (claim, value)));
    let mut bound = None;
    for (claim, _) in given.iter().flatten() {
        let (namespace, name) = claim.written();
        if bound != Some(namespace) {
            let prefix = name.split_once(':').map_or(name, |(prefix, _)| prefix);
            let _ = write!(packet, "\n    xmlns:{prefix}=\"{namespace}\"");
            bound = Some(namespace);
        }
    }
    packet.push_str(">\n");
    for (claim, value) in given.iter().flatten() {
        let name = claim.written().1;
        let _ = write!(packet, "   <{name}>");
        escaped(&mut packet, value);
        let _ = writeln!(packet, "</{name}>");
    }
    packet.push_str(
        "  </rdf:Description>\n\
         \x20</rdf:RDF>\n\
         </x:xmpmeta>\n\
         <?xpacket end=\"w\"?>",
    );
    Ok(packet)
}

/// Why `value`, `claim`'s, wouldn't read back as it is, written: white
/// space round it, or a character XML can't hold.
fn refused(claim: Claim, value: &str) -> Result<(), WriteError> {
    let claim = claim.written().1;
    if value.trim_ascii() != value {
        return Err(WriteError::Spaced { claim });
    }
    match value.char_indices().find(|&(_, c)| !in_xml(c)) {
        Some((at, character)) => Err(WriteError::Character {
            claim,
            at,
            character,
        }),
        None => Ok(()),
    }
}

/// Whether XML 1.0 can hold `c`, as its `Char` production has it (its 2.2):
/// no control character but tab, line feed and carriage return, no
/// surrogate, which no `char` is, and neither U+FFFE nor U+FFFF.
const fn in_xml(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// `value`, written as an element's text that reads back as it: `&`, `<`
/// and `>` escaped, and a carriage return as a reference, which XML's
/// reader doesn't take as a line's end.
fn escaped(packet: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            '&' => packet.push_str("&amp;"),
            '<' => packet.push_str("&lt;"),
            '>' => packet.push_str("&gt;"),
            '\r' => packet.push_str("&#13;"),
            c => packet.push(c),
        }
    }
}

/// A claim [`write()`] refuses, as the packet read back wouldn't give it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WriteError {
    /// A value with ASCII's white space at its start or its end, which
    /// reading trims.
    #[error("{claim}'s value has white space round it, which reading it back trims")]
    Spaced {
        /// Which claim it is, as it's written: `pdfaid:part`, say.
        claim: &'static str,
    },
    /// A value holding a character XML 1.0 can't hold, written or by a
    /// reference: a control character but tab, line feed and carriage
    /// return, or U+FFFE or U+FFFF.
    #[error(
        "{claim}'s value holds U+{:04X} at byte {at}, which XML can't hold",
        u32::from(*character)
    )]
    Character {
        /// Which claim it is, as it's written.
        claim: &'static str,
        /// Where the character is in the value, in bytes.
        at: usize,
        /// The character.
        character: char,
    },
}

/// Writes `claims` as the metadata stream of the document whose catalog is
/// object `catalog` in `store`, and gives the stream's number: the packet
/// [`write()`] writes, in a `/Type /Metadata /Subtype /XML` stream of its
/// own (ISO 32000-2, 14.3.2), which the catalog's `/Metadata` then names. The
/// packet holds the claims alone, so a catalog that names a `/Metadata`
/// already, whose packet it would replace and the rest of what it says
/// lose, is refused; [`set_metadata`] writes a whole [`Metadata`] in its
/// place.
///
/// The catalog is read whole at its number by the read triage (pdf-objects'
/// [`store::dict_at`](pdf_objects::store::dict_at)), before anything's put,
/// and put back whole, changed.
/// The stream is put unfiltered, as a PDF/A part wants it, for a tool that
/// scans a file for its packet: a store that compresses what's put does so
/// itself, and a caller that wants the packet readable so writes it into
/// one that doesn't.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_semantics::pdf_objects::store::{ObjectStore, Overlay};
/// use pdf_semantics::pdf_objects::{Object, ObjectId, dict};
/// use pdf_semantics::xmp::{self, Claims};
///
/// let catalog = ObjectId::new(1, 0);
/// let file = BTreeMap::from([(catalog, Object::from(dict! { "Type" => Object::name("Catalog") }))]);
/// let mut store = Overlay::new(&file, 1);
/// let mut claims = Claims::default();
/// claims.pdfa_part = Some("2".into());
/// claims.pdfa_conformance = Some("B".into());
/// let id = xmp::claim(&mut store, catalog, &claims).unwrap();
/// let written = store.lookup(catalog).unwrap().unwrap().as_dict().unwrap();
/// assert_eq!(written.get(b"Metadata"), Some(&Object::from(id)));
/// // Claimed again, the catalog names a packet already: refused.
/// let refused = xmp::claim(&mut store, catalog, &claims);
/// assert_eq!(refused, Err(pdf_semantics::Error::HasMetadata));
/// ```
///
/// # Errors
///
/// With nothing put: [`Error::NoCatalog`](crate::Error::NoCatalog) where
/// object `catalog` holds no dictionary, or one the file damaged;
/// [`Error::Unreadable`](crate::Error::Unreadable) where it doesn't read for
/// the caller's reason; [`Error::HasMetadata`](crate::Error::HasMetadata)
/// where it names a `/Metadata`; and
/// [`Error::XmpWrite`](crate::Error::XmpWrite) where a claim wouldn't read
/// back as it's given ([`write()`]).
pub fn claim<S: ObjectStore + ?Sized>(
    store: &mut S,
    catalog: ObjectId,
    claims: &Claims,
) -> Result<ObjectId, crate::Error> {
    let object = crate::catalog_object(&*store, catalog)?;
    if object.as_dict().is_some_and(|dict| dict.has(b"Metadata")) {
        return Err(crate::Error::HasMetadata);
    }
    let packet = write(claims)?;
    Ok(put_metadata(store, catalog, object, packet))
}

/// Writes `meta` as the metadata stream of the document whose catalog is
/// object `catalog` in `store`, and gives the stream's number: the packet
/// [`write_metadata`] writes, in a stream of its own as [`claim`] writes
/// one, which the catalog's `/Metadata` then names in place of any it named.
/// The stream it named is left as it was, named by nothing.
///
/// The catalog is read and put back as [`claim`] says, and the stream put
/// unfiltered as it says.
///
/// # Errors
///
/// With nothing put: [`Error::NoCatalog`](crate::Error::NoCatalog) where
/// object `catalog` holds no dictionary, or one the file damaged;
/// [`Error::Unreadable`](crate::Error::Unreadable) where it doesn't read for
/// the caller's reason; and [`Error::XmpWrite`](crate::Error::XmpWrite)
/// where a value can't be written so that it reads back as it is
/// ([`write_metadata`]).
pub fn set_metadata<S: ObjectStore + ?Sized>(
    store: &mut S,
    catalog: ObjectId,
    meta: &Metadata,
) -> Result<ObjectId, crate::Error> {
    let object = crate::catalog_object(&*store, catalog)?;
    let packet = write_metadata(meta)?;
    Ok(put_metadata(store, catalog, object, packet))
}

/// `packet` put in `store` as a metadata stream of its own, unfiltered
/// (ISO 32000-2, 14.3.2), and `object`, the catalog's, put back at its
/// number `catalog`, naming it as its `/Metadata`: the stream's number.
fn put_metadata<S: ObjectStore + ?Sized>(
    store: &mut S,
    catalog: ObjectId,
    mut object: Object,
    packet: String,
) -> ObjectId {
    let dict = dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") };
    let id = store.add(Object::from(Stream::new(dict, packet.into_bytes())));
    crate::set_in(&mut object, "Metadata", id);
    store.put(catalog, object);
    id
}
