//! The values an interpreted definition computes with: what a prop holds,
//! what an expression returns and what an event carries.

use std::collections::BTreeMap;

use design_model::v3::Literal;

/// One run-time value. `Unset` is an optional prop nobody passed.
#[derive(Clone, Debug, PartialEq)]
pub enum V {
    Unset,
    Text(String),
    Number(f64),
    Bool(bool),
    Choice(String),
    Tone(String),
    Icon(String),
    Image(String),
    Token(String),
    Color(String),
    List(Vec<V>),
    Record(BTreeMap<String, V>),
}

impl V {
    pub fn of(l: &Literal) -> V {
        match l {
            Literal::Text(s) => V::Text(s.clone()),
            Literal::Number(n) => V::Number(n.as_f64().unwrap_or_default()),
            Literal::Bool(b) => V::Bool(*b),
            Literal::Choice(s) => V::Choice(s.clone()),
            Literal::Tone(s) => V::Tone(s.clone()),
            Literal::Icon(s) => V::Icon(s.clone()),
            Literal::Image(s) => V::Image(s.clone()),
            Literal::Token(s) => V::Token(s.clone()),
            Literal::Color(s) => V::Color(s.clone()),
            Literal::List(xs) => V::List(xs.iter().map(V::of).collect()),
            Literal::Record(r) => V::Record(r.iter().map(|(k, v)| (k.clone(), V::of(v))).collect()),
        }
    }

    /// A bool's value; anything else is false (the check proves a
    /// condition is a bool).
    pub fn truthy(&self) -> bool {
        matches!(self, V::Bool(true))
    }

    /// `is_set`: an optional prop was passed.
    pub fn is_set(&self) -> bool {
        !matches!(self, V::Unset)
    }

    /// `is_empty`: an unset value, empty text or an empty list.
    pub fn is_empty(&self) -> bool {
        match self {
            V::Unset => true,
            V::Text(s) => s.is_empty(),
            V::List(xs) => xs.is_empty(),
            _ => false,
        }
    }

    /// The value as text, as a `ui!` f-string hole formats it: a number
    /// with no fraction prints without `.0`, as Rust's `{}` does for `f32`.
    pub fn text(&self) -> String {
        match self {
            V::Unset => String::new(),
            V::Text(s) | V::Choice(s) | V::Tone(s) | V::Icon(s) | V::Image(s) | V::Token(s) | V::Color(s) => s.clone(),
            V::Number(n) => format!("{n}"),
            V::Bool(b) => b.to_string(),
            V::List(_) | V::Record(_) => String::new(),
        }
    }

    pub fn number(&self) -> f64 {
        match self {
            V::Number(n) => *n,
            _ => 0.0,
        }
    }

    /// The arm an axis bound to this value selects: a choice or tone key,
    /// or `on`/`off` for a bool (WP-B: a bool binds an on/off axis).
    pub fn arm(&self) -> Option<String> {
        match self {
            V::Choice(s) | V::Tone(s) | V::Text(s) => Some(s.clone()),
            V::Bool(true) => Some("on".into()),
            V::Bool(false) => Some("off".into()),
            _ => None,
        }
    }

    /// A field of a record (`{"item": "tab", "field": "id"}`).
    pub fn field(&self, name: &str) -> V {
        match self {
            V::Record(r) => r.get(name).cloned().unwrap_or(V::Unset),
            _ => V::Unset,
        }
    }

    /// A stable text form for keys and rebuild identity.
    pub fn key(&self) -> String {
        format!("{self:?}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_formats_like_an_f_string_hole() {
        assert_eq!(V::Number(14.0).text(), "14");
        assert_eq!(V::Number(0.5).text(), "0.5");
        assert_eq!(V::Unset.text(), "");
        assert_eq!(V::Choice("Md".into()).text(), "Md");
    }

    #[test]
    fn a_bool_selects_the_on_or_off_arm() {
        assert_eq!(V::Bool(true).arm().as_deref(), Some("on"));
        assert_eq!(V::Bool(false).arm().as_deref(), Some("off"));
        assert_eq!(V::Choice("primary".into()).arm().as_deref(), Some("primary"));
        assert_eq!(V::Number(1.0).arm(), None);
    }

    #[test]
    fn literals_convert_with_their_structure() {
        let l: Literal = serde_json::from_value(serde_json::json!({"list": [{"record": {"id": {"text": "a"}}}]})).unwrap();
        let v = V::of(&l);
        let V::List(rows) = &v else { panic!("a list") };
        assert_eq!(rows[0].field("id"), V::Text("a".into()));
        assert!(!v.is_empty());
    }
}
