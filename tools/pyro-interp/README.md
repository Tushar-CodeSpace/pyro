# pyro

A standalone, zero-dependency Python 3 subset interpreter written in Rust (edition 2024, `std` only).

`pyro` lexes, parses, compiles to stack-machine bytecode, verifies bytecode invariants, and executes a practical subset of Python 3 semantics without any external crates.

## Architecture

```text
pyro/
  Cargo.toml
  src/
    main.rs       CLI entry point: file, -c, --dis, --cache, --version, --help, REPL
    lib.rs        Public API exposing lexer, parser, compiler, cache, and vm
    error.rs      Structured PyroError diagnostics with 1-based line/column spans
    token.rs      Token definitions (INDENT/DEDENT/NEWLINE/FString/etc.)
    lexer.rs      Tokenizer with indentation stack, line joining, escapes, f-strings
    ast.rs        AST definitions for expressions and statements
    parser.rs     Recursive-descent statement parser + precedence-climbing expressions
    bytecode.rs   OpCode enum, Chunk, verifier, constant pool, line table, disassembler
    cache.rs      Versioned .pyrobc v2 binary bytecode cache with dependency hashes
    compiler.rs   AST-to-bytecode compiler with locals, closures, comprehensions, decorators
    value.rs      Runtime PyValue, hash-indexed PyDict/PySet, FrozenSet, Python 3 semantics
    vm.rs         Stack-based bytecode VM, call frames, exceptions, context managers, modules
    builtins.rs   Core built-in functions and list/dict/set/frozenset/str methods
  tests/
    differential.rs   Differential test suite comparing pyro vs system python3
    fixtures/         36 .py scripts covering every supported feature and error path
    modules/          Multi-file import and circular-import fixtures
    bench.py          External differential benchmark harness (no binary bloat)
  README.md
```

## Supported Python 3 Subset

- **Types and literals:** `None`, `bool`, `int` (`i64`, `0x`/`0o`/`0b`, `_`), `float` (`f64`), `str` (single, double, triple, raw, escapes, adjacent concatenation), f-strings, `list`, `tuple`, insertion-ordered hash-indexed `dict`, `set`, immutable hashable `frozenset`, lazy `range`.
- **Operators:** `+`, `-`, `*`, `/`, `//` (floor division toward negative infinity), `%` (divisor-sign modulo), `**` (right-associative, looser than unary `-` on LHS), bitwise/set `|`, `&`, `^`, set `-`, chained comparisons (`==`, `!=`, `<`, `<=`, `>`, `>=`, `in`, `not in`, `is`, `is not`), short-circuiting `and`/`or` returning operands, `not`, conditional expressions, indexing, slicing (`a[start:stop:step]`), attribute access.
- **Statements and control flow:** assignment (chained and nested unpacking), augmented assignment (single-evaluation target/index, in-place list `+=`), `if`/`elif`/`else`, `while`/`else`, `for`/`else`, `break`, `continue`, `pass`, `return`, `global`, `nonlocal`, `import` / `from ... import ...` (with script-dir / `PYRO_PATH` resolution, caching, and circular-import detection), `try`/`except` (typed, bare, `as`)/`finally`/`raise`, `with ... [as ...]:` (single and multi-item, exception suppression via `__exit__`).
- **Functions and scoping:** `def`, positional/keyword/keyword-only (after `*` or `*args`), `*args`/`**kwargs`, defaults, call-site `*`/`**` unpacking, duplicate keyword rejection, lexical closures with `Cell` upvalues and late-binding rewriting, `lambda`, list/dict/set comprehensions (Python 3 loop-variable scoping), stacked `@decorator` on functions, methods, and classes.
- **Classes:** `class`, `__init__`, instance/class attributes, bound methods, single inheritance with `super()` and `super(Cls, self)`, and dunder hooks (`__str__`, `__repr__`, `__len__`, `__add__`, `__enter__`, `__exit__`).
- **Built-ins:** `print` (`sep`, `end`), `len`, `range`, `type`, `int`, `float`, `str`, `repr`, `bool`, `list`, `tuple`, `dict`, `set`, `frozenset`, `abs`, `min`, `max`, `sum`, `enumerate`, `zip`, `sorted`, `super`, `input`.
- **Methods:** `list` (`append`, `pop`, `extend`), `dict` (`get`, `keys`, `values`, `items`), `set` (`add`, `discard`, `remove`, `pop`, `clear`, `update`, `union`, `intersection`), `frozenset` (`union`, `intersection`), `str` (`upper`, `lower`, `strip`, `split`, `join`, `replace`, `startswith`, `endswith`).

## Bytecode Cache Format (`.pyrobc` v2)

`pyro --cache <file.py>` writes a versioned binary sidecar `<file.py>.pyrobc` (off by default so normal runs and differential tests stay deterministic). Format layout:

1. Magic bytes: `PYROBC\0` (6 bytes)
2. Format version: `u32` LE (`2`)
3. Main script source hash: `u64` LE (FNV-1a)
4. Dependency count: `u32` LE, followed by `(canonical_path: utf8, source_hash: u64)` entries for every directly or transitively imported local module
5. Serialized `Chunk` (instructions, constants, names, line/column table, nested `FunctionCode`)

On load, `pyro` validates magic, version, main source hash, every recorded dependency's existence and source hash, clean EOF (no trailing bytes), and `Chunk::verify()`. Any mismatch or corruption falls back cleanly to recompiling from source and rewrites the sidecar after successful execution.

## CLI Usage

```bash
./target/release/pyro-interp script.py
./target/release/pyro-interp --cache script.py
./target/release/pyro-interp --dis script.py
./target/release/pyro-interp -c "print(1 + 2)"
./target/release/pyro-interp --version
./target/release/pyro-interp --help
./target/release/pyro-interp
```

## Build, Test, and Benchmark

```bash
cd pyro
cargo test
cargo build --release
python3 tests/bench.py
```

Baseline differential suite covers 36 `.py` fixtures executed against both `pyro` and system `python3`, asserting bytecode verifier invariants, stdout parity, exit-code parity, matching exception types, module imports, transitive cache invalidation, CLI flags, and multi-line REPL behavior.

## Known Intentional Divergences from CPython

- `set.pop()` removes elements in deterministic FIFO insertion order rather than CPython's arbitrary hash-bucket order (both raise `KeyError` on an empty set).
- Fixed-width `i64` integers with checked overflow errors rather than arbitrary-precision bigints.
- Reference-counted `Rc<RefCell<...>>` memory management without a cycle-collecting GC (`Weak` is used on `PyFunction::defining_class`; self-referential `repr` and comparisons are cycle-guarded).
- `RecursionError` maps to `RuntimeError` (its Python 3 base class).
- No generators (`yield`), generator expressions, `async`/`await`, multiple inheritance / C3 MRO, custom `__hash__`/`__eq__` dispatch on user classes as dict/set keys, or full Python stdlib modules beyond local `.py` imports.
- Traceback passed to `__exit__` is a non-`None` string sentinel rather than a full traceback frame object.
- Error output uses single-line `<ErrorKind>: <message> (line L, column C)` diagnostics rather than full multi-frame tracebacks.
