//! A token set and its themes as `#[derive(Tokens)]` (§4.2, §4.3, §9.4
//! "Tokens and themes").
//!
//! For a set `AppTokens` with groups `color` and `spacing`, and a theme
//! `brand` with modes `light` and `dark` and a tone group `intent`:
//!
//! ```text
//! #[derive(Tokens, Clone)] pub struct AppTokensColor { pub surface: Color, … }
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
//! pub fn brand_light() -> AppTokens { … }   // every value a literal
//! pub fn brand_dark() -> AppTokens { … }
//! pub fn install_brand() { AppTokens::follow_system(brand_light(), brand_dark()); }
//! ```
//!
//! Runtime names are the model's: a group field `color` with a token
//! `text_muted` is `color-text-muted`, a tone member is
//! `intent-<key>-<token>`, so sheets and the interpreter read the same
//! tokens. A group or token named after a Rust keyword is a raw field
//! (`pub r#type: AppTokensType`), which the derive names without the `r#`
//! (`type-body-size`) and sheets read as `t.r#type.body_size()`
//! ([`names::token_field`]). Each constructor is one resolved mode
//! ([`design_model::v3::resolve`]): `extends` merged, mode overrides
//! applied and `derive` formulas computed by `design_model::v3::derive`, so
//! the generated Rust holds plain literals and no formula. The tone groups
//! are the union over the themes given, as the resolver unions an
//! extension's token list with its base's.
//!
//! The install fn follows the theme's default mode: `system` installs with
//! `follow_system` between its light- and dark-scheme modes (which also
//! declares both palettes for a static render); a named mode installs that
//! mode and declares every mode with a scheme as a palette.

use std::collections::BTreeMap;

use design_model::v3::{DefaultMode, ResolvedMode, ResolvedTheme, TokenSet};

use super::value::{token_value, TokenNames, ValueCx};
use super::{header, names, File, Imports, Options};

/// Generate the token module for `set` and `themes` (the app's themes, the
/// default first). `sources` name the design files in the header.
pub fn generate_tokens(
    set: &TokenSet,
    themes: &[ResolvedTheme],
    manifest: &design_manifest::Manifest,
    options: &Options,
    sources: &[&str],
) -> Result<File, String> {
    let name = &set.name;
    if !names::is_ident(name) || !name.starts_with(|c: char| c.is_ascii_uppercase()) {
        return Err(format!("the token set's name `{name}` must be a PascalCase Rust identifier"));
    }
    let first = themes.first().ok_or("a token module needs at least one theme to take its values from")?;
    let mut imports = Imports::default();
    let surface = options.surface.as_str();
    imports.add(&format!("{surface}::Tokens"));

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

    let mut out = header(sources);
    let mut items = Vec::new();

    // One struct per token group.
    for (group, tokens) in set.groups.iter() {
        field(group, "group")?;
        let ty = format!("{name}{}", names::pascal_case(group));
        let mut fields = Vec::new();
        for (token, kind) in tokens.iter() {
            let token = field(token, "token")?;
            fields.push(format!("    pub {token}: {},", leaf(kind, &mut imports, surface)?));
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
            fields.push(format!("    pub {f}: {},", leaf(&kind, &mut imports, surface)?));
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

    // A constructor per theme mode, and an install fn per theme.
    let tokens = TokenNames::default();
    for theme in themes {
        check_ident(&theme.name, "theme")?;
        for mode in &theme.modes {
            check_ident(&mode.name, "mode")?;
            let mut cx = ValueCx { m: manifest, tokens: &tokens, imports: &mut imports, surface, used_t: false };
            items.push(mode_fn(name, set, &groups, theme, mode, &mut cx)?);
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

fn leaf(kind: &str, imports: &mut Imports, surface: &str) -> Result<String, String> {
    Ok(match kind {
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
fn tone_kind(themes: &[ResolvedTheme], group: &str, token: &str) -> Result<String, String> {
    for theme in themes {
        if let Some(g) = theme.groups.get(group) {
            for member in &g.members {
                if let Some(k) = theme.kinds.get(&design_model::v3::derive::tone_token(group, member, token)) {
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

fn mode_fn(
    set_name: &str,
    set: &TokenSet,
    groups: &BTreeMap<String, Vec<String>>,
    theme: &ResolvedTheme,
    mode: &ResolvedMode,
    cx: &mut ValueCx,
) -> Result<String, String> {
    let value = |runtime: &str, kind: &str, cx: &mut ValueCx| -> Result<String, String> {
        let v = mode.values.get(runtime).ok_or_else(|| format!("theme `{}` mode `{}` has no value for `{runtime}`", theme.name, mode.name))?;
        token_value(v, kind, cx).map_err(|e| format!("theme `{}` mode `{}`, `{runtime}`: {e}", theme.name, mode.name))
    };
    let mut fields = Vec::new();
    for (group, tokens) in set.groups.iter() {
        let mut inner = Vec::new();
        for (token, kind) in tokens.iter() {
            inner.push(format!("            {}: {},", field(token, "token")?, value(&design_model::v3::theme::set_token(group, token), kind, cx)?));
        }
        fields.push(format!("        {}: {set_name}{} {{\n{}\n        }},", field(group, "group")?, names::pascal_case(group), inner.join("\n")));
    }
    for (group, tokens) in groups {
        let shape = format!("{set_name}{}", names::pascal_case(group));
        let members = theme.groups.get(group).map(|g| g.members.clone()).unwrap_or_default();
        let mut chain = "ToneGroup::new()".to_string();
        for member in &members {
            let mut inner = Vec::new();
            for token in tokens {
                let runtime = design_model::v3::derive::tone_token(group, member, token);
                let kind = tone_kind(std::slice::from_ref(theme), group, token)?;
                inner.push(format!("                {}: {},", field(&names::field_of_kebab(token), "tone token")?, value(&runtime, &kind, cx)?));
            }
            chain += &format!("\n            .tone({}, {shape} {{\n{}\n            }})", names::string(member), inner.join("\n"));
        }
        fields.push(format!("        {}: {chain},", field(group, "tone group")?));
    }
    let scheme = mode.scheme.as_deref().map(|s| format!(" ({s})")).unwrap_or_default();
    Ok(format!(
        "/// Theme `{}`, mode `{}`{scheme}.\npub fn {}() -> {set_name} {{\n    {set_name} {{\n{}\n    }}\n}}",
        theme.name,
        mode.name,
        constructor(&theme.name, &mode.name),
        fields.join("\n")
    ))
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

    /// D-21: an `over` formula reaches the generated constructor as the
    /// composited literal, per mode.
    #[test]
    fn an_over_formula_is_written_as_its_literal() {
        let set = TokenSet::load(r#"{"format": 3, "kind": "tokens", "name": "AppTokens",
            "groups": {"color": {"surface": "color", "wash": "color"}}}"#)
        .unwrap();
        let theme = Theme::load(
            r##"{"format": 3, "kind": "theme", "name": "brand",
            "modes": {"light": {"scheme": "light", "tokens": {"color-surface": {"color": "#FFFFFF"}}},
                      "dark": {"scheme": "dark", "tokens": {"color-surface": {"color": "#11111180"}}}},
            "derive": {"color-wash": "over(alpha(#7F7F8C, 14.118%), color-surface)"}}"##,
        )
        .unwrap();
        let manifest = design_manifest::generate();
        let mut lib = Library::new();
        lib.add(theme, set.clone());
        let (resolved, diags) = resolve("brand", &lib, &manifest);
        assert!(!design_model::has_errors(&diags), "{diags:?}");
        let file = super::generate_tokens(&set, &[resolved.unwrap()], &manifest, &super::Options::default(), &[]).unwrap();
        // Light: #7F7F8C at alpha 36 over white. Dark: over #111111 at
        // alpha 128, which keeps the result translucent (alpha 146).
        assert!(file.text.contains("#EDEDEF"), "{}", file.text);
        assert!(file.text.contains("#2C2C2F92"), "{}", file.text);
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
            let manifest = design_manifest::generate();
            let mut lib = Library::new();
            lib.add(theme, set.clone());
            let (resolved, diags) = resolve("brand", &lib, &manifest);
            assert!(!design_model::has_errors(&diags), "{diags:?}");
            super::generate_tokens(&set, &[resolved.unwrap()], &manifest, &super::Options::default(), &[])
        };
        let text = gen(r#"{"type": {"body_size": "length", "match": "number"}}"#, r#"{"type-body-size": {"px": 15}, "type-match": {"number": 1}}"#)
            .unwrap()
            .text;
        for want in ["pub struct AppTokensType {", "    pub body_size: Length,", "    pub r#match: f32,", "    pub r#type: AppTokensType,", "        r#type: AppTokensType {", "            r#match: 1.0,"] {
            assert!(text.contains(want), "{want}\n{text}");
        }
        let e = gen(r#"{"self": {"x": "number"}}"#, r#"{"self-x": {"number": 1}}"#).unwrap_err();
        assert!(e.contains("the group name `self` is not a snake_case Rust identifier"), "{e}");
    }
}
