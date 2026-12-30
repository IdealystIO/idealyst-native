//! The design model: one screen or component as typed data in idealyst's
//! own vocabulary (`docs/proposals/design-mcp.md`).
//!
//! An agent (or, later, a visual builder) edits a model with [`ops`]; the
//! model is checked against the project's [`Vocabulary`] (served by the
//! preview host from its catalog) by [`check`], previewed by the host and
//! turned into `#[component]` + `ui!` code by `design-codegen`.
//!
//! - [`Model`] and [`Node`]: the file. Nodes have stable ids and are a
//!   catalog component (`c`), `if`, `for` or a `code` slot; layouts take
//!   content as named `regions`.
//! - [`Value`]: the closed set of prop values. No raw colours, lengths or
//!   styles exist in it.
//! - [`check()`]: validation layers 1–3 (schema, bindings, theme); errors
//!   block generation.
//!
//! [`v3`] is format 3, declarative components and screens built from
//! the framework's primitives and checked against `design-manifest`
//! (`docs/specs/3868-design-primitives.md` §5), with the token sets and
//! themes they read (§4). It sits beside format 2
//! until the format-3 interpreter replaces it.
//!
//! Data only (serde): the crate builds for wasm32.

/// Lowercase tags with checked props in the primitives palette.
pub const PRIMITIVES: &[&str] = &["view", "scroll_view", "text", "image", "icon"];

pub mod app;
pub mod check;
pub mod lower;
pub mod migrate;
pub mod model;
mod names;
pub mod ops;
pub mod scaffold;
pub mod spell;
pub mod stock;
pub mod v3;
pub mod value;
pub mod vocab;

pub use check::{check, has_errors, outside_kit, Diagnostic, Severity};
pub use names::snake_case;
pub use model::{Action, Derived, HandlerDecl, Model, ModelKind, Node, NodeKind, StateDecl, FORMAT};
pub use ops::{apply, op_example, op_parse_error, Op};
pub use scaffold::{scaffold, Layout};
pub use value::Value;
pub use vocab::{Binding, ComponentSpec, Control, ControlValue, FieldSpec, Tier, Vocabulary};
