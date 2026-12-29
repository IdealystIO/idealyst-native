//! `Select(leading_icon = …)` puts a glyph before the value and keeps the
//! chevron (`icon` replaces the chevron instead). Without it the trigger is
//! what it was: the value and the chevron.

use idea_ui::{install_idea_theme, light_theme, Select, SelectOption};
use runtime_core::{signal, ui, Element, IconData, FillRule, Length, StyleRules};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const GLYPH: IconData = IconData { view_box: (24, 24), paths: &["M1 1h2"], fill_rule: FillRule::NonZero, filled: false };

/// The trigger's children as `(node kind, accessibility hidden)`, and the
/// value text's style.
fn trigger(leading: Option<IconData>) -> (Vec<String>, StyleRules) {
    let h = host_mock::Harness::new();
    let styles: Rc<RefCell<HashMap<u32, StyleRules>>> = Rc::default();
    let seen = styles.clone();
    h.set_style_line(move |n, rules| {
        seen.borrow_mut().insert(n, rules.clone());
        format!("apply_style n{n}")
    });
    let tree: Element = h.world.enter(|| {
        install_idea_theme(light_theme());
        let value = signal("a".to_string());
        ui! { Select(value = value, options = vec![SelectOption::new("a", "Apple")], leading_icon = leading) }
    });
    let _realized = h.mount(tree);
    h.flush();
    let root = h.live_roots()[0];
    let mut queue = vec![root];
    let trigger = loop {
        let node = queue.pop().expect("a trigger pressable");
        if h.kind_of(node).is_some_and(|k| k.starts_with("pressable")) {
            break node;
        }
        queue.extend(h.children_of(node));
    };
    let parts = h.children_of(trigger);
    let kinds = parts
        .iter()
        .map(|n| {
            let kind = h.kind_of(*n).unwrap_or_default();
            let inner = h.children_of(*n).first().and_then(|c| h.kind_of(*c)).unwrap_or_default();
            format!("{}/{}", kind.split(' ').next().unwrap_or(""), inner.split(' ').next().unwrap_or(""))
        })
        .collect();
    let text = parts.into_iter().find(|n| h.kind_of(*n).is_some_and(|k| k.starts_with("text"))).expect("the value");
    let style = styles.borrow().get(&text).cloned().unwrap_or_default();
    (kinds, style)
}

#[test]
fn a_leading_icon_stands_before_the_value_and_keeps_the_chevron() {
    let (parts, label) = trigger(Some(GLYPH));
    assert_eq!(parts, ["view/icon", "text/", "view/icon"]);
    assert_eq!(label.flex_grow.map(|g| g.resolve()), Some(1.0), "the value stays beside the glyph");
}

#[test]
fn without_a_leading_icon_the_trigger_is_unchanged() {
    let (parts, label) = trigger(None);
    assert_eq!(parts, ["text/", "view/icon"]);
    assert_eq!(label.flex_grow, None);
    assert_ne!(label.min_width.map(|w| w.resolve()), Some(Length::Px(0.0)));
}
