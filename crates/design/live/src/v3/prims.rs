//! One builder per primitive the manifest allows (§8.2), each calling the
//! glue builder `ui!` emits for that tag, so an interpreted node and the
//! generated Rust for it build the same element.
//!
//! [`BUILDERS`] lists the tags; `builders_cover_the_manifest` pins it to
//! the manifest's allowed primitives, so a primitive the framework adds
//! fails that test until it has a builder here.
//!
//! How a prop reaches its builder:
//! - a setter that takes a reactive value (`IntoValue<T>`, text content,
//!   `style`) gets a closure over the expression when it is bound, the
//!   plain value when it is constant;
//! - a setter that takes a plain value gets the value now. When the
//!   expression is bound, the whole primitive is a region keyed by those
//!   values, so it rebuilds when one changes, as a `ui!` call inside a
//!   reactive branch would;
//! - struct, flags and payload-variant values (sheet value forms) convert
//!   through the framework's serde form, as sheet values do;
//! - events run their actions with the event's arguments.

use std::rc::Rc;

use design_manifest::{Manifest, PropKind, Shape};
use design_model::v3::Node;
use runtime_core::{Element, IconData};
use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
use runtime_shared::primitives::link::LinkTarget;
use runtime_shared::primitives::portal::{ElementAlign, ElementSide, ViewportPlacement};
use runtime_shared::{
    AccessibilityAction, AccessibilityProps, AccessibilityTraits, Color, KeyboardAvoidBehavior,
    PresenceAnim, PressActivation, SafeAreaSides,
};
use runtime_vocabulary::glue::{self, primitives as gp};
use runtime_vocabulary::style_attach::StyleProp;
use runtime_world::Value;
use serde_json::Value as Json;

use super::build::{self, Parsed, Want};
use super::expr::{self, Ex, Handler};
use super::scope::{Anchor, Scope};
use super::value::V;
use super::{Cx, Def};

/// A choice, struct or tuple prop as the framework's type, through its
/// serde form. The type is inferred from a setter that takes it concretely;
/// a live setter (`impl IntoValue<T>`) gives inference nothing, so its call
/// site names `T` in the pattern (`Some::<T>(v)`).
macro_rules! typed {
    ($p:expr, $name:expr) => {
        $p.typed_json($name).map(|j| {
            serde_json::from_value(j).unwrap_or_else(|e| panic!("node `{}`: `{}`: {e}", $p.n.id, $name))
        })
    };
}

/// A unit-choice prop as a reactive value of the framework's enum: a
/// closure over the expression when it is bound.
macro_rules! typed_value {
    ($p:expr, $name:expr) => {
        $p.ex($name).map(|e| {
            let id = $p.n.id.clone();
            let variant = $p.variant($name);
            let conv = move |v: V| {
                serde_json::from_value(Json::String(variant(v.arm().unwrap_or_default())))
                    .unwrap_or_else(|err| panic!("node `{id}`: `{}`: {err}", $name))
            };
            if e.constant {
                runtime_vocabulary::glue::Reactive::Static(conv(e.get()))
            } else {
                runtime_vocabulary::glue::Reactive::derive(move || conv(e.get()))
            }
        })
    };
}

/// Every primitive tag with a builder here.
pub const BUILDERS: &[&str] = &[
    "view",
    "keyboard_avoiding_view",
    "text",
    "button",
    "pressable",
    "image",
    "icon",
    "text_input",
    "text_area",
    "toggle",
    "slider",
    "scroll_view",
    "activity_indicator",
    "link",
    "flat_list",
    "overlay",
    "anchored_overlay",
    "presence",
];

/// Props each tag's builder takes as a reactive value: binding one to an
/// expression updates the element in place. Every other bound value
/// rebuilds the primitive.
fn reactive(tag: &str, prop: &str) -> bool {
    matches!(
        (tag, prop),
        ("view", "focusable")
            | ("text", "content")
            | ("button", "label" | "disabled")
            | ("pressable", "disabled" | "a11y_state")
            | ("image", "src")
            | ("icon", "color" | "stroke")
            | ("text_input", "value" | "secure" | "disabled" | "return_key" | "keyboard" | "content_sensitivity" | "placeholder_color")
            | ("text_area", "value" | "disabled" | "return_key" | "placeholder_color")
            | ("toggle", "value" | "disabled")
            | ("slider", "value" | "disabled")
            | ("presence", "present")
            | ("link", "url" | "external")
    )
}

/// One node's props, read for its builder.
struct P<'a> {
    cx: &'a Rc<Cx>,
    scope: &'a Scope,
    n: &'a Node,
    def: Rc<Def>,
    m: Rc<Manifest>,
    tag: &'a str,
}

impl P<'_> {
    fn kind(&self, name: &str) -> Option<&PropKind> {
        let prim = self.m.primitive(self.tag)?;
        prim.prop(name).or_else(|| self.m.common_props.iter().find(|c| c.name == name)).map(|p| &p.kind)
    }

    fn ex(&self, name: &str) -> Option<Ex> {
        let json = self.n.props.get(name)?;
        match &*self.def.parsed(&self.n.id, name, json, Want::Expr) {
            Parsed::Expr(e) => Some(expr::compile(e, self.scope)),
            _ => None,
        }
    }

    /// The value now, for a plain setter.
    fn v(&self, name: &str) -> Option<V> {
        self.ex(name).map(|e| e.get())
    }

    fn text(&self, name: &str) -> Option<String> {
        self.v(name).map(|v| v.text())
    }

    fn bool(&self, name: &str) -> Option<bool> {
        self.v(name).map(|v| v.truthy())
    }

    fn f32(&self, name: &str) -> Option<f32> {
        self.v(name).map(|v| v.number() as f32)
    }

    fn u32(&self, name: &str) -> Option<u32> {
        self.v(name).map(|v| v.number().max(0.0) as u32)
    }

    /// A reactive setter's value: constant, or a closure over the
    /// expression.
    fn value<T: 'static>(&self, name: &str, f: impl Fn(V) -> T + 'static) -> Option<Value<T>> {
        let e = self.ex(name)?;
        Some(if e.constant { Value::Const(f(e.get())) } else { Value::Dyn(Box::new(move || f(e.get()))) })
    }

    /// A choice, struct or tuple value in the framework's serde form (see
    /// [`typed!`]).
    fn typed_json(&self, name: &str) -> Option<Json> {
        let kind = self.kind(name)?;
        let json = self.n.props.get(name)?;
        let of = match &kind {
            PropKind::Choice { of } | PropKind::Struct { of } => of.clone(),
            other => panic!("node `{}`: `{name}` is a {other:?}, not a typed value", self.n.id),
        };
        // A unit-only enum is a choice expression (WP-B); the rest are
        // sheet value forms.
        Some(match unit_only(&self.m, &of) {
            true => Json::String(self.variant(name)(self.v(name)?.arm()?)),
            false => crate::sheet::literal(json, &Shape::Named { name: of }, &self.m)
                .unwrap_or_else(|e| panic!("node `{}`: `{name}`: {e}", self.n.id)),
        })
    }

    /// A choice key of `name` as its framework enum's variant: a component's
    /// choice prop typed with the enum has its keys in snake case.
    fn variant(&self, name: &str) -> impl Fn(String) -> String + 'static {
        let variants: Vec<String> = match self.kind(name) {
            Some(PropKind::Choice { of }) => match self.m.types.get(of.as_str()) {
                Some(design_manifest::TypeSchema::Enum { variants }) => variants.iter().map(|v| v.name.clone()).collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        move |key| match variants.iter().any(|v| *v == key) {
            true => key,
            false => variants.iter().find(|v| design_manifest::snake_case(v) == key).cloned().unwrap_or(key),
        }
    }

    fn names(&self, name: &str) -> Vec<String> {
        let Some(json) = self.n.props.get(name) else { return Vec::new() };
        json.get("list")
            .and_then(Json::as_array)
            .map(|items| items.iter().filter_map(|i| i.get("choice").and_then(Json::as_str).map(str::to_string)).collect())
            .unwrap_or_default()
    }

    fn safe_area(&self) -> Option<SafeAreaSides> {
        self.n.props.get("safe_area")?;
        let mut out = SafeAreaSides::NONE;
        for name in self.names("safe_area") {
            out = SafeAreaSides(
                out.0
                    | match name.as_str() {
                        "TOP" => SafeAreaSides::TOP.0,
                        "RIGHT" => SafeAreaSides::RIGHT.0,
                        "BOTTOM" => SafeAreaSides::BOTTOM.0,
                        "LEFT" => SafeAreaSides::LEFT.0,
                        other => panic!("node `{}`: `{other}` is not a safe-area side", self.n.id),
                    },
            );
        }
        Some(out)
    }

    fn traits(&self, name: &str) -> Option<AccessibilityTraits> {
        self.n.props.get(name)?;
        let mut out = AccessibilityTraits::empty();
        for flag in self.names(name) {
            out |= AccessibilityTraits::from_name(&flag).unwrap_or_else(|| panic!("node `{}`: `{flag}` is not a trait", self.n.id));
        }
        Some(out)
    }

    fn on(&self, name: &str) -> Option<Handler> {
        let json = self.n.props.get(name)?;
        let Parsed::Actions(list) = &*self.def.parsed(&self.n.id, name, json, Want::Actions) else { return None };
        Some(expr::actions(self.cx, list, self.scope, &format!("{}.{name}", self.n.id)))
    }

    fn style_of(&self, name: &str) -> Option<StyleProp> {
        let json = self.n.props.get(name)?;
        let Parsed::Style(b) = &*self.def.parsed(&self.n.id, name, json, Want::Style) else { return None };
        Some(super::style::style(self.cx, self.scope, b, &self.n.id))
    }

    fn children(&self) -> Vec<Element> {
        build::children(self.cx, self.scope, self.n)
    }

    fn icon(&self, name: &str) -> Option<IconData> {
        let v = self.v(name)?;
        let id = v.text();
        let found = icon(&id);
        if found.is_none() {
            super::note(&self.cx.notes, format!("`{}.{name}`: no icon `{id}` in this host", self.n.id));
        }
        found
    }

    fn color(&self, name: &str) -> Option<Value<Color>> {
        self.value(name, color)
    }

    /// The accessibility bag: the common `a11y_*` props, with named
    /// accessibility actions.
    fn a11y(&self) -> AccessibilityProps {
        let mut a = AccessibilityProps::default();
        a.label = self.text("a11y_label");
        a.hint = self.text("a11y_hint");
        a.role = typed!(self, "a11y_role");
        if let Some(t) = self.traits("a11y_traits") {
            a.traits = t;
        }
        a.hidden = self.bool("a11y_hidden").unwrap_or(false);
        a.live_region = typed!(self, "live_region");
        if let Some(level) = self.u32("a11y_heading_level") {
            a.heading_level = Some(level as u8);
            if a.role.is_none() {
                a.role = Some(runtime_shared::Role::Header);
            }
        }
        if let Some(obj) = self.n.props.get("a11y_actions").and_then(Json::as_object) {
            for (name, json) in obj {
                let key = format!("a11y_actions.{name}");
                let Parsed::Actions(list) = &*self.def.parsed(&self.n.id, &key, json, Want::Actions) else { continue };
                let run = expr::actions(self.cx, list, self.scope, &format!("{}.{key}", self.n.id));
                a.actions.push(AccessibilityAction { name: name.clone(), handler: Rc::new(move || run(&[])) });
            }
        }
        a
    }

    fn test_id(&self) -> &'static str {
        self.scope.test_id(&self.n.id)
    }

    fn anchor(&self) -> Option<Anchor> {
        self.scope.anchors.get(&self.n.id).copied()
    }
}

fn unit_only(m: &Manifest, of: &str) -> bool {
    matches!(m.types.get(of), Some(design_manifest::TypeSchema::Enum { variants }) if variants.iter().all(|v| v.payload == design_manifest::Payload::Unit))
}

/// What a token with no colour value draws as.
const TRANSPARENT: &str = "#00000000";

/// A colour value: a literal `#RRGGBB[AA]`, or a token's current value.
fn color(v: V) -> Color {
    match v {
        V::Color(s) => Color(s),
        V::Token(name) => match runtime_vocabulary::glue::token_value(&name) {
            Some(runtime_shared::TokenValue::Color(c)) => c,
            _ => Color(TRANSPARENT.into()),
        },
        _ => Color(TRANSPARENT.into()),
    }
}

/// An icon by catalog name (`lucide::x`): the host's icon choices, then
/// (in a previews build) the Lucide set.
pub fn icon(id: &str) -> Option<IconData> {
    use runtime_core::previews::{ControlValue, PropControl};
    let short = id.strip_prefix("lucide::").or_else(|| id.strip_prefix("icons-lucide::")).unwrap_or(id);
    let found = IconData::from_value(&ControlValue::Choice(id.to_string()))
        .or_else(|| IconData::from_value(&ControlValue::Choice(short.to_string())));
    #[cfg(feature = "previews")]
    let found = found.or_else(|| icons_lucide::ALL.iter().find(|i| i.name == short).map(|i| i.data));
    found
}

/// Apply the shared surface (style, accessibility, test id) to a glue
/// wrapper that has it.
macro_rules! common {
    ($w:expr, $p:expr) => {{
        let mut w = $w;
        if let Some(s) = $p.style_of("style") {
            w = w.with_style(s);
        }
        w.accessibility($p.a11y()).test_id($p.test_id())
    }};
}

/// Node `n`, a primitive `tag`.
pub(crate) fn primitive(cx: &Rc<Cx>, scope: &Scope, n: &Node, tag: &str) -> Element {
    let def = cx.def(&scope.path).expect("the scope's definition is in the revision");
    let p = P { cx, scope, n, def: def.clone(), m: cx.m.clone(), tag };
    // Plain setters given a bound value: rebuild the primitive when it
    // changes.
    let watched: Vec<Ex> = n
        .props
        .keys()
        .filter(|name| !reactive(tag, name))
        .filter(|name| {
            matches!(
                p.kind(name),
                Some(
                    PropKind::Text
                        | PropKind::Bool
                        | PropKind::Number { .. }
                        | PropKind::Choice { .. }
                        | PropKind::Color
                        | PropKind::Length
                        | PropKind::Icon
                        | PropKind::Image
                        | PropKind::List
                )
            )
        })
        .filter_map(|name| p.ex(name))
        .filter(|e| !e.constant)
        .collect();
    if watched.is_empty() {
        return build_one(&p);
    }
    let (cx, scope, n, tag) = (cx.clone(), scope.clone(), n.clone(), tag.to_string());
    runtime_scene::dyn_keyed(
        move || watched.iter().map(Ex::get).collect::<Vec<V>>(),
        move |_: &Vec<V>| {
            let p = P { cx: &cx, scope: &scope, n: &n, def: def.clone(), m: cx.m.clone(), tag: &tag };
            build_one(&p)
        },
    )
}

fn build_one(p: &P) -> Element {
    use runtime_vocabulary::glue::IntoElement;
    let n = p.n;
    match p.tag {
        "view" => {
            let mut w = glue::view(p.children());
            if let Some(s) = p.safe_area() {
                w = w.safe_area(s);
            }
            if let Some(f) = p.value("focusable", |v| v.truthy()) {
                w = w.focusable(f);
            }
            if let Some(b) = p.bool("preserves_focus") {
                w = w.preserves_focus(b);
            }
            if let Some(b) = p.bool("keeps_keyboard") {
                w = w.keeps_keyboard(b);
            }
            if p.bool("container") == Some(true) {
                w = w.container();
            }
            if let Some(name) = p.text("anchor") {
                w = w.anchor(name);
            }
            if let Some(m) = p.value("scroll_margin_top", |v| v.number() as f32) {
                w = w.scroll_margin_top(m);
            }
            if let Some(h) = p.on("on_hover") {
                w = w.on_hover(move |b| h(&[V::Bool(b)]));
            }
            if let Some(h) = p.on("on_focus") {
                w = w.on_focus(move |b| h(&[V::Bool(b)]));
            }
            if let Some(h) = p.on("on_focus_change") {
                w = w.on_focus_change(move |b| h(&[V::Bool(b)]));
            }
            if let Some(Anchor::View(r)) = p.anchor() {
                w = w.bind(r);
            }
            common!(w, p).into_element()
        }
        "keyboard_avoiding_view" => {
            let mut w = glue::keyboard_avoiding_view(p.children());
            if let Some::<KeyboardAvoidBehavior>(b) = typed!(p, "behavior") {
                w = w.behavior(b);
            }
            if let Some(b) = p.bool("animated") {
                w = w.animated(b);
            }
            if let Some(s) = p.safe_area() {
                w = w.safe_area(s);
            }
            if let Some(Anchor::View(r)) = p.anchor() {
                w = w.bind(r);
            }
            common!(w, p).into_element()
        }
        "text" => {
            let content = p.value("content", |v| v.text()).unwrap_or(Value::Const(String::new()));
            let mut w = glue::text(content);
            if let Some(b) = p.bool("selectable") {
                w = w.selectable(b);
            }
            common!(w, p).into_element()
        }
        "button" => {
            let label = p.value("label", |v| v.text()).unwrap_or(Value::Const(String::new()));
            let click = p.on("on_click");
            let mut w = glue::button(label, move || {
                if let Some(h) = &click {
                    h(&[])
                }
            });
            if let Some(i) = p.icon("leading_icon") {
                w = w.leading_icon(i);
            }
            if let Some(i) = p.icon("trailing_icon") {
                w = w.trailing_icon(i);
            }
            if let Some(d) = p.value("disabled", |v| v.truthy()) {
                w = w.disabled(d);
            }
            if let Some(Anchor::Button(r)) = p.anchor() {
                w = w.bind(r);
            }
            common!(w, p).into_element()
        }
        "pressable" => {
            let click = p.on("on_click");
            let mut w = glue::pressable(p.children(), move || {
                if let Some(h) = &click {
                    h(&[])
                }
            });
            if let Some(d) = p.value("disabled", |v| v.truthy()) {
                w = w.disabled(d);
            }
            if let Some(t) = p.traits("a11y_state") {
                w = w.a11y_state(Value::Const(t));
            }
            if let Some(b) = p.bool("preserves_focus") {
                w = w.preserves_focus(b);
            }
            if let Some::<PressActivation>(a) = typed!(p, "activation") {
                w = w.activation(a);
            }
            if let Some(h) = p.on("on_hover") {
                w = w.on_hover(move |b| h(&[V::Bool(b)]));
            }
            if let Some(h) = p.on("on_focus") {
                w = w.on_focus(move |b| h(&[V::Bool(b)]));
            }
            if let Some(Anchor::Pressable(r)) = p.anchor() {
                w = w.bind(r);
            }
            common!(w, p).into_element()
        }
        "image" => {
            let src = p.value("src", |v| v.text()).unwrap_or(Value::Const(String::new()));
            let mut w = gp::image::image(src);
            if let Some(alt) = p.text("alt") {
                w = w.alt(alt);
            }
            if let Some(h) = p.on("on_load") {
                w = w.on_load(move |e| h(&[V::Number(e.width as f64), V::Number(e.height as f64)]));
            }
            if let Some(h) = p.on("on_error") {
                w = w.on_error(move || h(&[]));
            }
            common!(w, p).into_element()
        }
        "icon" => {
            let Some(data) = p.icon("data") else { return runtime_core::fragment(Vec::new()) };
            let mut w = glue::icon(data);
            if let Some(c) = p.color("color") {
                w = w.color(c);
            }
            if let Some(s) = p.value("stroke", |v| v.number() as f32) {
                w = w.stroke(s);
            }
            if let Some(a) = typed!(p, "animate") {
                w = w.animate(a);
            }
            if let Some(json) = n.props.get("draw_in") {
                let (ms, easing): (u32, runtime_shared::Easing) = serde_json::from_value(
                    crate::sheet::literal(
                        json,
                        &Shape::Tuple { items: vec![Shape::Number { integer: true }, Shape::Named { name: "Easing".into() }] },
                        &p.m,
                    )
                    .unwrap_or_else(|e| panic!("node `{}`: `draw_in`: {e}", n.id)),
                )
                .unwrap_or_else(|e| panic!("node `{}`: `draw_in`: {e}", n.id));
                w = w.draw_in(ms, easing);
            }
            if let Some(s) = p.f32("size") {
                w = w.size(s);
            }
            common!(w, p).into_element()
        }
        "text_input" => {
            let value = p.value("value", |v| v.text()).unwrap_or(Value::Const(String::new()));
            let change = p.on("on_change");
            let mut w = gp::text_input::text_input(value, move |s| {
                if let Some(h) = &change {
                    h(&[V::Text(s)])
                }
            });
            if let Some(s) = p.text("placeholder") {
                w = w.placeholder(s);
            }
            if let Some(e) = p.ex("placeholder_color") {
                w = w.placeholder_color(reactive_color(e));
            }
            if let Some(s) = p.value("secure", |v| v.truthy()) {
                w = w.secure(s);
            }
            if let Some(k) = typed_value!(p, "keyboard") {
                w = w.keyboard(k);
            }
            if let Some(c) = typed_value!(p, "content_sensitivity") {
                w = w.content_sensitivity(c);
            }
            if let Some(r) = typed_value!(p, "return_key") {
                w = w.return_key(r);
            }
            if let Some(d) = p.value("disabled", |v| v.truthy()) {
                w = w.disabled(d);
            }
            if let Some(b) = p.bool("autofocus") {
                w = w.autofocus(b);
            }
            if let Some(h) = p.on("on_focus") {
                w = w.on_focus(move |b| h(&[V::Bool(b)]));
            }
            if let Some(h) = p.on("on_blur") {
                // An action can't answer (§3.2): the blur is always allowed.
                w = w.on_blur(move || {
                    h(&[]);
                    gp::text_input::BlurOutcome::Allow
                });
            }
            common!(w, p).into_element()
        }
        "text_area" => {
            let value = p.value("value", |v| v.text()).unwrap_or(Value::Const(String::new()));
            let change = p.on("on_change");
            let mut w = gp::text_area::text_area(value, move |s| {
                if let Some(h) = &change {
                    h(&[V::Text(s)])
                }
            });
            if let Some(s) = p.text("placeholder") {
                w = w.placeholder(s);
            }
            if let Some(e) = p.ex("placeholder_color") {
                w = w.placeholder_color(reactive_color(e));
            }
            if let Some(r) = p.u32("min_rows") {
                w = w.min_rows(r);
            }
            if let Some(r) = p.u32("max_rows") {
                w = w.max_rows(r);
            }
            if let Some(r) = typed_value!(p, "return_key") {
                w = w.return_key(r);
            }
            if let Some(b) = p.bool("wrap") {
                w = w.wrap(b);
            }
            if let Some(b) = p.bool("autofocus") {
                w = w.autofocus(b);
            }
            if let Some(d) = p.value("disabled", |v| v.truthy()) {
                w = w.disabled(d);
            }
            if let Some(h) = p.on("on_selection_change") {
                w = w.on_selection_change(move |r| h(&[V::Number(r.start as f64), V::Number(r.end as f64)]));
            }
            common!(w, p).into_element()
        }
        "toggle" => {
            let value = p.value("value", |v| v.truthy()).unwrap_or(Value::Const(false));
            let change = p.on("on_change");
            let mut w = gp::toggle::toggle(value, move |b| {
                if let Some(h) = &change {
                    h(&[V::Bool(b)])
                }
            });
            if let Some(d) = p.value("disabled", |v| v.truthy()) {
                w = w.disabled(d);
            }
            common!(w, p).into_element()
        }
        "slider" => {
            let value = p.value("value", |v| v.number() as f32).unwrap_or(Value::Const(0.0));
            let change = p.on("on_change");
            let mut w = gp::slider::slider(value, move |x| {
                if let Some(h) = &change {
                    h(&[V::Number(x as f64)])
                }
            });
            if p.n.props.contains_key("min") || p.n.props.contains_key("max") {
                w = w.range(p.f32("min").unwrap_or(0.0), p.f32("max").unwrap_or(1.0));
            }
            if let Some(s) = p.f32("step") {
                w = w.step(s);
            }
            if let Some(d) = p.value("disabled", |v| v.truthy()) {
                w = w.disabled(d);
            }
            common!(w, p).into_element()
        }
        "scroll_view" => {
            let mut w = gp::scroll_view::scroll_view(p.children());
            if let Some(b) = p.bool("horizontal") {
                w = w.horizontal(b);
            }
            if let Some(a) = typed!(p, "axis") {
                w = w.axis(a);
            }
            if let Some(s) = p.safe_area() {
                w = w.safe_area(s);
            }
            if let Some(b) = p.bool("bounces") {
                w = w.bounces(b);
            }
            if let Some(b) = p.bool("always_bounce") {
                w = w.always_bounce(b);
            }
            if let Some(t) = p.f32("end_reached_threshold") {
                w = w.end_reached_threshold(t);
            }
            if let Some(px) = p.value("scroll_padding_top", |v| v.number() as f32) {
                w = w.scroll_padding_top(px);
            }
            if let Some(h) = p.on("on_scroll") {
                w = w.on_scroll(move |x, y| h(&[V::Number(x as f64), V::Number(y as f64)]));
            }
            if let Some(h) = p.on("on_end_reached") {
                w = w.on_end_reached(move || h(&[]));
            }
            common!(w, p).into_element()
        }
        "activity_indicator" => {
            let mut w = gp::activity_indicator::activity_indicator();
            if let Some::<ActivityIndicatorSize>(s) = typed!(p, "size") {
                w = w.size(s);
            }
            if let Some(c) = p.v("color") {
                w = w.color(color(c));
            }
            common!(w, p).into_element()
        }
        "link" => link(p),
        "flat_list" => {
            // The format gives `flat_list` its list but no row template
            // (a `for` node draws a list today); drawn empty, and noted.
            super::note(&p.cx.notes, format!("`{}`: `flat_list` rows need a row template the format doesn't have yet; drawn empty", n.id));
            runtime_core::fragment(Vec::new())
        }
        "overlay" => {
            let mut w = gp::overlay::overlay(p.children());
            if let Some::<ViewportPlacement>(pl) = typed!(p, "placement") {
                w = w.placement(pl);
            }
            if let Some(b) = backdrop(p) {
                w = w.backdrop(b);
            }
            if let Some(s) = p.style_of("backdrop_style") {
                w = w.backdrop_style(s);
            }
            if let Some(h) = p.on("on_dismiss") {
                w = w.on_dismiss(move || h(&[]));
            }
            if let Some(b) = p.bool("trap_focus") {
                w = w.trap_focus(b);
            }
            if let Some(b) = p.bool("click_through") {
                w = w.click_through(b);
            }
            if let Some(s) = p.style_of("style") {
                w = w.with_style(s);
            }
            w.into_element()
        }
        "anchored_overlay" => {
            let target = p.text("target").unwrap_or_default();
            let anchor = match p.scope.anchors.get(&target) {
                Some(Anchor::View(r)) => runtime_shared::AnchorTarget::from(*r),
                Some(Anchor::Pressable(r)) => runtime_shared::AnchorTarget::from(*r),
                Some(Anchor::Button(r)) => runtime_shared::AnchorTarget::from(*r),
                None => panic!("node `{}`: no anchor node `{target}`", n.id),
            };
            let mut w = gp::overlay::anchored_overlay(anchor, p.children());
            if let Some::<ElementSide>(s) = typed!(p, "side") {
                w = w.side(s);
            }
            if let Some::<ElementAlign>(a) = typed!(p, "align") {
                w = w.align(a);
            }
            if let Some(o) = p.f32("offset") {
                w = w.offset(o);
            }
            if let Some(b) = backdrop(p) {
                w = w.backdrop(b);
            }
            if let Some(s) = p.style_of("backdrop_style") {
                w = w.backdrop_style(s);
            }
            if let Some(h) = p.on("on_dismiss") {
                w = w.on_dismiss(move || h(&[]));
            }
            if let Some(b) = p.bool("trap_focus") {
                w = w.trap_focus(b);
            }
            if let Some(s) = p.style_of("style") {
                w = w.with_style(s);
            }
            w.into_element()
        }
        "presence" => {
            let (cx, scope, node) = (p.cx.clone(), p.scope.clone(), n.clone());
            // The one child builds each time it enters, so a lazy slot
            // inside builds on open (§5.3).
            let mut w = gp::presence::presence(move || build::one(build::children(&cx, &scope, &node)));
            if let Some(v) = p.value("present", |v| v.truthy()) {
                w = w.present(v);
            }
            if let Some::<PresenceAnim>(a) = typed!(p, "enter") {
                w = w.enter(a);
            }
            if let Some::<PresenceAnim>(a) = typed!(p, "exit") {
                w = w.exit(a);
            }
            w.accessibility(p.a11y()).test_id(p.test_id()).into_element()
        }
        other => unreachable!("node `{}`: the check refuses primitive `{other}` before the interpreter runs", n.id),
    }
}

/// A `link`: to a URL (`url`, `external`), or to an app route by id, whose
/// href is the route's path and whose activation navigates as a
/// `navigate` action does.
fn link(p: &P) -> Element {
    use runtime_vocabulary::builders;
    let mut b = builders::link().children(p.children());
    // What a click calls: the `on_activate` prop, else the route through
    // the app's navigator. The href carries the route's path on its own,
    // so a static page links with no script.
    let mut activate: Option<Rc<dyn Fn()>> = None;
    let mut external = false;
    // `anchor` names a section of the route's screen (`view(anchor = …)`):
    // the href gains `#name` (a static page jumps there with no script),
    // and a click scrolls to it once the screen shows. Only a route link
    // has a screen to scroll, as in the framework's own link.
    let anchor = p.text("anchor");
    if let Some(route) = p.text("route") {
        let c = p.cx.compiled();
        let path = c.rev.routes.get(&route).cloned().unwrap_or_else(|| "/".into());
        b = b.url(match &anchor {
            Some(name) => runtime_vocabulary::handlers::anchor_href(&path, name),
            None => path,
        });
        if let Some(go) = runtime_world::inject::<Rc<dyn Fn(&str)>>() {
            activate = Some(match anchor.clone() {
                Some(name) => Rc::new(move || runtime_vocabulary::handlers::navigate_anchored(&name, || go(&route))),
                None => Rc::new(move || go(&route)),
            });
        }
    } else if anchor.is_some() {
        super::note(&p.cx.notes, format!("`{}`: `anchor` scrolls only a route link's screen; write the fragment into `url` instead", p.n.id));
    }
    if let Some(url) = p.value("url", |v| v.text()) {
        b = b.url(url);
    }
    if let Some(url) = p.value("external", |v| v.text()) {
        b = b.url(url).external(true);
        external = true;
    }
    if let Some::<LinkTarget>(t) = typed!(p, "target") {
        b = b.target(t);
    }
    if let Some(h) = p.on("on_activate") {
        activate = Some(Rc::new(move || h(&[])));
    }
    match activate {
        Some(f) => b = b.on_activate(move || f()),
        // An external link opens its address itself.
        None if external => {}
        // An in-app link with nothing to call: a route with no navigator
        // here (a preview, a still page). The link builder refuses that
        // outright; the click is noted instead, as a `navigate` action's.
        None => {
            let notes = p.cx.notes.clone();
            let at = p.n.id.clone();
            b = b.on_activate(move || super::note(&notes, format!("`{at}`: this link needs a navigator, which this preview has none of")));
        }
    }
    if let Some(s) = p.style_of("style") {
        b = b.style(s);
    }
    b.a11y(p.a11y()).test_id(p.test_id()).build()
}

fn backdrop(p: &P) -> Option<gp::overlay::BackdropMode> {
    use gp::overlay::BackdropMode;
    Some(match p.v("backdrop")?.arm()?.as_str() {
        "Dismiss" => BackdropMode::Dismiss,
        "Opaque" => BackdropMode::Opaque,
        "None" => BackdropMode::None,
        other => panic!("node `{}`: `{other}` is not a backdrop mode", p.n.id),
    })
}

fn reactive_color(e: Ex) -> runtime_vocabulary::glue::Reactive<Option<Color>> {
    if e.constant {
        runtime_vocabulary::glue::Reactive::Static(Some(color(e.get())))
    } else {
        runtime_vocabulary::glue::Reactive::derive(move || Some(color(e.get())))
    }
}
