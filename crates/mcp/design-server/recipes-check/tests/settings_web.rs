//! The `settings_categories` recipe in a live browser window: the default
//! category, a picked one, a resize, and the one bar a phone shows.
//!
//! Run with
//! `scripts/wasm-test-headless.sh -p mcp-design-recipes-check --test settings_web`.

#![cfg(target_arch = "wasm32")]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use mcp_design_recipes_check::settings_categories;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

/// The workspace's button.
const OPEN: &str = "Settings";

/// Resolves after `ms`: a surface opens on a frame and leaves after its
/// exit animation.
struct Sleep {
    ms: i32,
    state: Option<Rc<(Cell<bool>, RefCell<Option<Waker>>)>>,
}

impl Future for Sleep {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if let Some(state) = &self.state {
            if state.0.get() {
                return Poll::Ready(());
            }
            *state.1.borrow_mut() = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let state = Rc::new((Cell::new(false), RefCell::new(Some(cx.waker().clone()))));
        self.state = Some(state.clone());
        let done = Closure::once_into_js(move || {
            state.0.set(true);
            if let Some(waker) = state.1.borrow_mut().take() {
                waker.wake();
            }
        });
        web_sys::window()
            .unwrap()
            .set_timeout_with_callback_and_timeout_and_arguments_0(done.unchecked_ref(), self.ms)
            .unwrap();
        Poll::Pending
    }
}

async fn settle() {
    Sleep { ms: 600, state: None }.await;
}

fn document() -> web_sys::Document {
    web_sys::window().unwrap().document().unwrap()
}

/// Every element that draws exactly `text` and has a box on screen.
fn drawn(text: &str) -> Vec<web_sys::HtmlElement> {
    let all = document().query_selector_all("body *").unwrap();
    (0..all.length())
        .filter_map(|i| all.item(i)?.dyn_into::<web_sys::HtmlElement>().ok())
        .filter(|el| {
            let first = el.first_child();
            first.is_some_and(|n| n.node_type() == web_sys::Node::TEXT_NODE)
                && el.text_content().as_deref() == Some(text)
                && el.get_client_rects().length() > 0
        })
        .collect()
}

fn shows(text: &str) -> bool {
    !drawn(text).is_empty()
}

/// Press the first thing that draws `text`.
async fn press(text: &str) {
    drawn(text).first().unwrap_or_else(|| panic!("nothing draws `{text}`")).click();
    settle().await;
}

/// The bars' back arrows on screen, as `StackHeader` draws them.
fn arrows() -> Vec<web_sys::HtmlElement> {
    drawn("‹")
}

fn text() -> String {
    document().body().unwrap().inner_text()
}

/// The address after the host: Settings is in the fragment, over the
/// workspace.
fn address() -> String {
    let at = web_sys::window().unwrap().location();
    at.pathname().unwrap() + &at.hash().unwrap()
}

/// UC-10 to UC-13 on the recipe: Settings opens on General in one modal, a
/// category replaces it, a phone shows the open one as a page with a single
/// bar, and the app's own bar returns with the list and with the workspace.
#[wasm_bindgen_test]
async fn settings_opens_on_its_default_and_keeps_one_bar_on_a_phone() {
    let mount = document().create_element("div").unwrap();
    mount.set_id("app");
    document().body().unwrap().append_child(&mount).unwrap();
    let history = web_sys::window().unwrap().history().unwrap();
    history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/")).unwrap();

    let viewport = Rc::new(Cell::new(None));
    let sized = viewport.clone();
    backend_web::newcore::start_in("#app", |_| {}, move || {
        sized.set(Some(runtime_vocabulary::viewport::viewport_ctx().size_signal()));
        settings_categories::app()
    });
    let resize = |width: f32| {
        viewport.get().expect("built").set(runtime_shared::ViewportSize::new(width, 800.0));
        backend_web::newcore::flush_sync();
    };
    resize(1280.0);
    settle().await;

    press(OPEN).await;
    assert_eq!(address(), "/#settings/general");
    assert!(shows("Notifications") && shows("Product name"), "the list with General: {}", text());
    assert!(!shows("Weekly digest"));

    press("Notifications").await;
    assert_eq!(address(), "/#settings/notifications");
    assert!(shows("Weekly digest") && !shows("Product name"), "{}", text());

    // A phone: the category is a page of its own, under one bar.
    resize(400.0);
    settle().await;
    assert!(shows("Weekly digest") && !shows("General"), "{}", text());
    assert_eq!(arrows().len(), 1, "one bar, one arrow: {}", text());

    arrows()[0].click();
    settle().await;
    assert_eq!(address(), "/#settings");
    assert!(shows("General") && shows("Notifications") && !shows("Product name"), "the bare list: {}", text());
    assert_eq!(arrows().len(), 1, "the app's bar is back: {}", text());

    // Wide again: the default comes back beside the list.
    resize(1280.0);
    settle().await;
    assert_eq!(address(), "/#settings/general");
    assert!(shows("Product name"), "{}", text());

    // Leaving Settings from a pushed category gives the app its bar back.
    resize(400.0);
    settle().await;
    press("Notifications").await;
    assert_eq!(arrows().len(), 1, "{}", text());
    history.go_with_delta(-2).unwrap();
    settle().await;
    assert_eq!(address(), "/");
    assert!(shows(OPEN) && shows("Workspace"), "the app's bar over the workspace: {}", text());
    backend_web::newcore::stop();
}
