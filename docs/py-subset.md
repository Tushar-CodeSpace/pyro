# Oxpy `.py` Project & Static Subset Guide

`.py` is the only user-facing source extension in `oxpy`. Both single `.py` files and multi-file Python project directories can be checked, built into standalone native executables, and run with `.oxpy-cache/` v2 transitive caching.

*(Internally, `SourceKind::Oxp` remains strictly as a non-user-facing legacy shim for existing internal benchmark/example fixtures and is not advertised in CLI usage or error hints.)*

## CLI Workflows

```bash
oxpy build app.py -o app          # Compile single .py file to standalone binary
oxpy build app.py                 # Default output: ./app
oxpy build my_project             # Resolve main.py/__main__.py/app.py/src/main.py -> ./my_project
oxpy run my_project --cache       # Transitive v2 cached compile and run
oxpy run app.py -- <args...>      # Pass arguments to compiled binary
oxpy check my_project             # Resolve, verify IR, and type-check without running
oxpy check my_project --compat    # Emit structured compatibility report on dynamic blockers
```

## Project & Package Resolution

- Project directory entrypoints are probed in order: `main.py`, `__main__.py`, `app.py`, `src/main.py`.
- Supported imports:
  - Local modules: `import helper`, `from helper import fn_name`
  - Package `__init__.py`: `from pkg import fn_name`, `import pkg`
  - Nested modules: `from pkg.sub import fn_name`
  - Relative imports: `from . import helper`, `from .pkg import fn_name`, `from ..shared import fn_name`
- Circular imports across modules or packages fail loudly with `RES010`.
- Every resolved `.py` file (including `__init__.py`) is recorded by canonical path and content hash in `.oxpy-cache/` v2 metadata so edits invalidate stale binaries immediately.

## Support Matrix: Strict Native vs. Compat vs. Rejected

| Feature | Strict Native (Default) | `--compat` / `--fallback` | Notes |
| :--- | :--- | :--- | :--- |
| Single `.py` & project dirs | Supported | Supported | Standalone native executable; default output `./<stem>` or `./<dir_name>` |
| `if __name__ == "__main__":` | Supported (restricted) | Same | Body may contain only `main()` or `pass`; else `PAR010` |
| Typed functions | Supported | Same | Non-`self` parameters require static annotations; else `RES012` |
| Packages & relative imports | Supported | Same | `.py` modules, `__init__.py`, `from . import ...`, `from .pkg import ...` (`RES010` cycles) |
| Control flow & containers | Supported | Same | `if`/`elif`/`else`, `for`, `while`, `match`/`case`, `list[T]`, `dict[K, V]` read/write/`op=`, `f"..."` |
| `len(x)` & integer arithmetic | Supported | Same | `len(x)` returns `i64` in `.py` mode; Python floor-div (`//`) and modulo (`%`) sign rules |
| `int` vs `usize` mix (e.g. `.len()`) | Rejected (`RES013`) | Structured report | Caught before `rustc` runs; no partial binary |
| `eval`, `exec`, `getattr`, `setattr`, `delattr`, `globals`, `locals` | Rejected (`RES001` / `VER004`) | Structured report | Lists exact `file:line:col`, suggests `rpy` or `python3`, writes no binary |
| `__import__`, `vars`, `dir`, `compile`, `breakpoint`, monkey-patching | Rejected (`RES011` / `VER004`) | Structured report | Lists exact `file:line:col`, suggests `rpy` or `python3`, writes no binary |
| `class`, `is not None`, C-API extensions | Rejected (`PAR004` / `PAR001`) | Structured report | Never silently falls back to CPython |

## Known Divergences from CPython and `rpy`

- **Missing dict key:** `d[k]` and `d[k] += v` panic with a Rust error message when `k` is absent; there is no catchable `KeyError` unwinding yet.
- **Move semantics in `for` loops:** `for x in nums:` consumes `nums` following Rust ownership rules, so reading `len(nums)` after iterating fails with `E0382`. Compute lengths before the loop or borrow explicitly.
- **Unsupported syntax:** `class` declarations (`PAR004`), `is not None` identity checks (`PAR001`), and CPython C-API extensions.
- **No silent CPython fallback:** `--compat` / `--fallback` always reports every blocking diagnostic with exact `file:line:col` spans and guidance to use `rpy` or `python3`, never silently executing dynamic code or emitting a partial binary.
- **Frozen `rpy` v0.1.0 differences:** Standalone `rpy` v0.1.0 (`/home/snyder/ideas/rpy`, `7f5b3cd`) executes dynamic Python 3 bytecode (including runtime exceptions and untyped functions), but does not parse parameter type annotations or `match`/`case`.

## CI & External `rpy` Parity

- `oxpy` CI (`.github/workflows/ci.yml`) runs ASCII/zero-emoji lint, `oxpyc` `cargo test` and `cargo build --release` under `RUSTFLAGS="-D warnings"`, and the `benchmarks/run_benchmarks.py` smoke check.
- Run standalone `rpy` regression tests locally with:

```bash
RUSTFLAGS="-D warnings" cargo test --manifest-path /home/snyder/ideas/rpy/Cargo.toml --quiet
```

- See [stage2-backend-plan.md](stage2-backend-plan.md) for the `oxpy-rt` and `oxpy-backend-cranelift` integration contract.
