//! The web view over the GPU canvas host (`host-web`): an `<iframe>` laid
//! over the `<canvas>` through `render_api::native_view`.
//!
//! The canvas host draws every pixel into a canvas and cannot draw a page,
//! so [`install`] registers a factory for [`WebViewProps`]. A host that
//! set a `NativeParent::WebCanvas` parent builds the view through it as
//! the payload mounts, and the engine places it after every frame. The
//! iframe is the DOM leaf's (same listeners, same ops, so `post_message`,
//! `reload` and `execute_js` behave as on the DOM backend); it sits in a
//! clip `<div>` appended to `<body>`, `position: fixed` over the canvas's
//! client rect (`canvas_css.rs` has the layout).
//!
//! A page can scroll or resize the canvas without the engine drawing a
//! frame, so the leaf also re-applies its last placement on the window's
//! `scroll` (capture phase, so any scroller counts) and `resize`.
//!
//! An iframe cannot send request headers, so the app's per-origin headers
//! (`origin_headers`) do not reach its page, as on the DOM backend.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use render_api::native_view::{register_native_view, NativeParent, NativePlacement, NativeRect, NativeView, NativeViewCx};
use web_glue::dom::{Element, Listener, ListenerOptions, Node};

use crate::{canvas_css, native_leaf, placement, WebViewProps};

/// Register the native-view factory for `WebView` payloads. Safe to call
/// more than once: a later registration replaces the earlier one.
pub(crate) fn install() {
    register_native_view(TypeId::of::<WebViewProps>(), Rc::new(build));
}

/// Run an author callback, then commit what it wrote: DOM listeners fire
/// outside the engine's dispatch.
fn flush_after(cb: Rc<dyn Fn()>) -> Rc<dyn Fn()> {
    Rc::new(move || {
        cb();
        native_leaf::flush();
    })
}

fn build(payload: &Rc<dyn Any>, cx: &NativeViewCx) -> Rc<dyn NativeView> {
    let props = payload.clone().downcast::<WebViewProps>().expect("the factory is registered for WebViewProps");
    native_leaf::set_flush(cx.flush.clone());
    let NativeParent::WebCanvas { id, logical_size } = cx.parent else {
        panic!("webview: a browser host set a {:?} parent", cx.parent);
    };
    let document = web_glue::dom::window().and_then(|w| w.document()).expect("a document");
    let canvas = document
        .query_selector(&format!("[data-native-parent=\"{id}\"]"))
        .ok()
        .flatten()
        .unwrap_or_else(|| panic!("webview: no canvas carries data-native-parent=\"{id}\""));
    let clip = document.create_element("div").expect("create_element(div)");
    let _ = clip.set_attribute("style", canvas_css::HIDDEN);
    let iframe = document.create_element("iframe").expect("create_element(iframe)");
    let _ = iframe.set_attribute("style", "position: absolute; border: 0");
    let _ = iframe.set_attribute("data-external-kind", "webview::WebViewProps");
    let _ = clip.append_child(&iframe.clone().into());
    if let Some(body) = document.body() {
        let body: Node = body.into();
        let _ = body.append_child(&clip.clone().into());
    }

    // The url effect is created while the payload mounts (world entered),
    // so it dies with the node.
    let frame = iframe.clone();
    let source = props.clone();
    runtime_world::effect(move || {
        let _ = frame.set_attribute("src", &(source.url)());
    });
    let listeners = crate::web_util::wire_listeners(
        &iframe,
        props.on_message.clone().map(|cb| -> Rc<dyn Fn(String)> {
            Rc::new(move |m| {
                cb(m);
                native_leaf::flush();
            })
        }),
        props.on_load.clone().map(flush_after),
        props.on_error.clone().map(flush_after),
    );

    let leaf = Rc::new(Leaf {
        canvas,
        clip,
        logical_size,
        last: RefCell::new(None),
        applied: RefCell::new(None),
        listeners: RefCell::new(Some(listeners)),
        window_listeners: RefCell::new(Vec::new()),
    });
    if let Some(window) = web_glue::dom::window() {
        let reapply = |leaf: Weak<Leaf>| {
            move |_| {
                if let Some(leaf) = leaf.upgrade() {
                    leaf.apply();
                }
            }
        };
        let capture = ListenerOptions { capture: true, passive: Some(true), once: false };
        *leaf.window_listeners.borrow_mut() = vec![
            Listener::new(window.clone().into(), "scroll", capture, reapply(Rc::downgrade(&leaf))),
            Listener::new(window.into(), "resize", ListenerOptions::default(), reapply(Rc::downgrade(&leaf))),
        ];
    }
    // The handle's node is the iframe itself, so the DOM leaf's ops reach it.
    let node: Node = iframe.into();
    native_leaf::built(&props, Rc::new(node));
    leaf
}

/// One mounted iframe, its clip `<div>`, and the canvas it lies over.
struct Leaf {
    canvas: Element,
    clip: Element,
    logical_size: (u32, u32),
    /// The engine's last placement, re-applied when the page scrolls.
    last: RefCell<Option<(Option<NativePlacement>, Vec<NativeRect>)>>,
    /// The clip's and the iframe's styles as last set (`None`: hidden).
    applied: RefCell<Option<Option<canvas_css::Styles>>>,
    listeners: RefCell<Option<crate::web_util::WebViewListeners>>,
    window_listeners: RefCell<Vec<Listener>>,
}

impl Leaf {
    /// Lay the clip and the iframe out from the last placement, over the
    /// canvas where it is now.
    fn apply(&self) {
        let last = self.last.borrow();
        let Some((at, covered)) = last.as_ref() else { return };
        let rect = self.canvas.get_bounding_client_rect();
        let scale = (
            (rect.width() / self.logical_size.0.max(1) as f64) as f32,
            (rect.height() / self.logical_size.1.max(1) as f64) as f32,
        );
        let styles = placement::layout(*at, covered, scale).map(|l| canvas_css::styles(&l, (rect.left(), rect.top())));
        if self.applied.borrow().as_ref() == Some(&styles) {
            return;
        }
        match &styles {
            None => {
                let _ = self.clip.set_attribute("style", canvas_css::HIDDEN);
            }
            Some(styles) => {
                let _ = self.clip.set_attribute("style", &styles.clip);
                if let Some(iframe) = self.clip.first_element_child() {
                    let _ = iframe.set_attribute("style", &styles.page);
                }
            }
        }
        *self.applied.borrow_mut() = Some(styles);
    }
}

impl NativeView for Leaf {
    fn place(&self, at: Option<NativePlacement>) {
        self.place_covered(at, &[]);
    }

    fn place_covered(&self, at: Option<NativePlacement>, covered: &[NativeRect]) {
        // Applied every frame: the canvas may have moved since the last
        // one; `apply` touches the DOM only when the styles change.
        *self.last.borrow_mut() = Some((at, covered.to_vec()));
        self.apply();
    }

    fn release(&self) {
        self.window_listeners.borrow_mut().clear();
        self.listeners.borrow_mut().take();
        self.clip.remove();
    }
}

/// The leaf on a real page: run with
/// `cargo test -p webview --lib --target wasm32-unknown-unknown`.
#[cfg(test)]
mod tests {
    use super::*;
    use render_api::native_view::NativeRect;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    fn document() -> web_glue::dom::Document {
        web_glue::dom::window().unwrap().document().unwrap()
    }

    /// A canvas 200×100 CSS px at (30, 40), laid out at 400×200 logical px.
    fn canvas(id: u32) -> Element {
        let canvas = document().create_element("canvas").unwrap();
        let _ = canvas.set_attribute("style", "position: fixed; left: 30px; top: 40px; width: 200px; height: 100px");
        let _ = canvas.set_attribute("data-native-parent", &id.to_string());
        let body: Node = document().body().unwrap().into();
        let _ = body.append_child(&canvas.clone().into());
        canvas
    }

    fn clip_style(id: &str) -> String {
        let iframe = document().query_selector(&format!("iframe[data-external-kind][src=\"{id}\"]")).unwrap().unwrap();
        let clip = iframe.parent_element().unwrap();
        clip.get_attribute("style").unwrap_or_default()
    }

    #[wasm_bindgen_test]
    fn the_iframe_follows_the_canvas_and_goes_with_its_node() {
        let canvas = canvas(77);
        let props = Rc::new(WebViewProps { url: crate::url("about:blank#t1"), ..Default::default() });
        let payload: Rc<dyn Any> = props.clone();
        let cx = NativeViewCx {
            parent: NativeParent::WebCanvas { id: 77, logical_size: (400, 200) },
            flush: Rc::new(|| {}),
        };
        let world = runtime_world::World::new();
        let leaf = world.enter(|| build(&payload, &cx));
        let handle = native_leaf::take_built(&props).expect("the mount gets the iframe as its node");
        assert!(handle.downcast_ref::<Node>().is_some(), "the DOM leaf's ops reach the handle's node");

        // Half the logical size on screen: (20, 10) logical is (10, 5) CSS
        // px from the canvas's top left.
        let at = NativeRect::new(20.0, 10.0, 100.0, 50.0);
        leaf.place_covered(Some(NativePlacement { frame: at, visible: at }), &[]);
        let style = clip_style("about:blank#t1");
        assert!(style.contains("left: 40px; top: 45px; width: 50px; height: 25px"), "{style}");
        assert!(!style.contains("clip-path"), "{style}");

        // A panel painted over its right half is cut out.
        leaf.place_covered(Some(NativePlacement { frame: at, visible: at }), &[NativeRect::new(70.0, 10.0, 50.0, 50.0)]);
        let style = clip_style("about:blank#t1");
        assert!(style.contains("clip-path: path("), "{style}");

        // The page moves the canvas without a frame: a scroll re-places it.
        let _ = canvas.set_attribute("style", "position: fixed; left: 130px; top: 40px; width: 200px; height: 100px");
        let scroll: web_glue::dom::Event =
            web_glue::dom::new_event("Event", "scroll", &web_glue::js::Object::new()).unwrap();
        let window: web_glue::dom::EventTarget = web_glue::dom::window().unwrap().into();
        window.dispatch_event(&scroll).unwrap();
        let style = clip_style("about:blank#t1");
        assert!(style.contains("left: 140px"), "{style}");

        // Off screen: hidden.
        leaf.place_covered(None, &[]);
        assert!(clip_style("about:blank#t1").contains("display: none"));

        leaf.release();
        assert!(document().query_selector("iframe[src=\"about:blank#t1\"]").unwrap().is_none(), "released");
        canvas.remove();
    }
}
