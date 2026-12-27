use std::collections::HashSet;
use std::rc::Rc;

use crate::ast::{
    BinOp, BoolOp, CallArgKind, CmpOp, CompClause, Expr, ExprKind, FStringExprPart, Param, Stmt,
    StmtKind, UnaryOp, WithItem,
};
use crate::bytecode::{CallArgOp, Chunk, Constant, FunctionCode, OpCode, UpvalueDesc};
use crate::error::{PyroError, PyroResult, Span};

#[derive(Debug, Clone)]
struct LocalVar {
    name: String,
    slot: u16,
    is_cell: bool,
}

#[derive(Debug, Clone)]
struct LoopContext {
    start_ip: usize,
    break_jumps: Vec<usize>,
    continue_jumps: Vec<usize>,
    try_depth: usize,
}

#[derive(Debug, Clone)]
struct Scope {
    name: String,
    is_module: bool,
    params: Vec<String>,
    locals: Vec<LocalVar>,
    globals: HashSet<String>,
    nonlocals: HashSet<String>,
    free_vars: Vec<(String, UpvalueDesc)>,
    chunk: Chunk,
    loops: Vec<LoopContext>,
    try_depth: usize,
}

impl Scope {
    fn new(name: String, is_module: bool) -> Self {
        Self {
            name,
            is_module,
            params: Vec::new(),
            locals: Vec::new(),
            globals: HashSet::new(),
            nonlocals: HashSet::new(),
            free_vars: Vec::new(),
            chunk: Chunk::new(),
            loops: Vec::new(),
            try_depth: 0,
        }
    }

    fn find_local(&self, name: &str) -> Option<usize> {
        self.locals.iter().position(|l| l.name == name)
    }

    fn find_free(&self, name: &str) -> Option<usize> {
        self.free_vars.iter().position(|(n, _)| n == name)
    }

    fn add_local(&mut self, name: String) -> u16 {
        if let Some(idx) = self.find_local(&name) {
            return self.locals[idx].slot;
        }
        let slot = self.locals.len() as u16;
        self.locals.push(LocalVar {
            name,
            slot,
            is_cell: false,
        });
        slot
    }

    fn add_free(&mut self, name: String, desc: UpvalueDesc) -> u16 {
        if let Some(idx) = self.find_free(&name) {
            return idx as u16;
        }
        let idx = self.free_vars.len() as u16;
        self.free_vars.push((name, desc));
        idx
    }
}

/// Compiles a Python AST module into a top-level bytecode `Chunk`.
pub struct Compiler {
    scopes: Vec<Scope>,
}

impl Default for Compiler {
    fn default() -> Self {
        Self::new()
    }
}

impl Compiler {
    pub fn new() -> Self {
        Self {
            scopes: vec![Scope::new("<module>".into(), true)],
        }
    }

    pub fn compile_module(mut self, stmts: &[Stmt]) -> PyroResult<Chunk> {
        for stmt in stmts {
            self.compile_stmt(stmt)?;
        }
        self.cur_chunk().emit(OpCode::LoadNone, 0, 0);
        self.cur_chunk().emit(OpCode::Return, 0, 0);
        Ok(self.scopes.pop().unwrap().chunk)
    }

    pub fn compile_expr_module(mut self, expr: &Expr) -> PyroResult<Chunk> {
        self.compile_expr(expr)?;
        self.cur_chunk().emit(OpCode::Return, expr.span.line, expr.span.col);
        Ok(self.scopes.pop().unwrap().chunk)
    }

    fn cur_scope(&self) -> &Scope {
        self.scopes.last().unwrap()
    }

    fn cur_scope_mut(&mut self) -> &mut Scope {
        self.scopes.last_mut().unwrap()
    }

    fn cur_chunk(&mut self) -> &mut Chunk {
        &mut self.scopes.last_mut().unwrap().chunk
    }

    /// Resolves a variable reference in enclosing function scopes,
    /// marking it as a cellvar in its defining scope and threading freevars down.
    fn resolve_upvalue(&mut self, scope_idx: usize, name: &str) -> Option<u16> {
        if scope_idx == 0 {
            return None;
        }
        let parent_idx = scope_idx - 1;
        if self.scopes[parent_idx].is_module {
            return None;
        }
        if let Some(local_idx) = self.scopes[parent_idx].find_local(name) {
            self.scopes[parent_idx].locals[local_idx].is_cell = true;
            let slot = self.scopes[parent_idx].locals[local_idx].slot;
            return Some(self.scopes[scope_idx].add_free(
                name.to_string(),
                UpvalueDesc {
                    is_local: true,
                    index: slot,
                },
            ));
        }
        if let Some(free_idx) = self.resolve_upvalue(parent_idx, name) {
            return Some(self.scopes[scope_idx].add_free(
                name.to_string(),
                UpvalueDesc {
                    is_local: false,
                    index: free_idx,
                },
            ));
        }
        None
    }

    fn emit_load_name(&mut self, name: &str, span: Span) {
        let scope_idx = self.scopes.len() - 1;
        if self.scopes[scope_idx].is_module || self.scopes[scope_idx].globals.contains(name) {
            let idx = self.cur_chunk().add_name(name);
            self.cur_chunk().emit(OpCode::LoadGlobal(idx), span.line, span.col);
            return;
        }
        if self.scopes[scope_idx].nonlocals.contains(name) {
            if let Some(free_idx) = self.scopes[scope_idx].find_free(name) {
                self.cur_chunk()
                    .emit(OpCode::LoadFree(free_idx as u16), span.line, span.col);
                return;
            }
        }
        if let Some(local_idx) = self.scopes[scope_idx].find_local(name) {
            let slot = self.scopes[scope_idx].locals[local_idx].slot;
            let is_cell = self.scopes[scope_idx].locals[local_idx].is_cell;
            let op = if is_cell {
                OpCode::LoadCell(slot)
            } else {
                OpCode::LoadLocal(slot)
            };
            self.cur_chunk().emit(op, span.line, span.col);
            return;
        }
        if let Some(free_idx) = self.scopes[scope_idx].find_free(name) {
            self.cur_chunk()
                .emit(OpCode::LoadFree(free_idx as u16), span.line, span.col);
            return;
        }
        if let Some(free_idx) = self.resolve_upvalue(scope_idx, name) {
            self.cur_chunk()
                .emit(OpCode::LoadFree(free_idx), span.line, span.col);
            return;
        }
        let idx = self.cur_chunk().add_name(name);
        self.cur_chunk().emit(OpCode::LoadGlobal(idx), span.line, span.col);
    }

    fn emit_store_name(&mut self, name: &str, span: Span) {
        let scope_idx = self.scopes.len() - 1;
        if self.scopes[scope_idx].is_module || self.scopes[scope_idx].globals.contains(name) {
            let idx = self.cur_chunk().add_name(name);
            self.cur_chunk().emit(OpCode::StoreGlobal(idx), span.line, span.col);
            return;
        }
        if self.scopes[scope_idx].nonlocals.contains(name) {
            if let Some(free_idx) = self.scopes[scope_idx].find_free(name) {
                self.cur_chunk()
                    .emit(OpCode::StoreFree(free_idx as u16), span.line, span.col);
                return;
            }
        }
        if let Some(local_idx) = self.scopes[scope_idx].find_local(name) {
            let slot = self.scopes[scope_idx].locals[local_idx].slot;
            let is_cell = self.scopes[scope_idx].locals[local_idx].is_cell;
            let op = if is_cell {
                OpCode::StoreCell(slot)
            } else {
                OpCode::StoreLocal(slot)
            };
            self.cur_chunk().emit(op, span.line, span.col);
        } else {
            // Fallback: define as local if somehow missed during pre-scan.
            let slot = self.scopes[scope_idx].add_local(name.to_string());
            self.cur_chunk().emit(OpCode::StoreLocal(slot), span.line, span.col);
        }
    }

    fn pre_scan_scope(
        stmts: &[Stmt],
        assigned: &mut HashSet<String>,
        globals: &mut HashSet<String>,
        nonlocals: &mut HashSet<String>,
    ) {
        for stmt in stmts {
            match &stmt.kind {
                StmtKind::Global(names) => {
                    for n in names {
                        globals.insert(n.clone());
                    }
                }
                StmtKind::Nonlocal(names) => {
                    for n in names {
                        nonlocals.insert(n.clone());
                    }
                }
                StmtKind::Import(items) => {
                    for item in items {
                        let bind = item
                            .alias
                            .as_deref()
                            .unwrap_or_else(|| item.name.split('.').next().unwrap_or(&item.name));
                        assigned.insert(bind.to_string());
                    }
                }
                StmtKind::FromImport { items, .. } => {
                    for item in items {
                        let bind = item.alias.as_deref().unwrap_or(&item.name);
                        assigned.insert(bind.to_string());
                    }
                }
                StmtKind::Assign { targets, .. } => {
                    for t in targets {
                        Self::collect_target_names(t, assigned);
                    }
                }
                StmtKind::AugAssign { target, .. } => {
                    Self::collect_target_names(target, assigned);
                }
                StmtKind::For {
                    target,
                    body,
                    orelse,
                    ..
                } => {
                    Self::collect_target_names(target, assigned);
                    Self::pre_scan_scope(body, assigned, globals, nonlocals);
                    Self::pre_scan_scope(orelse, assigned, globals, nonlocals);
                }
                StmtKind::If { branches, orelse } => {
                    for (_, b) in branches {
                        Self::pre_scan_scope(b, assigned, globals, nonlocals);
                    }
                    Self::pre_scan_scope(orelse, assigned, globals, nonlocals);
                }
                StmtKind::While { body, orelse, .. } => {
                    Self::pre_scan_scope(body, assigned, globals, nonlocals);
                    Self::pre_scan_scope(orelse, assigned, globals, nonlocals);
                }
                StmtKind::FuncDef { name, .. } => {
                    assigned.insert(name.clone());
                }
                StmtKind::ClassDef { name, .. } => {
                    assigned.insert(name.clone());
                }
                StmtKind::Try {
                    body,
                    handlers,
                    finally,
                } => {
                    Self::pre_scan_scope(body, assigned, globals, nonlocals);
                    for h in handlers {
                        if let Some(alias) = &h.name {
                            assigned.insert(alias.clone());
                        }
                        Self::pre_scan_scope(&h.body, assigned, globals, nonlocals);
                    }
                    Self::pre_scan_scope(finally, assigned, globals, nonlocals);
                }
                StmtKind::With { items, body } => {
                    for item in items {
                        if let Some(target) = &item.optional_vars {
                            Self::collect_target_names(target, assigned);
                        }
                    }
                    Self::pre_scan_scope(body, assigned, globals, nonlocals);
                }
                _ => {}
            }
        }
    }

    fn collect_target_names(expr: &Expr, out: &mut HashSet<String>) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                out.insert(name.clone());
            }
            ExprKind::Tuple(items) | ExprKind::List(items) => {
                for item in items {
                    Self::collect_target_names(item, out);
                }
            }
            _ => {}
        }
    }

    fn compile_stmt(&mut self, stmt: &Stmt) -> PyroResult<()> {
        let sp = stmt.span;
        match &stmt.kind {
            StmtKind::Pass => {}
            StmtKind::Global(_) => {
                // Processed during scope pre-scan.
            }
            StmtKind::Nonlocal(_) => {
                if self.cur_scope().is_module {
                    return Err(PyroError::syntax(
                        "nonlocal declaration not allowed at module level",
                        sp,
                    ));
                }
            }
            StmtKind::Import(items) => {
                for item in items {
                    let mod_idx = self.cur_chunk().add_name(&item.name);
                    self.cur_chunk()
                        .emit(OpCode::ImportModule(mod_idx), sp.line, sp.col);
                    let bind = item
                        .alias
                        .as_deref()
                        .unwrap_or_else(|| item.name.split('.').next().unwrap_or(&item.name));
                    self.emit_store_name(bind, sp);
                }
            }
            StmtKind::FromImport { module, items } => {
                let mod_idx = self.cur_chunk().add_name(module);
                for item in items {
                    let name_idx = self.cur_chunk().add_name(&item.name);
                    self.cur_chunk().emit(
                        OpCode::ImportFrom {
                            module_idx: mod_idx,
                            name_idx,
                        },
                        sp.line,
                        sp.col,
                    );
                    let bind = item.alias.as_deref().unwrap_or(&item.name);
                    self.emit_store_name(bind, sp);
                }
            }
            StmtKind::Expr(expr) => {
                self.compile_expr(expr)?;
                self.cur_chunk().emit(OpCode::Pop, sp.line, sp.col);
            }
            StmtKind::Assign { targets, value } => {
                self.compile_expr(value)?;
                if targets.len() == 1 {
                    self.compile_store_target(&targets[0])?;
                } else {
                    for (i, target) in targets.iter().enumerate() {
                        if i + 1 < targets.len() {
                            self.cur_chunk().emit(OpCode::Dup, sp.line, sp.col);
                        }
                        self.compile_store_target(target)?;
                    }
                }
            }
            StmtKind::AugAssign { target, op, value } => match &target.kind {
                ExprKind::Ident(name) => {
                    self.emit_load_name(name, target.span);
                    self.compile_expr(value)?;
                    self.emit_aug_binop(*op, sp);
                    self.emit_store_name(name, target.span);
                }
                ExprKind::Index { object, index } => {
                    // Evaluate container and index once before evaluating RHS.
                    self.compile_expr(object)?;
                    self.compile_expr(index)?;
                    self.cur_chunk().emit(OpCode::Dup2, sp.line, sp.col);
                    self.cur_chunk().emit(OpCode::LoadSubscript, sp.line, sp.col);
                    self.compile_expr(value)?;
                    self.emit_aug_binop(*op, sp);
                    // Stack: [obj, idx, new] -> Rot3 -> [new, obj, idx]
                    self.cur_chunk().emit(OpCode::Rot3, sp.line, sp.col);
                    self.cur_chunk().emit(OpCode::StoreSubscript, sp.line, sp.col);
                }
                ExprKind::Attr { object, attr } => {
                    self.compile_expr(object)?;
                    self.cur_chunk().emit(OpCode::Dup, sp.line, sp.col);
                    let name_idx = self.cur_chunk().add_name(attr);
                    self.cur_chunk().emit(OpCode::LoadAttr(name_idx), sp.line, sp.col);
                    self.compile_expr(value)?;
                    self.emit_aug_binop(*op, sp);
                    self.cur_chunk().emit(OpCode::Rot2, sp.line, sp.col);
                    self.cur_chunk().emit(OpCode::StoreAttr(name_idx), sp.line, sp.col);
                }
                _ => {
                    return Err(PyroError::syntax(
                        "invalid augmented assignment target",
                        target.span,
                    ));
                }
            },
            StmtKind::If { branches, orelse } => {
                let mut end_jumps = Vec::new();
                for (test, body) in branches {
                    self.compile_expr(test)?;
                    let false_jump = self
                        .cur_chunk()
                        .emit(OpCode::JumpIfFalse(0), test.span.line, test.span.col);
                    for s in body {
                        self.compile_stmt(s)?;
                    }
                    let end_jump = self.cur_chunk().emit(OpCode::Jump(0), sp.line, sp.col);
                    end_jumps.push(end_jump);
                    let next_ip = self.cur_chunk().code.len();
                    self.cur_chunk().patch_jump(false_jump, next_ip);
                }
                for s in orelse {
                    self.compile_stmt(s)?;
                }
                let end_ip = self.cur_chunk().code.len();
                for j in end_jumps {
                    self.cur_chunk().patch_jump(j, end_ip);
                }
            }
            StmtKind::While { test, body, orelse } => {
                let start_ip = self.cur_chunk().code.len();
                let try_depth = self.cur_scope().try_depth;
                self.cur_scope_mut().loops.push(LoopContext {
                    start_ip,
                    break_jumps: Vec::new(),
                    continue_jumps: Vec::new(),
                    try_depth,
                });
                self.compile_expr(test)?;
                let exit_jump = self
                    .cur_chunk()
                    .emit(OpCode::JumpIfFalse(0), test.span.line, test.span.col);
                for s in body {
                    self.compile_stmt(s)?;
                }
                self.cur_chunk()
                    .emit(OpCode::Jump(start_ip), sp.line, sp.col);
                let after_loop_ip = self.cur_chunk().code.len();
                self.cur_chunk().patch_jump(exit_jump, after_loop_ip);

                let ctx = self.cur_scope_mut().loops.pop().unwrap();
                for s in orelse {
                    self.compile_stmt(s)?;
                }
                let end_ip = self.cur_chunk().code.len();
                for j in ctx.break_jumps {
                    self.cur_chunk().patch_jump(j, end_ip);
                }
                for j in ctx.continue_jumps {
                    self.cur_chunk().patch_jump(j, start_ip);
                }
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
            } => {
                self.compile_expr(iter)?;
                self.cur_chunk().emit(OpCode::GetIter, sp.line, sp.col);
                let start_ip = self.cur_chunk().code.len();
                let try_depth = self.cur_scope().try_depth;
                self.cur_scope_mut().loops.push(LoopContext {
                    start_ip,
                    break_jumps: Vec::new(),
                    continue_jumps: Vec::new(),
                    try_depth,
                });
                let exit_jump = self
                    .cur_chunk()
                    .emit(OpCode::ForIter(0), sp.line, sp.col);
                self.compile_store_target(target)?;
                for s in body {
                    self.compile_stmt(s)?;
                }
                self.cur_chunk()
                    .emit(OpCode::Jump(start_ip), sp.line, sp.col);
                let after_loop_ip = self.cur_chunk().code.len();
                self.cur_chunk().patch_jump(exit_jump, after_loop_ip);
                // Pop the iterator after normal exhaustion.
                self.cur_chunk().emit(OpCode::Pop, sp.line, sp.col);

                let ctx = self.cur_scope_mut().loops.pop().unwrap();
                for s in orelse {
                    self.compile_stmt(s)?;
                }
                let end_ip = self.cur_chunk().code.len();
                // Break jumps skip orelse, so pop iterator before end_ip.
                if !ctx.break_jumps.is_empty() {
                    let skip_pop = self.cur_chunk().emit(OpCode::Jump(0), sp.line, sp.col);
                    let break_land = self.cur_chunk().code.len();
                    self.cur_chunk().emit(OpCode::Pop, sp.line, sp.col);
                    let final_end = self.cur_chunk().code.len();
                    self.cur_chunk().patch_jump(skip_pop, final_end);
                    for j in ctx.break_jumps {
                        self.cur_chunk().patch_jump(j, break_land);
                    }
                }
                for j in ctx.continue_jumps {
                    self.cur_chunk().patch_jump(j, start_ip);
                }
                let _ = end_ip;
            }
            StmtKind::Break => {
                let Some(ctx) = self.cur_scope().loops.last().cloned() else {
                    return Err(PyroError::syntax("'break' outside loop", sp));
                };
                let j = if self.cur_scope().try_depth > ctx.try_depth {
                    self.cur_chunk().emit(
                        OpCode::UnwindJump {
                            target_ip: 0,
                            target_try_depth: ctx.try_depth,
                        },
                        sp.line,
                        sp.col,
                    )
                } else {
                    self.cur_chunk().emit(OpCode::Jump(0), sp.line, sp.col)
                };
                self.cur_scope_mut().loops.last_mut().unwrap().break_jumps.push(j);
            }
            StmtKind::Continue => {
                let Some(ctx) = self.cur_scope().loops.last().cloned() else {
                    return Err(PyroError::syntax("'continue' outside loop", sp));
                };
                let start_ip = ctx.start_ip;
                if self.cur_scope().try_depth > ctx.try_depth {
                    self.cur_chunk().emit(
                        OpCode::UnwindJump {
                            target_ip: start_ip,
                            target_try_depth: ctx.try_depth,
                        },
                        sp.line,
                        sp.col,
                    );
                } else {
                    self.cur_chunk().emit(OpCode::Jump(start_ip), sp.line, sp.col);
                }
            }
            StmtKind::Return(val) => {
                if self.cur_scope().is_module {
                    return Err(PyroError::syntax("'return' outside function", sp));
                }
                if let Some(expr) = val {
                    self.compile_expr(expr)?;
                } else {
                    self.cur_chunk().emit(OpCode::LoadNone, sp.line, sp.col);
                }
                self.cur_chunk().emit(OpCode::Return, sp.line, sp.col);
            }
            StmtKind::FuncDef {
                name,
                params,
                kwonly_params,
                vararg,
                kwarg,
                body,
                decorators,
            } => {
                // Evaluate decorators top-to-bottom, then apply bottom-up (Python 3 order).
                for dec in decorators {
                    self.compile_expr(dec)?;
                }
                self.compile_function(
                    name,
                    params,
                    kwonly_params,
                    vararg.as_deref(),
                    kwarg.as_deref(),
                    body,
                    sp,
                )?;
                for dec in decorators.iter().rev() {
                    self.cur_chunk()
                        .emit(OpCode::CallPos(1), dec.span.line, dec.span.col);
                }
                self.emit_store_name(name, sp);
            }
            StmtKind::ClassDef {
                name,
                base,
                body,
                decorators,
            } => {
                for dec in decorators {
                    self.compile_expr(dec)?;
                }
                let has_base = if let Some(b) = base {
                    self.compile_expr(b)?;
                    true
                } else {
                    false
                };
                let name_idx = self.cur_chunk().add_name(name);
                self.cur_chunk().emit(
                    OpCode::BuildClass { has_base, name_idx },
                    sp.line,
                    sp.col,
                );
                for member in body {
                    match &member.kind {
                        StmtKind::Pass => {}
                        StmtKind::FuncDef {
                            name: mname,
                            params,
                            kwonly_params,
                            vararg,
                            kwarg,
                            body: mbody,
                            decorators: mdecs,
                        } => {
                            for dec in mdecs {
                                self.compile_expr(dec)?;
                            }
                            self.compile_function(
                                mname,
                                params,
                                kwonly_params,
                                vararg.as_deref(),
                                kwarg.as_deref(),
                                mbody,
                                member.span,
                            )?;
                            for dec in mdecs.iter().rev() {
                                self.cur_chunk().emit(
                                    OpCode::CallPos(1),
                                    dec.span.line,
                                    dec.span.col,
                                );
                            }
                            let midx = self.cur_chunk().add_name(mname);
                            self.cur_chunk()
                                .emit(OpCode::StoreMethod(midx), member.span.line, member.span.col);
                        }
                        StmtKind::Assign { targets, value } => {
                            if targets.len() == 1
                                && let ExprKind::Ident(attr) = &targets[0].kind
                            {
                                self.compile_expr(value)?;
                                let aidx = self.cur_chunk().add_name(attr);
                                self.cur_chunk().emit(
                                    OpCode::StoreMethod(aidx),
                                    member.span.line,
                                    member.span.col,
                                );
                            } else {
                                return Err(PyroError::syntax(
                                    "unsupported class body assignment",
                                    member.span,
                                ));
                            }
                        }
                        StmtKind::Expr(Expr {
                            kind: ExprKind::StrLit(_),
                            ..
                        }) => {
                            // Ignore class docstring.
                        }
                        _ => {
                            return Err(PyroError::syntax(
                                "unsupported statement in class body",
                                member.span,
                            ));
                        }
                    }
                }
                for dec in decorators.iter().rev() {
                    self.cur_chunk()
                        .emit(OpCode::CallPos(1), dec.span.line, dec.span.col);
                }
                self.emit_store_name(name, sp);
            }
            StmtKind::Raise { exc } => {
                if let Some(expr) = exc {
                    self.compile_expr(expr)?;
                    self.cur_chunk().emit(OpCode::Raise, sp.line, sp.col);
                } else {
                    self.cur_chunk().emit(OpCode::Reraise, sp.line, sp.col);
                }
            }
            StmtKind::Try {
                body,
                handlers,
                finally,
            } => {
                self.compile_try(body, handlers, finally, sp)?;
            }
            StmtKind::With { items, body } => {
                self.compile_with(items, body, sp)?;
            }
        }
        Ok(())
    }

    fn compile_try(
        &mut self,
        body: &[Stmt],
        handlers: &[crate::ast::ExceptHandler],
        finally: &[Stmt],
        sp: Span,
    ) -> PyroResult<()> {
        let has_except = !handlers.is_empty();
        let has_finally = !finally.is_empty();

        // Outer finally handler wraps try+except so finally runs on normal exit,
        // handled exceptions, unhandled exceptions, AND return statements.
        let setup_finally_idx = if has_finally {
            self.cur_scope_mut().try_depth += 1;
            Some(self.cur_chunk().emit(
                OpCode::SetupTry {
                    catch_ip: None,
                    finally_ip: Some(0),
                },
                sp.line,
                sp.col,
            ))
        } else {
            None
        };

        let setup_catch_idx = if has_except {
            self.cur_scope_mut().try_depth += 1;
            Some(self.cur_chunk().emit(
                OpCode::SetupTry {
                    catch_ip: Some(0),
                    finally_ip: None,
                },
                sp.line,
                sp.col,
            ))
        } else {
            None
        };

        for s in body {
            self.compile_stmt(s)?;
        }

        let mut after_except_jumps = Vec::new();
        if has_except {
            self.cur_chunk().emit(OpCode::PopTry, sp.line, sp.col);
            self.cur_scope_mut().try_depth -= 1;
            let skip_except = self.cur_chunk().emit(OpCode::Jump(0), sp.line, sp.col);
            after_except_jumps.push(skip_except);

            let catch_ip = self.cur_chunk().code.len();
            if let Some(idx) = setup_catch_idx {
                if let OpCode::SetupTry { catch_ip: cip, .. } = &mut self.cur_chunk().code[idx] {
                    *cip = Some(catch_ip);
                }
            }

            let mut matched_end_jumps = Vec::new();
            for h in handlers {
                let next_handler_jump = if let Some(et) = &h.exc_type {
                    let et_idx = self.cur_chunk().add_name(et);
                    self.cur_chunk()
                        .emit(OpCode::MatchException(et_idx), h.span.line, h.span.col);
                    Some(
                        self.cur_chunk()
                            .emit(OpCode::JumpIfFalse(0), h.span.line, h.span.col),
                    )
                } else {
                    None
                };

                if let Some(alias) = &h.name {
                    self.cur_chunk()
                        .emit(OpCode::LoadException, h.span.line, h.span.col);
                    self.emit_store_name(alias, h.span);
                }

                for s in &h.body {
                    self.compile_stmt(s)?;
                }
                let j = self.cur_chunk().emit(OpCode::Jump(0), h.span.line, h.span.col);
                matched_end_jumps.push(j);

                if let Some(nhj) = next_handler_jump {
                    let next_ip = self.cur_chunk().code.len();
                    self.cur_chunk().patch_jump(nhj, next_ip);
                }
            }

            // If no handler matched, re-raise the active exception.
            self.cur_chunk().emit(OpCode::Reraise, sp.line, sp.col);

            let after_handlers_ip = self.cur_chunk().code.len();
            for j in after_except_jumps {
                self.cur_chunk().patch_jump(j, after_handlers_ip);
            }
            for j in matched_end_jumps {
                self.cur_chunk().patch_jump(j, after_handlers_ip);
            }
        }

        if has_finally {
            // Normal exit pops the finally handler and runs the finally body with UnwindAction::None.
            self.cur_chunk().emit(OpCode::PopTry, sp.line, sp.col);
            self.cur_scope_mut().try_depth -= 1;
            let finally_ip = self.cur_chunk().code.len();
            if let Some(idx) = setup_finally_idx {
                if let OpCode::SetupTry {
                    finally_ip: fip, ..
                } = &mut self.cur_chunk().code[idx]
                {
                    *fip = Some(finally_ip);
                }
            }
            for s in finally {
                self.compile_stmt(s)?;
            }
            self.cur_chunk().emit(OpCode::EndFinally, sp.line, sp.col);
        }

        Ok(())
    }

    fn compile_with(
        &mut self,
        items: &[WithItem],
        body: &[Stmt],
        sp: Span,
    ) -> PyroResult<()> {
        if items.is_empty() {
            for s in body {
                self.compile_stmt(s)?;
            }
            return Ok(());
        }
        let item = &items[0];
        self.compile_expr(&item.context_expr)?;
        self.cur_chunk().emit(OpCode::WithEnter, sp.line, sp.col);
        if let Some(target) = &item.optional_vars {
            self.compile_store_target(target)?;
        } else {
            self.cur_chunk().emit(OpCode::Pop, sp.line, sp.col);
        }

        self.cur_scope_mut().try_depth += 1;
        let setup_idx = self.cur_chunk().emit(
            OpCode::SetupTry {
                catch_ip: None,
                finally_ip: Some(0),
            },
            sp.line,
            sp.col,
        );

        if items.len() > 1 {
            self.compile_with(&items[1..], body, sp)?;
        } else {
            for s in body {
                self.compile_stmt(s)?;
            }
        }

        self.cur_chunk().emit(OpCode::PopTry, sp.line, sp.col);
        self.cur_scope_mut().try_depth -= 1;

        let exit_ip = self.cur_chunk().code.len();
        if let OpCode::SetupTry {
            finally_ip: fip, ..
        } = &mut self.cur_chunk().code[setup_idx]
        {
            *fip = Some(exit_ip);
        }
        self.cur_chunk().emit(OpCode::WithExit, sp.line, sp.col);
        Ok(())
    }

    fn compile_function(
        &mut self,
        name: &str,
        params: &[Param],
        kwonly_params: &[Param],
        vararg: Option<&str>,
        kwarg: Option<&str>,
        body: &[Stmt],
        sp: Span,
    ) -> PyroResult<()> {
        // Evaluate positional defaults then keyword-only defaults in the enclosing scope.
        let mut default_count = 0u16;
        for p in params {
            if let Some(def) = &p.default {
                self.compile_expr(def)?;
                default_count += 1;
            }
        }
        let mut kwonly_default_count = 0u16;
        let mut kwonly_meta = Vec::with_capacity(kwonly_params.len());
        for p in kwonly_params {
            let has_def = if let Some(def) = &p.default {
                self.compile_expr(def)?;
                kwonly_default_count += 1;
                true
            } else {
                false
            };
            kwonly_meta.push((p.name.clone(), has_def));
        }

        let mut scope = Scope::new(name.to_string(), false);
        let mut all_param_names = HashSet::new();
        for p in params {
            if !all_param_names.insert(p.name.clone()) {
                return Err(PyroError::syntax(
                    format!("duplicate argument '{}' in function definition", p.name),
                    p.span,
                ));
            }
            scope.params.push(p.name.clone());
            scope.add_local(p.name.clone());
        }
        for p in kwonly_params {
            if !all_param_names.insert(p.name.clone()) {
                return Err(PyroError::syntax(
                    format!("duplicate argument '{}' in function definition", p.name),
                    p.span,
                ));
            }
            scope.add_local(p.name.clone());
        }
        let has_vararg = if let Some(va) = vararg {
            if !all_param_names.insert(va.to_string()) {
                return Err(PyroError::syntax(
                    format!("duplicate argument '{}' in function definition", va),
                    sp,
                ));
            }
            scope.add_local(va.to_string());
            true
        } else {
            false
        };
        let has_kwarg = if let Some(kw) = kwarg {
            if !all_param_names.insert(kw.to_string()) {
                return Err(PyroError::syntax(
                    format!("duplicate argument '{}' in function definition", kw),
                    sp,
                ));
            }
            scope.add_local(kw.to_string());
            true
        } else {
            false
        };
        let mut assigned = HashSet::new();
        let mut globals = HashSet::new();
        let mut nonlocals = HashSet::new();
        Self::pre_scan_scope(body, &mut assigned, &mut globals, &mut nonlocals);

        for g in &globals {
            if nonlocals.contains(g) {
                return Err(PyroError::syntax(
                    format!("name '{}' is nonlocal and global", g),
                    sp,
                ));
            }
            if all_param_names.contains(g) {
                return Err(PyroError::syntax(
                    format!("name '{}' is parameter and global", g),
                    sp,
                ));
            }
        }
        for nl in &nonlocals {
            if all_param_names.contains(nl) {
                return Err(PyroError::syntax(
                    format!("name '{}' is parameter and nonlocal", nl),
                    sp,
                ));
            }
        }

        scope.globals = globals;
        scope.nonlocals = nonlocals.clone();

        let mut sorted_names: Vec<String> = assigned.into_iter().collect();
        sorted_names.sort();
        for lname in sorted_names {
            if !scope.globals.contains(&lname) && !scope.nonlocals.contains(&lname) {
                scope.add_local(lname);
            }
        }

        self.scopes.push(scope);
        let scope_idx = self.scopes.len() - 1;
        let mut sorted_nonlocals: Vec<String> = nonlocals.into_iter().collect();
        sorted_nonlocals.sort();
        for nl in sorted_nonlocals {
            if self.resolve_upvalue(scope_idx, &nl).is_none() {
                self.scopes.pop();
                return Err(PyroError::syntax(
                    format!("no binding for nonlocal '{}' found", nl),
                    sp,
                ));
            }
        }

        for s in body {
            self.compile_stmt(s)?;
        }
        self.cur_chunk().emit(OpCode::LoadNone, sp.line, sp.col);
        self.cur_chunk().emit(OpCode::Return, sp.line, sp.col);
        let finished = self.scopes.pop().unwrap();

        let cell_vars: Vec<u16> = finished
            .locals
            .iter()
            .filter(|l| l.is_cell)
            .map(|l| l.slot)
            .collect();
        // Rewrite earlier LoadLocal/StoreLocal ops for slots that became cell vars
        // when nested functions compiled later in the body captured them.
        let mut chunk = finished.chunk;
        if !cell_vars.is_empty() {
            let cell_set: HashSet<u16> = cell_vars.iter().copied().collect();
            for op in &mut chunk.code {
                match *op {
                    OpCode::LoadLocal(slot) if cell_set.contains(&slot) => {
                        *op = OpCode::LoadCell(slot);
                    }
                    OpCode::StoreLocal(slot) if cell_set.contains(&slot) => {
                        *op = OpCode::StoreCell(slot);
                    }
                    _ => {}
                }
            }
        }
        let free_vars: Vec<UpvalueDesc> =
            finished.free_vars.iter().map(|(_, d)| *d).collect();
        let fc = FunctionCode {
            name: finished.name,
            params: finished.params,
            kwonly_params: kwonly_meta,
            has_vararg,
            has_kwarg,
            default_count: default_count as usize,
            local_count: finished.locals.len(),
            cell_vars,
            free_vars,
            chunk,
        };
        let code_idx = self.cur_chunk().add_const(Constant::Code(Box::new(fc)));
        self.cur_chunk().emit(
            OpCode::MakeFunction {
                code_idx,
                default_count,
                kwonly_default_count,
            },
            sp.line,
            sp.col,
        );
        Ok(())
    }

    fn compile_store_target(&mut self, target: &Expr) -> PyroResult<()> {
        let sp = target.span;
        match &target.kind {
            ExprKind::Ident(name) => {
                self.emit_store_name(name, sp);
            }
            ExprKind::Tuple(items) | ExprKind::List(items) => {
                self.cur_chunk()
                    .emit(OpCode::UnpackSequence(items.len() as u16), sp.line, sp.col);
                for item in items {
                    self.compile_store_target(item)?;
                }
            }
            ExprKind::Index { object, index } => {
                self.compile_expr(object)?;
                self.compile_expr(index)?;
                self.cur_chunk()
                    .emit(OpCode::StoreSubscript, sp.line, sp.col);
            }
            ExprKind::Attr { object, attr } => {
                self.compile_expr(object)?;
                let idx = self.cur_chunk().add_name(attr);
                self.cur_chunk().emit(OpCode::StoreAttr(idx), sp.line, sp.col);
            }
            _ => {
                return Err(PyroError::syntax("invalid assignment target", sp));
            }
        }
        Ok(())
    }

    fn compile_expr(&mut self, expr: &Expr) -> PyroResult<()> {
        let sp = expr.span;
        match &expr.kind {
            ExprKind::NoneLit => {
                self.cur_chunk().emit(OpCode::LoadNone, sp.line, sp.col);
            }
            ExprKind::BoolLit(true) => {
                self.cur_chunk().emit(OpCode::LoadTrue, sp.line, sp.col);
            }
            ExprKind::BoolLit(false) => {
                self.cur_chunk().emit(OpCode::LoadFalse, sp.line, sp.col);
            }
            ExprKind::IntLit(n) => {
                let idx = self.cur_chunk().add_const(Constant::Int(*n));
                self.cur_chunk()
                    .emit(OpCode::LoadConst(idx), sp.line, sp.col);
            }
            ExprKind::FloatLit(f) => {
                let idx = self.cur_chunk().add_const(Constant::Float(*f));
                self.cur_chunk()
                    .emit(OpCode::LoadConst(idx), sp.line, sp.col);
            }
            ExprKind::StrLit(s) => {
                let idx = self
                    .cur_chunk()
                    .add_const(Constant::Str(Rc::new(s.clone())));
                self.cur_chunk()
                    .emit(OpCode::LoadConst(idx), sp.line, sp.col);
            }
            ExprKind::FString(parts) => {
                for part in parts {
                    match part {
                        FStringExprPart::Literal(s) => {
                            let idx = self
                                .cur_chunk()
                                .add_const(Constant::Str(Rc::new(s.clone())));
                            self.cur_chunk()
                                .emit(OpCode::LoadConst(idx), sp.line, sp.col);
                        }
                        FStringExprPart::Expr(e) => {
                            self.compile_expr(e)?;
                        }
                    }
                }
                self.cur_chunk()
                    .emit(OpCode::BuildString(parts.len() as u16), sp.line, sp.col);
            }
            ExprKind::Ident(name) => {
                self.emit_load_name(name, sp);
            }
            ExprKind::List(items) => {
                for item in items {
                    self.compile_expr(item)?;
                }
                self.cur_chunk()
                    .emit(OpCode::BuildList(items.len() as u16), sp.line, sp.col);
            }
            ExprKind::ListComp { elt, clauses } => {
                self.compile_comprehension("<listcomp>", clauses, sp, |this, acc_slot| {
                    this.cur_chunk().emit(OpCode::LoadLocal(acc_slot), sp.line, sp.col);
                    this.compile_expr(elt)?;
                    this.cur_chunk().emit(OpCode::ListAppend, sp.line, sp.col);
                    Ok(())
                })?;
            }
            ExprKind::Tuple(items) => {
                for item in items {
                    self.compile_expr(item)?;
                }
                self.cur_chunk()
                    .emit(OpCode::BuildTuple(items.len() as u16), sp.line, sp.col);
            }
            ExprKind::Dict(entries) => {
                for (k, v) in entries {
                    self.compile_expr(k)?;
                    self.compile_expr(v)?;
                }
                self.cur_chunk()
                    .emit(OpCode::BuildDict(entries.len() as u16), sp.line, sp.col);
            }
            ExprKind::DictComp {
                key,
                value,
                clauses,
            } => {
                self.compile_comprehension("<dictcomp>", clauses, sp, |this, acc_slot| {
                    this.cur_chunk().emit(OpCode::LoadLocal(acc_slot), sp.line, sp.col);
                    this.compile_expr(key)?;
                    this.compile_expr(value)?;
                    this.cur_chunk().emit(OpCode::DictSet, sp.line, sp.col);
                    Ok(())
                })?;
            }
            ExprKind::Set(items) => {
                for item in items {
                    self.compile_expr(item)?;
                }
                self.cur_chunk()
                    .emit(OpCode::BuildSet(items.len() as u16), sp.line, sp.col);
            }
            ExprKind::SetComp { elt, clauses } => {
                self.compile_comprehension("<setcomp>", clauses, sp, |this, acc_slot| {
                    this.cur_chunk().emit(OpCode::LoadLocal(acc_slot), sp.line, sp.col);
                    this.compile_expr(elt)?;
                    this.cur_chunk().emit(OpCode::SetAdd, sp.line, sp.col);
                    Ok(())
                })?;
            }
            ExprKind::Unary { op, operand } => {
                self.compile_expr(operand)?;
                let code = match op {
                    UnaryOp::Neg => OpCode::UnaryNeg,
                    UnaryOp::Pos => OpCode::UnaryPos,
                    UnaryOp::Not => OpCode::UnaryNot,
                };
                self.cur_chunk().emit(code, sp.line, sp.col);
            }
            ExprKind::Binary { op, left, right } => {
                self.compile_expr(left)?;
                self.compile_expr(right)?;
                self.emit_binop(*op, sp);
            }
            ExprKind::BoolOp { op, values } => {
                let mut end_jumps = Vec::new();
                for (i, val) in values.iter().enumerate() {
                    self.compile_expr(val)?;
                    if i + 1 < values.len() {
                        let jump_op = match op {
                            BoolOp::And => OpCode::JumpIfFalseOrPop(0),
                            BoolOp::Or => OpCode::JumpIfTrueOrPop(0),
                        };
                        let j = self.cur_chunk().emit(jump_op, val.span.line, val.span.col);
                        end_jumps.push(j);
                    }
                }
                let end_ip = self.cur_chunk().code.len();
                for j in end_jumps {
                    self.cur_chunk().patch_jump(j, end_ip);
                }
            }
            ExprKind::Compare {
                left,
                ops,
                comparators,
            } => {
                self.compile_expr(left)?;
                if ops.len() == 1 {
                    self.compile_expr(&comparators[0])?;
                    self.emit_cmpop(ops[0], sp);
                } else {
                    // Chained comparisons: evaluate each middle operand once and short-circuit.
                    let mut false_jumps = Vec::new();
                    for (i, (op, rhs)) in ops.iter().zip(comparators.iter()).enumerate() {
                        let is_last = i + 1 == ops.len();
                        self.compile_expr(rhs)?;
                        if !is_last {
                            self.cur_chunk().emit(OpCode::Dup, sp.line, sp.col);
                            self.cur_chunk().emit(OpCode::Rot3, sp.line, sp.col);
                            // Stack: [rhs, left, rhs]
                            self.emit_cmpop(*op, sp);
                            let fj = self
                                .cur_chunk()
                                .emit(OpCode::JumpIfFalseOrPop(0), sp.line, sp.col);
                            false_jumps.push(fj);
                        } else {
                            self.emit_cmpop(*op, sp);
                        }
                    }
                    let end_ip = self.cur_chunk().code.len();
                    if !false_jumps.is_empty() {
                        let skip_cleanup =
                            self.cur_chunk().emit(OpCode::Jump(0), sp.line, sp.col);
                        let cleanup_ip = self.cur_chunk().code.len();
                        // Stack has [rhs, False]; swap and drop rhs, leaving False.
                        self.cur_chunk().emit(OpCode::Rot2, sp.line, sp.col);
                        self.cur_chunk().emit(OpCode::Pop, sp.line, sp.col);
                        let final_ip = self.cur_chunk().code.len();
                        self.cur_chunk().patch_jump(skip_cleanup, final_ip);
                        for fj in false_jumps {
                            self.cur_chunk().patch_jump(fj, cleanup_ip);
                        }
                    }
                    let _ = end_ip;
                }
            }
            ExprKind::IfExpr { test, body, orelse } => {
                self.compile_expr(test)?;
                let false_jump = self
                    .cur_chunk()
                    .emit(OpCode::JumpIfFalse(0), sp.line, sp.col);
                self.compile_expr(body)?;
                let end_jump = self.cur_chunk().emit(OpCode::Jump(0), sp.line, sp.col);
                let else_ip = self.cur_chunk().code.len();
                self.cur_chunk().patch_jump(false_jump, else_ip);
                self.compile_expr(orelse)?;
                let end_ip = self.cur_chunk().code.len();
                self.cur_chunk().patch_jump(end_jump, end_ip);
            }
            ExprKind::Lambda {
                params,
                kwonly_params,
                vararg,
                kwarg,
                body,
            } => {
                let ret_stmt = Stmt::new(StmtKind::Return(Some((**body).clone())), sp);
                self.compile_function(
                    "<lambda>",
                    params,
                    kwonly_params,
                    vararg.as_deref(),
                    kwarg.as_deref(),
                    &[ret_stmt],
                    sp,
                )?;
            }
            ExprKind::Call { func, args } => {
                self.compile_expr(func)?;
                let has_unpack = args
                    .iter()
                    .any(|a| matches!(a.kind, CallArgKind::Starred | CallArgKind::DoubleStarred));
                if has_unpack {
                    let mut arg_ops = Vec::with_capacity(args.len());
                    for arg in args {
                        self.compile_expr(&arg.value)?;
                        let op = match &arg.kind {
                            CallArgKind::Positional => CallArgOp::Positional,
                            CallArgKind::Keyword(name) => CallArgOp::Keyword(name.clone()),
                            CallArgKind::Starred => CallArgOp::Starred,
                            CallArgKind::DoubleStarred => CallArgOp::DoubleStarred,
                        };
                        arg_ops.push(op);
                    }
                    self.cur_chunk()
                        .emit(OpCode::CallEx { args: arg_ops }, sp.line, sp.col);
                } else {
                    let mut pos_count = 0u16;
                    let mut kw_names = Vec::new();
                    for arg in args {
                        self.compile_expr(&arg.value)?;
                        match &arg.kind {
                            CallArgKind::Positional => pos_count += 1,
                            CallArgKind::Keyword(name) => kw_names.push(name.clone()),
                            _ => unreachable!(),
                        }
                    }
                    if kw_names.is_empty() {
                        self.cur_chunk()
                            .emit(OpCode::CallPos(pos_count), sp.line, sp.col);
                    } else {
                        self.cur_chunk().emit(
                            OpCode::Call {
                                pos_count,
                                kw_names,
                            },
                            sp.line,
                            sp.col,
                        );
                    }
                }
            }
            ExprKind::Index { object, index } => {
                self.compile_expr(object)?;
                self.compile_expr(index)?;
                self.cur_chunk()
                    .emit(OpCode::LoadSubscript, sp.line, sp.col);
            }
            ExprKind::Slice {
                object,
                start,
                stop,
                step,
            } => {
                self.compile_expr(object)?;
                if let Some(s) = start {
                    self.compile_expr(s)?;
                } else {
                    self.cur_chunk().emit(OpCode::LoadNone, sp.line, sp.col);
                }
                if let Some(e) = stop {
                    self.compile_expr(e)?;
                } else {
                    self.cur_chunk().emit(OpCode::LoadNone, sp.line, sp.col);
                }
                if let Some(st) = step {
                    self.compile_expr(st)?;
                } else {
                    self.cur_chunk().emit(OpCode::LoadNone, sp.line, sp.col);
                }
                self.cur_chunk().emit(OpCode::Slice, sp.line, sp.col);
            }
            ExprKind::Attr { object, attr } => {
                self.compile_expr(object)?;
                let idx = self.cur_chunk().add_name(attr);
                self.cur_chunk().emit(OpCode::LoadAttr(idx), sp.line, sp.col);
            }
        }
        Ok(())
    }

    /// Compiles a list or dict comprehension in its own nested scope so loop variables
    /// never leak, while evaluating the outermost iterable in the enclosing scope.
    fn compile_comprehension<F>(
        &mut self,
        label: &str,
        clauses: &[CompClause],
        sp: Span,
        emit_body: F,
    ) -> PyroResult<()>
    where
        F: FnOnce(&mut Self, u16) -> PyroResult<()>,
    {
        // Evaluate outermost iterable in the enclosing scope (Python 3 semantics).
        self.compile_expr(&clauses[0].iter)?;

        let mut scope = Scope::new(label.to_string(), false);
        scope.params.push(".0".to_string());
        scope.add_local(".0".to_string());
        let acc_slot = scope.add_local(".acc".to_string());

        let mut targets = HashSet::new();
        for c in clauses {
            Self::collect_target_names(&c.target, &mut targets);
        }
        let mut sorted_targets: Vec<String> = targets.into_iter().collect();
        sorted_targets.sort();
        for t in sorted_targets {
            scope.add_local(t);
        }

        self.scopes.push(scope);
        if label == "<dictcomp>" {
            self.cur_chunk().emit(OpCode::BuildDict(0), sp.line, sp.col);
        } else if label == "<setcomp>" {
            self.cur_chunk().emit(OpCode::BuildSet(0), sp.line, sp.col);
        } else {
            self.cur_chunk().emit(OpCode::BuildList(0), sp.line, sp.col);
        }
        self.cur_chunk().emit(OpCode::StoreLocal(acc_slot), sp.line, sp.col);

        self.compile_comp_clauses(clauses, 0, acc_slot, sp, Some(emit_body))?;

        self.cur_chunk().emit(OpCode::LoadLocal(acc_slot), sp.line, sp.col);
        self.cur_chunk().emit(OpCode::Return, sp.line, sp.col);
        let finished = self.scopes.pop().unwrap();

        let cell_vars: Vec<u16> = finished
            .locals
            .iter()
            .filter(|l| l.is_cell)
            .map(|l| l.slot)
            .collect();
        let mut chunk = finished.chunk;
        if !cell_vars.is_empty() {
            let cell_set: HashSet<u16> = cell_vars.iter().copied().collect();
            for op in &mut chunk.code {
                match *op {
                    OpCode::LoadLocal(slot) if cell_set.contains(&slot) => {
                        *op = OpCode::LoadCell(slot);
                    }
                    OpCode::StoreLocal(slot) if cell_set.contains(&slot) => {
                        *op = OpCode::StoreCell(slot);
                    }
                    _ => {}
                }
            }
        }
        let free_vars: Vec<UpvalueDesc> =
            finished.free_vars.iter().map(|(_, d)| *d).collect();
        let fc = FunctionCode {
            name: finished.name,
            params: finished.params,
            kwonly_params: Vec::new(),
            has_vararg: false,
            has_kwarg: false,
            default_count: 0,
            local_count: finished.locals.len(),
            cell_vars,
            free_vars,
            chunk,
        };
        let code_idx = self.cur_chunk().add_const(Constant::Code(Box::new(fc)));
        self.cur_chunk().emit(
            OpCode::MakeFunction {
                code_idx,
                default_count: 0,
                kwonly_default_count: 0,
            },
            sp.line,
            sp.col,
        );
        // Stack: [iter_val, comp_fn] -> Rot2 -> [comp_fn, iter_val]
        self.cur_chunk().emit(OpCode::Rot2, sp.line, sp.col);
        self.cur_chunk().emit(OpCode::CallPos(1), sp.line, sp.col);
        Ok(())
    }

    fn compile_comp_clauses<F>(
        &mut self,
        clauses: &[CompClause],
        idx: usize,
        acc_slot: u16,
        sp: Span,
        emit_body: Option<F>,
    ) -> PyroResult<()>
    where
        F: FnOnce(&mut Self, u16) -> PyroResult<()>,
    {
        if idx == clauses.len() {
            if let Some(f) = emit_body {
                f(self, acc_slot)?;
            }
            return Ok(());
        }
        let clause = &clauses[idx];
        if idx == 0 {
            self.cur_chunk().emit(OpCode::LoadLocal(0), sp.line, sp.col);
        } else {
            self.compile_expr(&clause.iter)?;
        }
        self.cur_chunk().emit(OpCode::GetIter, sp.line, sp.col);
        let start_ip = self.cur_chunk().code.len();
        let exit_jump = self.cur_chunk().emit(OpCode::ForIter(0), sp.line, sp.col);
        self.compile_store_target(&clause.target)?;

        let mut skip_jumps = Vec::new();
        for cond in &clause.ifs {
            self.compile_expr(cond)?;
            let fj = self
                .cur_chunk()
                .emit(OpCode::JumpIfFalse(0), cond.span.line, cond.span.col);
            skip_jumps.push(fj);
        }

        self.compile_comp_clauses(clauses, idx + 1, acc_slot, sp, emit_body)?;

        let next_ip = self.cur_chunk().code.len();
        for sj in skip_jumps {
            self.cur_chunk().patch_jump(sj, next_ip);
        }
        self.cur_chunk().emit(OpCode::Jump(start_ip), sp.line, sp.col);
        let end_ip = self.cur_chunk().code.len();
        self.cur_chunk().patch_jump(exit_jump, end_ip);
        self.cur_chunk().emit(OpCode::Pop, sp.line, sp.col);
        Ok(())
    }

    fn emit_aug_binop(&mut self, op: BinOp, sp: Span) {
        if op == BinOp::Add {
            self.cur_chunk().emit(OpCode::InplaceAdd, sp.line, sp.col);
        } else {
            self.emit_binop(op, sp);
        }
    }

    fn emit_binop(&mut self, op: BinOp, sp: Span) {
        let code = match op {
            BinOp::Add => OpCode::Add,
            BinOp::Sub => OpCode::Sub,
            BinOp::Mul => OpCode::Mul,
            BinOp::Div => OpCode::Div,
            BinOp::FloorDiv => OpCode::FloorDiv,
            BinOp::Mod => OpCode::Mod,
            BinOp::Pow => OpCode::Pow,
            BinOp::BitOr => OpCode::BitOr,
            BinOp::BitXor => OpCode::BitXor,
            BinOp::BitAnd => OpCode::BitAnd,
        };
        self.cur_chunk().emit(code, sp.line, sp.col);
    }

    fn emit_cmpop(&mut self, op: CmpOp, sp: Span) {
        let code = match op {
            CmpOp::Eq => OpCode::CmpEq,
            CmpOp::NotEq => OpCode::CmpNotEq,
            CmpOp::Lt => OpCode::CmpLt,
            CmpOp::LtEq => OpCode::CmpLtEq,
            CmpOp::Gt => OpCode::CmpGt,
            CmpOp::GtEq => OpCode::CmpGtEq,
            CmpOp::In => OpCode::CmpIn,
            CmpOp::NotIn => OpCode::CmpNotIn,
            CmpOp::Is => OpCode::CmpIs,
            CmpOp::IsNot => OpCode::CmpIsNot,
        };
        self.cur_chunk().emit(code, sp.line, sp.col);
    }
}
