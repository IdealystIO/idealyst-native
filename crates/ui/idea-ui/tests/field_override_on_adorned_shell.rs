//! Regression (LumiTask #290): an adorned `Field` draws its box on a row
//! shell and makes the input inside it flat, but an instance's `input`
//! override reached both. A shadow given to lift the field cast twice —
//! once round the shell, once round the inner input with its own radius —
//! so the field showed a box inside its box. The shell takes the override
//! whole; the inner input takes it without what paints a box.
//!
//! Also `Popover(bare = true)`: no surface of its own (no radius, shadow
//! or width floor) round the content.

use std::rc::Rc;

use idea_ui::{
    install_idea_theme, light_theme, popover_shadow, Adornment, Field, FieldSlotStyles, Popover,
};
use runtime_core::{signal, text, ui, AnchorTarget, ButtonHandle, Element, Ref, StyleRules};

const GLYPH: runtime_core::IconData = runtime_core::IconData {
    view_box: (24, 24),
    paths: &["M6 6l12 12"],
    fill_rule: runtime_core::FillRule::NonZero,
    filled: false,
};

/// Mount `build` and return the op log, each style line naming whether
/// the node casts a shadow, has a corner radius, a width floor, a fill.
fn mount(build: impl FnOnce() -> Element) -> Vec<String> {
    host_mock::pump::install_scheduler();
    let h = host_mock::Harness::new();
    h.set_style_line(|n, r| {
        format!(
            "style n{n} shadow={} radius={} floor={} fill={}",
            r.shadow.is_some(),
            r.border_top_left_radius.is_some(),
            r.min_width.is_some(),
            r.background.is_some(),
        )
    });
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        build()
    });
    h.flush();
    let _realized = h.mount(tree);
    h.flush();
    h.ops()
}

fn node_of<'a>(ops: &'a [String], kind: &str) -> &'a str {
    ops.iter()
        .find(|o| o.starts_with("create n") && o.ends_with(kind))
        .and_then(|o| o.strip_prefix("create n")?.split_whitespace().next())
        .unwrap_or_else(|| panic!("no {kind}:\n{}", ops.join("\n")))
}

fn last_style<'a>(ops: &'a [String], node: &str) -> &'a str {
    let prefix = format!("style n{node} ");
    ops.iter()
        .rev()
        .find_map(|o| o.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("n{node} never styled:\n{}", ops.join("\n")))
}

#[test]
fn regression_an_adorned_fields_override_paints_only_the_shell() {
    let ops = mount(|| {
        let value = signal(String::new());
        ui! {
            Field(
                value = value,
                on_change = Rc::new(move |v: String| value.set(v)) as Rc<dyn Fn(String)>,
                leading = Adornment::Icon(GLYPH),
                styles = FieldSlotStyles::default().input(StyleRules {
                    shadow: Some(popover_shadow()),
                    ..Default::default()
                }),
            )
        }
    });
    let shadowed: Vec<&String> = ops.iter().filter(|o| o.contains("shadow=true")).collect();
    assert_eq!(shadowed.len(), 1, "one box casts the shadow:\n{}", ops.join("\n"));
    let input = node_of(&ops, "text_input");
    assert!(
        last_style(&ops, input).contains("shadow=false"),
        "the inner input is flat:\n{}",
        ops.join("\n")
    );
}

#[test]
fn a_plain_fields_override_reaches_its_input() {
    let ops = mount(|| {
        let value = signal(String::new());
        ui! {
            Field(
                value = value,
                on_change = Rc::new(move |v: String| value.set(v)) as Rc<dyn Fn(String)>,
                styles = FieldSlotStyles::default().input(StyleRules {
                    shadow: Some(popover_shadow()),
                    ..Default::default()
                }),
            )
        }
    });
    let input = node_of(&ops, "text_input");
    assert!(last_style(&ops, input).contains("shadow=true"), "{}", ops.join("\n"));
}

#[test]
fn a_bare_popover_draws_no_surface_round_its_content() {
    let ops = mount(|| {
        let anchor: Ref<ButtonHandle> = Ref::new();
        ui! {
            view {
                button(label = "open".to_string(), bind = anchor)
                Popover(target = Some(AnchorTarget::from(anchor)), bare = true, sheet_on_phone = false) {
                    text("inside")
                }
            }
        }
    });
    for line in ops.iter().filter(|o| o.starts_with("style n")) {
        assert!(
            !line.contains("shadow=true") && !line.contains("floor=true") && !line.contains("radius=true"),
            "a bare popover drew a surface: {line}\n{}",
            ops.join("\n")
        );
    }
    assert!(ops.iter().any(|o| o.ends_with("text \"inside\"")), "{}", ops.join("\n"));

    // The same popover dressed: its surface has all three.
    let dressed = mount(|| {
        let anchor: Ref<ButtonHandle> = Ref::new();
        ui! {
            view {
                button(label = "open".to_string(), bind = anchor)
                Popover(target = Some(AnchorTarget::from(anchor)), sheet_on_phone = false) {
                    text("inside")
                }
            }
        }
    });
    assert!(
        dressed.iter().any(|o| o.contains("shadow=true radius=true floor=true")),
        "the oracle: a dressed popover's surface:\n{}",
        dressed.join("\n")
    );
}
