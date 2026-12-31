// What a formula can't hold.
use runtime_macros::{derived, Tokens};
use runtime_vocabulary::glue::Color;
use runtime_vocabulary::tokens::Derived;

#[derive(Tokens, Clone)]
#[tokens(computed(faint: Color = "fade(self.a, 50%)"))]
pub struct Shades {
    pub a: Derived<Color>,
}

fn main() {
    let _: Derived<Color> = derived!(saturate(color.border, 10%));
    let _: Derived<Color> = derived!(mix(color.border, black));
    let _: Derived<Color> = derived!(darken(color.border, 10));
    let _: Derived<Color> = derived!(darken(color.border, 101%));
    let _: Derived<Color> = derived!(alpha("rgba(0, 0, 0, 1)", 10%));
    let _: Derived<Color> = derived!(color.border + 1);
}
