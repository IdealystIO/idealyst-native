//! macOS backend implementation. AppKit-flavored.
//!
//! Mirrors the iOS backend's shape (Taffy-driven layout, per-view
//! layout-node map, intrinsic-size measurers) with AppKit primitives
//! and desktop idioms — cursor instead of touch, NSToolbar instead
//! of UINavigationController, NSSplitView for drawer-style layouts.
//!
//! See `docs/macos-backend-plan.md` for the design.

pub(crate) mod a11y;
pub(crate) mod app_state;
pub(crate) mod animated;
pub(crate) mod border;
pub(crate) mod button;
pub(crate) mod callbacks;
pub(crate) mod focus_view;
pub(crate) mod glyph_tint;
pub(crate) mod gradient;
pub(crate) mod graphics;
pub(crate) mod handles;
pub(crate) mod native_input;
pub(crate) mod icon;
pub(crate) mod image;
pub(crate) mod introspect;
pub(crate) mod keyboard;
pub(crate) mod node;
pub(crate) mod pending_focus;
pub(crate) mod pointer;
pub(crate) mod portal;
pub(crate) mod presence;
pub(crate) mod screenshot;
pub(crate) mod scroll_chain;
/// Box shadow (`StyleRules.shadow`). Mirrors the iOS shadow path so an
/// `Elevated` Card casts the same shadow on both Apple backends (Rule #7).
/// Owns the flipped-vs-not Y-sign
/// convention and the explicit `shadowPath` that keeps shadows off
/// CoreAnimation's offscreen-derivation path.
pub(crate) mod shadow;
pub(crate) mod sticky;
pub(crate) mod virtual_grid;
pub(crate) mod styled_text;
pub(crate) mod text_style;
pub(crate) mod transitions;
pub(crate) mod user_activity;
pub(crate) mod view;
pub(crate) mod virtualizer;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use runtime_shared::{Color, StateBits, StyleRules};
use objc2::rc::Retained;
use objc2::{msg_send, msg_send_id, ClassType};
use objc2_app_kit::{NSColor, NSTextField, NSView};
use objc2_foundation::{CGFloat, CGPoint, CGRect, CGSize, MainThreadMarker, NSObject, NSString};

use backend_apple_core::color::parse_color;

pub use node::MacosNode;
pub use view::FlippedView;

// =========================================================================
// MacosBackend
// =========================================================================

/// Registry entry for an external content-measured scroller (see the
/// `external_content_measures` field). `content` is the text label inside
/// the scroller's documentView container; `insets` is the live
/// (top, right, bottom, left) padding cell shared with the node's
/// measure_fn.
struct ExternalScrollerEntry {
    content: Retained<NSView>,
    insets: std::rc::Rc<std::cell::Cell<(f32, f32, f32, f32)>>,
}

pub struct MacosBackend {
    mtm: MainThreadMarker,
    host_root: Option<Retained<NSView>>,
    /// One-shot latch for enabling the host window's key-view loop (Tab focus
    /// traversal). The window isn't reachable at `new()` — the host's
    /// `setContentView:` wires `host_root.window` only just before the first
    /// render — so we enable it lazily on the first layout pass that sees a
    /// non-nil window, then never again. Without this, AppKit's key-view ring is
    /// empty and Tab out of a text field is a no-op (the reported "Field doesn't
    /// jump to the next element" bug).
    key_view_loop_enabled: bool,
    /// Parallel layout tree. Same shape as iOS — every NSView pointer
    /// maps to a Taffy node; `finish()` runs `compute(host_bounds)`
    /// and walks the map to assign `frame` on every registered view.
    pub(crate) layout: runtime_layout::LayoutTree,
    /// Map from view pointer → (retained NSView, layout node).
    /// Retained explicitly so views that aren't yet attached to the
    /// host (e.g. mid-build) survive the layout walk.
    pub(crate) view_to_layout:
        HashMap<usize, (Retained<NSView>, runtime_layout::LayoutNode)>,
    /// `view_to_layout` reversed: layout node → view pointer. The
    /// apply-frames pass walks the layout tree from the root and finds
    /// each node's view here, so a pass costs O(views on screen) and not
    /// O(every registered view, cached off-screen screens included).
    /// Changed only through `register_view_layout` /
    /// `unregister_view_layout`, which keep the three maps in step.
    layout_to_view: HashMap<runtime_layout::LayoutNode, usize>,
    /// The registered views that are `NSScrollView`s, by pointer:
    /// `sync_scroll_document_views` visits these and nothing else. A
    /// view's class never changes, so it is checked once, at registration.
    scroll_view_keys: std::collections::HashSet<usize>,
    /// Last frame (origin + size, the percent-translate offset included)
    /// applied to each view by the apply-frames pass, keyed by view pointer.
    /// The pass skips `setFrame:` + `sync_view_after_frame` for any view whose
    /// computed frame is unchanged since the previous pass — so a reactive event
    /// that reflows one subtree re-frames only that subtree, not all N views on
    /// screen. This matches the browser reflowing only the changed box, and
    /// fixes the O(all-views) per-event cost that made large screens (e.g. the
    /// 3856-view "All Components" page) freeze ~250 ms on every interaction on
    /// macOS while web stayed smooth.
    ///
    /// Correctness rests on one invariant: a view in the active tree has its
    /// frame written ONLY by this pass, and every `sync_view_after_frame` step
    /// (gradient/icon sublayer resize, deferred corner radius, percent
    /// transform, container-query feed) is SIZE-dependent — so an unchanged
    /// frame means an unchanged result. `apply_style` applies those visuals
    /// immediately for mounted (non-zero-bounds) views and only defers at 0×0
    /// mount, which the first pass (empty cache → applies all) covers. Evicted
    /// on (re)registration in `layout_for_view` so a recycled NSView pointer can
    /// never inherit a freed view's cached frame.
    ///
    /// `shadow::sync_shadow_path` is the one step that is not purely
    /// size-dependent — it also re-parents a clipped view's sibling shadow
    /// layer, which `remove_child` deliberately unparents. That stays correct
    /// because a reparent is a remove followed by an insert, and `remove_child`
    /// / `clear_children` evict this cache for the departing view, so the next
    /// pass re-applies unconditionally even if the frame is bit-identical in
    /// the new parent. Don't drop those evictions.
    pub(crate) last_applied_frame: HashMap<usize, (f64, f64, f64, f64)>,
    /// Per-Label text-measure signature (font / line-height / padding — the
    /// inputs to a label's intrinsic size), keyed by view pointer. `apply_style`
    /// only re-marks a label dirty + schedules a layout pass when this signature
    /// changes; a paint-only restyle (e.g. a `:hover` color swap arriving on
    /// every mouse-enter as content scrolls under the cursor) leaves it
    /// unchanged and is skipped. See `apply_style`. Cleared when the view is
    /// deregistered.
    pub(crate) text_measure_sig: HashMap<usize, u64>,
    /// Process-registered custom fonts + per-`Typeface` lookup table.
    /// Same shape as iOS — driven by `register_asset` / `register_typeface`.
    /// Read by the text-style applier when constructing NSFont.
    pub(crate) font_registry: backend_apple_core::font::FontRegistry,
    /// Strong refs to retained Obj-C objects we own (callback targets,
    /// gesture recognizers, observers). Kept alive for the backend's
    /// lifetime so they outlive any closures they back.
    #[allow(dead_code)]
    callback_targets: Vec<Retained<NSObject>>,
    /// The `on_end_reached` observer of each scroller that has one, keyed by
    /// the scroll view's pointer, for a live `end_reached_threshold`.
    end_observers: HashMap<usize, Retained<callbacks::EndReachObserverTarget>>,
    /// The app-level keyboard source installed by `set_keyboard_sink`: the
    /// `NSEvent` local monitor (key down / key up / flags changed) and the
    /// focus-loss notification observers. Torn down (monitor removed,
    /// observers unregistered) when the sink is cleared. See
    /// `imp/keyboard.rs`.
    app_keyboard: Option<keyboard::AppKeyboard>,
    /// The app-level pointer source installed by `set_pointer_sink`: the
    /// `NSEvent` mouse monitor, the focus-loss observers and the host
    /// window's saved `acceptsMouseMovedEvents`. Torn down (monitor
    /// removed, lock released, cursor shown) when the sink is cleared. See
    /// `imp/pointer.rs`.
    pub(crate) app_pointer: Option<pointer::AppPointer>,
    /// App-situation observers (focus / visibility / reduce-motion,
    /// `imp/app_state.rs`), installed once per boot. Held for the backend's
    /// lifetime; replacing them drops (and so unregisters) the old set.
    app_state_observers: Vec<Retained<NSObject>>,
    /// `NSApp.effectiveAppearance`'s key-value observation, which follows
    /// the system's light / dark switch (`imp/app_state.rs`). Dropping it
    /// removes the observer.
    appearance_observer: Option<callbacks::KeyValueObservation>,
    /// The app-wide user-activity monitor (`imp/user_activity.rs`),
    /// installed once per boot. Dropping it (with the backend, or on a
    /// re-install) removes the `NSEvent` monitor.
    user_activity: Option<user_activity::UserActivitySource>,
    /// Per-view cached animation state. Keyed by view pointer;
    /// holds the translate/scale/rotate components so writing one
    /// doesn't destroy the others (CALayer's `transform` is a single
    /// matrix). Mirrors the iOS `animated_states` map.
    pub(crate) animated_states: animated::AnimatedStateMap,
    /// `Position::Sticky` bookkeeping: scroll view → registered sticky
    /// children + the clip-view bounds-change observer that reticks
    /// them. Mirrors iOS `sticky_registry`.
    pub(crate) sticky_registry: sticky::StickyRegistry,
    /// Sticky views whose `apply_style` ran before `insert` gave them a
    /// scroll ancestor (realize styles a node before inserting it). `insert` retries these;
    /// value = the per-axis pin thresholds. Mirrors iOS
    /// `pending_sticky`.
    pub(crate) pending_sticky: HashMap<usize, runtime_shared::sticky::StickyInsets>,
    /// `virtual_grid` instances, keyed by their scroller's pointer.
    pub(crate) virtual_grid_registry: virtual_grid::GridRegistry,
    /// Per-view cached gradient state. Keyed by view pointer; holds
    /// the gradient `CAGradientLayer` retained handle plus the
    /// current sRGB stop colors so `AnimProp::GradientStopColor(idx)`
    /// can rewrite a single stop without rebuilding the sublayer.
    pub(crate) gradient_states: HashMap<usize, gradient::GradientState>,
    /// Views hidden for `display: none`, keyed by view pointer. See
    /// `runtime_shared::display_none`: only these are ever un-hidden, so a
    /// portal container hidden behind another screen stays hidden.
    pub(crate) display_none: runtime_shared::DisplayNoneTracker<usize>,
    /// Icons and spinners, keyed by view pointer: whether each one's tint
    /// is its `color` prop or its own style's `color`
    /// (`runtime_shared::glyph_tint`), painted by `glyph_tint::paint`.
    pub(crate) glyph_tints: runtime_shared::GlyphTints<usize>,
    /// Styled-text labels (`create_styled_text_impl`), keyed by view
    /// pointer. Holds the run list + last paragraph style so `apply_style`
    /// and `update_styled_text` can re-realize the attributed string with
    /// base + deltas merged. Evicted on pointer reuse in `layout_for_view`
    /// (same recycling defense as `external_content_measures`).
    pub(crate) styled_texts: HashMap<usize, styled_text::StyledTextEntry>,
    /// External single-axis scrollers (SDK leaves like `codeblock`) keyed by
    /// scroll-view pointer. `apply_style` diverts the author's `padding_*`
    /// on these nodes to the content's offset inside the scroller's
    /// documentView container — the padding scrolls WITH the content, so
    /// text sits inset at rest and reaches the node's own edge mid-scroll
    /// (web's `<pre> { padding }` observable model). Taffy padding would
    /// instead inset + clip the scroll viewport itself. The measure_fn
    /// reads the same live inset cell so the box accounts for the padding
    /// exactly once. Populated by
    /// [`Self::install_external_content_measure`]; cleaned in
    /// `release_external`.
    external_content_measures: HashMap<usize, ExternalScrollerEntry>,
    /// An external scroller's content font: the base text style its SDK
    /// registered ([`Self::set_external_content_font`]) and the font facets
    /// last set on the content. `apply_style` layers the author's font
    /// facets over the base (`StyleRules::typography_over`) and sets the
    /// result on the content label, as it diverts padding to the content's
    /// offset: the author styles the scroller, the text lives in the label,
    /// and a native label inherits nothing from the view around it.
    external_content_fonts: HashMap<usize, (StyleRules, Option<StyleRules>)>,
    /// Decoded `NSImage` cache keyed by `AssetId`. Populated by
    /// `register_asset` for `AssetTag::Image`; queried by
    /// `create_image` / `update_image_src` when the framework hands
    /// us an `asset://{id}` src.
    pub(crate) image_cache: image::ImageCache,
    /// Per-virtualizer side state. NSCollectionView's `dataSource`
    /// and `delegate` are weak refs, so the data source needs to
    /// outlive the collection view via this map. Keyed by the
    /// outer NSScrollView's pointer (the mountable node).
    /// `release_virtualizer` removes the entry; on map removal the
    /// data source's Retained drops + the underlying Objective-C
    /// release count goes to zero.
    pub(crate) virtualizer_instances:
        HashMap<usize, virtualizer::VirtualizerInstance>,
    /// screen_recorder `PrivateLayer` overlay windows, keyed by their
    /// content view's pointer → the borderless `NSWindow` that hosts it.
    /// Mirrors iOS's `detached_window_roots`. Two jobs:
    ///   1. Keeps the `NSWindow` retained for the overlay's lifetime (a
    ///      child window is otherwise only weakly held by its parent).
    ///   2. `insert` / `clear_children` consult it to SKIP the native
    ///      reparent: realize's `insert` would otherwise yank the
    ///      content view out of its own (capture-excludable) window and
    ///      into the main recorded tree.
    /// The content view is also registered as a Taffy root sized to the
    /// window, so the layout pass lays the toolbar out inside it.
    pub(crate) detached_window_roots:
        HashMap<usize, Retained<objc2_app_kit::NSWindow>>,
    /// View-pointer keys of `create_portal` content views. A portal mounts
    /// itself into the host window's content view and is its OWN Taffy root, so
    /// (mirroring iOS's `portal_instances`) `insert` must SKIP realize's
    /// attempt to reparent it into the surrounding tree — otherwise the overlay
    /// renders inline at the declaration site (e.g. a Modal landing at the bottom
    /// of a Settings list with no backdrop). The layout pass computes each against
    /// the viewport so a FullScreen portal fills the window.
    ///
    /// The value is the container's target-derived layout rules
    /// (`portal_container_style` / `portal::container_style_for_anchor`).
    /// `apply_style` lays the portal prim's own `style` OVER them rather
    /// than replacing them: `LayoutTree::set_style` resets an unset
    /// `justify_content` to `FlexStart`, so a click-through overlay's
    /// pointer-events-only style would otherwise wipe a `Bottom` placement and
    /// pull the content to the top of the window.
    pub(crate) portal_roots: HashMap<usize, StyleRules>,
    /// Mount sequence of each portal container (same key as
    /// `portal_roots`): the "tree order" `view::order_portals_in_host`
    /// falls back to on a `z_index` tie — the order web appends portal
    /// roots. `next_portal_seq` hands them out.
    pub(crate) portal_mount_seq: HashMap<usize, u64>,
    pub(crate) next_portal_seq: u64,
    /// Per-ANCHORED-portal state, keyed by the container view pointer (the
    /// same key as in `portal_roots`). Only anchored portals (tooltip /
    /// popover / dropdown) get an entry — it carries the anchor descriptor
    /// and the live `raf_loop` tracker that re-pins the content child to its
    /// trigger each frame. Viewport portals (Modal, sheets) need no entry;
    /// their content is placed by the container's flex style. Mirrors the
    /// anchored half of iOS's `portal_instances`.
    pub(crate) portal_instances: portal::PortalInstances,
    /// Layout node of the top-of-tree root, stashed by `finish` so a
    /// post-mount `schedule_layout_pass()` can recompute from it without
    /// the `root: Node` argument `finish` receives. `finish` runs exactly
    /// once at mount (after the build); reactive
    /// Effects that resize a node afterwards have no `root` to hand us, so
    /// we remember it here. `None` until the first `finish`.
    pub(crate) root_layout: Option<runtime_layout::LayoutNode>,
}

// =========================================================================
// Global self-handle — lets navigator/drawer dispatch closures
// schedule a layout pass after they mount new screens. Mirrors the
// iOS pattern; populated by `install_global_self` after the host
// wraps the backend in Rc<RefCell<>>.
// =========================================================================

/// Process-global registry of the `windowNumber`s of every live
/// `PrivateLayer` overlay `NSWindow`. The `screen-recorder` SDK's
/// ScreenCaptureKit capture path reads this (via [`private_layer_window_ids`])
/// to match each id against an `SCWindow.windowID` and exclude the overlay
/// from the recording — otherwise the recorded preview shows itself (a
/// feedback mirror).
///
/// A *process-global* `Mutex<Vec<i64>>` rather than a `MacosBackend` field
/// because the capture SDK is a separate crate that doesn't borrow the
/// backend; it needs a stand-alone accessor it can call from its async
/// `start`. `create_private_layer_window` inserts on build,
/// `release_private_layer_window` removes on teardown, so the set always
/// reflects the live overlays.
///
/// `windowNumber` is an `NSInteger` (isize); stored as `i64` to match
/// `SCWindow.windowID`'s `CGWindowID` domain when the SDK compares them.
static PRIVATE_LAYER_WINDOW_IDS: std::sync::Mutex<Vec<i64>> = std::sync::Mutex::new(Vec::new());

/// The `windowNumber`s of every live `PrivateLayer` overlay window. The
/// `screen-recorder` macOS capture backend passes these to
/// `SCContentFilter(excludingWindows:)` (matched against
/// `SCWindow.windowID`) so the overlay is omitted from the recording.
/// Returns an empty vec when no overlay is mounted.
pub fn private_layer_window_ids() -> Vec<i64> {
    PRIVATE_LAYER_WINDOW_IDS
        .lock()
        .map(|v| v.clone())
        .unwrap_or_default()
}

thread_local! {
    static MACOS_BACKEND_SELF: RefCell<Option<std::rc::Weak<RefCell<MacosBackend>>>> =
        const { RefCell::new(None) };

    /// Coalescing flag for [`schedule_layout_pass`]: set when a deferred
    /// layout pass is queued but not yet fired. A reactive batch that calls
    /// `apply_style` on many resized nodes posts ONE pass, not N — the flag
    /// is claimed by the first caller and cleared when the microtask runs.
    /// Mirrors iOS's `LAYOUT_PASS_QUEUED`.
    static LAYOUT_PASS_QUEUED: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };

    /// Depth of in-flight navigator screen-swap coalescing windows (see
    /// [`coalesce_layout_passes`]). While > 0, [`run_pending_layout_pass`]
    /// suppresses the idle hook's mid-swap full-tree flushes — the swap leaves
    /// the `LAYOUT_PASS_QUEUED` flag armed and runs ONE pass when the guard ends.
    static LAYOUT_COALESCE_DEPTH: std::cell::Cell<u32> =
        const { std::cell::Cell::new(0) };

    /// Profiling (§6): set `IDEALYST_LAYOUT_TRACE=1` to log every layout pass
    /// that actually runs (origin, duration, running totals) plus how many
    /// times the reactive-idle hook fired. The smoking gun for an O(N²)
    /// regression is many *real* passes (not early-returns) inside one
    /// interaction. Read once, cached — zero cost when unset.
    static LAYOUT_TRACE: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
    static PASS_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static IDLE_FIRE_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };

    /// Last viewport size mirrored into `runtime_shared::set_viewport_size`, so
    /// `finish` schedules exactly one deferred mirror per actual change and
    /// none in the steady state (unchanged bounds every paint). See the long
    /// comment at the call site in `finish` for why the mirror is deferred.
    static LAST_MIRRORED_VIEWPORT: std::cell::Cell<Option<(f32, f32)>> =
        const { std::cell::Cell::new(None) };
}

/// Run `f` against the installed global backend. Quietly no-ops when
/// no backend is installed, it has been torn down, or it is already
/// borrowed (the in-flight call sees fresh state on its next event).
/// Same access pattern as [`set_animated_f32`] below; used by callback
/// targets (sticky scroll observers) that fire outside any framework
/// borrow.
pub(crate) fn with_backend(f: impl FnOnce(&mut MacosBackend)) {
    let weak = MACOS_BACKEND_SELF.with(|s| s.borrow().clone());
    let Some(weak) = weak else { return };
    let Some(rc) = weak.upgrade() else { return };
    let borrow = rc.try_borrow_mut();
    if let Ok(mut b) = borrow {
        f(&mut b);
    }
}

/// Whether the installed backend is borrowed: work that borrows it itself
/// (mounting a `virtual_grid` cell) must wait.
pub(crate) fn backend_is_borrowed() -> bool {
    let rc = MACOS_BACKEND_SELF.with(|s| s.borrow().clone()).and_then(|weak| weak.upgrade());
    rc.is_some_and(|rc| rc.try_borrow_mut().is_err())
}

/// Install the backend's self-reference. Hosts call this once after
/// wrapping the backend in `Rc<RefCell<>>` so navigator-side closures
/// can reach back into the backend without capturing it directly.
pub fn install_global_self(weak: std::rc::Weak<RefCell<MacosBackend>>) {
    MACOS_BACKEND_SELF.with(|s| {
        *s.borrow_mut() = Some(weak);
    });
    // Drain a queued layout pass before this turn's Core Animation commit, so
    // views inserted by an update off a timer or a future are laid out in the
    // commit that first shows them. See `backend_apple_core::pre_commit`, and
    // `schedule_layout_pass` for the block that remains the guarantee of progress.
    backend_apple_core::pre_commit::install_pre_commit_hook(drain_queued_layout_pass);
    // Flush a coalesced layout pass when a reactive mutation window closes.
    // A scene flush does not open one, so this covers only the mutations that
    // do. No-op when nothing's pending, so it's cheap on every update.
    runtime_shared::install_reactive_idle_hook(std::rc::Rc::new(|| {
        if layout_trace_enabled() {
            IDLE_FIRE_COUNT.with(|c| c.set(c.get() + 1));
        }
        flush_pending_layout_pass();
    }));
}

/// Push a scalar animation property update to `node` on the
/// installed global backend. The cross-platform animation system's
/// per-frame subscribers reach the macOS backend through this —
/// same shape as the iOS backend's routing.
///
/// Quietly no-ops if no backend is installed yet (pre-render) or
/// the install has been dropped (post-teardown), or if the backend
/// is already borrowed (the in-flight Rust call will see the new
/// value on its next frame).
pub fn set_animated_f32(
    node: &MacosNode,
    prop: runtime_shared::animation::AnimProp,
    value: f32,
) {
    let weak = MACOS_BACKEND_SELF.with(|s| s.borrow().clone());
    let Some(weak) = weak else { return };
    let Some(rc) = weak.upgrade() else { return };
    // Bind the try_borrow_mut result to a let so its temp drops
    // before `rc`. Without the binding, the if-let's scrutinee
    // outlives `rc` per the new borrow rules.
    let borrow = rc.try_borrow_mut();
    if let Ok(mut b) = borrow {
        b.set_animated_f32_impl(node, prop, value);
    }
}

/// Color-family counterpart of [`set_animated_f32`]. Routes through
/// the global backend's `set_animated_color`.
pub fn set_animated_color(
    node: &MacosNode,
    prop: runtime_shared::animation::AnimProp,
    value: [f32; 4],
) {
    let weak = MACOS_BACKEND_SELF.with(|s| s.borrow().clone());
    let Some(weak) = weak else { return };
    let Some(rc) = weak.upgrade() else { return };
    let borrow = rc.try_borrow_mut();
    if let Ok(mut b) = borrow {
        b.set_animated_color_impl(node, prop, value);
    }
}

/// Re-enter the globally-installed backend from a deferred closure
/// (microtask, NSTimer callback, NotificationCenter observer, …).
/// Used by SDK leaves (drawer/stack/tab navigator handlers) whose
/// per-frame work needs `&mut MacosBackend` but runs outside the
/// framework's borrow window.
///
/// Quietly no-ops if no backend is installed (pre-render), if the
/// install has been dropped (post-teardown), or if the backend is
/// already borrowed (call site re-entered itself; the outer borrow
/// will complete its own work).
///
/// Mirrors `backend_terminal::with_global_backend` and
/// `backend_ios::with_backend`.
pub fn with_global_backend<F: FnOnce(&mut MacosBackend)>(f: F) {
    let weak = MACOS_BACKEND_SELF.with(|s| s.borrow().clone());
    let Some(weak) = weak else { return };
    let Some(rc) = weak.upgrade() else { return };
    let borrow = rc.try_borrow_mut();
    if let Ok(mut b) = borrow {
        f(&mut *b);
    }
}

/// Queue a coalesced, deferred layout pass on the globally-installed backend.
///
/// `finish` lays the tree out once, at mount. Reactive Effects that
/// resize a node afterwards (a `when`/reactive-style toggle growing a collapsed
/// `0×0` box to its real size — e.g. the whiteboard-demo recording preview)
/// push the new size into Taffy via `apply_style` but have no way to drive a
/// recompute; the NSView keeps its stale frame and the change is invisible.
/// This schedules `run_layout_pass_global` for the next main-loop turn so the
/// updated Taffy tree is committed to the view hierarchy.
///
/// Coalesced via `LAYOUT_PASS_QUEUED`: a reactive batch touching N nodes (or
/// inserting N rows) posts exactly one pass.
///
/// Three drains, and the first two are the whole story for flicker-free
/// dynamic updates:
///
/// 1. **[`flush_pending_layout_pass`] — synchronous, before paint.** The
///    macOS event dispatch (e.g. a Pressable mouse-up in `make_tap_handler`)
///    calls it right after the user handler returns — i.e. after the reactive
///    flush + all its `insert`s, but still inside the same run-loop turn,
///    BEFORE AppKit commits + displays. So freshly-inserted rows are sized
///    before they're ever painted. This is the path tree expand/collapse takes.
///
/// 2. **[`drain_queued_layout_pass`] — a run-loop observer, before the commit.**
///    Updates NOT driven by a macOS event (timers, async, the inspector's own
///    poll) have nothing to call path 1. The observer is ordered ahead of Core
///    Animation's commit, so their views are sized in the commit that first
///    shows them. Off the main queue, a block alone would race that commit: a
///    run loop that has just drained the queue goes straight to `BeforeWaiting`.
///
/// 3. **`schedule_microtask` — next turn.** The guarantee of progress: an
///    observer fires only while the run loop turns, and a pass queued from
///    inside the commit phase arrives after this turn's observer.
///
/// All three drain the same coalescing flag, so whichever runs first wins and
/// the others no-op — never a double pass. Deferring (vs. running inline here) is
/// also required because `with_global_backend`'s `try_borrow_mut` would bail
/// while the framework still holds the backend mid-`apply_style`/`insert`.
/// Whether a coalesced layout pass is armed and not yet run. For the
/// tests that pin what must NOT arm one (`virtual_grid::queue_sync`).
#[cfg(test)]
pub(crate) fn layout_pass_is_queued() -> bool {
    LAYOUT_PASS_QUEUED.with(|q| q.get())
}

/// macOS's spinner has no explicit "large" variant, so `Large` is `Regular`.
fn activity_indicator_control_size(
    size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize,
) -> objc2_app_kit::NSControlSize {
    use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
    match size {
        ActivityIndicatorSize::Small => objc2_app_kit::NSControlSize::Small,
        ActivityIndicatorSize::Large => objc2_app_kit::NSControlSize::Regular,
    }
}

pub fn schedule_layout_pass() {
    let should_post = LAYOUT_PASS_QUEUED
        .with(|q| crate::layout_policy::claim_coalesced_pass(q));
    if !should_post {
        return;
    }
    runtime_shared::schedule_microtask(|| {
        run_pending_layout_pass("microtask");
    });
}

/// Synchronously run the coalesced layout pass if one is queued, NOW. Called
/// from the macOS event dispatch after a user handler returns (see
/// `make_tap_handler`) so an insert triggered by that event is laid out before
/// the turn's paint — no "rows snap from the top" flicker. No-op when nothing
/// is queued (the common case for a click that didn't mutate the tree). Safe:
/// runs outside any `apply_style`/`insert` borrow (the handler has returned).
pub fn flush_pending_layout_pass() {
    run_pending_layout_pass("event-flush");
}

/// The pre-commit drain (see [`schedule_layout_pass`]). Fires on every run-loop
/// turn, so it bails on the flag reads. A nested run loop can turn while the
/// backend is borrowed, and the pass could not take the borrow; the flag stays
/// armed for the next turn rather than being spent on a pass that never ran.
///
/// After the pass, transforms written to layers AppKit has not parented yet
/// are restored over AppKit's layer-tree build, so a view placed by a
/// transform as it mounts shows there in its first commit
/// (`animated::restore_transforms_awaiting_layer_tree`). That runs after the
/// pass because the pass's `sync_transform_after_layout` records views too.
fn drain_queued_layout_pass() {
    let pass_queued = LAYOUT_PASS_QUEUED.with(|q| q.get());
    if !pass_queued && !animated::transforms_await_layer_tree() {
        return;
    }
    let backend_free = MACOS_BACKEND_SELF
        .with(|s| s.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .is_some_and(|rc| rc.try_borrow_mut().is_ok());
    if !backend_free {
        return;
    }
    if pass_queued {
        run_pending_layout_pass("pre-commit");
    }
    animated::restore_transforms_awaiting_layer_tree();
}

/// RAII guard that coalesces every layout pass a navigator screen-swap would
/// otherwise trigger into ONE pass.
///
/// A drawer/stack/tab screen swap builds the incoming screen's whole subtree —
/// crossing one reactive-window boundary per `attach_style` effect first-run —
/// and then, after `active_changed`, fans `active_route` out to every sidebar
/// item. The macOS reactive-idle hook ([`install_global_self`]) flushes a
/// *full-tree* layout pass at each boundary whose `LAYOUT_PASS_QUEUED` flag is
/// armed, so without this guard a single navigation fires 4–9+ redundant full
/// passes (~15–20ms each, one even nested *inside* an effect's first run).
///
/// Holding this guard across the swap suppresses those mid-swap flushes (the
/// flag stays armed; see [`run_pending_layout_pass`]). When the outermost guard
/// drops it runs exactly one coalesced pass, capturing the build + insert + the
/// `active_route` fan-out together. The swap's own immediate
/// [`MacosBackend::run_layout_pass_now`] still lays the new screen out before
/// paint (no flash); this guard removes the *redundant* extra passes around it.
#[must_use = "the guard must be held across the screen-swap; dropping it immediately defeats coalescing"]
pub struct LayoutCoalesceGuard(());

/// Open a layout-coalescing window for a navigator screen-swap. Hold the
/// returned guard across `mount_screen` + `insert` + the post-swap
/// `active_changed` fan-out. See [`LayoutCoalesceGuard`].
pub fn coalesce_layout_passes() -> LayoutCoalesceGuard {
    LAYOUT_COALESCE_DEPTH.with(|d| d.set(d.get() + 1));
    LayoutCoalesceGuard(())
}

impl Drop for LayoutCoalesceGuard {
    fn drop(&mut self) {
        let depth = LAYOUT_COALESCE_DEPTH.with(|d| {
            let n = d.get().saturating_sub(1);
            d.set(n);
            n
        });
        // Outermost swap window closed: run the single coalesced pass now (it
        // clears the flag first, so a re-arm during the pass still fires after).
        // No-op if nothing armed it.
        if depth == 0 {
            run_pending_layout_pass("nav-coalesced");
        }
    }
}

/// Times the rest of its scope as a `layout_*` phase under `debug-stats`,
/// so `IDEALYST_LAYOUT_TRACE` splits a whole pass, not only the compute.
/// An empty struct otherwise.
struct PassPhase {
    #[cfg(feature = "debug-stats")]
    phase: &'static str,
    #[cfg(feature = "debug-stats")]
    start: u64,
}

impl PassPhase {
    #[allow(unused_variables)]
    fn start(phase: &'static str) -> Self {
        PassPhase {
            #[cfg(feature = "debug-stats")]
            phase,
            #[cfg(feature = "debug-stats")]
            start: runtime_shared::debug::now_micros(),
        }
    }
}

#[cfg(feature = "debug-stats")]
impl Drop for PassPhase {
    fn drop(&mut self) {
        runtime_shared::debug::record_apply_phase(
            self.phase,
            runtime_shared::debug::now_micros().saturating_sub(self.start),
        );
    }
}

/// Cached read of `IDEALYST_LAYOUT_TRACE` (§6 profiling toggle). Returns
/// `false` unless the env var is set to a non-empty, non-`0` value.
fn layout_trace_enabled() -> bool {
    LAYOUT_TRACE.with(|c| match c.get() {
        Some(v) => v,
        None => {
            let v = std::env::var("IDEALYST_LAYOUT_TRACE")
                .map(|s| !s.is_empty() && s != "0")
                .unwrap_or(false);
            c.set(Some(v));
            v
        }
    })
}

/// Shared drain for both [`schedule_layout_pass`]'s microtask and
/// [`flush_pending_layout_pass`]. Clears the coalescing flag BEFORE running so
/// a `schedule_layout_pass` arriving during the pass re-arms and fires again
/// (post-layout state this pass couldn't capture). `catch_unwind` + `abort`
/// because the microtask path crosses libdispatch (C) where a Rust unwind is
/// UB; per the crash-loud policy we log + abort rather than continue half-
/// applied.
fn run_pending_layout_pass(origin: &str) {
    // Suppressed while a navigator screen-swap is coalescing: the swap crosses
    // many reactive-window boundaries building the incoming screen, and the idle
    // hook would otherwise fire a full-tree pass at each. Leave the flag armed —
    // the swap's `LayoutCoalesceGuard` runs ONE pass when it ends.
    if crate::layout_policy::coalesced_swap_suppresses_pass(
        LAYOUT_COALESCE_DEPTH.with(|d| d.get()),
    ) {
        return;
    }
    if !LAYOUT_PASS_QUEUED.with(|q| q.get()) {
        return;
    }
    LAYOUT_PASS_QUEUED.with(|q| crate::layout_policy::release_coalesced_pass(q));
    let trace = layout_trace_enabled();
    let started = if trace { Some(std::time::Instant::now()) } else { None };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_global_backend(|b| b.run_layout_pass_global());
        let drain_started = if trace { Some(std::time::Instant::now()) } else { None };
        // The pass queued the grids' cell mounts and releases but could
        // not run them: both re-enter the backend, and
        // `with_global_backend` held the borrow for the whole pass. It
        // has returned here — see `virtual_grid::PENDING`.
        virtual_grid::drain_pending();
        if let Some(t) = drain_started {
            eprintln!("[layout-trace] grid cell mounts {:.2}ms", t.elapsed().as_secs_f64() * 1000.0);
        }
        // Work that waited for this geometry (a navigator's scroll
        // restore: `NSClipView` clamps to the document size it has, which
        // only now is the new screen's). Outside the backend borrow, which
        // it re-enters.
        runtime_shared::after_layout::run_queued();
    }));
    if let Some(started) = started {
        let n = PASS_COUNT.with(|c| {
            let n = c.get() + 1;
            c.set(n);
            n
        });
        let fires = IDLE_FIRE_COUNT.with(|c| c.get());
        eprintln!(
            "[layout-trace] pass #{n} ({origin}) {:.2}ms — idle-fires so far this run: {fires}",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    if let Err(payload) = result {
        let msg = payload
            .downcast_ref::<String>()
            .map(|s| s.as_str())
            .or_else(|| payload.downcast_ref::<&'static str>().copied())
            .unwrap_or("<non-string panic payload>");
        backend_apple_core::apple_log(&format!("RUST PANIC crossing macOS layout-pass {origin}: {msg} — aborting"));
        std::process::abort();
    }
}

// =========================================================================
// Construction + host wiring
// =========================================================================



impl MacosBackend {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let mut backend = Self {
            mtm,
            host_root: None,
            key_view_loop_enabled: false,
            layout: runtime_layout::LayoutTree::new(),
            view_to_layout: HashMap::new(),
            layout_to_view: HashMap::new(),
            scroll_view_keys: std::collections::HashSet::new(),
            last_applied_frame: HashMap::new(),
            text_measure_sig: HashMap::new(),
            font_registry: backend_apple_core::font::FontRegistry::new(),
            callback_targets: Vec::new(),
            end_observers: HashMap::new(),
            app_keyboard: None,
            app_pointer: None,
            app_state_observers: Vec::new(),
            appearance_observer: None,
            user_activity: None,
            animated_states: HashMap::new(),
            sticky_registry: HashMap::new(),
            pending_sticky: HashMap::new(),
            virtual_grid_registry: HashMap::new(),
            gradient_states: HashMap::new(),
            display_none: runtime_shared::DisplayNoneTracker::new(),
            glyph_tints: runtime_shared::GlyphTints::new(),
            styled_texts: HashMap::new(),
            external_content_measures: HashMap::new(),
            external_content_fonts: HashMap::new(),
            image_cache: HashMap::new(),
            virtualizer_instances: HashMap::new(),
            detached_window_roots: HashMap::new(),
            portal_roots: HashMap::new(),
            portal_mount_seq: HashMap::new(),
            next_portal_seq: 0,
            portal_instances: HashMap::new(),
            root_layout: None,
        };
        backend
    }

    /// `set_measure_fn`, with the measure's calls timed under `phase` when
    /// `debug-stats` is on, so `IDEALYST_LAYOUT_TRACE` splits measure time
    /// by kind of view.
    fn set_timed_measure_fn(
        &mut self,
        phase: &'static str,
        layout: runtime_layout::LayoutNode,
        f: runtime_layout::MeasureFn,
    ) {
        #[cfg(feature = "debug-stats")]
        let f: runtime_layout::MeasureFn = Rc::new(move |known, available| {
            let start = runtime_shared::debug::now_micros();
            let size = f(known, available);
            runtime_shared::debug::record_apply_phase(
                phase,
                runtime_shared::debug::now_micros().saturating_sub(start),
            );
            size
        });
        #[cfg(not(feature = "debug-stats"))]
        let _ = phase;
        self.layout.set_measure_fn(layout, f);
    }

    /// `set_text_measure_fn`, timed the same way as
    /// [`Self::set_timed_measure_fn`].
    fn set_timed_text_measure_fn(
        &mut self,
        phase: &'static str,
        layout: runtime_layout::LayoutNode,
        f: runtime_layout::TextMeasureFn,
    ) {
        #[cfg(feature = "debug-stats")]
        let f: runtime_layout::TextMeasureFn = Rc::new(move |wrap| {
            let start = runtime_shared::debug::now_micros();
            let size = f(wrap);
            runtime_shared::debug::record_apply_phase(
                phase,
                runtime_shared::debug::now_micros().saturating_sub(start),
            );
            size
        });
        #[cfg(not(feature = "debug-stats"))]
        let _ = phase;
        self.layout.set_text_measure_fn(layout, f);
    }

    /// SDK extension helper: register an NSView (or subclass) with
    /// the backend's Taffy layout tree so flex parents can size +
    /// position it. Third-party `register_external` handlers call
    /// this once after constructing their native view so the layout
    /// pass picks it up. Without it, the view is laid out as 0×0.
    ///
    /// The view's `frame` is written by the layout pass — leaf
    /// widgets that don't need a custom measure function are fully
    /// serviced by this call alone. Mirrors
    /// `IosBackend::register_external_view`.
    pub fn register_external_view(&mut self, view: &NSView) {
        let _ = self.layout_for_view(view);
    }

    /// SDK extension helper for an external primitive whose own view has no
    /// intrinsic size (e.g. an `NSScrollView`) but whose `content` view does
    /// (e.g. the codeblock's text label). Installs a text measure on
    /// `node` driven by the content's natural size, so the wrapper fills its
    /// parent's offered width and scrolls content wider than that, and reports
    /// the content height. Without a measure a bare scroll view collapses to
    /// 0×0 in a flex column and the primitive renders blank. Mirrors
    /// `IosBackend::install_external_content_measure`.
    ///
    /// Also registers `node` as an external scroller so `apply_style`
    /// diverts the author's `padding_*` to the content's offset inside the
    /// scroller's documentView container (see the
    /// `external_content_measures` field doc); the measure reads the same
    /// live inset cell, so the padding is accounted for exactly once.
    pub fn install_external_content_measure(
        &mut self,
        node: &NSView,
        content: &NSView,
    ) {
        let layout = self.layout_for_view(node);
        let content: Retained<NSView> =
            unsafe { Retained::retain(content as *const NSView as *mut NSView).unwrap() };
        let insets = std::rc::Rc::new(std::cell::Cell::new((0f32, 0f32, 0f32, 0f32)));
        self.external_content_measures.insert(
            node as *const NSView as usize,
            ExternalScrollerEntry { content: content.clone(), insets: insets.clone() },
        );
        // The answer depends only on the wrap width (and the insets, whose
        // changes `mark_dirty` the node), so it goes through the text-measure
        // cache: one content probe per width per dirty period. A probe asks
        // the whole text for its size, ~200 µs for a code block, and Taffy
        // asks a leaf for the same width many times in one pass.
        self.set_timed_text_measure_fn(
            "layout_measure_external",
            layout,
            std::rc::Rc::new(move |wrap| {
                // Probe the content's natural size. For a text control, ask its
                // cell at an effectively-unbounded width so multi-line code
                // reports the longest line + full height (single-axis scrollers
                // don't wrap); otherwise fall back to the view's fittingSize.
                #[cfg(test)]
                external_content_tests::PROBES.with(|p| p.set(p.get() + 1));
                let cell: *mut NSObject = unsafe { msg_send![&*content, cell] };
                let fit: CGSize = if cell.is_null() {
                    unsafe { msg_send![&*content, fittingSize] }
                } else {
                    let huge = CGRect {
                        origin: objc2_foundation::CGPoint { x: 0.0, y: 0.0 },
                        size: CGSize { width: 1.0e6, height: 1.0e6 },
                    };
                    unsafe { msg_send![cell, cellSizeForBounds: huge] }
                };
                // (top, right, bottom, left) — author padding diverted by
                // `apply_style`; scrolls with the content inside the doc view.
                let (it, ir, ib, il) = insets.get();
                let content_w = (fit.width as f32).max(0.0).ceil() + il + ir;
                let content_h = (fit.height as f32).max(0.0).ceil() + it + ib;
                let width = match wrap {
                    // Definite (a known width, or a definite offer): fill it;
                    // content wider than that scrolls.
                    runtime_layout::WrapWidth::Definite(w) => w,
                    // MIN-content: a single-axis scroller can shrink to nothing —
                    // its content scrolls, so its minimum width is ~0, NOT its
                    // content width. Reporting `content_w` here floored EVERY flex
                    // ancestor at the content's natural width (Taffy's
                    // `min-width:auto`), so a page with a wide codeblock (a long
                    // Recipe line) couldn't shrink to its navigator outlet and
                    // overflowed the window — until a resize re-queried with a
                    // `Definite` width and it fit. Matches web, where an
                    // `overflow-x:auto` box has min-content 0.
                    runtime_layout::WrapWidth::MinContent => 0.0,
                    // MAX-content: the content's natural width.
                    runtime_layout::WrapWidth::MaxContent => content_w,
                };
                runtime_layout::Size { width, height: content_h }
            }),
        );
    }

    /// Reposition an external scroller's content inside its documentView
    /// container to the style's `padding_*`, and refresh the inset cell its
    /// measure_fn reads. Returns `true` when the insets actually changed
    /// (the caller then forces a re-measure). Non-flipped container: the y
    /// origin measures from the BOTTOM, so the vertical offset is the
    /// bottom inset. See the `external_content_measures` field doc.
    fn sync_external_scroller_padding(
        &mut self,
        view_key: usize,
        style: &StyleRules,
    ) -> bool {
        let Some(entry) = self.external_content_measures.get(&view_key) else {
            return false;
        };
        let Some(next) = external_scroller_insets_change(style, entry.insets.get())
        else {
            return false;
        };
        entry.insets.set(next);
        // The measure_fn's output changed (it adds these insets), but the
        // Taffy style this node received was padding-STRIPPED and may be
        // byte-identical — so Taffy's measure cache must be invalidated
        // explicitly, mirroring the Label text-measure-signature path.
        if let Some((_, layout_node)) = self.view_to_layout.get(&view_key) {
            let layout_node = *layout_node;
            self.layout.mark_dirty(layout_node);
        }
        place_external_content(&entry.content, next);
        true
    }

    /// Give an external scroller's content its base text style (family,
    /// size, weight, slant), the font it draws in when the author's style
    /// on `node` sets none. Call after
    /// [`Self::install_external_content_measure`]; the font is set on the
    /// content now and re-derived on every `apply_style` to `node`, with
    /// the author's font facets layered over `base`.
    pub fn set_external_content_font(&mut self, node: &NSView, base: StyleRules) {
        let key = node as *const NSView as usize;
        let Some(entry) = self.external_content_measures.get(&key) else {
            panic!("set_external_content_font: the node has no install_external_content_measure");
        };
        let (content, insets) = (entry.content.clone(), entry.insets.get());
        let font = base.typography_over(&StyleRules::default());
        self.set_content_font(&content, &font, insets);
        self.external_content_fonts.insert(key, (base, Some(font)));
    }

    /// AppKit's default label point size: the size a content font takes
    /// when neither the author nor the SDK's base sets one.
    const DEFAULT_LABEL_FONT_SIZE: f64 = 13.0;

    /// Set `font`'s facets as `content`'s whole font, then refit it and its
    /// documentView container. On a field holding an attributed string
    /// `setFont:` restyles every range's face and keeps the ranges' colors.
    fn set_content_font(
        &self,
        content: &NSView,
        font: &StyleRules,
        insets: (f32, f32, f32, f32),
    ) {
        let run = runtime_shared::TextRunStyle {
            font_family: font.font_family.clone(),
            font_weight: font.font_weight,
            font_style: font.font_style,
            font_size: font.font_size.clone(),
            ..Default::default()
        };
        let face = styled_text::run_font(
            &run,
            Self::DEFAULT_LABEL_FONT_SIZE,
            runtime_shared::FontWeight::Normal,
            runtime_shared::FontStyle::Normal,
            &self.font_registry,
        );
        unsafe {
            let _: () = msg_send![content, setFont: &*face];
            // The content isn't a Taffy node: its frame is its natural size,
            // which the new face changed.
            let _: () = msg_send![content, sizeToFit];
        }
        place_external_content(content, insets);
    }

    /// `MainThreadMarker` accessor for third-party SDK extension code
    /// that needs to construct main-thread-only Obj-C objects. The
    /// marker is `Copy` so handing it out doesn't tie the SDK to the
    /// backend's borrow lifetime.
    pub fn mtm(&self) -> MainThreadMarker {
        self.mtm
    }

    /// Install the host's root NSView. Subsequent `finish()` calls
    /// compute layout against this view's bounds and apply frames
    /// down the registered tree.
    pub fn set_host_root(&mut self, view: Retained<NSView>) {
        // Attach a size-change observer so we re-run layout when the host's
        // bounds change (window resize, full-screen toggle, titlebar/toolbar
        // show-hide). Without it, `finish` lays out once at mount and a raw
        // window resize — which triggers no reactive render — leaves every
        // frame stale. The observer is a hidden, zero-impact subview pinned to
        // fill the host via its autoresizing mask; AppKit calls `setFrameSize:`
        // on it whenever the host resizes, which dispatches a coalesced layout
        // pass. Mirrors the iOS backend's `LayoutObserverView`.
        let bounds: CGRect = unsafe { msg_send![&view, bounds] };
        let observer = callbacks::LayoutObserverView::new(self.mtm, bounds.size);
        let _: () = unsafe { msg_send![&observer, setFrame: bounds] };
        // NSViewWidthSizable (2) | NSViewHeightSizable (16) = 0x12 — keep the
        // observer the same size as the host across every resize.
        let _: () = unsafe { msg_send![&observer, setAutoresizingMask: 0x12u64] };
        // Hidden → excluded from drawing AND hit-testing (so it never
        // intercepts a click), while still receiving autoresize `setFrameSize:`.
        let _: () = unsafe { msg_send![&observer, setHidden: true] };
        unsafe { view.addSubview(&observer) };
        // Retain alongside other backend-owned ObjC objects so the observer
        // outlives this scope (the host view keeps a strong ref too, but the
        // backend owning it matches how the other callback targets are held).
        let obj: Retained<NSObject> = unsafe {
            let ptr = Retained::as_ptr(&observer) as *mut NSObject;
            Retained::retain(ptr).unwrap()
        };
        self.callback_targets.push(obj);
        // Drive the animation clock (`raf_loop`, `after_animation_frame`) from
        // this view's display: on macOS 14+ its `CADisplayLink` follows the
        // window between screens, so ticks match each display's refresh rate.
        backend_apple_core::scheduler::set_frame_clock_view(&view);
        self.host_root = Some(view);
    }

    /// Borrow the host's root NSView. Third-party SDK extensions that
    /// need to reach the containing `NSWindow` (e.g. the `toolbar` SDK
    /// attaching an `NSToolbar` to window chrome) walk up via
    /// `host_root.window` — the contentView's `window` property is
    /// already set by the host's `setContentView:` before render
    /// starts, so this reaches the window even before
    /// `makeKeyAndOrderFront:`.
    pub fn host_root(&self) -> Option<&NSView> {
        self.host_root.as_deref()
    }

    /// Convenience for host crates: construct a flipped NSView the
    /// host can mount as its NSWindow contentView. The host then
    /// calls [`MacosBackend::set_host_root`] with the same view so
    /// the layout pass knows where to compute against.
    ///
    /// Using `FlippedView` here (top-left origin) means every
    /// subview placed via the layout pass lands in the same
    /// coordinate space the framework / Taffy emits — no per-frame
    /// Y inversion needed.
    pub fn create_host_root(&self) -> Option<Retained<NSView>> {
        let view = FlippedView::new(self.mtm);
        let view: Retained<NSView> = Retained::into_super(view);
        Some(view)
    }

    /// Get or create a layout node for an NSView. Called from every
    /// `create_*` method so each native view has a corresponding node
    /// in the layout tree.
    pub(crate) fn layout_for_view(&mut self, view: &NSView) -> runtime_layout::LayoutNode {
        self.layout_for_view_with(view, |layout| layout.new_node())
    }

    /// `layout_for_view` with the caller choosing the Taffy node a
    /// first-time registration mints — a reactive anchor registers a
    /// `display: contents` node (`create_anchor_impl`); everything else
    /// a flex item.
    fn layout_for_view_with(
        &mut self,
        view: &NSView,
        mint: impl FnOnce(&mut runtime_layout::LayoutTree) -> runtime_layout::LayoutNode,
    ) -> runtime_layout::LayoutNode {
        let key = view as *const NSView as usize;
        if let Some((_, node)) = self.view_to_layout.get(&key) {
            return *node;
        }
        let node = mint(&mut self.layout);
        let retained = unsafe {
            Retained::retain(view as *const NSView as *mut NSView).expect("retain NSView")
        };
        // A fresh view at this pointer must not inherit a freed view's cached
        // frame, or the apply-frames pass could wrongly skip framing it.
        self.last_applied_frame.remove(&key);
        // Same recycling hazard for the external-scroller registry: a
        // recycled pointer that was a content-measured scroller must
        // not divert the new view's padding to a dead label.
        self.external_content_measures.remove(&key);
        self.external_content_fonts.remove(&key);
        // ...and for styled-text runs: a recycled pointer must not make the
        // new label re-realize a dead label's attributed runs on theme swap.
        self.styled_texts.remove(&key);
        self.register_view_layout(key, retained, node);
        node
    }

    /// Register `view` (at pointer `key`) with its layout node, in
    /// `view_to_layout` and in the two maps derived from it.
    fn register_view_layout(
        &mut self,
        key: usize,
        view: Retained<NSView>,
        node: runtime_layout::LayoutNode,
    ) {
        if is_scroll_view(&view) {
            self.scroll_view_keys.insert(key);
        } else {
            self.scroll_view_keys.remove(&key);
        }
        self.layout_to_view.insert(node, key);
        self.view_to_layout.insert(key, (view, node));
    }

    /// Drop the registration of the view at `key`, returning its layout
    /// node (which the caller frees).
    fn unregister_view_layout(&mut self, key: usize) -> Option<runtime_layout::LayoutNode> {
        let (_, node) = self.view_to_layout.remove(&key)?;
        self.scroll_view_keys.remove(&key);
        if self.layout_to_view.get(&node) == Some(&key) {
            self.layout_to_view.remove(&node);
        }
        Some(node)
    }

    /// Look up an existing layout node by view pointer. Returns
    /// `None` for views that weren't created by this backend.
    #[allow(dead_code)]
    pub(crate) fn layout_of(&self, view: &NSView) -> Option<runtime_layout::LayoutNode> {
        let key = view as *const NSView as usize;
        self.view_to_layout.get(&key).map(|(_, n)| *n)
    }

    /// Re-measure an edited soft-wrap `text_area` (NSTextView): dirty its Taffy
    /// node and schedule a coalesced layout pass so the autosized box tracks the
    /// content as the user types. Reached from the `NSTextDidChange` observer
    /// via [`with_global_backend`] — this is the autogrow path for an
    /// UNCONTROLLED text area (a controlled one already re-measures through
    /// `update_text_area_value` when its value signal writes back). Web autosizes
    /// directly on the DOM `input` event; this is the AppKit analogue (§7).
    pub(crate) fn note_text_area_edited(&mut self, view: &NSView) {
        // The notification sender is the inner NSTextView, but the Taffy leaf
        // (with the measure_fn) is the chrome CONTAINER several levels up
        // (text view → NSClipView → NSScrollView → container). Walk superviews
        // until one carries a layout node.
        let mut probe: *mut NSView = view as *const NSView as *mut NSView;
        let mut layout_node = None;
        for _ in 0..6 {
            if probe.is_null() {
                break;
            }
            if let Some(n) = self.layout_of(unsafe { &*probe }) {
                layout_node = Some(n);
                break;
            }
            probe = unsafe { msg_send![probe, superview] };
        }
        if let Some(layout) = layout_node {
            self.layout.mark_dirty(layout);
            // SYNCHRONOUS, not the coalesced microtask: the notification fires
            // on the keystroke, outside any framework reactive borrow, so we
            // can recompute + commit the new height in the SAME runloop turn the
            // character was typed. The deferred microtask would commit it one
            // frame later — a visible lag between the glyph appearing and the
            // box growing. `run_layout_pass_now` only needs `&mut self`, which
            // the `with_global_backend` re-entry already holds.
            self.run_layout_pass_now();
        }
    }

    /// SDK extension helper: lay `view` out at its own
    /// `intrinsicContentSize` (the `image()` measure), so an external view
    /// with a natural size — an `Svg` document — sizes itself when the
    /// author's style does not. Pair with
    /// [`Self::intrinsic_content_size_changed`]. Mirrors
    /// `IosBackend::install_intrinsic_content_measure`.
    pub fn install_intrinsic_content_measure(&mut self, view: &NSView) {
        // SAFETY: `view` is a live NSView; retaining it keeps it alive for
        // the measure closure.
        let view: Retained<NSView> =
            unsafe { Retained::retain(view as *const NSView as *mut NSView).unwrap() };
        self.install_image_measure(&view);
    }

    /// `view`'s `intrinsicContentSize` changed: re-measure it on the next
    /// layout pass (and schedule one). Taffy caches a clean node's size, so
    /// without this a new natural size is never read.
    pub fn intrinsic_content_size_changed(&mut self, view: &NSView) {
        let layout = self.layout_for_view(view);
        self.layout.mark_dirty(layout);
        schedule_layout_pass();
    }

    /// Install a Taffy `measure_fn` for an `NSImageView` so flex
    /// layout reads its `intrinsicContentSize` (driven by the
    /// assigned `NSImage.size`) instead of collapsing to 0×0.
    /// Re-installable — `update_image_src` calls this again after
    /// swapping the image so a new bitmap's size is picked up.
    ///
    /// Mirrors `IosBackend::install_image_measure`.
    pub(crate) fn install_image_measure(&mut self, view: &Retained<NSView>) {
        let layout = self.layout_for_view(view);
        let view_for_measure = view.clone();
        self.set_timed_measure_fn(
            "layout_measure_image",
            layout,
            Rc::new(move |known_dimensions, _available_space| {
                let intrinsic: CGSize =
                    unsafe { msg_send![&view_for_measure, intrinsicContentSize] };
                // `intrinsicContentSize` returns `{-1, -1}`
                // (NSViewNoIntrinsicMetric) when no image is set or
                // for views without a natural size. Clamp negative
                // dimensions to 0 so Taffy doesn't try to size a
                // slot against an impossible value.
                let w = (intrinsic.width as f32).max(0.0);
                let h = (intrinsic.height as f32).max(0.0);
                runtime_layout::Size {
                    width: known_dimensions.width.unwrap_or(w),
                    height: known_dimensions.height.unwrap_or(h),
                }
            }),
        );
    }

    /// Build the screen_recorder `PrivateLayer` overlay: a separate,
    /// borderless `NSWindow` pinned above the app's window whose content view
    /// is a recursive-passthrough `NSView`. The macOS analogue of
    /// `IosBackend::create_private_layer_window`.
    ///
    /// ## Why a child window
    ///
    /// On iOS the trick is a second non-key `UIWindow` at a high
    /// `windowLevel` (ReplayKit records only the key window). On macOS the
    /// equivalent is a borderless **child** window added via
    /// `addChildWindow:ordered:Above`: it tracks the parent window's moves +
    /// Space changes for free and composites above it, so the toolbar stays
    /// pinned over the app. ScreenCaptureKit exclusion is a *separate*
    /// `SCContentFilter(excludingWindows:)` step (a later task); this method
    /// only has to make the overlay show + be interactive, and REGISTER the
    /// window so that future task can find it via
    /// [`Self::private_layer_windows`].
    ///
    /// ## Layout
    ///
    /// The content view is registered in `view_to_layout` as a Taffy ROOT and
    /// the `finish` layout pass computes every detached root at its window's
    /// content size, so the content view fills the overlay and the author
    /// positions the layer's controls inside it with normal flex/absolute
    /// style — exactly like iOS.
    ///
    /// ## Passthrough
    ///
    /// The content view is a [`callbacks::PrivateLayerPassthroughView`]: its
    /// `hitTest:` returns `nil` everywhere except over a real control or a
    /// painted (non-clear) view, so clicks that miss the layer fall through to
    /// the app window beneath — the app stays interactive (e.g. the canvas
    /// stays drawable) everywhere except where the toolbar sits.
    pub fn create_private_layer_window(&mut self) -> MacosNode {
        let mtm = self.mtm;

        // Resolve the host NSWindow + its content size. The host's
        // `setContentView:` runs before render, so `host_root.window` is
        // non-nil here (same guarantee the `toolbar` SDK relies on). We size
        // the overlay to the host's content view bounds so the Taffy root that
        // lays out the toolbar matches the app's drawable area.
        let host_window: Option<Retained<objc2_app_kit::NSWindow>> =
            self.host_root().and_then(|root| {
                let win_ptr: *mut objc2_app_kit::NSWindow =
                    unsafe { msg_send![root, window] };
                if win_ptr.is_null() {
                    None
                } else {
                    unsafe { Retained::retain(win_ptr) }
                }
            });

        // Content rect in SCREEN coordinates (NSWindow init wants screen
        // coords). Fall back to the host content view's frame size at a
        // best-effort origin; if there's no host window the overlay still
        // builds (it just never shows) so the External never blanks.
        let content_rect: CGRect = match &host_window {
            Some(win) => {
                // `contentView.frame` in window base coords → convert to
                // screen via the window's `convertRectToScreen:`-style
                // `frame`/content inset. Simplest robust path: the window's
                // `contentRectForFrameRect:` against its on-screen frame.
                let win_frame: CGRect = unsafe { msg_send![win, frame] };
                let content_rect: CGRect =
                    unsafe { msg_send![win, contentRectForFrameRect: win_frame] };
                content_rect
            }
            None => CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize { width: 800.0, height: 600.0 },
            },
        };

        // The borderless overlay window. Borderless + clear background +
        // non-opaque + no shadow so the app shows through the passthrough
        // regions. `defer: false` so the window backing is created up front
        // (it's about to be shown as a child window).
        let window: Retained<objc2_app_kit::NSWindow> = unsafe {
            let alloc = mtm.alloc::<objc2_app_kit::NSWindow>();
            objc2_app_kit::NSWindow::initWithContentRect_styleMask_backing_defer(
                alloc,
                content_rect,
                objc2_app_kit::NSWindowStyleMask::Borderless,
                objc2_app_kit::NSBackingStoreType::NSBackingStoreBuffered,
                false,
            )
        };
        let clear = unsafe { NSColor::clearColor() };
        window.setBackgroundColor(Some(&clear));
        window.setOpaque(false);
        window.setHasShadow(false);
        // Don't pull it into AppKit's "release on close" pool — we own the
        // `Retained` in `detached_window_roots` and release it ourselves.
        unsafe { window.setReleasedWhenClosed(false) };

        // Belt-and-suspenders capture exclusion: `NSWindowSharingNone` tells
        // the window server this window's contents may not be read by another
        // process / capture path. ScreenCaptureKit's `SCContentFilter`
        // exclusion (driven by `screen-recorder`) is the primary mechanism;
        // setting `sharingType` here means even a non-SCK capture (legacy
        // `CGWindowListCreateImage`, AirPlay mirroring) skips the overlay too.
        window.setSharingType(objc2_app_kit::NSWindowSharingType::NSWindowSharingNone);

        // Content view = recursive-passthrough flipped NSView, sized to the
        // window's content rect. `setContentView:` makes AppKit own its
        // layout/resize; the Taffy pass additionally drives its frame.
        let content: Retained<NSView> = {
            let v = callbacks::PrivateLayerPassthroughView::new(mtm);
            Retained::into_super(v)
        };
        let local_bounds = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: content_rect.size,
        };
        let _: () = unsafe { msg_send![&content, setFrame: local_bounds] };
        // flexibleWidth (2) | flexibleHeight (16) so it tracks the window even
        // before the next Taffy pass writes a frame.
        let _: () = unsafe { msg_send![&content, setAutoresizingMask: 0x12u64] };
        window.setContentView(Some(&content));

        // Pin above the host window as a child window (tracks the parent's
        // moves + Spaces; composites above it). If there's no host window we
        // still order it onto the screen so the toolbar is at least visible.
        match &host_window {
            Some(host) => unsafe {
                host.addChildWindow_ordered(
                    &window,
                    objc2_app_kit::NSWindowOrderingMode::NSWindowAbove,
                );
            },
            None => {
                window.orderFront(None);
            }
        }

        // Register the content view as a Taffy root + detached window root so
        // the layout pass sizes it and `insert` skips its reparent. The
        // window is retained on the entry so it lives as long as the layer.
        self.register_external_view(&content);
        let key = &*content as *const NSView as usize;
        // Record the overlay's `windowNumber` in the process-global registry so
        // the `screen-recorder` capture backend can exclude it from a
        // ScreenCaptureKit recording. Read here (after the window is fully
        // built + ordered onto the screen) so `windowNumber` is assigned — an
        // off-screen NSWindow reports 0 until it acquires a backing window
        // number, which `addChildWindow:`/`orderFront:` above guarantees.
        let window_number: isize = unsafe { window.windowNumber() };
        if let Ok(mut ids) = PRIVATE_LAYER_WINDOW_IDS.lock() {
            ids.push(window_number as i64);
        }
        self.detached_window_roots.insert(key, window);

        // Lay the new detached root out immediately against the window size —
        // it never enters the main tree, so `finish`'s host-root compute won't
        // touch it unless we kick a pass. The host re-invokes `finish` after
        // the External's children are inserted; that pass (see the detached-
        // root loop in `finish`) recomputes it at the right size.
        self.layout_detached_root(key, content_rect.size);

        MacosNode::View(content)
    }

    /// Tear down a `PrivateLayer` overlay created by
    /// [`Self::create_private_layer_window`]. Removes it from the registries,
    /// orders it off the screen, and drops the Taffy node so the next layout
    /// pass doesn't lay out a detached subtree. Mirrors
    /// `IosBackend::release_private_layer_window`.
    pub fn release_private_layer_window(&mut self, node: &MacosNode) {
        let key = node.view_key();
        let Some(window) = self.detached_window_roots.remove(&key) else {
            return;
        };
        // Drop this overlay's id from the process-global capture-exclusion
        // registry so a subsequent recording doesn't try to exclude a window
        // number that no longer exists.
        let window_number: isize = unsafe { window.windowNumber() };
        if let Ok(mut ids) = PRIVATE_LAYER_WINDOW_IDS.lock() {
            ids.retain(|&id| id != window_number as i64);
        }
        // Detach from the parent so AppKit stops tracking it, then order out.
        let parent: Option<Retained<objc2_app_kit::NSWindow>> =
            unsafe { window.parentWindow() };
        if let Some(parent) = parent {
            unsafe { parent.removeChildWindow(&window) };
        }
        window.orderOut(None);
        if let Some(layout_node) = self.unregister_view_layout(key) {
            self.layout.remove_node(layout_node);
        }
    }

    /// Compute layout for one detached (private-layer) root against `size` and
    /// apply the resulting frames to the views inside that subtree. Detached
    /// roots never enter the main tree, so the host-root `finish` pass doesn't
    /// reach them; `finish` calls this for each registered detached root, and
    /// `create_private_layer_window` calls it once on creation.
    pub(crate) fn layout_detached_root(&mut self, root_key: usize, size: CGSize) {
        self.layout_detached(root_key, size, false)
    }

    /// [`Self::layout_detached_root`] for a root something else positions —
    /// a `virtual_grid` cell, placed by the grid engine: the subtree is laid
    /// out against `size` and the root takes that size, but keeps its live
    /// ORIGIN. Writing the root's Taffy origin (0, 0) and moving it back
    /// afterwards put the cell at the grid's top-left corner, under the
    /// header, between the two writes — and a layer-backed cell could
    /// animate between them, sliding through the header.
    pub(crate) fn layout_detached_in_place(&mut self, root_key: usize, size: CGSize) {
        self.layout_detached(root_key, size, true)
    }

    fn layout_detached(&mut self, root_key: usize, size: CGSize, keep_root_origin: bool) {
        let w = size.width as f32;
        let h = size.height as f32;
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let Some(root_layout) = self.view_to_layout.get(&root_key).map(|(_, n)| *n) else {
            return;
        };
        self.layout.compute(root_layout, w, h);

        // Apply frames to every view in this detached subtree. Collect the
        // Taffy nodes reachable from the root (BFS over `children_of`), then
        // write each corresponding registered view's frame — the same per-view
        // frame-write the host pass does, scoped to the detached tree so we
        // don't disturb the main (recorded) tree's frames or transforms.
        let subtree = reachable_layout_nodes(&self.layout, root_layout);
        // The registered views of this subtree, found by walking the root
        // VIEW's own subviews — not by scanning every registered view, which
        // made each call O(all views in the app): a virtualized grid lays
        // out each cell it mounts this way, hundreds per scroll.
        let snapshot: Vec<(usize, runtime_layout::LayoutNode)> = match self.view_to_layout.get(&root_key) {
            Some((root_view, _)) => {
                fn walk(view: &NSView, out: &mut Vec<usize>) {
                    out.push(view as *const NSView as usize);
                    let subviews: Retained<objc2_foundation::NSArray<NSView>> =
                        unsafe { msg_send_id![view, subviews] };
                    for sub in subviews.iter() {
                        walk(sub, out);
                    }
                }
                let mut keys = Vec::new();
                walk(&root_view.clone(), &mut keys);
                keys.into_iter()
                    .filter_map(|k| self.view_to_layout.get(&k).map(|(_, n)| (k, *n)))
                    .filter(|(_, n)| subtree.contains(n))
                    .collect()
            }
            None => Vec::new(),
        };
        // Suppress implicit CALayer actions for the apply-frames pass (see the
        // host-tree pass in `compute_and_apply_layout` for the rationale).
        unsafe {
            let _: () = msg_send![objc2::class!(CATransaction), begin];
            let _: () = msg_send![objc2::class!(CATransaction), setDisableActions: true];
        }
        // A placed anchored panel keeps its origin: Taffy holds only the
        // `child_style_for_anchor` fallback for it, and writing that would put
        // the frame the commit shows wherever the fallback lands, on every pass.
        let pinned: std::collections::HashSet<usize> =
            self.portal_instances.values().filter_map(|e| e.pinned_content()).collect();
        for (key, layout_node) in snapshot {
            let frame = self.layout.frame_of(layout_node);
            let Some((view, _)) = self.view_to_layout.get(&key) else {
                continue;
            };
            let origin = if pinned.contains(&key) || (keep_root_origin && key == root_key) {
                let live: CGRect = unsafe { msg_send![&**view, frame] };
                animated::leave_frame_offset(view, &self.animated_states);
                live.origin
            } else {
                let (dx, dy) = animated::take_frame_offset(
                    view,
                    &self.animated_states,
                    frame.width as f64,
                    frame.height as f64,
                );
                CGPoint { x: frame.x as f64 + dx, y: frame.y as f64 + dy }
            };
            let rect = CGRect {
                origin,
                size: CGSize {
                    width: frame.width as f64,
                    height: frame.height as f64,
                },
            };
            let _: () = unsafe { msg_send![&**view, setFrame: rect] };
            // Identical per-view post-frame work as the host pass (§7 — a portal
            // must render the same). Omitting `sync_corner_radius` here left
            // content-sized buttons square inside Modals/Popovers.
            self.sync_view_after_frame(view, frame.width, frame.height);
        }
        unsafe {
            let _: () = msg_send![objc2::class!(CATransaction), commit];
        }
    }

    /// The registered `PrivateLayer` overlay `NSWindow`s. The future
    /// ScreenCaptureKit capture path passes these to
    /// `SCContentFilter(excludingWindows:)` so the overlay is omitted from the
    /// recording (the macOS analogue of iOS's non-key-window exclusion).
    pub fn private_layer_windows(&self) -> Vec<Retained<objc2_app_kit::NSWindow>> {
        self.detached_window_roots.values().cloned().collect()
    }
}

// =========================================================================
// Helpers
// =========================================================================

/// Opaque wrapper for CoreGraphics' `CGColorRef` so `msg_send!`'s debug-mode
/// encoding check sees `^{CGColor=}` instead of `^v` — passing a bare
/// `*const c_void` does not warn, it ABORTS the process at the call site.
///
/// Shared with the iOS backend rather than redeclared here: two structurally
/// identical newtypes are still distinct Rust types, so every hand-off across
/// the seam needed a cast, and the host-run test pinning the encoding lives
/// beside the definition where a normal `cargo test` actually reaches it.
pub(crate) use backend_apple_core::cg::CGColorRef;

/// Build an `NSColor` from a framework `Color`. Uses the shared
/// apple-core color parser (sRGB float tuple) then routes through
/// AppKit's RGB initializer.
/// Inert `NavigatorOps` for `make_navigator_handle` callers that
/// land on a navigator container with no registered handler. The
/// trait is empty, so the inert impl is just a marker; the handle
/// constructed against it ignores all dispatch attempts.
struct NoopNavOps;
impl runtime_shared::primitives::navigator::NavigatorOps for NoopNavOps {}
static NOOP_NAV_OPS: NoopNavOps = NoopNavOps;

/// Maximum pointer travel (in points, window space) between mouse-down and
/// mouse-up for the gesture to still count as a tap. A press that drags farther
/// is a scroll/drag and must NOT fire the click — matches the cancel behavior of
/// iOS's `UITapGestureRecognizer`.
const TAP_SLOP_PT: f32 = 10.0;

/// Build a tap-detecting [`TouchHandler`] that fires `on_click` on a mouse-up
/// which stayed within [`TAP_SLOP_PT`] of the mouse-down. macOS pressables /
/// links have no native AppKit control to lean on (NSButton is used only for
/// `create_button`), so the `FlippedView` `mouseDown`→handler path is the click
/// delivery mechanism. Consuming every phase keeps the gesture on this view for
/// the whole down→up sequence; a drag beyond slop disarms the tap so dragging a
/// finger off a link doesn't navigate.
fn make_tap_handler(on_click: Rc<dyn Fn()>) -> runtime_shared::TouchHandler {
    use runtime_shared::{TouchEvent, TouchPhase, TouchResponse};
    use std::cell::Cell;
    let start = Rc::new(Cell::new((0.0f32, 0.0f32)));
    let armed = Rc::new(Cell::new(false));
    Rc::new(move |ev: &TouchEvent| match ev.phase {
        // Hover isn't part of a tap.
        TouchPhase::Hovered => TouchResponse::IGNORED,
        // A non-primary press (right / Ctrl / middle click) is not a click:
        // the platform "click" of every backend is primary-only (DOM `click`,
        // UIKit tap). Swallow it without arming — the macOS twin of web's
        // `swallow_ancestor_touch`, which likewise keeps a right-click on a
        // Button from reaching an ancestor `on_touch` row. Needed because
        // `FlippedView` delivers Secondary `Began`s (`rightMouseDown:`).
        TouchPhase::Began if !runtime_shared::pointer_button().is_primary() => {
            TouchResponse::CONSUMED
        }
        TouchPhase::Began => {
            start.set((ev.window_position.x, ev.window_position.y));
            armed.set(true);
            TouchResponse::CONSUMED
        }
        TouchPhase::Moved => {
            let (sx, sy) = start.get();
            let (dx, dy) = (ev.window_position.x - sx, ev.window_position.y - sy);
            if (dx * dx + dy * dy).sqrt() > TAP_SLOP_PT {
                armed.set(false);
            }
            TouchResponse::CONSUMED
        }
        TouchPhase::Ended => {
            if armed.replace(false) {
                (on_click)();
                // The click handler's signal mutations close a reactive window,
                // which fires the reactive-idle hook (installed in
                // `install_global_self`) → `flush_pending_layout_pass()`. So any
                // inserts it triggered are laid out before this turn paints,
                // with no per-event flush needed here.
            }
            TouchResponse::CONSUMED
        }
        TouchPhase::Cancelled => {
            armed.set(false);
            TouchResponse::CONSUMED
        }
    })
}

/// Build the [`TouchHandler`] of a press-down pressable
/// (`PressActivation::Down`): `on_press` fires on the primary
/// `mouseDown:` itself, once. Every later phase of that press is consumed
/// and fires nothing — consuming the `Began` is what makes `FlippedView`
/// route the drag / up back here (its `active` flag) instead of to an
/// ancestor, so a menu button's release can't reach the row it sits on,
/// and there is no slop: once the press has fired, where the release
/// lands no longer matters. A non-primary press is swallowed without
/// firing, exactly as in [`make_tap_handler`].
fn make_press_down_handler(on_press: Rc<dyn Fn()>) -> runtime_shared::TouchHandler {
    use runtime_shared::{TouchEvent, TouchPhase, TouchResponse};
    Rc::new(move |ev: &TouchEvent| match ev.phase {
        TouchPhase::Hovered => TouchResponse::IGNORED,
        TouchPhase::Began if !runtime_shared::pointer_button().is_primary() => {
            TouchResponse::CONSUMED
        }
        TouchPhase::Began => {
            (on_press)();
            TouchResponse::CONSUMED
        }
        TouchPhase::Moved | TouchPhase::Ended | TouchPhase::Cancelled => TouchResponse::CONSUMED,
    })
}

/// `true` if `view` is an `NSScrollView`. Used by `insert` to
/// redirect children into the scroll view's documentView so
/// the scroll machinery actually works. Implemented via
/// `isKindOfClass:` so subclasses (rare but possible) are also
/// recognized.
fn is_scroll_view(view: &NSView) -> bool {
    // Looked up once: a by-name class lookup on every call cost more than
    // the `isKindOfClass:` itself.
    thread_local! {
        static SCROLL_VIEW: Option<&'static objc2::runtime::AnyClass> =
            objc2::runtime::AnyClass::get("NSScrollView");
    }
    let Some(cls) = SCROLL_VIEW.with(|c| *c) else { return false };
    unsafe { msg_send![view, isKindOfClass: cls] }
}

pub(crate) fn color_to_nscolor(color: &Color) -> Retained<NSColor> {
    let (r, g, b, a) = parse_color(&color.0);
    unsafe { NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, a) }
}

/// Resolve a `Color` to sRGB `[r, g, b, a]` floats in 0..=1 — the form the
/// transition tween interpolates. Same parse path as `color_to_nscolor`.
pub(crate) fn style_color_rgba(color: &Color) -> [f32; 4] {
    let (r, g, b, a) = parse_color(&color.0);
    [r as f32, g as f32, b as f32, a as f32]
}

/// Well-known theme token for body text color — sourced from the shared
/// framework decision (`runtime_shared::text_defaults`) so macOS stays
/// byte-identical with web/iOS/Android (CLAUDE.md §7). An UNSTYLED `text()`
/// resolves to the *theme's* text color through the identical
/// `Tokenized<Color>::resolve()` path a styled token goes through, NOT the
/// OS system label color.
pub(crate) const THEME_TEXT_TOKEN: &str = runtime_shared::THEME_TEXT_COLOR_TOKEN;

/// Fallback when the `color-text` token isn't installed yet — the framework
/// light theme's text color, a concrete dark value (never a
/// system-appearance color, or a light-theme app would render white text in
/// macOS dark mode). Sourced from `runtime_shared::text_defaults` so all
/// backends share one value.
const THEME_TEXT_FALLBACK: &str = runtime_shared::THEME_TEXT_COLOR_FALLBACK;

/// Resolve the editable text control's effective BACKGROUND `Color` through the
/// shared, host-tested `backend_apple_core::text_control_style` decision and the
/// same `Tokenized<Color>::resolve()` machinery a styled `background:` token
/// uses: explicit author background wins, else the theme's `color-surface`
/// token (NOT AppKit's system text-control fill, dark in dark mode). This is
/// what stops the idea-ui `Textarea` rendering as a near-black box. iOS shares
/// the same decision module (CLAUDE.md §7).
pub(crate) fn input_background_color(
    explicit: Option<&runtime_shared::Tokenized<Color>>,
) -> Color {
    backend_apple_core::text_control_style::effective_input_background(explicit).resolve()
}

/// Resolve the editable text control's effective TEXT `Color`: explicit author
/// color wins, else the theme's `color-text` token (NOT the OS system label
/// color, white in dark mode). Shared decision; mirrors `theme_text_color`'s
/// fallback by design.
pub(crate) fn input_text_color(
    explicit: Option<&runtime_shared::Tokenized<Color>>,
) -> Color {
    backend_apple_core::text_control_style::effective_input_text_color(explicit).resolve()
}

/// True when `view` is an AppKit editable text control (NSTextField — which
/// includes the NSSecureTextField password subclass — or NSTextView). These
/// paint their own background + text through AppKit (NOT the CALayer
/// `backgroundColor` that `apply_style_to_view` set), so `apply_style` must
/// mirror the author's / theme's colors onto the AppKit-level properties.
fn is_editable_text_control(view: &NSView) -> bool {
    for name in ["NSTextField", "NSTextView"] {
        if let Some(cls) = objc2::runtime::AnyClass::get(name) {
            let is: bool = unsafe { msg_send![view, isKindOfClass: cls] };
            if is {
                return true;
            }
        }
    }
    false
}

/// True when `view` is specifically an `NSTextView` (the multi-line `text_area`
/// widget), not an `NSTextField`. The two diverge in how author `padding` and
/// autosizing are applied: a field uses its framework cell's drawing-rect
/// insets, a text view uses `textContainerInset` + a layout-manager measure.
fn is_text_view(view: &NSView) -> bool {
    objc2::runtime::AnyClass::get("NSTextView")
        .map(|cls| unsafe { msg_send![view, isKindOfClass: cls] })
        .unwrap_or(false)
}

/// The inner `NSTextView` of a `text_area`, reached from either the chrome
/// CONTAINER (the node: a FlippedView whose subview is the scroll view) or the
/// scroll view itself. `None` for any non-text-area view. The structure is
/// container → NSScrollView → `documentView` (text view).
fn text_area_inner_text_view(view: &NSView) -> Option<Retained<NSView>> {
    // The scroll view is either `view` (rare) or `view`'s first scroll subview.
    let scroll: Retained<NSView> = if is_scroll_view(view) {
        unsafe { Retained::retain(view as *const NSView as *mut NSView) }?
    } else {
        let subviews: *mut NSObject = unsafe { msg_send![view, subviews] };
        if subviews.is_null() {
            return None;
        }
        let count: usize = unsafe { msg_send![subviews, count] };
        let mut found: Option<Retained<NSView>> = None;
        for i in 0..count {
            let sub: *mut NSView = unsafe { msg_send![subviews, objectAtIndex: i] };
            if !sub.is_null() && is_scroll_view(unsafe { &*sub }) {
                found = unsafe { Retained::retain(sub) };
                break;
            }
        }
        found?
    };
    let doc: *mut NSView = unsafe { msg_send![&*scroll, documentView] };
    if !doc.is_null() && is_text_view(unsafe { &*doc }) {
        unsafe { Retained::retain(doc) }
    } else {
        None
    }
}

/// True when `view` is a `text_area`'s chrome CONTAINER (a FlippedView wrapping
/// the scroll view + text view) — NOT a single-line field and NOT an author
/// `scroll_view`. Lets `apply_style` route the editable styling to the inner
/// text view while the container itself gets the border/bg/radius.
fn is_text_area_container(view: &NSView) -> bool {
    !is_editable_text_control(view) && !is_scroll_view(view) && text_area_inner_text_view(view).is_some()
}

/// The editable control to talk to for `view`: the inner NSTextView when `view`
/// is a `text_area`'s chrome container (or scroll view), else `view` itself (a
/// single-line NSTextField, or any other view). Every path that touches the
/// text content — set/get string, colors, font, padding, focus, selection —
/// routes through here so the container/scroll wrapping is transparent to the
/// rest of the backend.
pub(crate) fn editable_text_target(view: &NSView) -> Retained<NSView> {
    if let Some(tv) = text_area_inner_text_view(view) {
        return tv;
    }
    unsafe { Retained::retain(view as *const NSView as *mut NSView) }
        .expect("editable_text_target self retain")
}

/// Border-box height for an autosizing soft-wrap `text_area` at `target_width`,
/// bounded by `min_rows`/`max_rows`. Constrains the text view's container to the
/// content width (the width Taffy is resolving, minus the symmetric horizontal
/// `textContainerInset`), forces a glyph layout, and reads the used rect, then
/// hands the content height + the REAL font line height + the vertical inset to
/// the shared [`runtime_shared::primitives::text_area::resolve_text_area_height`]
/// so the row floor/cap is computed from macOS's true line metrics. Independent
/// of the view's current frame, which Taffy hasn't applied yet at measure time.
/// `target_width` may be `f32::INFINITY` (MaxContent probe) → an unbounded
/// single-line measure.
fn measure_text_view_height(
    view: &NSView,
    target_width: f32,
    min_rows: Option<u32>,
    max_rows: Option<u32>,
) -> f32 {
    unsafe {
        let inset: CGSize = msg_send![view, textContainerInset];
        let layout_manager: *mut NSObject = msg_send![view, layoutManager];
        let container: *mut NSObject = msg_send![view, textContainer];
        if layout_manager.is_null() || container.is_null() {
            return (inset.height as f32) * 2.0;
        }
        // The container tracks the text view width (`widthTracksTextView`), so
        // drive it by setting the text view FRAME width and let the container
        // follow — `setContainerSize:` width would be ignored under tracking.
        // Independent of the live frame, which Taffy hasn't applied at measure
        // time (and which AppKit re-sets to the clip width on the real layout).
        // An infinite probe width → no wrapping (single-line content).
        let frame_w = if target_width.is_finite() {
            target_width.max(0.0) as f64
        } else {
            f64::MAX
        };
        // Set the WIDTH so the tracking container lays out at the resolved
        // width; height is a throwaway here (glyph layout is independent of the
        // frame height — the container height is MAX). We set the REAL
        // documentView height below, once we know the content.
        let _: () = msg_send![view, setFrameSize: CGSize { width: frame_w, height: 1.0 }];
        // `usedRect` is only valid after layout is ensured for the container.
        let _: () = msg_send![layout_manager, ensureLayoutForTextContainer: container];
        let used: CGRect = msg_send![layout_manager, usedRectForTextContainer: container];
        // Real font line height → exact row→px floor/cap (not an estimate).
        let font: *mut NSObject = msg_send![view, font];
        let line_h: CGFloat = if font.is_null() {
            0.0
        } else {
            msg_send![layout_manager, defaultLineHeightForFont: font]
        };
        use runtime_shared::primitives::text_area::{resolve_text_area_height, text_area_content_height};
        // An empty view measures one line; a placeholder that wraps needs its
        // own lines.
        let content_h = text_area_content_height(
            used.size.height as f32,
            view::text_area_placeholder_height(view, frame_w).map(|h| h as f32),
        );
        let uncapped = resolve_text_area_height(content_h, line_h as f32, inset.height as f32, None, None);
        // Taffy gets the CAPPED height (floor `min_rows`, cap `max_rows`). The
        // SCROLL VIEW (the clip) is sized to this.
        let capped = resolve_text_area_height(
            content_h,
            line_h as f32,
            inset.height as f32,
            min_rows,
            max_rows,
        );
        // The documentView is sized to `max(content, clip)`:
        //   - content < clip (the `min_rows` floor): fill the clip so the text
        //     sits at the TOP and there's no shorter-than-clip documentView
        //     sitting at the bottom (the "text appears below the box" bug);
        //   - content > clip (past `max_rows`): the full content height, so EVERY
        //     line is reachable by scrolling (no clipped last line). Width is left
        //     to the scroll view's autoresize (the clip width).
        let doc_h = uncapped.max(capped);
        let _: () = msg_send![view, setFrameSize: CGSize { width: frame_w, height: doc_h as f64 }];
        capped
    }
}

/// Pure content-box → border-box height for an autosizing `text_area`. Floors
/// the glyph height at one line (`line_h`) so an empty box is still one line
/// tall — the fix for the "collapses to the height of the text" report — then
/// adds the vertical `textContainerInset` back for both the top and bottom
/// edge (the padding parity with web's `box-sizing: border-box`). Mirrors iOS
/// `sizeThatFits` + the web `scrollHeight + border` math.
#[allow(dead_code)]
fn text_area_autosize_height(used_h: f32, line_h: f32, inset_v: f32) -> f32 {
    used_h.max(line_h).max(0.0) + inset_v.max(0.0) * 2.0
}

/// The installed theme's body-text `Color`, resolved through the SAME token
/// machinery a styled `color:` token resolves through (`Tokenized<Color>::
/// resolve()` against the `color-text` token). Returns the framework light
/// theme's text color when no theme is installed yet.
///
/// Used by `create_text` to give a raw `text()` node a default color so it
/// doesn't inherit `NSColor.labelColor` (the OS system label color — WHITE in
/// dark mode), which would make a light-theme app's text invisible on a
/// dark-appearance Mac. An EXPLICIT `style.color` set later in `apply_style`
/// still wins (that path only writes when `style.color.is_some()`).
pub(crate) fn theme_text_color() -> Color {
    runtime_shared::Tokenized::Token {
        name: THEME_TEXT_TOKEN,
        fallback: Color(THEME_TEXT_FALLBACK.to_string()),
    }
    .resolve()
}

/// Apply the framework's `StyleRules` to an NSView's CALayer-backed
/// presentation: background color, opacity, corner radius, gradients, borders,
/// box shadow, overflow clipping, and the desktop interaction affordances
/// (`cursor` / `user-select`). Mirrors `backend_ios_core::style::apply_style`
/// property for property so the two Apple backends produce the same output
/// from one author tree (Rule #7); the decisions that could drift — uniform-vs-
/// per-side borders, clip-vs-no-clip — live in `backend_apple_core` and are
/// shared outright rather than reimplemented here.
fn apply_style_to_view(view: &NSView, style: &StyleRules) {
    // Force CALayer backing so `backgroundColor`, `cornerRadius`,
    // etc. work. NSView is layer-optional by default; we want the
    // same CALayer-backed presentation iOS / Android have so styling
    // is uniform.
    let _: () = unsafe { msg_send![view, setWantsLayer: true] };
    let layer: Retained<NSObject> = unsafe { msg_send_id![view, layer] };

    // Background color → layer's `backgroundColor`, via the transition system
    // (animates over `background_transition` if set, else snaps). Scroll views
    // paint their background through AppKit `drawsBackground`, NOT the layer, so
    // they're handled in `apply_style`'s scroll branch instead — skip here.
    if let Some(bg) = &style.background {
        if !is_scroll_view(view) {
            let rgba = style_color_rgba(&bg.resolve());
            transitions::apply_color(
                view,
                transitions::ColorProp::Background,
                false,
                rgba,
                style.background_transition.as_ref(),
            );
        }
    } else if !is_scroll_view(view) {
        // No background in THIS restyle → clear any fill a prior style left on the
        // layer. `backgroundColor` was otherwise only ever SET, never unset, so a
        // view that toggles its background reactively (e.g. a nav item's active
        // pill, a hover highlight) stayed painted after it should have cleared.
        // Snap/animate to transparent, honoring `background_transition` if present.
        transitions::apply_color(
            view,
            transitions::ColorProp::Background,
            false,
            [0.0, 0.0, 0.0, 0.0],
            style.background_transition.as_ref(),
        );
    }

    // Gradient background is handled by the caller (`apply_style`)
    // because the returned `GradientState` lives in the backend's
    // per-view cache — `apply_style_to_view` doesn't have access.

    // Corner radius. Same caveat as iOS: AppKit's `cornerRadius`
    // isn't clamped to `min(W, H)/2`, so the CSS-idiomatic
    // `border-radius: 999px` renders nothing on a small box. We
    // clamp to half the smaller explicit dimension when available;
    // percent/auto dims defer to the layout pass.
    let radius = [
        style.border_top_left_radius.as_ref(),
        style.border_top_right_radius.as_ref(),
        style.border_bottom_left_radius.as_ref(),
        style.border_bottom_right_radius.as_ref(),
    ]
    .iter()
    .filter_map(|r| r.map(|t| length_to_px(&t.resolve())))
    .fold(0.0_f64, f64::max);
    if radius > 0.0 {
        backend_apple_core::style_reset::remember_natural_clip(&layer);
        fn px_half(t: &runtime_shared::Tokenized<runtime_shared::Length>) -> Option<f64> {
            match t.resolve() {
                runtime_shared::Length::Px(v) => Some(v as f64 / 2.0),
                _ => None,
            }
        }
        let half_w = style.width.as_ref().and_then(px_half);
        let half_h = style.height.as_ref().and_then(px_half);
        let cap = match (half_w, half_h) {
            (Some(w), Some(h)) => Some(w.min(h)),
            (Some(w), None) => Some(w),
            (None, Some(h)) => Some(h),
            (None, None) => None,
        };
        // Stash the requested value as an associated `NSNumber` whichever branch
        // runs: the layout pass (`sync_corner_radius`) reads it back and clamps
        // against the real bounds (and re-clamps on resize), and a style that
        // drops the radius finds it there. Same pattern iOS uses: Core Animation
        // does not clamp `cornerRadius` the way CSS does, and a radius over half
        // the short side renders the layer empty.
        let key = NSString::from_str(backend_apple_core::style_reset::REQUESTED_CORNER_RADIUS_KEY);
        let number: Retained<NSObject> =
            unsafe { msg_send_id![objc2::class!(NSNumber), numberWithDouble: radius] };
        let _: () = unsafe { msg_send![&layer, setValue: &*number, forKey: &*key] };
        match cap {
            Some(c) => {
                let effective = radius.min(c);
                set_corner_radius(view, &layer, effective);
            }
            None => {
                // Without explicit px dimensions we can't know `min(W, H)/2`
                // until Taffy assigns a frame.
                //
                // If the view is ALREADY laid out (real bounds), clamp against
                // those and apply NOW. A re-apply with no layout pass to follow —
                // e.g. a FOCUSED state change re-running `apply_style` — would
                // otherwise reset the corners to 0 (square) and never recover,
                // since state re-renders don't relayout. Only before the first
                // layout (bounds 0×0) do we defer with `cornerRadius = 0` (avoids
                // the "999 on a 0-size view → blank" first-paint glitch).
                let bounds: CGRect = unsafe { msg_send![view, bounds] };
                let min_half = (bounds.size.width.min(bounds.size.height) as f64) / 2.0;
                let effective = if min_half > 0.0 { radius.min(min_half) } else { 0.0 };
                set_corner_radius(view, &layer, effective);
            }
        }
        // NOTE: we deliberately do NOT force `masksToBounds = true` here.
        // `cornerRadius` alone already rounds the layer's background AND the
        // CALayer border stroke; the mask is only needed to clip CHILD content,
        // which CSS ties to `overflow`, not to `border-radius`. Web emits a bare
        // `border-radius` and never pairs it with `overflow: hidden`, and
        // idea-ui's `Card` documents + tests the same contract ("the default
        // doesn't clip — content may extend past the radius"). Forcing the mask
        // made the Apple backends the odd ones out (Rule #7) AND cost a full
        // OFFSCREEN RENDER PASS on every rounded view with children — the
        // dominant scroll cost measured on nicho-ca. The `Overflow` block below
        // owns the clip decision. See the iOS twin in
        // `backend-ios-core::style::apply_style`.
    } else {
        backend_apple_core::style_reset::clear_requested_corner_radius(&layer);
    }

    // Border. Routes uniform→CALayer stroke (follows cornerRadius) /
    // asymmetric→per-side NSView bars (e.g. a `border-bottom`-only
    // underline) / none→clear — the SAME shape as iOS, via the shared
    // `backend_apple_core::border::uniform_border` decision so the two
    // backends converge (Rule #7).
    border::apply_border(view, &layer, style);

    // Box shadow (`StyleRules.shadow`) — the drop shadow behind an `Elevated`
    // card. Runs AFTER the border so `cornerRadius` is settled and the traced
    // `shadowPath` follows the same curve the border strokes. See
    // `shadow` for the flipped-view Y-sign convention and why the explicit
    // path matters for frame rate.
    shadow::apply_box_shadow(view, style);

    // Overflow → CALayer `masksToBounds` (AppKit's equivalent of UIView's
    // `clipsToBounds`). Mirrors iOS `style.rs` so the backends converge (Rule
    // #7): a plain `overflow: Hidden` view clips its children on macOS too. When
    // overflow is unset `masksToBounds` goes back to what the layer had with no
    // style (false, unless it is an image view's).
    // Clipping is a layer mask — it does NOT detach a child's hosted
    // `CAMetalLayer`; the view is already layer-backed (`setWantsLayer` above) and
    // the GPU surface keeps presenting, clipped to bounds.
    //
    // A control AppKit paints itself keeps the clip a radius gave it (`set_corner_radius`),
    // and the radius branch above kept the value from before it, for when the radius goes.
    let clip = backend_apple_core::clip::clips_to_bounds(style);
    if clip.is_some() || radius == 0.0 || radius_leaves_clip(view) {
        backend_apple_core::style_reset::apply_clip(&layer, clip);
    }
    // `masksToBounds` clips the layer's WHOLE composite, and an outer drop
    // shadow is by definition painted outside the bounds — so a view asking for
    // both `shadow` and `overflow: hidden` would lose its shadow entirely
    // (`layer.mask` clips it too; there is no single-layer expression of "clip
    // content, keep shadow"). `apply_box_shadow` above has already routed that
    // combination onto a sibling layer in the PARENT's layer, which nothing
    // here masks. See `backend_apple_core::shadow`.

    // Interaction (desktop affordances; touch backends no-op these). Mirrors
    // the web `cursor` / `user-select` CSS so the backends converge (Rule #7).
    //
    // Cursor: only our `FlippedView` host (view / pressable / link) carries the
    // cursor-rect override — native controls keep their own system cursor (an
    // `NSTextField` shows the iBeam). `Auto` clears any prior cursor, and so does
    // a style that drops it.
    if let Some(fv) = as_flipped_view(view) {
        match style.cursor {
            Some(c) => fv.set_cursor(view::cursor_for(c)),
            // Only on a change: `set_cursor` has the window rebuild its cursor
            // rects, and every hover and press restyle reaches here.
            None if fv.has_cursor() => fv.set_cursor(None),
            None => {}
        }
    }

    // Pointer events: `None` makes the subtree hit-transparent (with
    // explicit-`Auto` descendants opting back in) — the AppShell scrim /
    // overlay click-through pattern web gets from CSS `pointer-events`.
    // Enforced by `FlippedView`'s `hitTest:` override; the verdict logic
    // is shared with iOS (Rule #7). A style that drops it goes back to none
    // stated, which a descendant reads as inheriting.
    if let Some(fv) = as_flipped_view(view) {
        fv.set_pointer_events(style.pointer_events);
    }

    // Text selection: macOS controls it per text widget via `setSelectable:`
    // (NSTextField / NSTextView respond; other views ignore it). `Auto` leaves
    // the widget default — labels are already non-selectable, so a button's
    // text isn't selectable without any opt-in, matching `user-select: none`
    // on web.
    if let Some(u) = style.user_select {
        use runtime_shared::UserSelect;
        let selectable = match u {
            UserSelect::None => Some(false),
            UserSelect::Text | UserSelect::All => Some(true),
            UserSelect::Auto => None,
        };
        if let Some(sel) = selectable {
            let responds: bool =
                unsafe { msg_send![view, respondsToSelector: objc2::sel!(setSelectable:)] };
            if responds {
                let _: () = unsafe { msg_send![view, setSelectable: sel] };
            }
        }
    }
}

/// Downcast an `&NSView` to `&FlippedView` when its dynamic class is our
/// `IdealystFlippedView` (the host for `view` / `pressable` / `link`).
/// Returns `None` for native controls (`NSTextField`, `NSSwitch`, …). Mirrors
/// the class-check + pointer-cast `install_touch_handler` already uses.
fn as_flipped_view(view: &NSView) -> Option<&FlippedView> {
    // `FlippedView::class()`, not `class!`: every styled view comes here, and a
    // label can be styled before any flipped view has registered the class.
    let is_flipped: bool = unsafe { msg_send![view, isKindOfClass: FlippedView::class()] };
    if is_flipped {
        // SAFETY: just confirmed the dynamic class is `IdealystFlippedView`.
        Some(unsafe { &*(view as *const NSView as *const FlippedView) })
    } else {
        None
    }
}

/// Place an external scroller's content inside its documentView container
/// at the (top, right, bottom, left) `insets`, and size the container to
/// the content plus the insets. Non-flipped container: the y origin
/// measures from the BOTTOM, so the vertical offset is the bottom inset.
fn place_external_content(content: &NSView, insets: (f32, f32, f32, f32)) {
    let (top, right, bottom, left) = insets;
    unsafe {
        let content_frame: CGRect = msg_send![content, frame];
        let new_frame = CGRect {
            origin: objc2_foundation::CGPoint {
                x: left as f64,
                y: bottom as f64,
            },
            size: content_frame.size,
        };
        let _: () = msg_send![content, setFrame: new_frame];
        // The container documentView wraps content + insets; the scroll
        // view's contentSize follows its frame.
        let container: *mut NSView = msg_send![content, superview];
        if !container.is_null() {
            let container_frame = CGRect {
                origin: objc2_foundation::CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: content_frame.size.width + (left + right) as f64,
                    height: content_frame.size.height + (top + bottom) as f64,
                },
            };
            let _: () = msg_send![&*container, setFrame: container_frame];
        }
    }
}

/// Pure half of [`MacosBackend::sync_external_scroller_padding`]: resolve the
/// author's border plus padding (`StyleRules::content_insets`) to
/// `(top, right, bottom, left)` px and decide whether
/// the scroller's insets changed. Returns `None` when unchanged so the caller
/// skips the AppKit reframe + re-measure. Unset padding resolves to 0 — the
/// framework imposes no default inset on external scrollers; the whole inset
/// is author-driven (see the `external_content_measures` field doc).
/// Host-testable — the reframe half needs a live main-thread NSView.
fn external_scroller_insets_change(
    style: &StyleRules,
    current: (f32, f32, f32, f32),
) -> Option<(f32, f32, f32, f32)> {
    let i = style.content_insets();
    let next = (i.top, i.right, i.bottom, i.left);
    (next != current).then_some(next)
}

#[cfg(test)]
mod external_scroller_padding_tests {
    use super::external_scroller_insets_change;
    use runtime_shared::{Length, StyleRules, Tokenized};

    // Regression: external scrollers (the `codeblock` SDK leaf) used to bake a
    // 20pt inset in the handler AND receive the author's panel padding via
    // Taffy — doubling the visible padding and clipping scrolled text 20pt
    // before the block's edge. The padding is now author-driven end to end:
    // `apply_style` diverts `padding_*` on a registered external scroller to
    // the content's offset inside the documentView (web's `<pre> { padding }`
    // model). These tests pin the resolve + change-detection half; the NSView
    // reframe half needs a live main thread and is exercised by running the
    // website example (Cross-platform page code panels).

    fn padded(t: f32, r: f32, b: f32, l: f32) -> StyleRules {
        StyleRules {
            padding_top: Some(Tokenized::Literal(Length::Px(t))),
            padding_right: Some(Tokenized::Literal(Length::Px(r))),
            padding_bottom: Some(Tokenized::Literal(Length::Px(b))),
            padding_left: Some(Tokenized::Literal(Length::Px(l))),
            ..Default::default()
        }
    }

    #[test]
    fn author_padding_resolves_per_side_top_right_bottom_left() {
        let change = external_scroller_insets_change(&padded(1.0, 2.0, 3.0, 4.0), (0.0, 0.0, 0.0, 0.0));
        assert_eq!(change, Some((1.0, 2.0, 3.0, 4.0)));
    }

    #[test]
    fn unset_padding_means_zero_inset_not_a_baked_default() {
        // A style with NO padding must yield zero insets — the old 20pt
        // handler constant must never resurface as an implicit default.
        let change = external_scroller_insets_change(&StyleRules::default(), (20.0, 20.0, 20.0, 20.0));
        assert_eq!(change, Some((0.0, 0.0, 0.0, 0.0)));
    }

    #[test]
    fn unchanged_insets_skip_the_reframe() {
        // Style re-applies with identical padding (theme cohort re-fires)
        // must not reframe/re-measure — that would schedule a layout pass
        // on every theme toggle for every code block on the page.
        assert_eq!(external_scroller_insets_change(&padded(20.0, 20.0, 20.0, 20.0), (20.0, 20.0, 20.0, 20.0)), None);
        assert_eq!(external_scroller_insets_change(&StyleRules::default(), (0.0, 0.0, 0.0, 0.0)), None);
    }

    #[test]
    fn token_padding_resolves_through_fallback() {
        // Mobile-style resolution: no variable system installed, so a
        // token resolves to its fallback value.
        let style = StyleRules {
            padding_left: Some(Tokenized::token("spacing-lg", Length::Px(16.0))),
            ..Default::default()
        };
        let change = external_scroller_insets_change(&style, (0.0, 0.0, 0.0, 0.0));
        assert_eq!(change, Some((0.0, 0.0, 0.0, 16.0)));
    }

    // Regression: borders take layout space, so the content of a bordered
    // code block must start inside the border as well as the padding;
    // insetting by the padding alone put the text on the border.
    #[test]
    fn regression_scroller_inset_ignored_the_border() {
        let style = StyleRules {
            border_top_width: Some(Tokenized::Literal(1.0)),
            border_left_width: Some(Tokenized::Literal(2.0)),
            ..padded(10.0, 10.0, 10.0, 10.0)
        };
        let change = external_scroller_insets_change(&style, (0.0, 0.0, 0.0, 0.0));
        assert_eq!(change, Some((11.0, 10.0, 10.0, 12.0)));
    }
}

#[cfg(test)]
mod text_area_autosize_tests {
    use super::text_area_autosize_height;

    // Regression: a macOS `text_area` (NSTextView) used to read
    // `intrinsicContentSize` for its layout height, which lagged the frame by a
    // pass and collapsed the box to the bare text height after every edit (the
    // "shrinks to the height of the text" report) — and never applied padding.
    // The autosize math now floors the glyph height at one line and adds the
    // vertical `textContainerInset` back for BOTH edges, so an empty box stays
    // one line tall and a padded box grows to `content + padding`, matching the
    // web `scrollHeight + border` box and iOS `sizeThatFits`.
    //
    // The live measure needs a main-thread NSTextView + layout manager (the
    // `cargo test` harness runs off the main thread), so it's exercised by
    // running the app; this pins the deterministic height arithmetic.

    #[test]
    fn empty_box_floors_at_one_line_plus_padding() {
        // No glyphs (used height 0) must NOT collapse to just the insets —
        // it floors at one line so the field is visible and clickable.
        let h = text_area_autosize_height(0.0, 17.0, 8.0);
        assert_eq!(h, 17.0 + 8.0 * 2.0, "empty box = one line + top & bottom padding");
    }

    #[test]
    fn grows_with_content_above_one_line() {
        // Three wrapped lines (51pt) clears the one-line floor, so the box is
        // content + padding — the autogrow behavior.
        let h = text_area_autosize_height(51.0, 17.0, 8.0);
        assert_eq!(h, 51.0 + 8.0 * 2.0, "multi-line box = content + top & bottom padding");
    }

    #[test]
    fn zero_padding_is_pure_content() {
        // No author padding → no inset added; height is exactly the content
        // (the framework imposes no default padding, like web).
        assert_eq!(text_area_autosize_height(34.0, 17.0, 0.0), 34.0);
    }

    #[test]
    fn negative_inputs_never_produce_negative_height() {
        // Degenerate guards: a negative used height / inset (shouldn't happen,
        // but AppKit metrics are floats) must not push the box off-screen.
        assert_eq!(text_area_autosize_height(-5.0, 0.0, -3.0), 0.0);
    }
}

#[cfg(test)]
mod overflow_tests {
    use backend_apple_core::clip::clips_to_bounds;
    use runtime_shared::{Overflow, StyleRules};

    // Regression: macOS used to ignore `overflow` on non-scroll views entirely,
    // so a styled `overflow: Hidden` parent never clipped its children (iOS /
    // Android / web all did). `apply_style_to_view` now routes the decision here.
    #[test]
    fn overflow_decides_masks_to_bounds() {
        assert_eq!(
            clips_to_bounds(&StyleRules { overflow: Some(Overflow::Hidden), ..Default::default() }),
            Some(true),
            "overflow: Hidden must clip (masksToBounds = true)",
        );
        assert_eq!(
            clips_to_bounds(&StyleRules { overflow: Some(Overflow::Visible), ..Default::default() }),
            Some(false),
            "overflow: Visible must not clip",
        );
        assert_eq!(
            clips_to_bounds(&StyleRules::default()),
            None,
            "unset overflow leaves the layer default (unclipped) alone — a \
             border_radius must NOT promote this to a clip",
        );
    }
}

/// macOS scroll-content compositing policy — the coupled pair of native flags
/// `create_scroll_view` installs on every `NSScrollView` / its `NSClipView`.
///
/// They are coupled on purpose. `copies_on_scroll = false` makes AppKit repaint
/// the *entire* visible rect on every scroll frame (we need it off because the
/// framework positions and animates views by CALayer **transform**, and the
/// copy optimization assumes frame-positioned content — it slices a transformed
/// card to the strip its *untransformed* frame exposes). That forced full
/// repaint is only cheap when the scrolled subtree is **layer-backed**: then it
/// is a GPU recomposite of cached layers, not a CPU `drawRect` pass over the
/// whole viewport's worth of `NSView`s.
///
/// macOS `NSView` is layer-OPTIONAL and the host root is deliberately layer-LESS
/// (forcing `setWantsLayer:` on the host ROOT re-hosts its subtree and
/// detaches a nested `CAMetalLayer`, blanking the GPU canvas), so the scroll documentView's
/// subtree is NOT implicitly layer-backed from above — only individually styled
/// views opt in. We therefore layer-back the documentView explicitly. Mid-tree
/// layer-backing is metal-safe (`apply_style_to_view` already does it on
/// every styled view and the vello canvas renders fine), and AppKit propagates
/// it down to the whole subtree, so one flag GPU-composites all scrolled
/// content. iOS (every `UIView` is layer-backed) and web (the browser
/// compositor) get this for free; this restores parity (CLAUDE.md §7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScrollCompositing {
    /// `NSClipView.copiesOnScroll`.
    pub copies_on_scroll: bool,
    /// `documentView.wantsLayer`.
    pub document_wants_layer: bool,
}

impl ScrollCompositing {
    /// The policy the backend installs.
    pub(crate) const fn policy() -> Self {
        Self { copies_on_scroll: false, document_wants_layer: true }
    }

    /// `policy()` with debug-build env overrides applied, for A/B-ing scroll
    /// perf without recompiling: `IDEALYST_MAC_SCROLL_COPIES=1` re-enables the
    /// copy optimization, `IDEALYST_MAC_SCROLL_LAYER=0` drops the documentView
    /// layer-backing. Identical to `policy()` in release builds.
    pub(crate) fn resolved() -> Self {
        #[allow(unused_mut)]
        let mut p = Self::policy();
        #[cfg(debug_assertions)]
        {
            if let Ok(v) = std::env::var("IDEALYST_MAC_SCROLL_COPIES") {
                p.copies_on_scroll = v != "0";
            }
            if let Ok(v) = std::env::var("IDEALYST_MAC_SCROLL_LAYER") {
                p.document_wants_layer = v != "0";
            }
        }
        p
    }

    /// The jank-free invariant: disabling the copy optimization REQUIRES
    /// layer-backed content. The forbidden state — copy off AND a
    /// non-layer-backed document — is the per-frame full-viewport CPU repaint.
    pub(crate) const fn is_jank_free(self) -> bool {
        self.copies_on_scroll || self.document_wants_layer
    }
}

/// Debug A/B knob (`IDEALYST_MAC_NO_HOVER_TRACKING=1`): suppress all hover
/// `NSTrackingArea` installation, to isolate per-view hover-tracking cost from
/// raw view-count cost during scroll. Always false in release builds.
#[cfg(debug_assertions)]
pub(crate) fn dev_no_hover_tracking() -> bool {
    use std::sync::OnceLock;
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| {
        std::env::var("IDEALYST_MAC_NO_HOVER_TRACKING")
            .map(|v| v != "0")
            .unwrap_or(false)
    })
}

/// The apply-frames skip predicate: a view can be skipped this pass iff its
/// newly-computed frame equals the frame last applied to it. The
/// `compute_and_apply_layout` loop calls this and, on a miss, applies the frame
/// then records it in `last_applied_frame`; eviction is plain `HashMap::remove`
/// at (re)registration / removal sites. Pulled out as a pure fn because the full
/// loop needs a live main-thread AppKit view tree (cargo-test worker threads
/// have no `MainThreadMarker`, so the backend can't be constructed in a unit
/// test). End-to-end behavior is verified live by the `IDEALYST_LAYOUT_TRACE`
/// "applied N/M views" readout (a post-mount event re-frames 0–2 of 3856 views).
fn frame_apply_can_skip(
    last: &HashMap<usize, (f64, f64, f64, f64)>,
    key: usize,
    applied_frame: (f64, f64, f64, f64),
) -> bool {
    last.get(&key) == Some(&applied_frame)
}

#[cfg(test)]
mod frame_apply_skip_tests {
    use super::{frame_apply_can_skip, HashMap};

    // Regression: a reactive event on a large screen (the idea-ui-docs "All
    // Components" page = 3856 views) re-framed EVERY view, freezing ~250 ms per
    // interaction on macOS while web — which reflows only the changed box —
    // stayed smooth. The apply-frames pass now skips any view whose frame is
    // unchanged since the previous pass. This locks the skip rule the loop uses.
    #[test]
    fn second_identical_pass_skips_every_view() {
        // Model two apply-frames passes over the same 3 views with identical
        // computed frames, recording applied frames exactly as the loop does.
        let pass: [(usize, (f64, f64, f64, f64)); 3] = [
            (1, (0.0, 0.0, 100.0, 20.0)),
            (2, (0.0, 24.0, 100.0, 20.0)),
            (3, (0.0, 48.0, 100.0, 20.0)),
        ];
        let mut last: HashMap<usize, (f64, f64, f64, f64)> = HashMap::new();

        // Pass 1: empty cache → nothing skipped, everything applied + recorded.
        let mut applied_1 = 0;
        for (k, f) in pass {
            if !frame_apply_can_skip(&last, k, f) {
                last.insert(k, f);
                applied_1 += 1;
            }
        }
        assert_eq!(applied_1, 3, "first pass must apply all views (empty cache)");

        // Pass 2: identical frames → every view skipped (the regression).
        let applied_2 = pass
            .iter()
            .filter(|(k, f)| !frame_apply_can_skip(&last, *k, *f))
            .count();
        assert_eq!(applied_2, 0, "unchanged second pass must re-frame zero views");
    }

    #[test]
    fn only_the_moved_view_is_reapplied() {
        let mut last: HashMap<usize, (f64, f64, f64, f64)> = HashMap::new();
        last.insert(1, (0.0, 0.0, 100.0, 20.0));
        last.insert(2, (0.0, 24.0, 100.0, 20.0));
        // View 2 grew (a checkbox toggled, reflowing its row); view 1 unchanged.
        assert!(frame_apply_can_skip(&last, 1, (0.0, 0.0, 100.0, 20.0)));
        assert!(!frame_apply_can_skip(&last, 2, (0.0, 24.0, 100.0, 40.0)));
    }

    #[test]
    fn recycled_pointer_after_eviction_is_reapplied() {
        // A freed view's entry is evicted (HashMap::remove) at re-registration,
        // so a new view reusing the pointer is never wrongly skipped — even if
        // its frame coincidentally equals the freed view's last frame.
        let mut last: HashMap<usize, (f64, f64, f64, f64)> = HashMap::new();
        last.insert(7, (0.0, 0.0, 100.0, 20.0));
        last.remove(&7); // eviction at register/remove
        assert!(!frame_apply_can_skip(&last, 7, (0.0, 0.0, 100.0, 20.0)));
    }
}

#[cfg(test)]
mod scroll_compositing_tests {
    use super::ScrollCompositing;

    // Regression: macOS scrolled long pages (the idea-ui-docs "All Components"
    // page mounts ~4000 nodes) with `copiesOnScroll = false` but a NON-layer-
    // backed documentView, so every scroll frame forced a full-viewport CPU
    // `drawRect` pass over thousands of `NSView`s — janky on macOS while web and
    // iOS scrolled the same tree smoothly (both composite every layer). The fix
    // layer-backs the documentView so the forced full repaint is a GPU
    // recomposite. The live `wantsLayer` write needs a main-thread AppKit mount
    // (the `cargo test` harness runs off the main thread, like the other macOS
    // imp tests), so it's exercised by running the app; this pins the policy and
    // its coupling invariant.
    #[test]
    fn copy_off_requires_layer_backed_document() {
        let p = ScrollCompositing::policy();
        assert!(!p.copies_on_scroll, "transform-positioned content needs the copy optimization off");
        assert!(p.document_wants_layer, "copy-off content must be layer-backed to composite on the GPU");
        assert!(p.is_jank_free(), "the installed policy must satisfy the no-CPU-repaint invariant");

        // The exact bug state the regression guards against: copy disabled while
        // the scrolled content stays non-layer-backed.
        let janky = ScrollCompositing { copies_on_scroll: false, document_wants_layer: false };
        assert!(!janky.is_jank_free(), "copy off + non-layer-backed document = per-frame CPU repaint");

        // A frame-positioned backend (copy on) would not need layer-backing.
        let copy_on = ScrollCompositing { copies_on_scroll: true, document_wants_layer: false };
        assert!(copy_on.is_jank_free(), "with the copy optimization on, non-layer-backed content is fine");
    }
}

/// The Taffy style a `create_portal` container view gets, from its target. The
/// container is computed as an orphan root against the viewport (Auto axes fill
/// to the window), so this only carries the flex justify/align that positions the
/// single content child within that frame — the mapping shared by every native
/// backend so content lands where web puts it (Rule #7). Anchored/named targets
/// fall back to `FullScreen`: the anchored path uses
/// `portal::container_style_for_anchor` instead.
fn portal_container_style(target: &runtime_shared::primitives::portal::PortalTarget) -> StyleRules {
    use runtime_shared::primitives::portal::{viewport_container_rules, PortalTarget, ViewportPlacement};
    match target {
        PortalTarget::Viewport(p) => viewport_container_rules(*p),
        _ => viewport_container_rules(ViewportPlacement::FullScreen),
    }
}

/// [`portal_container_style`] for a portal already styled by another
/// placement. `LayoutTree::set_style` merges, so every flex field a placement
/// can set is stated, or the old placement's would survive.
fn portal_container_restyle(target: &runtime_shared::primitives::portal::PortalTarget) -> StyleRules {
    use runtime_shared::{AlignItems, FlexDirection, JustifyContent};
    let mut rules = portal_container_style(target);
    rules.flex_direction.get_or_insert(FlexDirection::Column);
    rules.justify_content.get_or_insert(JustifyContent::FlexStart);
    rules.align_items.get_or_insert(AlignItems::Stretch);
    rules
}

#[cfg(test)]
mod portal_tests {
    use super::portal_container_style;
    use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
    use runtime_shared::{AlignItems, JustifyContent};

    // Regression: a `FullScreen` portal (idea-ui `Modal`) rendered inline at the
    // bottom of its screen on macOS — `insert` reparented it into the main tree
    // instead of keeping it an escaped, viewport-sized root. The container style
    // must stretch its child to fill the window so the Modal's own centering
    // container can center the card. (The escape itself — the `portal_roots`
    // `insert` skip + per-root layout — needs a live AppKit window to verify; this
    // pins the placement style: the shared one-column grid that fills the
    // window, `viewport_container_rules`.)
    #[test]
    fn fullscreen_portal_stretches_its_child() {
        let s = portal_container_style(&PortalTarget::Viewport(ViewportPlacement::FullScreen));
        assert_eq!(s.display, Some(runtime_shared::DisplayKind::Grid));
        assert_eq!(s.grid_template_columns, Some(vec![runtime_shared::TrackSize::Fr(1.0)]));
    }

    #[test]
    fn center_portal_centers_its_child() {
        let s = portal_container_style(&PortalTarget::Viewport(ViewportPlacement::Center));
        assert_eq!(s.align_items, Some(AlignItems::Center));
        assert_eq!(s.justify_content, Some(JustifyContent::Center));
    }
}

/// The set of layout nodes reachable from `root` by walking Taffy's child
/// edges (BFS). The apply-frames pass in [`MacosBackend::compute_and_apply_layout`]
/// uses this to frame ONLY the live host tree.
///
/// Why it matters: `view_to_layout` retains a view for as long as its scope is
/// alive, which — for an orphan-and-cache navigator screen (drawer
/// `MountPolicy::LazyPersistent` / `EagerPersistent`) — outlives the screen's
/// presence in the tree. `clear_children` detaches such a screen's Taffy edge
/// from the outlet (so `compute` no longer recomputes it) but deliberately
/// keeps its views registered for instant re-attach. Framing the *whole*
/// `view_to_layout` map therefore re-applied a stale frame AND re-ran the
/// per-view sync (gradient / icon / corner-radius / transform / on_layout) for
/// every cached, off-screen screen on every pass — making each pass cost
/// O(all views across every screen ever visited) instead of O(current screen).
/// With a persistent drawer that grows without bound as you browse (idea-ui-docs:
/// ~26ms/pass at first paint → ~91ms/pass after ~19 screens, ×3–9 passes per
/// navigation = seconds of nav lag). Scoping to the reachable set fixes it and
/// mirrors `layout_detached_root`'s own subtree-scoped frame write.
fn reachable_layout_nodes(
    layout: &runtime_layout::LayoutTree,
    root: runtime_layout::LayoutNode,
) -> std::collections::HashSet<runtime_layout::LayoutNode> {
    let mut reachable = std::collections::HashSet::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if reachable.insert(n) {
            // LOGICAL children — the NSView tree — so a reactive anchor
            // (a `display: contents` node, absent from the flat layout
            // tree) is reached and framed too. It needs its frame: AppKit
            // clips every descendant's `visibleRect` to its ancestors, so
            // an unframed 0×0 anchor would kill hover tracking and cursor
            // rects for everything under it.
            layout.for_each_logical_child(n, |c| stack.push(c));
        }
    }
    reachable
}

/// The `(view pointer, layout node)` of every registered view reachable
/// from `root` — [`reachable_layout_nodes`]'s walk, with each node's view
/// found through `layout_to_view`. Nodes with no view (the host root's
/// own node when it is not registered) are walked through, not returned.
fn reachable_views(
    layout: &runtime_layout::LayoutTree,
    root: runtime_layout::LayoutNode,
    layout_to_view: &HashMap<runtime_layout::LayoutNode, usize>,
) -> Vec<(usize, runtime_layout::LayoutNode)> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if seen.insert(n) {
            if let Some(key) = layout_to_view.get(&n) {
                out.push((*key, n));
            }
            layout.for_each_logical_child(n, |c| stack.push(c));
        }
    }
    out
}

#[cfg(test)]
mod reachable_tests {
    use super::{reachable_layout_nodes, reachable_views, HashMap};
    use runtime_layout::LayoutTree;

    // The apply pass finds its views through the reverse map: exactly the
    // registered views on screen, never a cached screen's — however many
    // of those stay registered — and an unregistered node (the host
    // root) is walked through, not framed.
    #[test]
    fn reachable_views_are_the_registered_views_on_screen() {
        let mut layout = LayoutTree::new();
        let root = layout.new_node();
        let screen = layout.new_node();
        let child = layout.new_node();
        let cached = layout.new_node();
        let cached_child = layout.new_node();
        layout.add_child(root, screen);
        layout.add_child(screen, child);
        layout.add_child(cached, cached_child);
        let map: HashMap<_, usize> =
            [(screen, 1), (child, 2), (cached, 3), (cached_child, 4)].into_iter().collect();

        let mut views = reachable_views(&layout, root, &map);
        views.sort_by_key(|(k, _)| *k);
        assert_eq!(views, vec![(1, screen), (2, child)]);
    }

    // Regression: navigating a persistent drawer left every visited screen's
    // views in `view_to_layout`, and the apply-frames pass framed ALL of them
    // every pass — so per-pass cost grew O(distinct screens visited) and a
    // single screen change fired 3–9 such passes (seconds of lag on macOS).
    // The fix scopes the pass to the nodes reachable from the host root; a
    // screen `clear_children` detached from the outlet must NOT appear.
    #[test]
    fn detached_screen_subtree_is_excluded() {
        let mut layout = LayoutTree::new();
        // host root → outlet → screen_a(→ a1, a2)
        let root = layout.new_node();
        let outlet = layout.new_node();
        let screen_a = layout.new_node();
        let a1 = layout.new_node();
        let a2 = layout.new_node();
        layout.add_child(root, outlet);
        layout.add_child(outlet, screen_a);
        layout.add_child(screen_a, a1);
        layout.add_child(screen_a, a2);

        // Before navigating away, screen A's whole subtree is reachable.
        let live = reachable_layout_nodes(&layout, root);
        for n in [root, outlet, screen_a, a1, a2] {
            assert!(live.contains(&n), "live tree must include every node");
        }

        // Navigate away: the drawer orphans screen A off the outlet
        // (`clear_children` → `remove_child`) but keeps its nodes registered
        // (persistent cache). Mount screen B in its place.
        layout.remove_child(outlet, screen_a);
        let screen_b = layout.new_node();
        let b1 = layout.new_node();
        layout.add_child(outlet, screen_b);
        layout.add_child(screen_b, b1);

        let live = reachable_layout_nodes(&layout, root);
        // Detached screen A (still registered in `view_to_layout`) must be
        // excluded — that is the whole point of the fix.
        for n in [screen_a, a1, a2] {
            assert!(!live.contains(&n), "detached/cached screen must be excluded from the pass");
        }
        // The active set is exactly root + outlet + screen B.
        assert_eq!(live.len(), 4, "pass touches only the live tree, not cached screens");
        for n in [root, outlet, screen_b, b1] {
            assert!(live.contains(&n));
        }
    }

    /// A reactive anchor is a `display: contents` node — absent from the
    /// flat layout tree `children_of` walks — but it is a real NSView that
    /// MUST be framed: AppKit clips every descendant's `visibleRect` to
    /// its ancestors, so an unframed 0×0 anchor leaves everything under
    /// it unhoverable and cursor-less. The walk is over the logical
    /// (NSView) tree, which reaches the anchor and, through it, its
    /// children.
    #[test]
    fn regression_reactive_anchor_is_reached_and_framed() {
        let mut layout = LayoutTree::new();
        let root = layout.new_node();
        let anchor = layout.new_contents_node();
        let leaf = layout.new_node();
        layout.add_child(anchor, leaf);
        layout.add_child(root, anchor);
        let reachable = reachable_layout_nodes(&layout, root);
        assert!(reachable.contains(&anchor), "the anchor view needs its frame");
        assert!(reachable.contains(&leaf), "…and its children are reached through it");
        // Flat walk alone would miss it — the reason the walk is logical.
        assert!(!layout.children_of(root).contains(&anchor));
    }
}

/// Resolve a deferred cornerRadius (stashed as `idealyst_requested_
/// corner_radius` on the layer by [`apply_style_to_view`] when the
/// view's dimensions weren't known at apply-style time) against the
/// view's now-laid-out bounds. Mirrors `backend_ios_core::style::
/// sync_corner_radius`.
fn sync_corner_radius(view: &NSView) {
    // NSView is layer-optional on AppKit. A view without a layer
    // can't have a stashed `idealyst_requested_corner_radius` either
    // (the apply-style path that writes the key calls `setWantsLayer`
    // first), so the sync is a no-op for unlayered views. Use raw
    // `msg_send!` + null-check instead of `msg_send_id!` (which
    // asserts non-nil and panics on the unlayered case — hit by
    // every external-primitive placeholder and any root NSView that
    // hasn't gone through `apply_style_to_view` yet).
    let layer_ptr: *mut NSObject = unsafe { msg_send![view, layer] };
    if layer_ptr.is_null() {
        return;
    }
    let layer: &NSObject = unsafe { &*layer_ptr };
    let key = NSString::from_str(backend_apple_core::style_reset::REQUESTED_CORNER_RADIUS_KEY);
    let value_ptr: *mut NSObject = unsafe { msg_send![layer, valueForKey: &*key] };
    if value_ptr.is_null() {
        return;
    }
    let value: &NSObject = unsafe { &*value_ptr };
    let requested: f64 = unsafe { msg_send![value, doubleValue] };
    if requested <= 0.0 {
        return;
    }
    let bounds: CGRect = unsafe { msg_send![view, bounds] };
    let half_w = bounds.size.width / 2.0;
    let half_h = bounds.size.height / 2.0;
    let cap = half_w.min(half_h);
    let effective = requested.min(cap.max(0.0));
    set_corner_radius(view, layer, effective);
}

/// Write `view`'s `cornerRadius`, and have the sublayers that paint its box follow.
///
/// AppKit's backing layer turns `masksToBounds` on when `cornerRadius` goes non-zero
/// (read back on a plain `NSView`), which clips children the way web and iOS only do
/// for `overflow` (`backend_apple_core::clip`), and clips away the view's own shadow.
/// The flag is put back straight after, and it stays: a later write of `false` holds.
///
/// Not on a control AppKit paints itself: `NSTextField` and `NSButton` draw a square
/// fill no `cornerRadius` reaches, and they have no children to clip, so AppKit's mask
/// is what rounds them.
fn set_corner_radius(view: &NSView, layer: &NSObject, radius: f64) {
    let before: bool = unsafe { msg_send![layer, masksToBounds] };
    let _: () = unsafe { msg_send![layer, setCornerRadius: radius] };
    if radius_leaves_clip(view) {
        let after: bool = unsafe { msg_send![layer, masksToBounds] };
        if after != before {
            let _: () = unsafe { msg_send![layer, setMasksToBounds: before] };
        }
    }
    backend_apple_core::sublayers::round_named_sublayers(layer, "idealyst_gradient", radius);
}

/// Whether a radius on `view` rounds its layer's paint alone: our flipped host (view,
/// pressable, link, a text area's chrome) and a label, whose fill is the layer's.
fn radius_leaves_clip(view: &NSView) -> bool {
    let is_label: bool = unsafe { msg_send![view, isKindOfClass: view::IdealystLabel::class()] };
    is_label || as_flipped_view(view).is_some()
}

fn length_to_px(len: &runtime_shared::Length) -> CGFloat {
    match len {
        runtime_shared::Length::Px(v) => *v as CGFloat,
        // AppKit does not clamp `cornerRadius`, which is why the caller
        // re-clamps against the explicit dims (see the radius block in
        // `apply_style`). See `Length::FULL_RADIUS_FALLBACK_PX`.
        runtime_shared::Length::Full => {
            runtime_shared::Length::FULL_RADIUS_FALLBACK_PX as CGFloat
        }
        // Viewport units arrive resolved to `Px` (`runtime_vocabulary::viewport_units`).
        runtime_shared::Length::Percent(_)
        | runtime_shared::Length::Auto
        | runtime_shared::Length::FitContent
        | runtime_shared::Length::Vw(_)
        | runtime_shared::Length::Vh(_)
        | runtime_shared::Length::Vmin(_)
        | runtime_shared::Length::Vmax(_)
        | runtime_shared::Length::Dvh(_)
        | runtime_shared::Length::Svh(_)
        | runtime_shared::Length::Lvh(_) => 0.0,
    }
}

// =========================================================================
// Backend trait implementation
// =========================================================================

// =========================================================================
// Layout pass — shared mount + deferred post-mount recompute. Inherent (not
// trait) methods so the trait impl below stays a contiguous block.
// =========================================================================

impl MacosBackend {
    /// Resize every `NSScrollView`'s documentView to its content's bounding
    /// box so AppKit can scroll. The framework parents a scroll view's children
    /// under the OUTER scroll-view Taffy node (see `insert`), so the layout pass
    /// gives each child a real frame relative to the scroll view's content
    /// origin — but Taffy never positions the inner documentView (it has no
    /// Taffy parent). Without sizing it here the documentView stays 0×0 and
    /// clips every laid-out child to nothing. We walk each scroll view's Taffy
    /// descendants (not just direct children — a `min_height: 100%` inner
    /// container clamps to the clip bounds while a Spacer-pushed footer
    /// overflows past it), accumulate the bounding box, and set the documentView
    /// frame to it. Mirrors the iOS backend's `contentSize` sync.
    fn sync_scroll_document_views(&mut self) {
        // Snapshot scroll views first so we don't hold a `view_to_layout`
        // borrow across the per-view frame writes.
        let scrolls: Vec<(Retained<NSView>, runtime_layout::LayoutNode)> = self
            .scroll_view_keys
            .iter()
            // Only `NSScrollView`s: anything else has no documentView to size.
            .filter_map(|k| self.view_to_layout.get(k))
            // Skip a `text_area`'s scroll wrapper: its documentView is the
            // auto-growing NSTextView (sized by AppKit to content), NOT a
            // Taffy-child bounding box. Sizing it here to the (empty) child
            // bbox would clamp it to the clip and kill scroll-past-cap.
            // Skip external content-measured scrollers (SDK leaves like the
            // `codeblock`): their content (the code label) lives inside a
            // handler-built documentView container and is NOT a Taffy child of
            // the scroll node (the node is a measure_fn LEAF). Its Taffy-child
            // bbox is therefore (0,0), and clamping the documentView to that =
            // the clip width — which kills horizontal scroll for code wider
            // than the viewport (the reported bug). The handler's `build` sizes
            // the container to the content, and `sync_external_scroller_padding`
            // keeps it in sync on inset changes, so this pass must leave it be.
            .filter(|(v, _)| {
                !self
                    .external_content_measures
                    .contains_key(&(&**v as *const NSView as usize))
            })
            // Skip a `virtual_grid`: its cells are not Taffy children (the
            // grid engine places them), so the bbox is empty and this pass
            // shrank the grid's document to the viewport — AppKit clamped the
            // scroll offset into it, and a grid scrolled down jumped back to
            // the top whenever a layout pass ran (each newly mounted row
            // dirties the layout). The engine sizes its document to the
            // content in every sync.
            .filter(|(v, _)| !self.virtual_grid_registry.contains_key(&(&**v as *const NSView as usize)))
            // Skip a `virtualizer` for the same reason: its rows are the
            // collection view's items, not Taffy children, so this pass set
            // the collection view (its documentView) to the viewport and
            // AppKit clamped the scroll offset to 0. A horizontal list
            // scrolled far in (a calendar parked at Today) snapped back to its
            // first item on the next layout pass. The flow layout sizes the
            // collection view to its content itself.
            .filter(|(v, _)| !self.virtualizer_instances.contains_key(&(&**v as *const NSView as usize)))
            .map(|(v, n)| (v.clone(), *n))
            .collect();
        for (scroll_view, scroll_layout) in scrolls {
            // Bounding box across the scroll view's Taffy descendants. The
            // walk + projection lives in `layout_policy` so `cargo test` pins
            // it (the AppKit `setFrame:` below needs the main thread + a live
            // window). See `scroll_content_bbox` for the deep-descendant
            // rationale.
            let layout = &self.layout;
            let roots = layout.children_of(scroll_layout);
            let (max_x, max_y) = crate::layout_policy::scroll_content_bbox(
                &roots,
                |n| {
                    let f = layout.frame_of(n);
                    (f.x, f.y, f.width, f.height)
                },
                |n, f| layout.for_each_child(n, f),
            );
            // The documentView fills at least the clip view so short content
            // still paints edge-to-edge; it grows past that to enable scroll.
            // The clamp itself lives in `layout_policy` so it's host-testable —
            // it's the piece that makes a TOP-LEVEL scroll view paint (a
            // window-filling scroll view with short content has a bbox smaller
            // than the viewport; without the clip clamp the documentView would
            // be content-tall and the rest of the window a blank gap).
            let clip: CGRect = unsafe { msg_send![&*scroll_view, bounds] };
            let clip_size = (clip.size.width as f32, clip.size.height as f32);
            let (content_w, content_h) =
                crate::layout_policy::scroll_document_view_size((max_x, max_y), clip_size);
            let doc_ptr: *mut NSView = unsafe { msg_send![&*scroll_view, documentView] };
            if doc_ptr.is_null() {
                continue;
            }
            // Guard: a documentView that lands 0×0 while the scroll view has
            // real, laid-out children (and a real clip) IS the "top-level scroll
            // page renders blank" regression. Warn loudly at the exact pass that
            // caused it so it never again presents as an inexplicably empty
            // window. `scroll_document_view_size` only yields a degenerate size
            // when the clip is also degenerate (pre-first-paint), which the
            // guard excludes — so this fires only on a genuine regression.
            if crate::layout_policy::scroll_document_view_is_degenerate(
                (max_x, max_y),
                (content_w, content_h),
                clip_size,
            ) {
                backend_apple_core::log::apple_log(
                    "[macos] WARNING: scroll view documentView sized 0×0 with \
                     non-empty children — content will render BLANK. This is the \
                     top-level-scroll-blank regression; check scroll_content_bbox \
                     and the apply-frames order in compute_and_apply_layout.",
                );
            }
            let rect = CGRect {
                origin: objc2_foundation::CGPoint { x: 0.0, y: 0.0 },
                size: CGSize { width: content_w as f64, height: content_h as f64 },
            };
            // Unchanged: nothing to commit. A resize of the scroll view
            // itself re-tiles its clip on its own; the reflect below is for
            // a documentView resized after that tile. Every pass rewrote and
            // reflected every scroll view on the page otherwise.
            let current: CGRect = unsafe { msg_send![doc_ptr, frame] };
            if current == rect {
                continue;
            }
            let _: () = unsafe { msg_send![doc_ptr, setFrame: rect] };
            // Commit the programmatic documentView resize to the scroll
            // machinery. AppKit only recomputes the clip view's relationship to
            // the documentView (scroller knobs, contentView bounds, the
            // documentView's visible placement) when the scroll view is told its
            // content changed — `setFrame:` on the documentView alone doesn't
            // trigger that. Without this, a documentView resized AFTER the scroll
            // view's own `tile` (which is exactly our order: apply-frames sets the
            // scroll view frame, then we resize the documentView) can keep stale
            // clip geometry until the first user scroll nudges it. `clipView`
            // (contentView) is the argument AppKit's own scrollers pass.
            let clip_view_ptr: *mut NSObject =
                unsafe { msg_send![&*scroll_view, contentView] };
            if !clip_view_ptr.is_null() {
                let _: () =
                    unsafe { msg_send![&*scroll_view, reflectScrolledClipView: clip_view_ptr] };
            }
        }
    }

    /// The per-view work that MUST run after a view's frame is committed, shared
    /// by the host layout pass ([`compute_and_apply_layout`]) and the
    /// detached/portal pass ([`layout_detached_root`]) so the two CANNOT drift.
    /// A portal path silently missing one of these is exactly what left
    /// content-sized buttons square-cornered inside Modals/Popovers — their
    /// `border-radius` is DEFERRED at apply-style time (bounds 0×0) and only
    /// clamped+applied by `sync_corner_radius` here. Every call is a no-op when
    /// the view has nothing stashed/subscribed. Call AFTER `setFrame:`.
    fn sync_view_after_frame(&self, view: &Retained<NSView>, w: f32, h: f32) {
        // Gradient sublayer → new bounds (CALayer autoresize doesn't fire).
        gradient::sync_gradient_sublayer(view);
        // Icon glyph sublayer scaled/centered to the box (path baked at 24px).
        icon::sync_icon_sublayer(view, w as f64, h as f64);
        // Re-apply a deferred cornerRadius, clamped to half the smaller bound.
        sync_corner_radius(view);
        // Re-trace the box shadow's `shadowPath` against the new bounds. MUST
        // run after `sync_corner_radius` so the path follows the final clamped
        // curve. The path is in layer coordinates and does not track a resize,
        // so without this a shadow keeps the shape it had at its first layout —
        // and a view whose bounds were 0×0 at apply-style time (the deferred
        // case above) would never get a path at all, silently falling back to
        // CoreAnimation's offscreen alpha-channel derivation.
        shadow::sync_shadow_path(view);
        // Same for a dashed / dotted border's `CAShapeLayer` path and its
        // perimeter-fitted dash pattern — also after `sync_corner_radius`.
        border::sync_border_dash(view);
        // Re-resolve transforms against the real bounds.
        animated::sync_transform_after_layout(view, &self.animated_states);
        // Feed `.container()` inline-size subscribers (container queries).
        handles::fire_layout_for_view(handles::view_key(&**view), w, h);
        // A `text_area`: deterministically fill the chrome container with its
        // scroll view (and re-pin the inner text view width to the clip). The
        // scroll view's autoresize-from-a-0×0-create-frame is unreliable —
        // leaving the clip NARROWER than the box, so the text wraps to more lines
        // than the measure_fn accounted for and the bottom of the content gets
        // clipped (reported). With the clip == the box width == the measured
        // width, the displayed height matches the reported (Taffy) height.
        if is_text_area_container(&**view) {
            if let Some(tv) = text_area_inner_text_view(&**view) {
                let scroll: *mut NSView = unsafe { msg_send![&*tv, enclosingScrollView] };
                if !scroll.is_null() {
                    let bounds: CGRect = unsafe { msg_send![&**view, bounds] };
                    let _: () = unsafe { msg_send![scroll, setFrame: bounds] };
                    // Match the documentView width to the (now-correct) clip so it
                    // wraps at the visible width; height stays measure-owned.
                    let cur: CGRect = unsafe { msg_send![&*tv, frame] };
                    let _: () = unsafe {
                        msg_send![&*tv, setFrameSize: CGSize { width: bounds.size.width, height: cur.size.height }]
                    };
                }
            }
        }
    }

    /// Recompute Taffy from `root_layout` against `(width, height)` and commit
    /// every registered view's frame (plus gradient/corner-radius/transform
    /// post-layout sync), then lay out the detached private-layer roots.
    ///
    /// Shared by `finish` (the one-time mount pass) and `run_layout_pass_global`
    /// (the deferred post-mount pass scheduled by reactive `apply_style`). Pure
    /// view-tree commit — the caller owns viewport derivation, root parenting,
    /// and the reactive-viewport mirror.
    /// Turn on the host window's automatic key-view loop the first time the
    /// window is reachable, then latch so it runs at most once.
    ///
    /// AppKit's Tab focus traversal walks a ring threaded through
    /// `NSView.nextKeyView`. Idealyst builds a hand-rolled `FlippedView`/CALayer
    /// tree with AppKit control leaves (`NSTextField`, `NSTextView`, `NSButton`,
    /// `NSSlider`, …) dropped in, and never threads that ring — so the ring is
    /// empty and Tab out of a focused field goes nowhere (the reported "Field
    /// doesn't jump to the next element" bug). `autorecalculatesKeyViewLoop`
    /// hands ring maintenance to AppKit: it derives the loop from the view
    /// geometry/hierarchy (which is our Taffy layout order, i.e. document order)
    /// and re-derives it as views are inserted/removed — exactly right for our
    /// dynamic tree, and it filters to the views that answer `canBecomeKeyView`.
    ///
    /// Which controls Tab actually *stops* on beyond text fields is governed by
    /// macOS's own "Full Keyboard Access" setting (`NSApp.fullKeyboardAccess`),
    /// the platform-native convention every Mac app follows — we thread the ring;
    /// the OS decides reachability. The window isn't available at `new()`, so we
    /// enable this on the first layout pass that sees a non-nil window.
    fn enable_key_view_loop(&mut self) {
        if self.key_view_loop_enabled {
            return;
        }
        let Some(root) = self.host_root.as_ref() else { return };
        let window: *mut objc2_app_kit::NSWindow = unsafe { msg_send![&**root, window] };
        if window.is_null() {
            // Window not attached yet (pre-`setContentView:`); try again next pass.
            return;
        }
        unsafe {
            let _: () = msg_send![window, setAutorecalculatesKeyViewLoop: true];
            let _: () = msg_send![window, recalculateKeyViewLoop];
        }
        self.key_view_loop_enabled = true;
    }

    pub(crate) fn compute_and_apply_layout(
        &mut self,
        root_layout: runtime_layout::LayoutNode,
        width: f32,
        height: f32,
    ) {
        // Enable the host window's key-view loop once it's reachable (the host
        // wires `host_root.window` just before the first render). See
        // `enable_key_view_loop` for the full rationale.
        self.enable_key_view_loop();

        let trace_split = layout_trace_enabled();
        let t_compute = if trace_split { Some(std::time::Instant::now()) } else { None };
        self.layout.compute(root_layout, width, height);
        let compute_us = t_compute.map(|t| t.elapsed().as_micros());
        let t_apply = if trace_split { Some(std::time::Instant::now()) } else { None };

        // Apply frames to the views in the ACTIVE host tree — the nodes
        // reachable from `root_layout`. We don't recurse through
        // `NSView.subviews` because some views may not yet be attached at
        // finish time (matches the iOS rationale); we walk Taffy's own child
        // edges instead, which also excludes detached subtrees.
        //
        // Iterating the full `view_to_layout` map here re-framed every view
        // ever created, including the off-screen subtrees of orphan-and-cached
        // navigator screens (drawer `MountPolicy::*Persistent`) that
        // `clear_children` removed from the tree but left registered for
        // instant re-attach. `compute(root_layout, …)` above doesn't recompute
        // those, so framing them wrote stale frames and ran the per-view sync
        // for nothing — O(all views across every screen visited) per pass.
        // See `reachable_layout_nodes` for the full rationale + regression;
        // `reachable_views` is the same walk, keyed to the views.
        let reachable_phase = PassPhase::start("layout_apply_reachable");
        let snapshot = reachable_views(&self.layout, root_layout, &self.layout_to_view);
        drop(reachable_phase);
        let frames_phase = PassPhase::start("layout_apply_frames");
        // Disable Core Animation's implicit actions for the whole apply-frames
        // pass: a layout-driven `setFrame:` on a layer-backed view otherwise
        // eases to its new origin over ~0.25s, gliding a beat behind sibling
        // GPU content (e.g. the media selection ring lagging the dragged image).
        // Explicit animations (the animation system's `addAnimation`) are
        // unaffected — this only suppresses the default implicit ones.
        unsafe {
            let _: () = msg_send![objc2::class!(CATransaction), begin];
            let _: () = msg_send![objc2::class!(CATransaction), setDisableActions: true];
        }
        let total_views = snapshot.len();
        let mut applied_views = 0usize;
        for (key, layout_node) in snapshot {
            let frame = self.layout.frame_of(layout_node);
            // The map's retained NSView is the source of truth for
            // applying the frame — we keep that strong ref so the
            // view is alive while we touch it.
            let Some((view, _)) = self.view_to_layout.get(&key) else {
                continue;
            };
            // The layout box, moved by the view's percent translate. That
            // rests in the frame so AppKit's own geometry (control tracking,
            // hover, cursors) follows it; a `transitions { transform }`
            // plays in the layer. See `animated::AnimatedState`.
            let (offset_x, offset_y) = animated::take_frame_offset(
                view,
                &self.animated_states,
                frame.width as f64,
                frame.height as f64,
            );
            let rect = CGRect {
                origin: objc2_foundation::CGPoint {
                    x: frame.x as f64 + offset_x,
                    y: frame.y as f64 + offset_y,
                },
                size: CGSize {
                    width: frame.width as f64,
                    height: frame.height as f64,
                },
            };
            // Skip views whose frame is unchanged since the last pass: re-frame
            // only the subtree a reactive event actually reflowed, not every
            // view on screen. The compute above is deterministic, so an unchanged
            // input frame yields bit-identical output — exact equality is right.
            // See `last_applied_frame` for the size-dependence invariant that
            // makes skipping `sync_view_after_frame` safe here.
            let applied_frame = (rect.origin.x, rect.origin.y, rect.size.width, rect.size.height);
            if frame_apply_can_skip(&self.last_applied_frame, key, applied_frame) {
                continue;
            }
            let _: () = unsafe { msg_send![&**view, setFrame: rect] };
            // Gradient/icon sublayer resize + deferred cornerRadius + percent
            // transform re-resolve + container-query feed. Shared verbatim with
            // the detached/portal pass so the two can't drift (see the method).
            self.sync_view_after_frame(view, frame.width, frame.height);
            self.last_applied_frame.insert(key, applied_frame);
            applied_views += 1;
        }
        unsafe {
            let _: () = msg_send![objc2::class!(CATransaction), commit];
        }
        drop(frames_phase);
        if let (Some(cu), Some(ta)) = (compute_us, t_apply) {
            eprintln!(
                "[layout-split] compute {:.2}ms · apply-frames {:.2}ms — applied {}/{} views",
                cu as f64 / 1000.0,
                ta.elapsed().as_secs_f64() * 1000.0,
                applied_views,
                total_views,
            );
        }

        // (Scroll documentView sizing is deferred to the END of this method — it
        // must run AFTER the detached + portal subtrees are laid out, or a scroll
        // view inside a portal (e.g. an idea-ui Modal's body) gets a documentView
        // sized against stale/uncomputed frames and its content is clipped /
        // un-hit-testable. See the `sync_scroll_document_views` call below.)

        // Keep every detached (screen_recorder private-layer) overlay window
        // covering the host's content area BEFORE we recompute its contents.
        // `addChildWindow:ordered:` tracks the host's moves (origin) but not
        // its size, so on a window resize the overlay would keep its old size
        // and the toolbar inside it would lay out against stale bounds. Rewrite
        // each overlay's frame to the host's current content rect (screen
        // coords) when the size drifts — gated by `detached_overlay_needs_resize`
        // so we don't fight AppKit's per-frame child-window move tracking.
        if !self.detached_window_roots.is_empty() {
            if let Some(host_content) = self.host_content_rect_screen() {
                let target = (host_content.size.width as f32, host_content.size.height as f32);
                for window in self.detached_window_roots.values() {
                    let cur: CGRect = unsafe { msg_send![&**window, frame] };
                    let current = (cur.size.width as f32, cur.size.height as f32);
                    if crate::layout_policy::detached_overlay_needs_resize(current, target) {
                        // `display: true` so the resized backing repaints this
                        // pass rather than on the next event-loop turn.
                        let _: () = unsafe {
                            msg_send![&**window, setFrame: host_content, display: true]
                        };
                    }
                }
            }
        }

        // Lay out every detached private-layer root. These live in their own
        // borderless overlay windows and never enter the host tree, so the
        // host-root compute above doesn't reach them — but realize
        // has by now inserted their children (toolbar, preview). Compute each
        // against its overlay window's (now host-synced) content size so the
        // toolbar fills + positions correctly inside its window.
        let detached: Vec<(usize, CGSize)> = self
            .detached_window_roots
            .iter()
            .map(|(key, window)| {
                let frame: CGRect = unsafe { msg_send![&**window, frame] };
                let content: CGRect =
                    unsafe { msg_send![&**window, contentRectForFrameRect: frame] };
                (*key, content.size)
            })
            .collect();
        let post = PassPhase::start("layout_post_detached_portals");
        for (key, size) in detached {
            self.layout_detached_root(key, size);
        }

        // Lay out each portal container against the FULL viewport. A portal is
        // its own orphan Taffy root (not reachable from the host root computed
        // above; `insert` keeps it escaped via `portal_roots`), so it needs an
        // explicit compute — `layout_detached_root` computes it against the given
        // size (Auto axes fill to the viewport) and frames its subtree. Mirrors
        // iOS, where `run_layout_pass_global` computes every Taffy root against
        // the viewport. Without this the portal subtree kept a 0/stale frame.
        if !self.portal_roots.is_empty() {
            let portal_size = CGSize { width: width as f64, height: height as f64 };
            let portal_keys: Vec<usize> = self.portal_roots.keys().copied().collect();
            for key in portal_keys {
                self.layout_detached_root(key, portal_size);
            }
            // The main tree and the panels' sizes are final here, so a panel
            // that moved or resized is on its trigger in this same commit.
            // Implicit actions off, as for the frames above.
            unsafe {
                let _: () = msg_send![objc2::class!(CATransaction), begin];
                let _: () = msg_send![objc2::class!(CATransaction), setDisableActions: true];
            }
            for pin in self.portal_instances.values().filter_map(|e| e.pin.as_ref()) {
                pin.borrow_mut().place_after_layout();
            }
            unsafe {
                let _: () = msg_send![objc2::class!(CATransaction), commit];
            }
        }

        // Virtualized rows are detached roots too (built by `mount_item`,
        // parented on the AppKit side only); a reactive change inside a
        // mounted row reaches them only here. Before the documentView
        // sizing below, which reads their frames.
        drop(post);
        let post = PassPhase::start("layout_post_virtualizer_rows");
        self.relayout_dirty_virtualizer_rows();
        drop(post);

        // Size every NSScrollView's documentView to its content's bounding box —
        // LAST, so it sees the final frames of EVERY subtree (main, detached, and
        // portal). The framework parents a scroll view's children under the OUTER
        // scroll-view Taffy node (mirroring iOS's single-UIScrollView model), so
        // the layout passes above gave each child a real frame; the inner
        // documentView is a native-only container Taffy never positions, so
        // without sizing it here it stays 0×0 and clips its children to nothing.
        // Critically it must run after the portal pass: a scroll view inside a
        // portal (an idea-ui Modal's scrollable body) would otherwise be sized
        // against stale frames and its content — including the action buttons —
        // would be clipped and un-hit-testable (the "modal renders but nothing is
        // pressable" bug). Mirrors iOS's `contentSize` sync.
        let post = PassPhase::start("layout_post_scroll_documents");
        self.sync_scroll_document_views();
        drop(post);

        // Refresh each sticky child's cached natural-y against the fresh
        // Taffy frames, then re-tick so pins re-apply immediately (a
        // route swap or content growth moves the natural position; the
        // scroll observer alone only fires on actual scrolls). Mirrors
        // the iOS layout-pass hook.
        let post = PassPhase::start("layout_post_sticky");
        sticky::refresh_layout_positions(
            &mut self.sticky_registry,
            &self.layout,
            &self.view_to_layout,
        );
        sticky::tick_all(self);
        drop(post);
        // Re-window every `virtual_grid` now that Taffy has sized its
        // scroller. This is where a grid learns its viewport for the
        // FIRST time — `create_virtual_grid` runs before layout, so
        // without this pass a freshly-mounted grid sits empty until
        // the user happens to scroll it.
        let post = PassPhase::start("layout_post_virtual_grid");
        virtual_grid::sync_all(self);
        // Each mounted cell's contents, against the cell's box: cell roots
        // are Taffy roots the pass above never reaches.
        virtual_grid::layout_cells(self);
        drop(post);
        // With `debug-stats`, break the pass down by phase: runtime-layout's
        // compute phases and the steps above (drains the phase counters).
        #[cfg(feature = "debug-stats")]
        if trace_split {
            let mut phases: Vec<_> = runtime_shared::debug::take_phase_counters()
                .into_iter()
                .filter(|(k, _)| k.starts_with("layout_"))
                .collect();
            phases.sort_by_key(|(k, _)| *k);
            let line: Vec<String> = phases
                .iter()
                .map(|(k, c)| format!("{k} {}×{:.2}ms", c.call_count, c.total_us as f64 / 1000.0))
                .collect();
            eprintln!("[layout-phases] {}", line.join(" · "));
        }
    }

    /// The host window's current content rect in SCREEN coordinates, or `None`
    /// before the host root is attached to a window. Used to keep the
    /// private-layer overlay child windows sized to the app's drawable area
    /// across host resizes (`addChildWindow:` only tracks moves, not size).
    fn host_content_rect_screen(&self) -> Option<CGRect> {
        let host = self.host_root.as_ref()?;
        let win_ptr: *mut objc2_app_kit::NSWindow = unsafe { msg_send![&**host, window] };
        if win_ptr.is_null() {
            return None;
        }
        let frame: CGRect = unsafe { msg_send![win_ptr, frame] };
        let content: CGRect = unsafe { msg_send![win_ptr, contentRectForFrameRect: frame] };
        Some(content)
    }

    /// Deferred post-mount layout pass: recompute from the stashed root against
    /// the host's *current* bounds and re-commit frames. Scheduled (coalesced)
    /// by [`schedule_layout_pass`] when a reactive `apply_style` resizes an
    /// already-mounted node — the case `finish` (mount-only) never revisits.
    /// Bails quietly before the first `finish` (no root yet) or when the host
    /// has no usable bounds.
    pub(crate) fn run_layout_pass_global(&mut self) {
        let Some(root_layout) = self.root_layout else {
            return;
        };
        let Some(host) = self.host_root.clone() else {
            return;
        };
        let mut bounds: CGRect = unsafe { msg_send![&host, bounds] };
        if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
            let frame: CGRect = unsafe { msg_send![&host, frame] };
            bounds = frame;
        }
        if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
            return;
        }
        self.compute_and_apply_layout(
            root_layout,
            bounds.size.width as f32,
            bounds.size.height as f32,
        );
    }

    /// Run a layout pass **synchronously** — compute from the stashed root and
    /// commit frames now, instead of the coalesced microtask that
    /// [`schedule_layout_pass`] posts. A navigator screen-swap calls this right
    /// after inserting the incoming screen so it is laid out BEFORE the next
    /// paint; without it the freshly-inserted subtree shows for one runloop turn
    /// unsized (the navigation "flash"/delay). Safe to call from inside a
    /// `with_global_backend` block — it only needs `&mut self`.
    pub fn run_layout_pass_now(&mut self) {
        if layout_trace_enabled() {
            let started = std::time::Instant::now();
            self.run_layout_pass_global();
            let fires = IDLE_FIRE_COUNT.with(|c| c.get());
            eprintln!(
                "[layout-trace] pass (nav-sync) {:.2}ms — idle-fires so far this run: {fires}",
                started.elapsed().as_secs_f64() * 1000.0
            );
            return;
        }
        self.run_layout_pass_global();
    }
}

// The backend mechanism, as inherent methods. `newcore.rs` adapts them
// onto `runtime_scene::Host` + the `runtime_vocabulary::caps::*Ops`
// capability traits, one delegation per method. The `_impl` suffix keeps
// the adapter's call sites unambiguous.
impl MacosBackend {

    /// Navigator abstraction calls this after every command (see the trait doc).
    pub(crate) fn schedule_layout_pass_impl() {
        crate::imp::schedule_layout_pass();
    }

    pub(crate) fn platform_impl(&self) -> runtime_shared::Platform {
        runtime_shared::Platform::MacOs
    }

    /// Theme the host surface behind the rendered tree — the AppKit window's
    /// content area. On web the page `<body>` shows through a background-less
    /// root; an AppKit window instead clears to the system window background
    /// (dark in dark mode), so a root view with no `background` leaves the
    /// window dark. The theme SDK routes the theme's `color-background` token
    /// here (see `idea-theme`'s `apply_host_surface_from_tokens`); we paint the
    /// host root's CALayer with it so a bg-less root defaults to the theme
    /// background, matching web. Native backends apply `color.value()` directly
    /// (no `var(--…)` indirection), and the SDK re-calls this on theme swap so
    /// the window re-resolves. No-op before the host root is installed — the
    /// next call (every swap re-invokes) repaints once it exists.
    pub(crate) fn set_app_background_impl(&mut self, color: &runtime_shared::Tokenized<runtime_shared::Color>) {
        let Some(host) = self.host_root.as_ref() else {
            return;
        };
        // `.value()` is the resolved literal/fallback — the form native backends
        // apply directly (the same `Tokenized` value a styled `background` token
        // resolves to).
        //
        // Paint the host **NSWindow's** `backgroundColor`, NOT the host root
        // view's layer. Forcing `setWantsLayer:true` on the host root (the old
        // impl) makes AppKit give the root an implicit CALayer and re-host its
        // subtree — which DETACHES a child `CAMetalLayer` (the vello GPU canvas)
        // from the render server, blanking the canvas. The window's content
        // background sits behind the (layer-optional, bg-less) root view and
        // shows through exactly the same, without touching any view's layer.
        //
        // `host_root.window` is non-nil after `setContentView:` (the same
        // guarantee `create_private_layer_window` + the toolbar SDK rely on);
        // no-op before then — every theme swap re-invokes once it exists.
        let ns_color = color_to_nscolor(color.value());
        unsafe {
            let win_ptr: *mut objc2_app_kit::NSWindow = msg_send![&**host, window];
            if win_ptr.is_null() {
                return;
            }
            let _: () = msg_send![win_ptr, setBackgroundColor: &*ns_color];
        }
    }

    pub(crate) fn set_keyboard_sink_impl(&mut self, sink: Option<runtime_shared::primitives::key::KeyboardSink>) {
        keyboard::set_keyboard_sink(self, sink);
    }

    pub(crate) fn set_pointer_sink_impl(&mut self, sink: Option<runtime_shared::pointer_input::PointerSink>) {
        pointer::set_pointer_sink(self, sink);
    }

    pub(crate) fn set_pointer_lock_impl(&mut self, locked: bool) {
        pointer::set_pointer_lock(self, locked);
    }

    pub(crate) fn set_cursor_hidden_impl(&mut self, hidden: bool) {
        pointer::set_cursor_hidden(self, hidden);
    }

    /// Report the app-situation facts (focus, visibility, reduce motion,
    /// fine pointer) and follow them live; `after_report` runs after every
    /// live report. Called once per boot by `newcore::start_with`. See
    /// `imp/app_state.rs`.
    pub fn install_app_state_observers(&mut self, after_report: Rc<dyn Fn()>) {
        self.app_state_observers = app_state::install(self.mtm, after_report.clone());
        self.appearance_observer = app_state::observe_appearance(self.mtm, after_report);
    }

    /// Install the app-wide user-activity source: one passive `NSEvent`
    /// local monitor that calls `runtime_shared::user_activity::report` on
    /// every press, key press, wheel or trackpad gesture in any of the app's
    /// windows and returns the event unchanged; `after_report` runs after
    /// every report that ticked. Called once per boot by
    /// `newcore::start_with`; a second call replaces (and so removes) the
    /// first monitor. See `imp/user_activity.rs`.
    pub fn install_user_activity_source(&mut self, after_report: Rc<dyn Fn()>) {
        // Drop the old monitor before adding the new one so the two never
        // both report the same event.
        self.user_activity = None;
        self.user_activity = user_activity::install(after_report);
    }

    /// Whether the pointer source currently holds a hidden cursor (lock or
    /// `set_cursor_hidden`). Diagnostics / the AppKit integration test.
    #[doc(hidden)]
    pub fn cursor_hidden_by_pointer_source(&self) -> bool {
        pointer::cursor_hidden_applied()
    }

    /// Test seam for the AppKit integration test: let a pointer lock be
    /// granted while the (background) test process is not the active app.
    #[doc(hidden)]
    pub fn pointer_lock_skip_active_gate_for_tests(&mut self, skip: bool) {
        pointer::skip_active_gate_for_tests(skip);
    }

    /// Whether the pointer source holds a lock. Diagnostics / tests.
    #[doc(hidden)]
    pub fn pointer_lock_held(&self) -> bool {
        pointer::is_locked()
    }

    // Native render introspection (parity testing) — reads the live
    // NSView/CALayer/NSFont state. Available whenever the robot bridge can
    // call it (no extra feature needed); only the phase-timer cost
    // attribution inside stays behind `debug-stats`. See `imp/introspect.rs`.
    pub(crate) fn supports_native_introspection_impl(&self) -> bool {
        true
    }

    pub(crate) fn supports_screenshot_impl(&self) -> bool {
        // Capability, not current state: AppKit can always rasterize a
        // view hierarchy. A capture before the host root is installed
        // (or before first layout) returns an error rather than failing
        // this gate — see `capture_screenshot`.
        true
    }

    pub(crate) fn capture_screenshot_impl(
        &self,
        done: Box<dyn FnOnce(Result<runtime_shared::Screenshot, String>)>,
    ) {
        let Some(view) = self.host_root.clone() else {
            return done(Err("no host root installed yet".into()));
        };
        // On a later turn: the caller holds the backend's borrow, and a
        // capture makes AppKit lay out, which mounts the rows a list then shows.
        // Their mount borrows the backend ("RefCell already borrowed", an
        // abort out of AppKit's frame).
        runtime_shared::scheduling::schedule_microtask(move || done(screenshot::capture(&view)));
    }

    pub(crate) fn url_opener_impl(&self) -> Option<std::rc::Rc<dyn Fn(&str)>> {
        // The OS service, shared with the GPU shells on this OS.
        Some(std::rc::Rc::new(url_opener::open))
    }

    pub(crate) fn fullscreen_setter_impl(&self) -> Option<std::rc::Rc<dyn Fn(bool)>> {
        Some(std::rc::Rc::new(|enabled: bool| {
            // NSApp.mainWindow.toggleFullScreen: — raw msg_send + class!()
            // to avoid pulling typed NSApplication/NSWindow bindings,
            // matching `color_scheme`. `toggleFullScreen:`
            // FLIPS state, so read the current state first
            // (NSWindowStyleMaskFullScreen = 1 << 14) and only toggle when
            // it differs from the requested one — keeps `set_fullscreen`
            // idempotent.
            unsafe {
                let app: *mut NSObject =
                    msg_send![objc2::class!(NSApplication), sharedApplication];
                if app.is_null() {
                    return;
                }
                let window: *mut NSObject = msg_send![app, mainWindow];
                if window.is_null() {
                    return;
                }
                let style_mask: usize = msg_send![window, styleMask];
                let is_fullscreen = (style_mask & (1 << 14)) != 0;
                if is_fullscreen != enabled {
                    let _: () =
                        msg_send![window, toggleFullScreen: std::ptr::null::<NSObject>()];
                }
            }
        }))
    }

    pub(crate) fn color_scheme_impl(&self) -> runtime_shared::ColorScheme {
        app_state::read_color_scheme()
    }

    /// A reactive anchor (`Host::create_anchor`): the node the scene
    /// swaps a hole's subtree under. It is a real view — the scene holds
    /// it as a stable handle and parents the subtree's views under it —
    /// but it must not exist for layout or hit-testing, because the
    /// author never wrote it: web renders it `display: contents`, and a
    /// plain view in its place is a flex item that hugs a fill-me child
    /// and stacks a row's children vertically (every native backend
    /// shares `runtime_layout`, which pins the shapes). So it registers
    /// a contents node, whose children link into the real ancestor and
    /// whose own frame is that ancestor's box at the origin — the
    /// children's frames stay correct under this view unchanged, and the
    /// view keeps a real frame because AppKit clips every descendant's
    /// `visibleRect` (hover tracking, cursor rects) to its ancestors —
    /// and the view is hit-transparent for itself with its subviews
    /// tested regardless of its frame (`FlippedView::set_layout_transparent`).
    pub(crate) fn create_anchor_impl(&mut self) -> MacosNode {
        let view = FlippedView::new(self.mtm);
        view.set_layout_transparent();
        let view: Retained<NSView> = Retained::into_super(view);
        let _ = self.layout_for_view_with(&view, |layout| layout.new_contents_node());
        MacosNode::View(view)
    }

    pub(crate) fn create_view_impl(&mut self, a11y: &runtime_shared::accessibility::AccessibilityProps) -> MacosNode {
        let view = FlippedView::new(self.mtm);
        let view: Retained<NSView> = Retained::into_super(view);
        let _ = self.layout_for_view(&view);
        let node = MacosNode::View(view);
        // View has no default a11y role (transparent container); pass
        // None and let `a11y::apply` skip role writing entirely when
        // author code hasn't supplied one.
        a11y::apply(
            &node,
            a11y,
            runtime_shared::accessibility::default_role(
                runtime_shared::accessibility::PrimitiveKind::View,
            ),
        );
        node
    }

    /// A `Presence` placeholder: layout-transparent like a reactive anchor
    /// (`create_anchor_impl`) — a `runtime_layout` contents node, so the
    /// presence child lays out as the direct child of presence's parent —
    /// but minted as a `PresencePlaceholderView` instead of a
    /// `FlippedView`, whose `hitTest:` descends geometrically through
    /// collapsed wrappers INSIDE the child as well (see
    /// `presence_deep_hit`).
    ///
    /// Contents, not in-flow: an in-flow placeholder is a real flex item,
    /// and a `position: absolute; bottom: md` alert inside it would sit in
    /// a full-width, zero-height native view that `hitTest:` never
    /// descends into, though layout places the alert against its
    /// positioned ancestor. Upgrading the placeholder to `absolute; inset: 0` in `insert` is not
    /// enough — it still leaves a box in the way (padding, `flex_grow`).
    /// A contents node also keeps the toast stack stacking with its gap —
    /// the cards are the column's own flex items. The view itself is
    /// framed to the real ancestor's box (`frame_of` on a contents node),
    /// so AppKit's visibleRect / tracking-area clipping never sees a
    /// collapsed ancestor.
    ///
    /// No a11y here: the presence handler applies a non-default bag through
    /// `update_accessibility` (the `PresenceOps` contract), so the `_a11y`
    /// argument is intentionally unused.
    pub(crate) fn create_presence_placeholder_impl(
        &mut self,
        _a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        let view = callbacks::PresencePlaceholderView::new(self.mtm);
        let view: Retained<NSView> = Retained::into_super(view);
        let _ = self.layout_for_view_with(&view, |layout| layout.new_contents_node());
        MacosNode::View(view)
    }

    pub(crate) fn install_touch_handler_impl(
        &mut self,
        node: &MacosNode,
        handler: runtime_shared::TouchHandler,
    ) {
        // Every `create_view` mints a `FlippedView`, which translates
        // `mouseDown/Dragged/Up` into the handler (see `view.rs`). Other node
        // kinds (NSTextField labels, native controls) don't carry an `on_touch`
        // slot, so the vocabulary never calls us with them.
        let MacosNode::View(view) = node else {
            return;
        };
        let cls = objc2::class!(IdealystFlippedView);
        let is_flipped: bool = unsafe { msg_send![&**view, isKindOfClass: cls] };
        if !is_flipped {
            return;
        }
        // SAFETY: just confirmed the dynamic class is `IdealystFlippedView`;
        // its layout is `NSView` extended with our ivars, ABI-compatible here.
        let flipped: &FlippedView = unsafe { &*(Retained::as_ptr(view) as *const FlippedView) };
        flipped.set_handler(handler);
    }

    pub(crate) fn install_wheel_handler_impl(
        &mut self,
        node: &MacosNode,
        handler: runtime_shared::WheelHandler,
    ) {
        // Same FlippedView path as `install_touch_handler`: the view's
        // `magnify:` / `scrollWheel:` overrides route to this handler.
        let MacosNode::View(view) = node else {
            return;
        };
        let cls = objc2::class!(IdealystFlippedView);
        let is_flipped: bool = unsafe { msg_send![&**view, isKindOfClass: cls] };
        if !is_flipped {
            return;
        }
        // SAFETY: dynamic class confirmed `IdealystFlippedView`; layout is
        // `NSView` + our ivars, ABI-compatible here.
        let flipped: &FlippedView = unsafe { &*(Retained::as_ptr(view) as *const FlippedView) };
        flipped.set_wheel_handler(handler);
    }

    pub(crate) fn install_hover_handler_impl(
        &mut self,
        node: &MacosNode,
        handler: runtime_shared::HoverHandler,
    ) {
        // Same FlippedView path as `install_touch_handler`: the view's
        // tracking-area `mouseEntered:` / `mouseExited:` route to this handler.
        let MacosNode::View(view) = node else {
            return;
        };
        let cls = objc2::class!(IdealystFlippedView);
        let is_flipped: bool = unsafe { msg_send![&**view, isKindOfClass: cls] };
        if !is_flipped {
            return;
        }
        // SAFETY: dynamic class confirmed `IdealystFlippedView`; layout is
        // `NSView` + our ivars, ABI-compatible here.
        let flipped: &FlippedView = unsafe { &*(Retained::as_ptr(view) as *const FlippedView) };
        flipped.set_hover_handler(handler);
    }

    pub(crate) fn install_focus_handler_impl(
        &mut self,
        node: &MacosNode,
        handler: runtime_shared::FocusWithinHandler,
    ) {
        // Same FlippedView path as `install_hover_handler`: the handler sits
        // on the view, and `view::report_focus_within` walks from whichever
        // responder took / lost focus up through its ancestors to find it.
        let MacosNode::View(view) = node else {
            return;
        };
        let cls = objc2::class!(IdealystFlippedView);
        let is_flipped: bool = unsafe { msg_send![&**view, isKindOfClass: cls] };
        if !is_flipped {
            return;
        }
        // SAFETY: dynamic class confirmed `IdealystFlippedView`; layout is
        // `NSView` + our ivars, ABI-compatible here.
        let flipped: &FlippedView = unsafe { &*(Retained::as_ptr(view) as *const FlippedView) };
        flipped.set_focus_within_handler(handler);
    }

    pub(crate) fn install_file_drop_handler_impl(
        &mut self,
        node: &MacosNode,
        handler: runtime_shared::FileDropHandler,
    ) {
        // Same FlippedView path as `install_hover_handler`: the view's
        // NSDraggingDestination overrides (`draggingEntered:` /
        // `performDragOperation:` …) route to this handler once the view
        // registers for file-URL dragged types.
        let MacosNode::View(view) = node else {
            return;
        };
        let cls = objc2::class!(IdealystFlippedView);
        let is_flipped: bool = unsafe { msg_send![&**view, isKindOfClass: cls] };
        if !is_flipped {
            return;
        }
        // SAFETY: dynamic class confirmed `IdealystFlippedView`; layout is
        // `NSView` + our ivars, ABI-compatible here.
        let flipped: &FlippedView = unsafe { &*(Retained::as_ptr(view) as *const FlippedView) };
        flipped.set_file_drop_handler(handler);
    }

    pub(crate) fn mark_preserves_focus_impl(&mut self, node: &MacosNode) {
        // Same FlippedView path as `install_hover_handler`: flag the view;
        // `mouseDown:`'s blur-on-outside-click resign walks the pressed
        // view's ancestor chain (`subtree_preserves_focus`) and skips
        // resigning the field editor when it finds the flag.
        let MacosNode::View(view) = node else {
            return;
        };
        let cls = objc2::class!(IdealystFlippedView);
        let is_flipped: bool = unsafe { msg_send![&**view, isKindOfClass: cls] };
        if !is_flipped {
            return;
        }
        // SAFETY: dynamic class confirmed `IdealystFlippedView`; layout is
        // `NSView` + our ivars, ABI-compatible here.
        let flipped: &FlippedView = unsafe { &*(Retained::as_ptr(view) as *const FlippedView) };
        flipped.set_preserves_focus(true);
    }

    pub(crate) fn set_preserves_focus_impl(&mut self, node: &MacosNode, preserve: bool) {
        if let Some(flipped) = as_flipped_view(node.as_view()) {
            flipped.set_preserves_focus(preserve);
        }
    }

    /// A live `activation`: swap the touch handler between the tap and the
    /// press-down one, on the same view (`create_pressable` /
    /// `create_pressable_on_down`).
    pub(crate) fn set_pressable_activation_impl(
        &mut self,
        node: &MacosNode,
        on_press: Rc<dyn Fn()>,
        activation: runtime_shared::PressActivation,
    ) {
        let Some(flipped) = as_flipped_view(node.as_view()) else {
            return;
        };
        flipped.set_handler(match activation {
            runtime_shared::PressActivation::Release => make_tap_handler(on_press.clone()),
            runtime_shared::PressActivation::Down => make_press_down_handler(on_press.clone()),
        });
        flipped.set_activate(on_press);
    }

    pub(crate) fn create_pressable_impl(
        &mut self,
        on_click: Rc<dyn Fn()>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // The trait-default `create_pressable` drops `on_click` (it just calls
        // `create_view`), so Pressable-backed controls (idea-ui Button, Tabs, …)
        // never fired on macOS. Mirror iOS: a tappable view wired to the click.
        // We reuse the FlippedView `on_touch` path (`mouseDown`→`Began`,
        // `mouseUp`→`Ended`) rather than an NSClickGestureRecognizer so no extra
        // AppKit feature is needed and the responder semantics match every other
        // framework view. (Labels are hit-transparent — see `IdealystLabel` — so
        // a click on the visible text reaches this view.)
        let flipped = FlippedView::new(self.mtm);
        flipped.set_handler(make_tap_handler(on_click.clone()));
        // Keyboard half of the control: Tab-focusable + Space/Return activation,
        // firing the SAME click. See `FlippedView::set_activate`.
        flipped.set_activate(on_click);
        let view: Retained<NSView> = Retained::into_super(flipped);
        let _ = self.layout_for_view(&view);
        let node = MacosNode::View(view);
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::Button));
        node
    }

    /// `create_pressable` with `PressActivation::Down`: the same
    /// `FlippedView` (keyboard activation, a11y role, focusability, styling
    /// all identical) with the press-down touch handler in place of the tap
    /// handler. See [`make_press_down_handler`].
    pub(crate) fn create_pressable_on_down_impl(
        &mut self,
        on_press: Rc<dyn Fn()>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        let flipped = FlippedView::new(self.mtm);
        flipped.set_handler(make_press_down_handler(on_press.clone()));
        flipped.set_activate(on_press);
        let view: Retained<NSView> = Retained::into_super(flipped);
        let _ = self.layout_for_view(&view);
        let node = MacosNode::View(view);
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::Button));
        node
    }

    pub(crate) fn create_link_impl(
        &mut self,
        config: runtime_shared::primitives::link::LinkConfig,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // Same tappable-view wiring as `create_pressable`; navigation lives in
        // `config.on_activate` (the framework's Link primitive turns it into the
        // right `NavCommand` — `Select` for the drawer). The trait default drops
        // it, so sidebar / in-body links never navigated on macOS.
        let flipped = FlippedView::new(self.mtm);
        let on_activate = config.on_activate;
        flipped.set_handler(make_tap_handler(on_activate.clone()));
        // Keyboard half: a link is a tab stop that activates on Space/Return,
        // like web's focusable `<a href>`. See `FlippedView::set_activate`.
        flipped.set_activate(on_activate);
        // Default hand cursor: web links get `a { cursor: pointer }` from the
        // browser's UA stylesheet with zero author styling, so the backends
        // must converge on the pointing hand (Rule #7). An author `cursor`
        // style still overwrites this on `apply_style` (which runs after
        // create).
        flipped.set_cursor(view::cursor_for(runtime_shared::Cursor::Pointer));
        let view: Retained<NSView> = Retained::into_super(flipped);
        let _ = self.layout_for_view(&view);
        let node = MacosNode::View(view);
        // Default the a11y label to the route / URL when the author gave none,
        // matching iOS so VoiceOver announces the link target.
        let resolved_label = a11y.label.clone().unwrap_or_else(|| {
            if config.external {
                config.url.clone()
            } else {
                config.route.to_string()
            }
        });
        let effective_a11y = runtime_shared::accessibility::AccessibilityProps {
            label: Some(resolved_label),
            ..a11y.clone()
        };
        a11y::apply(
            &node,
            &effective_a11y,
            Some(runtime_shared::accessibility::Role::Link),
        );
        node
    }

    pub(crate) fn create_text_impl(&mut self, content: &str, a11y: &runtime_shared::accessibility::AccessibilityProps) -> MacosNode {
        // NSTextField in label mode is AppKit's UILabel equivalent.
        // `+[NSTextField labelWithString:]` configures it as
        // non-editable, non-selectable, no border, no background.
        let ns = NSString::from_str(content);
        // Use the hit-transparent `IdealystLabel` subclass (not plain
        // NSTextField) so a label sitting inside a Link / Pressable doesn't
        // swallow the click (and so scroll-wheel events under the text still
        // reach the enclosing NSScrollView). See `view::IdealystLabel`.
        let label: Retained<NSTextField> =
            crate::imp::view::IdealystLabel::label_with_string(self.mtm, &ns);

        // Multi-line wrap: NSTextField's cell needs `wraps = true` +
        // `usesSingleLineMode = false` for the same behavior iOS's
        // `numberOfLines = 0 + lineBreakMode = byWordWrapping` gives.
        let cell: Retained<NSObject> = unsafe { msg_send_id![&label, cell] };
        let _: () = unsafe { msg_send![&cell, setWraps: true] };
        let _: () = unsafe { msg_send![&cell, setUsesSingleLineMode: false] };

        // Default the text color to the INSTALLED THEME's `color-text`, not
        // AppKit's `NSColor.labelColor`. `+labelWithString:` leaves the label on
        // the system label color, which tracks the OS appearance — WHITE in dark
        // mode — so a light-theme app would render invisible white text on a
        // dark-mode Mac. Resolving the `color-text` token here (the same path a
        // styled `color:` token resolves through) makes a raw `text()` match
        // web/iOS/Android. An explicit `style.color` wins, and `apply_style`'s text
        // path comes back to this colour when a style drops it.
        let theme_color = color_to_nscolor(&theme_text_color());
        let _: () = unsafe { msg_send![&label, setTextColor: &*theme_color] };

        // Install a measure_fn so Taffy queries `cellSizeForBounds:`
        // at compute time and gives the label the right wrap height.
        let view: Retained<NSView> = unsafe {
            // NSTextField inherits from NSControl → NSView, so this
            // upcast is safe via the ObjC class hierarchy.
            Retained::retain(Retained::as_ptr(&label) as *mut NSView).unwrap()
        };
        let layout = self.layout_for_view(&view);
        let label_for_measure = label.clone();
        // A text measure: the tree keeps its answer per wrap width, so the
        // cell is asked once per width rather than at each of Taffy's inputs.
        self.layout.set_text_measure_fn(
            layout,
            Rc::new(move |wrap| {
                let avail_w = match wrap {
                    runtime_layout::WrapWidth::Definite(w) => w,
                    runtime_layout::WrapWidth::MaxContent => f32::INFINITY,
                    runtime_layout::WrapWidth::MinContent => 0.0,
                };
                // A wrapping label's height is a function of its WIDTH (how many
                // lines the text breaks into), never of the available height.
                // Measure against an effectively-unbounded height so
                // `cellSizeForBounds:` returns the natural wrapped height. A
                // bounded height here clipped Taffy's min-content height probe
                // to ~0, which let flex shrink every paragraph to a sliver.
                //
                // A word wider than the width offered keeps its line: the
                // text is fitted at least as wide as its widest word, and
                // that width is reported, past the space offered (the label
                // widens its frame to it, `IdealystLabel::place`).
                let widest = crate::imp::view::IdealystLabel::widest_run_of(&label_for_measure);
                let bounds = CGRect {
                    origin: objc2_foundation::CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize {
                        width: if avail_w.is_finite() {
                            backend_apple_core::word_overflow::layout_width(avail_w as f64, widest, false)
                        } else {
                            10_000.0
                        },
                        height: 10_000.0,
                    },
                };
                let cell: *mut NSObject = unsafe { msg_send![&label_for_measure, cell] };
                let fitted: CGSize = unsafe { msg_send![cell, cellSizeForBounds: bounds] };
                runtime_layout::Size {
                    width: (fitted.width.max(widest) as f32).ceil(),
                    height: (fitted.height as f32).ceil(),
                }
            }),
        );

        let node = MacosNode::Label(label);
        a11y::apply(
            &node,
            a11y,
            runtime_shared::accessibility::default_role(
                runtime_shared::accessibility::PrimitiveKind::Text,
            ),
        );
        node
    }

    pub(crate) fn create_styled_text_impl(
        &mut self,
        runs: &[runtime_shared::TextRun],
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // Reuse the full `create_text` path (label subclass, wrap
        // config, theme text color, measure_fn — `cellSizeForBounds:`
        // measures the attributed string once it's set), then replace
        // the plain string with the attributed realization. The
        // paragraph style arrives via `apply_style` right after and
        // re-realizes with the real base.
        let plain = runtime_shared::styled_text::plain_text_of(runs);
        let node = self.create_text_impl(&plain, a11y);
        if let MacosNode::Label(label) = &node {
            styled_text::realize(label, runs, None, &self.font_registry);
            crate::imp::view::IdealystLabel::set_link_runs(label, runs);
            let key = &**label as *const NSTextField as *const NSView as usize;
            self.styled_texts.insert(
                key,
                styled_text::StyledTextEntry { runs: runs.to_vec(), para: None },
            );
        }
        node
    }

    /// `TextOps::set_text_link_handler`: the label takes the mouse over
    /// its link runs from now on (`IdealystLabel`'s hit test, press,
    /// cursor rects and link accessibility elements).
    pub(crate) fn set_text_link_handler_impl(&mut self, node: &MacosNode, on_activate: Rc<dyn Fn(&str)>) {
        if let MacosNode::Label(label) = node {
            crate::imp::view::IdealystLabel::set_link_handler(label, on_activate);
        }
    }

    pub(crate) fn update_styled_text_impl(&mut self, node: &MacosNode, runs: &[runtime_shared::TextRun]) {
        // A reactive run list's change, or the theme-cohort
        // re-realization: keep the stored runs current and rebuild
        // against the last-applied paragraph style so run token colors
        // resolve on the current theme.
        let MacosNode::Label(label) = node else { return };
        let key = &**label as *const NSTextField as *const NSView as usize;
        let para = match self.styled_texts.get_mut(&key) {
            Some(entry) => {
                entry.runs = runs.to_vec();
                entry.para.clone()
            }
            None => None,
        };
        styled_text::realize(label, runs, para.as_deref(), &self.font_registry);
        crate::imp::view::IdealystLabel::set_link_runs(label, runs);
        // New runs can wrap to a different height (more text, a run font
        // delta): Taffy only re-invokes the label's measure_fn for a dirty
        // node, so without this the previous content's size keeps
        // winning — same reason as `update_text_impl`.
        if let Some(layout) = self.layout_of(node.as_view()) {
            self.layout.mark_dirty(layout);
        }
    }

    pub(crate) fn create_button_impl(
        &mut self,
        label: &str,
        on_click: &runtime_shared::Action,
        leading_icon: Option<&runtime_shared::IconData>,
        trailing_icon: Option<&runtime_shared::IconData>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // Real NSButton: a system-styled push button (rounded bezel, system
        // font) with target/action wiring, whose cell also draws the icons
        // (`button` module).
        let ns_title = NSString::from_str(label);
        let target = callbacks::CallbackTarget::new(self.mtm, on_click.fire.clone());
        let action = objc2::sel!(invoke:);
        let button = button::new(
            self.mtm,
            &ns_title,
            unsafe { &*(Retained::as_ptr(&target) as *const objc2::runtime::AnyObject) },
            action,
        );
        // Keep the target alive — NSButton holds it as a weak ref.
        // Once the backend drops, the Vec drops, the target drops; by
        // that point the button has also been dropped from the view
        // tree, so the weak ref is irrelevant.
        self.callback_targets.push(unsafe {
            Retained::cast::<NSObject>(target)
        });
        // Upcast NSButton → NSView via the ObjC class hierarchy
        // (NSButton : NSControl : NSView). Same trick as the
        // NSTextField → NSView upcast in `create_text`.
        let view: Retained<NSView> = unsafe {
            Retained::retain(Retained::as_ptr(&button) as *mut NSView)
                .expect("retain NSButton as NSView")
        };
        button::set_icons(&view, leading_icon, trailing_icon);
        // Install an intrinsic-size measurer so Taffy gives the
        // button a sensible default rect. NSButton has a real
        // `intrinsicContentSize` (computed from label + bezel
        // padding); read it through the measure_fn so style-driven
        // sizes can still override.
        let layout = self.layout_for_view(&view);
        let button_for_measure = button.clone();
        self.set_timed_measure_fn(
            "layout_measure_button",
            layout,
            Rc::new(move |known_dimensions, _available_space| {
                let intrinsic = button::intrinsic_size(&button_for_measure);
                runtime_layout::Size {
                    width: known_dimensions
                        .width
                        .unwrap_or((intrinsic.width as f32).ceil()),
                    height: known_dimensions
                        .height
                        .unwrap_or((intrinsic.height as f32).ceil()),
                }
            }),
        );
        let node = MacosNode::View(view);
        a11y::apply(
            &node,
            a11y,
            runtime_shared::accessibility::default_role(
                runtime_shared::accessibility::PrimitiveKind::Button,
            ),
        );
        node
    }

    /// Set or swap the icons on the mounted button; its size follows.
    pub(crate) fn update_button_icons_impl(
        &mut self,
        node: &MacosNode,
        leading_icon: Option<&runtime_shared::IconData>,
        trailing_icon: Option<&runtime_shared::IconData>,
    ) {
        let view = node.as_view();
        if button::set_icons(view, leading_icon, trailing_icon) {
            if let Some(layout) = self.layout_of(view) {
                self.layout.mark_dirty(layout);
            }
        }
    }

    pub(crate) fn update_button_label_impl(&mut self, node: &MacosNode, label: &str) {
        // NSButton's title is set via `setTitle:` (NSString). Same
        // selector works whether the button was created by us or by
        // someone else's code — Obj-C dispatch on the concrete class.
        let view = node.as_view();
        let ns = NSString::from_str(label);
        let _: () = unsafe { msg_send![view, setTitle: &*ns] };
        // Title change can shift the intrinsic width; mark the layout
        // node dirty so the next pass picks up the new intrinsic size.
        if let Some(layout) = self.layout_of(view) {
            self.layout.mark_dirty(layout);
        }
    }

    pub(crate) fn create_image_impl(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        let node = image::create_image(self.mtm, &self.image_cache, src, alt);
        if let MacosNode::View(view) = &node {
            let view_clone = view.clone();
            self.install_image_measure(&view_clone);
        }
        a11y::apply(
            &node,
            a11y,
            Some(runtime_shared::accessibility::Role::Image),
        );
        node
    }

    pub(crate) fn update_image_src_impl(&mut self, node: &MacosNode, src: &str) {
        image::update_image_src(node, &self.image_cache, src);
        if let MacosNode::View(view) = node {
            // Image swap can change intrinsicContentSize; re-mark the
            // measurer so the next layout pass picks up the new size.
            let view_clone = view.clone();
            self.install_image_measure(&view_clone);
        }
    }

    pub(crate) fn install_image_load_handler_impl(
        &mut self,
        node: &MacosNode,
        handler: runtime_shared::ImageLoadHandler,
    ) {
        image::install_load_handler(node, handler);
    }

    pub(crate) fn install_image_error_handler_impl(
        &mut self,
        node: &MacosNode,
        handler: runtime_shared::ImageErrorHandler,
    ) {
        image::install_error_handler(node, handler);
    }

    pub(crate) fn create_text_input_impl(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        on_change: Rc<dyn Fn(String)>,
        _on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        on_blur: Option<runtime_shared::primitives::text_input::BlurHandler>,
        secure: bool,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // Build an editable NSTextField. `+[NSTextField alloc, init]`
        // gives a bezeled, editable field by default — the same shape
        // as iOS's `UITextField::new` (which starts editable but
        // unbordered; we set `setBorderStyle: 3` for the round-rect
        // bezel on iOS). On macOS the default bezel is appropriate.
        //
        // Password masking: NSSecureTextField is a drop-in NSTextField
        // subclass that renders bullets for typed characters, so we
        // instantiate it instead when `secure`. The binding stays typed
        // as NSTextField (the superclass) since every subsequent
        // msg_send uses NSTextField/NSControl/NSView API.
        //
        // Both are framework subclasses (`IdealystTextField` /
        // `IdealystSecureTextField`) for their `viewDidMoveToWindow`, which
        // the attach-safe `focus()` hooks (`pending_focus`).
        let cls = if secure {
            <view::IdealystSecureTextField as objc2::ClassType>::class()
        } else {
            <view::IdealystTextField as objc2::ClassType>::class()
        };
        let field: Retained<objc2_app_kit::NSTextField> =
            unsafe { msg_send_id![msg_send_id![cls, alloc], init] };

        // Vertically center the text + apply framework chrome. AppKit's default
        // `NSTextFieldCell` top-aligns and draws a native bezel/focus ring, so a
        // field whose style adds vertical padding shows its text pinned to the
        // top inside a system bezel. Swap in a framework centering cell — the
        // SECURE variant (`VCenterSecureTextFieldCell`) subclasses
        // `NSSecureTextFieldCell` so it keeps bullet masking while gaining the
        // same centering, chrome, and focus/blur wiring a plain field has.
        if secure {
            crate::imp::view::vertically_center_secure_text_field(self.mtm, &field);
        } else {
            crate::imp::view::vertically_center_text_field(self.mtm, &field);
        }

        // Cancelable blur: stash the handler on the field's cell so the
        // `FlippedView` outside-click handler can consult it before resigning
        // this field. Both framework cells (plain + secure) carry it.
        if let Some(handler) = on_blur {
            crate::imp::view::set_text_field_blur_handler(&field, handler);
        }

        // Set initial value + placeholder. `setStringValue:` writes
        // the editable string; `setPlaceholderString:` (on the field
        // directly, not the cell, since macOS 10.10) shows when
        // empty.
        let ns_val = NSString::from_str(initial_value);
        let _: () = unsafe { msg_send![&field, setStringValue: &*ns_val] };
        if let Some(ph) = placeholder {
            let ns_ph = NSString::from_str(ph);
            let _: () = unsafe { msg_send![&field, setPlaceholderString: &*ns_ph] };
        }

        // Wire change notification. AppKit fires
        // `NSControlTextDidChangeNotification` (object = the field)
        // on every keystroke; route through the
        // `StringCallbackTarget` whose `controlTextDidChange:`
        // method reads the sender's `stringValue` and forwards.
        let target =
            callbacks::StringCallbackTarget::new(self.mtm, on_change);
        let sel = objc2::sel!(controlTextDidChange:);
        let notification_name = NSString::from_str("NSControlTextDidChangeNotification");
        let center: Retained<NSObject> = unsafe {
            msg_send_id![
                objc2::class!(NSNotificationCenter),
                defaultCenter
            ]
        };
        let _: () = unsafe {
            msg_send![
                &center,
                addObserver: &*target,
                selector: sel,
                name: &*notification_name,
                object: &*field,
            ]
        };
        self.callback_targets.push(unsafe {
            Retained::cast::<NSObject>(target)
        });

        // Create-time theme default: an NSTextField with no authored style
        // still gets the theme's surface fill + text color (drawsBackground
        // forced on) so a BARE `text_input` is never AppKit's dark-in-dark-mode
        // system fill before/without an `apply_style`. Explicit author colors
        // override in `apply_style`'s editable-text-control arm. Mirrors
        // `create_text`'s `theme_text_color` create-time default.
        let bg = color_to_nscolor(&input_background_color(None));
        let _: () = unsafe { msg_send![&field, setDrawsBackground: true] };
        let _: () = unsafe { msg_send![&field, setBackgroundColor: &*bg] };
        let fg = color_to_nscolor(&input_text_color(None));
        let _: () = unsafe { msg_send![&field, setTextColor: &*fg] };

        // Upcast NSTextField → NSView via the ObjC class hierarchy.
        let view: Retained<NSView> = unsafe {
            Retained::retain(Retained::as_ptr(&field) as *mut NSView)
                .expect("retain NSTextField as NSView")
        };

        // Intrinsic-size measurer. NSTextField's `intrinsicContentSize` reports
        // a sensible default HEIGHT, but its width hugs the current text — so an
        // unconstrained field collapses to its content (a field showing "Sea"
        // shrinks to a few characters). Web never does this: `<input>` sits at
        // the UA default `size=20`, a stable box independent of content. Fall
        // back to the framework's `DEFAULT_WIDTH_PX` for width parity; an author
        // `width` / `width:100%` / flex-stretch still wins (Taffy passes it as
        // `known_dimensions.width`, which takes precedence). Height stays
        // intrinsic (Taffy adds the author `padding_*` around it).
        let layout = self.layout_for_view(&view);
        let field_for_measure = field.clone();
        self.set_timed_measure_fn(
            "layout_measure_text_input",
            layout,
            Rc::new(move |known_dimensions, _available_space| {
                let intrinsic: CGSize =
                    unsafe { msg_send![&field_for_measure, intrinsicContentSize] };
                let h = (intrinsic.height as f32).max(0.0);
                runtime_layout::Size {
                    width: runtime_shared::primitives::text_input::measured_width(
                        known_dimensions.width,
                    ),
                    height: known_dimensions.height.unwrap_or(h),
                }
            }),
        );

        let node = MacosNode::View(view);
        a11y::apply(&node, a11y, None);
        node
    }

    pub(crate) fn update_text_input_value_impl(&mut self, node: &MacosNode, value: &str) {
        let view = node.as_view();
        // Read the current `stringValue` first; only write if it
        // differs, otherwise we re-fire `controlTextDidChange:` and
        // loop with the framework's reactive update.
        let current: *mut NSString = unsafe { msg_send![view, stringValue] };
        if !current.is_null() {
            let current_ref: &NSString = unsafe { &*current };
            if current_ref.to_string() == value {
                return;
            }
        }
        let ns = NSString::from_str(value);
        let _: () = unsafe { msg_send![view, setStringValue: &*ns] };
    }

    pub(crate) fn update_text_input_secure_impl(&mut self, node: &MacosNode, secure: bool) {
        // In-place cell swap (VCenterSecureTextFieldCell ↔ VCenterTextFieldCell)
        // — keeps the node's NSView so the input handle + controlled value
        // survive the toggle. See `set_text_field_secure` for the invariant.
        crate::imp::view::set_text_field_secure(self.mtm, node.as_view(), secure);
    }

    pub(crate) fn set_text_input_focus_handler_impl(
        &mut self,
        node: &MacosNode,
        handler: std::rc::Rc<dyn Fn(bool)>,
    ) {
        // Store the author `on_focus` on the field's framework cell; the cell's
        // edit/endEditing overrides fire it (true on engage, false on resign)
        // alongside the framework `FOCUSED` driver. Lets the idea-ui `Field`
        // light its bordered shell's ring for an adorned (borderless-input)
        // layout. No-op for a non-framework cell.
        //
        // A `text_area` node is a container around its own text view, which
        // is its own editor: its first-responder transitions are the focus
        // events (see `IdealystTextView`).
        if let Some(tv) = text_area_inner_text_view(node.as_view()) {
            if crate::imp::view::set_text_area_author_focus(&tv, handler.clone()) {
                return;
            }
        }
        crate::imp::view::set_text_field_author_focus(node.as_view(), handler);
    }

    pub(crate) fn update_text_input_placeholder_impl(&mut self, node: &MacosNode, placeholder: Option<&str>) {
        let view = node.as_view();
        let ns = NSString::from_str(placeholder.unwrap_or(""));
        let _: () = unsafe { msg_send![view, setPlaceholderString: &*ns] };
    }

    pub(crate) fn create_text_area_impl(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        // `wrap` is the no-wrap / soft-wrap toggle. When `true` (prose) the
        // box autosizes to its wrapped content (the `measure_fn` below); when
        // `false` (code editor) it's a fixed-height scroller sized by its
        // style, so no measure is installed — matching web (`wrap == "off"`
        // never autosizes) and iOS. Mounting bare (no NSScrollView) so the
        // `wrap == false` clip/scroll affordance is still the documented v1
        // follow-up; the autosize path here does not need it.
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
        on_change: Rc<dyn Fn(String)>,
        _on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // A `text_area` is an NSTextView hosted in an NSScrollView so it
        // SCROLLS once content passes the `max_rows` cap — exactly like iOS
        // (UITextView) / Android (EditText) / web (overflow). The two-view
        // split is what makes this safe vs. the earlier per-keystroke flicker:
        // Taffy sizes the SCROLL VIEW (the Taffy leaf, via the `measure_fn`
        // below), while the NSTextView self-sizes the *documentView* inside it
        // (`isVerticallyResizable = true`) — different views, so the heights
        // never fight. The canonical auto-growing-text-view-in-scroll-view
        // recipe; the scroll view scrolls the auto-grown text view whenever the
        // Taffy-sized (capped) frame is shorter than the content.
        // `IdealystTextView` is our NSTextView subclass that overlays a
        // placeholder label (NSTextView has no native `placeholderString`).
        let text_view = view::IdealystTextView::new(self.mtm);
        if let Some(ph) = placeholder {
            text_view.set_placeholder(self.mtm, Some(ph));
        }
        // The rest of this fn speaks `&NSView`; IdealystTextView IS-A NSView.
        let view: Retained<NSView> = unsafe { Retained::cast(text_view) };
        let ns_val = NSString::from_str(initial_value);
        let _: () = unsafe { msg_send![&view, setString: &*ns_val] };
        let _: () = unsafe { msg_send![&view, setEditable: true] };
        let _: () = unsafe { msg_send![&view, setRichText: false] };

        // Sizing config: the text view does NOT self-size — the `measure_fn`
        // sizes the documentView to its UNCAPPED content height, and the Taffy
        // pass sizes the SCROLL VIEW to the capped height, so the scroll view
        // has scrollable content ONLY when content exceeds the cap.
        //   - verticallyResizable=false: a self-sizing text view fought our
        //     sizing and (with the measure setting a tall frame) left the
        //     documentView a MILLION points tall → the scroll view always had
        //     scrollable content (constant bounce) and a runaway scroll range
        //     (the reported giant-scrollbar bug). We own the height instead.
        //   - horizontallyResizable=false + container widthTracksTextView=true +
        //     autoresizingMask=WidthSizable: the SCROLL VIEW drives the
        //     documentView WIDTH to the clip width (the visible box), and the
        //     text container tracks that — so the DISPLAY wrap width is always
        //     the clip width, NOT a transient value the measure_fn left behind.
        //     (The measure sets the frame width only to compute height at a
        //     given width; AppKit re-sets it to the clip on the real layout. Tying
        //     display wrap to the measure left lines wrapping inconsistently as
        //     Taffy probed intrinsic widths — the reported bug.) Width-only (not
        //     Height) so the measure still owns the content height for scrolling.
        //   - lineFragmentPadding=0 so the only horizontal text inset is the
        //     author's `padding` (pushed into `textContainerInset` by
        //     `apply_style`), matching web where `padding` is the sole inset.
        const NS_VIEW_WIDTH_SIZABLE: usize = 2;
        let huge = CGSize { width: f64::MAX, height: f64::MAX };
        unsafe {
            let _: () = msg_send![&view, setHorizontallyResizable: false];
            let _: () = msg_send![&view, setVerticallyResizable: false];
            let _: () = msg_send![&view, setMinSize: CGSize { width: 0.0, height: 0.0 }];
            let _: () = msg_send![&view, setMaxSize: huge];
            let _: () = msg_send![&view, setAutoresizingMask: NS_VIEW_WIDTH_SIZABLE];
            let container: *mut NSObject = msg_send![&view, textContainer];
            if !container.is_null() {
                let _: () = msg_send![container, setWidthTracksTextView: true];
                let _: () = msg_send![container, setHeightTracksTextView: false];
                let _: () = msg_send![container, setContainerSize: huge];
                let _: () = msg_send![container, setLineFragmentPadding: 0.0_f64];
            }
        }

        // The text view is TRANSPARENT: the FlippedView chrome container (below)
        // paints the surface + border; the text floats over it. (`apply_style`
        // re-asserts transparency on the inner view; the container gets the bg.)
        let _: () = unsafe { msg_send![&view, setDrawsBackground: false] };
        let fg = color_to_nscolor(&input_text_color(None));
        let _: () = unsafe { msg_send![&view, setTextColor: &*fg] };

        // The NSScrollView host: transparent + borderless, auto-hiding vertical
        // scroller, no rubber-band. It FILLS the chrome container (autoresize) so
        // the container's CALayer border + surface are the visible box — NSScroll-
        // View's OWN layer border does NOT render reliably, which is why the
        // chrome lives on the FlippedView container instead.
        const NS_VIEW_W_H_SIZABLE: usize = 2 | 16; // Width | Height sizable
        let scroll: Retained<NSView> = unsafe {
            let allocated: *mut objc2::runtime::AnyObject =
                msg_send![objc2::class!(NSScrollView), alloc];
            let inited: *mut objc2::runtime::AnyObject = msg_send![allocated, init];
            Retained::from_raw(inited.cast::<NSView>()).expect("NSScrollView init returned nil")
        };
        unsafe {
            let _: () = msg_send![&scroll, setDrawsBackground: false];
            let _: () = msg_send![&scroll, setHasVerticalScroller: true];
            let _: () = msg_send![&scroll, setHasHorizontalScroller: false];
            let _: () = msg_send![&scroll, setAutohidesScrollers: true];
            let _: () = msg_send![&scroll, setBorderType: 0usize]; // NSNoBorder
            // NSScrollerStyleOverlay (= 1): the scroller FLOATS over the content
            // instead of taking a ~15px gutter. Without this, a system set to
            // "always show scroll bars" (legacy scrollers) narrows the clip below
            // the width the measure_fn used → the text wraps to MORE lines than
            // the documentView height accounts for → the last line is clipped at
            // the bottom (reported). Overlay keeps the clip width == the box width
            // == the measured width, so the content height stays correct.
            let _: () = msg_send![&scroll, setScrollerStyle: 1isize];
            // NSScrollElasticityNone (= 1): no rubber-band bounce on a form field.
            let _: () = msg_send![&scroll, setVerticalScrollElasticity: 1isize];
            let _: () = msg_send![&scroll, setHorizontalScrollElasticity: 1isize];
            let _: () = msg_send![&scroll, setDocumentView: &*view];
            let _: () = msg_send![&scroll, setAutoresizingMask: NS_VIEW_W_H_SIZABLE];
        }

        // Chrome container: a `FlippedView` (whose CALayer border/bg/radius render
        // reliably) holding the scroll view, which autoresizes to fill it. THIS is
        // the Taffy leaf + the node; `apply_style_to_view` styles its border/bg/
        // radius normally, and `editable_text_target` reaches the inner text view
        // through it (container → scroll view → documentView).
        let container = view::FlippedView::new(self.mtm);
        unsafe {
            let _: () = msg_send![&container, addSubview: &*scroll];
        }
        // The rest of this fn (measure, node) speaks `&NSView`; FlippedView IS-A NSView.
        let container: Retained<NSView> = unsafe { Retained::cast(container) };

        // Wire change notification on the INNER text view.
        // `NSTextDidChangeNotification` fires every edit; the
        // StringCallbackTarget's `textDidChange:` reads the sender's `string`
        // and forwards. The `object` filter is this text view, so a sibling
        // TextArea's edits don't fire this handler.
        let target = callbacks::StringCallbackTarget::new(self.mtm, on_change);
        let sel = objc2::sel!(textDidChange:);
        let notification_name = NSString::from_str("NSTextDidChangeNotification");
        let center: Retained<NSObject> = unsafe {
            msg_send_id![
                objc2::class!(NSNotificationCenter),
                defaultCenter
            ]
        };
        let _: () = unsafe {
            msg_send![
                &center,
                addObserver: &*target,
                selector: sel,
                name: &*notification_name,
                object: &*view,
            ]
        };
        self.callback_targets.push(unsafe {
            Retained::cast::<NSObject>(target)
        });

        // Autosize only the soft-wrap (prose) shape — exactly like the web
        // (`wrap == "off"` never autosizes) and iOS (`measure_fn` installed only
        // when `wrap`). A `wrap == false` code editor is a fixed-height scroller
        // sized by its style, not its content. The measure_fn lives on the
        // CHROME CONTAINER (the Taffy leaf) but measures the inner text view.
        if wrap {
            let layout = self.layout_for_view(&container);
            self.set_text_area_measure(layout, view.clone(), min_rows, max_rows);
        }

        // The NODE is the chrome container (the Taffy leaf inserted into the
        // tree); every text-targeting path reaches the inner text view via
        // `editable_text_target` (container → scroll view → documentView). a11y
        // lands on the text view (the role-bearing control), not the wrapper.
        let inner_node = MacosNode::View(view);
        a11y::apply(&inner_node, a11y, None);
        MacosNode::View(container)
    }

    pub(crate) fn update_text_input_placeholder_color_impl(&mut self, node: &MacosNode, color: Option<&runtime_shared::Color>) {
        view::set_text_field_placeholder_color(node.as_view(), color.map(color_to_nscolor));
    }

    pub(crate) fn update_text_area_placeholder_color_impl(&mut self, node: &MacosNode, color: Option<&runtime_shared::Color>) {
        let tv = editable_text_target(node.as_view());
        view::set_text_area_placeholder_color(&tv, color.map(color_to_nscolor));
    }

    /// Observe the inner text view's selection — see
    /// `TextInputOps::set_text_area_selection_listener`.
    pub(crate) fn set_text_area_selection_listener_impl(&mut self, node: &MacosNode, listener: Rc<dyn Fn(usize, usize)>) {
        let tv = editable_text_target(node.as_view());
        let target = callbacks::SelectionObserverTarget::new(self.mtm, listener);
        let name = NSString::from_str("NSTextViewDidChangeSelectionNotification");
        let center: Retained<NSObject> = unsafe { msg_send_id![objc2::class!(NSNotificationCenter), defaultCenter] };
        let _: () = unsafe {
            msg_send![
                &center,
                addObserver: &*target,
                selector: objc2::sel!(selectionDidChange:),
                name: &*name,
                object: &*tv,
            ]
        };
        self.callback_targets.push(unsafe { Retained::cast::<NSObject>(target) });
    }

    /// The autosizing measure of a soft-wrap `text_area`, on its container's
    /// layout node; `view` is the inner text view.
    fn set_text_area_measure(
        &mut self,
        layout: runtime_layout::LayoutNode,
        view: Retained<NSView>,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
    ) {
        self.set_timed_measure_fn(
            "layout_measure_text_area",
            layout,
            Rc::new(move |known_dimensions, available_space| {
                let avail_w = known_dimensions.width.unwrap_or(match available_space.width {
                    runtime_layout::AvailableSpace::Definite(w) => w,
                    runtime_layout::AvailableSpace::MaxContent => f32::INFINITY,
                    runtime_layout::AvailableSpace::MinContent => 0.0,
                });
                let h = measure_text_view_height(&view, avail_w, min_rows, max_rows);
                runtime_layout::Size {
                    width: known_dimensions.width.unwrap_or(avail_w.max(0.0)),
                    height: known_dimensions.height.unwrap_or(h),
                }
            }),
        );
    }

    /// A live `wrap` / `min_rows` / `max_rows`: replace the measure
    /// `create_text_area` installs. Without wrapping there is nothing to
    /// autosize, and the box is sized by its style alone.
    pub(crate) fn update_text_area_layout_impl(
        &mut self,
        node: &MacosNode,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
    ) {
        let view = node.as_view();
        let Some(layout) = self.layout_of(view) else {
            return;
        };
        let inner = editable_text_target(view);
        if wrap {
            self.set_text_area_measure(layout, inner, min_rows, max_rows);
        } else {
            self.set_timed_measure_fn(
                "layout_measure_text_area",
                layout,
                Rc::new(|known_dimensions, _available_space| runtime_layout::Size {
                    width: known_dimensions.width.unwrap_or(0.0),
                    height: known_dimensions.height.unwrap_or(0.0),
                }),
            );
        }
        Self::schedule_layout_pass_impl();
    }

    pub(crate) fn update_text_area_placeholder_impl(&mut self, node: &MacosNode, placeholder: Option<&str>) {
        let view = node.as_view();
        view::set_text_area_placeholder(&editable_text_target(view), placeholder);
        // The placeholder's height is part of the measure.
        if let Some(layout) = self.layout_of(view) {
            self.layout.mark_dirty(layout);
            Self::schedule_layout_pass_impl();
        }
    }

    pub(crate) fn update_slider_range_impl(&mut self, node: &MacosNode, min: f32, max: f32) {
        let view = node.as_view();
        let _: () = unsafe { msg_send![view, setMinValue: min as f64] };
        let _: () = unsafe { msg_send![view, setMaxValue: max as f64] };
    }

    pub(crate) fn update_activity_indicator_color_impl(&mut self, node: &MacosNode, color: Option<&Color>) {
        let view = node.as_view();
        if !glyph_tint::is_spinner(view) {
            return;
        }
        let key = node.view_key();
        match color {
            // The prop owns the tint from here on.
            Some(_) => self.glyph_tints.set_explicit(key),
            // Back to the sheet's colour, repainted at the next style apply.
            None => self.glyph_tints.register(key, None),
        }
        glyph_tint::set_spinner_tint(view, color);
    }

    pub(crate) fn update_text_area_value_impl(&mut self, node: &MacosNode, value: &str) {
        let view = node.as_view();
        // String ops target the inner NSTextView (the node is its NSScrollView
        // wrapper); layout/window queries stay on the scroll view (the Taffy
        // leaf bearing the measure_fn).
        let tv = editable_text_target(view);
        let tv: &NSView = &tv;
        // Cursor-jump guard (mirrors web `update_value`): a controlled
        // `text_area` echoes the value the user just typed back through this
        // path on the same turn; calling `setString:` with the identical text
        // resets the insertion point to the end mid-edit. Skip the write when
        // the content already matches.
        let current: *mut NSString = unsafe { msg_send![tv, string] };
        let unchanged =
            !current.is_null() && unsafe { (*current).to_string() } == value;
        if unchanged {
            return;
        }
        let ns = NSString::from_str(value);
        let _: () = unsafe { msg_send![tv, setString: &*ns] };
        // `setString:` doesn't fire the text system's `didChangeText` (the
        // typing path that toggles the placeholder), so re-sync it here.
        view::sync_text_area_placeholder(tv);
        // A content change shifts the autosized height; dirty the node so the
        // next layout pass re-measures (the box grows/shrinks with the text).
        // Without this a controlled `text_area` kept its mount-time height —
        // the autogrow gap vs. web/iOS. Mirrors `update_text` for labels.
        if let Some(layout) = self.layout_of(view) {
            self.layout.mark_dirty(layout);
            // `update_text` rides the re-render's existing pass, but a
            // controlled value write can arrive without one (e.g. a
            // programmatic set), so schedule a coalesced pass when the view is
            // already in a window (past the initial build `finish`).
            let host_window: *mut objc2_app_kit::NSWindow =
                unsafe { msg_send![view, window] };
            if !host_window.is_null() {
                schedule_layout_pass();
            }
        }
    }

    pub(crate) fn create_toggle_impl(
        &mut self,
        initial_value: bool,
        on_change: Rc<dyn Fn(bool)>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // NSSwitch is the macOS 10.15+ equivalent of UISwitch — same
        // rounded-pill toggle visual. It's an NSControl so
        // target/action wiring is the same pattern as NSButton.
        let switch: Retained<objc2_app_kit::NSSwitch> = unsafe {
            msg_send_id![msg_send_id![objc2::class!(NSSwitch), alloc], init]
        };
        // NSControlStateValueOn = 1, Off = 0.
        let state: isize = if initial_value { 1 } else { 0 };
        let _: () = unsafe { msg_send![&switch, setState: state] };

        let target = callbacks::BoolCallbackTarget::new(self.mtm, on_change);
        let sel = objc2::sel!(invoke:);
        let _: () = unsafe { msg_send![&switch, setTarget: &*target] };
        let _: () = unsafe { msg_send![&switch, setAction: sel] };
        self.callback_targets.push(unsafe {
            Retained::cast::<NSObject>(target)
        });

        let view: Retained<NSView> = unsafe {
            Retained::retain(Retained::as_ptr(&switch) as *mut NSView)
                .expect("retain NSSwitch as NSView")
        };
        let layout = self.layout_for_view(&view);
        let switch_for_measure = switch.clone();
        self.set_timed_measure_fn(
            "layout_measure_switch",
            layout,
            Rc::new(move |known_dimensions, _available_space| {
                let intrinsic: CGSize =
                    unsafe { msg_send![&switch_for_measure, intrinsicContentSize] };
                let w = (intrinsic.width as f32).max(0.0);
                let h = (intrinsic.height as f32).max(0.0);
                runtime_layout::Size {
                    width: known_dimensions.width.unwrap_or(w),
                    height: known_dimensions.height.unwrap_or(h),
                }
            }),
        );
        let node = MacosNode::View(view);
        a11y::apply(
            &node,
            a11y,
            runtime_shared::accessibility::default_role(
                runtime_shared::accessibility::PrimitiveKind::Toggle,
            ),
        );
        node
    }

    pub(crate) fn update_toggle_value_impl(&mut self, node: &MacosNode, value: bool) {
        let view = node.as_view();
        let state: isize = if value { 1 } else { 0 };
        // Read first; skip write if the state already matches so the
        // target/action callback doesn't re-fire and loop with the
        // framework's reactive update.
        let current: isize = unsafe { msg_send![view, state] };
        if current == state {
            return;
        }
        let _: () = unsafe { msg_send![view, setState: state] };
    }

    pub(crate) fn create_slider_impl(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        _step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // NSSlider with continuous tracking. `setMinValue:` /
        // `setMaxValue:` / `setDoubleValue:` configure the range +
        // initial. `setContinuous:true` makes the action fire as the
        // user drags (matches UISlider's default on iOS).
        //
        // Step snapping isn't wired yet — NSSlider has
        // `setAltIncrementValue:` for keyboard step but no native
        // continuous-drag snap. Authors expecting `step` semantics
        // get continuous output for now; a wrapper closure could
        // round in the callback if needed.
        let slider: Retained<objc2_app_kit::NSSlider> = unsafe {
            msg_send_id![msg_send_id![objc2::class!(NSSlider), alloc], init]
        };
        let _: () = unsafe { msg_send![&slider, setMinValue: min as f64] };
        let _: () = unsafe { msg_send![&slider, setMaxValue: max as f64] };
        let _: () = unsafe { msg_send![&slider, setDoubleValue: initial_value as f64] };
        let _: () = unsafe { msg_send![&slider, setContinuous: true] };

        let target = callbacks::FloatCallbackTarget::new(self.mtm, on_change);
        let sel = objc2::sel!(invoke:);
        let _: () = unsafe { msg_send![&slider, setTarget: &*target] };
        let _: () = unsafe { msg_send![&slider, setAction: sel] };
        self.callback_targets.push(unsafe {
            Retained::cast::<NSObject>(target)
        });

        let view: Retained<NSView> = unsafe {
            Retained::retain(Retained::as_ptr(&slider) as *mut NSView)
                .expect("retain NSSlider as NSView")
        };
        let layout = self.layout_for_view(&view);
        let slider_for_measure = slider.clone();
        self.set_timed_measure_fn(
            "layout_measure_slider",
            layout,
            Rc::new(move |known_dimensions, _available_space| {
                let intrinsic: CGSize =
                    unsafe { msg_send![&slider_for_measure, intrinsicContentSize] };
                // NSSlider's intrinsic width is `-1`
                // (NSViewNoIntrinsicMetric); height is a real value.
                // Default the width to a reasonable touch-friendly
                // size matching iOS's SLIDER_DEFAULT_WIDTH.
                const SLIDER_DEFAULT_WIDTH: f32 = 200.0;
                let w = if intrinsic.width >= 0.0 {
                    intrinsic.width as f32
                } else {
                    SLIDER_DEFAULT_WIDTH
                };
                let h = (intrinsic.height as f32).max(0.0);
                runtime_layout::Size {
                    width: known_dimensions.width.unwrap_or(w),
                    height: known_dimensions.height.unwrap_or(h),
                }
            }),
        );
        let node = MacosNode::View(view);
        a11y::apply(
            &node,
            a11y,
            runtime_shared::accessibility::default_role(
                runtime_shared::accessibility::PrimitiveKind::Slider,
            ),
        );
        node
    }

    pub(crate) fn update_slider_value_impl(&mut self, node: &MacosNode, value: f32) {
        let view = node.as_view();
        let current: f64 = unsafe { msg_send![view, doubleValue] };
        if (current - value as f64).abs() < f64::EPSILON {
            return;
        }
        let _: () = unsafe { msg_send![view, setDoubleValue: value as f64] };
    }

    pub(crate) fn create_scroll_view_impl(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // Real two-view shape: outer NSScrollView wraps a
        // `FlippedView` documentView. Children mount inside the
        // documentView (via `insert`'s scroll-view-aware
        // redirect); the NSScrollView's clip view handles
        // overflow + scroll-bar machinery.
        //
        // We return the OUTER NSScrollView as the MacosNode so
        // layout / style / hit-testing target the scrolling
        // container (the framework's mental model). `insert`
        // checks `documentView` and routes children into the
        // documentView's subview tree + the Taffy graph.
        // The documentView only needs top-left origin (`isFlipped`), so it uses
        // the minimal `ScrollDocumentView`, NOT a full `FlippedView`. A
        // `FlippedView` also overrides `scrollWheel:`, and AppKit disables
        // responsive scrolling (overdraw / tile-ahead pre-rasterization — the
        // thing that keeps native scrolling smooth) for any scroll view whose
        // documentView overrides `scrollWheel:`. Measured: with `FlippedView` the
        // documentView reported `preparedContentRect == visibleRect` (overdraw
        // OFF) and heavy pages dropped to ~30 fps; with `ScrollDocumentView`
        // overdraw engaged at ~3.8× the viewport and steady scroll held 120 fps.
        // The wheel/touch/hover behavior lives on the CONTENT views inside (still
        // `FlippedView`s), so `on_wheel` etc. are unaffected.
        let document_view: Retained<NSView> =
            Retained::into_super(view::ScrollDocumentView::new(self.mtm));

        // The scroll view is a `ChainedScrollView`: a stock NSScrollView whose
        // `scrollWheel:` hands a gesture it cannot scroll (a vertical pan over
        // a horizontal strip) to the enclosing scroll view, as the web chains.
        // It overrides `scrollWheel:` on the SCROLL VIEW, not the documentView,
        // and opts back into responsive scrolling — see `scroll_chain`.
        // Frame is set by the layout pass in `finish()`.
        let scroll_view: Retained<NSView> = scroll_chain::ChainedScrollView::new_view(self.mtm);

        // Configure scrollers per axis. Vertical-default matches
        // iOS's default ScrollView; a two-axis scroller gets both. The
        // documentView is sized to the content's bounding box on both axes
        // (`sync_scroll_document_views`), so a `Both` scroller pans in two
        // dimensions with no further setup. NSScrollView's API:
        //  - setHasVerticalScroller: / setHasHorizontalScroller:
        //    (`set_axes`)
        //  - setAutohidesScrollers: true so the scrollers fade
        //    when not actively scrolling (modern macOS feel).
        scroll_chain::set_axes(&scroll_view, axis.scrolls_x(), axis.scrolls_y());
        let _: () = unsafe { msg_send![&scroll_view, setAutohidesScrollers: true] };
        // Force OVERLAY scrollers (NSScrollerStyleOverlay = 1) regardless of the
        // user's "Show scroll bars" system pref. With the legacy style the clip
        // view (contentView) reserves a ~15px gutter for the scroller, but Taffy
        // has already laid the scroll view's children out against the scroll
        // view's FULL width — so a `width:100%` / padded child (e.g. the docs
        // search field) has its trailing edge land under that gutter and reads
        // as "too wide on the right", its right padding swallowed by the
        // scrollbar. Overlay scrollers float and reserve no width, so content
        // keeps its full laid-out box and the scrollbar composites OVER the
        // trailing padding — exactly how iOS (UIScrollView) and web behave.
        // (CLAUDE.md §7: diverge in mechanism, converge in output.)
        let _: () = unsafe { msg_send![&scroll_view, setScrollerStyle: 1isize] };

        // Transparent by default — matching iOS's UIScrollView. By default an
        // NSScrollView AND its NSClipView (`contentView`) both fill with the
        // opaque `controlBackgroundColor` (dark in dark mode), which composites
        // OVER the author's `background` and reads as a dark void. We disable
        // BOTH here; `apply_style` re-enables painting with the author's color
        // when a `background` style is present. Disabling only the scroll view
        // (not the clip view) leaves the clip painting dark — the bug where the
        // body stayed dark even with `background: #f7f5ef`.
        let _: () = unsafe { msg_send![&scroll_view, setDrawsBackground: false] };

        // Scroll-content compositing policy (see `ScrollCompositing`): the copy
        // optimization is OFF (the framework positions/animates by CALayer
        // transform, which the copy optimization slices), and the documentView
        // is layer-backed so that forced full-rect repaint is a GPU recomposite
        // instead of a per-frame CPU `drawRect` pass over the whole subtree.
        // The two flags are a coupled pair — copy-off without layer-backing is
        // the scroll-jank bug (smooth on web/iOS, janky only on macOS).
        let compositing = ScrollCompositing::resolved();
        debug_assert!(compositing.is_jank_free());

        // Layer-back the documentView. AppKit propagates layer-backing to the
        // entire subtree, so this composites ALL scrolled content; mid-tree
        // layer-backing is metal-safe (#21 — every styled view already does it).
        if compositing.document_wants_layer {
            let _: () = unsafe { msg_send![&document_view, setWantsLayer: true] };
        }

        let clip_for_bg: *mut NSObject = unsafe { msg_send![&scroll_view, contentView] };
        if !clip_for_bg.is_null() {
            // The clip view's half of the "disable BOTH" background fix above
            // (left painting dark on its own → the `#f7f5ef` dark-void bug).
            let _: () = unsafe { msg_send![clip_for_bg, setDrawsBackground: false] };
            // Copy-on-scroll per the compositing policy (off — see above).
            let _: () = unsafe {
                msg_send![clip_for_bg, setCopiesOnScroll: compositing.copies_on_scroll]
            };
        }

        // Install the documentView. NSScrollView retains it; we
        // can drop our local Retained after this call without
        // losing the document.
        let _: () = unsafe { msg_send![&scroll_view, setDocumentView: &*document_view] };

        // Register ONLY the outer NSScrollView in the layout map — it is what
        // Taffy positions, and (mirroring iOS's single-`UIScrollView` model)
        // the scroll view's children are parented directly under its Taffy
        // node by `insert`. The inner documentView is deliberately NOT a Taffy
        // node: it is a native-only container that AppKit scrolls, sized to its
        // children's bounding box each layout pass by `sync_scroll_document_views`.
        // Registering it would make the apply loop stamp it with an
        // uncomputed-orphan frame.
        let scroll_layout = self.layout_for_view(&scroll_view);

        // Mark the Taffy node as a scroll container on the scroll axis. Because
        // we parent the scroll view's children directly under THIS node
        // (iOS-style), without `Overflow::Scroll` Taffy treats them as ordinary
        // flex items in a viewport-height column and shrinks them to fit (the
        // content is taller than the viewport), crushing each label to a sliver
        // — H1 worst, since flex-shrink is weighted by base size. `Overflow::Scroll`
        // makes Taffy give the node a definite size from its parent and lets the
        // children overflow at their natural size (which `sync_scroll_document_views`
        // then reads as the documentView's scrollable content size). `set_style`
        // (called later by `apply_style`) is a partial merge that never writes
        // `overflow`, so this survives the author's `ScreenScroll` style.
        self.layout.set_overflow_scroll_axis(scroll_layout, axis);

        // Wire `on_scroll` via NSViewBoundsDidChangeNotification on
        // the scroll view's contentView (the NSClipView). We flip
        // `postsBoundsChangedNotifications` on, then register a
        // ScrollObserverTarget against the default NotificationCenter
        // keyed on the clip view. The target's `boundsDidChange:`
        // selector reads the clip view's bounds.origin and forwards
        // it as the (x, y) scroll offset \u{2014} same units as web
        // (CSS pixels) and iOS (UIKit points), so author code reads
        // identical values across platforms.
        // `overscroll-behavior` is applied by `apply_style`, not here —
        // it's a style property and can change reactively, so wiring it
        // at construction would freeze whatever the first frame said.

        // The install itself (and the reason delivery is deferred to
        // the next main-queue turn) lives in `install_scroll_observer`
        // — shared with `create_virtualizer`, which wraps its own
        // NSScrollView and must report offsets identically. The sticky
        // retick observer deliberately does NOT go through here: it
        // stays synchronous because it only writes frames and must
        // track the scroll beat-for-beat.
        if let Some(cb) = on_scroll {
            if let Some(target) =
                crate::imp::callbacks::install_scroll_observer(self.mtm, &scroll_view, cb)
            {
                // Retain across the backend's lifetime so the observer
                // outlives the scroll view it watches. The notification
                // center holds a non-owning ref — same pattern as
                // every other macOS callback target.
                self.callback_targets.push(target);
            }
        }

        let node = MacosNode::View(scroll_view);
        a11y::apply(
            &node,
            a11y,
            runtime_shared::accessibility::default_role(
                runtime_shared::accessibility::PrimitiveKind::ScrollView,
            ),
        );
        node
    }

    pub(crate) fn create_activity_indicator_impl(
        &mut self,
        size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize,
        color: Option<&Color>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // NSProgressIndicator in spinning style — same shape as
        // UIActivityIndicatorView. `setStyle: 1` =
        // NSProgressIndicatorStyleSpinning. `setIndeterminate: true`
        // is the default for spinning style but we set it
        // explicitly for safety.
        let spinner: Retained<objc2_app_kit::NSProgressIndicator> = unsafe {
            msg_send_id![
                msg_send_id![objc2::class!(NSProgressIndicator), alloc],
                init
            ]
        };
        // INVARIANT: `setStyle:`/`setControlSize:` take NSUInteger args
        // (`NSProgressIndicatorStyle` / `NSControlSize`, encoding `Q`,
        // unsigned). The previous raw `msg_send![…, setStyle: 1isize]` passed
        // a signed `isize` (`q`); objc2's runtime encoding check rejects the
        // mismatch with a NON-UNWINDING panic → the whole process SIGABRTs
        // (uncatchable) the instant a spinner is created. We use the typed
        // objc2 enums so the unsigned type is COMPILE-enforced — a stray
        // integer literal can't reintroduce the crash.
        unsafe { spinner.setStyle(objc2_app_kit::NSProgressIndicatorStyle::Spinning) };
        let _: () = unsafe { msg_send![&spinner, setIndeterminate: true] };
        unsafe { spinner.setControlSize(activity_indicator_control_size(size)) };
        let _: () = unsafe { msg_send![&spinner, startAnimation: std::ptr::null::<NSObject>()] };

        let view: Retained<NSView> = unsafe {
            Retained::retain(Retained::as_ptr(&spinner) as *mut NSView)
                .expect("retain NSProgressIndicator as NSView")
        };
        // The `color` prop, through a Core Image filter (`glyph_tint`).
        self.glyph_tints.register(&*view as *const NSView as usize, color);
        if color.is_some() {
            glyph_tint::set_spinner_tint(&view, color);
        }
        let layout = self.layout_for_view(&view);
        let spinner_for_measure = spinner.clone();
        self.set_timed_measure_fn(
            "layout_measure_spinner",
            layout,
            Rc::new(move |known_dimensions, _available_space| {
                let intrinsic: CGSize =
                    unsafe { msg_send![&spinner_for_measure, intrinsicContentSize] };
                let w = (intrinsic.width as f32).max(0.0);
                let h = (intrinsic.height as f32).max(0.0);
                runtime_layout::Size {
                    width: known_dimensions.width.unwrap_or(w),
                    height: known_dimensions.height.unwrap_or(h),
                }
            }),
        );
        let node = MacosNode::View(view);
        a11y::apply(
            &node,
            a11y,
            runtime_shared::accessibility::default_role(
                runtime_shared::accessibility::PrimitiveKind::ActivityIndicator,
            ),
        );
        node
    }

    /// The measurer reads `intrinsicContentSize`, which follows the control
    /// size; it just has to run again.
    pub(crate) fn update_activity_indicator_size_impl(
        &mut self,
        node: &MacosNode,
        size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize,
    ) {
        let view = node.as_view();
        let is_spinner: bool = unsafe { msg_send![view, isKindOfClass: objc2::class!(NSProgressIndicator)] };
        if !is_spinner {
            return;
        }
        let spinner = view as *const NSView as *const objc2_app_kit::NSProgressIndicator;
        unsafe { (*spinner).setControlSize(activity_indicator_control_size(size)) };
        if let Some(layout) = self.layout_of(view) {
            self.layout.mark_dirty(layout);
            Self::schedule_layout_pass_impl();
        }
    }

    pub(crate) fn insert_impl(&mut self, parent: &mut MacosNode, child: MacosNode) {
        let parent_view = parent.as_view();
        let child_view = child.as_view();

        // Detached window root (screen_recorder private layer): the content
        // view already lives in its OWN borderless overlay window. Realize
        // calls `insert(parent, node)` to splice the
        // handler's returned node into the surrounding tree — but `addSubview`
        // here would reparent the content view OUT of its overlay window and
        // INTO the main (recorded/capturable) tree. Skip the native reparent;
        // the root stays in its window. Its Taffy node remains registered
        // (sized to the window by the detached-root pass in `finish`) and the
        // realize already populated it. Mirror of iOS.
        let child_key = child_view as *const NSView as usize;

        // Portal container: it already mounted ITSELF into the host window's
        // content view in `create_portal` and is its own viewport-sized Taffy
        // root (laid out in `compute_and_apply_layout`). Realize still calls
        // `insert(declaration_parent, portal_node)` for it — doing the reparent
        // here would yank the overlay out of the host overlay and INTO the
        // surrounding tree, so it'd render inline at the declaration site (a
        // Modal at the bottom of its screen, no full-window backdrop). Skip it.
        // Mirrors iOS's `portal_instances` guard.
        if self.portal_roots.contains_key(&child_key) {
            return;
        }

        if self.detached_window_roots.contains_key(&child_key) {
            return;
        }

        // ScrollView routing: if the framework's logical parent is an
        // NSScrollView (created via `create_scroll_view`), children mount
        // inside its documentView so they participate in the scroll machinery.
        // `documentView` returns the inner FlippedView we installed. Without
        // this redirect, addSubview would add the child to the scroll view's
        // clip view at fixed coordinates and the scroll wouldn't take effect.
        //
        // NOTE: this affects only the *native* mount target. The *Taffy*
        // parent stays the scroll view itself (see below).
        let is_scroll = is_scroll_view(parent_view);
        let native_target: Retained<NSView> = if is_scroll {
            let doc_ptr: *mut NSView =
                unsafe { msg_send![parent_view, documentView] };
            if doc_ptr.is_null() {
                // Defensive: fall back to the scroll view itself if
                // documentView is somehow nil. Shouldn't happen
                // because `create_scroll_view` always installs one.
                unsafe { Retained::retain(parent_view as *const NSView as *mut NSView) }
                    .unwrap()
            } else {
                unsafe { Retained::retain(doc_ptr) }
                    .expect("NSScrollView documentView retain")
            }
        } else {
            unsafe { Retained::retain(parent_view as *const NSView as *mut NSView) }
                .unwrap()
        };

        // AppKit: `addSubview:` mounts the child. Frame is determined
        // by the layout pass; at initial build that's `finish()`, but a
        // POST-mount insert (a `presence`/`when` mount — e.g. the
        // whiteboard Settings/Preview screens) happens after `finish` has
        // already run once and won't recompute on its own. Here we just
        // establish the parent/child relationship in both the view tree
        // AND the Taffy tree, then (below) kick a coalesced pass when the
        // parent is already in a window.
        unsafe { native_target.addSubview(child_view) };

        // Mirror the parenting in Taffy against the framework's LOGICAL
        // parent — the scroll view itself, NOT its documentView. This mirrors
        // iOS's single-`UIScrollView` model: children are direct Taffy children
        // of the scroll node, so the layout pass reaches and sizes them, and
        // their frames are relative to the scroll view's content origin (== the
        // documentView origin, which sits at the clip view's top-left). The
        // documentView is then resized to the children's bounding box in
        // `sync_scroll_document_views` so AppKit can scroll. Parenting children
        // under the documentView instead orphans the whole subtree (the
        // documentView has no Taffy parent), and every child computes to 0×0 —
        // the macOS "scroll page renders blank" bug.
        let parent_layout = self.layout_for_view(parent_view);
        let child_layout = self.layout_for_view(child_view);
        self.layout.add_child(parent_layout, child_layout);

        // Retry sticky registrations that arrived before their scroll
        // ancestor existed (`apply_style` runs before `insert` — see the
        // Sticky arm there). The pending set is tiny (usually 0–1), so a
        // retry-all here is simpler than the recursive subtree walk iOS
        // does, with identical results.
        if !self.pending_sticky.is_empty() {
            let pending: Vec<(usize, runtime_shared::sticky::StickyInsets)> =
                self.pending_sticky.iter().map(|(k, v)| (*k, *v)).collect();
            for (key, insets) in pending {
                let Some(view) = self.view_to_layout.get(&key).map(|(v, _)| v.clone()) else {
                    // The view unmounted before ever gaining a scroll
                    // ancestor — drop the stale entry.
                    self.pending_sticky.remove(&key);
                    continue;
                };
                if sticky::register(self.mtm, &mut self.sticky_registry, &view, insets) {
                    self.pending_sticky.remove(&key);
                }
            }
        }

        let parent_key = parent_view as *const NSView as usize;

        // Anchored portal: position the CONTENT child absolutely against the
        // trigger and re-pin it each frame. Composition inserts children in
        // paint order — backdrop / click-away catcher FIRST, content LAST — so
        // the LATEST child claims the tracker (see `portal_policy`): freezing on
        // the first would pin a full-screen backdrop and leave the content laid
        // out top-left (the reported "renders in the corner" bug). A single-child
        // tooltip is unaffected (its one child is both first and last).
        if self.portal_instances.contains_key(&parent_key) {
            use crate::portal_policy::{anchored_insert_action, AnchoredInsertAction};
            let tracker_live = self
                .portal_instances
                .get(&parent_key)
                .is_some_and(|e| e.tracker.is_some());
            let action = anchored_insert_action(true, tracker_live);
            if matches!(
                action,
                AnchoredInsertAction::StartTracker | AnchoredInsertAction::RetrackToLatest
            ) {
                // Drop the prior tracker before wiring the new one so a
                // `[backdrop, content]` portal keeps exactly ONE live loop (on
                // the content). Dropping the `RafLoop` cancels it.
                if matches!(action, AnchoredInsertAction::RetrackToLatest) {
                    if let Some(e) = self.portal_instances.get_mut(&parent_key) {
                        e.tracker = None;
                        e.pin = None;
                    }
                }
                let spec = self.portal_instances.get(&parent_key).unwrap().anchor.clone();
                let child_rules = portal::child_style_for_anchor(&spec);
                self.layout.set_style(child_layout, &child_rules);
                let popover: Retained<NSView> = unsafe {
                    Retained::retain(child_view as *const NSView as *mut NSView)
                        .expect("retain anchored portal content view")
                };
                let (tracker, pin) = portal::start_anchor_tracker(
                    popover,
                    spec.target.clone(),
                    spec.side,
                    spec.align,
                    spec.offset,
                    spec.collision_insets,
                );
                if let Some(e) = self.portal_instances.get_mut(&parent_key) {
                    e.tracker = Some(tracker);
                    e.pin = Some(pin);
                }
            }
        }

        // Post-mount insert into a window-attached parent → queue a coalesced
        // layout pass so the freshly-mounted subtree gets sized. During the
        // initial build the target isn't in a window yet (the root is parented
        // to the host in `finish`), so this no-ops then and the mount pass
        // handles it.
        //
        // `schedule_layout_pass`'s pass runs from a run-loop observer BEFORE
        // this turn's Core Animation commit (see its docs), so a burst
        // of inserts in one batch produces exactly ONE pass that lands before
        // any paint: no per-insert O(N) re-layout (the lag), and no
        // paint-at-(0,0)-then-reposition (the flicker).
        let host_window: *mut objc2_app_kit::NSWindow =
            unsafe { msg_send![&native_target, window] };
        if crate::layout_policy::insert_needs_layout_pass(!host_window.is_null()) {
            schedule_layout_pass();
        }
    }

    /// Opt into ANCHORLESS reactive regions (the runtime-decided control-flow
    /// lowering). With this on, a style-less `when`/`for` in a children list
    /// splices its branch/rows DIRECTLY into the real parent via `insert_at` /
    /// `remove_child` — no `create_reactive_anchor` wrapper view.
    ///
    /// Why macOS needs it (it was the last backend on the anchored path): a
    /// wrapper view is a real box that AUTO-sizes to its IN-FLOW children, so a
    /// `when` whose active branch is `position: Absolute` (every popover/overlay
    /// — Settings, camera panel, media inspector) collapses the wrapper to 0×0.
    /// AppKit still PAINTS the absolute child (NSView doesn't clip subviews to
    /// bounds), but `hitTest:` won't descend into a subview unless the click is
    /// inside the 0×0 wrapper's frame — so the popover rendered fine yet
    /// swallowed every click. Splicing makes the real parent the absolute
    /// branch's layout and native parent (matching web's `display: contents`
    /// anchor), so it both paints AND hit-tests. Mirrors iOS/Android, which already opt in.
    pub(crate) fn supports_child_splice_impl(&self) -> bool {
        true
    }

    /// Remove a SPECIFIC `child` from `parent` — the removal half of an
    /// anchorless region's per-toggle rebuild. Detaches the native view AND the
    /// parallel Taffy edge, then marks the parent dirty (Taffy doesn't
    /// auto-invalidate a parent's cached size on a child-set change) and reflows
    /// so a content-sized ancestor shrinks to fit the now-shorter child set.
    /// Mirror of the per-child teardown `clear_children` does. Mirrors iOS.
    pub(crate) fn remove_child_impl(&mut self, parent: &MacosNode, child: &MacosNode) {
        let parent_view = parent.as_view();
        let child_view = child.as_view();
        let child_key = child.view_key();

        // Portal / detached-window roots aren't real children of `parent` (their
        // `insert` was skipped): a portal mounts itself into the host window, a
        // detached root (screen_recorder private layer) lives in its own
        // borderless window. `removeFromSuperview` here would yank them out of
        // their host window, and their Taffy node isn't `parent`'s child. Their
        // teardown runs via the scope-tied release paths. Symmetric with the
        // `insert` skips; mirrors iOS.
        if self.portal_roots.contains_key(&child_key)
            || self.detached_window_roots.contains_key(&child_key)
        {
            return;
        }

        // Detach the Taffy edge BEFORE removeFromSuperview (mirror
        // `clear_children`) so a stale child-set + cached parent size can't drive
        // a ghost layout on the next pass. `mark_dirty` recomputes the parent's
        // measured size.
        if let (Some(p_layout), Some(c_layout)) =
            (self.layout_of(parent_view), self.layout_of(child_view))
        {
            self.layout.remove_child(p_layout, c_layout);
            self.layout.mark_dirty(p_layout);
        }
        // Drop any pending color transition keyed on this view pointer so a
        // recycled NSView can't inherit a stale `from` color.
        transitions::forget_view(child_view);
        // Drop any in-flight presence tween (opacity/transform) on this view.
        presence::forget_view(child_view);
        // Sticky bookkeeping: the removed child may itself be sticky, or be
        // the scroll view a whole screen's sticky children registered against
        // (screen swap removes the subtree wholesale, so the per-child
        // deregisters never run — without this the registry leaks a retained
        // subtree + a live notification observer per swapped-away screen).
        sticky::deregister(&mut self.sticky_registry, child_view);
        self.pending_sticky.remove(&child_key);
        let is_scroll_child: bool =
            unsafe { msg_send![child_view, isKindOfClass: objc2::class!(NSScrollView)] };
        if is_scroll_child {
            sticky::deregister_scroll_view(&mut self.sticky_registry, child_view);
        }
        // Drop the cached text-measure signature so a recycled NSView at the
        // same address can't read a stale label sig.
        self.text_measure_sig.remove(&child_key);
        // Same for the cached applied frame (see `last_applied_frame`).
        self.last_applied_frame.remove(&child_key);
        // A clipped view's drop shadow lives on a sibling layer in the PARENT's
        // layer (see `shadow`), so `removeFromSuperview` alone would leave it
        // painting where the card was.
        shadow::detach_shadow_sibling(child_view);
        let _: () = unsafe { msg_send![child_view, removeFromSuperview] };

        // Reflow after the removal — symmetric with `insert` / `insert_at`. The
        // coalesced pass runs before this turn's Core Animation commit, so the
        // shrink lands in the same frame with no flicker; a mid-build removal on
        // a floating parent no-ops here and defers to `finish()`.
        let host_window: *mut objc2_app_kit::NSWindow =
            unsafe { msg_send![parent_view, window] };
        if crate::layout_policy::insert_needs_layout_pass(!host_window.is_null()) {
            schedule_layout_pass();
        }
    }

    /// Insert `child` into `parent` at child-array `index` — companion to
    /// `remove_child`. This is `insert` (above) with one difference: it lands the
    /// child at the region's stable `base_index` (so a region with trailing
    /// static siblings rebuilds in the right place / z-order) instead of always
    /// appending. Preserves every special case `insert` has: the portal /
    /// detached-window-root skips, the scroll-view `documentView` routing, and
    /// the window-attached layout-pass gate. Mirrors iOS.
    pub(crate) fn insert_at_impl(&mut self, parent: &mut MacosNode, child: MacosNode, index: usize) {
        let parent_view = parent.as_view();
        let child_view = child.as_view();
        let child_key = child.view_key();

        // Portal / detached-window roots mount themselves into the host window;
        // skip the parent-tree splice realize tries for them. (Mirror of
        // `insert`.)
        if self.portal_roots.contains_key(&child_key)
            || self.detached_window_roots.contains_key(&child_key)
        {
            return;
        }

        // ScrollView routing: children mount inside the inner documentView so
        // they participate in the scroll machinery, while the Taffy parent stays
        // the scroll view itself. (Mirror of `insert`.)
        let is_scroll = is_scroll_view(parent_view);
        let native_target: Retained<NSView> = if is_scroll {
            let doc_ptr: *mut NSView = unsafe { msg_send![parent_view, documentView] };
            if doc_ptr.is_null() {
                unsafe { Retained::retain(parent_view as *const NSView as *mut NSView) }.unwrap()
            } else {
                unsafe { Retained::retain(doc_ptr) }.expect("NSScrollView documentView retain")
            }
        } else {
            unsafe { Retained::retain(parent_view as *const NSView as *mut NSView) }.unwrap()
        };

        // AppKit has no `insertSubview:atIndex:`. Subviews are ordered
        // back-to-front, so to land `child` at array index `index` we insert it
        // BELOW the sibling currently at that index (which shifts to `index+1`).
        // At or past the end there's no such sibling — append on top, matching
        // `insert`'s plain `addSubview:`. The Taffy `add_child_at_index` below
        // clamps `index` identically.
        let subviews_arr: *mut NSObject = unsafe { msg_send![&*native_target, subviews] };
        let count: usize = if subviews_arr.is_null() {
            0
        } else {
            unsafe { msg_send![subviews_arr, count] }
        };
        if index >= count {
            unsafe { native_target.addSubview(child_view) };
        } else {
            let sibling: *mut NSView = unsafe { msg_send![subviews_arr, objectAtIndex: index] };
            let _: () = unsafe {
                msg_send![
                    &*native_target,
                    addSubview: child_view,
                    positioned: objc2_app_kit::NSWindowOrderingMode::NSWindowBelow,
                    relativeTo: sibling,
                ]
            };
        }

        // Mirror the parenting in Taffy against the framework's LOGICAL parent
        // (the scroll view itself, NOT its documentView — same as `insert`), at
        // the matching index so flex order tracks the native subview order.
        let parent_layout = self.layout_for_view(parent_view);
        let child_layout = self.layout_for_view(child_view);
        self.layout.add_child_at_index(parent_layout, child_layout, index);
        self.layout.mark_dirty(parent_layout);

        // Same window-attached layout-pass gate as `insert`: a splice into a
        // live parent (the post-mount `when`/`for` toggle) kicks a coalesced
        // pass so the new branch is sized + painted in the same frame; a
        // mid-build splice into a floating parent defers to `finish()`.
        let host_window: *mut objc2_app_kit::NSWindow =
            unsafe { msg_send![&native_target, window] };
        if crate::layout_policy::insert_needs_layout_pass(!host_window.is_null()) {
            schedule_layout_pass();
        }
    }

    pub(crate) fn update_text_impl(&mut self, node: &MacosNode, content: &str) {
        if let MacosNode::Label(label) = node {
            let ns = NSString::from_str(content);
            let _: () = unsafe { msg_send![label, setStringValue: &*ns] };
            // Text-content change can shift wrapped height; mark the
            // layout node dirty so the next layout pass re-measures.
            let view = node.as_view();
            if let Some(layout) = self.layout_of(view) {
                self.layout.mark_dirty(layout);
            }
        }
    }

    /// `Host::release_subtree`: the scene discarded `node`'s subtree (a
    /// dropped screen, a branch swapped out, a keyed row removed, a grid
    /// cell scrolled away). Unregister every view in it — its layout
    /// registration and Taffy node, and all per-view state keyed by its
    /// pointer (animation slots, gradient caches, frame and text-measure
    /// caches, sticky pins, tweens). Keyed by view pointer, an entry would
    /// otherwise outlive its view, and a later view the allocator puts at
    /// the same address would inherit it: a stale `anim_z_index` makes
    /// `apply_style` skip that view's static `z_index`, a stale
    /// `anim_translate_*` offsets its transform. NOT on
    /// `remove_child` / `clear_children`, which also run for moves and
    /// retired-but-animating nodes whose state must survive.
    ///
    /// Called while the subtree is still assembled — it walks `subviews`.
    pub(crate) fn release_subtree_impl(&mut self, node: &MacosNode) {
        fn collect(view: &NSView, out: &mut Vec<usize>, views: &mut Vec<Retained<NSView>>) {
            out.push(view as *const NSView as usize);
            views.push(unsafe { Retained::retain(view as *const NSView as *mut NSView) }.expect("retain"));
            let subviews: Retained<objc2_foundation::NSArray<NSView>> =
                unsafe { msg_send_id![view, subviews] };
            for sub in subviews.iter() {
                collect(sub, out, views);
            }
        }
        let mut keys = Vec::new();
        let mut views = Vec::new();
        collect(node.as_view(), &mut keys, &mut views);
        // Each key once: `remove_node` on a freed Taffy slot is a
        // corruption bug, and a subtree walk can meet a view twice.
        let mut seen = std::collections::HashSet::with_capacity(keys.len());
        for (k, view) in keys.into_iter().zip(views) {
            if !seen.insert(k) {
                continue;
            }
            self.animated_states.remove(&k);
            self.gradient_states.remove(&k);
            self.display_none.forget(&k);
            self.glyph_tints.forget(&k);
            self.end_observers.remove(&k);
            // A portal container, an overlay window root, a virtualizer or a
            // grid inside the subtree has an ordered teardown of its own
            // (`release_portal`, `release_private_layer_window`, the
            // primitives' release) that frees its registration; freeing it
            // here would pull the slot out from under that path.
            if self.portal_roots.contains_key(&k)
                || self.detached_window_roots.contains_key(&k)
                || self.virtualizer_instances.contains_key(&k)
                || self.virtual_grid_registry.contains_key(&k)
            {
                continue;
            }
            // The registration holds the view's last strong reference and a
            // Taffy node: without this, every discarded subtree (a grid
            // cell scrolled away, a disposed navigator screen) stayed
            // registered for the life of the app — never deallocated, its
            // node a stray Taffy root, and every walk over the map slower.
            if let Some(layout_node) = self.unregister_view_layout(k) {
                self.layout.remove_node(layout_node);
            }
            // Pointer-keyed side state goes with it: once the view frees,
            // AppKit can put a new view at the same address under the same
            // key, and it must not inherit a dead view's frame cache, text
            // measure, sticky pin or tween.
            self.last_applied_frame.remove(&k);
            self.text_measure_sig.remove(&k);
            self.pending_sticky.remove(&k);
            self.styled_texts.remove(&k);
            self.external_content_measures.remove(&k);
            self.external_content_fonts.remove(&k);
            sticky::deregister(&mut self.sticky_registry, &view);
            transitions::forget_view(&view);
            presence::forget_view(&view);
        }
        // The subtree is gone from the layout tree, so whatever it hung
        // from has a stale cached size until something dirties it.
        schedule_layout_pass();
    }

    /// How many views carry per-view animation state. Introspection for
    /// the `release_subtree` regression test (`tests/z_index_stacking.rs`).
    #[doc(hidden)]
    pub fn animated_state_count(&self) -> usize {
        self.animated_states.len()
    }

    pub(crate) fn clear_children_impl(&mut self, node: &MacosNode) {
        let view = node.as_view();
        // A scroll view hosts its content inside the documentView (see
        // `insert`), so walk THAT subview list — `view.subviews` is just the
        // clip view. The Taffy parent stays the scroll node itself (its
        // children are parented there), so `remove_child` below still uses
        // `layout_of(view)`.
        let native_host: Retained<NSView> = if is_scroll_view(view) {
            let doc_ptr: *mut NSView = unsafe { msg_send![view, documentView] };
            if doc_ptr.is_null() {
                unsafe { Retained::retain(view as *const NSView as *mut NSView) }.unwrap()
            } else {
                unsafe { Retained::retain(doc_ptr) }.expect("documentView retain")
            }
        } else {
            unsafe { Retained::retain(view as *const NSView as *mut NSView) }.unwrap()
        };
        let native_host: &NSView = &native_host;
        // AppKit: removeFromSuperview on each subview. Walk a
        // snapshot because removeFromSuperview mutates the
        // subviews array we'd otherwise iterate.
        let subviews_arr: *mut NSObject = unsafe { msg_send![native_host, subviews] };
        if subviews_arr.is_null() {
            return;
        }
        // NSArray copy → safe-to-iterate snapshot.
        let copy: Retained<NSObject> = unsafe {
            msg_send_id![subviews_arr, copy]
        };
        let count: usize = unsafe { msg_send![&copy, count] };
        for i in 0..count {
            let sub_ptr: *mut NSView = unsafe { msg_send![&copy, objectAtIndex: i] };
            if sub_ptr.is_null() {
                continue;
            }
            // Detached window root (screen_recorder private layer): never
            // detach an overlay content view that lives in its own borderless
            // window. It isn't a subview of the recorded tree to begin with
            // (its `insert` was skipped), but a reactive region rebuild that
            // clears a shared parent must not pull it out of its window or
            // unregister its Taffy root. Mirror of the `insert` skip + iOS.
            if self
                .detached_window_roots
                .contains_key(&(sub_ptr as *const NSView as usize))
            {
                continue;
            }
            // Mirror iOS's clear_children Taffy sync: detach the
            // Taffy edge BEFORE removeFromSuperview so a stale
            // child-set + cached parent size doesn't drive a ghost
            // layout on the next pass.
            let sub_ref: &NSView = unsafe { &*sub_ptr };
            if let (Some(p_layout), Some(c_layout)) =
                (self.layout_of(view), self.layout_of(sub_ref))
            {
                self.layout.remove_child(p_layout, c_layout);
                self.layout.mark_dirty(p_layout);
            }
            // Drop any pending color transition keyed on this view pointer so a
            // recycled NSView can't inherit a stale `from` color.
            transitions::forget_view(sub_ref);
            // Drop any in-flight presence tween (opacity/transform) — this is
            // the path the presence handler uses to tear a card down after its
            // exit animation, so the just-finished tween's state must clear.
            presence::forget_view(sub_ref);
            // Drop the cached text-measure signature (mirror `remove_child`).
            self.text_measure_sig.remove(&(sub_ptr as *const NSView as usize));
            // Same for the cached applied frame (see `last_applied_frame`).
            self.last_applied_frame.remove(&(sub_ptr as *const NSView as usize));
            // Unparent the sibling shadow layer (mirror `remove_child`) — it
            // lives in THIS view's layer, not the child's, so it would outlive
            // the child it belongs to.
            shadow::detach_shadow_sibling(sub_ref);
            let _: () = unsafe { msg_send![sub_ptr, removeFromSuperview] };
        }
    }

    pub(crate) fn apply_style_impl(&mut self, node: &MacosNode, style: &Rc<StyleRules>) {
        let view = node.as_view();
        apply_style_to_view(view, style);
        animated::apply_static_opacity(view, style, &mut self.animated_states);

        // `display: none`: layout already zeroes the subtree (Taffy
        // `Display::None`); `setHidden:` takes it out of `hitTest:` and
        // the accessibility tree too, which a zero-size view is not.
        if let Some(hidden) = self.display_none.update(view as *const NSView as usize, style) {
            let _: () = unsafe { msg_send![view, setHidden: hidden] };
        }

        // An icon's or spinner's tint from its own style's `color`, unless
        // its `color` prop owns it (`runtime_shared::glyph_tint`).
        match self.glyph_tints.update(&(view as *const NSView as usize), style) {
            Some(runtime_shared::TintChange::Paint(c)) => glyph_tint::paint(node, Some(&c)),
            Some(runtime_shared::TintChange::Default) => glyph_tint::paint(node, None),
            None => {}
        }

        // Image content-fit and position. `object_fit` maps to the image
        // view's layer `contentsGravity`; `None` ⇒ the framework default
        // `Contain`. An off-centre `object_position` draws through a content
        // sublayer (`image` module doc). A no-op
        // on non-image views (the helper guards). Kept out of
        // `apply_style_to_view` because that runs on every NSView and this is
        // image-only.
        image::apply_fit_and_position(
            view,
            style.object_fit.unwrap_or(runtime_shared::ObjectFit::Contain),
            style.object_position.unwrap_or_default(),
        );

        // Gradient install lives outside `apply_style_to_view` because
        // we need to stash the returned state in the per-view cache —
        // the helper module returns the layer + per-stop sRGB cache
        // for later `set_animated_gradient_stop` writes.
        match &style.background_gradient {
            Some(g) => {
                if let Some(state) = gradient::install_gradient(view, g) {
                    let key = view as *const NSView as usize;
                    self.gradient_states.insert(key, state);
                }
            }
            None => {
                if self.gradient_states.remove(&(view as *const NSView as usize)).is_some() {
                    gradient::remove_gradient(view);
                }
            }
        }

        // `overscroll-behavior` on an NSScrollView. Scroll *chaining* is
        // the backend's own (`scroll_chain`): a `scroll_view` / list /
        // grid passes a gesture it cannot scroll to the enclosing scroll
        // view, and `Contain` / `None` stop that, as in CSS. `None` also
        // disables the rubber-band on both axes. Applied unconditionally
        // on every style pass so a reactive flip back to `Auto` restores
        // chaining and elasticity rather than latching.
        //
        // NSScrollElasticity: 0 = Automatic, 1 = None, 2 = Allowed.
        {
            let is_scroll: bool =
                unsafe { msg_send![view, isKindOfClass: objc2::class!(NSScrollView)] };
            if is_scroll {
                use runtime_shared::OverscrollBehavior;
                let elasticity: isize = match style.overscroll_behavior {
                    Some(OverscrollBehavior::None) => 1,
                    _ => 0,
                };
                let _: () = unsafe { msg_send![view, setHorizontalScrollElasticity: elasticity] };
                let _: () = unsafe { msg_send![view, setVerticalScrollElasticity: elasticity] };
                let contain = matches!(
                    style.overscroll_behavior,
                    Some(OverscrollBehavior::Contain | OverscrollBehavior::None)
                );
                scroll_chain::set_contain(view, contain);
                // `scrollbar: Hidden`, unconditionally too, so a flip back to
                // `Auto` shows the bars again.
                scroll_chain::set_bars_hidden(
                    view,
                    matches!(style.scrollbar, Some(runtime_shared::ScrollbarVisibility::Hidden)),
                );
            }
        }

        // Position::Sticky → register against the enclosing
        // NSScrollView so the clip-view bounds-change observer pins
        // this view once scrolled past its `top` threshold. Any other
        // Position (or unset) deregisters so a Sticky → Relative
        // transition clears the carried translate. Realize fires
        // `apply_style` BEFORE `insert`, so a first-mount register may
        // find no scroll ancestor yet — record in `pending_sticky` and
        // let `insert` retry (mirrors iOS).
        {
            let sticky_key = view as *const NSView as usize;
            match style.position {
                Some(runtime_shared::Position::Sticky) => {
                    // Per-axis thresholds (`top` → vertical, `left` →
                    // horizontal) resolved by the shared helper, so
                    // every backend reads the same sides the same way.
                    let insets = runtime_shared::sticky::StickyInsets::from_style(style);
                    let registered = sticky::register(
                        self.mtm,
                        &mut self.sticky_registry,
                        view,
                        insets,
                    );
                    if !registered {
                        self.pending_sticky.insert(sticky_key, insets);
                    }
                }
                _ => {
                    sticky::deregister(&mut self.sticky_registry, view);
                    self.pending_sticky.remove(&sticky_key);
                }
            }
        }

        // Sibling stacking: `stacking_z()` (the `z_index`, else
        // `STICKY_Z` for Sticky, else 0) → `layer.zPosition`, the channel
        // `AnimProp::ZIndex` drives in the same units. Written on every
        // apply so dropping a `z_index` (or leaving Sticky) restores 0;
        // the sticky registry never touches it, so a registration retried
        // from `insert` can't clobber an explicit `z_index`. Skipped once
        // an animation has written `ZIndex` on this view: the animated
        // value overrides the static one. The view is layer-backed by
        // `apply_style_to_view` above. Core Animation paints by it;
        // `FlippedView`'s `hitTest:` makes clicks follow it
        // (`view::z_ordered_hit_test`).
        let z_animated = self
            .animated_states
            .get(&(view as *const NSView as usize))
            .is_some_and(|s| s.borrow().anim_z_index.is_some());
        if !z_animated {
            let layer: Option<Retained<NSObject>> = unsafe { msg_send_id![view, layer] };
            if let Some(layer) = layer {
                let z = style.stacking_z() as f64;
                let _: () = unsafe { msg_send![&layer, setZPosition: z] };
                backend_apple_core::shadow_layer::sync_sibling_z(&layer);
            }
            self.order_portal_after_z_change(view);
            // A virtualized item's row stacks by this z too.
            virtualizer::sync_item_z_for_child(view);
        }

        // Static `transform: [...]` from the style: percent translates into
        // the frame origin (once a layout pass has placed the view), the
        // rest into the CALayer transform.
        animated::apply_static_transform(node, style, &mut self.animated_states);

        // Push the framework's style into Taffy so flex props
        // (direction, gap, justify, align, width/height) flow into
        // the layout pass. `LayoutTree::set_style` accepts
        // `&StyleRules` directly — the translation lives inside
        // `runtime-layout`. Its return value tells us whether the change
        // actually moved any LAYOUT geometry (vs. a paint-only restyle like
        // a `:hover` color swap); we use it below to skip a needless layout
        // pass. `false` when the node has no Taffy node yet.
        let view_key = view as *const NSView as usize;
        let is_external_scroller = self.external_content_measures.contains_key(&view_key);
        let layout_changed = if let Some(layout_node) = self.layout_of(view) {
            if is_text_area_container(view) || is_external_scroller {
                // A `text_area`'s padding is realized as the inner text view's
                // `textContainerInset` (see the editable arm below), so it must
                // NOT also be Taffy padding — otherwise it's counted TWICE: Taffy
                // hands the measure_fn the content-box width (narrower than the
                // visible box) so the text wraps to more lines than it displays,
                // AND Taffy adds the padding back on top of the inset → the box
                // ends up too tall with extra space at the bottom. Zero the Taffy
                // padding so the measure sees the full box width and the height is
                // `content + one padding`.
                //
                // External content-measured scrollers (SDK leaves like
                // `codeblock`) strip for the same reason: their padding is
                // realized as the content's offset inside the documentView
                // (applied below), which the measure_fn already folds in.
                // Borders likewise: the inset below is border plus padding.
                self.layout.set_author_style(layout_node, &style.without_content_insets())
            } else if let Some(placement) = self.portal_roots.get(&view_key) {
                // Portal container: its target-derived placement stays the
                // base and the portal's own style layers on top (see
                // `portal_roots`).
                let layered = placement.clone().merge(style);
                self.layout.set_author_style(layout_node, &layered)
            } else {
                self.layout.set_author_style(layout_node, style)
            }
        } else {
            false
        };
        // Set by the Label branch below when a text-measure input (font /
        // line-height / padding) changed — those aren't in the Taffy `Style`,
        // so `layout_changed` can't see them.
        let mut measure_changed = false;

        // External content-measured scroller: realize the author's
        // `padding_*` (stripped from Taffy above) as the content's offset
        // inside the documentView container, and update the inset cell the
        // node's measure_fn reads. The padding then scrolls WITH the
        // content — text sits inset at rest and reaches the node's own edge
        // mid-scroll, matching web's `<pre> { padding }`.
        if is_external_scroller {
            measure_changed |= self.sync_external_scroller_padding(view_key, style);
        }
        // An external scroller's content font: the author's facets over the
        // SDK's base, set on the label only when they change (a new face
        // re-measures the content).
        if let Some((base, last)) = self.external_content_fonts.get(&view_key) {
            let font = style.typography_over(base);
            if last.as_ref() != Some(&font) {
                if let Some(entry) = self.external_content_measures.get(&view_key) {
                    let (content, insets) = (entry.content.clone(), entry.insets.get());
                    self.set_content_font(&content, &font, insets);
                }
                if let Some(entry) = self.external_content_fonts.get_mut(&view_key) {
                    entry.1 = Some(font);
                }
                if let Some((_, layout_node)) = self.view_to_layout.get(&view_key) {
                    let layout_node = *layout_node;
                    self.layout.mark_dirty(layout_node);
                }
                measure_changed = true;
            }
        }
        // A virtualizer's padding insets its rows (they are collection-view
        // cells, out of Taffy's reach): see `virtualizer::sync_padding`.
        virtualizer::sync_padding(&self.virtualizer_instances, view, style);

        // A button's `color` and typography, on its title and icons
        // (`button` module), as web applies them; unset ones leave AppKit's.
        // A font change changes the button's measured size.
        if let Some(button) = button::as_button(view) {
            let color = style.color.as_ref().map(|c| color_to_nscolor(&c.resolve()));
            let system_size: CGFloat =
                unsafe { msg_send![objc2::class!(NSFont), systemFontSize] };
            let font = text_style::declared_font(&self.font_registry, style, system_size);
            if button::set_style(button, color, font) {
                if let Some(layout_node) = self.layout_of(view) {
                    self.layout.mark_dirty(layout_node);
                }
                measure_changed = true;
            }
        }

        // Per-node-type text styling. Labels and text views need
        // font/color/alignment applied directly to the AppKit
        // widget; generic views skip this. Mirrors the iOS
        // `match node { IosNode::Label(_) => apply_text_style(...) }`
        // pattern.
        match node {
            MacosNode::Label(_) => {
                let color_animated = self
                    .animated_states
                    .get(&(view as *const NSView as usize))
                    .is_some_and(|s| s.borrow().anim_text_color);
                text_style::apply_text_style(view, style, true, color_animated, &self.font_registry);
                // Styled-text labels: the paragraph style is the BASE the run
                // deltas layer over, so a (re)style must rebuild the attributed
                // string. Ordering matters: property writes first (above),
                // attributed string last — never the reverse (property writes
                // after `setAttributedStringValue:` stomp per-range fonts).
                let styled_key = view as *const NSView as usize;
                if let Some(entry) = self.styled_texts.get_mut(&styled_key) {
                    entry.para = Some(style.clone());
                    let runs = entry.runs.clone();
                    let para = entry.para.clone();
                    if let MacosNode::Label(label) = node {
                        styled_text::realize(
                            label,
                            &runs,
                            para.as_deref(),
                            &self.font_registry,
                        );
                    }
                }
                // Border and padding on a `text()` node: Taffy reserves them
                // (sizing the outer label frame), but the glyphs would paint
                // flush in a corner without an inset. Push the same per-side
                // `content_insets` into the cell's draw inset (see
                // `view::IdealystLabelCell`) so the text lands in the content
                // rect, matching the iOS handler.
                let i = style.content_insets();
                view::set_label_insets(
                    view,
                    view::LabelInsets {
                        top: i.top as f64,
                        left: i.left as f64,
                        bottom: i.bottom as f64,
                        right: i.right as f64,
                    },
                );
                // A label's intrinsic height depends on its measure inputs —
                // font, line-height, letter-spacing, padding — NONE of which
                // live in the Taffy `Style`, so `layout_changed` above can't
                // see them move. Gate the re-measure (and the layout pass at the
                // end of this method) on a text-measure SIGNATURE so a paint-only
                // restyle — a `:hover` color swap, which arrives on every
                // mouse-enter as content scrolls under a stationary cursor —
                // leaves the signature unchanged and schedules nothing. Only a
                // real font/metrics change dirties the node + fires a pass. This
                // is the core of the macOS scroll-jitter fix.
                let key = view as *const NSView as usize;
                let sig = crate::layout_policy::text_measure_signature(style);
                if self.text_measure_sig.get(&key) != Some(&sig) {
                    self.text_measure_sig.insert(key, sig);
                    if let Some(layout_node) = self.layout_of(view) {
                        self.layout.mark_dirty(layout_node);
                    }
                    measure_changed = true;
                }
            }
            MacosNode::View(_) if is_editable_text_control(view) || is_text_area_container(view) => {
                // NSTextField / NSTextView paint their OWN background + text
                // through AppKit (the system text-control fill + `labelColor`),
                // which composites OVER the CALayer `backgroundColor` that
                // `apply_style_to_view` set and tracks the OS appearance — so a
                // light-theme app's input rendered as a near-black box with
                // invisible text under dark mode (the idea-ui `Textarea` bug).
                // Mirror the THEME-resolved colors onto the AppKit-level
                // properties: background→color-surface (explicit wins),
                // text→color-text (explicit wins), and force `drawsBackground`
                // so the fill actually paints. Editing behaviour (caret,
                // selection, secure entry) is untouched — these are pure
                // appearance setters. Shared decision with iOS (§7).
                //
                // For a `text_area` the node is the chrome CONTAINER (a
                // FlippedView). `apply_style_to_view` already painted its surface
                // + 1px border + radius on the container's CALayer (FlippedView
                // borders render reliably; an NSScrollView's layer border does
                // NOT, which is why the chrome lives on the container). Here we
                // only style the INNER text view (colors/font/inset) and keep it
                // TRANSPARENT so the container surface + border are the visible
                // box and nothing opaque covers the border.
                let target = editable_text_target(view);
                let target: &NSView = &target;
                let bg = color_to_nscolor(&input_background_color(style.background.as_ref()));
                // A fully-transparent author background means "no fill" — turn
                // drawsBackground OFF so AppKit doesn't paint an opaque system
                // surface under it (an in-canvas text editor wants the canvas to
                // show through). Any visible alpha keeps the fill.
                let draws_bg = style_color_rgba(&input_background_color(style.background.as_ref()))[3] > 0.001;
                let fg = color_to_nscolor(&input_text_color(style.color.as_ref()));
                let _: () = unsafe { msg_send![target, setTextColor: &*fg] };
                if is_text_area_container(view) {
                    // Inner text view transparent — the container is the surface.
                    let _: () = unsafe { msg_send![target, setDrawsBackground: false] };
                } else {
                    let _: () = unsafe { msg_send![target, setDrawsBackground: draws_bg] };
                    let _: () = unsafe { msg_send![target, setBackgroundColor: &*bg] };
                }
                // Mirror the author's TYPOGRAPHY (font family/size/weight, alignment)
                // onto the AppKit widget too — `apply_style_to_view` only does the
                // CALayer-level props, so without this an NSTextField/NSTextView
                // ignores `font_family`/`font_size` and renders in the system font.
                text_style::apply_text_style(target, style, false, false, &self.font_registry);
                // Border plus padding (`content_insets`) insets the text (Taffy
                // reserves both on the node, but AppKit paints the field's text
                // flush at the cell origin). Push left/right into the centering
                // cell so the text clears the border; vertical insets are
                // reproduced by the cell's centering.
                let i = style.content_insets();
                let pad = view::LabelInsets {
                    top: i.top as f64,
                    left: i.left as f64,
                    bottom: i.bottom as f64,
                    right: i.right as f64,
                };
                if is_text_view(target) {
                    // A multi-line `text_area` (NSTextView) has no framework
                    // cell, so the field-inset path above is a no-op for it.
                    // AppKit's only text-from-edge knob on a text view is the
                    // symmetric `textContainerInset` (a CGSize: width = left &
                    // right, height = top & bottom). Author `text_area` padding
                    // is symmetric in practice (idea-ui Field uses
                    // `padding: <v> <h>`), so map horizontal←left, vertical←top.
                    // This is the platform analogue of web's `padding`; the same
                    // inset is what `measure_text_view_height` adds back, so the
                    // box grows to `content + padding` exactly like the web box.
                    let new_inset = CGSize {
                        width: pad.left as CGFloat,
                        height: pad.top as CGFloat,
                    };
                    let old_inset: CGSize = unsafe { msg_send![target, textContainerInset] };
                    let _: () = unsafe { msg_send![target, setTextContainerInset: new_inset] };
                    // A changed inset changes the measured height (it's added to
                    // both edges) — dirty the node so the next pass re-measures,
                    // mirroring the label `text_measure_signature` gate. The
                    // Taffy node is the SCROLL VIEW (`view`), not the text view.
                    if (old_inset.width - new_inset.width).abs() > f64::EPSILON
                        || (old_inset.height - new_inset.height).abs() > f64::EPSILON
                    {
                        if let Some(layout_node) = self.layout_of(view) {
                            self.layout.mark_dirty(layout_node);
                        }
                        measure_changed = true;
                    }
                } else {
                    view::set_text_field_insets(target, pad);
                }
            }
            MacosNode::View(_) => {
                // NSScrollView + its NSClipView paint their background through
                // AppKit's `drawsBackground`, NOT the CALayer `backgroundColor`
                // that `apply_style_to_view` set — and AppKit's fill composites
                // over the layer. So mirror the author's `background` onto both
                // AppKit backgrounds (and re-enable drawing, which
                // `create_scroll_view` disabled for a transparent default). A
                // scroll view with no `background` stays transparent and shows
                // its parent, matching iOS's UIScrollView.
                if is_scroll_view(view) {
                    if style.background.is_none()
                        && transitions::has_color(view, transitions::ColorProp::Background)
                    {
                        // A style dropped it: back to transparent over the parent,
                        // and to the window's appearance for the scroller's knob.
                        transitions::apply_color(
                            view,
                            transitions::ColorProp::Background,
                            true,
                            [0.0, 0.0, 0.0, 0.0],
                            style.background_transition.as_ref(),
                        );
                        let inherit: *mut NSObject = std::ptr::null_mut();
                        let _: () = unsafe { msg_send![view, setAppearance: inherit] };
                    }
                    if let Some(bg) = &style.background {
                        let bg_val = bg.resolve();
                        // Animate the scroll + clip AppKit background over
                        // `background_transition` (the visible theme body/sidebar
                        // fade), or snap. `apply_color` re-enables drawsBackground
                        // on both (create_scroll_view left them transparent).
                        transitions::apply_color(
                            view,
                            transitions::ColorProp::Background,
                            true,
                            style_color_rgba(&bg_val),
                            style.background_transition.as_ref(),
                        );
                        // Match the scroll view's appearance to its background
                        // luminance so the OVERLAY SCROLLER's knob contrasts — a
                        // dark knob on a light surface, light on dark —
                        // regardless of the SYSTEM light/dark setting. Without
                        // this, a light sidebar viewed under a dark-mode system
                        // inherits a light knob that's invisible on the white
                        // background (the "scrollbar disappeared" report). The
                        // forced appearance also keeps any native controls in the
                        // scrolled content consistent with the author's theme.
                        let rgba = runtime_shared::color::parse_or(
                            &bg_val.0,
                            runtime_shared::color::Rgba::BLACK,
                        );
                        let lum = 0.299 * rgba.r as f32
                            + 0.587 * rgba.g as f32
                            + 0.114 * rgba.b as f32;
                        let name = if lum > 140.0 {
                            "NSAppearanceNameAqua"
                        } else {
                            "NSAppearanceNameDarkAqua"
                        };
                        let ns_name = NSString::from_str(name);
                        let appearance: *mut NSObject = unsafe {
                            msg_send![objc2::class!(NSAppearance), appearanceNamed: &*ns_name]
                        };
                        if !appearance.is_null() {
                            let _: () = unsafe { msg_send![view, setAppearance: appearance] };
                        }
                    }
                }
            }
        }

        // Post-mount layout commit. `finish` lays the tree out exactly once, at
        // mount. A reactive `apply_style` that changes a layout property
        // afterward (size / position / flex — e.g. the whiteboard-demo
        // recording-preview box growing from a collapsed 0×0 to its real size
        // when Record is pressed) updated Taffy via `set_style` above, but
        // nothing else drives a recompute, so the NSView keeps its stale frame
        // and the change is invisible. If this view is already in a window —
        // i.e. we're past the initial build, where views are still floating and
        // the upcoming `finish` will lay them out — schedule a coalesced pass to
        // commit the new frames. The window check is what keeps the initial
        // build from posting N redundant passes. Mirrors the Android
        // dynamic-update fix.
        // Only schedule when the change actually moved layout geometry
        // (`layout_changed`) or a label's measure inputs (`measure_changed`).
        // A paint-only restyle (color / background / border-color / radius /
        // shadow) needs only a repaint, which `apply_style_to_view` already did
        // — scheduling a full global relayout for it is what made scrolling
        // jitter (hover restyles firing a ~20ms pass per mouse-enter as cards
        // pass under the cursor). The window gate still excludes the initial
        // build, where `finish` lays everything out.
        let host_window: *mut objc2_app_kit::NSWindow =
            unsafe { msg_send![view, window] };
        if crate::layout_policy::reactive_change_needs_layout_pass(!host_window.is_null())
            && (layout_changed || measure_changed)
        {
            schedule_layout_pass();
        }
    }

    /// Wire native hover/press events to the framework's per-node state
    /// machine. Only our `FlippedView` host (view / pressable / link) tracks
    /// them — `set_state_setter` installs an `NSTrackingArea` for hover and
    /// the view's `mouseDown`/`Up` drive press. Native controls (NSTextField,
    /// NSSwitch, …) render their own system states, so they're skipped.
    /// macOS has no touch, so this is the desktop analogue of web's CSS
    /// `:hover`/`:active`.
    /// Make a node's native widget inert — the macOS half of the
    /// `set_disabled` capability (`mount_pressable`, `mount_text_input`,
    /// `mount_text_area` bind it). Until this existed the trait default was
    /// a no-op here, so a disabled control was blocked only by the
    /// framework's press/edit gate and stayed keyboard-focusable.
    ///
    /// - `pressable` / `link` host (a `FlippedView` with an activation
    ///   closure): leaves the key-view loop (`acceptsFirstResponder` /
    ///   `canBecomeKeyView` → NO), like a disabled `NSButton`.
    /// - `text_area` (chrome container → scroll view → `NSTextView`): the
    ///   text view becomes non-editable AND non-selectable — an
    ///   unselectable `NSTextView` refuses first responder, so it is not
    ///   focusable either.
    /// - any `NSControl` (`text_input`'s `NSTextField` / secure field,
    ///   `NSSwitch`, `NSSlider`, `NSButton`): `setEnabled:` — a disabled
    ///   NSTextField neither edits nor becomes key view.
    ///
    /// Each path first drops focus the node held: AppKit leaves a control
    /// that goes inert mid-edit as first responder, still taking keys.
    pub(crate) fn set_disabled_impl(&mut self, node: &MacosNode, disabled: bool) {
        let MacosNode::View(view) = node else {
            // A label is static text — nothing to make inert.
            return;
        };
        if let Some(flipped) = as_flipped_view(view).filter(|f| f.has_activate()) {
            flipped.set_disabled(disabled);
            return;
        }
        if let Some(text_view) = text_area_inner_text_view(view) {
            if disabled {
                crate::imp::view::resign_if_first_responder(&text_view);
            }
            let enabled = !disabled;
            let _: () = unsafe { msg_send![&text_view, setEditable: enabled] };
            let _: () = unsafe { msg_send![&text_view, setSelectable: enabled] };
            return;
        }
        let is_control: bool =
            unsafe { msg_send![&**view, isKindOfClass: objc2::class!(NSControl)] };
        if is_control {
            if disabled {
                crate::imp::view::resign_if_first_responder(view);
            }
            let _: () = unsafe { msg_send![&**view, setEnabled: !disabled] };
        }
    }

    pub(crate) fn attach_states_impl(&mut self, node: &MacosNode, setter: Rc<dyn Fn(StateBits, bool)>) {
        let view = node.as_view();
        if let Some(fv) = as_flipped_view(view) {
            fv.set_state_setter(setter.clone());
            // A `text_area` chrome container IS a FlippedView (hover/press via
            // the tracking area above), but its FOCUSED state must come from the
            // inner NSTextView's first-responder change — the FlippedView never
            // becomes first responder. Install the focus driver on the inner view
            // so the `state focused` border (focus ring) lights on edit, like the
            // single-line Field.
            if is_text_area_container(view) {
                let focus_setter = setter.clone();
                let inner = editable_text_target(view);
                view::set_text_area_focus_setter(
                    &inner,
                    Rc::new(move |on: bool| focus_setter(StateBits::FOCUSED, on)),
                );
            }
            return;
        }
        // Native controls render their own hover/press, so they're not
        // FlippedViews — but the framework's FOCUSED state still needs to
        // drive a `focused` style variant (the text-input focus ring). An
        // NSTextField doesn't route focus through the FlippedView state
        // machine, so observe its begin/end-editing notifications and flip
        // StateBits::FOCUSED from them. This is the macOS equivalent of the
        // web backend's `:focus` mapping (§7).
        let view = node.as_view();
        if is_editable_text_control(view) {
            // Drive FOCUSED from the field's VCenterTextFieldCell, which fires on
            // field-editor engage/resign. (The control's begin/end-editing
            // notifications and its delegate both proved silent for our
            // framework-chromed field, but the cell's edit/select/endEditing
            // overrides are always invoked — they position the field editor.)
            let focus_setter = setter.clone();
            view::set_text_field_focus_setter(
                view,
                Rc::new(move |on: bool| focus_setter(StateBits::FOCUSED, on)),
            );
        }
    }

    pub(crate) fn set_animated_f32_impl(
        &mut self,
        node: &MacosNode,
        prop: runtime_shared::animation::AnimProp,
        value: f32,
    ) {
        // `MaxHeight` is the one layout-affecting animated prop (the rest
        // are paint/transform-only CALayer writes). It has to flow into
        // Taffy and reflow the subtree, not into a CALayer property. The
        // reference consumer is idea-ui's `Collapsible(transition =
        // Measured)`, which tweens the body's max-height between `0` and
        // its measured content height. Without this arm the body's Taffy
        // node keeps its natural height and the section never collapses —
        // only the padding/opacity chrome animates via the variant swap,
        // leaving a tall empty box (the "doesn't collapse all the way"
        // bug). Mirrors the prop's documented "iOS Taffy max_size
        // constraint" intent.
        if let runtime_shared::animation::AnimProp::MaxHeight = prop {
            let view = node.as_view();
            if let Some(layout) = self.layout_of(view) {
                self.layout.set_animated_max_height(layout, Some(value));
                // Reflow synchronously so the new cap is committed to the
                // view frames in THIS frame. The AV tween fires ~60×/sec
                // from the animation clock (a CADisplayLink/timer callback,
                // outside any `apply_style` borrow), so a same-turn pass
                // keeps the collapse smooth instead of lagging the driver
                // by a frame — same rationale as `note_text_area_edited`.
                self.run_layout_pass_now();
            }
            return;
        }
        animated::set_animated_f32(node, prop, value, &mut self.animated_states);
        if let runtime_shared::animation::AnimProp::ZIndex = prop {
            self.order_portal_after_z_change(node.as_view());
            virtualizer::sync_item_z_for_child(node.as_view());
        }
    }

    /// A portal container sits in the host content view, whose stock
    /// `hitTest:` walks by index: after its z changes, re-sort the mounted
    /// portals so clicks follow paint (`view::order_portals_in_host`).
    fn order_portal_after_z_change(&self, view: &NSView) {
        if !self.portal_mount_seq.contains_key(&(view as *const NSView as usize)) {
            return;
        }
        let host: Option<Retained<NSView>> = unsafe { msg_send_id![view, superview] };
        if let Some(host) = host {
            view::order_portals_in_host(&host, &self.portal_mount_seq);
        }
    }

    pub(crate) fn set_animated_color_impl(
        &mut self,
        node: &MacosNode,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        if matches!(prop, runtime_shared::animation::AnimProp::ForegroundColor) {
            self.animated_states
                .entry(node.as_view() as *const NSView as usize)
                .or_insert_with(|| std::cell::RefCell::new(animated::AnimatedState::new()))
                .borrow_mut()
                .anim_text_color = true;
        }
        // Gradient stop writes need the per-view cache (layer +
        // sRGB stops), so they route here at the backend level
        // rather than into the standalone `animated::set_animated_color`
        // helper. Background / foreground writes still go through
        // the helper.
        if let runtime_shared::animation::AnimProp::GradientStopColor(idx) = prop {
            let view = node.as_view();
            let key = view as *const NSView as usize;
            if let Some(state) = self.gradient_states.get_mut(&key) {
                gradient::set_animated_gradient_stop(state, idx as usize, value);
            }
            return;
        }
        animated::set_animated_color(node, prop, value);
    }

    /// Presence enter/exit animation (opacity + 2D translate + uniform scale).
    /// Without this override the trait default no-ops, so presence-controlled
    /// subtrees mounted/unmounted with no animation — the reported "toasts don't
    /// animate at all on macOS." Drives a raf-clock tween (see `imp::presence`),
    /// the same engine shape as the color `transitions` module, since AppKit has
    /// no single API that animates both `NSView.alphaValue` and a layer-backed
    /// view's transform.
    pub(crate) fn apply_presence_impl(
        &mut self,
        node: &MacosNode,
        mut state: runtime_shared::PresenceState,
        transition: Option<(u32, runtime_shared::Easing)>,
    ) {
        // A state with no opacity lets go of the field: it rests on the static
        // value, and a restyle may write it again.
        let view = node.as_view();
        let anim = self
            .animated_states
            .entry(view as *const NSView as usize)
            .or_insert_with(|| std::cell::RefCell::new(animated::AnimatedState::new()));
        let mut anim = anim.borrow_mut();
        anim.presence_opacity = state.opacity.is_some();
        state.opacity = state.opacity.or(anim.static_opacity);
        drop(anim);
        presence::apply_presence(view, state, transition);
    }

    // -----------------------------------------------------------------
    // Accessibility
    // -----------------------------------------------------------------
    //
    // `dump_accessibility_tree` stays at its default (returns `None`).
    // AppKit walks each NSView's NSAccessibility attributes directly —
    // there's no parallel semantics tree to dump.

    pub(crate) fn update_accessibility_impl(
        &mut self,
        node: &MacosNode,
        a11y_props: &runtime_shared::accessibility::AccessibilityProps,
        inferred_role: Option<runtime_shared::accessibility::Role>,
    ) {
        a11y::apply(node, a11y_props, inferred_role);
    }

    pub(crate) fn announce_for_accessibility_impl(
        &mut self,
        msg: &str,
        priority: runtime_shared::accessibility::LiveRegionPriority,
    ) {
        a11y::announce(msg, priority);
    }

    pub(crate) fn make_view_handle_impl(&self, node: &MacosNode) -> runtime_shared::ViewHandle {
        handles::make_view_handle(node)
    }

    pub(crate) fn make_button_handle_impl(&self, node: &MacosNode) -> runtime_shared::ButtonHandle {
        handles::make_button_handle(node)
    }

    pub(crate) fn make_pressable_handle_impl(&self, node: &MacosNode) -> runtime_shared::PressableHandle {
        handles::make_pressable_handle(node)
    }

    pub(crate) fn create_virtual_grid_impl(
        &mut self,
        callbacks: runtime_shared::primitives::virtual_grid::GridCallbacks<MacosNode>,
        overscan: impl Into<runtime_shared::primitives::virtual_grid::GridOverscan>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        let view = virtual_grid::create(
            self.mtm,
            &mut self.virtual_grid_registry,
            callbacks,
            overscan,
        );
        // Taffy owns the scroller's OUTER frame; cell frames live in
        // content space and are the grid engine's, so cells are
        // deliberately not Taffy nodes.
        let taffy = self.layout_for_view(&view);
        // Two-axis viewport, no Taffy children, no measure_fn: seed both
        // axes or it is 0pt in a flex column. See `create_virtualizer_impl`.
        self.layout.set_overflow_scroll(taffy, false);
        self.layout.set_overflow_scroll(taffy, true);
        // Report the grid's content size so an author can FIT it
        // (`flex_grow: 0` + `flex_basis: auto`) instead of pinning a
        // parent to `rows × row_height`. The gutter is LIVE: `create`
        // sets overlay scrollers (no room), but the "show scroll bars"
        // preference can turn them legacy under a mounted grid, and a
        // legacy horizontal scroller takes its width from the clip view —
        // see `virtual_grid::scroller_style_changed`. The seeding above
        // still makes an unstyled grid fill.
        if let (Some(metrics), Some(gutter)) = (
            virtual_grid::live_metrics(&self.virtual_grid_registry, &view),
            virtual_grid::live_gutter(&self.virtual_grid_registry, &view),
        ) {
            self.layout
                .set_measure_fn(taffy, runtime_layout::grid_intrinsic_measure_live(metrics, gutter));
        }
        let node = MacosNode::View(view);
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::List));
        node
    }

    pub(crate) fn set_virtual_grid_recycling_impl(
        &mut self,
        node: &MacosNode,
        recycling: runtime_shared::primitives::virtual_grid::GridRecycling,
    ) {
        virtual_grid::set_recycling(self, node, recycling)
    }

    pub(crate) fn set_virtual_grid_frozen_impl(
        &mut self,
        node: &MacosNode,
        frozen: runtime_shared::primitives::virtual_grid::FrozenPanes,
    ) {
        virtual_grid::set_frozen(self, node, frozen)
    }

    pub(crate) fn virtual_grid_data_changed_impl(&mut self, node: &MacosNode) {
        virtual_grid::data_changed(self, node)
    }

    pub(crate) fn release_virtual_grid_impl(&mut self, node: &MacosNode) {
        virtual_grid::release(self, node)
    }

    pub(crate) fn make_virtual_grid_handle_impl(
        &self,
        node: &MacosNode,
    ) -> runtime_shared::primitives::virtual_grid::VirtualGridHandle {
        virtual_grid::make_handle(node)
    }

    pub(crate) fn make_scroll_view_handle_impl(
        &self,
        node: &MacosNode,
    ) -> runtime_shared::primitives::scroll_view::ScrollViewHandle {
        handles::make_scroll_view_handle(node)
    }

    #[cfg(feature = "robot")]
    pub(crate) fn style_transition_active_impl(&self, node: &MacosNode) -> bool {
        transitions::active(node.as_view()) || animated::transform_active(node.as_view())
    }

    /// Node's rect in its parent's coordinate system. The framework's
    /// views are layer-backed + flipped (top-left origin, matching Taffy),
    /// so `-[NSView frame]` reads in the same top-left space the layout
    /// pass writes. Enables the robot bridge's `get_frame` verb on macOS
    /// (used by the inspector + e2e drivers); the caps default returns
    /// `None`, which would leave every element frame-less.
    pub(crate) fn frame_impl(&self, node: &MacosNode) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        let view = node.as_view();
        let frame: CGRect = unsafe { msg_send![view, frame] };
        Some(runtime_shared::primitives::portal::ViewportRect {
            x: frame.origin.x as f32,
            y: frame.origin.y as f32,
            width: frame.size.width as f32,
            height: frame.size.height as f32,
        })
    }

    // Programmatic scroll read/write for `scroll_view` nodes — the
    // robot `set_scroll` action's backend half (the pan analogue e2e drives
    // use where no scriptable input exists; converges with iOS's
    // `contentOffset` pair per CLAUDE.md §7). AppKit's unit of scroll state
    // is the clip view's bounds origin: `scrollToPoint:` on the clip view is
    // the programmatic scroll primitive, and `reflectScrolledClipView:`
    // resyncs the scroller knobs. The documentView is a flipped
    // `ScrollDocumentView`, so `y` grows downward — same coordinate meaning
    // as iOS/web scroll offsets. Non-scroll nodes read (0,0) / ignore writes,
    // matching the trait defaults.
    /// `on_end_reached`, for anything that wraps an `NSScrollView` —
    /// `scroll_view` and the virtualizer both do, so one observer serves
    /// both and they agree on what "arrived" means. See
    /// [`callbacks::install_end_observer`]. Not a scroll view: nothing
    /// to observe, and the callback stays silent, which is the
    /// documented degradation.
    ///
    /// Retained in `callback_targets` for the process lifetime — the
    /// same trade `scroll_view`'s `on_scroll` observer makes, and the
    /// clip view dying with its scroll view is what stops the
    /// notifications.
    pub(crate) fn observe_scroll_end_impl(
        &mut self,
        node: &MacosNode,
        horizontal: bool,
        threshold: f32,
        on_end: Rc<dyn Fn()>,
    ) {
        let view = node.as_view();
        if !is_scroll_view(view) {
            return;
        }
        if let Some(target) =
            callbacks::install_end_observer(self.mtm, view, horizontal, threshold, on_end)
        {
            self.end_observers.insert(node.view_key(), target.clone());
            // SAFETY: an `EndReachObserverTarget` is an `NSObject`.
            self.callback_targets.push(unsafe { Retained::cast::<NSObject>(target) });
        }
    }

    /// A live `end_reached_threshold`: the observer's zone moves; the next
    /// scroll sample decides against it.
    pub(crate) fn update_scroll_end_threshold_impl(&mut self, node: &MacosNode, px: f32) {
        if let Some(observer) = self.end_observers.get(&node.view_key()) {
            objc2::DeclaredClass::ivars(&**observer).reach.borrow_mut().set_threshold(px);
        }
    }

    pub(crate) fn update_virtualizer_layout_impl(
        &mut self,
        node: &MacosNode,
        layout: runtime_shared::VirtualLayout,
    ) {
        virtualizer::set_layout(&self.virtualizer_instances, node.as_view(), layout);
    }

    pub(crate) fn update_virtualizer_start_threshold_impl(&mut self, node: &MacosNode, px: f32) {
        virtualizer::set_start_threshold(&self.virtualizer_instances, node.as_view(), px);
    }

    pub(crate) fn node_scroll_impl(&self, node: &MacosNode) -> (f32, f32) {
        let view = node.as_view();
        if !is_scroll_view(view) {
            return (0.0, 0.0);
        }
        unsafe {
            let clip: *mut NSView = msg_send![view, contentView];
            if clip.is_null() {
                return (0.0, 0.0);
            }
            let bounds: CGRect = msg_send![&*clip, bounds];
            (bounds.origin.x as f32, bounds.origin.y as f32)
        }
    }

    /// Clamped to the scrollable range (`ScrollOps::set_node_scroll`): the
    /// clip view's `scrollToPoint:` is documented to move its bounds origin
    /// to the point given, so the range is applied here rather than left to
    /// the clip view's constraint, and a page that comes back shorter is
    /// restored to its end.
    pub(crate) fn set_node_scroll_impl(&mut self, node: &MacosNode, x: f32, y: f32) {
        let view = node.as_view();
        if !is_scroll_view(view) {
            return;
        }
        let (x, y) = handles::scroll_port(node, runtime_vocabulary::caps::ScrollTarget::Node)
            .map_or((x, y), |range| range.clamp(x, y));
        unsafe {
            let clip: *mut NSView = msg_send![view, contentView];
            if clip.is_null() {
                return;
            }
            let point = objc2_foundation::CGPoint { x: x as f64, y: y as f64 };
            let _: () = msg_send![&*clip, scrollToPoint: point];
            let _: () = msg_send![view, reflectScrolledClipView: &*clip];
        }
    }

    pub(crate) fn make_text_handle_impl(&self, node: &MacosNode) -> runtime_shared::TextHandle {
        handles::make_text_handle(node)
    }

    pub(crate) fn make_text_input_handle_impl(
        &self,
        node: &MacosNode,
    ) -> runtime_shared::primitives::text_input::TextInputHandle {
        handles::make_text_input_handle(node)
    }

    pub(crate) fn make_text_area_handle_impl(
        &self,
        node: &MacosNode,
    ) -> runtime_shared::primitives::text_area::TextAreaHandle {
        handles::make_text_area_handle(node)
    }

    pub(crate) fn create_virtualizer_impl(
        &mut self,
        callbacks: runtime_shared::VirtualizerCallbacks<MacosNode>,
        overscan: f32,
        layout: runtime_shared::VirtualLayout,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // Real NSCollectionView wrap with cell reuse — see
        // `imp/virtualizer.rs` for the AppKit-flavored adapter.
        // Mirrors iOS's UICollectionView pattern: data source +
        // delegate routed via a custom NSObject, items dequeued
        // from a reuse pool, per-item Scope released on
        // displayEnd / reuse / teardown. Single-section lists +
        // uniform grids (`lanes > 1`).
        let horizontal = layout.axis.is_horizontal();
        let view = virtualizer::create(
            self.mtm,
            &mut self.virtualizer_instances,
            callbacks,
            overscan,
            layout,
        );
        let taffy = self.layout_for_view(&view);
        // This IS an `NSScrollView` — the very class `create_scroll_view`
        // seeds a few hundred lines up — and a viewport with no Taffy
        // children and no measure_fn is 0pt tall in a flex column until
        // seeded: nothing to grow to, nothing to fill with. `overflow:
        // scroll` + `flex_basis: 0` / `flex_grow: 1`, exactly as every
        // other viewport. An author's own height still wins (`set_style`
        // is a partial merge). Pinned by the viewport tests in
        // runtime-layout.
        self.layout.set_overflow_scroll(taffy, horizontal);
        let node = MacosNode::View(view);
        a11y::apply(
            &node,
            a11y,
            Some(runtime_shared::accessibility::Role::List),
        );
        node
    }

    /// End anchoring and the edge observers; see the virtualizer's "End
    /// anchoring".
    pub(crate) fn configure_virtualizer_anchor_impl(
        &mut self,
        node: &MacosNode,
        anchor: runtime_shared::VirtualizerAnchor,
    ) {
        virtualizer::configure_anchor(&self.virtualizer_instances, node.as_view(), anchor);
    }

    /// The list's content inset; see the virtualizer's `set_content_inset`.
    pub(crate) fn set_virtualizer_content_inset_impl(
        &mut self,
        node: &MacosNode,
        inset: runtime_shared::primitives::virtualizer::ContentInset,
    ) {
        virtualizer::set_content_inset(&self.virtualizer_instances, node.as_view(), inset);
    }

    pub(crate) fn virtualizer_data_changed_impl(&mut self, node: &MacosNode) {
        // Schedules the keyed batch update (or a reload when the diff
        // is unusable) for a later run-loop turn; see
        // `virtualizer::data_changed`.
        let view = node.as_view();
        virtualizer::data_changed(view);
    }

    pub(crate) fn release_virtualizer_impl(&mut self, node: &MacosNode) {
        // Mirrors iOS's teardown — disconnect dataSource/delegate so
        // queued AppKit events become no-ops, drain mounted scopes,
        // drop the side-state entry. Without this, AppKit's lingering
        // layout pass after the framework's scope drop would invoke
        // released `Signal` closures and panic.
        let view = node.as_view();
        self.end_observers.remove(&node.view_key());
        virtualizer::release(&mut self.virtualizer_instances, view);
    }

    pub(crate) fn create_graphics_impl(
        &mut self,
        on_ready: runtime_shared::primitives::graphics::OnReady,
        on_resize: runtime_shared::primitives::graphics::OnResize,
        on_lost: runtime_shared::primitives::graphics::OnLost,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // CAMetalLayer-backed NSView wrapping a wgpu Surface.
        // Mirrors the iOS `imp/graphics.rs` pattern — MetalView
        // (NSView subclass with `-makeBackingLayer` returning
        // CAMetalLayer) + `raw_window_handle::AppKitWindowHandle`
        // provider + scheduled `on_ready` callback fired on the
        // next runloop turn once AppKit's layout has assigned a
        // real frame.
        let node = graphics::create_graphics(
            self.mtm,
            &mut self.callback_targets,
            on_ready,
            on_resize,
            on_lost,
        );
        if let MacosNode::View(view) = &node {
            let _ = self.layout_for_view(view);
        }
        a11y::apply(&node, a11y, None);
        node
    }

    pub(crate) fn create_icon_impl(
        &mut self,
        data: &runtime_shared::primitives::icon::IconData,
        color: Option<&Color>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // Real vector-path rendering via `CAShapeLayer` with a
        // CGPath built by the shared SVG parser in
        // `backend_apple_core::icon_path`. Identical render output
        // to iOS — both backends now drive off the same parser, so
        // a Lucide icon looks the same on iOS and macOS without
        // duplicated path-handling code.
        let view = icon::create_icon(self.mtm, data, color);
        self.glyph_tints.register(&*view as *const NSView as usize, color);

        // Pin a 24×24 default intrinsic size so flex layout gives
        // the icon a stable footprint matching iOS. Style-driven
        // overrides on `width`/`height` still win because
        // known_dimensions short-circuits the closure body.
        const ICON_SIZE: f32 = 24.0;
        let layout = self.layout_for_view(&view);
        self.set_timed_measure_fn(
            "layout_measure_icon",
            layout,
            Rc::new(move |known_dimensions, _available_space| {
                runtime_layout::Size {
                    width: known_dimensions.width.unwrap_or(ICON_SIZE),
                    height: known_dimensions.height.unwrap_or(ICON_SIZE),
                }
            }),
        );

        let node = MacosNode::View(view);
        a11y::apply(
            &node,
            a11y,
            runtime_shared::accessibility::default_role(
                runtime_shared::accessibility::PrimitiveKind::Icon,
            ),
        );
        node
    }

    pub(crate) fn update_icon_color_impl(&mut self, node: &MacosNode, color: &Color) {
        self.glyph_tints.set_explicit(node.as_view() as *const NSView as usize);
        icon::update_icon_color(node, color);
    }

    pub(crate) fn create_portal_impl(
        &mut self,
        target: runtime_shared::primitives::portal::PortalTarget,
        _on_dismiss: Option<Rc<dyn Fn()>>,
        _trap_focus: bool,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // Full-viewport overlay attached to the host window's contentView. Scrim
        // styling, named-slot routing, on_dismiss event firing, and focus
        // trapping are deferred. For a VIEWPORT target the container's flex
        // style (from the placement) positions its single content child within
        // the viewport; FullScreen fills it with its content (a one-column
        // grid, `viewport_container_rules`). For an ANCHOR target the container
        // uses a NEUTRAL flex style and the content child is positioned
        // absolutely against the trigger rect + tracked each frame (see
        // `insert` / `imp::portal`); without that the content laid out at the
        // container's top-left — the tooltip/popover "renders in the corner" bug.
        use runtime_shared::primitives::portal::PortalTarget;
        let anchor_spec = match &target {
            PortalTarget::Anchor { target: t, side, align, offset, collision_insets } => Some(portal::AnchorSpec {
                target: t.clone(),
                side: *side,
                align: *align,
                offset: *offset,
                collision_insets: *collision_insets,
            }),
            _ => None,
        };
        let container_rules = if anchor_spec.is_some() {
            portal::container_style_for_anchor()
        } else {
            portal_container_style(&target)
        };

        let content = FlippedView::new(self.mtm);
        let content: Retained<NSView> = Retained::into_super(content);

        // Attach to the host window's contentView if available. The
        // overlay is added as the topmost subview so it draws above
        // the rest of the tree. If no host yet (mid-build), defer —
        // the layout pass / `set_host_root` will attach the parent
        // chain later. Here we still return the orphan content view
        // so the framework can `insert` children into it.
        let portal_key = &*content as *const NSView as usize;
        self.portal_mount_seq.insert(portal_key, self.next_portal_seq);
        self.next_portal_seq += 1;
        if let Some(host) = self.host_root.as_ref() {
            unsafe { host.addSubview(&content) };
            // Appended = topmost by index; a portal mounted earlier with a
            // higher `z_index` must stay above it for clicks too.
            view::order_portals_in_host(host, &self.portal_mount_seq);
        }

        // Register the container as its own Taffy root, sized via the placement
        // flex style. It's an orphan (no Taffy parent — `insert` skips the
        // realize's reparent via `portal_roots`), so `compute_and_apply_layout`
        // computes it against the viewport (Auto axes fill to the window) and the
        // placement's justify/align positions the content child inside it.
        let layout_node = self.layout_for_view(&content);
        self.layout.set_style(layout_node, &container_rules);
        self.portal_roots.insert(portal_key, container_rules);

        // Anchored portals carry their descriptor + (later) tracker so `insert`
        // can position the content child against the trigger and `release_portal`
        // can stop the tracker. Viewport portals get no entry.
        if let Some(anchor) = anchor_spec {
            self.portal_instances.insert(portal_key, portal::PortalEntry { anchor, tracker: None, pin: None });
        }

        // Hold a strong ref so a future `release_portal` can
        // detach it cleanly. Without a side-map entry, removal
        // would require walking the tree.
        let node = MacosNode::View(content);
        a11y::apply(&node, a11y, None);
        node
    }

    /// A live `placement` / `side` / `align` / `offset` /
    /// `collision_insets`: re-place the mounted portal.
    pub(crate) fn update_portal_target_impl(
        &mut self,
        node: &MacosNode,
        target: runtime_shared::primitives::portal::PortalTarget,
    ) {
        use runtime_shared::primitives::portal::PortalTarget;
        let key = node.view_key();
        let Some(layout) = self.layout_of(node.as_view()) else {
            return;
        };
        if !self.portal_roots.contains_key(&key) {
            return;
        }
        let spec = match &target {
            PortalTarget::Anchor { target: t, side, align, offset, collision_insets } => Some(portal::AnchorSpec {
                target: t.clone(),
                side: *side,
                align: *align,
                offset: *offset,
                collision_insets: *collision_insets,
            }),
            _ => None,
        };
        let rules = match &spec {
            Some(_) => portal::container_style_for_anchor(),
            None => portal_container_restyle(&target),
        };
        self.layout.set_style(layout, &rules);
        self.portal_roots.insert(key, rules);
        match spec {
            Some(spec) => {
                // The running tracker reads the pin, so it places against
                // the new spec on its next frame without hiding the content.
                let entry = self
                    .portal_instances
                    .entry(key)
                    .or_insert_with(|| portal::PortalEntry { anchor: spec.clone(), tracker: None, pin: None });
                if let Some(pin) = &entry.pin {
                    pin.borrow_mut().retarget(&spec);
                }
                entry.anchor = spec;
            }
            None => {
                self.portal_instances.remove(&key);
            }
        }
        self.layout.mark_dirty(layout);
        Self::schedule_layout_pass_impl();
    }

    pub(crate) fn release_portal_impl(&mut self, node: &MacosNode) {
        let key = node.view_key();
        self.portal_roots.remove(&key);
        self.portal_mount_seq.remove(&key);
        // Drop the anchored-portal entry FIRST so its `raf_loop` tracker stops
        // before the view leaves the hierarchy — a tracker firing into a
        // detached popover would keep reading a stale frame and re-pinning a
        // dead view. `RafLoop`'s Drop cancels the loop.
        self.portal_instances.remove(&key);
        let view = node.as_view();
        // Mirror `remove_child`: the portal root's own sibling shadow layer
        // belongs to the host window's content layer, not to the portal.
        shadow::detach_shadow_sibling(view);
        unsafe { view.removeFromSuperview() };
    }

    pub(crate) fn set_portal_hidden_impl(&mut self, node: &MacosNode, hidden: bool) {
        // Toggle the portal container's visibility without tearing it down, so
        // an overlay opened on one screen doesn't float over the next after a
        // navigation (the portal is parented to the window's contentView and a
        // persistent screen keeps its scope alive). `setHidden:` also stops the
        // hidden view from hit-testing, so a popover's transparent click-away
        // catcher can't swallow clicks meant for the now-active screen. The
        // anchor tracker (anchored portals) keeps running, but `setFrame:` on a
        // hidden view is harmless and it re-pins on re-show.
        let view = node.as_view();
        let _: () = unsafe { msg_send![view, setHidden: hidden] };
    }

    /// `PortalOps::portal_focus_release`: the window's first responder, if
    /// it is inside the portal, resigns when the action runs.
    pub(crate) fn portal_focus_release_impl(&self, node: &MacosNode) -> Box<dyn FnOnce()> {
        let portal: Retained<NSView> =
            unsafe { Retained::retain(node.as_view() as *const NSView as *mut NSView) }.expect("retain NSView");
        Box::new(move || view::resign_focus_within(&portal))
    }

    pub(crate) fn create_external_impl(
        &mut self,
        _type_id: std::any::TypeId,
        type_name: &'static str,
        _payload: &Rc<dyn std::any::Any>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> MacosNode {
        // There is no backend-side External registry: third-party
        // primitives register a payload handler on the scene
        // `Registry` (`runtime_scene::Registry::register`), which dispatches
        // BEFORE reaching a backend cap — so this method is only ever the
        // last-resort placeholder an SDK's own degradation handler asks for
        // on a host it has no leg for.
        let node = external_placeholder_node(self, type_name);
        // Third-party externals declare their own role via
        // `props.role` if needed — we don't infer one here.
        a11y::apply(&node, a11y, None);
        node
    }

    pub(crate) fn release_external_impl(&mut self, node: &MacosNode) {
        // Detached window root (screen_recorder private layer): tear down its
        // borderless overlay window so it stops compositing when the layer
        // unmounts. `release_private_layer_window` returns early for any node
        // that isn't a registered detached root, so this is a cheap no-op for
        // every other external. Mirrors iOS. Future SDK leaves that hold
        // instance state would also clean up here, keyed by `view_key`.
        if self.detached_window_roots.contains_key(&node.view_key()) {
            self.release_private_layer_window(node);
        }
        // Drop the external-scroller padding-divert registration (and its
        // retained content view) for content-measured leaves like `codeblock`.
        self.external_content_measures.remove(&node.view_key());
        self.external_content_fonts.remove(&node.view_key());
    }

    pub(crate) fn finish_impl(&mut self, root: MacosNode) {
        // Compute layout against the host's bounds and walk every
        // registered view to assign frames. The iOS backend does the
        // same thing with `apply_frames`; this is the AppKit-flavored
        // equivalent.
        let host = match &self.host_root {
            Some(v) => v.clone(),
            None => {
                // Without a host root, treat the root node's NSView
                // as the host. Useful for one-off rendering tests.
                let view = root.as_view();
                unsafe {
                    Retained::retain(view as *const NSView as *mut NSView).expect("retain root")
                }
            }
        };

        // Parent the root view to the host's content view. Realize
        // calls `insert(parent, child)` only for
        // child-of-child relationships within the user's primitive
        // tree — the *top* node has no framework parent, so it never
        // becomes a subview of the host without this explicit
        // `addSubview`. iOS does the same with `pin_to_edges`; AppKit
        // doesn't need Auto Layout here because we drive frames via
        // Taffy.
        let root_view = root.as_view();
        if !std::ptr::eq(root_view as *const NSView, &*host as *const NSView) {
            // Check if already a subview to avoid double-parenting on
            // re-renders. AppKit's `addSubview:` is idempotent for the
            // same parent (it reorders rather than dupes), but the
            // logical contract is clearer if we no-op when already
            // mounted.
            let superview: *mut NSView = unsafe { msg_send![root_view, superview] };
            if superview != (&*host as *const NSView as *mut NSView) {
                view::add_app_root_to_host(&host, root_view, &self.portal_mount_seq);
            }
        }

        // Read viewport from host bounds. If the host hasn't laid out
        // yet (bounds == 0×0 at first render before the window is
        // visible), fall back to the host's frame, then the window's
        // contentRectForFrameRect. The bail-on-zero in the iOS
        // backend works because UIKit lays out before render; AppKit
        // can run render before the first window paint.
        let mut bounds: CGRect = unsafe { msg_send![&host, bounds] };
        if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
            let frame: CGRect = unsafe { msg_send![&host, frame] };
            bounds = frame;
        }
        let viewport = runtime_layout::Size {
            width: bounds.size.width as f32,
            height: bounds.size.height as f32,
        };
        // Mirror into the framework's reactive viewport signal so
        // `viewport_size()` subscribers (breakpoint hooks, responsive
        // containers, theme-cohort restyle) re-fire on window resize.
        //
        // CRITICAL: `finish` runs with the backend RefCell borrowed (the host
        // calls `backend.borrow_mut().finish(...)`), and `set_viewport_size`
        // notifies subscribers SYNCHRONOUSLY. On the first paint the viewport
        // changes from its default, which fires the breakpoint memo → theme-
        // cohort driver → `apply_style`, and `apply_style` re-borrows the
        // backend → "RefCell already borrowed" panic that aborts the process at
        // startup. So defer the mirror to a microtask: it runs after `finish`
        // returns and the borrow is released. This mirrors the Android backend
        // (`run_layout_pass`, which carries the same comment) and how iOS
        // mirrors the viewport from a UIKit resize callback rather than inside
        // layout. The local `viewport` below still drives THIS pass; only the
        // reactive signal mirror is deferred. Dedup by last-mirrored size so a
        // resize schedules exactly one microtask and the steady state none.
        if viewport.width > 0.0 && viewport.height > 0.0 {
            let next = (viewport.width, viewport.height);
            let changed = LAST_MIRRORED_VIEWPORT.with(|c| c.get()) != Some(next);
            if changed {
                LAST_MIRRORED_VIEWPORT.with(|c| c.set(Some(next)));
                runtime_shared::schedule_microtask(move || {
                    runtime_shared::set_viewport_size(runtime_shared::ViewportSize {
                        width: next.0,
                        height: next.1,
                    });
                    // World mirror (see newcore.rs, "Viewport
                    // source"): after boot this microtask is
                    // the FIRST live push — it lands the real window
                    // size in the world's viewport ctx right after
                    // mount (the ctx seeded from the pre-`finish` TLS
                    // value, which is stale on macOS because AppKit
                    // can run `finish` before the first window paint).
                    crate::newcore::forward_viewport(runtime_shared::ViewportSize {
                        width: next.0,
                        height: next.1,
                    });
                });
            }
        }
        if viewport.width <= 0.0 || viewport.height <= 0.0 {
            // Still nothing — nothing to compute against. The next
            // window resize will trigger a layout pass with real
            // bounds; bail rather than feeding Taffy zeros.
            backend_apple_core::log::apple_log(
                "[macos] finish: viewport is zero, skipping layout pass",
            );
            return;
        }

        // Compute layout starting from the root node.
        let Some(root_layout) = self.layout_of(root_view) else {
            return;
        };
        // An anchor root (several nodes, or a reactive region) is the
        // window's box.
        self.layout.blockify_root(root_layout);
        // Remember the root for post-mount passes (`run_layout_pass_global`):
        // reactive resizes after this `finish` have no `root` argument to hand
        // us, so they recompute from this stashed node instead.
        self.root_layout = Some(root_layout);
        self.compute_and_apply_layout(root_layout, viewport.width, viewport.height);
    }

    // ---------------------------------------------------------------
    // Asset / typeface registry hooks. Same forwarding as iOS, just
    // routed through the cross-Apple `FontRegistry` (`backend_apple_core::font`).
    // ---------------------------------------------------------------

    pub(crate) fn register_asset_impl(
        &mut self,
        id: runtime_shared::AssetId,
        kind: runtime_shared::AssetTag,
        source: &runtime_shared::AssetSource,
    ) {
        // Font branch routes through `apple-core`'s shared registry;
        // image branch decodes `NSImage` into the per-backend cache
        // for `create_image` to resolve. Other asset tags are no-op
        // here (registered by future SDK leaves on demand).
        let _ = self.font_registry.register_asset(id, kind, source);
        image::register_asset(&mut self.image_cache, id, kind, source);
    }

    pub(crate) fn unregister_asset_impl(
        &mut self,
        id: runtime_shared::AssetId,
        kind: runtime_shared::AssetTag,
    ) {
        self.font_registry.unregister_asset(id, kind);
    }

    pub(crate) fn register_typeface_impl(
        &mut self,
        id: runtime_shared::assets::TypefaceId,
        family_name: &str,
        faces: &[runtime_shared::assets::TypefaceFace],
        fallback: runtime_shared::assets::SystemFallback,
    ) {
        self.font_registry
            .register_typeface(id, family_name, faces, fallback);
    }

    pub(crate) fn unregister_typeface_impl(&mut self, id: runtime_shared::assets::TypefaceId) {
        self.font_registry.unregister_typeface(id);
    }
}

/// Build a visible "External X not supported on macOS" placeholder
/// for `create_external` when no handler is registered for the given
/// payload type. Mirrors the iOS placeholder pattern — single line
/// of red text so the dev / user immediately sees that a SDK binding
/// is missing rather than hitting an invisible empty rect.
fn external_placeholder_node(b: &mut MacosBackend, type_name: &'static str) -> MacosNode {
    let text = format!("External \"{type_name}\" not supported on macOS");
    let ns = NSString::from_str(&text);
    let label: Retained<NSTextField> = unsafe {
        msg_send_id![objc2::class!(NSTextField), labelWithString: &*ns]
    };
    // Multi-line wrap so a long type name (e.g. `webview::WebViewProps`)
    // doesn't get clipped.
    let cell: Retained<NSObject> = unsafe { msg_send_id![&label, cell] };
    let _: () = unsafe { msg_send![&cell, setWraps: true] };
    let _: () = unsafe { msg_send![&cell, setUsesSingleLineMode: false] };
    // System red — matches iOS placeholder intent.
    let red: Retained<NSColor> = unsafe {
        msg_send_id![objc2::class!(NSColor), systemRedColor]
    };
    let _: () = unsafe { msg_send![&label, setTextColor: &*red] };

    let view: Retained<NSView> = unsafe {
        Retained::retain(Retained::as_ptr(&label) as *mut NSView)
            .expect("retain NSTextField as NSView")
    };
    let _ = b.layout_for_view(&view);
    MacosNode::Label(label)
}



// Regression coverage for secondary-button delivery on macOS (a
// right-click on an overlay's Dismiss backdrop must dismiss, uniformly
// with web). The AppKit selector overrides themselves (`rightMouseDown:` /
// `otherMouseDown:` / Ctrl-`mouseDown:` in `view.rs`) are not reachable
// from `cargo test`: building an `NSView` and synthesizing an `NSEvent`
// needs the main thread, which libtest never gives a test (see the skip in
// `handles.rs`'s `rect_is_window_relative_not_parent_relative`). The
// closest reachable coverage is the Rust half those overrides feed: the
// button classification and the pressable tap handler's reaction to a
// secondary `Began` — the part that decides whether a right-click reaches
// the backdrop's secondary-press layer or becomes a spurious click.
#[cfg(test)]
mod secondary_press_tests {
    use super::make_tap_handler;
    use crate::imp::view::button_from_number;
    use runtime_shared::{
        set_pointer_button, PointerButton, TouchEvent, TouchId, TouchPhase, TouchPoint,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    fn ev(phase: TouchPhase) -> TouchEvent {
        TouchEvent {
            id: TouchId(1),
            phase,
            position: TouchPoint::new(1.0, 1.0),
            window_position: TouchPoint::new(1.0, 1.0),
            timestamp_ns: 0,
            force: None,
        }
    }

    /// `NSEvent.buttonNumber` → `PointerButton` (AppKit: 0 left, 1 right,
    /// 2 middle, extras upward).
    #[test]
    fn appkit_button_numbers_map_to_pointer_buttons() {
        assert_eq!(button_from_number(0), PointerButton::Primary);
        assert_eq!(button_from_number(1), PointerButton::Secondary);
        assert_eq!(button_from_number(2), PointerButton::Middle);
        assert_eq!(button_from_number(4), PointerButton::Other(4));
    }

    /// Regression: now that `FlippedView` delivers a Secondary `Began`, a
    /// pressable's tap handler must not arm on it — a Ctrl-click's release
    /// can arrive as a plain `mouseUp:`, and an armed handler would turn
    /// the context-menu press into a click. It still CONSUMES the press
    /// (web's `swallow_ancestor_touch` parity). Fails against the old
    /// handler, which armed on every `Began`.
    #[test]
    fn regression_macos_tap_handler_ignores_secondary_press() {
        let clicks = Rc::new(Cell::new(0u32));
        let c = clicks.clone();
        let h = make_tap_handler(Rc::new(move || c.set(c.get() + 1)));

        set_pointer_button(PointerButton::Secondary);
        assert!(h(&ev(TouchPhase::Began)).consumed, "secondary press is swallowed");
        set_pointer_button(PointerButton::Primary);
        h(&ev(TouchPhase::Ended));
        assert_eq!(clicks.get(), 0, "a secondary press never becomes a click");

        // A normal primary press still clicks.
        h(&ev(TouchPhase::Began));
        h(&ev(TouchPhase::Ended));
        assert_eq!(clicks.get(), 1);
    }
}

/// Off-window views only: frames need no `NSWindow`.
#[cfg(test)]
mod anchor_root_tests {
    use super::{MacosBackend, MacosNode};
    use objc2::msg_send;
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use runtime_scene::Host;
    use runtime_shared::{Length, StyleRules};
    use std::rc::Rc;

    const W: f64 = 400.0;
    const H: f64 = 300.0;

    fn view(b: &mut MacosBackend, height: Option<f32>) -> MacosNode {
        let v = b.create_view_impl(&Default::default());
        let rules = StyleRules { height: height.map(|h| Length::Px(h).into()), ..Default::default() };
        b.apply_style_impl(&v, &Rc::new(rules));
        v
    }

    /// Mount `children` under the anchor the scene hands over for an app
    /// rooted in a fragment or a reactive region; return their frames.
    fn frames(heights: &[Option<f32>]) -> Vec<(f64, f64, f64, f64)> {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let mut b = MacosBackend::new(mtm);
        let host = b.create_host_root().expect("host root");
        let bounds = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: W, height: H } };
        let _: () = unsafe { msg_send![&host, setFrame: bounds] };
        b.set_host_root(host);
        let mut root = b.create_anchor();
        let children: Vec<MacosNode> = heights.iter().map(|h| view(&mut b, *h)).collect();
        for c in &children {
            b.insert(&mut root, c.clone());
        }
        b.finish_impl(root);
        children
            .iter()
            .map(|c| {
                let f: CGRect = unsafe { msg_send![c.as_view(), frame] };
                (f.origin.x, f.origin.y, f.size.width, f.size.height)
            })
            .collect()
    }

    /// REGRESSION: an app whose root was several nodes showed an empty
    /// window: the root anchor has no layout box and no ancestor, so
    /// nothing laid its children out and every frame stayed 0×0.
    #[test]
    fn regression_an_app_rooted_in_several_nodes_is_laid_out() {
        assert_eq!(frames(&[Some(40.0), Some(50.0)]), [(0.0, 0.0, W, 40.0), (0.0, 40.0, W, 50.0)]);
    }

    /// The same for an app rooted in an `if` / `match`, whose one branch
    /// fills the window as any app root does.
    #[test]
    fn regression_an_app_rooted_in_a_reactive_branch_fills_the_window() {
        assert_eq!(frames(&[None]), [(0.0, 0.0, W, H)]);
    }
}

/// The code block's content measure (`install_external_content_measure`).
#[cfg(test)]
mod external_content_tests {
    use super::{MacosBackend, MacosNode};
    use objc2::{msg_send, msg_send_id, rc::Retained};
    use objc2_app_kit::NSTextField;
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSString};
    use runtime_scene::Host;
    use runtime_shared::{AlignItems, FlexDirection, Length, StyleRules};
    use std::cell::Cell;
    use std::rc::Rc;

    thread_local! {
        /// Content probes the measure has run on this thread.
        pub(super) static PROBES: Cell<u32> = const { Cell::new(0) };
    }

    const CODE: &str = "fn main() {\n    println!(\"a line long enough to matter\");\n}";

    fn styled(b: &mut MacosBackend, rules: StyleRules) -> MacosNode {
        let v = b.create_view_impl(&Default::default());
        b.apply_style_impl(&v, &Rc::new(rules));
        v
    }

    /// A window-sized row holding three code blocks that share its width,
    /// laid out once. Returns the backend, the blocks and their frames.
    fn row_of_code_blocks() -> (MacosBackend, Vec<MacosNode>) {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let mut b = MacosBackend::new(mtm);
        let host = b.create_host_root().expect("host root");
        let bounds = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: 600.0, height: 400.0 },
        };
        let _: () = unsafe { msg_send![&host, setFrame: bounds] };
        b.set_host_root(host);
        let mut row = styled(
            &mut b,
            StyleRules {
                flex_direction: Some(FlexDirection::Row),
                align_items: Some(AlignItems::FlexStart),
                ..Default::default()
            },
        );
        let blocks: Vec<MacosNode> = (0..3)
            .map(|_| {
                let block = styled(
                    &mut b,
                    StyleRules { flex_grow: Some(1.0.into()), ..Default::default() },
                );
                let label: Retained<NSTextField> = unsafe {
                    msg_send_id![
                        objc2::class!(NSTextField),
                        labelWithString: &*NSString::from_str(CODE)
                    ]
                };
                b.install_external_content_measure(block.as_view(), &label);
                block
            })
            .collect();
        for block in &blocks {
            b.insert(&mut row, block.clone());
        }
        PROBES.with(|p| p.set(0));
        b.finish_impl(row);
        (b, blocks)
    }

    fn frame(node: &MacosNode) -> (f64, f64) {
        let f: CGRect = unsafe { msg_send![node.as_view(), frame] };
        (f.size.width, f.size.height)
    }

    /// REGRESSION: each content probe sizes the whole text (~200 µs for a
    /// code block), and Taffy asked every block for the same widths over
    /// and over in one pass: 144 probes on the docs app's Table page. The
    /// measure goes through the per-width text-measure cache, so a block
    /// probes once per distinct width.
    #[test]
    fn regression_code_block_probes_its_content_once_per_width() {
        let (_b, blocks) = row_of_code_blocks();
        let probes = PROBES.with(|p| p.get());
        // Each block is asked at most min-content, max-content and its one
        // final definite width.
        assert!(probes <= 3 * blocks.len() as u32, "{probes} probes for {} blocks", blocks.len());
        for block in &blocks {
            let (w, h) = frame(block);
            assert_eq!(w, 200.0, "the blocks share the row's width");
            assert!(h > 0.0, "the block reports its content height");
        }
    }

    /// The cached answer includes the padding, so a padding change must
    /// re-probe: `sync_external_scroller_padding` marks the node dirty,
    /// which drops its cached widths.
    #[test]
    fn code_block_padding_change_reaches_the_cached_measure() {
        let (mut b, blocks) = row_of_code_blocks();
        let (_, before) = frame(&blocks[0]);
        let rules = StyleRules {
            flex_grow: Some(1.0.into()),
            padding_top: Some(Length::Px(10.0).into()),
            padding_bottom: Some(Length::Px(6.0).into()),
            ..Default::default()
        };
        b.apply_style_impl(&blocks[0], &Rc::new(rules));
        b.run_layout_pass_now();
        let (_, after) = frame(&blocks[0]);
        assert_eq!(after, before + 16.0);
    }

    /// The label's face as (point size, fixed pitch).
    fn face(label: &NSTextField) -> (f64, bool) {
        let font: Retained<objc2::runtime::NSObject> = unsafe { msg_send_id![label, font] };
        let size: f64 = unsafe { msg_send![&font, pointSize] };
        let fixed: bool = unsafe { msg_send![&font, isFixedPitch] };
        (size, fixed)
    }

    /// REGRESSION (#2837): a code block drew in a hard-coded 13pt
    /// monospace, whatever font the author's `.with_style` set on it. The
    /// author's facets now layer over the SDK's base on the label, and the
    /// taller face re-measures the block.
    #[test]
    fn regression_code_block_label_takes_the_authors_font_size() {
        let (mut b, blocks) = row_of_code_blocks();
        let label: Retained<NSTextField> = unsafe {
            msg_send_id![objc2::class!(NSTextField), labelWithString: &*NSString::from_str(CODE)]
        };
        b.install_external_content_measure(blocks[0].as_view(), &label);
        let base = StyleRules {
            font_family: Some(runtime_shared::FontFamily::System("monospace".into())),
            font_size: Some(Length::Px(13.0).into()),
            ..Default::default()
        };
        b.set_external_content_font(blocks[0].as_view(), base);
        b.run_layout_pass_now();
        assert_eq!(face(&label), (13.0, true), "the SDK's base is the default face");
        let (_, before) = frame(&blocks[0]);

        let author = StyleRules {
            flex_grow: Some(1.0.into()),
            font_size: Some(Length::Px(20.0).into()),
            ..Default::default()
        };
        b.apply_style_impl(&blocks[0], &Rc::new(author));
        b.run_layout_pass_now();
        assert_eq!(face(&label), (20.0, true), "a size alone keeps the monospace face");
        let (_, after) = frame(&blocks[0]);
        assert!(after > before, "the larger face re-measures the block: {before} -> {after}");

        b.apply_style_impl(
            &blocks[0],
            &Rc::new(StyleRules { flex_grow: Some(1.0.into()), ..Default::default() }),
        );
        assert_eq!(face(&label), (13.0, true), "dropping the author's size restores the base");
    }
}

/// `install_intrinsic_content_measure` + `intrinsic_content_size_changed`:
/// the measure an external view with a natural size (an `Svg`) uses.
#[cfg(test)]
mod intrinsic_content_measure_tests {
    use super::{MacosBackend, MacosNode};
    use objc2::rc::Retained;
    use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
    use objc2_app_kit::NSView;
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use runtime_scene::Host;
    use runtime_shared::{AlignItems, StyleRules};
    use std::cell::Cell;
    use std::rc::Rc;

    thread_local! {
        static NATURAL: Cell<(f64, f64)> = const { Cell::new((40.0, 30.0)) };
    }

    declare_class!(
        /// A view whose `intrinsicContentSize` is `NATURAL`.
        struct SizedView;

        unsafe impl ClassType for SizedView {
            type Super = NSView;
            type Mutability = mutability::MainThreadOnly;
            const NAME: &'static str = "IdealystTestSizedView";
        }

        impl DeclaredClass for SizedView {}

        unsafe impl SizedView {
            #[method(intrinsicContentSize)]
            fn intrinsic_content_size(&self) -> CGSize {
                let (w, h) = NATURAL.with(|n| n.get());
                CGSize::new(w, h)
            }
        }
    );

    fn frame(view: &NSView) -> (f64, f64) {
        let f: CGRect = unsafe { msg_send![view, frame] };
        (f.size.width, f.size.height)
    }

    /// An external view lays out at its natural size, and a new natural
    /// size reaches layout only once the backend is told — Taffy caches the
    /// clean node's measurement.
    #[test]
    fn external_view_sizes_to_its_intrinsic_content_and_follows_changes() {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let mut b = MacosBackend::new(mtm);
        let host = b.create_host_root().expect("host root");
        let bounds = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: 400.0, height: 300.0 },
        };
        let _: () = unsafe { msg_send![&host, setFrame: bounds] };
        b.set_host_root(host);
        let mut column = b.create_view_impl(&Default::default());
        b.apply_style_impl(
            &column,
            &Rc::new(StyleRules { align_items: Some(AlignItems::FlexStart), ..Default::default() }),
        );
        NATURAL.with(|n| n.set((40.0, 30.0)));
        let sized: Retained<SizedView> = unsafe { msg_send_id![mtm.alloc::<SizedView>(), init] };
        let view: Retained<NSView> = unsafe { Retained::cast(sized) };
        b.register_external_view(&view);
        b.install_intrinsic_content_measure(&view);
        b.insert(&mut column, MacosNode::View(view.clone()));
        b.finish_impl(column);
        assert_eq!(frame(&view), (40.0, 30.0));

        NATURAL.with(|n| n.set((80.0, 20.0)));
        b.run_layout_pass_now();
        assert_eq!(frame(&view), (40.0, 30.0), "unchanged until the backend is told");
        b.intrinsic_content_size_changed(&view);
        b.run_layout_pass_now();
        assert_eq!(frame(&view), (80.0, 20.0));
    }
}

/// The main screen's backing scale (`NSScreen.mainScreen.backingScaleFactor`),
/// 1.0 with no screen (a headless test host). The boot's first
/// `display_scale` report, before the host view is in a window
/// (newcore.rs, `start`).
pub(crate) fn main_screen_scale() -> f32 {
    let screen: *mut objc2::runtime::AnyObject =
        unsafe { objc2::msg_send![objc2::class!(NSScreen), mainScreen] };
    if screen.is_null() {
        return 1.0;
    }
    let scale: f64 = unsafe { objc2::msg_send![screen, backingScaleFactor] };
    scale as f32
}
