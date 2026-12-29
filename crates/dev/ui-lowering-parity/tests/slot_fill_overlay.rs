//! A `slot` fill under the dev overlay (spec 3868, WP-X3): an edit inside one
//! is applied in place, and an edit to the fills themselves is refused, so the
//! loop rebuilds. Either way the tree on screen is never a wrong one.

#![cfg(feature = "ui-overlay")]

use runtime_macros::{component, ui};
use runtime_vocabulary::glue::Element;
use runtime_vocabulary::overlay;
use runtime_vocabulary::slot::Slot;
use ui_lowering_parity::{mount_scene, scene_shape, Mounted};

#[component]
fn Panel(header: Slot, #[prop(static)] footer: Option<Element>, row: Slot<u32>) -> Element {
    ui! {
        view() {
            header
            header
            row.build(1)
            footer
        }
    }
}

/// The descriptor of a `ui!` body, as the dev loop reads it from source.
fn describe(body: &str) -> runtime_template::Descriptor {
    let mut ui: runtime_macros_parse::Ui = syn::parse_str(body).unwrap_or_else(|e| panic!("{body}: {e}"));
    let site = runtime_template::SiteId { package: "p".into(), file: "src/lib.rs".into(), line: 1, col: 1 };
    runtime_macros_parse::describe(site, &mut ui).unwrap()
}

/// A `ui!` body compiled, and its source. One line: `ui!` reads line breaks.
macro_rules! screen {
    ($($body:tt)*) => {{
        fn build() -> Element {
            ui! { $($body)* }
        }
        (build as fn() -> Element, stringify!($($body)*).replace('\n', " "))
    }};
}

#[test]
fn an_edit_inside_a_fill_is_shown_live() {
    let (original, before) = screen! {
        view() {
            Panel() {
                slot header { text { "head" } }
                slot row(n) { text { "row" } text { format!("{n}") } }
                slot footer { text { "foot" } }
            }
            text { "after the panel" }
        }
    };
    let (edited, after) = screen! {
        view() {
            Panel() {
                slot header { text { "HEAD" } }
                slot row(n) { text { "ROW" } text { format!("{n}") } }
                slot footer { text { "FOOT" } }
            }
            text { "AFTER the panel" }
        }
    };
    let patch = runtime_template::diff(&describe(&before), &describe(&after)).expect("an overlay patch");
    assert_eq!(patch.edits.len(), 4, "{patch:?}");

    overlay::reset();
    let mut mounted = Mounted::new(original);
    let site = mounted.site();
    let outcome = mounted.apply_live(site, &patch.edits);
    assert_eq!(outcome.refused, 0, "{outcome:?}");
    assert_eq!(scene_shape(&mounted.scene()), scene_shape(&mount_scene(edited)));

    // A later build of the site has the edit too, the slot's two builds both.
    overlay::stage_key(site, patch.edits.to_vec());
    assert_eq!(scene_shape(&mount_scene(original)), scene_shape(&mount_scene(edited)));
    overlay::reset();
}

#[test]
fn an_edit_to_the_fills_themselves_is_refused() {
    let base = r#"Panel() { slot header { text { "a" } } slot row(n) { text { "b" } } }"#;
    let changed = [
        ("renamed", r#"Panel() { slot footer { text { "a" } } slot row(n) { text { "b" } } }"#),
        ("added", r#"Panel() { slot header { text { "a" } } slot row(n) { text { "b" } } slot footer {} }"#),
        ("removed", r#"Panel() { slot header { text { "a" } } }"#),
        ("reordered", r#"Panel() { slot row(n) { text { "b" } } slot header { text { "a" } } }"#),
        ("rebound", r#"Panel() { slot header { text { "a" } } slot row(m) { text { "b" } } }"#),
        ("a node inside", r#"Panel() { slot header { text { "a" } text { "c" } } slot row(n) { text { "b" } } }"#),
        ("a child beside", r#"Panel() { slot header { text { "a" } } slot row(n) { text { "b" } } text { "c" } }"#),
        ("a fill for a prop", r#"Panel(header = x) { slot row(n) { text { "b" } } }"#),
    ];
    for (what, body) in changed {
        for (from, to) in [(base, body), (body, base)] {
            let result = runtime_template::diff(&describe(from), &describe(to));
            assert!(result.is_err(), "{what}: `{from}` -> `{to}` must rebuild, got {result:?}");
        }
    }
}
