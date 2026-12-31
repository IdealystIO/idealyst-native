//! A theme with every formula §4.3 pins, compiled by `tests/formulas.rs` and
//! read by it as a kit's source.

use runtime_core::{derived, theme, Color, Derived, Tokens};

#[derive(Tokens, Clone)]
#[tokens(default = pinned)]
pub struct Pinned {
    pub given: Given,
    pub made: Made,
}

#[derive(Tokens, Clone)]
pub struct Given {
    pub blue: Color,
    pub white: Color,
    pub scrim: Color,
    /// Translucent, in each spelling a colour has.
    pub tint: Color,
    pub half: Color,
}

#[derive(Tokens, Clone)]
pub struct Made {
    pub mix: Derived<Color>,
    pub mix_half_up: Derived<Color>,
    pub mix_none: Derived<Color>,
    pub mix_all: Derived<Color>,
    pub mix_alpha: Derived<Color>,
    pub alpha: Derived<Color>,
    pub alpha_rounds: Derived<Color>,
    pub lighten: Derived<Color>,
    pub darken: Derived<Color>,
    pub darken_float_trap: Derived<Color>,
    pub darken_decimals: Derived<Color>,
    pub over_opaque: Derived<Color>,
    pub over_translucent: Derived<Color>,
    pub over_hidden: Derived<Color>,
    pub over_nothing: Derived<Color>,
    pub nested: Derived<Color>,
    pub chained: Derived<Color>,
    pub alone: Derived<Color>,
}

#[theme(name = "pinned", mode = "light", scheme = "light")]
pub fn pinned() -> Pinned {
    Pinned {
        given: Given {
            blue: "#3355FF".into(),
            white: "#fff".into(),
            scrim: "#7F7F8C".into(),
            tint: "rgba(99, 102, 241, 0.16)".into(),
            half: "#40506080".into(),
        },
        made: Made {
            mix: derived!(mix(given.blue, black, 10%)),
            mix_half_up: derived!(mix(black, given.white, 50%)),
            mix_none: derived!(mix(given.blue, white, 0%)),
            mix_all: derived!(mix(given.blue, white, 100%)),
            mix_alpha: derived!(mix(given.tint, given.blue, 25%)),
            alpha: derived!(alpha(given.blue, 50%)),
            alpha_rounds: derived!(alpha(given.half, 12%)),
            lighten: derived!(lighten(given.blue, 20%)),
            darken: derived!(darken(given.blue, 20%)),
            darken_float_trap: derived!(darken(given.white, 10%)),
            darken_decimals: derived!(darken(given.white, 12.5%)),
            over_opaque: derived!(over(alpha(given.scrim, 14.118%), "#EEF2FF")),
            over_translucent: derived!(over(alpha(given.scrim, 23.922%), given.tint)),
            over_hidden: derived!(over(given.blue, given.half)),
            over_nothing: derived!(over(given.half, "#10203000")),
            nested: derived!(mix(over(given.half, given.white), lighten(given.scrim, 33.333%), 50%)),
            chained: derived!(darken(made.nested, 10%)),
            alone: derived!(given.tint),
        },
    }
}

/// The formulas follow what a mode gives.
#[theme(name = "pinned", mode = "dark", scheme = "dark")]
pub fn pinned_dark() -> Pinned {
    let light = pinned();
    Pinned { given: Given { blue: "#88AAFF".into(), white: "#0E0F1180".into(), ..light.given }, ..light }
}
