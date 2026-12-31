//! Format-3 token sets and themes (§4.2, §4.3).
//!
//! - [`TokenSet`] (`design/tokens.json`): the project's tokens by group,
//!   each with a kind (`color`, `length`, `number`). A token's runtime
//!   name is `<group>-<token>` in kebab case, what `#[derive(Tokens)]`
//!   produces for the same struct.
//! - [`Theme`] (`design/themes/<name>.theme.json`): values for the set,
//!   shared ones once and per-mode overrides; tone groups; `derive`
//!   formulas ([`super::derive`]); and `extends`, one base theme whose
//!   tokens, modes, tones and formulas it inherits key by key.
//! - [`resolve`] walks the `extends` chain and produces a
//!   [`ResolvedTheme`]: every mode's values with formulas computed, plus
//!   the findings. A resolved theme is the [`Scope`] the definition check
//!   reads tokens and tone groups from.
//!
//! Resolution, base first and then each extension in order:
//! - shared `tokens`, `derive` and each mode's `tokens` merge key by key;
//!   a mode an extension names overrides only the keys it sets, and its
//!   `scheme` when it gives one;
//! - a tone group's `tokens` list is the union of every theme's list
//!   (an extension can't drop a token components may read), and its
//!   members merge key by key;
//! - per mode, the value of a token is the mode's, else the shared one;
//!   a value set directly wins over a formula for the same key; formulas
//!   are computed per mode after all of that, in dependency order.
//!
//! The run time (design-live) installs each resolved mode as a
//! `ThemePalette` of plain tokens, so core never sees a formula.

use std::collections::{BTreeMap, BTreeSet};

use design_manifest::{Manifest, Shape};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use super::check::{Scope, ToneGroup};
use super::def::FORMAT_3;
use super::derive::{tone_token, Formula, Srgb8};
use super::omap::OrderedMap;
use super::value::check_value;
use crate::check::Diagnostic;

// ---- the token set --------------------------------------------------------

/// A project's token set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenSet {
    pub format: u32,
    /// Always `tokens`.
    pub kind: String,
    pub name: String,
    /// Group → token → kind, in document order.
    #[serde(default)]
    pub groups: OrderedMap<OrderedMap<String>>,
}

impl TokenSet {
    pub fn load(json: &str) -> Result<TokenSet, String> {
        serde_json::from_str(json).map_err(|e| format!("token set: {e}"))
    }

    /// The file's text: pretty JSON with a trailing newline.
    pub fn save(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("a token set serializes");
        s.push('\n');
        s
    }

    /// Every token as `(runtime name, kind)`, in document order.
    pub fn tokens(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (group, tokens) in self.groups.iter() {
            for (token, kind) in tokens.iter() {
                out.push((set_token(group, token), kind.clone()));
            }
        }
        out
    }

    /// The set's own findings: its header, names and kinds.
    pub fn check(&self, manifest: &Manifest) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        let at = |rest: &str| format!("{}: {rest}", self.name);
        if self.format != FORMAT_3 {
            out.push(Diagnostic::error("format", None, Some(&at("format")), format!("a token set is format {FORMAT_3}")));
        }
        if self.kind != "tokens" {
            out.push(Diagnostic::error("format", None, Some(&at("kind")), "a token set's kind is `tokens`"));
        }
        if self.name.trim().is_empty() {
            out.push(Diagnostic::error("name", None, Some("name"), "the token set needs a name"));
        }
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        for (group, tokens) in self.groups.iter() {
            if !group.is_empty() && !snake_name(group) {
                out.push(Diagnostic::error("token-name", None, Some(&at(group)), format!("group `{group}` must be snake case")));
            }
            for (token, kind) in tokens.iter() {
                let here = at(&format!("{group}.{token}"));
                if !snake_name(token) {
                    out.push(Diagnostic::error("token-name", None, Some(&here), format!("token `{token}` must be snake case")));
                }
                if !manifest.token_kinds.contains(kind) {
                    out.push(Diagnostic::error(
                        "token-kind",
                        None,
                        Some(&here),
                        format!("`{kind}` is not a token kind ({})", manifest.token_kinds.join(", ")),
                    ));
                }
                let name = set_token(group, token);
                if let Some(other) = seen.insert(name.clone(), format!("{group}.{token}")) {
                    out.push(Diagnostic::error(
                        "token-clash",
                        None,
                        Some(&here),
                        format!("`{group}.{token}` and `{other}` are both `{name}` at run time"),
                    ));
                }
            }
        }
        out
    }
}

/// A token-set token's runtime name: `<group>-<token>`, kebab case. A token
/// at the top of a set written in Rust with no prefix is in the group `""`,
/// and its name is its own; a design file's tokens are always in a named
/// group ([`TokenSetOp::SetToken`]).
pub fn set_token(group: &str, token: &str) -> String {
    if group.is_empty() {
        return token.replace('_', "-");
    }
    format!("{}-{}", group.replace('_', "-"), token.replace('_', "-"))
}

fn snake_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase()) && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn kebab_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase()) && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

// ---- the theme ------------------------------------------------------------

/// Token name → value in the model's value forms (`{"color": …}`,
/// `{"px": 4}`, `{"number": 1.45}`).
pub type Values = BTreeMap<String, Json>;

/// Group → member → tone token → value.
pub type ToneValues = BTreeMap<String, BTreeMap<String, Values>>;

/// One theme file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    pub format: u32,
    /// Always `theme`.
    pub kind: String,
    pub name: String,
    /// The theme this one extends (§4.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends: Option<String>,
    /// Values every mode shares.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tokens: Values,
    #[serde(default, skip_serializing_if = "OrderedMap::is_empty")]
    pub modes: OrderedMap<Mode>,
    /// `system` (follow the OS) or a mode name. When absent: `system` if
    /// the theme has a light and a dark mode, else its first mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_mode: Option<String>,
    #[serde(default, skip_serializing_if = "OrderedMap::is_empty")]
    pub tones: OrderedMap<ToneGroupDecl>,
    /// Token or tone pattern (`intent.*.hover-bg`) → formula.
    #[serde(default, skip_serializing_if = "OrderedMap::is_empty")]
    pub derive: OrderedMap<String>,
}

/// One mode: its colour scheme and the values it overrides.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mode {
    /// `light`, `dark`, or absent (`null`) for a mode reachable only by
    /// explicit selection. In an extension, absent keeps the base's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tokens: Values,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tones: ToneValues,
}

/// A tone group: the tokens every member defines, and the members.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToneGroupDecl {
    /// May be left out by an extension that only adds members.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tokens: Vec<String>,
    #[serde(default, skip_serializing_if = "OrderedMap::is_empty")]
    pub members: OrderedMap<Values>,
}

impl Theme {
    pub fn load(json: &str) -> Result<Theme, String> {
        serde_json::from_str(json).map_err(|e| format!("theme: {e}"))
    }

    /// The file's text: pretty JSON with a trailing newline.
    pub fn save(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("a theme serializes");
        s.push('\n');
        s
    }
}

/// Where [`resolve`] finds themes: each with the token set of the project
/// it belongs to (an extended theme from another package brings its own).
pub trait ThemeLibrary {
    fn theme(&self, name: &str) -> Option<(&Theme, &TokenSet)>;
}

/// A [`ThemeLibrary`] held in memory.
#[derive(Clone, Debug, Default)]
pub struct Library {
    entries: Vec<(Theme, TokenSet)>,
}

impl Library {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add (or replace, by name) a theme with its token set.
    pub fn add(&mut self, theme: Theme, tokens: TokenSet) -> &mut Self {
        self.entries.retain(|(t, _)| t.name != theme.name);
        self.entries.push((theme, tokens));
        self
    }

    /// `themes`, each with its own token set when it is written in Rust
    /// (`rust`, by the theme's name), else with the project's, `tokens`. A
    /// project without one has no tokens but its Rust themes', so a file's
    /// theme can give a value only to those of the theme it extends.
    pub fn of(tokens: Option<&TokenSet>, themes: &[Theme], rust: &BTreeMap<String, TokenSet>) -> Library {
        let none = TokenSet { format: FORMAT_3, kind: "tokens".into(), name: "Tokens".into(), groups: OrderedMap::new() };
        let own = tokens.unwrap_or(&none);
        let mut lib = Library::new();
        for theme in themes {
            lib.add(theme.clone(), rust.get(&theme.name).unwrap_or(own).clone());
        }
        lib
    }
}

impl ThemeLibrary for Library {
    fn theme(&self, name: &str) -> Option<(&Theme, &TokenSet)> {
        self.entries.iter().find(|(t, _)| t.name == name).map(|(t, s)| (t, s))
    }
}

// ---- the resolved theme ---------------------------------------------------

/// Which mode an app starts in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefaultMode {
    /// The mode whose scheme the OS reports, followed live.
    System,
    Mode(String),
}

/// One mode with every value resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedMode {
    pub name: String,
    pub scheme: Option<String>,
    /// Runtime token name → value, tone tokens and derived ones included
    /// (a derived value is `{"color": "#RRGGBB[AA]"}`).
    pub values: Values,
    /// The formula each derived value came from, by the token's runtime
    /// name, as the theme has it: `*` is the token's own tone.
    pub formulas: BTreeMap<String, String>,
}

/// A theme with its `extends` chain, modes and formulas resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedTheme {
    pub name: String,
    /// Every token's kind by runtime name: the token sets along the chain
    /// and the tone tokens.
    pub kinds: BTreeMap<String, String>,
    pub groups: BTreeMap<String, ToneGroup>,
    pub modes: Vec<ResolvedMode>,
    pub default_mode: DefaultMode,
}

impl ResolvedTheme {
    pub fn mode(&self, name: &str) -> Option<&ResolvedMode> {
        self.modes.iter().find(|m| m.name == name)
    }
}

impl Scope for ResolvedTheme {
    fn token_kind(&self, name: &str) -> Option<String> {
        self.kinds.get(name).cloned()
    }

    fn tone_group(&self, group: &str) -> Option<ToneGroup> {
        self.groups.get(group).cloned()
    }
}

/// The tone group as the chain merged it.
#[derive(Default)]
struct MergedGroup {
    tokens: Vec<String>,
    members: OrderedMap<Values>,
}

#[derive(Default)]
struct MergedMode {
    scheme: Option<String>,
    tokens: Values,
    tones: ToneValues,
}

/// A `derive` key.
enum Target {
    Token(String),
    /// `group.*.token` (member `None`) or `group.member.token`.
    Tone { group: String, member: Option<String>, token: String },
}

/// Resolve theme `name` through its `extends` chain and check it. `None`
/// when there is no chain to resolve (an unknown theme or a cycle); the
/// findings say why. A `Some` with error findings is a best effort and
/// must not be installed or generated.
pub fn resolve(name: &str, lib: &dyn ThemeLibrary, manifest: &Manifest) -> (Option<ResolvedTheme>, Vec<Diagnostic>) {
    let mut out = Vec::new();
    let Some(chain) = chain(name, lib, &mut out) else { return (None, out) };
    let mut r = Resolver { m: manifest, out, kinds: BTreeMap::new() };
    let theme = r.run(name, &chain);
    (Some(theme), r.out)
}

/// The chain, base first.
fn chain<'a>(name: &str, lib: &'a dyn ThemeLibrary, out: &mut Vec<Diagnostic>) -> Option<Vec<(&'a Theme, &'a TokenSet)>> {
    let mut chain = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut at = name.to_string();
    loop {
        if seen.contains(&at) {
            seen.push(at);
            out.push(Diagnostic::error(
                "extends-cycle",
                None,
                Some(&format!("{name}: extends")),
                format!("`extends` never ends: {}", seen.join(" → ")),
            ));
            return None;
        }
        let Some((theme, set)) = lib.theme(&at) else {
            let msg = match seen.last() {
                Some(from) => format!("`{from}` extends `{at}`, which isn't a known theme"),
                None => format!("no theme `{at}`"),
            };
            out.push(Diagnostic::error("unknown-theme", None, Some(&format!("{name}: extends")), msg));
            return None;
        };
        seen.push(at.clone());
        chain.push((theme, set));
        match &theme.extends {
            Some(base) => at = base.clone(),
            None => break,
        }
    }
    chain.reverse();
    Some(chain)
}

struct Resolver<'m> {
    m: &'m Manifest,
    out: Vec<Diagnostic>,
    /// The token sets' tokens along the chain.
    kinds: BTreeMap<String, String>,
}

impl Resolver<'_> {
    fn err(&mut self, code: &str, at: String, msg: impl Into<String>) {
        self.out.push(Diagnostic::error(code, None, Some(&at), msg));
    }

    fn run(&mut self, name: &str, chain: &[(&Theme, &TokenSet)]) -> ResolvedTheme {
        // Token sets: each checked once, then their union.
        let mut sets_seen: Vec<&TokenSet> = Vec::new();
        for (_, set) in chain {
            if sets_seen.contains(set) {
                continue;
            }
            sets_seen.push(set);
            let found = set.check(self.m);
            self.out.extend(found);
            for (token, kind) in set.tokens() {
                match self.kinds.get(&token) {
                    Some(k) if *k != kind => self.err(
                        "token-kind",
                        format!("{}: {token}", set.name),
                        format!("`{token}` is a {k} token in one token set and a {kind} token in `{}`", set.name),
                    ),
                    Some(_) => {}
                    None => {
                        self.kinds.insert(token, kind);
                    }
                }
            }
        }

        // Merge base first.
        let mut shared: Values = Values::new();
        let mut modes: OrderedMap<MergedMode> = OrderedMap::new();
        let mut groups: OrderedMap<MergedGroup> = OrderedMap::new();
        let mut derive: OrderedMap<(String, String)> = OrderedMap::new();
        let mut default_mode: Option<(String, String)> = None;
        for (theme, _) in chain {
            self.header(theme);
            for (k, v) in &theme.tokens {
                self.set_value(&theme.name, "tokens", k, v);
                shared.insert(k.clone(), v.clone());
            }
            for (gname, g) in theme.tones.iter() {
                let here = format!("{}: tones.{gname}", theme.name);
                if !kebab_name(gname) {
                    self.err("token-name", here.clone(), format!("tone group `{gname}` must be lower case, digits and `-`"));
                }
                if groups.get(gname).is_none() {
                    groups.insert(gname, MergedGroup::default());
                }
                let merged = groups.get_mut(gname).expect("inserted");
                for t in &g.tokens {
                    if !merged.tokens.contains(t) {
                        merged.tokens.push(t.clone());
                    }
                }
                for (member, values) in g.members.iter() {
                    if merged.members.get(member).is_none() {
                        merged.members.insert(member, Values::new());
                    }
                    let slot = merged.members.get_mut(member).expect("inserted");
                    for (k, v) in values {
                        slot.insert(k.clone(), v.clone());
                    }
                }
                let names: Vec<String> = merged.tokens.clone();
                let members: Vec<(String, Vec<String>)> =
                    g.members.iter().map(|(m, v)| (m.to_string(), v.keys().cloned().collect())).collect();
                for t in &names {
                    if !kebab_name(t) {
                        self.err("token-name", here.clone(), format!("tone token `{t}` must be lower case, digits and `-`"));
                    }
                }
                if names.is_empty() {
                    self.err("tone-group", here.clone(), format!("tone group `{gname}` lists no tokens"));
                }
                for (member, keys) in members {
                    if !kebab_name(&member) {
                        self.err("token-name", format!("{here}.{member}"), format!("tone `{member}` must be lower case, digits and `-`"));
                    }
                    for k in keys {
                        if !names.contains(&k) {
                            self.err(
                                "unknown-tone-token",
                                format!("{here}.{member}.{k}"),
                                format!("`{k}` is not one of the `{gname}` group's tokens ({})", names.join(", ")),
                            );
                        }
                    }
                }
            }
            for (mname, mode) in theme.modes.iter() {
                let here = format!("{}: modes.{mname}", theme.name);
                if let Some(s) = &mode.scheme {
                    if s != "light" && s != "dark" {
                        self.err("scheme", here.clone(), format!("a mode's scheme is `light`, `dark` or null, not `{s}`"));
                    }
                }
                for (k, v) in &mode.tokens {
                    self.set_value(&theme.name, &format!("modes.{mname}.tokens"), k, v);
                }
                if modes.get(mname).is_none() {
                    modes.insert(mname, MergedMode::default());
                }
                let merged = modes.get_mut(mname).expect("inserted");
                if mode.scheme.is_some() {
                    merged.scheme = mode.scheme.clone();
                }
                merged.tokens.extend(mode.tokens.iter().map(|(k, v)| (k.clone(), v.clone())));
                for (g, members) in &mode.tones {
                    for (member, values) in members {
                        merged.tones.entry(g.clone()).or_default().entry(member.clone()).or_default().extend(values.clone());
                    }
                }
            }
            for (key, formula) in theme.derive.iter() {
                derive.insert(key, (formula.clone(), theme.name.clone()));
            }
            if let Some(d) = &theme.default_mode {
                default_mode = Some((d.clone(), theme.name.clone()));
            }
        }

        // Mode tones may only override what the groups declare.
        for (mname, mode) in modes.iter() {
            for (g, members) in &mode.tones {
                let here = format!("{name}: modes.{mname}.tones.{g}");
                let Some(group) = groups.get(g) else {
                    self.err("unknown-tone-group", here, format!("the theme has no tone group `{g}`"));
                    continue;
                };
                for (member, values) in members {
                    if group.members.get(member).is_none() {
                        self.err(
                            "unknown-tone",
                            format!("{here}.{member}"),
                            format!("`{member}` is not a tone of `{g}`; a mode overrides tones, it can't add one"),
                        );
                        continue;
                    }
                    for k in values.keys() {
                        if !group.tokens.contains(k) {
                            self.err(
                                "unknown-tone-token",
                                format!("{here}.{member}.{k}"),
                                format!("`{k}` is not one of the `{g}` group's tokens ({})", group.tokens.join(", ")),
                            );
                        }
                    }
                }
            }
        }

        // Tone token kinds: what their values hold, the same across members.
        let mut kinds = self.kinds.clone();
        let mut tone_kinds: BTreeMap<(String, String), String> = BTreeMap::new();
        for (g, group) in groups.iter() {
            for (member, values) in group.members.iter() {
                for (k, v) in values {
                    self.tone_value(name, g, member, k, v, &mut tone_kinds);
                }
            }
        }
        for (mname, mode) in modes.iter() {
            for (g, members) in &mode.tones {
                for (member, values) in members {
                    for (k, v) in values {
                        self.tone_value(&format!("{name}: modes.{mname}"), g, member, k, v, &mut tone_kinds);
                    }
                }
            }
        }

        // Derive targets, and the formulas parsed once.
        let mut formulas: Vec<(Target, Formula, String)> = Vec::new();
        for (key, (src, from)) in derive.iter() {
            let here = format!("{from}: derive.{key}");
            let target = match parse_target(key) {
                Ok(t) => t,
                Err(e) => {
                    self.err("derive", here, e);
                    continue;
                }
            };
            let formula = match Formula::parse(src) {
                Ok(f) => f,
                Err(e) => {
                    self.err("derive", here, e);
                    continue;
                }
            };
            match &target {
                Target::Token(t) => {
                    match self.kinds.get(t) {
                        None => self.err("derive", here.clone(), format!("`{t}` is not in the token set")),
                        Some(k) if k != "color" => {
                            self.err("derive", here.clone(), format!("`{t}` is a {k} token; formulas compute colours"))
                        }
                        _ => {}
                    }
                    if !formula.star_groups().is_empty() {
                        self.err("derive", here.clone(), format!("`*` stands for a tone, so `{key}` must be a tone pattern"));
                    }
                }
                Target::Tone { group, member, token } => {
                    match groups.get(group) {
                        None => self.err("derive", here.clone(), format!("the theme has no tone group `{group}`")),
                        Some(g) => {
                            if !g.tokens.contains(token) {
                                self.err(
                                    "derive",
                                    here.clone(),
                                    format!("`{token}` is not one of the `{group}` group's tokens ({})", g.tokens.join(", ")),
                                );
                            }
                            if let Some(m) = member {
                                if g.members.get(m).is_none() {
                                    self.err("derive", here.clone(), format!("`{m}` is not a tone of `{group}`"));
                                }
                            }
                        }
                    }
                    for sg in formula.star_groups() {
                        if member.is_some() || sg != group {
                            self.err("derive", here.clone(), format!("`{sg}.*` in `{key}`: `*` reads the tone being derived, in the same group"));
                        }
                    }
                    tone_kinds.entry((group.clone(), token.clone())).or_insert_with(|| "color".into());
                }
            }
            formulas.push((target, formula, here));
        }
        for ((g, token), kind) in &tone_kinds {
            if *kind != "color" && formulas.iter().any(|(t, _, _)| matches!(t, Target::Tone { group, token: tk, .. } if group == g && tk == token)) {
                self.err("derive", format!("{name}: derive"), format!("`{g}.*.{token}` holds {kind} values; formulas compute colours"));
            }
        }

        // Every tone token's runtime name and kind.
        let mut public_groups = BTreeMap::new();
        for (g, group) in groups.iter() {
            for member in group.members.keys() {
                for token in &group.tokens {
                    let runtime = tone_token(g, member, token);
                    let kind = tone_kinds.get(&(g.to_string(), token.clone())).cloned().unwrap_or_else(|| "color".into());
                    if kinds.contains_key(&runtime) {
                        self.err(
                            "token-clash",
                            format!("{name}: tones.{g}.{member}.{token}"),
                            format!("tone token `{runtime}` has the name of a token-set token"),
                        );
                    }
                    kinds.insert(runtime, kind);
                }
            }
            public_groups.insert(
                g.to_string(),
                ToneGroup { members: group.members.keys().map(String::from).collect(), tokens: group.tokens.clone() },
            );
        }
        // Formulas read only tokens that exist.
        for (target, formula, here) in &formulas {
            let members: Vec<Option<String>> = match target {
                Target::Tone { group, member: None, .. } => {
                    groups.get(group).map(|g| g.members.keys().map(|m| Some(m.to_string())).collect()).unwrap_or_default()
                }
                _ => vec![None],
            };
            for member in members {
                match formula.refs(member.as_deref()) {
                    Err(e) => self.err("derive", here.clone(), e),
                    Ok(refs) => {
                        for r in refs {
                            match kinds.get(&r) {
                                None => self.err("derive", here.clone(), format!("the formula reads `{r}`, which is not a token")),
                                Some(k) if k != "color" => {
                                    self.err("derive", here.clone(), format!("the formula reads `{r}`, a {k} token; formulas mix colours"))
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }

        // Modes.
        if modes.is_empty() {
            self.err("no-modes", format!("{name}: modes"), "the theme has no modes; add one, such as `light` with \"scheme\": \"light\"");
        }
        let mut by_scheme: BTreeMap<&str, &str> = BTreeMap::new();
        for (mname, mode) in modes.iter() {
            if let Some(s) = mode.scheme.as_deref() {
                if let Some(other) = by_scheme.insert(s, mname) {
                    self.err("scheme", format!("{name}: modes.{mname}"), format!("modes `{other}` and `{mname}` both have the {s} scheme"));
                }
            }
        }
        let has_both = by_scheme.contains_key("light") && by_scheme.contains_key("dark");
        let default_mode = match default_mode {
            Some((d, from)) if d == "system" => {
                if !has_both {
                    self.err("default-mode", format!("{from}: default_mode"), "`system` follows the OS, so the theme needs a light and a dark mode");
                }
                DefaultMode::System
            }
            Some((d, from)) => {
                if modes.get(&d).is_none() {
                    self.err("default-mode", format!("{from}: default_mode"), format!("no mode `{d}`"));
                }
                DefaultMode::Mode(d)
            }
            None if has_both => DefaultMode::System,
            None => DefaultMode::Mode(modes.keys().next().unwrap_or_default().to_string()),
        };

        let mut resolved = Vec::new();
        for (mname, mode) in modes.iter() {
            let (values, derived) = self.mode_values(name, mname, mode, &shared, &groups, &formulas, &kinds);
            let formulas = derived.into_iter().filter_map(|(token, key)| Some((token, derive.get(&key)?.0.clone()))).collect();
            resolved.push(ResolvedMode { name: mname.to_string(), scheme: mode.scheme.clone(), values, formulas });
        }

        ResolvedTheme { name: name.to_string(), kinds, groups: public_groups, modes: resolved, default_mode }
    }

    fn header(&mut self, theme: &Theme) {
        let at = |rest: &str| format!("{}: {rest}", theme.name);
        if theme.format != FORMAT_3 {
            self.err("format", at("format"), format!("a theme is format {FORMAT_3}"));
        }
        if theme.kind != "theme" {
            self.err("format", at("kind"), "a theme's kind is `theme`");
        }
        if theme.name.trim().is_empty() {
            self.err("name", "name".into(), "the theme needs a name");
        }
    }

    /// A token-set value where `theme` sets it: the token exists and the
    /// value has its kind.
    fn set_value(&mut self, theme: &str, place: &str, token: &str, v: &Json) {
        let here = format!("{theme}: {place}.{token}");
        let Some(kind) = self.kinds.get(token).cloned() else {
            return self.err("unknown-token", here, format!("`{token}` is not in the token set"));
        };
        if let Err(e) = value_of_kind(v, &kind, self.m) {
            self.err("token-kind", here, format!("`{token}` is a {kind} token: {e}"));
        }
    }

    /// A tone value: a valid colour, length or number, of one kind across
    /// the group's members.
    fn tone_value(&mut self, at: &str, g: &str, member: &str, token: &str, v: &Json, kinds: &mut BTreeMap<(String, String), String>) {
        let here = format!("{at}: tones.{g}.{member}.{token}");
        let kind = infer_kind(v);
        if let Err(e) = value_of_kind(v, kind, self.m) {
            return self.err("token-kind", here, e);
        }
        match kinds.get(&(g.to_string(), token.to_string())) {
            Some(k) if k != kind => {
                let k = k.clone();
                self.err("token-kind", here, format!("`{g}` tones' `{token}` holds {k} values elsewhere; this is a {kind}"))
            }
            Some(_) => {}
            None => {
                kinds.insert((g.to_string(), token.to_string()), kind.to_string());
            }
        }
    }

    /// One mode's values: direct ones, then formulas, then completeness. And
    /// the `derive` key of each token a formula gave.
    #[allow(clippy::too_many_arguments)]
    fn mode_values(
        &mut self,
        theme: &str,
        mname: &str,
        mode: &MergedMode,
        shared: &Values,
        groups: &OrderedMap<MergedGroup>,
        formulas: &[(Target, Formula, String)],
        kinds: &BTreeMap<String, String>,
    ) -> (Values, Vec<(String, String)>) {
        let mut values = shared.clone();
        values.extend(mode.tokens.iter().map(|(k, v)| (k.clone(), v.clone())));
        for (g, group) in groups.iter() {
            for (member, base) in group.members.iter() {
                let over = mode.tones.get(g).and_then(|m| m.get(member));
                for (k, v) in base.iter().chain(over.into_iter().flatten()) {
                    values.insert(tone_token(g, member, k), v.clone());
                }
            }
        }
        // Formulas for keys with no direct value; the later key wins when
        // two cover one token (a concrete key over a pattern is the
        // author's to order).
        let mut pending: BTreeMap<String, (usize, Option<String>)> = BTreeMap::new();
        for (i, (target, _, _)) in formulas.iter().enumerate() {
            match target {
                Target::Token(t) => {
                    if !values.contains_key(t) {
                        pending.insert(t.clone(), (i, None));
                    }
                }
                Target::Tone { group, member, token } => {
                    let Some(g) = groups.get(group) else { continue };
                    let members: Vec<String> = match member {
                        Some(m) => vec![m.clone()],
                        None => g.members.keys().map(String::from).collect(),
                    };
                    for m in members {
                        let runtime = tone_token(group, &m, token);
                        if !values.contains_key(&runtime) {
                            pending.insert(runtime, (i, Some(m)));
                        }
                    }
                }
            }
        }
        let mut computing = BTreeSet::new();
        let keys: Vec<String> = pending.keys().cloned().collect();
        for key in keys {
            let mut cx = Eval { values: &mut values, pending: &pending, formulas, computing: &mut computing };
            if let Err(e) = cx.get(&key) {
                let (i, _) = pending[&key];
                self.err("derive", format!("{} (mode `{mname}`)", formulas[i].2), e);
            }
        }
        // Completeness: every token has a value in this mode.
        for (token, _) in kinds.iter() {
            if !values.contains_key(token) {
                self.err(
                    "missing-value",
                    format!("{theme}: modes.{mname}"),
                    format!("mode `{mname}` has no value for `{token}` (shared, the mode's own, inherited or derived)"),
                );
            }
        }
        let key = |i: usize| match &formulas[i].0 {
            Target::Token(t) => t.clone(),
            Target::Tone { group, member, token } => format!("{group}.{}.{token}", member.as_deref().unwrap_or("*")),
        };
        (values, pending.into_iter().map(|(token, (i, _))| (token, key(i))).collect())
    }
}

/// Computes pending formulas on demand, so a formula may read another
/// formula's result; a loop is reported.
struct Eval<'a> {
    values: &'a mut Values,
    pending: &'a BTreeMap<String, (usize, Option<String>)>,
    formulas: &'a [(Target, Formula, String)],
    computing: &'a mut BTreeSet<String>,
}

impl Eval<'_> {
    fn get(&mut self, name: &str) -> Result<Srgb8, String> {
        if let Some(v) = self.values.get(name) {
            let c = v.get("color").and_then(Json::as_str).ok_or_else(|| format!("`{name}` is not a colour"))?;
            return Srgb8::parse(c).ok_or_else(|| format!("a formula can't read `{name}`'s colour `{c}`; give it as #RRGGBB or #RRGGBBAA"));
        }
        let Some((i, member)) = self.pending.get(name).cloned() else {
            return Err(format!("`{name}` has no value in this mode"));
        };
        if !self.computing.insert(name.to_string()) {
            return Err(format!("formulas loop through `{name}`"));
        }
        let formulas = self.formulas;
        let formula = &formulas[i].1;
        let result = formula.eval(member.as_deref(), &mut |r| self.get(r));
        self.computing.remove(name);
        let c = result?;
        self.values.insert(name.to_string(), serde_json::json!({ "color": c.to_hex() }));
        Ok(c)
    }
}

fn parse_target(key: &str) -> Result<Target, String> {
    if !key.contains('.') {
        return Ok(Target::Token(key.to_string()));
    }
    let parts: Vec<&str> = key.split('.').collect();
    match parts[..] {
        [group, member, token] if !group.is_empty() && !member.is_empty() && !token.is_empty() => Ok(Target::Tone {
            group: group.into(),
            member: (member != "*").then(|| member.to_string()),
            token: token.into(),
        }),
        _ => Err(format!("`{key}`: a derive key is a token name or <group>.<tone or *>.<token>")),
    }
}

/// The kind a tone value's form says it is.
fn infer_kind(v: &Json) -> &'static str {
    match v.as_object().and_then(|o| (o.len() == 1).then(|| o.keys().next()).flatten()).map(String::as_str) {
        Some("color") => "color",
        Some("number") => "number",
        _ => "length",
    }
}

/// Check `v` is a value of token kind `kind`: `{"color": s}`,
/// `{"number": n}`, or a `Length` in its style-value form. A theme value
/// is a literal: it can't name another token (that's a formula's job).
fn value_of_kind(v: &Json, kind: &str, m: &Manifest) -> Result<(), String> {
    let shape = match kind {
        "color" => Shape::Color,
        "number" => Shape::Number { integer: false },
        _ => Shape::Named { name: "Length".into() },
    };
    // Tokenized, so a `{"token": …}` reaches the callback and gets the
    // explanation below instead of a shape error.
    let shape = Shape::Tokenized { of: Box::new(shape) };
    let mut named_token = None;
    check_value(v, &shape, m, true, &mut |t, _| named_token = Some(t.to_string()))?;
    match named_token {
        Some(t) => Err(format!("a theme value is a literal, not the token `{t}`; use `derive` to compute one token from another")),
        None => Ok(()),
    }
}

// ---- edit operations ------------------------------------------------------

/// One edit to a token set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TokenSetOp {
    /// Add a token, or change its kind.
    SetToken { group: String, token: String, kind: String },
    /// Remove a token (and its group when it was the last).
    RemoveToken { group: String, token: String },
    SetName { name: String },
}

/// Apply `ops` all-or-nothing: on the first that fails `set` is untouched
/// and the error names that op.
pub fn apply_token_set(set: &mut TokenSet, ops: &[TokenSetOp]) -> Result<(), String> {
    let mut next = set.clone();
    for (i, op) in ops.iter().enumerate() {
        let fail = |e: String| format!("op {i}: {e}");
        match op {
            TokenSetOp::SetToken { group, token, kind } => {
                if group.is_empty() {
                    return Err(fail(format!("token `{token}` needs a group")));
                }
                if next.groups.get(group).is_none() {
                    next.groups.insert(group.clone(), OrderedMap::new());
                }
                next.groups.get_mut(group).expect("inserted").insert(token.clone(), kind.clone());
            }
            TokenSetOp::RemoveToken { group, token } => {
                let g = next.groups.get_mut(group).ok_or_else(|| fail(format!("no group `{group}`")))?;
                g.remove(token).ok_or_else(|| fail(format!("no token `{group}.{token}`")))?;
                if g.is_empty() {
                    next.groups.remove(group);
                }
            }
            TokenSetOp::SetName { name } => next.name = name.clone(),
        }
    }
    *set = next;
    Ok(())
}

/// One edit to a theme. `mode` absent means the shared values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ThemeOp {
    /// Set a token's value, shared or in one mode.
    SetToken {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        token: String,
        value: Json,
    },
    UnsetToken {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        token: String,
    },
    /// Add a mode, or change its scheme.
    SetMode {
        mode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scheme: Option<String>,
    },
    RemoveMode { mode: String },
    /// Add a tone group, or replace its token list.
    SetToneGroup { group: String, tokens: Vec<String> },
    RemoveToneGroup { group: String },
    /// Set a tone token's value: the member's (adding the member when
    /// new), or a mode's override.
    SetTone {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        group: String,
        member: String,
        token: String,
        value: Json,
    },
    UnsetTone {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        group: String,
        member: String,
        token: String,
    },
    RemoveToneMember { group: String, member: String },
    SetDerive { key: String, formula: String },
    UnsetDerive { key: String },
    /// `name`, `extends` or `default_mode`; `value` absent clears the
    /// optional ones.
    SetField {
        field: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
}

/// Apply `ops` all-or-nothing: on the first that fails `theme` is
/// untouched and the error names that op. The result is checked by
/// [`resolve`], not here.
pub fn apply_theme(theme: &mut Theme, ops: &[ThemeOp]) -> Result<(), String> {
    let mut next = theme.clone();
    for (i, op) in ops.iter().enumerate() {
        apply_one(&mut next, op).map_err(|e| format!("op {i}: {e}"))?;
    }
    *theme = next;
    Ok(())
}

fn apply_one(t: &mut Theme, op: &ThemeOp) -> Result<(), String> {
    fn mode<'a>(t: &'a mut Theme, name: &str) -> Result<&'a mut Mode, String> {
        t.modes.get_mut(name).ok_or_else(|| format!("no mode `{name}`"))
    }
    match op {
        ThemeOp::SetToken { mode: None, token, value } => {
            t.tokens.insert(token.clone(), value.clone());
        }
        ThemeOp::SetToken { mode: Some(m), token, value } => {
            mode(t, m)?.tokens.insert(token.clone(), value.clone());
        }
        ThemeOp::UnsetToken { mode: None, token } => {
            t.tokens.remove(token).ok_or_else(|| format!("no shared value for `{token}`"))?;
        }
        ThemeOp::UnsetToken { mode: Some(m), token } => {
            mode(t, m)?.tokens.remove(token).ok_or_else(|| format!("mode `{m}` sets no `{token}`"))?;
        }
        ThemeOp::SetMode { mode: m, scheme } => match t.modes.get_mut(m) {
            Some(existing) => existing.scheme = scheme.clone(),
            None => {
                t.modes.insert(m.clone(), Mode { scheme: scheme.clone(), ..Mode::default() });
            }
        },
        ThemeOp::RemoveMode { mode: m } => {
            t.modes.remove(m).ok_or_else(|| format!("no mode `{m}`"))?;
        }
        ThemeOp::SetToneGroup { group, tokens } => match t.tones.get_mut(group) {
            Some(g) => g.tokens = tokens.clone(),
            None => {
                t.tones.insert(group.clone(), ToneGroupDecl { tokens: tokens.clone(), members: OrderedMap::new() });
            }
        },
        ThemeOp::RemoveToneGroup { group } => {
            t.tones.remove(group).ok_or_else(|| format!("no tone group `{group}`"))?;
        }
        ThemeOp::SetTone { mode: None, group, member, token, value } => {
            // An extension may add a member to a group it inherits.
            if t.tones.get(group).is_none() {
                t.tones.insert(group.clone(), ToneGroupDecl::default());
            }
            let g = t.tones.get_mut(group).expect("inserted");
            if g.members.get(member).is_none() {
                g.members.insert(member.clone(), Values::new());
            }
            g.members.get_mut(member).expect("inserted").insert(token.clone(), value.clone());
        }
        ThemeOp::SetTone { mode: Some(m), group, member, token, value } => {
            mode(t, m)?.tones.entry(group.clone()).or_default().entry(member.clone()).or_default().insert(token.clone(), value.clone());
        }
        ThemeOp::UnsetTone { mode: None, group, member, token } => {
            let values = t.tones.get_mut(group).and_then(|g| g.members.get_mut(member));
            values.and_then(|v| v.remove(token)).ok_or_else(|| format!("`{group}.{member}` sets no `{token}`"))?;
        }
        ThemeOp::UnsetTone { mode: Some(m), group, member, token } => {
            let md = mode(t, m)?;
            let members = md.tones.get_mut(group);
            let values = members.as_ref().and_then(|ms| ms.get(member)).is_some();
            if !values {
                return Err(format!("mode `{m}` sets no `{group}.{member}.{token}`"));
            }
            let ms = md.tones.get_mut(group).expect("checked");
            let v = ms.get_mut(member).expect("checked");
            v.remove(token).ok_or_else(|| format!("mode `{m}` sets no `{group}.{member}.{token}`"))?;
            if v.is_empty() {
                ms.remove(member);
            }
            if ms.is_empty() {
                md.tones.remove(group);
            }
        }
        ThemeOp::RemoveToneMember { group, member } => {
            let g = t.tones.get_mut(group).ok_or_else(|| format!("no tone group `{group}`"))?;
            g.members.remove(member).ok_or_else(|| format!("`{group}` has no tone `{member}`"))?;
            for (_, m) in t.modes.iter_mut() {
                if let Some(ms) = m.tones.get_mut(group) {
                    ms.remove(member);
                }
            }
        }
        ThemeOp::SetDerive { key, formula } => {
            Formula::parse(formula)?;
            t.derive.insert(key.clone(), formula.clone());
        }
        ThemeOp::UnsetDerive { key } => {
            t.derive.remove(key).ok_or_else(|| format!("no formula for `{key}`"))?;
        }
        ThemeOp::SetField { field, value } => match (field.as_str(), value) {
            ("name", Some(v)) => t.name = v.clone(),
            ("name", None) => return Err("a theme needs a name".into()),
            ("extends", v) => t.extends = v.clone(),
            ("default_mode", v) => t.default_mode = v.clone(),
            (other, _) => return Err(format!("`{other}` is not a field set_field changes (name, extends, default_mode)")),
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use serde_json::json;

    use super::*;
    use crate::check::Severity;
    use crate::v3::{check, Definition};

    fn manifest() -> &'static Manifest {
        static M: OnceLock<Manifest> = OnceLock::new();
        M.get_or_init(design_manifest::generate)
    }

    /// The spec's token set (§4.2).
    fn app_tokens() -> TokenSet {
        TokenSet::load(
            r#"{
              "format": 3, "kind": "tokens", "name": "AppTokens",
              "groups": {
                "color":   { "background": "color", "surface": "color", "text": "color", "text_muted": "color",
                             "border": "color", "primary": "color", "on_primary": "color", "danger": "color" },
                "spacing": { "xs": "length", "sm": "length", "md": "length", "lg": "length", "xl": "length" },
                "radius":  { "sm": "length", "md": "length", "pill": "length" },
                "type":    { "body_size": "length", "heading_size": "length", "body_line": "number" }
              }
            }"#,
        )
        .unwrap()
    }

    /// The spec's `brand` theme (§4.2). Kept as text: `serde_json::Value`
    /// sorts object keys, and mode order is the document's.
    const BRAND: &str = r##"{
          "format": 3, "kind": "theme", "name": "brand",
          "tokens": {
            "spacing-xs": {"px": 4}, "spacing-sm": {"px": 8}, "spacing-md": {"px": 12},
            "spacing-lg": {"px": 16}, "spacing-xl": {"px": 24},
            "radius-sm": {"px": 4}, "radius-md": {"px": 8}, "radius-pill": {"full": true},
            "type-body-size": {"px": 15}, "type-heading-size": {"px": 28}, "type-body-line": {"number": 1.45}
          },
          "modes": {
            "light": { "scheme": "light", "tokens": {
              "color-background": {"color": "#F7F8FA"}, "color-surface": {"color": "#FFFFFF"},
              "color-text": {"color": "#14161A"}, "color-text-muted": {"color": "#5B6270"},
              "color-border": {"color": "#DADDE3"}, "color-primary": {"color": "#3355FF"},
              "color-on-primary": {"color": "#FFFFFF"}, "color-danger": {"color": "#D12C3C"} } },
            "dark": { "scheme": "dark", "tokens": {
              "color-background": {"color": "#0F1115"}, "color-surface": {"color": "#171A20"},
              "color-text": {"color": "#ECEEF2"}, "color-text-muted": {"color": "#9AA1AE"},
              "color-border": {"color": "#2A2F38"}, "color-primary": {"color": "#7B93FF"},
              "color-on-primary": {"color": "#0F1115"}, "color-danger": {"color": "#FF6B78"} } }
          },
          "default_mode": "system"
        }"##;

    fn brand_json() -> Json {
        serde_json::from_str(BRAND).unwrap()
    }

    fn theme(j: Json) -> Theme {
        Theme::load(&j.to_string()).unwrap()
    }

    fn brand_with(f: impl FnOnce(&mut Json)) -> (Option<ResolvedTheme>, Vec<Diagnostic>) {
        let mut j = brand_json();
        f(&mut j);
        let mut lib = Library::new();
        lib.add(theme(j), app_tokens());
        resolve("brand", &lib, manifest())
    }

    fn errors(d: &[Diagnostic]) -> Vec<&Diagnostic> {
        d.iter().filter(|d| d.severity == Severity::Error).collect()
    }

    #[track_caller]
    fn refused(d: &[Diagnostic], code: &str, text: &str) {
        assert!(
            errors(d).iter().any(|e| e.code == code && e.message.contains(text)),
            "expected `{code}` containing {text:?}, got {d:#?}"
        );
    }

    /// The base theme an extension builds on: two intent tones, a
    /// derived hover shade.
    fn idea() -> (Theme, TokenSet) {
        let set = TokenSet::load(r#"{"format": 3, "kind": "tokens", "name": "IdeaTokens",
            "groups": {"color": {"surface": "color", "text": "color"}}}"#)
        .unwrap();
        let tone = |bg: &str, fg: &str| {
            json!({ "solid-bg": {"color": bg}, "solid-fg": {"color": fg}, "soft-bg": {"color": "#EEF1FF"},
                    "soft-fg": {"color": "#223399"}, "border": {"color": "#AABBFF"}, "ghost-fg": {"color": bg} })
        };
        let t = theme(json!({
          "format": 3, "kind": "theme", "name": "idea",
          "modes": {
            "light": { "scheme": "light", "tokens": { "color-surface": {"color": "#FFFFFF"}, "color-text": {"color": "#111111"} } },
            "dark":  { "scheme": "dark",  "tokens": { "color-surface": {"color": "#111111"}, "color-text": {"color": "#EEEEEE"} } }
          },
          "tones": { "intent": {
            "tokens": ["solid-bg", "solid-fg", "soft-bg", "soft-fg", "border", "hover-bg", "ghost-fg"],
            "members": { "primary": tone("#3355FF", "#FFFFFF"), "danger": tone("#D12C3C", "#FFFFFF") } } },
          "derive": { "intent.*.hover-bg": "mix(intent.*.solid-bg, black, 10%)" }
        }));
        (t, set)
    }

    /// The spec's `acme` (§4.3): extends `idea`, adds the `brand` tone and
    /// a dark override for it.
    fn acme_json() -> Json {
        json!({
          "format": 3, "kind": "theme", "name": "acme", "extends": "idea",
          "tones": {
            "intent": {
              "tokens": ["solid-bg", "solid-fg", "soft-bg", "soft-fg", "border", "hover-bg", "ghost-fg"],
              "members": {
                "brand": { "solid-bg": {"color": "#7A3CFF"}, "solid-fg": {"color": "#FFFFFF"},
                           "soft-bg": {"color": "#F0E8FF"}, "soft-fg": {"color": "#4B1FA8"},
                           "border": {"color": "#C9B0FF"}, "ghost-fg": {"color": "#5A2BD0"} }
              }
            }
          },
          "modes": { "dark": { "tones": { "intent": { "brand": { "solid-bg": {"color": "#9C6BFF"} } } } } },
          "derive": { "intent.*.hover-bg": "mix(intent.*.solid-bg, black, 10%)" }
        })
    }

    fn acme_lib(f: impl FnOnce(&mut Json)) -> Library {
        let mut j = acme_json();
        f(&mut j);
        let (base, base_set) = idea();
        let mut lib = Library::new();
        lib.add(base, base_set.clone());
        lib.add(theme(j), base_set);
        lib
    }

    fn value<'a>(r: &'a ResolvedTheme, mode: &str, token: &str) -> &'a Json {
        &r.mode(mode).unwrap().values[token]
    }

    // ---- §4.2 -----------------------------------------------------------

    #[test]
    fn the_spec_token_set_and_brand_theme_resolve() {
        let mut lib = Library::new();
        lib.add(Theme::load(BRAND).unwrap(), app_tokens());
        let (r, d) = resolve("brand", &lib, manifest());
        assert_eq!(errors(&d), Vec::<&Diagnostic>::new());
        let r = r.unwrap();
        assert_eq!(r.default_mode, DefaultMode::System);
        assert_eq!(r.modes.iter().map(|m| (m.name.as_str(), m.scheme.as_deref())).collect::<Vec<_>>(), [
            ("light", Some("light")),
            ("dark", Some("dark"))
        ]);
        // Shared values reach every mode; mode values stay per mode.
        assert_eq!(value(&r, "dark", "spacing-xs"), &json!({"px": 4}));
        assert_eq!(value(&r, "light", "color-text-muted"), &json!({"color": "#5B6270"}));
        assert_eq!(r.token_kind("type-body-line").as_deref(), Some("number"));
        assert_eq!(r.token_kind("color-text-muted").as_deref(), Some("color"));
        // The files save back unchanged.
        assert_eq!(serde_json::from_str::<Json>(&theme(brand_json()).save()).unwrap(), brand_json());
        assert_eq!(TokenSet::load(&app_tokens().save()).unwrap(), app_tokens());
    }

    /// T-2: a token with no value in one mode is refused, naming the mode
    /// and the token.
    #[test]
    fn a_missing_mode_value_is_refused() {
        let (_, d) = brand_with(|j| {
            j["modes"]["dark"]["tokens"].as_object_mut().unwrap().remove("color-border");
        });
        refused(&d, "missing-value", "mode `dark` has no value for `color-border`");
        assert_eq!(errors(&d).len(), 1, "{d:#?}");
        // A mode may override a shared token.
        let (r, d) = brand_with(|j| j["modes"]["dark"]["tokens"]["spacing-xs"] = json!({"px": 6}));
        assert_eq!(errors(&d), Vec::<&Diagnostic>::new());
        assert_eq!(value(r.as_ref().unwrap(), "dark", "spacing-xs"), &json!({"px": 6}));
        assert_eq!(value(r.as_ref().unwrap(), "light", "spacing-xs"), &json!({"px": 4}));
    }

    #[test]
    fn values_have_their_tokens_kind_and_name_a_token_of_the_set() {
        let (_, d) = brand_with(|j| j["tokens"]["spacing-xs"] = json!({"color": "#FFF"}));
        refused(&d, "token-kind", "`spacing-xs` is a length token");
        let (_, d) = brand_with(|j| j["tokens"]["type-body-line"] = json!({"px": 3}));
        refused(&d, "token-kind", "`type-body-line` is a number token");
        let (_, d) = brand_with(|j| j["modes"]["light"]["tokens"]["color-nope"] = json!({"color": "#FFF"}));
        refused(&d, "unknown-token", "`color-nope` is not in the token set");
        let (_, d) = brand_with(|j| j["tokens"]["spacing-xl"] = json!({"token": "spacing-lg"}));
        refused(&d, "token-kind", "use `derive`");
        // Any `Length` form the framework has is a length value.
        let (_, d) = brand_with(|j| j["tokens"]["spacing-xl"] = json!({"percent": 5}));
        assert_eq!(errors(&d), Vec::<&Diagnostic>::new());
    }

    #[test]
    fn modes_and_the_default_mode_are_checked() {
        let (_, d) = brand_with(|j| j["modes"]["dark"]["scheme"] = json!("dusk"));
        refused(&d, "scheme", "not `dusk`");
        let (_, d) = brand_with(|j| j["modes"]["dark"]["scheme"] = json!("light"));
        refused(&d, "scheme", "both have the light scheme");
        let (_, d) = brand_with(|j| j["default_mode"] = json!("sepia"));
        refused(&d, "default-mode", "no mode `sepia`");
        // `system` needs both schemes; a selection-only mode is fine.
        let (_, d) = brand_with(|j| j["modes"]["dark"]["scheme"] = Json::Null);
        refused(&d, "default-mode", "a light and a dark mode");
        // With no default, a theme without both schemes starts in its
        // first mode (document order).
        let mut t = Theme::load(BRAND).unwrap();
        t.modes.get_mut("dark").unwrap().scheme = None;
        t.default_mode = None;
        let mut lib = Library::new();
        lib.add(t, app_tokens());
        let (r, d) = resolve("brand", &lib, manifest());
        assert_eq!(errors(&d), Vec::<&Diagnostic>::new());
        assert_eq!(r.unwrap().default_mode, DefaultMode::Mode("light".into()));
        let (_, d) = brand_with(|j| {
            j.as_object_mut().unwrap().remove("modes");
            j.as_object_mut().unwrap().remove("default_mode");
        });
        refused(&d, "no-modes", "no modes");
    }

    #[test]
    fn token_sets_check_names_kinds_and_clashes() {
        let set = TokenSet::load(r#"{"format": 3, "kind": "tokens", "name": "T",
            "groups": {"color": {"Text": "color", "shadow": "shade"}, "color_text": {"x": "color"}, "color_text_": {}, "a": {"b_x": "number"}, "a_b": {"x": "number"}}}"#)
        .unwrap();
        let d = set.check(manifest());
        refused(&d, "token-name", "`Text` must be snake case");
        refused(&d, "token-kind", "`shade` is not a token kind");
        refused(&d, "token-clash", "both `a-b-x`");
        assert_eq!(set_token("type", "body_line"), "type-body-line");
    }

    // ---- §4.3, T-10 ----------------------------------------------------

    /// T-10: an extension adds a tone that a component's `tone` prop
    /// accepts and whose templates resolve; inherited and derived values
    /// fill every mode.
    #[test]
    fn an_extension_adds_a_tone_components_accept() {
        let lib = acme_lib(|_| {});
        let (r, d) = resolve("acme", &lib, manifest());
        assert_eq!(errors(&d), Vec::<&Diagnostic>::new());
        let r = r.unwrap();
        // The extension's tone comes after the base's.
        let members = &r.groups["intent"].members;
        assert_eq!(members.len(), 3);
        assert!(members.contains(&"primary".into()) && members.contains(&"danger".into()));
        assert_eq!(members.last().map(String::as_str), Some("brand"));
        // Inherited from `idea`.
        assert_eq!(value(&r, "dark", "color-surface"), &json!({"color": "#111111"}));
        // Derived per mode, after the dark override: 0x7A·0.9 = 109.8 → 0x6E,
        // 0x3C·0.9 = 54 → 0x36, 0xFF·0.9 = 229.5 → 0xE6.
        assert_eq!(value(&r, "light", "intent-brand-hover-bg"), &json!({"color": "#6E36E6"}));
        assert_eq!(value(&r, "dark", "intent-brand-solid-bg"), &json!({"color": "#9C6BFF"}));
        assert_eq!(value(&r, "dark", "intent-brand-hover-bg"), &json!({"color": "#8C60E6"}));
        assert_eq!(value(&r, "light", "intent-primary-hover-bg"), &json!({"color": "#2E4DE6"}));

        let pill = Definition::load(
            &json!({
              "format": 3, "kind": "component", "name": "TonePill",
              "props": [
                { "name": "label", "type": "text", "default": {"text": ""}, "label": true },
                { "name": "tone", "type": {"tone": "intent"}, "default": {"tone": "brand"} }
              ],
              "sheets": { "root": {
                "base": { "background": {"token": "intent-{tone}-solid-bg"}, "color": {"token": "intent-{tone}-solid-fg"} },
                "states": { "hovered": { "background": {"token": "intent-{tone}-hover-bg"} } } } },
              "body": [ { "id": "root", "c": "view", "props": { "style": {"sheet": "root"} },
                          "children": [ { "id": "label", "c": "text", "props": { "content": {"prop": "label"} } } ] } ]
            })
            .to_string(),
        )
        .unwrap();
        let found = check(&pill, manifest(), &r);
        assert_eq!(errors(&found), Vec::<&Diagnostic>::new());
        // The base theme alone has no `brand`.
        let (base, _) = resolve("idea", &lib, manifest());
        refused(&check(&pill, manifest(), &base.unwrap()), "unknown-tone", "no tone `brand`");
    }

    /// T-10: a tone missing one of its group's tokens is refused.
    #[test]
    fn a_tone_missing_a_group_token_is_refused() {
        let lib = acme_lib(|j| {
            j["tones"]["intent"]["members"]["brand"].as_object_mut().unwrap().remove("ghost-fg");
        });
        let (_, d) = resolve("acme", &lib, manifest());
        refused(&d, "missing-value", "mode `light` has no value for `intent-brand-ghost-fg`");
        refused(&d, "missing-value", "mode `dark` has no value for `intent-brand-ghost-fg`");
        // A token outside the group's list, and a mode adding a tone.
        let lib = acme_lib(|j| j["tones"]["intent"]["members"]["brand"]["glow"] = json!({"color": "#FFF"}));
        refused(&resolve("acme", &lib, manifest()).1, "unknown-tone-token", "`glow` is not one of the `intent` group's tokens");
        let lib = acme_lib(|j| j["modes"]["dark"]["tones"]["intent"]["neon"] = json!({"solid-bg": {"color": "#0F0"}}));
        refused(&resolve("acme", &lib, manifest()).1, "unknown-tone", "can't add one");
    }

    /// T-10: an `extends` cycle and an unknown base are refused.
    #[test]
    fn extends_chains_must_end_at_a_known_theme() {
        let lib = acme_lib(|_| {});
        let mut cyclic = lib.clone();
        let (mut base, set) = idea();
        base.extends = Some("acme".into());
        cyclic.add(base, set);
        let (r, d) = resolve("acme", &cyclic, manifest());
        assert!(r.is_none());
        refused(&d, "extends-cycle", "acme → idea → acme");
        let lib = acme_lib(|j| j["extends"] = json!("ideaa"));
        let (r, d) = resolve("acme", &lib, manifest());
        assert!(r.is_none());
        refused(&d, "unknown-theme", "`acme` extends `ideaa`");
        refused(&resolve("nope", &lib, manifest()).1, "unknown-theme", "no theme `nope`");
    }

    /// T-10: a formula outside the closed set is refused, as is one over
    /// tokens that don't exist.
    #[test]
    fn derive_formulas_are_checked() {
        let lib = acme_lib(|j| j["derive"]["intent.*.hover-bg"] = json!("saturate(intent.*.solid-bg, 10%)"));
        refused(&resolve("acme", &lib, manifest()).1, "derive", "unknown function `saturate`");
        let lib = acme_lib(|j| j["derive"]["intent.*.hover-bg"] = json!("darken(intent.*.shine, 10%)"));
        refused(&resolve("acme", &lib, manifest()).1, "derive", "reads `intent-primary-shine`, which is not a token");
        let lib = acme_lib(|j| j["derive"]["color-text"] = json!("darken(intent.*.solid-bg, 10%)"));
        refused(&resolve("acme", &lib, manifest()).1, "derive", "must be a tone pattern");
        let lib = acme_lib(|j| j["derive"]["intent.*.glow"] = json!("darken(intent.*.solid-bg, 10%)"));
        refused(&resolve("acme", &lib, manifest()).1, "derive", "`glow` is not one of the `intent` group's tokens");
    }

    /// D-21: `over` composites per mode through the check and the
    /// resolver, translucent bases included, and is refused malformed.
    #[test]
    fn an_over_formula_composites_per_mode() {
        let lib = acme_lib(|j| {
            j["derive"]["intent.*.hover-bg"] = json!("over(alpha(#7F7F8C, 14.118%), intent.*.soft-bg)");
            j["modes"]["dark"]["tones"]["intent"]["brand"]["soft-bg"] = json!({"color": "#7A3CFF26"});
        });
        let (r, d) = resolve("acme", &lib, manifest());
        assert_eq!(errors(&d), Vec::<&Diagnostic>::new());
        let r = r.unwrap();
        let scrim = Srgb8::new(0x7F, 0x7F, 0x8C, 36);
        let want = |bottom: &str| json!({"color": scrim.over(Srgb8::parse(bottom).unwrap()).to_hex()});
        assert_eq!(value(&r, "light", "intent-brand-hover-bg"), &want("#F0E8FF"));
        assert_eq!(value(&r, "dark", "intent-brand-hover-bg"), &want("#7A3CFF26"));
        // The inherited members get it too: the base's `primary`.
        assert_eq!(value(&r, "light", "intent-primary-hover-bg"), &want("#EEF1FF"));

        let lib = acme_lib(|j| j["derive"]["intent.*.hover-bg"] = json!("over(intent.*.soft-bg)"));
        refused(&resolve("acme", &lib, manifest()).1, "derive", "expected `,`");
    }

    #[test]
    fn a_direct_value_wins_over_a_formula_and_formulas_chain() {
        // `brand` sets its own hover shade; the pattern fills the others.
        let lib = acme_lib(|j| {
            j["tones"]["intent"]["members"]["brand"]["hover-bg"] = json!({"color": "#010203"});
            j["derive"]["color-surface"] = json!("lighten(intent.primary.hover-bg, 50%)");
        });
        let (r, d) = resolve("acme", &lib, manifest());
        assert_eq!(errors(&d), Vec::<&Diagnostic>::new());
        let r = r.unwrap();
        assert_eq!(value(&r, "light", "intent-brand-hover-bg"), &json!({"color": "#010203"}));
        // `color-surface` has a direct value in every mode, so it stays.
        assert_eq!(value(&r, "light", "color-surface"), &json!({"color": "#FFFFFF"}));

        // A formula reading another formula's result, and a loop.
        let mut j = brand_json();
        j["modes"]["light"]["tokens"].as_object_mut().unwrap().remove("color-border");
        j["modes"]["dark"]["tokens"].as_object_mut().unwrap().remove("color-border");
        j["modes"]["light"]["tokens"].as_object_mut().unwrap().remove("color-text-muted");
        j["modes"]["dark"]["tokens"].as_object_mut().unwrap().remove("color-text-muted");
        j["derive"] = json!({ "color-border": "alpha(color-text-muted, 50%)", "color-text-muted": "mix(color-text, color-surface, 40%)" });
        let mut lib = Library::new();
        lib.add(theme(j.clone()), app_tokens());
        let (r, d) = resolve("brand", &lib, manifest());
        assert_eq!(errors(&d), Vec::<&Diagnostic>::new());
        // light: #14161A → #FFFFFF at 40%: 20·0.6+102 = 114 → 0x72;
        // 22·0.6+102 = 115.2 → 0x73; 26·0.6+102 = 117.6 → 0x76.
        let r = r.unwrap();
        assert_eq!(value(&r, "light", "color-text-muted"), &json!({"color": "#727376"}));
        assert_eq!(value(&r, "light", "color-border"), &json!({"color": "#72737680"}));
        j["derive"]["color-text-muted"] = json!("darken(color-border, 5%)");
        let mut lib = Library::new();
        lib.add(theme(j), app_tokens());
        refused(&resolve("brand", &lib, manifest()).1, "derive", "formulas loop through");
    }

    #[test]
    fn a_formula_needs_hex_colours_to_read() {
        let (_, d) = brand_with(|j| {
            j["modes"]["light"]["tokens"]["color-primary"] = json!({"color": "rgba(0, 0, 255, 1)"});
            j["modes"]["light"]["tokens"].as_object_mut().unwrap().remove("color-border");
            j["derive"] = json!({ "color-border": "darken(color-primary, 10%)" });
        });
        refused(&d, "derive", "can't read `color-primary`'s colour `rgba(0, 0, 255, 1)`");
    }

    // ---- edit operations ----------------------------------------------

    #[test]
    fn theme_ops_apply_all_or_nothing() {
        let mut t = theme(acme_json());
        let before = t.clone();
        let bad = [
            ThemeOp::SetDerive { key: "intent.*.soft-bg".into(), formula: "lighten(intent.*.solid-bg, 80%)".into() },
            ThemeOp::UnsetToken { mode: Some("sepia".into()), token: "color-text".into() },
        ];
        let err = apply_theme(&mut t, &bad).unwrap_err();
        assert!(err.starts_with("op 1: no mode `sepia`"), "{err}");
        assert_eq!(t, before);
        assert!(apply_theme(&mut t, &[ThemeOp::SetDerive { key: "x".into(), formula: "hue(x)".into() }]).unwrap_err().contains("unknown function"));

        let ops: Vec<ThemeOp> = serde_json::from_value(json!([
          {"op": "set_mode", "mode": "light", "scheme": "light"},
          {"op": "set_token", "mode": "light", "token": "color-text", "value": {"color": "#000000"}},
          {"op": "set_tone", "group": "intent", "member": "brand", "token": "hover-bg", "value": {"color": "#123456"}},
          {"op": "set_tone", "mode": "light", "group": "intent", "member": "brand", "token": "border", "value": {"color": "#ABCDEF"}},
          {"op": "unset_tone", "mode": "dark", "group": "intent", "member": "brand", "token": "solid-bg"},
          {"op": "unset_derive", "key": "intent.*.hover-bg"},
          {"op": "set_field", "field": "default_mode", "value": "light"}
        ]))
        .unwrap();
        apply_theme(&mut t, &ops).unwrap();
        assert_eq!(t.modes.get("light").unwrap().tokens["color-text"], json!({"color": "#000000"}));
        assert!(t.modes.get("dark").unwrap().tones.is_empty());
        assert!(t.derive.is_empty());
        assert_eq!(t.default_mode.as_deref(), Some("light"));
        let mut lib = acme_lib(|_| {});
        lib.add(t, idea().1);
        let (r, d) = resolve("acme", &lib, manifest());
        assert_eq!(errors(&d), Vec::<&Diagnostic>::new());
        let r = r.unwrap();
        assert_eq!(value(&r, "light", "intent-brand-border"), &json!({"color": "#ABCDEF"}));
        assert_eq!(value(&r, "dark", "intent-brand-border"), &json!({"color": "#C9B0FF"}));
        // `idea`'s pattern still derives the others' hover shade.
        assert_eq!(value(&r, "dark", "intent-danger-hover-bg"), &json!({"color": "#BC2836"}));

        let mut t = theme(acme_json());
        apply_theme(&mut t, &[ThemeOp::RemoveToneMember { group: "intent".into(), member: "brand".into() }]).unwrap();
        assert!(t.tones.get("intent").unwrap().members.is_empty());
        assert!(t.modes.get("dark").unwrap().tones["intent"].is_empty());
    }

    /// A Rust token set's top-level token has no group; one is never added
    /// to a design file that way.
    #[test]
    fn a_token_with_no_group_is_named_for_itself() {
        assert_eq!(set_token("", "line_height"), "line-height");
        assert_eq!(set_token("app", "line_height"), "app-line-height");
        let mut set = idea().1;
        let err = apply_token_set(&mut set, &[TokenSetOp::SetToken { group: String::new(), token: "ink".into(), kind: "color".into() }]).unwrap_err();
        assert_eq!(err, "op 0: token `ink` needs a group");
        set.groups.insert("", OrderedMap(vec![("ink".to_string(), "color".to_string())]));
        assert_eq!(errors(&set.check(manifest())), Vec::<&Diagnostic>::new());
        assert!(set.tokens().contains(&("ink".to_string(), "color".to_string())));
    }

    #[test]
    fn token_set_ops_apply_all_or_nothing() {
        let mut set = app_tokens();
        let before = set.clone();
        let err = apply_token_set(&mut set, &[
            TokenSetOp::SetToken { group: "shadow".into(), token: "sm".into(), kind: "length".into() },
            TokenSetOp::RemoveToken { group: "spacing".into(), token: "xxl".into() },
        ])
        .unwrap_err();
        assert!(err.starts_with("op 1: no token `spacing.xxl`"), "{err}");
        assert_eq!(set, before);
        apply_token_set(&mut set, &[
            TokenSetOp::SetToken { group: "shadow".into(), token: "sm".into(), kind: "length".into() },
            TokenSetOp::RemoveToken { group: "radius".into(), token: "sm".into() },
        ])
        .unwrap();
        assert!(set.tokens().iter().any(|(n, k)| n == "shadow-sm" && k == "length"));
        assert!(!set.tokens().iter().any(|(n, _)| n == "radius-sm"));
    }
}
