//! Dev-mode hot-reload wire protocol.
//!
//! The dev machine runs the user's component code in a normal Rust
//! process; a `WireRecordingBackend` translates each capability call the
//! realize pass makes into a [`Command`] on the wire. The app's
//! `WireBackend<B>` replays those commands against its real platform
//! backend.
//!
//! Three id namespaces are minted on the dev side and held opaquely
//! on the app side:
//!
//! - [`NodeId`] — backend nodes (every `create_*` call mints one).
//! - [`HandlerId`] — closures (every primitive callback gets one).
//!   Most resolve back to dev-side closures via the reverse channel;
//!   GPU-bound callbacks resolve to app-local registered renderers.
//! - [`StyleId`] — pre-registered styles. The dev side ships the
//!   rule body once via [`Command::RegisterStyle`]; subsequent
//!   [`Command::ApplyStyle`]s reference by id.
//!
//! Everything in this crate is data — no runtime dependency. Conversion
//! to/from in-memory types lives in `dev-client` (app side) and
//! `dev-server` (dev side). The one exception is
//! [`payload_serde`], the wire serde registry for third-party primitive
//! payloads: it holds SDK-supplied closures, names no runtime type, and
//! exists because the payload contract is a property of the protocol,
//! not of any core.
//!
//! **Runtime-agnostic by design.** The protocol carries backend
//! operations, not scene semantics: the dev side records a realize pass
//! (`dev_server::newcore::SceneSession`) and the client replays the
//! stream against a caps-only backend
//! (`dev_client::newcore::WireBackend`). The frozen wire snapshot in
//! `mock-backend/tests/goldens/` pins the resulting command stream.

#![deny(missing_debug_implementations)]

use serde::{Deserialize, Serialize};

pub mod payload_serde;
pub use payload_serde::{
    deserialize_external_payload, register_external_serde, serialize_external_payload,
};

/// Protocol version. Bumped on any breaking wire change. Dev/app
/// versions must match exactly — this is a dev-mode tool, so we don't
/// pay for backward compatibility.
///
/// Bump policy:
/// - Adding a new `Command` / `DevToApp` / `AppToDev` variant: BUMP.
///   serde uses external tagging, so an older peer would silently
///   drop-on-decode the new variant. Every new variant breaks
///   older-peer decode.
/// - Adding a `#[serde(default)]` field to an existing variant: no
///   bump required (defaulting fields ride through).
/// - Removing/renaming a variant or field: BUMP.
/// - Changing semantics of an existing variant (e.g. payload shape):
///   BUMP.
///
/// Not a bump: a Rust-side refactor that leaves every variant, field,
/// type and `serde` attribute unchanged (e.g. moving the external-payload
/// serde registry into [`payload_serde`] — same bytes, different home).
/// A bump is a compatibility signal to a peer binary and forces a
/// dev/app lockstep upgrade, so it is reserved for real wire changes.
///
/// Numbers 9 and 11 were never shipped. The per-version change list
/// lives in the commit history.
///
/// [`WireStyleRules`] carries every `StyleRules` property; the
/// conversions on both ends are exhaustive destructures, so a new
/// property cannot compile until it crosses (see `WireStyleRules`).
pub const PROTOCOL_VERSION: u32 = 41;


/// Alias retained for code/docs that reference `WIRE_VERSION` rather
/// than the canonical [`PROTOCOL_VERSION`] name. Both point at the same
/// integer.
pub const WIRE_VERSION: u32 = PROTOCOL_VERSION;

/// `#[serde(default = ...)]` helper for `bool` fields whose default is
/// `true` (e.g. `CreateTextArea::wrap`). The derive's plain `default`
/// would yield `false`.
fn wire_true() -> bool {
    true
}

// ---------------------------------------------------------------------------
// ID namespaces
// ---------------------------------------------------------------------------

macro_rules! define_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub struct $name(pub u64);

        impl $name {
            pub const ZERO: Self = Self(0);

            pub fn next(self) -> Self {
                Self(self.0 + 1)
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}({})", stringify!($name), self.0)
            }
        }
    };
}

define_id!(NodeId, "Backend node identity. Minted by the dev side; opaque on the app side.");
define_id!(HandlerId, "Closure identity. Used for events and ops dispatching.");
define_id!(StyleId, "Pre-registered style identity.");
define_id!(
    StylesheetId,
    "Stylesheet identity for grouped registration. **Reserved / not yet \
     wired** — `register_stylesheet` currently interns each rule as an \
     individual `RegisterStyle`; no `Command` references this id today. \
     Kept for a future grouped-registration command."
);
define_id!(ScopeId, "Per-screen / per-item framework scope. Minted by dev; used by app to request release.");
define_id!(AssetId, "Static asset identity (font / image / audio / video / blob).");
define_id!(TypefaceId, "Static typeface identity (a font family + a weight/style table).");

// ---------------------------------------------------------------------------
// Top-level message envelopes
// ---------------------------------------------------------------------------

/// Messages sent from the dev process to the app.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DevToApp {
    /// Sent once on connection. Establishes protocol version and
    /// initial theme / stylesheet state.
    Hello {
        protocol_version: u32,
        theme: WireTheme,
        /// If this dev-server process was started as a self-restart
        /// after a source change, this is the ms-since-epoch
        /// timestamp captured *when the change was detected*. The
        /// app uses it to log the end-to-end "change → apply"
        /// latency. `None` on a cold start.
        #[serde(default)]
        rebuilt_at_ms: Option<u64>,
        /// Session id this client has been attached to. Echoes back
        /// the value the client passed in [`AppToDev::Hello::session`]
        /// (or the server-minted id when the client sent `None`). Same
        /// id passed by a second client puts both on a synced scene.
        /// Empty string is a sentinel for "this server build doesn't
        /// support sessions" — older sidecars/hosts that haven't grown
        /// session support yet send `""` here and the client should
        /// treat the connection as the legacy shared-state behavior.
        #[serde(default)]
        session: String,
    },

    /// A batch of backend commands to apply atomically. Batching
    /// matters: a single user-facing event often produces many
    /// backend calls (mounting a screen → 30+ create_/insert calls).
    Commands(Vec<Command>),

    /// Dev process is rebuilding the user crate. App freezes input
    /// dispatch and shows a subtle indicator. Followed by a fresh
    /// `Hello` once rebuild completes.
    Rebuilding,

    /// Dev process hit an error during rebuild / render. App displays
    /// the message; existing UI stays mounted but inert.
    Error { message: String },

    /// Theme swap. Includes re-resolved stylesheets so the app has
    /// updated styles before the dev side issues any new ApplyStyle.
    ThemeChanged {
        theme: WireTheme,
        styles: Vec<(StyleId, WireStyleRules)>,
    },

    /// Ask the client to capture its **real rendered surface** (native
    /// AppKit/UIKit/Android pixels) and reply with
    /// [`AppToDev::ScreenshotResult`] carrying the same `request_id`.
    /// This is the on-device counterpart to the server-side wgpu replay
    /// screenshot — it shows what the client is actually drawing. Only
    /// sent to clients that advertised
    /// [`AppToDev::Hello::supports_screenshot`].
    CaptureScreenshot { request_id: u64 },

    /// A dev-time **overlay patch**: static edits to one `ui!` site,
    /// applied without a rebuild.
    ///
    /// Sent only to a client that RUNS its own reactive runtime. In
    /// runtime-server mode the app runs in the sidecar, so the sidecar
    /// applies the patch to its own tree and the resulting backend calls
    /// reach every client as ordinary [`Commands`](DevToApp::Commands) —
    /// which is also what keeps a LATE-JOINING client correct, since
    /// those calls funnel through the recorder's single emit point and
    /// so update its scene mirror. Forwarding the patch instead would
    /// leave the mirror describing the unpatched tree, and the next
    /// client to connect would snapshot the old text.
    OverlayPatch { patch: WireOverlayPatch },

    /// Ask the client for `node`'s rect in **physical device-screen
    /// pixels** (`IntrospectionOps::device_frame`) and reply with
    /// [`AppToDev::DeviceFrameResult`] carrying the same `request_id`.
    /// Used by the Robot `get_device_frame` verb in runtime-server mode:
    /// the recorder has no real layout, so the on-screen pixel an
    /// OS-level injector should tap can only come from the client's real
    /// backend. `node` is the wire-side [`NodeId`] the client maps back
    /// to its native view.
    QueryDeviceFrame { request_id: u64, node: NodeId },
}

/// One node's window frame in logical px, as [`AppToDev::LaidOut`]
/// reports it (`IntrospectionOps::absolute_frame` on the client).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NodeFrame {
    pub node: NodeId,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Messages sent from the app to the dev process.
///
/// `#[non_exhaustive]`: a new message is a minor change for this crate.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub enum AppToDev {
    /// Sent once on connection.
    Hello {
        app_name: String,
        color_scheme: WireColorScheme,
        /// Web only: `Some(window.location.pathname)`. Lets the
        /// server reconcile its persisted nav stack with the URL
        /// the browser actually has after a reload. Native clients
        /// send `None`.
        #[serde(default)]
        initial_url: Option<String>,
        /// Self-description for the server's logs and the future
        /// session-picker dev tool. Never affects session assignment
        /// — that's purely a server-side decision (per-client vs
        /// shared, plus the assigned id). Clients should fill in as
        /// much as they reasonably know; the server tolerates default
        /// values for any field.
        #[serde(default)]
        identity: ClientIdentity,
        /// Initial viewport in CSS pixels (web: `window.innerWidth`
        /// / `innerHeight`; native: the root window's content size).
        /// The sidecar feeds this to `RecordingViewOps::frame(...)`
        /// so author code reading `page_ref.with(|h| h.frame())`
        /// gets a sensible answer per-session — without it, the
        /// recorder returns `None` and welcome's planet orbits fall
        /// back to a hardcoded 393×800 (wrong for any other
        /// browser size). `None` from older clients means "use the
        /// fallback".
        #[serde(default)]
        viewport: Option<WireViewport>,
        /// Whether this client's real backend can capture its rendered
        /// surface (`IntrospectionOps::supports_screenshot`). The server uses it
        /// to decide whether the `screenshot` Robot verb's `client` /
        /// `auto` source can be served by a real-surface capture or must
        /// fall back to the wgpu replay. `#[serde(default)]` → older
        /// clients report `false`.
        #[serde(default)]
        supports_screenshot: bool,
        /// Whether this client's real backend switches interaction
        /// states, breakpoints and container queries itself
        /// (`StyleOps::handles_states_natively` — a browser, through
        /// CSS). The session's recorder then reports the same, so the
        /// style engine hands it every overlay and the recorder ships
        /// them as [`Command::ApplyStyledVariants`]; otherwise the engine
        /// resolves states from [`AppToDev::StateChanged`] reports.
        /// `#[serde(default)]` → an older client reports `false`.
        #[serde(default)]
        native_style_states: bool,
        /// The client's display scale (device pixels per point,
        /// `runtime_shared::display_scale`). The session picks `srcset`
        /// candidates by it for a client that doesn't pick itself.
        /// `#[serde(default)]` → an older client reports `None` (1.0).
        #[serde(default)]
        display_scale: Option<f32>,
    },

    /// A user-driven event fired against a registered handler.
    Event {
        handler: HandlerId,
        args: EventArgs,
    },

    /// State bit transition for a node previously registered via
    /// [`Command::AttachStates`].
    StateChanged {
        node: NodeId,
        bit: WireStateBit,
        on: bool,
    },

    /// Platform color scheme changed mid-session.
    ColorSchemeChanged { scheme: WireColorScheme },

    /// User popped a navigator screen via a platform gesture (swipe,
    /// back button). Dev framework drops the matching scope.
    ScreenReleased { scope: ScopeId },

    /// Navigator depth changed (after push/pop/swipe-back/reset). Dev
    /// framework uses this to keep its NavState mirror in sync.
    NavigatorDepthChanged { navigator: NodeId, depth: u32 },

    /// The client's virtualizer asked for the row at `index`, showing
    /// item `key`, and gave it the empty `slot` the row is to fill. The
    /// dev side mounts the row (at the key's current index, when the data
    /// moved since) and answers with [`Command::VirtualizerAttachItem`]
    /// naming the same `slot`. `slot` is client-minted and unique per
    /// virtualizer.
    VirtualizerMountItem { virtualizer: NodeId, index: usize, key: u64, slot: u64 },

    /// The client's virtualizer released the row whose dev-side scope is
    /// `scope` (the one its `VirtualizerAttachItem` named).
    VirtualizerReleaseItem { virtualizer: NodeId, scope: ScopeId },

    /// A mounted row's measured main-axis size changed (Measured mode).
    VirtualizerMeasuredSize { virtualizer: NodeId, scope: ScopeId, size: f32 },

    /// The list scrolled to `(x, y)`; `at_end` is the client's
    /// `is_at_end()` after it. Drives the author's `on_scroll` and the
    /// dev-side handle's `scroll_offset()` / `is_at_end()`.
    VirtualizerScrolled { virtualizer: NodeId, x: f32, y: f32, at_end: bool },

    /// A scroll view's offset changed on the client, to `(x, y)` logical
    /// px (PROTOCOL_VERSION 37): the reader scrolled it, or a
    /// [`Command::SetNodeScroll`] moved it. The dev side keeps the last
    /// one as the node's `ScrollOps::node_scroll` (what a navigator reads
    /// to remember where a screen was left) and runs the author's
    /// `on_scroll`.
    ScrollViewScrolled { node: NodeId, x: f32, y: f32 },

    /// The client ran the layout pass after the batch that carried
    /// [`Command::ReportLayout`] `{ pass }` (PROTOCOL_VERSION 38), and
    /// these are the window frames, in logical px, of every node the dev
    /// side measures: each in-page anchor (`Command::SetAnchor`) and each
    /// scroll view. A node with no frame yet is left out. The dev side
    /// answers `IntrospectionOps::absolute_frame` from the latest report
    /// and then runs the work that waited for the pass
    /// (`LifecycleOps::after_next_layout_pass`): an anchor scroll, a
    /// navigator's second scroll-restore write.
    LaidOut { pass: u64, frames: Vec<NodeFrame> },

    /// The anchor's `on_start_reached` fired on the client.
    VirtualizerStartReached { virtualizer: NodeId },

    /// The anchor's `on_at_end` fired on the client with `at_end`.
    VirtualizerAtEnd { virtualizer: NodeId, at_end: bool },

    /// Request that the dev side advance its animation clock by
    /// `dt_ms` milliseconds and ship any resulting per-frame writes
    /// (`Command::SetAnimatedF32` / `SetAnimatedColor`) back. Cadence
    /// is **client-driven**: each browser/native client fires this
    /// from its own `requestAnimationFrame`-equivalent, supplying
    /// the wall-clock elapsed since its last frame. The dev side
    /// runs one `runtime_shared::animation::clock` tick per request
    /// and emits the produced commands through the normal broadcast
    /// path.
    ///
    /// Client-driven (vs. sidecar-self-paced) buys two things:
    /// 1. The dev side stops ticking when the client's tab is
    ///    backgrounded or throttled — no wasted CPU on the dev host.
    /// 2. Frame production matches frame paint 1:1 — no drift from
    ///    independent clocks producing visible double-frames or
    ///    skipped frames.
    ///
    /// In shared-session mode multiple clients drive the same
    /// session's clock; the server dedups (only the first
    /// `RequestFrame` per ~16ms window actually ticks). In per-client
    /// mode every session has its own client, so no dedup needed.
    RequestFrame { dt_ms: u32 },

    /// Viewport changed (resize, orientation change, devtools toggle).
    /// Sidecar updates its per-session viewport so subsequent
    /// `RecordingViewOps::frame(...)` calls return the new size and
    /// raf-driven positioning math re-centres correctly. Web sends
    /// from a `resize` event listener; native sends on window /
    /// trait collection changes.
    ///
    /// `display_scale` rides along (the client sends both whenever either
    /// changes); `#[serde(default)]` → `None` from an older client, which
    /// leaves the session's scale as it was.
    ViewportChanged {
        width: f32,
        height: f32,
        #[serde(default)]
        display_scale: Option<f32>,
    },

    /// The soft keyboard moved (PROTOCOL_VERSION 22): the height (logical
    /// px) of the app's root it covers once its animation settles, plus
    /// that animation's duration and cubic-bezier control points
    /// `[x1, y1, x2, y2]`. The client lays out against it locally (its
    /// backend already avoids the keyboard); this relays the value to the
    /// sidecar so author code's `keyboard_inset()` sees it — without it,
    /// keyboard-reactive author code is frozen at "hidden" under
    /// runtime-server dev while it works under `--local`. Sent by the
    /// native shells' `tick` and the web dev transport, on change only.
    KeyboardChanged { height: f32, duration_ms: u32, easing: [f32; 4] },

    /// The person used the app on the device (PROTOCOL_VERSION 23):
    /// `count` is the device's `runtime_shared::user_activity` tick count,
    /// already throttled there. Sent by the native shells' `tick` and the
    /// web dev transport when the count changed since the last one sent;
    /// the sidecar ticks author `user_activity()` once per message.
    UserActivity { count: u64 },

    /// Reply to [`DevToApp::CaptureScreenshot`]. Carries the same
    /// `request_id` so the server can correlate it with the blocked
    /// `screenshot` verb call. On success `png` is the encoded PNG and
    /// `error` is `None`; on failure `png` is `None` and `error` holds
    /// the reason (unsupported backend, no host root yet, etc.). `Vec<u8>`
    /// crosses the JSON codec as base64 — same as `WireAssetSource`.
    ScreenshotResult {
        request_id: u64,
        png: Option<Vec<u8>>,
        width: u32,
        height: u32,
        error: Option<String>,
    },

    /// Reply to [`DevToApp::QueryDeviceFrame`]. Carries the same
    /// `request_id` so the server correlates it with the blocked
    /// `get_device_frame` verb. `found` is `true` when the client's
    /// backend returned a rect (the node is laid out and the backend
    /// implements `device_frame`); then `x`/`y`/`width`/`height` are
    /// the **physical screen pixels**. `found = false` means the node
    /// has no device frame (not laid out, or backend returns `None`);
    /// `error` carries a reason for transport/lookup failures (unknown
    /// node id, etc.). `ViewportRect` isn't a wire type, so the rect is
    /// sent as flat fields and rebuilt on the server side.
    DeviceFrameResult {
        request_id: u64,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        found: bool,
        error: Option<String>,
    },

    /// Reply to [`Command::QueryFontMetrics`] with the same `id`: the
    /// client backend's metrics for that spec, `None` when it has no
    /// answer (a backend without text measurement).
    FontMetrics { id: u64, metrics: Option<WireFontMetrics> },

    /// App-side error. Lets dev surface backend panics.
    Error { message: String },
}

/// Wire mirror of `runtime_shared::ImageHints`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WireImageHints {
    /// `(url, descriptor)` pairs, in the author's order.
    #[serde(default)]
    pub srcset: Vec<(String, WireCandidateDescriptor)>,
    /// The HTML `sizes` value; only with `srcset`.
    #[serde(default)]
    pub sizes: Option<String>,
    /// `true` for `ImageLoading::Lazy`.
    #[serde(default)]
    pub lazy: bool,
    #[serde(default)]
    pub fetch_priority: WireFetchPriority,
    /// The author's intrinsic `(width, height)`.
    #[serde(default)]
    pub size: Option<(f32, f32)>,
}

/// Wire mirror of `runtime_shared::CandidateDescriptor`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum WireCandidateDescriptor {
    Width(u32),
    Density(f32),
}

/// Wire mirror of `runtime_shared::FetchPriority`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireFetchPriority {
    #[default]
    Auto,
    High,
    Low,
}

/// Initial viewport in CSS pixels, attached to [`AppToDev::Hello`].
/// Same shape as a [`ViewportChanged`](AppToDev::ViewportChanged) but
/// inside the connection handshake so the sidecar has a sane viewport
/// from frame zero — without this, the first raf tick would compute
/// positions against the 393×800 fallback before the resize listener
/// has a chance to send a corrective `ViewportChanged`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WireViewport {
    pub width: f32,
    pub height: f32,
}

/// Self-description a client sends in [`AppToDev::Hello`]. The server
/// uses it to attach human-readable context to log lines and to
/// surface in a future session-picker dev tool. Session assignment
/// itself doesn't consult this struct — it's metadata, not protocol.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClientIdentity {
    /// Platform the client is running on. Defaults to
    /// [`WirePlatform::Other`] when the client doesn't know or hasn't
    /// been updated to populate this.
    #[serde(default)]
    pub platform: WirePlatform,
    /// Free-form device label for display: "iPhone 15 Pro
    /// Simulator", "Pixel 9", "MacBook Air (M2)", "Chrome 132 on
    /// Linux". `None` is fine; the server falls back to
    /// `format!("{:?}", platform)` for log lines.
    #[serde(default)]
    pub device_label: Option<String>,
}

/// Closed enum mirror of the platforms that can host an runtime-server client.
/// Used for log/display only — never affects server logic. New
/// variants land here as new platforms get an runtime-server client; the
/// `#[serde(other)]` catch-all keeps older servers tolerant of newer
/// clients that name an unknown platform.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WirePlatform {
    Web,
    Ios,
    Android,
    MacOs,
    Linux,
    Windows,
    /// Catch-all for an unknown platform. Default for old clients
    /// that don't fill the field in.
    #[default]
    #[serde(other)]
    Other,
}

/// Argument bundle for a fired handler. Keeps the wire types small
/// without requiring per-handler argument-type tagging.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EventArgs {
    Unit,
    Bool(bool),
    Float(f32),
    String(String),
    /// A focusable view's key down or up ([`Command::InstallViewKeyHandlers`]).
    Key(WireKeyEvent),
    /// Text put into a focusable view ([`Command::InstallViewTextHandler`]).
    Text(WireTextEvent),
}

/// Wire mirror of `runtime_shared::KeyEvent` as a focusable view hears it
/// (its selection offsets are always `0`, so they don't cross).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireKeyEvent {
    pub key: String,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
    pub composing: bool,
    /// `runtime_shared::primitives::key::KeySource::SoftKeyboard`.
    pub soft_keyboard: bool,
}

/// Wire mirror of `runtime_shared::TextEvent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireTextEvent {
    pub text: String,
    pub source: WireTextEventSource,
}

/// Wire mirror of `runtime_shared::TextEventSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireTextEventSource {
    Typed,
    Ime,
    Paste,
    Dictation,
}

// ---------------------------------------------------------------------------
// Commands — the meat of the protocol.
// ---------------------------------------------------------------------------

/// One command corresponds to one (or one cluster of) capability-trait
/// method call(s) on the dev side. Variants are roughly grouped:
/// create_, insert, update_, apply_, release_, plus the navigator /
/// virtualizer / overlay control planes.
///
/// Add a variant when the framework adds a primitive or extends an
/// existing primitive's mutation surface. Wire bumps are cheap in
/// dev-mode-only land; both sides ship from the same commit.
///
/// `#[non_exhaustive]`: a new command is a minor change for this crate.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Command {
    // --- Create commands: every primitive's `create_*` ---
    //
    // Every Create* variant carries an `a11y: WireAccessibilityProps`
    // so the app-side replayer can pass the matching
    // `AccessibilityProps` into the wrapped backend's `create_*`.
    // `#[serde(default)]` lets older recordings (which were emitted
    // before WIRE_VERSION=3) deserialize as `Default::default()`. New
    // emissions always carry the field.
    CreateView {
        id: NodeId,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    CreateText {
        id: NodeId,
        content: String,
        #[serde(default)]
        a11y: WireAccessibilityProps,
        /// `text(selectable = true)`: the device creates it through
        /// `TextOps::create_selectable_text`. Defaults to `false` for
        /// recordings made before the field existed.
        #[serde(default)]
        selectable: bool,
    },
    CreateButton {
        id: NodeId,
        label: String,
        on_click: HandlerId,
        leading_icon: Option<WireIconData>,
        trailing_icon: Option<WireIconData>,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    CreatePressable {
        id: NodeId,
        on_click: HandlerId,
        #[serde(default)]
        a11y: WireAccessibilityProps,
        /// `true` for a press-down pressable (`PressActivation::Down`): the
        /// client mounts it through `create_pressable_on_down`. Defaults to
        /// `false` (release) for recordings made before the field existed.
        #[serde(default)]
        on_down: bool,
    },
    CreateReactiveAnchor {
        id: NodeId,
    },
    CreateImage {
        id: NodeId,
        src: String,
        alt: Option<String>,
        #[serde(default)]
        a11y: WireAccessibilityProps,
        /// The image's hints (`srcset`, loading, intrinsic size), when it
        /// has any: the client creates through `create_image_hinted`, so
        /// a browser gets them before `src`. [`Command::UpdateImageHints`]
        /// folds in here for a late-joining client.
        #[serde(default)]
        hints: Option<WireImageHints>,
    },
    CreateIcon {
        id: NodeId,
        data: WireIconData,
        color: Option<WireColor>,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    CreateTextInput {
        id: NodeId,
        initial_value: String,
        placeholder: Option<String>,
        on_change: HandlerId,
        /// Mask the entered text (password entry). `#[serde(default)]` keeps
        /// older recordings (without the field) deserializing as `false`.
        #[serde(default)]
        secure: bool,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    /// Multi-line text-entry primitive — mirrors `CreateTextInput` but
    /// produces a backend node that renders newlines and (typically)
    /// resizes vertically. Key-intercept (`on_key_down`) plumbing isn't
    /// yet on the wire; framework drops it on the recorder side until
    /// the runtime-server protocol grows a key-event reverse channel.
    CreateTextArea {
        id: NodeId,
        initial_value: String,
        placeholder: Option<String>,
        /// Soft-wrap long lines (default) vs. unwrapped code-editor
        /// scroll. Defaults to `true` for v9-and-earlier senders.
        #[serde(default = "wire_true")]
        wrap: bool,
        /// Autogrow floor in text lines (`None` floors at one line).
        /// Absent for pre-row-bounds senders → `None` (default).
        #[serde(default)]
        min_rows: Option<u32>,
        /// Autogrow cap in text lines (`None` grows unbounded). The
        /// client backend converts rows→px from its real font metrics.
        #[serde(default)]
        max_rows: Option<u32>,
        on_change: HandlerId,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    /// Third-party primitive node. Only `type_name` crosses
    /// the wire because the underlying `Rc<dyn Any>` props are arbitrary
    /// Rust types with no serialization contract. Clients that have
    /// registered an external factory under `type_name` may consult it
    /// to render a sensible default; clients that haven't render an
    /// empty placeholder so the tree stays well-formed.
    CreateExternal {
        id: NodeId,
        type_name: String,
        /// Serialized payload from the SDK's registered external serde
        /// ([`register_external_serde`]). Empty for sentinel
        /// externals that register no serde (e.g. the drawer
        /// sidebar-adopt) — the client then renders the not-available
        /// placeholder. Non-empty → the client deserializes it back to a
        /// concrete payload and dispatches to its real handler.
        #[serde(default)]
        payload: Vec<u8>,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    CreateToggle {
        id: NodeId,
        initial_value: bool,
        on_change: HandlerId,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    CreateSlider {
        id: NodeId,
        initial_value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: HandlerId,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    CreateScrollView {
        id: NodeId,
        horizontal: bool,
        /// A two-axis scroller (`ScrollAxis::Both`); `horizontal` is then
        /// `false`. Defaulted, so a peer that predates it reads every
        /// scroller as one-axis.
        #[serde(default)]
        both_axes: bool,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    CreateActivityIndicator {
        id: NodeId,
        size: WireActivityIndicatorSize,
        color: Option<WireColor>,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    CreateLink {
        id: NodeId,
        route: String,
        url: String,
        kind: WireNavKind,
        on_activate: HandlerId,
        /// `true` ⇒ external (off-app) link. The replay client
        /// reconstructs it via `LinkConfig { external: true, .. }` so
        /// the web backend lets the browser navigate. `#[serde(default)]`
        /// keeps older payloads (no field) deserializing as in-app.
        #[serde(default)]
        external: bool,
        /// The resolved `LinkConfig::new_tab`: the web backend writes
        /// `target="_blank"` and leaves the click to the browser.
        #[serde(default)]
        new_tab: bool,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    CreatePortal {
        id: NodeId,
        target: WirePortalTarget,
        on_dismiss: Option<HandlerId>,
        trap_focus: bool,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    /// GPU surface. The render closures are bound app-locally by
    /// name — the dev side carries no GPU code. This is the one
    /// place where the wire "handler" resolves to an app-side
    /// registration rather than a dev-side closure.
    CreateGraphics {
        id: NodeId,
        renderer: String,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },
    CreateVirtualizer {
        id: NodeId,
        overscan: f32,
        #[serde(default)]
        layout: WireVirtualLayout,
        initial_size: WireItemSize,
        initial_keys: Vec<u64>,
        #[serde(default)]
        a11y: WireAccessibilityProps,
        /// The author's data has change detection (`flat_list`'s
        /// `T: PartialEq`): [`Command::VirtualizerDataChanged`]'s
        /// `changed` is meaningful, and the client's virtualizer gets an
        /// `item_changed`.
        #[serde(default)]
        item_diff: bool,
    },
    CreateNavigator {
        id: NodeId,
        initial_route: String,
        initial_path: String,
        #[serde(default)]
        a11y: WireAccessibilityProps,
    },

    // --- Tree mutation ---
    Insert {
        parent: NodeId,
        child: NodeId,
    },
    InsertMany {
        parent: NodeId,
        children: Vec<NodeId>,
    },
    ClearChildren {
        node: NodeId,
    },

    // --- Reactive updates ---
    UpdateText {
        node: NodeId,
        content: String,
    },
    UpdateButtonLabel {
        node: NodeId,
        label: String,
    },
    UpdateImageSrc {
        node: NodeId,
        src: String,
    },
    /// Update an existing link's `url` (`<a href>`). Emitted when `url`
    /// is a live source; mirrors `UpdateImageSrc`. Folds into the
    /// snapshot `CreateLink` so a late-joining client renders the current
    /// href.
    UpdateLinkUrl {
        node: NodeId,
        url: String,
    },
    /// Replace an image's hints (PROTOCOL_VERSION 35): its reactive
    /// `srcset` or intrinsic size changed.
    UpdateImageHints {
        node: NodeId,
        hints: WireImageHints,
    },
    /// Update an existing image's `alt` text in place. Emitted when `alt`
    /// is a live source; mirrors `UpdateImageSrc`. `None` clears the alt.
    UpdateImageAlt {
        node: NodeId,
        alt: Option<String>,
    },
    UpdateIconColor {
        node: NodeId,
        color: WireColor,
    },
    /// Swap an existing icon's geometry (viewbox + paths + fill rule +
    /// filled) in place. Emitted when `data` is a live source; mirrors
    /// `UpdateIconColor`. Folds into the snapshot `CreateIcon`.
    UpdateIconData {
        node: NodeId,
        data: WireIconData,
    },
    UpdateIconStroke {
        node: NodeId,
        progress: f32,
    },
    AnimateIconStroke {
        node: NodeId,
        from: f32,
        to: f32,
        duration_ms: u32,
        easing: WireEasing,
        infinite: bool,
        autoreverses: bool,
    },

    /// Per-frame animation tick — scalar family. Mirrors
    /// `AnimationOps::set_animated_f32`. Emitted by the dev-side
    /// `WireRecordingBackend` every time the sidecar's animation
    /// clock fires an `AnimatedValue::bind` callback that writes a
    /// scalar (`Opacity`, `TranslateX`, `RotateZ`, `ZIndex`, …).
    /// Apply on the client by dispatching to the wrapped backend's
    /// `set_animated_f32(node, prop, value)`.
    ///
    /// High-frequency: 60fps × N animated props per scene. The wire
    /// can batch (multiple per `DevToApp::Commands` frame) but each
    /// individual tick still ships one variant — there's no
    /// further-coalescing within a single frame, since the prop +
    /// value tuple is already the minimum representable update.
    SetAnimatedF32 {
        node: NodeId,
        prop: WireAnimProp,
        value: f32,
    },

    /// Per-frame animation tick — color family. Mirrors
    /// `AnimationOps::set_animated_color`. `value` is sRGB
    /// `[r, g, b, a]` with channels in `0..=1`. See
    /// [`Command::SetAnimatedF32`] for the surrounding contract.
    SetAnimatedColor {
        node: NodeId,
        prop: WireAnimProp,
        value: [f32; 4],
    },
    UpdateTextInputValue {
        node: NodeId,
        value: String,
    },
    /// Toggle an existing text input's secure-entry (mask) mode. Emitted
    /// when `secure` is a live source; mirrors `UpdateTextInputValue`.
    UpdateTextInputSecure {
        node: NodeId,
        secure: bool,
    },
    /// Update an existing text input's placeholder. Emitted when
    /// `placeholder` is a live source; mirrors `UpdateTextInputValue`.
    UpdateTextInputPlaceholder {
        node: NodeId,
        placeholder: Option<String>,
    },
    /// Set an existing text input's soft-keyboard hint (PROTOCOL_VERSION
    /// 24). Emitted once after `CreateTextInput` for a static non-default
    /// kind, and per change of a live one — the vocabulary's
    /// `update_text_input_keyboard` op, verbatim. A separate command
    /// rather than a `CreateTextInput` field because that is what the op
    /// is; the scene model replays it after the create in a snapshot.
    UpdateTextInputKeyboard {
        node: NodeId,
        keyboard: WireKeyboardKind,
    },
    /// Set whether an existing text input may show in a screen share
    /// (PROTOCOL_VERSION 29): the vocabulary's
    /// `update_text_input_content_sensitivity` op, verbatim. Replayed after
    /// the create in a snapshot, like `UpdateTextInputKeyboard`.
    UpdateTextInputContentSensitivity {
        node: NodeId,
        sensitivity: WireContentSensitivity,
    },
    /// Set what an existing text input's soft-keyboard return key says
    /// (PROTOCOL_VERSION 30): the vocabulary's `update_text_input_return_key`
    /// op, verbatim. Replayed after the create in a snapshot, like
    /// `UpdateTextInputKeyboard`.
    UpdateTextInputReturnKey {
        node: NodeId,
        key: WireReturnKey,
    },
    /// Hide or show a mounted portal without tearing it down
    /// (PROTOCOL_VERSION 31): the vocabulary's `set_portal_hidden` op,
    /// verbatim, sent when the portal's screen goes behind the one shown
    /// and when it comes back. A hidden portal is neither drawn nor
    /// hit-tested. Replayed after the create in a snapshot, like
    /// `UpdateTextInputKeyboard`.
    SetPortalHidden {
        node: NodeId,
        hidden: bool,
    },
    /// Set an existing text input's placeholder ink (PROTOCOL_VERSION 27;
    /// `None`: the toolkit's own) — the vocabulary's
    /// `update_text_input_placeholder_color` op, verbatim. Replayed after
    /// the create in a snapshot, like `UpdateTextInputKeyboard`.
    UpdateTextInputPlaceholderColor {
        node: NodeId,
        color: Option<WireColor>,
    },
    /// The text area's `UpdateTextInputPlaceholderColor`.
    UpdateTextAreaPlaceholderColor {
        node: NodeId,
        color: Option<WireColor>,
    },
    UpdateTextAreaValue {
        node: NodeId,
        value: String,
    },
    UpdateToggleValue {
        node: NodeId,
        value: bool,
    },
    UpdateSliderValue {
        node: NodeId,
        value: f32,
    },
    /// Update an existing activity indicator's `size` in place. Emitted
    /// when `size` is a live source; mirrors `UpdateSliderValue`. Folds
    /// into the snapshot `CreateActivityIndicator`.
    UpdateActivityIndicatorSize {
        node: NodeId,
        size: WireActivityIndicatorSize,
    },
    SetDisabled {
        node: NodeId,
        disabled: bool,
    },

    // --- A focusable view (`view(focusable, on_key_down, on_key_up,
    // on_text, on_focus_change)`, `ViewHandle::focus` / `blur`) ---
    /// `InputOps::set_focusable`, latest-wins per node.
    SetFocusable {
        node: NodeId,
        focusable: bool,
    },
    /// `InputOps::install_key_handlers`. Each handler takes
    /// [`EventArgs::Key`]. The outcome can't cross back in time to stop
    /// the client's default, so the client prevents by policy: while a
    /// view with a `down` handler holds focus, every key's default is
    /// prevented except Tab, a chord with Ctrl or Meta (the platform's
    /// shortcuts: copy, paste, …), and a key inside an input method's
    /// composition. A typed character therefore reaches `on_text` from the
    /// app side, when the app's `on_key_down` does not prevent it.
    InstallViewKeyHandlers {
        node: NodeId,
        down: Option<HandlerId>,
        up: Option<HandlerId>,
    },
    /// `InputOps::install_text_handler`; the handler takes
    /// [`EventArgs::Text`].
    InstallViewTextHandler {
        node: NodeId,
        handler: HandlerId,
    },
    /// `InputOps::install_own_focus_handler`; the handler takes
    /// [`EventArgs::Bool`].
    InstallOwnFocusHandler {
        node: NodeId,
        handler: HandlerId,
    },
    /// `ViewHandle::focus` on a view. Transient: not replayed in a
    /// snapshot.
    FocusView {
        node: NodeId,
    },
    /// `ViewHandle::blur` on a view. Transient.
    BlurView {
        node: NodeId,
    },

    // --- Safe area ---
    /// Author opted a `view` into safe-area padding via
    /// `.safe_area(sides)`. `sides` is the `SafeAreaSides` bitflag as a
    /// raw byte. ONLY the opt-in crosses — not resolved inset values: the
    /// dev side (recorder) is headless and has no device insets, so the
    /// CLIENT backend resolves the real platform inset when it replays
    /// this (and re-applies on its own insets-signal change for rotation).
    ApplySafeAreaPadding {
        node: NodeId,
        sides: u8,
    },
    /// `scroll_view` variant of [`Self::ApplySafeAreaPadding`] —
    /// contentInset semantics (background bleeds edge-to-edge, content
    /// origin insets) rather than outer padding.
    ApplyScrollViewSafeAreaInset {
        node: NodeId,
        sides: u8,
    },
    /// The node is a `keyboard_avoiding_view` (PROTOCOL_VERSION 22).
    /// Only the opt-in crosses: the CLIENT backend observes its own soft
    /// keyboard and moves the view with the platform's keyboard animation.
    /// `behavior`: 0 = Padding, 1 = Translate.
    MarkKeyboardAvoiding {
        node: NodeId,
        behavior: u8,
        animated: bool,
    },

    /// `view(keeps_keyboard = true)` (PROTOCOL_VERSION 41): the client
    /// backend applies it to its own tap-outside keyboard dismissal.
    MarkKeepsKeyboard {
        node: NodeId,
    },

    // --- Styles ---
    /// Register a style under an id. Subsequent ApplyStyle commands
    /// reference by id. Sent before any ApplyStyle that uses it.
    RegisterStyle {
        id: StyleId,
        rules: WireStyleRules,
    },
    /// Drop a previously-registered style.
    UnregisterStyle {
        id: StyleId,
    },
    /// Apply a registered style to a node.
    ApplyStyle {
        node: NodeId,
        style: StyleId,
    },
    /// Apply a base style plus state overlays.
    ApplyStyledStates {
        node: NodeId,
        base: StyleId,
        overlays: Vec<(WireStateBit, StyleId)>,
    },
    /// Apply a base style plus every overlay axis, for the client's
    /// backend to switch between itself (PROTOCOL_VERSION 25). Mirrors
    /// `StyleOps::apply_styled_variants`.
    ///
    /// Only emitted to a client that reported
    /// [`AppToDev::Hello::native_style_states`] — a browser, whose CSS
    /// owns `:hover` / `:active` / `:focus-visible`, `@media` and
    /// `@container`. Such a client never reports state changes (its
    /// `attach_states` is a no-op), so the event-driven path
    /// ([`Command::AttachStates`] + [`AppToDev::StateChanged`]) would
    /// leave every state overlay dark, and container overlays can only
    /// resolve where the container's width is known.
    ///
    /// Each state overlay carries its full bit set: an overlay keyed on
    /// `HOVERED | FOCUSED` applies only while both hold, which a list of
    /// single bits cannot say.
    ApplyStyledVariants {
        node: NodeId,
        base: StyleId,
        states: Vec<(Vec<WireStateBit>, StyleId)>,
        breakpoints: Vec<(WireBreakpoint, StyleId)>,
        /// `(min container width in px, style)`, ascending.
        containers: Vec<(f32, StyleId)>,
    },
    /// Mark the node as a container-query containment context
    /// (PROTOCOL_VERSION 25). Mirrors `StyleOps::mark_container`; only
    /// meaningful alongside [`Command::ApplyStyledVariants`].
    MarkContainer {
        node: NodeId,
    },
    /// Name the node as an in-page anchor (PROTOCOL_VERSION 36). Mirrors
    /// `ViewOps::set_anchor`: a web client writes it as the element's
    /// `id`. The anchor lookup a `#name` scroll uses lives in the app's
    /// vocabulary, not on the wire.
    SetAnchor {
        node: NodeId,
        name: String,
    },
    /// The gap kept above an anchor when it is scrolled to, logical px
    /// (PROTOCOL_VERSION 36). Mirrors `ViewOps::set_scroll_margin_top`.
    SetScrollMarginTop {
        node: NodeId,
        px: f32,
    },
    /// The band at a scroll view's top an anchor scroll keeps clear,
    /// logical px (PROTOCOL_VERSION 36). Mirrors
    /// `ScrollOps::set_scroll_padding_top`.
    SetScrollPaddingTop {
        node: NodeId,
        px: f32,
    },
    // Updates for props that may be live (PROTOCOL_VERSION 39). Each
    // mirrors the `*Ops` method of the same name, and a reconnect snapshot
    // carries the latest value of each.
    /// `ScrollOps::observe_scroll_end` (PROTOCOL_VERSION 40): watch the
    /// scroller for the reader arriving within `threshold` logical px of
    /// its end; the client reports each arrival as an `Event` for `on_end`.
    ObserveScrollEnd {
        node: NodeId,
        horizontal: bool,
        threshold: f32,
        on_end: HandlerId,
    },
    /// `ScrollOps::update_scroll_end_threshold` (PROTOCOL_VERSION 40), sent
    /// only for a node with an [`Command::ObserveScrollEnd`]. A reconnect
    /// snapshot folds it into that command.
    UpdateScrollEndThreshold {
        node: NodeId,
        px: f32,
    },
    /// `InputOps::set_preserves_focus`.
    SetPreservesFocus {
        node: NodeId,
        preserve: bool,
    },
    /// `PressableOps::set_pressable_activation`. The client rewires with the
    /// press it built from the node's `CreatePressable`.
    SetPressableActivation {
        node: NodeId,
        on_down: bool,
    },
    /// `SafeAreaOps::update_keyboard_avoiding`, encoded as
    /// `MarkKeyboardAvoiding` is.
    UpdateKeyboardAvoiding {
        node: NodeId,
        behavior: u8,
        animated: bool,
    },
    /// `VirtualizerOps::update_virtualizer_layout`.
    UpdateVirtualizerLayout {
        node: NodeId,
        overscan: f32,
        layout: WireVirtualLayout,
    },
    /// `VirtualizerOps::update_virtualizer_start_threshold`.
    UpdateVirtualizerStartThreshold {
        node: NodeId,
        px: f32,
    },
    /// `TextInputOps::update_text_area_placeholder`.
    UpdateTextAreaPlaceholder {
        node: NodeId,
        placeholder: Option<String>,
    },
    /// `TextInputOps::update_text_area_layout`.
    UpdateTextAreaLayout {
        node: NodeId,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
    },
    /// `SliderOps::update_slider_range`. An `UpdateSliderValue` follows,
    /// since the old range may have clamped the value.
    UpdateSliderRange {
        node: NodeId,
        min: f32,
        max: f32,
        step: Option<f32>,
    },
    /// `ActivityIndicatorOps::update_activity_indicator_color`.
    UpdateActivityIndicatorColor {
        node: NodeId,
        color: Option<WireColor>,
    },
    /// `TextOps::set_text_selectable`.
    SetTextSelectable {
        node: NodeId,
        selectable: bool,
    },
    /// `ButtonOps::update_button_icons`.
    UpdateButtonIcons {
        node: NodeId,
        leading_icon: Option<WireIconData>,
        trailing_icon: Option<WireIconData>,
    },
    /// `LinkOps::update_link_new_tab`.
    UpdateLinkNewTab {
        node: NodeId,
        new_tab: bool,
    },
    /// `PortalOps::update_portal_target`, the target collapsed as
    /// `CreatePortal`'s is.
    UpdatePortalTarget {
        node: NodeId,
        target: WirePortalTarget,
    },
    /// `PortalOps::update_portal_trap_focus`.
    UpdatePortalTrapFocus {
        node: NodeId,
        trap_focus: bool,
    },
    /// Move a scroll view to offset `(x, y)`, logical px
    /// (PROTOCOL_VERSION 37). Mirrors `ScrollOps::set_node_scroll`: a
    /// navigator starting a screen at its top or restoring the offset a
    /// history entry was left at. The client's backend clamps it to the
    /// scrollable range and reports where it landed with
    /// [`AppToDev::ScrollViewScrolled`]. An action, not state: a
    /// reconnect snapshot doesn't replay it.
    SetNodeScroll {
        node: NodeId,
        x: f32,
        y: f32,
    },
    /// After the layout pass that follows this batch, answer with
    /// [`AppToDev::LaidOut`] carrying `pass` (PROTOCOL_VERSION 38). Sent
    /// only while dev-side work waits for a pass
    /// (`LifecycleOps::after_next_layout_pass`), at most once per batch.
    /// An action, not state: a reconnect snapshot doesn't replay it.
    ReportLayout {
        pass: u64,
    },
    /// Hook up native state events for the node (hover, press,
    /// focus). The app reports state transitions via
    /// [`AppToDev::StateChanged`].
    AttachStates {
        node: NodeId,
    },
    OnNodeUnstyled {
        node: NodeId,
    },

    // --- Presence transforms ---
    ApplyPresence {
        node: NodeId,
        state: WirePresenceState,
        transition: Option<(u32, WireEasing)>,
    },

    // --- Navigator control plane ---
    NavigatorAttachInitial {
        navigator: NodeId,
        screen: NodeId,
        scope: ScopeId,
        options: WireScreenOptions,
    },
    NavigatorPush {
        navigator: NodeId,
        screen: NodeId,
        scope: ScopeId,
        options: WireScreenOptions,
        /// URL of the screen being pushed. Drives `history.pushState`
        /// on web; informational on native.
        #[serde(default)]
        url: String,
        /// `true` when the server is rebuilding stack state after a
        /// reconnect (the screens were already there before the
        /// rebuild). Web backends MUST NOT call `history.pushState`
        /// in this case — the browser already has the URL and the
        /// history entries. Native backends ignore this flag.
        #[serde(default)]
        restore: bool,
    },
    NavigatorPop {
        navigator: NodeId,
        count: u32,
    },
    NavigatorReplace {
        navigator: NodeId,
        screen: NodeId,
        scope: ScopeId,
        options: WireScreenOptions,
        #[serde(default)]
        url: String,
        #[serde(default)]
        restore: bool,
    },
    NavigatorReset {
        navigator: NodeId,
        screen: NodeId,
        scope: ScopeId,
        options: WireScreenOptions,
        #[serde(default)]
        url: String,
        #[serde(default)]
        restore: bool,
    },
    /// Switch a select-style (swap) navigator to a different mounted
    /// screen without tearing down the rest of the stack. Mirrors a
    /// stack-`Push` payload but the client side dispatches
    /// `NavCommand::Select` instead. Kept distinct from
    /// `NavigatorReset` so SceneModel's snapshot doesn't treat a select
    /// swap as a full stack reset and drop persisted state on the same
    /// navigator.
    NavigatorSelect {
        navigator: NodeId,
        screen: NodeId,
        scope: ScopeId,
        options: WireScreenOptions,
        #[serde(default)]
        url: String,
    },
    /// Attach a pre-built layout subtree to a navigator. Web-only
    /// semantically — the recording backend invokes the author's
    /// `.layout(...)` closure, emits the resulting subtree's
    /// `CreateView`/`Insert`/`ApplyStyle` commands like any other tree,
    /// then emits this command to tell the wire client which built
    /// node is the layout root (inserted into the navigator's
    /// container) and which node is the outlet (where subsequent
    /// screen attaches land). Backends that don't render through a
    /// layout (iOS/Android/Roku) treat this as a no-op.
    AttachNavigatorLayout {
        navigator: NodeId,
        root: NodeId,
        outlet: NodeId,
    },
    ApplyNavigatorHeaderStyle {
        navigator: NodeId,
        style: StyleId,
    },
    ApplyNavigatorTitleStyle {
        navigator: NodeId,
        style: StyleId,
    },
    ApplyNavigatorButtonStyle {
        navigator: NodeId,
        style: StyleId,
    },
    ApplyNavigatorBodyStyle {
        navigator: NodeId,
        style: StyleId,
    },

    // --- Virtualizer control plane ---
    /// The list's data changed: the keys and sizes now, and the keys
    /// whose live row was rendered from an item that has since changed
    /// (empty unless the create said `item_diff`). The client updates its
    /// copies, then calls its backend's `virtualizer_data_changed`.
    VirtualizerDataChanged {
        node: NodeId,
        keys: Vec<u64>,
        size: WireItemSize,
        #[serde(default)]
        changed: Vec<u64>,
    },
    /// Reply to an `AppToDev::VirtualizerMountItem`: the row built for
    /// `slot` is `child`, owned by dev-side `scope`.
    VirtualizerAttachItem {
        virtualizer: NodeId,
        slot: u64,
        child: NodeId,
        scope: ScopeId,
    },
    /// `VirtualizerOps::configure_virtualizer_anchor`. The callbacks stay
    /// on the dev side: `on_start_reached` / `on_at_end` say which ones
    /// the client reports back (`AppToDev::VirtualizerStartReached` /
    /// `VirtualizerAtEnd`).
    ConfigureVirtualizerAnchor {
        node: NodeId,
        anchor: WireListAnchor,
        start_reached_threshold: f32,
        on_start_reached: bool,
        on_at_end: bool,
    },
    /// `VirtualizerOps::set_virtualizer_content_inset`.
    SetVirtualizerContentInset {
        node: NodeId,
        start: f32,
        end: f32,
    },
    /// `VirtualizerHandle::scroll_to_index`.
    VirtualizerScrollToIndex {
        node: NodeId,
        index: usize,
    },
    /// `VirtualizerHandle::scroll_to`.
    VirtualizerScrollTo {
        node: NodeId,
        x: f32,
        y: f32,
    },
    /// `VirtualizerHandle::scroll_to_end`.
    VirtualizerScrollToEnd {
        node: NodeId,
    },
    /// `VirtualizerHandle::hold_leading`.
    VirtualizerHoldLeading {
        node: NodeId,
        key: u64,
    },

    // --- Lifecycle ---
    /// Terminal command emitted by the recorder's final `finish(root)`
    /// call. App applies any remaining flush work and marks the
    /// initial mount complete.
    Finish {
        root: NodeId,
    },
    /// Release a node and any backend-side state: the dev side's
    /// release hook for a virtualizer, graphics surface, portal or
    /// external fired. One node; a discarded subtree is
    /// [`Command::ReleaseSubtree`].
    ReleaseNode {
        node: NodeId,
    },
    /// The scene discarded the subtree under `root` for good
    /// (`Host::release_subtree`: a left navigator screen, a swapped
    /// `when`/`switch` branch, a removed list row, a scrolled-away grid
    /// cell, a closed overlay). PROTOCOL_VERSION 28.
    ///
    /// `nodes` is every node of the subtree, `root` included, as the
    /// recorder's scene model had it assembled at the release. The
    /// client hands `root` to its backend's `release_subtree`, then
    /// forgets every listed node: its node table holds a backend handle
    /// per node, and on web that handle alone keeps the detached element
    /// (and everything under it) from being collected.
    ///
    /// The recorder sends this after the commands of the update that
    /// discarded the subtree (its scopes' teardown still names these
    /// nodes), so it is the last command about any of them.
    ReleaseSubtree {
        root: NodeId,
        nodes: Vec<NodeId>,
    },
    /// Apply a freshly resolved theme's tokens. Backends with
    /// runtime variable stores (web's CSS custom properties) update
    /// in place; others ignore.
    InstallThemeVariables {
        tokens: Vec<WireTokenEntry>,
    },

    // --- Assets ---
    /// Register a static asset (font / image / etc.) under `id`. Sent
    /// before any command (typeface, style, image primitive) that
    /// references the asset. The app side caches by id; subsequent
    /// references resolve through the cache. Bytes ride inline for
    /// `WireAssetSource::Embedded`; `Bundled` paths and `Remote` URLs
    /// are resolved by the app-side backend.
    RegisterAsset {
        id: AssetId,
        kind: WireAssetTag,
        source: WireAssetSource,
    },
    /// Drop a previously-registered asset. Mirror of
    /// [`Command::UnregisterStyle`]; cache-bounded backends evict.
    UnregisterAsset {
        id: AssetId,
        kind: WireAssetTag,
    },
    /// Register a typeface (font family with a weight/style table).
    /// Sent after the per-face assets have been registered. Styles then
    /// name the family by [`TypefaceId`] through
    /// [`WireFontFamily::Typeface`] in `WireStyleRules::font_family`.
    RegisterTypeface {
        id: TypefaceId,
        family_name: String,
        faces: Vec<WireTypefaceFace>,
        fallback: WireSystemFallback,
    },
    UnregisterTypeface {
        id: TypefaceId,
    },

    // --- Accessibility ---
    /// Replace the accessibility prop bag on an existing node. Mirrors
    /// `A11yOps::update_accessibility(&node, &props, inferred_role)` —
    /// emitted when any field of the resolved [`AccessibilityProps`]
    /// changes for a mounted node.
    ///
    /// `inferred_role` is the primitive's default role
    /// (`runtime_shared::accessibility::default_role`). Backends fall
    /// back to it when `a11y.role.is_none()`.
    ///
    /// [`AccessibilityProps`]: WireAccessibilityProps
    UpdateAccessibility {
        id: NodeId,
        a11y: WireAccessibilityProps,
        inferred_role: Option<WireRole>,
    },

    /// Imperative live-region announcement. Mirrors
    /// `A11yOps::announce_for_accessibility(msg, priority)` — no node
    /// target, just a one-shot post into the platform's AX subsystem.
    AnnounceForAccessibility {
        msg: String,
        priority: WireLiveRegionPriority,
    },

    // --- Host surface / document chrome ---
    //
    // These mirror capability methods that theme the surface *around* the
    // rendered tree (or the host document) rather than a node. The
    // recorder resolves any `Tokenized<Color>` to a concrete literal
    // dev-side (the wire only carries literals); the theme SDK re-emits on
    // theme swap so the client re-themes. Each is persisted as latest in
    // the `SceneModel` and replayed in a late-joining client's snapshot.
    /// Theme the host surface behind the rendered tree — web `<html>`/
    /// `<body>`, iOS `UIWindow`, Android decor view, the wgpu clear color.
    /// Mirrors `AppEnvOps::set_app_background`.
    SetAppBackground {
        color: WireColor,
    },

    /// The document-root default text font (PROTOCOL_VERSION 19).
    ///
    /// Mirrors `StyleOps::apply_default_text_font`. Not a style on a
    /// node: the theme declares ONE inheritable family on the document
    /// root, and every node that does not name its own inherits it.
    ///
    /// `None` clears it. Without this command the recorder would take the
    /// trait's no-op: statically-sheeted text still looks right (the font
    /// folds into `StyleRules.font_family` on that path) but every
    /// reactively-styled node falls back to the browser default, so a
    /// wire-mode page renders in two fonts.
    SetDefaultTextFont {
        #[serde(default)]
        font: Option<WireFontFamily>,
    },

    /// Theme the platform scrollbar where the backend supports it.
    /// Mirrors `AppEnvOps::set_scrollbar_theme`. Both colors resolved
    /// dev-side.
    SetScrollbarTheme {
        thumb: WireColor,
        track: WireColor,
    },

    /// Declare page-level metadata (title / description / OG image /
    /// canonical URL) for the screen just built. Mirrors
    /// `AppEnvOps::set_page_metadata`.
    SetPageMetadata {
        meta: WirePageMetadata,
    },

    /// Register a raw CSS stylesheet to ship once (navigator chrome,
    /// third-party registry handlers). Mirrors `DocumentOps::register_raw_css`;
    /// backends may dedupe identical sheets.
    RegisterRawCss {
        css: String,
    },

    /// Ask the client for the metrics of `spec` as its backend's `text`
    /// lays it out (`TextOps::font_metrics`). The client answers with
    /// [`AppToDev::FontMetrics`] carrying the same `id`, which the sidecar
    /// maps back to the author's `font_metrics(spec)` signal. The scene
    /// replays every query in a snapshot, so a client that joins or
    /// reconnects measures each live spec itself.
    QueryFontMetrics {
        id: u64,
        spec: WireFontSpec,
    },
}

/// Wire mirror of `runtime_shared::FontSpec`: a family, size in px (already
/// scaled by the app's text size), weight and style.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireFontSpec {
    pub family: WireFontFamily,
    pub size: f32,
    pub weight: WireFontWeight,
    pub style: WireFontStyle,
}

/// Wire mirror of `runtime_shared::FontMetrics`: what the client's backend
/// measured for a [`Command::QueryFontMetrics`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireFontMetrics {
    pub advance: f32,
    pub line_height: f32,
    pub ascent: f32,
    pub descent: f32,
    pub monospace: bool,
    pub resolved_family: String,
}

/// Wire mirror of [`runtime_core::PageMetadata`] — external-representation
/// hints for the screen just built. All fields optional; unset fields emit
/// no tag on the client.
///
/// Every field is `#[serde(default)]` so a peer from before a field
/// existed still decodes (the field reads as unset), and serde skips
/// fields it doesn't know, so an older peer decodes a newer payload.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WirePageMetadata {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub og_image: Option<String>,
    #[serde(default)]
    pub canonical_url: Option<String>,
    #[serde(default)]
    pub og_type: Option<String>,
    #[serde(default)]
    pub og_url: Option<String>,
    /// The `twitter:card` value (`summary`, `summary_large_image`). A
    /// string, not an enum, so a card kind added later doesn't fail an
    /// older client's decode of the whole command; the client drops
    /// values it doesn't know.
    #[serde(default)]
    pub twitter_card: Option<String>,
    #[serde(default)]
    pub noindex: bool,
}

// ---------------------------------------------------------------------------
// Wire styles and theme
// ---------------------------------------------------------------------------

/// `runtime_shared::StyleRules` as it crosses the wire: one field per
/// property, every property present.
///
/// Tokenized values are resolved on the dev side before serialization —
/// the wire carries concrete literals, and the client re-applies on a
/// theme swap instead of relying on a token cascade.
///
/// Completeness is enforced by the compiler, not by review:
/// `dev_server::convert_out::style_rules_to_wire` destructures
/// `StyleRules` and `dev_client::convert::wire_style_to_rules`
/// destructures this struct, both without `..`, and each builds the
/// other side as a full literal. Adding a property to either struct
/// breaks both builds until it is mapped end to end;
/// `wire/tests/style_parity.rs` then proves the value survives.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WireStyleRules {
    pub background: Option<WireColor>,
    pub color: Option<WireColor>,
    pub font_size: Option<WireLength>,

    pub flex_direction: Option<WireFlexDirection>,
    pub justify_content: Option<WireJustifyContent>,
    pub align_items: Option<WireAlignItems>,
    pub gap: Option<WireLength>,

    pub flex_grow: Option<f32>,
    pub flex_shrink: Option<f32>,
    pub flex_basis: Option<WireLength>,

    pub width: Option<WireLength>,
    pub height: Option<WireLength>,
    pub min_width: Option<WireLength>,
    pub min_height: Option<WireLength>,
    pub max_width: Option<WireLength>,
    pub max_height: Option<WireLength>,
    pub aspect_ratio: Option<f32>,

    pub padding_top: Option<WireLength>,
    pub padding_right: Option<WireLength>,
    pub padding_bottom: Option<WireLength>,
    pub padding_left: Option<WireLength>,
    pub margin_top: Option<WireLength>,
    pub margin_right: Option<WireLength>,
    pub margin_bottom: Option<WireLength>,
    pub margin_left: Option<WireLength>,

    pub border_top_left_radius: Option<WireLength>,
    pub border_top_right_radius: Option<WireLength>,
    pub border_bottom_left_radius: Option<WireLength>,
    pub border_bottom_right_radius: Option<WireLength>,

    pub opacity: Option<f32>,
    pub font_weight: Option<WireFontWeight>,
    pub font_family: Option<WireFontFamily>,
    pub text_align: Option<WireTextAlign>,

    // --- Position (added in PROTOCOL_VERSION 8). `#[serde(default)]`
    // so v7 sidecars/clients that omit these fields still decode. ---
    #[serde(default)]
    pub position: Option<WirePosition>,
    #[serde(default)]
    pub top: Option<WireLength>,
    #[serde(default)]
    pub right: Option<WireLength>,
    #[serde(default)]
    pub bottom: Option<WireLength>,
    #[serde(default)]
    pub left: Option<WireLength>,

    // --- Visual extras the welcome example (and most apps) need to
    // render correctly. Pre-v8 sidecars dropped these on the floor,
    // which is why runtime-server-hosted welcome showed only the headline text:
    // sun glare / vignette / planets all relied on background_gradient
    // + position:absolute + transform + overflow:hidden, none of which
    // crossed the wire. ---
    #[serde(default)]
    pub overflow: Option<WireOverflow>,
    #[serde(default)]
    pub transform: Option<Vec<WireTransform>>,
    #[serde(default)]
    pub background_gradient: Option<WireGradient>,

    // --- Image content-fit (added in PROTOCOL_VERSION 16). `#[serde(default)]`
    // so older sidecars/clients that omit it still decode; a missing value
    // means the client falls back to its `ObjectFit::Contain` default. ---
    #[serde(default)]
    pub object_fit: Option<WireObjectFit>,

    // --- Definition (PROTOCOL_VERSION 19). Without these a wire-mode
    // app renders FLAT: every card, input, divider and separator loses
    // its edge, nothing casts a shadow, every interactive element shows
    // the default arrow, and text sets at the browser's default
    // leading. They were the largest remaining visual difference from
    // `--local` after the viewport fix. `#[serde(default)]` so a v18
    // peer on either side still decodes. ---
    #[serde(default)]
    pub border_top_width: Option<f32>,
    #[serde(default)]
    pub border_right_width: Option<f32>,
    #[serde(default)]
    pub border_bottom_width: Option<f32>,
    #[serde(default)]
    pub border_left_width: Option<f32>,
    #[serde(default)]
    pub border_top_color: Option<WireColor>,
    #[serde(default)]
    pub border_right_color: Option<WireColor>,
    #[serde(default)]
    pub border_bottom_color: Option<WireColor>,
    #[serde(default)]
    pub border_left_color: Option<WireColor>,
    #[serde(default)]
    pub shadow: Option<WireShadow>,
    #[serde(default)]
    pub text_shadow: Option<WireShadow>,
    #[serde(default)]
    pub cursor: Option<WireCursor>,
    #[serde(default)]
    pub line_height: Option<f32>,
    #[serde(default)]
    pub letter_spacing: Option<f32>,
    /// Line pattern for every side's border (PROTOCOL_VERSION 20).
    #[serde(default)]
    pub border_style: Option<WireBorderStyle>,
    /// A text's line limit, truncated with "…" (PROTOCOL_VERSION 21).
    #[serde(default)]
    pub max_lines: Option<u32>,
    /// Sibling stacking order (`StyleRules::z_index`). A peer that
    /// predates it decodes `None` and stacks in tree order.
    #[serde(default)]
    pub z_index: Option<i32>,

    // --- Every remaining `StyleRules` property (PROTOCOL_VERSION 25).
    // From here on each field is `skip_serializing_if = "Option::is_none"`:
    // a style sets a handful of its ~110 properties, so an unset one
    // costs no bytes. (The fields above serialize `null` when unset; they
    // stay that way because the frozen catch-up golden in
    // `mock-backend/tests/goldens/` pins those exact bytes.)
    //
    // The conversions in `dev-server`'s `convert_out` and `dev-client`'s
    // `convert` destructure both `StyleRules` and this struct without
    // `..`, so a property added to either one is a compile error until
    // it crosses the wire. ---
    /// Caret color for text inputs (`StyleRules::caret_color`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caret_color: Option<WireColor>,
    /// Which algorithm lays out this node's children.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<WireDisplay>,
    /// Grid column tracks (meaningful under `display: Grid`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_template_columns: Option<Vec<WireTrackSize>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_row: Option<WireGridPlacement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_column: Option<WireGridPlacement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flex_wrap: Option<WireFlexWrap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align_content: Option<WireAlignContent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_gap: Option<WireLength>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column_gap: Option<WireLength>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align_self: Option<WireAlignSelf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_style: Option<WireFontStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underline: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strikethrough: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_transform: Option<WireTextTransform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overscroll_behavior: Option<WireOverscrollBehavior>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scrollbar: Option<WireScrollbarVisibility>,
    /// `(x, y)` origin for `transform`, relative to the node's own box.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform_origin: Option<(WireLength, WireLength)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_select: Option<WireUserSelect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer_events: Option<WirePointerEvents>,
    /// Tap-area reach past the box and its minimum size: `hit_slop_*` and
    /// `min_hit_size` of `StyleRules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit_slop_top: Option<WireLength>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit_slop_right: Option<WireLength>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit_slop_bottom: Option<WireLength>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit_slop_left: Option<WireLength>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_hit_size: Option<WireLength>,

    // Transitions: one per animatable property, as in `StyleRules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caret_color_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_width_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_width_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_height_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding_top_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding_right_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding_bottom_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding_left_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_top_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_right_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_bottom_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_left_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_top_left_radius_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_top_right_radius_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_bottom_left_radius_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_bottom_right_radius_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_top_width_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_right_width_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_bottom_width_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_left_width_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_top_color_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_right_color_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_bottom_color_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_left_color_transition: Option<WireTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow_transition: Option<WireTransition>,
    /// Where an `image`'s bitmap sits once fitted
    /// (`StyleRules::object_position`). Unset = centred.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_position: Option<WireObjectPosition>,
}

/// Wire mirror of `runtime_shared::style::Transition`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct WireTransition {
    pub duration_ms: u32,
    pub easing: WireEasing,
}

/// Wire mirror of `runtime_shared::style::DisplayKind`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireDisplay {
    Flex,
    Grid,
    /// `display: none`: the node leaves layout, input and accessibility.
    None,
}

/// Wire mirror of `runtime_shared::style::TrackSize`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WireTrackSize {
    Auto,
    MinContent,
    MaxContent,
    Fr(f32),
    Px(f32),
    Minmax(Box<WireTrackSize>, Box<WireTrackSize>),
    FitContent(f32),
}

/// Wire mirror of `runtime_shared::style::GridPlacement`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireGridPlacement {
    Line(i16),
    Lines(i16, i16),
}

/// Wire mirror of `runtime_shared::style::FlexWrap`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireFlexWrap {
    NoWrap,
    Wrap,
    WrapReverse,
}

/// Wire mirror of `runtime_shared::style::AlignContent`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireAlignContent {
    FlexStart,
    FlexEnd,
    Center,
    Stretch,
    SpaceBetween,
    SpaceAround,
}

/// Wire mirror of `runtime_shared::style::AlignSelf`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireAlignSelf {
    Auto,
    FlexStart,
    FlexEnd,
    Center,
    Stretch,
    Baseline,
}

/// Wire mirror of `runtime_shared::style::TextTransform`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireTextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

/// Wire mirror of `runtime_shared::style::OverscrollBehavior`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireOverscrollBehavior {
    Auto,
    Contain,
    None,
}

/// Wire mirror of `runtime_shared::style::ScrollbarVisibility`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireScrollbarVisibility {
    Auto,
    Hidden,
}

/// Wire mirror of `runtime_shared::style::UserSelect`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireUserSelect {
    Auto,
    None,
    Text,
    All,
}

/// Wire mirror of `runtime_shared::style::PointerEvents`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WirePointerEvents {
    Auto,
    None,
}

/// Wire mirror of `runtime_shared::style::BorderStyle`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum WireBorderStyle {
    Dashed,
    Dotted,
    /// Also the catch-all: a pattern this peer hasn't learned draws
    /// solid, which is what an older peer draws anyway. Must stay last —
    /// `#[serde(other)]` requires it.
    #[default]
    #[serde(other)]
    Solid,
}

/// Wire mirror of `runtime_shared::style::Shadow`. The colour is
/// pre-resolved like every other colour on the wire.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireShadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub color: WireColor,
}

/// Wire mirror of `runtime_shared::style::Cursor`.
///
/// Spelled out rather than sent as a string so an unknown value is a
/// decode-time fallback rather than an invalid CSS keyword: a peer that
/// learns a new cursor before this one does lands on `Auto`, which is
/// what the node would have had anyway.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum WireCursor {
    Default,
    Pointer,
    Text,
    Wait,
    Progress,
    Help,
    NotAllowed,
    Move,
    Grab,
    Grabbing,
    Crosshair,
    ColResize,
    RowResize,
    EwResize,
    NsResize,
    /// Also the catch-all: a peer that learns a new cursor before this
    /// one does lands here, which is what the node would have had
    /// anyway. Must stay last — `#[serde(other)]` requires it.
    #[default]
    #[serde(other)]
    Auto,
}

/// Wire mirror of `runtime_shared::primitives::text_input::ReturnKey`,
/// converted where [`WireKeyboardKind`] is.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum WireReturnKey {
    Next,
    Go,
    Done,
    Send,
    Search,
    /// Also the catch-all; must stay last (`#[serde(other)]`).
    #[default]
    #[serde(other)]
    Default,
}

/// Wire mirror of
/// `runtime_shared::primitives::text_input::ContentSensitivity`, converted
/// where [`WireKeyboardKind`] is.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum WireContentSensitivity {
    Sensitive,
    NotSensitive,
    /// Also the catch-all; must stay last (`#[serde(other)]`).
    #[default]
    #[serde(other)]
    Auto,
}

/// Wire mirror of `runtime_shared::primitives::text_input::KeyboardKind`
/// (the `text_input` soft-keyboard hint). Converted by the recorder
/// (`dev-server`) and the replay client (`dev-client`'s `convert`), since
/// this crate doesn't depend on `runtime-shared`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum WireKeyboardKind {
    Email,
    Phone,
    Number,
    Decimal,
    Url,
    SignedDecimal,
    /// Also the catch-all: a peer that learns a new kind before this one
    /// does lands on the platform's general keyboard, which is what the
    /// field had before the hint existed. Must stay last —
    /// `#[serde(other)]` requires it.
    #[default]
    #[serde(other)]
    Default,
}

/// Wire mirror of `runtime_core::Position`. The mobile-flavored
/// subset — only the two positioning models that have consistent
/// semantics across UIKit, Android view system, and CSS.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WirePosition {
    Relative,
    Absolute,
    /// Scroll-relative pinning. Wire counterpart of
    /// `runtime_core::Position::Sticky`. Web clients honour this
    /// directly via CSS; native clients fall back to `Relative`
    /// until the per-platform scroll-listener implementation lands.
    Sticky,
}

/// Wire mirror of `runtime_core::Overflow`. Currently `Visible` /
/// `Hidden` only — matches the local enum.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireOverflow {
    Visible,
    Hidden,
}

/// Wire mirror of `runtime_core::ObjectFit` — how an `image`'s bitmap fits
/// its box. A missing field decodes as the client's `Contain` default.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireObjectFit {
    Fill,
    Contain,
    Cover,
}

/// Wire mirror of `runtime_core::ObjectPosition` — where an `image`'s
/// bitmap sits in its box once fitted. A missing field decodes as centred.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireObjectPosition {
    Center,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Wire mirror of `runtime_core::Transform`. The stack of transform
/// operations applied to a view's layer/element in order — same
/// shape as React Native's `transform: [...]`. Each variant carries
/// only the parameters specific to that operation.
///
/// Translates carry [`WireLength`] (rather than raw f32) so the dev
/// side can emit `px` or `%` and the client picks the right CSS /
/// CALayer translation form.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WireTransform {
    TranslateX(WireLength),
    TranslateY(WireLength),
    Scale(f32),
    ScaleXY { x: f32, y: f32 },
    Rotate(f32),
    SkewX(f32),
    SkewY(f32),
}

/// Wire mirror of `runtime_core::Gradient`. See the local type for
/// per-backend mapping; on the wire we just ship the kind + the
/// pre-resolved color stops. The dev side has already run token
/// resolution against the active theme by the time this serializes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireGradient {
    pub kind: WireGradientKind,
    pub stops: Vec<WireGradientStop>,
}

/// Wire mirror of `runtime_core::GradientStop`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireGradientStop {
    pub offset: f32,
    pub color: WireColor,
}

/// Wire mirror of `runtime_core::GradientKind`. Linear gradients
/// carry an axis angle (CSS conventions: 0 = bottom→top, 90 =
/// left→right). Radials carry a normalized center, a radius
/// multiplier, and a reference-distance keyword.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireGradientKind {
    Linear {
        angle_deg: f32,
    },
    Radial {
        center: (f32, f32),
        radius: f32,
        extent: WireRadialExtent,
    },
}

/// Wire mirror of `runtime_core::RadialExtent`. Mirrors CSS's
/// `radial-gradient` extent keywords.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireRadialExtent {
    ClosestSide,
    FarthestCorner,
}

/// Wire mirror of `runtime_core::FontFamily`. The `Typeface`
/// variant carries both the [`TypefaceId`] (for identity / dedup
/// purposes against earlier `Command::RegisterTypeface`) and the
/// family name (so replay backends can emit `font-family: "name"`
/// without keeping a side table). The redundancy is small and keeps
/// the wire side stateless.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WireFontFamily {
    /// CSS-style family-name string. Passed through verbatim — may
    /// contain a comma-separated fallback stack.
    System(String),
    /// Registered typeface, identified by id and named for direct
    /// `font-family` emission. The matching `Command::RegisterTypeface`
    /// has already been shipped earlier in the command stream.
    Typeface {
        id: TypefaceId,
        family_name: String,
    },
}

/// CSS color string ("#ff8800", "rgba(...)", "red"). Wire keeps it
/// as a string to dodge per-backend color parsing differences.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireColor(pub String);

/// Length values are pre-resolved to one of three forms on the wire.
/// The dev side runs the token resolution against the active theme.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireLength {
    Px(f32),
    Pct(f32),
    /// CSS-style auto / intrinsic, where applicable.
    Auto,
    /// `Length::Full` — a corner radius of half the box's shorter side
    /// (a pill). Carried as-is so the CLIENT resolves it against the box
    /// it actually lays out, exactly as `--local` does.
    Full,
    /// `Length::FitContent` — hug the content, up to the available space.
    /// The client lays it out with its own layout engine.
    FitContent,
    /// The viewport units (`Length::Vw` … `Length::Lvh`). Only a CSS
    /// client ever receives one: for a native client the server resolves
    /// them to `Px` against the session's viewport before they cross
    /// (`StyleOps::resolves_viewport_units_itself`). Tokens cross as
    /// themselves either way.
    Vw(f32),
    Vh(f32),
    Vmin(f32),
    Vmax(f32),
    Dvh(f32),
    Svh(f32),
    Lvh(f32),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireFlexDirection {
    Row,
    Column,
    RowReverse,
    ColumnReverse,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireJustifyContent {
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireAlignItems {
    FlexStart,
    FlexEnd,
    Center,
    Stretch,
    Baseline,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireFontWeight {
    Thin,
    ExtraLight,
    Light,
    Regular,
    Medium,
    SemiBold,
    Bold,
    ExtraBold,
    Black,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireTextAlign {
    Left,
    Right,
    Center,
    Justify,
    Start,
    End,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireEasing {
    Linear,
    /// CSS `ease` — its own curve (0.25, 0.1, 0.25, 1.0), not `EaseInOut`.
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    Cubic(f32, f32, f32, f32),
}

/// Wire mirror of `runtime_core::animation::AnimProp`. Variants
/// carrying a payload (the `GradientStopColor(u8)` stop index) embed
/// it inline. Scalar vs color split is implicit on the receiving end
/// via the carrying command — `SetAnimatedF32` always pairs with a
/// scalar variant, `SetAnimatedColor` always pairs with a color
/// variant. The client's `WireBackend` reconstructs the framework's
/// `AnimProp` from this and dispatches to the wrapped backend's
/// `set_animated_*` method.
///
/// New variants here track new entries in
/// `runtime_core::animation::AnimProp`. The `#[serde(other)]` arm
/// on `Unknown` keeps older peers tolerant of newer enumerants —
/// they'll drop the tick rather than abort the batch (the next tick's
/// value supersedes anyway, so a one-frame skip is invisible).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireAnimProp {
    // --- Scalar (f32) family ---
    Opacity,
    TranslateX,
    TranslateY,
    Scale,
    ScaleX,
    ScaleY,
    RotateZ,
    ZIndex,
    MaxHeight,
    // --- Color ([f32; 4]) family ---
    BackgroundColor,
    ForegroundColor,
    /// Per-stop gradient color; stop index inline.
    GradientStopColor(u8),
    /// Catch-all for forward-compat — see type-level docs.
    #[serde(other)]
    Unknown,
}

/// Maps to `runtime_core::StateBits` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WireStateBit {
    Hovered,
    Pressed,
    Focused,
    Disabled,
}

/// Wire mirror of `runtime_shared::Breakpoint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WireBreakpoint {
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireColorScheme {
    Light,
    Dark,
    Auto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireTheme {
    pub name: String,
    pub color_scheme: WireColorScheme,
    pub tokens: Vec<WireTokenEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireTokenEntry {
    pub name: String,
    pub value: WireTokenValue,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WireTokenValue {
    Color(WireColor),
    Number(f32),
    Length(WireLength),
    String(String),
}

// ---------------------------------------------------------------------------
// Accessibility (a11y) wire mirror.
// ---------------------------------------------------------------------------

/// Wire mirror of `runtime_core::accessibility::AccessibilityProps`.
///
/// Every `Create*` command carries one of these so the app side can
/// pass the right `AccessibilityProps` into the backend's `create_*`. The
/// dev-server's recorder serializes from `&AccessibilityProps`; the
/// dev-client's replayer deserializes back into `AccessibilityProps`.
///
/// Actions ride the wire as [`WireAccessibilityAction`] entries — each
/// carries a `name` and a [`HandlerId`] trampoline. The recorder mints
/// a fresh `HandlerId` for every action and registers the in-memory
/// closure into its `HandlerTable`; the replayer reconstructs a
/// `Rc<dyn Fn()>` that posts `AppToDev::Event { handler, args: Unit }`
/// over the reverse channel exactly like an `on_click` handler. The
/// dispatch path is the same trampoline used by every other primitive
/// callback — assistive-technology triggers on the app side reach the
/// dev-side closure that was attached when the primitive was built.
#[derive(Default, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WireAccessibilityProps {
    pub label: Option<String>,
    pub hint: Option<String>,
    pub identifier: Option<String>,
    pub hidden: bool,
    pub role: Option<WireRole>,
    /// Raw bits of `runtime_core::accessibility::AccessibilityTraits`.
    /// Reconstructed on the receiving side via
    /// `AccessibilityTraits::from_bits_truncate`.
    pub traits: u16,
    pub live_region: Option<WireLiveRegionPriority>,
    /// Custom AX actions exposed to assistive technology. Each entry
    /// carries the action's localized `name` plus a [`HandlerId`]
    /// trampoline; see [`WireAccessibilityAction`].
    pub actions: Vec<WireAccessibilityAction>,
    /// `AccessibilityProps::heading_level`. `#[serde(default)]`, so a
    /// peer that predates it decodes as `None` (no protocol bump).
    #[serde(default)]
    pub heading_level: Option<u8>,
}

/// Wire mirror of `runtime_core::accessibility::AccessibilityAction`.
/// Mirrors how `on_click` / `on_change` cross the wire: the recorder
/// allocates a [`HandlerId`] for the action's `Rc<dyn Fn()>` and the
/// replayer hands the backend a closure that posts
/// `AppToDev::Event { handler, args: Unit }` over the reverse channel.
/// When AT fires the action, that closure invocation dispatches
/// through the dev-side `HandlerTable` to the originally-captured
/// `Rc<dyn Fn()>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WireAccessibilityAction {
    /// Localized name shown in the rotor / context menu
    /// ("Delete", "Archive", "Show details").
    pub name: String,
    /// Trampoline id; resolves back to the dev-side closure via
    /// `AppToDev::Event { handler, args: Unit }`.
    pub handler: HandlerId,
}

/// Wire mirror of `runtime_core::accessibility::Role`. Source `Role`
/// is `#[non_exhaustive]`; we mirror with a closed enum here, plus an
/// `Unknown` fallback so a newer-version peer's unrecognized variants
/// decode without aborting the batch. (Older peers that don't know a
/// freshly-added variant simply see `Unknown` on this side.)
#[derive(Copy, Clone, Hash, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum WireRole {
    // Structural
    Button,
    Link,
    Image,
    Text,
    Header,
    List,
    ListItem,
    Group,
    Separator,

    // Input
    TextField,
    TextArea,
    Switch,
    Slider,
    Checkbox,
    RadioButton,
    RadioGroup,
    ComboBox,
    SearchField,

    // Disclosure / navigation
    Tab,
    TabList,
    TabPanel,
    NavigationLink,
    MenuItem,
    Menu,
    MenuBar,
    Toolbar,

    // Feedback
    Alert,
    Status,
    ProgressBar,
    Spinner,

    // Container / overlay
    Dialog,
    AlertDialog,
    Drawer,
    Popover,
    Tooltip,
    Region,

    /// Catch-all for forward-compatibility — a newer-version dev side
    /// shipped a role this side doesn't know about. Backends translate
    /// `Unknown` as "no explicit role override; fall back to the
    /// primitive's inferred default" (same observable behavior as
    /// `role: None`).
    #[serde(other)]
    Unknown,
}

/// Wire mirror of `runtime_core::accessibility::LiveRegionPriority`.
#[derive(Copy, Clone, Hash, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum WireLiveRegionPriority {
    Polite,
    Assertive,
}

// ---------------------------------------------------------------------------
// Wire primitive-specific types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireIconData {
    pub view_box: (u16, u16),
    pub paths: Vec<String>,
    pub fill_rule: WireFillRule,
    /// When true, paths are filled with the icon color (stroke disabled).
    /// `#[serde(default)]` keeps older wire payloads (pre-fill) decoding as
    /// outlined icons.
    #[serde(default)]
    pub filled: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireFillRule {
    NonZero,
    EvenOdd,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireActivityIndicatorSize {
    Small,
    Large,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireNavKind {
    Push,
    Replace,
    Reset,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WireScreenOptions {
    pub title: Option<String>,
    pub header_shown: Option<bool>,
    pub header_left: Option<WireHeaderButton>,
    pub header_right: Option<WireHeaderButton>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireHeaderButton {
    pub icon: String,
    pub on_press: HandlerId,
    pub tint: Option<WireColor>,
}

/// Cross-axis lane subdivision for a virtualizer, wire form. Serde
/// mirror of `runtime_shared::primitives::virtualizer::Lanes` (the ONE
/// in-memory definition, re-exported through `runtime_core`).
/// `Fixed(1)` is a plain list. Conversions live in
/// `dev-server::convert_out::virtual_layout_to_wire` /
/// `dev-client::convert::wire_virtual_layout` (exhaustive matches, so a
/// new variant fails compile there); the bijection is pinned by
/// `wire/tests/virtual_layout_roundtrip.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum WireLanes {
    Fixed(usize),
    AutoFit { min_cross: f32 },
}

impl Default for WireLanes {
    fn default() -> Self {
        WireLanes::Fixed(1)
    }
}

/// Virtualizer layout descriptor, wire form. Serde mirror of
/// `runtime_shared::primitives::virtualizer::VirtualLayout` (the ONE
/// in-memory definition — this crate stays runtime-free, so the mirror
/// carries the wire encoding: scroll axis as `horizontal`, lane
/// subdivision, gaps). All fields `#[serde(default)]` so an older peer
/// that omits them decodes as a single-lane vertical list. See
/// [`WireLanes`] for where the conversions live and what pins the
/// bijection.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct WireVirtualLayout {
    #[serde(default)]
    pub horizontal: bool,
    #[serde(default)]
    pub lanes: WireLanes,
    #[serde(default)]
    pub main_spacing: f32,
    #[serde(default)]
    pub cross_spacing: f32,
}

/// `runtime_shared::primitives::virtualizer_anchor::ListAnchor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WireListAnchor {
    #[default]
    Start,
    End,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireItemSize {
    /// True for `ItemSize::Measured` — the backend should observe
    /// the mounted node's size and call back with the measurement.
    /// False for `ItemSize::Known` — the size is authoritative.
    pub measured: bool,
    /// Per-index sizes, pre-evaluated on the dev side at the time of
    /// the latest data snapshot. Indexed by item index.
    pub sizes: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WirePortalTarget {
    Viewport(WireViewportPlacement),
    Anchor {
        node: NodeId,
        side: WireElementSide,
        align: WireElementAlign,
        offset: f32,
    },
    Named(String),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireViewportPlacement {
    Center,
    Top,
    Bottom,
    Left,
    Right,
    FullScreen,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireElementSide {
    Above,
    Below,
    Start,
    End,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum WireElementAlign {
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct WirePresenceState {
    pub opacity: Option<f32>,
    pub tx: Option<f32>,
    pub ty: Option<f32>,
    pub scale: Option<f32>,
}

// ---------------------------------------------------------------------------
// Wire asset types
// ---------------------------------------------------------------------------

/// Wire mirror of `runtime_core::assets::AssetTag`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WireAssetTag {
    Font,
    Image,
    Audio,
    Video,
    Blob,
}

/// Wire mirror of `runtime_core::assets::AssetSource`. `Embedded`
/// carries bytes inline (base64-friendly via serde's default `Vec<u8>`
/// encoding — switch to the binary codec for production). `Bundled`
/// and `Remote` are pointer-only — the app-side backend resolves them
/// against whatever bundle / network it has.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WireAssetSource {
    Embedded {
        bytes: Vec<u8>,
        extension: String,
    },
    Bundled {
        path: String,
    },
    Remote {
        url: String,
    },
}

/// Wire mirror of `runtime_core::assets::TypefaceFace`. The face's
/// asset has been registered separately via `Command::RegisterAsset`;
/// this struct only carries the cross-reference plus weight/style.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireTypefaceFace {
    pub weight: WireFontWeight,
    pub style: WireFontStyle,
    pub asset: AssetId,
}

/// Wire mirror of `runtime_core::style::FontStyle`. (Mirrors the
/// existing `WireFontWeight` shape — split out because the framework's
/// `FontStyle` enum is distinct from `FontWeight`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireFontStyle {
    Normal,
    Italic,
}

/// Wire mirror of `runtime_core::assets::SystemFallback`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireSystemFallback {
    Serif,
    SansSerif,
    Monospace,
    None,
}

// ---------------------------------------------------------------------------
// Frame format
// ---------------------------------------------------------------------------

/// Serialize/deserialize helpers for one-shot encoding of a message.
/// Length-prefixed binary frames over WebSocket / TCP / pipe should
/// be straightforward to layer on top.
pub mod codec {
    use super::*;

    /// Encode any wire message to JSON bytes (prototype). Swap for
    /// CBOR/bincode/postcard when going to real transport.
    pub fn encode<T: Serialize>(msg: &T) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(msg)
    }

    pub fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> serde_json::Result<T> {
        serde_json::from_slice(bytes)
    }
}

// ---------------------------------------------------------------------------
// Overlay patches
// ---------------------------------------------------------------------------

/// Static edits to one `ui!` site, as the protocol carries them.
///
/// A mirror of `runtime_template::Patch`, like every other `Wire*` type
/// here, so the protocol's shape stays independent of the in-memory one.
/// Enable this crate's `runtime-patch` feature for the conversions.
///
/// `site` is the `u64` the compiled code carries in each node's tag, not
/// a path — the app addresses by that number and cannot hash a path back
/// into it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireOverlayPatch {
    pub site: u64,
    pub edits: Vec<WireOverlayEdit>,
}

/// One edit of a [`WireOverlayPatch`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WireOverlayEdit {
    /// Give a node's prop a new literal value.
    SetProp {
        node: u32,
        name: String,
        value: WireOverlayLiteral,
    },
    /// Replace a node's children with these subtrees. Insert, remove and
    /// reorder are all this one edit.
    SetChildren {
        node: u32,
        children: Vec<WireOverlayNode>,
    },
}

/// A literal an overlay edit carries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WireOverlayLiteral {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    /// An enum-like path or style-token accessor, as source TEXT. Not
    /// applicable by a receiver — a value of an arbitrary type cannot be
    /// rebuilt from a string — and carried so a receiver can say so.
    Path(String),
}

/// A subtree an overlay edit asks to be constructed. Literals only: a
/// subtree referencing compiled code cannot be built from data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireOverlayNode {
    pub kind: String,
    pub props: Vec<WireOverlayProp>,
    pub children: Vec<WireOverlayNode>,
}

/// One `name = value` pair on a [`WireOverlayNode`].
///
/// A named struct and not a tuple, so its JSON matches
/// `runtime_template::PropEntry`'s field for field. The file watcher
/// emits that shape directly — it decides patches and should not have
/// to take a protocol dependency to say so — and `dev-reload`'s
/// `the_watchers_payload_decodes_as_the_protocol_type` is what holds
/// the two spellings together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireOverlayProp {
    pub name: String,
    pub value: WireOverlayPropValue,
}

/// A prop's value inside a [`WireOverlayNode`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WireOverlayPropValue {
    Lit(WireOverlayLiteral),
    /// A reference to compiled code. Carried so a receiver can refuse
    /// the subtree rather than build it half-right.
    Slot(u32),
}

/// Conversions to and from `runtime_template`'s own types.
///
/// Behind a feature because this crate's manifest promises no runtime
/// dependency, and that promise is what lets the wire format evolve
/// separately from the in-memory one. The two crates that actually
/// convert — the dev server and the dev client — turn it on; nothing
/// else pays for it.
#[cfg(feature = "runtime-patch")]
mod overlay_convert {
    use super::*;
    use runtime_template as rt;

    impl From<&rt::LiteralValue> for WireOverlayLiteral {
        fn from(v: &rt::LiteralValue) -> Self {
            match v {
                rt::LiteralValue::Str(s) => WireOverlayLiteral::Str(s.to_string()),
                rt::LiteralValue::Int(i) => WireOverlayLiteral::Int(*i),
                rt::LiteralValue::Float(f) => WireOverlayLiteral::Float(*f),
                rt::LiteralValue::Bool(b) => WireOverlayLiteral::Bool(*b),
                rt::LiteralValue::Path(p) => WireOverlayLiteral::Path(p.to_string()),
            }
        }
    }

    impl From<&WireOverlayLiteral> for rt::LiteralValue {
        fn from(v: &WireOverlayLiteral) -> Self {
            match v {
                WireOverlayLiteral::Str(s) => rt::LiteralValue::Str(s.clone().into()),
                WireOverlayLiteral::Int(i) => rt::LiteralValue::Int(*i),
                WireOverlayLiteral::Float(f) => rt::LiteralValue::Float(*f),
                WireOverlayLiteral::Bool(b) => rt::LiteralValue::Bool(*b),
                WireOverlayLiteral::Path(p) => rt::LiteralValue::Path(p.clone().into()),
            }
        }
    }

    impl From<&rt::NewNode> for WireOverlayNode {
        fn from(n: &rt::NewNode) -> Self {
            WireOverlayNode {
                kind: n.kind.to_string(),
                props: n
                    .props
                    .iter()
                    .map(|p| WireOverlayProp {
                        name: p.name.to_string(),
                        value: match &p.value {
                            rt::PropValue::Lit(v) => WireOverlayPropValue::Lit(v.into()),
                            rt::PropValue::Slot(i) => WireOverlayPropValue::Slot(*i),
                        },
                    })
                    .collect(),
                children: n.children.iter().map(WireOverlayNode::from).collect(),
            }
        }
    }

    impl From<&WireOverlayNode> for rt::NewNode {
        fn from(n: &WireOverlayNode) -> Self {
            rt::NewNode {
                kind: n.kind.clone().into(),
                props: n
                    .props
                    .iter()
                    .map(|p| rt::PropEntry {
                        name: p.name.clone().into(),
                        value: match &p.value {
                            WireOverlayPropValue::Lit(v) => rt::PropValue::Lit(v.into()),
                            WireOverlayPropValue::Slot(i) => rt::PropValue::Slot(*i),
                        },
                    })
                    .collect::<Vec<_>>()
                    .into(),
                children: n
                    .children
                    .iter()
                    .map(rt::NewNode::from)
                    .collect::<Vec<_>>()
                    .into(),
            }
        }
    }

    impl From<&rt::Edit> for WireOverlayEdit {
        fn from(e: &rt::Edit) -> Self {
            match e {
                rt::Edit::SetProp { node, name, value } => WireOverlayEdit::SetProp {
                    node: *node,
                    name: name.to_string(),
                    value: value.into(),
                },
                rt::Edit::SetChildren { node, children } => WireOverlayEdit::SetChildren {
                    node: *node,
                    children: children.iter().map(WireOverlayNode::from).collect(),
                },
            }
        }
    }

    impl From<&WireOverlayEdit> for rt::Edit {
        fn from(e: &WireOverlayEdit) -> Self {
            match e {
                WireOverlayEdit::SetProp { node, name, value } => rt::Edit::SetProp {
                    node: *node,
                    name: name.clone().into(),
                    value: value.into(),
                },
                WireOverlayEdit::SetChildren { node, children } => rt::Edit::SetChildren {
                    node: *node,
                    children: children
                        .iter()
                        .map(rt::NewNode::from)
                        .collect::<Vec<_>>()
                        .into(),
                },
            }
        }
    }

    impl WireOverlayPatch {
        /// Wrap edits for the wire. `site` is the key the compiled code
        /// carries; it is passed rather than hashed out of a `SiteId` so
        /// a caller that only has the number — one that read a tag — can
        /// use this too.
        pub fn from_edits(site: u64, edits: &[rt::Edit]) -> WireOverlayPatch {
            WireOverlayPatch {
                site,
                edits: edits.iter().map(WireOverlayEdit::from).collect(),
            }
        }

        /// The edits, in `runtime_template`'s own form.
        pub fn to_edits(&self) -> Vec<rt::Edit> {
            self.edits.iter().map(rt::Edit::from).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip<T: Serialize + for<'de> Deserialize<'de>>(value: &T) -> serde_json::Value {
        let bytes = codec::encode(value).expect("encode");
        let decoded: serde_json::Value = serde_json::from_slice(&bytes).expect("decode");
        // Re-encode and parse the actual T to ensure decode succeeds
        // against the strongly-typed schema as well.
        let _: T = codec::decode(&bytes).expect("decode strong-typed");
        decoded
    }

    /// A layout report request and its answer cross intact (#3925).
    #[test]
    fn layout_report_roundtrips() {
        let bytes = codec::encode(&Command::ReportLayout { pass: 7 }).expect("encode");
        assert!(matches!(codec::decode::<Command>(&bytes).expect("decode"), Command::ReportLayout { pass: 7 }));
        let frame = NodeFrame { node: NodeId(3), x: 1.0, y: 2.5, width: 300.0, height: 40.0 };
        let bytes = codec::encode(&AppToDev::LaidOut { pass: 7, frames: vec![frame] }).expect("encode");
        match codec::decode::<AppToDev>(&bytes).expect("decode") {
            AppToDev::LaidOut { pass, frames } => assert_eq!((pass, frames), (7, vec![frame])),
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn host_chrome_commands_roundtrip() {
        let bytes = codec::encode(&Command::SetAppBackground {
            color: WireColor("#101418".into()),
        })
        .expect("encode");
        match codec::decode::<Command>(&bytes).expect("decode") {
            Command::SetAppBackground { color } => assert_eq!(color.0, "#101418"),
            other => panic!("wrong variant: {other:?}"),
        }

        let bytes = codec::encode(&Command::SetScrollbarTheme {
            thumb: WireColor("#888".into()),
            track: WireColor("#222".into()),
        })
        .expect("encode");
        match codec::decode::<Command>(&bytes).expect("decode") {
            Command::SetScrollbarTheme { thumb, track } => {
                assert_eq!(thumb.0, "#888");
                assert_eq!(track.0, "#222");
            }
            other => panic!("wrong variant: {other:?}"),
        }

        let bytes = codec::encode(&Command::RegisterRawCss {
            css: ".x{color:red}".into(),
        })
        .expect("encode");
        match codec::decode::<Command>(&bytes).expect("decode") {
            Command::RegisterRawCss { css } => assert_eq!(css, ".x{color:red}"),
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn focusable_view_commands_and_events_roundtrip() {
        let cmd = Command::InstallViewKeyHandlers { node: NodeId(4), down: Some(HandlerId(7)), up: None };
        match codec::decode::<Command>(&codec::encode(&cmd).unwrap()).unwrap() {
            Command::InstallViewKeyHandlers { node, down, up } => {
                assert_eq!((node, down, up), (NodeId(4), Some(HandlerId(7)), None));
            }
            other => panic!("wrong variant: {other:?}"),
        }
        let key = WireKeyEvent {
            key: "c".into(),
            shift: false,
            ctrl: true,
            alt: false,
            meta: false,
            composing: false,
            soft_keyboard: false,
        };
        let ev = AppToDev::Event { handler: HandlerId(7), args: EventArgs::Key(key.clone()) };
        match codec::decode::<AppToDev>(&codec::encode(&ev).unwrap()).unwrap() {
            AppToDev::Event { args: EventArgs::Key(k), .. } => assert_eq!(k, key),
            other => panic!("wrong variant: {other:?}"),
        }
        let text = WireTextEvent { text: "日本".into(), source: WireTextEventSource::Ime };
        let ev = AppToDev::Event { handler: HandlerId(8), args: EventArgs::Text(text.clone()) };
        match codec::decode::<AppToDev>(&codec::encode(&ev).unwrap()).unwrap() {
            AppToDev::Event { args: EventArgs::Text(t), .. } => assert_eq!(t, text),
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn font_metrics_query_and_reply_roundtrip() {
        let cmd = Command::QueryFontMetrics {
            id: 3,
            spec: WireFontSpec {
                family: WireFontFamily::System("monospace".into()),
                size: 12.5,
                weight: WireFontWeight::Bold,
                style: WireFontStyle::Italic,
            },
        };
        let bytes = codec::encode(&cmd).expect("encode");
        match codec::decode::<Command>(&bytes).expect("decode") {
            Command::QueryFontMetrics { id, spec } => {
                assert_eq!(id, 3);
                assert!(matches!(spec.family, WireFontFamily::System(ref f) if f == "monospace"));
                assert_eq!(spec.size, 12.5);
                assert!(matches!(spec.weight, WireFontWeight::Bold));
                assert_eq!(spec.style, WireFontStyle::Italic);
            }
            other => panic!("wrong variant: {other:?}"),
        }
        let metrics = WireFontMetrics {
            advance: 7.5,
            line_height: 15.0,
            ascent: 12.0,
            descent: 3.0,
            monospace: true,
            resolved_family: "Menlo".into(),
        };
        let reply = AppToDev::FontMetrics { id: 3, metrics: Some(metrics.clone()) };
        let bytes = codec::encode(&reply).expect("encode");
        match codec::decode::<AppToDev>(&bytes).expect("decode") {
            AppToDev::FontMetrics { id, metrics: back } => {
                assert_eq!(id, 3);
                assert_eq!(back, Some(metrics));
            }
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn page_metadata_command_roundtrips() {
        let cmd = Command::SetPageMetadata {
            meta: WirePageMetadata {
                title: Some("Home".into()),
                description: Some("desc".into()),
                og_image: None,
                canonical_url: Some("https://example/".into()),
                og_type: Some("website".into()),
                og_url: Some("https://example/".into()),
                twitter_card: Some("summary".into()),
                noindex: true,
            },
        };
        let bytes = codec::encode(&cmd).expect("encode");
        match codec::decode::<Command>(&bytes).expect("decode") {
            Command::SetPageMetadata { meta } => {
                assert_eq!(meta.title.as_deref(), Some("Home"));
                assert_eq!(meta.description.as_deref(), Some("desc"));
                assert_eq!(meta.og_image, None);
                assert_eq!(meta.canonical_url.as_deref(), Some("https://example/"));
                assert_eq!(meta.og_type.as_deref(), Some("website"));
                assert_eq!(meta.og_url.as_deref(), Some("https://example/"));
                assert_eq!(meta.twitter_card.as_deref(), Some("summary"));
                assert!(meta.noindex);
            }
            other => panic!("wrong variant: {other:?}"),
        }
    }

    /// A payload from a peer that predates the share fields decodes, with
    /// them unset.
    #[test]
    fn page_metadata_from_an_older_peer_decodes() {
        let old = r#"{"SetPageMetadata":{"meta":{"title":"Home","description":null,"og_image":null,"canonical_url":null}}}"#;
        match codec::decode::<Command>(old.as_bytes()).expect("decode") {
            Command::SetPageMetadata { meta } => {
                assert_eq!(meta.title.as_deref(), Some("Home"));
                assert_eq!(meta.og_type, None);
                assert_eq!(meta.og_url, None);
                assert_eq!(meta.twitter_card, None);
                assert!(!meta.noindex);
            }
            other => panic!("wrong variant: {other:?}"),
        }
    }

    /// An older peer's struct (no share fields) decodes a newer payload:
    /// unknown fields are skipped.
    #[test]
    fn page_metadata_payload_decodes_on_an_older_peer() {
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct OldWirePageMetadata {
            title: Option<String>,
            description: Option<String>,
            og_image: Option<String>,
            canonical_url: Option<String>,
        }
        let new = WirePageMetadata { title: Some("T".into()), noindex: true, ..Default::default() };
        let bytes = codec::encode(&new).expect("encode");
        let old: OldWirePageMetadata = codec::decode(&bytes).expect("older peer decodes");
        assert_eq!(old.title.as_deref(), Some("T"));
    }

    #[test]
    fn capture_screenshot_request_roundtrips() {
        let msg = DevToApp::CaptureScreenshot { request_id: 7 };
        let bytes = codec::encode(&msg).expect("encode");
        match codec::decode::<DevToApp>(&bytes).expect("decode") {
            DevToApp::CaptureScreenshot { request_id } => assert_eq!(request_id, 7),
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn screenshot_result_preserves_png_bytes() {
        let png = vec![0x89u8, 0x50, 0x4E, 0x47, 1, 2, 3, 4];
        let msg = AppToDev::ScreenshotResult {
            request_id: 7,
            png: Some(png.clone()),
            width: 320,
            height: 240,
            error: None,
        };
        let bytes = codec::encode(&msg).expect("encode");
        match codec::decode::<AppToDev>(&bytes).expect("decode") {
            AppToDev::ScreenshotResult { request_id, png: got, width, height, error } => {
                assert_eq!(request_id, 7);
                assert_eq!(got, Some(png), "PNG bytes survive the JSON codec");
                assert_eq!((width, height), (320, 240));
                assert!(error.is_none());
            }
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn hello_supports_screenshot_defaults_false_for_old_clients() {
        // An old client's Hello (no `supports_screenshot` field) must
        // decode with the flag defaulted to false, not fail.
        let legacy = serde_json::json!({
            "Hello": { "app_name": "old", "color_scheme": "Light" }
        });
        let bytes = serde_json::to_vec(&legacy).unwrap();
        match codec::decode::<AppToDev>(&bytes).expect("decode legacy Hello") {
            AppToDev::Hello { supports_screenshot, native_style_states, .. } => {
                assert!(!supports_screenshot);
                // An older client gets the event-driven style path it
                // always had.
                assert!(!native_style_states);
            }
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn register_asset_bundled_roundtrip() {
        let cmd = Command::RegisterAsset {
            id: AssetId(42),
            kind: WireAssetTag::Font,
            source: WireAssetSource::Bundled {
                path: "fonts/Inter-Regular.ttf".to_string(),
            },
        };
        let bytes = codec::encode(&cmd).expect("encode");
        let decoded: Command = codec::decode(&bytes).expect("decode");
        match decoded {
            Command::RegisterAsset { id, kind, source } => {
                assert_eq!(id, AssetId(42));
                assert_eq!(kind, WireAssetTag::Font);
                match source {
                    WireAssetSource::Bundled { path } => {
                        assert_eq!(path, "fonts/Inter-Regular.ttf");
                    }
                    _ => panic!("expected Bundled"),
                }
            }
            _ => panic!("expected RegisterAsset variant"),
        }
    }

    #[test]
    fn register_asset_embedded_preserves_bytes() {
        let cmd = Command::RegisterAsset {
            id: AssetId(7),
            kind: WireAssetTag::Image,
            source: WireAssetSource::Embedded {
                bytes: vec![0xDE, 0xAD, 0xBE, 0xEF],
                extension: "png".to_string(),
            },
        };
        let bytes = codec::encode(&cmd).expect("encode");
        let decoded: Command = codec::decode(&bytes).expect("decode");
        match decoded {
            Command::RegisterAsset {
                source:
                    WireAssetSource::Embedded { bytes, extension },
                ..
            } => {
                assert_eq!(bytes, vec![0xDE, 0xAD, 0xBE, 0xEF]);
                assert_eq!(extension, "png");
            }
            _ => panic!("expected Embedded RegisterAsset"),
        }
    }

    #[test]
    fn register_typeface_carries_faces() {
        let cmd = Command::RegisterTypeface {
            id: TypefaceId(99),
            family_name: "Inter".to_string(),
            faces: vec![
                WireTypefaceFace {
                    weight: WireFontWeight::Regular,
                    style: WireFontStyle::Normal,
                    asset: AssetId(1),
                },
                WireTypefaceFace {
                    weight: WireFontWeight::Bold,
                    style: WireFontStyle::Italic,
                    asset: AssetId(2),
                },
            ],
            fallback: WireSystemFallback::SansSerif,
        };
        let bytes = codec::encode(&cmd).expect("encode");
        let decoded: Command = codec::decode(&bytes).expect("decode");
        match decoded {
            Command::RegisterTypeface {
                id,
                family_name,
                faces,
                fallback,
            } => {
                assert_eq!(id, TypefaceId(99));
                assert_eq!(family_name, "Inter");
                assert_eq!(faces.len(), 2);
                assert_eq!(faces[1].asset, AssetId(2));
                assert!(matches!(faces[1].style, WireFontStyle::Italic));
                assert!(matches!(fallback, WireSystemFallback::SansSerif));
            }
            _ => panic!("expected RegisterTypeface"),
        }
    }

    #[test]
    fn wire_font_family_typeface_carries_id_and_name() {
        let ff = WireFontFamily::Typeface {
            id: TypefaceId(123),
            family_name: "Inter".to_string(),
        };
        let v = roundtrip(&ff);
        // JSON shape sanity-check — the enum is tagged with the
        // variant name and carries the two fields. `TypefaceId` is a
        // tuple struct with one field, which serde-json flattens to
        // a bare number.
        let obj = v.get("Typeface").expect("Typeface variant");
        assert_eq!(obj.get("id").and_then(|n| n.as_u64()), Some(123));
        assert_eq!(obj.get("family_name").and_then(|s| s.as_str()), Some("Inter"));
    }

    #[test]
    fn wire_font_family_system_passes_through() {
        let ff = WireFontFamily::System("ui-monospace, Menlo, monospace".to_string());
        let bytes = codec::encode(&ff).expect("encode");
        let decoded: WireFontFamily = codec::decode(&bytes).expect("decode");
        match decoded {
            WireFontFamily::System(s) => {
                assert_eq!(s, "ui-monospace, Menlo, monospace");
            }
            _ => panic!("expected System"),
        }
    }

    #[test]
    fn wire_style_rules_carries_font_family() {
        let rules = WireStyleRules {
            font_family: Some(WireFontFamily::Typeface {
                id: TypefaceId(5),
                family_name: "Inter".to_string(),
            }),
            font_weight: Some(WireFontWeight::Bold),
            ..Default::default()
        };
        let bytes = codec::encode(&rules).expect("encode");
        let decoded: WireStyleRules = codec::decode(&bytes).expect("decode");
        match decoded.font_family {
            Some(WireFontFamily::Typeface { id, family_name }) => {
                assert_eq!(id, TypefaceId(5));
                assert_eq!(family_name, "Inter");
            }
            _ => panic!("expected Typeface variant"),
        }
        assert!(matches!(decoded.font_weight, Some(WireFontWeight::Bold)));
    }

    #[test]
    fn app_hello_identity_roundtrips() {
        // Default identity — old clients that don't populate the
        // field decode cleanly via `#[serde(default)]`.
        let h = AppToDev::Hello {
            app_name: "x".into(),
            color_scheme: WireColorScheme::Auto,
            initial_url: None,
            identity: ClientIdentity::default(),
            viewport: None,
            supports_screenshot: false,
            native_style_states: false,
            display_scale: None,
        };
        let bytes = codec::encode(&h).unwrap();
        match codec::decode::<AppToDev>(&bytes).unwrap() {
            AppToDev::Hello { identity, .. } => {
                assert_eq!(identity.platform, WirePlatform::Other);
                assert!(identity.device_label.is_none());
            }
            _ => panic!("expected Hello"),
        }

        // Populated identity.
        let h = AppToDev::Hello {
            app_name: "x".into(),
            color_scheme: WireColorScheme::Auto,
            initial_url: None,
            identity: ClientIdentity {
                platform: WirePlatform::Ios,
                device_label: Some("iPhone 15 Pro Sim".into()),
            },
            viewport: None,
            supports_screenshot: false,
            native_style_states: false,
            display_scale: None,
        };
        let bytes = codec::encode(&h).unwrap();
        match codec::decode::<AppToDev>(&bytes).unwrap() {
            AppToDev::Hello { identity, .. } => {
                assert_eq!(identity.platform, WirePlatform::Ios);
                assert_eq!(identity.device_label.as_deref(), Some("iPhone 15 Pro Sim"));
            }
            _ => panic!("expected Hello"),
        }
    }

    #[test]
    fn app_hello_legacy_decode_identity_defaults() {
        // Pre-v5 clients sent no `identity` field — must decode
        // as default.
        let bytes = serde_json::to_vec(&serde_json::json!({
            "Hello": {
                "app_name": "x",
                "color_scheme": "Auto"
            }
        }))
        .unwrap();
        match codec::decode::<AppToDev>(&bytes).unwrap() {
            AppToDev::Hello { identity, .. } => {
                assert_eq!(identity.platform, WirePlatform::Other);
            }
            _ => panic!("expected Hello"),
        }
    }

    #[test]
    fn wire_platform_unknown_decodes_as_other() {
        // Future clients may name platforms we don't know — should
        // decode as Other rather than fail the whole batch.
        let bytes = b"\"WeirdPlatformFromTheFuture\"";
        let p: WirePlatform = codec::decode(bytes).unwrap();
        assert_eq!(p, WirePlatform::Other);
    }

    #[test]
    fn dev_hello_session_field_roundtrips() {
        let h = DevToApp::Hello {
            protocol_version: PROTOCOL_VERSION,
            theme: WireTheme {
                name: "t".into(),
                color_scheme: WireColorScheme::Auto,
                tokens: Vec::new(),
            },
            rebuilt_at_ms: None,
            session: "s_abc123".into(),
        };
        let bytes = codec::encode(&h).unwrap();
        match codec::decode::<DevToApp>(&bytes).unwrap() {
            DevToApp::Hello { session, .. } => assert_eq!(session, "s_abc123"),
            _ => panic!("expected Hello"),
        }
    }

    #[test]
    fn dev_hello_legacy_decode_session_defaults_empty() {
        // Older sidecar (pre-v5) emitted no `session` field. The
        // `#[serde(default)]` should fill it with "".
        let bytes = serde_json::to_vec(&serde_json::json!({
            "Hello": {
                "protocol_version": PROTOCOL_VERSION,
                "theme": { "name": "t", "color_scheme": "Auto", "tokens": [] },
            }
        }))
        .unwrap();
        match codec::decode::<DevToApp>(&bytes).unwrap() {
            DevToApp::Hello { session, .. } => assert_eq!(session, ""),
            _ => panic!("expected Hello"),
        }
    }

    #[test]
    fn unregister_commands_roundtrip() {
        let a = Command::UnregisterAsset {
            id: AssetId(1),
            kind: WireAssetTag::Audio,
        };
        let t = Command::UnregisterTypeface { id: TypefaceId(2) };
        let _: Command = codec::decode(&codec::encode(&a).unwrap()).unwrap();
        let _: Command = codec::decode(&codec::encode(&t).unwrap()).unwrap();
    }

}

