# Getting Started with pyro

This guide walks through building your first standalone executable, compiling a multi-file package, and inspecting incompatible code with `--compat`.

## 1. Install or Build the Compiler

### One-Command Install (Recommended)

```bash
curl -fsSL https://raw.githubusercontent.com/Tushar-CodeSpace/pyro/main/install.sh | bash
```

Uses the signed `apt` repository on Debian/Ubuntu when published, falls back to the latest GitHub Release `.deb`, or builds from source into `~/.local/bin` (set `PYRO_FROM_SRC=1` to force a source build).

### Option A: Debian/Ubuntu `.deb` / `apt`

Build and install locally as a `.deb`:

```bash
bash scripts/build-deb.sh
bash scripts/install-apt.sh --local dist/pyro_*.deb
```

Once the signed `gh-pages` APT repository is enabled, install and upgrade with:

```bash
bash scripts/install-apt.sh
sudo apt update && sudo apt upgrade pyro
```

See [APT & `.deb` Packaging](apt-packaging.md) for full details and maintainer setup.

### Option B: Build from Source

```bash
cargo build --manifest-path pyroc/Cargo.toml --release
```

The Stage-1 binary is emitted at `pyroc/target/release/pyro`. Commands below assume it is on your `PATH` (or invoked as `./pyroc/target/release/pyro`).

To also build the bundled dynamic Python 3 subset interpreter:

```bash
cargo build --manifest-path tools/pyro-interp/Cargo.toml --release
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

Every imported `.py` module (including `__init__.py`) is tracked in `.pyro-cache/` v2 by canonical path and content hash. Editing a nested helper automatically invalidates the cached binary.

## 4. Inspecting Existing Projects with `--compat` / `--fallback`

If you point `pyro` at an existing Python project that uses dynamic constructs or unannotated functions, pass `--compat` (or its alias `--fallback`):

```bash
pyro check path/to/project --compat
pyro build path/to/project --compat -o out_bin
```

Instead of stopping early or silently falling back to CPython, `--compat` prints a structured compatibility report listing every blocking diagnostic with exact `file:line:col` spans, diagnostic codes, and guidance on whether to refactor to the static subset or run with `tools/pyro-interp` or `python3`. No partial native binary is written.

## 5. Next Steps

- Read the [Language Guide](language-guide.md) to learn the exact static rules and known divergences.
- Look up error codes in the [Diagnostics Reference](diagnostics.md).
- Explore [Architecture](architecture.md) for details on `pyro-rt`, `pyro-backend-cranelift`, and `.pyro-cache/` v2.
