//! Third-party `Video` SDK for the idealyst framework.
//!
//! Provides a `Video` primitive — typed props, `.bind(...)`-able
//! handle, `.with_style(...)` — rendered by each platform's native
//! player. [`register`] is the boot registration seam and picks the
//! handler; on non-wasm targets it type-dispatches ONCE at registration
//! (the toolbar SDK's pattern), because a cfg split alone cannot tell a
//! macOS *app* build from an SSG build running on the same host OS.
//!
//! - **Web (wasm32)** — one `<video>` element with the static
//!   attributes (autoplay/muted/controls/loop + aspect-preserving
//!   `object-fit`) and the reactive source resolved through a world
//!   effect that sets `src` (URL) / `srcObject` (live stream) / clears.
//! - **macOS / iOS** — a layer-backed host view: an `AVPlayerLayer`
//!   sublayer for the URL path, and per-frame `CGImage` / `IOSurface`
//!   `contents` for the live `MediaStream` path.
//! - **Android** — a `FrameLayout` host that the Kotlin shim fills with
//!   a `VideoView` (URL), a `TextureView` the capture fills with no CPU copy (a
//!   stream with a preview source, as a camera's), or an `ImageView` fed RGBA
//!   frames (any other stream).
//! - **Linux** — `gtk::Video` (GStreamer); live frames as a paintable.
//! - **Windows** — Media Foundation's Media Engine into a composition
//!   swapchain on a graphics node, painted controls (see `windows.rs`).
//! - **Every other host (SSR, terminal, gpu, host-mock)** — the frozen
//!   External-placeholder degradation path
//!   ([`ExternalOps::create_external`]): author style + ref fill +
//!   `release_external` teardown still flow, but nothing plays.
//!
//! # Author callbacks and the flush discipline
//!
//! The one author callback, [`VideoProps::on_first_frame`], never runs
//! inside the platform callback that noticed the frame: every backend hands
//! the event to the shared `FirstFrame` state, which defers the call to a
//! 0 ms scheduler timer. Every backend flushes after a scheduler callback,
//! so signal writes the author makes there commit without a per-backend
//! `newcore::schedule_flush()` call. A future media event that reaches
//! author code (`on_ended` etc.) should go the same way.
//!
//! # Usage
//!
//! ```ignore
//! // App bootstrap — `register` IS the seam:
//! backend_web::newcore::start_in("#app", video::register, app);
//!
//! // Inside a `ui!` block:
//! let src = signal("https://example.com/clip.mp4".to_string());
//! let v: Ref<VideoHandle> = Ref::new();
//! ui! {
//!     view {
//!         { video::Video(VideoProps {
//!             source: video::url(move || src.get()),
//!             autoplay: true,
//!             controls: true,
//!             ..Default::default()
//!         }).bind(v.clone()) }
//!     }
//! }
//! // Imperative ops at any later point:
//! v.with(|h| h.play());
//! v.with(|h| h.seek(10.0));
//! ```
#![deny(missing_docs)]

// Shared wasm32 helpers (pure DOM media plumbing, no framework types).
#[cfg(target_arch = "wasm32")]
pub(crate) mod web_util;

// `on_first_frame` bookkeeping shared by every real player.
mod first_frame;
pub(crate) use first_frame::FirstFrame;

#[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
mod android;

// The math that places an Android camera preview in its view. Host-tested: the
// `TextureView` it drives needs a device.
#[cfg(any(test, all(target_os = "android", not(target_arch = "wasm32"))))]
mod android_preview;

// Shared CoreGraphics RGBA→CGImage bridge for the Apple backends. The
// stream-display path is byte-identical on iOS and macOS (pure
// CoreGraphics), so both modules pull it from here.
#[cfg(all(
    any(target_os = "ios", target_os = "macos"),
    not(target_arch = "wasm32")
))]
mod cg_image;

#[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
mod ios;

#[cfg(all(target_os = "macos", not(target_arch = "wasm32")))]
mod macos;
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
mod linux;
// Windows: Media Foundation (Media Engine frame server) into a composition
// swapchain on a graphics node; painted controls. See `windows.rs`.
#[cfg(all(target_os = "windows", not(target_arch = "wasm32")))]
mod windows;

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

/// Author-supplied props for a `Video` instance. Carried inside the
/// scene item payload and read back by the registered handler.
///
/// `source` is reactive: the handler resolves it inside a world effect
/// and re-populates the player whenever signals read by the source
/// change.
pub struct VideoProps {
    /// What to display — one extensible prop for any media source. Build it
    /// with [`url`] (a fetched URL: file / HLS / DASH / live / `data:`),
    /// [`stream`] (a live [`MediaStream`](media_stream::MediaStream) from
    /// `camera` / `screen-recorder`), or your own [`VideoSource`]. The
    /// backend resolves it inside a reactive effect, so a source that
    /// reads signals re-populates the view on change.
    pub source: Box<dyn VideoSource>,
    /// Begin playback immediately on mount. On the **web** this implies a
    /// muted start regardless of [`muted`](Self::muted) — browsers block
    /// unmuted autoplay without a user gesture (the viewer un-mutes via the
    /// controls).
    pub autoplay: bool,
    /// Start with the audio track muted. Defaults to `false`. On the web,
    /// [`autoplay`](Self::autoplay) additionally forces a muted start.
    pub muted: bool,
    /// Show native playback controls (play/pause scrubber, volume,
    /// fullscreen) — browser `<video controls>` on the web leg.
    pub controls: bool,
    /// Restart from the beginning when playback reaches the end. Field
    /// name avoids the `loop` keyword. Ignored for a live stream source.
    pub loop_playback: bool,
    /// How the frame fills its box when their aspect ratios differ. Mirrors
    /// CSS `object-fit`: [`ObjectFit::Contain`] (default) fits the whole frame
    /// inside the box (letterboxed); [`ObjectFit::Cover`] fills the box,
    /// cropping the overflow — what a self-view camera widget wants.
    pub object_fit: ObjectFit,
    /// Called once the first frame of the current source is on screen — and
    /// again after each source change (a new URL, or a different stream), once
    /// that source's first frame is up. Use it to keep a placeholder or
    /// spinner over the view until there is a picture. `None` (the default)
    /// reports nothing.
    ///
    /// Runs from the scheduler shortly after the frame is shown, never inside
    /// a platform callback, so it may write signals. Skipped once the `Video`
    /// unmounts. What "on screen" means per backend: web — the element's
    /// `loadeddata` (its first frame is decoded and displayed); iOS/macOS — the
    /// first sample enqueued or surface/image set on the layer, or the player
    /// layer turning `readyForDisplay`; Android — the camera preview's first
    /// `TextureView` update, the first stream bitmap, or the `VideoView`'s
    /// rendering start; Linux — the first live texture, or the media stream's
    /// first `invalidate-contents`; Windows — the first presented frame. The
    /// placeholder host (SSR, terminal, …) shows no video and never calls it.
    pub on_first_frame: Option<Rc<dyn Fn()>>,
}

impl Default for VideoProps {
    fn default() -> Self {
        Self {
            source: Box::new(NoSource),
            autoplay: false,
            muted: false,
            controls: false,
            loop_playback: false,
            object_fit: ObjectFit::Contain,
            on_first_frame: None,
        }
    }
}

/// How a [`Video`] frame fills its box when their aspect ratios differ —
/// the cross-platform analogue of CSS `object-fit`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum ObjectFit {
    /// Fit the entire frame inside the box, preserving aspect (letterboxed).
    #[default]
    Contain,
    /// Fill the box, preserving aspect, cropping whatever overflows.
    Cover,
}

impl ObjectFit {
    /// The CSS `object-fit` keyword, which the web leg and the
    /// server-rendered `<video>` both write.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    fn css(self) -> &'static str {
        match self {
            ObjectFit::Contain => "contain",
            ObjectFit::Cover => "cover",
        }
    }
}

// ============================================================================
// Media source — one extensible abstraction for "what a Video displays".
// ============================================================================

/// What a [`VideoSource`] resolves to: the small, platform-agnostic set of
/// ways a video view can be populated. Backends match on this closed set;
/// source authors produce it. `#[non_exhaustive]` so a new mechanism can be
/// added without breaking implementors.
#[non_exhaustive]
pub enum MediaContent {
    /// Nothing to display.
    None,
    /// A URL the platform player fetches/decodes — file, HLS, DASH, live,
    /// or `data:`.
    Url(String),
    /// A live [`MediaStream`](media_stream::MediaStream) — camera, screen
    /// capture, or generated frames. Its `native_source` hides the
    /// per-platform pipe.
    Stream(media_stream::MediaStream),
}

/// The single, extensible media-source abstraction a [`Video`] displays.
///
/// Build the common cases with [`url`] / [`stream`]. Implement this directly
/// for a custom source — the backend calls [`resolve`](VideoSource::resolve)
/// inside a reactive effect, so any signal read there makes the view
/// re-populate on change.
pub trait VideoSource: 'static {
    /// Resolve the current content. Runs inside the backend's reactive
    /// effect — reads of signals here re-populate the video when they change.
    fn resolve(&self) -> MediaContent;
}

/// The default source: displays nothing until a real source is set.
struct NoSource;
impl VideoSource for NoSource {
    fn resolve(&self) -> MediaContent {
        MediaContent::None
    }
}

/// A URL source. Accepts `&str`, `String`, or `Fn() -> String` (reactive —
/// reads of captured signals re-load the player).
///
/// ```ignore
/// Video(VideoProps { source: url("https://…/clip.mp4"), ..Default::default() })
/// Video(VideoProps { source: url(move || sig.get()),    ..Default::default() })
/// ```
pub fn url<S: IntoUrl>(s: S) -> Box<dyn VideoSource> {
    Box::new(UrlSource(s.into_url()))
}

struct UrlSource(Box<dyn Fn() -> String>);
impl VideoSource for UrlSource {
    fn resolve(&self) -> MediaContent {
        MediaContent::Url((self.0)())
    }
}

/// Coercion target for [`url`] — `&str`, `String`, or any `Fn() -> String`.
pub trait IntoUrl {
    /// Box the receiver into the reactive URL closure a [`url`] source holds.
    fn into_url(self) -> Box<dyn Fn() -> String>;
}
impl IntoUrl for &str {
    fn into_url(self) -> Box<dyn Fn() -> String> {
        let s = self.to_string();
        Box::new(move || s.clone())
    }
}
impl IntoUrl for String {
    fn into_url(self) -> Box<dyn Fn() -> String> {
        Box::new(move || self.clone())
    }
}
impl<F: Fn() -> String + 'static> IntoUrl for F {
    fn into_url(self) -> Box<dyn Fn() -> String> {
        Box::new(self)
    }
}

/// A live-stream source. Accepts a [`MediaStream`](media_stream::MediaStream)
/// directly, or `Fn() -> Option<MediaStream>` (reactive — swap the stream, or
/// clear the view with `None`).
///
/// ```ignore
/// Video(VideoProps { source: stream(camera_stream),     ..Default::default() })
/// Video(VideoProps { source: stream(move || sig.get()), ..Default::default() })
/// ```
pub fn stream<S: IntoStream>(s: S) -> Box<dyn VideoSource> {
    s.into_stream()
}

/// Coercion target for [`stream`] — a `MediaStream` or `Fn() -> Option<MediaStream>`.
pub trait IntoStream {
    /// Box the receiver into a [`VideoSource`].
    fn into_stream(self) -> Box<dyn VideoSource>;
}
impl IntoStream for media_stream::MediaStream {
    fn into_stream(self) -> Box<dyn VideoSource> {
        Box::new(StaticStream(self))
    }
}
// One `Fn` blanket per `Into*` trait — no two `Fn`-output blankets share a
// trait, so this dodges the closure-coherence conflict.
impl<F: Fn() -> Option<media_stream::MediaStream> + 'static> IntoStream for F {
    fn into_stream(self) -> Box<dyn VideoSource> {
        Box::new(ReactiveStream(Box::new(self)))
    }
}

struct StaticStream(media_stream::MediaStream);
impl VideoSource for StaticStream {
    fn resolve(&self) -> MediaContent {
        MediaContent::Stream(self.0.clone())
    }
}
struct ReactiveStream(Box<dyn Fn() -> Option<media_stream::MediaStream>>);
impl VideoSource for ReactiveStream {
    fn resolve(&self) -> MediaContent {
        match (self.0)() {
            Some(s) => MediaContent::Stream(s),
            None => MediaContent::None,
        }
    }
}

// ============================================================================
// Handle + ops trait
// ============================================================================

/// Typed handle to a mounted `Video`. Filled at mount time when the
/// author chained [`VideoBind::bind`]; user code receives the handle
/// through `Ref::with`.
#[derive(Clone)]
pub struct VideoHandle {
    node: Rc<dyn Any>,
    ops: &'static dyn VideoOps,
}

/// Pointer identity on the NODE — a `VideoHandle` names one mounted `Video`, so
/// clones of it are equal and handles onto two different `Video`s never are.
/// Exactly the shape (and reasoning) of `form::FormHandle`'s impl.
///
/// `node` is a type-erased native element behind `Rc<dyn Any>`: the address
/// is all there is to compare, and it is the right thing to compare. `ops`
/// is excluded deliberately — it is the backend's single `&'static` vtable,
/// identical for every handle on a target, so it says nothing about WHICH
/// `Video` this is.
///
/// Needed because `Signal<T>` is bounded on `T: PartialEq` at creation and
/// `get`, not just on the guarded `set`; an author stashing the bound handle
/// in state cannot add the impl themselves (orphan rule).
impl PartialEq for VideoHandle {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.node, &other.node)
    }
}

impl Eq for VideoHandle {}

impl VideoHandle {
    /// Wrap a type-erased native node + backend ops into a handle.
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn VideoOps) -> Self {
        Self { node, ops }
    }

    /// Start (or resume) playback.
    pub fn play(&self) {
        self.ops.play(&*self.node);
    }

    /// Pause playback, leaving the current position intact.
    pub fn pause(&self) {
        self.ops.pause(&*self.node);
    }

    /// Seek to the given offset in seconds.
    pub fn seek(&self, seconds: f32) {
        self.ops.seek(&*self.node, seconds);
    }

    /// Mute or unmute the audio track without touching playback
    /// position — flips muting on a *live* player, unlike the
    /// [`muted`](VideoProps::muted) prop (fixed at construction).
    pub fn set_muted(&self, muted: bool) {
        self.ops.set_muted(&*self.node, muted);
    }

    /// Current playback position in seconds, or `0.0` if unknown / not yet
    /// loaded. Poll it (e.g. from a `raf_loop`) to drive a progress scrubber.
    pub fn position(&self) -> f32 {
        self.ops.position(&*self.node)
    }

    /// Total duration of the loaded media in seconds, or `0.0` if unknown
    /// (still loading, a live stream, or an empty player).
    pub fn duration(&self) -> f32 {
        self.ops.duration(&*self.node)
    }
}

/// Imperative-ops dispatch. The active target's `OPS` static supplies
/// the impl, which downcasts `node` to its concrete native type.
pub trait VideoOps: Sync {
    /// Start (or resume) playback. Default no-op.
    fn play(&self, _node: &dyn Any) {}
    /// Pause playback. Default no-op.
    fn pause(&self, _node: &dyn Any) {}
    /// Seek to the given offset in seconds. Default no-op.
    fn seek(&self, _node: &dyn Any, _seconds: f32) {}
    /// Mute/unmute the audio track. Default no-op.
    fn set_muted(&self, _node: &dyn Any, _muted: bool) {}
    /// Current playback position in seconds. Default `0.0`.
    fn position(&self, _node: &dyn Any) -> f32 {
        0.0
    }
    /// Total media duration in seconds. Default `0.0` (unknown).
    fn duration(&self, _node: &dyn Any) -> f32 {
        0.0
    }
}

/// Fallback ops used on targets with no `Video` player (the
/// placeholder posture).
pub struct UnsupportedOps;
impl VideoOps for UnsupportedOps {}

#[cfg(target_arch = "wasm32")]
static OPS: &dyn VideoOps = web_leg::OPS;
#[cfg(all(target_os = "macos", not(target_arch = "wasm32")))]
static OPS: &dyn VideoOps = crate::macos::OPS;
#[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
static OPS: &dyn VideoOps = crate::ios::OPS;
#[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
static OPS: &dyn VideoOps = crate::android::OPS;
#[cfg(all(target_os = "windows", not(target_arch = "wasm32")))]
static OPS: &dyn VideoOps = crate::windows::OPS;
#[cfg(not(any(
    target_arch = "wasm32",
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    target_os = "windows"
)))]
static OPS: &dyn VideoOps = &UnsupportedOps;

// ============================================================================
// Payload + builder — `.with_style(…)` / `.bind(…)` then element
// coercion.
// ============================================================================

/// Scene payload for the `Video` item. Single-take slots (the
/// vocabulary `PrimCell` discipline, inlined): the scene hands the
/// handler a shared `&Rc<Self>`, but the style/ref-fill must move at
/// mount.
struct VideoPrim {
    props: Rc<VideoProps>,
    style: RefCell<Option<StyleProp>>,
    ref_fill: RefCell<Option<Box<dyn FnOnce(Rc<dyn Any>)>>>,
}

/// Author-side builder returned by [`Video`].
pub struct VideoBound {
    props: Rc<VideoProps>,
    style: Option<StyleProp>,
    ref_fill: Option<Box<dyn FnOnce(Rc<dyn Any>)>>,
}

/// Build a `Video` primitive.
///
/// PascalCase intentionally — it matches the visual cadence of the
/// first-party primitives inside a `ui!` block. Interpolate as
/// `{ video::Video(VideoProps { .. }) }`.
#[allow(non_snake_case)]
pub fn Video(props: VideoProps) -> VideoBound {
    VideoBound {
        props: Rc::new(props),
        style: None,
        ref_fill: None,
    }
}

impl VideoBound {
    /// Attach the author style — lands on the outer node (the `<video>`
    /// element on web, the native host view elsewhere).
    pub fn with_style(mut self, style: impl IntoStyleProp) -> Self {
        self.style = Some(style.into_style_prop());
        self
    }
}

/// Adds `.bind(r)`. Bring it into scope (`use video::prelude::*`) to
/// chain the bind on the value [`Video`] returns.
pub trait VideoBind {
    /// Bind a `Ref<VideoHandle>` for imperative access. At mount time
    /// the handler wraps the native node in a `VideoHandle` using the
    /// active target's ops and fills the ref.
    fn bind(self, r: Ref<VideoHandle>) -> Self;
}

impl VideoBind for VideoBound {
    fn bind(mut self, r: Ref<VideoHandle>) -> Self {
        self.ref_fill = Some(Box::new(move |node_any| {
            runtime_vocabulary::glue::fill_ref_while_mounted(r, VideoHandle::new(node_any, OPS));
        }));
        self
    }
}

impl IntoElement for VideoBound {
    fn into_element(self) -> Element {
        item(
            VideoPrim {
                props: self.props,
                style: RefCell::new(self.style),
                ref_fill: RefCell::new(self.ref_fill),
            },
            Vec::new(),
        )
    }
}

/// Element coercion for bare `{ … }` interpolation sites.
impl From<VideoBound> for Element {
    fn from(b: VideoBound) -> Element {
        b.into_element()
    }
}

/// One-stop import: the constructor, props struct, handle type, the
/// `.bind(...)` extension trait, and the source builders.
pub mod prelude {
    pub use super::{
        stream, url, MediaContent, Video, VideoBind, VideoHandle, VideoProps, VideoSource,
    };
}

// ============================================================================
// Handlers + registration seam
// ============================================================================

/// Shared mount tail after node creation: (video has no children) →
/// author style → ref fill (type-erased node clone) → scope-tied
/// `release_external` teardown.
fn finish_mount<H>(backend: &Rc<RefCell<H>>, node: &H::Node, prim: &VideoPrim)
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

/// Placeholder handler for hosts with no real video player — the frozen
/// External degradation path (each backend's "not supported" box; SSR
/// renders a bare `<div>`).
///
/// Compiled on wasm too: `register` is registry-generic there now, so a
/// non-`WebBackend` registry on a wasm build (the SSR / style-dump
/// paths) reaches this same fallback rather than failing to have one.
fn mount_placeholder<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<VideoPrim>,
    _children: Vec<Element>,
) -> H::Node
where
    H: ExternalOps + StyleServices,
{
    let backend = cx.backend().clone();
    let payload: Rc<dyn Any> = prim.props.clone();
    let node = backend.borrow_mut().create_external(
        std::any::TypeId::of::<VideoProps>(),
        std::any::type_name::<VideoProps>(),
        &payload,
        &runtime_shared::accessibility::AccessibilityProps::default(),
    );
    finish_mount(&backend, &node, prim);
    node
}

/// Document-host handler (`HostOutput::Document`: backend-ssr, email):
/// the `<video>` element the web leg adopts when it hydrates, with the
/// attributes `web_util::configure_video_element` writes and the `src` of
/// a URL source, so the static page shows the clip (an autoplaying muted
/// hero starts before the bundle loads) and the hydrating client takes
/// this node from its cursor instead of building a second one (#3850). A
/// stream has no server form; the client attaches it after adoption.
fn mount_video_document<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<VideoPrim>,
    _children: Vec<Element>,
) -> H::Node
where
    H: ExternalOps + StyleServices,
{
    let backend = cx.backend().clone();
    let props = &prim.props;
    let node = backend.borrow_mut().create_element("video");
    {
        let b = backend.borrow();
        let flags = [
            ("autoplay", props.autoplay),
            // Muted whenever autoplaying, as on the client.
            ("muted", props.muted || props.autoplay),
            ("controls", props.controls),
            ("loop", props.loop_playback),
            ("playsinline", true),
        ];
        for (name, on) in flags {
            if on {
                b.attach_html_attribute(&node, name, "");
            }
        }
        b.attach_html_attribute(&node, "data-external-kind", "video::VideoProps");
        b.attach_html_style(&node, "object-fit", props.object_fit.css());
        if let MediaContent::Url(url) = props.source.resolve() {
            if !url.is_empty() {
                b.attach_html_attribute(&node, "src", &url);
            }
        }
    }
    finish_mount(&backend, &node, prim);
    node
}

/// macOS mount handler — `Registry<MacosBackend>`-concrete (AVPlayer +
/// CALayer have no caps-trait expression). Wraps the native builder in
/// `macos.rs` and runs the standard mount tail.
#[cfg(all(target_os = "macos", not(target_arch = "wasm32")))]
fn mount_video_macos(
    cx: &mut MountCx<'_, backend_macos::MacosBackend>,
    prim: &Rc<VideoPrim>,
    _children: Vec<Element>,
) -> backend_macos::MacosNode {
    let backend = cx.backend().clone();
    let node = crate::macos::build_video(&prim.props, &mut backend.borrow_mut());
    finish_mount(&backend, &node, prim);
    node
}

/// Linux (GTK4) mount handler — `Registry<LinuxBackend>`-concrete.
/// Builds a real `gtk::Video` (GStreamer-backed), not the placeholder.
/// Windows mount handler — `Registry<WindowsBackend>`-concrete. Media
/// Foundation playback into a composition swapchain (see `windows.rs`).
#[cfg(all(target_os = "windows", not(target_arch = "wasm32")))]
fn mount_video_windows(
    cx: &mut MountCx<'_, backend_windows::WindowsBackend>,
    prim: &Rc<VideoPrim>,
    _children: Vec<Element>,
) -> backend_windows::WindowsNode {
    let backend = cx.backend().clone();
    let node = crate::windows::build(&prim.props, &backend);
    finish_mount(&backend, &node, prim);
    node
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
fn mount_video_linux(
    cx: &mut MountCx<'_, backend_linux::LinuxBackend>,
    prim: &Rc<VideoPrim>,
    _children: Vec<Element>,
) -> backend_linux::LinuxNode {
    let backend = cx.backend().clone();
    let node = crate::linux::build_video(&prim.props, &mut backend.borrow_mut());
    finish_mount(&backend, &node, prim);
    node
}

/// iOS mount handler — `Registry<IosBackend>`-concrete.
#[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
fn mount_video_ios(
    cx: &mut MountCx<'_, backend_ios::IosBackend>,
    prim: &Rc<VideoPrim>,
    _children: Vec<Element>,
) -> backend_ios::IosNode {
    let backend = cx.backend().clone();
    let node = crate::ios::build_video(&prim.props, &mut backend.borrow_mut());
    finish_mount(&backend, &node, prim);
    node
}

/// Android mount handler — `Registry<AndroidBackend>`-concrete.
#[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
fn mount_video_android(
    cx: &mut MountCx<'_, backend_android::AndroidBackend>,
    prim: &Rc<VideoPrim>,
    _children: Vec<Element>,
) -> jni::objects::GlobalRef {
    let backend = cx.backend().clone();
    let node = crate::android::build_video(&prim.props, &mut backend.borrow_mut());
    finish_mount(&backend, &node, prim);
    node
}

/// Register the video payload handler on a scene registry. Pass this as
/// the boot registration seam (the `register` argument of
/// `backend_web::newcore::start_in` / `backend_ssr::newcore::
/// render_path_with` / a native host's `run_with`).
///
/// The platform dispatch happens ONCE here, by registry type: macOS /
/// iOS / Android get their native player, and every other host gets the
/// External placeholder. A cfg split alone could not express that —
/// `target_os = "macos"` is also true for a macOS SSG build.
#[cfg(not(target_arch = "wasm32"))]
pub fn register<H>(registry: &mut Registry<H>)
where
    H: ExternalOps + StyleServices + 'static,
{
    // A served document (SSR/SSG on any OS) first: a macOS SSG build would
    // otherwise match nothing below and emit the placeholder `<div>`,
    // which the hydrating `<video>` cannot adopt.
    if H::OUTPUT == runtime_vocabulary::caps::HostOutput::Document {
        registry.register::<VideoPrim, _>(mount_video_document::<H>);
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_macos::MacosBackend>>() {
            reg.register::<VideoPrim, _>(mount_video_macos);
            return;
        }
    }
    #[cfg(target_os = "ios")]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_ios::IosBackend>>() {
            reg.register::<VideoPrim, _>(mount_video_ios);
            return;
        }
    }
    #[cfg(target_os = "android")]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_android::AndroidBackend>>() {
            reg.register::<VideoPrim, _>(mount_video_android);
            return;
        }
    }
    #[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_linux::LinuxBackend>>() {
            reg.register::<VideoPrim, _>(mount_video_linux);
            return;
        }
    }
    #[cfg(all(target_os = "windows", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_windows::WindowsBackend>>() {
            reg.register::<VideoPrim, _>(mount_video_windows);
            return;
        }
    }
    registry.register::<VideoPrim, _>(mount_placeholder::<H>);
}

/// Register the video payload handler on the web backend's scene
/// registry — the real `<video>` renderer.
///
/// Registry-GENERIC with an internal downcast, matching the native arm
/// above and `canvas_native::register` on every target. Not a concrete
/// `Registry<WebBackend>`: that would force any app registering video to
/// carry a `#[cfg(target_arch = "wasm32")]` twin of its own registration
/// seam with a different *signature*, and that shape cannot cross
/// `idealyst::SceneExtensions::register<H: SceneHost>`, the one seam
/// `entry!` boots every platform through. Uniform signature, per-backend
/// mechanism (CLAUDE.md §7).
#[cfg(target_arch = "wasm32")]
pub fn register<H>(registry: &mut Registry<H>)
where
    H: ExternalOps + StyleServices + 'static,
{
    let any: &mut dyn Any = registry;
    if let Some(reg) = any.downcast_mut::<Registry<backend_web::WebBackend>>() {
        reg.register::<VideoPrim, _>(web_leg::mount_video_web);
        return;
    }
    if H::OUTPUT == runtime_vocabulary::caps::HostOutput::Document {
        registry.register::<VideoPrim, _>(mount_video_document::<H>);
        return;
    }
    // Any other non-web registry on a wasm build (the style-dump path)
    // has no `<video>` to drive — the placeholder the native arm installs
    // for an unrecognized backend.
    registry.register::<VideoPrim, _>(mount_placeholder::<H>);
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
pub fn defer<H>(registry: &mut Registry<H>)
where
    H: Host + ExternalOps + StyleServices + 'static,
{
    #[cfg(target_arch = "wasm32")]
    {
        registry.defer::<VideoPrim>();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        register(registry);
    }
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
        registry.register_deferred::<VideoPrim, _>(web_leg::mount_video_web);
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
    use crate::web_util;
    use backend_web::WebBackend;

    pub(super) static OPS: &dyn VideoOps = &WebVideoOps;

    struct WebVideoOps;
    impl VideoOps for WebVideoOps {
        fn play(&self, node: &dyn Any) {
            web_util::play(node);
        }
        fn pause(&self, node: &dyn Any) {
            web_util::pause(node);
        }
        fn seek(&self, node: &dyn Any, seconds: f32) {
            web_util::seek(node, seconds);
        }
        fn set_muted(&self, node: &dyn Any, muted: bool) {
            web_util::set_muted(node, muted);
        }
        fn position(&self, node: &dyn Any) -> f32 {
            web_util::position(node)
        }
        fn duration(&self, node: &dyn Any) -> f32 {
            web_util::duration(node)
        }
    }

    pub(super) fn mount_video_web(
        cx: &mut MountCx<'_, WebBackend>,
        prim: &Rc<VideoPrim>,
        _children: Vec<Element>,
    ) -> web_glue::dom::Node {
        use runtime_vocabulary::caps::DocumentOps;
        use web_glue::JsCast;

        let backend = cx.backend().clone();
        // Through the backend's cursor-aware `create_element`: while
        // hydrating it hands back the server-rendered `<video>` at the
        // cursor and advances past it, like every built-in primitive.
        // Building the element straight from `document` left the cursor
        // on the SSR node, so every later sibling mismatched and remounted
        // under the wrong parent (#3850). Off the hydrate path it is a
        // plain `document.createElement("video")`.
        let node: web_glue::dom::Node = backend.borrow_mut().create_element("video");
        let video: web_glue::dom::Element = node.clone().unchecked_into();
        // Static attribute setup (autoplay/muted/controls/loop +
        // object-fit) — see `web_util`. Idempotent on an adopted element.
        web_util::configure_video_element(
            &video,
            prim.props.autoplay,
            prim.props.muted,
            prim.props.controls,
            prim.props.loop_playback,
            prim.props.object_fit.css(),
        );

        // `on_first_frame`: `loadeddata` fires once per load, when the
        // element has decoded the frame at the current position and shows
        // it — for a URL and for a `srcObject` stream alike. A new `src` /
        // `srcObject` restarts the load and drops the old load's queued
        // events, so the event always belongs to the source last applied.
        // The listener detaches at unmount (before its closure drops).
        let first = crate::FirstFrame::new(&prim.props);
        if prim.props.on_first_frame.is_some() {
            let first = first.clone();
            let listener = web_glue::dom::Listener::new(
                video.clone().into(),
                "loadeddata",
                web_glue::dom::ListenerOptions::default(),
                move |_| first.frame_painted(),
            );
            on_teardown(move || drop(listener));
        }
        let first_for_adopted = first.clone();

        // One reactive populate effect: resolve the source each run, then
        // set `src` (URL) or `srcObject` (stream) / clear. World effect:
        // created during realize (world entered), so it is collected into
        // the enclosing subtree and dies at unmount; runs once immediately
        // and re-fires on signal reads inside `resolve()`. The body only
        // pokes the browser and re-arms `first`; no author callback runs
        // here — see the module docs.
        let video_for_effect = video.clone();
        let props_for_effect = prim.props.clone();
        runtime_world::effect(move || {
            let content = props_for_effect.source.resolve();
            // Re-apply only a changed source: re-setting the same `src` /
            // `srcObject` restarts the load and blanks the element.
            if !first.track(&content) {
                return;
            }
            match content {
                MediaContent::Url(u) => web_util::apply_url(&video_for_effect, &u),
                MediaContent::Stream(s) => {
                    web_util::apply_stream(&video_for_effect, &s, props_for_effect.autoplay)
                }
                _ => web_util::apply_none(&video_for_effect),
            }
        });
        // An adopted server `<video>` may have loaded its first frame
        // before this listener existed, and `loadeddata` fires once per
        // load. `frame_painted` reports once per source, so a duplicate
        // from a still-queued event is harmless.
        if prim.props.on_first_frame.is_some() && web_util::has_current_frame(&video) {
            first_for_adopted.frame_painted();
        }

        finish_mount(&backend, &node, prim);
        node
    }
}
