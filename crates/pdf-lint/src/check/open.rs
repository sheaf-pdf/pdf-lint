//! A file checked from its bytes: read whole beside its reading by ISO
//! 32000-2's rules, opened with the passwords given, and walked
//! ([`check_with_reading`]); its newest update alone set against the
//! revision before it; its version; and the bytes its findings are at, as
//! the text report shows them. This is all the crate's API gives of a
//! file's reading, which is pdf-structure's.

use std::fmt;
use std::sync::Arc;

use pdf_structure::pdf_crypt;
use zeroize::Zeroizing;

use super::own::{self, Own};
use super::{
    Finding, Hold, Made, Options, Report, check_with_reading, checksummed, file_version_of,
};
use crate::bytes::{self, WithReading};
use crate::object::ObjectId;
use crate::source::{Encryption, Source};

/// How many bytes of a finding's place its snippet shows.
const SHOWN: usize = 96;

/// A password to open an encrypted file with
/// ([`Options::passwords`]), as typed: text, before any encoding, which
/// the reader tries in each a writer may have set it in. A clone shares
/// its text, which is held once and wiped from memory when the last of
/// them is dropped; its `Debug` gives none of it.
#[derive(Clone)]
pub struct Password(Arc<Zeroizing<String>>);

impl Password {
    /// `text` as a password: the `String` itself is kept, not a copy of
    /// it, so wiping the password wipes what was typed.
    #[must_use]
    pub fn new(text: String) -> Password {
        Password(Arc::new(Zeroizing::new(text)))
    }
}

/// That it's a password, and no byte of it.
impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(..)")
    }
}

/// Why a file isn't checked ([`check`]), or its version not read
/// ([`file_version`]). Any bytes read otherwise: what's wrong with a file
/// that opens is in its report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum OpenError {
    /// The file is encrypted, its strings or its streams, and neither the
    /// empty password nor one given ([`Options::passwords`]) opens it: what's
    /// in its object streams would be missing, its content unread, and its
    /// strings ciphertext.
    #[error("{}", locked(*.given))]
    Locked {
        /// Whether a password was given, and none given opens it; else it
        /// needs one.
        given: bool,
    },
    /// The newest update alone was asked for ([`Options::last_update`]),
    /// and the file has none: one cross-reference section, or a newest one
    /// written before the one it follows.
    #[error(
        "it has no incremental update (one cross-reference section, or a newest one written before the one it follows)"
    )]
    NoUpdate,
}

/// [`OpenError::Locked`]'s words.
fn locked(given: bool) -> &'static str {
    match given {
        true => "no password given opens it",
        false => "it needs a password",
    }
}

/// The objects of the file `data` that `hold` names, held to the model
/// ([`Options::model`]): each reached from the trailer as the file's newest
/// cross-reference section writes it, and then from each object stream and
/// from a linearized file's linearization dictionary, its first object
/// (ISO 32000-2, F.3.3), at the file's version unless `options` says
/// another; and each earlier revision's trailer when every object is held,
/// or, a cross-reference stream, when `hold` names its number, with what
/// that revision had at a number a later one wrote over or freed read from
/// the file as the revision was written; what each object stream held holds
/// that it mustn't ([`Rule::Packed`]); the content of what's held
/// ([`Rule::Balance`], [`Rule::Marked`], [`Rule::Operator`],
/// [`Rule::Operands`], [`Rule::Resource`], [`Rule::Content`]) and the
/// resources it doesn't use ([`Rule::Unused`]); the common structures: the
/// page tree, from the catalog the trailer as written leads to, by ISO's
/// rules ([`Rule::PageTree`]) and set beside PDFium's ([`Rule::Viewer`]),
/// each name and number tree the walk reaches, read again from its root
/// ([`Rule::Tree`]), and the catalog's XMP packet ([`Rule::Xmp`]); each
/// color space and font the walk reaches, read again
/// ([`Rule::ColorSpace`], [`Rule::Font`]); and whether a file that says
/// it's linearized holds ([`Rule::Linearization`], [`Rule::Updated`],
/// [`Report::linearized`]). The [module](super)'s documentation says each
/// in full.
///
/// The file is read whole, by ISO 32000-2's rules, whose recovery is the
/// verified one: a section or an object away from where the file says is
/// read only where the file proves it, so the pages are reached and each
/// recovery is still a finding ([`Rule::Reader`]), as is a trailer the
/// reader couldn't read as written. An encrypted file is opened by the
/// empty password or one of [`Options::passwords`], and what it encrypts
/// is checked decrypted.
///
/// With [`Options::last_update`], what's held is what the newest
/// incremental update wrote, not what `hold` names, and the revision
/// before it is checked too ([`Report::before`]).
///
/// # Errors
///
/// An [`OpenError`] where the file isn't checked: it's encrypted and no
/// password given opens it, or its newest update alone is asked for and it
/// has none.
///
/// [`Rule::Packed`]: super::Rule::Packed
/// [`Rule::Balance`]: super::Rule::Balance
/// [`Rule::Marked`]: super::Rule::Marked
/// [`Rule::Operator`]: super::Rule::Operator
/// [`Rule::Operands`]: super::Rule::Operands
/// [`Rule::Resource`]: super::Rule::Resource
/// [`Rule::Content`]: super::Rule::Content
/// [`Rule::Unused`]: super::Rule::Unused
/// [`Rule::PageTree`]: super::Rule::PageTree
/// [`Rule::Viewer`]: super::Rule::Viewer
/// [`Rule::Tree`]: super::Rule::Tree
/// [`Rule::Xmp`]: super::Rule::Xmp
/// [`Rule::ColorSpace`]: super::Rule::ColorSpace
/// [`Rule::Font`]: super::Rule::Font
/// [`Rule::Linearization`]: super::Rule::Linearization
/// [`Rule::Updated`]: super::Rule::Updated
/// [`Rule::Reader`]: super::Rule::Reader
pub fn check(data: &[u8], hold: &Hold, options: &Options) -> Result<Report, OpenError> {
    check_under(data, hold, options, &bytes::Options::DEFAULT)
}

/// [`check`] of `data` read under `read`'s bounds, which the fuzz target
/// sets small, where [`check`] reads under the reader's defaults.
pub(crate) fn check_under(
    data: &[u8],
    hold: &Hold,
    options: &Options,
    read: &bytes::Options,
) -> Result<Report, OpenError> {
    let passwords = typed(&options.passwords);
    let file = opened(data, &passwords, read)?;
    if !options.last_update {
        return Ok(check_with_reading(&file, hold, options));
    }
    let Some(update) = file.document().update() else {
        return Err(OpenError::NoUpdate);
    };
    // The revision before: its bytes up to where it ends, as it was
    // written, else the file as of its section.
    let revisions = file.document().revisions();
    let end = (revisions.iter().find(|r| r.at == update.previous)).and_then(|r| r.end);
    let previous = match end.map(|end| end.line()) {
        Some(end) => with_reading(&data[..end], &passwords, read),
        None => {
            let mut as_of = *read;
            as_of.section = Some(update.previous);
            with_reading(data, &passwords, &as_of)
        }
    };
    let made = |id| match previous.document().contains(id) {
        true => Made::Merged,
        false => Made::Built,
    };
    let hold = Hold::Only(
        (update.objects.iter())
            .map(|&id| (id.own(), made(id)))
            .collect(),
    );
    // Both as one version, the file's unless another is asked for, as a
    // version moves findings; and the revision before held as merged, so
    // that only the update's findings take the exempt keys.
    let mut options = options.clone();
    (options.version).get_or_insert_with(|| file_version_of(&file).own());
    let mut merged = options.clone();
    merged.exempt = Vec::new();
    let before = check_with_reading(&previous, &Hold::All(Made::Merged), &merged);
    let mut report = check_with_reading(&file, &hold, &options);
    report.before = Some(Box::new(before));
    Ok(report)
}

/// The version of the file `data`: its header's (1.4 when it has none that
/// reads), or its catalog's `/Version` when that's later, read as [`check`]
/// reads the file, opened with [`Options::passwords`]; what
/// [`Report::version`] gives of a file checked. Of `options`, it reads the
/// passwords alone.
///
/// # Errors
///
/// [`OpenError::Locked`] where the file is encrypted and no password given
/// opens it, as [`check`] gives it.
pub fn file_version(data: &[u8], options: &Options) -> Result<own::Version, OpenError> {
    let passwords = typed(&options.passwords);
    let file = opened(data, &passwords, &bytes::Options::DEFAULT)?;
    Ok(file_version_of(&file).own())
}

/// `passwords` as the reader takes them, which tries each in each of its
/// encodings.
fn typed(passwords: &[Password]) -> Vec<pdf_crypt::Password<'_>> {
    (passwords.iter())
        .map(|password| pdf_crypt::Password(password.0.as_str()))
        .collect()
}

/// `data` read whole beside its reading ([`with_reading`]), or that it's
/// encrypted and no password of `passwords` opens it, though it encrypts
/// its strings or streams.
fn opened<'d>(
    data: &'d [u8],
    passwords: &[pdf_crypt::Password],
    read: &bytes::Options,
) -> Result<WithReading<&'d [u8]>, OpenError> {
    let file = with_reading(data, passwords, read);
    match file.document().encryption() {
        Encryption::Locked => Err(OpenError::Locked {
            given: !passwords.is_empty(),
        }),
        _ => Ok(file),
    }
}

/// `data` read whole beside its reading, opened by `passwords` under
/// `options`, which in memory can't fail. Every file is read by ISO
/// 32000-2's rules, whose recovery is the verified one: a section or an
/// object away from where the file says is read only where the file proves
/// it, so the pages are reached and each recovery is still a finding.
fn with_reading<S: bytes::ByteSource>(
    data: S,
    passwords: &[pdf_crypt::Password],
    options: &bytes::Options,
) -> WithReading<S> {
    let mut options = *options;
    options.passwords = passwords;
    options.rules = bytes::Rules::Iso;
    WithReading::new(data, &options).expect("a file in memory reads")
}

/// The bytes each finding of a file is at ([`Finding::at`]), as the text
/// report shows them under the finding's line: the file's own, or those of
/// a stream's decoded data, which only the file's reading gives. Made once
/// for a file, of the bytes and options it was checked with, and asked
/// finding by finding, in the report's order.
///
/// The file is read again, once, the first time a finding in a stream is
/// asked for, so that a report whose findings are all in the file's own
/// bytes, or one that's never shown, costs nothing more. The data of the
/// stream a finding before was in is kept, as findings in one stream come
/// together.
///
/// Its `Debug` gives the file by its length, and none of what's decoded.
pub struct Snippets<'a> {
    data: &'a [u8],
    options: &'a Options,
    /// What the file is read under: the reader's defaults, but in the fuzz
    /// target.
    read: bytes::Options<'static>,
    /// The file, read beside its reading the first time a finding in a
    /// stream is asked for.
    file: Option<WithReading<&'a [u8]>>,
    /// The stream a finding before was in, content's or the metadata
    /// stream's, decoded again for its bytes.
    content: Option<(ObjectId, Vec<u8>)>,
}

impl<'a> Snippets<'a> {
    /// The snippets of the file `data`, as `options` opens it: the bytes
    /// and the options its report was made with.
    #[must_use]
    pub fn new(data: &'a [u8], options: &'a Options) -> Snippets<'a> {
        Snippets::under(data, options, &bytes::Options::DEFAULT)
    }

    /// [`Snippets::new`] of `data` read under `read`'s bounds, as
    /// [`check_under`] reads it.
    pub(crate) fn under(
        data: &'a [u8],
        options: &'a Options,
        read: &bytes::Options<'static>,
    ) -> Snippets<'a> {
        Snippets {
            data,
            options,
            read: *read,
            file: None,
            content: None,
        }
    }

    /// The bytes `finding` is at, the first 96 of them, printable ASCII as
    /// it is and any other byte escaped (`\n`, `\x1B`), with `…` where
    /// there are more; of a finding in a stream's decoded data, with which
    /// stream's after them, `(of 12 0 R's data, decoded)`. None for a
    /// finding with no bytes, and for one in a stream whose data doesn't
    /// decode here as the check read it.
    ///
    /// A stream's data is an object stream's as the file's reading holds
    /// it; else a content stream's or the metadata stream's, decoded again
    /// as the check read it, one whose only fault is its Flate checksum
    /// whole.
    pub fn line(&mut self, finding: &Finding) -> Option<String> {
        let at = finding.at?;
        let Some(stream) = at.stream() else {
            return Some(snippet(self.data, at));
        };
        let file = self.file.get_or_insert_with(|| {
            with_reading(self.data, &typed(&self.options.passwords), &self.read)
        });
        // An object stream's data, which the document holds; else a
        // content stream's or the metadata stream's, which the reading
        // decodes again, as content was read: one whose only fault is its
        // checksum whole.
        let id = stream.id();
        let decoded = match file.document().held(id) {
            Some(decoded) => Some(decoded),
            None => {
                if self.content.as_ref().is_none_or(|(held, _)| *held != id) {
                    self.content = (file.decoded_within(id, usize::MAX))
                        .and_then(|decoded| decoded.or_else(checksummed).ok())
                        .map(|data| (id, data));
                }
                self.content.as_ref().map(|(_, data)| &data[..])
            }
        };
        let decoded = decoded?;
        Some(format!(
            "{}   (of {stream} R's data, decoded)",
            snippet(decoded, at)
        ))
    }
}

/// The file by its length, whether it's been read again, and the stream
/// whose data is kept by its number: no byte of the file or of what's
/// decoded.
impl fmt::Debug for Snippets<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snippets")
            .field("data", &format_args!("{} bytes", self.data.len()))
            .field("read", &self.file.is_some())
            .field("stream", &self.content.as_ref().map(|(id, _)| id))
            .finish_non_exhaustive()
    }
}

/// The bytes at `at`, the first [`SHOWN`] of them, printable ASCII as it is
/// and any other byte escaped.
fn snippet(data: &[u8], at: own::Span) -> String {
    let end = at.end().min(data.len());
    let start = at.start().min(end);
    let mut out = String::new();
    for &b in &data[start..end.min(start + SHOWN)] {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7E => out.push(b as char),
            _ => out.push_str(&format!("\\x{b:02X}")),
        }
    }
    if end - start > SHOWN {
        out.push('…');
    }
    out
}
