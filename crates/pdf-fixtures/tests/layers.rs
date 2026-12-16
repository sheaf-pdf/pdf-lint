//! The workspace's layering, as `cargo metadata` gives it, held to the table
//! in AGENTS.md ("Layering"): what each crate depends on of the family's
//! crates, its class, the rules said under the table, and `just zero-io`'s
//! list of crates.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// The crates of the family that aren't the workspace's: taken from
/// crates.io.
const OUTSIDE: &[&str] = &["ccitt"];

/// What any crate's tests may take beside its dependencies, which the
/// table's last column leaves out.
const ANY_TESTS: &[&str] = &["pdf-fixtures", "pdf-structure"];

/// A crate's dependencies on the family's crates, each by name: whether it's
/// optional.
type Edges = BTreeMap<String, bool>;

/// A crate as AGENTS.md's table has it, or as `cargo metadata` does.
#[derive(Debug, Default, PartialEq)]
struct Crate {
    /// zero-io, io or internal.
    class: String,
    /// Its dependencies.
    normal: Edges,
    /// What its tests take beyond its dependencies and [`ANY_TESTS`].
    dev: BTreeSet<String>,
}

/// The workspace's root.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// AGENTS.md's table, by crate: the rows between its markers, as
/// `| `name` | class | `a`, `b?` | `c` |`.
fn table() -> BTreeMap<String, Crate> {
    let agents = std::fs::read_to_string(root().join("AGENTS.md")).unwrap();
    // As checked out, whatever its line endings.
    let agents = agents.replace("\r\n", "\n");
    let (_, after) = agents.split_once("<!-- layers -->\n").unwrap();
    let (rows, _) = after.split_once("<!-- /layers -->").unwrap();
    let names = |cell: &str| -> Vec<String> {
        (cell.split(','))
            .map(|name| name.trim().trim_matches('`').to_string())
            .filter(|name| !name.is_empty())
            .collect()
    };
    let mut table = BTreeMap::new();
    for row in rows.lines().filter(|line| line.starts_with("| `")) {
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        let [_, name, class, normal, dev, _] = cells[..] else {
            panic!("a row of other than four cells: {row}");
        };
        let normal = (names(normal).into_iter())
            .map(|name| match name.strip_suffix('?') {
                Some(name) => (name.to_string(), true),
                None => (name, false),
            })
            .collect();
        let dev = names(dev).into_iter().collect();
        let name = name.trim_matches('`').to_string();
        let row = Crate {
            class: class.to_string(),
            normal,
            dev,
        };
        assert!(
            table.insert(name.clone(), row).is_none(),
            "two rows: {name}"
        );
    }
    table
}

/// `cargo metadata` of the workspace's crates alone, from the cargo that
/// runs the tests.
fn metadata() -> Value {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| env!("CARGO").into());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .args(["--offline", "--locked", "--manifest-path"])
        .arg(root().join("Cargo.toml"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

/// The workspace's crates as `cargo metadata` has them, by name, each with
/// its package as it gives it.
fn packages(metadata: &Value) -> BTreeMap<String, &Value> {
    (metadata["packages"].as_array().unwrap().iter())
        .map(|package| (package["name"].as_str().unwrap().to_string(), package))
        .collect()
}

/// The family's crates: the workspace's and [`OUTSIDE`].
fn family(packages: &BTreeMap<String, &Value>) -> BTreeSet<String> {
    let outside = OUTSIDE.iter().map(|name| name.to_string());
    packages.keys().cloned().chain(outside).collect()
}

/// `package`'s dependencies of `kind` (`None` for normal ones) on the
/// family's crates, by name: whether each is optional, a dependency named
/// twice optional only where both are.
fn edges(package: &Value, kind: Option<&str>, family: &BTreeSet<String>) -> Edges {
    let mut edges = Edges::new();
    for dependency in package["dependencies"].as_array().unwrap() {
        let name = dependency["name"].as_str().unwrap();
        if dependency["kind"].as_str() != kind || !family.contains(name) {
            continue;
        }
        let optional = dependency["optional"].as_bool().unwrap();
        *edges.entry(name.to_string()).or_insert(optional) &= optional;
    }
    edges
}

/// Each crate as `cargo metadata` says it is, its class taken from the
/// table, which nothing else says.
fn crates(
    packages: &BTreeMap<String, &Value>,
    table: &BTreeMap<String, Crate>,
) -> BTreeMap<String, Crate> {
    let family = family(packages);
    let mut crates = BTreeMap::new();
    for (name, package) in packages {
        let normal = edges(package, None, &family);
        let dev = (edges(package, Some("dev"), &family).into_keys())
            .filter(|dev| !normal.contains_key(dev) && !ANY_TESTS.contains(&dev.as_str()))
            .collect();
        let class = table
            .get(name)
            .map(|row| row.class.clone())
            .unwrap_or_default();
        crates.insert(name.clone(), Crate { class, normal, dev });
    }
    crates
}

/// Each crate's row is what `cargo metadata` says of it: its dependencies
/// on the family's crates, optional ones marked, and what its tests take
/// beyond them; every crate has a row, and every row is a crate.
#[test]
fn each_crates_dependencies_are_its_row() {
    let table = table();
    let metadata = metadata();
    let packages = packages(&metadata);
    let names: BTreeSet<&String> = packages.keys().collect();
    let rows: BTreeSet<&String> = table.keys().collect();
    assert_eq!(names, rows, "the crates, and the table's rows");
    for (name, found) in crates(&packages, &table) {
        assert_eq!(
            found, table[&name],
            "{name}: as cargo metadata has it, and its row"
        );
    }
}

/// No crate takes one of the family's at build time, which the table
/// doesn't say.
#[test]
fn no_build_script_takes_a_crate_of_the_family() {
    let metadata = metadata();
    let packages = packages(&metadata);
    let family = family(&packages);
    for (name, package) in &packages {
        let build = edges(package, Some("build"), &family);
        assert!(build.is_empty(), "{name} builds with {build:?}");
    }
}

/// Each crate is zero-io, io or internal; an internal one is never
/// published, and only it; and no published crate depends on an internal
/// one.
#[test]
fn each_crate_has_a_class() {
    let table = table();
    let metadata = metadata();
    let packages = packages(&metadata);
    for (name, row) in &table {
        assert!(
            ["zero-io", "io", "internal"].contains(&row.class.as_str()),
            "{name}: {}",
            row.class
        );
        let published = packages[name]["publish"] != Value::Array(Vec::new());
        assert_eq!(published, row.class != "internal", "{name}: published");
        if row.class == "internal" {
            continue;
        }
        for dependency in row.normal.keys() {
            let class = table.get(dependency).map(|row| row.class.as_str());
            assert_ne!(class, Some("internal"), "{name} takes {dependency}");
        }
    }
}

/// A crate that reads no file takes none that does, nor an internal one:
/// but pdf-linearize, whose optional `family` feature, and no other of its
/// features, takes pdf-structure.
#[test]
fn a_zero_io_crate_takes_no_crate_that_reads_files() {
    let table = table();
    let metadata = metadata();
    let packages = packages(&metadata);
    for (name, row) in table.iter().filter(|(_, row)| row.class == "zero-io") {
        for (dependency, optional) in &row.normal {
            let class = table.get(dependency).map(|row| row.class.as_str());
            if !matches!(class, Some("io" | "internal")) {
                continue;
            }
            assert_eq!(
                (name.as_str(), dependency.as_str(), optional),
                ("pdf-linearize", "pdf-structure", &true),
                "{name} takes {dependency}"
            );
        }
    }
    let features = packages["pdf-linearize"]["features"].as_object().unwrap();
    let taking: Vec<&String> = (features.iter())
        .filter(|(_, takes)| {
            let takes = takes.as_array().unwrap();
            takes.iter().any(|take| take == "dep:pdf-structure")
        })
        .map(|(feature, _)| feature)
        .collect();
    assert_eq!(
        taking,
        ["family"],
        "pdf-linearize's features that take pdf-structure"
    );
}

/// pdf-tokenizer and pdf-crypt take no crate of the family, as a
/// dependency of any kind; and pdf-objects takes pdf-filters only through a
/// feature, without the filters' default features, so that the objects
/// build without a filter's backend.
#[test]
fn the_lowest_crates_take_what_their_rules_say() {
    let metadata = metadata();
    let packages = packages(&metadata);
    let family = family(&packages);
    for name in ["pdf-tokenizer", "pdf-crypt"] {
        for kind in [None, Some("dev"), Some("build")] {
            let taken = edges(packages[name], kind, &family);
            assert!(taken.is_empty(), "{name} takes {taken:?} ({kind:?})");
        }
    }
    let filters: Vec<&Value> = (packages["pdf-objects"]["dependencies"].as_array().unwrap())
        .iter()
        .filter(|dependency| dependency["name"] == "pdf-filters" && dependency["kind"].is_null())
        .collect();
    let [filters] = filters[..] else {
        panic!("pdf-objects takes pdf-filters {} times", filters.len());
    };
    assert_eq!(
        filters["optional"], true,
        "pdf-objects takes pdf-filters optionally"
    );
    assert_eq!(
        filters["uses_default_features"], false,
        "pdf-objects takes pdf-filters without its default features"
    );
}

/// `just zero-io`'s crates, the justfile's `zero_io`, are the table's
/// zero-io class.
#[test]
fn the_zero_io_recipes_crates_are_the_zero_io_class() {
    let table = table();
    let justfile = std::fs::read_to_string(root().join("justfile")).unwrap();
    let line = (justfile.lines())
        .find_map(|line| line.strip_prefix("zero_io := \""))
        .unwrap();
    let listed: Vec<&str> = line.strip_suffix('"').unwrap().split_whitespace().collect();
    let class: BTreeSet<&str> = (table.iter())
        .filter(|(_, row)| row.class == "zero-io")
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(listed.iter().copied().collect::<BTreeSet<_>>(), class);
    assert_eq!(
        listed.len(),
        class.len(),
        "a crate listed twice: {listed:?}"
    );
}

/// `just package`'s crates, the justfile's `package_alone` and
/// `package_together`, partition every published crate of the workspace
/// with no duplicates and no internal crate.
#[test]
fn the_package_recipes_crates_are_every_published_crate() {
    let metadata = metadata();
    let packages = packages(&metadata);
    let justfile = std::fs::read_to_string(root().join("justfile")).unwrap();
    let list = |var: &str| -> Vec<String> {
        let prefix = format!("{var} := \"");
        let line = (justfile.lines())
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap_or_else(|| panic!("justfile lacks `{var}`"));
        line.strip_suffix('"')
            .unwrap()
            .split_whitespace()
            .map(str::to_string)
            .collect()
    };
    let alone = list("package_alone");
    let together = list("package_together");
    let all: Vec<&str> = (alone.iter().chain(&together))
        .map(String::as_str)
        .collect();
    let unique: BTreeSet<&str> = all.iter().copied().collect();
    assert_eq!(
        all.len(),
        unique.len(),
        "a crate listed twice across package_alone and package_together: {all:?}"
    );
    let published: BTreeSet<&str> = (packages.iter())
        .filter(|(_, package)| package["publish"] != Value::Array(Vec::new()))
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        unique, published,
        "just package's crates and cargo metadata's published crates"
    );
}

/// Every crate of the workspace takes the workspace's lints
/// (`[lints] workspace = true`) and keeps no table of lints of its own, which
/// would stand in their place: its manifest is read, as `cargo metadata`
/// doesn't say which lints a crate takes.
#[test]
fn each_crate_takes_the_workspaces_lints() {
    let metadata = metadata();
    for (name, package) in packages(&metadata) {
        let manifest = package["manifest_path"].as_str().unwrap();
        let manifest = std::fs::read_to_string(manifest).unwrap();
        let lines: Vec<&str> = manifest.lines().map(str::trim).collect();
        let lints = lines.iter().position(|line| *line == "[lints]");
        let taken = lints.is_some_and(|at| {
            let table = lines[at + 1..].iter().take_while(|l| !l.starts_with('['));
            table
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .eq(["workspace = true"].iter())
        });
        assert!(taken, "{name}: no `[lints] workspace = true` alone");
        let own = lines.iter().find(|line| line.starts_with("[lints."));
        assert_eq!(own, None, "{name}: a table of lints of its own");
    }
}
