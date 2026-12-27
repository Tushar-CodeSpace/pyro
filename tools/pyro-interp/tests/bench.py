#!/usr/bin/env python3
"""Lightweight differential benchmark harness comparing pyro vs python3."""

import pathlib
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
PYRO = ROOT / "target" / "release" / "pyro"

WORKLOADS = {
    "fib(26)": """
def fib(n):
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)
print(fib(26))
""",
    "loop_sum(200k)": """
s = 0
for i in range(200000):
    s += i * 3 - (i // 2)
print(s)
""",
    "listcomp(50k)": """
xs = [i * 2 + 1 for i in range(50000) if i % 3 != 0]
print(len(xs), xs[-1])
""",
    "dict_ops(2k)": """
d = {}
for i in range(2000):
    d[i] = i * i
total = 0
for i in range(2000):
    total += d[i]
print(total)
""",
    "dict_ops(50k)": """
d = {}
for i in range(50000):
    d[i] = i * 2
total = 0
for i in range(50000):
    total += d[i]
print(total)
""",
}

RUNS = 3


def time_cmd(cmd, src):
    best_ms = float("inf")
    last_out = ""
    for _ in range(RUNS):
        t0 = time.perf_counter()
        proc = subprocess.run(
            [str(cmd), "-c", src],
            capture_output=True,
            text=True,
            check=True,
        )
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        if elapsed_ms < best_ms:
            best_ms = elapsed_ms
        last_out = proc.stdout.strip()
    return best_ms, last_out


def main():
    if not PYRO.is_file():
        print(f"error: release binary not found at {PYRO}; run cargo build --release", file=sys.stderr)
        return 1

    print(f"{'Workload':<18} {'python3 (ms)':>14} {'pyro (ms)':>12} {'pyro/py':>10} {'parity':>8}")
    print("-" * 66)
    for name, src in WORKLOADS.items():
        py_ms, py_out = time_cmd("python3", src)
        pyro_ms, pyro_out = time_cmd(PYRO, src)
        parity = "ok" if py_out == pyro_out else "DIFF"
        ratio = pyro_ms / py_ms if py_ms > 0 else 0.0
        print(f"{name:<18} {py_ms:>14.1f} {pyro_ms:>12.1f} {ratio:>9.2f}x {parity:>8}")
        if parity != "ok":
            print(f"  python3: {py_out}\n  pyro:     {pyro_out}", file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
