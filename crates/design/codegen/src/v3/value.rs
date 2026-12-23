//! Model values (§3.5) as Rust, spelled by the manifest's shape for their
//! place, so every style type the framework has (and every variant it
//! adds later) has one spelling with no table here.
//!
//! | Model value | Rust | Where |
//! |---|---|---|
//! | `{"token": "color-surface"}` | `t.color.surface()` | a sheet rule ([`TokenNames`]) |
//! | `{"token": "intent-primary-solid-bg"}` | `t.intent("primary").solid_bg()` | a tone token |
//! | `{"color": "#fff"}` | `Color("#fff".into())` | |
//! | `{"px": 8}` | `8.0` in a rule, `Length::Px(8.0)` inside a struct or a token value | |
//! | `{"percent": 50}`, `{"auto": true}` | `Length::Percent(50.0)`, `Length::Auto` | any payload enum the same way |
//! | `{"choice": "Row"}` | `FlexDirection::Row` | unit enums |
//! | a struct | `Shadow { offset_x: …, color: Some(…), … }`, every field | |
//! | `{"number": 0.5}`, `{"bool": true}` | `0.5`, `true` | |
//! | flags | `Type::TOP \| Type::BOTTOM` | |
//!
//! These are the spellings WP-J's sheet lowering reads back
//! (`runtime_macros_declarative::sheet`). A tone template
//! (`{"token": "intent-{tone}-solid-bg"}`) is refused: no compilable
//! `component_styles!` binds a tone to a rule block yet, so the template
//! form waits for a sheet form that does.

use std::collections::BTreeMap;

use design_manifest::{snake_case, Manifest, Payload, Shape, TypeSchema};
use serde_json::Value as Json;

use super::names;
use super::Imports;

/// Token runtime name → the accessor a rule block's `t` reads it with.
#[derive(Default)]
pub(super) struct TokenNames {
    accessors: BTreeMap<String, String>,
    /// Tone group → its token names (kebab), for a clear refusal.
    groups: BTreeMap<String, Vec<String>>,
}

impl TokenNames {
    pub(super) fn new(set: Option<&design_model::v3::TokenSet>, themes: &[design_model::v3::ResolvedTheme]) -> TokenNames {
        let mut out = TokenNames::default();
        if let Some(set) = set {
            for (group, tokens) in set.groups.iter() {
                for (token, _) in tokens.iter() {
                    // A name with no field spelling (`self`) is refused by
                    // the token module; reading it here keeps the plain name.
                    let f = |s: &str| names::token_field(s).unwrap_or_else(|_| s.to_string());
                    out.accessors.insert(design_model::v3::theme::set_token(group, token), format!("t.{}.{}()", f(group), f(token)));
                }
            }
        }
        for theme in themes {
            for (group, g) in &theme.groups {
                let entry = out.groups.entry(group.clone()).or_default();
                for t in &g.tokens {
                    if !entry.contains(t) {
                        entry.push(t.clone());
                    }
                }
                for member in &g.members {
                    for token in &g.tokens {
                        out.accessors.insert(
                            design_model::v3::derive::tone_token(group, member, token),
                            format!(
                                "t.{}({}).{}()",
                                names::token_field(group).unwrap_or_else(|_| group.clone()),
                                names::string(member),
                                names::token_field(&names::field_of_kebab(token)).unwrap_or_else(|_| names::field_of_kebab(token))
                            ),
                        );
                    }
                }
            }
        }
        out
    }

    fn accessor(&self, name: &str) -> Result<&str, String> {
        if name.contains('{') {
            return Err(format!(
                "the token template `{name}`: tone templates need a sheet form that binds a tone to a rule block, \
                 which doesn't exist yet; use a literal tone token (`intent-primary-solid-bg`)"
            ));
        }
        self.accessors.get(name).map(String::as_str).ok_or_else(|| format!("the token `{name}` is not in the project's token set or its themes' tone groups"))
    }
}

/// What spelling a value needs.
pub(super) struct ValueCx<'a> {
    pub m: &'a Manifest,
    pub tokens: &'a TokenNames,
    pub imports: &'a mut Imports,
    pub surface: &'a str,
    /// Set when a token accessor was written (the block binds `t`).
    pub used_t: bool,
}

impl ValueCx<'_> {
    fn ty(&mut self, name: &str) -> String {
        self.imports.add(&format!("{}::{name}", self.surface));
        name.to_string()
    }
}

/// A style property's value. `top` is true for the property's whole value
/// (scalars are wrapped as `{"number": n}` there, bare inside a struct).
pub(super) fn spell(v: &Json, shape: &Shape, cx: &mut ValueCx, top: bool) -> Result<String, String> {
    match shape {
        Shape::Tokenized { of } => {
            if let Some(name) = single(v, "token") {
                let name = name.as_str().ok_or("`token` takes a token name")?;
                let accessor = cx.tokens.accessor(name)?.to_string();
                cx.used_t = true;
                return Ok(accessor);
            }
            // A px length in a rule is the bare number (`padding: 8.0`).
            if top && matches!(&**of, Shape::Named { name } if name == "Length") {
                if let Some(px) = single(v, "px").and_then(Json::as_f64) {
                    return Ok(names::float(px));
                }
            }
            spell(v, of, cx, top)
        }
        Shape::Color => {
            let c = single(v, "color").and_then(Json::as_str).ok_or_else(|| format!("expected {{\"color\": …}}, got `{v}`"))?;
            Ok(format!("{}({}.into())", cx.ty("Color"), names::string(c)))
        }
        Shape::Number { integer } => {
            let n = scalar(v, "number", top).and_then(Json::as_f64).ok_or_else(|| format!("expected a number, got `{v}`"))?;
            Ok(if *integer { format!("{}", n as i64) } else { names::float(n) })
        }
        Shape::Bool => {
            let b = scalar(v, "bool", top).and_then(Json::as_bool).ok_or_else(|| format!("expected a bool, got `{v}`"))?;
            Ok(b.to_string())
        }
        Shape::Text => {
            let s = scalar(v, "text", top).and_then(Json::as_str).ok_or_else(|| format!("expected text, got `{v}`"))?;
            Ok(format!("{}.into()", names::string(s)))
        }
        Shape::Unit => Ok("()".into()),
        Shape::Option { of } => match v {
            Json::Null => Ok("None".into()),
            v => Ok(format!("Some({})", spell(v, of, cx, top)?)),
        },
        Shape::List { of } => {
            let items = v.as_array().ok_or_else(|| format!("expected a list, got `{v}`"))?;
            let parts: Result<Vec<String>, String> = items.iter().map(|i| spell(i, of, cx, false)).collect();
            Ok(format!("vec![{}]", parts?.join(", ")))
        }
        Shape::Tuple { items } => Ok(format!("({})", tuple(v, items, cx)?.join(", "))),
        Shape::Map { .. } => Err(format!("`{v}`: a map value has no Rust spelling here")),
        Shape::Named { name } => {
            let schema = cx.m.types.get(name).ok_or_else(|| format!("the manifest has no type `{name}`"))?.clone();
            named(v, name, &schema, cx)
        }
    }
}

fn named(v: &Json, name: &str, schema: &TypeSchema, cx: &mut ValueCx) -> Result<String, String> {
    match schema {
        TypeSchema::Enum { variants } if variants.iter().all(|x| x.payload == Payload::Unit) => {
            let key = single(v, "choice").and_then(Json::as_str).ok_or_else(|| format!("expected {{\"choice\": …}} of {name}, got `{v}`"))?;
            if !variants.iter().any(|x| x.name == key) {
                return Err(format!("`{key}` is not a {name}"));
            }
            Ok(format!("{}::{key}", cx.ty(name)))
        }
        TypeSchema::Enum { variants } => {
            let obj = v.as_object().filter(|o| o.len() == 1).ok_or_else(|| format!("expected one {name} variant, got `{v}`"))?;
            let (key, payload) = obj.iter().next().expect("one entry");
            let variant = variants.iter().find(|x| snake_case(&x.name) == *key).ok_or_else(|| format!("`{key}` is not a {name}"))?;
            let ty = cx.ty(name);
            Ok(match &variant.payload {
                Payload::Unit => format!("{ty}::{}", variant.name),
                Payload::Newtype { of } => format!("{ty}::{}({})", variant.name, spell(payload, of, cx, false)?),
                Payload::Tuple { items } => format!("{ty}::{}({})", variant.name, tuple(payload, items, cx)?.join(", ")),
                Payload::Struct { fields } => format!("{ty}::{} {{ {} }}", variant.name, fields_of(payload, fields, cx)?),
            })
        }
        TypeSchema::Struct { fields } => {
            let ty = cx.ty(name);
            Ok(format!("{ty} {{ {} }}", fields_of(v, fields, cx)?))
        }
        TypeSchema::TupleStruct { items } => {
            let ty = cx.ty(name);
            Ok(format!("{ty}({})", tuple(v, items, cx)?.join(", ")))
        }
        TypeSchema::Newtype { of } => {
            let ty = cx.ty(name);
            Ok(format!("{ty}({})", spell(v, of, cx, false)?))
        }
        TypeSchema::Flags { flags } => {
            let items = single(v, "list").and_then(Json::as_array).ok_or_else(|| format!("expected {{\"list\": […]}} of {name}, got `{v}`"))?;
            if items.is_empty() {
                return Err(format!("an empty {name} set has no Rust spelling here; leave the property unset"));
            }
            let ty = cx.ty(name);
            let mut parts = Vec::new();
            for item in items {
                let f = single(item, "choice").and_then(Json::as_str).ok_or_else(|| format!("expected {{\"choice\": …}}, got `{item}`"))?;
                if !flags.iter().any(|x| x == f) {
                    return Err(format!("`{f}` is not a {name} flag"));
                }
                parts.push(format!("{ty}::{f}"));
            }
            Ok(parts.join(" | "))
        }
    }
}

fn fields_of(v: &Json, fields: &[design_manifest::Field], cx: &mut ValueCx) -> Result<String, String> {
    let obj = v.as_object().ok_or_else(|| format!("expected an object, got `{v}`"))?;
    let mut parts = Vec::new();
    for f in fields {
        let value = match obj.get(&f.name) {
            Some(item) => spell(item, &f.shape, cx, false).map_err(|e| format!("{}: {e}", f.name))?,
            None if matches!(f.shape, Shape::Option { .. }) => "None".to_string(),
            None => return Err(format!("missing field `{}`", f.name)),
        };
        parts.push(format!("{}: {value}", f.name));
    }
    Ok(parts.join(", "))
}

fn tuple(v: &Json, items: &[Shape], cx: &mut ValueCx) -> Result<Vec<String>, String> {
    let arr = v.as_array().filter(|a| a.len() == items.len()).ok_or_else(|| format!("expected a list of {}, got `{v}`", items.len()))?;
    arr.iter().zip(items).map(|(item, shape)| spell(item, shape, cx, false)).collect()
}

/// A token's value in a theme constructor: `Color("#…".into())`,
/// `Length::Px(4.0)`, `1.45`.
pub(super) fn token_value(v: &Json, kind: &str, cx: &mut ValueCx) -> Result<String, String> {
    match kind {
        "color" => spell(v, &Shape::Color, cx, true),
        "length" => spell(v, &Shape::Named { name: "Length".into() }, cx, false),
        "number" => spell(v, &Shape::Number { integer: false }, cx, true),
        other => Err(format!("`{other}` is not a token kind")),
    }
}

/// `{"key": x}` → `x`.
fn single<'a>(v: &'a Json, key: &str) -> Option<&'a Json> {
    v.as_object().filter(|o| o.len() == 1).and_then(|o| o.get(key))
}

fn scalar<'a>(v: &'a Json, key: &str, top: bool) -> Option<&'a Json> {
    match single(v, key) {
        Some(x) => Some(x),
        None if !top && !v.is_object() => Some(v),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manifest() -> Manifest {
        design_manifest::generate()
    }

    fn rule(prop: &str, v: Json) -> Result<String, String> {
        let m = manifest();
        let shape = m.style_property(prop).unwrap().value.clone();
        let set: design_model::v3::TokenSet =
            serde_json::from_value(json!({"format": 3, "kind": "tokens", "name": "T", "groups": {"color": {"surface": "color"}}})).unwrap();
        let tokens = TokenNames::new(Some(&set), &[]);
        let mut imports = Imports::default();
        let mut cx = ValueCx { m: &m, tokens: &tokens, imports: &mut imports, surface: "runtime_core", used_t: false };
        spell(&v, &shape, &mut cx, true)
    }

    #[test]
    fn rules_spell_by_the_property_shape() {
        assert_eq!(rule("background", json!({"token": "color-surface"})).unwrap(), "t.color.surface()");
        assert_eq!(rule("background", json!({"color": "#fff"})).unwrap(), "Color(\"#fff\".into())");
        assert_eq!(rule("padding_top", json!({"px": 8})).unwrap(), "8.0");
        assert_eq!(rule("width", json!({"percent": 50})).unwrap(), "Length::Percent(50.0)");
        assert_eq!(rule("width", json!({"auto": true})).unwrap(), "Length::Auto");
        assert_eq!(rule("flex_direction", json!({"choice": "Row"})).unwrap(), "FlexDirection::Row");
        assert_eq!(rule("opacity", json!({"number": 0.5})).unwrap(), "0.5");
        assert!(rule("background", json!({"token": "intent-{tone}-solid-bg"})).unwrap_err().contains("tone templates"));
        assert!(rule("background", json!({"token": "color-nope"})).unwrap_err().contains("not in the project"));
    }
}
