//! Minimal Stage-2 Cranelift JIT lowering slice for Oxpy.
//!
//! Consumes `oxpyc`'s crate-root contract (`SourceKind`, `BackendKind`,
//! `CACHE_FORMAT_VERSION`, `VERIFIER_CONTRACT_VERSION`, `verify_program`,
//! `toolchain_fingerprint_with_backend`, and `SourceMap`) and links `oxpy-rt`
//! C-ABI helpers while keeping `oxpyc` strictly zero-dependency.

use std::collections::HashMap;
use std::path::Path;

use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{AbiParam, InstBuilder, Signature, Type, Value, types};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{FuncId, Linkage, Module};
use oxpy_rt::{oxpy_rt_floor_div_i64, oxpy_rt_mod_i64};
use oxpyc::ast::{AssignOp, BinaryOp, Expr, FnDef, Item, Stmt, TypeExpr, UnaryOp};
use oxpyc::{
    BackendKind, CACHE_FORMAT_VERSION, SourceKind, SourceMap, VERIFIER_CONTRACT_VERSION,
    toolchain_fingerprint_with_backend, toolchain_fingerprint_with_source_kind, verify_program,
};

/// Returns the shared wire-format and verifier contract versions compiled into this backend.
pub fn contract_versions() -> (u32, u32) {
    (CACHE_FORMAT_VERSION, VERIFIER_CONTRACT_VERSION)
}

/// Computes a Stage-2 Cranelift cache fingerprint distinct from `BackendKind::RustcStage1`.
pub fn stage2_cache_fingerprint(source_kind: SourceKind, target_isa: Option<&str>) -> u64 {
    let rustflags = std::env::var("RUSTFLAGS").ok();
    let encoded = std::env::var("CARGO_ENCODED_RUSTFLAGS").ok();
    let target = std::env::var("TARGET").ok();
    let _base = toolchain_fingerprint_with_backend(
        BackendKind::CraneliftStage2,
        rustflags.as_deref(),
        encoded.as_deref(),
        target.as_deref(),
        target_isa,
    );
    toolchain_fingerprint_with_source_kind(
        BackendKind::CraneliftStage2,
        source_kind,
        rustflags.as_deref(),
        encoded.as_deref(),
        target.as_deref(),
        target_isa,
    )
}

/// Owns a finalized Cranelift JIT module and exposes compiled `i64` functions.
pub struct CompiledJitModule {
    module: JITModule,
    functions: HashMap<String, (FuncId, usize)>,
}

impl CompiledJitModule {
    /// Invokes a compiled pure-`i64` function with 0 to 2 arguments.
    pub fn call_i64(&self, name: &str, args: &[i64]) -> Result<i64, String> {
        let &(func_id, arity) = self
            .functions
            .get(name)
            .ok_or_else(|| format!("compiled function '{name}' not found"))?;
        if args.len() != arity {
            return Err(format!(
                "function '{name}' expects {arity} argument(s), got {}",
                args.len()
            ));
        }
        let code_ptr = self.module.get_finalized_function(func_id);
        // SAFETY: `compile_i64_slice` declares every compiled function with `CallConv`
        // matching the host C ABI, `arity` `I64` parameters, and one `I64` return value.
        let result = unsafe {
            match arity {
                0 => {
                    let f: extern "C" fn() -> i64 = std::mem::transmute(code_ptr);
                    f()
                }
                1 => {
                    let f: extern "C" fn(i64) -> i64 = std::mem::transmute(code_ptr);
                    f(args[0])
                }
                2 => {
                    let f: extern "C" fn(i64, i64) -> i64 = std::mem::transmute(code_ptr);
                    f(args[0], args[1])
                }
                other => return Err(format!("unsupported JIT arity {other} (slice-0 supports 0..=2)")),
            }
        };
        Ok(result)
    }
}

/// Resolves, verifies via `oxpyc::verify_program`, and JIT-compiles pure `i64` functions.
///
/// Supported slice-0 subset:
/// - Functions taking 0..=2 `int`/`i64` parameters and returning `int`/`i64`.
/// - `i64` and `bool` literals, locals, `=`, `+=`, `-=`, `*=`, `/=`, `%=`.
/// - `+`, `-`, `*`, `//` (`oxpy_rt_floor_div_i64`), `%` (`oxpy_rt_mod_i64`), comparisons, `and`/`or`/`not`.
/// - `if`/`elif`/`else`, conditional expressions, `return`, and `pass`.
pub fn compile_i64_slice(path: &Path, source: &str) -> Result<CompiledJitModule, String> {
    let _source_kind = SourceKind::from_path(path)?;
    let mut source_map = SourceMap::new();
    let ir = oxpyc::resolver::resolve_program(path, source.to_string(), &mut source_map, None)
        .map_err(|diags| {
            diags
                .iter()
                .map(|d| d.render(&source_map))
                .collect::<Vec<_>>()
                .join("\n")
        })?;

    verify_program(&ir).map_err(|diags| {
        diags
            .iter()
            .map(|d| d.render(&source_map))
            .collect::<Vec<_>>()
            .join("\n")
    })?;

    let mut builder = JITBuilder::new(cranelift_module::default_libcall_names())
        .map_err(|e| format!("failed to initialize Cranelift JITBuilder: {e}"))?;
    builder.symbol(
        "oxpy_rt_floor_div_i64",
        oxpy_rt_floor_div_i64 as *const u8,
    );
    builder.symbol("oxpy_rt_mod_i64", oxpy_rt_mod_i64 as *const u8);

    let mut module = JITModule::new(builder);
    let mut ctx = module.make_context();
    let mut fn_ctx = FunctionBuilderContext::new();

    let floor_div_id = declare_bin_helper(&mut module, "oxpy_rt_floor_div_i64")?;
    let mod_id = declare_bin_helper(&mut module, "oxpy_rt_mod_i64")?;

    let mut functions = HashMap::new();

    for item in &ir.root_module.items {
        let Item::Function(f) = item else {
            return Err("slice-0 Cranelift backend supports only top-level `def` items".into());
        };
        let func_id = lower_function(
            &mut module,
            &mut ctx,
            &mut fn_ctx,
            f,
            floor_div_id,
            mod_id,
        )?;
        functions.insert(f.name.clone(), (func_id, f.params.len()));
    }

    module
        .finalize_definitions()
        .map_err(|e| format!("failed to finalize Cranelift JIT definitions: {e}"))?;

    Ok(CompiledJitModule { module, functions })
}

fn declare_bin_helper(module: &mut JITModule, name: &str) -> Result<FuncId, String> {
    let mut sig = module.make_signature();
    sig.params.push(AbiParam::new(types::I64));
    sig.params.push(AbiParam::new(types::I64));
    sig.returns.push(AbiParam::new(types::I64));
    module
        .declare_function(name, Linkage::Import, &sig)
        .map_err(|e| format!("failed to declare runtime helper '{name}': {e}"))
}

fn is_i64_type(ty: &TypeExpr) -> bool {
    matches!(
        ty,
        TypeExpr::Named { path, args, .. }
            if args.is_empty() && path.last().is_some_and(|n| n == "int" || n == "i64")
    )
}

fn lower_function(
    module: &mut JITModule,
    ctx: &mut cranelift_codegen::Context,
    fn_ctx: &mut FunctionBuilderContext,
    f: &FnDef,
    floor_div_id: FuncId,
    mod_id: FuncId,
) -> Result<FuncId, String> {
    if f.params.len() > 2 {
        return Err(format!(
            "function '{}' has {} parameters (slice-0 supports 0..=2)",
            f.name,
            f.params.len()
        ));
    }
    for p in &f.params {
        if !p.ty.as_ref().is_some_and(is_i64_type) {
            return Err(format!(
                "parameter '{}' in '{}' must be typed `int` or `i64` in slice-0",
                p.name, f.name
            ));
        }
    }
    if !f.ret_type.as_ref().is_some_and(is_i64_type) {
        return Err(format!(
            "function '{}' must declare return type `int` or `i64` in slice-0",
            f.name
        ));
    }

    let mut sig: Signature = module.make_signature();
    for _ in &f.params {
        sig.params.push(AbiParam::new(types::I64));
    }
    sig.returns.push(AbiParam::new(types::I64));

    let func_id = module
        .declare_function(&f.name, Linkage::Export, &sig)
        .map_err(|e| format!("failed to declare '{}': {e}", f.name))?;

    ctx.func.signature = sig;
    let floor_div_ref = module.declare_func_in_func(floor_div_id, &mut ctx.func);
    let mod_ref = module.declare_func_in_func(mod_id, &mut ctx.func);

    {
        let mut fb = FunctionBuilder::new(&mut ctx.func, fn_ctx);
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        fb.seal_block(entry);

        let mut lowerer = FnLowerer {
            fb,
            vars: HashMap::new(),
            next_var: 0,
            floor_div_ref,
            mod_ref,
        };

        for (i, p) in f.params.iter().enumerate() {
            let val = lowerer.fb.block_params(entry)[i];
            let var = lowerer.define_var(&p.name, types::I64);
            lowerer.fb.def_var(var, val);
        }

        let terminated = lowerer.lower_block(&f.body)?;
        if !terminated {
            let zero = lowerer.fb.ins().iconst(types::I64, 0);
            lowerer.fb.ins().return_(&[zero]);
        }
        lowerer.fb.finalize(module.isa().frontend_config());
    }

    module
        .define_function(func_id, ctx)
        .map_err(|e| format!("failed to compile '{}': {e}", f.name))?;
    module.clear_context(ctx);
    Ok(func_id)
}

struct FnLowerer<'a> {
    fb: FunctionBuilder<'a>,
    vars: HashMap<String, Variable>,
    next_var: usize,
    floor_div_ref: cranelift_codegen::ir::FuncRef,
    mod_ref: cranelift_codegen::ir::FuncRef,
}

impl<'a> FnLowerer<'a> {
    fn define_var(&mut self, name: &str, ty: Type) -> Variable {
        if let Some(&existing) = self.vars.get(name) {
            return existing;
        }
        let var = self.fb.declare_var(ty);
        self.next_var += 1;
        self.vars.insert(name.to_string(), var);
        var
    }

    fn lower_block(&mut self, stmts: &[Stmt]) -> Result<bool, String> {
        for stmt in stmts {
            if self.lower_stmt(stmt)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn lower_stmt(&mut self, stmt: &Stmt) -> Result<bool, String> {
        match stmt {
            Stmt::Pass(_) => Ok(false),
            Stmt::Let { name, value, .. } => {
                let val = self.lower_expr(value)?;
                let var = self.define_var(name, types::I64);
                self.fb.def_var(var, val);
                Ok(false)
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                let Expr::Ident(name, _) = target else {
                    return Err("slice-0 supports only identifier assignments".into());
                };
                let rhs = self.lower_expr(value)?;
                let new_val = match op {
                    AssignOp::Assign => rhs,
                    AssignOp::AddAssign => {
                        let cur = self.read_var(name)?;
                        self.fb.ins().iadd(cur, rhs)
                    }
                    AssignOp::SubAssign => {
                        let cur = self.read_var(name)?;
                        self.fb.ins().isub(cur, rhs)
                    }
                    AssignOp::MulAssign => {
                        let cur = self.read_var(name)?;
                        self.fb.ins().imul(cur, rhs)
                    }
                    AssignOp::DivAssign => {
                        let cur = self.read_var(name)?;
                        let call = self.fb.ins().call(self.floor_div_ref, &[cur, rhs]);
                        self.fb.inst_results(call)[0]
                    }
                    AssignOp::ModAssign => {
                        let cur = self.read_var(name)?;
                        let call = self.fb.ins().call(self.mod_ref, &[cur, rhs]);
                        self.fb.inst_results(call)[0]
                    }
                };
                let var = self.define_var(name, types::I64);
                self.fb.def_var(var, new_val);
                Ok(false)
            }
            Stmt::Return { value, .. } => {
                let val = match value {
                    Some(v) => self.lower_expr(v)?,
                    None => self.fb.ins().iconst(types::I64, 0),
                };
                self.fb.ins().return_(&[val]);
                Ok(true)
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => self.lower_if(branches, else_body.as_deref()),
            _ => Err("unsupported statement in slice-0 Cranelift backend".into()),
        }
    }

    fn lower_if(
        &mut self,
        branches: &[(Expr, Vec<Stmt>)],
        else_body: Option<&[Stmt]>,
    ) -> Result<bool, String> {
        if branches.is_empty() {
            return match else_body {
                Some(eb) => self.lower_block(eb),
                None => Ok(false),
            };
        }

        let merge_block = self.fb.create_block();
        let mut all_terminated = true;
        let mut any_reaches_merge = false;

        for (i, (cond, body)) in branches.iter().enumerate() {
            let cond_val = self.lower_expr(cond)?;
            let cond_bool = self.to_bool_i8(cond_val);
            let then_block = self.fb.create_block();
            let next_block = if i + 1 < branches.len() || else_body.is_some() {
                self.fb.create_block()
            } else {
                any_reaches_merge = true;
                all_terminated = false;
                merge_block
            };

            self.fb
                .ins()
                .brif(cond_bool, then_block, &[], next_block, &[]);

            self.fb.switch_to_block(then_block);
            self.fb.seal_block(then_block);
            let then_term = self.lower_block(body)?;
            if !then_term {
                self.fb.ins().jump(merge_block, &[]);
                any_reaches_merge = true;
                all_terminated = false;
            }

            if next_block != merge_block {
                self.fb.switch_to_block(next_block);
                self.fb.seal_block(next_block);
            }
        }

        if let Some(eb) = else_body {
            let else_term = self.lower_block(eb)?;
            if !else_term {
                self.fb.ins().jump(merge_block, &[]);
                any_reaches_merge = true;
                all_terminated = false;
            }
        }

        if any_reaches_merge {
            self.fb.switch_to_block(merge_block);
            self.fb.seal_block(merge_block);
            Ok(false)
        } else {
            // Merge block is unreachable because every branch returned.
            self.fb.seal_block(merge_block);
            Ok(all_terminated)
        }
    }

    fn read_var(&mut self, name: &str) -> Result<Value, String> {
        let var = *self
            .vars
            .get(name)
            .ok_or_else(|| format!("undefined variable '{name}' in slice-0"))?;
        Ok(self.fb.use_var(var))
    }

    fn to_bool_i8(&mut self, val: Value) -> Value {
        let zero = self.fb.ins().iconst(types::I64, 0);
        self.fb.ins().icmp(IntCC::NotEqual, val, zero)
    }

    fn lower_expr(&mut self, expr: &Expr) -> Result<Value, String> {
        match expr {
            Expr::Int(raw, _) => {
                let cleaned = raw.replace('_', "");
                let parsed: i64 = cleaned
                    .parse()
                    .map_err(|e| format!("invalid integer literal '{raw}': {e}"))?;
                Ok(self.fb.ins().iconst(types::I64, parsed))
            }
            Expr::Bool(b, _) => Ok(self.fb.ins().iconst(types::I64, if *b { 1 } else { 0 })),
            Expr::Ident(name, _) => self.read_var(name),
            Expr::Unary { op, expr: inner, .. } => {
                let v = self.lower_expr(inner)?;
                match op {
                    UnaryOp::Neg => Ok(self.fb.ins().ineg(v)),
                    UnaryOp::Not => {
                        let zero = self.fb.ins().iconst(types::I64, 0);
                        let is_zero = self.fb.ins().icmp(IntCC::Equal, v, zero);
                        Ok(self.fb.ins().uextend(types::I64, is_zero))
                    }
                    UnaryOp::BitNot => Ok(self.fb.ins().bnot(v)),
                }
            }
            Expr::Binary {
                left, op, right, ..
            } => {
                let l = self.lower_expr(left)?;
                let r = self.lower_expr(right)?;
                let val = match op {
                    BinaryOp::Add => self.fb.ins().iadd(l, r),
                    BinaryOp::Sub => self.fb.ins().isub(l, r),
                    BinaryOp::Mul => self.fb.ins().imul(l, r),
                    BinaryOp::FloorDiv | BinaryOp::Div => {
                        let call = self.fb.ins().call(self.floor_div_ref, &[l, r]);
                        self.fb.inst_results(call)[0]
                    }
                    BinaryOp::Mod => {
                        let call = self.fb.ins().call(self.mod_ref, &[l, r]);
                        self.fb.inst_results(call)[0]
                    }
                    BinaryOp::Eq => {
                        let b = self.fb.ins().icmp(IntCC::Equal, l, r);
                        self.fb.ins().uextend(types::I64, b)
                    }
                    BinaryOp::NotEq => {
                        let b = self.fb.ins().icmp(IntCC::NotEqual, l, r);
                        self.fb.ins().uextend(types::I64, b)
                    }
                    BinaryOp::Lt => {
                        let b = self.fb.ins().icmp(IntCC::SignedLessThan, l, r);
                        self.fb.ins().uextend(types::I64, b)
                    }
                    BinaryOp::LtEq => {
                        let b = self.fb.ins().icmp(IntCC::SignedLessThanOrEqual, l, r);
                        self.fb.ins().uextend(types::I64, b)
                    }
                    BinaryOp::Gt => {
                        let b = self.fb.ins().icmp(IntCC::SignedGreaterThan, l, r);
                        self.fb.ins().uextend(types::I64, b)
                    }
                    BinaryOp::GtEq => {
                        let b = self.fb.ins().icmp(IntCC::SignedGreaterThanOrEqual, l, r);
                        self.fb.ins().uextend(types::I64, b)
                    }
                    BinaryOp::And => {
                        let lb = self.to_bool_i8(l);
                        let rb = self.to_bool_i8(r);
                        let both = self.fb.ins().band(lb, rb);
                        self.fb.ins().uextend(types::I64, both)
                    }
                    BinaryOp::Or => {
                        let lb = self.to_bool_i8(l);
                        let rb = self.to_bool_i8(r);
                        let any = self.fb.ins().bor(lb, rb);
                        self.fb.ins().uextend(types::I64, any)
                    }
                    BinaryOp::BitAnd => self.fb.ins().band(l, r),
                    BinaryOp::BitOr => self.fb.ins().bor(l, r),
                    BinaryOp::BitXor => self.fb.ins().bxor(l, r),
                    BinaryOp::Shl => self.fb.ins().ishl(l, r),
                    BinaryOp::Shr => self.fb.ins().sshr(l, r),
                    BinaryOp::Pow => return Err("`**` is unsupported in slice-0".into()),
                };
                Ok(val)
            }
            Expr::IfExpr {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                let c = self.lower_expr(cond)?;
                let cb = self.to_bool_i8(c);
                let tv = self.lower_expr(then_expr)?;
                let ev = self.lower_expr(else_expr)?;
                Ok(self.fb.ins().select(cb, tv, ev))
            }
            _ => Err("unsupported expression in slice-0 Cranelift backend".into()),
        }
    }
}
