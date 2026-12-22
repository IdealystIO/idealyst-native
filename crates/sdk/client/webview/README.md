# `webview`

A `WebView` primitive for the idealyst framework — embed a live web
document inside your native UI tree. Built on the framework's
third-party primitive contract (a payload type plus a scene-`Registry`
mount handler installed at the boot seam), so it's not part of
runtime-core: an app opts in by depending on this crate and passing
`webview::register` to the boot entry once at bootstrap.

This is the **canonical single-crate, `cfg`-gated** third-party
primitive: one crate ships every backend, selected at compile time via
`[target.'cfg(...)'.dependencies]`. (Contrast the `maps` SDK, which
splits a shared core from per-backend leaf crates.)

```rust,ignore
use webview::prelude::*;
use idealyst::{signal, Ref};

// App bootstrap — one line per third-party SDK. `register` IS the boot
// registration seam (it takes the scene `Registry`, not the backend):
backend_web::newcore::start_in("#app", webview::register, app);

// Inside a `ui!` block. The PascalCase `WebView` tag resolves through
// `BuildElement` dispatch (`pub type WebView = WebViewProps`):
ui! {
    view {
        WebView(url = webview::url("https://example.com"))
    }
}

// The fn-call form (interpolated as an expression) when a handle is
// needed for imperative ops:
let url = signal("https://example.com".to_string());
let wv: Ref<WebViewHandle> = Ref::new();
ui! {
    view {
        { webview::WebView(WebViewProps {
            url: webview::url(move || url.get()),
            on_load: Some(Rc::new(|| log::info!("loaded"))),
            ..Default::default()
        }).bind(wv.clone()) }
    }
}

// Imperative ops at any later point, via the bound handle:
wv.with(|h| h.reload());
wv.with(|h| h.post_message("{\"type\":\"ping\"}"));
```

## What you get

Every backend embeds a real web document and converges on the same
author-observable behavior — a reactive `url`, load/error/message
callbacks, and imperative `reload` / `post_message` / `execute_js` ops.
The *mechanism* differs per platform:

| Target | Mechanism |
| --- | --- |
| Web (wasm32) | `<iframe>` (web-glue); callbacks are DOM `load` / `error` / `message` listeners, detached at unmount |
| iOS | `WKWebView` (`apple.rs`, hosted by `ios.rs` as a view the backend lays out); `on_load` / `on_error` from its navigation delegate (a superseded navigation is not an error), `window.postMessage` routed to a `WKScriptMessageHandler` by a document-start shim, `post_message` replayed as a `message` event; `execute_js` → error (async-only API) |
| Linux (`linux-webkit` feature) | WebKitGTK 6 (`webkit6::WebView`) |
| Windows | Microsoft Edge WebView2 in a child window the backend frames; `window.postMessage` routed to `chrome.webview` by an injected shim, `post_message` replayed as a `message` event; `execute_js` → error (async-only API). Needs the WebView2 runtime (in Windows 10/11) and `WebView2Loader.dll` beside the `.exe` — `idealyst build/run --windows` copies it (declared under `[package.metadata.idealyst.windows] runtime-files`); without it the app still starts and the webview reports `on_error` |
| macOS, AppKit backend | the same `WKWebView` (`apple.rs`), a view the backend lays out (`macos.rs`). Same callbacks and ops as iOS |
| macOS, GPU desktop host (`--gpu`) | the same `WKWebView` (`apple.rs`), placed over the GPU surface by `macos.rs` through `render_api::native_view`: the engine sets its frame after every frame, cuts it to its scrolling ancestors, and tells it what it painted over it (a higher-`z_index` sibling panel, a menu, a dialog, a drawer, a sliding screen); the clip view's layer is masked so those show through the page, as on web. Same callbacks and ops as iOS |
| iOS, GPU shell (`--gpu`) | the same `WKWebView`, placed over the surface view through `render_api::native_view` (`ios.rs`), as on the macOS GPU host: cut to its scrollers, and what the engine painted over the page is masked out of it and takes its own touches |
| Android | `android.webkit.WebView` (`android.rs`, with the Kotlin `RustWebView` in `runtime/kotlin`): a view the native backend lays out. `on_load` / `on_error` from its `WebViewClient` (main-frame errors only), `window.postMessage` routed to a `@JavascriptInterface` bridge, `post_message` replayed as a `message` event; `execute_js` → error (async-only API) |
| Android, GPU shell (`--gpu`) | the same web view in a clip (`RustNativeClip`) the engine places over the `SurfaceView` through `render_api::native_view`, cut to its scrollers; what the engine painted over the page is cut out of it and takes its own touches |
| Windows, GPU host (`--gpu`, host-winit) | the same WebView2 host window, a child of the GPU window placed through `render_api::native_view` (`windows.rs`): at the part of the node its scrollers leave visible, the page at its whole frame inside, and what the engine painted over the page cut out of the window region so the surface shows and takes the clicks there. Same callbacks, ops and per-origin headers as the Win32 backend |
| Web, GPU canvas host (`host-web`, the in-page simulator) | the web leaf's `<iframe>` (same listeners and ops), laid over the canvas through `render_api::native_view` (`web_canvas.rs`): a `position: fixed` clip `<div>` at the part its scrollers leave visible, re-placed after every frame and on page scroll and resize, with what the engine painted over it cut out by a `clip-path`. The host must pass `webview::register` (`host_web::mount_with`) |
| Linux, GPU host (`--gpu`, host-winit) | the "not supported" placeholder, by design: WebKitGTK is a GTK widget, and a GTK widget cannot be placed inside another client's Wayland surface; on X11 it would take reparenting a GTK4 window into winit's window and running GLib's main loop inside winit's. The native GTK backend (`linux-webkit`) has the real web view |
| SSR / static export | an `<iframe>` with no `src`, which the web leg adopts on hydration and then points at the URL, after wiring `on_load`/`on_error` so they fire for the first load (`tests/hydration.rs`) |
| Other (terminal, …) | the backend's "not supported" placeholder (`ExternalOps::create_external`) |

### Backend caveats

- **Android's message shim** runs as a URL's page starts (Android has no
  document-start script without AndroidX WebKit), so a page that calls
  `window.postMessage` from an inline script before that is not heard.
  Shown markup carries the shim as its first script, so it is heard from
  the start.
- **Request headers**: a URL load carries the app's headers for its origin
  (`origin_headers::set`, e.g. an API's `Authorization`) on iOS, macOS,
  Android and Windows, for the top-level load only (neither engine lets an app add
  headers to the page's own subresource loads). Not on Linux (WebKitGTK)
  yet, and not on web, where an `<iframe>` can't carry headers.
- **`execute_js`** returns `Err` on backends that can't do synchronous
  JS eval, and on cross-origin content.
- **`on_error`** on web only covers the iframe's own `error` event;
  network failures *inside* the embedded document don't bubble up.

## Reactive vs. imperative

`url` is reactive: pass a closure reading a `Signal`/`Source` and the
per-backend handler re-navigates on change (it subscribes via an
`effect!` when it builds the native view — there's no
framework-level update plumbing). Use [`url`] to coerce a `&str`,
`String`, or `Fn() -> String` into the stored closure shape without
thinking about boxing.

Everything else is imperative through the bound `Ref<WebViewHandle>`:
`reload()`, `post_message(&str)`, `execute_js(&str)`. Bind a handle
with `.bind(my_ref.clone())` on the value `WebView(..)` returns.

## Why one crate (not the `maps` split)

This SDK has a single owner and ships every backend from the same
release. Cargo's per-target dependency tables handle the platform deps
cleanly, so the multi-crate split buys nothing here. Prefer this shape
for new SDKs unless backends genuinely have independent maintainers or
heavy disjoint transitive deps.

## iOS WebKit note

We reach `WKWebView` via `class!()` + `msg_send` rather than
`objc2-web-kit`: that crate's v0.2.2 mis-gates the `WKWebView`
re-export to a macOS-only feature, and upgrading to v0.3+ would pull in
objc2 0.6 and conflict with `backend-ios-mobile`'s 0.5. The raw runtime
calls are equivalent at the Obj-C layer. See `Cargo.toml` for the full
rationale.

[`url`]: src/lib.rs

## Testing checklist

Manual verification per backend — an unchecked **native** box means the code
compiles for that target but isn't confirmed on real hardware yet (see the
verification note above). Tick each item as you exercise it.

**Automated**
- [ ] `cargo build -p webview --target wasm32-unknown-unknown` — web target
- [x] `cargo test -p webview --target wasm32-unknown-unknown` (headless Chrome through the workspace runner) — `tests/web_webview.rs`: `on_load`, `on_message` filtered to this frame, `post_message`, `execute_js` results and every error shape (incl. cross-origin), and unmount detaching + freeing the listeners

**Rendering / behavior**
- [ ] **Web** — `WebView` loads the `url` in an `<iframe>` and renders the page;
  changing the reactive `url` signal re-navigates; `on_load`/`on_error`/`on_message`
  fire as DOM `load`/`error`/`message` listeners; `reload()` and `post_message(...)`
  via the bound handle work; `execute_js(...)` returns `Ok` on same-origin content
  and `Err` cross-origin.
- [ ] **iOS** — ⚠️ not yet device-confirmed. `WKWebView` loads the URL and renders
  the page; reactive `url` re-navigates; `on_load`/`on_message` fire via the
  `WKNavigationDelegate` + `WKScriptMessageHandler` shim; `reload()`/`post_message`
  drive the native view.
- [x] **Windows** — `tests/windows_webview.rs` (a host window framed by layout; a missing loader reaches `on_error`) on a Windows 11 VM, and by hand in `examples/sdk-gallery`: example.com loads (`on_load`), the inline page's `postMessage` reaches `on_message`, `post_message` reaches the page, `reload` works.
- [ ] **macOS, GPU desktop host** — seen once in `examples/sdk-gallery` (`idealyst dev --gpu`):
  the `WKWebView` sits over the surface at the webview panel's frame, cut at the window's
  edge. The engine's placement, cut-to-scroller and covered-area logic is covered
  headlessly (`render-wgpu` `tests/native_view.rs`), and the frame and mask math by
  `macos.rs`'s unit tests (the mask on real windowless views). Not yet checked by hand:
  following a scroll, a panel or menu showing through the page, both message directions.
- [x] **macOS, AppKit backend** — `tests/macos_webview.rs` (a windowless host view): the node is a
  `WKWebView` sized by the author's style; `on_load`, the page's `postMessage`, `post_message` to the
  page and `reload` of markup.
- [x] **iOS, GPU shell** — by hand in `examples/sdk-gallery` (`idealyst dev --ios --gpu`, iOS 26.5
  simulator): example.com loads at the panel's frame (`on_load`), follows the scroll and is cut at
  the scroller's edge, `post_message` reaches the inline page. The placement, mask and hole math is
  covered on the host (`placement.rs`). Not yet checked by hand: the page's `postMessage` (the same
  `apple.rs` shim the AppKit test covers), a panel drawn over the page.
- [x] **Android, native backend** — by hand in `examples/sdk-gallery` (API 34 emulator): example.com
  loads (`on_load`), the inline page's `postMessage` reaches `on_message`, `post_message` reaches the
  page, `reload` shows the markup again. The shim's place in markup is covered on the host
  (`script.rs`).
- [x] **Android, GPU shell** — by hand in `examples/sdk-gallery` (`idealyst dev --android --gpu`, API 34
  emulator): example.com loads at the panel's frame (`on_load`) and is cut at the scroller's edge, a tap
  on the inline page's button reaches the page and its `postMessage` reaches `on_message`,
  `post_message` reaches the page, and a tap outside the page still reaches the engine (Reload).
  Not yet checked by hand: a panel drawn over the page.
- [x] **Web, GPU canvas host** — `web_canvas::tests` (`cargo test -p webview --lib --target wasm32-unknown-unknown`): the iframe sits over the canvas at the node's frame scaled to the canvas's CSS size, a covering panel is cut out, a page scroll re-places it, and it hides off screen and goes at release; `canvas_css` tests the CSS on the host.
- [ ] **Windows, GPU host** — cross-compiles (`--target x86_64-pc-windows-gnu`, `--lib --tests`); the
  placement math is covered on the host (`placement.rs`). `windows::gpu_tests` (a real parent window: the host
  window's position, its region under a panel, hidden off screen, destroyed at release) is written but not yet
  run on Windows.
- [ ] **Other** — verify the backend's "not supported" placeholder
  (`ExternalOps::create_external`) renders cleanly (no layout artifact or crash).
