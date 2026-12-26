# Oxpy `.py` Static Subset Guide

`oxpyc` compiles a restricted, statically checkable subset of `.py` files directly to native executables via Rust (edition 2024) with zero runtime dependencies. Inputs are tagged with `SourceKind::Py` (distinct from `SourceKind::Oxp`) so `.oxpy-cache/` v2 entries never collide across syntax modes.

## CLI Workflows

```bash
oxpy build app.py -o app          # Compile standalone native binary
oxpy build app.py                 # Default output: ./app
oxpy run app.py --cache           # Cached compile and run
oxpy run app.py -- <args...>      # Pass arguments to compiled binary
oxpy check app.py                 # Resolve, verify IR, and type-check without running
```

## Supported `.py` Subset

| Feature | Status | Notes |
| :--- | :--- | :--- |
| Entrypoints | Supported | Direct `def main():` or `if __name__ == "__main__":` containing only `main()` or `pass` |
| Typed functions | Supported | `def f(x: int) -> int:`; all non-`self` parameters must carry static type annotations |
| Local imports | Supported | `import mod` and `from mod import sym` across sibling `.py` and `.oxp` files (`RES010` rejects cycles) |
| Control flow | Supported | `if`/`elif`/`else`, `for`, `while`, `match`/`case`, `break`, `continue`, `return`, `pass` |
| Containers | Supported | `list[T]`, `dict[K, V]` literals, subscript read (`d[k]`), subscript write (`d[k] = v`), compound update (`d[k] += v`) |
| `len(x)` | Supported | Lowers to `i64` in `.py` mode so `len(x)` interops directly with `int` arithmetic, comparisons, and `while`/`range` bounds |
| Strings | Supported | Basic `f"..."` interpolation, `print(...)` |

## Static Diagnostics

| Code | Stage | Meaning |
| :--- | :--- | :--- |
| `PAR010` | Parser | Top-level `if` other than `if __name__ == "__main__":` or unsupported statements inside the guard |
| `RES001` | Resolver | Forbidden dynamic builtin (`eval`, `exec`, `getattr`, `setattr`, `delattr`, `globals`, `locals`); suggests `rpy` or `python3` |
| `RES010` | Resolver | Circular local module import |
| `RES011` | Resolver | Forbidden dynamic Python helper calls (`__import__`, `vars`, `dir`, `compile`, `breakpoint`) or monkey-patching imported modules/types; suggests `rpy` or `python3` |
| `RES012` | Resolver | Untyped non-`self` parameter in `.py` mode |
| `RES013` | Resolver | `int` (`i64`) vs `usize` mismatch in `.py` mode (for example mixing `.len()` with `int` or `len(x)` with `: usize`) |
| `VER001`-`VER006` | IR Verifier | Structural invariants on module IDs, duplicates, orphan `break`/`continue`, surviving forbidden builtins/helpers, and mutability inference |

On compilation failure, `oxpy build` removes any partial output binary (`RES`/`VER` failures never write one).

## Known Divergences from CPython and `rpy`

- **Missing dict key:** `d[k]` and `d[k] += v` panic with a Rust error message when `k` is absent; there is no catchable `KeyError` exception unwinding yet.
- **Move semantics in `for` loops:** `for x in nums:` consumes `nums` following Rust ownership rules, so reading `len(nums)` after iterating fails with `E0382`. Compute lengths before the loop or borrow explicitly.
- **Unsupported syntax:** `class` declarations (`PAR004`; use `struct` + `impl` in `.oxp`) and `is not None` identity checks (`PAR001`).
- **Frozen `rpy` v0.1.0 differences:** Standalone `rpy` v0.1.0 executes dynamic Python 3 bytecode (including `eval`-free runtime exceptions and untyped functions), but does not parse parameter type annotations or `match`/`case`. Use `rpy` or `python3` for dynamic scripts that fall outside `oxpyc`'s static subset.
- **Integer width rule:** `len(x)` returns `int` (`i64`) in `.py` mode, whereas calling the Rust method `.len()` directly returns `usize`. Mixing the two (including `len(nums) == nums.len()`, `1 + nums.len()`, `n: int = nums.len()`, `n: usize = len(nums)`, or returning `nums.len()` from `-> int`) triggers `RES013` before `rustc` runs.
- **Entrypoint guard rule:** Only `if __name__ == "__main__":` with `main()` or `pass` is permitted at module top level. Top-level `if True:`, assignments like `x = 1`, `print(...)`, or calls to functions other than `main()` fail with `PAR010` and write no partial binary.
- **Dict subscripts in f-strings:** Integer-keyed dict lookups such as `f"{counts[0]}"` and `f"{counts[k]}"` lower cleanly via the active emitter scope (preserving `dict_vars` inside f-string parsing).

## CI & External `rpy` Parity

- `oxpy` CI (`.github/workflows/ci.yml`) runs ASCII/zero-emoji lint, `oxpyc` `cargo test` and `cargo build --release` under `RUSTFLAGS="-D warnings"`, and the `benchmarks/run_benchmarks.py` smoke check (warmup `1`, runs `3`).
- Because `rpy` v0.1.0 (`7f5b3cd`) lives in its own standalone repository, `oxpy` CI logs `rpy/ not present in this checkout; skipping.` Run `rpy` regression checks locally with:

```bash
RUSTFLAGS="-D warnings" cargo test --manifest-path /home/snyder/ideas/rpy/Cargo.toml --quiet
```

## Promotion History

- Stage-2 contract, benchmarks, `.py` frontend, `RES013`, and this guide merged to `main` via PR #1 (`aaa2d09`, CI run `51988453738`), leaving `v0.1.0` pinned at `b212aec` and standalone `rpy` at `7f5b3cd`.
- See [stage2-backend-plan.md](stage2-backend-plan.md) for the shared contract surface exported to future Stage-2 backends.
