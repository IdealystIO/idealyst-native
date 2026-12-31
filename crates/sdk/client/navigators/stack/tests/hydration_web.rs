//! SSR-hydration for the outlet-model stack: the client mounts over
//! server-rendered HTML and the initial screen is BUILT exactly once
//! (the navigator's initial seating must reuse the adopted screen
//! instead of mounting a second copy).
//!
//! This is the ONLY test in the repo that hydrates a NAVIGATOR over SSR
//! HTML. The frozen SSR/SSG corpora prove the server *output* is
//! byte-identical — which is the precondition for adoption — but they do
//! not exercise the client adopt path at all.
//!
//! Browser-run (`wasm_bindgen_test_configure!(run_in_browser)`) — run
//! with `wasm-pack test --headless --chrome`.

#![cfg(target_arch = "wasm32")]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use runtime_vocabulary::builders::{text, view};
use runtime_vocabulary::glue::{Element, IntoElement};
use runtime_shared::Breakpoint;
use stack_navigator::{
    DefaultDetail, Presentation, Presenter, Route, Screen, StackBuilder, StackNavigator, StackScreenExt,
};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

const HOME: Route<()> = Route::<()>::new("home", "/");

const MARKER: &str = "HYDRATE-SCREEN-MARKER";

/// The server renders in this page too. The first scheduler installed
/// stays, and the server's never draws a frame.
fn web_scheduler() {
    backend_web::install_scheduler();
}

fn app_tree(builds: Rc<Cell<u32>>) -> Element {
    StackNavigator::new(&HOME)
        .screen(HOME, move |_| {
            builds.set(builds.get() + 1);
            Screen::new(view().child(text().content(MARKER)).build()).title("Home")
        })
        .layout(|nav| {
            view()
                .child(text().content("HEADER CHROME"))
                .child(nav.outlet)
                .build()
        })
        .into_element()
}

#[wasm_bindgen_test]
fn initial_screen_not_duplicated_under_hydration() {
    web_scheduler();
    // 1. Server render (the same tree; the navigator handler is a
    //    vocabulary built-in, so the register seam is empty).
    let ssr_builds = Rc::new(Cell::new(0u32));
    let ssr_html = {
        let b = ssr_builds.clone();
        backend_ssr::newcore::render_path_with("/", |_| {}, move || app_tree(b.clone())).html
    };
    assert!(ssr_html.contains(MARKER), "SSR rendered the screen: {ssr_html}");
    assert!(
        ssr_html.contains("HEADER CHROME"),
        "SSR rendered the chrome: {ssr_html}"
    );

    // 2. Inject as the pre-rendered document; force the URL to "/" so
    //    the client's cold-start resolution matches the server's.
    let win = web_sys::window().unwrap();
    win.history()
        .unwrap()
        .replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/"))
        .ok();
    let doc = win.document().unwrap();
    if let Some(existing) = doc.get_element_by_id("app") {
        existing.remove();
    }
    let app = doc.create_element("div").unwrap();
    app.set_id("app");
    app.set_inner_html(&ssr_html);
    doc.body().unwrap().append_child(&app).unwrap();

    // 3. Hydrate + mount the SAME tree; count client-side screen builds.
    //    `hydrate_in` is the adopt-mode boot entry (it falls back to a
    //    fresh boot when the mount has no server DOM, which is exactly
    //    what step 2 guarantees against).
    let client_builds = Rc::new(Cell::new(0u32));
    {
        let builds = client_builds.clone();
        backend_web::newcore::hydrate_in("#app", |_| {}, move || app_tree(builds.clone()));
    }

    assert_eq!(
        client_builds.get(),
        1,
        "initial screen must BUILD exactly once under hydration — the \
         adopted server screen is authoritative and the navigator's \
         initial seating must reuse it, not mount a second copy"
    );

    // The visible tree has exactly one marker + the chrome.
    let body_text = doc.body().unwrap().text_content().unwrap_or_default();
    let marker_count = body_text.matches(MARKER).count();
    assert_eq!(marker_count, 1, "one screen copy in the DOM, got: {body_text}");
}

/// Resolves after `ms`, long enough for the browser to draw a frame.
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

/// `root` and every node under it.
fn subtree(root: web_sys::Node) -> Vec<web_sys::Node> {
    let mut out = vec![root];
    let mut i = 0;
    while i < out.len() {
        let mut child = out[i].first_child();
        while let Some(node) = child {
            child = node.next_sibling();
            out.push(node);
        }
        i += 1;
    }
    out
}

/// The element drawing `text`.
fn showing(root: web_sys::Node, text: &str) -> Option<web_sys::Node> {
    subtree(root)
        .into_iter()
        .find(|n| n.node_type() == web_sys::Node::TEXT_NODE && n.node_value().as_deref() == Some(text))
        .and_then(|n| n.parent_node())
}

/// T-14 (BR-24): the server draws a presented route's screen as a page;
/// hydration adopts it, and from the first frame it is in the surface —
/// the same node, built once.
#[wasm_bindgen_test]
async fn a_presented_screen_is_adopted_then_moves_into_its_surface() {
    const LIST: Route<()> = Route::<()>::new("list", "/");
    const ITEM: Route<()> = Route::<()>::new("item", "/items/1");
    fn app(builds: Rc<Cell<u32>>) -> Element {
        let presenter = Presenter::new(|p| view().child(text().content("SURFACE")).child(p.outlet()).build());
        StackNavigator::new(&LIST)
            .screen(LIST, |_| Screen::new(view().child(text().content("LIST PAGE")).build()))
            .screen(ITEM, move |_| {
                builds.set(builds.get() + 1);
                Screen::new(view().child(text().content("ITEM PAGE")).build())
            })
            // The headless window is narrow.
            .present(ITEM, Presentation::adaptive(presenter).wide_from(Breakpoint::Xs))
            .layout(|nav| view().child(nav.outlet).child(nav.presented).build())
            .into_element()
    }

    web_scheduler();
    let html = {
        let builds = Rc::new(Cell::new(0));
        backend_ssr::newcore::render_path_with("/items/1", |_| {}, move || app(builds.clone())).html
    };
    let win = web_sys::window().unwrap();
    win.history()
        .unwrap()
        .replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/items/1"))
        .unwrap();
    let doc = win.document().unwrap();
    if let Some(existing) = doc.get_element_by_id("app") {
        existing.remove();
    }
    let mount = doc.create_element("div").unwrap();
    mount.set_id("app");
    mount.set_inner_html(&html);
    doc.body().unwrap().append_child(&mount).unwrap();
    let screen = showing(mount.clone().into(), "ITEM PAGE").expect("the server drew the screen");

    let builds = Rc::new(Cell::new(0));
    {
        let builds = builds.clone();
        backend_web::newcore::hydrate_in("#app", |_| {}, move || app(builds.clone()));
    }
    Sleep { ms: 100, state: None }.await;

    let body: web_sys::Node = doc.body().unwrap().into();
    assert!(showing(body.clone(), "SURFACE").is_some(), "the surface opened: {} builds {}", mount.inner_html(), builds.get());
    let now = showing(body.clone(), "ITEM PAGE").expect("the screen is still shown");
    assert!(now.is_same_node(Some(&screen)), "the adopted node moved, not a rebuild");
    let pages = subtree(body).iter().filter(|n| n.node_value().as_deref() == Some("ITEM PAGE")).count();
    assert_eq!(pages, 1);
    assert_eq!(builds.get(), 1);
}

/// T-26 (BR-31): hydration adopts the server's bare list, and the default
/// detail comes in the first frame, beside the same list node.
#[wasm_bindgen_test]
async fn a_default_detail_comes_in_beside_the_adopted_list() {
    const LIST: Route<()> = Route::<()>::new("list", "/");
    const ITEM: Route<()> = Route::<()>::new("item", "/items/1");
    /// Counts the builds of the list and the detail.
    type Builds = Rc<(Cell<u32>, Cell<u32>)>;
    fn app(builds: Builds) -> Element {
        let presenter =
            Presenter::new(|p| view().child(text().content("DEFAULT SURFACE")).child(p.outlet()).build()).modal(false);
        let of_item = builds.clone();
        StackNavigator::new(&LIST)
            .screen(LIST, move |_| {
                builds.0.set(builds.0.get() + 1);
                Screen::new(view().child(text().content("DEFAULT LIST")).build())
            })
            .screen(ITEM, move |_| {
                of_item.1.set(of_item.1.get() + 1);
                Screen::new(view().child(text().content("DEFAULT ITEM")).build())
            })
            // The headless window is narrow.
            .present(ITEM, Presentation::adaptive(presenter).wide_from(Breakpoint::Xs))
            .default_detail(DefaultDetail::new(ITEM, ()))
            .layout(|nav| view().child(nav.outlet).child(nav.presented).build())
            .into_element()
    }

    web_scheduler();
    let html = backend_ssr::newcore::render_path_with("/", |_| {}, || app(Builds::default())).html;
    assert!(!html.contains("DEFAULT ITEM"), "{html}");
    let win = web_sys::window().unwrap();
    win.history().unwrap().replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/")).unwrap();
    let doc = win.document().unwrap();
    if let Some(existing) = doc.get_element_by_id("app") {
        existing.remove();
    }
    let mount = doc.create_element("div").unwrap();
    mount.set_id("app");
    mount.set_inner_html(&html);
    doc.body().unwrap().append_child(&mount).unwrap();
    let list = showing(mount.clone().into(), "DEFAULT LIST").expect("the server drew the list");

    let builds = Builds::default();
    {
        let builds = builds.clone();
        backend_web::newcore::hydrate_in("#app", |_| {}, move || app(builds.clone()));
    }
    let body: web_sys::Node = doc.body().unwrap().into();
    assert!(showing(body.clone(), "DEFAULT ITEM").is_none(), "the first render is the server's");
    Sleep { ms: 100, state: None }.await;

    assert!(showing(body.clone(), "DEFAULT SURFACE").is_some(), "{}", mount.inner_html());
    assert!(showing(body.clone(), "DEFAULT ITEM").is_some(), "{}", mount.inner_html());
    let now = showing(body, "DEFAULT LIST").expect("the list is still shown");
    assert!(now.is_same_node(Some(&list)), "the adopted list stays");
    assert_eq!((builds.0.get(), builds.1.get()), (1, 1));
}

/// T-42 (BR-41): a server never receives the fragment, so it renders the
/// page alone. The browser at `/files#settings` adopts that page, and the
/// adaptive screen comes in the first frame, over the same page node.
#[wasm_bindgen_test]
async fn an_adaptive_screen_in_the_fragment_opens_over_the_adopted_page() {
    const LIST: Route<()> = Route::<()>::new("list", "/");
    const FILES: Route<()> = Route::<()>::new("files", "/files");
    const SETTINGS: Route<()> = Route::<()>::new("settings", "/settings");
    fn app(builds: Rc<Cell<u32>>) -> Element {
        let presenter = Presenter::new(|p| view().child(text().content("SETTINGS SURFACE")).child(p.outlet()).build());
        StackNavigator::new(&LIST)
            .screen(LIST, |_| Screen::new(view().child(text().content("ROOT PAGE")).build()))
            .screen(FILES, move |_| {
                builds.set(builds.get() + 1);
                Screen::new(view().child(text().content("FILES PAGE")).build())
            })
            .screen(SETTINGS, |_| Screen::new(view().child(text().content("SETTINGS SCREEN")).build()))
            // The headless window is narrow.
            .present(SETTINGS, Presentation::adaptive(presenter).wide_from(Breakpoint::Xs))
            .layout(|nav| view().child(nav.outlet).child(nav.presented).build())
            .into_element()
    }

    web_scheduler();
    let html = {
        let builds = Rc::new(Cell::new(0));
        backend_ssr::newcore::render_path_with("/files", |_| {}, move || app(builds.clone())).html
    };
    assert!(html.contains("FILES PAGE") && !html.contains("SETTINGS SCREEN"), "{html}");
    let win = web_sys::window().unwrap();
    win.history()
        .unwrap()
        .replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/files#settings"))
        .unwrap();
    // What a fresh document's boot seeds; the provider installs once per
    // test page.
    runtime_shared::primitives::navigator::set_initial_path(Some("/files".to_string()));
    let doc = win.document().unwrap();
    if let Some(existing) = doc.get_element_by_id("app") {
        existing.remove();
    }
    let mount = doc.create_element("div").unwrap();
    mount.set_id("app");
    mount.set_inner_html(&html);
    doc.body().unwrap().append_child(&mount).unwrap();
    let page = showing(mount.clone().into(), "FILES PAGE").expect("the server drew the page");

    let builds = Rc::new(Cell::new(0));
    {
        let builds = builds.clone();
        backend_web::newcore::hydrate_in("#app", |_| {}, move || app(builds.clone()));
    }
    let body: web_sys::Node = doc.body().unwrap().into();
    assert!(showing(body.clone(), "SETTINGS SCREEN").is_none(), "the first render is the page alone");
    Sleep { ms: 100, state: None }.await;

    assert!(showing(body.clone(), "SETTINGS SURFACE").is_some(), "{}", mount.inner_html());
    assert!(showing(body.clone(), "SETTINGS SCREEN").is_some(), "{}", mount.inner_html());
    let now = showing(body, "FILES PAGE").expect("the page is still beneath");
    assert!(now.is_same_node(Some(&page)), "the adopted page stayed");
    assert_eq!(builds.get(), 1);
    win.history().unwrap().replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/")).unwrap();
}
