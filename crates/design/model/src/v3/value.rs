//! Style values (§3.5) checked against the manifest's shape for their
//! property.
//!
//! The manifest traces every style type's shape from the framework, so
//! one walk covers every property, including struct values (`Shadow`,
//! `Transition`, `TrackSize` lists) and variants the framework adds later
//! (a viewport unit is valid the moment `Length` has it). The forms:
//!
//! | Shape | Model value |
//! |---|---|
//! | token or literal | `{"token": "color-surface"}`, or the literal's form |
//! | colour | `{"color": "#RRGGBB"}` |
//! | enum of unit variants | `{"choice": "Row"}` |
//! | enum with payloads (`Length`, `TrackSize`) | `{"px": 12}`, `{"auto": true}`, `{"minmax": [a, b]}`: the variant in snake case, its payload (`true` for a unit variant) |
//! | struct | an object of its fields (an `Option` field may be left out) |
//! | list, tuple | an array |
//! | flags | `{"list": [{"choice": "TOP"}, …]}` |
//! | number, bool, text | `{"number": n}`, `{"bool": b}`, `{"text": s}` as a property's whole value; plain JSON inside a struct, list or tuple |

use design_manifest::{snake_case, Manifest, Payload, Shape, TypeSchema};
use serde_json::Value as Json;

/// The token kind a token stands in for in a `Tokenized` of `of`.
pub fn token_kind_of(of: &Shape) -> &'static str {
    match of {
        Shape::Color => "color",
        Shape::Named { name } if name == "Length" => "length",
        _ => "number",
    }
}

/// Check `v` against `shape`. `top` is true for a property's whole value.
/// Every token met is passed to `token` with the kind its place needs.
pub fn check_value(
    v: &Json,
    shape: &Shape,
    m: &Manifest,
    top: bool,
    token: &mut dyn FnMut(&str, &'static str),
) -> Result<(), String> {
    match shape {
        Shape::Tokenized { of } => {
            if let Some(name) = single(v, "token") {
                let name = name.as_str().ok_or("`token` takes a token name")?;
                token(name, token_kind_of(of));
                return Ok(());
            }
            check_value(v, of, m, top, token)
        }
        Shape::Color => {
            let c = single(v, "color").and_then(Json::as_str).ok_or_else(|| format!("expected {{\"color\": …}}, got `{v}`"))?;
            if c.trim().is_empty() {
                return Err("an empty colour".into());
            }
            Ok(())
        }
        Shape::Number { integer } => {
            let n = scalar(v, "number", top).and_then(Json::as_f64).ok_or_else(|| expected("number", top, v))?;
            if *integer && n.fract() != 0.0 {
                return Err(format!("{n} is not a whole number"));
            }
            Ok(())
        }
        Shape::Bool => scalar(v, "bool", top).and_then(Json::as_bool).map(|_| ()).ok_or_else(|| expected("bool", top, v)),
        Shape::Text => scalar(v, "text", top).and_then(Json::as_str).map(|_| ()).ok_or_else(|| expected("text", top, v)),
        Shape::Unit => match v {
            Json::Null | Json::Bool(true) => Ok(()),
            _ => Err(format!("expected `true`, got `{v}`")),
        },
        Shape::Option { of } => match v {
            Json::Null => Ok(()),
            v => check_value(v, of, m, top, token),
        },
        Shape::List { of } => {
            let items = v.as_array().ok_or_else(|| format!("expected a list, got `{v}`"))?;
            for (i, item) in items.iter().enumerate() {
                check_value(item, of, m, false, token).map_err(|e| format!("[{i}]: {e}"))?;
            }
            Ok(())
        }
        Shape::Tuple { items } => tuple(v, items, m, token),
        Shape::Map { value, .. } => {
            let obj = v.as_object().ok_or_else(|| format!("expected an object, got `{v}`"))?;
            for (k, item) in obj {
                check_value(item, value, m, false, token).map_err(|e| format!("{k}: {e}"))?;
            }
            Ok(())
        }
        Shape::Named { name } => {
            let schema = m.types.get(name).ok_or_else(|| format!("the manifest has no type `{name}`"))?;
            named(v, name, schema, m, token)
        }
    }
}

fn named(
    v: &Json,
    name: &str,
    schema: &TypeSchema,
    m: &Manifest,
    token: &mut dyn FnMut(&str, &'static str),
) -> Result<(), String> {
    match schema {
        TypeSchema::Enum { variants } if variants.iter().all(|x| x.payload == Payload::Unit) => {
            let key = single(v, "choice").and_then(Json::as_str).ok_or_else(|| format!("expected {{\"choice\": …}} of {name}, got `{v}`"))?;
            if variants.iter().any(|x| x.name == key) {
                Ok(())
            } else {
                Err(format!("`{key}` is not a {name} (one of {})", variants.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ")))
            }
        }
        TypeSchema::Enum { variants } => {
            let obj = v.as_object().filter(|o| o.len() == 1).ok_or_else(|| format!("expected one {name} variant as {{\"<variant>\": …}}, got `{v}`"))?;
            let (key, payload) = obj.iter().next().expect("one entry");
            let variant = variants.iter().find(|x| snake_case(&x.name) == *key).ok_or_else(|| {
                format!("`{key}` is not a {name} (one of {})", variants.iter().map(|x| snake_case(&x.name)).collect::<Vec<_>>().join(", "))
            })?;
            match &variant.payload {
                Payload::Unit => match payload {
                    Json::Bool(true) => Ok(()),
                    _ => Err(format!("`{key}` takes `true`")),
                },
                Payload::Newtype { of } => check_value(payload, of, m, false, token).map_err(|e| format!("{key}: {e}")),
                Payload::Tuple { items } => tuple(payload, items, m, token).map_err(|e| format!("{key}: {e}")),
                Payload::Struct { fields } => fields_of(payload, fields, m, token).map_err(|e| format!("{key}: {e}")),
            }
        }
        TypeSchema::Struct { fields } => fields_of(v, fields, m, token),
        TypeSchema::TupleStruct { items } => tuple(v, items, m, token),
        TypeSchema::Newtype { of } => check_value(v, of, m, false, token),
        TypeSchema::Flags { flags } => {
            let items = single(v, "list").and_then(Json::as_array).ok_or_else(|| format!("expected {{\"list\": [{{\"choice\": …}}]}} of {name}, got `{v}`"))?;
            for item in items {
                let f = single(item, "choice").and_then(Json::as_str).ok_or_else(|| format!("expected {{\"choice\": …}}, got `{item}`"))?;
                if !flags.iter().any(|x| x == f) {
                    return Err(format!("`{f}` is not a {name} flag (one of {})", flags.join(", ")));
                }
            }
            Ok(())
        }
    }
}

fn fields_of(
    v: &Json,
    fields: &[design_manifest::Field],
    m: &Manifest,
    token: &mut dyn FnMut(&str, &'static str),
) -> Result<(), String> {
    let obj = v.as_object().ok_or_else(|| format!("expected an object, got `{v}`"))?;
    if let Some(k) = obj.keys().find(|k| !fields.iter().any(|f| &f.name == *k)) {
        return Err(format!("unknown field `{k}` (fields: {})", fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")));
    }
    for f in fields {
        match obj.get(&f.name) {
            Some(item) => check_value(item, &f.shape, m, false, token).map_err(|e| format!("{}: {e}", f.name))?,
            None if matches!(f.shape, Shape::Option { .. }) => {}
            None => return Err(format!("missing field `{}`", f.name)),
        }
    }
    Ok(())
}

fn tuple(v: &Json, items: &[Shape], m: &Manifest, token: &mut dyn FnMut(&str, &'static str)) -> Result<(), String> {
    let arr = v.as_array().filter(|a| a.len() == items.len()).ok_or_else(|| format!("expected a list of {}, got `{v}`", items.len()))?;
    for (i, (item, shape)) in arr.iter().zip(items).enumerate() {
        check_value(item, shape, m, false, token).map_err(|e| format!("[{i}]: {e}"))?;
    }
    Ok(())
}

/// `{"key": x}` → `x`.
fn single<'a>(v: &'a Json, key: &str) -> Option<&'a Json> {
    v.as_object().filter(|o| o.len() == 1).and_then(|o| o.get(key))
}

/// A scalar: wrapped as a whole property value, plain (or wrapped) inside.
fn scalar<'a>(v: &'a Json, key: &str, top: bool) -> Option<&'a Json> {
    match single(v, key) {
        Some(x) => Some(x),
        None if !top && !v.is_object() => Some(v),
        None => None,
    }
}

fn expected(key: &str, top: bool, v: &Json) -> String {
    if top {
        format!("expected {{\"{key}\": …}}, got `{v}`")
    } else {
        format!("expected a {key}, got `{v}`")
    }
}
