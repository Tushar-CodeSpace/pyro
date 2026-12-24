# Oxpy (`.oxp`)

Oxpy is a Python-syntax, Rust-semantics compiled language.

Stage 1 compiles `.oxp` source files to Rust (edition 2024) via a zero-dependency
compiler (`oxpyc`, pure Rust `std`), invokes `rustc --edition=2024 -O --error-format=json`,
and remaps diagnostics back to `.oxp` lines and columns without leaking generated
Rust file paths.

## Repository Layout

- `oxpyc/` - Stage-1 compiler (`std`-only, zero external crates).
- `stdlib-oxp/` - Standard library modules written in `.oxp`.
- `examples/` - Runnable `.oxp` example programs (`hello.oxp`, `frame.oxp`, `traits.oxp`).
- `benchmarks/` - Differential benchmark harness comparing CPython vs. compiled Oxpy binaries.
- `tests/compiler_tests.rs` - End-to-end compiler, semantic rejection, formatter, and source-map tests.
- `vendor/cpython/` - Upstream CPython source (pinned git submodule at commit `3d3fe01`) for reference and differential benchmarking.

## Language Highlights (Stage 1)

- Significant indentation (`INDENT` / `DEDENT`, 4-space canonical style)
- Immutable-by-default bindings with compile-time mutability inference for implicit assignments
- Explicit `let` / `let mut` bindings for strict Rust-checked mutability
- `struct`, `enum`, `trait`, `impl`, and exhaustive `match`
- Sum error/option types: `T or E` (`Result<T, E>`), `T?` (`Option<T>`), and postfix `?` propagation
- Honest semantics: `eval`, `exec`, `getattr`, `setattr`, `delattr`, `globals`, and `locals` are rejected at compile time in `resolver.rs`
- No silent `.clone()` insertion on buffers to hide ownership or borrow errors

## Quick Start

Build the compiler:

```bash
cd oxpyc && cargo build --release
```

Run tests:

```bash
cd oxpyc && cargo test
```

Format check:

```bash
./oxpyc/target/release/oxpy fmt --check examples stdlib-oxp
```

Compile and run examples:

```bash
./oxpyc/target/release/oxpy run examples/hello.oxp
./oxpyc/target/release/oxpy run examples/frame.oxp
./oxpyc/target/release/oxpy run examples/traits.oxp
```

Run differential benchmarks:

```bash
./benchmarks/run_benchmarks.sh
```

## CLI Usage

```text
oxpy build <file.oxp> [-o <out>] [--emit-rs] [--keep-rs] [--debug]
oxpy run <file.oxp> [-o <out>] [--emit-rs] [--keep-rs] [--debug] [-- <args>...]
oxpy check <file.oxp> [--emit-rs] [--keep-rs]
oxpy fmt <file-or-dir>... [--check]
```

## Third-Party License Attribution

### CPython (`vendor/cpython/`)

This repository includes upstream CPython as a pinned git submodule at
`vendor/cpython/` (commit `3d3fe01`, from `https://github.com/python/cpython.git`)
solely for language reference and differential benchmarking.

CPython is licensed under the **Python Software Foundation License Version 2
(PSF-2.0)** and the accompanying third-party licenses listed in
[`vendor/cpython/LICENSE`](vendor/cpython/LICENSE). Copyright (c) Python Software
Foundation. All rights reserved. Oxpy does not link against or redistribute
CPython binaries in compiled `.oxp` executables.

## Stage-2 (Cranelift / LLVM) Entry Criteria

1. Full Stage-1 test suite passing cleanly with zero `todo!()` stubs in core compiler paths.
2. Self-consistent source-map remapping for `E0308`, `E0382`, `E0384`, `E0499`, `E0502`, `E0004`, `E0596`, and `dead_code` with zero leaked temporary paths.
3. Differential benchmark suite green across startup, RSS, throughput, and p99 latency.
4. Stable typed HIR/MIR contract separating type checking and borrow checking from code generation.
5. Complete `.oxp` module/package resolution and deterministic incremental build cache.
