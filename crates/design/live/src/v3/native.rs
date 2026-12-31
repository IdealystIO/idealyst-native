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
//!   its path) draws the native node box ([`NativeBox`]) in its place and
//!   notes it; so does a path the host forces to the box ([`Host::boxed`](super::Host::boxed)).
//!   The components it does link are [`native_nodes`].
//! - A preview controls some of the component's props. One it has no control
//!   for stays at its default, with a note.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::RwLock;

use design_model::v3::{Action, Expr, Node, NodeKind};
use runtime_core::previews::{Control, ControlValue, Fill, HandlerResolver, Preview};
use runtime_core::{ui, Element};
use runtime_shared::{
    AccessibilityProps, AlignItems, BorderStyle, Color, FlexDirection, FontFamily, JustifyContent, Length, Role, StyleRules, StyleSheet, TextAlign,
    Tokenized,
};

use super::build::{self, Parsed, Want};
use super::expr::{self, Ex};
use super::scope::{PropIn, Scope};
use super::value::V;
use super::Cx;

/// App name → crate, for the crates a host's project names otherwise than
/// they name themselves, `app` (the project) among them. A crate listed
/// here is reached by the app's name for it alone (D-63).
static RENAMES: RwLock<BTreeMap<String, String>> = RwLock::new(BTreeMap::new());

/// Tell the interpreter which crate each of the app's namespaces is
/// (`(name in the app, crate)`): a renamed dependency, and `app` for the
/// project's own crate. A host calls it once before it draws.
pub fn rename_crates(renames: &[(&str, &str)]) {
    let mut held = RENAMES.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    held.extend(renames.iter().map(|(app, krate)| (app.to_string(), krate.to_string())));
}

/// A native placement drawn as the box instead of its component.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeBox {
    /// The component's path, as the placement spells it.
    pub path: String,
    pub why: BoxReason,
}

/// Why a native node is boxed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoxReason {
    /// The host's catalog ([`native_nodes`]) has no component at the path.
    NotInCatalog,
    /// The host forced the box ([`Host::boxed`](super::Host::boxed)): the
    /// component stopped with this error.
    Failed(String),
}

impl NativeBox {
    /// The line under the path, unless the host replaces it
    /// ([`Host::native_box`](super::Host::native_box)).
    fn sentence(&self) -> String {
        match &self.why {
            BoxReason::NotInCatalog => "This node is native and not in the native node catalog.".to_string(),
            BoxReason::Failed(message) => format!("This node is native and stopped with an error: {message}"),
        }
    }
}

/// The native node catalog: every component this binary can build from data,
/// by the path a placement uses (D-63), sorted. Two components of one name in
/// one crate are listed by their module paths.
pub fn native_nodes() -> Vec<String> {
    let registered: Vec<(&str, &str)> = runtime_core::previews::preview_fns().map(|p| (p.module_path, p.name)).collect();
    spell(&registered, &RENAMES.read().unwrap_or_else(std::sync::PoisonError::into_inner))
}

/// Each `registered` `(module_path, name)` as a placement spells it: the
/// inverse of [`choose`].
fn spell(registered: &[(&str, &str)], renames: &BTreeMap<String, String>) -> Vec<String> {
    let registered: BTreeSet<(&str, &str)> = registered.iter().copied().collect();
    let krate = |module: &'_ str| module.split("::").next().unwrap_or_default().to_string();
    let mut count: BTreeMap<(String, &str), usize> = BTreeMap::new();
    for (module, name) in &registered {
        *count.entry((krate(module), name)).or_default() += 1;
    }
    let mut out: Vec<String> = registered
        .iter()
        .map(|(module, name)| {
            let own = krate(module);
            let namespace = renames.iter().find(|(_, k)| **k == own).map_or(own.as_str(), |(app, _)| app.as_str());
            match count[&(own.clone(), *name)] {
                1 => format!("{namespace}::{name}"),
                _ => format!("{namespace}{}::{name}", &module[own.len()..]),
            }
        })
        .collect();
    out.sort();
    out
}

/// The preview of the component at `path`: the one registered at exactly
/// `module::Name`, or else, for a `crate::Name` (a crate's public path), the
/// crate's one component of that name. The error names every component the
/// path could mean.
pub(crate) fn find(path: &str) -> Result<Option<fn() -> Preview>, Vec<String>> {
    let fns: Vec<_> = runtime_core::previews::preview_fns().collect();
    let registered: Vec<(&str, &str)> = fns.iter().map(|p| (p.module_path, p.name)).collect();
    let renames = RENAMES.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    Ok(choose(&registered, &renames, path)?.map(|i| fns[i].preview))
}

/// Which of the `registered` `(module_path, name)` components `path` names.
fn choose(registered: &[(&str, &str)], renames: &BTreeMap<String, String>, path: &str) -> Result<Option<usize>, Vec<String>> {
    let Some((namespace, rest)) = path.split_once("::") else { return Ok(None) };
    let krate = match renames.get(namespace) {
        Some(krate) => krate.as_str(),
        // A crate with another name in the app, the project's own included,
        // is not reached by its crate name.
        None if renames.values().any(|krate| krate == namespace) => return Ok(None),
        None => namespace,
    };
    let full = format!("{krate}::{rest}");
    let exact = |(module, name): &(&str, &str)| full.strip_prefix(*module).and_then(|p| p.strip_prefix("::")) == Some(*name);
    if let Some(i) = registered.iter().position(exact) {
        return Ok(Some(i));
    }
    if rest.contains("::") {
        return Ok(None);
    }
    let same: Vec<usize> = (0..registered.len())
        .filter(|&i| registered[i].1 == rest && registered[i].0.split("::").next() == Some(krate))
        .collect();
    match same[..] {
        [] => Ok(None),
        [i] => Ok(Some(i)),
        _ => Err(same
            .iter()
            .map(|&i| {
                let module = registered[i].0;
                format!("{namespace}{}::{rest}", &module[krate.len()..])
            })
            .collect()),
    }
}

/// The `app::` spelling of a path that starts with the project's own crate
/// name, which names nothing (D-63).
fn own_spelling(renames: &BTreeMap<String, String>, path: &str) -> Option<String> {
    let (namespace, rest) = path.split_once("::")?;
    (namespace != "app" && renames.get("app").is_some_and(|krate| krate == namespace)).then(|| format!("app::{rest}"))
}

// idealyst-lint-disable-next-line prefer-component -- the interpreter builds a node from model data; it is not a component
pub(crate) fn build(cx: &Rc<Cx>, scope: &Scope, n: &Node, path: &str) -> Element {
    if let Some(message) = cx.boxed.get(path) {
        super::note(&cx.notes, format!("`{}` places `{path}`, which stopped with an error; it draws as the native node box", n.id));
        return native_box(cx, scope, n, NativeBox { path: path.to_string(), why: BoxReason::Failed(message.clone()) });
    }
    let Some(preview) = find(path).ok().flatten() else {
        let own = own_spelling(&RENAMES.read().unwrap_or_else(std::sync::PoisonError::into_inner), path);
        let why = match own {
            Some(own) => format!("this project's own: use `{own}`"),
            None => "which this host doesn't link".to_string(),
        };
        super::note(&cx.notes, format!("`{}` places `{path}`, {why}; it draws as the native node box", n.id));
        return native_box(cx, scope, n, NativeBox { path: path.to_string(), why: BoxReason::NotInCatalog });
    };
    let preview = preview();
    let def = cx.def(&scope.path).expect("the scope's definition is in the revision");
    let index = |name: &str| preview.fields.iter().position(|f| f.name == name);

    let mut values: Vec<(usize, Ex)> = Vec::new();
    let mut handlers: HashMap<String, expr::Handler> = HashMap::new();
    let mut fixed: Vec<(usize, ControlValue)> = Vec::new();
    let uncontrolled = |name: &str| super::note(&cx.notes, format!("`{}.{name}`: `{path}` can't be given `{name}` here", n.id));
    for (name, json) in &n.props {
        let Some(i) = index(name) else {
            uncontrolled(name);
            continue;
        };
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
        let Some(i) = index(name) else {
            uncontrolled(name);
            continue;
        };
        // A slot passed on that its own caller left out is still left out.
        if matches!(preview.fields[i].control, Control::Optional { .. }) && nodes.iter().all(|n| unfilled(scope, n)) {
            continue;
        }
        let fill = build::fill(cx, scope, nodes);
        fills.push((i, Fill::Region(fill)));
    }
    if let Some(i) = preview.fields.iter().position(|f| f.children) {
        fills.push((i, Fill::Region(build::children_fill(cx, scope, n))));
    } else if !n.children.is_empty() {
        uncontrolled("children");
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
            let control = &preview.fields[*i].control;
            // A caller's prop that is unset leaves this one out.
            if *v != V::Unset || matches!(control, Control::Optional { .. }) {
                vals[*i] = control_value(control, v);
            }
        }
        runtime_core::previews::with_handlers(resolver.clone(), || preview.render_filled(&vals, &fills))
    };
    if constant {
        let now: Vec<V> = exprs.iter().map(Ex::get).collect();
        return render(&now);
    }
    runtime_scene::dyn_keyed(move || exprs.iter().map(Ex::get).collect::<Vec<V>>(), move |now: &Vec<V>| render(now))
}

/// The box's greys: fixed, so they read on a light page and a dark one
/// whatever tokens the design has.
const BOX_GREY: &str = "#7C7C7C";
/// The box's height when the node gives none.
const BOX_MIN_HEIGHT: f32 = 70.0;

/// The one drawing of a native node the host can't build, on every surface
/// (UI-13): a dashed box with the path over the sentence, at the node's own
/// `width` and `height` props when it has them.
// idealyst-lint-disable-next-line prefer-component -- the interpreter builds a node from model data; it is not a component
fn native_box(cx: &Rc<Cx>, scope: &Scope, n: &Node, boxed: NativeBox) -> Element {
    let sentence = match &cx.native_box {
        Some(replace) => replace(&boxed),
        None => boxed.sentence(),
    };
    let path = boxed.path;
    let def = cx.def(&scope.path).expect("the scope's definition is in the revision");
    let size = |name: &str| -> Option<Ex> {
        let Parsed::Expr(e) = &*def.parsed(&n.id, name, n.props.get(name)?, Want::Expr) else { return None };
        Some(expr::compile(e, scope))
    };
    let (width, height) = (size("width"), size("height"));
    let draw = move |width: Option<&V>, height: Option<&V>| {
        let (path, sentence) = (path.clone(), sentence.clone());
        let mut name = AccessibilityProps::default();
        name.role = Some(Role::Group);
        name.label = Some(format!("{path}\n{sentence}"));
        let style = box_style(width.and_then(box_length), height.and_then(box_length));
        let mono = text_style(Some(FontFamily::System("ui-monospace, \"SF Mono\", Menlo, monospace".into())));
        let plain = text_style(None);
        ui! {
            view(style = style, accessibility = name) {
                text(style = mono) { path }
                text(style = plain) { sentence }
            }
        }
    };
    let constant = [&width, &height].into_iter().flatten().all(|e| e.constant);
    let read = move || (width.as_ref().map(Ex::get), height.as_ref().map(Ex::get));
    if constant {
        let (w, h) = read();
        return draw(w.as_ref(), h.as_ref());
    }
    runtime_scene::dyn_keyed(read, move |(w, h): &(Option<V>, Option<V>)| draw(w.as_ref(), h.as_ref()))
}

/// A size prop's value as a length: a number of pixels or a length token.
/// Anything else leaves the box's own size.
fn box_length(v: &V) -> Option<Tokenized<Length>> {
    match v {
        V::Number(n) => Some(Tokenized::Literal(Length::Px(*n as f32))),
        V::Token(name) => match runtime_vocabulary::glue::token_value(name) {
            Some(runtime_shared::TokenValue::Length(l)) => Some(Tokenized::Literal(l)),
            _ => None,
        },
        _ => None,
    }
}

fn box_style(width: Option<Tokenized<Length>>, height: Option<Tokenized<Length>>) -> Rc<StyleSheet> {
    let grey = || Some(Tokenized::Literal(Color(BOX_GREY.into())));
    let line = || Some(Tokenized::Literal(1.0));
    let radius = || Some(Tokenized::Literal(Length::Px(6.0)));
    let pad = || Some(Tokenized::Literal(Length::Px(8.0)));
    Rc::new(StyleSheet::r#static(StyleRules {
        min_height: height.is_none().then(|| Tokenized::Literal(Length::Px(BOX_MIN_HEIGHT))),
        width,
        height,
        flex_direction: Some(FlexDirection::Column),
        justify_content: Some(JustifyContent::Center),
        align_items: Some(AlignItems::Center),
        padding_top: pad(),
        padding_right: pad(),
        padding_bottom: pad(),
        padding_left: pad(),
        border_style: Some(BorderStyle::Dashed),
        border_top_width: line(),
        border_right_width: line(),
        border_bottom_width: line(),
        border_left_width: line(),
        border_top_color: grey(),
        border_right_color: grey(),
        border_bottom_color: grey(),
        border_left_color: grey(),
        border_top_left_radius: radius(),
        border_top_right_radius: radius(),
        border_bottom_left_radius: radius(),
        border_bottom_right_radius: radius(),
        ..Default::default()
    }))
}

fn text_style(font_family: Option<FontFamily>) -> Rc<StyleSheet> {
    Rc::new(StyleSheet::r#static(StyleRules {
        color: Some(Tokenized::Literal(Color(BOX_GREY.into()))),
        font_size: Some(Tokenized::Literal(Length::Px(12.0))),
        text_align: Some(TextAlign::Center),
        font_family,
        ..Default::default()
    }))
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

/// Whether `n` places a slot of `scope`'s definition that its caller left
/// out.
fn unfilled(scope: &Scope, n: &Node) -> bool {
    matches!(n.kind(), Some(NodeKind::Slot(name)) if !matches!(scope.props.get(name), Some(PropIn::Slot(Some(_)))))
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

#[cfg(test)]
mod tests {
    use super::*;

    const REGISTERED: &[(&str, &str)] = &[
        ("idea_ui::components::card", "Card"),
        ("kit::a", "Card"),
        ("kit::b", "Card"),
        ("my_app::cards", "Card"),
    ];

    fn renames(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn a_path_through_a_renamed_dependency_resolves_under_its_new_name_only() {
        let renames = renames(&[("ui", "idea_ui"), ("app", "my_app")]);
        assert_eq!(choose(REGISTERED, &renames, "ui::Card"), Ok(Some(0)));
        assert_eq!(choose(REGISTERED, &renames, "idea_ui::Card"), Ok(None));
        assert_eq!(choose(REGISTERED, &renames, "app::Card"), Ok(Some(3)));
        assert_eq!(choose(REGISTERED, &renames, "Card"), Ok(None));
    }

    /// D-63: the project's components answer to `app::` alone, not also to
    /// the crate's own name.
    #[test]
    fn regression_the_projects_crate_name_is_not_a_second_namespace() {
        let renames = renames(&[("app", "my_app")]);
        assert_eq!(choose(REGISTERED, &renames, "app::Card"), Ok(Some(3)));
        assert_eq!(choose(REGISTERED, &renames, "my_app::Card"), Ok(None));
        assert_eq!(choose(REGISTERED, &renames, "my_app::cards::Card"), Ok(None));
        assert_eq!(choose(REGISTERED, &renames, "kit::b::Card"), Ok(Some(2)), "another crate keeps its name");
        assert_eq!(own_spelling(&renames, "my_app::cards::Card").as_deref(), Some("app::cards::Card"));
        assert_eq!(own_spelling(&renames, "kit::Card"), None);
    }

    #[test]
    fn the_catalog_spells_each_component_as_a_placement_does() {
        let renames = renames(&[("ui", "idea_ui"), ("app", "my_app")]);
        let spelled = spell(REGISTERED, &renames);
        assert_eq!(spelled, ["app::Card", "kit::a::Card", "kit::b::Card", "ui::Card"]);
        for (i, path) in [(3, "app::Card"), (1, "kit::a::Card"), (2, "kit::b::Card"), (0, "ui::Card")] {
            assert_eq!(choose(REGISTERED, &renames, path), Ok(Some(i)), "{path} names it back");
        }
    }

    /// Two components of one name in one crate used to draw a placeholder
    /// that named neither.
    #[test]
    fn regression_a_path_that_could_mean_two_components_names_both() {
        let none = BTreeMap::new();
        assert_eq!(choose(REGISTERED, &none, "kit::Card"), Err(vec!["kit::a::Card".to_string(), "kit::b::Card".to_string()]));
        assert_eq!(choose(REGISTERED, &none, "kit::b::Card"), Ok(Some(2)));
        assert_eq!(choose(REGISTERED, &none, "kit::c::Card"), Ok(None), "a wrong module path names nothing");
    }
}
