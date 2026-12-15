//! Sheets a model can reference by name.
use idea_ui::IdeaThemeRef;
use runtime_core::stylesheet;

stylesheet! {
    pub ProjectTile<IdeaThemeRef> {
        base(t) {
            background: t.color.surface(),
            padding: t.spacing.md(),
            gap: t.spacing.sm(),
        }
    }
}

stylesheet! {
    pub ProjectTitle<IdeaThemeRef> {
        base(t) {
            color: t.color.text(),
        }
    }
}
