# Stage-2 Backend Integration Plan

`oxpyc` (`oxpyc/Cargo.toml`) remains strictly `std`-only with zero external dependencies. Stage-2 Cranelift lowering lives in separate crates outside `oxpyc`:

- **`oxpy-rt`** (`oxpy-rt/Cargo.toml`, `std`-only): Minimal C-ABI runtime helpers (`RUNTIME_ABI_VERSION`, `oxpy_rt_floor_div_i64`, `oxpy_rt_mod_i64`) matching Python sign rules across all four quadrants.
- **`oxpy-backend-cranelift`** (`oxpy-backend-cranelift/Cargo.toml`): Slice-0 Cranelift `0.139.1` JIT backend consuming `oxpyc`'s crate-root re-exports and linking `oxpy-rt` helpers for pure `i64` arithmetic, `if`/`elif`/`else`, and `return`.

## Shared Contract Surface

Stage-2 backends consume the following re-exported API directly from `oxpyc` without duplicating rules or adding dependencies to `oxpyc`:

- `oxpyc::SourceKind` (`Py` for all user-facing CLI inputs; `Oxp` retained strictly as an internal legacy shim)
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
