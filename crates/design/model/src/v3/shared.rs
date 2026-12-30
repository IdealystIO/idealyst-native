//! One Rust type for a choice or a record list that one definition passes
//! to another (docs/specs/3868-design-primitives.md §9.2, G-12).
//!
//! The format compares a passed value with the prop it goes to by shape;
//! Rust compares by name. Each definition would otherwise generate its own
//! `enum` or `struct`, and `Reactive<ParentSize>` doesn't convert into
//! `Reactive<ChildSize>`. So every type that a pass connects is one type,
//! declared by one definition's module and imported by the others.
//! [`shared_types`] works that out from the whole project, for codegen
//! (which types to declare and which to import) and for the check.
//!
//! Which definition declares a type:
//! - the one whose prop takes a sheet axis, when one does (`BadgeTone` is
//!   made by `Badge`'s `component_styles!` and by nothing else);
//! - else the one furthest down the chain of passes, so a placed
//!   component's module doesn't depend on who places it.
//!
//! Two cases have no single type, and the check refuses the pass
//! ([`Conflict`]):
//! - **two sheet axes**: both ends pick a sheet arm with the value, so each
//!   has the axis type its own `component_styles!` makes, and there is no
//!   conversion between them;
//! - **different keys**: the check otherwise lets a choice go to a prop
//!   that has all its keys and more, but one `enum` has one list of keys,
//!   in one order (reading the generated Rust back gives a definition its
//!   keys from the `enum`, so another order would come back changed).
//!
//! In both, the definition can say what it means instead: a `match` node on
//! the value, with the component placed in each arm and given a literal
//! choice.

use std::collections::{BTreeMap, BTreeSet};

use design_manifest::pascal_case;

use super::def::{Definition, Node, NodeKind, PropType, StyleBinding};
use super::expr::Expr;

/// What a definition can say instead of a pass the check refuses.
pub const MATCH_WORKAROUND: &str =
    "instead, put a `match` node on the value and give the component a literal choice in each arm";

/// Whether `e` can be given to a prop of type `to` of a component written in
/// Rust. Such a component's choices and records are its own types, which no
/// type generated for a design is: a literal is written in them, and a value
/// read from the design's own prop or list can't be.
pub fn fits_rust_type(e: &Expr, to: &PropType) -> bool {
    fn named(ty: &PropType) -> bool {
        match ty {
            PropType::Choice(_) | PropType::Record(_) => true,
            PropType::List(item) => named(item),
            _ => false,
        }
    }
    match e {
        Expr::Lit(_) => true,
        Expr::Select(_, a, b) => fits_rust_type(a, to) && fits_rust_type(b, to),
        _ => !named(to),
    }
}

/// What the check and codegen say of a pass [`fits_rust_type`] refuses.
pub fn rust_type_refusal(path: &str, prop: &str) -> String {
    format!("`{path}`'s `{prop}` has a type of its own in Rust, which this value isn't; {MATCH_WORKAROUND}")
}

/// Every axis across `def`'s sheets, merged: name, default, arm keys in
/// first-seen order.
pub fn axes(def: &Definition) -> Vec<(String, String, Vec<String>)> {
    let mut out: Vec<(String, String, Vec<String>)> = Vec::new();
    for (_, sheet) in def.sheets.iter() {
        for (axis, a) in sheet.axes.iter() {
            let i = match out.iter().position(|(n, _, _)| n == axis) {
                Some(i) => i,
                None => {
                    out.push((axis.to_string(), a.default.clone(), Vec::new()));
                    out.len() - 1
                }
            };
            for (arm, _) in a.arms.iter() {
                if !out[i].2.iter().any(|k| k == arm) {
                    out[i].2.push(arm.to_string());
                }
            }
        }
    }
    out
}

/// The sheet axis the choice prop `prop` of `def` drives and whose keys it
/// has, if any: the prop's Rust type is then that axis type.
pub fn bound_axis(def: &Definition, prop: &str) -> Option<String> {
    let Some(PropType::Choice(keys)) = def.prop(prop).map(|p| &p.ty) else { return None };
    let mut bound = BTreeSet::new();
    for n in def.nodes() {
        if let Some(b) = n.props.get("style").and_then(|s| serde_json::from_value::<StyleBinding>(s.clone()).ok()) {
            for (axis, e) in &b.axes {
                if *e == Expr::Prop(prop.to_string()) {
                    bound.insert(axis.clone());
                }
            }
        }
    }
    // As sets: a sheet's arms may come back in another order (JSON objects
    // read through `serde_json::Value` are sorted), and the axis is
    // declared in the prop's key order.
    let mut want: Vec<&String> = keys.iter().collect();
    want.sort();
    axes(def).into_iter().find_map(|(axis, _, arms)| {
        let mut have: Vec<&String> = arms.iter().collect();
        have.sort();
        (bound.contains(&axis) && have == want).then_some(axis)
    })
}

/// A generated type by where it is used: a prop (`[prop]`: its choice, or
/// its list's item), or a field of a list's record (`[prop, field]`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Slot {
    def: String,
    path: Vec<String>,
}

impl Slot {
    fn shown(&self) -> String {
        format!("`{}.{}`", self.def, self.path.join("."))
    }
}

/// What the type at a slot is made of.
#[derive(Clone, Debug, PartialEq)]
enum Shape {
    Keys(Vec<String>),
    Fields(BTreeSet<String>),
}

/// A pass of one generated type into another.
struct Pass {
    from: Slot,
    to: Slot,
    node: String,
    prop: String,
}

/// A pass no single Rust type can serve.
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    /// The definition that passes the value.
    pub def: String,
    /// The node that places the component, and the prop it is given.
    pub node: String,
    pub prop: String,
    pub message: String,
}

/// The types that passes connect, project-wide.
#[derive(Clone, Debug, Default)]
pub struct SharedTypes {
    /// The Rust name a definition would give a type → the definition whose
    /// module declares it and the name it has there.
    names: BTreeMap<String, (String, String)>,
    pub conflicts: Vec<Conflict>,
}

impl SharedTypes {
    /// The declaring definition and name of the type `def` calls `name` on
    /// its own, when a pass connects it to another.
    pub fn get(&self, name: &str) -> Option<(&str, &str)> {
        self.names.get(name).map(|(d, n)| (d.as_str(), n.as_str()))
    }

    /// The conflicts on passes `def` makes.
    pub fn conflicts_of<'a>(&'a self, def: &'a str) -> impl Iterator<Item = &'a Conflict> {
        self.conflicts.iter().filter(move |c| c.def == def)
    }
}

struct Walk<'a> {
    defs: BTreeMap<&'a str, &'a Definition>,
    shapes: BTreeMap<Slot, Shape>,
    passes: Vec<Pass>,
}

impl<'a> Walk<'a> {
    /// `items`: the loop items in scope, each with the list prop it is of.
    fn nodes(&mut self, def: &'a Definition, list: &'a [Node], items: &mut Vec<(&'a str, &'a str)>) {
        for n in list {
            if let Some(NodeKind::Component(path)) = n.kind() {
                if let Some(target) = self.defs.get(path.strip_prefix("app::").unwrap_or(path)).copied() {
                    for (prop, value) in &n.props {
                        let Some(decl) = target.prop(prop) else { continue };
                        let Ok(e) = Expr::parse(value) else { continue };
                        let to = Slot { def: target.name.clone(), path: vec![prop.clone()] };
                        self.value(def, &e, items, &to, &decl.ty, &n.id, prop);
                    }
                }
            }
            let nodes = n.slots.values().chain(n.arms.iter().map(|(_, v)| v));
            for nodes in nodes.chain([&n.children, &n.then, &n.otherwise]) {
                self.nodes(def, nodes, items);
            }
            let bound = match (&n.each, &n.item) {
                (Some(Expr::Prop(list)), Some(item)) => {
                    items.push((item, list));
                    true
                }
                _ => false,
            };
            self.nodes(def, &n.body, items);
            if bound {
                items.pop();
            }
        }
    }

    /// Connect what `e`, read in `def`, has to the slot `to` of type `ty`.
    #[allow(clippy::too_many_arguments)]
    fn value(&mut self, def: &'a Definition, e: &Expr, items: &[(&str, &str)], to: &Slot, ty: &PropType, node: &str, prop: &str) {
        let (path, from) = match e {
            Expr::Select(_, a, b) => {
                self.value(def, a, items, to, ty, node, prop);
                self.value(def, b, items, to, ty, node, prop);
                return;
            }
            Expr::Prop(p) if !items.iter().any(|(n, _)| n == p) => {
                let Some(decl) = def.prop(p) else { return };
                (vec![p.clone()], &decl.ty)
            }
            Expr::Item { name, field } => {
                let Some((_, list)) = items.iter().rev().find(|(n, _)| n == name) else { return };
                let Some(PropType::List(item)) = def.prop(list).map(|d| &d.ty) else { return };
                match (field, &**item) {
                    (None, item) => (vec![list.to_string()], item),
                    (Some(f), PropType::Record(fields)) => {
                        let Some(t) = fields.get(f) else { return };
                        (vec![list.to_string(), f.clone()], t)
                    }
                    _ => return,
                }
            }
            _ => return,
        };
        let from_slot = Slot { def: def.name.clone(), path };
        self.pass(from_slot, from, to.clone(), ty, node, prop);
    }

    /// A value of type `a` at `from` goes to `to`, of type `b`.
    fn pass(&mut self, from: Slot, a: &PropType, to: Slot, b: &PropType, node: &str, prop: &str) {
        let shapes = match (a, b) {
            (PropType::Choice(x), PropType::Choice(y)) => (Shape::Keys(x.clone()), Shape::Keys(y.clone())),
            (PropType::List(x), PropType::List(y)) => match (&**x, &**y) {
                (PropType::Record(x), PropType::Record(y)) => {
                    for (field, a) in x.iter() {
                        let Some(b) = y.get(field) else { continue };
                        let sub = |s: &Slot| Slot { def: s.def.clone(), path: vec![s.path[0].clone(), field.to_string()] };
                        self.pass(sub(&from), a, sub(&to), b, node, prop);
                    }
                    (Shape::Fields(x.keys().map(str::to_string).collect()), Shape::Fields(y.keys().map(str::to_string).collect()))
                }
                (x, y) => return self.pass(from, x, to, y, node, prop),
            },
            _ => return,
        };
        self.shapes.insert(from.clone(), shapes.0);
        self.shapes.insert(to.clone(), shapes.1);
        self.passes.push(Pass { from, to, node: node.to_string(), prop: prop.to_string() });
    }
}

/// The name `def`'s module would give the type at `slot` on its own, and
/// whether that name is a sheet axis type.
fn own_name(def: &Definition, slot: &Slot) -> (String, bool) {
    let prop = &slot.path[0];
    let base = format!("{}{}", def.name, pascal_case(prop));
    let list = matches!(def.prop(prop).map(|p| &p.ty), Some(PropType::List(_)));
    match slot.path.get(1) {
        Some(field) => (format!("{base}Item{}", pascal_case(field)), false),
        None if list => (format!("{base}Item"), false),
        None => match bound_axis(def, prop) {
            Some(axis) => (format!("{}{}", def.name, pascal_case(&axis)), true),
            None => (base, false),
        },
    }
}

/// The types that the passes among `defs` connect.
pub fn shared_types<'a>(defs: impl IntoIterator<Item = &'a Definition>) -> SharedTypes {
    let defs: BTreeMap<&str, &Definition> = defs.into_iter().map(|d| (d.name.as_str(), d)).collect();
    let mut walk = Walk { defs: defs.clone(), shapes: BTreeMap::new(), passes: Vec::new() };
    for def in defs.values() {
        walk.nodes(def, &def.body, &mut Vec::new());
    }
    let Walk { shapes, passes, .. } = walk;

    // Group the connected slots.
    let mut group: BTreeMap<&Slot, usize> = shapes.keys().enumerate().map(|(i, s)| (s, i)).collect();
    for p in &passes {
        let (a, b) = (group[&p.from], group[&p.to]);
        if a != b {
            group.values_mut().filter(|g| **g == a).for_each(|g| *g = b);
        }
    }
    let mut members: BTreeMap<usize, Vec<&Slot>> = BTreeMap::new();
    for (slot, g) in &group {
        members.entry(*g).or_default().push(slot);
    }

    let mut out = SharedTypes::default();
    for (g, slots) in &members {
        let named: Vec<(&Slot, String, bool)> = slots
            .iter()
            .map(|s| {
                let (name, axis) = own_name(defs[s.def.as_str()], s);
                (*s, name, axis)
            })
            .collect();
        let axis: BTreeMap<&str, &Slot> = named.iter().filter(|(_, _, a)| *a).map(|(s, n, _)| (n.as_str(), *s)).collect();
        let inside = || passes.iter().filter(|p| group[&p.from] == *g);
        let conflict = |p: &Pass, message: String| Conflict {
            def: p.from.def.clone(),
            node: p.node.clone(),
            prop: p.prop.clone(),
            message,
        };
        if axis.len() > 1 {
            let each: Vec<String> = axis.iter().map(|(ty, s)| format!("{} takes `{ty}`", s.shown())).collect();
            for p in inside() {
                out.conflicts.push(conflict(
                    p,
                    format!(
                        "passing {} to {} needs one Rust type, and each sheet makes its own: {}; {MATCH_WORKAROUND}",
                        p.from.shown(),
                        p.to.shown(),
                        each.join(", ")
                    ),
                ));
            }
        }
        for p in inside() {
            let (a, b) = (&shapes[&p.from], &shapes[&p.to]);
            if let (Shape::Keys(a), Shape::Keys(b)) = (a, b) {
                if a != b {
                    out.conflicts.push(conflict(
                        p,
                        format!(
                            "passing {} to {} needs one Rust type, and their keys differ ({} and {}): give both the same keys in the same order, or {MATCH_WORKAROUND}",
                            p.from.shown(),
                            p.to.shown(),
                            a.join(", "),
                            b.join(", ")
                        ),
                    ));
                }
            }
        }
        let passing: BTreeSet<&Slot> = inside().map(|p| &p.from).collect();
        let declares = named
            .iter()
            .find(|(_, _, axis)| *axis)
            .or_else(|| named.iter().find(|(s, _, _)| !passing.contains(s)))
            .or_else(|| named.first());
        let Some((owner, name, _)) = declares else { continue };
        for (_, own, _) in &named {
            out.names.insert(own.clone(), (owner.def.clone(), name.clone()));
        }
    }
    out
}
