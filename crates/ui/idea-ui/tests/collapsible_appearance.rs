//! LumiTask #2881 (ade's details sidebar): a `Collapsible` drew its
//! chevron as text (`›` / `⌄`) and was always a card. Its chevron is
//! lucide's chevron-right icon, and `appearance = Plain` draws a section
//! flush with its column: no surface, border or rule.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use idea_ui::components::collapsible::{Collapsible, CollapsibleAppearance, CollapsibleTransition};
use idea_ui::{install_idea_theme, light_theme, Accordion, AccordionItem};
use runtime_core::{signal, text, ui, Element, Length, StyleRules, Tokenized};

struct Mounted {
    h: host_mock::Harness,
    styles: Rc<RefCell<HashMap<u32, StyleRules>>>,
    _realized: runtime_scene::Realized<host_mock::Node>,
}

fn mount(build: impl FnOnce() -> Element) -> Mounted {
    host_mock::pump::install_scheduler();
    let h = host_mock::Harness::new();
    let styles: Rc<RefCell<HashMap<u32, StyleRules>>> = Rc::default();
    {
        let styles = styles.clone();
        h.set_style_line(move |n, rules| {
            styles.borrow_mut().insert(n, rules.clone());
            format!("apply_style n{n}")
        });
    }
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        build()
    });
    let realized = h.mount(tree);
    h.flush();
    Mounted { h, styles, _realized: realized }
}

fn collapsible(appearance: CollapsibleAppearance, transition: CollapsibleTransition) -> Element {
    let open = signal(true);
    ui! {
        Collapsible(
            title = "Details".to_string(),
            value = open,
            appearance = appearance,
            transition = transition,
            on_change = Rc::new(move |v: bool| open.set(v)) as Rc<dyn Fn(bool)>,
        ) {
            text("body")
        }
    }
}

fn px(t: &Option<Tokenized<Length>>) -> f32 {
    match t.as_ref().map(|t| t.resolve()) {
        Some(Length::Px(v)) => v,
        _ => 0.0,
    }
}

fn width(t: &Option<Tokenized<f32>>) -> f32 {
    t.as_ref().map_or(0.0, |t| t.resolve())
}

/// Any border drawn, or any horizontal inset, among the applied styles.
fn boxed(m: &Mounted) -> (bool, bool) {
    let styles = m.styles.borrow();
    let border = styles.values().any(|r| {
        [&r.border_top_width, &r.border_right_width, &r.border_bottom_width, &r.border_left_width]
            .iter()
            .any(|w| width(w) > 0.0)
    });
    let inset = styles.values().any(|r| px(&r.padding_left) > 0.0 || px(&r.padding_right) > 0.0);
    (border, inset)
}

#[test]
fn regression_the_chevron_is_an_icon_not_text() {
    for appearance in [CollapsibleAppearance::Card, CollapsibleAppearance::Plain] {
        let m = mount(|| collapsible(appearance, CollapsibleTransition::Measured));
        let kinds: Vec<String> = m.h.shared.kinds.borrow().values().cloned().collect();
        assert!(kinds.iter().any(|k| k.starts_with("icon")), "an icon chevron: {kinds:?}");
        assert!(
            !kinds.iter().any(|k| k.contains('\u{203A}') || k.contains('\u{2304}')),
            "no text chevron: {kinds:?}"
        );
    }
}

#[test]
fn regression_a_plain_collapsible_draws_no_box() {
    for transition in [CollapsibleTransition::Measured, CollapsibleTransition::Snap] {
        let card = mount(|| collapsible(CollapsibleAppearance::Card, transition));
        assert_eq!(boxed(&card), (true, true), "{transition:?}: the card has a border and an inset");
        let plain = mount(|| collapsible(CollapsibleAppearance::Plain, transition));
        assert_eq!(boxed(&plain), (false, false), "{transition:?}: a plain section has neither");
    }
}

#[test]
fn a_plain_accordion_draws_no_card_and_keeps_its_dividers() {
    let m = mount(|| {
        ui! {
            Accordion(
                appearance = CollapsibleAppearance::Plain,
                items = vec![
                    AccordionItem { title: "One".into(), body: text("1").into() },
                    AccordionItem { title: "Two".into(), body: text("2").into() },
                ],
            )
        }
    });
    let styles = m.styles.borrow();
    let tops = styles.values().filter(|r| width(&r.border_top_width) > 0.0).count();
    let sides = styles.values().any(|r| width(&r.border_left_width) > 0.0);
    assert_eq!(tops, 1, "one divider, between the two items");
    assert!(!sides, "no card around them");
}
