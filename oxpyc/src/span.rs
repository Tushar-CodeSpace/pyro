use std::path::PathBuf;

/// Byte-offset span inside an indexed source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub file_id: usize,
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(file_id: usize, start: usize, end: usize) -> Self {
        Self {
            file_id,
            start,
            end,
        }
    }

    pub fn merge(self, other: Span) -> Span {
        if self.file_id != other.file_id {
            return self;
        }
        Span {
            file_id: self.file_id,
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }

    pub fn dummy() -> Self {
        Self {
            file_id: 0,
            start: 0,
            end: 0,
        }
    }
}

/// 1-based line and column coordinate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineCol {
    pub line: usize,
    pub col: usize,
}

/// Indexed source file storing precomputed line start byte offsets.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: PathBuf,
    pub content: String,
    line_starts: Vec<usize>,
}

impl SourceFile {
    pub fn new(path: PathBuf, content: String) -> Self {
        let mut line_starts = vec![0];
        for (idx, byte) in content.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(idx + 1);
            }
        }
        Self {
            path,
            content,
            line_starts,
        }
    }

    pub fn line_col(&self, offset: usize) -> LineCol {
        let clamped = offset.min(self.content.len());
        let idx = match self.line_starts.binary_search(&clamped) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let line_start = self.line_starts[idx];
        let col = self.content[line_start..clamped].chars().count() + 1;
        LineCol {
            line: idx + 1,
            col,
        }
    }

    pub fn line_text(&self, line_1based: usize) -> &str {
        if line_1based == 0 || line_1based > self.line_starts.len() {
            return "";
        }
        let start = self.line_starts[line_1based - 1];
        let end = if line_1based < self.line_starts.len() {
            self.line_starts[line_1based].saturating_sub(1)
        } else {
            self.content.len()
        };
        let slice = self.content.get(start..end).unwrap_or("");
        slice.strip_suffix('\r').unwrap_or(slice)
    }

    #[allow(dead_code)]
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }
}

/// Registry of loaded `.oxp` source files.
#[derive(Debug, Clone, Default)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn new() -> Self {
        Self { files: Vec::new() }
    }

    pub fn add_file(&mut self, path: PathBuf, content: String) -> usize {
        let id = self.files.len();
        self.files.push(SourceFile::new(path, content));
        id
    }

    pub fn file(&self, file_id: usize) -> Option<&SourceFile> {
        self.files.get(file_id)
    }

    #[allow(dead_code)]
    pub fn span_start(&self, span: Span) -> Option<LineCol> {
        self.file(span.file_id).map(|f| f.line_col(span.start))
    }

    #[allow(dead_code)]
    pub fn span_end(&self, span: Span) -> Option<LineCol> {
        self.file(span.file_id).map(|f| f.line_col(span.end))
    }

    #[allow(dead_code)]
    pub fn format_span(&self, span: Span) -> String {
        if let Some(file) = self.file(span.file_id) {
            let lc = file.line_col(span.start);
            format!("{}:{}:{}", file.path.display(), lc.line, lc.col)
        } else {
            "<unknown>:1:1".to_string()
        }
    }
}

/// Mapping entry from a 1-based generated Rust line to an `.oxp` span.
#[derive(Debug, Clone, Copy)]
pub struct LineMapping {
    pub rust_line: usize,
    pub oxp_span: Span,
}

/// Line-level source map between generated Rust and original `.oxp` files.
#[derive(Debug, Clone, Default)]
pub struct CodegenLineMap {
    entries: Vec<LineMapping>,
}

impl CodegenLineMap {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn record(&mut self, rust_line: usize, oxp_span: Span) {
        if let Some(last) = self.entries.last_mut()
            && last.rust_line == rust_line
        {
            last.oxp_span = oxp_span;
            return;
        }
        self.entries.push(LineMapping {
            rust_line,
            oxp_span,
        });
    }

    /// Look up the closest `.oxp` span for a 1-based generated Rust line.
    pub fn lookup(&self, rust_line: usize) -> Option<Span> {
        if self.entries.is_empty() {
            return None;
        }
        match self
            .entries
            .binary_search_by_key(&rust_line, |entry| entry.rust_line)
        {
            Ok(idx) => Some(self.entries[idx].oxp_span),
            Err(0) => Some(self.entries[0].oxp_span),
            Err(idx) => Some(self.entries[idx - 1].oxp_span),
        }
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: Option<String>,
    pub message: String,
    pub span: Option<Span>,
    pub label: Option<String>,
    pub notes: Vec<String>,
    pub help: Option<String>,
}

impl Diagnostic {
    pub fn error(code: impl Into<String>, message: impl Into<String>, span: Span) -> Self {
        Self {
            severity: Severity::Error,
            code: Some(code.into()),
            message: message.into(),
            span: Some(span),
            label: None,
            notes: Vec::new(),
            help: None,
        }
    }

    #[allow(dead_code)]
    pub fn warning(code: impl Into<String>, message: impl Into<String>, span: Span) -> Self {
        Self {
            severity: Severity::Warning,
            code: Some(code.into()),
            message: message.into(),
            span: Some(span),
            label: None,
            notes: Vec::new(),
            help: None,
        }
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn render(&self, source_map: &SourceMap) -> String {
        let mut out = String::new();
        let sev = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        match &self.code {
            Some(code) => out.push_str(&format!("{sev}[{code}]: {}\n", self.message)),
            None => out.push_str(&format!("{sev}: {}\n", self.message)),
        }

        if let Some(span) = self.span
            && let Some(file) = source_map.file(span.file_id)
        {
            let start = file.line_col(span.start);
            let end = file.line_col(span.end);
            let line_num = start.line;
            let gutter_width = line_num.to_string().len();

            out.push_str(&format!(
                "{:>width$}--> {}:{}:{}\n",
                "",
                file.path.display(),
                start.line,
                start.col,
                width = gutter_width
            ));
            out.push_str(&format!("{:>width$} |\n", "", width = gutter_width));
            let line_text = file.line_text(line_num);
            out.push_str(&format!("{line_num} | {line_text}\n"));

            let pad = start.col.saturating_sub(1);
            let caret_len = if start.line == end.line && end.col > start.col {
                end.col - start.col
            } else {
                1
            };
            let carets = "^".repeat(caret_len.max(1));
            let label = self.label.as_deref().unwrap_or("");
            if label.is_empty() {
                out.push_str(&format!(
                    "{:>width$} | {}{carets}\n",
                    "",
                    " ".repeat(pad),
                    width = gutter_width
                ));
            } else {
                out.push_str(&format!(
                    "{:>width$} | {}{carets} {label}\n",
                    "",
                    " ".repeat(pad),
                    width = gutter_width
                ));
            }
        }

        for note in &self.notes {
            out.push_str(&format!("  = note: {note}\n"));
        }
        if let Some(help) = &self.help {
            out.push_str(&format!("  = help: {help}\n"));
        }

        out
    }
}
