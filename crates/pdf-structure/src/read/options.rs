//! What a reading reads under: the options a caller opens a file with,
//! and the reader's own caps, which its tests set small.

use pdf_crypt::Password;
use pdf_filters::Backend;
use pdf_objects::limits::Bounds;
use pdf_objects::{Rules, parse};

use super::SECTIONS;

/// The reader's own caps, of the kinds a caller doesn't set: each a
/// constant but in this crate's tests and fuzz body, which set them small
/// ([`Options::caps`]). pdf-objects' parser's on each object
/// ([`parse::Limits::DEFAULT`]: values nested at most
/// [`NESTING`](super::NESTING) deep, and at most 2^25 of them in one); the
/// cross-reference sections the `/Prev` chain may have ([`SECTIONS`]); and
/// the cross-reference entries the reader reads, none for its rule from
/// the file's length ([`Reading::entries`](super::Reading::entries)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caps {
    /// pdf-objects' parser's, on each object.
    pub(crate) parser: parse::Limits,
    /// How many cross-reference sections the `/Prev` chain may have.
    pub(crate) sections: usize,
    /// How many cross-reference entries the reader reads; none for as
    /// many as the file has bytes, or 2²⁰ if that's more.
    pub(crate) entries: Option<usize>,
}

impl Caps {
    /// The caps every reading but the tests' reads under.
    pub(crate) const DEFAULT: Caps = Caps {
        parser: parse::Limits::DEFAULT,
        sections: SECTIONS,
        entries: None,
    };
}

/// How a file is opened: under which [`Bounds`], as of which
/// cross-reference section, by which passwords where it's encrypted, which
/// Flate backend its streams inflate on, whether its faults are looked
/// for, and how it's read where its sections or objects aren't where it
/// says. A caller sets them on a copy
/// of [`Options::DEFAULT`] (`options.section = Some(previous)`, or
/// `options.passwords = &given`, say).
///
/// Its `Debug` prints each password as pdf-crypt's `Password` does, without
/// its text; and two are never compared, as passwords aren't.
/// Not exhaustive, as more choices may come.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Options<'a> {
    /// The bounds it reads under ([`Bounds::DEFAULT`] by default): no
    /// stream it decodes comes to more than [`Bounds::stream_bytes`], more
    /// being cut off there, and the streams it decodes and keeps come to
    /// no more than [`Bounds::memory`] in all, more being cut off, in the
    /// reading's own scope, apart from any call's. Its `work` isn't the
    /// reading's: a call that reads through it spends its own.
    pub bounds: Bounds,
    /// The file as of the cross-reference section at this byte: read from
    /// there along its `/Prev` chain, as if it were the newest, so that
    /// what later updates wrote isn't in it, nor found by a scan for an
    /// object its sections put elsewhere ([`Rules::Iso`]). For an
    /// update's [`Update::previous`](crate::Update::previous), that's the
    /// revision it updates. A position in the file's bytes, as every
    /// position a reading gives is, taken exactly: no header's offset is
    /// added to it, nor is a section looked for near it, as one that
    /// `startxref` or a `/Prev` gives is. Where no section reads there,
    /// under [`Rules::Iso`] nothing is read, no object, and the
    /// trailer says why
    /// ([`Unwritten::AsOf`](super::Unwritten::AsOf)): a scan of the file
    /// would find what later updates wrote. How [`Rules::Pdfium`] reads a
    /// file so, [`Options::rules`] says. None, the default, for the file as its
    /// `startxref` gives it. A reading so is of the whole file's bytes, its
    /// length the whole file's: the file as a revision was written, its
    /// bytes up to its end alone, is
    /// [`Reading::prefix`](super::Reading::prefix)'s.
    pub section: Option<usize>,
    /// The backend that inflates the Flate streams it decodes: by default
    /// pdf-filters' `Backend::MinizOxide`, which every build of this crate
    /// has; `Backend::ZlibRs` with its `zlib-rs` feature. On clean data the
    /// two decode alike; on damaged data, how much decodes before a fault,
    /// and the place it says, can differ.
    pub flate: Backend,
    /// The passwords an encrypted file is opened by, in the empty
    /// password's place: each as typed, tried in each of its encodings
    /// (pdf-crypt's `Password::encodings`), as the owner's and then the
    /// user's, every password's that fit the file's revision first, in the
    /// order given, then every password's others (pdf-crypt's
    /// `Handler::open`, given them all). So a later password can open it
    /// before an earlier one that would open it only in an encoding that
    /// doesn't fit. None, the default, for the empty password. A wrong one
    /// leaves it [`Encryption::Locked`](crate::Encryption::Locked), or
    /// [`Encryption::Plain`](crate::Encryption::Plain) where its strings and
    /// streams aren't encrypted, as no password would: the empty one isn't
    /// tried after it. Which opened it is
    /// [`Encryption::Opened`](crate::Encryption::Opened)'s `by`, its index
    /// here. They're borrowed for the open alone: a reading keeps none.
    pub passwords: &'a [Password<'a>],
    /// Whether faults are looked for and kept: [`Faults::Kept`] by default
    /// ([`Source::faults`](crate::Source::faults)), or [`Faults::Off`].
    pub faults: Faults,
    /// The rules a file is read by: [`Rules::Iso`] by default, or as PDFium
    /// reads it ([`Rules::Pdfium`]). They're the rules its objects' tokens
    /// are read by
    /// ([`Parser::rules`](pdf_objects::parse::Parser::rules)), the reading
    /// its streams' filters decode by
    /// ([`filter_reading`](pdf_objects::streams::filter_reading): qpdf's or
    /// PDFium's), and how a file whose cross-reference sections or objects
    /// aren't where it says is read. Whatever recovery they take, each is
    /// said: by a fault ([`Fault`](super::Fault)), or, where the file is
    /// read by scanning, by why its trailer is the scan's
    /// ([`Trailer::unwritten`](crate::Trailer::unwritten)); and an object
    /// read elsewhere says so ([`Origin`](crate::Origin)). A reading with
    /// faults off still says whether it took one
    /// ([`Facts::recovered`](crate::Facts::recovered)).
    ///
    /// Under [`Rules::Iso`], the default, a file is recovered only where it
    /// proves it. A section that doesn't read where `startxref`, a `/Prev`
    /// or a `/XRefStm` puts it is read where that offset puts it counted
    /// from the file's first byte rather than its header, exactly there or
    /// past white-space alone, or at the nearest `xref` or cross-reference
    /// stream within 64 bytes of it, exactly there, where one reads
    /// ([`Fault::Moved`](super::Fault::Moved)). A section's entries are read
    /// at one shift: the section's own move; else one its first object in
    /// use or the one furthest into the file proves, the header's offset
    /// taken back or its `n g obj` found exactly within 64 bytes; else the
    /// shift another section has, as a cut moves everything after it. Each
    /// entry is read where it's written, else at its own `n g obj` at that
    /// shift (exactly, or, the header's offset taken back, past white-space
    /// alone), else where a scan of the file finds its `n g obj`, of its
    /// number and generation, exactly
    /// ([`Origin::Recovered`](crate::Origin::Recovered)), else where it's
    /// written ([`Fault::Shifted`](super::Fault::Shifted)). A file whose
    /// newest section doesn't read is scanned for its objects. Either scan
    /// passes over a stream's data as PDFium's does, by its `/Length` where
    /// `endstream` follows that, else to the first `endstream` or `endobj`,
    /// else nowhere, reading on through the data; but `endstream` is found
    /// wherever it's written, run into the bytes beside it or not, where
    /// PDFium takes only a word of its own, so that keywords written run
    /// together (`endstreamendobj`) end the data there. Where it ends a
    /// stream's data at its `endobj`, before an `endstream`, or passes it by
    /// its `/Length` over one inside it, it scans the file again, each
    /// stream's data to its first `endstream`, and takes from that what it
    /// found nowhere: each object of a number it didn't find, and each
    /// `trailer`. That second scan skips the data the first passed by its
    /// `/Length` so, which is the stream's (ISO 32000-2, 7.3.8.1). So
    /// nothing inside it is taken, a document embedded there among it, as
    /// PDFium takes nothing there. Each scan says where it ended a stream at
    /// `endobj` or found no end to one
    /// ([`Fault::StreamEnd`](super::Fault::StreamEnd)). Where no `/Length`
    /// ends its data at `endstream`, a stream the first scan ended at its
    /// `endobj` is read no further, as PDFium reads it. A literal string a
    /// scan finds no `)` closing is read past, from just past its
    /// `(`, the bytes it held read as tokens, so that what's after it is
    /// found. The first scan says so, once, with how many
    /// ([`Fault::Unclosed`](super::Fault::Unclosed)). An object found again
    /// past such a string stands over the one found before it only where it
    /// reads ([`Fault::Earlier`](super::Fault::Earlier)). So what's read
    /// past one takes nothing out of the reading. A literal string that
    /// lacks its own `)` closes late, at a later one, and holds what's
    /// written up to there. So the first scan reads each line inside each
    /// string that closes by its first three tokens, as qpdf's
    /// reconstruction reads a line's. An object whose `n g obj` starts one
    /// is read there where neither scan found its number elsewhere
    /// ([`Fault::InString`](super::Fault::InString)). None stands over an
    /// object, or an object stream's member, found as written, and a
    /// `trailer` there isn't taken. A table's first subsection numbered
    /// from 1 that starts with object 0's row is read from 0 where each of
    /// its rows in use is at its object's `n g obj` so numbered, where it's
    /// written or at the section's shift
    /// ([`Fault::Renumbered`](super::Fault::Renumbered)). A later section
    /// that doesn't read is said, and what the sections before it gave is
    /// kept.
    ///
    /// Under [`Rules::Pdfium`], a file is read as PDFium reads it, as of
    /// chromium/8152: its sections where they're said, none looked for near,
    /// a `/Prev` or `/XRefStm` of 0 taken for none, and the file scanned for
    /// its objects where `startxref` gives no section that reads, a section
    /// along the `/Prev` chain doesn't read or the chain comes back on
    /// itself, the first object in use its first-written table lists isn't
    /// where the table puts it, a later section's `/XRefStm` doesn't read,
    /// or, once the file is opened, its trailer's `/Root` gives no page (an
    /// encrypted file's, where a password opened it), each said by the
    /// trailer the scan makes
    /// ([`Trailer::unwritten`](crate::Trailer::unwritten)). The scan lists
    /// every `n g obj`, a later one of a number over an earlier but where
    /// that has a higher generation, and each object stream's members at
    /// its place in the file, where its data isn't encrypted, passing over
    /// each stream's data as PDFium's does, by its `/Length` where
    /// `endstream` follows that, else to the first `endstream` or `endobj`
    /// that's a word of its own, else nowhere, reading on through it, and
    /// reading on through a stream no `n g obj` comes before, as PDFium
    /// reads through any words but an object's. Where no `/Length` ends its
    /// data at `endstream`, a stream it ended at its `endobj` is read no
    /// further, as PDFium reads the object. A literal string it finds no
    /// `)` closing it reads to the file's end, finding nothing after it, as
    /// PDFium reads a string, a dictionary's value or one between objects.
    /// It says so ([`Fault::Unclosed`](super::Fault::Unclosed)). Its trailer
    /// is each `trailer` dictionary and cross-reference stream's, a later
    /// one's keys over an earlier's; and it's merged over what the sections
    /// had given, each object the scan doesn't find kept where they put it.
    /// A file it doesn't scan finds its objects as under [`Rules::Iso`]
    /// where that takes no recovery. A file it scans is read as one whose
    /// sections don't read, whatever they gave: it has no revisions and no
    /// update ([`Reading::revisions`](super::Reading::revisions),
    /// [`Reading::update`](super::Reading::update)), and no base for an
    /// update after it ([`write::Base::of`](crate::write::Base::of)). Read
    /// as of a section ([`Options::section`]), it's read by the sections
    /// from there: where one given doesn't read, the file is scanned, but
    /// none is verified, a later one that doesn't read is said and what the
    /// newer gave kept, and no page is looked for.
    ///
    /// It parts from PDFium in what it parses: each object's tokens are read
    /// by PDFium's rules, but its structure by this crate's reader, by ISO
    /// 32000-2's rules, so a damaged dictionary PDFium's parser reads past
    /// doesn't read here; and the scan reads tokens, not objects, so a `(`
    /// PDFium passes over where a dictionary's key goes is a string here. A
    /// stream's data written on its `stream` keyword's line, its `endstream`
    /// there too, is read to that `endstream`, where PDFium starts the data
    /// on the next line and reads none. And a file PDFium doesn't open, one
    /// without `%PDF-` or an encrypted one no password given opens, is read
    /// all the same, as far as it reads. A few edges of how PDFium finds and
    /// lists sections are read by this crate's rules instead, among them: a
    /// `startxref` more than 4,096 bytes from the file's end, where PDFium
    /// doesn't look, one under 9, and a cross-reference stream's negative
    /// `/Prev`, or a `/Size` negative or past PDFium's cap, each a file
    /// PDFium scans; a `/Prev` written as a real, which PDFium takes as a
    /// number; the first-written section's `/XRefStm`, which PDFium never
    /// reads; which section's entry is taken where two that read list one
    /// object; and an object stream written twice under one number, of
    /// which PDFium decodes both.
    pub rules: Rules,
    /// The reader's own caps, [`Caps::DEFAULT`] but in this crate's tests
    /// and fuzz body.
    pub(crate) caps: Caps,
}

/// What a reading does with the faults it finds ([`Options::faults`]).
/// Not exhaustive, as other ways to take them may come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Faults {
    /// Looked for and kept by the reading, the default: each read keeps
    /// what it tells, and the reading gives them in the whole read's order
    /// ([`Source::faults`](crate::Source::faults)).
    #[default]
    Kept,
    /// None looked for, for a caller that wants none: pdf-objects' parser
    /// asked for none, no fault made, and none kept, and a check the reader
    /// makes only to say a fault, such as reading the file's end back for
    /// its `%%EOF` or sorting an object stream's members for those that
    /// overlap, isn't made. What's read is the same either way: every
    /// object, record, trailer, section and decoded stream, what's
    /// decrypted and what's refused. But nothing says what's wrong with
    /// it: that the encryption dictionary isn't right (`/Perms`), or that a
    /// string didn't decrypt cleanly, among the rest.
    Off,
}

impl Options<'static> {
    /// The options a file is opened with unless it's given others: the
    /// default bounds, the file as its `startxref` gives it, miniz_oxide's
    /// Flate, no password but the empty one, faults looked for, and
    /// [`Rules::Iso`].
    pub const DEFAULT: Options<'static> = Options {
        bounds: Bounds::DEFAULT,
        section: None,
        flate: Backend::MinizOxide,
        passwords: &[],
        faults: Faults::Kept,
        rules: Rules::Iso,
        caps: Caps::DEFAULT,
    };
}

impl Default for Options<'_> {
    fn default() -> Self {
        Options::DEFAULT
    }
}
