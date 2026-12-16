#!/usr/bin/env python3
"""Batch-generate fuzz seed directories for one or more targets from `ci/fuzz-targets.tsv`.

Compiles all required seed-writer library test binaries in a single Cargo pass
with `CARGO_PROFILE_DEV_DEBUG=0` (caller-overridable) and executes each unique
seed writer directly from Cargo's JSON artifact output, avoiding redundant
per-target Cargo builds and debuginfo emission.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGETS_TSV = ROOT / "ci" / "fuzz-targets.tsv"


def load_targets() -> dict[str, tuple[str, str, str, str, str]]:
    """Return target -> (seed_crate, seed_features, seed_test, seed_env, seed_dir)."""
    targets: dict[str, tuple[str, str, str, str, str]] = {}
    with TARGETS_TSV.open("r", encoding="utf-8") as fh:
        header_seen = False
        for raw in fh:
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            cols = line.split("\t")
            if not header_seen:
                header_seen = True
                continue
            targets[cols[0]] = (cols[6], cols[7], cols[8], cols[9], cols[10])
    return targets


def main() -> int:
    specs = sys.argv[1:]
    if not specs:
        return 0

    table = load_targets()
    valid_names = ", ".join(table.keys())

    # Deduplicate (seed_crate, seed_test, seed_env, seed_dir) while preserving order.
    seen_jobs: set[tuple[str, str, str, str]] = set()
    jobs: list[tuple[str, str, str, str]] = []
    crates: list[str] = []
    crate_set: set[str] = set()
    crate_features: list[str] = []
    feat_set: set[str] = set()

    for spec in specs:
        target = spec.split(":", 1)[0]
        if target not in table:
            print(f"just fuzz-seeds: unknown target `{target}` (expected one of: {valid_names})", file=sys.stderr)
            return 2
        seed_crate, seed_features, seed_test, seed_env, seed_dir = table[target]
        if seed_crate == "-":
            continue
        if seed_crate not in crate_set:
            crate_set.add(seed_crate)
            crates.append(seed_crate)
        if seed_features != "-":
            for feat in seed_features.split(","):
                qualified = f"{seed_crate}/{feat}"
                if qualified not in feat_set:
                    feat_set.add(qualified)
                    crate_features.append(qualified)
        key = (seed_crate, seed_test, seed_env, seed_dir)
        if key not in seen_jobs:
            seen_jobs.add(key)
            jobs.append(key)

    if not jobs:
        return 0

    cmd = [
        "cargo",
        "test",
        "--locked",
        "--no-run",
        "--message-format=json-render-diagnostics",
        "--lib",
    ]
    for crate in crates:
        cmd.extend(["-p", crate])
    if crate_features:
        cmd.extend(["--features", ",".join(crate_features)])

    env = dict(os.environ)
    env.setdefault("CARGO_PROFILE_DEV_DEBUG", "0")

    proc = subprocess.run(cmd, cwd=ROOT, env=env, stdout=subprocess.PIPE, text=True)
    if proc.returncode != 0:
        return proc.returncode

    executables: dict[str, str] = {}
    for line in proc.stdout.splitlines():
        if not line.startswith("{"):
            continue
        msg = json.loads(line)
        if msg.get("reason") != "compiler-artifact":
            continue
        if not msg.get("profile", {}).get("test"):
            continue
        kinds = msg.get("target", {}).get("kind", [])
        if "lib" not in kinds:
            continue
        exe = msg.get("executable")
        manifest = msg.get("manifest_path")
        if exe and manifest:
            crate_name = Path(manifest).parent.name
            executables[crate_name] = exe

    for seed_crate, seed_test, seed_env, seed_dir in jobs:
        exe = executables.get(seed_crate)
        if not exe:
            print(f"fuzz-seeds: failed to locate built test binary for `{seed_crate}`", file=sys.stderr)
            return 1
        out_dir = ROOT / seed_dir
        out_dir.mkdir(parents=True, exist_ok=True)
        run_env = dict(os.environ)
        run_env[seed_env] = str(out_dir)
        res = subprocess.run(
            [exe, seed_test, "--ignored", "--exact", "--quiet"],
            cwd=ROOT,
            env=run_env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        if res.returncode != 0:
            sys.stderr.write(res.stdout)
            sys.stderr.write(res.stderr)
            print(f"fuzz-seeds: {seed_crate}::{seed_test} failed ({res.returncode})", file=sys.stderr)
            return res.returncode

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
