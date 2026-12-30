//! The permanent runtime test substrate: a first-class scene
//! [`Host`] + **all 30** `runtime_vocabulary::caps::*Ops` traits,
//! implemented DIRECTLY over a recording op log.
//!
//! ## Why this crate exists
//!
//! `HostMock` is the canonical way to unit-test vocabulary handlers, SDK
//! components, and anything else that mounts through
//! [`runtime_scene::realize`]: one recorder implements the entire
//! capability surface natively, so a suite asserts against a byte-stable
//! op log instead of hand-rolling a per-suite mock.
//!
//! ## Op-log format (canonical)
//!
//! One string per backend call, `n{id}`-addressed, matching the
//! dominant historical Mini formats so the suites' byte-stable
//! expectations carried over unchanged:
//!
//! - `create n0 view` / `create n1 text "hi"` / `create n2 button "Go"`
//!   / `create n3 anchor` / `create n4 element "pre"` / `create n5
//!   portal` / `create n6 virtualizer overscan=1 layout=…` / …
//! - `insert n0 <- n1`, `insert_at n0 <- n1 @ 0`,
//!   `insert_many n0 <- [n1, n3]`, `remove_child n0 -x n1`,
//!   `clear_children n0`
//! - `apply_style n0 width=Literal(Px(120.0))` (digest configurable per
//!   harness via [`Harness::set_style_line`]), `on_node_unstyled n0`,
//!   `attach_states n0`, `set_disabled n0 false`, `mark_container n0`
//! - `update_text n0 "x"`, `update_button_label n0 "x"`,
//!   `update_toggle_value n0 true`, …
//! - `apply_presence n1 rest 200ms` / `apply_presence n1 op=Some(0.0)
//!   ty=None snap`
//! - `execute_batch nodes=6 ops=[cv#0 ct#1"row 0" ins#0<-#1 style#0=…]`
//!
//! Two recording tiers keep exact-equality assertions stable:
//!
//! - the **core** tier (on by default) records exactly the op families
//!   the historical Minis recorded;
//! - the **verbose** tier ([`Harness::record_all`]) additionally records
//!   every other capability call (input installs, safe area, a11y,
//!   assets, wire notes, lifecycle, …) — the per-caps conformance
//!   battery and new behavioral tests use it.
//!
//! Individual op families can be muted per harness
//! ([`Harness::mute`]) when a suite's exact-log expectations predate an
//! op the mock now records.
//!
//! ## Harness idioms
//!
//! ```ignore
//! let h = host_mock::Harness::new();
//! let realized = h.mount(view().child(text().content("hi")).build());
//! assert_eq!(h.take_log(), vec!["create n0 view", …]);
//! h.flush();                 // world.flush()
//! drop(realized);            // teardown probes fire
//! ```
//!
//! Capability flags are live `Cell`s on [`Shared`] (`h.shared`):
//! `batched_repeat`, `splice`, `renders_lazy_chunks`, `preminted`,
//! `handles_states_natively`, `hydrating`, `screenshot`. Captured
//! platform callbacks (press handlers, slider/toggle/text-input
//! `on_change`, link activations, `attach_states` setters, virtualizer
//! callback bundles, graphics lifecycle closures, portal dismissals,
//! scroll handlers) accumulate in `h.shared.*` vectors so tests fire
//! them like a real platform would.
//!
//! Deterministic async: [`pump`] holds the manually-pumped
//! `AsyncExecutor` (chunk loads) and `Scheduler` (animation frames +
//! timers) that the lazy and presence suites need — thread-local
//! queues behind the process-global installs, so parallel test threads
//! can't cross-fire.

use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use runtime_shared::accessibility::{AccessibilityProps, LiveRegionPriority, Role};
use runtime_shared::animation::AnimProp;
use runtime_shared::assets::{
    AssetId, AssetSource, AssetTag, SystemFallback, TypefaceFace, TypefaceId,
};
use runtime_shared::primitives;
use runtime_shared::primitives::graphics::{OnLost, OnReady, OnResize};
use runtime_shared::primitives::icon::IconData;
use runtime_shared::primitives::link::LinkConfig;
use runtime_shared::primitives::portal::{PortalTarget, ViewportRect};
use runtime_shared::primitives::presence::PresenceState;
use runtime_shared::styled_text::TextRun;
use runtime_shared::{
    Action, BackendBatch, BatchOp, Color, Easing, FileDropHandler, HoverHandler,
    ImageErrorHandler, ImageLoadHandler, PageMetadata, Platform, SafeAreaSides, StateBits,
    StyleRules, TokenEntry, Tokenized, TouchEvent, TouchHandler, TouchId, TouchPhase, TouchPoint,
    TouchResponse, VirtualizerCallbacks, WheelHandler,
};
use runtime_scene::{realize, Element, Host, Realized, Registry};
use runtime_vocabulary::{caps, register_builtins};
use runtime_world::World;

pub mod pump;

/// The mock's node handle: sequentially minted ids, `n0, n1, …`.
pub type Node = u32;

/// Captured graphics lifecycle closures (boxed `FnMut`s — borrow the
/// vec mutably to fire them, mirroring the platform).
pub struct GraphicsCapture {
    pub on_ready: OnReady,
    pub on_resize: OnResize,
    pub on_lost: OnLost,
}

/// Shared recorder state: the op log, the node tree, captured platform
/// callbacks, and the live capability flags. One `Rc<Shared>` is held by
/// the [`HostMock`] and one by the [`Harness`], so tests observe and
/// configure while the mock is mounted behind `Rc<RefCell<…>>`.
/// What `InputOps::install_key_handlers` received: the node, its
/// `on_key_down` and its `on_key_up`.
pub type ViewKeyHandlers = (
    Node,
    Option<primitives::key::KeyDownHandler>,
    Option<runtime_shared::KeyUpHandler>,
);

pub struct Shared {
    /// The op log (one canonical string per recorded call).
    pub log: RefCell<Vec<String>>,
    /// Muted op-family names (never recorded).
    pub muted: RefCell<HashSet<&'static str>>,
    /// Verbose tier on/off (see crate docs).
    pub verbose: Cell<bool>,

    // --- node tree bookkeeping (for snapshots/assertions) ---
    /// Minted kind/description per node (`"view"`, `"text \"hi\""`, …).
    pub kinds: RefCell<BTreeMap<Node, String>>,
    /// Children per parent, in insertion order.
    pub children: RefCell<BTreeMap<Node, Vec<Node>>>,
    /// Parent per child.
    pub parent: RefCell<BTreeMap<Node, Node>>,
    /// Nodes the backend was told to release
    /// ([`Host::release_subtree`](runtime_scene::Host::release_subtree)).
    ///
    /// A real backend drops such a node; this mock keeps it, because
    /// every frozen golden in the repo records the op stream AND a
    /// snapshot in which released nodes still appear as stray roots.
    /// Changing that would re-baseline goldens whose whole value is
    /// being frozen, so the fact is recorded HERE instead and only the
    /// live projection ([`Harness::live_tree`]) consults it.
    pub released: RefCell<HashSet<Node>>,
    /// The CURRENT text of a text/button node, following
    /// `update_text` / `update_button_label`.
    ///
    /// `kinds` keeps the value a node was CREATED with, which is what
    /// the frozen snapshots pin. This tracks what the node would
    /// actually be showing. Same reason as `released`: additive, so no
    /// existing assertion moves.
    pub live_text: RefCell<BTreeMap<Node, String>>,
    /// The CURRENT run list of a styled-text node, following
    /// `create_styled_text` / `update_styled_text` — what the node would
    /// be rendering, styles included (the op log carries texts only).
    pub live_runs: RefCell<BTreeMap<Node, Vec<TextRun>>>,
    /// `set_text_link_handler` callbacks, by styled-text node — what a
    /// host calls with a link run's target when the run is activated.
    pub text_link_handlers: RefCell<BTreeMap<Node, Rc<dyn Fn(&str)>>>,

    // --- captured platform callbacks, in creation order ---
    /// `attach_states` setters (flip interaction states like a native
    /// event source).
    pub state_setters: RefCell<Vec<Rc<dyn Fn(StateBits, bool)>>>,
    /// Pressable `on_click`s.
    pub press_handlers: RefCell<Vec<Rc<dyn Fn()>>>,
    /// Button actions (`Action::fire`).
    pub button_presses: RefCell<Vec<Rc<dyn Fn()>>>,
    /// Every pressable's and button's press, by node — what
    /// [`Harness::press_labelled`] fires.
    pub press_by_node: RefCell<BTreeMap<Node, Rc<dyn Fn()>>>,
    /// Slider `on_change`s (raw, pre-snap).
    pub slider_changes: RefCell<Vec<Rc<dyn Fn(f32)>>>,
    /// Toggle `on_change`s.
    pub toggle_changes: RefCell<Vec<Rc<dyn Fn(bool)>>>,
    /// Text input AND text area `on_change`s (creation order).
    pub text_input_changes: RefCell<Vec<Rc<dyn Fn(String)>>>,
    /// Text input / text area `on_blur` handlers, `None` when the author
    /// declared none (creation order). Captured so the cancelable
    /// `BlurOutcome` contract — a handler CAN veto the blur — is
    /// assertable from a host test; the platform veto mechanisms
    /// (`textFieldShouldEndEditing:`, AppKit outside-click, web refocus)
    /// all consult exactly this handler.
    pub blur_handlers: RefCell<Vec<Option<primitives::text_input::BlurHandler>>>,
    /// Text input / text area `on_key_down` handlers, `None` when absent
    /// (creation order) — the `KeyOutcome::PreventDefault` propagation
    /// contract.
    pub key_down_handlers: RefCell<Vec<Option<primitives::key::KeyDownHandler>>>,
    /// Link activations (`LinkConfig::on_activate` — fire like clicks).
    pub link_activations: RefCell<Vec<Rc<dyn Fn()>>>,
    /// The sides each node was last told to pad by its safe area.
    pub safe_areas: RefCell<BTreeMap<Node, SafeAreaSides>>,
    /// Each link's resolved `LinkConfig::new_tab`, in mount order.
    pub link_new_tabs: RefCell<Vec<bool>>,
    /// Scroll-view `on_scroll` handlers (None when absent).
    pub scroll_handlers: RefCell<Vec<Option<Rc<dyn Fn(f32, f32)>>>>,
    /// `on_end_reached` observers, keyed by node, exactly as
    /// `observe_scroll_end` delivered them: `(horizontal, threshold,
    /// callback)`. A test fires one to stand in for the reader arriving.
    pub end_observers: RefCell<Vec<(Node, bool, f32, Rc<dyn Fn()>)>>,
    /// The axis each `create_scroll_view` was asked for, by node.
    pub scroll_axes: RefCell<HashMap<Node, runtime_shared::ScrollAxis>>,
    /// Virtualizer callback bundles.
    pub virtualizers: RefCell<Vec<VirtualizerCallbacks<Node>>>,
    /// `configure_virtualizer_anchor` calls, by node, as delivered. A test
    /// fires their observers to stand in for the reader moving.
    pub virtualizer_anchors: RefCell<Vec<(Node, primitives::virtualizer_anchor::VirtualizerAnchor)>>,
    /// `virtual_grid` callback bundles (two-axis).
    pub virtual_grids: RefCell<Vec<primitives::virtual_grid::GridCallbacks<Node>>>,
    /// `virtual_grid` reuse bundles (`set_virtual_grid_recycling`), in order.
    pub virtual_grid_recycling: RefCell<Vec<primitives::virtual_grid::GridRecycling>>,
    /// Graphics lifecycle closures.
    pub graphics: RefCell<Vec<GraphicsCapture>>,
    /// Portal `on_dismiss` (None when absent).
    pub portal_dismissals: RefCell<Vec<Option<Rc<dyn Fn()>>>>,
    /// What each portal asked the system Back to call
    /// (`PortalOps::set_portal_on_back`), by node. A portal without an
    /// entry sends Back to its `on_dismiss`.
    pub portal_backs: RefCell<BTreeMap<Node, Rc<dyn Fn()>>>,
    /// File-drop handlers installed via
    /// `InputOps::install_file_drop_handler`, with their target node —
    /// captured (not just logged) so a test can FIRE one and prove the
    /// author callback is reached, which is the whole contract on
    /// backends whose real drop source is unreachable from a host test.
    pub file_drop_handlers: RefCell<Vec<(Node, FileDropHandler)>>,
    /// Touch handlers installed via `InputOps::install_touch_handler`,
    /// with their target node.
    pub touch_handlers: RefCell<Vec<(Node, TouchHandler)>>,
    /// Owner and observers of each touch [`Harness::touch`] dispatched.
    pub touch_router: RefCell<runtime_shared::touch::router::TouchRouter<Node>>,
    /// Hover handlers installed via `InputOps::install_hover_handler`.
    pub hover_handlers: RefCell<Vec<(Node, HoverHandler)>>,
    /// Focus-within handlers installed via `InputOps::install_focus_handler`
    /// (`view` / `pressable` `on_focus`), with their target node.
    pub focus_within_handlers: RefCell<Vec<(Node, runtime_shared::FocusWithinHandler)>>,
    /// A focusable view's key handlers (`InputOps::install_key_handlers`):
    /// node, `on_key_down`, `on_key_up`.
    pub view_key_handlers: RefCell<Vec<ViewKeyHandlers>>,
    /// A focusable view's `on_text` (`InputOps::install_text_handler`).
    pub view_text_handlers: RefCell<Vec<(Node, runtime_shared::TextHandler)>>,
    /// A focusable view's own-focus handler
    /// (`InputOps::install_own_focus_handler`).
    pub own_focus_handlers: RefCell<Vec<(Node, runtime_shared::FocusWithinHandler)>>,
    /// Every installed wheel handler, image load / error handler and text
    /// input focus handler, in install order — so tests can fire them.
    pub wheel_handlers: RefCell<Vec<(Node, WheelHandler)>>,
    pub image_load_handlers: RefCell<Vec<(Node, ImageLoadHandler)>>,
    pub image_error_handlers: RefCell<Vec<(Node, ImageErrorHandler)>>,
    pub focus_handlers: RefCell<Vec<(Node, Rc<dyn Fn(bool)>)>>,

    // --- capability flags (live; flip mid-test) ---
    /// `Host::supports_splice` (anchorless reactive regions).
    pub splice: Cell<bool>,
    /// `BatchOps::supports_batched_repeat`.
    pub batched_repeat: Cell<bool>,
    /// `LifecycleOps::renders_lazy_chunks` (false = SSR posture).
    pub renders_lazy_chunks: Cell<bool>,
    /// `LifecycleOps::is_hydrating`.
    pub hydrating: Cell<bool>,
    /// `StyleOps::supports_preminted_styles`.
    pub preminted: Cell<bool>,
    /// `TextOps::create_text_with_id` answers `Some` (the batched-id text
    /// path web takes), logging `text_with_id`.
    pub batched_text_ids: Cell<bool>,
    /// `StyleOps::handles_states_natively`.
    pub handles_states_natively: Cell<bool>,
    /// `IntrospectionOps::supports_screenshot`.
    pub screenshot: Cell<bool>,
    /// `ImageOps::picks_image_candidates` (a browser's answer when on).
    pub picks_image_candidates: Cell<bool>,
    /// `AppEnvOps::platform`.
    pub platform: RefCell<Platform>,

    /// Deterministic equivalent of a toolkit's live transition table.
    pub style_transitions: RefCell<HashSet<Node>>,
    // --- configurable behaviors ---
    /// Full-line formatter for `apply_style` (see
    /// [`Harness::set_style_line`]). Default digests `width` only.
    pub style_line: RefCell<Option<Rc<dyn Fn(Node, &StyleRules) -> String>>>,
    /// `StyleOps::keeps_own_text_defaults`. **On by default**, unlike the
    /// trait: the op logs and goldens recorded here are about structure and
    /// authored style, and a themed apply on every style-less text would run
    /// through all of them. [`Harness::theme_unstyled_text`] turns it off to
    /// behave as a native host.
    pub keeps_own_text_defaults: Cell<bool>,
    /// `StyleOps::mint_style_class` hook (default: `None` → no class
    /// model).
    pub mint_class: RefCell<Option<Rc<dyn Fn(&StyleRules) -> Option<String>>>>,
    /// Per-node scroll offsets served by `ScrollOps::node_scroll`.
    pub scroll_offsets: RefCell<BTreeMap<Node, (f32, f32)>>,
    /// Each pressable's accessibility bag and inferred role: the one it was
    /// created with, or the latest `update_accessibility`. A view's, when
    /// it carries one (a landmark role, a label).
    pub a11y: RefCell<BTreeMap<Node, (AccessibilityProps, Option<Role>)>>,
    pub a11y_updates: Cell<usize>,
    /// Frames served by `IntrospectionOps::{frame,absolute_frame,device_frame}`.
    pub frames: RefCell<BTreeMap<Node, ViewportRect>>,
    /// What `supports_native_introspection` answers.
    pub native_readback: Cell<bool>,
    /// What `introspect_native` reads back per node; absent = not laid out yet.
    pub native_trees: RefCell<BTreeMap<Node, runtime_shared::introspect::NativeNode>>,
    /// Nodes hidden (or faded to nothing) — set by a test as a toolkit
    /// would hide a view. `IntrospectionOps::is_shown` reports a node and
    /// everything inserted below it not shown, as a toolkit's own answer
    /// walks the ancestors.
    pub hidden: RefCell<std::collections::BTreeSet<Node>>,
    /// `IntrospectionOps::content_clip` per node (absent = `None`, can't
    /// tell) — set by a test as a style's `overflow` would.
    pub clips: RefCell<BTreeMap<Node, caps::ContentClip>>,
    /// `IntrospectionOps::scroll_port(node, Node)` per node (absent =
    /// `None`, not a scroller). `set_scroll_offset` moves the entry and
    /// logs `set_scroll_offset <x> <y> n<node>` to the handle log.
    pub scroll_ports: RefCell<BTreeMap<Node, caps::ScrollPort>>,
    /// `IntrospectionOps::scroll_port(_, Host)` — the page's scroller
    /// (absent = `None`, the window doesn't scroll). `set_scroll_offset`
    /// logs `set_scroll_offset <x> <y> host`.
    pub host_scroll: RefCell<Option<caps::ScrollPort>>,
    /// `IntrospectionOps::keyboard_kind` per node (absent = `None`).
    pub keyboard_kinds: RefCell<BTreeMap<Node, runtime_shared::primitives::text_input::KeyboardKind>>,
    /// `IntrospectionOps::computed_style` per node (absent = `None`, the
    /// robot reports the framework's rules).
    pub computed_styles: RefCell<BTreeMap<Node, caps::ResolvedStyle>>,
    /// `IntrospectionOps::is_focused` per node (absent = `None`, can't
    /// tell) — set by a test as the toolkit's focus would move.
    pub toolkit_focus: RefCell<BTreeMap<Node, bool>>,
    /// Nodes something else covers: `IntrospectionOps::hit_contains`
    /// answers `false` for them (inside their frame, `true` for the rest;
    /// `None` for a node with no frame).
    pub covered: RefCell<std::collections::BTreeSet<Node>>,
    /// `IntrospectionOps::native_pointer`: `None` (the default) = no native
    /// input; `Some(deliver)` = the injection calls `deliver` with the
    /// steps, after the robot has released the backend borrow.
    pub native_input: RefCell<Option<Rc<dyn Fn(&[caps::PointerStep]) -> Result<(), String>>>>,
    /// `IntrospectionOps::native_key`: `None` (the default) = no native key
    /// input (the robot dispatches through the framework); `Some(deliver)` =
    /// the injection calls `deliver` with the press, after the robot has
    /// released the backend borrow.
    pub native_keys: RefCell<Option<Rc<dyn Fn(&caps::KeyPress) -> Result<(), String>>>>,
    /// `IntrospectionOps::move_focus`: `None` (the default) = no focus
    /// traversal; `Some(traverse)` = the injection calls `traverse` with the
    /// node the robot asked through and the direction (`true` = forward),
    /// after the robot has released the backend borrow.
    pub focus_traversal: RefCell<Option<Rc<dyn Fn(Node, bool) -> Result<(), String>>>>,
    /// `IntrospectionOps::shortcut_modifier_is_meta` (default `false`).
    pub shortcut_is_meta: Cell<bool>,
    /// The app-level keyboard sink currently installed
    /// (`AppEnvOps::set_keyboard_sink`) — drive it like a native key source.
    pub keyboard_sink: RefCell<Option<primitives::key::KeyboardSink>>,
    /// The app-level pointer sink currently installed
    /// (`AppEnvOps::set_pointer_sink`).
    pub pointer_sink: RefCell<Option<runtime_shared::pointer_input::PointerSink>>,
}

impl Default for Shared {
    fn default() -> Self {
        Shared {
            log: RefCell::new(Vec::new()),
            muted: RefCell::new(HashSet::new()),
            verbose: Cell::new(false),
            kinds: RefCell::new(BTreeMap::new()),
            children: RefCell::new(BTreeMap::new()),
            parent: RefCell::new(BTreeMap::new()),
            released: RefCell::new(HashSet::new()),
            live_text: RefCell::new(BTreeMap::new()),
            live_runs: RefCell::new(BTreeMap::new()),
            text_link_handlers: RefCell::new(BTreeMap::new()),
            state_setters: RefCell::new(Vec::new()),
            press_handlers: RefCell::new(Vec::new()),
            button_presses: RefCell::new(Vec::new()),
            press_by_node: RefCell::new(BTreeMap::new()),
            slider_changes: RefCell::new(Vec::new()),
            toggle_changes: RefCell::new(Vec::new()),
            text_input_changes: RefCell::new(Vec::new()),
            blur_handlers: RefCell::new(Vec::new()),
            key_down_handlers: RefCell::new(Vec::new()),
            link_activations: RefCell::new(Vec::new()),
            safe_areas: RefCell::new(BTreeMap::new()),
            link_new_tabs: RefCell::new(Vec::new()),
            scroll_handlers: RefCell::new(Vec::new()),
            end_observers: RefCell::new(Vec::new()),
            scroll_axes: RefCell::new(HashMap::new()),
            virtualizers: RefCell::new(Vec::new()),
            virtualizer_anchors: RefCell::new(Vec::new()),
            virtual_grids: RefCell::new(Vec::new()),
            virtual_grid_recycling: RefCell::new(Vec::new()),
            graphics: RefCell::new(Vec::new()),
            portal_dismissals: RefCell::new(Vec::new()),
            portal_backs: RefCell::new(BTreeMap::new()),
            file_drop_handlers: RefCell::new(Vec::new()),
            touch_handlers: RefCell::new(Vec::new()),
            touch_router: RefCell::new(Default::default()),
            hover_handlers: RefCell::new(Vec::new()),
            focus_within_handlers: RefCell::new(Vec::new()),
            view_key_handlers: RefCell::new(Vec::new()),
            view_text_handlers: RefCell::new(Vec::new()),
            own_focus_handlers: RefCell::new(Vec::new()),
            wheel_handlers: RefCell::new(Vec::new()),
            image_load_handlers: RefCell::new(Vec::new()),
            image_error_handlers: RefCell::new(Vec::new()),
            focus_handlers: RefCell::new(Vec::new()),
            splice: Cell::new(false),
            batched_repeat: Cell::new(false),
            renders_lazy_chunks: Cell::new(true),
            hydrating: Cell::new(false),
            preminted: Cell::new(false),
            batched_text_ids: Cell::new(false),
            handles_states_natively: Cell::new(false),
            picks_image_candidates: Cell::new(false),
            screenshot: Cell::new(false),
            platform: RefCell::new(Platform::Custom("host-mock")),
            style_line: RefCell::new(None),
            keeps_own_text_defaults: Cell::new(true),
            mint_class: RefCell::new(None),
            scroll_offsets: RefCell::new(BTreeMap::new()),
            a11y: RefCell::new(BTreeMap::new()),
            a11y_updates: Cell::new(0),
            frames: RefCell::new(BTreeMap::new()),
            style_transitions: RefCell::default(),
            native_readback: Cell::new(false),
            native_trees: RefCell::new(BTreeMap::new()),
            hidden: RefCell::new(std::collections::BTreeSet::new()),
            clips: RefCell::new(BTreeMap::new()),
            scroll_ports: RefCell::new(BTreeMap::new()),
            host_scroll: RefCell::new(None),
            keyboard_kinds: RefCell::new(BTreeMap::new()),
            computed_styles: RefCell::new(BTreeMap::new()),
            toolkit_focus: RefCell::new(BTreeMap::new()),
            covered: RefCell::new(std::collections::BTreeSet::new()),
            native_input: RefCell::new(None),
            native_keys: RefCell::new(None),
            focus_traversal: RefCell::new(None),
            shortcut_is_meta: Cell::new(false),
            keyboard_sink: RefCell::new(None),
            pointer_sink: RefCell::new(None),
        }
    }
}

impl Shared {
    /// Record a core-tier op (unless muted).
    fn rec(&self, name: &'static str, line: String) {
        if self.muted.borrow().contains(name) {
            return;
        }
        self.log.borrow_mut().push(line);
    }

    /// Record a verbose-tier op (only when `verbose` is on; still
    /// mutable).
    fn rec_v(&self, name: &'static str, line: String) {
        if self.verbose.get() {
            self.rec(name, line);
        }
    }
}

fn width_of(rules: &StyleRules) -> String {
    rules
        .width
        .as_ref()
        .map(|w| format!("{w:?}"))
        .unwrap_or_else(|| "none".into())
}

fn presence_digest(state: &PresenceState) -> String {
    if *state == PresenceState::rest() {
        "rest".to_string()
    } else {
        format!("op={:?} ty={:?}", state.opacity, state.translate_y)
    }
}

// ===========================================================================
// Recording view-handle ops (animated-prop writes)
// ===========================================================================

/// `runtime_shared::ViewOps` (the handle-ops trait) whose animated-prop
/// writers record into a thread-local log — `ViewHandle` ops must be
/// `&'static`, so the log can't live in the harness. Drain with
/// [`take_animated_log`].
struct RecordingViewOps;

thread_local! {
    static ANIMATED_LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Drain the thread-local animated-prop write log
/// (`"set_animated_f32 n0 TranslateX 16"`, …).
pub fn take_animated_log() -> Vec<String> {
    ANIMATED_LOG.with(|l| std::mem::take(&mut *l.borrow_mut()))
}

impl runtime_shared::ViewOps for RecordingViewOps {
    fn frame(&self, node: &dyn Any) -> Option<ViewportRect> {
        handle_rec(node, "frame".into());
        placed_rect(node)
    }
    fn rect(&self, node: &dyn Any) -> ViewportRect {
        handle_rec(node, "rect".into());
        placed_rect(node).unwrap_or_default()
    }
    fn absolute_frame(&self, node: &dyn Any) -> Option<ViewportRect> {
        placed_rect(node)
    }
    fn focus(&self, node: &dyn Any) {
        handle_rec(node, "view_focus".into());
    }
    fn blur(&self, node: &dyn Any) {
        handle_rec(node, "view_blur".into());
    }
    fn subscribe_layout(&self, node: &dyn Any, callback: Box<dyn Fn(f32, f32)>) -> runtime_shared::handles::LayoutSubscription {
        handle_rec(node, "subscribe_layout".into());
        let n = node.downcast_ref::<Node>().copied().unwrap_or(Node::MAX);
        let id = LAYOUT_SUBS.with(|subs| {
            let mut subs = subs.borrow_mut();
            let id = subs.0;
            subs.0 += 1;
            subs.1.insert(id, (n, Rc::from(callback)));
            id
        });
        runtime_shared::handles::LayoutSubscription::new(move || {
            let _ = LAYOUT_SUBS.try_with(|subs| subs.borrow_mut().1.remove(&id));
            let _ = HANDLE_LOG.try_with(|l| l.borrow_mut().push(format!("unsubscribe_layout n{n}")));
        })
    }
    fn set_animated_f32(&self, node: &dyn Any, prop: AnimProp, value: f32) {
        let n = node.downcast_ref::<Node>().copied().unwrap_or(Node::MAX);
        ANIMATED_LOG.with(|l| {
            l.borrow_mut()
                .push(format!("set_animated_f32 n{n} {prop:?} {value}"))
        });
    }
}

static RECORDING_VIEW_OPS: RecordingViewOps = RecordingViewOps;

// ---------------------------------------------------------------------------
// Recording handle ops (imperative refs)
// ---------------------------------------------------------------------------

thread_local! {
    static HANDLE_LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Drain the thread-local handle-method log (`"focus n3"`, `"scroll_to n5
/// 0 40"`, …): every imperative-ref method a test's code called on a
/// handle this mock made. The methods answer exactly what the trait
/// defaults do (zero rect, no frame, a subscription that never fires) —
/// they only record.
pub fn take_handle_log() -> Vec<String> {
    HANDLE_LOG.with(|l| std::mem::take(&mut *l.borrow_mut()))
}

thread_local! {
    /// Rects a test placed nodes at, read back by the handle ops' `rect` /
    /// `absolute_frame` (handle ops are `&'static`, so this can't live in
    /// the harness). Set with [`Harness::place`]; cleared per harness.
    static HANDLE_RECTS: RefCell<BTreeMap<Node, ViewportRect>> = const { RefCell::new(BTreeMap::new()) };
}

fn placed_rect(node: &dyn Any) -> Option<ViewportRect> {
    let n = node.downcast_ref::<Node>().copied()?;
    HANDLE_RECTS.with(|r| r.borrow().get(&n).copied())
}

fn handle_rec(node: &dyn Any, what: String) {
    let n = node.downcast_ref::<Node>().copied().unwrap_or(Node::MAX);
    HANDLE_LOG.with(|l| l.borrow_mut().push(format!("{what} n{n}")));
}

/// Every handle-ops trait the vocabulary's refs use, recording.
struct RecordingHandleOps;

static RECORDING_HANDLE_OPS: RecordingHandleOps = RecordingHandleOps;

// `rect` is recorded for every anchorable handle (an overlay measuring its
// trigger), not just views: the trait default answers a zero rect without a
// trace, which hid whether a measurement reached the handle at all.
impl runtime_shared::PressableOps for RecordingHandleOps {
    fn click(&self, node: &dyn Any) {
        handle_rec(node, "click".into())
    }
    fn rect(&self, node: &dyn Any) -> ViewportRect {
        handle_rec(node, "rect".into());
        placed_rect(node).unwrap_or_default()
    }
}

impl runtime_shared::ButtonOps for RecordingHandleOps {
    fn click(&self, node: &dyn Any) {
        handle_rec(node, "click".into())
    }
    fn rect(&self, node: &dyn Any) -> ViewportRect {
        handle_rec(node, "rect".into());
        ViewportRect::default()
    }
}

impl primitives::text_input::TextInputOps for RecordingHandleOps {
    fn focus(&self, node: &dyn Any) {
        handle_rec(node, "focus".into())
    }
    fn blur(&self, node: &dyn Any) {
        handle_rec(node, "blur".into())
    }
    fn select_all(&self, node: &dyn Any) {
        handle_rec(node, "select_all".into())
    }
    fn insert_text(&self, node: &dyn Any, text: &str) {
        handle_rec(node, format!("insert_text {text:?}"))
    }
}

/// A text area as the mock holds it: the widget's own text and selection
/// (UTF-16, like every native control), its change handler and its
/// selection listener — enough for the handle's selection API to behave
/// as on a real backend.
struct TextAreaModel {
    value: String,
    sel: (usize, usize),
    on_change: Rc<dyn Fn(String)>,
    listener: Option<Rc<dyn Fn(usize, usize)>>,
}

thread_local! {
    static TEXT_AREAS: RefCell<HashMap<Node, TextAreaModel>> = RefCell::new(HashMap::new());
}

thread_local! {
    /// Each field's `on_paste`, by node (`set_text_input_paste_handler`).
    static PASTE_HANDLERS: RefCell<HashMap<Node, runtime_shared::PasteHandler>> = RefCell::new(HashMap::new());
}

/// Play the user pasting `files` (with or without text beside them) into
/// field `node`, the way every backend delivers it
/// (`runtime_shared::paste::deliver`). Returns whether the field would
/// insert the paste's text; `true` for a field with no `on_paste`.
pub fn paste_into(node: Node, files: Vec<runtime_shared::DroppedFile>, has_text: bool) -> bool {
    match PASTE_HANDLERS.with(|m| m.borrow().get(&node).cloned()) {
        Some(handler) => runtime_shared::paste::deliver(&*handler, files, has_text),
        None => true,
    }
}

fn text_area_node(node: &dyn Any) -> Node {
    node.downcast_ref::<Node>().copied().unwrap_or(Node::MAX)
}

/// Report text area `node`'s selection to its listener, outside the
/// model borrow (the listener reads the value back through the handle).
fn notify_text_area_selection(node: Node) {
    let hit = TEXT_AREAS.with(|m| m.borrow().get(&node).and_then(|t| t.listener.clone().map(|l| (l, t.sel))));
    if let Some((listener, (a, b))) = hit {
        listener(a, b);
    }
}

/// The text text area `node` holds now (what a user would see).
pub fn text_area_value(node: Node) -> Option<String> {
    TEXT_AREAS.with(|m| m.borrow().get(&node).map(|t| t.value.clone()))
}

/// Play the user moving text area `node`'s caret or selection to the
/// UTF-16 range `start..end` (a click, an arrow key), reporting it to the
/// selection listener as a backend does.
pub fn move_text_area_selection(node: Node, start: usize, end: usize) {
    TEXT_AREAS.with(|m| {
        if let Some(t) = m.borrow_mut().get_mut(&node) {
            t.sel = (start, end);
        }
    });
    notify_text_area_selection(node);
}

/// Play the user typing `text` at text area `node`'s selection: the
/// value changes, the change handler fires, the caret lands after the
/// text and the selection listener hears it.
pub fn type_into_text_area(node: Node, text: &str) {
    let changed = TEXT_AREAS.with(|m| {
        let mut m = m.borrow_mut();
        let t = m.get_mut(&node)?;
        let units: Vec<u16> = t.value.encode_utf16().collect();
        let (a, b) = (t.sel.0.min(units.len()), t.sel.1.min(units.len()));
        let mut out = units[..a].to_vec();
        out.extend(text.encode_utf16());
        let caret = out.len();
        out.extend_from_slice(&units[b..]);
        t.value = String::from_utf16(&out).expect("text area value is valid UTF-16");
        t.sel = (caret, caret);
        Some((t.on_change.clone(), t.value.clone()))
    });
    if let Some((on_change, value)) = changed {
        on_change(value);
        notify_text_area_selection(node);
    }
}

impl primitives::text_area::TextAreaOps for RecordingHandleOps {
    fn focus(&self, node: &dyn Any) {
        handle_rec(node, "focus".into())
    }
    fn blur(&self, node: &dyn Any) {
        handle_rec(node, "blur".into())
    }
    fn select_all(&self, node: &dyn Any) {
        handle_rec(node, "select_all".into())
    }
    fn insert_text(&self, node: &dyn Any, text: &str) {
        handle_rec(node, format!("insert_text {text:?}"));
        type_into_text_area(text_area_node(node), text);
    }
    fn value(&self, node: &dyn Any) -> String {
        let n = text_area_node(node);
        TEXT_AREAS.with(|m| m.borrow().get(&n).map(|t| t.value.clone()).unwrap_or_default())
    }
    fn selection_utf16(&self, node: &dyn Any) -> Option<(usize, usize)> {
        let n = text_area_node(node);
        TEXT_AREAS.with(|m| m.borrow().get(&n).map(|t| t.sel))
    }
    fn set_selection_utf16(&self, node: &dyn Any, start: usize, end: usize) {
        handle_rec(node, format!("set_selection {start}..{end}"));
        move_text_area_selection(text_area_node(node), start, end);
    }
    fn caret_rect(&self, node: &dyn Any) -> Option<ViewportRect> {
        handle_rec(node, "caret_rect".into());
        // One 16-pt line, the caret's x the selection end in units: a
        // stand-in a test can tell moved.
        let n = text_area_node(node);
        TEXT_AREAS.with(|m| {
            m.borrow().get(&n).map(|t| ViewportRect { x: t.sel.1 as f32, y: 0.0, width: 1.0, height: 16.0 })
        })
    }
}

thread_local! {
    /// Live `ViewHandle::on_layout` callbacks: the next id, then each
    /// subscription's node and callback by id. Dropping the subscription
    /// removes its entry.
    static LAYOUT_SUBS: RefCell<(u64, BTreeMap<u64, (Node, Rc<dyn Fn(f32, f32)>)>)> =
        RefCell::new((0, BTreeMap::new()));
}

/// Play the backend laying out: deliver `(width, height)` to every live
/// `on_layout` subscription, in subscription order — what a real backend
/// does after a layout pass. Returns the nodes it reached.
pub fn fire_layouts(width: f32, height: f32) -> Vec<Node> {
    let subs: Vec<(Node, Rc<dyn Fn(f32, f32)>)> =
        LAYOUT_SUBS.with(|subs| subs.borrow().1.values().cloned().collect());
    for (_, callback) in &subs {
        callback(width, height);
    }
    subs.into_iter().map(|(n, _)| n).collect()
}

/// A scroll view's handle node: the mock node plus the recorder, so a
/// `scroll_to` moves the offset `ScrollOps::node_scroll` reports, as a
/// real scroller's would.
struct ScrollHandleNode {
    node: Node,
    shared: std::rc::Weak<Shared>,
}

struct RecordingScrollOps;

static RECORDING_SCROLL_OPS: RecordingScrollOps = RecordingScrollOps;

impl primitives::scroll_view::ScrollViewOps for RecordingScrollOps {
    fn scroll_to(&self, node: &dyn Any, x: f32, y: f32) {
        let Some(h) = node.downcast_ref::<ScrollHandleNode>() else { return };
        handle_rec(&h.node, format!("scroll_to {x} {y}"));
        if let Some(shared) = h.shared.upgrade() {
            shared.scroll_offsets.borrow_mut().insert(h.node, (x, y));
        }
    }
}

thread_local! {
    /// What each grid's scrollport is, as [`set_virtual_grid_scrollport`]
    /// last said — the mock's stand-in for a backend's measurement.
    static GRID_SCROLLPORTS: RefCell<HashMap<Node, primitives::virtual_grid::Scrollport>> =
        RefCell::new(HashMap::new());
    /// Live `subscribe_scrollport` callbacks, by grid node.
    static GRID_SCROLLPORT_SUBS: RefCell<Vec<(Node, Rc<dyn Fn(primitives::virtual_grid::Scrollport)>)>> =
        const { RefCell::new(Vec::new()) };
}

/// Play the backend measuring grid `node`: store `port` as its scrollport
/// and deliver it to every `subscribe_scrollport` callback for that node —
/// what a real backend does after a resize or a scrollbar change.
pub fn set_virtual_grid_scrollport(node: Node, port: primitives::virtual_grid::Scrollport) {
    GRID_SCROLLPORTS.with(|m| m.borrow_mut().insert(node, port));
    let subs: Vec<_> = GRID_SCROLLPORT_SUBS.with(|v| {
        v.borrow().iter().filter(|(n, _)| *n == node).map(|(_, f)| f.clone()).collect()
    });
    for f in subs {
        f(port);
    }
}

impl primitives::virtualizer::VirtualizerOps for RecordingHandleOps {
    fn scroll_to(&self, node: &dyn Any, x: f32, y: f32) {
        handle_rec(node, format!("scroll_to {x} {y}"))
    }
    fn scroll_to_index(&self, node: &dyn Any, index: usize) {
        handle_rec(node, format!("scroll_to_index {index}"))
    }
    fn scroll_to_end(&self, node: &dyn Any) {
        handle_rec(node, "scroll_to_end".into())
    }
    fn hold_leading(&self, node: &dyn Any, key: u64) {
        handle_rec(node, format!("hold_leading {key}"))
    }
    fn is_at_end(&self, node: &dyn Any) -> bool {
        handle_rec(node, "is_at_end".into());
        true
    }
}

impl primitives::virtual_grid::VirtualGridOps for RecordingHandleOps {
    fn scroll_to_cell(&self, node: &dyn Any, col: usize, row: usize) {
        handle_rec(node, format!("scroll_to_cell {col} {row}"))
    }
    fn scroll_offset(&self, node: &dyn Any) -> (f32, f32) {
        handle_rec(node, "scroll_offset".into());
        (0.0, 0.0)
    }
    fn scroll_to(&self, node: &dyn Any, x: f32, y: f32) {
        handle_rec(node, format!("scroll_to {x} {y}"))
    }
    fn keep_row_mounted(&self, node: &dyn Any, row: Option<usize>) {
        handle_rec(node, format!("keep_row_mounted {row:?}"))
    }
    fn keep_col_mounted(&self, node: &dyn Any, col: Option<usize>) {
        handle_rec(node, format!("keep_col_mounted {col:?}"))
    }
    fn scrollport(&self, node: &dyn Any) -> Option<primitives::virtual_grid::Scrollport> {
        handle_rec(node, "scrollport".into());
        let n = node.downcast_ref::<Node>().copied()?;
        GRID_SCROLLPORTS.with(|m| m.borrow().get(&n).copied())
    }
    fn subscribe_scrollport(
        &self,
        node: &dyn Any,
        callback: Box<dyn Fn(primitives::virtual_grid::Scrollport)>,
    ) -> runtime_shared::handles::LayoutSubscription {
        handle_rec(node, "subscribe_scrollport".into());
        let n = node.downcast_ref::<Node>().copied().unwrap_or(Node::MAX);
        let cb: Rc<dyn Fn(primitives::virtual_grid::Scrollport)> = Rc::from(callback);
        let id = Rc::as_ptr(&cb) as *const () as usize;
        GRID_SCROLLPORT_SUBS.with(|v| v.borrow_mut().push((n, cb)));
        runtime_shared::handles::LayoutSubscription::new(move || {
            let _ = GRID_SCROLLPORT_SUBS.try_with(|v| {
                v.borrow_mut().retain(|(k, c)| !(*k == n && Rc::as_ptr(c) as *const () as usize == id))
            });
            let _ = HANDLE_LOG.try_with(|l| l.borrow_mut().push(format!("unsubscribe_scrollport n{n}")));
        })
    }
}

// ===========================================================================
// HostMock
// ===========================================================================

/// The recording scene host. Construct through [`Harness`] (or
/// [`HostMock::new`] for bespoke setups).
pub struct HostMock {
    next: Node,
    /// Shared recorder handle (same `Rc` the harness holds).
    pub s: Rc<Shared>,
}

impl HostMock {
    pub fn new(shared: Rc<Shared>) -> Self {
        HostMock { next: 0, s: shared }
    }

    /// Mint the next node id, recording `create n{id} {desc}` and the
    /// kind entry.
    fn mint(&mut self, desc: String) -> Node {
        let n = self.next;
        self.next += 1;
        self.s.kinds.borrow_mut().insert(n, desc.clone());
        self.s.rec("create", format!("create n{n} {desc}"));
        n
    }

    /// Mint WITHOUT logging (batch materialization mints through the
    /// batch digest instead).
    fn mint_silent(&mut self, desc: &str) -> Node {
        let n = self.next;
        self.next += 1;
        self.s.kinds.borrow_mut().insert(n, desc.to_string());
        n
    }

    fn link(&self, parent: Node, child: Node, index: Option<usize>) {
        let mut children = self.s.children.borrow_mut();
        let list = children.entry(parent).or_default();
        match index {
            Some(i) if i <= list.len() => list.insert(i, child),
            _ => list.push(child),
        }
        self.s.parent.borrow_mut().insert(child, parent);
    }
}

// ---------------------------------------------------------------------------
// Host — the structural seam
// ---------------------------------------------------------------------------

impl Host for HostMock {
    type Node = Node;

    fn insert(&mut self, parent: &mut Node, child: Node) {
        self.s.rec("insert", format!("insert n{parent} <- n{child}"));
        self.link(*parent, child, None);
    }

    fn insert_many(&mut self, parent: &mut Node, children: Vec<Node>) {
        let kids: Vec<String> = children.iter().map(|c| format!("n{c}")).collect();
        self.s.rec(
            "insert_many",
            format!("insert_many n{parent} <- [{}]", kids.join(", ")),
        );
        for child in children {
            self.link(*parent, child, None);
        }
    }

    fn insert_at(&mut self, parent: &mut Node, child: Node, index: usize) {
        self.s.rec(
            "insert_at",
            format!("insert_at n{parent} <- n{child} @ {index}"),
        );
        // A move of an already-mounted child detaches first (DOM
        // `insertBefore` semantics).
        if let Some(old_parent) = self.s.parent.borrow().get(&child).copied() {
            if let Some(list) = self.s.children.borrow_mut().get_mut(&old_parent) {
                list.retain(|c| c != &child);
            }
        }
        self.link(*parent, child, Some(index));
    }

    fn remove_child(&mut self, parent: &Node, child: &Node) {
        self.s.rec(
            "remove_child",
            format!("remove_child n{parent} -x n{child}"),
        );
        if let Some(list) = self.s.children.borrow_mut().get_mut(parent) {
            list.retain(|c| c != child);
        }
        self.s.parent.borrow_mut().remove(child);
    }

    fn clear_children(&mut self, node: &Node) {
        self.s.rec("clear_children", format!("clear_children n{node}"));
        if let Some(list) = self.s.children.borrow_mut().get_mut(node) {
            let mut parent = self.s.parent.borrow_mut();
            for c in list.drain(..) {
                parent.remove(&c);
            }
        }
    }

    /// Recorded so tests can tell a real DISPOSAL from the
    /// `clear_children` that merely detaches a retained screen — the
    /// distinction `Host::release_subtree` exists to carry.
    fn release_subtree(&mut self, node: &Node) {
        self.s.rec("release_subtree", format!("release_subtree n{node}"));
        self.s.released.borrow_mut().insert(*node);
    }

    fn create_anchor(&mut self) -> Node {
        self.mint("anchor".into())
    }

    fn supports_splice(&self) -> bool {
        self.s.splice.get()
    }
}

// ---------------------------------------------------------------------------
// App environment + lifecycle
// ---------------------------------------------------------------------------

impl caps::AppEnvOps for HostMock {
    fn platform(&self) -> Platform {
        *self.s.platform.borrow()
    }

    fn set_page_metadata(&mut self, meta: &PageMetadata) {
        self.s
            .rec_v("set_page_metadata", format!("set_page_metadata {:?}", meta.title));
    }

    fn set_app_background(&mut self, color: &Tokenized<Color>) {
        self.s
            .rec_v("set_app_background", format!("set_app_background {color:?}"));
    }

    fn set_scrollbar_theme(&mut self, _thumb: &Tokenized<Color>, _track: &Tokenized<Color>) {
        self.s
            .rec_v("set_scrollbar_theme", "set_scrollbar_theme".to_string());
    }

    fn set_keyboard_sink(&mut self, sink: Option<primitives::key::KeyboardSink>) {
        self.s.rec_v(
            "set_keyboard_sink",
            format!("set_keyboard_sink {}", if sink.is_some() { "some" } else { "none" }),
        );
        *self.s.keyboard_sink.borrow_mut() = sink;
    }

    fn set_pointer_sink(&mut self, sink: Option<runtime_shared::pointer_input::PointerSink>) {
        self.s.rec_v(
            "set_pointer_sink",
            format!("set_pointer_sink {}", if sink.is_some() { "some" } else { "none" }),
        );
        *self.s.pointer_sink.borrow_mut() = sink;
    }

    fn set_pointer_lock(&mut self, locked: bool) {
        self.s.rec_v("set_pointer_lock", format!("set_pointer_lock {locked}"));
    }

    fn set_cursor_hidden(&mut self, hidden: bool) {
        self.s.rec_v("set_cursor_hidden", format!("set_cursor_hidden {hidden}"));
    }
}

impl caps::LifecycleOps for HostMock {
    fn finish(&mut self, root: Node) {
        self.s.rec_v("finish", format!("finish n{root}"));
    }

    fn run_layout(&mut self) {
        self.s.rec_v("run_layout", "run_layout".to_string());
    }

    /// The mock lays out only when a test says so ([`Harness::run_layout_pass`]),
    /// like a backend whose pass runs on a later turn: the work waits for it.
    fn after_next_layout_pass(f: Box<dyn FnOnce()>) {
        runtime_shared::after_layout::queue(f);
    }

    fn is_hydrating(&self) -> bool {
        self.s.hydrating.get()
    }

    fn renders_lazy_chunks(&self) -> bool {
        self.s.renders_lazy_chunks.get()
    }
}

// ---------------------------------------------------------------------------
// View + input + pressable
// ---------------------------------------------------------------------------

impl caps::ViewOps for HostMock {
    fn create_view(&mut self, a11y: &AccessibilityProps) -> Node {
        let node = self.mint("view".into());
        // Only a view that says something (a landmark role, a label): most
        // views carry nothing, and tests that read `a11y` as "the
        // pressables and fields" would see every plain container.
        if !a11y.is_default() {
            self.s.a11y.borrow_mut().insert(node, (a11y.clone(), None));
        }
        node
    }

    fn make_view_handle(&self, node: &Node) -> runtime_shared::ViewHandle {
        // Real (recording) animated-prop ops, not the trait's no-op
        // default — animated-bind regression tests assert writes reach
        // `ViewOps::set_animated_f32` (drain via `take_animated_log`).
        runtime_shared::ViewHandle::new(Rc::new(*node), &RECORDING_VIEW_OPS)
    }

    fn set_anchor(&mut self, node: &Node, name: &str) {
        self.s.rec("set_anchor", format!("set_anchor n{node} {name}"));
    }

    fn set_scroll_margin_top(&mut self, node: &Node, px: f32) {
        self.s.rec("set_scroll_margin_top", format!("set_scroll_margin_top n{node} {px}"));
    }
}

impl caps::InputOps for HostMock {
    fn set_preserves_focus(&mut self, node: &Node, preserve: bool) {
        self.s.rec("set_preserves_focus", format!("set_preserves_focus n{node} {preserve}"));
    }

    fn install_touch_handler(&mut self, node: &Node, handler: TouchHandler) {
        self.s
            .rec_v("install_touch_handler", format!("install_touch_handler n{node}"));
        self.s.touch_handlers.borrow_mut().push((*node, handler));
    }

    fn claim_touch(&mut self, node: &Node, _touch_id: TouchId) {
        self.s.rec_v("claim_touch", format!("claim_touch n{node}"));
    }

    fn install_wheel_handler(&mut self, node: &Node, handler: WheelHandler) {
        self.s
            .rec_v("install_wheel_handler", format!("install_wheel_handler n{node}"));
        self.s.wheel_handlers.borrow_mut().push((*node, handler));
    }

    fn install_hover_handler(&mut self, node: &Node, handler: HoverHandler) {
        self.s
            .rec_v("install_hover_handler", format!("install_hover_handler n{node}"));
        self.s.hover_handlers.borrow_mut().push((*node, handler));
    }

    fn install_focus_handler(&mut self, node: &Node, handler: runtime_shared::FocusWithinHandler) {
        self.s
            .rec_v("install_focus_handler", format!("install_focus_handler n{node}"));
        self.s.focus_within_handlers.borrow_mut().push((*node, handler));
    }

    fn set_focusable(&mut self, node: &Node, focusable: bool) {
        self.s.rec("set_focusable", format!("set_focusable n{node} {focusable}"));
    }

    fn install_key_handlers(
        &mut self,
        node: &Node,
        down: Option<primitives::key::KeyDownHandler>,
        up: Option<runtime_shared::KeyUpHandler>,
    ) {
        self.s.rec(
            "install_key_handlers",
            format!("install_key_handlers n{node} down={} up={}", down.is_some(), up.is_some()),
        );
        self.s.view_key_handlers.borrow_mut().push((*node, down, up));
    }

    fn install_text_handler(&mut self, node: &Node, handler: runtime_shared::TextHandler) {
        self.s.rec("install_text_handler", format!("install_text_handler n{node}"));
        self.s.view_text_handlers.borrow_mut().push((*node, handler));
    }

    fn install_own_focus_handler(&mut self, node: &Node, handler: runtime_shared::FocusWithinHandler) {
        self.s
            .rec_v("install_own_focus_handler", format!("install_own_focus_handler n{node}"));
        self.s.own_focus_handlers.borrow_mut().push((*node, handler));
    }

    fn mark_keeps_keyboard(&mut self, node: &Node) {
        self.s.rec_v("mark_keeps_keyboard", format!("mark_keeps_keyboard n{node}"));
    }
    fn mark_preserves_focus(&mut self, node: &Node) {
        self.s
            .rec_v("mark_preserves_focus", format!("mark_preserves_focus n{node}"));
    }

    fn install_file_drop_handler(&mut self, node: &Node, handler: FileDropHandler) {
        self.s.rec_v(
            "install_file_drop_handler",
            format!("install_file_drop_handler n{node}"),
        );
        self.s.file_drop_handlers.borrow_mut().push((*node, handler));
    }
}

impl caps::PressableOps for HostMock {
    fn set_pressable_activation(&mut self, node: &Node, _on_press: Rc<dyn Fn()>, activation: runtime_shared::PressActivation) {
        self.s.rec("set_pressable_activation", format!("set_pressable_activation n{node} {activation:?}"));
    }

    fn create_pressable(&mut self, on_click: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Node {
        self.s.press_handlers.borrow_mut().push(on_click.clone());
        let node = self.mint("pressable".into());
        self.s.a11y.borrow_mut().insert(node, (a11y.clone(), None));
        self.s.press_by_node.borrow_mut().insert(node, on_click);
        node
    }

    /// Same as `create_pressable`, minted under a distinct kind so a test
    /// can tell which activation mode the mount handler asked for. The
    /// mock has no pointer stream; its `click` fires the press once,
    /// which is the contract for a discrete activation in either mode.
    fn create_pressable_on_down(&mut self, on_press: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Node {
        self.s.press_handlers.borrow_mut().push(on_press.clone());
        let node = self.mint("pressable_on_down".into());
        self.s.a11y.borrow_mut().insert(node, (a11y.clone(), None));
        self.s.press_by_node.borrow_mut().insert(node, on_press);
        node
    }

    fn make_pressable_handle(&self, node: &Node) -> runtime_shared::PressableHandle {
        runtime_shared::PressableHandle::new(Rc::new(*node), &RECORDING_HANDLE_OPS)
    }
}

// ---------------------------------------------------------------------------
// Text + button
// ---------------------------------------------------------------------------

impl caps::TextOps for HostMock {
    fn set_text_selectable(&mut self, node: &Node, selectable: bool) {
        self.s.rec("set_text_selectable", format!("set_text_selectable n{node} {selectable}"));
    }

    /// A fixed, recordable answer (logged as `font_metrics <family> <size>`):
    /// advance 0.6 × size, line height 1.25 × size, fixed-pitch when the
    /// family's stack is monospace. A mock has no real text to match;
    /// this gives runtime-server round-trip tests a non-`None` answer to
    /// carry.
    fn font_metrics(&self, spec: &runtime_shared::FontSpec) -> Option<runtime_shared::FontMetrics> {
        let stack = spec.family.as_stack().to_string();
        self.s.log.borrow_mut().push(format!("font_metrics {stack} {}", spec.size));
        let monospace = matches!(
            runtime_shared::font_stack::first_generic(&stack),
            Some(runtime_shared::font_stack::StackEntry::Monospace)
        );
        Some(runtime_shared::FontMetrics::new(
            spec.size * 0.6,
            spec.size * 1.25,
            spec.size * 0.8,
            spec.size * 0.2,
            monospace,
            if monospace { "mock-mono" } else { "mock-sans" },
        ))
    }

    fn create_text(&mut self, content: &str, _a11y: &AccessibilityProps) -> Node {
        self.mint(format!("text {content:?}"))
    }

    fn create_styled_text(&mut self, runs: &[TextRun], _a11y: &AccessibilityProps) -> Node {
        let texts: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
        let node = self.mint(format!("styled_text {texts:?}"));
        self.s.live_runs.borrow_mut().insert(node, runs.to_vec());
        node
    }

    fn create_selectable_text(&mut self, content: &str, _a11y: &AccessibilityProps) -> Node {
        self.mint(format!("selectable_text {content:?}"))
    }

    fn create_selectable_styled_text(&mut self, runs: &[TextRun], _a11y: &AccessibilityProps) -> Node {
        let texts: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
        let node = self.mint(format!("selectable_styled_text {texts:?}"));
        self.s.live_runs.borrow_mut().insert(node, runs.to_vec());
        node
    }

    fn create_text_with_id(&mut self, content: &str, _a11y: &AccessibilityProps) -> Option<(Node, u32)> {
        if !self.s.batched_text_ids.get() {
            return None;
        }
        let node = self.mint(format!("text_with_id {content:?}"));
        Some((node, node))
    }

    fn update_text_by_id(&mut self, id: u32, content: String) {
        self.s.rec("update_text", format!("update_text_by_id {id} {content:?}"));
    }

    fn release_text_id(&mut self, _id: u32) {}

    fn update_styled_text(&mut self, node: &Node, runs: &[TextRun]) {
        let texts: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
        self.s
            .rec("update_styled_text", format!("update_styled_text n{node} {texts:?}"));
        self.s.live_runs.borrow_mut().insert(*node, runs.to_vec());
    }

    fn set_text_link_handler(&mut self, node: &Node, on_activate: Rc<dyn Fn(&str)>) {
        self.s.rec("set_text_link_handler", format!("set_text_link_handler n{node}"));
        self.s.text_link_handlers.borrow_mut().insert(*node, on_activate);
    }

    fn update_text(&mut self, node: &Node, content: &str) {
        self.s
            .rec("update_text", format!("update_text n{node} {content:?}"));
        self.s.live_text.borrow_mut().insert(*node, content.to_string());
    }

    // create_text_with_id stays the trait default (`None`): dyn text
    // exercises the create+update fallback.
}

impl caps::ButtonOps for HostMock {
    fn update_button_icons(&mut self, node: &Node, leading_icon: Option<&IconData>, trailing_icon: Option<&IconData>) {
        self.s.rec("update_button_icons", format!("update_button_icons n{node} leading={} trailing={}", leading_icon.is_some(), trailing_icon.is_some()));
    }

    fn make_button_handle(&self, node: &Node) -> runtime_shared::ButtonHandle {
        runtime_shared::ButtonHandle::new(Rc::new(*node), &RECORDING_HANDLE_OPS)
    }

    fn create_button(
        &mut self,
        label: &str,
        on_click: &Action,
        _leading_icon: Option<&IconData>,
        _trailing_icon: Option<&IconData>,
        _a11y: &AccessibilityProps,
    ) -> Node {
        self.s.button_presses.borrow_mut().push(on_click.fire.clone());
        let node = self.mint(format!("button {label:?}"));
        self.s.press_by_node.borrow_mut().insert(node, on_click.fire.clone());
        node
    }

    fn update_button_label(&mut self, node: &Node, label: &str) {
        self.s.rec(
            "update_button_label",
            format!("update_button_label n{node} {label:?}"),
        );
        self.s.live_text.borrow_mut().insert(*node, label.to_string());
    }
}

// ---------------------------------------------------------------------------
// Image + icon + link
// ---------------------------------------------------------------------------

impl caps::ImageOps for HostMock {
    fn create_image(&mut self, src: &str, _alt: Option<&str>, _a11y: &AccessibilityProps) -> Node {
        self.mint(format!("image {src:?}"))
    }

    fn update_image_src(&mut self, node: &Node, src: &str) {
        self.s
            .rec("update_image_src", format!("update_image_src n{node} {src:?}"));
    }

    fn update_image_alt(&mut self, node: &Node, alt: Option<&str>) {
        self.s
            .rec_v("update_image_alt", format!("update_image_alt n{node} {alt:?}"));
    }

    /// Logged as `image_hints n<id> <srcset> <loading> <priority> <size>`
    /// (the srcset as its HTML attribute), so a test reads one line.
    fn update_image_hints(&mut self, node: &Node, hints: &runtime_shared::ImageHints) {
        let srcset = hints
            .srcset
            .as_ref()
            .and_then(|set| set.to_srcset_attr(str::to_string).map(|a| match &set.sizes {
                Some(sizes) => format!("{a:?} sizes={sizes:?}"),
                None => format!("{a:?}"),
            }))
            .unwrap_or_else(|| "-".into());
        let size = hints.size.map(|s| format!("{}x{}", s.width, s.height)).unwrap_or_else(|| "-".into());
        self.s.rec(
            "update_image_hints",
            format!(
                "image_hints n{node} {srcset} {:?} {:?} {size}",
                hints.loading, hints.fetch_priority
            ),
        );
    }

    fn picks_image_candidates(&self) -> bool {
        self.s.picks_image_candidates.get()
    }

    fn install_image_load_handler(&mut self, node: &Node, handler: ImageLoadHandler) {
        self.s.rec_v(
            "install_image_load_handler",
            format!("install_image_load_handler n{node}"),
        );
        self.s.image_load_handlers.borrow_mut().push((*node, handler));
    }

    fn install_image_error_handler(&mut self, node: &Node, handler: ImageErrorHandler) {
        self.s.rec_v(
            "install_image_error_handler",
            format!("install_image_error_handler n{node}"),
        );
        self.s.image_error_handlers.borrow_mut().push((*node, handler));
    }
}

impl caps::IconOps for HostMock {
    fn create_icon(
        &mut self,
        _data: &IconData,
        color: Option<&Color>,
        _a11y: &AccessibilityProps,
    ) -> Node {
        let node = self.mint("icon".into());
        if let Some(color) = color {
            self.s.rec_v("create_icon_color", format!("create_icon_color n{node} {}", color.0));
        }
        node
    }

    fn update_icon_color(&mut self, node: &Node, color: &Color) {
        self.s
            .rec_v("update_icon_color", format!("update_icon_color n{node} {}", color.0));
    }

    fn update_icon_data(&mut self, node: &Node, data: &IconData) {
        // The glyph geometry is the observable — a live `data` source has
        // to reach the backend with the NEW paths, not just fire.
        self.s.rec_v(
            "update_icon_data",
            format!("update_icon_data n{node} {:?}", data.paths),
        );
    }

    fn update_icon_stroke(&mut self, node: &Node, progress: f32) {
        self.s
            .rec_v("update_icon_stroke", format!("update_icon_stroke n{node} {progress}"));
    }

    fn animate_icon_stroke(
        &mut self,
        node: &Node,
        from: f32,
        to: f32,
        duration_ms: u32,
        _easing: Easing,
        _infinite: bool,
        _autoreverses: bool,
    ) {
        self.s.rec_v(
            "animate_icon_stroke",
            format!("animate_icon_stroke n{node} {from}->{to} {duration_ms}ms"),
        );
    }
}

impl caps::LinkOps for HostMock {
    fn update_link_new_tab(&mut self, node: &Node, new_tab: bool) {
        self.s.rec("update_link_new_tab", format!("update_link_new_tab n{node} {new_tab}"));
    }

    fn create_link(&mut self, config: LinkConfig, _a11y: &AccessibilityProps) -> Node {
        self.s
            .link_activations
            .borrow_mut()
            .push(config.on_activate.clone());
        self.s.link_new_tabs.borrow_mut().push(config.new_tab);
        self.mint(format!("link route={:?} url={:?}", config.route, config.url))
    }

    fn update_link_url(&mut self, node: &Node, url: &str) {
        self.s
            .rec_v("update_link_url", format!("update_link_url n{node} {url:?}"));
    }
}

// ---------------------------------------------------------------------------
// Form widgets
// ---------------------------------------------------------------------------

impl caps::TextInputOps for HostMock {
    fn update_text_area_placeholder(&mut self, node: &Node, placeholder: Option<&str>) {
        self.s.rec("update_text_area_placeholder", format!("update_text_area_placeholder n{node} {placeholder:?}"));
    }

    fn update_text_area_layout(&mut self, node: &Node, wrap: bool, min_rows: Option<u32>, max_rows: Option<u32>) {
        self.s.rec("update_text_area_layout", format!("update_text_area_layout n{node} wrap={wrap} rows={min_rows:?}..{max_rows:?}"));
    }

    fn make_text_input_handle(&self, node: &Node) -> primitives::text_input::TextInputHandle {
        primitives::text_input::TextInputHandle::new(Rc::new(*node), &RECORDING_HANDLE_OPS)
    }

    fn make_text_area_handle(&self, node: &Node) -> primitives::text_area::TextAreaHandle {
        primitives::text_area::TextAreaHandle::new(Rc::new(*node), &RECORDING_HANDLE_OPS)
    }

    fn create_text_input(
        &mut self,
        _initial_value: &str,
        _placeholder: Option<&str>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<primitives::key::KeyDownHandler>,
        on_blur: Option<primitives::text_input::BlurHandler>,
        _secure: bool,
        _a11y: &AccessibilityProps,
    ) -> Node {
        self.s.text_input_changes.borrow_mut().push(on_change);
        self.s.key_down_handlers.borrow_mut().push(on_key_down);
        self.s.blur_handlers.borrow_mut().push(on_blur);
        self.mint("text_input".into())
    }

    fn update_text_input_value(&mut self, node: &Node, value: &str) {
        self.s.rec(
            "update_text_input_value",
            format!("update_text_input_value n{node} {value:?}"),
        );
    }

    fn update_text_input_secure(&mut self, node: &Node, secure: bool) {
        self.s.rec_v(
            "update_text_input_secure",
            format!("update_text_input_secure n{node} {secure}"),
        );
    }

    fn update_text_input_keyboard(
        &mut self,
        node: &Node,
        keyboard: runtime_shared::primitives::text_input::KeyboardKind,
    ) {
        self.s.rec_v(
            "update_text_input_keyboard",
            format!("update_text_input_keyboard n{node} {keyboard:?}"),
        );
    }

    fn update_text_input_content_sensitivity(
        &mut self,
        node: &Node,
        sensitivity: runtime_shared::primitives::text_input::ContentSensitivity,
    ) {
        self.s.rec_v(
            "update_text_input_content_sensitivity",
            format!("update_text_input_content_sensitivity n{node} {sensitivity:?}"),
        );
    }

    fn update_text_input_return_key(&mut self, node: &Node, key: runtime_shared::primitives::text_input::ReturnKey) {
        self.s.rec_v("update_text_input_return_key", format!("update_text_input_return_key n{node} {key:?}"));
    }

    fn update_text_input_placeholder_color(&mut self, node: &Node, color: Option<&runtime_shared::Color>) {
        self.s.rec_v(
            "update_text_input_placeholder_color",
            format!("update_text_input_placeholder_color n{node} {color:?}"),
        );
    }

    fn update_text_area_placeholder_color(&mut self, node: &Node, color: Option<&runtime_shared::Color>) {
        self.s.rec_v(
            "update_text_area_placeholder_color",
            format!("update_text_area_placeholder_color n{node} {color:?}"),
        );
    }

    fn set_text_input_focus_handler(&mut self, node: &Node, handler: Rc<dyn Fn(bool)>) {
        self.s.rec_v(
            "set_text_input_focus_handler",
            format!("set_text_input_focus_handler n{node}"),
        );
        self.s.focus_handlers.borrow_mut().push((*node, handler));
    }

    fn set_text_input_paste_handler(&mut self, node: &Node, handler: runtime_shared::PasteHandler) {
        self.s.rec_v("set_text_input_paste_handler", format!("set_text_input_paste_handler n{node}"));
        PASTE_HANDLERS.with(|m| m.borrow_mut().insert(*node, handler));
    }

    fn update_text_input_placeholder(&mut self, node: &Node, placeholder: Option<&str>) {
        self.s.rec_v(
            "update_text_input_placeholder",
            format!("update_text_input_placeholder n{node} {placeholder:?}"),
        );
    }

    fn create_text_area(
        &mut self,
        initial_value: &str,
        _placeholder: Option<&str>,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<primitives::key::KeyDownHandler>,
        a11y: &AccessibilityProps,
    ) -> Node {
        self.s.text_input_changes.borrow_mut().push(on_change);
        self.s.key_down_handlers.borrow_mut().push(on_key_down);
        // A text area has no `on_blur` slot; keep the two capture lists
        // index-aligned with `text_input_changes` so `blur_handler(i)`
        // means the same creation as `text_input_change(i)`.
        self.s.blur_handlers.borrow_mut().push(None);
        // Wrap / row bounds are create-time config with no update op, so
        // the create line is the only place they are observable.
        let on_change_model = self.s.text_input_changes.borrow().last().cloned().expect("pushed above");
        let node = self.mint(format!("text_area wrap={wrap} min_rows={min_rows:?} max_rows={max_rows:?}"));
        // Kept like every other kind's bag, so `a11y_by_label` finds a
        // text area by its accessible name.
        self.s.a11y.borrow_mut().insert(node, (a11y.clone(), None));
        let end = initial_value.encode_utf16().count();
        TEXT_AREAS.with(|m| {
            m.borrow_mut().insert(
                node,
                TextAreaModel { value: initial_value.to_owned(), sel: (end, end), on_change: on_change_model, listener: None },
            )
        });
        node
    }

    fn set_text_area_selection_listener(&mut self, node: &Node, listener: Rc<dyn Fn(usize, usize)>) {
        self.s.rec_v("set_text_area_selection_listener", format!("set_text_area_selection_listener n{node}"));
        TEXT_AREAS.with(|m| {
            if let Some(t) = m.borrow_mut().get_mut(node) {
                t.listener = Some(listener);
            }
        });
    }

    fn update_text_area_value(&mut self, node: &Node, value: &str) {
        self.s.rec_v(
            "update_text_area_value",
            format!("update_text_area_value n{node} {value:?}"),
        );
        // A controlled write puts the caret at the end, as a native
        // widget's `setText` does.
        TEXT_AREAS.with(|m| {
            if let Some(t) = m.borrow_mut().get_mut(node) {
                if t.value != value {
                    t.value = value.to_owned();
                    let end = value.encode_utf16().count();
                    t.sel = (end, end);
                }
            }
        });
    }
}

impl caps::ToggleOps for HostMock {
    fn create_toggle(
        &mut self,
        initial_value: bool,
        on_change: Rc<dyn Fn(bool)>,
        _a11y: &AccessibilityProps,
    ) -> Node {
        self.s.toggle_changes.borrow_mut().push(on_change);
        self.mint(format!("toggle {initial_value}"))
    }

    fn update_toggle_value(&mut self, node: &Node, value: bool) {
        self.s.rec(
            "update_toggle_value",
            format!("update_toggle_value n{node} {value}"),
        );
    }
}

impl caps::SliderOps for HostMock {
    fn update_slider_range(&mut self, node: &Node, min: f32, max: f32, step: Option<f32>) {
        self.s.rec("update_slider_range", format!("update_slider_range n{node} {min}..{max} step {step:?}"));
    }

    fn create_slider(
        &mut self,
        _initial_value: f32,
        _min: f32,
        _max: f32,
        _step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        _a11y: &AccessibilityProps,
    ) -> Node {
        self.s.slider_changes.borrow_mut().push(on_change);
        self.mint("slider".into())
    }

    fn update_slider_value(&mut self, node: &Node, value: f32) {
        self.s.rec(
            "update_slider_value",
            format!("update_slider_value n{node} {value}"),
        );
    }
}

impl caps::ActivityIndicatorOps for HostMock {
    fn update_activity_indicator_color(&mut self, node: &Node, color: Option<&Color>) {
        self.s.rec("update_activity_indicator_color", format!("update_activity_indicator_color n{node} {color:?}"));
    }

    fn create_activity_indicator(
        &mut self,
        _size: primitives::activity_indicator::ActivityIndicatorSize,
        _color: Option<&Color>,
        _a11y: &AccessibilityProps,
    ) -> Node {
        self.mint("activity_indicator".into())
    }

    fn update_activity_indicator_size(
        &mut self,
        node: &Node,
        size: primitives::activity_indicator::ActivityIndicatorSize,
    ) {
        self.s.rec(
            "update_activity_indicator_size",
            format!("update_activity_indicator_size n{node} {size:?}"),
        );
    }
}

// ---------------------------------------------------------------------------
// Scroll + safe area + virtualizer
// ---------------------------------------------------------------------------

impl caps::ScrollOps for HostMock {
    fn update_scroll_end_threshold(&mut self, node: &Node, px: f32) {
        self.s.rec("update_scroll_end_threshold", format!("update_scroll_end_threshold n{node} {px}"));
    }

    fn make_scroll_view_handle(&self, node: &Node) -> primitives::scroll_view::ScrollViewHandle {
        primitives::scroll_view::ScrollViewHandle::new(
            Rc::new(ScrollHandleNode { node: *node, shared: Rc::downgrade(&self.s) }),
            &RECORDING_SCROLL_OPS,
        )
    }

    fn create_scroll_view(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        _a11y: &AccessibilityProps,
    ) -> Node {
        self.s.scroll_handlers.borrow_mut().push(on_scroll);
        let node = self.mint("scroll_view".into());
        self.s.scroll_axes.borrow_mut().insert(node, axis);
        node
    }

    fn apply_scroll_view_bounces(&mut self, node: &Node, bounces: bool) {
        self.s.rec("bounces", format!("bounces n{node} {bounces}"));
    }

    fn set_scroll_padding_top(&mut self, node: &Node, px: f32) {
        self.s.rec("set_scroll_padding_top", format!("set_scroll_padding_top n{node} {px}"));
    }

    fn apply_scroll_view_always_bounce(&mut self, node: &Node, always: bool) {
        self.s.rec("always_bounce", format!("always_bounce n{node} {always}"));
    }

    fn apply_virtualizer_safe_area_inset(&mut self, node: &Node, sides: SafeAreaSides) {
        self.s.rec(
            "virtualizer_safe_area",
            format!("virtualizer_safe_area n{node} {sides:?}"),
        );
    }

    fn observe_scroll_end(
        &mut self,
        node: &Node,
        horizontal: bool,
        threshold: f32,
        on_end: Rc<dyn Fn()>,
    ) {
        self.s.rec(
            "observe_scroll_end",
            format!("observe_scroll_end n{node} horizontal={horizontal} threshold={threshold}"),
        );
        self.s.end_observers.borrow_mut().push((*node, horizontal, threshold, on_end));
    }

    fn node_scroll(&self, node: &Node) -> (f32, f32) {
        self.s
            .scroll_offsets
            .borrow()
            .get(node)
            .copied()
            .unwrap_or((0.0, 0.0))
    }

    fn set_node_scroll(&mut self, node: &Node, x: f32, y: f32) {
        self.s
            .rec("set_node_scroll", format!("set_node_scroll n{node} {x} {y}"));
        self.s.scroll_offsets.borrow_mut().insert(*node, (x, y));
    }
}

impl caps::SafeAreaOps for HostMock {
    fn update_keyboard_avoiding(&mut self, node: &Node, avoid: runtime_shared::KeyboardAvoid) {
        self.s.rec("update_keyboard_avoiding", format!("update_keyboard_avoiding n{node} {avoid:?}"));
    }

    fn apply_safe_area_padding(&mut self, node: &Node, sides: SafeAreaSides) {
        self.s.safe_areas.borrow_mut().insert(*node, sides);
        self.s.rec_v(
            "apply_safe_area_padding",
            format!("apply_safe_area_padding n{node}"),
        );
    }

    fn mark_keyboard_avoiding(&mut self, node: &Node, avoid: runtime_shared::KeyboardAvoid) {
        self.s.rec(
            "mark_keyboard_avoiding",
            format!("mark_keyboard_avoiding n{node} {:?} animated={}", avoid.behavior, avoid.animated),
        );
    }

    // apply_scroll_view_safe_area_inset keeps the trait default (falls
    // back to apply_safe_area_padding) — the frozen fallback chain the
    // conformance battery pins.
}

impl caps::GridOps for HostMock {
    fn make_virtual_grid_handle(&self, node: &Node) -> primitives::virtual_grid::VirtualGridHandle {
        primitives::virtual_grid::VirtualGridHandle::new(Rc::new(*node), &RECORDING_HANDLE_OPS)
    }

    fn create_virtual_grid(
        &mut self,
        callbacks: primitives::virtual_grid::GridCallbacks<Node>,
        overscan: primitives::virtual_grid::GridOverscan,
        _a11y: &AccessibilityProps,
    ) -> Node {
        // Do NOT call callbacks here: the mock is mutably borrowed
        // during create — same constraint as every real backend.
        let cols = (callbacks.col_count)();
        let rows = (callbacks.row_count)();
        self.s.virtual_grids.borrow_mut().push(callbacks);
        self.mint(format!(
            "virtual_grid cols={cols} rows={rows} overscan={overscan}"
        ))
    }

    fn set_virtual_grid_frozen(
        &mut self,
        node: &Node,
        frozen: primitives::virtual_grid::FrozenPanes,
    ) {
        let primitives::virtual_grid::FrozenPanes { top, bottom, left, right } = frozen;
        self.s.rec(
            "set_virtual_grid_frozen",
            format!("set_virtual_grid_frozen n{node} top={top} bottom={bottom} left={left} right={right}"),
        );
    }

    fn set_virtual_grid_recycling(
        &mut self,
        node: &Node,
        recycling: primitives::virtual_grid::GridRecycling,
    ) {
        self.s.virtual_grid_recycling.borrow_mut().push(recycling);
        self.s.rec("set_virtual_grid_recycling", format!("set_virtual_grid_recycling n{node}"));
    }

    fn virtual_grid_data_changed(&mut self, node: &Node) {
        self.s.rec(
            "virtual_grid_data_changed",
            format!("virtual_grid_data_changed n{node}"),
        );
    }

    fn release_virtual_grid(&mut self, node: &Node) {
        self.s.rec(
            "release_virtual_grid",
            format!("release_virtual_grid n{node}"),
        );
    }
}

impl caps::VirtualizerOps for HostMock {
    fn update_virtualizer_layout(&mut self, node: &Node, overscan: f32, layout: runtime_shared::VirtualLayout) {
        self.s.rec("update_virtualizer_layout", format!("update_virtualizer_layout n{node} overscan {overscan} {layout:?}"));
    }

    fn update_virtualizer_start_threshold(&mut self, node: &Node, px: f32) {
        self.s.rec("update_virtualizer_start_threshold", format!("update_virtualizer_start_threshold n{node} {px}"));
    }

    fn make_virtualizer_handle(&self, node: &Node) -> primitives::virtualizer::VirtualizerHandle {
        primitives::virtualizer::VirtualizerHandle::new(Rc::new(*node), &RECORDING_HANDLE_OPS)
    }

    fn create_virtualizer(
        &mut self,
        callbacks: VirtualizerCallbacks<Node>,
        overscan: f32,
        layout: primitives::virtualizer::VirtualLayout,
        _a11y: &AccessibilityProps,
    ) -> Node {
        // Do NOT call callbacks here: the mock is mutably borrowed
        // during create — same constraint as every real backend.
        self.s.virtualizers.borrow_mut().push(callbacks);
        self.mint(format!("virtualizer overscan={overscan} layout={layout:?}"))
    }

    fn configure_virtualizer_anchor(
        &mut self,
        node: &Node,
        anchor: primitives::virtualizer_anchor::VirtualizerAnchor,
    ) {
        self.s.rec(
            "virtualizer_anchor",
            format!(
                "virtualizer_anchor n{node} {:?} start={} start_threshold={} at_end={}",
                anchor.anchor,
                anchor.on_start_reached.is_some(),
                anchor.start_reached_threshold,
                anchor.on_at_end.is_some(),
            ),
        );
        self.s.virtualizer_anchors.borrow_mut().push((*node, anchor));
    }

    fn set_virtualizer_content_inset(
        &mut self,
        node: &Node,
        inset: primitives::virtualizer::ContentInset,
    ) {
        self.s.rec(
            "virtualizer_content_inset",
            format!("virtualizer_content_inset n{node} start={} end={}", inset.start, inset.end),
        );
    }

    fn virtualizer_data_changed(&mut self, node: &Node) {
        self.s.rec(
            "virtualizer_data_changed",
            format!("virtualizer_data_changed n{node}"),
        );
    }

    fn release_virtualizer(&mut self, node: &Node) {
        self.s
            .rec("release_virtualizer", format!("release_virtualizer n{node}"));
    }
}

// ---------------------------------------------------------------------------
// Graphics + portal + presence + navigator
// ---------------------------------------------------------------------------

impl caps::GraphicsOps for HostMock {
    fn create_graphics(
        &mut self,
        on_ready: OnReady,
        on_resize: OnResize,
        on_lost: OnLost,
        _a11y: &AccessibilityProps,
    ) -> Node {
        self.s.graphics.borrow_mut().push(GraphicsCapture {
            on_ready,
            on_resize,
            on_lost,
        });
        self.mint("graphics".into())
    }

    fn release_graphics(&mut self, node: &Node) {
        self.s
            .rec("release_graphics", format!("release_graphics n{node}"));
    }
}

impl caps::PortalOps for HostMock {
    fn update_portal_target(&mut self, node: &Node, target: PortalTarget) {
        self.s.rec("update_portal_target", format!("update_portal_target n{node} {}", match target { PortalTarget::Viewport(p) => format!("{p:?}"), PortalTarget::Anchor { .. } => "anchor".into(), PortalTarget::Named(_) => "named".into() }));
    }

    fn update_portal_trap_focus(&mut self, node: &Node, trap_focus: bool) {
        self.s.rec("update_portal_trap_focus", format!("update_portal_trap_focus n{node} {trap_focus}"));
    }

    fn create_portal(
        &mut self,
        target: PortalTarget,
        on_dismiss: Option<Rc<dyn Fn()>>,
        _trap_focus: bool,
        _a11y: &AccessibilityProps,
    ) -> Node {
        // Measure an anchor the way a real backend positions the portal —
        // recorded in the handle log (`take_handle_log`), not the main one.
        if let PortalTarget::Anchor { target, side, align, offset, collision_insets } = &target {
            let rect = target.rect();
            let insets = if *collision_insets == runtime_shared::EdgeInsets::ZERO {
                String::new()
            } else {
                format!(" insets {collision_insets:?}")
            };
            HANDLE_LOG.with(|l| l.borrow_mut().push(format!("anchor {side:?} {align:?} {offset} {rect:?}{insets}")));
        }
        self.s.portal_dismissals.borrow_mut().push(on_dismiss);
        self.mint("portal".into())
    }

    fn release_portal(&mut self, node: &Node) {
        self.s.rec("release_portal", format!("release_portal n{node}"));
    }

    fn set_portal_hidden(&mut self, node: &Node, hidden: bool) {
        self.s.rec(
            "set_portal_hidden",
            format!("set_portal_hidden n{node} {hidden}"),
        );
    }

    fn set_portal_on_back(&mut self, node: &Node, on_back: Rc<dyn Fn()>) {
        self.s.rec_v("set_portal_on_back", format!("set_portal_on_back n{node}"));
        self.s.portal_backs.borrow_mut().insert(*node, on_back);
    }

    /// The node a test focused in `toolkit_focus`.
    fn save_focus(&self) -> Option<Box<dyn std::any::Any>> {
        let focused = self.s.toolkit_focus.borrow().iter().find(|(_, on)| **on).map(|(n, _)| *n)?;
        self.s.rec("save_focus", format!("save_focus n{focused}"));
        Some(Box::new(focused))
    }

    /// Moves `toolkit_focus` back, unless the node (or a box around it) was
    /// released or another node has focus.
    fn restore_focus(&self, saved: Box<dyn std::any::Any>) -> bool {
        let Ok(node) = saved.downcast::<Node>() else { return false };
        let mut at = Some(*node);
        let mut gone = false;
        while let Some(n) = at {
            gone |= self.s.released.borrow().contains(&n);
            at = self.s.parent.borrow().get(&n).copied();
        }
        let elsewhere = self.s.toolkit_focus.borrow().iter().any(|(n, on)| *on && *n != *node);
        let restored = !gone && !elsewhere;
        if restored {
            self.s.toolkit_focus.borrow_mut().insert(*node, true);
        }
        self.s.rec("restore_focus", format!("restore_focus n{node} {restored}"));
        restored
    }

    /// Focus is what a test put in `toolkit_focus`: the release clears
    /// every focused node in the portal's subtree and fires its text-input
    /// focus handlers with `false`, as a toolkit's blur would. Logs
    /// `portal_focus_release n<portal> n<field>` per node released.
    fn portal_focus_release(&self, node: &Node) -> Option<Box<dyn FnOnce()>> {
        let (shared, portal) = (self.s.clone(), *node);
        Some(Box::new(move || {
            let mut subtree = vec![portal];
            let mut released = Vec::new();
            while let Some(n) = subtree.pop() {
                if shared.toolkit_focus.borrow().get(&n) == Some(&true) {
                    released.push(n);
                }
                subtree.extend(shared.children.borrow().get(&n).into_iter().flatten().copied());
            }
            for field in released {
                shared.toolkit_focus.borrow_mut().insert(field, false);
                shared.rec(
                    "portal_focus_release",
                    format!("portal_focus_release n{portal} n{field}"),
                );
                let handlers: Vec<_> = shared
                    .focus_handlers
                    .borrow()
                    .iter()
                    .filter(|(n, _)| *n == field)
                    .map(|(_, h)| h.clone())
                    .collect();
                for handler in handlers {
                    handler(false);
                }
            }
        }))
    }
}

impl caps::PresenceOps for HostMock {
    fn create_presence_placeholder(&mut self, _a11y: &AccessibilityProps) -> Node {
        self.mint("presence_placeholder".into())
    }

    fn apply_presence(
        &mut self,
        node: &Node,
        state: PresenceState,
        transition: Option<(u32, Easing)>,
    ) {
        let t = match transition {
            Some((ms, _)) => format!("{ms}ms"),
            None => "snap".to_string(),
        };
        self.s.rec(
            "apply_presence",
            format!("apply_presence n{node} {} {t}", presence_digest(&state)),
        );
    }
}

impl caps::NavigatorOps for HostMock {
    fn release_navigator(&mut self, node: &Node) {
        self.s
            .rec("release_navigator", format!("release_navigator n{node}"));
    }

    fn apply_navigator_slot_style(&mut self, node: &Node, slot: &'static str, _style: &Rc<StyleRules>) {
        self.s.rec_v(
            "apply_navigator_slot_style",
            format!("apply_navigator_slot_style n{node} {slot}"),
        );
    }

    fn navigator_attach_initial(
        &mut self,
        navigator: &Node,
        screen: Node,
        _scope_id: u64,
        _options: Box<dyn Any>,
    ) {
        self.s.rec_v(
            "navigator_attach_initial",
            format!("navigator_attach_initial n{navigator} <- n{screen}"),
        );
        self.link(*navigator, screen, None);
    }
}

// ---------------------------------------------------------------------------
// External + document
// ---------------------------------------------------------------------------

impl caps::ExternalOps for HostMock {
    fn create_external(
        &mut self,
        _type_id: TypeId,
        type_name: &'static str,
        _payload: &Rc<dyn Any>,
        _a11y: &AccessibilityProps,
    ) -> Node {
        self.mint(format!("external {type_name}"))
    }

    fn release_external(&mut self, node: &Node) {
        self.s
            .rec("release_external", format!("release_external n{node}"));
    }
}

impl caps::DocumentOps for HostMock {
    fn create_element(&mut self, tag: &str) -> Node {
        self.mint(format!("element {tag:?}"))
    }

    fn attach_html_id(&self, node: &Node, id: &str) {
        self.s
            .rec_v("attach_html_id", format!("attach_html_id n{node} {id}"));
    }

    fn attach_html_class(&self, node: &Node, class: &str) {
        self.s
            .rec("attach_html_class", format!("attach_html_class n{node} {class}"));
    }

    fn attach_html_style(&self, node: &Node, prop: &str, value: &str) {
        self.s.rec_v(
            "attach_html_style",
            format!("attach_html_style n{node} {prop}={value}"),
        );
    }

    fn attach_html_attribute(&self, node: &Node, name: &str, value: &str) {
        self.s.rec_v(
            "attach_html_attribute",
            format!("attach_html_attribute n{node} {name}={value}"),
        );
    }

    fn register_raw_css(&mut self, css: &str) {
        self.s
            .rec_v("register_raw_css", format!("register_raw_css {} bytes", css.len()));
    }
}

// ---------------------------------------------------------------------------
// Style + assets
// ---------------------------------------------------------------------------

impl caps::StyleOps for HostMock {
    fn apply_style(&mut self, node: &Node, style: &Rc<StyleRules>) {
        let line = match &*self.s.style_line.borrow() {
            Some(f) => f(*node, style),
            None => format!("apply_style n{node} width={}", width_of(style)),
        };
        self.s.rec("apply_style", line);
    }

    fn mint_style_class(&mut self, style: &Rc<StyleRules>) -> Option<String> {
        let hook = self.s.mint_class.borrow().clone();
        hook.and_then(|f| f(style))
    }

    fn mark_container(&mut self, node: &Node) {
        self.s.rec("mark_container", format!("mark_container n{node}"));
    }

    fn handles_states_natively(&self) -> bool {
        self.s.handles_states_natively.get()
    }

    fn register_stylesheet(&mut self, rules: &[Rc<StyleRules>]) {
        self.s.rec(
            "register_stylesheet",
            format!("register_stylesheet rules={}", rules.len()),
        );
    }

    fn unregister_stylesheet(&mut self, rules: &[Rc<StyleRules>]) {
        self.s.rec(
            "unregister_stylesheet",
            format!("unregister_stylesheet rules={}", rules.len()),
        );
    }

    fn install_tokens(&mut self, tokens: &[TokenEntry]) {
        let names: Vec<&str> = tokens.iter().map(|t| t.name).collect();
        self.s.rec("install_tokens", format!("install_tokens {names:?}"));
    }

    fn update_tokens(&mut self, tokens: &[TokenEntry]) {
        let names: Vec<&str> = tokens.iter().map(|t| t.name).collect();
        self.s.rec("update_tokens", format!("update_tokens {names:?}"));
    }

    fn install_theme_palettes(&mut self, palettes: &[runtime_shared::ThemePalette]) {
        let described: Vec<String> = palettes
            .iter()
            .map(|p| format!("{}({:?})={}", p.name, p.scheme, p.tokens.len()))
            .collect();
        self.s
            .rec_v("install_theme_palettes", format!("install_theme_palettes {described:?}"));
    }

    fn on_node_unstyled(&mut self, node: &Node) {
        self.s
            .rec("on_node_unstyled", format!("on_node_unstyled n{node}"));
    }

    fn attach_states(&mut self, node: &Node, setter: Rc<dyn Fn(StateBits, bool)>) {
        self.s.state_setters.borrow_mut().push(setter);
        self.s.rec("attach_states", format!("attach_states n{node}"));
    }

    fn set_disabled(&mut self, node: &Node, disabled: bool) {
        self.s
            .rec("set_disabled", format!("set_disabled n{node} {disabled}"));
    }

    fn supports_preminted_styles(&self) -> bool {
        self.s.preminted.get()
    }

    fn keeps_own_text_defaults(&self) -> bool {
        self.s.keeps_own_text_defaults.get()
    }

    fn apply_default_text_font(&mut self, font: Option<&runtime_shared::FontFamily>) {
        self.s.rec_v(
            "apply_default_text_font",
            format!("apply_default_text_font {}", if font.is_some() { "some" } else { "none" }),
        );
    }
}

impl caps::AssetOps for HostMock {
    fn register_asset(&mut self, id: AssetId, kind: AssetTag, _source: &AssetSource) {
        self.s
            .rec_v("register_asset", format!("register_asset {id:?} {kind:?}"));
    }

    fn unregister_asset(&mut self, id: AssetId, kind: AssetTag) {
        self.s
            .rec_v("unregister_asset", format!("unregister_asset {id:?} {kind:?}"));
    }

    fn register_typeface(
        &mut self,
        id: TypefaceId,
        family_name: &str,
        _faces: &[TypefaceFace],
        _fallback: SystemFallback,
    ) {
        self.s.rec_v(
            "register_typeface",
            format!("register_typeface {id:?} {family_name}"),
        );
    }

    fn unregister_typeface(&mut self, id: TypefaceId) {
        self.s
            .rec_v("unregister_typeface", format!("unregister_typeface {id:?}"));
    }
}

// ---------------------------------------------------------------------------
// A11y + animation + introspection
// ---------------------------------------------------------------------------

impl caps::A11yOps for HostMock {
    fn update_accessibility(
        &mut self,
        node: &Node,
        a11y: &AccessibilityProps,
        inferred_role: Option<Role>,
    ) {
        self.s.a11y.borrow_mut().insert(*node, (a11y.clone(), inferred_role));
        self.s.a11y_updates.set(self.s.a11y_updates.get() + 1);
        self.s
            .rec_v("update_accessibility", format!("update_accessibility n{node}"));
    }

    fn announce_for_accessibility(&mut self, msg: &str, priority: LiveRegionPriority) {
        self.s.rec_v(
            "announce_for_accessibility",
            format!("announce_for_accessibility {msg:?} {priority:?}"),
        );
    }
}

impl caps::AnimationOps for HostMock {
    fn set_animated_f32(&mut self, node: &Node, prop: AnimProp, value: f32) {
        self.s.rec_v(
            "set_animated_f32",
            format!("set_animated_f32 n{node} {prop:?} {value}"),
        );
    }

    fn set_animated_color(&mut self, node: &Node, prop: AnimProp, value: [f32; 4]) {
        self.s.rec_v(
            "set_animated_color",
            format!("set_animated_color n{node} {prop:?} {value:?}"),
        );
    }
}

impl caps::IntrospectionOps for HostMock {
    fn style_transition_active(&self, node: &Self::Node) -> bool {
        self.s.style_transitions.borrow().contains(node)
    }

    fn supports_native_introspection(&self) -> bool {
        self.s.native_readback.get()
    }

    fn introspect_native(&self, node: &Node) -> Option<runtime_shared::introspect::NativeNode> {
        self.s.native_trees.borrow().get(node).cloned()
    }

    fn is_shown(&self, node: &Node) -> Option<bool> {
        let (hidden, parent) = (self.s.hidden.borrow(), self.s.parent.borrow());
        let mut cur = Some(*node);
        while let Some(n) = cur {
            if hidden.contains(&n) {
                return Some(false);
            }
            cur = parent.get(&n).copied();
        }
        Some(true)
    }

    fn content_clip(&self, node: &Node) -> Option<caps::ContentClip> {
        self.s.clips.borrow().get(node).copied()
    }

    fn scroll_port(&self, node: &Node, target: caps::ScrollTarget) -> Option<caps::ScrollPort> {
        match target {
            caps::ScrollTarget::Node => self.s.scroll_ports.borrow().get(node).copied(),
            caps::ScrollTarget::Host => *self.s.host_scroll.borrow(),
        }
    }

    fn set_scroll_offset(
        &self,
        node: &Node,
        target: caps::ScrollTarget,
        x: f32,
        y: f32,
    ) -> Option<caps::NativeInjection> {
        self.scroll_port(node, target)?;
        let (s, node) = (self.s.clone(), *node);
        Some(Box::new(move || {
            let (x, y, at) = match target {
                caps::ScrollTarget::Node => {
                    let mut ports = s.scroll_ports.borrow_mut();
                    let p = ports.get_mut(&node).ok_or("not a scroller")?;
                    (p.x, p.y) = (x.clamp(0.0, p.max_x), y.clamp(0.0, p.max_y));
                    (p.x, p.y, format!("n{node}"))
                }
                caps::ScrollTarget::Host => {
                    let mut host = s.host_scroll.borrow_mut();
                    let p = host.as_mut().ok_or("no host scroller")?;
                    (p.x, p.y) = (x.clamp(0.0, p.max_x), y.clamp(0.0, p.max_y));
                    (p.x, p.y, "host".to_string())
                }
            };
            HANDLE_LOG.with(|l| l.borrow_mut().push(format!("set_scroll_offset {x} {y} {at}")));
            Ok(())
        }))
    }

    fn keyboard_kind(&self, node: &Node) -> Option<runtime_shared::primitives::text_input::KeyboardKind> {
        self.s.keyboard_kinds.borrow().get(node).copied()
    }

    fn computed_style(&self, node: &Node) -> Option<caps::ResolvedStyle> {
        self.s.computed_styles.borrow().get(node).cloned()
    }

    fn is_focused(&self, node: &Node) -> Option<bool> {
        self.s.toolkit_focus.borrow().get(node).copied()
    }

    fn frame(&self, node: &Node) -> Option<ViewportRect> {
        self.s.frames.borrow().get(node).copied()
    }

    fn absolute_frame(&self, node: &Node) -> Option<ViewportRect> {
        self.s.frames.borrow().get(node).copied()
    }

    fn device_frame(&self, node: &Node) -> Option<ViewportRect> {
        self.s.frames.borrow().get(node).copied()
    }

    fn supports_screenshot(&self) -> bool {
        self.s.screenshot.get()
    }

    fn hit_contains(&self, node: &Node, x: f32, y: f32) -> Option<bool> {
        let r = self.s.frames.borrow().get(node).copied()?;
        let inside = x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
        Some(inside && !self.s.covered.borrow().contains(node))
    }

    fn native_pointer(&self, _node: &Node, steps: &[caps::PointerStep]) -> Option<caps::NativeInjection> {
        let deliver = self.s.native_input.borrow().clone()?;
        let steps = steps.to_vec();
        Some(Box::new(move || deliver(&steps)))
    }

    fn native_key(&self, _node: &Node, press: &caps::KeyPress) -> Option<caps::NativeInjection> {
        let deliver = self.s.native_keys.borrow().clone()?;
        let press = press.clone();
        Some(Box::new(move || deliver(&press)))
    }

    fn move_focus(&self, node: &Node, forward: bool) -> Option<caps::NativeInjection> {
        let traverse = self.s.focus_traversal.borrow().clone()?;
        let node = *node;
        Some(Box::new(move || traverse(node, forward)))
    }

    fn shortcut_modifier_is_meta(&self) -> bool {
        self.s.shortcut_is_meta.get()
    }
}

// ---------------------------------------------------------------------------
// Batch + wire bindings
// ---------------------------------------------------------------------------

impl caps::BatchOps for HostMock {
    fn supports_batched_repeat(&self) -> bool {
        self.s.batched_repeat.get()
    }

    fn execute_batch(&mut self, batch: BackendBatch) -> Vec<Node> {
        let mut digest: Vec<String> = Vec::new();
        for op in &batch.ops {
            match op {
                BatchOp::CreateView { local_id } => digest.push(format!("cv#{local_id}")),
                BatchOp::CreateText { local_id, content } => {
                    digest.push(format!("ct#{local_id}{content:?}"))
                }
                BatchOp::ApplyStyleStatic { node, class_name, .. } => {
                    digest.push(format!("style#{node}={class_name}"))
                }
                BatchOp::Insert { parent, child } => digest.push(format!("ins#{parent}<-#{child}")),
            }
        }
        let mut nodes: Vec<Node> = Vec::with_capacity(batch.node_count as usize);
        for _ in 0..batch.node_count {
            nodes.push(self.mint_silent("batched"));
        }
        self.s.rec(
            "execute_batch",
            format!(
                "execute_batch nodes={} ops=[{}]",
                batch.node_count,
                digest.join(" ")
            ),
        );
        nodes
    }

    // execute_batch_with_attach keeps the trait default (execute_batch
    // then Host::insert_many) — the frozen attach sequence.
}

impl caps::WireBindingOps for HostMock {
    fn note_text_binding(&mut self, node: &Node, _signal_ids: &[u64], method: &'static str) {
        self.s
            .rec_v("note_text_binding", format!("note_text_binding n{node} {method}"));
    }

    fn note_signal_initial(&mut self, signal_id: u64, _value: &runtime_shared::__serde_json::Value) {
        self.s
            .rec_v("note_signal_initial", format!("note_signal_initial {signal_id}"));
    }

    fn begin_slot_capture(&mut self) {
        self.s
            .rec_v("begin_slot_capture", "begin_slot_capture".to_string());
    }

    fn end_slot_capture(&mut self, slot_root: &Node) {
        self.s
            .rec_v("end_slot_capture", format!("end_slot_capture n{slot_root}"));
    }
}

// ===========================================================================
// Harness
// ===========================================================================

/// The standard test harness: a fresh [`World`], the recording
/// [`HostMock`] behind `Rc<RefCell<…>>`, and a [`Registry`] with the
/// vocabulary built-ins registered. Mirrors the shape every historical
/// Mini harness had, so suites keep their idioms
/// (`h.world.enter(|| realize(&h.backend, &h.registry, el))`,
/// `h.take_log()`, `h.world.flush()`).
pub struct Harness {
    pub world: World,
    pub backend: Rc<RefCell<HostMock>>,
    pub registry: Rc<Registry<HostMock>>,
    /// Shared recorder: op log, captures, flags (see [`Shared`]).
    pub shared: Rc<Shared>,
}

impl Default for Harness {
    fn default() -> Self {
        Self::new()
    }
}

impl Harness {
    /// Harness with the vocabulary built-ins only.
    pub fn new() -> Harness {
        Self::with_registry(|_| {})
    }

    /// Harness with the built-ins PLUS extra handler registrations (the
    /// SDK boot-registration seam — pass e.g. `codeblock::register`).
    pub fn with_registry(extra: impl FnOnce(&mut Registry<HostMock>)) -> Harness {
        let shared: Rc<Shared> = Rc::new(Shared::default());
        // Node ids restart with every harness; a rect placed by an earlier
        // one on this thread must not land on this one's nodes.
        HANDLE_RECTS.with(|r| r.borrow_mut().clear());
        let backend = Rc::new(RefCell::new(HostMock::new(shared.clone())));
        let mut registry = Registry::new();
        register_builtins(&mut registry);
        extra(&mut registry);
        Harness {
            world: World::new(),
            backend,
            registry: Rc::new(registry),
            shared,
        }
    }

    /// Realize `element` inside the harness world.
    pub fn mount(&self, element: Element) -> Realized<Node> {
        self.world
            .enter(|| realize(&self.backend, &self.registry, element))
    }

    /// Commit staged writes (world flush).
    pub fn flush(&self) {
        self.world.flush();
    }

    /// Stand in for the backend's deferred layout pass: record
    /// `layout_pass` in the handle log, then run what
    /// `LifecycleOps::after_next_layout_pass` queued for after it.
    pub fn run_layout_pass(&self) {
        HANDLE_LOG.with(|l| l.borrow_mut().push("layout_pass".to_string()));
        self.world.enter(runtime_shared::after_layout::run_queued);
    }

    /// Drain the op log.
    pub fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut *self.shared.log.borrow_mut())
    }

    /// The accessibility bag a pressable holds, by its a11y label: what
    /// `create_pressable` got, or the latest `update_accessibility`.
    pub fn a11y_by_label(&self, label: &str) -> Option<AccessibilityProps> {
        self.shared
            .a11y
            .borrow()
            .values()
            .find(|(props, _)| props.label.as_deref() == Some(label))
            .map(|(props, _)| props.clone())
    }

    /// How many `update_accessibility` calls reached the mock.
    pub fn a11y_update_count(&self) -> usize {
        self.shared.a11y_updates.get()
    }

    /// Copy the op log without draining.
    pub fn ops(&self) -> Vec<String> {
        self.shared.log.borrow().clone()
    }

    /// Clear the op log.
    pub fn clear_ops(&self) {
        self.shared.log.borrow_mut().clear();
    }

    /// Record EVERY capability call, not just the core tier.
    pub fn record_all(&self) {
        self.shared.verbose.set(true);
    }

    /// Mute op families by name (never recorded), e.g.
    /// `h.mute(&["mark_container"])`.
    pub fn mute(&self, names: &[&'static str]) {
        self.shared.muted.borrow_mut().extend(names.iter().copied());
    }

    /// Behave as a native host for a style-less `text`: the vocabulary
    /// applies the theme's colour and font to it. Call before mounting.
    pub fn theme_unstyled_text(&self) {
        self.shared.keeps_own_text_defaults.set(false);
    }

    /// Install a full-line `apply_style` formatter (`|node, rules| …`).
    pub fn set_style_line(&self, f: impl Fn(Node, &StyleRules) -> String + 'static) {
        *self.shared.style_line.borrow_mut() = Some(Rc::new(f));
    }

    /// Install a `mint_style_class` hook (batched-Repeat class model).
    pub fn set_mint_class(&self, f: impl Fn(&StyleRules) -> Option<String> + 'static) {
        *self.shared.mint_class.borrow_mut() = Some(Rc::new(f));
    }

    // --- capture accessors (creation order) ---

    pub fn state_setter(&self, i: usize) -> Rc<dyn Fn(StateBits, bool)> {
        self.shared.state_setters.borrow()[i].clone()
    }

    /// Drop every handler this mock kept so tests could fire it. A real
    /// backend drops a node's handlers when it unmounts; the mock keeps
    /// them, which makes them owners of whatever they capture. Leak checks
    /// call this after unmounting.
    pub fn forget_handlers(&self) {
        drop(std::mem::take(&mut *self.shared.state_setters.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.press_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.button_presses.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.press_by_node.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.slider_changes.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.toggle_changes.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.text_input_changes.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.blur_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.key_down_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.link_activations.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.scroll_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.end_observers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.virtualizers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.virtualizer_anchors.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.virtual_grids.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.virtual_grid_recycling.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.graphics.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.portal_dismissals.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.portal_backs.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.file_drop_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.touch_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.touch_router.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.hover_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.focus_within_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.view_key_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.view_text_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.own_focus_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.wheel_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.image_load_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.image_error_handlers.borrow_mut()));
        drop(std::mem::take(&mut *self.shared.focus_handlers.borrow_mut()));
        // The per-node maps the handle and paste helpers read are
        // thread-local (a handle reaches the mock with only its node), so
        // they outlive this harness. Drop this harness's nodes from them:
        // a text area's model holds its `on_change`, and a remote tree's
        // callback held there keeps the whole bundle connection alive.
        let nodes: Vec<Node> = self.shared.kinds.borrow().keys().copied().collect();
        let dropped_areas: Vec<TextAreaModel> =
            TEXT_AREAS.with(|m| { let mut m = m.borrow_mut(); nodes.iter().filter_map(|n| m.remove(n)).collect() });
        let dropped_pastes: Vec<runtime_shared::PasteHandler> =
            PASTE_HANDLERS.with(|m| { let mut m = m.borrow_mut(); nodes.iter().filter_map(|n| m.remove(n)).collect() });
        // Dropped outside the map borrows: a handler's captures may run
        // drop code that reaches the mock again.
        drop(dropped_areas);
        drop(dropped_pastes);
    }

    /// Deliver one phase of a single-finger touch that landed on `hit`, the
    /// way every backend dispatches `on_touch`: a `Began` walks from `hit`
    /// up through its ancestors, deepest first, until a handler consumes it;
    /// observers below the owner hear every later event first and may take
    /// the touch over (see `runtime_shared::touch::router`). A button,
    /// pressable, link or toggle on the way swallows the press, as on every
    /// real backend, so handlers above it never hear it. Every handler gets
    /// the same point; the mock has no per-node origin.
    pub fn touch(&self, hit: Node, phase: TouchPhase, at: TouchPoint, t_ms: u64) {
        let id = TouchId(1);
        let event = TouchEvent {
            id,
            phase,
            position: at,
            window_position: at,
            timestamp_ns: t_ms * 1_000_000,
            force: None,
        };
        let shared = self.shared.clone();
        let deliver = move |node: Node, phase: TouchPhase| -> TouchResponse {
            if shared.press_by_node.borrow().contains_key(&node) {
                return TouchResponse::CONSUMED;
            }
            let handler = shared
                .touch_handlers
                .borrow()
                .iter()
                .find(|(n, _)| *n == node)
                .map(|(_, h)| h.clone());
            match handler {
                Some(h) => h(&TouchEvent { phase, ..event }),
                None => TouchResponse::IGNORED,
            }
        };
        if phase == TouchPhase::Began {
            let mut chain = Vec::new();
            let mut cur = Some(hit);
            while let Some(node) = cur {
                let swallows = self.shared.press_by_node.borrow().contains_key(&node);
                let listens = self.shared.touch_handlers.borrow().iter().any(|(n, _)| *n == node);
                if swallows || listens {
                    chain.push(node);
                }
                if swallows {
                    break;
                }
                cur = self.shared.parent.borrow().get(&node).copied();
            }
            let mut router = std::mem::take(&mut *self.shared.touch_router.borrow_mut());
            router.begin(id, chain, |n| deliver(*n, TouchPhase::Began));
            *self.shared.touch_router.borrow_mut() = router;
        } else {
            let mut router = std::mem::take(&mut *self.shared.touch_router.borrow_mut());
            router.route(id, phase, |n, p| deliver(*n, p));
            *self.shared.touch_router.borrow_mut() = router;
        }
        self.flush();
    }

    /// A short press at `hit`: `Began`, then `Ended` 100 ms later.
    pub fn tap_at(&self, hit: Node) {
        let at = TouchPoint::new(4.0, 4.0);
        self.touch(hit, TouchPhase::Began, at, 0);
        self.touch(hit, TouchPhase::Ended, at, 100);
    }

    pub fn press_handler(&self, i: usize) -> Rc<dyn Fn()> {
        self.shared.press_handlers.borrow()[i].clone()
    }

    /// Activate the link run with `target` on styled-text node `node`, as
    /// a host does on a click or tap of the run. Panics when the node got
    /// no link handler or has no live run linking to `target` — a host
    /// can only activate a link it is rendering.
    pub fn activate_text_link(&self, node: Node, target: &str) {
        let has_run = self
            .shared
            .live_runs
            .borrow()
            .get(&node)
            .is_some_and(|runs| runs.iter().any(|r| r.link.as_deref() == Some(target)));
        assert!(has_run, "n{node} renders no link run to {target:?}");
        let handler = self
            .shared
            .text_link_handlers
            .borrow()
            .get(&node)
            .cloned()
            .unwrap_or_else(|| panic!("n{node} got no set_text_link_handler"));
        handler(target);
        self.flush();
    }

    pub fn link_activation(&self, i: usize) -> Rc<dyn Fn()> {
        self.shared.link_activations.borrow()[i].clone()
    }

    pub fn slider_change(&self, i: usize) -> Rc<dyn Fn(f32)> {
        self.shared.slider_changes.borrow()[i].clone()
    }

    pub fn toggle_change(&self, i: usize) -> Rc<dyn Fn(bool)> {
        self.shared.toggle_changes.borrow()[i].clone()
    }

    pub fn text_input_change(&self, i: usize) -> Rc<dyn Fn(String)> {
        self.shared.text_input_changes.borrow()[i].clone()
    }

    /// The i-th focus handler `set_text_input_focus_handler` received, as
    /// the backend holds it — call it with `true` / `false` the way a
    /// focus or blur event would.
    pub fn text_input_focus_handler(&self, i: usize) -> Rc<dyn Fn(bool)> {
        self.shared.focus_handlers.borrow()[i].1.clone()
    }

    /// The i-th handler `InputOps::install_focus_handler` received (a
    /// `view` / `pressable` `on_focus`), with its node, as the backend
    /// holds it — call it the way a platform focus-in / focus-out would.
    pub fn focus_within_handler(&self, i: usize) -> (Node, runtime_shared::FocusWithinHandler) {
        let h = self.shared.focus_within_handlers.borrow();
        (h[i].0, h[i].1.clone())
    }

    /// The i-th focusable view's key handlers (`InputOps::install_key_handlers`),
    /// as the backend holds them.
    pub fn view_key_handlers(&self, i: usize) -> ViewKeyHandlers {
        self.shared.view_key_handlers.borrow()[i].clone()
    }

    /// The i-th focusable view's `on_text` (`InputOps::install_text_handler`).
    pub fn view_text_handler(&self, i: usize) -> (Node, runtime_shared::TextHandler) {
        let h = self.shared.view_text_handlers.borrow();
        (h[i].0, h[i].1.clone())
    }

    /// The i-th focusable view's own-focus handler
    /// (`InputOps::install_own_focus_handler`): call it the way the
    /// platform's focus-in / focus-out on the view itself would.
    pub fn own_focus_handler(&self, i: usize) -> (Node, runtime_shared::FocusWithinHandler) {
        let h = self.shared.own_focus_handlers.borrow();
        (h[i].0, h[i].1.clone())
    }

    /// The `on_blur` handler the i-th `create_text_input` received, or
    /// `None` when the author declared none (index-aligned with
    /// [`Harness::text_input_change`]; `create_text_area` pushes `None`).
    /// Calling it returns the author's
    /// [`BlurOutcome`](runtime_shared::primitives::text_input::BlurOutcome)
    /// — the cancelable-blur contract every platform veto mechanism
    /// consults.
    pub fn blur_handler(&self, i: usize) -> Option<primitives::text_input::BlurHandler> {
        self.shared.blur_handlers.borrow().get(i).cloned().flatten()
    }

    /// The `on_scroll` handler the i-th `create_scroll_view` received
    /// (`None` when the author declared none) — firing it is how a test
    /// reproduces a platform scroll report.
    pub fn scroll_handler(&self, i: usize) -> Option<Rc<dyn Fn(f32, f32)>> {
        self.shared.scroll_handlers.borrow().get(i).cloned().flatten()
    }

    /// How many scroll views were created (so "absence" is assertable
    /// separately from "index out of range").
    pub fn scroll_view_count(&self) -> usize {
        self.shared.scroll_handlers.borrow().len()
    }

    /// The file-drop handler installed on the i-th
    /// `install_file_drop_handler` call, with its target node.
    pub fn file_drop_handler(&self, i: usize) -> Option<(Node, FileDropHandler)> {
        self.shared
            .file_drop_handlers
            .borrow()
            .get(i)
            .map(|(n, h)| (*n, h.clone()))
    }

    /// The `on_key_down` handler the i-th text input / text area received
    /// (`None` when absent) — the `KeyOutcome::PreventDefault`
    /// propagation contract.
    pub fn key_down_handler(&self, i: usize) -> Option<primitives::key::KeyDownHandler> {
        self.shared
            .key_down_handlers
            .borrow()
            .get(i)
            .cloned()
            .flatten()
    }

    /// Shallow clone (all fields `Rc` + one bool) of a captured
    /// `virtual_grid` callback bundle — clone-by-field, same reason
    /// as [`Harness::virtualizer`] (the bundle isn't `Clone` because
    /// its `N` needn't be).
    pub fn virtual_grid(&self, i: usize) -> primitives::virtual_grid::GridCallbacks<Node> {
        let cbs = self.shared.virtual_grids.borrow();
        let v = &cbs[i];
        primitives::virtual_grid::GridCallbacks {
            col_count: v.col_count.clone(),
            row_count: v.row_count.clone(),
            col_width: v.col_width.clone(),
            row_height: v.row_height.clone(),
            cell_key: v.cell_key.clone(),
            mount_cell: v.mount_cell.clone(),
            release_cell: v.release_cell.clone(),
            on_scroll: v.on_scroll.clone(),
        }
    }

    /// virtualizer callback bundle.
    pub fn virtualizer(&self, i: usize) -> VirtualizerCallbacks<Node> {
        let cbs = self.shared.virtualizers.borrow();
        let v = &cbs[i];
        VirtualizerCallbacks {
            item_count: v.item_count.clone(),
            item_key: v.item_key.clone(),
            item_size: v.item_size.clone(),
            measure_sizes: v.measure_sizes,
            mount_item: v.mount_item.clone(),
            release_item: v.release_item.clone(),
            set_measured_size: v.set_measured_size.clone(),
            on_scroll: v.on_scroll.clone(),
            item_changed: v.item_changed.clone(),
        }
    }

    /// Put `node` at `rect` on screen: what a `ViewHandle` /
    /// `PressableHandle` bound to it reports from `rect()`, `frame()` and
    /// `absolute_frame()`. An unplaced node reports the zero rect / `None`
    /// (an unmounted handle).
    pub fn place(&self, node: Node, rect: ViewportRect) {
        HANDLE_RECTS.with(|r| r.borrow_mut().insert(node, rect));
    }

    // --- node-tree snapshot helpers ---

    /// The minted kind/description of `node` (`"view"`, `"text \"hi\""`).
    pub fn kind_of(&self, node: Node) -> Option<String> {
        self.shared.kinds.borrow().get(&node).cloned()
    }

    /// Current children of `node`, in order.
    pub fn children_of(&self, node: Node) -> Vec<Node> {
        self.shared
            .children
            .borrow()
            .get(&node)
            .cloned()
            .unwrap_or_default()
    }

    /// Indented tree snapshot rooted at `node` (`"n0 view\n  n1 text …"`).
    /// The LIVE tree: what the backend would actually be showing.
    ///
    /// [`Harness::tree`] prints the kind a node was CREATED with and
    /// includes nodes that have been released, because that is what
    /// every frozen golden in the repo pins and re-baselining them would
    /// throw away their whole point. This projection is the other
    /// question — "what is on screen" — and it is what the overlay's
    /// live path is asserted against, since a live patch changes exactly
    /// the two things `tree` cannot see: a node's current text, and
    /// whether a node is still there.
    pub fn live_tree(&self, node: Node) -> String {
        fn walk(h: &Harness, node: Node, depth: usize, out: &mut String) {
            let kind = match h.shared.live_text.borrow().get(&node) {
                Some(text) => format!("text {text:?}"),
                None => h.kind_of(node).unwrap_or_else(|| "?".into()),
            };
            out.push_str(&format!("{}n{node} {kind}\n", "  ".repeat(depth)));
            for child in h.children_of(node) {
                walk(h, child, depth + 1, out);
            }
        }
        let mut out = String::new();
        walk(self, node, 0, &mut out);
        out.trim_end().to_string()
    }

    /// Press what the screen shows as `label` — the first live text (or
    /// button) whose content starts with it, in tree order — through the
    /// nearest pressable or button at or above it, as a tap on it would.
    /// Panics with the live tree when nothing shown matches. The caller
    /// flushes.
    pub fn press_labelled(&self, label: &str) {
        (self.pressable_labelled(label))();
    }

    /// The press [`press_labelled`](Self::press_labelled) fires, without
    /// firing it — for a caller that presses it many times (a benchmark).
    pub fn pressable_labelled(&self, label: &str) -> Rc<dyn Fn()> {
        fn walk(h: &Harness, node: Node, out: &mut Vec<Node>) {
            out.push(node);
            for child in h.children_of(node) {
                walk(h, child, out);
            }
        }
        let mut live = Vec::new();
        for root in self.live_roots() {
            walk(self, root, &mut live);
        }
        // A kind is `text "…"` / `button "…"` (the content `{:?}`-quoted):
        // compare against the label quoted the same way, minus its closing
        // quote, so it matches as a prefix.
        let quoted = format!("{label:?}");
        let quoted = &quoted[..quoted.len() - 1];
        let shows = |node: Node| match self.shared.live_text.borrow().get(&node) {
            Some(text) => text.starts_with(label),
            None => self.kind_of(node).is_some_and(|k| {
                k.strip_prefix("text ").or_else(|| k.strip_prefix("button ")).is_some_and(|q| q.starts_with(quoted))
            }),
        };
        let press = live.iter().copied().filter(|n| shows(*n)).find_map(|mut node| loop {
            if let Some(press) = self.shared.press_by_node.borrow().get(&node).cloned() {
                break Some(press);
            }
            match self.shared.parent.borrow().get(&node).copied() {
                Some(parent) => node = parent,
                None => break None,
            }
        });
        let Some(press) = press else {
            let screen: Vec<String> = self.live_roots().into_iter().map(|r| self.live_tree(r)).collect();
            panic!("nothing pressable shows {label:?}:\n{}", screen.join("\n"));
        };
        press
    }

    /// Every root of the LIVE tree: a node with no parent that has not
    /// been released. See [`Harness::live_tree`].
    pub fn live_roots(&self) -> Vec<Node> {
        let kinds = self.shared.kinds.borrow();
        let parents = self.shared.parent.borrow();
        let released = self.shared.released.borrow();
        let mut roots: Vec<Node> = kinds
            .keys()
            .copied()
            .filter(|n| !parents.contains_key(n) && !released.contains(n))
            .collect();
        roots.sort_unstable();
        roots
    }

    pub fn tree(&self, node: Node) -> String {
        fn walk(h: &Harness, node: Node, depth: usize, out: &mut String) {
            let kind = h.kind_of(node).unwrap_or_else(|| "?".into());
            out.push_str(&format!("{}n{node} {kind}\n", "  ".repeat(depth)));
            for child in h.children_of(node) {
                walk(h, child, depth + 1, out);
            }
        }
        let mut out = String::new();
        walk(self, node, 0, &mut out);
        out.trim_end().to_string()
    }
}

/// Shorthand for [`Harness::new`], mirroring the historical per-suite
/// `harness()` free function.
pub fn harness() -> Harness {
    Harness::new()
}

// Compile-time proof: HostMock satisfies the whole capability surface
// natively (the claim the per-caps conformance battery run-proves).
const _: () = {
    const fn assert_all_caps<T: runtime_vocabulary::AllCaps>() {}
    assert_all_caps::<HostMock>()
};

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_vocabulary::builders::{text_area, text_input};

    /// Regression: `forget_handlers` left each text area's model (which
    /// holds its `on_change`) and each field's `on_paste` in the mock's
    /// thread-local maps, so whatever they captured outlived the harness. A
    /// remote Textarea's `on_change` is a callback into its bundle, so the
    /// bundle's whole tree stayed alive after it unmounted (stream-spike's
    /// `idea_ui::forms`).
    #[test]
    fn regression_forget_handlers_drops_text_area_and_paste_handlers() {
        let owned = Rc::new(());
        let h = Harness::new();
        let (a, b, c) = (owned.clone(), owned.clone(), owned.clone());
        let tree = h.world.enter(|| {
            runtime_scene::component_scope(move || {
                runtime_vocabulary::builders::view()
                    .child(
                        text_area()
                            .on_change(move |_| {
                                let _ = &a;
                            })
                            .on_paste(move |_| {
                                let _ = &b;
                            })
                            .build(),
                    )
                    .child(
                        text_input()
                            .on_paste(move |_| {
                                let _ = &c;
                            })
                            .build(),
                    )
                    .build()
            })
        });
        let realized = h.mount(tree);
        h.flush();
        drop(realized);
        h.flush();
        h.forget_handlers();
        assert_eq!(Rc::strong_count(&owned), 1, "a text area's or field's handler outlived forget_handlers");
    }

    /// A portal's Back handler was kept past `forget_handlers`, so a
    /// presented screen's surface looked leaked after it unmounted.
    #[test]
    fn regression_forget_handlers_drops_portal_back_handlers() {
        use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
        let owned = Rc::new(());
        let h = Harness::new();
        let (a, b) = (owned.clone(), owned.clone());
        let tree = h.world.enter(|| {
            runtime_scene::component_scope(move || {
                runtime_vocabulary::builders::portal(PortalTarget::Viewport(ViewportPlacement::Center))
                    .on_dismiss(move || {
                        let _ = &a;
                    })
                    .on_back(move || {
                        let _ = &b;
                    })
                    .build()
            })
        });
        let realized = h.mount(tree);
        h.flush();
        assert!(!h.shared.portal_backs.borrow().is_empty(), "the mock took the handler");
        drop(realized);
        h.flush();
        h.forget_handlers();
        assert_eq!(Rc::strong_count(&owned), 1, "a portal's handler outlived forget_handlers");
    }
}
