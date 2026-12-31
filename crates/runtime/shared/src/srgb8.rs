//! Colour arithmetic in sRGB bytes: what a theme's derived colours are
//! computed with.
//!
//! | Function | Meaning |
//! |---|---|
//! | [`mix(a, b, p)`](Srgb8::mix) | `a` mixed with `b`, `p` percent of `b` |
//! | [`alpha(a, p)`](Srgb8::alpha) | `a` with its alpha set to `p` percent |
//! | [`lighten(a, p)`](Srgb8::lighten) | `mix(a, white, p)` |
//! | [`darken(a, p)`](Srgb8::darken) | `mix(a, black, p)` |
//! | [`over(top, bottom)`](Srgb8::over) | `top` laid over `bottom`: a straight-alpha source-over composite |
//!
//! A theme installed in an app (`derived!`), the design check and the design
//! interpreter all compute here, so they agree to the byte.
//!
//! Every channel, alpha included, is mixed as
//! `round_half_up(a × (100 − p)/100 + b × p/100)`. Percents keep three
//! decimals and the sum is computed in integers, so `0 → 255` at 50 % is
//! exactly 127.5 and rounds to 128 on every platform.
//!
//! `over` is the one function that is not a per-channel mix: a
//! translucent `top` on a translucent `bottom` keeps the bottom's colour
//! in proportion to how much of it shows. With alphas `T` and `B` as
//! bytes, the result's alpha is `T + B·(255 − T)/255` and each channel is
//! `(top·T·255 + bottom·B·(255 − T)) / (255·T + B·(255 − T))`, both
//! computed exactly in integers and rounded half up.

use std::fmt;

use crate::color::Rgba;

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

    /// Parse a colour as the design format writes one: `#RGB`, `#RGBA`,
    /// `#RRGGBB`, `#RRGGBBAA`, `black`, `white` or `transparent`. The other
    /// forms a [`Color`](crate::Color) accepts (`rgba(…)`) are
    /// [`crate::color::parse`]'s.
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

impl From<Rgba> for Srgb8 {
    fn from(c: Rgba) -> Srgb8 {
        Srgb8 { r: c.r, g: c.g, b: c.b, a: c.a }
    }
}

impl From<Srgb8> for Rgba {
    fn from(c: Srgb8) -> Rgba {
        Rgba { r: c.r, g: c.g, b: c.b, a: c.a }
    }
}

/// 100 % in thousandths of a percent.
const FULL: u64 = 100_000;

/// A percent from 0 to 100, kept in thousandths so the arithmetic is
/// exact integer maths (`12.5%` is `Percent(12_500)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Percent(pub u32);

impl Percent {
    /// 100%.
    pub const FULL: Percent = Percent(FULL as u32);
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Srgb8 {
        Srgb8::parse(s).unwrap()
    }

    fn pct(n: u32) -> Percent {
        Percent(n * 1000)
    }

    // Each function gives the expected bytes on fixed inputs (T-10 of
    // docs/specs/3868-design-primitives.md).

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

    // `over` is a straight-alpha source-over composite.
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
}
