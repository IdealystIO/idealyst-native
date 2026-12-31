//! The studio's browser edge: the server's event streams, fetches, the
//! image upload, the URL hash, and the hooks the render frames call on
//! their parent.
//!
//! A render frame (`render.html`, design-preview's renderer) reads its
//! request with `parent.design_input()` and the kit vocabulary with
//! `parent.vocabulary_input()` while it builds, then reports with
//! `parent.design_ready(window, metadata, inspect, revise, control)`.
//! `metadata` is `{"title", "notes", "protocol", "natives"}`, or `{"error"}`
//! with `native`, the path of the native node that stopped it, if one did.
//! A format-3 frame also calls `parent.design_event(window, event)` for
//! each `emit` at its root (`{"event", "args"}`) and, once drawn,
//! `parent.design_drawn(window, {"visible"})`. [`install`] defines those
//! five on this page's window; `revise` is how a drawn frame takes a new
//! revision in place and `control` how it takes a mode, theme or props
//! (format 3 only), both kept here until the frame goes away.
//!
//! Every callback here runs outside the framework's dispatch, so the
//! caller's handlers end with `runtime_shared::host::request_flush()`.
//! Off wasm each function is inert, so the shell builds and tests natively,
//! except that the request is kept in memory: `request()` reads back what
//! `set_request` last wrote, as on the web, so tests can check it. What
//! [`set_boxed`] holds is part of every request read, whoever wrote it.

use std::cell::RefCell;
use std::collections::BTreeMap;

std::thread_local! {
    /// The native nodes to draw as the box, by path, with why.
    static BOXED: RefCell<BTreeMap<String, String>> = const { RefCell::new(BTreeMap::new()) };
}

/// Have the frames that load from now on draw these native nodes as the box.
pub fn set_boxed(boxed: BTreeMap<String, String>) {
    BOXED.with(|b| *b.borrow_mut() = boxed);
}

pub fn boxed() -> BTreeMap<String, String> {
    BOXED.with(|b| b.borrow().clone())
}

/// `request` as a frame reads it, with what to box.
fn boxing(request: String) -> String {
    let boxed = boxed();
    let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&request) else { return request };
    if boxed.is_empty() || !json.is_object() {
        return request;
    }
    json["boxed"] = serde_json::json!(boxed);
    json.to_string()
}

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::rc::Rc;

    use web_glue::{Closure, JsFuture, JsValue};

    std::thread_local! {
        static REQUEST: RefCell<String> = const { RefCell::new(String::new()) };
        static VOCABULARY: RefCell<String> = const { RefCell::new(String::new()) };
        /// Each drawn frame's window, its `revise`, and its `control` (a
        /// format-3 frame's; `undefined` otherwise).
        static FRAMES: RefCell<Vec<(JsValue, JsValue, JsValue)>> = const { RefCell::new(Vec::new()) };
        /// Whether each frame that said so has anything to see.
        static DRAWN: RefCell<Vec<(JsValue, bool)>> = const { RefCell::new(Vec::new()) };
        /// The listeners on the frames' windows, kept as long as they are.
        static LISTENERS: RefCell<Vec<Closure>> = const { RefCell::new(Vec::new()) };
        /// When a frame was last used.
        static FRAME_INPUT: std::cell::Cell<f64> = const { std::cell::Cell::new(f64::NEG_INFINITY) };
    }

    /// Note each use of `child`'s window, so Follow edits holds still.
    fn watch_input(child: &JsValue) {
        let listener = Closure::new(|_| FRAME_INPUT.with(|t| t.set(now_ms())));
        for name in ["pointerdown", "keydown", "wheel", "input", "touchstart"] {
            let _ = child.call_method("addEventListener", &[&JsValue::from_str(name), listener.as_js(), &JsValue::from_bool(true)]);
        }
        LISTENERS.with(|l| l.borrow_mut().push(listener));
    }

    fn open_child(child: &JsValue) -> bool {
        !child.get("closed").map(|c| c.truthy()).unwrap_or(true)
    }

    /// Milliseconds since the epoch.
    pub fn now_ms() -> f64 {
        window().get("Date").and_then(|d| d.call_method("now", &[])).ok().and_then(|n| n.as_f64()).unwrap_or(0.0)
    }

    /// When a render was last used ([`now_ms`]'s clock).
    pub fn last_frame_input() -> f64 {
        FRAME_INPUT.with(std::cell::Cell::get)
    }

    /// Whether the focused element is inside the element labelled `label`
    /// (the settings pane).
    pub fn focus_within(label: &str) -> bool {
        let Ok(mut node) = window().get("document").and_then(|d| d.get("activeElement")) else { return false };
        while !node.is_null() && !node.is_undefined() {
            let named = node.call_method("getAttribute", &[&JsValue::from_str("aria-label")]).ok().and_then(|a| a.as_string());
            if named.as_deref() == Some(label) {
                return true;
            }
            let Ok(parent) = node.get("parentElement") else { break };
            node = parent;
        }
        false
    }

    /// The stored value of `key`; `None` also when storage is refused.
    pub fn storage_get(key: &str) -> Option<String> {
        let storage = window().get("localStorage").ok()?;
        storage.call_method("getItem", &[&JsValue::from_str(key)]).ok()?.as_string()
    }

    /// Store `value`; a refusal (a private window, a full store) is nothing
    /// to do about, and the defaults apply next time.
    pub fn storage_set(key: &str, value: &str) {
        if let Ok(storage) = window().get("localStorage") {
            let _ = storage.call_method("setItem", &[&JsValue::from_str(key), &JsValue::from_str(value)]);
        }
    }

    fn window() -> JsValue {
        JsValue::global()
    }

    /// Define the frames' hooks on this window. `on_ready` gets each frame's
    /// report (the metadata above), `on_event` each root
    /// `emit` a format-3 frame reports, and `on_blank` whether every frame
    /// that has drawn draws nothing to see.
    pub fn install(on_ready: impl Fn(String) + 'static, on_event: impl Fn(String) + 'static, on_blank: impl Fn(bool) + 'static) {
        let w = window();
        let input = Closure::new_with_args(|_| JsValue::from_str(&request()));
        let vocabulary = Closure::new_with_args(|_| VOCABULARY.with(|v| JsValue::from_str(&v.borrow())));
        let ready = Closure::new_with_args(move |args: &[JsValue]| {
            let metadata = args.get(1).and_then(JsValue::as_string).unwrap_or_default();
            // A frame that was taken down speaks for nothing on screen.
            if !args.first().is_some_and(open_child) {
                return JsValue::undefined();
            }
            if let (Some(child), Some(revise)) = (args.first(), args.get(3)) {
                if revise.is_function() {
                    let control = args.get(4).cloned().unwrap_or_else(JsValue::undefined);
                    FRAMES.with(|f| f.borrow_mut().push((child.clone(), revise.clone(), control)));
                    watch_input(child);
                }
            }
            on_ready(metadata);
            JsValue::undefined()
        });
        let event = Closure::new_with_args(move |args: &[JsValue]| {
            if let Some(data) = args.get(1).and_then(JsValue::as_string) {
                on_event(data);
            }
            JsValue::undefined()
        });
        let drawn = Closure::new_with_args(move |args: &[JsValue]| {
            let visible = args.get(1).and_then(JsValue::as_string).and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok());
            if let (Some(child), Some(visible)) = (args.first(), visible.and_then(|v| v["visible"].as_bool())) {
                let blank = DRAWN.with(|d| {
                    let mut drawn = d.borrow_mut();
                    drawn.retain(|(other, _)| open_child(other) && other != child);
                    drawn.push((child.clone(), visible));
                    drawn.iter().all(|(_, v)| !v)
                });
                on_blank(blank);
            }
            JsValue::undefined()
        });
        // The page's life: the window holds them.
        let _ = w.set("design_drawn", &drawn.into_js_value());
        let _ = w.set("design_event", &event.into_js_value());
        let _ = w.set("design_input", &input.into_js_value());
        let _ = w.set("vocabulary_input", &vocabulary.into_js_value());
        let _ = w.set("design_ready", &ready.into_js_value());
    }

    pub fn set_request(json: String) {
        REQUEST.with(|r| *r.borrow_mut() = json);
    }

    /// The request the renders read: the latest source and route.
    pub fn request() -> String {
        super::boxing(REQUEST.with(|r| r.borrow().clone()))
    }

    pub fn set_vocabulary(text: String) {
        VOCABULARY.with(|v| *v.borrow_mut() = text);
    }

    /// Forget every frame: the shell is about to mount new ones.
    pub fn forget_frames() {
        drop_frames();
        DRAWN.with(|d| d.borrow_mut().clear());
        LISTENERS.with(|l| l.borrow_mut().clear());
    }

    /// Hand nothing more to the frames on screen, which stay there.
    pub fn drop_frames() {
        FRAMES.with(|f| f.borrow_mut().clear());
    }

    /// Hand `source` to each drawn frame; each answer as the frame gave it.
    /// A frame whose iframe was removed reports `closed` and is dropped.
    pub fn revise_all(source: &str) -> Vec<String> {
        FRAMES.with(|frames| {
            let mut frames = frames.borrow_mut();
            frames.retain(|(child, _, _)| !child.get("closed").map(|c| c.truthy()).unwrap_or(true));
            let arg = JsValue::from_str(source);
            frames
                .iter()
                .map(|(_, revise, _)| match revise.call(&JsValue::undefined(), &[&arg]) {
                    Ok(answer) => answer.as_string().unwrap_or_default(),
                    Err(e) => serde_json::json!({"error": format!("{e:?}")}).to_string(),
                })
                .collect()
        })
    }

    pub fn frame_count() -> usize {
        FRAMES.with(|f| f.borrow().len())
    }

    /// Hand `message` (`{"mode"}`, `{"theme"}`, `{"props"}`) to each drawn
    /// format-3 frame; each answer as the frame gave it (`{}` or
    /// `{"error"}`). A frame with no `control` is skipped.
    pub fn control_all(message: &str) -> Vec<String> {
        FRAMES.with(|frames| {
            let mut frames = frames.borrow_mut();
            frames.retain(|(child, _, _)| !child.get("closed").map(|c| c.truthy()).unwrap_or(true));
            let arg = JsValue::from_str(message);
            frames
                .iter()
                .filter(|(_, _, control)| control.is_function())
                .map(|(_, _, control)| match control.call(&JsValue::undefined(), &[&arg]) {
                    Ok(answer) => answer.as_string().unwrap_or_default(),
                    Err(e) => serde_json::json!({"error": format!("{e:?}")}).to_string(),
                })
                .collect()
        })
    }

    /// GET `url` as text.
    pub fn fetch_text(url: &str, done: impl FnOnce(Result<String, String>) + 'static) {
        let url = url.to_owned();
        web_glue::spawn_local(async move { done(get_text(&url).await) });
    }

    /// GET `url` as text, awaited.
    pub async fn get_text(url: &str) -> Result<String, String> {
        // Never a cached copy: the studio page's token changes per server run.
        let init = JsValue::global().get("Object").and_then(|o| o.construct(&[])).map_err(|e| format!("{e:?}"))?;
        let _ = init.set("cache", &JsValue::from_str("no-store"));
        let promise = window().call_method("fetch", &[&JsValue::from_str(url), &init]).map_err(|e| format!("{e:?}"))?;
        let response = JsFuture::new(&promise).await.map_err(|e| format!("{e:?}"))?;
        if !response.get("ok").map(|v| v.truthy()).unwrap_or(false) {
            return Err(format!("{url}: HTTP {}", response.get("status").ok().and_then(|s| s.as_f64()).unwrap_or(0.0)));
        }
        let text = response.call_method("text", &[]).map_err(|e| format!("{e:?}"))?;
        JsFuture::new(&text).await.map_err(|e| format!("{e:?}"))?.as_string().ok_or_else(|| "not text".to_string())
    }

    /// The upload token the server wrote into this page
    /// (`<meta name="design-token">`), `""` when there is none.
    pub fn token() -> String {
        window()
            .get("document")
            .and_then(|d| d.call_method("querySelector", &[&JsValue::from_str("meta[name=\"design-token\"]")]))
            .ok()
            .filter(|m| !m.is_null() && !m.is_undefined())
            .and_then(|m| m.get("content").ok())
            .and_then(|c| c.as_string())
            .unwrap_or_default()
    }

    /// POST `bytes` to `url` with the upload `token`; `progress` hears the
    /// share sent (0 to 1) as it goes. The answer's status (0 when the
    /// server didn't answer) and body. An `XMLHttpRequest`, since `fetch`
    /// reports no upload progress.
    pub async fn upload(url: &str, token: &str, bytes: &[u8], progress: impl Fn(f32) + 'static) -> (u16, String) {
        let Ok(xhr) = window().get("XMLHttpRequest").and_then(|c| c.construct(&[])) else { return (0, String::new()) };
        let on_progress = Closure::new(move |event: JsValue| {
            let read = |k: &str| event.get(k).ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
            if read("total") > 0.0 {
                progress((read("loaded") / read("total")) as f32);
            }
        });
        if let Ok(upload) = xhr.get("upload") {
            let _ = upload.call_method("addEventListener", &[&JsValue::from_str("progress"), on_progress.as_js()]);
        }
        // The Promise constructor runs its executor at once: it hands over
        // `resolve`, which the request's `loadend` (success, error or
        // abort alike) calls.
        let resolve: Rc<RefCell<Option<JsValue>>> = Rc::new(RefCell::new(None));
        let slot = resolve.clone();
        let executor = Closure::new_with_args(move |args: &[JsValue]| {
            *slot.borrow_mut() = args.first().cloned();
            JsValue::undefined()
        });
        let Ok(promise) = window().get("Promise").and_then(|p| p.construct(&[executor.as_js()])) else { return (0, String::new()) };
        let Some(resolve) = resolve.borrow_mut().take() else { return (0, String::new()) };
        let on_end = Closure::new(move |_| {
            let _ = resolve.call(&JsValue::undefined(), &[]);
        });
        let sent = (|| {
            xhr.call_method("addEventListener", &[&JsValue::from_str("loadend"), on_end.as_js()])?;
            xhr.call_method("open", &[&JsValue::from_str("POST"), &JsValue::from_str(url)])?;
            xhr.call_method("setRequestHeader", &[&JsValue::from_str("X-Design-Token"), &JsValue::from_str(token)])?;
            let body = web_glue::js::Uint8Array::from(bytes);
            xhr.call_method("send", &[body.as_ref()])
        })();
        if sent.is_err() {
            return (0, String::new());
        }
        let _ = JsFuture::new(&promise).await;
        let status = xhr.get("status").ok().and_then(|s| s.as_f64()).unwrap_or(0.0) as u16;
        let body = xhr.get("responseText").ok().and_then(|t| t.as_string()).unwrap_or_default();
        drop((on_progress, executor, on_end));
        (status, body)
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
    pub fn install(_: impl Fn(String) + 'static, _: impl Fn(String) + 'static, _: impl Fn(bool) + 'static) {}
    std::thread_local! {
        /// What a browser would hold or answer, for the tests to set.
        static STORAGE: std::cell::RefCell<std::collections::HashMap<String, String>> = Default::default();
        static REFUSE_STORAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static NOW: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
        static FRAME_INPUT: std::cell::Cell<f64> = const { std::cell::Cell::new(f64::NEG_INFINITY) };
        static FOCUSED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    }
    pub fn now_ms() -> f64 {
        NOW.with(std::cell::Cell::get)
    }
    pub fn last_frame_input() -> f64 {
        FRAME_INPUT.with(std::cell::Cell::get)
    }
    pub fn focus_within(label: &str) -> bool {
        FOCUSED.with(|f| f.borrow().as_deref() == Some(label))
    }
    pub fn storage_get(key: &str) -> Option<String> {
        if REFUSE_STORAGE.with(std::cell::Cell::get) {
            return None;
        }
        STORAGE.with(|s| s.borrow().get(key).cloned())
    }
    pub fn storage_set(key: &str, value: &str) {
        if !REFUSE_STORAGE.with(std::cell::Cell::get) {
            STORAGE.with(|s| s.borrow_mut().insert(key.to_owned(), value.to_owned()));
        }
    }
    #[cfg(test)]
    pub mod fake {
        use super::*;
        std::thread_local! {
            /// Each drawn frame's `control`, as the web bridge holds them.
            pub(super) static FRAMES: std::cell::RefCell<Vec<Box<dyn Fn(&str) -> String>>> = Default::default();
        }
        /// A frame drew and handed over its `control`.
        pub fn add_frame(control: impl Fn(&str) -> String + 'static) {
            FRAMES.with(|f| f.borrow_mut().push(Box::new(control)));
        }
        pub fn set_now(ms: f64) {
            NOW.with(|n| n.set(ms));
        }
        pub fn use_frame() {
            FRAME_INPUT.with(|t| t.set(now_ms()));
        }
        pub fn focus(label: Option<&str>) {
            FOCUSED.with(|f| *f.borrow_mut() = label.map(str::to_owned));
        }
        pub fn refuse_storage(refuse: bool) {
            REFUSE_STORAGE.with(|r| r.set(refuse));
        }
        pub fn reset() {
            STORAGE.with(|s| s.borrow_mut().clear());
            refuse_storage(false);
            set_now(0.0);
            FRAME_INPUT.with(|t| t.set(f64::NEG_INFINITY));
            focus(None);
            FRAMES.with(|f| f.borrow_mut().clear());
        }
    }
    std::thread_local! {
        /// The request the frames would read, kept so the page's own
        /// read-back (`request()`) and its tests see what it last wrote.
        static REQUEST: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    }
    pub fn set_request(json: String) {
        REQUEST.with(|r| *r.borrow_mut() = json);
    }
    pub fn request() -> String {
        super::boxing(REQUEST.with(|r| r.borrow().clone()))
    }
    pub fn set_vocabulary(_: String) {}
    pub fn forget_frames() {
        drop_frames();
    }
    pub fn drop_frames() {
        #[cfg(test)]
        fake::FRAMES.with(|f| f.borrow_mut().clear());
    }
    pub fn revise_all(_: &str) -> Vec<String> {
        Vec::new()
    }
    pub fn frame_count() -> usize {
        #[cfg(test)]
        return fake::FRAMES.with(|f| f.borrow().len());
        #[cfg(not(test))]
        0
    }
    pub fn control_all(_message: &str) -> Vec<String> {
        #[cfg(test)]
        return fake::FRAMES.with(|f| f.borrow().iter().map(|control| control(_message)).collect());
        #[cfg(not(test))]
        Vec::new()
    }
    pub fn fetch_text(_: &str, _: impl FnOnce(Result<String, String>) + 'static) {}
    pub async fn get_text(_: &str) -> Result<String, String> {
        Err("no browser".into())
    }
    pub fn token() -> String {
        String::new()
    }
    pub async fn upload(_: &str, _: &str, _: &[u8], _: impl Fn(f32) + 'static) -> (u16, String) {
        (0, String::new())
    }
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
