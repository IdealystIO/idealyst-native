//! T-15 with idea-theme's own tone type: a `ToneRef` is a `ToneKey`, so a
//! sheet over a `#[derive(Tokens)]` tone group names a built-in tone's
//! token and an app tone's (declared with `tone!`) by the tone's key.

use idea_theme::extensible::{tone, ToneRef};
use idea_theme::{color_token, tone};
use runtime_core::{Color, Tokens};
use runtime_vocabulary::tokens::ToneGroup;

tone! {
    Hype using self, _theme {
        key = "hype",
        fill_bg = color_token!("hype-fill", "#ff00aa"),
        fill_fg = color_token!("hype-fill-fg", "#ffffff"),
        soft_bg = color_token!("hype-soft", "#ffe0f4"),
        soft_fg = color_token!("hype-soft-fg", "#660044"),
        stroke_color = color_token!("hype-stroke", "#ff00aa"),
        stroke_fg = color_token!("hype-stroke-fg", "#ff00aa"),
        ghost_fg = color_token!("hype-ghost-fg", "#ff00aa"),
        disabled = color_token!("hype-disabled", "#999999"),
        focus_ring = color_token!("hype-focus", "#ff00aa"),
    }
}

#[derive(Tokens, Clone)]
pub struct Intent {
    pub solid_bg: Color,
    pub solid_fg: Color,
}

#[derive(Tokens, Clone)]
#[tokens(default = base)]
pub struct Theme {
    #[tokens(tones)]
    pub intent: ToneGroup<Intent>,
}

fn base() -> Theme {
    Theme {
        intent: ToneGroup::new().tone("primary", Intent { solid_bg: "#3355ff".into(), solid_fg: "#ffffff".into() }),
    }
}

#[test]
fn a_tone_ref_keys_the_tone_group_accessor() {
    let t = Theme::tokens();
    let primary: ToneRef = tone::Primary.into();
    assert_eq!(t.intent(&primary).solid_bg().name(), Some("intent-primary-solid-bg"));
    let hype: ToneRef = Hype.into();
    assert_eq!(t.intent(&hype).solid_fg().name(), Some("intent-hype-solid-fg"), "an app tone's registered key");
}
