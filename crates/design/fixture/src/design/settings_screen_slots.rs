//! The hand-written half of `SettingsScreen` (`design/settings.screen.json`).
//! design-mcp wrote this file once; it is yours from now on. The
//! generated module calls each function here, and rustc names any
//! that is missing or mistyped.

use idea_ui::{Typography, TypographyKind};
use runtime_core::{component, rx, ui, Element, Signal};

/// `SettingsScreen`'s state, as the generated module makes it.
#[derive(Clone, Copy)]
pub struct State {
    pub display_name: Signal<String>,
    pub email: Signal<String>,
    pub product_updates: Signal<bool>,
    pub weekly_digest: Signal<bool>,
    pub confirm_delete: Signal<bool>,
}

/// Derived `name_error`: a display name can't be blank.
pub fn name_error(state: &State) -> Option<String> {
    state.display_name.get().trim().is_empty().then(|| "Enter a display name.".to_string())
}

/// Handler `save`: this fixture has no server, so saving trims the name.
pub fn save_profile(state: &State) {
    let trimmed = state.display_name.get().trim().to_string();
    state.display_name.set(trimmed);
}

/// Handler `delete`: closes the dialog (a real app would call its server).
pub fn delete_workspace(state: &State) {
    state.confirm_delete.set(false);
}

/// Handler `digest_changed`: the weekly digest is a digest of product
/// updates, so turning it on turns them on too.
pub fn digest_changed(state: &State, arg0: bool) {
    if arg0 {
        state.product_updates.set(true);
    }
}

/// The `n1` node: how teammates see the display name, as it is typed.
#[component]
pub fn NameNote(#[prop(required)] state: State) -> Element {
    ui! {
        Typography(
            content = rx!(format!("Teammates see you as {}.", state.display_name.get().trim())),
            kind = TypographyKind::Caption,
        )
    }
}
