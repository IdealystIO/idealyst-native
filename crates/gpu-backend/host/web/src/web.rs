//! Wasm32 implementation of `host-web` — see the crate root for the
//! big-picture story. This module is the actual code; everything in
//! `lib.rs` is just re-exports + the non-wasm stub.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::driver::{render_loop, RenderLoop};
use runtime_shared::primitives::graphics::GraphicsSurface;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use render_api::{
    DeviceProfile, GestureEvent, GestureKind, PointerButton, PointerEvent, PointerId, ScrollEvent,
    ScrollPhase,
};
use render_wgpu::{Host, Renderer, Painter};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

// ---------------------------------------------------------------------------
// Public surface
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum MountError {
    /// The `GraphicsSurface`'s window handle named no `<canvas>`
    /// — happens if a caller wires a non-web backend's surface
    /// through. The web `Graphics` primitive always uses
    /// `CanvasSurfaceProvider`, so this should only fire on a misuse.
    NoCanvas,
    /// Couldn't open a wgpu surface against the canvas.
    CreateSurface,
    /// No GPU adapter satisfies the WebGL2 limits the host needs.
    NoAdapter,
    /// `request_device` rejected — usually the limits don't match
    /// what the browser exposes.
    RequestDevice,
    /// [`mount`] was called before the page host booted its app
    /// (`backend_web::newcore::mounted_world()` returned `None`). The
    /// embedded tree realizes into the page's world — no page world,
    /// no embed.
    NoHostWorld,
}

impl std::fmt::Display for MountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MountError::NoCanvas => write!(f, "host-web: GraphicsSurface's window handle names no canvas"),
            MountError::CreateSurface => write!(f, "host-web: wgpu create_surface failed"),
            MountError::NoAdapter => write!(f, "host-web: no compatible WebGL2 adapter"),
            MountError::RequestDevice => write!(f, "host-web: wgpu request_device failed"),
            MountError::NoHostWorld => write!(
                f,
                "host-web: mount() before the page host's boot \
                 (backend_web::newcore::mounted_world() is None)"
            ),
        }
    }
}

impl std::error::Error for MountError {}

/// Live handle for one embedded preview. Drop it to tear everything
/// down (removes the JS listeners, cancels the render loop, releases
/// the wgpu objects, clears the host's reactive scopes).
///
/// `!Send + !Sync` because every interior piece — wgpu handles, the
/// JS closures, the `Rc` — is single-threaded.
pub struct WebHostHandle {
    /// The mounted `render_wgpu::newcore` app. Declared FIRST so the
    /// scene unrealizes (author cleanups, node detach) while the wgpu
    /// host in `inner` is still fully alive; `EmbeddedApp::drop` routes
    /// through `NewCoreApp::stop`, whose embedded path leaves the
    /// page-host flush driver alone.
    _app: EmbeddedApp,
    inner: Rc<RefCell<HostInner>>,
    /// Held to keep the JS listeners alive and so `Drop` removes
    /// them. Declared BEFORE `_render_loop` so the loop survives
    /// past the listener drop — a queued pointer event firing
    /// during teardown won't reach a dropped host because the
    /// listener already unhooked itself.
    _listeners: Vec<EventListener>,
    /// The canvas's source for the Robot's `dom` screenshot
    /// (`backend_web::canvas_capture`): the canvas is cleared once its
    /// frame presents, so a capture draws a frame and reads it at once.
    /// Holds `inner` weakly.
    _capture: backend_web::canvas_capture::CanvasCaptureGuard,
    /// Holding the handle keeps the per-frame closure alive; drop =
    /// cancel rAF. Declared LAST so the loop survives long enough
    /// for `inner` and `_listeners` to drop their `Rc` clones.
    _render_loop: RenderLoop,
}

impl WebHostHandle {
    /// Reconfigure the wgpu surface to a new physical-pixel size.
    /// Call from the `Graphics` primitive's `on_resize` callback.
    /// Sizes are clamped to [`MAX_SURFACE_EXTENT_PX`] so a high-DPR
    /// canvas can't blow through the WebGL2 `MAX_TEXTURE_SIZE` cap.
    /// Identity-size resizes (same dims as the current config)
    /// short-circuit so we don't pay for a no-op reconfigure.
    pub fn resize(&self, size: (u32, u32)) {
        let clamped = clamp_surface(size);
        let mut inner = self.inner.borrow_mut();
        if (inner.config.width, inner.config.height) == clamped {
            return;
        }
        inner.config.width = clamped.0;
        inner.config.height = clamped.1;
        inner.surface.configure(&inner.device, &inner.config);
    }

    /// Pause the embedded app.
    ///
    /// **Documented gap: this is a no-op.** A handle owns its mounted
    /// app for the handle's entire lifetime — drop is the only teardown
    /// — so suspending it would need a visibility gate on
    /// `render_wgpu`'s `Host`/`Renderer` (stop ticking + stop drawing
    /// without unrealizing the scene), which does not exist. Unmount +
    /// remount is not a substitute: after `Host::unmount()` + a fresh
    /// mount the renderer produces no visible draws (see the KNOWN ISSUE
    /// block in `websites/website/src/components/simulator.rs`), which is
    /// why every caller has it disabled. Kept as a warn-and-continue so
    /// `use_focus()`-driven author code stays uniform across hosts.
    pub fn pause(&self) {
        log::warn!("{}: pause() is a no-op (no host visibility gate)", env!("CARGO_PKG_NAME"));
    }

    /// Resume the embedded app. No-op — see [`WebHostHandle::pause`].
    pub fn resume(&self) {
        log::warn!("{}: resume() is a no-op (no host visibility gate)", env!("CARGO_PKG_NAME"));
    }

    /// True iff an embedded app is mounted. A handle owns its app for
    /// its whole lifetime, so this is `true` while the handle is alive.
    pub fn is_running(&self) -> bool {
        true
    }
}

/// Mount a wgpu render backend behind a `Graphics`-primitive surface
/// and realize `build_ui`'s scene tree into the embedding page's world
/// (`backend_web::newcore::mounted_world`), so the page's flush driver
/// commits the embedded app's staged writes.
pub async fn mount(
    surface_handle: GraphicsSurface,
    size: (u32, u32),
    profile: DeviceProfile,
    skin: Rc<dyn Painter>,
    build_ui: Rc<dyn Fn() -> runtime_scene::Element + 'static>,
) -> Result<WebHostHandle, MountError> {
    mount_with(surface_handle, size, profile, skin, |_| {}, build_ui).await
}

/// [`mount`], installing the embedded app's scene extensions first:
/// `register` gets the app's registry, as the `register` argument of a
/// boot entry does (`webview::register`, one line per SDK). An SDK that
/// places a platform element over the canvas (a web view as an
/// `<iframe>`) finds the canvas through the parent this host sets
/// (`render_api::native_view::NativeParent::WebCanvas`).
pub async fn mount_with(
    surface_handle: GraphicsSurface,
    size: (u32, u32),
    profile: DeviceProfile,
    skin: Rc<dyn Painter>,
    register: impl FnOnce(&mut runtime_scene::Registry<render_wgpu::WgpuBackend>),
    build_ui: Rc<dyn Fn() -> runtime_scene::Element + 'static>,
) -> Result<WebHostHandle, MountError> {
    // The page's world must exist BEFORE the async wgpu init runs —
    // fail fast on a mis-sequenced boot.
    let world = backend_web::newcore::mounted_world().ok_or(MountError::NoHostWorld)?;
    // The per-frame loop below rides `runtime_shared::driver::render_loop`,
    // and the page boot (`backend_web::newcore::start_in`) does not
    // install the web driver, so install it here (idempotent, first
    // install wins).
    backend_web::install_render_loop();
    // The renderer's animation clock and status-bar clock read the
    // framework time sources (`render_wgpu::time`). The page boot
    // installs these already; installing them here too (idempotent,
    // first install wins) keeps that a guarantee of THIS crate — and it
    // must precede `Host::new`, whose default install would otherwise
    // construct the std-backed source for the sim skin's non-`Web`
    // platform, which panics on wasm32.
    backend_web::install_time_source();
    backend_web::install_wall_clock_source();

    let WgpuInit {
        canvas,
        surface,
        device,
        queue,
        config,
    } = init_wgpu(surface_handle, size).await?;

    // Per-host session scope: the embedded app's `session::animated`
    // AVs and epoch die with this handle, so a remount (skin toggle)
    // replays from initial state instead of resuming mid-animation.
    let session_scope = runtime_shared::session::push_scope();
    let renderer = Renderer::new(&device, &queue, config.format);
    // Elements an SDK lays over the canvas find it by this id. Set while
    // the backend is made, which keeps it (other embedded apps on the
    // page set their own), then cleared.
    let parent_id = NEXT_NATIVE_PARENT.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    let _ = canvas.set_attribute(NATIVE_PARENT_ATTR, &parent_id.to_string());
    render_api::native_view::set_native_parent(Some(render_api::native_view::NativeParent::WebCanvas {
        id: parent_id,
        logical_size: profile.logical_size,
    }));
    let mut host = Host::new(skin, profile.color_scheme);
    render_api::native_view::set_native_parent(None);
    let logical = (
        profile.logical_size.0 as f32,
        profile.logical_size.1 as f32,
    );
    host.set_viewport(logical.0, logical.1);
    // `start_in_world` installs this backend's environment over the page's:
    // without an opener there, `open_url` went dead on the whole page once
    // a canvas mounted. A new tab, as the page's own opener does.
    host.set_url_opener(url_opener::open);
    // `open_url_in_place` leaves the app in this tab, as the page's own
    // backend does (a checkout or sign-in returns to the same tab).
    host.set_url_in_place_opener(backend_web::open_url_in_place);
    let app = render_wgpu::newcore::start_in_world(
        host.backend().clone(),
        register,
        move || (&*build_ui)(),
        world,
    );

    let (inner, listeners, capture, render_loop_handle) = finish_mount(
        canvas,
        surface,
        device,
        queue,
        config,
        renderer,
        host,
        logical,
        session_scope,
    )
    .await;

    Ok(WebHostHandle {
        _app: EmbeddedApp(Some(app)),
        inner,
        _listeners: listeners,
        _capture: capture,
        _render_loop: render_loop_handle,
    })
}

/// Tail of [`mount`]: font fetch, `HostInner` assembly, the per-frame
/// render loop, and the canvas input listeners.
///
/// 3a. Fonts. With `embed-font-bytes` off for web, `face!` fonts
///     aren't baked into the wasm — they're served files at the
///     same `/fonts/*.ttf` URLs the DOM backend links via
///     `@font-face`. Mounting registered each font's URL; fetch
///     them now and feed the wgpu text shaper *before* the first
///     frame, so text shapes against its real face with no
///     fallback-font flash. The engine's embedded default
///     (Inter-Regular, baked unconditionally) covers any fetch
///     that fails. Awaited here because the mounts are already async;
///     the per-frame loop (step 4) starts only after fonts land.
#[allow(clippy::too_many_arguments)]
async fn finish_mount(
    canvas: web_sys::HtmlCanvasElement,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    host: Host,
    logical: (f32, f32),

    session_scope: runtime_shared::session::ScopeGuard,
) -> (Rc<RefCell<HostInner>>, Vec<EventListener>, backend_web::canvas_capture::CanvasCaptureGuard, RenderLoop) {
    let font_urls = host.take_pending_font_urls();
    let mut loaded_any = false;
    for url in &font_urls {
        match fetch_font_bytes(url).await {
            Some(bytes) => {
                host.load_font_bytes_from(url, bytes);
                loaded_any = true;
            }
            None => web_sys::console::warn_1(
                &format!(
                    "host-web: font fetch failed for {url}; \
                     text falls back to the embedded default face"
                )
                .into(),
            ),
        }
    }
    if loaded_any {
        // Text shaped during mount used only the embedded default;
        // re-measure so the now-loaded faces take effect on frame 1.
        host.invalidate_text_layout();
    }

    let text_sink = create_text_sink(&canvas);
    let inner = Rc::new(RefCell::new(HostInner {
        surface,
        device,
        queue,
        config,
        renderer,
        host,
        logical,
        canvas: canvas.clone(),
        text_sink,
        sink_keyboard: std::cell::Cell::new(None),
        _session_scope: session_scope,
    }));

    // 4. Per-frame loop. The closure borrows the inner mut; pointer
    //    listeners borrow it mut too, but JS dispatches them
    //    sequentially with rAF so they never overlap.
    let inner_for_frame = inner.clone();
    let render_loop_handle = render_loop(move |_elapsed| {
        let mut inner = inner_for_frame.borrow_mut();
        draw_frame(&mut inner);
    });

    // 5. Input plumbing. The listeners' closures each hold their own
    //    `Rc` clone of `inner` so events still flow even if the
    //    caller drops the `inner` field of the handle (it won't,
    //    but the `Rc` keeps the API forgiving).
    let listeners = install_listeners(&canvas, inner.clone());

    // 6. The Robot's `dom` screenshot. The surface is a WebGL canvas
    //    without `preserveDrawingBuffer`, cleared once its frame is
    //    composited, so `toDataURL` in a later task reads it blank. The
    //    capture paints a frame and reads it in the same task. No tick:
    //    a screenshot leaves the app's animations where they were. A host
    //    mid-frame (borrowed) or a lost surface answers `None`, and the
    //    screenshot reads the canvas as it is.
    let capture = {
        let inner = Rc::downgrade(&inner);
        backend_web::canvas_capture::register(move || {
            let inner = inner.upgrade()?;
            let mut inner = inner.try_borrow_mut().ok()?;
            if !paint(&mut inner) {
                return None;
            }
            inner.canvas.to_data_url_with_type("image/png").ok()
        })
    };
    let _ = canvas.set_attribute(backend_web::canvas_capture::ATTRIBUTE, &capture.key().to_string());

    (inner, listeners, capture, render_loop_handle)
}

/// Owns the embedded app for a [`mount`] handle. Drop routes through
/// [`render_wgpu::newcore::NewCoreApp::stop`] (the embedded path:
/// unrealize + guarded diagnostic clear, page flush driver untouched).
struct EmbeddedApp(Option<render_wgpu::newcore::NewCoreApp>);

impl Drop for EmbeddedApp {
    fn drop(&mut self) {
        if let Some(app) = self.0.take() {
            app.stop();
        }
    }
}

// ---------------------------------------------------------------------------
// Internals
// ---------------------------------------------------------------------------

/// Everything the async wgpu init produces.
struct WgpuInit {
    canvas: web_sys::HtmlCanvasElement,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
}

/// Steps 1–2 of the crate doc: canvas extraction + the async wgpu
/// init (instance → surface → adapter → device → configure).
/// WebGL2-only; see the crate doc for why.
async fn init_wgpu(
    surface_handle: GraphicsSurface,
    size: (u32, u32),
) -> Result<WgpuInit, MountError> {
    // 1. Extract the canvas. Keep a clone — the surface gets
    //    consumed by `create_surface` below; we need the canvas
    //    later to attach event listeners and read its bounding
    //    rect on every pointer event.
    let canvas = extract_canvas(&surface_handle).ok_or(MountError::NoCanvas)?;

    // 2. wgpu init.
    //
    // `InstanceDescriptor` has no `Default` impl, so every field is
    // spelled out.
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::GL,
        // Empty validation flags — Web's WebGPU validation paths
        // aren't universally supported.
        flags: wgpu::InstanceFlags::empty(),
        memory_budget_thresholds: Default::default(),
        backend_options: wgpu::BackendOptions::default(),
        // GLES/Wayland need the explicit display handle on native;
        // on the web the per-surface canvas handle is sufficient.
        display: None,
    });
    let surface = instance
        .create_surface(surface_handle)
        .map_err(|_| MountError::CreateSurface)?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        })
        .await
        .map_err(|_| MountError::NoAdapter)?;
    // Static WebGL2 defaults — DON'T call
    // `.using_resolution(adapter.limits())` because that read
    // touches `maxInterStageShaderComponents`, which modern Chrome
    // panics on (see crate doc).
    let limits = wgpu::Limits::downlevel_webgl2_defaults();
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("host-web-device"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            memory_hints: wgpu::MemoryHints::default(),
            experimental_features: wgpu::ExperimentalFeatures::default(),
            trace: wgpu::Trace::Off,
        })
        .await
        .map_err(|_| MountError::RequestDevice)?;
    let caps = surface.get_capabilities(&adapter);
    // Non-sRGB: the renderer writes sRGB numbers as-is (see
    // `render_wgpu::target_format`).
    let format = render_wgpu::target_format(&caps.formats).unwrap_or(caps.formats[0]);
    let clamped = clamp_surface(size);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        color_space: wgpu::SurfaceColorSpace::Auto,
        width: clamped.0,
        height: clamped.1,
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
    };
    surface.configure(&device, &config);

    Ok(WgpuInit {
        canvas,
        surface,
        device,
        queue,
        config,
    })
}

/// Fetch a served font file and return its raw bytes. Returns `None`
/// on any failure (no window, network error, non-2xx, decode error) —
/// the caller logs and falls back to the embedded default face, so a
/// missing font degrades gracefully rather than panicking the mount.
async fn fetch_font_bytes(url: &str) -> Option<Vec<u8>> {
    let window = web_sys::window()?;
    let resp_value = wasm_bindgen_futures::JsFuture::from(window.fetch_with_str(url))
        .await
        .ok()?;
    let resp: web_sys::Response = resp_value.dyn_into().ok()?;
    if !resp.ok() {
        return None;
    }
    let buf = wasm_bindgen_futures::JsFuture::from(resp.array_buffer().ok()?)
        .await
        .ok()?;
    Some(js_sys::Uint8Array::new(&buf).to_vec())
}

/// Maximum physical-pixel extent the surface is allowed to take in
/// either dimension. WebGL2 caps `MAX_TEXTURE_SIZE` at 2048 on a
/// wide range of devices; configuring a wgpu surface larger panics
/// out of `wgpu::backend::wgpu_core::handle_error_fatal`. Clamping
/// here means callers don't have to think about it. WebGPU permits
/// 8192 on modern Chrome, but we're on the GL backend path; staying
/// with the GL cap keeps the bridge robust under any browser.
pub const MAX_SURFACE_EXTENT_PX: u32 = 2048;

fn clamp_surface(size: (u32, u32)) -> (u32, u32) {
    (
        size.0.min(MAX_SURFACE_EXTENT_PX).max(1),
        size.1.min(MAX_SURFACE_EXTENT_PX).max(1),
    )
}

struct HostInner {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    host: Host,
    /// Logical viewport in CSS px. Pinned by the device profile;
    /// fed to the renderer every frame and used to translate
    /// canvas-relative pointer events into host coordinates.
    logical: (f32, f32),
    /// Canvas the listeners are attached to. We read the bounding
    /// rect on every pointer event so the canvas-relative position
    /// stays accurate even as the page reflows (a sidebar opening,
    /// a window resize, etc.).
    canvas: web_sys::HtmlCanvasElement,
    /// The hidden text sink: the element holding DOM focus while the
    /// engine wants text (a focused field, a focusable view with
    /// `on_text`), so the browser's input method, soft keyboard and paste
    /// have somewhere to go. See [`sync_text_sink`].
    text_sink: web_sys::HtmlTextAreaElement,
    /// The keyboard the sink's attributes ask for now
    /// ([`crate::sink_keyboard::sink_attrs`]); `None` until a field first
    /// wants text.
    sink_keyboard: std::cell::Cell<Option<render_wgpu::SoftKeyboard>>,

    /// RAII guard for this host's `session::REGISTRY` scope. Pushed
    /// in `mount(…)` so the embedded app's `keyed(…)` AVs and
    /// `__epoch_us` are isolated to this host's lifetime. Declared
    /// LAST so on `HostInner` drop the scope is popped AFTER the
    /// renderer, host (welcome `Owner` + reactive cleanups), wgpu
    /// surface, etc. drop — same ordering rationale as the iOS
    /// host.
    _session_scope: runtime_shared::session::ScopeGuard,
}

impl Drop for HostInner {
    /// The text sink lives beside the canvas, outside the app's tree:
    /// take it out of the page with the host.
    fn drop(&mut self) {
        self.text_sink.remove();
    }
}

/// One installed JS event listener. Drop = `removeEventListener` +
/// the wasm-bindgen closure releases. Wrapping it so the
/// `WebHostHandle` can hold a uniform `Vec<EventListener>` without
/// caring about per-event types.
struct EventListener {
    target: web_sys::EventTarget,
    event: &'static str,
    closure: Closure<dyn FnMut(JsValue)>,
}

impl Drop for EventListener {
    fn drop(&mut self) {
        // Remove first, then let the closure drop afterward.
        // Reversing this order risks `__wbindgen_destroy_closure`
        // panicking on a callback still queued in the JS event
        // loop. Same pattern as backend-web's scheduler uses for
        // its `OneShotInner` cleanup.
        let _ = self.target.remove_event_listener_with_callback(
            self.event,
            self.closure.as_ref().unchecked_ref(),
        );
    }
}

/// The attribute naming a canvas to the elements laid over it
/// (`NativeParent::WebCanvas`).
const NATIVE_PARENT_ATTR: &str = "data-native-parent";

thread_local! {
    /// The next canvas's `data-native-parent` id: unique in the page.
    static NEXT_NATIVE_PARENT: std::cell::Cell<u32> = const { std::cell::Cell::new(1) };
}

/// Pull the underlying `HtmlCanvasElement` out of the framework's
/// opaque `GraphicsSurface`.
///
/// The web backend's `CanvasSurfaceProvider::window_handle()` hands out
/// raw-window-handle's id form (`WebWindowHandle`): the canvas carries
/// `data-raw-handle="<id>"`, looked up here exactly as wgpu's
/// `create_surface` looks it up (see `backend-web/src/primitives/graphics.rs`
/// for why it is not a `WebCanvasWindowHandle` — its canvas is a web-glue
/// handle, not the wasm-bindgen `JsValue` that handle's pointer must name).
/// A provider that does hold a wasm-bindgen value may still use
/// `WebCanvasWindowHandle`.
fn extract_canvas(surface: &GraphicsSurface) -> Option<web_sys::HtmlCanvasElement> {
    let handle = surface.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Web(h) => web_sys::window()?
            .document()?
            .query_selector(&format!("[data-raw-handle=\"{}\"]", h.id))
            .ok()??
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .ok(),
        RawWindowHandle::WebCanvas(h) => {
            // SAFETY: raw-window-handle defines `obj` as a pointer to a
            // wasm-bindgen `JsValue` holding the canvas, alive as long as the
            // surface we hold. The clone bumps the refcount before the borrow
            // ends.
            let js_val: &JsValue = unsafe { &*(h.obj.as_ptr() as *const JsValue) };
            js_val.clone().dyn_into::<web_sys::HtmlCanvasElement>().ok()
        }
        _ => None,
    }
}

fn draw_frame(inner: &mut HostInner) {
    if !paint(inner) {
        return;
    }
    // Advance per-frame state (caret blink, spinners, tween engine,
    // momentum). Return value (`true` while anims in flight) doesn't
    // matter here — `rAF` keeps firing every frame regardless. The
    // host's redraw hook covers state changes that happen between
    // frames (signal flips during a pointer handler etc.).
    let _ = inner.host.tick();
}

/// Draw the current tree into the canvas and present it. `false` when no
/// frame was drawn (the surface was lost and is reconfigured for the next
/// one, or is unavailable now).
fn paint(inner: &mut HostInner) -> bool {
    // Reconfigure on Lost/Outdated; skip the frame on any other
    // non-Success outcome.
    let surface_tex = match inner.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(t)
        | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
        wgpu::CurrentSurfaceTexture::Outdated
        | wgpu::CurrentSurfaceTexture::Lost => {
            inner.surface.configure(&inner.device, &inner.config);
            return false;
        }
        wgpu::CurrentSurfaceTexture::Timeout
        | wgpu::CurrentSurfaceTexture::Occluded
        | wgpu::CurrentSurfaceTexture::Validation => return false,
    };
    let view = surface_tex
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    inner.renderer.render(
        &inner.host,
        &inner.device,
        &inner.queue,
        &view,
        inner.logical,
        (
            0.0,
            0.0,
            inner.config.width as f32,
            inner.config.height as f32,
        ),
    );
    inner.queue.present(surface_tex);
    true
}

// ---------------------------------------------------------------------------
// Pointer / wheel translation
// ---------------------------------------------------------------------------

/// Where the canvas sits in the viewport, in CSS px. Read on every
/// pointer event so we don't grow stale when the page reflows
/// (sidebar opens, ancestors resize, etc.).
fn canvas_to_logical(inner: &HostInner, client_x: f64, client_y: f64) -> (f32, f32) {
    let rect = inner.canvas.get_bounding_client_rect();
    let css_w = (rect.width() as f32).max(1.0);
    let css_h = (rect.height() as f32).max(1.0);
    let x = ((client_x - rect.left()) as f32) * inner.logical.0 / css_w;
    let y = ((client_y - rect.top()) as f32) * inner.logical.1 / css_h;
    (x, y)
}

/// DOM `MouseEvent.button` → `render_api::PointerButton`.
/// 0 = primary, 1 = middle, 2 = secondary, 3 = back, 4 = forward.
/// Touch and pen don't set `button` (default 0 = Primary).
fn pointer_button_from_dom(b: i16) -> PointerButton {
    match b {
        0 => PointerButton::Primary,
        1 => PointerButton::Middle,
        2 => PointerButton::Secondary,
        n if n >= 0 => PointerButton::Other(n as u16),
        _ => PointerButton::Primary,
    }
}

#[derive(Clone, Copy)]
enum PointerPhase {
    Down,
    Move,
    Up,
}

fn install_listeners(
    canvas: &web_sys::HtmlCanvasElement,
    inner: Rc<RefCell<HostInner>>,
) -> Vec<EventListener> {
    let target: web_sys::EventTarget = canvas.clone().into();
    // The canvas takes DOM focus so it hears keys (a press focuses it in
    // `pointer_listener`: its `preventDefault` stops the browser's own).
    let _ = canvas.set_attribute("tabindex", "0");
    let sink: web_sys::EventTarget = inner.borrow().text_sink.clone().into();
    let mut keys = Vec::new();
    for t in [&target, &sink] {
        keys.push(key_listener(t.clone(), "keydown", inner.clone(), true));
        keys.push(key_listener(t.clone(), "keyup", inner.clone(), false));
        keys.push(paste_listener(t.clone(), inner.clone()));
    }
    keys.extend(text_sink_listeners(sink, inner.clone()));
    let mut listeners = vec![
        pointer_listener(target.clone(), "pointerdown", inner.clone(), PointerPhase::Down),
        pointer_listener(target.clone(), "pointermove", inner.clone(), PointerPhase::Move),
        pointer_listener(target.clone(), "pointerup", inner.clone(), PointerPhase::Up),
        pointer_cancel_listener(target.clone(), inner.clone()),
        pointer_leave_listener(target.clone(), inner.clone()),
        file_drag_listener(target.clone(), "dragenter", inner.clone()),
        file_drag_listener(target.clone(), "dragover", inner.clone()),
        file_drag_listener(target.clone(), "dragleave", inner.clone()),
        file_drag_listener(target.clone(), "drop", inner.clone()),
        wheel_listener(target, inner),
    ];
    listeners.extend(keys);
    listeners
}

/// The hidden `<textarea>` for text input, beside the canvas. Fixed, 1×1,
/// transparent and never hit, so focusing it scrolls nothing;
/// [`sync_text_sink`] moves it to the focused field's caret so an input
/// method's candidate window opens there.
fn create_text_sink(canvas: &web_sys::HtmlCanvasElement) -> web_sys::HtmlTextAreaElement {
    let doc = canvas.owner_document().expect("a canvas in a document");
    let sink: web_sys::HtmlTextAreaElement = doc
        .create_element("textarea")
        .expect("create textarea")
        .unchecked_into();
    let _ = sink.set_attribute(
        "style",
        "position:fixed;left:0;top:0;width:1px;height:1px;margin:0;padding:0;border:0;opacity:0;\
         pointer-events:none;resize:none;overflow:hidden;white-space:pre;",
    );
    for (k, v) in [("autocomplete", "off"), ("autocorrect", "off"), ("autocapitalize", "off"), ("spellcheck", "false"), ("tabindex", "-1")] {
        let _ = sink.set_attribute(k, v);
    }
    let parent = canvas.parent_node().or_else(|| doc.body().map(Into::into));
    if let Some(parent) = parent {
        let _ = parent.append_child(&sink);
    }
    sink
}

/// Hand DOM focus between the canvas and the text sink to match what the
/// engine wants: the sink while it takes text (`Host::ime_wanted`), placed
/// at the caret (`Host::ime_cursor_area`) and asking for the focused
/// field's keyboard (`Host::focused_soft_keyboard`); the canvas otherwise,
/// if the sink had it. Focus elsewhere on the page is left alone.
fn sync_text_sink(inner: &HostInner) {
    let Some(doc) = inner.canvas.owner_document() else { return };
    let active = doc.active_element();
    let is = |el: &web_sys::Element| active.as_ref().is_some_and(|a| a == el);
    let sink: &web_sys::Element = inner.text_sink.as_ref();
    let canvas: &web_sys::Element = inner.canvas.as_ref();
    if inner.host.ime_wanted() {
        if let Some((x, y, _, h)) = inner.host.ime_cursor_area() {
            let rect = inner.canvas.get_bounding_client_rect();
            let sx = rect.width() as f32 / inner.logical.0.max(1.0);
            let sy = rect.height() as f32 / inner.logical.1.max(1.0);
            let style = inner.text_sink.style();
            let _ = style.set_property("left", &format!("{}px", rect.left() as f32 + x * sx));
            let _ = style.set_property("top", &format!("{}px", rect.top() as f32 + (y + h) * sy));
        }
        let keyboard = inner.host.focused_soft_keyboard().unwrap_or_default();
        if inner.sink_keyboard.get() != Some(keyboard) {
            for (name, value) in crate::sink_keyboard::sink_attrs(keyboard) {
                let _ = match value {
                    Some(v) => inner.text_sink.set_attribute(name, v),
                    None => inner.text_sink.remove_attribute(name),
                };
            }
            inner.sink_keyboard.set(Some(keyboard));
            // A browser reads the keyboard attributes when the element takes
            // focus. Focus moving from one drawn field to another keeps the
            // sink focused, so refocus it: on the DOM backend the next field
            // is another `<input>`, whose focus brings up its own keyboard.
            if is(sink) {
                let _ = inner.text_sink.blur();
                let _ = inner.text_sink.focus();
            }
        }
        if is(canvas) {
            let _ = inner.text_sink.focus();
        }
    } else if is(sink) {
        let _ = inner.canvas.focus();
    }
}

/// `keydown` / `keyup` on the canvas or the sink → `Host::key`. A key in an
/// input method's composition goes to the input method only (its result
/// comes through `compositionend`).
fn key_listener(target: web_sys::EventTarget, event: &'static str, inner: Rc<RefCell<HostInner>>, pressed: bool) -> EventListener {
    let closure: Closure<dyn FnMut(JsValue)> = Closure::new(move |jsv: JsValue| {
        let Ok(ev) = jsv.dyn_into::<web_sys::KeyboardEvent>() else { return };
        let Ok(mut inner) = inner.try_borrow_mut() else { return };
        let (key, code) = (ev.key(), ev.code());
        let dom = crate::keys::DomKey {
            key: &key,
            code: &code,
            shift: ev.shift_key(),
            ctrl: ev.ctrl_key(),
            alt: ev.alt_key(),
            meta: ev.meta_key(),
            repeat: ev.repeat(),
        };
        let composing = pressed && crate::keys::is_composing(ev.is_composing(), ev.key_code());
        if !crate::keys::keeps_default(&dom, composing) {
            ev.prevent_default();
        }
        if !composing {
            inner.host.key(&crate::keys::key_event(&dom, pressed));
        }
        sync_text_sink(&inner);
    });
    let _ = target.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref());
    EventListener { target, event, closure }
}

/// A paste on the canvas or the sink → `Host::paste_text` (the paste
/// shortcut's `keydown` keeps its default so this event fires).
fn paste_listener(target: web_sys::EventTarget, inner: Rc<RefCell<HostInner>>) -> EventListener {
    let closure: Closure<dyn FnMut(JsValue)> = Closure::new(move |jsv: JsValue| {
        let Ok(ev) = jsv.dyn_into::<web_sys::ClipboardEvent>() else { return };
        let text = ev.clipboard_data().and_then(|d| d.get_data("text").ok()).unwrap_or_default();
        ev.prevent_default();
        let Ok(mut inner) = inner.try_borrow_mut() else { return };
        inner.host.paste_text(&text);
        sync_text_sink(&inner);
    });
    let _ = target.add_event_listener_with_callback("paste", closure.as_ref().unchecked_ref());
    EventListener { target, event: "paste", closure }
}

/// The sink's input method and stray text: a composition step →
/// `Host::ime_preedit`, its end → `Host::ime_commit`; text that lands in
/// the sink outside a key the canvas handled (a phone's soft keyboard,
/// dictation, autocorrect) is committed the same way. The sink is emptied
/// after each, so it never holds text of its own.
fn text_sink_listeners(target: web_sys::EventTarget, inner: Rc<RefCell<HostInner>>) -> Vec<EventListener> {
    let on = |event: &'static str, f: Box<dyn Fn(&mut HostInner, JsValue)>| {
        let inner = inner.clone();
        let closure: Closure<dyn FnMut(JsValue)> = Closure::new(move |jsv: JsValue| {
            let Ok(mut inner) = inner.try_borrow_mut() else { return };
            f(&mut inner, jsv);
            sync_text_sink(&inner);
        });
        let _ = target.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref());
        EventListener { target: target.clone(), event, closure }
    };
    vec![
        on(
            "compositionupdate",
            Box::new(|inner, jsv| {
                let Ok(ev) = jsv.dyn_into::<web_sys::CompositionEvent>() else { return };
                inner.host.ime_preedit(&ev.data().unwrap_or_default(), None);
            }),
        ),
        on(
            "compositionend",
            Box::new(|inner, jsv| {
                let Ok(ev) = jsv.dyn_into::<web_sys::CompositionEvent>() else { return };
                inner.text_sink.set_value("");
                inner.host.ime_commit(&ev.data().unwrap_or_default());
            }),
        ),
        on(
            "input",
            Box::new(|inner, jsv| {
                let Ok(ev) = jsv.dyn_into::<web_sys::InputEvent>() else { return };
                if ev.is_composing() {
                    return;
                }
                let text = inner.text_sink.value();
                inner.text_sink.set_value("");
                if !text.is_empty() {
                    inner.host.ime_commit(&text);
                }
            }),
        ),
    ]
}

fn pointer_listener(
    target: web_sys::EventTarget,
    event: &'static str,
    inner: Rc<RefCell<HostInner>>,
    phase: PointerPhase,
) -> EventListener {
    let closure: Closure<dyn FnMut(JsValue)> = Closure::new(move |jsv: JsValue| {
        let Ok(ev) = jsv.dyn_into::<web_sys::PointerEvent>() else { return };
        // Stop text-selection / native drag from kicking in over
        // the canvas — the embedded app does its own gesture work.
        ev.prevent_default();
        let mut inner = match inner.try_borrow_mut() {
            Ok(g) => g,
            // Mid-frame the render loop holds the borrow. JS is
            // single-threaded so this normally never trips, but if
            // a rAF callback yields into another synchronous JS
            // callback it can. Skipping the event is the right
            // call — a missed pointermove costs nothing.
            Err(_) => return,
        };
        // Capture the pointer on `pointerdown` so subsequent
        // `pointermove` / `pointerup` events keep firing on the
        // canvas even when the pointer leaves it mid-drag. Without
        // this the browser routes off-canvas events to whatever
        // element the pointer is over, which in our case means the
        // host never sees `pointerup` — leaving a button stuck in
        // its press state, a slider locked to its drag, a scroll
        // gesture coasting indefinitely. Capture releases
        // automatically when the pointer is released (per the
        // Pointer Events spec, ImplicitRelease step), so there's
        // nothing to undo on `Up`.
        if matches!(phase, PointerPhase::Down) {
            let _ = inner.canvas.set_pointer_capture(ev.pointer_id());
            // The `preventDefault` above also stops the press focusing
            // the canvas; focus it here (the sink, if it has focus,
            // keeps it: `sync_text_sink` settles which after the press).
            let doc = inner.canvas.owner_document();
            let active = doc.and_then(|d| d.active_element());
            let ours = active.as_ref().is_some_and(|a| {
                a == AsRef::<web_sys::Element>::as_ref(&inner.canvas) || a == AsRef::<web_sys::Element>::as_ref(&inner.text_sink)
            });
            if !ours {
                let _ = inner.canvas.focus();
            }
        }
        let pos = canvas_to_logical(&inner, ev.client_x() as f64, ev.client_y() as f64);
        let pe = PointerEvent {
            id: crate::pointer_ids::engine_pointer_id(&ev.pointer_type(), ev.pointer_id()),
            button: pointer_button_from_dom(ev.button()),
            position: pos,
        };
        match phase {
            PointerPhase::Down => inner.host.pointer_down(pe),
            PointerPhase::Move => inner.host.pointer_move(pe),
            PointerPhase::Up => inner.host.pointer_up(pe),
        }
        if !matches!(phase, PointerPhase::Move) {
            sync_text_sink(&inner);
        }
    });
    let _ = target
        .add_event_listener_with_callback(event, closure.as_ref().unchecked_ref());
    EventListener {
        target,
        event,
        closure,
    }
}

/// A file drag from outside the page over the canvas → the host's
/// `on_file_drop` routing. `dragenter` / `dragover` ask the zone under the
/// pointer (`Host::file_drag_over`) and `preventDefault` when it accepts:
/// without it the browser refuses the drop and opens the file in the tab,
/// as backend-web's own `on_file_drop` does for an element. `dragleave` is
/// the drag leaving the canvas (it has no children to move between), and
/// `drop` hands over the files (`backend_web::dropped_files`). A drag that
/// carries no files (selected text, a link) is left to the browser.
fn file_drag_listener(target: web_sys::EventTarget, event: &'static str, inner: Rc<RefCell<HostInner>>) -> EventListener {
    let closure: Closure<dyn FnMut(JsValue)> = Closure::new(move |jsv: JsValue| {
        let Ok(ev) = jsv.dyn_into::<web_sys::DragEvent>() else { return };
        let Some(transfer) = ev.data_transfer() else { return };
        if !transfer.types().iter().any(|t| t.as_string().as_deref() == Some("Files")) {
            return;
        }
        let Ok(mut inner) = inner.try_borrow_mut() else { return };
        let at = canvas_to_logical(&inner, ev.client_x() as f64, ev.client_y() as f64);
        match event {
            "dragleave" => inner.host.file_drag_left(),
            "drop" => {
                ev.prevent_default();
                // HYBRID-BRIDGE: a dropped file crosses to web-glue, the
                // handle the file-picker SDK reads.
                let transfer: web_glue::dom::DataTransfer = web_glue::bridge::from_bindgen(transfer.as_ref());
                let files = backend_web::dropped_files(&transfer);
                inner.host.file_dropped(at, files);
            }
            _ => {
                if inner.host.file_drag_over(at) {
                    ev.prevent_default();
                }
            }
        }
    });
    let _ = target.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref());
    EventListener { target, event, closure }
}

/// The mouse left the canvas: nothing in the app is hovered. A pen or
/// finger leaving has no hover to end.
fn pointer_leave_listener(target: web_sys::EventTarget, inner: Rc<RefCell<HostInner>>) -> EventListener {
    let closure: Closure<dyn FnMut(JsValue)> = Closure::new(move |jsv: JsValue| {
        let Ok(ev) = jsv.dyn_into::<web_sys::PointerEvent>() else { return };
        if ev.pointer_type() != "mouse" {
            return;
        }
        let Ok(mut inner) = inner.try_borrow_mut() else { return };
        inner.host.pointer_left();
    });
    let _ = target.add_event_listener_with_callback("pointerleave", closure.as_ref().unchecked_ref());
    EventListener { target, event: "pointerleave", closure }
}

fn pointer_cancel_listener(
    target: web_sys::EventTarget,
    inner: Rc<RefCell<HostInner>>,
) -> EventListener {
    let closure: Closure<dyn FnMut(JsValue)> = Closure::new(move |_jsv: JsValue| {
        let Ok(mut inner) = inner.try_borrow_mut() else { return };
        // `pointercancel` has no meaningful position by the time
        // it fires — the spec confirms it, and `EventSink` takes
        // no event for that reason.
        inner.host.pointer_cancel();
    });
    let _ = target.add_event_listener_with_callback(
        "pointercancel",
        closure.as_ref().unchecked_ref(),
    );
    EventListener {
        target,
        event: "pointercancel",
        closure,
    }
}

fn wheel_listener(
    target: web_sys::EventTarget,
    inner: Rc<RefCell<HostInner>>,
) -> EventListener {
    let closure: Closure<dyn FnMut(JsValue)> = Closure::new(move |jsv: JsValue| {
        let Ok(ev) = jsv.dyn_into::<web_sys::WheelEvent>() else { return };
        // Prevent the surrounding page from scrolling when the user
        // wheels over the embedded canvas — the inner app's own
        // scroll views should consume the delta instead.
        ev.prevent_default();
        let Ok(mut inner) = inner.try_borrow_mut() else { return };
        let pos = canvas_to_logical(&inner, ev.client_x() as f64, ev.client_y() as f64);
        // A trackpad pinch reaches the page as a ctrl+wheel (so does a
        // mouse wheel with Ctrl held): a zoom for the views' `on_wheel`,
        // converted from the raw `deltaY` as the DOM backend converts it.
        // It never scrolls.
        if ev.ctrl_key() {
            let scale = runtime_shared::wheel::zoom_scale_from_wheel(ev.delta_y() as f32);
            inner.host.gesture(GestureEvent { position: pos, kind: GestureKind::Zoom { scale } });
            return;
        }
        // Units and sign: see `wheel_scroll_delta` (the browser's sign is
        // the engine's; lines and pages scale to px).
        let rect = inner.canvas.get_bounding_client_rect();
        let css_w = (rect.width() as f32).max(1.0);
        let css_h = (rect.height() as f32).max(1.0);
        let delta = crate::wheel::wheel_scroll_delta(
            (ev.delta_x(), ev.delta_y()),
            ev.delta_mode(),
            (css_w, css_h),
            (inner.logical.0 / css_w, inner.logical.1 / css_h),
        );
        // `WheelEvent` carries no gesture phase.
        inner.host.scroll(ScrollEvent { position: pos, delta, phase: ScrollPhase::Unknown });
    });
    let _ = target
        .add_event_listener_with_callback("wheel", closure.as_ref().unchecked_ref());
    EventListener {
        target,
        event: "wheel",
        closure,
    }
}
