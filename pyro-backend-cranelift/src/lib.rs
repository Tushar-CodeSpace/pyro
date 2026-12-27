//! Stage-2 Cranelift JIT lowering backend for Pyro (slices 0, 1, and 2).
//!
//! Consumes `pyroc`'s crate-root contract (`SourceKind`, `BackendKind`,
//! `CACHE_FORMAT_VERSION`, `VERIFIER_CONTRACT_VERSION`, `verify_program`,
//! `toolchain_fingerprint_with_backend`, and `SourceMap`) and links `pyro-rt`
//! C-ABI helpers (integer math plus opaque `list[int]`, `dict[int, int]`, and
//! `dict[str, int]`) while keeping `pyroc` and `pyro-rt` strictly zero-dependency.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{AbiParam, Block, FuncRef, InstBuilder, Signature, Type, Value, types};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{DataDescription, FuncId, Linkage, Module};
use pyro_rt::{
    PyroListI64, PyroStrDictI64, list_into_vec, pyro_rt_dict_free, pyro_rt_dict_get,
    pyro_rt_dict_len, pyro_rt_dict_new, pyro_rt_dict_set, pyro_rt_floor_div_i64, pyro_rt_list_free,
    pyro_rt_list_get, pyro_rt_list_len, pyro_rt_list_new, pyro_rt_list_push, pyro_rt_list_set,
    pyro_rt_mod_i64, pyro_rt_str_dict_free, pyro_rt_str_dict_get, pyro_rt_str_dict_len,
    pyro_rt_str_dict_new, pyro_rt_str_dict_set, str_dict_into_map,
};
use pyroc::ast::{AssignOp, BinaryOp, Expr, FnDef, Item, Stmt, TypeExpr, UnaryOp};
use pyroc::resolver::BUILTIN_PY_MATH;
use pyroc::{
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

// Exact i64 representable range in f64 is [-2^63, 2^63).
const I64_MIN_F64: f64 = -9223372036854775808.0_f64;
const I64_UPPER_EXCL_F64: f64 = 9223372036854775808.0_f64;

fn checked_float_round_i64(func_name: &str, x: f64, rounded: f64) -> i64 {
    if x.is_nan() {
        panic!("ValueError: cannot convert float NaN to integer");
    }
    if x.is_infinite() {
        panic!("OverflowError: cannot convert float infinity to integer");
    }
    if !(rounded >= I64_MIN_F64 && rounded < I64_UPPER_EXCL_F64) {
        panic!("OverflowError: math.{func_name} result out of i64 range");
    }
    rounded as i64
}

extern "C" fn pyro_cl_math_floor(x: f64) -> i64 {
    checked_float_round_i64("floor", x, x.floor())
}

extern "C" fn pyro_cl_math_ceil(x: f64) -> i64 {
    checked_float_round_i64("ceil", x, x.ceil())
}

extern "C" fn pyro_cl_math_trunc(x: f64) -> i64 {
    checked_float_round_i64("trunc", x, x.trunc())
}

extern "C" fn pyro_cl_math_sqrt(x: f64) -> f64 {
    if x < 0.0_f64 {
        panic!("ValueError: expected a nonnegative input, got {x}");
    }
    x.sqrt()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetKind {
    Int,
    Float,
    List,
    StrDict,
}

#[derive(Debug, Default)]
struct MathImports {
    modules: HashSet<String>,
    funcs: HashMap<String, String>,
}

/// Owns a finalized Cranelift JIT module and exposes compiled functions.
pub struct CompiledJitModule {
    module: JITModule,
    functions: HashMap<String, (FuncId, Vec<VarKind>, RetKind)>,
}

impl CompiledJitModule {
    fn check_sig(
        &self,
        name: &str,
        expected_param: VarKind,
        expected_ret: RetKind,
        argc: usize,
    ) -> Result<FuncId, String> {
        let (func_id, param_kinds, ret_kind) = self
            .functions
            .get(name)
            .ok_or_else(|| format!("compiled function '{name}' not found"))?;
        if *ret_kind != expected_ret {
            return Err(format!(
                "function '{name}' return type mismatch (expected {expected_ret:?}, got {ret_kind:?})"
            ));
        }
        if param_kinds.len() != argc {
            return Err(format!(
                "function '{name}' expects {} argument(s), got {argc}",
                param_kinds.len()
            ));
        }
        if !param_kinds.iter().all(|&k| k == expected_param) {
            return Err(format!(
                "function '{name}' parameter type mismatch (expected {expected_param:?}, got {param_kinds:?})"
            ));
        }
        Ok(*func_id)
    }

    /// Invokes a compiled function taking 0..=2 `int`/`i64` args and returning `int`/`i64`.
    pub fn call_i64(&self, name: &str, args: &[i64]) -> Result<i64, String> {
        let func_id = self.check_sig(name, VarKind::Int, RetKind::Int, args.len())?;
        let code_ptr = self.module.get_finalized_function(func_id);
        // SAFETY: `check_sig` verified `arity` `I64` parameters and one `I64` return value.
        let result = unsafe {
            match args.len() {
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

    /// Invokes a compiled function taking 0..=2 `float`/`f64` args and returning `float`/`f64`.
    pub fn call_f64(&self, name: &str, args: &[f64]) -> Result<f64, String> {
        let func_id = self.check_sig(name, VarKind::Float, RetKind::Float, args.len())?;
        let code_ptr = self.module.get_finalized_function(func_id);
        // SAFETY: `check_sig` verified `arity` `F64` parameters and one `F64` return value.
        let result = unsafe {
            match args.len() {
                0 => {
                    let f: extern "C" fn() -> f64 = std::mem::transmute(code_ptr);
                    f()
                }
                1 => {
                    let f: extern "C" fn(f64) -> f64 = std::mem::transmute(code_ptr);
                    f(args[0])
                }
                2 => {
                    let f: extern "C" fn(f64, f64) -> f64 = std::mem::transmute(code_ptr);
                    f(args[0], args[1])
                }
                other => return Err(format!("unsupported JIT arity {other} (supports 0..=2)")),
            }
        };
        Ok(result)
    }

    /// Invokes a compiled function taking 0..=2 `float`/`f64` args and returning `int`/`i64`.
    pub fn call_f64_to_i64(&self, name: &str, args: &[f64]) -> Result<i64, String> {
        let func_id = self.check_sig(name, VarKind::Float, RetKind::Int, args.len())?;
        let code_ptr = self.module.get_finalized_function(func_id);
        // SAFETY: `check_sig` verified `arity` `F64` parameters and one `I64` return value.
        let result = unsafe {
            match args.len() {
                0 => {
                    let f: extern "C" fn() -> i64 = std::mem::transmute(code_ptr);
                    f()
                }
                1 => {
                    let f: extern "C" fn(f64) -> i64 = std::mem::transmute(code_ptr);
                    f(args[0])
                }
                2 => {
                    let f: extern "C" fn(f64, f64) -> i64 = std::mem::transmute(code_ptr);
                    f(args[0], args[1])
                }
                other => return Err(format!("unsupported JIT arity {other} (supports 0..=2)")),
            }
        };
        Ok(result)
    }

    /// Invokes a compiled function taking 0..=2 `int`/`i64` args and returning `float`/`f64`.
    pub fn call_i64_to_f64(&self, name: &str, args: &[i64]) -> Result<f64, String> {
        let func_id = self.check_sig(name, VarKind::Int, RetKind::Float, args.len())?;
        let code_ptr = self.module.get_finalized_function(func_id);
        // SAFETY: `check_sig` verified `arity` `I64` parameters and one `F64` return value.
        let result = unsafe {
            match args.len() {
                0 => {
                    let f: extern "C" fn() -> f64 = std::mem::transmute(code_ptr);
                    f()
                }
                1 => {
                    let f: extern "C" fn(i64) -> f64 = std::mem::transmute(code_ptr);
                    f(args[0])
                }
                2 => {
                    let f: extern "C" fn(i64, i64) -> f64 = std::mem::transmute(code_ptr);
                    f(args[0], args[1])
                }
                other => return Err(format!("unsupported JIT arity {other} (supports 0..=2)")),
            }
        };
        Ok(result)
    }

    /// Invokes a compiled function returning an owned `list[int]`, consuming the handle safely.
    pub fn call_i64_list(&self, name: &str, args: &[i64]) -> Result<Vec<i64>, String> {
        let func_id = self.check_sig(name, VarKind::Int, RetKind::List, args.len())?;
        let code_ptr = self.module.get_finalized_function(func_id);
        // SAFETY: `check_sig` verified `arity` `I64` parameters and an owned `*mut PyroListI64` return.
        let raw = unsafe {
            match args.len() {
                0 => {
                    let f: extern "C" fn() -> *mut PyroListI64 = std::mem::transmute(code_ptr);
                    f()
                }
                1 => {
                    let f: extern "C" fn(i64) -> *mut PyroListI64 = std::mem::transmute(code_ptr);
                    f(args[0])
                }
                2 => {
                    let f: extern "C" fn(i64, i64) -> *mut PyroListI64 =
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
        let func_id = self.check_sig(name, VarKind::Int, RetKind::StrDict, args.len())?;
        let code_ptr = self.module.get_finalized_function(func_id);
        // SAFETY: `check_sig` verified `arity` `I64` parameters and an owned `*mut PyroStrDictI64` return.
        let raw = unsafe {
            match args.len() {
                0 => {
                    let f: extern "C" fn() -> *mut PyroStrDictI64 = std::mem::transmute(code_ptr);
                    f()
                }
                1 => {
                    let f: extern "C" fn(i64) -> *mut PyroStrDictI64 =
                        std::mem::transmute(code_ptr);
                    f(args[0])
                }
                2 => {
                    let f: extern "C" fn(i64, i64) -> *mut PyroStrDictI64 =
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
    math_floor: FuncId,
    math_ceil: FuncId,
    math_trunc: FuncId,
    math_sqrt: FuncId,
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
    math_floor: FuncRef,
    math_ceil: FuncRef,
    math_trunc: FuncRef,
    math_sqrt: FuncRef,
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
            math_floor: module.declare_func_in_func(self.math_floor, func),
            math_ceil: module.declare_func_in_func(self.math_ceil, func),
            math_trunc: module.declare_func_in_func(self.math_trunc, func),
            math_sqrt: module.declare_func_in_func(self.math_sqrt, func),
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

/// Resolves, verifies via `pyroc::verify_program`, and JIT-compiles functions in the
/// Cranelift slice-0/1/2/8 subset:
/// - Functions taking 0..=2 `int`/`i64` or `float`/`f64` parameters and returning `int`/`i64`,
///   `float`/`f64`, `list[int]`, or `dict[str, int]`.
/// - `i64`, `f64`, and `bool` literals, locals, `=`, `+=`, `-=`, `*=`, `/=`, `%=`.
/// - `+`, `-`, `*`, `/` (`f64` IEEE div, `i64` floor div), `//`, `%`, comparisons, `and`/`or`/`not`.
/// - `if`/`elif`/`else`, nested `while` loops with `break`/`continue`, conditional expressions, `return`, `pass`.
/// - Local opaque `list[int]`, `dict[int, int]`, and `dict[str, int]` (string literal keys),
///   with ownership transfer on returned containers, free-before-overwrite on reassignment,
///   and explicit rejection of container aliasing.
/// - Static `math` shim (`import math [as m]` and `from math import floor, ceil, trunc, sqrt, fabs`)
///   plus 2-arg `min`/`max`, matching the Slice 6 NaN, +/-inf, `[-2^63, 2^63)`, and negative-sqrt
///   guard contract without modifying `pyro-rt` (`RUNTIME_ABI_VERSION = 3`).
pub fn compile_i64_slice(path: &Path, source: &str) -> Result<CompiledJitModule, String> {
    let _source_kind = SourceKind::from_path(path)?;
    let mut source_map = SourceMap::new();
    let ir = pyroc::resolver::resolve_program(path, source.to_string(), &mut source_map, None)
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
    builder.symbol("pyro_rt_floor_div_i64", pyro_rt_floor_div_i64 as *const u8);
    builder.symbol("pyro_rt_mod_i64", pyro_rt_mod_i64 as *const u8);
    builder.symbol("pyro_cl_math_floor", pyro_cl_math_floor as *const u8);
    builder.symbol("pyro_cl_math_ceil", pyro_cl_math_ceil as *const u8);
    builder.symbol("pyro_cl_math_trunc", pyro_cl_math_trunc as *const u8);
    builder.symbol("pyro_cl_math_sqrt", pyro_cl_math_sqrt as *const u8);
    builder.symbol("pyro_rt_list_new", pyro_rt_list_new as *const u8);
    builder.symbol("pyro_rt_list_push", pyro_rt_list_push as *const u8);
    builder.symbol("pyro_rt_list_get", pyro_rt_list_get as *const u8);
    builder.symbol("pyro_rt_list_set", pyro_rt_list_set as *const u8);
    builder.symbol("pyro_rt_list_len", pyro_rt_list_len as *const u8);
    builder.symbol("pyro_rt_list_free", pyro_rt_list_free as *const u8);
    builder.symbol("pyro_rt_dict_new", pyro_rt_dict_new as *const u8);
    builder.symbol("pyro_rt_dict_set", pyro_rt_dict_set as *const u8);
    builder.symbol("pyro_rt_dict_get", pyro_rt_dict_get as *const u8);
    builder.symbol("pyro_rt_dict_len", pyro_rt_dict_len as *const u8);
    builder.symbol("pyro_rt_dict_free", pyro_rt_dict_free as *const u8);
    builder.symbol("pyro_rt_str_dict_new", pyro_rt_str_dict_new as *const u8);
    builder.symbol("pyro_rt_str_dict_set", pyro_rt_str_dict_set as *const u8);
    builder.symbol("pyro_rt_str_dict_get", pyro_rt_str_dict_get as *const u8);
    builder.symbol("pyro_rt_str_dict_len", pyro_rt_str_dict_len as *const u8);
    builder.symbol("pyro_rt_str_dict_free", pyro_rt_str_dict_free as *const u8);

    let mut module = JITModule::new(builder);
    let ptr_ty = module.target_config().pointer_type();
    let rt_ids = RtIds {
        floor_div: declare_fn(&mut module, "pyro_rt_floor_div_i64", &[types::I64, types::I64], Some(types::I64))?,
        mod_i64: declare_fn(&mut module, "pyro_rt_mod_i64", &[types::I64, types::I64], Some(types::I64))?,
        math_floor: declare_fn(&mut module, "pyro_cl_math_floor", &[types::F64], Some(types::I64))?,
        math_ceil: declare_fn(&mut module, "pyro_cl_math_ceil", &[types::F64], Some(types::I64))?,
        math_trunc: declare_fn(&mut module, "pyro_cl_math_trunc", &[types::F64], Some(types::I64))?,
        math_sqrt: declare_fn(&mut module, "pyro_cl_math_sqrt", &[types::F64], Some(types::F64))?,
        list_new: declare_fn(&mut module, "pyro_rt_list_new", &[], Some(ptr_ty))?,
        list_push: declare_fn(&mut module, "pyro_rt_list_push", &[ptr_ty, types::I64], None)?,
        list_get: declare_fn(&mut module, "pyro_rt_list_get", &[ptr_ty, types::I64], Some(types::I64))?,
        list_set: declare_fn(&mut module, "pyro_rt_list_set", &[ptr_ty, types::I64, types::I64], None)?,
        list_len: declare_fn(&mut module, "pyro_rt_list_len", &[ptr_ty], Some(types::I64))?,
        list_free: declare_fn(&mut module, "pyro_rt_list_free", &[ptr_ty], None)?,
        dict_new: declare_fn(&mut module, "pyro_rt_dict_new", &[], Some(ptr_ty))?,
        dict_set: declare_fn(&mut module, "pyro_rt_dict_set", &[ptr_ty, types::I64, types::I64], None)?,
        dict_get: declare_fn(&mut module, "pyro_rt_dict_get", &[ptr_ty, types::I64], Some(types::I64))?,
        dict_len: declare_fn(&mut module, "pyro_rt_dict_len", &[ptr_ty], Some(types::I64))?,
        dict_free: declare_fn(&mut module, "pyro_rt_dict_free", &[ptr_ty], None)?,
        str_dict_new: declare_fn(&mut module, "pyro_rt_str_dict_new", &[], Some(ptr_ty))?,
        str_dict_set: declare_fn(&mut module, "pyro_rt_str_dict_set", &[ptr_ty, ptr_ty, ptr_ty, types::I64], None)?,
        str_dict_get: declare_fn(&mut module, "pyro_rt_str_dict_get", &[ptr_ty, ptr_ty, ptr_ty], Some(types::I64))?,
        str_dict_len: declare_fn(&mut module, "pyro_rt_str_dict_len", &[ptr_ty], Some(types::I64))?,
        str_dict_free: declare_fn(&mut module, "pyro_rt_str_dict_free", &[ptr_ty], None)?,
    };

    let mut ctx = module.make_context();
    let mut fn_ctx = FunctionBuilderContext::new();
    let mut functions = HashMap::new();
    let mut math_imports = MathImports::default();

    for item in &ir.root_module.items {
        match item {
            Item::Import(imp) => {
                if imp.relative_level != 0 || imp.module != ["math"] {
                    return Err(format!(
                        "Cranelift slice supports only top-level `def` and static `math` imports (got '{}')",
                        imp.module.join(".")
                    ));
                }
                if let Some(names) = &imp.names {
                    for n in names {
                        if !BUILTIN_PY_MATH.contains(&n.name.as_str()) {
                            return Err(format!(
                                "RES002: unsupported symbol '{}' in static 'math' shim",
                                n.name
                            ));
                        }
                        let local = n.alias.as_deref().unwrap_or(n.name.as_str());
                        math_imports
                            .funcs
                            .insert(local.to_string(), n.name.clone());
                    }
                } else {
                    let local = imp.alias.as_deref().unwrap_or("math");
                    math_imports.modules.insert(local.to_string());
                }
            }
            Item::Function(f) => {
                let (func_id, param_kinds, ret_kind) =
                    lower_function(&mut module, &mut ctx, &mut fn_ctx, f, &rt_ids, ptr_ty, &math_imports)?;
                functions.insert(f.name.clone(), (func_id, param_kinds, ret_kind));
            }
            _ => {
                return Err(
                    "Cranelift slice supports only top-level `def` and static `math` imports"
                        .into(),
                );
            }
        }
    }

    module
        .finalize_definitions()
        .map_err(|e| format!("failed to finalize Cranelift JIT definitions: {e}"))?;

    Ok(CompiledJitModule { module, functions })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VarKind {
    Int,
    Float,
    List,
    Dict,
    StrDict,
}

impl VarKind {
    fn is_container(self) -> bool {
        matches!(self, Self::List | Self::Dict | Self::StrDict)
    }

    fn cl_type(self, ptr_ty: Type) -> Type {
        match self {
            Self::Int => types::I64,
            Self::Float => types::F64,
            Self::List | Self::Dict | Self::StrDict => ptr_ty,
        }
    }
}

fn is_i64_type(ty: &TypeExpr) -> bool {
    matches!(
        ty,
        TypeExpr::Named { path, args, .. }
            if args.is_empty() && path.last().is_some_and(|n| n == "int" || n == "i64")
    )
}

fn is_f64_type(ty: &TypeExpr) -> bool {
    matches!(
        ty,
        TypeExpr::Named { path, args, .. }
            if args.is_empty() && path.last().is_some_and(|n| n == "float" || n == "f64")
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

fn var_kind_from_type(ty: &TypeExpr) -> Option<VarKind> {
    if is_f64_type(ty) {
        return Some(VarKind::Float);
    }
    if is_i64_type(ty) {
        return Some(VarKind::Int);
    }
    container_kind_from_type(ty)
}

fn lower_function(
    module: &mut JITModule,
    ctx: &mut cranelift_codegen::Context,
    fn_ctx: &mut FunctionBuilderContext,
    f: &FnDef,
    rt_ids: &RtIds,
    ptr_ty: Type,
    math_imports: &MathImports,
) -> Result<(FuncId, Vec<VarKind>, RetKind), String> {
    if f.params.len() > 2 {
        return Err(format!(
            "function '{}' has {} parameters (supports 0..=2)",
            f.name,
            f.params.len()
        ));
    }
    let mut param_kinds = Vec::with_capacity(f.params.len());
    for p in &f.params {
        let Some(ty) = p.ty.as_ref() else {
            return Err(format!(
                "parameter '{}' in '{}' must be typed `int`, `i64`, `float`, or `f64`",
                p.name, f.name
            ));
        };
        if is_i64_type(ty) {
            param_kinds.push(VarKind::Int);
        } else if is_f64_type(ty) {
            param_kinds.push(VarKind::Float);
        } else {
            return Err(format!(
                "parameter '{}' in '{}' must be typed `int`, `i64`, `float`, or `f64`",
                p.name, f.name
            ));
        }
    }
    let ret_kind = match &f.ret_type {
        Some(ty) if is_i64_type(ty) => RetKind::Int,
        Some(ty) if is_f64_type(ty) => RetKind::Float,
        Some(ty) if is_list_i64_type(ty) => RetKind::List,
        Some(ty) if is_str_dict_i64_type(ty) => RetKind::StrDict,
        _ => {
            return Err(format!(
                "function '{}' must declare return type `int`, `i64`, `float`, `f64`, `list[int]`, or `dict[str, int]`",
                f.name
            ));
        }
    };

    let mut sig: Signature = module.make_signature();
    for &pk in &param_kinds {
        sig.params.push(AbiParam::new(pk.cl_type(ptr_ty)));
    }
    sig.returns.push(AbiParam::new(match ret_kind {
        RetKind::Int => types::I64,
        RetKind::Float => types::F64,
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
            math_imports,
        };

        for (i, p) in f.params.iter().enumerate() {
            let val = lowerer.fb.block_params(entry)[i];
            let pk = param_kinds[i];
            let var = lowerer.define_var(&p.name, pk.cl_type(ptr_ty), pk);
            lowerer.fb.def_var(var, val);
        }

        let terminated = lowerer.lower_block(&f.body)?;
        if !terminated {
            lowerer.emit_frees_except(None);
            let default_val = match ret_kind {
                RetKind::Int => lowerer.fb.ins().iconst(types::I64, 0),
                RetKind::Float => lowerer.fb.ins().f64const(0.0_f64),
                RetKind::List | RetKind::StrDict => lowerer.fb.ins().iconst(ptr_ty, 0),
            };
            lowerer.fb.ins().return_(&[default_val]);
        }
        lowerer.fb.finalize(lowerer.module.isa().frontend_config());
    }

    module
        .define_function(func_id, ctx)
        .map_err(|e| format!("failed to compile '{}': {e}", f.name))?;
    module.clear_context(ctx);
    Ok((func_id, param_kinds, ret_kind))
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
    math_imports: &'a MathImports,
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
            VarKind::Int | VarKind::Float => {}
        }
    }

    fn define_var(&mut self, name: &str, ty: Type, kind: VarKind) -> Variable {
        if let Some(&existing) = self.vars.get(name) {
            if let Some(old_kind) = self.var_kinds.get(name).copied()
                && old_kind.is_container()
                && old_kind == kind
            {
                self.free_var(existing, old_kind);
            }
            return existing;
        }
        let var = self.fb.declare_var(ty);
        self.vars.insert(name.to_string(), var);
        self.var_kinds.insert(name.to_string(), kind);
        if kind.is_container() {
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
            Expr::Float(_, _) => VarKind::Float,
            Expr::List { .. } => VarKind::List,
            Expr::Dict { entries, .. } => {
                if entries.first().is_some_and(|(k, _)| matches!(k, Expr::Str(_, _))) {
                    VarKind::StrDict
                } else {
                    VarKind::Dict
                }
            }
            Expr::Ident(n, _) => self.var_kinds.get(n).copied().unwrap_or(VarKind::Int),
            Expr::Unary {
                op: UnaryOp::Neg,
                expr: inner,
                ..
            } => self.infer_value_kind(inner),
            Expr::Binary {
                left, op, right, ..
            } => match op {
                BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => {
                    if self.infer_value_kind(left) == VarKind::Float
                        || self.infer_value_kind(right) == VarKind::Float
                    {
                        VarKind::Float
                    } else {
                        VarKind::Int
                    }
                }
                _ => VarKind::Int,
            },
            Expr::MethodCall {
                receiver, method, ..
            } => {
                if let Expr::Ident(name, _) = receiver.as_ref()
                    && self.math_imports.modules.contains(name)
                    && matches!(method.as_str(), "sqrt" | "fabs")
                {
                    return VarKind::Float;
                }
                VarKind::Int
            }
            Expr::Call { callee, args, .. } => {
                if let Expr::Ident(name, _) = callee.as_ref() {
                    if name == "float" {
                        return VarKind::Float;
                    }
                    if let Some(canonical) = self.math_imports.funcs.get(name)
                        && matches!(canonical.as_str(), "sqrt" | "fabs")
                    {
                        return VarKind::Float;
                    }
                    if matches!(name.as_str(), "min" | "max")
                        && args.len() == 2
                        && (self.infer_value_kind(&args[0].value) == VarKind::Float
                            || self.infer_value_kind(&args[1].value) == VarKind::Float)
                    {
                        return VarKind::Float;
                    }
                }
                VarKind::Int
            }
            Expr::IfExpr {
                then_expr,
                else_expr,
                ..
            } => {
                if self.infer_value_kind(then_expr) == VarKind::Float
                    || self.infer_value_kind(else_expr) == VarKind::Float
                {
                    VarKind::Float
                } else {
                    VarKind::Int
                }
            }
            _ => VarKind::Int,
        }
    }

    fn reject_container_alias(&self, expr: &Expr, target_name: &str) -> Result<(), String> {
        if let Expr::Ident(src_name, _) = expr
            && src_name != target_name
            && let Some(kind) = self.var_kinds.get(src_name).copied()
            && kind.is_container()
        {
            return Err(format!(
                "aliasing container '{src_name}' into '{target_name}' is rejected in slice-2 to prevent double-free"
            ));
        }
        Ok(())
    }

    fn widen_to_f64(&mut self, val: Value) -> Result<Value, String> {
        match self.fb.func.dfg.value_type(val) {
            types::F64 => Ok(val),
            types::I64 => Ok(self.fb.ins().fcvt_from_sint(types::F64, val)),
            other => Err(format!("cannot convert {other} to f64")),
        }
    }

    fn apply_assign_op(&mut self, op: AssignOp, cur: Value, rhs: Value) -> Result<Value, String> {
        let is_float = self.fb.func.dfg.value_type(cur) == types::F64
            || self.fb.func.dfg.value_type(rhs) == types::F64;
        if is_float {
            let l = self.widen_to_f64(cur)?;
            let r = self.widen_to_f64(rhs)?;
            let val = match op {
                AssignOp::Assign => r,
                AssignOp::AddAssign => self.fb.ins().fadd(l, r),
                AssignOp::SubAssign => self.fb.ins().fsub(l, r),
                AssignOp::MulAssign => self.fb.ins().fmul(l, r),
                AssignOp::DivAssign => self.fb.ins().fdiv(l, r),
                AssignOp::ModAssign => {
                    return Err("`%=` on `f64` is unsupported in Cranelift slice".into());
                }
            };
            return Ok(val);
        }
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
                    .and_then(var_kind_from_type)
                    .unwrap_or_else(|| self.infer_value_kind(value));
                let raw_val = self.lower_expr_with_hint(value, kind)?;
                let val = if kind == VarKind::Float {
                    self.widen_to_f64(raw_val)?
                } else if kind == VarKind::Int
                    && self.fb.func.dfg.value_type(raw_val) != types::I64
                {
                    return Err(
                        "cannot assign non-`int` expression to `int` variable without `int(...)`"
                            .into(),
                    );
                } else {
                    raw_val
                };
                let var = self.define_var(name, kind.cl_type(self.ptr_ty), kind);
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
                    let raw_rhs = self.lower_expr_with_hint(value, kind)?;
                    let rhs = if kind == VarKind::Float {
                        self.widen_to_f64(raw_rhs)?
                    } else if kind == VarKind::Int
                        && self.fb.func.dfg.value_type(raw_rhs) != types::I64
                    {
                        return Err(
                            "cannot assign non-`int` expression to `int` variable without `int(...)`"
                                .into(),
                        );
                    } else {
                        raw_rhs
                    };
                    let new_val = if *op == AssignOp::Assign {
                        rhs
                    } else {
                        let cur = self.read_var(name)?;
                        self.apply_assign_op(*op, cur, rhs)?
                    };
                    let var = self.define_var(name, kind.cl_type(self.ptr_ty), kind);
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
                        VarKind::Int | VarKind::Float => {
                            return Err(format!("cannot subscript scalar variable '{name}'"));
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
                            Some(v) => {
                                let lowered = self.lower_expr(v)?;
                                if self.fb.func.dfg.value_type(lowered) != types::I64 {
                                    return Err("`int`-returning function must return an `int` expression".into());
                                }
                                lowered
                            }
                            None => self.fb.ins().iconst(types::I64, 0),
                        };
                        self.emit_frees_except(None);
                        self.fb.ins().return_(&[val]);
                    }
                    RetKind::Float => {
                        let val = match value {
                            Some(v) => {
                                let lowered = self.lower_expr(v)?;
                                self.widen_to_f64(lowered)?
                            }
                            None => self.fb.ins().f64const(0.0_f64),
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
        if self.fb.func.dfg.value_type(val) == types::F64 {
            let zero = self.fb.ins().f64const(0.0_f64);
            return self.fb.ins().fcmp(FloatCC::NotEqual, val, zero);
        }
        let zero = self.fb.ins().iconst(types::I64, 0);
        self.fb.ins().icmp(IntCC::NotEqual, val, zero)
    }

    fn lower_math_call(&mut self, func_name: &str, arg_expr: &Expr) -> Result<Value, String> {
        let raw = self.lower_expr(arg_expr)?;
        let x = self.widen_to_f64(raw)?;
        let val = match func_name {
            "floor" => {
                let call = self.fb.ins().call(self.rt.math_floor, &[x]);
                self.fb.inst_results(call)[0]
            }
            "ceil" => {
                let call = self.fb.ins().call(self.rt.math_ceil, &[x]);
                self.fb.inst_results(call)[0]
            }
            "trunc" => {
                let call = self.fb.ins().call(self.rt.math_trunc, &[x]);
                self.fb.inst_results(call)[0]
            }
            "sqrt" => {
                let call = self.fb.ins().call(self.rt.math_sqrt, &[x]);
                self.fb.inst_results(call)[0]
            }
            "fabs" => self.fb.ins().fabs(x),
            other => {
                return Err(format!(
                    "RES002: unsupported symbol '{other}' in static 'math' shim"
                ));
            }
        };
        Ok(val)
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
            Expr::Float(raw, _) => {
                let cleaned = raw.replace('_', "");
                let parsed: f64 = cleaned
                    .parse()
                    .map_err(|e| format!("invalid float literal '{raw}': {e}"))?;
                Ok(self.fb.ins().f64const(parsed))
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
                    VarKind::Int | VarKind::Float => {
                        return Err(format!("cannot subscript scalar variable '{name}'"));
                    }
                };
                Ok(self.fb.inst_results(call)[0])
            }
            Expr::MethodCall {
                receiver,
                method,
                args,
                ..
            } if args.len() == 1
                && args[0].name.is_none()
                && matches!(receiver.as_ref(), Expr::Ident(n, _) if self.math_imports.modules.contains(n)) =>
            {
                self.lower_math_call(method, &args[0].value)
            }
            Expr::Call { callee, args, .. }
                if args.len() == 1
                    && args[0].name.is_none()
                    && matches!(callee.as_ref(), Expr::Ident(n, _) if self.math_imports.funcs.contains_key(n)) =>
            {
                let Expr::Ident(name, _) = callee.as_ref() else {
                    unreachable!()
                };
                let canonical = self.math_imports.funcs[name].clone();
                self.lower_math_call(&canonical, &args[0].value)
            }
            Expr::Call { callee, args, .. }
                if args.len() == 1
                    && args[0].name.is_none()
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
                    VarKind::Int | VarKind::Float => {
                        return Err(format!("len() unsupported on scalar '{name}'"));
                    }
                };
                Ok(self.fb.inst_results(call)[0])
            }
            Expr::Call { callee, args, .. }
                if args.len() == 1
                    && args[0].name.is_none()
                    && matches!(callee.as_ref(), Expr::Ident(n, _) if n == "int" || n == "float") =>
            {
                let Expr::Ident(name, _) = callee.as_ref() else {
                    unreachable!()
                };
                let v = self.lower_expr(&args[0].value)?;
                if name == "float" {
                    self.widen_to_f64(v)
                } else if self.fb.func.dfg.value_type(v) == types::F64 {
                    let call = self.fb.ins().call(self.rt.math_trunc, &[v]);
                    Ok(self.fb.inst_results(call)[0])
                } else {
                    Ok(v)
                }
            }
            Expr::Call { callee, args, .. }
                if args.len() == 2
                    && args[0].name.is_none()
                    && args[1].name.is_none()
                    && matches!(callee.as_ref(), Expr::Ident(n, _) if n == "min" || n == "max") =>
            {
                let Expr::Ident(name, _) = callee.as_ref() else {
                    unreachable!()
                };
                let a = self.lower_expr(&args[0].value)?;
                let b = self.lower_expr(&args[1].value)?;
                let is_float = self.fb.func.dfg.value_type(a) == types::F64
                    || self.fb.func.dfg.value_type(b) == types::F64;
                if is_float {
                    let af = self.widen_to_f64(a)?;
                    let bf = self.widen_to_f64(b)?;
                    // Match Python semantics: return `a` unless `b < a` (min) or `b > a` (max).
                    let cc = if name == "min" {
                        FloatCC::LessThan
                    } else {
                        FloatCC::GreaterThan
                    };
                    let take_b = self.fb.ins().fcmp(cc, bf, af);
                    Ok(self.fb.ins().select(take_b, bf, af))
                } else {
                    let cc = if name == "min" {
                        IntCC::SignedLessThan
                    } else {
                        IntCC::SignedGreaterThan
                    };
                    let take_b = self.fb.ins().icmp(cc, b, a);
                    Ok(self.fb.ins().select(take_b, b, a))
                }
            }
            Expr::Unary { op, expr: inner, .. } => {
                let v = self.lower_expr(inner)?;
                let is_float = self.fb.func.dfg.value_type(v) == types::F64;
                match op {
                    UnaryOp::Neg if is_float => Ok(self.fb.ins().fneg(v)),
                    UnaryOp::Neg => Ok(self.fb.ins().ineg(v)),
                    UnaryOp::Not => {
                        let b = self.to_bool_i8(v);
                        let one = self.fb.ins().iconst(types::I8, 1);
                        let inv = self.fb.ins().bxor(b, one);
                        Ok(self.fb.ins().uextend(types::I64, inv))
                    }
                    UnaryOp::BitNot if is_float => {
                        Err("`~` is unsupported on `f64` in Cranelift slice".into())
                    }
                    UnaryOp::BitNot => Ok(self.fb.ins().bnot(v)),
                }
            }
            Expr::Binary {
                left, op, right, ..
            } => {
                let l = self.lower_expr(left)?;
                let r = self.lower_expr(right)?;
                let is_float = self.fb.func.dfg.value_type(l) == types::F64
                    || self.fb.func.dfg.value_type(r) == types::F64;
                if is_float && !matches!(op, BinaryOp::And | BinaryOp::Or) {
                    let lf = self.widen_to_f64(l)?;
                    let rf = self.widen_to_f64(r)?;
                    let val = match op {
                        BinaryOp::Add => self.fb.ins().fadd(lf, rf),
                        BinaryOp::Sub => self.fb.ins().fsub(lf, rf),
                        BinaryOp::Mul => self.fb.ins().fmul(lf, rf),
                        BinaryOp::Div => self.fb.ins().fdiv(lf, rf),
                        BinaryOp::Eq => {
                            let b = self.fb.ins().fcmp(FloatCC::Equal, lf, rf);
                            self.fb.ins().uextend(types::I64, b)
                        }
                        BinaryOp::NotEq => {
                            let b = self.fb.ins().fcmp(FloatCC::NotEqual, lf, rf);
                            self.fb.ins().uextend(types::I64, b)
                        }
                        BinaryOp::Lt => {
                            let b = self.fb.ins().fcmp(FloatCC::LessThan, lf, rf);
                            self.fb.ins().uextend(types::I64, b)
                        }
                        BinaryOp::LtEq => {
                            let b = self.fb.ins().fcmp(FloatCC::LessThanOrEqual, lf, rf);
                            self.fb.ins().uextend(types::I64, b)
                        }
                        BinaryOp::Gt => {
                            let b = self.fb.ins().fcmp(FloatCC::GreaterThan, lf, rf);
                            self.fb.ins().uextend(types::I64, b)
                        }
                        BinaryOp::GtEq => {
                            let b = self.fb.ins().fcmp(FloatCC::GreaterThanOrEqual, lf, rf);
                            self.fb.ins().uextend(types::I64, b)
                        }
                        _ => {
                            return Err(format!(
                                "unsupported floating-point operator {op:?} in Cranelift slice"
                            ));
                        }
                    };
                    return Ok(val);
                }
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
                if self.fb.func.dfg.value_type(tv) == types::F64
                    || self.fb.func.dfg.value_type(ev) == types::F64
                {
                    let tf = self.widen_to_f64(tv)?;
                    let ef = self.widen_to_f64(ev)?;
                    return Ok(self.fb.ins().select(cb, tf, ef));
                }
                Ok(self.fb.ins().select(cb, tv, ev))
            }
            _ => Err("unsupported expression in Cranelift slice-2 backend".into()),
        }
    }
}
