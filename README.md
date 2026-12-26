# Oxpy

Compile typed Python (`.py`) files and multi-file projects into fast, standalone native executables with zero Python runtime required.

Oxpy uses a strict, zero-dependency Stage-1 compiler (`oxpyc`) that translates a statically checkable subset of `.py` code to Rust (edition 2024), verifies IR invariants before lowering, invokes `rustc`, and maps diagnostics back to exact `.py` lines and columns.

## Why Oxpy

- **Single command, native binary:** `oxpy build app.py -o app` or `oxpy run app.py`.
- **No runtime dependency:** Compiled binaries execute directly with no CPython interpreter installed.
- **Honest static guarantees:** Dynamic escape hatches (`eval`, `exec`, `getattr`, monkey-patching, untyped parameters) fail loudly before codegen with actionable line/column spans.
- **Zero-dependency core:** Both `oxpyc` and `oxpy-rt` compile with Rust `std` only.

## Install and Build

Requirements: Rust toolchain (edition 2024, `rustc` on `PATH`) and `python3` (for running benchmarks or dynamic scripts outside the static subset).

```bash
cargo build --manifest-path oxpyc/Cargo.toml --release
./oxpyc/target/release/oxpy --version
```

Optional: add `oxpyc/target/release` to your `PATH` (or alias `oxpy`).

## Quick Start

Compile and run a single `.py` file:

```bash
oxpy build examples/hello.py -o hello
./hello

oxpy run examples/hello.py --cache
```

Compile and run a multi-file Python project directory:

```bash
oxpy build examples/project_demo -o project_demo_bin
./project_demo_bin

oxpy run examples/project_demo --cache
```

Check a file or project without running it:

```bash
oxpy check examples/project_demo
oxpy check path/to/mixed_project --compat
```

## Benchmarks

Measured with `python3 benchmarks/run_benchmarks.py` (3 warmup runs, 20 measured runs, exact stdout parity verified on every workload against system `python3`):

| Workload | CPython Mean (ms) | Oxpy Mean (ms) | CPython p99 (ms) | Oxpy p99 (ms) | Speedup | Peak RSS (KB) CPython / Oxpy | Output Parity |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | :--- |
| `startup` | 12.773 | 1.026 | 14.767 | 1.524 | 12.45x | 9708 / 2436 | `''` (exact) |
| `fib_200k` | 144.843 | 1.282 | 150.045 | 1.780 | 112.98x | 9836 / 2440 | `'14200000'` (exact) |
| `dict_ops` | 23.971 | 4.954 | 24.902 | 5.584 | 4.84x | 16416 / 4164 | `'2499950000'` (exact) |
| `frame_parse` | 31.367 | 3.723 | 38.013 | 4.497 | 8.43x | 9960 / 2316 | `'147318312'` (exact) |
| `workers` | 25.908 | 1.630 | 27.123 | 2.135 | 15.89x | 9964 / 2328 | `'54937533'` (exact) |

## Documentation

- [Getting Started](docs/getting-started.md) - First executable, multi-file packages, and `--compat` / `--fallback` walkthrough.
- [Language Guide](docs/language-guide.md) - Supported `.py` subset, type rules, `len()` and `dict` semantics, and known divergences.
- [Diagnostics Reference](docs/diagnostics.md) - Actionable explanations for `PAR010`, `RES001`-`RES013`, and `VER001`-`VER006`.
- [Architecture](docs/architecture.md) - Overview of `oxpyc`, `oxpy-rt`, `oxpy-backend-cranelift`, and `.oxpy-cache/` v2.
- [Contributing](CONTRIBUTING.md) - Test commands, ASCII/zero-emoji policy, PR workflow, and tag rules.

For dynamic Python scripts outside the static subset, run them with `python3` or the standalone `rpy` bytecode interpreter (`v0.1.0` at `7f5b3cd`).
