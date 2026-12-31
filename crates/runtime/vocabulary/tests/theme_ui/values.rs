// Every value §9.7 leaves out, each refused where it is written. A
// `#[tokens(skip)]` field isn't a token and may hold any of them.
use runtime_macros::{theme, Tokens};
use runtime_vocabulary::glue::{Color, Length};
use runtime_vocabulary::tokens::ToneGroup;

#[derive(Tokens, Clone)]
#[tokens(default = acme)]
pub struct Acme {
    pub color: Colors,
    pub space: Space,
    pub chosen: Color,
    #[tokens(tones)]
    pub intent: ToneGroup<Tone>,
    #[tokens(skip)]
    pub label: String,
}

#[derive(Tokens, Clone)]
pub struct Colors {
    pub chosen: Color,
    pub matched: Color,
    pub formatted: Color,
    pub built: Color,
    pub indexed: Color,
    pub closed: Color,
}

#[derive(Tokens, Clone)]
pub struct Space {
    pub sum: Length,
    pub cast: Length,
    pub vw: Length,
}

#[derive(Tokens, Clone)]
pub struct Tone {
    pub bg: Color,
}

const RAMP: [&str; 1] = ["#111111"];

#[theme(name = "acme", mode = "light", scheme = "light")]
pub fn acme() -> Acme {
    Acme {
        color: Colors {
            chosen: if RAMP.len() == 1 { "#111111" } else { "#222222" }.into(),
            matched: match RAMP.len() { _ => "#111111" }.into(),
            formatted: format!("#{}", 111111).into(),
            built: "#111111".to_uppercase().into(),
            indexed: RAMP[0].into(),
            closed: (|| "#111111")().into(),
        },
        space: Space {
            sum: (4.0 * 3.0).into(),
            cast: (4 as f32).into(),
            vw: Length::Vw(10.0),
        },
        chosen: { let mut c = "#111111"; c = "#222222"; c }.into(),
        intent: ToneGroup::new()
            .tone(&"primary".to_lowercase(), Tone { bg: "#336699".into() }),
        label: format!("{}{}", "ac", if true { "me" } else { "" }),
    }
}

fn main() {}
