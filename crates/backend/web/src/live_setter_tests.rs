//! Live setters in a real browser (spec 3868 §9.5, T-17): each prop is set
//! from a signal, the signal changes after mount, and the new value is read
//! back off the DOM. Run with `scripts/wasm-test-headless.sh --filter
//! live_setter -p backend-web`.

// idealyst-lint-disable-file prefer-ui-macro -- backend tests sit below `runtime-macros` (no dependency on it), so trees are built with the glue builders

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{realize, Element, Registry};
use runtime_shared::primitives::icon::IconData;
use runtime_shared::primitives::link::LinkTarget;
use runtime_shared::primitives::portal::ViewportPlacement;
use runtime_vocabulary::builders::{
    activity_indicator, button, link, overlay, pressable, scroll_view, slider, text, text_area, view,
    virtualizer,
};
use runtime_world::{signal, Signal, World};
use wasm_bindgen_test::*;

use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

const ICON: IconData = IconData {
    view_box: (24, 24),
    paths: &["M4 4h16v16H4z"],
    fill_rule: runtime_shared::primitives::icon::FillRule::NonZero,
    filled: false,
};

/// Mount `build`'s tree with a `false` signal, set it, flush, and hand
/// `check` the root element before and after.
fn flip(build: impl FnOnce(Signal<bool>) -> Element, check: impl Fn(&web_glue::dom::Element, bool)) {
    let document = web_glue::dom::window().unwrap().document().unwrap();
    if let Some(prior) = document.get_element_by_id("app") {
        prior.remove();
    }
    let app = document.create_element("div").unwrap();
    app.set_id("app");
    document.body().unwrap().append_child(&app).unwrap();
    crate::scheduler::install_scheduler();
    let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
    crate::install_global_self(&backend);
    let mut registry: Registry<WebBackend> = Registry::new();
    runtime_vocabulary::register_builtins(&mut registry);
    let registry = Rc::new(registry);
    let world = World::new();
    let (on, realized) = world.enter(|| {
        let on = signal(false);
        (on, realize(&backend, &registry, build(on)))
    });
    let root: web_glue::dom::Element =
        web_glue::JsCast::unchecked_into(realized.collect_nodes().pop().expect("one root"));
    app.append_child(&root).unwrap();
    check(&root, false);
    on.set(true);
    world.flush();
    check(&root, true);
    drop(realized);
    drop(world);
}

fn attr(el: &web_glue::dom::Element, name: &str) -> Option<String> {
    el.get_attribute(name)
}

#[wasm_bindgen_test]
fn live_setter_view_preserves_focus() {
    flip(
        |on| view().preserves_focus(move || on.get()).build(),
        |el, on| assert_eq!(attr(el, "data-iy-preserves-focus").is_some(), on),
    );
}

#[wasm_bindgen_test]
fn live_setter_pressable_activation() {
    use runtime_shared::PressActivation;
    flip(
        |on| {
            pressable(|| {})
                .activation(move || if on.get() { PressActivation::Down } else { PressActivation::Release })
                .build()
        },
        |el, on| assert_eq!(attr(el, "data-iy-press-down").is_some(), on),
    );
}

#[wasm_bindgen_test]
fn live_setter_text_selectable() {
    flip(
        |on| text().content("x").selectable(move || on.get()).build(),
        |el, on| {
            let style = attr(el, "style").unwrap_or_default();
            assert_eq!(style.contains("user-select"), on, "{style}");
        },
    );
}

#[wasm_bindgen_test]
fn live_setter_slider_range_and_step() {
    flip(
        |on| {
            slider()
                .range(0.0, move || if on.get() { 40.0 } else { 1.0 })
                .step(move || if on.get() { 10.0 } else { 0.5 })
                .build()
        },
        |el, on| {
            assert_eq!(attr(el, "max").as_deref(), Some(if on { "40" } else { "1" }));
            assert_eq!(attr(el, "step").as_deref(), Some(if on { "10" } else { "0.5" }));
        },
    );
}

#[wasm_bindgen_test]
fn live_setter_link_target() {
    flip(
        |on| {
            link()
                .url("/next")
                .on_activate(|| {})
                .target(move || if on.get() { LinkTarget::NewTab } else { LinkTarget::SameWindow })
                .build()
        },
        |el, on| assert_eq!(attr(el, "target").as_deref() == Some("_blank"), on),
    );
}

#[wasm_bindgen_test]
fn live_setter_text_area_placeholder_wrap_and_rows() {
    flip(
        |on| {
            text_area()
                .placeholder(move || if on.get() { "after".to_string() } else { "before".to_string() })
                .wrap(move || !on.get())
                .min_rows(move || if on.get() { 4 } else { 2 })
                .build()
        },
        |el, on| {
            assert_eq!(attr(el, "placeholder").as_deref(), Some(if on { "after" } else { "before" }));
            assert_eq!(attr(el, "wrap").as_deref() == Some("off"), on);
            assert_eq!(attr(el, "data-min-rows").as_deref(), Some(if on { "4" } else { "2" }));
        },
    );
}

#[wasm_bindgen_test]
fn live_setter_button_icons() {
    flip(
        |on| {
            button()
                .label("Save")
                .leading_icon(move || ICON)
                .trailing_icon(move || {
                    let _ = on.get();
                    ICON
                })
                .build()
        },
        |el, _| {
            assert_eq!(el.query_selector_all("svg").unwrap().length(), 2);
            assert_eq!(el.text_content().as_deref(), Some("Save"));
        },
    );
}

/// A live label on a button with icons is written to the label `<span>`;
/// writing the button's text removed the icons (#3982).
#[wasm_bindgen_test]
fn live_setter_button_label_keeps_icons() {
    flip(
        |on| {
            button()
                .label(move || if on.get() { "Done".to_string() } else { "Save".to_string() })
                .leading_icon(ICON)
                .build()
        },
        |el, after| {
            assert_eq!(el.query_selector_all("svg").unwrap().length(), 1);
            assert_eq!(el.text_content().as_deref(), Some(if after { "Done" } else { "Save" }));
        },
    );
}

#[wasm_bindgen_test]
fn live_setter_activity_indicator_color() {
    flip(
        |on| {
            activity_indicator()
                .color(move || runtime_shared::Color(if on.get() { "#ff0000" } else { "#0000ff" }.into()))
                .build()
        },
        |el, on| {
            let style = attr(el, "style").unwrap_or_default();
            let want = if on { "rgb(255, 0, 0)" } else { "#0000ff" };
            assert!(style.contains(want) || style.contains(if on { "#ff0000" } else { "rgb(0, 0, 255)" }), "{style}");
        },
    );
}

#[wasm_bindgen_test]
fn live_setter_overlay_placement() {
    let before = Rc::new(RefCell::new(String::new()));
    flip(
        |on| {
            overlay()
                .placement(move || if on.get() { ViewportPlacement::Bottom } else { ViewportPlacement::Center })
                .build()
        },
        move |_, on| {
            // The portal root is mounted on `<body>`, outside the app root;
            // the newest one is this overlay's.
            let portals = web_glue::dom::window()
                .unwrap()
                .document()
                .unwrap()
                .query_selector_all("[data-portal-id]")
                .unwrap();
            let portal: web_glue::dom::Element = web_glue::JsCast::unchecked_into(
                portals.item(portals.length() - 1).expect("the overlay mounted a portal"),
            );
            let style = attr(&portal, "style").unwrap_or_default();
            if on {
                assert_ne!(style, *before.borrow(), "the portal moved");
            } else {
                *before.borrow_mut() = style;
            }
        },
    );
}

#[wasm_bindgen_test]
fn live_setter_scroll_end_threshold() {
    use web_glue::{JsCast, JsValue};
    flip(
        |on| {
            scroll_view()
                .on_end_reached(|| {})
                .end_reached_threshold(move || if on.get() { 90.0 } else { 10.0 })
                .build()
        },
        |el, on| {
            // The create call carries the first value; the live one rides
            // the element for the observer to read.
            let live = web_glue::js::Reflect::get(el.unchecked_ref::<JsValue>(), &JsValue::from_str("__iyEndThreshold"))
                .ok()
                .and_then(|v| v.as_f64());
            assert_eq!(live, on.then_some(90.0));
        },
    );
}

async fn sleep_ms(ms: i32) {
    let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
        web_glue::dom::window()
            .unwrap()
            .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms)
            .unwrap();
    });
    let _ = web_glue::JsFuture::new(&promise).await;
}

/// Two lanes put rows 0 and 1 side by side; one stacks them.
#[wasm_bindgen_test]
async fn live_setter_virtualizer_lanes() {
    use runtime_shared::primitives::virtualizer::{ItemSize, Lanes};
    use web_glue::JsCast;
    let document = web_glue::dom::window().unwrap().document().unwrap();
    if let Some(prior) = document.get_element_by_id("app") {
        prior.remove();
    }
    let app = document.create_element("div").unwrap();
    app.set_id("app");
    document.body().unwrap().append_child(&app).unwrap();
    crate::scheduler::install_scheduler();
    let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
    crate::install_global_self(&backend);
    let mut registry: Registry<WebBackend> = Registry::new();
    runtime_vocabulary::register_builtins(&mut registry);
    let registry = Rc::new(registry);
    let world = World::new();
    let sheet = Rc::new(runtime_shared::StyleSheet::r#static(runtime_shared::StyleRules {
        width: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(300.0))),
        height: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(120.0))),
        ..Default::default()
    }));
    let (two, realized) = world.enter(|| {
        let two = signal(false);
        let tree = virtualizer(
            || 4usize,
            |i| i as u64,
            ItemSize::Known(Rc::new(|_| 20.0)),
            |i| text().content(format!("row-{i}")).build(),
        )
        .lanes(move || Lanes::Fixed(if two.get() { 2 } else { 1 }))
        .style(sheet)
        .build();
        (two, realize(&backend, &registry, tree))
    });
    let root: web_glue::dom::Element = realized.collect_nodes().pop().expect("one root").unchecked_into();
    app.append_child(&root).unwrap();
    let top_of = |row: &str| -> f64 {
        let all = root.query_selector_all("span").unwrap();
        for i in 0..all.length() {
            let el: web_glue::dom::Element = all.item(i).unwrap().unchecked_into();
            if el.text_content().as_deref() == Some(row) {
                return el.get_bounding_client_rect().top();
            }
        }
        panic!("{row} is not mounted")
    };
    sleep_ms(50).await;
    assert!(top_of("row-1") > top_of("row-0"), "one lane stacks rows");
    two.set(true);
    world.flush();
    sleep_ms(50).await;
    assert_eq!(top_of("row-1"), top_of("row-0"), "two lanes place them side by side");
    drop(realized);
    drop(world);
    sleep_ms(20).await;
}
