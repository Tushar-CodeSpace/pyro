# Architecture

Oxpy separates its zero-dependency Stage-1 compiler, minimal C-ABI runtime helpers, and experimental Stage-2 Cranelift backend into independent crates so the default compiler stays fast and dependency-free.

## Crate Layout

```text
oxpyc/                  Stage-1 compiler (binary `oxpy` + contract library, std-only)
oxpy-rt/                C-ABI runtime helpers for Stage-2 backends (std-only)
oxpy-backend-cranelift/ Slice-0 Cranelift 0.139.1 JIT backend
```

### `oxpyc` (Stage 1)

`oxpyc/Cargo.toml` has zero external dependencies (`std` only, Rust edition 2024). Pipeline:

1. **Entrypoint resolution (`driver.rs`):** Accepts a `.py` file or project directory (`main.py`, `__main__.py`, `app.py`, `src/main.py`).
2. **Lexing & parsing (`lexer.rs`, `parser.rs`, `ast.rs`):** Produces AST with `SourceMap` spans, relative import levels, and restricted `__main__` guards (`PAR010`).
3. **Resolution & safety checks (`resolver.rs`):** Resolves local `.py` modules, `__init__.py` packages, and relative imports; enforces `RES001`, `RES010`-`RES013`; infers mutability for implicit bindings.
4. **Structural verification (`ir_verify.rs`):** Hard pre-lowering gate enforcing `VER001`-`VER006` (`VERIFIER_CONTRACT_VERSION = 1`).
5. **Code generation & `rustc` invocation (`codegen_rust.rs`, `driver.rs`):** Emits Rust (edition 2024), tracks scoped dict variables for `HashMap` subscripting, applies Python `len()`/`//`/`%` rules in `.py` mode, invokes `rustc --error-format=json`, and remaps diagnostics back to source coordinates.

Crate-root re-exports for Stage-2 backends (`oxpyc/src/lib.rs`):

- `SourceKind` (`Py` for user-facing CLI; `Oxp` retained strictly as an internal legacy shim)
- `BackendKind` (`RustcStage1`, `CraneliftStage2`)
- `CACHE_FORMAT_VERSION` (`2`)
- `VERIFIER_CONTRACT_VERSION` (`1`)
- `toolchain_fingerprint_with_backend`, `toolchain_fingerprint_with_source_kind`, `toolchain_fingerprint_for_source`
- `verify_program`, `SourceMap`

Ambient `RUSTFLAGS` and `CARGO_ENCODED_RUSTFLAGS` are intentionally not forwarded to `rustc` inside `driver.rs` so callers cannot override `--edition=2024` or `--error-format=json`. They remain folded into the cache fingerprint for invalidation.

### `oxpy-rt`

`oxpy-rt/Cargo.toml` is strictly `std`-only. It separates unwinding Rust functions (`floor_div_i64`, `mod_i64`) from strict C-ABI wrappers (`oxpy_rt_floor_div_i64`, `oxpy_rt_mod_i64`, `RUNTIME_ABI_VERSION = 1`). All four sign quadrants, zero-divisor panics (`ZeroDivisionError`), and `i64::MIN / -1` (`OverflowError` for `//`, `0` for `%`) are covered by unit tests.

### `oxpy-backend-cranelift`

Isolated Cranelift `0.139.1` JIT backend implementing slice-0 lowering:

- Consumes `oxpyc`'s crate-root contract and enforces `oxpyc::verify_program(&ir)` before emitting IR.
- Links `oxpy_rt_floor_div_i64` and `oxpy_rt_mod_i64` into `JITBuilder`.
- Lowers pure `i64` functions (0..=2 args, literals, locals, `=`/`+=`/`-=`/`*=`/`/=`/`%=`, `+`/`-`/`*`/`//`/`%`, comparisons, `and`/`or`/`not`, `if`/`elif`/`else`, conditional expressions, `return`, `pass`).
- Verified by 3-way differential parity tests against Stage-1 `oxpyc` and `python3`.

## `.oxpy-cache/` v2 Wire Format

Opt-in via `--cache`. Metadata files use magic `OXPYBC\0` and `CACHE_FORMAT_VERSION = 2`:

- Entry file content hash (FNV-1a 64-bit)
- Toolchain fingerprint covering `oxpyc` version, `VERIFIER_CONTRACT_VERSION`, `BackendKind`, `SourceKind`, `rustc -vV`, `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, `TARGET`, and `OXPY_TARGET_ISA`
- Debug/release mode flag
- Canonical paths and content hashes for all transitively imported `.py` modules and package `__init__.py` files

Truncated, corrupted, mismatched, or stale entries are rejected and rebuilt cleanly.

## Related Repository: `rpy`

The dynamic Python 3 bytecode interpreter `rpy` (`v0.1.0` at `7f5b3cd`) lives in a separate repository (`/home/snyder/ideas/rpy`). It handles untyped dynamic Python scripts outside `oxpyc`'s static subset and is tested independently.
