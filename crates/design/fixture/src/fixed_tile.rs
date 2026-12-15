//! Deliberately off-theme fixture for the strict theme check.
use idea_ui::IdeaThemeRef;
use runtime_core::{stylesheet, Length};

stylesheet! {
    pub FixedTile<IdeaThemeRef> {
        base(_t) {
            padding: Length::Px(13.0),
        }
    }
}
