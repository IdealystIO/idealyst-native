//! The studio's theme surfaces (spec 3868 UI-10, UI-11): the settings
//! pane's **Theme** tab, and the page a token or theme file opens. WP-ST4
//! draws their values here.

use idea_ui::{Typography, TypographyKind};
use idea_ui_layout::StateMessage;
use runtime_core::{component, ui, Element};

use crate::shell::Studio;

/// The settings pane's Theme tab.
#[component]
pub(crate) fn ThemeTab(#[prop(required, static)] s: Studio) -> Element {
    ui! {
        view(test_id = "studio-theme-tab") {
            Typography(content = s.labels.get().theme_tab_pending, kind = TypographyKind::Caption, muted = true)
        }
    }
}

/// A token or theme file's page.
#[component]
pub(crate) fn ThemeFilePage(#[prop(required, static)] s: Studio) -> Element {
    let title = runtime_core::rx!(s.open_name());
    ui! {
        // idealyst-lint-disable-next-line prefer-list-states -- the stage holds a page, not a list's rows
        StateMessage(title = title, body = Some(s.labels.get().theme_file_pending), test_id = "studio-theme-file")
    }
}
