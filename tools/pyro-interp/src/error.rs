use std::fmt;

/// Source position with 1-based line and column numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub line: usize,
    pub col: usize,
}

impl Span {
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// Python exception / diagnostic categories supported by pyro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    SyntaxError,
    IndentationError,
    NameError,
    TypeError,
    ValueError,
    ZeroDivisionError,
    IndexError,
    KeyError,
    AttributeError,
    ImportError,
    RuntimeError,
}

impl ErrorKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            ErrorKind::SyntaxError => "SyntaxError",
            ErrorKind::IndentationError => "IndentationError",
            ErrorKind::NameError => "NameError",
            ErrorKind::TypeError => "TypeError",
            ErrorKind::ValueError => "ValueError",
            ErrorKind::ZeroDivisionError => "ZeroDivisionError",
            ErrorKind::IndexError => "IndexError",
            ErrorKind::KeyError => "KeyError",
            ErrorKind::AttributeError => "AttributeError",
            ErrorKind::ImportError => "ImportError",
            ErrorKind::RuntimeError => "RuntimeError",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "SyntaxError" => Some(ErrorKind::SyntaxError),
            "IndentationError" => Some(ErrorKind::IndentationError),
            "NameError" => Some(ErrorKind::NameError),
            "TypeError" => Some(ErrorKind::TypeError),
            "ValueError" => Some(ErrorKind::ValueError),
            "ZeroDivisionError" => Some(ErrorKind::ZeroDivisionError),
            "IndexError" => Some(ErrorKind::IndexError),
            "KeyError" => Some(ErrorKind::KeyError),
            "AttributeError" => Some(ErrorKind::AttributeError),
            "ImportError" => Some(ErrorKind::ImportError),
            "RuntimeError" => Some(ErrorKind::RuntimeError),
            _ => None,
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Structured error returned by the lexer, parser, compiler, and VM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyroError {
    pub kind: ErrorKind,
    pub message: String,
    pub span: Span,
}

impl PyroError {
    pub fn new(kind: ErrorKind, message: impl Into<String>, span: Span) -> Self {
        Self {
            kind,
            message: message.into(),
            span,
        }
    }

    pub fn syntax(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::SyntaxError, message, span)
    }

    pub fn indentation(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::IndentationError, message, span)
    }

    pub fn name(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::NameError, message, span)
    }

    pub fn type_err(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::TypeError, message, span)
    }

    pub fn value_err(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::ValueError, message, span)
    }

    pub fn zero_div(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::ZeroDivisionError, message, span)
    }

    pub fn index_err(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::IndexError, message, span)
    }

    pub fn key_err(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::KeyError, message, span)
    }

    pub fn attr_err(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::AttributeError, message, span)
    }

    pub fn import_err(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::ImportError, message, span)
    }

    pub fn runtime(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorKind::RuntimeError, message, span)
    }
}

impl fmt::Display for PyroError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.span.line > 0 {
            write!(
                f,
                "{}: {} (line {}, column {})",
                self.kind, self.message, self.span.line, self.span.col
            )
        } else {
            write!(f, "{}: {}", self.kind, self.message)
        }
    }
}

impl std::error::Error for PyroError {}

pub type PyroResult<T> = Result<T, PyroError>;
