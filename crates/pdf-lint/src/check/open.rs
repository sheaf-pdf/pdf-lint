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
    Finding, Hold, MEMORY, Made, Options, Report, STREAM_BYTES, check_with_reading, checksummed,
    file_version_of,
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
///
/// Matched by its variant: it's neither compared nor copied, so that a
/// variant that holds its cause can come without a breaking release.
#[derive(Debug, thiserror::Error)]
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
/// What reading a hostile file may cost is bounded by the options: what
/// one stream decodes to and what the reading keeps decoded in all
/// ([`Options::stream_bytes`], [`Options::memory`]), and what the checks
/// decode of content and of fonts' streams ([`Options::content_budget`],
/// [`Options::font_budget`]). Flate data is inflated by pdf-filters'
/// miniz_oxide backend, which no option changes.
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
    let passwords = typed(&options.passwords);
    let read = read_under(options);
    let file = opened(data, &passwords, &read)?;
    if !options.last_update {
        return Ok(check_with_reading(&file, hold, options));
    }
    let Some(update) = file.document().update() else {
        return Err(OpenError::NoUpdate);
    };
    let previous = revision_before(data, &file, update.previous, &passwords, &read);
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

/// What `options` has a file read under: the reader's defaults, but the
/// bounds they set ([`Options::stream_bytes`], [`Options::memory`]).
fn read_under(options: &Options) -> bytes::Options<'static> {
    let mut read = bytes::Options::DEFAULT;
    read.bounds.stream_bytes = options.stream_bytes.unwrap_or(STREAM_BYTES);
    read.bounds.memory = options.memory.unwrap_or(MEMORY);
    read
}

/// The revision before the newest update of `data`, whose reading is
/// `file` and whose section follows the one at `previous`: its bytes up to
/// where it ends, as it was written, else the file as of its section.
fn revision_before<'d>(
    data: &'d [u8],
    file: &WithReading<&'d [u8]>,
    previous: usize,
    passwords: &[pdf_crypt::Password],
    read: &bytes::Options,
) -> WithReading<&'d [u8]> {
    let revisions = file.document().revisions();
    let end = (revisions.iter().find(|r| r.at == previous)).and_then(|r| r.end);
    match end.map(|end| end.line()) {
        Some(end) => with_reading(&data[..end], passwords, read),
        None => {
            let mut as_of = *read;
            as_of.section = Some(previous);
            with_reading(data, passwords, &as_of)
        }
    }
}

/// The version of the file `data`: its header's (1.4 when it has none that
/// reads), or its catalog's `/Version` when that's later, read as [`check`]
/// reads the file, opened with [`Options::passwords`]; what
/// [`Report::version`] gives of a file checked. Of `options`, it reads the
/// passwords and the reading's bounds alone.
///
/// # Errors
///
/// [`OpenError::Locked`] where the file is encrypted and no password given
/// opens it, as [`check`] gives it.
pub fn file_version(data: &[u8], options: &Options) -> Result<own::Version, OpenError> {
    let passwords = typed(&options.passwords);
    let file = opened(data, &passwords, &read_under(options))?;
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
/// for a report, of the bytes and options its file was checked with, and
/// asked finding by finding, in the report's order.
///
/// A report's findings are of the file as it was checked for it, so one
/// made by [`Snippets::new`] is asked the findings of the report [`check`]
/// gave, and not those of the report before an update's
/// ([`Report::before`]), which are of the revision before: a stream the
/// update wrote again has other bytes there. Those are
/// [`Snippets::before`]'s.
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
    /// Whether the findings asked are the revision's before the newest
    /// update ([`Snippets::before`]), not the file's.
    before: bool,
    /// The file, or the revision before its newest update, read beside its
    /// reading the first time a finding in a stream is asked for: none
    /// inside where the revision before is asked of a file with no update.
    file: Option<Option<WithReading<&'a [u8]>>>,
    /// The stream a finding before was in, content's or the metadata
    /// stream's, decoded again for its bytes.
    content: Option<(ObjectId, Vec<u8>)>,
}

impl<'a> Snippets<'a> {
    /// The snippets of the file `data`, as `options` opens it: the bytes
    /// and the options its report was made with, for that report's own
    /// findings.
    #[must_use]
    pub fn new(data: &'a [u8], options: &'a Options) -> Snippets<'a> {
        Snippets {
            data,
            options,
            before: false,
            file: None,
            content: None,
        }
    }

    /// The snippets of the revision before the newest update of the file
    /// `data`, as `options` opens it: for the findings of the report
    /// before an update's ([`Report::before`], which a check with
    /// [`Options::last_update`] gives), a stream's data read from that
    /// revision as the check read it, its bytes up to where it ends, else
    /// the file as of its section. Of a file with no update, a finding in
    /// a stream has no line.
    #[must_use]
    pub fn before(data: &'a [u8], options: &'a Options) -> Snippets<'a> {
        Snippets {
            before: true,
            ..Snippets::new(data, options)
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
            let passwords = typed(&self.options.passwords);
            let read = read_under(self.options);
            let file = with_reading(self.data, &passwords, &read);
            if !self.before {
                return Some(file);
            }
            let update = file.document().update()?;
            let previous = update.previous;
            Some(revision_before(
                self.data, &file, previous, &passwords, &read,
            ))
        });
        let file = file.as_ref()?;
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

/// The file by its length, whether it's the revision before its newest
/// update that's asked, whether it's been read again, and the stream whose
/// data is kept by its number: no byte of the file or of what's decoded.
impl fmt::Debug for Snippets<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snippets")
            .field("data", &format_args!("{} bytes", self.data.len()))
            .field("before", &self.before)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::{Made, Rule};

    /// A file of one page whose content stream, 4 0 R, is `content`, and,
    /// with `update`, an incremental update that writes 4 0 R again.
    fn file(content: &str, update: Option<&str>) -> Vec<u8> {
        let stream = |content: &str| {
            let length = content.len();
            format!("<< /Length {length} >>\nstream\n{content}\nendstream")
        };
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
                    /Resources << >> /Contents 4 0 R >>";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            page.to_string(),
            stream(content),
        ];
        let mut file = String::from("%PDF-1.7\n");
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(file.len());
            file += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
        }
        let table = file.len();
        file += "xref\n0 5\n0000000000 65535 f \n";
        for offset in offsets {
            file += &format!("{offset:010} 00000 n \n");
        }
        file += &format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n");
        if let Some(content) = update {
            let at = file.len();
            file += &format!("4 0 obj\n{}\nendobj\n", stream(content));
            let xref = file.len();
            file += &format!("xref\n4 1\n{at:010} 00000 n \n");
            file += &format!("trailer\n<< /Size 5 /Root 1 0 R /Prev {table} >>\n");
            file += &format!("startxref\n{xref}\n%%EOF\n");
        }
        file.into_bytes()
    }

    /// A finding of the revision before an update, in a stream the update
    /// wrote again, is shown with the bytes that revision had, by the
    /// snippets of the revision before; the file's own snippets are of the
    /// update's findings, and show the stream as the update wrote it.
    #[test]
    fn a_finding_before_an_update_is_shown_with_its_revisions_bytes() {
        let old = "0 0 0 rg\nxyzzy\n0 0 10 10 re f";
        let new = "1 1 1 RG\nplugh\n0 0 5 5 re S";
        let hold = Hold::All(Made::Merged);
        // The first revision alone: what its finding's bytes are.
        let first = file(old, None);
        let options = Options::default();
        let report = check(&first, &hold, &options).unwrap();
        let [finding] = report.findings.as_slice() else {
            panic!("{report}");
        };
        assert_eq!(finding.rule, Rule::Operator, "{report}");
        let alone = Snippets::new(&first, &options).line(finding);
        assert_eq!(alone.as_deref(), Some("xyzzy   (of 4 0 R's data, decoded)"));
        // Of a file with no update, the revision before has no stream.
        assert_eq!(Snippets::before(&first, &options).line(finding), None);
        // Updated: the update's finding, and the one before it.
        let updated = file(old, Some(new));
        let newest = Options {
            last_update: true,
            ..Options::default()
        };
        let report = check(&updated, &hold, &newest).unwrap();
        let before = report.before.as_deref().expect("the revision before");
        let ([wrote], [had]) = (report.findings.as_slice(), before.findings.as_slice()) else {
            panic!("{report}\n{before}");
        };
        assert_eq!(had, finding);
        assert_eq!((wrote.at, wrote.rule), (had.at, had.rule), "{report}");
        let mut own = Snippets::new(&updated, &newest);
        assert_eq!(
            own.line(wrote).as_deref(),
            Some("plugh   (of 4 0 R's data, decoded)")
        );
        let mut earlier = Snippets::before(&updated, &newest);
        assert_eq!(earlier.line(had), alone);
        assert_eq!(earlier.line(had), alone, "asked again, the data kept");
        // A finding in the file's own bytes is the same of either.
        let debug = format!("{earlier:?}");
        assert!(debug.contains("before: true"), "{debug}");
    }

    /// The options' bounds are the reading's: a stream past
    /// [`Options::stream_bytes`] is cut off there, so its content isn't
    /// read, which the report counts as not checked; within it, and by
    /// default, it's read. [`file_version`] and [`Snippets`] read under
    /// them too.
    #[test]
    fn a_file_is_read_under_its_options_bounds() {
        let content = "0 0 m 1 1 l S\n".repeat(64);
        let data = file(&format!("{content}xyzzy"), None);
        let hold = Hold::All(Made::Merged);
        let within = |stream_bytes| Options {
            stream_bytes,
            ..Options::default()
        };
        let default = check(&data, &hold, &Options::default()).unwrap();
        assert_eq!((default.content, default.findings.len()), (1, 1));
        assert_eq!((STREAM_BYTES, MEMORY), (256 << 20, 2 << 30));
        let roomy = within(Some(content.len() + 5));
        assert_eq!(check(&data, &hold, &roomy).unwrap(), default);
        let small = within(Some(content.len() + 4));
        let cut = check(&data, &hold, &small).unwrap();
        assert_eq!((cut.content, cut.findings.len()), (0, 0), "{cut}");
        let why: Vec<&str> = cut.unchecked.keys().map(|u| u.why.as_str()).collect();
        assert_eq!(why, ["content decoded past what's read of one unit"]);
        assert_eq!(file_version(&data, &small).unwrap(), default.version);
        // The finding the default reading made has no bytes under the
        // smaller bound, its stream not decoding within it.
        let finding = &default.findings[0];
        assert_eq!(Snippets::new(&data, &small).line(finding), None);
        let line = Snippets::new(&data, &roomy).line(finding);
        assert_eq!(line.as_deref(), Some("xyzzy   (of 4 0 R's data, decoded)"));
    }
}
