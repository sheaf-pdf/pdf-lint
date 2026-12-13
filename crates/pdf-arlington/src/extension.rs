//! The extensions a file declares, as the model names them
//! (INTERNAL_GRAMMAR.md, `fn:Extension`): those of the catalog's
//! extensions dictionary (ISO 32000-2, 7.12), and the subsets its XMP
//! metadata says it conforms to, which it's given ([`Claims`]), as reading
//! XML isn't this crate's. The checker holds a file to what's under
//! the extensions it declares, as TestGrammar does to those named with its
//! `--extensions`; it can't tell any other. Those a model names are
//! [`Grammar::extensions`].

use std::collections::BTreeSet;
use std::fmt;

use pdf_objects::access;
use pdf_objects::{Object, Resolve, Value};

use crate::grammar::{Grammar, WrapFn};

/// The model's extensions that ISO publishes, by the number its extensions
/// dictionary entries give as `/ExtensionLevel` under `/ISO_` (ISO 32000-2,
/// 7.12.3): ISO 21812-1 (print product metadata), ISO 19593-1
/// (processing steps), and the technical specifications.
pub const ISO: &[(&str, i64)] = &[
    ("ISO_19593", 19593),
    ("ISO_21812", 21812),
    ("ISO_TS_24064", 24064),
    ("ISO_TS_24654", 24654),
    ("ISO_TS_32001", 32001),
    ("ISO_TS_32003", 32003),
    ("ISO_TS_32004", 32004),
    ("ISO_TS_32007", 32007),
];

/// What a file's XMP metadata claims, of what [`declared`] reads: each value
/// as it's written there but for the white space round it, none if it's not
/// claimed. It's filled in a field at a time, from `Claims::default()`, as
/// more may come. Its `Debug` gives each value's length, not the value,
/// which is the file's metadata and may be decrypted.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Claims<'a> {
    /// PDF/A's part: `pdfaid:part`.
    pub pdfa_part: Option<&'a str>,
    /// PDF/VT's version: `pdfvtid:GTS_PDFVTVersion`.
    pub pdfvt_version: Option<&'a str>,
}

/// Each value's length; not the values, which may be decrypted.
impl fmt::Debug for Claims<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Claims")
            .field("pdfa_part", &self.pdfa_part.map(Len))
            .field("pdfvt_version", &self.pdfvt_version.map(Len))
            .finish()
    }
}

/// A value by its length, in bytes, for a `Debug` that holds none.
struct Len<'a>(&'a str);

impl fmt::Debug for Len<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} bytes", self.0.len())
    }
}

/// The extensions a file declares, as the model names them, from `root`,
/// its trailer's `/Root` as written, and `claims`, what its catalog's
/// metadata stream claims (ISO 32000-2, 14.3.2), each value read through
/// `objects`, its chain of references followed as ISO 32000-2 reads a value
/// (7.3.10), through [`HOPS`](pdf_objects::limits::HOPS) of them at most
/// ([`access::follow_non_null`]): none for one that doesn't read, whatever
/// the reason, as the predicates read one:
///
/// - `ADBE_Extn3`, from an `/ADBE` entry at `/BaseVersion /1.7` and an
///   `/ExtensionLevel` of 3 or more, Adobe's levels each having those
///   before it;
/// - `ETSI_PAdES`, from an `/ESIC` entry, ETSI's (EN 319 142-1);
/// - an ISO extension of [`ISO`], from an `/ISO_` entry with its number;
/// - `ISO_19005_3` (PDF/A-3), from a `pdfaid:part` of 3, and `PDF_VT2`
///   (PDF/VT-2), from a `pdfvtid:GTS_PDFVTVersion` of `PDF/VT-2`.
///
/// An entry may be one developer extensions dictionary or, from PDF 2.0,
/// an array of them. Metadata a reader doesn't have in plain view has
/// no claims, and declares nothing.
#[must_use]
pub fn declared<'o, R: Resolve<'o> + Copy>(
    objects: R,
    root: Option<&'o Object>,
    claims: Claims,
) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let get = |o: &'o Object| -> Option<&'o Object> {
        let reached = access::follow_non_null(objects, o).ok().flatten();
        reached.map(|reached| reached.object)
    };
    let catalog = root.and_then(get).and_then(Object::as_dict);
    let extensions = (catalog.and_then(|c| c.get(b"Extensions")))
        .and_then(get)
        .and_then(Object::as_dict);
    for (prefix, entry) in extensions.iter().flat_map(|e| e.iter()) {
        let entries = match get(entry) {
            Some(o) => match o.value() {
                Value::Array(entries) => entries.iter().filter_map(get).collect(),
                _ => vec![o],
            },
            None => Vec::new(),
        };
        for entry in entries {
            let Some(entry) = entry.as_dict() else {
                continue;
            };
            let level = (entry.get(b"ExtensionLevel"))
                .and_then(get)
                .and_then(Object::as_integer);
            let base = (entry.get(b"BaseVersion"))
                .and_then(get)
                .and_then(Object::as_name);
            match prefix {
                b"ADBE" if base == Some(b"1.7") && level.is_some_and(|l| l >= 3) => {
                    names.insert("ADBE_Extn3".to_string());
                }
                b"ESIC" => {
                    names.insert("ETSI_PAdES".to_string());
                }
                b"ISO_" => {
                    let iso = ISO.iter().find(|&&(_, n)| Some(n) == level);
                    names.extend(iso.map(|(name, _)| name.to_string()));
                }
                _ => {}
            }
        }
    }
    if claims.pdfa_part == Some("3") {
        names.insert("ISO_19005_3".to_string());
    }
    if claims.pdfvt_version == Some("PDF/VT-2") {
        names.insert("PDF_VT2".to_string());
    }
    names
}

impl Grammar {
    /// Every extension the model names, in its cells (`fn:Extension(X`)
    /// and around its types, values and links: what a file can be checked
    /// under.
    #[must_use]
    pub fn extensions(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for table in self.tables() {
            for row in &table.rows {
                let values = row.possible_values.iter().flatten();
                let cells = [&row.since_version, &row.required]
                    .into_iter()
                    .chain(&row.special_case)
                    .chain(&row.indirect_reference)
                    .chain(values.clone().map(|value| &value.item));
                for cell in cells {
                    names.extend(called(cell));
                }
                let wraps = (row.r#type.iter().flat_map(|t| &t.wraps))
                    .chain(row.link.iter().flatten().flat_map(|l| &l.wraps))
                    .chain(values.flat_map(|v| &v.wraps));
                for wrap in wraps.filter(|w| w.func == WrapFn::Extension) {
                    names.insert(wrap.arg.clone());
                }
            }
        }
        names
    }
}

/// The extensions `text` calls `fn:Extension` of.
fn called(text: &str) -> impl Iterator<Item = String> + '_ {
    text.match_indices("fn:Extension(").map(move |(i, call)| {
        (text[i + call.len()..].chars())
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_objects::limits::HOPS;
    use pdf_objects::{Dict, ObjectId, dict};

    use super::*;

    /// A file's objects, its trailer's `/Root` and what its metadata claims.
    struct File<'a> {
        objects: BTreeMap<ObjectId, Object>,
        root: Object,
        claims: Claims<'a>,
    }

    /// A file whose catalog, object 1, has `extensions`, and metadata that
    /// claims `claims`.
    fn declaring(extensions: Option<Dict>, claims: Claims) -> File {
        let mut catalog = dict! { "Type" => Object::name("Catalog") };
        if let Some(extensions) = extensions {
            catalog.set("Extensions", extensions);
        }
        File {
            objects: BTreeMap::from([(ObjectId::new(1, 0), catalog.into())]),
            root: Object::reference(1),
            claims,
        }
    }

    fn names(file: &File) -> Vec<String> {
        (declared(&file.objects, Some(&file.root), file.claims).into_iter()).collect()
    }

    fn developer(base: &str, level: i64) -> Object {
        dict! { "BaseVersion" => Object::name(base), "ExtensionLevel" => level }.into()
    }

    #[test]
    fn a_file_declares_the_extensions_its_catalog_and_metadata_name() {
        assert_eq!(
            names(&declaring(None, Claims::default())),
            Vec::<String>::new()
        );
        // Adobe's level 3 and later, at 1.7; ETSI's; ISO's by number, in an
        // array, the PDF 2.0 way.
        let extensions = dict! {
            "ADBE" => developer("1.7", 8),
            "ESIC" => developer("1.7", 1),
            "ISO_" => vec![developer("2.0", 32001), developer("2.0", 32003)],
            "XYZ" => developer("1.7", 3),
        };
        assert_eq!(
            names(&declaring(Some(extensions), Claims::default())),
            ["ADBE_Extn3", "ETSI_PAdES", "ISO_TS_32001", "ISO_TS_32003"]
        );
        // Adobe's earlier levels, or another base version, aren't level 3.
        for adbe in [developer("1.7", 1), developer("1.6", 3)] {
            let extensions = dict! { "ADBE" => adbe };
            assert_eq!(
                names(&declaring(Some(extensions), Claims::default())),
                Vec::<String>::new()
            );
        }
        // PDF/A-3 and PDF/VT-2, as XMP metadata claims them.
        let claims = |pdfa_part, pdfvt_version| Claims {
            pdfa_part,
            pdfvt_version,
        };
        assert_eq!(
            names(&declaring(None, claims(Some("3"), None))),
            ["ISO_19005_3"]
        );
        assert_eq!(
            names(&declaring(None, claims(Some("3"), Some("PDF/VT-2")))),
            ["ISO_19005_3", "PDF_VT2"]
        );
        // Any other part or version isn't them, nor one that begins as them.
        let others = [
            claims(Some("2"), None),
            claims(Some("3b"), None),
            claims(None, Some("PDF/VT-1")),
            claims(None, Some("PDF/VT-2s")),
        ];
        for claims in others {
            assert_eq!(names(&declaring(None, claims)), Vec::<String>::new());
        }
    }

    /// Each value is read through its chain of references, as many as
    /// [`HOPS`](pdf_objects::limits::HOPS) of them, as ISO 32000-2 reads a value: the catalog, its
    /// `/Extensions`, an entry, an array's element and a developer
    /// extensions dictionary's values. A chain of one more is past the
    /// cap, and declares nothing.
    #[test]
    fn what_s_declared_is_read_through_a_chain_of_hops_references() {
        // Objects from `from` on, each a reference to the next, `n` of
        // them, the last to `to`: a reference to `from` is a chain of `n`.
        let chain = |objects: &mut BTreeMap<ObjectId, Object>, from: u32, n: usize, to: Object| {
            let last = from + u32::try_from(n).unwrap() - 1;
            for at in from..last {
                objects.insert(ObjectId::new(at, 0), Object::reference(at + 1));
            }
            objects.insert(ObjectId::new(last, 0), to);
        };
        let extensions = |adbe: Object| {
            let extensions = dict! { "ADBE" => adbe, "ISO_" => vec![Object::reference(500)] };
            Some(extensions)
        };
        for (n, said) in [(HOPS, &["ADBE_Extn3", "ISO_TS_32001"][..]), (HOPS + 1, &[])] {
            // Every value a chain of `n` references: the catalog's, then
            // /Extensions', /ADBE's, the /ISO_ element's, and the
            // developer dictionary's two.
            let mut file = declaring(extensions(Object::reference(300)), Claims::default());
            let mut catalog = file.objects.remove(&ObjectId::new(1, 0)).unwrap();
            let held = catalog.as_dict_mut().unwrap();
            let written = held.get(b"Extensions").unwrap().clone();
            held.set("Extensions", Object::reference(200));
            chain(&mut file.objects, 100, n, catalog);
            chain(&mut file.objects, 200, n, written);
            let adbe = dict! {
                "BaseVersion" => Object::reference(400),
                "ExtensionLevel" => Object::reference(450),
            };
            chain(&mut file.objects, 300, n, adbe.into());
            chain(&mut file.objects, 400, n, Object::name("1.7"));
            chain(&mut file.objects, 450, n, 8.into());
            chain(&mut file.objects, 500, n, developer("2.0", 32001));
            file.root = Object::reference(100);
            assert_eq!(names(&file), said, "{n} references");
        }
        // A loop of references names no object, and declares nothing.
        let mut file = declaring(None, Claims::default());
        chain(&mut file.objects, 100, 2, Object::reference(100));
        file.root = Object::reference(100);
        assert_eq!(names(&file), Vec::<String>::new());
    }

    #[test]
    fn every_extension_the_model_names_is_found_and_isos_by_number() {
        // Every `fn:Extension(X` in the embedded model's files, as written.
        let written: BTreeSet<String> = (crate::grammar::model::TABLES.iter())
            .flat_map(|&(_, text)| called(text))
            .collect();
        assert_eq!(Grammar::embedded().extensions(), written);
        // ISO's, but PDF/A-3's, declared in XMP metadata, by number.
        let iso: BTreeSet<String> = (written.into_iter())
            .filter(|n| n.starts_with("ISO_") && n != "ISO_19005_3")
            .collect();
        let known: BTreeSet<String> = ISO.iter().map(|(name, _)| name.to_string()).collect();
        assert_eq!(iso, known);
    }

    /// A `Debug` of what the metadata claims is bounded: a value of 2,000
    /// bytes, as a file may give, is never whole in it; and it gives each
    /// value by its length, as it may be decrypted.
    #[test]
    fn a_claims_debug_is_bounded() {
        let short = Claims {
            pdfa_part: Some("Zebrafish"),
            ..Claims::default()
        };
        assert_eq!(
            format!("{short:?}"),
            "Claims { pdfa_part: Some(9 bytes), pdfvt_version: None }"
        );
        assert!(!format!("{short:#?}").contains("Zebrafish"));
        let long = format!("{}STRING_END", "s".repeat(1990));
        let claims = Claims {
            pdfa_part: Some(&long),
            pdfvt_version: Some(&long),
        };
        for shown in [format!("{claims:?}"), format!("{claims:#?}")] {
            assert!(shown.len() < 2048, "{} bytes: {shown}", shown.len());
            assert!(!shown.contains("STRING_END"), "{shown}");
            assert!(shown.contains("pdfvt_version"), "{shown}");
        }
    }
}
