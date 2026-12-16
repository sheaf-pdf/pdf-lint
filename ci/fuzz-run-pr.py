#!/usr/bin/env python3
"""Run ASan corpus replay (parallel across CPU cores) + live mutation for PR fuzzing.

Invoked by `just fuzz-pr` (locally and from `.github/workflows/fuzz.yml`):
1. Phase 1: Replay 100% of `fuzz/corpus/<target>` and any generated seeds under
   ASan in parallel across `--workers` processes (`-runs=0`), sorting inputs by
   size descending and sharding round-robin for load balance.
2. Phase 2: Run `--seconds` (default 30) of live ASan mutation into a temporary
   working directory (never mutating `fuzz/corpus/<target>`). When the full
   corpus would take >5 s to re-initialize single-threaded (e.g. `pdfs`),
   Phase 2 seeds from all generated seeds plus a size-stratified sample sized
   to ~5 s of initialization so the target always gets real live mutations.

Any crash or timeout artifact is written to `fuzz/artifacts/<target>/`.
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGETS_TSV = ROOT / "ci" / "fuzz-targets.tsv"


def load_target_meta() -> dict[str, dict[str, object]]:
    meta: dict[str, dict[str, object]] = {}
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
            target = cols[0]
            meta[target] = {
                "dict": None if cols[4] == "-" else str(ROOT / cols[4]),
                "extra_args": [] if cols[5] == "-" else cols[5].split(),
                "seed_dir": None if cols[10] == "-" else ROOT / cols[10],
            }
    return meta


def list_files(directory: Path | None) -> list[Path]:
    if directory is None or not directory.is_dir():
        return []
    out: list[Path] = []
    with os.scandir(directory) as it:
        for entry in it:
            if entry.is_file():
                out.append(Path(entry.path))
    return out


def sorted_by_size_desc(files: list[Path]) -> list[Path]:
    sized: list[tuple[int, str, Path]] = []
    for path in files:
        try:
            sz = path.stat().st_size
        except OSError:
            sz = 0
        sized.append((sz, path.name, path))
    sized.sort(key=lambda item: (-item[0], item[1]))
    return [item[2] for item in sized]


def run_target(
    spec: str,
    bin_dir: Path,
    meta: dict[str, dict[str, object]],
    seconds: int,
    workers: int,
    timeout: int,
) -> bool:
    if ":" in spec:
        target, features = spec.split(":", 1)
    else:
        target, features = spec, ""

    if target not in meta:
        print(f"fuzz-run-pr: unknown fuzz target `{target}`", file=sys.stderr)
        return False

    info = meta[target]
    bin_path = bin_dir / target
    if not bin_path.is_file():
        print(f"fuzz-run-pr: missing built binary `{bin_path}`", file=sys.stderr)
        return False

    in_gha = os.environ.get("GITHUB_ACTIONS") == "true"
    heading = f"Fuzz {target}" + (f" with {features}" if features else "")
    if in_gha:
        print(f"::group::{heading}", flush=True)
    else:
        print(f"=== {heading} ===", flush=True)

    corpus_dir = ROOT / "fuzz" / "corpus" / target
    artifacts_dir = ROOT / "fuzz" / "artifacts" / target
    corpus_dir.mkdir(parents=True, exist_ok=True)
    artifacts_dir.mkdir(parents=True, exist_ok=True)
    artifact_prefix = f"{artifacts_dir}{os.sep}"

    seed_dir: Path | None = info["seed_dir"]  # type: ignore[assignment]
    dict_path: str | None = info["dict"]  # type: ignore[assignment]
    extra_args: list[str] = list(info["extra_args"])  # type: ignore[arg-type]

    corpus_files = list_files(corpus_dir)
    seed_files = list_files(seed_dir)
    all_files = sorted_by_size_desc(corpus_files + seed_files)

    ok = True
    per_core_rate = 500.0

    with tempfile.TemporaryDirectory(prefix=f"fuzz-pr-{target}-") as tmp:
        tmp_path = Path(tmp)

        # Phase 1: Parallel ASan replay of 100% of corpus + seeds.
        if all_files:
            n_workers = max(1, min(workers, len(all_files)))
            shards: list[Path] = []
            for i in range(n_workers):
                sd = tmp_path / f"shard-{i}"
                sd.mkdir()
                shards.append(sd)
            for idx, src in enumerate(all_files):
                dst = shards[idx % n_workers] / f"{idx:06d}_{src.name}"
                os.symlink(src, dst)

            t0 = time.monotonic()
            procs: list[tuple[int, subprocess.Popen[str]]] = []
            for i, sd in enumerate(shards):
                cmd = [
                    str(bin_path),
                    f"-artifact_prefix={artifact_prefix}",
                    "-runs=0",
                    f"-timeout={timeout}",
                    *extra_args,
                    str(sd),
                ]
                proc = subprocess.Popen(
                    cmd,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                )
                procs.append((i, proc))

            for i, proc in procs:
                stdout, stderr = proc.communicate()
                if proc.returncode != 0:
                    ok = False
                    print(
                        f"replay {target}: shard {i} failed with exit code {proc.returncode}",
                        file=sys.stderr,
                    )
                    if stdout:
                        sys.stderr.write(stdout)
                    if stderr:
                        sys.stderr.write(stderr)
            elapsed = max(time.monotonic() - t0, 0.01)
            total_rate = len(all_files) / elapsed
            per_core_rate = total_rate / n_workers
            print(
                f"replay {target}: {len(all_files)} files "
                f"({len(corpus_files)} corpus + {len(seed_files)} seeds) "
                f"across {n_workers} worker(s) in {elapsed:.1f}s "
                f"({total_rate:.0f}/s total, {per_core_rate:.0f}/s per core)",
                flush=True,
            )
        else:
            print(f"replay {target}: 0 files (empty corpus and no seeds)", flush=True)

        # Phase 2: Live ASan mutation in a scratch dir so fuzz/corpus is never mutated.
        if ok and seconds > 0:
            mut_work = tmp_path / "mut-work"
            mut_work.mkdir()

            mut_inputs: list[str] = [str(mut_work)]
            if seed_dir is not None and seed_files:
                mut_inputs.append(str(seed_dir))

            est_corpus_init = len(corpus_files) / max(per_core_rate, 1.0)
            if corpus_files:
                if est_corpus_init <= 5.0:
                    mut_inputs.append(str(corpus_dir))
                    init_est = est_corpus_init
                    sample_note = f"full {len(corpus_files)} corpus files"
                else:
                    # Stratify across sorted sizes so small, medium, and large inputs
                    # are all represented while keeping init near ~5 s.
                    sample_n = max(128, min(len(corpus_files), int(5.0 * per_core_rate)))
                    by_size = sorted_by_size_desc(corpus_files)
                    step = len(by_size) / sample_n
                    sample_dir = tmp_path / "mut-sample"
                    sample_dir.mkdir()
                    for k in range(sample_n):
                        src = by_size[min(int(k * step), len(by_size) - 1)]
                        os.symlink(src, sample_dir / f"{k:06d}_{src.name}")
                    mut_inputs.append(str(sample_dir))
                    init_est = sample_n / max(per_core_rate, 1.0)
                    sample_note = f"{sample_n}/{len(corpus_files)} stratified corpus sample"
            else:
                init_est = 0.0
                sample_note = "no corpus"

            seed_init = len(seed_files) / max(per_core_rate, 1.0)
            init_allowance = min(15, int(round(init_est + seed_init)))
            total_budget = seconds + init_allowance

            cmd = [
                str(bin_path),
                f"-artifact_prefix={artifact_prefix}",
            ]
            if dict_path is not None:
                cmd.append(f"-dict={dict_path}")
            cmd.extend(extra_args)
            cmd.extend([f"-max_total_time={total_budget}", f"-timeout={timeout}"])
            cmd.extend(mut_inputs)

            print(
                f"mutate {target}: target ~{seconds}s (+{init_allowance}s init allowance; {sample_note})",
                flush=True,
            )
            t0 = time.monotonic()
            proc = subprocess.run(cmd, capture_output=True, text=True)
            mut_elapsed = time.monotonic() - t0
            if proc.returncode != 0:
                ok = False
                print(
                    f"mutate {target}: failed with exit code {proc.returncode} after {mut_elapsed:.1f}s",
                    file=sys.stderr,
                )
                if proc.stdout:
                    sys.stderr.write(proc.stdout)
                if proc.stderr:
                    sys.stderr.write(proc.stderr)
            else:
                interesting = [
                    line
                    for line in proc.stderr.splitlines()
                    if any(
                        tok in line
                        for tok in ("INITED", "DONE", "Done ", "seed corpus:")
                    )
                ]
                for line in interesting[-4:]:
                    print(f"  {line}", flush=True)

    if in_gha:
        print("::endgroup::", flush=True)
    return ok


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", required=True, help="Directory holding compiled fuzz binaries")
    parser.add_argument("--seconds", type=int, default=30, help="Live mutation seconds per target")
    parser.add_argument(
        "--workers",
        type=int,
        default=max(1, min(os.cpu_count() or 1, 8)),
        help="Parallel worker processes for Phase 1 corpus replay",
    )
    parser.add_argument("--timeout", type=int, default=10, help="Per-input libFuzzer timeout (s)")
    parser.add_argument("specs", nargs="+", help="Target specs (`target` or `target:features`)")
    args = parser.parse_args()

    meta = load_target_meta()
    bin_dir = Path(args.bin_dir)
    status = 0
    for spec in args.specs:
        if not run_target(spec, bin_dir, meta, args.seconds, args.workers, args.timeout):
            status = 1
    return status


if __name__ == "__main__":
    raise SystemExit(main())
