use crate::span::{Diagnostic, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Indentation and structure
    Newline,
    Indent,
    Dedent,
    Eof,

    // Identifiers and literals
    Ident(String),
    Int(String),
    Float(String),
    Str(String),
    FStr(String),

    // Keywords
    Def,
    Return,
    Let,
    Mut,
    If,
    Elif,
    Else,
    For,
    In,
    While,
    Break,
    Continue,
    Match,
    Case,
    Struct,
    Enum,
    Trait,
    Impl,
    Import,
    From,
    As,
    Or,
    And,
    Not,
    Is,
    None,
    True,
    False,
    Pass,
    Pub,
    Const,
    Type,
    Lambda,
    Where,

    // Delimiters
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,

    // Punctuation
    Colon,
    DoubleColon,
    Comma,
    Dot,
    DotDot,
    DotDotEq,
    Semicolon,
    Arrow,
    FatArrow,
    Question,
    At,

    // Operators
    Plus,
    Minus,
    Star,
    StarStar,
    Slash,
    SlashSlash,
    Percent,
    Eq,
    EqEq,
    BangEq,
    Bang,
    Lt,
    LtEq,
    Gt,
    GtEq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    Amp,
    Pipe,
    Caret,
    Tilde,
    Shl,
    Shr,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub fn tokenize(file_id: usize, src: &str) -> Result<Vec<Token>, Diagnostic> {
    let mut lexer = Lexer {
        file_id,
        src,
        bytes: src.as_bytes(),
        pos: 0,
        indent_stack: vec![0],
        at_line_start: true,
        paren_depth: 0,
        tokens: Vec::new(),
    };
    lexer.run()?;
    Ok(lexer.tokens)
}

struct Lexer<'a> {
    file_id: usize,
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    indent_stack: Vec<usize>,
    at_line_start: bool,
    paren_depth: usize,
    tokens: Vec<Token>,
}

impl<'a> Lexer<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn emit(&mut self, kind: TokenKind, start: usize, end: usize) {
        self.tokens.push(Token {
            kind,
            span: Span::new(self.file_id, start, end),
        });
    }

    fn run(&mut self) -> Result<(), Diagnostic> {
        while self.pos < self.bytes.len() {
            if self.at_line_start && self.paren_depth == 0 {
                if !self.handle_indentation()? {
                    continue;
                }
                self.at_line_start = false;
            }

            let Some(b) = self.peek() else { break };
            match b {
                b' ' | b'\t' | b'\r' => {
                    self.pos += 1;
                }
                b'#' => {
                    while let Some(c) = self.peek() {
                        self.pos += 1;
                        if c == b'\n' {
                            if self.paren_depth == 0 {
                                self.emit_newline(self.pos - 1, self.pos);
                                self.at_line_start = true;
                            }
                            break;
                        }
                    }
                }
                b'\n' => {
                    let start = self.pos;
                    self.pos += 1;
                    if self.paren_depth == 0 {
                        self.emit_newline(start, self.pos);
                        self.at_line_start = true;
                    }
                }
                b'\\' if self.peek_at(1) == Some(b'\n') => {
                    self.pos += 2;
                }
                b'\\' if self.peek_at(1) == Some(b'\r') && self.peek_at(2) == Some(b'\n') => {
                    self.pos += 3;
                }
                b'f' | b'F' if matches!(self.peek_at(1), Some(b'"' | b'\'')) => {
                    let start = self.pos;
                    self.pos += 1;
                    let value = self.lex_string(false)?;
                    self.emit(TokenKind::FStr(value), start, self.pos);
                }
                b'r' | b'R' if matches!(self.peek_at(1), Some(b'"' | b'\'')) => {
                    let start = self.pos;
                    self.pos += 1;
                    let value = self.lex_string(true)?;
                    self.emit(TokenKind::Str(value), start, self.pos);
                }
                b'"' | b'\'' => {
                    let start = self.pos;
                    let value = self.lex_string(false)?;
                    self.emit(TokenKind::Str(value), start, self.pos);
                }
                b'0'..=b'9' => {
                    self.lex_number()?;
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                    self.lex_ident_or_keyword();
                }
                _ => {
                    self.lex_punct()?;
                }
            }
        }

        // Ensure trailing newline before closing INDENT blocks.
        if !self.tokens.is_empty()
            && !matches!(
                self.tokens.last().map(|t| &t.kind),
                Some(TokenKind::Newline | TokenKind::Dedent)
            )
        {
            self.emit(TokenKind::Newline, self.pos, self.pos);
        }

        while self.indent_stack.len() > 1 {
            self.indent_stack.pop();
            self.emit(TokenKind::Dedent, self.pos, self.pos);
        }
        self.emit(TokenKind::Eof, self.pos, self.pos);
        Ok(())
    }

    fn emit_newline(&mut self, start: usize, end: usize) {
        if let Some(last) = self.tokens.last()
            && matches!(
                last.kind,
                TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent
            )
        {
            return;
        }
        self.emit(TokenKind::Newline, start, end);
    }

    /// Returns true when the current line contains code tokens.
    fn handle_indentation(&mut self) -> Result<bool, Diagnostic> {
        let start = self.pos;
        let mut spaces = 0usize;
        let mut saw_space = false;
        let mut saw_tab = false;

        while let Some(b) = self.peek() {
            match b {
                b' ' => {
                    saw_space = true;
                    spaces += 1;
                    self.pos += 1;
                }
                b'\t' => {
                    saw_tab = true;
                    spaces += 4;
                    self.pos += 1;
                }
                _ => break,
            }
        }

        // Skip blank lines and comment-only lines without emitting INDENT/DEDENT.
        match self.peek() {
            None => return Ok(false),
            Some(b'\n') => {
                self.pos += 1;
                return Ok(false);
            }
            Some(b'\r') if self.peek_at(1) == Some(b'\n') => {
                self.pos += 2;
                return Ok(false);
            }
            Some(b'#') => {
                while let Some(c) = self.peek() {
                    self.pos += 1;
                    if c == b'\n' {
                        break;
                    }
                }
                return Ok(false);
            }
            _ => {}
        }

        if saw_space && saw_tab {
            return Err(Diagnostic::error(
                "LEX001",
                "inconsistent use of tabs and spaces in indentation",
                Span::new(self.file_id, start, self.pos),
            )
            .with_help("use 4 spaces per indentation level"));
        }

        let current = *self.indent_stack.last().unwrap_or(&0);
        if spaces > current {
            self.indent_stack.push(spaces);
            self.emit(TokenKind::Indent, start, self.pos);
        } else if spaces < current {
            while let Some(&top) = self.indent_stack.last() {
                if top == spaces {
                    break;
                }
                if top < spaces {
                    return Err(Diagnostic::error(
                        "LEX002",
                        "unindent does not match any outer indentation level",
                        Span::new(self.file_id, start, self.pos),
                    ));
                }
                self.indent_stack.pop();
                self.emit(TokenKind::Dedent, start, self.pos);
            }
        }
        Ok(true)
    }

    fn lex_string(&mut self, raw: bool) -> Result<String, Diagnostic> {
        let start = self.pos;
        let quote = self.bytes[self.pos];
        let triple = self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote);
        if triple {
            self.pos += 3;
        } else {
            self.pos += 1;
        }

        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if triple {
                if b == quote && self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote) {
                    self.pos += 3;
                    return Ok(out);
                }
            } else if b == quote {
                self.pos += 1;
                return Ok(out);
            } else if b == b'\n' {
                return Err(Diagnostic::error(
                    "LEX003",
                    "unterminated string literal",
                    Span::new(self.file_id, start, self.pos),
                ));
            }

            if b == b'\\' && !raw {
                self.pos += 1;
                let esc = *self.bytes.get(self.pos).ok_or_else(|| {
                    Diagnostic::error(
                        "LEX003",
                        "unterminated escape sequence in string literal",
                        Span::new(self.file_id, start, self.pos),
                    )
                })?;
                self.pos += 1;
                match esc {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'\\' => out.push('\\'),
                    b'"' => out.push('"'),
                    b'\'' => out.push('\''),
                    b'0' => out.push('\0'),
                    b'{' => out.push('{'),
                    b'}' => out.push('}'),
                    other => {
                        out.push('\\');
                        out.push(other as char);
                    }
                }
                continue;
            }

            if b < 0x80 {
                out.push(b as char);
                self.pos += 1;
            } else {
                let ch = self.src[self.pos..].chars().next().ok_or_else(|| {
                    Diagnostic::error(
                        "LEX004",
                        "invalid UTF-8 sequence",
                        Span::new(self.file_id, self.pos, self.pos + 1),
                    )
                })?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }

        Err(Diagnostic::error(
            "LEX003",
            "unterminated string literal",
            Span::new(self.file_id, start, self.pos),
        ))
    }

    fn lex_number(&mut self) -> Result<(), Diagnostic> {
        let start = self.pos;
        if self.bytes[self.pos] == b'0'
            && let Some(prefix @ (b'x' | b'X' | b'b' | b'B' | b'o' | b'O')) = self.peek_at(1)
        {
            self.pos += 2;
            while let Some(b) = self.peek() {
                let valid = match prefix {
                    b'x' | b'X' => b.is_ascii_hexdigit() || b == b'_',
                    b'b' | b'B' => matches!(b, b'0' | b'1' | b'_'),
                    _ => matches!(b, b'0'..=b'7' | b'_'),
                };
                if valid {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            let text = self.src[start..self.pos].to_string();
            self.emit(TokenKind::Int(text), start, self.pos);
            return Ok(());
        }

        let mut is_float = false;
        while matches!(self.peek(), Some(b'0'..=b'9' | b'_')) {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') && matches!(self.peek_at(1), Some(b'0'..=b'9')) {
            is_float = true;
            self.pos += 1;
            while matches!(self.peek(), Some(b'0'..=b'9' | b'_')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9' | b'_')) {
                self.pos += 1;
            }
        }

        // Optional numeric type suffix (e.g. 10u64, 3.14f32).
        if matches!(self.peek(), Some(b'i' | b'u' | b'f')) {
            let suffix_start = self.pos;
            while matches!(self.peek(), Some(b'a'..=b'z' | b'0'..=b'9')) {
                self.pos += 1;
            }
            let suffix = &self.src[suffix_start..self.pos];
            if !matches!(
                suffix,
                "i8" | "i16"
                    | "i32"
                    | "i64"
                    | "i128"
                    | "isize"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "u128"
                    | "usize"
                    | "f32"
                    | "f64"
            ) {
                self.pos = suffix_start;
            } else if suffix.starts_with('f') {
                is_float = true;
            }
        }

        let text = self.src[start..self.pos].to_string();
        if is_float {
            self.emit(TokenKind::Float(text), start, self.pos);
        } else {
            self.emit(TokenKind::Int(text), start, self.pos);
        }
        Ok(())
    }

    fn lex_ident_or_keyword(&mut self) {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        let text = &self.src[start..self.pos];
        let kind = match text {
            "def" => TokenKind::Def,
            "return" => TokenKind::Return,
            "let" => TokenKind::Let,
            "mut" => TokenKind::Mut,
            "if" => TokenKind::If,
            "elif" => TokenKind::Elif,
            "else" => TokenKind::Else,
            "for" => TokenKind::For,
            "in" => TokenKind::In,
            "while" => TokenKind::While,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "match" => TokenKind::Match,
            "case" => TokenKind::Case,
            "struct" => TokenKind::Struct,
            "enum" => TokenKind::Enum,
            "trait" => TokenKind::Trait,
            "impl" => TokenKind::Impl,
            "import" => TokenKind::Import,
            "from" => TokenKind::From,
            "as" => TokenKind::As,
            "or" => TokenKind::Or,
            "and" => TokenKind::And,
            "not" => TokenKind::Not,
            "is" => TokenKind::Is,
            "None" => TokenKind::None,
            "True" => TokenKind::True,
            "False" => TokenKind::False,
            "pass" => TokenKind::Pass,
            "pub" => TokenKind::Pub,
            "const" => TokenKind::Const,
            "type" => TokenKind::Type,
            "lambda" => TokenKind::Lambda,
            "where" => TokenKind::Where,
            _ => TokenKind::Ident(text.to_string()),
        };
        self.emit(kind, start, self.pos);
    }

    fn lex_punct(&mut self) -> Result<(), Diagnostic> {
        let start = self.pos;
        let b = self.bytes[self.pos];
        let next = self.peek_at(1);
        let next2 = self.peek_at(2);

        let (kind, len) = match (b, next, next2) {
            (b'.', Some(b'.'), Some(b'=')) => (TokenKind::DotDotEq, 3),
            (b'.', Some(b'.'), _) => (TokenKind::DotDot, 2),
            (b'.', _, _) => (TokenKind::Dot, 1),
            (b':', Some(b':'), _) => (TokenKind::DoubleColon, 2),
            (b':', _, _) => (TokenKind::Colon, 1),
            (b'-', Some(b'>'), _) => (TokenKind::Arrow, 2),
            (b'-', Some(b'='), _) => (TokenKind::MinusEq, 2),
            (b'-', _, _) => (TokenKind::Minus, 1),
            (b'=', Some(b'>'), _) => (TokenKind::FatArrow, 2),
            (b'=', Some(b'='), _) => (TokenKind::EqEq, 2),
            (b'=', _, _) => (TokenKind::Eq, 1),
            (b'!', Some(b'='), _) => (TokenKind::BangEq, 2),
            (b'!', _, _) => (TokenKind::Bang, 1),
            (b'<', Some(b'<'), _) => (TokenKind::Shl, 2),
            (b'<', Some(b'='), _) => (TokenKind::LtEq, 2),
            (b'<', _, _) => (TokenKind::Lt, 1),
            (b'>', Some(b'>'), _) => (TokenKind::Shr, 2),
            (b'>', Some(b'='), _) => (TokenKind::GtEq, 2),
            (b'>', _, _) => (TokenKind::Gt, 1),
            (b'+', Some(b'='), _) => (TokenKind::PlusEq, 2),
            (b'+', _, _) => (TokenKind::Plus, 1),
            (b'*', Some(b'*'), _) => (TokenKind::StarStar, 2),
            (b'*', Some(b'='), _) => (TokenKind::StarEq, 2),
            (b'*', _, _) => (TokenKind::Star, 1),
            (b'/', Some(b'/'), _) => (TokenKind::SlashSlash, 2),
            (b'/', Some(b'='), _) => (TokenKind::SlashEq, 2),
            (b'/', _, _) => (TokenKind::Slash, 1),
            (b'%', Some(b'='), _) => (TokenKind::PercentEq, 2),
            (b'%', _, _) => (TokenKind::Percent, 1),
            (b'&', _, _) => (TokenKind::Amp, 1),
            (b'|', _, _) => (TokenKind::Pipe, 1),
            (b'^', _, _) => (TokenKind::Caret, 1),
            (b'~', _, _) => (TokenKind::Tilde, 1),
            (b',', _, _) => (TokenKind::Comma, 1),
            (b';', _, _) => (TokenKind::Semicolon, 1),
            (b'?', _, _) => (TokenKind::Question, 1),
            (b'@', _, _) => (TokenKind::At, 1),
            (b'(', _, _) => {
                self.paren_depth += 1;
                (TokenKind::LParen, 1)
            }
            (b')', _, _) => {
                self.paren_depth = self.paren_depth.saturating_sub(1);
                (TokenKind::RParen, 1)
            }
            (b'[', _, _) => {
                self.paren_depth += 1;
                (TokenKind::LBracket, 1)
            }
            (b']', _, _) => {
                self.paren_depth = self.paren_depth.saturating_sub(1);
                (TokenKind::RBracket, 1)
            }
            (b'{', _, _) => {
                self.paren_depth += 1;
                (TokenKind::LBrace, 1)
            }
            (b'}', _, _) => {
                self.paren_depth = self.paren_depth.saturating_sub(1);
                (TokenKind::RBrace, 1)
            }
            _ => {
                return Err(Diagnostic::error(
                    "LEX005",
                    format!("unexpected character '{}'", b as char),
                    Span::new(self.file_id, start, start + 1),
                ));
            }
        };
        self.pos += len;
        self.emit(kind, start, self.pos);
        Ok(())
    }
}
