//! The panels' colours. A terminal has no theme to follow: these are fixed,
//! and each means one thing.

use runtime_core::Color;

/// Secondary text, and the glyph of a box that didn't run.
pub(crate) fn muted() -> Color {
    Color("#8a8f98".into())
}

/// In progress.
pub(crate) fn busy() -> Color {
    Color("#e5b443".into())
}

/// Landed.
pub(crate) fn ok() -> Color {
    Color("#5cbf7c".into())
}

/// Failed.
pub(crate) fn error() -> Color {
    Color("#e5676b".into())
}

/// A glyph on a filled box.
pub(crate) fn on_fill() -> Color {
    Color("#101214".into())
}
