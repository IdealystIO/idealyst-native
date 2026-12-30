//! Third-party SVG renderer SDK for the idealyst framework.
//!
//! Provides an `Svg` primitive rendered from SVG markup. The mechanism
//! differs per platform but the output converges (CLAUDE.md §7):
//!
//! - **Web (wasm32)** — a stable wrapper `<div>` (inline
//!   `display: inline-block; line-height: 0`) whose children are the
//!   markup, parsed as `innerHTML` would parse it, so the browser's own
//!   spec-compliant vector renderer draws it. Script can't run from it:
//!   the markup is stripped of `<script>`, `<foreignObject>`, HTML
//!   elements, `on…` attributes and script URLs first (see "Markup on
//!   web" below). Reactive markup rides a world effect with a last-markup
//!   dedup (rewriting identical markup tears down browser animation
//!   state), and `on_load` fires after each assignment.
//! - **iOS / macOS / Android** — `usvg` parses to a normalized tree and
//!   the walker in [`tree_walker`](crate) emits *native vector
//!   primitives*: Core Graphics (`CGPath` + `CGContext`, one painter
//!   shared by iOS and macOS, `src/cg.rs`) from a `UIView` / flipped
//!   `NSView` `drawRect:`, and `android.graphics.Path` + `Canvas`
//!   recorded into a `Picture` on Android. No rasterization step outside
//!   a filter's blurred layers — the view's `drawRect:` /
//!   `PictureDrawable.draw(canvas)` re-runs at the layout-time pixel
//!   resolution, so the output stays crisp at any scale, on a backing
//!   scale change, and through transform animations.
//! - **Linux** — resvg rasterizes into a `gtk::Picture` texture.
//! - **Windows, and the GPU backend (`render-wgpu`, with the `gpu`
//!   feature)** — one `image()` node whose `src` is the markup as a
//!   `data:image/svg+xml,` URI: the backend's own SVG image path
//!   (resvg, re-rasterized at the displayed size and pixel scale; see
//!   `src/image_leaf.rs` and `src/gpu.rs` for why). SVG `<text>` is not
//!   drawn on Windows (its image decoder carries no fonts).
//! - **Every other host (SSR, terminal, host-mock, and the GPU backend
//!   without the `gpu` feature)** — the frozen External-placeholder
//!   degradation path
//!   ([`ExternalOps::create_external`]): children + author style + ref
//!   fill + `release_external` teardown still flow, but nothing is
//!   painted.
//!
//! [`register`] is the boot registration seam and picks the right
//! handler. On non-wasm targets it type-dispatches ONCE at registration
//! (the toolbar SDK's pattern), because a cfg split alone cannot tell an
//! iOS app build from an SSG build that happens to run on the same host
//! OS.
//!
//! # Author callbacks need no explicit flush
//!
//! `on_load` / `on_error` fire from INSIDE the world effect that
//! re-reads the markup — on every platform, web and native alike. That
//! body already runs within a flush, so an author signal write there
//! stages into the same logical update and no backend
//! `newcore::schedule_flush()` call is needed. The rule that DOES apply
//! (see each backend's `newcore.rs` module docs) is for glue that fires
//! author code from a platform event source outside the framework's
//! dispatch sites; this SDK has none.
//!
//! # Scope
//!
//! - Paths + fills (solid, linear gradient, radial gradient)
//! - Paths + strokes (width, linecap, linejoin, miter limit, dash array)
//! - Per-element opacity and fill-rule
//! - Nested groups (transforms compose through `Path::abs_transform`,
//!   which usvg pre-resolves)
//! - Reactive inline SVG markup. URL sources can be wrapped by author
//!   code (fetch bytes via the standard `image` pipeline, pass the
//!   markup string here).
//!
//! On iOS / macOS / Android the walker also covers group opacity, clipPaths,
//! masks and embedded raster / nested-SVG `<image>`s (see
//! `src/tree_walker.rs` for the `SvgPainter` trait that bridges to native
//! primitives), and filters built from `feGaussianBlur`, `feOffset`,
//! `feMerge`, `feFlood`, `feComposite` (`in` / `over`) and `feDropShadow`
//! — a glow (a blurred copy merged under the source) or a drop shadow
//! draws as resvg draws it. A filter using any other primitive (color
//! matrices, morphology, lighting, turbulence, `feBlend`, …), a primitive
//! subregion, or more than one filter on an element renders the filtered
//! group's children unfiltered; `src/filter.rs` has the exact rules.
//! Web, Linux, Windows and the GPU backend draw every filter (the
//! browser, resvg).
//!
//! # Markup on web
//!
//! Markup is often data (an uploaded avatar, a generated chart), so the
//! web leg never runs anything in it, as the native renderers don't. It
//! keeps the SVG and drops, before anything loads:
//! - any element outside the SVG namespace, such as an HTML `<img>`,
//!   `<iframe>` or `<style>` beside the `<svg>`, with its contents;
//! - `<script>` and `<foreignObject>`, with their contents;
//! - an `<animate>` or `<set>` that targets `href` or an `on…` attribute;
//! - every `on…` attribute;
//! - an `href` other than a relative or fragment URL or `http(s)`. A link
//!   may also be `mailto:`, `tel:` or `sms:`, and an `<image>` or
//!   `<feImage>` a `data:image/…` URL.
//!
//! The SVG's own `<style>` stays. Its rules apply to the whole page, as
//! any inline SVG's do.
//!
//! # Usage
//!
//! ```ignore
//! // App bootstrap — `register` IS the seam:
//! backend_web::newcore::start_in("#app", svg::register, app);
//!
//! // Inside a `ui!` block. `Svg` interpolates as an expression — the
//! // macro only knows the closed first-party set, so third-party
//! // primitives come in via `{ ... }` interpolation.
//! let markup = signal(LOGO_SVG.to_string());
//! let r: Ref<SvgHandle> = Ref::new();
//! ui! {
//!     view {
//!         { svg::Svg(SvgProps {
//!             markup: svg::markup(move || markup.get()),
//!             on_load: Some(Rc::new(|| log::info!("svg parsed"))),
//!             ..Default::default()
//!         }).bind(r.clone()) }
//!     }
//! }
//! // Read intrinsic dimensions from the parsed SVG:
//! let size = r.with(|h| h.intrinsic_size());
//! ```
#![deny(missing_docs)]

// Shared wasm32 helpers (pure DOM introspection, no framework types).
#[cfg(target_arch = "wasm32")]
pub(crate) mod web_util;

#[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
mod android;
#[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
mod ios;
#[cfg(all(target_os = "macos", not(target_arch = "wasm32")))]
mod macos;
// The Core Graphics painter iOS and macOS share.
#[cfg(all(any(target_os = "ios", target_os = "macos"), not(target_arch = "wasm32")))]
pub(crate) mod cg;
// The image-node leaf Windows and the GPU backend share.
#[cfg(all(
    any(feature = "gpu", target_os = "windows"),
    not(target_arch = "wasm32")
))]
pub(crate) mod image_leaf;
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
mod gpu;
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
mod linux;
#[cfg(all(target_os = "windows", not(target_arch = "wasm32")))]
mod windows;

// The walker translates a parsed `usvg::Tree` into trait-driven calls
// against per-backend native vector primitives. The Core Graphics (iOS,
// macOS) and Android painters consume it; host tests run it on a
// recording painter.
#[cfg(all(
    any(test, target_os = "ios", target_os = "macos", target_os = "android"),
    not(target_arch = "wasm32")
))]
#[cfg_attr(
    not(any(target_os = "ios", target_os = "macos", target_os = "android")),
    allow(dead_code)
)]
pub(crate) mod tree_walker;
// Filter planning + the pixel work for blurred layers, beside the walker
// that drives them.
#[cfg(all(
    any(test, target_os = "ios", target_os = "macos", target_os = "android"),
    not(target_arch = "wasm32")
))]
#[cfg_attr(
    not(any(target_os = "ios", target_os = "macos", target_os = "android")),
    allow(dead_code)
)]
pub(crate) mod filter;

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::Ref;
use runtime_scene::{item, Element, Host, MountCx, Registry};
use runtime_vocabulary::caps::ExternalOps;
use runtime_vocabulary::glue::IntoElement;
use runtime_vocabulary::style_attach::{
    attach_style, on_teardown, IntoStyleProp, StyleProp, StyleServices,
};

// ============================================================================
// Public API surface
// ============================================================================

/// Author-supplied props for an `Svg` instance. Carried inside the scene
/// item payload and read back by the registered handler.
///
/// `markup` is reactive: the handler subscribes via a world effect and
/// re-renders whenever signals captured by the closure change.
pub struct SvgProps {
    /// Initial + reactive SVG markup. Use [`markup`] to coerce `&str`,
    /// `String`, or `Fn() -> String` into this closure shape.
    pub markup: Box<dyn Fn() -> String>,
    /// Fires after every successful render (once per markup write on
    /// web). `Rc` (not `Box`) because the handler owns
    /// the props via `Rc<SvgProps>` and clones the callback into effect
    /// bodies.
    pub on_load: Option<Rc<dyn Fn()>>,
    /// Fires when the markup fails to parse. Not observable on web
    /// (browsers accept malformed SVG and render partial trees), so no
    /// callback fires there; everywhere else it carries usvg's parse
    /// error.
    pub on_error: Option<Rc<dyn Fn(String)>>,
}

impl Default for SvgProps {
    fn default() -> Self {
        Self {
            markup: Box::new(String::new),
            on_load: None,
            on_error: None,
        }
    }
}

/// Coerce `&str`, `String`, or `Fn() -> String` into the closure
/// shape [`SvgProps::markup`] expects.
pub fn markup<U: IntoSvgMarkup>(u: U) -> Box<dyn Fn() -> String> {
    u.into_svg_markup()
}

/// Coercion target for [`markup`]. Implemented for `&str`, `String`,
/// and any `Fn() -> String`.
pub trait IntoSvgMarkup {
    /// Box the receiver into the `Fn() -> String` closure that
    /// [`SvgProps::markup`] stores.
    fn into_svg_markup(self) -> Box<dyn Fn() -> String>;
}

impl IntoSvgMarkup for &str {
    fn into_svg_markup(self) -> Box<dyn Fn() -> String> {
        let s = self.to_string();
        Box::new(move || s.clone())
    }
}

impl IntoSvgMarkup for String {
    fn into_svg_markup(self) -> Box<dyn Fn() -> String> {
        Box::new(move || self.clone())
    }
}

impl<F> IntoSvgMarkup for F
where
    F: Fn() -> String + 'static,
{
    fn into_svg_markup(self) -> Box<dyn Fn() -> String> {
        Box::new(self)
    }
}

// ============================================================================
// Handle + ops trait
// ============================================================================

/// Typed handle to a mounted `Svg`. Filled at mount time when the
/// author chained [`SvgBind::bind`]; user code receives the handle
/// through `Ref::with`.
#[derive(Clone)]
pub struct SvgHandle {
    node: Rc<dyn Any>,
    ops: &'static dyn SvgOps,
}

/// Pointer identity on the NODE — a `SvgHandle` names one mounted `Svg`, so
/// clones of it are equal and handles onto two different `Svg`s never are.
/// Exactly the shape (and reasoning) of `form::FormHandle`'s impl.
///
/// `node` is a type-erased native element behind `Rc<dyn Any>`: the address
/// is all there is to compare, and it is the right thing to compare. `ops`
/// is excluded deliberately — it is the backend's single `&'static` vtable,
/// identical for every handle on a target, so it says nothing about WHICH
/// `Svg` this is.
///
/// Needed because `Signal<T>` is bounded on `T: PartialEq` at creation and
/// `get`, not just on the guarded `set`; an author stashing the bound handle
/// in state cannot add the impl themselves (orphan rule).
impl PartialEq for SvgHandle {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.node, &other.node)
    }
}

impl Eq for SvgHandle {}

impl SvgHandle {
    /// Wrap a type-erased native node + backend ops into a handle.
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn SvgOps) -> Self {
        Self { node, ops }
    }

    /// The SVG's natural pixel dimensions, as declared by its viewBox
    /// (or `width`/`height` attributes if no viewBox is present).
    /// Returns `None` until the first successful render.
    pub fn intrinsic_size(&self) -> Option<(f32, f32)> {
        let size = self.ops.intrinsic_size(&*self.node);
        // `OPS` is the target's native leaf; an app on the GPU backend binds
        // the same handle to a GPU node.
        #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
        if size.is_none() {
            return crate::gpu::OPS.intrinsic_size(&*self.node);
        }
        size
    }
}

/// Imperative-ops dispatch. The active target's `OPS` static supplies
/// the impl, which downcasts `node` to its concrete native type.
pub trait SvgOps: Sync {
    /// The SVG's natural `(width, height)` in pixels once parsed, or
    /// `None` before the first successful render.
    fn intrinsic_size(&self, _node: &dyn Any) -> Option<(f32, f32)> {
        None
    }
}

/// Fallback ops used on targets with no `Svg` renderer (the
/// placeholder posture).
pub struct UnsupportedOps;
impl SvgOps for UnsupportedOps {}

#[cfg(target_arch = "wasm32")]
static OPS: &dyn SvgOps = web_leg::OPS;
#[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
static OPS: &dyn SvgOps = crate::ios::OPS;
#[cfg(all(target_os = "macos", not(target_arch = "wasm32")))]
static OPS: &dyn SvgOps = crate::macos::OPS;
#[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
static OPS: &dyn SvgOps = crate::android::OPS;
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
static OPS: &dyn SvgOps = crate::linux::OPS;
#[cfg(all(target_os = "windows", not(target_arch = "wasm32")))]
static OPS: &dyn SvgOps = crate::windows::OPS;
#[cfg(not(any(
    target_arch = "wasm32",
    target_os = "ios",
    target_os = "macos",
    target_os = "android",
    target_os = "linux",
    target_os = "windows"
)))]
static OPS: &dyn SvgOps = &UnsupportedOps;

// ============================================================================
// Payload + builder — `.with_style(…)` / `.bind(…)` then element
// coercion.
// ============================================================================

/// Scene payload for the `Svg` item. Single-take slots (the vocabulary
/// `PrimCell` discipline, inlined): the scene hands the handler a
/// shared `&Rc<Self>`, but the style/ref-fill must move at mount.
struct SvgPrim {
    props: Rc<SvgProps>,
    style: RefCell<Option<StyleProp>>,
    ref_fill: RefCell<Option<Box<dyn FnOnce(Rc<dyn Any>)>>>,
}

/// Author-side builder returned by [`Svg`].
pub struct SvgBound {
    props: Rc<SvgProps>,
    style: Option<StyleProp>,
    ref_fill: Option<Box<dyn FnOnce(Rc<dyn Any>)>>,
}

/// Build an `Svg` primitive.
///
/// PascalCase intentionally — it matches the visual cadence of the
/// first-party primitives inside a `ui!` block. Interpolate as
/// `{ svg::Svg(SvgProps { .. }) }`.
#[allow(non_snake_case)]
pub fn Svg(props: SvgProps) -> SvgBound {
    SvgBound {
        props: Rc::new(props),
        style: None,
        ref_fill: None,
    }
}

impl SvgBound {
    /// Attach the author style — lands on the outer node (the wrapper
    /// `<div>` on web, the native view elsewhere).
    pub fn with_style(mut self, style: impl IntoStyleProp) -> Self {
        self.style = Some(style.into_style_prop());
        self
    }
}

/// Adds `.bind(r)`. Bring it into scope (`use svg::prelude::*`) to
/// chain the bind on the value [`Svg`] returns.
pub trait SvgBind {
    /// Bind a `Ref<SvgHandle>` for imperative access. At mount time the
    /// handler wraps the native node in an `SvgHandle` using the active
    /// target's ops and fills the ref.
    fn bind(self, r: Ref<SvgHandle>) -> Self;
}

impl SvgBind for SvgBound {
    fn bind(mut self, r: Ref<SvgHandle>) -> Self {
        self.ref_fill = Some(Box::new(move |node_any| {
            runtime_vocabulary::glue::fill_ref_while_mounted(r, SvgHandle::new(node_any, OPS));
        }));
        self
    }
}

impl IntoElement for SvgBound {
    fn into_element(self) -> Element {
        item(
            SvgPrim {
                props: self.props,
                style: RefCell::new(self.style),
                ref_fill: RefCell::new(self.ref_fill),
            },
            Vec::new(),
        )
    }
}

/// Element coercion for bare `{ … }` interpolation sites.
impl From<SvgBound> for Element {
    fn from(b: SvgBound) -> Element {
        b.into_element()
    }
}

/// One-stop import: the constructor, props struct, handle type, the
/// `.bind(...)` extension trait, and the `markup(...)` coercion
/// helper.
pub mod prelude {
    pub use super::{markup, Svg, SvgBind, SvgHandle, SvgProps};
}

// ============================================================================
// Handlers + registration seam
// ============================================================================

/// Shared mount tail after node creation: (svg has no children) →
/// author style → ref fill (type-erased node clone) → scope-tied
/// `release_external` teardown.
fn finish_mount<H>(backend: &Rc<RefCell<H>>, node: &H::Node, prim: &SvgPrim)
where
    H: ExternalOps + StyleServices,
{
    if let Some(style) = prim.style.borrow_mut().take() {
        attach_style(backend, node, style);
    }
    if let Some(fill) = prim.ref_fill.borrow_mut().take() {
        let any_node: Rc<dyn Any> = Rc::new(node.clone());
        fill(any_node);
    }
    let backend = backend.clone();
    let node = node.clone();
    on_teardown(move || {
        backend.borrow_mut().release_external(&node);
    });
}

/// Placeholder handler for hosts with no real svg renderer — the frozen
/// External degradation path (each backend's "not supported" box; SSR
/// renders a bare `<div>`).
fn mount_placeholder<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<SvgPrim>,
    _children: Vec<Element>,
) -> H::Node
where
    H: ExternalOps + StyleServices,
{
    let backend = cx.backend().clone();
    let payload: Rc<dyn Any> = prim.props.clone();
    let node = backend.borrow_mut().create_external(
        std::any::TypeId::of::<SvgProps>(),
        std::any::type_name::<SvgProps>(),
        &payload,
        &runtime_shared::accessibility::AccessibilityProps::default(),
    );
    finish_mount(&backend, &node, prim);
    node
}

/// Served-document handler (SSR/SSG, `HostOutput::Document`): the empty
/// host `<div>` the hydrating web leg adopts, with the attributes it sets.
/// It holds no markup: the cursor walks into an adopted node's children,
/// and the web leg writes the markup itself (`web_util::set_svg_markup`),
/// outside the backend, so server-rendered children would put the cursor out of step
/// with every later sibling. The image appears when the bundle runs.
fn mount_svg_document<H>(cx: &mut MountCx<'_, H>, prim: &Rc<SvgPrim>, _children: Vec<Element>) -> H::Node
where
    H: ExternalOps + StyleServices,
{
    let backend = cx.backend().clone();
    let node = backend.borrow_mut().create_element("div");
    {
        let b = backend.borrow();
        b.attach_html_attribute(&node, "data-external-kind", "svg::SvgProps");
        b.attach_html_style(&node, "display", "inline-block");
        b.attach_html_style(&node, "line-height", "0");
    }
    finish_mount(&backend, &node, prim);
    node
}

/// iOS mount handler — `Registry<IosBackend>`-concrete (the UIKit view
/// subclass + `usvg` walk have no caps-trait expression). Wraps the
/// native builder in `ios.rs` and runs the standard mount tail.
#[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
fn mount_svg_ios(
    cx: &mut MountCx<'_, backend_ios::IosBackend>,
    prim: &Rc<SvgPrim>,
    _children: Vec<Element>,
) -> backend_ios::IosNode {
    let backend = cx.backend().clone();
    let node = crate::ios::build_svg(&prim.props, &backend);
    finish_mount(&backend, &node, prim);
    node
}

/// macOS mount handler — `Registry<MacosBackend>`-concrete: the flipped
/// `NSView` in `macos.rs` painting through the Core Graphics painter iOS
/// uses.
#[cfg(all(target_os = "macos", not(target_arch = "wasm32")))]
fn mount_svg_macos(
    cx: &mut MountCx<'_, backend_macos::MacosBackend>,
    prim: &Rc<SvgPrim>,
    _children: Vec<Element>,
) -> backend_macos::MacosNode {
    let backend = cx.backend().clone();
    let node = crate::macos::build_svg(&prim.props, &backend);
    finish_mount(&backend, &node, prim);
    node
}

/// GPU backend mount handler — `Registry<WgpuBackend>`-concrete, behind the
/// `gpu` feature: an image node fed the markup (see `gpu.rs`).
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
fn mount_svg_gpu(
    cx: &mut MountCx<'_, render_wgpu::WgpuBackend>,
    prim: &Rc<SvgPrim>,
    _children: Vec<Element>,
) -> render_wgpu::WgpuNode {
    let backend = cx.backend().clone();
    let node = crate::gpu::build(&prim.props, &backend);
    finish_mount(&backend, &node, prim);
    node
}

/// Linux (GTK4) mount handler — `Registry<LinuxBackend>`-concrete.
///
/// Unlike iOS/Android (which walk `usvg` into native vector primitives),
/// the GTK leaf rasterizes with resvg + tiny-skia into a `gdk::MemoryTexture`
/// shown by a `gtk::Picture` — see `linux.rs` for why the walker doesn't fit
/// GTK's immediate-mode snapshot API.
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
fn mount_svg_linux(
    cx: &mut MountCx<'_, backend_linux::LinuxBackend>,
    prim: &Rc<SvgPrim>,
    _children: Vec<Element>,
) -> backend_linux::LinuxNode {
    let backend = cx.backend().clone();
    let node = crate::linux::build(&prim.props, &mut backend.borrow_mut());
    finish_mount(&backend, &node, prim);
    node
}

/// Windows mount handler — `Registry<WindowsBackend>`-concrete: an image
/// node fed the markup as an SVG `data:` URI (see `windows.rs`).
#[cfg(all(target_os = "windows", not(target_arch = "wasm32")))]
fn mount_svg_windows(
    cx: &mut MountCx<'_, backend_windows::WindowsBackend>,
    prim: &Rc<SvgPrim>,
    _children: Vec<Element>,
) -> backend_windows::WindowsNode {
    let backend = cx.backend().clone();
    let node = crate::windows::build(&prim.props, &backend);
    finish_mount(&backend, &node, prim);
    node
}

/// Android mount handler — `Registry<AndroidBackend>`-concrete.
#[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
fn mount_svg_android(
    cx: &mut MountCx<'_, backend_android::AndroidBackend>,
    prim: &Rc<SvgPrim>,
    _children: Vec<Element>,
) -> jni::objects::GlobalRef {
    let backend = cx.backend().clone();
    let node = crate::android::build_svg(&prim.props, &mut backend.borrow_mut());
    finish_mount(&backend, &node, prim);
    node
}

/// Register the svg payload handler on a scene registry. Pass this as
/// the boot registration seam (the `register` argument of
/// `backend_web::newcore::start_in` / `backend_ssr::newcore::
/// render_path_with` / a native host's `run_with`).
///
/// The platform dispatch happens ONCE here, by registry type: each
/// concrete native registry (iOS, macOS, Android, Linux, Windows, and the
/// GPU backend with the `gpu` feature) gets its real handler, and every
/// other host gets the External placeholder. A cfg split alone could not
/// express that — `target_os = "macos"` is also true for a host-side SSR
/// render, or a GPU-backend app, built for macOS.
///
/// Generic on every target, web included (the DOM markup handler is
/// picked by downcasting to `Registry<WebBackend>`), so an app's one
/// generic `register_scene_extensions<H>` hook can call it on any host.
pub fn register<H>(registry: &mut Registry<H>)
where
    H: ExternalOps + StyleServices + 'static,
{
    #[cfg(target_arch = "wasm32")]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_web::WebBackend>>() {
            reg.register::<SvgPrim, _>(web_leg::mount_svg_web);
            return;
        }
    }
    if H::OUTPUT == runtime_vocabulary::caps::HostOutput::Document {
        registry.register::<SvgPrim, _>(mount_svg_document::<H>);
        return;
    }
    #[cfg(target_os = "ios")]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_ios::IosBackend>>() {
            reg.register::<SvgPrim, _>(mount_svg_ios);
            return;
        }
    }
    #[cfg(target_os = "macos")]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_macos::MacosBackend>>() {
            reg.register::<SvgPrim, _>(mount_svg_macos);
            return;
        }
    }
    #[cfg(feature = "gpu")]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<render_wgpu::WgpuBackend>>() {
            reg.register::<SvgPrim, _>(mount_svg_gpu);
            return;
        }
    }
    #[cfg(target_os = "android")]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_android::AndroidBackend>>() {
            reg.register::<SvgPrim, _>(mount_svg_android);
            return;
        }
    }
    #[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_linux::LinuxBackend>>() {
            reg.register::<SvgPrim, _>(mount_svg_linux);
            return;
        }
    }
    #[cfg(all(target_os = "windows", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_windows::WindowsBackend>>() {
            reg.register::<SvgPrim, _>(mount_svg_windows);
            return;
        }
    }
    registry.register::<SvgPrim, _>(mount_placeholder::<H>);
}

/// Declare this SDK's payload kind **late-bound** instead of installing
/// its handler — the boot half of lazy registration. Pair with
/// [`register_from_chunk`] from inside a `#[component(lazy)]` body.
///
/// Only web code-splits, so on every other target this installs the
/// handler eagerly exactly as [`register`] does. That is deliberate:
/// deferring a kind nothing later registers leaves the payload parked
/// behind a placeholder forever, with no panic and no log, and native
/// has no chunk to arrive. Calling `defer` is therefore always safe —
/// it splits where splitting exists and is a plain `register` elsewhere.
///
/// [`SvgPrim`] is private, so `registry.defer::<…>()` is not something a
/// consumer could write themselves.
pub fn defer<H>(registry: &mut Registry<H>)
where
    H: Host + ExternalOps + StyleServices + 'static,
{
    // Only the DOM handler arrives in a chunk (`register_from_chunk` is
    // `WebBackend`-concrete); deferring on any other registry — the wgpu
    // host in a wasm build — would park the kind with nothing ever
    // installing it.
    #[cfg(target_arch = "wasm32")]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_web::WebBackend>>() {
            reg.defer::<SvgPrim>();
            return;
        }
    }
    register(registry);
}

/// Install the web payload handler from inside a lazy chunk — the chunk
/// half of lazy registration. Requires [`defer`] at boot.
///
/// Web-only by construction: the web handler is `WebBackend`-concrete,
/// and web is the only target that code-splits. The non-web build is an
/// empty stub so a `#[component(lazy)]` body calling this compiles on
/// every target — there, [`defer`] already registered eagerly.
#[cfg(target_arch = "wasm32")]
pub fn register_from_chunk() {
    runtime_scene::defer_registration::<backend_web::WebBackend, _>(|registry| {
        registry.register_deferred::<SvgPrim, _>(web_leg::mount_svg_web);
    });
}

/// Non-web stub — see the wasm32 [`register_from_chunk`].
#[cfg(not(target_arch = "wasm32"))]
pub fn register_from_chunk() {}

// ============================================================================
// Web leg (wasm32) — DOM through web-glue.
// ============================================================================

#[cfg(target_arch = "wasm32")]
mod web_leg {
    use super::*;
    use backend_web::WebBackend;

    pub(super) static OPS: &dyn SvgOps = &WebSvgOps;

    struct WebSvgOps;
    impl SvgOps for WebSvgOps {
        fn intrinsic_size(&self, node: &dyn Any) -> Option<(f32, f32)> {
            crate::web_util::intrinsic_size_of_node(node)
        }
    }

    pub(super) fn mount_svg_web(
        cx: &mut MountCx<'_, WebBackend>,
        prim: &Rc<SvgPrim>,
        _children: Vec<Element>,
    ) -> web_glue::dom::Node {
        use runtime_vocabulary::caps::DocumentOps;
        use web_glue::JsCast;
        let backend = cx.backend().clone();
        // A bare wrapper — author-provided style classes drive size. The
        // wrapper's purpose is to give the framework a stable element to
        // attach frames + classes to while we swap its children freely
        // for reactive markup updates.
        //
        // Through the backend's cursor-aware `create_element`: while
        // hydrating it hands back the server's empty host `<div>`
        // (`mount_svg_document`) and moves the cursor past it. Built straight from `document`, the server
        // node stayed at the cursor and every later sibling diverged and
        // remounted (#3850). The server's `<div>` must stay childless: the
        // cursor walks into an adopted node's children, and the markup set
        // below is not built through the backend.
        let wrapper: web_glue::dom::Element =
            backend.borrow_mut().create_element("div").unchecked_into();
        let _ = wrapper.set_attribute("data-external-kind", "svg::SvgProps");
        let _ = wrapper.set_attribute("style", "display: inline-block; line-height: 0");

        // Cache the last applied markup so the effect skips no-op
        // re-runs — rewriting identical markup tears down and rebuilds
        // DOM children, resetting browser animation state.
        let last = Rc::new(RefCell::new(String::new()));

        let wrapper_for_effect = wrapper.clone();
        let props_for_effect = prim.props.clone();
        let last_for_effect = last.clone();
        // World effect: created during realize (world entered), so it is
        // collected into the enclosing subtree and dies at unmount. The
        // body's signal reads (inside the author's markup closure)
        // re-fire it. `on_load` fires inside the flush, so author
        // writes there stage into the same logical update (no manual
        // schedule_flush needed).
        runtime_world::effect(move || {
            let markup = (props_for_effect.markup)();
            {
                let cached = last_for_effect.borrow();
                if *cached == markup {
                    return;
                }
            }
            // Never `innerHTML`: markup is often data, and script in it
            // would run in the page (`set_svg_markup`).
            crate::web_util::set_svg_markup(&wrapper_for_effect, &markup);
            *last_for_effect.borrow_mut() = markup;
            // `on_error` doesn't fire on web: browsers recover from
            // malformed SVG silently, so there is nothing to observe.
            if let Some(cb) = &props_for_effect.on_load {
                cb();
            }
        });

        let node: web_glue::dom::Node = wrapper.into();
        finish_mount(&backend, &node, prim);
        node
    }
}
