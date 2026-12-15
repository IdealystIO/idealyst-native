//! Prop values: the closed set a model can put in a prop.
//!
//! On disk each value is a one-key object (`{"text": "Save"}`), except a
//! record, whose type sits beside its fields (`{"record":
//! "idea_ui_layout::Action", "label": {"text": "Save"}}`). There is no raw
//! colour, length or style value of any kind: a look is a choice, a token
//! or code.

use std::collections::BTreeMap;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value as Json};

/// One prop value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// A literal string.
    Text(String),
    Bool(bool),
    Number(f64),
    /// A choice key from the prop's control (`"Danger"`, `"lg"`).
    Choice(String),
    /// A present optional. A plain value where the prop is optional means
    /// the same; `some` is for saying it outright.
    Some(Box<Value>),
    /// An absent optional.
    None,
    /// A composite edited part by part, one value per part in order.
    Group(Vec<Value>),
    /// A list prop (`PageHeader.actions`).
    List(Vec<Value>),
    /// A value-type record (`Action`, `Crumb`): its type path and its
    /// parts by name. A part holding a [`Value::Handler`] is the record's
    /// callback.
    Record { ty: String, fields: BTreeMap<String, Value> },
    /// A style token by path (`spacing.md`).
    Token(String),
    /// An icon, `<set>::<name>` (`lucide::pencil`).
    Icon(String),
    /// A catalogued project stylesheet builder.
    Sheet(String),
    /// Read-only binding to state or derived, or to a `for` item.
    Read(String),
    /// Two-way binding to state.
    Bind(String),
    /// A handler entry by id.
    Handler(String),
    /// A hand-written expression of the prop's type, by slot name.
    Slot(String),
}

impl Value {
    /// The key this value is written under (`"text"`, `"record"`).
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Text(_) => "text",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::Choice(_) => "choice",
            Value::Some(_) => "some",
            Value::None => "none",
            Value::Group(_) => "group",
            Value::List(_) => "list",
            Value::Record { .. } => "record",
            Value::Token(_) => "token",
            Value::Sheet(_) => "sheet",
            Value::Icon(_) => "icon",
            Value::Read(_) => "read",
            Value::Bind(_) => "bind",
            Value::Handler(_) => "handler",
            Value::Slot(_) => "slot",
        }
    }

    /// This value as model JSON.
    pub fn to_json(&self) -> Json {
        let one = |k: &str, v: Json| {
            let mut m = Map::new();
            m.insert(k.to_string(), v);
            Json::Object(m)
        };
        match self {
            Value::Text(s) => one("text", Json::String(s.clone())),
            Value::Bool(b) => one("bool", Json::Bool(*b)),
            Value::Number(n) => one("number", serde_json::Number::from_f64(*n).map_or(Json::Null, Json::Number)),
            Value::Choice(s) => one("choice", Json::String(s.clone())),
            Value::Some(v) => one("some", v.to_json()),
            Value::None => one("none", Json::Bool(true)),
            Value::Group(vs) => one("group", Json::Array(vs.iter().map(Value::to_json).collect())),
            Value::List(vs) => one("list", Json::Array(vs.iter().map(Value::to_json).collect())),
            Value::Record { ty, fields } => {
                let mut m = Map::new();
                m.insert("record".into(), Json::String(ty.clone()));
                for (k, v) in fields {
                    m.insert(k.clone(), v.to_json());
                }
                Json::Object(m)
            }
            Value::Token(s) => one("token", Json::String(s.clone())),
            Value::Sheet(s) => one("sheet", Json::String(s.clone())),
            Value::Icon(s) => one("icon", Json::String(s.clone())),
            Value::Read(s) => one("read", Json::String(s.clone())),
            Value::Bind(s) => one("bind", Json::String(s.clone())),
            Value::Handler(s) => one("handler", Json::String(s.clone())),
            Value::Slot(s) => one("slot", Json::String(s.clone())),
        }
    }

    /// Parse model JSON. The error names what was wrong.
    pub fn from_json(json: &Json) -> Result<Value, String> {
        let Json::Object(m) = json else {
            return Err(format!("a value is a one-key object like {{\"text\": \"…\"}}, got {json}"));
        };
        if let Some(ty) = m.get("record") {
            let ty = ty.as_str().ok_or("`record` names the record's type, a string")?.to_string();
            let mut fields = BTreeMap::new();
            for (k, v) in m.iter().filter(|(k, _)| k.as_str() != "record") {
                fields.insert(k.clone(), Value::from_json(v).map_err(|e| format!("record part `{k}`: {e}"))?);
            }
            return Ok(Value::Record { ty, fields });
        }
        if m.len() != 1 {
            let keys: Vec<&String> = m.keys().collect();
            return Err(format!("a value has exactly one key, got {keys:?}"));
        }
        let (k, v) = m.iter().next().expect("one key");
        let string = || v.as_str().map(str::to_string).ok_or_else(|| format!("`{k}` takes a string, got {v}"));
        let list = || -> Result<Vec<Value>, String> {
            v.as_array()
                .ok_or_else(|| format!("`{k}` takes an array, got {v}"))?
                .iter()
                .enumerate()
                .map(|(i, e)| Value::from_json(e).map_err(|err| format!("`{k}`[{i}]: {err}")))
                .collect()
        };
        Ok(match k.as_str() {
            "text" => Value::Text(string()?),
            "bool" => Value::Bool(v.as_bool().ok_or_else(|| format!("`bool` takes true or false, got {v}"))?),
            "number" => Value::Number(v.as_f64().ok_or_else(|| format!("`number` takes a number, got {v}"))?),
            "choice" => Value::Choice(string()?),
            "some" => Value::Some(Box::new(Value::from_json(v)?)),
            "none" => Value::None,
            "group" => Value::Group(list()?),
            "list" => Value::List(list()?),
            "token" => Value::Token(string()?),
            "sheet" => Value::Sheet(string()?),
            "icon" => Value::Icon(string()?),
            "read" => Value::Read(string()?),
            "bind" => Value::Bind(string()?),
            "handler" => Value::Handler(string()?),
            "slot" => Value::Slot(string()?),
            other => {
                return Err(format!(
                    "unknown value kind `{other}`: one of text, bool, number, choice, some, none, group, list, \
                     record, token, icon, sheet, read, bind, handler, slot (there are no raw colours, lengths or styles)"
                ))
            }
        })
    }

    /// Every state, derived or item id this value reads or binds.
    pub fn refs(&self, out: &mut Vec<String>) {
        match self {
            Value::Read(id) | Value::Bind(id) => out.push(id.clone()),
            Value::Some(v) => v.refs(out),
            Value::Group(vs) | Value::List(vs) => vs.iter().for_each(|v| v.refs(out)),
            Value::Record { fields, .. } => fields.values().for_each(|v| v.refs(out)),
            _ => {}
        }
    }

    /// Every handler id this value names.
    pub fn handlers(&self, out: &mut Vec<String>) {
        match self {
            Value::Handler(id) => out.push(id.clone()),
            Value::Some(v) => v.handlers(out),
            Value::Group(vs) | Value::List(vs) => vs.iter().for_each(|v| v.handlers(out)),
            Value::Record { fields, .. } => fields.values().for_each(|v| v.handlers(out)),
            _ => {}
        }
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.to_json().serialize(s)
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let json = Json::deserialize(d)?;
        Value::from_json(&json).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_round_trips_through_json() {
        let mut fields = BTreeMap::new();
        fields.insert("label".to_string(), Value::Text("Save".into()));
        fields.insert("on_press".to_string(), Value::Handler("save".into()));
        let values = [
            Value::Text("a".into()),
            Value::Bool(true),
            Value::Number(2.0),
            Value::Choice("Lg".into()),
            Value::Some(Box::new(Value::Text("x".into()))),
            Value::None,
            Value::Group(vec![Value::Bool(false)]),
            Value::List(vec![Value::Record { ty: "idea_ui_layout::Action".into(), fields }]),
            Value::Token("spacing.md".into()),
            Value::Icon("lucide::pencil".into()),
            Value::Read("s".into()),
            Value::Bind("s".into()),
            Value::Handler("h".into()),
            Value::Slot("name_error".into()),
        ];
        for v in values {
            let back = Value::from_json(&v.to_json()).unwrap();
            assert_eq!(back, v);
        }
    }

    #[test]
    fn raw_style_values_have_no_spelling() {
        let err = Value::from_json(&serde_json::json!({"color": "#ff0000"})).unwrap_err();
        assert!(err.contains("no raw colours"), "{err}");
        assert!(Value::from_json(&serde_json::json!({"text": "a", "bool": true})).is_err());
    }
}
