//! Compiler diagnostics and error rendering for `.syathir` Schema DSL.
//!
//! Provides rustc-grade diagnostics with stable error codes (e.g. `E0203`),
//! source code pointers, multi-span labels, notes, and actionable help suggestions.

use super::ast::Span;
use std::fmt;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticLabel {
    pub span: Span,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub primary_span: Option<Span>,
    pub labels: Vec<DiagnosticLabel>,
    pub file: Option<String>,
    pub notes: Vec<String>,
    pub help: Option<String>,
}

pub type DiagnosticResult<T> = Result<T, Box<Diagnostic>>;

impl Diagnostic {
    pub fn error(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            severity: Severity::Error,
            code,
            message: message.into(),
            primary_span: Some(span),
            labels: Vec::new(),
            file: None,
            notes: Vec::new(),
            help: None,
        }
    }

    pub fn with_file(mut self, file: impl Into<String>) -> Self {
        self.file = Some(file.into());
        self
    }

    pub fn with_label(mut self, span: Span, message: impl Into<String>) -> Self {
        self.labels.push(DiagnosticLabel {
            span,
            message: message.into(),
        });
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

    pub fn boxed(self) -> Box<Self> {
        Box::new(self)
    }

    /// Render rustc-grade visual diagnostic snippet with primary span, labels, notes, and help.
    pub fn render(&self, source: &str) -> String {
        let file_name = self.file.as_deref().unwrap_or("schema.syathir");
        let level_name = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };

        let mut out = format!("{level_name}[{}]: {}\n", self.code, self.message);

        let Some(span) = self.primary_span else {
            for note in &self.notes {
                out.push_str(&format!("  = note: {note}\n"));
            }
            if let Some(help) = &self.help {
                out.push_str(&format!("  = help: {help}\n"));
            }
            return out;
        };

        let line_idx = span.start.line;
        let col_idx = span.start.column;

        out.push_str(&format!(" --> {file_name}:{line_idx}:{col_idx}\n"));
        out.push_str("  |\n");

        let lines: Vec<&str> = source.lines().collect();

        // Render primary span line
        if line_idx > 0 && line_idx <= lines.len() {
            let code_line = lines[line_idx - 1];
            out.push_str(&format!("{line_idx:3} | {code_line}\n"));

            let indent = col_idx.saturating_sub(1);
            let underline_len = if span.end.line == span.start.line && span.end.column > span.start.column {
                span.end.column - span.start.column
            } else {
                1
            };

            let underline = "^".repeat(underline_len.max(1));
            let primary_label = self.labels.iter().find(|l| l.span == span);
            if let Some(lbl) = primary_label {
                out.push_str(&format!("    | {:indent$}{underline} {}\n", "", lbl.message));
            } else {
                out.push_str(&format!("    | {:indent$}{underline}\n", ""));
            }
        } else {
            out.push_str("    |\n");
        }

        // Render secondary labels if they are on different lines
        for label in &self.labels {
            if Some(label.span) == self.primary_span {
                continue;
            }
            let l_idx = label.span.start.line;
            let c_idx = label.span.start.column;
            if l_idx > 0 && l_idx <= lines.len() {
                out.push_str("  |\n");
                let code_line = lines[l_idx - 1];
                out.push_str(&format!("{l_idx:3} | {code_line}\n"));
                let indent = c_idx.saturating_sub(1);
                let u_len = if label.span.end.line == label.span.start.line && label.span.end.column > label.span.start.column {
                    label.span.end.column - label.span.start.column
                } else {
                    1
                };
                let underline = "-".repeat(u_len.max(1));
                out.push_str(&format!("    | {:indent$}{underline} {}\n", "", label.message));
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

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level_str = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        if let Some(span) = self.primary_span {
            write!(
                f,
                "{}[{}]: {}:{}: {}",
                level_str,
                self.code,
                span.start.line,
                span.start.column,
                self.message
            )
        } else {
            write!(f, "{}[{}]: {}", level_str, self.code, self.message)
        }
    }
}

impl std::error::Error for Diagnostic {}
