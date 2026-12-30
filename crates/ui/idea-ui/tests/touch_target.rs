//! The phone tap-target floor (`idea_ui::touch`): a `Checkbox` row keeps
//! it, `Button` and `IconButton` don't have it.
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
use idea_ui::touch::{no_touch_target, MIN_TOUCH_TARGET_PX};
use idea_ui::{
    install_idea_theme, light_theme, Button, ButtonStyles, Checkbox, CheckboxSlotStyles, CheckboxStyles, IconButton,
    IconButtonSize,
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
/// layout around them. Neither sets a minimum now, at any size.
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
