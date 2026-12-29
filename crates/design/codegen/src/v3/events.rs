//! What a definition's events are called and carry, in Rust.
//!
//! The format compares payload types by shape, and Rust compares them by
//! name. So a payload takes the type its values already have: a tab's
//! record is the list's `TabsTabsItem`, the new value of a `size` prop is
//! that prop's `ChipSize`, and a payload a placed component passes up keeps
//! that component's type. Only a payload no value gives a type to gets one
//! of its own, `<Name><Event>Arg<i>`.

use std::collections::BTreeMap;

use design_manifest::PropKind;
use design_model::v3::{Action, Definition, Expr, Node, NodeKind, PropType};

use super::component::choice_type;
use super::names;

pub(super) type Defs<'a> = BTreeMap<String, &'a Definition>;

/// A Rust type, and the definition whose module declares it when it is a
/// generated struct or enum.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RustType {
    pub(super) owner: Option<String>,
    pub(super) name: String,
}

impl RustType {
    pub(super) fn plain(name: &str) -> Self {
        RustType { owner: None, name: name.into() }
    }

    fn of(def: &Definition, name: String) -> Self {
        RustType { owner: Some(def.name.clone()), name }
    }

    /// The enum of this record's choice field `field`.
    fn field(&self, field: &str) -> Self {
        RustType { owner: self.owner.clone(), name: format!("{}{}", self.name, names::pascal_case(field)) }
    }
}

/// The loop items in scope, each with the list prop it comes from.
pub(super) type Loops = Vec<(String, String)>;

/// What a handler is given.
#[derive(Clone, Debug, Default)]
pub(super) struct Incoming {
    /// How many values, or `None` for a native component's event, which
    /// the design files don't describe.
    pub(super) arity: Option<usize>,
    /// Their types, where known.
    pub(super) args: Vec<Option<(PropType, RustType)>>,
}

impl Incoming {
    /// A primitive's event.
    pub(super) fn primitive(args: &[PropKind]) -> Self {
        let ty = |k: &PropKind| {
            Some(match k {
                PropKind::Text => (PropType::Text, RustType::plain("String")),
                PropKind::Bool => (PropType::Bool, RustType::plain("bool")),
                PropKind::Number { integer: false } => (PropType::Number, RustType::plain("f32")),
                _ => return None,
            })
        };
        Incoming { arity: Some(args.len()), args: args.iter().map(ty).collect() }
    }

    /// A native component's event, of these values.
    pub(super) fn native(args: &[Option<PropType>]) -> Self {
        let ty = |t: &Option<PropType>| t.as_ref().and_then(|t| Some((t.clone(), scalar(t)?)));
        Incoming { arity: Some(args.len()), args: args.iter().map(ty).collect() }
    }

    /// The event `event` of the placed definition `def`.
    pub(super) fn of(defs: &Defs, def: &Definition, event: &str) -> Self {
        Self::seen(defs, def, event, &mut Vec::new())
    }

    fn seen(defs: &Defs, def: &Definition, event: &str, seen: &mut Seen) -> Self {
        let Some(PropType::Event(tys)) = def.prop(event).map(|p| &p.ty) else { return Incoming::default() };
        let args = tys.iter().enumerate().map(|(i, t)| Some((t.clone(), payload_seen(defs, def, event, i, seen)?))).collect();
        Incoming { arity: Some(tys.len()), args }
    }
}

/// The events being typed, so definitions that place each other end.
type Seen = Vec<(String, String, usize)>;

/// The Rust name of the generated type for argument `i` of `event`, when no
/// value gives it one.
pub(super) fn own_type(def: &Definition, event: &str, i: usize) -> String {
    format!("{}{}Arg{i}", def.name, names::pascal_case(event))
}

/// The Rust type of argument `i` of `def`'s event `event`. `None` for a
/// type with no Rust form.
pub(super) fn payload(defs: &Defs, def: &Definition, event: &str, i: usize) -> Option<RustType> {
    payload_seen(defs, def, event, i, &mut Vec::new())
}

fn payload_seen(defs: &Defs, def: &Definition, event: &str, i: usize, seen: &mut Seen) -> Option<RustType> {
    let decl = def.prop(event)?;
    let PropType::Event(tys) = &decl.ty else { return None };
    let ty = tys.get(i)?;
    let own = match ty {
        PropType::Text => RustType::plain("String"),
        PropType::Bool => RustType::plain("bool"),
        PropType::Number => RustType::plain("f32"),
        PropType::Choice(_) | PropType::Record(_) => RustType::of(def, own_type(def, event, i)),
        _ => return None,
    };
    let key = (def.name.clone(), event.to_string(), i);
    if !matches!(ty, PropType::Number | PropType::Choice(_) | PropType::Record(_)) || seen.contains(&key) {
        return Some(own);
    }
    seen.push(key);
    // The prop it reports a new value for, then the first value given to it.
    let mut found = match &decl.updates {
        Some(u) if tys.len() == 1 => typed(defs, def, &Expr::Prop(u.clone()), &Loops::new(), &Incoming::default()),
        _ => None,
    }
    .filter(|(t, _)| t == ty);
    visit(&def.body, &mut Loops::new(), &mut |n, loops| {
        for (name, v) in &n.props {
            let Ok(list) = Action::parse_list(v) else { continue };
            for action in &list {
                let Action::Emit { event: to, args } = action else { continue };
                if to != event || found.is_some() {
                    continue;
                }
                let incoming = match n.kind() {
                    Some(NodeKind::Component(c)) => match defs.get(c.strip_prefix("app::").unwrap_or(c)) {
                        Some(d) => Incoming::seen(defs, d, name, seen),
                        None => continue,
                    },
                    _ => Incoming::default(),
                };
                let whole = Expr::Arg { index: i, field: None };
                let value = if args.is_empty() { Some(&whole) } else { args.get(i) };
                found = value.and_then(|e| typed(defs, def, e, loops, &incoming)).filter(|(t, _)| t == ty);
            }
        }
    });
    seen.pop();
    Some(found.map_or(own, |(_, t)| t))
}

/// The type of a value that has one of its own: a prop, a loop item, a
/// payload. A literal takes whatever type it's given to.
pub(super) fn typed(defs: &Defs, def: &Definition, e: &Expr, loops: &Loops, incoming: &Incoming) -> Option<(PropType, RustType)> {
    let field = |ty: &PropType, of: &RustType, field: &str| -> Option<(PropType, RustType)> {
        let PropType::Record(fields) = ty else { return None };
        let ty = fields.get(field)?;
        Some((ty.clone(), scalar(ty).unwrap_or_else(|| of.field(field))))
    };
    match e {
        Expr::Prop(p) if !loops.iter().any(|(n, _)| n == p) => {
            let decl = def.prop(p)?;
            let ty = match &decl.ty {
                PropType::Number if decl.integer => RustType::plain("i32"),
                PropType::Choice(_) => RustType::of(def, choice_type(def, p)),
                other => scalar(other)?,
            };
            Some((decl.ty.clone(), ty))
        }
        Expr::Item { name, field: f } => {
            let (_, prop) = loops.iter().rev().find(|(n, _)| n == name)?;
            let PropType::List(item) = &def.prop(prop)?.ty else { return None };
            let of = scalar(item).unwrap_or_else(|| RustType::of(def, format!("{}{}Item", def.name, names::pascal_case(prop))));
            match f {
                Some(f) => field(item, &of, f),
                None => Some(((**item).clone(), of)),
            }
        }
        Expr::Arg { index, field: f } => {
            let (ty, of) = incoming.args.get(*index)?.as_ref()?;
            match f {
                Some(f) => field(ty, of, f),
                None => Some((ty.clone(), of.clone())),
            }
        }
        Expr::Select(_, a, b) => typed(defs, def, a, loops, incoming).or_else(|| typed(defs, def, b, loops, incoming)),
        Expr::Not(_) | Expr::And(_) | Expr::Or(_) | Expr::Eq(..) | Expr::Ne(..) | Expr::IsSet(_) | Expr::IsEmpty(_) => {
            Some((PropType::Bool, RustType::plain("bool")))
        }
        _ => None,
    }
}

fn scalar(ty: &PropType) -> Option<RustType> {
    Some(RustType::plain(match ty {
        PropType::Text => "String",
        PropType::Bool => "bool",
        PropType::Number => "f32",
        _ => return None,
    }))
}

/// Names a handler reads as something else, so no event goes by one.
const TAKEN: &[&str] = &["payload", "navigate", "open_url", "action"];

/// The parameter name of `def`'s event `name`: `change` for `on_change`,
/// the way an author writes it, or `on_change` as it is when the short name
/// is taken or no identifier (§5.13).
pub(super) fn param_name(def: &Definition, name: &str) -> String {
    let Some(short) = name.strip_prefix("on_") else { return name.to_string() };
    let mut free = names::is_ident(short) && !short.starts_with("on_") && !TAKEN.contains(&short) && def.prop(short).is_none();
    visit(&def.body, &mut Loops::new(), &mut |n, _| {
        free &= n.item.as_deref() != Some(short);
        for (_, v) in &n.props {
            for a in Action::parse_list(v).into_iter().flatten() {
                free &= !matches!(&a, Action::Call { path, .. } if path == short);
            }
        }
    });
    if free { short } else { name }.to_string()
}

/// Visit every node of `list` with the loop items it can read.
fn visit(list: &[Node], loops: &mut Loops, f: &mut dyn FnMut(&Node, &Loops)) {
    for n in list {
        f(n, loops);
        let nodes = n.slots.iter().chain(n.arms.iter()).map(|(_, nodes)| nodes);
        for nodes in nodes.chain([&n.children, &n.then, &n.otherwise]) {
            visit(nodes, loops, f);
        }
        let bound = match (&n.each, &n.item) {
            (Some(Expr::Prop(list)), Some(item)) => {
                loops.push((item.clone(), list.clone()));
                true
            }
            _ => false,
        };
        visit(&n.body, loops, f);
        if bound {
            loops.pop();
        }
    }
}
