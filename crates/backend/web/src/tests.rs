//! Browser-side unit tests for `WebBackend`.
//!
//! Test functions use `#[wasm_bindgen_test]` instead of plain
//! `#[test]`; the `wasm_bindgen_test_configure!` line below
//! switches the runner into browser mode so `web_glue::dom::Node` and
//! friends work.
//!
//! Inline rather than a `tests/` directory because the tests need
//! `pub(crate)` access to `WebBackend::node_id`.
//!
//! ## Running locally
//!
//! From the repo root, with a chromedriver that matches the installed
//! Chrome:
//!
//! ```sh
//! CHROMEDRIVER=/path/to/chromedriver \
//!   cargo test -p backend-web --target wasm32-unknown-unknown --release
//! ```
//!
//! The workspace's wasm32 test runner (`scripts/wasm-glue-test-runner.sh`,
//! configured in `.cargo/config.toml`) wraps `wasm-bindgen-test-runner`:
//! backend-web's bindings are web-glue, whose JS rides inside the test
//! binary, and the wrapper extracts it into the `__idealyst_glue.js` the
//! test page imports. `wasm-pack test` sets its own runner and bypasses
//! the wrapper, so the tests cannot load under it. Tests don't run as part
//! of plain `cargo test` because `backend-web` only compiles for
//! `wasm32-unknown-unknown`.
//!
//! Without `CHROMEDRIVER` the runner takes the first driver on `PATH`, on
//! macOS Safari's, where the Chrome-only tests fail (see the crate README).

use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

use crate::WebBackend;
use web_glue::JsCast;

/// Set up a `#app` element in the document so `WebBackend::new`
/// can find a mount point. Idempotent — drops any prior `#app` and
/// re-creates it so tests don't bleed state.
pub(crate) fn install_mount() {
    let doc = web_glue::dom::window().expect("window").document().expect("document");
    if let Some(existing) = doc.get_element_by_id("app") {
        existing.remove();
    }
    let div = doc.create_element("div").expect("create div");
    div.set_id("app");
    doc.body()
        .expect("body")
        .append_child(&div)
        .expect("append #app to body");
}

/// Collect the page's garbage and let the finalizers run, so a closure
/// count read next is not moved by a collection that lands mid-test.
///
/// Every test in this binary shares one page and one closure registry. An
/// element-lifetime listener (`glue_dom::listen_for_element_lifetime`) is
/// unregistered by the runtime's `FinalizationRegistry` once JS collects
/// its function, and earlier tests leave elements that were dropped
/// without `release_subtree`. Their closures stay counted until a
/// collection, which V8 starts when allocation calls for one, and the
/// finalizers run a task later. A leak test that read
/// `Closure::live_count()` as its baseline and then allocated (realized
/// screens) saw those earlier closures leave between its two reads, and
/// failed in a full run but not alone. Call this BEFORE taking the
/// baseline only: collecting again before the last read would also take
/// any closure the test's own release failed to free, which is the leak
/// the test exists to catch.
///
/// Needs `window.gc` (`webdriver.json` starts Chrome with
/// `--js-flags=--expose-gc`); without it this panics rather than leaving
/// the count to chance. A test that calls it skips in WebKit first
/// ([`skip_in_webkit`] with [`NEEDS_WINDOW_GC`]): Safari has no `gc`.
pub(crate) async fn collect_earlier_garbage() {
    let collect = web_glue::js::Function::new_no_args(
        "if (typeof gc !== 'function') throw new Error('window.gc is missing: run Chrome with --js-flags=--expose-gc (webdriver.json)');\
         const turn = () => new Promise(r => setTimeout(r, 0));\
         return (async () => { await turn(); gc(); await turn(); gc(); await turn(); })();",
    );
    let promise: web_glue::js::Promise =
        collect.call0(&web_glue::JsValue::NULL).expect("window.gc").unchecked_into();
    web_glue::JsFuture::new(&promise).await.expect("garbage collected");
}

/// Whether the test page runs in WebKit (Safari, through safaridriver).
/// Chrome's user agent also names AppleWebKit and Safari, so it is told
/// apart by naming Chrome.
pub(crate) fn in_webkit() -> bool {
    let ua = web_glue::js::Function::new_no_args("return navigator.userAgent;")
        .call0(&web_glue::JsValue::UNDEFINED)
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    ua.contains("AppleWebKit") && !ua.contains("Chrome") && !ua.contains("Chromium")
}

/// Skip a test whose MECHANISM only Chrome has, when it runs in WebKit:
/// `true` means return now. The suite runs in Chrome (see the crate
/// README); this keeps a Safari run (the runner's fallback driver on
/// macOS) to the tests that can mean something there. Only WebKit skips:
/// a Chrome started without what the test needs (no `--expose-gc`) still
/// fails, naming the cause. wasm-bindgen-test has no runtime skip, so the
/// test reports `ok`; the warning names what was skipped and why.
pub(crate) fn skip_in_webkit(why: &str) -> bool {
    if !in_webkit() {
        return false;
    }
    let _ = web_glue::js::Function::new_with_args("m", "console.warn(m);")
        .call1(&web_glue::JsValue::UNDEFINED, &web_glue::JsValue::from_str(&format!("skipped in WebKit: {why}")));
    true
}

/// Why the garbage-collection tests skip in WebKit: Safari has no
/// `window.gc` and safaridriver no flag to expose one, and without a
/// collection the count these tests read moves under them.
pub(crate) const NEEDS_WINDOW_GC: &str =
    "collects garbage through window.gc, which only Chrome exposes (--js-flags=--expose-gc)";

/// REGRESSION TEST (#3265): the backend-web leak tests
/// (`regression_released_subtree_frees_its_element_handles_and_listeners`,
/// `regression_leaving_a_virtualized_table_screen_frees_its_cells`) passed
/// alone and failed in the full run, with FEWER closures at the end than
/// at the start: listener closures of elements earlier tests dropped were
/// still counted at the baseline, and a collection during the test freed
/// them. `collect_earlier_garbage` must take exactly those out before a
/// baseline is read.
#[wasm_bindgen_test]
async fn regression_collect_earlier_garbage_frees_dropped_elements_listeners() {
    use web_glue::Closure;
    if skip_in_webkit(NEEDS_WINDOW_GC) {
        return;
    }
    collect_earlier_garbage().await;
    let before = Closure::live_count();
    {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        for _ in 0..8 {
            let el = doc.create_element("div").unwrap();
            crate::glue_dom::listen_for_element_lifetime(&el, "click", Default::default(), |_| {});
        }
    }
    assert_eq!(Closure::live_count(), before + 8, "a dropped element's listener stays counted until a collection");
    collect_earlier_garbage().await;
    assert_eq!(Closure::live_count(), before, "the collection took every dropped element's listener out of the count");
}

// ---------------------------------------------------------------------------
// node_id invariant — the regression test for the gradient-animation bug.
// ---------------------------------------------------------------------------

/// REGRESSION TEST.
///
/// Two `web_glue::dom::Node` wrappers around the same JS DOM object must
/// resolve to the same `node_id`. Previously, `node_id` keyed off
/// the Rust wrapper's address (`*const Node`), so the same DOM
/// element could end up with multiple ids if the framework
/// constructed multiple wrappers (e.g. one via `apply_style` and
/// another via `Ref<ViewHandle>`'s `Rc<dyn Any>` round-trip). That
/// silently broke per-node state because writes via wrapper A
/// stamped state under id 1, but reads via wrapper B looked under
/// id 2.
///
/// Today's `node_id` resolves via a JS-side `WeakMap<Node, u32>`
/// (see `runtime/js/node_ids.js`), so the JS object's identity is
/// what determines the id. This test pins the invariant down.
#[wasm_bindgen_test]
fn node_id_is_stable_across_distinct_rust_wrappers_for_same_dom_node() {
    install_mount();
    let mut backend = WebBackend::new("#app");

    // Build an element directly so we can construct multiple
    // wrappers around the same JS object below.
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let element = doc.create_element("div").expect("create element");

    // Two SEPARATE Rust wrappers around the SAME JS object. Each
    // `.clone().into()` produces a fresh `web_glue::dom::Node` wrapper —
    // different Rust stack addresses, same underlying JS Element.
    let wrapper_a: web_glue::dom::Node = element.clone().unchecked_into();
    let wrapper_b: web_glue::dom::Node = element.clone().unchecked_into();
    let wrapper_c: web_glue::dom::Node = element.unchecked_into();

    // Sanity: the wrapper addresses really are different in Rust.
    // If they ever happened to coincide, the test wouldn't be
    // exercising the WeakMap fallback path it's designed to test.
    let pa = &wrapper_a as *const web_glue::dom::Node;
    let pb = &wrapper_b as *const web_glue::dom::Node;
    let pc = &wrapper_c as *const web_glue::dom::Node;
    assert_ne!(pa, pb, "wrappers should occupy different Rust addresses");
    assert_ne!(pa, pc);
    assert_ne!(pb, pc);

    let id_a = backend.node_id(&wrapper_a);
    let id_b = backend.node_id(&wrapper_b);
    let id_c = backend.node_id(&wrapper_c);

    assert_eq!(
        id_a, id_b,
        "wrapper_a and wrapper_b reference the same JS object — node_id must match",
    );
    assert_eq!(
        id_b, id_c,
        "wrapper_c also references the same JS object — node_id must match",
    );
}

/// Repeat lookup: calling `node_id` twice with the SAME wrapper
/// must return the same id. (Trivially true with the WeakMap
/// design, but worth pinning down — a future "fast cache" path
/// that returned a stale id on cache collision would fail here
/// before it could ship.)
#[wasm_bindgen_test]
fn node_id_cache_returns_same_id_for_same_wrapper() {
    install_mount();
    let mut backend = WebBackend::new("#app");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let wrapper: web_glue::dom::Node = doc.create_element("div").unwrap().unchecked_into();

    let id_first = backend.node_id(&wrapper);
    let id_second = backend.node_id(&wrapper);
    assert_eq!(
        id_first, id_second,
        "second node_id call with the same wrapper must return the cached id",
    );
}

/// Distinct DOM elements must get distinct ids. The WeakMap is
/// keyed by JS object identity, so different elements always get
/// different `next++` allocations.
#[wasm_bindgen_test]
fn node_id_returns_distinct_ids_for_distinct_dom_elements() {
    install_mount();
    let mut backend = WebBackend::new("#app");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let n1: web_glue::dom::Node = doc.create_element("div").unwrap().unchecked_into();
    let n2: web_glue::dom::Node = doc.create_element("div").unwrap().unchecked_into();
    let n3: web_glue::dom::Node = doc.create_element("span").unwrap().unchecked_into();

    let id1 = backend.node_id(&n1);
    let id2 = backend.node_id(&n2);
    let id3 = backend.node_id(&n3);
    assert_ne!(id1, id2, "distinct elements must get distinct ids");
    assert_ne!(id1, id3);
    assert_ne!(id2, id3);
}

/// Text nodes don't carry attributes, but they DO go through
/// `node_id` for some style-path internals. Verify the WeakMap
/// path handles them — `WeakMap` accepts any object key, including
/// Text nodes, so a Text node should get a stable id like an
/// Element does. This is the case the previous "stamp a
/// data-attribute" implementation explicitly couldn't handle (Text
/// nodes don't have `setAttribute`).
#[wasm_bindgen_test]
fn node_id_handles_text_nodes_via_weakmap() {
    install_mount();
    let mut backend = WebBackend::new("#app");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let text = doc.create_text_node("hello");
    let wrapper_a: web_glue::dom::Node = text.clone().unchecked_into();
    let wrapper_b: web_glue::dom::Node = text.unchecked_into();

    let id_a = backend.node_id(&wrapper_a);
    let id_b = backend.node_id(&wrapper_b);
    assert_eq!(
        id_a, id_b,
        "Text nodes must resolve to a stable id via the WeakMap, even though they can't carry a data-* attribute",
    );
}

/// REGRESSION — ADDRESS-REUSE RESISTANCE.
///
/// The bug the prior pointer-keyed cache shipped wasn't just
/// "two wrappers, same element, different ids" — it was also
/// "Rust allocator recycles a freed wrapper's address for a
/// fresh wrapper of a DIFFERENT element; cache hit returns the
/// old element's id for the new element." That second mode is
/// nastier because per-node state stamped under id N suddenly
/// looks correct from the cache's perspective but belongs to a
/// stale DOM element.
///
/// This test exercises a tight create-wrapper / call-node_id /
/// drop-wrapper loop. The Rust allocator very likely reuses
/// freed addresses across iterations. With the old cache, that
/// would surface as duplicate ids in the output (different DOM
/// elements but same cached pointer address). With the WeakMap-
/// only design, each DOM element gets its own id regardless of
/// wrapper allocation order.
///
/// The assertion is "all returned ids are unique" — fails if
/// any two distinct DOM elements got the same id.
#[wasm_bindgen_test]
fn node_id_unique_across_many_create_drop_cycles() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let body = doc.body().expect("body");

    const N: usize = 100;
    let mut ids: Vec<u32> = Vec::with_capacity(N);
    // Hold strong references to elements so the JS objects stay
    // alive across iterations — otherwise GC could collect them
    // mid-loop and the WeakMap entries would clear, making the
    // address-collision test meaningless.
    let mut keepalive: Vec<web_glue::dom::Element> = Vec::with_capacity(N);
    for _ in 0..N {
        let element = doc.create_element("div").unwrap();
        let wrapper: web_glue::dom::Node = element.clone().unchecked_into();
        ids.push(backend.node_id(&wrapper));
        keepalive.push(element);
        // wrapper drops here; its address is available for reuse.
    }

    // All distinct elements → all distinct ids.
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        N,
        "node_id returned duplicates across {} distinct DOM elements (means a stale cache returned a prior element's id); raw ids: {:?}",
        N,
        ids,
    );

    // Hold the keepalive Vec to the end so elements survive
    // any intermediate GC sweep.
    drop(keepalive);
    let _ = body;
}

// ---------------------------------------------------------------------------
// Gradient snapshot fires from BOTH apply paths
// ---------------------------------------------------------------------------

/// `apply_style` (path used when `StyleOps::handles_states_natively`
/// is `false`, or as the no-overlays branch of
/// `apply_styled_states`) snapshots the gradient shape onto the
/// node's animation state so per-frame
/// `set_animated_color(GradientStopColor)` writes can rebuild
/// `background-image` without re-walking the stylesheet.
#[wasm_bindgen_test]
fn apply_style_snapshots_gradient_shape_for_animation() {
    use runtime_shared::{Color, Gradient, GradientKind, GradientStop, StyleRules};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let element = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&element).unwrap();
    let node: web_glue::dom::Node = element.unchecked_into();

    let rules = Rc::new(StyleRules {
        background_gradient: Some(Gradient {
            kind: GradientKind::Linear { angle_deg: 45.0 },
            stops: vec![
                GradientStop { offset: 0.0, color: Color("#000".into()).into() },
                GradientStop { offset: 1.0, color: Color("#fff".into()).into() },
            ],
        }),
        ..Default::default()
    });

    // Look up the id BEFORE apply so we know what to check.
    let id = backend.node_id(&node);

    backend.apply_style_impl(&node, &rules);

    let snapshot = backend
        .animated_states
        .get(&id)
        .expect("apply_style must populate animated_states for the node");
    assert!(
        snapshot.gradient_shape.is_some(),
        "apply_style must snapshot gradient_shape so per-frame GradientStopColor writes work",
    );
    assert_eq!(snapshot.gradient_stops.len(), 2, "both stops must be snapshotted");
}

/// `apply_styled_states` MUST also snapshot the gradient — this is
/// the path web uses by default (`handles_states_natively = true`).
/// The earlier bug had `impl_apply_style` priming the gradient
/// snapshot but `impl_apply_styled_states` not, so on web the
/// snapshot was always `None` and every `GradientStopColor` write
/// hit the early-return — the entire welcome-vignette pulse went
/// dark. This test pins the snapshot down on both paths so future
/// drift between the two functions fails CI here, not visually in
/// the welcome example.
#[wasm_bindgen_test]
fn apply_styled_states_snapshots_gradient_shape_for_animation() {
    use runtime_shared::{Color, Gradient, GradientKind, GradientStop, StyleRules};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let element = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&element).unwrap();
    let node: web_glue::dom::Node = element.unchecked_into();

    let base = Rc::new(StyleRules {
        background_gradient: Some(Gradient {
            kind: GradientKind::Radial {
                center: (0.5, 0.5),
                radius: 1.0,
                extent: runtime_shared::RadialExtent::FarthestCorner,
            },
            stops: vec![
                GradientStop { offset: 0.0, color: Color("#fff".into()).into() },
                GradientStop { offset: 1.0, color: Color("#000".into()).into() },
            ],
        }),
        ..Default::default()
    });

    let id = backend.node_id(&node);

    // `apply_styled_states` with an empty overlay list — same
    // shape the framework uses when `handles_states_natively`
    // returns true but the node has no per-state styling.
    backend.apply_styled_states_impl(&node, &base, &[]);

    let snapshot = backend
        .animated_states
        .get(&id)
        .expect("apply_styled_states must populate animated_states for the node");
    assert!(
        snapshot.gradient_shape.is_some(),
        "apply_styled_states must snapshot gradient_shape — drift between the two apply \
         paths is what broke the welcome vignette before. Don't let it drift again.",
    );
    // Verify the extent round-tripped through the snapshot.
    match snapshot.gradient_shape.as_ref().unwrap().kind {
        crate::animated::GradientShapeKind::Radial { extent, .. } => {
            assert_eq!(extent, runtime_shared::RadialExtent::FarthestCorner);
        }
        other => panic!("expected Radial in snapshot, got {:?}", other),
    }
}

/// `apply_styled_variants` must emit a node's `breakpoint` overlays as
/// `@media (min-width: …)` rules scoped to its base class — the
/// SSR-critical behavior: the responsive layout lives in the stylesheet
/// (browser-evaluated), so the static first paint is already correct
/// with no JS. Asserts the inserted CSSOM carries the media query and
/// the overlay's resolved properties.
///
/// Runs under `wasm-bindgen-test` in a headless browser (it needs a
/// live CSSOM stylesheet); it is not exercised by `cargo test` on the
/// host.
#[wasm_bindgen_test]
fn apply_styled_variants_emits_media_rule_for_breakpoint_overlay() {
    use runtime_shared::{Breakpoint, Length, StyleRules, Tokenized};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let element = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&element).unwrap();
    let node: web_glue::dom::Node = element.unchecked_into();

    let base = Rc::new(StyleRules {
        width: Some(Tokenized::Literal(Length::Px(100.0))),
        ..Default::default()
    });
    // Resolved md overlay (base merged with the bp overlay), as the
    // style engine hands it over.
    let md_overlay = Rc::new(StyleRules {
        width: Some(Tokenized::Literal(Length::Px(500.0))),
        ..Default::default()
    });
    let bp_overlays = vec![(Breakpoint::Md, md_overlay)];

    backend.apply_styled_variants_impl(&node, &base, &[], &bp_overlays, &[]);

    // Read back every rule the backend inserted into its stylesheet.
    let sheet = backend.sheet();
    let rules = sheet.css_rules().expect("css_rules");
    let mut all = String::new();
    for i in 0..rules.length() {
        if let Some(r) = rules.get(i) {
            all.push_str(&r.css_text());
            all.push('\n');
        }
    }

    assert!(
        all.contains("min-width: 768px"),
        "apply_styled_variants must emit an @media (min-width: 768px) rule for the md \
         breakpoint overlay; stylesheet was:\n{all}",
    );
    assert!(
        all.contains("width: 500px"),
        "the md overlay's resolved properties must live inside the media rule; \
         stylesheet was:\n{all}",
    );
}

/// CrewForge want_c5b3c05a, in the browser: each overlay rule holds only
/// what its own layer sets. A hovered chip at 1440px lost its
/// `breakpoint sm { min_height: 0 }` because the `.cls:hover` rule
/// (specificity (0,2,0)) re-declared the base `min-height: 44px`. The
/// cascade is proven by `css`'s `regression_state_overlay_erases_breakpoint_arm`
/// (a headless browser can't be put into `:hover`); this pins what the LIVE
/// stylesheet actually holds, including the `:where()` column-pin companion
/// a flex-promoting `@media` layer gets — CSSOM drops a rule it can't
/// parse, so the companion must survive `insertRule`.
#[wasm_bindgen_test]
fn regression_state_overlay_erases_breakpoint_arm_live_sheet() {
    use runtime_shared::{Breakpoint, Length, StateBits, StyleRules, Tokenized};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let element = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&element).unwrap();
    let node: web_glue::dom::Node = element.unchecked_into();

    let base = Rc::new(StyleRules { min_height: Some(Tokenized::Literal(Length::Px(44.0))), ..Default::default() });
    // Layer shares, as the vocabulary builds them.
    let hovered = Rc::new(StyleRules { opacity: Some(Tokenized::Literal(0.5)), ..Default::default() });
    let sm = Rc::new(StyleRules {
        min_height: Some(Tokenized::Literal(Length::Px(0.0))),
        gap: Some(Tokenized::Literal(Length::Px(4.0))),
        ..Default::default()
    });
    backend.apply_styled_variants_impl(&node, &base, &[(StateBits::HOVERED, hovered)], &[(Breakpoint::Sm, sm)], &[]);
    let id = backend.node_id(&node);
    let class = backend.dynamic.get(&id).expect("node holds a dynamic slot").shared.class_name.clone();

    let rules = backend.sheet().css_rules().expect("css_rules");
    let texts: Vec<String> = (0..rules.length()).filter_map(|i| rules.get(i)).map(|r| r.css_text()).collect();
    let hover = texts.iter().find(|t| t.contains(&format!(".{class}:hover"))).expect("hover rule");
    assert!(hover.contains("opacity"), "{hover}");
    assert!(!hover.contains("min-height"), "the hover rule must not re-declare the base min-height: {hover}");
    assert!(
        texts.iter().any(|t| t.starts_with("@media") && t.contains(&format!(":where(.{class})")) && t.contains("flex-direction: column")),
        "the flex-promoting sm layer's column pin must be in the live sheet: {texts:#?}"
    );
}

/// #3860, in the browser: `breakpoint sm { display: None }` then
/// `breakpoint md { gap }`. Native merges the layers and keeps the node
/// hidden at md and up; web used to put the md layer's inferred
/// `display: flex` in its own `@media` rule, later than the hide, so the
/// node showed again. The computed style is the real cascade.
#[wasm_bindgen_test]
fn regression_higher_layer_gap_reshows_hidden_node_3860() {
    use runtime_shared::{Breakpoint, DisplayKind, Length, StyleRules, Tokenized};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let win = web_glue::dom::window().unwrap();
    let md_min = runtime_shared::breakpoints().min_width(Breakpoint::Md).unwrap();
    let width = win.inner_width().unwrap().as_f64().unwrap() as f32;
    assert!(width >= md_min, "the test window ({width}px) must be at md or wider for both layers to match");

    let doc = win.document().unwrap();
    let element = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&element).unwrap();
    let node: web_glue::dom::Node = element.clone().unchecked_into();

    let base = Rc::new(StyleRules { padding_top: Some(Tokenized::Literal(Length::Px(4.0))), ..Default::default() });
    let hide = Rc::new(StyleRules { display: Some(DisplayKind::None), ..Default::default() });
    let gap = Rc::new(StyleRules { gap: Some(Tokenized::Literal(Length::Px(8.0))), ..Default::default() });
    backend.apply_styled_variants_impl(&node, &base, &[], &[(Breakpoint::Sm, hide), (Breakpoint::Md, gap)], &[]);

    let cs = win.get_computed_style(&element).unwrap().unwrap();
    assert_eq!(cs.get_property_value("display").unwrap(), "none", "a gap-only md layer must not re-show the node");
    assert_eq!(cs.get_property_value("row-gap").unwrap(), "8px", "the md layer still applies");
}

/// `apply_styled_variants` emits an `@container (min-width: …)` rule per
/// container overlay, and `mark_container` sets `container-type: inline-size`
/// on the containment node — the web realization of `container (min_width: N)`.
///
/// Runs under `wasm-bindgen-test` in a headless browser (needs a live
/// CSSOM stylesheet + a real element style object).
#[wasm_bindgen_test]
fn apply_styled_variants_emits_container_query_rule() {
    use runtime_shared::{Length, StyleRules, Tokenized};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let container = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&container).unwrap();
    let container_node: web_glue::dom::Node = container.clone().unchecked_into();
    let element = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&element).unwrap();
    let node: web_glue::dom::Node = element.unchecked_into();

    backend.mark_container_impl(&container_node);

    let base = Rc::new(StyleRules {
        width: Some(Tokenized::Literal(Length::Px(100.0))),
        ..Default::default()
    });
    let overlay = Rc::new(StyleRules {
        width: Some(Tokenized::Literal(Length::Px(500.0))),
        ..Default::default()
    });
    backend.apply_styled_variants_impl(&node, &base, &[], &[], &[(400.0, overlay)]);

    let sheet = backend.sheet();
    let rules = sheet.css_rules().expect("css_rules");
    let mut all = String::new();
    for i in 0..rules.length() {
        if let Some(r) = rules.get(i) {
            all.push_str(&r.css_text());
            all.push('\n');
        }
    }

    assert!(
        all.contains("min-width: 400px"),
        "must emit an @container (min-width: 400px) rule; stylesheet was:\n{all}",
    );
    assert!(
        all.contains("width: 500px"),
        "the container overlay's resolved properties must live inside the @container rule; \
         stylesheet was:\n{all}",
    );
    // The containment context carries `container-type: inline-size` as an
    // inline style (survives the className replace `queue_class_apply` does).
    let style_attr = container.get_attribute("style").unwrap_or_default();
    assert!(
        style_attr.contains("container-type") && style_attr.contains("inline-size"),
        "mark_container must set container-type: inline-size inline; got style=\"{style_attr}\"",
    );
}

/// REGRESSION TEST.
///
/// Re-applying the scrollbar theme must not corrupt the absolute rule
/// indices that `pregen` / `dynamic` / `free_rule_indices` track.
///
/// `impl_set_scrollbar_theme` used to drop its prior rules with a raw
/// CSSOM `deleteRule`, which physically removes the rule and renumbers
/// every *later* rule's index down by one. The backend addresses every
/// rule by absolute index and never renumbered those trackers, so once
/// any class rule had been appended AFTER the scrollbar rules, a
/// scrollbar re-apply (which fires on every theme re-target — i.e. every
/// light/dark toggle) left every later index stale. The next
/// unregister/recycle then operated on the WRONG physical rule: it freed
/// a slot that no longer held the class it thought, leaving a still-live
/// class's rule behind while a recycle overwrote an unrelated rule. On a
/// real page that surfaced as shared CSS classes vanishing from the sheet
/// under repeated theme toggles, collapsing flex containers (segmented
/// controls, the toolbar) to default block flow.
///
/// The fix routes scrollbar rule removal through the index-stable
/// free-slot recycler (`self.delete_rule` + `self.insert_rule_raw`), the
/// same path every other rule uses, so no absolute index ever shifts.
#[wasm_bindgen_test]
fn scrollbar_reapply_preserves_other_rule_indices() {
    use runtime_shared::{Color, Length, StyleRules, Tokenized};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");

    let thumb = Tokenized::Literal(Color::from("#888888"));
    let track = Tokenized::Literal(Color::from("#222222"));

    // Scrollbar rules go in FIRST, so the class rules below land at
    // higher indices — exactly the arrangement a real deleteRule would
    // renumber out from under the trackers.
    backend.set_scrollbar_theme_impl(&thumb, &track);

    // Three classes with distinctive bodies, appended after the
    // scrollbar rules.
    let mk = |w: f32| {
        Rc::new(StyleRules {
            width: Some(Tokenized::Literal(Length::Px(w))),
            ..Default::default()
        })
    };
    let a = mk(111.0);
    let b = mk(222.0);
    let c = mk(333.0);
    backend.register_stylesheet_impl(std::slice::from_ref(&a));
    backend.register_stylesheet_impl(std::slice::from_ref(&b));
    backend.register_stylesheet_impl(std::slice::from_ref(&c));

    // Re-apply the scrollbar theme — the per-toggle path that used to
    // shift every later index.
    backend.set_scrollbar_theme_impl(&thumb, &track);
    backend.set_scrollbar_theme_impl(&thumb, &track);

    // Drop B: its refcount hits zero, so its tracked rule index is freed.
    backend.unregister_stylesheet_impl(std::slice::from_ref(&b));
    // Mint a new class, which recycles the slot B just freed.
    let d = mk(444.0);
    backend.register_stylesheet_impl(std::slice::from_ref(&d));

    let sheet = backend.sheet();
    let rules = sheet.css_rules().expect("css_rules");
    let mut all = String::new();
    for i in 0..rules.length() {
        if let Some(r) = rules.get(i) {
            all.push_str(&r.css_text());
            all.push('\n');
        }
    }

    // The still-registered classes survive intact with their own bodies.
    assert!(
        all.contains("width: 111px"),
        "class A was clobbered by scrollbar re-apply index drift:\n{all}",
    );
    assert!(
        all.contains("width: 333px"),
        "class C was clobbered by scrollbar re-apply index drift:\n{all}",
    );
    assert!(
        all.contains("width: 444px"),
        "newly minted class D (recycled B's slot) is wrong:\n{all}",
    );
    // B was the ONLY class unregistered, so its rule must be gone. Pre-fix
    // the stale index made `delete_rule` free the wrong slot, orphaning
    // B's rule in the sheet.
    assert!(
        !all.contains("width: 222px"),
        "class B should have been removed, but a stale rule index orphaned it:\n{all}",
    );
}

/// REGRESSION TEST.
///
/// `insert_rule_raw` must never panic when the browser rejects a rule.
/// `CSSStyleSheet.insertRule()` is specified to THROW `SyntaxError` on a
/// selector the engine can't parse — most visibly a `::-webkit-scrollbar*`
/// pseudo on Gecko (Firefox). The old code `.expect(...)`ed that fallible
/// call, so under `panic = abort` a single browser-disliked rule aborted
/// the entire WASM module before first paint: the Firefox white-screen
/// this guards against. The fix backfills an inert placeholder at the same
/// index instead, so the app survives AND every absolute CSSOM index the
/// backend tracks stays valid.
///
/// The headless test runner is Chrome/Safari, and both accept
/// `::-webkit-scrollbar`, so a webkit pseudo wouldn't reproduce the throw
/// here. We instead feed `insert_rule_raw` a selector that EVERY engine
/// rejects (`!` is an illegal selector start in Chrome, Safari, and
/// Firefox alike) and assert: (a) the call returns without panicking,
/// (b) the rejected rule's slot holds the inert placeholder, and (c) a
/// class registered AFTER it still round-trips to its own body — proving
/// the placeholder kept the slot occupied so no tracked index drifted.
#[wasm_bindgen_test]
fn rejected_css_rule_does_not_abort_or_drift_indices() {
    use runtime_shared::{Length, StyleRules, Tokenized};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");

    // A class with a distinctive body, registered first.
    let a = Rc::new(StyleRules {
        width: Some(Tokenized::Literal(Length::Px(111.0))),
        ..Default::default()
    });
    backend.register_stylesheet_impl(std::slice::from_ref(&a));

    // A rule no engine can parse. Pre-fix this `.expect()`-panics and
    // aborts the module; post-fix it backfills the placeholder.
    let rejected_idx = backend.insert_rule_raw("!!!bogus { color: red; }");

    // A second class registered AFTER the rejected insert. Its body must
    // round-trip intact — proving the placeholder kept the slot occupied
    // and no index drifted.
    let b = Rc::new(StyleRules {
        width: Some(Tokenized::Literal(Length::Px(222.0))),
        ..Default::default()
    });
    backend.register_stylesheet_impl(std::slice::from_ref(&b));

    let sheet = backend.sheet();
    let rules = sheet.css_rules().expect("css_rules");

    // The rejected rule's slot holds the inert placeholder, NOT the garbage.
    let at_rejected = rules
        .get(rejected_idx)
        .map(|r| r.css_text())
        .unwrap_or_default();
    assert!(
        at_rejected.contains("__idl-rejected-rule"),
        "rejected rule slot should hold the inert placeholder, got: {at_rejected}",
    );

    // Both real classes survive with their own bodies.
    let mut all = String::new();
    for i in 0..rules.length() {
        if let Some(r) = rules.get(i) {
            all.push_str(&r.css_text());
            all.push('\n');
        }
    }
    assert!(all.contains("width: 111px"), "class A lost:\n{all}");
    assert!(all.contains("width: 222px"), "class B lost:\n{all}");
}

/// REGRESSION TEST.
///
/// A pressable (idea-ui `Button`/`Chip`/`IconButton`/...) renders as a
/// `<div>` on web, and `set_disabled` marks the disabled node with the
/// HTML `disabled` *attribute*. The disabled state overlay used to be
/// emitted under the `:disabled` *pseudo-class* (`.cls:disabled`), which
/// only matches real form controls (button/input/select/...). So
/// `.cls:disabled` never matched a `<div disabled>` and the disabled
/// styling (`state disabled { opacity: 0.45 }`, etc.) was silently
/// dropped on web — a disabled button looked identical to an enabled one
/// (click was still blocked elsewhere; it was purely the visual that
/// vanished). The fix emits the overlay under the `[disabled]` attribute
/// selector, which matches any element carrying the attribute — div
/// pressables AND form controls alike.
///
/// This test pins the selector down: it asserts the emitted rule uses
/// `[disabled]` (never `:disabled`) and then proves the rule actually
/// matches a `<div disabled>` via `Element.matches` — the DOM-level
/// behavior the bug got wrong. It fails against the old `:disabled`
/// mapping and passes after the fix.
#[wasm_bindgen_test]
fn regression_web_disabled_state_styles_div_pressable() {
    use runtime_shared::{Length, StateBits, StyleRules, Tokenized};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    // A pressable is a `<div>`, NOT a form control — this is the whole
    // point of the bug.
    let element = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&element).unwrap();
    let node: web_glue::dom::Node = element.clone().unchecked_into();

    let base = Rc::new(StyleRules {
        opacity: Some(Tokenized::Literal(1.0)),
        ..Default::default()
    });
    // The disabled overlay the style engine resolves for `state disabled { ... }`.
    let disabled_overlay = Rc::new(StyleRules {
        opacity: Some(Tokenized::Literal(0.45)),
        // A second property so we can tell the overlay rule apart from
        // the base rule by content if needed.
        width: Some(Tokenized::Literal(Length::Px(42.0))),
        ..Default::default()
    });
    let overlays = vec![(StateBits::DISABLED, disabled_overlay)];

    backend.apply_styled_states_impl(&node, &base, &overlays);

    // Pull every CssStyleRule the backend inserted and locate the one
    // carrying the disabled overlay's selector.
    let sheet = backend.sheet();
    let rules = sheet.css_rules().expect("css_rules");
    let mut disabled_selector: Option<String> = None;
    let mut all = String::new();
    for i in 0..rules.length() {
        let Some(rule) = rules.get(i) else { continue };
        let text = rule.css_text();
        all.push_str(&text);
        all.push('\n');
        if let Ok(style_rule) = rule.dyn_into::<web_glue::dom::CssStyleRule>() {
            let selector = style_rule.selector_text();
            if selector.contains("[disabled]") || selector.contains(":disabled") {
                disabled_selector = Some(selector);
            }
        }
    }

    let selector = disabled_selector.unwrap_or_else(|| {
        panic!("no disabled-state rule was emitted; stylesheet was:\n{all}")
    });

    assert!(
        selector.contains("[disabled]"),
        "disabled state must be emitted as the `[disabled]` attribute selector so it \
         matches a `<div disabled>` pressable; got selector `{selector}`",
    );
    assert!(
        !selector.contains(":disabled"),
        "disabled state must NOT use the `:disabled` pseudo-class — it only matches real \
         form controls, never a `<div disabled>`; got selector `{selector}`",
    );

    // DOM-level proof: a div carrying the class + the `disabled`
    // attribute (exactly what `set_disabled` sets) matches the rule,
    // and the same div WITHOUT the attribute does not. This is the
    // behavior `:disabled` got wrong.
    let class_name = selector.trim_start_matches('.').trim_end_matches("[disabled]");
    element.set_class_name(class_name);
    assert!(
        !element.matches(&selector).unwrap(),
        "before the disabled attribute is set, the div must not match the overlay rule",
    );
    element.set_attribute("disabled", "").unwrap();
    assert!(
        element.matches(&selector).unwrap(),
        "a `<div class=\"{class_name}\" disabled>` must match the emitted overlay rule \
         `{selector}`; this is the styling the `:disabled` pseudo silently dropped",
    );
}

/// REGRESSION TEST: a hovered DISABLED control kept its hover styling on
/// web (idea-ui `Select(disabled = true)` showed its hover border). The
/// browser keeps matching `:hover` on an element carrying `disabled`, so
/// the interaction-state rules must exclude it themselves —
/// `css::state_pseudo` emits `:hover:not([disabled])` etc. — and the state
/// rules must land in `StateBits::PRECEDENCE` order (hovered < focused <
/// pressed < disabled), since the interaction rules tie on specificity.
///
/// `:hover` itself can't be driven from a test, so this proves the two
/// halves the browser decides: the live CSSOM accepted the guarded
/// selectors in precedence order (an unparseable selector is dropped by
/// `insertRule`), and the `:not([disabled])` guard stops matching the
/// moment `set_disabled` marks the element — checked through
/// `Element.matches` on the selector with the dynamic pseudo removed.
#[wasm_bindgen_test]
fn regression_web_disabled_state_overrides_hovered() {
    use runtime_shared::{StateBits, StyleRules, Tokenized};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let element = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&element).unwrap();
    let node: web_glue::dom::Node = element.clone().unchecked_into();

    let layer = |o: f32| Rc::new(StyleRules { opacity: Some(Tokenized::Literal(o)), ..Default::default() });
    // Precedence order, exactly as `resolve_state_overlays` hands them over.
    let overlays = vec![
        (StateBits::HOVERED, layer(0.9)),
        (StateBits::FOCUSED, layer(0.8)),
        (StateBits::PRESSED, layer(0.7)),
        (StateBits::DISABLED, layer(0.4)),
    ];
    backend.apply_styled_states_impl(&node, &layer(1.0), &overlays);
    let id = backend.node_id(&node);
    let class = backend.dynamic.get(&id).expect("node holds a dynamic slot").shared.class_name.clone();

    let rules = backend.sheet().css_rules().expect("css_rules");
    let selectors: Vec<String> = (0..rules.length())
        .filter_map(|i| rules.get(i))
        .filter_map(|r| r.dyn_into::<web_glue::dom::CssStyleRule>().ok())
        .map(|r| r.selector_text())
        .filter(|s| s.starts_with(&format!(".{class}:")) || s.starts_with(&format!(".{class}[")))
        .collect();
    assert_eq!(
        selectors,
        vec![
            format!(".{class}:hover:not([disabled])"),
            format!(".{class}:focus-visible:not([disabled])"),
            // The browser serializes the `:is()` list with a space after the comma.
            format!(".{class}:is(:active, [data-iy-pressed]):not([disabled])"),
            format!(".{class}[disabled]"),
        ],
        "state rules: guarded interaction pseudos, in precedence order"
    );

    element.set_class_name(&class);
    let guard = format!(".{class}:not([disabled])");
    assert!(element.matches(&guard).unwrap(), "enabled: the interaction rules can match");
    backend.set_disabled_impl(&node, true);
    assert!(!element.matches(&guard).unwrap(), "disabled: no interaction rule can match");
    assert!(element.matches(&format!(".{class}[disabled]")).unwrap(), "disabled: the dim rule matches");
}

// ---------------------------------------------------------------------------
// Font linking — regression for fonts shipping inside the wasm
// ---------------------------------------------------------------------------

/// REGRESSION TEST.
///
/// On web a typeface must be **linked** as a separately-fetched file,
/// not embedded. The bug: `face!` only ever emitted
/// `AssetSource::Embedded { bytes }`, and the web backend turned those
/// bytes into a `blob:` URL — so the whole font (the website ships nine
/// ~400 KB Inter weights) rode inside the wasm download and was
/// re-minted into memory on every page load instead of being fetched
/// and HTTP-cached as a normal static asset.
///
/// After the fix `face!` carries a bundle path (`Bundled` when no
/// byte-consuming backend is in the build, `BundledEmbedded` when one
/// is), and the web backend resolves either to a root-absolute
/// served-file URL. This test pins both shapes to a `/fonts/...` URL
/// (never `blob:`) and checks the emitted `@font-face` rule links it.
#[wasm_bindgen_test]
fn regression_font_is_linked_as_served_file_not_blob() {
    use runtime_shared::{
        AssetId, AssetSource, AssetTag, FontStyle, FontWeight, SystemFallback,
        TypefaceFace, TypefaceId,
    };

    install_mount();
    let mut backend = WebBackend::new("#app");

    // Shape 1: pure-web build (`embed-font-bytes` off) → `Bundled`.
    let bundled_id = AssetId(0xB00D);
    backend.register_asset_impl(
        bundled_id,
        AssetTag::Font,
        &AssetSource::Bundled { path: "fonts/Inter-Regular.ttf" },
    );

    // Shape 2: build that also links a byte-consuming backend (e.g. the
    // website's wgpu Simulator) → `BundledEmbedded`. Web must STILL
    // link the path and ignore the embedded bytes.
    let embedded_id = AssetId(0xB33F);
    backend.register_asset_impl(
        embedded_id,
        AssetTag::Font,
        &AssetSource::BundledEmbedded {
            path: "fonts/Inter-Bold.ttf",
            bytes: b"not-a-real-font-but-must-be-ignored-on-web",
            extension: "ttf",
        },
    );

    let bundled_url = backend
        .asset_urls
        .get(&bundled_id)
        .expect("Bundled font must resolve to a URL");
    let embedded_url = backend
        .asset_urls
        .get(&embedded_id)
        .expect("BundledEmbedded font must resolve to a URL");

    assert_eq!(bundled_url, "/fonts/Inter-Regular.ttf");
    assert_eq!(
        embedded_url, "/fonts/Inter-Bold.ttf",
        "BundledEmbedded must link the served file on web, not mint a blob from the bytes",
    );
    assert!(
        !bundled_url.starts_with("blob:") && !embedded_url.starts_with("blob:"),
        "fonts must be linked, never embedded as a blob: URL",
    );
    assert!(
        !backend.blob_asset_urls.contains(&bundled_id)
            && !backend.blob_asset_urls.contains(&embedded_id),
        "no Blob/object-URL should be minted for a linked font",
    );

    // Registering the typeface must emit an `@font-face` rule whose
    // `src: url(...)` points at the linked file, not a blob.
    let faces = [
        TypefaceFace {
            weight: FontWeight::Normal,
            style: FontStyle::Normal,
            asset: bundled_id,
            source: AssetSource::Bundled { path: "fonts/Inter-Regular.ttf" },
        },
        TypefaceFace {
            weight: FontWeight::Bold,
            style: FontStyle::Normal,
            asset: embedded_id,
            source: AssetSource::BundledEmbedded {
                path: "fonts/Inter-Bold.ttf",
                bytes: b"ignored",
                extension: "ttf",
            },
        },
    ];
    backend.register_typeface_impl(TypefaceId(0xFACE), "Inter", &faces, SystemFallback::SansSerif);

    // Walk the shared stylesheet and collect every @font-face rule text.
    let sheet = backend.sheet();
    let rules = sheet.css_rules().expect("stylesheet css_rules");
    let mut font_face_css = String::new();
    for i in 0..rules.length() {
        if let Some(rule) = rules.get(i) {
            let text = rule.css_text();
            if text.contains("@font-face") {
                font_face_css.push_str(&text);
            }
        }
    }

    assert!(
        font_face_css.contains("url(\"/fonts/Inter-Regular.ttf\")")
            || font_face_css.contains("url(/fonts/Inter-Regular.ttf)"),
        "@font-face must link the Bundled font file; got: {font_face_css}",
    );
    assert!(
        font_face_css.contains("url(\"/fonts/Inter-Bold.ttf\")")
            || font_face_css.contains("url(/fonts/Inter-Bold.ttf)"),
        "@font-face must link the BundledEmbedded font file (not the bytes); got: {font_face_css}",
    );
    assert!(
        !font_face_css.contains("blob:"),
        "@font-face src must never be a blob: URL; got: {font_face_css}",
    );
}

// ---------------------------------------------------------------------------
// First-class-apply timing — regression for the boot/navigation FOUC
// ---------------------------------------------------------------------------
/// Shared setup for the text-batcher tests: mount + scheduler + the
/// global self-handle (`install_text_batcher`), so the batched text /
/// class paths are the ones under test rather than the detached
/// fallbacks.
fn install_for_text_bindings() -> std::rc::Rc<std::cell::RefCell<WebBackend>> {
    install_mount();
    // Scheduler is needed because `schedule_text_flush` calls
    // `runtime_shared::schedule_microtask`. Idempotent — re-running
    // is fine.
    crate::install_scheduler();
    let backend = std::rc::Rc::new(std::cell::RefCell::new(WebBackend::new("#app")));
    crate::install_text_batcher(&backend);
    backend
}


/// REGRESSION TEST.
///
/// The FIRST `apply_style` for a node must set the `class` attribute
/// SYNCHRONOUSLY, not defer it to the batched microtask flush.
///
/// The bug: the FFI-batching work routed every class apply — including
/// the first — through `queue_class_apply`'s microtask-deferred queue.
/// The scene styles a node before inserting it into its parent,
/// so deferring the first class meant the node was attached and got its
/// FIRST style resolution class-less: `border-color` resolved to
/// `currentColor` (black), `background` to transparent. When the class
/// finally landed, the class's `transition` animated from that unstyled
/// state to the themed value on the first painted frame — a visible
/// border/text/background flicker on every page load and navigation.
///
/// CSS only suppresses transitions on an element's first style
/// computation when that computation already carries the final class.
/// The fix sets the first class synchronously (the node is still
/// detached at apply time, so no reflow); later applies still batch.
///
/// Before the fix this asserts `None` (class queued, not yet flushed —
/// the microtask hasn't run because the test never yields). After, the
/// class is present the instant `apply_style` returns.
#[wasm_bindgen_test]
fn regression_first_class_apply_is_synchronous_no_boot_transition() {
    use runtime_shared::{Color, StyleRules, Tokenized};
    use std::rc::Rc;

    // `install_for_text_bindings` installs the scheduler + the global
    // self-handle (via `install_text_batcher`), so `WEB_BACKEND_HANDLE`
    // is set and `queue_class_apply` takes the BATCHED path — the one
    // the bug lived in. Without the handle it would hit the direct
    // `setAttribute` fallback and the regression couldn't reproduce.
    let backend = install_for_text_bindings();

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let element = doc.create_element("div").unwrap();
    // DETACHED on purpose: mirrors the scene's order (style applied
    // during mount, BEFORE the node is `insert`ed into its parent).
    let node: web_glue::dom::Node = element.clone().unchecked_into();

    let rules = Rc::new(StyleRules {
        background: Some(Tokenized::Literal(Color("#ff0000".into()))),
        ..Default::default()
    });

    backend.borrow_mut().apply_style_impl(&node, &rules);

    // No `await`, no microtask turn: the class must already be on the
    // element. A deferred (queued) first apply would leave this `None`.
    let class = element.get_attribute("class");
    assert!(
        class.as_deref().map(|c| !c.is_empty()).unwrap_or(false),
        "first apply_style must set the class synchronously (got {:?}); \
         deferring it to the batch microtask reintroduces the boot/navigation \
         style-transition flicker",
        class,
    );
}

// ---------------------------------------------------------------------------
// Microbenchmark: node_id FFI cost
// ---------------------------------------------------------------------------

/// Microbench / measurement for `node_id`. Not a regression
/// gate — the assertion at the bottom is loose (10k calls under
/// 5 seconds) just to catch a runaway-broken implementation. The
/// per-call cost gets logged to the browser console so a human
/// can read it after a run.
///
/// Why this exists: post-cache-removal, every `node_id` call FFIs
/// into the JS WeakMap. `node_id` fires from `apply_style`,
/// `apply_styled_states`, `set_animated_*`, `register_styled_node`,
/// and `impl_on_node_unstyled` — i.e. once per styled node per
/// apply, plus once per teardown. Worth knowing the absolute
/// per-call cost so we can judge whether a future fast-path cache
/// (e.g. `Rc<Node>` keyed) is worth the complexity.
#[wasm_bindgen_test]
fn benchmark_node_id_ffi_cost() {
    use web_glue::dom::console;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let body = doc.body().unwrap();
    let performance = web_glue::dom::window().unwrap().performance().unwrap();

    // Bench A: REPEAT calls on the same Rust wrapper. Hits the
    // WeakMap with the same JS object N times. Pure FFI cost —
    // no DOM allocation in the hot loop. Headless Safari is
    // touchy about how much it does inside a single test fn,
    // so the count is intentionally modest; per-call timing is
    // still stable.
    const N_SAME: usize = 500;
    let element = doc.create_element("div").unwrap();
    let wrapper: web_glue::dom::Node = element.unchecked_into();
    // (Intentionally NOT appending to body — empirically the
    //  combo of `append_child` + a tight follow-up loop wedges
    //  headless safaridriver, even though the same pattern works
    //  outside the test runner.)
    let _ = &body;

    // Warm up — first call lazily injects the shim + caches the
    // web_glue::js::Function handle. Don't include that in the timing.
    let _ = backend.node_id(&wrapper);

    let t0 = performance.now();
    for _ in 0..N_SAME {
        let _ = backend.node_id(&wrapper);
    }
    let t_same = performance.now() - t0;
    let per_call_same_us = (t_same * 1000.0) / N_SAME as f64;

    // Bench B: each call is on a DIFFERENT DOM element (worst
    // case at scale — `apply_style` over many styled rows). Each
    // call mints a fresh WeakMap entry.
    const N_DISTINCT: usize = 200;
    let mut nodes: Vec<web_glue::dom::Node> = Vec::with_capacity(N_DISTINCT);
    for _ in 0..N_DISTINCT {
        let el = doc.create_element("div").unwrap();
        nodes.push(el.unchecked_into());
    }

    let t1 = performance.now();
    for n in &nodes {
        let _ = backend.node_id(n);
    }
    let t_distinct = performance.now() - t1;
    let per_call_distinct_us = (t_distinct * 1000.0) / N_DISTINCT as f64;

    console::log_1(
        &format!(
            "[bench] node_id repeat-same-wrapper: {:.0}ms / {} calls = {:.2}µs/call",
            t_same, N_SAME, per_call_same_us
        )
        .into(),
    );
    console::log_1(
        &format!(
            "[bench] node_id distinct-wrappers:   {:.0}ms / {} calls = {:.2}µs/call",
            t_distinct, N_DISTINCT, per_call_distinct_us
        )
        .into(),
    );

    // Loose sanity gates — catch a catastrophically broken
    // implementation, not a perf regression. Real cost should be
    // a few µs per call even on headless Safari; if a run exceeds
    // 1 ms per call (1 second for 1000 calls) something is
    // profoundly wrong.
    assert!(
        per_call_same_us < 1_000.0,
        "node_id repeat-same-wrapper degraded to {:.2}µs/call (>1ms each is broken)",
        per_call_same_us,
    );
    assert!(
        per_call_distinct_us < 1_000.0,
        "node_id distinct-wrappers degraded to {:.2}µs/call (>1ms each is broken)",
        per_call_distinct_us,
    );
}
// The per-signal JS text-binding shim on this backend is covered by
// `newcore.rs`'s battery (it needs the full boot path):
// `regression_newcore_sids_stay_out_of_oldcore_arena_range` (set →
// notifier → DOM, plus the sid namespace),
// `regression_two_text_bindings_on_one_signal_both_update` (the fan-out
// + no-clobber pair) and
// `regression_class_binding_registered_after_text_binding_still_swaps`.

// ---------------------------------------------------------------------------
// Cross-backend @font-face dedup — the font double-download fix.
// ---------------------------------------------------------------------------

/// REGRESSION GUARD: registering the same typeface across TWO live
/// `WebBackend` instances on the same wasm thread must inject the
/// `@font-face` rule exactly ONCE.
///
/// The bug this guards against: a second `WebBackend` on the page
/// re-runs the theme's typeface registration. Each backend has its own
/// `font_face_rule_indices`, so without a process-wide dedup set BOTH
/// backends emit a `@font-face` rule for the same font URL — the browser
/// then fetches the font file again. The fix is the thread-local
/// `FONT_FACES_PRESENT` HashSet in `lib.rs`; this test pins it.
#[wasm_bindgen_test]
fn font_face_dedup_across_backends_inserts_rule_once() {
    use runtime_shared::assets::{AssetId, AssetSource, AssetTag, SystemFallback, TypefaceFace, TypefaceId};
    use runtime_shared::{FontStyle, FontWeight};

    install_mount();

    // Distinct URL/family per test invocation so the thread-local
    // dedup set (which persists across wasm tests on the same thread)
    // doesn't make this test depend on whatever ran before it.
    let family_name = "DedupTestFamily";
    let asset_id = AssetId(0xDEDD_F00D);
    let type_id = TypefaceId(0xFACE_DEDF);
    let url_path = "fonts/__dedup_test_font.ttf";
    let served_url = format!("/{url_path}");
    let face = TypefaceFace {
        weight: FontWeight::Normal,
        style: FontStyle::Normal,
        asset: asset_id,
        source: AssetSource::Bundled { path: url_path },
    };

    // ---- Backend A — first registration injects the rule.
    let mut a = WebBackend::new("#app");
    a.register_asset_impl(asset_id, AssetTag::Font, &AssetSource::Bundled { path: url_path });
    a.register_typeface_impl(type_id, family_name, &[face], SystemFallback::SansSerif);
    let a_indices = a
        .font_face_rule_indices
        .get(&type_id)
        .cloned()
        .expect("backend A: rule indices recorded for typeface");
    assert_eq!(
        a_indices.len(),
        1,
        "backend A must inject exactly ONE @font-face for the single face; got {a_indices:?}"
    );

    // ---- Backend B — same typeface, fresh backend re-running the
    // theme registration. The dedup must catch it before the second
    // @font-face is injected.
    let mut b = WebBackend::new("#app");
    b.register_asset_impl(asset_id, AssetTag::Font, &AssetSource::Bundled { path: url_path });
    b.register_typeface_impl(type_id, family_name, &[face], SystemFallback::SansSerif);
    let b_indices = b
        .font_face_rule_indices
        .get(&type_id)
        .cloned()
        .expect("backend B: rule-index map entry exists (even if empty)");
    assert!(
        b_indices.is_empty(),
        "backend B must NOT inject a duplicate @font-face for the same URL — the \
         cross-backend dedup is the lazy-chunk double-download fix. got indices: {b_indices:?}"
    );

    // Final invariant: scan each backend's CSSOM rules (NOT the
    // `<style>` text content — `insert_rule` updates the live CSSOM
    // but leaves the element's textContent intact) and count
    // `@font-face` rules whose `cssText` references this URL. Exactly
    // one — anywhere more means a second URL fetch.
    let needle = served_url.as_str();
    let mut occurrences = 0usize;
    for sheet in [a.sheet(), b.sheet()] {
        let Ok(rules) = sheet.css_rules() else { continue };
        for j in 0..rules.length() {
            let Some(rule) = rules.item(j) else { continue };
            let text = rule.css_text();
            if text.contains("@font-face") && text.contains(needle) {
                occurrences += 1;
            }
        }
    }
    assert_eq!(
        occurrences, 1,
        "exactly one @font-face for {served_url} across both backends' \
         live stylesheets; got {occurrences}. A second one would re-fetch the font."
    );
}

// ---------------------------------------------------------------------------
// Leaf-primitive hydration adoption.
// ---------------------------------------------------------------------------

/// REGRESSION TEST.
///
/// Leaf primitives whose `create()` body calls `b.doc.create_element(tag)`
/// directly (text_input, text_area, image, …) must FIRST consult
/// `b.hydrate_next(tag)` so the SSR node is adopted instead of a fresh
/// sibling getting appended next to it. Earlier bugs: `<svg>` (icon)
/// and `<input>` (text input on the Demo page) both bypassed the
/// cursor; the SSR-emitted node stayed in the DOM while a fresh one
/// was inserted alongside, and the divergence cascade panicked the
/// navigator's `insertBefore` once the parent's child list desynced.
///
/// This test mounts a tiny SSR-style document into `#app`, hydrates,
/// drives `create_text_input`, and asserts the returned node IS the
/// pre-existing SSR `<input>` (same reference, no fresh duplicate
/// appended).
#[cfg(feature = "hydrate")]
#[wasm_bindgen_test]
fn text_input_create_adopts_ssr_input_during_hydration() {
    use std::rc::Rc;

    install_mount();
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let app = doc.get_element_by_id("app").unwrap();

    // SSR-style markup: one root child, one `<input>` inside it. The
    // hydration cursor starts on the root child (the same element a
    // scene-built View would land on).
    app.set_inner_html(
        r#"<div><input value="seed" placeholder="hint"></div>"#,
    );
    let ssr_input = doc
        .query_selector("#app input")
        .unwrap()
        .expect("ssr input must exist");

    let mut backend = WebBackend::hydrate("#app");

    // Drive the scene's order: the View wrapper adopts first, then
    // the input inside it.
    let _wrapper = backend.create_view_impl(&Default::default());
    let input_node = backend.create_text_input_impl(
        "", // initial_value (overridden post-adopt)
        None,
        Rc::new(|_: String| {}),
        None, // on_key_down
        None, // on_blur
        false, // secure
        &Default::default(),
    );

    // The returned node must be the SAME element the SSR rendered —
    // adoption succeeded, not a fresh `<input>` next to it.
    let adopted: web_glue::dom::Element = input_node.unchecked_into();
    assert!(
        adopted.is_same_node(Some(ssr_input.as_ref())),
        "text_input::create must adopt the SSR input during hydration; got a fresh element \
         (the divergence would cascade to insertBefore panics)",
    );

    // And no second `<input>` got appended as a sibling.
    let input_count = doc.query_selector_all("#app input").unwrap().length();
    assert_eq!(
        input_count, 1,
        "exactly one input in the DOM after hydration; a fresh duplicate would be the \
         original bug's signature",
    );

    // TEST HYGIENE: `WebBackend::hydrate` arms the scheduler's hydration
    // microtask buffer; only `finish` (never called here) disarms it. A
    // leaked armed buffer swallows LATER tests' scheduled microtasks —
    // the `regression_image_on_load_cached_does_not_reenter_borrow`
    // "deferred on_load must fire" failure under `--features hydrate`.
    crate::scheduler::end_hydration_buffering();
}

// ---------------------------------------------------------------------------
// Divergence-remount must remove the stale SSR node on EVERY attach path.
// ---------------------------------------------------------------------------

/// REGRESSION TEST — the duplicated absolutely-positioned nav.
///
/// A subtree-local hydration remount (SSR/client diverge) records the
/// stale SSR node and swaps the fresh client node in for it. The anchorless
/// `when` / `switch` splice and the keyed reconciler parent their
/// branch/rows through `insert_at`, so the resync must run there too, not
/// only in `insert`.
///
/// When it didn't, a top-level `when(...)` nav (no style ⇒ anchorless
/// splice) whose arm root diverged from SSR got its fresh copy inserted via
/// `insert_at` while the stale SSR nav stayed in the DOM — two nav bars, the
/// orphan pinned to `top:0`. This test arms exactly that remount and asserts
/// `insert_at` detaches the stale node, leaving a single, correct child.
#[cfg(feature = "hydrate")]
#[wasm_bindgen_test]
fn insert_at_removes_stale_ssr_node_on_divergence_remount() {

    install_mount();
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let app = doc.get_element_by_id("app").unwrap();

    // SSR markup: the app root `<div>` holds one `<span>` — the stale
    // "nav". The client will build a `<div>` there instead (tag mismatch),
    // so that fresh `<div>` becomes the remount root the splice parents
    // via `insert_at`.
    app.set_inner_html(r#"<div class="approot"><span class="ssr-nav">STALE</span></div>"#);

    let mut backend = WebBackend::hydrate("#app");

    // Adopt the app root `<div>`; the cursor descends onto the `<span>`.
    let mut approot = backend.create_view_impl(&Default::default());

    // Client builds a `<div>` where SSR had a `<span>` → `create_view`'s
    // `hydrate_next("div")` mismatches and arms the remount (this fresh
    // `<div>` is the remount root; the `<span>` is the recorded stale).
    let fresh_nav = backend.create_view_impl(&Default::default());

    // The anchorless-splice attach path: the splice calls exactly this to
    // parent its branch node. It must swap the stale out.
    backend.insert_at_impl(&mut approot, fresh_nav.clone(), 0);

    // Exactly one element child under `.approot`, and it's the fresh nav
    // `<div>` — the stale `<span>` is gone (2 = span + div means the
    // resync didn't run).
    let approot_el: web_glue::dom::Element = approot.unchecked_into();
    assert_eq!(
        count_element_children(&approot_el),
        1,
        "after an insert_at remount resync the stale SSR node must be detached; \
         the duplicate-nav bug leaves the stale span alongside the fresh div",
    );
    let only = approot_el
        .first_element_child()
        .expect("one child expected");
    assert!(
        only.is_same_node(Some(fresh_nav.unchecked_ref())),
        "the surviving child must be the fresh client node, not the stale SSR span",
    );
    assert_eq!(
        doc.query_selector_all("#app .ssr-nav").unwrap().length(),
        0,
        "the stale SSR nav must not survive anywhere in the mount",
    );

    // TEST HYGIENE: `WebBackend::hydrate` arms the scheduler's hydration
    // microtask buffer; only `finish` (never called here) disarms it. A
    // leaked armed buffer swallows LATER tests' scheduled microtasks —
    // the `regression_image_on_load_cached_does_not_reenter_borrow`
    // "deferred on_load must fire" failure under `--features hydrate`.
    crate::scheduler::end_hydration_buffering();
}

/// REGRESSION TEST — the SSG navigator remount cascade (every screen
/// subtree of a navigator app logged `[hydrate] SSR/client diverge` and
/// remounted instead of adopting).
///
/// The navigator handlers build the author layout (and its outlet)
/// BEFORE the initial screen, but the SSR document nests the screen
/// INSIDE the outlet, after which the layout's later chrome follows.
/// Without steering, the layout build descended into the outlet and its
/// post-outlet chrome adopted the screen's nodes, and the screen build
/// then adopted whatever sat after the layout — a shift that cascaded
/// into remounts at every span-vs-div boundary.
///
/// This test replays the navigator's exact create order against an
/// SSR-shaped document and asserts every node adopts its true
/// counterpart: reserve() marks the outlet consumed so the layout build
/// adopts it WITHOUT descending into its subtree and post-outlet chrome
/// still adopts; begin() then steers the cursor to the outlet's first
/// child for the screen build and end() restores it.
#[cfg(feature = "hydrate")]
#[wasm_bindgen_test]
fn regression_nav_screen_cursor_steering_adopts_out_of_order_build() {
    install_mount();
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let app = doc.get_element_by_id("app").unwrap();

    // SSR document for a navigator whose layout is
    // [outlet, chrome-after]: the screen (with a text span) nests
    // inside the marked outlet.
    app.set_inner_html(
        r#"<div class="navroot"><div data-iy-nav-outlet=""><div class="screen"><span>hi</span></div></div><div class="chrome"></div></div>"#,
    );
    let ssr_screen = doc.query_selector("#app .screen").unwrap().unwrap();
    let ssr_outlet = doc.query_selector("#app [data-iy-nav-outlet]").unwrap().unwrap();
    let ssr_chrome = doc.query_selector("#app .chrome").unwrap().unwrap();

    let mut backend = WebBackend::hydrate("#app");

    // Navigator mount order: root → reserve → layout → (steered) screen.
    let root = backend.create_view_impl(&Default::default());
    backend.hydrate_nav_outlet_reserve_impl(&root, "");

    // Layout build: the outlet adopts its own node…
    let outlet = backend.create_view_impl(&Default::default());
    assert!(
        outlet
            .dyn_ref::<web_glue::dom::Element>()
            .unwrap()
            .is_same_node(Some(ssr_outlet.as_ref())),
        "the layout build must adopt the outlet node",
    );
    // …and the cursor SKIPS the outlet's reserved subtree, so the
    // chrome sibling adopts its own node instead of the screen's.
    let chrome = backend.create_view_impl(&Default::default());
    assert!(
        chrome
            .dyn_ref::<web_glue::dom::Element>()
            .unwrap()
            .is_same_node(Some(ssr_chrome.as_ref())),
        "post-outlet chrome must adopt its own node — descending into the \
         reserved outlet subtree would shift everything after it",
    );

    backend.hydrate_nav_screen_begin_impl(&root, "");
    // Screen build: must adopt the screen root inside the outlet.
    let screen = backend.create_view_impl(&Default::default());
    assert!(
        screen
            .dyn_ref::<web_glue::dom::Element>()
            .unwrap()
            .is_same_node(Some(ssr_screen.as_ref())),
        "the steered screen build must adopt the server's screen root",
    );
    // The screen's text leaf adopts the span inside it.
    let txt = crate::primitives::text::create(&mut backend, "hi");
    assert_eq!(
        txt.unchecked_ref::<web_glue::dom::Element>().tag_name().to_lowercase(),
        "span",
        "screen text adopts the SSR span",
    );
    backend.hydrate_nav_screen_end_impl();

    // Clean adoption throughout: no remount armed anywhere.
    assert!(
        !backend.hydration_pending_fresh,
        "a fully-adopting navigator mount must not arm any remount",
    );

    // TEST HYGIENE: disarm the hydration microtask buffer (see the
    // note in `text_input_create_adopts_ssr_input_during_hydration`).
    crate::scheduler::end_hydration_buffering();
}

/// Degraded-mode companion: a document WITHOUT the outlet marker (an
/// SSR build predating it) must not shift-adopt. Nothing is reserved,
/// the layout build adopts the outlet node, `begin` parks the cursor so
/// the screen builds fresh, and `end` restores it — the screen is
/// swapped in by the navigator's `show_in_outlet` (clear + insert).
#[cfg(feature = "hydrate")]
#[wasm_bindgen_test]
fn nav_screen_steering_without_marker_builds_screen_fresh_and_layout_adopts() {
    install_mount();
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let app = doc.get_element_by_id("app").unwrap();

    app.set_inner_html(
        r#"<div class="navroot"><div class="outlet"><div class="screen"></div></div></div>"#,
    );
    let ssr_outlet = doc.query_selector("#app .outlet").unwrap().unwrap();
    let ssr_screen = doc.query_selector("#app .screen").unwrap().unwrap();

    let mut backend = WebBackend::hydrate("#app");

    let root = backend.create_view_impl(&Default::default());
    backend.hydrate_nav_outlet_reserve_impl(&root, "");
    let outlet = backend.create_view_impl(&Default::default());
    assert!(
        outlet
            .dyn_ref::<web_glue::dom::Element>()
            .unwrap()
            .is_same_node(Some(ssr_outlet.as_ref())),
        "the layout build adopts the outlet",
    );

    backend.hydrate_nav_screen_begin_impl(&root, "");
    // No marker → parked cursor → fresh build (never an adoption of a
    // server node it can't place).
    let screen = backend.create_view_impl(&Default::default());
    assert!(
        !screen
            .dyn_ref::<web_glue::dom::Element>()
            .unwrap()
            .is_same_node(Some(ssr_screen.as_ref())),
        "without the marker the screen must build fresh",
    );
    backend.hydrate_nav_screen_end_impl();

    crate::scheduler::end_hydration_buffering();
}

/// Count element children of `el` via the sibling chain (`.children()` /
/// `child_element_count()` aren't in this crate's enabled web-sys feature
/// set; `first_element_child` / `next_element_sibling` are).
#[cfg(feature = "hydrate")]
fn count_element_children(el: &web_glue::dom::Element) -> u32 {
    let mut n = 0;
    let mut cur = el.first_element_child();
    while let Some(c) = cur {
        n += 1;
        cur = c.next_element_sibling();
    }
    n
}

/// REGRESSION TEST — same divergence-remount invariant for the batched
/// `insert_many` attach path (the `Repeat` fallback collects rows then
/// hands the lot here). A remount root in the batch must be swapped in for
/// its stale SSR node; the rest of the batch inserts normally.
#[cfg(feature = "hydrate")]
#[wasm_bindgen_test]
fn insert_many_removes_stale_ssr_node_on_divergence_remount() {

    install_mount();
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let app = doc.get_element_by_id("app").unwrap();

    // SSR: app root with a stale `<span>` at the cursor.
    app.set_inner_html(r#"<div class="approot"><span class="ssr-row">STALE</span></div>"#);

    let mut backend = WebBackend::hydrate("#app");
    let mut approot = backend.create_view_impl(&Default::default());

    // Fresh `<div>` where SSR had `<span>` → arms the remount.
    let fresh_row = backend.create_view_impl(&Default::default());

    backend.insert_many_impl(&mut approot, vec![fresh_row.clone()]);

    let approot_el: web_glue::dom::Element = approot.unchecked_into();
    assert_eq!(
        count_element_children(&approot_el),
        1,
        "insert_many must swap the remount root in for its stale SSR node",
    );
    assert_eq!(
        doc.query_selector_all("#app .ssr-row").unwrap().length(),
        0,
        "the stale SSR row must not survive after an insert_many remount resync",
    );

    // TEST HYGIENE: `WebBackend::hydrate` arms the scheduler's hydration
    // microtask buffer; only `finish` (never called here) disarms it. A
    // leaked armed buffer swallows LATER tests' scheduled microtasks —
    // the `regression_image_on_load_cached_does_not_reenter_borrow`
    // "deferred on_load must fire" failure under `--features hydrate`.
    crate::scheduler::end_hydration_buffering();
}
/// the fresh node in for the stale host and resumes the cursor at the host's
/// next sibling — so the sibling adopts cleanly.
#[cfg(feature = "hydrate")]
#[wasm_bindgen_test]
fn create_external_consumes_stale_ssr_host_when_handler_builds_fresh() {
    use std::any::{Any, TypeId};
    use std::rc::Rc;

    struct CanvasLike;

    install_mount();
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let app = doc.get_element_by_id("app").unwrap();

    // SSR: external host (empty div) then a sibling span.
    app.set_inner_html(
        r#"<div class="approot"><div class="ssr-ext"></div><span class="sib">SIB</span></div>"#,
    );

    let mut backend = WebBackend::hydrate("#app");
    // Runtime v2: `create_external` always builds FRESH (it is the
    // placeholder path — SDK handlers live on the scene registry now), so
    // it is permanently on the non-adopting side of this contract, which
    // is exactly what this regression guards.

    // Adopt approot; cursor descends onto the stale `ssr-ext` div.
    let mut approot = backend.create_view_impl(&Default::default());

    let payload: Rc<dyn Any> = Rc::new(CanvasLike);
    let ext = backend.create_external_impl(
        TypeId::of::<CanvasLike>(),
        "canvas-like",
        &payload,
        &Default::default(),
    );
    // The scene parents the external via insert_at → resync swaps the fresh
    // node in for the stale host.
    backend.insert_at_impl(&mut approot, ext.clone(), 0);

    // Stale SSR host detached — not left orphaned next to the fresh node.
    assert_eq!(
        doc.query_selector_all("#app .ssr-ext").unwrap().length(),
        0,
        "unconsumed SSR external host must be detached (the stale-canvas-div bug)",
    );
    // approot holds exactly [fresh-external, sibling] — the fresh node took
    // the host's slot, the sibling is untouched.
    let approot_el: web_glue::dom::Element = approot.unchecked_into();
    assert_eq!(count_element_children(&approot_el), 2, "expected [external, sibling]");
    assert!(
        approot_el.first_element_child().unwrap().is_same_node(Some(ext.unchecked_ref())),
        "the external's fresh node must occupy the stale host's position",
    );
    // Cursor resumed at the sibling span, so it adopts cleanly instead of
    // mismatching (the divergence cascade the bug caused).
    let span = doc.query_selector("#app .sib").unwrap().unwrap();
    assert!(
        backend
            .hydration_cursor
            .as_ref()
            .map(|c| c.is_same_node(Some(span.as_ref())))
            .unwrap_or(false),
        "cursor must resume at the external's next sibling for clean adoption",
    );

    // TEST HYGIENE: `WebBackend::hydrate` arms the scheduler's hydration
    // microtask buffer; only `finish` (never called here) disarms it. A
    // leaked armed buffer swallows LATER tests' scheduled microtasks —
    // the `regression_image_on_load_cached_does_not_reenter_borrow`
    // "deferred on_load must fire" failure under `--features hydrate`.
    crate::scheduler::end_hydration_buffering();
}

// ---------------------------------------------------------------------------
// Pointer-keyed dynamic cache rejects stale entries on content mismatch.
// ---------------------------------------------------------------------------

/// REGRESSION TEST.
///
/// `dynamic_by_ptr` keys by raw `*const StyleRules`. When an
/// `Rc<StyleRules>` is dropped and its address is recycled by the
/// allocator for a fresh `Rc` of unrelated content, a naive lookup
/// returns the previous tenant's class. That's the SSG/hydration
/// breakage: the codeblock allocated short-lived `Rc::new(color_rules)`
/// per colored span and dropped them; the address got recycled for a
/// Stack's flex-column rules; the ptr cache routed flex-column nodes
/// to the codeblock's green text color (which has no flex), collapsing
/// every section's vertical stack into inline siblings.
///
/// The fix verifies `cached.content_key == base.content_key()` before
/// using the cached entry and drops the stale row on mismatch. This
/// test forces the stale state deterministically by injecting a stale
/// shared entry under a fresh Rc's pointer, then asserts the apply
/// path emits the correct class.
#[wasm_bindgen_test]
fn dynamic_by_ptr_stale_entry_does_not_misroute_class() {
    use runtime_shared::{Color, FlexDirection, StyleRules, Tokenized};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el1 = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el1).unwrap();
    let node1: web_glue::dom::Node = el1.clone().unchecked_into();

    // Apply COLOR style to node1 — populates `dynamic_by_content` with
    // the color content_key and `dynamic_by_ptr` with ptr(color_rc).
    let color_rules = Rc::new(StyleRules {
        color: Some(Tokenized::Literal(Color("#1f6e5f".into()))),
        ..Default::default()
    });
    backend.apply_styled_states_impl(&node1, &color_rules, &[]);
    let color_class = el1.class_name();
    assert!(!color_class.is_empty(), "color apply must set a class");

    // Grab the shared color entry so we can re-inject it under a
    // different pointer (simulating address recycling).
    let color_key = color_rules.content_key();
    let stale_shared = backend
        .dynamic_by_content
        .get(&color_key)
        .expect("color apply must register in dynamic_by_content")
        .shared
        .clone();

    // Allocate a FLEX style and pin the stale color entry to its
    // pointer. Without the fix this would route flex applies to the
    // color class on the next call.
    let flex_rules = Rc::new(StyleRules {
        flex_direction: Some(FlexDirection::Column),
        ..Default::default()
    });
    let flex_ptr = Rc::as_ptr(&flex_rules);
    backend
        .dynamic_by_ptr
        .insert(flex_ptr, stale_shared.clone());

    // Apply flex to node2. Ptr cache hit returns the stale color
    // entry; the content_key verification must reject it and the
    // resulting class must encode the flex rules, not the color.
    let el2 = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el2).unwrap();
    let node2: web_glue::dom::Node = el2.clone().unchecked_into();
    backend.apply_styled_states_impl(&node2, &flex_rules, &[]);
    let flex_class = el2.class_name();

    assert_ne!(
        flex_class, color_class,
        "stale ptr cache must not route flex-column style to the color class",
    );
    // Stale entry must be evicted so a subsequent apply doesn't trip
    // the same bug.
    assert!(
        !backend.dynamic_by_ptr.contains_key(&flex_ptr)
            || backend
                .dynamic_by_ptr
                .get(&flex_ptr)
                .map(|s| s.content_key == flex_rules.content_key())
                .unwrap_or(false),
        "after content_key mismatch, the ptr entry must be either removed \
         or replaced with the correct content_key",
    );
}

// ---------------------------------------------------------------------------
// Icon fill vs stroke — regression test for the filled-icon support.
// ---------------------------------------------------------------------------

use runtime_shared::primitives::icon::{FillRule, IconData};
use runtime_shared::Color;

const FILLED_ICON: IconData = IconData {
    view_box: (24, 24),
    paths: &["M12 2l3 7h7l-6 4 3 7-7-4-7 4 3-7-6-4h7z"],
    fill_rule: FillRule::NonZero,
    filled: true,
};

const OUTLINED_ICON: IconData = IconData {
    view_box: (24, 24),
    paths: &["M12 2l3 7h7l-6 4 3 7-7-4-7 4 3-7-6-4h7z"],
    fill_rule: FillRule::NonZero,
    filled: false,
};

/// REGRESSION TEST.
///
/// Before filled-icon support, `icon()` hardcoded `fill="none"` and
/// painted the icon color into `stroke`, so a filled/silhouette
/// `IconData` rendered as a thin outline (or invisible). A filled icon
/// must paint its color into `fill` and disable the stroke; an outlined
/// icon must keep the historic stroke-only rendering. `update_color`
/// must rewrite whichever paint is live.
#[wasm_bindgen_test]
fn regression_filled_icon_paints_fill_not_stroke() {
    install_mount();
    let mut backend = WebBackend::new("#app");

    let red = Color("rgb(255, 0, 0)".to_string());

    // --- Filled icon: color goes to `fill`, stroke disabled. ---
    let filled_node = crate::primitives::icon::create(&mut backend, &FILLED_ICON, Some(&red));
    let filled_el: web_glue::dom::Element = filled_node.clone().dyn_into().unwrap();
    assert_eq!(filled_el.tag_name().to_lowercase(), "svg");
    assert_eq!(
        filled_el.get_attribute("fill").as_deref(),
        Some("rgb(255, 0, 0)"),
        "filled icon must paint the color into fill",
    );
    assert_eq!(
        filled_el.get_attribute("stroke").as_deref(),
        Some("none"),
        "filled icon must disable the stroke",
    );

    // update_color on a filled icon rewrites `fill`, not `stroke`.
    let blue = Color("rgb(0, 0, 255)".to_string());
    crate::primitives::icon::update_color(&filled_node, &blue);
    assert_eq!(
        filled_el.get_attribute("fill").as_deref(),
        Some("rgb(0, 0, 255)"),
        "update_color on a filled icon must rewrite fill",
    );
    assert_eq!(
        filled_el.get_attribute("stroke").as_deref(),
        Some("none"),
        "update_color must not re-enable the stroke on a filled icon",
    );

    // --- Outlined icon (default): historic stroke-only behavior. ---
    let outlined_node = crate::primitives::icon::create(&mut backend, &OUTLINED_ICON, Some(&red));
    let outlined_el: web_glue::dom::Element = outlined_node.clone().dyn_into().unwrap();
    assert_eq!(
        outlined_el.get_attribute("fill").as_deref(),
        Some("none"),
        "outlined icon must keep fill=none",
    );
    assert_eq!(
        outlined_el.get_attribute("stroke").as_deref(),
        Some("rgb(255, 0, 0)"),
        "outlined icon must paint the color into stroke",
    );

    // update_color on an outlined icon rewrites `stroke`, not `fill`.
    crate::primitives::icon::update_color(&outlined_node, &blue);
    assert_eq!(
        outlined_el.get_attribute("stroke").as_deref(),
        Some("rgb(0, 0, 255)"),
        "update_color on an outlined icon must rewrite stroke",
    );
    assert_eq!(
        outlined_el.get_attribute("fill").as_deref(),
        Some("none"),
        "update_color must not paint fill on an outlined icon",
    );
}

/// REGRESSION TEST (CrewForge want_8ffc74d4).
///
/// An icon's `<svg>` was `display:inline-block; vertical-align:middle`.
/// Since plain views stopped being flex boxes, an icon inside a view with
/// no flex property sat on a line box: the view grew to the inherited
/// line-height (taller than the glyph) and the glyph sat low inside it, so
/// a help icon beside a centred label rendered about 2px low. The view
/// must be exactly as tall as the icon, with the icon at its top.
#[wasm_bindgen_test]
fn regression_icon_in_non_flex_view_does_not_sit_on_a_line_box() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    // A plain block parent (a raw `<div>`; a framework view is a flex
    // column since `css::VIEW_FLEX_RESET`); a line-height well above the
    // icon size makes a line box visible in the measurement.
    let wrapper = doc.create_element("div").unwrap();
    wrapper.set_attribute("style", "font-size:15px;line-height:24px").unwrap();
    let icon = crate::primitives::icon::create(&mut backend, &OUTLINED_ICON, None);
    wrapper.append_child(&icon).unwrap();
    doc.get_element_by_id("app").unwrap().append_child(&wrapper).unwrap();

    let svg: web_glue::dom::Element = icon.dyn_into().unwrap();
    let w = wrapper.get_bounding_client_rect();
    let i = svg.get_bounding_client_rect();
    assert_eq!(i.height(), 15.0, "icon is 1em at 15px");
    assert_eq!(w.height(), i.height(), "the view hugs the icon, not a 24px line box");
    assert_eq!(i.top(), w.top(), "the icon is not pushed down inside its view");
    wrapper.remove();
}

/// REGRESSION TEST.
///
/// On every native backend a view is a flex column (Taffy's default); on
/// web a view whose own style set no flex-container property was a block
/// box, so a child's `flex-grow` did nothing there and the same layout
/// filled on native and collapsed on web (nav-showcase's navigator outlets
/// were 20px tall). A view now carries `data-iv`, and the base reset makes
/// that a flex column at zero specificity.
#[wasm_bindgen_test]
fn regression_unstyled_view_is_a_flex_column_like_native() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    // Installs the base reset rules, as the first styled node would.
    let _ = backend.sheet();
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let parent = crate::primitives::view::create(&mut backend);
    let parent_el: web_glue::dom::Element = parent.clone().dyn_into().unwrap();
    parent_el.set_attribute("style", "height:200px").unwrap();
    let child = crate::primitives::view::create(&mut backend);
    let child_el: web_glue::dom::Element = child.clone().dyn_into().unwrap();
    child_el.set_attribute("style", "flex-grow:1").unwrap();
    parent_el.append_child(&child_el).unwrap();
    doc.get_element_by_id("app").unwrap().append_child(&parent_el).unwrap();

    let cs = web_glue::dom::window().unwrap().get_computed_style(&parent_el).unwrap().unwrap();
    assert_eq!(cs.get_property_value("display").unwrap(), "flex");
    assert_eq!(cs.get_property_value("flex-direction").unwrap(), "column");
    assert_eq!(
        child_el.get_bounding_client_rect().height(),
        200.0,
        "a growing child fills an unstyled view, as on native"
    );

    // Zero specificity: an author display still wins.
    parent_el.set_attribute("style", "height:200px;display:grid").unwrap();
    let cs = web_glue::dom::window().unwrap().get_computed_style(&parent_el).unwrap().unwrap();
    assert_eq!(cs.get_property_value("display").unwrap(), "grid");
    parent_el.remove();
}

/// REGRESSION TEST.
///
/// A horizontal scroller's content row was stretched to the viewport (it is
/// a cross-axis child of the scroller's flex column), and the tabs past the
/// viewport overflowed it. The browser still delivers clicks there, but
/// AppKit/UIKit do not, so native gives the row `width: max-content`
/// (`runtime_layout`); web must lay it out the same way
/// (`css::HSCROLL_CONTENT_RESET`), including through a reactive anchor.
#[wasm_bindgen_test]
fn regression_hscroll_content_is_as_wide_as_its_children() {
    use runtime_shared::ScrollAxis;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let _ = backend.sheet();
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let build = |backend: &mut WebBackend, through_anchor: bool| {
        let scroller = crate::primitives::scroll_view::create(backend, ScrollAxis::Horizontal, None);
        let scroller_el: web_glue::dom::HtmlElement = scroller.clone().dyn_into().unwrap();
        scroller_el.style().set_property("width", "300px").unwrap();
        let row = crate::primitives::view::create(backend);
        let row_el: web_glue::dom::Element = row.clone().dyn_into().unwrap();
        row_el.set_attribute("style", "flex-direction:row").unwrap();
        for _ in 0..10 {
            let tab = crate::primitives::view::create(backend);
            let tab_el: web_glue::dom::Element = tab.dyn_into().unwrap();
            tab_el.set_attribute("style", "width:80px;height:30px;flex-shrink:0").unwrap();
            row_el.append_child(&tab_el).unwrap();
        }
        if through_anchor {
            let anchor = crate::primitives::view::create_reactive_anchor(backend);
            let anchor_el: web_glue::dom::Element = anchor.dyn_into().unwrap();
            anchor_el.append_child(&row_el).unwrap();
            scroller_el.append_child(&anchor_el).unwrap();
        } else {
            scroller_el.append_child(&row_el).unwrap();
        }
        doc.get_element_by_id("app").unwrap().append_child(&scroller_el).unwrap();
        (scroller_el, row_el)
    };

    for through_anchor in [false, true] {
        let (scroller_el, row_el) = build(&mut backend, through_anchor);
        assert_eq!(
            row_el.get_bounding_client_rect().width(),
            800.0,
            "the row is as wide as its tabs, not the 300px viewport (anchor: {through_anchor})"
        );
        // An author width wins outright.
        row_el.set_attribute("style", "flex-direction:row;width:500px").unwrap();
        assert_eq!(row_el.get_bounding_client_rect().width(), 500.0);
        scroller_el.remove();
    }

    // A vertical scroller's content still spans its width.
    let scroller = crate::primitives::scroll_view::create(&mut backend, ScrollAxis::Vertical, None);
    let scroller_el: web_glue::dom::HtmlElement = scroller.dyn_into().unwrap();
    scroller_el.style().set_property("width", "300px").unwrap();
    let body = crate::primitives::view::create(&mut backend);
    let body_el: web_glue::dom::Element = body.dyn_into().unwrap();
    scroller_el.append_child(&body_el).unwrap();
    doc.get_element_by_id("app").unwrap().append_child(&scroller_el).unwrap();
    assert_eq!(body_el.get_bounding_client_rect().width(), 300.0);
    scroller_el.remove();
}

// ---------------------------------------------------------------------------
// Portal focus-trap re-entrancy
// ---------------------------------------------------------------------------

/// REGRESSION TEST.
///
/// The portal focus trap installs a `focusin` listener on `document`
/// that bounces escaping focus back into the portal via `.focus()`.
/// That `.focus()` SYNCHRONOUSLY re-dispatches `focusin`, re-entering
/// the very same listener before the outer call returns.
///
/// An `FnMut` glue closure (`Closure::new`) refuses re-entry and throws
/// "invoked recursively" at the FFI boundary on that re-entrant call —
/// BEFORE the Rust body (and its `in_progress` short-circuit) could
/// run. The throw escaped as an uncaught exception inside the inner
/// `focusin` dispatch and surfaced as a console error on every focus
/// bounce (and on teardown, when removing a focused portal moves
/// focus through the trap). The listener is therefore an `Fn` closure
/// (`Closure::new_fn`), which carries no re-entrancy guard (re-entry is
/// memory-safe through the `RefCell`), so the inner call runs the body
/// and `in_progress` bails it cleanly with no throw.
///
/// This test drives a focus escape through a real trap and asserts (a)
/// no uncaught error is reported to `window`, and (b) the trap still
/// works (focus lands back on the portal's first focusable child).
/// With an `FnMut` listener, assertion (a) fails.
#[wasm_bindgen_test]
fn portal_focus_trap_bounce_does_not_throw_on_reentrant_focusin() {
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let body = doc.body().expect("body");

    // A portal subtree with two focusable children, plus an element
    // OUTSIDE the portal to focus first (so the next focus escape
    // triggers the bounce).
    let portal_root = doc.create_element("div").expect("portal root");
    let inside_a = doc.create_element("button").expect("inside a");
    let inside_b = doc.create_element("button").expect("inside b");
    portal_root.append_child(&inside_a).unwrap();
    portal_root.append_child(&inside_b).unwrap();
    let outside = doc.create_element("button").expect("outside");
    body.append_child(&portal_root).unwrap();
    body.append_child(&outside).unwrap();

    // Count uncaught errors reported to `window`. The re-entrant
    // FnMut throw escapes the inner `focusin` dispatch and is
    // reported here synchronously ("report the exception"). We
    // `prevent_default` so a captured error doesn't also trip the
    // test runner's own handler — our assertion below is the signal.
    let errors: Rc<Cell<u32>> = Rc::new(Cell::new(0));
    let errors_for_cb = errors.clone();
    let window = web_glue::dom::window().unwrap();
    // Capture phase — run before any runner-installed handler.
    let on_error = web_glue::dom::Listener::new(
        window.clone().into(),
        "error",
        web_glue::dom::ListenerOptions::CAPTURE,
        move |ev| {
            errors_for_cb.set(errors_for_cb.get() + 1);
            ev.prevent_default();
        },
    );

    // Arm the trap (keep the returned Closure alive for the duration).
    let _trap = crate::primitives::portal::install_focus_trap(&doc, portal_root.clone())
        .expect("install_focus_trap returns the listener closure");

    // Move focus OUTSIDE the portal. This fires `focusin`
    // (target = outside) → the trap calls `.focus()` on `inside_a`
    // → that synchronously re-dispatches `focusin` (target = inside_a),
    // re-entering the listener. The old `FnMut` listener threw here.
    let outside_html: web_glue::dom::HtmlElement = outside.unchecked_into();
    outside_html.focus().expect("focus outside");

    // (a) No uncaught error must have been reported.
    assert_eq!(
        errors.get(),
        0,
        "focus-trap bounce re-entered its own `focusin` listener and threw \
         (closure invoked recursively) — the listener must be `Fn`, not `FnMut`",
    );

    // (b) The trap actually worked: focus landed back inside the portal.
    let active = doc.active_element();
    let landed_inside = active
        .as_ref()
        .map(|a| portal_root.contains(Some(a.as_ref())))
        .unwrap_or(false);
    assert!(
        landed_inside,
        "focus trap must bounce focus back into the portal subtree; active element was {:?}",
        active.map(|a| a.tag_name()),
    );

    // Cleanup so later tests don't inherit the document `error`
    // listener (the `Listener` detaches as it drops).
    drop(on_error);
}

/// CrewForge: a Popover opened from inside a Modal is a later portal,
/// and the Modal's focus trap pulled focus out of the popover's field the
/// moment it took it, so the field could never be typed into. Focus in a
/// portal opened after the trap's own is now left alone; focus that
/// escapes to the page or to a portal below the trap is still sent back.
#[wasm_bindgen_test]
fn regression_a_modal_trap_leaves_focus_in_a_popover_opened_above_it() {
    install_mount();
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let body = doc.body().expect("body");
    let layer = |id: &str, child: &str| {
        let root = doc.create_element("div").expect("portal root");
        let _ = root.set_attribute("data-portal-id", id);
        let el = doc.create_element(child).expect("child");
        root.append_child(&el).unwrap();
        body.append_child(&root).unwrap();
        (root, el)
    };
    let (below, below_button) = layer("40", "button");
    let (modal, modal_button) = layer("41", "button");
    let (popover, popover_field) = layer("42", "input");
    let page = doc.create_element("button").expect("page button");
    body.append_child(&page).unwrap();

    let _trap = crate::primitives::portal::install_focus_trap(&doc, modal.clone()).expect("trap");
    let focus = |el: &web_glue::dom::Element| {
        let h: web_glue::dom::HtmlElement = el.clone().unchecked_into();
        h.focus().expect("focus");
    };
    let active_is = |el: &web_glue::dom::Element| {
        doc.active_element().map(|a| a.is_same_node(Some(el.as_ref()))).unwrap_or(false)
    };

    focus(&popover_field);
    assert!(active_is(&popover_field), "the popover's field keeps focus");
    focus(&page);
    assert!(active_is(&modal_button), "focus on the page goes back to the modal");
    focus(&below_button);
    assert!(active_is(&modal_button), "focus in a layer below goes back to the modal");

    for el in [below, modal, popover, page] {
        el.remove();
    }
}

// ---------------------------------------------------------------------------
// Touch responder model — regression for the web backend ignoring
// `TouchResponse::CONSUMED` when deciding event propagation.
//
// The framework's responder contract (`runtime_shared::touch`) says: whichever ancestor consumes the `Began` keeps the gesture and the
// event does NOT bubble to further ancestors; an unconsumed `Began` bubbles
// up to retry one level higher. The web backend delivers touches via native
// DOM Pointer Event listeners and relies on DOM bubbling to walk the
// ancestor chain — so honoring "consumed" means calling
// `stop_propagation()` on the consumed event. Without it a child's
// CONSUMED still lets the parent's `on_touch` fire (e.g. an overlay
// closing on every interior button press).
// ---------------------------------------------------------------------------

/// Build a `pointerdown` that actually bubbles, dispatch it on `target`,
/// and let it walk the ancestor chain like a real pointer press.
fn dispatch_bubbling_pointerdown(target: &web_glue::dom::Element) {
    let init = web_glue::dom::PointerEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    let ev = web_glue::dom::PointerEvent::new_with_event_init_dict("pointerdown", &init)
        .expect("construct bubbling pointerdown");
    target.dispatch_event(&ev).expect("dispatch pointerdown");
}

/// REGRESSION TEST.
///
/// A child whose `on_touch` returns `CONSUMED` must stop the `Began` from
/// also reaching an ancestor's `on_touch`. Before the fix the web backend
/// never called `stop_propagation`, so both handlers fired — the
/// overlay-tap-to-close-on-interior-press bug.
#[wasm_bindgen_test]
fn regression_web_touch_consumed_child_stops_ancestor_on_touch() {
    use runtime_shared::{TouchResponse};
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    // Parent wraps child; both are connected to the document so DOM
    // bubbling is live (listeners are registered bubble-phase, so child
    // fires before parent).
    let parent = doc.create_element("div").unwrap();
    let child = doc.create_element("div").unwrap();
    parent.append_child(&child).unwrap();
    doc.body().unwrap().append_child(&parent).unwrap();

    let parent_fired = Rc::new(Cell::new(false));
    let child_fired = Rc::new(Cell::new(false));

    let pf = parent_fired.clone();
    backend.install_touch_handler_impl(
        &parent.clone().unchecked_into(),
        Rc::new(move |_| {
            pf.set(true);
            TouchResponse::CONSUMED
        }),
    );
    let cf = child_fired.clone();
    backend.install_touch_handler_impl(
        &child.clone().unchecked_into(),
        Rc::new(move |_| {
            cf.set(true);
            TouchResponse::CONSUMED
        }),
    );

    dispatch_bubbling_pointerdown(&child);

    assert!(child_fired.get(), "child on_touch must fire on its own press");
    assert!(
        !parent_fired.get(),
        "child CONSUMED must stop the Began from bubbling to the parent on_touch",
    );
}

/// REGRESSION TEST (companion).
///
/// The fix must NOT break the bubble-up retry: an `IGNORED` (unconsumed)
/// child press must still reach the parent, since the responder model
/// re-tries one level up until someone consumes.
#[wasm_bindgen_test]
fn web_touch_ignored_child_still_bubbles_to_ancestor() {
    use runtime_shared::{TouchResponse};
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let parent = doc.create_element("div").unwrap();
    let child = doc.create_element("div").unwrap();
    parent.append_child(&child).unwrap();
    doc.body().unwrap().append_child(&parent).unwrap();

    let parent_fired = Rc::new(Cell::new(false));
    let child_fired = Rc::new(Cell::new(false));

    let pf = parent_fired.clone();
    backend.install_touch_handler_impl(
        &parent.clone().unchecked_into(),
        Rc::new(move |_| {
            pf.set(true);
            TouchResponse::CONSUMED
        }),
    );
    let cf = child_fired.clone();
    backend.install_touch_handler_impl(
        &child.clone().unchecked_into(),
        Rc::new(move |_| {
            cf.set(true);
            TouchResponse::IGNORED
        }),
    );

    dispatch_bubbling_pointerdown(&child);

    assert!(child_fired.get(), "child on_touch must fire on its own press");
    assert!(
        parent_fired.get(),
        "an IGNORED child press must still bubble up to the parent on_touch",
    );
}

/// REGRESSION TEST.
///
/// A `Pressable` (idea-ui `Button` / `IconButton`) inside a view that carries
/// `on_touch` — the "clickable table row with buttons in it" pattern — must
/// swallow the press so the ancestor's `on_touch` tap does NOT also fire.
/// A checkbox built on a pressable must say `aria-checked="false"` when it is
/// off: that role requires the attribute, and a checkbox without it reads as
/// unchecked forever in Playwright and to assistive tech whatever its value.
#[wasm_bindgen_test]
fn regression_web_checkable_pressable_writes_aria_checked() {
    use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTraits, Role};
    use std::rc::Rc;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let bag = |role, traits| AccessibilityProps { role, traits, ..Default::default() };
    let checked_attr = |node: &web_glue::dom::Node| {
        node.dyn_ref::<web_glue::dom::Element>().unwrap().get_attribute("aria-checked")
    };
    let inferred = Some(Role::Button);

    let node = backend.create_pressable_impl(
        Rc::new(|| {}),
        &bag(Some(Role::Checkbox), AccessibilityTraits::empty()),
    );
    assert_eq!(checked_attr(&node).as_deref(), Some("false"));

    backend.update_accessibility_impl(&node, &bag(Some(Role::Checkbox), AccessibilityTraits::CHECKED), inferred);
    assert_eq!(checked_attr(&node).as_deref(), Some("true"));

    backend.update_accessibility_impl(&node, &bag(Some(Role::Checkbox), AccessibilityTraits::MIXED), inferred);
    assert_eq!(checked_attr(&node).as_deref(), Some("mixed"));

    backend.update_accessibility_impl(&node, &bag(Some(Role::Checkbox), AccessibilityTraits::empty()), inferred);
    assert_eq!(checked_attr(&node).as_deref(), Some("false"), "turning it off writes false, not nothing");

    let plain = backend.create_pressable_impl(Rc::new(|| {}), &AccessibilityProps::default());
    assert_eq!(checked_attr(&plain), None, "a button has no checked state");
}

/// REGRESSION TEST (#2788).
///
/// A selected toggle button (idea-ui `IconButton(selected)`) wrote
/// `aria-selected`, which ARIA does not define on a button, so screen readers
/// said nothing. A toggle writes `aria-pressed`, "false" as well as "true",
/// and `aria-selected` stays on the roles that define it.
#[wasm_bindgen_test]
fn regression_web_toggle_button_writes_aria_pressed() {
    use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTraits, Role};
    use std::rc::Rc;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let bag = |role, traits| AccessibilityProps { role, traits, ..Default::default() };
    let attr = |node: &web_glue::dom::Node, name: &str| {
        node.dyn_ref::<web_glue::dom::Element>().unwrap().get_attribute(name)
    };
    let inferred = Some(Role::Button);

    let node = backend.create_pressable_impl(Rc::new(|| {}), &bag(None, AccessibilityTraits::PRESSED));
    assert_eq!(attr(&node, "aria-pressed").as_deref(), Some("true"));
    assert_eq!(attr(&node, "aria-selected"), None);

    backend.update_accessibility_impl(&node, &bag(None, AccessibilityTraits::UNPRESSED), inferred);
    assert_eq!(attr(&node, "aria-pressed").as_deref(), Some("false"), "off writes false, not nothing");

    backend.update_accessibility_impl(&node, &bag(None, AccessibilityTraits::SELECTED), inferred);
    assert_eq!(attr(&node, "aria-pressed"), None);
    assert_eq!(attr(&node, "aria-selected"), None, "ARIA defines no selected state on a button");

    let tab = backend.create_pressable_impl(Rc::new(|| {}), &bag(Some(Role::Tab), AccessibilityTraits::SELECTED));
    assert_eq!(attr(&tab, "aria-selected").as_deref(), Some("true"), "a tab keeps aria-selected");
}

/// A pressable activates through a native `click`, a different event channel
/// from the pointer-based `on_touch` responder chain, so before the fix the
/// button's `pointerdown` bubbled straight to the row and BOTH fired. The
/// pressable now installs a `pointerdown`-swallowing listener
/// (`touch::swallow_ancestor_touch`) to match native's single-view delivery.
///
/// Contrast with `web_touch_ignored_child_still_bubbles_to_ancestor` above: a
/// plain child bubbles; an interactive-leaf child does not.
#[wasm_bindgen_test]
fn regression_web_pressable_swallows_ancestor_on_touch() {
    use runtime_shared::{TouchResponse};
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    // The ancestor stands in for a clickable table row's `<td>`: it carries an
    // `on_touch` that would fire the row callback.
    let row = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&row).unwrap();
    let row_fired = Rc::new(Cell::new(false));
    let rf = row_fired.clone();
    backend.install_touch_handler_impl(
        &row.clone().unchecked_into(),
        Rc::new(move |_| {
            rf.set(true);
            TouchResponse::CONSUMED
        }),
    );

    // A real Pressable, parented into the row.
    let pressable: web_glue::dom::Node =
        backend.create_pressable_impl(Rc::new(|| {}), &Default::default());
    row.append_child(&pressable).unwrap();
    let pressable_el: web_glue::dom::Element = pressable.unchecked_into();

    dispatch_bubbling_pointerdown(&pressable_el);

    assert!(
        !row_fired.get(),
        "a press on a Pressable must NOT reach the ancestor row's on_touch",
    );
}

/// REGRESSION TEST.
///
/// A text field, text area and slider activate without a recognizer, so nothing
/// consumed their press: pressing an `Autocomplete` in a clickable table row also
/// fired `on_row_click` and opened a modal over its menu.
#[wasm_bindgen_test]
fn regression_web_text_fields_and_slider_swallow_ancestor_on_touch() {
    use runtime_shared::TouchResponse;
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let row = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&row).unwrap();
    let row_fired = Rc::new(Cell::new(false));
    let rf = row_fired.clone();
    backend.install_touch_handler_impl(
        &row.clone().unchecked_into(),
        Rc::new(move |_| {
            rf.set(true);
            TouchResponse::CONSUMED
        }),
    );

    let input = backend.create_text_input_impl(
        "",
        None,
        Rc::new(|_: String| {}),
        None,
        None,
        false,
        &Default::default(),
    );
    let area = backend.create_text_area_impl(
        "",
        None,
        true,
        None,
        None,
        Rc::new(|_: String| {}),
        None,
        &Default::default(),
    );
    let slider =
        backend.create_slider_impl(0.5, 0.0, 1.0, None, Rc::new(|_: f32| {}), &Default::default());
    for (name, node) in [("text_input", input), ("text_area", area), ("slider", slider)] {
        row.append_child(&node).unwrap();
        let el: web_glue::dom::Element = node.unchecked_into();

        dispatch_bubbling_pointerdown(&el);
        assert!(!row_fired.get(), "a press on a {name} must NOT reach the ancestor row's on_touch");

        // The field keeps its own context menu (paste, spellcheck): nothing
        // cancels it, and the row does not get a secondary press from it.
        let menu = dispatch_bubbling_contextmenu(&el, false);
        assert!(!menu.default_prevented(), "a {name} must keep its native context menu");
        assert!(!row_fired.get(), "a right-click on a {name} must NOT reach the row");
    }
}

/// REGRESSION TEST.
///
/// A `mark_preserves_focus` region (a combobox's anchored option menu) must
/// cancel the `pointerdown` default for presses ANYWHERE inside it — the
/// browser's focus move is `mousedown`'s default action, so the canceled
/// default is what keeps the anchoring input focused while a row is
/// clicked. The press target being a Pressable row is the hard case: the
/// row's own bubble-phase `stopPropagation` (the ancestor-touch swallow,
/// asserted above) would starve a bubble-phase listener on the marked
/// ancestor — the mark's listener must run in the CAPTURE phase to see the
/// press at all.
#[wasm_bindgen_test]
fn regression_web_preserves_focus_cancels_pointerdown_through_pressable_swallow() {
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    // The marked ancestor stands in for the combobox menu panel.
    let panel = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&panel).unwrap();
    backend.mark_preserves_focus_impl(&panel.clone().unchecked_into());

    // A real Pressable row inside it — installs the pointerdown swallow.
    let row: web_glue::dom::Node = backend.create_pressable_impl(Rc::new(|| {}), &Default::default());
    panel.append_child(&row).unwrap();
    let row_el: web_glue::dom::Element = row.unchecked_into();

    let init = web_glue::dom::PointerEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    let ev = web_glue::dom::PointerEvent::new_with_event_init_dict("pointerdown", &init)
        .expect("construct bubbling pointerdown");
    row_el.dispatch_event(&ev).expect("dispatch pointerdown");

    assert!(
        ev.default_prevented(),
        "a press inside a preserves_focus region must cancel the pointerdown \
         default (the focus steal), even when the press target is a Pressable \
         whose swallow stops bubble-phase propagation",
    );
}

/// REGRESSION TEST.
///
/// The cancel above must NOT extend to a text-entry control inside the
/// region. A menu panel with a pinned `header` slot (idea-ui's `Menu` /
/// `SubMenu` search field) is marked so its ROWS don't blur the field —
/// but the browser's focus move is `mousedown`'s default action, so a
/// blanket cancel made the field impossible to focus by clicking it, which
/// is the one thing a search slot exists for. AppKit's half of the mark
/// already lets a press reach an `NSTextField` inside the region; the
/// exemption is what keeps the two backends observably the same.
#[wasm_bindgen_test]
fn regression_web_preserves_focus_lets_a_press_focus_a_text_field_inside_it() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    // The marked ancestor stands in for the slotted menu panel.
    let panel = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&panel).unwrap();
    backend.mark_preserves_focus_impl(&panel.clone().unchecked_into());

    // The header slot's search field.
    let input = doc.create_element("input").unwrap();
    panel.append_child(&input).unwrap();

    let init = web_glue::dom::PointerEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    let ev = web_glue::dom::PointerEvent::new_with_event_init_dict("pointerdown", &init)
        .expect("construct bubbling pointerdown");
    input.dispatch_event(&ev).expect("dispatch pointerdown");

    assert!(
        !ev.default_prevented(),
        "a press on a text-entry control inside a preserves_focus region must \
         keep its default (the focus move) — otherwise the pinned search field \
         can never be focused by clicking it",
    );
}

/// #4319: the labelled Checkbox/Radio/Switch rows are `keeps_keyboard`, a
/// phone-only mark. Web keeps the browser's focus move, so a click on the
/// row takes focus off a text field, as a click on a checkbox does.
#[wasm_bindgen_test]
fn regression_4319_web_keeps_keyboard_leaves_the_focus_move() {
    use runtime_vocabulary::caps::InputOps as _;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let row = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&row).unwrap();
    backend.mark_keeps_keyboard(&row.clone().unchecked_into());

    let init = web_glue::dom::PointerEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    let ev = web_glue::dom::PointerEvent::new_with_event_init_dict("pointerdown", &init)
        .expect("construct bubbling pointerdown");
    row.dispatch_event(&ev).expect("dispatch pointerdown");

    assert!(!ev.default_prevented(), "the focus move is pointerdown's default");
}

/// REGRESSION TEST.
///
/// A node's tracked listeners must be DETACHED when its teardown record is
/// dropped, not merely orphaned. Dropping a `Closure` only invalidates its
/// JS shim — the listener stays registered — and node teardown runs the
/// style effect's cleanup (`on_node_unstyled`, which clears the record)
/// BEFORE the DOM removal. Removing a still-focused `<input>` makes the
/// browser fire `blur` during that removal, so closing a menu or a modal
/// while a field inside it had focus threw "closure invoked recursively or
/// after being dropped" on every close.
#[wasm_bindgen_test]
fn regression_web_node_teardown_detaches_listeners_before_dropping_them() {
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let input = doc.create_element("input").unwrap();
    doc.body().unwrap().append_child(&input).unwrap();
    let node: web_glue::dom::Node = input.clone().unchecked_into();
    let id = backend.node_id(&node);

    let fired = Rc::new(Cell::new(0));
    let counter = fired.clone();
    backend.track_listener(id, &input, "blur", false, move |_| counter.set(counter.get() + 1));

    let ev = web_glue::dom::Event::new("blur").expect("construct blur");
    input.dispatch_event(&ev).expect("dispatch blur");
    assert_eq!(fired.get(), 1, "a tracked listener fires while the node is live");

    // Teardown: what `on_node_unstyled` does to the node's record.
    backend.state_listeners.remove(&id);

    let ev = web_glue::dom::Event::new("blur").expect("construct blur");
    input.dispatch_event(&ev).expect("dispatch blur");
    assert_eq!(
        fired.get(),
        1,
        "after teardown the listener must be GONE from the element — a \
         still-registered listener over a dropped closure throws when the \
         removal of a focused input fires blur",
    );
}

// ---------------------------------------------------------------------------
// Pointer capture is bound to CONSUME, not to CLAIM.
//
// The responder model promises that whichever handler consumes the `Began`
// keeps every later event for that `TouchId`. Every native backend gives that
// for free; the DOM does not — an uncaptured `pointermove` is dispatched to
// whatever is under the cursor, so an element only heard about motion that
// stayed inside its own rect. Capture used to wait for `claim: true`, which no
// slop-gated recognizer (pan, drag, pinch) can return until it has measured
// travel — travel it can only measure from events it is no longer being sent.
// A normal-speed flick off a small handle therefore produced a `Began` and
// then silence, and the press became a native text selection instead.
// ---------------------------------------------------------------------------

/// Build a bubbling, cancelable pointer event of `kind` for `pointer_id` and
/// dispatch it on `target`. Wider than [`dispatch_bubbling_pointerdown`]: the
/// capture tests need a specific pointer id, and the selection tests need the
/// matching `pointerup` to close the gesture back down.
fn dispatch_bubbling_pointer(target: &web_glue::dom::Element, kind: &str, pointer_id: i32) {
    let init = web_glue::dom::PointerEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_pointer_id(pointer_id);
    let ev = web_glue::dom::PointerEvent::new_with_event_init_dict(kind, &init)
        .unwrap_or_else(|_| panic!("construct bubbling {kind}"));
    target.dispatch_event(&ev).expect("dispatch pointer event");
}

/// Dispatch the bubbling, cancelable `touchmove` a browser fires for a
/// finger's move, and report whether a listener cancelled it (cancelling
/// it is what stops the browser starting a pan or pinch).
fn touchmove_was_cancelled(target: &web_glue::dom::Element) -> bool {
    let init = web_glue::dom::EventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    let ev = web_glue::dom::Event::new_with_event_init_dict("touchmove", &init)
        .expect("construct touchmove");
    target.dispatch_event(&ev).expect("dispatch touchmove");
    ev.default_prevented()
}

/// REGRESSION TEST (#3218): a virtual table whose rows have a menu gives
/// every cell a tap-and-hold `on_touch`, and the web backend wrote inline
/// `touch-action: none` on every node with a touch handler, so a phone
/// could not scroll the table by a swipe that started on a cell. On every
/// native backend an unclaimed touch goes to the scroller. Now a handler
/// that consumes without claiming keeps `manipulation` (the browser may
/// pan, and cancels the pointer when it does), and the browser's pan is
/// stopped only while a handler has CLAIMED its pointer, by cancelling the
/// `touchmove`.
#[wasm_bindgen_test]
fn regression_tap_cell_swipe_scrolls_unless_a_handler_claims() {
    use runtime_shared::TouchResponse;
    use std::rc::Rc;
    install_mount();
    let mut backend = WebBackend::new("#app");
    // The resets (the page's `manipulation` among them) are seeded with the
    // style sheet, which is created lazily by the first styled node.
    backend.ensure_style_element();
    let win = web_glue::dom::window().unwrap();
    let touch_action = |node: &web_glue::dom::Node| {
        let el: &web_glue::dom::Element = node.dyn_ref().unwrap();
        win.get_computed_style(el).unwrap().unwrap().get_property_value("touch-action").unwrap()
    };

    // A tap cell: consumes its press, never claims (as `row_press` does).
    let cell = backend.create_view_impl(&Default::default());
    // A drag handle: claims once it moves (as a pan recognizer does).
    let handle = backend.create_view_impl(&Default::default());
    for n in [&cell, &handle] {
        backend.mount.append_child(n).unwrap();
    }
    backend.install_touch_handler_impl(&cell, Rc::new(|_| TouchResponse::CONSUMED));
    backend.install_touch_handler_impl(
        &handle,
        Rc::new(|ev: &runtime_shared::TouchEvent| match ev.phase {
            runtime_shared::TouchPhase::Moved => TouchResponse::CLAIMED,
            _ => TouchResponse::CONSUMED,
        }),
    );
    let cell_el: web_glue::dom::Element = cell.clone().dyn_into().unwrap();
    let handle_el: web_glue::dom::Element = handle.clone().dyn_into().unwrap();

    assert_eq!(touch_action(&cell), "manipulation", "a tap cell must leave panning to the browser");

    // A swipe on the tap cell: the pan is the browser's.
    dispatch_bubbling_pointer(&cell_el, "pointerdown", 3218);
    dispatch_bubbling_pointer(&cell_el, "pointermove", 3218);
    assert!(!touchmove_was_cancelled(&cell_el), "an unclaimed touch must scroll");
    dispatch_bubbling_pointer(&cell_el, "pointercancel", 3218);

    // A drag on the handle: once it claims, the browser must not pan.
    dispatch_bubbling_pointer(&handle_el, "pointerdown", 3219);
    assert!(!touchmove_was_cancelled(&handle_el), "nothing claimed yet");
    dispatch_bubbling_pointer(&handle_el, "pointermove", 3219);
    assert!(touchmove_was_cancelled(&handle_el), "a claimed touch must stop the browser's pan");
    dispatch_bubbling_pointer(&handle_el, "pointerup", 3219);
    assert!(!touchmove_was_cancelled(&cell_el), "the claim ends with its gesture");

    for n in [&cell, &handle] {
        n.dyn_ref::<web_glue::dom::Element>().unwrap().remove();
    }
}

/// Dispatch the bubbling, cancelable `selectstart` a browser fires when a
/// press starts anchoring a highlight, and report whether it was cancelled.
fn selectstart_was_suppressed(target: &web_glue::dom::Element) -> bool {
    let init = web_glue::dom::EventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    let ev = web_glue::dom::Event::new_with_event_init_dict("selectstart", &init)
        .expect("construct selectstart");
    target.dispatch_event(&ev).expect("dispatch selectstart");
    ev.default_prevented()
}

/// REGRESSION TEST.
///
/// A handler that CONSUMES the `Began` and never claims must still get the
/// pointer captured, because capture is how the DOM keeps delivering. Before
/// the fix capture was gated on `claim: true`, so a `DragRecognizer` at the
/// default 8 px slop was unrecognizable on any handle smaller than ~2× the
/// slop: the first coalesced `pointermove` of a real flick lands outside the
/// handle and is dispatched somewhere else entirely.
///
/// The browser refuses `setPointerCapture` for a pointer id that matches no
/// *active* pointer, which a synthesized event never does, so what is
/// observable here is that the backend ASKED — which is the decision the bug
/// was in.
#[wasm_bindgen_test]
fn regression_web_consumed_press_captures_pointer_without_a_claim() {
    use runtime_shared::TouchResponse;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();
    backend.install_touch_handler_impl(
        &el.clone().unchecked_into(),
        // CONSUMED, never CLAIMED — exactly what every slop-gated recognizer
        // returns for its whole tracking phase.
        Rc::new(move |_| TouchResponse::CONSUMED),
    );

    let _ = crate::primitives::touch::take_capture_attempts();
    dispatch_bubbling_pointer(&el, "pointerdown", 41);

    assert_eq!(
        crate::primitives::touch::take_capture_attempts(),
        vec![41],
        "a consumed Began must capture the pointer so the gesture keeps \
         receiving moves once the cursor leaves the element",
    );

    dispatch_bubbling_pointer(&el, "pointerup", 41);
}

/// COMPANION.
///
/// Capture follows ownership: a handler that IGNORED the press does not own
/// the pointer, so the backend must not lock the pointer to it — the `Began`
/// is still bubbling up to look for an ancestor that wants it.
#[wasm_bindgen_test]
fn web_touch_ignored_press_does_not_capture_the_pointer() {
    use runtime_shared::TouchResponse;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();
    backend.install_touch_handler_impl(
        &el.clone().unchecked_into(),
        Rc::new(move |_| TouchResponse::IGNORED),
    );

    let _ = crate::primitives::touch::take_capture_attempts();
    dispatch_bubbling_pointer(&el, "pointerdown", 42);

    assert!(
        crate::primitives::touch::take_capture_attempts().is_empty(),
        "an unconsumed press must not be captured — the Began is still \
         looking for an ancestor to own it",
    );
}

/// REGRESSION TEST.
///
/// The second-order damage of a gesture press: the browser treats it as a
/// selection anchor, so a press that fails to become a drag sweeps a
/// highlight across whatever sits beside the handle. That is the symptom
/// users actually report ("it highlights the text instead of dragging"),
/// and on every native backend the same press selects nothing. While this
/// element owns a press, `selectstart` under it is cancelled.
#[wasm_bindgen_test]
fn regression_web_gesture_press_suppresses_native_text_selection() {
    use runtime_shared::TouchResponse;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let handle = doc.create_element("div").unwrap();
    let label = doc.create_element("span").unwrap();
    label.set_text_content(Some("drag me"));
    handle.append_child(&label).unwrap();
    doc.body().unwrap().append_child(&handle).unwrap();
    backend.install_touch_handler_impl(
        &handle.clone().unchecked_into(),
        Rc::new(move |_| TouchResponse::CONSUMED),
    );

    assert!(
        !selectstart_was_suppressed(&label),
        "with no press in flight the element must not interfere with \
         ordinary text selection",
    );

    dispatch_bubbling_pointer(&handle, "pointerdown", 43);
    assert!(
        selectstart_was_suppressed(&label),
        "a press this handler consumed is a gesture, not a selection anchor",
    );

    dispatch_bubbling_pointer(&handle, "pointerup", 43);
    assert!(
        !selectstart_was_suppressed(&label),
        "the suppression must last only as long as the gesture — the release \
         hands selection back",
    );
}

/// COMPANION.
///
/// Suppression stops where something else owns the selection: an editable
/// field (its caret IS the selection) and any subtree the author opted back
/// in through `user_select`. Without these a text input inside a draggable
/// card would go un-selectable, and the `UserSelect::Text` prop would be
/// unreachable on any gesture surface.
#[wasm_bindgen_test]
fn web_gesture_press_leaves_owned_selections_alone() {
    use runtime_shared::TouchResponse;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let card = doc.create_element("div").unwrap();
    let field = doc.create_element("input").unwrap();
    let selectable = doc.create_element("span").unwrap();
    selectable
        .set_attribute("style", "user-select: text; -webkit-user-select: text")
        .unwrap();
    card.append_child(&field).unwrap();
    card.append_child(&selectable).unwrap();
    doc.body().unwrap().append_child(&card).unwrap();
    backend.install_touch_handler_impl(
        &card.clone().unchecked_into(),
        Rc::new(move |_| TouchResponse::CONSUMED),
    );

    dispatch_bubbling_pointer(&card, "pointerdown", 44);

    assert!(
        !selectstart_was_suppressed(&field),
        "an editable field owns its own selection even inside a gesture surface",
    );
    assert!(
        !selectstart_was_suppressed(&selectable),
        "an explicit user-select opt-in must survive a gesture press",
    );

    dispatch_bubbling_pointer(&card, "pointerup", 44);
}

/// REGRESSION TEST (#3265): WebKit computes `-webkit-user-select: text` for
/// every element, where Blink computes `auto`, and the selection owner check
/// took any computed `text` for an author opt-in. In Safari every plain
/// label under a gesture press therefore "owned" its selection, and the
/// press swept a highlight as if nothing suppressed it. Chrome is made to
/// compute WebKit's default here with a `*` rule, so the test runs where the
/// suite runs.
#[wasm_bindgen_test]
fn regression_web_gesture_press_suppresses_selection_under_webkit_defaults() {
    use runtime_shared::TouchResponse;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let sheet = doc.create_element("style").unwrap();
    sheet.set_text_content(Some(
        "* { -webkit-user-select: text; user-select: text } \
         [data-webkit-none] { -webkit-user-select: none; user-select: none }",
    ));
    doc.head().unwrap().append_child(&sheet).unwrap();

    // A default surface: its plain label is not an opt-in, a `selectable`
    // text (inline) and a field are.
    let handle = doc.create_element("div").unwrap();
    let label = doc.create_element("span").unwrap();
    label.set_text_content(Some("drag me"));
    let selectable = doc.create_element("span").unwrap();
    selectable.set_attribute("style", "user-select: text; -webkit-user-select: text").unwrap();
    let field = doc.create_element("input").unwrap();
    handle.append_child(&label).unwrap();
    handle.append_child(&selectable).unwrap();
    handle.append_child(&field).unwrap();
    doc.body().unwrap().append_child(&handle).unwrap();
    backend.install_touch_handler_impl(&handle.clone().unchecked_into(), Rc::new(move |_| TouchResponse::CONSUMED));

    dispatch_bubbling_pointer(&handle, "pointerdown", 45);
    assert!(selectstart_was_suppressed(&label), "a label that only computes the default is not an opt-in");
    assert!(!selectstart_was_suppressed(&selectable), "an inline opt-in survives the press");
    assert!(!selectstart_was_suppressed(&field), "a field owns its selection");
    dispatch_bubbling_pointer(&handle, "pointerup", 45);

    // A surface the author made unselectable, with a child opted back in by
    // a style rule: the child differs from its surface.
    let card = doc.create_element("div").unwrap();
    card.set_attribute("data-webkit-none", "").unwrap();
    let opted = doc.create_element("span").unwrap();
    opted.set_text_content(Some("copy me"));
    card.append_child(&opted).unwrap();
    doc.body().unwrap().append_child(&card).unwrap();
    backend.install_touch_handler_impl(&card.clone().unchecked_into(), Rc::new(move |_| TouchResponse::CONSUMED));
    dispatch_bubbling_pointer(&card, "pointerdown", 46);
    assert!(!selectstart_was_suppressed(&opted), "a rule opting a child of an unselectable surface back in survives");
    dispatch_bubbling_pointer(&card, "pointerup", 46);

    handle.remove();
    card.remove();
    sheet.remove();
}

/// REGRESSION TEST.
///
/// A `Toggle` inside a view that carries `on_touch` must swallow the press,
/// like `Button` / `Link` / `Pressable` already do. The double-fire is the
/// same bug they had, but for a checkbox it is worse than cosmetic: a
/// checkbox activates on the synthesized `click`, which is dispatched at the
/// element the pointer was targeted at — and an ancestor that captures the
/// pointer (which it now does the moment its handler consumes the `Began`)
/// moves that target off the checkbox, so the toggle silently stops toggling.
/// Verified in Chrome against a bare page: with an ancestor capturing at
/// press, a real click on a nested checkbox never fires `change`.
#[wasm_bindgen_test]
fn regression_web_toggle_swallows_ancestor_on_touch() {
    use runtime_shared::TouchResponse;
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let row = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&row).unwrap();
    let row_fired = Rc::new(Cell::new(false));
    let rf = row_fired.clone();
    backend.install_touch_handler_impl(
        &row.clone().unchecked_into(),
        Rc::new(move |_| {
            rf.set(true);
            TouchResponse::CONSUMED
        }),
    );

    let toggle: web_glue::dom::Node =
        backend.create_toggle_impl(false, Rc::new(|_| {}), &Default::default());
    row.append_child(&toggle).unwrap();
    let toggle_el: web_glue::dom::Element = toggle.unchecked_into();

    let _ = crate::primitives::touch::take_capture_attempts();
    dispatch_bubbling_pointerdown(&toggle_el);

    assert!(
        !row_fired.get(),
        "a press on a Toggle must NOT reach the ancestor row's on_touch",
    );
    assert!(
        crate::primitives::touch::take_capture_attempts().is_empty(),
        "the row never consumed the press, so it must not capture the pointer \
         away from the checkbox's click",
    );
}

// ---------------------------------------------------------------------------
// Secondary-press delivery via `contextmenu` — FRAMEWORK-NOTES #95.
// ---------------------------------------------------------------------------

/// Dispatch a bubbling `pointerdown` with `button == 2` — the shape Safari
/// (macOS Ctrl-click remap) and every browser's two-finger / right-button
/// press produce.
fn dispatch_bubbling_secondary_pointerdown(target: &web_glue::dom::Element) {
    let init = web_glue::dom::PointerEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_button(2);
    let ev = web_glue::dom::PointerEvent::new_with_event_init_dict("pointerdown", &init)
        .expect("construct secondary pointerdown");
    target.dispatch_event(&ev).expect("dispatch pointerdown");
}

/// Dispatch a bubbling `contextmenu` as a plain `MouseEvent` — the shape
/// Firefox delivers, and (modulo the PointerEvent subclass) what Chrome on
/// macOS delivers for a Ctrl-click after suppressing the `pointerdown`.
/// Returns the event so callers can assert `default_prevented`.
fn dispatch_bubbling_contextmenu(target: &web_glue::dom::Element, ctrl: bool) -> web_glue::dom::MouseEvent {
    let init = web_glue::dom::MouseEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_ctrl_key(ctrl);
    let ev = web_glue::dom::MouseEvent::new_with_mouse_event_init_dict("contextmenu", &init)
        .expect("construct contextmenu");
    target.dispatch_event(&ev).expect("dispatch contextmenu");
    ev
}

/// Dispatch a bubbling `pointerdown` with `button == 0`, `ctrlKey`, and
/// pointerType "mouse" — the macOS Ctrl-click shape Chrome and Firefox
/// deliver when they don't suppress the pointerdown outright.
fn dispatch_bubbling_ctrl_primary_pointerdown(target: &web_glue::dom::Element) {
    let init = web_glue::dom::PointerEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_button(0);
    init.set_ctrl_key(true);
    init.set_pointer_type("mouse");
    let ev = web_glue::dom::PointerEvent::new_with_event_init_dict("pointerdown", &init)
        .expect("construct ctrl primary pointerdown");
    target.dispatch_event(&ev).expect("dispatch pointerdown");
}

/// REGRESSION TEST (FRAMEWORK-NOTES #95, follow-up).
///
/// Chrome and Firefox on macOS can also deliver Ctrl-click as a *primary*
/// `pointerdown` with `ctrlKey: true`, followed by `contextmenu`. Delivered
/// as Primary, that Began reaches app code as a Ctrl-modified primary click —
/// in a selection grid, the remove-block modifier — and the (synthesized or
/// real) Secondary then acts on the corrupted state: right-clicking inside a
/// selection deselected it. On macOS the backend must fold `button == 0 &&
/// ctrlKey` (mouse only) into `PointerButton::Secondary` at classification,
/// so the press rides the normal secondary path: one `Began`, Secondary, no
/// re-delivery from the `contextmenu`, and the stray `button == 0` pointerup
/// is ignored (the press never entered the active set).
#[wasm_bindgen_test]
fn regression_web_mac_ctrl_primary_pointerdown_folds_to_secondary() {
    use runtime_shared::{PointerButton, TouchPhase, TouchResponse};
    use std::cell::RefCell;
    use std::rc::Rc;

    crate::primitives::touch::force_ctrl_click_fold(Some(true)); // pin "macOS"

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();

    let seen: Rc<RefCell<Vec<(TouchPhase, PointerButton)>>> = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    backend.install_touch_handler_impl(
        &el.clone().unchecked_into(),
        Rc::new(move |te| {
            s.borrow_mut().push((te.phase, runtime_shared::pointer_button()));
            TouchResponse::CONSUMED
        }),
    );

    // The full Chrome/Firefox macOS Ctrl-click sequence: primary-with-ctrl
    // pointerdown, contextmenu, then the stray button-0 release.
    dispatch_bubbling_ctrl_primary_pointerdown(&el);
    let ctx = dispatch_bubbling_contextmenu(&el, true);
    {
        let init = web_glue::dom::PointerEventInit::new();
        init.set_bubbles(true);
        init.set_button(0);
        let up = web_glue::dom::PointerEvent::new_with_event_init_dict("pointerup", &init)
            .expect("construct pointerup");
        el.dispatch_event(&up).expect("dispatch pointerup");
    }
    let events = seen.borrow().clone();
    assert_eq!(
        events.first(),
        Some(&(TouchPhase::Began, PointerButton::Secondary)),
        "macOS Ctrl-click must be classified Secondary at pointerdown, not \
         delivered as a Ctrl-modified Primary",
    );
    assert_eq!(
        events.iter().filter(|(_, b)| *b == PointerButton::Secondary).count(),
        1,
        "the contextmenu after the folded pointerdown must not re-deliver the press",
    );
    assert!(ctx.default_prevented(), "the native menu must still be suppressed");
    assert!(
        !events.iter().any(|(p, _)| *p == TouchPhase::Ended),
        "a secondary press is Began-only; the stray button-0 pointerup must be ignored",
    );

    crate::primitives::touch::force_ctrl_click_fold(None);
}

/// COMPANION. On Windows/Linux, Ctrl-click is a genuinely modified *primary*
/// press (the add-to-selection idiom) — the fold is macOS-only and must not
/// reclassify it.
#[wasm_bindgen_test]
fn web_non_mac_ctrl_primary_click_stays_primary() {
    use runtime_shared::{PointerButton, TouchPhase, TouchResponse};
    use std::cell::Cell;
    use std::rc::Rc;

    crate::primitives::touch::force_ctrl_click_fold(Some(false)); // pin "not macOS"

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();

    let saw = Rc::new(Cell::new(None::<(TouchPhase, PointerButton, bool)>));
    let s = saw.clone();
    backend.install_touch_handler_impl(
        &el.clone().unchecked_into(),
        Rc::new(move |te| {
            s.set(Some((
                te.phase,
                runtime_shared::pointer_button(),
                runtime_shared::pointer_modifiers().ctrl,
            )));
            TouchResponse::CONSUMED
        }),
    );

    dispatch_bubbling_ctrl_primary_pointerdown(&el);

    assert_eq!(
        saw.get(),
        Some((TouchPhase::Began, PointerButton::Primary, true)),
        "off macOS, Ctrl-click must stay a Primary Began with the ctrl modifier set",
    );

    crate::primitives::touch::force_ctrl_click_fold(None);
}

/// REGRESSION TEST (FRAMEWORK-NOTES #95).
///
/// Chrome on macOS delivers Ctrl-click as ONLY a `contextmenu` event — the
/// `pointerdown` is suppressed entirely (Safari remaps it to `button == 2`
/// at pointerdown; Firefox sends a primary pointerdown AND contextmenu).
/// Before the fix the web backend's `contextmenu` listener was a bare
/// `preventDefault()`, so a Ctrl-click reached app code as nothing at all:
/// no Secondary `Began`, no primary-with-ctrl, and no native menu either.
/// The listener must synthesize the Secondary `Began` when no pointerdown
/// preceded it.
#[wasm_bindgen_test]
fn regression_web_chrome_ctrl_click_contextmenu_only_delivers_secondary_began() {
    use runtime_shared::{PointerButton, TouchPhase, TouchResponse};
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();

    let fired = Rc::new(Cell::new(0u32));
    let saw = Rc::new(Cell::new(None::<(TouchPhase, PointerButton, bool)>));
    let (f, s) = (fired.clone(), saw.clone());
    backend.install_touch_handler_impl(
        &el.clone().unchecked_into(),
        Rc::new(move |te| {
            f.set(f.get() + 1);
            s.set(Some((
                te.phase,
                runtime_shared::pointer_button(),
                runtime_shared::pointer_modifiers().ctrl,
            )));
            TouchResponse::CONSUMED
        }),
    );

    // The Chrome/macOS Ctrl-click shape: contextmenu with NO pointerdown.
    let ev = dispatch_bubbling_contextmenu(&el, true);

    assert_eq!(fired.get(), 1, "the Ctrl-click must reach the on_touch handler");
    let (phase, button, ctrl) = saw.get().expect("handler recorded the event");
    assert_eq!(phase, TouchPhase::Began, "a secondary press is a complete click: Began only");
    assert_eq!(button, PointerButton::Secondary, "Ctrl-click must surface as Secondary");
    assert!(ctrl, "the modifier state must come from the contextmenu event");
    assert!(ev.default_prevented(), "the native menu must still be suppressed");
}

/// COMPANION. When `pointerdown` DID deliver the secondary press (Safari
/// Ctrl-click, any browser's right-button press), the `contextmenu` that
/// follows must NOT re-deliver it — one press, one `Began`. The
/// check-and-clear must not leave the flag stale either: a subsequent
/// pointerdown-less `contextmenu` (same element, Chrome shape) must
/// synthesize again.
#[wasm_bindgen_test]
fn web_contextmenu_after_secondary_pointerdown_is_not_redelivered() {
    use runtime_shared::TouchResponse;
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();

    let fired = Rc::new(Cell::new(0u32));
    let f = fired.clone();
    backend.install_touch_handler_impl(
        &el.clone().unchecked_into(),
        Rc::new(move |_| {
            f.set(f.get() + 1);
            TouchResponse::CONSUMED
        }),
    );

    // Safari / two-finger shape: pointerdown(button=2) then contextmenu.
    dispatch_bubbling_secondary_pointerdown(&el);
    let ev = dispatch_bubbling_contextmenu(&el, false);
    assert_eq!(fired.get(), 1, "one press must deliver exactly one Began");
    assert!(ev.default_prevented(), "the native menu must still be suppressed");

    // Flag was consumed above — the next pointerdown-less contextmenu is a
    // fresh press and must synthesize.
    dispatch_bubbling_contextmenu(&el, true);
    assert_eq!(fired.get(), 2, "a later Chrome-shape Ctrl-click must still be delivered");
}

/// COMPANION. The synthesis must honor the responder model across nesting:
/// when a child's handler CONSUMED the secondary `pointerdown` (which
/// `stop_propagation`s, so the ancestor's pointerdown listener never marks
/// its own flag), the independently-bubbling `contextmenu` must not reach
/// the ancestor and synthesize a press the child already consumed. The
/// flag therefore records the consumed outcome, and `contextmenu` mirrors
/// it: consumed → stop propagation.
#[wasm_bindgen_test]
fn web_contextmenu_consumed_secondary_does_not_leak_to_ancestor() {
    use runtime_shared::TouchResponse;
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let parent = doc.create_element("div").unwrap();
    let child = doc.create_element("div").unwrap();
    parent.append_child(&child).unwrap();
    doc.body().unwrap().append_child(&parent).unwrap();

    let parent_fired = Rc::new(Cell::new(0u32));
    let child_fired = Rc::new(Cell::new(0u32));
    let pf = parent_fired.clone();
    backend.install_touch_handler_impl(
        &parent.clone().unchecked_into(),
        Rc::new(move |_| {
            pf.set(pf.get() + 1);
            TouchResponse::CONSUMED
        }),
    );
    let cf = child_fired.clone();
    backend.install_touch_handler_impl(
        &child.clone().unchecked_into(),
        Rc::new(move |_| {
            cf.set(cf.get() + 1);
            TouchResponse::CONSUMED
        }),
    );

    dispatch_bubbling_secondary_pointerdown(&child);
    dispatch_bubbling_contextmenu(&child, false);

    assert_eq!(child_fired.get(), 1, "the child gets the one Began");
    assert_eq!(
        parent_fired.get(),
        0,
        "a secondary press the child consumed must not be re-synthesized on the ancestor \
         from the independently-bubbling contextmenu",
    );
}

/// Two sibling `on_touch` elements, the second standing in for what a
/// secondary press typically MOUNTS: an overlay's outside-click catcher,
/// which the browser then hit-tests the press's `contextmenu` onto. Returns
/// `(row, catcher, row Began count, catcher Began count)`.
fn row_and_catcher() -> (
    web_glue::dom::Element,
    web_glue::dom::Element,
    std::rc::Rc<std::cell::Cell<u32>>,
    std::rc::Rc<std::cell::Cell<u32>>,
) {
    use runtime_shared::TouchResponse;
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let row = doc.create_element("div").unwrap();
    let catcher = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&row).unwrap();
    doc.body().unwrap().append_child(&catcher).unwrap();

    let row_fired = Rc::new(Cell::new(0u32));
    let catcher_fired = Rc::new(Cell::new(0u32));
    let rf = row_fired.clone();
    backend.install_touch_handler_impl(
        &row.clone().unchecked_into(),
        Rc::new(move |_| {
            rf.set(rf.get() + 1);
            TouchResponse::CONSUMED
        }),
    );
    let cf = catcher_fired.clone();
    backend.install_touch_handler_impl(
        &catcher.clone().unchecked_into(),
        Rc::new(move |_| {
            cf.set(cf.get() + 1);
            TouchResponse::CONSUMED
        }),
    );
    (row, catcher, row_fired, catcher_fired)
}

/// REGRESSION TEST (every right-click menu opened and closed in one click).
///
/// A right-click's `pointerdown` opened a context menu; the menu mounted its
/// outside-click catcher; the browser hit-tested the same click's
/// `contextmenu` onto that catcher. The "did pointerdown already deliver
/// this press" note lived on each ELEMENT, so the catcher's was empty, and
/// its listener synthesized a second Secondary `Began` for a press the row
/// had already handled — which a `Dismiss` backdrop answers by dismissing.
/// The note is now the page's, so the catcher sees the press as delivered.
#[wasm_bindgen_test]
fn regression_web_contextmenu_on_an_element_the_press_did_not_hit_is_not_redelivered() {
    let (row, catcher, row_fired, catcher_fired) = row_and_catcher();

    dispatch_bubbling_secondary_pointerdown(&row);
    let ev = dispatch_bubbling_contextmenu(&catcher, false);

    assert_eq!(row_fired.get(), 1, "the row gets the press's one Began");
    assert_eq!(
        catcher_fired.get(),
        0,
        "the contextmenu of a press the row already received must not be \
         re-synthesized on whatever element it lands on",
    );
    assert!(ev.default_prevented(), "the native menu must still be suppressed");
}

/// REGRESSION TEST (the note left behind by the case above).
///
/// With a per-element note, the row's `pointerdown` recorded "delivered"
/// and the `contextmenu` that would have taken it went to the catcher — so
/// the row's note outlived its press, and the row's NEXT pointerdown-less
/// Ctrl-click (the Chrome/macOS shape) read it and was dropped. A note now
/// serves exactly one `contextmenu`, wherever it lands.
#[wasm_bindgen_test]
fn regression_web_press_note_does_not_outlive_its_contextmenu() {
    let (row, catcher, row_fired, _catcher_fired) = row_and_catcher();

    dispatch_bubbling_secondary_pointerdown(&row);
    dispatch_bubbling_contextmenu(&catcher, false);
    assert_eq!(row_fired.get(), 1);

    // A fresh Ctrl-click on the row, Chrome/macOS shape: no pointerdown.
    dispatch_bubbling_contextmenu(&row, true);
    assert_eq!(
        row_fired.get(),
        2,
        "a later pointerdown-less Ctrl-click on the row must be delivered",
    );
}

/// REGRESSION TEST (the clickable-row context menu).
///
/// The reported failure, end to end: a table cell made clickable by
/// `TableRow(on_row_click = …)` installs a tap recognizer on EVERY cell.
/// A recognizer consumes from `Began` — it has to, to be sure of hearing
/// the motion it measures — and consuming is what commits the bubble
/// decision. So a right-click on a data row was swallowed by the cell,
/// found not to be a tap, and dropped; the ancestor's context-menu
/// handler never heard it. The header row of the same table, which has no
/// `on_row_click` and therefore no recognizer, opened the menu fine —
/// which is what made it look like a table bug rather than a tap one.
///
/// `Recognizer::drive` now ignores a non-primary `Began`, so it bubbles.
/// This drives the real DOM path, with a real `tap()` on the cell.
#[wasm_bindgen_test]
fn regression_web_secondary_press_on_a_tappable_cell_reaches_the_row_menu() {
    use runtime_shared::{tap, PointerButton, TapRecognizer, TouchPhase, TouchResponse};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let row = doc.create_element("div").unwrap();
    let cell = doc.create_element("div").unwrap();
    row.append_child(&cell).unwrap();
    doc.body().unwrap().append_child(&row).unwrap();

    // The row's context-menu handler: answers a secondary press, ignores
    // everything else so a primary press still falls through to the cell.
    let menu_opens: Rc<RefCell<Vec<TouchPhase>>> = Rc::new(RefCell::new(Vec::new()));
    let mo = menu_opens.clone();
    backend.install_touch_handler_impl(
        &row.clone().unchecked_into(),
        Rc::new(move |ev| {
            if runtime_shared::pointer_button().opens_context_menu() {
                mo.borrow_mut().push(ev.phase);
                return TouchResponse::CONSUMED;
            }
            TouchResponse::IGNORED
        }),
    );

    // The cell is clickable — exactly what `set_cell_interaction` installs.
    let taps = Rc::new(Cell::new(0u32));
    let t = taps.clone();
    backend.install_touch_handler_impl(
        &cell.clone().unchecked_into(),
        tap(TapRecognizer::new(), move || t.set(t.get() + 1)),
    );

    // Right-click the CELL.
    dispatch_bubbling_secondary_pointerdown(&cell);
    let menu = dispatch_bubbling_contextmenu(&cell, false);

    assert_eq!(
        *menu_opens.borrow(),
        vec![TouchPhase::Began],
        "the row's menu handler must hear the secondary press the cell ignored — once",
    );
    assert_eq!(taps.get(), 0, "and a right-click is never a tap");
    assert!(menu.default_prevented(), "the native menu is still suppressed");

    // The cell is still clickable: a primary press taps it and never
    // reaches the row.
    let init = web_glue::dom::PointerEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_button(0);
    init.set_pointer_id(7);
    let down = web_glue::dom::PointerEvent::new_with_event_init_dict("pointerdown", &init).unwrap();
    cell.dispatch_event(&down).unwrap();
    let up = web_glue::dom::PointerEvent::new_with_event_init_dict("pointerup", &init).unwrap();
    cell.dispatch_event(&up).unwrap();
    assert_eq!(taps.get(), 1, "a left-click still taps the cell");
    assert_eq!(
        menu_opens.borrow().len(),
        1,
        "and the tap does not reach the row",
    );
}

/// COMPANION. An interactive leaf's ancestor-touch swallow must extend to
/// `contextmenu`: right-clicking a Pressable inside an `on_touch` row stops
/// the `pointerdown` at the control, which leaves the row's flag unset —
/// exactly the state that triggers synthesis. Without the swallow covering
/// `contextmenu`, the row would receive a secondary press its control
/// swallowed.
#[wasm_bindgen_test]
fn web_contextmenu_synthesis_respects_pressable_swallow() {
    use runtime_shared::TouchResponse;
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let row = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&row).unwrap();
    let row_fired = Rc::new(Cell::new(0u32));
    let rf = row_fired.clone();
    backend.install_touch_handler_impl(
        &row.clone().unchecked_into(),
        Rc::new(move |_| {
            rf.set(rf.get() + 1);
            TouchResponse::CONSUMED
        }),
    );

    let pressable: web_glue::dom::Node =
        backend.create_pressable_impl(Rc::new(|| {}), &Default::default());
    row.append_child(&pressable).unwrap();
    let pressable_el: web_glue::dom::Element = pressable.unchecked_into();

    // Chrome-shape right-press on the control: contextmenu with no
    // pointerdown reaching the row.
    let ev = dispatch_bubbling_contextmenu(&pressable_el, false);

    assert_eq!(
        row_fired.get(),
        0,
        "a right-press on a Pressable must not synthesize a Secondary Began on the ancestor row",
    );
    assert!(
        ev.default_prevented(),
        "the native menu over the control must stay suppressed (pre-#95 behavior)",
    );
}

/// COMPANION. Touchscreen long-press also raises `contextmenu` (Chrome ships
/// it as a PointerEvent with pointerType "touch") — but that press already
/// reached app code as a *primary* gesture that may still be in flight, so
/// no Secondary must be injected; suppress-only is preserved for touch.
#[wasm_bindgen_test]
fn web_touch_longpress_contextmenu_does_not_synthesize_secondary() {
    use runtime_shared::TouchResponse;
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();

    let fired = Rc::new(Cell::new(0u32));
    let f = fired.clone();
    backend.install_touch_handler_impl(
        &el.clone().unchecked_into(),
        Rc::new(move |_| {
            f.set(f.get() + 1);
            TouchResponse::CONSUMED
        }),
    );

    let init = web_glue::dom::PointerEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_pointer_type("touch");
    let ev = web_glue::dom::PointerEvent::new_with_event_init_dict("contextmenu", &init)
        .expect("construct touch contextmenu");
    el.dispatch_event(&ev).expect("dispatch contextmenu");

    assert_eq!(fired.get(), 0, "touch long-press contextmenu must not inject a Secondary");
    assert!(ev.default_prevented(), "the native menu must still be suppressed");
}

// ---------------------------------------------------------------------------
// The window-level release safety net — regression for it being installed
// PER SUBSCRIBED ELEMENT.
//
// `install` needs a `pointerup` / `pointercancel` net on `window` so a release
// that never reaches the element still finishes the gesture. It used to add
// that pair inside `install`, i.e. element-lifetime state on a page-lifetime
// target: an element's own listeners are collected with the element, but
// `window`'s are not, and nothing on the touch path ever removed them. Any app
// that mounts `on_touch` elements dynamically — a virtualized list, a table, a
// grid re-slicing as the user scrolls — therefore added two permanent `window`
// listeners per cell per slice, and every later `pointerup` anywhere on the
// page was dispatched into all of them (plus the closures leaked). One shared
// pair keyed by live pointer id is O(1) in elements ever mounted.
// ---------------------------------------------------------------------------

/// Build a bubbling, cancelable pointer event of `kind` carrying `pointer_id`.
fn pointer_event_with_id(kind: &str, pointer_id: i32) -> web_glue::dom::PointerEvent {
    let init = web_glue::dom::PointerEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_pointer_id(pointer_id);
    web_glue::dom::PointerEvent::new_with_event_init_dict(kind, &init)
        .expect("construct bubbling pointer event")
}

/// REGRESSION TEST.
///
/// Subscribing many elements must not grow `window`'s listener list. Before the
/// fix this was `2 * elements`; now it is exactly 2 for the whole page, however
/// many elements subscribe and however many gestures run.
#[wasm_bindgen_test]
fn regression_web_touch_window_net_is_shared_not_per_element() {
    use runtime_shared::TouchResponse;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    // 25 independently subscribed elements, each with a live gesture (the net
    // is armed at `pointerdown`, so this is the state that used to have 50
    // window listeners attached).
    const N: i32 = 25;
    // Deltas, not absolutes: the registry is thread-local and shared with the
    // other tests in this module, some of which press without ever releasing.
    let (_, before) = crate::primitives::touch::window_net_stats();
    let mut elements = Vec::new();
    for i in 0..N {
        let el = doc.create_element("div").unwrap();
        doc.body().unwrap().append_child(&el).unwrap();
        backend.install_touch_handler_impl(
            &el.clone().unchecked_into(),
            Rc::new(move |_| TouchResponse::CONSUMED),
        );
        el.dispatch_event(&pointer_event_with_id("pointerdown", 500 + i))
            .expect("dispatch pointerdown");
        elements.push(el);
    }

    let (listeners, armed) = crate::primitives::touch::window_net_stats();
    assert_eq!(
        listeners, 2,
        "the window safety net must be ONE shared pointerup/pointercancel pair \
         for the page, not a pair per subscribed element",
    );
    assert_eq!(
        armed,
        before + N as usize,
        "each live gesture arms the shared net exactly once",
    );

    // Release every gesture and detach, so the shared registry is empty again
    // for other tests (and to prove the registry itself doesn't accumulate).
    for (i, el) in elements.iter().enumerate() {
        el.dispatch_event(&pointer_event_with_id("pointerup", 500 + i as i32))
            .expect("dispatch pointerup");
        el.remove();
    }
    let (_, remaining) = crate::primitives::touch::window_net_stats();
    assert_eq!(
        remaining, before,
        "every released gesture must be unregistered from the shared net",
    );
}

/// COMPANION. The net still does its job: a release that lands off the element
/// (capture didn't hold, the pointer went up over something else) must finish
/// the gesture, exactly once.
#[wasm_bindgen_test]
fn web_touch_off_element_release_ends_gesture_via_shared_net() {
    use runtime_shared::{TouchPhase, TouchResponse};
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();

    let ended = Rc::new(Cell::new(0u32));
    let e = ended.clone();
    backend.install_touch_handler_impl(
        &el.clone().unchecked_into(),
        Rc::new(move |ev| {
            if ev.phase == TouchPhase::Ended {
                e.set(e.get() + 1);
            }
            TouchResponse::CONSUMED
        }),
    );

    // Deltas, not absolutes: other tests share the thread-local registry.
    let (_, before) = crate::primitives::touch::window_net_stats();
    el.dispatch_event(&pointer_event_with_id("pointerdown", 601))
        .expect("dispatch pointerdown");
    let (_, armed) = crate::primitives::touch::window_net_stats();
    assert_eq!(armed, before + 1, "a live gesture arms the shared net");

    // The release never touches the element — it goes straight to `window`.
    let win = web_glue::dom::window().unwrap();
    win.dispatch_event(&pointer_event_with_id("pointerup", 601))
        .expect("dispatch pointerup on window");

    assert_eq!(
        ended.get(),
        1,
        "an off-element release must still deliver Ended through the shared net",
    );
    let (_, after) = crate::primitives::touch::window_net_stats();
    assert_eq!(after, before, "finishing the gesture must disarm the net");

    // A second release for the same pointer must not re-deliver.
    win.dispatch_event(&pointer_event_with_id("pointerup", 601))
        .expect("dispatch second pointerup");
    assert_eq!(ended.get(), 1, "a disarmed pointer must not deliver Ended twice");
    el.remove();
}

/// COMPANION. When the release DOES reach the element, the element's own
/// listener finishes the gesture and the shared net must not double-deliver —
/// both routes run the same `finish`, whose `active` check makes the second a
/// no-op.
#[wasm_bindgen_test]
fn web_touch_on_element_release_disarms_shared_net() {
    use runtime_shared::{TouchPhase, TouchResponse};
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();

    let ended = Rc::new(Cell::new(0u32));
    let e = ended.clone();
    backend.install_touch_handler_impl(
        &el.clone().unchecked_into(),
        Rc::new(move |ev| {
            if ev.phase == TouchPhase::Ended {
                e.set(e.get() + 1);
            }
            TouchResponse::CONSUMED
        }),
    );

    let (_, before) = crate::primitives::touch::window_net_stats();
    el.dispatch_event(&pointer_event_with_id("pointerdown", 602))
        .expect("dispatch pointerdown");
    // Bubbles element → … → window, so both routes see this one release.
    el.dispatch_event(&pointer_event_with_id("pointerup", 602))
        .expect("dispatch pointerup");

    assert_eq!(ended.get(), 1, "the release must deliver exactly one Ended");
    let (_, after) = crate::primitives::touch::window_net_stats();
    assert_eq!(after, before, "the element route must disarm the shared net too");
    el.remove();
}

/// REGRESSION TEST.
///
/// A press inside a press — a button in a clickable row, a pressable in a
/// pressable card — fires only the innermost target, as native toolkits
/// deliver a tap. `click` bubbles, so both `onclick`s used to run inner then
/// outer, and apps had to timestamp presses so the outer handler stood down.
/// A document-level click listener (outside-click dismissal) still sees it.
#[wasm_bindgen_test]
fn regression_web_nested_pressables_fire_innermost_only() {
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let counter = |c: &Rc<Cell<u32>>| {
        let c = c.clone();
        Rc::new(move || c.set(c.get() + 1)) as Rc<dyn Fn()>
    };

    let (outer_n, inner_n, button_n) =
        (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let outer = backend.create_pressable_impl(counter(&outer_n), &Default::default());
    let inner = backend.create_pressable_impl(counter(&inner_n), &Default::default());
    let button =
        crate::primitives::button::create(&mut backend, "go", counter(&button_n), None, None);
    let outer_el: web_glue::dom::HtmlElement = outer.clone().unchecked_into();
    let inner_el: web_glue::dom::HtmlElement = inner.clone().unchecked_into();
    let button_el: web_glue::dom::HtmlElement = button.clone().unchecked_into();
    outer_el.append_child(&inner_el).unwrap();
    outer_el.append_child(&button_el).unwrap();
    doc.body().unwrap().append_child(&outer_el).unwrap();

    let doc_n = Rc::new(Cell::new(0u32));
    let d = doc_n.clone();
    let _doc_listener = crate::glue_dom::listen(&doc, "click", Default::default(), move |_| {
        d.set(d.get() + 1)
    });

    inner_el.click();
    assert_eq!((inner_n.get(), outer_n.get()), (1, 0), "pressable in pressable: inner only");
    button_el.click();
    assert_eq!((button_n.get(), outer_n.get()), (1, 0), "button in pressable: button only");
    outer_el.click();
    assert_eq!(outer_n.get(), 1, "the outer pressable still fires on its own click");
    assert_eq!(doc_n.get(), 3, "every click still reaches document listeners");
    outer_el.remove();
}

/// REGRESSION TEST.
///
/// Virtualized rows are absolutely-positioned siblings, so their DOM order
/// is their stacking (and overlap hit) order at equal `z-index`. Rows were
/// appended in MOUNT order: scrolling down and back up put a row that
/// entered above the window after the rows below it, painting it over
/// them. Every backend breaks equal-z ties between rows by row index.
#[wasm_bindgen_test]
async fn regression_web_virtual_rows_keep_row_order_after_scrolling_back() {
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let mount_doc = doc.clone();
    let callbacks = runtime_shared::VirtualizerCallbacks::<web_glue::dom::Node> {
        item_count: Rc::new(|| 100usize),
        item_key: Rc::new(|i| i as u64),
        item_size: Rc::new(|_| 40.0_f32),
        measure_sizes: false,
        mount_item: Rc::new(move |i| {
            let el = mount_doc.create_element("div").unwrap();
            let _ = el.set_attribute("data-row", &i.to_string());
            (el.unchecked_into(), i as u64)
        }),
        release_item: Rc::new(|_| {}),
        set_measured_size: Rc::new(|_, _| {}),
        on_scroll: None,
        item_changed: None,
    };
    let list = backend.create_virtualizer_impl(
        callbacks,
        0.01,
        runtime_shared::VirtualLayout::default(),
        &Default::default(),
    );
    let list_el: web_glue::dom::HtmlElement = list.clone().unchecked_into();
    let _ = list_el.set_attribute("style", "height: 200px; overflow-y: auto;");
    doc.body().unwrap().append_child(&list_el).unwrap();
    sleep_ms(20).await;

    let scroll_to = |y: f64| {
        list_el.set_scroll_top(y as i32);
        let ev = web_glue::dom::Event::new("scroll").unwrap();
        list_el.dispatch_event(&ev).unwrap();
    };
    scroll_to(2000.0);
    sleep_ms(20).await;
    scroll_to(1800.0);
    sleep_ms(20).await;

    let spacer = list_el.first_element_child().expect("the spacer");
    let rows = spacer.children();
    let order: Vec<u32> = (0..rows.length())
        .filter_map(|i| rows.item(i))
        .filter_map(|r| r.get_attribute("data-row"))
        .map(|r| r.parse().unwrap())
        .collect();
    assert!(order.len() > 2, "a window of rows is mounted: {order:?}");
    let mut sorted = order.clone();
    sorted.sort_unstable();
    assert_eq!(order, sorted, "rows sit in row order, not mount order");
    list_el.remove();
}

/// A list whose rows are `row_css` around an 18-square content box, the shape
/// the row-slot tests below measure. Returns the list and its current sizes,
/// which a test can change and follow with `virtualizer_data_changed_impl`.
async fn sized_rows_list(
    backend: &mut WebBackend,
    layout: runtime_shared::VirtualLayout,
    measure_sizes: bool,
    sizes: Vec<f32>,
    row_css: &'static str,
) -> (web_glue::dom::HtmlElement, std::rc::Rc<std::cell::RefCell<Vec<f32>>>) {
    use std::cell::RefCell;
    use std::rc::Rc;

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let mount_doc = doc.clone();
    let sizes = Rc::new(RefCell::new(sizes));
    let (count, size) = (sizes.clone(), sizes.clone());
    let callbacks = runtime_shared::VirtualizerCallbacks::<web_glue::dom::Node> {
        item_count: Rc::new(move || count.borrow().len()),
        item_key: Rc::new(|i| i as u64),
        item_size: Rc::new(move |i| size.borrow()[i]),
        measure_sizes,
        mount_item: Rc::new(move |i| {
            let row = mount_doc.create_element("div").unwrap();
            let _ = row.set_attribute("data-row", &i.to_string());
            let _ = row.set_attribute("style", row_css);
            let content = mount_doc.create_element("div").unwrap();
            let _ = content.set_attribute("style", "width: 18px; height: 18px;");
            row.append_child(&content).unwrap();
            (row.unchecked_into(), i as u64)
        }),
        release_item: Rc::new(|_| {}),
        set_measured_size: Rc::new(|_, _| {}),
        on_scroll: None,
        item_changed: None,
    };
    let list = backend.create_virtualizer_impl(callbacks, 1.0, layout, &Default::default());
    let list_el: web_glue::dom::HtmlElement = list.clone().unchecked_into();
    let _ = list_el.set_attribute("style", "width: 300px; height: 200px;");
    doc.body().unwrap().append_child(&list_el).unwrap();
    sleep_ms(30).await;
    (list_el, sizes)
}

/// `(main offset, main extent)` of mounted row `i`, from the rendered boxes.
fn row_slot(list: &web_glue::dom::HtmlElement, i: usize, horizontal: bool) -> (f64, f64) {
    let spacer = list.first_element_child().expect("the spacer");
    let row = spacer
        .query_selector(&format!("[data-row=\"{i}\"]"))
        .unwrap()
        .unwrap_or_else(|| panic!("row {i} is mounted"));
    let (r, base) = (row.get_bounding_client_rect(), spacer.get_bounding_client_rect());
    if horizontal {
        (r.left() - base.left(), r.width())
    } else {
        (r.top() - base.top(), r.height())
    }
}

/// REGRESSION TEST.
///
/// With `size = fixed_size(32.0)` a row's root stayed at its content's height
/// (18) inside its 32 slot on web, where every native backend computes the
/// row's root against the slot. So a row's background stopped short of the
/// next row and `align_items: center` centered nothing. Offsets and gaps must
/// still come from the sizes, and each row fills its own.
#[wasm_bindgen_test]
async fn regression_web_flat_list_row_stays_at_content_height_in_its_slot() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let layout = runtime_shared::VirtualLayout { main_spacing: 10.0, ..Default::default() };
    let (list, _) = sized_rows_list(&mut backend, layout, false, vec![32.0, 50.0, 32.0], "").await;
    assert_eq!(row_slot(&list, 0, false), (0.0, 32.0));
    assert_eq!(row_slot(&list, 1, false), (42.0, 50.0));
    assert_eq!(row_slot(&list, 2, false), (102.0, 32.0));
    list.remove();
}

/// The same slot along a horizontal list's main axis, which is its width.
#[wasm_bindgen_test]
async fn regression_web_horizontal_flat_list_row_stays_at_content_width_in_its_slot() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let layout = runtime_shared::VirtualLayout {
        axis: runtime_shared::primitives::virtualizer::Axis::Horizontal,
        ..Default::default()
    };
    let (list, _) = sized_rows_list(&mut backend, layout, false, vec![80.0, 40.0], "").await;
    assert_eq!(row_slot(&list, 0, true), (0.0, 80.0));
    assert_eq!(row_slot(&list, 1, true), (80.0, 40.0));
    list.remove();
}

/// A row follows its slot when the sizes change under it, and a row that
/// stays mounted while the list grows keeps its own extent as the spacer moves.
#[wasm_bindgen_test]
async fn a_flat_list_row_follows_its_slot_when_the_sizes_change() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let layout = runtime_shared::VirtualLayout::default();
    let (list, sizes) = sized_rows_list(&mut backend, layout, false, vec![32.0, 32.0], "").await;
    *sizes.borrow_mut() = vec![60.0, 32.0, 32.0];
    let node: web_glue::dom::Node = list.clone().unchecked_into();
    backend.virtualizer_data_changed_impl(&node);
    sleep_ms(30).await;
    assert_eq!(row_slot(&list, 0, false), (0.0, 60.0));
    assert_eq!(row_slot(&list, 1, false), (60.0, 32.0));
    assert_eq!(row_slot(&list, 2, false), (92.0, 32.0));
    list.remove();
}

/// A slot fills what the row left to it, the rule a native row's layout root
/// follows: a row that sets its own height keeps it.
#[wasm_bindgen_test]
async fn a_flat_list_row_with_its_own_height_keeps_it_in_the_slot() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let layout = runtime_shared::VirtualLayout::default();
    let (list, _) = sized_rows_list(&mut backend, layout, false, vec![32.0, 32.0], "height: 20px;").await;
    assert_eq!(row_slot(&list, 0, false), (0.0, 20.0));
    assert_eq!(row_slot(&list, 1, false), (32.0, 20.0));
    list.remove();
}

/// REGRESSION TEST.
///
/// A padded grid's lanes were sized from `clientWidth`, which counts the
/// padding, while the cells sit in the content box: the last lane ran past
/// the right edge by the padding. Lanes share the content box, as the
/// native lists' section inset has it.
#[wasm_bindgen_test]
async fn regression_web_padded_flat_list_lanes_overflowed_by_the_padding() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let layout = runtime_shared::VirtualLayout {
        lanes: runtime_shared::Lanes::Fixed(2),
        cross_spacing: 6.0,
        ..Default::default()
    };
    let (list, _) = sized_rows_list(&mut backend, layout, false, vec![32.0; 4], "").await;
    let _ = list.set_attribute(
        "style",
        "width: 300px; height: 200px; padding: 0 10px; box-sizing: border-box; \
         overflow: hidden auto; scrollbar-width: none;",
    );
    let node: web_glue::dom::Node = list.clone().unchecked_into();
    backend.virtualizer_data_changed_impl(&node);
    sleep_ms(30).await;
    let spacer = list.first_element_child().expect("the spacer");
    let cell = spacer.query_selector("[data-row=\"1\"]").unwrap().expect("cell 1");
    let (cell, content) = (cell.get_bounding_client_rect(), spacer.get_bounding_client_rect());
    assert_eq!(cell.width(), (300.0 - 20.0 - 6.0) / 2.0, "a lane of the content box");
    assert_eq!(cell.right(), content.right(), "the last lane ends at the content edge");
    list.remove();
}

/// Each lane's cell fills its own slot in a grid row.
#[wasm_bindgen_test]
async fn a_flat_list_grid_cell_fills_its_slot() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let layout = runtime_shared::VirtualLayout {
        lanes: runtime_shared::Lanes::Fixed(2),
        ..Default::default()
    };
    let (list, _) = sized_rows_list(&mut backend, layout, false, vec![32.0, 32.0, 40.0], "").await;
    assert_eq!(row_slot(&list, 0, false), (0.0, 32.0));
    assert_eq!(row_slot(&list, 1, false), (0.0, 32.0));
    assert_eq!(row_slot(&list, 2, false), (32.0, 40.0));
    list.remove();
}

/// A `Measured` list's size comes FROM the row, so the row must stay at its
/// content's height: filling the estimate would make the estimate the
/// measurement, and every row would report the guess back as its real size.
#[wasm_bindgen_test]
async fn a_measured_flat_list_row_keeps_its_content_height() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let layout = runtime_shared::VirtualLayout::default();
    let (list, _) = sized_rows_list(&mut backend, layout, true, vec![60.0, 60.0], "").await;
    let (_, height) = row_slot(&list, 0, false);
    assert_eq!(height, 18.0, "a measured row is its content's height, not the estimate");
    list.remove();
}

/// A `Measured` list of keyed rows, `(key, content height)` each, that
/// scrolls: 300×200, no scrollbar. A row's estimate is `estimate` until it
/// reports its measured size (scope id = key), as the vocabulary's size store
/// does. Returns the list and its rows, which a test can change and follow
/// with `virtualizer_data_changed_impl`.
async fn keyed_measured_list(
    backend: &mut WebBackend,
    rows: Vec<(u64, f64)>,
    estimate: f32,
) -> (web_glue::dom::HtmlElement, std::rc::Rc<std::cell::RefCell<Vec<(u64, f64)>>>) {
    keyed_measured_list_anchored(backend, rows, estimate, None).await
}

/// [`keyed_measured_list`], configured with `anchor` (as the vocabulary
/// does: after `create`, before the shim's first refresh).
async fn keyed_measured_list_anchored(
    backend: &mut WebBackend,
    rows: Vec<(u64, f64)>,
    estimate: f32,
    anchor: Option<runtime_shared::primitives::virtualizer_anchor::VirtualizerAnchor>,
) -> (web_glue::dom::HtmlElement, std::rc::Rc<std::cell::RefCell<Vec<(u64, f64)>>>) {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let mount_doc = doc.clone();
    let rows = Rc::new(RefCell::new(rows));
    let measured: Rc<RefCell<HashMap<u64, f32>>> = Rc::new(RefCell::new(HashMap::new()));
    let (count, key, size, mount) = (rows.clone(), rows.clone(), rows.clone(), rows.clone());
    let (read, write) = (measured.clone(), measured.clone());
    let callbacks = runtime_shared::VirtualizerCallbacks::<web_glue::dom::Node> {
        item_count: Rc::new(move || count.borrow().len()),
        item_key: Rc::new(move |i| key.borrow()[i].0),
        item_size: Rc::new(move |i| {
            let k = size.borrow()[i].0;
            read.borrow().get(&k).copied().unwrap_or(estimate)
        }),
        measure_sizes: true,
        mount_item: Rc::new(move |i| {
            let (k, h) = mount.borrow()[i];
            let row = mount_doc.create_element("div").unwrap();
            let _ = row.set_attribute("data-key", &k.to_string());
            let content = mount_doc.create_element("div").unwrap();
            let _ = content.set_attribute("style", &format!("height: {h}px;"));
            row.append_child(&content).unwrap();
            (row.unchecked_into(), k)
        }),
        release_item: Rc::new(|_| {}),
        set_measured_size: Rc::new(move |k, s| {
            write.borrow_mut().insert(k, s);
        }),
        on_scroll: None,
        item_changed: None,
    };
    let list = backend.create_virtualizer_impl(
        callbacks,
        1.0,
        runtime_shared::VirtualLayout::default(),
        &Default::default(),
    );
    if let Some(anchor) = anchor {
        crate::primitives::virtualizer::configure_anchor(backend, &list, anchor);
    }
    let list_el: web_glue::dom::HtmlElement = list.clone().unchecked_into();
    let _ = list_el.set_attribute(
        "style",
        "width: 300px; height: 200px; overflow: hidden auto; scrollbar-width: none;",
    );
    doc.body().unwrap().append_child(&list_el).unwrap();
    sleep_ms(30).await;
    (list_el, rows)
}

/// Where the row for `key` starts, from the top of the list's viewport.
fn keyed_row_top(list: &web_glue::dom::HtmlElement, key: u64) -> f64 {
    let row = list
        .query_selector(&format!("[data-key=\"{key}\"]"))
        .unwrap()
        .unwrap_or_else(|| panic!("row {key} is mounted"));
    row.get_bounding_client_rect().top() - list.get_bounding_client_rect().top()
}

/// Scroll the list as a user would: move it and fire its `scroll` event.
fn scroll_list_to(list: &web_glue::dom::HtmlElement, y: i32) {
    list.set_scroll_top(y);
    list.dispatch_event(&web_glue::dom::Event::new("scroll").unwrap()).unwrap();
}

/// Set the content height of the mounted row for `key`.
fn grow_keyed_row(list: &web_glue::dom::HtmlElement, key: u64, height: f64) {
    let content = list
        .query_selector(&format!("[data-key=\"{key}\"] > div"))
        .unwrap()
        .unwrap_or_else(|| panic!("row {key} is mounted"));
    let _ = content.set_attribute("style", &format!("height: {height}px;"));
}

/// REGRESSION TEST (LumiTask #842).
///
/// In a `Measured` list, a row above the viewport that changed size moved
/// every row in view by the change: the ResizeObserver stored the new size
/// and repositioned the rows but left `scrollTop` alone, and the browser's own
/// scroll anchoring is off for absolutely-positioned rows. A chat jumped
/// whenever a message above the one being read finished laying out.
#[wasm_bindgen_test]
async fn regression_web_measured_flat_list_jumped_when_a_row_above_the_viewport_grew() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..40).map(|k| (k, 40.0)).collect();
    let (list, _) = keyed_measured_list(&mut backend, rows, 40.0).await;
    scroll_list_to(&list, 400);
    sleep_ms(30).await;
    assert_eq!(keyed_row_top(&list, 10), 0.0, "row 10 starts the viewport");

    grow_keyed_row(&list, 8, 100.0);
    sleep_ms(50).await;
    assert_eq!(keyed_row_top(&list, 10), 0.0, "row 10 stays put while row 8 grows above it");
    assert_eq!(list.scroll_top(), 460, "the list scrolled by what row 8 gained");
    list.remove();
}

/// A list scrolled to its end stays at its end when a row above the viewport
/// changes size: the chat that is pinned to its newest message on load.
#[wasm_bindgen_test]
async fn a_measured_flat_list_at_its_end_stays_there_when_a_row_above_grows() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..40).map(|k| (k, 40.0)).collect();
    let (list, _) = keyed_measured_list(&mut backend, rows, 40.0).await;
    scroll_list_to(&list, 1400);
    sleep_ms(30).await;
    let at_end = |l: &web_glue::dom::HtmlElement| l.scroll_top() + l.client_height() == l.scroll_height();
    assert!(at_end(&list), "scrolled to the end");

    grow_keyed_row(&list, 33, 45.0);
    sleep_ms(50).await;
    assert!(at_end(&list), "still at the end after row 33 grew by 5");
    assert_eq!(keyed_row_top(&list, 39), 160.0, "the last row stays where it was");
    list.remove();
}

/// A hidden `Measured` list keeps its rows' sizes: under `display: none` a
/// row has no layout box and reads as 0 tall, which is not a measurement.
/// Storing it collapsed the whole list to nothing until it was shown again,
/// and the scroll offset with it.
#[wasm_bindgen_test]
async fn a_hidden_measured_flat_list_keeps_its_row_sizes() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..10).map(|k| (k, 40.0)).collect();
    let (list, _) = keyed_measured_list(&mut backend, rows, 60.0).await;
    let spacer: web_glue::dom::HtmlElement =
        list.first_element_child().expect("the spacer").unchecked_into();
    assert_eq!(spacer.style().get_property_value("height").unwrap(), "400px");
    let _ = list.style().set_property("display", "none");
    sleep_ms(50).await;
    assert_eq!(
        spacer.style().get_property_value("height").unwrap(),
        "400px",
        "the rows keep their measured 40 px while the list is hidden"
    );
    list.remove();
}

/// REGRESSION TEST (LumiTask #842).
///
/// Rows inserted above the viewport pushed what was in view down by their
/// size: `dataChanged` recomputed the offsets and left `scrollTop` alone. A
/// chat paging in older messages jumped by the whole page.
#[wasm_bindgen_test]
async fn regression_web_flat_list_jumped_when_rows_were_prepended() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (100..140).map(|k| (k, 40.0)).collect();
    let (list, rows) = keyed_measured_list(&mut backend, rows, 40.0).await;
    scroll_list_to(&list, 415);
    sleep_ms(30).await;
    assert_eq!(keyed_row_top(&list, 110), -15.0, "row 110 starts 15 px above the viewport");

    rows.borrow_mut().splice(0..0, (0..5).map(|k| (k, 30.0)));
    let node: web_glue::dom::Node = list.clone().unchecked_into();
    backend.virtualizer_data_changed_impl(&node);
    sleep_ms(50).await;
    assert_eq!(keyed_row_top(&list, 110), -15.0, "row 110 stays put with five rows above it");
    list.remove();
}

/// REGRESSION TEST (LumiTask #842).
///
/// After `scroll_to_index`, the first frame showed the rows at the target at
/// their ESTIMATED sizes, and they jumped to their measured places a frame
/// later: they mounted from the `scroll` event and were measured by a
/// ResizeObserver, which reports after that frame's layout. Checked in the
/// first animation frame after the call, which runs before that frame paints.
#[wasm_bindgen_test]
async fn regression_web_measured_flat_list_painted_estimates_after_scroll_to_index() {
    use runtime_shared::primitives::virtualizer::VirtualizerOps;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..100).map(|k| (k, 18.0)).collect();
    let (list, _) = keyed_measured_list(&mut backend, rows, 60.0).await;
    crate::primitives::virtualizer::WEB_VIRTUALIZER_OPS.scroll_to_index(&list, 50);
    next_frame().await;
    assert_eq!(keyed_row_top(&list, 50), 0.0, "row 50 starts the viewport");
    assert_eq!(
        keyed_row_top(&list, 51) - keyed_row_top(&list, 50),
        18.0,
        "row 51 follows at row 50's measured height, not its 60 px estimate"
    );
    list.remove();
}

/// REGRESSION TEST (#2965).
///
/// In an END-anchored list, `scroll_to_index` put row 50 at the top and the
/// rows it brought in then measured (18 against a 60 estimate): the end
/// anchor kept the LAST row in view still through that, which left row 50
/// 168 px down a 200 px viewport. The list now holds the jumped-to row.
#[wasm_bindgen_test]
async fn regression_web_end_anchored_scroll_to_index_lands_on_its_row() {
    use runtime_shared::primitives::virtualizer::VirtualizerOps;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..100).map(|k| (k, 18.0)).collect();
    let (list, _) = keyed_measured_list_anchored(&mut backend, rows, 60.0, Some(end_anchor())).await;
    sleep_ms(30).await;
    crate::primitives::virtualizer::WEB_VIRTUALIZER_OPS.scroll_to_index(&list, 50);
    next_frame().await;
    assert_eq!(keyed_row_top(&list, 50), 0.0, "row 50 starts the viewport in the first frame");
    sleep_ms(100).await;
    assert_eq!(keyed_row_top(&list, 50), 0.0, "and stays there once the rows around it measure");
    // The reader scrolling releases it: rule 3 again, the last row in view
    // holds.
    scroll_list_to(&list, list.scroll_top() + 30);
    sleep_ms(30).await;
    assert_eq!(keyed_row_top(&list, 50), -30.0);
    list.remove();
}

/// REGRESSION TEST (#2967).
///
/// In a pinned END-anchored list, a row the reader expanded grew upward: the
/// list kept its end in place, so the row they pressed, and every row above
/// it, moved up away from the pointer. `hold_leading` keeps the row's leading
/// edge still: the rows below it move down. A collapse that settles the list
/// back at its end pins it again.
#[wasm_bindgen_test]
async fn regression_web_end_anchored_row_held_in_place_grows_downward() {
    use runtime_shared::primitives::virtualizer::VirtualizerOps;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..40).map(|k| (k, 40.0)).collect();
    let (list, rows) = keyed_measured_list_anchored(&mut backend, rows, 40.0, Some(end_anchor())).await;
    sleep_ms(30).await;
    assert!(list_at_end(&list));
    assert_eq!(keyed_row_top(&list, 37), 80.0, "row 37 sits 80 px down");
    crate::primitives::virtualizer::WEB_VIRTUALIZER_OPS.hold_leading(&list, 37);
    grow_keyed_row(&list, 37, 160.0);
    sleep_ms(50).await;
    assert_eq!(keyed_row_top(&list, 37), 80.0, "the expanded row stays under the pointer");
    assert_eq!(keyed_row_top(&list, 36), 40.0, "the row above it did not move");
    assert!(!list_at_end(&list), "the growth pushed the end out of view");

    grow_keyed_row(&list, 37, 40.0);
    sleep_ms(50).await;
    assert!(list_at_end(&list), "collapsed, the list is back at its end");
    append_rows(&mut backend, &list, &rows, [(40, 40.0)]);
    sleep_ms(50).await;
    assert!(list_at_end(&list), "pinned again: it follows the arrival");
    list.remove();
}

// ---------------------------------------------------------------------------
// End-anchored lists (`ListAnchor::End`, LumiTask #866). Each of these fails
// against a start-anchored list: it opens at offset 0, does not follow
// content added below, and anchors the FIRST row in view, not the last.
// ---------------------------------------------------------------------------

fn end_anchor() -> runtime_shared::primitives::virtualizer_anchor::VirtualizerAnchor {
    runtime_shared::primitives::virtualizer_anchor::VirtualizerAnchor {
        anchor: runtime_shared::ListAnchor::End,
        ..Default::default()
    }
}

fn list_at_end(l: &web_glue::dom::HtmlElement) -> bool {
    l.scroll_top() + l.client_height() == l.scroll_height()
}

fn append_rows(backend: &mut WebBackend, list: &web_glue::dom::HtmlElement, rows: &std::rc::Rc<std::cell::RefCell<Vec<(u64, f64)>>>, new: impl IntoIterator<Item = (u64, f64)>) {
    rows.borrow_mut().extend(new);
    let node: web_glue::dom::Node = list.clone().unchecked_into();
    backend.virtualizer_data_changed_impl(&node);
}

/// An end-anchored list opens at its end, with the rows there at their
/// MEASURED sizes (estimate 60, content 40): the last row's bottom is the
/// viewport's.
#[wasm_bindgen_test]
async fn an_end_anchored_flat_list_opens_at_its_end() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..40).map(|k| (k, 40.0)).collect();
    let (list, _) = keyed_measured_list_anchored(&mut backend, rows, 60.0, Some(end_anchor())).await;
    sleep_ms(30).await;
    assert!(list_at_end(&list), "opened at {} of {}", list.scroll_top(), list.scroll_height());
    // The rows at the end are measured (40) before they paint; rows that
    // never mounted keep their estimate, so the extent is not 40 × 40.
    assert_eq!(keyed_row_top(&list, 39), 160.0, "the last row ends at the viewport's bottom");
    assert_eq!(keyed_row_top(&list, 38), 120.0, "at its measured size, not the 60 estimate");
    list.remove();
}

/// Pinned at the end, it follows items appended below and a last row that
/// grows (a streamed reply), and a viewport that shrinks (a keyboard).
#[wasm_bindgen_test]
async fn an_end_anchored_flat_list_stays_pinned_while_items_arrive() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..40).map(|k| (k, 40.0)).collect();
    let (list, rows) = keyed_measured_list_anchored(&mut backend, rows, 40.0, Some(end_anchor())).await;
    sleep_ms(30).await;
    assert!(list_at_end(&list));

    append_rows(&mut backend, &list, &rows, [(40, 40.0), (41, 70.0)]);
    sleep_ms(50).await;
    assert!(list_at_end(&list), "followed the appended rows");
    assert_eq!(keyed_row_top(&list, 41), 130.0, "the new last row ends at the bottom");

    grow_keyed_row(&list, 41, 150.0);
    sleep_ms(50).await;
    assert!(list_at_end(&list), "followed the last row growing");
    assert_eq!(keyed_row_top(&list, 41), 50.0);

    let _ = list.style().set_property("height", "120px");
    sleep_ms(50).await;
    assert!(list_at_end(&list), "stayed at the end as the viewport shrank");
    list.remove();
}

/// Scrolled up, the reader's place holds while a page is prepended above
/// (rows estimated at 60 that measure 30) and while items arrive below.
#[wasm_bindgen_test]
async fn an_end_anchored_flat_list_keeps_the_readers_place_when_scrolled_up() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (100..140).map(|k| (k, 40.0)).collect();
    let (list, rows) = keyed_measured_list_anchored(&mut backend, rows, 40.0, Some(end_anchor())).await;
    sleep_ms(30).await;
    scroll_list_to(&list, 415);
    sleep_ms(30).await;
    assert_eq!(keyed_row_top(&list, 110), -15.0);
    assert_eq!(keyed_row_top(&list, 114), 145.0);

    rows.borrow_mut().splice(0..0, (0..5).map(|k| (k, 30.0)));
    let node: web_glue::dom::Node = list.clone().unchecked_into();
    backend.virtualizer_data_changed_impl(&node);
    sleep_ms(50).await;
    assert_eq!(keyed_row_top(&list, 114), 145.0, "the rows in view hold through the prepend");
    assert_eq!(keyed_row_top(&list, 110), -15.0);

    append_rows(&mut backend, &list, &rows, [(200, 40.0)]);
    sleep_ms(50).await;
    assert_eq!(keyed_row_top(&list, 114), 145.0, "and through an item arriving below");
    assert!(!list_at_end(&list), "a reader scrolled up is not pulled to the end");
    list.remove();
}

/// A row in view that grows pushes what is above it up: the bottom of what
/// the reader sees holds, as `column-reverse` / `stackFromEnd` behave.
#[wasm_bindgen_test]
async fn an_end_anchored_flat_list_grows_rows_in_view_upward() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..40).map(|k| (k, 40.0)).collect();
    let (list, _) = keyed_measured_list_anchored(&mut backend, rows, 40.0, Some(end_anchor())).await;
    sleep_ms(30).await;
    scroll_list_to(&list, 600);
    sleep_ms(30).await;
    // 600..800: rows 15 to 19, row 19 ending at the bottom.
    assert_eq!(keyed_row_top(&list, 19), 160.0);
    grow_keyed_row(&list, 17, 100.0);
    sleep_ms(50).await;
    assert_eq!(keyed_row_top(&list, 19), 160.0, "the last row in view holds");
    assert_eq!(keyed_row_top(&list, 18), 120.0);
    list.remove();
}

/// Content shorter than the list sits at its end, with nothing to scroll.
#[wasm_bindgen_test]
async fn an_end_anchored_flat_list_lays_short_content_at_its_end() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let (list, rows) =
        keyed_measured_list_anchored(&mut backend, vec![(0, 40.0), (1, 40.0)], 40.0, Some(end_anchor())).await;
    sleep_ms(30).await;
    assert_eq!(keyed_row_top(&list, 0), 120.0);
    assert_eq!(keyed_row_top(&list, 1), 160.0);
    assert_eq!(list.scroll_height(), 200, "the pad adds no scroll range");
    assert_eq!(list.scroll_top(), 0);

    // It stops padding once the content fills the list, and stays pinned.
    append_rows(&mut backend, &list, &rows, (2..10).map(|k| (k, 40.0)));
    sleep_ms(50).await;
    assert_eq!(list.scroll_height(), 400);
    assert!(list_at_end(&list));
    assert_eq!(keyed_row_top(&list, 9), 160.0);
    list.remove();
}

fn set_inset(backend: &mut WebBackend, list: &web_glue::dom::HtmlElement, start: f32, end: f32) {
    let node: web_glue::dom::Node = list.clone().unchecked_into();
    crate::primitives::virtualizer::set_content_inset(
        backend,
        &node,
        runtime_shared::primitives::virtualizer::ContentInset::new(start, end),
    );
}

/// #2866: an end inset is scroll range after the last row (room for a
/// reply box over the list's bottom). Set before the first fill, the list
/// opens with its last row that far above the bottom; growing it while
/// pinned keeps the list pinned, the last row riding up with it.
#[wasm_bindgen_test]
async fn an_end_anchored_flat_list_rests_its_last_row_clear_of_an_end_inset() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..40).map(|k| (k, 40.0)).collect();
    let (list, _) = keyed_measured_list_anchored(&mut backend, rows, 40.0, Some(end_anchor())).await;
    set_inset(&mut backend, &list, 0.0, 60.0);
    sleep_ms(50).await;
    assert!(list_at_end(&list), "pinned: {} of {}", list.scroll_top(), list.scroll_height());
    assert_eq!(keyed_row_top(&list, 39), 100.0, "the last row ends 60 above the bottom");
    assert_eq!(list.scroll_height(), 40 * 40 + 60, "the inset is scroll range");

    set_inset(&mut backend, &list, 0.0, 100.0);
    sleep_ms(50).await;
    assert!(list_at_end(&list), "still pinned as the inset grew");
    assert_eq!(keyed_row_top(&list, 39), 60.0);
    list.remove();
}

/// A start inset moves the rows down by itself; a scrolled-up reader keeps
/// the rows in view where they are, and offsets count from the inset's top.
#[wasm_bindgen_test]
async fn a_flat_lists_start_inset_keeps_a_scrolled_up_readers_rows() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..40).map(|k| (k, 40.0)).collect();
    let (list, _) = keyed_measured_list_anchored(&mut backend, rows, 40.0, Some(end_anchor())).await;
    sleep_ms(30).await;
    scroll_list_to(&list, 600);
    sleep_ms(30).await;
    assert_eq!(keyed_row_top(&list, 19), 160.0);
    set_inset(&mut backend, &list, 30.0, 0.0);
    sleep_ms(50).await;
    assert_eq!(keyed_row_top(&list, 19), 160.0, "the rows in view hold");
    assert_eq!(list.scroll_top(), 630, "the offset moved with them");
    list.remove();
}

/// Short content sits against the end inset, with nothing to scroll.
#[wasm_bindgen_test]
async fn an_end_anchored_flat_list_sits_short_content_against_its_end_inset() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let (list, _) =
        keyed_measured_list_anchored(&mut backend, vec![(0, 40.0), (1, 40.0)], 40.0, Some(end_anchor())).await;
    set_inset(&mut backend, &list, 10.0, 50.0);
    sleep_ms(50).await;
    assert_eq!(keyed_row_top(&list, 1), 110.0, "the last row ends 50 above the bottom");
    assert_eq!(keyed_row_top(&list, 0), 70.0);
    assert_eq!(list.scroll_height(), 200, "no scroll range");
    list.remove();
}

/// A start-anchored list counts the inset too: its first row opens below
/// the start inset, and the end inset is reachable past its last row.
#[wasm_bindgen_test]
async fn a_start_anchored_flat_list_counts_its_content_inset() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..40).map(|k| (k, 40.0)).collect();
    let (list, _) = keyed_measured_list_anchored(&mut backend, rows, 40.0, None).await;
    set_inset(&mut backend, &list, 24.0, 60.0);
    sleep_ms(50).await;
    assert_eq!(list.scroll_top(), 0);
    assert_eq!(keyed_row_top(&list, 0), 24.0, "row 0 sits below the start inset");
    assert_eq!(list.scroll_height(), 24 + 40 * 40 + 60);
    scroll_list_to(&list, list.scroll_height() - 200);
    sleep_ms(50).await;
    assert_eq!(keyed_row_top(&list, 39), 100.0, "the end inset follows the last row");
    list.remove();
}

/// `on_start_reached` fires on arriving near index 0 (once, re-armed on
/// leaving); `on_at_end` reports the opening state, then each change.
#[wasm_bindgen_test]
async fn an_end_anchored_flat_list_reports_its_edges() {
    use std::cell::RefCell;
    use std::rc::Rc;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let starts = Rc::new(RefCell::new(0u32));
    let ends = Rc::new(RefCell::new(Vec::new()));
    let (s, e) = (starts.clone(), ends.clone());
    let anchor = runtime_shared::primitives::virtualizer_anchor::VirtualizerAnchor {
        anchor: runtime_shared::ListAnchor::End,
        on_start_reached: Some(Rc::new(move || *s.borrow_mut() += 1)),
        start_reached_threshold: 100.0,
        on_at_end: Some(Rc::new(move |v| e.borrow_mut().push(v))),
    };
    let rows = (0..40).map(|k| (k, 40.0)).collect();
    let (list, _) = keyed_measured_list_anchored(&mut backend, rows, 40.0, Some(anchor)).await;
    sleep_ms(30).await;
    assert_eq!(*ends.borrow(), vec![true], "reported pinned on opening");
    assert_eq!(*starts.borrow(), 0);

    scroll_list_to(&list, 50);
    sleep_ms(30).await;
    assert_eq!(*starts.borrow(), 1, "arrived near the start");
    assert_eq!(*ends.borrow(), vec![true, false]);
    scroll_list_to(&list, 0);
    sleep_ms(30).await;
    assert_eq!(*starts.borrow(), 1, "once per arrival");

    scroll_list_to(&list, 1400);
    sleep_ms(30).await;
    assert_eq!(*ends.borrow(), vec![true, false, true], "pinned again");
    list.remove();
}

/// The handle: `scroll_to_end` re-pins, and `is_at_end` reads the DOM.
#[wasm_bindgen_test]
async fn an_end_anchored_flat_list_handle_scrolls_to_the_end() {
    use runtime_shared::primitives::virtualizer::VirtualizerOps;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..40).map(|k| (k, 40.0)).collect();
    let (list, rows) = keyed_measured_list_anchored(&mut backend, rows, 40.0, Some(end_anchor())).await;
    sleep_ms(30).await;
    let ops = &crate::primitives::virtualizer::WEB_VIRTUALIZER_OPS;
    scroll_list_to(&list, 100);
    sleep_ms(30).await;
    assert!(!ops.is_at_end(&list));
    ops.scroll_to_end(&list);
    // Pinned at once, before its scroll event: a page arriving now follows.
    append_rows(&mut backend, &list, &rows, [(40, 40.0)]);
    sleep_ms(50).await;
    assert!(ops.is_at_end(&list));
    assert!(list_at_end(&list));
    assert_eq!(keyed_row_top(&list, 40), 160.0);
    list.remove();
}

// ---------------------------------------------------------------------------
// Corrections while the reader is scrolling (LumiTask #2897). On iOS WebKit
// any `scrollTop` write stops a fling, and rows are measured as they scroll
// in, so the list keeps the reader's place mid-gesture by moving the content
// (its slack) and settles with one write once the reader stops.
// ---------------------------------------------------------------------------

/// Count writes to `list.scrollTop` from now on, in `window.__scrollTopWrites`
/// once `count_scroll_top_writes(true)` turns counting on. Reads and writes
/// still reach the element's own property.
fn spy_on_scroll_top(list: &web_glue::dom::HtmlElement) {
    let install = web_glue::js::Function::new_with_args(
        "el",
        "const d = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollTop');
         window.__scrollTopWrites = 0;
         window.__scrollTopCounting = false;
         Object.defineProperty(el, 'scrollTop', {
             configurable: true,
             get() { return d.get.call(this); },
             set(v) { if (window.__scrollTopCounting) window.__scrollTopWrites++; d.set.call(this, v); },
         });",
    );
    install.call1(&web_glue::JsValue::NULL, list.as_ref()).unwrap();
}

fn count_scroll_top_writes(on: bool) {
    let window = web_glue::dom::window().unwrap();
    web_glue::js::Reflect::set(&window, &web_glue::JsValue::from_str("__scrollTopCounting"), &web_glue::JsValue::from_bool(on)).unwrap();
}

fn scroll_top_writes() -> u32 {
    let window = web_glue::dom::window().unwrap();
    web_glue::js::Reflect::get(&window, &web_glue::JsValue::from_str("__scrollTopWrites"))
        .unwrap()
        .as_f64()
        .unwrap_or(0.0) as u32
}

fn fire_event(list: &web_glue::dom::HtmlElement, kind: &str) {
    list.dispatch_event(&web_glue::dom::Event::new(kind).unwrap()).unwrap();
}

/// The reader drags the list to `y`: the browser moves it (not counted as
/// the list's own write) and fires `scroll`.
fn drag_list_to(list: &web_glue::dom::HtmlElement, y: i32) {
    count_scroll_top_writes(false);
    list.set_scroll_top(y);
    count_scroll_top_writes(true);
    fire_event(list, "scroll");
}

/// The mounted row keys in view (keys `0..count`), each with its top.
fn rows_in_view(list: &web_glue::dom::HtmlElement, count: u64) -> Vec<(u64, f64)> {
    let viewport = list.client_height() as f64;
    (0..count)
        .filter(|k| list.query_selector(&format!("[data-key=\"{k}\"]")).unwrap().is_some())
        .map(|k| (k, keyed_row_top(list, k)))
        .filter(|&(_, top)| top < viewport && top > -20.0)
        .collect()
}

fn spacer_margin_top(list: &web_glue::dom::HtmlElement) -> String {
    let spacer: web_glue::dom::HtmlElement = list.first_element_child().expect("the spacer").unchecked_into();
    spacer.style().get_property_value("margin-top").unwrap()
}

/// What the reader sees after dragging the list `by` px toward its start
/// and letting its rows measure: the rows in view with their tops, and the
/// offset the list reports. With `touching`, the drag is a touch held down
/// (mid-fling); without, the move is programmatic and the list may write
/// `scrollTop` as it always has. Also returns the list and how many times
/// it wrote `scrollTop` after the drag.
async fn drag_and_measure(
    anchor: Option<runtime_shared::primitives::virtualizer_anchor::VirtualizerAnchor>,
    start: Option<i32>,
    by: i32,
    touching: bool,
) -> (web_glue::dom::HtmlElement, Vec<(u64, f64)>, f32, u32) {
    use runtime_shared::primitives::virtualizer::VirtualizerOps;
    let mut backend = WebBackend::new("#app");
    // Rows estimated at 60 that measure 20: every row scrolling in corrects.
    let rows = (0..200).map(|k| (k, 20.0)).collect();
    let (list, _) = keyed_measured_list_anchored(&mut backend, rows, 60.0, anchor).await;
    if let Some(y) = start {
        scroll_list_to(&list, y);
    }
    sleep_ms(300).await;
    spy_on_scroll_top(&list);
    if touching {
        fire_event(&list, "touchstart");
    }
    drag_list_to(&list, list.scroll_top() - by);
    sleep_ms(60).await;
    let ops = &crate::primitives::virtualizer::WEB_VIRTUALIZER_OPS;
    (list.clone(), rows_in_view(&list, 200), ops.scroll_offset(&list).1, scroll_top_writes())
}

/// REGRESSION TEST (LumiTask #2897).
///
/// Flung toward older rows, an end-anchored list restored the reader's place
/// after each row measured on its way in by writing `scrollTop`, which on
/// iOS Safari stops the fling: it went about eight rows and stopped. While a
/// touch is down nothing writes `scrollTop`, and the reader sees exactly
/// what the same list shows after the same move made with no gesture, at
/// the same reported offset. After the reader lets go and scrolling goes
/// quiet, one write settles it and nothing on screen moves.
#[wasm_bindgen_test]
async fn regression_web_end_anchored_flat_list_never_writes_scroll_top_mid_fling() {
    use runtime_shared::primitives::virtualizer::VirtualizerOps;
    install_mount();
    let (plain, want_rows, want_offset, _) = drag_and_measure(Some(end_anchor()), None, 1000, false).await;
    plain.remove();
    let (list, rows, offset, writes) = drag_and_measure(Some(end_anchor()), None, 1000, true).await;
    assert_eq!(writes, 0, "no scrollTop write while the reader is touching");
    assert_eq!(rows, want_rows, "the rows in view sit as they do with no gesture");
    assert_eq!(offset, want_offset, "and the offset reads the same");
    assert!(
        (offset - list.scroll_top() as f32).abs() > 1.0,
        "the content moved instead of the viewport, and the offset leaves that out"
    );

    fire_event(&list, "touchend");
    sleep_ms(300).await;
    assert_eq!(scroll_top_writes(), 1, "one write settles it once the reader stops");
    assert_eq!(spacer_margin_top(&list), "0px", "the slack is folded back");
    assert_eq!(rows_in_view(&list, 200), want_rows, "and nothing on screen moved");
    let ops = &crate::primitives::virtualizer::WEB_VIRTUALIZER_OPS;
    assert_eq!(ops.scroll_offset(&list).1, want_offset);
    list.remove();
}

/// The start-anchored twin: flung up from deep in the list, the rows above
/// the reader are measured on the way in with no write.
#[wasm_bindgen_test]
async fn a_start_anchored_flat_list_never_writes_scroll_top_mid_fling() {
    use runtime_shared::primitives::virtualizer::VirtualizerOps;
    install_mount();
    let (plain, want_rows, want_offset, _) = drag_and_measure(None, Some(9000), 1000, false).await;
    plain.remove();
    let (list, rows, offset, writes) = drag_and_measure(None, Some(9000), 1000, true).await;
    assert_eq!(writes, 0, "no scrollTop write while the reader is touching");
    assert_eq!(rows, want_rows, "the rows in view sit as they do with no gesture");
    assert_eq!(offset, want_offset);

    fire_event(&list, "touchend");
    sleep_ms(300).await;
    assert_eq!(scroll_top_writes(), 1);
    assert_eq!(spacer_margin_top(&list), "0px");
    assert_eq!(rows_in_view(&list, 200), want_rows);
    let ops = &crate::primitives::virtualizer::WEB_VIRTUALIZER_OPS;
    assert_eq!(ops.scroll_offset(&list).1, want_offset);
    list.remove();
}

/// The slack's band never reaches the viewport: a reader dragging toward the
/// top settles within a viewport of it, and row 0 is where it belongs.
#[wasm_bindgen_test]
async fn an_end_anchored_flat_list_settles_its_slack_near_the_top() {
    use runtime_shared::primitives::virtualizer::VirtualizerOps;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rows = (0..200).map(|k| (k, 20.0)).collect();
    let (list, _) = keyed_measured_list_anchored(&mut backend, rows, 60.0, Some(end_anchor())).await;
    sleep_ms(30).await;
    let ops = &crate::primitives::virtualizer::WEB_VIRTUALIZER_OPS;
    spy_on_scroll_top(&list);

    fire_event(&list, "touchstart");
    drag_list_to(&list, list.scroll_top() - 1000);
    sleep_ms(60).await;
    assert_ne!(spacer_margin_top(&list), "0px", "mid-drag the list holds some slack");
    // Still touching: the drag reaches the top of the content.
    for _ in 0..40 {
        let logical = ops.scroll_offset(&list).1 as i32;
        if logical <= 0 {
            break;
        }
        let slack = list.scroll_top() - logical;
        drag_list_to(&list, slack + (logical - 600).max(0));
        sleep_ms(30).await;
    }
    assert_eq!(spacer_margin_top(&list), "0px", "settled before the band came into view");
    assert_eq!(ops.scroll_offset(&list).1, list.scroll_top() as f32);
    drag_list_to(&list, 0);
    sleep_ms(60).await;
    assert_eq!(keyed_row_top(&list, 0), 0.0, "row 0 starts the content");
    fire_event(&list, "touchend");
    list.remove();
}

/// REGRESSION TEST — the 2-D twin of the row-order test above: virtual-grid
/// cells sit in row-major DOM order, not the order they scrolled in.
#[wasm_bindgen_test]
async fn regression_web_virtual_grid_cells_keep_row_major_order_after_scrolling_back() {
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let mount_doc = doc.clone();
    let callbacks = runtime_shared::primitives::virtual_grid::GridCallbacks::<web_glue::dom::Node> {
        col_count: Rc::new(|| 3usize),
        row_count: Rc::new(|| 100usize),
        col_width: Rc::new(|_| 50.0_f32),
        row_height: Rc::new(|_| 40.0_f32),
        cell_key: Rc::new(|c, r| (r * 3 + c) as u64),
        mount_cell: Rc::new(move |c, r| {
            let el = mount_doc.create_element("div").unwrap();
            let _ = el.set_attribute("data-cell", &(r * 3 + c).to_string());
            (el.unchecked_into(), (r * 3 + c) as u64)
        }),
        release_cell: Rc::new(|_| {}),
        on_scroll: None,
    };
    let grid = crate::primitives::virtual_grid::create(&mut backend, callbacks, 0.01);
    let grid_el: web_glue::dom::HtmlElement = grid.clone().unchecked_into();
    let _ = grid_el.set_attribute("style", "height: 200px; width: 150px; overflow: auto;");
    doc.body().unwrap().append_child(&grid_el).unwrap();
    sleep_ms(20).await;

    let scroll_to = |y: f64| {
        grid_el.set_scroll_top(y as i32);
        let ev = web_glue::dom::Event::new("scroll").unwrap();
        grid_el.dispatch_event(&ev).unwrap();
    };
    scroll_to(2000.0);
    sleep_ms(20).await;
    scroll_to(1800.0);
    sleep_ms(20).await;

    // Document order: each row's cells sit in that row's element.
    let cells = grid_el.query_selector_all("[data-cell]").unwrap();
    let order: Vec<u32> = (0..cells.length())
        .filter_map(|i| cells.item(i))
        .filter_map(|c| c.dyn_into::<web_glue::dom::Element>().ok())
        .filter_map(|c| c.get_attribute("data-cell"))
        .map(|c| c.parse().unwrap())
        .collect();
    assert!(order.len() > 3, "a window of cells is mounted: {order:?}");
    let mut sorted = order.clone();
    sorted.sort_unstable();
    assert_eq!(order, sorted, "cells sit in row-major order, not mount order");
    grid_el.remove();
}

/// `VirtualGridHandle::keep_row_mounted` on the web grid: the kept row's
/// cells stay the SAME connected nodes however far the grid scrolls (a
/// drag that started in one keeps its pointer capture only while its node
/// is never removed), and are released once the row is let go. Without the
/// kept row, scrolling away removes them — the control half.
#[wasm_bindgen_test]
async fn virtual_grid_kept_row_stays_mounted_while_scrolled_away() {
    use runtime_shared::primitives::virtual_grid::VirtualGridOps;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let mount_doc = doc.clone();
    let callbacks = runtime_shared::primitives::virtual_grid::GridCallbacks::<web_glue::dom::Node> {
        col_count: Rc::new(|| 3usize),
        row_count: Rc::new(|| 100usize),
        col_width: Rc::new(|_| 50.0_f32),
        row_height: Rc::new(|_| 40.0_f32),
        cell_key: Rc::new(|c, r| (r * 3 + c) as u64),
        mount_cell: Rc::new(move |c, r| {
            let el = mount_doc.create_element("div").unwrap();
            let _ = el.set_attribute("data-cell", &format!("{c}:{r}"));
            (el.unchecked_into(), (r * 3 + c) as u64)
        }),
        release_cell: Rc::new(|_| {}),
        on_scroll: None,
    };
    let grid = crate::primitives::virtual_grid::create(&mut backend, callbacks, 0.01);
    let grid_el: web_glue::dom::HtmlElement = grid.clone().unchecked_into();
    let _ = grid_el.set_attribute("style", "height: 200px; width: 150px; overflow: auto;");
    doc.body().unwrap().append_child(&grid_el).unwrap();
    sleep_ms(20).await;

    let scroll_to = |y: f64| {
        grid_el.set_scroll_top(y as i32);
        let ev = web_glue::dom::Event::new("scroll").unwrap();
        grid_el.dispatch_event(&ev).unwrap();
    };
    let cell = |c: usize, r: usize| grid_el.query_selector(&format!("[data-cell=\"{c}:{r}\"]")).unwrap();
    let ops = crate::primitives::virtual_grid::WebVirtualGridOps;

    let held: web_glue::dom::Node = cell(1, 2).expect("row 2 is in view").unchecked_into();
    ops.keep_row_mounted(&grid_el, Some(2));
    sleep_ms(20).await;
    scroll_to(2000.0);
    sleep_ms(20).await;
    let now = cell(1, 2).expect("the kept row is still mounted far from the window");
    let now: web_glue::dom::Node = now.unchecked_into();
    assert!(now.is_same_node(Some(&held)), "the same node, never re-created");
    assert!(grid_el.contains(Some(&held)));
    // The kept row is the held one: its row stacks over the other rows'
    // cells (a frozen cell's inline 1) and under the frozen bands (3), so
    // a row dragged down does not slide under the rows it crosses.
    let row_z = |r: usize| {
        let row: web_glue::dom::HtmlElement =
            grid_el.query_selector(&format!("[data-virtual-grid-row=\"{r}\"]")).unwrap().expect("row").unchecked_into();
        row.style().get_property_value("z-index").unwrap()
    };
    assert_eq!(row_z(2), "2", "the kept row is raised");
    assert_eq!(row_z(50), "", "the others are not");
    assert!(cell(1, 50).is_some(), "the window followed the scroll");

    ops.keep_row_mounted(&grid_el, None);
    sleep_ms(20).await;
    assert!(cell(1, 2).is_none(), "let go, the row leaves with the window");
    assert!(!grid_el.contains(Some(&held)));

    // Control: scrolled away with nothing kept, a row is dropped.
    scroll_to(0.0);
    sleep_ms(20).await;
    assert!(cell(1, 2).is_some());
    scroll_to(2000.0);
    sleep_ms(20).await;
    assert!(cell(1, 2).is_none());
    grid_el.remove();
}

/// `VirtualGridHandle::keep_col_mounted` on the web grid, the column twin:
/// the kept column's cells stay the same nodes, in every mounted row,
/// however far the grid scrolls sideways, and go once it is let go.
#[wasm_bindgen_test]
async fn virtual_grid_kept_col_stays_mounted_while_scrolled_away() {
    use runtime_shared::primitives::virtual_grid::VirtualGridOps;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let mount_doc = doc.clone();
    let callbacks = runtime_shared::primitives::virtual_grid::GridCallbacks::<web_glue::dom::Node> {
        col_count: Rc::new(|| 100usize),
        row_count: Rc::new(|| 3usize),
        col_width: Rc::new(|_| 50.0_f32),
        row_height: Rc::new(|_| 40.0_f32),
        cell_key: Rc::new(|c, r| (r * 100 + c) as u64),
        mount_cell: Rc::new(move |c, r| {
            let el = mount_doc.create_element("div").unwrap();
            let _ = el.set_attribute("data-cell", &format!("{c}:{r}"));
            (el.unchecked_into(), (r * 100 + c) as u64)
        }),
        release_cell: Rc::new(|_| {}),
        on_scroll: None,
    };
    let grid = crate::primitives::virtual_grid::create(&mut backend, callbacks, 0.01);
    let grid_el: web_glue::dom::HtmlElement = grid.clone().unchecked_into();
    let _ = grid_el.set_attribute("style", "height: 120px; width: 150px; overflow: auto;");
    doc.body().unwrap().append_child(&grid_el).unwrap();
    sleep_ms(20).await;

    let scroll_to = |x: f64| {
        grid_el.set_scroll_left(x as i32);
        let ev = web_glue::dom::Event::new("scroll").unwrap();
        grid_el.dispatch_event(&ev).unwrap();
    };
    let cell = |c: usize, r: usize| grid_el.query_selector(&format!("[data-cell=\"{c}:{r}\"]")).unwrap();
    let ops = crate::primitives::virtual_grid::WebVirtualGridOps;

    let held: Vec<web_glue::dom::Node> =
        (0..3).map(|r| cell(1, r).expect("column 1 is in view").unchecked_into()).collect();
    ops.keep_col_mounted(&grid_el, Some(1));
    sleep_ms(20).await;
    scroll_to(2500.0);
    sleep_ms(20).await;
    for (r, node) in held.iter().enumerate() {
        let now: web_glue::dom::Node = cell(1, r).expect("the kept column is still mounted").unchecked_into();
        assert!(now.is_same_node(Some(node)), "row {r}: the same node, never re-created");
    }
    assert!(cell(50, 1).is_some(), "the window followed the scroll");

    ops.keep_col_mounted(&grid_el, None);
    sleep_ms(20).await;
    assert!(cell(1, 1).is_none(), "let go, the column leaves with the window");

    // Control: scrolled away with nothing kept, a column is dropped.
    scroll_to(0.0);
    sleep_ms(20).await;
    assert!(cell(1, 1).is_some());
    scroll_to(2500.0);
    sleep_ms(20).await;
    assert!(cell(1, 1).is_none());
    grid_el.remove();
}

/// Frozen panes on the web grid: after scrolling on both axes, the header
/// row is held at the grid's top edge, the left pin at its left edge, the
/// right pin at its right edge, and the corner at the top-left — the CSS
/// sticky rule `GridMetrics::display_origin` defines. A grid that windowed
/// the frozen rows like any other would have dropped the header as soon as
/// row 0 scrolled out.
#[wasm_bindgen_test]
async fn virtual_grid_frozen_panes_hold_at_the_edges_while_scrolling() {
    use runtime_shared::primitives::virtual_grid::FrozenPanes;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let mount_doc = doc.clone();
    let width = Rc::new(std::cell::Cell::new(80.0_f32));
    let w = width.clone();
    let callbacks = runtime_shared::primitives::virtual_grid::GridCallbacks::<web_glue::dom::Node> {
        col_count: Rc::new(|| 10usize),
        row_count: Rc::new(|| 100usize),
        col_width: Rc::new(move |_| w.get()),
        row_height: Rc::new(|_| 40.0_f32),
        cell_key: Rc::new(|c, r| (r * 10 + c) as u64),
        mount_cell: Rc::new(move |c, r| {
            let el = mount_doc.create_element("div").unwrap();
            let _ = el.set_attribute("data-cell", &format!("{c},{r}"));
            (el.unchecked_into(), (r * 10 + c) as u64)
        }),
        release_cell: Rc::new(|_| {}),
        on_scroll: None,
    };
    let grid = crate::primitives::virtual_grid::create(&mut backend, callbacks, 0.0);
    crate::primitives::virtual_grid::set_frozen(
        &mut backend,
        &grid,
        FrozenPanes { top: 1, left: 1, right: 1, ..FrozenPanes::NONE },
    );
    let grid_el: web_glue::dom::HtmlElement = grid.clone().unchecked_into();
    // No scrollbars take room, so the scrollport is exactly 300 x 200.
    let _ = grid_el.set_attribute(
        "style",
        "position: absolute; left: 0; top: 0; height: 200px; width: 300px; overflow: auto; scrollbar-width: none;",
    );
    doc.body().unwrap().append_child(&grid_el).unwrap();
    sleep_ms(20).await;

    let scroll = |x: i32, y: i32| {
        grid_el.set_scroll_left(x);
        grid_el.set_scroll_top(y);
        let ev = web_glue::dom::Event::new("scroll").unwrap();
        grid_el.dispatch_event(&ev).unwrap();
    };
    scroll(240, 2000);
    sleep_ms(30).await;

    let origin = grid_el.get_bounding_client_rect();
    let rect = |c: usize, r: usize| {
        let el = grid_el
            .query_selector(&format!("[data-cell=\"{c},{r}\"]"))
            .unwrap()
            .unwrap_or_else(|| panic!("cell {c},{r} is mounted"));
        let b = el.get_bounding_client_rect();
        ((b.left() - origin.left()).round(), (b.top() - origin.top()).round(), b.width().round())
    };
    // Scrolled to x=240 (col 3), y=2000 (row 50).
    assert_eq!(rect(0, 0), (0.0, 0.0, 80.0), "the corner holds at the top-left");
    assert_eq!(rect(4, 0), (80.0, 0.0, 80.0), "the header scrolls sideways, held at the top");
    assert_eq!(rect(0, 52), (0.0, 80.0, 80.0), "the left pin scrolls down, held at the left");
    assert_eq!(rect(9, 52), (220.0, 80.0, 80.0), "the right pin is held at the right edge");
    assert_eq!(rect(4, 52), (80.0, 80.0, 80.0), "a body cell scrolls with the content");

    // `scroll_to_cell` lands a row just under the frozen header, and a
    // column just right of the frozen left column.
    let handle = crate::primitives::virtual_grid::make_handle(&grid);
    handle.scroll_to_cell(5, 60);
    sleep_ms(30).await;
    assert_eq!((grid_el.scroll_left(), grid_el.scroll_top()), (320, 2360));

    // A width change re-places the cells that survive it, frozen ones
    // included (the right pin sticks at an offset from the content's far
    // edge, which moved).
    width.set(100.0);
    crate::primitives::virtual_grid::data_changed(&mut backend, &grid);
    sleep_ms(30).await;
    let (x, _, w) = rect(9, 60);
    assert_eq!((x, w), (200.0, 100.0), "the right pin re-placed at the new width");
    assert_eq!(rect(0, 0).2, 100.0, "the corner takes the new width");

    crate::primitives::virtual_grid::release(&mut backend, &grid);
    grid_el.remove();
}

/// Regression (CrewForge): a virtualized idea-ui `Table` read as a flat
/// `list > generic` — no row to find with `getByRole('row')`, no cell
/// with `getByRole('cell', { name })`. Frozen cells sat in sticky layers
/// apart from their rows, so no element could be a row. In table mode
/// every mounted row is one `role=row` element holding all its cells,
/// pinned ones included, in column order; header cells are
/// `columnheader`; indices and counts describe the rows not mounted.
#[wasm_bindgen_test]
async fn regression_virtual_grid_table_has_rows_holding_their_cells() {
    use runtime_shared::primitives::virtual_grid::FrozenPanes;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let mount_doc = doc.clone();
    let callbacks = runtime_shared::primitives::virtual_grid::GridCallbacks::<web_glue::dom::Node> {
        col_count: Rc::new(|| 10usize),
        row_count: Rc::new(|| 100usize),
        col_width: Rc::new(|_| 80.0_f32),
        row_height: Rc::new(|_| 40.0_f32),
        cell_key: Rc::new(|c, r| (r * 10 + c) as u64),
        mount_cell: Rc::new(move |c, r| {
            let el = mount_doc.create_element("div").unwrap();
            let _ = el.set_attribute("data-cell", &format!("{c},{r}"));
            (el.unchecked_into(), (r * 10 + c) as u64)
        }),
        release_cell: Rc::new(|_| {}),
        on_scroll: None,
    };
    let grid = crate::primitives::virtual_grid::create(&mut backend, callbacks, 0.0);
    crate::primitives::virtual_grid::set_table(&mut backend, &grid);
    crate::primitives::virtual_grid::set_frozen(
        &mut backend,
        &grid,
        FrozenPanes { top: 1, left: 1, right: 1, ..FrozenPanes::NONE },
    );
    let grid_el: web_glue::dom::HtmlElement = grid.clone().unchecked_into();
    let _ = grid_el.set_attribute(
        "style",
        "position: absolute; left: 0; top: 0; height: 200px; width: 300px; overflow: auto; scrollbar-width: none;",
    );
    doc.body().unwrap().append_child(&grid_el).unwrap();
    sleep_ms(20).await;
    grid_el.set_scroll_left(240);
    grid_el.set_scroll_top(2000);
    grid_el.dispatch_event(&web_glue::dom::Event::new("scroll").unwrap()).unwrap();
    sleep_ms(30).await;

    assert_eq!(grid_el.get_attribute("aria-rowcount").as_deref(), Some("100"));
    assert_eq!(grid_el.get_attribute("aria-colcount").as_deref(), Some("10"));

    let all = |el: &web_glue::dom::Element, sel: &str| -> Vec<web_glue::dom::Element> {
        let list = el.query_selector_all(sel).unwrap();
        (0..list.length())
            .filter_map(|i| list.item(i))
            .filter_map(|n| n.dyn_into::<web_glue::dom::Element>().ok())
            .collect()
    };
    let grid_elem: &web_glue::dom::Element = grid_el.as_ref();
    let rows = all(grid_elem, "[role=row]");
    let indices: Vec<u32> =
        rows.iter().map(|r| r.get_attribute("aria-rowindex").unwrap().parse().unwrap()).collect();
    let mut sorted = indices.clone();
    sorted.sort_unstable();
    assert_eq!(indices, sorted, "rows in document order, the header first: {indices:?}");
    assert_eq!(indices[0], 1, "the header row is mounted");
    assert!(indices.contains(&53), "the scrolled-to rows are mounted: {indices:?}");

    // Every mounted cell is inside ITS row, the pinned ones included.
    for cell in all(grid_elem, "[data-cell]") {
        let at = cell.get_attribute("data-cell").unwrap();
        let (c, r) = at.split_once(',').unwrap();
        let (c, r): (u32, u32) = (c.parse().unwrap(), r.parse().unwrap());
        let row = cell.closest("[role=row]").unwrap().unwrap_or_else(|| panic!("cell {at} is in a row"));
        assert_eq!(row.get_attribute("aria-rowindex"), Some((r + 1).to_string()), "cell {at}");
        assert_eq!(cell.get_attribute("aria-colindex"), Some((c + 1).to_string()), "cell {at}");
        let want = if r == 0 { "columnheader" } else { "cell" };
        assert_eq!(cell.get_attribute("role").as_deref(), Some(want), "cell {at}");
    }

    // A body row holds its cells in column order: left pin, the scrolled
    // window, right pin.
    let row53 = rows.iter().find(|r| r.get_attribute("aria-rowindex").as_deref() == Some("53")).unwrap();
    let cols: Vec<u32> = all(row53, "[role=cell]")
        .iter()
        .map(|c| c.get_attribute("aria-colindex").unwrap().parse().unwrap())
        .collect();
    assert_eq!(cols.first(), Some(&1), "the left pin: {cols:?}");
    assert_eq!(cols.last(), Some(&10), "the right pin: {cols:?}");
    let mut sorted = cols.clone();
    sorted.sort_unstable();
    assert_eq!(cols, sorted, "column order: {cols:?}");

    crate::primitives::virtual_grid::release(&mut backend, &grid);
    grid_el.remove();
}

/// Cell reuse on the web grid: after a jump, the cells that left are the
/// cells that come back — rebound to the new positions and placed there —
/// and only the shortfall is built. Nothing is released while a parked cell
/// is still wanted.
#[wasm_bindgen_test]
async fn virtual_grid_reuses_cells_that_scroll_away() {
    use runtime_shared::primitives::virtual_grid::GridRecycling;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let mount_doc = doc.clone();
    let mounts = Rc::new(Cell::new(0usize));
    let releases = Rc::new(Cell::new(0usize));
    let (m, rl) = (mounts.clone(), releases.clone());
    let callbacks = runtime_shared::primitives::virtual_grid::GridCallbacks::<web_glue::dom::Node> {
        col_count: Rc::new(|| 3usize),
        row_count: Rc::new(|| 1000usize),
        col_width: Rc::new(|_| 50.0_f32),
        row_height: Rc::new(|_| 40.0_f32),
        cell_key: Rc::new(|c, r| (r * 3 + c) as u64),
        mount_cell: Rc::new(move |c, r| {
            m.set(m.get() + 1);
            let el = mount_doc.create_element("div").unwrap();
            let _ = el.set_attribute("data-cell", &format!("{c},{r}"));
            let id = m.get() as u64;
            (el.unchecked_into(), id)
        }),
        release_cell: Rc::new(move |_| rl.set(rl.get() + 1)),
        on_scroll: None,
    };
    let grid = crate::primitives::virtual_grid::create(&mut backend, callbacks, 0.0);
    let rebinds: Rc<RefCell<Vec<(u64, usize, usize)>>> = Rc::new(RefCell::new(Vec::new()));
    let log = rebinds.clone();
    crate::primitives::virtual_grid::set_recycling(
        &mut backend,
        &grid,
        GridRecycling {
            reuse_class: Rc::new(|c, _| c as u64),
            rebind_cell: Rc::new(move |id, c, r| log.borrow_mut().push((id, c, r))),
        },
    );
    let grid_el: web_glue::dom::HtmlElement = grid.clone().unchecked_into();
    let _ = grid_el.set_attribute("style", "position: absolute; left: 0; top: 0; height: 200px; width: 150px; overflow: auto; scrollbar-width: none;");
    doc.body().unwrap().append_child(&grid_el).unwrap();
    sleep_ms(20).await;
    let first = mounts.get();
    assert!(first > 0);

    grid_el.set_scroll_top(20_000);
    grid_el.dispatch_event(&web_glue::dom::Event::new("scroll").unwrap()).unwrap();
    sleep_ms(30).await;

    assert_eq!(mounts.get(), first, "the new window reused every cell that left");
    assert_eq!(releases.get(), 0, "nothing released");
    assert_eq!(rebinds.borrow().len(), first, "each parked cell rebound once");
    let origin = grid_el.get_bounding_client_rect();
    // The cells now sit at the rows the window shows (rows 500.. at 40px).
    let tops: Vec<f64> = (0..grid_el.query_selector_all("[data-cell]").unwrap().length())
        .filter_map(|i| grid_el.query_selector_all("[data-cell]").unwrap().item(i))
        .map(|n| {
            let el: web_glue::dom::Element = n.unchecked_into();
            el.get_bounding_client_rect().top() - origin.top()
        })
        .collect();
    assert!(tops.iter().all(|t| *t >= -40.0 && *t <= 240.0), "every reused cell is placed in view: {tops:?}");

    crate::primitives::virtual_grid::release(&mut backend, &grid);
    grid_el.remove();
}

/// Regression (LumiTask #166): reuse classes near `u64::MAX` collided. The
/// class crossed into JS as an `f64`, which cannot tell `u64::MAX - c` from
/// `u64::MAX - c - 1`, so every column's class became one pool key and a cell
/// built for one column was rebound to another. idea-ui's virtualized `Table`
/// gives each header cell the class `u64::MAX - c`, and its labels landed on
/// the wrong columns after a sideways scroll. A cell may only be reused for
/// its own class: here every column has a class of its own, so a window of new
/// columns reuses nothing.
#[wasm_bindgen_test]
async fn regression_virtual_grid_reuse_classes_near_u64_max_stay_apart() {
    use runtime_shared::primitives::virtual_grid::GridRecycling;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let mount_doc = doc.clone();
    let mounts = Rc::new(Cell::new(0usize));
    let built_for: Rc<RefCell<Vec<usize>>> = Rc::default();
    let (m, b) = (mounts.clone(), built_for.clone());
    let callbacks = runtime_shared::primitives::virtual_grid::GridCallbacks::<web_glue::dom::Node> {
        col_count: Rc::new(|| 40usize),
        row_count: Rc::new(|| 1usize),
        col_width: Rc::new(|_| 50.0_f32),
        row_height: Rc::new(|_| 40.0_f32),
        cell_key: Rc::new(|c, r| (r * 40 + c) as u64),
        mount_cell: Rc::new(move |c, _| {
            m.set(m.get() + 1);
            b.borrow_mut().push(c);
            let el = mount_doc.create_element("div").unwrap();
            (el.unchecked_into(), m.get() as u64)
        }),
        release_cell: Rc::new(|_| {}),
        on_scroll: None,
    };
    let grid = crate::primitives::virtual_grid::create(&mut backend, callbacks, 0.0);
    let rebinds: Rc<RefCell<Vec<(u64, usize)>>> = Rc::default();
    let log = rebinds.clone();
    crate::primitives::virtual_grid::set_recycling(
        &mut backend,
        &grid,
        GridRecycling {
            reuse_class: Rc::new(|c, _| u64::MAX - c as u64),
            rebind_cell: Rc::new(move |id, c, _| log.borrow_mut().push((id, c))),
        },
    );
    let grid_el: web_glue::dom::HtmlElement = grid.clone().unchecked_into();
    let _ = grid_el.set_attribute("style", "position: absolute; left: 0; top: 0; height: 40px; width: 150px; overflow: auto; scrollbar-width: none;");
    doc.body().unwrap().append_child(&grid_el).unwrap();
    sleep_ms(20).await;

    grid_el.set_scroll_left(1_000);
    grid_el.dispatch_event(&web_glue::dom::Event::new("scroll").unwrap()).unwrap();
    sleep_ms(30).await;

    let crossed: Vec<(usize, usize)> = rebinds
        .borrow()
        .iter()
        .map(|(id, c)| (built_for.borrow()[*id as usize - 1], *c))
        .filter(|(from, to)| from != to)
        .collect();
    assert!(crossed.is_empty(), "cells rebound across columns (built for, rebound to): {crossed:?}");

    crate::primitives::virtual_grid::release(&mut backend, &grid);
    grid_el.remove();
}

/// REGRESSION TEST.
///
/// An Enter-to-send text area sent the message when Enter confirmed an IME
/// composition (a Japanese conversion): the key event didn't say one was
/// open. `KeyEvent::composing` is the keydown's `isComposing`, or its
/// `keyCode` 229 (Safari's composition-ending Enter has `isComposing`
/// false; a constructed event can't carry a keyCode, so that half is the
/// pure check below).
#[wasm_bindgen_test]
fn regression_text_area_key_down_reports_ime_composition() {
    use std::cell::RefCell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let seen: Rc<RefCell<Vec<(String, bool)>>> = Rc::default();
    let s = seen.clone();
    let area = backend.create_text_area_impl(
        "",
        None,
        true,
        None,
        None,
        Rc::new(|_: String| {}),
        Some(Rc::new(move |e: &runtime_shared::primitives::key::KeyEvent| {
            s.borrow_mut().push((e.key.clone(), e.composing));
            runtime_shared::primitives::key::KeyOutcome::Default
        })),
        &Default::default(),
    );
    let el: web_glue::dom::Element = area.unchecked_into();
    for composing in [true, false] {
        let init = web_glue::dom::KeyboardEventInit::new();
        init.set_key("Enter");
        init.set_is_composing(composing);
        init.set_cancelable(true);
        let ev = web_glue::dom::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &init).unwrap();
        el.dispatch_event(&ev).unwrap();
    }
    assert_eq!(*seen.borrow(), [("Enter".to_string(), true), ("Enter".to_string(), false)]);
    assert!(crate::primitives::keyboard::is_composing(false, 229), "Safari's IME-processed Enter");
    assert!(!crate::primitives::keyboard::is_composing(false, 13));
}

/// REGRESSION TEST.
///
/// Alt/Option+Enter types a line break in a text area on every other
/// backend, but a browser's `<textarea>` types nothing for it: an
/// Enter-to-send box that leaves Alt+Enter to the field neither sent nor
/// started a line on web. The text area types it, with or without an
/// `on_key_down`, unless the handler prevents it; Ctrl/Cmd+Enter and an
/// IME composition's Enter stay untouched.
#[wasm_bindgen_test]
fn regression_text_area_alt_enter_types_a_line_break() {
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let press = |el: &web_glue::dom::Element, alt: bool| -> bool {
        let init = web_glue::dom::KeyboardEventInit::new();
        init.set_key("Enter");
        init.set_alt_key(alt);
        init.set_cancelable(true);
        let ev = web_glue::dom::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &init).unwrap();
        el.dispatch_event(&ev).unwrap();
        ev.default_prevented()
    };
    let with_handler: runtime_shared::primitives::key::KeyDownHandler =
        Rc::new(|_: &runtime_shared::primitives::key::KeyEvent| runtime_shared::primitives::key::KeyOutcome::Default);
    for handler in [None, Some(with_handler)] {
        let area = backend.create_text_area_impl("", None, true, None, None, Rc::new(|_: String| {}), handler, &Default::default());
        doc.body().unwrap().append_child(&area).unwrap();
        let el: web_glue::dom::Element = area.clone().unchecked_into();
        let textarea: web_glue::dom::HtmlTextAreaElement = area.clone().unchecked_into();
        textarea.focus().unwrap();
        assert!(press(&el, true), "Alt+Enter is typed by the text area");
        assert_eq!(textarea.value(), "\n");
        assert!(!press(&el, false), "plain Enter is the browser's");
        el.remove();
    }
    use runtime_shared::primitives::key::KeyEvent;
    use crate::primitives::text_area::types_missing_line_break as types;
    assert!(!types(&KeyEvent { alt: true, meta: true, ..KeyEvent::new("Enter") }));
    assert!(!types(&KeyEvent { alt: true, composing: true, ..KeyEvent::new("Enter") }));
}

/// Build a `keydown` for `key` that bubbles and is cancelable, dispatch it on
/// `target`, and return whether its default action ended up prevented.
fn dispatch_bubbling_keydown(target: &web_glue::dom::Element, key: &str) -> bool {
    let init = web_glue::dom::KeyboardEventInit::new();
    init.set_key(key);
    init.set_bubbles(true);
    init.set_cancelable(true);
    let ev = web_glue::dom::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &init)
        .expect("construct bubbling keydown");
    target.dispatch_event(&ev).expect("dispatch keydown");
    ev.default_prevented()
}

/// REGRESSION TEST.
///
/// A `Space`/`Enter` keydown that originates on a focused DESCENDANT of a
/// pressable (the "text_input inside a Modal" case — the modal's card layer is
/// a no-op pressable) must NOT be treated as an activation. The pressable's
/// bubble-phase `keydown` listener would otherwise call `prevent_default()`,
/// swallowing the space character (or suppressing Enter submit) in the input.
///
/// Only a keydown whose target IS the pressable itself activates it.
#[wasm_bindgen_test]
fn regression_web_pressable_ignores_descendant_key() {
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    // A pressable card layer with a text input nested inside it — the Modal
    // shape: `pressable > ... > <input>`.
    let pressed = Rc::new(Cell::new(false));
    let p = pressed.clone();
    let pressable: web_glue::dom::Node =
        backend.create_pressable_impl(Rc::new(move || p.set(true)), &Default::default());
    let pressable_el: web_glue::dom::Element = pressable.clone().unchecked_into();
    doc.body().unwrap().append_child(&pressable_el).unwrap();

    let input = doc.create_element("input").unwrap();
    pressable_el.append_child(&input).unwrap();

    // Space typed into the descendant input must survive — not prevented,
    // and it must not fire the card-layer press.
    let space_prevented = dispatch_bubbling_keydown(&input, " ");
    assert!(
        !space_prevented,
        "Space in a descendant input must NOT be prevent_default()'d by the ancestor pressable",
    );
    assert!(
        !pressed.get(),
        "Space in a descendant input must NOT activate the ancestor pressable",
    );

    // Enter likewise.
    let enter_prevented = dispatch_bubbling_keydown(&input, "Enter");
    assert!(
        !enter_prevented,
        "Enter in a descendant input must NOT be prevent_default()'d by the ancestor pressable",
    );
    assert!(
        !pressed.get(),
        "Enter in a descendant input must NOT activate the ancestor pressable",
    );

    // But Space ON the pressable itself still activates it (keyboard a11y).
    let self_prevented = dispatch_bubbling_keydown(&pressable_el, " ");
    assert!(
        self_prevented,
        "Space on the pressable itself must still be prevent_default()'d (button a11y)",
    );
    assert!(
        pressed.get(),
        "Space on the pressable itself must still activate it",
    );
}

/// Dispatch a non-bubbling pointer enter/leave event directly at `target`,
/// optionally tagging the pointer type (`""` = unspecified/mouse-like).
fn dispatch_pointer_typed(target: &web_glue::dom::Element, kind: &str, pointer_type: &str) {
    let init = web_glue::dom::PointerEventInit::new();
    if !pointer_type.is_empty() {
        init.set_pointer_type(pointer_type);
    }
    let ev = web_glue::dom::PointerEvent::new_with_event_init_dict(kind, &init)
        .expect("construct pointer event");
    target.dispatch_event(&ev).expect("dispatch pointer event");
}

fn dispatch_pointer(target: &web_glue::dom::Element, kind: &str) {
    dispatch_pointer_typed(target, kind, "");
}

/// `on_hover` fires `true` on `pointerenter` and `false` on `pointerleave`.
/// This is the web wiring behind `idea-ui`'s hover-driven `Tooltip`.
#[wasm_bindgen_test]
fn web_on_hover_fires_true_on_enter_false_on_leave() {
    use std::cell::RefCell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();

    let states: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let s = states.clone();
    backend.install_hover_handler_impl(
        &el.clone().unchecked_into(),
        Rc::new(move |entering: bool| s.borrow_mut().push(entering)),
    );

    dispatch_pointer(&el, "pointerenter");
    dispatch_pointer(&el, "pointerleave");

    assert_eq!(
        *states.borrow(),
        vec![true, false],
        "on_hover must fire true on pointerenter then false on pointerleave",
    );
}

/// REGRESSION: `on_hover` must IGNORE touch pointers. On a touch device the
/// browser fires `pointerenter` on touch-DOWN (the finger "enters" as it
/// lands), so firing the hover handler there would pop a hover tooltip the
/// instant the user presses — defeating the long-press affordance for
/// wrapping buttons. Hover is mouse/pen only; touch goes through `on_touch`
/// (the `long_press` path) instead.
#[wasm_bindgen_test]
fn web_on_hover_ignores_touch_pointers() {
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();

    let fired = Rc::new(Cell::new(0u32));
    let f = fired.clone();
    backend.install_hover_handler_impl(
        &el.clone().unchecked_into(),
        Rc::new(move |_entering: bool| f.set(f.get() + 1)),
    );

    // Touch enter/leave must NOT reach the hover handler.
    dispatch_pointer_typed(&el, "pointerenter", "touch");
    dispatch_pointer_typed(&el, "pointerleave", "touch");
    assert_eq!(fired.get(), 0, "touch pointers must not fire on_hover");

    // A mouse pointer still does.
    dispatch_pointer_typed(&el, "pointerenter", "mouse");
    assert_eq!(fired.get(), 1, "mouse pointers must still fire on_hover");
}

/// `on_focus` is focus-WITHIN: a wrapper hears keyboard focus landing on
/// its descendants (`focusin` bubbles), stays focused while focus moves
/// between two of them (`focusout` whose `relatedTarget` is inside is
/// skipped), and reports `false` once focus leaves. Text fields are always
/// `:focus-visible`, which keeps this independent of the browser's
/// keyboard-vs-pointer heuristic.
#[wasm_bindgen_test]
fn web_on_focus_reports_focus_within_the_wrapper() {
    use std::cell::RefCell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let wrap = doc.create_element("div").unwrap();
    let a = doc.create_element("input").unwrap();
    let b = doc.create_element("input").unwrap();
    let outside = doc.create_element("input").unwrap();
    wrap.append_child(&a).unwrap();
    wrap.append_child(&b).unwrap();
    doc.body().unwrap().append_child(&wrap).unwrap();
    doc.body().unwrap().append_child(&outside).unwrap();

    let states: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let s = states.clone();
    backend.install_focus_handler_impl(
        &wrap.clone().unchecked_into(),
        Rc::new(move |f: bool| s.borrow_mut().push(f)),
    );

    let html = |e: &web_glue::dom::Element| e.clone().unchecked_into::<web_glue::dom::HtmlElement>();
    html(&a).focus().unwrap();
    html(&b).focus().unwrap();
    html(&outside).focus().unwrap();

    // a: focusin(true). a→b: focusout skipped (b is inside), focusin(true).
    // b→outside: focusout(false).
    assert_eq!(*states.borrow(), vec![true, true, false]);
    wrap.remove();
    outside.remove();
}

/// REGRESSION guard for the keyboard-only contract: focus that does not
/// match `:focus-visible` (a click focusing a button) must report `false`,
/// never `true` — otherwise every click on a HoverCard's button trigger
/// would pin the card open. A synthetic `focusin` on an unfocused element
/// is the reachable stand-in: it bubbles like the real one, and its target
/// is not `:focus-visible`.
#[wasm_bindgen_test]
fn web_on_focus_ignores_focus_that_is_not_focus_visible() {
    use std::cell::RefCell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let wrap = doc.create_element("div").unwrap();
    let child = doc.create_element("div").unwrap();
    wrap.append_child(&child).unwrap();
    doc.body().unwrap().append_child(&wrap).unwrap();

    let states: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let s = states.clone();
    backend.install_focus_handler_impl(
        &wrap.clone().unchecked_into(),
        Rc::new(move |f: bool| s.borrow_mut().push(f)),
    );
    let init = web_glue::dom::EventInit::new();
    init.set_bubbles(true);
    let ev = web_glue::dom::Event::new_with_event_init_dict("focusin", &init).unwrap();
    child.dispatch_event(&ev).unwrap();
    assert_eq!(*states.borrow(), vec![false]);
    wrap.remove();
}

/// `on_load` fires when the `<img>` dispatches its `load` event, carrying
/// the (natural) dimensions read off the element. A synthetic `load`
/// event on a src-less `<img>` reports `0×0` (no real bitmap), which is
/// enough to prove the wiring fires and reads the element — the real
/// dimensions flow the same way once a bitmap decodes.
#[wasm_bindgen_test]
fn web_on_load_fires_on_img_load_event() {
    use runtime_shared::{ImageLoadEvent};
    use std::cell::RefCell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let img = doc.create_element("img").unwrap();
    doc.body().unwrap().append_child(&img).unwrap();

    let seen: Rc<RefCell<Vec<(f32, f32)>>> = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    backend.install_image_load_handler_impl(
        &img.clone().unchecked_into(),
        Rc::new(move |ev: &ImageLoadEvent| s.borrow_mut().push((ev.width, ev.height))),
    );

    // No src → not `complete` with a bitmap, so nothing fires yet.
    assert!(seen.borrow().is_empty(), "on_load must not fire before load");

    let ev = web_glue::dom::Event::new("load").unwrap();
    img.dispatch_event(&ev).unwrap();
    assert_eq!(seen.borrow().len(), 1, "on_load fires once on the load event");
}

/// `on_error` fires when the `<img>` dispatches its `error` event.
#[wasm_bindgen_test]
fn web_on_error_fires_on_img_error_event() {
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let img = doc.create_element("img").unwrap();
    doc.body().unwrap().append_child(&img).unwrap();

    let fired = Rc::new(Cell::new(0u32));
    let f = fired.clone();
    backend.install_image_error_handler_impl(
        &img.clone().unchecked_into(),
        Rc::new(move || f.set(f.get() + 1)),
    );
    assert_eq!(fired.get(), 0, "on_error must not fire before error");

    let ev = web_glue::dom::Event::new("error").unwrap();
    img.dispatch_event(&ev).unwrap();
    assert_eq!(fired.get(), 1, "on_error fires once on the error event");
}

// ---------------------------------------------------------------------------
// Breakpoint overlay survives class re-mint in cascade order
// ---------------------------------------------------------------------------

/// REGRESSION TEST.
///
/// A dynamic class's base rule and its `@media (min-width: …)` overlay
/// have EQUAL specificity (same class selector); the overlay only wins
/// because it sits later in the sheet (mobile-first source order). When
/// the last node using the class is unstyled (a `switch`-keyed subtree
/// rebuild on a `resource` refetch is the real-world trigger), the
/// class's slots are freed base-first into `free_rule_indices`; the
/// per-rule LIFO recycle in `insert_rule_raw` then handed the re-minted
/// base rule the overlay's (higher) slot and the overlay the base's
/// (lower) slot — physically inverting the pair. From then on the base
/// rule won at EVERY viewport width and the desktop layout silently
/// degraded to the mobile one until a full page reload.
///
/// The fix (`insert_rule_group`) draws the group's recycled slots up
/// front and assigns them in ascending order, so the base always lands
/// physically before its overlays. This test releases + re-mints the
/// same styled content and asserts the physical CSSOM order.
#[wasm_bindgen_test]
fn regression_breakpoint_overlay_survives_class_remint_in_cascade_order() {
    use runtime_shared::{Breakpoint, Length, StyleRules, Tokenized};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let make_base = || {
        Rc::new(StyleRules {
            flex_basis: Some(Tokenized::Literal(Length::Percent(100.0))),
            ..Default::default()
        })
    };
    let make_overlay = || {
        Rc::new(StyleRules {
            flex_basis: Some(Tokenized::Literal(Length::Px(360.0))),
            ..Default::default()
        })
    };

    // Locate the physical CSSOM positions of the class's base style
    // rule and its @media overlay rule.
    let find_positions = |backend: &mut WebBackend, class: &str| -> (u32, u32) {
        let sheet = backend.sheet();
        let rules = sheet.css_rules().expect("css_rules");
        let selector = format!(".{class}");
        let mut base_pos = None;
        let mut media_pos = None;
        for i in 0..rules.length() {
            let Some(r) = rules.get(i) else { continue };
            if let Some(style_rule) = r.dyn_ref::<web_glue::dom::CssStyleRule>() {
                if style_rule.selector_text() == selector {
                    base_pos = Some(i);
                }
            } else if r.dyn_ref::<web_glue::dom::CssMediaRule>().is_some()
                && r.css_text().contains(class)
            {
                media_pos = Some(i);
            }
        }
        (
            base_pos.expect("base class rule must be in the sheet"),
            media_pos.expect("@media overlay rule must be in the sheet"),
        )
    };


    // Initial mint on node 1: appended in source order, base < media.
    let element1 = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&element1).unwrap();
    let node1: web_glue::dom::Node = element1.unchecked_into();
    backend.apply_styled_variants_impl(
        &node1,
        &make_base(),
        &[],
        &[(Breakpoint::Lg, make_overlay())],
        &[],
    );
    let id1 = backend.node_id(&node1);
    let class = backend
        .dynamic
        .get(&id1)
        .expect("node 1 must hold a dynamic slot")
        .shared
        .class_name
        .clone();
    let (base_before, media_before) = find_positions(&mut backend, &class);
    assert!(
        base_before < media_before,
        "sanity: initial mint must emit base ({base_before}) before @media ({media_before})",
    );

    // Release: last user gone → both slots freed (base-first). This is
    // what a switch-keyed subtree teardown does through
    // `on_node_unstyled`.
    backend.drop_dynamic_slot(id1);

    // Re-mint the SAME content on a fresh node — the resolution cache
    // hands the backend fresh Rcs after a rebuild, so use fresh Rcs
    // here too. Pre-fix, the LIFO recycle inverted the pair.
    let element2 = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&element2).unwrap();
    let node2: web_glue::dom::Node = element2.unchecked_into();
    backend.apply_styled_variants_impl(
        &node2,
        &make_base(),
        &[],
        &[(Breakpoint::Lg, make_overlay())],
        &[],
    );
    let id2 = backend.node_id(&node2);
    let reminted = backend
        .dynamic
        .get(&id2)
        .expect("node 2 must hold a dynamic slot")
        .shared
        .class_name
        .clone();
    assert_eq!(reminted, class, "same content must re-mint the same class");

    let (base_after, media_after) = find_positions(&mut backend, &class);
    assert!(
        base_after < media_after,
        "re-minted base rule (index {base_after}) must stay physically BEFORE its @media \
         overlay (index {media_after}); inverted order makes the base win at every viewport \
         width and the breakpoint layout silently stops applying",
    );

    // The re-mint must have recycled the freed slots, not appended —
    // otherwise churn-heavy subtrees grow the sheet without bound.
    assert_eq!(
        (base_after, media_after),
        (base_before, media_before),
        "re-mint must reuse the freed slots at their original indices",
    );
}

// ---------------------------------------------------------------------------
// Image `on_load` re-entrancy — cached-image load must fire on a microtask.
// ---------------------------------------------------------------------------

/// Await an `<img>`'s `load` event so `complete() && naturalWidth > 0`
/// holds deterministically before the test installs its handler — this
/// reproduces the "already cached / already decoded" state the bug needs.
async fn decoded_img() -> web_glue::dom::HtmlImageElement {
    use web_glue::JsCast;
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let img: web_glue::dom::HtmlImageElement =
        doc.create_element("img").unwrap().unchecked_into();
    // 1×1 transparent GIF — decodes to naturalWidth == 1.
    let src = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
    let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
        let resolve = resolve.clone();
        crate::glue_dom::listen_for_element_lifetime(&img, "load", Default::default(), move |_| {
            let _ = resolve.call0(&web_glue::JsValue::NULL);
        });
    });
    img.set_src(src);
    web_glue::JsFuture::new(&promise).await.unwrap();
    assert!(
        img.complete() && img.natural_width() > 0,
        "test image must be fully decoded before install",
    );
    img
}

/// REGRESSION — an `on_load` handler that re-enters the backend
/// `RefCell` must not panic when the image is already decoded.
///
/// The vocabulary's image handler installs the load handler while holding
/// `backend.borrow_mut()`. If `install_load` fires the already-decoded
/// notification *inline*, a handler that writes a signal a reactive style
/// depends on re-enters that same borrow via the style effect and aborts
/// with "RefCell already borrowed". The already-decoded fire is deferred
/// to a microtask, out of the borrow. This test reproduces the exact layer:
/// install under a live `borrow_mut`, with a handler that itself takes
/// `borrow_mut`. Inline firing panics; deferred firing does not.
#[wasm_bindgen_test]
async fn regression_image_on_load_cached_does_not_reenter_borrow() {
    use std::cell::Cell;
    use std::rc::Rc;
    install_mount();
    // `schedule_microtask` needs an installed scheduler; idempotent.
    crate::install_scheduler();
    let backend = Rc::new(std::cell::RefCell::new(WebBackend::new("#app")));

    let img = decoded_img().await;
    let node: web_glue::dom::Node = web_glue::JsCast::unchecked_into(img);

    // A handler that re-enters the backend borrow — the shape a
    // signal-writing `on_load` produces once its style effect runs.
    let fired = Rc::new(Cell::new(false));
    let handler: runtime_shared::ImageLoadHandler = {
        let backend = backend.clone();
        let fired = fired.clone();
        Rc::new(move |_ev| {
            // Re-entering `borrow_mut` here is exactly what the style
            // effect did in the field crash. Must not be live during
            // this call.
            let _b = backend.borrow_mut();
            fired.set(true);
        })
    };

    // Install exactly as the image handler does: under a live `borrow_mut`.
    {
        let mut b = backend.borrow_mut();
        b.install_image_load_handler_impl(&node, handler);
    }

    // Inline firing would already have panicked above. It must not have
    // run yet — it's deferred to a microtask.
    assert!(
        !fired.get(),
        "cached-image on_load must be deferred, not fired inline inside install",
    );

    // Yield one microtask turn; now the deferred notification runs, and
    // the re-entrant borrow is safe because `install` has returned.
    let yield_promise = web_glue::js::Promise::resolve(&web_glue::JsValue::NULL);
    web_glue::JsFuture::new(&yield_promise).await.unwrap();
    assert!(
        fired.get(),
        "deferred on_load must fire on the next microtask",
    );
}

// ---------------------------------------------------------------------------
// image() src contract — docs/image-src.md, `runtime_shared::image_src`.
// ---------------------------------------------------------------------------

/// What an `<img>` reported: `on_load` sizes and the `on_error` count.
#[derive(Default)]
struct ImgOutcome {
    loads: Vec<(f32, f32)>,
    errors: u32,
}

/// Mount an `image()` the way `runtime_vocabulary::handlers::media::
/// mount_image` does — create, install `on_load`/`on_error`, then the
/// unconditional mount-time `update_image_src` with the same src — and
/// return the `<img>` plus its outcome log.
fn mount_img(
    backend: &mut WebBackend,
    src: &str,
) -> (web_glue::dom::Element, std::rc::Rc<std::cell::RefCell<ImgOutcome>>) {
    use std::rc::Rc;
    let node = backend.create_image_impl(src, None, &Default::default());
    let out = Rc::new(std::cell::RefCell::new(ImgOutcome::default()));
    let o = out.clone();
    backend.install_image_load_handler_impl(
        &node,
        Rc::new(move |ev: &runtime_shared::ImageLoadEvent| {
            o.borrow_mut().loads.push((ev.width, ev.height))
        }),
    );
    let o = out.clone();
    backend.install_image_error_handler_impl(&node, Rc::new(move || o.borrow_mut().errors += 1));
    backend.update_image_src_impl(&node, src);
    let el: web_glue::dom::Element = node.unchecked_into();
    web_glue::dom::window().unwrap().document().unwrap().body().unwrap().append_child(&el).unwrap();
    (el, out)
}

/// Wait until the outcome log has an entry (or ~2 s pass), then a little
/// longer so a duplicate or stale event would also land.
async fn settle(out: &std::cell::RefCell<ImgOutcome>) {
    for _ in 0..100 {
        if !out.borrow().loads.is_empty() || out.borrow().errors > 0 {
            break;
        }
        sleep_ms(20).await;
    }
    sleep_ms(60).await;
}

/// Every `vectors::SYNC` entry through the real web src path, against a
/// real browser: `Loads` fires `on_load` once with the natural size,
/// `Errors` fires `on_error` once — and nothing else.
#[wasm_bindgen_test]
async fn image_src_conformance_vectors_on_web() {
    use runtime_shared::image_src::vectors::{Expect, SYNC};
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");
    for &(src, expect) in SYNC {
        let (_img, out) = mount_img(&mut backend, src);
        settle(&out).await;
        let out = out.borrow();
        match expect {
            Expect::Loads { width, height } => {
                assert_eq!(out.loads, vec![(width as f32, height as f32)], "{src:?}");
                assert_eq!(out.errors, 0, "{src:?}");
            }
            Expect::Errors => {
                assert!(out.loads.is_empty(), "{src:?} loaded");
                assert_eq!(out.errors, 1, "{src:?} must fire on_error exactly once");
            }
        }
    }
}

/// `image(bytes = …)` on web: the `<img>` loads a Blob URL of the bytes
/// (SVG typed so the browser renders it), `on_load` fires per frame with
/// its size, each new frame revokes the previous URL, and releasing the
/// node revokes the last one.
#[wasm_bindgen_test]
async fn image_bytes_show_through_a_revoked_blob_url() {
    use runtime_shared::image_src::{parse_data_uri, vectors};
    use runtime_scene::Host as _;
    use runtime_vocabulary::caps::ImageOps;
    use std::rc::Rc;
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");
    let png: runtime_shared::ImageBytes = parse_data_uri(vectors::PNG_1X1_BASE64).unwrap().bytes.into();
    let svg: runtime_shared::ImageBytes = parse_data_uri(vectors::SVG_2X1_PERCENT).unwrap().bytes.into();
    let node = backend.create_image_bytes(&png, None, &Default::default());
    let out = Rc::new(std::cell::RefCell::new(ImgOutcome::default()));
    let o = out.clone();
    backend.install_image_load_handler_impl(
        &node,
        Rc::new(move |ev: &runtime_shared::ImageLoadEvent| o.borrow_mut().loads.push((ev.width, ev.height))),
    );
    let el: web_glue::dom::Element = node.clone().unchecked_into();
    web_glue::dom::window().unwrap().document().unwrap().body().unwrap().append_child(&el).unwrap();
    settle(&out).await;
    let first = el.get_attribute("src").expect("a src");
    assert!(first.starts_with("blob:"), "{first}");
    assert_eq!(out.borrow().loads, vec![(1.0, 1.0)]);

    backend.update_image_bytes(&node, &svg);
    out.borrow_mut().loads.clear();
    settle(&out).await;
    let second = el.get_attribute("src").expect("a src");
    assert!(second.starts_with("blob:") && second != first, "{second}");
    assert_eq!(out.borrow().loads, vec![(2.0, 1.0)], "the SVG frame rendered at its size");
    assert!(!blob_url_live(&first).await, "the previous frame's URL was revoked");
    assert!(blob_url_live(&second).await);

    backend.release_subtree(&node);
    assert!(!blob_url_live(&second).await, "releasing the image revoked the last URL");
}

/// Whether `url` still resolves (a revoked Blob URL fails to fetch).
async fn blob_url_live(url: &str) -> bool {
    let f = web_glue::js::Function::new_no_args(&format!(
        "return fetch({url:?}).then(() => true, () => false)"
    ));
    let p = f.call0(&web_glue::JsValue::undefined()).unwrap();
    web_glue::JsFuture::new(&p).await.unwrap().as_bool().unwrap_or(false)
}

/// REGRESSION: a root-relative `src` (`/assets/logo.svg`) was rejected on
/// web, so a same-origin image the browser had always loaded rendered
/// broken. With no image base set it reaches `<img src>` unchanged.
#[wasm_bindgen_test]
fn regression_root_relative_src_reaches_img_on_web() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let node = backend.create_image_impl("/assets/logo.svg", None, &Default::default());
    let img: web_glue::dom::Element = node.unchecked_into();
    assert_eq!(img.get_attribute("src").as_deref(), Some("/assets/logo.svg"));
}

/// A document-relative `src` would resolve against the current route, and
/// `//host` / `blob:` mean nothing on native: none may reach the `<img>`,
/// and `on_error` fires instead. (An error count alone can't tell: the
/// browser's own 404 fires `error` too.)
#[wasm_bindgen_test]
async fn document_relative_and_browser_only_srcs_never_reach_img() {
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");
    for src in ["logo.png", "./logo.png", "//cdn.example.com/x.png", "blob:https://e.com/1"] {
        let (img, out) = mount_img(&mut backend, src);
        assert_eq!(img.get_attribute("src"), None, "{src:?} reached <img src>");
        settle(&out).await;
        assert_eq!(out.borrow().errors, 1, "{src:?}");
    }
}

/// REGRESSION: an unregistered `asset://<id>` went into `<img src>` as
/// the literal sentinel.
#[wasm_bindgen_test]
async fn regression_unregistered_asset_never_reaches_img() {
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");
    let (img, out) = mount_img(&mut backend, "asset://424242");
    assert_eq!(img.get_attribute("src"), None);
    settle(&out).await;
    assert_eq!(out.borrow().errors, 1);
}

/// REGRESSION: a bundled image asset resolved to the document-relative
/// `assets/{path}`, which 404s under a nested route (`/settings/profile`
/// fetches `/settings/assets/…`). It is root-absolute, like SSR's.
#[wasm_bindgen_test]
fn regression_bundled_asset_url_is_root_absolute() {
    use runtime_shared::{AssetId, AssetSource, AssetTag};
    install_mount();
    let mut backend = WebBackend::new("#app");
    backend.register_asset_impl(
        AssetId(0x1A6),
        AssetTag::Image,
        &AssetSource::Bundled { path: "images/logo.png" },
    );
    let node = backend.create_image_impl("asset://422", None, &Default::default());
    let img: web_glue::dom::Element = node.unchecked_into();
    assert_eq!(img.get_attribute("src").as_deref(), Some("/assets/images/logo.png"));
}

/// An `embed_asset!` image is a blob URL and loads like any other.
#[wasm_bindgen_test]
async fn embedded_image_asset_loads() {
    use runtime_shared::image_src::{parse_data_uri, vectors::PNG_1X1_BASE64};
    use runtime_shared::{AssetId, AssetSource, AssetTag};
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");
    let bytes: &'static [u8] = Box::leak(parse_data_uri(PNG_1X1_BASE64).unwrap().bytes.into_boxed_slice());
    backend.register_asset_impl(AssetId(9), AssetTag::Image, &AssetSource::Embedded { bytes, extension: "png" });
    let (img, out) = mount_img(&mut backend, "asset://9");
    assert!(img.get_attribute("src").unwrap().starts_with("blob:"));
    settle(&out).await;
    assert_eq!(out.borrow().loads, vec![(1.0, 1.0)]);
    assert_eq!(out.borrow().errors, 0);
}

/// REGRESSION: an image already in the browser's list of available
/// images (the same URL decoded earlier — the second row of a list
/// showing one avatar) is `complete` synchronously, so `install_load`
/// replayed its load AND the browser's queued `load` event still arrived:
/// `on_load` fired twice.
#[wasm_bindgen_test]
async fn regression_cached_image_on_load_fires_once() {
    use runtime_shared::image_src::vectors::SVG_2X1_PERCENT;
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");
    let (_first, out) = mount_img(&mut backend, SVG_2X1_PERCENT);
    settle(&out).await;
    assert_eq!(out.borrow().loads, vec![(2.0, 1.0)]);
    let (second, out) = mount_img(&mut backend, SVG_2X1_PERCENT);
    let second: web_glue::dom::HtmlImageElement = second.unchecked_into();
    assert!(second.complete(), "precondition: the second <img> is served from the image cache");
    settle(&out).await;
    assert_eq!(out.borrow().loads, vec![(2.0, 1.0)], "cached image must fire on_load once");
}

/// A handler installed after a rejected src already failed still hears
/// it, once (the contract's late-install rule, same as a DOM error).
#[wasm_bindgen_test]
async fn rejected_src_on_error_replays_to_a_late_handler() {
    use std::cell::Cell;
    use std::rc::Rc;
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");
    let node = backend.create_image_impl("logo.png", None, &Default::default());
    sleep_ms(20).await;
    let fired = Rc::new(Cell::new(0u32));
    let f = fired.clone();
    backend.install_image_error_handler_impl(&node, Rc::new(move || f.set(f.get() + 1)));
    sleep_ms(40).await;
    assert_eq!(fired.get(), 1);
}

/// Changing `src` supersedes the previous one in both directions: a
/// valid src's `load` can't land after a switch to a rejected src, and a
/// rejected src's queued `error` can't land after a switch to a valid one.
#[wasm_bindgen_test]
async fn src_change_supersedes_the_previous_outcome() {
    use runtime_shared::image_src::vectors::PNG_1X1_BASE64;
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");

    let (img, out) = mount_img(&mut backend, PNG_1X1_BASE64);
    backend.update_image_src_impl(&img.clone().unchecked_into(), "logo.png");
    settle(&out).await;
    assert!(out.borrow().loads.is_empty(), "stale load of the old src");
    assert_eq!(out.borrow().errors, 1);

    let (img, out) = mount_img(&mut backend, "logo.png");
    backend.update_image_src_impl(&img.clone().unchecked_into(), PNG_1X1_BASE64);
    settle(&out).await;
    assert_eq!(out.borrow().errors, 0, "stale error of the old src");
    assert_eq!(out.borrow().loads, vec![(1.0, 1.0)]);
}

// ---------------------------------------------------------------------------
// open_url — the backend's external URL opener.
// ---------------------------------------------------------------------------

/// #3863: every external link got `target="_blank"`, so a `mailto:` /
/// `tel:` link opened an empty tab that stayed behind once the mail or
/// phone app took over. The anchor follows `LinkConfig::new_tab`, and a
/// new-tab in-app link is left to the browser like an external one (no
/// SPA interception, so the new tab really opens).
#[wasm_bindgen_test]
fn regression_mailto_and_tel_links_opened_a_blank_new_tab() {
    use runtime_shared::primitives::link::{LinkConfig, LinkTarget};
    use std::cell::Cell;
    use std::rc::Rc;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let activated = Rc::new(Cell::new(0));
    let mut anchor = |url: &str, external: bool, target: LinkTarget| {
        let a = activated.clone();
        let node = backend.create_link_impl(
            LinkConfig {
                route: "",
                url: url.to_string(),
                external,
                new_tab: target.opens_new_tab(url, external),
                on_activate: Rc::new(move || a.set(a.get() + 1)),
            },
            &Default::default(),
        );
        node.dyn_into::<web_glue::dom::HtmlElement>().unwrap()
    };
    let mail = anchor("mailto:a@b.co", true, LinkTarget::Auto);
    assert_eq!(mail.get_attribute("target"), None, "a mailto link stays in this tab");
    let web = anchor("https://example.com", true, LinkTarget::Auto);
    assert_eq!(web.get_attribute("target").as_deref(), Some("_blank"));
    assert_eq!(web.get_attribute("rel").as_deref(), Some("noopener noreferrer"));
    let in_app = anchor("/about", false, LinkTarget::NewTab);
    assert_eq!(in_app.get_attribute("target").as_deref(), Some("_blank"));
    // A plain click on the new-tab in-app link is the browser's: the SPA
    // handler must not run (it would navigate this tab instead). The click
    // is cancelled before it navigates so the test page stays put.
    let guard = web_glue::Closure::new(|e: web_glue::JsValue| {
        e.unchecked_into::<web_glue::dom::Event>().prevent_default()
    });
    let target: &web_glue::dom::EventTarget = in_app.as_ref();
    // Capture phase on the anchor: runs before the link's own listener,
    // whatever that one does to propagation.
    target.add_event_listener("click", &guard, web_glue::dom::ListenerOptions::CAPTURE);
    in_app.click();
    target.remove_event_listener("click", &guard, true);
    assert_eq!(activated.get(), 0, "a new-tab link is not intercepted for in-app navigation");
}

/// #4250: a link's URL went into `href` whatever it was, so
/// `link(url = user.website)` holding `javascript:` ran it in the page on
/// a click, and a modified click let the browser follow a `file:` one. Such
/// a URL gets no `href`, keeps the link role and focus, and its click and
/// Enter go to `on_activate` only. A live `url` moves between the two.
#[wasm_bindgen_test]
fn regression_a_script_link_url_never_reaches_the_href() {
    use runtime_shared::primitives::link::LinkConfig;
    use std::cell::Cell;
    use std::rc::Rc;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let activated = Rc::new(Cell::new(0));
    let a = activated.clone();
    let node = backend.create_link_impl(
        LinkConfig {
            route: "",
            url: "javascript:alert(1)".to_string(),
            external: false,
            new_tab: false,
            on_activate: Rc::new(move || a.set(a.get() + 1)),
        },
        &Default::default(),
    );
    let anchor: web_glue::dom::HtmlElement = node.clone().dyn_into().unwrap();
    assert_eq!(anchor.get_attribute("href"), None);
    assert_eq!(anchor.get_attribute(css::LINK_TARGET_ATTR).as_deref(), Some("javascript:alert(1)"));
    assert_eq!(anchor.get_attribute("role").as_deref(), Some("link"), "a11y::apply keeps the role");
    assert_eq!(anchor.get_attribute("tabindex").as_deref(), Some("0"));

    anchor.click();
    let init = web_glue::dom::KeyboardEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_key("Enter");
    let enter: web_glue::dom::Event =
        web_glue::dom::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &init).unwrap().unchecked_into();
    anchor.dispatch_event(&enter).unwrap();
    assert!(enter.default_prevented());
    assert_eq!(activated.get(), 2, "the click and Enter each activate once");

    backend.update_link_url_impl(&node, "/about");
    assert_eq!(anchor.get_attribute("href").as_deref(), Some("/about"));
    assert_eq!(anchor.get_attribute(css::LINK_TARGET_ATTR), None);
    backend.update_link_url_impl(&node, "file:///etc/passwd");
    assert_eq!(anchor.get_attribute("href"), None);
    assert_eq!(anchor.get_attribute(css::LINK_TARGET_ATTR).as_deref(), Some("file:///etc/passwd"));
}

/// #4251: the theme's `:root` rule and the app-background rule went in
/// with `insertRule(...).expect(...)`, and a colour from data went into
/// them as written, so `red} body { display: none` made `insertRule` throw
/// and aborted the app (or, as one valid rule, hid the page). The value
/// goes out as `unset` and the inserts never panic.
#[wasm_bindgen_test]
fn regression_a_hostile_theme_colour_does_not_abort_the_app() {
    use runtime_shared::{Color, TokenEntry, TokenValue, Tokenized};
    install_mount();
    let mut backend = WebBackend::new("#app");
    let hostile = Color("red} body { display: none".into());
    backend.impl_install_theme_variables(&[
        TokenEntry { name: "accent", value: TokenValue::Color(hostile.clone()) },
        TokenEntry { name: "x;}", value: TokenValue::Color(Color("#fff".into())) },
    ]);
    backend.impl_set_app_background(&Tokenized::Literal(hostile.clone()));
    // The re-insert path, at the same index.
    backend.impl_set_app_background(&Tokenized::Literal(hostile));
    let rules = backend.sheet().css_rules().unwrap();
    let text: Vec<String> = (0..rules.length()).filter_map(|i| rules.get(i)).map(|r| r.css_text()).collect();
    // (The framework's own resets hold a `display: none`; these two don't.)
    assert!(text.iter().any(|r| r.starts_with(":root") && r.contains("--accent: unset")), "{text:?}");
    assert!(text.iter().any(|r| r == "html, body { background: unset; }"), "{text:?}");
    assert!(!text.iter().any(|r| r.contains("background: red") || r.contains("--accent: red")), "{text:?}");
}

/// REGRESSION TEST: `open_url` opened a new tab with a live
/// `window.opener` back into the app (`window.open(url, "_blank")` does
/// NOT imply noopener the way an anchor's `target=_blank` does), so any
/// page an app sent people to could navigate the app's own tab. Apps
/// worked around it with raw `web_sys` calls; the opener now passes
/// `noopener` itself.
#[wasm_bindgen_test]
fn open_url_opens_a_new_tab_without_an_opener() {
    use web_glue::JsValue;
    install_mount();
    let backend = WebBackend::new("#app");
    let window = web_glue::dom::window().unwrap();

    // Swap `window.open` for a recorder so no real tab opens.
    let real_open = web_glue::js::Reflect::get(&window, &JsValue::from_str("open")).unwrap();
    let recorder = web_glue::js::Function::new_with_args(
        "url, target, features",
        "window.__idealystOpenCall = [url, target, features]; return null;",
    );
    web_glue::js::Reflect::set(&window, &JsValue::from_str("open"), &recorder).unwrap();

    let opener = backend.url_opener_impl().expect("web has an opener");
    opener("https://example.com/docs");

    let call = web_glue::js::Reflect::get(&window, &JsValue::from_str("__idealystOpenCall")).unwrap();
    web_glue::js::Reflect::set(&window, &JsValue::from_str("open"), &real_open).unwrap();
    let call: web_glue::js::Array = call.dyn_into().expect("window.open was called");
    let arg = |i: u32| call.get(i).as_string().unwrap_or_default();
    assert_eq!(arg(0), "https://example.com/docs");
    assert_eq!(arg(1), "_blank", "open_url leaves the app for a NEW tab");
    assert_eq!(arg(2), "noopener", "the opened page must not get window.opener");
}

/// LumiTask's hosted checkout opened in a NEW tab (`open_url` is the only
/// opener), so the buyer came back from Stripe to a second copy of the
/// app. `open_url_in_place` navigates the app's own tab with
/// `location.assign`.
///
/// Driven against an iframe's window: `Location`'s members are
/// unforgeable, so the test page can neither stub its own
/// `location.assign` nor call it without navigating the runner away. A
/// same-document (fragment) navigation of the iframe lands synchronously,
/// so its `location.hash` proves the call navigated that context in place.
#[wasm_bindgen_test]
fn open_url_in_place_navigates_this_tab() {
    install_mount();
    let backend = WebBackend::new("#app");
    assert!(backend.url_in_place_opener_impl().is_some(), "web leaves the app in place");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let frame: web_glue::dom::HtmlIFrameElement =
        doc.create_element("iframe").unwrap().dyn_into().expect("an iframe");
    doc.body().unwrap().append_child(&frame).unwrap();
    let frame_win = frame.content_window().expect("an attached iframe has a window");
    assert_eq!(frame_win.location().hash().unwrap(), "");

    crate::assign_location(&frame_win, "about:blank#checkout");

    assert_eq!(frame_win.location().hash().unwrap(), "#checkout", "the context itself navigated");
    frame.remove();
}

// ---- static constructors vs web-glue dispatch ------------------------------

static CTOR_RUNS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(target_arch = "wasm32")]
extern "C" fn count_ctor_run() {
    CTOR_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// What `inventory::submit!` expands to: a static in `.init_array`, run by
/// LLD's `__wasm_call_ctors`. wasm32 only: `.init_array.NNNNN` is not a valid
/// Mach-O section specifier, so on a macOS host this static made the whole
/// test module (and every host test in it) fail to compile.
#[cfg(target_arch = "wasm32")]
#[used]
#[unsafe(link_section = ".init_array.00099")]
static COUNT_CTOR: extern "C" fn() = count_ctor_run;

/// The web-glue port routes every event listener through the exported
/// `__glue_invoke` (and strings through `__glue_alloc`, the executor through
/// `__glue_microtask`). A wasm32 bin is an LLD *command*, which wraps each
/// export in a `__wasm_call_ctors` call — so, left wrapped, every click
/// re-ran every static constructor, a cost today's wasm-bindgen call paths
/// do not pay (measured on `examples/nav-showcase` before the port: 40
/// clicks, 0 extra runs). The build's hybrid pass and the test runner
/// unwrap web-glue's exports; this pins it. Fails with the runner's
/// `IDEALYST_GLUE_KEEP_WRAPPERS=1`.
#[wasm_bindgen_test]
fn regression_glue_dispatch_does_not_rerun_static_constructors() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::atomic::Ordering;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let input = doc.create_element("input").unwrap();
    doc.body().unwrap().append_child(&input).unwrap();
    let node: web_glue::dom::Node = input.clone().unchecked_into();
    let id = backend.node_id(&node);
    let hits = Rc::new(Cell::new(0));
    let h = hits.clone();
    // A handler that also crosses a JS -> Rust string (`__glue_alloc`).
    backend.track_listener(id, &input, "blur", false, move |ev| {
        let _ = ev.type_();
        h.set(h.get() + 1);
    });
    let before = CTOR_RUNS.load(Ordering::Relaxed);
    for _ in 0..10 {
        input.dispatch_event(&web_glue::dom::Event::new("blur").unwrap()).unwrap();
    }
    assert_eq!(hits.get(), 10, "the listener ran");
    assert_eq!(
        CTOR_RUNS.load(Ordering::Relaxed),
        before,
        "static constructors re-ran during glue listener dispatch"
    );
    input.remove();
}

// ---- a dropped file reaches file-picker as a web_glue::dom::File -----------

/// `DroppedFile.source` must downcast to `web_glue::dom::File` — the type
/// the file-picker SDK's `picked_from_dropped` asks for — and be the dropped
/// file itself. A wrong type here silently drops every file.
#[wasm_bindgen_test]
fn regression_dropped_file_source_is_the_glue_file_file_picker_reads() {
    let make = web_glue::js::Function::new_no_args(
        "const dt = new DataTransfer(); \
         dt.items.add(new File(['abc'], 'a.txt', { type: 'text/plain' })); \
         return new DragEvent('drop', { dataTransfer: dt });",
    );
    let ev: web_glue::dom::DragEvent =
        make.call0(&web_glue::JsValue::undefined()).unwrap().unchecked_into();
    let files = crate::primitives::file_drop::collect_files(&ev);
    assert_eq!(files.len(), 1);
    assert_eq!((files[0].name.as_str(), files[0].mime.as_str(), files[0].size), ("a.txt", "text/plain", Some(3)));
    let source = files[0].source.as_ref().expect("the raw file rides in source");
    let file = source
        .downcast_ref::<web_glue::dom::File>()
        .expect("a web_glue::dom::File, as file-picker downcasts");
    assert_eq!(file.name(), "a.txt");
    assert_eq!(file.size(), 3.0);
    let dropped = ev.data_transfer().unwrap().files().unwrap().get(0).unwrap();
    assert!(file.as_js().strict_eq(dropped.as_js()), "the dropped File itself, not a copy");
}

// ---- the graphics surface's window handle -----------------------------------

/// Await the next rendering update: resolves from a `requestAnimationFrame`
/// callback. Everything the HTML event loop does in that update before the
/// callbacks — `scroll` and `resize` events, media queries, style and layout
/// — has happened by then, however long the frame took.
pub(crate) async fn next_frame() {
    let window = web_glue::dom::window().unwrap();
    let mut pending = None;
    let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
        let frame = web_glue::Closure::once(move |_| {
            let _ = resolve.call0(&web_glue::JsValue::UNDEFINED);
        });
        window.request_animation_frame(&frame);
        // Held until the frame fires: a dropped `Closure` throws when JS
        // calls it.
        pending = Some(frame);
    });
    let _ = web_glue::JsFuture::new(&promise).await;
    drop(pending);
}

/// Await a real macrotask boundary (`setTimeout(ms)`).
pub(crate) async fn sleep_ms(ms: i32) {
    let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
        web_glue::dom::window()
            .unwrap()
            .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms)
            .unwrap();
    });
    let _ = web_glue::JsFuture::new(&promise).await;
}

/// REGRESSION TEST: a graphics `<canvas>` ignored its author size. The
/// fill-the-parent default was written as an INLINE style
/// (`width: 100%; height: 100%`), and an inline style beats every class rule,
/// so a sized canvas (`.with_style` → a minted class) kept 100% × 100% — under
/// an auto-height parent that fell back to the canvas's 2:1 intrinsic ratio (a
/// 180 px QR code drew full-width and half as tall on the GPU path). The
/// default is now the zero-specificity `css::GRAPHICS_FILL_RESET` rule: an
/// author class wins, and an unstyled canvas still fills its parent.
#[wasm_bindgen_test]
async fn regression_graphics_canvas_takes_its_author_size_over_the_fill_default() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    // A sized parent for the unstyled case.
    let parent = doc.create_element("div").unwrap();
    let _ = parent.set_attribute("style", "width: 200px; height: 100px");
    backend.mount.append_child(&parent).unwrap();
    let unstyled = crate::primitives::graphics::create(&mut backend, Box::new(|_| {}), Box::new(|_| {}), Box::new(|| {}));
    parent.append_child(&unstyled).unwrap();

    // An author class, with exactly a minted class's specificity (0,1,0).
    let sheet = backend.sheet();
    let len = sheet.css_rules().map(|r| r.length()).unwrap_or(0);
    sheet.insert_rule_with_index(".graphics-author-size { width: 120px; height: 80px; }", len).unwrap();
    let sized = crate::primitives::graphics::create(&mut backend, Box::new(|_| {}), Box::new(|_| {}), Box::new(|| {}));
    let sized_el: web_glue::dom::Element = sized.clone().unchecked_into();
    sized_el.class_list().add_1("graphics-author-size").unwrap();
    backend.mount.append_child(&sized).unwrap();

    sleep_ms(30).await;
    let size = |n: &web_glue::dom::Node| {
        let el: web_glue::dom::Element = n.clone().unchecked_into();
        (el.client_width(), el.client_height())
    };
    assert_eq!(size(&sized), (120, 80), "the author class sizes the canvas");
    assert_eq!(size(&unstyled), (200, 100), "an unstyled canvas still fills its parent");
    let inline = sized_el.get_attribute("style").unwrap_or_default();
    assert!(!inline.contains("width"), "no inline size to beat the author: {inline:?}");
}

/// REGRESSION TEST: the graphics surface used to hand out a
/// `WebCanvasWindowHandle` whose `obj` pointed at the canvas's WEB-GLUE
/// handle. raw-window-handle defines that pointer as a wasm-bindgen
/// `JsValue`, and every consumer (wgpu, canvas-vello, host-web) read it as
/// one — an index into a different heap — so canvas-vello found no canvas
/// and drew nothing (`hybrid_web_e2e`), and wgpu would have bound its
/// surface to whatever object sat at that index. The handle is now the id
/// form, matched by the canvas's `data-raw-handle` attribute — which is how
/// wgpu itself resolves it — and the ids are page-unique and non-zero
/// across backends.
#[wasm_bindgen_test]
async fn regression_graphics_window_handle_names_the_canvas_by_its_raw_handle_id() {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use runtime_shared::primitives::graphics::OnReadyEvent;
    use std::cell::RefCell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let mount = backend.mount.clone();
    let ready: Rc<RefCell<Vec<OnReadyEvent>>> = Rc::default();
    let mut canvases = Vec::new();
    for _ in 0..2 {
        let sink = ready.clone();
        let canvas = crate::primitives::graphics::create(
            &mut backend,
            Box::new(move |ev| sink.borrow_mut().push(ev)),
            Box::new(|_| {}),
            Box::new(|| {}),
        );
        mount.append_child(&canvas).unwrap();
        canvases.push(canvas);
    }
    // A second backend on the same page must not reuse an id.
    let mut other = WebBackend::new("#app");
    let other_canvas = crate::primitives::graphics::create(&mut other, Box::new(|_| {}), Box::new(|_| {}), Box::new(|| {}));
    mount.append_child(&other_canvas).unwrap();

    for _ in 0..50 {
        if ready.borrow().len() == 2 {
            break;
        }
        sleep_ms(20).await;
    }
    let events = ready.borrow();
    assert_eq!(events.len(), 2, "on_ready fired for both canvases");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let mut ids = Vec::new();
    for (ev, canvas) in events.iter().zip(&canvases) {
        let handle = ev.surface().expect("a raw-window surface").window_handle().unwrap();
        let RawWindowHandle::Web(web) = handle.as_raw() else {
            panic!("expected the id handle, got {:?}", handle.as_raw());
        };
        assert_ne!(web.id, 0, "raw-window-handle reserves id 0");
        // Exactly the lookup wgpu's `create_surface` does.
        let found = doc
            .query_selector(&format!("[data-raw-handle=\"{}\"]", web.id))
            .unwrap()
            .expect("the id names an element in the document");
        assert!(found.as_js().strict_eq(canvas.as_js()), "the id names THIS canvas");
        ids.push(web.id);
    }
    let other_id: u32 = other_canvas
        .clone()
        .dyn_into::<web_glue::dom::Element>()
        .unwrap()
        .get_attribute("data-raw-handle")
        .unwrap()
        .parse()
        .unwrap();
    ids.push(other_id);
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 3, "page-unique across canvases and backends: {ids:?}");
}

// ---- virtual_grid: what the scrollbar tests need from the browser -----------

/// The thickness of a scrollbar on an element carrying `attr`, after the
/// test's `[attr]::-webkit-scrollbar{width:15px;height:15px}` sheet is in.
/// Chrome honours the forced size exactly (15); Safari draws the styled
/// bar but not always at that size (14 in one test of a run that measured
/// 15 in another). 0 where the browser draws no scrollbars at all,
/// which `::-webkit-scrollbar` cannot change. The bar tests use what this
/// measures, never a fixed 15, so they mean the same in both engines.
fn forced_scrollbar_thickness(attr: &str) -> f64 {
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let probe = doc.create_element("div").unwrap();
    probe.set_attribute(attr, "").unwrap();
    probe.set_attribute("style", "width:50px;height:50px;overflow:scroll").unwrap();
    doc.body().unwrap().append_child(&probe).unwrap();
    let px = |prop: &str| web_glue::js::Reflect::get(&probe, &web_glue::JsValue::from_str(prop)).unwrap().as_f64().unwrap();
    let thick = px("offsetHeight") - px("clientHeight");
    probe.remove();
    thick
}

/// The forced bar's thickness ([`forced_scrollbar_thickness`]), failing
/// up front, naming the cause, when the browser draws no scrollbars.
/// Headless Chrome under Playwright runs with `--hide-scrollbars`: every
/// bar is 0 thick, styled or not, and a bar-measuring test would fail on
/// a number that says nothing about the grid (LumiTask #365). Run these
/// with real scrollbars: the repo runner's chromedriver, or Playwright
/// launched with `ignoreDefaultArgs: ["--hide-scrollbars"]`.
fn require_forced_scrollbars(attr: &str) -> f32 {
    let thick = forced_scrollbar_thickness(attr);
    assert!(
        thick > 0.0,
        "this browser draws no scrollbar ({thick}px): it hides scrollbars \
         (headless Chrome's --hide-scrollbars), so this test cannot measure one"
    );
    thick as f32
}

/// Fail up front, naming the cause, when the page is not being rendered.
/// A hidden page (a background tab, a hidden browser pane) runs no
/// rendering steps, so `ResizeObserver`, which the grid and its
/// `on_scrollport` follow, never delivers, and the test would fail on a
/// stale width that says nothing about the grid (LumiTask #365).
fn require_rendering() {
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let state = web_glue::js::Reflect::get(&doc, &web_glue::JsValue::from_str("visibilityState"))
        .unwrap()
        .as_string()
        .unwrap_or_default();
    assert_eq!(
        state, "visible",
        "the page is {state}: a hidden page runs no rendering steps, so ResizeObserver \
         never fires; show the browser running the tests"
    );
}

// ---- virtual_grid: fit-to-content height includes the scrollbar -------------

/// PARITY PIN for the CrewForge report "a grid cannot fit its content"
/// (the regression tests for the native half live in runtime-layout and
/// backend-macos; web already behaved this way and this keeps it so).
///
/// A grid that must be exactly as tall as its rows and scrolls
/// sideways: the app pinned a parent to `rows × row_height`, and on a
/// classic-scrollbar browser the horizontal bar took its thickness out
/// of the last row, so the grid scrolled vertically too. The framework
/// answer is to let the grid FIT (`flex_grow: 0` + `flex_basis: auto`,
/// which is also the browser's default for the grid's box): its height
/// is then rows + the horizontal bar, so nothing scrolls vertically —
/// the same size the native backends report through
/// `GridMetrics::intrinsic_size`. This pins that the web grid's box
/// really does reserve the bar (a change to the shim's container — a
/// fixed height, `overflow: scroll` on one axis — would break it).
///
/// The bar is forced to a real thickness with `::-webkit-scrollbar` so
/// the test means the same thing on overlay-scrollbar hosts (macOS),
/// where a default bar would be 0 thick and the test would prove nothing.
#[wasm_bindgen_test]
async fn virtual_grid_fit_content_height_reserves_the_horizontal_scrollbar() {
    use std::rc::Rc;
    use runtime_shared::primitives::virtual_grid::GridCallbacks;
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let sheet = doc.create_element("style").unwrap();
    sheet.set_text_content(Some(
        "[data-fit-grid]::-webkit-scrollbar{width:15px;height:15px;background:#ccc}",
    ));
    doc.body().unwrap().append_child(&sheet).unwrap();
    let bar = f64::from(require_forced_scrollbars("data-fit-grid"));

    let num = |el: &web_glue::dom::Element, prop: &str| -> f64 {
        web_glue::js::Reflect::get(el, &web_glue::JsValue::from_str(prop))
            .unwrap()
            .as_f64()
            .unwrap()
    };

    // `height` pins the parent (the reporter's shape, minus the
    // allowance); `None` leaves it to size from the grid.
    for parent_height in [None, Some(725)] {
        let parent = doc.create_element("div").unwrap();
        let mut css = String::from("display:flex;flex-direction:column;width:390px;");
        if let Some(h) = parent_height {
            css.push_str(&format!("height:{h}px;"));
        }
        parent.set_attribute("style", &css).unwrap();
        doc.get_element_by_id("app").unwrap().append_child(&parent).unwrap();

        let cell_doc = doc.clone();
        let callbacks = GridCallbacks::<web_glue::dom::Node> {
            // 30 × 120 = 3600 wide (scrolls sideways), 3 × 40 = 120 tall.
            col_count: Rc::new(|| 30),
            row_count: Rc::new(|| 3),
            col_width: Rc::new(|_| 120.0),
            row_height: Rc::new(|_| 40.0),
            cell_key: Rc::new(|c, r| (c * 1000 + r) as u64),
            mount_cell: Rc::new(move |_, _| {
                let cell = cell_doc.create_element("div").unwrap();
                (web_glue::JsCast::unchecked_into(cell), 0)
            }),
            release_cell: Rc::new(|_| {}),
            on_scroll: None,
        };
        let node = crate::primitives::virtual_grid::create(&mut backend, callbacks, 1.0);
        let grid: web_glue::dom::Element = node.clone().dyn_into().unwrap();
        grid.set_attribute("data-fit-grid", "").unwrap();
        // The fit recipe, spelled out (both are also the CSS defaults).
        grid.set_attribute("style", &format!("{}flex-grow:0;flex-basis:auto;", grid.get_attribute("style").unwrap_or_default())).unwrap();
        parent.append_child(&node).unwrap();
        // The shim sizes its spacer in a microtask-deferred refresh.
        sleep_ms(30).await;

        let (offset_h, client_h) = (num(&grid, "offsetHeight"), num(&grid, "clientHeight"));
        assert_eq!(num(&grid, "scrollWidth"), 3600.0, "content extent applied ({parent_height:?})");
        assert_eq!(client_h, 120.0, "every row visible ({parent_height:?})");
        assert_eq!(offset_h, 120.0 + bar, "rows + the horizontal bar ({parent_height:?})");
        assert_eq!(num(&grid, "scrollHeight"), client_h, "nothing to scroll vertically ({parent_height:?})");

        crate::primitives::virtual_grid::release(&mut backend, &node);
        sleep_ms(0).await;
        parent.remove();
    }
    sheet.remove();
}

// ---- virtual_grid: no sideways bar while the columns fit ---------------------

/// The CrewForge report (11-18): a table whose columns fit showed a
/// horizontal scrollbar on every step of a sidebar animation. Its columns
/// share a MEASURED scrollport width, so the layout a narrowing produces
/// still has the content at the width before; with `overflow-x: auto`
/// that layout carries a bar until the owner has re-sized the columns.
///
/// The grid holds the axis at `hidden` while its content fits, so the
/// layout that runs ahead of the columns has no bar; content that really
/// is wider gets `auto` back. The bar is forced to a real thickness so
/// its presence shows in `clientHeight` on overlay-scrollbar hosts too.
#[wasm_bindgen_test]
async fn regression_virtual_grid_shows_no_sideways_bar_while_its_columns_trail_a_resize() {
    use runtime_shared::primitives::virtual_grid::GridCallbacks;
    use std::cell::Cell;
    use std::rc::Rc;
    install_mount();
    crate::install_scheduler();
    let backend = Rc::new(std::cell::RefCell::new(WebBackend::new("#app")));
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let sheet = doc.create_element("style").unwrap();
    sheet.set_text_content(Some(
        "[data-trail-grid]::-webkit-scrollbar{width:15px;height:15px;background:#ccc}",
    ));
    doc.body().unwrap().append_child(&sheet).unwrap();
    require_rendering();
    let num = |el: &web_glue::dom::Element, prop: &str| -> f32 {
        web_glue::js::Reflect::get(el, &web_glue::JsValue::from_str(prop))
            .unwrap()
            .as_f64()
            .unwrap() as f32
    };

    // Four columns sharing `width`, as a table's flexible columns share
    // the scrollport. 3 × 40 = 120 tall in a 300px box: no vertical bar.
    let width = Rc::new(Cell::new(400.0f32));
    let w = width.clone();
    let cell_doc = doc.clone();
    let callbacks = GridCallbacks::<web_glue::dom::Node> {
        col_count: Rc::new(|| 4),
        row_count: Rc::new(|| 3),
        col_width: Rc::new(move |_| w.get() / 4.0),
        row_height: Rc::new(|_| 40.0),
        cell_key: Rc::new(|c, r| (c * 1000 + r) as u64),
        mount_cell: Rc::new(move |_, _| {
            let cell = cell_doc.create_element("div").unwrap();
            (web_glue::JsCast::unchecked_into(cell), 0)
        }),
        release_cell: Rc::new(|_| {}),
        on_scroll: None,
    };
    let node = crate::primitives::virtual_grid::create(&mut backend.borrow_mut(), callbacks, 1.0);
    let grid: web_glue::dom::Element = node.clone().dyn_into().unwrap();
    grid.set_attribute("data-trail-grid", "").unwrap();
    let base_style = grid.get_attribute("style").unwrap_or_default();
    let size = |px: u32| {
        // The shim's own inline rules are re-read each time: it rewrites
        // `overflow-x` on the same attribute.
        let now = grid.get_attribute("style").unwrap_or_default();
        let kept: String = now.split(';').filter(|d| !d.trim_start().starts_with("width") && !d.trim().is_empty()).map(|d| format!("{d};")).collect();
        grid.set_attribute("style", &format!("{kept}width:{px}px")).unwrap();
    };
    grid.set_attribute("style", &format!("{base_style}height:300px;")).unwrap();
    size(400);
    doc.get_element_by_id("app").unwrap().append_child(&node).unwrap();
    // The owner: re-sizes its columns to the scrollport, as a table with
    // a filling column does. Subscribed after the shim's own observer,
    // so each resize reaches the shim while the columns are still stale.
    let follow = Rc::new(Cell::new(true));
    let handle = crate::primitives::virtual_grid::make_handle(&node);
    let _sub = {
        let (width, follow, backend, node) = (width.clone(), follow.clone(), backend.clone(), node.clone());
        handle.on_scrollport(move |p| {
            if follow.get() {
                width.set(p.width);
                crate::primitives::virtual_grid::data_changed(&mut backend.borrow_mut(), &node);
            }
        })
    };
    sleep_ms(50).await;
    let sideways = || {
        let cs = web_glue::dom::window().unwrap().get_computed_style(&grid).unwrap().unwrap();
        cs.get_property_value("overflow-x").unwrap()
    };
    // The bar's presence is read off `clientHeight`, which only a host
    // that draws the forced bar can show; `overflow-x` is asserted
    // everywhere.
    let bar = forced_scrollbar_thickness("data-trail-grid") as f32;
    let classic_bars = bar > 0.0;
    let height = |want: f32, why: &str| {
        if classic_bars {
            assert_eq!(num(&grid, "clientHeight"), want, "{why}");
        }
    };
    assert_eq!(num(&grid, "scrollWidth"), 400.0);
    assert_eq!(sideways(), "hidden", "the columns fit: the axis does not scroll");
    height(300.0, "the columns fit: no bar");

    // The box narrows; the columns have not followed yet. These reads are
    // the layout the browser makes before any observer runs.
    size(340);
    assert_eq!(num(&grid, "clientWidth"), 340.0);
    assert_eq!(num(&grid, "scrollWidth"), 400.0, "the content trails the box");
    height(300.0, "no bar while the columns trail the box");
    // The observers run: the shim's sees the stale width first and must
    // not answer by turning the axis on; then the owner's re-sizes.
    sleep_ms(50).await;
    assert_eq!(num(&grid, "scrollWidth"), 340.0);
    assert_eq!(sideways(), "hidden");
    height(300.0, "settled");

    // Columns that do NOT follow the box (fixed widths): the bar comes.
    follow.set(false);
    size(200);
    sleep_ms(50).await;
    assert_eq!(num(&grid, "scrollWidth"), 340.0);
    assert_eq!(sideways(), "auto", "content wider than the box scrolls sideways");
    height(300.0 - bar, "and shows its bar");

    // And goes again once they fit.
    size(340);
    sleep_ms(50).await;
    assert_eq!(sideways(), "hidden");
    height(300.0, "fits again");

    crate::primitives::virtual_grid::release(&mut backend.borrow_mut(), &node);
    sleep_ms(0).await;
    grid.remove();
    sheet.remove();
}

// ---- virtual_grid: the handle reports the scrollport -------------------------

/// Regression for the CrewForge report (10-05): "`VirtualGridHandle`
/// exposes no scrollport client size or scrollbar thickness". The app
/// measured a wrapper view for the grid's visible width, which on a
/// classic-scrollbar browser counts the vertical bar as visible columns.
///
/// The handle now reports the box the cells show through (`clientWidth` /
/// `clientHeight`) and each bar's thickness, and `on_scrollport` follows
/// a bar APPEARING — the case a frame measurement can't see, because the
/// grid's frame doesn't change. The bars are forced to a real thickness
/// with `::-webkit-scrollbar` (15px in Chrome; Safari's can measure 14)
/// so the test means the same on overlay-scrollbar hosts (macOS), and
/// the grid has a 2px border so a reading that forgot to take borders out
/// would show up as a 4px "scrollbar".
#[wasm_bindgen_test]
async fn regression_virtual_grid_handle_reports_scrollport_and_scrollbar_thickness() {
    use runtime_shared::primitives::virtual_grid::{GridCallbacks, Scrollport};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let sheet = doc.create_element("style").unwrap();
    sheet.set_text_content(Some(
        "[data-port-grid]::-webkit-scrollbar{width:15px;height:15px;background:#ccc}",
    ));
    doc.body().unwrap().append_child(&sheet).unwrap();
    require_rendering();
    let bar = require_forced_scrollbars("data-port-grid");
    let num = |el: &web_glue::dom::Element, prop: &str| -> f32 {
        web_glue::js::Reflect::get(el, &web_glue::JsValue::from_str(prop))
            .unwrap()
            .as_f64()
            .unwrap() as f32
    };

    // 30 × 120 = 3600 wide: scrolls sideways. Rows start at 3 × 40 = 120,
    // which fits the 300px box, so there is no vertical bar yet.
    let rows = Rc::new(Cell::new(3usize));
    let r = rows.clone();
    let cell_doc = doc.clone();
    let callbacks = GridCallbacks::<web_glue::dom::Node> {
        col_count: Rc::new(|| 30),
        row_count: Rc::new(move || r.get()),
        col_width: Rc::new(|_| 120.0),
        row_height: Rc::new(|_| 40.0),
        cell_key: Rc::new(|c, r| (c * 1000 + r) as u64),
        mount_cell: Rc::new(move |_, _| {
            let cell = cell_doc.create_element("div").unwrap();
            (web_glue::JsCast::unchecked_into(cell), 0)
        }),
        release_cell: Rc::new(|_| {}),
        on_scroll: None,
    };
    let node = crate::primitives::virtual_grid::create(&mut backend, callbacks, 1.0);
    let grid: web_glue::dom::Element = node.clone().dyn_into().unwrap();
    grid.set_attribute("data-port-grid", "").unwrap();
    grid.set_attribute(
        "style",
        &format!(
            "{}width:390px;height:300px;border:2px solid #000;",
            grid.get_attribute("style").unwrap_or_default()
        ),
    )
    .unwrap();
    let handle = crate::primitives::virtual_grid::make_handle(&node);
    assert_eq!(handle.scrollport(), None, "not in the document yet");
    doc.get_element_by_id("app").unwrap().append_child(&node).unwrap();
    sleep_ms(30).await;

    let seen: Rc<RefCell<Vec<Scrollport>>> = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    let sub = handle.on_scrollport(move |p| s.borrow_mut().push(p));

    // Horizontal bar only.
    let first = handle.scrollport().expect("laid out");
    assert_eq!(first.width, num(&grid, "clientWidth"));
    assert_eq!(first.height, num(&grid, "clientHeight"));
    assert_eq!((first.scrollbar_width, first.scrollbar_height), (0.0, bar), "{first:?}");
    assert_eq!(first.height + first.scrollbar_height + 4.0, num(&grid, "offsetHeight"));
    assert_eq!(*seen.borrow(), vec![first], "the current value arrives at subscribe");

    // 20 rows = 800 tall: a vertical bar appears. The frame is unchanged;
    // only the scrollport shrinks.
    let offset_w = num(&grid, "offsetWidth");
    rows.set(20);
    crate::primitives::virtual_grid::data_changed(&mut backend, &node);
    sleep_ms(50).await;
    assert_eq!(num(&grid, "offsetWidth"), offset_w, "the grid's frame did not move");
    let barred = handle.scrollport().expect("laid out");
    assert_eq!((barred.scrollbar_width, barred.scrollbar_height), (bar, bar), "{barred:?}");
    assert_eq!(barred.width, first.width - bar);
    assert_eq!(
        seen.borrow().last().copied(),
        Some(barred),
        "on_scrollport followed the bar appearing: {:?}",
        seen.borrow()
    );
    assert_eq!(seen.borrow().len(), 2, "no repeats: {:?}", seen.borrow());

    // Dropped: the next change is not delivered.
    drop(sub);
    grid.set_attribute(
        "style",
        &grid.get_attribute("style").unwrap_or_default().replace("width:390px", "width:500px"),
    )
    .unwrap();
    sleep_ms(50).await;
    assert_eq!(seen.borrow().len(), 2);

    crate::primitives::virtual_grid::release(&mut backend, &node);
    sleep_ms(0).await;
    grid.remove();
    sheet.remove();
}

/// REGRESSION TEST.
///
/// A disabled pressable stayed keyboard-focusable on web. A pressable is
/// a `<div role=button tabindex=0>`; `set_disabled` only added the
/// `disabled` attribute, which a `<div>` ignores for focus, so a disabled
/// Button / Switch / Select trigger was still a Tab stop (Enter/Space then
/// did nothing — the press block held, the focusability did not). The fix
/// swaps the div to `tabindex=-1` + `aria-disabled` while disabled,
/// restores its own `tabindex` on re-enable, and blurs it if it held
/// focus.
#[wasm_bindgen_test]
fn regression_web_disabled_pressable_leaves_the_tab_order() {
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();

    let node: web_glue::dom::Node =
        backend.create_pressable_impl(Rc::new(|| {}), &Default::default());
    let el: web_glue::dom::Element = node.clone().unchecked_into();
    doc.body().unwrap().append_child(&el).unwrap();
    let html: web_glue::dom::HtmlElement = node.clone().unchecked_into();
    html.focus().unwrap();
    assert_eq!(el.get_attribute("tabindex").as_deref(), Some("0"));
    assert!(
        doc.active_element().is_some_and(|a| a.as_js().strict_eq(el.as_js())),
        "precondition: an enabled pressable takes focus"
    );

    backend.set_disabled_impl(&node, true);
    assert_eq!(
        el.get_attribute("tabindex").as_deref(),
        Some("-1"),
        "a disabled pressable must leave the Tab order"
    );
    assert_eq!(el.get_attribute("aria-disabled").as_deref(), Some("true"));
    assert!(
        !doc.active_element().is_some_and(|a| a.as_js().strict_eq(el.as_js())),
        "a pressable that goes disabled while focused drops focus"
    );

    backend.set_disabled_impl(&node, false);
    assert_eq!(
        el.get_attribute("tabindex").as_deref(),
        Some("0"),
        "re-enabling restores the pressable's own tabindex"
    );
    assert!(!el.has_attribute("aria-disabled"));
    assert!(!el.has_attribute("data-iy-tabindex"), "the stash is cleared");
    el.remove();
}

/// A disabled `text_input` (idea-ui `Field(disabled = true)`) is a native
/// `<input disabled>`: not focusable, not editable — and if it held focus
/// when it went inert it is blurred, so no engine leaves a disabled field
/// as `document.activeElement`.
#[wasm_bindgen_test]
fn disabled_text_input_is_native_disabled_and_drops_focus() {
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let node = backend.create_text_input_impl(
        "frozen",
        None,
        Rc::new(|_: String| {}),
        None,
        None,
        false,
        &Default::default(),
    );
    let el: web_glue::dom::Element = node.clone().unchecked_into();
    doc.body().unwrap().append_child(&el).unwrap();
    let html: web_glue::dom::HtmlElement = node.clone().unchecked_into();
    html.focus().unwrap();
    assert!(doc.active_element().is_some_and(|a| a.as_js().strict_eq(el.as_js())));

    backend.set_disabled_impl(&node, true);
    assert!(el.has_attribute("disabled"));
    assert!(
        !doc.active_element().is_some_and(|a| a.as_js().strict_eq(el.as_js())),
        "a field that goes disabled while focused drops focus"
    );
    // Native inert: focus() on a disabled input is refused by the browser.
    html.focus().unwrap();
    assert!(
        !doc.active_element().is_some_and(|a| a.as_js().strict_eq(el.as_js())),
        "a disabled input cannot be focused"
    );
    assert!(!el.has_attribute("data-iy-tabindex"), "form controls keep their native path");

    backend.set_disabled_impl(&node, false);
    assert!(!el.has_attribute("disabled"));
    html.focus().unwrap();
    assert!(
        doc.active_element().is_some_and(|a| a.as_js().strict_eq(el.as_js())),
        "re-enabled, the field is focusable again"
    );
    el.remove();
}

/// A disabled `toggle` / `slider` is a native `<input type=checkbox|range
/// disabled>`: a click can't flip it (no `on_change`), it can't take focus,
/// and one that held focus when it went inert is blurred. Before the
/// vocabulary bound `disabled` on these primitives, `set_disabled` never
/// reached them at all; this pins the web half of that path.
#[wasm_bindgen_test]
fn disabled_toggle_and_slider_are_native_disabled_and_drop_focus() {
    use std::cell::Cell;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let flips = Rc::new(Cell::new(0u32));
    let f = flips.clone();
    let toggle = backend.create_toggle_impl(false, Rc::new(move |_| f.set(f.get() + 1)), &Default::default());
    let slider = backend.create_slider_impl(0.5, 0.0, 1.0, None, Rc::new(|_| {}), &Default::default());
    for node in [&toggle, &slider] {
        let el: web_glue::dom::Element = node.clone().unchecked_into();
        doc.body().unwrap().append_child(&el).unwrap();
        let html: web_glue::dom::HtmlElement = node.clone().unchecked_into();
        html.focus().unwrap();
        assert!(doc.active_element().is_some_and(|a| a.as_js().strict_eq(el.as_js())), "precondition: focusable");

        backend.set_disabled_impl(node, true);
        assert!(el.has_attribute("disabled"));
        assert!(
            !doc.active_element().is_some_and(|a| a.as_js().strict_eq(el.as_js())),
            "a control that goes disabled while focused drops focus"
        );
        html.focus().unwrap();
        assert!(
            !doc.active_element().is_some_and(|a| a.as_js().strict_eq(el.as_js())),
            "a disabled control cannot be focused"
        );
        assert!(!el.has_attribute("data-iy-tabindex"), "form controls keep their native path");
    }

    // A click on the disabled checkbox is refused by the browser: no flip,
    // no `change` event, so `on_change` never fires.
    let toggle_html: web_glue::dom::HtmlElement = toggle.clone().unchecked_into();
    toggle_html.click();
    assert_eq!(flips.get(), 0, "a disabled toggle must not report a flip");

    backend.set_disabled_impl(&toggle, false);
    toggle_html.click();
    assert_eq!(flips.get(), 1, "re-enabled, a click flips it");
    for node in [&toggle, &slider] {
        let el: web_glue::dom::Element = node.clone().unchecked_into();
        el.remove();
    }
}

/// Dispatch a bubbling, cancelable `ty` ("keydown"/"keyup") on `target` with
/// the given `key`/`code`/`repeat`; returns whether the default was prevented.
fn dispatch_key(target: &web_glue::dom::Element, ty: &str, key: &str, code: &str, repeat: bool) -> bool {
    let init = web_glue::dom::KeyboardEventInit::new();
    init.set_key(key);
    init.set_code(code);
    init.set_repeat(repeat);
    init.set_bubbles(true);
    init.set_cancelable(true);
    let ev = web_glue::dom::KeyboardEvent::new_with_keyboard_event_init_dict(ty, &init)
        .expect("construct keyboard event");
    target.dispatch_event(&ev).expect("dispatch keyboard event");
    ev.default_prevented()
}

/// REGRESSION TEST (game controls): the app-level key source delivered only
/// `keydown`, so a game could never see a key RELEASE and held-key movement
/// was impossible. The sink must receive keydown AND keyup — with the DOM's
/// physical `code` and `repeat` — from keys bubbling out of any element,
/// honor `PreventDefault` (no page scroll on Space), report window `blur` as
/// focus loss, and detach everything on `None`.
#[wasm_bindgen_test]
fn regression_web_app_keyboard_delivers_down_up_and_blur() {
    use runtime_shared::primitives::key::{AppKeyEvent, KeyOutcome, KeyPhase, KeyboardSink};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let seen: Rc<RefCell<Vec<AppKeyEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let blurs = Rc::new(Cell::new(0u32));
    let (s, b) = (seen.clone(), blurs.clone());
    let sink = KeyboardSink::new(
        move |e| {
            s.borrow_mut().push(e.clone());
            if e.code == "Space" { KeyOutcome::PreventDefault } else { KeyOutcome::Default }
        },
        move || b.set(b.get() + 1),
    );
    backend.set_keyboard_sink_impl(Some(sink));

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();

    assert!(!dispatch_key(&el, "keydown", "w", "KeyW", false));
    assert!(!dispatch_key(&el, "keydown", "w", "KeyW", true));
    assert!(!dispatch_key(&el, "keyup", "w", "KeyW", false));
    assert!(dispatch_key(&el, "keydown", " ", "Space", false), "PreventDefault must cancel the event");

    {
        let seen = seen.borrow();
        let got: Vec<(KeyPhase, &str, bool)> =
            seen.iter().map(|e| (e.phase, e.code.as_str(), e.repeat)).collect();
        assert_eq!(
            got,
            vec![
                (KeyPhase::Down, "KeyW", false),
                (KeyPhase::Down, "KeyW", true),
                (KeyPhase::Up, "KeyW", false),
                (KeyPhase::Down, "Space", false),
            ]
        );
    }

    let win = web_glue::dom::window().unwrap();
    win.dispatch_event(&web_glue::dom::Event::new("blur").unwrap()).unwrap();
    assert_eq!(blurs.get(), 1, "window blur must report focus loss");

    backend.set_keyboard_sink_impl(None);
    dispatch_key(&el, "keydown", "a", "KeyA", false);
    win.dispatch_event(&web_glue::dom::Event::new("blur").unwrap()).unwrap();
    assert_eq!(seen.borrow().len(), 4, "None must detach the key listeners");
    assert_eq!(blurs.get(), 1, "None must detach the blur listener");
    el.remove();
}

// ---------------------------------------------------------------------------
// App-level pointer source + app state (game input without a JS shim)
// ---------------------------------------------------------------------------

/// Construct `new <class>(ty, init)` where `init` is a plain object with the
/// given numeric / string / bool fields — reaches fields the init-dict
/// helpers don't model (`movementX`, `deltaMode`, …).
fn synth_event<T: JsCast>(class: &str, ty: &str, fields: &[(&str, web_glue::JsValue)]) -> T {
    let init = web_glue::js::Object::new();
    for (k, v) in [("bubbles", web_glue::JsValue::from(true)), ("cancelable", web_glue::JsValue::from(true))]
        .into_iter()
        .chain(fields.iter().map(|(k, v)| (*k, v.clone())))
    {
        web_glue::js::Reflect::set(init.as_ref(), &web_glue::JsValue::from_str(k), &v).unwrap();
    }
    web_glue::dom::new_event(class, ty, &init).expect("construct event")
}

fn num(v: f64) -> web_glue::JsValue {
    web_glue::JsValue::from_f64(v)
}

/// Dispatch `ev` on `target`; returns whether its default was prevented.
fn fire(target: &impl AsRef<web_glue::JsValue>, ev: &web_glue::dom::Event) -> bool {
    let t: web_glue::dom::EventTarget = target.as_ref().clone().unchecked_into();
    t.dispatch_event(ev).expect("dispatch");
    ev.default_prevented()
}

type PointerLog = std::rc::Rc<std::cell::RefCell<Vec<runtime_shared::pointer_input::AppPointerEvent>>>;

fn recording_pointer_sink(
    prevent: impl Fn(&runtime_shared::pointer_input::AppPointerEvent) -> bool + 'static,
) -> (
    runtime_shared::pointer_input::PointerSink,
    PointerLog,
    std::rc::Rc<std::cell::RefCell<Vec<bool>>>,
    std::rc::Rc<std::cell::Cell<u32>>,
) {
    use runtime_shared::pointer_input::{PointerOutcome, PointerSink};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    let seen: PointerLog = Rc::new(RefCell::new(Vec::new()));
    let locks = Rc::new(RefCell::new(Vec::new()));
    let blurs = Rc::new(Cell::new(0u32));
    let (s, l, b) = (seen.clone(), locks.clone(), blurs.clone());
    let sink = PointerSink::new(
        move |e| {
            s.borrow_mut().push(e.clone());
            if prevent(e) { PointerOutcome::PreventDefault } else { PointerOutcome::Default }
        },
        move |locked| l.borrow_mut().push(locked),
        move || b.set(b.get() + 1),
    );
    (sink, seen, locks, blurs)
}

/// REGRESSION TEST (game input JS shim): a game had to listen on `document`
/// itself for page-wide mouse buttons, movement and wheel, and to suppress
/// the context menu and wheel scrolling during play. The app-level pointer
/// source must deliver mouse down/up (DOM button numbering mapped), moves
/// with `movementX/Y` as `dx`/`dy` and app-root-relative `x`/`y`, wheel in
/// pixels (line mode ×16), honor `PreventDefault` (mousedown, wheel, and the
/// `contextmenu` following a prevented secondary press — once), skip the
/// compatibility mouse events of a finger tap, report window blur as focus
/// loss, and detach everything on `None`.
#[wasm_bindgen_test]
fn regression_web_app_pointer_delivers_buttons_moves_wheel_and_suppresses_menu() {
    use runtime_shared::pointer_input::{MouseButton, PointerPhase};

    install_mount();
    let mut backend = WebBackend::new("#app");
    let (sink, seen, _locks, blurs) = recording_pointer_sink(|e| {
        e.phase == PointerPhase::Wheel || (e.phase == PointerPhase::Down && e.button == Some(MouseButton::Secondary))
    });
    backend.set_pointer_sink_impl(Some(sink));

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();
    let rect = backend.mount.get_bounding_client_rect();

    let mv: web_glue::dom::Event = synth_event(
        "PointerEvent",
        "pointermove",
        &[
            ("pointerType", web_glue::JsValue::from_str("mouse")),
            ("clientX", num(100.0)),
            ("clientY", num(50.0)),
            ("movementX", num(7.0)),
            ("movementY", num(-3.0)),
            ("shiftKey", web_glue::JsValue::from(true)),
        ],
    );
    fire(&el, &mv);

    let md = |button: f64| -> web_glue::dom::Event {
        synth_event("MouseEvent", "mousedown", &[("button", num(button)), ("clientX", num(100.0)), ("clientY", num(50.0))])
    };
    let mu = |button: f64| -> web_glue::dom::Event {
        synth_event("MouseEvent", "mouseup", &[("button", num(button)), ("clientX", num(100.0)), ("clientY", num(50.0))])
    };
    assert!(!fire(&el, &md(0.0)), "an unprevented primary down keeps its default");
    assert!(!fire(&el, &mu(0.0)));
    assert!(fire(&el, &md(2.0)), "PreventDefault on a secondary down cancels the mousedown");
    let menu = || -> web_glue::dom::Event { synth_event("MouseEvent", "contextmenu", &[("button", num(2.0))]) };
    assert!(fire(&el, &menu()), "the contextmenu after a prevented secondary down is cancelled");
    assert!(!fire(&el, &menu()), "…only that one");
    assert!(!fire(&el, &mu(2.0)), "an Up returning Default keeps its default");
    assert!(!fire(&el, &md(4.0)));

    let wheel: web_glue::dom::Event = synth_event(
        "WheelEvent",
        "wheel",
        &[("deltaY", num(3.0)), ("deltaX", num(-1.0)), ("deltaMode", num(1.0))],
    );
    assert!(fire(&el, &wheel), "PreventDefault on a wheel cancels the page scroll");

    // A finger tap: pointerdown(touch) then the browser's compat mousedown.
    let tap: web_glue::dom::Event =
        synth_event("PointerEvent", "pointerdown", &[("pointerType", web_glue::JsValue::from_str("touch"))]);
    fire(&el, &tap);
    fire(&el, &md(0.0));
    fire(&el, &mu(0.0));

    {
        let seen = seen.borrow();
        let got: Vec<(PointerPhase, Option<MouseButton>)> = seen.iter().map(|e| (e.phase, e.button)).collect();
        assert_eq!(
            got,
            vec![
                (PointerPhase::Move, None),
                (PointerPhase::Down, Some(MouseButton::Primary)),
                (PointerPhase::Up, Some(MouseButton::Primary)),
                (PointerPhase::Down, Some(MouseButton::Secondary)),
                (PointerPhase::Up, Some(MouseButton::Secondary)),
                (PointerPhase::Down, Some(MouseButton::Forward)),
                (PointerPhase::Wheel, None),
            ],
            "touch compat mouse events must be skipped"
        );
        let m = &seen[0];
        assert_eq!((m.dx, m.dy), (7.0, -3.0));
        assert_eq!(m.x, (100.0 - rect.left()) as f32, "x is relative to the app root");
        assert_eq!(m.y, (50.0 - rect.top()) as f32);
        assert!(m.shift);
        let w = &seen[6];
        assert_eq!((w.wheel_dx, w.wheel_dy), (-16.0, 48.0), "line-mode wheel converts at 16 px/line");
    }

    let win = web_glue::dom::window().unwrap();
    win.dispatch_event(&web_glue::dom::Event::new("blur").unwrap()).unwrap();
    assert_eq!(blurs.get(), 1, "window blur must report focus loss");

    backend.set_pointer_sink_impl(None);
    fire(&el, &md(0.0));
    fire(&el, &mv);
    assert!(!fire(&el, &md(2.0)), "None must detach the mousedown listener");
    win.dispatch_event(&web_glue::dom::Event::new("blur").unwrap()).unwrap();
    assert_eq!(seen.borrow().len(), 7, "None must detach every pointer listener");
    assert_eq!(blurs.get(), 1, "None must detach the blur listener");
    el.remove();
}

/// Regression (#332): idea-ui's menu rows follow the pointer through the
/// app-level source and never cancel a wheel, yet the source's `wheel`
/// listener was always non-passive, so Chrome held every wheel and
/// trackpad scroll on the page until the main thread answered. A sink that
/// says it never cancels wheels gets a passive listener: the recording
/// sink below breaks that promise and answers `PreventDefault`, and the
/// browser ignores a passive listener's `preventDefault`, so the event
/// comes back not prevented. Swapping in a sink that may cancel
/// re-registers it non-passive, and swapping back makes it passive again.
#[wasm_bindgen_test]
fn regression_web_app_pointer_wheel_listener_is_passive_unless_the_sink_cancels_wheels() {
    use runtime_shared::pointer_input::PointerPhase;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let prevent_wheels = |e: &runtime_shared::pointer_input::AppPointerEvent| e.phase == PointerPhase::Wheel;
    let (passive, seen, _locks, _blurs) = recording_pointer_sink(prevent_wheels);
    backend.set_pointer_sink_impl(Some(passive.with_cancels_wheel(false)));

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let el = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&el).unwrap();
    let wheel = || -> web_glue::dom::Event {
        synth_event("WheelEvent", "wheel", &[("deltaY", num(30.0)), ("deltaMode", num(0.0))])
    };

    assert!(!fire(&el, &wheel()), "a sink that never cancels wheels must listen passively");
    assert_eq!(seen.borrow().len(), 1, "a passive listener still delivers the wheel");

    let (cancelling, seen2, _l, _b) = recording_pointer_sink(prevent_wheels);
    backend.set_pointer_sink_impl(Some(cancelling));
    assert!(fire(&el, &wheel()), "a sink that may cancel wheels re-registers the listener non-passive");
    assert_eq!(seen2.borrow().len(), 1, "exactly one wheel listener after the swap");

    let (passive_again, seen3, _l, _b) = recording_pointer_sink(prevent_wheels);
    backend.set_pointer_sink_impl(Some(passive_again.with_cancels_wheel(false)));
    assert!(!fire(&el, &wheel()), "back to passive when no listener cancels wheels");
    assert_eq!(seen3.borrow().len(), 1);

    backend.set_pointer_sink_impl(None);
    fire(&el, &wheel());
    assert_eq!(seen3.borrow().len(), 1, "None detaches the wheel listener");
    el.remove();
}

/// REGRESSION TEST (pointer lock shim): the lock must be REQUESTED on the
/// app root, a refusal must come back as `lock_changed(false)` (headless
/// Chrome refuses: no user gesture), and a `pointerlockchange` that leaves
/// the app unlocked (Esc, tab switch) must report `false` too. A real grant
/// can't be produced in an automated browser without a trusted gesture.
#[wasm_bindgen_test]
async fn regression_web_pointer_lock_refusal_and_loss_report_unlocked() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let (sink, _seen, locks, _blurs) = recording_pointer_sink(|_| false);
    backend.set_pointer_sink_impl(Some(sink));

    backend.set_pointer_lock_impl(true);
    for _ in 0..20 {
        if !locks.borrow().is_empty() {
            break;
        }
        sleep_ms(25).await;
    }
    assert_eq!(*locks.borrow(), vec![false], "a refused request reports unlocked");

    let doc = web_glue::dom::window().unwrap().document().unwrap();
    doc.dispatch_event(&web_glue::dom::Event::new("pointerlockchange").unwrap()).unwrap();
    assert_eq!(*locks.borrow(), vec![false, false], "a lock change away from the app reports unlocked");
    doc.dispatch_event(&web_glue::dom::Event::new("pointerlockerror").unwrap()).unwrap();
    assert_eq!(locks.borrow().len(), 3, "pointerlockerror reports unlocked");

    // Release is safe when nothing is locked; teardown detaches the lock
    // listeners.
    backend.set_pointer_lock_impl(false);
    backend.set_pointer_sink_impl(None);
    doc.dispatch_event(&web_glue::dom::Event::new("pointerlockchange").unwrap()).unwrap();
    assert_eq!(locks.borrow().len(), 3, "None must detach the lock listeners");
}

/// REGRESSION TEST (cursor-hiding shim): `set_cursor_hidden(true)` must hide
/// the cursor over the app INCLUDING elements with their own `cursor`
/// (a button's `cursor: pointer` used to show through an inline
/// `cursor: none` on the root), `false` must restore it, and tearing the
/// source down must restore it as well.
#[wasm_bindgen_test]
fn regression_web_cursor_hidden_covers_descendants_and_restores() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let win = web_glue::dom::window().unwrap();
    let child: web_glue::dom::HtmlElement = doc.create_element("div").unwrap().unchecked_into();
    child.style().set_property("cursor", "pointer").unwrap();
    backend.mount.append_child(&child).unwrap();
    let cursor_of = |el: &web_glue::dom::HtmlElement| {
        win.get_computed_style(el).unwrap().unwrap().get_property_value("cursor").unwrap()
    };
    assert_eq!(cursor_of(&child), "pointer");

    let (sink, ..) = recording_pointer_sink(|_| false);
    backend.set_pointer_sink_impl(Some(sink));
    backend.set_cursor_hidden_impl(true);
    assert_eq!(cursor_of(&child), "none", "a descendant's own cursor must be hidden too");
    backend.set_cursor_hidden_impl(false);
    assert_eq!(cursor_of(&child), "pointer", "showing restores the author cursor");

    backend.set_cursor_hidden_impl(true);
    backend.set_pointer_sink_impl(None);
    assert_eq!(cursor_of(&child), "pointer", "source teardown restores the cursor");
    child.remove();
}

/// REGRESSION TEST (kiosk idle clock fired mid-form): every interaction —
/// in a nested element, including a non-bubbling `scroll` and an element
/// that stops propagation — must tick `user_activity()`, and the observer
/// must never `preventDefault` the event it saw.
#[wasm_bindgen_test]
fn regression_web_user_activity_sees_every_interaction() {
    use runtime_shared::user_activity;

    crate::app_state_source::install();
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let body = doc.body().unwrap();
    let inner = doc.create_element("div").unwrap();
    body.append_child(&inner).unwrap();
    // A widget that swallows its own events (a button, a signature pad).
    let _swallow: Vec<_> = ["pointerdown", "keydown", "wheel", "touchstart", "input"]
        .into_iter()
        .map(|ty| crate::glue_dom::listen_fn(&inner, ty, Default::default(), |e: web_glue::dom::Event| e.stop_propagation()))
        .collect();

    for ty in ["pointerdown", "touchstart", "keydown", "wheel", "input"] {
        // Reset per event: the substrate throttles to one tick per frame,
        // and these synthetic events all land inside one.
        user_activity::reset_for_tests();
        let ev: web_glue::dom::Event = synth_event("Event", ty, &[]);
        assert!(!fire(&inner, &ev), "{ty}: the activity observer must not preventDefault");
        assert_eq!(user_activity::count(), 1, "{ty} reaching a propagation-stopping element ticks activity");
    }
    user_activity::reset_for_tests();
    let scroll: web_glue::dom::Event = {
        let init = web_glue::js::Object::new();
        web_glue::dom::new_event("Event", "scroll", &init).unwrap() // bubbles: false, like a real scroll
    };
    fire(&inner, &scroll);
    assert_eq!(user_activity::count(), 1, "a non-bubbling element scroll ticks activity");

    crate::app_state_source::remove();
    user_activity::reset_for_tests();
    fire(&inner, &synth_event::<web_glue::dom::Event>("Event", "pointerdown", &[]));
    assert_eq!(user_activity::count(), 0, "remove() detaches the activity listeners");
    inner.remove();
}

/// REGRESSION TEST (focus / visibility / activation shim): the app-state
/// observers must report window focus and blur, page visibility, and the
/// first user activation (sticky; the listeners go away after it).
#[wasm_bindgen_test]
fn regression_web_app_state_reports_focus_visibility_and_activation() {
    use runtime_shared::app_state;

    app_state::reset_for_tests();
    crate::app_state_source::install();
    let win = web_glue::dom::window().unwrap();
    let doc = win.document().unwrap();
    let activated_at_boot = win.navigator().user_activation_has_been_active().unwrap_or(false);
    assert_eq!(app_state::current().user_activated, activated_at_boot, "boot reports the browser's activation");
    assert_eq!(app_state::current().focused, doc.has_focus());

    win.dispatch_event(&web_glue::dom::Event::new("blur").unwrap()).unwrap();
    assert!(!app_state::current().focused, "window blur reports unfocused");
    win.dispatch_event(&web_glue::dom::Event::new("focus").unwrap()).unwrap();
    assert!(app_state::current().focused, "window focus reports focused");

    app_state::report(app_state::AppStateChange::Visible(false));
    doc.dispatch_event(&web_glue::dom::Event::new("visibilitychange").unwrap()).unwrap();
    assert_eq!(
        app_state::current().visible,
        doc.visibility_state() != "hidden",
        "visibilitychange re-reads document.visibilityState"
    );

    let key: web_glue::dom::Event = synth_event("KeyboardEvent", "keydown", &[("key", web_glue::JsValue::from_str("a"))]);
    fire(&doc, &key);
    assert!(app_state::current().user_activated, "the first keydown activates");

    crate::app_state_source::remove();
    win.dispatch_event(&web_glue::dom::Event::new("blur").unwrap()).unwrap();
    assert!(app_state::current().focused, "remove() detaches the observers");
    app_state::reset_for_tests();
}

/// The `text_input` soft-keyboard hint renders as `inputmode` (+ the
/// autofill / auto-correct attributes), never as a `type` change: `type`
/// stays owned by `secure`, so the two compose in either order, and a
/// kind flipped back to `Default` leaves no stale attribute behind.
/// Before the hint existed an email field opened the plain keyboard on a
/// phone (no `@` / `.com` row) and a phone field got no digit pad.
#[wasm_bindgen_test]
fn regression_text_input_keyboard_sets_inputmode_and_composes_with_secure() {
    use runtime_shared::primitives::text_input::KeyboardKind;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let node = backend.create_text_input_impl(
        "",
        None,
        Rc::new(|_: String| {}),
        None,
        None,
        false,
        &Default::default(),
    );
    let el: web_glue::dom::Element = node.clone().unchecked_into();
    let input: web_glue::dom::HtmlInputElement = node.clone().unchecked_into();

    backend.update_text_input_keyboard_impl(&node, KeyboardKind::Email);
    assert_eq!(el.get_attribute("inputmode").as_deref(), Some("email"));
    assert_eq!(el.get_attribute("autocomplete").as_deref(), Some("email"));
    assert_eq!(el.get_attribute("autocapitalize").as_deref(), Some("off"));
    assert_eq!(input.type_(), "text", "the hint never changes `type`");

    // `secure` after the hint: masked, keyboard kept.
    backend.update_text_input_secure_impl(&node, true);
    assert_eq!(input.type_(), "password");
    assert_eq!(el.get_attribute("inputmode").as_deref(), Some("email"));

    // A hint change while masked keeps the mask.
    backend.update_text_input_keyboard_impl(&node, KeyboardKind::Number);
    assert_eq!(input.type_(), "password");
    assert_eq!(el.get_attribute("inputmode").as_deref(), Some("numeric"));
    assert_eq!(el.get_attribute("autocomplete"), None, "Email's autofill hint is cleared");
    assert_eq!(el.get_attribute("autocapitalize"), None);

    backend.update_text_input_keyboard_impl(&node, KeyboardKind::Default);
    for name in crate::primitives::text_input::KEYBOARD_ATTRS {
        assert_eq!(el.get_attribute(name), None, "`{name}` cleared for Default");
    }
}

/// Regression: nothing set a field's return-key label, so the phone's key
/// always read "return". `ReturnKey` renders as `enterkeyhint`, and
/// `Default` removes it.
#[wasm_bindgen_test]
fn regression_text_input_return_key_sets_enterkeyhint() {
    use runtime_shared::primitives::text_input::ReturnKey;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let node =
        backend.create_text_input_impl("", None, Rc::new(|_: String| {}), None, None, false, &Default::default());
    let el: web_glue::dom::Element = node.clone().unchecked_into();
    for (key, want) in [(ReturnKey::Next, "next"), (ReturnKey::Go, "go"), (ReturnKey::Send, "send")] {
        backend.update_text_input_return_key_impl(&node, key);
        assert_eq!(el.get_attribute("enterkeyhint").as_deref(), Some(want));
    }
    backend.update_text_input_return_key_impl(&node, ReturnKey::Default);
    assert_eq!(el.get_attribute("enterkeyhint"), None);
}

/// Regression: an editor's placeholder had no ink of its own. The ink
/// rides a custom property plus a marker attribute that one shared
/// `::placeholder` rule reads; `None` removes both so the browser's own
/// placeholder returns. Same for `<textarea>`.
#[wasm_bindgen_test]
fn regression_placeholder_color_reaches_the_placeholder_rule() {
    use runtime_shared::Color;
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let input = backend.create_text_input_impl("", Some("Name"), Rc::new(|_: String| {}), None, None, false, &Default::default());
    let area = backend.create_text_area_impl("", Some("Notes"), true, None, None, Rc::new(|_: String| {}), None, &Default::default());
    for node in [&input, &area] {
        let el: web_glue::dom::HtmlElement = node.clone().unchecked_into();
        backend.update_placeholder_color_impl(node, Some(&Color("#123456".into())));
        assert!(el.has_attribute("data-idealyst-placeholder-color"));
        assert_eq!(el.style().get_property_value("--idealyst-placeholder-color").unwrap(), "#123456");
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let rule = doc.get_element_by_id("idealyst-placeholder-color").expect("the shared rule is installed");
        assert!(rule.text_content().unwrap_or_default().contains("::placeholder"));

        backend.update_placeholder_color_impl(node, None);
        assert!(!el.has_attribute("data-idealyst-placeholder-color"));
        assert_eq!(el.style().get_property_value("--idealyst-placeholder-color").unwrap(), "");
    }
}

// ---- scroll_view: two axes ----------------------------------------------------

/// A `ScrollAxis::Both` scroller pans on both axes, `on_scroll` reports
/// both offsets, and a sticky `top: 0` + `left: 0` child — a pinned table
/// header's corner cell — stays at the scroller's top-left corner however
/// far it scrolls either way.
#[wasm_bindgen_test]
async fn two_axis_scroll_view_pans_both_ways_and_pins_a_sticky_corner() {
    use runtime_shared::ScrollAxis;
    use std::cell::Cell;
    use std::rc::Rc;
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let app = doc.get_element_by_id("app").unwrap();

    let seen = Rc::new(Cell::new((0.0f32, 0.0f32)));
    let seen_cb = seen.clone();
    let node = crate::primitives::scroll_view::create(
        &mut backend,
        ScrollAxis::Both,
        Some(Rc::new(move |x, y| seen_cb.set((x, y)))),
    );
    let scroller: web_glue::dom::HtmlElement = node.clone().dyn_into().unwrap();
    let style = scroller.style();
    style.set_property("width", "300px").unwrap();
    style.set_property("height", "200px").unwrap();
    style.set_property("align-items", "flex-start").unwrap();
    let corner = doc.create_element("div").unwrap();
    corner
        .set_attribute("style", "position:sticky;top:0;left:0;z-index:3;width:60px;height:30px;flex-shrink:0")
        .unwrap();
    let body = doc.create_element("div").unwrap();
    body.set_attribute("style", "width:1000px;height:900px;flex-shrink:0").unwrap();
    scroller.append_child(&corner).unwrap();
    scroller.append_child(&body).unwrap();
    app.append_child(&node).unwrap();

    assert!(scroller.scroll_width() >= 1000, "content overflows sideways");
    assert!(scroller.scroll_height() >= 900, "content overflows downward");
    scroller.set_scroll_left(150);
    scroller.set_scroll_top(120);
    assert_eq!((scroller.scroll_left(), scroller.scroll_top()), (150, 120), "both axes scrolled");
    // Not a fixed sleep: `scroll` fires at the next rendering update, which
    // a loaded machine can push past any timeout (this assertion failed
    // after `sleep_ms(30)` under parallel builds). The frame's scroll steps
    // dispatch it before that frame's animation-frame callbacks run.
    next_frame().await;
    assert_eq!(seen.get(), (150.0, 120.0), "on_scroll reports both offsets");

    let outer = scroller.get_bounding_client_rect();
    let pinned = corner.get_bounding_client_rect();
    assert!(
        (pinned.left() - outer.left()).abs() < 0.5 && (pinned.top() - outer.top()).abs() < 0.5,
        "the corner stays at the scroller's top-left on both axes: corner ({}, {}) vs scroller ({}, {})",
        pinned.left(),
        pinned.top(),
        outer.left(),
        outer.top()
    );

    // Both axes are real scroll containers the reader can pan, not a
    // clipped (`hidden`) cross axis that only script can move.
    assert_eq!(style.get_property_value("overflow-x").unwrap(), "auto");
    assert_eq!(style.get_property_value("overflow-y").unwrap(), "auto");
    node.unchecked_ref::<web_glue::dom::Element>().remove();
}

/// Regression: a mostly-vertical wheel or trackpad gesture over a two-axis
/// scroller drifted it sideways on the web, while iOS and Android lock such
/// a drag to its axis. The scroller now takes a locked wheel event itself
/// (scrolling only that axis), and leaves a diagonal one to the browser.
/// A synthetic wheel event never scrolls an element natively, so any
/// movement here is the lock's own.
#[wasm_bindgen_test]
async fn regression_two_axis_scroll_view_locks_a_wheel_gesture_to_its_axis() {
    use runtime_shared::ScrollAxis;
    install_mount();
    crate::install_scheduler();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let app = doc.get_element_by_id("app").unwrap();
    let node = crate::primitives::scroll_view::create(&mut backend, ScrollAxis::Both, None);
    let scroller: web_glue::dom::HtmlElement = node.clone().dyn_into().unwrap();
    scroller.style().set_property("width", "300px").unwrap();
    scroller.style().set_property("height", "200px").unwrap();
    scroller.style().set_property("align-items", "flex-start").unwrap();
    let body = doc.create_element("div").unwrap();
    body.set_attribute("style", "width:1000px;height:900px;flex-shrink:0").unwrap();
    scroller.append_child(&body).unwrap();
    app.append_child(&node).unwrap();

    let num = |v: f64| web_glue::JsValue::from(v);
    let wheel = |dx: f64, dy: f64| -> web_glue::dom::Event {
        synth_event("WheelEvent", "wheel", &[("deltaX", num(dx)), ("deltaY", num(dy)), ("deltaMode", num(0.0))])
    };
    // Mostly down: taken, and only the vertical axis moves.
    assert!(fire(&scroller, &wheel(6.0, 80.0)), "a locked wheel event is taken from the browser");
    assert_eq!((scroller.scroll_left(), scroller.scroll_top()), (0, 80), "only the vertical axis scrolled");
    // The same gesture wobbling sideways stays locked to vertical.
    assert!(fire(&scroller, &wheel(30.0, 20.0)));
    assert_eq!((scroller.scroll_left(), scroller.scroll_top()), (0, 100));

    // A pause ends the gesture; a diagonal one is the browser's to pan.
    sleep_ms(200).await;
    assert!(!fire(&scroller, &wheel(40.0, 40.0)), "a diagonal gesture is left to the browser");
    node.unchecked_ref::<web_glue::dom::Element>().remove();
}

/// A row whose `on_touch` taps, holding a child that OBSERVES its presses
/// the way the stock long-press does (#683). `hold` makes the child consume
/// what it hears next, as a long-press does once its timer fired.
struct ObservedRow {
    row_taps: std::rc::Rc<std::cell::Cell<u32>>,
    child_heard: std::rc::Rc<std::cell::RefCell<Vec<runtime_shared::TouchPhase>>>,
    hold: std::rc::Rc<std::cell::Cell<bool>>,
    child: web_glue::dom::Element,
}

fn observed_row() -> ObservedRow {
    use runtime_shared::{tap, TapRecognizer, TouchPhase, TouchResponse};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let row = doc.create_element("div").unwrap();
    doc.body().unwrap().append_child(&row).unwrap();
    let child = doc.create_element("div").unwrap();
    row.append_child(&child).unwrap();

    let row_taps = Rc::new(Cell::new(0u32));
    let on_tap = {
        let row_taps = row_taps.clone();
        tap(TapRecognizer::new(), move || row_taps.set(row_taps.get() + 1))
    };
    backend.install_touch_handler_impl(&row.clone().unchecked_into(), on_tap);

    let child_heard = Rc::new(RefCell::new(Vec::new()));
    let hold = Rc::new(Cell::new(false));
    {
        let (heard, hold) = (child_heard.clone(), hold.clone());
        backend.install_touch_handler_impl(
            &child.clone().unchecked_into(),
            Rc::new(move |ev: &runtime_shared::TouchEvent| {
                heard.borrow_mut().push(ev.phase);
                match ev.phase {
                    TouchPhase::Began => TouchResponse::OBSERVED,
                    _ if hold.get() => TouchResponse::CONSUMED,
                    _ => TouchResponse::OBSERVED,
                }
            }),
        );
    }
    ObservedRow { row_taps, child_heard, hold, child }
}

/// REGRESSION TEST (#683).
///
/// A Tooltip trigger's long-press observes its press; a short press on it
/// must still reach the row's tap, and the observer must hear the release.
/// Before observers existed the long-press consumed the `Began`, which
/// stopped propagation, so the row never heard the press.
#[wasm_bindgen_test]
fn regression_683_web_short_press_on_an_observer_taps_the_row() {
    use runtime_shared::TouchPhase;
    let r = observed_row();
    dispatch_bubbling_pointer(&r.child, "pointerdown", 683);
    dispatch_bubbling_pointer(&r.child, "pointerup", 683);
    assert_eq!(r.row_taps.get(), 1, "the row's tap hears a press its child only observes");
    assert_eq!(*r.child_heard.borrow(), [TouchPhase::Began, TouchPhase::Ended]);
    assert_eq!(crate::primitives::touch::observer_count(683), 0, "the route ends with the press");
}

/// REGRESSION TEST (#683).
///
/// A held press: the observer consumes once it recognizes and takes the
/// press over, so the row's tap is cancelled rather than ended.
#[wasm_bindgen_test]
fn regression_683_web_observer_that_recognizes_takes_the_press_from_the_row() {
    use runtime_shared::TouchPhase;
    let r = observed_row();
    dispatch_bubbling_pointer(&r.child, "pointerdown", 683);
    r.hold.set(true);
    dispatch_bubbling_pointer(&r.child, "pointermove", 683);
    // The child owns the press now: its own listeners deliver the release.
    dispatch_bubbling_pointer(&r.child, "pointerup", 683);
    assert_eq!(r.row_taps.get(), 0, "a recognized hold must not tap the row");
    assert_eq!(
        *r.child_heard.borrow(),
        [TouchPhase::Began, TouchPhase::Moved, TouchPhase::Ended],
        "the taker hears each event once",
    );
}

/// REGRESSION TEST (#683): takeover on the release itself.
#[wasm_bindgen_test]
fn regression_683_web_observer_taking_the_release_cancels_the_rows_tap() {
    use runtime_shared::TouchPhase;
    let r = observed_row();
    dispatch_bubbling_pointer(&r.child, "pointerdown", 683);
    r.hold.set(true);
    dispatch_bubbling_pointer(&r.child, "pointerup", 683);
    assert_eq!(r.row_taps.get(), 0, "a recognized hold must not tap the row");
    assert_eq!(*r.child_heard.borrow(), [TouchPhase::Began, TouchPhase::Ended]);
}

/// REGRESSION TEST (#1983, iOS Safari double-tap zoom): two quick presses on
/// a button zoomed the page, because `touch-action` was `auto` on every
/// element. A pressable, and a plain view beside it, now compute
/// `manipulation` (pan and pinch stay on, double-tap zoom is off), and a node
/// with a touch handler keeps it too (a claim, not `touch-action`, stops the
/// browser's pan there; see `regression_tap_cell_swipe_scrolls_*`).
#[wasm_bindgen_test]
fn regression_ios_double_tap_zoom_pressables_get_touch_action_manipulation() {
    use std::rc::Rc;
    install_mount();
    let mut backend = WebBackend::new("#app");
    // The resets (the page's `manipulation` among them) are seeded with the
    // style sheet, which is created lazily by the first styled node.
    backend.ensure_style_element();
    let win = web_glue::dom::window().unwrap();
    let touch_action = |node: &web_glue::dom::Node| {
        let el: &web_glue::dom::Element = node.dyn_ref().unwrap();
        win.get_computed_style(el).unwrap().unwrap().get_property_value("touch-action").unwrap()
    };

    let pressable = backend.create_pressable_impl(Rc::new(|| {}), &Default::default());
    let view = backend.create_view_impl(&Default::default());
    let gesture = backend.create_view_impl(&Default::default());
    for n in [&pressable, &view, &gesture] {
        backend.mount.append_child(n).unwrap();
    }
    backend.install_touch_handler_impl(&gesture, Rc::new(|_| runtime_shared::TouchResponse::CONSUMED));

    assert_eq!(touch_action(&pressable), "manipulation");
    assert_eq!(touch_action(&view), "manipulation");
    assert_eq!(touch_action(&gesture), "manipulation", "a touch handler leaves panning to the browser");
    for n in [&pressable, &view, &gesture] {
        n.dyn_ref::<web_glue::dom::Element>().unwrap().remove();
    }
}

/// REGRESSION TEST (#1983, bottom clipped under iOS Safari's toolbar): the
/// document filled `height: 100%`, the large viewport, so the toolbar covered
/// the bottom of every screen. The backend's sheet now sizes html and body to
/// `100dvh` (a browser with dynamic viewport units keeps it over the `100%`
/// fallback), and the document element computes to the visible viewport.
#[wasm_bindgen_test]
fn regression_ios_toolbar_clip_root_fills_dynamic_viewport() {
    install_mount();
    let mut backend = WebBackend::new("#app");
    let rules = backend.sheet().css_rules().expect("css_rules");
    let root = (0..rules.length())
        .filter_map(|i| rules.get(i))
        .filter_map(|r| r.dyn_into::<web_glue::dom::CssStyleRule>().ok())
        .find(|r| r.selector_text() == "html, body")
        .expect("the root viewport rule is in the backend's sheet");
    assert_eq!(root.style().get_property_value("height").unwrap(), "100dvh");

    let win = web_glue::dom::window().unwrap();
    let html = win.document().unwrap().document_element().unwrap();
    let height = win.get_computed_style(&html).unwrap().unwrap().get_property_value("height").unwrap();
    let inner = win.inner_height().unwrap().as_f64().unwrap();
    assert_eq!(height, format!("{inner}px"), "html fills the visible viewport");
}

// ---- portal: a kept screen's portal hides -----------------------------------

/// LumiTask #363: the vocabulary hides the portal of a screen that went
/// behind (`PortalOps::set_portal_hidden`), and web did nothing, so a
/// dialog left open on that screen stayed drawn over the screen in front
/// and took its clicks. Hidden, the portal must be neither drawn nor
/// hit-tested, and stay mounted; shown again, it must come back as it was
/// (a `FullScreen` root keeps its inline `display: grid`).
#[wasm_bindgen_test]
fn regression_a_hidden_portal_is_not_drawn_or_hit_and_comes_back() {
    use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
    use runtime_vocabulary::caps::PortalOps;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let win = web_glue::dom::window().unwrap();
    let doc = win.document().unwrap();

    let node = backend.create_portal(
        PortalTarget::Viewport(ViewportPlacement::FullScreen),
        None,
        false,
        &Default::default(),
    );
    let root: web_glue::dom::Element = node.clone().dyn_into().unwrap();
    let catcher = doc.create_element("div").unwrap();
    catcher.set_attribute("style", "width:100%;height:100%").unwrap();
    root.append_child(&catcher).unwrap();
    let display = || win.get_computed_style(&root).unwrap().unwrap().get_property_value("display").unwrap();
    let (x, y) = (
        win.inner_width().unwrap().as_f64().unwrap() as f32 / 2.0,
        win.inner_height().unwrap().as_f64().unwrap() as f32 / 2.0,
    );
    let hit_portal = || doc.element_from_point(x, y).is_some_and(|el| root.contains(Some(el.as_ref())));

    assert_eq!(display(), "grid");
    assert!(hit_portal(), "a shown full-screen portal takes the click");

    backend.set_portal_hidden(&node, true);
    assert_eq!(display(), "none", "hidden: not drawn");
    assert!(!hit_portal(), "hidden: not hit-tested");
    assert!(doc.body().unwrap().contains(Some(root.as_ref())), "hidden, not torn down");

    backend.set_portal_hidden(&node, false);
    assert_eq!(display(), "grid", "shown again as it was");
    assert!(hit_portal());

    backend.release_portal(&node);
}

// ---------------------------------------------------------------------------
// font_metrics (#3034)
// ---------------------------------------------------------------------------

/// Metrics/text parity: for each spec, 100 × `advance` is within 1 px of
/// a text primitive of 100 `M`s in the same font, and `line_height` is
/// that text's laid-out height. A terminal's grid stays in step with the
/// rows it draws only while these agree.
#[wasm_bindgen_test]
fn font_metrics_match_laid_out_text() {
    use runtime_shared::{FontFamily, FontSpec, FontWeight};
    use runtime_vocabulary::caps::TextOps;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let specs = [
        FontSpec { family: FontFamily::Monospace, size: 12.5, ..FontSpec::default() },
        FontSpec { family: FontFamily::System("Georgia, serif".into()), size: 16.0, ..FontSpec::default() },
        FontSpec {
            family: FontFamily::System("system-ui, sans-serif".into()),
            size: 20.0,
            weight: FontWeight::Bold,
            ..FontSpec::default()
        },
    ];
    for spec in specs {
        let m = TextOps::font_metrics(&backend, &spec).expect("an answer");
        let node = TextOps::create_text(&mut backend, &"M".repeat(100), &Default::default());
        let el: web_glue::dom::HtmlElement = node.dyn_into().unwrap();
        // What the text primitive's CSS writes for this font.
        let style = el.style();
        style.set_property("font-family", &css::font_family_css_value(&spec.family)).unwrap();
        style.set_property("font-size", &format!("{}px", spec.size)).unwrap();
        style.set_property("font-weight", css::font_weight_css(spec.weight)).unwrap();
        style.set_property("position", "absolute").unwrap();
        doc.get_element_by_id("app").unwrap().append_child(&el).unwrap();
        let r = el.get_bounding_client_rect();
        assert!((r.width() as f32 - 100.0 * m.advance).abs() <= 1.0, "{spec:?}: 100 M = {}, {m:?}", r.width());
        assert!((r.height() as f32 - m.line_height).abs() <= 1.0, "{spec:?}: line {}, {m:?}", r.height());
        assert!(m.ascent > 0.0 && m.descent > 0.0, "{m:?}");
        el.remove();
    }
    let mono = TextOps::font_metrics(
        &backend,
        &FontSpec { family: FontFamily::Monospace, size: 14.0, ..FontSpec::default() },
    )
    .unwrap();
    assert!(mono.monospace, "FontFamily::Monospace resolves fixed-pitch: {mono:?}");
}

/// REGRESSION TEST (LumiTask #3782).
///
/// A sidebar had no landmark role and its open row no current state, so a
/// screen reader could neither jump to the navigation nor tell which page
/// was open. A view with the `Navigation` role writes `role="navigation"`
/// (the `<nav>` landmark, as an attribute so hydration adopts the server's
/// `<div>`), and `CURRENT` writes `aria-current="page"`, cleared on update.
#[wasm_bindgen_test]
fn regression_web_navigation_landmark_and_aria_current() {
    use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTraits, Role};
    use std::rc::Rc;
    install_mount();
    let mut backend = WebBackend::new("#app");
    let attr = |node: &web_glue::dom::Node, name: &str| {
        node.dyn_ref::<web_glue::dom::Element>().unwrap().get_attribute(name)
    };

    let nav = backend.create_view_impl(&AccessibilityProps {
        role: Some(Role::Navigation),
        label: Some("Main".into()),
        ..Default::default()
    });
    assert_eq!(attr(&nav, "role").as_deref(), Some("navigation"));
    assert_eq!(attr(&nav, "aria-label").as_deref(), Some("Main"));

    let inferred = Some(Role::Button);
    let row = backend.create_pressable_impl(
        Rc::new(|| {}),
        &AccessibilityProps { traits: AccessibilityTraits::CURRENT, ..Default::default() },
    );
    assert_eq!(attr(&row, "aria-current").as_deref(), Some("page"));
    assert_eq!(attr(&row, "aria-selected"), None);
    backend.update_accessibility_impl(&row, &AccessibilityProps::default(), inferred);
    assert_eq!(attr(&row, "aria-current"), None, "leaving the page clears it");
}
