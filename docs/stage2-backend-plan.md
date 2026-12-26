# Stage-2 Backend Integration Plan

This repository currently ships the Stage-1 `std`-only compiler crate `oxpyc` (`oxpyc/Cargo.toml`). No `oxpy-backend-cranelift` or `oxpy-rt` crate exists in this checkout.

## Shared Contract Surface

Stage-2 backends consume the following re-exported API directly from `oxpyc` without duplicating rules or adding dependencies to `oxpyc`:

- `oxpyc::SourceKind` (`Oxp`, `Py`)
- `oxpyc::BackendKind` (`RustcStage1`, `CraneliftStage2`)
- `oxpyc::CACHE_FORMAT_VERSION` (`2`, wire format `OXPYBC\0`)
- `oxpyc::VERIFIER_CONTRACT_VERSION` (`1`, covering `VER001`-`VER006`)
- `oxpyc::toolchain_fingerprint_with_backend` and `oxpyc::toolchain_fingerprint_with_source_kind`
- `oxpyc::verify_program`
- `oxpyc::SourceMap`
- `oxpyc::resolver::{FORBIDDEN_BUILTINS, FORBIDDEN_PY_DYNAMIC}`

## Integration Boundaries

1. **Zero-dependency invariant:** `oxpyc` stays `std`-only. Any future Cranelift backend or runtime crate must be added either as a separate workspace member or behind an explicit opt-in Cargo feature (off by default).
2. **Pre-lowering gate:** Every backend must invoke `oxpyc::verify_program(&ir)` after resolution and before emitting native code or IR.
3. **Cache isolation:** Cache keys must hash `SourceKind`, `BackendKind`, `VERIFIER_CONTRACT_VERSION`, `OXPY_TARGET_ISA`, entry source hash, transitive module hashes, and toolchain/flag env vars (`RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, `TARGET`).
4. **Parity check:** New backends must match Stage-1 stdout and exit codes across `startup`, `fib_200k`, `dict_ops`, `frame_parse`, and `workers`, plus the `.py` diagnostic tests (`PAR010`, `RES001`, `RES010`-`RES013`, `VER001`-`VER006`).
