//! Headless offscreen screenshot rendering.
//!
//! Renders a mounted UI tree to an offscreen wgpu texture (no window,
//! no swapchain) and reads the pixels back as RGBA / PNG. This is the
//! engine-side half of the "screenshot the app even when mocked" dev
//! tool: a [`Screenshotter`] owns a headless wgpu device + a [`Host`] +
//! a [`Renderer`], and the same wire receiver that drives a real client
//! can drive this `Host`'s backend (share its `Rc<RefCell<WgpuBackend>>`
//! via [`Screenshotter::backend`]).
//!
//! ## Why this matches the on-device output
//!
//! It runs the **same** wgpu `Renderer` and shaders the windowed host
//! uses — only the render target differs (an offscreen texture instead
//! of a swapchain surface). On a GPU-less server, [`Screenshotter::new`]
//! falls back to a software adapter (Mesa lavapipe / llvmpipe via
//! Vulkan, or DX-WARP); since it executes the identical shaders, the
//! software output matches the GPU output pixel-for-pixel — just
//! slower. There is no second rasterizer to keep in sync.
//!
//! ## Skin is intentionally minimal
//!
//! Views, text (bundled font, so it works with no system fonts),
//! buttons, images, gradients, borders, shadows, and animations render
//! exactly as on-device — that's the layout + content + style fidelity
//! a screenshot cares about, and it's skin-independent.
//!
//! The [`Painter`] "skin" is a **purely cosmetic** layer: it exists so
//! the *windowed* simulator can approximate a platform's look (device
//! bezel, status bar, the iOS-vs-Android styling of native widgets) for
//! a developer previewing e.g. an iOS app on Linux. The headless
//! screenshot path does not need that, so [`HeadlessSkin`] deliberately
//! draws no chrome and no-ops the native-widget hooks (toggle, slider,
//! text-input chrome, activity-indicator, keyboard, navigator header).
//! This is by design, not an unfinished TODO — don't reach for a
//! platform skin here unless a specific consumer actually wants the
//! cosmetic approximation baked into its screenshots.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use render_text::Buffer;
use runtime_shared::scheduling::{
    install_scheduler, is_scheduler_installed, ScheduleHandle, Scheduler,
};
use runtime_shared::ColorScheme;

use crate::keyboard::{KeySpec, LaidKey, LayoutMetrics};
use crate::painter::{NavigatorHeaderChrome, NavigatorHeaderHit, Painter};
use crate::pipeline::Instance as RectInstance;
use crate::text::StagedText;

// ---------------------------------------------------------------------------
// Headless scheduler — buffer microtasks so deferred builds run at a safe
// point, not inline.
// ---------------------------------------------------------------------------

thread_local! {
    /// Microtasks queued during a headless mount, drained by
    /// `newcore::start`'s call to `drain_buffered_microtasks` once the
    /// realize's backend borrow is released.
    static HEADLESS_MICROTASKS: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> =
        RefCell::new(VecDeque::new());
}

/// A **buffering** scheduler for headless rendering.
///
/// Why buffering and not synchronous: deferred builds — the virtualizer's
/// row fill, navigator slot/screen builds — are queued with
/// `schedule_microtask` from code running under `backend.borrow_mut()`.
/// The synchronous no-scheduler fallback would run that microtask
/// *immediately*, re-borrowing the same backend to build the child tree
/// and panicking with "RefCell already borrowed". Buffering instead defers
/// each microtask; `newcore::start` drains them via
/// `drain_buffered_microtasks` after realize completes and the borrow is
/// free, so those builds run safely and a one-shot capture renders the
/// settled tree.
///
/// `after_ms` / `after_animation_frame` / `raf_loop` are inert: a static
/// one-frame capture has no animation clock to drive, so deferring an
/// animation callback that never fires is correct (and avoids spinning a
/// raf loop that would never terminate). Apps that need post-mount async
/// state for their *first* paint should drive frames through the windowed
/// host instead.
struct HeadlessScheduler;

struct InertHandle;
impl ScheduleHandle for InertHandle {
    fn cancel(&mut self) {}
}

impl Scheduler for HeadlessScheduler {
    fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
        HEADLESS_MICROTASKS.with(|q| q.borrow_mut().push_back(f));
    }

    fn after_animation_frame(&self, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }

    fn after_ms(&self, _delay_ms: i32, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }

    fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }

    fn drain_buffered_microtasks(&self) {
        // Loop, not a single pass: a drained microtask (a slot builder)
        // commonly schedules further microtasks (nested components,
        // reactive scopes). Run until the queue is empty.
        loop {
            let next = HEADLESS_MICROTASKS.with(|q| q.borrow_mut().pop_front());
            match next {
                Some(f) => f(),
                None => break,
            }
        }
    }
}

/// Install the headless buffering scheduler unless a host already
/// installed one (e.g. the dev-server sidecar). Idempotent and safe to
/// call from every `Screenshotter` constructor.
fn ensure_headless_scheduler() {
    if !is_scheduler_installed() {
        install_scheduler(Box::new(HeadlessScheduler));
    }
}
use crate::{Host, Renderer, WgpuBackend};

/// Offscreen render target format. Non-sRGB on purpose: the windowed
/// host (`host-winit`) deliberately picks a non-sRGB swapchain so alpha
/// blending happens in raw sRGB numbers (matching CSS / UIView / iOS
/// CAGradientLayer behavior). Matching that here keeps headless
/// screenshots identical to what a user sees on the desktop preview.
/// The stored bytes are already sRGB-encoded, so they drop straight
/// into a (sRGB) PNG with no conversion.
const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A no-chrome [`Painter`] for headless rendering: zero safe-area
/// insets, no device bezel and no on-screen keyboard. Form widgets are the
/// engine's standard ones (the [`Painter`] defaults), as on the desktop
/// window. Views, text, buttons, images, gradients, borders, shadows and
/// animations render via the `Renderer` directly (not the painter).
pub struct HeadlessSkin;

impl Painter for HeadlessSkin {
    // Form widgets: the engine's standard widgets, so a capture shows
    // the same fields, toggles and sliders as the desktop window.

    fn paint_text_field<'a>(
        &self,
        paint: &crate::painter::TextFieldPaint<'a>,
        rects: &mut Vec<RectInstance>,
        texts: &mut Vec<StagedText<'a>>,
    ) {
        crate::widgets::standard::paint_text_field(paint, rects, texts);
    }

    // On-screen keyboard — never shown headlessly (no rows → the
    // layout engine produces nothing to paint).
    fn keyboard_rows(&self) -> Vec<Vec<KeySpec>> {
        Vec::new()
    }

    fn keyboard_layout_metrics(&self) -> LayoutMetrics {
        LayoutMetrics {
            key_gap: 0.0,
            row_gap: 0.0,
            side_margin: 0.0,
            vert_margin: 0.0,
        }
    }

    fn paint_keyboard<'a>(
        &self,
        _keyboard_rect: (f32, f32, f32, f32),
        _laid_keys: &[LaidKey],
        _pressed_label: Option<&'static str>,
        _glyphs: &'a HashMap<&'static str, Buffer>,
        _rects: &mut Vec<RectInstance>,
        _texts: &mut Vec<StagedText<'a>>,
    ) {
    }

    // Navigator header — stubbed. The screen body still renders; only
    // the skin-drawn title bar is absent.
    fn paint_navigator_header<'a, 'b>(
        &self,
        _rect: (f32, f32, f32, f32),
        _chrome: NavigatorHeaderChrome<'a, 'b>,
        _rects: &mut Vec<RectInstance>,
        _texts: &mut Vec<StagedText<'a>>,
        _hit_regions: &mut Vec<NavigatorHeaderHit>,
    ) {
    }
}

/// Owns a headless wgpu device + a [`Host`] + a [`Renderer`], and
/// produces RGBA / PNG screenshots of whatever is mounted on the host.
pub struct Screenshotter {
    surface: Offscreen,
    host: Host,
    width: u32,
    height: u32,
    /// Physical pixels per logical pixel. The tree lays out at
    /// `width / scale` × `height / scale` and draws into the full
    /// physical target, as a window on a Retina display does.
    scale: f32,
    /// `true` if we're running on a software (fallback) adapter rather
    /// than real hardware. Output is identical; this is informational
    /// (e.g. to log slower capture on CI).
    pub software: bool,
}

/// Offscreen render resources independent of the live host. A Robot worker
/// can run input and layout without acquiring a device until the first shot.
pub struct Offscreen {
    // `instance` / `adapter` held so the device stays valid.
    _instance: wgpu::Instance,
    _adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    pub software: bool,
}

impl Offscreen {
    pub fn new() -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: Default::default(),
            backend_options: wgpu::BackendOptions::default(),
            display: None,
        });

        // No surface to be compatible with — this is the whole point of
        // headless. Try hardware first, then a software fallback.
        let (adapter, software) =
            match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::default(),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
                compatible_surface: None,
            })) {
                Ok(a) => (a, false),
                Err(_) => {
                    let a = pollster::block_on(instance.request_adapter(
                        &wgpu::RequestAdapterOptions {
                            power_preference: wgpu::PowerPreference::default(),
                            force_fallback_adapter: true,
                            apply_limit_buckets: false,
                            compatible_surface: None,
                        },
                    ))
                    .map_err(|e| {
                        format!(
                            "no GPU and no software fallback adapter for headless render: {e}. \
                         On a Linux server install Mesa lavapipe (`libgl1-mesa-dri` / \
                         `mesa-vulkan-drivers`)."
                        )
                    })?;
                    (a, true)
                }
            };

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("idealyst-headless-device"),
            required_features: wgpu::Features::empty(),
            required_limits: crate::device_limits(&adapter.limits()),
            memory_hints: wgpu::MemoryHints::default(),
            experimental_features: wgpu::ExperimentalFeatures::default(),
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| format!("request_device failed for headless render: {e}"))?;

        let software = software || adapter.get_info().device_type == wgpu::DeviceType::Cpu;
        let renderer = Renderer::new(&device, &queue, TARGET_FORMAT);
        Ok(Self { _instance: instance, _adapter: adapter, device, queue, renderer, software })
    }

    fn rgba(&mut self, host: &Host, logical: (f32, f32), size: (u32, u32)) -> Vec<u8> {
        crate::capture::render_rgba(
            &mut self.renderer, host, &self.device, &self.queue, TARGET_FORMAT, logical, size,
        )
    }

    /// Capture a live host at one physical pixel per logical pixel.
    pub fn png(&mut self, host: &Host, width: u32, height: u32) -> Result<Vec<u8>, String> {
        let rgba = self.rgba(host, (width as f32, height as f32), (width, height));
        crate::capture::encode_png(rgba, width, height)
    }
}

impl Screenshotter {
    /// Build a headless renderer sized `width` × `height` (physical
    /// pixels). Prefers a hardware adapter; on a GPU-less host it
    /// retries with a software fallback adapter (lavapipe / WARP).
    /// Returns an error string if no adapter at all is available or the
    /// device request fails.
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        Self::with_color_scheme(width, height, ColorScheme::Light)
    }

    /// As [`Self::new`] but lets the caller pick the color scheme the
    /// backend reports to the app (affects `@media`-style theme reads).
    /// Uses the no-chrome [`HeadlessSkin`] (which reports `Custom("")`);
    /// for a capture that reports a real host-OS platform — so the app
    /// takes its native-desktop branch — use
    /// [`Self::with_color_scheme_and_skin`] with a
    /// [`crate::NativeSkin`].
    pub fn with_color_scheme(
        width: u32,
        height: u32,
        color_scheme: ColorScheme,
    ) -> Result<Self, String> {
        Self::with_color_scheme_and_skin(width, height, color_scheme, Rc::new(HeadlessSkin))
    }

    /// As [`Self::with_color_scheme`] but lets the caller supply the
    /// [`Painter`] skin. The skin's [`Painter::platform`] read-out is what
    /// author code sees via `runtime_shared::platform()`, so passing a
    /// [`crate::NativeSkin`] built for a desktop OS makes the capture
    /// exercise the app's native-desktop layout (e.g. idea-ui-docs's
    /// pinned-sidebar branch under `Platform::MacOs`) rather than the
    /// mobile branch `HeadlessSkin`'s empty identity would select.
    pub fn with_color_scheme_and_skin(
        width: u32,
        height: u32,
        color_scheme: ColorScheme,
        skin: Rc<dyn Painter>,
    ) -> Result<Self, String> {
        // Navigator/lazy-chrome SDKs defer builds via `schedule_microtask`;
        // a buffering scheduler keeps those off the borrowed walk stack so
        // `mount` can drain them safely. See `HeadlessScheduler`.
        ensure_headless_scheduler();
        let width = width.max(1);
        let height = height.max(1);

        let surface = Offscreen::new()?;
        let software = surface.software;
        let mut host = Host::new(skin, color_scheme);
        host.set_viewport(width as f32, height as f32);

        Ok(Self {
            surface,
            host,
            width,
            height,
            scale: 1.0,
            software,
        })
    }

    /// Render at `scale` physical pixels per logical pixel (2.0 for a
    /// Retina display): the capture stays `width` × `height` physical
    /// pixels and the tree lays out at that size divided by `scale`.
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale.max(f32::MIN_POSITIVE);
        let (lw, lh) = self.logical_size();
        self.host.set_viewport(lw, lh);
    }

    fn logical_size(&self) -> (f32, f32) {
        (self.width as f32 / self.scale, self.height as f32 / self.scale)
    }

    /// The backend the host renders. Share this `Rc` into a
    /// `dev_client::WireBackend::new_with_shared(...)` so a wire command
    /// stream replays into the very tree this screenshotter rasterizes.
    pub fn backend(&self) -> Rc<RefCell<WgpuBackend>> {
        self.host.backend().clone()
    }

    // Mounting is `crate::newcore::start(shot.backend(), register, build)`
    // — the same call the windowed hosts and `newcore-gpu-smoke`'s
    // headless mode make. There is deliberately no `Screenshotter::mount`
    // wrapper: the viewport is already set from `width`/`height` at
    // construction, so a wrapper would only hide which world owns the
    // returned app (the caller must keep it alive across the capture).

    /// Queue submits the last captured frame made: one for the frame,
    /// plus one before it when a `Graphics` node drew offscreen.
    pub fn last_frame_submits(&self) -> u32 {
        self.surface.renderer.last_frame_submits
    }

    /// Offscreen targets the renderer holds for `Graphics` nodes: one per
    /// mounted node that has drawn, none left behind by a released one.
    pub fn graphics_targets(&self) -> usize {
        self.surface.renderer.graphics_cache_len()
    }

    /// Current target size in physical pixels.
    /// The host, to drive input (scroll, pointer, keys) between captures.
    pub fn host_mut(&mut self) -> &mut Host {
        &mut self.host
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Render the current tree to an offscreen texture and read the
    /// pixels back as tightly-packed RGBA8 (`width * height * 4`
    /// bytes, row-major, no padding).
    pub fn capture_rgba(&mut self) -> Vec<u8> {
        // The tree lays out at the logical size and draws into the full
        // physical capture rect.
        let logical = self.logical_size();
        self.host.set_viewport(logical.0, logical.1);
        self.surface.rgba(&self.host, logical, (self.width, self.height))
    }

    /// Run one frame's per-frame work (`Host::tick`) without drawing:
    /// animations, and input queued for the host (the Robot's
    /// `tap_native`). Returns whether another frame is wanted.
    pub fn tick(&mut self) -> bool {
        self.host.tick()
    }

    /// Render the current tree and encode it as PNG bytes.
    pub fn capture_png(&mut self) -> Result<Vec<u8>, String> {
        let rgba = self.capture_rgba();
        crate::capture::encode_png(rgba, self.width, self.height)
    }
}

/// One-shot convenience: build a headless renderer, mount `app`, and
/// return PNG bytes. For repeated captures (e.g. after reactive
/// updates) construct a [`Screenshotter`] and call `capture_png`
/// multiple times instead.
pub fn mount_and_capture_png<F>(width: u32, height: u32, app: F) -> Result<Vec<u8>, String>
where
    F: FnOnce() -> runtime_scene::Element,
{
    let mut shot = Screenshotter::new(width, height)?;
    // `_app` must outlive the capture — dropping it unmounts the tree.
    let _app = crate::newcore::start(shot.backend(), |_| {}, app);
    shot.capture_png()
}
