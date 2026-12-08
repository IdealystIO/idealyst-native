//! Breakpoint overlays must RE-APPLY when the viewport crosses a
//! breakpoint, on backends that don't handle style variants natively.
//!
//! Web receives every `__bp_*` overlay and lets `@media` switch between
//! them. Every other backend resolves via `with_active_responsive`, which
//! BAKES the winning overlay into the node's rules at apply time, so a
//! responsive node re-applies from an effect subscribed to the per-world
//! viewport ctx (`apply_sheet`). That effect belongs to the node: it must
//! die with the node's scope.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_shared::{Length, StyleRules, StyleSheet, ViewportSize};
use runtime_vocabulary::builders::view;

/// Base `width: 100`; `md` → 500; `lg` → 900. `lg` is declared FIRST so a
/// resolver that merely preserved declaration order would fail.
fn responsive_view() -> runtime_scene::Element {
    let sheet = Rc::new(
        StyleSheet::new(|_vs| StyleRules {
            width: Some(Length::Px(100.0).into()),
            ..Default::default()
        })
        .variant("__bp_lg", "on", |_vs| StyleRules {
            width: Some(Length::Px(900.0).into()),
            ..Default::default()
        })
        .variant("__bp_md", "on", |_vs| StyleRules {
            width: Some(Length::Px(500.0).into()),
            ..Default::default()
        }),
    );
    view().style(sheet).build()
}

type Applied = Rc<RefCell<Vec<StyleRules>>>;

fn capture(h: &Harness) -> Applied {
    let applied: Applied = Rc::new(RefCell::new(Vec::new()));
    let a = applied.clone();
    h.set_style_line(move |n, r| {
        a.borrow_mut().push(r.clone());
        format!("apply_style n{n}")
    });
    applied
}

fn last_width(applied: &Applied) -> Option<Length> {
    applied
        .borrow()
        .last()
        .and_then(|r| r.width.clone())
        .and_then(|w| match w {
            runtime_shared::Tokenized::Literal(l) => Some(l),
            _ => None,
        })
}

#[test]
fn regression_breakpoint_overlay_reapplies_when_viewport_grows() {
    let h = Harness::new();
    h.shared.handles_states_natively.set(false);
    h.world.enter(|| runtime_vocabulary::viewport::viewport_ctx().set(ViewportSize::new(400.0, 800.0)));
    h.world.flush();
    let applied = capture(&h);
    let realized = h.mount(responsive_view());

    assert_eq!(
        last_width(&applied),
        Some(Length::Px(100.0)),
        "a 400px viewport is below `md`, so the base width applies"
    );

    // Cross into `lg`. The publish stages the signal; the flush commits it,
    // which is what re-runs the style effect (a staged write alone would
    // leave the node on its boot-time styling — that is the GTK bug).
    h.world.enter(|| runtime_vocabulary::viewport::viewport_ctx().set(ViewportSize::new(1200.0, 800.0)));
    h.world.flush();

    assert_eq!(
        last_width(&applied),
        Some(Length::Px(900.0)),
        "crossing into `lg` must RE-APPLY the overlay. Still seeing 100 means \
         the style resolved once outside any reactive scope, so the node is \
         frozen at whatever breakpoint was active when it first mounted."
    );

    drop(realized);
}

#[test]
fn regression_breakpoint_overlay_reapplies_when_viewport_shrinks() {
    let h = Harness::new();
    h.shared.handles_states_natively.set(false);
    h.world.enter(|| runtime_vocabulary::viewport::viewport_ctx().set(ViewportSize::new(1200.0, 800.0)));
    h.world.flush();
    let applied = capture(&h);
    let realized = h.mount(responsive_view());

    assert_eq!(
        last_width(&applied),
        Some(Length::Px(900.0)),
        "a 1200px viewport is at `lg`"
    );

    // Shrink below `md`. The shrink direction is tested separately because
    // this is the face the user hit second: after the boot-time seed fix,
    // the sidebar pinned correctly at wide but would not collapse.
    h.world.enter(|| runtime_vocabulary::viewport::viewport_ctx().set(ViewportSize::new(400.0, 800.0)));
    h.world.flush();

    assert_eq!(
        last_width(&applied),
        Some(Length::Px(100.0)),
        "shrinking below every breakpoint must fall back to the base rules"
    );

    drop(realized);
}

/// A node with NO breakpoint blocks must not subscribe to the viewport —
/// the reactive re-apply is scoped to nodes that actually declare them, so
/// a tree of plain nodes pays no effect and no re-styling churn.
#[test]
fn plain_node_does_not_restyle_on_viewport_change() {

    let h = Harness::new();
    h.world.enter(|| runtime_vocabulary::viewport::viewport_ctx().set(ViewportSize::new(400.0, 800.0)));
    h.shared.handles_states_natively.set(false);
    let applied = capture(&h);
    let plain = Rc::new(StyleSheet::new(|_vs| StyleRules {
        width: Some(Length::Px(42.0).into()),
        ..Default::default()
    }));
    let realized = h.mount(view().style(plain).build());

    let before = applied.borrow().len();
    h.world.enter(|| runtime_vocabulary::viewport::viewport_ctx().set(ViewportSize::new(1200.0, 800.0)));
    h.world.flush();

    assert_eq!(
        applied.borrow().len(),
        before,
        "a sheet with no `__bp_*` overlays must not re-apply on resize"
    );

    drop(realized);
}

/// Regression: the theme cohort re-applies a static sheet from its own
/// driver, which lives for the whole mount, and each re-apply of a
/// responsive sheet created another viewport effect owned by that
/// driver. Those effects outlived the node: after any navigation the
/// next resize restyled the discarded screen's nodes (on the GPU backend,
/// a panic writing to a freed layout node). A theme swap re-applies the
/// node once; only the node's own effect follows the viewport, and it
/// goes with the node.
#[test]
fn regression_theme_swap_left_a_responsive_style_running_after_unmount() {
    use runtime_shared::{Color, TokenEntry, TokenValue};
    let tokens = |v: &str| vec![TokenEntry { name: "color-text", value: TokenValue::Color(Color(v.into())) }];
    let h = Harness::new();
    h.shared.handles_states_natively.set(false);
    h.world.enter(|| {
        runtime_vocabulary::glue::install_tokens(&tokens("#111111"));
        runtime_vocabulary::viewport::viewport_ctx().set(ViewportSize::new(400.0, 800.0))
    });
    h.world.flush();
    let applied = capture(&h);
    let realized = h.mount(responsive_view());

    h.world.enter(|| runtime_vocabulary::glue::update_tokens(&tokens("#eeeeee")));
    h.world.flush();
    let before = applied.borrow().len();
    h.world.enter(|| runtime_vocabulary::viewport::viewport_ctx().set(ViewportSize::new(1200.0, 800.0)));
    h.world.flush();
    assert_eq!(
        applied.borrow().len(),
        before + 1,
        "crossing a breakpoint re-applies the node once, not once per theme swap it has seen"
    );

    drop(realized);
    let before = applied.borrow().len();
    h.world.enter(|| runtime_vocabulary::viewport::viewport_ctx().set(ViewportSize::new(400.0, 800.0)));
    h.world.flush();
    assert_eq!(applied.borrow().len(), before, "an unmounted node is never restyled");
}
