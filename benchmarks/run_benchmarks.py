#!/usr/bin/env python3
"""Differential benchmark harness comparing CPython vs compiled Oxpy binaries.

Measures startup time, peak RSS (KB), throughput (ops/sec), and p99 latency (ms).
Uses only the Python standard library.
"""

from __future__ import annotations

import json
import math
import os
import resource
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BENCH_DIR = ROOT / "benchmarks"
RESULTS_DIR = BENCH_DIR / "results"
OXPY_BIN = ROOT / "oxpyc" / "target" / "release" / "oxpy"


def percentile(values: list[float], pct: float) -> float:
    if not values:
        return 0.0
    ordered = sorted(values)
    rank = max(0, min(len(ordered) - 1, math.ceil((pct / 100.0) * len(ordered)) - 1))
    return ordered[rank]


def find_cpython() -> str:
    # Prefer a built binary inside vendor/cpython if present, else system python3.
    vendored = ROOT / "vendor" / "cpython" / "python"
    if vendored.is_file() and os.access(vendored, os.X_OK):
        return str(vendored)
    env_py = os.environ.get("PYTHON_BIN")
    if env_py:
        return env_py
    return shutil.which("python3") or sys.executable


def measure_cmd(cmd: list[str], warmup: int, runs: int) -> dict[str, object]:
    for _ in range(warmup):
        subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    latencies_ms: list[float] = []
    rss_kb: list[int] = []
    last_stdout = ""

    for _ in range(runs):
        before = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
        start = time.perf_counter_ns()
        proc = subprocess.run(cmd, check=True, capture_output=True, text=True)
        elapsed_ms = (time.perf_counter_ns() - start) / 1_000_000.0
        after = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
        latencies_ms.append(elapsed_ms)
        rss_kb.append(max(after, before))
        last_stdout = proc.stdout.strip()

    mean_ms = statistics.mean(latencies_ms)
    median_ms = statistics.median(latencies_ms)
    p99_ms = percentile(latencies_ms, 99.0)
    throughput_ops_s = 1000.0 / mean_ms if mean_ms > 0 else 0.0

    # Measure isolated peak RSS of a single run via /usr/bin/time if available.
    isolated_rss_kb = max(rss_kb) if rss_kb else 0
    time_bin = shutil.which("time")
    if time_bin and Path("/usr/bin/time").is_file():
        probe = subprocess.run(
            ["/usr/bin/time", "-f", "%M", *cmd],
            check=False,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
        )
        if probe.returncode == 0:
            lines = [ln.strip() for ln in probe.stderr.splitlines() if ln.strip().isdigit()]
            if lines:
                isolated_rss_kb = int(lines[-1])

    return {
        "mean_ms": round(mean_ms, 3),
        "median_ms": round(median_ms, 3),
        "p99_ms": round(p99_ms, 3),
        "throughput_ops_s": round(throughput_ops_s, 2),
        "peak_rss_kb": isolated_rss_kb,
        "output": last_stdout,
    }


def compile_oxpy(oxp_file: Path, out_bin: Path) -> None:
    subprocess.run(
        [str(OXPY_BIN), "build", str(oxp_file), "-o", str(out_bin)],
        check=True,
    )


def main() -> int:
    if not OXPY_BIN.is_file():
        print(f"error: {OXPY_BIN} not found; run `cd oxpyc && cargo build --release` first", file=sys.stderr)
        return 1

    RESULTS_DIR.mkdir(parents=True, exist_ok=True)
    python_bin = find_cpython()
    warmup = int(os.environ.get("OXPY_BENCH_WARMUP", "3"))
    runs = int(os.environ.get("OXPY_BENCH_RUNS", "20"))

    workloads = [
        ("startup", BENCH_DIR / "startup.oxp", BENCH_DIR / "startup.py"),
        ("fib_200k", BENCH_DIR / "fib.oxp", BENCH_DIR / "fib.py"),
        ("dict_ops", BENCH_DIR / "dict_ops.oxp", BENCH_DIR / "dict_ops.py"),
        ("frame_parse", BENCH_DIR / "frame_parse.oxp", BENCH_DIR / "frame_parse.py"),
        ("workers", BENCH_DIR / "workers.oxp", BENCH_DIR / "workers.py"),
    ]

    report: dict[str, object] = {
        "python_bin": python_bin,
        "oxpy_bin": str(OXPY_BIN),
        "warmup_runs": warmup,
        "measured_runs": runs,
        "workloads": {},
    }

    print(f"CPython binary: {python_bin}")
    print(f"Oxpy compiler:  {OXPY_BIN}")
    print(f"Warmup/Runs:    {warmup}/{runs}\n")
    print(f"{'Workload':<12} {'Runtime':<10} {'Mean (ms)':>10} {'p99 (ms)':>10} {'Ops/s':>10} {'RSS (KB)':>10}")
    print("-" * 68)

    for name, oxp_file, py_file in workloads:
        out_bin = RESULTS_DIR / f"{name}.oxp.bin"
        compile_oxpy(oxp_file, out_bin)

        py_stats = measure_cmd([python_bin, str(py_file)], warmup, runs)
        oxp_stats = measure_cmd([str(out_bin)], warmup, runs)

        # Differential correctness check: outputs must match identically.
        if py_stats["output"] != oxp_stats["output"]:
            print(
                f"error: output mismatch for {name}: python={py_stats['output']!r} oxpy={oxp_stats['output']!r}",
                file=sys.stderr,
            )
            return 1

        speedup = (
            round(float(py_stats["mean_ms"]) / float(oxp_stats["mean_ms"]), 2)
            if float(oxp_stats["mean_ms"]) > 0
            else 0.0
        )

        report["workloads"][name] = {
            "cpython": py_stats,
            "oxpy": oxp_stats,
            "speedup_x": speedup,
        }

        print(
            f"{name:<12} {'cpython':<10} {py_stats['mean_ms']:>10.3f} {py_stats['p99_ms']:>10.3f} "
            f"{py_stats['throughput_ops_s']:>10.2f} {py_stats['peak_rss_kb']:>10d}"
        )
        # Note: p99 uses ceiling rank across `runs` samples; allocator-heavy workloads
        # such as `dict_ops` show occasional single-sample tail variance from OS scheduling.
        print(
            f"{name:<12} {'oxpy':<10} {oxp_stats['mean_ms']:>10.3f} {oxp_stats['p99_ms']:>10.3f} "
            f"{oxp_stats['throughput_ops_s']:>10.2f} {oxp_stats['peak_rss_kb']:>10d}"
        )
        print(f"  -> speedup: {speedup:.2f}x (output match: {oxp_stats['output']!r})\n")

    out_json = RESULTS_DIR / "latest.json"
    out_json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"Saved JSON report to {out_json}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
