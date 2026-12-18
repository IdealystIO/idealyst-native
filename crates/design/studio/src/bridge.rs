//! The studio's browser edge: the server's event streams, one fetch, the
//! URL hash, and the hooks the render frames call on their parent.
//!
//! A render frame (`render.html`, design-preview's renderer) reads its
//! request with `parent.design_input()` and the kit vocabulary with
//! `parent.vocabulary_input()` while it builds, then reports with
//! `parent.design_ready(window, metadata, inspect, revise)`. [`install`]
//! defines those three on this page's window; `revise` is how a drawn frame
//! takes a new revision in place, kept here until its frame goes away.
//!
//! Every callback here runs outside the framework's dispatch, so the
//! caller's handlers end with `runtime_shared::host::request_flush()`.
//! Off wasm each function is inert, so the shell builds and tests natively.

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::rc::Rc;

    use web_glue::{Closure, JsFuture, JsValue};

    std::thread_local! {
        static REQUEST: RefCell<String> = const { RefCell::new(String::new()) };
        static VOCABULARY: RefCell<String> = const { RefCell::new(String::new()) };
        /// Each drawn frame's window and its `revise`.
        static FRAMES: RefCell<Vec<(JsValue, JsValue)>> = const { RefCell::new(Vec::new()) };
    }

    fn window() -> JsValue {
        JsValue::global()
    }

    /// Define the frames' hooks on this window. `on_ready` gets each frame's
    /// report (`{"title","notes"}` or `{"error"}`).
    pub fn install(on_ready: impl Fn(String) + 'static) {
        let w = window();
        let input = Closure::new_with_args(|_| REQUEST.with(|r| JsValue::from_str(&r.borrow())));
        let vocabulary = Closure::new_with_args(|_| VOCABULARY.with(|v| JsValue::from_str(&v.borrow())));
        let ready = Closure::new_with_args(move |args: &[JsValue]| {
            let metadata = args.get(1).and_then(JsValue::as_string).unwrap_or_default();
            if let (Some(child), Some(revise)) = (args.first(), args.get(3)) {
                if revise.is_function() {
                    FRAMES.with(|f| f.borrow_mut().push((child.clone(), revise.clone())));
                }
            }
            on_ready(metadata);
            JsValue::undefined()
        });
        // The page's life: the window holds them.
        let _ = w.set("design_input", &input.into_js_value());
        let _ = w.set("vocabulary_input", &vocabulary.into_js_value());
        let _ = w.set("design_ready", &ready.into_js_value());
    }

    pub fn set_request(json: String) {
        REQUEST.with(|r| *r.borrow_mut() = json);
    }

    /// The request the renders read: the latest source and route.
    pub fn request() -> String {
        REQUEST.with(|r| r.borrow().clone())
    }

    pub fn set_vocabulary(text: String) {
        VOCABULARY.with(|v| *v.borrow_mut() = text);
    }

    /// Forget every frame: the shell is about to mount new ones.
    pub fn forget_frames() {
        FRAMES.with(|f| f.borrow_mut().clear());
    }

    /// Hand `source` to each drawn frame; each answer as the frame gave it.
    /// A frame whose iframe was removed reports `closed` and is dropped.
    pub fn revise_all(source: &str) -> Vec<String> {
        FRAMES.with(|frames| {
            let mut frames = frames.borrow_mut();
            frames.retain(|(child, _)| !child.get("closed").map(|c| c.truthy()).unwrap_or(true));
            let arg = JsValue::from_str(source);
            frames
                .iter()
                .map(|(_, revise)| match revise.call(&JsValue::undefined(), &[&arg]) {
                    Ok(answer) => answer.as_string().unwrap_or_default(),
                    Err(e) => serde_json::json!({"error": format!("{e:?}")}).to_string(),
                })
                .collect()
        })
    }

    pub fn frame_count() -> usize {
        FRAMES.with(|f| f.borrow().len())
    }

    /// GET `url` as text.
    pub fn fetch_text(url: &str, done: impl FnOnce(Result<String, String>) + 'static) {
        let url = url.to_owned();
        web_glue::spawn_local(async move {
            let result = async {
                let promise = window().call_method("fetch", &[&JsValue::from_str(&url)]).map_err(|e| format!("{e:?}"))?;
                let response = JsFuture::new(&promise).await.map_err(|e| format!("{e:?}"))?;
                if !response.get("ok").map(|v| v.truthy()).unwrap_or(false) {
                    return Err(format!("{url}: HTTP {}", response.get("status").ok().and_then(|s| s.as_f64()).unwrap_or(0.0)));
                }
                let text = response.call_method("text", &[]).map_err(|e| format!("{e:?}"))?;
                JsFuture::new(&text).await.map_err(|e| format!("{e:?}"))?.as_string().ok_or_else(|| "not text".to_string())
            }
            .await;
            done(result);
        });
    }

    /// An open `EventSource`. Dropping it closes the stream first, then
    /// frees its listeners, so no late event reaches a freed callback.
    pub struct Stream {
        source: JsValue,
        _listeners: Vec<Closure>,
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            let _ = self.source.call_method("close", &[]);
        }
    }

    impl Stream {
        /// Listen to `names` on `url`. `on_event` gets (name, data) for each
        /// event, `("open", "")` on each (re)connection and `("lost", "")`
        /// when the connection drops (the browser retries by itself).
        pub fn open(url: &str, names: &[&'static str], on_event: impl Fn(&str, String) + 'static) -> Option<Stream> {
            let source = window().get("EventSource").ok()?.construct(&[&JsValue::from_str(url)]).ok()?;
            let on_event = Rc::new(on_event);
            let mut listeners = Vec::new();
            for name in names.iter().copied().chain(["open", "error"]) {
                let on_event = on_event.clone();
                let listener = Closure::new(move |event: JsValue| match name {
                    "open" => on_event("open", String::new()),
                    "error" => on_event("lost", String::new()),
                    _ => on_event(name, event.get("data").ok().and_then(|d| d.as_string()).unwrap_or_default()),
                });
                source.call_method("addEventListener", &[&JsValue::from_str(name), listener.as_js()]).ok()?;
                listeners.push(listener);
            }
            Some(Stream { source, _listeners: listeners })
        }
    }

    /// `location.hash`, with its `#`.
    pub fn hash() -> String {
        window().get("location").and_then(|l| l.get("hash")).ok().and_then(|h| h.as_string()).unwrap_or_default()
    }

    /// Point the URL at `path` (`#path`), so a reload or a shared link opens it.
    pub fn set_hash(path: &str) {
        if let Ok(location) = window().get("location") {
            let _ = location.set("hash", &JsValue::from_str(path));
        }
    }

    /// Call `f` with the hash on each change (back, forward, a pasted link).
    pub fn on_hash_change(f: impl Fn(String) + 'static) {
        let listener = Closure::new(move |_| f(hash()));
        let _ = window().call_method("addEventListener", &[&JsValue::from_str("hashchange"), &listener.into_js_value()]);
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::*;

#[cfg(not(target_arch = "wasm32"))]
mod inert {
    pub fn install(_: impl Fn(String) + 'static) {}
    pub fn set_request(_: String) {}
    pub fn request() -> String {
        String::new()
    }
    pub fn set_vocabulary(_: String) {}
    pub fn forget_frames() {}
    pub fn revise_all(_: &str) -> Vec<String> {
        Vec::new()
    }
    pub fn frame_count() -> usize {
        0
    }
    pub fn fetch_text(_: &str, _: impl FnOnce(Result<String, String>) + 'static) {}
    pub struct Stream;
    impl Stream {
        pub fn open(_: &str, _: &[&'static str], _: impl Fn(&str, String) + 'static) -> Option<Stream> {
            None
        }
    }
    pub fn hash() -> String {
        String::new()
    }
    pub fn set_hash(_: &str) {}
    pub fn on_hash_change(_: impl Fn(String) + 'static) {}
}

#[cfg(not(target_arch = "wasm32"))]
pub use inert::*;
