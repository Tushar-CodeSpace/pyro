pub mod ast;
pub mod builtins;
pub mod bytecode;
pub mod cache;
pub mod compiler;
pub mod error;
pub mod lexer;
pub mod parser;
pub mod token;
pub mod value;
pub mod vm;

use crate::bytecode::Chunk;
use crate::compiler::Compiler;
use crate::error::PyroResult;
use crate::parser::Parser;
use crate::vm::Vm;

/// Parses and compiles Python source code into a bytecode `Chunk`.
pub fn compile_source(src: &str) -> PyroResult<Chunk> {
    let stmts = Parser::parse_source(src)?;
    Compiler::new().compile_module(&stmts)
}

/// Parses, compiles, and executes Python source code in a fresh VM.
pub fn run_source(src: &str) -> PyroResult<()> {
    let chunk = compile_source(src)?;
    let mut vm = Vm::new();
    vm.execute(chunk)?;
    Ok(())
}
