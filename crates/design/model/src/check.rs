//! The findings every check reports.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Won't generate.
    Error,
    /// A house rule; generates anyway.
    Warning,
}

/// One finding about a design file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: Severity,
    /// A stable slug (`unknown-prop`, `theme-only`).
    pub code: String,
    /// The node it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// The prop, region or entry it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub message: String,
}

impl Diagnostic {
    pub fn error(code: &str, node: Option<&str>, at: Option<&str>, message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Error,
            code: code.into(),
            node: node.map(str::to_string),
            at: at.map(str::to_string),
            message: message.into(),
        }
    }

    pub fn warning(code: &str, node: Option<&str>, at: Option<&str>, message: impl Into<String>) -> Self {
        Diagnostic { severity: Severity::Warning, ..Diagnostic::error(code, node, at, message) }
    }
}

/// Whether `diagnostics` hold an error.
pub fn has_errors(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(|d| d.severity == Severity::Error)
}
