//! What a report says of a file in this crate's own types: an object's
//! reference, a PDF version and where bytes are. Each prints, orders and
//! hashes as pdf-objects' type of the same meaning, which the walk reads
//! and this crate's API never names; one is made from the other here
//! alone ([`Own`]), never by a public `From`, which would name pdf-objects'
//! type in the API.

use std::fmt;
use std::str::FromStr;

use crate::object::ObjectId;

/// An indirect object's number and generation (ISO 32000-2, 7.3.10): the
/// object a finding is in ([`Finding::object`](crate::Finding::object)),
/// and one a hold names ([`Hold::Only`](crate::Hold::Only)).
///
/// Ordered and hashed by its number, then its generation. Its `Display`
/// is the two with a space between, `12 0`, so `{id} R` writes a reference
/// to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectRef {
    /// Its object number.
    pub number: u32,
    /// Its generation.
    pub generation: u16,
}

impl ObjectRef {
    /// The reference to object `number`, of `generation`.
    #[must_use]
    pub const fn new(number: u32, generation: u16) -> ObjectRef {
        ObjectRef { number, generation }
    }

    /// The object as the walk names it.
    pub(crate) const fn id(self) -> ObjectId {
        ObjectId::new(self.number, self.generation)
    }
}

impl fmt::Display for ObjectRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.number, self.generation)
    }
}

/// A PDF version, `1.7` or `2.0`: the one a file is checked at
/// ([`Options::version`](crate::Options::version)), a file's own
/// ([`Report::version`](crate::Report::version)), and the one an allowance
/// holds from ([`Allowance::from`](crate::Allowance::from)).
///
/// Ordered by its major number, then its minor. Its `Display` is the two
/// with a dot between, `1.7`. Read from text ([`FromStr`]), it's one of the
/// versions the model has, `1.0` to `1.7` or `2.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// Its major number, before the dot.
    pub major: u8,
    /// Its minor number, after the dot.
    pub minor: u8,
}

impl Version {
    /// Version `major.minor`.
    #[must_use]
    pub const fn new(major: u8, minor: u8) -> Version {
        Version { major, minor }
    }

    /// The version as the walk names it.
    pub(crate) const fn lower(self) -> crate::version::Version {
        crate::version::Version::new(self.major, self.minor)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// One of the versions the model has, as it writes them: `1.0` to `1.7`,
/// or `2.0`, and nothing around it.
impl FromStr for Version {
    type Err = VersionError;

    fn from_str(text: &str) -> Result<Version, VersionError> {
        (crate::grammar::version(text).map(Own::own)).ok_or(VersionError)
    }
}

/// Text that names none of the versions the model has
/// ([`Version`]'s `FromStr`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a PDF version, 1.0 to 1.7 or 2.0")]
#[non_exhaustive]
pub struct VersionError;

/// Where a finding's bytes are ([`Finding::at`](crate::Finding::at)): from
/// [`start`](Span::start) to before [`end`](Span::end) in the file, or,
/// where [`stream`](Span::stream) names one, in that stream's decoded data.
/// Made only by a check.
///
/// Ordered and hashed by its stream, then its start, then its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    stream: Option<ObjectRef>,
    start: usize,
    end: usize,
}

impl Span {
    /// The stream whose decoded data the bytes are in: an object stream, a
    /// content stream or the metadata stream; none for the file's own
    /// bytes.
    #[must_use]
    pub const fn stream(&self) -> Option<ObjectRef> {
        self.stream
    }

    /// Where its first byte is.
    #[must_use]
    pub const fn start(&self) -> usize {
        self.start
    }

    /// Where the byte after its last is.
    #[must_use]
    pub const fn end(&self) -> usize {
        self.end
    }

    /// It as pdf-objects' span, which the walk made it of.
    pub(crate) fn lower(self) -> crate::object::Span {
        let stream = self.stream.map(ObjectRef::id);
        crate::object::Span::new(stream, self.start, self.end)
    }
}

/// A value of pdf-objects' as this crate's API gives it: an object's id as
/// an [`ObjectRef`], a version as a [`Version`], a span as a [`Span`], and
/// one that may be none as its own or none.
pub(crate) trait Own {
    /// This crate's type for it.
    type Own;

    /// The value, as this crate's own type has it.
    fn own(self) -> Self::Own;
}

impl Own for ObjectId {
    type Own = ObjectRef;

    fn own(self) -> ObjectRef {
        ObjectRef::new(self.number, self.generation)
    }
}

impl Own for crate::version::Version {
    type Own = Version;

    fn own(self) -> Version {
        Version::new(self.major, self.minor)
    }
}

impl Own for crate::object::Span {
    type Own = Span;

    fn own(self) -> Span {
        Span {
            stream: self.stream().own(),
            start: self.start(),
            end: self.end(),
        }
    }
}

impl<T: Own> Own for Option<T> {
    type Own = Option<T::Own>;

    fn own(self) -> Option<T::Own> {
        self.map(Own::own)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    use super::*;
    use crate::object;
    use crate::version;

    fn hash(value: impl Hash) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }

    /// An object's reference prints, orders and hashes as pdf-objects' id
    /// of the same number and generation, and each is made from the other
    /// whole.
    #[test]
    fn an_objects_reference_is_pdf_objects_id_in_all_but_name() {
        let ids = [
            (0, 0),
            (0, 65535),
            (1, 0),
            (1, 1),
            (12, 0),
            (12, 7),
            (4_294_967_295, 0),
            (4_294_967_295, 65535),
        ]
        .map(|(n, g)| ObjectId::new(n, g));
        for id in ids {
            let own = id.own();
            assert_eq!((own.number, own.generation), (id.number, id.generation));
            assert_eq!(own, ObjectRef::new(id.number, id.generation));
            assert_eq!(own.id(), id);
            assert_eq!(own.to_string(), id.to_string());
            assert_eq!(format!("{own} R"), format!("{id} R"));
            assert_eq!(hash(own), hash(id), "{id}");
            for other in ids {
                assert_eq!(own.cmp(&other.own()), id.cmp(&other), "{id}, {other}");
            }
        }
    }

    /// A version prints, orders and hashes as pdf-objects' of the same
    /// numbers, each made from the other whole; and read from text it's one
    /// of the model's, as pdf-arlington reads one, the binary's words for
    /// any other.
    #[test]
    fn a_version_is_pdf_objects_in_all_but_name_and_reads_as_the_models() {
        let versions = [(0, 0), (1, 0), (1, 4), (1, 7), (1, 10), (2, 0), (255, 255)]
            .map(|(major, minor)| version::Version::new(major, minor));
        for lower in versions {
            let own = lower.own();
            assert_eq!((own.major, own.minor), (lower.major, lower.minor));
            assert_eq!(own, Version::new(lower.major, lower.minor));
            assert_eq!(own.lower(), lower);
            assert_eq!(own.to_string(), lower.to_string());
            assert_eq!(hash(own), hash(lower), "{lower}");
            for other in versions {
                assert_eq!(own.cmp(&other.own()), lower.cmp(&other), "{lower}, {other}");
            }
        }
        let texts = [
            "1.0", "1.4", "1.7", "2.0", "1.8", "2.1", "0.9", "1", "1.", ".7", " 1.7", "1.7 ",
            "1.07", "", "2.0.0", "one",
        ];
        for text in texts {
            let read = text.parse::<Version>();
            let models = crate::grammar::version(text);
            assert_eq!(read.ok().map(Version::lower), models, "{text:?}");
        }
        assert_eq!("1.7".parse(), Ok(Version::new(1, 7)));
        assert_eq!(
            "1.8".parse::<Version>().unwrap_err().to_string(),
            "not a PDF version, 1.0 to 1.7 or 2.0"
        );
    }

    /// A span gives its stream, start and end as pdf-objects' does, and
    /// orders and hashes as it.
    #[test]
    fn a_span_is_pdf_objects_in_all_but_name() {
        let streams = [None, Some(ObjectId::new(3, 0)), Some(ObjectId::new(3, 1))];
        let ranges = [(0, 0), (0, 9), (7, 9), (9, 9), (0, usize::MAX)];
        let spans: Vec<object::Span> = (streams.iter())
            .flat_map(|&stream| ranges.map(|(start, end)| object::Span::new(stream, start, end)))
            .collect();
        for &lower in &spans {
            let own = lower.own();
            assert_eq!(own.stream().map(ObjectRef::id), lower.stream());
            assert_eq!((own.start(), own.end()), (lower.start(), lower.end()));
            assert_eq!(hash(own), hash(lower), "{lower:?}");
            for &other in &spans {
                assert_eq!(own.cmp(&other.own()), lower.cmp(&other), "{lower:?}");
                assert_eq!(own == other.own(), lower == other, "{lower:?}");
            }
        }
        assert_eq!(None::<object::Span>.own(), None);
        assert_eq!(Some(ObjectId::new(5, 0)).own(), Some(ObjectRef::new(5, 0)));
    }
}
