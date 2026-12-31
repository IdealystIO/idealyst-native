//! A token set and its themes as `#[derive(Tokens)]` and `#[theme]` fns (§4.2,
//! §4.3, §9.4 "Tokens and themes", §9.7).
//!
//! For a set `AppTokens` with groups `color` and `spacing`, and a theme
//! `brand` with modes `light` and `dark` and a tone group `intent`:
//!
//! ```text
//! #[derive(Tokens, Clone)] pub struct AppTokensColor { pub surface: Color, pub edge: Derived<Color>, … }
//! #[derive(Tokens, Clone)] pub struct AppTokensSpacing { pub md: Length, … }
//! #[derive(Tokens, Clone)] pub struct AppTokensIntent { pub solid_bg: Color, … }
//! #[derive(Tokens, Clone)]
//! #[tokens(default = brand_light)]
//! pub struct AppTokens {
//!     pub color: AppTokensColor,
//!     pub spacing: AppTokensSpacing,
//!     #[tokens(tones)]
//!     pub intent: ToneGroup<AppTokensIntent>,
//! }
//! #[theme(name = "brand", mode = "light", scheme = "light")]
//! pub fn brand_light() -> AppTokens { … }   // every value
//! #[theme(name = "brand", mode = "dark", scheme = "dark")]
//! pub fn brand_dark() -> AppTokens {        // what differs, the rest from light
//!     let base = brand_light();
//!     AppTokens { color: AppTokensColor { surface: …, ..base.color }, ..base }
//! }
//! pub fn install_brand() { AppTokens::follow_system(brand_light(), brand_dark()); }
//! ```
//!
//! Runtime names are the model's: a group field `color` with a token
//! `text_muted` is `color-text-muted`, a tone member is
//! `intent-<key>-<token>`, so sheets and the interpreter read the same
//! tokens. A group or token named after a Rust keyword is a raw field
//! (`pub r#type: AppTokensType`), which the derive names without the `r#`
//! (`type-body-size`) and sheets read as `t.r#type.body_size()`
//! ([`names::token_field`]).
//!
//! Each fn is one mode of a theme, and writes only what it doesn't take from
//! another's ([`Source`]): a mode of a theme that `extends` another takes the
//! rest from that theme's fn of the same mode, and any other mode but the
//! first from the first. A `derive` formula is a `derived!`, its field a
//! `Derived<Color>`, so an app that recolours what it reads moves it. The
//! tone groups are the union over the themes given, as the resolver unions
//! an extension's token list with its base's. `design_source` reads the
//! module back to the same themes
//! (`crates/design/fixture/tests/round_trip.rs`).
//!
//! The install fn follows the theme's default mode: `system` installs with
//! `follow_system` between its light- and dark-scheme modes (which also
//! declares both palettes for a static render); a named mode installs that
//! mode and declares every mode with a scheme as a palette.

use std::collections::{BTreeMap, BTreeSet};

use design_model::v3::{derive::tone_token, theme::set_token, DefaultMode, ResolvedMode, ResolvedTheme, Theme, TokenSet};

use super::value::{token_value, TokenNames, ValueCx};
use super::{header, names, File, Imports, Options};

/// A theme to write: its file, for what it extends, and what it resolves to.
#[derive(Clone, Copy, Debug)]
pub struct ThemeFile<'a> {
    pub theme: &'a Theme,
    pub resolved: &'a ResolvedTheme,
}

/// Generate the token module for `set` and `themes` (the app's themes, the
/// default first). A theme that `extends` one not among them has its values
/// written out. `sources` name the design files in the header.
pub fn generate_tokens(
    set: &TokenSet,
    themes: &[ThemeFile],
    manifest: &design_manifest::Manifest,
    options: &Options,
    sources: &[&str],
) -> Result<File, String> {
    let name = &set.name;
    if !names::is_ident(name) || !name.starts_with(|c: char| c.is_ascii_uppercase()) {
        return Err(format!("the token set's name `{name}` must be a PascalCase Rust identifier"));
    }
    if let Some((token, _)) = set.groups.get("").and_then(|g| g.iter().next()) {
        return Err(format!("the token `{token}` is in no group, which a generated token set can't have"));
    }
    let first = themes.first().ok_or("a token module needs at least one theme to take its values from")?.resolved;
    let extends: Vec<(&ResolvedTheme, Option<&str>)> = themes.iter().map(|t| (t.resolved, t.theme.extends.as_deref())).collect();
    let themes: Vec<&ResolvedTheme> = themes.iter().map(|t| t.resolved).collect();
    let themes = themes.as_slice();
    let mut imports = Imports::default();
    let surface = options.surface.as_str();
    imports.add(&format!("{surface}::Tokens"));
    imports.add(&format!("{surface}::theme"));

    // Tone groups: union of members' token lists, in first-seen order.
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for theme in themes {
        for (group, g) in &theme.groups {
            let list = groups.entry(group.clone()).or_default();
            for t in &g.tokens {
                if !list.contains(t) {
                    list.push(t.clone());
                }
            }
        }
    }
    for group in groups.keys() {
        if set.groups.contains_key(group) {
            return Err(format!("`{group}` is both a token group and a tone group; rename one"));
        }
    }

    // The tokens a formula gives in some mode of some theme: a tone's by its
    // group and token, since every member has the same fields.
    let modes = || themes.iter().flat_map(|t| &t.modes);
    let derived: BTreeSet<&str> = modes().flat_map(|m| m.formulas.keys()).map(String::as_str).collect();
    let tone_derived = |group: &str, token: &str| {
        themes.iter().filter_map(|t| t.groups.get(group)).flat_map(|g| &g.members).any(|m| derived.contains(tone_token(group, m, token).as_str()))
    };

    let mut out = header(sources);
    let mut items = Vec::new();

    // One struct per token group.
    for (group, tokens) in set.groups.iter() {
        field(group, "group")?;
        let ty = format!("{name}{}", names::pascal_case(group));
        let mut fields = Vec::new();
        for (token, kind) in tokens.iter() {
            let is_derived = derived.contains(set_token(group, token).as_str());
            fields.push(format!("    pub {}: {},", field(token, "token")?, leaf(kind, is_derived, &mut imports, surface)?));
        }
        items.push(format!(
            "/// The `{group}` tokens of [`{name}`].\n#[derive(Tokens, Clone)]\npub struct {ty} {{\n{}\n}}",
            fields.join("\n")
        ));
    }
    // One shape per tone group.
    for (group, tokens) in &groups {
        field(group, "tone group")?;
        let ty = format!("{name}{}", names::pascal_case(group));
        let mut fields = Vec::new();
        for token in tokens {
            let f = field(&names::field_of_kebab(token), "tone token")?;
            let kind = tone_kind(themes, group, token)?;
            fields.push(format!("    pub {f}: {},", leaf(&kind, tone_derived(group, token), &mut imports, surface)?));
        }
        items.push(format!(
            "/// What every `{group}` tone defines, in [`{name}`].\n#[derive(Tokens, Clone)]\npub struct {ty} {{\n{}\n}}",
            fields.join("\n")
        ));
    }

    // The set.
    let default_fn = constructor(&first.name, default_mode(first)?);
    let mut fields: Vec<String> =
        set.groups.iter().map(|(g, _)| Ok(format!("    pub {}: {name}{},", field(g, "group")?, names::pascal_case(g)))).collect::<Result<_, String>>()?;
    if !groups.is_empty() {
        imports.add(&format!("{}::tokens::ToneGroup", options.vocabulary()));
    }
    for group in groups.keys() {
        fields.push(format!("    #[tokens(tones)]\n    pub {}: ToneGroup<{name}{}>,", field(group, "tone group")?, names::pascal_case(group)));
    }
    items.push(format!(
        "/// The project's tokens (`{}`): what sheets read as `t.<group>.<token>()`.\n#[derive(Tokens, Clone)]\n#[tokens(default = {default_fn})]\npub struct {name} {{\n{}\n}}",
        sources.first().copied().unwrap_or("design/tokens.json"),
        fields.join("\n")
    ));

    // A fn per theme mode, and an install fn per theme.
    let tokens = TokenNames::default();
    let paths = paths(set, &groups, themes);
    for (theme, extends) in extends {
        check_ident(&theme.name, "theme")?;
        let base = extends.and_then(|base| themes.iter().find(|t| t.name == base));
        for (i, mode) in theme.modes.iter().enumerate() {
            check_ident(&mode.name, "mode")?;
            let taken = match base.and_then(|b| Some((*b, b.mode(&mode.name)?))) {
                Some((theme, mode)) => Some(Source { theme, mode }),
                None if i > 0 => Some(Source { theme, mode: &theme.modes[0] }),
                None => None,
            };
            let cx = ValueCx { m: manifest, tokens: &tokens, imports: &mut imports, surface, used_t: false };
            let mut w = ModeFn { set_name: name, set, groups: &groups, theme, mode, taken, paths: &paths, derived: &derived, tone_derived: &tone_derived, cx };
            items.push(w.write()?);
        }
        items.push(install_fn(name, theme, &mut imports, surface)?);
    }

    out += "\n";
    out += &imports.lines().join("\n");
    out += "\n\n";
    out += &items.join("\n\n");
    out += "\n";
    Ok(File { path: format!("{}.rs", names::snake_case(name)), text: out })
}

/// A group or token name as its struct field (`type` → `r#type`, G-7;
/// see [`names::token_field`]).
fn field(s: &str, what: &str) -> Result<String, String> {
    names::token_field(s).map_err(|e| format!("the {what} name {e}"))
}

fn check_ident(s: &str, what: &str) -> Result<(), String> {
    if names::is_ident(s) && s.chars().all(|c| !c.is_ascii_uppercase()) {
        Ok(())
    } else {
        Err(format!("the {what} name `{s}` is not a snake_case Rust identifier"))
    }
}

fn leaf(kind: &str, derived: bool, imports: &mut Imports, surface: &str) -> Result<String, String> {
    Ok(match kind {
        "color" if derived => {
            imports.add(&format!("{surface}::Derived"));
            imports.add(&format!("{surface}::Color"));
            "Derived<Color>".into()
        }
        "color" => {
            imports.add(&format!("{surface}::Color"));
            "Color".into()
        }
        "length" => {
            imports.add(&format!("{surface}::Length"));
            "Length".into()
        }
        "number" => "f32".into(),
        other => return Err(format!("`{other}` is not a token kind")),
    })
}

/// A tone token's kind, from the first theme that has a member defining it.
fn tone_kind(themes: &[&ResolvedTheme], group: &str, token: &str) -> Result<String, String> {
    for theme in themes {
        if let Some(g) = theme.groups.get(group) {
            for member in &g.members {
                if let Some(k) = theme.kinds.get(&tone_token(group, member, token)) {
                    return Ok(k.clone());
                }
            }
        }
    }
    Err(format!("no theme gives the tone token `{group}.*.{token}` a kind"))
}

/// The mode a theme starts in, by name.
fn default_mode(theme: &ResolvedTheme) -> Result<&str, String> {
    match &theme.default_mode {
        DefaultMode::Mode(m) => Ok(m),
        DefaultMode::System => theme
            .modes
            .iter()
            .find(|m| m.scheme.as_deref() == Some("light"))
            .or_else(|| theme.modes.first())
            .map(|m| m.name.as_str())
            .ok_or_else(|| format!("theme `{}` has no modes", theme.name)),
    }
}

fn constructor(theme: &str, mode: &str) -> String {
    format!("{theme}_{mode}")
}

/// The fn a mode takes what it doesn't write from.
struct Source<'a> {
    theme: &'a ResolvedTheme,
    mode: &'a ResolvedMode,
}

/// Each token's accessor path as a formula names it: `color-text-muted` →
/// `color.text_muted`.
fn paths(set: &TokenSet, groups: &BTreeMap<String, Vec<String>>, themes: &[&ResolvedTheme]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (group, tokens) in set.groups.iter() {
        out.extend(tokens.keys().map(|t| (set_token(group, t), format!("{group}.{t}"))));
    }
    for (group, tokens) in groups {
        for member in themes.iter().filter_map(|t| t.groups.get(group)).flat_map(|g| &g.members) {
            let path = |t: &str| [group, member, t].map(names::field_of_kebab).join(".");
            out.extend(tokens.iter().map(|t| (tone_token(group, member, t), path(t))));
        }
    }
    out
}

/// What gives a token in a mode.
#[derive(PartialEq)]
enum Given<'a> {
    Value(&'a serde_json::Value),
    Formula(&'a str),
}

fn given<'a>(mode: &'a ResolvedMode, token: &str) -> Option<Given<'a>> {
    match mode.formulas.get(token) {
        Some(f) => Some(Given::Formula(f)),
        None => mode.values.get(token).map(Given::Value),
    }
}

/// One mode's fn.
struct ModeFn<'a> {
    set_name: &'a str,
    set: &'a TokenSet,
    groups: &'a BTreeMap<String, Vec<String>>,
    theme: &'a ResolvedTheme,
    mode: &'a ResolvedMode,
    taken: Option<Source<'a>>,
    paths: &'a BTreeMap<String, String>,
    derived: &'a BTreeSet<&'a str>,
    tone_derived: &'a dyn Fn(&str, &str) -> bool,
    cx: ValueCx<'a>,
}

impl ModeFn<'_> {
    fn write(&mut self) -> Result<String, String> {
        let mut fields = Vec::new();
        // Whether a field takes part of the base's, and whether one is left
        // to it whole.
        let (mut within, mut whole) = (false, false);
        let set = self.set;
        for (group, tokens) in set.groups.iter() {
            let mut inner = Vec::new();
            for (token, kind) in tokens.iter() {
                let runtime = set_token(group, token);
                if self.differs(&runtime) {
                    let derived = self.derived.contains(runtime.as_str());
                    inner.push(format!("            {}: {},", field(token, "token")?, self.value(&runtime, kind, derived)?));
                }
            }
            let name = field(group, "group")?;
            match inner.len() {
                0 if self.taken.is_some() => {
                    whole = true;
                    continue;
                }
                n if n < tokens.iter().count() => {
                    within = true;
                    inner.push(format!("            ..base.{name}"));
                }
                _ => {}
            }
            fields.push(format!("        {name}: {}{} {{\n{}\n        }},", self.set_name, names::pascal_case(group), inner.join("\n")));
        }
        for (group, tokens) in self.groups {
            let members = self.theme.groups.get(group).map(|g| g.members.clone()).unwrap_or_default();
            let theirs = self.taken.as_ref().and_then(|t| t.theme.groups.get(group)).map(|g| g.members.clone()).unwrap_or_default();
            let changed: Vec<&String> =
                members.iter().filter(|m| !theirs.contains(m) || tokens.iter().any(|t| self.differs(&tone_token(group, m, t)))).collect();
            if changed.is_empty() && self.taken.is_some() {
                whole = true;
                continue;
            }
            let name = field(group, "tone group")?;
            // The base's group, with the tones that differ put over its own.
            let partly = theirs.iter().any(|m| !changed.contains(&m));
            within |= partly;
            let mut chain = if partly { format!("base.{name}") } else { "ToneGroup::new()".to_string() };
            for member in changed {
                chain += &self.tone(group, member, tokens)?;
            }
            fields.push(format!("        {name}: {chain},"));
        }
        let base = self.taken.as_ref().map(|t| format!("{}()", constructor(&t.theme.name, &t.mode.name)));
        let set_name = self.set_name;
        let body = match (base, within) {
            (Some(base), _) if fields.is_empty() => format!("    {base}"),
            (Some(base), true) => {
                if whole {
                    fields.push("        ..base".into());
                }
                format!("    let base = {base};\n    {set_name} {{\n{}\n    }}", fields.join("\n"))
            }
            (base, _) => {
                fields.extend(base.filter(|_| whole).map(|base| format!("        ..{base}")));
                format!("    {set_name} {{\n{}\n    }}", fields.join("\n"))
            }
        };
        let (theme, mode) = (self.theme, self.mode);
        let said = mode.scheme.as_deref().map(|s| format!(" ({s})")).unwrap_or_default();
        Ok(format!(
            "/// Theme `{}`, mode `{}`{said}.\n{}\npub fn {}() -> {set_name} {{\n{body}\n}}",
            theme.name,
            mode.name,
            self.attribute(),
            constructor(&theme.name, &mode.name),
        ))
    }

    fn attribute(&self) -> String {
        let mut args = vec![format!("name = {}", names::string(&self.theme.name)), format!("mode = {}", names::string(&self.mode.name))];
        args.extend(self.mode.scheme.iter().map(|s| format!("scheme = {}", names::string(s))));
        // On one of them, when it isn't what the rule gives (§4.3).
        let modes = &self.theme.modes;
        let has = |scheme: &str| modes.iter().any(|m| m.scheme.as_deref() == Some(scheme));
        let first = modes.first().map(|m| m.name.as_str()).unwrap_or_default();
        let (rule, chosen) = (if has("light") && has("dark") { "system" } else { first }, match &self.theme.default_mode {
            DefaultMode::System => "system",
            DefaultMode::Mode(m) => m,
        });
        if self.mode.name == first && rule != chosen {
            args.push(format!("default_mode = {}", names::string(chosen)));
        }
        format!("#[theme({})]", args.join(", "))
    }

    /// Whether this mode gives `token` what the fn it takes the rest from
    /// doesn't. A formula is the same one whatever it comes to.
    fn differs(&self, token: &str) -> bool {
        self.taken.as_ref().is_none_or(|t| given(t.mode, token) != given(self.mode, token))
    }

    fn tone(&mut self, group: &str, member: &str, tokens: &[String]) -> Result<String, String> {
        let shape = format!("{}{}", self.set_name, names::pascal_case(group));
        let mut inner = Vec::new();
        for token in tokens {
            let kind = tone_kind(&[self.theme], group, token)?;
            let value = self.value(&tone_token(group, member, token), &kind, (self.tone_derived)(group, token))?;
            inner.push(format!("                {}: {value},", field(&names::field_of_kebab(token), "tone token")?));
        }
        Ok(format!("\n            .tone({}, {shape} {{\n{}\n            }})", names::string(member), inner.join("\n")))
    }

    /// The value of the token `runtime`, in a field that may hold a formula
    /// when `derived`.
    fn value(&mut self, runtime: &str, kind: &str, derived: bool) -> Result<String, String> {
        let here = |e: String| format!("theme `{}` mode `{}`, `{runtime}`: {e}", self.theme.name, self.mode.name);
        match given(self.mode, runtime) {
            None => Err(format!("theme `{}` mode `{}` has no value for `{runtime}`", self.theme.name, self.mode.name)),
            Some(Given::Formula(f)) => {
                self.cx.imports.add(&format!("{}::derived", self.cx.surface));
                Ok(format!("derived!({})", self.formula(f).map_err(here)?))
            }
            Some(Given::Value(v)) => match v["color"].as_str().filter(|_| derived) {
                Some(color) => Ok(format!("{}.into()", names::string(color))),
                None => token_value(v, kind, &mut self.cx).map_err(here),
            },
        }
    }

    /// A theme file's formula as `derived!` takes it: a token by its
    /// accessor path, the tone's own (`intent.*.solid-bg`) through `self`,
    /// and a colour as a string, since `#1E1E1D` isn't always Rust tokens.
    fn formula(&self, text: &str) -> Result<String, String> {
        let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '*' | '#');
        let mut out = String::new();
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let end = rest.find(|c| !is_name(c)).unwrap_or(rest.len());
            let (word, after) = rest.split_at(end);
            if word.is_empty() {
                out.push(c);
                rest = &rest[c.len_utf8()..];
                continue;
            }
            rest = after;
            if word.starts_with('#') {
                out += &names::string(word);
            } else if after.trim_start().starts_with('(') || word.starts_with(|c: char| c.is_ascii_digit()) || matches!(word, "black" | "white") {
                out += word;
            } else if let Some((_, own)) = word.split_once(".*.") {
                out += &format!("self.{}", names::field_of_kebab(own));
            } else {
                out += self.paths.get(&word.replace('.', "-")).ok_or_else(|| format!("the formula reads `{word}`, which isn't a token of the set"))?;
            }
        }
        Ok(out)
    }
}

fn install_fn(set_name: &str, theme: &ResolvedTheme, imports: &mut Imports, surface: &str) -> Result<String, String> {
    let fname = format!("install_{}", theme.name);
    let by_scheme = |s: &str| theme.modes.iter().find(|m| m.scheme.as_deref() == Some(s));
    let body = match (&theme.default_mode, by_scheme("light"), by_scheme("dark")) {
        (DefaultMode::System, Some(light), Some(dark)) => format!(
            "    {set_name}::follow_system({}(), {}());",
            constructor(&theme.name, &light.name),
            constructor(&theme.name, &dark.name)
        ),
        _ => {
            let start = default_mode(theme)?;
            let mut lines = vec![format!("    {set_name}::install({}());", constructor(&theme.name, start))];
            let palettes: Vec<String> = theme
                .modes
                .iter()
                .filter_map(|m| {
                    let scheme = match m.scheme.as_deref() {
                        Some("light") => "Some(ColorScheme::Light)",
                        Some("dark") => "Some(ColorScheme::Dark)",
                        _ => return None,
                    };
                    Some(format!("{}().palette({}, {scheme})", constructor(&theme.name, &m.name), names::string(&m.name)))
                })
                .collect();
            if !palettes.is_empty() {
                imports.add(&format!("{surface}::ColorScheme"));
                imports.add(&format!("{surface}::install_theme_palettes"));
                lines.push(format!("    install_theme_palettes(&[{}]);", palettes.join(", ")));
            }
            lines.join("\n")
        }
    };
    let how = match &theme.default_mode {
        DefaultMode::System => "following the OS colour scheme".to_string(),
        DefaultMode::Mode(m) => format!("starting in `{m}`"),
    };
    Ok(format!("/// Install theme `{}`, {how}. Call it in `app()`, before the first render.\npub fn {fname}() {{\n{body}\n}}", theme.name))
}

#[cfg(test)]
mod tests {
    use design_model::v3::{resolve, Library, Theme, TokenSet};

    fn module(set: &TokenSet, themes: &[Theme]) -> Result<String, String> {
        let manifest = design_manifest::generate();
        let lib = Library::of(Some(set), themes, &Default::default());
        let resolved: Vec<_> = themes
            .iter()
            .map(|t| {
                let (resolved, diags) = resolve(&t.name, &lib, &manifest);
                assert!(!design_model::has_errors(&diags), "{diags:?}");
                resolved.unwrap()
            })
            .collect();
        let files: Vec<_> = themes.iter().zip(&resolved).map(|(theme, resolved)| super::ThemeFile { theme, resolved }).collect();
        super::generate_tokens(set, &files, &manifest, &super::Options::default(), &[]).map(|f| f.text)
    }

    /// 9.7: a formula is written as one, once, with its field `Derived`, its
    /// colours as strings and its tokens by accessor path; a mode writes what
    /// differs and takes the rest.
    #[test]
    fn a_formula_is_written_as_one_and_a_mode_as_what_differs() {
        let set = TokenSet::load(r#"{"format": 3, "kind": "tokens", "name": "AppTokens",
            "groups": {"color": {"surface": "color", "text_muted": "color", "wash": "color"}, "space": {"md": "length"}}}"#)
        .unwrap();
        let theme = Theme::load(
            r##"{"format": 3, "kind": "theme", "name": "brand", "tokens": {"space-md": {"px": 8}, "color-text-muted": {"color": "#1E1E1D"}},
            "modes": {"light": {"scheme": "light", "tokens": {"color-surface": {"color": "#FFFFFF"}}},
                      "dark": {"scheme": "dark", "tokens": {"color-surface": {"color": "#11111180"}}}},
            "derive": {"color-wash": "over(alpha(#7F7F8C, 14.118%), mix(color-surface, color-text-muted, 5%))"}}"##,
        )
        .unwrap();
        let text = module(&set, &[theme]).unwrap();
        for want in [
            "    pub wash: Derived<Color>,",
            "    pub surface: Color,",
            "            wash: derived!(over(alpha(\"#7F7F8C\", 14.118%), mix(color.surface, color.text_muted, 5%))),",
            "#[theme(name = \"brand\", mode = \"light\", scheme = \"light\")]\npub fn brand_light() -> AppTokens {",
            "pub fn brand_dark() -> AppTokens {\n    let base = brand_light();\n    AppTokens {\n        color: AppTokensColor {\n            surface: Color(\"#11111180\".into()),\n            ..base.color\n        },\n        ..base\n    }\n}",
        ] {
            assert!(text.contains(want), "{want}\n{text}");
        }
        assert_eq!(text.matches("derived!(").count(), 1, "{text}");
    }

    /// 9.7: `extends` takes the base's fn of the same mode, a tone added goes
    /// on the base's group, and a mode the base lacks takes the theme's first.
    #[test]
    fn an_extension_takes_its_bases_modes() {
        let set = TokenSet::load(r#"{"format": 3, "kind": "tokens", "name": "AppTokens", "groups": {"color": {"ink": "color"}}}"#).unwrap();
        let base = Theme::load(
            r##"{"format": 3, "kind": "theme", "name": "brand", "tokens": {"color-ink": {"color": "#111111"}}, "modes": {"light": {"scheme": "light"}},
            "tones": {"intent": {"tokens": ["bg", "hover"], "members": {"info": {"bg": {"color": "#0000FF"}}}}},
            "derive": {"intent.*.hover": "mix(intent.*.bg, intent.info.bg, 10%)"}}"##,
        )
        .unwrap();
        let ocean = Theme::load(
            r##"{"format": 3, "kind": "theme", "name": "ocean", "extends": "brand", "modes": {"night": {"tokens": {"color-ink": {"color": "#EEEEEE"}}}},
            "default_mode": "night", "tones": {"intent": {"members": {"deep": {"bg": {"color": "#000088"}, "hover": {"color": "#000099"}}}}}}"##,
        )
        .unwrap();
        let text = module(&set, &[base, ocean]).unwrap();
        for want in [
            "hover: derived!(mix(self.bg, intent.info.bg, 10%)),",
            "#[theme(name = \"ocean\", mode = \"light\", scheme = \"light\", default_mode = \"night\")]\npub fn ocean_light() -> AppTokens {\n    let base = brand_light();\n    AppTokens {\n        intent: base.intent\n            .tone(\"deep\", AppTokensIntent {\n                bg: Color(\"#000088\".into()),\n                hover: \"#000099\".into(),\n            }),\n        ..base\n    }\n}",
            "#[theme(name = \"ocean\", mode = \"night\")]\npub fn ocean_night() -> AppTokens {\n    AppTokens {\n        color: AppTokensColor {\n            ink: Color(\"#EEEEEE\".into()),\n        },\n        ..ocean_light()\n    }\n}",
        ] {
            assert!(text.contains(want), "{want}\n{text}");
        }
    }

    #[test]
    fn a_token_in_no_group_is_refused() {
        let mut set = TokenSet::load(r#"{"format": 3, "kind": "tokens", "name": "AppTokens"}"#).unwrap();
        set.groups.insert("", design_model::v3::OrderedMap(vec![("ink".to_string(), "color".to_string())]));
        let theme = Theme::load(r##"{"format": 3, "kind": "theme", "name": "brand", "tokens": {"ink": {"color": "#111111"}}, "modes": {"light": {}}}"##).unwrap();
        assert!(module(&set, &[theme]).unwrap_err().contains("`ink` is in no group"));
    }

    /// G-7: a token group named after a keyword (`type`, in `design_new`'s
    /// starter set) is a raw field everywhere the module names it, so the
    /// derive names its tokens `type-…`; a keyword with no raw form is
    /// refused by name.
    #[test]
    fn g7_a_keyword_group_is_a_raw_field() {
        let gen = |groups: &str, tokens: &str| {
            let set = TokenSet::load(&format!(r#"{{"format": 3, "kind": "tokens", "name": "AppTokens", "groups": {groups}}}"#)).unwrap();
            let theme = Theme::load(&format!(
                r#"{{"format": 3, "kind": "theme", "name": "brand", "tokens": {tokens}, "modes": {{"light": {{"scheme": "light", "tokens": {{}}}}}}}}"#
            ))
            .unwrap();
            module(&set, &[theme])
        };
        let text = gen(r#"{"type": {"body_size": "length", "match": "number"}}"#, r#"{"type-body-size": {"px": 15}, "type-match": {"number": 1}}"#)
            .unwrap();
        for want in ["pub struct AppTokensType {", "    pub body_size: Length,", "    pub r#match: f32,", "    pub r#type: AppTokensType,", "        r#type: AppTokensType {", "            r#match: 1.0,"] {
            assert!(text.contains(want), "{want}\n{text}");
        }
        let e = gen(r#"{"self": {"x": "number"}}"#, r#"{"self-x": {"number": 1}}"#).unwrap_err();
        assert!(e.contains("the group name `self` is not a snake_case Rust identifier"), "{e}");
    }
}
