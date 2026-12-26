//! Stage-2 Cranelift JIT lowering backend for Oxpy (slices 0, 1, and 2).
//!
//! Consumes `oxpyc`'s crate-root contract (`SourceKind`, `BackendKind`,
//! `CACHE_FORMAT_VERSION`, `VERIFIER_CONTRACT_VERSION`, `verify_program`,
//! `toolchain_fingerprint_with_backend`, and `SourceMap`) and links `oxpy-rt`
//! C-ABI helpers (integer math plus opaque `list[int]`, `dict[int, int]`, and
//! `dict[str, int]`) while keeping `oxpyc` and `oxpy-rt` strictly zero-dependency.

use std::collections::HashMap;
use std::path::Path;

use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{AbiParam, Block, FuncRef, InstBuilder, Signature, Type, Value, types};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{DataDescription, FuncId, Linkage, Module};
use oxpy_rt::{
    OxpyListI64, OxpyStrDictI64, list_into_vec, oxpy_rt_dict_free, oxpy_rt_dict_get,
    oxpy_rt_dict_len, oxpy_rt_dict_new, oxpy_rt_dict_set, oxpy_rt_floor_div_i64, oxpy_rt_list_free,
    oxpy_rt_list_get, oxpy_rt_list_len, oxpy_rt_list_new, oxpy_rt_list_push, oxpy_rt_list_set,
    oxpy_rt_mod_i64, oxpy_rt_str_dict_free, oxpy_rt_str_dict_get, oxpy_rt_str_dict_len,
    oxpy_rt_str_dict_new, oxpy_rt_str_dict_set, str_dict_into_map,
};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetKind {
    Int,
    List,
    StrDict,
}

/// Owns a finalized Cranelift JIT module and exposes compiled functions.
pub struct CompiledJitModule {
    module: JITModule,
    functions: HashMap<String, (FuncId, usize, RetKind)>,
}

impl CompiledJitModule {
    /// Invokes a compiled function returning `int`/`i64` with 0 to 2 arguments.
    pub fn call_i64(&self, name: &str, args: &[i64]) -> Result<i64, String> {
        let &(func_id, arity, ret_kind) = self
            .functions
            .get(name)
            .ok_or_else(|| format!("compiled function '{name}' not found"))?;
        if ret_kind != RetKind::Int {
            return Err(format!("function '{name}' does not return `int`/`i64`"));
        }
        if args.len() != arity {
            return Err(format!(
                "function '{name}' expects {arity} argument(s), got {}",
                args.len()
            ));
        }
        let code_ptr = self.module.get_finalized_function(func_id);
        // SAFETY: `compile_i64_slice` declares every `RetKind::Int` function with the host
        // C ABI, `arity` `I64` parameters, and one `I64` return value.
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
                other => return Err(format!("unsupported JIT arity {other} (supports 0..=2)")),
            }
        };
        Ok(result)
    }

    /// Invokes a compiled function returning an owned `list[int]`, consuming the handle safely.
    pub fn call_i64_list(&self, name: &str, args: &[i64]) -> Result<Vec<i64>, String> {
        let &(func_id, arity, ret_kind) = self
            .functions
            .get(name)
            .ok_or_else(|| format!("compiled function '{name}' not found"))?;
        if ret_kind != RetKind::List {
            return Err(format!("function '{name}' does not return `list[int]`"));
        }
        if args.len() != arity {
            return Err(format!(
                "function '{name}' expects {arity} argument(s), got {}",
                args.len()
            ));
        }
        let code_ptr = self.module.get_finalized_function(func_id);
        // SAFETY: `compile_i64_slice` declares every `RetKind::List` function returning an
        // owned `*mut OxpyListI64` that is not freed on exit (ownership transfers here).
        let raw = unsafe {
            match arity {
                0 => {
                    let f: extern "C" fn() -> *mut OxpyListI64 = std::mem::transmute(code_ptr);
                    f()
                }
                1 => {
                    let f: extern "C" fn(i64) -> *mut OxpyListI64 = std::mem::transmute(code_ptr);
                    f(args[0])
                }
                2 => {
                    let f: extern "C" fn(i64, i64) -> *mut OxpyListI64 =
                        std::mem::transmute(code_ptr);
                    f(args[0], args[1])
                }
                other => return Err(format!("unsupported JIT arity {other} (supports 0..=2)")),
            }
        };
        Ok(unsafe { list_into_vec(raw) })
    }

    /// Invokes a compiled function returning an owned `dict[str, int]`, consuming the handle safely.
    pub fn call_str_dict(&self, name: &str, args: &[i64]) -> Result<HashMap<String, i64>, String> {
        let &(func_id, arity, ret_kind) = self
            .functions
            .get(name)
            .ok_or_else(|| format!("compiled function '{name}' not found"))?;
        if ret_kind != RetKind::StrDict {
            return Err(format!("function '{name}' does not return `dict[str, int]`"));
        }
        if args.len() != arity {
            return Err(format!(
                "function '{name}' expects {arity} argument(s), got {}",
                args.len()
            ));
        }
        let code_ptr = self.module.get_finalized_function(func_id);
        // SAFETY: `compile_i64_slice` declares every `RetKind::StrDict` function returning an
        // owned `*mut OxpyStrDictI64` that is not freed on exit (ownership transfers here).
        let raw = unsafe {
            match arity {
                0 => {
                    let f: extern "C" fn() -> *mut OxpyStrDictI64 = std::mem::transmute(code_ptr);
                    f()
                }
                1 => {
                    let f: extern "C" fn(i64) -> *mut OxpyStrDictI64 =
                        std::mem::transmute(code_ptr);
                    f(args[0])
                }
                2 => {
                    let f: extern "C" fn(i64, i64) -> *mut OxpyStrDictI64 =
                        std::mem::transmute(code_ptr);
                    f(args[0], args[1])
                }
                other => return Err(format!("unsupported JIT arity {other} (supports 0..=2)")),
            }
        };
        Ok(unsafe { str_dict_into_map(raw) })
    }
}

struct RtIds {
    floor_div: FuncId,
    mod_i64: FuncId,
    list_new: FuncId,
    list_push: FuncId,
    list_get: FuncId,
    list_set: FuncId,
    list_len: FuncId,
    list_free: FuncId,
    dict_new: FuncId,
    dict_set: FuncId,
    dict_get: FuncId,
    dict_len: FuncId,
    dict_free: FuncId,
    str_dict_new: FuncId,
    str_dict_set: FuncId,
    str_dict_get: FuncId,
    str_dict_len: FuncId,
    str_dict_free: FuncId,
}

struct RtRefs {
    floor_div: FuncRef,
    mod_i64: FuncRef,
    list_new: FuncRef,
    list_push: FuncRef,
    list_get: FuncRef,
    list_set: FuncRef,
    list_len: FuncRef,
    list_free: FuncRef,
    dict_new: FuncRef,
    dict_set: FuncRef,
    dict_get: FuncRef,
    dict_len: FuncRef,
    dict_free: FuncRef,
    str_dict_new: FuncRef,
    str_dict_set: FuncRef,
    str_dict_get: FuncRef,
    str_dict_len: FuncRef,
    str_dict_free: FuncRef,
}

impl RtIds {
    fn in_func(&self, module: &mut JITModule, func: &mut cranelift_codegen::ir::Function) -> RtRefs {
        RtRefs {
            floor_div: module.declare_func_in_func(self.floor_div, func),
            mod_i64: module.declare_func_in_func(self.mod_i64, func),
            list_new: module.declare_func_in_func(self.list_new, func),
            list_push: module.declare_func_in_func(self.list_push, func),
            list_get: module.declare_func_in_func(self.list_get, func),
            list_set: module.declare_func_in_func(self.list_set, func),
            list_len: module.declare_func_in_func(self.list_len, func),
            list_free: module.declare_func_in_func(self.list_free, func),
            dict_new: module.declare_func_in_func(self.dict_new, func),
            dict_set: module.declare_func_in_func(self.dict_set, func),
            dict_get: module.declare_func_in_func(self.dict_get, func),
            dict_len: module.declare_func_in_func(self.dict_len, func),
            dict_free: module.declare_func_in_func(self.dict_free, func),
            str_dict_new: module.declare_func_in_func(self.str_dict_new, func),
            str_dict_set: module.declare_func_in_func(self.str_dict_set, func),
            str_dict_get: module.declare_func_in_func(self.str_dict_get, func),
            str_dict_len: module.declare_func_in_func(self.str_dict_len, func),
            str_dict_free: module.declare_func_in_func(self.str_dict_free, func),
        }
    }
}

fn declare_fn(
    module: &mut JITModule,
    name: &str,
    params: &[Type],
    ret: Option<Type>,
) -> Result<FuncId, String> {
    let mut sig = module.make_signature();
    for &p in params {
        sig.params.push(AbiParam::new(p));
    }
    if let Some(r) = ret {
        sig.returns.push(AbiParam::new(r));
    }
    module
        .declare_function(name, Linkage::Import, &sig)
        .map_err(|e| format!("failed to declare runtime helper '{name}': {e}"))
}

/// Resolves, verifies via `oxpyc::verify_program`, and JIT-compiles functions in the
/// Cranelift slice-0/1/2 subset:
/// - Functions taking 0..=2 `int`/`i64` parameters and returning `int`/`i64` or `list[int]`.
/// - `i64` and `bool` literals, locals, `=`, `+=`, `-=`, `*=`, `/=`, `%=`.
/// - `+`, `-`, `*`, `//`, `%`, comparisons, `and`/`or`/`not`.
/// - `if`/`elif`/`else`, nested `while` loops with `break`/`continue`, conditional expressions, `return`, `pass`.
/// - Local opaque `list[int]`, `dict[int, int]`, and `dict[str, int]` (string literal keys),
///   with ownership transfer on returned `list[int]`, free-before-overwrite on reassignment,
///   and explicit rejection of container aliasing.
///
/// Slice-6 math shim audit: `float`/`f64`, `import math`, `math.{floor,ceil,trunc,sqrt,fabs}`,
/// and `min`/`max` are not lowered yet and are rejected loudly before codegen rather than
/// falling back to unguarded casts.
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
    builder.symbol("oxpy_rt_floor_div_i64", oxpy_rt_floor_div_i64 as *const u8);
    builder.symbol("oxpy_rt_mod_i64", oxpy_rt_mod_i64 as *const u8);
    builder.symbol("oxpy_rt_list_new", oxpy_rt_list_new as *const u8);
    builder.symbol("oxpy_rt_list_push", oxpy_rt_list_push as *const u8);
    builder.symbol("oxpy_rt_list_get", oxpy_rt_list_get as *const u8);
    builder.symbol("oxpy_rt_list_set", oxpy_rt_list_set as *const u8);
    builder.symbol("oxpy_rt_list_len", oxpy_rt_list_len as *const u8);
    builder.symbol("oxpy_rt_list_free", oxpy_rt_list_free as *const u8);
    builder.symbol("oxpy_rt_dict_new", oxpy_rt_dict_new as *const u8);
    builder.symbol("oxpy_rt_dict_set", oxpy_rt_dict_set as *const u8);
    builder.symbol("oxpy_rt_dict_get", oxpy_rt_dict_get as *const u8);
    builder.symbol("oxpy_rt_dict_len", oxpy_rt_dict_len as *const u8);
    builder.symbol("oxpy_rt_dict_free", oxpy_rt_dict_free as *const u8);
    builder.symbol("oxpy_rt_str_dict_new", oxpy_rt_str_dict_new as *const u8);
    builder.symbol("oxpy_rt_str_dict_set", oxpy_rt_str_dict_set as *const u8);
    builder.symbol("oxpy_rt_str_dict_get", oxpy_rt_str_dict_get as *const u8);
    builder.symbol("oxpy_rt_str_dict_len", oxpy_rt_str_dict_len as *const u8);
    builder.symbol("oxpy_rt_str_dict_free", oxpy_rt_str_dict_free as *const u8);

    let mut module = JITModule::new(builder);
    let ptr_ty = module.target_config().pointer_type();
    let rt_ids = RtIds {
        floor_div: declare_fn(&mut module, "oxpy_rt_floor_div_i64", &[types::I64, types::I64], Some(types::I64))?,
        mod_i64: declare_fn(&mut module, "oxpy_rt_mod_i64", &[types::I64, types::I64], Some(types::I64))?,
        list_new: declare_fn(&mut module, "oxpy_rt_list_new", &[], Some(ptr_ty))?,
        list_push: declare_fn(&mut module, "oxpy_rt_list_push", &[ptr_ty, types::I64], None)?,
        list_get: declare_fn(&mut module, "oxpy_rt_list_get", &[ptr_ty, types::I64], Some(types::I64))?,
        list_set: declare_fn(&mut module, "oxpy_rt_list_set", &[ptr_ty, types::I64, types::I64], None)?,
        list_len: declare_fn(&mut module, "oxpy_rt_list_len", &[ptr_ty], Some(types::I64))?,
        list_free: declare_fn(&mut module, "oxpy_rt_list_free", &[ptr_ty], None)?,
        dict_new: declare_fn(&mut module, "oxpy_rt_dict_new", &[], Some(ptr_ty))?,
        dict_set: declare_fn(&mut module, "oxpy_rt_dict_set", &[ptr_ty, types::I64, types::I64], None)?,
        dict_get: declare_fn(&mut module, "oxpy_rt_dict_get", &[ptr_ty, types::I64], Some(types::I64))?,
        dict_len: declare_fn(&mut module, "oxpy_rt_dict_len", &[ptr_ty], Some(types::I64))?,
        dict_free: declare_fn(&mut module, "oxpy_rt_dict_free", &[ptr_ty], None)?,
        str_dict_new: declare_fn(&mut module, "oxpy_rt_str_dict_new", &[], Some(ptr_ty))?,
        str_dict_set: declare_fn(&mut module, "oxpy_rt_str_dict_set", &[ptr_ty, ptr_ty, ptr_ty, types::I64], None)?,
        str_dict_get: declare_fn(&mut module, "oxpy_rt_str_dict_get", &[ptr_ty, ptr_ty, ptr_ty], Some(types::I64))?,
        str_dict_len: declare_fn(&mut module, "oxpy_rt_str_dict_len", &[ptr_ty], Some(types::I64))?,
        str_dict_free: declare_fn(&mut module, "oxpy_rt_str_dict_free", &[ptr_ty], None)?,
    };

    let mut ctx = module.make_context();
    let mut fn_ctx = FunctionBuilderContext::new();
    let mut functions = HashMap::new();

    for item in &ir.root_module.items {
        let Item::Function(f) = item else {
            return Err("Cranelift slice supports only top-level `def` items".into());
        };
        let (func_id, ret_kind) =
            lower_function(&mut module, &mut ctx, &mut fn_ctx, f, &rt_ids, ptr_ty)?;
        functions.insert(f.name.clone(), (func_id, f.params.len(), ret_kind));
    }

    module
        .finalize_definitions()
        .map_err(|e| format!("failed to finalize Cranelift JIT definitions: {e}"))?;

    Ok(CompiledJitModule { module, functions })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VarKind {
    Int,
    List,
    Dict,
    StrDict,
}

fn is_i64_type(ty: &TypeExpr) -> bool {
    matches!(
        ty,
        TypeExpr::Named { path, args, .. }
            if args.is_empty() && path.last().is_some_and(|n| n == "int" || n == "i64")
    )
}

fn is_str_type(ty: &TypeExpr) -> bool {
    matches!(
        ty,
        TypeExpr::Named { path, args, .. }
            if args.is_empty() && path.last().is_some_and(|n| n == "str" || n == "String")
    )
}

fn is_list_i64_type(ty: &TypeExpr) -> bool {
    matches!(
        ty,
        TypeExpr::Named { path, args, .. }
            if args.len() == 1
                && path.last().is_some_and(|n| n == "list" || n == "List")
                && is_i64_type(&args[0])
    )
}

fn is_str_dict_i64_type(ty: &TypeExpr) -> bool {
    matches!(
        ty,
        TypeExpr::Named { path, args, .. }
            if args.len() == 2
                && path.last().is_some_and(|n| n == "dict" || n == "Dict" || n == "Map" || n == "HashMap")
                && is_str_type(&args[0])
                && is_i64_type(&args[1])
    )
}

fn container_kind_from_type(ty: &TypeExpr) -> Option<VarKind> {
    match ty {
        TypeExpr::Named { path, args, .. } => match path.last()?.as_str() {
            "list" | "List" => Some(VarKind::List),
            "dict" | "Dict" | "Map" | "HashMap" => {
                if args.first().is_some_and(is_str_type) {
                    Some(VarKind::StrDict)
                } else {
                    Some(VarKind::Dict)
                }
            }
            _ => None,
        },
        _ => None,
    }
}

fn lower_function(
    module: &mut JITModule,
    ctx: &mut cranelift_codegen::Context,
    fn_ctx: &mut FunctionBuilderContext,
    f: &FnDef,
    rt_ids: &RtIds,
    ptr_ty: Type,
) -> Result<(FuncId, RetKind), String> {
    if f.params.len() > 2 {
        return Err(format!(
            "function '{}' has {} parameters (supports 0..=2)",
            f.name,
            f.params.len()
        ));
    }
    for p in &f.params {
        if !p.ty.as_ref().is_some_and(is_i64_type) {
            return Err(format!(
                "parameter '{}' in '{}' must be typed `int` or `i64`",
                p.name, f.name
            ));
        }
    }
    let ret_kind = match &f.ret_type {
        Some(ty) if is_i64_type(ty) => RetKind::Int,
        Some(ty) if is_list_i64_type(ty) => RetKind::List,
        Some(ty) if is_str_dict_i64_type(ty) => RetKind::StrDict,
        _ => {
            return Err(format!(
                "function '{}' must declare return type `int`, `i64`, `list[int]`, or `dict[str, int]`",
                f.name
            ));
        }
    };

    let mut sig: Signature = module.make_signature();
    for _ in &f.params {
        sig.params.push(AbiParam::new(types::I64));
    }
    sig.returns.push(AbiParam::new(match ret_kind {
        RetKind::Int => types::I64,
        RetKind::List | RetKind::StrDict => ptr_ty,
    }));

    let func_id = module
        .declare_function(&f.name, Linkage::Export, &sig)
        .map_err(|e| format!("failed to declare '{}': {e}", f.name))?;

    ctx.func.signature = sig;
    let rt = rt_ids.in_func(module, &mut ctx.func);

    {
        let mut fb = FunctionBuilder::new(&mut ctx.func, fn_ctx);
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        fb.seal_block(entry);

        let mut lowerer = FnLowerer {
            module,
            fb,
            vars: HashMap::new(),
            var_kinds: HashMap::new(),
            owned_containers: Vec::new(),
            loop_stack: Vec::new(),
            ret_kind,
            rt,
            ptr_ty,
        };

        for (i, p) in f.params.iter().enumerate() {
            let val = lowerer.fb.block_params(entry)[i];
            let var = lowerer.define_var(&p.name, types::I64, VarKind::Int);
            lowerer.fb.def_var(var, val);
        }

        let terminated = lowerer.lower_block(&f.body)?;
        if !terminated {
            lowerer.emit_frees_except(None);
            let zero = lowerer.fb.ins().iconst(
                match ret_kind {
                    RetKind::Int => types::I64,
                    RetKind::List | RetKind::StrDict => ptr_ty,
                },
                0,
            );
            lowerer.fb.ins().return_(&[zero]);
        }
        lowerer.fb.finalize(lowerer.module.isa().frontend_config());
    }

    module
        .define_function(func_id, ctx)
        .map_err(|e| format!("failed to compile '{}': {e}", f.name))?;
    module.clear_context(ctx);
    Ok((func_id, ret_kind))
}

struct FnLowerer<'a> {
    module: &'a mut JITModule,
    fb: FunctionBuilder<'a>,
    vars: HashMap<String, Variable>,
    var_kinds: HashMap<String, VarKind>,
    owned_containers: Vec<(Variable, VarKind)>,
    loop_stack: Vec<(Block, Block)>,
    ret_kind: RetKind,
    rt: RtRefs,
    ptr_ty: Type,
}

impl<'a> FnLowerer<'a> {
    fn free_var(&mut self, var: Variable, kind: VarKind) {
        let ptr = self.fb.use_var(var);
        match kind {
            VarKind::List => {
                self.fb.ins().call(self.rt.list_free, &[ptr]);
            }
            VarKind::Dict => {
                self.fb.ins().call(self.rt.dict_free, &[ptr]);
            }
            VarKind::StrDict => {
                self.fb.ins().call(self.rt.str_dict_free, &[ptr]);
            }
            VarKind::Int => {}
        }
    }

    fn define_var(&mut self, name: &str, ty: Type, kind: VarKind) -> Variable {
        if let Some(&existing) = self.vars.get(name) {
            if let Some(old_kind) = self.var_kinds.get(name).copied()
                && old_kind != VarKind::Int
                && old_kind == kind
            {
                self.free_var(existing, old_kind);
            }
            return existing;
        }
        let var = self.fb.declare_var(ty);
        self.vars.insert(name.to_string(), var);
        self.var_kinds.insert(name.to_string(), kind);
        if kind != VarKind::Int {
            self.owned_containers.push((var, kind));
        }
        var
    }

    fn emit_frees_except(&mut self, skip: Option<Variable>) {
        let owned = self.owned_containers.clone();
        for (var, kind) in owned {
            if skip == Some(var) {
                continue;
            }
            self.free_var(var, kind);
        }
    }

    fn intern_str_key(&mut self, key: &str) -> Result<(Value, Value), String> {
        let mut data_desc = DataDescription::new();
        data_desc.define(key.as_bytes().to_vec().into_boxed_slice());
        let data_id = self
            .module
            .declare_anonymous_data(false, false)
            .map_err(|e| format!("failed to declare string key data: {e}"))?;
        self.module
            .define_data(data_id, &data_desc)
            .map_err(|e| format!("failed to define string key data: {e}"))?;
        let gv = self.module.declare_data_in_func(data_id, self.fb.func);
        let ptr = self.fb.ins().symbol_value(self.ptr_ty, gv);
        let len = self.fb.ins().iconst(self.ptr_ty, key.len() as i64);
        Ok((ptr, len))
    }

    fn lower_block(&mut self, stmts: &[Stmt]) -> Result<bool, String> {
        for stmt in stmts {
            if self.lower_stmt(stmt)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn infer_value_kind(&self, expr: &Expr) -> VarKind {
        match expr {
            Expr::List { .. } => VarKind::List,
            Expr::Dict { entries, .. } => {
                if entries.first().is_some_and(|(k, _)| matches!(k, Expr::Str(_, _))) {
                    VarKind::StrDict
                } else {
                    VarKind::Dict
                }
            }
            Expr::Ident(n, _) => self.var_kinds.get(n).copied().unwrap_or(VarKind::Int),
            _ => VarKind::Int,
        }
    }

    fn reject_container_alias(&self, expr: &Expr, target_name: &str) -> Result<(), String> {
        if let Expr::Ident(src_name, _) = expr
            && src_name != target_name
            && let Some(kind) = self.var_kinds.get(src_name).copied()
            && kind != VarKind::Int
        {
            return Err(format!(
                "aliasing container '{src_name}' into '{target_name}' is rejected in slice-2 to prevent double-free"
            ));
        }
        Ok(())
    }

    fn apply_assign_op(&mut self, op: AssignOp, cur: Value, rhs: Value) -> Result<Value, String> {
        let val = match op {
            AssignOp::Assign => rhs,
            AssignOp::AddAssign => self.fb.ins().iadd(cur, rhs),
            AssignOp::SubAssign => self.fb.ins().isub(cur, rhs),
            AssignOp::MulAssign => self.fb.ins().imul(cur, rhs),
            AssignOp::DivAssign => {
                let call = self.fb.ins().call(self.rt.floor_div, &[cur, rhs]);
                self.fb.inst_results(call)[0]
            }
            AssignOp::ModAssign => {
                let call = self.fb.ins().call(self.rt.mod_i64, &[cur, rhs]);
                self.fb.inst_results(call)[0]
            }
        };
        Ok(val)
    }

    fn lower_stmt(&mut self, stmt: &Stmt) -> Result<bool, String> {
        match stmt {
            Stmt::Pass(_) => Ok(false),
            Stmt::Let { name, ty, value, .. } => {
                self.reject_container_alias(value, name)?;
                let kind = ty
                    .as_ref()
                    .and_then(container_kind_from_type)
                    .unwrap_or_else(|| self.infer_value_kind(value));
                let val = self.lower_expr_with_hint(value, kind)?;
                let cl_ty = if kind == VarKind::Int {
                    types::I64
                } else {
                    self.ptr_ty
                };
                let var = self.define_var(name, cl_ty, kind);
                self.fb.def_var(var, val);
                Ok(false)
            }
            Stmt::Assign {
                target, op, value, ..
            } => match target {
                Expr::Ident(name, _) => {
                    self.reject_container_alias(value, name)?;
                    let kind = self
                        .var_kinds
                        .get(name)
                        .copied()
                        .unwrap_or_else(|| self.infer_value_kind(value));
                    let rhs = self.lower_expr_with_hint(value, kind)?;
                    let new_val = if *op == AssignOp::Assign {
                        rhs
                    } else {
                        let cur = self.read_var(name)?;
                        self.apply_assign_op(*op, cur, rhs)?
                    };
                    let cl_ty = if kind == VarKind::Int {
                        types::I64
                    } else {
                        self.ptr_ty
                    };
                    let var = self.define_var(name, cl_ty, kind);
                    self.fb.def_var(var, new_val);
                    Ok(false)
                }
                Expr::Index { object, index, .. } => {
                    let Expr::Ident(name, _) = object.as_ref() else {
                        return Err("container subscript target must be an identifier".into());
                    };
                    let kind = self
                        .var_kinds
                        .get(name)
                        .copied()
                        .ok_or_else(|| format!("undefined container '{name}'"))?;
                    let ptr = self.read_var(name)?;
                    let rhs = self.lower_expr(value)?;
                    match kind {
                        VarKind::List => {
                            let idx = self.lower_expr(index)?;
                            let val = if *op == AssignOp::Assign {
                                rhs
                            } else {
                                let call = self.fb.ins().call(self.rt.list_get, &[ptr, idx]);
                                let cur = self.fb.inst_results(call)[0];
                                self.apply_assign_op(*op, cur, rhs)?
                            };
                            self.fb.ins().call(self.rt.list_set, &[ptr, idx, val]);
                        }
                        VarKind::Dict => {
                            let idx = self.lower_expr(index)?;
                            let val = if *op == AssignOp::Assign {
                                rhs
                            } else {
                                let call = self.fb.ins().call(self.rt.dict_get, &[ptr, idx]);
                                let cur = self.fb.inst_results(call)[0];
                                self.apply_assign_op(*op, cur, rhs)?
                            };
                            self.fb.ins().call(self.rt.dict_set, &[ptr, idx, val]);
                        }
                        VarKind::StrDict => {
                            let Expr::Str(key, _) = index.as_ref() else {
                                return Err("dict[str, int] key must be a string literal in slice-2".into());
                            };
                            let (kptr, klen) = self.intern_str_key(key)?;
                            let val = if *op == AssignOp::Assign {
                                rhs
                            } else {
                                let call =
                                    self.fb.ins().call(self.rt.str_dict_get, &[ptr, kptr, klen]);
                                let cur = self.fb.inst_results(call)[0];
                                self.apply_assign_op(*op, cur, rhs)?
                            };
                            self.fb
                                .ins()
                                .call(self.rt.str_dict_set, &[ptr, kptr, klen, val]);
                        }
                        VarKind::Int => {
                            return Err(format!("cannot subscript scalar int variable '{name}'"));
                        }
                    }
                    Ok(false)
                }
                _ => Err("Cranelift slice supports identifier and container subscript assignments".into()),
            },
            Stmt::Expr { expr, .. } => {
                if let Expr::MethodCall {
                    receiver,
                    method,
                    args,
                    ..
                } = expr
                    && method == "append"
                    && args.len() == 1
                    && let Expr::Ident(name, _) = receiver.as_ref()
                    && self.var_kinds.get(name) == Some(&VarKind::List)
                {
                    let ptr = self.read_var(name)?;
                    let val = self.lower_expr(&args[0].value)?;
                    self.fb.ins().call(self.rt.list_push, &[ptr, val]);
                    return Ok(false);
                }
                let _ = self.lower_expr(expr)?;
                Ok(false)
            }
            Stmt::Return { value, .. } => {
                match self.ret_kind {
                    RetKind::List => {
                        let Some(v) = value else {
                            return Err("list-returning function must return a `list[int]`".into());
                        };
                        match v {
                            Expr::Ident(name, _)
                                if self.var_kinds.get(name) == Some(&VarKind::List) =>
                            {
                                let var = self.vars[name];
                                let val = self.fb.use_var(var);
                                // Transfer ownership of `var` to caller; free all other locals.
                                self.emit_frees_except(Some(var));
                                self.fb.ins().return_(&[val]);
                            }
                            Expr::List { .. } => {
                                let val = self.lower_expr(v)?;
                                self.emit_frees_except(None);
                                self.fb.ins().return_(&[val]);
                            }
                            _ => {
                                return Err(
                                    "list-returning function must return a `list[int]` variable or literal".into(),
                                );
                            }
                        }
                    }
                    RetKind::StrDict => {
                        let Some(v) = value else {
                            return Err("dict-returning function must return a `dict[str, int]`".into());
                        };
                        match v {
                            Expr::Ident(name, _)
                                if self.var_kinds.get(name) == Some(&VarKind::StrDict) =>
                            {
                                let var = self.vars[name];
                                let val = self.fb.use_var(var);
                                // Transfer ownership of `var` to caller; free all other locals.
                                self.emit_frees_except(Some(var));
                                self.fb.ins().return_(&[val]);
                            }
                            Expr::Dict { .. } => {
                                let val = self.lower_expr_with_hint(v, VarKind::StrDict)?;
                                self.emit_frees_except(None);
                                self.fb.ins().return_(&[val]);
                            }
                            _ => {
                                return Err(
                                    "dict-returning function must return a `dict[str, int]` variable or literal".into(),
                                );
                            }
                        }
                    }
                    RetKind::Int => {
                        let val = match value {
                            Some(v) => self.lower_expr(v)?,
                            None => self.fb.ins().iconst(types::I64, 0),
                        };
                        self.emit_frees_except(None);
                        self.fb.ins().return_(&[val]);
                    }
                }
                Ok(true)
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => self.lower_if(branches, else_body.as_deref()),
            Stmt::While { cond, body, .. } => self.lower_while(cond, body),
            Stmt::Break(_) => {
                let &(_, exit) = self
                    .loop_stack
                    .last()
                    .ok_or_else(|| "'break' outside of loop".to_string())?;
                self.fb.ins().jump(exit, &[]);
                Ok(true)
            }
            Stmt::Continue(_) => {
                let &(header, _) = self
                    .loop_stack
                    .last()
                    .ok_or_else(|| "'continue' outside of loop".to_string())?;
                self.fb.ins().jump(header, &[]);
                Ok(true)
            }
            _ => Err("unsupported statement in Cranelift slice-2 backend".into()),
        }
    }

    fn lower_while(&mut self, cond: &Expr, body: &[Stmt]) -> Result<bool, String> {
        let header = self.fb.create_block();
        let body_block = self.fb.create_block();
        let exit = self.fb.create_block();

        self.fb.ins().jump(header, &[]);
        self.fb.switch_to_block(header);

        let cond_val = self.lower_expr(cond)?;
        let cond_bool = self.to_bool_i8(cond_val);
        self.fb.ins().brif(cond_bool, body_block, &[], exit, &[]);

        self.fb.switch_to_block(body_block);
        self.fb.seal_block(body_block);
        self.loop_stack.push((header, exit));
        let body_term = self.lower_block(body)?;
        self.loop_stack.pop();
        if !body_term {
            self.fb.ins().jump(header, &[]);
        }

        self.fb.seal_block(header);
        self.fb.switch_to_block(exit);
        self.fb.seal_block(exit);
        Ok(false)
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
            self.fb.seal_block(merge_block);
            Ok(all_terminated)
        }
    }

    fn read_var(&mut self, name: &str) -> Result<Value, String> {
        let var = *self
            .vars
            .get(name)
            .ok_or_else(|| format!("undefined variable '{name}'"))?;
        Ok(self.fb.use_var(var))
    }

    fn to_bool_i8(&mut self, val: Value) -> Value {
        let zero = self.fb.ins().iconst(types::I64, 0);
        self.fb.ins().icmp(IntCC::NotEqual, val, zero)
    }

    fn lower_expr_with_hint(&mut self, expr: &Expr, kind: VarKind) -> Result<Value, String> {
        if kind == VarKind::StrDict
            && let Expr::Dict { entries, .. } = expr
        {
            let call = self.fb.ins().call(self.rt.str_dict_new, &[]);
            let ptr = self.fb.inst_results(call)[0];
            for (k, v) in entries {
                let Expr::Str(key, _) = k else {
                    return Err("dict[str, int] key must be a string literal in slice-2".into());
                };
                let (kptr, klen) = self.intern_str_key(key)?;
                let vv = self.lower_expr(v)?;
                self.fb
                    .ins()
                    .call(self.rt.str_dict_set, &[ptr, kptr, klen, vv]);
            }
            return Ok(ptr);
        }
        self.lower_expr(expr)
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
            Expr::List { elems, .. } => {
                let call = self.fb.ins().call(self.rt.list_new, &[]);
                let ptr = self.fb.inst_results(call)[0];
                for e in elems {
                    let v = self.lower_expr(e)?;
                    self.fb.ins().call(self.rt.list_push, &[ptr, v]);
                }
                Ok(ptr)
            }
            Expr::Dict { entries, .. } => {
                if entries.first().is_some_and(|(k, _)| matches!(k, Expr::Str(_, _))) {
                    return self.lower_expr_with_hint(expr, VarKind::StrDict);
                }
                let call = self.fb.ins().call(self.rt.dict_new, &[]);
                let ptr = self.fb.inst_results(call)[0];
                for (k, v) in entries {
                    let kv = self.lower_expr(k)?;
                    let vv = self.lower_expr(v)?;
                    self.fb.ins().call(self.rt.dict_set, &[ptr, kv, vv]);
                }
                Ok(ptr)
            }
            Expr::Index { object, index, .. } => {
                let Expr::Ident(name, _) = object.as_ref() else {
                    return Err("container subscript receiver must be an identifier".into());
                };
                let kind = self
                    .var_kinds
                    .get(name)
                    .copied()
                    .ok_or_else(|| format!("undefined container '{name}'"))?;
                let ptr = self.read_var(name)?;
                let call = match kind {
                    VarKind::List => {
                        let idx = self.lower_expr(index)?;
                        self.fb.ins().call(self.rt.list_get, &[ptr, idx])
                    }
                    VarKind::Dict => {
                        let idx = self.lower_expr(index)?;
                        self.fb.ins().call(self.rt.dict_get, &[ptr, idx])
                    }
                    VarKind::StrDict => {
                        let Expr::Str(key, _) = index.as_ref() else {
                            return Err("dict[str, int] key must be a string literal in slice-2".into());
                        };
                        let (kptr, klen) = self.intern_str_key(key)?;
                        self.fb.ins().call(self.rt.str_dict_get, &[ptr, kptr, klen])
                    }
                    VarKind::Int => {
                        return Err(format!("cannot subscript scalar int variable '{name}'"));
                    }
                };
                Ok(self.fb.inst_results(call)[0])
            }
            Expr::Call { callee, args, .. }
                if args.len() == 1
                    && matches!(callee.as_ref(), Expr::Ident(n, _) if n == "len") =>
            {
                let Expr::Ident(name, _) = &args[0].value else {
                    return Err("len() argument must be a container identifier in slice-2".into());
                };
                let kind = self
                    .var_kinds
                    .get(name)
                    .copied()
                    .ok_or_else(|| format!("undefined container '{name}'"))?;
                let ptr = self.read_var(name)?;
                let call = match kind {
                    VarKind::List => self.fb.ins().call(self.rt.list_len, &[ptr]),
                    VarKind::Dict => self.fb.ins().call(self.rt.dict_len, &[ptr]),
                    VarKind::StrDict => self.fb.ins().call(self.rt.str_dict_len, &[ptr]),
                    VarKind::Int => return Err(format!("len() unsupported on scalar int '{name}'")),
                };
                Ok(self.fb.inst_results(call)[0])
            }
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
                        let call = self.fb.ins().call(self.rt.floor_div, &[l, r]);
                        self.fb.inst_results(call)[0]
                    }
                    BinaryOp::Mod => {
                        let call = self.fb.ins().call(self.rt.mod_i64, &[l, r]);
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
                    BinaryOp::Pow => return Err("`**` is unsupported in Cranelift slice-2".into()),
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
            _ => Err("unsupported expression in Cranelift slice-2 backend".into()),
        }
    }
}
