#!/usr/bin/env python3
"""Plan narrow CI checks from changed files and workspace metadata.

Used by `.github/workflows/ci.yml`'s `changes` job (and locally for inspection):
- `--mode diff`: inspect changed files (PR merge commit `HEAD^1..HEAD`,
  `--base REF`, or explicit `--files ...`), compute modified workspace crates
  and check each narrow job's transitive dependency closure via `cargo metadata`,
  emitting booleans for `structure-windows`, the per-target checks in `targets`,
  and the per-crate checks in `semver`.
- `--mode all`: emit `true` for every check (used on `push` to `main`, weekly
  `schedule`, and `workflow_dispatch`).

Any change to `Cargo.lock`, any `Cargo.toml` manifest, `justfile`,
`clippy.toml`, `.github/workflows/ci.yml`, or this script — or any git diff
error — fails open to the full suite.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

FULL_SUITE_FILES = {
    "Cargo.toml",
    "Cargo.lock",
    "justfile",
    "clippy.toml",
    "ci/ci-plan.py",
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

# Crates whose public API `ci.yml`'s `semver` job checks via cargo-semver-checks.
SEMVER_CRATES: tuple[tuple[str, str], ...] = (
    ("semver_tokenizer", "pdf-tokenizer"),
    ("semver_objects", "pdf-objects"),
    ("semver_filters", "pdf-filters"),
    ("semver_crypt", "pdf-crypt"),
    ("semver_color", "pdf-color"),
    ("semver_lint", "pdf-lint"),
)

# Crates checked by narrow cross/no_std/Windows jobs.
TARGET_CRATES: tuple[str, ...] = (
    "pdf-structure",
    "pdf-lint",
    "pdf-tokenizer",
    "cff-font",
)

ALL_OUTPUT_KEYS: tuple[str, ...] = (
    "structure_windows",
    "targets",
    "dist",
    "structure_cross",
    "lint_cross",
    "tokenizer_no_std",
    "cff_font_no_std",
    "semver",
    "api",
    "semver_checks",
    *(key for key, _ in SEMVER_CRATES),
)


def load_workspace_deps() -> tuple[set[str], dict[str, set[str]], dict[str, set[str]]]:
    """Return (workspace_crates, normal_deps, dev_deps) from cargo metadata."""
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
    normal_deps: dict[str, set[str]] = defaultdict(set)
    dev_deps: dict[str, set[str]] = defaultdict(set)
    for pkg in meta["packages"]:
        name = pkg["name"]
        for dep in pkg["dependencies"]:
            dep_name = dep["name"]
            if dep_name not in ws:
                continue
            kind = dep.get("kind")
            if kind is None:
                normal_deps[name].add(dep_name)
            elif kind == "dev":
                dev_deps[name].add(dep_name)
    return ws, normal_deps, dev_deps


def dep_closure(
    root: str,
    ws: set[str],
    normal_deps: dict[str, set[str]],
    dev_deps: dict[str, set[str]],
    *,
    include_dev: bool = False,
) -> set[str]:
    """Return the set of workspace crates whose library changes can affect `root`.

    When `include_dev` is True, includes `root`'s direct dev-dependencies and
    their transitive normal dependencies (matching `cargo test -p <root>`).
    """
    if root not in ws:
        return set()
    seeds = {root}
    if include_dev:
        seeds |= dev_deps.get(root, set())
    seen = set(seeds)
    stack = list(seeds)
    while stack:
        cur = stack.pop()
        for dep in normal_deps.get(cur, ()):
            if dep not in seen:
                seen.add(dep)
                stack.append(dep)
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
                    "ci-plan: HEAD is not a merge commit and no --base given; falling back to full suite",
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
        print(f"ci-plan: git diff failed ({exc}); falling back to full suite", file=sys.stderr)
        return None


def all_true() -> dict[str, bool]:
    return {key: True for key in ALL_OUTPUT_KEYS}


def is_manifest(path: str) -> bool:
    return path == "Cargo.toml" or (
        path.startswith("crates/") and path.endswith("/Cargo.toml") and path.count("/") == 2
    )


def plan_for_files(
    files: list[str] | None,
    ws: set[str],
    normal_deps: dict[str, set[str]],
    dev_deps: dict[str, set[str]],
) -> tuple[dict[str, bool], str]:
    if files is None:
        return all_true(), "fallback (full suite)"

    modified_libs: set[str] = set()
    explicit_dist = False
    explicit_api = False
    explicit_structure = False

    for path in files:
        if (
            path in FULL_SUITE_FILES
            or path.startswith(".github/workflows/")
            or is_manifest(path)
        ):
            return all_true(), f"full suite triggered by {path}"
        if path.startswith("release/") or path == "LICENSE-APACHE":
            explicit_dist = True
            continue
        if path == "crates/pdf-lint/api.txt":
            explicit_api = True
            continue
        if path in ("crates/pdf-lint/README.md", "crates/pdf-lint/CHANGELOG.md"):
            explicit_dist = True
            continue
        if path.startswith("crates/"):
            parts = path.split("/", 2)
            if len(parts) < 3:
                continue
            crate, rest = parts[1], parts[2]
            if crate == "pdf-structure" and rest != "CHANGELOG.md":
                # `structure-windows` runs unit, integration, and README doctests;
                # `structure-cross` lints `--all-targets` for Windows.
                explicit_structure = True
            if rest.startswith(NON_LIB_CRATE_DIRS) or rest in NON_LIB_CRATE_FILES:
                continue
            if crate in ws:
                modified_libs.add(crate)

    structure_closure = dep_closure(
        "pdf-structure", ws, normal_deps, dev_deps, include_dev=True
    )
    lint_closure = dep_closure("pdf-lint", ws, normal_deps, dev_deps)
    tokenizer_closure = dep_closure("pdf-tokenizer", ws, normal_deps, dev_deps)
    cff_closure = dep_closure("cff-font", ws, normal_deps, dev_deps)

    structure_windows = explicit_structure or bool(modified_libs & structure_closure)
    structure_cross = structure_windows
    lint_cross = bool(modified_libs & lint_closure)
    dist = explicit_dist or lint_cross
    tokenizer_no_std = bool(modified_libs & tokenizer_closure)
    cff_font_no_std = bool(modified_libs & cff_closure)
    targets = any(
        (dist, structure_cross, lint_cross, tokenizer_no_std, cff_font_no_std)
    )

    api = explicit_api or lint_cross
    semver_flags: dict[str, bool] = {}
    for key, crate in SEMVER_CRATES:
        closure = dep_closure(crate, ws, normal_deps, dev_deps)
        semver_flags[key] = bool(modified_libs & closure)
    semver_checks = any(semver_flags.values())
    semver = api or semver_checks

    plan: dict[str, bool] = {
        "structure_windows": structure_windows,
        "targets": targets,
        "dist": dist,
        "structure_cross": structure_cross,
        "lint_cross": lint_cross,
        "tokenizer_no_std": tokenizer_no_std,
        "cff_font_no_std": cff_font_no_std,
        "semver": semver,
        "api": api,
        "semver_checks": semver_checks,
        **semver_flags,
    }
    enabled = [k for k in ALL_OUTPUT_KEYS if plan[k]]
    reason = (
        f"modified libs: {sorted(modified_libs)}; "
        f"{len(enabled)}/{len(ALL_OUTPUT_KEYS)} flags enabled ({', '.join(enabled) or 'none'})"
    )
    return plan, reason


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--mode",
        choices=("diff", "all"),
        default="diff",
        help="Planning mode (default: diff)",
    )
    parser.add_argument("--base", help="Base git ref for --mode diff (uses <base>...HEAD)")
    parser.add_argument("--files", nargs="*", help="Explicit changed file paths (for testing)")
    parser.add_argument(
        "--github-output",
        action="store_true",
        help="Write boolean outputs to $GITHUB_OUTPUT",
    )
    args = parser.parse_args()

    if args.mode == "all":
        plan = all_true()
        reason = "full suite (--mode all)"
    else:
        ws, normal_deps, dev_deps = load_workspace_deps()
        files = args.files if args.files is not None else git_changed_files(args.base)
        plan, reason = plan_for_files(files, ws, normal_deps, dev_deps)

    print(f"ci-plan ({args.mode}): {reason}", file=sys.stderr)

    if args.github_output:
        out_path = os.environ.get("GITHUB_OUTPUT")
        if not out_path:
            raise SystemExit("--github-output set but GITHUB_OUTPUT is empty")
        with open(out_path, "a", encoding="utf-8") as fh:
            for key in ALL_OUTPUT_KEYS:
                fh.write(f"{key}={'true' if plan[key] else 'false'}\n")
    else:
        print(json.dumps({"reason": reason, "outputs": plan}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
