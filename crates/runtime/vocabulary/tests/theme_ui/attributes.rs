// The attribute's arguments, and the fn it goes on.
use runtime_macros::{theme, Tokens};
use runtime_vocabulary::glue::Color;

#[derive(Tokens, Clone)]
#[tokens(default = acme)]
pub struct Acme {
    pub ink: Color,
}

pub fn acme() -> Acme {
    Acme { ink: "#111111".into() }
}

#[theme(name = "acme")]
pub fn no_mode() -> Acme {
    acme()
}

#[theme(name = "acme", mode = "light", scheme = "bright")]
pub fn no_such_scheme() -> Acme {
    acme()
}

#[theme(name = "Acme Corp", mode = "light")]
pub fn a_name_is_a_key() -> Acme {
    acme()
}

#[theme(name = "acme", mode = "light", palette = "blue")]
pub fn no_such_argument() -> Acme {
    acme()
}

#[theme(name = "acme", mode = "light")]
pub fn an_argument(ink: Color) -> Acme {
    Acme { ink }
}

#[theme(name = "acme", mode = "light")]
pub fn nothing_returned() {}

fn main() {}
