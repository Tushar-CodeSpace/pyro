use crate::ast::*;
use crate::lexer::{Token, TokenKind};
use crate::span::{Diagnostic, Span};

pub fn parse(tokens: Vec<Token>) -> Result<Program, Diagnostic> {
    let mut parser = Parser { tokens, pos: 0 };
    parser.parse_program()
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("tokens must end with Eof"))
    }

    fn peek_kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    fn peek_next_kind(&self) -> Option<&TokenKind> {
        self.tokens.get(self.pos + 1).map(|t| &t.kind)
    }

    fn peek_at_kind(&self, offset: usize) -> Option<&TokenKind> {
        self.tokens.get(self.pos + offset).map(|t| &t.kind)
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if !matches!(tok.kind, TokenKind::Eof) {
            self.pos += 1;
        }
        tok
    }

    fn check(&self, kind: &TokenKind) -> bool {
        self.peek_kind() == kind
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, expected_desc: &str) -> Result<Token, Diagnostic> {
        if self.check(kind) {
            Ok(self.advance())
        } else {
            Err(Diagnostic::error(
                "PAR001",
                format!(
                    "expected {expected_desc}, found {}",
                    describe_token(self.peek_kind())
                ),
                self.peek().span,
            ))
        }
    }

    fn expect_ident(&mut self, desc: &str) -> Result<(String, Span), Diagnostic> {
        match self.peek_kind().clone() {
            TokenKind::Ident(name) => {
                let tok = self.advance();
                Ok((name, tok.span))
            }
            _ => Err(Diagnostic::error(
                "PAR002",
                format!("expected {desc}, found {}", describe_token(self.peek_kind())),
                self.peek().span,
            )),
        }
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek_kind(), TokenKind::Newline) {
            self.advance();
        }
    }

    fn skip_newlines_and_semicolons(&mut self) {
        while matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Semicolon) {
            self.advance();
        }
    }

    fn expect_newline_or_eof(&mut self) -> Result<(), Diagnostic> {
        if matches!(
            self.peek_kind(),
            TokenKind::Newline | TokenKind::Semicolon | TokenKind::Dedent | TokenKind::Eof
        ) {
            self.skip_newlines_and_semicolons();
            Ok(())
        } else {
            Err(Diagnostic::error(
                "PAR003",
                format!(
                    "expected end of line, found {}",
                    describe_token(self.peek_kind())
                ),
                self.peek().span,
            ))
        }
    }

    fn is_item_start(&self) -> bool {
        matches!(
            self.peek_kind(),
            TokenKind::Pub
                | TokenKind::Import
                | TokenKind::From
                | TokenKind::Struct
                | TokenKind::Enum
                | TokenKind::Trait
                | TokenKind::Impl
                | TokenKind::Def
                | TokenKind::Const
                | TokenKind::Type
        )
    }

    fn parse_program(&mut self) -> Result<Program, Diagnostic> {
        let start = self.peek().span;
        let mut items = Vec::new();
        let mut top_stmts = Vec::new();
        self.skip_newlines_and_semicolons();
        while !matches!(self.peek_kind(), TokenKind::Eof) {
            // Allow standard Python `if __name__ == "__main__": main()` entrypoint guard.
            if self.check(&TokenKind::If) {
                self.skip_python_main_guard()?;
                self.skip_newlines_and_semicolons();
                continue;
            }
            if self.is_item_start() {
                items.push(self.parse_item()?);
            } else if matches!(self.peek_kind(), TokenKind::Ident(s) if s == "class") {
                let mut class_items = self.parse_class(false)?;
                items.append(&mut class_items);
            } else if self.check(&TokenKind::Return) {
                return Err(Diagnostic::error(
                    "PAR004",
                    "`return` is only valid inside a function",
                    self.peek().span,
                ));
            } else {
                top_stmts.push(self.parse_stmt()?);
            }
            self.skip_newlines_and_semicolons();
        }
        if !top_stmts.is_empty() {
            let has_main = items
                .iter()
                .any(|item| matches!(item, Item::Function(f) if f.name == "main"));
            if has_main {
                return Err(Diagnostic::error(
                    "PAR011",
                    "cannot mix top-level statements with an explicit `def main():`",
                    top_stmts[0].span(),
                )
                .with_help("move top-level statements inside `def main():`"));
            }
            let first_span = top_stmts[0].span();
            let last_span = top_stmts.last().map(|s| s.span()).unwrap_or(first_span);
            items.push(Item::Function(FnDef {
                is_pub: false,
                name: "main".to_string(),
                type_params: Vec::new(),
                params: Vec::new(),
                ret_type: None,
                body: top_stmts,
                span: first_span.merge(last_span),
            }));
        }
        let end = self.peek().span;
        Ok(Program {
            items,
            span: start.merge(end),
        })
    }

    /// Accepts only `if __name__ == "__main__": main()` (or `pass`) at module top level;
    /// arbitrary top-level imperative code is rejected loudly with `PAR010`.
    fn skip_python_main_guard(&mut self) -> Result<(), Diagnostic> {
        let start = self.expect(&TokenKind::If, "'if'")?.span;
        let is_name_guard = match (
            self.peek_kind(),
            self.peek_at_kind(1),
            self.peek_at_kind(2),
        ) {
            (
                TokenKind::Ident(ident),
                Some(TokenKind::EqEq),
                Some(TokenKind::Str(lit)),
            ) if ident == "__name__" && lit == "__main__" => true,
            _ => false,
        };
        if !is_name_guard {
            return Err(Diagnostic::error(
                "PAR010",
                "only `if __name__ == \"__main__\":` is allowed as a top-level `if` statement",
                start,
            )
            .with_help("move top-level logic inside `def main():`"));
        }
        self.advance(); // __name__
        self.advance(); // ==
        self.advance(); // "__main__"
        self.expect(&TokenKind::Colon, "':'")?;
        self.expect(&TokenKind::Newline, "newline")?;
        self.expect(&TokenKind::Indent, "indented __main__ block")?;
        self.skip_newlines();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            let stmt_span = self.peek().span;
            if self.eat(&TokenKind::Pass) {
                self.expect_newline_or_eof()?;
                self.skip_newlines();
                continue;
            }
            if matches!(
                (
                    self.peek_kind(),
                    self.peek_at_kind(1),
                    self.peek_at_kind(2),
                ),
                (
                    TokenKind::Ident(name),
                    Some(TokenKind::LParen),
                    Some(TokenKind::RParen),
                ) if name == "main"
            ) {
                self.advance();
                self.advance();
                self.advance();
                self.expect_newline_or_eof()?;
                self.skip_newlines();
                continue;
            }
            return Err(Diagnostic::error(
                "PAR010",
                "unsupported statement inside `if __name__ == \"__main__\":` guard",
                stmt_span,
            )
            .with_help("keep the guard body to `main()` or `pass`"));
        }
        self.expect(&TokenKind::Dedent, "dedent")?;
        Ok(())
    }

    fn parse_item(&mut self) -> Result<Item, Diagnostic> {
        let is_pub = self.eat(&TokenKind::Pub);
        match self.peek_kind() {
            TokenKind::Import | TokenKind::From => self.parse_import().map(Item::Import),
            TokenKind::Struct => self.parse_struct(is_pub).map(Item::Struct),
            TokenKind::Enum => self.parse_enum(is_pub).map(Item::Enum),
            TokenKind::Trait => self.parse_trait(is_pub).map(Item::Trait),
            TokenKind::Impl => self.parse_impl().map(Item::Impl),
            TokenKind::Def => self.parse_fn(is_pub).map(Item::Function),
            TokenKind::Const => self.parse_const(is_pub).map(Item::Const),
            TokenKind::Type => self.parse_type_alias(is_pub).map(Item::TypeAlias),
            _ => Err(Diagnostic::error(
                "PAR004",
                format!(
                    "expected top-level item (def, struct, enum, trait, impl, import, const, type), found {}",
                    describe_token(self.peek_kind())
                ),
                self.peek().span,
            )),
        }
    }

    fn parse_import(&mut self) -> Result<ImportItem, Diagnostic> {
        let start = self.peek().span;
        if self.eat(&TokenKind::From) {
            let mut relative_level = 0usize;
            while self.eat(&TokenKind::Dot) {
                relative_level += 1;
            }
            let module = if relative_level > 0 && self.check(&TokenKind::Import) {
                Vec::new()
            } else {
                self.parse_dotted_path()?
            };
            self.expect(&TokenKind::Import, "'import'")?;
            let mut names = Vec::new();
            loop {
                let (name, nspan) = self.expect_ident("imported symbol name")?;
                let alias = if self.eat(&TokenKind::As) {
                    Some(self.expect_ident("alias")?.0)
                } else {
                    None
                };
                names.push(ImportName {
                    name,
                    alias,
                    span: nspan,
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            let end = self.peek().span;
            self.expect_newline_or_eof()?;
            Ok(ImportItem {
                module,
                relative_level,
                names: Some(names),
                alias: None,
                span: start.merge(end),
            })
        } else {
            self.expect(&TokenKind::Import, "'import'")?;
            let module = self.parse_dotted_path()?;
            let alias = if self.eat(&TokenKind::As) {
                Some(self.expect_ident("module alias")?.0)
            } else {
                None
            };
            let end = self.peek().span;
            self.expect_newline_or_eof()?;
            Ok(ImportItem {
                module,
                relative_level: 0,
                names: None,
                alias,
                span: start.merge(end),
            })
        }
    }

    fn parse_dotted_path(&mut self) -> Result<Vec<String>, Diagnostic> {
        let (first, _) = self.expect_ident("module or type name")?;
        let mut parts = vec![first];
        while self.eat(&TokenKind::Dot) || self.eat(&TokenKind::DoubleColon) {
            let (seg, _) = self.expect_ident("path segment")?;
            parts.push(seg);
        }
        Ok(parts)
    }

    fn parse_type_params(&mut self) -> Result<Vec<String>, Diagnostic> {
        if !self.eat(&TokenKind::LBracket) {
            return Ok(Vec::new());
        }
        let mut params = Vec::new();
        if !self.check(&TokenKind::RBracket) {
            loop {
                let (name, _) = self.expect_ident("type parameter")?;
                params.push(name);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if self.check(&TokenKind::RBracket) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RBracket, "']'")?;
        Ok(params)
    }

    fn parse_class(&mut self, is_pub: bool) -> Result<Vec<Item>, Diagnostic> {
        let start = self.advance().span; // 'class'
        let (name, _) = self.expect_ident("class name")?;
        let type_params = self.parse_type_params()?;
        if self.check(&TokenKind::LParen) {
            return Err(Diagnostic::error(
                "PAR004",
                "class inheritance is not yet supported in static `pyroc` mode",
                self.peek().span,
            )
            .with_help("use composition with typed fields, or run with `pyro-interp` or `python3`"));
        }
        self.expect(&TokenKind::Colon, "':'")?;
        self.expect(&TokenKind::Newline, "newline")?;
        self.expect(&TokenKind::Indent, "indented class body")?;

        let mut fields: Vec<FieldDef> = Vec::new();
        let mut raw_methods: Vec<FnDef> = Vec::new();
        self.skip_newlines_and_semicolons();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            if self.eat(&TokenKind::Pass) {
                self.expect_newline_or_eof()?;
            } else if self.check(&TokenKind::Def) {
                raw_methods.push(self.parse_fn(false)?);
            } else if matches!(self.peek_kind(), TokenKind::Ident(_))
                && self.peek_next_kind() == Some(&TokenKind::Colon)
            {
                let (fname, fstart) = self.expect_ident("field name")?;
                self.expect(&TokenKind::Colon, "':'")?;
                let ty = self.parse_type()?;
                if self.check(&TokenKind::Eq) {
                    return Err(Diagnostic::error(
                        "PAR004",
                        "class-level default field values are not yet supported in static `pyroc` mode",
                        self.peek().span,
                    )
                    .with_help("initialize default values inside `def __init__(self, ...):`"));
                }
                let fend = ty.span();
                self.expect_newline_or_eof()?;
                fields.push(FieldDef {
                    is_pub: true,
                    name: fname,
                    ty,
                    span: fstart.merge(fend),
                });
            } else {
                return Err(Diagnostic::error(
                    "PAR004",
                    format!(
                        "unsupported item inside `class` body, found {}",
                        describe_token(self.peek_kind())
                    ),
                    self.peek().span,
                )
                .with_help(
                    "use typed fields and `def` methods inside `class`, or run with `pyro-interp` or `python3`",
                ));
            }
            self.skip_newlines_and_semicolons();
        }
        let end = self.expect(&TokenKind::Dedent, "dedent")?.span;
        let class_span = start.merge(end);

        let mut methods: Vec<FnDef> = Vec::new();
        let mut has_new = false;
        for mut m in raw_methods {
            if m.name == "__init__" {
                let lowered = lower_class_init(&mut fields, m)?;
                has_new = true;
                methods.push(lowered);
            } else {
                if m.name == "new" {
                    has_new = true;
                }
                if block_mutates_self(&m.body) {
                    for p in &mut m.params {
                        if p.name == "self" && matches!(p.self_kind, Some(SelfKind::Ref)) {
                            p.self_kind = Some(SelfKind::MutRef);
                        }
                    }
                }
                methods.push(m);
            }
        }

        // Dataclass-style convenience: if typed fields were declared with no `__init__`/`new`,
        // synthesize `pub fn new(...) -> Self` so `ClassName(args)` works naturally.
        if !has_new && !fields.is_empty() {
            let params = fields
                .iter()
                .map(|f| Param {
                    name: f.name.clone(),
                    ty: Some(f.ty.clone()),
                    self_kind: None,
                    span: f.span,
                })
                .collect();
            let lit_fields = fields
                .iter()
                .map(|f| (f.name.clone(), Expr::Ident(f.name.clone(), f.span)))
                .collect();
            methods.insert(
                0,
                FnDef {
                    is_pub: true,
                    name: "new".to_string(),
                    type_params: Vec::new(),
                    params,
                    ret_type: Some(TypeExpr::Named {
                        path: vec!["Self".to_string()],
                        args: Vec::new(),
                        span: class_span,
                    }),
                    body: vec![Stmt::Return {
                        value: Some(Expr::StructLit {
                            path: vec!["Self".to_string()],
                            fields: lit_fields,
                            span: class_span,
                        }),
                        span: class_span,
                    }],
                    span: class_span,
                },
            );
        }

        let struct_item = Item::Struct(StructDef {
            is_pub,
            name: name.clone(),
            type_params: type_params.clone(),
            fields,
            span: class_span,
        });

        let mut out = vec![struct_item];
        if !methods.is_empty() {
            let type_args = type_params
                .iter()
                .map(|tp| TypeExpr::Named {
                    path: vec![tp.clone()],
                    args: Vec::new(),
                    span: class_span,
                })
                .collect();
            out.push(Item::Impl(ImplDef {
                type_params,
                trait_name: None,
                target: TypeExpr::Named {
                    path: vec![name],
                    args: type_args,
                    span: class_span,
                },
                methods,
                span: class_span,
            }));
        }
        Ok(out)
    }

    fn parse_struct(&mut self, is_pub: bool) -> Result<StructDef, Diagnostic> {
        let start = self.expect(&TokenKind::Struct, "'struct'")?.span;
        let (name, _) = self.expect_ident("struct name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::Colon, "':'")?;
        self.expect(&TokenKind::Newline, "newline")?;
        self.expect(&TokenKind::Indent, "indented struct body")?;

        let mut fields = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            if self.eat(&TokenKind::Pass) {
                self.expect_newline_or_eof()?;
                continue;
            }
            if matches!(self.peek_kind(), TokenKind::Str(_)) {
                // Skip docstring literal inside struct body.
                self.advance();
                self.expect_newline_or_eof()?;
                continue;
            }
            let f_pub = self.eat(&TokenKind::Pub);
            let (fname, fstart) = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let ty = self.parse_type()?;
            let fend = ty.span();
            fields.push(FieldDef {
                is_pub: f_pub,
                name: fname,
                ty,
                span: fstart.merge(fend),
            });
            self.eat(&TokenKind::Comma);
            self.expect_newline_or_eof()?;
        }
        let end = self.expect(&TokenKind::Dedent, "dedent")?.span;
        Ok(StructDef {
            is_pub,
            name,
            type_params,
            fields,
            span: start.merge(end),
        })
    }

    fn parse_enum(&mut self, is_pub: bool) -> Result<EnumDef, Diagnostic> {
        let start = self.expect(&TokenKind::Enum, "'enum'")?.span;
        let (name, _) = self.expect_ident("enum name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::Colon, "':'")?;
        self.expect(&TokenKind::Newline, "newline")?;
        self.expect(&TokenKind::Indent, "indented enum body")?;

        let mut variants = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            if self.eat(&TokenKind::Pass) {
                self.expect_newline_or_eof()?;
                continue;
            }
            if matches!(self.peek_kind(), TokenKind::Str(_)) {
                self.advance();
                self.expect_newline_or_eof()?;
                continue;
            }
            let (vname, vstart) = self.expect_ident("enum variant name")?;
            let (kind, vend) = if self.eat(&TokenKind::LParen) {
                let mut elems = Vec::new();
                if !self.check(&TokenKind::RParen) {
                    loop {
                        elems.push(self.parse_type()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RParen) {
                            break;
                        }
                    }
                }
                let end = self.expect(&TokenKind::RParen, "')'")?.span;
                (VariantKind::Tuple(elems), end)
            } else if self.eat(&TokenKind::LBrace) {
                let mut fields = Vec::new();
                if !self.check(&TokenKind::RBrace) {
                    loop {
                        let (fname, fstart) = self.expect_ident("variant field name")?;
                        self.expect(&TokenKind::Colon, "':'")?;
                        let ty = self.parse_type()?;
                        let fend = ty.span();
                        fields.push(FieldDef {
                            is_pub: false,
                            name: fname,
                            ty,
                            span: fstart.merge(fend),
                        });
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RBrace) {
                            break;
                        }
                    }
                }
                let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
                (VariantKind::Struct(fields), end)
            } else {
                (VariantKind::Unit, vstart)
            };
            variants.push(VariantDef {
                name: vname,
                kind,
                span: vstart.merge(vend),
            });
            self.eat(&TokenKind::Comma);
            self.expect_newline_or_eof()?;
        }
        let end = self.expect(&TokenKind::Dedent, "dedent")?.span;
        Ok(EnumDef {
            is_pub,
            name,
            type_params,
            variants,
            span: start.merge(end),
        })
    }

    fn parse_trait(&mut self, is_pub: bool) -> Result<TraitDef, Diagnostic> {
        let start = self.expect(&TokenKind::Trait, "'trait'")?.span;
        let (name, _) = self.expect_ident("trait name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::Colon, "':'")?;
        self.expect(&TokenKind::Newline, "newline")?;
        self.expect(&TokenKind::Indent, "indented trait body")?;

        let mut methods = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            if self.eat(&TokenKind::Pass) {
                self.expect_newline_or_eof()?;
                continue;
            }
            if matches!(self.peek_kind(), TokenKind::Str(_)) {
                self.advance();
                self.expect_newline_or_eof()?;
                continue;
            }
            let mstart = self.expect(&TokenKind::Def, "'def'")?.span;
            let (mname, _) = self.expect_ident("trait method name")?;
            let mtype_params = self.parse_type_params()?;
            let params = self.parse_params()?;
            let ret_type = if self.eat(&TokenKind::Arrow) {
                Some(self.parse_type()?)
            } else {
                None
            };
            let (default_body, mend) = if self.eat(&TokenKind::Colon) {
                self.expect(&TokenKind::Newline, "newline")?;
                let body = self.parse_block()?;
                if body.len() == 1 && matches!(body[0], Stmt::Pass(_)) {
                    (None, body[0].span())
                } else {
                    let end = body.last().map(|s| s.span()).unwrap_or(mstart);
                    (Some(body), end)
                }
            } else {
                let end = self.peek().span;
                self.expect_newline_or_eof()?;
                (None, end)
            };
            methods.push(TraitMethod {
                name: mname,
                type_params: mtype_params,
                params,
                ret_type,
                default_body,
                span: mstart.merge(mend),
            });
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::Dedent, "dedent")?.span;
        Ok(TraitDef {
            is_pub,
            name,
            type_params,
            methods,
            span: start.merge(end),
        })
    }

    fn parse_impl(&mut self) -> Result<ImplDef, Diagnostic> {
        let start = self.expect(&TokenKind::Impl, "'impl'")?.span;
        let type_params = self.parse_type_params()?;
        let first_ty = self.parse_type()?;
        let (trait_name, target) = if self.eat(&TokenKind::For) {
            let target_ty = self.parse_type()?;
            (Some(first_ty), target_ty)
        } else {
            (None, first_ty)
        };
        self.expect(&TokenKind::Colon, "':'")?;
        self.expect(&TokenKind::Newline, "newline")?;
        self.expect(&TokenKind::Indent, "indented impl body")?;

        let mut methods = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            let m_pub = self.eat(&TokenKind::Pub);
            methods.push(self.parse_fn(m_pub)?);
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::Dedent, "dedent")?.span;
        Ok(ImplDef {
            type_params,
            trait_name,
            target,
            methods,
            span: start.merge(end),
        })
    }

    fn parse_fn(&mut self, is_pub: bool) -> Result<FnDef, Diagnostic> {
        let start = self.expect(&TokenKind::Def, "'def'")?.span;
        let (name, _) = self.expect_ident("function name")?;
        let type_params = self.parse_type_params()?;
        let params = self.parse_params()?;
        let ret_type = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Colon, "':'")?;
        self.expect(&TokenKind::Newline, "newline")?;
        let body = self.parse_block()?;
        let end = body.last().map(|s| s.span()).unwrap_or(start);
        Ok(FnDef {
            is_pub,
            name,
            type_params,
            params,
            ret_type,
            body,
            span: start.merge(end),
        })
    }

    fn parse_params(&mut self) -> Result<Vec<Param>, Diagnostic> {
        self.expect(&TokenKind::LParen, "'('")?;
        let mut params = Vec::new();
        if !self.check(&TokenKind::RParen) {
            loop {
                let pstart = self.peek().span;
                // Handle &self, &mut self, mut self, self
                if self.eat(&TokenKind::Amp) {
                    let is_mut = self.eat(&TokenKind::Mut);
                    let (pname, pend) = self.expect_ident("'self'")?;
                    if pname != "self" {
                        return Err(Diagnostic::error(
                            "PAR005",
                            "only 'self' may use shorthand reference syntax in parameter position",
                            pend,
                        ));
                    }
                    params.push(Param {
                        name: pname,
                        ty: None,
                        self_kind: Some(if is_mut {
                            SelfKind::MutRef
                        } else {
                            SelfKind::Ref
                        }),
                        span: pstart.merge(pend),
                    });
                } else if self.eat(&TokenKind::Mut) {
                    let (pname, pend) = self.expect_ident("parameter name")?;
                    if pname == "self" {
                        params.push(Param {
                            name: pname,
                            ty: None,
                            self_kind: Some(SelfKind::MutValue),
                            span: pstart.merge(pend),
                        });
                    } else {
                        let ty = if self.eat(&TokenKind::Colon) {
                            Some(self.parse_type()?)
                        } else {
                            None
                        };
                        let end = ty.as_ref().map(|t| t.span()).unwrap_or(pend);
                        params.push(Param {
                            name: pname,
                            ty,
                            self_kind: None,
                            span: pstart.merge(end),
                        });
                    }
                } else {
                    let (pname, pend) = self.expect_ident("parameter name")?;
                    if pname == "self" && !self.check(&TokenKind::Colon) {
                        params.push(Param {
                            name: pname,
                            ty: None,
                            self_kind: Some(SelfKind::Ref),
                            span: pstart.merge(pend),
                        });
                    } else {
                        let ty = if self.eat(&TokenKind::Colon) {
                            Some(self.parse_type()?)
                        } else {
                            None
                        };
                        let end = ty.as_ref().map(|t| t.span()).unwrap_or(pend);
                        params.push(Param {
                            name: pname,
                            ty,
                            self_kind: None,
                            span: pstart.merge(end),
                        });
                    }
                }

                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if self.check(&TokenKind::RParen) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen, "')'")?;
        Ok(params)
    }

    fn parse_const(&mut self, is_pub: bool) -> Result<ConstDef, Diagnostic> {
        let start = self.expect(&TokenKind::Const, "'const'")?.span;
        let (name, _) = self.expect_ident("constant name")?;
        self.expect(&TokenKind::Colon, "':'")?;
        let ty = self.parse_type()?;
        self.expect(&TokenKind::Eq, "'='")?;
        let value = self.parse_expr()?;
        let end = value.span();
        self.expect_newline_or_eof()?;
        Ok(ConstDef {
            is_pub,
            name,
            ty,
            value,
            span: start.merge(end),
        })
    }

    fn parse_type_alias(&mut self, is_pub: bool) -> Result<TypeAliasDef, Diagnostic> {
        let start = self.expect(&TokenKind::Type, "'type'")?.span;
        let (name, _) = self.expect_ident("type alias name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::Eq, "'='")?;
        let ty = self.parse_type()?;
        let end = ty.span();
        self.expect_newline_or_eof()?;
        Ok(TypeAliasDef {
            is_pub,
            name,
            type_params,
            ty,
            span: start.merge(end),
        })
    }

    fn parse_type(&mut self) -> Result<TypeExpr, Diagnostic> {
        let mut ty = self.parse_primary_type()?;
        // Postfix `?` forms Option<T>.
        while self.check(&TokenKind::Question) {
            let qspan = self.advance().span;
            let span = ty.span().merge(qspan);
            ty = TypeExpr::Option {
                inner: Box::new(ty),
                span,
            };
        }
        // Infix `or` forms Result<T, E>.
        if self.eat(&TokenKind::Or) {
            let err = self.parse_type()?;
            let span = ty.span().merge(err.span());
            ty = TypeExpr::Result {
                ok: Box::new(ty),
                err: Box::new(err),
                span,
            };
        }
        Ok(ty)
    }

    fn parse_primary_type(&mut self) -> Result<TypeExpr, Diagnostic> {
        if self.check(&TokenKind::None) {
            let span = self.advance().span;
            return Ok(TypeExpr::Unit(span));
        }
        if self.eat(&TokenKind::Amp) {
            let start = self.tokens[self.pos - 1].span;
            let is_mut = self.eat(&TokenKind::Mut);
            let inner = self.parse_primary_type()?;
            let span = start.merge(inner.span());
            return Ok(TypeExpr::Ref {
                is_mut,
                inner: Box::new(inner),
                span,
            });
        }
        if self.eat(&TokenKind::LBracket) {
            let start = self.tokens[self.pos - 1].span;
            let inner = self.parse_type()?;
            let end = self.expect(&TokenKind::RBracket, "']'")?.span;
            return Ok(TypeExpr::Slice {
                inner: Box::new(inner),
                span: start.merge(end),
            });
        }
        if self.eat(&TokenKind::LParen) {
            let start = self.tokens[self.pos - 1].span;
            if self.eat(&TokenKind::RParen) {
                return Ok(TypeExpr::Unit(start.merge(self.tokens[self.pos - 1].span)));
            }
            let first = self.parse_type()?;
            if self.eat(&TokenKind::Comma) {
                let mut elems = vec![first];
                if !self.check(&TokenKind::RParen) {
                    loop {
                        elems.push(self.parse_type()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RParen) {
                            break;
                        }
                    }
                }
                let end = self.expect(&TokenKind::RParen, "')'")?.span;
                return Ok(TypeExpr::Tuple {
                    elems,
                    span: start.merge(end),
                });
            }
            self.expect(&TokenKind::RParen, "')'")?;
            return Ok(first);
        }

        let start = self.peek().span;
        let path = self.parse_dotted_path()?;
        let mut args = Vec::new();
        let mut end = start;
        if self.eat(&TokenKind::LBracket) {
            if !self.check(&TokenKind::RBracket) {
                loop {
                    args.push(self.parse_type()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    if self.check(&TokenKind::RBracket) {
                        break;
                    }
                }
            }
            end = self.expect(&TokenKind::RBracket, "']'")?.span;
        }
        Ok(TypeExpr::Named {
            path,
            args,
            span: start.merge(end),
        })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        self.expect(&TokenKind::Indent, "indented block")?;
        let mut stmts = Vec::new();
        self.skip_newlines_and_semicolons();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            stmts.push(self.parse_stmt()?);
            self.skip_newlines_and_semicolons();
        }
        self.expect(&TokenKind::Dedent, "dedent")?;
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        match self.peek_kind() {
            TokenKind::Let => self.parse_let_stmt(),
            TokenKind::Return => self.parse_return_stmt(),
            TokenKind::If => self.parse_if_stmt(),
            TokenKind::For => self.parse_for_stmt(),
            TokenKind::While => self.parse_while_stmt(),
            TokenKind::Match => self.parse_match_stmt(),
            TokenKind::Break => {
                let span = self.advance().span;
                self.expect_newline_or_eof()?;
                Ok(Stmt::Break(span))
            }
            TokenKind::Continue => {
                let span = self.advance().span;
                self.expect_newline_or_eof()?;
                Ok(Stmt::Continue(span))
            }
            TokenKind::Pass => {
                let span = self.advance().span;
                self.expect_newline_or_eof()?;
                Ok(Stmt::Pass(span))
            }
            _ => self.parse_expr_or_assign_stmt(),
        }
    }

    fn parse_let_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::Let, "'let'")?.span;
        let explicit_mut = self.eat(&TokenKind::Mut);
        let (name, _) = self.expect_ident("variable name")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "'='")?;
        let value = self.parse_expr()?;
        let end = value.span();
        self.expect_newline_or_eof()?;
        Ok(Stmt::Let {
            name,
            ty,
            explicit_let: true,
            explicit_mut,
            value,
            span: start.merge(end),
        })
    }

    fn parse_return_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::Return, "'return'")?.span;
        let value = if matches!(
            self.peek_kind(),
            TokenKind::Newline | TokenKind::Semicolon | TokenKind::Dedent | TokenKind::Eof
        ) {
            None
        } else {
            Some(self.parse_expr()?)
        };
        let end = value.as_ref().map(|e| e.span()).unwrap_or(start);
        self.expect_newline_or_eof()?;
        Ok(Stmt::Return {
            value,
            span: start.merge(end),
        })
    }

    fn parse_if_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::If, "'if'")?.span;
        let cond = self.parse_expr()?;
        self.expect(&TokenKind::Colon, "':'")?;
        self.expect(&TokenKind::Newline, "newline")?;
        let body = self.parse_block()?;
        let mut branches = vec![(cond, body)];
        self.skip_newlines();

        while self.eat(&TokenKind::Elif) {
            let elif_cond = self.parse_expr()?;
            self.expect(&TokenKind::Colon, "':'")?;
            self.expect(&TokenKind::Newline, "newline")?;
            let elif_body = self.parse_block()?;
            branches.push((elif_cond, elif_body));
            self.skip_newlines();
        }

        let else_body = if self.eat(&TokenKind::Else) {
            self.expect(&TokenKind::Colon, "':'")?;
            self.expect(&TokenKind::Newline, "newline")?;
            Some(self.parse_block()?)
        } else {
            None
        };
        let end = self.peek().span;
        Ok(Stmt::If {
            branches,
            else_body,
            span: start.merge(end),
        })
    }

    fn parse_for_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::For, "'for'")?.span;
        let pattern = self.parse_pattern()?;
        self.expect(&TokenKind::In, "'in'")?;
        let iter = self.parse_expr()?;
        self.expect(&TokenKind::Colon, "':'")?;
        self.expect(&TokenKind::Newline, "newline")?;
        let body = self.parse_block()?;
        let end = body.last().map(|s| s.span()).unwrap_or(start);
        Ok(Stmt::For {
            pattern,
            iter,
            body,
            span: start.merge(end),
        })
    }

    fn parse_while_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::While, "'while'")?.span;
        let cond = self.parse_expr()?;
        self.expect(&TokenKind::Colon, "':'")?;
        self.expect(&TokenKind::Newline, "newline")?;
        let body = self.parse_block()?;
        let end = body.last().map(|s| s.span()).unwrap_or(start);
        Ok(Stmt::While {
            cond,
            body,
            span: start.merge(end),
        })
    }

    fn parse_match_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::Match, "'match'")?.span;
        let scrutinee = self.parse_expr()?;
        self.expect(&TokenKind::Colon, "':'")?;
        self.expect(&TokenKind::Newline, "newline")?;
        self.expect(&TokenKind::Indent, "indented match body")?;

        let mut arms = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            let astart = self.expect(&TokenKind::Case, "'case'")?.span;
            let pattern = self.parse_pattern()?;
            let guard = if self.eat(&TokenKind::If) {
                Some(self.parse_expr()?)
            } else {
                None
            };
            self.expect(&TokenKind::Colon, "':'")?;
            let body = if matches!(self.peek_kind(), TokenKind::Newline) {
                self.advance();
                self.parse_block()?
            } else {
                let stmt = self.parse_stmt()?;
                vec![stmt]
            };
            let aend = body.last().map(|s| s.span()).unwrap_or(astart);
            arms.push(MatchArm {
                pattern,
                guard,
                body,
                span: astart.merge(aend),
            });
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::Dedent, "dedent")?.span;
        Ok(Stmt::Match {
            scrutinee,
            arms,
            span: start.merge(end),
        })
    }

    fn parse_expr_or_assign_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        // Typed implicit binding: `name: Type = expr`
        if let TokenKind::Ident(_) = self.peek_kind()
            && self.peek_next_kind() == Some(&TokenKind::Colon)
        {
            let (name, start) = self.expect_ident("variable name")?;
            self.expect(&TokenKind::Colon, "':'")?;
            let ty = self.parse_type()?;
            self.expect(&TokenKind::Eq, "'='")?;
            let value = self.parse_expr()?;
            let end = value.span();
            self.expect_newline_or_eof()?;
            return Ok(Stmt::Let {
                name,
                ty: Some(ty),
                explicit_let: false,
                explicit_mut: false,
                value,
                span: start.merge(end),
            });
        }

        let expr = self.parse_expr()?;
        let op = match self.peek_kind() {
            TokenKind::Eq => Some(AssignOp::Assign),
            TokenKind::PlusEq => Some(AssignOp::AddAssign),
            TokenKind::MinusEq => Some(AssignOp::SubAssign),
            TokenKind::StarEq => Some(AssignOp::MulAssign),
            TokenKind::SlashEq => Some(AssignOp::DivAssign),
            TokenKind::PercentEq => Some(AssignOp::ModAssign),
            _ => None,
        };

        if let Some(assign_op) = op {
            self.advance();
            let value = self.parse_expr()?;
            let span = expr.span().merge(value.span());
            self.expect_newline_or_eof()?;
            Ok(Stmt::Assign {
                target: expr,
                op: assign_op,
                value,
                span,
            })
        } else {
            let span = expr.span();
            self.expect_newline_or_eof()?;
            Ok(Stmt::Expr { expr, span })
        }
    }

    fn parse_pattern(&mut self) -> Result<Pattern, Diagnostic> {
        let first = self.parse_single_pattern()?;
        if self.check(&TokenKind::Pipe) {
            let mut alts = vec![first];
            while self.eat(&TokenKind::Pipe) {
                alts.push(self.parse_single_pattern()?);
            }
            let span = alts
                .first()
                .map(|p| p.span())
                .unwrap_or_else(Span::dummy)
                .merge(alts.last().map(|p| p.span()).unwrap_or_else(Span::dummy));
            return Ok(Pattern::Or { alts, span });
        }
        Ok(first)
    }

    fn parse_single_pattern(&mut self) -> Result<Pattern, Diagnostic> {
        let tok = self.peek().clone();
        match &tok.kind {
            TokenKind::Ident(name) if name == "_" => {
                self.advance();
                Ok(Pattern::Wildcard(tok.span))
            }
            TokenKind::Int(v) => {
                let v = v.clone();
                self.advance();
                Ok(Pattern::Literal(Expr::Int(v, tok.span), tok.span))
            }
            TokenKind::Minus => {
                self.advance();
                let next = self.advance();
                match next.kind {
                    TokenKind::Int(v) => {
                        let span = tok.span.merge(next.span);
                        Ok(Pattern::Literal(Expr::Int(format!("-{v}"), span), span))
                    }
                    _ => Err(Diagnostic::error(
                        "PAR006",
                        "expected integer literal after '-' in pattern",
                        next.span,
                    )),
                }
            }
            TokenKind::Str(s) => {
                let s = s.clone();
                self.advance();
                Ok(Pattern::Literal(Expr::Str(s, tok.span), tok.span))
            }
            TokenKind::True => {
                self.advance();
                Ok(Pattern::Literal(Expr::Bool(true, tok.span), tok.span))
            }
            TokenKind::False => {
                self.advance();
                Ok(Pattern::Literal(Expr::Bool(false, tok.span), tok.span))
            }
            TokenKind::None => {
                self.advance();
                Ok(Pattern::Path {
                    path: vec!["None".to_string()],
                    span: tok.span,
                })
            }
            TokenKind::LParen => {
                self.advance();
                let mut elems = Vec::new();
                if !self.check(&TokenKind::RParen) {
                    loop {
                        elems.push(self.parse_pattern()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RParen) {
                            break;
                        }
                    }
                }
                let end = self.expect(&TokenKind::RParen, "')'")?.span;
                Ok(Pattern::Tuple {
                    elems,
                    span: tok.span.merge(end),
                })
            }
            TokenKind::Ident(_) => {
                let path = self.parse_dotted_path()?;
                if self.eat(&TokenKind::LParen) {
                    let mut fields = Vec::new();
                    if !self.check(&TokenKind::RParen) {
                        loop {
                            fields.push(self.parse_pattern()?);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                            if self.check(&TokenKind::RParen) {
                                break;
                            }
                        }
                    }
                    let end = self.expect(&TokenKind::RParen, "')'")?.span;
                    Ok(Pattern::TupleStruct {
                        path,
                        fields,
                        span: tok.span.merge(end),
                    })
                } else if self.eat(&TokenKind::LBrace) {
                    let mut fields = Vec::new();
                    let mut rest = false;
                    if !self.check(&TokenKind::RBrace) {
                        loop {
                            if self.eat(&TokenKind::DotDot) {
                                rest = true;
                                break;
                            }
                            let (fname, _) = self.expect_ident("pattern field name")?;
                            let sub = if self.eat(&TokenKind::Colon) {
                                Some(self.parse_pattern()?)
                            } else {
                                None
                            };
                            fields.push((fname, sub));
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                            if self.check(&TokenKind::RBrace) {
                                break;
                            }
                        }
                    }
                    let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
                    Ok(Pattern::Struct {
                        path,
                        fields,
                        rest,
                        span: tok.span.merge(end),
                    })
                } else if path.len() == 1 {
                    let name = path[0].clone();
                    if matches!(name.as_str(), "None" | "Some" | "Ok" | "Err")
                        || name
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_uppercase())
                    {
                        Ok(Pattern::Path {
                            path,
                            span: tok.span,
                        })
                    } else {
                        Ok(Pattern::Ident(name, tok.span))
                    }
                } else {
                    Ok(Pattern::Path {
                        path,
                        span: tok.span,
                    })
                }
            }
            _ => Err(Diagnostic::error(
                "PAR007",
                format!(
                    "expected pattern, found {}",
                    describe_token(self.peek_kind())
                ),
                tok.span,
            )),
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, Diagnostic> {
        if self.eat(&TokenKind::Lambda) {
            let start = self.tokens[self.pos - 1].span;
            let mut params = Vec::new();
            if !self.check(&TokenKind::Colon) {
                loop {
                    let (pname, _) = self.expect_ident("lambda parameter")?;
                    params.push(pname);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
            }
            self.expect(&TokenKind::Colon, "':'")?;
            let body = self.parse_expr()?;
            let span = start.merge(body.span());
            return Ok(Expr::Closure {
                params,
                body: Box::new(body),
                span,
            });
        }

        let expr = self.parse_or()?;
        // Python conditional expression: `a if cond else b`
        if self.eat(&TokenKind::If) {
            let cond = self.parse_or()?;
            self.expect(&TokenKind::Else, "'else'")?;
            let else_expr = self.parse_expr()?;
            let span = expr.span().merge(else_expr.span());
            return Ok(Expr::IfExpr {
                cond: Box::new(cond),
                then_expr: Box::new(expr),
                else_expr: Box::new(else_expr),
                span,
            });
        }
        Ok(expr)
    }

    fn parse_or(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_and()?;
        while self.eat(&TokenKind::Or) {
            let right = self.parse_and()?;
            let span = left.span().merge(right.span());
            left = Expr::Binary {
                left: Box::new(left),
                op: BinaryOp::Or,
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_not()?;
        while self.eat(&TokenKind::And) {
            let right = self.parse_not()?;
            let span = left.span().merge(right.span());
            left = Expr::Binary {
                left: Box::new(left),
                op: BinaryOp::And,
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_not(&mut self) -> Result<Expr, Diagnostic> {
        if self.eat(&TokenKind::Not) {
            let start = self.tokens[self.pos - 1].span;
            let expr = self.parse_not()?;
            let span = start.merge(expr.span());
            return Ok(Expr::Unary {
                op: UnaryOp::Not,
                expr: Box::new(expr),
                span,
            });
        }
        self.parse_range()
    }

    fn parse_range(&mut self) -> Result<Expr, Diagnostic> {
        let left = self.parse_cmp()?;
        if self.eat(&TokenKind::DotDotEq) {
            let right = self.parse_cmp()?;
            let span = left.span().merge(right.span());
            return Ok(Expr::Range {
                start: Some(Box::new(left)),
                end: Some(Box::new(right)),
                inclusive: true,
                span,
            });
        }
        if self.eat(&TokenKind::DotDot) {
            let right = self.parse_cmp()?;
            let span = left.span().merge(right.span());
            return Ok(Expr::Range {
                start: Some(Box::new(left)),
                end: Some(Box::new(right)),
                inclusive: false,
                span,
            });
        }
        Ok(left)
    }

    fn parse_cmp(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_bitor()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::EqEq => BinaryOp::Eq,
                TokenKind::BangEq => BinaryOp::NotEq,
                TokenKind::Lt => BinaryOp::Lt,
                TokenKind::LtEq => BinaryOp::LtEq,
                TokenKind::Gt => BinaryOp::Gt,
                TokenKind::GtEq => BinaryOp::GtEq,
                TokenKind::Is => {
                    self.advance();
                    let is_op = if self.eat(&TokenKind::Not) {
                        BinaryOp::IsNot
                    } else {
                        BinaryOp::Is
                    };
                    let right = self.parse_bitor()?;
                    let span = left.span().merge(right.span());
                    left = Expr::Binary {
                        left: Box::new(left),
                        op: is_op,
                        right: Box::new(right),
                        span,
                    };
                    continue;
                }
                _ => break,
            };
            self.advance();
            let right = self.parse_bitor()?;
            let span = left.span().merge(right.span());
            left = Expr::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_bitor(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_bitxor()?;
        while self.eat(&TokenKind::Pipe) {
            let right = self.parse_bitxor()?;
            let span = left.span().merge(right.span());
            left = Expr::Binary {
                left: Box::new(left),
                op: BinaryOp::BitOr,
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_bitxor(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_bitand()?;
        while self.eat(&TokenKind::Caret) {
            let right = self.parse_bitand()?;
            let span = left.span().merge(right.span());
            left = Expr::Binary {
                left: Box::new(left),
                op: BinaryOp::BitXor,
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_bitand(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_shift()?;
        while self.eat(&TokenKind::Amp) {
            let right = self.parse_shift()?;
            let span = left.span().merge(right.span());
            left = Expr::Binary {
                left: Box::new(left),
                op: BinaryOp::BitAnd,
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_shift(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_add()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Shl => BinaryOp::Shl,
                TokenKind::Shr => BinaryOp::Shr,
                _ => break,
            };
            self.advance();
            let right = self.parse_add()?;
            let span = left.span().merge(right.span());
            left = Expr::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_mul()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_mul()?;
            let span = left.span().merge(right.span());
            left = Expr::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                TokenKind::SlashSlash => BinaryOp::FloorDiv,
                TokenKind::Percent => BinaryOp::Mod,
                _ => break,
            };
            self.advance();
            let right = self.parse_unary()?;
            let span = left.span().merge(right.span());
            left = Expr::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, Diagnostic> {
        if self.eat(&TokenKind::Minus) {
            let start = self.tokens[self.pos - 1].span;
            let expr = self.parse_unary()?;
            let span = start.merge(expr.span());
            return Ok(Expr::Unary {
                op: UnaryOp::Neg,
                expr: Box::new(expr),
                span,
            });
        }
        if self.eat(&TokenKind::Bang) {
            let start = self.tokens[self.pos - 1].span;
            let expr = self.parse_unary()?;
            let span = start.merge(expr.span());
            return Ok(Expr::Unary {
                op: UnaryOp::Not,
                expr: Box::new(expr),
                span,
            });
        }
        if self.eat(&TokenKind::Tilde) {
            let start = self.tokens[self.pos - 1].span;
            let expr = self.parse_unary()?;
            let span = start.merge(expr.span());
            return Ok(Expr::Unary {
                op: UnaryOp::BitNot,
                expr: Box::new(expr),
                span,
            });
        }
        if self.eat(&TokenKind::Amp) {
            let start = self.tokens[self.pos - 1].span;
            let is_mut = self.eat(&TokenKind::Mut);
            let expr = self.parse_unary()?;
            let span = start.merge(expr.span());
            return Ok(Expr::Ref {
                is_mut,
                expr: Box::new(expr),
                span,
            });
        }
        self.parse_pow()
    }

    fn parse_pow(&mut self) -> Result<Expr, Diagnostic> {
        let base = self.parse_cast()?;
        if self.eat(&TokenKind::StarStar) {
            let exp = self.parse_unary()?;
            let span = base.span().merge(exp.span());
            return Ok(Expr::Binary {
                left: Box::new(base),
                op: BinaryOp::Pow,
                right: Box::new(exp),
                span,
            });
        }
        Ok(base)
    }

    fn parse_cast(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_postfix()?;
        while self.eat(&TokenKind::As) {
            let ty = self.parse_primary_type()?;
            let span = expr.span().merge(ty.span());
            expr = Expr::Cast {
                expr: Box::new(expr),
                ty,
                span,
            };
        }
        Ok(expr)
    }

    fn parse_postfix(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.eat(&TokenKind::Question) {
                let qspan = self.tokens[self.pos - 1].span;
                let span = expr.span().merge(qspan);
                expr = Expr::Try {
                    expr: Box::new(expr),
                    span,
                };
            } else if self.eat(&TokenKind::LParen) {
                let args = self.parse_call_args()?;
                let end = self.expect(&TokenKind::RParen, "')'")?.span;
                let span = expr.span().merge(end);
                expr = Expr::Call {
                    callee: Box::new(expr),
                    args,
                    span,
                };
            } else if self.eat(&TokenKind::LBracket) {
                let index = self.parse_expr()?;
                let end = self.expect(&TokenKind::RBracket, "']'")?.span;
                let span = expr.span().merge(end);
                expr = Expr::Index {
                    object: Box::new(expr),
                    index: Box::new(index),
                    span,
                };
            } else if self.eat(&TokenKind::Dot) {
                let (field, fspan) = self.expect_ident("field or method name")?;
                if self.eat(&TokenKind::LParen) {
                    let args = self.parse_call_args()?;
                    let end = self.expect(&TokenKind::RParen, "')'")?.span;
                    let span = expr.span().merge(end);
                    expr = Expr::MethodCall {
                        receiver: Box::new(expr),
                        method: field,
                        args,
                        span,
                    };
                } else {
                    let span = expr.span().merge(fspan);
                    expr = Expr::Field {
                        object: Box::new(expr),
                        field,
                        span,
                    };
                }
            } else if self.eat(&TokenKind::DoubleColon) {
                let (seg, sspan) = self.expect_ident("path segment")?;
                let span = expr.span().merge(sspan);
                let mut parts = match expr {
                    Expr::Ident(name, _) => vec![name],
                    Expr::Path(p, _) => p,
                    _ => {
                        return Err(Diagnostic::error(
                            "PAR008",
                            "invalid base expression for '::' path",
                            span,
                        ));
                    }
                };
                parts.push(seg);
                expr = Expr::Path(parts, span);
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_call_args(&mut self) -> Result<Vec<CallArg>, Diagnostic> {
        let mut args = Vec::new();
        if !self.check(&TokenKind::RParen) {
            loop {
                let astart = self.peek().span;
                let (name, value) = if matches!(self.peek_kind(), TokenKind::Ident(_))
                    && self.peek_next_kind() == Some(&TokenKind::Eq)
                {
                    let (arg_name, _) = self.expect_ident("argument name")?;
                    self.advance(); // '='
                    let val = self.parse_expr()?;
                    (Some(arg_name), val)
                } else {
                    (None, self.parse_expr()?)
                };
                let aend = value.span();
                args.push(CallArg {
                    name,
                    value,
                    span: astart.merge(aend),
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if self.check(&TokenKind::RParen) {
                    break;
                }
            }
        }
        Ok(args)
    }

    fn parse_primary(&mut self) -> Result<Expr, Diagnostic> {
        let tok = self.peek().clone();
        match &tok.kind {
            TokenKind::Int(v) => {
                let v = v.clone();
                self.advance();
                Ok(Expr::Int(v, tok.span))
            }
            TokenKind::Float(v) => {
                let v = v.clone();
                self.advance();
                Ok(Expr::Float(v, tok.span))
            }
            TokenKind::Str(s) => {
                let s = s.clone();
                self.advance();
                Ok(Expr::Str(s, tok.span))
            }
            TokenKind::FStr(raw) => {
                let raw = raw.clone();
                self.advance();
                let parts = parse_fstring(&raw, tok.span)?;
                Ok(Expr::FStr(parts, tok.span))
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr::Bool(true, tok.span))
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr::Bool(false, tok.span))
            }
            TokenKind::None => {
                self.advance();
                Ok(Expr::None(tok.span))
            }
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.advance();
                // Disambiguate struct literal `Point { x: 1, y: 2 }` when identifier starts uppercase.
                if name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    && self.check(&TokenKind::LBrace)
                    && self.looks_like_struct_literal()
                {
                    let (fields, end) = self.parse_struct_lit_fields()?;
                    return Ok(Expr::StructLit {
                        path: vec![name],
                        fields,
                        span: tok.span.merge(end),
                    });
                }
                Ok(Expr::Ident(name, tok.span))
            }
            TokenKind::LParen => {
                self.advance();
                if self.eat(&TokenKind::RParen) {
                    let end = self.tokens[self.pos - 1].span;
                    return Ok(Expr::Tuple {
                        elems: Vec::new(),
                        span: tok.span.merge(end),
                    });
                }
                let first = self.parse_expr()?;
                if self.eat(&TokenKind::Comma) {
                    let mut elems = vec![first];
                    if !self.check(&TokenKind::RParen) {
                        loop {
                            elems.push(self.parse_expr()?);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                            if self.check(&TokenKind::RParen) {
                                break;
                            }
                        }
                    }
                    let end = self.expect(&TokenKind::RParen, "')'")?.span;
                    Ok(Expr::Tuple {
                        elems,
                        span: tok.span.merge(end),
                    })
                } else {
                    self.expect(&TokenKind::RParen, "')'")?;
                    Ok(first)
                }
            }
            TokenKind::LBracket => {
                self.advance();
                let mut elems = Vec::new();
                if !self.check(&TokenKind::RBracket) {
                    loop {
                        elems.push(self.parse_expr()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RBracket) {
                            break;
                        }
                    }
                }
                let end = self.expect(&TokenKind::RBracket, "']'")?.span;
                Ok(Expr::List {
                    elems,
                    span: tok.span.merge(end),
                })
            }
            TokenKind::LBrace => {
                self.advance();
                let mut entries = Vec::new();
                if !self.check(&TokenKind::RBrace) {
                    loop {
                        let key = self.parse_expr()?;
                        self.expect(&TokenKind::Colon, "':'")?;
                        let value = self.parse_expr()?;
                        entries.push((key, value));
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RBrace) {
                            break;
                        }
                    }
                }
                let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
                Ok(Expr::Dict {
                    entries,
                    span: tok.span.merge(end),
                })
            }
            _ => Err(Diagnostic::error(
                "PAR009",
                format!(
                    "expected expression, found {}",
                    describe_token(self.peek_kind())
                ),
                tok.span,
            )),
        }
    }

    fn looks_like_struct_literal(&self) -> bool {
        if self.peek_kind() != &TokenKind::LBrace {
            return false;
        }
        match (self.peek_at_kind(1), self.peek_at_kind(2)) {
            (Some(TokenKind::RBrace), _) => true,
            (Some(TokenKind::Ident(_)), Some(TokenKind::Colon)) => true,
            _ => false,
        }
    }

    fn parse_struct_lit_fields(&mut self) -> Result<(Vec<(String, Expr)>, Span), Diagnostic> {
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut fields = Vec::new();
        if !self.check(&TokenKind::RBrace) {
            loop {
                let (fname, _) = self.expect_ident("struct field name")?;
                self.expect(&TokenKind::Colon, "':'")?;
                let value = self.parse_expr()?;
                fields.push((fname, value));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if self.check(&TokenKind::RBrace) {
                    break;
                }
            }
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok((fields, end))
    }
}

fn parse_fstring(raw: &str, span: Span) -> Result<Vec<FStrPart>, Diagnostic> {
    let mut parts = Vec::new();
    let mut literal = String::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '{' {
            if i + 1 < chars.len() && chars[i + 1] == '{' {
                literal.push('{');
                i += 2;
                continue;
            }
            if !literal.is_empty() {
                parts.push(FStrPart::Literal(std::mem::take(&mut literal)));
            }
            i += 1;
            let mut depth = 1usize;
            let mut expr_buf = String::new();
            while i < chars.len() && depth > 0 {
                let c = chars[i];
                if c == '{' {
                    depth += 1;
                } else if c == '}' {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
                expr_buf.push(c);
                i += 1;
            }
            if depth != 0 {
                return Err(Diagnostic::error(
                    "PAR010",
                    "unclosed '{' in f-string",
                    span,
                ));
            }
            let (expr_str, spec) = match split_format_spec(&expr_buf) {
                (e, Some(s)) => (e.trim().to_string(), Some(s.trim().to_string())),
                (e, None) => (e.trim().to_string(), None),
            };
            parts.push(FStrPart::Expr {
                expr: expr_str,
                format_spec: spec,
            });
        } else if ch == '}' {
            if i + 1 < chars.len() && chars[i + 1] == '}' {
                literal.push('}');
                i += 2;
            } else {
                return Err(Diagnostic::error(
                    "PAR010",
                    "single '}' is not allowed in f-string",
                    span,
                ));
            }
        } else {
            literal.push(ch);
            i += 1;
        }
    }
    if !literal.is_empty() {
        parts.push(FStrPart::Literal(literal));
    }
    Ok(parts)
}

/// Split top-level `expr:spec` without breaking on `::` paths or ternary/dict colons.
fn split_format_spec(input: &str) -> (&str, Option<&str>) {
    let bytes = input.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b':' if depth == 0 => {
                if bytes.get(i + 1) == Some(&b':') {
                    i += 2;
                    continue;
                }
                return (&input[..i], Some(&input[i + 1..]));
            }
            _ => {}
        }
        i += 1;
    }
    (input, None)
}

fn describe_token(kind: &TokenKind) -> String {
    match kind {
        TokenKind::Newline => "newline".to_string(),
        TokenKind::Semicolon => "';'".to_string(),
        TokenKind::Indent => "indentation".to_string(),
        TokenKind::Dedent => "dedent".to_string(),
        TokenKind::Eof => "end of file".to_string(),
        TokenKind::Ident(s) => format!("identifier '{s}'"),
        TokenKind::Int(s) => format!("integer '{s}'"),
        TokenKind::Float(s) => format!("float '{s}'"),
        TokenKind::Str(_) => "string literal".to_string(),
        TokenKind::FStr(_) => "f-string literal".to_string(),
        other => format!("'{other:?}'"),
    }
}

fn lower_class_init(fields: &mut Vec<FieldDef>, init: FnDef) -> Result<FnDef, Diagnostic> {
    let params: Vec<Param> = init
        .params
        .into_iter()
        .filter(|p| p.name != "self")
        .collect();
    let mut param_types: std::collections::HashMap<String, TypeExpr> =
        std::collections::HashMap::new();
    for p in &params {
        if let Some(ty) = &p.ty {
            param_types.insert(p.name.clone(), ty.clone());
        }
    }

    let mut body: Vec<Stmt> = Vec::new();
    let mut assigned_fields: Vec<String> = Vec::new();

    for stmt in init.body {
        match stmt {
            Stmt::Pass(_) => continue,
            Stmt::Assign {
                target: Expr::Field { object, field, .. },
                op: AssignOp::Assign,
                value,
                span,
            } if matches!(object.as_ref(), Expr::Ident(n, _) if n == "self") => {
                let field_ty = if let Some(existing) = fields.iter().find(|f| f.name == field) {
                    existing.ty.clone()
                } else if let Some(inferred) = infer_init_field_type(&value, &param_types, span) {
                    fields.push(FieldDef {
                        is_pub: true,
                        name: field.clone(),
                        ty: inferred.clone(),
                        span,
                    });
                    inferred
                } else {
                    return Err(Diagnostic::error(
                        "PAR004",
                        format!(
                            "cannot infer static type for field `self.{field}` in `__init__`"
                        ),
                        span,
                    )
                    .with_help(format!(
                        "declare `{field}: <Type>` at class level, or assign from a typed parameter or literal"
                    )));
                };

                let tmp_name = format!("__pyro_f_{field}");
                body.push(Stmt::Let {
                    name: tmp_name,
                    ty: Some(field_ty),
                    explicit_let: false,
                    explicit_mut: false,
                    value,
                    span,
                });
                if !assigned_fields.contains(&field) {
                    assigned_fields.push(field);
                }
            }
            other => body.push(other),
        }
    }

    for f in fields.iter() {
        if !assigned_fields.contains(&f.name) {
            return Err(Diagnostic::error(
                "PAR004",
                format!("field `{}` is not initialized in `__init__`", f.name),
                init.span,
            )
            .with_help(format!("assign `self.{} = ...` inside `__init__`", f.name)));
        }
    }

    let lit_fields: Vec<(String, Expr)> = fields
        .iter()
        .map(|f| {
            (
                f.name.clone(),
                Expr::Ident(format!("__pyro_f_{}", f.name), f.span),
            )
        })
        .collect();
    body.push(Stmt::Return {
        value: Some(Expr::StructLit {
            path: vec!["Self".to_string()],
            fields: lit_fields,
            span: init.span,
        }),
        span: init.span,
    });

    Ok(FnDef {
        is_pub: true,
        name: "new".to_string(),
        type_params: init.type_params,
        params,
        ret_type: Some(TypeExpr::Named {
            path: vec!["Self".to_string()],
            args: Vec::new(),
            span: init.span,
        }),
        body,
        span: init.span,
    })
}

fn infer_init_field_type(
    value: &Expr,
    param_types: &std::collections::HashMap<String, TypeExpr>,
    span: Span,
) -> Option<TypeExpr> {
    let named = |s: &str| TypeExpr::Named {
        path: vec![s.to_string()],
        args: Vec::new(),
        span,
    };
    match value {
        Expr::Ident(name, _) => param_types.get(name).cloned(),
        Expr::Int(_, _) => Some(named("int")),
        Expr::Float(_, _) => Some(named("float")),
        Expr::Bool(_, _) => Some(named("bool")),
        Expr::Str(_, _) => Some(named("str")),
        Expr::Unary {
            op: UnaryOp::Neg,
            expr,
            ..
        } => match expr.as_ref() {
            Expr::Int(_, _) => Some(named("int")),
            Expr::Float(_, _) => Some(named("float")),
            _ => None,
        },
        _ => None,
    }
}

fn block_mutates_self(stmts: &[Stmt]) -> bool {
    stmts.iter().any(stmt_mutates_self)
}

fn stmt_mutates_self(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Assign { target, .. } => expr_roots_at_self(target),
        Stmt::If {
            branches,
            else_body,
            ..
        } => {
            branches.iter().any(|(_, b)| block_mutates_self(b))
                || else_body.as_deref().is_some_and(block_mutates_self)
        }
        Stmt::For { body, .. } | Stmt::While { body, .. } => block_mutates_self(body),
        Stmt::Match { arms, .. } => arms.iter().any(|a| block_mutates_self(&a.body)),
        _ => false,
    }
}

fn expr_roots_at_self(expr: &Expr) -> bool {
    match expr {
        Expr::Ident(name, _) => name == "self",
        Expr::Field { object, .. } | Expr::Index { object, .. } => expr_roots_at_self(object),
        _ => false,
    }
}
