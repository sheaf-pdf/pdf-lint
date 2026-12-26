//! The packets of `/XFA`, found and not decoded.

use std::borrow::Cow;
use std::fmt;

use pdf_objects::fault::{Place, Sink, quote_max};
use pdf_objects::limits::{self, Budget, Refused};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Str, Streams, Value, Why};

use super::{DATASETS, SHOWN, TEMPLATE};
use crate::error::Error;
use crate::fault::Fault;
use crate::read::{Reader, locked_string};

/// The packets of a form's `/XFA`, in the file's order, found and not decoded.
///
/// `/XFA` is an array of names and streams by turns, or one stream that holds
/// the whole (ISO 32000-2, §12.7.3, Table 224). `Debug` prints how many there
/// are.
#[derive(Clone, PartialEq, Eq)]
pub struct Packets<'o> {
    list: Vec<Packet<'o>>,
    /// Whether they're the one stream that holds the whole.
    pub(super) whole: bool,
    /// What there is and holds no stream.
    lacking: Lacking,
}

/// What `/XFA` has and gives no stream for, so that it isn't taken for what
/// `/XFA` hasn't.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Lacking {
    /// All of it: it's neither an array nor a stream that can be asked for.
    whole: bool,
    /// A packet named as the template is, and one named as the datasets are.
    template: bool,
    datasets: bool,
}

/// One packet of a form's `/XFA`: its name and the stream that holds it.
///
/// `Debug` prints the name's first 64 bytes, escaped, and the stream's number.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Packet<'o> {
    name: Option<&'o [u8]>,
    stream: ObjectId,
}

impl<'o> Packets<'o> {
    /// The packets of the document whose catalog is `catalog`; none where its
    /// form holds no XFA, which is exactly where
    /// [`FormKind::has_xfa`](crate::FormKind::has_xfa) says so by the same
    /// rules. A form with an `/XFA` that comes to no packet gives packets,
    /// and none of them.
    ///
    /// - [`Rules::Pdfium`], as of chromium/8152: `/XFA` and each stream are
    ///   read through one reference, and a name only where it's written in the
    ///   array. Any `/XFA` entry is XFA, whatever it holds.
    /// - [`Rules::Iso`]: each is read through its chain of references, a
    ///   name's too.
    ///
    /// By either, the array is read two items at a time from its first, so one
    /// that's an item out of step gives nothing. A pair whose first isn't a
    /// string or whose second isn't a stream is passed over and told
    /// ([`Fault::XfaPairSkipped`]), as is a last item without its pair, and a
    /// stream with no number of its own (written in place, as an object model
    /// may hold one), whose data nothing can be asked for. An `/XFA` of
    /// another type is told ([`Fault::WrongType`]). What's passed over is in
    /// no list here, but [`Xfa::read`](super::Xfa::read) doesn't take a
    /// template or datasets among it for ones that aren't there
    /// ([`Unread::NoStream`](super::Unread::NoStream)).
    ///
    /// Each pair is a unit of work, and each packet found memory.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Budget`] past what's left of `budget`, and
    /// [`Error::Unreadable`] on locked, I/O, or reader-cap failures, a name
    /// still ciphertext among the first ([`Why::Locked`]).
    pub fn read<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        objects: R,
        catalog: &'o Dict,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<Self>, Error> {
        let mut reader = Reader {
            objects,
            rules,
            budget,
            sink,
        };
        let Some((form, id)) = reader.dict_entry(catalog, None, "AcroForm")? else {
            return Ok(None);
        };
        let Some(raw) = form.get("XFA") else {
            return Ok(None);
        };
        // What isn't a stream or an array is XFA to PDFium alone.
        let nothing = (rules != Rules::Iso).then(|| Packets {
            list: Vec::new(),
            whole: false,
            lacking: Lacking {
                whole: true,
                ..Lacking::default()
            },
        });
        let Some((xfa, within)) = reader.entry(form, id, "XFA")? else {
            return Ok(nothing);
        };
        if let Some(items) = xfa.as_array() {
            return pairs(&mut reader, items, within).map(Some);
        }
        if xfa.as_stream().is_some() {
            // Written in place, it has no number to ask its data by.
            let stream = within.filter(|_| raw.as_reference().is_some());
            if stream.is_none() {
                reader.say(within, xfa.at(), Fault::WrongType { key: "XFA" });
            }
            let packet = stream.map(|stream| Packet { name: None, stream });
            return Ok(Some(Packets {
                list: packet.into_iter().collect(),
                whole: true,
                lacking: Lacking {
                    whole: stream.is_none(),
                    ..Lacking::default()
                },
            }));
        }
        // A reference PDFium doesn't follow was told as it was met.
        if xfa.as_reference().is_none() {
            reader.say(within, xfa.at(), Fault::WrongType { key: "XFA" });
        }
        Ok(nothing)
    }

    /// Each packet, in the file's order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &Packet<'o>> {
        self.list.iter()
    }

    /// How many there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The first packet whose name's bytes are `name`'s: `template`,
    /// `datasets`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Packet<'o>> {
        self.named(name).next()
    }

    /// Every packet of a name.
    pub(super) fn named(&self, name: &str) -> impl Iterator<Item = &Packet<'o>> {
        (self.list.iter()).filter(move |packet| packet.name == Some(name.as_bytes()))
    }

    /// Whether there's a packet of the name `name`, or an `/XFA` that may have
    /// one, with no stream to read it from.
    pub(super) fn lacks(&self, name: &str) -> bool {
        self.lacking.whole
            || match name {
                TEMPLATE => self.lacking.template,
                DATASETS => self.lacking.datasets,
                _ => false,
            }
    }
}

impl fmt::Debug for Packets<'_> {
    /// How many there are, which a file may make as many as it likes.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Packets")
            .field("packets", &self.list.len())
            .field("whole", &self.whole)
            .finish()
    }
}

/// The packets of `items`, `/XFA`'s array, in the object `within`.
fn pairs<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    items: &'o [Object],
    within: Option<ObjectId>,
) -> Result<Packets<'o>, Error> {
    let mut list = Vec::new();
    let mut lacking = Lacking::default();
    for (index, pair) in items.chunks(2).enumerate() {
        reader.budget.charge_work(1)?;
        let name = name(reader, &pair[0], within)?;
        let stream = match pair.get(1) {
            Some(item) if name.is_some() => stream(reader, item, within)?,
            _ => None,
        };
        if let Some(stream) = stream {
            reader.budget.charge_memory(size_of::<Packet<'_>>())?;
            list.push(Packet { name, stream });
            continue;
        }
        lacking.template |= name == Some(TEMPLATE.as_bytes());
        lacking.datasets |= name == Some(DATASETS.as_bytes());
        reader.say(within, pair[0].at(), Fault::XfaPairSkipped(index));
    }
    Ok(Packets {
        list,
        whole: false,
        lacking,
    })
}

/// The name `item`, the first of a pair, is, as the reader's rules reach it;
/// none where it isn't one.
fn name<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    item: &'o Object,
    within: Option<ObjectId>,
) -> Result<Option<&'o [u8]>, Error> {
    let name = match reader.rules {
        Rules::Iso => reader.reached(item, within)?,
        _ => Some((item, within)),
    };
    match name.map(|(name, holder)| (name.value(), holder)) {
        Some((Value::String(Str::Bytes(bytes), _), _)) => Ok(Some(bytes)),
        Some((Value::String(Str::Encrypted(_), _), holder)) => Err(locked_string(holder, "XFA")),
        _ => Ok(None),
    }
}

/// The number of the stream `item`, the second of a pair, names, as the
/// reader's rules reach it; none where it isn't one.
fn stream<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    item: &'o Object,
    within: Option<ObjectId>,
) -> Result<Option<ObjectId>, Error> {
    let found = match reader.rules {
        Rules::Iso => reader.reached(item, within)?,
        _ => reader.direct(item, within)?,
    };
    Ok(found
        .filter(|(object, _)| item.as_reference().is_some() && object.as_stream().is_some())
        .and_then(|(_, owner)| owner))
}

impl<'o> Packet<'o> {
    /// The packet's name as the file's string holds it, its bytes not
    /// decoded; none for the one stream that holds the whole.
    #[must_use]
    pub const fn name(&self) -> Option<&'o [u8]> {
        self.name
    }

    /// The stream that holds it.
    #[must_use]
    pub const fn stream(&self) -> ObjectId {
        self.stream
    }

    /// The packet's data, decoded, and decrypted where a password opened the
    /// file: XML, though not always a document of its own, as an array's first
    /// packet opens an element its last one closes (ISO 32000-2, Annex K).
    ///
    /// None where the file broke it: damaged, told as
    /// [`Fault::DamagedObject`], or through a filter that isn't decoded,
    /// [`Fault::Undecoded`]. PDFium's `FPDF_GetXFAPacketContent` (as of
    /// chromium/8152) gives the stream's bytes as they are there, which are no
    /// packet's text.
    ///
    /// What it gives isn't charged to `budget`, the caller holding it; what a
    /// decode that failed did is.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Budget`] where the data is past what's left of
    /// `budget`, and [`Error::Unreadable`] where it doesn't read for a reason
    /// that's the caller's: past a stream's bound ([`Why::Limit`]), a
    /// password, or an I/O failure.
    pub fn data<'s, D: Streams + ?Sized, S: Sink<Fault> + ?Sized>(
        &self,
        streams: &'s D,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<Cow<'s, [u8]>>, Error> {
        match limits::decoded(streams, self.stream, budget) {
            Ok(data) => Ok(Some(data)),
            Err(refused) => {
                gone_without(self.stream, refused, sink)?;
                Ok(None)
            }
        }
    }
}

impl fmt::Debug for Packet<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Packet")
            .field("name", &self.name.map(|name| quote_max(name, SHOWN)))
            .field("stream", &self.stream)
            .finish()
    }
}

/// Tells that `stream`'s data is gone without, where the file broke it.
///
/// # Errors
///
/// Why it was refused, where that's the caller's.
pub(super) fn gone_without<S: Sink<Fault> + ?Sized>(
    stream: ObjectId,
    refused: Refused,
    sink: &mut S,
) -> Result<(), Error> {
    let unreadable = match refused {
        Refused::Budget(exhausted) => return Err(exhausted.into()),
        Refused::Unreadable(unreadable) => unreadable,
    };
    if !unreadable.goes_without() {
        return Err(unreadable.into());
    }
    if sink.wants() {
        let fault = match unreadable.why {
            Why::Damaged => Fault::DamagedObject(stream),
            _ => Fault::Undecoded(stream),
        };
        sink.fault(Place::new(Some(stream), None), fault);
    }
    Ok(())
}
