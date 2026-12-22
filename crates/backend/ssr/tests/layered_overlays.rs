//! SSR's `<head>` for a sheet with breakpoint and state overlays, through
//! the real vocabulary path (`realize` → `attach_style` → the SSR
//! backend). Each overlay rule must hold only the properties its own
//! block sets — the layering contract `StyleSheet::resolve` defines
//! (base < breakpoints < containers < author axes < states).

use std::cell::RefCell;
use std::rc::Rc;

use backend_ssr::SsrBackend;
use runtime_scene::{realize, Registry};
use runtime_shared::{Color, Length, StyleApplication, StyleRules, StyleSheet, Tokenized};
use runtime_vocabulary::builders::view;
use runtime_vocabulary::caps::LifecycleOps;
use runtime_vocabulary::register_builtins;
use runtime_world::World;

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

/// Mount one sheet-styled view and return `(class, head_css)`.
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

/// The rule `head_css` emits for `selector` (with `.{class}` already in it).
fn rule_body<'a>(head: &'a str, selector: &str) -> &'a str {
    let at = head.find(selector).unwrap_or_else(|| panic!("no `{selector}` in {head}"));
    let rest = &head[at + selector.len()..];
    let open = rest.find('{').expect("rule body");
    let close = rest.find('}').expect("rule end");
    &rest[open + 1..close]
}

/// Regression (CrewForge want_c5b3c05a): `base { min_height: 44 }`,
/// `breakpoint sm { min_height: 0 }`, `breakpoint md { padding_top: 8 }`
/// and `state hovered { background }`. SSR emitted every overlay as a
/// FULL resolution, so the (0,2,0) `:hover` rule re-declared the base
/// `min-height: 44px` over the active `sm` rule (a hovered chip at 1440px
/// grew from 31px to 44px), and the `md` rule re-declared it over `sm`'s.
#[test]
fn regression_state_overlay_erases_breakpoint_arm_ssr_head() {
    let sheet = Rc::new(
        StyleSheet::new(|_| StyleRules { min_height: px(44.0), padding_top: px(4.0), ..Default::default() })
            .variant("__bp_sm", "on", |_| StyleRules { min_height: px(0.0), ..Default::default() })
            .variant("__bp_md", "on", |_| StyleRules { padding_top: px(8.0), ..Default::default() })
            .variant("__state_hovered", "on", |_| StyleRules {
                background: Some(Tokenized::Literal(Color("#333333".into()))),
                ..Default::default()
            }),
    );
    let (class, head) = render(StyleApplication::new(sheet));

    let hover = rule_body(&head, &format!(".{class}:hover"));
    assert!(hover.contains("background"), "the state's own property: {head}");
    assert!(!hover.contains("min-height"), "the state must not re-declare the base min-height: {head}");

    let sm = rule_body(&head, &format!("(min-width: 640px) {{ .{class} "));
    assert!(sm.contains("min-height: 0px"), "{head}");
    let md = rule_body(&head, &format!("(min-width: 768px) {{ .{class} "));
    assert!(md.contains("padding-top: 8px"), "{head}");
    assert!(!md.contains("min-height"), "md must not re-declare the base min-height over sm's: {head}");
}

/// #3861: a breakpoint nested in a variant arm reaches the static page as
/// an `@media` rule carrying the arm's width-dependent value, so an SSG
/// page is right at every width before hydration. The arm without a
/// nested block emits no `lg` value of its own.
#[test]
fn regression_variant_arm_outranks_every_breakpoint_3861_ssr_head() {
    let sheet = Rc::new(
        StyleSheet::new(|_| StyleRules { padding_top: px(1.0), ..Default::default() })
            .variant("side", "text_left", |_| StyleRules::default())
            .variant("side", "text_right", |_| StyleRules { padding_top: px(10.0), ..Default::default() })
            .variant_breakpoint("side", "text_right", runtime_shared::Breakpoint::Lg, |_| StyleRules {
                padding_top: px(30.0),
                ..Default::default()
            }),
    );
    let (class, head) = render(StyleApplication::new(sheet.clone()).with("side", "text_right"));
    let lg = rule_body(&head, &format!("(min-width: 1024px) {{ .{class} "));
    assert!(lg.contains("padding-top: 30px"), "the arm's lg block rides the lg media rule: {head}");

    let (class, head) = render(StyleApplication::new(sheet).with("side", "text_left"));
    let lg = format!("(min-width: 1024px) {{ .{class} ");
    assert!(
        !head.contains(&lg) || !rule_body(&head, &lg).contains("padding-top"),
        "text_left nests no lg block: {head}"
    );
}

/// #3860: `display: none` in a breakpoint block reaches the static page as
/// a media rule, so an SSG page hides the element at that width before any
/// script runs (no hydration jump), and a later breakpoint shows it again.
/// #3866: viewport units reach the server-rendered head as CSS units, in
/// the base rule and inside a breakpoint's media query: the server has no
/// viewport, and the browser sizes the first paint.
#[test]
fn regression_viewport_units_in_the_ssr_head_3866() {
    use runtime_shared::{Length, Tokenized};
    let sheet = Rc::new(
        StyleSheet::new(|_| StyleRules { min_height: Some(Tokenized::Literal(Length::Dvh(100.0))), ..Default::default() })
            .variant("__bp_lg", "on", |_| StyleRules { min_height: Some(Tokenized::Literal(Length::Vh(60.0))), ..Default::default() }),
    );
    let (class, head) = render(StyleApplication::new(sheet));
    let open = format!(".{class}{{");
    let at = head.find(&open).unwrap_or_else(|| panic!("no base rule in {head}")) + open.len();
    let base = &head[at..at + head[at..].find('}').expect("rule end")];
    assert!(base.contains("min-height: 100dvh"), "{head}");
    let lg = rule_body(&head, &format!("(min-width: 1024px) {{ .{class} "));
    assert!(lg.contains("min-height: 60vh"), "{head}");
}

/// #3860: a higher breakpoint that sets only `gap` keeps a node hidden by
/// a lower one, as native does. Its inferred `display: flex` used to sit in
/// its own `@media` rule, later than the `display: none`, and won.
#[test]
fn regression_higher_layer_gap_reshows_hidden_node_3860_ssr_head() {
    use runtime_shared::{DisplayKind, Length, Tokenized};
    let sheet = Rc::new(
        StyleSheet::new(|_| StyleRules { padding_top: px(4.0), ..Default::default() })
            .variant("__bp_sm", "on", |_| StyleRules { display: Some(DisplayKind::None), ..Default::default() })
            .variant("__bp_md", "on", |_| StyleRules { gap: Some(Tokenized::Literal(Length::Px(8.0))), ..Default::default() }),
    );
    let (class, head) = render(StyleApplication::new(sheet));
    let md = rule_body(&head, &format!("(min-width: 768px) {{ .{class} "));
    assert!(md.contains("gap") && !md.contains("display"), "the md rule must not re-show the node: {head}");
    assert!(head.contains(&format!(":where(.{class}) {{ display: flex")), "promotion at zero specificity: {head}");
}

#[test]
fn regression_display_none_per_breakpoint_3860_ssr_head() {
    use runtime_shared::DisplayKind;
    let sheet = Rc::new(
        StyleSheet::new(|_| StyleRules { padding_top: px(4.0), ..Default::default() })
            .variant("__bp_sm", "on", |_| StyleRules { display: Some(DisplayKind::None), ..Default::default() })
            .variant("__bp_lg", "on", |_| StyleRules { display: Some(DisplayKind::Flex), ..Default::default() }),
    );
    let (class, head) = render(StyleApplication::new(sheet));
    let sm = rule_body(&head, &format!("(min-width: 640px) {{ .{class} "));
    assert!(sm.contains("display: none"), "{head}");
    let lg = rule_body(&head, &format!("(min-width: 1024px) {{ .{class} "));
    assert!(lg.contains("display: flex"), "{head}");
    let open = format!(".{class}{{");
    let at = head.find(&open).unwrap_or_else(|| panic!("no base rule in {head}")) + open.len();
    let base = &head[at..at + head[at..].find('}').expect("rule end")];
    assert!(base.contains("padding-top") && !base.contains("display: none"), "visible below sm: {head}");
}
