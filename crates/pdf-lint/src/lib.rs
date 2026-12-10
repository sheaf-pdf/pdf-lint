//! Validate PDF files against the Arlington PDF Model and ISO 32000-2.
//!
//! `pdf-lint` combines two layers of validation:
//!
//! 1. **Arlington grammar walk ([`pdf_arlington`]):** Walks every object
//!    reachable from the trailer (plus object streams, linearization
//!    dictionaries, and earlier incremental-update trailers) and evaluates the
//!    embedded Arlington TSV tables—checking key types, required keys, version
//!    gates, allowed values, special-case predicates, broken references, and
//!    duplicate keys.
//! 2. **ISO 32000-2 subsystem checks:** Uses [`pdf_content_streams`],
//!    [`pdf_semantics`], [`pdf_color`], [`pdf_fonts`], and [`pdf_linearize`] to
//!    validate content streams (`q`/`Q` balance, marked content, operator
//!    states, operand types, resource bindings), page trees (including viewer
//!    vs. ISO divergences), name/number trees, XMP metadata, color spaces,
//!    fonts, object-stream packing rules, and Annex F linearization.
//!
//! # Entry Points
//!
//! - [`check()`] validates a file from its bytes, reading it by ISO
//!   32000-2's rules and opening it with the passwords its [`Options`]
//!   give: the objects a [`Hold`] names, their content, fonts and metadata
//!   streams, what earlier revisions had, and Annex F linearization; or,
//!   with [`Options::last_update`], the newest incremental update alone,
//!   set against the revision before it.
//! - [`Report`] holds all [`Finding`]s (with exact byte [`Span`]s) and
//!   summary counts, and supports baseline diffing via [`Report::since`],
//!   [`Report::by_path`], and [`Report::beyond`].
//! - [`Model`] is the Arlington model a check reads
//!   ([`Options::model`]): the embedded one by default
//!   ([`Model::embedded`]), or one read from a folder of its tables
//!   ([`Model::load`]); any number in one process, each check against the
//!   one its options name.
//! - [`Finding::code`] is a finding's [`Code`], a name for the kind of
//!   thing it says, which stays as it is where its value's words may
//!   change: `missing`, `font/widths-length`. [`Code::all`] lists them.
//! - [`Snippets`] gives the bytes each finding is at, as the text report
//!   shows them.
//!
//! The API names no other crate's types: an object's reference, a PDF
//! version and a span of bytes are this crate's own ([`ObjectRef`],
//! [`Version`], [`Span`]), a file is its bytes, and an error under one of
//! this crate's is reached as its `source()`, as any error: its type isn't
//! this crate's API. Every type of a report and of a check's options is at
//! the crate's root.
//!
//! # Example
//!
//! A file whose page has a key the model doesn't list, checked with every
//! object held as built, so that the key is a finding:
//!
//! ```
//! use pdf_lint::{Hold, Made, Options, Rule, check};
//!
//! let objects = [
//!     "<< /Type /Catalog /Pages 2 0 R >>",
//!     "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
//!     "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> /MyKey true >>",
//! ];
//! let mut file = String::from("%PDF-1.7\n");
//! let mut offsets = Vec::new();
//! for (i, object) in objects.iter().enumerate() {
//!     offsets.push(file.len());
//!     file += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
//! }
//! let table = file.len();
//! file += "xref\n0 4\n0000000000 65535 f \n";
//! for offset in offsets {
//!     file += &format!("{offset:010} 00000 n \n");
//! }
//! file += &format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n");
//!
//! let report = check(file.as_bytes(), &Hold::All(Made::Built), &Options::default())?;
//! let [finding] = report.findings.as_slice() else {
//!     panic!("{report}");
//! };
//! assert_eq!(finding.rule, Rule::Unlisted);
//! assert_eq!((finding.table.as_str(), finding.key.as_str()), ("PageObject", "MyKey"));
//! assert_eq!(finding.path, "Root/Pages/Kids[0]");
//! assert_eq!(finding.object.map(|id| id.number), Some(3));
//! # Ok::<(), pdf_lint::OpenError>(())
//! ```

pub mod allowance;
pub mod check;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
#[cfg(test)]
mod hygiene;
#[cfg(test)]
mod qpdf;

pub use allowance::{Allowance, AllowanceError, Allowances};
pub use check::own::{ObjectRef, Span, Version, VersionError};
pub use check::{
    Class, Code, Digest, Exempt, ExemptError, Finding, Hold, HoldError, Linearized, Made, Model,
    OpenError, Options, Password, Report, Rule, Snippets, Unchecked, Unlisted, UnlistedIn, check,
    file_version,
};

// The names this crate's modules reach the family's by: pdf-structure's
// `read` module is `bytes` here, the name it has had. None is public: the
// crate's API names no other crate's item.
use pdf_arlington::predicate;
use pdf_objects::{object, text, version};
use pdf_structure::read as bytes;
use pdf_structure::source;

/// What a model is loaded from, and why one doesn't load
/// ([`Model::load`](crate::Model::load)): the tables the checker reads by
/// name, which a model must have, and the errors of a folder that doesn't
/// read. A model's tables are pdf-arlington's, which reads no file itself.
pub mod grammar {
    use std::io;
    use std::path::PathBuf;

    // The model's types, as this crate's modules name them.
    pub(crate) use pdf_arlington::grammar::*;

    /// The tables the checker reads by name, which a model must have: the
    /// trailer's two; the object streams', which nothing in the model links
    /// to but an object stream, so the checker visits each as it; the
    /// linearization dictionary's, which nothing links to, which the
    /// checker visits a linearized file's as; and those it checks a
    /// metadata stream and associated files as where the model has no row
    /// for them. A slice, not an array of a fixed length, so a table can
    /// come without a breaking release.
    pub const NAMED: &[&str] = &[
        "FileTrailer",
        "XRefStream",
        "ObjectStream",
        "LinearizationParameterDict",
        "Metadata",
        "ArrayOfFileSpecifications",
    ];

    /// Why [`Model::load`](crate::Model::load) doesn't read a model: its
    /// folder, or a table in it, can't be read, the tables read don't make
    /// a model, or the model they make lacks a table the checker reads by
    /// name. The error under one is its source, which its words don't
    /// repeat: a walk of `source()`, as anyhow's `{:#}` makes, writes both.
    #[derive(Debug, thiserror::Error)]
    #[non_exhaustive]
    pub enum LoadError {
        /// The folder, or a table in it, can't be read.
        #[error("reading {path}")]
        Read {
            /// The folder's path, or the table's.
            path: PathBuf,
            /// Why, as std says.
            #[source]
            error: io::Error,
        },
        /// The folder reads, but an entry of it doesn't: std's error, as it
        /// is.
        #[error(transparent)]
        Entry(io::Error),
        /// A table's file name isn't UTF-8, so it names no table.
        #[error("{path}: not a UTF-8 name")]
        Name {
            /// The table's path.
            path: PathBuf,
        },
        /// The folder has no `.tsv` file.
        #[error("{dir} has no tables")]
        Empty {
            /// The folder's path.
            dir: PathBuf,
        },
        /// The tables don't make a model: a table's name holds a tab or a
        /// line break, said before its file is read, or a table breaks a
        /// rule of the model's files, said after its path, with its line.
        /// The error is the model's reader's, its words and its source,
        /// held as any error is: its type is no part of this crate's API,
        /// which names no other crate's, so it's to print, not to downcast.
        #[error(transparent)]
        Model(Box<dyn std::error::Error + Send + Sync>),
        /// The model lacks a table the checker reads by name ([`NAMED`]).
        #[error("it has no {table} table, which the checker reads by name")]
        Lacks {
            /// The table.
            table: &'static str,
        },
    }

    impl LoadError {
        /// pdf-arlington's `error`, as [`LoadError::Model`] holds it.
        pub(crate) fn model(error: Error) -> LoadError {
            LoadError::Model(Box::new(error))
        }
    }
}

/// The extensions a file declares, read from a
/// [`Source`](pdf_structure::Source) with what its XMP packet tells
/// ([`read`](extension::read)), as pdf-arlington's
/// [`extension`](pdf_arlington::extension) reads them. Those a model names
/// are [`Model::extensions`]'s.
pub(crate) mod extension {
    use std::collections::BTreeSet;

    use pdf_arlington::extension::Claims;

    use crate::check::{Packet, read_packet};
    use crate::source::Source;

    /// The extensions `source` declares alone ([`read`]'s), for the tests
    /// that ask no more of it.
    #[cfg(test)]
    pub(crate) fn declared(source: &dyn Source) -> BTreeSet<String> {
        read(source).0
    }

    /// What `source`'s metadata says, its packet read once
    /// ([`read_packet`]): the extensions it declares, as the model names
    /// them, from its trailer's `/Root` and its catalog's XMP packet, as
    /// pdf-arlington's [`declared`](pdf_arlington::extension::declared)
    /// reads them; and the packet as read: the catalog's metadata stream
    /// it's the data of, where that's known
    /// ([`metadata_stream`](pdf_semantics::xmp::metadata_stream)), what
    /// [`xmp::read`](pdf_semantics::xmp::read) told of it, kept, each place
    /// naming that stream, at bytes of its data, and what stopped the read,
    /// if anything did, after which nothing counts; or why it isn't read.
    /// The packet is read as XML, so a claim is one in the namespace it's
    /// bound to; what a packet claims before anything that stops the read
    /// counts.
    ///
    /// Which packet is read depends on the source. Where it gives the
    /// reader's own account of a stream's data ([`Source::decoded_within`]),
    /// as a file's reading does, it's the data of the catalog's metadata
    /// stream, decrypted and decoded through its filters, as content is
    /// read: one whose only fault is its Flate checksum is read whole
    /// ([`checksummed`](crate::check::checksummed)), and one whose data
    /// doesn't come whole (another fault, filters the reader doesn't take,
    /// a password, the reader's own cap on a stream's data) claims nothing.
    /// Where it gives no stream's data so, as a document alone doesn't, it's
    /// the packet the document holds in plain view, unfiltered and not
    /// encrypted ([`Source::metadata`]), as one read from a file holds it
    /// and one made in memory is given it
    /// ([`Document::set_metadata`](pdf_structure::Document::set_metadata)).
    pub(crate) fn read(source: &dyn Source) -> (BTreeSet<String>, Packet) {
        let resolve = |id| source.get(id).ok().cloned();
        let trailer = source.trailer().dict();
        let (read, packet) = read_packet(source, trailer);
        let mut claims = Claims::default();
        claims.pdfa_part = read.pdfa_part.as_deref();
        claims.pdfvt_version = read.pdfvt_version.as_deref();
        let declared = pdf_arlington::extension::declared(trailer.get(b"Root"), claims, &resolve);
        (declared, packet)
    }

    #[cfg(test)]
    mod tests {
        use pdf_objects::dict;
        use pdf_objects::limits::Budget;
        use pdf_semantics::{Fault, xmp};

        use super::*;
        use crate::object::{Object, ObjectId};
        use crate::source::Document;
        use crate::version::Version;

        /// A document's catalog, through its trailer's reference, and its
        /// metadata, both declare.
        #[test]
        fn a_document_declares_through_its_catalog_and_metadata() {
            let mut doc =
                Document::new(Version::new(2, 0), dict! { "Root" => Object::reference(1) });
            let iso = dict! { "BaseVersion" => Object::name("2.0"), "ExtensionLevel" => 32001 };
            doc.insert(
                1,
                dict! {
                    "Type" => Object::name("Catalog"),
                    "Extensions" => dict! { "ISO_" => iso },
                },
            );
            assert_eq!(declared(&doc), BTreeSet::from(["ISO_TS_32001".to_string()]));
            assert_eq!(declared(&doc), quietly(&doc));
            doc.set_metadata(Some(xmp(r#"pdfaid:part="3""#)));
            let both = ["ISO_19005_3", "ISO_TS_32001"].map(String::from);
            assert_eq!(declared(&doc), BTreeSet::from(both));
            assert_eq!(declared(&doc), quietly(&doc));
        }

        /// What `doc` declares, its packet read with no stream and a sink that
        /// wants no faults, so none is looked for: what [`declared`] gives,
        /// which reads it with both, as neither changes what's read.
        fn quietly(doc: &Document) -> BTreeSet<String> {
            let resolve = |id| doc.get(id).ok().cloned();
            let read = (doc.metadata())
                .map(|xml| {
                    xmp::read(xml, None, &Budget::default(), &mut ())
                        .unwrap_or_else(|error| error.read)
                })
                .unwrap_or_default();
            let mut claims = Claims::default();
            claims.pdfa_part = read.pdfa_part.as_deref();
            claims.pdfvt_version = read.pdfvt_version.as_deref();
            pdf_arlington::extension::declared(doc.trailer().dict().get(b"Root"), claims, &resolve)
        }

        /// A packet read once, for what it declares and what it tells: with
        /// faults, the same claims as [`declared`]'s, and as without them;
        /// each fault kept in the catalog's metadata stream, which the packet
        /// names, at its bytes there, or in no object where no catalog names
        /// the stream, which it leaves not known; and what stops the read,
        /// what's claimed before it counted.
        #[test]
        fn a_packet_read_once_declares_as_declared_and_keeps_its_faults() {
            let vt = "<pdfvtid:GTS_PDFVTVersion>PDF/VT-2</pdfvtid:GTS_PDFVTVersion>";
            let faulty = packet(r#"pdfaid:part="3" x=y"#, vt);
            let clean = packet(r#"pdfaid:part="3""#, vt);
            let mut doc =
                Document::new(Version::new(2, 0), dict! { "Root" => Object::reference(1) });
            let catalog = dict! {
                "Type" => Object::name("Catalog"),
                "Metadata" => Object::reference(5),
            };
            doc.insert(1, catalog);
            let stream = |data: &[u8]| {
                let dict = dict! {
                    "Type" => Object::name("Metadata"),
                    "Subtype" => Object::name("XML"),
                };
                crate::object::Stream::new(dict, data.to_vec())
            };
            let both = ["ISO_19005_3", "PDF_VT2"].map(String::from);
            for (data, faults) in [(&clean, 0), (&faulty, 1)] {
                doc.insert(5, stream(data));
                doc.set_metadata(Some(data.clone()));
                let (claimed, got) = read(&doc);
                assert_eq!(claimed, BTreeSet::from(both.clone()));
                assert_eq!(claimed, declared(&doc));
                assert_eq!(claimed, quietly(&doc));
                assert_eq!(got.stream, Some(ObjectId::new(5, 0)));
                assert_eq!(got.len, data.len());
                assert!(got.stopped.is_none());
                assert_eq!(got.kept.told().len(), faults);
                for (place, fault, count) in got.kept.told() {
                    assert_eq!(*fault, Fault::XmpAttribute);
                    assert_eq!(*count, 1);
                    assert_eq!(place.object, Some(ObjectId::new(5, 0)));
                    // A place in the packet, the stream's data decoded.
                    assert_eq!(place.at(), None);
                    let at = place.decoded().unwrap();
                    assert_eq!(at.stream(), Some(ObjectId::new(5, 0)));
                    assert!(data[at.range()].starts_with(b"<rdf:Description"));
                }
            }
            // With no catalog to name its stream, a fault's in no object.
            let mut alone = Document::new(Version::new(2, 0), dict! {});
            alone.set_metadata(Some(faulty.clone()));
            let (claimed, got) = read(&alone);
            assert_eq!(claimed, BTreeSet::from(both.clone()));
            assert_eq!(got.stream, None);
            assert_eq!(got.kept.told().len(), 1);
            let place = got.kept.told()[0].0;
            assert_eq!((place.object, place.at()), (None, None));
            let stream = place.decoded().map(|at| at.stream());
            assert_eq!(stream, Some(None), "in the packet, of no stream");
            // What stops the read, with what's claimed before it.
            let stops = [packet(r#"pdfaid:part="3""#, ""), b"</e>".to_vec()].concat();
            alone.set_metadata(Some(stops));
            let (claimed, got) = read(&alone);
            assert_eq!(claimed, BTreeSet::from(["ISO_19005_3".to_string()]));
            assert_eq!(claimed, quietly(&alone));
            assert!(matches!(got.stopped.unwrap().why, xmp::XmpWhy::Xml(_)));
            // With no packet, nothing.
            alone.set_metadata(None);
            let (_, none) = read(&alone);
            assert_eq!((none.stream, none.len), (None, 0));
            assert!(none.kept.told().is_empty() && none.stopped.is_none());
        }

        /// XMP metadata with `attributes` on an element that binds pdfaid's
        /// and pdfvtid's prefixes, and then `elements`.
        fn packet(attributes: &str, elements: &str) -> Vec<u8> {
            format!(
                "<rdf:Description xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" \
                 xmlns:pdfvtid=\"http://www.npes.org/pdfvt/ns/id/\" {attributes}>\
                 {elements}</rdf:Description>"
            )
            .into_bytes()
        }

        /// XMP metadata with `attributes` on an element that binds pdfaid's
        /// prefix.
        fn xmp(attributes: &str) -> Vec<u8> {
            packet(attributes, "")
        }

        /// What a document with `packet` as its metadata declares, which is
        /// what it declared read quietly.
        fn from(packet: &[u8]) -> Vec<String> {
            let mut doc = Document::new(Version::new(2, 0), dict! {});
            doc.set_metadata(Some(packet.to_vec()));
            let declared = declared(&doc);
            let quiet = quietly(&doc);
            assert_eq!(declared, quiet, "{}", String::from_utf8_lossy(packet));
            declared.into_iter().collect()
        }

        /// As an attribute or an element, with spaces round its `=` and
        /// inside its value, in either quotes; and PDF/VT beside it.
        #[test]
        fn metadata_declares_by_an_attribute_or_an_element() {
            let a3 = ["ISO_19005_3"];
            assert_eq!(from(&xmp(r#"pdfaid:part="3" pdfaid:conformance="B""#)), a3);
            assert_eq!(from(&xmp(r#"pdfaid:part = '3'"#)), a3);
            assert_eq!(from(&xmp(r#"pdfaid:part=" 3 ""#)), a3);
            assert_eq!(from(&packet("", "<pdfaid:part> 3 </pdfaid:part>")), a3);
            let element = "<pdfaid:part> 3 </pdfaid:part>\
                 <pdfvtid:GTS_PDFVTVersion>PDF/VT-2</pdfvtid:GTS_PDFVTVersion>";
            assert_eq!(from(&packet("", element)), ["ISO_19005_3", "PDF_VT2"]);
            let attribute = r#"pdfvtid:GTS_PDFVTVersion="PDF/VT-2""#;
            assert_eq!(from(&xmp(attribute)), ["PDF_VT2"]);
            assert_eq!(from(&xmp(r#"pdfaid:part='2'"#)), Vec::<String>::new());
        }

        /// What the reader of bytes this replaced read otherwise, each on
        /// purpose: a claim is XML's, in its namespace.
        #[test]
        fn a_claim_is_read_as_xml() {
            let nothing = Vec::<String>::new();
            let a3 = ["ISO_19005_3"];
            // A prefix bound to nothing, or to another namespace.
            assert_eq!(from(br#"<d pdfaid:part="3"/>"#), nothing);
            let other = br#"<d xmlns:pdfaid="http://example.com/" pdfaid:part="3"/>"#;
            assert_eq!(from(other), nothing);
            // Not markup, in a comment or CDATA.
            assert_eq!(
                from(&packet("", "<!-- <pdfaid:part>3</pdfaid:part> -->")),
                nothing
            );
            assert_eq!(from(&packet("", r#"<!-- pdfaid:part="3" -->"#)), nothing);
            let cdata = "<![CDATA[<pdfaid:part>3</pdfaid:part>]]>";
            assert_eq!(from(&packet("", cdata)), nothing);
            // After what stops the read.
            let late = r#"</e><d xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" pdfaid:part="3"/>"#;
            assert_eq!(from(late.as_bytes()), nothing);
            // But before it, it counts.
            let early = [xmp(r#"pdfaid:part="3""#), b"</e>".to_vec()].concat();
            assert_eq!(from(&early), a3);
            // Under any prefix bound to its namespace, a character by its
            // number, and an element with attributes of its own.
            let another = br#"<d xmlns:p="http://www.aiim.org/pdfa/ns/id/" p:part="3"/>"#;
            assert_eq!(from(another), a3);
            assert_eq!(from(&xmp(r#"pdfaid:part="&#51;""#)), a3);
            let attributed = r#"<pdfaid:part xml:lang="en">3</pdfaid:part>"#;
            assert_eq!(from(&packet("", attributed)), a3);
        }
    }
}

/// The README's examples, run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;

#[cfg(test)]
mod tests {
    use std::path::Path;

    use pdf_objects::text::{pdf_doc_char, pdfium};
    use pdf_structure::pdf_crypt::{Encoding, Password};

    use crate::grammar::{self, Error, LoadError};
    use crate::{Hold, Made, Model, Options, Rule, check};

    /// The README is shown on crates.io and docs.rs, where a path beside the
    /// crate reaches nothing: its licence link is the repository's URL, the
    /// manifest's `repository` and the file, and every link it has is a URL,
    /// so none is a path such as `../` (the crates it names are linked by
    /// their folders in the repository). The crate is Apache-2.0 alone, as
    /// the model it embeds and the parts adapted from TestGrammar are, so the
    /// link is to `LICENSE-APACHE` alone. Nor is an item linked by
    /// reference, `` [`name`] `` with no target, which rustdoc resolves and
    /// crates.io shows as its brackets; a reference the README defines is a
    /// URL too.
    #[test]
    fn the_readmes_licence_link_reaches_the_file() {
        let readme = include_str!("../README.md");
        let repository = env!("CARGO_PKG_REPOSITORY");
        let link = format!("[LICENSE-APACHE]({repository}/blob/main/LICENSE-APACHE)");
        assert!(
            readme.contains(&link),
            "LICENSE-APACHE's link isn't the repository's URL"
        );
        for (at, _) in readme.match_indices("](") {
            let target = &readme[at + 2..];
            let target = &target[..target.find(')').unwrap_or(target.len())];
            assert!(
                target.starts_with("https://"),
                "a link isn't a URL: {target}"
            );
        }
        for (at, _) in readme.match_indices("`]") {
            let line = readme[..at].rsplit('\n').next().unwrap_or_default();
            assert!(
                readme[at + 2..].starts_with(['(', ':']),
                "an item linked by reference: {line}`]"
            );
        }
        let defined = (readme.lines()).filter_map(|line| line.split_once("]: "));
        for (name, target) in defined.filter(|(name, _)| name.starts_with('[')) {
            assert!(
                target.starts_with("https://"),
                "{name}]'s reference isn't a URL: {target}"
            );
        }
    }

    /// A model that lacks a table the checker reads by name is refused,
    /// and the refusal names the table, word for word.
    #[test]
    fn a_model_without_a_table_the_checker_reads_by_name_is_refused() {
        let dir = tempfile::Builder::new()
            .prefix("pdf-lint-model-")
            .tempdir()
            .unwrap();
        let header = grammar::HEADER.join("\t");
        let row = "Rotate\tinteger\t1.0\t\tFALSE\tFALSE\tTRUE\t0\t\t\t\t";
        std::fs::write(dir.path().join("T.tsv"), format!("{header}\n{row}\n")).unwrap();
        let e = Model::load(dir.path()).unwrap_err();
        assert_eq!(
            format!("{e:#}"),
            "it has no FileTrailer table, which the checker reads by name"
        );
    }

    /// A model with every table the checker reads by name but the object
    /// streams' is refused, naming it: the checker visits every object
    /// stream as it.
    #[test]
    fn a_model_without_the_object_streams_table_is_refused() {
        let dir = tempfile::Builder::new()
            .prefix("pdf-lint-model-")
            .tempdir()
            .unwrap();
        let header = grammar::HEADER.join("\t");
        let row = "Rotate\tinteger\t1.0\t\tFALSE\tFALSE\tTRUE\t0\t\t\t\t";
        for table in grammar::NAMED.iter().filter(|&&t| t != "ObjectStream") {
            let path = dir.path().join(format!("{table}.tsv"));
            std::fs::write(path, format!("{header}\n{row}\n")).unwrap();
        }
        let e = Model::load(dir.path()).unwrap_err();
        assert_eq!(
            format!("{e:#}"),
            "it has no ObjectStream table, which the checker reads by name"
        );
    }

    /// A model with every table the checker reads by name but the
    /// linearization dictionary's is refused, naming it: the checker visits
    /// a linearized file's as it.
    #[test]
    fn a_model_without_the_linearization_dictionarys_table_is_refused() {
        let dir = tempfile::Builder::new()
            .prefix("pdf-lint-model-")
            .tempdir()
            .unwrap();
        let header = grammar::HEADER.join("\t");
        let row = "Rotate\tinteger\t1.0\t\tFALSE\tFALSE\tTRUE\t0\t\t\t\t";
        let named = grammar::NAMED.iter();
        for table in named.filter(|&&t| t != "LinearizationParameterDict") {
            let path = dir.path().join(format!("{table}.tsv"));
            std::fs::write(path, format!("{header}\n{row}\n")).unwrap();
        }
        let e = Model::load(dir.path()).unwrap_err();
        assert_eq!(
            format!("{e:#}"),
            "it has no LinearizationParameterDict table, which the checker reads by name"
        );
    }

    /// One file checked under two models in one process, the embedded one
    /// and one loaded from a copy of upstream's tables with one row
    /// changed, a page's `/Dur` a name where it's a number: each check
    /// reads the model its options name, whichever was read before it, so
    /// each gives the same in either order, and what the changed one gives
    /// is what a model loaded afresh from the same tables, checked before
    /// anything else has read it, gives alone. The two differ where the
    /// row does, and nowhere else; and so do their digests.
    #[test]
    fn a_file_checked_under_two_models_gives_each_models_own() {
        let upstream =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../pdf-arlington/model/tsv/latest");
        let dir = tempfile::Builder::new()
            .prefix("pdf-lint-models-")
            .tempdir()
            .unwrap();
        for entry in std::fs::read_dir(&upstream).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap();
            let mut text = std::fs::read_to_string(&path).unwrap();
            if name == "PageObject.tsv" {
                let (row, changed) = ("\nDur\tnumber\t", "\nDur\tname\t");
                assert_eq!(text.matches(row).count(), 1, "the page's /Dur row");
                text = text.replace(row, changed);
            }
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Resources << >> /Dur 5 >>";
        let file = file(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            page,
        ]);
        let under = |model: &'static Model| {
            let options = Options {
                model,
                ..Options::default()
            };
            check(&file, &Hold::All(Made::Built), &options).unwrap()
        };
        let embedded = Model::embedded();
        assert!(std::ptr::eq(Options::default().model, embedded));
        let changed = Model::load(dir.path()).unwrap();
        assert_ne!(changed.digest(), embedded.digest());
        // In either order, each its own.
        let first = (under(embedded), under(changed));
        let second = (under(changed), under(embedded));
        assert_eq!((&first.0, &first.1), (&second.1, &second.0));
        // As a model no check has read yet gives, alone.
        let fresh = Model::load(dir.path()).unwrap();
        assert!(!std::ptr::eq(fresh, changed));
        assert_eq!(fresh.digest(), changed.digest());
        assert_eq!(under(fresh), first.1);
        assert_eq!(under(embedded), first.0);
        // They differ where the row does.
        let (by_embedded, by_changed) = first;
        assert_eq!(by_embedded.findings, [], "{by_embedded}");
        let [finding] = by_changed.findings.as_slice() else {
            panic!("{by_changed}");
        };
        assert_eq!(finding.rule, Rule::Type, "{finding}");
        assert_eq!(
            (finding.table.as_str(), finding.key.as_str()),
            ("PageObject", "Dur")
        );
        let rest = |mut report: crate::Report| {
            report.findings.clear();
            report
        };
        assert_eq!(rest(by_embedded), rest(by_changed));
        // A model's `Debug` is its digest and its tables' count.
        let tables = std::fs::read_dir(&upstream).unwrap().count();
        assert_eq!(
            format!("{changed:?}"),
            format!(
                "Model {{ digest: {}, tables: {tables}, .. }}",
                changed.digest()
            )
        );
    }

    /// A file of `objects`, numbered from 1, the first its catalog, with a
    /// cross-reference table.
    fn file(objects: &[&str]) -> Vec<u8> {
        let mut file = String::from("%PDF-1.7\n");
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(file.len());
            file += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
        }
        let (table, size) = (file.len(), objects.len() + 1);
        file += &format!("xref\n0 {size}\n0000000000 65535 f \n");
        for offset in offsets {
            file += &format!("{offset:010} 00000 n \n");
        }
        file += &format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n");
        file.into_bytes()
    }

    /// A folder that doesn't load says why, word for word: what std said
    /// reading it or a table, after the path, its source; or the rule,
    /// after a table's path, pdf-arlington's words. The chain writes each
    /// after what it's of.
    #[test]
    fn a_folder_that_doesnt_load_says_why() {
        let dir = tempfile::Builder::new()
            .prefix("pdf-lint-load-")
            .tempdir()
            .unwrap();
        let folder = |name: &str| {
            let folder = dir.path().join(name);
            std::fs::create_dir_all(&folder).unwrap();
            folder
        };
        let said = |dir: &Path| match Model::load(dir) {
            Ok(_) => panic!("{} loaded", dir.display()),
            Err(e) => pdf_objects::chain(&e).to_string(),
        };
        let missing = dir.path().join("missing");
        let why = std::fs::read_dir(&missing).unwrap_err();
        assert_eq!(
            said(&missing),
            format!("reading {}: {why}", missing.display())
        );
        let e = Model::load(&missing).unwrap_err();
        assert_eq!(e.to_string(), format!("reading {}", missing.display()));
        let source = std::error::Error::source(&e).map(ToString::to_string);
        assert_eq!(source, Some(why.to_string()));
        let empty = folder("empty");
        std::fs::write(empty.join("README.md"), "no tables\n").unwrap();
        assert_eq!(said(&empty), format!("{} has no tables", empty.display()));
        let binary = folder("binary");
        let table = binary.join("T.tsv");
        std::fs::write(&table, b"\xff\n").unwrap();
        let why = std::fs::read_to_string(&table).unwrap_err();
        assert_eq!(said(&binary), format!("reading {}: {why}", table.display()));
        let broken = folder("broken");
        let table = broken.join("T.tsv");
        std::fs::write(&table, format!("{}\n", grammar::HEADER.join("\t"))).unwrap();
        assert_eq!(said(&broken), format!("{}: no rows", table.display()));
        // pdf-arlington's error, as it is, held as any error: its words,
        // and its source.
        let e = Model::load(&broken).unwrap_err();
        let LoadError::Model(models) = &e else {
            panic!("{e:?}");
        };
        let models = models.downcast_ref::<Error>();
        assert!(matches!(models, Some(Error::Table { .. })), "{e:?}");
        assert_eq!(e.to_string(), table.display().to_string());
        let source = std::error::Error::source(&e).map(ToString::to_string);
        assert_eq!(source.as_deref(), Some("no rows"));
        // A name that isn't UTF-8, where the file system takes one.
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt;
            let named = folder("named");
            let table = named.join(std::ffi::OsStr::from_bytes(b"\xff.tsv"));
            std::fs::write(&table, "").unwrap();
            assert_eq!(
                said(&named),
                format!("{}: not a UTF-8 name", table.display())
            );
        }
    }

    /// A table whose name holds a tab, a line feed or a carriage return
    /// doesn't load from a folder, said by its path's `Debug` before its
    /// file is read: here a folder, which doesn't read, and then a file.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_tables_name_with_a_tab_or_a_line_break_is_refused_before_its_read() {
        let why = "a table's name can't hold a tab or a line break, \
                   which the model's hash would read as a table's text";
        let header = grammar::HEADER.join("\t");
        let row = "Rotate\tinteger\t1.0\t\tFALSE\tFALSE\tTRUE\t0\t\t\t\t";
        let dir = tempfile::Builder::new()
            .prefix("pdf-lint-names-")
            .tempdir()
            .unwrap();
        for (i, name) in ["A\tB", "A\nB", "A\rB"].into_iter().enumerate() {
            let folder = dir.path().join(i.to_string());
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("Z.tsv"), format!("{header}\n{row}\n")).unwrap();
            let table = folder.join(format!("{name}.tsv"));
            std::fs::create_dir(&table).unwrap();
            let e = Model::load(&folder).unwrap_err();
            assert_eq!(e.to_string(), format!("{table:?}: {why}"), "{name:?}");
            let LoadError::Model(models) = &e else {
                panic!("{name:?}: {e:?}");
            };
            assert!(
                matches!(models.downcast_ref(), Some(Error::Separator { path }) if *path == table),
                "{name:?}"
            );
            std::fs::remove_dir(&table).unwrap();
            std::fs::write(&table, format!("{header}\n{row}\n")).unwrap();
            let e = Model::load(&folder).unwrap_err();
            assert_eq!(e.to_string(), format!("{table:?}: {why}"), "{name:?}");
        }
    }

    /// A password's encodings (pdf-crypt's [`Password::encodings`])
    /// take [`pdfium::pdf_doc_char`] for PDFDocEncoding exactly, though
    /// pdf-crypt keeps a copy of its own. With `Ł` after it, 0x95 in
    /// PDFDocEncoding and in neither WinAnsiEncoding nor
    /// MacRomanEncoding, a character a byte decodes to has its UTF-8
    /// and that byte's PDFDocEncoding, no more; the Latin-1 characters
    /// at the three bytes the table leaves undefined have their UTF-8
    /// alone. Their SASLprep forms, where they have one (˘'s is a space
    /// and a breve), are no table's, and left aside.
    #[test]
    fn the_pdfdoc_encoding_matches_this_table() {
        let forms = |typed: &str| -> Vec<(Encoding, Vec<u8>)> {
            (Password(typed).encodings().iter())
                .filter(|e| e.encoding() != Encoding::Saslprep)
                .map(|e| (e.encoding(), e.as_bytes().to_vec()))
                .collect()
        };
        for b in 0..=255 {
            if let Some(c) = pdf_doc_char(b) {
                assert_eq!(pdfium::pdf_doc_char(b), Some(c), "{b:#x}");
            }
            if let Some(c) = pdfium::pdf_doc_char(b) {
                let typed = format!("{c}Ł");
                let want = [
                    (Encoding::Utf8, typed.as_bytes().to_vec()),
                    (Encoding::PdfDoc, vec![b, 0x95]),
                ];
                assert_eq!(forms(&typed), want, "{b:#x}");
            }
        }
        for c in ['\u{7F}', '\u{9F}', '\u{AD}'] {
            let typed = format!("{c}Ł");
            let want = [(Encoding::Utf8, typed.as_bytes().to_vec())];
            assert_eq!(forms(&typed), want, "{c:?}");
        }
    }
}
