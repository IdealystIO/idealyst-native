//! The `theme-only` advice over model sheets (§3.5, D-11): a warning for a
//! literal colour on a colour property or a literal size on a spacing or
//! type-scale property, the same advice hand-written Rust gets from
//! `idealyst lint`. Raw values stay legal; this never errors.
//!
//! The three predicates are COPIES of the ones in
//! `crates/tools/lint/src/rules/theme_only.rs`, which works on Rust tokens
//! through syn (a dependency this wasm-buildable crate doesn't take).
//! Both test suites run the table in `theme_only_cases.txt`, so an edit to
//! one copy that the other lacks fails a test.

use serde_json::Value as Json;

/// Properties a theme's colours decide (`StyleRules` field names).
/// Copied from the lint rule; keep in step.
pub fn colour_property(name: &str) -> bool {
    name.contains("color") || name.contains("background") || matches!(name, "fill" | "stroke" | "tint" | "shadow")
}

/// Properties the theme's spacing and type scales decide.
/// Copied from the lint rule; keep in step.
pub fn size_property(name: &str) -> bool {
    name.starts_with("padding") || name.starts_with("margin") || name.contains("radius") || name.contains("gap") || name == "font_size"
}

/// A string that is a CSS colour literal.
/// Copied from the lint rule; keep in step.
pub fn colour_literal(s: &str) -> bool {
    let s = s.trim();
    let hex = s.strip_prefix('#').is_some_and(|h| matches!(h.len(), 3 | 4 | 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit()));
    hex || ["rgb(", "rgba(", "hsl(", "hsla("].iter().any(|p| s.starts_with(p))
}

/// The warning for `property: value`, if the theme should decide it.
pub fn advice(property: &str, value: &Json) -> Option<String> {
    if colour_property(property) {
        if let Some(c) = literal_colour(value) {
            let what = if colour_literal(&c) { "a literal colour" } else { "a named colour" };
            return Some(format!("`{property}` is {what} `{c}`; a colour token follows the theme"));
        }
    }
    if size_property(property) {
        let obj = value.as_object().filter(|o| o.len() == 1)?;
        let (unit, n) = obj.iter().next()?;
        if matches!(unit.as_str(), "px" | "number") && n.as_f64().is_some_and(|n| n != 0.0) {
            return Some(format!("`{property}` is a literal size `{n}`; a spacing or type token follows the theme"));
        }
    }
    None
}

/// The first `{"color": …}` anywhere inside `value`.
fn literal_colour(value: &Json) -> Option<String> {
    match value {
        Json::Object(o) => {
            if let (1, Some(Json::String(c))) = (o.len(), o.get("color")) {
                return Some(c.clone());
            }
            o.values().find_map(literal_colour)
        }
        Json::Array(a) => a.iter().find_map(literal_colour),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The shared table (see the module docs): `predicate|input|verdict`.
    #[test]
    fn predicates_match_the_shared_table() {
        let table = include_str!("theme_only_cases.txt");
        let mut n = 0;
        for line in table.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let [pred, input, verdict] = line.split('|').collect::<Vec<_>>()[..] else { panic!("bad line `{line}`") };
            let got = match pred {
                "colour_property" => colour_property(input),
                "size_property" => size_property(input),
                "colour_literal" => colour_literal(input),
                other => panic!("unknown predicate `{other}`"),
            };
            assert_eq!(got.to_string(), verdict, "{line}");
            n += 1;
        }
        assert!(n >= 10);
    }

    #[test]
    fn advice_flags_literal_colours_and_scale_sizes_only() {
        assert!(advice("background", &json!({"color": "#ff0000"})).is_some());
        assert!(advice("shadow", &json!({"color": {"color": "#000"}, "offset_x": 0})).is_some());
        assert!(advice("background", &json!({"token": "color-surface"})).is_none());
        assert!(advice("padding_top", &json!({"px": 12})).is_some());
        assert!(advice("padding_top", &json!({"px": 0})).is_none());
        assert!(advice("padding_top", &json!({"percent": 5})).is_none());
        assert!(advice("width", &json!({"px": 300})).is_none());
        assert!(advice("font_size", &json!({"number": 15})).is_some());
    }
}
