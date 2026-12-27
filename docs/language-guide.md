# Language Guide (`.py` Static Subset)

`.py` is the only user-facing source extension in `pyro`. This guide describes what compiles in strict native mode, how key semantics match Python 3, and where `pyro` intentionally diverges.

## Entrypoints

Three top-level entrypoint styles are accepted:

- Bare top-level script statements (automatically compiled as `main()`; semicolons `;` are supported as statement terminators/separators)
- Direct `def main():`
- Standard Python guard `if __name__ == "__main__":` containing only `main()` or `pass` (blank lines are allowed)

Mixing top-level statements with an explicit `def main():` fails with `PAR011`. Any other top-level `if` statement or imperative guard body fails with `PAR010`.

## Type Hints

- Every non-`self` function parameter must carry a static type annotation (`RES012`).
- Built-in scalar types: `int` (`i64`), `float` (`f64`), `bool`, `str`, `None`.
- Container annotations: `list[T]`, `dict[K, V]`, `set[T]` (capitalized aliases `List`, `Dict`, `Map`, `Set` are also recognized).
- Local bindings are inferred as mutable when reassigned or mutated via subscripting, while explicit immutable bindings remain protected.

## Control Flow and Expressions

- `if` / `elif` / `else`
- `for` loops, `while` loops, `break`, `continue`, `pass`, `return`
- `match` / `case` (must be exhaustive)
- Conditional expressions (`a if cond else b`)
- Basic f-strings (`f"value={x}"`, including integer-keyed dict subscripts such as `f"{counts[0]}"`)
- Python floor division (`//`) and modulo (`%`) follow Python sign rules across all four sign quadrants in `.py` mode.

## Containers and `len()`

- **Lists (`list[T]`):** indexing `nums[i]` lowers to `Vec` indexing (`usize`).
- **Dicts (`dict[K, V]`):** literals (`{0: 10, 1: 20}`, `{"ok": 0, "warn": 0}`, or `{}`), subscript read (`d[k]`), subscript write (`d[k] = v`), and compound subscript update (`d[k] += v`) lower to `HashMap` operations when the target is tracked as a dict. In `.py` mode, string literal keys on `dict[str, V]` are coerced with `String::from(...)` on literal init and write, matching `pyro-backend-cranelift` and `python3`.
- **`len(x)` width rule:** In `.py` mode, `len(x)` returns `int` (`i64`), so `len(nums) + 1`, `i < len(counts)`, and `n: int = len(nums)` work without casts. Calling the Rust method `.len()` directly returns `usize`. Mixing `i64` and `usize` in annotations, assignments, binary operators, comparisons, or `return` statements triggers `RES013` before `rustc` runs.

## Imports and Packages

Supported import forms:

- Local modules: `import helper`, `from helper import fn_name`
- Packages (`__init__.py`): `import pkg`, `from pkg import fn_name`
- Nested modules: `from pkg.sub import fn_name`
- Relative imports: `from . import helper`, `from .pkg import fn_name`, `from ..shared import fn_name`

Circular imports across modules or packages fail with `RES010`.

## Built-In Static Shims (`.py` Mode)

- **`math` subset:** `import math` (or `import math as m`) and `from math import ...` lower directly to Rust float/int intrinsics with zero CPython fallback. Unsupported `math` symbols fail with `RES002`.
  - **Edge-case contract:** Arguments are evaluated once and widened via `as f64` (exact for integers with `|x| <= 2^53`; larger `int` values may lose precision). `VER001`-`VER006` rules are unchanged because these guards live in Rust codegen.
  - `floor`, `ceil`, `trunc`: return `int` (`i64`) within `[-2^63, 2^63)`. Panics with `ValueError` on `NaN`, `OverflowError` on `+inf`/`-inf`, and `OverflowError` when the rounded value falls outside `[-2^63, 2^63)` (avoiding Rust's silent saturating `f64 as i64` cast).
  - `sqrt`: panics with `ValueError` on negative inputs (including `-inf`), and preserves `NaN`, `+inf`, `+0.0`, and `-0.0` per IEEE 754 / Python 3.
  - `fabs`: lowers to `f64::abs`, matching Python 3 on `NaN`, `+inf`, `-inf`, and `-0.0 -> +0.0`.
  - Additional 1-arg/2-arg functions (`sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `sinh`, `cosh`, `tanh`, `exp`, `log`, `log2`, `log10`, `degrees`, `radians`, `isnan`, `isinf`, `isfinite`, `pow`, `atan2`, `hypot`) and constants (`pi`, `e`, `tau`, `inf`, `nan`) lower directly to Rust `f64` intrinsics and constants.
- **`sys` subset:** `import sys` and `from sys import exit, argv, platform` lower directly to `std::process::exit`, `std::env::args().collect::<Vec<String>>()`, and Python-normalized `std::env::consts::OS`. Unsupported `sys` symbols fail with `RES002`.
- **Two-argument `min(a, b)` / `max(a, b)`:** Lower directly to `std::cmp::min` / `std::cmp::max`.
- Other CPython stdlib modules (`os`, `json`, `re`, `pathlib`) remain rejected with targeted `RES002` guidance.

## Forbidden Dynamic Features

Pyro guarantees static typing and zero runtime `eval`/reflection. The following are hard errors before codegen:

- `RES001`: `eval`, `exec`, `getattr`, `setattr`, `delattr`, `globals`, `locals` (including inside `const` and f-strings).
- `RES011`: calls to `__import__`, `vars`, `dir`, `compile`, `breakpoint`, and monkey-patching attribute assignments on imported modules or declared types.
- `RES012`: untyped non-`self` parameters in `.py` mode.

Use `pyro-interp` or `python3` for scripts requiring dynamic features.

## Known Divergences from CPython and `pyro-interp`

| Area | Pyro Behavior | Workaround / Alternative |
| :--- | :--- | :--- |
| `class` declarations | Basic single classes with typed fields, `__init__`, and methods lower to Rust `struct` + `impl` (`ClassName(args)` -> `ClassName::new(args)`, mutating methods auto-use `&mut self`). Inheritance, decorators, and default field values fail with `PAR004` | Use composition in `.py`, or run with `pyro-interp`/`python3` |
| `is` / `is not` | Supported (including `is None` / `is not None` lowering to `.is_none()` / `.is_some()` on `Option<T>` / `Optional[T]`) | Works natively for static `Option<T>` and value types |
| Missing dict key | `d[k]` and `d[k] += v` panic with a Rust error message (no catchable `KeyError`) | Ensure keys are inserted before lookup/update |
| Move semantics in `for` | `for x in nums:` consumes `nums`, so reading `len(nums)` afterward triggers `E0382` | Capture `n: int = len(nums)` before the loop |
| CPython C-API extensions | Unsupported | Run with `python3` |
| Standalone `pyro-interp` | Executes dynamic Python 3 bytecode and exceptions, but does not parse parameter type hints or `match`/`case` | Choose `pyro` for typed static binaries and `pyro-interp`/`python3` for dynamic scripts |
