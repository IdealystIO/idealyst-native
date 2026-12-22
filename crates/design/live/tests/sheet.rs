//! Format-3 sheets at run time (`design_live::sheet`, spec 3868 WP-C):
//! model values convert to `StyleRules` for every property the framework
//! has, layers land where `stylesheet!` puts them, the premint identity
//! follows content, and a server render writes the sheet's CSS, `@media`
//! blocks included, into the page head.
//!
//! The Badge snapshot (`goldens/badge_sheet.css`) is the spec's §5.10
//! example rendered in every arm and state. Rerun with
//! `UPDATE_GOLDENS=1` to rewrite it after an intended change, and review
//! the diff.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::OnceLock;

use backend_ssr::SsrBackend;
use design_live::sheet::{self, Fallbacks};
use design_manifest::{Manifest, Payload, Shape, TypeSchema};
use design_model::v3::{self, Definition, Library, Restyle, Sheet, Theme, TokenSet};
use runtime_scene::{realize, Registry};
use runtime_shared::{Color, Length, StyleApplication, StyleSheet, Tokenized, VariantSet};
use runtime_vocabulary::builders::view;
use runtime_vocabulary::caps::LifecycleOps;
use runtime_vocabulary::register_builtins;
use runtime_world::World;
use serde_json::{json, Value as Json};

fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(design_manifest::generate)
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).expect("fixture")
}

fn brand() -> v3::ResolvedTheme {
    let mut lib = Library::new();
    lib.add(Theme::load(&fixture("brand.theme.json")).unwrap(), TokenSet::load(&fixture("tokens.json")).unwrap());
    let (theme, diags) = v3::resolve("brand", &lib, manifest());
    assert!(!design_model::has_errors(&diags), "{diags:?}");
    theme.expect("brand resolves")
}

fn light() -> Fallbacks {
    brand().mode("light").expect("a light mode").values.clone()
}

fn sheet_of(json: Json) -> Sheet {
    let mut s: Sheet = serde_json::from_value(json).expect("a sheet");
    s.normalize();
    s
}

fn build(s: &Sheet) -> Rc<StyleSheet> {
    sheet::build(s, None, manifest(), &Fallbacks::new(), "sheet").expect("builds")
}

fn variants(pairs: &[(&str, &str)]) -> VariantSet {
    let mut vs = VariantSet::default();
    for (a, v) in pairs {
        vs.0.insert(a.to_string(), v.to_string());
    }
    vs
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

/// Mount one sheet-styled view on the SSR backend: `(class, head_css)`.
fn render(app: StyleApplication) -> (String, String) {
    let backend = Rc::new(RefCell::new(SsrBackend::new()));
    let mut registry: Registry<SsrBackend> = Registry::new();
    register_builtins(&mut registry);
    let registry = Rc::new(registry);
    let world = World::new();
    let realized = world.enter(|| realize(&backend, &registry, view().style(app).build()));
    let root = realized.collect_nodes().pop().expect("one root");
    LifecycleOps::finish(&mut *backend.borrow_mut(), root);
    world.flush();
    let html = backend.borrow().into_html();
    let class = html
        .split("class=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("the view wears a minted class")
        .to_string();
    let head = backend.borrow().head_css();
    (class, head)
}

/// The body of the rule that follows `selector` in `head`.
fn rule_body<'a>(head: &'a str, selector: &str) -> &'a str {
    let at = head.find(selector).unwrap_or_else(|| panic!("no `{selector}` in {head}"));
    let rest = &head[at + selector.len()..];
    let open = rest.find('{').expect("rule body");
    let close = rest.find('}').expect("rule end");
    &rest[open + 1..close]
}

// ---- values ---------------------------------------------------------------

/// A model value of `shape` (the first variant of every enum), built from
/// the manifest alone.
fn sample(shape: &Shape, m: &Manifest, top: bool) -> Json {
    let wrap = |k: &str, v: Json| if top { json!({ k: v }) } else { v };
    match shape {
        Shape::Unit => json!(true),
        Shape::Bool => wrap("bool", json!(true)),
        Shape::Number { .. } => wrap("number", json!(2)),
        Shape::Text => wrap("text", json!("a")),
        Shape::Color => json!({"color": "#112233"}),
        Shape::Tokenized { of } | Shape::Option { of } => sample(of, m, top),
        Shape::List { of } => json!([sample(of, m, false)]),
        Shape::Tuple { items } => Json::Array(items.iter().map(|s| sample(s, m, false)).collect()),
        Shape::Map { .. } => json!({}),
        Shape::Named { name } => match &m.types[name] {
            TypeSchema::Enum { variants } if variants.iter().all(|v| v.payload == Payload::Unit) => {
                json!({"choice": variants[0].name})
            }
            TypeSchema::Enum { variants } => {
                let v = &variants[0];
                let payload = match &v.payload {
                    Payload::Unit => json!(true),
                    Payload::Newtype { of } => sample(of, m, false),
                    Payload::Tuple { items } => Json::Array(items.iter().map(|s| sample(s, m, false)).collect()),
                    Payload::Struct { fields } => {
                        fields.iter().map(|f| (f.name.clone(), sample(&f.shape, m, false))).collect::<serde_json::Map<_, _>>().into()
                    }
                };
                json!({ design_manifest::snake_case(&v.name): payload })
            }
            TypeSchema::Struct { fields } => {
                fields.iter().map(|f| (f.name.clone(), sample(&f.shape, m, false))).collect::<serde_json::Map<_, _>>().into()
            }
            TypeSchema::TupleStruct { items } => Json::Array(items.iter().map(|s| sample(s, m, false)).collect()),
            TypeSchema::Newtype { of } => sample(of, m, false),
            TypeSchema::Flags { .. } => panic!("{name}: no style property takes flags"),
        },
    }
}

/// Every style property the manifest lists converts from a model value and
/// lands in its own `StyleRules` field: the converter has no per-property
/// table to fall behind the framework.
#[test]
fn every_style_property_converts_from_its_model_value() {
    let m = manifest();
    for p in &m.style.properties {
        let mut block = BTreeMap::new();
        block.insert(p.name.clone(), sample(&p.value, m, true));
        let rules = sheet::rules(&block, m, &Fallbacks::new(), "base")
            .unwrap_or_else(|e| panic!("{} from {}: {e}", p.name, block[&p.name]));
        let back = serde_json::to_value(&rules).unwrap();
        assert!(!back[&p.name].is_null(), "{} was dropped: {}", p.name, block[&p.name]);
        let set: Vec<_> = back.as_object().unwrap().iter().filter(|(_, v)| !v.is_null()).map(|(k, _)| k.clone()).collect();
        assert_eq!(set, vec![p.name.clone()], "{} set other fields", p.name);
    }
}

#[test]
fn literals_tokens_and_shorthands_convert() {
    let block: BTreeMap<String, Json> = serde_json::from_value(json!({
        "padding": {"px": 12},
        "width": {"percent": 50},
        "height": {"vh": 100},
        "background": {"token": "color-surface"},
        "color": {"token": "color-unknown"},
        "max_lines": {"number": 2.0},
        "underline": {"bool": true},
        "flex_direction": {"choice": "Row"},
        "background_transition": {"duration_ms": 150, "easing": {"ease_out": true}}
    }))
    .unwrap();
    let r = sheet::rules(&block, manifest(), &light(), "base").expect("converts");
    assert_eq!(r.padding_left, px(12.0), "a shorthand expands to every side");
    assert_eq!(r.padding_top, px(12.0));
    assert_eq!(r.width, Some(Tokenized::Literal(Length::Percent(50.0))));
    assert_eq!(r.height, Some(Tokenized::Literal(Length::Vh(100.0))));
    assert_eq!(
        r.background,
        Some(Tokenized::Token { name: "color-surface", fallback: Color("#FFFFFF".into()) }),
        "a token keeps its name, with the starting mode's value as fallback"
    );
    assert_eq!(
        r.color,
        Some(Tokenized::Token { name: "color-unknown", fallback: Color("#00000000".into()) }),
        "a token with no known value falls back to zero"
    );
    assert_eq!(r.max_lines, Some(2), "a whole `2.0` fills an integer field");
    assert_eq!(r.underline, Some(true));
    let t = r.background_transition.expect("a transition");
    assert_eq!(t.duration_ms, 150);
}

#[test]
fn a_bad_value_names_its_place() {
    let block: BTreeMap<String, Json> = serde_json::from_value(json!({"flex_direction": {"choice": "Sideways"}})).unwrap();
    let e = sheet::rules(&block, manifest(), &Fallbacks::new(), "sheets.root.base").unwrap_err();
    assert_eq!(e.at, "sheets.root.base.flex_direction");
    assert!(e.message.contains("Sideways"), "{e}");
    let block: BTreeMap<String, Json> = serde_json::from_value(json!({"wobble": {"px": 1}})).unwrap();
    assert!(sheet::rules(&block, manifest(), &Fallbacks::new(), "b").unwrap_err().message.contains("not a style property"));
}

// ---- layers ---------------------------------------------------------------

#[test]
fn layers_resolve_in_the_framework_order() {
    let s = sheet_of(json!({
        "base": {"padding_top": {"px": 1}, "opacity": {"number": 0.5}},
        "breakpoints": {"md": {"padding_top": {"px": 2}}},
        "axes": {"size": {"default": "sm", "arms": {
            "sm": {"padding_bottom": {"px": 3}},
            "lg": {"padding_bottom": {"px": 30}}}}},
        "states": {"hovered": {"opacity": {"number": 1}}},
        "compounds": [{"when": {"size": "lg"}, "rules": {"padding_left": {"px": 9}}}],
        "transitions": {"opacity": {"duration_ms": 120, "easing": {"linear": true}}}
    }));
    let built = build(&s);

    let r = built.resolve(&VariantSet::default());
    assert_eq!(r.padding_top, px(1.0));
    assert_eq!(r.padding_bottom, px(3.0), "the axis default applies when unset");
    assert_eq!(r.padding_left, None);
    assert_eq!(r.opacity_transition.map(|t| t.duration_ms), Some(120), "transitions ride the base");

    let r = built.resolve(&variants(&[("size", "lg"), ("__bp_md", "on"), ("__state_hovered", "on")]));
    assert_eq!(r.padding_top, px(2.0), "breakpoint over base");
    assert_eq!(r.padding_bottom, px(30.0));
    assert_eq!(r.padding_left, px(9.0), "the compound fires");
    assert_eq!(r.opacity, Some(Tokenized::Literal(1.0)), "the state wins");
    assert_eq!(built.breakpoint_axes().len(), 1);
    assert_eq!(built.state_axes().len(), 1);
}

#[test]
fn a_container_block_becomes_a_container_axis() {
    let s = sheet_of(json!({"containers": {"400": {"padding_top": {"px": 4}}}}));
    let built = build(&s);
    assert_eq!(built.container_axes().iter().map(|(t, _)| *t).collect::<Vec<_>>(), vec![400.0]);
}

#[test]
fn a_restyle_layers_over_base_and_arms() {
    let s = sheet_of(json!({
        "base": {"padding_top": {"px": 1}, "padding_bottom": {"px": 1}},
        "axes": {"tone": {"default": "a", "arms": {"a": {"opacity": {"number": 0.5}}}}}
    }));
    let restyle: Restyle = serde_json::from_value(json!({
        "base": {"padding_top": {"px": 7}},
        "axes": {"tone": {"a": {"padding_left": {"px": 2}}, "b": {"opacity": {"number": 0.25}}}}
    }))
    .unwrap();
    let built = sheet::build(&s, Some(&restyle), manifest(), &Fallbacks::new(), "s").unwrap();
    let r = built.resolve(&VariantSet::default());
    assert_eq!(r.padding_top, px(7.0), "the restyle wins");
    assert_eq!(r.padding_bottom, px(1.0), "what it leaves unset stays");
    assert_eq!(r.opacity, Some(Tokenized::Literal(0.5)), "the arm keeps its own rules");
    assert_eq!(r.padding_left, px(2.0));
    let r = built.resolve(&variants(&[("tone", "b")]));
    assert_eq!(r.opacity, Some(Tokenized::Literal(0.25)), "a restyle can add an arm");
}

// ---- identity -------------------------------------------------------------

#[test]
fn the_premint_class_follows_content() {
    let a = sheet_of(json!({"base": {"padding_top": {"px": 1}, "background": {"token": "color-surface"}}}));
    let b = sheet_of(json!({"base": {"padding_top": {"px": 2}, "background": {"token": "color-surface"}}}));
    let class = |s: &Sheet, f: &Fallbacks| {
        sheet::build(s, None, manifest(), f, "s").unwrap().premint_class().expect("premints").to_string()
    };
    let none = Fallbacks::new();
    assert_eq!(class(&a, &none), class(&a.clone(), &none), "equal content, one class");
    assert_ne!(class(&a, &none), class(&b, &none), "changed rules, another class");
    assert_ne!(class(&a, &none), class(&a, &light()), "a changed fallback is changed CSS");
    let restyle: Restyle = serde_json::from_value(json!({"base": {"padding_top": {"px": 9}}})).unwrap();
    let restyled = sheet::build(&a, Some(&restyle), manifest(), &none, "s").unwrap();
    assert_ne!(restyled.premint_class(), Some(class(&a, &none).as_str()), "a restyled sheet is its own class");
}

// ---- T-14: breakpoints inside an axis arm (#3861) --------------------------

fn arm_breakpoint_sheet() -> Sheet {
    sheet_of(json!({
        "base": {"padding_top": {"px": 1}},
        "axes": {"side": {"default": "text_left", "arms": {
            "text_left": {},
            "text_right": {"flex_direction": {"choice": "RowReverse"},
                           "breakpoints": {"lg": {"padding_top": {"px": 30}}}}}}}
    }))
}

#[test]
fn t14_arm_breakpoints_reach_the_ssr_head_inside_their_media_rule() {
    assert!(manifest().features.arm_breakpoints, "this framework has #3861");
    let built = build(&arm_breakpoint_sheet());
    let r = built.resolve(&variants(&[("side", "text_right"), ("__bp_lg", "on")]));
    assert_eq!(r.padding_top, px(30.0), "the arm's lg block applies at lg");
    let r = built.resolve(&variants(&[("side", "text_right")]));
    assert_eq!(r.padding_top, px(1.0), "and not below it");

    let (class, head) = render(StyleApplication::new(built.clone()).with("side", "text_right"));
    let lg = rule_body(&head, &format!("(min-width: 1024px) {{ .{class} "));
    assert!(lg.contains("padding-top: 30px"), "the arm's rule sits inside the lg media rule: {head}");

    let (class, head) = render(StyleApplication::new(built).with("side", "text_left"));
    let lg = format!("(min-width: 1024px) {{ .{class} ");
    assert!(!head.contains(&lg) || !rule_body(&head, &lg).contains("padding-top"), "text_left has no lg block: {head}");
}

#[test]
fn t14_breakpoints_nested_in_an_arm_breakpoint_are_refused() {
    let s = sheet_of(json!({"axes": {"side": {"default": "a", "arms": {
        "a": {"breakpoints": {"lg": {"breakpoints": {"xl": {"padding_top": {"px": 1}}}}}}}}}}));
    let Err(e) = sheet::build(&s, None, manifest(), &Fallbacks::new(), "sheets.root") else { panic!("built") };
    assert_eq!(e.at, "sheets.root.axes.side.a.breakpoints.lg");
    assert!(e.message.contains("can't hold breakpoints"), "{e}");
}

#[test]
fn t14_arm_breakpoints_are_refused_without_the_framework_feature() {
    let mut m = manifest().clone();
    m.features.arm_breakpoints = false;
    let Err(e) = sheet::build(&arm_breakpoint_sheet(), None, &m, &Fallbacks::new(), "sheets.root") else { panic!("built") };
    assert!(e.message.contains("#3861"), "{e}");
}

// ---- the Badge sheet, server-rendered (snapshot) --------------------------

/// The sheet's own rules from a page head: from its first minted class
/// on (the reset every page carries comes before), one rule per line,
/// with each minted class (`ui-…` from the style engine, `iy-…` from
/// premint) replaced by `c<n>` in order of first appearance, so the
/// snapshot pins the rules and their layering, not the hash scheme.
fn normalize(head: &str) -> String {
    let first = ["{.ui-", "}.ui-", ".ui-", ".iy-"].iter().filter_map(|p| head.find(p)).min().unwrap_or(0);
    let css = head[first..].trim_start_matches(['{', '}']);
    let mut names: Vec<String> = Vec::new();
    let mut out = String::new();
    let mut rest = css;
    while let Some(at) = [rest.find(".ui-"), rest.find(".iy-")].into_iter().flatten().min() {
        out.push_str(&rest[..at + 1]);
        let tail = &rest[at + 1..];
        let end = tail.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(tail.len());
        let name = &tail[..end];
        let i = names.iter().position(|n| n == name).unwrap_or_else(|| {
            names.push(name.to_string());
            names.len() - 1
        });
        out.push_str(&format!("c{i}"));
        rest = &tail[end..];
    }
    out.push_str(rest);
    out.replace("}.", "}\n.").replace("}@", "}\n@").replace("}:", "}\n:")
}

#[test]
fn badge_sheet_ssr_snapshot() {
    let theme = brand();
    let def = Definition::load(&fixture("badge.component.json")).expect("the Badge definition");
    let diags = v3::check(&def, manifest(), &theme);
    assert!(!design_model::has_errors(&diags), "the fixture passes the check: {diags:?}");

    let fallbacks = theme.mode("light").unwrap().values.clone();
    let sheets = sheet::build_sheets(&def, manifest(), &fallbacks).expect("Badge's sheets build");
    assert_eq!(sheets.keys().collect::<Vec<_>>(), ["close", "label", "root"]);

    let mut snapshot = String::new();
    let mut cases: Vec<(String, StyleApplication)> = ["neutral", "primary", "danger"]
        .iter()
        .map(|tone| (format!("root tone={tone}"), StyleApplication::new(sheets["root"].clone()).with("tone", *tone)))
        .collect();
    cases.push(("label".into(), StyleApplication::new(sheets["label"].clone())));
    cases.push(("close".into(), StyleApplication::new(sheets["close"].clone())));
    for (name, app) in cases {
        let (_, head) = render(app);
        snapshot.push_str(&format!("/* {name} */\n{}\n", normalize(head.trim())));
    }

    let path = format!("{}/tests/goldens/badge_sheet.css", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("UPDATE_GOLDENS").is_some() {
        std::fs::write(&path, &snapshot).unwrap();
    }
    let golden = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(snapshot, golden, "the Badge sheet's SSR head changed; rerun with UPDATE_GOLDENS=1 and review");
}

/// What the Badge's `tone` arms rest on: the colour tokens keep their
/// names in the CSS, so a mode switch needs no new rules.
#[test]
fn badge_tone_arms_write_token_variables() {
    let theme = brand();
    let def = Definition::load(&fixture("badge.component.json")).unwrap();
    let sheets = sheet::build_sheets(&def, manifest(), &theme.mode("light").unwrap().values).unwrap();
    let (_, head) = render(StyleApplication::new(sheets["root"].clone()).with("tone", "primary"));
    assert!(head.contains("var(--color-primary"), "{head}");
    assert!(head.contains("var(--color-on-primary"), "{head}");
}
