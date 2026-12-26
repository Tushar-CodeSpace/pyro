//! Explicit structural verifier for Stage-1 `IrProgram`.
//! Runs after resolution and before Rust codegen so malformed IR fails loudly.

use std::collections::{HashMap, HashSet};

use crate::ast::{Expr, FStrPart, FnDef, Item, Param, Stmt};
use crate::ir::{BindingKey, IrModule, IrProgram};
use crate::resolver::{FORBIDDEN_BUILTINS, FORBIDDEN_PY_DYNAMIC, find_forbidden_in_raw_expr};
use crate::span::{Diagnostic, Span};

/// Version of the shared Stage-1 / Stage-2 structural verifier contract.
/// Bump whenever `VER001`-`VER006` rules change so cached artifacts invalidate.
pub const VERIFIER_CONTRACT_VERSION: u32 = 1;

/// Validates structural invariants across the root module and all imported modules.
pub fn verify_program(ir: &IrProgram) -> Result<(), Vec<Diagnostic>> {
    let mut diagnostics = Vec::new();
    let mut seen_file_ids = HashSet::new();

    for module in std::iter::once(&ir.root_module).chain(ir.imported_modules.iter()) {
        if !seen_file_ids.insert(module.file_id) {
            diagnostics.push(Diagnostic::error(
                "VER001",
                format!(
                    "duplicate file_id {} for module '{}'",
                    module.file_id, module.name
                ),
                Span::default(),
            ));
        }
        verify_module(module, &mut diagnostics);
    }

    if diagnostics.is_empty() {
        Ok(())
    } else {
        Err(diagnostics)
    }
}

fn verify_module(module: &IrModule, diagnostics: &mut Vec<Diagnostic>) {
    if module.name.is_empty() {
        diagnostics.push(Diagnostic::error(
            "VER001",
            "module name must not be empty",
            Span::new(module.file_id, 0, 0),
        ));
    }

    let mut seen_types = HashSet::new();
    let mut seen_fns = HashSet::new();
    let mut declared_bindings: HashMap<BindingKey, bool> = HashMap::new(); // key -> is_explicit_immutable_let

    for item in &module.items {
        match item {
            Item::Struct(s) => {
                if s.name.is_empty() || !seen_types.insert(s.name.clone()) {
                    diagnostics.push(Diagnostic::error(
                        "VER002",
                        format!("invalid or duplicate struct '{}'", s.name),
                        s.span,
                    ));
                }
                let mut seen_fields = HashSet::new();
                for f in &s.fields {
                    if f.name.is_empty() || !seen_fields.insert(f.name.clone()) {
                        diagnostics.push(Diagnostic::error(
                            "VER002",
                            format!("invalid or duplicate field '{}' in struct '{}'", f.name, s.name),
                            f.span,
                        ));
                    }
                }
            }
            Item::Enum(e) => {
                if e.name.is_empty() || !seen_types.insert(e.name.clone()) {
                    diagnostics.push(Diagnostic::error(
                        "VER002",
                        format!("invalid or duplicate enum '{}'", e.name),
                        e.span,
                    ));
                }
                let mut seen_variants = HashSet::new();
                for v in &e.variants {
                    if v.name.is_empty() || !seen_variants.insert(v.name.clone()) {
                        diagnostics.push(Diagnostic::error(
                            "VER002",
                            format!(
                                "invalid or duplicate variant '{}' in enum '{}'",
                                v.name, e.name
                            ),
                            v.span,
                        ));
                    }
                }
            }
            Item::Trait(tr) => {
                if tr.name.is_empty() || !seen_types.insert(tr.name.clone()) {
                    diagnostics.push(Diagnostic::error(
                        "VER002",
                        format!("invalid or duplicate trait '{}'", tr.name),
                        tr.span,
                    ));
                }
                for method in &tr.methods {
                    verify_params(&method.name, &method.params, method.span, diagnostics);
                    if let Some(body) = &method.default_body {
                        for p in &method.params {
                            declared_bindings.insert(BindingKey::from_span(p.span), false);
                        }
                        verify_block(body, 0, &mut declared_bindings, diagnostics);
                    }
                }
            }
            Item::Function(f) => {
                if f.name.is_empty() || !seen_fns.insert(f.name.clone()) {
                    diagnostics.push(Diagnostic::error(
                        "VER002",
                        format!("invalid or duplicate function '{}'", f.name),
                        f.span,
                    ));
                }
                verify_fn(f, &mut declared_bindings, diagnostics);
            }
            Item::Impl(imp) => {
                for method in &imp.methods {
                    verify_fn(method, &mut declared_bindings, diagnostics);
                }
            }
            Item::Const(c) => {
                verify_expr(&c.value, diagnostics);
            }
            Item::Import(_) | Item::TypeAlias(_) => {}
        }
    }

    // Verify inferred_mut_bindings belong to this module and never override explicit immutable `let`.
    for key in &module.inferred_mut_bindings {
        if key.file_id != module.file_id {
            diagnostics.push(Diagnostic::error(
                "VER005",
                format!(
                    "inferred mut binding references foreign file_id {} (expected {})",
                    key.file_id, module.file_id
                ),
                Span::new(module.file_id, key.start, key.end),
            ));
            continue;
        }
        match declared_bindings.get(key) {
            None => {
                diagnostics.push(Diagnostic::error(
                    "VER005",
                    format!(
                        "inferred mut binding at {}..{} does not match any declared binding in '{}'",
                        key.start, key.end, module.name
                    ),
                    Span::new(module.file_id, key.start, key.end),
                ));
            }
            Some(true) => {
                diagnostics.push(Diagnostic::error(
                    "VER006",
                    format!(
                        "inferred mutability illegally overrides explicit immutable `let` at {}..{}",
                        key.start, key.end
                    ),
                    Span::new(module.file_id, key.start, key.end),
                ));
            }
            Some(false) => {}
        }
    }
}

fn verify_fn(
    f: &FnDef,
    declared_bindings: &mut HashMap<BindingKey, bool>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    verify_params(&f.name, &f.params, f.span, diagnostics);
    for p in &f.params {
        declared_bindings.insert(BindingKey::from_span(p.span), false);
    }
    verify_block(&f.body, 0, declared_bindings, diagnostics);
}

fn verify_params(
    fn_name: &str,
    params: &[Param],
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut seen = HashSet::new();
    for p in params {
        if p.name.is_empty() || !seen.insert(p.name.clone()) {
            diagnostics.push(Diagnostic::error(
                "VER003",
                format!("invalid or duplicate parameter '{}' in function '{}'", p.name, fn_name),
                if p.span.end > p.span.start { p.span } else { span },
            ));
        }
    }
}

fn verify_block(
    stmts: &[Stmt],
    loop_depth: usize,
    declared_bindings: &mut HashMap<BindingKey, bool>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Let {
                explicit_let,
                explicit_mut,
                value,
                span,
                ..
            } => {
                declared_bindings.insert(
                    BindingKey::from_span(*span),
                    *explicit_let && !*explicit_mut,
                );
                verify_expr(value, diagnostics);
            }
            Stmt::Assign {
                target,
                value,
                span,
                ..
            } => {
                if matches!(target, Expr::Ident(_, _)) {
                    declared_bindings
                        .entry(BindingKey::from_span(*span))
                        .or_insert(false);
                }
                verify_expr(target, diagnostics);
                verify_expr(value, diagnostics);
            }
            Stmt::Expr { expr, .. } => verify_expr(expr, diagnostics),
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    verify_expr(v, diagnostics);
                }
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                for (cond, body) in branches {
                    verify_expr(cond, diagnostics);
                    verify_block(body, loop_depth, declared_bindings, diagnostics);
                }
                if let Some(eb) = else_body {
                    verify_block(eb, loop_depth, declared_bindings, diagnostics);
                }
            }
            Stmt::For { iter, body, .. } => {
                verify_expr(iter, diagnostics);
                verify_block(body, loop_depth + 1, declared_bindings, diagnostics);
            }
            Stmt::While { cond, body, .. } => {
                verify_expr(cond, diagnostics);
                verify_block(body, loop_depth + 1, declared_bindings, diagnostics);
            }
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                verify_expr(scrutinee, diagnostics);
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        verify_expr(guard, diagnostics);
                    }
                    verify_block(&arm.body, loop_depth, declared_bindings, diagnostics);
                }
            }
            Stmt::Break(span) => {
                if loop_depth == 0 {
                    diagnostics.push(Diagnostic::error(
                        "VER004",
                        "'break' outside of loop in IR",
                        *span,
                    ));
                }
            }
            Stmt::Continue(span) => {
                if loop_depth == 0 {
                    diagnostics.push(Diagnostic::error(
                        "VER004",
                        "'continue' outside of loop in IR",
                        *span,
                    ));
                }
            }
            Stmt::Pass(_) => {}
        }
    }
}

fn verify_expr(expr: &Expr, diagnostics: &mut Vec<Diagnostic>) {
    match expr {
        Expr::Ident(name, span) if FORBIDDEN_BUILTINS.contains(&name.as_str()) => {
            diagnostics.push(Diagnostic::error(
                "VER004",
                format!("forbidden dynamic builtin '{name}' survived resolution"),
                *span,
            ));
        }
        Expr::Call { callee, args, .. } => {
            if let Expr::Ident(name, span) = callee.as_ref()
                && FORBIDDEN_PY_DYNAMIC.contains(&name.as_str())
            {
                diagnostics.push(Diagnostic::error(
                    "VER004",
                    format!("forbidden dynamic Python helper '{name}' survived resolution"),
                    *span,
                ));
            }
            verify_expr(callee, diagnostics);
            for arg in args {
                verify_expr(&arg.value, diagnostics);
            }
        }
        Expr::MethodCall { receiver, args, .. } => {
            verify_expr(receiver, diagnostics);
            for arg in args {
                verify_expr(&arg.value, diagnostics);
            }
        }
        Expr::Ref { expr: inner, .. }
        | Expr::Unary { expr: inner, .. }
        | Expr::Try { expr: inner, .. }
        | Expr::Cast { expr: inner, .. }
        | Expr::Field { object: inner, .. } => verify_expr(inner, diagnostics),
        Expr::Binary { left, right, .. }
        | Expr::Index {
            object: left,
            index: right,
            ..
        } => {
            verify_expr(left, diagnostics);
            verify_expr(right, diagnostics);
        }
        Expr::List { elems, .. } | Expr::Tuple { elems, .. } => {
            for e in elems {
                verify_expr(e, diagnostics);
            }
        }
        Expr::Dict { entries, .. } => {
            for (k, v) in entries {
                verify_expr(k, diagnostics);
                verify_expr(v, diagnostics);
            }
        }
        Expr::Range { start, end, .. } => {
            if let Some(s) = start {
                verify_expr(s, diagnostics);
            }
            if let Some(e) = end {
                verify_expr(e, diagnostics);
            }
        }
        Expr::StructLit { fields, .. } => {
            for (_, v) in fields {
                verify_expr(v, diagnostics);
            }
        }
        Expr::IfExpr {
            cond,
            then_expr,
            else_expr,
            ..
        } => {
            verify_expr(cond, diagnostics);
            verify_expr(then_expr, diagnostics);
            verify_expr(else_expr, diagnostics);
        }
        Expr::Closure { body, .. } => verify_expr(body, diagnostics),
        Expr::FStr(parts, span) => {
            for part in parts {
                if let FStrPart::Expr { expr: raw, .. } = part
                    && let Some(name) = find_forbidden_in_raw_expr(raw)
                {
                    diagnostics.push(Diagnostic::error(
                        "VER004",
                        format!("forbidden dynamic builtin '{name}' survived in f-string"),
                        *span,
                    ));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Program;
    use std::path::PathBuf;

    fn empty_ir() -> IrProgram {
        let root = IrModule::from_program(
            "main".into(),
            PathBuf::from("main.oxp"),
            0,
            Program {
                items: Vec::new(),
                span: Span::default(),
            },
        );
        IrProgram {
            root_module: root,
            imported_modules: Vec::new(),
        }
    }

    #[test]
    fn rejects_duplicate_file_id() {
        let mut ir = empty_ir();
        ir.imported_modules.push(IrModule::from_program(
            "dup".into(),
            PathBuf::from("dup.oxp"),
            0,
            Program {
                items: Vec::new(),
                span: Span::default(),
            },
        ));
        let errs = verify_program(&ir).unwrap_err();
        assert!(errs.iter().any(|d| d.code.as_deref() == Some("VER001")));
    }

    #[test]
    fn rejects_foreign_or_unknown_inferred_mut_binding() {
        let mut ir = empty_ir();
        ir.root_module.inferred_mut_bindings.insert(BindingKey {
            file_id: 99,
            start: 0,
            end: 5,
        });
        let errs = verify_program(&ir).unwrap_err();
        assert!(errs.iter().any(|d| d.code.as_deref() == Some("VER005")));
    }

    #[test]
    fn rejects_inferred_mut_on_explicit_immutable_let() {
        let sp = Span::new(0, 10, 15);
        let stmt = Stmt::Let {
            name: "x".into(),
            ty: None,
            explicit_let: true,
            explicit_mut: false,
            value: Expr::Int("1".into(), sp),
            span: sp,
        };
        let func = FnDef {
            name: "main".into(),
            is_pub: false,
            type_params: Vec::new(),
            params: Vec::new(),
            ret_type: None,
            body: vec![stmt],
            span: sp,
        };
        let mut ir = IrProgram {
            root_module: IrModule::from_program(
                "main".into(),
                PathBuf::from("main.oxp"),
                0,
                Program {
                    items: vec![Item::Function(func)],
                    span: sp,
                },
            ),
            imported_modules: Vec::new(),
        };
        ir.root_module
            .inferred_mut_bindings
            .insert(BindingKey::from_span(sp));
        let errs = verify_program(&ir).unwrap_err();
        assert!(errs.iter().any(|d| d.code.as_deref() == Some("VER006")));
    }

    #[test]
    fn rejects_surviving_forbidden_builtin_and_orphan_break() {
        let sp = Span::new(0, 1, 5);
        let func = FnDef {
            name: "main".into(),
            is_pub: false,
            type_params: Vec::new(),
            params: Vec::new(),
            ret_type: None,
            body: vec![
                Stmt::Expr {
                    expr: Expr::Ident("eval".into(), sp),
                    span: sp,
                },
                Stmt::Expr {
                    expr: Expr::Call {
                        callee: Box::new(Expr::Ident("__import__".into(), sp)),
                        args: Vec::new(),
                        span: sp,
                    },
                    span: sp,
                },
                Stmt::Break(sp),
            ],
            span: sp,
        };
        let ir = IrProgram {
            root_module: IrModule::from_program(
                "main".into(),
                PathBuf::from("main.oxp"),
                0,
                Program {
                    items: vec![Item::Function(func)],
                    span: sp,
                },
            ),
            imported_modules: Vec::new(),
        };
        let errs = verify_program(&ir).unwrap_err();
        let ver4 = errs
            .iter()
            .filter(|d| d.code.as_deref() == Some("VER004"))
            .count();
        assert_eq!(ver4, 3);
    }
}
