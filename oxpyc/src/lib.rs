//! Shared Stage-1 compiler and Stage-2 convergence contract library for Oxpy.
//! Exposes AST, IR, resolver (`RES001`/`RES010`), structural verifier
//! (`VER001`-`VER006`), wire-v2 cache metadata, and diagnostics so future
//! backends (such as Cranelift) share a single source of truth.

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
