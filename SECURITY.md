# Security Policy

## Supported Versions

Security fixes are targeted at the latest release on `main` (currently `v0.2.0` and newer).
Historical release tags (`v0.1.0`) are frozen for reference.

## Reporting a Vulnerability

Do not open a public GitHub issue for suspected security vulnerabilities.

Instead, report vulnerabilities privately via GitHub Security Advisories for this repository (`https://github.com/Tushar-CodeSpace/pyro/security/advisories/new`).

Please include:

- A concise description of the issue and affected crate (`pyroc`, `pyro-rt`, `pyro-backend-cranelift`, or `tools/pyro-interp`).
- A minimal `.py` reproduction script or command line.
- Expected versus actual behavior (crash, memory safety issue, cache poisoning, diagnostic leak, etc.).
- Compiler version / commit SHA and host OS/architecture.

## Scope Notes

- `pyroc` intentionally rejects dynamic execution builtins (`eval`, `exec`, `getattr`, `setattr`, `delattr`, `globals`, `locals`) and does not execute compiled user code inside the compiler process.
- `pyro-rt` and `pyro-backend-cranelift` expose `unsafe` C-ABI/JIT boundaries; memory-safety bugs, double-frees, leaks, or unsound signature mismatches are in scope.
- `tools/pyro-interp` executes untrusted Python bytecode in-process without an OS sandbox; do not run untrusted code with elevated privileges.
