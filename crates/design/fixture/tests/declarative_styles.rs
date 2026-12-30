//! A declarative component that takes `styles` and `test_id` against the
//! same component written the way idea-ui writes one: an explicit
//! `#[props(styles = …)]` struct and a body in Rust. A caller must not be
//! able to tell which it is using.
//!
//! The server writes no `test_id` (it is for Robot), so here a given id has
//! to leave the page as it was. That it reaches the node is
//! runtime-vocabulary's `tests/optional_test_id.rs`.

use runtime_core::{component, component_styles, ui, Color, Element, SlotOverride, StyleRules};

component_styles! {
    pub Pill<()> {
        slot root {
            base(_t) { padding: 4.0, background: Color("#eeeeee".into()) }
            variant tone { #[default] calm(_t) {} loud(_t) { background: Color("#ff0000".into()) } }
        }
        slot dot { base(_t) { width: 6.0, height: 6.0 } }
        slot label { base(_t) { font_size: 12.0 } }
    }
}

mod rust {
    use super::*;
    use runtime_core::props;

    #[props(styles = PillStyles)]
    #[derive(Default)]
    pub struct PillProps {
        pub label: String,
        pub tone: PillTone,
        pub dot: bool,
        #[prop(static)]
        pub test_id: Option<&'static str>,
    }

    #[component]
    pub fn Pill(props: &PillProps) -> Element {
        let styles = props.styles.clone();
        let (label, dot, test_id) = (props.label.clone(), props.dot.clone(), props.test_id);
        let root = PillStyles::root().set(props.tone.clone()).overridden(styles.root.as_ref());
        let label_style = PillStyles::label().overridden(styles.label.as_ref());
        ui! {
            view(style = root, test_id = test_id) {
                if dot { view(style = PillStyles::dot().overridden(styles.dot.as_ref())) }
                text(style = label_style) { label }
            }
        }
    }
}

mod declarative {
    use super::*;

    #[component(declarative)]
    pub fn Pill(
        label: String,
        #[prop(default = PillTone::Calm)] tone: PillTone,
        dot: bool,
        #[prop(static)] styles: PillSlotStyles,
        #[prop(static)] test_id: Option<&'static str>,
    ) -> Element {
        ui! {
            view(style = PillStyles::root().set(tone).overridden(styles.root.as_ref()), test_id = test_id) {
                if dot { view(style = PillStyles::dot().overridden(styles.dot.as_ref())) }
                text(style = PillStyles::label().overridden(styles.label.as_ref())) { label }
            }
        }
    }
}

/// The page's HTML and CSS. Both components bind the same sheets, so class
/// names are part of what has to be equal.
fn page(build: impl FnOnce() -> Element + 'static) -> (String, String) {
    let page = backend_ssr::newcore::render_path("/", build);
    (page.html, page.head_css)
}

fn wide() -> SlotOverride {
    SlotOverride::from(StyleRules { width: Some(321.0.into()), ..Default::default() })
}

fn overrides() -> PillSlotStyles {
    PillSlotStyles::default().root(wide()).dot(StyleRules { opacity: Some(0.25.into()), ..Default::default() })
}

macro_rules! same_page {
    ($what:literal, $($call:tt)*) => {{
        let rust = page(|| { use rust::*; ui! { Pill($($call)*) } });
        let declarative = page(|| { use declarative::*; ui! { Pill($($call)*) } });
        assert_eq!(declarative, rust, $what);
        declarative
    }};
}

#[test]
fn bug_4238_4239_a_declarative_component_renders_as_the_rust_one() {
    let plain = same_page!("defaults", label = "Hi", dot = true);
    let named = same_page!("a test id", label = "Hi", dot = true, test_id = Some("pill"));
    assert_eq!(named, plain, "an id is not part of the page");

    let styled = same_page!("overrides", label = "Hi", dot = true, tone = PillTone::Loud, styles = overrides());
    let all = format!("{}{}", styled.0, styled.1);
    assert!(all.contains("321px"), "the root's override is drawn: {all}");
    assert!(all.contains("0.25"), "and the dot's, from inside the `if`: {all}");
    assert!(!format!("{}{}", plain.0, plain.1).contains("321px"));
}
