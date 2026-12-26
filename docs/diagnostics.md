# Diagnostics Reference

Oxpy reports errors with exact `file:line:col` spans before invoking `rustc` whenever possible. On any failure, `oxpy build` removes partial output binaries.

## Parser Diagnostics

### `PAR010` - Invalid Top-Level `if` or `__main__` Guard

- **Cause:** A top-level `if` statement is not `if __name__ == "__main__":`, or the guard body contains statements other than `main()` or `pass` (for example `x = 1`, `print(1)`, or `helper()`).
- **Fix:** Move imperative startup logic into `def main():` and keep the guard body to `main()` or `pass`.

## Resolver Diagnostics

### `RES001` - Forbidden Dynamic Builtin

- **Cause:** Use of `eval`, `exec`, `getattr`, `setattr`, `delattr`, `globals`, or `locals`, including inside `const` expressions or f-strings.
- **Fix:** Replace dynamic evaluation/reflection with static control flow and typed lookups. If dynamic execution is required, run the script with `rpy` or `python3`.

### `RES002` - Module Not Found

- **Cause:** An imported module or relative target does not resolve to a `.py` file or package `__init__.py`. Common when dogfooding existing Python utilities that import CPython stdlib modules such as `os`, `sys`, `json`, or `re` (not yet mapped in Oxpy).
- **Fix:** Confirm the file path relative to the importing package or project root, ensure `__init__.py` exists for package imports, or run stdlib-dependent utilities with `python3`.

*(Dogfooding note: on direct calls like `eval(arg)`, `RES001` currently emits twice because `check_forbidden_expr` checks both `Expr::Call` and the child `Expr::Ident` callee during recursion. `--compat` still reports the exact span and writes no partial binary.)*

### `RES003` - Failed to Read Module

- **Cause:** I/O error reading a resolved source file.
- **Fix:** Check file permissions and encoding (UTF-8).

### `RES004` - Duplicate Definition

- **Cause:** Duplicate type or function name within the same module.
- **Fix:** Rename or consolidate the duplicate declaration.

### `RES010` - Circular Import Detected

- **Cause:** A cycle exists in the import graph across local `.py` modules or packages.
- **Fix:** Extract shared functions or types into a third module imported by both sides.

### `RES011` - Forbidden Dynamic Helper or Monkey-Patching

- **Cause:** A call to `__import__`, `vars`, `dir`, `compile`, or `breakpoint`, or assigning an attribute onto an imported module or declared type (for example `helper.foo = 1`).
- **Fix:** Remove runtime reflection or dynamic attribute mutation. For dynamic Python behavior, run with `rpy` or `python3`.

### `RES012` - Missing Parameter Type Annotation

- **Cause:** A non-`self` function parameter in `.py` mode lacks a static type annotation.
- **Fix:** Annotate every parameter explicitly, for example `def add(a: int, b: int) -> int:`.

### `RES013` - Integer Width Mismatch (`int` vs `usize`)

- **Cause:** Mixing `int` (`i64`) and `usize` in `.py` mode across annotations, assignments, binary arithmetic/comparisons, or `return` statements. Most commonly caused by mixing `len(x)` (`i64`) with `.len()` (`usize`) or annotating `n: usize = len(nums)`.
- **Fix:** Use `len(x)` consistently for Python `int` (`i64`) arithmetic, or cast explicitly when targeting `usize`.

## IR Verifier Diagnostics

The structural verifier (`oxpyc::verify_program`, contract version `1`) runs after resolution and before any backend lowering.

| Code | Invariant |
| :--- | :--- |
| `VER001` | Empty module name or duplicate `file_id` across the module graph |
| `VER002` | Invalid or duplicate struct/field/enum/variant/trait/function declarations |
| `VER003` | Invalid or duplicate function parameter names |
| `VER004` | Orphan `break`/`continue` outside loops, or surviving `FORBIDDEN_BUILTINS`/`FORBIDDEN_PY_DYNAMIC` references |
| `VER005` | `inferred_mut_bindings` entry references a foreign `file_id` or unknown binding |
| `VER006` | `inferred_mut_bindings` entry attempts to override an explicit immutable `let` binding |

## Remapped `rustc` Diagnostics

When `oxpyc` invokes `rustc --error-format=json`, diagnostics are remapped back to `.py` coordinates without leaking generated `.rs` paths:

- `E0308` - Static type mismatch (zero implicit coercion)
- `E0382` - Use after move (common when reading `len(nums)` after `for x in nums:`)
- `E0384` / `E0596` - Mutation of immutable binding
- `E0499` / `E0502` - Conflicting mutable/immutable borrows
- `E0004` - Non-exhaustive `match` statement
