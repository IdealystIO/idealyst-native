//! Platform-agnostic interaction host.
//!
//! Owns the live `WgpuBackend`, the shared text + font-system
//! stores, and the per-interaction state (focused input, slider
//! drag, last pointer position). Exposes a small method surface
//! that platform shells (winit on desktop, browser, UIKit, …)
//! drive from their native event stream.
//!
//! Nothing in this module depends on a platform. The winit shell
//! (`host-winit`) is one client; the web / iOS / Android GPU shells
//! consume the same `Host` API by translating their own events to
//! [`render_api::PointerEvent`] / [`render_api::KeyEvent`].
//!
//! # Threading
//!
//! Single-threaded. Same as the framework itself — `Signal`s,
//! `Effect`s, and the `Rc`-based node tree all live on the host
//! thread. Cross-thread input (background networking) would
//! need to post into this thread before calling `pointer_*` /
//! `key`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
// The framework clock (`runtime_shared::time`), not `std::time::Instant`
// — `Instant::now()` panics on wasm32. See `crate::time` for why, and
// for the install-before-first-read invariant `Host::new` upholds.
use crate::time::Instant;
use std::time::Duration;

// The host does not build the tree: `newcore::start` / `start_in_world`
// (crate::newcore) realize the scene into a world and own the resulting
// `Realized`; this type is purely the interaction + layout + render
// surface the platform shell drives.
use render_text::FontSystem;
use runtime_layout::LayoutNode;
#[allow(unused_imports)]
use runtime_shared::{
    ColorScheme, Easing, PointerEvents, PressActivation, StateBits, TouchEvent, TouchHandler,
    TouchId, TouchPhase, TouchPoint,
};

use crate::backend_impl::WgpuBackend;
use crate::keyboard;
use crate::node::{
    NodeKind, WgpuNode, KEYBOARD_ANIM_MS, KEYBOARD_HEIGHT,
    KEYBOARD_INPUT_MARGIN, PAN_THRESHOLD, SCROLL_MOMENTUM_DECAY_PER_SEC,
    SCROLL_MOMENTUM_MIN_VELOCITY, SCROLL_MOMENTUM_STALE_MS, SCROLL_RUBBERBAND_RESISTANCE,
    SCROLL_SPRINGBACK_EPSILON, SCROLL_SPRINGBACK_RATE_PER_SEC, SCROLL_VELOCITY_SMOOTHING,
    SLIDER_THUMB_SIZE,
};
use crate::painter::Painter;
use crate::text::TextStore;
use render_api::EventSink;
use render_api::{
    GestureEvent, GestureKind, Key, KeyEvent, PointerButton, PointerEvent, PointerId, ScrollEvent,
    ScrollPhase,
};
use runtime_shared::pointer_input::{PointerOutcome, PointerPhase};
use runtime_shared::primitives::key::KeySource;
use runtime_shared::primitives::text_input::{ContentSensitivity, KeyboardKind, ReturnKey};

use crate::app_pointer::{self, PointerControl};

/// Bundled default font (Inter Regular, SIL Open Font License 1.1 —
/// see `assets/fonts/LICENSE-Inter.txt`). Registered in the
/// `FontSystem` by `Host::new` so wasm32 builds (where
/// the font database finds no system fonts) have a guaranteed baseline
/// for shaping. Native builds get it too — system fonts are still
/// available via fontconfig/CoreText, but the bundled font means
/// "no default font" is never the failure mode on any target.
///
/// 398 KB at the regular weight. If we ever ship multiple weights
/// or want to swap to a variable font, this slot is the only place
/// to touch.
pub const DEFAULT_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");

pub struct Host {
    backend: Rc<RefCell<WgpuBackend>>,
    text: Rc<RefCell<TextStore>>,
    font_system: Rc<RefCell<FontSystem>>,
    /// Active platform skin. Plumbed through to the renderer for
    /// widget + keyboard paint, and to the keyboard hit-test path
    /// so taps on synthesized keys land in the right `KeySpec`s.
    skin: Rc<dyn Painter>,
    /// The focused input the keyboard was last reconciled for
    /// ([`Self::sync_keyboard`]). A focus change that did not come from
    /// the host (a field's handle, the Robot) is noticed on the next
    /// frame by comparing against it.
    synced_focus: Option<LayoutNode>,
    /// Presses that landed on a text input, the focused one included
    /// (see [`Host::input_press_count`]).
    input_presses: u64,
    /// The last primary press on a text field, so the next one can tell
    /// a double- or triple-click from a new click.
    last_field_click: Option<FieldClick>,
    /// Active pointer-down interaction, if any. iOS-style: a press
    /// captures a node and a release action; whether the action
    /// fires depends on whether the pointer is still inside the
    /// node when the pointer comes up. Cleared on pointer-up /
    /// pointer-cancel.
    active_press: Option<ActivePress>,
    /// Live post-pan scroll motion (momentum-coast or
    /// rubber-band spring-back). Ticked by
    /// [`Host::tick_animations`] every frame until it settles
    /// (velocity below the threshold for Coast, distance below
    /// epsilon for SpringBack). A fresh pointer-down clears it
    /// (tap-to-catch).
    momentum: Option<ScrollMotion>,
    /// Most recent pointer position in logical px. Updated by
    /// every pointer event so slider drag has fresh coordinates
    /// when the platform only delivers a `down` (no `move`).
    pointer: (f32, f32),
    /// Where the mouse is, while it is over the window: what hover is
    /// tracked against. `None` before the first mouse move and after the
    /// mouse leaves ([`Host::pointer_left`]). Touch never sets it: a
    /// finger has no hover.
    mouse: std::cell::Cell<Option<(f32, f32)>>,
    /// The nodes under the mouse with hover styling or an `on_hover`,
    /// root first: each holds `HOVERED` and has been told it entered.
    hovered: RefCell<Vec<WgpuNode>>,
    /// The pointer shape for what the mouse is over ([`Host::cursor`]),
    /// worked out with the hover.
    cursor: std::cell::Cell<runtime_shared::Cursor>,
    /// The nodes under the current primary press with state styling,
    /// root first, each holding `PRESSED` (`:active` on web): the node
    /// the press hit and every ancestor, interactive or not. Cleared when
    /// the press ends or turns into a scroll.
    press_chain: Vec<WgpuNode>,
    /// Where the press that set `press_chain` went down.
    press_start: (f32, f32),
    /// The current press went down inside a focus-preserving subtree
    /// (`InputOps::mark_preserves_focus`), so it never blurs the focused
    /// field, as on web and AppKit: a combobox's option row or chevron.
    press_keeps_focus: bool,
    /// The press went down on the focused view (or inside it): its
    /// release is not a tap outside that blurs it.
    press_in_focused_view: bool,
    /// The current press hit nothing that acts on it and no scroll view:
    /// plain page. Released where it went down, it is a tap outside the
    /// focused field and blurs it, as a tap on a pressable does.
    plain_press: bool,
    /// A finger held on text, waiting to become a long press that
    /// selects the word under it (`crate::touch_select`).
    touch_hold: Option<TouchHold>,
    /// The edit menu's commands while it is open ([`Host::edit_menu`]),
    /// worked out when it opened; `None` while closed.
    edit_menu: Option<Vec<crate::touch_select::EditCommand>>,
    /// Open the edit menu when the current touch lifts: it made a
    /// selection, or tapped a focused field's caret.
    menu_on_release: bool,
    /// Logical viewport size in CSS pixels. Set by the shell via
    /// [`Host::set_viewport`] on startup and on resize; used to
    /// position the on-screen keyboard against the bottom edge.
    pub(crate) viewport: (f32, f32),
    /// Pre-built text buffers for every on-screen keyboard
    /// label. Constructed once in [`Host::new`] so the renderer's
    /// read-only walk can borrow them straight out — no
    /// per-frame text allocation.
    pub(crate) keyboard_glyphs: HashMap<&'static str, render_text::Buffer>,
    /// Pre-built text buffers for the device chrome (clock,
    /// status digits, etc.). RefCell so the host can refresh
    /// the clock label once a minute without invalidating the
    /// surrounding immutable borrows the renderer holds during
    /// its read-only walk.
    pub(crate) chrome_glyphs: std::cell::RefCell<HashMap<&'static str, render_text::Buffer>>,
    /// Last wall-clock minute we re-shaped the chrome clock
    /// glyph for. The host's tick compares `current_clock_minute()`
    /// against this and re-shapes when the minute rolls over.
    pub(crate) chrome_clock_minute: std::cell::Cell<i64>,
    /// Current rest visibility of the on-screen keyboard:
    /// `0.0` = fully hidden, `1.0` = fully visible. Updated by
    /// [`Host::sync_keyboard`] whenever focus changes; the
    /// transition itself is interpolated by `keyboard_anim`.
    keyboard_value: f32,
    /// In-flight slide animation, if the keyboard is currently
    /// moving between hidden and visible. Cleared automatically
    /// when [`tick_animations`] notices the duration has elapsed.
    keyboard_anim: Option<KeyboardAnim>,
    /// Does the skin draw its own on-screen keyboard (it has key rows)?
    /// Only then does a focused input raise the simulated keyboard band
    /// that clips content and takes taps. Under a native skin the
    /// operating system owns the keyboard, and the shell reports its
    /// height through [`Host::set_system_keyboard_height`].
    simulated_keyboard: bool,
    /// The operating system keyboard's height over the window's bottom
    /// edge, as the shell last reported it. `0.0` when hidden, and
    /// always `0.0` under a skin that simulates its own keyboard.
    system_keyboard_height: f32,
    /// Label of the keyboard key currently shown as pressed, if
    /// any. Set on tap (virtual keyboard) or on physical
    /// keystroke (resolved via [`label_for_key_event`]) and
    /// cleared a fixed duration later — gives every keystroke a
    /// brief visual press-feedback flash regardless of source.
    pub(crate) keyboard_pressed_label: std::cell::Cell<Option<&'static str>>,
    /// The keyboard the simulated keyboard last drew
    /// ([`Self::drawn_keyboard`]): kept while it slides away after the
    /// field blurs, so a digit pad doesn't turn into letters on its way
    /// out.
    drawn_keyboard: std::cell::Cell<SoftKeyboard>,
    /// The drop zone a file drag from outside the app is over, and
    /// whether its last `Entered` accepted the drag ([`Self::file_drag_over`]).
    file_drag: Option<(WgpuNode, bool)>,
    /// Wall-clock at which the press flash was set. Used by
    /// `tick` to clear the label once the flash duration has
    /// elapsed.
    keyboard_pressed_at: std::cell::Cell<Option<Instant>>,
    /// A redraw booked for a time-driven paint that changes nothing in
    /// the tree (the caret's next blink, a spinner's next step), with
    /// when it fires. See [`Self::book_frame`].
    frame_wake: Option<(Instant, runtime_shared::scheduling::ScheduledTask)>,

    /// Live raw-touch interactions tracked by [`TouchId`]. Populated
    /// on `Began` when a `touch_handler` along the hit-test path
    /// returns `consumed: true`; cleared on `Ended` / `Cancelled`.
    /// While present, the host routes subsequent events for the same
    /// id straight to the handler and short-circuits the existing
    /// widget / scroll-pan paths.
    active_touches: HashMap<TouchId, ActiveTouch>,
    /// Handlers that OBSERVE a live touch (answered its `Began` with
    /// `TouchResponse::observe` and let it bubble), deepest first. They
    /// hear every later event before the owner and may take the touch over
    /// ([`Self::route_to_observers`]); the rule is
    /// `runtime_shared::touch::router`'s.
    observed_touches: HashMap<TouchId, Vec<ActiveTouch>>,
    /// Navigator-header hit regions collected during the last
    /// render. Each entry binds a screen-rect inside a header
    /// strip to a [`HeaderHitAction`] keyed on the owning
    /// navigator's `WgpuNode`. The renderer writes this every
    /// frame; the pointer-down dispatch consults it before
    /// running the normal hit-test walk so a tap on the back
    /// chevron or a `header_left`/`header_right` icon dispatches
    /// the right navigator command without ever reaching the
    /// screen subtree.
    pub(crate) header_hits: std::cell::RefCell<Vec<HeaderHit>>,
    /// Last MOUSE position delivered to the app-level pointer sink —
    /// the base for `Move` `dx`/`dy`, and the lock point (the position
    /// every locked `Move` reports). Separate from [`Self::pointer`],
    /// which touch events also update.
    app_pointer_last: Option<(f32, f32)>,
    /// Latest keyboard modifier state (from `modifiers_changed` and from
    /// key events), stamped onto app-level pointer events.
    modifiers: render_api::KeyModifiers,
    /// The scroll view the current wheel gesture moves, if one is in
    /// progress. See [`WheelLatch`].
    wheel_latch: Option<WheelLatch>,
    /// Where the trackpad gesture is. See [`WheelStage`].
    wheel_stage: WheelStage,
}

/// One tappable header-bar slot. Pushed during render by
/// `paint_navigator_header`; resolved by pointer dispatch.
///
/// `navigator` is `Weak` so the per-frame hit registry can't
/// pin a navigator alive past its real lifetime. The renderer
/// rewrites `host.header_hits` every frame, and replacing the
/// vec drops the previous entries' Rcs synchronously — if those
/// Rcs were strong and the old vec held the last reference to a
/// popped navigator, the cascade would walk into
/// `NavigatorControl` → `scopes` HashMap → inner `Scope::drop`
/// → `StyleHandle::drop` → `backend.borrow_mut()` panic, because
/// the renderer is currently holding `backend.borrow_mut()`.
pub(crate) struct HeaderHit {
    pub rect: (f32, f32, f32, f32),
    pub navigator: std::rc::Weak<std::cell::RefCell<crate::node::NodeData>>,
    pub action: HeaderHitAction,
}

/// Currently unreachable: no navigator handler on this backend mounts
/// native header/drawer chrome (docs/runtime-v2-deletion-baseline.md
/// §2.3). Kept as the substrate a scene-registry navigator handler will
/// drive.
#[allow(dead_code)]
/// What to do when a header hit is resolved on pointer-up.
#[derive(Clone)]
pub(crate) enum HeaderHitAction {
    /// Pop the owning navigator's stack.
    Back,
    /// Close the owning drawer navigator. Used by the scrim's
    /// tap-outside-to-close region — distinct from `Back` so
    /// the dispatcher doesn't try to pop a drawer (which would
    /// panic; drawers don't handle Pop).
    CloseDrawer,
    /// Fire the screen's `header_left` button's `on_press`.
    /// Cached at hit-collect time so the dispatch doesn't have
    /// to walk the screen tree to find the active one.
    HeaderLeft(Rc<dyn Fn()>),
    /// Fire the screen's `header_right` button's `on_press`.
    HeaderRight(Rc<dyn Fn()>),
}

/// One in-flight raw-touch interaction. Cached so subsequent
/// `Moved` / `Ended` / `Cancelled` events for the same [`TouchId`]
/// dispatch directly to the owning handler without re-running the
/// responder-chain walk.
struct ActiveTouch {
    /// The owning node — the one whose `touch_handler` returned
    /// `consumed: true` at `Began`. Kept so we can recompute the
    /// origin per event (layout can shift between events).
    node: WgpuNode,
    /// Cached handler closure. Equivalent to
    /// `node.borrow().touch_handler.clone().unwrap()` but kept here
    /// to avoid the borrow on every move.
    handler: TouchHandler,
    /// `true` once the handler returned `claim: true` on any event
    /// in this interaction. Suppresses competing dispatch (currently
    /// a no-op on wgpu since we already short-circuit on consume;
    /// future scroll-coexistence logic will read this).
    claimed: bool,
}

#[derive(Copy, Clone, Debug)]
struct KeyboardAnim {
    from: f32,
    to: f32,
    started: Instant,
    duration: Duration,
    easing: Easing,
}

/// In-flight scroll-motion driving a scrollview's offset over
/// time. Two flavors:
/// - `Coast` — exponential-decay momentum after a fling. Drives
///   `offset += -velocity * dt`, decays `velocity *= exp(-k*dt)`.
/// - `SpringBack` — exponential approach to a target offset
///   after a rubber-band overshoot. Drives
///   `offset += (target - offset) * (1 - exp(-k*dt))`.
struct ScrollMotion {
    scrollview: WgpuNode,
    kind: ScrollMotionKind,
    last_tick: Instant,
}

enum ScrollMotionKind {
    Coast { velocity: (f32, f32) },
    SpringBack { target: (f32, f32) },
}

/// A drag that scrolls. The scroll view it moves is picked once, when
/// the drag passes [`PAN_THRESHOLD`] and its direction is known
/// ([`pick_pan_target`]), and then keeps the whole drag: crossing a
/// nested scroller mid-drag never hands the drag to it.
struct PanGesture {
    /// The scroll views under the press, innermost first.
    chain: Vec<WgpuNode>,
    /// The scroll view this drag moves; `None` until picked.
    scrollview: Option<WgpuNode>,
    /// Pointer position the next delta is measured from. It stays at
    /// `start` until a target is picked, so the first scroll applies
    /// the drag the threshold held back and the content stays under
    /// the pointer.
    last: (f32, f32),
    /// When `last` was taken, for the smoothed `velocity` (px/sec in
    /// screen space) handed to the momentum kick-off on release.
    last_time: Instant,
    velocity: (f32, f32),
    /// Pointer position at press-down. `pointer_up` measures total
    /// motion against it to tell a real pan from a tap on empty space.
    start: (f32, f32),
    /// A finger went down on a text field: a tap there placed its caret
    /// and keeps it focused, where a tap on empty space is a tap outside.
    on_field: bool,
}

impl PanGesture {
    fn new(chain: Vec<WgpuNode>, start: (f32, f32)) -> Self {
        PanGesture {
            chain,
            scrollview: None,
            last: start,
            last_time: Instant::now(),
            velocity: (0.0, 0.0),
            start,
            on_field: false,
        }
    }
}

/// The scroll view a wheel gesture is latched to. Every event of the
/// gesture goes to it, wherever the pointer is: content scrolling
/// under a still cursor must not hand the gesture to the nested
/// scroller that slides beneath it, and a latched scroller that
/// reaches its end keeps the rest of the gesture instead of chaining
/// to its parent (the browsers' wheel latching). A new gesture picks
/// again ([`pick_scroll_target`]); [`WheelStage`] says when one starts.
struct WheelLatch {
    scrollview: WgpuNode,
    last: Instant,
}

/// Where the trackpad gesture feeding the wheel is, read from the
/// shell's [`ScrollPhase`]s.
#[derive(Clone, Copy, Debug, PartialEq)]
enum WheelStage {
    /// No phased gesture in progress: a mouse wheel, a platform that
    /// reports no phases, or the gap between trackpad gestures. A
    /// gesture here ends after [`WHEEL_LATCH_IDLE`].
    Unphased,
    /// Fingers on the trackpad.
    Touching,
    /// Fingers lifted at `at`. A `Started` within [`MOMENTUM_HANDOFF`]
    /// is the momentum that follows a fling (winit reports its start
    /// as `Started` too); a later one is fingers going down again.
    Lifted { at: Instant },
    /// Momentum after a fling. Fingers going down again end it with a
    /// fresh `Started`, which starts a new gesture where they are.
    Coasting,
}

/// How long a gesture without phases stays latched after its last
/// event. A wheel's notches arrive well inside this, while a
/// deliberate move to another scroller and a new scroll takes longer.
const WHEEL_LATCH_IDLE: Duration = Duration::from_millis(300);

/// How soon after the fingers lift a `Started` counts as the momentum
/// that follows. AppKit sends momentum's start in the same burst as
/// the lift; fingers cannot go down again that fast.
const MOMENTUM_HANDOFF: Duration = Duration::from_millis(100);

/// Offset slack (px) under which a scroller counts as at its edge, so
/// float residue from clamping never makes a scroller at its end look
/// movable.
const SCROLL_EDGE_EPSILON: f32 = 0.5;

/// What a pointer-down created. Lives only while the pointer is
/// held; cleared on up/cancel.
enum ActivePress {
    /// Pressable / Button / Toggle: press → maybe-fire on release.
    /// If `scroll_chain` is non-empty, dragging past [`PAN_THRESHOLD`]
    /// converts this into a `Pan` (cancelling the click).
    Click {
        node: WgpuNode,
        action: ReleaseAction,
        /// `true` while the pointer is over the captured node.
        /// Toggles as the pointer moves in/out of the bounds; the
        /// release action fires only if `over` is true at up.
        over: bool,
        /// The scroll views at the press origin, innermost first
        /// ([`scroll_chain_at`]). Lets a deliberate drag upgrade the
        /// press into a pan.
        scroll_chain: Vec<WgpuNode>,
        /// Pointer position at press-down. Used to measure the
        /// drag distance against [`PAN_THRESHOLD`].
        start: (f32, f32),
    },
    /// Phone-style pan scrolling: pointer-drag inside (or starting
    /// from empty space within) a scrollview translates the
    /// content with the cursor. See [`PanGesture`].
    Pan(PanGesture),
    /// Slider: press fires the initial value, every move updates,
    /// release just ends the drag.
    SliderDrag { node: WgpuNode },
    /// A `PressActivation::Down` pressable that already fired at the
    /// down. It owns the rest of the press: moves neither track `over`
    /// nor upgrade to a pan, and the release only clears PRESSED — one
    /// press is one action.
    HeldDown { node: WgpuNode },
    /// A mouse press in a text field: dragging selects. After a double-
    /// or triple-click (`clicks`) the selection grows by whole words or
    /// lines from `origin`, the word or line the click selected.
    TextSelect { node: WgpuNode, clicks: u8, origin: std::ops::Range<usize> },
    /// A finger dragging a selection handle (`crate::touch_select`). The
    /// moving end follows the finger offset by `grab`, from where the
    /// finger took the handle to the middle of its caret.
    Handle { drag: HandleDrag, grab: (f32, f32) },
}

/// A finger held on text: a long press once held [`LONG_PRESS`] within
/// [`LONG_PRESS_SLOP`] of `start`.
///
/// [`LONG_PRESS`]: crate::touch_select::LONG_PRESS
/// [`LONG_PRESS_SLOP`]: crate::touch_select::LONG_PRESS_SLOP
struct TouchHold {
    id: PointerId,
    start: (f32, f32),
    at: Instant,
    target: HoldTarget,
}

/// What a long press selects a word of.
enum HoldTarget {
    /// The text field the finger went down on (and focused).
    Field(WgpuNode),
    /// A read-only text the reader may select.
    Text(WgpuNode, crate::text_select::Selectable),
}

/// The end of a selection that stays put while a finger drags the other
/// end's handle.
enum HandleDrag {
    /// In a field: the fixed end's byte offset.
    Field { node: WgpuNode, fixed: usize },
    /// In read-only text.
    Text { fixed: crate::text_select::TextPoint },
}

/// A press on a text field, for counting multi-clicks.
#[derive(Clone, Copy)]
struct FieldClick {
    at: Instant,
    position: (f32, f32),
    layout: LayoutNode,
    clicks: u8,
}

/// How soon, and how near, a press must follow the last on the same
/// field to count as its double- or triple-click: the common platform
/// default interval, and a few px of hand movement.
const MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(500);
const MULTI_CLICK_SLOP: f32 = 4.0;

enum ReleaseAction {
    /// Pressable / Button.
    Fire(Rc<dyn Fn()>),
    /// Toggle: read current value at fire time and pass !current to
    /// `on_change`. Reading at release rather than press keeps us
    /// honest if the signal flipped via another path during the
    /// press.
    FlipToggle(Rc<dyn Fn(bool)>),
}

impl Host {
    pub fn new(skin: Rc<dyn Painter>, color_scheme: ColorScheme) -> Self {
        // Clocks FIRST: everything below may read time (the chrome
        // clock glyphs read the wall clock; every animation, momentum
        // scroll and caret blink reads `crate::time::Instant`). With no
        // source installed `now_micros()` reads 0 forever and every
        // animation freezes on its first frame. First install wins, so
        // a host that installed its own source earlier (host-web, via
        // backend-web's `performance.now()` / `js Date` sources) keeps
        // it — which is also what keeps a sim skin's non-`Web` platform
        // from constructing the std-backed default on wasm32.
        runtime_shared::time::install_default_time_source(skin.platform());
        let simulated_keyboard = !skin.keyboard_rows().is_empty();
        let text = Rc::new(RefCell::new(TextStore::new()));
        let font_system = Rc::new(RefCell::new(FontSystem::new()));
        // Register the bundled default font BEFORE anything reads from
        // the font system. On wasm32 there are no system fonts at all
        // — `FontSystem::new()` returns an empty DB and the very
        // first text shape (the keyboard glyph cache below) would
        // find no face to shape with. On native
        // the system DB is populated via fontconfig/CoreText, but we
        // still register Inter so every host has a guaranteed
        // baseline font regardless of platform.
        // With `bundled-mono` the JetBrains Mono subset loads too, and
        // generic families are pointed at loaded faces, or a generic
        // matches nothing (`text::load_bundled_fonts`).
        crate::text::load_bundled_fonts(font_system.borrow_mut().db_mut());
        // Pre-build keyboard glyph buffers for the active skin
        // while we have exclusive access to the font system. Cheap
        // (~30 small Buffers); the alternative is mutating the
        // font system from the read-only render walk, which would
        // require a `RefCell` borrow dance on the hot path.
        let keyboard_glyphs =
            keyboard::build_glyph_cache(&mut font_system.borrow_mut(), skin.as_ref());
        // Pre-build the device-chrome glyph buffers (clock,
        // battery percent, etc.) the same way. The clock label
        // gets refreshed every minute from `refresh_clock_glyph`
        // — same Buffer key, new shape on each minute boundary,
        // so the renderer keeps reading from this cache without
        // reshaping per-frame.
        let chrome_glyphs = build_chrome_glyph_cache(&mut font_system.borrow_mut(), skin.as_ref());
        // Push the skin's safe-area metrics into the framework's
        // reactive signal so any `.safe_area(TOP | BOTTOM)`
        // container in the app subtree inset itself off the
        // device chrome. Idempotent — `set_safe_area_insets`
        // is signal-compare-and-set. Two sinks, same value: the
        // vocabulary's per-world source (author `safe_area_insets()`
        // and every container's re-apply effect — this runs before
        // the world exists, so it seeds the ctx) and the shared
        // value the dev client resolves wire opt-ins against.
        runtime_vocabulary::safe_area::push(skin.safe_area_insets());
        runtime_shared::set_safe_area_insets(skin.safe_area_insets());
        let backend = Rc::new(RefCell::new(WgpuBackend::new(
            text.clone(),
            font_system.clone(),
            color_scheme,
            skin.clone(),
        )));
        // Plumb a weak self-reference into the backend.
        let _ = backend
            .borrow()
            .self_weak
            .set(std::rc::Rc::downgrade(&backend));
        // ALSO publish the weak via a thread-local handle so the
        // framework's animation subscribers (which reach the backend
        // from outside any current backend borrow) can route
        // per-frame writes through `set_animated_f32` /
        // `set_animated_color`. Same shape as iOS's
        // `install_global_self`.
        crate::backend_impl::install_global_self(std::rc::Rc::downgrade(&backend));
        Self {
            backend,
            text,
            font_system,
            skin,
            synced_focus: None,
            input_presses: 0,
            last_field_click: None,
            active_press: None,
            momentum: None,
            pointer: (0.0, 0.0),
            mouse: std::cell::Cell::new(None),
            hovered: RefCell::new(Vec::new()),
            cursor: std::cell::Cell::new(runtime_shared::Cursor::Default),
            press_chain: Vec::new(),
            press_start: (0.0, 0.0),
            press_keeps_focus: false,
            press_in_focused_view: false,
            plain_press: false,
            touch_hold: None,
            edit_menu: None,
            menu_on_release: false,
            viewport: (0.0, 0.0),
            keyboard_glyphs,
            chrome_glyphs: std::cell::RefCell::new(chrome_glyphs),
            chrome_clock_minute: std::cell::Cell::new(current_clock_minute()),
            keyboard_value: 0.0,
            keyboard_anim: None,
            simulated_keyboard,
            system_keyboard_height: 0.0,
            keyboard_pressed_label: std::cell::Cell::new(None),
            drawn_keyboard: std::cell::Cell::new(SoftKeyboard::default()),
            file_drag: None,
            keyboard_pressed_at: std::cell::Cell::new(None),
            frame_wake: None,
            active_touches: HashMap::new(),
            observed_touches: HashMap::new(),
            header_hits: std::cell::RefCell::new(Vec::new()),
            app_pointer_last: None,
            modifiers: render_api::KeyModifiers::default(),
            wheel_latch: None,
            wheel_stage: WheelStage::Unphased,
        }
    }

    /// Tell the host the current logical viewport size. The
    /// shell calls this on window creation and on resize so the
    /// on-screen keyboard knows where the bottom of the screen
    /// is.
    pub fn set_viewport(&mut self, w: f32, h: f32) {
        self.viewport = (w, h);
        // What a Robot verb lays out a changed tree at before the first
        // frame (`lay_out_if_stale`); each layout pass records its own.
        if let Ok(mut backend) = self.backend.try_borrow_mut() {
            backend.layout_viewport = Some([w, h]);
        }
        // The logical viewport is this backend's author-visible
        // viewport, and this method is its one source of truth —
        // forward it into the mounted world's viewport ctx so
        // breakpoint-dependent reactivity tracks it live (no-op TLS
        // read on embedded boots; deliberately NOT a write to the
        // global `runtime_shared::set_viewport_size` signal — see
        // newcore.rs, "Viewport source", for the embedded-simulator
        // clobber rationale).
        crate::newcore::forward_viewport(runtime_shared::ViewportSize {
            width: w,
            height: h,
        });
    }

    /// Tell the host the display scale: physical surface pixels per
    /// logical pixel (a letterboxed device profile scaled into a window
    /// counts). Forwarded into the mounted world's viewport ctx, where
    /// `srcset` images pick by it (no-op on embedded boots, like
    /// [`Self::set_viewport`]).
    pub fn set_display_scale(&mut self, scale: f32) {
        crate::newcore::forward_display_scale(scale);
    }

    /// Is the simulator's on-screen keyboard currently visible
    /// (or animating in)? `true` means the renderer should paint
    /// it. The actual position is interpolated via
    /// [`Host::sample_keyboard`]; this method is a coarse
    /// "should I paint anything at all" check.
    /// The keyboard a skin that draws its own shows: the focused field's
    /// kind and return key ([`Self::focused_soft_keyboard`]), or the last
    /// one drawn while the keyboard slides away. The paint pass and the
    /// key hit-test both read it, so a key lands where it is drawn.
    pub fn drawn_keyboard(&self) -> SoftKeyboard {
        if let Some(kb) = self.focused_soft_keyboard() {
            self.drawn_keyboard.set(kb);
        }
        self.drawn_keyboard.get()
    }

    /// A guard that reports text-area selection moves when it drops, at
    /// the end of an input entry point, with every borrow it took released
    /// ([`crate::backend_impl::report_selection_changes`]).
    fn selection_report(&self) -> SelectionReport {
        SelectionReport(self.backend.clone())
    }

    pub fn keyboard_visible(&self) -> bool {
        self.simulated_keyboard && (self.keyboard_target().is_some() || self.keyboard_anim.is_some())
    }

    /// The shell reports the operating system keyboard: the `height` it
    /// covers over the window's bottom edge (`0.0` when it hides) and the
    /// timing of its move there. Under a skin that draws its own keyboard
    /// this is ignored; that skin's band is the keyboard.
    ///
    /// Publishes the value as `keyboard_inset()`, so author code and
    /// avoiding views react to the real keyboard, and scrolls a focused
    /// input up out from under it, as the simulated keyboard's focus-in
    /// does.
    pub fn set_system_keyboard_height(&mut self, height: f32, transition: runtime_shared::Transition) {
        if self.simulated_keyboard {
            return;
        }
        let height = height.max(0.0);
        self.system_keyboard_height = height;
        runtime_vocabulary::keyboard::push(runtime_shared::KeyboardInset::new(height, transition));
        self.move_keyboard_avoiders(Some(transition), Instant::now());
        if height > 0.0 {
            self.auto_scroll_focused_into_view(Instant::now());
        }
        crate::scheduler::request_redraw();
    }

    /// Bring every `keyboard_avoiding_view` to its overlap with the system
    /// keyboard: the part of the view's bottom edge below the keyboard's
    /// top. `Padding` pads the view's bottom by it (the next frame's
    /// layout re-flows its content, once, as Android does); `Translate`
    /// lifts the view by it, sliding on the keyboard's own `transition`
    /// when the avoider is `animated`. With no `transition` (the per-frame
    /// reconcile, for an avoider mounted or moved while the keyboard is
    /// up) every change applies at once. Returns whether anything moved.
    fn move_keyboard_avoiders(&mut self, transition: Option<runtime_shared::Transition>, now: Instant) -> bool {
        let height = self.system_keyboard_height;
        let kb_top = self.viewport.1 - height;
        let mut guard = self.backend.borrow_mut();
        let b = &mut *guard;
        b.keyboard_avoiders.retain(|a| a.node.strong_count() > 0);
        let mut moved = false;
        for i in 0..b.keyboard_avoiders.len() {
            let Some(node) = b.keyboard_avoiders[i].node.upgrade() else { continue };
            let layout = node.borrow().layout;
            if b.layout.is_dropped(layout) {
                continue;
            }
            // Measured where layout puts the view, without its own lift.
            let lift = node.borrow().keyboard_lift;
            let origin = absolute_origin(b, &node);
            let bottom = origin.1 + lift + b.layout.frame_of(layout).height;
            let overlap = if height > 0.0 {
                runtime_shared::keyboard_overlap(bottom, kb_top)
            } else {
                0.0
            };
            let a = &mut b.keyboard_avoiders[i];
            if a.applied == overlap {
                continue;
            }
            a.applied = overlap;
            moved = true;
            match a.avoid.behavior {
                runtime_shared::KeyboardAvoidBehavior::Padding => {
                    b.layout.set_keyboard_padding(layout, overlap);
                }
                runtime_shared::KeyboardAvoidBehavior::Translate => {
                    match transition.filter(|t| a.avoid.animated && t.duration_ms > 0) {
                        Some(t) => {
                            a.lift = Some(crate::backend_impl::LiftTween {
                                from: lift,
                                to: overlap,
                                started: now,
                                duration: Duration::from_millis(t.duration_ms as u64),
                                easing: t.easing,
                            });
                        }
                        None => {
                            a.lift = None;
                            node.borrow_mut().keyboard_lift = overlap;
                        }
                    }
                }
            }
        }
        drop(guard);
        if moved {
            crate::scheduler::request_redraw();
        }
        moved
    }

    /// Advance the `Translate` avoiders' lift slides. Returns whether one
    /// is still moving, so the frame loop keeps running.
    fn tick_keyboard_lifts(&mut self, now: Instant) -> bool {
        let mut alive = false;
        let mut b = self.backend.borrow_mut();
        for a in b.keyboard_avoiders.iter_mut() {
            let Some(tween) = a.lift else { continue };
            let (lift, running) = tween.sample(now);
            if let Some(node) = a.node.upgrade() {
                node.borrow_mut().keyboard_lift = lift;
            }
            if running {
                alive = true;
            } else {
                a.lift = None;
            }
        }
        alive
    }

    /// How much of the viewport's bottom the keyboard covers once it
    /// rests: the simulated band's height, or the system keyboard's.
    fn keyboard_cover_height(&self) -> f32 {
        if self.simulated_keyboard {
            KEYBOARD_HEIGHT
        } else {
            self.system_keyboard_height
        }
    }

    /// Current keyboard slide value, in `[0.0, 1.0]`:
    /// - `0.0` = fully hidden (off-screen below the viewport)
    /// - `1.0` = fully visible (resting at the bottom)
    /// The renderer translates the keyboard's y-position by
    /// `(1.0 - value) * KEYBOARD_HEIGHT` so the slide is
    /// continuous across frames.
    pub fn sample_keyboard(&self, now: Instant) -> f32 {
        let Some(a) = &self.keyboard_anim else {
            return self.keyboard_value;
        };
        let dur = a.duration.as_secs_f32();
        if dur <= 0.0 {
            return a.to;
        }
        let elapsed = now.saturating_duration_since(a.started).as_secs_f32();
        if elapsed >= dur {
            return a.to;
        }
        let t = elapsed / dur;
        let eased = ease(a.easing, t);
        a.from + (a.to - a.from) * eased
    }

    /// Release keyboard focus held by an input that has since gone
    /// `disabled` (`StyleOps::set_disabled`). Returns `true` when focus
    /// was dropped.
    ///
    /// The backend that receives `set_disabled` does not move focus, so
    /// the host re-checks the node's `disabled` flag
    /// at every point focus is consumed: each frame (`tick`), each key
    /// (`key`) and each press (`pointer_down`). Checking in `key` as well
    /// as `tick` is what makes it airtight — a keystroke that arrives
    /// before the next frame after the disable is still refused.
    /// Mirrors the other backends dropping first responder / DOM focus
    /// the moment a control goes inert.
    pub(crate) fn drop_inert_focus(&mut self) -> bool {
        // Disabled, or a view whose `focusable` was turned off (a text
        // field is never `focusable`; any other kind holds focus only
        // while it is).
        let inert = self.focused_input().is_some_and(|n| {
            let n = n.borrow();
            n.disabled || (!n.focusable && !matches!(n.kind, NodeKind::TextInput { .. } | NodeKind::TextArea { .. }))
        });
        if inert {
            self.set_focused_input(None);
            self.sync_keyboard();
        }
        inert
    }

    /// Reconcile the keyboard's rest value with the current focus
    /// state. Call after any event that may have changed focus
    /// (pointer-down on a non-input, key Escape, …). If the rest
    /// value differs from the focus state, kick off a slide
    /// animation between them — and, on focus-in, push the
    /// scrollview up so the input sits above the keyboard's
    /// final rest position (iOS auto-scroll).
    fn sync_keyboard(&mut self) {
        self.synced_focus = self.focused_input_layout();
        if !self.simulated_keyboard {
            // The operating system raises its own keyboard; once the
            // shell reports its height, `set_system_keyboard_height`
            // scrolls the input clear. A keyboard already up when focus
            // moves to another input does the same here.
            if self.keyboard_target().is_some() && self.system_keyboard_height > 0.0 {
                self.auto_scroll_focused_into_view(Instant::now());
            }
            return;
        }
        let desired: f32 = if self.keyboard_target().is_some() {
            1.0
        } else {
            0.0
        };
        if (desired - self.keyboard_value).abs() < f32::EPSILON {
            return;
        }
        let now = Instant::now();
        let from = self.sample_keyboard(now);
        self.keyboard_value = desired;
        self.keyboard_anim = Some(KeyboardAnim {
            from,
            to: desired,
            started: now,
            duration: Duration::from_millis(KEYBOARD_ANIM_MS as u64),
            easing: Easing::EaseOut,
        });
        crate::scheduler::request_redraw();

        // On focus-in, scroll the input into view above the
        // keyboard's final position. iOS does this automatically
        // via `UIScrollView`'s content-inset; we emulate by
        // tweening the scrollview's offset.
        if desired > 0.5 {
            self.auto_scroll_focused_into_view(now);
        }
    }

    /// If the currently focused input sits below the keyboard's
    /// final top edge, scroll its enclosing `ScrollView` up by
    /// enough to put the input's bottom edge above the keyboard
    /// (plus a small margin). Re-uses the SpringBack scroll
    /// motion for a smooth eased transition.
    fn auto_scroll_focused_into_view(&mut self, now: Instant) {
        let Some(input) = self.focused_input() else {
            return;
        };
        let target_layout = input.borrow().layout;
        let (vw, vh) = self.viewport;
        if vw <= 0.0 || vh <= 0.0 {
            return;
        }
        let cover = self.keyboard_cover_height();
        if cover <= 0.0 {
            return;
        }
        let kb_top = vh - cover.min(vh);

        let backend = self.backend.borrow();
        let Some(root) = backend.roots.first() else {
            return;
        };
        let root = root.clone();

        // Locate the input's absolute frame *and* its enclosing
        // scrollview (innermost) in a single pre-order walk.
        let Some((input_y, input_h, sv)) =
            find_input_in_scrollview(&backend, &root, target_layout, 0.0, 0.0, None)
        else {
            return;
        };
        let input_bottom = input_y + input_h;
        let want_visible_bottom = kb_top - KEYBOARD_INPUT_MARGIN;
        if input_bottom <= want_visible_bottom {
            // Already above the keyboard's projected position.
            return;
        }

        // Push the scrollview's offset_y down by the overlap so
        // the input rides just above the keyboard. Clamp to the
        // scrollview's max so we never request an impossible
        // offset.
        let frame = backend.layout.frame_of(sv.borrow().layout);
        let extent = scrollview_content_extent(&backend, &sv);
        let max_y = (extent.1 - frame.height).max(0.0);
        let (cur_x, cur_y) = match &sv.borrow().kind {
            NodeKind::ScrollView {
                offset_x, offset_y, ..
            } => (*offset_x, *offset_y),
            _ => return,
        };
        drop(backend);
        let delta = input_bottom - want_visible_bottom;
        let target_y = (cur_y + delta).clamp(0.0, max_y);
        if (target_y - cur_y).abs() < f32::EPSILON {
            return;
        }
        self.momentum = Some(ScrollMotion {
            scrollview: sv,
            kind: ScrollMotionKind::SpringBack {
                target: (cur_x, target_y),
            },
            last_tick: now,
        });
        crate::scheduler::request_redraw();
    }

    // ---------------- Read-only accessors used by the renderer ---

    pub fn backend(&self) -> &Rc<RefCell<WgpuBackend>> {
        &self.backend
    }
    pub fn text_store(&self) -> &Rc<RefCell<TextStore>> {
        &self.text
    }
    pub fn font_system(&self) -> &Rc<RefCell<FontSystem>> {
        &self.font_system
    }

    // ---------------- Async font loading (web host) -------------
    //
    // On native, `face!` fonts are baked into the binary and loaded
    // synchronously at `register_asset`. On web, `embed-font-bytes`
    // is off, so fonts are served files; the host shell fetches them
    // and feeds the bytes back through these three calls (drain URLs
    // → load each fetched buffer → invalidate so text re-shapes).

    /// Take the served-font URLs the app registered without inline
    /// bytes (web path). Empty on native. The host shell fetches each
    /// and calls [`Host::load_font_bytes`].
    pub fn take_pending_font_urls(&self) -> Vec<String> {
        self.backend.borrow_mut().drain_pending_font_urls()
    }

    /// Feed fetched font bytes into the text shaper's font database.
    /// The font database only grows, so this is safe any time; pair
    /// with [`Host::invalidate_text_layout`] when fonts arrive after
    /// text was already shaped.
    pub fn load_font_bytes(&self, bytes: Vec<u8>) {
        self.font_system.borrow_mut().db_mut().load_font_data(bytes);
    }

    /// Feed the bytes fetched from `url`, one of
    /// [`Host::take_pending_font_urls`]. Known as the font asset
    /// registered there, so a typeface that declares it finds it by the
    /// declared name, and unregistering the asset releases it; bytes from
    /// any other URL load as [`Host::load_font_bytes`] does. Pair with
    /// [`Host::invalidate_text_layout`] as that does.
    pub fn load_font_bytes_from(&self, url: &str, bytes: Vec<u8>) {
        let mut b = self.backend.borrow_mut();
        let mut fs = self.font_system.borrow_mut();
        if let Err(bytes) = b.typefaces.load_url(&mut fs, url, bytes) {
            fs.db_mut().load_font_data(bytes);
        }
    }

    /// Mark every shaped text node dirty so the next layout pass
    /// re-measures (and thus re-shapes) it against the current font
    /// database. Called once after late-arriving fonts load so text
    /// that fell back to the embedded default re-shapes to its real
    /// face. No-op visually if nothing was shaped yet.
    pub fn invalidate_text_layout(&self) {
        // `font_metrics` signals answer from the font database too.
        runtime_shared::backend::fonts_changed();
        let nodes: Vec<LayoutNode> = self.text.borrow().buffers.keys().copied().collect();
        if nodes.is_empty() {
            return;
        }
        let mut backend = self.backend.borrow_mut();
        for node in nodes {
            backend.layout.mark_dirty(node);
        }
        drop(backend);
        crate::scheduler::request_redraw();
    }

    /// The active skin. Renderer borrows this every frame to
    /// paint widget chrome + the on-screen keyboard.
    pub fn skin(&self) -> &Rc<dyn Painter> {
        &self.skin
    }
    /// How many presses have landed on a text input: one that focused
    /// it, or one on the input that already had focus. A shell that
    /// raises the system keyboard compares this with the count it last
    /// saw, because a press on the focused input changes nothing else it
    /// can see: after the user dismisses the keyboard (Android's Back,
    /// the iPad's hide key) the input keeps its focus, and a tap on it
    /// should bring the keyboard back. Only presses count, never a
    /// programmatic focus.
    pub fn input_press_count(&self) -> u64 {
        self.input_presses
    }

    /// The text input holding keyboard focus (kept on the backend).
    pub(crate) fn focused_input(&self) -> Option<WgpuNode> {
        self.backend.borrow().focused_input.clone()
    }

    /// Move keyboard focus, notifying the fields involved
    /// ([`crate::backend_impl::move_focus`]).
    pub(crate) fn set_focused_input(&mut self, node: Option<WgpuNode>) {
        let same = match (self.focused_input(), &node) {
            (Some(a), Some(b)) => Rc::ptr_eq(&a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.edit_menu = None;
        }
        crate::backend_impl::move_focus(&self.backend, node);
    }

    /// The layout of the node that wants the keyboard: a focused text
    /// field, or a focused view with `on_text`. A mobile shell raises its
    /// soft keyboard by this; a keys-only focusable view does not (a game
    /// board needs no keyboard).
    pub fn focused_input_layout(&self) -> Option<LayoutNode> {
        self.keyboard_target().map(|n| n.borrow().layout)
    }

    /// The focused node, when it takes text: a text field, or a focusable
    /// view with `on_text`.
    pub(crate) fn keyboard_target(&self) -> Option<WgpuNode> {
        self.focused_input().filter(|n| {
            let n = n.borrow();
            !n.focusable || n.view_input.text.is_some()
        })
    }

    /// The focused node when it is a focusable view.
    pub(crate) fn focused_view(&self) -> Option<WgpuNode> {
        self.focused_input().filter(|n| n.borrow().focusable)
    }

    /// The system keyboard a phone shell raises for the node that wants
    /// one ([`Self::focused_input_layout`]): the field's keyboard kind and
    /// return key, whether it masks its text, and whether it is a text area.
    /// A focusable view with `on_text` gets the default single-line
    /// keyboard. `None` when nothing wants the keyboard.
    ///
    /// The platform reads these when its keyboard comes up, so a shell
    /// compares this with what it last handed the platform, each frame
    /// while a field has focus, and restarts the keyboard when it changes:
    /// focus moving to a field with another keyboard, or a live kind
    /// changing mid-edit.
    pub fn focused_soft_keyboard(&self) -> Option<SoftKeyboard> {
        let node = self.keyboard_target()?;
        let data = node.borrow();
        Some(match &data.kind {
            NodeKind::TextInput { keyboard, return_key, secure, .. } => {
                SoftKeyboard { kind: *keyboard, return_key: *return_key, secure: *secure, multiline: false }
            }
            NodeKind::TextArea { return_key, .. } => {
                SoftKeyboard { return_key: *return_key, multiline: true, ..SoftKeyboard::default() }
            }
            _ => SoftKeyboard::default(),
        })
    }

    /// Whether a text input a screen share must not show is on screen:
    /// one whose `content_sensitivity`, or else `app`'s (the app-wide
    /// setting), is `Sensitive`, or a masked one under `Auto` (Android
    /// counts every password field sensitive). "On screen" is the painted
    /// tree: under the root, on a navigator's shown screen, not in a portal
    /// hidden behind another screen. A field scrolled out of its scroller
    /// still counts, as an Android view does while it is attached and
    /// visible.
    ///
    /// The Android GPU shell marks its view with it
    /// (`View.setContentSensitivity`), the one view the system sees. Walks
    /// the tree only while a field that could count exists, so a frame
    /// without one costs a check of an empty list.
    pub fn shows_sensitive_text(&self, app: ContentSensitivity) -> bool {
        let root = {
            let mut backend = self.backend.borrow_mut();
            backend.sensitive_candidates.retain(|w| w.strong_count() > 0);
            let any = backend.sensitive_candidates.iter().filter_map(|w| w.upgrade()).any(|n| is_sensitive_input(&n, app));
            if !any {
                return false;
            }
            backend.root()
        };
        root.is_some_and(|root| shows_sensitive_input(&root, app))
    }

    /// Advance the per-frame state that the renderer samples:
    /// - the tween engine (toggle slide, theme crossfade, …)
    /// - momentum scroll (post-pan deceleration)
    /// - keyboard slide animation
    /// - caret blink (drives a continuous redraw while a
    ///   TextInput is focused so the blink stays in motion)
    ///
    /// Returns `true` if anything still needs animation — the
    /// shell's render loop should `request_redraw` so the next
    /// frame catches the next step.
    /// Deliver the Robot's queued pointer and key input (see
    /// `WgpuBackend::injected_pointer` / `injected_keys`) through the entry points a shell's
    /// real events use. [`Self::tick`] calls it each frame; a shell that
    /// can be woken without drawing (a covered desktop window gets no
    /// redraws) also calls it when woken, so the input does not wait for
    /// the window to be visible. Returns whether anything was delivered.
    pub fn pump_injected_input(&mut self) -> bool {
        let injected = std::mem::take(&mut self.backend.borrow_mut().injected_pointer);
        let keys = std::mem::take(&mut self.backend.borrow_mut().injected_keys);
        let any = !injected.is_empty() || !keys.is_empty();
        for step in injected {
            match step {
                crate::backend_impl::InjectedPointer::Down(ev) => self.pointer_down(ev),
                crate::backend_impl::InjectedPointer::Move(ev) => self.pointer_move(ev),
                crate::backend_impl::InjectedPointer::Up(ev) => self.pointer_up(ev),
            }
        }
        if !keys.is_empty() {
            for key in keys {
                self.key(&key);
            }
            // The Robot's chord is over: no modifier is still held, as a
            // shell reports once a real one is let go.
            self.modifiers_changed(render_api::KeyModifiers::default());
        }
        any
    }

    pub fn tick(&mut self) -> bool {
        let _selection = self.selection_report();
        let _t = crate::phase_timer::PhaseTimer::start("host_tick");
        // Sample the clock once per tick so every animation reads
        // the same "now." Shells don't thread an `Instant` across
        // the API boundary — clock choice is local to the render
        // backend (here, `crate::time::Instant` on the
        // framework's installed source, so wasm32 doesn't panic on
        // `std::time::Instant::now()`).
        let now = Instant::now();
        self.pump_injected_input();
        let any_anim = self.backend.borrow_mut().animator.tick(now);
        // Settle finished `image()` fetches (worker → UI thread hop; the
        // worker's redraw request is what got us here).
        let any_image = self.backend.borrow_mut().pump_image_loads();
        let any_presence = crate::backend_impl::tick_presence_tweens(&self.backend, now);
        let any_momentum = self.tick_momentum(now);
        // Advance navigator push/pop slides. Returns true while a
        // transition is still in flight; on completion of a Pop
        // it also fires `release_screen` + `drop_subtree` for the
        // popping subtree (deferred from the dispatcher so the
        // outgoing screen stayed mounted during the slide).
        let any_nav = crate::backend_impl::tick_nav_transitions(&self.backend, now);
        // Drawer slide-in / slide-out — runs ~250ms, drives a
        // redraw cycle while in flight so the renderer's
        // `sample_drawer_progress` can step the position.
        let any_drawer = crate::backend_impl::drawer_anim_alive(&self.backend);
        // Device-chrome clock — re-shape on minute boundaries
        // so the status bar's "H:MM" stays accurate. The
        // current-minute lookup is O(1); cheap enough to do
        // every tick. No `any_*` signal here because the
        // refresh itself produces the redraw via the standard
        // request path — the tick loop only needs to keep
        // running for in-flight animations, and we don't want
        // the clock alone holding the loop open.
        if self.chrome_clock_minute.get() != current_clock_minute() {
            self.refresh_clock_glyph();
        }
        // Keyboard avoiders: pick up any mounted or moved while the
        // keyboard is up, then step the lift slides.
        let any_avoider = self.move_keyboard_avoiders(None, now) | self.tick_keyboard_lifts(now);
        // A focused input that went `disabled` since the last frame
        // loses focus now — before the keyboard anim is sampled, so the
        // slide-out it starts is counted as alive below.
        self.drop_inert_focus();
        // Focus moved outside a press (a field's handle, the Robot):
        // reconcile the keyboard for it as a press would have.
        if self.focused_input_layout() != self.synced_focus {
            self.edit_menu = None;
            self.sync_keyboard();
        }
        // Tick the keyboard slide. Once duration elapses, drop
        // the anim so we stop firing redraws.
        let mut kb_alive = false;
        if let Some(a) = self.keyboard_anim {
            if now.saturating_duration_since(a.started) >= a.duration {
                self.keyboard_anim = None;
            } else {
                kb_alive = true;
            }
        }
        // Press-flash decay: a tapped key holds its highlight
        // for KEY_PRESS_FLASH_MS and is then cleared so a fresh
        // redraw repaints without the highlight.
        let mut press_alive = false;
        if let Some(started) = self.keyboard_pressed_at.get() {
            if now.saturating_duration_since(started).as_millis()
                >= crate::node::KEY_PRESS_FLASH_MS as u128
            {
                self.keyboard_pressed_label.set(None);
                self.keyboard_pressed_at.set(None);
            } else {
                press_alive = true;
            }
        }
        // The caret and spinners change with the clock alone. They book
        // the one frame they next need rather than keep every display
        // refresh drawing: a blinking caret changes twice a second, a
        // spinner steps at `ACTIVITY_INDICATOR_FRAME_MS`.
        // Keyframe loops book theirs the same way, at the step each needs
        // to look smooth; only a fast one keeps every refresh drawing.
        // A finger held long enough on text selects a word.
        if self.touch_hold.as_ref().is_some_and(|h| now.saturating_duration_since(h.at) >= crate::touch_select::LONG_PRESS) {
            if let Some(hold) = self.touch_hold.take() {
                self.fire_long_press(hold);
            }
        }
        let hold_due = self.touch_hold.as_ref().map(|h| h.at + crate::touch_select::LONG_PRESS);
        let caret_due = self.focused_input().is_some().then(|| crate::renderer::next_caret_flip(now));
        let spinner_due = (self.backend.borrow().active_spinner_count > 0).then(|| {
            now + Duration::from_millis(crate::node::ACTIVITY_INDICATOR_FRAME_MS as u64)
        });
        let keyframes = {
            let mut b = self.backend.borrow_mut();
            if b.keyframes.is_empty() {
                crate::keyframes::KeyframeTick::default()
            } else {
                b.keyframes.tick(now)
            }
        };
        self.book_frame(now, caret_due.into_iter().chain(spinner_due).chain(keyframes.next).chain(hold_due).min());
        if keyframes.changed && keyframes.next.is_none() && !keyframes.every_frame {
            // A finished loop's last value, with no booked frame to show it.
            crate::scheduler::request_redraw();
        }
        any_anim
            || keyframes.every_frame
            || any_image
            || any_presence
            || any_momentum
            || kb_alive
            || press_alive
            || any_nav
            || any_drawer
            || any_avoider
    }

    /// Keep one redraw booked for `at` (or none). A booking still pending
    /// at or before `at` stands: its frame books the next.
    fn book_frame(&mut self, now: Instant, at: Option<Instant>) {
        let Some(at) = at else {
            self.frame_wake = None;
            return;
        };
        if let Some((booked, _)) = &self.frame_wake {
            if *booked > now && *booked <= at {
                return;
            }
        }
        let ms = at.saturating_duration_since(now).as_micros().div_ceil(1000);
        let task = runtime_shared::scheduling::after_ms(ms.min(i32::MAX as u128) as i32, crate::scheduler::request_redraw);
        self.frame_wake = Some((at, task));
    }

    /// When the next time-driven frame is booked for, if one is.
    pub fn booked_frame(&self) -> Option<Instant> {
        self.frame_wake.as_ref().map(|(at, _)| *at)
    }

    /// Re-shape the status-bar clock glyph against the current
    /// minute. Called from `tick` when the wall clock rolls over.
    /// Also pings the redraw scheduler so the on-screen value
    /// catches up on the next frame.
    fn refresh_clock_glyph(&self) {
        let label = format_clock_label();
        let mut fs = self.font_system.borrow_mut();
        let mut glyphs = self.chrome_glyphs.borrow_mut();
        if let Some(buf) = glyphs.get_mut("clock") {
            use render_text::{Attrs, Family};
            buf.set_text(&mut fs, &label, &Attrs::new().family(Family::SansSerif));
        }
        self.chrome_clock_minute.set(current_clock_minute());
        crate::scheduler::request_redraw();
    }

    /// Flash the given keyboard key's chrome as "pressed" for
    /// the next [`crate::node::KEY_PRESS_FLASH_MS`] ms. Called
    /// from both the virtual-keyboard tap path and the physical
    /// key path (via [`label_for_key_event`]) so the visual
    /// feedback is consistent regardless of input source.
    pub(crate) fn flash_key_press(&self, label: &'static str) {
        self.keyboard_pressed_label.set(Some(label));
        self.keyboard_pressed_at.set(Some(Instant::now()));
        crate::scheduler::request_redraw();
    }

    /// Single tick of the active scroll motion. Handles both:
    /// - `Coast` — momentum-fling deceleration. Hard-clamps at
    ///   the bounds; on a boundary hit, zeros that axis's
    ///   velocity. If a clamp happened, fold a `SpringBack`
    ///   onto the very same scrollview's bound if rubber-band
    ///   overshoot is in play (typically none at coast — the
    ///   pan was the rubber-band path; coast hard-clamps).
    /// - `SpringBack` — exponential approach to the target
    ///   offset. Returns false when the gap drops below
    ///   `SCROLL_SPRINGBACK_EPSILON`.
    fn tick_momentum(&mut self, now: Instant) -> bool {
        let Some(mut m) = self.momentum.take() else {
            return false;
        };
        // Cap `dt` so a paused tab or long blocking call doesn't
        // teleport the offset across the entire content.
        let dt = now.duration_since(m.last_tick).as_secs_f32().min(0.1);
        m.last_tick = now;

        match &mut m.kind {
            ScrollMotionKind::Coast { velocity } => {
                let Some(before) = scroll_offset_of(&m.scrollview.borrow().kind) else {
                    return false;
                };
                self.apply_scroll(&m.scrollview, -velocity.0 * dt, -velocity.1 * dt, false);
                let Some(after) = scroll_offset_of(&m.scrollview.borrow().kind) else {
                    return false;
                };
                // Boundary hit → zero that axis. Without this
                // the coast keeps trying to push past a clamped
                // offset and only ends on the decay timer.
                if (after.0 - before.0).abs() < f32::EPSILON {
                    velocity.0 = 0.0;
                }
                if (after.1 - before.1).abs() < f32::EPSILON {
                    velocity.1 = 0.0;
                }
                let decay = (-SCROLL_MOMENTUM_DECAY_PER_SEC * dt).exp();
                velocity.0 *= decay;
                velocity.1 *= decay;
                let speed_sq = velocity.0 * velocity.0 + velocity.1 * velocity.1;
                let min_sq = SCROLL_MOMENTUM_MIN_VELOCITY * SCROLL_MOMENTUM_MIN_VELOCITY;
                if speed_sq < min_sq {
                    return false;
                }
            }
            ScrollMotionKind::SpringBack { target } => {
                // Exponential approach: position += (target -
                // position) * (1 - exp(-k*dt)). Framerate-stable
                // (same wall-clock rate at any tick frequency).
                let factor = 1.0 - (-SCROLL_SPRINGBACK_RATE_PER_SEC * dt).exp();
                let Some((cur_x, cur_y)) = scroll_offset_of(&m.scrollview.borrow().kind) else {
                    return false;
                };
                let dx = (target.0 - cur_x) * factor;
                let dy = (target.1 - cur_y) * factor;
                set_scroll_offset(&mut m.scrollview.borrow_mut().kind, (cur_x + dx, cur_y + dy));
                crate::node::fire_on_scroll(&m.scrollview);
                crate::scheduler::request_redraw();
                let gap =
                    ((target.0 - cur_x - dx).powi(2) + (target.1 - cur_y - dy).powi(2)).sqrt();
                if gap < SCROLL_SPRINGBACK_EPSILON {
                    // Snap to target so the final position is
                    // exactly the bound (no sub-pixel drift).
                    set_scroll_offset(&mut m.scrollview.borrow_mut().kind, *target);
                    crate::node::fire_on_scroll(&m.scrollview);
                    return false;
                }
            }
        }
        self.momentum = Some(m);
        true
    }

    // ---------------- Event entry points -------------------------

    /// Pointer moved. Drives:
    /// - Slider drag → value update.
    /// - Click press over a scroll view → if cumulative
    ///   drag exceeds [`PAN_THRESHOLD`], cancel the press (clear
    ///   PRESSED state) and convert to a `Pan`. Otherwise update
    ///   the `over` flag for visual press feedback.
    /// - Pan → translate the scrollview's content by the delta
    ///   from `last`.
    /// Raw-touch dispatch — `Began`. Walks the responder chain from
    /// the deepest hit upward, invoking handlers in order until one
    /// returns `consumed: true`. The consumer is recorded in
    /// `active_touches` so subsequent `Moved` / `Ended` events for
    /// the same [`TouchId`] route directly to it (no re-walk).
    ///
    /// Returns `true` if a handler consumed the event. Callers use
    /// this to short-circuit the widget-action / scroll-pan
    /// paths — touch-claimed interactions own the pointer until
    /// release.
    fn dispatch_touch_began(&mut self, ev: &PointerEvent) -> bool {
        self.dispatch_touch_began_within(ev, None)
    }

    /// [`Self::dispatch_touch_began`] with the responder chain cut to
    /// `scope`'s subtree (`scope` included) when `scope` is `Some`:
    /// handlers on its ancestors never see the `Began`. Used for a
    /// primary press on a control ([`Self::press_owner_at`]), which owns
    /// the press — handlers inside it still get first refusal (deepest
    /// responder wins, as on every backend), the ones above it don't.
    fn dispatch_touch_began_within(&mut self, ev: &PointerEvent, scope: Option<&WgpuNode>) -> bool {
        let touch_id = TouchId(ev.id.0);
        let mut path: Vec<TouchPathEntry> = Vec::new();
        {
            let backend = self.backend.borrow();
            let Some(root) = backend.root() else {
                return false;
            };
            touch_path_at(&backend, &root, ev.position, &mut path);
        }
        if let Some(scope) = scope {
            path.retain(|entry| subtree_contains(scope, &entry.node));
        }
        if path.is_empty() {
            return false;
        }
        let ts = monotonic_ns();
        // A new press of this id drops observers a lost release left behind.
        self.observed_touches.remove(&touch_id);
        let mut observers: Vec<ActiveTouch> = Vec::new();
        // Deepest-first bubble.
        for entry in path.into_iter().rev() {
            let local = (
                ev.position.0 - entry.origin.0,
                ev.position.1 - entry.origin.1,
            );
            let te = TouchEvent {
                id: touch_id,
                phase: TouchPhase::Began,
                position: TouchPoint::new(local.0, local.1),
                window_position: TouchPoint::new(ev.position.0, ev.position.1),
                timestamp_ns: ts,
                force: None,
            };
            let response = (entry.handler)(&te);
            if response.consumed {
                self.active_touches.insert(
                    touch_id,
                    ActiveTouch {
                        node: entry.node,
                        handler: entry.handler,
                        claimed: response.claim,
                    },
                );
                if !observers.is_empty() {
                    self.observed_touches.insert(touch_id, observers);
                }
                return true;
            }
            if response.observes() {
                observers.push(ActiveTouch { node: entry.node, handler: entry.handler, claimed: false });
            }
        }
        // Nobody owns the press: observers still hear it, alongside the
        // widget-action path that runs next.
        if !observers.is_empty() {
            self.observed_touches.insert(touch_id, observers);
        }
        false
    }

    /// Offer a post-`Began` event to its touch's observers, deepest first.
    /// The first that consumes takes the touch over: the owner (an
    /// `on_touch` handler, or the engine's own widget press) and the other
    /// observers are cancelled instead of hearing this event, and the taker
    /// owns every later one. Returns `true` when that happened, so the
    /// caller delivers the event nowhere else.
    fn route_to_observers(&mut self, ev: &PointerEvent, phase: TouchPhase) -> bool {
        let touch_id = TouchId(ev.id.0);
        let ends = matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled);
        let Some(mut observers) = self.observed_touches.remove(&touch_id) else {
            return false;
        };
        let ts = monotonic_ns();
        let mut taker = None;
        for (k, o) in observers.iter().enumerate() {
            let r = (o.handler)(&self.touch_event_for(&o.node, touch_id, phase, ev.position, ts));
            if r.consumed && phase != TouchPhase::Cancelled {
                taker = Some((k, r.claim));
                break;
            }
        }
        let Some((k, claim)) = taker else {
            if !ends {
                self.observed_touches.insert(touch_id, observers);
            }
            return false;
        };
        if let Some(owner) = self.active_touches.remove(&touch_id) {
            let te = self.touch_event_for(&owner.node, touch_id, TouchPhase::Cancelled, ev.position, ts);
            let _ = (owner.handler)(&te);
        }
        match self.active_press.take() {
            Some(ActivePress::Click { node, .. }) | Some(ActivePress::HeldDown { node }) => {
                set_state(&self.backend, &node, StateBits::PRESSED, false);
            }
            _ => {}
        }
        let mut taker = observers.remove(k);
        for o in &observers {
            let te = self.touch_event_for(&o.node, touch_id, TouchPhase::Cancelled, ev.position, ts);
            let _ = (o.handler)(&te);
        }
        if !ends {
            taker.claimed = claim;
            self.active_touches.insert(touch_id, taker);
        }
        true
    }

    /// `phase` at window `position`, in `node`'s coordinates (origin
    /// recomputed: layout can shift between events).
    fn touch_event_for(
        &self,
        node: &WgpuNode,
        id: TouchId,
        phase: TouchPhase,
        position: (f32, f32),
        timestamp_ns: u64,
    ) -> TouchEvent {
        let origin = absolute_origin(&self.backend.borrow(), node);
        TouchEvent {
            id,
            phase,
            position: TouchPoint::new(position.0 - origin.0, position.1 - origin.1),
            window_position: TouchPoint::new(position.0, position.1),
            timestamp_ns,
            force: None,
        }
    }

    /// The enabled control a primary press at `position` would act on,
    /// if any: a pressable (either activation), a button, a toggle or a
    /// link. It owns the press, so no `on_touch` handler above it may
    /// take it, as on web (`swallow_ancestor_touch` on each of these)
    /// and the native backends (the control is the touch's view). The
    /// same `hit_test_at` `pointer_down`'s widget-action step resolves,
    /// so the two always agree on the node.
    fn press_owner_at(&self, position: (f32, f32)) -> Option<WgpuNode> {
        let backend = self.backend.borrow();
        let root = backend.root()?;
        let (node, ..) = hit_test_at(&backend, &root, position)?;
        let owns = {
            let n = node.borrow();
            !n.disabled
                && matches!(
                    n.kind,
                    NodeKind::Pressable { .. } | NodeKind::Button { .. } | NodeKind::Toggle { .. } | NodeKind::Link { .. }
                )
        };
        owns.then_some(node)
    }

    /// A non-primary press (right / middle / extra button). Delivered to
    /// the raw-touch responder chain as a `Began` ONLY, with the button
    /// published through `runtime_shared::pointer_button` — the
    /// `PointerButton` contract web and AppKit implement. It never
    /// reaches the widget-action / scroll-pan paths (those are primary
    /// gestures) and never stays in `active_touches`, so no `Moved` /
    /// `Ended` is routed for it.
    ///
    /// Before this the engine dropped every non-primary press outright,
    /// so an `on_touch` handler could not see a right-click at all — a
    /// right-click on an overlay's Dismiss backdrop did nothing here
    /// while web dismissed (FRAMEWORK-NOTES #61).
    fn secondary_pointer_down(&mut self, ev: &PointerEvent) {
        let button = match ev.button {
            PointerButton::Primary => runtime_shared::PointerButton::Primary,
            PointerButton::Secondary => runtime_shared::PointerButton::Secondary,
            PointerButton::Middle => runtime_shared::PointerButton::Middle,
            PointerButton::Other(n) => runtime_shared::PointerButton::Other(n),
        };
        runtime_shared::set_pointer_button(button);
        // The mouse reports every button under one pointer id, so a
        // right-click during a left-drag shares the drag's key: park the
        // live gesture's entry across the dispatch (which would overwrite
        // it on consume) and put it back afterwards.
        let id = TouchId(ev.id.0);
        let live = self.active_touches.remove(&id);
        let watched = self.observed_touches.remove(&id);
        if self.dispatch_touch_began(ev) {
            self.active_touches.remove(&id);
        }
        self.observed_touches.remove(&id);
        if let Some(live) = live {
            self.active_touches.insert(id, live);
        }
        if let Some(watched) = watched {
            self.observed_touches.insert(id, watched);
        }
        // The primary path never writes the slot, so restore the
        // default rather than leave `Secondary` for the next press.
        runtime_shared::set_pointer_button(runtime_shared::PointerButton::Primary);
    }

    /// Raw-touch dispatch — `Moved`. Routes the event to the handler
    /// that consumed `Began` for this [`TouchId`], if any. Returns
    /// `true` when dispatched (caller skips the widget move path).
    fn dispatch_touch_moved(&mut self, ev: &PointerEvent) -> bool {
        if self.route_to_observers(ev, TouchPhase::Moved) {
            return true;
        }
        let touch_id = TouchId(ev.id.0);
        let Some(active) = self.active_touches.get(&touch_id) else {
            return false;
        };
        // Recompute origin every event — layout can shift between
        // events (animations, scroll, dynamic content) and stale
        // origins would give the handler wrong-coordinate moves.
        let origin = absolute_origin(&self.backend.borrow(), &active.node);
        let handler = active.handler.clone();
        let te = TouchEvent {
            id: touch_id,
            phase: TouchPhase::Moved,
            position: TouchPoint::new(ev.position.0 - origin.0, ev.position.1 - origin.1),
            window_position: TouchPoint::new(ev.position.0, ev.position.1),
            timestamp_ns: monotonic_ns(),
            force: None,
        };
        let response = handler(&te);
        if response.claim {
            if let Some(active) = self.active_touches.get_mut(&touch_id) {
                active.claimed = true;
            }
        }
        true
    }

    /// Raw-touch dispatch — `Ended` / `Cancelled`. Routes the
    /// terminal event and clears the [`TouchId`] from
    /// `active_touches`. `cancelled` distinguishes a system / claim
    /// interrupt from a clean user release; recognizers branch on
    /// this to suppress fire-on-release semantics for cancelled
    /// gestures (a Cancelled tap is not a click). Returns `true`
    /// when dispatched.
    fn dispatch_touch_ended(&mut self, ev: &PointerEvent, cancelled: bool) -> bool {
        let phase = if cancelled { TouchPhase::Cancelled } else { TouchPhase::Ended };
        if self.route_to_observers(ev, phase) {
            return true;
        }
        let touch_id = TouchId(ev.id.0);
        let Some(active) = self.active_touches.remove(&touch_id) else {
            return false;
        };
        let origin = absolute_origin(&self.backend.borrow(), &active.node);
        let te = TouchEvent {
            id: touch_id,
            phase: if cancelled {
                TouchPhase::Cancelled
            } else {
                TouchPhase::Ended
            },
            position: TouchPoint::new(ev.position.0 - origin.0, ev.position.1 - origin.1),
            window_position: TouchPoint::new(ev.position.0, ev.position.1),
            timestamp_ns: monotonic_ns(),
            force: None,
        };
        let _ = (active.handler)(&te);
        true
    }

    pub fn pointer_move(&mut self, ev: PointerEvent) {
        let _selection = self.selection_report();
        if ev.id == PointerId::MOUSE {
            self.mouse.set(Some(ev.position));
            self.refresh_hover();
        }
        self.pointer_move_inner(ev);
        // A press that became a scroll is no longer `:active`.
        if !self.press_chain.is_empty() && matches!(self.active_press, Some(ActivePress::Pan(_))) {
            let (dx, dy) = (ev.position.0 - self.press_start.0, ev.position.1 - self.press_start.1);
            if (dx * dx + dy * dy).sqrt() > PAN_THRESHOLD {
                self.clear_press_chain();
            }
        }
    }

    fn pointer_move_inner(&mut self, ev: PointerEvent) {
        if ev.id == PointerId::MOUSE {
            // App-level `Move`. While locked the position is pinned and
            // motion arrives through `mouse_motion` instead (shells stop
            // forwarding cursor moves then; a stray one is ignored).
            // A move has no default to prevent, so the engine's own
            // handling below always runs.
            if !self.backend.borrow().pointer_locked {
                let ev_app =
                    app_pointer::move_event(ev.position, self.app_pointer_last, self.modifiers);
                self.app_pointer_last = Some(ev.position);
                self.deliver_app_pointer(&ev_app);
            }
        }
        self.pointer = ev.position;
        // A finger that drifts is scrolling or dragging, not holding.
        if self.touch_hold.as_ref().is_some_and(|h| {
            h.id == ev.id && distance(h.start, ev.position) > crate::touch_select::LONG_PRESS_SLOP
        }) {
            self.touch_hold = None;
        }
        if self.dispatch_touch_moved(&ev) {
            return;
        }
        let Some(press) = self.active_press.take() else {
            return;
        };
        match press {
            ActivePress::Handle { drag, grab } => {
                self.drag_selection_handle(&drag, grab, ev.position);
                self.active_press = Some(ActivePress::Handle { drag, grab });
            }
            ActivePress::HeldDown { node } => {
                // The press already fired; a move changes nothing.
                self.active_press = Some(ActivePress::HeldDown { node });
            }
            ActivePress::TextSelect { node, clicks, origin } => {
                self.drag_text_selection(&node, clicks, &origin, ev.position);
                self.active_press = Some(ActivePress::TextSelect { node, clicks, origin });
            }
            ActivePress::SliderDrag { node } => {
                // A slider that went `disabled` mid-drag ends the drag
                // instead of tracking on — what a native slider does when
                // it is disabled under the finger (`UISlider` /
                // `NSSlider` cancel tracking, `<input type=range
                // disabled>` stops taking input). `pick_action` already
                // refuses a disabled slider at press time.
                if node.borrow().disabled {
                    return;
                }
                self.update_slider_drag(&node);
                self.active_press = Some(ActivePress::SliderDrag { node });
            }
            ActivePress::Pan(pan) => self.drive_pan(pan, ev.position),
            ActivePress::Click {
                node,
                action,
                over,
                scroll_chain,
                start,
            } => {
                // If the press is over a scrollview and the
                // drag has gone past the slop, upgrade to a pan
                // and cancel the click. The pan starts from the
                // original press position, so the total-motion
                // check at `pointer_up` reflects the whole gesture
                // and the content catches up with the pointer.
                if !scroll_chain.is_empty() {
                    let dx = ev.position.0 - start.0;
                    let dy = ev.position.1 - start.1;
                    if (dx * dx + dy * dy).sqrt() > PAN_THRESHOLD {
                        set_state(&self.backend, &node, StateBits::PRESSED, false);
                        self.drive_pan(PanGesture::new(scroll_chain, start), ev.position);
                        return;
                    }
                }
                // Within slop: keep tracking the press, just
                // update the over-flag for visual feedback.
                let new_over = self.pointer_over_node(&node, ev.position);
                if new_over != over {
                    set_state(&self.backend, &node, StateBits::PRESSED, new_over);
                }
                self.active_press = Some(ActivePress::Click {
                    node,
                    action,
                    over: new_over,
                    scroll_chain,
                    start,
                });
            }
        }
    }

    /// Pointer pressed. Picks an interaction based on what's
    /// under the pointer:
    /// - Pressable / Button → capture; fire on release-inside
    ///   (drag past `PAN_THRESHOLD` upgrades to scroll-pan if a
    ///   scrollview is under the press).
    /// - Down-mode Pressable → fire now; hold the press so the
    ///   move / release fire nothing, and keep `on_touch` handlers
    ///   above it from seeing the press.
    /// - Toggle           → capture; flip on release-inside.
    /// - Slider           → capture; emit initial value, start drag.
    /// - TextInput        → focus immediately (iOS keyboard model).
    /// - Empty inside SV  → start pan immediately.
    /// - nothing          → drop any active TextInput focus.
    pub fn pointer_down(&mut self, ev: PointerEvent) {
        let _selection = self.selection_report();
        report_user_activity();
        // A press ends any wheel gesture.
        self.wheel_latch = None;
        // App-level `Down` first: `PreventDefault` claims the press, so
        // the engine's own handling (focus change, press / pan / slider
        // capture, a secondary press's `on_touch` delivery — this
        // engine's context-menu path) is skipped.
        if self.app_pointer_button(&ev, PointerPhase::Down) == PointerOutcome::PreventDefault {
            return;
        }
        if !matches!(ev.button, PointerButton::Primary) {
            self.secondary_pointer_down(&ev);
            return;
        }
        self.pointer = ev.position;
        if ev.id == PointerId::MOUSE {
            self.mouse.set(Some(ev.position));
            self.refresh_hover();
        }
        self.drop_inert_focus();
        // Tap-to-catch: a press anywhere stops any in-flight
        // momentum scroll, matching `UIScrollView`'s behavior of
        // halting deceleration on touch-down.
        self.momentum = None;
        // A press closes the edit menu (a second tap on a field's caret
        // reopens it at the release) and ends any long press in waiting.
        let menu_was_open = self.edit_menu.take().is_some();
        self.menu_on_release = false;
        self.touch_hold = None;
        let touch = ev.id != PointerId::MOUSE;
        if touch {
            // A finger on a selection handle drags that end; the handles
            // draw over the text, so they come before anything under it.
            if self.take_selection_handle(ev.position) {
                return;
            }
        } else {
            // Handles are for a selection made by touch.
            self.backend.borrow().touch_handles.set(false);
        }
        self.set_press_chain(ev.position);
        self.press_keeps_focus = self.keeps_focus_at(ev.position);
        self.plain_press = false;

        // Raw-touch responder chain runs first. A consumed `Began`
        // captures the interaction; the widget-action and
        // scroll-pan paths below are skipped for the duration of
        // this pointer's lifecycle. Once the future Rust tap /
        // long-press recognizers replace Pressable's native path,
        // this short-circuit becomes the only branch.
        // A primary press whose interactive hit is a control (a
        // pressable of either activation, a button, a toggle, a link)
        // belongs to that control: it acts below, at the widget-action
        // step, and no `on_touch` handler above it may take the press.
        // Without the scope an ancestor's consuming `Began` would run
        // first and the control would never act.
        let owner = self.press_owner_at(ev.position);
        if self.dispatch_touch_began_within(&ev, owner.as_ref()) {
            return;
        }

        // On-screen keyboard intercept. While an input is
        // focused, the keyboard overlay is painted at the bottom
        // of the viewport; presses inside it never reach the app
        // tree. A tap on a key synthesizes a `KeyEvent` and
        // forwards it through the same handler that processes
        // physical keys — same code path, same behavior. Presses
        // in the keyboard gutter (gaps between keys) are
        // swallowed so the app underneath doesn't twitch.
        if self.keyboard_visible() {
            let slide = self.sample_keyboard(Instant::now());
            let (kb_rect, hit) = keyboard::hit_test_for(
                self.skin.as_ref(),
                self.drawn_keyboard(),
                self.viewport,
                slide,
                ev.position,
            );
            if let Some((label, action)) = hit {
                // Flash the on-screen key chrome so the user
                // sees their tap register: the label of the key
                // the hit-test found, from the same layout the
                // paint pass draws.
                self.flash_key_press(label);
                // A tap is a press immediately followed by a release:
                // the app-level keyboard sink sees both, so an on-screen
                // key never stays "held" in the key dispatcher.
                let ke = keyboard::action_to_key_event(action);
                self.dispatch_key(&ke, KeySource::SoftKeyboard);
                self.dispatch_key(&KeyEvent { pressed: false, ..ke }, KeySource::SoftKeyboard);
                return;
            }
            // Inside keyboard frame but no key → swallow.
            if let Some(rect) = kb_rect {
                let inside = ev.position.0 >= rect.0
                    && ev.position.0 <= rect.0 + rect.2
                    && ev.position.1 >= rect.1
                    && ev.position.1 <= rect.1 + rect.3;
                if inside {
                    return;
                }
            }
        }

        // Device-chrome intercept. Taps inside the status bar
        // or the home-indicator / gesture-nav strip should not
        // reach the app — those zones are platform UI on a real
        // device. We just swallow the press.
        {
            let insets = self.skin.safe_area_insets();
            let (vw, vh) = self.viewport;
            let in_status_bar = ev.position.1 < insets.top;
            let in_home_strip = ev.position.1 > vh - insets.bottom;
            if (insets.top > 0.0 && in_status_bar) || (insets.bottom > 0.0 && in_home_strip) {
                let _ = vw;
                return;
            }
        }

        // Navigator-header intercept. A tap on the back chevron
        // or a `header_left` / `header_right` icon fires its
        // action directly and short-circuits — those slots sit
        // visually on top of the screen content and shouldn't
        // fall through to the screen's hit-test even if the
        // chrome happens to overlap. Iterated in reverse so a
        // header from a sliding top-screen (added later in the
        // render walk) wins over one from the under-screen
        // beneath it.
        let header_action = {
            let hits = self.header_hits.borrow();
            hits.iter().rev().find_map(|h| {
                let (rx, ry, rw, rh) = h.rect;
                let inside = ev.position.0 >= rx
                    && ev.position.0 <= rx + rw
                    && ev.position.1 >= ry
                    && ev.position.1 <= ry + rh;
                if inside {
                    // Upgrade the Weak — if the navigator was
                    // dropped between this frame's render and the
                    // tap, the hit is stale and we skip it. In
                    // practice this can only happen for a hit
                    // collected on a frame that overlapped with
                    // a teardown; the next render writes a fresh
                    // registry that won't include it.
                    h.navigator.upgrade().map(|nav| (h.action.clone(), nav))
                } else {
                    None
                }
            })
        };
        if let Some((action, _navigator)) = header_action {
            match action {
                // Stack-Back and Drawer-Close have no dispatch on this
                // backend: no navigator handler mounts native header /
                // drawer chrome (see `HeaderHitAction`).
                HeaderHitAction::Back | HeaderHitAction::CloseDrawer => {}
                HeaderHitAction::HeaderLeft(cb) | HeaderHitAction::HeaderRight(cb) => {
                    cb();
                }
            }
            crate::scheduler::request_redraw();
            return;
        }

        // Hit-test for both an interactive leaf and the scroll views
        // at this point (innermost first).
        let (hit, scroll_chain) = {
            let backend = self.backend.borrow();
            let Some(root) = backend.root() else { return };
            let h = hit_test_at(&backend, &root, ev.position);
            let chain = scroll_chain_at(&backend, &root, ev.position);
            (h, chain)
        };

        // A mouse press on text the reader may select, with nothing
        // interactive under it, starts a selection there; any other press
        // clears the one there was, as a click elsewhere on a page does.
        // A finger held on it instead selects a word once the hold
        // becomes a long press; until then the press goes on as usual
        // (a scroll, a tap).
        // A press on a focusable view (or on anything inside it that is not
        // a text field) focuses the view, as a press on a field focuses the
        // field.
        let hits_field = hit
            .as_ref()
            .is_some_and(|h| matches!(h.0.borrow().kind, NodeKind::TextInput { .. } | NodeKind::TextArea { .. }));
        if !hits_field {
            if let Some(view) = self.focusable_view_at(ev.position) {
                if !self.focused_input().is_some_and(|f| Rc::ptr_eq(&f, &view)) {
                    self.set_focused_input(Some(view));
                    self.sync_keyboard();
                }
            }
        }
        self.press_in_focused_view = self.focused_view().is_some_and(|v| self.point_in(&v, ev.position));
        let selectable = if hit.is_none() { self.selectable_text_at(ev.position) } else { None };
        match selectable {
            Some((text, how)) if !touch => {
                self.press_read_only_text(&text, how, &ev);
                return;
            }
            Some((text, how)) => self.hold(&ev, HoldTarget::Text(text, how)),
            None => {}
        }
        if self.backend.borrow().text_selection.is_some() {
            self.backend.borrow().touch_handles.set(false);
        }
        self.backend.borrow_mut().set_text_selection(None);

        // Note: we don't eagerly clear `focused_input` on
        // press-down. The keyboard should stay up while the
        // user is panning or pressing buttons; only a
        // *confirmed tap* outside the keyboard's bounds should
        // dismiss it. That decision happens at `pointer_up`,
        // when we know whether the press resolved as a tap or
        // a drag.
        let Some((node, frame_x, frame_y, frame_w, _frame_h)) = hit else {
            // No interactive hit. If there's a scrollview under
            // the pointer, drag-to-scroll starts immediately —
            // the empty-area-grabs-the-scroll iOS behavior.
            if !scroll_chain.is_empty() {
                self.active_press = Some(ActivePress::Pan(PanGesture::new(scroll_chain, ev.position)));
            } else {
                self.plain_press = true;
            }
            return;
        };

        // A link run of a styled text activates like a release-mode
        // pressable, with the target under the press.
        let link_click = link_target_at(&self.backend.borrow(), &node, (frame_x, frame_y), ev.position)
            .zip(node.borrow().link_handler.clone())
            .map(|(target, handler)| -> Rc<dyn Fn()> { Rc::new(move || handler(&target)) });
        let action = match link_click {
            Some(cb) => HitAction::Click(cb),
            None => pick_action(&node),
        };
        match action {
            HitAction::FireOnDown(cb) => {
                // Fire at the down, then hold the press so the move /
                // release path fires nothing more. PRESSED stays on
                // while held, for the same visual feedback as a
                // release-mode press.
                set_state(&self.backend, &node, StateBits::PRESSED, true);
                self.active_press = Some(ActivePress::HeldDown { node: node.clone() });
                cb();
            }
            HitAction::Click(cb) => {
                set_state(&self.backend, &node, StateBits::PRESSED, true);
                self.active_press = Some(ActivePress::Click {
                    node: node.clone(),
                    action: ReleaseAction::Fire(cb),
                    over: true,
                    scroll_chain: scroll_chain.clone(),
                    start: ev.position,
                });
            }
            HitAction::ToggleFlip { on_change, .. } => {
                set_state(&self.backend, &node, StateBits::PRESSED, true);
                self.active_press = Some(ActivePress::Click {
                    node: node.clone(),
                    action: ReleaseAction::FlipToggle(on_change),
                    over: true,
                    scroll_chain: scroll_chain.clone(),
                    start: ev.position,
                });
            }
            HitAction::SliderJump {
                min,
                max,
                step,
                on_change,
            } => {
                let v = slider_value_from_pointer(ev.position.0, frame_x, frame_w, min, max, step);
                on_change(v);
                self.active_press = Some(ActivePress::SliderDrag { node: node.clone() });
            }
            HitAction::FocusInput => {
                let was_focused = self.focused_input().is_some_and(|f| Rc::ptr_eq(&f, &node));
                self.set_focused_input(Some(node.clone()));
                self.input_presses += 1;
                self.press_text_field(&node, &ev, was_focused, menu_was_open);
                if touch {
                    self.hold(&ev, HoldTarget::Field(node.clone()));
                    // A finger that drags instead scrolls: a text area's
                    // overflowing lines (it heads the chain then), else
                    // the scroller around the field, as a drag on a
                    // `UITextView` or an `EditText` does.
                    if !scroll_chain.is_empty() {
                        let mut pan = PanGesture::new(scroll_chain, ev.position);
                        pan.on_field = true;
                        self.active_press = Some(ActivePress::Pan(pan));
                    }
                }
            }
            HitAction::Nothing => {
                // No actionable widget, but if there's a scrollview
                // here, allow pan from this position.
                if !scroll_chain.is_empty() {
                    self.active_press = Some(ActivePress::Pan(PanGesture::new(scroll_chain, ev.position)));
                } else {
                    self.plain_press = true;
                }
            }
        }

        // FocusInput may have set / replaced `focused_input`.
        // Reconcile the keyboard slide.
        self.sync_keyboard();
    }

    /// A primary press on a text field: place the caret under it, or
    /// select the word (double-click) or line (triple-click) there, or
    /// with Shift held on the focused field extend the selection to it.
    /// A mouse press then selects as it drags; a finger only places the
    /// caret, or with a double-tap selects the word, with handles and the
    /// edit menu at the release. A finger's second tap on the focused
    /// field's caret opens the menu there (closes it, if this press closed
    /// it: `menu_was_open`).
    fn press_text_field(&mut self, node: &WgpuNode, ev: &PointerEvent, was_focused: bool, menu_was_open: bool) {
        let clicks = self.count_click(node, ev.position);
        let extend = clicks == 1 && was_focused && self.modifiers.shift;
        let mut origin = 0..0;
        let mut on_caret = false;
        {
            let backend = self.backend.borrow();
            let secure = backend.edit_field_of(node).is_some_and(|f| f.secure);
            let index = backend.field_index_at(node, ev.position);
            backend.update_selection(node, |value, edit| {
                origin = click_range(value, index, clicks, secure);
                on_caret = !edit.has_selection() && edit.caret == index;
                if clicks == 1 {
                    edit.place(index, extend);
                } else {
                    edit.select(origin.clone());
                }
            });
        }
        if ev.id == PointerId::MOUSE {
            self.active_press = Some(ActivePress::TextSelect { node: node.clone(), clicks, origin });
            return;
        }
        let selected = clicks > 1;
        self.backend.borrow().touch_handles.set(selected);
        self.menu_on_release = selected || (clicks == 1 && was_focused && on_caret && !menu_was_open);
    }

    /// The read-only text the reader may select under `at`, with nothing
    /// in front of it taking the pointer.
    fn selectable_text_at(&self, at: (f32, f32)) -> Option<(WgpuNode, crate::text_select::Selectable)> {
        let backend = self.backend.borrow();
        let root = backend.root()?;
        let path: Vec<WgpuNode> = pointer_path_at(&backend, &root, at)
            .into_iter()
            .filter(|e| e.pointer_events != PointerEvents::None)
            .map(|e| e.node)
            .collect();
        crate::text_select::selectable_text(&path)
    }

    /// Start waiting for the finger of `ev` to become a long press on
    /// `target`; [`Self::tick`] books the frame it fires at.
    fn hold(&mut self, ev: &PointerEvent, target: HoldTarget) {
        self.touch_hold = Some(TouchHold { id: ev.id, start: ev.position, at: Instant::now(), target });
        crate::scheduler::request_redraw();
    }

    /// A long press: select the word under the held finger, in the field
    /// or read-only text it went down on, and drag on from there by words
    /// (as a double-click's drag does). The selection draws its handles,
    /// and the edit menu opens when the finger lifts.
    fn fire_long_press(&mut self, hold: TouchHold) {
        let (node, origin) = match hold.target {
            HoldTarget::Field(node) => {
                // A field that lost focus meanwhile (its own handler moved
                // it) is not selected into.
                if !self.focused_input().is_some_and(|f| Rc::ptr_eq(&f, &node)) {
                    return;
                }
                let mut origin = 0..0;
                {
                    let backend = self.backend.borrow();
                    let secure = backend.edit_field_of(&node).is_some_and(|f| f.secure);
                    let index = backend.field_index_at(&node, hold.start);
                    backend.update_selection(&node, |value, edit| {
                        origin = click_range(value, index, 2, secure);
                        edit.select(origin.clone());
                    });
                }
                (node, origin)
            }
            HoldTarget::Text(node, how) => {
                // A selectable `UITextView` / `TextView` takes focus at
                // the long press, and the on-screen keyboard goes.
                self.blur_on_tap_outside();
                let (index, text) = {
                    let backend = self.backend.borrow();
                    (backend.text_index_at(&node, hold.start), backend.drawn_text(&node))
                };
                let origin = match how {
                    crate::text_select::Selectable::All => 0..text.len(),
                    crate::text_select::Selectable::Text => click_range(&text, index, 2, false),
                };
                self.backend.borrow_mut().set_text_selection(Some(crate::text_select::TextSelection::within(
                    &node,
                    origin.start,
                    origin.end,
                )));
                (node, origin)
            }
        };
        // The press is now a selection: whatever it was becoming (a
        // scroll, a tap on the page) is dropped.
        self.clear_press_chain();
        self.plain_press = false;
        let clicks = if origin.is_empty() { 1 } else { 2 };
        self.active_press = Some(ActivePress::TextSelect { node, clicks, origin });
        self.backend.borrow().touch_handles.set(true);
        self.menu_on_release = true;
        crate::scheduler::request_redraw();
    }

    /// A finger at `at` on one of the drawn selection's handles takes it:
    /// the other end stays put while this one follows the finger.
    /// Whether it took one.
    fn take_selection_handle(&mut self, at: (f32, f32)) -> bool {
        use crate::touch_select::SelectionEnd;
        let drawn = {
            let backend = self.backend.borrow();
            if !backend.touch_handles.get() {
                return false;
            }
            backend.drawn_selection.get()
        };
        let Some(end) = drawn.handle_at(at) else { return false };
        let caret = match end {
            SelectionEnd::Start => drawn.start,
            SelectionEnd::End => drawn.end,
        };
        let Some(caret) = caret else { return false };
        let mid = crate::touch_select::caret_mid(caret);
        let grab = (mid.0 - at.0, mid.1 - at.1);
        let read_only = self.read_only_selected();
        let drag = if let Some(node) = self.focused_input().filter(|_| !read_only) {
            let range = match &node.borrow().kind {
                NodeKind::TextInput { edit, .. } | NodeKind::TextArea { edit, .. } => edit.selection(),
                _ => return false,
            };
            if range.is_empty() {
                return false;
            }
            let fixed = if end == SelectionEnd::Start { range.end } else { range.start };
            HandleDrag::Field { node, fixed }
        } else {
            let backend = self.backend.borrow();
            let Some(sel) = backend.text_selection.as_ref() else { return false };
            // The fixed end is the other one in reading order.
            let anchor_first = backend.text_point_before(&sel.anchor, &sel.caret);
            let fixed = match (end, anchor_first) {
                (SelectionEnd::Start, true) | (SelectionEnd::End, false) => sel.caret.clone(),
                _ => sel.anchor.clone(),
            };
            HandleDrag::Text { fixed }
        };
        self.active_press = Some(ActivePress::Handle { drag, grab });
        true
    }

    /// Move the dragged handle's end to where the finger at `at` points.
    /// The ends never meet: a move onto the fixed end is ignored.
    fn drag_selection_handle(&mut self, drag: &HandleDrag, grab: (f32, f32), at: (f32, f32)) {
        let to = (at.0 + grab.0, at.1 + grab.1);
        match drag {
            HandleDrag::Field { node, fixed } => {
                let backend = self.backend.borrow();
                let index = backend.field_index_at(node, to);
                if index != *fixed {
                    backend.update_selection(node, |_, edit| edit.select(*fixed..index));
                }
            }
            HandleDrag::Text { fixed } => {
                let mut backend = self.backend.borrow_mut();
                let Some(point) = backend.text_point_at(to) else { return };
                if Rc::ptr_eq(&point.node, &fixed.node) && point.index == fixed.index {
                    return;
                }
                backend.set_text_selection(Some(crate::text_select::TextSelection::new(fixed.clone(), point)));
            }
        }
        crate::scheduler::request_redraw();
    }

    /// Which click of a run this press on `node` is: 1, or 2 / 3 for a
    /// double- / triple-click close enough in time and place to the last
    /// press on the same text.
    fn count_click(&mut self, node: &WgpuNode, position: (f32, f32)) -> u8 {
        let now = Instant::now();
        let layout = node.borrow().layout;
        let clicks = match self.last_field_click {
            Some(c)
                if c.layout == layout
                    && now.saturating_duration_since(c.at) <= MULTI_CLICK_INTERVAL
                    && distance(c.position, position) <= MULTI_CLICK_SLOP =>
            {
                c.clicks % 3 + 1
            }
            _ => 1,
        };
        self.last_field_click = Some(FieldClick { at: now, position, layout, clicks });
        clicks
    }

    /// A mouse press on a read-only text the reader may select
    /// (`crate::text_select`): select from the character under it, or the
    /// word (double-click) or paragraph (triple-click) there, or the whole
    /// text for `user_select: All`. Dragging then extends it.
    fn press_read_only_text(&mut self, node: &WgpuNode, how: crate::text_select::Selectable, ev: &PointerEvent) {
        let clicks = self.count_click(node, ev.position);
        let (index, text) = {
            let backend = self.backend.borrow();
            (backend.text_index_at(node, ev.position), backend.drawn_text(node))
        };
        // `All` drags as a triple-click from the whole text, which keeps
        // the whole text selected.
        let (clicks, origin) = match how {
            crate::text_select::Selectable::All => (3, 0..text.len()),
            crate::text_select::Selectable::Text => (clicks, click_range(&text, index, clicks, false)),
        };
        let (anchor, caret) = if clicks == 1 { (index, index) } else { (origin.start, origin.end) };
        // As on web and AppKit, selecting text takes focus from a field
        // (unless the press keeps it, or lands in the focused view).
        self.blur_on_tap_outside();
        self.backend
            .borrow_mut()
            .set_text_selection(Some(crate::text_select::TextSelection::within(node, anchor, caret)));
        self.active_press = Some(ActivePress::TextSelect { node: node.clone(), clicks, origin });
    }

    /// [`Self::drag_text_selection`] from a press in the read-only text
    /// `node`: the moving end follows the pointer into any selectable text
    /// (`WgpuBackend::text_point_at`), by character, or by word or
    /// paragraph from `origin` after a double- or triple-click.
    fn drag_read_only_text(&mut self, node: &WgpuNode, clicks: u8, origin: &std::ops::Range<usize>, at: (f32, f32)) {
        use crate::text_select::{TextPoint, TextSelection};
        let mut backend = self.backend.borrow_mut();
        let point = backend
            .text_point_at(at)
            .unwrap_or_else(|| TextPoint { node: node.clone(), index: backend.text_index_at(node, at) });
        let next = if clicks == 1 {
            let anchor = backend
                .text_selection
                .as_ref()
                .map(|s| s.anchor.clone())
                .filter(|a| Rc::ptr_eq(&a.node, node))
                .unwrap_or_else(|| point.clone());
            TextSelection::new(anchor, point)
        } else {
            let text = backend.drawn_text(&point.node);
            let under = click_range(&text, point.index, clicks, false);
            let start = TextPoint { node: node.clone(), index: origin.start };
            let end = TextPoint { node: node.clone(), index: origin.end };
            if backend.text_point_before(&point, &start) {
                TextSelection::new(end, TextPoint { node: point.node.clone(), index: under.start })
            } else {
                let reach = if Rc::ptr_eq(&point.node, node) { under.end.max(origin.end) } else { under.end };
                TextSelection::new(start, TextPoint { node: point.node.clone(), index: reach })
            }
        };
        backend.set_text_selection(Some(next));
    }

    /// Tab / Shift+Tab: focus the next (`forward`) or previous Tab stop
    /// ([`tab_stops`]), wrapping past the ends; with no stop focused,
    /// forward starts at the first and backward at the last. A text input
    /// tabbed into has its whole value selected, as a browser and AppKit
    /// select a field reached by Tab, and the stop is scrolled into view.
    /// Whether a stop took focus: with none on screen the key goes unused.
    fn tab_focus(&mut self, forward: bool) -> bool {
        let stops = tab_stops(&self.backend.borrow());
        if stops.is_empty() {
            return false;
        }
        let at = self.focused_input().and_then(|f| stops.iter().position(|s| Rc::ptr_eq(s, &f)));
        let next = match (at, forward) {
            (None, true) => 0,
            (None, false) => stops.len() - 1,
            (Some(i), true) => (i + 1) % stops.len(),
            (Some(i), false) => (i + stops.len() - 1) % stops.len(),
        };
        let node = stops[next].clone();
        if at != Some(next) {
            self.set_focused_input(Some(node.clone()));
            self.sync_keyboard();
        }
        // A blur or focus handler may have moved focus elsewhere: that
        // move stands, and the field it left gets no selection.
        if !self.focused_input().is_some_and(|f| Rc::ptr_eq(&f, &node)) {
            return true;
        }
        let single_line = matches!(node.borrow().kind, NodeKind::TextInput { .. });
        if single_line {
            self.run_edit(&node, crate::text_edit::Command::SelectAll);
        }
        reveal_in_scroll_view(&self.backend, &node);
        crate::scheduler::request_redraw();
        true
    }

    /// Whether the focused field takes an input method: a field is focused,
    /// enabled, and not a password (an OS turns input methods off for
    /// secure entry). A window shell turns its platform's IME on and off
    /// by this (winit's `Window::set_ime_allowed`).
    pub fn ime_wanted(&self) -> bool {
        self.focused_input().is_some_and(|n| {
            let data = n.borrow();
            !data.disabled
                && (matches!(data.kind, NodeKind::TextInput { secure: false, .. } | NodeKind::TextArea { .. })
                    || (data.focusable && data.view_input.text.is_some()))
        })
    }

    /// The focused field's caret, as `(x, y, width, height)` in logical
    /// px, for the shell to place the input method's candidate window by
    /// (winit's `Window::set_ime_cursor_area`). `None` with no field
    /// focused, or before the field has drawn.
    pub fn ime_cursor_area(&self) -> Option<(f32, f32, f32, f32)> {
        let node = self.focused_input()?;
        // A focusable view has no caret of its own: the candidate window
        // opens at its top-left corner.
        if node.borrow().focusable {
            let backend = self.backend.borrow();
            let (x, y) = absolute_origin(&backend, &node);
            let frame = backend.layout.frame_of(node.borrow().layout);
            return Some((x, y, 1.0, frame.height.min(MAX_VIEW_IME_LINE)));
        }
        let r = self.backend.borrow().field_caret_rect(&node)?;
        Some((r.x, r.y, r.width, r.height))
    }

    /// An input method's marked text in the focused field is now `text`,
    /// with its own selection `cursor` (byte offsets into `text`; `None`
    /// puts the caret after it). It replaces the open composition, or the
    /// selection when none is open, and draws underlined; an empty `text`
    /// removes it. The value holds the composition and `on_change` hears
    /// each step, as a browser's `input` event does, and the field's
    /// `on_key_down` sees `composing` until it closes. The shell calls it
    /// for its platform's preedit (winit's `Ime::Preedit`). Whether a
    /// field took it.
    pub fn ime_preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) -> bool {
        let _selection = self.selection_report();
        // A focusable view takes commits only: its composition is not
        // drawn, and its result arrives through `ime_commit`.
        if self.focused_view().is_some_and(|v| v.borrow().view_input.text.is_some()) {
            return true;
        }
        let Some(node) = self.focused_input().filter(|n| !n.borrow().disabled) else {
            return false;
        };
        let text = self.ime_text(&node, text);
        let cursor = cursor.map(|(a, b)| a.min(text.len())..b.min(text.len()));
        self.run_composition(&node, |value, edit| edit.compose(value, &text, cursor))
    }

    /// The input method committed `text` into the focused field: it
    /// replaces the open composition (or the selection), the composition
    /// closes and the caret goes after it. The shell calls it for its
    /// platform's commit (winit's `Ime::Commit`). Whether a field took it.
    pub fn ime_commit(&mut self, text: &str) -> bool {
        let _selection = self.selection_report();
        report_user_activity();
        if let Some(view) = self.focused_view() {
            let handler = view.borrow().view_input.text.clone();
            return match handler {
                Some(h) if !text.is_empty() && !view.borrow().disabled => {
                    h(&runtime_shared::TextEvent::new(text, runtime_shared::TextEventSource::Ime));
                    true
                }
                _ => false,
            };
        }
        let Some(node) = self.focused_input().filter(|n| !n.borrow().disabled) else {
            return false;
        };
        let text = self.ime_text(&node, text);
        self.run_composition(&node, |value, edit| edit.commit(value, &text))
    }

    /// The shell's platform pasted `text` (a browser's `paste` event, which
    /// a page can't read ahead of time from a shortcut): into the focused
    /// field as an edit that fires `on_change`, or into a focused view's
    /// `on_text` as `Paste`. Whether anything took it.
    pub fn paste_text(&mut self, text: &str) -> bool {
        let _selection = self.selection_report();
        report_user_activity();
        if text.is_empty() {
            return false;
        }
        if let Some(view) = self.focused_view() {
            let handler = view.borrow().view_input.text.clone();
            return match handler {
                Some(h) if !view.borrow().disabled => {
                    h(&runtime_shared::TextEvent::new(text, runtime_shared::TextEventSource::Paste));
                    true
                }
                _ => false,
            };
        }
        let Some(node) = self.focused_input().filter(|n| !n.borrow().disabled) else {
            return false;
        };
        let text = self.ime_text(&node, text);
        self.run_edit(&node, crate::text_edit::Command::Insert(text))
    }

    /// `text` as `node` takes it: a single-line input drops line breaks.
    fn ime_text(&self, node: &WgpuNode, text: &str) -> String {
        match self.backend.borrow().edit_field_of(node) {
            Some(field) if !field.multiline => crate::text_edit::strip_line_breaks(text),
            _ => text.to_string(),
        }
    }

    fn run_composition(&mut self, node: &WgpuNode, f: impl FnOnce(&str, &mut crate::text_edit::EditState) -> Option<String>) -> bool {
        self.backend.borrow_mut().set_text_selection(None);
        let edit = self.backend.borrow_mut().apply_composition(node, f);
        if let Some((value, on_change)) = edit.changed {
            on_change(value);
        }
        edit.handled
    }

    /// The default of a key a focused view didn't prevent: a character
    /// becomes `on_text` (`Typed`), and the platform's paste shortcut reads
    /// the clipboard into it (`Paste`). A view without `on_text` takes no
    /// text. Escape doesn't blur a view (a terminal's programs use it).
    fn view_text_key(&mut self, view: &WgpuNode, event: &KeyEvent) -> bool {
        let Some(on_text) = view.borrow().view_input.text.clone() else {
            return false;
        };
        let m = event.modifiers;
        let mac = self.backend.borrow().platform_impl().is_apple();
        let shortcut = if mac { m.meta && !m.ctrl } else { m.ctrl && !m.meta };
        if shortcut && !m.alt && !m.shift && web_key_name(event).eq_ignore_ascii_case("v") {
            let pasted = self.backend.borrow().clipboard.read_text().filter(|t| !t.is_empty());
            if let Some(text) = pasted {
                on_text(&runtime_shared::TextEvent::new(text, runtime_shared::TextEventSource::Paste));
            }
            return true;
        }
        if m.ctrl || m.meta {
            return false;
        }
        match event.text.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) {
            Some(text) => {
                on_text(&runtime_shared::TextEvent::new(text, runtime_shared::TextEventSource::Typed));
                true
            }
            None => false,
        }
    }

    /// Whether read-only text is selected. While it is, it is the current
    /// selection: it takes focus from a field as it is made
    /// ([`Self::blur_on_tap_outside`]), and focus or an edit reaching a
    /// field afterwards clears it. So a field that still has focus here
    /// (its `on_blur` kept it, or the press was in a `preserves_focus`
    /// region) holds the older selection.
    fn read_only_selected(&self) -> bool {
        self.backend.borrow().selected_text().is_some()
    }

    fn is_copy_shortcut(&self, event: &KeyEvent) -> bool {
        let m = event.modifiers;
        let mac = self.backend.borrow().platform_impl().is_apple();
        let shortcut = if mac { m.meta } else { m.ctrl };
        shortcut && !m.alt && !m.shift && web_key_name(event).eq_ignore_ascii_case("c")
    }

    /// The copy and select-all shortcuts for the read-only text selection,
    /// if there is one. Whether the key was one of them and was used.
    fn read_only_text_key(&mut self, event: &KeyEvent) -> bool {
        let m = event.modifiers;
        let mac = self.backend.borrow().platform_impl().is_apple();
        let shortcut = if mac { m.meta } else { m.ctrl };
        if !shortcut || m.alt || m.shift {
            return false;
        }
        let mut backend = self.backend.borrow_mut();
        if backend.text_selection.is_none() {
            return false;
        }
        match web_key_name(event).to_ascii_lowercase().as_str() {
            "c" => {
                if let Some(text) = backend.selected_text() {
                    backend.clipboard.write_text(&text);
                }
                true
            }
            "a" => {
                backend.select_all_text();
                true
            }
            _ => false,
        }
    }

    /// A mouse drag in a text field: the selection's moving end follows
    /// the pointer, by character, or by word or line from `origin` after
    /// a double- or triple-click.
    fn drag_text_selection(&mut self, node: &WgpuNode, clicks: u8, origin: &std::ops::Range<usize>, at: (f32, f32)) {
        if matches!(node.borrow().kind, NodeKind::Text { .. }) {
            self.drag_read_only_text(node, clicks, origin, at);
            return;
        }
        let backend = self.backend.borrow();
        let secure = backend.edit_field_of(node).is_some_and(|f| f.secure);
        let index = backend.field_index_at(node, at);
        backend.update_selection(node, |value, edit| {
            if clicks == 1 {
                edit.place(index, true);
                return;
            }
            let under = click_range(value, index, clicks, secure);
            if index < origin.start {
                edit.select(origin.end..under.start);
            } else {
                edit.select(origin.start..under.end.max(origin.end));
            }
        });
    }

    /// Pointer released. Ends the active interaction. For a click
    /// press, fires the release action only if the pointer is
    /// still over the captured node (the iOS "drag-off-to-cancel"
    /// model).
    pub fn pointer_up(&mut self, ev: PointerEvent) {
        let _selection = self.selection_report();
        // App-level `Up`. Its outcome is NOT honored: a release has no
        // platform default, and skipping it would strand an engine press
        // whose down was not claimed.
        let _ = self.app_pointer_button(&ev, PointerPhase::Up);
        if matches!(ev.button, PointerButton::Primary) {
            self.clear_press_chain();
            self.touch_hold = None;
            // A touch that selected, or tapped a field's caret, opens the
            // edit menu as it lifts.
            if std::mem::take(&mut self.menu_on_release) {
                self.open_edit_menu();
            }
        }
        if self.dispatch_touch_ended(&ev, false) {
            return;
        }
        let Some(press) = self.active_press.take() else {
            // A press on plain page, released where it went down: a tap
            // outside the focused field.
            let (dx, dy) = (ev.position.0 - self.press_start.0, ev.position.1 - self.press_start.1);
            if std::mem::take(&mut self.plain_press) && (dx * dx + dy * dy).sqrt() < PAN_THRESHOLD {
                self.blur_on_tap_outside();
            }
            return;
        };
        // Decide whether *this* release should dismiss the
        // on-screen keyboard. iOS rule (as restated by the user):
        // pans never dismiss; only confirmed taps outside the
        // keyboard's bounds dismiss. We compute `is_tap_outside`
        // for each release flavor and clear `focused_input` after
        // the press is finalized.
        let mut is_tap_outside = false;
        match press {
            ActivePress::HeldDown { node } => {
                // Fired at the down; the release only ends the press.
                // Still a confirmed tap on a non-input widget, so it
                // dismisses the keyboard like a release-mode click.
                set_state(&self.backend, &node, StateBits::PRESSED, false);
                is_tap_outside = true;
            }
            // A press in a text field leaves the selection it made and
            // keeps the field focused.
            ActivePress::TextSelect { .. } => {}
            // A handle let go: the menu opens over the new selection.
            ActivePress::Handle { .. } => self.open_edit_menu(),
            ActivePress::SliderDrag { .. } => {
                // Slider drag has no fire-on-release semantics; the
                // last `pointer_move` already pushed the final
                // value. Treat as not-a-dismiss — user was
                // interacting with a control.
            }
            ActivePress::Pan(PanGesture {
                scrollview,
                last_time,
                velocity,
                start,
                on_field,
                ..
            }) => {
                // Compute total motion since press-down. A short
                // motion means the user tapped (on empty area or
                // through a button-then-drag-cancel that never
                // moved past `PAN_THRESHOLD` — that path doesn't
                // upgrade to Pan, so we only see "real" pans here
                // and pans that started immediately on empty area
                // without any drag yet).
                let dx_total = ev.position.0 - start.0;
                let dy_total = ev.position.1 - start.1;
                let total_motion = (dx_total * dx_total + dy_total * dy_total).sqrt();
                let was_pan = total_motion >= PAN_THRESHOLD;

                if !was_pan {
                    // Tap on empty area inside the scrollview —
                    // treat as a dismiss gesture. A tap on a field
                    // focused it at the down.
                    is_tap_outside = !on_field;
                } else if let Some(scrollview) = scrollview {
                    // Real pan that moved a scroller: maybe hand off
                    // to momentum, don't dismiss the keyboard.
                    let now = Instant::now();
                    let stale =
                        now.duration_since(last_time).as_millis() > SCROLL_MOMENTUM_STALE_MS;
                    let speed_sq = velocity.0 * velocity.0 + velocity.1 * velocity.1;
                    let min_sq = SCROLL_MOMENTUM_MIN_VELOCITY * SCROLL_MOMENTUM_MIN_VELOCITY;
                    if !stale && speed_sq > min_sq {
                        self.momentum = Some(ScrollMotion {
                            scrollview: scrollview.clone(),
                            kind: ScrollMotionKind::Coast { velocity },
                            last_tick: now,
                        });
                        crate::scheduler::request_redraw();
                    }
                    // If the user let go past the rubber-band
                    // overshoot region, replace any coast we
                    // just set up with a spring-back so the
                    // scrollview snaps to its bound. The
                    // spring-back path wins over coast when both
                    // could apply — momentum past a wall would
                    // just buzz.
                    self.maybe_spring_back(&scrollview, now);
                }
            }
            ActivePress::Click {
                node, action, over, ..
            } => {
                set_state(&self.backend, &node, StateBits::PRESSED, false);
                if over {
                    fire_release(&node, action);
                    // Tapped a non-input widget (Click captures
                    // Pressable / Button / Toggle — not Slider,
                    // and TextInput follows the FocusInput path
                    // which never sets a Click press). Confirmed
                    // tap outside the keyboard → dismiss.
                    is_tap_outside = true;
                }
                // Release-outside the captured node (over=false)
                // is a cancelled tap. We don't fire and we don't
                // dismiss — the user dragged off the button,
                // they didn't commit.
            }
        }
        if is_tap_outside {
            self.blur_on_tap_outside();
        }
    }

    /// A confirmed tap outside the focused field blurs it (and the
    /// on-screen keyboard goes), unless the press went down in a
    /// focus-preserving subtree or the field's `on_blur` keeps it.
    fn blur_on_tap_outside(&mut self) {
        if self.press_keeps_focus || self.press_in_focused_view || self.focused_input().is_none() {
            return;
        }
        crate::backend_impl::dismiss_focus(&self.backend);
        self.sync_keyboard();
    }

    /// The innermost enabled focusable view under `point`.
    fn focusable_view_at(&self, point: (f32, f32)) -> Option<WgpuNode> {
        let backend = self.backend.borrow();
        let root = backend.root()?;
        pointer_path_at(&backend, &root, point)
            .into_iter()
            .rev()
            .find(|e| e.pointer_events != PointerEvents::None && e.node.borrow().focusable && !e.node.borrow().disabled)
            .map(|e| e.node)
    }

    /// Whether `node` is on the pointer path at `point`.
    fn point_in(&self, node: &WgpuNode, point: (f32, f32)) -> bool {
        let backend = self.backend.borrow();
        let Some(root) = backend.root() else { return false };
        pointer_path_at(&backend, &root, point).iter().any(|e| Rc::ptr_eq(&e.node, node))
    }

    /// Whether a press at `point` lands in a focus-preserving subtree.
    fn keeps_focus_at(&self, point: (f32, f32)) -> bool {
        let backend = self.backend.borrow();
        let Some(root) = backend.root() else { return false };
        pointer_path_at(&backend, &root, point).iter().any(|e| e.node.borrow().preserves_focus)
    }

    /// Scroll event (wheel / two-finger pan). A new gesture goes to
    /// the innermost `ScrollView` under `ev.position` that can move
    /// along the gesture's main axis, walking outward past scrollers
    /// at their end or on the other axis ([`pick_scroll_target`]);
    /// the gesture then stays latched to it ([`WheelLatch`]). If none
    /// can move, the event is dropped — there's no document-level
    /// scroll (the root frame is always the viewport size).
    ///
    /// `ev.delta` carries the platform's wheel delta. We pass it
    /// through `apply_scroll` with a positive sign so wheel-down
    /// scrolls down — the "reverse" convention requested at the
    /// example level. Flip the sign here if you want
    /// natural-scrolling later.
    pub fn scroll(&mut self, ev: ScrollEvent) {
        let _t = crate::phase_timer::PhaseTimer::start("host_scroll");
        report_user_activity();
        self.edit_menu = None;
        // A wheel is a mouse over the window; hover follows the content
        // it scrolls once the next frame lays it out.
        self.mouse.set(Some(ev.position));
        let now = Instant::now();
        // Track the gesture before the app sees the event, so the stage
        // stays right even while the app claims the wheel.
        if ev.phase == ScrollPhase::Started {
            let momentum = matches!(self.wheel_stage,
                WheelStage::Lifted { at } if now.duration_since(at) <= MOMENTUM_HANDOFF);
            if momentum {
                self.wheel_stage = WheelStage::Coasting;
            } else {
                // Fingers down: a new gesture, wherever the last one is.
                self.wheel_stage = WheelStage::Touching;
                self.wheel_latch = None;
            }
        }
        self.scroll_to_target(&ev, now);
        if ev.phase == ScrollPhase::Ended {
            self.wheel_stage = match self.wheel_stage {
                WheelStage::Touching => WheelStage::Lifted { at: now },
                _ => {
                    // Momentum over: the gesture is done.
                    self.wheel_latch = None;
                    WheelStage::Unphased
                }
            };
        }
    }

    /// The scrolling half of [`Self::scroll`]: the views' `on_wheel`,
    /// the app's `Wheel`, then the latched (or newly picked) scroll view.
    fn scroll_to_target(&mut self, ev: &ScrollEvent, now: Instant) {
        // Views' `on_wheel` first, as a browser's element listeners run
        // before the window's. With Ctrl held the wheel is a zoom (a
        // browser's trackpad pinch arrives this way too), converted as
        // web and Windows convert it, and never scrolls: a browser
        // zooms the page instead, and the engine has no page zoom.
        let zoom = self.modifiers.ctrl;
        let view_consumed = if zoom {
            let scale = runtime_shared::wheel::zoom_scale_from_wheel(ev.delta.1);
            self.deliver_wheel(ev.position, runtime_shared::WheelKind::Zoom, (0.0, 0.0), scale, 0.0)
        } else {
            self.deliver_wheel(ev.position, runtime_shared::WheelKind::Scroll, ev.delta, 1.0, 0.0)
        };
        // App-level `Wheel` next, whether or not a view consumed it (a
        // consumed browser wheel still bubbles to the window).
        // `PreventDefault` suppresses the engine's scrollview scrolling
        // (the page-scroll default), as a consuming `on_wheel` does.
        let wheel = app_pointer::wheel_event(ev.position, ev.delta, self.modifiers);
        let prevented = self.deliver_app_pointer(&wheel) == PointerOutcome::PreventDefault;
        if prevented || view_consumed || zoom {
            return;
        }
        // Shift turns a vertical-only wheel horizontal, as browsers do
        // on every platform. macOS already does it in the OS (the
        // event arrives with only `dx`), so the swap never applies
        // twice.
        let (dx, dy) = match ev.delta {
            (dx, dy) if self.modifiers.shift && dx == 0.0 => (dy, dx),
            d => d,
        };
        // A phased gesture holds its latch until it ends; one without
        // phases until it goes idle.
        let phased = match self.wheel_stage {
            WheelStage::Touching | WheelStage::Coasting => true,
            WheelStage::Lifted { at } => now.duration_since(at) <= MOMENTUM_HANDOFF,
            WheelStage::Unphased => false,
        };
        let latched = self
            .wheel_latch
            .as_ref()
            .filter(|l| phased || now.duration_since(l.last) < WHEEL_LATCH_IDLE)
            .map(|l| l.scrollview.clone());
        let target = latched.or_else(|| {
            let backend = self.backend.borrow();
            let root = backend.root()?;
            pick_scroll_target(&backend, &scroll_chain_at(&backend, &root, ev.position), (dx, dy))
        });
        let Some(node) = target else {
            self.wheel_latch = None;
            return;
        };
        self.wheel_latch = Some(WheelLatch {
            scrollview: node.clone(),
            last: now,
        });
        // Wheel doesn't get rubber-band: there's no "release"
        // event to spring back from, and trackpad inertia
        // already mimics a fling visually.
        self.apply_scroll(&node, dx, dy, false);
    }

    /// A trackpad pinch or rotation: delivered to the `on_wheel`
    /// handlers under the pointer as `WheelKind::Zoom` / `Rotate`, the
    /// way AppKit's `magnify:` / `rotateWithEvent:` reach them on the
    /// native macOS backend. Nothing scrolls, whether or not a handler
    /// takes it.
    pub fn gesture(&mut self, ev: GestureEvent) {
        let _selection = self.selection_report();
        report_user_activity();
        let (kind, scale, rotation) = match ev.kind {
            GestureKind::Zoom { scale } => (runtime_shared::WheelKind::Zoom, scale, 0.0),
            GestureKind::Rotate { radians } => (runtime_shared::WheelKind::Rotate, 1.0, radians),
        };
        self.deliver_wheel(ev.position, kind, (0.0, 0.0), scale, rotation);
    }

    /// Hand one wheel event to the `on_wheel` handlers on the path under
    /// `position` (window logical px), deepest first, until one consumes
    /// or claims it, as AppKit stops at the view that handles
    /// `scrollWheel:` / `magnify:`. Each handler gets the position in its
    /// own view's coordinates. Returns whether one did: the caller then
    /// skips the default (scrolling), as web's `preventDefault` does.
    fn deliver_wheel(
        &mut self,
        position: (f32, f32),
        kind: runtime_shared::WheelKind,
        delta: (f32, f32),
        scale: f32,
        rotation: f32,
    ) -> bool {
        let mut path: Vec<WheelPathEntry> = Vec::new();
        {
            let backend = self.backend.borrow();
            let Some(root) = backend.root() else {
                return false;
            };
            wheel_path_at(&backend, &root, position, &mut path);
        }
        // The backend borrow is released: handlers write signals, and the
        // flush their dispatch glue schedules may re-enter the backend.
        let timestamp_ns = monotonic_ns();
        for entry in path.iter().rev() {
            let ev = runtime_shared::WheelEvent {
                kind,
                delta_x: delta.0,
                delta_y: delta.1,
                scale,
                rotation,
                position: TouchPoint::new(position.0 - entry.origin.0, position.1 - entry.origin.1),
                window_position: TouchPoint::new(position.0, position.1),
                timestamp_ns,
            };
            let r = (entry.handler)(&ev);
            if r.consumed || r.claim {
                return true;
            }
        }
        false
    }

    /// The deepest `on_file_drop` zone under `position` (logical px), with
    /// its handler and absolute origin.
    fn file_drop_zone_at(&self, position: (f32, f32)) -> Option<FileDropPathEntry> {
        let backend = self.backend.borrow();
        let root = backend.root()?;
        let mut path = Vec::new();
        file_drop_path_at(&backend, &root, position, &mut path);
        path.pop()
    }

    /// A file drag from outside the app is over the window at `position`
    /// (logical px): the shell's drag-enter and drag-move (a browser's
    /// `dragenter` / `dragover`, the desktop window's file hover). The
    /// deepest view under it with an `on_file_drop` hears
    /// [`FileDropPhase::Entered`] in its own coordinates, on every move
    /// as `dragover` and `draggingUpdated:` repeat it; when the pointer
    /// moves to another zone, the one it left hears `Exited` first.
    /// Returns whether the zone accepted the drag (its handler answered
    /// `consumed`): a shell that must accept a drag up front (a browser's
    /// `preventDefault`) asks with this, and only an accepted drag drops.
    ///
    /// The deepest zone alone hears it, as on macOS, GTK and Windows, where
    /// the drag goes to the one view under the pointer that registered.
    ///
    /// [`FileDropPhase::Entered`]: runtime_shared::FileDropPhase::Entered
    pub fn file_drag_over(&mut self, position: (f32, f32)) -> bool {
        use runtime_shared::{FileDropEvent, FileDropPhase};
        let zone = self.file_drop_zone_at(position);
        let same = matches!((&self.file_drag, &zone), (Some((prev, _)), Some(z)) if Rc::ptr_eq(prev, &z.node));
        if !same {
            self.file_drag_left();
        }
        let Some(zone) = zone else { return false };
        let ev = FileDropEvent {
            phase: FileDropPhase::Entered,
            position: TouchPoint::new(position.0 - zone.origin.0, position.1 - zone.origin.1),
        };
        let accepted = (zone.handler)(&ev).consumed;
        self.file_drag = Some((zone.node, accepted));
        accepted
    }

    /// The file drag left the window, or was cancelled: the zone it was
    /// over hears `Exited`.
    pub fn file_drag_left(&mut self) {
        use runtime_shared::{FileDropEvent, FileDropPhase};
        let Some((node, _)) = self.file_drag.take() else { return };
        let handler = node.borrow().file_drop_handler.clone();
        if let Some(h) = handler {
            let _ = h(&FileDropEvent { phase: FileDropPhase::Exited, position: TouchPoint::new(0.0, 0.0) });
        }
    }

    /// Files from outside the app were released over the window at
    /// `position` (logical px). The zone under it hears
    /// [`FileDropPhase::Dropped`] with them, in its own coordinates, if it
    /// accepted the drag. A shell that reports no drag-over first (the
    /// winit window reports a hover without a position) gets one here, so
    /// the zone is asked to accept before it drops. Returns whether a zone
    /// took the files.
    ///
    /// [`FileDropPhase::Dropped`]: runtime_shared::FileDropPhase::Dropped
    pub fn file_dropped(&mut self, position: (f32, f32), files: Vec<runtime_shared::DroppedFile>) -> bool {
        use runtime_shared::{FileDropEvent, FileDropPhase};
        report_user_activity();
        let accepted = self.file_drag_over(position);
        let Some((node, _)) = self.file_drag.take() else { return false };
        if !accepted {
            let handler = node.borrow().file_drop_handler.clone();
            if let Some(h) = handler {
                let _ = h(&FileDropEvent { phase: FileDropPhase::Exited, position: TouchPoint::new(0.0, 0.0) });
            }
            return false;
        }
        let Some(zone) = self.file_drop_zone_at(position) else { return false };
        let ev = FileDropEvent {
            phase: FileDropPhase::Dropped(files),
            position: TouchPoint::new(position.0 - zone.origin.0, position.1 - zone.origin.1),
        };
        let _ = (zone.handler)(&ev);
        true
    }

    /// Move a drag-pan: pick its scroll view once the drag passes
    /// [`PAN_THRESHOLD`], then scroll it by the motion since `last`.
    fn drive_pan(&mut self, mut pan: PanGesture, pos: (f32, f32)) {
        if pan.scrollview.is_none() {
            let (tx, ty) = (pos.0 - pan.start.0, pos.1 - pan.start.1);
            if (tx * tx + ty * ty).sqrt() > PAN_THRESHOLD {
                pan.scrollview = pick_pan_target(&self.backend.borrow(), &pan.chain, (-tx, -ty));
                // A scroll is not the tap on a caret that opens the edit
                // menu as the finger lifts.
                if pan.scrollview.is_some() {
                    self.menu_on_release = false;
                }
            }
        }
        let Some(sv) = pan.scrollview.clone() else {
            self.active_press = Some(ActivePress::Pan(pan));
            return;
        };
        let dx = pos.0 - pan.last.0;
        let dy = pos.1 - pan.last.1;
        // Drag-and-stick semantics: a finger moving down
        // (positive dy) drags the content down. Content
        // moving down = scroll offset *decreases* (we're
        // revealing what's above). So we feed `-dy`.
        // `rubber_band: true` so the user can drag past
        // the edges with damped overshoot — released
        // past-bound, the spring-back kicks in.
        self.apply_scroll(&sv, -dx, -dy, true);

        // Update smoothed velocity (px/sec, screen-space).
        // Clamp dt to a tiny floor so two same-frame moves
        // don't produce explosive raw velocities.
        let now = Instant::now();
        let dt = now.duration_since(pan.last_time).as_secs_f32().max(0.001);
        let raw = (dx / dt, dy / dt);
        let a = SCROLL_VELOCITY_SMOOTHING;
        pan.velocity = (
            pan.velocity.0 * (1.0 - a) + raw.0 * a,
            pan.velocity.1 * (1.0 - a) + raw.1 * a,
        );
        pan.last = pos;
        pan.last_time = now;
        self.active_press = Some(ActivePress::Pan(pan));
    }

    /// Apply a delta in *content* space to a scrollview's offset.
    /// `rubber_band = true` lets the offset overshoot the
    /// `[0, max_offset]` range with diminishing returns — used
    /// during active pan. `false` hard-clamps — used by wheel
    /// and momentum-coast (which would otherwise spin past the
    /// edge forever).
    ///
    /// A text area's lines always hard-clamp, as a `<textarea>`'s and an
    /// Android `EditText`'s do: the renderer clamps its scroll each frame
    /// (`area_scroll`), so an overshoot would not survive to spring back.
    fn apply_scroll(&self, sv: &WgpuNode, dx: f32, dy: f32, rubber_band: bool) {
        let ((max_x, max_y), span_x, span_y) = {
            let backend = self.backend.borrow();
            let frame = backend.layout.frame_of(sv.borrow().layout);
            (scroll_max(&backend, sv), frame.width.max(1.0), frame.height.max(1.0))
        };
        // `bounces = false` clamps the drag to the content, as UIKit's
        // `bounces = NO` and CSS `overscroll-behavior: none` do.
        let rubber_band = rubber_band && matches!(sv.borrow().kind, NodeKind::ScrollView { bounces: true, .. });
        let settle = |raw: f32, max: f32, span: f32| {
            if rubber_band {
                rubberband(raw, 0.0, max, span)
            } else {
                raw.clamp(0.0, max)
            }
        };
        match &mut sv.borrow_mut().kind {
            NodeKind::ScrollView {
                axis,
                offset_x,
                offset_y,
                ..
            } => match axis {
                // A single-axis scroller takes only its own axis's
                // delta: a vertical wheel or drag over a horizontal
                // scroller belongs to the vertical scroller around it
                // (`pick_scroll_target`), and Shift turns a wheel
                // horizontal (`scroll`).
                runtime_shared::ScrollAxis::Horizontal => *offset_x = settle(*offset_x + dx, max_x, span_x),
                runtime_shared::ScrollAxis::Vertical => *offset_y = settle(*offset_y + dy, max_y, span_y),
                // Two-axis: each delta drives its own offset, each
                // clamped (or rubber-banded) to its own axis's range.
                runtime_shared::ScrollAxis::Both => {
                    *offset_x = settle(*offset_x + dx, max_x, span_x);
                    *offset_y = settle(*offset_y + dy, max_y, span_y);
                }
            },
            NodeKind::TextArea { edit, .. } => edit.scroll_y.set(settle(edit.scroll_y.get() + dy, max_y, span_y)),
            _ => {}
        }
        crate::node::fire_on_scroll(sv);
        crate::scheduler::request_redraw();
    }

    /// Inspect the scrollview's current offset and, if it's past
    /// either bound, install a spring-back motion that animates
    /// it to the nearest valid offset. Replaces any existing
    /// motion on the same scrollview — spring-back wins over
    /// coast at the wall (otherwise momentum would keep pressing
    /// against a clamped offset for the duration of its decay).
    fn maybe_spring_back(&mut self, sv: &WgpuNode, now: Instant) {
        let (max_x, max_y, cur_x, cur_y) = {
            let backend = self.backend.borrow();
            let (max_x, max_y) = scroll_max(&backend, sv);
            let Some((cx, cy)) = scroll_offset_of(&sv.borrow().kind) else {
                return;
            };
            (max_x, max_y, cx, cy)
        };
        let target_x = cur_x.clamp(0.0, max_x);
        let target_y = cur_y.clamp(0.0, max_y);
        if (target_x - cur_x).abs() < f32::EPSILON && (target_y - cur_y).abs() < f32::EPSILON {
            return;
        }
        self.momentum = Some(ScrollMotion {
            scrollview: sv.clone(),
            kind: ScrollMotionKind::SpringBack {
                target: (target_x, target_y),
            },
            last_tick: now,
        });
        crate::scheduler::request_redraw();
    }

    /// Cancel an in-progress pointer interaction (window lost
    /// focus, OS-canceled touch). Clears PRESSED state without
    /// firing the release action.
    /// The pointer shape the window should show: the `cursor` of the
    /// node under the mouse or its nearest ancestor that sets one, as CSS
    /// inherits it. Updated on every mouse event and after each frame's
    /// layout; the shell applies it to its window when it changes.
    pub fn cursor(&self) -> runtime_shared::Cursor {
        self.cursor.get()
    }

    /// The mouse left the window: nothing is hovered any more.
    pub fn pointer_left(&mut self) {
        self.mouse.set(None);
        self.refresh_hover();
    }

    /// Re-check what the mouse is over and move `HOVERED` / `on_hover`
    /// to match, as web's `:hover` does: the node under the mouse and
    /// every ancestor of it. Runs on each mouse event and after each
    /// frame's layout, so content that scrolls or changes under a still
    /// mouse updates too. Leaves go out deepest first, then enters root
    /// first, with the backend unborrowed (`on_hover` is author code).
    pub fn refresh_hover(&self) {
        let path: Vec<WgpuNode> = match self.mouse.get() {
            Some(point) => {
                let backend = self.backend.borrow();
                match backend.root() {
                    Some(root) => pointer_path_at(&backend, &root, point)
                        .into_iter()
                        .filter(|e| e.pointer_events != PointerEvents::None)
                        .map(|e| e.node)
                        .collect(),
                    None => Vec::new(),
                }
            }
            None => Vec::new(),
        };
        let over_link = match (self.mouse.get(), path.last()) {
            (Some(point), Some(deepest)) => {
                let backend = self.backend.borrow();
                let origin = absolute_origin(&backend, deepest);
                link_target_at(&backend, deepest, origin, point).is_some()
            }
            _ => false,
        };
        self.cursor.set(cursor_for(&path, over_link));
        let now: Vec<WgpuNode> = path
            .into_iter()
            .filter(|n| {
                let n = n.borrow();
                n.state_setter.is_some() || n.hover_handler.is_some()
            })
            .collect();
        let before = std::mem::take(&mut *self.hovered.borrow_mut());
        let had = |n: &WgpuNode, set: &[WgpuNode]| set.iter().any(|m| Rc::ptr_eq(m, n));
        for left in before.iter().rev().filter(|n| !had(n, &now)) {
            hover_changed(left, false);
        }
        for entered in now.iter().filter(|n| !had(n, &before)) {
            hover_changed(entered, true);
        }
        *self.hovered.borrow_mut() = now;
    }

    /// A primary press went down at `point`: every node under it with
    /// state styling holds `PRESSED` until the press ends.
    fn set_press_chain(&mut self, point: (f32, f32)) {
        self.clear_press_chain();
        let chain: Vec<WgpuNode> = {
            let backend = self.backend.borrow();
            let Some(root) = backend.root() else { return };
            pointer_path_at(&backend, &root, point)
                .into_iter()
                .filter(|e| e.pointer_events != PointerEvents::None)
                .map(|e| e.node)
                .filter(|n| n.borrow().state_setter.is_some())
                .collect()
        };
        for node in &chain {
            let setter = node.borrow().state_setter.clone();
            if let Some(setter) = setter {
                setter(StateBits::PRESSED, true);
            }
        }
        self.press_chain = chain;
        self.press_start = point;
    }

    fn clear_press_chain(&mut self) {
        for node in std::mem::take(&mut self.press_chain) {
            let setter = node.borrow().state_setter.clone();
            if let Some(setter) = setter {
                setter(StateBits::PRESSED, false);
            }
        }
    }

    pub fn pointer_cancel(&mut self) {
        self.clear_press_chain();
        self.touch_hold = None;
        self.menu_on_release = false;
        match self.active_press.take() {
            Some(ActivePress::Click { node, .. }) | Some(ActivePress::HeldDown { node }) => {
                set_state(&self.backend, &node, StateBits::PRESSED, false);
            }
            _ => {}
        }
        // Slider / Pan: nothing to clean up beyond clearing the
        // active press (the `take()` above already did that for
        // any kind).

        // Drain every in-flight raw-touch interaction with a
        // `Cancelled` phase event. Position uses the last-known
        // pointer — handlers shouldn't be coordinate-sensitive on
        // cancellation (recognizer-reset only).
        if !self.active_touches.is_empty() || !self.observed_touches.is_empty() {
            let ts = monotonic_ns();
            let pointer = self.pointer;
            let backend_ref = self.backend.clone();
            let observed = self.observed_touches.drain().flat_map(|(id, l)| l.into_iter().map(move |o| (id, o)));
            let active: Vec<(TouchId, ActiveTouch)> =
                observed.collect::<Vec<_>>().into_iter().chain(self.active_touches.drain()).collect();
            for (id, at) in active {
                let origin = absolute_origin(&backend_ref.borrow(), &at.node);
                let te = TouchEvent {
                    id,
                    phase: TouchPhase::Cancelled,
                    position: TouchPoint::new(pointer.0 - origin.0, pointer.1 - origin.1),
                    window_position: TouchPoint::new(pointer.0, pointer.1),
                    timestamp_ns: ts,
                    force: None,
                };
                let _ = (at.handler)(&te);
            }
        }
    }

    /// Hit-test `point` against `node`'s current absolute frame.
    /// Returns `true` if the deepest interactive hit at `point` is
    /// the same node — i.e. the user hasn't dragged onto a
    /// sibling. This is what flips the PRESSED state during a
    /// press-and-drag.
    fn pointer_over_node(&self, node: &WgpuNode, point: (f32, f32)) -> bool {
        let backend = self.backend.borrow();
        let Some(root) = backend.root() else {
            return false;
        };
        let Some((hit, _, _, _, _)) = hit_test_at(&backend, &root, point) else {
            return false;
        };
        Rc::ptr_eq(&hit, node)
    }

    /// Process a key event: the app-level keyboard sink sees every
    /// press AND release; a press the sink doesn't claim then goes to
    /// the currently focused input. Returns `true` if the event was
    /// consumed or produced a state change (useful for shells that
    /// want to decide whether to redraw / propagate).
    pub fn key(&mut self, event: &KeyEvent) -> bool {
        let _selection = self.selection_report();
        // Presses only (auto-repeat included — a held key is use);
        // a release follows a press that already counted.
        if event.pressed {
            report_user_activity();
        }
        self.dispatch_key(event, KeySource::Keyboard)
    }

    /// [`Self::key`] for an edit the platform's on-screen keyboard made: a
    /// phone shell's `insertText:` / `deleteBackward` (iOS) or
    /// `InputConnection` (Android) call. The field's `on_key_down` sees it
    /// as `KeySource::SoftKeyboard`, as on the native backends, so a text
    /// area's soft return key types a line break unless its return key is
    /// labelled (idea-ui's `Textarea` submit rule).
    pub fn soft_key(&mut self, event: &KeyEvent) -> bool {
        let _selection = self.selection_report();
        if event.pressed {
            report_user_activity();
        }
        self.dispatch_key(event, KeySource::SoftKeyboard)
    }

    /// [`Self::key`] minus the activity report. The on-screen keyboard's
    /// tap enters here: the tap already reported through
    /// [`Self::pointer_down`], and one interaction must be one tick.
    /// `source` is what the field's `on_key_down` reports the key came from.
    fn dispatch_key(&mut self, event: &KeyEvent, source: KeySource) -> bool {
        // A press reaches the focused field's `on_key_down`, then the
        // app-level keyboard sink, which fires regardless of focus (WASD /
        // arrow game controls, app shortcuts) and for releases too.
        // Either claiming the key (`PreventDefault`) stops the field's
        // edit below; the sink still hears a key the field claimed, as a
        // window listener hears a key a browser input's handler prevented.
        //
        // The handlers are cloned out in their own `let`s so the `Ref`
        // from `borrow()` is dropped BEFORE they run. In an
        // `if let Some(s) = self.backend.borrow()....clone() { .. }`
        // the temporary `Ref` lives to the end of the whole if-let
        // block (Rust 2021 temporary scope), so a listener that adds or
        // removes listeners mid-dispatch — which re-enters
        // `set_keyboard_sink` through `try_borrow_mut` — would always
        // find the backend borrowed and its install change would be
        // deferred instead of applied.
        self.modifiers = event.modifiers;
        // The focused field's own `on_key_down` first, as a key reaches
        // the focused control before it bubbles to the app.
        let mut prevented = false;
        // A focusable view's `on_key_down` / `on_key_up`, before the sink.
        let view = self.focused_view().filter(|n| !n.borrow().disabled);
        if let Some(view) = &view {
            let input = view.borrow().view_input.clone();
            let handler = if event.pressed { input.down } else { input.up };
            if let Some(handler) = handler {
                prevented = handler(&view_key_event(event, web_key_name(event), source))
                    == runtime_shared::primitives::key::KeyOutcome::PreventDefault;
            }
        } else if event.pressed {
            let field = self.focused_input().filter(|n| !n.borrow().disabled);
            if let Some((handler, ev)) = field.as_ref().and_then(|n| crate::text_field::field_key_event(n, event, web_key_name(event), source)) {
                prevented = handler(&ev) == runtime_shared::primitives::key::KeyOutcome::PreventDefault;
            }
        }
        let sink = self.backend.borrow().keyboard_sink.clone();
        if let Some(sink) = sink {
            let ev = app_key_event(event);
            if matches!(
                sink.key(&ev),
                runtime_shared::primitives::key::KeyOutcome::PreventDefault
            ) {
                prevented = true;
            }
        }
        if prevented {
            return true;
        }
        // Releases stop here: a text input only acts on presses.
        if !event.pressed {
            return false;
        }
        // An Escape the app did not claim closes the topmost open
        // overlay with an `on_dismiss`, the platform default every native
        // key path has. This host has no toolkit Escape routing of its
        // own, so it asks the framework's shared stack, which knows the
        // mount order and skips hidden and leaving portals.
        if event.key == Key::Escape && runtime_vocabulary::escape_dismiss::dismiss_topmost() {
            // The stack's callbacks are the author's, not the
            // flush-wrapped ones the backend holds: commit what they
            // staged.
            crate::dispatch_hook::fire_dispatch_hook();
            crate::scheduler::request_redraw();
            return true;
        }
        // Tab / Shift+Tab that neither the field nor the app claimed moves
        // focus to the next / previous field. A chord with Control, Alt or
        // Command is a shortcut, not traversal.
        if event.key == Key::Tab && !(event.modifiers.ctrl || event.modifiers.alt || event.modifiers.meta) {
            return self.tab_focus(!event.modifiers.shift);
        }
        // Flash the corresponding on-screen key (if any) so
        // physical-keyboard typing animates the virtual keys
        // too. Resolves the label by walking the active skin's
        // rows — same source of truth the tap path uses.
        if self.keyboard_visible() {
            if let Some(label) = label_for_key_event(self.skin.as_ref(), self.drawn_keyboard(), event) {
                self.flash_key_press(label);
            }
        }
        // A disabled input never takes a keystroke, even one that lands
        // between its `set_disabled` and the next frame's `tick`.
        if self.drop_inert_focus() {
            return true;
        }
        let Some(node) = self.focused_input() else {
            return self.read_only_text_key(event);
        };
        // A read-only selection made while something kept focus is newer
        // than anything in it, so Copy takes it ([`Self::read_only_selected`]).
        if self.read_only_selected() && self.is_copy_shortcut(event) {
            return self.read_only_text_key(event);
        }
        if node.borrow().focusable {
            // The view's own text first; Copy and Select All are not text,
            // and reach a selection in its read-only texts.
            return self.view_text_key(&node, event) || self.read_only_text_key(event);
        }
        // While an input method's composition is open the key is the
        // IME's (a shell that sends it anyway, after its `on_key_down`
        // saw `composing`): the field's editing leaves it alone.
        if field_composing(&node) {
            return false;
        }
        if event.key == Key::Escape {
            crate::backend_impl::dismiss_focus(&self.backend);
            self.sync_keyboard();
            return true;
        }
        let Some(field) = self.backend.borrow().edit_field_of(&node) else {
            return false;
        };
        let Some(cmd) = crate::text_edit::command_for_key(
            &event.key,
            &web_key_name(event),
            event.text.as_deref(),
            event.modifiers,
            field,
        ) else {
            return false;
        };
        // Typing ends a touch selection's menu and handles.
        self.edit_menu = None;
        self.backend.borrow().touch_handles.set(false);
        self.run_edit(&node, cmd)
    }

    /// The edit menu the shell should show now, if any: where (the
    /// selection's bounds, or the caret's, in logical px from the window's
    /// top-left, as the last frame drew it) and its commands. A touch
    /// shell polls this each frame, as it does the keyboard, presents the
    /// platform's own menu (`UIEditMenuInteraction`, a floating
    /// `ActionMode`) with the platform's own words, and runs the chosen
    /// command with [`Self::run_edit_command`]. `None` while closed,
    /// while a finger is still down, or with the selection out of sight.
    /// See `crate::touch_select` for when it opens and closes.
    pub fn edit_menu(&self) -> Option<crate::touch_select::EditMenu> {
        let commands = self.edit_menu.as_ref()?;
        if self.active_press.is_some() {
            return None;
        }
        let rect = self.backend.borrow().drawn_selection.get().bounds?;
        Some(crate::touch_select::EditMenu { rect, commands: commands.clone() })
    }

    /// Run an edit-menu command on the focused field, or on the read-only
    /// selection (which takes Copy and Select All). Cut, Copy and Paste
    /// close the menu; Select All keeps it open over the larger
    /// selection. Whether the command applied.
    pub fn run_edit_command(&mut self, cmd: crate::touch_select::EditCommand) -> bool {
        let _selection = self.selection_report();
        use crate::text_edit::Command;
        use crate::touch_select::EditCommand;
        let read_only = self.read_only_selected();
        let field = self.focused_input().filter(|n| !n.borrow().disabled && !read_only);
        let took = if let Some(node) = field {
            let edit = match cmd {
                EditCommand::Cut => Command::Cut,
                EditCommand::Copy => Command::Copy,
                EditCommand::Paste => Command::Paste,
                EditCommand::SelectAll => Command::SelectAll,
            };
            self.run_edit(&node, edit)
        } else {
            let mut backend = self.backend.borrow_mut();
            match cmd {
                EditCommand::Copy => match backend.selected_text() {
                    Some(text) => {
                        backend.clipboard.write_text(&text);
                        true
                    }
                    None => false,
                },
                EditCommand::SelectAll if backend.text_selection.is_some() => {
                    backend.select_all_text();
                    true
                }
                _ => false,
            }
        };
        if cmd == EditCommand::SelectAll {
            self.backend.borrow().touch_handles.set(true);
            self.open_edit_menu();
        } else {
            self.edit_menu = None;
            if cmd != EditCommand::Copy {
                self.backend.borrow().touch_handles.set(false);
            }
        }
        crate::scheduler::request_redraw();
        took
    }

    /// The platform closed the edit menu itself (Android's Back, a tap
    /// outside a menu the OS dismisses on its own): the engine stops
    /// asking for it. The selection stays.
    pub fn edit_menu_dismissed(&mut self) {
        self.edit_menu = None;
    }

    /// Open the edit menu with the commands that apply now; with none
    /// it stays closed.
    fn open_edit_menu(&mut self) {
        let commands = self.edit_commands();
        self.edit_menu = (!commands.is_empty()).then_some(commands);
        crate::scheduler::request_redraw();
    }

    /// The edit commands that apply now, in a platform menu's order. In
    /// the focused field: Cut and Copy with a selection (not in a
    /// password), Paste when the clipboard holds text (asked without
    /// reading it, `Clipboard::has_text`), Select All unless all is
    /// selected. With a read-only selection: Copy, and Select All.
    fn edit_commands(&self) -> Vec<crate::touch_select::EditCommand> {
        use crate::touch_select::EditCommand;
        let backend = self.backend.borrow();
        let mut commands = Vec::new();
        let read_only = backend.selected_text().is_some();
        if let Some(node) = backend.focused_input.clone().filter(|n| !n.borrow().disabled && !read_only) {
            let secure = backend.edit_field_of(&node).is_some_and(|f| f.secure);
            let (selected, all) = match &node.borrow().kind {
                NodeKind::TextInput { value, edit, .. } | NodeKind::TextArea { value, edit, .. } => {
                    (edit.has_selection(), value.is_empty() || edit.selection() == (0..value.len()))
                }
                _ => return commands,
            };
            if selected && !secure {
                commands.extend([EditCommand::Cut, EditCommand::Copy]);
            }
            if backend.clipboard.has_text() {
                commands.push(EditCommand::Paste);
            }
            if !all {
                commands.push(EditCommand::SelectAll);
            }
        } else if backend.text_selection.is_some() {
            if backend.selected_text().is_some() {
                commands.push(EditCommand::Copy);
            }
            commands.push(EditCommand::SelectAll);
        }
        commands
    }

    /// Run `cmd` on a text field: the edit is stored, then reported
    /// through `on_change` with the backend released (a controlled
    /// field's `on_change` pushes the value straight back through
    /// `update_text_input_value`). Whether the field took the command.
    ///
    /// A paste into a field with `on_paste` first hands the clipboard's
    /// images and files to it (`runtime_shared::paste::deliver`), with the
    /// backend released since the handler is the author's; the text is
    /// then pasted unless the handler skipped it.
    pub(crate) fn run_edit(&mut self, node: &WgpuNode, cmd: crate::text_edit::Command) -> bool {
        // Any command but Copy makes the field's selection the current one.
        if cmd != crate::text_edit::Command::Copy {
            self.backend.borrow_mut().set_text_selection(None);
        }
        if cmd == crate::text_edit::Command::Paste && !self.deliver_paste(node) {
            return true;
        }
        let edit = self.backend.borrow_mut().apply_edit(node, cmd);
        if let Some((value, on_change)) = edit.changed {
            on_change(value);
        }
        edit.handled
    }

    /// Hand the clipboard's files to `node`'s `on_paste`, if it has one;
    /// whether the paste's text should still go in.
    fn deliver_paste(&mut self, node: &WgpuNode) -> bool {
        let handler = match &node.borrow().kind {
            NodeKind::TextInput { on_paste, .. } | NodeKind::TextArea { on_paste, .. } => on_paste.clone(),
            _ => None,
        };
        let Some(handler) = handler else {
            return true;
        };
        let clipboard = self.backend.borrow().clipboard.clone();
        let files = clipboard.read_files();
        if files.is_empty() {
            return true;
        }
        let has_text = clipboard.read_text().is_some_and(|t| !t.is_empty());
        runtime_shared::paste::deliver(&*handler, files, has_text)
    }

    /// The window stopped receiving keys (blur / app deactivation).
    /// Releases for keys still held won't arrive, so the app-level
    /// keyboard sink synthesizes them. Sink cloned out of the backend
    /// borrow first — same re-entrancy rule as [`Self::key`].
    ///
    /// Also the app-level pointer's focus loss: a held lock is dropped
    /// (the shell is asked to release its grab and the sink hears
    /// `lock_changed(false)` — a window that lost focus must not keep
    /// the cursor captured), the pointer sink synthesizes button
    /// releases, and `AppState::focused` becomes `false`.
    pub fn focus_lost(&mut self) {
        let sink = self.backend.borrow().keyboard_sink.clone();
        if let Some(sink) = sink {
            sink.focus_lost();
        }
        let (psink, hook, was_locked) = {
            let mut b = self.backend.borrow_mut();
            let was_locked = b.pointer_locked;
            if was_locked {
                b.pointer_locked = false;
                b.pointer_lock_requested = false;
            }
            (b.pointer_sink.clone(), b.pointer_control.clone(), was_locked)
        };
        if was_locked {
            if let Some(h) = hook {
                h(PointerControl::Lock(false));
            }
            if let Some(s) = &psink {
                s.lock_changed(false);
            }
        }
        if let Some(s) = psink {
            s.focus_lost();
        }
        report_app_state(runtime_shared::app_state::AppStateChange::Focused(false));
    }

    /// The window regained input focus (`AppState::focused`).
    pub fn focus_gained(&mut self) {
        report_app_state(runtime_shared::app_state::AppStateChange::Focused(true));
    }

    /// The window became visible / hidden (`AppState::visible`).
    pub fn app_visibility(&mut self, visible: bool) {
        report_app_state(runtime_shared::app_state::AppStateChange::Visible(visible));
    }

    /// The platform's light/dark appearance: the first reading once the
    /// shell can see it, and each change while the app runs. It becomes
    /// the backend's `color_scheme` (what the app reads when it mounts)
    /// and is reported through `runtime_shared::backend::report_color_scheme`,
    /// so `color_scheme()`, `system_color_scheme()` and a theme that
    /// follows the system move with it, as on web
    /// (`prefers-color-scheme`); then the usual flush commits what its
    /// observers wrote. Safe before the app mounts: the mount reads the
    /// stored value, and the flush is a no-op until then.
    pub fn color_scheme_changed(&mut self, scheme: ColorScheme) {
        self.backend.borrow_mut().color_scheme = scheme;
        runtime_shared::backend::report_color_scheme(scheme);
        crate::newcore::schedule_flush();
        crate::scheduler::request_redraw();
    }

    /// Latest modifier state from a shell that reports it separately.
    pub fn modifiers_changed(&mut self, modifiers: render_api::KeyModifiers) {
        self.modifiers = modifiers;
    }

    /// Install the platform shell's handler for pointer-lock and
    /// cursor-visibility requests (see [`crate::app_pointer`] —
    /// including the rule that the hook must not call back into the
    /// host synchronously). Without one, `set_pointer_lock` /
    /// `set_cursor_hidden` are dropped: this shell can't lock, and the
    /// app never sees a lock granted.
    pub fn set_pointer_control_hook(&self, hook: impl Fn(PointerControl) + 'static) {
        self.backend.borrow_mut().pointer_control = Some(Rc::new(hook));
    }

    /// Install the platform's clipboard: what a text field's copy, cut
    /// and paste read and write. Without one, the engine keeps its own
    /// in-process clipboard, so they work within the app but not with
    /// other apps.
    pub fn set_clipboard(&self, clipboard: Rc<dyn render_api::Clipboard>) {
        self.backend.borrow_mut().clipboard = clipboard;
    }

    /// Install the platform shell's full-screen switch: what
    /// `runtime_shared::host::set_fullscreen` runs on this backend. Call it
    /// before the app mounts: `start` hands it to `set_fullscreen` once.
    /// Without one, `set_fullscreen` does nothing (the shell has no window
    /// to make full-screen). Like the pointer hook it may be called while
    /// author code runs, so a shell that must touch its window from its
    /// own event loop posts the request there.
    pub fn set_fullscreen_hook(&self, hook: impl Fn(bool) + 'static) {
        self.backend.borrow_mut().fullscreen = Some(Rc::new(hook));
    }

    /// Install the platform shell's window resize: what the Robot's
    /// `set_viewport {width, height}` runs on this backend. The hook sizes
    /// the window's content area to `width` × `height` logical px, or
    /// answers why it can't (full screen, maximized, a fixed device
    /// screen) — that error is the verb's. It runs on the UI thread with
    /// the backend unborrowed, after the verb has released it, and the new
    /// size reaches the app through the shell's ordinary resize path
    /// (`set_viewport`), now or on a later event; the Robot's caller waits
    /// for it. Without one, `set_viewport` is unsupported (the headless
    /// screenshotter, a shell with no window of its own).
    pub fn set_window_resize_hook(&self, hook: impl Fn(f32, f32) -> Result<(), String> + 'static) {
        self.backend.borrow_mut().window_resize = Some(Rc::new(hook));
    }

    /// Install the platform shell's screen turn: what the Robot's
    /// `set_orientation {orientation}` runs on this backend. The hook runs
    /// with the backend borrowed, so it only prepares: it answers `None`
    /// where the app can't turn its screen on this device, or the turn to
    /// run once the verb has released the backend (the turn lays the app
    /// out again). The turned size reaches the app through the shell's
    /// ordinary resize path (`set_viewport`); the Robot's caller waits for
    /// it. The iOS shell passes `backend_apple_core::scene_orientation`,
    /// the request the UIKit backend makes. Without one, `set_orientation`
    /// is unsupported: a desktop window or a browser tab resizes instead,
    /// and an Android app can only request an orientation.
    pub fn set_orientation_hook(
        &self,
        hook: impl Fn(runtime_vocabulary::caps::ScreenOrientation) -> Option<runtime_vocabulary::caps::NativeInjection>
            + 'static,
    ) {
        self.backend.borrow_mut().orientation = Some(Rc::new(hook));
    }

    /// Install the platform's URL opener: what `open_url` (and, on a
    /// backend with no in-place opener, `open_url_in_place`) runs on this
    /// backend. A shell that reaches the OS passes the `url-opener` SDK's
    /// `open`, the same opener the native backends on that OS use. Call it
    /// before the app mounts: `start` hands it to `open_url` once. Without
    /// one, `open_url` does nothing (the headless screenshotter, tests).
    pub fn set_url_opener(&self, opener: impl Fn(&str) + 'static) {
        self.backend.borrow_mut().url_opener = Some(Rc::new(opener));
    }

    /// Install the opener for `open_url_in_place`: replace the app with the
    /// URL in its own window. The browser host passes
    /// `backend_web::open_url_in_place` (the tab navigates, as on the DOM
    /// backend); a shell with no tab to replace installs none, and
    /// `open_url_in_place` opens through [`Self::set_url_opener`]'s opener.
    /// Call it before the app mounts, like the URL opener.
    pub fn set_url_in_place_opener(&self, opener: impl Fn(&str) + 'static) {
        self.backend.borrow_mut().url_in_place_opener = Some(Rc::new(opener));
    }

    /// Install the platform's system Back switch (Android's back button
    /// and gesture): `runtime_shared::system_back` calls it with `true`
    /// while an app or navigator back handler is registered and `false`
    /// when the last one goes (`AppEnvOps::set_system_back_wanted`). While
    /// on, the shell routes each Back no native UI took to
    /// [`crate::newcore::dispatch_system_back`] and performs the
    /// platform's default when that returns `false`; while off it must not
    /// intercept Back. The Android shell passes the Android backend's
    /// `SystemBack`, the one implementation of the service there. Call it
    /// before the app mounts: a handler registered during the first build
    /// asks at once. Runs with the backend borrowed, so the hook must not
    /// call back into the engine. Without one, Back is the platform's and
    /// `on_back` never runs (desktop, iOS, the browser, tests).
    pub fn set_system_back_hook(&self, hook: impl Fn(bool) + 'static) {
        self.backend.borrow_mut().system_back = Some(Rc::new(hook));
    }

    /// The shell's answer to a lock request, or a platform-side loss.
    /// Forwarded to the app-level pointer sink on change. While locked,
    /// the current mouse position is the lock point.
    pub fn pointer_lock_changed(&mut self, locked: bool) {
        let sink = {
            let mut b = self.backend.borrow_mut();
            if b.pointer_locked == locked {
                return;
            }
            b.pointer_locked = locked;
            if !locked {
                b.pointer_lock_requested = false;
            }
            b.pointer_sink.clone()
        };
        if locked && self.app_pointer_last.is_none() {
            self.app_pointer_last = Some(self.pointer);
        }
        if let Some(s) = sink {
            s.lock_changed(locked);
        }
    }

    /// Raw relative mouse motion. Delivered as an app-level `Move` with
    /// `dx`/`dy` at the lock point — only while locked (raw deltas also
    /// arrive when the cursor is elsewhere on screen).
    pub fn mouse_motion(&mut self, dx: f32, dy: f32) {
        if !self.backend.borrow().pointer_locked {
            return;
        }
        let at = self.app_pointer_last.unwrap_or(self.pointer);
        let ev = runtime_shared::pointer_input::AppPointerEvent {
            dx,
            dy,
            ..app_pointer::app_event(PointerPhase::Move, at, self.modifiers)
        };
        self.deliver_app_pointer(&ev);
    }

    /// Deliver a mouse button `Down`/`Up` to the app-level sink. Touch
    /// pointers (any id but `MOUSE`) and unnamed extra buttons are not
    /// delivered.
    fn app_pointer_button(&mut self, ev: &PointerEvent, phase: PointerPhase) -> PointerOutcome {
        if ev.id != PointerId::MOUSE {
            return PointerOutcome::Default;
        }
        let Some(button) = app_pointer::app_mouse_button(ev.button) else {
            return PointerOutcome::Default;
        };
        // While locked the position stays at the lock point.
        let at = if self.backend.borrow().pointer_locked {
            self.app_pointer_last.unwrap_or(ev.position)
        } else {
            self.app_pointer_last = Some(ev.position);
            ev.position
        };
        let app = runtime_shared::pointer_input::AppPointerEvent {
            button: Some(button),
            ..app_pointer::app_event(phase, at, self.modifiers)
        };
        self.deliver_app_pointer(&app)
    }

    /// Run the app-level pointer sink, if installed. The sink is cloned
    /// out in its own `let` so the backend borrow is released before
    /// listeners run (they may add/remove listeners, which re-enters
    /// `set_pointer_sink` through `try_borrow_mut` — same rule as
    /// [`Self::key`]).
    fn deliver_app_pointer(
        &mut self,
        ev: &runtime_shared::pointer_input::AppPointerEvent,
    ) -> PointerOutcome {
        let sink = self.backend.borrow().pointer_sink.clone();
        match sink {
            Some(s) => s.event(ev),
            None => PointerOutcome::Default,
        }
    }

    // ---------------- Internal -----------------------------------

    fn update_slider_drag(&self, node: &WgpuNode) {
        let backend = self.backend.borrow();
        let layout = node.borrow().layout;
        let frame = backend.layout.frame_of(layout);
        let frame_x = absolute_origin(&backend, node).0;
        let frame_w = frame.width;
        let (min, max, step, on_change) = match &node.borrow().kind {
            NodeKind::Slider {
                min,
                max,
                step,
                on_change,
                ..
            } => (*min, *max, *step, on_change.clone()),
            _ => return,
        };
        drop(backend);
        let v = slider_value_from_pointer(self.pointer.0, frame_x, frame_w, min, max, step);
        on_change(v);
    }
}

/// Time (ms) to crossfade the Button press visual on press
/// down. Short and snappy — `UIKit`'s default highlight is
/// near-instant; we go just slow enough to feel intentional.
const BUTTON_PRESS_DOWN_MS: u32 = 80;
/// Time (ms) to crossfade the Button press visual on release.
/// Longer than the down-crossfade so the highlight has a
/// satisfying decay — Material's recommendation for state-layer
/// fade-out is ~150 ms.
const BUTTON_PRESS_UP_MS: u32 = 150;

/// Push a state bit toggle through the node's framework-supplied
/// setter, if one is installed (no-op otherwise — the setter is
/// only attached when the stylesheet has state overlays).
///
/// For `PRESSED` on a `Button`, also drive the
/// [`AnimProperty::PressProgress`] tween so the skin's
/// `button_press_visual(t)` paint hook sees a smooth 0→1 (down)
/// or 1→0 (up) instead of a snap. The animator's `tick` keeps
/// the host re-rendering until the tween settles.
fn set_state(backend: &Rc<RefCell<WgpuBackend>>, node: &WgpuNode, bit: StateBits, on: bool) {
    let setter = node.borrow().state_setter.clone();
    if let Some(setter) = setter {
        setter(bit, on);
    }
    if bit == StateBits::PRESSED && matches!(node.borrow().kind, NodeKind::Button { .. }) {
        let layout = node.borrow().layout;
        let (target, duration) = if on {
            (1.0, BUTTON_PRESS_DOWN_MS)
        } else {
            (0.0, BUTTON_PRESS_UP_MS)
        };
        backend.borrow_mut().animator.animate(
            crate::animation::TweenKey::new(layout, crate::animation::AnimProperty::PressProgress),
            target,
            0.0,
            duration,
            runtime_shared::Easing::EaseOut,
            Instant::now(),
        );
        crate::scheduler::request_redraw();
    }
}

/// Fire the captured release action for a click press. Toggle
/// reads the node's *current* value at fire time so an external
/// signal flip during the press doesn't cause a wrong-direction
/// toggle.
fn fire_release(node: &WgpuNode, action: ReleaseAction) {
    match action {
        ReleaseAction::Fire(cb) => cb(),
        ReleaseAction::FlipToggle(cb) => {
            let current = match &node.borrow().kind {
                NodeKind::Toggle { value, .. } => *value,
                _ => return,
            };
            cb(!current);
        }
    }
}

// ---------------------------------------------------------------------------
// Free-standing helpers shared with the renderer walk in `app.rs`.
// ---------------------------------------------------------------------------

enum HitAction {
    Click(Rc<dyn Fn()>),
    /// A `PressActivation::Down` pressable: fire now, at the down.
    FireOnDown(Rc<dyn Fn()>),
    ToggleFlip {
        on_change: Rc<dyn Fn(bool)>,
    },
    SliderJump {
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
    },
    FocusInput,
    Nothing,
}

/// Whether `node` is `scope` or one of its descendants (full `children`
/// walk — called once per primary press, at human cadence).
fn subtree_contains(scope: &WgpuNode, node: &WgpuNode) -> bool {
    if Rc::ptr_eq(scope, node) {
        return true;
    }
    scope.borrow().children.iter().any(|c| subtree_contains(c, node))
}

fn pick_action(node: &WgpuNode) -> HitAction {
    // A disabled node is inert to the pointer: no press / PRESSED state,
    // no toggle flip, no slider jump, and — the regression this guards —
    // no input focus (which would raise the keyboard and route keys to a
    // field the framework has disabled). The vocabulary's own press block
    // and edit gate are a second line, not a substitute: they cannot stop
    // the focus or the keyboard.
    if node.borrow().disabled {
        return HitAction::Nothing;
    }
    match &node.borrow().kind {
        NodeKind::Pressable { on_click, activation: PressActivation::Down } => {
            HitAction::FireOnDown(on_click.clone())
        }
        NodeKind::Pressable { on_click, activation: PressActivation::Release } => {
            HitAction::Click(on_click.clone())
        }
        NodeKind::Button { on_click, .. } => HitAction::Click(on_click.clone()),
        // A link activates like a release-mode pressable: on a release
        // over the node, cancelled by a drag-off (what a click on an
        // `<a>` and AppKit's link row do).
        NodeKind::Link { on_activate } => HitAction::Click(on_activate.clone()),
        NodeKind::Toggle { on_change, .. } => HitAction::ToggleFlip {
            on_change: on_change.clone(),
        },
        NodeKind::Slider {
            min,
            max,
            step,
            on_change,
            ..
        } => HitAction::SliderJump {
            min: *min,
            max: *max,
            step: *step,
            on_change: on_change.clone(),
        },
        NodeKind::TextInput { .. } | NodeKind::TextArea { .. } => HitAction::FocusInput,
        _ => HitAction::Nothing,
    }
}

/// Returns the innermost `ScrollView` containing `point`, or
/// `None`. Walks the tree the same way the renderer does — when
/// it enters a `ScrollView`, children are descended through
/// `point - offset` so a click at the user's cursor lines up
/// with the visually scrolled content.
/// Return the children of `node` that should receive pointer
/// events at this moment, in PAINT order — callers iterate it
/// reversed so the topmost-painted sibling is tried first. For
/// non-navigator nodes that's the full `children` Vec sorted the
/// way the renderer sorts it (`node::sort_into_paint_order`: static
/// `z_index`, sticky, animated `ZIndex`); for navigators it's only
/// the visible subset (stack: top of stack; tabs: active tab;
/// drawer: active body + sidebar-when-open, the sidebar last since
/// it paints in the overlay pass above the body).
///
/// Centralised here so every input traversal (hit_test,
/// scrollview lookup, touch responder chain) agrees on which
/// subtree is reachable. Without one source of truth, a tap
/// could miss a button on the visible screen yet still fire a
/// `touch_handler` on a covered one — the same propagation bug
/// that let spam-taps stack duplicate pushes through every
/// stacked home screen.
pub(crate) fn visible_children_for_input(node: &WgpuNode) -> Vec<WgpuNode> {
    let mut children = shown_children(node);
    // A hidden portal (its screen is behind the one shown) is not painted,
    // so no pointer path, overlay layer or scroll chain may reach it.
    children.retain(|c| !crate::node::is_hidden_portal(c));
    // A `display: none` subtree isn't painted either.
    children.retain(|c| !crate::node::is_display_none(c));
    children
}

/// Reports text-area selection moves on drop ([`Host::selection_report`]).
struct SelectionReport(Rc<RefCell<WgpuBackend>>);

impl Drop for SelectionReport {
    fn drop(&mut self) {
        crate::backend_impl::report_selection_changes(&self.0);
    }
}

/// What a phone shell's system keyboard looks like for the focused field
/// ([`Host::focused_soft_keyboard`]). Each shell maps it onto its platform's
/// own setting with the table the native backend uses (iOS
/// `backend_apple_core::keyboard_traits`, Android
/// `backend_android::editor_info_policy`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoftKeyboard {
    /// The layout (`text_input`'s `keyboard`).
    pub kind: KeyboardKind,
    /// What the return key says.
    pub return_key: ReturnKey,
    /// The field masks its text (`secure`): no suggestions, no learning.
    pub secure: bool,
    /// A text area: the return key types a line break unless
    /// `return_key` labels it as an action.
    pub multiline: bool,
}

/// `node` is a text input a screen share must not show
/// ([`Host::shows_sensitive_text`]).
fn is_sensitive_input(node: &WgpuNode, app: ContentSensitivity) -> bool {
    match &node.borrow().kind {
        NodeKind::TextInput { secure, content_sensitivity, .. } => match content_sensitivity.or(app) {
            ContentSensitivity::Sensitive => true,
            ContentSensitivity::NotSensitive => false,
            ContentSensitivity::Auto => *secure,
        },
        _ => false,
    }
}

/// A sensitive text input is on the painted tree under `node`.
fn shows_sensitive_input(node: &WgpuNode, app: ContentSensitivity) -> bool {
    is_sensitive_input(node, app) || visible_children_for_input(node).iter().any(|c| shows_sensitive_input(c, app))
}

/// The children the renderer walks: a navigator's active screen, a
/// drawer's body and open sidebar, every child of anything else.
fn shown_children(node: &WgpuNode) -> Vec<WgpuNode> {
    match &node.borrow().kind {
        NodeKind::Navigator { .. } => node.borrow().children.last().cloned().into_iter().collect(),
        NodeKind::TabNavigator { active_tab, .. } => {
            let idx = active_tab.get();
            node.borrow()
                .children
                .get(idx)
                .cloned()
                .into_iter()
                .collect()
        }
        NodeKind::DrawerNavigator {
            active_screen,
            sidebar,
            is_open,
            ..
        } => {
            // `active_screen` indexes into the *body* list — the
            // children vec with the sidebar filtered out. The
            // renderer applies the same filter (see
            // `Renderer::walk`'s DrawerNavigator arm), so without
            // matching it here we'd index past the wrong slot:
            // for a drawer that mounted a second body via
            // `Select`, children is `[body_a, sidebar, body_b]`
            // and `active_screen == 1` means `body_b` to the
            // renderer but would point at the sidebar here.
            let sidebar_rc = sidebar.borrow().clone();
            let body: Vec<WgpuNode> = node
                .borrow()
                .children
                .iter()
                .filter(|c| !sidebar_rc.as_ref().is_some_and(|s| Rc::ptr_eq(s, c)))
                .cloned()
                .collect();
            let idx = active_screen.get();
            let mut out: Vec<WgpuNode> = body.get(idx).cloned().into_iter().collect();
            // The drawer's tap-outside-to-close scrim hit-area
            // is dispatched separately via `header_hits`
            // (CloseDrawer); only the sidebar's own interactive
            // content needs to be in the walk here.
            if is_open.get() {
                if let Some(sb) = sidebar_rc {
                    out.push(sb);
                }
            }
            out
        }
        _ => {
            let mut children = node.borrow().children.clone();
            crate::node::sort_into_paint_order(&mut children, |c| c);
            children
        }
    }
}

/// [`visible_children_for_input`] without portals. A portal's content
/// paints in the overlay pass at the origin that pass placed it, above the
/// whole tree, so the in-flow walks below skip it and the entry points
/// ([`hit_test_at`], [`touch_path_at`], [`scroll_chain_at`]) try it first
/// as its own layer.
fn in_flow_children(node: &WgpuNode) -> Vec<WgpuNode> {
    let mut children = visible_children_for_input(node);
    children.retain(|c| portal_origin(c).is_none());
    children
}

/// The read-only texts the reader may select (`crate::text_select`), in
/// the order the page reads: tree order on the shown screens, then each
/// open overlay's, bottom layer first, as [`tab_stops`] orders fields. A
/// selection across texts covers the ones between its ends in this order.
pub(crate) fn selectable_texts(backend: &WgpuBackend) -> Vec<WgpuNode> {
    fn collect(node: &WgpuNode, path: &mut Vec<WgpuNode>, out: &mut Vec<WgpuNode>) {
        path.push(node.clone());
        if matches!(node.borrow().kind, NodeKind::Text { .. }) {
            if crate::text_select::selectable_text(path).is_some() {
                out.push(node.clone());
            }
        } else {
            for child in in_flow_children(node) {
                collect(&child, path, out);
            }
        }
        path.pop();
    }
    let mut texts = Vec::new();
    for root in &backend.roots {
        collect(root, &mut Vec::new(), &mut texts);
        for layer in overlay_layers(root).iter().rev() {
            collect(layer, &mut Vec::new(), &mut texts);
        }
    }
    texts
}

/// Whether `node` is a field with an input method's composition open.
fn field_composing(node: &WgpuNode) -> bool {
    matches!(&node.borrow().kind, NodeKind::TextInput { edit, .. } | NodeKind::TextArea { edit, .. } if edit.composing())
}

/// The fields Tab moves among, in order. A stop is a `text_input` or
/// `text_area` that is enabled, takes pointer events and is laid out at a
/// size (a `display: none` subtree lays out at zero), on a screen that is
/// shown. The order is the author's tree order, as on web (DOM order), the
/// iOS backend and GTK; an open overlay's fields come after the tree's,
/// bottom layer first, where a web portal's content sits at the end of
/// `<body>`. Pressables are not stops: on the GPU host only text fields
/// take keyboard focus.
pub(crate) fn tab_stops(backend: &WgpuBackend) -> Vec<WgpuNode> {
    fn collect(backend: &WgpuBackend, node: &WgpuNode, inherited: PointerEvents, out: &mut Vec<WgpuNode>) {
        let pointer_events = effective_pointer_events(node, inherited);
        let field = matches!(node.borrow().kind, NodeKind::TextInput { .. } | NodeKind::TextArea { .. });
        // A focusable view is a stop, and so are the fields inside it.
        if node.borrow().focusable {
            let frame = backend.layout.frame_of(node.borrow().layout);
            if !node.borrow().disabled && pointer_events != PointerEvents::None && frame.width > 0.0 && frame.height > 0.0 {
                out.push(node.clone());
            }
        }
        if field {
            let frame = backend.layout.frame_of(node.borrow().layout);
            if !node.borrow().disabled && pointer_events != PointerEvents::None && frame.width > 0.0 && frame.height > 0.0 {
                out.push(node.clone());
            }
            return;
        }
        for child in in_flow_children(node) {
            collect(backend, &child, pointer_events, out);
        }
    }
    let mut stops = Vec::new();
    for root in &backend.roots {
        collect(backend, root, PointerEvents::Auto, &mut stops);
        for layer in overlay_layers(root).iter().rev() {
            let inherited = effective_pointer_events(layer, PointerEvents::Auto);
            for child in in_flow_children(layer) {
                collect(backend, &child, inherited, &mut stops);
            }
        }
    }
    stops
}

/// Scroll `node`'s innermost enclosing scroll view the least distance
/// that shows the whole of it (its top, when it is taller than the
/// view), as a browser scrolls a field focused by Tab into view. Moves
/// through the scroll view's handle, so `on_scroll` hears it.
fn reveal_in_scroll_view(backend: &Rc<RefCell<WgpuBackend>>, node: &WgpuNode) {
    let target = {
        let b = backend.borrow();
        let Some(root) = b.roots.iter().find(|r| !crate::backend_impl::focus_chain(std::slice::from_ref(r), node).is_empty()) else {
            return;
        };
        let chain = crate::backend_impl::focus_chain(std::slice::from_ref(root), node);
        let Some(sv_at) = chain.iter().rposition(|n| matches!(n.borrow().kind, NodeKind::ScrollView { .. })) else {
            return;
        };
        let sv = chain[sv_at].clone();
        // The field's frame relative to the scroll view's content: the
        // sum of the frames between them, with any nested scroll offset.
        let (mut x, mut y) = (0.0f32, 0.0f32);
        for n in &chain[sv_at + 1..] {
            let f = b.layout.frame_of(n.borrow().layout);
            x += f.x;
            y += f.y;
            if !Rc::ptr_eq(n, node) {
                if let NodeKind::ScrollView { offset_x, offset_y, .. } = &n.borrow().kind {
                    x -= *offset_x;
                    y -= *offset_y;
                }
            }
        }
        let field = b.layout.frame_of(node.borrow().layout);
        let view = b.layout.frame_of(sv.borrow().layout);
        let (offset_x, offset_y) = match &sv.borrow().kind {
            NodeKind::ScrollView { offset_x, offset_y, .. } => (*offset_x, *offset_y),
            _ => return,
        };
        let reveal = |offset: f32, start: f32, len: f32, span: f32| {
            if start < offset || len > span {
                start
            } else if start + len > offset + span {
                start + len - span
            } else {
                offset
            }
        };
        let to = (reveal(offset_x, x, field.width, view.width), reveal(offset_y, y, field.height, view.height));
        if to == (offset_x, offset_y) {
            return;
        }
        (sv, to)
    };
    let (sv, (x, y)) = target;
    use runtime_shared::primitives::scroll_view::ScrollViewOps;
    crate::handles::WGPU_SCROLL_VIEW_OPS.scroll_to(&sv, x, y);
}

/// Where the overlay pass placed `node`'s content last frame, when `node`
/// is a portal.
fn portal_origin(node: &WgpuNode) -> Option<(f32, f32)> {
    match &node.borrow().kind {
        NodeKind::Portal { origin, .. } => Some(origin.get()),
        _ => None,
    }
}

/// The portals reachable from `root` (on the visible screens only, the
/// subtrees the renderer walks), topmost first: paint order reversed, a
/// portal opened inside another after it.
fn overlay_layers(root: &WgpuNode) -> Vec<WgpuNode> {
    fn collect(node: &WgpuNode, out: &mut Vec<WgpuNode>) {
        for child in visible_children_for_input(node) {
            if portal_origin(&child).is_some() {
                out.push(child.clone());
            }
            collect(&child, out);
        }
    }
    let mut layers = Vec::new();
    collect(root, &mut layers);
    crate::node::sort_into_paint_order(&mut layers, |n| n);
    layers.reverse();
    layers
}

/// Does the overlay `layer` own `point`? True when the point is over one
/// of its content children that takes pointer events. An overlay owns the
/// points over its content even where that content is not interactive (a
/// menu's padding, a dialog card's body): those must not reach the
/// screen painted beneath it.
fn layer_claims(backend: &WgpuBackend, layer: &WgpuNode, point: (f32, f32)) -> bool {
    let (ox, oy) = portal_origin(layer).unwrap_or_default();
    let inherited = effective_pointer_events(layer, PointerEvents::Auto);
    // An opted-in card's padding owns the point even when its wrapper
    // passes clicks through. Use the responder walk's claim result with
    // no handlers to collect, so the empty path never allocates.
    in_flow_children(layer).iter().rev().any(|child| {
        collect_path_inherited::<()>(backend, child, ox, oy, point, &mut Vec::new(), inherited, |_| None)
    })
}

/// The interactive node a pointer at `point` reaches: the open overlays
/// first, topmost down, then the tree under `root`. Every pointer path
/// resolves its target here, so a Modal's buttons, a command palette's
/// rows and an overlay's Dismiss backdrop answer clicks like any other.
pub(crate) fn hit_test_at(
    backend: &WgpuBackend,
    root: &WgpuNode,
    point: (f32, f32),
) -> Option<(WgpuNode, f32, f32, f32, f32)> {
    for layer in overlay_layers(root) {
        let (ox, oy) = portal_origin(&layer).unwrap_or_default();
        let inherited = effective_pointer_events(&layer, PointerEvents::Auto);
        for child in in_flow_children(&layer).iter().rev() {
            if let Some(hit) = hit_test_inherited(backend, child, ox, oy, point, inherited) {
                return Some(hit);
            }
        }
        if layer_claims(backend, &layer, point) {
            return None;
        }
    }
    hit_test_node(backend, root, 0.0, 0.0, point)
}

/// The touch-responder path at `point`, overlays first (see
/// [`hit_test_at`]). An overlay's path starts at its content: handlers on
/// the portal's in-tree ancestors do not see a touch on the overlay, as
/// on the native backends, which mount it in its own window-level view.
pub(crate) fn touch_path_at(
    backend: &WgpuBackend,
    root: &WgpuNode,
    point: (f32, f32),
    out: &mut Vec<TouchPathEntry>,
) {
    path_at(backend, root, point, out, pick_touch)
}

/// The `on_wheel` responder path at `point`, overlays first, resolved
/// exactly as [`touch_path_at`] resolves a touch's.
pub(crate) fn wheel_path_at(
    backend: &WgpuBackend,
    root: &WgpuNode,
    point: (f32, f32),
    out: &mut Vec<WheelPathEntry>,
) {
    path_at(backend, root, point, out, pick_wheel)
}

fn path_at<H: Clone>(
    backend: &WgpuBackend,
    root: &WgpuNode,
    point: (f32, f32),
    out: &mut Vec<ResponderEntry<H>>,
    pick: PickHandler<H>,
) {
    for layer in overlay_layers(root) {
        let (ox, oy) = portal_origin(&layer).unwrap_or_default();
        let inherited = effective_pointer_events(&layer, PointerEvents::Auto);
        for child in in_flow_children(&layer).iter().rev() {
            if collect_path_inherited(backend, child, ox, oy, point, out, inherited, pick) {
                return;
            }
        }
    }
    collect_path_inherited(backend, root, 0.0, 0.0, point, out, PointerEvents::Auto, pick);
}

/// One node on the path under a point ([`pointer_path_at`]).
/// The cursor for a pointer path (root first): the deepest node with a
/// `cursor` other than `Auto` wins. `Auto` over a text field is the
/// I-beam, as a browser's is over `<input>` and `<textarea>`; over a link
/// run of a styled text (`over_link`) it is the hand, as over an `<a>`;
/// anywhere else it is the arrow.
fn cursor_for(path: &[WgpuNode], over_link: bool) -> runtime_shared::Cursor {
    use runtime_shared::Cursor;
    for (i, node) in path.iter().enumerate().rev() {
        let n = node.borrow();
        match n.style.as_ref().and_then(|s| s.cursor) {
            Some(Cursor::Auto) | None => {}
            Some(c) => return c,
        }
        let deepest = i + 1 == path.len();
        if deepest && matches!(n.kind, NodeKind::TextInput { .. } | NodeKind::TextArea { .. }) {
            return Cursor::Text;
        }
        // Text the reader may select shows the I-beam, as a browser's
        // text does (`crate::text_select`).
        if deepest && !over_link && matches!(n.kind, NodeKind::Text { .. }) {
            drop(n);
            if crate::text_select::selectable_text(path).is_some() {
                return Cursor::Text;
            }
            continue;
        }
        if deepest && over_link {
            return Cursor::Pointer;
        }
    }
    Cursor::Default
}

/// The link target under `point` when `node` is a styled text with a link
/// handler (`TextOps::set_text_link_handler`) and the point is over one of
/// its link runs' glyphs. `origin` is the node's absolute top-left; the
/// text draws at its content box inside it (the renderer's rule).
fn link_target_at(backend: &WgpuBackend, node: &WgpuNode, origin: (f32, f32), point: (f32, f32)) -> Option<String> {
    let data = node.borrow();
    if data.link_handler.is_none() || !matches!(data.kind, NodeKind::Text { .. }) {
        return None;
    }
    let content = backend.layout.content_box_of(data.layout);
    let text = backend.text.borrow();
    text.link_at(data.layout, point.0 - origin.0 - content.x, point.1 - origin.1 - content.y)
        .map(str::to_string)
}

pub(crate) struct PathEntry {
    pub node: WgpuNode,
    /// The node's effective `pointer-events`: a `None` node is on the
    /// path only as the ancestor of one that takes the pointer.
    pub pointer_events: PointerEvents,
}

/// Every node under `point`, root first: the topmost node there and its
/// ancestors, the chain web's `:hover` and `:active` match. Overlays come
/// first and their path starts at their content, as in [`touch_path_at`].
/// The boundaries are [`hit_test_node`]'s: each node's drawn frame,
/// scroll offsets applied, the visible screen of a navigator only.
pub(crate) fn pointer_path_at(backend: &WgpuBackend, root: &WgpuNode, point: (f32, f32)) -> Vec<PathEntry> {
    let mut out = Vec::new();
    for layer in overlay_layers(root) {
        let (ox, oy) = portal_origin(&layer).unwrap_or_default();
        let inherited = effective_pointer_events(&layer, PointerEvents::Auto);
        for child in in_flow_children(&layer).iter().rev() {
            if collect_pointer_path(backend, child, ox, oy, point, &mut out, inherited) {
                return out;
            }
        }
    }
    collect_pointer_path(backend, root, 0.0, 0.0, point, &mut out, PointerEvents::Auto);
    out
}

/// [`pointer_path_at`]'s walk below `node`. `true` when the point is
/// claimed in this subtree; a `None` node claims only through a
/// descendant, so a miss under it leaves nothing of it on the path and
/// the caller's sibling walk reaches what is painted beneath.
fn collect_pointer_path(
    backend: &WgpuBackend,
    node: &WgpuNode,
    parent_x: f32,
    parent_y: f32,
    point: (f32, f32),
    out: &mut Vec<PathEntry>,
    inherited: PointerEvents,
) -> bool {
    let pointer_events = effective_pointer_events(node, inherited);
    let frame = backend.layout.frame_of(node.borrow().layout);
    let x = parent_x + frame.x;
    let y = parent_y + frame.y - node.borrow().keyboard_lift;
    let inside = point.0 >= x && point.0 <= x + frame.width && point.1 >= y && point.1 <= y + frame.height;
    if !inside {
        return false;
    }
    let mark = out.len();
    out.push(PathEntry { node: node.clone(), pointer_events });
    let (cx, cy) = match &node.borrow().kind {
        NodeKind::ScrollView { offset_x, offset_y, .. } => (x - *offset_x, y - *offset_y),
        _ => (x, y),
    };
    for child in in_flow_children(node).iter().rev() {
        if collect_pointer_path(backend, child, cx, cy, point, out, pointer_events) {
            return true;
        }
    }
    if pointer_events == PointerEvents::None || has_no_box(backend, node) {
        out.truncate(mark);
        return false;
    }
    true
}

/// A `display: contents` node (a reactive anchor: an `if`, `for` or other
/// reactive branch) draws no box of its own; its frame is its real
/// ancestor's box. It must not claim a point itself, or a reactive branch
/// mounted after its siblings would cover all of them: only a descendant
/// claims a point through it.
fn has_no_box(backend: &WgpuBackend, node: &WgpuNode) -> bool {
    backend.layout.is_contents(node.borrow().layout)
}

/// Tell `node` the mouse entered (`true`) or left it: its `HOVERED` state
/// and its `on_hover`.
fn hover_changed(node: &WgpuNode, entered: bool) {
    let (setter, handler) = {
        let n = node.borrow();
        (n.state_setter.clone(), n.hover_handler.clone())
    };
    if let Some(setter) = setter {
        setter(StateBits::HOVERED, entered);
    }
    if let Some(handler) = handler {
        handler(entered);
    }
}

/// The scroll views at `point`, innermost first: the chain a wheel or
/// drag walks outward through to find one that can move. Overlays come
/// first (see [`hit_test_at`]), and an overlay layer that claims the
/// point ends the chain, so a wheel over an overlay's list never
/// scrolls the screen beneath it.
fn scroll_chain_at(backend: &WgpuBackend, root: &WgpuNode, point: (f32, f32)) -> Vec<WgpuNode> {
    let mut chain = Vec::new();
    for layer in overlay_layers(root) {
        let (ox, oy) = portal_origin(&layer).unwrap_or_default();
        for child in in_flow_children(&layer).iter().rev() {
            if collect_scroll_chain(backend, child, ox, oy, point, &mut chain) {
                return chain;
            }
        }
        if layer_claims(backend, &layer, point) {
            return chain;
        }
    }
    collect_scroll_chain(backend, root, 0.0, 0.0, point, &mut chain);
    chain
}

/// Push the scroll views on the path to `point` under `node` onto
/// `out`, innermost first. Returns whether any was pushed.
fn collect_scroll_chain(
    backend: &WgpuBackend,
    node: &WgpuNode,
    parent_x: f32,
    parent_y: f32,
    point: (f32, f32),
    out: &mut Vec<WgpuNode>,
) -> bool {
    let frame = backend.layout.frame_of(node.borrow().layout);
    let x = parent_x + frame.x;
    let y = parent_y + frame.y - node.borrow().keyboard_lift;
    let inside =
        point.0 >= x && point.0 <= x + frame.width && point.1 >= y && point.1 <= y + frame.height;
    if !inside {
        return false;
    }
    // Descend children first so the innermost scrollview comes
    // first.
    let (child_origin, this_is_scroll) = match &node.borrow().kind {
        NodeKind::ScrollView {
            offset_x, offset_y, ..
        } => ((x - *offset_x, y - *offset_y), true),
        // A text area scrolls its lines, not children; it joins the
        // chain only while they overflow it, so one that fits passes a
        // wheel or drag straight to the scroller around it.
        NodeKind::TextArea { .. } => ((x, y), backend.text_area_scroll_max(node) > 0.0),
        _ => ((x, y), false),
    };
    let before = out.len();
    for child in in_flow_children(node).iter().rev() {
        if collect_scroll_chain(backend, child, child_origin.0, child_origin.1, point, out) {
            break;
        }
    }
    if this_is_scroll {
        out.push(node.clone());
    }
    out.len() > before
}

/// Whether `sv` can move its offset by `delta` along one axis
/// (`vertical`, else horizontal; content space, positive toward the
/// end): it scrolls on that axis and has room left that way.
fn can_scroll_toward(backend: &WgpuBackend, sv: &WgpuNode, vertical: bool, delta: f32) -> bool {
    if delta == 0.0 {
        return false;
    }
    let (offset, scrolls) = {
        let data = sv.borrow();
        let (Some(axis), Some((offset_x, offset_y))) = (scroll_axis_of(&data.kind), scroll_offset_of(&data.kind)) else {
            return false;
        };
        (if vertical { offset_y } else { offset_x }, axis_scrolls(axis, vertical))
    };
    if !scrolls {
        return false;
    }
    let (max_x, max_y) = scroll_max(backend, sv);
    let max = if vertical { max_y } else { max_x };
    if delta > 0.0 {
        offset < max - SCROLL_EDGE_EPSILON
    } else {
        offset > SCROLL_EDGE_EPSILON
    }
}

/// The axes a gesture with `delta` tries, main axis first: the larger
/// component's axis alone (a mostly-vertical trackpad swipe with a
/// little sideways drift must not latch a horizontal code block), or
/// both, vertical first, on an exact tie. `true` is vertical.
fn gesture_axes(delta: (f32, f32)) -> &'static [bool] {
    let (ax, ay) = (delta.0.abs(), delta.1.abs());
    if ay > ax {
        &[true]
    } else if ax > ay {
        &[false]
    } else {
        &[true, false]
    }
}

/// The scroll view a new gesture with offset-space `delta` moves: the
/// first in `chain` (innermost first) that can move along the
/// gesture's main axis in its direction. A scroller at its end, on the
/// other axis, or with nothing to scroll passes the gesture outward,
/// as the browsers chain a scroll to the nearest scrollable ancestor.
fn pick_scroll_target(backend: &WgpuBackend, chain: &[WgpuNode], delta: (f32, f32)) -> Option<WgpuNode> {
    for &vertical in gesture_axes(delta) {
        let d = if vertical { delta.1 } else { delta.0 };
        if let Some(sv) = chain.iter().find(|sv| can_scroll_toward(backend, sv, vertical, d)) {
            return Some(sv.clone());
        }
    }
    None
}

/// [`pick_scroll_target`] for a drag. When nothing can move that way,
/// the innermost scroller on the drag's main axis takes it anyway, so
/// the drag rubber-bands past the edge and springs back, as a touch
/// scroller does at its end.
fn pick_pan_target(backend: &WgpuBackend, chain: &[WgpuNode], delta: (f32, f32)) -> Option<WgpuNode> {
    pick_scroll_target(backend, chain, delta).or_else(|| {
        let vertical = gesture_axes(delta)[0];
        chain
            .iter()
            // A text area hard-clamps (`apply_scroll`), and so does a
            // scroll view with `bounces = false`: neither has an overshoot
            // to give, so the drag goes on to a scroller that does. One
            // whose content fits springs only with `always_bounce`.
            .find(|sv| match &sv.borrow().kind {
                NodeKind::ScrollView { axis, bounces, always_bounce, .. } => {
                    let (max_x, max_y) = scroll_max(backend, sv);
                    let fits = if vertical { max_y } else { max_x } <= SCROLL_EDGE_EPSILON;
                    axis_scrolls(*axis, vertical) && *bounces && (*always_bounce || !fits)
                }
                _ => false,
            })
            .cloned()
    })
}

/// Returns the deepest interactive node containing `point` along
/// with its absolute frame (x, y, w, h), or None.
///
/// A node takes the points inside its drawn frame and no others, as on
/// UIKit, AppKit, Android and the web. Not an enlarged touch target:
/// adjacent rows (a sidebar's 33px items) would overlap, and since
/// later siblings are tested first, a click near the bottom of one row
/// would land on the row below.
pub(crate) fn hit_test_node(
    backend: &WgpuBackend,
    node: &WgpuNode,
    parent_x: f32,
    parent_y: f32,
    point: (f32, f32),
) -> Option<(WgpuNode, f32, f32, f32, f32)> {
    hit_test_inherited(backend, node, parent_x, parent_y, point, PointerEvents::Auto)
}

/// The node's effective `pointer-events`: its own explicit value, else
/// the nearest ancestor's (CSS inheritance — the rule
/// `backend_apple_core::pointer_events_policy` applies on UIKit/AppKit).
/// The walks below thread `inherited` down instead of re-walking
/// ancestors per node.
fn effective_pointer_events(node: &WgpuNode, inherited: PointerEvents) -> PointerEvents {
    node.borrow()
        .style
        .as_ref()
        .and_then(|s| s.pointer_events)
        .unwrap_or(inherited)
}

/// [`hit_test_node`] with the inherited `pointer-events`. A node whose
/// effective value is `None` never answers the hit itself, but its
/// subtree is still walked so a descendant that opts back in with an
/// explicit `Auto` stays clickable. This is what keeps an always-mounted,
/// inert full-window scrim (idea-ui-nav's Drawer) from swallowing every
/// click on the content beneath it.
fn hit_test_inherited(
    backend: &WgpuBackend,
    node: &WgpuNode,
    parent_x: f32,
    parent_y: f32,
    point: (f32, f32),
    inherited: PointerEvents,
) -> Option<(WgpuNode, f32, f32, f32, f32)> {
    let pointer_events = effective_pointer_events(node, inherited);
    let frame = backend.layout.frame_of(node.borrow().layout);
    let x = parent_x + frame.x;
    // A `Translate` keyboard avoider takes taps where it is drawn.
    let y = parent_y + frame.y - node.borrow().keyboard_lift;
    let w = frame.width;
    let h = frame.height;

    let kind_matches = matches!(
        &node.borrow().kind,
        NodeKind::Pressable { .. }
            | NodeKind::Link { .. }
            | NodeKind::Button { .. }
            | NodeKind::Toggle { .. }
            | NodeKind::Slider { .. }
            | NodeKind::TextInput { .. }
            | NodeKind::TextArea { .. }
    );
    let inside = point.0 >= x && point.0 <= x + w && point.1 >= y && point.1 <= y + h;
    if !inside {
        return None;
    }
    // A styled text is interactive only over one of its link runs: the
    // rest of it lets the press reach what is beneath, as on web.
    let kind_matches = kind_matches || link_target_at(backend, node, (x, y), point).is_some();

    // When entering a ScrollView, descend with the scroll offset
    // applied so children's hit rects line up with what the user
    // sees on screen.
    let (child_origin_x, child_origin_y) = match &node.borrow().kind {
        NodeKind::ScrollView {
            offset_x, offset_y, ..
        } => (x - *offset_x, y - *offset_y),
        _ => (x, y),
    };

    // Children first (deeper hits beat shallow ones). For
    // navigator kinds we restrict the walk to the children that
    // are actually visible — every other child sits *underneath*
    // a fully-occluding screen, so a tap that misses the visible
    // screen's interactive content must NOT fall through to the
    // covered one. Without this gate, spam-tapping a button on
    // the home screen still mounts duplicates of the pushed
    // screen because home is hit-testable through whatever was
    // pushed on top of it.
    let visible_children = in_flow_children(node);
    for child in visible_children.iter().rev() {
        if let Some(hit) = hit_test_inherited(
            backend,
            child,
            child_origin_x,
            child_origin_y,
            point,
            pointer_events,
        ) {
            // A child reported its hit in *scrolled* coordinates;
            // they're still valid absolute logical-px positions for
            // the slider drag math etc., so just propagate.
            return Some(hit);
        }
    }

    if kind_matches && pointer_events != PointerEvents::None {
        // The slider value mapping reads this frame to map pointer
        // x → value along the visible track.
        Some((node.clone(), x, y, w, h))
    } else {
        None
    }
}

/// One entry on a responder path. Records the node carrying a handler
/// (`touch_handler` for [`TouchPathEntry`], `wheel_handler` for
/// [`WheelPathEntry`]) and its absolute origin (top-left,
/// window-relative) at the moment of hit-test. The dispatcher subtracts
/// `origin` from the window pointer position to produce node-local
/// coordinates.
pub(crate) struct ResponderEntry<H> {
    pub node: WgpuNode,
    pub handler: H,
    pub origin: (f32, f32),
}

/// A touch-responder path entry.
pub(crate) type TouchPathEntry = ResponderEntry<TouchHandler>;

/// A wheel-responder path entry (author `on_wheel`).
pub(crate) type WheelPathEntry = ResponderEntry<runtime_shared::WheelHandler>;

/// Which handler a responder path collects.
type PickHandler<H> = fn(&crate::node::NodeData) -> Option<&H>;

fn pick_touch(n: &crate::node::NodeData) -> Option<&TouchHandler> {
    n.touch_handler.as_ref()
}

fn pick_wheel(n: &crate::node::NodeData) -> Option<&runtime_shared::WheelHandler> {
    n.wheel_handler.as_ref()
}

fn pick_file_drop(n: &crate::node::NodeData) -> Option<&runtime_shared::FileDropHandler> {
    n.file_drop_handler.as_ref()
}

/// An `on_file_drop` path entry.
pub(crate) type FileDropPathEntry = ResponderEntry<runtime_shared::FileDropHandler>;

/// The `on_file_drop` path at `point`, overlays first, resolved as
/// [`touch_path_at`] resolves a touch's.
pub(crate) fn file_drop_path_at(
    backend: &WgpuBackend,
    root: &WgpuNode,
    point: (f32, f32),
    out: &mut Vec<FileDropPathEntry>,
) {
    path_at(backend, root, point, out, pick_file_drop)
}

/// Walks from `root` down to the leaf at `point`, collecting every
/// node along the path whose `touch_handler` is `Some`. Returned in
/// **root-first** order — the dispatcher iterates in reverse for the
/// deepest-first responder-chain bubble.
///
/// Returns an empty vec if `point` is outside the root or no ancestor
/// on the path subscribed. The "deepest hit" boundary matches
/// `hit_test_node`'s: each node's drawn frame.
pub(crate) fn collect_touch_path(
    backend: &WgpuBackend,
    node: &WgpuNode,
    parent_x: f32,
    parent_y: f32,
    point: (f32, f32),
    out: &mut Vec<TouchPathEntry>,
) -> bool {
    collect_touch_path_inherited(backend, node, parent_x, parent_y, point, out, PointerEvents::Auto)
}

/// [`collect_touch_path`] with the inherited `pointer-events`: a node
/// whose effective value is `None` contributes no responder (its
/// `touch_handler` is skipped) but its subtree is still walked, the same
/// rule [`hit_test_inherited`] applies.
fn collect_touch_path_inherited(
    backend: &WgpuBackend,
    node: &WgpuNode,
    parent_x: f32,
    parent_y: f32,
    point: (f32, f32),
    out: &mut Vec<TouchPathEntry>,
    inherited: PointerEvents,
) -> bool {
    collect_path_inherited(backend, node, parent_x, parent_y, point, out, inherited, pick_touch)
}

/// The responder path at `point` for whichever handler `pick` reads:
/// the walk [`collect_touch_path_inherited`] documents, shared by the
/// touch and wheel paths so both resolve the same nodes.
#[allow(clippy::too_many_arguments)]
fn collect_path_inherited<H: Clone>(
    backend: &WgpuBackend,
    node: &WgpuNode,
    parent_x: f32,
    parent_y: f32,
    point: (f32, f32),
    out: &mut Vec<ResponderEntry<H>>,
    inherited: PointerEvents,
    pick: PickHandler<H>,
) -> bool {
    let pointer_events = effective_pointer_events(node, inherited);
    let frame = backend.layout.frame_of(node.borrow().layout);
    let x = parent_x + frame.x;
    let y = parent_y + frame.y - node.borrow().keyboard_lift;
    let w = frame.width;
    let h = frame.height;
    let inside = point.0 >= x && point.0 <= x + w && point.1 >= y && point.1 <= y + h;
    if !inside {
        return false;
    }

    // Record self before recursing so the returned vec is root-first.
    // The handler clone is the only allocation per path step — fine on
    // touch-down which happens at human cadence.
    let self_entry = pick(&node.borrow())
        .filter(|_| pointer_events != PointerEvents::None)
        .map(|h| ResponderEntry {
            node: node.clone(),
            handler: h.clone(),
            origin: (x, y),
        });
    if let Some(entry) = self_entry {
        out.push(entry);
    }

    // Descend with ScrollView offset applied so children's frames
    // line up with what's visible — mirrors `hit_test_node`.
    let (child_origin_x, child_origin_y) = match &node.borrow().kind {
        NodeKind::ScrollView {
            offset_x, offset_y, ..
        } => (x - *offset_x, y - *offset_y),
        _ => (x, y),
    };
    let children = in_flow_children(node);
    for child in children.iter().rev() {
        if collect_path_inherited(
            backend,
            child,
            child_origin_x,
            child_origin_y,
            point,
            out,
            pointer_events,
            pick,
        ) {
            return true;
        }
    }
    // A `None` node is transparent, and a box-less anchor is not there
    // at all: unless a descendant claimed the point, report a miss so the
    // caller's sibling walk reaches the content painted beneath it.
    pointer_events != PointerEvents::None && !has_no_box(backend, node)
}

/// Process-monotonic timestamp in nanoseconds. Suitable for
/// computing velocity / inter-event durations in [`TouchEvent`];
/// the epoch is arbitrary (lazily fixed at first call). Not a
/// wall-clock time.
fn monotonic_ns() -> u64 {
    // The installed monotonic source's epoch is already fixed for the
    // process, so its reading is the timestamp.
    Instant::now().as_micros().saturating_mul(1_000)
}

/// Absolute (window-relative) origin of `node`'s top-left corner.
/// Walks the layout tree from each root; returns `(0, 0)` if the
/// node isn't reachable (which would be a bug — touch handlers
/// only fire on mounted nodes). Used by the touch dispatcher to
/// translate window-space pointer positions into node-local
/// coordinates per event, so layout shifts between events don't
/// hand the handler stale-origin moves.
pub(crate) fn absolute_origin(backend: &WgpuBackend, node: &WgpuNode) -> (f32, f32) {
    let target = node.borrow().layout;
    for root in &backend.roots {
        let mut out = (0.0, 0.0);
        if walk_for_origin(backend, root, target, (0.0, 0.0), &mut out) {
            return out;
        }
    }
    (0.0, 0.0)
}

fn walk_for_origin(
    backend: &WgpuBackend,
    node: &WgpuNode,
    target: LayoutNode,
    parent: (f32, f32),
    out: &mut (f32, f32),
) -> bool {
    let frame = backend.layout.frame_of(node.borrow().layout);
    let here = (parent.0 + frame.x, parent.1 + frame.y - node.borrow().keyboard_lift);
    if node.borrow().layout == target {
        *out = here;
        return true;
    }
    // Same scroll-offset descent rule as hit-test so coordinates
    // line up with what the user sees on screen.
    let (child_parent_x, child_parent_y) = match &node.borrow().kind {
        NodeKind::ScrollView {
            offset_x, offset_y, ..
        } => (here.0 - *offset_x, here.1 - *offset_y),
        // A portal's content sits where the overlay pass placed it.
        NodeKind::Portal { origin, .. } => origin.get(),
        _ => here,
    };
    let children: Vec<WgpuNode> = node.borrow().children.clone();
    for child in &children {
        if walk_for_origin(
            backend,
            child,
            target,
            (child_parent_x, child_parent_y),
            out,
        ) {
            return true;
        }
    }
    false
}

/// Total extent (width, height) of `sv`'s laid-out content in the
/// scrollview's local content space. Used both for clamping scroll
/// offsets and for sizing the scrollbar thumbs. Delegates to the
/// shared [`LayoutTree::scroll_content_extent`](runtime_layout::LayoutTree::scroll_content_extent),
/// which reads the `overflow: scroll` axes `create_scroll_view_impl`
/// set. Descendants outside hoisted portals count (a wide
/// row inside a stretched content column still extends a horizontal
/// or two-axis scroller), unclipped on each scrolling axis and clipped
/// to the frame on a non-scrolling one.
pub(crate) fn scrollview_content_extent(backend: &WgpuBackend, sv: &WgpuNode) -> (f32, f32) {
    backend.layout.scroll_content_extent(sv.borrow().layout)
}

// A scroller is what the wheel, a drag and momentum move: a scroll view,
// or a text area, vertically through its lines (`EditState::scroll_y`),
// as a browser's `<textarea>` held at its max height scrolls inside its
// box. These read and move either the same way.

/// The axes a scroller moves along; `None` for any other node.
fn scroll_axis_of(kind: &NodeKind) -> Option<runtime_shared::ScrollAxis> {
    match kind {
        NodeKind::ScrollView { axis, .. } => Some(*axis),
        NodeKind::TextArea { .. } => Some(runtime_shared::ScrollAxis::Vertical),
        _ => None,
    }
}

/// Whether a scroller on `axis` moves along one axis (`vertical`, else
/// horizontal).
fn axis_scrolls(axis: runtime_shared::ScrollAxis, vertical: bool) -> bool {
    match axis {
        runtime_shared::ScrollAxis::Vertical => vertical,
        runtime_shared::ScrollAxis::Horizontal => !vertical,
        runtime_shared::ScrollAxis::Both => true,
    }
}

/// A scroller's offset `(x, y)` in content space; `None` for any other
/// node.
fn scroll_offset_of(kind: &NodeKind) -> Option<(f32, f32)> {
    match kind {
        NodeKind::ScrollView { offset_x, offset_y, .. } => Some((*offset_x, *offset_y)),
        NodeKind::TextArea { edit, .. } => Some((0.0, edit.scroll_y.get())),
        _ => None,
    }
}

/// Set a scroller's offset as is (no clamp); a no-op on any other node.
fn set_scroll_offset(kind: &mut NodeKind, (x, y): (f32, f32)) {
    match kind {
        NodeKind::ScrollView { offset_x, offset_y, .. } => {
            *offset_x = x;
            *offset_y = y;
        }
        NodeKind::TextArea { edit, .. } => edit.scroll_y.set(y),
        _ => {}
    }
}

/// How far a scroller's offset can go on each axis: a scroll view's
/// content past its frame, a text area's lines past its content box.
fn scroll_max(backend: &WgpuBackend, sv: &WgpuNode) -> (f32, f32) {
    if matches!(sv.borrow().kind, NodeKind::TextArea { .. }) {
        return (0.0, backend.text_area_scroll_max(sv));
    }
    let frame = backend.layout.frame_of(sv.borrow().layout);
    let extent = scrollview_content_extent(backend, sv);
    ((extent.0 - frame.width).max(0.0), (extent.1 - frame.height).max(0.0))
}

/// Locate the absolute `(y, height)` of the node with layout id
/// `target`, plus the innermost `ScrollView` ancestor enclosing
/// it. Returns `None` if the target isn't in the tree. Single
/// pre-order walk, applies scroll offsets so the returned y is
/// the user's-eye position (matching `walk` in the renderer).
fn find_input_in_scrollview(
    backend: &WgpuBackend,
    node: &WgpuNode,
    target: LayoutNode,
    parent_x: f32,
    parent_y: f32,
    enclosing_sv: Option<WgpuNode>,
) -> Option<(f32, f32, WgpuNode)> {
    let frame = backend.layout.frame_of(node.borrow().layout);
    let x = parent_x + frame.x;
    let y = parent_y + frame.y - node.borrow().keyboard_lift;

    if node.borrow().layout == target {
        return enclosing_sv.map(|sv| (y, frame.height, sv));
    }

    // Descend with scroll offset applied + scrollview tracking.
    let (child_x, child_y, new_enclosing) = match &node.borrow().kind {
        NodeKind::ScrollView {
            offset_x, offset_y, ..
        } => (x - *offset_x, y - *offset_y, Some(node.clone())),
        _ => (x, y, enclosing_sv),
    };
    let children = node.borrow().children.clone();
    for c in &children {
        if let Some(found) =
            find_input_in_scrollview(backend, c, target, child_x, child_y, new_enclosing.clone())
        {
            return Some(found);
        }
    }
    None
}

/// iOS rubber-band saturation. `v` is the raw offset, `[min,
/// max]` the valid range, `span` the scrollview's main-axis
/// size. Inside the range, returns `v` unchanged. Past either
/// bound, damps the overshoot with `overshoot / (1 + overshoot
/// * resistance / span)` — a hyperbolic saturation that lets
/// the user drag arbitrarily far while the visible motion
/// shrinks asymptotically.
fn rubberband(v: f32, min: f32, max: f32, span: f32) -> f32 {
    if v >= min && v <= max {
        return v;
    }
    let (bound, overshoot, sign) = if v < min {
        (min, min - v, -1.0)
    } else {
        (max, v - max, 1.0)
    };
    let damped = overshoot / (1.0 + overshoot * SCROLL_RUBBERBAND_RESISTANCE / span.max(1.0));
    bound + sign * damped
}

/// Tiny easing-curve helper for the keyboard slide. The full
/// animation engine has the same suite (`animation::Animator`),
/// but the keyboard's animation isn't node-bound so it lives on
/// `Host` directly; this is the matching curve evaluator.
fn ease(easing: Easing, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match easing {
        Easing::Linear => t,
        Easing::EaseIn => t * t,
        Easing::EaseOut => {
            let inv = 1.0 - t;
            1.0 - inv * inv * inv
        }
        Easing::EaseInOut => {
            if t < 0.5 {
                2.0 * t * t
            } else {
                let f = -2.0 * t + 2.0;
                1.0 - f * f * 0.5
            }
        }
        // CSS default ≈ ease-out cubic; close enough here.
        Easing::Ease => {
            let inv = 1.0 - t;
            1.0 - inv * inv * inv
        }
        Easing::CubicBezier(_, _, _, _) => t,
    }
}

// ---------------------------------------------------------------------------
// EventSink — the formal contract a native shell drives this
// render backend through. Every method delegates to the
// matching inherent fn on `Host` (the bodies above) so we keep
// one source of truth for the actual behavior.
// ---------------------------------------------------------------------------

impl EventSink for Host {
    fn pointer_down(&mut self, ev: PointerEvent) {
        Host::pointer_down(self, ev)
    }
    fn pointer_move(&mut self, ev: PointerEvent) {
        Host::pointer_move(self, ev)
    }
    fn pointer_up(&mut self, ev: PointerEvent) {
        Host::pointer_up(self, ev)
    }
    fn pointer_cancel(&mut self) {
        Host::pointer_cancel(self)
    }
    fn pointer_left(&mut self) {
        Host::pointer_left(self)
    }
    fn scroll(&mut self, ev: ScrollEvent) {
        Host::scroll(self, ev)
    }
    fn gesture(&mut self, ev: GestureEvent) {
        Host::gesture(self, ev)
    }
    fn key(&mut self, ev: &KeyEvent) -> bool {
        Host::key(self, ev)
    }
    fn focus_lost(&mut self) {
        Host::focus_lost(self)
    }
    fn mouse_motion(&mut self, dx: f32, dy: f32) {
        Host::mouse_motion(self, dx, dy)
    }
    fn modifiers_changed(&mut self, modifiers: render_api::KeyModifiers) {
        Host::modifiers_changed(self, modifiers)
    }
    fn focus_gained(&mut self) {
        Host::focus_gained(self)
    }
    fn app_visibility(&mut self, visible: bool) {
        Host::app_visibility(self, visible)
    }
    fn pointer_lock_changed(&mut self, locked: bool) {
        Host::pointer_lock_changed(self, locked)
    }
    fn set_viewport(&mut self, w: f32, h: f32) {
        Host::set_viewport(self, w, h)
    }
    fn tick(&mut self) -> bool {
        Host::tick(self)
    }
}

/// Map a pointer x position to a slider value, honoring optional
/// step quantization.
fn slider_value_from_pointer(
    point_x: f32,
    frame_x: f32,
    frame_w: f32,
    min: f32,
    max: f32,
    step: Option<f32>,
) -> f32 {
    let inset = SLIDER_THUMB_SIZE * 0.5;
    let track_x = frame_x + inset;
    let track_w = (frame_w - inset * 2.0).max(1.0);
    let t = ((point_x - track_x) / track_w).clamp(0.0, 1.0);
    let raw = min + t * (max - min);
    match step {
        Some(s) if s > 0.0 => {
            let steps = ((raw - min) / s).round();
            (min + steps * s).clamp(min, max)
        }
        _ => raw,
    }
}

/// Report an app-situation change from a platform callback and queue the
/// world flush that commits it into author signals (same post-event
/// flush the input sinks queue).
fn report_app_state(change: runtime_shared::app_state::AppStateChange) {
    runtime_shared::app_state::report(change);
    crate::newcore::schedule_flush();
}

/// Feed the app-wide `user_activity()` heartbeat
/// (`runtime_shared::user_activity`) and queue the flush that commits it
/// when it ticked (a throttled report changes nothing).
///
/// Called at the top of [`Host::pointer_down`], [`Host::scroll`] and (for
/// presses) [`Host::key`]: those are the one seam every GPU shell's input
/// enters through (`EventSink` delegates to them), so winit desktop, the
/// web canvas host, the mobile GPU hosts and any future shell all report
/// without per-shell code. It runs BEFORE the app-level sinks so a press
/// or wheel a listener claims with `PreventDefault` still counts —
/// observe-only, it never changes what happens to the event.
fn report_user_activity() {
    if runtime_shared::user_activity::report() {
        crate::newcore::schedule_flush();
    }
}

fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// What `clicks` presses at `index` select: nothing (a caret) for one, the
/// word for two, the line for three. A password has no words to show:
/// a double-click selects all of it, as a browser's password field does.
fn click_range(value: &str, index: usize, clicks: u8, secure: bool) -> std::ops::Range<usize> {
    match clicks {
        1 => index..index,
        _ if secure => 0..value.len(),
        2 => crate::text_edit::word_at(value, index),
        _ => crate::text_edit::paragraph_at(value, index),
    }
}

/// Convert a render-API [`KeyEvent`] into the framework's app-level
/// [`AppKeyEvent`](runtime_shared::primitives::key::AppKeyEvent) (Web
/// `KeyboardEvent.key` / `.code` vocabulary). Named keys map to their Web
/// names; `Character` / `Unknown` use the event's `text` payload (so
/// `+`/`-`/`=`, letters and `" "` are themselves). `code` and `repeat` pass
/// through from the shell.
fn app_key_event(event: &KeyEvent) -> runtime_shared::primitives::key::AppKeyEvent {
    use runtime_shared::primitives::key::{AppKeyEvent, KeyPhase};
    AppKeyEvent {
        phase: if event.pressed { KeyPhase::Down } else { KeyPhase::Up },
        key: web_key_name(event),
        code: event.code.clone(),
        repeat: event.pressed && event.repeat,
        shift: event.modifiers.shift,
        ctrl: event.modifiers.ctrl,
        alt: event.modifiers.alt,
        meta: event.modifiers.meta,
    }
}

/// Web `KeyboardEvent.key` for a render-API key.
fn web_key_name(event: &KeyEvent) -> String {
    let named = match event.key {
        Key::ArrowLeft => "ArrowLeft",
        Key::ArrowRight => "ArrowRight",
        Key::ArrowUp => "ArrowUp",
        Key::ArrowDown => "ArrowDown",
        Key::Enter => "Enter",
        Key::Backspace => "Backspace",
        Key::Delete => "Delete",
        Key::Escape => "Escape",
        Key::Tab => "Tab",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::Insert => "Insert",
        Key::Shift => "Shift",
        Key::Control => "Control",
        Key::Alt => "Alt",
        Key::Meta => "Meta",
        Key::CapsLock => "CapsLock",
        Key::F(n) => return format!("F{n}"),
        Key::Character | Key::Unknown => {
            return match event.text.as_deref() {
                Some(t) if !t.is_empty() => t.to_string(),
                _ => key_from_code(&event.code, event.modifiers.shift),
            }
        }
    };
    named.to_string()
}

/// `key` for a character press the shell delivered with no text. winit
/// does that for Ctrl/Cmd chords (the OS produces no character), which left
/// `key == ""` here while every other backend reports `"s"` for Ctrl+S —
/// app shortcuts matched on `key` silently never fired on wgpu. Derived
/// from the physical code (US layout, the same fallback Android uses when
/// its `unicodeChar` is 0). App-level event only: the focused-input path
/// keeps using `text`, so a chord still types nothing into a field.
fn key_from_code(code: &str, shift: bool) -> String {
    if let Some(letter) = code.strip_prefix("Key").filter(|l| l.len() == 1) {
        return if shift { letter.to_string() } else { letter.to_ascii_lowercase() };
    }
    if let Some(digit) = code.strip_prefix("Digit").filter(|d| d.len() == 1) {
        return digit.to_string();
    }
    if code == "Space" {
        return " ".to_string();
    }
    String::new()
}

/// `Key::Character` resolves through the event's `text` payload
/// (e.g. winit hands us `"a"` for an A keypress); the other
/// keys map to their fixed [`keyboard::KeyAction`] variants.
fn label_for_key_event(skin: &dyn Painter, keyboard: SoftKeyboard, event: &KeyEvent) -> Option<&'static str> {
    use keyboard::KeyAction;
    let action = match event.key {
        Key::Character => {
            let c = event.text.as_ref()?.chars().next()?;
            if c.is_control() {
                return None;
            }
            // Match the on-screen keyboard's lowercase letters
            // (an uppercase keystroke from a held Shift still
            // flashes the same key).
            KeyAction::Character(c.to_ascii_lowercase())
        }
        Key::Backspace => KeyAction::Backspace,
        Key::Enter => KeyAction::Enter,
        _ => return None,
    };
    // The key as the drawn keyboard shows it (a digit pad's `1`, an
    // email keyboard's `@`).
    keyboard::rows_for(skin.keyboard_rows(), keyboard)
        .into_iter()
        .flatten()
        .find(|spec| spec.action == action)
        .map(|spec| spec.label)
}

// ---------------------------------------------------------------------------
// Device chrome — clock + status digit glyph cache, minute tick
// ---------------------------------------------------------------------------

/// Build a text buffer for each label the active skin
/// declares via `chrome_glyph_labels`. Same pattern as the
/// keyboard glyph cache — one allocation up front, looked up
/// by `&'static str` key during paint.
///
/// The clock entry is keyed `"clock"` by convention; the host
/// re-shapes that buffer on every minute boundary so the
/// status-bar time stays accurate without per-frame work.
fn build_chrome_glyph_cache(
    font_system: &mut render_text::FontSystem,
    skin: &dyn Painter,
) -> HashMap<&'static str, render_text::Buffer> {
    use render_text::{Attrs, Buffer, Family, Metrics};
    let mut cache = HashMap::new();
    for (key, text, size) in skin.chrome_glyph_labels() {
        let initial = if key == "clock" {
            format_clock_label()
        } else {
            text
        };
        let mut buf = Buffer::new(font_system, Metrics::new(size, size * 1.2));
        buf.set_text(font_system, &initial, &Attrs::new().family(Family::SansSerif));
        cache.insert(key, buf);
    }
    cache
}

/// Wall-clock minute (`hour * 60 + minute`) for the local
/// time. Wraps midnight (so 23:59 → 1439, 00:00 → 0). The host
/// compares this against `chrome_clock_minute` each tick to
/// decide whether to re-shape the clock buffer.
pub(crate) fn current_clock_minute() -> i64 {
    // The framework wall clock (`runtime_shared::time`) rather than
    // `std::time::SystemTime::now()`, which panics on wasm32 and would
    // take down any snippet that mounts the simulator chrome (status bar
    // + clock). Web installs a `js Date` source, native the zone-aware
    // `SystemTime` default (`Host::new`). Reads 0 (→ "0:00") only if no
    // wall clock is installed yet.
    clock_minute_of(
        runtime_shared::time::epoch_millis(),
        runtime_shared::time::local_offset_minutes(),
    )
}

/// The local minute-of-day for a Unix instant and a UTC offset. Pure so
/// the offset handling is testable without a process-wide clock install.
/// The offset MUST be applied: the status bar showed the UTC time before
/// (`regression_status_bar_clock_applies_local_offset`).
fn clock_minute_of(epoch_millis: i64, offset_minutes: i32) -> i64 {
    let local_minutes = epoch_millis.div_euclid(60_000) + i64::from(offset_minutes);
    local_minutes.rem_euclid(24 * 60)
}

/// Render the current local wall-clock as `"H:MM"` (24-hour, no
/// leading zero on the hour — matches iOS's status-bar
/// formatting). Used by `build_chrome_glyph_cache` and by the
/// per-minute refresh inside `Host::tick`.
fn format_clock_label() -> String {
    let m = current_clock_minute();
    let hour = (m / 60) as u32;
    let minute = (m % 60) as u32;
    // 24-hour by default. iOS apps normally render 12-hour with
    // an AM/PM suffix; switching can be a skin override later.
    format!("{hour}:{minute:02}")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    //! End-to-end tests for the touch system at the wgpu backend.
    //!
    //! Two layers exercised:
    //!
    //! **Responder-chain hit-test** — [`collect_touch_path`] walks
    //!    a layout-computed tree and collects every ancestor with a
    //!    `touch_handler`, in root-first order, scoped to the hit.
    //!
    //! Host-level dispatcher methods (`dispatch_touch_began` / `_moved`
    //! / `_ended`) require constructing a real [`Host`] which wants a
    //! [`Painter`] impl. We don't exercise them at unit-test scope; their
    //! state-machine pieces (the active-touches map, the deepest-first
    //! bubble) are implicitly covered by `collect_touch_path` + the
    //! recognizer tests in runtime-core.
    use super::*;
    use runtime_shared::{ColorScheme, TouchResponse};

    /// Build a bare-bones [`WgpuBackend`] suitable for headless
    /// touch-pipeline tests. `render_text::FontSystem::new` scans the
    /// system font cache; that's slow on first call but the OS
    /// caches it for the rest of the process so subsequent test
    /// runs are cheap.
    /// Minimal `Painter` for headless tests. All paint hooks fall
    /// through to the trait defaults (which mostly no-op or
    /// return empty rule sets); the touch-pipeline tests below
    /// never enter the renderer, so the visual paths are dead
    /// code at this scope.
    struct TestPainter;
    impl crate::painter::Painter for TestPainter {
        // No-op paint impls — these tests never enter the renderer.
        fn keyboard_rows(&self) -> Vec<Vec<crate::keyboard::KeySpec>> {
            Vec::new()
        }
        fn keyboard_layout_metrics(&self) -> crate::keyboard::LayoutMetrics {
            crate::keyboard::LayoutMetrics {
                key_gap: 0.0,
                row_gap: 0.0,
                side_margin: 0.0,
                vert_margin: 0.0,
            }
        }
        fn paint_keyboard<'a>(
            &self,
            _keyboard_rect: (f32, f32, f32, f32),
            _laid_keys: &[crate::keyboard::LaidKey],
            _pressed_label: Option<&'static str>,
            _glyphs: &'a std::collections::HashMap<&'static str, render_text::Buffer>,
            _rects: &mut Vec<crate::pipeline::Instance>,
            _texts: &mut Vec<crate::text::StagedText<'a>>,
        ) {
        }
        fn paint_navigator_header<'a, 'b>(
            &self,
            _rect: (f32, f32, f32, f32),
            _chrome: crate::painter::NavigatorHeaderChrome<'a, 'b>,
            _rects: &mut Vec<crate::pipeline::Instance>,
            _texts: &mut Vec<crate::text::StagedText<'a>>,
            _hit_regions: &mut Vec<crate::painter::NavigatorHeaderHit>,
        ) {
        }
    }

    fn make_backend() -> Rc<RefCell<WgpuBackend>> {
        let text = Rc::new(RefCell::new(crate::text::TextStore::new()));
        let fs = Rc::new(RefCell::new(render_text::FontSystem::new()));
        Rc::new(RefCell::new(WgpuBackend::new(
            text,
            fs,
            ColorScheme::Light,
            Rc::new(TestPainter) as Rc<dyn crate::painter::Painter>,
        )))
    }

    /// Force-size every node in `tree` to a flat 100×100 box via
    /// Taffy's `set_intrinsic_size`, then run a layout pass with
    /// the root constrained to 100×100. Without this the framework
    /// produces 0×0 frames (no styles applied), which means every
    /// hit-test would miss.
    fn force_layout(backend: &Rc<RefCell<WgpuBackend>>, root: &WgpuNode, w: f32, h: f32) {
        fn size_subtree(b: &mut WgpuBackend, n: &WgpuNode, w: f32, h: f32) {
            let lay = n.borrow().layout;
            b.layout.set_intrinsic_size(lay, w, h);
            let children: Vec<WgpuNode> = n.borrow().children.clone();
            for child in &children {
                size_subtree(b, child, w, h);
            }
        }
        let mut b = backend.borrow_mut();
        size_subtree(&mut b, root, w, h);
        let root_layout = root.borrow().layout;
        b.layout.compute(root_layout, w, h);
    }

    // -------------------------------------------------------------
    // Non-primary presses (FRAMEWORK-NOTES #61)
    // -------------------------------------------------------------

    /// Regression: the engine dropped every non-primary press in
    /// `pointer_down`, so an `on_touch` handler never saw a right-click —
    /// an overlay's Dismiss backdrop (whose secondary-press layer is an
    /// `on_touch` view) could not be dismissed by one, where web could.
    /// A right-click must reach the handler as a `Began` carrying
    /// `PointerButton::Secondary`, and must not stay active (no later
    /// `Moved`/`Ended`). Fails pre-fix: the handler is never called.
    #[test]
    fn regression_secondary_press_reaches_on_touch_as_began_only() {
        use render_api::{PointerButton as ApiButton, PointerEvent, PointerId};
        use runtime_shared::PointerButton;

        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let seen: Rc<RefCell<Vec<(TouchPhase, PointerButton)>>> = Rc::new(RefCell::new(Vec::new()));
        let s = seen.clone();
        let root;
        {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            root = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(
                &root,
                Rc::new(move |ev: &TouchEvent| {
                    s.borrow_mut().push((ev.phase, runtime_shared::pointer_button()));
                    TouchResponse::CONSUMED
                }),
            );
            b.finish_impl(root.clone());
        }
        force_layout(host.backend(), &root, 100.0, 100.0);

        let press = |button| PointerEvent { id: PointerId::MOUSE, button, position: (50.0, 50.0) };
        host.pointer_down(press(ApiButton::Secondary));
        host.pointer_up(press(ApiButton::Secondary));
        assert_eq!(
            seen.borrow().as_slice(),
            &[(TouchPhase::Began, PointerButton::Secondary)],
            "a right-click is one Secondary Began, never an Ended",
        );
        assert_eq!(
            runtime_shared::pointer_button(),
            PointerButton::Primary,
            "the button slot is restored for the next (primary) press",
        );
    }

    // -------------------------------------------------------------
    // PressActivation::Down — `create_pressable_on_down`
    // -------------------------------------------------------------

    type PressLog = Rc<RefCell<Vec<&'static str>>>;

    fn logging(log: &PressLog, name: &'static str) -> Rc<dyn Fn()> {
        let l = log.clone();
        Rc::new(move || l.borrow_mut().push(name))
    }

    fn logging_touch(log: &PressLog, name: &'static str) -> runtime_shared::TouchHandler {
        let l = log.clone();
        Rc::new(move |ev: &TouchEvent| {
            if ev.phase == TouchPhase::Began {
                l.borrow_mut().push(name);
            }
            TouchResponse::CONSUMED
        })
    }

    fn press_at(button: PointerButton) -> PointerEvent {
        PointerEvent { id: render_api::PointerId::MOUSE, button, position: (50.0, 50.0) }
    }

    /// Lay `root` out (every node forced to 100×100, so the whole tree
    /// stacks under (50, 50)) in a host with a viewport.
    fn press_host(build: impl FnOnce(&mut WgpuBackend) -> WgpuNode) -> (Host, WgpuNode) {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let root = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let root = build(&mut b);
            b.finish_impl(root.clone());
            root
        };
        force_layout(host.backend(), &root, 100.0, 100.0);
        host.set_viewport(400.0, 800.0);
        (host, root)
    }

    // -------------------------------------------------------------
    // pointer-events
    // -------------------------------------------------------------

    fn set_pointer_events(b: &mut WgpuBackend, node: &WgpuNode, pe: PointerEvents) {
        let style = runtime_shared::StyleRules { pointer_events: Some(pe), ..Default::default() };
        b.apply_style_impl(node, &Rc::new(style));
    }

    /// Style `node` as a full-bleed layer over its earlier siblings
    /// (absolute at 0,0 — `press_host` sizes every node 100×100), held
    /// inert with `pointer_events: None`: the Drawer scrim's shape.
    fn make_inert_overlay(b: &mut WgpuBackend, node: &WgpuNode) {
        let style = runtime_shared::StyleRules {
            position: Some(runtime_shared::Position::Absolute),
            top: Some(0.0.into()),
            left: Some(0.0.into()),
            pointer_events: Some(PointerEvents::None),
            ..Default::default()
        };
        b.apply_style_impl(node, &Rc::new(style));
    }

    /// Regression: the engine ignored `pointer_events`, so idea-ui-nav's
    /// always-mounted Drawer scrim (a full-window pressable held inert by
    /// `PointerEvents::None`, painted after the content) won every
    /// hit-test and swallowed every click on the page beneath it.
    #[test]
    fn regression_wgpu_pointer_events_none_scrim_swallowed_clicks() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut root = b.create_view_impl(&Default::default());
            let content = b.create_pressable_impl(logging(&log, "content"), &Default::default());
            let scrim = b.create_pressable_impl(logging(&log, "scrim"), &Default::default());
            make_inert_overlay(b, &scrim);
            b.insert_impl(&mut root, content);
            b.insert_impl(&mut root, scrim);
            root
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["content"], "the click passes through the inert scrim");
    }

    /// `pointer-events` inherits (the UIKit/AppKit contract in
    /// `backend_apple_core::pointer_events_policy`): a pressable inside a
    /// `None` container is inert, unless it opts back in with an explicit
    /// `Auto`.
    #[test]
    fn pointer_events_none_inherits_and_auto_reenables() {
        let inert: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut root = b.create_view_impl(&Default::default());
            set_pointer_events(b, &root, PointerEvents::None);
            let child = b.create_pressable_impl(logging(&inert, "child"), &Default::default());
            b.insert_impl(&mut root, child);
            root
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert!(inert.borrow().is_empty(), "a child of a None container inherits None");

        let live: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut root = b.create_view_impl(&Default::default());
            set_pointer_events(b, &root, PointerEvents::None);
            let child = b.create_pressable_impl(logging(&live, "child"), &Default::default());
            set_pointer_events(b, &child, PointerEvents::Auto);
            b.insert_impl(&mut root, child);
            root
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(live.borrow().as_slice(), &["child"], "an explicit Auto re-enables the child");
    }

    /// The raw-touch responder chain follows the same rule: a `None`
    /// node's `on_touch` is skipped, so the press reaches the handler
    /// on the content beneath it.
    #[test]
    fn pointer_events_none_skips_the_nodes_touch_handler() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut root = b.create_view_impl(&Default::default());
            let content = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&content, logging_touch(&log, "content"));
            let scrim = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&scrim, logging_touch(&log, "scrim"));
            make_inert_overlay(b, &scrim);
            b.insert_impl(&mut root, content);
            b.insert_impl(&mut root, scrim);
            root
        });
        host.pointer_down(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["content"]);
    }

    // -------------------------------------------------------------
    // Overlays (portals)
    // -------------------------------------------------------------

    /// A centered viewport portal whose content the overlay pass placed
    /// at `at`, the way `renderer::walk_overlay` records it each frame.
    fn portal_at(b: &mut WgpuBackend, at: (f32, f32)) -> WgpuNode {
        use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
        let portal =
            b.create_portal_impl(PortalTarget::Viewport(ViewportPlacement::Center), None, false, &Default::default());
        if let NodeKind::Portal { origin, .. } = &portal.borrow().kind {
            origin.set(at);
        }
        portal
    }

    fn press(position: (f32, f32)) -> PointerEvent {
        PointerEvent { position, ..press_at(PointerButton::Primary) }
    }

    /// Regression: the hit-test walked a portal as an ordinary child at
    /// its in-flow position, never where the overlay pass painted its
    /// content, so a Modal's buttons and the command palette's rows took
    /// no clicks, and a click where the portal sat in flow landed on the
    /// overlay instead of the page.
    #[test]
    fn regression_wgpu_overlay_content_was_not_clickable() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut root = b.create_view_impl(&Default::default());
            let page = b.create_pressable_impl(logging(&log, "page"), &Default::default());
            let mut portal = portal_at(b, (200.0, 300.0));
            let button = b.create_pressable_impl(logging(&log, "modal"), &Default::default());
            b.insert_impl(&mut portal, button);
            b.insert_impl(&mut root, page);
            b.insert_impl(&mut root, portal);
            root
        });
        host.pointer_down(press((250.0, 350.0)));
        host.pointer_up(press((250.0, 350.0)));
        assert_eq!(log.borrow().as_slice(), &["modal"], "the overlay's button is where it was painted");

        log.borrow_mut().clear();
        host.pointer_down(press((50.0, 50.0)));
        host.pointer_up(press((50.0, 50.0)));
        assert_eq!(log.borrow().as_slice(), &["page"], "the portal's in-flow slot is not the overlay");
    }

    /// LumiTask #363: a portal whose screen went behind the one shown
    /// (`PortalOps::set_portal_hidden`) still took clicks on wgpu, so a
    /// dialog left open on that screen kept swallowing the front screen's
    /// presses. Hidden, its content takes none; shown again, it does.
    #[test]
    fn regression_wgpu_a_hidden_portal_takes_no_press() {
        use runtime_vocabulary::caps::PortalOps;
        let log: PressLog = Rc::default();
        let kept: Rc<RefCell<Option<WgpuNode>>> = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut root = b.create_view_impl(&Default::default());
            let mut portal = portal_at(b, (200.0, 300.0));
            let button = b.create_pressable_impl(logging(&log, "modal"), &Default::default());
            b.insert_impl(&mut portal, button);
            *kept.borrow_mut() = Some(portal.clone());
            b.insert_impl(&mut root, portal);
            root
        });
        let portal = kept.borrow().clone().unwrap();
        let click = |host: &mut Host| {
            host.pointer_down(press((250.0, 350.0)));
            host.pointer_up(press((250.0, 350.0)));
        };

        host.backend().borrow_mut().set_portal_hidden(&portal, true);
        click(&mut host);
        assert!(!log.borrow().contains(&"modal"), "hidden: not hit-tested: {:?}", log.borrow());
        assert!(crate::node::is_hidden_portal(&portal), "hidden, still in the tree");

        host.backend().borrow_mut().set_portal_hidden(&portal, false);
        click(&mut host);
        assert_eq!(log.borrow().last(), Some(&"modal"), "shown again: takes the press");
    }

    /// #3860: a `display: none` node takes no press and leaves the
    /// accessibility tree (a zero-size box would still be an AccessKit
    /// node); showing it again restores both.
    #[test]
    fn regression_display_none_takes_no_press_and_leaves_a11y_3860() {
        use runtime_shared::{DisplayKind, Length, StyleRules, Tokenized};
        let log: PressLog = Rc::default();
        let kept: Rc<RefCell<Option<WgpuNode>>> = Rc::default();
        let px = |v| Some(Tokenized::Literal(Length::Px(v)));
        let shown = Rc::new(StyleRules { width: px(100.0), height: px(100.0), ..Default::default() });
        let hidden = Rc::new(StyleRules { display: Some(DisplayKind::None), ..(*shown).clone() });
        let (mut host, root) = press_host(|b| {
            let mut root = b.create_view_impl(&Default::default());
            let button = b.create_pressable_impl(logging(&log, "bar"), &Default::default());
            b.apply_style_impl(&button, &shown);
            *kept.borrow_mut() = Some(button.clone());
            b.insert_impl(&mut root, button);
            root
        });
        let button = kept.borrow().clone().unwrap();
        let click = |host: &mut Host| {
            host.pointer_down(press((50.0, 50.0)));
            host.pointer_up(press((50.0, 50.0)));
        };
        let a11y_children = |host: &Host| {
            host.backend().borrow().dump_accessibility_tree_impl().expect("mounted").root.children.len()
        };

        click(&mut host);
        assert_eq!(log.borrow().as_slice(), &["bar"], "visible: takes the press");
        assert_eq!(a11y_children(&host), 1);

        host.backend().borrow_mut().apply_style_impl(&button, &hidden);
        force_layout(host.backend(), &root, 100.0, 100.0);
        log.borrow_mut().clear();
        click(&mut host);
        assert!(log.borrow().is_empty(), "display: none takes no press: {:?}", log.borrow());
        assert_eq!(a11y_children(&host), 0, "and leaves the accessibility tree");

        host.backend().borrow_mut().apply_style_impl(&button, &shown);
        force_layout(host.backend(), &root, 100.0, 100.0);
        click(&mut host);
        assert_eq!(log.borrow().as_slice(), &["bar"], "shown again");
        assert_eq!(a11y_children(&host), 1);
    }

    /// REGRESSION: the hit-test enlarged every interactive node to a
    /// 44pt touch target plus 8px of slop, so stacked 33px sidebar rows
    /// overlapped and, later siblings being tested first, a click in the
    /// bottom 13px of a row selected the row below it. A row takes exactly
    /// the points it draws.
    #[test]
    fn regression_wgpu_click_near_a_rows_bottom_hit_the_row_below() {
        let log: PressLog = Rc::default();
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let root = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            let upper = b.create_pressable_impl(logging(&log, "upper"), &Default::default());
            let lower = b.create_pressable_impl(logging(&log, "lower"), &Default::default());
            let row = Rc::new(runtime_shared::StyleRules { height: Some(33.0.into()), ..Default::default() });
            b.apply_style_impl(&upper, &row);
            b.apply_style_impl(&lower, &row);
            b.insert_impl(&mut root, upper);
            b.insert_impl(&mut root, lower);
            b.finish_impl(root.clone());
            root
        };
        host.set_viewport(400.0, 800.0);
        {
            let mut b = host.backend().borrow_mut();
            let l = root.borrow().layout;
            b.layout.compute(l, 400.0, 800.0);
        }
        for (y, want) in [(2.0, Some("upper")), (31.0, Some("upper")), (35.0, Some("lower")), (64.0, Some("lower")), (70.0, None)] {
            log.borrow_mut().clear();
            host.pointer_down(press((50.0, y)));
            host.pointer_up(press((50.0, y)));
            assert_eq!(log.borrow().first().copied(), want, "click at y={y}");
        }
    }

    /// An overlay owns the points over its content even where nothing
    /// there is interactive (a menu's padding, a dialog card's body): a
    /// click on it must not reach the page painted beneath.
    #[test]
    fn overlay_content_blocks_the_page_beneath() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut root = b.create_view_impl(&Default::default());
            let page = b.create_pressable_impl(logging(&log, "page"), &Default::default());
            let mut portal = portal_at(b, (0.0, 0.0));
            let card = b.create_view_impl(&Default::default());
            b.insert_impl(&mut portal, card);
            b.insert_impl(&mut root, page);
            b.insert_impl(&mut root, portal);
            root
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert!(log.borrow().is_empty(), "the page fired through the overlay: {:?}", log.borrow());
    }

    /// An overlay's `on_touch` layer (the Dismiss backdrop's shape) gets
    /// the touch at the painted position, and the page's handler does not.
    #[test]
    fn overlay_touch_handler_gets_the_touch() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut root = b.create_view_impl(&Default::default());
            let page = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&page, logging_touch(&log, "page"));
            let mut portal = portal_at(b, (0.0, 0.0));
            let backdrop = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&backdrop, logging_touch(&log, "backdrop"));
            b.insert_impl(&mut portal, backdrop);
            b.insert_impl(&mut root, page);
            b.insert_impl(&mut root, portal);
            root
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["backdrop"]);
    }

    /// The topmost of two open overlays takes the click.
    #[test]
    fn topmost_overlay_takes_the_click() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut root = b.create_view_impl(&Default::default());
            let mut lower = portal_at(b, (0.0, 0.0));
            let a = b.create_pressable_impl(logging(&log, "lower"), &Default::default());
            b.insert_impl(&mut lower, a);
            let mut upper = portal_at(b, (0.0, 0.0));
            let c = b.create_pressable_impl(logging(&log, "upper"), &Default::default());
            b.insert_impl(&mut upper, c);
            b.insert_impl(&mut root, lower);
            b.insert_impl(&mut root, upper);
            root
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["upper"]);
    }

    /// Regression: Escape only blurred a focused input; it never closed
    /// an open overlay, where every native backend calls the topmost
    /// overlay's `on_dismiss`.
    #[test]
    fn regression_wgpu_escape_did_not_dismiss_overlay() {
        let log: PressLog = Rc::default();
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let hidden = Rc::new(std::cell::Cell::new(false));
        let _lower = runtime_vocabulary::escape_dismiss::register(logging(&log, "lower"), hidden.clone());
        let _upper = runtime_vocabulary::escape_dismiss::register(logging(&log, "upper"), hidden);
        assert!(host.key(&physical(Key::Escape, None, "Escape", true)), "the Escape was used");
        host.key(&physical(Key::Escape, None, "Escape", false));
        assert_eq!(log.borrow().as_slice(), &["upper"], "only the topmost overlay closes");
    }

    /// An Escape the app claims does not also close the overlay.
    #[test]
    fn escape_claimed_by_the_app_keeps_the_overlay() {
        use runtime_shared::primitives::key::{KeyOutcome, KeyboardSink};
        let log: PressLog = Rc::default();
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let sink = KeyboardSink::new(|_| KeyOutcome::PreventDefault, || {});
        caps::AppEnvOps::set_keyboard_sink(&mut *host.backend().borrow_mut(), Some(sink));
        let _reg = runtime_vocabulary::escape_dismiss::register(logging(&log, "overlay"), Rc::default());
        host.key(&physical(Key::Escape, None, "Escape", true));
        assert!(log.borrow().is_empty());
    }

    // -------------------------------------------------------------
    // Link
    // -------------------------------------------------------------

    fn link(b: &mut WgpuBackend, on_activate: Rc<dyn Fn()>) -> WgpuNode {
        let config = runtime_shared::primitives::link::LinkConfig {
            route: "home",
            url: "/".to_string(),
            external: false,
            new_tab: false,
            on_activate,
        };
        b.create_link_impl(config, &Default::default())
    }

    /// Regression: `NodeKind::Link` was in neither the hit-test's
    /// interactive kinds nor `pick_action`, so a click on any link (the
    /// idea-ui-docs sidebar, every idea-ui `Link`) fell through to
    /// whatever sat beneath it and navigation was impossible.
    #[test]
    fn regression_wgpu_link_was_not_clickable() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut link = link(b, logging(&log, "link"));
            let label = b.create_view_impl(&Default::default());
            b.insert_impl(&mut link, label);
            link
        });
        host.pointer_down(press_at(PointerButton::Primary));
        assert!(log.borrow().is_empty(), "a link activates on release, not at the down");
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["link"]);

        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_move(PointerEvent { position: (300.0, 300.0), ..press_at(PointerButton::Primary) });
        host.pointer_up(PointerEvent { position: (300.0, 300.0), ..press_at(PointerButton::Primary) });
        assert_eq!(log.borrow().as_slice(), &["link"], "a drag-off release is cancelled");
    }

    /// A link inside a pressable row takes the click (deepest hit wins),
    /// the same as a nested button.
    #[test]
    fn link_inside_a_pressable_takes_the_click() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut row = b.create_pressable_impl(logging(&log, "row"), &Default::default());
            let link = link(b, logging(&log, "link"));
            b.insert_impl(&mut row, link);
            row
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["link"]);
    }

    fn down_pressable(b: &mut WgpuBackend, on_press: Rc<dyn Fn()>) -> WgpuNode {
        b.create_pressable_with_activation_impl(on_press, PressActivation::Down, &Default::default())
    }

    /// A primary press fires a down-mode pressable once, AT the down;
    /// the moves and the release of that press fire nothing more, and
    /// the press is held (not a release-mode `Click`) until it ends.
    #[test]
    fn down_pressable_fires_once_at_the_down() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| down_pressable(b, logging(&log, "down")));

        host.pointer_down(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["down"], "fired at the down, before any release");
        assert!(matches!(host.active_press, Some(ActivePress::HeldDown { .. })));

        host.pointer_move(PointerEvent { position: (60.0, 55.0), ..press_at(PointerButton::Primary) });
        // Released outside the node: still nothing (the press already
        // fired; there is no drag-off-cancel to undo it).
        host.pointer_up(PointerEvent { position: (300.0, 300.0), ..press_at(PointerButton::Primary) });
        assert_eq!(log.borrow().as_slice(), &["down"], "the rest of the press fires nothing");
        assert!(host.active_press.is_none(), "the release ends the held press");

        // A second press is a second action.
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["down", "down"]);
    }

    /// A secondary press never activates a down-mode pressable.
    #[test]
    fn down_pressable_ignores_secondary_press() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| down_pressable(b, logging(&log, "down")));
        host.pointer_down(press_at(PointerButton::Secondary));
        host.pointer_up(press_at(PointerButton::Secondary));
        assert!(log.borrow().is_empty(), "a right-click fires nothing");
        assert!(host.active_press.is_none());
    }

    /// A disabled down-mode pressable is inert, like a release-mode one.
    #[test]
    fn disabled_down_pressable_does_not_fire() {
        let log: PressLog = Rc::default();
        let (mut host, root) = press_host(|b| down_pressable(b, logging(&log, "down")));
        host.backend().borrow_mut().set_disabled_impl(&root, true);
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert!(log.borrow().is_empty());
    }

    /// Release mode is unchanged by the activation field: nothing at the
    /// down, one fire at a release over the node, none after a drag-off.
    #[test]
    fn release_pressable_still_fires_on_release_inside() {
        let log: PressLog = Rc::default();
        let (mut host, _root) =
            press_host(|b| b.create_pressable_impl(logging(&log, "release"), &Default::default()));
        host.pointer_down(press_at(PointerButton::Primary));
        assert!(log.borrow().is_empty(), "release mode does not fire at the down");
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["release"]);

        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_move(PointerEvent { position: (300.0, 300.0), ..press_at(PointerButton::Primary) });
        host.pointer_up(PointerEvent { position: (300.0, 300.0), ..press_at(PointerButton::Primary) });
        assert_eq!(log.borrow().as_slice(), &["release"], "a drag-off release is cancelled");
    }

    /// A down-mode pressable inside a release-mode pressable: the press
    /// fires the inner one at the down, and the release (over both)
    /// does not fire the outer one.
    #[test]
    fn down_pressable_in_release_pressable_does_not_fire_the_outer() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut outer = b.create_pressable_impl(logging(&log, "outer"), &Default::default());
            let inner = down_pressable(b, logging(&log, "inner"));
            b.insert_impl(&mut outer, inner);
            outer
        });
        host.pointer_down(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["inner"]);
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["inner"], "the outer pressable never fires");
    }

    /// Regression for the responder-chain order: `on_touch` runs before
    /// the widget-action step, so an ancestor view whose handler consumes
    /// `Began` took the press and the down-mode pressable inside it never
    /// fired. The press belongs to the pressable; the ancestor sees none
    /// of it. Fails without the scoped `dispatch_touch_began_within`.
    #[test]
    fn regression_wgpu_down_pressable_press_reached_ancestor_on_touch() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut row = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&row, logging_touch(&log, "row on_touch"));
            let inner = down_pressable(b, logging(&log, "inner"));
            b.insert_impl(&mut row, inner);
            row
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_move(PointerEvent { position: (55.0, 50.0), ..press_at(PointerButton::Primary) });
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["inner"], "only the pressable fires");
        assert!(host.active_touches.is_empty(), "the ancestor never captured the press");
    }

    /// idealyst #3097: the same shape with a release-mode pressable (a
    /// fold chevron in a sidebar row whose `on_touch` opens the row). Only
    /// down-mode pressables scoped the touch chain, so the row consumed
    /// `Began` and the chevron never fired. Web lets the pressable win.
    #[test]
    fn regression_3097_release_pressable_press_reached_ancestor_on_touch() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut row = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&row, logging_touch(&log, "row on_touch"));
            let chevron = b.create_pressable_impl(logging(&log, "chevron"), &Default::default());
            b.insert_impl(&mut row, chevron);
            row
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["chevron"], "only the pressable fires");
        assert!(host.active_touches.is_empty(), "the ancestor never captured the press");
    }

    /// The other controls web shields the same way: a button and a link
    /// inside a consuming row act, and the row never hears the press.
    #[test]
    fn a_button_or_link_in_a_consuming_row_owns_its_press() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut row = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&row, logging_touch(&log, "row on_touch"));
            let l = log.clone();
            let action = runtime_shared::IntoAction::into_action(move || l.borrow_mut().push("button"));
            let button = b.create_button_impl("Go", &action, None, None, &Default::default());
            b.insert_impl(&mut row, button);
            row
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["button"]);

        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut row = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&row, logging_touch(&log, "row on_touch"));
            let link = link(b, logging(&log, "link"));
            b.insert_impl(&mut row, link);
            row
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["link"]);
    }

    /// A disabled control owns nothing: the row's `on_touch` keeps the
    /// press, as before.
    #[test]
    fn a_disabled_pressable_leaves_the_press_to_the_row() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut row = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&row, logging_touch(&log, "row on_touch"));
            let chevron = b.create_pressable_impl(logging(&log, "chevron"), &Default::default());
            b.set_disabled_impl(&chevron, true);
            b.insert_impl(&mut row, chevron);
            row
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["row on_touch"]);
    }

    /// A child that observes its presses (as the stock long-press does)
    /// under a row whose `on_touch` owns them (#683). `hold` makes the
    /// child consume what it hears next, as a long-press does once fired.
    fn observed_row(log: &PressLog, hold: &Rc<std::cell::Cell<bool>>) -> (Host, WgpuNode) {
        let (l, h) = (log.clone(), hold.clone());
        let child_handler: runtime_shared::TouchHandler = Rc::new(move |ev: &TouchEvent| {
            l.borrow_mut().push(match ev.phase {
                TouchPhase::Began => "child Began",
                TouchPhase::Moved => "child Moved",
                TouchPhase::Ended => "child Ended",
                TouchPhase::Cancelled => "child Cancelled",
                TouchPhase::Hovered => "child Hovered",
            });
            match ev.phase {
                TouchPhase::Began => TouchResponse::OBSERVED,
                _ if h.get() => TouchResponse::CONSUMED,
                _ => TouchResponse::OBSERVED,
            }
        });
        let l = log.clone();
        let row_handler: runtime_shared::TouchHandler = Rc::new(move |ev: &TouchEvent| {
            l.borrow_mut().push(match ev.phase {
                TouchPhase::Began => "row Began",
                TouchPhase::Moved => "row Moved",
                TouchPhase::Ended => "row Ended",
                TouchPhase::Cancelled => "row Cancelled",
                TouchPhase::Hovered => "row Hovered",
            });
            TouchResponse::CONSUMED
        });
        press_host(move |b| {
            let mut row = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&row, row_handler);
            let child = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&child, child_handler);
            b.insert_impl(&mut row, child);
            row
        })
    }

    /// REGRESSION TEST (#683): a short press on an observer reaches the
    /// row that owns it; the observer hears it first.
    #[test]
    fn regression_683_wgpu_short_press_on_an_observer_reaches_the_row() {
        let log: PressLog = Rc::default();
        let hold = Rc::new(std::cell::Cell::new(false));
        let (mut host, _root) = observed_row(&log, &hold);
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(
            log.borrow().as_slice(),
            &["child Began", "row Began", "child Ended", "row Ended"],
        );
        assert!(host.observed_touches.is_empty() && host.active_touches.is_empty());
    }

    /// REGRESSION TEST (#683): an observer that consumes takes the press;
    /// the row is cancelled and hears nothing more.
    #[test]
    fn regression_683_wgpu_observer_that_recognizes_takes_the_press_from_the_row() {
        let log: PressLog = Rc::default();
        let hold = Rc::new(std::cell::Cell::new(false));
        let (mut host, _root) = observed_row(&log, &hold);
        host.pointer_down(press_at(PointerButton::Primary));
        hold.set(true);
        host.pointer_move(PointerEvent { position: (51.0, 50.0), ..press_at(PointerButton::Primary) });
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(
            log.borrow().as_slice(),
            &["child Began", "row Began", "child Moved", "row Cancelled", "child Ended"],
        );
        assert!(host.observed_touches.is_empty() && host.active_touches.is_empty());
    }

    /// The scope cuts only the handlers ABOVE the pressable: an
    /// `on_touch` view inside it is the deeper responder and still gets
    /// first refusal, as on every backend's bubble order.
    #[test]
    fn on_touch_inside_down_pressable_still_responds_first() {
        let log: PressLog = Rc::default();
        let (mut host, _root) = press_host(|b| {
            let mut pressable = down_pressable(b, logging(&log, "pressable"));
            let child = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&child, logging_touch(&log, "child on_touch"));
            b.insert_impl(&mut pressable, child);
            pressable
        });
        host.pointer_down(press_at(PointerButton::Primary));
        host.pointer_up(press_at(PointerButton::Primary));
        assert_eq!(log.borrow().as_slice(), &["child on_touch"]);
    }

    // -------------------------------------------------------------
    // disabled — native inertness (focus / keys / presses)
    // -------------------------------------------------------------

    fn char_key(c: &str) -> KeyEvent {
        KeyEvent {
            key: Key::Character,
            text: Some(c.to_string()),
            modifiers: Default::default(),
            pressed: true,
            code: String::new(),
            repeat: false,
        }
    }

    fn primary_press(at: (f32, f32)) -> PointerEvent {
        PointerEvent { id: render_api::PointerId::MOUSE, button: PointerButton::Primary, position: at }
    }

    /// A host whose root is a single `text_input` laid out 100×100, plus
    /// the log its `on_change` writes into.
    fn host_with_text_input() -> (Host, WgpuNode, Rc<RefCell<Vec<String>>>) {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let edits: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let e = edits.clone();
        let input = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let input = b.create_text_input_impl(
                "",
                None,
                Rc::new(move |v: String| e.borrow_mut().push(v)),
                None,
                None,
                false,
                &Default::default(),
            );
            b.finish_impl(input.clone());
            input
        };
        force_layout(host.backend(), &input, 100.0, 100.0);
        host.set_viewport(400.0, 800.0);
        (host, input, edits)
    }

    /// Regression for #2829: the GPU host ignored the `cursor` style, so
    /// the pointer stayed an arrow over a clickable row and over a field.
    /// The host works out the cursor from what the mouse is over: the
    /// nearest set `cursor` (inherited, as in CSS), the I-beam over a text
    /// field, the arrow elsewhere.
    #[test]
    fn regression_cursor_style_ignored() {
        use runtime_shared::Cursor;
        let (mut host, _input, _) = host_with_text_input();
        host.pointer_move(primary_press((50.0, 50.0)));
        assert_eq!(host.cursor(), Cursor::Text, "the I-beam over a text field");
        host.pointer_left();
        assert_eq!(host.cursor(), Cursor::Default, "the arrow once the mouse leaves");

        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let row = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut row = b.create_view_impl(&Default::default());
            b.apply_style_impl(&row, &Rc::new(runtime_shared::StyleRules { cursor: Some(Cursor::Pointer), ..Default::default() }));
            let label = b.create_view_impl(&Default::default());
            b.insert_impl(&mut row, label);
            b.finish_impl(row.clone());
            row
        };
        force_layout(host.backend(), &row, 100.0, 100.0);
        host.set_viewport(400.0, 800.0);
        host.pointer_move(primary_press((50.0, 50.0)));
        assert_eq!(host.cursor(), Cursor::Pointer, "a row's hand shows over its child");
        host.pointer_move(primary_press((300.0, 300.0)));
        assert_eq!(host.cursor(), Cursor::Default, "and the arrow off it");
    }

    /// A host whose root is one styled text, "go here now", whose "here"
    /// links to `https://example.com`, plus the targets its link handler
    /// saw and the link's centre (absolute).
    fn host_with_link_text() -> (Host, Rc<RefCell<Vec<String>>>, (f32, f32), (f32, f32)) {
        use runtime_shared::TextRun;
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let seen: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let s = seen.clone();
        let text = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let text = b.create_styled_text_impl(
                &[TextRun::plain("go "), TextRun::new("here").with_link("https://example.com"), TextRun::plain(" now")],
                &Default::default(),
            );
            text.borrow_mut().link_handler = Some(Rc::new(move |t: &str| s.borrow_mut().push(t.to_string())));
            b.finish_impl(text.clone());
            text
        };
        force_layout(host.backend(), &text, 300.0, 40.0);
        let (link_centre, plain_point) = {
            let b = host.backend().borrow();
            let layout = text.borrow().layout;
            b.text.borrow_mut().ensure_shaped(&mut b.font_system.borrow_mut(), layout);
            let rects = b.text.borrow().link_rects(layout);
            assert_eq!(rects.len(), 1, "one link, on one line: {rects:?}");
            let (span, [x, y, w, h]) = rects[0];
            assert_eq!(span, 1, "the link is the second run");
            // "go " sits left of the link, on the same line.
            ((x + w / 2.0, y + h / 2.0), (x / 3.0, y + h / 2.0))
        };
        host.set_viewport(400.0, 800.0);
        (host, seen, link_centre, plain_point)
    }

    /// A click on a link run of a styled text calls the text's link
    /// handler with the run's target; a click on its plain words does
    /// nothing. The hand shows over the link only.
    #[test]
    fn text_link_run_click_and_cursor() {
        use runtime_shared::Cursor;
        let (mut host, seen, link, plain) = host_with_link_text();

        host.pointer_move(primary_press(link));
        assert_eq!(host.cursor(), Cursor::Pointer, "the hand over a link run");
        host.pointer_move(primary_press(plain));
        assert_eq!(host.cursor(), Cursor::Default, "the arrow over plain words");

        host.pointer_down(primary_press(plain));
        host.pointer_up(primary_press(plain));
        assert!(seen.borrow().is_empty(), "a click on plain words is not a link activation");

        host.pointer_down(primary_press(link));
        host.pointer_up(primary_press(link));
        assert_eq!(*seen.borrow(), vec!["https://example.com".to_string()]);
    }

    /// Each link run is a `Link` element in the accessibility tree,
    /// labelled with its words.
    #[test]
    fn text_link_run_is_a_link_in_the_accessibility_tree() {
        let (host, _seen, _link, _plain) = host_with_link_text();
        let tree = host.backend().borrow().dump_accessibility_tree_impl().expect("a mounted tree");
        let links: Vec<_> = tree.root.children.iter().filter(|c| c.role == runtime_shared::accessibility::Role::Link).collect();
        assert_eq!(links.len(), 1, "{:?}", tree.root.children);
        assert_eq!(links[0].props.label.as_deref(), Some("here"));
        assert!(links[0].bounds.width > 0.0);
    }

    /// Regression: on the GPU backend `set_disabled` only flipped the
    /// DISABLED *style* bit, so a disabled `text_input` still took focus
    /// on click (raising the on-screen keyboard) and every keystroke
    /// reached it. The vocabulary's edit gate swallowed the resulting
    /// `on_change`, but the field was still focusable and editable at the
    /// native level — unlike web / macOS / iOS / Android. Fails pre-fix:
    /// the click focuses the field.
    #[test]
    fn regression_wgpu_disabled_text_input_still_takes_focus() {
        let (mut host, input, edits) = host_with_text_input();
        host.backend().borrow_mut().set_disabled_impl(&input, true);

        host.pointer_down(primary_press((50.0, 50.0)));
        host.pointer_up(primary_press((50.0, 50.0)));
        assert!(
            host.focused_input().is_none(),
            "a click on a disabled text_input must not focus it",
        );
        assert!(!host.keyboard_visible(), "and must not raise the keyboard");
        host.key(&char_key("a"));
        assert!(edits.borrow().is_empty(), "no keystroke reaches a disabled field");

        // Re-enabled, the same click focuses and typing edits again — the
        // flag is a live toggle, not a one-way latch.
        host.backend().borrow_mut().set_disabled_impl(&input, false);
        host.pointer_down(primary_press((50.0, 50.0)));
        assert!(host.focused_input().is_some(), "re-enabled field takes focus");
        host.key(&char_key("a"));
        assert_eq!(edits.borrow().as_slice(), &["a".to_string()]);
    }

    /// The text a field's shaped buffer holds: what the renderer draws.
    fn drawn_text(host: &Host, input: &WgpuNode) -> String {
        let layout = input.borrow().layout;
        let b = host.backend().borrow();
        // As the next frame's layout would: a new field's text is shaped
        // then (`TextStore::shape_pending`).
        b.text.borrow_mut().shape_pending(&mut b.font_system.borrow_mut());
        let text = b.text.borrow();
        let entry = text.buffers.get(&layout).expect("the field has a text buffer");
        entry.buffer.layout_runs().map(|run| run.text.to_string()).collect()
    }

    /// Bug (#940): an uncontrolled `text_input` (no `value`, an
    /// `on_change` that stores nothing) kept only the last key, "abc"
    /// read back "c", and went on drawing its placeholder. The edit paths
    /// reported `stored + key` to `on_change` but never stored it, so a
    /// field nobody pushed a value back into stayed empty. A native
    /// widget owns its text; the GPU field now does too.
    #[test]
    fn regression_wgpu_uncontrolled_text_input_keeps_only_the_last_key() {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let input = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let input = b.create_text_input_impl(
                "",
                Some("Name"),
                Rc::new(|_: String| {}),
                None,
                None,
                false,
                &Default::default(),
            );
            b.finish_impl(input.clone());
            input
        };
        force_layout(host.backend(), &input, 100.0, 100.0);
        host.set_viewport(400.0, 800.0);
        assert_eq!(drawn_text(&host, &input), "Name", "the empty field draws its placeholder");

        host.pointer_down(primary_press((50.0, 50.0)));
        host.pointer_up(primary_press((50.0, 50.0)));
        for c in ["a", "b", "c"] {
            host.key(&char_key(c));
        }
        let value = match &input.borrow().kind {
            NodeKind::TextInput { value, .. } => value.clone(),
            _ => unreachable!(),
        };
        assert_eq!(value, "abc", "every key stays in the field");
        assert_eq!(drawn_text(&host, &input), "abc", "the field draws what was typed, not its placeholder");

        host.key(&KeyEvent { key: Key::Backspace, text: None, ..char_key("") });
        assert_eq!(drawn_text(&host, &input), "ab", "Backspace edits the stored text");
    }

    /// Bug (#940), the handle path: `TextInputHandle::insert_text` on an
    /// uncontrolled GPU field reported `stored + text` and stored nothing,
    /// so two inserts left only the second one's text.
    #[test]
    fn regression_wgpu_insert_text_into_an_uncontrolled_field_keeps_every_insert() {
        use runtime_shared::primitives::text_input::TextInputOps;
        let (host, input, _edits) = host_with_text_input();
        crate::backend_impl::install_global_self(Rc::downgrade(host.backend()));
        crate::handles::WGPU_TEXT_FIELD_OPS.insert_text(&input, "ab");
        crate::handles::WGPU_TEXT_FIELD_OPS.insert_text(&input, "c");
        assert_eq!(drawn_text(&host, &input), "abc", "both inserts stay in the field");
    }

    /// Regression for #2903: the GPU engine had no `make_text_area_handle`,
    /// so a text area's handle was the trait's no-op and an app's
    /// `field_ref` focus / blur / insert_text (and the Robot's focus and
    /// blur) did nothing on it.
    #[test]
    fn regression_text_area_handle_was_a_no_op() {
        use runtime_vocabulary::caps::TextInputOps as _;
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let edits: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let e = edits.clone();
        let area = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let area = b.create_text_area_impl(
                "",
                None,
                true,
                None,
                None,
                Rc::new(move |v: String| e.borrow_mut().push(v)),
                None,
                &Default::default(),
            );
            b.finish_impl(area.clone());
            area
        };
        force_layout(host.backend(), &area, 200.0, 100.0);
        host.set_viewport(400.0, 800.0);
        crate::backend_impl::install_global_self(Rc::downgrade(host.backend()));
        // The handle's ops borrow the backend, so it is made and then
        // released before any call.
        let handle = host.backend().borrow().make_text_area_handle(&area);

        handle.focus();
        assert!(host.focused_input().is_some_and(|f| Rc::ptr_eq(&f, &area)), "focus takes effect");

        handle.insert_text("hi\nthere");
        assert_eq!(edits.borrow().last().map(String::as_str), Some("hi\nthere"), "on_change hears the insert");
        assert_eq!(handle.value(), "hi\nthere");
        assert_eq!(handle.selection(), Some(8..8), "the caret ends after the insert");

        handle.set_selection(0..2);
        assert_eq!(handle.selection(), Some(0..2));
        handle.insert_text("yo");
        assert_eq!(handle.value(), "yo\nthere", "an insert replaces the selection");

        handle.select_all();
        assert_eq!(handle.selection(), Some(0..8));

        handle.blur();
        assert!(host.focused_input().is_none(), "blur releases focus");
    }

    /// LumiTask #2990: the engine never called a text field's focus
    /// handler, so an `on_focus` never ran and a combobox that closes on
    /// its field's blur stayed open. Every way focus moves notifies: a
    /// press on the field, Escape, and the handle's `focus()` / `blur()`.
    #[test]
    fn regression_text_field_focus_handler_never_called() {
        use runtime_shared::primitives::text_input::TextInputOps;
        let (mut host, input, _edits) = host_with_text_input();
        crate::backend_impl::install_global_self(Rc::downgrade(host.backend()));
        let seen: Rc<RefCell<Vec<bool>>> = Rc::default();
        let s = seen.clone();
        input.borrow_mut().focus_handler = Some(Rc::new(move |f| s.borrow_mut().push(f)));

        host.pointer_down(primary_press((50.0, 50.0)));
        host.pointer_up(primary_press((50.0, 50.0)));
        assert_eq!(*seen.borrow(), [true], "a press focuses");
        host.pointer_down(primary_press((52.0, 50.0)));
        assert_eq!(*seen.borrow(), [true], "a press on the focused field is no change");
        let escape = KeyEvent {
            key: Key::Escape,
            text: None,
            modifiers: Default::default(),
            pressed: true,
            code: "Escape".into(),
            repeat: false,
        };
        host.key(&escape);
        assert_eq!(*seen.borrow(), [true, false], "Escape blurs");

        crate::handles::WGPU_TEXT_FIELD_OPS.focus(&input);
        crate::handles::WGPU_TEXT_FIELD_OPS.blur(&input);
        assert_eq!(*seen.borrow(), [true, false, true, false], "the handle's focus and blur");
    }

    /// Regression for #2840: a focused text field kept `tick` reporting
    /// "animating" every frame, so the window redrew at the display's
    /// rate (120 frames a second on a ProMotion Mac) for a caret that
    /// changes twice a second. It books its next blink instead.
    #[test]
    fn regression_focused_caret_redraws_every_display_frame() {
        let (mut host, _input, _edits) = host_with_text_input();
        host.pointer_down(primary_press((50.0, 50.0)));
        assert!(host.focused_input().is_some());
        host.tick();
        // Settle the keyboard slide the focus started; only the caret
        // is left wanting frames.
        host.keyboard_anim = None;
        let now = Instant::now();
        assert!(!host.tick(), "a blinking caret alone keeps no frame loop running");
        let booked = host.booked_frame().expect("the next blink is booked");
        let half = Duration::from_secs_f32(crate::node::CARET_BLINK_PERIOD_SEC * 0.5);
        assert!(booked > now && booked <= now + half + Duration::from_millis(1), "within half a blink");

        // Focus leaves: nothing stays booked.
        host.set_focused_input(None);
        host.tick();
        assert_eq!(host.booked_frame(), None);
    }

    /// Regression for #2840: a visible spinner kept `tick` reporting
    /// "animating", redrawing the whole window every display refresh. It
    /// books a step every `ACTIVITY_INDICATOR_FRAME_MS`.
    #[test]
    fn regression_spinner_redraws_every_display_frame() {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let _spinner = host.backend().borrow_mut().create_activity_indicator_impl(
            runtime_shared::primitives::activity_indicator::ActivityIndicatorSize::default(),
            None,
            &Default::default(),
        );
        let now = Instant::now();
        assert!(!host.tick(), "a spinner alone keeps no frame loop running");
        let booked = host.booked_frame().expect("the spinner's next step is booked");
        let step = Duration::from_millis(crate::node::ACTIVITY_INDICATOR_FRAME_MS as u64);
        assert!(booked >= now + step && booked <= Instant::now() + step);
        // A second tick before that step keeps the one booking.
        host.tick();
        assert_eq!(host.booked_frame(), Some(booked));
    }

    /// Regression for #2862: an endless slow keyframe fade (ade's status
    /// dot) kept `tick` asking for every display frame. It books one
    /// frame per step it needs instead.
    #[test]
    fn regression_slow_keyframe_fade_redraws_every_display_frame() {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let dot = host.backend().borrow_mut().create_view_impl(&Default::default());
        assert!(host.backend().borrow_mut().install_keyframe_animation_impl(
            &dot,
            runtime_shared::animation::AnimProp::Opacity,
            &[(0.0, 1.0), (1.0, 0.25)],
            900,
            true,
            true,
        ));
        let now = Instant::now();
        assert!(!host.tick(), "a slow fade alone keeps no frame loop running");
        let booked = host.booked_frame().expect("the fade's next step is booked");
        let wait = booked.saturating_duration_since(now);
        assert!(wait >= Duration::from_millis(25), "booked {wait:?} ahead: a display-rate loop");
    }

    /// #2931: the GPU host took its colour scheme from the boot profile
    /// only, so `color_scheme()` and themes following the system never
    /// moved when the OS appearance changed. A reported change is stored
    /// for the app's mount and published to the shared accessor.
    #[test]
    fn regression_os_appearance_change_never_reached_the_app() {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        host.color_scheme_changed(ColorScheme::Dark);
        assert_eq!(host.backend().borrow().color_scheme_impl(), ColorScheme::Dark, "what the mount reads");
        assert_eq!(runtime_shared::color_scheme(), ColorScheme::Dark, "what the app reads");
        host.color_scheme_changed(ColorScheme::Light);
        assert_eq!(runtime_shared::color_scheme(), ColorScheme::Light, "a change back follows too");
    }

    /// #3006: a keystroke into a focused field whose subtree the scene
    /// had already released (a reply box rebuilt while it held focus)
    /// marked the freed layout slot dirty and panicked in Taffy ("invalid
    /// SlotMap key"), aborting the app from inside winit's `key_down`.
    /// Releasing the subtree drops the focus it held, so the key goes
    /// nowhere and nothing panics.
    #[test]
    fn regression_key_into_a_released_focused_field_panicked() {
        let (mut host, input, edits) = host_with_text_input();
        host.pointer_down(primary_press((50.0, 50.0)));
        host.pointer_up(primary_press((50.0, 50.0)));
        assert!(host.focused_input().is_some(), "the press focuses the field");
        host.backend().borrow_mut().release_subtree_impl(&input);
        assert!(host.focused_input().is_none(), "releasing the field drops its focus");
        host.key(&char_key("x"));
        assert!(edits.borrow().is_empty(), "the keystroke reaches no field");
    }

    /// Regression: a FOCUSED input that goes disabled kept focus on the
    /// GPU backend — keys kept arriving and the keyboard stayed up. Other
    /// backends drop first responder / DOM focus at disable time. Here
    /// the host re-checks at the next key and the next frame. Fails
    /// pre-fix: the keystroke after the disable is delivered.
    #[test]
    fn regression_wgpu_disabled_input_drops_focus_it_holds() {
        // Key path: disable, then type before any frame runs.
        let (mut host, input, edits) = host_with_text_input();
        host.pointer_down(primary_press((50.0, 50.0)));
        assert!(host.focused_input().is_some());
        host.backend().borrow_mut().set_disabled_impl(&input, true);
        host.key(&char_key("x"));
        assert!(edits.borrow().is_empty(), "the keystroke after disable is refused");
        assert!(host.focused_input().is_none(), "and focus is released");

        // Frame path: disable, then the next `tick` releases focus and
        // starts the keyboard slide-out with no input event at all.
        let (mut host, input, _edits) = host_with_text_input();
        host.pointer_down(primary_press((50.0, 50.0)));
        assert!(host.focused_input().is_some());
        host.backend().borrow_mut().set_disabled_impl(&input, true);
        host.tick();
        assert!(host.focused_input().is_none(), "the next frame drops focus");
        assert_eq!(host.keyboard_value, 0.0, "and the keyboard heads off-screen");
    }

    /// A disabled toggle is inert to the pointer at the host: no PRESSED
    /// capture, no flip. (The vocabulary blocks a disabled *pressable*'s
    /// callback, but a toggle's native flip is decided here.)
    #[test]
    fn regression_wgpu_disabled_toggle_still_flips() {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let flips: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
        let f = flips.clone();
        let toggle = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let t = b.create_toggle_impl(false, Rc::new(move |v| f.borrow_mut().push(v)), &Default::default());
            b.finish_impl(t.clone());
            t
        };
        force_layout(host.backend(), &toggle, 100.0, 100.0);
        host.backend().borrow_mut().set_disabled_impl(&toggle, true);
        host.pointer_down(primary_press((50.0, 50.0)));
        host.pointer_up(primary_press((50.0, 50.0)));
        assert!(flips.borrow().is_empty(), "a disabled toggle must not flip");
        assert!(host.active_press.is_none(), "nor capture the press");
    }

    /// A slider laid out 100×100 at the origin, range 0..=1, plus the log
    /// its `on_change` writes into.
    fn host_with_slider() -> (Host, WgpuNode, Rc<RefCell<Vec<f32>>>) {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let moves: Rc<RefCell<Vec<f32>>> = Rc::new(RefCell::new(Vec::new()));
        let m = moves.clone();
        let slider = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let s = b.create_slider_impl(0.0, 0.0, 1.0, None, Rc::new(move |v| m.borrow_mut().push(v)), &Default::default());
            b.finish_impl(s.clone());
            s
        };
        force_layout(host.backend(), &slider, 100.0, 100.0);
        host.set_viewport(400.0, 800.0);
        (host, slider, moves)
    }

    /// A disabled slider is inert to the pointer: no jump on press, no
    /// drag capture. Before the vocabulary bound `slider(disabled = …)`
    /// this flag was never set for a slider; `pick_action` reading it is
    /// what keeps the knob from moving under the pointer.
    #[test]
    fn disabled_slider_neither_jumps_nor_drags() {
        let (mut host, slider, moves) = host_with_slider();
        host.backend().borrow_mut().set_disabled_impl(&slider, true);
        host.pointer_down(primary_press((50.0, 50.0)));
        host.pointer_move(primary_press((80.0, 50.0)));
        host.pointer_up(primary_press((80.0, 50.0)));
        assert!(moves.borrow().is_empty(), "a disabled slider must not report a value");
        assert!(host.active_press.is_none(), "nor capture the drag");

        host.backend().borrow_mut().set_disabled_impl(&slider, false);
        host.pointer_down(primary_press((50.0, 50.0)));
        assert_eq!(moves.borrow().len(), 1, "re-enabled, a press jumps the knob");
        host.pointer_up(primary_press((50.0, 50.0)));
    }

    /// A slider disabled mid-drag ends the drag: later pointer moves are
    /// not tracked (native sliders cancel tracking when disabled under the
    /// finger). Fails without the `SliderDrag` disabled check in
    /// `pointer_move`: the move after the disable reports a value.
    #[test]
    fn regression_wgpu_slider_disabled_mid_drag_keeps_tracking() {
        let (mut host, slider, moves) = host_with_slider();
        host.pointer_down(primary_press((20.0, 50.0)));
        host.pointer_move(primary_press((40.0, 50.0)));
        let before = moves.borrow().len();
        assert_eq!(before, 2, "precondition: press + one move tracked");
        host.backend().borrow_mut().set_disabled_impl(&slider, true);
        host.pointer_move(primary_press((80.0, 50.0)));
        assert_eq!(moves.borrow().len(), before, "no value after the slider went inert");
        assert!(host.active_press.is_none(), "the drag ended");
        host.pointer_up(primary_press((80.0, 50.0)));
    }

    // -------------------------------------------------------------
    // collect_touch_path
    // -------------------------------------------------------------

    fn always_consume() -> runtime_shared::TouchHandler {
        Rc::new(|_| TouchResponse::CONSUMED)
    }

    #[test]
    fn path_single_subscribed_root() {
        let backend = make_backend();
        let root;
        {
            let mut b = backend.borrow_mut();
            root = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&root, always_consume());
        }
        force_layout(&backend, &root, 100.0, 100.0);
        let mut path = Vec::new();
        collect_touch_path(&backend.borrow(), &root, 0.0, 0.0, (50.0, 50.0), &mut path);
        assert_eq!(path.len(), 1);
        assert!(Rc::ptr_eq(&path[0].node, &root));
    }

    #[test]
    fn path_outside_bounds_is_empty() {
        let backend = make_backend();
        let root;
        {
            let mut b = backend.borrow_mut();
            root = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&root, always_consume());
        }
        force_layout(&backend, &root, 100.0, 100.0);
        let mut path = Vec::new();
        // 200,200 is outside the 100×100 root.
        collect_touch_path(
            &backend.borrow(),
            &root,
            0.0,
            0.0,
            (200.0, 200.0),
            &mut path,
        );
        assert_eq!(path.len(), 0);
    }

    #[test]
    fn path_unsubscribed_root_returns_empty_even_when_hit() {
        let backend = make_backend();
        let root;
        {
            let mut b = backend.borrow_mut();
            root = b.create_view_impl(&Default::default());
            // No install_touch_handler call.
        }
        force_layout(&backend, &root, 100.0, 100.0);
        let mut path = Vec::new();
        collect_touch_path(&backend.borrow(), &root, 0.0, 0.0, (50.0, 50.0), &mut path);
        assert_eq!(path.len(), 0);
    }

    #[test]
    fn path_parent_and_child_both_subscribed() {
        let backend = make_backend();
        let parent;
        let child;
        {
            let mut b = backend.borrow_mut();
            parent = b.create_view_impl(&Default::default());
            child = b.create_view_impl(&Default::default());
            // Tag child first so it's a leaf, then the insert
            // moves it under parent.
            b.install_touch_handler_impl(&parent, always_consume());
            b.install_touch_handler_impl(&child, always_consume());
            let mut parent_for_insert = parent.clone();
            b.insert_impl(&mut parent_for_insert, child.clone());
        }
        force_layout(&backend, &parent, 100.0, 100.0);
        let mut path = Vec::new();
        collect_touch_path(
            &backend.borrow(),
            &parent,
            0.0,
            0.0,
            (50.0, 50.0),
            &mut path,
        );
        // Root-first: parent at [0], child at [1]. The dispatcher
        // iterates in reverse for deepest-first delivery.
        assert_eq!(path.len(), 2);
        assert!(Rc::ptr_eq(&path[0].node, &parent));
        assert!(Rc::ptr_eq(&path[1].node, &child));
    }

    #[test]
    fn path_only_child_subscribed() {
        let backend = make_backend();
        let parent;
        let child;
        {
            let mut b = backend.borrow_mut();
            parent = b.create_view_impl(&Default::default());
            child = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&child, always_consume());
            let mut parent_for_insert = parent.clone();
            b.insert_impl(&mut parent_for_insert, child.clone());
        }
        force_layout(&backend, &parent, 100.0, 100.0);
        let mut path = Vec::new();
        collect_touch_path(
            &backend.borrow(),
            &parent,
            0.0,
            0.0,
            (50.0, 50.0),
            &mut path,
        );
        assert_eq!(path.len(), 1);
        assert!(Rc::ptr_eq(&path[0].node, &child));
    }

    #[test]
    fn path_only_parent_subscribed() {
        let backend = make_backend();
        let parent;
        let child;
        {
            let mut b = backend.borrow_mut();
            parent = b.create_view_impl(&Default::default());
            child = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&parent, always_consume());
            let mut parent_for_insert = parent.clone();
            b.insert_impl(&mut parent_for_insert, child.clone());
        }
        force_layout(&backend, &parent, 100.0, 100.0);
        let mut path = Vec::new();
        collect_touch_path(
            &backend.borrow(),
            &parent,
            0.0,
            0.0,
            (50.0, 50.0),
            &mut path,
        );
        assert_eq!(path.len(), 1);
        assert!(Rc::ptr_eq(&path[0].node, &parent));
    }

    #[test]
    fn path_origin_matches_node_top_left() {
        // collect_touch_path returns each entry's absolute origin
        // — the value the dispatcher subtracts from the window
        // pointer to produce node-local coordinates. Verify it's
        // the literal top-left for a root at (0,0).
        let backend = make_backend();
        let root;
        {
            let mut b = backend.borrow_mut();
            root = b.create_view_impl(&Default::default());
            b.install_touch_handler_impl(&root, always_consume());
        }
        force_layout(&backend, &root, 100.0, 100.0);
        let mut path = Vec::new();
        collect_touch_path(&backend.borrow(), &root, 0.0, 0.0, (50.0, 50.0), &mut path);
        assert_eq!(path.len(), 1);
        assert_eq!(path[0].origin, (0.0, 0.0));
    }

    // -------------------------------------------------------------
    // absolute_origin
    // -------------------------------------------------------------

    #[test]
    fn absolute_origin_returns_zero_for_unmounted_node() {
        // A node that isn't reachable from any backend root (in
        // practice an unmount race) safely returns (0, 0). The
        // dispatcher uses this for the per-event origin recompute;
        // a panic here would crash on a touch during a screen
        // teardown.
        let backend = make_backend();
        let node = {
            let mut b = backend.borrow_mut();
            let n = b.create_view_impl(&Default::default());
            // Steal it out of `roots` to simulate an orphaned node.
            b.roots.retain(|x| !Rc::ptr_eq(x, &n));
            n
        };
        let origin = absolute_origin(&backend.borrow(), &node);
        assert_eq!(origin, (0.0, 0.0));
    }

    /// The simulator status-bar clock rendered the UTC time: the epoch
    /// reading was split into hour/minute with the local offset never
    /// applied, so a New York user at 08:05 EDT saw "12:05".
    #[test]
    fn regression_status_bar_clock_applies_local_offset() {
        // 2024-07-15T12:05:00Z.
        let t = 1_721_045_100_000;
        assert_eq!(super::clock_minute_of(t, 0), 12 * 60 + 5);
        assert_eq!(super::clock_minute_of(t, -240), 8 * 60 + 5);
        assert_eq!(super::clock_minute_of(t, 330), 17 * 60 + 35);
        // Wraps across midnight both ways.
        assert_eq!(super::clock_minute_of(t, 12 * 60), 5);
        assert_eq!(super::clock_minute_of(t, -13 * 60), 23 * 60 + 5);
    }

    // -------------------------------------------------------------
    // App-level keyboard sink (key down + up, focus loss)
    // -------------------------------------------------------------

    use runtime_shared::primitives::key::{AppKeyEvent, KeyOutcome, KeyPhase, KeyboardSink};
    use runtime_vocabulary::caps;

    /// A sink that records every event (and focus losses) it receives.
    fn recording_sink(
        outcome: KeyOutcome,
    ) -> (KeyboardSink, Rc<RefCell<Vec<AppKeyEvent>>>, Rc<std::cell::Cell<u32>>) {
        let events: Rc<RefCell<Vec<AppKeyEvent>>> = Rc::new(RefCell::new(Vec::new()));
        let lost = Rc::new(std::cell::Cell::new(0u32));
        let (e, l) = (events.clone(), lost.clone());
        let sink = KeyboardSink::new(
            move |ev| {
                e.borrow_mut().push(ev.clone());
                outcome
            },
            move || l.set(l.get() + 1),
        );
        (sink, events, lost)
    }

    fn physical(key: Key, text: Option<&str>, code: &str, pressed: bool) -> KeyEvent {
        KeyEvent {
            key,
            text: text.map(str::to_string),
            modifiers: Default::default(),
            pressed,
            code: code.to_string(),
            repeat: false,
        }
    }

    /// Regression: `Host::key` returned early for every release, so the
    /// app-level key hook only ever saw key-DOWN — a game could never
    /// tell a held "W" had been let go. Both phases must reach the sink,
    /// with the shell's physical `code` and repeat flag.
    #[test]
    fn regression_wgpu_app_key_sink_never_saw_key_releases() {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let (sink, events, _) = recording_sink(KeyOutcome::Default);
        caps::AppEnvOps::set_keyboard_sink(&mut *host.backend().borrow_mut(), Some(sink));

        host.key(&physical(Key::Character, Some("w"), "KeyW", true));
        host.key(&KeyEvent { repeat: true, ..physical(Key::Character, Some("w"), "KeyW", true) });
        host.key(&physical(Key::Character, Some("w"), "KeyW", false));
        host.key(&physical(Key::Shift, None, "ShiftLeft", true));
        host.key(&physical(Key::Shift, None, "ShiftLeft", false));

        let got: Vec<(KeyPhase, String, String, bool)> = events
            .borrow()
            .iter()
            .map(|e| (e.phase, e.key.clone(), e.code.clone(), e.repeat))
            .collect();
        assert_eq!(
            got,
            vec![
                (KeyPhase::Down, "w".into(), "KeyW".into(), false),
                (KeyPhase::Down, "w".into(), "KeyW".into(), true),
                (KeyPhase::Up, "w".into(), "KeyW".into(), false),
                (KeyPhase::Down, "Shift".into(), "ShiftLeft".into(), false),
                (KeyPhase::Up, "Shift".into(), "ShiftLeft".into(), false),
            ],
        );
    }

    /// The focused-input path stays press-only: a release must not type
    /// the character a second time.
    #[test]
    fn key_release_reaches_sink_but_not_focused_input() {
        let (mut host, _input, edits) = host_with_text_input();
        let (sink, events, _) = recording_sink(KeyOutcome::Default);
        caps::AppEnvOps::set_keyboard_sink(&mut *host.backend().borrow_mut(), Some(sink));
        host.pointer_down(primary_press((50.0, 50.0)));
        assert!(host.focused_input().is_some());

        host.key(&physical(Key::Character, Some("a"), "KeyA", true));
        host.key(&physical(Key::Character, Some("a"), "KeyA", false));
        assert_eq!(edits.borrow().as_slice(), &["a".to_string()], "one press → one edit");
        assert_eq!(events.borrow().len(), 2, "the sink still saw down AND up");
    }

    /// `PreventDefault` from the sink claims the key: the focused input
    /// never sees it. `None` removes the sink: nothing is delivered.
    #[test]
    fn sink_prevent_default_claims_key_and_none_uninstalls() {
        let (mut host, _input, edits) = host_with_text_input();
        let (sink, events, _) = recording_sink(KeyOutcome::PreventDefault);
        caps::AppEnvOps::set_keyboard_sink(&mut *host.backend().borrow_mut(), Some(sink));
        host.pointer_down(primary_press((50.0, 50.0)));
        assert!(host.key(&char_key("a")), "claimed key reports consumed");
        assert!(edits.borrow().is_empty(), "claimed key never reaches the input");

        caps::AppEnvOps::set_keyboard_sink(&mut *host.backend().borrow_mut(), None);
        host.key(&char_key("b"));
        host.focus_lost();
        assert_eq!(events.borrow().len(), 1, "no delivery after the sink is removed");
        assert_eq!(edits.borrow().as_slice(), &["b".to_string()]);
    }

    /// Window blur → `EventSink::focus_lost` → the sink's `focus_lost`,
    /// so the dispatcher can synthesize releases for held keys.
    #[test]
    fn focus_lost_reaches_the_keyboard_sink() {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let (sink, _, lost) = recording_sink(KeyOutcome::Default);
        caps::AppEnvOps::set_keyboard_sink(&mut *host.backend().borrow_mut(), Some(sink));
        render_api::EventSink::focus_lost(&mut host);
        assert_eq!(lost.get(), 1);
    }

    /// Regression: `Host::key` read the sink with
    /// `if let Some(h) = self.backend.borrow().app_key_handler.clone() { .. }`
    /// — the temporary `Ref` lives for the whole if-let block (Rust 2021),
    /// so a listener that added or removed a listener mid-dispatch (which
    /// re-enters `set_keyboard_sink` through `try_borrow_mut`) always found
    /// the backend borrowed. Fails pre-fix: `try_borrow_mut` errs inside
    /// the sink.
    #[test]
    fn regression_wgpu_key_dispatch_held_backend_borrow_during_sink() {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let backend = host.backend().clone();
        let reinstalled = Rc::new(std::cell::Cell::new(false));
        let (b, r) = (Rc::downgrade(&backend), reinstalled.clone());
        let sink = KeyboardSink::new(
            move |_ev| {
                // What the boot-wired keyboard host does when the last
                // listener drops mid-dispatch.
                let backend = b.upgrade().unwrap();
                if let Ok(mut be) = backend.try_borrow_mut() {
                    caps::AppEnvOps::set_keyboard_sink(&mut *be, None);
                    r.set(true);
                }
                KeyOutcome::Default
            },
            || {},
        );
        caps::AppEnvOps::set_keyboard_sink(&mut *backend.borrow_mut(), Some(sink));
        host.key(&physical(Key::Escape, None, "Escape", true));
        assert!(reinstalled.get(), "the sink must run with the backend unborrowed");
        assert!(backend.borrow().keyboard_sink.is_none());

        // Same for the focus-loss entry point.
        let r2 = Rc::new(std::cell::Cell::new(false));
        let (b, r) = (Rc::downgrade(&backend), r2.clone());
        let sink = KeyboardSink::new(
            |_| KeyOutcome::Default,
            move || r.set(b.upgrade().unwrap().try_borrow_mut().is_ok()),
        );
        caps::AppEnvOps::set_keyboard_sink(&mut *backend.borrow_mut(), Some(sink));
        host.focus_lost();
        assert!(r2.get(), "focus_lost runs the sink with the backend unborrowed");
    }

    #[test]
    fn regression_wgpu_ctrl_chord_key_was_empty() {
        let mut ev = KeyEvent {
            key: Key::Character,
            text: None,
            modifiers: Default::default(),
            pressed: true,
            code: "KeyS".to_string(),
            repeat: false,
        };
        ev.modifiers.ctrl = true;
        assert_eq!(app_key_event(&ev).key, "s");
        ev.modifiers.shift = true;
        assert_eq!(app_key_event(&ev).key, "S");
        ev.code = "Digit4".to_string();
        assert_eq!(app_key_event(&ev).key, "4");
        // Real text always wins over the code fallback.
        ev.text = Some("$".to_string());
        assert_eq!(app_key_event(&ev).key, "$");
    }

    #[test]
    fn app_key_event_web_names() {
        let ev = |key, text: Option<&str>| app_key_event(&physical(key, text, "", true)).key;
        assert_eq!(ev(Key::F(5), None), "F5");
        assert_eq!(ev(Key::Shift, None), "Shift");
        assert_eq!(ev(Key::Control, None), "Control");
        assert_eq!(ev(Key::Alt, None), "Alt");
        assert_eq!(ev(Key::Meta, None), "Meta");
        assert_eq!(ev(Key::PageDown, None), "PageDown");
        assert_eq!(ev(Key::Character, Some(" ")), " ");
        assert_eq!(ev(Key::Unknown, None), "");
        let up = app_key_event(&KeyEvent { repeat: true, ..physical(Key::Enter, None, "Enter", false) });
        assert_eq!(up.phase, KeyPhase::Up);
        assert!(!up.repeat, "a release is never a repeat");
    }

    // -------------------------------------------------------------
    // App-level pointer sink (mouse buttons / moves / wheel, lock)
    // -------------------------------------------------------------

    use runtime_shared::pointer_input::{AppPointerEvent, MouseButton, PointerSink};

    #[derive(Default)]
    struct PointerLog {
        events: RefCell<Vec<AppPointerEvent>>,
        locks: RefCell<Vec<bool>>,
        focus_lost: std::cell::Cell<u32>,
    }

    fn recording_pointer_sink(outcome: PointerOutcome) -> (PointerSink, Rc<PointerLog>) {
        let log = Rc::new(PointerLog::default());
        let (a, b, c) = (log.clone(), log.clone(), log.clone());
        let sink = PointerSink::new(
            move |e| {
                a.events.borrow_mut().push(e.clone());
                outcome
            },
            move |l| b.locks.borrow_mut().push(l),
            move || c.focus_lost.set(c.focus_lost.get() + 1),
        );
        (sink, log)
    }

    fn mouse(button: PointerButton, at: (f32, f32)) -> PointerEvent {
        PointerEvent { id: render_api::PointerId::MOUSE, button, position: at }
    }

    fn install_pointer_sink(host: &Host, sink: Option<PointerSink>) {
        caps::AppEnvOps::set_pointer_sink(&mut *host.backend().borrow_mut(), sink);
    }

    /// Mouse down / move / up / wheel reach the app sink with buttons,
    /// movement deltas, wheel amounts and the shell's modifier state;
    /// finger touches (non-MOUSE ids) never do.
    #[test]
    fn wgpu_mouse_events_reach_app_pointer_sink() {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let (sink, log) = recording_pointer_sink(PointerOutcome::Default);
        install_pointer_sink(&host, Some(sink));
        render_api::EventSink::modifiers_changed(
            &mut host,
            render_api::KeyModifiers { shift: true, ..Default::default() },
        );

        render_api::EventSink::pointer_move(&mut host, mouse(PointerButton::Primary, (10.0, 10.0)));
        render_api::EventSink::pointer_move(&mut host, mouse(PointerButton::Primary, (15.0, 7.0)));
        render_api::EventSink::pointer_down(&mut host, mouse(PointerButton::Secondary, (15.0, 7.0)));
        render_api::EventSink::pointer_up(&mut host, mouse(PointerButton::Secondary, (15.0, 7.0)));
        render_api::EventSink::scroll(&mut host, ScrollEvent { position: (15.0, 7.0), delta: (0.0, 24.0), phase: ScrollPhase::Unknown });
        // A finger: not app-pointer input.
        render_api::EventSink::pointer_down(
            &mut host,
            PointerEvent { id: render_api::PointerId(7), button: PointerButton::Primary, position: (1.0, 1.0) },
        );

        let ev = log.events.borrow();
        let got: Vec<_> = ev.iter().map(|e| (e.phase, e.button, e.x, e.y, e.dx, e.dy)).collect();
        assert_eq!(
            got,
            vec![
                (PointerPhase::Move, None, 10.0, 10.0, 0.0, 0.0),
                (PointerPhase::Move, None, 15.0, 7.0, 5.0, -3.0),
                (PointerPhase::Down, Some(MouseButton::Secondary), 15.0, 7.0, 0.0, 0.0),
                (PointerPhase::Up, Some(MouseButton::Secondary), 15.0, 7.0, 0.0, 0.0),
                (PointerPhase::Wheel, None, 15.0, 7.0, 0.0, 0.0),
            ],
        );
        assert_eq!(ev[4].wheel_dy, 24.0, "wheel keeps the web deltaY sign");
        assert!(ev.iter().all(|e| e.shift), "modifier state stamped on every event");
    }

    /// `PreventDefault` on a down claims the press: the engine's own
    /// focus handling never runs (the text input stays unfocused).
    /// Without the claim the same click focuses it.
    #[test]
    fn wgpu_pointer_sink_prevent_default_skips_engine_press() {
        let (mut host, _input, _) = host_with_text_input();
        let (sink, _log) = recording_pointer_sink(PointerOutcome::PreventDefault);
        install_pointer_sink(&host, Some(sink));
        render_api::EventSink::pointer_down(&mut host, primary_press((50.0, 50.0)));
        render_api::EventSink::pointer_up(&mut host, primary_press((50.0, 50.0)));
        assert!(host.focused_input().is_none(), "claimed press must not focus the input");

        let (sink, _log) = recording_pointer_sink(PointerOutcome::Default);
        install_pointer_sink(&host, Some(sink));
        render_api::EventSink::pointer_down(&mut host, primary_press((50.0, 50.0)));
        assert!(host.focused_input().is_some(), "unclaimed press keeps the engine default");
    }

    /// `set_fullscreen` reaches the shell's full-screen switch once a
    /// backend with one is started, and does nothing without one.
    #[test]
    fn wgpu_set_fullscreen_reaches_the_shell_hook() {
        let host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        runtime_vocabulary::backend::install_env_services(host.backend());
        runtime_shared::host::set_fullscreen(true); // no hook: nothing to call
        let requests: Rc<RefCell<Vec<bool>>> = Rc::default();
        let r = requests.clone();
        host.set_fullscreen_hook(move |on| r.borrow_mut().push(on));
        runtime_vocabulary::backend::install_env_services(host.backend());
        runtime_shared::host::set_fullscreen(true);
        runtime_shared::host::set_fullscreen(false);
        assert_eq!(*requests.borrow(), vec![true, false]);
        runtime_shared::host::install_fullscreen_setter(None);
    }

    /// `WgpuBackend` reported no URL opener, so `open_url` was a logged
    /// no-op on every GPU shell (#3181: "Open in browser" did nothing on
    /// macOS). The shell's opener now reaches `open_url`, and without one
    /// `can_open_urls()` stays false.
    #[test]
    fn regression_3181_open_url_reaches_the_shell_opener() {
        let host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        runtime_vocabulary::backend::install_env_services(host.backend());
        assert!(!runtime_shared::host::can_open_urls(), "no opener without a shell");
        let opened: Rc<RefCell<Vec<String>>> = Rc::default();
        let o = opened.clone();
        host.set_url_opener(move |url| o.borrow_mut().push(url.to_owned()));
        runtime_vocabulary::backend::install_env_services(host.backend());
        assert!(runtime_shared::host::can_open_urls());
        runtime_shared::host::open_url("https://example.com/a");
        runtime_shared::host::open_url_in_place("https://example.com/b");
        assert_eq!(*opened.borrow(), ["https://example.com/a", "https://example.com/b"]);
        runtime_shared::host::install_url_opener(None);
    }

    /// The GPU engine had no `url_in_place_opener`, so in a browser tab
    /// `open_url_in_place` went to the new-tab opener instead of replacing
    /// the tab. A shell's in-place opener now takes it; `open_url` still
    /// opens through the URL opener.
    #[test]
    fn regression_gpu_open_url_in_place_opened_a_new_tab() {
        let host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let log: Rc<RefCell<Vec<String>>> = Rc::default();
        let (new_tab, same_tab) = (log.clone(), log.clone());
        host.set_url_opener(move |url| new_tab.borrow_mut().push(format!("new {url}")));
        host.set_url_in_place_opener(move |url| same_tab.borrow_mut().push(format!("here {url}")));
        runtime_vocabulary::backend::install_env_services(host.backend());
        runtime_shared::host::open_url_in_place("https://example.com/checkout");
        runtime_shared::host::open_url("https://example.com/help");
        assert_eq!(*log.borrow(), ["here https://example.com/checkout", "new https://example.com/help"]);
        runtime_shared::host::install_url_opener(None);
        runtime_shared::host::install_url_in_place_opener(None);
    }

    /// Lock / cursor requests reach the shell hook; the shell's answer
    /// reaches the sink; while locked, raw motion becomes `Move` dx/dy at
    /// the lock point (and is ignored when unlocked); sink teardown
    /// releases the lock and shows the cursor.
    #[test]
    fn wgpu_pointer_lock_round_trips_through_shell_hook() {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let requests: Rc<RefCell<Vec<PointerControl>>> = Rc::default();
        let r = requests.clone();
        host.set_pointer_control_hook(move |c| r.borrow_mut().push(c));
        let (sink, log) = recording_pointer_sink(PointerOutcome::Default);
        install_pointer_sink(&host, Some(sink));
        render_api::EventSink::pointer_move(&mut host, mouse(PointerButton::Primary, (40.0, 30.0)));

        render_api::EventSink::mouse_motion(&mut host, 9.0, 9.0); // unlocked: ignored
        caps::AppEnvOps::set_pointer_lock(&mut *host.backend().borrow_mut(), true);
        caps::AppEnvOps::set_cursor_hidden(&mut *host.backend().borrow_mut(), true);
        assert_eq!(*requests.borrow(), vec![PointerControl::Lock(true), PointerControl::HideCursor(true)]);

        render_api::EventSink::pointer_lock_changed(&mut host, true);
        render_api::EventSink::pointer_lock_changed(&mut host, true); // deduped
        assert_eq!(*log.locks.borrow(), vec![true]);
        render_api::EventSink::mouse_motion(&mut host, 3.0, -2.0);
        {
            let ev = log.events.borrow();
            let last = ev.last().unwrap();
            assert_eq!(ev.len(), 2, "the unlocked raw motion was not delivered");
            assert_eq!((last.phase, last.x, last.y, last.dx, last.dy), (PointerPhase::Move, 40.0, 30.0, 3.0, -2.0));
        }

        requests.borrow_mut().clear();
        install_pointer_sink(&host, None);
        assert_eq!(*requests.borrow(), vec![PointerControl::Lock(false), PointerControl::HideCursor(false)]);
    }

    /// Without a shell hook, a lock request goes nowhere and nothing ever
    /// reports `true` (honest "unsupported").
    #[test]
    fn wgpu_pointer_lock_without_shell_hook_is_never_granted() {
        let host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let (sink, log) = recording_pointer_sink(PointerOutcome::Default);
        install_pointer_sink(&host, Some(sink));
        caps::AppEnvOps::set_pointer_lock(&mut *host.backend().borrow_mut(), true);
        assert!(log.locks.borrow().is_empty());
        assert!(!host.backend().borrow().pointer_locked);
    }

    /// Window blur while locked: the shell is told to release its grab,
    /// the sink hears `lock_changed(false)` and `focus_lost`, and the app
    /// state flips to unfocused (and back on `focus_gained`).
    #[test]
    fn regression_wgpu_focus_loss_drops_pointer_lock() {
        runtime_shared::app_state::reset_for_tests();
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let requests: Rc<RefCell<Vec<PointerControl>>> = Rc::default();
        let r = requests.clone();
        host.set_pointer_control_hook(move |c| r.borrow_mut().push(c));
        let (sink, log) = recording_pointer_sink(PointerOutcome::Default);
        install_pointer_sink(&host, Some(sink));
        caps::AppEnvOps::set_pointer_lock(&mut *host.backend().borrow_mut(), true);
        render_api::EventSink::pointer_lock_changed(&mut host, true);

        render_api::EventSink::focus_lost(&mut host);
        assert_eq!(*log.locks.borrow(), vec![true, false]);
        assert_eq!(log.focus_lost.get(), 1);
        assert_eq!(requests.borrow().last(), Some(&PointerControl::Lock(false)));
        assert!(!runtime_shared::app_state::current().focused);
        // The shell's own late answer to the release is a no-op.
        render_api::EventSink::pointer_lock_changed(&mut host, false);
        assert_eq!(*log.locks.borrow(), vec![true, false]);

        render_api::EventSink::focus_gained(&mut host);
        assert!(runtime_shared::app_state::current().focused);
        render_api::EventSink::app_visibility(&mut host, false);
        assert!(!runtime_shared::app_state::current().visible);
        runtime_shared::app_state::reset_for_tests();
    }

    /// Same re-entrancy rule as the keyboard: the sink runs with the
    /// backend unborrowed, so a listener can remove the source mid-event.
    #[test]
    fn wgpu_pointer_sink_runs_with_backend_unborrowed() {
        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let backend = host.backend().clone();
        let ok = Rc::new(std::cell::Cell::new(false));
        let (b, o) = (Rc::downgrade(&backend), ok.clone());
        let sink = PointerSink::new(
            move |_| {
                let backend = b.upgrade().unwrap();
                if let Ok(mut be) = backend.try_borrow_mut() {
                    caps::AppEnvOps::set_pointer_sink(&mut *be, None);
                    o.set(true);
                }
                PointerOutcome::Default
            },
            |_| {},
            || {},
        );
        install_pointer_sink(&host, Some(sink));
        render_api::EventSink::scroll(&mut host, ScrollEvent { position: (0.0, 0.0), delta: (0.0, 1.0), phase: ScrollPhase::Unknown });
        assert!(ok.get());
        assert!(backend.borrow().pointer_sink.is_none());
    }

    // -------------------------------------------------------------
    // user_activity() — the one seam every GPU shell feeds
    // -------------------------------------------------------------

    /// Regression: no GPU host fed `runtime_shared::user_activity`, so an
    /// idle clock built on `user_activity()` (kiosk "still there?",
    /// session timeout) expired while the person was clicking, typing and
    /// scrolling on the winit / web-canvas / mobile GPU shells. Driven
    /// through `EventSink`, the trait every shell calls.
    ///
    /// Each check starts from `reset_for_tests()`: the throttle reads the
    /// process-global clock, which another test may have installed, so two
    /// reports in one check could legitimately collapse into one tick.
    #[test]
    fn regression_wgpu_input_never_reported_user_activity() {
        use render_api::{EventSink, PointerEvent, PointerId};
        use runtime_shared::user_activity;

        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let mut ticks = |f: &mut dyn FnMut(&mut Host)| {
            user_activity::reset_for_tests();
            f(&mut host);
            user_activity::count()
        };
        let at = |button| PointerEvent { id: PointerId::MOUSE, button, position: (5.0, 5.0) };
        let touch = PointerEvent { id: PointerId(1), button: PointerButton::Primary, position: (5.0, 5.0) };

        assert_eq!(ticks(&mut |h| EventSink::pointer_down(h, at(PointerButton::Primary))), 1, "mouse down");
        assert_eq!(ticks(&mut |h| EventSink::pointer_down(h, at(PointerButton::Secondary))), 1, "right click");
        assert_eq!(ticks(&mut |h| EventSink::pointer_down(h, touch.clone())), 1, "touch begin");
        assert_eq!(
            ticks(&mut |h| EventSink::scroll(h, ScrollEvent { position: (5.0, 5.0), delta: (0.0, 3.0), phase: ScrollPhase::Unknown })),
            1,
            "wheel"
        );
        assert_eq!(
            ticks(&mut |h| { EventSink::key(h, &physical(Key::Character, Some("w"), "KeyW", true)); }),
            1,
            "key press"
        );
        // Not activity: moves, releases, key-ups.
        assert_eq!(ticks(&mut |h| EventSink::pointer_move(h, at(PointerButton::Primary))), 0, "move");
        assert_eq!(ticks(&mut |h| EventSink::pointer_up(h, at(PointerButton::Primary))), 0, "release");
        assert_eq!(
            ticks(&mut |h| { EventSink::key(h, &physical(Key::Character, Some("w"), "KeyW", false)); }),
            0,
            "key up"
        );
    }

    /// Observe-only: a press / wheel / key an app-level listener claims
    /// with `PreventDefault` is still activity — the report runs before the
    /// sinks and never changes their outcome.
    #[test]
    fn wgpu_claimed_input_still_counts_as_user_activity() {
        use render_api::{EventSink, PointerEvent, PointerId};
        use runtime_shared::primitives::key::{KeyOutcome, KeyboardSink};
        use runtime_shared::user_activity;

        let mut host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let (sink, log) = recording_pointer_sink(PointerOutcome::PreventDefault);
        install_pointer_sink(&host, Some(sink));
        host.backend().borrow_mut().keyboard_sink =
            Some(KeyboardSink::new(|_| KeyOutcome::PreventDefault, || {}));

        user_activity::reset_for_tests();
        EventSink::pointer_down(
            &mut host,
            PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: (1.0, 1.0) },
        );
        assert_eq!((user_activity::count(), log.events.borrow().len()), (1, 1), "claimed press");
        user_activity::reset_for_tests();
        EventSink::scroll(&mut host, ScrollEvent { position: (1.0, 1.0), delta: (0.0, 1.0), phase: ScrollPhase::Unknown });
        assert_eq!(user_activity::count(), 1, "claimed wheel");
        user_activity::reset_for_tests();
        assert!(
            EventSink::key(&mut host, &physical(Key::Character, Some("w"), "KeyW", true)),
            "the keyboard sink's claim stands"
        );
        assert_eq!(user_activity::count(), 1, "claimed key");
    }

    // -------------------------------------------------------------
    // Scroll axes — wheel / pan routing, clamping, content extent
    // -------------------------------------------------------------

    fn px_rules(w: f32, h: f32) -> runtime_shared::StyleRules {
        use runtime_shared::{Length, Tokenized};
        runtime_shared::StyleRules {
            width: Some(Tokenized::Literal(Length::Px(w))),
            height: Some(Tokenized::Literal(Length::Px(h))),
            ..Default::default()
        }
    }

    /// A 100×100 root view holding a `scroll_view(axis)` whose single
    /// auto-sized content column holds a 300×300 block — so the content
    /// overflows the viewport by 200 on both axes only if the scroller
    /// leaves that axis unconstrained. Returns the host, the scroll
    /// view, and the log its `on_scroll` writes.
    fn host_with_scroller(
        axis: runtime_shared::ScrollAxis,
    ) -> (Host, WgpuNode, Rc<RefCell<Vec<(f32, f32)>>>) {
        let host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let log: Rc<RefCell<Vec<(f32, f32)>>> = Rc::new(RefCell::new(Vec::new()));
        let l = log.clone();
        let sv = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            let mut sv = b.create_scroll_view_impl(
                axis,
                Some(Rc::new(move |x, y| l.borrow_mut().push((x, y)))),
                &Default::default(),
            );
            let mut content = b.create_view_impl(&Default::default());
            let block = b.create_view_impl(&Default::default());
            let block_layout = block.borrow().layout;
            b.layout.set_style(block_layout, &px_rules(300.0, 300.0));
            b.insert_impl(&mut content, block);
            b.insert_impl(&mut sv, content);
            b.insert_impl(&mut root, sv.clone());
            b.finish_impl(root.clone());
            let root_layout = root.borrow().layout;
            b.layout.compute(root_layout, 100.0, 100.0);
            sv
        };
        (host, sv, log)
    }

    fn offsets(sv: &WgpuNode) -> (f32, f32) {
        match &sv.borrow().kind {
            NodeKind::ScrollView { offset_x, offset_y, .. } => (*offset_x, *offset_y),
            other => panic!("not a scroll view: {other:?}"),
        }
    }

    fn wheel(host: &mut Host, delta: (f32, f32)) {
        host.scroll(ScrollEvent { position: (50.0, 50.0), delta, phase: ScrollPhase::Unknown });
    }

    #[test]
    fn regression_tooltip_at_scroll_end_keeps_wheel_limit_and_thumb_stable() {
        use runtime_shared::primitives::portal::{AnchorTarget, PortalTarget, ViewportRect};
        use runtime_shared::ScrollAxis;
        let (mut host, sv, _) = host_with_scroller(ScrollAxis::Vertical);
        let backend = host.backend().clone();
        let mut row = {
            let mut b = backend.borrow_mut();
            let row = b.create_view_impl(&Default::default());
            // The last row is the containing block for the absolute portal.
            let mut style = px_rules(100.0, 20.0);
            style.position = Some(runtime_shared::Position::Relative);
            b.layout.set_style(row.borrow().layout, &style);
            let mut content = sv.borrow().children[0].clone();
            b.insert_impl(&mut content, row.clone());
            row
        };
        let at_end = |host: &mut Host, phase: &str| {
            crate::renderer::lay_out(&backend, [100.0, 100.0]);
            assert_eq!(scroll_max(&backend.borrow(), &sv), (0.0, 220.0), "{phase}");
            wheel(host, (0.0, 30.0));
            assert_eq!(offsets(&sv), (0.0, 220.0), "{phase}");
            crate::renderer::scrollbar_thumbs(
                ScrollAxis::Vertical, (0.0, 0.0, 100.0, 100.0),
                scrollview_content_extent(&backend.borrow(), &sv), offsets(&sv),
            )
        };
        crate::renderer::lay_out(&backend, [100.0, 100.0]);
        wheel(&mut host, (0.0, 1000.0));
        let before = at_end(&mut host, "before opening");
        assert_eq!(before.len(), 1);
        let tooltip = {
            let mut b = backend.borrow_mut();
            let target = PortalTarget::Anchor {
                target: AnchorTarget::from_fn(|| Some(ViewportRect {
                    x: 0.0, y: 80.0, width: 100.0, height: 20.0,
                })),
                side: Default::default(),
                align: Default::default(),
                offset: 0.0,
                collision_insets: runtime_shared::safe_area::EdgeInsets::ZERO,
            };
            let mut tooltip = b.create_portal_impl(target, None, false, &Default::default());
            let hint = b.create_view_impl(&Default::default());
            b.layout.set_style(hint.borrow().layout, &px_rules(40.0, 20.0));
            b.insert_impl(&mut tooltip, hint);
            b.insert_impl(&mut row, tooltip.clone());
            tooltip
        };
        assert_eq!(at_end(&mut host, "open"), before);
        backend.borrow_mut().remove_child_impl(&row, &tooltip);
        backend.borrow_mut().release_subtree_impl(&tooltip);
        assert_eq!(at_end(&mut host, "closed"), before);
    }

    /// The scroller's Taffy frame is bounded by its parent on every
    /// SCROLLING axis (a `flex_grow` scroller must not grow to its
    /// content there; on a non-scrolling axis it sizes to the content,
    /// as a CSS horizontal scroller is as tall as its row), and the
    /// content extent is unclipped exactly on the scrolling axes:
    /// `Both` reports the 300×300 block on both, `Vertical` clips the
    /// cross (X) axis to the frame.
    #[test]
    fn scroll_content_extent_is_unclipped_on_each_scrolling_axis() {
        use runtime_shared::ScrollAxis;
        for (axis, want_frame, want_extent) in [
            (ScrollAxis::Both, (100.0, 100.0), (300.0, 300.0)),
            (ScrollAxis::Vertical, (100.0, 100.0), (100.0, 300.0)),
            (ScrollAxis::Horizontal, (100.0, 300.0), (300.0, 300.0)),
        ] {
            let (host, sv, _) = host_with_scroller(axis);
            let b = host.backend().borrow();
            let frame = b.layout.frame_of(sv.borrow().layout);
            assert_eq!((frame.width, frame.height), want_frame, "{axis:?} viewport frame");
            assert_eq!(scrollview_content_extent(&b, &sv), want_extent, "{axis:?} content extent");
        }
    }

    /// `ScrollAxis::Both`: each wheel delta drives its own offset, each
    /// clamped to its own `[0, content - viewport]` range, and every
    /// change reports BOTH offsets through `on_scroll`.
    #[test]
    fn two_axis_wheel_scrolls_and_clamps_both_offsets() {
        let (mut host, sv, log) = host_with_scroller(runtime_shared::ScrollAxis::Both);
        wheel(&mut host, (30.0, 40.0));
        assert_eq!(offsets(&sv), (30.0, 40.0), "both axes move independently");
        wheel(&mut host, (1000.0, 1000.0));
        assert_eq!(offsets(&sv), (200.0, 200.0), "each axis clamps at content - viewport");
        wheel(&mut host, (-5000.0, 0.0));
        assert_eq!(offsets(&sv), (0.0, 200.0), "one axis clamps at 0 while the other holds");
        assert_eq!(
            log.borrow().as_slice(),
            &[(30.0, 40.0), (200.0, 200.0), (0.0, 200.0)],
            "on_scroll reports both offsets on every change",
        );
    }

    /// A single-axis scroller takes only its own axis's wheel delta and
    /// never moves its cross-axis offset. A horizontal one picks up a
    /// gesture only when the horizontal component leads.
    #[test]
    fn single_axis_wheel_never_moves_the_cross_offset() {
        let (mut host, sv, _) = host_with_scroller(runtime_shared::ScrollAxis::Vertical);
        wheel(&mut host, (30.0, 40.0));
        assert_eq!(offsets(&sv), (0.0, 40.0));

        let (mut host, sv, _) = host_with_scroller(runtime_shared::ScrollAxis::Horizontal);
        wheel(&mut host, (40.0, 30.0));
        assert_eq!(offsets(&sv), (40.0, 0.0));
    }

    /// Shift turns a vertical-only wheel horizontal, as browsers do, so
    /// a mouse with one wheel can still scroll a horizontal scroller.
    #[test]
    fn shift_wheel_scrolls_a_horizontal_scroller() {
        let (mut host, sv, _) = host_with_scroller(runtime_shared::ScrollAxis::Horizontal);
        wheel(&mut host, (0.0, 40.0));
        assert_eq!(offsets(&sv), (0.0, 0.0), "a plain vertical wheel is not its gesture");
        host.modifiers_changed(render_api::KeyModifiers { shift: true, ..Default::default() });
        wheel(&mut host, (0.0, 40.0));
        assert_eq!(offsets(&sv), (40.0, 0.0));
    }

    /// The `on_wheel` log of [`wheel_logger`]: each event's kind,
    /// deltas, scale, rotation and view-local position.
    type WheelLog = Rc<RefCell<Vec<(runtime_shared::WheelKind, f32, f32, f32, f32, (f32, f32))>>>;

    /// Install an `on_wheel` on `node` through the real
    /// `InputOps::install_wheel_handler`, logging into `log` and
    /// answering `consumed`.
    fn wheel_logger(host: &Host, node: &WgpuNode, log: &WheelLog, consumed: bool) {
        use runtime_vocabulary::caps::InputOps;
        let l = log.clone();
        host.backend().borrow_mut().install_wheel_handler(
            node,
            Rc::new(move |ev: &runtime_shared::WheelEvent| {
                l.borrow_mut().push((
                    ev.kind,
                    ev.delta_x,
                    ev.delta_y,
                    ev.scale,
                    ev.rotation,
                    (ev.position.x, ev.position.y),
                ));
                TouchResponse { consumed, ..Default::default() }
            }),
        );
    }

    /// Regression for #2968: a macOS trackpad pinch on the GPU host was
    /// dropped, so a view zooming through `on_wheel` (the zoom SDK's
    /// `wheel_handler`) never heard it. It now arrives as
    /// `WheelKind::Zoom` with the shell's incremental scale, as AppKit's
    /// `magnify:` does, and scrolls nothing even when unconsumed.
    #[test]
    fn regression_trackpad_pinch_reaches_on_wheel_as_zoom() {
        use runtime_shared::WheelKind;
        let (mut host, sv, _) = host_with_scroller(runtime_shared::ScrollAxis::Vertical);
        let log: WheelLog = Default::default();
        wheel_logger(&host, &sv, &log, false);
        host.gesture(GestureEvent { position: (30.0, 40.0), kind: GestureKind::Zoom { scale: 1.25 } });
        host.gesture(GestureEvent {
            position: (30.0, 40.0),
            kind: GestureKind::Rotate { radians: 0.5 },
        });
        assert_eq!(
            log.borrow().as_slice(),
            &[
                (WheelKind::Zoom, 0.0, 0.0, 1.25, 0.0, (30.0, 40.0)),
                (WheelKind::Rotate, 0.0, 0.0, 1.0, 0.5, (30.0, 40.0)),
            ],
        );
        assert_eq!(offsets(&sv), (0.0, 0.0), "a pinch never scrolls");
    }

    /// Regression for #2968: ctrl+wheel (a mouse user's zoom, and how a
    /// browser reports a trackpad pinch) scrolled the scroll view under
    /// the cursor. It is a `WheelKind::Zoom` with web's conversion
    /// (`zoom_scale_from_wheel`), and scrolls nothing.
    #[test]
    fn regression_ctrl_wheel_is_a_zoom_not_a_scroll() {
        use runtime_shared::WheelKind;
        let (mut host, sv, _) = host_with_scroller(runtime_shared::ScrollAxis::Vertical);
        let log: WheelLog = Default::default();
        wheel_logger(&host, &sv, &log, false);
        host.modifiers_changed(render_api::KeyModifiers { ctrl: true, ..Default::default() });
        wheel(&mut host, (0.0, -5.0));
        wheel(&mut host, (0.0, 120.0));
        let want_in = runtime_shared::wheel::zoom_scale_from_wheel(-5.0);
        let want_out = runtime_shared::wheel::zoom_scale_from_wheel(120.0);
        assert!(want_in > 1.0 && want_out < 1.0);
        assert_eq!(
            log.borrow().as_slice(),
            &[
                (WheelKind::Zoom, 0.0, 0.0, want_in, 0.0, (50.0, 50.0)),
                (WheelKind::Zoom, 0.0, 0.0, want_out, 0.0, (50.0, 50.0)),
            ],
        );
        assert_eq!(offsets(&sv), (0.0, 0.0), "ctrl+wheel never scrolls");
    }

    /// A plain wheel reaches `on_wheel` as `WheelKind::Scroll` with its
    /// deltas; the scroll view under it still scrolls unless a handler
    /// consumes the wheel, as web's `preventDefault` stops the page.
    #[test]
    fn wheel_reaches_on_wheel_and_a_consuming_handler_stops_the_scroll() {
        use runtime_shared::WheelKind;
        let (mut host, sv, _) = host_with_scroller(runtime_shared::ScrollAxis::Vertical);
        let log: WheelLog = Default::default();
        wheel_logger(&host, &sv, &log, false);
        wheel(&mut host, (0.0, 40.0));
        assert_eq!(log.borrow().as_slice(), &[(WheelKind::Scroll, 0.0, 40.0, 1.0, 0.0, (50.0, 50.0))]);
        assert_eq!(offsets(&sv), (0.0, 40.0), "unconsumed: the scroll view scrolls");

        wheel_logger(&host, &sv, &log, true);
        wheel(&mut host, (0.0, 40.0));
        assert_eq!(log.borrow().len(), 2);
        assert_eq!(offsets(&sv), (0.0, 40.0), "consumed: nothing scrolls");
    }

    /// `on_wheel` bubbles deepest first and stops at the first handler
    /// that consumes it, as AppKit stops at the view that handles
    /// `magnify:`; each handler reads the pointer in its own view's
    /// coordinates.
    #[test]
    fn on_wheel_bubbles_deepest_first_until_consumed() {
        let (mut host, sv, _) = host_with_scroller(runtime_shared::ScrollAxis::Vertical);
        let root = host.backend().borrow().root().expect("root");
        let (outer, inner): (WheelLog, WheelLog) = Default::default();
        wheel_logger(&host, &root, &outer, false);
        wheel_logger(&host, &sv, &inner, false);
        let pinch = |host: &mut Host| {
            host.gesture(GestureEvent { position: (10.0, 20.0), kind: GestureKind::Zoom { scale: 2.0 } })
        };
        pinch(&mut host);
        assert_eq!((inner.borrow().len(), outer.borrow().len()), (1, 1), "unconsumed: both hear it");

        wheel_logger(&host, &sv, &inner, true);
        pinch(&mut host);
        assert_eq!((inner.borrow().len(), outer.borrow().len()), (2, 1), "consumed: the root doesn't");
    }

    /// A drag pan on a two-axis scroller moves the content with the
    /// pointer on both axes (content follows the finger: dragging
    /// up-left scrolls toward the bottom-right).
    #[test]
    fn two_axis_drag_pans_both_offsets() {
        let (mut host, sv, log) = host_with_scroller(runtime_shared::ScrollAxis::Both);
        host.pointer_down(primary_press((60.0, 70.0)));
        host.pointer_move(primary_press((30.0, 20.0)));
        assert_eq!(offsets(&sv), (30.0, 50.0), "pan delta lands on both offsets");
        assert_eq!(log.borrow().last().copied(), Some((30.0, 50.0)));
    }

    /// `after_next_layout_pass` was the microtask default on the GPU
    /// engine, whose layout runs in the next frame: a navigator's restored
    /// scroll offset, written for the incoming screen's taller content,
    /// was clamped to the outgoing screen's. It now runs after the frame's
    /// layout pass.
    #[test]
    fn regression_gpu_after_next_layout_pass_ran_before_the_layout() {
        let (host, sv, _) = host_with_scroller(runtime_shared::ScrollAxis::Vertical);
        // The content grows (the incoming screen) but is not laid out yet.
        {
            let content = sv.borrow().children[0].clone();
            let block = content.borrow().children[0].clone();
            let l = block.borrow().layout;
            host.backend().borrow_mut().layout.set_style(l, &px_rules(300.0, 600.0));
        }
        let restore = {
            let backend = host.backend().clone();
            let sv = sv.clone();
            Box::new(move || caps::ScrollOps::set_node_scroll(&mut *backend.borrow_mut(), &sv, 0.0, 400.0))
        };
        <WgpuBackend as caps::LifecycleOps>::after_next_layout_pass(restore);
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(offsets(&sv), (0.0, 0.0), "nothing runs before the layout pass");
        crate::renderer::lay_out(host.backend(), [100.0, 100.0]);
        assert_eq!(offsets(&sv), (0.0, 400.0), "the restore lands against the new content");
    }

    /// `apply_scroll_view_bounces` was the trait's no-op on the GPU engine,
    /// so a scroller with `bounces = false` still rubber-banded under a
    /// drag past its edge. It clamps now; the default still overshoots.
    #[test]
    fn regression_gpu_bounces_false_still_rubber_banded() {
        let drag_down_at_top = |host: &mut Host| {
            host.pointer_down(primary_press((50.0, 20.0)));
            host.pointer_move(primary_press((50.0, 60.0)));
        };
        let (mut host, sv, _) = host_with_scroller(runtime_shared::ScrollAxis::Vertical);
        drag_down_at_top(&mut host);
        assert!(offsets(&sv).1 < 0.0, "default: the drag pulls past the top ({:?})", offsets(&sv));

        let (mut host, sv, _) = host_with_scroller(runtime_shared::ScrollAxis::Vertical);
        caps::ScrollOps::apply_scroll_view_bounces(&mut *host.backend().borrow_mut(), &sv, false);
        drag_down_at_top(&mut host);
        assert_eq!(offsets(&sv), (0.0, 0.0), "bounces = false: clamped at the top");
        host.pointer_up(primary_press((50.0, 60.0)));
        host.pointer_down(primary_press((50.0, 60.0)));
        host.pointer_move(primary_press((50.0, 10.0)));
        assert_eq!(offsets(&sv), (0.0, 50.0), "and a drag the other way still scrolls its content");
    }

    /// `always_bounce = false` stops a scroller whose content fits from
    /// springing under a drag (a bottom sheet); content that overflows
    /// still overshoots its edge.
    #[test]
    fn always_bounce_false_stills_content_that_fits() {
        let host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let sv = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            let mut sv = b.create_scroll_view_impl(runtime_shared::ScrollAxis::Vertical, None, &Default::default());
            let mut content = b.create_view_impl(&Default::default());
            let block = b.create_view_impl(&Default::default());
            let block_layout = block.borrow().layout;
            b.layout.set_style(block_layout, &px_rules(100.0, 40.0));
            b.insert_impl(&mut content, block);
            b.insert_impl(&mut sv, content);
            b.insert_impl(&mut root, sv.clone());
            b.finish_impl(root.clone());
            let root_layout = root.borrow().layout;
            b.layout.compute(root_layout, 100.0, 100.0);
            sv
        };
        let mut host = host;
        host.pointer_down(primary_press((50.0, 20.0)));
        host.pointer_move(primary_press((50.0, 60.0)));
        assert!(offsets(&sv).1 < 0.0, "default: short content springs ({:?})", offsets(&sv));
        host.pointer_up(primary_press((50.0, 60.0)));
        if let NodeKind::ScrollView { offset_y, .. } = &mut sv.borrow_mut().kind {
            *offset_y = 0.0;
        }

        caps::ScrollOps::apply_scroll_view_always_bounce(&mut *host.backend().borrow_mut(), &sv, false);
        host.pointer_down(primary_press((50.0, 20.0)));
        host.pointer_move(primary_press((50.0, 60.0)));
        assert_eq!(offsets(&sv), (0.0, 0.0), "always_bounce = false: content that fits stays put");
    }

    /// A 100×100 root holding a vertical outer scroller whose content
    /// column is a 50px header, an 80px-tall frame holding an inner
    /// `scroll_view(inner_axis)` around an `inner_block`-sized block,
    /// and a 200px footer. At outer offset 0 the inner scroller covers
    /// y 50..130, so [`OVER_INNER`] is on it and [`OVER_HEADER`] is on
    /// the outer scroller alone.
    fn host_with_nested_scrollers(
        inner_axis: runtime_shared::ScrollAxis,
        inner_block: (f32, f32),
    ) -> (Host, WgpuNode, WgpuNode) {
        let host = Host::new(Rc::new(TestPainter), ColorScheme::Light);
        let (outer, inner) = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut sized = |b: &mut WgpuBackend, w: f32, h: f32| {
                let v = b.create_view_impl(&Default::default());
                let l = v.borrow().layout;
                b.layout.set_style(l, &px_rules(w, h));
                v
            };
            let mut root = b.create_view_impl(&Default::default());
            let mut outer =
                b.create_scroll_view_impl(runtime_shared::ScrollAxis::Vertical, None, &Default::default());
            let mut column = b.create_view_impl(&Default::default());
            let header = sized(&mut b, 100.0, 50.0);
            let mut frame = sized(&mut b, 100.0, 80.0);
            let mut inner = b.create_scroll_view_impl(inner_axis, None, &Default::default());
            let mut inner_content = b.create_view_impl(&Default::default());
            let block = sized(&mut b, inner_block.0, inner_block.1);
            let footer = sized(&mut b, 100.0, 200.0);
            b.insert_impl(&mut inner_content, block);
            b.insert_impl(&mut inner, inner_content);
            b.insert_impl(&mut frame, inner.clone());
            b.insert_impl(&mut column, header);
            b.insert_impl(&mut column, frame);
            b.insert_impl(&mut column, footer);
            b.insert_impl(&mut outer, column);
            b.insert_impl(&mut root, outer.clone());
            b.finish_impl(root.clone());
            let root_layout = root.borrow().layout;
            b.layout.compute(root_layout, 100.0, 100.0);
            (outer, inner)
        };
        (host, outer, inner)
    }

    const OVER_INNER: (f32, f32) = (50.0, 70.0);
    const OVER_HEADER: (f32, f32) = (50.0, 20.0);

    fn wheel_at(host: &mut Host, at: (f32, f32), delta: (f32, f32)) {
        phased_wheel(host, at, delta, ScrollPhase::Unknown);
    }

    fn phased_wheel(host: &mut Host, at: (f32, f32), delta: (f32, f32), phase: ScrollPhase) {
        host.scroll(ScrollEvent { position: at, delta, phase });
    }

    fn set_offsets(sv: &WgpuNode, to: (f32, f32)) {
        if let NodeKind::ScrollView { offset_x, offset_y, .. } = &mut sv.borrow_mut().kind {
            (*offset_x, *offset_y) = to;
        }
    }

    /// Bug: a wheel over a nested scroller already at its bottom was
    /// swallowed; nothing scrolled. A new gesture passes outward to the
    /// first scroller that can still move that way.
    #[test]
    fn regression_wheel_over_inner_scroller_at_its_end_scrolls_the_outer() {
        let (mut host, outer, inner) =
            host_with_nested_scrollers(runtime_shared::ScrollAxis::Vertical, (100.0, 300.0));
        set_offsets(&inner, (0.0, 220.0));
        wheel_at(&mut host, OVER_INNER, (0.0, 40.0));
        assert_eq!(offsets(&inner), (0.0, 220.0), "the inner scroller is at its end");
        assert_eq!(offsets(&outer), (0.0, 40.0), "the outer scroller takes the gesture");
        // Scrolling back up, the inner scroller has room again and takes it.
        host.wheel_latch = None;
        wheel_at(&mut host, OVER_INNER, (0.0, -30.0));
        assert_eq!(offsets(&inner), (0.0, 190.0));
        assert_eq!(offsets(&outer), (0.0, 40.0));
    }

    /// Bug: a scroller with nothing to scroll still swallowed the wheel.
    #[test]
    fn regression_wheel_over_scroller_with_nothing_to_scroll_scrolls_the_outer() {
        let (mut host, outer, inner) =
            host_with_nested_scrollers(runtime_shared::ScrollAxis::Vertical, (100.0, 40.0));
        wheel_at(&mut host, OVER_INNER, (0.0, 40.0));
        assert_eq!(offsets(&inner), (0.0, 0.0));
        assert_eq!(offsets(&outer), (0.0, 40.0));
    }

    /// Bug: a vertical wheel over a horizontal scroller (a code block, a
    /// wide table) scrolled it sideways instead of scrolling the page.
    #[test]
    fn regression_vertical_wheel_over_horizontal_scroller_scrolls_the_outer() {
        let (mut host, outer, inner) =
            host_with_nested_scrollers(runtime_shared::ScrollAxis::Horizontal, (300.0, 60.0));
        wheel_at(&mut host, OVER_INNER, (0.0, 40.0));
        assert_eq!(offsets(&inner), (0.0, 0.0));
        assert_eq!(offsets(&outer), (0.0, 40.0));
        // A trackpad swipe that is mostly vertical, with some sideways
        // drift, stays with the page too.
        wheel_at(&mut host, OVER_INNER, (6.0, 30.0));
        assert_eq!(offsets(&inner), (0.0, 0.0));
        assert_eq!(offsets(&outer), (0.0, 70.0));
    }

    /// Bug: scrolling the page, a nested scroller arriving under the
    /// still cursor took over the gesture. The gesture stays latched to
    /// the scroller it started on until the wheel goes idle; the next
    /// gesture picks again.
    #[test]
    fn regression_wheel_gesture_stays_latched_while_a_nested_scroller_slides_under_the_cursor() {
        let (mut host, outer, inner) =
            host_with_nested_scrollers(runtime_shared::ScrollAxis::Vertical, (100.0, 300.0));
        wheel_at(&mut host, OVER_HEADER, (0.0, 10.0));
        wheel_at(&mut host, OVER_INNER, (0.0, 30.0));
        assert_eq!(offsets(&outer), (0.0, 40.0), "the page keeps the gesture");
        assert_eq!(offsets(&inner), (0.0, 0.0), "the inner scroller under the cursor is left alone");

        std::thread::sleep(WHEEL_LATCH_IDLE);
        // At outer offset 40 the point is at content y 110, inside the
        // inner scroller (50..130).
        wheel_at(&mut host, OVER_INNER, (0.0, 30.0));
        assert_eq!(offsets(&inner), (0.0, 30.0), "after the idle gap a new gesture picks again");
        assert_eq!(offsets(&outer), (0.0, 40.0));
    }

    /// Fingers on the trackpad over `at`, then a fling: `Started`,
    /// `Moved` by `delta`, `Ended`, and the momentum's `Started` (winit
    /// reports momentum's start that way, right after the lift).
    fn fling(host: &mut Host, at: (f32, f32), delta: (f32, f32)) {
        phased_wheel(host, at, (0.0, 0.0), ScrollPhase::Started);
        phased_wheel(host, at, delta, ScrollPhase::Moved);
        phased_wheel(host, at, (0.0, 0.0), ScrollPhase::Ended);
        phased_wheel(host, at, (0.0, 0.0), ScrollPhase::Started);
    }

    /// Bug: scrolling a table, lifting the fingers and starting again
    /// outside it moved the table: its momentum events kept the latch
    /// alive. Fingers going down are a new gesture, picked where they
    /// are, even while the last one coasts.
    #[test]
    fn regression_new_trackpad_gesture_during_momentum_picks_under_the_fingers() {
        let (mut host, outer, inner) =
            host_with_nested_scrollers(runtime_shared::ScrollAxis::Vertical, (100.0, 300.0));
        fling(&mut host, OVER_INNER, (0.0, 30.0));
        phased_wheel(&mut host, OVER_INNER, (0.0, 20.0), ScrollPhase::Moved);
        assert_eq!(offsets(&inner), (0.0, 50.0), "the momentum moves the table");

        // Fingers down again over the header, momentum still running.
        phased_wheel(&mut host, OVER_HEADER, (0.0, 0.0), ScrollPhase::Started);
        phased_wheel(&mut host, OVER_HEADER, (0.0, 25.0), ScrollPhase::Moved);
        assert_eq!(offsets(&inner), (0.0, 50.0), "the table lets go");
        assert_eq!(offsets(&outer), (0.0, 25.0), "the page under the fingers scrolls");
    }

    /// The momentum after a fling stays with the scroller the fingers
    /// moved, whatever slides under the cursor, and a trackpad gesture
    /// stays latched however long the fingers rest.
    #[test]
    fn trackpad_gesture_and_its_momentum_stay_latched() {
        let (mut host, outer, inner) =
            host_with_nested_scrollers(runtime_shared::ScrollAxis::Vertical, (100.0, 300.0));
        phased_wheel(&mut host, OVER_HEADER, (0.0, 0.0), ScrollPhase::Started);
        phased_wheel(&mut host, OVER_HEADER, (0.0, 10.0), ScrollPhase::Moved);
        std::thread::sleep(WHEEL_LATCH_IDLE);
        phased_wheel(&mut host, OVER_INNER, (0.0, 10.0), ScrollPhase::Moved);
        assert_eq!(offsets(&outer), (0.0, 20.0), "resting fingers keep the gesture");
        phased_wheel(&mut host, OVER_INNER, (0.0, 0.0), ScrollPhase::Ended);
        phased_wheel(&mut host, OVER_INNER, (0.0, 0.0), ScrollPhase::Started);
        phased_wheel(&mut host, OVER_INNER, (0.0, 15.0), ScrollPhase::Moved);
        assert_eq!(offsets(&outer), (0.0, 35.0), "the momentum stays with the page");
        assert_eq!(offsets(&inner), (0.0, 0.0));
    }

    /// A latched scroller that reaches its end keeps the rest of the
    /// gesture rather than chaining to its parent mid-gesture, as the
    /// browsers do: flinging a list to its end must not lurch the page.
    #[test]
    fn latched_scroller_at_its_end_keeps_the_gesture() {
        let (mut host, outer, inner) =
            host_with_nested_scrollers(runtime_shared::ScrollAxis::Vertical, (100.0, 300.0));
        wheel_at(&mut host, OVER_INNER, (0.0, 1000.0));
        wheel_at(&mut host, OVER_INNER, (0.0, 40.0));
        assert_eq!(offsets(&inner), (0.0, 220.0));
        assert_eq!(offsets(&outer), (0.0, 0.0));
    }

    /// Bug: a vertical drag that started on a horizontal scroller moved
    /// it sideways. The drag goes to the scroller on its main axis.
    #[test]
    fn regression_vertical_drag_over_horizontal_scroller_pans_the_outer() {
        let (mut host, outer, inner) =
            host_with_nested_scrollers(runtime_shared::ScrollAxis::Horizontal, (300.0, 60.0));
        host.pointer_down(primary_press(OVER_INNER));
        host.pointer_move(primary_press((52.0, 40.0)));
        assert_eq!(offsets(&inner), (0.0, 0.0));
        assert_eq!(offsets(&outer), (0.0, 30.0));
        // Once picked, the drag stays with the page even as it turns
        // sideways.
        host.pointer_move(primary_press((20.0, 30.0)));
        assert_eq!(offsets(&inner), (0.0, 0.0));
        assert_eq!(offsets(&outer), (0.0, 40.0));
    }
}

#[cfg(test)]
mod z_order_tests {
    //! `StyleRules::z_index` on the GPU engine's pointer routing: the
    //! host's hit-walks must try siblings in REVERSE paint order so the
    //! sibling the renderer draws on top receives the pointer.
    use super::*;
    use render_api::{PointerButton, PointerEvent, PointerId};
    use runtime_shared::animation::AnimProp;
    use runtime_shared::{ColorScheme, Length, Platform, Position, StyleRules, Tokenized};

    type Log = Rc<RefCell<Vec<&'static str>>>;

    /// A 40×40 absolute box at (30, 30) — two of these overlap exactly.
    fn stacked(z_index: Option<i32>) -> Rc<StyleRules> {
        let px = |v| Some(Tokenized::Literal(Length::Px(v)));
        Rc::new(StyleRules {
            width: px(40.0),
            height: px(40.0),
            position: Some(Position::Absolute),
            left: px(30.0),
            top: px(30.0),
            z_index,
            ..Default::default()
        })
    }

    /// Root 100×100 holding `first` then `second`, overlapping pressables
    /// that log their clicks. `first_z` is `first`'s static `z_index`.
    fn host_with_overlap(first_z: Option<i32>) -> (Host, WgpuNode, WgpuNode, WgpuNode, Log) {
        let host = Host::new(Rc::new(crate::native_skin::NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
        let log: Log = Rc::new(RefCell::new(Vec::new()));
        let (root, first, second) = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            b.apply_style_impl(
                &root,
                &Rc::new(StyleRules {
                    width: Some(Tokenized::Literal(Length::Px(100.0))),
                    height: Some(Tokenized::Literal(Length::Px(100.0))),
                    ..Default::default()
                }),
            );
            let l = log.clone();
            let first = b.create_pressable_impl(Rc::new(move || l.borrow_mut().push("first")), &Default::default());
            b.apply_style_impl(&first, &stacked(first_z));
            let l = log.clone();
            let second = b.create_pressable_impl(Rc::new(move || l.borrow_mut().push("second")), &Default::default());
            b.apply_style_impl(&second, &stacked(None));
            b.insert_impl(&mut root, first.clone());
            b.insert_impl(&mut root, second.clone());
            b.finish_impl(root.clone());
            (root, first, second)
        };
        relayout(&host, &root);
        (host, root, first, second, log)
    }

    fn relayout(host: &Host, root: &WgpuNode) {
        let mut b = host.backend().borrow_mut();
        let root_layout = root.borrow().layout;
        b.layout.compute(root_layout, 100.0, 100.0);
    }

    /// The node `hit_test_node` resolves at the overlap.
    fn hit_at_overlap(host: &Host, root: &WgpuNode) -> WgpuNode {
        let b = host.backend().borrow();
        hit_test_node(&b, root, 0.0, 0.0, (50.0, 50.0)).expect("the overlap is interactive").0
    }

    /// Clicks the overlap through the host's real pointer path.
    fn tap_overlap(host: &mut Host, log: &Log) -> &'static str {
        let ev = PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: (50.0, 50.0) };
        host.pointer_down(ev);
        host.pointer_up(ev);
        log.borrow_mut().pop().expect("a pressable fired")
    }

    /// Regression: the engine's hit-walks visited siblings in reverse
    /// TREE order, ignoring a static `z_index` — the later sibling took
    /// the pointer although the renderer must paint the raised earlier
    /// one on top. Removing the `z_index` restores tree order.
    #[test]
    fn regression_gpu_static_z_index_routes_pointer_to_raised_earlier_sibling() {
        let (mut host, root, first, second, log) = host_with_overlap(Some(1));
        assert!(Rc::ptr_eq(&hit_at_overlap(&host, &root), &first));
        assert_eq!(tap_overlap(&mut host, &log), "first");

        host.backend().borrow_mut().apply_style_impl(&first, &stacked(None));
        relayout(&host, &root);
        assert!(Rc::ptr_eq(&hit_at_overlap(&host, &root), &second));
        assert_eq!(tap_overlap(&mut host, &log), "second");
    }

    /// Static and animated z share units: an animated `2.0` against a
    /// static `2` ties (tree order: the later sibling wins), `3.0` beats
    /// it, and a style re-apply doesn't clobber the animated value.
    #[test]
    fn gpu_static_and_animated_z_index_route_identically() {
        let (host, root, first, second, _log) = host_with_overlap(None);
        let anim = |v| host.backend().borrow_mut().set_animated_f32_impl(&first, AnimProp::ZIndex, v);
        host.backend().borrow_mut().apply_style_impl(&second, &stacked(Some(2)));
        anim(2.0);
        assert!(Rc::ptr_eq(&hit_at_overlap(&host, &root), &second));
        anim(3.0);
        assert!(Rc::ptr_eq(&hit_at_overlap(&host, &root), &first));
        host.backend().borrow_mut().apply_style_impl(&first, &stacked(None));
        relayout(&host, &root);
        assert!(Rc::ptr_eq(&hit_at_overlap(&host, &root), &first));
    }

    /// `position: Sticky` with no `z_index` stacks at `STICKY_Z` (1) in
    /// the hit-walk too — the same `stacking_z()` the renderer sorts by.
    #[test]
    fn gpu_sticky_without_z_index_takes_the_pointer_over_later_sibling() {
        let (host, root, first, _second, _log) = host_with_overlap(None);
        let mut st = (*stacked(None)).clone();
        st.position = Some(Position::Sticky);
        host.backend().borrow_mut().apply_style_impl(&first, &Rc::new(st));
        relayout(&host, &root);
        // Sticky lays out as relative: (0, 0)..(40, 40) overlaps the
        // absolute sibling at (30, 30) around (35, 35).
        let b = host.backend().borrow();
        let hit = hit_test_node(&b, &root, 0.0, 0.0, (35.0, 35.0)).expect("hit").0;
        assert!(Rc::ptr_eq(&hit, &first));
    }

    /// The shared sort is the identity for all-zero z and keeps ties in
    /// tree order.
    #[test]
    fn paint_order_sort_is_stable() {
        let host = Host::new(Rc::new(crate::native_skin::NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
        let mut b = host.backend().borrow_mut();
        let nodes: Vec<WgpuNode> = (0..4).map(|_| b.create_view_impl(&Default::default())).collect();
        for (n, z) in nodes.iter().zip([Some(1), None, Some(1), None]) {
            b.apply_style_impl(n, &stacked(z));
        }
        let mut sorted = nodes.clone();
        crate::node::sort_into_paint_order(&mut sorted, |n| n);
        let idx: Vec<usize> = sorted.iter().map(|s| nodes.iter().position(|n| Rc::ptr_eq(n, s)).unwrap()).collect();
        assert_eq!(idx, [1, 3, 0, 2]);
    }
}

#[cfg(test)]
mod keyboard_band_tests {
    //! The simulated on-screen keyboard belongs to skins that draw one.
    //! Under a native skin the operating system owns the keyboard, so a
    //! focused input must not reserve, clip or intercept a bottom band.
    use super::*;
    use render_api::{PointerButton, PointerEvent, PointerId};
    use runtime_shared::{ColorScheme, Easing, Length, Platform, Position, StyleRules, Tokenized, Transition};

    const W: f32 = 100.0;
    const H: f32 = 400.0;

    fn at(top: f32, height: f32) -> Rc<StyleRules> {
        let px = |v| Some(Tokenized::Literal(Length::Px(v)));
        Rc::new(StyleRules {
            position: Some(Position::Absolute),
            left: px(0.0),
            top: px(top),
            width: px(W),
            height: px(height),
            ..Default::default()
        })
    }

    /// A native-skinned host: a text input across the top and a button
    /// across the bottom 40 points, well inside where the simulated
    /// keyboard's band would sit.
    fn native_host() -> (Host, Rc<RefCell<u32>>) {
        let mut host = Host::new(Rc::new(crate::native_skin::NativeSkin::new(Platform::Ios)), ColorScheme::Light);
        let presses = Rc::new(RefCell::new(0));
        let root = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            b.apply_style_impl(
                &root,
                &Rc::new(StyleRules {
                    width: Some(Tokenized::Literal(Length::Px(W))),
                    height: Some(Tokenized::Literal(Length::Px(H))),
                    ..Default::default()
                }),
            );
            let input = b.create_text_input_impl("", None, Rc::new(|_: String| {}), None, None, false, &Default::default());
            b.apply_style_impl(&input, &at(0.0, 40.0));
            let p = presses.clone();
            let button = b.create_pressable_impl(Rc::new(move || *p.borrow_mut() += 1), &Default::default());
            b.apply_style_impl(&button, &at(H - 40.0, 40.0));
            b.insert_impl(&mut root, input);
            b.insert_impl(&mut root, button);
            b.finish_impl(root.clone());
            root
        };
        {
            let mut b = host.backend().borrow_mut();
            let l = root.borrow().layout;
            b.layout.compute(l, W, H);
        }
        host.set_viewport(W, H);
        (host, presses)
    }

    fn tap(host: &mut Host, y: f32) {
        let ev = PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: (W / 2.0, y) };
        host.pointer_down(ev);
        host.pointer_up(ev);
    }

    /// Bug (#962): with an input focused, the simulated keyboard's band
    /// clipped the bottom of the screen and swallowed taps in it even
    /// under a native skin, which draws no keyboard: on the iOS GPU shell
    /// the bottom of the screen went blank and its buttons went dead.
    #[test]
    fn regression_native_skin_focused_input_kept_a_keyboard_band() {
        let (mut host, presses) = native_host();
        tap(&mut host, 20.0);
        assert!(host.focused_input().is_some(), "the input takes focus");
        assert!(!host.keyboard_visible(), "no simulated keyboard to paint or clip to");
        tap(&mut host, H - 20.0);
        assert_eq!(*presses.borrow(), 1, "a tap in the bottom band reaches the button");
    }

    /// Ask (#940): after Back closed the IME, a tap on the still-focused
    /// field left nothing the shell could see changed, so the keyboard
    /// would not come back. Every press on a text input counts, the
    /// focused one included; a press elsewhere does not.
    #[test]
    fn a_press_on_the_focused_input_is_counted() {
        let (mut host, _) = native_host();
        assert_eq!(host.input_press_count(), 0);
        tap(&mut host, 20.0);
        assert_eq!(host.input_press_count(), 1, "the press that focuses it");
        tap(&mut host, 20.0);
        assert!(host.focused_input().is_some());
        assert_eq!(host.input_press_count(), 2, "a press on the input already focused");
        tap(&mut host, H - 20.0);
        assert_eq!(host.input_press_count(), 2, "a press on a button is not one");
    }

    /// The shell's report of the real keyboard reaches `keyboard_inset()`.
    #[test]
    fn system_keyboard_height_publishes_the_inset() {
        let (mut host, _) = native_host();
        let slide = Transition { duration_ms: 250, easing: Easing::EaseOut };
        host.set_system_keyboard_height(300.0, slide);
        assert_eq!(runtime_vocabulary::keyboard::latest().height, 300.0);
        assert!(!host.keyboard_visible(), "a reported keyboard is still not a simulated one");
        host.set_system_keyboard_height(0.0, slide);
        assert_eq!(runtime_vocabulary::keyboard::latest().height, 0.0);
    }

    /// A native-skinned host holding one `keyboard_avoiding_view` that
    /// fills the screen, with a child that grows to fill it, plus a
    /// button in the bottom 40 points inside a separate `Translate`
    /// avoider. Returns the host, the growing child and the press count.
    fn avoider_host(behavior: runtime_shared::KeyboardAvoidBehavior) -> (Host, WgpuNode, Rc<RefCell<u32>>) {
        use runtime_shared::{FlexDirection, KeyboardAvoid};
        let mut host = Host::new(Rc::new(crate::native_skin::NativeSkin::new(Platform::Ios)), ColorScheme::Light);
        let presses = Rc::new(RefCell::new(0));
        let (root, fill) = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            b.apply_style_impl(
                &root,
                &Rc::new(StyleRules {
                    width: Some(Tokenized::Literal(Length::Px(W))),
                    height: Some(Tokenized::Literal(Length::Px(H))),
                    ..Default::default()
                }),
            );
            let mut avoider = b.create_view_impl(&Default::default());
            b.apply_style_impl(
                &avoider,
                &Rc::new(StyleRules { flex_direction: Some(FlexDirection::Column), ..(*at(0.0, H)).clone() }),
            );
            b.mark_keyboard_avoiding_impl(&avoider, KeyboardAvoid { behavior, animated: true });
            let fill = b.create_view_impl(&Default::default());
            b.apply_style_impl(
                &fill,
                &Rc::new(StyleRules { flex_grow: Some(Tokenized::Literal(1.0)), ..Default::default() }),
            );
            let p = presses.clone();
            let button = b.create_pressable_impl(Rc::new(move || *p.borrow_mut() += 1), &Default::default());
            b.apply_style_impl(
                &button,
                &Rc::new(StyleRules {
                    height: Some(Tokenized::Literal(Length::Px(40.0))),
                    flex_shrink: Some(Tokenized::Literal(0.0)),
                    ..Default::default()
                }),
            );
            b.insert_impl(&mut avoider, fill.clone());
            b.insert_impl(&mut avoider, button);
            b.insert_impl(&mut root, avoider);
            b.finish_impl(root.clone());
            (root, fill)
        };
        host.set_viewport(W, H);
        relayout(&host, &root);
        (host, fill, presses)
    }

    fn relayout(host: &Host, root_child: &WgpuNode) {
        let mut b = host.backend().borrow_mut();
        let root = b.roots.first().cloned().unwrap_or_else(|| root_child.clone());
        let l = root.borrow().layout;
        b.layout.compute(l, W, H);
    }

    fn height_of(host: &Host, node: &WgpuNode) -> f32 {
        host.backend().borrow().layout.frame_of(node.borrow().layout).height
    }

    const INSTANT: Transition = Transition { duration_ms: 0, easing: Easing::Linear };

    /// A `Padding` avoider pads its bottom by the keyboard the shell
    /// reports, so its content ends at the keyboard's top, and by nothing
    /// when the keyboard goes (or a hardware keyboard reports 0).
    #[test]
    fn padding_avoider_pads_by_the_reported_keyboard() {
        let (mut host, fill, _) = avoider_host(runtime_shared::KeyboardAvoidBehavior::Padding);
        assert_eq!(height_of(&host, &fill), H - 40.0);
        host.set_system_keyboard_height(300.0, INSTANT);
        relayout(&host, &fill);
        assert_eq!(height_of(&host, &fill), H - 40.0 - 300.0, "content ends at the keyboard's top");
        host.set_system_keyboard_height(0.0, INSTANT);
        relayout(&host, &fill);
        assert_eq!(height_of(&host, &fill), H - 40.0, "no keyboard, no padding");
    }

    /// A `Translate` avoider lifts by the reported keyboard, and its
    /// lifted button takes taps where it is drawn; at 0 it sits back down.
    #[test]
    fn translate_avoider_lifts_and_takes_taps_where_drawn() {
        let (mut host, fill, presses) = avoider_host(runtime_shared::KeyboardAvoidBehavior::Translate);
        host.set_system_keyboard_height(100.0, INSTANT);
        assert_eq!(height_of(&host, &fill), H - 40.0, "a lift does not re-lay out");
        tap(&mut host, H - 100.0 - 20.0);
        assert_eq!(*presses.borrow(), 1, "the lifted button answers where it is drawn");
        host.set_system_keyboard_height(0.0, INSTANT);
        tap(&mut host, H - 20.0);
        assert_eq!(*presses.borrow(), 2, "and back at the bottom once the keyboard goes");
    }

    fn insets(top: f32, bottom: f32) {
        runtime_shared::set_safe_area_insets(runtime_shared::EdgeInsets { top, bottom, ..runtime_shared::EdgeInsets::ZERO });
    }

    fn pad(top: f32, bottom: f32) -> Rc<StyleRules> {
        let px = |v| Some(Tokenized::Literal(Length::Px(v)));
        Rc::new(StyleRules { padding_top: px(top), padding_bottom: px(bottom), ..Default::default() })
    }

    /// Bug (#940, every Android GPU launch): with the insets known before
    /// mount, a container whose author padding landed after its safe-area
    /// apply lost the inset until the next inset change (a rotation): the
    /// safe area was written as one combined padding, and the author's
    /// write replaced it.
    #[test]
    fn regression_author_padding_after_the_safe_area_dropped_the_inset() {
        let mut host = Host::new(Rc::new(crate::native_skin::NativeSkin::new(Platform::Android)), ColorScheme::Light);
        insets(52.0, 0.0);
        let (root, child) = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            b.apply_style_impl(&root, &at(0.0, H));
            let child = b.create_view_impl(&Default::default());
            b.apply_style_impl(&child, &at_flow(10.0));
            b.insert_impl(&mut root, child.clone());
            b.apply_safe_area_padding_impl(&root, runtime_shared::SafeAreaSides::ALL);
            b.apply_style_impl(&root, &pad(8.0, 0.0));
            b.finish_impl(root.clone());
            (root, child)
        };
        host.set_viewport(W, H);
        relayout(&host, &root);
        let y = host.backend().borrow().layout.frame_of(child.borrow().layout).y;
        insets(0.0, 0.0);
        assert_eq!(y, 52.0 + 8.0, "the first layout is inset by the safe area and the author's padding");
    }

    /// A child in flow (no absolute position), `height` points tall.
    fn at_flow(height: f32) -> Rc<StyleRules> {
        Rc::new(StyleRules { height: Some(Tokenized::Literal(Length::Px(height))), ..Default::default() })
    }

    /// Bug (#940): a `.safe_area(BOTTOM)` composer inside a `Padding`
    /// avoider kept its home-indicator inset under the keyboard, leaving a
    /// gap that tall between the field and the keyboard. The inset
    /// collapses by what the keyboard covers (as on UIKit) and comes back
    /// when it goes.
    #[test]
    fn regression_bottom_safe_area_stayed_under_the_keyboard() {
        use runtime_shared::{FlexDirection, KeyboardAvoid, KeyboardAvoidBehavior, SafeAreaSides};
        let mut host = Host::new(Rc::new(crate::native_skin::NativeSkin::new(Platform::Ios)), ColorScheme::Light);
        insets(0.0, 34.0);
        let (root, fill) = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            b.apply_style_impl(
                &root,
                &Rc::new(StyleRules { flex_direction: Some(FlexDirection::Column), ..(*at(0.0, H)).clone() }),
            );
            b.mark_keyboard_avoiding_impl(&root, KeyboardAvoid { behavior: KeyboardAvoidBehavior::Padding, animated: false });
            let fill = b.create_view_impl(&Default::default());
            b.apply_style_impl(&fill, &Rc::new(StyleRules { flex_grow: Some(Tokenized::Literal(1.0)), ..Default::default() }));
            let mut composer = b.create_view_impl(&Default::default());
            b.apply_style_impl(&composer, &Rc::new(StyleRules { flex_shrink: Some(Tokenized::Literal(0.0)), ..(*pad(0.0, 6.0)).clone() }));
            b.apply_safe_area_padding_impl(&composer, SafeAreaSides::BOTTOM);
            let field = b.create_view_impl(&Default::default());
            b.apply_style_impl(&field, &at_flow(20.0));
            b.insert_impl(&mut composer, field);
            b.insert_impl(&mut root, fill.clone());
            b.insert_impl(&mut root, composer);
            b.finish_impl(root.clone());
            (root, fill)
        };
        host.set_viewport(W, H);
        relayout(&host, &root);
        let before = height_of(&host, &fill);
        host.set_system_keyboard_height(300.0, INSTANT);
        relayout(&host, &root);
        let up = height_of(&host, &fill);
        host.set_system_keyboard_height(0.0, INSTANT);
        relayout(&host, &root);
        let after = height_of(&host, &fill);
        insets(0.0, 0.0);
        assert_eq!(before, H - 20.0 - 6.0 - 34.0, "the composer clears the home indicator");
        assert_eq!(up, H - 300.0 - 20.0 - 6.0, "the field sits on the keyboard: no inset under it");
        assert_eq!(after, before, "the inset comes back with the keyboard gone");
    }

    /// An animated `Translate` avoider slides on the keyboard's timing:
    /// partway there mid-transition, all the way once it has run.
    #[test]
    fn animated_translate_avoider_slides_with_the_keyboard() {
        let (mut host, _, _) = avoider_host(runtime_shared::KeyboardAvoidBehavior::Translate);
        host.set_system_keyboard_height(100.0, Transition { duration_ms: 250, easing: Easing::Linear });
        let tween = host.backend().borrow().keyboard_avoiders[0].lift.expect("a slide is running");
        let (mid, running) = tween.sample(tween.started + Duration::from_millis(125));
        assert!(running && (mid - 50.0).abs() < 0.5, "halfway at half time: {mid}");
        let (end, running) = tween.sample(tween.started + Duration::from_millis(300));
        assert!(!running && end == 100.0, "all the way once it has run: {end}");
    }
}

/// The tallest candidate-window anchor a focusable view reports
/// (`Host::ime_cursor_area`): one line of text, not the whole view.
const MAX_VIEW_IME_LINE: f32 = 24.0;

/// A focusable view's `KeyEvent`: no selection, from `source`.
fn view_key_event(event: &KeyEvent, key_name: String, source: KeySource) -> runtime_shared::primitives::key::KeyEvent {
    runtime_shared::primitives::key::KeyEvent {
        key: key_name,
        shift: event.modifiers.shift,
        ctrl: event.modifiers.ctrl,
        alt: event.modifiers.alt,
        meta: event.modifiers.meta,
        source,
        ..Default::default()
    }
}
