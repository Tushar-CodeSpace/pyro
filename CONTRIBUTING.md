# Contributing to Oxpy

Thank you for contributing to Oxpy. Keep changes minimal, well-tested, and aligned with the invariants below.

## Core Rules

- **Zero external dependencies in core crates:** `oxpyc/Cargo.toml` and `oxpy-rt/Cargo.toml` must remain strictly `std`-only (Rust edition 2024). Backend dependencies belong in separate crates such as `oxpy-backend-cranelift`.
- **`.py`-only user surface:** CLI help, errors, README, and docs must target `.py` files and project directories only. Internal legacy `.oxp` shims stay quarantined in `examples/legacy/` and `stdlib-oxp/`.
- **English and ASCII only:** Write all comments, identifiers, docs, commit messages, and CI config in plain English ASCII. Strictly zero emojis anywhere in the repository.
- **No silent fallbacks:** Unsupported constructs must emit explicit diagnostics (`PAR*`, `RES*`, `VER*`) with accurate spans and never write partial output binaries.

## Verification Commands

Run these before opening a pull request:

```bash
RUSTFLAGS="-D warnings" cargo test --manifest-path oxpyc/Cargo.toml
RUSTFLAGS="-D warnings" cargo build --manifest-path oxpyc/Cargo.toml --release
RUSTFLAGS="-D warnings" cargo test --manifest-path oxpy-rt/Cargo.toml
RUSTFLAGS="-D warnings" cargo test --manifest-path oxpy-backend-cranelift/Cargo.toml
python3 benchmarks/run_benchmarks.py
```

If `/home/snyder/ideas/rpy` is checked out locally, verify no regressions there as well:

```bash
RUSTFLAGS="-D warnings" cargo test --manifest-path /home/snyder/ideas/rpy/Cargo.toml --quiet
```

## ASCII and Zero-Emoji Lint

CI runs an ASCII check over every tracked source, doc, and config file:

```bash
python3 - <<'PY'
import pathlib, sys
skip_dirs = {".git", "target", "vendor", "__pycache__", "results"}
skip_suffix = {".pyc", ".rpybc", ".bin", ".rmeta"}
bad = []
for p in sorted(pathlib.Path(".").rglob("*")):
    if not p.is_file() or any(part in skip_dirs for part in p.parts) or p.suffix in skip_suffix:
        continue
    try:
        text = p.read_text(encoding="utf-8")
    except UnicodeDecodeError:
        continue
    for i, ch in enumerate(text):
        if ord(ch) > 127:
            bad.append((str(p), i, repr(ch)))
            break
if bad:
    print("Non-ASCII found:", bad)
    sys.exit(1)
print("ASCII lint passed.")
PY
```

## Pull Requests and Tags

- Work on a feature or docs branch off `main`.
- Keep commits small, focused, and bisectable; verify each commit compiles cleanly.
- Merge pull requests via merge commit (not squash) so history stays bisect-friendly.
- Never delete, move, or rewrite published release tags (such as `v0.1.0` at `b212aec`).
- Ensure `git status --short` has no stray `.oxpy-cache/`, `.rpybc`, or compiled binaries before pushing.
