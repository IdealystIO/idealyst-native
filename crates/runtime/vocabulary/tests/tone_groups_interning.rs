//! Tone token names are interned once per distinct name: re-installing a
//! theme and switching themes back and forth interns nothing new, so a
//! theme toggle never leaks. Its own test binary because the interner is
//! process-wide: a parallel test interning its own names would move the
//! count this one pins.

use runtime_macros::Tokens;
use runtime_vocabulary::glue::{Color, Tokens};
use runtime_vocabulary::tokens::ToneGroup;
use runtime_world::World;

#[derive(Tokens, Clone)]
pub struct Intent {
    pub solid_bg: Color,
    pub soft_bg: Color,
}

#[derive(Tokens, Clone)]
#[tokens(default = light)]
pub struct Theme {
    #[tokens(tones)]
    pub intent: ToneGroup<Intent>,
}

fn intent(v: &str) -> Intent {
    Intent { solid_bg: v.into(), soft_bg: v.into() }
}

fn light() -> Theme {
    Theme { intent: ToneGroup::new().tone("primary", intent("#000000")) }
}

fn branded() -> Theme {
    light().with(|t| t.intent.set("brand", intent("#7a3cff")))
}

#[test]
fn switching_themes_interns_no_new_names() {
    let world = World::new();
    world.enter(|| Theme::install(branded()));
    world.enter(|| Theme::set(light()));
    world.flush();
    let _ = Theme::tokens().intent("brand").solid_bg();
    let before = runtime_vocabulary::tokens::__interned_count();
    assert!(before >= 4, "the four brand/primary names are interned: {before}");
    for _ in 0..20 {
        world.enter(|| Theme::set(branded()));
        world.enter(|| Theme::set(light()));
        world.enter(|| Theme::install(branded()));
        let _ = branded().palette("light", None);
        let _ = Theme::tokens().intent("brand").soft_bg();
    }
    world.flush();
    assert_eq!(runtime_vocabulary::tokens::__interned_count(), before);
}
