//! File specifications, embedded file streams, and associated files
//! (ISO 32000-2, §7.11 and §14.13, Tables 43–46).
//!
//! [`read_spec`] decodes standalone string or `/Filespec` dictionary file
//! specifications; [`embedded_files`] walks a catalog's `/Names /EmbeddedFiles`
//! name tree; [`associated_files`] reads `/AF` arrays on catalog, page, stream,
//! or annotation dictionaries; and [`write_embedded`] / [`write_embedded_tree`]
//! build `/EmbeddedFile` streams, `/Filespec` dictionaries, and
//! `/EmbeddedFiles` name trees.

use std::fmt;

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Budget, BudgetExhausted};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::{self, ObjectStore, Stored};
use pdf_objects::{
    Dict, Object, ObjectId, Resolve, Span, Str, Stream, Streams, Unreadable, Value, Why, dict, text,
};

use crate::date::Date;
use crate::dest::TreeSink;
use crate::info::{Dated, Len, len};
use crate::phases::phase;
use crate::tree::{self, names, write_names};
use crate::{ByRef, Entries, Fault, reached, telling};

/// Associated-file relationship (`/AFRelationship`, ISO 32000-2 §14.13
/// Table 43).
#[derive(Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AfRelationship {
    /// `/Source`: original content from which the PDF or object was derived.
    Source,
    /// `/Data`: data used to derive visual presentation (e.g. Factur-X / ZUGFeRD XML, table CSV).
    Data,
    /// `/Alternative`: alternative representation of content.
    Alternative,
    /// `/Supplement`: supplemental information when none of `Source`/`Data`/`Alternative` applies.
    Supplement,
    /// `/EncryptedPayload`: encrypted payload document.
    EncryptedPayload,
    /// `/FormData`: interactive form data associated with `/AcroForm`.
    FormData,
    /// `/Schema`: schema definition object.
    Schema,
    /// `/Unspecified`: relationship is unknown or unspecified.
    Unspecified,
    /// Non-standard relationship name.
    Other(Box<[u8]>),
}

impl fmt::Debug for AfRelationship {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source => f.write_str("Source"),
            Self::Data => f.write_str("Data"),
            Self::Alternative => f.write_str("Alternative"),
            Self::Supplement => f.write_str("Supplement"),
            Self::EncryptedPayload => f.write_str("EncryptedPayload"),
            Self::FormData => f.write_str("FormData"),
            Self::Schema => f.write_str("Schema"),
            Self::Unspecified => f.write_str("Unspecified"),
            Self::Other(b) => f.debug_tuple("Other").field(&Len(b.len())).finish(),
        }
    }
}

impl AfRelationship {
    /// Parses a `/AFRelationship` name token.
    #[must_use]
    pub fn from_name(name: &[u8]) -> Self {
        match name {
            b"Source" => Self::Source,
            b"Data" => Self::Data,
            b"Alternative" => Self::Alternative,
            b"Supplement" => Self::Supplement,
            b"EncryptedPayload" => Self::EncryptedPayload,
            b"FormData" => Self::FormData,
            b"Schema" => Self::Schema,
            b"Unspecified" => Self::Unspecified,
            other => Self::Other(Box::from(other)),
        }
    }

    /// Raw PDF name bytes for this relationship.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Source => b"Source",
            Self::Data => b"Data",
            Self::Alternative => b"Alternative",
            Self::Supplement => b"Supplement",
            Self::EncryptedPayload => b"EncryptedPayload",
            Self::FormData => b"FormData",
            Self::Schema => b"Schema",
            Self::Unspecified => b"Unspecified",
            Self::Other(b) => b,
        }
    }
}

/// Embedded file stream metadata from a `/Filespec`'s `/EF` dictionary
/// (ISO 32000-2 §7.11.4, Tables 44–45).
///
/// Its `Debug` implementation reports `subtype`'s byte length and whether a
/// checksum is present rather than raw MIME or hash bytes.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EmbeddedFile {
    /// Indirect object ID of the `/Type /EmbeddedFile` stream.
    pub stream_id: ObjectId,
    /// Decoded MIME media type from `/Subtype` (e.g. `"text/plain"`, `"application/xml"`).
    pub subtype: Option<String>,
    /// Uncompressed size in bytes from `/Params /Size`, if given and `>= 0`.
    pub size: Option<u64>,
    /// Creation timestamp from `/Params /CreationDate`.
    pub created: Option<Dated>,
    /// Modification timestamp from `/Params /ModDate`.
    pub modified: Option<Dated>,
    /// 16-byte MD5 checksum from `/Params /CheckSum`, if 16 bytes long.
    pub checksum: Option<[u8; 16]>,
}

impl fmt::Debug for EmbeddedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmbeddedFile")
            .field("stream_id", &self.stream_id)
            .field("subtype", &len(&self.subtype))
            .field("size", &self.size)
            .field("created", &self.created)
            .field("modified", &self.modified)
            .field("has_checksum", &self.checksum.is_some())
            .finish()
    }
}

impl EmbeddedFile {
    /// Reads and filter-decodes (and decrypts, if applicable) the embedded file
    /// stream payload up to `limit` bytes.
    ///
    /// # Errors
    ///
    /// Returns [`Unreadable`] if stream decoding fails or exceeds `limit`
    /// ([`Why::Limit`]).
    pub fn bytes(&self, streams: &impl Streams, limit: usize) -> Result<Vec<u8>, Unreadable> {
        let data = streams.decoded(self.stream_id, limit)?;
        if data.len() > limit {
            return Err(Unreadable::new(
                self.stream_id,
                Why::Limit,
                format!(
                    "{} R exceeds embedded file byte limit ({limit})",
                    self.stream_id
                ),
            ));
        }
        Ok(data.into_owned())
    }
}

/// Decoded PDF file specification (ISO 32000-2 §7.11, Table 43).
///
/// Its `Debug` implementation prints only byte lengths, IDs, and flags—never
/// filenames or descriptions.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FileSpec {
    /// Indirect object ID of the `/Filespec` dictionary, if indirect.
    pub id: Option<ObjectId>,
    /// Name-tree key when read from `/Names /EmbeddedFiles`.
    pub tree_key: Option<String>,
    /// Preferred filename (`/UF`, falling back to `/F`, `/DOS`, `/Unix`, `/Mac`).
    pub name: String,
    /// Explicit `/UF` Unicode filename, if present.
    pub unicode_file: Option<String>,
    /// Explicit `/F` filename, if present.
    pub file: Option<String>,
    /// Optional `/Desc` description string.
    pub description: Option<String>,
    /// `/V` volatile file flag (`false` by default).
    pub volatile: bool,
    /// `/AFRelationship` entry, if present.
    pub relationship: Option<AfRelationship>,
    /// Embedded file stream resolved from `/EF` (`/UF` preferred over `/F`,
    /// `/DOS`, `/Unix`, `/Mac`).
    pub embedded: Option<EmbeddedFile>,
}

impl fmt::Debug for FileSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileSpec")
            .field("id", &self.id)
            .field("tree_key", &len(&self.tree_key))
            .field("name", &Len(self.name.len()))
            .field("unicode_file", &len(&self.unicode_file))
            .field("file", &len(&self.file))
            .field("description", &len(&self.description))
            .field("volatile", &self.volatile)
            .field("relationship", &self.relationship)
            .field("embedded", &self.embedded)
            .finish()
    }
}

impl FileSpec {
    /// The bytes it keeps, its strings' among them.
    fn held(&self) -> usize {
        let text = |text: &Option<String>| text.as_ref().map_or(0, String::len);
        let date = |date: &Option<Dated>| match date {
            Some(Dated::Text(text)) => text.len(),
            Some(Dated::Date(_)) | None => 0,
        };
        let relationship = match &self.relationship {
            Some(AfRelationship::Other(name)) => name.len(),
            _ => 0,
        };
        let embedded = self.embedded.as_ref().map_or(0, |file| {
            text(&file.subtype) + date(&file.created) + date(&file.modified)
        });
        size_of::<Self>()
            + self.name.len()
            + text(&self.tree_key)
            + text(&self.unicode_file)
            + text(&self.file)
            + text(&self.description)
            + relationship
            + embedded
    }
}

/// Reads a single file specification from `raw` (a string or `/Filespec`
/// dictionary, ISO 32000-2 §7.11).
///
/// # Errors
///
/// Returns [`Unreadable`] on reader caps, locked objects/strings, or reference
/// loops.
pub fn read_spec<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    raw: &'o Object,
    within: Option<ObjectId>,
    rules: Rules,
    sink: &mut S,
) -> Result<Option<FileSpec>, Unreadable> {
    read_spec_with_key(&objects, raw, within, None, rules, sink)
}

fn read_spec_with_key<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: &R,
    raw: &'o Object,
    within: Option<ObjectId>,
    tree_key: Option<String>,
    rules: Rules,
    sink: &mut S,
) -> Result<Option<FileSpec>, Unreadable> {
    let Some((obj, id)) = reached(objects, raw, within, sink)? else {
        return Ok(None);
    };
    match obj.value() {
        Value::String(Str::Bytes(bytes), _) => {
            let decoded = text::decode_str(bytes, rules);
            Ok(Some(FileSpec {
                id,
                tree_key,
                name: decoded.clone(),
                unicode_file: None,
                file: Some(decoded),
                description: None,
                volatile: false,
                relationship: None,
                embedded: None,
            }))
        }
        Value::String(Str::Encrypted(_), _) => Err(locked_str(id, "F")),
        Value::Dict(dict) => read_spec_dict(objects, dict, id, tree_key, rules, sink).map(Some),
        _ => {
            say(sink, id, obj.at(), Fault::FileSpecInvalid);
            Ok(None)
        }
    }
}

fn read_spec_dict<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: &R,
    dict: &'o Dict,
    id: Option<ObjectId>,
    tree_key: Option<String>,
    rules: Rules,
    sink: &mut S,
) -> Result<FileSpec, Unreadable> {
    let unicode_file = text_entry(objects, dict, id, "UF", rules, sink)?;
    let file = text_entry(objects, dict, id, "F", rules, sink)?;
    let fallback = if unicode_file.is_none() && file.is_none() {
        let mut found = None;
        for key in ["DOS", "Unix", "Mac"] {
            if let Some(s) = text_entry(objects, dict, id, key, rules, sink)? {
                found = Some(s);
                break;
            }
        }
        found
    } else {
        None
    };
    let name = unicode_file
        .clone()
        .or_else(|| file.clone())
        .or(fallback)
        .unwrap_or_default();

    // `/Desc` in place by PDFium's rules (`FPDFAttachment_GetDescription`
    // reads it by `GetObjectFor`), as a string; its chain by ISO's.
    let description = match rules {
        Rules::Pdfium => match dict.get(b"Desc") {
            Some(desc) if desc.as_reference().is_none() => {
                let mut read = entries(objects, rules, sink);
                string_value(&mut read, desc, id, "Desc")?
            }
            _ => None,
        },
        _ => text_entry(objects, dict, id, "Desc", rules, sink)?,
    };
    let mut read = entries(objects, rules, sink);
    // PDFium reads no /V, so it's read as ISO 32000-2 reads it.
    let wrong = Fault::FileSpecWrongType { key: "V" };
    let volatile = read
        .bool_by(dict, id, "V", Rules::Iso, wrong)?
        .unwrap_or(false);
    let wrong = Fault::FileSpecWrongType {
        key: "AFRelationship",
    };
    let relationship = read.name(dict, id, "AFRelationship", wrong)?;
    let relationship = relationship.map(AfRelationship::from_name);

    let wrong = Fault::FileSpecWrongType { key: "EF" };
    let embedded = match read.dict(dict, id, "EF", wrong)? {
        Some((ef_dict, ef_id)) => read_ef_dict(objects, dict, ef_dict, ef_id, rules, sink)?,
        None => None,
    };

    Ok(FileSpec {
        id,
        tree_key,
        name,
        unicode_file,
        file,
        description,
        volatile,
        relationship,
        embedded,
    })
}

fn read_ef_dict<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: &R,
    spec_dict: &'o Dict,
    ef_dict: &'o Dict,
    within: Option<ObjectId>,
    rules: Rules,
    sink: &mut S,
) -> Result<Option<EmbeddedFile>, Unreadable> {
    // Per ISO 32000-2 §7.11.4 Table 44 and PDFium's `CPDF_FileSpec::GetFileStream`,
    // each `/EF` key must have a corresponding filename key present on the
    // `/Filespec` dictionary itself.
    let mut target = None;
    for key in ["UF", "F", "DOS", "Unix", "Mac"] {
        let Some(raw) = ef_dict.get(key.as_bytes()) else {
            continue;
        };
        if spec_dict.get(key.as_bytes()).is_none_or(Object::is_null) {
            say(sink, within, raw.at(), Fault::FileSpecInvalid);
            continue;
        }
        // Through one reference by PDFium's rules (`GetStreamFor`).
        let mut told = telling(sink, Some(Fault::FileSpecWrongType { key }));
        let objects = ByRef(objects);
        if let Some((stream_id, stream)) =
            access::stream_of_with(objects, raw, within, rules, &mut told)?
        {
            target = Some((stream_id, &stream.dict));
            break;
        }
    }

    let Some((stream_id, sdict)) = target else {
        return Ok(None);
    };

    let stream = Some(stream_id);
    let mut read = entries(objects, rules, sink);
    let wrong = Fault::FileSpecWrongType { key: "Subtype" };
    let subtype = read.name(sdict, stream, "Subtype", wrong)?;
    let subtype = subtype.map(|bytes| String::from_utf8_lossy(bytes).into_owned());

    let (mut size, mut created, mut modified, mut checksum) = (None, None, None, None);
    let wrong = Fault::FileSpecWrongType { key: "Params" };
    if let Some((p_dict, p_id)) = read.dict(sdict, stream, "Params", wrong)? {
        let wrong = Fault::FileSpecWrongType { key: "Size" };
        match read.integer(p_dict, p_id, "Size", wrong)? {
            Some(n) if n >= 0 => size = u64::try_from(n).ok(),
            Some(_) => {
                let at = p_dict.get(b"Size").and_then(Object::at);
                say(read.sink, p_id, at, wrong);
            }
            None => {}
        }
        created = date_entry(objects, p_dict, p_id, "CreationDate", rules, sink)?;
        modified = date_entry(objects, p_dict, p_id, "ModDate", rules, sink)?;
        let wrong = Fault::FileSpecWrongType { key: "CheckSum" };
        let sum = {
            let mut told = telling(sink, Some(wrong));
            let objects = ByRef(objects);
            access::string_for_with(objects, p_dict, p_id, b"CheckSum", rules, &mut told)?
        };
        match sum {
            Some(bytes) if bytes.len() == 16 => {
                let mut arr = [0u8; 16];
                arr.copy_from_slice(bytes);
                checksum = Some(arr);
            }
            Some(_) => {
                let at = p_dict.get(b"CheckSum").and_then(Object::at);
                say(sink, p_id, at, wrong);
            }
            None => {}
        }
    }

    Ok(Some(EmbeddedFile {
        stream_id,
        subtype,
        size,
        created,
        modified,
        checksum,
    }))
}

/// Why the embedded or associated files didn't read ([`embedded_files`],
/// [`associated_files`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The call's budget ran out: its work, by the nodes and items read, or its
    /// memory, by what's kept of each file.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// An object doesn't read for the reader's own reason: a cap, a password,
    /// or its source. Its words and its `source()` are the resolver's.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
}

/// Walks `catalog`'s `/Names /EmbeddedFiles` name tree (ISO 32000-2 §7.7.4),
/// spending `budget`, a unit of its work a node ([`names`]), and each file's
/// size and its strings' in memory, for the caller to give back once it lets
/// them go ([`Budget::release_memory`]): a file can name one long string from
/// many places.
///
/// Returns an empty `Vec` when `/Names` or `/EmbeddedFiles` is absent.
///
/// # Errors
///
/// Returns [`Error::Budget`] past what's left of `budget`, so a list cut
/// short is never given as a whole one, or [`Error::Unreadable`] on reader
/// caps, locked objects/strings, or reference loops.
pub fn embedded_files<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Vec<FileSpec>, Error> {
    let wrong = Fault::FileSpecWrongType { key: "Names" };
    let names_read = entries(&objects, rules, sink).dict(catalog, None, "Names", wrong)?;
    let Some((names_dict, names_id)) = names_read else {
        return Ok(Vec::new());
    };
    let Some(ef_root) = names_dict.get(b"EmbeddedFiles") else {
        return Ok(Vec::new());
    };

    // Listed whole first, as the walk holds the budget its files are charged
    // to. Each entry is one the file wrote, so the list is no longer than it.
    let mut listed = Vec::new();
    let (mut deep, mut spent) = (false, false);
    {
        let sink = TreeSink {
            inner: &mut *sink,
            deep: &mut deep,
            spent: &mut spent,
        };
        let mut walk = names(ByRef(&objects), ef_root, budget.take(), sink);
        let read = walk.try_for_each(|entry| {
            listed.push(entry?);
            Ok::<_, Unreadable>(())
        });
        *budget = walk.into_budget();
        read?;
    }
    if spent {
        // The walk stopped where no work was left, so a unit more is
        // refused, saying what was spent.
        budget.charge_work(1)?;
    }
    let mut out = Vec::new();
    for (key, value) in listed {
        let key = text::decode_str(key, rules);
        let spec = read_spec_with_key(&objects, value, names_id, Some(key), rules, sink)?;
        if let Some(spec) = spec {
            budget.charge_memory(spec.held())?;
            out.push(spec);
        }
    }
    phase!(DEBUG, "files::embedded_files", count = out.len());
    Ok(out)
}

/// Reads the `/AF` Associated Files array on `dict` (a catalog, page, stream,
/// or annotation dictionary, ISO 32000-2 §14.13), spending `budget`: a unit of
/// its work an element, and in memory what [`embedded_files`] has a file cost.
///
/// # Errors
///
/// As [`embedded_files`] fails.
pub fn associated_files<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    dict: &'o Dict,
    within: Option<ObjectId>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Vec<FileSpec>, Error> {
    let Some(found) = entries(&objects, rules, sink).entry(dict, within, "AF")? else {
        return Ok(Vec::new());
    };
    let (af_obj, af_id) = (found.object, found.owner);
    // ISO 32000-2 §14.13 requires an array of file specification dictionaries;
    // under `Rules::Pdfium` tolerate a single direct/indirect dictionary too.
    match af_obj.value() {
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                budget.charge_work(1)?;
                if let Some(spec) = read_spec_with_key(&objects, item, af_id, None, rules, sink)? {
                    budget.charge_memory(spec.held())?;
                    out.push(spec);
                }
            }
            Ok(out)
        }
        Value::Dict(single) if matches!(rules, Rules::Pdfium) => {
            say(
                sink,
                af_id,
                af_obj.at(),
                Fault::FileSpecWrongType { key: "AF" },
            );
            let spec = read_spec_dict(&objects, single, af_id, None, rules, sink)?;
            budget.charge_memory(spec.held())?;
            Ok(vec![spec])
        }
        _ => {
            say(
                sink,
                af_id,
                af_obj.at(),
                Fault::FileSpecWrongType { key: "AF" },
            );
            Ok(Vec::new())
        }
    }
}

/// The entries of a file specification's dictionaries, read through
/// `access` under `rules`.
fn entries<'s, 'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: &'s R,
    rules: Rules,
    sink: &'s mut S,
) -> Entries<'s, ByRef<'s, R>, S> {
    Entries {
        objects: ByRef(objects),
        rules,
        sink,
    }
}

/// `key` as a string, decoded: through one reference by PDFium's rules, as
/// `CPDF_FileSpec::GetFileName` reads a file name (`GetDirectObjectFor`), and
/// its chain by ISO's; a name, or any other type, none and told.
fn text_entry<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: &R,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
    rules: Rules,
    sink: &mut S,
) -> Result<Option<String>, Unreadable> {
    let mut read = entries(objects, rules, sink);
    let Some(found) = read.entry(dict, within, key)? else {
        return Ok(None);
    };
    string_value(&mut read, found.object, found.owner, key)
}

/// `value`, reached in `within`, as `key`'s string, decoded; none, and told,
/// where it's none.
fn string_value<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    read: &mut Entries<'_, R, S>,
    value: &'o Object,
    within: Option<ObjectId>,
    key: &'static str,
) -> Result<Option<String>, Unreadable> {
    match value.value() {
        Value::String(Str::Bytes(bytes), _) => Ok(Some(text::decode_str(bytes, read.rules))),
        Value::String(Str::Encrypted(_), _) => Err(locked_str(within, key)),
        Value::Null => Ok(None),
        _ => {
            say(
                read.sink,
                within,
                value.at(),
                Fault::FileSpecWrongType { key },
            );
            Ok(None)
        }
    }
}

/// `key` as a date, a text string (`GetUnicodeTextFor` by PDFium's rules)
/// read as one; kept as text where it doesn't read as a date, which is told.
fn date_entry<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: &R,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
    rules: Rules,
    sink: &mut S,
) -> Result<Option<Dated>, Unreadable> {
    let wrong = Fault::FileSpecWrongType { key };
    let Some(s) = entries(objects, rules, sink).text(dict, within, key, wrong)? else {
        return Ok(None);
    };
    Ok(Some(match Date::read(&s) {
        Ok(d) => Dated::Date(d),
        Err(error) => {
            let at = dict.get(key.as_bytes()).and_then(Object::at);
            say(sink, within, at, Fault::FileSpecDate { key, error });
            Dated::Text(s)
        }
    }))
}

fn locked_str(id: Option<ObjectId>, key: &'static str) -> Unreadable {
    let oid = id.unwrap_or(ObjectId::new(0, 0));
    Unreadable::new(
        oid,
        Why::Locked,
        format!("{oid} R holds /{key} as ciphertext: it takes a password"),
    )
}

fn say<S: Sink<Fault> + ?Sized>(
    sink: &mut S,
    id: Option<ObjectId>,
    at: Option<Span>,
    fault: Fault,
) {
    if sink.wants() {
        sink.fault(Place::new(id, at), fault);
    }
}

/// Builder describing an embedded file to construct with [`write_embedded`].
///
/// Its `Debug` implementation reports lengths rather than filenames or descriptions.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NewEmbeddedFile {
    /// Filename (`/UF` and ASCII-fallback `/F`).
    pub name: String,
    /// Optional MIME media type (`/Subtype`, e.g. `"application/xml"`).
    pub subtype: Option<String>,
    /// Optional `/Desc` description.
    pub description: Option<String>,
    /// Optional `/AFRelationship` (`Unspecified` recommended for PDF/A-3 and PDF 2.0 when unknown).
    pub relationship: Option<AfRelationship>,
    /// Optional creation date (`/Params /CreationDate`).
    pub created: Option<Date>,
    /// Optional modification date (`/Params /ModDate`).
    pub modified: Option<Date>,
    /// Uncompressed payload length for `/Params /Size`.
    pub size: usize,
}

impl fmt::Debug for NewEmbeddedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewEmbeddedFile")
            .field("name", &Len(self.name.len()))
            .field("subtype", &len(&self.subtype))
            .field("description", &len(&self.description))
            .field("relationship", &self.relationship)
            .field("created", &self.created)
            .field("modified", &self.modified)
            .field("size", &self.size)
            .finish()
    }
}

impl NewEmbeddedFile {
    /// Creates an embedded file descriptor for `name` and payload `size`.
    #[must_use]
    pub fn new(name: impl Into<String>, size: usize) -> Self {
        Self {
            name: name.into(),
            subtype: None,
            description: None,
            relationship: None,
            created: None,
            modified: None,
            size,
        }
    }

    /// Sets the MIME media type (`/Subtype`).
    #[must_use]
    pub fn with_subtype(mut self, subtype: impl Into<String>) -> Self {
        self.subtype = Some(subtype.into());
        self
    }

    /// Sets `/Desc`.
    #[must_use]
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// Sets `/AFRelationship`.
    #[must_use]
    pub fn with_relationship(mut self, rel: AfRelationship) -> Self {
        self.relationship = Some(rel);
        self
    }

    /// Sets `/Params /ModDate`.
    #[must_use]
    pub fn with_modified(mut self, date: Date) -> Self {
        self.modified = Some(date);
        self
    }
}

impl NewEmbeddedFile {
    /// Writes the file into `store` and lists it in the embedded files of
    /// the document whose catalog is object `catalog`, and gives its file
    /// specification's number: `data` as its `/EmbeddedFile` stream and its
    /// file specification, as [`write_embedded`] makes them (its `size`
    /// `data`'s), each an object of its own, the stream first; the
    /// specification under the file's name in the catalog's
    /// `/Names /EmbeddedFiles` name tree, written anew whole
    /// ([`write_names`]) with every file the tree listed but one of the same
    /// name, which it replaces; and, where it has a
    /// [`relationship`](Self::relationship), after the files the catalog's
    /// `/AF` lists (ISO 32000-2, 7.11.4, 14.13).
    ///
    /// The catalog is read whole at its number, and put back whole: its
    /// `/Names`, and its `/AF` where it has a relationship, are its own,
    /// each a copy of the one it had where a reference named it, so a
    /// dictionary or an array other objects name is never changed, and the
    /// object it was in is left as it was. The tree's walk ([`names`])
    /// spends `budget`'s work, a unit a node.
    ///
    /// What's read is read by the read triage, all of it before anything's
    /// put, so a call that fails has put nothing: an object the file
    /// damaged is none (a `/Names` or an `/AF` then a new one, a node of the
    /// tree passed over), as is a loop of references, and a chain of
    /// references is followed 32 deep (pdf-objects'
    /// [`HOPS`](pdf_objects::limits::HOPS)). A tree read short, past the
    /// budget or deeper than [`TREE_DEPTH`](crate::TREE_DEPTH), is refused,
    /// as written again from what was read it would lose the files past
    /// where its walk stopped. The stream is put as `data` is, uncompressed:
    /// a store that compresses what's put does so itself.
    ///
    /// ```
    /// use std::collections::BTreeMap;
    ///
    /// use pdf_semantics::files::{self, AfRelationship, NewEmbeddedFile};
    /// use pdf_semantics::pdf_objects::limits::Budget;
    /// use pdf_semantics::pdf_objects::store::{ObjectStore, Overlay, Stored};
    /// use pdf_semantics::pdf_objects::{Object, ObjectId, dict, pdf_tokenizer::Rules};
    ///
    /// let catalog = ObjectId::new(1, 0);
    /// let file = BTreeMap::from([(catalog, Object::from(dict! { "Type" => Object::name("Catalog") }))]);
    /// let mut store = Overlay::new(&file, 1);
    /// let spec = NewEmbeddedFile::new("data.xml", 0).with_relationship(AfRelationship::Data);
    /// let budget = &mut Budget::default();
    /// let filespec = spec.apply(&mut store, catalog, b"<data/>".to_vec(), budget).unwrap();
    /// // The stream, then its specification, which the catalog's tree and `/AF` list.
    /// assert_eq!(filespec, ObjectId::new(3, 0));
    /// let written = store.lookup(catalog).unwrap().unwrap().as_dict().unwrap();
    /// assert_eq!(written.get(b"AF"), Some(&Object::from(vec![Object::from(filespec)])));
    /// let read = files::embedded_files(Stored::new(&store), written, Rules::Iso, budget, &mut ());
    /// assert_eq!(read.unwrap()[0].id, Some(filespec));
    /// ```
    ///
    /// # Errors
    ///
    /// With nothing put: [`Error::NoCatalog`](crate::Error::NoCatalog)
    /// where object `catalog` holds no dictionary, or one the file damaged;
    /// [`Error::Unreadable`](crate::Error::Unreadable) where it, or an
    /// object on the chain of its `/Names`, of the tree or of its `/AF`,
    /// doesn't read for the caller's reason: past a limit or a cap (a chain
    /// of more than [`HOPS`](pdf_objects::limits::HOPS) references among
    /// them), behind a password, through a filter not taken, or whose source
    /// didn't give its bytes, which is never read as none;
    /// [`Error::Budget`](crate::Error::Budget) where the tree's walk runs
    /// out of `budget`'s work, and
    /// [`Error::TreeTooDeep`](crate::Error::TreeTooDeep) where it's deeper
    /// than [`TREE_DEPTH`](crate::TREE_DEPTH), so that the files it lists
    /// past them aren't lost from the tree written; and
    /// [`Error::TreeWrite`](crate::Error::TreeWrite) where the tree isn't
    /// written ([`write_names`]).
    pub fn apply<S: ObjectStore + ?Sized>(
        &self,
        store: &mut S,
        catalog: ObjectId,
        data: Vec<u8>,
        budget: &mut Budget,
    ) -> Result<ObjectId, crate::Error> {
        let mut object = crate::catalog_object(&*store, catalog)?;
        let held = |key: &[u8]| object.as_dict().and_then(|dict| dict.get(key));
        let mut names_dict = store::copied(&*store, held(b"Names"))?.into_dict();
        let mut entries: Vec<(Vec<u8>, Object)> = Vec::new();
        if let Some(root) = names_dict.get(b"EmbeddedFiles") {
            // The walk holds the budget while it reads, and gives back
            // what's left, however it ends.
            let mut walk = names(Stored::new(&*store), root, budget.take(), Short::default());
            let read = walk.by_ref().try_for_each(|entry| {
                let (key, value) = entry?;
                entries.push((key.to_vec(), value.clone()));
                Ok::<(), Unreadable>(())
            });
            let (left, short) = walk.into_parts();
            *budget = left;
            read?;
            // Written again from what was read, a tree read short would
            // lose the files past where it stopped.
            if short.deep {
                return Err(crate::Error::TreeTooDeep {
                    cap: crate::TREE_DEPTH,
                });
            }
            if short.spent {
                // The walk stopped where no unit was left for a node, which
                // asking for one says.
                budget.charge_work(1)?;
            }
        }
        // Read only where it's written, so a file without a relationship is
        // added to a catalog whose `/AF` doesn't read.
        let af = match self.relationship {
            Some(_) => match held(b"AF") {
                Some(af) => access::follow(Stored::new(&*store), af)?
                    .and_then(|reached| reached.object.as_array())
                    .map(<[Object]>::to_vec),
                None => None,
            },
            None => None,
        };

        let mut spec = self.clone();
        spec.size = data.len();
        let stream_id = store.reserve();
        let filespec = store.reserve();
        let written = write_embedded(&spec, stream_id);
        let key = text::encode(&spec.name);
        entries.retain(|(held, _)| *held != key);
        entries.push((key, Object::from(filespec)));
        names_dict.set("EmbeddedFiles", write_names(entries)?);

        let stream = Stream::new(written.stream_dict, data);
        store.put(stream_id, Object::from(stream));
        store.put(filespec, Object::from(written.filespec_dict));
        crate::set_in(&mut object, "Names", names_dict);
        if self.relationship.is_some() {
            let mut af = af.unwrap_or_default();
            af.push(Object::from(filespec));
            crate::set_in(&mut object, "AF", af);
        }
        store.put(catalog, object);
        Ok(filespec)
    }
}

/// A sink that keeps where a tree's walk stopped short, and nothing else:
/// past its depth ([`Fault::TreeTooDeep`]), or past its work
/// ([`Fault::TreeTooManyNodes`]).
#[derive(Default)]
struct Short {
    deep: bool,
    spent: bool,
}

impl Sink<Fault> for Short {
    fn fault(&mut self, _: Place, fault: Fault) {
        match fault {
            Fault::TreeTooDeep => self.deep = true,
            Fault::TreeTooManyNodes => self.spent = true,
            _ => {}
        }
    }
}

/// Constructed `/EmbeddedFile` stream dictionary and `/Filespec` dictionary.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct WrittenEmbeddedFile {
    /// `/Type /EmbeddedFile` stream dictionary (pair with caller's payload bytes).
    pub stream_dict: Dict,
    /// `/Type /Filespec` dictionary referencing `stream_id`.
    pub filespec_dict: Dict,
}

/// Builds the `/Type /EmbeddedFile` stream dictionary and `/Type /Filespec`
/// dictionary for `spec`, binding the embedded stream at `stream_id`.
#[must_use]
pub fn write_embedded(spec: &NewEmbeddedFile, stream_id: ObjectId) -> WrittenEmbeddedFile {
    let mut params = dict! {
        "Size" => i64::try_from(spec.size).unwrap_or(i64::MAX),
    };
    if let Some(c) = &spec.created {
        params.set("CreationDate", Object::text(&c.write()));
    }
    if let Some(m) = &spec.modified {
        params.set("ModDate", Object::text(&m.write()));
    }

    let mut stream_dict = dict! {
        "Type" => Object::name("EmbeddedFile"),
        "Params" => params,
    };
    if let Some(sub) = &spec.subtype {
        stream_dict.set("Subtype", Object::name(sub.as_bytes()));
    }

    let ascii_f: String = spec
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut filespec_dict = dict! {
        "Type" => Object::name("Filespec"),
        "F" => Object::text(&ascii_f),
        "UF" => Object::text(&spec.name),
        "EF" => dict! {
            "F" => stream_id,
            "UF" => stream_id,
        },
    };
    if let Some(desc) = &spec.description {
        filespec_dict.set("Desc", Object::text(desc));
    }
    if let Some(rel) = &spec.relationship {
        filespec_dict.set("AFRelationship", Object::name(rel.as_bytes()));
    }

    WrittenEmbeddedFile {
        stream_dict,
        filespec_dict,
    }
}

/// Builds a flat `/EmbeddedFiles` name-tree root dictionary from `(name, filespec_id)`
/// entries, encoding each key via ISO 32000-2 §7.9.2.2 text string bytes.
///
/// # Errors
///
/// Returns [`tree::WriteError`] if two entries encode to the same key bytes.
pub fn write_embedded_tree<I, S>(entries: I) -> Result<Dict, tree::WriteError>
where
    I: IntoIterator<Item = (S, ObjectId)>,
    S: AsRef<str>,
{
    write_names(
        entries
            .into_iter()
            .map(|(k, id)| (text::encode(k.as_ref()), Object::from(id))),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_objects::pdf_tokenizer::Rules;
    use pdf_objects::{Object, ObjectId, Unreadable, Why, WithStreams, dict};

    use super::{
        AfRelationship, NewEmbeddedFile, associated_files, embedded_files, read_spec,
        write_embedded, write_embedded_tree,
    };
    use pdf_objects::limits::Budget;

    use crate::date::Date;
    use crate::tests::spends;

    #[test]
    fn round_trip_embedded_and_associated_files_with_debug_hygiene() {
        let stream_id = ObjectId::new(10, 0);
        let spec_id = ObjectId::new(11, 0);
        let payload = b"<invoice>secret</invoice>";
        let desc = NewEmbeddedFile::new("facture-2026.xml", payload.len())
            .with_subtype("text/xml")
            .with_description("Private customer invoice")
            .with_relationship(AfRelationship::Data)
            .with_modified(Date::read("D:20261115120000Z").unwrap());
        let written = write_embedded(&desc, stream_id);
        let ef_tree = write_embedded_tree([("facture-2026.xml", spec_id)]).unwrap();

        let objects = BTreeMap::from([
            (stream_id, Object::stream(written.stream_dict)),
            (spec_id, Object::from(written.filespec_dict)),
        ]);
        let catalog = dict! {
            "Names" => dict! { "EmbeddedFiles" => ef_tree },
            "AF" => vec![Object::from(spec_id)],
        };

        let mut faults = Vec::new();
        let list = embedded_files(
            &objects,
            &catalog,
            Rules::Iso,
            &mut Budget::default(),
            &mut faults,
        )
        .unwrap();
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "facture-2026.xml");
        assert_eq!(
            list[0].description.as_deref(),
            Some("Private customer invoice")
        );
        assert_eq!(list[0].relationship, Some(AfRelationship::Data));
        let emb = list[0].embedded.as_ref().unwrap();
        assert_eq!(emb.subtype.as_deref(), Some("text/xml"));
        assert_eq!(emb.size, Some(payload.len() as u64));

        let streams = WithStreams::new(&objects, |id: ObjectId, _: usize| {
            if id == stream_id {
                Ok(payload.to_vec())
            } else {
                Err(Unreadable::new(id, Why::Damaged, "missing"))
            }
        });
        assert_eq!(emb.bytes(&streams, 1024).unwrap(), payload);

        let af = associated_files(
            &objects,
            &catalog,
            None,
            Rules::Iso,
            &mut Budget::default(),
            &mut faults,
        )
        .unwrap();
        assert_eq!(af.len(), 1);
        assert_eq!(af[0].id, Some(spec_id));

        // A `Debug` is bounded: a name or a description past 64 bytes
        // never whole.
        let long = crate::hygiene::long();
        let mut spec = list[0].clone();
        spec.name.clone_from(&long);
        spec.description = Some(long.clone());
        let desc = desc.with_description(&long);
        crate::hygiene::bounded("a file", &format!("{spec:?} {desc:?}"));
    }

    /// PDFium reads no `/V`, so it's read through its references by either
    /// rules, as ISO 32000-2 reads it.
    #[test]
    fn volatile_by_reference_is_read_through_it_by_either_rules() {
        let objects = BTreeMap::from([(ObjectId::new(1, 0), Object::from(true))]);
        let spec = Object::from(dict! {
            "Type" => Object::name("Filespec"),
            "UF" => Object::text("a.xml"),
            "V" => Object::reference(1),
        });
        for rules in [Rules::Iso, Rules::Pdfium] {
            let mut faults = Vec::new();
            let read = read_spec(&objects, &spec, None, rules, &mut faults);
            assert!(read.unwrap().unwrap().volatile, "{rules:?}");
            assert!(faults.is_empty(), "{faults:?}");
        }
    }

    /// An embedded file is listed in a tree written anew, beside every
    /// file the old one listed but one of its name, and after the files
    /// `/AF` lists: `/Names` and `/AF` set as the catalog's own, each a copy
    /// of the one a reference named, which is left as it was. The stream
    /// and its specification take the next numbers, the stream's put as its
    /// data is.
    #[test]
    fn an_embedded_file_is_written_beside_the_ones_listed_and_the_catalog_holds_its_own() {
        use pdf_objects::store::{ObjectStore, Overlay};

        use crate::tests::{Unreads, id};

        let listed = |names: Vec<Object>| dict! { "Names" => names };
        let old = |key: &str, at: u32| [Object::text(key), Object::from(id(at))];
        let objects = BTreeMap::from([
            (
                id(1),
                Object::from(
                    dict! { "Type" => Object::name("Catalog"), "Names" => id(3), "AF" => id(4) },
                ),
            ),
            (
                id(3),
                Object::from(dict! { "Dests" => id(7), "EmbeddedFiles" => id(5) }),
            ),
            (id(4), Object::from(vec![Object::from(id(6))])),
            (
                id(5),
                Object::from(listed([old("a.txt", 6), old("b.txt", 8)].concat())),
            ),
        ]);
        let file = Unreads {
            objects,
            unread: BTreeMap::new(),
        };
        let mut store = Overlay::new(&file, 9);
        let spec = NewEmbeddedFile::new("b.txt", 0).with_relationship(AfRelationship::Data);
        let budget = &mut Budget::default();
        let filespec = spec
            .apply(&mut store, id(1), b"data".to_vec(), budget)
            .unwrap();
        assert_eq!(filespec, id(11));

        let tree = write_embedded_tree([("a.txt", id(6)), ("b.txt", id(11))]).unwrap();
        let names = dict! { "Dests" => id(7), "EmbeddedFiles" => tree };
        let af = vec![Object::from(id(6)), Object::from(id(11))];
        let catalog = dict! { "Type" => Object::name("Catalog"), "Names" => names, "AF" => af };
        assert_eq!(store.lookup(id(1)), Ok(Some(&Object::from(catalog))));
        let written = write_embedded(
            &NewEmbeddedFile {
                size: 4,
                ..spec.clone()
            },
            id(10),
        );
        let stream = super::Stream::new(written.stream_dict, b"data".to_vec());
        assert_eq!(store.lookup(id(10)), Ok(Some(&Object::from(stream))));
        assert_eq!(
            store.lookup(id(11)),
            Ok(Some(&Object::from(written.filespec_dict)))
        );
        let puts: Vec<ObjectId> = store.into_puts().into_keys().collect();
        assert_eq!(puts, [id(1), id(10), id(11)]);
    }

    /// What the write reads is read by the triage, all before anything's
    /// put: a `/Names`, a node of its tree, or an `/AF` where the file has a
    /// relationship, that doesn't read for the caller's reason is its
    /// `Unreadable`, a walk past the budget is `Budget`, and a tree that
    /// can't be written again is `TreeWrite`, each with nothing put; one
    /// the file damaged is none, written over.
    #[test]
    fn an_embedded_file_reads_by_the_triage_before_it_puts() {
        use pdf_objects::limits::Bounds;
        use pdf_objects::store::Overlay;

        use crate::Error;
        use crate::tests::{Unreads, id};

        let catalog =
            |names: u32, af: u32| Object::from(dict! { "Names" => id(names), "AF" => id(af) });
        let tree = |root: u32| Object::from(dict! { "EmbeddedFiles" => id(root) });
        let kids = |kids: &[u32]| {
            let kids: Vec<Object> = kids.iter().map(|&kid| Object::from(id(kid))).collect();
            Object::from(dict! { "Kids" => kids })
        };
        let leaf =
            |key: &str| Object::from(dict! { "Names" => vec![Object::text(key), Object::from(0)] });
        let objects = BTreeMap::from([
            (id(1), catalog(3, 4)),
            (id(2), catalog(6, 9)),
            (id(3), tree(5)),
            (id(4), Object::from(Vec::<Object>::new())),
            (id(5), kids(&[10, 11])),
            (id(10), leaf("a")),
            (id(11), leaf("b")),
            (id(12), kids(&[7])),
            (id(13), tree(12)),
            (
                id(14),
                Object::from(
                    dict! { "Names" => vec![Object::text("a"), Object::from(0), Object::text("a"), Object::from(1)] },
                ),
            ),
            (id(15), tree(14)),
            (id(16), catalog(8, 4)),
            (id(17), catalog(13, 4)),
            (id(18), catalog(15, 4)),
            (id(19), catalog(3, 7)),
            (id(20), catalog(3, 9)),
            (id(21), catalog(22, 4)),
            (id(22), tree(100)),
            (id(23), catalog(24, 4)),
            (id(24), tree(101)),
        ]);
        // A tree one level deeper than it's read: a chain of nodes from
        // 100, each the only kid of the one before, down to a leaf.
        let deepest = 100 + u32::try_from(crate::TREE_DEPTH).unwrap() + 1;
        let mut objects = objects;
        for node in 100..deepest {
            objects.insert(id(node), kids(&[node + 1]));
        }
        objects.insert(id(deepest), leaf("deep"));
        let unread = BTreeMap::from([
            (id(6), Why::Locked),
            (id(7), Why::Bounds),
            (id(8), Why::Damaged),
            (id(9), Why::Locked),
        ]);
        let file = Unreads { objects, unread };
        let unreadable = |n: u32, why: Why| {
            Error::Unreadable(Unreadable::new(
                id(n),
                why,
                format!("{} R doesn't read", id(n)),
            ))
        };
        let plain = NewEmbeddedFile::new("new", 0);
        let related = plain.clone().with_relationship(AfRelationship::Data);
        // Two nodes read, and a third asked for.
        let mut two = Bounds::DEFAULT.with_work(2).budget();
        two.charge_work(2).unwrap();
        let spent = two.charge_work(1).unwrap_err();
        let repeated =
            Error::TreeWrite(super::tree::WriteError::RepeatedName { key: b"a".to_vec() });
        for (catalog, spec, work, refused) in [
            // A `/Names` past a password.
            (2, &plain, None, unreadable(6, Why::Locked)),
            // A node of the tree past the bounds.
            (17, &plain, None, unreadable(7, Why::Bounds)),
            // An `/AF` past a password or the bounds, where it's written.
            (20, &related, None, unreadable(9, Why::Locked)),
            (19, &related, None, unreadable(7, Why::Bounds)),
            // The walk of three nodes past a budget of two.
            (1, &plain, Some(2), Error::Budget(spent)),
            // A key the tree holds twice.
            (18, &plain, None, repeated),
            // A tree deeper than it's read.
            (
                21,
                &plain,
                None,
                Error::TreeTooDeep {
                    cap: crate::TREE_DEPTH,
                },
            ),
        ] {
            let mut budget = work.map_or_else(Budget::default, |work| {
                Bounds::DEFAULT.with_work(work).budget()
            });
            let mut store = Overlay::new(&file, 200);
            let written = spec.apply(&mut store, id(catalog), Vec::new(), &mut budget);
            assert_eq!(written, Err(refused.clone()), "{catalog}");
            assert!(store.into_puts().is_empty(), "{refused:?}: nothing put");
        }
        // A tree as deep as it's read, from 101.
        let mut store = Overlay::new(&file, 200);
        assert!(
            plain
                .apply(&mut store, id(23), Vec::new(), &mut Budget::default())
                .is_ok()
        );
        // A walk the budget holds, and an `/AF` past the bounds where the
        // file has no relationship, which isn't read.
        let mut budget = Bounds::DEFAULT.with_work(3).budget();
        let mut store = Overlay::new(&file, 200);
        assert!(
            plain
                .apply(&mut store, id(19), Vec::new(), &mut budget)
                .is_ok()
        );
        // A `/Names` the file damaged is written over.
        let mut store = Overlay::new(&file, 200);
        let filespec = related
            .apply(&mut store, id(16), Vec::new(), &mut Budget::default())
            .unwrap();
        let written = store.into_puts().remove(&id(16)).unwrap();
        let names = written
            .as_dict()
            .unwrap()
            .get(b"Names")
            .unwrap()
            .as_dict()
            .unwrap();
        let tree = write_embedded_tree([("new", filespec)]).unwrap();
        assert_eq!(names, &dict! { "EmbeddedFiles" => tree });
    }

    /// One long string that many files name is charged for each of them: the
    /// files' names here, and their descriptions by ISO's rules.
    #[test]
    fn a_name_many_files_share_is_charged_for_each() {
        let id = |number| ObjectId::new(number, 0);
        let (files, long) = (20, 5000);
        let spec = dict! { "Type" => Object::name("Filespec"), "F" => id(4), "Desc" => id(4) };
        let objects = BTreeMap::from([
            (id(4), Object::text(&"a".repeat(long))),
            (id(5), Object::from(spec)),
        ]);
        let names =
            (0..files).flat_map(|n| [Object::text(&format!("{n:03}")), Object::from(id(5))]);
        let kid = dict! { "Names" => names.collect::<Vec<_>>() };
        let catalog = dict! {
            "Names" => dict! { "EmbeddedFiles" => kid },
            "AF" => vec![Object::from(id(5)); files],
        };
        for (rules, strings) in [(Rules::Pdfium, 2), (Rules::Iso, 3)] {
            let least = files * strings * long;
            spends(least, |budget| {
                embedded_files(&objects, &catalog, rules, budget, &mut ())
            });
            spends(least, |budget| {
                associated_files(&objects, &catalog, None, rules, budget, &mut ())
            });
        }
    }
}
