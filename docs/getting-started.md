# Getting Started with pyro

This guide walks through building your first standalone executable, compiling a multi-file package, and inspecting incompatible code with `--compat`.

## 1. Build the Compiler

```bash
cargo build --manifest-path oxpyc/Cargo.toml --release
```

The Stage-1 binary is currently emitted at `oxpyc/target/release/oxpy` (internal crate name unchanged). Commands below assume it is on your `PATH` as `pyro` (via symlink or alias, or invoke `./oxpyc/target/release/oxpy` directly).

To also build the bundled dynamic Python 3 subset interpreter:

```bash
cargo build --manifest-path tools/rpy/Cargo.toml --release
```

## 2. Your First Executable

Create `app.py`:

```python
def score(n: int) -> int:
    if n < 0:
        return (n // 2) + (n % 3)
    elif n == 0:
        return 42
    else:
        return n * 3

def main():
    nums: list[int] = [-5, 0, 2, 4]
    counts: dict[int, int] = {}
    total: int = 0
    for x in nums:
        val: int = score(x)
        counts[x] = val
        total += counts[x]
    print(f"total={total} count={len(counts)}")

if __name__ == "__main__":
    main()
```

Build and run it as a standalone binary:

```bash
pyro build app.py -o app
./app
```

When `-o` is omitted, `pyro build app.py` writes `./app` in the current working directory.

For fast edit-run loops, enable the transitive build cache:

```bash
pyro run app.py --cache
pyro run app.py --cache -- arg1 arg2
```

If compilation or verification fails, `pyro build` removes any partial output binary.

## 3. Multi-File Projects and Packages

`pyro` accepts a project directory directly and probes entrypoints in this order:

1. `main.py`
2. `__main__.py`
3. `app.py`
4. `src/main.py`

A typical layout looks like `examples/project_demo/`:

```text
examples/project_demo/
  main.py
  pkg/
    __init__.py
    math_ops.py
```

Build or run the entire directory:

```bash
pyro build examples/project_demo -o project_demo_bin
./project_demo_bin

pyro run examples/project_demo --cache
```

When `-o` is omitted for a project directory, `pyro` defaults to `./<dir_name>`. If you run `pyro build my_project` from right outside `my_project/`, `pyro` detects the directory collision and asks you to pass `-o <out_bin>`.

Every imported `.py` module (including `__init__.py`) is tracked in `.oxpy-cache/` v2 by canonical path and content hash. Editing a nested helper automatically invalidates the cached binary.

## 4. Inspecting Existing Projects with `--compat` / `--fallback`

If you point `pyro` at an existing Python project that uses dynamic constructs or unannotated functions, pass `--compat` (or its alias `--fallback`):

```bash
pyro check path/to/project --compat
pyro build path/to/project --compat -o out_bin
```

Instead of stopping early or silently falling back to CPython, `--compat` prints a structured compatibility report listing every blocking diagnostic with exact `file:line:col` spans, diagnostic codes, and guidance on whether to refactor to the static subset or run with `tools/rpy` or `python3`. No partial native binary is written.

## 5. Next Steps

- Read the [Language Guide](language-guide.md) to learn the exact static rules and known divergences.
- Look up error codes in the [Diagnostics Reference](diagnostics.md).
- Explore [Architecture](architecture.md) for details on `oxpy-rt`, `oxpy-backend-cranelift`, and `.oxpy-cache/` v2.
