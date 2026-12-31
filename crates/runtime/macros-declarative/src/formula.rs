//! The formula language of a theme's derived colours, as Rust writes it
//! (`derived!(mix(color.border, black, 10%))` and a token set's
//! `computed(name: Color = "…")`; docs/specs/3868-design-primitives.md §9.7).
//!
//! The functions and percents are §4.3's (`design_model::v3::Formula`, which
//! parses the design file's spelling). What differs is how a token is named:
//! by its accessor path, as a sheet writes it (`color.border_strong`), or
//! with `self.` for one of the set the formula is in (`self.soft_bg`, the
//! same tone's).

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::quote;

/// A parsed formula. Percents are in thousandths, colours RGBA bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Formula {
    Mix(Box<Formula>, Box<Formula>, u32),
    Alpha(Box<Formula>, u32),
    Lighten(Box<Formula>, u32),
    Darken(Box<Formula>, u32),
    Over(Box<Formula>, Box<Formula>),
    Color([u8; 4]),
    /// A token by its accessor path (`color.border_strong`).
    Token(String),
    /// A token of the set the formula is in (`soft_bg`).
    Own(String),
}

const FUNCTIONS: &str = "mix, alpha, lighten, darken and over";

impl Formula {
    /// Parse what `derived!` was given.
    pub fn from_tokens(tokens: TokenStream) -> Result<Formula, String> {
        let mut text = String::new();
        write(tokens, &mut text)?;
        Formula::parse(&text)
    }

    pub fn parse(src: &str) -> Result<Formula, String> {
        let mut p = Parser { src, at: 0 };
        let f = p.formula()?;
        p.space();
        match &src[p.at..] {
            "" => Ok(f),
            rest => Err(format!("unexpected `{rest}` after the formula")),
        }
    }

    /// The formula as a `&'static` tree of the vocabulary's own type.
    pub fn to_rust(&self) -> TokenStream {
        let f = quote!(::runtime_vocabulary::tokens::Formula);
        let pct = |p: &u32| quote!(::runtime_vocabulary::tokens::Percent(#p));
        match self {
            Formula::Mix(a, b, p) => {
                let (a, b, p) = (a.to_rust(), b.to_rust(), pct(p));
                quote!(&#f::Mix(#a, #b, #p))
            }
            Formula::Over(a, b) => {
                let (a, b) = (a.to_rust(), b.to_rust());
                quote!(&#f::Over(#a, #b))
            }
            Formula::Alpha(a, p) => {
                let (a, p) = (a.to_rust(), pct(p));
                quote!(&#f::Alpha(#a, #p))
            }
            Formula::Lighten(a, p) => {
                let (a, p) = (a.to_rust(), pct(p));
                quote!(&#f::Lighten(#a, #p))
            }
            Formula::Darken(a, p) => {
                let (a, p) = (a.to_rust(), pct(p));
                quote!(&#f::Darken(#a, #p))
            }
            Formula::Color([r, g, b, a]) => {
                quote!(&#f::Color(::runtime_vocabulary::tokens::Srgb8 { r: #r, g: #g, b: #b, a: #a }))
            }
            Formula::Token(path) => {
                let name = kebab(path);
                quote!(&#f::Token(#name))
            }
            Formula::Own(path) => {
                let name = kebab(path);
                quote!(&#f::Own(#name))
            }
        }
    }

    /// The formula with each token named by `name`, given its accessor path
    /// and whether that is relative to the formula's own set.
    pub fn write(&self, name: &mut dyn FnMut(&str, bool) -> Result<String, String>) -> Result<String, String> {
        let mut two = |a: &Formula, b: &Formula| -> Result<(String, String), String> { Ok((a.write(name)?, b.write(name)?)) };
        Ok(match self {
            Formula::Mix(a, b, p) => {
                let (a, b) = two(a, b)?;
                format!("mix({a}, {b}, {})", percent(*p))
            }
            Formula::Over(a, b) => {
                let (a, b) = two(a, b)?;
                format!("over({a}, {b})")
            }
            Formula::Alpha(a, p) => format!("alpha({}, {})", a.write(name)?, percent(*p)),
            Formula::Lighten(a, p) => format!("lighten({}, {})", a.write(name)?, percent(*p)),
            Formula::Darken(a, p) => format!("darken({}, {})", a.write(name)?, percent(*p)),
            Formula::Color([0, 0, 0, 255]) => "black".into(),
            Formula::Color([255, 255, 255, 255]) => "white".into(),
            Formula::Color([r, g, b, 255]) => format!("#{r:02X}{g:02X}{b:02X}"),
            Formula::Color([r, g, b, a]) => format!("#{r:02X}{g:02X}{b:02X}{a:02X}"),
            Formula::Token(path) => name(path, false)?,
            Formula::Own(path) => name(path, true)?,
        })
    }
}

/// The formula as its author would write it again.
impl std::fmt::Display for Formula {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = self.write(&mut |path, own| Ok(if own { format!("self.{path}") } else { path.to_string() }));
        f.write_str(&text.unwrap_or_default())
    }
}

/// An accessor path as the token name it gives: `color.border_strong` →
/// `color-border-strong`.
pub fn kebab(path: &str) -> String {
    path.replace(['.', '_'], "-")
}

fn percent(p: u32) -> String {
    match p % 1000 {
        0 => format!("{}%", p / 1000),
        frac => format!("{}.{}%", p / 1000, format!("{frac:03}").trim_end_matches('0')),
    }
}

/// `tokens` as the text [`Formula::parse`] reads. A colour is a string in
/// Rust (`"#1E1E1D"`): `#1E1E1D` alone isn't always a Rust token.
fn write(tokens: TokenStream, out: &mut String) -> Result<(), String> {
    let word = |out: &mut String, w: &str| {
        // Two words side by side stay two.
        if out.ends_with(|c: char| c.is_alphanumeric() || c == '_') {
            out.push(' ');
        }
        out.push_str(w);
    };
    for t in tokens {
        match t {
            TokenTree::Ident(i) => {
                let i = i.to_string();
                word(out, i.strip_prefix("r#").unwrap_or(&i));
            }
            TokenTree::Punct(p) => out.push(p.as_char()),
            TokenTree::Literal(l) => {
                let lit = syn::Lit::new(l);
                match &lit {
                    syn::Lit::Str(s) => word(out, &s.value()),
                    other => word(out, &quote!(#other).to_string()),
                }
            }
            TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis => {
                out.push('(');
                write(g.stream(), out)?;
                out.push(')');
            }
            // A macro's own invisible group.
            TokenTree::Group(g) if g.delimiter() == Delimiter::None => write(g.stream(), out)?,
            TokenTree::Group(g) => return Err(format!("`{g}` has no place in a formula")),
        }
    }
    Ok(())
}

struct Parser<'a> {
    src: &'a str,
    at: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        let rest = &self.src[self.at..];
        self.at += rest.len() - rest.trim_start().len();
    }

    fn eat(&mut self, c: char) -> bool {
        self.space();
        let found = self.src[self.at..].starts_with(c);
        if found {
            self.at += c.len_utf8();
        }
        found
    }

    fn expect(&mut self, c: char) -> Result<(), String> {
        if self.eat(c) {
            return Ok(());
        }
        Err(match &self.src[self.at..] {
            "" => format!("expected `{c}` at the end of the formula"),
            rest => format!("expected `{c}` before `{rest}`"),
        })
    }

    fn word(&mut self) -> String {
        self.space();
        let rest = &self.src[self.at..];
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '#'))).unwrap_or(rest.len());
        self.at += end;
        rest[..end].to_string()
    }

    fn formula(&mut self) -> Result<Formula, String> {
        let w = self.word();
        if w.is_empty() {
            return Err(format!("expected a token (`color.border`), a colour (`black`, `\"#1E1E1D\"`) or one of {FUNCTIONS}"));
        }
        if self.eat('(') {
            let first = |p: &mut Self| -> Result<Box<Formula>, String> {
                let f = p.formula()?;
                p.expect(',')?;
                Ok(Box::new(f))
            };
            let f = match w.as_str() {
                "mix" => {
                    let (a, b) = (first(self)?, first(self)?);
                    Formula::Mix(a, b, self.percent()?)
                }
                "over" => Formula::Over(first(self)?, Box::new(self.formula()?)),
                "alpha" => Formula::Alpha(first(self)?, self.percent()?),
                "lighten" => Formula::Lighten(first(self)?, self.percent()?),
                "darken" => Formula::Darken(first(self)?, self.percent()?),
                other => return Err(format!("`{other}` isn't a formula's function: those are {FUNCTIONS}")),
            };
            self.expect(')')?;
            return Ok(f);
        }
        if let Some(hex) = w.strip_prefix('#') {
            let byte = |i: usize| hex.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok());
            let color = match hex.len() {
                6 => (|| Some([byte(0)?, byte(2)?, byte(4)?, 255]))(),
                8 => (|| Some([byte(0)?, byte(2)?, byte(4)?, byte(6)?]))(),
                _ => None,
            };
            return color.map(Formula::Color).ok_or_else(|| format!("`{w}`: a colour in a formula is #RRGGBB or #RRGGBBAA"));
        }
        match w.as_str() {
            "black" => return Ok(Formula::Color([0, 0, 0, 255])),
            "white" => return Ok(Formula::Color([255, 255, 255, 255])),
            _ => {}
        }
        let segment = |s: &str| s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && !s.contains('#');
        if !w.split('.').all(segment) {
            return Err(format!("`{w}` isn't a token's path (`color.border`)"));
        }
        Ok(match w.strip_prefix("self.") {
            Some(own) => Formula::Own(own.to_string()),
            None if w == "self" => return Err("`self` names a token of the same set: `self.soft_bg`".into()),
            None => Formula::Token(w),
        })
    }

    /// `12%`, `12.5%`: up to three decimals, 0 to 100.
    fn percent(&mut self) -> Result<u32, String> {
        self.space();
        let rest = &self.src[self.at..];
        let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
        let num = rest[..end].to_string();
        self.at += end;
        let bad = || format!("expected a percent with at most three decimals (`10%`, `12.5%`), not `{rest}`");
        if !self.eat('%') {
            return Err(bad());
        }
        let (whole, frac) = num.split_once('.').unwrap_or((&num, ""));
        if whole.is_empty() || frac.len() > 3 || frac.contains('.') {
            return Err(bad());
        }
        let frac: u64 = format!("{frac:0<3}").parse().map_err(|_| bad())?;
        let p = whole.parse::<u64>().ok().and_then(|w| w.checked_mul(1000)).map(|w| w + frac).filter(|p| *p <= 100_000);
        p.map(|p| p as u32).ok_or_else(|| format!("`{num}%` is over 100%"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(src: &str) -> Result<Formula, String> {
        Formula::from_tokens(src.parse().unwrap())
    }

    #[test]
    fn a_formula_reads_from_rust_tokens_and_from_text() {
        for (rust, text) in [
            ("mix(color.border, black, 10%)", "mix(color.border, black, 10%)"),
            ("over(alpha(\"#7F7F8C\", 14.118%), self.soft_bg)", "over(alpha(#7F7F8C, 14.118%), self.soft_bg)"),
            ("lighten(color.r#type, 12.5 %)", "lighten(color.type, 12.5%)"),
            ("darken(\"#1E1E1D80\", 0%)", "darken(#1E1E1D80, 0%)"),
            ("intent.primary.soft_bg", "intent.primary.soft_bg"),
        ] {
            let f = tokens(rust).unwrap_or_else(|e| panic!("{rust}: {e}"));
            assert_eq!(f.to_string(), text);
            assert_eq!(Formula::parse(text), Ok(f));
        }
    }

    /// With design names for the tokens, the text is what §4.3's parser
    /// reads, and it prints it back the same.
    #[test]
    fn a_formula_writes_what_the_design_format_reads() {
        let f = tokens("over(alpha(\"#7F7F8C\", 14.118%), mix(self.soft_bg, color.border_strong, 100%))").unwrap();
        let text = f.write(&mut |p, own| Ok(if own { format!("intent.*.{}", kebab(p)) } else { kebab(p) })).unwrap();
        assert_eq!(text, "over(alpha(#7F7F8C, 14.118%), mix(intent.*.soft-bg, color-border-strong, 100%))");
        assert_eq!(design_model::v3::Formula::parse(&text).unwrap().to_string(), text);
    }

    #[test]
    fn what_a_formula_cannot_hold_is_refused() {
        for (src, needle) in [
            ("saturate(color.border, 10%)", "isn't a formula's function"),
            ("mix(color.border, black)", "expected `,`"),
            ("over(color.border, black, 10%)", "expected `)`"),
            ("darken(color.border, 10)", "percent"),
            ("darken(color.border, 101%)", "over 100%"),
            ("darken(color.border, 1.2345%)", "three decimals"),
            ("\"#FFF\"", "#RRGGBB"),
            ("\"rgba(0, 0, 0, 1)\"", "isn't a formula's function"),
            ("color.border + 1", "unexpected"),
            ("color border", "unexpected"),
            ("color::border", "unexpected"),
            ("[color.border]", "no place"),
            ("self", "same set"),
            ("", "expected a token"),
        ] {
            let err = tokens(src).expect_err(src);
            assert!(err.contains(needle), "{src}: {err}");
        }
    }
}
