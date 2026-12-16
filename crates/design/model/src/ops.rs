//! Edit operations: the only way a model changes. An agent changing one
//! label sends one `set`; a builder sends the same ops, so undo and more
//! than one editor are an op log away.
//!
//! [`apply`] applies a list all-or-nothing: on the first op that fails, the
//! model is untouched and the error names that op.

use serde::{Deserialize, Serialize};

use crate::model::{Derived, HandlerDecl, Model, Node, StateDecl};
use crate::value::Value;

/// One edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// Put `node` under `parent`: as region `region`, or among its
    /// children at `index` (the end when absent). `else` puts it in an
    /// `if`'s else-branch.
    Insert {
        parent: String,
        #[serde(default)]
        region: Option<String>,
        #[serde(default)]
        index: Option<usize>,
        #[serde(default, rename = "else")]
        otherwise: bool,
        node: Node,
    },
    /// Remove a node and its subtree.
    Remove { id: String },
    /// Move a node, as [`Op::Insert`] places one.
    Move {
        id: String,
        parent: String,
        #[serde(default)]
        region: Option<String>,
        #[serde(default)]
        index: Option<usize>,
        #[serde(default, rename = "else")]
        otherwise: bool,
    },
    /// Wrap sibling nodes `ids` in `node` (which takes them as children),
    /// in the first one's place.
    Wrap { ids: Vec<String>, node: Node },
    /// Set a prop.
    Set { id: String, prop: String, value: Value },
    /// Remove a prop, back to the component's default.
    Unset { id: String, prop: String },
    /// Set one property of a one-instance restyle to a token.
    Restyle { id: String, slot: String, property: String, value: Option<Value> },
    AddState { state: StateDecl },
    RemoveState { id: String },
    AddDerived { derived: Derived },
    RemoveDerived { id: String },
    AddHandler { handler: HandlerDecl },
    RemoveHandler { id: String },
    /// Rename a node id.
    Rename { id: String, to: String },
    /// Set a file-level field: `name`, `doc`, `strict_theme`, `palette`.
    SetFile { field: String, value: serde_json::Value },
}

/// `prefix` + the ids + `)`, or nothing when there are none: the ids an
/// agent could have meant, so a miss says what is there.
fn known<'a>(prefix: &str, ids: impl Iterator<Item = &'a str>) -> String {
    let ids: Vec<String> = ids.map(|i| format!("`{i}`")).collect();
    if ids.is_empty() {
        String::new()
    } else {
        format!("{prefix}{})", ids.join(", "))
    }
}

/// A whole, valid example of the op named `op` (its `"op"` tag), for the
/// error an agent gets when one it sent doesn't parse. Serde names only
/// the first missing field, so without the example an agent learns an
/// op's shape one failed call per field.
pub fn op_example(op: &str) -> Option<&'static str> {
    Some(match op {
        "insert" => r#"{"op": "insert", "parent": "body", "node": {"id": "s1", "c": "idea_ui_layout::Section", "props": {"title": {"text": "Profile"}}}} (optional: "region", "index", "else": true)"#,
        "remove" => r#"{"op": "remove", "id": "s1"}"#,
        "move" => r#"{"op": "move", "id": "s1", "parent": "body", "index": 0} (optional: "region", "else": true)"#,
        "wrap" => r#"{"op": "wrap", "ids": ["a", "b"], "node": {"id": "row", "c": "idea_ui::Stack"}}"#,
        "set" => r#"{"op": "set", "id": "s1", "prop": "title", "value": {"text": "Profile"}}"#,
        "unset" => r#"{"op": "unset", "id": "s1", "prop": "title"}"#,
        "restyle" => r#"{"op": "restyle", "id": "s1", "slot": "root", "property": "gap", "value": {"token": "spacing.md"}}"#,
        "add_state" => r#"{"op": "add_state", "state": {"id": "team", "type": "String", "init": {"text": "Design"}}}"#,
        "remove_state" => r#"{"op": "remove_state", "id": "team"}"#,
        "add_derived" => r#"{"op": "add_derived", "derived": {"id": "visible", "type": "Vec<String>", "slot": "visible_members"}}"#,
        "remove_derived" => r#"{"op": "remove_derived", "id": "visible"}"#,
        "add_handler" => r#"{"op": "add_handler", "handler": {"id": "clear", "do": [{"set": "search", "to": {"text": ""}}]}} (or "slot": fn in place of "do")"#,
        "remove_handler" => r#"{"op": "remove_handler", "id": "clear"}"#,
        "rename" => r#"{"op": "rename", "id": "s1", "to": "profile"}"#,
        "set_file" => r#"{"op": "set_file", "field": "doc", "value": "The team directory."} (fields: name, doc, strict_theme, palette, kit, theme, project_components)"#,
        _ => return None,
    })
}

/// The error for an op that didn't parse: serde's reason, then a whole
/// example of the op it names.
pub fn op_parse_error(raw: &serde_json::Value, e: &serde_json::Error) -> String {
    match raw.get("op").and_then(|o| o.as_str()).and_then(|name| op_example(name).map(|ex| (name, ex))) {
        Some((name, ex)) => format!("{e}. A `{name}` op looks like: {ex}"),
        None => e.to_string(),
    }
}

/// Apply `ops` in order, all or none. The error is `(index of the failing
/// op, why)`.
pub fn apply(model: &Model, ops: &[Op]) -> Result<Model, (usize, String)> {
    let mut next = model.clone();
    for (i, op) in ops.iter().enumerate() {
        apply_one(&mut next, op).map_err(|e| (i, e))?;
    }
    Ok(next)
}

fn node_mut<'a>(model: &'a mut Model, id: &str) -> Result<&'a mut Node, String> {
    model.tree.find_mut(id).ok_or_else(|| format!("no node `{id}`"))
}

fn place(model: &mut Model, parent: &str, region: Option<&str>, index: Option<usize>, otherwise: bool, node: Node) -> Result<(), String> {
    let used: Vec<String> = model.tree.walk().iter().map(|n| n.id.clone()).collect();
    for n in node.walk() {
        if used.contains(&n.id) {
            return Err(format!("id `{}` is already used", n.id));
        }
    }
    let p = node_mut(model, parent)?;
    match region {
        Some(r) => {
            if p.regions.contains_key(r) {
                return Err(format!("`{parent}` already has region `{r}`: remove or move it first"));
            }
            p.regions.insert(r.to_string(), node);
        }
        None => {
            let list = if otherwise { &mut p.otherwise } else { &mut p.children };
            let at = index.unwrap_or(list.len());
            if at > list.len() {
                return Err(format!("index {at} is past the end ({} children)", list.len()));
            }
            list.insert(at, node);
        }
    }
    Ok(())
}

fn apply_one(model: &mut Model, op: &Op) -> Result<(), String> {
    match op {
        Op::Insert { parent, region, index, otherwise, node } => {
            place(model, parent, region.as_deref(), *index, *otherwise, node.clone())
        }
        Op::Remove { id } => {
            if model.tree.id == *id {
                return Err("the root can't be removed; use set_file or replace its children".into());
            }
            model.tree.take(id).map(drop).ok_or_else(|| format!("no node `{id}`"))
        }
        Op::Move { id, parent, region, index, otherwise } => {
            if model.tree.id == *id {
                return Err("the root can't be moved".into());
            }
            if model.tree.find(id).is_some_and(|n| n.find(parent).is_some()) {
                return Err(format!("`{parent}` is inside `{id}`"));
            }
            let node = model.tree.take(id).ok_or_else(|| format!("no node `{id}`"))?;
            place(model, parent, region.as_deref(), *index, *otherwise, node)
        }
        Op::Wrap { ids, node } => {
            let first = ids.first().ok_or("wrap needs at least one id")?;
            let parent_id = model.tree.parent_of(first).map(|p| p.id.clone()).ok_or_else(|| format!("`{first}` has no parent"))?;
            let parent = model.tree.find(&parent_id).expect("found above");
            let position = parent.children.iter().position(|c| &c.id == first).ok_or_else(|| {
                format!("`{first}` is a region; wrap a region's content by setting a new region node")
            })?;
            for id in ids {
                if !parent.children.iter().any(|c| &c.id == id) {
                    return Err(format!("`{id}` is not a sibling of `{first}`"));
                }
            }
            let mut wrapper = node.clone();
            for id in ids {
                wrapper.children.push(model.tree.take(id).expect("a sibling"));
            }
            place(model, &parent_id, None, Some(position), false, wrapper)
        }
        Op::Set { id, prop, value } => {
            node_mut(model, id)?.props.insert(prop.clone(), value.clone());
            Ok(())
        }
        Op::Unset { id, prop } => {
            node_mut(model, id)?.props.remove(prop).map(drop).ok_or_else(|| format!("`{id}` has no prop `{prop}` set"))
        }
        Op::Restyle { id, slot, property, value } => {
            let node = node_mut(model, id)?;
            match value {
                Some(v) => {
                    node.restyle.entry(slot.clone()).or_default().insert(property.clone(), v.clone());
                }
                None => {
                    if let Some(s) = node.restyle.get_mut(slot) {
                        s.remove(property);
                        if s.is_empty() {
                            node.restyle.remove(slot);
                        }
                    }
                }
            }
            Ok(())
        }
        Op::AddState { state } => {
            if model.value_type(&state.id).is_some() {
                return Err(format!("`{}` already exists", state.id));
            }
            model.state.push(state.clone());
            Ok(())
        }
        Op::RemoveState { id } => {
            let before = model.state.len();
            model.state.retain(|s| &s.id != id);
            if model.state.len() == before {
                if model.derived.iter().any(|d| &d.id == id) {
                    return Err(format!("`{id}` is a derived value, not a state: remove it with `remove_derived`"));
                }
                return Err(format!("no state `{id}`{}", known(" (states: ", model.state.iter().map(|s| s.id.as_str()))));
            }
            Ok(())
        }
        Op::RemoveDerived { id } => {
            let before = model.derived.len();
            model.derived.retain(|d| &d.id != id);
            if model.derived.len() == before {
                if model.state.iter().any(|s| &s.id == id) {
                    return Err(format!("`{id}` is a state, not a derived value: remove it with `remove_state`"));
                }
                return Err(format!("no derived value `{id}`{}", known(" (derived: ", model.derived.iter().map(|d| d.id.as_str()))));
            }
            Ok(())
        }
        Op::AddDerived { derived } => {
            if model.value_type(&derived.id).is_some() {
                return Err(format!("`{}` already exists", derived.id));
            }
            model.derived.push(derived.clone());
            Ok(())
        }
        Op::AddHandler { handler } => {
            if model.handler(&handler.id).is_some() {
                return Err(format!("handler `{}` already exists", handler.id));
            }
            model.handlers.push(handler.clone());
            Ok(())
        }
        Op::RemoveHandler { id } => {
            let before = model.handlers.len();
            model.handlers.retain(|h| &h.id != id);
            if model.handlers.len() == before {
                return Err(format!("no handler `{id}`"));
            }
            Ok(())
        }
        Op::Rename { id, to } => {
            if model.tree.find(to).is_some() {
                return Err(format!("id `{to}` is already used"));
            }
            node_mut(model, id)?.id = to.clone();
            Ok(())
        }
        Op::SetFile { field, value } => {
            let mut raw = serde_json::to_value(&*model).expect("a model serializes");
            if !matches!(field.as_str(), "name" | "doc" | "strict_theme" | "palette" | "resources" | "output" | "kit" | "theme" | "project_components") {
                return Err(format!("`{field}` can't be set this way (name, doc, strict_theme, palette, kit, theme, project_components, resources, output)"));
            }
            if field == "kit" {
                raw["format"] = serde_json::json!(crate::FORMAT);
            }
            raw[field.as_str()] = value.clone();
            *model = serde_json::from_value(raw).map_err(|e| format!("`{field}`: {e}"))?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scaffold::{scaffold, Layout};
    use crate::model::ModelKind;

    /// Every example parses as the op it names, so the error never
    /// teaches a wrong shape; the `(optional: …)` tail is prose.
    #[test]
    fn every_op_example_parses_as_its_op() {
        let names = [
            "insert", "remove", "move", "wrap", "set", "unset", "restyle", "add_state", "remove_state", "add_derived",
            "remove_derived", "add_handler", "remove_handler", "rename", "set_file",
        ];
        for name in names {
            let ex = op_example(name).unwrap_or_else(|| panic!("no example for `{name}`"));
            let json = ex.split(" (").next().unwrap();
            let op: Op = serde_json::from_str(json).unwrap_or_else(|e| panic!("`{name}`: {e}\n{json}"));
            let back = serde_json::to_value(&op).unwrap();
            assert_eq!(back["op"], name);
        }
    }

    /// In the #2785 challenge runs an agent learned `add_state`'s shape one
    /// field per failed call: serde names only the first missing field.
    #[test]
    fn regression_a_missing_field_error_shows_the_whole_op() {
        let raw = serde_json::json!({"op": "add_state", "state": {"id": "team"}});
        let e = serde_json::from_value::<Op>(raw.clone()).unwrap_err();
        let msg = op_parse_error(&raw, &e);
        assert!(msg.contains("missing field `type`"), "{msg}");
        assert!(msg.contains(r#""init": {"text": "Design"}"#), "{msg}");
    }

    #[test]
    fn removing_a_derived_value_as_a_state_says_which_it_is() {
        let model = scaffold(ModelKind::Screen, "S", Layout::Content).unwrap();
        let derived = Derived { id: "visible".into(), ty: "bool".into(), slot: "is_visible".into() };
        let m = apply(&model, &[Op::AddDerived { derived }]).unwrap();
        let (_, e) = apply(&m, &[Op::RemoveState { id: "visible".into() }]).unwrap_err();
        assert!(e.contains("remove_derived"), "{e}");
        let m = apply(&m, &[Op::RemoveDerived { id: "visible".into() }]).unwrap();
        assert!(m.derived.is_empty());
    }

    #[test]
    fn ops_apply_all_or_none() {
        let model = scaffold(ModelKind::Screen, "SettingsScreen", Layout::Content).unwrap();
        let section = Node::component("s1", "idea_ui_layout::Section").with_prop("title", Value::Text("Profile".into()));
        let ok = apply(
            &model,
            &[
                Op::Insert { parent: "body".into(), region: None, index: None, otherwise: false, node: section },
                Op::Set { id: "s1".into(), prop: "title".into(), value: Value::Text("You".into()) },
            ],
        )
        .unwrap();
        assert_eq!(ok.tree.find("s1").unwrap().props["title"], Value::Text("You".into()));

        let err = apply(&ok, &[Op::Remove { id: "s1".into() }, Op::Remove { id: "s1".into() }]).unwrap_err();
        assert_eq!(err.0, 1, "the second remove fails");
        assert!(ok.tree.find("s1").is_some(), "and the first is not applied");
    }

    #[test]
    fn wrap_and_move_keep_ids_unique_and_the_tree_acyclic() {
        let model = scaffold(ModelKind::Screen, "S", Layout::Content).unwrap();
        let a = Node::component("a", "idea_ui::Button");
        let b = Node::component("b", "idea_ui::Button");
        let m = apply(
            &model,
            &[
                Op::Insert { parent: "body".into(), region: None, index: None, otherwise: false, node: a },
                Op::Insert { parent: "body".into(), region: None, index: None, otherwise: false, node: b },
                Op::Wrap { ids: vec!["a".into(), "b".into()], node: Node::component("row", "idea_ui::Stack") },
            ],
        )
        .unwrap();
        let row = m.tree.find("row").unwrap();
        assert_eq!(row.children.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(apply(&m, &[Op::Move { id: "row".into(), parent: "a".into(), region: None, index: None, otherwise: false }]).is_err());
        let dup = Node::component("a", "idea_ui::Button");
        assert!(apply(&m, &[Op::Insert { parent: "body".into(), region: None, index: None, otherwise: false, node: dup }]).is_err());
    }
}
