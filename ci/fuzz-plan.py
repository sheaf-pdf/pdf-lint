#!/usr/bin/env python3
"""Plan fuzz-target buckets from `ci/fuzz-targets.tsv` and workspace metadata.

Used by `.github/workflows/fuzz.yml` (and locally for inspection):
- `--mode diff`: inspect changed files (PR merge commit `HEAD^1..HEAD`,
  `--base REF`, or explicit `--files ...`), compute affected workspace crates
  and their transitive normal reverse dependents via `cargo metadata`, and
  emit only the non-empty PR buckets containing affected targets.
- `--mode all`: emit all PR/push buckets (every target + feature variant).
- `--mode scheduled`: emit the 29-entry matrix for scheduled/manual runs.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGETS_TSV = ROOT / "ci" / "fuzz-targets.tsv"

DEFAULT_GROUPS = ["low", "cff", "mid", "fonts", "upper", "lint"]
FEATURE_BUCKETS = [
    ("simd", "simd"),
    ("cmaps", "predefined-cmaps"),
]
MAX_BUCKET_TARGETS = 5

FULL_SUITE_FILES = {
    "Cargo.toml",
    "Cargo.lock",
    "fuzz/Cargo.toml",
    "fuzz/Cargo.lock",
    "justfile",
    ".github/workflows/fuzz.yml",
    "ci/fuzz-targets.tsv",
    "ci/fuzz-plan.py",
    "ci/fuzz-run-pr.py",
    "ci/fuzz-seeds.py",
}

IGNORED_FUZZ_FILES = {
    "fuzz/.gitignore",
    "fuzz/README.md",
}

NON_LIB_CRATE_DIRS = ("tests/", "benches/", "examples/")
NON_LIB_CRATE_FILES = {
    "README.md",
    "CHANGELOG.md",
    "api.txt",
    "codes.txt",
    "LICENSE",
    "LICENSE-APACHE",
    "LICENSE-MIT",
}


@dataclass(frozen=True)
class TargetRow:
    target: str
    group: str
    crates: tuple[str, ...]
    features: tuple[str, ...]
    dict_path: str | None
    extra_args: tuple[str, ...]
    seed_crate: str | None
    seed_features: tuple[str, ...]
    seed_test: str | None
    seed_env: str | None
    seed_dir: str | None


def load_targets() -> list[TargetRow]:
    rows: list[TargetRow] = []
    with TARGETS_TSV.open("r", encoding="utf-8") as fh:
        header_seen = False
        for raw in fh:
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            cols = line.split("\t")
            if not header_seen:
                header_seen = True
                if cols[0] != "target":
                    raise SystemExit(f"Unexpected header in {TARGETS_TSV}: {cols!r}")
                continue
            if len(cols) != 11:
                raise SystemExit(f"Expected 11 columns in {TARGETS_TSV}: {cols!r}")
            (
                target,
                group,
                crates_col,
                features_col,
                dict_col,
                extra_col,
                seed_crate,
                seed_features,
                seed_test,
                seed_env,
                seed_dir,
            ) = cols
            rows.append(
                TargetRow(
                    target=target,
                    group=group,
                    crates=tuple(crates_col.split(",")),
                    features=() if features_col == "-" else tuple(features_col.split(",")),
                    dict_path=None if dict_col == "-" else dict_col,
                    extra_args=() if extra_col == "-" else tuple(extra_col.split()),
                    seed_crate=None if seed_crate == "-" else seed_crate,
                    seed_features=()
                    if seed_features == "-"
                    else tuple(seed_features.split(",")),
                    seed_test=None if seed_test == "-" else seed_test,
                    seed_env=None if seed_env == "-" else seed_env,
                    seed_dir=None if seed_dir == "-" else seed_dir,
                )
            )
    return rows


def load_workspace_graphs() -> tuple[set[str], dict[str, set[str]], dict[str, set[str]]]:
    """Return (workspace_crates, normal_rev_deps, dev_rev_deps)."""
    out = subprocess.check_output(
        [
            "cargo",
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
            "--locked",
            "--manifest-path",
            str(ROOT / "Cargo.toml"),
        ],
        text=True,
    )
    meta = json.loads(out)
    ws = {pkg["name"] for pkg in meta["packages"]}
    normal_rev: dict[str, set[str]] = defaultdict(set)
    dev_rev: dict[str, set[str]] = defaultdict(set)
    for pkg in meta["packages"]:
        name = pkg["name"]
        for dep in pkg["dependencies"]:
            dep_name = dep["name"]
            if dep_name not in ws:
                continue
            kind = dep.get("kind")
            if kind is None:
                normal_rev[dep_name].add(name)
            elif kind == "dev":
                dev_rev[dep_name].add(name)
    return ws, normal_rev, dev_rev


def reverse_closure(roots: set[str], rev_graph: dict[str, set[str]]) -> set[str]:
    seen = set(roots)
    stack = list(roots)
    while stack:
        cur = stack.pop()
        for parent in rev_graph.get(cur, ()):
            if parent not in seen:
                seen.add(parent)
                stack.append(parent)
    return seen


def git_changed_files(base: str | None) -> list[str] | None:
    """Return changed file paths, or None if git diff cannot be computed."""
    try:
        if base:
            cmd = [
                "git",
                "-C",
                str(ROOT),
                "-c",
                "core.quotepath=false",
                "diff",
                "--name-only",
                "--no-renames",
                f"{base}...HEAD",
            ]
        else:
            # On GitHub Actions `pull_request`, checkout is a synthetic merge
            # commit whose first parent is the base branch.
            has_second_parent = (
                subprocess.run(
                    ["git", "-C", str(ROOT), "rev-parse", "--verify", "-q", "HEAD^2"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                ).returncode
                == 0
            )
            if not has_second_parent:
                print(
                    "fuzz-plan: HEAD is not a merge commit and no --base given; falling back to all targets",
                    file=sys.stderr,
                )
                return None
            cmd = [
                "git",
                "-C",
                str(ROOT),
                "-c",
                "core.quotepath=false",
                "diff",
                "--name-only",
                "--no-renames",
                "HEAD^1",
                "HEAD",
            ]
        out = subprocess.check_output(cmd, text=True)
        return [line.strip() for line in out.splitlines() if line.strip()]
    except subprocess.CalledProcessError as exc:
        print(f"fuzz-plan: git diff failed ({exc}); falling back to all targets", file=sys.stderr)
        return None


def select_targets_for_files(
    files: list[str] | None,
    rows: list[TargetRow],
    ws_crates: set[str],
    normal_rev: dict[str, set[str]],
    dev_rev: dict[str, set[str]],
) -> tuple[set[str], str]:
    all_targets = {row.target for row in rows}
    if files is None:
        return all_targets, "fallback (all targets)"

    dict_to_targets: dict[str, set[str]] = defaultdict(set)
    for row in rows:
        if row.dict_path:
            dict_to_targets[row.dict_path].add(row.target)

    modified_crates: set[str] = set()
    direct_targets: set[str] = set()

    for path in files:
        if path in FULL_SUITE_FILES:
            return all_targets, f"full suite triggered by {path}"
        if path.startswith("fuzz/"):
            if path in IGNORED_FUZZ_FILES:
                continue
            if path.startswith("fuzz/fuzz_targets/") and path.endswith(".rs"):
                t = Path(path).stem
                if t in all_targets:
                    direct_targets.add(t)
                    continue
            if path in dict_to_targets:
                direct_targets.update(dict_to_targets[path])
                continue
            return all_targets, f"full suite triggered by {path}"
        if path.startswith("crates/"):
            parts = path.split("/", 2)
            if len(parts) < 3:
                continue
            crate, rest = parts[1], parts[2]
            if rest.startswith(NON_LIB_CRATE_DIRS) or rest in NON_LIB_CRATE_FILES:
                continue
            if crate == "pdf-fixtures":
                # Seed-writer tests depend on pdf-fixtures as a dev-dependency.
                modified_crates.update(dev_rev.get("pdf-fixtures", ()))
            elif crate in ws_crates:
                modified_crates.add(crate)

    affected_crates = reverse_closure(modified_crates, normal_rev)
    selected = set(direct_targets)
    for row in rows:
        if any(c in affected_crates for c in row.crates):
            selected.add(row.target)

    if not selected:
        reason = f"0 targets affected by {len(files)} changed file(s)"
    else:
        reason = (
            f"{len(selected)} target(s) affected "
            f"(modified crates: {sorted(modified_crates)}, "
            f"affected closure: {len(affected_crates)}, "
            f"direct targets: {sorted(direct_targets)})"
        )
    return selected, reason


def build_buckets(rows: list[TargetRow], selected: set[str]) -> list[dict[str, str]]:
    buckets: list[dict[str, str]] = []

    def emit_bucket(group: str, feature: str, targets: list[str]) -> None:
        if not targets:
            return
        if len(targets) > MAX_BUCKET_TARGETS:
            raise SystemExit(
                f"Bucket `{group}` has {len(targets)} targets (max {MAX_BUCKET_TARGETS})"
            )
        label = ", ".join(targets)
        if feature:
            label = f"{label} ({feature})"
            runs = " ".join(f"{t}:{feature}" for t in targets)
        else:
            runs = " ".join(targets)
        entry: dict[str, str] = {
            "group": group,
            "label": label,
            "features": feature,
            "runs": runs,
        }
        for idx in range(MAX_BUCKET_TARGETS):
            entry[f"t{idx + 1}"] = targets[idx] if idx < len(targets) else ""
        buckets.append(entry)

    for group in DEFAULT_GROUPS:
        targets = [row.target for row in rows if row.group == group and row.target in selected]
        emit_bucket(group, "", targets)

    for bucket_name, feature in FEATURE_BUCKETS:
        targets = [
            row.target for row in rows if feature in row.features and row.target in selected
        ]
        emit_bucket(bucket_name, feature, targets)

    return buckets


def build_scheduled(rows: list[TargetRow]) -> list[dict[str, str]]:
    matrix = [{"target": row.target, "features": ""} for row in rows]
    for _, feature in FEATURE_BUCKETS:
        for row in rows:
            if feature in row.features:
                matrix.append({"target": row.target, "features": feature})
    return matrix


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--mode",
        choices=("diff", "all", "scheduled"),
        default="diff",
        help="Planning mode (default: diff)",
    )
    parser.add_argument("--base", help="Base git ref for --mode diff (uses <base>...HEAD)")
    parser.add_argument("--files", nargs="*", help="Explicit changed file paths (for testing)")
    parser.add_argument(
        "--github-output",
        action="store_true",
        help="Write `buckets`, `has_buckets`, and `scheduled` to $GITHUB_OUTPUT",
    )
    args = parser.parse_args()

    rows = load_targets()
    scheduled = build_scheduled(rows)

    if args.mode == "all":
        selected = {row.target for row in rows}
        reason = f"all {len(selected)} targets"
        buckets = build_buckets(rows, selected)
    elif args.mode == "scheduled":
        buckets = []
        reason = f"scheduled matrix ({len(scheduled)} runs)"
    else:
        ws_crates, normal_rev, dev_rev = load_workspace_graphs()
        files = args.files if args.files is not None else git_changed_files(args.base)
        selected, reason = select_targets_for_files(files, rows, ws_crates, normal_rev, dev_rev)
        buckets = build_buckets(rows, selected)

    print(f"fuzz-plan ({args.mode}): {reason}", file=sys.stderr)
    for b in buckets:
        print(f"  [{b['group']}] {b['runs']}", file=sys.stderr)

    buckets_json = json.dumps(buckets, separators=(",", ":"))
    scheduled_json = json.dumps(scheduled, separators=(",", ":"))
    has_buckets = "true" if buckets else "false"

    if args.github_output:
        out_path = os.environ.get("GITHUB_OUTPUT")
        if not out_path:
            raise SystemExit("--github-output set but GITHUB_OUTPUT is empty")
        with open(out_path, "a", encoding="utf-8") as fh:
            fh.write(f"buckets={buckets_json}\n")
            fh.write(f"has_buckets={has_buckets}\n")
            fh.write(f"scheduled={scheduled_json}\n")
    else:
        print(
            json.dumps(
                {
                    "reason": reason,
                    "has_buckets": bool(buckets),
                    "buckets": buckets,
                    "scheduled": scheduled,
                },
                indent=2,
            )
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
