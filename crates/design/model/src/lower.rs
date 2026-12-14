//! A model value as the preview layer's [`ControlValue`] for one prop.
//!
//! Shared by the preview host (which renders the value) and the code
//! generator (which asks the host to spell it): both see the same value
//! the docs page's controls would produce. Literal values lower here;
//! bindings (`read`, `bind`), slots and handler ids are wired by the
//! caller, which knows the state they name.

use crate::value::Value;
use crate::vocab::{Control, ControlValue, Vocabulary};

/// `value` for a prop edited with `control`.
///
/// A plain value where the control is optional is that value present; a
/// record is its control's group, parts in the control's order, a part the
/// record leaves out at its control's [`zero`](Control::zero); a handler
/// field a record's control has no part for is accepted and left out. A
/// handler id lowers to [`ControlValue::HandlerId`]: a preview attaches a
/// no-op, a live design the model's handler. `read`, `bind` and `slot` have
/// no literal and are an error.
pub fn to_control_value(value: &Value, control: &Control, vocab: &Vocabulary) -> Result<ControlValue, String> {
    match (control, value) {
        (Control::Optional { .. }, Value::None) => Ok(ControlValue::Optional(None)),
        (Control::Optional { inner, .. }, Value::Some(v)) => {
            Ok(ControlValue::Optional(Some(Box::new(to_control_value(v, inner, vocab)?))))
        }
        (Control::Optional { inner, .. }, v) => Ok(ControlValue::Optional(Some(Box::new(to_control_value(v, inner, vocab)?)))),
        (Control::Text, Value::Text(s)) => Ok(ControlValue::Text(s.clone())),
        (Control::Element { .. }, Value::Text(s)) => Ok(ControlValue::Text(s.clone())),
        (Control::Bool, Value::Bool(b)) => Ok(ControlValue::Bool(*b)),
        (Control::Number { min, max, integer, .. }, Value::Number(n)) => {
            if *integer && n.fract() != 0.0 {
                return Err(format!("takes a whole number, got {n}"));
            }
            if min.is_some_and(|m| *n < m) || max.is_some_and(|m| *n > m) {
                return Err(format!("{n} is outside {}..={}", fmt_bound(*min), fmt_bound(*max)));
            }
            Ok(ControlValue::Number(*n))
        }
        (Control::Choice(keys), Value::Choice(k)) => {
            if keys.contains(k) {
                Ok(ControlValue::Choice(k.clone()))
            } else {
                Err(format!("`{k}` is not one of {}", keys.join(", ")))
            }
        }
        (Control::Choice(keys), Value::Icon(path)) => {
            let icon = vocab.icon(path).ok_or_else(|| format!("no icon `{path}` in the registered icon sets"))?;
            if keys.contains(&icon.choice) {
                Ok(ControlValue::Choice(icon.choice.clone()))
            } else {
                Err(format!("this prop does not take icons (`{path}`)"))
            }
        }
        (Control::Group(parts), Value::Group(values)) => {
            if parts.len() != values.len() {
                return Err(format!("takes {} parts, got {}", parts.len(), values.len()));
            }
            parts
                .iter()
                .zip(values)
                .map(|((name, c), v)| to_control_value(v, c, vocab).map_err(|e| format!("part `{name}`: {e}")))
                .collect::<Result<_, _>>()
                .map(ControlValue::Group)
        }
        (Control::Group(parts), Value::Record { fields, .. }) => {
            for (name, v) in fields {
                if !parts.iter().any(|(p, _)| p == name) && !matches!(v, Value::Handler(_)) {
                    let names: Vec<&str> = parts.iter().map(|(p, _)| p.as_str()).collect();
                    return Err(format!("the record has no part `{name}` (parts: {})", names.join(", ")));
                }
            }
            parts
                .iter()
                .map(|(name, c)| match fields.get(name) {
                    Some(v) => to_control_value(v, c, vocab).map_err(|e| format!("part `{name}`: {e}")),
                    None => Ok(c.zero()),
                })
                .collect::<Result<_, _>>()
                .map(ControlValue::Group)
        }
        (Control::List { item }, Value::List(values)) => values
            .iter()
            .enumerate()
            .map(|(i, v)| to_control_value(v, item, vocab).map_err(|e| format!("[{i}]: {e}")))
            .collect::<Result<_, _>>()
            .map(ControlValue::List),
        (Control::Handler, Value::Handler(id)) => Ok(ControlValue::HandlerId(id.clone())),
        (_, Value::Read(_) | Value::Bind(_) | Value::Slot(_)) => {
            Err(format!("`{}` has no literal value; the caller wires it", value.kind()))
        }
        (_, Value::Token(_)) => Err("props take choices; a token goes in the node's `restyle`".to_string()),
        (control, value) => Err(format!("a `{}` value doesn't fit this prop ({})", value.kind(), describe(control))),
    }
}

fn fmt_bound(b: Option<f64>) -> String {
    b.map_or_else(String::new, |b| b.to_string())
}

/// A control in words, for errors.
pub fn describe(control: &Control) -> String {
    match control {
        Control::Text => "text".into(),
        Control::Bool => "bool".into(),
        Control::Number { integer: true, .. } => "a whole number".into(),
        Control::Number { .. } => "a number".into(),
        Control::Choice(keys) => format!("a choice of {}", keys.join(", ")),
        Control::Optional { inner, .. } => format!("optional {}", describe(inner)),
        Control::Group(parts) => {
            format!("a record of {}", parts.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", "))
        }
        Control::Handler => "a handler".into(),
        Control::Element { .. } => "a region (give it under `regions`)".into(),
        Control::List { item } => format!("a list of {}", describe(item)),
        Control::Anchor => "an anchor".into(),
    }
}

/// The model value a control value came from (for the field's default or
/// initial value, which `vocabulary` shows in model terms).
pub fn from_control_value(value: &ControlValue) -> Value {
    match value {
        ControlValue::Text(s) => Value::Text(s.clone()),
        ControlValue::Bool(b) => Value::Bool(*b),
        ControlValue::Number(n) => Value::Number(*n),
        ControlValue::Choice(k) => Value::Choice(k.clone()),
        ControlValue::Optional(None) => Value::None,
        ControlValue::Optional(Some(v)) => Value::Some(Box::new(from_control_value(v))),
        ControlValue::Group(vs) => Value::Group(vs.iter().map(from_control_value).collect()),
        ControlValue::List(vs) => Value::List(vs.iter().map(from_control_value).collect()),
        ControlValue::Handler => Value::Handler(String::new()),
        ControlValue::HandlerId(id) => Value::Handler(id.clone()),
        ControlValue::Anchor => Value::None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn a_plain_value_fills_an_optional_and_a_record_fills_its_group() {
        let vocab = Vocabulary::default();
        let optional = Control::Optional { inner: Box::new(Control::Text), example: None };
        assert_eq!(
            to_control_value(&Value::Text("Email".into()), &optional, &vocab),
            Ok(ControlValue::Optional(Some(Box::new(ControlValue::Text("Email".into())))))
        );
        let action = Control::Group(vec![("label".into(), Control::Text), ("primary".into(), Control::Bool)]);
        let mut fields = BTreeMap::new();
        fields.insert("label".into(), Value::Text("Save".into()));
        fields.insert("on_press".into(), Value::Handler("save".into()));
        let record = Value::Record { ty: "idea_ui_layout::Action".into(), fields };
        assert_eq!(
            to_control_value(&record, &action, &vocab),
            Ok(ControlValue::Group(vec![ControlValue::Text("Save".into()), ControlValue::Bool(false)]))
        );
        let choice = Control::Choice(vec!["Sm".into(), "Lg".into()]);
        assert!(to_control_value(&Value::Choice("Xl".into()), &choice, &vocab).unwrap_err().contains("Sm, Lg"));
        assert!(to_control_value(&Value::Token("spacing.md".into()), &Control::Text, &vocab).unwrap_err().contains("restyle"));
    }
}
