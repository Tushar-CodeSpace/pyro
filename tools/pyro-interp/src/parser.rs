use crate::ast::{
    BinOp, BoolOp, CallArg, CallArgKind, CmpOp, CompClause, ExceptHandler, Expr, ExprKind,
    FStringExprPart, ImportItem, Param, Stmt, StmtKind, UnaryOp, WithItem,
};
use crate::error::{PyroError, PyroResult, Span};
use crate::lexer::Lexer;
use crate::token::{FStringPart, Token, TokenKind};

/// Recursive-descent statement parser paired with a precedence-climbing
/// expression parser matching Python 3 operator precedence and associativity.
pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    pub fn parse_source(src: &str) -> PyroResult<Vec<Stmt>> {
        let tokens = Lexer::new(src).tokenize()?;
        Parser::new(tokens).parse_module()
    }

    pub fn parse_expr_source(src: &str, base_span: Span) -> PyroResult<Expr> {
        let tokens = Lexer::new(src).tokenize().map_err(|mut e| {
            e.span = Span::new(base_span.line + e.span.line.saturating_sub(1), base_span.col);
            e
        })?;
        let mut p = Parser::new(tokens);
        p.skip_newlines();
        let expr = p.parse_expr().map_err(|mut e| {
            e.span = Span::new(base_span.line + e.span.line.saturating_sub(1), base_span.col);
            e
        })?;
        p.skip_newlines();
        if !p.is_at_end() {
            return Err(PyroError::syntax(
                "unexpected tokens in expression",
                base_span,
            ));
        }
        Ok(expr)
    }

    pub fn parse_module(&mut self) -> PyroResult<Vec<Stmt>> {
        let mut stmts = Vec::new();
        self.skip_newlines();
        while !self.is_at_end() {
            stmts.push(self.parse_stmt()?);
            self.skip_newlines();
        }
        Ok(stmts)
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn is_at_end(&self) -> bool {
        self.peek().kind == TokenKind::Eof
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos < self.tokens.len().saturating_sub(1) {
            self.pos += 1;
        }
        tok
    }

    fn check(&self, kind: &TokenKind) -> bool {
        &self.peek().kind == kind
    }

    fn match_tok(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, msg: &str) -> PyroResult<Token> {
        if self.check(kind) {
            Ok(self.advance())
        } else {
            Err(PyroError::syntax(msg, self.peek().span))
        }
    }

    fn expect_ident(&mut self, msg: &str) -> PyroResult<(String, Span)> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Ident(name) => {
                self.advance();
                Ok((name, tok.span))
            }
            _ => Err(PyroError::syntax(msg, tok.span)),
        }
    }

    fn skip_newlines(&mut self) {
        while self.check(&TokenKind::Newline) {
            self.advance();
        }
    }

    fn consume_stmt_end(&mut self) -> PyroResult<()> {
        if self.match_tok(&TokenKind::Semicolon) {
            return Ok(());
        }
        if self.match_tok(&TokenKind::Newline) || self.is_at_end() || self.check(&TokenKind::Dedent)
        {
            return Ok(());
        }
        Err(PyroError::syntax(
            "expected newline or ';' after statement",
            self.peek().span,
        ))
    }

    fn parse_block(&mut self) -> PyroResult<Vec<Stmt>> {
        self.expect(&TokenKind::Colon, "expected ':' before block")?;
        // Single-line suite: `if x: return 1`
        if !self.check(&TokenKind::Newline) && !self.is_at_end() {
            let stmt = self.parse_simple_stmt()?;
            return Ok(vec![stmt]);
        }
        self.expect(&TokenKind::Newline, "expected newline after ':'")?;
        self.skip_newlines();
        if !self.match_tok(&TokenKind::Indent) {
            return Err(PyroError::indentation(
                "expected an indented block",
                self.peek().span,
            ));
        }
        let mut body = Vec::new();
        self.skip_newlines();
        while !self.check(&TokenKind::Dedent) && !self.is_at_end() {
            body.push(self.parse_stmt()?);
            self.skip_newlines();
        }
        if !self.match_tok(&TokenKind::Dedent) {
            return Err(PyroError::indentation(
                "expected dedent at end of block",
                self.peek().span,
            ));
        }
        Ok(body)
    }

    fn parse_stmt(&mut self) -> PyroResult<Stmt> {
        match self.peek().kind {
            TokenKind::At => self.parse_decorated_stmt(),
            TokenKind::If => self.parse_if_stmt(),
            TokenKind::While => self.parse_while_stmt(),
            TokenKind::For => self.parse_for_stmt(),
            TokenKind::Def => self.parse_def_stmt(Vec::new()),
            TokenKind::Class => self.parse_class_stmt(Vec::new()),
            TokenKind::Try => self.parse_try_stmt(),
            TokenKind::With => self.parse_with_stmt(),
            _ => self.parse_simple_stmt(),
        }
    }

    fn parse_decorated_stmt(&mut self) -> PyroResult<Stmt> {
        let mut decorators = Vec::new();
        while self.match_tok(&TokenKind::At) {
            let dec = self.parse_expr()?;
            self.expect(&TokenKind::Newline, "expected newline after decorator")?;
            self.skip_newlines();
            decorators.push(dec);
        }
        match self.peek().kind {
            TokenKind::Def => self.parse_def_stmt(decorators),
            TokenKind::Class => self.parse_class_stmt(decorators),
            _ => Err(PyroError::syntax(
                "expected 'def' or 'class' after decorator",
                self.peek().span,
            )),
        }
    }

    fn parse_simple_stmt(&mut self) -> PyroResult<Stmt> {
        let sp = self.peek().span;
        let stmt = match self.peek().kind {
            TokenKind::Pass => {
                self.advance();
                Stmt::new(StmtKind::Pass, sp)
            }
            TokenKind::Break => {
                self.advance();
                Stmt::new(StmtKind::Break, sp)
            }
            TokenKind::Continue => {
                self.advance();
                Stmt::new(StmtKind::Continue, sp)
            }
            TokenKind::Global => {
                self.advance();
                let mut names = Vec::new();
                loop {
                    let (n, _) = self.expect_ident("expected identifier after 'global'")?;
                    names.push(n);
                    if !self.match_tok(&TokenKind::Comma) {
                        break;
                    }
                }
                Stmt::new(StmtKind::Global(names), sp)
            }
            TokenKind::Nonlocal => {
                self.advance();
                let mut names = Vec::new();
                loop {
                    let (n, _) = self.expect_ident("expected identifier after 'nonlocal'")?;
                    names.push(n);
                    if !self.match_tok(&TokenKind::Comma) {
                        break;
                    }
                }
                Stmt::new(StmtKind::Nonlocal(names), sp)
            }
            TokenKind::Import => {
                self.advance();
                let mut items = Vec::new();
                loop {
                    let name = self.parse_dotted_name("expected module name after 'import'")?;
                    let alias = if self.match_tok(&TokenKind::As) {
                        Some(self.expect_ident("expected alias after 'as'")?.0)
                    } else {
                        None
                    };
                    items.push(ImportItem { name, alias });
                    if !self.match_tok(&TokenKind::Comma) {
                        break;
                    }
                }
                Stmt::new(StmtKind::Import(items), sp)
            }
            TokenKind::From => {
                self.advance();
                let module = self.parse_dotted_name("expected module name after 'from'")?;
                self.expect(&TokenKind::Import, "expected 'import' in from-import statement")?;
                let paren = self.match_tok(&TokenKind::LParen);
                let mut items = Vec::new();
                loop {
                    if paren && self.check(&TokenKind::RParen) {
                        break;
                    }
                    let (name, _) = self.expect_ident("expected name in from-import statement")?;
                    let alias = if self.match_tok(&TokenKind::As) {
                        Some(self.expect_ident("expected alias after 'as'")?.0)
                    } else {
                        None
                    };
                    items.push(ImportItem { name, alias });
                    if !self.match_tok(&TokenKind::Comma) {
                        break;
                    }
                }
                if paren {
                    self.expect(&TokenKind::RParen, "expected ')' after import list")?;
                }
                Stmt::new(StmtKind::FromImport { module, items }, sp)
            }
            TokenKind::Return => {
                self.advance();
                let val = if self.check(&TokenKind::Newline)
                    || self.check(&TokenKind::Semicolon)
                    || self.is_at_end()
                {
                    None
                } else {
                    Some(self.parse_expr_or_tuple()?)
                };
                Stmt::new(StmtKind::Return(val), sp)
            }
            TokenKind::Raise => {
                self.advance();
                let exc = if self.check(&TokenKind::Newline)
                    || self.check(&TokenKind::Semicolon)
                    || self.is_at_end()
                {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                Stmt::new(StmtKind::Raise { exc }, sp)
            }
            _ => {
                let lhs = self.parse_expr_or_tuple()?;
                if let Some(op) = self.peek_aug_assign_op() {
                    self.advance();
                    self.validate_assign_target(&lhs, false)?;
                    let value = self.parse_expr_or_tuple()?;
                    Stmt::new(
                        StmtKind::AugAssign {
                            target: lhs,
                            op,
                            value,
                        },
                        sp,
                    )
                } else if self.match_tok(&TokenKind::Equal) {
                    let mut targets = vec![lhs];
                    let mut value = self.parse_expr_or_tuple()?;
                    while self.match_tok(&TokenKind::Equal) {
                        targets.push(value);
                        value = self.parse_expr_or_tuple()?;
                    }
                    for t in &targets {
                        self.validate_assign_target(t, true)?;
                    }
                    Stmt::new(StmtKind::Assign { targets, value }, sp)
                } else {
                    Stmt::new(StmtKind::Expr(lhs), sp)
                }
            }
        };
        self.consume_stmt_end()?;
        Ok(stmt)
    }

    fn peek_aug_assign_op(&self) -> Option<BinOp> {
        match self.peek().kind {
            TokenKind::PlusEqual => Some(BinOp::Add),
            TokenKind::MinusEqual => Some(BinOp::Sub),
            TokenKind::StarEqual => Some(BinOp::Mul),
            TokenKind::SlashEqual => Some(BinOp::Div),
            TokenKind::DoubleSlashEqual => Some(BinOp::FloorDiv),
            TokenKind::PercentEqual => Some(BinOp::Mod),
            TokenKind::DoubleStarEqual => Some(BinOp::Pow),
            _ => None,
        }
    }

    fn validate_assign_target(&self, expr: &Expr, allow_unpack: bool) -> PyroResult<()> {
        match &expr.kind {
            ExprKind::Ident(_) | ExprKind::Index { .. } | ExprKind::Attr { .. } => Ok(()),
            ExprKind::Tuple(items) | ExprKind::List(items) if allow_unpack => {
                for item in items {
                    self.validate_assign_target(item, true)?;
                }
                Ok(())
            }
            _ => Err(PyroError::syntax(
                "cannot assign to expression",
                expr.span,
            )),
        }
    }

    fn parse_if_stmt(&mut self) -> PyroResult<Stmt> {
        let sp = self.expect(&TokenKind::If, "expected 'if'")?.span;
        let test = self.parse_expr()?;
        let body = self.parse_block()?;
        let mut branches = vec![(test, body)];
        self.skip_newlines();

        while self.match_tok(&TokenKind::Elif) {
            let elif_test = self.parse_expr()?;
            let elif_body = self.parse_block()?;
            branches.push((elif_test, elif_body));
            self.skip_newlines();
        }

        let orelse = if self.match_tok(&TokenKind::Else) {
            self.parse_block()?
        } else {
            Vec::new()
        };

        Ok(Stmt::new(StmtKind::If { branches, orelse }, sp))
    }

    fn parse_while_stmt(&mut self) -> PyroResult<Stmt> {
        let sp = self.expect(&TokenKind::While, "expected 'while'")?.span;
        let test = self.parse_expr()?;
        let body = self.parse_block()?;
        self.skip_newlines();
        let orelse = if self.match_tok(&TokenKind::Else) {
            self.parse_block()?
        } else {
            Vec::new()
        };
        Ok(Stmt::new(StmtKind::While { test, body, orelse }, sp))
    }

    fn parse_for_stmt(&mut self) -> PyroResult<Stmt> {
        let sp = self.expect(&TokenKind::For, "expected 'for'")?.span;
        let target = self.parse_for_target()?;
        self.validate_assign_target(&target, true)?;
        self.expect(&TokenKind::In, "expected 'in' in for loop")?;
        let iter = self.parse_expr_or_tuple()?;
        let body = self.parse_block()?;
        self.skip_newlines();
        let orelse = if self.match_tok(&TokenKind::Else) {
            self.parse_block()?
        } else {
            Vec::new()
        };
        Ok(Stmt::new(
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
            },
            sp,
        ))
    }

    /// Parses the target expression(s) before `in` in a `for` loop,
    /// stopping before the `in` keyword so `for a, b in pairs:` works cleanly.
    fn parse_for_target(&mut self) -> PyroResult<Expr> {
        let sp = self.peek().span;
        let first = self.parse_primary_target()?;
        if !self.check(&TokenKind::Comma) {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.match_tok(&TokenKind::Comma) {
            if self.check(&TokenKind::In) {
                break;
            }
            items.push(self.parse_primary_target()?);
        }
        Ok(Expr::new(ExprKind::Tuple(items), sp))
    }

    fn parse_primary_target(&mut self) -> PyroResult<Expr> {
        let sp = self.peek().span;
        let mut expr = match self.peek().kind.clone() {
            TokenKind::Ident(name) => {
                self.advance();
                Expr::new(ExprKind::Ident(name), sp)
            }
            TokenKind::LParen => {
                self.advance();
                if self.match_tok(&TokenKind::RParen) {
                    Expr::new(ExprKind::Tuple(Vec::new()), sp)
                } else {
                    let inner = self.parse_expr_or_tuple()?;
                    self.expect(&TokenKind::RParen, "expected ')' in target")?;
                    inner
                }
            }
            TokenKind::LBracket => {
                self.advance();
                let mut items = Vec::new();
                while !self.check(&TokenKind::RBracket) && !self.is_at_end() {
                    items.push(self.parse_primary_target()?);
                    if !self.match_tok(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBracket, "expected ']' in target")?;
                Expr::new(ExprKind::List(items), sp)
            }
            _ => {
                return Err(PyroError::syntax(
                    "invalid target in for loop",
                    self.peek().span,
                ));
            }
        };
        loop {
            if self.match_tok(&TokenKind::Dot) {
                let (attr, _) = self.expect_ident("expected attribute name after '.'")?;
                expr = Expr::new(
                    ExprKind::Attr {
                        object: Box::new(expr),
                        attr,
                    },
                    sp,
                );
            } else if self.match_tok(&TokenKind::LBracket) {
                let idx = self.parse_expr()?;
                self.expect(&TokenKind::RBracket, "expected ']'")?;
                expr = Expr::new(
                    ExprKind::Index {
                        object: Box::new(expr),
                        index: Box::new(idx),
                    },
                    sp,
                );
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_params(
        &mut self,
        stop: &TokenKind,
    ) -> PyroResult<(Vec<Param>, Vec<Param>, Option<String>, Option<String>)> {
        let mut params = Vec::new();
        let mut kwonly_params = Vec::new();
        let mut vararg = None;
        let mut kwarg = None;
        let mut seen_default = false;
        let mut seen_star = false;
        let mut star_span = self.peek().span;
        while !self.check(stop) && !self.is_at_end() {
            if self.match_tok(&TokenKind::DoubleStar) {
                let (name, sp) = self.expect_ident("expected parameter name after '**'")?;
                if kwarg.is_some() {
                    return Err(PyroError::syntax("duplicate **kwargs parameter", sp));
                }
                kwarg = Some(name);
                if !self.match_tok(&TokenKind::Comma) {
                    break;
                }
                if !self.check(stop) {
                    return Err(PyroError::syntax(
                        "arguments cannot follow **kwargs parameter",
                        self.peek().span,
                    ));
                }
                break;
            }
            if self.match_tok(&TokenKind::Star) {
                let sp = self.peek().span;
                if seen_star {
                    return Err(PyroError::syntax("* argument may appear only once", sp));
                }
                seen_star = true;
                star_span = sp;
                if matches!(self.peek().kind, TokenKind::Ident(_)) {
                    let (name, _) = self.expect_ident("expected parameter name after '*'")?;
                    vararg = Some(name);
                }
                if !self.match_tok(&TokenKind::Comma) {
                    break;
                }
                continue;
            }
            let (name, sp) = self.expect_ident("expected parameter name")?;
            let default = if self.match_tok(&TokenKind::Equal) {
                if !seen_star {
                    seen_default = true;
                }
                Some(self.parse_expr()?)
            } else {
                if !seen_star && seen_default {
                    return Err(PyroError::syntax(
                        "non-default argument follows default argument",
                        sp,
                    ));
                }
                None
            };
            let param = Param {
                name,
                default,
                span: sp,
            };
            if seen_star {
                kwonly_params.push(param);
            } else {
                params.push(param);
            }
            if !self.match_tok(&TokenKind::Comma) {
                break;
            }
        }
        if seen_star && vararg.is_none() && kwonly_params.is_empty() {
            return Err(PyroError::syntax(
                "named arguments must follow bare *",
                star_span,
            ));
        }
        Ok((params, kwonly_params, vararg, kwarg))
    }

    fn parse_def_stmt(&mut self, decorators: Vec<Expr>) -> PyroResult<Stmt> {
        let sp = self.expect(&TokenKind::Def, "expected 'def'")?.span;
        let (name, _) = self.expect_ident("expected function name")?;
        self.expect(&TokenKind::LParen, "expected '(' after function name")?;
        let (params, kwonly_params, vararg, kwarg) = self.parse_params(&TokenKind::RParen)?;
        self.expect(&TokenKind::RParen, "expected ')' after parameter list")?;
        let body = self.parse_block()?;
        Ok(Stmt::new(
            StmtKind::FuncDef {
                name,
                params,
                kwonly_params,
                vararg,
                kwarg,
                body,
                decorators,
            },
            sp,
        ))
    }

    fn parse_with_stmt(&mut self) -> PyroResult<Stmt> {
        let sp = self.expect(&TokenKind::With, "expected 'with'")?.span;
        let mut items = Vec::new();
        loop {
            let context_expr = self.parse_expr()?;
            let optional_vars = if self.match_tok(&TokenKind::As) {
                let target = self.parse_primary_target()?;
                self.validate_assign_target(&target, true)?;
                Some(target)
            } else {
                None
            };
            items.push(WithItem {
                context_expr,
                optional_vars,
            });
            if !self.match_tok(&TokenKind::Comma) {
                break;
            }
        }
        let body = self.parse_block()?;
        Ok(Stmt::new(StmtKind::With { items, body }, sp))
    }

    fn parse_class_stmt(&mut self, decorators: Vec<Expr>) -> PyroResult<Stmt> {
        let sp = self.expect(&TokenKind::Class, "expected 'class'")?.span;
        let (name, _) = self.expect_ident("expected class name")?;
        let base = if self.match_tok(&TokenKind::LParen) {
            if self.match_tok(&TokenKind::RParen) {
                None
            } else {
                let b = self.parse_expr()?;
                self.match_tok(&TokenKind::Comma);
                self.expect(&TokenKind::RParen, "expected ')' after base class")?;
                Some(b)
            }
        } else {
            None
        };
        let body = self.parse_block()?;
        Ok(Stmt::new(
            StmtKind::ClassDef {
                name,
                base,
                body,
                decorators,
            },
            sp,
        ))
    }

    fn parse_try_stmt(&mut self) -> PyroResult<Stmt> {
        let sp = self.expect(&TokenKind::Try, "expected 'try'")?.span;
        let body = self.parse_block()?;
        self.skip_newlines();
        let mut handlers = Vec::new();
        while self.check(&TokenKind::Except) {
            let h_sp = self.advance().span;
            let (exc_type, name) = if self.check(&TokenKind::Colon) {
                (None, None)
            } else {
                let (et, _) = self.expect_ident("expected exception type name")?;
                let alias = if self.match_tok(&TokenKind::As) {
                    Some(self.expect_ident("expected alias name after 'as'")?.0)
                } else {
                    None
                };
                (Some(et), alias)
            };
            let h_body = self.parse_block()?;
            handlers.push(ExceptHandler {
                exc_type,
                name,
                body: h_body,
                span: h_sp,
            });
            self.skip_newlines();
        }
        let finally = if self.match_tok(&TokenKind::Finally) {
            self.parse_block()?
        } else {
            Vec::new()
        };
        if handlers.is_empty() && finally.is_empty() {
            return Err(PyroError::syntax(
                "expected 'except' or 'finally' block after 'try'",
                sp,
            ));
        }
        Ok(Stmt::new(
            StmtKind::Try {
                body,
                handlers,
                finally,
            },
            sp,
        ))
    }

    /// Parses either a single expression or a comma-separated tuple without parens.
    fn parse_expr_or_tuple(&mut self) -> PyroResult<Expr> {
        let sp = self.peek().span;
        let first = self.parse_expr()?;
        if !self.check(&TokenKind::Comma) {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.match_tok(&TokenKind::Comma) {
            if matches!(
                self.peek().kind,
                TokenKind::Newline
                    | TokenKind::Semicolon
                    | TokenKind::Equal
                    | TokenKind::RParen
                    | TokenKind::RBracket
                    | TokenKind::Colon
                    | TokenKind::Eof
            ) {
                break;
            }
            items.push(self.parse_expr()?);
        }
        Ok(Expr::new(ExprKind::Tuple(items), sp))
    }

    pub fn parse_expr(&mut self) -> PyroResult<Expr> {
        if self.check(&TokenKind::Lambda) {
            return self.parse_lambda();
        }
        let body = self.parse_or()?;
        if self.match_tok(&TokenKind::If) {
            let sp = body.span;
            let test = self.parse_or()?;
            self.expect(&TokenKind::Else, "expected 'else' in conditional expression")?;
            let orelse = self.parse_expr()?;
            return Ok(Expr::new(
                ExprKind::IfExpr {
                    test: Box::new(test),
                    body: Box::new(body),
                    orelse: Box::new(orelse),
                },
                sp,
            ));
        }
        Ok(body)
    }

    fn parse_lambda(&mut self) -> PyroResult<Expr> {
        let sp = self.expect(&TokenKind::Lambda, "expected 'lambda'")?.span;
        let (params, kwonly_params, vararg, kwarg) = self.parse_params(&TokenKind::Colon)?;
        self.expect(&TokenKind::Colon, "expected ':' in lambda")?;
        let body = self.parse_expr()?;
        Ok(Expr::new(
            ExprKind::Lambda {
                params,
                kwonly_params,
                vararg,
                kwarg,
                body: Box::new(body),
            },
            sp,
        ))
    }

    fn parse_or(&mut self) -> PyroResult<Expr> {
        let sp = self.peek().span;
        let first = self.parse_and()?;
        if !self.check(&TokenKind::Or) {
            return Ok(first);
        }
        let mut values = vec![first];
        while self.match_tok(&TokenKind::Or) {
            values.push(self.parse_and()?);
        }
        Ok(Expr::new(
            ExprKind::BoolOp {
                op: BoolOp::Or,
                values,
            },
            sp,
        ))
    }

    fn parse_and(&mut self) -> PyroResult<Expr> {
        let sp = self.peek().span;
        let first = self.parse_not()?;
        if !self.check(&TokenKind::And) {
            return Ok(first);
        }
        let mut values = vec![first];
        while self.match_tok(&TokenKind::And) {
            values.push(self.parse_not()?);
        }
        Ok(Expr::new(
            ExprKind::BoolOp {
                op: BoolOp::And,
                values,
            },
            sp,
        ))
    }

    fn parse_not(&mut self) -> PyroResult<Expr> {
        if self.check(&TokenKind::Not) {
            let sp = self.advance().span;
            let operand = self.parse_not()?;
            return Ok(Expr::new(
                ExprKind::Unary {
                    op: UnaryOp::Not,
                    operand: Box::new(operand),
                },
                sp,
            ));
        }
        self.parse_compare()
    }

    fn parse_compare(&mut self) -> PyroResult<Expr> {
        let sp = self.peek().span;
        let left = self.parse_bitor()?;
        let mut ops = Vec::new();
        let mut comparators = Vec::new();

        while let Some(op) = self.match_cmp_op() {
            ops.push(op);
            comparators.push(self.parse_bitor()?);
        }

        if ops.is_empty() {
            Ok(left)
        } else {
            Ok(Expr::new(
                ExprKind::Compare {
                    left: Box::new(left),
                    ops,
                    comparators,
                },
                sp,
            ))
        }
    }

    fn parse_bitor(&mut self) -> PyroResult<Expr> {
        let mut left = self.parse_bitxor()?;
        while self.check(&TokenKind::Pipe) {
            let sp = self.advance().span;
            let right = self.parse_bitxor()?;
            left = Expr::new(
                ExprKind::Binary {
                    op: BinOp::BitOr,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_bitxor(&mut self) -> PyroResult<Expr> {
        let mut left = self.parse_bitand()?;
        while self.check(&TokenKind::Caret) {
            let sp = self.advance().span;
            let right = self.parse_bitand()?;
            left = Expr::new(
                ExprKind::Binary {
                    op: BinOp::BitXor,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_bitand(&mut self) -> PyroResult<Expr> {
        let mut left = self.parse_additive()?;
        while self.check(&TokenKind::Amp) {
            let sp = self.advance().span;
            let right = self.parse_additive()?;
            left = Expr::new(
                ExprKind::Binary {
                    op: BinOp::BitAnd,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn match_cmp_op(&mut self) -> Option<CmpOp> {
        let op = match self.peek().kind {
            TokenKind::EqEq => CmpOp::Eq,
            TokenKind::NotEq => CmpOp::NotEq,
            TokenKind::Lt => CmpOp::Lt,
            TokenKind::LtEq => CmpOp::LtEq,
            TokenKind::Gt => CmpOp::Gt,
            TokenKind::GtEq => CmpOp::GtEq,
            TokenKind::In => CmpOp::In,
            TokenKind::Not if self.peek_at(1).kind == TokenKind::In => {
                self.advance();
                self.advance();
                return Some(CmpOp::NotIn);
            }
            TokenKind::Is if self.peek_at(1).kind == TokenKind::Not => {
                self.advance();
                self.advance();
                return Some(CmpOp::IsNot);
            }
            TokenKind::Is => CmpOp::Is,
            _ => return None,
        };
        self.advance();
        Some(op)
    }

    fn parse_additive(&mut self) -> PyroResult<Expr> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            let sp = self.advance().span;
            let right = self.parse_multiplicative()?;
            left = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> PyroResult<Expr> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::DoubleSlash => BinOp::FloorDiv,
                TokenKind::Percent => BinOp::Mod,
                _ => break,
            };
            let sp = self.advance().span;
            let right = self.parse_unary()?;
            left = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    /// Unary `+`/`-` binds tighter than `*`, `/`, `//`, `%`,
    /// but looser than `**` (so `-2 ** 2 == -(2 ** 2) == -4`).
    fn parse_unary(&mut self) -> PyroResult<Expr> {
        match self.peek().kind {
            TokenKind::Minus => {
                let sp = self.advance().span;
                let operand = self.parse_unary()?;
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Neg,
                        operand: Box::new(operand),
                    },
                    sp,
                ))
            }
            TokenKind::Plus => {
                let sp = self.advance().span;
                let operand = self.parse_unary()?;
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Pos,
                        operand: Box::new(operand),
                    },
                    sp,
                ))
            }
            _ => self.parse_power(),
        }
    }

    /// Right-associative `**`; RHS allows unary operators so `2 ** -3` works.
    fn parse_power(&mut self) -> PyroResult<Expr> {
        let left = self.parse_postfix()?;
        if self.check(&TokenKind::DoubleStar) {
            let sp = self.advance().span;
            let right = self.parse_unary()?;
            return Ok(Expr::new(
                ExprKind::Binary {
                    op: BinOp::Pow,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            ));
        }
        Ok(left)
    }

    fn parse_postfix(&mut self) -> PyroResult<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek().kind {
                TokenKind::LParen => {
                    let sp = self.advance().span;
                    let mut args = Vec::new();
                    let mut seen_kw = false;
                    while !self.check(&TokenKind::RParen) && !self.is_at_end() {
                        if self.match_tok(&TokenKind::DoubleStar) {
                            seen_kw = true;
                            let value = self.parse_expr()?;
                            args.push(CallArg {
                                kind: CallArgKind::DoubleStarred,
                                value,
                            });
                        } else if self.match_tok(&TokenKind::Star) {
                            let value = self.parse_expr()?;
                            args.push(CallArg {
                                kind: CallArgKind::Starred,
                                value,
                            });
                        } else if let TokenKind::Ident(name) = self.peek().kind.clone()
                            && self.peek_at(1).kind == TokenKind::Equal
                        {
                            let kw_sp = self.peek().span;
                            if args.iter().any(|a| {
                                matches!(&a.kind, CallArgKind::Keyword(existing) if existing == &name)
                            }) {
                                return Err(PyroError::syntax(
                                    format!("keyword argument repeated: {}", name),
                                    kw_sp,
                                ));
                            }
                            seen_kw = true;
                            self.advance();
                            self.advance();
                            let value = self.parse_expr()?;
                            args.push(CallArg {
                                kind: CallArgKind::Keyword(name),
                                value,
                            });
                        } else {
                            if seen_kw {
                                return Err(PyroError::syntax(
                                    "positional argument follows keyword argument",
                                    self.peek().span,
                                ));
                            }
                            let value = self.parse_expr()?;
                            args.push(CallArg {
                                kind: CallArgKind::Positional,
                                value,
                            });
                        }
                        if !self.match_tok(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen, "expected ')' after call arguments")?;
                    expr = Expr::new(
                        ExprKind::Call {
                            func: Box::new(expr),
                            args,
                        },
                        sp,
                    );
                }
                TokenKind::LBracket => {
                    let sp = self.advance().span;
                    expr = self.parse_subscript(expr, sp)?;
                }
                TokenKind::Dot => {
                    let sp = self.advance().span;
                    let (attr, _) = self.expect_ident("expected attribute name after '.'")?;
                    expr = Expr::new(
                        ExprKind::Attr {
                            object: Box::new(expr),
                            attr,
                        },
                        sp,
                    );
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_subscript(&mut self, object: Expr, sp: Span) -> PyroResult<Expr> {
        let start = if self.check(&TokenKind::Colon) {
            None
        } else {
            Some(self.parse_expr()?)
        };

        if !self.match_tok(&TokenKind::Colon) {
            let index = start.ok_or_else(|| PyroError::syntax("empty subscript", sp))?;
            self.expect(&TokenKind::RBracket, "expected ']' after index")?;
            return Ok(Expr::new(
                ExprKind::Index {
                    object: Box::new(object),
                    index: Box::new(index),
                },
                sp,
            ));
        }

        let stop = if self.check(&TokenKind::Colon) || self.check(&TokenKind::RBracket) {
            None
        } else {
            Some(self.parse_expr()?)
        };

        let step = if self.match_tok(&TokenKind::Colon) {
            if self.check(&TokenKind::RBracket) {
                None
            } else {
                Some(self.parse_expr()?)
            }
        } else {
            None
        };

        self.expect(&TokenKind::RBracket, "expected ']' after slice")?;
        Ok(Expr::new(
            ExprKind::Slice {
                object: Box::new(object),
                start: start.map(Box::new),
                stop: stop.map(Box::new),
                step: step.map(Box::new),
            },
            sp,
        ))
    }

    fn parse_dotted_name(&mut self, msg: &str) -> PyroResult<String> {
        let (mut name, _) = self.expect_ident(msg)?;
        while self.match_tok(&TokenKind::Dot) {
            let (part, _) = self.expect_ident("expected identifier after '.'")?;
            name.push('.');
            name.push_str(&part);
        }
        Ok(name)
    }

    fn parse_comp_clauses(&mut self) -> PyroResult<Vec<CompClause>> {
        let mut clauses = Vec::new();
        while self.match_tok(&TokenKind::For) {
            let target = self.parse_for_target()?;
            self.validate_assign_target(&target, true)?;
            self.expect(&TokenKind::In, "expected 'in' in comprehension")?;
            // Use parse_or so a following `if` is parsed as a filter clause rather than a ternary.
            let iter = self.parse_or()?;
            let mut ifs = Vec::new();
            while self.match_tok(&TokenKind::If) {
                ifs.push(self.parse_or()?);
            }
            clauses.push(CompClause { target, iter, ifs });
        }
        Ok(clauses)
    }

    fn parse_primary(&mut self) -> PyroResult<Expr> {
        let tok = self.peek().clone();
        let sp = tok.span;
        match tok.kind {
            TokenKind::None => {
                self.advance();
                Ok(Expr::new(ExprKind::NoneLit, sp))
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr::new(ExprKind::BoolLit(true), sp))
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr::new(ExprKind::BoolLit(false), sp))
            }
            TokenKind::Int(n) => {
                self.advance();
                Ok(Expr::new(ExprKind::IntLit(n), sp))
            }
            TokenKind::Float(f) => {
                self.advance();
                Ok(Expr::new(ExprKind::FloatLit(f), sp))
            }
            TokenKind::Str(mut s) => {
                self.advance();
                // Python implicitly concatenates adjacent string literals.
                while let TokenKind::Str(more) = self.peek().kind.clone() {
                    s.push_str(&more);
                    self.advance();
                }
                Ok(Expr::new(ExprKind::StrLit(s), sp))
            }
            TokenKind::FString(parts) => {
                self.advance();
                let mut expr_parts = Vec::with_capacity(parts.len());
                for part in parts {
                    match part {
                        FStringPart::Literal(s) => expr_parts.push(FStringExprPart::Literal(s)),
                        FStringPart::Expr { source, span } => {
                            let e = Parser::parse_expr_source(&source, span)?;
                            expr_parts.push(FStringExprPart::Expr(e));
                        }
                    }
                }
                Ok(Expr::new(ExprKind::FString(expr_parts), sp))
            }
            TokenKind::Ident(name) => {
                self.advance();
                Ok(Expr::new(ExprKind::Ident(name), sp))
            }
            TokenKind::LParen => {
                self.advance();
                if self.match_tok(&TokenKind::RParen) {
                    return Ok(Expr::new(ExprKind::Tuple(Vec::new()), sp));
                }
                let first = self.parse_expr()?;
                if self.match_tok(&TokenKind::Comma) {
                    let mut items = vec![first];
                    while !self.check(&TokenKind::RParen) && !self.is_at_end() {
                        items.push(self.parse_expr()?);
                        if !self.match_tok(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen, "expected ')' after tuple")?;
                    Ok(Expr::new(ExprKind::Tuple(items), sp))
                } else {
                    self.expect(&TokenKind::RParen, "expected ')'")?;
                    Ok(first)
                }
            }
            TokenKind::LBracket => {
                self.advance();
                if self.match_tok(&TokenKind::RBracket) {
                    return Ok(Expr::new(ExprKind::List(Vec::new()), sp));
                }
                let first = self.parse_expr()?;
                if self.check(&TokenKind::For) {
                    let clauses = self.parse_comp_clauses()?;
                    self.expect(&TokenKind::RBracket, "expected ']' after list comprehension")?;
                    return Ok(Expr::new(
                        ExprKind::ListComp {
                            elt: Box::new(first),
                            clauses,
                        },
                        sp,
                    ));
                }
                let mut items = vec![first];
                while self.match_tok(&TokenKind::Comma) {
                    if self.check(&TokenKind::RBracket) {
                        break;
                    }
                    items.push(self.parse_expr()?);
                }
                self.expect(&TokenKind::RBracket, "expected ']' after list")?;
                Ok(Expr::new(ExprKind::List(items), sp))
            }
            TokenKind::LBrace => {
                self.advance();
                if self.match_tok(&TokenKind::RBrace) {
                    return Ok(Expr::new(ExprKind::Dict(Vec::new()), sp));
                }
                let first = self.parse_expr()?;
                if self.match_tok(&TokenKind::Colon) {
                    let first_val = self.parse_expr()?;
                    if self.check(&TokenKind::For) {
                        let clauses = self.parse_comp_clauses()?;
                        self.expect(&TokenKind::RBrace, "expected '}' after dict comprehension")?;
                        return Ok(Expr::new(
                            ExprKind::DictComp {
                                key: Box::new(first),
                                value: Box::new(first_val),
                                clauses,
                            },
                            sp,
                        ));
                    }
                    let mut entries = vec![(first, first_val)];
                    while self.match_tok(&TokenKind::Comma) {
                        if self.check(&TokenKind::RBrace) {
                            break;
                        }
                        let key = self.parse_expr()?;
                        self.expect(&TokenKind::Colon, "expected ':' in dict literal")?;
                        let val = self.parse_expr()?;
                        entries.push((key, val));
                    }
                    self.expect(&TokenKind::RBrace, "expected '}' after dict")?;
                    Ok(Expr::new(ExprKind::Dict(entries), sp))
                } else if self.check(&TokenKind::For) {
                    let clauses = self.parse_comp_clauses()?;
                    self.expect(&TokenKind::RBrace, "expected '}' after set comprehension")?;
                    Ok(Expr::new(
                        ExprKind::SetComp {
                            elt: Box::new(first),
                            clauses,
                        },
                        sp,
                    ))
                } else {
                    let mut items = vec![first];
                    while self.match_tok(&TokenKind::Comma) {
                        if self.check(&TokenKind::RBrace) {
                            break;
                        }
                        items.push(self.parse_expr()?);
                    }
                    self.expect(&TokenKind::RBrace, "expected '}' after set")?;
                    Ok(Expr::new(ExprKind::Set(items), sp))
                }
            }
            _ => Err(PyroError::syntax(
                format!("unexpected token {:?}", tok.kind),
                sp,
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unary_minus_and_power_precedence() {
        let stmts = Parser::parse_source("-2 ** 2\n").unwrap();
        let StmtKind::Expr(expr) = &stmts[0].kind else {
            panic!("expected expr stmt");
        };
        assert!(matches!(
            &expr.kind,
            ExprKind::Unary {
                op: UnaryOp::Neg,
                operand,
            } if matches!(operand.kind, ExprKind::Binary { op: BinOp::Pow, .. })
        ));
    }

    #[test]
    fn right_associative_power() {
        let stmts = Parser::parse_source("2 ** 3 ** 2\n").unwrap();
        let StmtKind::Expr(expr) = &stmts[0].kind else {
            panic!("expected expr stmt");
        };
        let ExprKind::Binary {
            op: BinOp::Pow,
            right,
            ..
        } = &expr.kind
        else {
            panic!("expected power expr");
        };
        assert!(matches!(
            right.kind,
            ExprKind::Binary { op: BinOp::Pow, .. }
        ));
    }

    #[test]
    fn chained_comparison() {
        let stmts = Parser::parse_source("1 < x <= 10\n").unwrap();
        let StmtKind::Expr(expr) = &stmts[0].kind else {
            panic!("expected expr stmt");
        };
        let ExprKind::Compare {
            ops, comparators, ..
        } = &expr.kind
        else {
            panic!("expected compare expr");
        };
        assert_eq!(ops, &vec![CmpOp::Lt, CmpOp::LtEq]);
        assert_eq!(comparators.len(), 2);
    }

    #[test]
    fn not_in_and_is_not_comparisons() {
        let stmts = Parser::parse_source("x not in y is not None\n").unwrap();
        let StmtKind::Expr(expr) = &stmts[0].kind else {
            panic!("expected expr stmt");
        };
        let ExprKind::Compare { ops, .. } = &expr.kind else {
            panic!("expected compare");
        };
        assert_eq!(ops, &vec![CmpOp::NotIn, CmpOp::IsNot]);
    }

    #[test]
    fn slicing_and_tuple_unpacking() {
        let stmts = Parser::parse_source("a, b = xs[1:5:2], xs[::-1]\n").unwrap();
        let StmtKind::Assign { targets, value } = &stmts[0].kind else {
            panic!("expected assign");
        };
        assert!(matches!(targets[0].kind, ExprKind::Tuple(_)));
        assert!(matches!(value.kind, ExprKind::Tuple(_)));
    }

    #[test]
    fn syntax_error_on_missing_colon() {
        let err = Parser::parse_source("if True\n    pass\n").unwrap_err();
        assert_eq!(err.kind, crate::error::ErrorKind::SyntaxError);
        assert_eq!(err.span.line, 1);
    }

    #[test]
    fn syntax_error_on_invalid_assignment_target() {
        let err = Parser::parse_source("1 + 2 = 3\n").unwrap_err();
        assert_eq!(err.kind, crate::error::ErrorKind::SyntaxError);
    }

    #[test]
    fn parses_func_class_try_and_lambda() {
        let src = "\
class Dog(Animal):
    def __init__(self, name='rex'):
        self.name = name

try:
    f = lambda x: x * 2
    print(f(3))
except ValueError as e:
    print(e)
finally:
    pass
";
        let stmts = Parser::parse_source(src).unwrap();
        assert_eq!(stmts.len(), 2);
        assert!(matches!(stmts[0].kind, StmtKind::ClassDef { .. }));
        assert!(matches!(stmts[1].kind, StmtKind::Try { .. }));
    }
}
