//! The macros whose output names the runtime crates by path outside a
//! `ui!`: the derives, `#[host_fn]`, `#[robot_fn]` and the catalog macros.
//! Each compiles here only if that output resolves through `idealyst`.
//! The catalog macros emit nothing without the `catalog` feature, so the
//! lib is also checked with `--features idealyst/dev`, as
//! `idealyst dev --web` builds an app (see Cargo.toml).

use idealyst::{doc_scope, host_fn, idealyst_tool, recipe, robot_fn, theme, IdealystSchema, Key, Length, Remote, Tokens};

/// An app's own theme tokens.
#[derive(Tokens, Clone, Debug, PartialEq)]
#[tokens(default = Spacing::standard, prefix = "facade")]
pub struct Spacing {
    /// The gap between rows.
    pub gap: Length,
}

impl Spacing {
    /// The default spacing.
    #[theme(name = "facade", mode = "standard")]
    pub fn standard() -> Self {
        Self { gap: 8.0.into() }
    }
}

/// A sort key for a keyed list.
#[derive(Clone, Debug, Key)]
pub struct SortKey {
    pub dept: u16,
    pub name: String,
}

/// A value that crosses to remote code.
#[derive(Copy, Clone, Debug, PartialEq, Eq, IdealystSchema, Remote)]
pub enum Priority {
    /// Can wait.
    Low,
    /// Now.
    High,
}

/// A props-like struct the catalog documents.
#[derive(Clone, Debug, IdealystSchema)]
pub struct Settings {
    /// Rows per page.
    pub page_size: u32,
}

/// A function remote code calls on the app.
#[host_fn]
pub fn label_length(label: String) -> u64 {
    label.len() as u64
}

/// A function the Robot calls.
#[robot_fn(name = "facade.double")]
pub fn double(n: u32) -> u32 {
    n * 2
}

/// A tool the MCP lists.
#[idealyst_tool]
pub fn shout(text: &str) -> String {
    text.to_uppercase()
}

doc_scope! { Facade = "Facade-only app" }

recipe!(
    Badge,
    /// A badge with a label.
    pub fn badge_recipe() -> idealyst::Element {
        use idealyst::ui;
        ui! {
            text { "badge" }
        }
    }
);
