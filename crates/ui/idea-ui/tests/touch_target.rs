//! The phone tap-target floor and tap area (`idea_ui::touch`): a `Checkbox`
//! row has the floor, `Button` and `IconButton` have only a tap area.
//!
//! The floor sits on a slot's `Xs` base and releases at
//! `TOUCH_TARGET_RELEASE` (`Md`). These tests pin both halves of the
//! realization on a floored control:
//!
//! - **native** (host-mock, which resolves `__bp_*` overlays against the
//!   viewport at apply time, like every non-CSS backend): the row's applied
//!   rules carry the 44 px floor at a 390 px viewport and `auto` at
//!   1024 px, and re-apply when the viewport crosses `Md`;
//! - **web premint**: the dumped CSS carries the floor on the row's base
//!   class and an `@media (min-width: 768px)` rule releasing it.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use idea_theme::testing::with_test_world;
use idea_ui::touch::{no_tap_area, no_touch_target, MIN_TOUCH_TARGET_PX};
use idea_ui::{
    install_idea_theme, light_theme, Button, ButtonSize, ButtonSlotStyles, ButtonStyles, Checkbox, CheckboxSlotStyles,
    CheckboxStyles, Chip, Field, IconButton, IconButtonSize, IconButtonStyles, Link, ListItem, MenuItem, Pagination, Radio,
    RadioStyles, Select, SelectOption, Switch, Tab, Tabs,
};
use runtime_core::{signal, ui, Element, Length, StyleRules, Tokenized, ViewportSize};

const PHONE: ViewportSize = ViewportSize { width: 390.0, height: 844.0 };
const DESKTOP: ViewportSize = ViewportSize { width: 1024.0, height: 768.0 };

type Applied = Rc<RefCell<Vec<StyleRules>>>;

fn set_viewport(h: &Harness, size: ViewportSize) {
    h.world.enter(|| runtime_vocabulary::viewport::viewport_ctx().set(size));
    h.world.flush();
}

/// Mount `build` at `viewport`, recording every applied style.
fn mount(viewport: ViewportSize, build: impl FnOnce() -> Element) -> (Harness, runtime_scene::Realized<u32>, Applied) {
    let h = Harness::new();
    h.shared.handles_states_natively.set(false);
    set_viewport(&h, viewport);
    let applied: Applied = Rc::new(RefCell::new(Vec::new()));
    let a = applied.clone();
    h.set_style_line(move |n, r| {
        a.borrow_mut().push(r.clone());
        format!("apply_style n{n}")
    });
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        build()
    });
    let realized = h.mount(tree);
    h.flush();
    (h, realized, applied)
}

fn literal(v: &Option<Tokenized<Length>>) -> Option<Length> {
    match v {
        Some(Tokenized::Literal(l)) => Some(*l),
        Some(other) => panic!("expected a literal length, got {other:?}"),
        None => None,
    }
}

/// The (min_width, min_height) of the last style applied to the Checkbox's
/// row — the only node in these trees that sets `min_height` at all.
fn last_box_minimums(applied: &Applied) -> (Option<Length>, Option<Length>) {
    let applied = applied.borrow();
    let rules = applied
        .iter()
        .rev()
        .find(|r| r.min_height.is_some())
        .expect("the Checkbox row applies a min_height at every breakpoint");
    (literal(&rules.min_width), literal(&rules.min_height))
}

fn remember_me() -> Element {
    ui! { Checkbox(label = Some("Remember me".to_string()), value = signal(false)) }
}

#[test]
fn checkbox_row_keeps_the_44pt_floor_at_phone_width() {
    let (_h, realized, applied) = mount(PHONE, remember_me);
    let floor = Length::Px(MIN_TOUCH_TARGET_PX);
    assert_eq!(
        last_box_minimums(&applied),
        (Some(floor), Some(floor)),
        "at 390 px (Xs) the Checkbox row is floored at the 44 pt tap target"
    );
    drop(realized);
}

#[test]
fn checkbox_row_keeps_natural_size_at_desktop_width() {
    let (_h, realized, applied) = mount(DESKTOP, remember_me);
    assert_eq!(
        last_box_minimums(&applied),
        (Some(Length::Auto), Some(Length::Auto)),
        "from Md up the floor releases to the initial `auto` — the row is its natural size"
    );
    drop(realized);
}

#[test]
fn touch_target_follows_the_viewport_across_md() {
    let (h, realized, applied) = mount(PHONE, remember_me);
    set_viewport(&h, DESKTOP);
    assert_eq!(last_box_minimums(&applied).1, Some(Length::Auto), "growing past Md releases the floor");
    set_viewport(&h, PHONE);
    assert_eq!(
        last_box_minimums(&applied).1,
        Some(Length::Px(MIN_TOUCH_TARGET_PX)),
        "shrinking back to a phone restores it"
    );
    drop(realized);
}

/// An app whose layout switches at `Sm` (640) moves the release there:
/// with the release fixed at `Md` (768), controls changed size at a
/// different width from everything else.
#[test]
fn regression_touch_target_release_follows_the_apps_breakpoint() {
    const SM_TABLET: ViewportSize = ViewportSize { width: 700.0, height: 900.0 };
    let (h, realized, applied) = mount(SM_TABLET, remember_me);
    assert_eq!(
        last_box_minimums(&applied).1,
        Some(Length::Px(MIN_TOUCH_TARGET_PX)),
        "at 700 the default (Md) release keeps the floor"
    );
    h.world.enter(|| idea_ui::touch::set_touch_target_release(runtime_core::Breakpoint::Sm));
    // A remount composes with the new release.
    drop(realized);
    let (_h, realized, applied) = mount(SM_TABLET, remember_me);
    assert_eq!(last_box_minimums(&applied).1, Some(Length::Auto), "released from Sm up");
    let (_h2, realized2, applied2) = mount(PHONE, remember_me);
    assert_eq!(
        last_box_minimums(&applied2).1,
        Some(Length::Px(MIN_TOUCH_TARGET_PX)),
        "a phone keeps it"
    );
    drop((realized, realized2));
}

#[test]
fn no_touch_target_opts_one_checkbox_out() {
    let (_h, realized, applied) = mount(PHONE, || {
        ui! {
            Checkbox(
                label = Some("Compact".to_string()),
                value = signal(false),
                styles = CheckboxSlotStyles::default().row(no_touch_target()),
            )
        }
    });
    assert_eq!(
        last_box_minimums(&applied),
        (Some(Length::Auto), Some(Length::Auto)),
        "the row override wins over the Xs floor"
    );
    drop(realized);
}

/// Every minimum any node of the tree was styled with.
fn minimums(applied: &Applied) -> Vec<(Option<Length>, Option<Length>)> {
    applied
        .borrow()
        .iter()
        .filter(|r| r.min_width.is_some() || r.min_height.is_some())
        .map(|r| (literal(&r.min_width), literal(&r.min_height)))
        .collect()
}

/// `Button` and `IconButton` grew to 44 × 44 on a phone, which moved the
/// layout around them. Neither sets a minimum now, at any size: their phone
/// reach is a tap area, which leaves the box alone.
#[test]
fn button_and_icon_button_get_no_44pt_floor_on_a_phone() {
    let builds: [fn() -> Element; 4] = [
        || ui! { Button(label = "Save details") },
        || ui! { IconButton(glyph = "x".to_string()) },
        || ui! { IconButton(glyph = "x".to_string(), size = IconButtonSize::Sm) },
        || ui! { IconButton(glyph = "x".to_string(), size = IconButtonSize::Lg) },
    ];
    for build in builds {
        let (_h, realized, applied) = mount(PHONE, build);
        assert!(!applied.borrow().is_empty(), "the control was styled");
        assert_eq!(minimums(&applied), vec![], "no tap-target floor at 390");
        drop(realized);
    }
}

/// The floor stays available to an app that wants it on its buttons.
#[test]
fn an_app_can_add_the_floor_back_to_button() {
    let (_h, realized, applied) = mount(PHONE, || {
        ButtonStyles::restyle(|s| idea_ui::touch::touch_target(&mut s.root()));
        ui! { Button(label = "Save details") }
    });
    let floor = Some(Length::Px(MIN_TOUCH_TARGET_PX));
    assert_eq!(last_box_minimums(&applied), (floor, floor));
    drop(realized);
}

/// Web realizes the floor as build-time CSS: the base class carries it and
/// an `@media` rule at the `Md` threshold releases it.
#[test]
fn touch_target_premints_as_base_rule_plus_md_media_release() {
    with_test_world(|| {
        install_idea_theme(light_theme());
        let classes = CheckboxStyles::row()
            .into_style_application()
            .preminted_class_list()
            .expect("the Checkbox row premints");
        let base = classes.split(' ').next().expect("a base class").to_string();
        let css = premint_dump::dump_all_css();
        let base_rule = css
            .lines()
            .find(|l| l.starts_with(&format!(".{base} {{")))
            .unwrap_or_else(|| panic!("no base rule for .{base}"));
        assert!(
            base_rule.contains("min-width: 44px") && base_rule.contains("min-height: 44px"),
            "the base (Xs) rule floors the row: {base_rule}"
        );
        let md = runtime_core::breakpoints().md_min;
        let release = format!("@media (min-width: {md}px) {{ .{base} {{ min-width: auto; min-height: auto }} }}");
        assert!(
            css.lines().any(|l| l == release),
            "an @media rule at Md releases the floor; expected `{release}`"
        );
    });
}

// ---------------------------------------------------------------------------
// Tap area: Button, IconButton, Checkbox's indicator, Radio's ring.
// ---------------------------------------------------------------------------

fn hit_size(r: &Option<Tokenized<Length>>) -> Option<Length> {
    literal(r)
}

/// The `min_hit_size` of every node styled with one, in order.
fn hit_sizes(applied: &Applied) -> Vec<Option<Length>> {
    applied.borrow().iter().filter(|r| r.min_hit_size.is_some()).map(|r| hit_size(&r.min_hit_size)).collect()
}

/// Every style the tree applied with a `min_hit_size` (at least one, and a
/// node is styled again when its first mount flushes) carries `expected`.
fn assert_hit_size(applied: &Applied, expected: Option<Length>, what: &str) {
    let all = hit_sizes(applied);
    assert!(!all.is_empty(), "{what}: no node carries a min_hit_size");
    assert!(all.iter().all(|h| *h == expected), "{what}: expected {expected:?} everywhere, got {all:?}");
}

fn px(v: f32) -> Option<Length> {
    Some(Length::Px(v))
}

/// The four slots, each built bare (no label, so Checkbox is its indicator
/// alone), with every Button and IconButton size.
fn tap_area_controls() -> Vec<(&'static str, fn() -> Element)> {
    vec![
        ("Button sm", || ui! { Button(label = "Save", size = ButtonSize::Sm) }),
        ("Button md", || ui! { Button(label = "Save", size = ButtonSize::Md) }),
        ("Button lg", || ui! { Button(label = "Save", size = ButtonSize::Lg) }),
        ("IconButton sm", || ui! { IconButton(glyph = "x".to_string(), size = IconButtonSize::Sm) }),
        ("IconButton md", || ui! { IconButton(glyph = "x".to_string(), size = IconButtonSize::Md) }),
        ("IconButton lg", || ui! { IconButton(glyph = "x".to_string(), size = IconButtonSize::Lg) }),
        ("Checkbox indicator", || ui! { Checkbox(value = signal(false)) }),
        ("Radio ring", || ui! { Radio(selected = signal(false)) }),
    ]
}

#[test]
fn the_four_controls_carry_a_44_tap_area_on_a_phone_and_none_on_a_desktop() {
    for (name, build) in tap_area_controls() {
        let (_h, realized, applied) = mount(PHONE, build);
        assert_hit_size(&applied, px(MIN_TOUCH_TARGET_PX), &format!("{name} at 390 px"));
        drop(realized);
        let (_h, realized, applied) = mount(DESKTOP, build);
        assert_hit_size(&applied, px(0.0), &format!("{name} at 1024 px"));
        drop(realized);
    }
}

#[test]
fn the_tap_area_follows_the_viewport_across_the_release() {
    for (name, build) in tap_area_controls() {
        let (h, realized, applied) = mount(PHONE, build);
        set_viewport(&h, DESKTOP);
        assert_eq!(hit_sizes(&applied).last().cloned(), Some(px(0.0)), "{name}: past Md");
        set_viewport(&h, PHONE);
        assert_eq!(hit_sizes(&applied).last().cloned(), Some(px(MIN_TOUCH_TARGET_PX)), "{name}: back on a phone");
        drop(realized);
    }
}

/// A tap area leaves the box alone: none of the four has a floor of its own,
/// so a 28 pt icon button stays 28 pt.
#[test]
fn the_four_controls_have_no_min_width_or_min_height() {
    for (name, build) in tap_area_controls() {
        for viewport in [PHONE, DESKTOP] {
            let (_h, realized, applied) = mount(viewport, build);
            assert_eq!(minimums(&applied), vec![], "{name} at {}", viewport.width);
            drop(realized);
        }
    }
}

/// A labelled Checkbox and Radio row keep their 44 pt box, and the square
/// or ring inside keeps its tap area.
#[test]
fn labelled_rows_keep_their_floor_and_their_indicator_keeps_the_tap_area() {
    let builds: [fn() -> Element; 2] = [
        || ui! { Checkbox(label = Some("Remember me".to_string()), value = signal(false)) },
        || ui! { Radio(label = Some("Air".to_string()), selected = signal(false)) },
    ];
    for build in builds {
        let (_h, realized, applied) = mount(PHONE, build);
        let floor = Some(Length::Px(MIN_TOUCH_TARGET_PX));
        assert_eq!(last_box_minimums(&applied), (floor, floor), "the row floor at 390 px");
        assert_hit_size(&applied, px(MIN_TOUCH_TARGET_PX), "the indicator's tap area");
        drop(realized);
        let (_h, realized, applied) = mount(DESKTOP, build);
        assert_eq!(last_box_minimums(&applied), (Some(Length::Auto), Some(Length::Auto)));
        assert_hit_size(&applied, px(0.0), "the indicator at 1024 px");
        drop(realized);
    }
}

#[test]
fn no_tap_area_opts_one_instance_out() {
    let (_h, realized, applied) = mount(PHONE, || {
        ui! { Button(label = "Save", styles = ButtonSlotStyles::default().root(no_tap_area())) }
    });
    assert_hit_size(&applied, px(0.0), "the override wins over the base at 390 px");
    drop(realized);
    // Only that instance: the next one still has it.
    let (_h, realized, applied) = mount(PHONE, || ui! { Button(label = "Save") });
    assert_hit_size(&applied, px(MIN_TOUCH_TARGET_PX), "the next Button");
    drop(realized);
}

#[test]
fn an_app_wide_restyle_removes_the_tap_area() {
    let (_h, realized, applied) = mount(PHONE, || {
        IconButtonStyles::restyle(|s| {
            s.root().base(|_| no_tap_area());
        });
        RadioStyles::restyle(|s| {
            s.ring().base(|_| no_tap_area());
        });
        ui! { view { IconButton(glyph = "x".to_string()) Radio(selected = signal(false)) } }
    });
    assert_hit_size(&applied, px(0.0), "restyled IconButton and Radio");
    drop(realized);
    runtime_core::component_styles::__reset::<IconButtonStyles>();
    runtime_core::component_styles::__reset::<RadioStyles>();
}

/// Web realizes the tap area as build-time CSS: the custom property on the
/// base class and an `@media` rule at `Md` that releases it.
#[test]
fn the_tap_area_premints_as_base_property_plus_md_media_release() {
    with_test_world(|| {
        install_idea_theme(light_theme());
        let roots = [
            ("Button root", idea_ui::ButtonStyles::root().into_style_application()),
            ("IconButton root", IconButtonStyles::root().into_style_application()),
            ("Checkbox indicator", CheckboxStyles::indicator().into_style_application()),
            ("Radio ring", RadioStyles::ring().into_style_application()),
        ];
        let css = premint_dump::dump_all_css();
        let md = runtime_core::breakpoints().md_min;
        for (name, app) in roots {
            let classes = app.preminted_class_list().unwrap_or_else(|| panic!("{name} premints"));
            let base = classes.split(' ').next().expect("a base class").to_string();
            let base_rule = css
                .lines()
                .find(|l| l.starts_with(&format!(".{base} {{")))
                .unwrap_or_else(|| panic!("{name}: no base rule for .{base}"));
            assert!(base_rule.contains("--iy-hit-min: 44px"), "{name}: the base rule has the property: {base_rule}");
            assert!(!base_rule.contains("min-height: 44px"), "{name}: and no floor: {base_rule}");
            let release = format!("@media (min-width: {md}px) {{ .{base} {{ --iy-hit-min: 0px }} }}");
            assert!(css.lines().any(|l| l == release), "{name}: expected `{release}`");
        }
    });
}

/// Nicho's decision: the tap area is for buttons, checkboxes and radios, not
/// for inputs and the like. Each of these controls, on a phone, carries no
/// `min_hit_size` anywhere in its tree.
#[test]
fn other_controls_carry_no_tap_area() {
    let controls: Vec<(&str, fn() -> Element)> = vec![
        ("text field", || ui! { Field(value = signal(String::new()), label = Some("Name".to_string())) }),
        ("Select", || {
            ui! { Select(value = signal("a".to_string()), options = vec![SelectOption::new("a", "Apple")]) }
        }),
        ("Switch", || {
            let on = signal(false);
            ui! { Switch(value = on, on_change = Rc::new(move |v| on.set(v)) as Rc<dyn Fn(bool)>, label = Some("Ship".to_string())) }
        }),
        ("Menu item", || ui! { MenuItem(label = "Rename".to_string(), on_select = Rc::new(|| {}) as Rc<dyn Fn()>) }),
        ("List row", || {
            ui! { ListItem(label = "Inbox".to_string(), on_press = Some(Rc::new(|| {}) as Rc<dyn Fn()>)) }
        }),
        ("Pagination", || {
            let page = signal(1usize);
            ui! { Pagination(page = page, total = 20usize, on_change = Rc::new(move |n| page.set(n)) as Rc<dyn Fn(usize)>) }
        }),
        ("Chip", || ui! { Chip(label = "New".to_string(), on_select = Some(Rc::new(|| {}) as Rc<dyn Fn()>)) }),
        ("Tabs", || {
            let active = signal("one".to_string());
            ui! { Tabs(tabs = signal(vec![Tab::new("one", "One"), Tab::new("two", "Two")]), active = active, on_change = move |key| active.set(key)) }
        }),
        ("Link", || ui! { Link(label = "Docs", url = "https://example.com/docs") }),
    ];
    for (name, build) in controls {
        for viewport in [PHONE, DESKTOP] {
            let (_h, realized, applied) = mount(viewport, build);
            assert!(!applied.borrow().is_empty(), "{name} was styled");
            assert_eq!(hit_sizes(&applied), vec![], "{name} at {} px carries a tap area", viewport.width);
            drop(realized);
        }
    }
}
