use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::ir::{BindingKey, IrModule, IrProgram};
use crate::lexer::tokenize;
use crate::parser::parse;
use crate::span::{Diagnostic, SourceMap, Span};

/// Pure `math` module symbols lowered directly in `.py` mode without CPython fallback.
pub const BUILTIN_PY_MATH: &[&str] = &[
    "floor", "ceil", "trunc", "sqrt", "fabs",
    "sin", "cos", "tan", "asin", "acos", "atan",
    "sinh", "cosh", "tanh", "exp", "log", "log2", "log10",
    "degrees", "radians", "isnan", "isinf", "isfinite",
    "pow", "atan2", "hypot",
    "pi", "e", "tau", "inf", "nan",
];

/// Pure `sys` module symbols lowered directly in `.py` mode without CPython fallback.
pub const BUILTIN_PY_SYS: &[&str] = &["exit", "argv", "platform"];

/// Built-in dynamic runtime features intentionally rejected by Pyro.
pub const FORBIDDEN_BUILTINS: &[&str] = &[
    "eval",
    "exec",
    "getattr",
    "setattr",
    "delattr",
    "globals",
    "locals",
];

/// Additional Python reflection/dynamic helpers rejected in static `.py` mode (`RES011`).
pub const FORBIDDEN_PY_DYNAMIC: &[&str] = &[
    "__import__",
    "vars",
    "dir",
    "compile",
    "breakpoint",
];

pub fn resolve_program(
    entry_path: &Path,
    entry_src: String,
    source_map: &mut SourceMap,
    stdlib_dir: Option<&Path>,
) -> Result<IrProgram, Vec<Diagnostic>> {
    resolve_project(entry_path, entry_src, None, source_map, stdlib_dir)
}

pub fn resolve_project(
    entry_path: &Path,
    entry_src: String,
    project_root: Option<&Path>,
    source_map: &mut SourceMap,
    stdlib_dir: Option<&Path>,
) -> Result<IrProgram, Vec<Diagnostic>> {
    let entry_id = source_map.add_file(entry_path.to_path_buf(), entry_src.clone());
    let mut diagnostics = Vec::new();

    let tokens = match tokenize(entry_id, &entry_src) {
        Ok(t) => t,
        Err(d) => return Err(vec![d]),
    };
    let program = match parse(tokens) {
        Ok(p) => p,
        Err(d) => return Err(vec![d]),
    };

    let root_name = module_name_from_path(entry_path);
    let mut root_module =
        IrModule::from_program(root_name, entry_path.to_path_buf(), entry_id, program);

    let mut imported_modules = Vec::new();
    let mut loaded_paths = HashSet::new();
    let mut loading_paths = HashSet::new();
    if let Ok(canon) = fs::canonicalize(entry_path) {
        loaded_paths.insert(canon.clone());
        loading_paths.insert(canon);
    }

    let base_dir = entry_path.parent().unwrap_or_else(|| Path::new("."));
    let root_dir = project_root.unwrap_or(base_dir);
    load_imports(
        &root_module.symbols.imports.clone(),
        base_dir,
        root_dir,
        stdlib_dir,
        root_module.source_kind == crate::cache::SourceKind::Py,
        source_map,
        &mut imported_modules,
        &mut loaded_paths,
        &mut loading_paths,
        &mut diagnostics,
    );

    // Register imported module symbols so enum paths and mutating methods resolve cleanly.
    for imp in &root_module.symbols.imports.clone() {
        if imp.relative_level > 0 && imp.module.is_empty() {
            continue;
        }
        if let Some(names) = &imp.names {
            let mod_name = imp.module.last().cloned().unwrap_or_default();
            for n in names {
                let local = n.alias.clone().unwrap_or_else(|| n.name.clone());
                root_module
                    .symbols
                    .imported_names
                    .insert(local, format!("{mod_name}::{}", n.name));
            }
        }
    }

    for module in &mut imported_modules {
        resolve_module(module, &mut diagnostics);
    }
    resolve_module(&mut root_module, &mut diagnostics);

    dedup_diagnostics(&mut diagnostics);

    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }

    Ok(IrProgram {
        root_module,
        imported_modules,
    })
}

/// Removes duplicate diagnostics emitted at the exact same `(code, span, message)`
/// (for example `RES001` firing on both `Expr::Call` and its child `Expr::Ident` callee).
fn dedup_diagnostics(diagnostics: &mut Vec<Diagnostic>) {
    let mut seen = HashSet::new();
    diagnostics.retain(|d| {
        seen.insert((
            d.code.clone(),
            d.span.map(|s| (s.file_id, s.start, s.end)),
            d.message.clone(),
        ))
    });
}

/// Returns targeted `RES002` guidance for well-known CPython stdlib modules
/// that are not mapped in Pyro's static subset (no silent CPython fallback).
pub fn stdlib_import_hint(module_root: &str) -> Option<&'static str> {
    match module_root {
        "os" => Some(
            "CPython module 'os' is not yet mapped in Pyro; pass explicit env/path values or run with `python3`",
        ),
        "sys" => Some(
            "CPython 'sys' supports static subset {exit, argv, platform} in '.py' mode; use one of those or run with `python3`",
        ),
        "json" => Some(
            "CPython module 'json' is not yet mapped in Pyro; use typed inputs or run with `python3`",
        ),
        "re" => Some(
            "CPython module 're' is not yet mapped in Pyro; use plain string checks or run with `python3`",
        ),
        "math" => Some(
            "CPython 'math' supports static functions {floor, ceil, trunc, sqrt, fabs, sin, cos, tan, asin, acos, atan, sinh, cosh, tanh, exp, log, log2, log10, degrees, radians, isnan, isinf, isfinite, pow, atan2, hypot} and constants {pi, e, tau, inf, nan} in '.py' mode; run with `python3` for others",
        ),
        "pathlib" => Some(
            "CPython module 'pathlib' is not yet mapped in Pyro; pass explicit file path strings or run with `python3`",
        ),
        _ => None,
    }
}

fn relative_anchor(base_dir: &Path, relative_level: usize) -> PathBuf {
    let mut cur = base_dir.to_path_buf();
    for _ in 1..relative_level {
        if let Some(parent) = cur.parent() {
            cur = parent.to_path_buf();
        }
    }
    cur
}

fn candidate_paths(
    rel_base: &str,
    imp_module: &[String],
    search_dirs: &[&Path],
    stdlib_dir: Option<&Path>,
    allow_legacy_oxp: bool,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for dir in search_dirs {
        candidates.push(dir.join(format!("{rel_base}.py")));
        candidates.push(dir.join(rel_base).join("__init__.py"));
    }
    if allow_legacy_oxp {
        for dir in search_dirs {
            candidates.push(dir.join(format!("{rel_base}.oxp")));
        }
        if let Some(stdlib) = stdlib_dir {
            candidates.push(stdlib.join(format!("{rel_base}.py")));
            candidates.push(stdlib.join(rel_base).join("__init__.py"));
            candidates.push(stdlib.join(format!("{rel_base}.oxp")));
            if imp_module.first().map(|s| s.as_str()) == Some("stdlib") && imp_module.len() > 1 {
                let stripped = imp_module[1..].join("/");
                candidates.push(stdlib.join(format!("{stripped}.py")));
                candidates.push(stdlib.join(format!("{stripped}.oxp")));
            }
        }
        candidates.push(PathBuf::from("stdlib-oxp").join(format!("{rel_base}.oxp")));
    }
    candidates
}

#[allow(clippy::too_many_arguments)]
fn load_single_module(
    found: &Path,
    mod_name: String,
    span: Span,
    base_dir: &Path,
    project_root: &Path,
    stdlib_dir: Option<&Path>,
    source_map: &mut SourceMap,
    loaded: &mut Vec<IrModule>,
    loaded_paths: &mut HashSet<PathBuf>,
    loading_paths: &mut HashSet<PathBuf>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let canon = fs::canonicalize(found).unwrap_or_else(|_| found.to_path_buf());
    if loading_paths.contains(&canon) {
        diagnostics.push(
            Diagnostic::error(
                "RES010",
                format!("circular import detected while importing '{mod_name}'"),
                span,
            )
            .with_help("break the import cycle by moving shared types or helpers into a third module"),
        );
        return;
    }
    if loaded_paths.contains(&canon) {
        return;
    }
    loaded_paths.insert(canon.clone());
    loading_paths.insert(canon.clone());

    let src = match fs::read_to_string(found) {
        Ok(s) => s,
        Err(e) => {
            loading_paths.remove(&canon);
            diagnostics.push(Diagnostic::error(
                "RES003",
                format!("failed to read module '{}': {e}", found.display()),
                span,
            ));
            return;
        }
    };

    let file_id = source_map.add_file(found.to_path_buf(), src.clone());
    let tokens = match tokenize(file_id, &src) {
        Ok(t) => t,
        Err(d) => {
            loading_paths.remove(&canon);
            diagnostics.push(d);
            return;
        }
    };
    let program = match parse(tokens) {
        Ok(p) => p,
        Err(d) => {
            loading_paths.remove(&canon);
            diagnostics.push(d);
            return;
        }
    };

    let mod_ir = IrModule::from_program(mod_name, found.to_path_buf(), file_id, program);
    let nested_imports = mod_ir.symbols.imports.clone();
    let nested_is_py = mod_ir.source_kind == crate::cache::SourceKind::Py;
    let nested_base = found.parent().unwrap_or(base_dir);
    load_imports(
        &nested_imports,
        nested_base,
        project_root,
        stdlib_dir,
        nested_is_py,
        source_map,
        loaded,
        loaded_paths,
        loading_paths,
        diagnostics,
    );
    loading_paths.remove(&canon);
    loaded.push(mod_ir);
}

#[allow(clippy::too_many_arguments)]
fn load_imports(
    imports: &[ImportItem],
    base_dir: &Path,
    project_root: &Path,
    stdlib_dir: Option<&Path>,
    is_py_module: bool,
    source_map: &mut SourceMap,
    loaded: &mut Vec<IrModule>,
    loaded_paths: &mut HashSet<PathBuf>,
    loading_paths: &mut HashSet<PathBuf>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for imp in imports {
        // Handle `from . import mod_a, mod_b` (and `from .. import shared`).
        if imp.relative_level > 0 && imp.module.is_empty() {
            let anchor = relative_anchor(base_dir, imp.relative_level);
            let search = [anchor.as_path()];
            if let Some(names) = &imp.names {
                for n in names {
                    let candidates =
                        candidate_paths(&n.name, std::slice::from_ref(&n.name), &search, stdlib_dir, false);
                    let Some(found) = candidates.into_iter().find(|p| p.is_file()) else {
                        diagnostics.push(
                            Diagnostic::error(
                                "RES002",
                                format!("cannot find relative module '{}'", n.name),
                                n.span,
                            )
                            .with_help("ensure the '.py' module or package '__init__.py' exists relative to the importing package"),
                        );
                        continue;
                    };
                    load_single_module(
                        &found,
                        module_name_from_path(&found),
                        n.span,
                        base_dir,
                        project_root,
                        stdlib_dir,
                        source_map,
                        loaded,
                        loaded_paths,
                        loading_paths,
                        diagnostics,
                    );
                }
            }
            continue;
        }

        if imp.module.is_empty() {
            continue;
        }
        // Allow Rust std namespace imports directly without looking for a `.py` file.
        if matches!(imp.module[0].as_str(), "std" | "core" | "alloc") {
            continue;
        }

        // In `.py` mode, map `import math` / `from math import ...` to the built-in static shim
        // when no local `math.py` file shadows it.
        if is_py_module && imp.relative_level == 0 && imp.module == ["math"] {
            let local_math = base_dir.join("math.py").is_file()
                || project_root.join("math.py").is_file();
            if !local_math {
                if let Some(names) = &imp.names {
                    for n in names {
                        if !BUILTIN_PY_MATH.contains(&n.name.as_str()) {
                            diagnostics.push(
                                Diagnostic::error(
                                    "RES002",
                                    format!("unsupported symbol '{}' in static 'math' shim", n.name),
                                    n.span,
                                )
                                .with_help(
                                    "supported static 'math' symbols include floor, ceil, trunc, sqrt, fabs, sin, cos, tan, asin, acos, atan, sinh, cosh, tanh, exp, log, log2, log10, degrees, radians, isnan, isinf, isfinite, pow, atan2, hypot, pi, e, tau, inf, nan; run with `python3` for others",
                                ),
                            );
                        }
                    }
                }
                continue;
            }
        }

        // In `.py` mode, map `import sys` / `from sys import ...` to the built-in static shim
        // when no local `sys.py` file shadows it.
        if is_py_module && imp.relative_level == 0 && imp.module == ["sys"] {
            let local_sys = base_dir.join("sys.py").is_file()
                || project_root.join("sys.py").is_file();
            if !local_sys {
                if let Some(names) = &imp.names {
                    for n in names {
                        if !BUILTIN_PY_SYS.contains(&n.name.as_str()) {
                            diagnostics.push(
                                Diagnostic::error(
                                    "RES002",
                                    format!("unsupported symbol '{}' in static 'sys' shim", n.name),
                                    n.span,
                                )
                                .with_help(
                                    "supported static 'sys' symbols are: exit, argv, platform; run with `python3` for others",
                                ),
                            );
                        }
                    }
                }
                continue;
            }
        }

        let rel_base = imp.module.join("/");
        let anchor_buf;
        let candidates = if imp.relative_level > 0 {
            anchor_buf = relative_anchor(base_dir, imp.relative_level);
            candidate_paths(&rel_base, &imp.module, &[anchor_buf.as_path()], stdlib_dir, false)
        } else {
            let search: Vec<&Path> = if base_dir == project_root {
                vec![base_dir]
            } else {
                vec![base_dir, project_root]
            };
            candidate_paths(&rel_base, &imp.module, &search, stdlib_dir, true)
        };

        let Some(found) = candidates.into_iter().find(|p| p.is_file()) else {
            let help = if imp.relative_level == 0 {
                stdlib_import_hint(imp.module[0].as_str())
                    .unwrap_or("ensure the '.py' module or package '__init__.py' exists relative to the project root")
            } else {
                "ensure the '.py' module or package '__init__.py' exists relative to the importing package"
            };
            diagnostics.push(
                Diagnostic::error(
                    "RES002",
                    format!("cannot find module '{}'", imp.module.join(".")),
                    imp.span,
                )
                .with_help(help),
            );
            continue;
        };

        let mod_name = imp
            .module
            .last()
            .cloned()
            .unwrap_or_else(|| module_name_from_path(&found));
        load_single_module(
            &found,
            mod_name,
            imp.span,
            base_dir,
            project_root,
            stdlib_dir,
            source_map,
            loaded,
            loaded_paths,
            loading_paths,
            diagnostics,
        );
    }
}

fn module_name_from_path(path: &Path) -> String {
    let raw = if path.file_name().and_then(|s| s.to_str()) == Some("__init__.py") {
        path.parent()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("module")
    } else {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("module")
    };
    let sanitized: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    if sanitized.is_empty() {
        "module".to_string()
    } else {
        sanitized
    }
}

pub fn resolve_module(module: &mut IrModule, diagnostics: &mut Vec<Diagnostic>) {
    let mut seen_types = HashSet::new();
    let mut seen_fns = HashSet::new();

    for item in &module.items {
        match item {
            Item::Struct(s) => {
                if !seen_types.insert(s.name.clone()) {
                    diagnostics.push(Diagnostic::error(
                        "RES004",
                        format!("duplicate type definition '{}'", s.name),
                        s.span,
                    ));
                }
                let mut seen_fields = HashSet::new();
                for field in &s.fields {
                    if !seen_fields.insert(field.name.clone()) {
                        diagnostics.push(Diagnostic::error(
                            "RES005",
                            format!("duplicate field '{}' in struct '{}'", field.name, s.name),
                            field.span,
                        ));
                    }
                }
            }
            Item::Enum(e) => {
                if !seen_types.insert(e.name.clone()) {
                    diagnostics.push(Diagnostic::error(
                        "RES004",
                        format!("duplicate type definition '{}'", e.name),
                        e.span,
                    ));
                }
                let mut seen_variants = HashSet::new();
                for variant in &e.variants {
                    if !seen_variants.insert(variant.name.clone()) {
                        diagnostics.push(Diagnostic::error(
                            "RES006",
                            format!(
                                "duplicate variant '{}' in enum '{}'",
                                variant.name, e.name
                            ),
                            variant.span,
                        ));
                    }
                }
            }
            Item::Trait(t) => {
                if !seen_types.insert(t.name.clone()) {
                    diagnostics.push(Diagnostic::error(
                        "RES004",
                        format!("duplicate trait definition '{}'", t.name),
                        t.span,
                    ));
                }
            }
            Item::Function(f) => {
                if !seen_fns.insert(f.name.clone()) {
                    diagnostics.push(Diagnostic::error(
                        "RES007",
                        format!("duplicate function definition '{}'", f.name),
                        f.span,
                    ));
                }
            }
            Item::Const(c) => {
                check_forbidden_expr_recursive(&c.value, diagnostics);
            }
            Item::Impl(_) | Item::Import(_) | Item::TypeAlias(_) => {}
        }
    }

    let items_snapshot = module.items.clone();
    let mut inferred_mut = HashSet::new();

    for item in &items_snapshot {
        match item {
            Item::Function(f) => {
                let mut ctx = FnResolver::new(module, &mut inferred_mut, diagnostics);
                ctx.resolve_fn(f);
            }
            Item::Impl(imp) => {
                for method in &imp.methods {
                    let mut ctx = FnResolver::new(module, &mut inferred_mut, diagnostics);
                    ctx.resolve_fn(method);
                }
            }
            Item::Trait(tr) => {
                for method in &tr.methods {
                    if let Some(body) = &method.default_body {
                        let mut ctx = FnResolver::new(module, &mut inferred_mut, diagnostics);
                        ctx.push_scope();
                        for p in &method.params {
                            ctx.bind_param(p);
                        }
                        ctx.resolve_block(body);
                        ctx.pop_scope();
                    }
                }
            }
            _ => {}
        }
    }

    module.inferred_mut_bindings = inferred_mut;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntWidth {
    I64,
    Usize,
}

impl IntWidth {
    fn label(self) -> &'static str {
        match self {
            IntWidth::I64 => "int (i64)",
            IntWidth::Usize => "usize",
        }
    }
}

fn int_width_from_type(ty: &TypeExpr) -> Option<IntWidth> {
    match ty {
        TypeExpr::Named { path, args, .. } if args.is_empty() => match path.last()?.as_str() {
            "int" | "i64" => Some(IntWidth::I64),
            "usize" => Some(IntWidth::Usize),
            _ => None,
        },
        _ => None,
    }
}

#[derive(Debug, Clone)]
struct BindingInfo {
    key: BindingKey,
    explicit_let: bool,
    explicit_mut: bool,
    int_width: Option<IntWidth>,
}

struct FnResolver<'a> {
    module: &'a IrModule,
    inferred_mut: &'a mut HashSet<BindingKey>,
    diagnostics: &'a mut Vec<Diagnostic>,
    scopes: Vec<HashMap<String, BindingInfo>>,
    loop_depth: usize,
    current_ret_width: Option<IntWidth>,
}

impl<'a> FnResolver<'a> {
    fn new(
        module: &'a IrModule,
        inferred_mut: &'a mut HashSet<BindingKey>,
        diagnostics: &'a mut Vec<Diagnostic>,
    ) -> Self {
        Self {
            module,
            inferred_mut,
            diagnostics,
            scopes: Vec::new(),
            loop_depth: 0,
            current_ret_width: None,
        }
    }

    fn is_py(&self) -> bool {
        self.module.source_kind == crate::cache::SourceKind::Py
    }

    fn classify_int_width(&self, expr: &Expr) -> Option<IntWidth> {
        match expr {
            Expr::Int(_, _) => Some(IntWidth::I64),
            Expr::Ident(name, _) => self.lookup(name).and_then(|b| b.int_width),
            Expr::Call { callee, args, .. } if args.len() == 1 => match callee.as_ref() {
                Expr::Ident(name, _) if name == "len" => {
                    if self.is_py() {
                        Some(IntWidth::I64)
                    } else {
                        Some(IntWidth::Usize)
                    }
                }
                Expr::Ident(name, _) if name == "int" => Some(IntWidth::I64),
                _ => None,
            },
            Expr::MethodCall { method, args, .. } if method == "len" && args.is_empty() => {
                Some(IntWidth::Usize)
            }
            Expr::Cast { ty, .. } => int_width_from_type(ty),
            _ => None,
        }
    }

    fn emit_width_mismatch(&mut self, expected: IntWidth, found: IntWidth, span: Span, ctx: &str) {
        self.diagnostics.push(
            Diagnostic::error(
                "RES013",
                format!(
                    "mismatched integer width in '.py' mode ({ctx}): expected {}, found {}",
                    expected.label(),
                    found.label()
                ),
                span,
            )
            .with_help(
                "in '.py' mode, `len(x)` returns `int` (`i64`) while `.len()` returns `usize`; use `len(x)` or cast explicitly",
            ),
        );
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn bind_param(&mut self, param: &Param) {
        let int_width = param.ty.as_ref().and_then(int_width_from_type);
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(
                param.name.clone(),
                BindingInfo {
                    key: BindingKey::from_span(param.span),
                    explicit_let: false,
                    explicit_mut: matches!(param.self_kind, Some(SelfKind::MutValue)),
                    int_width,
                },
            );
        }
    }

    fn lookup(&self, name: &str) -> Option<&BindingInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(info) = scope.get(name) {
                return Some(info);
            }
        }
        None
    }

    fn mark_mutated(&mut self, name: &str) {
        if let Some(info) = self.lookup(name) {
            // Preserve explicit `let` without `mut` so rustc reports E0384 / E0596 honestly.
            if !info.explicit_let && !info.explicit_mut {
                self.inferred_mut.insert(info.key.clone());
            }
        }
    }

    fn resolve_fn(&mut self, f: &FnDef) {
        let prev_ret = self.current_ret_width;
        self.current_ret_width = f.ret_type.as_ref().and_then(int_width_from_type);
        self.push_scope();
        for p in &f.params {
            if self.is_py()
                && p.self_kind.is_none()
                && p.ty.is_none()
                && p.name != "self"
            {
                self.diagnostics.push(
                    Diagnostic::error(
                        "RES012",
                        format!(
                            "parameter '{}' in '.py' mode requires a static type annotation",
                            p.name
                        ),
                        p.span,
                    )
                    .with_help("annotate the parameter explicitly, e.g. `def f(x: int) -> int:`"),
                );
            }
            self.bind_param(p);
        }
        self.resolve_block(&f.body);
        self.pop_scope();
        self.current_ret_width = prev_ret;
    }

    fn resolve_block(&mut self, stmts: &[Stmt]) {
        for stmt in stmts {
            self.resolve_stmt(stmt);
        }
    }

    fn resolve_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let {
                name,
                ty,
                explicit_let,
                explicit_mut,
                value,
                span,
            } => {
                self.resolve_expr(value);
                let declared_width = ty.as_ref().and_then(int_width_from_type);
                let val_width = self.classify_int_width(value);
                if self.is_py()
                    && let (Some(exp), Some(got)) = (declared_width, val_width)
                    && exp != got
                {
                    self.emit_width_mismatch(exp, got, *span, "annotation");
                }
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(
                        name.clone(),
                        BindingInfo {
                            key: BindingKey::from_span(*span),
                            explicit_let: *explicit_let,
                            explicit_mut: *explicit_mut,
                            int_width: declared_width.or(val_width),
                        },
                    );
                }
            }
            Stmt::Assign {
                target,
                op,
                value,
                span,
            } => {
                self.resolve_expr(value);
                let val_width = self.classify_int_width(value);
                match target {
                    Expr::Ident(name, _) => {
                        if let Some(existing) = self.lookup(name) {
                            let target_width = existing.int_width;
                            if self.is_py()
                                && let (Some(exp), Some(got)) = (target_width, val_width)
                                && exp != got
                            {
                                self.emit_width_mismatch(exp, got, *span, "assignment");
                            }
                            self.mark_mutated(name);
                        } else if *op == AssignOp::Assign {
                            // First implicit assignment in Python style creates a new binding.
                            if let Some(scope) = self.scopes.last_mut() {
                                scope.insert(
                                    name.clone(),
                                    BindingInfo {
                                        key: BindingKey::from_span(*span),
                                        explicit_let: false,
                                        explicit_mut: false,
                                        int_width: val_width,
                                    },
                                );
                            }
                        }
                    }
                    other => {
                        if let Expr::Field { object, .. } = other
                            && let Expr::Ident(root_name, _) = object.as_ref()
                        {
                            let is_imported_mod = self.module.symbols.imports.iter().any(|imp| {
                                imp.alias.as_deref() == Some(root_name.as_str())
                                    || imp.module.last().map(|s| s.as_str())
                                        == Some(root_name.as_str())
                            });
                            let is_type = self.module.symbols.is_struct(root_name)
                                || self.module.symbols.enums.contains_key(root_name)
                                || self.module.symbols.traits.contains(root_name);
                            if is_imported_mod || is_type {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "RES011",
                                        format!(
                                            "monkey-patching attribute on '{root_name}' is forbidden in Pyro"
                                        ),
                                        *span,
                                    )
                                    .with_help("define static fields or methods directly inside the struct/module declaration"),
                                );
                            }
                        }
                        if let Some(root) = extract_root_ident(other) {
                            self.mark_mutated(&root);
                        }
                        self.resolve_expr(other);
                    }
                }
            }
            Stmt::Expr { expr, .. } => {
                self.resolve_expr(expr);
            }
            Stmt::Return { value, span } => {
                if let Some(v) = value {
                    self.resolve_expr(v);
                    if self.is_py()
                        && let (Some(exp), Some(got)) =
                            (self.current_ret_width, self.classify_int_width(v))
                        && exp != got
                    {
                        self.emit_width_mismatch(exp, got, *span, "return");
                    }
                }
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                for (cond, body) in branches {
                    self.resolve_expr(cond);
                    self.push_scope();
                    self.resolve_block(body);
                    self.pop_scope();
                }
                if let Some(eb) = else_body {
                    self.push_scope();
                    self.resolve_block(eb);
                    self.pop_scope();
                }
            }
            Stmt::For {
                pattern,
                iter,
                body,
                ..
            } => {
                self.resolve_expr(iter);
                self.loop_depth += 1;
                self.push_scope();
                self.bind_pattern(pattern);
                self.resolve_block(body);
                self.pop_scope();
                self.loop_depth -= 1;
            }
            Stmt::While { cond, body, .. } => {
                self.resolve_expr(cond);
                self.loop_depth += 1;
                self.push_scope();
                self.resolve_block(body);
                self.pop_scope();
                self.loop_depth -= 1;
            }
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                self.resolve_expr(scrutinee);
                for arm in arms {
                    self.push_scope();
                    self.bind_pattern(&arm.pattern);
                    if let Some(guard) = &arm.guard {
                        self.resolve_expr(guard);
                    }
                    self.resolve_block(&arm.body);
                    self.pop_scope();
                }
            }
            Stmt::Break(span) => {
                if self.loop_depth == 0 {
                    self.diagnostics.push(Diagnostic::error(
                        "RES008",
                        "'break' outside of loop",
                        *span,
                    ));
                }
            }
            Stmt::Continue(span) => {
                if self.loop_depth == 0 {
                    self.diagnostics.push(Diagnostic::error(
                        "RES009",
                        "'continue' outside of loop",
                        *span,
                    ));
                }
            }
            Stmt::Pass(_) => {}
        }
    }

    fn bind_pattern(&mut self, pattern: &Pattern) {
        match pattern {
            Pattern::Ident(name, span) => {
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(
                        name.clone(),
                        BindingInfo {
                            key: BindingKey::from_span(*span),
                            explicit_let: false,
                            explicit_mut: false,
                            int_width: None,
                        },
                    );
                }
            }
            Pattern::TupleStruct { fields, .. } => {
                for f in fields {
                    self.bind_pattern(f);
                }
            }
            Pattern::Struct { fields, .. } => {
                for (fname, sub) in fields {
                    if let Some(pat) = sub {
                        self.bind_pattern(pat);
                    } else if let Some(scope) = self.scopes.last_mut() {
                        scope.insert(
                            fname.clone(),
                            BindingInfo {
                                key: BindingKey::from_span(pattern.span()),
                                explicit_let: false,
                                explicit_mut: false,
                                int_width: None,
                            },
                        );
                    }
                }
            }
            Pattern::Tuple { elems, .. } => {
                for e in elems {
                    self.bind_pattern(e);
                }
            }
            Pattern::Or { alts, .. } => {
                if let Some(first) = alts.first() {
                    self.bind_pattern(first);
                }
            }
            Pattern::Wildcard(_) | Pattern::Literal(_, _) | Pattern::Path { .. } => {}
        }
    }

    fn resolve_expr(&mut self, expr: &Expr) {
        check_forbidden_expr(expr, self.diagnostics);

        match expr {
            Expr::Call { callee, args, .. } => {
                self.resolve_expr(callee);
                for arg in args {
                    self.resolve_expr(&arg.value);
                }
            }
            Expr::MethodCall {
                receiver,
                method,
                args,
                ..
            } => {
                if self.module.symbols.is_mutating_method(method)
                    && let Some(root) = extract_root_ident(receiver)
                {
                    self.mark_mutated(&root);
                }
                self.resolve_expr(receiver);
                for arg in args {
                    self.resolve_expr(&arg.value);
                }
            }
            Expr::Ref {
                is_mut, expr: inner, ..
            } => {
                if *is_mut
                    && let Some(root) = extract_root_ident(inner)
                {
                    self.mark_mutated(&root);
                }
                self.resolve_expr(inner);
            }
            Expr::Unary { expr: inner, .. } | Expr::Try { expr: inner, .. } | Expr::Cast { expr: inner, .. } => {
                self.resolve_expr(inner);
            }
            Expr::Binary {
                left,
                op,
                right,
                span,
            } => {
                self.resolve_expr(left);
                self.resolve_expr(right);
                if self.is_py()
                    && matches!(
                        op,
                        BinaryOp::Add
                            | BinaryOp::Sub
                            | BinaryOp::Mul
                            | BinaryOp::Div
                            | BinaryOp::Mod
                            | BinaryOp::FloorDiv
                            | BinaryOp::Eq
                            | BinaryOp::NotEq
                            | BinaryOp::Lt
                            | BinaryOp::LtEq
                            | BinaryOp::Gt
                            | BinaryOp::GtEq
                    )
                    && let (Some(lw), Some(rw)) =
                        (self.classify_int_width(left), self.classify_int_width(right))
                    && lw != rw
                {
                    self.emit_width_mismatch(lw, rw, *span, "binary operator");
                }
            }
            Expr::Field { object, .. } => {
                self.resolve_expr(object);
            }
            Expr::Index { object, index, .. } => {
                self.resolve_expr(object);
                self.resolve_expr(index);
            }
            Expr::List { elems, .. } | Expr::Tuple { elems, .. } => {
                for e in elems {
                    self.resolve_expr(e);
                }
            }
            Expr::Dict { entries, .. } => {
                for (k, v) in entries {
                    self.resolve_expr(k);
                    self.resolve_expr(v);
                }
            }
            Expr::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.resolve_expr(s);
                }
                if let Some(e) = end {
                    self.resolve_expr(e);
                }
            }
            Expr::StructLit { fields, .. } => {
                for (_, v) in fields {
                    self.resolve_expr(v);
                }
            }
            Expr::IfExpr {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                self.resolve_expr(cond);
                self.resolve_expr(then_expr);
                self.resolve_expr(else_expr);
            }
            Expr::Closure { body, .. } => {
                self.push_scope();
                self.resolve_expr(body);
                self.pop_scope();
            }
            Expr::FStr(parts, span) => {
                for part in parts {
                    if let FStrPart::Expr { expr: raw_expr, .. } = part {
                        reject_forbidden_in_raw_expr(raw_expr, *span, self.diagnostics);
                    }
                }
            }
            Expr::Int(_, _)
            | Expr::Float(_, _)
            | Expr::Str(_, _)
            | Expr::Bool(_, _)
            | Expr::None(_)
            | Expr::Ident(_, _)
            | Expr::Path(_, _) => {}
        }
    }
}

fn check_forbidden_expr(expr: &Expr, diagnostics: &mut Vec<Diagnostic>) {
    match expr {
        Expr::Call { callee, .. } => match callee.as_ref() {
            Expr::Ident(name, span) if is_forbidden_builtin(name) => {
                emit_forbidden_diag(name, *span, diagnostics);
            }
            Expr::Ident(name, span) if FORBIDDEN_PY_DYNAMIC.contains(&name.as_str()) => {
                emit_forbidden_py_dynamic_diag(name, *span, diagnostics);
            }
            Expr::Field { field, .. } if is_forbidden_builtin(field) => {
                emit_forbidden_diag(field, callee.span(), diagnostics);
            }
            Expr::Field { field, .. } if FORBIDDEN_PY_DYNAMIC.contains(&field.as_str()) => {
                emit_forbidden_py_dynamic_diag(field, callee.span(), diagnostics);
            }
            Expr::Path(parts, span) => {
                if let Some(last) = parts.last() {
                    if is_forbidden_builtin(last) {
                        emit_forbidden_diag(last, *span, diagnostics);
                    } else if FORBIDDEN_PY_DYNAMIC.contains(&last.as_str()) {
                        emit_forbidden_py_dynamic_diag(last, *span, diagnostics);
                    }
                }
            }
            _ => {}
        },
        Expr::Ident(name, span) if is_forbidden_builtin(name) => {
            emit_forbidden_diag(name, *span, diagnostics);
        }
        _ => {}
    }
}

fn emit_forbidden_py_dynamic_diag(name: &str, span: Span, diagnostics: &mut Vec<Diagnostic>) {
    diagnostics.push(
        Diagnostic::error(
            "RES011",
            format!("dynamic Python helper '{name}' is unsupported in Pyro static mode"),
            span,
        )
        .with_help("remove dynamic reflection/import calls for native compilation, or run this script with `pyro` or `python3`"),
    );
}

fn check_forbidden_expr_recursive(expr: &Expr, diagnostics: &mut Vec<Diagnostic>) {
    check_forbidden_expr(expr, diagnostics);
    match expr {
        Expr::Call { callee, args, .. } => {
            check_forbidden_expr_recursive(callee, diagnostics);
            for arg in args {
                check_forbidden_expr_recursive(&arg.value, diagnostics);
            }
        }
        Expr::MethodCall { receiver, args, .. } => {
            check_forbidden_expr_recursive(receiver, diagnostics);
            for arg in args {
                check_forbidden_expr_recursive(&arg.value, diagnostics);
            }
        }
        Expr::Ref { expr: inner, .. }
        | Expr::Unary { expr: inner, .. }
        | Expr::Try { expr: inner, .. }
        | Expr::Cast { expr: inner, .. }
        | Expr::Field { object: inner, .. } => {
            check_forbidden_expr_recursive(inner, diagnostics);
        }
        Expr::Binary { left, right, .. }
        | Expr::Index {
            object: left,
            index: right,
            ..
        } => {
            check_forbidden_expr_recursive(left, diagnostics);
            check_forbidden_expr_recursive(right, diagnostics);
        }
        Expr::List { elems, .. } | Expr::Tuple { elems, .. } => {
            for e in elems {
                check_forbidden_expr_recursive(e, diagnostics);
            }
        }
        Expr::Dict { entries, .. } => {
            for (k, v) in entries {
                check_forbidden_expr_recursive(k, diagnostics);
                check_forbidden_expr_recursive(v, diagnostics);
            }
        }
        Expr::Range { start, end, .. } => {
            if let Some(s) = start {
                check_forbidden_expr_recursive(s, diagnostics);
            }
            if let Some(e) = end {
                check_forbidden_expr_recursive(e, diagnostics);
            }
        }
        Expr::StructLit { fields, .. } => {
            for (_, v) in fields {
                check_forbidden_expr_recursive(v, diagnostics);
            }
        }
        Expr::IfExpr {
            cond,
            then_expr,
            else_expr,
            ..
        } => {
            check_forbidden_expr_recursive(cond, diagnostics);
            check_forbidden_expr_recursive(then_expr, diagnostics);
            check_forbidden_expr_recursive(else_expr, diagnostics);
        }
        Expr::Closure { body, .. } => check_forbidden_expr_recursive(body, diagnostics),
        Expr::FStr(parts, span) => {
            for part in parts {
                if let FStrPart::Expr { expr: raw_expr, .. } = part {
                    reject_forbidden_in_raw_expr(raw_expr, *span, diagnostics);
                }
            }
        }
        Expr::Int(_, _)
        | Expr::Float(_, _)
        | Expr::Str(_, _)
        | Expr::Bool(_, _)
        | Expr::None(_)
        | Expr::Ident(_, _)
        | Expr::Path(_, _) => {}
    }
}

/// Scans identifier tokens inside a raw f-string expression (skipping quoted literals)
/// and returns the first forbidden dynamic builtin name found, if any.
pub fn find_forbidden_in_raw_expr(raw: &str) -> Option<&'static str> {
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    let mut in_quote: Option<char> = None;

    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = in_quote {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if ch == '\'' || ch == '"' {
            in_quote = Some(ch);
            i += 1;
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect();
            if let Some(&name) = FORBIDDEN_BUILTINS.iter().find(|&&b| b == ident) {
                return Some(name);
            }
            continue;
        }
        i += 1;
    }
    None
}

fn reject_forbidden_in_raw_expr(raw: &str, span: Span, diagnostics: &mut Vec<Diagnostic>) {
    if let Some(name) = find_forbidden_in_raw_expr(raw) {
        emit_forbidden_diag(name, span, diagnostics);
    }
}

fn is_forbidden_builtin(name: &str) -> bool {
    FORBIDDEN_BUILTINS.contains(&name)
}

fn emit_forbidden_diag(name: &str, span: Span, diagnostics: &mut Vec<Diagnostic>) {
    diagnostics.push(
        Diagnostic::error(
            "RES001",
            format!("dynamic builtin '{name}' is forbidden in Pyro"),
            span,
        )
        .with_label(format!("'{name}' relies on runtime reflection or dynamic code execution"))
        .with_note("Pyro guarantees static typing, ownership checking, and zero runtime eval/reflection")
        .with_help("use typed structs, enums, traits, match expressions, or explicit dict lookups; for dynamic Python, run with `pyro` or `python3`"),
    );
}

fn extract_root_ident(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Ident(name, _) => Some(name.clone()),
        Expr::Field { object, .. } | Expr::Index { object, .. } => extract_root_ident(object),
        _ => None,
    }
}
