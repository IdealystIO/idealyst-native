//! LumiTask #75: an app that added its own tone had to depend on
//! `idea-theme` for `register_tone`, which `idea_ui` did not re-export —
//! Lumiboard's custom tone went unregistered and its CTA drew as the base
//! button. `idea_ui` alone defines and registers one now.

use idea_ui::{color_token, register_tone, registered_tones};

idea_ui::tone! {
    Inverse using self, _theme {
        key = "inverse",
        fill_bg = color_token!("inverse-fill", "#ffffff"),
        fill_fg = color_token!("inverse-fill-fg", "#111111"),
        soft_bg = color_token!("inverse-soft", "#f4f4f4"),
        soft_fg = color_token!("inverse-soft-fg", "#111111"),
        stroke_color = color_token!("inverse-stroke", "#ffffff"),
        stroke_fg = color_token!("inverse-stroke-fg", "#ffffff"),
        ghost_fg = color_token!("inverse-ghost-fg", "#ffffff"),
        disabled = color_token!("inverse-disabled", "#999999"),
        focus_ring = color_token!("inverse-focus", "#ffffff"),
    }
}

#[test]
fn regression_an_app_registers_a_tone_through_idea_ui_alone() {
    idea_theme::testing::with_test_world(|| {
        register_tone(Inverse);
        let keys: Vec<&'static str> = registered_tones().iter().map(|t| t.key()).collect();
        assert!(keys.contains(&"inverse"), "{keys:?}");
    });
}
