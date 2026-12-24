//! Names: model keys to Rust identifiers and literals.
//!
//! Choice keys (prop and axis keys) are snake case in the model and
//! PascalCase in Rust: `text_right` ↔ `TextRight`. The two directions are the
//! same rule as `stylesheet!`'s `pascal` and `design_manifest::snake_case`,
//! so a key round-trips through Rust exactly when [`choice_key`] of its
//! [`pascal_case`] is the key again. Codegen refuses a key that doesn't,
//! rather than writing a variant that lowers to another key.
//!
//! [`pascal_case`] and [`choice_key`] are design-manifest's, the one
//! mapping the lowering and the catalog use too.

pub use design_manifest::{choice_key, pascal_case};

/// The Rust spelling of a choice key, refused when it can't come back as
/// the same key (an uppercase letter, a leading digit, `__`).
pub fn variant_of(key: &str) -> Result<String, String> {
    let variant = pascal_case(key);
    let ok = !variant.is_empty()
        && variant.starts_with(|c: char| c.is_ascii_uppercase())
        && variant.chars().all(|c| c.is_ascii_alphanumeric())
        && choice_key(&variant).as_deref() == Ok(key);
    if ok {
        Ok(variant)
    } else {
        Err(format!("the choice key `{key}` has no PascalCase variant that reads back as `{key}`; use a snake_case key"))
    }
}

/// `Badge` → `badge`, `AppTokens` → `app_tokens`.
pub fn snake_case(name: &str) -> String {
    design_manifest::snake_case(name)
}

/// `solid-bg` (a kebab tone token) → `solid_bg`.
pub fn field_of_kebab(name: &str) -> String {
    name.replace('-', "_")
}

/// An icon by catalog name (`lucide::arrow-right`) as its pack constant
/// (`icons_lucide::ARROW_RIGHT`), the form the lowering reads back.
pub fn icon_const(name: &str) -> Result<String, String> {
    let (set, icon) = name.split_once("::").ok_or_else(|| format!("the icon `{name}` is not `<set>::<name>`"))?;
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !ok(set) || !ok(icon) || set.contains('-') {
        return Err(format!("the icon `{name}` is not `<set>::<kebab-name>`"));
    }
    Ok(format!("icons_{set}::{}", icon.to_ascii_uppercase().replace('-', "_")))
}

/// A Rust string literal.
pub fn string(s: &str) -> String {
    format!("{s:?}")
}

/// Text as the literal child of `text { … }`. `ui!` draws a literal with no
/// hole as it is written, and reads one with something like a hole in it as
/// an f-string, so text that says `{name}` has no spelling there.
pub fn text_literal(s: &str) -> Result<String, String> {
    if runtime_macros_declarative::body::is_verbatim(s) {
        return Ok(string(s));
    }
    Err(format!(
        "the text `{s}`: `ui!` would read its braces as a hole; make it a prop with that default, or reword it"
    ))
}

/// Whether `s` is a plain Rust identifier (not a keyword).
pub fn is_ident(s: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in",
        "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
        "trait", "true", "type", "unsafe", "use", "where", "while", "async", "await", "dyn", "abstract", "become", "box",
        "do", "final", "macro", "override", "priv", "typeof", "unsized", "virtual", "yield", "try",
    ];
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !KEYWORDS.contains(&s)
}

/// A token group or token name as a `#[derive(Tokens)]` field: itself, or
/// a raw identifier (`type` → `r#type`) when it's a Rust keyword.
///
/// `r#type`, not `type_`: the derive drops a raw field's `r#` when it
/// names the token (`r#type.body_size` → `type-body-size`, the model's
/// name), and its accessors keep the raw ident (`t.r#type.body_size()`),
/// which the sheet lowering reads back through the same `r#` strip. A
/// `type_` field would name the tokens `type--body-size`. The keywords a
/// raw identifier can't spell (`self`, `Self`, `super`, `crate`) are
/// refused, as is anything that isn't a lowercase identifier.
pub fn token_field(s: &str) -> Result<String, String> {
    const NOT_RAW: &[&str] = &["self", "Self", "super", "crate"];
    let lower = s.chars().all(|c| !c.is_ascii_uppercase());
    // `gen` is a keyword from edition 2024; the consuming crate's edition
    // isn't known here, and `r#gen` reads the same in 2021.
    if is_ident(s) && lower && s != "gen" {
        return Ok(s.to_string());
    }
    let shaped = s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if shaped && lower && !NOT_RAW.contains(&s) {
        // Only a keyword fails `is_ident` with this shape.
        return Ok(format!("r#{s}"));
    }
    Err(format!("`{s}` is not a snake_case Rust identifier"))
}

/// A float literal for an `f32` (`12` → `12.0`).
pub fn float(n: f64) -> String {
    let s = format!("{n:?}");
    if s.contains('.') || s.contains('e') || s.contains("inf") || s.contains("NaN") {
        s
    } else {
        format!("{s}.0")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_variants_round_trip() {
        for (key, variant) in [("md", "Md"), ("text_right", "TextRight"), ("x2", "X2"), ("neutral", "Neutral")] {
            assert_eq!(variant_of(key).unwrap(), variant);
            assert_eq!(choice_key(variant).unwrap(), key);
        }
        for bad in ["Md", "a__b", "2x", "_a", "a-b", ""] {
            assert!(variant_of(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn icons_spell_as_their_pack_constant() {
        assert_eq!(icon_const("lucide::x").unwrap(), "icons_lucide::X");
        assert_eq!(icon_const("lucide::arrow-right").unwrap(), "icons_lucide::ARROW_RIGHT");
        assert_eq!(icon_const("lucide::trash-2").unwrap(), "icons_lucide::TRASH_2");
        assert!(icon_const("x").is_err());
    }

    #[test]
    fn text_literals_are_verbatim_and_floats_keep_a_fraction() {
        assert_eq!(text_literal("a { b } {{c}}").unwrap(), r#""a { b } {{c}}""#);
        assert!(text_literal("a {b}").unwrap_err().contains("would read its braces as a hole"));
        assert_eq!(float(12.0), "12.0");
        assert_eq!(float(0.5), "0.5");
    }

    /// G-7: a keyword token group or token is a raw field, which
    /// `#[derive(Tokens)]` names without the `r#`.
    #[test]
    fn keyword_token_names_are_raw_fields() {
        assert_eq!(token_field("text_muted").unwrap(), "text_muted");
        assert_eq!(token_field("type").unwrap(), "r#type");
        assert_eq!(token_field("match").unwrap(), "r#match");
        assert_eq!(token_field("gen").unwrap(), "r#gen");
        for bad in ["self", "super", "crate", "Type", "text-muted", "2x", ""] {
            assert!(token_field(bad).is_err(), "{bad}");
        }
    }
}
