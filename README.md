# pyro

Compile typed Python (`.py`) files and multi-file projects into fast, standalone native executables with zero Python runtime required, alongside a bundled dynamic Python 3 bytecode interpreter (`tools/pyro-interp`) for scripts outside the static subset.

`pyro` uses a strict, zero-dependency Stage-1 compiler (`pyroc`) that translates a statically checkable subset of `.py` code to Rust (edition 2024), verifies IR invariants before lowering, invokes `rustc`, and maps diagnostics back to exact `.py` lines and columns.

## Repository Layout

```text
pyroc/                  Stage-1 compiler crate (std-only; binary built at pyroc/target/release/pyro)
pyro-rt/                C-ABI runtime helpers for Stage-2 backends (std-only, RUNTIME_ABI_VERSION = 3)
pyro-backend-cranelift/ Isolated Cranelift 0.139.1 JIT backend (slices 0-3 and 8)
tools/pyro-interp/      Bundled dynamic Python 3 subset bytecode interpreter (std-only)
benchmarks/             Differential benchmarks comparing CPython vs compiled binaries
examples/               Runnable .py examples (legacy .oxp fixtures quarantined under examples/legacy/)
docs/                   Beginner-first guides, diagnostics reference, and architecture docs
```

## Why pyro

- **Single command, native binary:** `pyro build app.py -o app` or `pyro run app.py`.
- **No runtime dependency:** Compiled binaries execute directly with no CPython interpreter installed.
- **Honest static guarantees:** Dynamic escape hatches (`eval`, `exec`, `getattr`, monkey-patching, untyped parameters) fail loudly before codegen with actionable line/column spans.
- **Zero-dependency core:** `pyroc`, `pyro-rt`, and `tools/pyro-interp` all compile with Rust `std` only.
- **Single-repo dynamic companion:** Run dynamic scripts outside the static subset with `python3` or the bundled `tools/pyro-interp` interpreter.

## Install and Build

### One-Command Install (Recommended)

```bash
curl -fsSL https://raw.githubusercontent.com/Tushar-CodeSpace/pyro/main/install.sh | bash
```

This single command installs or upgrades both `pyro` and `pyro-interp` automatically:

- On Debian/Ubuntu, it uses the signed `apt` repository when published (so future updates work with `sudo apt update && sudo apt upgrade pyro`), falling back to the latest GitHub Release `.deb`.
- Otherwise (or with `PYRO_FROM_SRC=1`), it clones/updates `~/.local/share/pyro`, builds release binaries, and symlinks them into `~/.local/bin`.

### Manual Build from Source

Requirements: Rust toolchain (edition 2024, `rustc` on `PATH`) and `python3` (for running benchmarks or dynamic scripts outside the static subset).

```bash
cargo build --manifest-path pyroc/Cargo.toml --release
cargo build --manifest-path tools/pyro-interp/Cargo.toml --release
```

The Stage-1 compiler binary is emitted at `pyroc/target/release/pyro`, and the companion interpreter binary is emitted at `tools/pyro-interp/target/release/pyro-interp`. Add both directories to your `PATH` (or invoke them directly).

```bash
pyro --version
./tools/pyro-interp/target/release/pyro-interp --version
```

### Install and Upgrade with `apt` (Debian/Ubuntu)

Build and install locally as a `.deb` package right away:

```bash
bash scripts/build-deb.sh
bash scripts/install-apt.sh --local dist/pyro_*.deb
```

Once the `gh-pages` APT repository is published (via `.github/workflows/apt-release.yml` with `APT_GPG_PRIVATE_KEY` configured), users can install and upgrade with standard `apt`:

```bash
# One-time setup and install
bash scripts/install-apt.sh

# Update and upgrade later
sudo apt update && sudo apt upgrade pyro
```

Note: `.deb` packages declare `Depends: libc6` and `Recommends: rustc` so `rustup` users do not get forced onto a separate distro `rustc`. Install Rust via `rustup` or `sudo apt install rustc` to compile `.py` files with `pyro`.

## Quick Start

Compile and run a single `.py` file:

```bash
pyro build examples/hello.py -o hello
./hello

pyro run examples/hello.py --cache
```

Compile and run a multi-file Python project directory:

```bash
pyro build examples/project_demo -o project_demo_bin
./project_demo_bin

pyro run examples/project_demo --cache
```

Check a file or project without running it:

```bash
pyro check examples/project_demo
pyro check path/to/mixed_project --compat
```

Run a dynamic Python script with the bundled `pyro-interp` interpreter:

```bash
./tools/pyro-interp/target/release/pyro-interp script.py
```

## Benchmarks

Measured with `python3 benchmarks/run_benchmarks.py` (3 warmup runs, 20 measured runs, exact stdout parity verified on every workload against system `python3`):

| Workload | CPython Mean (ms) | pyro Mean (ms) | CPython p99 (ms) | pyro p99 (ms) | Speedup | Peak RSS (KB) CPython / pyro | Output Parity |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | :--- |
| `startup` | 12.773 | 1.026 | 14.767 | 1.524 | 12.45x | 9708 / 2436 | `''` (exact) |
| `fib_200k` | 144.843 | 1.282 | 150.045 | 1.780 | 112.98x | 9836 / 2440 | `'14200000'` (exact) |
| `dict_ops` | 23.971 | 4.954 | 24.902 | 5.584 | 4.84x | 16416 / 4164 | `'2499950000'` (exact) |
| `frame_parse` | 31.367 | 3.723 | 38.013 | 4.497 | 8.43x | 9960 / 2316 | `'147318312'` (exact) |
| `workers` | 25.908 | 1.630 | 27.123 | 2.135 | 15.89x | 9964 / 2328 | `'54937533'` (exact) |

## Documentation

- [Getting Started](docs/getting-started.md) - First executable, multi-file packages, and `--compat` / `--fallback` walkthrough.
- [APT & `.deb` Packaging](docs/apt-packaging.md) - Installing, updating, upgrading with `sudo apt`, and maintainer APT repo setup.
- [Language Guide](docs/language-guide.md) - Supported `.py` subset, type rules, `len()` and `dict` semantics, math shims, and known divergences.
- [Diagnostics Reference](docs/diagnostics.md) - Actionable explanations for `PAR010`, `RES001`-`RES013`, and `VER001`-`VER006`.
- [Architecture](docs/architecture.md) - Overview of `pyroc`, `pyro-rt`, `pyro-backend-cranelift`, `tools/pyro-interp`, and `.pyro-cache/` v2.
- [Contributing](CONTRIBUTING.md) - Test commands, ASCII/zero-emoji policy, PR workflow, and tag rules.
