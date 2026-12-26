# Oxpy (`.py` Static Native Compiler)

Oxpy is a two-stage compiler ecosystem that turns a statically checkable subset of `.py` files and multi-file Python projects into standalone native executables with zero runtime dependencies.

- **Stage 1 (`oxpyc/`):** Compiles typed `.py` files and project directories to Rust (edition 2024) via a zero-dependency (`std`-only) compiler, verifies IR invariants (`VER001`-`VER006`), invokes `rustc`, and remaps diagnostics back to exact `.py` lines and columns without leaking generated paths.
- **Runtime ABI (`oxpy-rt/`):** Minimal `std`-only C-ABI helpers (`oxpy_rt_floor_div_i64`, `oxpy_rt_mod_i64`) matching Python sign semantics across all quadrants.
- **Stage 2 slice-0 (`oxpy-backend-cranelift/`):** Isolated Cranelift `0.139.1` JIT lowering backend consuming `oxpyc`'s crate-root contract.

## Layout

- `oxpyc/` - Zero-dependency Stage-1 compiler binary (`oxpy`) and shared contract library.
- `oxpy-rt/` - Zero-dependency C-ABI runtime helpers for Stage-2 backends.
- `oxpy-backend-cranelift/` - Minimal Cranelift JIT lowering slice for pure `i64` arithmetic and branching.
- `docs/py-subset.md` - `.py` project compilation guide, support matrix, strict vs. `--compat` boundary, and known divergences.
- `docs/stage2-backend-plan.md` - Shared Stage-2 contract surface.
- `benchmarks/` - Differential benchmarks comparing CPython against native compiled executables.
- `tests/compiler_tests.rs` - End-to-end compiler, project, cache, and diagnostic tests.
- `examples/`, `stdlib-oxp/` - Internal legacy compatibility fixtures (non-user-facing; user CLI accepts `.py` files and project directories).

## Build and Test

```bash
RUSTFLAGS="-D warnings" cargo test --manifest-path oxpyc/Cargo.toml
RUSTFLAGS="-D warnings" cargo build --manifest-path oxpyc/Cargo.toml --release
RUSTFLAGS="-D warnings" cargo test --manifest-path oxpy-rt/Cargo.toml
RUSTFLAGS="-D warnings" cargo test --manifest-path oxpy-backend-cranelift/Cargo.toml
```

## CLI Usage

```bash
oxpy build <entry.py|project_dir> [-o <out>] [--emit-rs] [--keep-rs] [--debug] [--cache] [--compat]
oxpy run   <entry.py|project_dir> [-o <out>] [--emit-rs] [--keep-rs] [--debug] [--cache] [--compat] [-- <args>...]
oxpy check <entry.py|project_dir> [--emit-rs] [--keep-rs] [--compat]
oxpy fmt   <file-or-dir>... [--check]
```

Passing a project directory resolves `main.py`, `__main__.py`, `app.py`, or `src/main.py` automatically and defaults the output binary name to `./<dir_name>` when `-o` is omitted. On any error, partial output binaries are removed.
