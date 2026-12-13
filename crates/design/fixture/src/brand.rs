//! The app's theme. Every colour and size the app draws comes from here.

/// Install the app's theme: idea-ui's light theme.
pub fn install() {
    idea_ui::install_idea_theme(idea_ui::light_theme());
}
