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

/// Resolved workspace feature sets: active workspace crates and each
/// crate's enabled non-`"default"` feature names.
fn resolve_workspace_features(
    packages: &BTreeMap<String, &Value>,
    roots: &[&str],
    no_default: bool,
    all_features: bool,
    features: &[&str],
    include_dev: bool,
) -> (BTreeSet<String>, BTreeMap<String, BTreeSet<String>>) {
    let mut enabled: BTreeMap<String, BTreeSet<String>> = packages
        .keys()
        .map(|name| (name.clone(), BTreeSet::new()))
        .collect();
    let mut queue: Vec<(String, String)> = Vec::new();
    let mut active: BTreeSet<String> = BTreeSet::new();
    let mut crate_queue: Vec<String> = Vec::new();

    for &root in roots {
        let pkg = packages[root];
        let feats = pkg["features"].as_object().unwrap();
        crate_queue.push(root.to_string());
        if all_features {
            for feat in feats.keys() {
                queue.push((root.to_string(), feat.clone()));
            }
        } else {
            if !no_default && feats.contains_key("default") {
                queue.push((root.to_string(), "default".to_string()));
            }
            for &feat in features {
                queue.push((root.to_string(), feat.to_string()));
            }
        }
    }

    let activate_dep = |dep: &Value,
                        packages: &BTreeMap<String, &Value>,
                        crate_queue: &mut Vec<String>,
                        queue: &mut Vec<(String, String)>| {
        let dn = dep["name"].as_str().unwrap();
        if !packages.contains_key(dn) {
            return;
        }
        crate_queue.push(dn.to_string());
        if dep["uses_default_features"].as_bool().unwrap()
            && packages[dn]["features"]
                .as_object()
                .unwrap()
                .contains_key("default")
        {
            queue.push((dn.to_string(), "default".to_string()));
        }
        for df in dep["features"].as_array().unwrap() {
            queue.push((dn.to_string(), df.as_str().unwrap().to_string()));
        }
    };

    let mut changed = true;
    while changed {
        changed = false;
        while let Some(c) = crate_queue.pop() {
            if !active.insert(c.clone()) {
                continue;
            }
            changed = true;
            let is_root = roots.contains(&c.as_str());
            for dep in packages[&c]["dependencies"].as_array().unwrap() {
                let kind = dep["kind"].as_str();
                if kind == Some("build") {
                    continue;
                }
                if kind == Some("dev") && !(include_dev && is_root) {
                    continue;
                }
                if dep["optional"].as_bool().unwrap() {
                    continue;
                }
                activate_dep(dep, packages, &mut crate_queue, &mut queue);
            }
        }
        while let Some((c, f)) = queue.pop() {
            if !enabled.get_mut(&c).unwrap().insert(f.clone()) {
                continue;
            }
            changed = true;
            if !active.contains(&c) {
                crate_queue.push(c.clone());
            }
            let Some(rhs_list) = packages[&c]["features"]
                .as_object()
                .unwrap()
                .get(&f)
                .and_then(Value::as_array)
            else {
                continue;
            };
            let deps = packages[&c]["dependencies"].as_array().unwrap();
            for rhs in rhs_list.iter().filter_map(Value::as_str) {
                if let Some(dep_name) = rhs.strip_prefix("dep:") {
                    for dep in deps {
                        let key = dep["rename"]
                            .as_str()
                            .unwrap_or_else(|| dep["name"].as_str().unwrap());
                        if key == dep_name {
                            activate_dep(dep, packages, &mut crate_queue, &mut queue);
                        }
                    }
                } else if let Some((lhs, rfeat)) = rhs.split_once('/') {
                    let (dep_key, weak) = match lhs.strip_suffix('?') {
                        Some(k) => (k, true),
                        None => (lhs, false),
                    };
                    for dep in deps {
                        let key = dep["rename"]
                            .as_str()
                            .unwrap_or_else(|| dep["name"].as_str().unwrap());
                        if key != dep_key {
                            continue;
                        }
                        let dn = dep["name"].as_str().unwrap();
                        if !packages.contains_key(dn) {
                            continue;
                        }
                        if !weak {
                            activate_dep(dep, packages, &mut crate_queue, &mut queue);
                            queue.push((dn.to_string(), rfeat.to_string()));
                        } else if active.contains(dn) {
                            queue.push((dn.to_string(), rfeat.to_string()));
                        }
                    }
                } else if packages[&c]["features"]
                    .as_object()
                    .unwrap()
                    .contains_key(rhs)
                {
                    queue.push((c.clone(), rhs.to_string()));
                }
            }
        }
        // Re-check weak dependency feature edges after newly activated crates.
        for c in active.iter().cloned().collect::<Vec<_>>() {
            let deps = packages[&c]["dependencies"].as_array().unwrap();
            let feats = packages[&c]["features"].as_object().unwrap();
            for f in enabled[&c].iter().cloned().collect::<Vec<_>>() {
                let Some(rhs_list) = feats.get(&f).and_then(Value::as_array) else {
                    continue;
                };
                for rhs in rhs_list.iter().filter_map(Value::as_str) {
                    let Some((dep_key, rfeat)) = rhs.split_once("?/") else {
                        continue;
                    };
                    for dep in deps {
                        let key = dep["rename"]
                            .as_str()
                            .unwrap_or_else(|| dep["name"].as_str().unwrap());
                        let dn = dep["name"].as_str().unwrap();
                        if key == dep_key
                            && packages.contains_key(dn)
                            && active.contains(dn)
                            && !enabled[dn].contains(rfeat)
                        {
                            queue.push((dn.to_string(), rfeat.to_string()));
                            changed = true;
                        }
                    }
                }
            }
        }
    }

    for set in enabled.values_mut() {
        set.remove("default");
    }
    (active, enabled)
}

/// `ci/feature-matrix.tsv` is valid against `cargo metadata`: every crate
/// and feature exists, no effective `(crate, feature_set, mode)` row is
/// duplicated, every batched `msrv` row shares one `rust-version`, every
/// multi-crate batch has identical transitive workspace feature closures
/// batched vs. alone (both with and without dev-dependencies), and every
/// published crate (plus `pdf-linearize-lopdf`) is covered by `msrv`.
#[test]
fn the_feature_matrix_is_valid_and_each_batch_is_feature_disjoint() {
    let metadata = metadata();
    let packages = packages(&metadata);
    let raw = std::fs::read_to_string(root().join("ci/feature-matrix.tsv")).unwrap();
    let mut lines = raw
        .replace("\r\n", "\n")
        .lines()
        .enumerate()
        .map(|(idx, line)| (idx + 1, line.to_string()))
        .filter(|(_, line)| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.starts_with('#')
        })
        .collect::<Vec<_>>();
    assert!(!lines.is_empty(), "ci/feature-matrix.tsv is empty");
    let (_, header) = lines.remove(0);
    assert_eq!(header, "crates\tfeatures\tmodes");

    const VALID_MODES: &[&str] = &[
        "clippy",
        "clippy-all",
        "clippy-lib",
        "test",
        "test-tracing",
        "doctest",
        "doc",
        "msrv",
    ];
    let mut seen: BTreeSet<(String, BTreeSet<String>, String)> = BTreeSet::new();
    let mut msrv_crates: BTreeSet<String> = BTreeSet::new();

    for (line_no, line) in lines {
        let cols: Vec<&str> = line.split('\t').collect();
        let [crates_col, features_col, modes_col] = cols[..] else {
            panic!("ci/feature-matrix.tsv:{line_no}: expected 3 tab-separated columns: {line:?}");
        };
        let crates: Vec<&str> = crates_col.split(',').collect();
        let unique_crates: BTreeSet<&str> = crates.iter().copied().collect();
        assert_eq!(
            crates.len(),
            unique_crates.len(),
            "ci/feature-matrix.tsv:{line_no}: duplicate crate in row: {crates:?}"
        );
        for &c in &crates {
            assert!(
                packages.contains_key(c),
                "ci/feature-matrix.tsv:{line_no}: unknown workspace crate `{c}`"
            );
        }

        let mut no_default = false;
        let mut all_features = false;
        let mut features: Vec<&str> = Vec::new();
        if features_col != "-" {
            let tokens: Vec<&str> = features_col.split_whitespace().collect();
            let mut i = 0;
            while i < tokens.len() {
                match tokens[i] {
                    "--no-default-features" => {
                        assert!(
                            !no_default,
                            "line {line_no}: repeated --no-default-features"
                        );
                        no_default = true;
                        i += 1;
                    }
                    "--all-features" => {
                        assert!(!all_features, "line {line_no}: repeated --all-features");
                        all_features = true;
                        i += 1;
                    }
                    "--features" => {
                        let list = tokens
                            .get(i + 1)
                            .unwrap_or_else(|| panic!("line {line_no}: --features lacks argument"));
                        features.extend(list.split(','));
                        i += 2;
                    }
                    other => panic!("ci/feature-matrix.tsv:{line_no}: unknown flag `{other}`"),
                }
            }
        }
        assert!(
            !(all_features && (no_default || !features.is_empty())),
            "ci/feature-matrix.tsv:{line_no}: --all-features cannot combine with other flags"
        );
        for &c in &crates {
            let defined = packages[c]["features"].as_object().unwrap();
            for &f in &features {
                assert!(
                    defined.contains_key(f),
                    "ci/feature-matrix.tsv:{line_no}: `{c}` has no feature `{f}`"
                );
            }
        }

        let modes: Vec<&str> = modes_col.split(',').collect();
        let unique_modes: BTreeSet<&str> = modes.iter().copied().collect();
        assert_eq!(
            modes.len(),
            unique_modes.len(),
            "ci/feature-matrix.tsv:{line_no}: duplicate mode: {modes:?}"
        );
        let mut clippy_modes = 0;
        let mut test_modes = 0;
        for &m in &modes {
            assert!(
                VALID_MODES.contains(&m),
                "ci/feature-matrix.tsv:{line_no}: unknown mode `{m}`"
            );
            if m.starts_with("clippy") {
                clippy_modes += 1;
            }
            if m == "test" || m == "test-tracing" {
                test_modes += 1;
            }
        }
        assert!(
            clippy_modes <= 1,
            "ci/feature-matrix.tsv:{line_no}: multiple clippy modes in one row"
        );
        assert!(
            test_modes <= 1,
            "ci/feature-matrix.tsv:{line_no}: multiple test modes in one row"
        );

        let has_msrv = modes.contains(&"msrv");
        if has_msrv {
            let versions: BTreeSet<Option<&str>> = crates
                .iter()
                .map(|c| packages[*c]["rust_version"].as_str())
                .collect();
            assert_eq!(
                versions.len(),
                1,
                "ci/feature-matrix.tsv:{line_no}: batched msrv crates disagree on rust-version: {versions:?}"
            );
            for &c in &crates {
                msrv_crates.insert(c.to_string());
            }
        }

        // Reject duplicate (crate, effective_feature_set, mode_family).
        for &c in &crates {
            let (_, alone_en) = resolve_workspace_features(
                &packages,
                &[c],
                no_default,
                all_features,
                &features,
                false,
            );
            let eff = alone_en[c].clone();
            for &m in &modes {
                let family = if m.starts_with("clippy") {
                    "clippy"
                } else if m == "test-tracing" {
                    "test"
                } else {
                    m
                };
                assert!(
                    seen.insert((c.to_string(), eff.clone(), family.to_string())),
                    "ci/feature-matrix.tsv:{line_no}: duplicate ({c}, {eff:?}, {family})"
                );
            }
        }

        // Verify every multi-crate batch is strictly transitive-feature-disjoint.
        if crates.len() > 1 {
            for include_dev in [false, true] {
                let (_, tog_en) = resolve_workspace_features(
                    &packages,
                    &crates,
                    no_default,
                    all_features,
                    &features,
                    include_dev,
                );
                for &c in &crates {
                    let (alone_act, alone_en) = resolve_workspace_features(
                        &packages,
                        &[c],
                        no_default,
                        all_features,
                        &features,
                        include_dev,
                    );
                    for dep in alone_act {
                        assert_eq!(
                            tog_en[&dep], alone_en[&dep],
                            "ci/feature-matrix.tsv:{line_no}: batching {crates:?} ({features_col}, include_dev={include_dev}) changes `{dep}` features for `{c}`"
                        );
                    }
                }
            }
        }
    }

    let expected_msrv: BTreeSet<String> = packages
        .iter()
        .filter(|(name, pkg)| {
            pkg["publish"] != Value::Array(Vec::new()) || name.as_str() == "pdf-linearize-lopdf"
        })
        .map(|(name, _)| name.clone())
        .collect();
    assert_eq!(
        msrv_crates, expected_msrv,
        "msrv rows in ci/feature-matrix.tsv must cover every published crate plus pdf-linearize-lopdf"
    );
}

/// `ci/fuzz-targets.tsv` is held to `fuzz/Cargo.toml`, `fuzz/fuzz_targets/*.rs`,
/// and workspace `cargo metadata`: every `[[bin]]` matches one row, every
/// workspace dep in `fuzz/Cargo.toml` is optional behind `target-<name>`,
/// `default` enables all targets, extra features (`simd`, `predefined-cmaps`)
/// use weak `?/` edges, every crate referenced by a target source matches its
/// row, every dict and seed test exists, and no PR bucket exceeds 5 targets.
#[test]
fn the_fuzz_targets_table_matches_fuzz_manifest_and_sources() {
    let ws_meta = metadata();
    let ws_packages = packages(&ws_meta);

    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| env!("CARGO").into());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .args(["--offline", "--locked", "--manifest-path"])
        .arg(root().join("fuzz/Cargo.toml"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let fuzz_meta: Value = serde_json::from_slice(&out.stdout).unwrap();
    let fuzz_pkg = &fuzz_meta["packages"].as_array().unwrap()[0];
    let fuzz_features = fuzz_pkg["features"].as_object().unwrap();

    // Every workspace dependency in fuzz/Cargo.toml must be optional.
    for dep in fuzz_pkg["dependencies"].as_array().unwrap() {
        let name = dep["name"].as_str().unwrap();
        if ws_packages.contains_key(name) {
            assert!(
                dep["optional"].as_bool().unwrap(),
                "fuzz/Cargo.toml: workspace dependency `{name}` must be optional = true"
            );
        }
    }

    // Map [[bin]] name -> required-features.
    let mut fuzz_bins: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for target in fuzz_pkg["targets"].as_array().unwrap() {
        let kinds = target["kind"].as_array().unwrap();
        if !kinds.iter().any(|k| k.as_str() == Some("bin")) {
            continue;
        }
        let name = target["name"].as_str().unwrap().to_string();
        let req = target["required-features"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|v| v.as_str().unwrap().to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        assert!(
            fuzz_bins.insert(name.clone(), req).is_none(),
            "fuzz/Cargo.toml: duplicate [[bin]] `{name}`"
        );
    }

    // Map Rust identifier (`pdf_objects`) -> workspace package name (`pdf-objects`).
    let rust_ident_to_crate: BTreeMap<String, String> = ws_packages
        .keys()
        .map(|k| (k.replace('-', "_"), k.clone()))
        .collect();

    let raw = std::fs::read_to_string(root().join("ci/fuzz-targets.tsv")).unwrap();
    let mut lines = raw
        .replace("\r\n", "\n")
        .lines()
        .enumerate()
        .map(|(idx, line)| (idx + 1, line.to_string()))
        .filter(|(_, line)| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.starts_with('#')
        })
        .collect::<Vec<_>>();
    assert!(!lines.is_empty(), "ci/fuzz-targets.tsv is empty");
    let (_, header) = lines.remove(0);
    assert_eq!(
        header,
        "target\tgroup\tcrates\tfeatures\tdict\textra_args\tseed_crate\tseed_features\tseed_test\tseed_env\tseed_dir"
    );

    const VALID_GROUPS: &[&str] = &["low", "cff", "mid", "fonts", "upper", "lint"];
    const MAX_BUCKET_TARGETS: usize = 5;

    let mut table_targets: BTreeSet<String> = BTreeSet::new();
    let mut group_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut feature_counts: BTreeMap<String, usize> = BTreeMap::new();

    for (line_no, line) in lines {
        let cols: Vec<&str> = line.split('\t').collect();
        let [
            target,
            group,
            crates_col,
            features_col,
            dict,
            _extra_args,
            seed_crate,
            seed_features,
            seed_test,
            seed_env,
            seed_dir,
        ] = cols[..]
        else {
            panic!("ci/fuzz-targets.tsv:{line_no}: expected 11 tab-separated columns: {line:?}");
        };

        assert!(
            table_targets.insert(target.to_string()),
            "ci/fuzz-targets.tsv:{line_no}: duplicate target `{target}`"
        );
        assert!(
            VALID_GROUPS.contains(&group),
            "ci/fuzz-targets.tsv:{line_no}: unknown group `{group}`"
        );
        *group_counts.entry(group.to_string()).or_default() += 1;

        let target_feat = format!("target-{target}");
        let req = fuzz_bins.get(target).unwrap_or_else(|| {
            panic!("ci/fuzz-targets.tsv:{line_no}: `{target}` not in fuzz/Cargo.toml")
        });
        assert_eq!(
            req,
            &vec![target_feat.clone()],
            "fuzz/Cargo.toml: [[bin]] `{target}` must have required-features = [\"{target_feat}\"]"
        );

        let crates: BTreeSet<String> = crates_col.split(',').map(str::to_string).collect();
        assert!(
            !crates.is_empty(),
            "ci/fuzz-targets.tsv:{line_no}: empty crates"
        );
        for c in &crates {
            assert!(
                ws_packages.contains_key(c),
                "ci/fuzz-targets.tsv:{line_no}: unknown workspace crate `{c}`"
            );
        }
        let expected_rhs: BTreeSet<String> = crates.iter().map(|c| format!("dep:{c}")).collect();
        let actual_rhs: BTreeSet<String> = fuzz_features
            .get(&target_feat)
            .unwrap_or_else(|| panic!("fuzz/Cargo.toml: missing feature `{target_feat}`"))
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            actual_rhs, expected_rhs,
            "fuzz/Cargo.toml: feature `{target_feat}` must match ci/fuzz-targets.tsv crates"
        );

        // Scan fuzz/fuzz_targets/<target>.rs for direct workspace crate references.
        let src_path = root().join(format!("fuzz/fuzz_targets/{target}.rs"));
        let src = std::fs::read_to_string(&src_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", src_path.display()));
        let mut referenced: BTreeSet<String> = BTreeSet::new();
        for src_line in src.lines() {
            let code = src_line.split("//").next().unwrap_or("");
            let bytes = code.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
                    let start = i;
                    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                    let preceded_by_colon = start > 0 && bytes[start - 1] == b':';
                    let followed_by_path = i + 1 < bytes.len() && &bytes[i..i + 2] == b"::";
                    if !preceded_by_colon && followed_by_path {
                        let ident = &code[start..i];
                        if let Some(crate_name) = rust_ident_to_crate.get(ident) {
                            referenced.insert(crate_name.clone());
                        }
                    }
                } else {
                    i += 1;
                }
            }
        }
        assert_eq!(
            referenced, crates,
            "ci/fuzz-targets.tsv:{line_no}: `crates` for `{target}` disagrees with crates imported in fuzz/fuzz_targets/{target}.rs"
        );

        if features_col != "-" {
            for feat in features_col.split(',') {
                let rhs = fuzz_features.get(feat).unwrap_or_else(|| {
                    panic!("ci/fuzz-targets.tsv:{line_no}: `{feat}` not in fuzz/Cargo.toml")
                });
                for item in rhs.as_array().unwrap() {
                    let s = item.as_str().unwrap();
                    assert!(
                        s.contains("?/"),
                        "fuzz/Cargo.toml: extra feature `{feat}` entry `{s}` must use weak `?/` syntax"
                    );
                }
                *feature_counts.entry(feat.to_string()).or_default() += 1;
            }
        }

        if dict != "-" {
            assert!(
                root().join(dict).is_file(),
                "ci/fuzz-targets.tsv:{line_no}: missing dict `{dict}`"
            );
        }

        if seed_crate == "-" {
            assert_eq!(
                (seed_features, seed_test, seed_env, seed_dir),
                ("-", "-", "-", "-"),
                "ci/fuzz-targets.tsv:{line_no}: seed columns must all be `-` when seed_crate is `-`"
            );
        } else {
            assert!(
                ws_packages.contains_key(seed_crate),
                "ci/fuzz-targets.tsv:{line_no}: unknown seed_crate `{seed_crate}`"
            );
            assert!(
                seed_test != "-" && seed_env != "-" && seed_dir != "-",
                "ci/fuzz-targets.tsv:{line_no}: incomplete seed columns for `{target}`"
            );
            if seed_features != "-" {
                let defined = ws_packages[seed_crate]["features"].as_object().unwrap();
                for f in seed_features.split(',') {
                    assert!(
                        defined.contains_key(f),
                        "ci/fuzz-targets.tsv:{line_no}: `{seed_crate}` has no feature `{f}`"
                    );
                }
            }
            let fn_name = seed_test.rsplit("::").next().unwrap();
            let fuzz_rs =
                std::fs::read_to_string(root().join(format!("crates/{seed_crate}/src/fuzz.rs")))
                    .unwrap();
            assert!(
                fuzz_rs.contains(&format!("fn {fn_name}(")),
                "ci/fuzz-targets.tsv:{line_no}: `{seed_crate}/src/fuzz.rs` has no `fn {fn_name}(`"
            );
            assert!(
                fuzz_rs.contains(seed_env),
                "ci/fuzz-targets.tsv:{line_no}: `{seed_crate}/src/fuzz.rs` does not read `{seed_env}`"
            );
        }
    }

    let bin_names: BTreeSet<String> = fuzz_bins.keys().cloned().collect();
    assert_eq!(
        table_targets, bin_names,
        "ci/fuzz-targets.tsv targets must match fuzz/Cargo.toml [[bin]] targets"
    );

    let default_feats: BTreeSet<String> = fuzz_features
        .get("default")
        .expect("fuzz/Cargo.toml must define `default` enabling every target-* feature")
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let expected_default: BTreeSet<String> = table_targets
        .iter()
        .map(|t| format!("target-{t}"))
        .collect();
    assert_eq!(
        default_feats, expected_default,
        "fuzz/Cargo.toml `default` must enable every target-* feature"
    );

    for (group, count) in group_counts {
        assert!(
            count <= MAX_BUCKET_TARGETS,
            "ci/fuzz-targets.tsv: group `{group}` has {count} targets (max {MAX_BUCKET_TARGETS} for fuzz.yml t1..t5 corpus restores)"
        );
    }
    for (feat, count) in feature_counts {
        assert!(
            count <= MAX_BUCKET_TARGETS,
            "ci/fuzz-targets.tsv: feature bucket `{feat}` has {count} targets (max {MAX_BUCKET_TARGETS} for fuzz.yml t1..t5 corpus restores)"
        );
    }
}

/// Every published crate's `README.md` is shown on crates.io and docs.rs, where
/// a relative path beside the crate reaches nothing:
/// - Its license links point at the repository's `https://` URLs (`LICENSE-APACHE`,
///   plus `LICENSE-MIT` for dual-licensed crates, and `FTL.TXT` /
///   `assets/afm/MustRead.html` for `pdf-fonts`, whose files must exist).
/// - No link climbs out of the crate (`](../`), and every Markdown link uses
///   `https://` (and `pdf-lint`'s README uses no bare `` `] `` reference links
///   and defines every `[ref]:` target as `https://`).
/// - For every crate whose crate-level `src/lib.rs` doc mirrors the README's
///   lead example, the first ` ```rust ` block in `README.md` matches the first
///   `//! ``` ` block in `src/lib.rs` line-for-line.
#[test]
fn every_published_crates_readme_keeps_its_links_and_first_example() {
    const FIRST_EXAMPLE_PARITY: &[&str] = &[
        "cff-font",
        "pdf-annots",
        "pdf-content-streams",
        "pdf-crypt",
        "pdf-fonts",
        "pdf-forms",
        "pdf-gfx",
        "pdf-images",
        "pdf-linearize",
        "pdf-objects",
        "pdf-raster",
        "pdf-semantics",
        "pdfs",
    ];

    let metadata = metadata();
    let packages = packages(&metadata);
    let mut published: BTreeSet<String> = BTreeSet::new();

    for (name, pkg) in &packages {
        let name = name.as_str();
        let is_published = pkg["publish"]
            .as_array()
            .is_none_or(|list| !list.is_empty());
        if !is_published {
            continue;
        }
        published.insert(name.to_string());

        let crate_dir = Path::new(pkg["manifest_path"].as_str().unwrap())
            .parent()
            .unwrap();
        let readme = std::fs::read_to_string(crate_dir.join("README.md"))
            .unwrap_or_else(|e| panic!("{name}/README.md: {e}"))
            .replace("\r\n", "\n");
        let repository = pkg["repository"]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: Cargo.toml lacks `repository`"));
        let license = pkg["license"]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: Cargo.toml lacks `license`"));

        let apache_link = format!("]({repository}/blob/main/LICENSE-APACHE)");
        assert!(
            readme.contains(&apache_link),
            "{name}/README.md: LICENSE-APACHE link must point to `{repository}/blob/main/LICENSE-APACHE`"
        );
        if license.contains("MIT") {
            let mit_link = format!("]({repository}/blob/main/LICENSE-MIT)");
            assert!(
                readme.contains(&mit_link),
                "{name}/README.md: LICENSE-MIT link must point to `{repository}/blob/main/LICENSE-MIT`"
            );
        }
        if license.contains("FTL") {
            for file in ["FTL.TXT", "assets/afm/MustRead.html"] {
                let link = format!("[`{file}`]({repository}/blob/main/crates/{name}/{file})");
                assert!(
                    readme.contains(&link),
                    "{name}/README.md: `{file}` link must be `{link}`"
                );
                assert!(
                    crate_dir.join(file).is_file(),
                    "{name}: `{file}` isn't in the crate"
                );
            }
        }

        assert!(
            !readme.contains("](../"),
            "{name}/README.md: a link climbs out of the crate"
        );
        for (at, _) in readme.match_indices("](") {
            let after = &readme[at + 2..];
            let end = after
                .find(')')
                .unwrap_or_else(|| panic!("{name}/README.md: unclosed markdown link"));
            let target = &after[..end];
            assert!(
                target.starts_with("https://"),
                "{name}/README.md: every link must use https://, found {target:?}"
            );
        }

        if name == "pdf-lint" {
            for (at, _) in readme.match_indices("`]") {
                let line = readme[..at].rsplit('\n').next().unwrap_or_default();
                assert!(
                    readme[at + 2..].starts_with(['(', ':']),
                    "{name}/README.md: an item linked by reference: {line}`]"
                );
            }
            for (ref_name, target) in readme
                .lines()
                .filter_map(|line| line.split_once("]: "))
                .filter(|(ref_name, _)| ref_name.starts_with('['))
            {
                assert!(
                    target.starts_with("https://"),
                    "{name}/README.md: {ref_name}]'s reference isn't a URL: {target}"
                );
            }
        }

        if FIRST_EXAMPLE_PARITY.contains(&name) {
            let readme_block: Vec<&str> = readme
                .lines()
                .skip_while(|line| *line != "```rust")
                .skip(1)
                .take_while(|line| *line != "```")
                .collect();
            assert!(
                !readme_block.is_empty(),
                "{name}/README.md: missing ```rust lead example"
            );
            let lib_rs = std::fs::read_to_string(crate_dir.join("src/lib.rs"))
                .unwrap_or_else(|e| panic!("{name}/src/lib.rs: {e}"))
                .replace("\r\n", "\n");
            let doc_block: Vec<&str> = lib_rs
                .lines()
                .filter_map(|line| line.strip_prefix("//!"))
                .map(|line| line.strip_prefix(' ').unwrap_or(line))
                .skip_while(|line| *line != "```" && *line != "```rust")
                .skip(1)
                .take_while(|line| *line != "```")
                .collect();
            assert_eq!(
                doc_block, readme_block,
                "{name}: first ```rust block in README.md must match first //! ``` block in src/lib.rs line-for-line"
            );
        }
    }

    for &name in FIRST_EXAMPLE_PARITY {
        assert!(
            published.contains(name),
            "FIRST_EXAMPLE_PARITY names `{name}`, which isn't a published workspace crate"
        );
    }
}

/// Every `needs.changes.outputs.<key>` referenced in `.github/workflows/ci.yml`
/// must be declared on `changes.outputs` and emitted as `true` by
/// `ci/ci-plan.py --mode all`, so a typo in the workflow cannot silently skip
/// a gated CI check.
#[test]
fn the_ci_plan_outputs_match_ci_workflow_references() {
    let ci_yml = std::fs::read_to_string(root().join(".github/workflows/ci.yml")).unwrap();
    let ci_plan = std::fs::read_to_string(root().join("ci/ci-plan.py")).unwrap();

    // Parse every `needs.changes.outputs.<ident>` reference in ci.yml.
    let mut referenced: BTreeSet<String> = BTreeSet::new();
    let needle = "needs.changes.outputs.";
    let mut rest = ci_yml.as_str();
    while let Some(pos) = rest.find(needle) {
        let after = &rest[pos + needle.len()..];
        let key: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        assert!(!key.is_empty(), "empty needs.changes.outputs. reference");
        referenced.insert(key);
        rest = after;
    }
    assert!(
        !referenced.is_empty(),
        "ci.yml must reference needs.changes.outputs.*"
    );

    // Every referenced output must be forwarded by `changes`'s `outputs:` block
    // (`steps.plan.outputs.<key>`).
    for key in &referenced {
        let forwarded = format!("steps.plan.outputs.{key}");
        assert!(
            ci_yml.contains(&forwarded),
            "ci.yml references `needs.changes.outputs.{key}` without forwarding `{forwarded}` in `changes.outputs`"
        );
        let emitted = format!("\"{key}\"");
        assert!(
            ci_plan.contains(&emitted),
            "ci/ci-plan.py does not declare output key `{key}` referenced by ci.yml"
        );
    }

    // Verify every crate listed in SEMVER_CRATES / TARGET_CRATES exists in cargo metadata.
    let metadata = metadata();
    let packages = packages(&metadata);
    for section in ["SEMVER_CRATES", "TARGET_CRATES"] {
        let start = ci_plan
            .find(section)
            .unwrap_or_else(|| panic!("ci/ci-plan.py missing {section}"));
        let body = &ci_plan[start..];
        let end = body.find("\n)\n").expect("closing paren for tuple");
        for token in body[..end].split('"').skip(1).step_by(2) {
            if token.starts_with("pdf-") || token == "cff-font" || token == "pdfs" {
                assert!(
                    packages.contains_key(token),
                    "ci/ci-plan.py {section} names unknown workspace crate `{token}`"
                );
            }
        }
    }
}
