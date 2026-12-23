//! The studio's browser edge: the server's event streams, fetches, the
//! image upload, the URL hash, and the hooks the render frames call on
//! their parent.
//!
//! A render frame (`render.html`, design-preview's renderer) reads its
//! request with `parent.design_input()` and the kit vocabulary with
//! `parent.vocabulary_input()` while it builds, then reports with
//! `parent.design_ready(window, metadata, inspect, revise, control)`.
//! A format-3 frame also calls `parent.design_event(window, event)` for
//! each `emit` at its root (`{"event", "args"}`). [`install`] defines those
//! four on this page's window; `revise` is how a drawn frame takes a new
//! revision in place and `control` how it takes a mode, theme or props
//! (format 3 only), both kept here until the frame goes away.
//!
//! Every callback here runs outside the framework's dispatch, so the
//! caller's handlers end with `runtime_shared::host::request_flush()`.
//! Off wasm each function is inert, so the shell builds and tests natively,
//! except that the request is kept in memory: `request()` reads back what
//! `set_request` last wrote, as on the web, so tests can check it.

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
    }

    fn window() -> JsValue {
        JsValue::global()
    }

    /// Define the frames' hooks on this window. `on_ready` gets each frame's
    /// report (`{"title","notes"}` or `{"error"}`), `on_event` each root
    /// `emit` a format-3 frame reports.
    pub fn install(on_ready: impl Fn(String) + 'static, on_event: impl Fn(String) + 'static) {
        let w = window();
        let input = Closure::new_with_args(|_| REQUEST.with(|r| JsValue::from_str(&r.borrow())));
        let vocabulary = Closure::new_with_args(|_| VOCABULARY.with(|v| JsValue::from_str(&v.borrow())));
        let ready = Closure::new_with_args(move |args: &[JsValue]| {
            let metadata = args.get(1).and_then(JsValue::as_string).unwrap_or_default();
            if let (Some(child), Some(revise)) = (args.first(), args.get(3)) {
                if revise.is_function() {
                    let control = args.get(4).cloned().unwrap_or_else(JsValue::undefined);
                    FRAMES.with(|f| f.borrow_mut().push((child.clone(), revise.clone(), control)));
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
        // The page's life: the window holds them.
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
    pub fn install(_: impl Fn(String) + 'static, _: impl Fn(String) + 'static) {}
    std::thread_local! {
        /// The request the frames would read, kept so the page's own
        /// read-back (`request()`) and its tests see what it last wrote.
        static REQUEST: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    }
    pub fn set_request(json: String) {
        REQUEST.with(|r| *r.borrow_mut() = json);
    }
    pub fn request() -> String {
        REQUEST.with(|r| r.borrow().clone())
    }
    pub fn set_vocabulary(_: String) {}
    pub fn forget_frames() {}
    pub fn revise_all(_: &str) -> Vec<String> {
        Vec::new()
    }
    pub fn frame_count() -> usize {
        0
    }
    pub fn control_all(_: &str) -> Vec<String> {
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
