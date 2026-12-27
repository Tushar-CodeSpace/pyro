use std::fmt;
use std::rc::Rc;

/// Argument kind descriptor for `OpCode::CallEx`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallArgOp {
    Positional,
    Keyword(String),
    Starred,
    DoubleStarred,
}

/// Constant pool entries stored inside a compiled `Chunk`.
#[derive(Debug, Clone)]
pub enum Constant {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Rc<String>),
    Code(Box<FunctionCode>),
}

/// Compiled bytecode metadata for a function, lambda, or module.
#[derive(Debug, Clone)]
pub struct FunctionCode {
    pub name: String,
    pub params: Vec<String>,
    pub kwonly_params: Vec<(String, bool)>,
    pub has_vararg: bool,
    pub has_kwarg: bool,
    pub default_count: usize,
    pub local_count: usize,
    pub cell_vars: Vec<u16>,
    pub free_vars: Vec<UpvalueDesc>,
    pub chunk: Chunk,
}

/// Describes how a closure captures an enclosing variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpvalueDesc {
    /// True if captured from the immediately enclosing frame's cell slot;
    /// false if forwarded from the enclosing frame's free_vars slot.
    pub is_local: bool,
    pub index: u16,
}

/// Stack-machine bytecode instructions for pyro.
#[derive(Debug, Clone, PartialEq)]
pub enum OpCode {
    // Constants & stack
    LoadConst(u16),
    LoadNone,
    LoadTrue,
    LoadFalse,
    Pop,
    Dup,
    Dup2,
    Rot2,
    Rot3,

    // Variables
    LoadGlobal(u16),
    StoreGlobal(u16),
    LoadLocal(u16),
    StoreLocal(u16),
    LoadCell(u16),
    StoreCell(u16),
    LoadFree(u16),
    StoreFree(u16),

    // Unary & binary ops
    UnaryNeg,
    UnaryPos,
    UnaryNot,
    Add,
    InplaceAdd,
    Sub,
    Mul,
    Div,
    BitOr,
    BitXor,
    BitAnd,
    FloorDiv,
    Mod,
    Pow,

    // Comparisons
    CmpEq,
    CmpNotEq,
    CmpLt,
    CmpLtEq,
    CmpGt,
    CmpGtEq,
    CmpIn,
    CmpNotIn,
    CmpIs,
    CmpIsNot,

    // Control flow
    Jump(usize),
    JumpIfFalse(usize),
    JumpIfTrue(usize),
    JumpIfFalseOrPop(usize),
    JumpIfTrueOrPop(usize),
    UnwindJump {
        target_ip: usize,
        target_try_depth: usize,
    },

    // Iteration
    GetIter,
    ForIter(usize),

    // Containers & strings
    BuildList(u16),
    ListAppend,
    BuildTuple(u16),
    BuildDict(u16),
    DictSet,
    BuildSet(u16),
    SetAdd,
    BuildString(u16),
    UnpackSequence(u16),
    LoadSubscript,
    StoreSubscript,
    Slice,

    // Functions, calls, closures
    MakeFunction {
        code_idx: u16,
        default_count: u16,
        kwonly_default_count: u16,
    },
    CallPos(u16),
    Call {
        pos_count: u16,
        kw_names: Vec<String>,
    },
    CallEx {
        args: Vec<CallArgOp>,
    },
    Return,

    // Attributes & classes
    LoadAttr(u16),
    StoreAttr(u16),
    BuildClass {
        has_base: bool,
        name_idx: u16,
    },
    StoreMethod(u16),

    // Exceptions
    SetupTry {
        catch_ip: Option<usize>,
        finally_ip: Option<usize>,
    },
    PopTry,
    Raise,
    Reraise,
    EndFinally,
    WithEnter,
    WithExit,
    LoadException,
    MatchException(u16),

    // Modules
    ImportModule(u16),
    ImportFrom {
        module_idx: u16,
        name_idx: u16,
    },
}

/// A compiled bytecode sequence with its constant pool, name table, and line map.
#[derive(Debug, Clone, Default)]
pub struct Chunk {
    pub code: Vec<OpCode>,
    pub constants: Vec<Constant>,
    pub names: Vec<String>,
    pub lines: Vec<(usize, usize)>, // (line, col) parallel to `code`
}

impl Chunk {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn emit(&mut self, op: OpCode, line: usize, col: usize) -> usize {
        let idx = self.code.len();
        self.code.push(op);
        self.lines.push((line, col));
        idx
    }

    pub fn add_const(&mut self, constant: Constant) -> u16 {
        // Deduplicate simple scalar constants.
        for (i, existing) in self.constants.iter().enumerate() {
            let same = match (existing, &constant) {
                (Constant::None, Constant::None) => true,
                (Constant::Bool(a), Constant::Bool(b)) => a == b,
                (Constant::Int(a), Constant::Int(b)) => a == b,
                (Constant::Float(a), Constant::Float(b)) => a.to_bits() == b.to_bits(),
                (Constant::Str(a), Constant::Str(b)) => a == b,
                _ => false,
            };
            if same {
                return i as u16;
            }
        }
        let idx = self.constants.len();
        self.constants.push(constant);
        idx as u16
    }

    pub fn add_name(&mut self, name: &str) -> u16 {
        if let Some(pos) = self.names.iter().position(|n| n == name) {
            return pos as u16;
        }
        let idx = self.names.len();
        self.names.push(name.to_string());
        idx as u16
    }

    pub fn patch_jump(&mut self, instr_idx: usize, target: usize) {
        match &mut self.code[instr_idx] {
            OpCode::Jump(t)
            | OpCode::JumpIfFalse(t)
            | OpCode::JumpIfTrue(t)
            | OpCode::JumpIfFalseOrPop(t)
            | OpCode::JumpIfTrueOrPop(t)
            | OpCode::ForIter(t)
            | OpCode::UnwindJump { target_ip: t, .. } => {
                *t = target;
            }
            _ => panic!("attempted to patch non-jump instruction at {}", instr_idx),
        }
    }

    pub fn disassemble(&self, label: &str) -> String {
        let mut out = String::new();
        out.push_str(&format!("== {} ==\n", label));
        let mut nested = Vec::new();
        for (ip, op) in self.code.iter().enumerate() {
            let (line, _) = self.lines.get(ip).copied().unwrap_or((0, 0));
            let line_str = if ip > 0 && self.lines.get(ip - 1).map(|l| l.0) == Some(line) {
                "   |".to_string()
            } else {
                format!("{:4}", line)
            };
            out.push_str(&format!("{} {:04} {}\n", line_str, ip, self.fmt_op(op)));
            if let OpCode::MakeFunction { code_idx, .. } = op
                && let Some(Constant::Code(fc)) = self.constants.get(*code_idx as usize)
            {
                nested.push(fc.as_ref());
            }
        }
        for fc in nested {
            out.push('\n');
            out.push_str(&fc.chunk.disassemble(&format!("function {}", fc.name)));
        }
        out
    }

    fn fmt_op(&self, op: &OpCode) -> String {
        match op {
            OpCode::LoadConst(i) => {
                let c = self
                    .constants
                    .get(*i as usize)
                    .map(fmt_constant)
                    .unwrap_or_else(|| "?".into());
                format!("LOAD_CONST {} ({})", i, c)
            }
            OpCode::LoadGlobal(i) => format!("LOAD_GLOBAL {} ({})", i, self.name(*i)),
            OpCode::StoreGlobal(i) => format!("STORE_GLOBAL {} ({})", i, self.name(*i)),
            OpCode::LoadLocal(i) => format!("LOAD_LOCAL {}", i),
            OpCode::StoreLocal(i) => format!("STORE_LOCAL {}", i),
            OpCode::LoadCell(i) => format!("LOAD_CELL {}", i),
            OpCode::StoreCell(i) => format!("STORE_CELL {}", i),
            OpCode::LoadFree(i) => format!("LOAD_FREE {}", i),
            OpCode::StoreFree(i) => format!("STORE_FREE {}", i),
            OpCode::LoadAttr(i) => format!("LOAD_ATTR {} ({})", i, self.name(*i)),
            OpCode::StoreAttr(i) => format!("STORE_ATTR {} ({})", i, self.name(*i)),
            OpCode::BuildClass { has_base, name_idx } => {
                format!("BUILD_CLASS {} (base={})", self.name(*name_idx), has_base)
            }
            OpCode::StoreMethod(i) => format!("STORE_METHOD {} ({})", i, self.name(*i)),
            OpCode::MatchException(i) => format!("MATCH_EXCEPTION {} ({})", i, self.name(*i)),
            OpCode::ImportModule(i) => format!("IMPORT_MODULE {} ({})", i, self.name(*i)),
            OpCode::ImportFrom {
                module_idx,
                name_idx,
            } => format!(
                "IMPORT_FROM {} ({})",
                self.name(*module_idx),
                self.name(*name_idx)
            ),
            OpCode::MakeFunction {
                code_idx,
                default_count,
                kwonly_default_count,
            } => format!(
                "MAKE_FUNCTION {} (defaults={}, kwdefaults={})",
                code_idx, default_count, kwonly_default_count
            ),
            OpCode::CallPos(n) => format!("CALL_POS {}", n),
            OpCode::Call {
                pos_count,
                kw_names,
            } => {
                if kw_names.is_empty() {
                    format!("CALL {}", pos_count)
                } else {
                    format!("CALL {} kw=[{}]", pos_count, kw_names.join(", "))
                }
            }
            OpCode::CallEx { args } => format!("CALL_EX ({} args)", args.len()),
            OpCode::Jump(t) => format!("JUMP -> {:04}", t),
            OpCode::JumpIfFalse(t) => format!("JUMP_IF_FALSE -> {:04}", t),
            OpCode::JumpIfTrue(t) => format!("JUMP_IF_TRUE -> {:04}", t),
            OpCode::JumpIfFalseOrPop(t) => format!("JUMP_IF_FALSE_OR_POP -> {:04}", t),
            OpCode::JumpIfTrueOrPop(t) => format!("JUMP_IF_TRUE_OR_POP -> {:04}", t),
            OpCode::UnwindJump {
                target_ip,
                target_try_depth,
            } => format!(
                "UNWIND_JUMP -> {:04} (try_depth={})",
                target_ip, target_try_depth
            ),
            OpCode::ForIter(t) => format!("FOR_ITER -> {:04}", t),
            OpCode::SetupTry {
                catch_ip,
                finally_ip,
            } => format!(
                "SETUP_TRY catch={:?} finally={:?}",
                catch_ip, finally_ip
            ),
            other => format!("{:?}", other),
        }
    }

    fn name(&self, idx: u16) -> &str {
        self.names.get(idx as usize).map(String::as_str).unwrap_or("?")
    }
}

fn fmt_constant(c: &Constant) -> String {
    match c {
        Constant::None => "None".into(),
        Constant::Bool(true) => "True".into(),
        Constant::Bool(false) => "False".into(),
        Constant::Int(n) => n.to_string(),
        Constant::Float(f) => f.to_string(),
        Constant::Str(s) => format!("{:?}", s),
        Constant::Code(fc) => format!("<code {}>", fc.name),
    }
}

impl fmt::Display for Chunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.disassemble("<module>"))
    }
}

impl Chunk {
    /// Verifies bytecode structural invariants for a top-level module chunk
    /// and recursively checks every nested `FunctionCode` chunk.
    pub fn verify(&self) -> Result<(), String> {
        self.verify_with_scope("<module>", 0, &[], &[], true)
    }

    pub fn verify_with_scope(
        &self,
        label: &str,
        local_count: usize,
        cell_vars: &[u16],
        free_vars: &[UpvalueDesc],
        is_module: bool,
    ) -> Result<(), String> {
        if self.code.len() != self.lines.len() {
            return Err(format!(
                "{}: code length ({}) != lines length ({})",
                label,
                self.code.len(),
                self.lines.len()
            ));
        }

        let code_len = self.code.len();
        let const_len = self.constants.len();
        let name_len = self.names.len();

        for &slot in cell_vars {
            if (slot as usize) >= local_count {
                return Err(format!(
                    "{}: cell_var slot {} out of bounds (local_count={})",
                    label, slot, local_count
                ));
            }
        }

        let check_jump = |ip: usize, target: usize, opname: &str| -> Result<(), String> {
            if target >= code_len {
                Err(format!(
                    "{}@{:04}: {} target {:04} out of bounds (len={})",
                    label, ip, opname, target, code_len
                ))
            } else {
                Ok(())
            }
        };

        let check_name = |ip: usize, idx: u16, opname: &str| -> Result<(), String> {
            if (idx as usize) >= name_len {
                Err(format!(
                    "{}@{:04}: {} name index {} out of bounds (len={})",
                    label, ip, opname, idx, name_len
                ))
            } else {
                Ok(())
            }
        };

        for (ip, op) in self.code.iter().enumerate() {
            match op {
                OpCode::LoadConst(idx) => {
                    if (*idx as usize) >= const_len {
                        return Err(format!(
                            "{}@{:04}: LoadConst index {} out of bounds (len={})",
                            label, ip, idx, const_len
                        ));
                    }
                }
                OpCode::LoadGlobal(idx) => check_name(ip, *idx, "LoadGlobal")?,
                OpCode::StoreGlobal(idx) => check_name(ip, *idx, "StoreGlobal")?,
                OpCode::LoadAttr(idx) => check_name(ip, *idx, "LoadAttr")?,
                OpCode::StoreAttr(idx) => check_name(ip, *idx, "StoreAttr")?,
                OpCode::BuildClass { name_idx, .. } => {
                    check_name(ip, *name_idx, "BuildClass")?
                }
                OpCode::StoreMethod(idx) => check_name(ip, *idx, "StoreMethod")?,
                OpCode::MatchException(idx) => check_name(ip, *idx, "MatchException")?,
                OpCode::ImportModule(idx) => check_name(ip, *idx, "ImportModule")?,
                OpCode::ImportFrom {
                    module_idx,
                    name_idx,
                } => {
                    check_name(ip, *module_idx, "ImportFrom(module)")?;
                    check_name(ip, *name_idx, "ImportFrom(name)")?;
                }
                OpCode::LoadLocal(slot) | OpCode::StoreLocal(slot) => {
                    if is_module || (*slot as usize) >= local_count {
                        return Err(format!(
                            "{}@{:04}: local slot {} out of bounds (local_count={}, is_module={})",
                            label, ip, slot, local_count, is_module
                        ));
                    }
                    if cell_vars.contains(slot) {
                        return Err(format!(
                            "{}@{:04}: local slot {} is in cell_vars and should have been rewritten",
                            label, ip, slot
                        ));
                    }
                }
                OpCode::LoadCell(slot) | OpCode::StoreCell(slot) => {
                    if is_module || (*slot as usize) >= local_count || !cell_vars.contains(slot) {
                        return Err(format!(
                            "{}@{:04}: cell slot {} invalid (cell_vars={:?})",
                            label, ip, slot, cell_vars
                        ));
                    }
                }
                OpCode::LoadFree(idx) | OpCode::StoreFree(idx) => {
                    if is_module || (*idx as usize) >= free_vars.len() {
                        return Err(format!(
                            "{}@{:04}: free_var index {} out of bounds (len={})",
                            label,
                            ip,
                            idx,
                            free_vars.len()
                        ));
                    }
                }
                OpCode::Jump(t) => check_jump(ip, *t, "Jump")?,
                OpCode::JumpIfFalse(t) => check_jump(ip, *t, "JumpIfFalse")?,
                OpCode::JumpIfTrue(t) => check_jump(ip, *t, "JumpIfTrue")?,
                OpCode::JumpIfFalseOrPop(t) => check_jump(ip, *t, "JumpIfFalseOrPop")?,
                OpCode::JumpIfTrueOrPop(t) => check_jump(ip, *t, "JumpIfTrueOrPop")?,
                OpCode::ForIter(t) => check_jump(ip, *t, "ForIter")?,
                OpCode::UnwindJump { target_ip, .. } => {
                    check_jump(ip, *target_ip, "UnwindJump")?
                }
                OpCode::SetupTry {
                    catch_ip,
                    finally_ip,
                } => {
                    if catch_ip.is_none() && finally_ip.is_none() {
                        return Err(format!(
                            "{}@{:04}: SetupTry has neither catch_ip nor finally_ip",
                            label, ip
                        ));
                    }
                    if let Some(cip) = *catch_ip {
                        if cip <= ip || cip >= code_len {
                            return Err(format!(
                                "{}@{:04}: SetupTry catch_ip {:04} invalid (len={})",
                                label, ip, cip, code_len
                            ));
                        }
                    }
                    if let Some(fip) = *finally_ip {
                        if fip <= ip || fip >= code_len {
                            return Err(format!(
                                "{}@{:04}: SetupTry finally_ip {:04} invalid (len={})",
                                label, ip, fip, code_len
                            ));
                        }
                    }
                }
                OpCode::MakeFunction { code_idx, .. } => {
                    let Some(Constant::Code(fc)) = self.constants.get(*code_idx as usize) else {
                        return Err(format!(
                            "{}@{:04}: MakeFunction constant {} is not a Code object",
                            label, ip, code_idx
                        ));
                    };
                    for desc in &fc.free_vars {
                        if desc.is_local {
                            if !cell_vars.contains(&desc.index) {
                                return Err(format!(
                                    "{}@{:04}: child '{}' captures local slot {} not in parent cell_vars {:?}",
                                    label, ip, fc.name, desc.index, cell_vars
                                ));
                            }
                        } else if (desc.index as usize) >= free_vars.len() {
                            return Err(format!(
                                "{}@{:04}: child '{}' forwards free_var {} out of bounds (parent len={})",
                                label,
                                ip,
                                fc.name,
                                desc.index,
                                free_vars.len()
                            ));
                        }
                    }
                    fc.chunk.verify_with_scope(
                        &fc.name,
                        fc.local_count,
                        &fc.cell_vars,
                        &fc.free_vars,
                        false,
                    )?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_rejects_bad_jump_target() {
        let mut c = Chunk::new();
        c.emit(OpCode::Jump(99), 1, 1);
        assert!(c.verify().is_err());
    }

    #[test]
    fn verify_rejects_bad_const_and_name_indices() {
        let mut c1 = Chunk::new();
        c1.emit(OpCode::LoadConst(3), 1, 1);
        assert!(c1.verify().is_err());

        let mut c2 = Chunk::new();
        c2.emit(OpCode::LoadGlobal(2), 1, 1);
        assert!(c2.verify().is_err());
    }

    #[test]
    fn verify_rejects_uncaptured_local_in_cell_vars() {
        let mut c = Chunk::new();
        c.emit(OpCode::LoadLocal(0), 1, 1);
        c.emit(OpCode::Return, 1, 1);
        assert!(c.verify_with_scope("f", 1, &[0], &[], false).is_err());
    }

    #[test]
    fn verify_rejects_invalid_try_handler_range() {
        let mut c = Chunk::new();
        c.emit(
            OpCode::SetupTry {
                catch_ip: Some(0),
                finally_ip: None,
            },
            1,
            1,
        );
        c.emit(OpCode::Return, 1, 1);
        assert!(c.verify().is_err());
    }
}
