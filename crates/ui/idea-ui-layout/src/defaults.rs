//! [`LayoutDefaults`] — the choices an app makes once for the whole kit
//! that are not theme tokens (a [`LayoutTheme`](crate::LayoutTheme) holds
//! measures): which form a component takes where the app could write
//! only the same thing on every screen.

use std::cell::Cell;

use runtime_core::IdealystSchema;

/// How a phone's [`PageHeader`](crate::PageHeader) draws the screen's
/// primary as its glyph (rule `header-actions`). Both forms are an
/// [`IconButtonSize::Md`](idea_ui::IconButtonSize) button in the
/// primary's tone (`tone::Primary` unless the action sets one), so the
/// tap area is the same. A primary with no icon keeps its labelled button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, IdealystSchema)]
pub enum PhonePrimary {
    /// A filled icon button.
    #[default]
    Filled,
    /// The glyph with no fill (`variant::Ghost`), its tone telling it
    /// apart from the neutral glyphs beside it.
    Bare,
}

/// The kit-wide choices, installed once at boot with
/// [`install_layout_defaults`]. A component's own prop, where it has one,
/// wins over these.
///
/// ```
/// use idea_ui_layout::{install_layout_defaults, LayoutDefaults, PhonePrimary};
///
/// install_layout_defaults(LayoutDefaults { phone_primary: PhonePrimary::Bare });
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutDefaults {
    /// The form of a phone header's primary.
    /// [`PageHeader`](crate::PageHeader)'s `phone_primary` overrides it for
    /// one header.
    pub phone_primary: PhonePrimary,
}

thread_local! {
    // Thread-wide like the installed labels and theme: the app installs one
    // set at boot, before any world mounts.
    static INSTALLED: Cell<LayoutDefaults> = const {
        Cell::new(LayoutDefaults { phone_primary: PhonePrimary::Filled })
    };
}

/// Make `defaults` what every component of this crate built from now on
/// takes. Call it at boot, before mounting: a mounted component keeps what
/// it was built with.
pub fn install_layout_defaults(defaults: LayoutDefaults) {
    INSTALLED.with(|c| c.set(defaults));
}

/// The installed defaults, or [`LayoutDefaults::default`] when the app
/// installed none.
pub fn layout_defaults() -> LayoutDefaults {
    INSTALLED.with(Cell::get)
}
