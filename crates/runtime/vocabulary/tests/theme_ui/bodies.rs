// A `#[theme]` fn's body is `let`s and the token set.
use runtime_macros::{theme, Tokens};
use runtime_vocabulary::glue::Color;

#[derive(Tokens, Clone)]
#[tokens(default = acme)]
pub struct Acme {
    pub ink: Color,
}

#[theme(name = "acme", mode = "light", scheme = "light")]
pub fn acme() -> Acme {
    println!("a statement");
    Acme { ink: "#111111".into() }
}

#[theme(name = "acme", mode = "dark", scheme = "dark")]
pub fn acme_dark() -> Acme {
    acme().with(|t| t.ink = "#EEEEEE".into())
}

#[theme(name = "acme", mode = "dim")]
pub fn acme_dim() -> Acme {
    if cfg!(debug_assertions) { acme() } else { acme_dark() }
}

#[theme(name = "acme", mode = "early")]
pub fn acme_early() -> Acme {
    return acme();
}

fn main() {}
