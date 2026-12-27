use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::lexer::tokenize;
use crate::parser::parse;
use crate::span::Diagnostic;

pub fn format_source(path: &Path, src: &str) -> Result<String, Diagnostic> {
    let tokens = tokenize(0, src)?;
    let program = parse(tokens)?;
    let mut f = Formatter {
        out: String::new(),
        indent: 0,
    };
    f.fmt_program(&program);
    let _ = path;
    Ok(f.out)
}

pub fn format_targets(targets: &[PathBuf], check_only: bool) -> Result<(), String> {
    let mut files = Vec::new();
    for target in targets {
        collect_oxp_files(target, &mut files)?;
    }
    if files.is_empty() {
        return Err("no '.py' files found to format".to_string());
    }
    files.sort();

    let mut unformatted = Vec::new();
    for file in files {
        let src = fs::read_to_string(&file)
            .map_err(|e| format!("failed to read '{}': {e}", file.display()))?;
        let formatted = format_source(&file, &src).map_err(|d| {
            format!("{}: {}", file.display(), d.message)
        })?;
        if src != formatted {
            if check_only {
                unformatted.push(file);
            } else {
                fs::write(&file, formatted)
                    .map_err(|e| format!("failed to write '{}': {e}", file.display()))?;
                println!("formatted {}", file.display());
            }
        }
    }

    if check_only && !unformatted.is_empty() {
        let mut msg = String::from("formatting check failed for:\n");
        for f in unformatted {
            msg.push_str(&format!("  {}\n", f.display()));
        }
        return Err(msg);
    }
    Ok(())
}

fn collect_oxp_files(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if path.is_file() {
        if path.extension().and_then(|s| s.to_str()) == Some("oxp") {
            out.push(path.to_path_buf());
        }
        return Ok(());
    }
    if path.is_dir() {
        let entries = fs::read_dir(path)
            .map_err(|e| format!("failed to read dir '{}': {e}", path.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            collect_oxp_files(&entry.path(), out)?;
        }
        return Ok(());
    }
    Err(format!("path does not exist: '{}'", path.display()))
}

struct Formatter {
    out: String,
    indent: usize,
}

impl Formatter {
    fn line(&mut self, s: &str) {
        if !s.is_empty() {
            for _ in 0..self.indent {
                self.out.push_str("    ");
            }
            self.out.push_str(s);
        }
        self.out.push('\n');
    }

    fn fmt_program(&mut self, program: &Program) {
        let mut prev_was_import = false;
        for (idx, item) in program.items.iter().enumerate() {
            let is_import = matches!(item, Item::Import(_));
            if idx > 0 {
                if is_import && prev_was_import {
                    // Keep consecutive imports tightly grouped.
                } else {
                    self.out.push('\n');
                    if !is_import && !prev_was_import {
                        self.out.push('\n');
                    }
                }
            }
            self.fmt_item(item);
            prev_was_import = is_import;
        }
    }

    fn fmt_item(&mut self, item: &Item) {
        match item {
            Item::Import(imp) => {
                let path = imp.module.join(".");
                if let Some(names) = &imp.names {
                    let rendered: Vec<String> = names
                        .iter()
                        .map(|n| match &n.alias {
                            Some(a) => format!("{} as {a}", n.name),
                            None => n.name.clone(),
                        })
                        .collect();
                    self.line(&format!("from {path} import {}", rendered.join(", ")));
                } else if let Some(alias) = &imp.alias {
                    self.line(&format!("import {path} as {alias}"));
                } else {
                    self.line(&format!("import {path}"));
                }
            }
            Item::Struct(s) => {
                let vis = if s.is_pub { "pub " } else { "" };
                let tp = fmt_tp(&s.type_params);
                self.line(&format!("{vis}struct {}{tp}:", s.name));
                self.indent += 1;
                if s.fields.is_empty() {
                    self.line("pass");
                } else {
                    for f in &s.fields {
                        let fv = if f.is_pub { "pub " } else { "" };
                        self.line(&format!("{fv}{}: {}", f.name, fmt_type(&f.ty)));
                    }
                }
                self.indent -= 1;
            }
            Item::Enum(e) => {
                let vis = if e.is_pub { "pub " } else { "" };
                let tp = fmt_tp(&e.type_params);
                self.line(&format!("{vis}enum {}{tp}:", e.name));
                self.indent += 1;
                if e.variants.is_empty() {
                    self.line("pass");
                } else {
                    for v in &e.variants {
                        match &v.kind {
                            VariantKind::Unit => self.line(&v.name),
                            VariantKind::Tuple(tys) => {
                                let parts: Vec<String> = tys.iter().map(fmt_type).collect();
                                self.line(&format!("{}({})", v.name, parts.join(", ")));
                            }
                            VariantKind::Struct(fields) => {
                                let parts: Vec<String> = fields
                                    .iter()
                                    .map(|f| format!("{}: {}", f.name, fmt_type(&f.ty)))
                                    .collect();
                                self.line(&format!("{} {{ {} }}", v.name, parts.join(", ")));
                            }
                        }
                    }
                }
                self.indent -= 1;
            }
            Item::Trait(t) => {
                let vis = if t.is_pub { "pub " } else { "" };
                let tp = fmt_tp(&t.type_params);
                self.line(&format!("{vis}trait {}{tp}:", t.name));
                self.indent += 1;
                if t.methods.is_empty() {
                    self.line("pass");
                } else {
                    for (idx, m) in t.methods.iter().enumerate() {
                        if idx > 0 {
                            self.out.push('\n');
                        }
                        let mtp = fmt_tp(&m.type_params);
                        let params = fmt_params(&m.params);
                        let ret = m
                            .ret_type
                            .as_ref()
                            .map(|r| format!(" -> {}", fmt_type(r)))
                            .unwrap_or_default();
                        if let Some(body) = &m.default_body {
                            self.line(&format!("def {}{mtp}({params}){ret}:", m.name));
                            self.indent += 1;
                            self.fmt_block(body);
                            self.indent -= 1;
                        } else {
                            self.line(&format!("def {}{mtp}({params}){ret}", m.name));
                        }
                    }
                }
                self.indent -= 1;
            }
            Item::Impl(imp) => {
                let tp = fmt_tp(&imp.type_params);
                let header = if let Some(tr) = &imp.trait_name {
                    format!("impl{tp} {} for {}:", fmt_type(tr), fmt_type(&imp.target))
                } else {
                    format!("impl{tp} {}:", fmt_type(&imp.target))
                };
                self.line(&header);
                self.indent += 1;
                for (idx, method) in imp.methods.iter().enumerate() {
                    if idx > 0 {
                        self.out.push('\n');
                    }
                    self.fmt_fn(method);
                }
                self.indent -= 1;
            }
            Item::Function(f) => self.fmt_fn(f),
            Item::Const(c) => {
                let vis = if c.is_pub { "pub " } else { "" };
                self.line(&format!(
                    "{vis}const {}: {} = {}",
                    c.name,
                    fmt_type(&c.ty),
                    fmt_expr(&c.value)
                ));
            }
            Item::TypeAlias(t) => {
                let vis = if t.is_pub { "pub " } else { "" };
                let tp = fmt_tp(&t.type_params);
                self.line(&format!("{vis}type {}{tp} = {}", t.name, fmt_type(&t.ty)));
            }
        }
    }

    fn fmt_fn(&mut self, f: &FnDef) {
        let vis = if f.is_pub { "pub " } else { "" };
        let tp = fmt_tp(&f.type_params);
        let params = fmt_params(&f.params);
        let ret = f
            .ret_type
            .as_ref()
            .map(|r| format!(" -> {}", fmt_type(r)))
            .unwrap_or_default();
        self.line(&format!("{vis}def {}{tp}({params}){ret}:", f.name));
        self.indent += 1;
        self.fmt_block(&f.body);
        self.indent -= 1;
    }

    fn fmt_block(&mut self, stmts: &[Stmt]) {
        if stmts.is_empty() {
            self.line("pass");
            return;
        }
        for stmt in stmts {
            self.fmt_stmt(stmt);
        }
    }

    fn fmt_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let {
                name,
                ty,
                explicit_let,
                explicit_mut,
                value,
                ..
            } => {
                let prefix = if *explicit_let {
                    if *explicit_mut { "let mut " } else { "let " }
                } else {
                    ""
                };
                let ty_str = ty
                    .as_ref()
                    .map(|t| format!(": {}", fmt_type(t)))
                    .unwrap_or_default();
                self.line(&format!("{prefix}{name}{ty_str} = {}", fmt_expr(value)));
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                let op_str = match op {
                    AssignOp::Assign => "=",
                    AssignOp::AddAssign => "+=",
                    AssignOp::SubAssign => "-=",
                    AssignOp::MulAssign => "*=",
                    AssignOp::DivAssign => "/=",
                    AssignOp::ModAssign => "%=",
                };
                self.line(&format!(
                    "{} {op_str} {}",
                    fmt_expr(target),
                    fmt_expr(value)
                ));
            }
            Stmt::Expr { expr, .. } => self.line(&fmt_expr(expr)),
            Stmt::Return { value, .. } => match value {
                Some(v) => self.line(&format!("return {}", fmt_expr(v))),
                None => self.line("return"),
            },
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                for (idx, (cond, body)) in branches.iter().enumerate() {
                    if idx == 0 {
                        self.line(&format!("if {}:", fmt_expr(cond)));
                    } else {
                        self.line(&format!("elif {}:", fmt_expr(cond)));
                    }
                    self.indent += 1;
                    self.fmt_block(body);
                    self.indent -= 1;
                }
                if let Some(eb) = else_body {
                    self.line("else:");
                    self.indent += 1;
                    self.fmt_block(eb);
                    self.indent -= 1;
                }
            }
            Stmt::For {
                pattern,
                iter,
                body,
                ..
            } => {
                self.line(&format!("for {} in {}:", fmt_pat(pattern), fmt_expr(iter)));
                self.indent += 1;
                self.fmt_block(body);
                self.indent -= 1;
            }
            Stmt::While { cond, body, .. } => {
                self.line(&format!("while {}:", fmt_expr(cond)));
                self.indent += 1;
                self.fmt_block(body);
                self.indent -= 1;
            }
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                self.line(&format!("match {}:", fmt_expr(scrutinee)));
                self.indent += 1;
                for arm in arms {
                    let guard = arm
                        .guard
                        .as_ref()
                        .map(|g| format!(" if {}", fmt_expr(g)))
                        .unwrap_or_default();
                    self.line(&format!("case {}{guard}:", fmt_pat(&arm.pattern)));
                    self.indent += 1;
                    self.fmt_block(&arm.body);
                    self.indent -= 1;
                }
                self.indent -= 1;
            }
            Stmt::Break(_) => self.line("break"),
            Stmt::Continue(_) => self.line("continue"),
            Stmt::Pass(_) => self.line("pass"),
        }
    }
}

fn fmt_tp(params: &[String]) -> String {
    if params.is_empty() {
        String::new()
    } else {
        format!("[{}]", params.join(", "))
    }
}

fn fmt_params(params: &[Param]) -> String {
    params
        .iter()
        .map(|p| match p.self_kind {
            Some(SelfKind::Ref) => "self".to_string(),
            Some(SelfKind::MutRef) => "&mut self".to_string(),
            Some(SelfKind::Value) => "self".to_string(),
            Some(SelfKind::MutValue) => "mut self".to_string(),
            None => match &p.ty {
                Some(t) => format!("{}: {}", p.name, fmt_type(t)),
                None => p.name.clone(),
            },
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn fmt_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Unit(_) => "None".to_string(),
        TypeExpr::Result { ok, err, .. } => format!("{} or {}", fmt_type(ok), fmt_type(err)),
        TypeExpr::Option { inner, .. } => format!("{}?", fmt_type(inner)),
        TypeExpr::Ref { is_mut, inner, .. } => {
            if *is_mut {
                format!("&mut {}", fmt_type(inner))
            } else {
                format!("&{}", fmt_type(inner))
            }
        }
        TypeExpr::Slice { inner, .. } => format!("[{}]", fmt_type(inner)),
        TypeExpr::Tuple { elems, .. } => {
            let parts: Vec<String> = elems.iter().map(fmt_type).collect();
            format!("({})", parts.join(", "))
        }
        TypeExpr::Named { path, args, .. } => {
            let base = path.join(".");
            if args.is_empty() {
                base
            } else {
                let parts: Vec<String> = args.iter().map(fmt_type).collect();
                format!("{base}[{}]", parts.join(", "))
            }
        }
    }
}

fn fmt_pat(pat: &Pattern) -> String {
    match pat {
        Pattern::Wildcard(_) => "_".to_string(),
        Pattern::Ident(n, _) => n.clone(),
        Pattern::Literal(e, _) => fmt_expr(e),
        Pattern::Path { path, .. } => path.join("."),
        Pattern::TupleStruct { path, fields, .. } => {
            let inner: Vec<String> = fields.iter().map(fmt_pat).collect();
            format!("{}({})", path.join("."), inner.join(", "))
        }
        Pattern::Struct {
            path, fields, rest, ..
        } => {
            let mut parts: Vec<String> = fields
                .iter()
                .map(|(k, v)| match v {
                    Some(p) => format!("{k}: {}", fmt_pat(p)),
                    None => k.clone(),
                })
                .collect();
            if *rest {
                parts.push("..".to_string());
            }
            format!("{} {{ {} }}", path.join("."), parts.join(", "))
        }
        Pattern::Tuple { elems, .. } => {
            let parts: Vec<String> = elems.iter().map(fmt_pat).collect();
            format!("({})", parts.join(", "))
        }
        Pattern::Or { alts, .. } => alts.iter().map(fmt_pat).collect::<Vec<_>>().join(" | "),
    }
}

fn fmt_expr(expr: &Expr) -> String {
    match expr {
        Expr::Int(v, _) | Expr::Float(v, _) => v.clone(),
        Expr::Str(s, _) => format!("\"{}\"", escape_oxp_str(s)),
        Expr::FStr(parts, _) => {
            let mut inner = String::new();
            for p in parts {
                match p {
                    FStrPart::Literal(l) => {
                        for ch in l.chars() {
                            if ch == '{' {
                                inner.push_str("{{");
                            } else if ch == '}' {
                                inner.push_str("}}");
                            } else if ch == '"' {
                                inner.push_str("\\\"");
                            } else if ch == '\n' {
                                inner.push_str("\\n");
                            } else if ch == '\\' {
                                inner.push_str("\\\\");
                            } else {
                                inner.push(ch);
                            }
                        }
                    }
                    FStrPart::Expr { expr, format_spec } => {
                        if let Some(spec) = format_spec {
                            inner.push_str(&format!("{{{expr}:{spec}}}"));
                        } else {
                            inner.push_str(&format!("{{{expr}}}"));
                        }
                    }
                }
            }
            format!("f\"{inner}\"")
        }
        Expr::Bool(true, _) => "True".to_string(),
        Expr::Bool(false, _) => "False".to_string(),
        Expr::None(_) => "None".to_string(),
        Expr::Ident(n, _) => n.clone(),
        Expr::Path(p, _) => p.join("::"),
        Expr::Unary { op, expr, .. } => match op {
            UnaryOp::Neg => format!("-{}", fmt_expr(expr)),
            UnaryOp::Not => format!("not {}", fmt_expr(expr)),
            UnaryOp::BitNot => format!("~{}", fmt_expr(expr)),
        },
        Expr::Binary {
            left, op, right, ..
        } => {
            let op_str = match op {
                BinaryOp::Or => "or",
                BinaryOp::And => "and",
                BinaryOp::Eq => "==",
                BinaryOp::NotEq => "!=",
                BinaryOp::Is => "is",
                BinaryOp::IsNot => "is not",
                BinaryOp::Lt => "<",
                BinaryOp::LtEq => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::GtEq => ">=",
                BinaryOp::BitOr => "|",
                BinaryOp::BitXor => "^",
                BinaryOp::BitAnd => "&",
                BinaryOp::Shl => "<<",
                BinaryOp::Shr => ">>",
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                BinaryOp::FloorDiv => "//",
                BinaryOp::Mod => "%",
                BinaryOp::Pow => "**",
            };
            format!("{} {op_str} {}", fmt_expr(left), fmt_expr(right))
        }
        Expr::Call { callee, args, .. } => {
            let parts: Vec<String> = args
                .iter()
                .map(|a| match &a.name {
                    Some(n) => format!("{n}={}", fmt_expr(&a.value)),
                    None => fmt_expr(&a.value),
                })
                .collect();
            format!("{}({})", fmt_expr(callee), parts.join(", "))
        }
        Expr::MethodCall {
            receiver,
            method,
            args,
            ..
        } => {
            let parts: Vec<String> = args
                .iter()
                .map(|a| match &a.name {
                    Some(n) => format!("{n}={}", fmt_expr(&a.value)),
                    None => fmt_expr(&a.value),
                })
                .collect();
            format!("{}.{method}({})", fmt_expr(receiver), parts.join(", "))
        }
        Expr::Field { object, field, .. } => format!("{}.{field}", fmt_expr(object)),
        Expr::Index { object, index, .. } => format!("{}[{}]", fmt_expr(object), fmt_expr(index)),
        Expr::Try { expr, .. } => format!("{}?", fmt_expr(expr)),
        Expr::Ref { is_mut, expr, .. } => {
            if *is_mut {
                format!("&mut {}", fmt_expr(expr))
            } else {
                format!("&{}", fmt_expr(expr))
            }
        }
        Expr::Cast { expr, ty, .. } => format!("{} as {}", fmt_expr(expr), fmt_type(ty)),
        Expr::List { elems, .. } => {
            let parts: Vec<String> = elems.iter().map(fmt_expr).collect();
            format!("[{}]", parts.join(", "))
        }
        Expr::Tuple { elems, .. } => {
            let parts: Vec<String> = elems.iter().map(fmt_expr).collect();
            if parts.len() == 1 {
                format!("({},)", parts[0])
            } else {
                format!("({})", parts.join(", "))
            }
        }
        Expr::Dict { entries, .. } => {
            let parts: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}: {}", fmt_expr(k), fmt_expr(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Expr::Range {
            start,
            end,
            inclusive,
            ..
        } => {
            let s = start.as_ref().map(|e| fmt_expr(e)).unwrap_or_default();
            let e = end.as_ref().map(|e| fmt_expr(e)).unwrap_or_default();
            if *inclusive {
                format!("{s}..={e}")
            } else {
                format!("{s}..{e}")
            }
        }
        Expr::StructLit { path, fields, .. } => {
            let parts: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("{k}: {}", fmt_expr(v)))
                .collect();
            format!("{} {{ {} }}", path.join("."), parts.join(", "))
        }
        Expr::IfExpr {
            cond,
            then_expr,
            else_expr,
            ..
        } => format!(
            "{} if {} else {}",
            fmt_expr(then_expr),
            fmt_expr(cond),
            fmt_expr(else_expr)
        ),
        Expr::Closure { params, body, .. } => {
            format!("lambda {}: {}", params.join(", "), fmt_expr(body))
        }
    }
}

fn escape_oxp_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            other => out.push(other),
        }
    }
    out
}
