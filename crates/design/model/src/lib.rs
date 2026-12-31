//! The design model: screens, components, apps, token sets and themes as
//! typed data in idealyst's own vocabulary.
//!
//! [`v3`] is the format: declarative definitions built from the framework's
//! primitives and checked against `design-manifest`
//! (`docs/specs/3868-design-primitives.md` §5), with the token sets and
//! themes they read (§4) and their edit operations. design-live's
//! interpreter draws it and `design-codegen` writes it as Rust.
//!
//! [`vocab`] is what a project's catalog offers to a definition: its
//! components, functions and icons, served by the preview host. [`check`]
//! holds the findings every check reports, and [`stock`] the limits and the
//! kit release the preview and the server share.
//!
//! Data and its checks, with no rendering: the crate builds for wasm32.

pub mod app;
pub mod check;
mod names;
pub mod stock;
pub mod v3;
pub mod vocab;

pub use check::{has_errors, Diagnostic, Severity};
pub use names::snake_case;
pub use vocab::{ComponentSpec, Control, ControlValue, FieldSpec, Tier, Vocabulary};
