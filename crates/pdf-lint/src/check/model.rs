//! The model a check reads: the embedded one, or one loaded from a folder,
//! each with what the walk keeps of its tables. A model's tables,
//! predicates and digest are pdf-arlington's, which this crate's API never
//! names: [`Model`] is what a caller holds of one.

use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::sync::OnceLock;

use super::rows::{Rows, Tables};
use crate::grammar::{Error, File, Grammar, LoadError, NAMED, Table, names_a_table};

/// A model to check files against ([`Options::model`](crate::Options::model)):
/// the embedded one ([`Model::embedded`]), or one read from a folder of
/// its tables ([`Model::load`]). It has every table the checker reads by
/// name ([`NAMED`]). One is held for the process, shared by every file and
/// thread checked against it, with what the checks keep of it: each
/// table's rows by their keys, and its predicates as parsed.
///
/// Its `Debug` is its digest and how many tables it has, and none of their
/// rows.
pub struct Model {
    /// The tables loaded from a folder; none for the embedded ones, read
    /// the first time they're asked for.
    loaded: Option<&'static Grammar>,
    /// Each table's rows by their keys, as the walk looks them up.
    tables: OnceLock<Tables>,
}

/// The embedded model, which reads its tables the first time one is asked
/// for.
static EMBEDDED: Model = Model {
    loaded: None,
    tables: OnceLock::new(),
};

impl Model {
    /// The commit of the Arlington PDF Model the embedded model's tables
    /// were taken at.
    pub const COMMIT: &'static str = pdf_arlington::COMMIT;

    /// The embedded model, which [`Options::default`](crate::Options) checks
    /// against: the Arlington PDF Model at [`Model::COMMIT`], with the
    /// cells that contradict ISO 32000-2 corrected and the rows it lacks
    /// added. Its tables are read the first time a check, or anything else,
    /// asks for one.
    ///
    /// # Panics
    ///
    /// Not here, but where its tables are first read, if they don't read,
    /// naming the file and line, which pdf-arlington's tests rule out.
    #[must_use]
    pub fn embedded() -> &'static Model {
        &EMBEDDED
    }

    /// How many cells of the embedded model are corrected, where upstream's
    /// contradict ISO 32000-2.
    #[must_use]
    pub fn corrections() -> usize {
        crate::grammar::corrections().len()
    }

    /// How many rows the embedded model adds to upstream's.
    #[must_use]
    pub fn additions() -> usize {
        crate::grammar::additions().len()
    }

    /// The model of the tables in `dir`, a `.tsv` file each: a checkout of
    /// upstream's `tsv/latest`, newer than the embedded one, say, as they
    /// are. Each `.tsv` file in it is read whole, under no cap but the
    /// files' sizes, so `dir` is a folder its caller trusts, as `--model`
    /// names its user's own. A file's name is asked whether it can name a
    /// table before the file is read.
    ///
    /// The model is kept for the process, as the embedded one is: every
    /// call that loads one keeps one more, so a caller loads a folder once
    /// and gives each check the model it got.
    ///
    /// # Errors
    ///
    /// A [`LoadError`] where the model doesn't read: `dir`, or a table in
    /// it, that can't be read, a table's name that isn't UTF-8, or no
    /// tables; the tables' own fault ([`LoadError::Model`]), as a table
    /// whose name holds a tab or a line break, said before it's read, the
    /// file and line of a row that doesn't read, or a link to a table `dir`
    /// doesn't have; and a table the checker reads by name that `dir`
    /// lacks ([`LoadError::Lacks`], [`NAMED`]).
    pub fn load(dir: &Path) -> Result<&'static Model, LoadError> {
        let entries = std::fs::read_dir(dir).map_err(|error| LoadError::Read {
            path: dir.to_path_buf(),
            error,
        })?;
        let mut paths = Vec::new();
        for entry in entries {
            let path = entry.map_err(LoadError::Entry)?.path();
            if path.extension().is_some_and(|e| e == "tsv") {
                paths.push(path);
            }
        }
        paths.sort();
        let mut files = Vec::new();
        for path in &paths {
            let name = path.file_stem().and_then(|s| s.to_str());
            let name = name.ok_or_else(|| LoadError::Name { path: path.clone() })?;
            if !names_a_table(name) {
                return Err(LoadError::model(Error::Separator { path: path.clone() }));
            }
            let text = std::fs::read_to_string(path).map_err(|error| LoadError::Read {
                path: path.clone(),
                error,
            })?;
            files.push(File::new(name, path.clone(), text));
        }
        if files.is_empty() {
            return Err(LoadError::Empty {
                dir: dir.to_path_buf(),
            });
        }
        Model::of(Grammar::from_files(files).map_err(LoadError::model)?)
    }

    /// The model of `grammar`'s tables, kept for the process.
    ///
    /// # Errors
    ///
    /// [`LoadError::Lacks`] where it lacks a table the checker reads by
    /// name ([`NAMED`]), the first of them it lacks.
    pub(crate) fn of(grammar: Grammar) -> Result<&'static Model, LoadError> {
        for &table in NAMED {
            if grammar.table(table).is_none() {
                return Err(LoadError::Lacks { table });
            }
        }
        let loaded = Some(&*Box::leak(Box::new(grammar)));
        let tables = OnceLock::new();
        Ok(Box::leak(Box::new(Model { loaded, tables })))
    }

    /// What names the model: the SHA-256 of its tables' files, which the
    /// JSON report and `--version` write. Two models with one digest have
    /// the same tables, byte for byte.
    #[must_use]
    pub fn digest(&self) -> Digest {
        Digest(*self.grammar().digest().as_bytes())
    }

    /// Every extension the model names, in its cells and around its types,
    /// values and links: what a file can be checked under
    /// ([`Options::extensions`](crate::Options::extensions)).
    #[must_use]
    pub fn extensions(&self) -> BTreeSet<String> {
        self.grammar().extensions()
    }

    /// Its tables and predicates, as the walk reads them.
    ///
    /// # Panics
    ///
    /// When the embedded one doesn't read, naming the file and line, which
    /// pdf-arlington's tests rule out.
    pub(crate) fn grammar(&self) -> &'static Grammar {
        self.loaded.unwrap_or_else(Grammar::embedded)
    }

    /// `table`'s rows by their keys: made the first time they're asked for,
    /// and kept with the model. `table` is one of the model's, as every
    /// table a walk against it checks against is.
    pub(super) fn rows(&'static self, table: &'static Table) -> &'static Rows {
        let tables = self.tables.get_or_init(|| Tables::of(self.grammar()));
        tables.rows(self, table)
    }
}

/// Its digest and how many tables it has: none of their rows, nor what's
/// kept of them, a model's worth.
impl fmt::Debug for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Model")
            .field("digest", &self.digest())
            .field("tables", &self.grammar().tables().count())
            .finish_non_exhaustive()
    }
}

/// What names a model ([`Model::digest`]): the SHA-256 of its tables'
/// files, 32 bytes, which `Display` and `Debug` write as 64 lowercase hex
/// digits, as `sha256sum` does. Ordered by its bytes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Digest([u8; 32]);

impl Digest {
    /// Its 32 bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Its 64 lowercase hex digits.
impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// Its 64 lowercase hex digits, as `Display` writes them.
impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// What a model says of itself is what pdf-arlington's says, in all
    /// but the types' names: the embedded model's digest, in its bytes and
    /// as `Display` and `Debug` write it, its extensions, upstream's
    /// commit, and how many cells are corrected and rows added. The
    /// embedded model is one, however often it's asked for, and reads no
    /// table until something asks one of it.
    #[test]
    fn a_model_says_what_pdf_arlingtons_does_in_all_but_name() {
        let model = Model::embedded();
        assert!(std::ptr::eq(model, Model::embedded()));
        let theirs = Grammar::embedded();
        let (digest, lower) = (model.digest(), theirs.digest());
        assert_eq!(digest.as_bytes(), lower.as_bytes());
        assert_eq!(digest.to_string(), lower.to_string());
        assert_eq!(format!("{digest:?}"), format!("{lower:?}"));
        assert_eq!(digest.to_string().len(), 64);
        assert_eq!(model.extensions(), theirs.extensions());
        assert_eq!(Model::COMMIT, pdf_arlington::COMMIT);
        assert_eq!(Model::corrections(), crate::grammar::corrections().len());
        assert_eq!(Model::additions(), crate::grammar::additions().len());
        // Digests order by their bytes, as pdf-arlington's do.
        let (low, high) = (Digest([0; 32]), Digest([0xff; 32]));
        assert!(low < digest && digest < high);
        let set: BTreeSet<Digest> = [high, digest, low, digest].into();
        assert_eq!(set.into_iter().collect::<Vec<_>>(), [low, digest, high]);
        // Its `Debug` is its digest and how many tables it has.
        let tables = theirs.tables().count();
        assert_eq!(
            format!("{model:?}"),
            format!("Model {{ digest: {digest}, tables: {tables}, .. }}")
        );
    }
}
