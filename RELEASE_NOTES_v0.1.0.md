# Release Notes - v0.1.0

## Tagging Convention

- **Separate repositories (recommended):** tag `v0.1.0` inside `oxpy` and `v0.1.0` inside `rpy`.
- **Single repository (if `rpy/` is ever tracked inside `oxpy`):** use namespaced tags to avoid collisions:
  - `oxpyc-v0.1.0` for the Stage-1 `.oxp` compiler (`oxpyc/`)
  - `rpy-v0.1.0` for the standalone Python 3 subset bytecode interpreter (`rpy/`)

## oxpyc v0.1.0 (Stage-1 `.oxp` Compiler)

Zero-dependency Rust (edition 2024, `std`-only) compiler translating `.oxp` source files to Rust 2024 and invoking `rustc -O` with source-mapped diagnostics.

### Highlights

- **IR Structural Verifier (`oxpyc/src/ir_verify.rs`):** Validates `IrProgram` invariants prior to codegen (`VER001`-`VER006`), checking unique module `file_id`s, duplicate/empty definitions and parameters, orphan `break`/`continue`, surviving forbidden builtins, and `inferred_mut_bindings` integrity (never overriding explicit immutable `let`).
- **Resolver-First Dynamic Builtin Guard (`oxpyc/src/resolver.rs`):** Rejects `eval`, `exec`, `getattr`, `setattr`, `delattr`, `globals`, and `locals` with `RES001` during resolution, including nested expressions in `const` declarations and quote-aware identifier scans inside f-strings. `VER004` remains defense-in-depth.
- **Circular Import Detection (`oxpyc/src/resolver.rs`):** Tracks `loading_paths` alongside `loaded_paths` so genuine `.oxp` import cycles fail cleanly with `RES010` while diamond imports continue to reuse loaded modules.
- **Opt-In Transitive Build Cache (`.oxpy-cache/` v2, `oxpyc/src/cache.rs`):** Records entry source hash, `--debug` flag, toolchain fingerprint (`CARGO_PKG_VERSION`, `rustc -vV`, `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, and `TARGET`), and canonical paths + source hashes of all directly and transitively imported `.oxp` modules. Rejects legacy v1, corrupt, truncated, and trailing-byte metadata cleanly. Enabled via `--cache` on `build` and `run`.
- **Explicit `RUSTFLAGS` Isolation (`oxpyc/src/driver.rs`):** Ambient `RUSTFLAGS` / `CARGO_ENCODED_RUSTFLAGS` are intentionally not forwarded to the `rustc` subprocess so callers cannot override `--edition=2024`, `--error-format=json`, `--crate-type=bin`, or optimization flags.
- **Differential Benchmark Suite (`benchmarks/run_benchmarks.py`):** Added `dict_ops` (50,000 insert + 50,000 `get` ops) alongside `startup` and `fib_200k` with exact CPython stdout parity.
- **CI Workflow (`.github/workflows/ci.yml`):** Runs ASCII/zero-emoji lint, `oxpyc` tests and release build (`-D warnings`), optional `rpy` tests and release build, and a benchmark smoke check.

### Benchmarks (vs Python 3.14.8, 3 warmup / 20 measured runs)

| Workload | CPython Mean (ms) | oxpy Mean (ms) | Speedup | Parity |
| --- | ---: | ---: | ---: | --- |
| `startup` | 12.064 | 0.959 | 12.58x | exact (`''`) |
| `fib_200k` | 145.032 | 1.534 | 94.54x | exact (`'14200000'`) |
| `dict_ops` | 23.742 | 4.975 | 4.77x | exact (`'2499950000'`) |

### Known Stage-1 Limitations

- Compiles `.oxp` -> Rust 2024 -> `rustc -O`; no Cranelift or LLVM backend yet.
- Intentionally rejects dynamic execution/reflection builtins (`eval`, `exec`, `getattr`, `setattr`, `delattr`, `globals`, `locals`).
- Static typing, ownership/borrow checking (no silent `.clone()`), and exhaustive `match` are enforced directly via Rust.

## rpy v0.1.0 (Standalone Reference Interpreter, Frozen)

Zero-dependency Rust (edition 2024, `std`-only) stack-based bytecode VM executing a practical subset of Python 3.

### Highlights

- Lexer (`INDENT`/`DEDENT`, line joining, f-strings), recursive-descent parser, bytecode compiler, structural verifier (`Chunk::verify()`), and VM with closures/upvalues, `global`/`nonlocal`, comprehensions (`list`/`dict`/`set`), local module imports with caching and cycle detection, `try`/`except`/`finally`/`raise`, `with`/`as`, `*args`/`**kwargs`/keyword-only args, single inheritance with `super()`, decorators, and core built-ins/methods.
- Open-addressing hash-indexed `PyDict`, `PySet`, and immutable hashable `FrozenSet` with canonical FNV-1a numeric aliasing (`True == 1 == 1.0`, `False == 0 == 0.0 == -0.0`) and shrink-on-remove hysteresis.
- Opt-in `.rpybc` v2 binary bytecode cache (`--cache`) tracking canonical paths and source hashes of transitive imports.
- Verified with **26 unit tests** and **10 integration tests** covering **36 differential fixtures** against Python 3.14.8.

### Intentional Divergences

- `set.pop()` uses deterministic FIFO order rather than CPython's arbitrary hash-bucket order (both raise `KeyError` on empty sets).
- Fixed-width `i64` integers, `Rc<RefCell<...>>` without a cycle-collecting GC, `RecursionError` mapped to `RuntimeError`, string traceback sentinel in `__exit__`, and no generators/`async`/C3 MRO/custom `__hash__`.
