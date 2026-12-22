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
//! The arithmetic is defined here and nowhere else. [`super::theme::resolve`]
//! stores each derived value as a `#RRGGBB[AA]` string
//! ([`Srgb8::to_hex`]); the run time (design-live) installs that string
//! as the token's colour, and codegen writes it out as a plain colour
//! literal, so the interpreter, generated code and the theme check agree
//! to the byte. This crate stays data only, so it can't use the
//! runtime's `Rgba` itself.
//!
//! Every channel, alpha included, is mixed in sRGB bytes:
//! `round_half_up(a × (100 − p)/100 + b × p/100)`. Percents keep three
//! decimals and the sum is computed in integers, so `0 → 255` at 50 % is
//! exactly 127.5 and rounds to 128 on every platform.
//!
//! `over` is the one function that is not a per-channel mix: a
//! translucent `top` on a translucent `bottom` keeps the bottom's colour
//! in proportion to how much of it shows. With alphas `T` and `B` as
//! bytes, the result's alpha is `T + B·(255 − T)/255` and each channel is
//! `(top·T·255 + bottom·B·(255 − T)) / (255·T + B·(255 − T))`, both
//! computed exactly in integers and rounded half up. idea-theme's soft
//! hover and pressed fills are this composite (its `composite_over`, in
//! `f32`); idea-theme's `tests/theme_data.rs` pins all 28 of them
//! byte-exact against this definition.

use std::fmt;

/// A colour as sRGB bytes, channels in CSS order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Srgb8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Srgb8 {
    pub const BLACK: Srgb8 = Srgb8 { r: 0, g: 0, b: 0, a: 255 };
    pub const WHITE: Srgb8 = Srgb8 { r: 255, g: 255, b: 255, a: 255 };

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Srgb8 { r, g, b, a }
    }

    /// Parse a theme colour value: `#RGB`, `#RGBA`, `#RRGGBB`,
    /// `#RRGGBBAA`, `black`, `white` or `transparent`. Other forms the
    /// framework's `Color` accepts (`rgba(…)`) are valid theme values but
    /// can't feed a formula; the theme check says so where one does.
    pub fn parse(s: &str) -> Option<Srgb8> {
        match s.trim() {
            "black" => return Some(Srgb8::BLACK),
            "white" => return Some(Srgb8::WHITE),
            "transparent" => return Some(Srgb8::new(0, 0, 0, 0)),
            _ => {}
        }
        let h = s.trim().strip_prefix('#')?;
        if !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let nib = |i: usize| u8::from_str_radix(&h[i..i + 1], 16).ok().map(|v| v * 17);
        let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        Some(match h.len() {
            3 => Srgb8::new(nib(0)?, nib(1)?, nib(2)?, 255),
            4 => Srgb8::new(nib(0)?, nib(1)?, nib(2)?, nib(3)?),
            6 => Srgb8::new(byte(0)?, byte(2)?, byte(4)?, 255),
            8 => Srgb8::new(byte(0)?, byte(2)?, byte(4)?, byte(6)?),
            _ => return None,
        })
    }

    /// `#RRGGBB` when opaque, `#RRGGBBAA` otherwise, upper case.
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    /// `self` mixed with `other`, `p` of `other`.
    pub fn mix(self, other: Srgb8, p: Percent) -> Srgb8 {
        let ch = |a: u8, b: u8| -> u8 {
            // a·(100 − p) + b·p over 100, with p in thousandths of a
            // percent: the exact value is n / 100_000.
            let n = a as u64 * (FULL - p.0 as u64) + b as u64 * p.0 as u64;
            // round_half_up(n / FULL) = floor((2n + FULL) / 2·FULL).
            ((2 * n + FULL) / (2 * FULL)) as u8
        };
        Srgb8::new(ch(self.r, other.r), ch(self.g, other.g), ch(self.b, other.b), ch(self.a, other.a))
    }

    /// `self` with alpha `p`.
    pub fn alpha(self, p: Percent) -> Srgb8 {
        let n = 255 * p.0 as u64;
        Srgb8 { a: ((2 * n + FULL) / (2 * FULL)) as u8, ..self }
    }

    pub fn lighten(self, p: Percent) -> Srgb8 {
        self.mix(Srgb8::WHITE, p)
    }

    pub fn darken(self, p: Percent) -> Srgb8 {
        self.mix(Srgb8::BLACK, p)
    }

    /// `self` laid over `bottom` (source-over, straight alpha). Fully
    /// transparent when both are.
    pub fn over(self, bottom: Srgb8) -> Srgb8 {
        let (t, b) = (self.a as u64, bottom.a as u64);
        // The result's alpha in 1/65025ths: 255·T + B·(255 − T).
        let d = 255 * t + b * (255 - t);
        if d == 0 {
            return Srgb8::new(0, 0, 0, 0);
        }
        // Each channel is n / d exactly; round_half_up = floor((2n + d) / 2d).
        let ch = |tc: u8, bc: u8| -> u8 {
            let n = tc as u64 * t * 255 + bc as u64 * b * (255 - t);
            ((2 * n + d) / (2 * d)) as u8
        };
        Srgb8::new(ch(self.r, bottom.r), ch(self.g, bottom.g), ch(self.b, bottom.b), ((2 * d + 255) / 510) as u8)
    }
}

/// 100 % in thousandths of a percent.
const FULL: u64 = 100_000;

/// A percent from 0 to 100, kept in thousandths so the arithmetic is
/// exact integer maths (`12.5%` is `Percent(12_500)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Percent(pub u32);

impl fmt::Display for Percent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let whole = self.0 / 1000;
        let frac = self.0 % 1000;
        if frac == 0 {
            write!(f, "{whole}%")
        } else {
            let s = format!("{frac:03}");
            write!(f, "{whole}.{}%", s.trim_end_matches('0'))
        }
    }
}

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
        if v > FULL {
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

    fn pct(n: u32) -> Percent {
        Percent(n * 1000)
    }

    // T-10: each function gives the expected bytes on fixed inputs.

    #[test]
    fn mix_gives_the_expected_bytes() {
        assert_eq!(c("#3355FF").mix(c("#000000"), pct(10)), Srgb8::new(46, 77, 230, 255));
        assert_eq!(c("#000000").mix(c("#FFFFFF"), pct(0)), Srgb8::BLACK);
        assert_eq!(c("#000000").mix(c("#FFFFFF"), pct(100)), Srgb8::WHITE);
        // Alpha mixes like any channel.
        assert_eq!(c("#FF000000").mix(c("#FF0000FF"), pct(25)), Srgb8::new(255, 0, 0, 64));
    }

    #[test]
    fn halves_round_up() {
        // 255 × 0.5 = 127.5 → 128; 1 × 0.5 = 0.5 → 1; 3 × 0.5 = 1.5 → 2.
        assert_eq!(c("#000000").mix(c("#FFFFFF"), pct(50)), Srgb8::new(128, 128, 128, 255));
        assert_eq!(Srgb8::new(0, 0, 0, 255).mix(Srgb8::new(1, 3, 5, 255), pct(50)), Srgb8::new(1, 2, 3, 255));
        // 255 × 0.9 = 229.5 → 230 (a float `0.9 * 255.0` is 229.49999…).
        assert_eq!(c("#FFFFFF").darken(pct(10)), Srgb8::new(230, 230, 230, 255));
        // 12.5 % of 255 = 31.875 → 32; 255 − 31.875 = 223.125 → 223.
        assert_eq!(c("#FFFFFF").darken(Percent(12_500)), Srgb8::new(223, 223, 223, 255));
    }

    #[test]
    fn alpha_sets_alpha_only() {
        assert_eq!(c("#3355FF").alpha(pct(50)), Srgb8::new(0x33, 0x55, 0xFF, 128));
        assert_eq!(c("#3355FF").alpha(pct(0)), Srgb8::new(0x33, 0x55, 0xFF, 0));
        assert_eq!(c("#3355FF80").alpha(pct(100)), c("#3355FF"));
        assert_eq!(c("#3355FF").alpha(pct(12)).a, 31); // 30.6 → 31
    }

    #[test]
    fn lighten_and_darken_mix_with_white_and_black() {
        assert_eq!(c("#3355FF").lighten(pct(20)), c("#3355FF").mix(Srgb8::WHITE, pct(20)));
        assert_eq!(c("#3355FF").lighten(pct(20)), Srgb8::new(92, 119, 255, 255));
        assert_eq!(c("#3355FF").darken(pct(20)), Srgb8::new(41, 68, 204, 255));
    }

    // D-21: `over` is a straight-alpha source-over composite.
    #[test]
    fn over_composites_straight_alpha() {
        // Opaque bottom: the top's share is its alpha (36/255 here).
        let scrim = c("#7F7F8C").alpha(Percent(14_118));
        assert_eq!(scrim.a, 36);
        assert_eq!(scrim.over(c("#EEF2FF")), Srgb8::new(222, 226, 239, 255));
        // Translucent bottom: alpha 36 + 41·219/255 = 71.2 → 71, and the
        // bottom keeps its colour in proportion to what shows of it.
        assert_eq!(scrim.over(Srgb8::new(99, 102, 241, 41)), Srgb8::new(113, 115, 190, 71));
        // An opaque top hides the bottom; a transparent one shows it as is.
        assert_eq!(c("#102030").over(c("#FFFFFF80")), c("#102030"));
        assert_eq!(c("#10203000").over(c("#40506080")), c("#40506080"));
        assert_eq!(c("#10203000").over(c("#40506000")), Srgb8::new(0, 0, 0, 0));
        // Halves round up: 255·50% over transparent → channel exactly 255, alpha 127.5 → 128.
        assert_eq!(Srgb8::new(255, 0, 0, 128).over(Srgb8::new(0, 0, 0, 0)), Srgb8::new(255, 0, 0, 128));
    }

    #[test]
    fn colours_parse_and_print() {
        assert_eq!(c("#abc"), Srgb8::new(0xAA, 0xBB, 0xCC, 255));
        assert_eq!(c("#abcd"), Srgb8::new(0xAA, 0xBB, 0xCC, 0xDD));
        assert_eq!(c("#3355ff").to_hex(), "#3355FF");
        assert_eq!(c("#3355FF80").to_hex(), "#3355FF80");
        assert_eq!(Srgb8::parse("rgba(0,0,0,1)"), None);
        assert_eq!(Srgb8::parse("#12345"), None);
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
