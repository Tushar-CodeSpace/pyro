# Release Notes - v0.2.0 (Draft)

This draft summarizes all post-`v0.1.0` changes on `main` through Slice 6.
The frozen `v0.1.0` tags remain untouched:

- `oxpy` `v0.1.0` -> `b212aec`
- `rpy` `v0.1.0` -> `7f5b3cd` (separate standalone repository)

## Highlights

### `.py`-Only CLI and Project Builds

- `.py` is the only user-facing source extension across CLI help text, error hints, examples, and documentation (`SourceKind::Py`). Legacy `.oxp` handling remains quarantined solely as an internal compatibility shim.
- Single-command native builds and execution for both files and multi-file package directories:
  - `oxpy build <entry.py|project_dir> [-o <out_bin>]`
  - `oxpy run <entry.py|project_dir> [--cache] [-- <args...>]`
  - `oxpy check <entry.py|project_dir>`
- Supports `__init__.py` packages, nested modules, relative imports (`from . import ...`, `from ..shared import ...`), and validated `if __name__ == "__main__":` guards (`PAR010`).
- Failed builds never leave partial output binaries behind.
- Structured compatibility reporting (`--compat` / `--fallback`) reports blocking diagnostics across mixed projects without silently falling back to CPython.
- `.oxpy-cache/` v2 tracks `SourceKind`, `BackendKind`, `VERIFIER_CONTRACT_VERSION` (`1`), transitive module hashes, `rustc -vV`, `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, `TARGET`, and `OXPY_TARGET_ISA`.

### Static `.py` Ergonomics and Safety

- `len(x)` returns `int` (`i64`) in `.py` mode; mixing `i64` and `usize` fails with `RES013` before `rustc` runs.
- `dict[K, V]` literals, lookups, writes, and compound updates lower to `HashMap` operations, with `String::from(...)` coercion on `dict[str, V]` string-literal keys for 3-way parity with `oxpy-backend-cranelift` and `python3`.
- Python floor division (`//`) and modulo (`%`) follow Python sign rules across all four sign quadrants.
- **`RES001` deduplication:** `resolve_project` deduplicates identical diagnostics by code, span, and message so `--compat` reports emit each forbidden builtin once per site.
- **Targeted `RES002` stdlib hints:** Missing CPython stdlib imports (`os`, `sys`, `json`, `re`, `pathlib`, etc.) emit actionable hints pointing to static alternatives or `rpy`/`python3`.
- **Static `.py` `math` shim and 2-arg `min`/`max`:**
  - Supports `import math` (with optional alias) and `from math import floor, ceil, trunc, sqrt, fabs` (with optional aliases) when no local `math.py` shadows it. Unsupported `math` symbols fail with `RES002`.
  - Two-argument `min(a, b)` and `max(a, b)` lower to `std::cmp::min` and `std::cmp::max`.
  - **Slice 6 edge-case hardening (`fmt_py_math_call`):**
    - Arguments are evaluated once and widened via `as f64` (exact for integers up to `|x| <= 2^53`).
    - `floor`, `ceil`, and `trunc` panic with `ValueError` on `NaN`, `OverflowError` on `+inf`/`-inf`, and `OverflowError` when the rounded result is outside the exact `i64` range `[-2^63, 2^63)` instead of silently saturating.
    - `sqrt` panics with `ValueError` on negative inputs (including `-inf`) and preserves `NaN`, `+inf`, `+0.0`, and `-0.0`.
    - `fabs` matches Python 3 / IEEE 754 on `NaN`, `+inf`, `-inf`, and `-0.0 -> +0.0`.
    - All guards live in Rust codegen; `VER001`-`VER006` and `VERIFIER_CONTRACT_VERSION` (`1`) remain unchanged.

### `oxpy-rt` (`RUNTIME_ABI_VERSION = 3`) and Cranelift Slices 0-3

- `oxpyc` and `oxpy-rt` remain strictly zero-dependency (`std`-only, Rust edition 2024).
- `oxpy-backend-cranelift` (`0.139.1`) remains isolated in its own crate and is gated in CI by the path-triggered `stage2` job so the default `verify` job stays fast.
- **`oxpy-rt` ABI v3:**
  - Exact Python `//` and `%` integer helpers (`oxpy_rt_floor_div_i64`, `oxpy_rt_mod_i64`) with explicit `ZeroDivisionError` and `i64::MIN // -1` overflow checks.
  - Opaque `OxpyListI64` (`Vec<i64>`), `OxpyDictI64` (`HashMap<i64, i64>`), and `OxpyStrDictI64` (`HashMap<String, i64>`) handles with safe `list_into_vec` and `str_dict_into_map` ownership transfer, explicit `IndexError`/`KeyError` panics, and null-safe `*_free`.
- **Cranelift Slices 1-3:**
  - Pure `i64` arithmetic, comparisons, boolean ops, `if`/`elif`/`else`, and nested `while` loops with `break`/`continue`.
  - Local `list[int]`, `dict[int, int]`, and `dict[str, int]` (string-literal keys via read-only `JITModule` data segments) with free-before-overwrite, clean early-return cleanup, container aliasing rejection, and symmetric return ownership (`emit_frees_except`, `call_i64_list`, `call_str_dict`).
  - 3-way differential parity verified across Stage-2 `oxpy-backend-cranelift`, Stage-1 `oxpyc`, and `python3`.

### Documentation and Examples

- Added beginner-first documentation: `README.md`, `CONTRIBUTING.md`, `docs/getting-started.md`, `docs/language-guide.md`, `docs/diagnostics.md`, and `docs/architecture.md`.
- Added runnable `.py` examples (`examples/hello.py`, `examples/project_demo/`) and quarantined legacy `.oxp` examples under `examples/legacy/`.

## Known Divergences and Limitations

- `class` declarations (`PAR004`) and `is not None` (`PAR001`) are not yet supported in `.py` mode.
- Missing dictionary keys panic rather than raising a catchable `KeyError`.
- `for x in nums:` moves `nums` (use `n: int = len(nums)` before the loop if the length is needed afterward).
- `math.floor`/`ceil`/`trunc` return fixed-width `i64` rather than arbitrary-precision Python integers; values outside `[-2^63, 2^63)` panic with `OverflowError`, and integer arguments above `2^53` lose precision when widened to `f64`.
- Dynamic builtins (`eval`, `exec`, `getattr`, `setattr`, `delattr`, `globals`, `locals`) and monkey-patching remain intentionally forbidden (`RES001`, `RES011`).
