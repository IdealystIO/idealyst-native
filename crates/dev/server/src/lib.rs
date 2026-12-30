//! Dev-side runtime for the hot-reload wire protocol.
//!
//! Provides [`WireRecordingBackend`], a recorder with `Node = NodeId`.
//! Its inherent methods each emit one [`Command`] (or a small cluster)
//! into the recorder's outbound queue, and register any closures the
//! scene hands it into a [`HandlerTable`]. The [`newcore`] module
//! implements `runtime_scene::Host` plus the `runtime_vocabulary::caps`
//! traits on it by delegating to those methods, and
//! `newcore::SceneSession` is the session mount (per-session
//! `runtime_world::World` + `register_builtins` + `realize`); with
//! `runtime-server` on, `sidecar::run_newcore` hosts `idealyst dev`
//! sessions on it.
//!
//! When the app fires an event, the dev side looks up the
//! `HandlerId` in the handler table and runs the captured closure.
//! That closure mutates signals; the session flushes, signal-driven
//! effects re-fire and call back into this same recorder, producing
//! more `Command`s; those flush back to the app.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use runtime_shared::primitives;
use runtime_shared::{
    Color, ColorScheme, StateBits, StyleRules, TextHandle, TextOps, ViewHandle, ViewOps,
};
use wire::{
    Command, EventArgs, HandlerId, NodeId, ScopeId, StyleId, WireColor,
    WireScreenOptions, WireStateBit,
};

/// The row the runtime-server host's and sidecar's dev-loop events are
/// filed under (`dev_events`): every target of a runtime-server session
/// is served by the one sidecar, so its saves are one row.
pub const EVENTS_TARGET: &str = "runtime-server";

pub mod convert_out;
// `runtime_scene::Host` + the 30 `runtime_vocabulary::caps` traits on
// `WireRecordingBackend`, delegating to the inherent op surface below,
// plus `SceneSession` (the session mount).
pub mod newcore;
// runtime-server dev-host driver. Pulled in only when the consumer activates
// the `runtime-server` feature — `host::run` and `HotPatchAdapter`
// depend on `anyhow` + `subsecond_types`, which are optional deps.
// Recorder-only consumers (tests, `examples/welcome`) don't pay
// the cost.
#[cfg(feature = "runtime-server")]
pub mod host;
mod scene_model;
// Sidecar `runtime_shared::scheduling::Scheduler` impl — installed
// once at sidecar startup so `raf_loop_scoped`, `after_ms`, etc.
// fire on the dev side. Otherwise the framework's animation clock
// gets an inert handle and any author code using raf-driven custom
// math (welcome's planets) does nothing.
pub mod scheduler;
#[cfg(feature = "runtime-server")]
pub mod crash_handler;
// Tokio-backed `AsyncExecutor` installed on each AAS session thread so
// app-initiated async work (a server-fn lowering to reqwest) runs inside
// a live Tokio reactor instead of `pollster` on a reactor-less thread.
// Sidecar-only — gated on `runtime-server` so recorder/transport
// consumers don't drag tokio.
#[cfg(feature = "runtime-server")]
pub mod async_executor;
pub mod sidecar;
// Always compiled — the test-support module is small and its only
// non-trivial cost is the `tungstenite` symbols, which the crate
// already pulls in for the production server. Keeping it
// unconditionally available means integration tests, examples, and
// downstream consumers all see the same surface without juggling a
// feature flag through cargo invocations.
pub mod test_support;
pub mod transport;
pub mod watch;

use scene_model::SceneModel;

pub use sidecar::{SessionFacts, SessionTracker, Sidecar, SidecarIn, SidecarOut, SidecarSlot};
pub use transport::{
    serve, serve_with_port_mirror, serve_with_sidecar, serve_with_sidecar_and_tracker,
    serve_with_tick, serve_with_tick_and_port, serve_with_tick_and_port_and_mode, SessionMode,
};
#[cfg(feature = "robot")]
pub use transport::serve_with_robot_bridge;
pub use watch::{spawn_change_loop, spawn_change_loop_numbered, spawn_change_loop_with, spawn_rebuild_loop, RebuildCommand, RebuildConfig};

/// The runtime-server (Application-as-a-Server) **server-side backend**:
/// an alias for [`WireRecordingBackend`]. Instead of driving native
/// widgets it records every scene operation as a wire [`wire::Command`]
/// for transport to one or more
/// [`RuntimeServerClient`](dev_client::RuntimeServerClient)s.
///
/// ```text
/// UI tree → AasBackend → Wire (Commands) → RuntimeServerClient → Platform Backend → Native
/// ```
///
/// The wire output is platform-agnostic; a `RuntimeServerClient`
/// wrapping any platform backend can replay it.
pub use crate::WireRecordingBackend as AasBackend;

/// Stores the live dev-side closures the scene has handed us. Each
/// gets a `HandlerId` minted by the recorder; events arriving back
/// from the app look up the entry and invoke the captured closure.
///
/// **Identity-keyed dedup.** Closures registered with an
/// [`runtime_shared::Identity`] reuse the same `HandlerId` across
/// hot-reload rebuilds: the table keeps `identity_to_id` populated
/// across [`Self::clear_closures`] (called from
/// `reset_log_and_scene`), so a re-register from the freshly-walked
/// tree drops back into the existing slot. This is what keeps
/// **client-side leaked callbacks valid** across server respawns —
/// without it, every hot-patch would invalidate every Toolbar
/// hamburger, Button click handler, and other primitive event ids
/// the client cached at install time.
#[derive(Default)]
pub struct HandlerTable {
    next: u64,
    closures: HashMap<HandlerId, Handler>,
    /// Identity → `HandlerId` memo. Persists across
    /// [`Self::clear_closures`] so the *fresh* render that follows a
    /// reset reuses the same id for the same logical emission site
    /// — and the leaked closure on the client (which captured the
    /// original id at first install) keeps routing to the right
    /// handler. Closure replacement happens in
    /// [`Self::register_unit_for_identity`] / friends, where the
    /// existing slot is overwritten with the freshly-walked closure
    /// (capturing the post-reset `Rc<NavigatorControl>` etc.).
    identity_to_id: HashMap<runtime_shared::Identity, HandlerId>,
    /// Ids registered since the recorder last emitted. The emit that
    /// follows a registration names the node that owns them
    /// (`RecorderState::emit_owned`), which frees them with the node.
    fresh: Vec<HandlerId>,
}

enum Handler {
    Unit(Rc<dyn Fn()>),
    Bool(Rc<dyn Fn(bool)>),
    Float(Rc<dyn Fn(f32)>),
    StringFn(Rc<dyn Fn(String)>),
    States(Rc<dyn Fn(StateBits, bool)>),
    /// A focusable view's key down (`typed_into: Some(view)`) or up.
    Key {
        f: runtime_shared::primitives::key::KeyDownHandler,
        typed_into: Option<NodeId>,
    },
    Text(runtime_shared::TextHandler),
}

impl HandlerTable {
    fn mint(&mut self) -> HandlerId {
        self.next += 1;
        HandlerId(self.next)
    }

    fn put(&mut self, id: HandlerId, handler: Handler) {
        self.closures.insert(id, handler);
        self.fresh.push(id);
    }

    /// Number of live closures (diagnostics and leak tests).
    pub fn len(&self) -> usize {
        self.closures.len()
    }

    pub fn is_empty(&self) -> bool {
        self.closures.is_empty()
    }

    pub fn register_unit(&mut self, f: Rc<dyn Fn()>) -> HandlerId {
        let id = self.mint();
        self.put(id, Handler::Unit(f));
        id
    }

    pub fn register_bool(&mut self, f: Rc<dyn Fn(bool)>) -> HandlerId {
        let id = self.mint();
        self.put(id, Handler::Bool(f));
        id
    }

    pub fn register_float(&mut self, f: Rc<dyn Fn(f32)>) -> HandlerId {
        let id = self.mint();
        self.put(id, Handler::Float(f));
        id
    }

    pub fn register_string(&mut self, f: Rc<dyn Fn(String)>) -> HandlerId {
        let id = self.mint();
        self.put(id, Handler::StringFn(f));
        id
    }

    fn register_key(&mut self, f: runtime_shared::primitives::key::KeyDownHandler, typed_into: Option<NodeId>) -> HandlerId {
        let id = self.mint();
        self.put(id, Handler::Key { f, typed_into });
        id
    }

    fn register_text(&mut self, f: runtime_shared::TextHandler) -> HandlerId {
        let id = self.mint();
        self.put(id, Handler::Text(f));
        id
    }

    pub fn register_states(&mut self, f: Rc<dyn Fn(StateBits, bool)>) -> HandlerId {
        let id = self.mint();
        self.put(id, Handler::States(f));
        id
    }

    /// Identity-keyed register. Same logical emission site (same
    /// [`runtime_shared::Identity`]) across rebuilds reuses the same
    /// `HandlerId` — the closure under the id is replaced with the
    /// freshly-walked one. Cross-rebuild stability is what keeps the
    /// client's leaked `HeaderButtonCallback`, button click pointer,
    /// etc. valid after a hot-patch.
    ///
    /// `UNIDENTIFIED` identities fall back to the unkeyed
    /// [`Self::register_unit`] path (fresh id every call). Callers
    /// without ambient identity get this gracefully.
    pub fn register_unit_for_identity(
        &mut self,
        identity: runtime_shared::Identity,
        f: Rc<dyn Fn()>,
    ) -> HandlerId {
        if identity == runtime_shared::Identity::UNIDENTIFIED {
            return self.register_unit(f);
        }
        let id = *self.identity_to_id.entry(identity).or_insert_with(|| {
            self.next += 1;
            HandlerId(self.next)
        });
        self.put(id, Handler::Unit(f));
        id
    }

    /// See [`Self::register_unit_for_identity`]. Bool variant for
    /// `Toggle.on_change`.
    pub fn register_bool_for_identity(
        &mut self,
        identity: runtime_shared::Identity,
        f: Rc<dyn Fn(bool)>,
    ) -> HandlerId {
        if identity == runtime_shared::Identity::UNIDENTIFIED {
            return self.register_bool(f);
        }
        let id = *self.identity_to_id.entry(identity).or_insert_with(|| {
            self.next += 1;
            HandlerId(self.next)
        });
        self.put(id, Handler::Bool(f));
        id
    }

    /// See [`Self::register_unit_for_identity`]. Float variant for
    /// `Slider.on_change`.
    pub fn register_float_for_identity(
        &mut self,
        identity: runtime_shared::Identity,
        f: Rc<dyn Fn(f32)>,
    ) -> HandlerId {
        if identity == runtime_shared::Identity::UNIDENTIFIED {
            return self.register_float(f);
        }
        let id = *self.identity_to_id.entry(identity).or_insert_with(|| {
            self.next += 1;
            HandlerId(self.next)
        });
        self.put(id, Handler::Float(f));
        id
    }

    /// See [`Self::register_unit_for_identity`]. String variant for
    /// `TextInput.on_change`.
    pub fn register_string_for_identity(
        &mut self,
        identity: runtime_shared::Identity,
        f: Rc<dyn Fn(String)>,
    ) -> HandlerId {
        if identity == runtime_shared::Identity::UNIDENTIFIED {
            return self.register_string(f);
        }
        let id = *self.identity_to_id.entry(identity).or_insert_with(|| {
            self.next += 1;
            HandlerId(self.next)
        });
        self.put(id, Handler::StringFn(f));
        id
    }

    /// Drop all live closures but keep `next` and `identity_to_id`.
    /// Used by [`WireRecordingBackend::reset_log_and_scene`] so a
    /// hot-patch rebuild re-registers the same emission sites under
    /// their original ids — the closures themselves are replaced
    /// because they capture the *new* render's
    /// `Rc<NavigatorControl>` / signals. Anything that touched the
    /// old captures (and would have panicked on the next signal
    /// read) is freed here before the next render starts.
    pub fn clear_closures(&mut self) {
        self.closures.clear();
        self.fresh.clear();
        // `next` and `identity_to_id` deliberately preserved.
    }

    pub fn release(&mut self, id: HandlerId) {
        self.closures.remove(&id);
    }
}

/// The dev-side recorder, with `Node = NodeId`; each op emits one or
/// more `Command`s into the recorder.
///
/// Cloning shares the underlying state (Rc<RefCell<…>>) so callers
/// can hand out clones of the recorder to multiple owners — the
/// usual pattern when the scene holds one ref and the dispatch
/// loop holds another.
pub struct WireRecordingBackend {
    inner: Rc<RefCell<RecorderState>>,
    /// Send+Sync mirror of per-navigator URL stacks. Updated
    /// synchronously by the recorder's dispatcher (main thread)
    /// every time a navigator's stack changes. Read by the file
    /// watch + rebuild thread just before `exec`, to serialize and
    /// pass forward as an env var. Survives the process image
    /// swap, letting the freshly-started server restore the
    /// navigator hierarchy.
    nav_state_mirror: Arc<Mutex<NavStateSnapshot>>,
}

/// Map: navigator `NodeId.0` → stack of route URLs (initial route
/// first, top-of-stack last). Snapshotted across `exec` to recover
/// the navigation hierarchy after a hot-reload restart.
pub type NavStateSnapshot = HashMap<u64, Vec<String>>;

struct RecorderState {
    next_node: u64,
    next_style: u64,
    /// Identity → NodeId memo. Keyed by [`runtime_shared::Identity`]
    /// (the ambient structural identity a caller sets via
    /// `with_current_identity` before a `create_*` call; realize does
    /// not set one today, so scene mounts mint fresh ids).
    /// Survives [`WireRecordingBackend::reset_log_and_scene`] so that
    /// across sidecar respawns the same structural emission lands on
    /// the same wire `NodeId` — that's what makes incremental hot
    /// reload incremental (`CreateView` for the same node is a no-op
    /// on the client; new `ApplyStyle` for the same node lands on
    /// the right native view).
    ///
    /// Emissions that arrive under [`runtime_shared::Identity::UNIDENTIFIED`]
    /// bypass dedup (mint a fresh id every time). Used as a
    /// pressure-release for any emission site that hasn't been
    /// migrated to set an identity yet.
    identity_to_node: HashMap<runtime_shared::Identity, NodeId>,
    /// Monotonic generation counter. Bumped by
    /// [`WireRecordingBackend::reset_log_and_scene`] each time the
    /// scene is wiped + re-rendered (typically after a hot-reload
    /// patch apply). The serve loop snapshots this onto each
    /// connected client and compares per-tick — when the recorder's
    /// epoch moves ahead of a client's, that client gets a fresh
    /// scene snapshot instead of the usual delta broadcast.
    epoch: u64,
    handlers: HandlerTable,
    /// Pre-registered styles. Each `Rc<StyleRules>` pointer identity
    /// gets mapped to a `StyleId` on first encounter so the wire
    /// never re-serializes the same rules. **Per-process** — Rc
    /// pointers don't survive sidecar respawns, so this map is
    /// rebuilt on every walk.
    ///
    /// Holds a `Weak` alongside the id so a stale ptr key (an Rc
    /// dropped and its allocation recycled by the allocator) is
    /// detected and treated as a miss. Without the `Weak`, an
    /// ephemeral `Rc::new(rules)` created+dropped inside an
    /// `Effect` body would leave its address in this map, and the
    /// next `Rc::new(other_rules)` that lands at the same recycled
    /// address would falsely hit and reuse the prior `StyleId` —
    /// silently aliasing distinct styles together over the wire.
    /// (Concrete bug profile: navigator chrome
    /// `apply_navigator_*_style` emissions all collided onto the
    /// first slot's `StyleId`.)
    styles_by_ptr: HashMap<usize, (std::rc::Weak<StyleRules>, StyleId)>,
    /// Content-addressed style-id memo. Keyed by the JSON-serialized
    /// hash of the wire-form `WireStyleRules`. Survives
    /// [`WireRecordingBackend::reset_log_and_scene`] so that across
    /// sidecar respawns the same stylesheet (same resolved values)
    /// lands on the same wire `StyleId` — that's what keeps theme
    /// toggles incremental rather than scrambling everything by
    /// overwriting `styles[0]` with a new sidecar's `RegisterStyle
    /// { id: 0, … }`. Unchanged styles get skipped entirely; changed
    /// styles re-emit `RegisterStyle` with the previously-assigned
    /// id so the client's `styles.insert(id, …)` lands at the right
    /// slot.
    styles_by_content: HashMap<u64, StyleId>,
    out: Vec<Command>,
    color_scheme: ColorScheme,
    /// Maps from a `NodeId` to the most recent state-attach handler.
    /// Lets `dispatch_state` look up the closure to invoke when the
    /// app reports a state-bit transition.
    state_handlers: HashMap<NodeId, HandlerId>,
    /// Per-navigator dev-side state. Used by the dispatcher to call
    /// the framework's screen-mount callbacks and to track the local
    /// scope stack for app-initiated release events.
    navigators: HashMap<NodeId, NavigatorRecState>,
    /// Reverse lookup: scope_id → navigator that owns it. Lets the
    /// recorder route an `AppToDev::ScreenReleased { scope }` to the
    /// right navigator's `release_screen` callback.
    scope_to_navigator: HashMap<u64, NodeId>,
    /// Shared handle to the Send+Sync nav-state mirror, so the
    /// dispatcher can push updates from inside `borrow_mut` without
    /// going through the outer `WireRecordingBackend`.
    nav_state_mirror: Arc<Mutex<NavStateSnapshot>>,
    /// Mirror of the live scene — the source of truth for catch-up
    /// replay. Each recorder method that emits a `Command` also
    /// updates this model so a freshly connecting client can be
    /// brought up to the current state without replaying historical
    /// transients (pushed-then-popped screens, typed-then-deleted
    /// text, scroll positions that moved many times, etc.).
    /// `out` is still used for incremental broadcast to clients
    /// already past the snapshot point.
    scene: SceneModel,
    /// Subtrees the scene discarded (`release_subtree`) and the nodes
    /// each held, taken while still assembled. Sent as
    /// `Command::ReleaseSubtree` by [`RecorderState::send_releases`] when
    /// the log is next read, so each lands after its own teardown.
    pending_releases: Vec<(NodeId, Vec<NodeId>)>,
    /// The handler closures each node owns, by the op that registered
    /// them. Freed when the node is released, and per slot when the
    /// same op registers a replacement set (an accessibility update
    /// brings new action handlers each time).
    node_handlers: HashMap<NodeId, HashMap<HandlerSlot, Vec<HandlerId>>>,
    /// Each live virtualizer's framework callbacks, which answer the
    /// client's row requests (see [`VirtualizerRec`]).
    virtualizers: HashMap<NodeId, VirtualizerRec>,
    /// Each live scroll view's last offset and the author's `on_scroll`
    /// (see [`ScrollViewRec`]).
    scroll_views: HashMap<NodeId, ScrollViewRec>,
    /// The client's latest window frames for the nodes it measures
    /// (anchors and scroll views, `AppToDev::LaidOut`): what
    /// `IntrospectionOps::absolute_frame` answers.
    frames: HashMap<NodeId, primitives::portal::ViewportRect>,
    /// Work waiting for the client's next layout pass (see
    /// [`LayoutWait`]), oldest first.
    layout_waits: Vec<LayoutWait>,
    /// The last `Command::ReportLayout` pass number handed out.
    last_pass: u64,
    /// Every `font_metrics` spec asked of the client
    /// (`Command::QueryFontMetrics`), with its answer once one arrived.
    /// Survives [`WireRecordingBackend::reset_log_and_scene`]: the answers
    /// stay valid across a remount, and the queries go back into the fresh
    /// scene so the next snapshot asks again.
    font_queries: Vec<FontQuery>,
}

/// One `font_metrics` spec asked of the client (see
/// [`RecorderState::font_queries`]).
struct FontQuery {
    id: u64,
    spec: runtime_shared::FontSpec,
    /// `None` until the client answers; then its answer, which is itself
    /// `None` when the client's backend has no text measurement.
    answer: Option<Option<runtime_shared::FontMetrics>>,
}

impl FontQuery {
    fn command(&self) -> Command {
        Command::QueryFontMetrics { id: self.id, spec: convert_out::font_spec_to_wire(&self.spec) }
    }
}

/// A scroll view the client is showing. Its offset lives on the client;
/// the client reports every change (`AppToDev::ScrollViewScrolled`) and
/// the recorder keeps the last one, so `ScrollOps::node_scroll` answers
/// synchronously as on an in-process backend: a navigator reads it to
/// remember where a screen was left, and restores with
/// `Command::SetNodeScroll`.
struct ScrollViewRec {
    /// The client's last reported offset, or the last one written.
    offset: (f32, f32),
    on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
    /// The world the scroll view was created in: the author's `on_scroll`
    /// runs in it, and a client message arrives with none.
    world: Option<runtime_world::WorldRef>,
}

/// Work waiting for the client's layout pass
/// (`LifecycleOps::after_next_layout_pass`). The client lays out; the
/// recorder only records. So a wait asks the client
/// (`Command::ReportLayout { pass }`, after every command the work
/// depends on) and runs when the answer (`AppToDev::LaidOut`) for that
/// pass or a later one arrives, with the frames it carried in place: an
/// in-page anchor's scroll measures from them, and a navigator's restore
/// writes again once the client has the new screen's content to clamp
/// against.
struct LayoutWait {
    pass: u64,
    /// The world it was queued in; a client message arrives with none.
    world: Option<runtime_world::WorldRef>,
    work: Box<dyn FnOnce()>,
}

/// A virtualizer the client is showing. Its rows live HERE: the client's
/// real virtualizer asks for a row (`AppToDev::VirtualizerMountItem`),
/// the recorder mounts it through `callbacks.mount_item` (recording its
/// subtree) and answers `Command::VirtualizerAttachItem`; releases,
/// measured sizes, scrolls and anchor edges come back the same way.
struct VirtualizerRec {
    callbacks: runtime_shared::VirtualizerCallbacks<NodeId>,
    /// The world the list was created in. `mount_item` realizes the row
    /// and `release_item` drops its scope; both need their world ambient
    /// (the vocabulary's virtualizer contract), and a client message
    /// arrives with none.
    world: Option<runtime_world::WorldRef>,
    on_start_reached: Option<Rc<dyn Fn()>>,
    on_at_end: Option<Rc<dyn Fn(bool)>>,
    /// The client's last reported scroll offset and `is_at_end()`, which
    /// the dev-side handle answers its synchronous reads from.
    offset: (f32, f32),
    at_end: bool,
    /// Each live row's root, by its scope. In-process a backend destroys a
    /// row's native nodes itself when it releases the row; here those
    /// nodes are the client's, so the recorder releases the row's subtree
    /// (`Command::ReleaseSubtree`) when the row or the list goes.
    rows: HashMap<u64, NodeId>,
}

/// Which op registered a node's handlers: a later op of the same kind
/// replaces them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum HandlerSlot {
    /// `create_*`: the primitive's callbacks and its initial
    /// accessibility actions.
    Create,
    /// `update_accessibility`'s actions.
    Accessibility,
    /// `attach_states`' setter.
    States,
    /// A focusable view's `install_key_handlers`.
    ViewKeys,
    /// A focusable view's `install_text_handler`.
    ViewText,
    /// A focusable view's `install_own_focus_handler`.
    OwnFocus,
    /// A scroller's `observe_scroll_end`.
    ScrollEnd,
}

impl RecorderState {
    /// `view`'s `on_text`, when it has one (its `ViewText` slot).
    fn view_text_handler(&self, view: NodeId) -> Option<runtime_shared::TextHandler> {
        let id = self.node_handlers.get(&view)?.get(&HandlerSlot::ViewText)?.first()?;
        match self.handlers.closures.get(id)? {
            Handler::Text(f) => Some(f.clone()),
            _ => None,
        }
    }

    /// Single emit point: the scene model interprets the command to
    /// stay in sync, then the command lands in the broadcast log.
    /// Every Backend method should funnel through here instead of
    /// pushing to `out` directly — that's how the snapshot stays
    /// current and clients connecting mid-session see the right
    /// thing.
    fn emit(&mut self, cmd: Command) {
        debug_assert!(
            self.handlers.fresh.is_empty(),
            "handlers {:?} were registered for {cmd:?} without an owner: emit it with \
             `emit_owned`, or they are never freed",
            self.handlers.fresh,
        );
        self.scene.apply(&cmd);
        self.out.push(cmd);
    }

    /// [`Self::emit`] a command whose op registered handlers, giving them
    /// to `node` under `slot`. The handlers `slot` held before are freed,
    /// except an id the new set reuses (an identity-keyed registration
    /// keeps its id across rebuilds).
    fn emit_owned(&mut self, node: NodeId, slot: HandlerSlot, cmd: Command) {
        let fresh = std::mem::take(&mut self.handlers.fresh);
        let slots = self.node_handlers.entry(node).or_default();
        let old = if fresh.is_empty() {
            slots.remove(&slot)
        } else {
            slots.insert(slot, fresh.clone())
        };
        if slots.is_empty() {
            self.node_handlers.remove(&node);
        }
        for id in old.unwrap_or_default() {
            if !fresh.contains(&id) {
                self.handlers.release(id);
            }
        }
        self.emit(cmd);
    }

    /// Free every handler closure `node` owns. A closure holds the
    /// author's callback and whatever it captured (signals, `Rc`s), so
    /// one left in the table keeps that alive for the session.
    /// Move scroll view `node` (`Command::SetNodeScroll`); a no-op on any
    /// other node. The offset is cached as written, held at 0 from below;
    /// the client clamps it to its content and reports where it landed,
    /// which replaces it.
    fn set_node_scroll(&mut self, node: NodeId, x: f32, y: f32) {
        let Some(rec) = self.scroll_views.get_mut(&node) else { return };
        rec.offset = (x.max(0.0), y.max(0.0));
        self.emit(Command::SetNodeScroll { node, x, y });
    }

    /// Hold `work` until the client has laid out everything recorded so
    /// far. The request rides the log right after those commands; a wait
    /// queued with nothing recorded since the last request shares it (the
    /// navigator's restore and an anchor's reveal, queued back to back by
    /// one commit). Every other wait asks again, so with several clients
    /// reading the log at their own cursors no answer can come from a
    /// pass that predates what the work depends on.
    fn wait_for_layout(&mut self, world: Option<runtime_world::WorldRef>, work: Box<dyn FnOnce()>) {
        let pass = match self.out.last() {
            Some(Command::ReportLayout { pass }) => *pass,
            _ => {
                self.last_pass += 1;
                let pass = self.last_pass;
                self.emit(Command::ReportLayout { pass });
                pass
            }
        };
        self.layout_waits.push(LayoutWait { pass, world, work });
    }

    fn release_handlers_of(&mut self, node: NodeId) {
        self.state_handlers.remove(&node);
        self.scroll_views.remove(&node);
        self.frames.remove(&node);
        for (_, ids) in self.node_handlers.remove(&node).unwrap_or_default() {
            for id in ids {
                self.handlers.release(id);
            }
        }
    }

    /// `Command::ReleaseNode`, with the node's handlers freed.
    /// Queue the release of `root`'s subtree, its nodes taken now while
    /// the scene model still has them assembled (sent by
    /// [`Self::send_releases`]).
    fn queue_release_subtree(&mut self, root: NodeId) {
        let nodes = self.scene.subtree(root);
        self.pending_releases.push((root, nodes));
    }

    fn emit_release_node(&mut self, node: NodeId) {
        self.release_handlers_of(node);
        self.emit(Command::ReleaseNode { node });
    }

    /// Emit the queued `ReleaseSubtree`s. Every reader of the log calls
    /// this first.
    ///
    /// Not at `release_subtree` itself: the scene releases a subtree
    /// and then drops its scopes (or the reverse) in one step, and the
    /// teardown still emits commands naming its nodes (a style's
    /// `OnNodeUnstyled`, a virtualizer's `ReleaseNode`). A client that
    /// had already forgotten them would skip those, and the backend
    /// state they free would stay. Between log reads the session runs
    /// whole steps only, so a release sent here follows its teardown.
    fn send_releases(&mut self) {
        for (root, nodes) in std::mem::take(&mut self.pending_releases) {
            for node in &nodes {
                self.release_handlers_of(*node);
            }
            self.emit(Command::ReleaseSubtree { root, nodes });
        }
    }

    /// Build a `WireAccessibilityProps` from an in-memory
    /// `AccessibilityProps`, registering each action's handler into
    /// `self.handlers` so the reverse channel can dispatch it. Equivalent
    /// to calling `convert_out::a11y_to_wire(p, &mut self.handlers)` but
    /// borrows `self` once — call this and bind the result before any
    /// `self.emit(...)` to avoid double mutable-borrow conflicts on
    /// `state`.
    fn wire_a11y(
        &mut self,
        p: &runtime_shared::accessibility::AccessibilityProps,
    ) -> wire::WireAccessibilityProps {
        convert_out::a11y_to_wire(p, &mut self.handlers)
    }
}

/// Per-navigator dev-side state used by the recording backend's
/// dispatcher. The framework callback substrate has been refactored
/// out of runtime-core; this struct is now a stub kept for the
/// stack-mirror plumbing until the SDK-handler-level recording lands.
pub struct NavigatorRecState {
    /// Scope ids of the screens currently on the navigator's stack,
    /// top of stack = end of vec. Updated by the dispatcher on push
    /// and by app-event handlers on swipe-back.
    pub stack: Vec<u64>,
    /// URL paths of the screens on the navigator's stack, in lock
    /// step with `stack`. Persisted across `exec` so the navigation
    /// hierarchy can be restored on the freshly-started server.
    pub stack_urls: Vec<String>,
}

impl WireRecordingBackend {
    pub fn new() -> Self {
        let nav_state_mirror = Arc::new(Mutex::new(NavStateSnapshot::new()));
        let inner = Rc::new(RefCell::new(RecorderState {
            next_node: 0,
            next_style: 0,
            identity_to_node: HashMap::new(),
            styles_by_content: HashMap::new(),
            epoch: 0,
            handlers: HandlerTable::default(),
            styles_by_ptr: HashMap::new(),
            out: Vec::new(),
            color_scheme: ColorScheme::Auto,
            state_handlers: HashMap::new(),
            pending_releases: Vec::new(),
            node_handlers: HashMap::new(),
            navigators: HashMap::new(),
            virtualizers: HashMap::new(),
            scroll_views: HashMap::new(),
            frames: HashMap::new(),
            layout_waits: Vec::new(),
            last_pass: 0,
            font_queries: Vec::new(),
            scope_to_navigator: HashMap::new(),
            nav_state_mirror: nav_state_mirror.clone(),
            scene: SceneModel::new(),
        }));
        // Install a per-thread weak handle so `RecordingViewOps`
        // (called from `AnimatedValue::bind` -> `ViewHandle::set_animated_*`)
        // can reach this recorder to emit `SetAnimated*` wire commands.
        // The runtime-server sidecar runs one session per thread, so per-thread
        // is the right scope — host process for the dev server.
        RECORDER_HANDLE.with(|slot| {
            *slot.borrow_mut() = Some(Rc::downgrade(&inner));
        });
        Self {
            inner,
            nav_state_mirror,
        }
    }

    /// Hand a navigator handler a cloneable, microtask-safe
    /// emit handle for navigator wire commands. The handler grabs one
    /// during `init` and uses it to emit `CreateNavigator` /
    /// `NavigatorAttachInitial` / `NavigatorSelect` … both
    /// synchronously during `init` and later from the control dispatcher
    /// closure it installs (which runs outside any backend borrow, on a
    /// user event — long after `init` returned).
    ///
    /// Why a separate handle rather than `&mut self`: the dispatcher
    /// outlives `init` and never gets a `&mut WireRecordingBackend`, and
    /// the deferred sidebar build runs from a stored timer. Both need to
    /// emit without a backend reference. [`NavRecorder`] closes over a
    /// `Weak` to the recorder state so a dispatcher captured by
    /// `NavigatorControl` degrades to a no-op after a sidecar respawn
    /// instead of keeping a dead recorder alive (same posture as the
    /// `RECORDER_HANDLE` Weak the animation path uses).
    pub fn nav_recorder(&self) -> NavRecorder {
        NavRecorder { state: Rc::downgrade(&self.inner) }
    }

    /// Public handle to the per-navigator URL stack mirror. Send + Sync
    /// — safe to share with the file-watch / rebuild thread so it can
    /// serialize the current navigation hierarchy before `exec`.
    pub fn nav_state_mirror(&self) -> Arc<Mutex<NavStateSnapshot>> {
        self.nav_state_mirror.clone()
    }

    /// Restore a previously-snapshotted navigator stack. A no-op: nothing
    /// records navigator stacks into the mirror, so nav hierarchies do
    /// not survive hot-reload restarts.
    pub fn restore_nav_state(&self, _saved: &NavStateSnapshot) {
    }

    pub fn set_color_scheme(&self, scheme: ColorScheme) {
        self.inner.borrow_mut().color_scheme = scheme;
    }

    /// Append a `Command` that was produced by some *external* source
    /// (e.g. a sidecar process running the user's app code) rather
    /// than by a local `Backend` method call. Updates the scene model
    /// and the broadcast log identically to a normally-emitted
    /// command, so catch-up and incremental-broadcast paths work
    /// unchanged.
    ///
    /// The infra-only runtime-server host uses this to mirror the sidecar's
    /// command stream into its own recorder without running the user
    /// code itself. Local renders should always go through the
    /// `Backend` trait — this method bypasses the framework runtime
    /// and is purely a transport hook.
    pub fn push_external_command(&self, cmd: Command) {
        self.inner.borrow_mut().emit(cmd);
    }

    /// Advance the per-thread animation clock by `dt` and fire any
    /// registered tick closures + scheduler-stored raf-loop closures
    /// + expired `after_ms` deadlines. This is the explicit
    /// equivalent of a platform `raf_loop` callback firing — used by
    /// the runtime-server sidecar when a client sends
    /// `AppToDev::RequestFrame { dt_ms }` to drive the next frame.
    ///
    /// Order: scheduler-stored closures first (raf_loop callbacks
    /// that write to AVs via `av.set(...)`), then the animation clock
    /// (drives declarative animators — tweens/springs registered via
    /// `av.animate(...)`). This way author code that imperatively
    /// updates AV inside `raf_loop_scoped` sees its value land
    /// *before* the declarative tween for that frame's tick — same
    /// ordering the browser uses (raf callbacks before
    /// CSS-transition advancing).
    ///
    /// Returns the number of declarative tick closures that survived
    /// this tick (zero = no active animators on this thread; idle
    /// sessions don't need further RequestFrames if no
    /// raf_loop_scoped callbacks are registered either).
    ///
    /// Must run on the same thread that owns this recorder — the
    /// animation clock and scheduler closures are both `thread_local!`,
    /// so calling from a different thread would drive an empty/wrong
    /// registry.
    pub fn tick_animations(&self, dt: std::time::Duration) -> usize {
        scheduler::drive_pending();
        runtime_shared::animation::clock::tick_for_test(dt)
    }

    /// Drop every command from the log and reset the scene to empty.
    /// Used by the infra host when it swaps to a freshly-spawned
    /// sidecar (or hot-reloads a dylib patch) — the next render
    /// will emit a fresh command stream and re-using the old log
    /// would produce stale catch-up snapshots for clients that
    /// connect after the swap.
    ///
    /// Increments the scene epoch so the serve loop's broadcast
    /// can detect the reset and force every already-connected
    /// client to re-snapshot from scratch (cursor-based delta
    /// broadcast doesn't work across a log truncation — the
    /// client's stored cursor is ahead of the new log's length).
    pub fn reset_log_and_scene(&self) {
        let mut state = self.inner.borrow_mut();
        state.out.clear();
        state.scene = SceneModel::new();
        // The fresh scene still asks the client for every live font spec,
        // so a client re-snapshotting after this reset measures them again.
        let queries: Vec<Command> = state.font_queries.iter().map(FontQuery::command).collect();
        for q in &queries {
            state.scene.apply(q);
        }
        state.pending_releases.clear();
        state.node_handlers.clear();
        state.frames.clear();
        // A wait's request went with the cleared log; ask again, so the
        // client's first pass over the fresh scene answers it.
        if !state.layout_waits.is_empty() {
            state.last_pass += 1;
            let pass = state.last_pass;
            state.emit(Command::ReportLayout { pass });
            for w in &mut state.layout_waits {
                w.pass = pass;
            }
        }
        // `next_node` is *not* reset for the same reason `next_style` and
        // `handlers.next` aren't: `identity_to_node` survives the reset,
        // and minting fresh ids from 0 would recycle ids that cached
        // identities are still using — every emission with a new identity
        // (a row added to a previously-rendered list, for example) would
        // collide with whatever existing identity holds `NodeId(1)`,
        // `NodeId(2)`, … The high-water mark is the only collision-safe
        // start point. (Regression test: `reset_log_and_scene_does_not_
        // collide_minted_ids_with_cached_identities` in `aas_headless`.)
        // `next_style` is *not* reset: the new walk's content-addressed
        // dedup (see [`Self::intern_style`]) reuses the previously-
        // assigned `StyleId` for any unchanged stylesheet. New
        // styles that didn't exist before mint a fresh id past the
        // high-water mark — keeps everything unique without ever
        // overwriting a still-referenced id on the client.
        // Deliberately NOT cleared: `identity_to_node` persists across
        // sidecar respawns. The fresh walk re-emits the same
        // structural identities (`Identity::node(parent, slot, ...)`
        // is a pure function of position), and we want them to land
        // on the same wire `NodeId`s as before — that's how the
        // client's idempotent apply correctly skips `CreateView` for
        // unchanged nodes while still receiving new
        // `ApplyStyle`/`UpdateText` deltas for the *same* native view.
        // Removed-from-the-new-walk identities stay in the map; they
        // just won't be referenced. A future pass can prune them by
        // diffing visit sets between walks.
        // `styles_by_ptr` is per-process (Rc identities won't match
        // across sidecar respawns), so it's safe to clear. The
        // cross-process `styles_by_content` map below is *not*
        // cleared — that's what reuses ids for unchanged styles.
        state.styles_by_ptr.clear();
        // `styles_by_content` deliberately survives: the next walk
        // will rebuild `styles_by_ptr` lazily on each style
        // encounter, but the content hash → `StyleId` mapping must
        // persist so unchanged stylesheets reuse the same wire id
        // and don't trigger a `RegisterStyle` overwrite of a still-
        // referenced slot.
        state.state_handlers.clear();
        state.navigators.clear();
        state.scope_to_navigator.clear();
        // Dropped outside the borrow: a row scope's cleanup records
        // through this recorder.
        let virtualizers = std::mem::take(&mut state.virtualizers);
        drop(state);
        drop(virtualizers);
        let mut state = self.inner.borrow_mut();
        // Drop old closures (frees their captured Rcs — old
        // NavigatorControl, signal handles, etc. — before the
        // next render starts) but keep `next` + `identity_to_id`
        // so identity-keyed re-registers land on the same
        // `HandlerId`s the previous walk minted. That's what makes
        // leaked client-side callbacks (Android Toolbar hamburger,
        // primitive event ptrs) survive a hot-patch.
        state.handlers.clear_closures();
        state.epoch = state.epoch.wrapping_add(1);
    }

    /// Monotonically-increasing scene generation. Bumped every time
    /// [`Self::reset_log_and_scene`] runs. The serve loop uses this
    /// to decide whether a connected client needs a fresh snapshot
    /// (its remembered epoch falls behind the recorder's).
    pub fn epoch(&self) -> u64 {
        self.inner.borrow().epoch
    }

    /// Number of live handler closures (diagnostics and leak tests).
    pub fn handler_count(&self) -> usize {
        self.inner.borrow().handlers.len()
    }

    /// Drain any pending commands, removing them from the recorder's
    /// log. Used by the legacy single-snapshot path; new code should
    /// prefer the append-only [`Self::commands_since`] /
    /// [`Self::command_count`] API which lets multiple clients each
    /// hold their own cursor into the same shared log.
    pub fn drain_commands(&self) -> Vec<Command> {
        // Flush queued scheduler microtasks first (outlet-navigator
        // layout builds, deferred chrome) so the commands they record
        // are in THIS drain, not silently postponed to the next one.
        // Must run before the `inner` borrow — the tasks re-enter the
        // recorder.
        scheduler::drain_microtasks();
        let mut state = self.inner.borrow_mut();
        state.send_releases();
        std::mem::take(&mut state.out)
    }

    /// Total number of commands ever emitted into this
    /// recorder's log. Pair with [`Self::commands_since`] to ferry
    /// "everything past my cursor" to a connected client.
    pub fn command_count(&self) -> usize {
        let mut state = self.inner.borrow_mut();
        state.send_releases();
        state.out.len()
    }

    /// Return a clone of every command emitted at or after `cursor`.
    /// Used for incremental broadcast to clients already past the
    /// initial snapshot. The recorder's log is append-only; cursors
    /// only ever move forward.
    ///
    /// Note: this does NOT filter out commands superseded by later
    /// state (a Push followed by a Pop both stay in the log). Fresh
    /// clients should instead start from [`Self::snapshot`], which
    /// serializes the *current* scene state. Live clients are
    /// presumed to have already received the historical commands,
    /// so incremental replay from their cursor is correct.
    pub fn commands_since(&self, cursor: usize) -> Vec<Command> {
        let mut state = self.inner.borrow_mut();
        state.send_releases();
        if cursor >= state.out.len() {
            Vec::new()
        } else {
            state.out[cursor..].to_vec()
        }
    }

    /// Build a fresh wire-command stream that, applied to an empty
    /// client, reproduces the *current* scene. Catchup uses this
    /// instead of `commands_since(0)` so transient history (mounts
    /// later popped, signal mutations later overwritten) doesn't
    /// re-play on every reconnect.
    ///
    /// The client should set its replay cursor to whatever
    /// [`Self::command_count`] returned at the moment this snapshot
    /// was taken — subsequent `commands_since(cursor)` calls then
    /// pick up live mutations that happened after the snapshot.
    pub fn snapshot(&self) -> Vec<Command> {
        let mut state = self.inner.borrow_mut();
        state.send_releases();
        state.scene.snapshot_commands()
    }

    /// Dispatch an event received from the app. Returns true if the
    /// handler was found and invoked. The closure may mutate signals
    /// (triggering further scene updates + commands); callers should
    /// `drain_commands()` after this returns to flush.
    pub fn dispatch_event(&self, id: HandlerId, args: EventArgs) -> bool {
        // Snapshot the closure ref out of the borrow first — the
        // closure body may re-enter this backend through the scene.
        let handler_ref = {
            let state = self.inner.borrow();
            state.handlers.closures.get(&id).map(|h| match h {
                Handler::Unit(f) => HandlerSnapshot::Unit(f.clone()),
                Handler::Bool(f) => HandlerSnapshot::Bool(f.clone()),
                Handler::Float(f) => HandlerSnapshot::Float(f.clone()),
                Handler::StringFn(f) => HandlerSnapshot::StringFn(f.clone()),
                Handler::States(f) => HandlerSnapshot::States(f.clone()),
                Handler::Key { f, typed_into } => HandlerSnapshot::Key {
                    f: f.clone(),
                    text: typed_into.and_then(|view| state.view_text_handler(view)),
                },
                Handler::Text(f) => HandlerSnapshot::Text(f.clone()),
            })
        };
        let Some(handler) = handler_ref else {
            return false;
        };
        match (handler, args) {
            (HandlerSnapshot::Unit(f), EventArgs::Unit) => {
                f();
                true
            }
            (HandlerSnapshot::Bool(f), EventArgs::Bool(v)) => {
                f(v);
                true
            }
            (HandlerSnapshot::Float(f), EventArgs::Float(v)) => {
                f(v);
                true
            }
            (HandlerSnapshot::StringFn(f), EventArgs::String(v)) => {
                f(v);
                true
            }
            (HandlerSnapshot::Key { f, text }, EventArgs::Key(ev)) => {
                let ev = convert_out::key_event_from_wire(ev);
                let outcome = f(&ev);
                // The client prevented this key's default by policy
                // (`Command::InstallViewKeyHandlers`), so a character the
                // app did not prevent is typed here, as the robot's
                // dispatch types it.
                if let (Some(text), runtime_shared::KeyOutcome::Default) = (text, outcome) {
                    if let Some(c) = typed_char(&ev) {
                        text(&runtime_shared::TextEvent::new(c.to_string(), runtime_shared::TextEventSource::Typed));
                    }
                }
                true
            }
            (HandlerSnapshot::Text(f), EventArgs::Text(ev)) => {
                f(&convert_out::text_event_from_wire(ev));
                true
            }
            _ => false,
        }
    }

    /// Dispatch a state-bit transition reported from the app.
    pub fn dispatch_state(&self, node: NodeId, bit: WireStateBit, on: bool) -> bool {
        let cb = {
            let state = self.inner.borrow();
            let Some(&handler_id) = state.state_handlers.get(&node) else {
                return false;
            };
            state.handlers.closures.get(&handler_id).and_then(|h| {
                if let Handler::States(f) = h {
                    Some(f.clone())
                } else {
                    None
                }
            })
        };
        if let Some(cb) = cb {
            cb(convert_out::wire_state_bit_to_bits(bit), on);
            true
        } else {
            false
        }
    }

    /// Allocate a `NodeId` for the current emission site. Uses the
    /// ambient [`runtime_shared::current_identity`] to dedup across
    /// sidecar respawns: the same structural emission always gets the
    /// same `NodeId`, which is what makes hot reload incremental
    /// rather than a full-scene reset. Emissions under
    /// [`runtime_shared::Identity::UNIDENTIFIED`] (every scene realize,
    /// which sets no ambient identity) always mint fresh — no dedup.
    fn mint_node(state: &mut RecorderState) -> NodeId {
        let id = runtime_shared::current_identity();
        if id != runtime_shared::Identity::UNIDENTIFIED {
            if let Some(&existing) = state.identity_to_node.get(&id) {
                return existing;
            }
        }
        state.next_node += 1;
        let assigned = NodeId(state.next_node);
        if id != runtime_shared::Identity::UNIDENTIFIED {
            state.identity_to_node.insert(id, assigned);
        }
        assigned
    }

    fn intern_style(state: &mut RecorderState, rules: &Rc<StyleRules>) -> StyleId {
        // Fast path: same `Rc` pointer we've seen this process →
        // already registered. Skips the wire conversion + hash.
        //
        // The `Weak::upgrade` check is load-bearing: `Rc::as_ptr`
        // returns a `*const StyleRules` that's only meaningful while
        // the allocation is alive. An `Rc` dropped here can have its
        // address recycled by the allocator on the next
        // `Rc::new(...)`, and without a liveness check the map
        // would return the prior `StyleId` for what is actually a
        // brand-new, different-content `Rc` at the same address.
        let ptr = Rc::as_ptr(rules) as usize;
        let stale = match state.styles_by_ptr.get(&ptr) {
            Some((weak, sid)) => {
                if weak.upgrade().is_some() {
                    return *sid;
                }
                // Cached Weak is dead → the prior allocation was
                // dropped. The current `rules` happens to land on
                // the same recycled address. Fall through to
                // content hashing; the stale entry gets overwritten
                // by the insert at the bottom of the miss path.
                true
            }
            None => false,
        };
        if stale {
            // Defensive remove so a content-hash miss below doesn't
            // skip the insert (the insert overwrites anyway, but
            // dropping the dead Weak immediately frees its slot).
            state.styles_by_ptr.remove(&ptr);
        }
        // Convert to wire form and hash the serialized bytes for a
        // content-addressed lookup. This is the cross-process map
        // that makes hot reload incremental: after a sidecar
        // respawn, the new session re-encounters the same logical
        // stylesheets — different `Rc` pointers but identical
        // wire content — so they should land on the same `StyleId`s
        // the client already has registered.
        let wire = convert_out::style_rules_to_wire(rules);
        let content_hash = {
            use std::hash::{Hash, Hasher};
            let bytes = serde_json::to_vec(&wire).unwrap_or_default();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            bytes.hash(&mut h);
            h.finish()
        };
        if let Some(&id) = state.styles_by_content.get(&content_hash) {
            // Known content → reuse the existing wire id. Cache by
            // `Rc` pointer too so we don't re-hash on the next
            // encounter within this process.
            state.styles_by_ptr.insert(ptr, (Rc::downgrade(rules), id));
            return id;
        }
        // New content → mint a fresh id, register on the wire, cache
        // in both maps.
        state.next_style += 1;
        let id = StyleId(state.next_style);
        state.styles_by_ptr.insert(ptr, (Rc::downgrade(rules), id));
        state.styles_by_content.insert(content_hash, id);
        state.emit(Command::RegisterStyle { id, rules: wire });
        id
    }
}

/// Cloneable, microtask-safe emit handle for navigator wire commands,
/// handed out via [`WireRecordingBackend::nav_recorder`].
///
/// Every method funnels through [`RecorderState::emit`] (same as the
/// recorder's ops), so the [`SceneModel`] mirror — and therefore the
/// reconnect snapshot — stays consistent with the live command log.
///
/// Holds a `Weak` to the recorder state: a `NavRecorder` captured by a
/// long-lived dispatcher closure (installed on `NavigatorControl`) must
/// not keep a dead recorder alive across a sidecar respawn. On a dead
/// handle every method is a silent no-op — acceptable because a respawn
/// rebuilds the whole scene anyway.
#[derive(Clone)]
pub struct NavRecorder {
    state: std::rc::Weak<RefCell<RecorderState>>,
}

impl NavRecorder {
    /// Run `f` against the live recorder state, or no-op if the recorder
    /// has been dropped (respawn).
    fn with_state<R>(&self, f: impl FnOnce(&mut RecorderState) -> R) -> Option<R> {
        self.state.upgrade().map(|rc| f(&mut rc.borrow_mut()))
    }

    /// Emit `NavigatorAttachInitial` for the navigator's initial screen.
    pub fn attach_initial(
        &self,
        navigator: NodeId,
        screen: NodeId,
        scope: ScopeId,
        options: WireScreenOptions,
    ) {
        self.with_state(|s| {
            s.emit(Command::NavigatorAttachInitial { navigator, screen, scope, options })
        });
    }

    /// Emit `NavigatorSelect` — swap a select-style (swap) navigator's
    /// single visible screen without tearing down a stack.
    pub fn select(
        &self,
        navigator: NodeId,
        screen: NodeId,
        scope: ScopeId,
        options: WireScreenOptions,
        url: String,
    ) {
        self.with_state(|s| {
            s.emit(Command::NavigatorSelect { navigator, screen, scope, options, url })
        });
    }

    /// Intern `rules` to a `StyleId` (emitting `RegisterStyle` on first
    /// sight) and emit the matching per-slot `Apply*Style` command. SDK
    /// slot names map to the wire's navigator style channels; unknown
    /// slots are ignored (matches every backend handler's
    /// no-op-on-unknown-slot contract).
    pub fn apply_slot_style(&self, navigator: NodeId, slot: &str, rules: &Rc<StyleRules>) {
        self.with_state(|state| {
            let style = WireRecordingBackend::intern_style(state, rules);
            let cmd = match slot {
                "header" => Command::ApplyNavigatorHeaderStyle { navigator, style },
                "title" => Command::ApplyNavigatorTitleStyle { navigator, style },
                "button" => Command::ApplyNavigatorButtonStyle { navigator, style },
                "body" => Command::ApplyNavigatorBodyStyle { navigator, style },
                _ => return,
            };
            state.emit(cmd);
        });
    }

    // ----- Stack navigator -------------------------------------------------

    /// Emit `CreateNavigator` (the plain/stack navigator), minting an
    /// identity-deduped node. Call this once from the handler's `init`
    /// (under the navigator's ambient identity) so the node id stays
    /// stable across sidecar respawns — the same property that makes
    /// hot reload incremental.
    pub fn create_stack_navigator(
        &self,
        initial_route: &str,
        initial_path: &str,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        self.with_state(|state| {
            let id = WireRecordingBackend::mint_node(state);
            let wire_a11y = state.wire_a11y(a11y);
            state.emit_owned(id, HandlerSlot::Create, Command::CreateNavigator {
                id,
                initial_route: initial_route.to_string(),
                initial_path: initial_path.to_string(),
                a11y: wire_a11y,
            });
            id
        })
        .unwrap_or(NodeId(0))
    }

    /// Emit `NavigatorPush` — `screen` is the root of the already-recorded
    /// pushed-screen primitive subtree.
    pub fn push(
        &self,
        navigator: NodeId,
        screen: NodeId,
        scope: ScopeId,
        options: WireScreenOptions,
        url: String,
    ) {
        self.with_state(|s| {
            s.emit(Command::NavigatorPush {
                navigator,
                screen,
                scope,
                options,
                url,
                restore: false,
            })
        });
    }

    /// Emit `NavigatorPop { count }`.
    pub fn pop(&self, navigator: NodeId, count: u32) {
        self.with_state(|s| s.emit(Command::NavigatorPop { navigator, count }));
    }

    /// Emit `NavigatorReplace` — pop the top frame, push the new screen.
    pub fn replace(
        &self,
        navigator: NodeId,
        screen: NodeId,
        scope: ScopeId,
        options: WireScreenOptions,
        url: String,
    ) {
        self.with_state(|s| {
            s.emit(Command::NavigatorReplace {
                navigator,
                screen,
                scope,
                options,
                url,
                restore: false,
            })
        });
    }

    /// Emit `NavigatorReset` — drop the whole stack, mount a new root.
    pub fn reset(
        &self,
        navigator: NodeId,
        screen: NodeId,
        scope: ScopeId,
        options: WireScreenOptions,
        url: String,
    ) {
        self.with_state(|s| {
            s.emit(Command::NavigatorReset {
                navigator,
                screen,
                scope,
                options,
                url,
                restore: false,
            })
        });
    }
}

impl Default for WireRecordingBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for WireRecordingBackend {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            nav_state_mirror: self.nav_state_mirror.clone(),
        }
    }
}

enum HandlerSnapshot {
    Unit(Rc<dyn Fn()>),
    Bool(Rc<dyn Fn(bool)>),
    Float(Rc<dyn Fn(f32)>),
    StringFn(Rc<dyn Fn(String)>),
    #[allow(dead_code)]
    States(Rc<dyn Fn(StateBits, bool)>),
    Key {
        f: runtime_shared::primitives::key::KeyDownHandler,
        /// The view's `on_text`, for a key down whose character the app
        /// didn't prevent.
        text: Option<runtime_shared::TextHandler>,
    },
    Text(runtime_shared::TextHandler),
}

/// The character a key down types when nothing prevents it: one
/// character, no Ctrl or Meta, outside an input method's composition (its
/// result arrives as an `Ime` text event instead). Named keys (`Enter`,
/// `Tab`, `ArrowUp`) are not text.
fn typed_char(ev: &runtime_shared::KeyEvent) -> Option<char> {
    if ev.ctrl || ev.meta || ev.composing {
        return None;
    }
    let mut chars = ev.key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Backend impl
// ---------------------------------------------------------------------------

/// Marker `ViewOps` for the recording backend. The recording side
/// doesn't expose layout rects (no real DOM/UIKit) so every method on
/// `ViewOps` falls back to the trait default; what matters is that
/// the static-dyn ops pointer exists so `ViewHandle::new` accepts it.
struct RecordingViewOps;

impl ViewOps for RecordingViewOps {
    /// Report the per-session viewport for every view on the
    /// recording backend. Welcome's `coordinator::use_welcome`
    /// reads `page_ref.with(|h| h.frame())` once per raf tick to
    /// recentre the planet orbit ellipse; without this override the
    /// trait default returns `None`, the welcome code falls back to
    /// a hardcoded `(393.0, 800.0)`, and the orbits anchor at
    /// (~196, ~400) regardless of the client's actual viewport.
    ///
    /// Returning the viewport for every view (not just the root) is
    /// intentional — the recording backend has no real layout, so
    /// "per-view rect" is undefined here. The viewport is the only
    /// honest answer the sidecar can give. Author code that
    /// genuinely needs sub-view frames (overlay anchoring, etc.) has
    /// to query the rendering backend, not the recorder.
    fn frame(
        &self,
        _node: &dyn std::any::Any,
    ) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        let (w, h) = SESSION_VIEWPORT.with(|c| c.get())?;
        Some(runtime_shared::primitives::portal::ViewportRect {
            x: 0.0,
            y: 0.0,
            width: w,
            height: h,
        })
    }

    /// Route animated scalar writes to the per-thread recorder's
    /// `set_animated_f32`. Mirrors the pattern in `backend-web`'s
    /// `WebViewOps`, but routes through a thread-local Weak handle
    /// instead of a process-global one — the runtime-server sidecar runs one
    /// reactive runtime per session thread, so the handle must be
    /// per-thread.
    ///
    /// Silently no-ops if the recorder hasn't been installed
    /// (e.g., tests using `RecordingViewOps` without going through
    /// `WireRecordingBackend::new`).
    fn set_animated_f32(
        &self,
        node: &dyn std::any::Any,
        prop: runtime_shared::animation::AnimProp,
        value: f32,
    ) {
        let Some(node_id) = node.downcast_ref::<NodeId>() else { return };
        let rc = match RECORDER_HANDLE
            .with(|slot| slot.borrow().as_ref().cloned())
            .and_then(|w| w.upgrade())
        {
            Some(rc) => rc,
            None => return,
        };
        let mut state = match rc.try_borrow_mut() {
            Ok(s) => s,
            Err(_) => return,
        };
        state.emit(Command::SetAnimatedF32 {
            node: *node_id,
            prop: convert_out::anim_prop_to_wire(prop),
            value,
        });
    }

    fn set_animated_color(
        &self,
        node: &dyn std::any::Any,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        let Some(node_id) = node.downcast_ref::<NodeId>() else { return };
        let rc = match RECORDER_HANDLE
            .with(|slot| slot.borrow().as_ref().cloned())
            .and_then(|w| w.upgrade())
        {
            Some(rc) => rc,
            None => return,
        };
        let mut state = match rc.try_borrow_mut() {
            Ok(s) => s,
            Err(_) => return,
        };
        state.emit(Command::SetAnimatedColor {
            node: *node_id,
            prop: convert_out::anim_prop_to_wire(prop),
            value,
        });
    }

    /// `ViewHandle::focus`: the client's backend focuses its view (and
    /// holds the request until the view is attached).
    fn focus(&self, node: &dyn std::any::Any) {
        if let Some(node) = node.downcast_ref::<NodeId>() {
            emit_from_handle(Command::FocusView { node: *node });
        }
    }

    fn blur(&self, node: &dyn std::any::Any) {
        if let Some(node) = node.downcast_ref::<NodeId>() {
            emit_from_handle(Command::BlurView { node: *node });
        }
    }
}

/// Emit `cmd` from a handle method, which holds no recorder. A handle may
/// be called while the recorder is mid-op (an `on_handle` fill during
/// mount): then the command goes out on the next microtask instead of
/// being lost, as `focus`'s attach-safe contract requires.
fn emit_from_handle(cmd: Command) {
    let Some(rc) = RECORDER_HANDLE.with(|slot| slot.borrow().as_ref().cloned()).and_then(|w| w.upgrade()) else {
        return;
    };
    if let Ok(mut state) = rc.try_borrow_mut() {
        state.emit(cmd);
        return;
    }
    runtime_shared::scheduling::schedule_microtask(move || {
        if let Ok(mut state) = rc.try_borrow_mut() {
            state.emit(cmd);
        }
    });
}

thread_local! {
    /// Per-thread handle to the live `WireRecordingBackend` for the
    /// session running on this thread. Set by
    /// `WireRecordingBackend::new` and used by
    /// [`RecordingViewOps::set_animated_f32`] / `set_animated_color`
    /// and [`RecordingTextOps::set_animated_color`] to route per-frame
    /// animation writes — these calls reach the ops impls through
    /// `ViewHandle`/`TextHandle::set_animated_*`, which receive only
    /// `&self` (so we can't pass the recorder directly) and the
    /// `Node` downcast target. A thread-local Weak is the standard
    /// cross-platform pattern; see `backend_web::WEB_BACKEND_HANDLE`
    /// for the same shape on a process-global thread (there's only
    /// one renderer there).
    static RECORDER_HANDLE: RefCell<Option<std::rc::Weak<RefCell<RecorderState>>>> =
        const { RefCell::new(None) };

    /// Per-session-thread viewport (CSS pixels). Set by the session
    /// thread when it receives an `AppToDev::Hello { viewport }` or
    /// `AppToDev::ViewportChanged { width, height }`. Read by
    /// [`RecordingViewOps::frame`] so author code reading
    /// `page_ref.with(|h| h.frame())` gets the *client's* viewport
    /// (not a sidecar-side hardcoded fallback).
    ///
    /// `None` before the client's first Hello — `frame()` returns
    /// `None` in that window and author code falls back to its own
    /// default (welcome uses 393×800). Once Hello lands the value
    /// flips on for the rest of the session.
    static SESSION_VIEWPORT: std::cell::Cell<Option<(f32, f32)>> =
        const { std::cell::Cell::new(None) };

    /// The platform of the CLIENT this session is painting for.
    ///
    /// The app runs natively in the sidecar, but it is drawing a
    /// BROWSER. Reporting the sidecar's own platform (macOS) makes
    /// every `platform()` branch answer for the wrong machine: desktop
    /// affordances an author gated on Apple, `⌘K` where the viewer's
    /// keyboard says Ctrl, and — the one that changes layout —
    /// `StackRetention::PlatformDefault`, which resolves to `Rebuild`
    /// on web and `Retain` everywhere else.
    ///
    /// `None` until the client's Hello lands; the session thread sets
    /// it before the first mount, so author code never observes the
    /// unset state.
    static SESSION_PLATFORM: std::cell::Cell<Option<runtime_shared::host::Platform>> =
        const { std::cell::Cell::new(None) };

    /// Whether this session's CLIENT switches style states, breakpoints
    /// and container queries itself (`AppToDev::Hello::native_style_states`
    /// — a browser). The recorder's `handles_states_natively` answers
    /// with it, so the engine takes the same path it takes when that
    /// backend runs `--local`. Set before the first mount, like
    /// `SESSION_PLATFORM`.
    static SESSION_NATIVE_STYLE_STATES: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Set whether the calling session-thread's client handles style states
/// natively. Session-thread only, like [`set_session_platform`].
pub fn set_session_native_style_states(native: bool) {
    SESSION_NATIVE_STYLE_STATES.with(|c| c.set(native));
}

/// Whether the calling session-thread's client handles style states
/// natively. `false` (the event-driven path) until its Hello says so.
pub fn session_native_style_states() -> bool {
    SESSION_NATIVE_STYLE_STATES.with(|c| c.get())
}

/// Set the calling session-thread's client platform. Must run on the
/// session thread — the slot is per-thread, which is what keeps two
/// browser tabs on two platforms from seeing each other's.
pub fn set_session_platform(platform: runtime_shared::host::Platform) {
    SESSION_PLATFORM.with(|c| c.set(Some(platform)));
}

/// The client's platform, or `Platform::Web` before Hello.
///
/// `Web` rather than the trait's `Custom("")` default: every client
/// that can reach this sidecar today is a browser or a native shell
/// that reports itself, and `Custom("")` silently answers `false` to
/// every `is_*` predicate — which is how the wrong branch gets taken
/// without anything looking wrong.
pub fn session_platform() -> runtime_shared::host::Platform {
    SESSION_PLATFORM
        .with(|c| c.get())
        .unwrap_or(runtime_shared::host::Platform::Web)
}

/// `wire::WirePlatform` → the framework's `Platform`.
pub fn platform_from_wire(p: wire::WirePlatform) -> runtime_shared::host::Platform {
    use runtime_shared::host::Platform as P;
    match p {
        wire::WirePlatform::Web => P::Web,
        wire::WirePlatform::Ios => P::Ios,
        wire::WirePlatform::Android => P::Android,
        wire::WirePlatform::MacOs => P::MacOs,
        // No named variants for these; the self-reported `Custom`
        // identifier is exactly what it is for.
        wire::WirePlatform::Linux => P::Custom("linux-desktop"),
        wire::WirePlatform::Windows => P::Custom("windows-desktop"),
        // An unknown client is still drawing SOMETHING; `Web` is the
        // only answer that keeps layout sane, and it is what every
        // client that predates the field actually was.
        wire::WirePlatform::Other => P::Web,
    }
}

/// Update the calling session-thread's viewport. Called from
/// `dispatch_app_to_dev` on Hello / ViewportChanged. Must run on
/// the session thread (the thread-local is per-thread).
pub fn set_session_viewport(width: f32, height: f32) {
    SESSION_VIEWPORT.with(|c| c.set(Some((width, height))));
}

/// The calling session-thread's client viewport, if the client has
/// reported one. Read by the mount to seed the shared viewport slot —
/// see `newcore::SceneSession::mount`.
pub fn session_viewport() -> Option<(f32, f32)> {
    SESSION_VIEWPORT.with(|c| c.get())
}

/// `runtime_shared::ImageHints` as it crosses the wire.
pub(crate) fn image_hints_to_wire(hints: &runtime_shared::ImageHints) -> wire::WireImageHints {
    use runtime_shared::{CandidateDescriptor, FetchPriority, ImageLoading};
    wire::WireImageHints {
        srcset: hints
            .srcset
            .iter()
            .flat_map(|set| set.candidates.iter())
            .map(|c| {
                let d = match c.descriptor {
                    CandidateDescriptor::Width(w) => wire::WireCandidateDescriptor::Width(w),
                    CandidateDescriptor::Density(x) => wire::WireCandidateDescriptor::Density(x),
                };
                (c.url.clone(), d)
            })
            .collect(),
        sizes: hints.srcset.as_ref().and_then(|set| set.sizes.clone()),
        lazy: matches!(hints.loading, ImageLoading::Lazy),
        fetch_priority: match hints.fetch_priority {
            FetchPriority::Auto => wire::WireFetchPriority::Auto,
            FetchPriority::High => wire::WireFetchPriority::High,
            FetchPriority::Low => wire::WireFetchPriority::Low,
        },
        size: hints.size.map(|s| (s.width, s.height)),
    }
}

/// `TextOps` mirror of [`RecordingViewOps`]. The framework's
/// `AnimatedValue::bind_text_color` routes through
/// `TextHandle::set_animated_color` → here, *not* through
/// `ViewHandle`. Without this override the welcome example's headline
/// text never gets its color animated in (stays at whatever the static
/// style declared).
struct RecordingTextOps;

impl TextOps for RecordingTextOps {
    fn set_animated_color(
        &self,
        node: &dyn std::any::Any,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        let Some(node_id) = node.downcast_ref::<NodeId>() else { return };
        let rc = match RECORDER_HANDLE
            .with(|slot| slot.borrow().as_ref().cloned())
            .and_then(|w| w.upgrade())
        {
            Some(rc) => rc,
            None => return,
        };
        let mut state = match rc.try_borrow_mut() {
            Ok(s) => s,
            Err(_) => return,
        };
        state.emit(Command::SetAnimatedColor {
            node: *node_id,
            prop: convert_out::anim_prop_to_wire(prop),
            value,
        });
    }
}

/// The recorder's op surface: one inherent method per wire-visible
/// operation. The capability impls in [`crate::newcore`] delegate to
/// these, so the wire
/// emission mechanism (node/style interning, handler-table registration,
/// `SceneModel` mirroring, the `Command` log) has exactly ONE
/// implementation.
impl WireRecordingBackend {

    pub fn color_scheme(&self) -> ColorScheme {
        self.inner.borrow().color_scheme
    }

    /// Physical screen-pixel rect for OS-level input injection. The
    /// recorder has no real layout, so the honest answer comes from the
    /// connected client's real backend: round-trip the wire `NodeId` to
    /// the client and back (`QueryDeviceFrame` ⇄ `DeviceFrameResult`).
    /// Returns `None` with no client attached / on timeout — the Robot
    /// `get_device_frame` verb then reports "no frame", same as a
    /// not-yet-laid-out node.
    ///
    /// Only ever called via the Robot bridge (never the render hot path),
    /// so the blocking round-trip is acceptable; see
    /// `sidecar::device_frame_over_wire`.
    pub fn device_frame(
        &self,
        node: &NodeId,
    ) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        crate::sidecar::device_frame_over_wire(node.0)
    }

    /// Wrap the wire `NodeId` so layout authors who bind a
    /// `Ref<ViewHandle>` can retrieve the assigned wire id by
    /// downcasting `ViewHandle::as_any()` back to `NodeId`.
    pub fn make_view_handle(&self, node: &NodeId) -> ViewHandle {
        ViewHandle::new(Rc::new(*node), &RecordingViewOps)
    }

    /// Symmetric to [`Self::make_view_handle`] but for text nodes.
    /// Author code that calls `AnimatedValue::bind_text_color` (the
    /// welcome example's headline color fade) reaches `TextOps` via
    /// `TextHandle::set_animated_color`; a `NoopTextOps` handle here
    /// would silently drop every animation tick.
    pub fn make_text_handle(&self, node: &NodeId) -> TextHandle {
        TextHandle::new(Rc::new(*node), &RecordingTextOps)
    }

    pub fn create_view(
        &mut self,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let id = Self::mint_node(&mut state);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateView {
            id,
            a11y: wire_a11y,
        });
        id
    }

    pub fn create_text(
        &mut self,
        content: &str,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        self.emit_create_text(content, a11y, false)
    }

    /// `create_text` for `text(selectable = true)`.
    pub fn create_selectable_text(
        &mut self,
        content: &str,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        self.emit_create_text(content, a11y, true)
    }

    fn emit_create_text(
        &mut self,
        content: &str,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
        selectable: bool,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let id = Self::mint_node(&mut state);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateText {
            id,
            content: content.to_string(),
            a11y: wire_a11y,
            selectable,
        });
        id
    }

    pub fn create_button(
        &mut self,
        label: &str,
        on_click: &runtime_shared::Action,
        leading_icon: Option<&primitives::icon::IconData>,
        trailing_icon: Option<&primitives::icon::IconData>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let identity = runtime_shared::current_identity();
        let id = Self::mint_node(&mut state);
        let handler = state
            .handlers
            .register_unit_for_identity(identity, on_click.fire.clone());
        let leading = leading_icon.map(convert_out::icon_data_to_wire);
        let trailing = trailing_icon.map(convert_out::icon_data_to_wire);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateButton {
            id,
            label: label.to_string(),
            on_click: handler,
            leading_icon: leading,
            trailing_icon: trailing,
            a11y: wire_a11y,
        });
        id
    }

    pub fn create_pressable(
        &mut self,
        on_click: Rc<dyn Fn()>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        self.emit_create_pressable(on_click, a11y, false)
    }

    /// A press-down pressable: the client mounts it through
    /// `create_pressable_on_down`, so the press fires on the client's
    /// native pointer-down. The handler crossing is the same as release.
    pub fn create_pressable_on_down(
        &mut self,
        on_press: Rc<dyn Fn()>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        self.emit_create_pressable(on_press, a11y, true)
    }

    fn emit_create_pressable(
        &mut self,
        on_click: Rc<dyn Fn()>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
        on_down: bool,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let identity = runtime_shared::current_identity();
        let id = Self::mint_node(&mut state);
        let handler = state
            .handlers
            .register_unit_for_identity(identity, on_click);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreatePressable {
            id,
            on_click: handler,
            a11y: wire_a11y,
            on_down,
        });
        id
    }

    pub fn create_reactive_anchor(&mut self) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let id = Self::mint_node(&mut state);
        state.emit(Command::CreateReactiveAnchor { id });
        id
    }

    pub fn insert(&mut self, parent: &mut NodeId, child: NodeId) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::Insert {
            parent: *parent,
            child,
        });
    }

    pub fn insert_many(&mut self, parent: &mut NodeId, children: Vec<NodeId>) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::InsertMany {
            parent: *parent,
            children,
        });
    }

    pub fn clear_children(&mut self, node: &NodeId) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::ClearChildren { node: *node });
    }

    pub fn update_text(&mut self, node: &NodeId, content: &str) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateText {
            node: *node,
            content: content.to_string(),
        });
    }

    pub fn create_image(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let id = Self::mint_node(&mut state);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateImage {
            id,
            src: src.to_string(),
            alt: alt.map(str::to_string),
            a11y: wire_a11y,
            hints: None,
        });
        id
    }

    /// `create_image` with the hints in the same command, so the client
    /// creates through its own `create_image_hinted` (a browser gets
    /// `loading` and `srcset` before `src`).
    pub fn create_image_hinted(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
        hints: &runtime_shared::ImageHints,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let id = Self::mint_node(&mut state);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateImage {
            id,
            src: src.to_string(),
            alt: alt.map(str::to_string),
            a11y: wire_a11y,
            hints: Some(image_hints_to_wire(hints)),
        });
        id
    }

    pub fn update_image_hints(&mut self, node: &NodeId, hints: &runtime_shared::ImageHints) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateImageHints { node: *node, hints: image_hints_to_wire(hints) });
    }

    pub fn update_image_src(&mut self, node: &NodeId, src: &str) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateImageSrc {
            node: *node,
            src: src.to_string(),
        });
    }

    pub fn update_image_alt(&mut self, node: &NodeId, alt: Option<&str>) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateImageAlt {
            node: *node,
            alt: alt.map(|s| s.to_string()),
        });
    }

    pub fn update_link_url(&mut self, node: &NodeId, url: &str) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateLinkUrl {
            node: *node,
            url: url.to_string(),
        });
    }

    pub fn create_icon(
        &mut self,
        data: &primitives::icon::IconData,
        color: Option<&Color>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let id = Self::mint_node(&mut state);
        let wire_data = convert_out::icon_data_to_wire(data);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateIcon {
            id,
            data: wire_data,
            color: color.map(|c| WireColor(c.0.clone())),
            a11y: wire_a11y,
        });
        id
    }

    pub fn update_icon_color(&mut self, node: &NodeId, color: &Color) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateIconColor {
            node: *node,
            color: WireColor(color.0.clone()),
        });
    }

    pub fn update_icon_data(&mut self, node: &NodeId, data: &primitives::icon::IconData) {
        let mut state = self.inner.borrow_mut();
        let wire_data = convert_out::icon_data_to_wire(data);
        state.emit(Command::UpdateIconData {
            node: *node,
            data: wire_data,
        });
    }

    pub fn set_app_background(&mut self, color: &runtime_shared::Tokenized<Color>) {
        let mut state = self.inner.borrow_mut();
        // Resolve the token to a concrete literal dev-side (wire only
        // carries literals); the theme SDK re-calls this on theme swap so
        // the client re-themes its host surface.
        state.emit(Command::SetAppBackground {
            color: WireColor(color.resolve().0),
        });
    }

    /// See `Command::SetDefaultTextFont` for why this exists and what
    /// was wrong without it.
    pub fn apply_default_text_font(&mut self, font: Option<&runtime_shared::FontFamily>) {
        let font = font.map(crate::convert_out::font_family_to_wire);
        self.inner
            .borrow_mut()
            .emit(Command::SetDefaultTextFont { font });
    }

    pub fn set_scrollbar_theme(
        &mut self,
        thumb: &runtime_shared::Tokenized<Color>,
        track: &runtime_shared::Tokenized<Color>,
    ) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::SetScrollbarTheme {
            thumb: WireColor(thumb.resolve().0),
            track: WireColor(track.resolve().0),
        });
    }

    pub fn set_page_metadata(&mut self, meta: &runtime_shared::PageMetadata) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::SetPageMetadata { meta: convert_out::page_metadata_to_wire(meta) });
    }

    /// `TextOps::font_metrics`: the client's answer for `spec` once it
    /// has given one. The first time a spec is asked, this ships a
    /// `Command::QueryFontMetrics` and returns `None`; the reply reaches
    /// the author's signal through [`Self::font_metrics_answered`] and
    /// `report_font_metrics`.
    pub fn font_metrics(&self, spec: &runtime_shared::FontSpec) -> Option<runtime_shared::FontMetrics> {
        let mut state = self.inner.borrow_mut();
        if let Some(q) = state.font_queries.iter().find(|q| &q.spec == spec) {
            return q.answer.clone().flatten();
        }
        let id = state.font_queries.last().map_or(1, |q| q.id + 1);
        let query = FontQuery { id, spec: spec.clone(), answer: None };
        let cmd = query.command();
        state.font_queries.push(query);
        state.emit(cmd);
        None
    }

    /// Record the client's answer to the query `id` and return the spec it
    /// was for, so the caller can hand it to `report_font_metrics`. `None`
    /// for an id this recorder never asked.
    pub fn font_metrics_answered(
        &self,
        id: u64,
        metrics: Option<runtime_shared::FontMetrics>,
    ) -> Option<runtime_shared::FontSpec> {
        let mut state = self.inner.borrow_mut();
        let q = state.font_queries.iter_mut().find(|q| q.id == id)?;
        q.answer = Some(metrics);
        Some(q.spec.clone())
    }

    /// Handle a client's [`wire::AppToDev::FontMetrics`]: record it and
    /// update the session's `font_metrics` signals for that spec. Runs
    /// on the session's thread, inside its world, like every other
    /// relayed client message.
    pub fn dispatch_font_metrics(&self, id: u64, metrics: Option<wire::WireFontMetrics>) {
        let metrics = metrics.map(convert_out::font_metrics_from_wire);
        if let Some(spec) = self.font_metrics_answered(id, metrics.clone()) {
            runtime_shared::backend::report_font_metrics(&spec, metrics);
        }
    }

    pub fn register_raw_css(&mut self, css: &str) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::RegisterRawCss {
            css: css.to_string(),
        });
    }

    pub fn update_icon_stroke(&mut self, node: &NodeId, progress: f32) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateIconStroke {
            node: *node,
            progress,
        });
    }

    pub fn animate_icon_stroke(
        &mut self,
        node: &NodeId,
        from: f32,
        to: f32,
        duration_ms: u32,
        easing: runtime_shared::Easing,
        infinite: bool,
        autoreverses: bool,
    ) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::AnimateIconStroke {
            node: *node,
            from,
            to,
            duration_ms,
            easing: convert_out::easing_to_wire(easing),
            infinite,
            autoreverses,
        });
    }

    pub fn update_button_label(&mut self, node: &NodeId, label: &str) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateButtonLabel {
            node: *node,
            label: label.to_string(),
        });
    }

    pub fn create_text_input(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        on_change: Rc<dyn Fn(String)>,
        _on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        _on_blur: Option<runtime_shared::primitives::text_input::BlurHandler>,
        secure: bool,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        // `_on_key_down` is not yet wired across the runtime-server protocol
        // (would require a new wire op + per-frame key event
        // dispatch). Snapshot/replay clients don't observe key
        // interception — they see the resulting Signal updates only.
        let mut state = self.inner.borrow_mut();
        let identity = runtime_shared::current_identity();
        let id = Self::mint_node(&mut state);
        let handler = state
            .handlers
            .register_string_for_identity(identity, on_change);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateTextInput {
            id,
            initial_value: initial_value.to_string(),
            placeholder: placeholder.map(str::to_string),
            on_change: handler,
            secure,
            a11y: wire_a11y,
        });
        id
    }

    pub fn update_text_input_value(&mut self, node: &NodeId, value: &str) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateTextInputValue {
            node: *node,
            value: value.to_string(),
        });
    }

    pub fn update_text_input_secure(&mut self, node: &NodeId, secure: bool) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateTextInputSecure { node: *node, secure });
    }

    pub fn update_text_input_keyboard(
        &mut self,
        node: &NodeId,
        keyboard: runtime_shared::primitives::text_input::KeyboardKind,
    ) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateTextInputKeyboard {
            node: *node,
            keyboard: convert_out::keyboard_kind_to_wire(keyboard),
        });
    }

    pub fn update_text_input_content_sensitivity(
        &mut self,
        node: &NodeId,
        sensitivity: runtime_shared::primitives::text_input::ContentSensitivity,
    ) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateTextInputContentSensitivity {
            node: *node,
            sensitivity: convert_out::content_sensitivity_to_wire(sensitivity),
        });
    }

    pub fn update_text_input_return_key(&mut self, node: &NodeId, key: runtime_shared::primitives::text_input::ReturnKey) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateTextInputReturnKey { node: *node, key: convert_out::return_key_to_wire(key) });
    }

    pub fn update_text_input_placeholder_color(&mut self, node: &NodeId, color: Option<&runtime_shared::Color>) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateTextInputPlaceholderColor {
            node: *node,
            color: color.map(convert_out::color_to_wire),
        });
    }

    pub fn update_text_area_placeholder_color(&mut self, node: &NodeId, color: Option<&runtime_shared::Color>) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateTextAreaPlaceholderColor {
            node: *node,
            color: color.map(convert_out::color_to_wire),
        });
    }

    pub fn update_text_input_placeholder(&mut self, node: &NodeId, placeholder: Option<&str>) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateTextInputPlaceholder {
            node: *node,
            placeholder: placeholder.map(|s| s.to_string()),
        });
    }

    pub fn create_text_area(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
        on_change: Rc<dyn Fn(String)>,
        _on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        // `_on_key_down` is dropped on the wire for the same reason as
        // `create_text_input` above — runtime-server doesn't yet carry intercepted
        // key events. Snapshot/replay clients still see the resulting
        // Signal updates.
        let mut state = self.inner.borrow_mut();
        let identity = runtime_shared::current_identity();
        let id = Self::mint_node(&mut state);
        let handler = state
            .handlers
            .register_string_for_identity(identity, on_change);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateTextArea {
            id,
            initial_value: initial_value.to_string(),
            placeholder: placeholder.map(str::to_string),
            wrap,
            min_rows,
            max_rows,
            on_change: handler,
            a11y: wire_a11y,
        });
        id
    }

    pub fn update_text_area_value(&mut self, node: &NodeId, value: &str) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateTextAreaValue {
            node: *node,
            value: value.to_string(),
        });
    }

    /// External (third-party) primitive over the wire: only the
    /// `type_name` travels. The `Rc<dyn Any>` props can't cross —
    /// they're arbitrary Rust types with no serialization contract. The
    /// client side may consult its own external registry by `type_name`
    /// and render with default props, or render a placeholder if no
    /// registration matches. Either way, this override stops the
    /// `ExternalOps::create_external` default (a panic) from aborting
    /// the dev session on every external mount.
    pub fn create_external(
        &mut self,
        _type_id: std::any::TypeId,
        type_name: &'static str,
        payload: &Rc<dyn std::any::Any>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        // Serialize the payload via the SDK's registered external serde so
        // it survives the trip to the device. Empty when no serde is
        // registered (sentinel externals) — the client then falls back to
        // the not-available placeholder, as before.
        let payload_bytes =
            wire::serialize_external_payload(type_name, &**payload).unwrap_or_default();
        let mut state = self.inner.borrow_mut();
        let id = Self::mint_node(&mut state);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateExternal {
            id,
            type_name: type_name.to_string(),
            payload: payload_bytes,
            a11y: wire_a11y,
        });
        id
    }

    pub fn create_toggle(
        &mut self,
        initial_value: bool,
        on_change: Rc<dyn Fn(bool)>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let identity = runtime_shared::current_identity();
        let id = Self::mint_node(&mut state);
        let handler = state
            .handlers
            .register_bool_for_identity(identity, on_change);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateToggle {
            id,
            initial_value,
            on_change: handler,
            a11y: wire_a11y,
        });
        id
    }

    pub fn update_toggle_value(&mut self, node: &NodeId, value: bool) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateToggleValue {
            node: *node,
            value,
        });
    }

    pub fn create_scroll_view(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        on_scroll: Option<std::rc::Rc<dyn Fn(f32, f32)>>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        // The client reports every offset change back
        // (`AppToDev::ScrollViewScrolled`, [`Self::dispatch_scroll`]),
        // which runs `on_scroll` here and answers `node_scroll`. A walk
        // after a scene reset re-creates the same node id over the
        // client's surviving scroller, so its last offset is kept.
        let mut state = self.inner.borrow_mut();
        let id = Self::mint_node(&mut state);
        let world = runtime_world::WorldRef::ambient();
        let rec = state.scroll_views.entry(id).or_insert(ScrollViewRec { offset: (0.0, 0.0), on_scroll: None, world: None });
        rec.on_scroll = on_scroll;
        rec.world = world;
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateScrollView {
            id,
            horizontal: axis == runtime_shared::ScrollAxis::Horizontal,
            both_axes: axis == runtime_shared::ScrollAxis::Both,
            a11y: wire_a11y,
        });
        id
    }

    pub fn create_slider(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let identity = runtime_shared::current_identity();
        let id = Self::mint_node(&mut state);
        let handler = state
            .handlers
            .register_float_for_identity(identity, on_change);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateSlider {
            id,
            initial_value,
            min,
            max,
            step,
            on_change: handler,
            a11y: wire_a11y,
        });
        id
    }

    pub fn update_slider_value(&mut self, node: &NodeId, value: f32) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UpdateSliderValue {
            node: *node,
            value,
        });
    }

    pub fn create_activity_indicator(
        &mut self,
        size: primitives::activity_indicator::ActivityIndicatorSize,
        color: Option<&Color>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let id = Self::mint_node(&mut state);
        let wire_size = match size {
            primitives::activity_indicator::ActivityIndicatorSize::Small => {
                wire::WireActivityIndicatorSize::Small
            }
            primitives::activity_indicator::ActivityIndicatorSize::Large => {
                wire::WireActivityIndicatorSize::Large
            }
        };
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateActivityIndicator {
            id,
            size: wire_size,
            color: color.map(|c| WireColor(c.0.clone())),
            a11y: wire_a11y,
        });
        id
    }

    pub fn update_activity_indicator_size(
        &mut self,
        node: &NodeId,
        size: primitives::activity_indicator::ActivityIndicatorSize,
    ) {
        let mut state = self.inner.borrow_mut();
        let wire_size = match size {
            primitives::activity_indicator::ActivityIndicatorSize::Small => {
                wire::WireActivityIndicatorSize::Small
            }
            primitives::activity_indicator::ActivityIndicatorSize::Large => {
                wire::WireActivityIndicatorSize::Large
            }
        };
        state.emit(Command::UpdateActivityIndicatorSize {
            node: *node,
            size: wire_size,
        });
    }

    pub fn apply_style(&mut self, node: &NodeId, style: &Rc<StyleRules>) {
        let mut state = self.inner.borrow_mut();
        let sid = Self::intern_style(&mut state, style);
        state.emit(Command::ApplyStyle {
            node: *node,
            style: sid,
        });
    }

    pub fn apply_styled_states(
        &mut self,
        node: &NodeId,
        base: &Rc<StyleRules>,
        overlays: &[(StateBits, Rc<StyleRules>)],
    ) {
        let mut state = self.inner.borrow_mut();
        let base_id = Self::intern_style(&mut state, base);
        let mut wire_overlays = Vec::with_capacity(overlays.len());
        for (bits, rules) in overlays {
            let sid = Self::intern_style(&mut state, rules);
            for bit in convert_out::expand_state_bits(*bits) {
                wire_overlays.push((bit, sid));
            }
        }
        state.emit(Command::ApplyStyledStates {
            node: *node,
            base: base_id,
            overlays: wire_overlays,
        });
    }

    /// Every overlay axis, for a client that switches them itself
    /// (`Command::ApplyStyledVariants`). Only reached when
    /// [`crate::session_native_style_states`] is on.
    pub fn apply_styled_variants(
        &mut self,
        node: &NodeId,
        base: &Rc<StyleRules>,
        state_overlays: &[(StateBits, Rc<StyleRules>)],
        breakpoint_overlays: &[(runtime_shared::Breakpoint, Rc<StyleRules>)],
        container_overlays: &[(f32, Rc<StyleRules>)],
    ) {
        let mut state = self.inner.borrow_mut();
        let base = Self::intern_style(&mut state, base);
        let states = state_overlays
            .iter()
            .map(|(bits, rules)| {
                (convert_out::expand_state_bits(*bits), Self::intern_style(&mut state, rules))
            })
            .collect();
        let breakpoints = breakpoint_overlays
            .iter()
            .map(|(bp, rules)| {
                (convert_out::breakpoint_to_wire(*bp), Self::intern_style(&mut state, rules))
            })
            .collect();
        let containers = container_overlays
            .iter()
            .map(|(min, rules)| (*min, Self::intern_style(&mut state, rules)))
            .collect();
        state.emit(Command::ApplyStyledVariants {
            node: *node,
            base,
            states,
            breakpoints,
            containers,
        });
    }

    pub fn mark_container(&mut self, node: &NodeId) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::MarkContainer { node: *node });
    }

    pub fn set_anchor(&mut self, node: &NodeId, name: &str) {
        self.inner.borrow_mut().emit(Command::SetAnchor { node: *node, name: name.to_string() });
    }

    pub fn set_scroll_margin_top(&mut self, node: &NodeId, px: f32) {
        self.inner.borrow_mut().emit(Command::SetScrollMarginTop { node: *node, px });
    }

    pub fn set_scroll_padding_top(&mut self, node: &NodeId, px: f32) {
        self.inner.borrow_mut().emit(Command::SetScrollPaddingTop { node: *node, px });
    }

    /// A scroll view's offset: the client's last report
    /// (`AppToDev::ScrollViewScrolled`), or the last offset written.
    /// `(0, 0)` for any other node, as the trait says.
    pub fn node_scroll(&self, node: &NodeId) -> (f32, f32) {
        self.inner.borrow().scroll_views.get(node).map_or((0.0, 0.0), |rec| rec.offset)
    }

    /// Move a scroll view (`Command::SetNodeScroll`). A no-op on any other
    /// node, as the trait says.
    pub fn set_node_scroll(&mut self, node: &NodeId, x: f32, y: f32) {
        self.inner.borrow_mut().set_node_scroll(*node, x, y);
    }

    /// The scroll view's handle: `scroll_to` crosses as
    /// `Command::SetNodeScroll`, as [`Self::set_node_scroll`] does. The
    /// navigator moves a scroll view around its outlet through this.
    pub fn make_scroll_view_handle(&self, node: &NodeId) -> runtime_shared::primitives::scroll_view::ScrollViewHandle {
        runtime_shared::primitives::scroll_view::ScrollViewHandle::new(
            Rc::new(WireVirtualizerNode { id: *node, state: Rc::downgrade(&self.inner) }),
            &WireScrollViewOps,
        )
    }

    /// A node's window frame as the client last reported it
    /// (`AppToDev::LaidOut`): in-page anchors and scroll views only, the
    /// nodes an anchor scroll measures. `None` for any other node, and
    /// until the client has answered a `Command::ReportLayout`, which
    /// every wait for a layout pass sends. Read it from work queued with
    /// `LifecycleOps::after_next_layout_pass`: it then reflects the pass
    /// that work waited for.
    pub fn absolute_frame(&self, node: &NodeId) -> Option<primitives::portal::ViewportRect> {
        self.inner.borrow().frames.get(node).copied()
    }

    /// Serve `AppToDev::LaidOut`: take the client's frames, then run the
    /// work that waited for pass `pass` or an earlier one, each in the
    /// world it was queued in. Work queued while these run waits for a
    /// later pass. The caller flushes after, as for any event.
    pub fn dispatch_laid_out(&self, pass: u64, frames: Vec<wire::NodeFrame>) {
        let ready: Vec<LayoutWait> = {
            let mut state = self.inner.borrow_mut();
            state.frames = frames
                .into_iter()
                .map(|f| (f.node, primitives::portal::ViewportRect { x: f.x, y: f.y, width: f.width, height: f.height }))
                .collect();
            let (ready, waiting) = std::mem::take(&mut state.layout_waits).into_iter().partition(|w| w.pass <= pass);
            state.layout_waits = waiting;
            ready
        };
        // Outside the borrow: the work re-enters the recorder.
        for w in ready {
            match w.world {
                Some(world) => world.enter(w.work),
                None => (w.work)(),
            }
        }
    }

    /// `LifecycleOps::after_next_layout_pass` for the recorder on this
    /// thread: wait for the client's next pass (see [`LayoutWait`]). With
    /// no recorder on the thread, a microtask, the trait's default.
    pub(crate) fn after_next_layout_pass(work: Box<dyn FnOnce()>) {
        let world = runtime_world::WorldRef::ambient();
        let Some(rc) = RECORDER_HANDLE.with(|slot| slot.borrow().as_ref().cloned()).and_then(|w| w.upgrade()) else {
            runtime_shared::schedule_microtask(work);
            return;
        };
        let Ok(mut state) = rc.try_borrow_mut() else {
            // Queued from inside a recorder call: ask once it returns.
            runtime_shared::schedule_microtask(move || {
                let work: Box<dyn FnOnce()> = match world {
                    Some(world) => Box::new(move || world.enter(work)),
                    None => work,
                };
                Self::after_next_layout_pass(work)
            });
            return;
        };
        state.wait_for_layout(world, work);
    }

    /// Serve `AppToDev::ScrollViewScrolled`: keep the offset and run the
    /// author's `on_scroll` in the scroll view's world. A report for a
    /// scroll view released meanwhile is dropped. The caller flushes
    /// after, as for any event.
    pub fn dispatch_scroll(&self, node: NodeId, x: f32, y: f32) {
        let (on_scroll, world) = {
            let mut state = self.inner.borrow_mut();
            let Some(rec) = state.scroll_views.get_mut(&node) else { return };
            rec.offset = (x, y);
            (rec.on_scroll.clone(), rec.world)
        };
        // Outside the borrow: the callback may write signals whose effects
        // record through this recorder.
        let Some(on_scroll) = on_scroll else { return };
        match world {
            Some(w) => w.enter(|| on_scroll(x, y)),
            None => on_scroll(x, y),
        }
    }

    pub fn register_stylesheet(&mut self, rules: &[Rc<StyleRules>]) {
        let mut state = self.inner.borrow_mut();
        for r in rules {
            Self::intern_style(&mut state, r);
        }
    }

    pub fn unregister_stylesheet(&mut self, rules: &[Rc<StyleRules>]) {
        let mut state = self.inner.borrow_mut();
        for r in rules {
            let ptr = Rc::as_ptr(r) as usize;
            if let Some((_, sid)) = state.styles_by_ptr.remove(&ptr) {
                state.emit(Command::UnregisterStyle { id: sid });
            }
        }
    }

    pub fn register_asset(
        &mut self,
        id: runtime_shared::AssetId,
        kind: runtime_shared::AssetTag,
        source: &runtime_shared::AssetSource,
    ) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::RegisterAsset {
            id: convert_out::asset_id_to_wire(id),
            kind: convert_out::asset_tag_to_wire(kind),
            source: convert_out::asset_source_to_wire(source),
        });
    }

    pub fn unregister_asset(
        &mut self,
        id: runtime_shared::AssetId,
        kind: runtime_shared::AssetTag,
    ) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UnregisterAsset {
            id: convert_out::asset_id_to_wire(id),
            kind: convert_out::asset_tag_to_wire(kind),
        });
    }

    pub fn register_typeface(
        &mut self,
        id: runtime_shared::TypefaceId,
        family_name: &str,
        faces: &[runtime_shared::TypefaceFace],
        fallback: runtime_shared::SystemFallback,
    ) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::RegisterTypeface {
            id: convert_out::typeface_id_to_wire(id),
            family_name: family_name.to_string(),
            faces: faces.iter().map(convert_out::typeface_face_to_wire).collect(),
            fallback: convert_out::system_fallback_to_wire(fallback),
        });
    }

    pub fn unregister_typeface(&mut self, id: runtime_shared::TypefaceId) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::UnregisterTypeface {
            id: convert_out::typeface_id_to_wire(id),
        });
    }

    // Per-frame animation writes have no op here: `AnimatedValue::bind`
    // routes its per-tick writes through `ViewHandle::set_animated_*`
    // (which calls into `ViewOps`). The emit point is
    // [`RecordingViewOps`] above — it resolves the per-thread recorder
    // via `RECORDER_HANDLE` and emits `Command::SetAnimated*` wire
    // commands. The animation tick path has only a `&ViewHandle`, never
    // the recorder.

    pub fn attach_states(&mut self, node: &NodeId, setter: Rc<dyn Fn(StateBits, bool)>) {
        let mut state = self.inner.borrow_mut();
        let handler_id = state.handlers.register_states(setter);
        state.state_handlers.insert(*node, handler_id);
        state.emit_owned(*node, HandlerSlot::States, Command::AttachStates { node: *node });
    }

    /// `InputOps::set_focusable`.
    pub fn set_focusable(&mut self, node: &NodeId, focusable: bool) {
        self.inner.borrow_mut().emit(Command::SetFocusable { node: *node, focusable });
    }

    /// `InputOps::install_key_handlers`. The down handler also types an
    /// unprevented character into the view's `on_text` (see
    /// [`Self::dispatch_event`]): the client prevents keys by policy and
    /// so never types them itself.
    pub fn install_key_handlers(
        &mut self,
        node: &NodeId,
        down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        up: Option<runtime_shared::KeyUpHandler>,
    ) {
        let mut state = self.inner.borrow_mut();
        let down = down.map(|f| state.handlers.register_key(f, Some(*node)));
        let up = up.map(|f| state.handlers.register_key(f, None));
        state.emit_owned(*node, HandlerSlot::ViewKeys, Command::InstallViewKeyHandlers { node: *node, down, up });
    }

    /// `InputOps::install_text_handler`.
    pub fn install_text_handler(&mut self, node: &NodeId, handler: runtime_shared::TextHandler) {
        let mut state = self.inner.borrow_mut();
        let handler = state.handlers.register_text(handler);
        state.emit_owned(*node, HandlerSlot::ViewText, Command::InstallViewTextHandler { node: *node, handler });
    }

    /// `ScrollOps::observe_scroll_end`.
    pub fn observe_scroll_end(&mut self, node: &NodeId, horizontal: bool, threshold: f32, on_end: Rc<dyn Fn()>) {
        let mut state = self.inner.borrow_mut();
        let on_end = state.handlers.register_unit(on_end);
        state.emit_owned(*node, HandlerSlot::ScrollEnd, Command::ObserveScrollEnd {
            node: *node,
            horizontal,
            threshold,
            on_end,
        });
    }

    /// `ScrollOps::update_scroll_end_threshold`.
    pub fn update_scroll_end_threshold(&mut self, node: &NodeId, px: f32) {
        self.inner.borrow_mut().emit(Command::UpdateScrollEndThreshold { node: *node, px });
    }

    /// `InputOps::install_own_focus_handler`.
    pub fn install_own_focus_handler(&mut self, node: &NodeId, handler: runtime_shared::FocusWithinHandler) {
        let mut state = self.inner.borrow_mut();
        let handler = state.handlers.register_bool(handler);
        state.emit_owned(*node, HandlerSlot::OwnFocus, Command::InstallOwnFocusHandler { node: *node, handler });
    }

    pub fn set_disabled(&mut self, node: &NodeId, disabled: bool) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::SetDisabled {
            node: *node,
            disabled,
        });
    }

    pub fn on_node_unstyled(&mut self, node: &NodeId) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::OnNodeUnstyled { node: *node });
    }

    // Safe-area opt-in: cross only the `sides` flag. The recorder is
    // headless (no device insets), so it can't resolve the actual
    // padding — the CLIENT backend reads its own platform insets when it
    // replays this. The vocabulary's safe-area handler calls this
    // once during the build (the dev-side insets signal is a stable ZERO),
    // so a single command is emitted per opted-in node.
    pub fn apply_safe_area_padding(
        &mut self,
        node: &NodeId,
        sides: runtime_shared::SafeAreaSides,
    ) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::ApplySafeAreaPadding { node: *node, sides: sides.0 });
    }

    /// `keyboard_avoiding_view` opt-in. Only the opt-in crosses: the CLIENT
    /// backend observes its own soft keyboard and animates the view with
    /// the platform's keyboard animation.
    pub fn mark_keyboard_avoiding(&mut self, node: &NodeId, avoid: runtime_shared::KeyboardAvoid) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::MarkKeyboardAvoiding {
            node: *node,
            behavior: keyboard_behavior_byte(avoid.behavior),
            animated: avoid.animated,
        });
    }

    pub fn apply_scroll_view_safe_area_inset(
        &mut self,
        node: &NodeId,
        sides: runtime_shared::SafeAreaSides,
    ) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::ApplyScrollViewSafeAreaInset { node: *node, sides: sides.0 });
    }

    pub fn apply_presence(
        &mut self,
        node: &NodeId,
        s: primitives::presence::PresenceState,
        transition: Option<(u32, runtime_shared::Easing)>,
    ) {
        let mut state = self.inner.borrow_mut();
        let wire_state = wire::WirePresenceState {
            opacity: s.opacity,
            tx: s.translate_x,
            ty: s.translate_y,
            scale: s.scale,
        };
        let wire_transition = transition.map(|(d, e)| (d, convert_out::easing_to_wire(e)));
        state.emit(Command::ApplyPresence {
            node: *node,
            state: wire_state,
            transition: wire_transition,
        });
    }

    pub fn finish(&mut self, root: NodeId) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::Finish { root });
    }


    pub fn update_accessibility(
        &mut self,
        node: &NodeId,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
        inferred_role: Option<runtime_shared::accessibility::Role>,
    ) {
        let mut state = self.inner.borrow_mut();
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(*node, HandlerSlot::Accessibility, Command::UpdateAccessibility {
            id: *node,
            a11y: wire_a11y,
            inferred_role: inferred_role.map(convert_out::role_to_wire),
        });
    }

    pub fn announce_for_accessibility(
        &mut self,
        msg: &str,
        priority: runtime_shared::accessibility::LiveRegionPriority,
    ) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::AnnounceForAccessibility {
            msg: msg.to_string(),
            priority: convert_out::live_region_to_wire(priority),
        });
    }

    /// Forward installed tokens onto the wire so client-side backends
    /// with a runtime variable store (web's CSS custom properties)
    /// receive them. Without this override, the trait default was a
    /// no-op and any author-installed theme tokens never reached runtime-server
    /// clients — token-keyed `Tokenized<T>` references silently fell
    /// back to literals on every replay.
    pub fn install_tokens(&mut self, tokens: &[runtime_shared::TokenEntry]) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::InstallThemeVariables {
            tokens: tokens.iter().map(token_entry_to_wire).collect(),
        });
    }

    /// Push updated token values onto the wire. Same shape as
    /// [`install_tokens`]; mirrors `update_tokens` on the framework
    /// side. Clients with a variable store update in place; clients
    /// without one re-resolve via the framework's token-version signal.
    pub fn update_tokens(&mut self, tokens: &[runtime_shared::TokenEntry]) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::InstallThemeVariables {
            tokens: tokens.iter().map(token_entry_to_wire).collect(),
        });
    }

    pub fn create_portal(
        &mut self,
        target: primitives::portal::PortalTarget,
        on_dismiss: Option<Rc<dyn Fn()>>,
        trap_focus: bool,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let identity = runtime_shared::current_identity();
        let id = Self::mint_node(&mut state);
        let handler = on_dismiss
            .map(|cb| state.handlers.register_unit_for_identity(identity, cb));
        let wire_target = wire_portal_target(id, target);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreatePortal {
            id,
            target: wire_target,
            on_dismiss: handler,
            trap_focus,
            a11y: wire_a11y,
        });
        id
    }

    pub fn create_graphics(
        &mut self,
        _on_ready: primitives::graphics::OnReady,
        _on_resize: primitives::graphics::OnResize,
        _on_lost: primitives::graphics::OnLost,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        // The author's `on_ready` / `on_resize` / `on_lost` closures
        // can't travel over the wire (they capture renderer state
        // tied to the dev-side process). Instead, ship the renderer
        // *name* — the client-side `WireBackend::graphics_registry`
        // looks it up against locally-registered renderer factories
        // and stands up the surface on the client.
        //
        // Without a renderer-name plumbing path on `OnReady` we
        // currently emit `<unnamed>` and rely on the client falling
        // back to no-op handlers when no renderer is registered.
        let mut state = self.inner.borrow_mut();
        let id = Self::mint_node(&mut state);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateGraphics {
            id,
            renderer: "<unnamed>".to_string(),
            a11y: wire_a11y,
        });
        id
    }

    pub fn create_link(
        &mut self,
        config: primitives::link::LinkConfig,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        let mut state = self.inner.borrow_mut();
        let identity = runtime_shared::current_identity();
        let id = Self::mint_node(&mut state);
        let handler = state
            .handlers
            .register_unit_for_identity(identity, config.on_activate);
        let wire_a11y = state.wire_a11y(a11y);
        // NavKind isn't carried in LinkConfig (the closure already
        // encodes which command to dispatch); the wire stores a
        // placeholder so a future renderer can target the right
        // accessibility role if it cares. Default Push is fine.
        state.emit_owned(id, HandlerSlot::Create, Command::CreateLink {
            id,
            route: config.route.to_string(),
            url: config.url,
            kind: wire::WireNavKind::Push,
            on_activate: handler,
            external: config.external,
            new_tab: config.new_tab,
            a11y: wire_a11y,
        });
        id
    }

    // Handle constructors fall through to the trait's no-op defaults.
    // Imperative `handle.click()` from dev-side code is a v1 feature
    // (needs a synchronous round trip we don't implement yet).

    // ---------------------------------------------------------------------
    // Release hooks — emit `Command::ReleaseNode` so the client tears down
    // the matching backend node and the dev-client's per-node bookkeeping
    // is dropped instead of growing across hot-reload cycles.
    //
    // The scene installs RAII cleanup guards per primitive
    // that fire these on `Scope::drop`. Without the overrides below, every
    // unmounted navigator / virtualizer / portal / graphics / external /
    // overlay would leak its `NodeId` on the client side (see
    // `SceneModel::apply` for the matching per-node map clears).

    /// The scene discarded the subtree under `root`. Its nodes are
    /// taken now, while the scene model still has them assembled; the
    /// `ReleaseSubtree` naming them goes out with the next log read
    /// (see `RecorderState::send_releases`).
    pub fn release_subtree(&mut self, root: &NodeId) {
        self.inner.borrow_mut().queue_release_subtree(*root);
    }

    pub fn release_virtualizer(&mut self, node: &NodeId) {
        let mut state = self.inner.borrow_mut();
        let rec = state.virtualizers.remove(node);
        for &row in rec.iter().flat_map(|r| r.rows.values()) {
            state.queue_release_subtree(row);
        }
        state.emit_release_node(*node);
        // Dropped outside the borrow: dropping the callbacks may drop row
        // scopes, whose cleanups record through this recorder.
        drop(state);
        drop(rec);
    }

    pub fn release_graphics(&mut self, node: &NodeId) {
        let mut state = self.inner.borrow_mut();
        state.emit_release_node(*node);
    }

    /// The client's backend reads the mark; nothing happens on this side.
    pub fn mark_keeps_keyboard(&mut self, node: &NodeId) {
        self.inner.borrow_mut().emit(Command::MarkKeepsKeyboard { node: *node });
    }

    pub fn set_preserves_focus(&mut self, node: &NodeId, preserve: bool) {
        self.inner.borrow_mut().emit(Command::SetPreservesFocus { node: *node, preserve });
    }

    pub fn set_pressable_activation(&mut self, node: &NodeId, activation: runtime_shared::PressActivation) {
        let on_down = matches!(activation, runtime_shared::PressActivation::Down);
        self.inner.borrow_mut().emit(Command::SetPressableActivation { node: *node, on_down });
    }

    pub fn update_keyboard_avoiding(&mut self, node: &NodeId, avoid: runtime_shared::KeyboardAvoid) {
        self.inner.borrow_mut().emit(Command::UpdateKeyboardAvoiding {
            node: *node,
            behavior: keyboard_behavior_byte(avoid.behavior),
            animated: avoid.animated,
        });
    }

    pub fn update_virtualizer_layout(&mut self, node: &NodeId, overscan: f32, layout: runtime_shared::VirtualLayout) {
        self.inner.borrow_mut().emit(Command::UpdateVirtualizerLayout {
            node: *node,
            overscan,
            layout: convert_out::virtual_layout_to_wire(layout),
        });
    }

    pub fn update_virtualizer_start_threshold(&mut self, node: &NodeId, px: f32) {
        self.inner.borrow_mut().emit(Command::UpdateVirtualizerStartThreshold { node: *node, px });
    }

    pub fn update_text_area_placeholder(&mut self, node: &NodeId, placeholder: Option<&str>) {
        self.inner.borrow_mut().emit(Command::UpdateTextAreaPlaceholder {
            node: *node,
            placeholder: placeholder.map(str::to_string),
        });
    }

    pub fn update_text_area_layout(&mut self, node: &NodeId, wrap: bool, min_rows: Option<u32>, max_rows: Option<u32>) {
        self.inner.borrow_mut().emit(Command::UpdateTextAreaLayout { node: *node, wrap, min_rows, max_rows });
    }

    pub fn update_slider_range(&mut self, node: &NodeId, min: f32, max: f32, step: Option<f32>) {
        self.inner.borrow_mut().emit(Command::UpdateSliderRange { node: *node, min, max, step });
    }

    pub fn update_activity_indicator_color(&mut self, node: &NodeId, color: Option<&runtime_shared::Color>) {
        self.inner.borrow_mut().emit(Command::UpdateActivityIndicatorColor {
            node: *node,
            color: color.map(|c| WireColor(c.0.clone())),
        });
    }

    pub fn set_text_selectable(&mut self, node: &NodeId, selectable: bool) {
        self.inner.borrow_mut().emit(Command::SetTextSelectable { node: *node, selectable });
    }

    pub fn update_button_icons(
        &mut self,
        node: &NodeId,
        leading_icon: Option<&primitives::icon::IconData>,
        trailing_icon: Option<&primitives::icon::IconData>,
    ) {
        self.inner.borrow_mut().emit(Command::UpdateButtonIcons {
            node: *node,
            leading_icon: leading_icon.map(convert_out::icon_data_to_wire),
            trailing_icon: trailing_icon.map(convert_out::icon_data_to_wire),
        });
    }

    pub fn update_link_new_tab(&mut self, node: &NodeId, new_tab: bool) {
        self.inner.borrow_mut().emit(Command::UpdateLinkNewTab { node: *node, new_tab });
    }

    pub fn update_portal_target(&mut self, node: &NodeId, target: primitives::portal::PortalTarget) {
        self.inner.borrow_mut().emit(Command::UpdatePortalTarget {
            node: *node,
            target: wire_portal_target(*node, target),
        });
    }

    pub fn update_portal_trap_focus(&mut self, node: &NodeId, trap_focus: bool) {
        self.inner.borrow_mut().emit(Command::UpdatePortalTrapFocus { node: *node, trap_focus });
    }

    pub fn set_portal_hidden(&mut self, node: &NodeId, hidden: bool) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::SetPortalHidden { node: *node, hidden });
    }

    pub fn release_portal(&mut self, node: &NodeId) {
        let mut state = self.inner.borrow_mut();
        state.emit_release_node(*node);
    }

    pub fn release_external(&mut self, node: &NodeId) {
        let mut state = self.inner.borrow_mut();
        state.emit_release_node(*node);
    }

    // ---------------------------------------------------------------------
    // Virtualizer. `newcore`'s `caps` impl must delegate here: the
    // capability's default body panics, so any screen with a `flat_list`
    // would kill the dev session thread on build.
    // ---------------------------------------------------------------------

    pub fn create_virtualizer(
        &mut self,
        callbacks: runtime_shared::VirtualizerCallbacks<NodeId>,
        overscan: f32,
        layout: runtime_shared::VirtualLayout,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> NodeId {
        // The data as it is now; the client's virtualizer reads these
        // copies for its window math and asks for rows by index.
        let (keys, size) = virtualizer_data(&callbacks);
        let item_diff = callbacks.item_changed.is_some();

        let mut state = self.inner.borrow_mut();
        let id = Self::mint_node(&mut state);
        let wire_a11y = state.wire_a11y(a11y);
        state.emit_owned(id, HandlerSlot::Create, Command::CreateVirtualizer {
            id,
            overscan,
            layout: convert_out::virtual_layout_to_wire(layout),
            initial_size: size,
            initial_keys: keys,
            a11y: wire_a11y,
            item_diff,
        });
        state.virtualizers.insert(
            id,
            VirtualizerRec {
                callbacks,
                world: runtime_world::WorldRef::ambient(),
                on_start_reached: None,
                on_at_end: None,
                offset: (0.0, 0.0),
                at_end: true,
                rows: HashMap::new(),
            },
        );
        id
    }

    pub fn virtualizer_data_changed(&mut self, node: &NodeId) {
        let mut inner = self.inner.borrow_mut();
        // A data change for a virtualizer that is no longer mounted is
        // DROPPED, not sent.
        //
        // The data effect and the node have different lifetimes: a
        // screen swap tears the node down, and an effect scheduled in
        // the same flush can still fire afterwards. Against a real
        // backend that is harmless — the call lands on a detached view
        // and nothing observes it. Over the wire it is fatal: the
        // client validates every node id, and `apply_batch` stops at
        // the first bad op, so ONE stale notification silently drops
        // the rest of the frame. On CrewForge that was the whole
        // content pane after a sign-in — the shell painted, the screen
        // did not, and the only clue was
        // `UnknownNode(NodeId(559))`.
        //
        // The scene model is the recorder's record of what the client
        // actually has, which makes it the right authority here.
        if !inner.scene.is_live(node) {
            return;
        }
        let Some(rec) = inner.virtualizers.get(node) else { return };
        let callbacks = clone_callbacks(&rec.callbacks);
        // The author's closures run outside the borrow.
        drop(inner);
        let (keys, size) = virtualizer_data(&callbacks);
        // The surviving keys whose live row is stale: the client's
        // backend remounts exactly those (`item_changed`).
        let changed = match &callbacks.item_changed {
            Some(item_changed) => (0..keys.len()).filter(|&i| item_changed(i)).map(|i| keys[i]).collect(),
            None => Vec::new(),
        };
        self.inner.borrow_mut().emit(Command::VirtualizerDataChanged { node: *node, keys, size, changed });
    }

    pub fn configure_virtualizer_anchor(
        &mut self,
        node: &NodeId,
        anchor: runtime_shared::primitives::virtualizer_anchor::VirtualizerAnchor,
    ) {
        let mut state = self.inner.borrow_mut();
        let cmd = Command::ConfigureVirtualizerAnchor {
            node: *node,
            anchor: match anchor.anchor {
                runtime_shared::primitives::virtualizer_anchor::ListAnchor::Start => wire::WireListAnchor::Start,
                runtime_shared::primitives::virtualizer_anchor::ListAnchor::End => wire::WireListAnchor::End,
            },
            start_reached_threshold: anchor.start_reached_threshold,
            on_start_reached: anchor.on_start_reached.is_some(),
            on_at_end: anchor.on_at_end.is_some(),
        };
        if let Some(rec) = state.virtualizers.get_mut(node) {
            rec.on_start_reached = anchor.on_start_reached;
            rec.on_at_end = anchor.on_at_end;
        }
        state.emit(cmd);
    }

    pub fn set_virtualizer_content_inset(
        &mut self,
        node: &NodeId,
        inset: runtime_shared::primitives::virtualizer::ContentInset,
    ) {
        let mut state = self.inner.borrow_mut();
        state.emit(Command::SetVirtualizerContentInset { node: *node, start: inset.start, end: inset.end });
    }

    /// The list's imperative handle: each call crosses as a command, and
    /// the synchronous reads answer from what the client last reported
    /// (`AppToDev::VirtualizerScrolled`).
    pub fn make_virtualizer_handle(&self, node: &NodeId) -> runtime_shared::primitives::virtualizer::VirtualizerHandle {
        runtime_shared::primitives::virtualizer::VirtualizerHandle::new(
            Rc::new(WireVirtualizerNode { id: *node, state: Rc::downgrade(&self.inner) }),
            &WireVirtualizerOps,
        )
    }

    /// Serve a virtualizer message from the client: a row request,
    /// release or measurement, a scroll, or an anchor edge. Returns
    /// whether `msg` was one (handled or dropped because the list is
    /// gone); `false` for every other message. The caller flushes after,
    /// as for any event.
    pub fn dispatch_virtualizer(&self, msg: &wire::AppToDev) -> bool {
        use wire::AppToDev as M;
        let virtualizer = match msg {
            M::VirtualizerMountItem { virtualizer, .. }
            | M::VirtualizerReleaseItem { virtualizer, .. }
            | M::VirtualizerMeasuredSize { virtualizer, .. }
            | M::VirtualizerScrolled { virtualizer, .. }
            | M::VirtualizerStartReached { virtualizer }
            | M::VirtualizerAtEnd { virtualizer, .. } => *virtualizer,
            _ => return false,
        };
        // Closures are cloned out first: each may re-enter the recorder
        // (a row's realize records its subtree; an author callback writes
        // a signal whose effect records).
        let (callbacks, world, on_start_reached, on_at_end) = {
            let mut state = self.inner.borrow_mut();
            let Some(rec) = state.virtualizers.get_mut(&virtualizer) else {
                // The list went away while the message was in flight.
                return true;
            };
            if let M::VirtualizerScrolled { x, y, at_end, .. } = msg {
                rec.offset = (*x, *y);
                rec.at_end = *at_end;
            }
            (clone_callbacks(&rec.callbacks), rec.world, rec.on_start_reached.clone(), rec.on_at_end.clone())
        };
        let enter = |f: &mut dyn FnMut()| match world {
            Some(w) => w.enter(f),
            None => f(),
        };
        match msg {
            M::VirtualizerMountItem { index, key, slot, .. } => {
                let Some(index) = row_index_for(&callbacks, *index, *key) else {
                    // Neither the index nor the key is in the data any
                    // more. The data change that removed it is on its
                    // way to the client, whose backend releases the slot.
                    return true;
                };
                let mut mounted = None;
                enter(&mut || mounted = Some((callbacks.mount_item)(index)));
                let (child, scope) = mounted.expect("mount_item ran");
                let mut state = self.inner.borrow_mut();
                if let Some(rec) = state.virtualizers.get_mut(&virtualizer) {
                    rec.rows.insert(scope, child);
                }
                state.emit(Command::VirtualizerAttachItem {
                    virtualizer,
                    slot: *slot,
                    child,
                    scope: ScopeId(scope),
                });
            }
            M::VirtualizerReleaseItem { scope, .. } => {
                // The row's own teardown (its scope's cleanups) records
                // first; its nodes' release follows it on the wire.
                enter(&mut || (callbacks.release_item)(scope.0));
                let mut state = self.inner.borrow_mut();
                let row = state.virtualizers.get_mut(&virtualizer).and_then(|rec| rec.rows.remove(&scope.0));
                if let Some(row) = row {
                    state.queue_release_subtree(row);
                }
            }
            M::VirtualizerMeasuredSize { scope, size, .. } => (callbacks.set_measured_size)(scope.0, *size),
            M::VirtualizerScrolled { x, y, .. } => {
                if let Some(on_scroll) = &callbacks.on_scroll {
                    on_scroll(*x, *y);
                }
            }
            M::VirtualizerStartReached { .. } => {
                if let Some(f) = &on_start_reached {
                    f();
                }
            }
            M::VirtualizerAtEnd { at_end, .. } => {
                if let Some(f) = &on_at_end {
                    f(*at_end);
                }
            }
            _ => unreachable!("matched above"),
        }
        true
    }
}

/// `VirtualizerCallbacks` is a bundle of `Rc`s without a `Clone` impl.
fn clone_callbacks(c: &runtime_shared::VirtualizerCallbacks<NodeId>) -> runtime_shared::VirtualizerCallbacks<NodeId> {
    runtime_shared::VirtualizerCallbacks {
        item_count: c.item_count.clone(),
        item_key: c.item_key.clone(),
        item_size: c.item_size.clone(),
        measure_sizes: c.measure_sizes,
        mount_item: c.mount_item.clone(),
        release_item: c.release_item.clone(),
        set_measured_size: c.set_measured_size.clone(),
        on_scroll: c.on_scroll.clone(),
        item_changed: c.item_changed.clone(),
    }
}

/// A virtualizer's keys and sizes, as the wire carries them.
fn virtualizer_data(callbacks: &runtime_shared::VirtualizerCallbacks<NodeId>) -> (Vec<u64>, wire::WireItemSize) {
    let count = (callbacks.item_count)();
    let keys = (0..count).map(|i| (callbacks.item_key)(i)).collect();
    let sizes = (0..count).map(|i| (callbacks.item_size)(i)).collect();
    (keys, wire::WireItemSize { measured: callbacks.measure_sizes, sizes })
}

/// The index to mount for a client request: `index` while it still shows
/// `key`, else wherever `key` is now (the data moved while the request
/// was in flight), else `index` if it is still in range.
fn row_index_for(callbacks: &runtime_shared::VirtualizerCallbacks<NodeId>, index: usize, key: u64) -> Option<usize> {
    let count = (callbacks.item_count)();
    if index < count && (callbacks.item_key)(index) == key {
        return Some(index);
    }
    (0..count).find(|&i| (callbacks.item_key)(i) == key).or((index < count).then_some(index))
}

/// The node a dev-side [`VirtualizerHandle`] holds.
///
/// [`VirtualizerHandle`]: runtime_shared::primitives::virtualizer::VirtualizerHandle
struct WireVirtualizerNode {
    id: NodeId,
    state: std::rc::Weak<RefCell<RecorderState>>,
}

struct WireVirtualizerOps;

/// A scroll view's handle over the wire ([`WireRecordingBackend::
/// make_scroll_view_handle`]). It shares the virtualizer handle's node
/// type: an id and a weak recorder.
struct WireScrollViewOps;

impl runtime_shared::primitives::scroll_view::ScrollViewOps for WireScrollViewOps {
    fn scroll_to(&self, node: &dyn std::any::Any, x: f32, y: f32) {
        let Some(node) = node.downcast_ref::<WireVirtualizerNode>() else { return };
        if let Some(state) = node.state.upgrade() {
            state.borrow_mut().set_node_scroll(node.id, x, y);
        }
    }
}

impl WireVirtualizerOps {
    fn node(node: &dyn std::any::Any) -> Option<&WireVirtualizerNode> {
        node.downcast_ref::<WireVirtualizerNode>()
    }

    /// Emit `cmd` for a list that is still live.
    fn send(node: &dyn std::any::Any, cmd: impl FnOnce(NodeId) -> Command) {
        let Some(n) = Self::node(node) else { return };
        let Some(state) = n.state.upgrade() else { return };
        let mut state = state.borrow_mut();
        if state.virtualizers.contains_key(&n.id) {
            state.emit(cmd(n.id));
        }
    }

    fn read<R>(node: &dyn std::any::Any, default: R, f: impl FnOnce(&VirtualizerRec) -> R) -> R {
        let Some(n) = Self::node(node) else { return default };
        let Some(state) = n.state.upgrade() else { return default };
        let state = state.borrow();
        state.virtualizers.get(&n.id).map(f).unwrap_or(default)
    }
}

impl runtime_shared::primitives::virtualizer::VirtualizerOps for WireVirtualizerOps {
    fn scroll_to_index(&self, node: &dyn std::any::Any, index: usize) {
        Self::send(node, |node| Command::VirtualizerScrollToIndex { node, index });
    }

    fn scroll_offset(&self, node: &dyn std::any::Any) -> (f32, f32) {
        Self::read(node, (0.0, 0.0), |rec| rec.offset)
    }

    fn scroll_to(&self, node: &dyn std::any::Any, x: f32, y: f32) {
        Self::send(node, |node| Command::VirtualizerScrollTo { node, x, y });
    }

    fn scroll_to_end(&self, node: &dyn std::any::Any) {
        Self::send(node, |node| Command::VirtualizerScrollToEnd { node });
    }

    fn is_at_end(&self, node: &dyn std::any::Any) -> bool {
        Self::read(node, true, |rec| rec.at_end)
    }

    fn hold_leading(&self, node: &dyn std::any::Any, key: u64) {
        Self::send(node, |node| Command::VirtualizerHoldLeading { node, key });
    }
}

// ---------------------------------------------------------------------------
// Wire mappers for the new portal primitive's positioning enums.
// ---------------------------------------------------------------------------

fn token_entry_to_wire(entry: &runtime_shared::TokenEntry) -> wire::WireTokenEntry {
    wire::WireTokenEntry {
        name: entry.name.to_string(),
        value: token_value_to_wire(&entry.value),
    }
}

fn token_value_to_wire(value: &runtime_shared::TokenValue) -> wire::WireTokenValue {
    match value {
        runtime_shared::TokenValue::Color(c) => {
            wire::WireTokenValue::Color(wire::WireColor(c.0.clone()))
        }
        runtime_shared::TokenValue::Number(n) => wire::WireTokenValue::Number(*n),
        runtime_shared::TokenValue::Length(l) => {
            wire::WireTokenValue::Length(length_to_wire_token(*l))
        }
    }
}

fn length_to_wire_token(l: runtime_shared::Length) -> wire::WireLength {
    match l {
        runtime_shared::Length::Px(v) => wire::WireLength::Px(v),
        runtime_shared::Length::Percent(v) => wire::WireLength::Pct(v),
        runtime_shared::Length::Auto => wire::WireLength::Auto,
        // As in `convert_out::length_to_wire`: a `radius-pill` token
        // crosses as the pill and the client resolves it per box.
        runtime_shared::Length::Full => wire::WireLength::Full,
        runtime_shared::Length::FitContent => wire::WireLength::FitContent,
        runtime_shared::Length::Vw(v) => wire::WireLength::Vw(v),
        runtime_shared::Length::Vh(v) => wire::WireLength::Vh(v),
        runtime_shared::Length::Vmin(v) => wire::WireLength::Vmin(v),
        runtime_shared::Length::Vmax(v) => wire::WireLength::Vmax(v),
        runtime_shared::Length::Dvh(v) => wire::WireLength::Dvh(v),
        runtime_shared::Length::Svh(v) => wire::WireLength::Svh(v),
        runtime_shared::Length::Lvh(v) => wire::WireLength::Lvh(v),
    }
}

fn wire_viewport_placement(
    p: primitives::portal::ViewportPlacement,
) -> wire::WireViewportPlacement {
    match p {
        primitives::portal::ViewportPlacement::Center => wire::WireViewportPlacement::Center,
        primitives::portal::ViewportPlacement::Top => wire::WireViewportPlacement::Top,
        primitives::portal::ViewportPlacement::Bottom => wire::WireViewportPlacement::Bottom,
        primitives::portal::ViewportPlacement::Left => wire::WireViewportPlacement::Left,
        primitives::portal::ViewportPlacement::Right => wire::WireViewportPlacement::Right,
        primitives::portal::ViewportPlacement::FullScreen => {
            wire::WireViewportPlacement::FullScreen
        }
    }
}

/// A portal target on the wire. runtime-server can't track anchor rects
/// on the device (the anchor node id isn't carried in the type-erased
/// `AnchorTarget`), so an anchored one crosses with its side/align/offset
/// and the client centers it. Collision insets stay behind: nothing on the
/// client flips or clamps a centered portal.
fn wire_portal_target(portal: NodeId, target: primitives::portal::PortalTarget) -> wire::WirePortalTarget {
    match target {
        primitives::portal::PortalTarget::Viewport(placement) => {
            wire::WirePortalTarget::Viewport(wire_viewport_placement(placement))
        }
        primitives::portal::PortalTarget::Anchor { target: _, side, align, offset, collision_insets: _ } => {
            wire::WirePortalTarget::Anchor {
                node: portal,
                side: wire_element_side(side),
                align: wire_element_align(align),
                offset,
            }
        }
        primitives::portal::PortalTarget::Named(name) => wire::WirePortalTarget::Named(name.to_string()),
    }
}

/// `KeyboardAvoidBehavior` as `MarkKeyboardAvoiding` carries it.
fn keyboard_behavior_byte(behavior: runtime_shared::KeyboardAvoidBehavior) -> u8 {
    match behavior {
        runtime_shared::KeyboardAvoidBehavior::Padding => 0,
        runtime_shared::KeyboardAvoidBehavior::Translate => 1,
    }
}

fn wire_element_side(s: primitives::portal::ElementSide) -> wire::WireElementSide {
    match s {
        primitives::portal::ElementSide::Above => wire::WireElementSide::Above,
        primitives::portal::ElementSide::Below => wire::WireElementSide::Below,
        primitives::portal::ElementSide::Start => wire::WireElementSide::Start,
        primitives::portal::ElementSide::End => wire::WireElementSide::End,
    }
}

fn wire_element_align(a: primitives::portal::ElementAlign) -> wire::WireElementAlign {
    match a {
        primitives::portal::ElementAlign::Start => wire::WireElementAlign::Start,
        primitives::portal::ElementAlign::Center => wire::WireElementAlign::Center,
        primitives::portal::ElementAlign::End => wire::WireElementAlign::End,
    }
}


// ---------------------------------------------------------------------------
// App→Dev event dispatch helpers exposed on WireRecordingBackend.
// ---------------------------------------------------------------------------

impl WireRecordingBackend {
    /// Handle an `AppToDev::ScreenReleased { scope }` event from the
    /// client.
    ///
    /// No-op by design in the recorder model: the dev side owns screen
    /// lifecycle. Every navigator recording handler's dispatcher drives
    /// `release_screen` itself (swap on `Select`; stack on
    /// `Pop`/`Replace`/`Reset`), and the thin client reconstructs
    /// navigators as primitive layouts that never originate their own
    /// releases — a native back gesture round-trips as a `Pop` dispatch
    /// the dev side then services. The variant stays in the protocol for
    /// completeness (a future client that hosts a real native navigator
    /// could use it). Returns whether the event was consumed.
    pub fn handle_screen_released(&self, _scope: u64) -> bool {
        false
    }
}


#[cfg(test)]
mod length_token_tests {
    /// A `radius-pill` TOKEN reaches the client as the pill, like a
    /// literal pill does. The two converters are separate functions on
    /// separate paths (one records a style, one publishes the theme), so
    /// they can drift — see `convert_out`'s counterpart.
    #[test]
    fn a_pill_token_reaches_the_wire_as_a_pill() {
        // `matches!` rather than `assert_eq!`: `WireLength` is a
        // serialization type in another crate and derives no `PartialEq`.
        assert!(matches!(
            super::length_to_wire_token(runtime_shared::Length::Full),
            wire::WireLength::Full
        ));
        assert!(matches!(
            super::length_to_wire_token(runtime_shared::Length::Auto),
            wire::WireLength::Auto
        ));
    }
}
