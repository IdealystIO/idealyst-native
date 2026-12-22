//! Format-3 edit operations: the only way a definition changes.
//!
//! The node ops mirror format 2's (insert, remove, move, wrap, set,
//! unset, rename, set_field); the definition's parts change by whole
//! value (a prop declaration, a sheet, a node's restyle of one slot).
//! Pass 1 has no state, so there are no state or derived ops. [`apply`]
//! is all-or-nothing: on the first op that fails the definition is
//! untouched and the error names that op.

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use super::def::{Definition, Node, PropDecl, Restyle, Sheet};

/// Where a node goes: a list of `parent` (or the body when `parent` is
/// absent), at `index` (the end when absent).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// The parent node; the definition's body when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Which of the parent's lists: `children` (default), `then`, `else`,
    /// `body`, `arm:<key>` or `slot:<name>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
}

/// One edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// Put `node` at `at`.
    Insert {
        #[serde(flatten)]
        at: Place,
        node: Node,
    },
    /// Remove a node and its subtree.
    Remove { id: String },
    /// Move a node to `at`.
    Move {
        id: String,
        #[serde(flatten)]
        at: Place,
    },
    /// Wrap sibling nodes `ids` in `node` (which takes them as children),
    /// in the first one's place.
    Wrap { ids: Vec<String>, node: Node },
    /// Set a node's prop to a value (a literal, expression, action or
    /// style binding).
    Set { id: String, prop: String, value: Json },
    /// Remove a node's prop.
    Unset { id: String, prop: String },
    /// Rename a node id.
    Rename { id: String, to: String },
    /// Set a file-level field: `name`, `doc` or `uses`.
    SetField { field: String, value: Json },
    /// Add a prop declaration, or replace the one with its name.
    SetPropDecl { decl: PropDecl },
    RemovePropDecl { name: String },
    /// Add a sheet, or replace the one with this name (keeping its place).
    SetSheet { name: String, sheet: Sheet },
    RemoveSheet { name: String },
    /// Set (or with `null`, clear) a component node's restyle of one of
    /// the placed component's sheet slots.
    SetRestyle { id: String, slot: String, restyle: Option<Restyle> },
}

/// Apply `ops` in order to a copy of `def`; the first failure returns its
/// index and why, and leaves nothing applied.
pub fn apply(def: &Definition, ops: &[Op]) -> Result<Definition, (usize, String)> {
    let mut out = def.clone();
    for (i, op) in ops.iter().enumerate() {
        apply_one(&mut out, op).map_err(|e| (i, e))?;
    }
    out.normalize();
    Ok(out)
}

fn apply_one(def: &mut Definition, op: &Op) -> Result<(), String> {
    match op {
        Op::Insert { at, node } => {
            for n in walk(node) {
                if def.find(&n.id).is_some() {
                    return Err(format!("id `{}` is already used", n.id));
                }
            }
            place(def, at, node.clone())
        }
        Op::Remove { id } => take(def, id).map(drop),
        Op::Move { id, at } => {
            if at.parent.as_deref() == Some(id.as_str()) || at.parent.as_ref().is_some_and(|p| inside(def, id, p)) {
                return Err(format!("can't move `{id}` into itself"));
            }
            let node = take(def, id)?;
            place(def, at, node)
        }
        Op::Wrap { ids, node } => {
            let first = ids.first().ok_or("wrap needs at least one id")?;
            if def.find(&node.id).is_some() {
                return Err(format!("id `{}` is already used", node.id));
            }
            let (parent, list, index) = locate(def, first)?;
            for id in &ids[1..] {
                let (p, l, _) = locate(def, id)?;
                if p != parent || l != list {
                    return Err(format!("`{id}` is not a sibling of `{first}`"));
                }
            }
            let mut wrapper = node.clone();
            for id in ids {
                wrapper.children.push(take(def, id)?);
            }
            place(def, &Place { parent, list: Some(list), index: Some(index) }, wrapper)
        }
        Op::Set { id, prop, value } => {
            node_mut(def, id)?.props.insert(prop.clone(), value.clone());
            Ok(())
        }
        Op::Unset { id, prop } => {
            node_mut(def, id)?.props.remove(prop).map(drop).ok_or_else(|| format!("`{id}` has no prop `{prop}`"))
        }
        Op::Rename { id, to } => {
            if def.find(to).is_some() {
                return Err(format!("id `{to}` is already used"));
            }
            node_mut(def, id)?.id = to.clone();
            Ok(())
        }
        Op::SetField { field, value } => {
            match field.as_str() {
                "name" => def.name = value.as_str().ok_or("`name` is text")?.to_string(),
                "doc" => def.doc = value.as_str().ok_or("`doc` is text")?.to_string(),
                "uses" => def.uses = serde_json::from_value(value.clone()).map_err(|e| format!("`uses`: {e}"))?,
                other => return Err(format!("`{other}` is not a field set_field changes (name, doc, uses)")),
            }
            Ok(())
        }
        Op::SetPropDecl { decl } => {
            match def.props.iter_mut().find(|p| p.name == decl.name) {
                Some(p) => *p = decl.clone(),
                None => def.props.push(decl.clone()),
            }
            Ok(())
        }
        Op::RemovePropDecl { name } => {
            let before = def.props.len();
            def.props.retain(|p| &p.name != name);
            if def.props.len() == before {
                return Err(format!("no prop `{name}`"));
            }
            Ok(())
        }
        Op::SetSheet { name, sheet } => {
            def.sheets.insert(name.clone(), sheet.clone());
            Ok(())
        }
        Op::RemoveSheet { name } => def.sheets.remove(name).map(drop).ok_or_else(|| format!("no sheet `{name}`")),
        Op::SetRestyle { id, slot, restyle } => {
            let n = node_mut(def, id)?;
            match restyle {
                Some(r) => {
                    n.restyle.insert(slot.clone(), r.clone());
                }
                None => {
                    n.restyle.remove(slot);
                }
            }
            Ok(())
        }
    }
}

fn walk(n: &Node) -> Vec<&Node> {
    let mut out = Vec::new();
    n.walk_into(&mut out);
    out
}

fn node_mut<'a>(def: &'a mut Definition, id: &str) -> Result<&'a mut Node, String> {
    def.find_mut(id).ok_or_else(|| format!("no node `{id}`"))
}

/// Whether `id`'s subtree holds `target`.
fn inside(def: &Definition, id: &str, target: &str) -> bool {
    def.find(id).is_some_and(|n| walk(n).iter().any(|c| c.id == target))
}

fn list_mut<'a>(node: &'a mut Node, list: &str) -> Result<&'a mut Vec<Node>, String> {
    Ok(match list {
        "children" => &mut node.children,
        "then" => &mut node.then,
        "else" => &mut node.otherwise,
        "body" => &mut node.body,
        other => {
            if let Some(key) = other.strip_prefix("arm:") {
                node.arms.entry(key.to_string()).or_default()
            } else if let Some(name) = other.strip_prefix("slot:") {
                node.slots.entry(name.to_string()).or_default()
            } else {
                return Err(format!("`{other}` is not a node list (children, then, else, body, arm:<key>, slot:<name>)"));
            }
        }
    })
}

fn place(def: &mut Definition, at: &Place, node: Node) -> Result<(), String> {
    let list = match &at.parent {
        None => &mut def.body,
        Some(p) => list_mut(node_mut(def, p)?, at.list.as_deref().unwrap_or("children"))?,
    };
    let index = at.index.unwrap_or(list.len());
    if index > list.len() {
        return Err(format!("index {index} is past the end ({})", list.len()));
    }
    list.insert(index, node);
    Ok(())
}

/// The parent (none for the body), list name and index of node `id`.
fn locate(def: &Definition, id: &str) -> Result<(Option<String>, String, usize), String> {
    if let Some(i) = def.body.iter().position(|n| n.id == id) {
        return Ok((None, "children".into(), i));
    }
    for n in def.nodes() {
        let lists: Vec<(String, &Vec<Node>)> = [("children".to_string(), &n.children), ("then".into(), &n.then), ("else".into(), &n.otherwise), ("body".into(), &n.body)]
            .into_iter()
            .chain(n.arms.iter().map(|(k, v)| (format!("arm:{k}"), v)))
            .chain(n.slots.iter().map(|(k, v)| (format!("slot:{k}"), v)))
            .collect();
        for (name, list) in lists {
            if let Some(i) = list.iter().position(|c| c.id == id) {
                return Ok((Some(n.id.clone()), name, i));
            }
        }
    }
    Err(format!("no node `{id}`"))
}

fn take(def: &mut Definition, id: &str) -> Result<Node, String> {
    let (parent, list, index) = locate(def, id)?;
    let list = match &parent {
        None => &mut def.body,
        Some(p) => list_mut(node_mut(def, p)?, &list)?,
    };
    Ok(list.remove(index))
}
