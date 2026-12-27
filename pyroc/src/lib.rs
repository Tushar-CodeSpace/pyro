//! Shared Stage-1 compiler and Stage-2 convergence contract library for Pyro.
//! Exposes AST, IR, resolver (`RES001`/`RES010`-`RES013`), structural verifier
//! (`VER001`-`VER006`), wire-v2 cache metadata (`SourceKind`/`BackendKind`),
//! and diagnostics so future backends (such as Cranelift) share a single
//! source of truth.

pub mod ast;
pub mod cache;
pub mod codegen_rust;
pub mod driver;
pub mod fmt;
pub mod ir;
pub mod ir_verify;
pub mod json;
pub mod lexer;
pub mod parser;
pub mod resolver;
pub mod span;

// Top-level re-exports for external Stage-2 backend consumers.
pub use cache::{
    BackendKind, CACHE_FORMAT_VERSION, SourceKind, toolchain_fingerprint_for_source,
    toolchain_fingerprint_with_backend, toolchain_fingerprint_with_source_kind,
};
pub use ir_verify::{VERIFIER_CONTRACT_VERSION, verify_program};
pub use span::SourceMap;
