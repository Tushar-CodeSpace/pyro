use crate::error::{PyroError, PyroResult, Span};
use crate::token::{FStringPart, Token, TokenKind};

/// Python 3 subset lexer with CPython-style INDENT/DEDENT tracking,
/// implicit line joining inside (), [], {}, string escapes, and f-strings.
pub struct Lexer<'a> {
    chars: Vec<char>,
    pos: usize,
    line: usize,
    col: usize,
    indent_stack: Vec<usize>,
    at_line_start: bool,
    paren_depth: usize,
    pending_tokens: Vec<Token>,
    _src: &'a str,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Self {
            chars: src.chars().collect(),
            pos: 0,
            line: 1,
            col: 1,
            indent_stack: vec![0],
            at_line_start: true,
            paren_depth: 0,
            pending_tokens: Vec::new(),
            _src: src,
        }
    }

    pub fn tokenize(mut self) -> PyroResult<Vec<Token>> {
        let mut tokens = Vec::new();
        loop {
            let tok = self.next_token()?;
            let is_eof = tok.kind == TokenKind::Eof;
            tokens.push(tok);
            if is_eof {
                break;
            }
        }
        Ok(tokens)
    }

    fn span(&self) -> Span {
        Span::new(self.line, self.col)
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }

    fn next_token(&mut self) -> PyroResult<Token> {
        if !self.pending_tokens.is_empty() {
            return Ok(self.pending_tokens.remove(0));
        }

        loop {
            while self.at_line_start && self.paren_depth == 0 {
                if let Some(tok) = self.handle_line_start()? {
                    return Ok(tok);
                }
            }

            // Skip horizontal whitespace.
            while let Some(ch) = self.peek() {
                if ch == ' ' || ch == '\t' || ch == '\r' || ch == '\x0c' {
                    self.advance();
                } else {
                    break;
                }
            }

            let Some(ch) = self.peek() else {
                // Flush remaining DEDENT tokens at EOF.
                if self.indent_stack.len() > 1 {
                    self.indent_stack.pop();
                    return Ok(Token::new(TokenKind::Dedent, self.span()));
                }
                return Ok(Token::new(TokenKind::Eof, self.span()));
            };

            // Explicit line continuation with backslash.
            if ch == '\\' {
                let sp = self.span();
                self.advance();
                if self.peek() == Some('\r') {
                    self.advance();
                }
                if self.peek() == Some('\n') {
                    self.advance();
                    continue;
                }
                return Err(PyroError::syntax(
                    "unexpected character after line continuation character",
                    sp,
                ));
            }

            // Comments run until newline or EOF.
            if ch == '#' {
                while let Some(c) = self.peek() {
                    if c == '\n' {
                        break;
                    }
                    self.advance();
                }
                continue;
            }

            // Newline handling.
            if ch == '\n' {
                let sp = self.span();
                self.advance();
                if self.paren_depth > 0 {
                    continue;
                }
                self.at_line_start = true;
                return Ok(Token::new(TokenKind::Newline, sp));
            }

            break;
        }

        self.read_token()
    }

    fn handle_line_start(&mut self) -> PyroResult<Option<Token>> {
        let mut spaces = 0usize;
        let line_span = self.span();
        let mut seen_space = false;
        let mut seen_tab = false;

        while let Some(ch) = self.peek() {
            match ch {
                ' ' => {
                    seen_space = true;
                    spaces += 1;
                    self.advance();
                }
                '\t' => {
                    seen_tab = true;
                    // Python 3 tab stops are every 8 columns.
                    spaces = (spaces / 8 + 1) * 8;
                    self.advance();
                }
                '\r' => {
                    self.advance();
                }
                _ => break,
            }
        }

        // Blank line or comment-only line does not alter indentation.
        match self.peek() {
            Some('#') => {
                while let Some(c) = self.peek() {
                    if c == '\n' {
                        break;
                    }
                    self.advance();
                }
                if self.peek() == Some('\n') {
                    self.advance();
                }
                return Ok(None);
            }
            Some('\n') => {
                self.advance();
                return Ok(None);
            }
            None => {
                self.at_line_start = false;
                return Ok(None);
            }
            _ => {}
        }

        if seen_space && seen_tab {
            return Err(PyroError::indentation(
                "inconsistent use of tabs and spaces in indentation",
                line_span,
            ));
        }

        self.at_line_start = false;
        let current = *self.indent_stack.last().unwrap_or(&0);
        if spaces > current {
            self.indent_stack.push(spaces);
            Ok(Some(Token::new(TokenKind::Indent, line_span)))
        } else if spaces < current {
            while let Some(&top) = self.indent_stack.last() {
                if top > spaces {
                    self.indent_stack.pop();
                    self.pending_tokens
                        .push(Token::new(TokenKind::Dedent, line_span));
                } else {
                    break;
                }
            }
            if self.indent_stack.last().copied().unwrap_or(0) != spaces {
                return Err(PyroError::indentation(
                    "unindent does not match any outer indentation level",
                    line_span,
                ));
            }
            Ok(self.pending_tokens.drain(..1).next())
        } else {
            Ok(None)
        }
    }

    fn read_token(&mut self) -> PyroResult<Token> {
        let sp = self.span();
        let ch = self.peek().unwrap();

        // F-string prefix: f"...", f'...', F"...", F'...'
        if (ch == 'f' || ch == 'F') && matches!(self.peek_at(1), Some('\'') | Some('"')) {
            self.advance();
            let quote = self.advance().unwrap();
            let parts = self.read_fstring(quote, sp)?;
            return Ok(Token::new(TokenKind::FString(parts), sp));
        }

        // Raw string prefix: r"...", r'...'
        if (ch == 'r' || ch == 'R') && matches!(self.peek_at(1), Some('\'') | Some('"')) {
            self.advance();
            let quote = self.advance().unwrap();
            let s = self.read_raw_string(quote, sp)?;
            return Ok(Token::new(TokenKind::Str(s), sp));
        }

        // Regular string literal
        if ch == '\'' || ch == '"' {
            let quote = self.advance().unwrap();
            let s = self.read_string(quote, sp)?;
            return Ok(Token::new(TokenKind::Str(s), sp));
        }

        // Numbers
        if ch.is_ascii_digit() || (ch == '.' && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()))
        {
            return self.read_number(sp);
        }

        // Identifiers and keywords
        if ch.is_ascii_alphabetic() || ch == '_' || (!ch.is_ascii() && ch.is_alphabetic()) {
            return Ok(self.read_ident(sp));
        }

        // Delimiters and operators
        self.advance();
        let kind = match ch {
            '(' => {
                self.paren_depth += 1;
                TokenKind::LParen
            }
            ')' => {
                self.paren_depth = self.paren_depth.saturating_sub(1);
                TokenKind::RParen
            }
            '[' => {
                self.paren_depth += 1;
                TokenKind::LBracket
            }
            ']' => {
                self.paren_depth = self.paren_depth.saturating_sub(1);
                TokenKind::RBracket
            }
            '{' => {
                self.paren_depth += 1;
                TokenKind::LBrace
            }
            '}' => {
                self.paren_depth = self.paren_depth.saturating_sub(1);
                TokenKind::RBrace
            }
            ',' => TokenKind::Comma,
            ':' => TokenKind::Colon,
            '.' => TokenKind::Dot,
            ';' => TokenKind::Semicolon,
            '@' => TokenKind::At,
            '|' => TokenKind::Pipe,
            '&' => TokenKind::Amp,
            '^' => TokenKind::Caret,
            '+' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::PlusEqual
                } else {
                    TokenKind::Plus
                }
            }
            '-' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::MinusEqual
                } else {
                    TokenKind::Minus
                }
            }
            '*' => {
                if self.peek() == Some('*') {
                    self.advance();
                    if self.peek() == Some('=') {
                        self.advance();
                        TokenKind::DoubleStarEqual
                    } else {
                        TokenKind::DoubleStar
                    }
                } else if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::StarEqual
                } else {
                    TokenKind::Star
                }
            }
            '/' => {
                if self.peek() == Some('/') {
                    self.advance();
                    if self.peek() == Some('=') {
                        self.advance();
                        TokenKind::DoubleSlashEqual
                    } else {
                        TokenKind::DoubleSlash
                    }
                } else if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::SlashEqual
                } else {
                    TokenKind::Slash
                }
            }
            '%' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::PercentEqual
                } else {
                    TokenKind::Percent
                }
            }
            '=' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::EqEq
                } else {
                    TokenKind::Equal
                }
            }
            '!' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::NotEq
                } else {
                    return Err(PyroError::syntax("unexpected character '!'", sp));
                }
            }
            '<' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::LtEq
                } else {
                    TokenKind::Lt
                }
            }
            '>' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::GtEq
                } else {
                    TokenKind::Gt
                }
            }
            other => {
                return Err(PyroError::syntax(
                    format!("unexpected character {:?}", other),
                    sp,
                ));
            }
        };

        Ok(Token::new(kind, sp))
    }

    fn read_ident(&mut self, sp: Span) -> Token {
        let mut s = String::new();
        while let Some(ch) = self.peek() {
            if ch.is_ascii_alphanumeric() || ch == '_' || (!ch.is_ascii() && ch.is_alphanumeric()) {
                s.push(ch);
                self.advance();
            } else {
                break;
            }
        }
        let kind = TokenKind::keyword_from_str(&s).unwrap_or(TokenKind::Ident(s));
        Token::new(kind, sp)
    }

    fn read_number(&mut self, sp: Span) -> PyroResult<Token> {
        let mut raw = String::new();
        let mut is_float = false;

        // Hex, octal, binary integer prefixes.
        if self.peek() == Some('0') {
            match self.peek_at(1) {
                Some('x') | Some('X') => {
                    self.advance();
                    self.advance();
                    let mut digits = String::new();
                    while let Some(c) = self.peek() {
                        if c.is_ascii_hexdigit() || c == '_' {
                            if c != '_' {
                                digits.push(c);
                            }
                            self.advance();
                        } else {
                            break;
                        }
                    }
                    if digits.is_empty() {
                        return Err(PyroError::syntax("invalid hexadecimal literal", sp));
                    }
                    let val = i64::from_str_radix(&digits, 16)
                        .map_err(|_| PyroError::syntax("integer literal out of i64 range", sp))?;
                    return Ok(Token::new(TokenKind::Int(val), sp));
                }
                Some('o') | Some('O') => {
                    self.advance();
                    self.advance();
                    let mut digits = String::new();
                    while let Some(c) = self.peek() {
                        if ('0'..='7').contains(&c) || c == '_' {
                            if c != '_' {
                                digits.push(c);
                            }
                            self.advance();
                        } else {
                            break;
                        }
                    }
                    if digits.is_empty() {
                        return Err(PyroError::syntax("invalid octal literal", sp));
                    }
                    let val = i64::from_str_radix(&digits, 8)
                        .map_err(|_| PyroError::syntax("integer literal out of i64 range", sp))?;
                    return Ok(Token::new(TokenKind::Int(val), sp));
                }
                Some('b') | Some('B') => {
                    self.advance();
                    self.advance();
                    let mut digits = String::new();
                    while let Some(c) = self.peek() {
                        if c == '0' || c == '1' || c == '_' {
                            if c != '_' {
                                digits.push(c);
                            }
                            self.advance();
                        } else {
                            break;
                        }
                    }
                    if digits.is_empty() {
                        return Err(PyroError::syntax("invalid binary literal", sp));
                    }
                    let val = i64::from_str_radix(&digits, 2)
                        .map_err(|_| PyroError::syntax("integer literal out of i64 range", sp))?;
                    return Ok(Token::new(TokenKind::Int(val), sp));
                }
                _ => {}
            }
        }

        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                raw.push(c);
                self.advance();
            } else if c == '_' {
                self.advance();
            } else {
                break;
            }
        }

        if self.peek() == Some('.') {
            is_float = true;
            raw.push('.');
            self.advance();
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    raw.push(c);
                    self.advance();
                } else if c == '_' {
                    self.advance();
                } else {
                    break;
                }
            }
        }

        if matches!(self.peek(), Some('e') | Some('E')) {
            is_float = true;
            raw.push(self.advance().unwrap());
            if matches!(self.peek(), Some('+') | Some('-')) {
                raw.push(self.advance().unwrap());
            }
            let exp_start = raw.len();
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    raw.push(c);
                    self.advance();
                } else if c == '_' {
                    self.advance();
                } else {
                    break;
                }
            }
            if raw.len() == exp_start {
                return Err(PyroError::syntax("invalid decimal literal", sp));
            }
        }

        if is_float {
            let val = raw
                .parse::<f64>()
                .map_err(|_| PyroError::syntax("invalid float literal", sp))?;
            Ok(Token::new(TokenKind::Float(val), sp))
        } else {
            let val = raw
                .parse::<i64>()
                .map_err(|_| PyroError::syntax("integer literal out of i64 range", sp))?;
            Ok(Token::new(TokenKind::Int(val), sp))
        }
    }

    fn read_escape(&mut self, sp: Span) -> PyroResult<Option<char>> {
        let Some(esc) = self.advance() else {
            return Err(PyroError::syntax("unterminated escape sequence", sp));
        };
        let ch = match esc {
            '\\' => '\\',
            '\'' => '\'',
            '"' => '"',
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            'a' => '\x07',
            'b' => '\x08',
            'f' => '\x0c',
            'v' => '\x0b',
            '\n' => return Ok(None),
            '\r' => {
                if self.peek() == Some('\n') {
                    self.advance();
                }
                return Ok(None);
            }
            'x' => {
                let mut hex = String::new();
                for _ in 0..2 {
                    let c = self.advance().ok_or_else(|| {
                        PyroError::syntax("truncated \\xXX escape", sp)
                    })?;
                    hex.push(c);
                }
                let code = u32::from_str_radix(&hex, 16)
                    .map_err(|_| PyroError::syntax("invalid \\xXX escape", sp))?;
                char::from_u32(code).ok_or_else(|| PyroError::syntax("invalid unicode char", sp))?
            }
            'u' => {
                let mut hex = String::new();
                for _ in 0..4 {
                    let c = self.advance().ok_or_else(|| {
                        PyroError::syntax("truncated \\uXXXX escape", sp)
                    })?;
                    hex.push(c);
                }
                let code = u32::from_str_radix(&hex, 16)
                    .map_err(|_| PyroError::syntax("invalid \\uXXXX escape", sp))?;
                char::from_u32(code).ok_or_else(|| PyroError::syntax("invalid unicode char", sp))?
            }
            other => {
                // Unknown escape sequence: preserve literally with backslash.
                return Err(PyroError::syntax(
                    format!("unsupported escape sequence '\\{}'", other),
                    sp,
                ));
            }
        };
        Ok(Some(ch))
    }

    fn is_triple_quote(&self, quote: char) -> bool {
        self.peek() == Some(quote) && self.peek_at(1) == Some(quote)
    }

    fn read_string(&mut self, quote: char, sp: Span) -> PyroResult<String> {
        let triple = self.is_triple_quote(quote);
        if triple {
            self.advance();
            self.advance();
        }
        let mut out = String::new();
        loop {
            let Some(ch) = self.peek() else {
                return Err(PyroError::syntax("unterminated string literal", sp));
            };
            if triple {
                if ch == quote && self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote) {
                    self.advance();
                    self.advance();
                    self.advance();
                    break;
                }
            } else if ch == quote {
                self.advance();
                break;
            } else if ch == '\n' {
                return Err(PyroError::syntax(
                    "unterminated string literal (detected at end of line)",
                    sp,
                ));
            }
            if ch == '\\' {
                let esc_sp = self.span();
                self.advance();
                if let Some(c) = self.read_escape(esc_sp)? {
                    out.push(c);
                }
            } else {
                out.push(self.advance().unwrap());
            }
        }
        Ok(out)
    }

    fn read_raw_string(&mut self, quote: char, sp: Span) -> PyroResult<String> {
        let triple = self.is_triple_quote(quote);
        if triple {
            self.advance();
            self.advance();
        }
        let mut out = String::new();
        loop {
            let Some(ch) = self.peek() else {
                return Err(PyroError::syntax("unterminated string literal", sp));
            };
            if triple {
                if ch == quote && self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote) {
                    self.advance();
                    self.advance();
                    self.advance();
                    break;
                }
            } else if ch == quote {
                self.advance();
                break;
            } else if ch == '\n' {
                return Err(PyroError::syntax(
                    "unterminated string literal (detected at end of line)",
                    sp,
                ));
            }
            if ch == '\\' && self.peek_at(1) == Some(quote) {
                out.push(self.advance().unwrap());
                out.push(self.advance().unwrap());
            } else {
                out.push(self.advance().unwrap());
            }
        }
        Ok(out)
    }

    fn read_fstring(&mut self, quote: char, sp: Span) -> PyroResult<Vec<FStringPart>> {
        let triple = self.is_triple_quote(quote);
        if triple {
            self.advance();
            self.advance();
        }
        let mut parts = Vec::new();
        let mut lit = String::new();

        loop {
            let Some(ch) = self.peek() else {
                return Err(PyroError::syntax("unterminated f-string literal", sp));
            };
            if triple {
                if ch == quote && self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote) {
                    self.advance();
                    self.advance();
                    self.advance();
                    break;
                }
            } else if ch == quote {
                self.advance();
                break;
            } else if ch == '\n' {
                return Err(PyroError::syntax("unterminated f-string literal", sp));
            }

            if ch == '\\' {
                let esc_sp = self.span();
                self.advance();
                if let Some(c) = self.read_escape(esc_sp)? {
                    lit.push(c);
                }
            } else if ch == '{' {
                if self.peek_at(1) == Some('{') {
                    self.advance();
                    self.advance();
                    lit.push('{');
                    continue;
                }
                if !lit.is_empty() {
                    parts.push(FStringPart::Literal(std::mem::take(&mut lit)));
                }
                self.advance(); // consume '{'
                let expr_sp = self.span();
                let mut expr_src = String::new();
                let mut brace_depth = 0usize;
                let mut in_quote: Option<char> = None;

                let mut found_close = false;
                while let Some(c) = self.peek() {
                    if let Some(q) = in_quote {
                        expr_src.push(self.advance().unwrap());
                        if c == '\\' {
                            if let Some(next_c) = self.advance() {
                                expr_src.push(next_c);
                            }
                        } else if c == q {
                            in_quote = None;
                        }
                        continue;
                    }
                    match c {
                        '\'' | '"' => {
                            in_quote = Some(c);
                            expr_src.push(self.advance().unwrap());
                        }
                        '{' => {
                            brace_depth += 1;
                            expr_src.push(self.advance().unwrap());
                        }
                        '}' => {
                            if brace_depth == 0 {
                                self.advance();
                                found_close = true;
                                break;
                            }
                            brace_depth -= 1;
                            expr_src.push(self.advance().unwrap());
                        }
                        _ => {
                            expr_src.push(self.advance().unwrap());
                        }
                    }
                }

                if !found_close {
                    return Err(PyroError::syntax("f-string: expecting '}'", expr_sp));
                }

                if expr_src.trim().is_empty() {
                    return Err(PyroError::syntax(
                        "f-string: empty expression not allowed",
                        expr_sp,
                    ));
                }
                parts.push(FStringPart::Expr {
                    source: expr_src,
                    span: expr_sp,
                });
            } else if ch == '}' {
                if self.peek_at(1) == Some('}') {
                    self.advance();
                    self.advance();
                    lit.push('}');
                } else {
                    return Err(PyroError::syntax(
                        "f-string: single '}' is not allowed",
                        self.span(),
                    ));
                }
            } else {
                lit.push(self.advance().unwrap());
            }
        }

        if !lit.is_empty() {
            parts.push(FStringPart::Literal(lit));
        }
        Ok(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        Lexer::new(src)
            .tokenize()
            .expect("tokenize failed")
            .into_iter()
            .map(|t| t.kind)
            .collect()
    }

    #[test]
    fn indent_dedent_nested_blocks() {
        let src = "if True:\n    if False:\n        x = 1\n    y = 2\nz = 3\n";
        let toks = kinds(src);
        assert_eq!(
            toks,
            vec![
                TokenKind::If,
                TokenKind::True,
                TokenKind::Colon,
                TokenKind::Newline,
                TokenKind::Indent,
                TokenKind::If,
                TokenKind::False,
                TokenKind::Colon,
                TokenKind::Newline,
                TokenKind::Indent,
                TokenKind::Ident("x".into()),
                TokenKind::Equal,
                TokenKind::Int(1),
                TokenKind::Newline,
                TokenKind::Dedent,
                TokenKind::Ident("y".into()),
                TokenKind::Equal,
                TokenKind::Int(2),
                TokenKind::Newline,
                TokenKind::Dedent,
                TokenKind::Ident("z".into()),
                TokenKind::Equal,
                TokenKind::Int(3),
                TokenKind::Newline,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn dedent_at_eof_without_trailing_newline() {
        let src = "if x:\n    y = 1\n        ";
        let toks = kinds(src);
        assert_eq!(
            toks.iter().filter(|k| **k == TokenKind::Indent).count(),
            toks.iter().filter(|k| **k == TokenKind::Dedent).count()
        );
        assert_eq!(toks.last(), Some(&TokenKind::Eof));
    }

    #[test]
    fn blank_lines_and_comments_do_not_break_indent() {
        let src = "if True:\n\n    # indented comment\n# col 0 comment\n    x = 1\n";
        let toks = kinds(src);
        assert_eq!(
            toks,
            vec![
                TokenKind::If,
                TokenKind::True,
                TokenKind::Colon,
                TokenKind::Newline,
                TokenKind::Indent,
                TokenKind::Ident("x".into()),
                TokenKind::Equal,
                TokenKind::Int(1),
                TokenKind::Newline,
                TokenKind::Dedent,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn implicit_line_joining_ignores_newlines_and_indents() {
        let src = "a = [\n    1,\n        2,\n3]\n";
        let toks = kinds(src);
        assert!(!toks.contains(&TokenKind::Indent));
        assert!(!toks.contains(&TokenKind::Dedent));
        assert_eq!(toks.iter().filter(|k| **k == TokenKind::Newline).count(), 1);
    }

    #[test]
    fn invalid_unindent_returns_indentation_error() {
        let src = "if True:\n    x = 1\n  y = 2\n";
        let err = Lexer::new(src).tokenize().unwrap_err();
        assert_eq!(err.kind, crate::error::ErrorKind::IndentationError);
        assert_eq!(err.span.line, 3);
    }

    #[test]
    fn mixed_tabs_and_spaces_error() {
        let src = "if True:\n\t    x = 1\n";
        let err = Lexer::new(src).tokenize().unwrap_err();
        assert_eq!(err.kind, crate::error::ErrorKind::IndentationError);
    }

    #[test]
    fn strings_escapes_and_fstrings() {
        let toks = kinds("s = \"a\\nb\\t'\"\nf = f\"hi {x + 1}!\"\n");
        assert!(toks.contains(&TokenKind::Str("a\nb\t'".into())));
        assert!(matches!(
            toks.iter().find(|k| matches!(k, TokenKind::FString(_))),
            Some(TokenKind::FString(parts)) if parts.len() == 3
        ));
    }

    #[test]
    fn numbers_and_operators() {
        let toks = kinds("0x10 0o10 0b101 1_000 3.14 1e-3 //= **=\n");
        assert_eq!(
            toks,
            vec![
                TokenKind::Int(16),
                TokenKind::Int(8),
                TokenKind::Int(5),
                TokenKind::Int(1000),
                TokenKind::Float(3.14),
                TokenKind::Float(1e-3),
                TokenKind::DoubleSlashEqual,
                TokenKind::DoubleStarEqual,
                TokenKind::Newline,
                TokenKind::Eof,
            ]
        );
    }
}
