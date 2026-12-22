//! idea's theme as format-3 design data: the token set, the theme with its
//! light and dark modes, and the two tone groups, written from the Rust
//! themes ([`light_theme`], [`dark_theme`]).
//!
//! The files live in this crate's `design/` folder
//! ([`TOKEN_SET_PATH`], [`THEME_PATH`]). A design project that wants
//! idea-ui's look names them (`"extends": "idea"` adds tones or retints
//! on top); nothing in the design tool assumes them.
//!
//! What the data holds, and how it stays equal to the Rust install
//! (`tests/theme_data.rs` resolves the files through `extends` and
//! `derive` and compares every token, light and dark, byte for byte):
//!
//! - **Token set** `IdeaThemeDefaults`: the groups `color`, `effect`,
//!   `spacing`, `radius` and `typography`, named as the derived Rust set
//!   names them (`color-surface-alt`, `typography-h1-size`).
//! - **Theme** `idea`: a value both modes share is set once under
//!   `tokens`; the rest per mode. `radius-pill` is `{"full": true}`.
//!   `color-table-surface` is the formula `color-surface` while the Rust
//!   theme leaves it following the surface.
//! - **Tone group `intent`**: the seven intents, eight tokens each. The
//!   soft fills' hover and pressed steps are formulas,
//!   `over(alpha(<overlay>, p%), intent.*.soft-bg)`: the theme's hover or
//!   pressed overlay laid over the soft fill, as idea installs them.
//! - **Tone group `palette`**: the twelve hues, six tokens each, plus the
//!   seven intents, whose palette tokens are formulas naming their intent
//!   token (`palette.primary.solid-bg` = `intent.primary.solid-bg`), so a
//!   categorization template over `palette` reaches every tone.
//!
//! Colours are written as `#RRGGBB` or `#RRGGBBAA` (a formula reads only
//! those forms); an `rgba(…)` value becomes the bytes the framework's own
//! parser gives it.

use runtime_core::color::{parse, Rgba};
use runtime_core::{Color, Length, TokenEntry, TokenValue, Tokenized, Tokens};

use crate::theme::{dark_theme, light_theme, IdeaTheme, IdeaThemeDefaults, IdeaThemeRef, INTENT_NAMES, INTENT_SLOTS, PALETTE_NAMES};

/// The token set's file, relative to this crate's root.
pub const TOKEN_SET_PATH: &str = "design/tokens.json";
/// The theme's file, relative to this crate's root.
pub const THEME_PATH: &str = "design/themes/idea.theme.json";

/// The token set's name: the Rust struct it is the data form of.
pub const TOKEN_SET_NAME: &str = "IdeaThemeDefaults";
/// The theme's name, what an extension's `extends` names.
pub const THEME_NAME: &str = "idea";

/// The token-set groups, in the Rust struct's field order.
const SET_GROUPS: [&str; 5] = ["color", "effect", "spacing", "radius", "typography"];

/// The `intent` group's tokens: the six colour slots, then the soft
/// fill's hover and pressed steps.
const INTENT_TOKENS: [&str; 8] = ["solid-bg", "solid-text", "soft-bg", "soft-text", "fg", "border", "soft-bg-hover", "soft-bg-pressed"];

/// `design/tokens.json`, from the stock themes.
pub fn token_set_json() -> String {
    let entries = set_entries(&light_theme());
    let mut w = Json::default();
    w.open('{');
    w.field("format", "3");
    w.field("kind", &quote("tokens"));
    w.field("name", &quote(TOKEN_SET_NAME));
    w.key("groups");
    w.open('{');
    for group in SET_GROUPS {
        w.key(group);
        w.open('{');
        for e in entries.iter().filter(|e| group_of(e.name).0 == group) {
            w.field(&group_of(e.name).1.replace('-', "_"), &quote(kind(&e.value)));
        }
        w.close('}');
    }
    w.close('}');
    w.close('}');
    w.finish()
}

/// `design/themes/idea.theme.json`, from the stock light and dark themes.
pub fn theme_json() -> String {
    theme_json_for(&light_theme(), &dark_theme())
}

/// The theme file for a light and a dark idea theme.
///
/// # Panics
///
/// When the two give different hover or pressed overlays: the data form
/// derives the soft fills' steps with one formula per theme.
pub fn theme_json_for(light: &IdeaThemeDefaults, dark: &IdeaThemeDefaults) -> String {
    let (lo, d_o) = (overlays(light), overlays(dark));
    assert_eq!(lo, d_o, "the light and dark themes must share their hover and pressed overlays");
    let follows_surface = |t: &IdeaThemeDefaults| matches!(t.colors.table_surface, Tokenized::Token { name: "color-surface", .. });
    let derive_table_surface = follows_surface(light) && follows_surface(dark);

    // Token-set values: (name, light, dark).
    let pairs: Vec<(&'static str, String, String)> = set_entries(light)
        .into_iter()
        .zip(set_entries(dark))
        .filter(|(l, _)| !(derive_table_surface && l.name == "color-table-surface"))
        .map(|(l, d)| (l.name, value(&l.value), value(&d.value)))
        .collect();
    let intents = |t: &IdeaThemeDefaults| -> Vec<[String; 6]> {
        let i = &t.intents;
        [&i.primary, &i.secondary, &i.neutral, &i.success, &i.danger, &i.warning, &i.info].iter().map(|b| six(b)).collect()
    };
    let hues = |t: &IdeaThemeDefaults| -> Vec<[String; 6]> {
        let p = &t.palette;
        [&p.red, &p.orange, &p.amber, &p.yellow, &p.lime, &p.green, &p.teal, &p.cyan, &p.blue, &p.indigo, &p.violet, &p.pink]
            .iter()
            .map(|b| six(b))
            .collect()
    };
    let (li, di, lh, dh) = (intents(light), intents(dark), hues(light), hues(dark));

    let mut w = Json::default();
    w.open('{');
    w.field("format", "3");
    w.field("kind", &quote("theme"));
    w.field("name", &quote(THEME_NAME));
    w.key("tokens");
    w.open('{');
    for (name, l, d) in &pairs {
        if l == d {
            w.field(name, l);
        }
    }
    w.close('}');
    w.key("modes");
    w.open('{');
    for (mode, pick) in [("light", 0usize), ("dark", 1)] {
        w.key(mode);
        w.open('{');
        w.field("scheme", &quote(mode));
        w.key("tokens");
        w.open('{');
        for (name, l, d) in &pairs {
            if l != d {
                w.field(name, if pick == 0 { l } else { d });
            }
        }
        w.close('}');
        w.key("tones");
        w.open('{');
        for (group, names, (lv, dv)) in [("intent", &INTENT_NAMES[..], (&li, &di)), ("palette", &PALETTE_NAMES[..], (&lh, &dh))] {
            w.key(group);
            w.open('{');
            for (m, member) in names.iter().enumerate() {
                let differs: Vec<usize> = (0..6).filter(|&s| lv[m][s] != dv[m][s]).collect();
                if differs.is_empty() {
                    continue;
                }
                w.key(member);
                w.open('{');
                for s in differs {
                    w.field(INTENT_SLOTS[s], if pick == 0 { &lv[m][s] } else { &dv[m][s] });
                }
                w.close('}');
            }
            w.close('}');
        }
        w.close('}');
        w.close('}');
    }
    w.close('}');
    w.field("default_mode", &quote("system"));
    w.key("tones");
    w.open('{');
    w.key("intent");
    w.open('{');
    w.field("tokens", &list(&INTENT_TOKENS));
    w.key("members");
    w.open('{');
    for (m, member) in INTENT_NAMES.iter().enumerate() {
        shared_member(&mut w, member, &li[m], &di[m]);
    }
    w.close('}');
    w.close('}');
    w.key("palette");
    w.open('{');
    w.field("tokens", &list(&INTENT_SLOTS));
    w.key("members");
    w.open('{');
    for (m, member) in PALETTE_NAMES.iter().enumerate() {
        shared_member(&mut w, member, &lh[m], &dh[m]);
    }
    for member in INTENT_NAMES {
        // Every value derived from the intent's own (below).
        w.key(member);
        w.open('{');
        w.close('}');
    }
    w.close('}');
    w.close('}');
    w.close('}');
    w.key("derive");
    w.open('{');
    if derive_table_surface {
        w.field("color-table-surface", &quote("color-surface"));
    }
    let ((hover, hover_pct), (pressed, pressed_pct)) = lo;
    w.field("intent.*.soft-bg-hover", &quote(&format!("over(alpha({hover}, {hover_pct}), intent.*.soft-bg)")));
    w.field("intent.*.soft-bg-pressed", &quote(&format!("over(alpha({pressed}, {pressed_pct}), intent.*.soft-bg)")));
    for member in INTENT_NAMES {
        for slot in INTENT_SLOTS {
            w.field(&format!("palette.{member}.{slot}"), &quote(&format!("intent.{member}.{slot}")));
        }
    }
    w.close('}');
    w.close('}');
    w.finish()
}

/// The derived set's entries that belong to the token set (the tone
/// groups' `intent-…` / `palette-…` names are the tones').
fn set_entries(theme: &IdeaThemeDefaults) -> Vec<TokenEntry> {
    IdeaThemeDefaults::from_theme(&IdeaThemeRef::new(theme.clone()))
        .token_entries()
        .into_iter()
        .filter(|e| SET_GROUPS.contains(&group_of(e.name).0))
        .collect()
}

/// `color-surface-alt` → (`color`, `surface-alt`).
fn group_of(name: &str) -> (&str, &str) {
    name.split_once('-').unwrap_or((name, ""))
}

fn kind(v: &TokenValue) -> &'static str {
    match v {
        TokenValue::Color(_) => "color",
        TokenValue::Length(_) => "length",
        TokenValue::Number(_) => "number",
    }
}

/// A token value in the model's value form.
fn value(v: &TokenValue) -> String {
    match v {
        TokenValue::Color(c) => color(c),
        TokenValue::Length(Length::Px(px)) => format!("{{\"px\": {}}}", number(*px)),
        TokenValue::Length(Length::Full) => "{\"full\": true}".to_string(),
        TokenValue::Length(other) => panic!("idea's data form has no {other:?} length; extend `design_data::value`"),
        TokenValue::Number(n) => format!("{{\"number\": {}}}", number(*n)),
    }
}

fn color(c: &Color) -> String {
    format!("{{\"color\": {}}}", quote(&hex(&c.0)))
}

/// `#RRGGBB` when opaque, else `#RRGGBBAA`, upper case: the bytes the
/// framework's colour parser gives `s`.
fn hex(s: &str) -> String {
    let c: Rgba = parse(s).unwrap_or_else(|e| panic!("idea theme colour `{s}`: {e:?}"));
    if c.a == 255 {
        format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
    } else {
        format!("#{:02X}{:02X}{:02X}{:02X}", c.r, c.g, c.b, c.a)
    }
}

fn number(n: f32) -> String {
    if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// An intent block's six colours in [`INTENT_SLOTS`] order, as values.
fn six(b: &crate::theme::IntentColors) -> [String; 6] {
    [&b.solid_bg, &b.solid_text, &b.soft_bg, &b.soft_text, &b.fg, &b.border].map(|t| color(t.value()))
}

/// A tone member's values both modes share.
fn shared_member(w: &mut Json, member: &str, light: &[String; 6], dark: &[String; 6]) {
    w.key(member);
    w.open('{');
    for s in 0..6 {
        if light[s] == dark[s] {
            w.field(INTENT_SLOTS[s], &light[s]);
        }
    }
    w.close('}');
}

/// The theme's hover and pressed overlays as `(#RRGGBB, alpha percent)`:
/// the percent is the one whose `alpha()` gives back the overlay's alpha
/// byte (`36` → `14.118%`).
fn overlays(theme: &IdeaThemeDefaults) -> ((String, String), (String, String)) {
    let split = |t: Tokenized<Color>| -> (String, String) {
        let c: Rgba = parse(&t.value().0).unwrap_or_else(|e| panic!("overlay `{}`: {e:?}", t.value().0));
        // thousandths of a percent, rounded: a·100 000 / 255.
        let milli = (u64::from(c.a) * 200_000 + 255) / 510;
        let pct = if milli % 1000 == 0 {
            format!("{}%", milli / 1000)
        } else {
            format!("{}.{}%", milli / 1000, format!("{:03}", milli % 1000).trim_end_matches('0'))
        };
        (format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b), pct)
    };
    (split(theme.hover_overlay()), split(theme.pressed_overlay()))
}

fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn list(items: &[&str]) -> String {
    format!("[{}]", items.iter().map(|s| quote(s)).collect::<Vec<_>>().join(", "))
}

/// A small pretty JSON writer: two-space indent, one key per line, empty
/// objects as `{}`, a trailing newline. Keys and values arrive already
/// encoded.
#[derive(Default)]
struct Json {
    out: String,
    /// Per open object: has it had a key yet?
    stack: Vec<bool>,
    /// A key was written and its value is next.
    after_key: bool,
}

impl Json {
    fn indent(&mut self) {
        self.out.push('\n');
        for _ in 0..self.stack.len() {
            self.out.push_str("  ");
        }
    }

    fn key(&mut self, k: &str) {
        let top = self.stack.last_mut().expect("a key inside an object");
        if *top {
            self.out.push(',');
        }
        *top = true;
        self.indent();
        self.out.push_str(&quote(k));
        self.out.push_str(": ");
        self.after_key = true;
    }

    fn field(&mut self, k: &str, v: &str) {
        self.key(k);
        self.out.push_str(v);
        self.after_key = false;
    }

    fn open(&mut self, c: char) {
        self.out.push(c);
        self.stack.push(false);
        self.after_key = false;
    }

    fn close(&mut self, c: char) {
        let had = self.stack.pop().expect("balanced");
        if had {
            self.indent();
        }
        self.out.push(c);
    }

    fn finish(mut self) -> String {
        assert!(self.stack.is_empty() && !self.after_key, "unbalanced JSON");
        self.out.push('\n');
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_percents_give_back_their_alpha_bytes() {
        let ((hover, hp), (pressed, pp)) = overlays(&light_theme());
        assert_eq!((hover.as_str(), hp.as_str()), ("#7F7F8C", "14.118%"));
        assert_eq!((pressed.as_str(), pp.as_str()), ("#7F7F8C", "23.922%"));
    }

    #[test]
    fn colours_are_written_as_the_parser_reads_them() {
        assert_eq!(hex("#eef2ff"), "#EEF2FF");
        // 0.16 × 255 = 40.8 → 41 = 0x29.
        assert_eq!(hex("rgba(99, 102, 241, 0.16)"), "#6366F129");
    }
}
