//! Native placements (D-16): a catalogued Rust component that isn't
//! declarative, placed with `"native": true` and built through its
//! compiled preview, as format 2's walker builds kit components.
//!
//! - A value prop becomes its preview control's value. When any bound
//!   value changes, the component rebuilds with the new values (a preview
//!   takes values, not signals).
//! - An event prop runs its actions through the preview's handler
//!   resolver. A preview handler takes no arguments, so an action reading
//!   `{"arg": i}` gets nothing there, and a note says so.
//! - Slots and `children` are region fills built in the caller's scope.
//!   An empty children slot still gets a fill, or the docs preview would
//!   insert its sample.
//! - A host that doesn't link the component (no preview registered under
//!   its path) draws a labelled placeholder naming the path, and notes it.

use std::collections::HashMap;
use std::rc::Rc;

use design_model::v3::{Action, Expr, Node};
use runtime_core::previews::{Control, ControlValue, Fill, HandlerResolver, Preview};
use runtime_core::{ui, Element};

use super::build::{self, Parsed, Want};
use super::expr::{self, Ex};
use super::scope::Scope;
use super::value::V;
use super::Cx;

/// The preview of the component at `path`: the registered
/// `module::Name`, or else the one component of that name whose crate
/// matches the path's first segment (`idea_ui::Card` for
/// `idea_ui::components::card::Card`, the public path).
pub(crate) fn find(path: &str) -> Option<fn() -> Preview> {
    let (module, name) = path.rsplit_once("::")?;
    let fns: Vec<_> = runtime_core::previews::preview_fns().collect();
    if let Some(p) = fns.iter().find(|p| p.module_path == module && p.name == name) {
        return Some(p.preview);
    }
    let krate = module.split("::").next()?;
    let mut same: Vec<_> = fns.iter().filter(|p| p.name == name && p.module_path.split("::").next() == Some(krate)).collect();
    (same.len() == 1).then(|| same.remove(0).preview)
}

pub(crate) fn build(cx: &Rc<Cx>, scope: &Scope, n: &Node, path: &str) -> Element {
    let Some(preview) = find(path) else {
        super::note(&cx.notes, format!("`{}` places `{path}`, which this host doesn't link; it draws as a placeholder", n.id));
        let label = format!("⟨{path}⟩");
        return ui! { view { text { label } } };
    };
    let preview = preview();
    let def = cx.def(&scope.path).expect("the scope's definition is in the revision");
    let index = |name: &str| preview.fields.iter().position(|f| f.name == name);

    let mut values: Vec<(usize, Ex)> = Vec::new();
    let mut handlers: HashMap<String, expr::Handler> = HashMap::new();
    let mut fixed: Vec<(usize, ControlValue)> = Vec::new();
    for (name, json) in &n.props {
        let Some(i) = index(name) else { panic!("node `{}`: `{path}` has no prop `{name}`", n.id) };
        let control = &preview.fields[i].control;
        if is_handler(control) {
            let Parsed::Actions(list) = &*def.parsed(&n.id, name, json, Want::Actions) else { continue };
            if list.iter().flat_map(Action::exprs).any(reads_arg) {
                super::note(&cx.notes, format!("`{}.{name}`: a native component's handler passes no arguments here", n.id));
            }
            let id = format!("{}.{name}", n.id);
            handlers.insert(id.clone(), expr::actions(cx, list, scope, &id));
            fixed.push((i, wrap(control, ControlValue::HandlerId(id))));
            continue;
        }
        let Parsed::Expr(e) = &*def.parsed(&n.id, name, json, Want::Expr) else { continue };
        values.push((i, expr::compile(e, scope)));
    }

    let mut fills: Vec<(usize, Fill)> = Vec::new();
    for (name, nodes) in &n.slots {
        let Some(i) = index(name) else { panic!("node `{}`: `{path}` has no slot `{name}`", n.id) };
        let fill = build::fill(cx, scope, nodes);
        fills.push((i, Fill::Region(fill)));
    }
    if let Some(i) = preview.fields.iter().position(|f| f.children) {
        fills.push((i, Fill::Region(build::children_fill(cx, scope, n))));
    } else if !n.children.is_empty() {
        panic!("node `{}`: `{path}` takes no children", n.id);
    }

    let resolver: HandlerResolver = Rc::new(move |id: &str| {
        let h = handlers.get(id)?.clone();
        Some(Rc::new(move || h(&[])) as Rc<dyn Fn()>)
    });
    let constant = values.iter().all(|(_, e)| e.constant);
    let exprs: Vec<Ex> = values.iter().map(|(_, e)| e.clone()).collect();
    let render = move |current: &[V]| {
        // Unset props are at the component's default, as in a generated
        // call.
        let mut vals: Vec<ControlValue> = preview.fields.iter().map(|f| f.default.clone()).collect();
        for (i, v) in &fixed {
            vals[*i] = v.clone();
        }
        for ((i, _), v) in values.iter().zip(current) {
            vals[*i] = control_value(&preview.fields[*i].control, v);
        }
        runtime_core::previews::with_handlers(resolver.clone(), || preview.render_filled(&vals, &fills))
    };
    if constant {
        let now: Vec<V> = exprs.iter().map(Ex::get).collect();
        return render(&now);
    }
    runtime_scene::dyn_keyed(move || exprs.iter().map(Ex::get).collect::<Vec<V>>(), move |now: &Vec<V>| render(now))
}

fn is_handler(c: &Control) -> bool {
    match c {
        Control::Handler => true,
        Control::Optional { inner, .. } => is_handler(inner),
        _ => false,
    }
}

/// `v` wrapped as `control` wants it (`Optional` around the inner value).
fn wrap(control: &Control, v: ControlValue) -> ControlValue {
    match control {
        Control::Optional { .. } => ControlValue::Optional(Some(Box::new(v))),
        _ => v,
    }
}

fn reads_arg(e: &Expr) -> bool {
    let mut found = false;
    e.walk(&mut |x| found |= matches!(x, Expr::Arg { .. }));
    found
}

/// A model value as the preview control's value.
fn control_value(control: &Control, v: &V) -> ControlValue {
    match control {
        Control::Optional { inner, .. } => match v {
            V::Unset => ControlValue::Optional(None),
            v => ControlValue::Optional(Some(Box::new(control_value(inner, v)))),
        },
        Control::Bool => ControlValue::Bool(v.truthy()),
        Control::Number { .. } => ControlValue::Number(v.number()),
        // An icon control's keys are icon names.
        Control::Choice(_) => ControlValue::Choice(v.arm().unwrap_or_else(|| v.text())),
        Control::List { item } => match v {
            V::List(xs) => ControlValue::List(xs.iter().map(|x| control_value(item, x)).collect()),
            _ => ControlValue::List(Vec::new()),
        },
        _ => ControlValue::Text(v.text()),
    }
}
