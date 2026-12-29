//! Expressions (§5.6) and actions (§5.7).
//!
//! Both are JSON objects keyed by their form (`{"prop": "label"}`,
//! `{"emit": "on_change", "args": […]}`), parsed here from
//! `serde_json::Value`. The pass-2 forms (`{"state": …}`, `{"derived":
//! …}`, `{"op": …}`, and the `set`/`toggle`/… actions) parse into their
//! own variants so the check can refuse them by name ("needs declarative
//! signals (pass 2)") instead of failing to parse.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{json, Map, Value as Json};

use super::def::Literal;

/// A value computed from props, loop items and event arguments.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Lit(Literal),
    /// Read a prop (reactive).
    Prop(String),
    /// Read the loop item named `name`, or one of its fields.
    Item { name: String, field: Option<String> },
    /// One of the event's own arguments, inside an action, or a field of it
    /// when it is a record.
    Arg { index: usize, field: Option<String> },
    /// Text with holes: the data form of a `ui!` f-string.
    Template(Vec<TemplatePart>),
    Not(Box<Expr>),
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Eq(Box<Expr>, Box<Expr>),
    Ne(Box<Expr>, Box<Expr>),
    /// An optional prop is set; a list or text is non-empty is `not
    /// is_empty`.
    IsSet(Box<Expr>),
    IsEmpty(Box<Expr>),
    /// `[cond, then, else]`: the data form of an `if` expression.
    Select(Box<Expr>, Box<Expr>, Box<Expr>),
    /// Reserved (pass 2): a state read.
    State(String),
    /// Reserved (pass 2): a derived read.
    Derived(String),
    /// Reserved (pass 2): a registered operator.
    Op { op: String, args: Vec<Expr> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum TemplatePart {
    Text(String),
    Expr(Expr),
}

/// What an event runs (§5.7).
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Call the component's own event prop. With no `args`, an event that
    /// takes some is given the incoming payload as it is
    /// (`{"emit": "on_change"}`).
    Emit { event: String, args: Vec<Expr> },
    /// An app route id, or `back`.
    Navigate(String),
    OpenUrl(Expr),
    /// A named action from the action registry.
    Registered { name: String, args: Vec<Expr> },
    /// A Rust function its author marked `#[declarative_fn]`, by path. A
    /// one-segment path is a function of the definition's own functions
    /// file. Read from `slot_fn` too, the key files written before `call`
    /// hold; always written as `call`.
    Call { path: String, args: Vec<Expr> },
    /// Reserved (pass 2): `set`, `toggle`, `push`, `remove_at`, `set_at`.
    Reserved { form: String, raw: Json },
}

/// The action forms pass 2 adds; each is refused in pass 1.
pub const RESERVED_ACTIONS: &[&str] = &["set", "toggle", "push", "remove_at", "set_at"];

const LITERAL_KEYS: &[&str] =
    &["text", "number", "bool", "choice", "tone", "icon", "image", "token", "color", "list", "record"];

fn single(obj: &Map<String, Json>) -> Option<(&str, &Json)> {
    (obj.len() == 1).then(|| obj.iter().next().map(|(k, v)| (k.as_str(), v))).flatten()
}

fn boxed(v: &Json) -> Result<Box<Expr>, String> {
    Expr::parse(v).map(Box::new)
}

fn list(v: &Json, what: &str) -> Result<Vec<Expr>, String> {
    v.as_array().ok_or_else(|| format!("`{what}` takes a list"))?.iter().map(Expr::parse).collect()
}

fn pair(v: &Json, what: &str) -> Result<(Box<Expr>, Box<Expr>), String> {
    match v.as_array().map(Vec::as_slice) {
        Some([a, b]) => Ok((boxed(a)?, boxed(b)?)),
        _ => Err(format!("`{what}` takes two values")),
    }
}

impl Expr {
    pub fn parse(v: &Json) -> Result<Expr, String> {
        let obj = v.as_object().ok_or_else(|| format!("an expression is an object, not `{v}`"))?;
        if let Some(name) = obj.get("item") {
            let name = name.as_str().ok_or("`item` names the loop item")?.to_string();
            let field = match obj.get("field") {
                Some(f) => Some(f.as_str().ok_or("`field` is a name")?.to_string()),
                None => None,
            };
            if obj.keys().any(|k| k != "item" && k != "field") {
                return Err(format!("`item` takes only `field`: `{v}`"));
            }
            return Ok(Expr::Item { name, field });
        }
        if let Some(index) = obj.get("arg") {
            let index = index.as_u64().ok_or("`arg` takes an index")? as usize;
            let field = match obj.get("field") {
                Some(f) => Some(f.as_str().ok_or("`field` is a name")?.to_string()),
                None => None,
            };
            if obj.keys().any(|k| k != "arg" && k != "field") {
                return Err(format!("`arg` takes only `field`: `{v}`"));
            }
            return Ok(Expr::Arg { index, field });
        }
        if let Some(op) = obj.get("op") {
            let op = op.as_str().ok_or("`op` is a name")?.to_string();
            let args = match obj.get("args") {
                Some(a) => list(a, "args")?,
                None => Vec::new(),
            };
            return Ok(Expr::Op { op, args });
        }
        let (key, val) = single(obj).ok_or_else(|| format!("an expression has one key: `{v}`"))?;
        let text = |val: &Json| val.as_str().map(str::to_string).ok_or_else(|| format!("`{key}` takes a name"));
        Ok(match key {
            k if LITERAL_KEYS.contains(&k) => {
                Expr::Lit(serde_json::from_value(v.clone()).map_err(|e| format!("literal `{v}`: {e}"))?)
            }
            "prop" => Expr::Prop(text(val)?),
            "template" => Expr::Template(
                val.as_array()
                    .ok_or("`template` takes a list")?
                    .iter()
                    .map(|p| match p {
                        Json::String(s) => Ok(TemplatePart::Text(s.clone())),
                        other => Expr::parse(other).map(TemplatePart::Expr),
                    })
                    .collect::<Result<_, _>>()?,
            ),
            "not" => Expr::Not(boxed(val)?),
            "and" => Expr::And(list(val, "and")?),
            "or" => Expr::Or(list(val, "or")?),
            "eq" => {
                let (a, b) = pair(val, "eq")?;
                Expr::Eq(a, b)
            }
            "ne" => {
                let (a, b) = pair(val, "ne")?;
                Expr::Ne(a, b)
            }
            "is_set" => Expr::IsSet(boxed(val)?),
            "is_empty" => Expr::IsEmpty(boxed(val)?),
            "select" => match val.as_array().map(Vec::as_slice) {
                Some([c, t, e]) => Expr::Select(boxed(c)?, boxed(t)?, boxed(e)?),
                _ => return Err("`select` takes [condition, then, else]".into()),
            },
            "state" => Expr::State(text(val)?),
            "derived" => Expr::Derived(text(val)?),
            other => return Err(format!("unknown expression form `{other}`")),
        })
    }

    pub fn to_json(&self) -> Json {
        let many = |xs: &[Expr]| Json::Array(xs.iter().map(Expr::to_json).collect());
        match self {
            Expr::Lit(l) => serde_json::to_value(l).expect("a literal serializes"),
            Expr::Prop(p) => json!({ "prop": p }),
            Expr::Item { name, field: Some(f) } => json!({ "item": name, "field": f }),
            Expr::Item { name, field: None } => json!({ "item": name }),
            Expr::Arg { index, field: Some(f) } => json!({ "arg": index, "field": f }),
            Expr::Arg { index, field: None } => json!({ "arg": index }),
            Expr::Template(parts) => json!({ "template": parts.iter().map(|p| match p {
                TemplatePart::Text(s) => Json::String(s.clone()),
                TemplatePart::Expr(e) => e.to_json(),
            }).collect::<Vec<_>>() }),
            Expr::Not(e) => json!({ "not": e.to_json() }),
            Expr::And(xs) => json!({ "and": many(xs) }),
            Expr::Or(xs) => json!({ "or": many(xs) }),
            Expr::Eq(a, b) => json!({ "eq": [a.to_json(), b.to_json()] }),
            Expr::Ne(a, b) => json!({ "ne": [a.to_json(), b.to_json()] }),
            Expr::IsSet(e) => json!({ "is_set": e.to_json() }),
            Expr::IsEmpty(e) => json!({ "is_empty": e.to_json() }),
            Expr::Select(c, t, e) => json!({ "select": [c.to_json(), t.to_json(), e.to_json()] }),
            Expr::State(s) => json!({ "state": s }),
            Expr::Derived(d) => json!({ "derived": d }),
            Expr::Op { op, args } => json!({ "op": op, "args": many(args) }),
        }
    }

    /// This expression and every one inside it.
    pub fn walk(&self, f: &mut dyn FnMut(&Expr)) {
        f(self);
        match self {
            Expr::Not(e) | Expr::IsSet(e) | Expr::IsEmpty(e) => e.walk(f),
            Expr::And(xs) | Expr::Or(xs) | Expr::Op { args: xs, .. } => xs.iter().for_each(|x| x.walk(f)),
            Expr::Eq(a, b) | Expr::Ne(a, b) => {
                a.walk(f);
                b.walk(f)
            }
            Expr::Select(c, t, e) => {
                c.walk(f);
                t.walk(f);
                e.walk(f)
            }
            Expr::Template(parts) => parts.iter().for_each(|p| {
                if let TemplatePart::Expr(e) = p {
                    e.walk(f)
                }
            }),
            _ => {}
        }
    }
}

impl Serialize for Expr {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.to_json().serialize(s)
    }
}

impl<'de> Deserialize<'de> for Expr {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Expr::parse(&Json::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

fn args_of(obj: &Map<String, Json>) -> Result<Vec<Expr>, String> {
    match obj.get("args") {
        Some(a) => list(a, "args"),
        None => Ok(Vec::new()),
    }
}

impl Action {
    pub fn parse(v: &Json) -> Result<Action, String> {
        let obj = v.as_object().ok_or_else(|| format!("an action is an object, not `{v}`"))?;
        let name = |key: &str| {
            obj.get(key).and_then(Json::as_str).map(str::to_string).ok_or_else(|| format!("`{key}` takes a name"))
        };
        let only = |allowed: &[&str]| -> Result<(), String> {
            match obj.keys().find(|k| !allowed.contains(&k.as_str())) {
                Some(k) => Err(format!("unexpected `{k}` in action `{v}`")),
                None => Ok(()),
            }
        };
        if obj.contains_key("emit") {
            only(&["emit", "args"])?;
            return Ok(Action::Emit { event: name("emit")?, args: args_of(obj)? });
        }
        if obj.contains_key("action") {
            only(&["action", "args"])?;
            return Ok(Action::Registered { name: name("action")?, args: args_of(obj)? });
        }
        for key in ["call", "slot_fn"] {
            if obj.contains_key(key) {
                only(&[key, "args"])?;
                return Ok(Action::Call { path: name(key)?, args: args_of(obj)? });
            }
        }
        if obj.contains_key("navigate") {
            only(&["navigate"])?;
            return Ok(Action::Navigate(name("navigate")?));
        }
        if let Some(url) = obj.get("open_url") {
            only(&["open_url"])?;
            return Ok(Action::OpenUrl(Expr::parse(url)?));
        }
        if let Some(form) = RESERVED_ACTIONS.iter().find(|f| obj.contains_key(**f)) {
            return Ok(Action::Reserved { form: (*form).to_string(), raw: v.clone() });
        }
        Err(format!("unknown action `{v}`"))
    }

    /// One action, or a list run in order.
    pub fn parse_list(v: &Json) -> Result<Vec<Action>, String> {
        match v {
            Json::Array(items) => items.iter().map(Action::parse).collect(),
            other => Ok(vec![Action::parse(other)?]),
        }
    }

    pub fn to_json(&self) -> Json {
        let many = |xs: &[Expr]| Json::Array(xs.iter().map(Expr::to_json).collect());
        let with_args = |key: &str, name: &str, args: &[Expr]| {
            let mut m = Map::new();
            m.insert(key.into(), Json::String(name.into()));
            if !args.is_empty() {
                m.insert("args".into(), many(args));
            }
            Json::Object(m)
        };
        match self {
            Action::Emit { event, args } => with_args("emit", event, args),
            Action::Registered { name, args } => with_args("action", name, args),
            Action::Call { path, args } => with_args("call", path, args),
            Action::Navigate(r) => json!({ "navigate": r }),
            Action::OpenUrl(e) => json!({ "open_url": e.to_json() }),
            Action::Reserved { raw, .. } => raw.clone(),
        }
    }

    /// The expressions this action evaluates.
    pub fn exprs(&self) -> Vec<&Expr> {
        match self {
            Action::Emit { args, .. } | Action::Registered { args, .. } | Action::Call { args, .. } => {
                args.iter().collect()
            }
            Action::OpenUrl(e) => vec![e],
            Action::Navigate(_) | Action::Reserved { .. } => Vec::new(),
        }
    }
}

/// Whether a JSON prop value is written as an action (or a list of them)
/// rather than an expression.
pub fn looks_like_action(v: &Json) -> bool {
    const KEYS: &[&str] = &["emit", "action", "call", "slot_fn", "navigate", "open_url"];
    match v {
        Json::Array(items) => !items.is_empty() && items.iter().all(looks_like_action),
        Json::Object(o) => o.keys().any(|k| KEYS.contains(&k.as_str()) || RESERVED_ACTIONS.contains(&k.as_str())),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expressions_round_trip_through_json() {
        let cases = [
            json!({"prop": "label"}),
            json!({"item": "tab", "field": "id"}),
            json!({"item": "tab"}),
            json!({"arg": 1}),
            json!({"arg": 0, "field": "id"}),
            json!({"template": ["Hi ", {"prop": "name"}]}),
            json!({"not": {"prop": "checked"}}),
            json!({"eq": [{"prop": "active"}, {"item": "tab", "field": "id"}]}),
            json!({"select": [{"prop": "compact"}, {"choice": "Sm"}, {"choice": "Md"}]}),
            json!({"is_set": {"prop": "icon"}}),
            json!({"text": "x"}),
            json!({"state": "open"}),
            json!({"op": "date.format", "args": [{"prop": "when"}]}),
        ];
        for c in cases {
            assert_eq!(Expr::parse(&c).unwrap().to_json(), c, "{c}");
        }
    }

    #[test]
    fn actions_round_trip_and_reserved_ones_parse() {
        for c in [
            json!({"emit": "on_change", "args": [{"not": {"prop": "checked"}}]}),
            json!({"emit": "on_remove"}),
            json!({"navigate": "back"}),
            json!({"action": "toast.show", "args": [{"text": "Saved"}]}),
            json!({"call": "save_profile"}),
            json!({"call": "app::actions::save", "args": [{"arg": 0, "field": "id"}]}),
            json!({"open_url": {"prop": "href"}}),
        ] {
            assert_eq!(Action::parse(&c).unwrap().to_json(), c, "{c}");
        }
        assert!(matches!(Action::parse(&json!({"set": "open", "to": {"bool": true}})), Ok(Action::Reserved { .. })));
        assert!(Action::parse(&json!({"bogus": 1})).is_err());
        assert!(looks_like_action(&json!([{"emit": "a"}, {"navigate": "b"}])));
        assert!(!looks_like_action(&json!({"prop": "on_change"})));
    }

    /// Files written before `call` name the same action `slot_fn`.
    #[test]
    fn slot_fn_loads_as_call() {
        let old = json!({"slot_fn": "save_profile", "args": [{"prop": "id"}]});
        assert!(looks_like_action(&old));
        assert_eq!(Action::parse(&old).unwrap().to_json(), json!({"call": "save_profile", "args": [{"prop": "id"}]}));
    }

    #[test]
    fn malformed_expressions_say_why() {
        assert!(Expr::parse(&json!({"arg": 0, "of": "x"})).unwrap_err().contains("only `field`"));
        assert!(Expr::parse(&json!({"eq": [{"prop": "a"}]})).unwrap_err().contains("two values"));
        assert!(Expr::parse(&json!({"prop": "a", "text": "b"})).unwrap_err().contains("one key"));
        assert!(Expr::parse(&json!({"frobnicate": 1})).unwrap_err().contains("unknown expression"));
    }
}
