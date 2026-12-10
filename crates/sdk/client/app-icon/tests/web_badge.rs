//! Browser tests for the web leg, against a fake Badging API and the page's
//! real favicon links.
//!
//! Run with `cargo test -p app-icon --target wasm32-unknown-unknown` (the
//! workspace runner supplies web-glue's JS; `wasm-pack test` cannot).

#![cfg(target_arch = "wasm32")]

use app_icon::{is_supported, set_badge, set_icon, Badge, Capability, Icon};
use wasm_bindgen_test::*;
use web_glue::JsValue;

wasm_bindgen_test_configure!(run_in_browser);

fn eval(body: &str) -> JsValue {
    let f = JsValue::global().get("Function").unwrap().construct(&[&JsValue::from_str(body)]).unwrap();
    f.call(&JsValue::undefined(), &[]).unwrap()
}

fn text(body: &str) -> String {
    eval(body).as_string().unwrap_or_default()
}

/// One test: the badge and the icon both live in page-wide state.
#[wasm_bindgen_test]
fn the_badge_and_the_favicon_follow_the_calls() {
    // The fake records each call: a count, "dot" or "clear".
    eval(
        "globalThis.__badges = []; \
         Object.defineProperty(navigator, 'setAppBadge', { configurable: true, \
           value: async (n) => { __badges.push(n === undefined ? 'dot' : String(n)); } }); \
         Object.defineProperty(navigator, 'clearAppBadge', { configurable: true, \
           value: async () => { __badges.push('clear'); } });",
    );
    assert!(is_supported(Capability::Badge) && is_supported(Capability::BadgeDot));
    assert!(!is_supported(Capability::BadgeImage));

    set_badge(Some(Badge::Count(3)));
    set_badge(Some(Badge::Dot));
    set_badge(Some(Badge::Count(0)));
    assert_eq!(text("return __badges.join(',');"), "3,dot,clear");

    eval(
        "const k = document.createElement('link'); k.rel = 'icon'; k.href = '/built.png'; \
         document.head.appendChild(k);",
    );
    assert!(is_supported(Capability::Icon));
    set_icon(Some(Icon::from_rgba(2, 2, vec![255; 16])));
    assert!(
        text("return document.querySelector('link[rel~=\"icon\"]').href;").starts_with("data:image/png"),
        "the favicon is the new image"
    );
    set_icon(None);
    assert!(
        text("return document.querySelector('link[rel~=\"icon\"]').href;").ends_with("/built.png"),
        "None puts the page's own favicon back"
    );
}
