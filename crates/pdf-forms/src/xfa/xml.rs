//! A packet's XML, read within bounds: what every part of the XFA is read
//! through.
//!
//! The encoding is settled before the XML reader sees the packet, which it's
//! given as a `str`, so what another crate of a caller's build turns on in
//! the reader doesn't change what's read. No DOCTYPE is read: an entity it
//! declares isn't expanded, and only the five XML predefines, and character
//! references, stand for anything.

use std::borrow::Cow;
use std::ops::Range;

use pdf_objects::ObjectId;
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Budget, BudgetExhausted, WORK_BYTES};
use quick_xml::NsReader;
use quick_xml::errors::{Error as XmlError, SyntaxError};
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::attributes::Attribute;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::{Namespace, NamespaceError, ResolveResult};

use super::{Encoding, Stop, StopWhy};
use crate::fault::Fault;
use crate::limits::Caps;

/// The most bytes of a namespace past what a part's begin with, their
/// version: a longer one is another namespace. An element is told by its
/// namespace, so without it a file would make each cost what one name does.
const VERSION: usize = 64;

/// The most bytes of an encoding's name kept.
const ENCODING: usize = 40;

/// Why the read of a packet ends before its end.
#[derive(Debug)]
pub(super) enum Halt {
    /// The call's budget ran out.
    Budget(BudgetExhausted),
    /// The packet isn't in an encoding that's read, as the bytes there say.
    Encoding(Encoding, Range<usize>),
    /// The packet reads no further, what came before it kept.
    Stop(Stop),
}

impl From<BudgetExhausted> for Halt {
    fn from(exhausted: BudgetExhausted) -> Self {
        Self::Budget(exhausted)
    }
}

/// What a packet holds next.
pub(super) enum Item<'x> {
    /// An element's start, which [`Xml::level`] counts already.
    Start(BytesStart<'x>),
    /// An element's end, which it counts no more. An empty element has one
    /// too.
    End,
    /// Text, a CDATA section's, or the character a reference stands for,
    /// line ends as XML 1.0 normalizes them.
    Text(Cow<'x, str>),
    /// A reference that stands for nothing known, or an `&` that starts none.
    Unknown,
    /// The packet's end, every element closed.
    Done,
}

/// An attribute that isn't known: its value doesn't read, or it isn't there and
/// another that's there doesn't read, so it may be that one.
#[derive(Debug, Clone, Copy)]
pub(super) struct Unknown;

/// An element's name: the local one, and the namespace it's in, if any.
pub(super) struct Element<'a> {
    pub(super) local: &'a [u8],
    pub(super) namespace: Option<&'a [u8]>,
}

impl Element<'_> {
    /// Whether it's `local`, in a namespace that begins with `prefix` and
    /// then has no more than a version ([`VERSION`]).
    pub(super) fn is(&self, local: &[u8], prefix: &[u8]) -> bool {
        self.local == local && self.namespace.is_some_and(|name| versioned(name, prefix))
    }
}

/// Whether the namespace `name` is `prefix` and at most [`VERSION`] bytes.
pub(super) fn versioned(name: &[u8], prefix: &[u8]) -> bool {
    (name.strip_prefix(prefix)).is_some_and(|version| version.len() <= VERSION)
}

/// A packet being read.
pub(super) struct Xml<'x> {
    reader: NsReader<&'x [u8]>,
    /// The packet's stream.
    stream: ObjectId,
    /// Where the text the reader reads begins in the packet: past its mark.
    base: usize,
    /// The packet's length.
    len: usize,
    /// Where its bytes stop being UTF-8, which is as far as it's read.
    cut: Option<usize>,
    /// The most levels, and namespaces bound at once.
    depth: usize,
    bindings: usize,
    /// How many namespaces each element open binds, and them all.
    levels: Vec<usize>,
    bound: usize,
    /// Where the last item is in the packet.
    at: Range<usize>,
}

impl<'x> Xml<'x> {
    /// Begins to read `packet`, the decoded data of `stream`, its bytes
    /// charged as work.
    pub(super) fn open(
        packet: &'x [u8],
        stream: ObjectId,
        caps: &Caps,
        budget: &mut Budget,
    ) -> Result<Self, Halt> {
        budget.charge_work((packet.len() as u64).div_ceil(WORK_BYTES))?;
        if let Some((encoding, end)) = marked(packet) {
            return Err(Halt::Encoding(encoding, 0..end));
        }
        let base = match packet.starts_with(&[0xEF, 0xBB, 0xBF]) {
            true => 3,
            false => 0,
        };
        let (text, cut) = match std::str::from_utf8(&packet[base..]) {
            Ok(text) => (text, None),
            Err(error) => {
                let end = base + error.valid_up_to();
                // Valid to there, as the error says.
                let text = std::str::from_utf8(&packet[base..end]).unwrap_or_default();
                (text, Some(end))
            }
        };
        if let Some((encoding, at)) = declared(text) {
            return Err(Halt::Encoding(encoding, base + at.start..base + at.end));
        }
        let mut reader = NsReader::from_str(text);
        reader.config_mut().allow_dangling_amp = true;
        // An empty element reads as its start and its end.
        reader.config_mut().expand_empty_elements = true;
        (reader.resolver_mut()).set_max_declarations_per_element(caps.xfa_bindings);
        Ok(Xml {
            reader,
            stream,
            base,
            len: packet.len(),
            cut,
            depth: caps.xfa_depth,
            bindings: caps.xfa_bindings,
            levels: Vec::new(),
            bound: 0,
            at: 0..0,
        })
    }

    /// How many elements are open.
    pub(super) fn level(&self) -> usize {
        self.levels.len()
    }

    /// Where the last item begins in the packet, which is under 4 GiB.
    pub(super) const fn offset(&self) -> u32 {
        self.at.start as u32
    }

    /// The next item, comments, processing instructions and the DOCTYPE passed
    /// over. An element, an attribute and a reference are each a unit of work.
    pub(super) fn next<S: Sink<Fault> + ?Sized>(
        &mut self,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Item<'x>, Halt> {
        loop {
            let start = self.position();
            let event = match self.reader.read_event() {
                Ok(event) => event,
                Err(error) => return Err(self.stopped(&error, start)),
            };
            self.at = start..self.position();
            return Ok(match event {
                Event::Start(tag) | Event::Empty(tag) => {
                    self.opened(&tag, budget, sink)?;
                    Item::Start(tag)
                }
                Event::End(_) => {
                    self.bound -= self.levels.pop().unwrap_or(0);
                    Item::End
                }
                // Text begins with `&` only where that starts no reference.
                Event::Text(text) if text.starts_with(b"&") => {
                    budget.charge_work(1)?;
                    Item::Unknown
                }
                Event::Text(text) => text.xml10_content().map_or(Item::Unknown, Item::Text),
                Event::CData(text) => text.xml10_content().map_or(Item::Unknown, Item::Text),
                Event::GeneralRef(reference) => {
                    budget.charge_work(1)?;
                    character(&reference).map_or(Item::Unknown, Item::Text)
                }
                Event::Eof => {
                    if let Some(cut) = self.cut {
                        return Err(self.stop(cut, StopWhy::NotUtf8));
                    }
                    if !self.levels.is_empty() {
                        return Err(self.stop(self.len, StopWhy::EndsEarly));
                    }
                    Item::Done
                }
                Event::Comment(_) | Event::PI(_) | Event::Decl(_) | Event::DocType(_) => continue,
            });
        }
    }

    /// Reads past the element that just started, through its end.
    pub(super) fn skip<S: Sink<Fault> + ?Sized>(
        &mut self,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<(), Halt> {
        let outside = self.level().saturating_sub(1);
        while self.level() > outside {
            self.next(budget, sink)?;
        }
        Ok(())
    }

    /// What `tag`, the element that just started, is named.
    pub(super) fn element<'a>(&'a self, tag: &'a BytesStart<'x>) -> Element<'a> {
        let (namespace, local) = self.reader.resolver().resolve_element(tag.name());
        Element {
            local: local.into_inner(),
            namespace: match namespace {
                ResolveResult::Bound(Namespace(name)) => Some(name),
                ResolveResult::Unbound | ResolveResult::Unknown(_) => None,
            },
        }
    }

    /// The value of `tag`'s first attribute `local` in a namespace `within`
    /// takes, normalized as XML has it; none where it has none, or its value
    /// doesn't read, which is told.
    pub(super) fn attribute<'t, S: Sink<Fault> + ?Sized>(
        &self,
        tag: &'t BytesStart<'x>,
        local: &[u8],
        within: impl Fn(&[u8]) -> bool,
        sink: &mut S,
    ) -> Option<Cow<'t, str>> {
        let mut attributes = tag.attributes();
        attributes.with_checks(false);
        let found = attributes.filter_map(Result::ok).find(|attribute| {
            if attribute.key.local_name().as_ref() != local {
                return false;
            }
            let (namespace, _) = self.reader.resolver().resolve_attribute(attribute.key);
            matches!(namespace, ResolveResult::Bound(Namespace(name)) if within(name))
        })?;
        self.value(&found, sink)
    }

    /// The values of `tag`'s attributes `names`, each with no prefix, as
    /// [`attribute`](Self::attribute) gives one, but for one that isn't known,
    /// which isn't none.
    pub(super) fn attributes<'t, const N: usize, S: Sink<Fault> + ?Sized>(
        &self,
        tag: &'t BytesStart<'x>,
        names: [&[u8]; N],
        sink: &mut S,
    ) -> [Result<Option<Cow<'t, str>>, Unknown>; N] {
        let mut first: [Option<Attribute<'t>>; N] = [const { None }; N];
        let mut attributes = tag.attributes();
        attributes.with_checks(false);
        let mut is_whole = true;
        for attribute in attributes {
            let Ok(attribute) = attribute else {
                is_whole = false;
                continue;
            };
            let named = names
                .iter()
                .position(|name| *name == attribute.key.as_ref());
            if let Some(slot) = named.map(|at| &mut first[at])
                && slot.is_none()
            {
                *slot = Some(attribute);
            }
        }
        first.map(|found| match found {
            Some(found) => self.value(&found, sink).map(Some).ok_or(Unknown),
            None if is_whole => Ok(None),
            None => Err(Unknown),
        })
    }

    /// An attribute's value, or none and told where it doesn't read.
    fn value<'t, S: Sink<Fault> + ?Sized>(
        &self,
        attribute: &Attribute<'t>,
        sink: &mut S,
    ) -> Option<Cow<'t, str>> {
        let value = attribute.normalized_value(quick_xml::XmlVersion::Implicit1_0);
        if value.is_err() {
            self.tell(sink, Fault::XfaAttribute);
        }
        value.ok()
    }

    /// Tells `sink` of `fault` at the last item.
    pub(super) fn tell<S: Sink<Fault> + ?Sized>(&self, sink: &mut S, fault: Fault) {
        if sink.wants() {
            let (start, end) = (self.at.start, self.at.end);
            sink.fault(Place::in_decoded(Some(self.stream), start, end), fault);
        }
    }

    /// Counts the element `tag` opens, and tells what of its attributes
    /// doesn't read.
    fn opened<S: Sink<Fault> + ?Sized>(
        &mut self,
        tag: &BytesStart<'x>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<(), Halt> {
        budget.charge_work(1)?;
        if self.levels.len() >= self.depth {
            return Err(self.stop(self.at.start, StopWhy::TooDeep));
        }
        let mut attributes = tag.attributes();
        attributes.with_checks(false);
        // The XML reader binds namespaces to the first that doesn't read.
        let (mut bound, mut binds) = (0, true);
        for attribute in attributes {
            budget.charge_work(1)?;
            match attribute {
                Ok(attribute) if attribute.key.as_namespace_binding().is_some() => {
                    bound += usize::from(binds);
                }
                Ok(_) => {}
                Err(_) => {
                    binds = false;
                    self.tell(sink, Fault::XfaAttribute);
                }
            }
        }
        if self.bound + bound > self.bindings {
            return Err(self.stop(self.at.start, StopWhy::TooManyBindings));
        }
        self.levels.push(bound);
        self.bound += bound;
        Ok(())
    }

    /// Where the reader is in the packet.
    fn position(&self) -> usize {
        self.base + self.reader.buffer_position() as usize
    }

    fn stop(&self, at: usize, why: StopWhy) -> Halt {
        Halt::Stop(Stop {
            stream: self.stream,
            at,
            why,
        })
    }

    /// The stop the XML reader's `error` is, met reading from `start`. Its
    /// words quote the packet, so they aren't kept.
    fn stopped(&self, error: &XmlError, start: usize) -> Halt {
        match error {
            XmlError::Namespace(NamespaceError::TooManyDeclarations(_)) => {
                self.stop(start, StopWhy::TooManyBindings)
            }
            XmlError::Syntax(SyntaxError::InvalidBangMarkup) => {
                self.stop(self.error_position(), StopWhy::Syntax)
            }
            // Markup that isn't closed is all the reader calls syntax else.
            XmlError::Syntax(_) => match self.cut {
                Some(cut) => self.stop(cut, StopWhy::NotUtf8),
                None => self.stop(self.len, StopWhy::EndsEarly),
            },
            _ => self.stop(self.error_position(), StopWhy::Syntax),
        }
    }

    fn error_position(&self) -> usize {
        self.base + self.reader.error_position() as usize
    }
}

/// What a reference stands for: a character's, or one of the five XML
/// predefines. No other is known, as no DOCTYPE is read.
fn character(reference: &BytesRef<'_>) -> Option<Cow<'static, str>> {
    match reference.resolve_char_ref() {
        Ok(Some(character)) => Some(Cow::Owned(character.to_string())),
        Ok(None) => {
            let name = reference.decode().ok()?;
            resolve_predefined_entity(&name).map(Cow::Borrowed)
        }
        Err(_) => None,
    }
}

/// The encoding `packet`'s first bytes say it's in, where that isn't UTF-8,
/// and the end of those bytes, as XML 1.0's Appendix F tells an encoding from
/// them: a mark of UTF-32 or of UTF-16, UTF-32LE's tried before UTF-16LE's,
/// which begins it; or zero bytes among the first four, as a `<` has in either
/// without a mark, and no UTF-8 XML has, XML having no U+0000.
fn marked(packet: &[u8]) -> Option<(Encoding, usize)> {
    const MARKS: [(&[u8], Encoding); 4] = [
        (&[0x00, 0x00, 0xFE, 0xFF], Encoding::Utf32),
        (&[0xFF, 0xFE, 0x00, 0x00], Encoding::Utf32),
        (&[0xFE, 0xFF], Encoding::Utf16),
        (&[0xFF, 0xFE], Encoding::Utf16),
    ];
    if let Some((mark, encoding)) = MARKS.iter().find(|(mark, _)| packet.starts_with(mark)) {
        return Some((encoding.clone(), mark.len()));
    }
    let first = &packet[..packet.len().min(4)];
    let zeros: Vec<bool> = first.iter().map(|&byte| byte == 0).collect();
    let encoding = match zeros[..] {
        [true, true, true, false] | [false, true, true, true] => Encoding::Utf32,
        [true, false, true, false] | [false, true, false, true] => Encoding::Utf16,
        _ if zeros.contains(&true) => Encoding::Unknown,
        _ => return None,
    };
    Some((encoding, first.len()))
}

/// The encoding `text`'s XML declaration names, where it isn't UTF-8 or
/// US-ASCII, which is UTF-8 too, and where the declaration is. White space
/// before it is passed over, as XFA's packets often begin with a line end.
fn declared(text: &str) -> Option<(Encoding, Range<usize>)> {
    const READ: [&[u8]; 4] = [b"UTF-8", b"UTF8", b"US-ASCII", b"ASCII"];
    let body = text.trim_start_matches([' ', '\t', '\r', '\n']);
    if !body.starts_with("<?xml") {
        return None;
    }
    let start = text.len() - body.len();
    // The declaration alone, so that one that isn't closed costs one scan.
    let end = body.find("?>")? + 2;
    let mut reader = quick_xml::Reader::from_str(&body[..end]);
    let Ok(Event::Decl(declaration)) = reader.read_event() else {
        return None;
    };
    let name = match declaration.encoding()? {
        Ok(name) => name,
        Err(_) => return Some((Encoding::Unknown, start..start + end)),
    };
    if READ.iter().any(|read| name.eq_ignore_ascii_case(read)) {
        return None;
    }
    let named = |byte: &u8| byte.is_ascii_alphanumeric() || b"._-".contains(byte);
    let encoding = match std::str::from_utf8(&name) {
        Ok(name) if (1..=ENCODING).contains(&name.len()) && name.as_bytes().iter().all(named) => {
            Encoding::Declared(name.into())
        }
        _ => Encoding::Unknown,
    };
    Some((encoding, start..start + end))
}
