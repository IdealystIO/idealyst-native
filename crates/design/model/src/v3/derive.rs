//! Derived colour tokens (§4.3): the closed formula language a theme's
//! `derive` uses, and its arithmetic.
//!
//! | Function | Meaning |
//! |---|---|
//! | `mix(a, b, p%)` | `a` mixed with `b`, `p` percent of `b` |
//! | `alpha(a, p%)` | `a` with its alpha set to `p` percent |
//! | `lighten(a, p%)` | `mix(a, white, p%)` |
//! | `darken(a, p%)` | `mix(a, black, p%)` |
//! | `over(top, bottom)` | `top` laid over `bottom`: a straight-alpha source-over composite (D-21) |
//!
//! Arguments are token references (`color-surface`, or dotted
//! `intent.*.solid-bg` inside a tone pattern, `*` standing for the member
//! being derived), colour literals (`#RRGGBB`, `#RRGGBBAA`, `black`,
//! `white`) or a nested call. Nothing else parses: adding a function is a
//! spec change.
//!
//! The arithmetic is [`runtime_shared::srgb8`]'s, which an app's own themes
//! use too. [`super::theme::resolve`] stores each derived value as a
//! `#RRGGBB[AA]` string ([`Srgb8::to_hex`]) and the run time (design-live)
//! installs that string as the token's colour, so the interpreter, the app
//! and the theme check agree to the byte.

use std::fmt;

pub use runtime_shared::srgb8::{Percent, Srgb8};

/// A parsed `derive` formula.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Formula {
    Mix(Box<Formula>, Box<Formula>, Percent),
    Alpha(Box<Formula>, Percent),
    Lighten(Box<Formula>, Percent),
    Darken(Box<Formula>, Percent),
    /// `over(top, bottom)`.
    Over(Box<Formula>, Box<Formula>),
    Color(Srgb8),
    /// A token by its runtime name (`color-surface`).
    Token(String),
    /// A dotted tone token (`intent.*.solid-bg`, `intent.primary.border`);
    /// `member` is `None` for `*`.
    Tone { group: String, member: Option<String>, token: String },
}

/// The functions a formula may call.
pub const FUNCTIONS: &[&str] = &["mix", "alpha", "lighten", "darken", "over"];

impl Formula {
    /// Parse a formula. The error names what is wrong and where.
    pub fn parse(src: &str) -> Result<Formula, String> {
        let mut p = Parser { s: src.as_bytes(), i: 0, src };
        let f = p.expr()?;
        p.ws();
        if p.i != p.s.len() {
            return Err(format!("unexpected `{}` after the formula in `{src}`", &src[p.i..]));
        }
        Ok(f)
    }

    /// Every token this formula reads, as runtime names, with `*` bound to
    /// `member`. A `*` with no member is an error.
    pub fn refs(&self, member: Option<&str>) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        self.walk_refs(member, &mut out)?;
        Ok(out)
    }

    fn walk_refs(&self, member: Option<&str>, out: &mut Vec<String>) -> Result<(), String> {
        match self {
            Formula::Mix(a, b, _) | Formula::Over(a, b) => {
                a.walk_refs(member, out)?;
                b.walk_refs(member, out)
            }
            Formula::Alpha(a, _) | Formula::Lighten(a, _) | Formula::Darken(a, _) => a.walk_refs(member, out),
            Formula::Color(_) => Ok(()),
            Formula::Token(t) => {
                out.push(t.clone());
                Ok(())
            }
            Formula::Tone { group, member: m, token } => {
                let m = match (m, member) {
                    (Some(m), _) => m.as_str(),
                    (None, Some(m)) => m,
                    (None, None) => return Err(format!("`{group}.*.{token}` uses `*` outside a tone pattern")),
                };
                out.push(tone_token(group, m, token));
                Ok(())
            }
        }
    }

    /// The groups a `*` reference names.
    pub fn star_groups(&self) -> Vec<&str> {
        match self {
            Formula::Mix(a, b, _) | Formula::Over(a, b) => {
                let mut v = a.star_groups();
                v.extend(b.star_groups());
                v
            }
            Formula::Alpha(a, _) | Formula::Lighten(a, _) | Formula::Darken(a, _) => a.star_groups(),
            Formula::Tone { group, member: None, .. } => vec![group.as_str()],
            _ => Vec::new(),
        }
    }

    /// Compute the colour, `*` bound to `member`, reading tokens through
    /// `lookup` (runtime name → colour).
    pub fn eval(&self, member: Option<&str>, lookup: &mut dyn FnMut(&str) -> Result<Srgb8, String>) -> Result<Srgb8, String> {
        Ok(match self {
            Formula::Mix(a, b, p) => a.eval(member, lookup)?.mix(b.eval(member, lookup)?, *p),
            Formula::Alpha(a, p) => a.eval(member, lookup)?.alpha(*p),
            Formula::Lighten(a, p) => a.eval(member, lookup)?.lighten(*p),
            Formula::Darken(a, p) => a.eval(member, lookup)?.darken(*p),
            Formula::Over(a, b) => a.eval(member, lookup)?.over(b.eval(member, lookup)?),
            Formula::Color(c) => *c,
            Formula::Token(t) => lookup(t)?,
            Formula::Tone { .. } => {
                let name = self.refs(member)?.pop().expect("a tone ref names one token");
                lookup(&name)?
            }
        })
    }
}

impl fmt::Display for Formula {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Formula::Mix(a, b, p) => write!(f, "mix({a}, {b}, {p})"),
            Formula::Alpha(a, p) => write!(f, "alpha({a}, {p})"),
            Formula::Lighten(a, p) => write!(f, "lighten({a}, {p})"),
            Formula::Darken(a, p) => write!(f, "darken({a}, {p})"),
            Formula::Over(a, b) => write!(f, "over({a}, {b})"),
            Formula::Color(c) if *c == Srgb8::BLACK => f.write_str("black"),
            Formula::Color(c) if *c == Srgb8::WHITE => f.write_str("white"),
            Formula::Color(c) => f.write_str(&c.to_hex()),
            Formula::Token(t) => f.write_str(t),
            Formula::Tone { group, member, token } => write!(f, "{group}.{}.{token}", member.as_deref().unwrap_or("*")),
        }
    }
}

/// A tone token's runtime name: `<group>-<member>-<token>`.
pub fn tone_token(group: &str, member: &str, token: &str) -> String {
    format!("{group}-{member}-{token}")
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    src: &'a str,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        self.ws();
        if self.s.get(self.i) == Some(&c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: u8) -> Result<(), String> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(format!("expected `{}` at {} in `{}`", c as char, self.i, self.src))
        }
    }

    /// A run of name characters: letters, digits, `-`, `_`, `.`, `*`, `#`.
    fn word(&mut self) -> &str {
        self.ws();
        let start = self.i;
        while self.i < self.s.len() && matches!(self.s[self.i], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' | b'#') {
            self.i += 1;
        }
        &self.src[start..self.i]
    }

    fn expr(&mut self) -> Result<Formula, String> {
        let w = self.word().to_string();
        if w.is_empty() {
            return Err(format!("expected a token, colour or call at {} in `{}`", self.i, self.src));
        }
        if self.eat(b'(') {
            let f = match w.as_str() {
                "mix" => {
                    let a = self.expr()?;
                    self.expect(b',')?;
                    let b = self.expr()?;
                    self.expect(b',')?;
                    Formula::Mix(Box::new(a), Box::new(b), self.percent()?)
                }
                "over" => {
                    let a = self.expr()?;
                    self.expect(b',')?;
                    Formula::Over(Box::new(a), Box::new(self.expr()?))
                }
                "alpha" | "lighten" | "darken" => {
                    let a = Box::new(self.expr()?);
                    self.expect(b',')?;
                    let p = self.percent()?;
                    match w.as_str() {
                        "alpha" => Formula::Alpha(a, p),
                        "lighten" => Formula::Lighten(a, p),
                        _ => Formula::Darken(a, p),
                    }
                }
                other => return Err(format!("unknown function `{other}`; a formula calls only {}", FUNCTIONS.join(", "))),
            };
            self.expect(b')')?;
            return Ok(f);
        }
        if w.starts_with('#') {
            if !matches!(w.len(), 7 | 9) {
                return Err(format!("`{w}`: a colour literal is #RRGGBB or #RRGGBBAA"));
            }
            return Srgb8::parse(&w).map(Formula::Color).ok_or_else(|| format!("`{w}` is not a hex colour"));
        }
        match w.as_str() {
            "black" => return Ok(Formula::Color(Srgb8::BLACK)),
            "white" => return Ok(Formula::Color(Srgb8::WHITE)),
            _ => {}
        }
        if w.contains('.') {
            let parts: Vec<&str> = w.split('.').collect();
            let [group, member, token] = parts[..] else {
                return Err(format!("`{w}`: a tone reference is <group>.<member or *>.<token>"));
            };
            if [group, member, token].iter().any(|p| p.is_empty()) || group.contains('*') || token.contains('*') {
                return Err(format!("`{w}`: a tone reference is <group>.<member or *>.<token>"));
            }
            let member = if member == "*" { None } else { Some(member.to_string()) };
            return Ok(Formula::Tone { group: group.into(), member, token: token.into() });
        }
        if w.contains('*') || w.contains('#') {
            return Err(format!("`{w}` is not a token name"));
        }
        Ok(Formula::Token(w))
    }

    /// `12%`, `12.5%`: up to three decimals, 0 to 100.
    fn percent(&mut self) -> Result<Percent, String> {
        self.ws();
        let start = self.i;
        while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
            self.i += 1;
        }
        let num = &self.src[start..self.i];
        if !self.eat(b'%') {
            return Err(format!("expected a percent like `10%` at {} in `{}`", start, self.src));
        }
        let (whole, frac) = num.split_once('.').unwrap_or((num, ""));
        if whole.is_empty() || frac.len() > 3 || !whole.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("`{num}%` is not a percent with at most three decimals"));
        }
        let whole: u64 = whole.parse().map_err(|_| format!("`{num}%` is too large"))?;
        let frac: u64 = if frac.is_empty() { 0 } else { format!("{frac:0<3}").parse().expect("digits") };
        let v = whole.saturating_mul(1000).saturating_add(frac);
        if v > u64::from(Percent::FULL.0) {
            return Err(format!("`{num}%` is over 100%"));
        }
        Ok(Percent(v as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Srgb8 {
        Srgb8::parse(s).unwrap()
    }

    #[test]
    fn formulas_parse_print_and_evaluate() {
        let f = Formula::parse("mix(intent.*.solid-bg, black, 10%)").unwrap();
        assert_eq!(f.to_string(), "mix(intent.*.solid-bg, black, 10%)");
        assert_eq!(f.refs(Some("brand")).unwrap(), ["intent-brand-solid-bg"]);
        assert_eq!(f.star_groups(), ["intent"]);
        let got = f.eval(Some("brand"), &mut |name| {
            assert_eq!(name, "intent-brand-solid-bg");
            Ok(c("#3355FF"))
        });
        assert_eq!(got, Ok(Srgb8::new(46, 77, 230, 255)));
        let nested = Formula::parse(" alpha( lighten(color-primary, 12.5%) , 40% ) ").unwrap();
        assert_eq!(nested.to_string(), "alpha(lighten(color-primary, 12.5%), 40%)");
        assert_eq!(Formula::parse("#3355FF80").unwrap(), Formula::Color(c("#3355FF80")));
        let over = Formula::parse("over(alpha(#7F7F8C, 14.118%), intent.*.soft-bg)").unwrap();
        assert_eq!(over.to_string(), "over(alpha(#7F7F8C, 14.118%), intent.*.soft-bg)");
        assert_eq!(over.refs(Some("primary")).unwrap(), ["intent-primary-soft-bg"]);
        assert_eq!(over.star_groups(), ["intent"]);
        assert_eq!(over.eval(Some("primary"), &mut |_| Ok(c("#EEF2FF"))), Ok(Srgb8::new(222, 226, 239, 255)));
        assert_eq!(
            Formula::parse("intent.primary.border").unwrap().refs(None).unwrap(),
            ["intent-primary-border"]
        );
    }

    #[test]
    fn formulas_outside_the_closed_set_are_refused() {
        let err = |s: &str| Formula::parse(s).unwrap_err();
        assert!(err("saturate(color-primary, 10%)").contains("unknown function `saturate`"));
        assert!(err("mix(color-primary, black)").contains("expected `,`"));
        assert!(err("over(color-primary)").contains("expected `,`"));
        assert!(err("over(color-primary, black, 10%)").contains("expected `)`"));
        assert!(err("darken(color-primary, 10)").contains("percent"));
        assert!(err("darken(color-primary, 101%)").contains("over 100%"));
        assert!(err("darken(color-primary, 1.2345%)").contains("three decimals"));
        assert!(err("#FFF").contains("#RRGGBB"));
        assert!(err("intent.*").contains("tone reference"));
        assert!(err("darken(color-primary, 10%) extra").contains("unexpected"));
        assert!(Formula::parse("intent.*.solid-bg").unwrap().refs(None).unwrap_err().contains("outside a tone pattern"));
    }
}
