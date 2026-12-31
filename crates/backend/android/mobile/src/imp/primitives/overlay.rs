//! `PortalPrim` — a view overlay added to the window's decor view, for both
//! viewport-anchored and element-anchored portals.
//!
//! # Two flavors, one Node shape
//!
//! Both code paths return a content holder as the framework `Node`.
//! Realize inserts the portal's children into it; `view::insert`
//! checks `is_portal_node` and skips when realize later tries to
//! splice the holder into its surrounding parent view (the overlay
//! container already owns its parenting).
//!
//! ## Viewport-anchored: a "dumb" view overlay
//!
//! `PortalTarget::Viewport(Center | Top | Bottom | Left | Right |
//! FullScreen)`. The portal is a plain `FrameLayout` overlay added on
//! top of the app content in the SAME window — `decor.addView(overlay)`.
//! A later child of a `FrameLayout` paints above earlier ones, so the
//! overlay sits over the app and over the opaque system-bar backgrounds
//! the decor view also holds. This mirrors web (a DOM node high in the
//! tree) and iOS (a subview on the window).
//!
//! The overlay fills the window (`MATCH_PARENT` × `MATCH_PARENT`) and is
//! registered as a Taffy ROOT sized to the viewport, laid out in the NORMAL
//! `run_layout_pass`. Its padding is the host root's distance from each
//! window edge, so its content keeps viewport coordinates and stays between
//! the system bars ([`window_layout`], `crate::window_fill_policy`). A child
//! pinned to all four edges of a `FullScreen` portal fills the window, which
//! is how a scrim covers the bars. There is no
//! per-placement window gravity or `WRAP_CONTENT` sizing — the
//! *content* positions itself (the idea-ui `Modal` centers its card via
//! a flex-center wrapper + an absolutely-positioned backdrop child).
//! Composition (`AnimatedValue` on the content) owns all enter/exit
//! motion; the overlay view itself just appears, so there is no window
//! slide/fade and no deferred-show flicker.
//!
//! The runtime-core composition layers a backdrop primitive INSIDE the
//! portal (it becomes the first child of the content holder); the
//! backend configures no scrim. Tap-outside dismissal is a
//! composition-level concern (the backdrop child's `on_click`) — and
//! because everything is one view tree, the outside tap naturally hits
//! the backdrop child beneath the card.
//!
//! ### Touch modality (one view tree, no window flags)
//!
//! Modality emerges from the *content*, not from window flags (a
//! non-modal overlay must not steal touches it has no interactive child
//! for):
//!   - **Modal** (`trap_focus = true`, e.g. `Modal`): a full-bleed
//!     pressable backdrop child consumes touches, so the app beneath is
//!     blocked. The overlay is made focusable so the back key routes to
//!     it (see below).
//!   - **Non-modal** (`trap_focus = false`, e.g. `ToastHost`): the
//!     overlay `FrameLayout` is left non-clickable and non-focusable. A
//!     plain `FrameLayout` whose children don't consume a touch returns
//!     `false` from `dispatchTouchEvent`, so the touch falls through to
//!     the sibling app content beneath it in the window. No `NOT_TOUCHABLE`
//!     window flag is needed (there is no separate window) — and the
//!     "hamburger dead" regression can't recur, because a view overlay
//!     never steals touches it doesn't have an interactive child for.
//!
//! ### Focus and accessibility
//!
//! A shown modal overlay shuts out what is under it in the same window:
//! keyboard focus (Tab, D-pad) and TalkBack stay in it and in whatever was
//! opened over it (`sync_confinement`, `crate::modal_confinement_policy`).
//!
//! ### Back button
//!
//! A `Dialog` gave hardware/gesture back dismissal for free via
//! `setOnCancelListener`. A view overlay has no window to route back
//! into, so a MODAL overlay with an `on_dismiss` is a `RustModalOverlay`
//! (`FrameLayout` subclass) whose `dispatchKeyEvent` fires `on_dismiss`
//! on a KEYCODE_BACK / KEYCODE_ESCAPE ACTION_UP that nothing inside it
//! consumed — whether the overlay itself or a field inside it holds focus
//! — and consumes the key, so it never reaches the Activity's
//! `OnBackPressedDispatcher` (stack presenters, `on_back` handlers).
//! Modal overlays are focusable-in-touch-mode and take focus when
//! revealed (`AndroidBackend::run_layout_pass`), not at creation: a
//! `requestFocus` there lands on a view that is not yet attached and is
//! then set `INVISIBLE`, which drops the focus — so nothing in the window
//! held focus and Back went to the Activity (closing the app) instead of
//! the overlay. Non-modal overlays are plain, non-focusable
//! `FrameLayout`s, and back falls through to the app/navigator.
//!
//! ## Element-anchored: the same overlay, content placed by `AnchoredPlacer`
//!
//! `PortalTarget::Anchor { target, side, align, offset }` (popovers, menus,
//! tooltips). The same full-bleed overlay (so modality, back key and
//! touch pass-through behave exactly as above), whose Taffy root uses
//! `anchored_portal_policy::anchored_container_rules` so the content child
//! — the LAST child inserted, after any backdrop — sizes to its content.
//! Its top-left is then resolved by one long-lived
//! `anchored_portal_policy::AnchorTracker` (the shared `AnchoredPlacer`:
//! flip only when the content stops fitting, keep the settled side, clamp
//! with `ANCHOR_EDGE_GAP`):
//!
//! - in every layout pass ([`place_anchored_contents`]), with the content
//!   size Taffy just computed — so the first visible frame is already
//!   placed, and a content resize (a menu filter dropping rows) re-places
//!   on the pass it triggers;
//! - every frame while open ([`track_anchor`], a `raf_loop`), so the
//!   popover follows an anchor that moves without a layout pass of ours
//!   (scrolling). Mirrors iOS's per-vsync `CADisplayLink` tracker.
//!
//! The anchor rect comes from the handle's `rect()` in viewport dp (root-
//! relative — `view_rect::view_viewport_rect`), the same space as the
//! overlay's frames. This replaced a `PopupWindow` placed once with an
//! unmeasured (0×0) content size; see `crate::anchored_portal_policy`.

use crate::imp::callbacks::{leak, OverlayDismissCallback};
use crate::imp::{with_env, AndroidBackend};
use crate::anchored_portal_policy::{anchored_container_rules, AnchorTracker};
use runtime_shared::primitives::portal::{
    AnchorTarget, ElementAlign, ElementSide, PortalTarget, ViewportPlacement,
};
use jni::objects::{GlobalRef, JObject, JValue};
use jni::sys::jlong;
use jni::JNIEnv;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Per-portal backend state. Discriminates between the two portal kinds
/// so `release_portal` / the layout pass know which bookkeeping applies.
/// Both render into the same kind of host: a window-filling `FrameLayout`
/// overlay on the decor view.
pub(crate) enum PortalHost {
    /// Viewport-anchored: the overlay is a full-viewport flex column whose
    /// justify/align (from `placement`, the mapping every native backend
    /// shares) put the content where web does. `release_portal`
    /// `removeView`s it from its parent and drops its Taffy node.
    ViewOverlay { overlay: GlobalRef, placement: ViewportPlacement },
    /// Element-anchored: the content child is placed against the anchor by
    /// [`AnchorState`]'s placer on every layout pass and every frame.
    Anchored {
        overlay: GlobalRef,
        state: Rc<AnchorState>,
        /// Per-frame anchor tracker; dropping it cancels the loop.
        _tracker: runtime_shared::RafLoop,
    },
}

impl PortalInstance {
    /// The portal's full-window container.
    pub(crate) fn overlay(&self) -> &GlobalRef {
        match &self.host {
            PortalHost::ViewOverlay { overlay, .. } | PortalHost::Anchored { overlay, .. } => overlay,
        }
    }
}

pub(crate) struct PortalInstance {
    /// The overlay view (+ anchored placement state). Held as a
    /// `GlobalRef` so the JVM doesn't GC it while shown.
    pub(crate) host: PortalHost,
    /// Raw pointer to the leaked `OverlayDismissCallback`. Used by
    /// `release_portal` to blank the inner closure before tearing
    /// down the host (otherwise the host's dismiss listener would
    /// re-fire the user closure during framework-driven teardown).
    pub(crate) dismiss_cb_ptr: jlong,
    /// Hidden by `set_portal_hidden` because its screen is behind the one
    /// shown. The first reveal (`run_layout_pass`'s `pending_reveal`)
    /// leaves a hidden overlay `INVISIBLE`.
    pub(crate) hidden: bool,
    /// The portal traps focus: while shown it shuts out what is under it
    /// ([`sync_confinement`]).
    pub(crate) modal: bool,
}

/// All live portals, keyed by the content-holder node's raw pointer
/// (same scheme `anim_state` uses for animation state).
pub(crate) type PortalInstances = HashMap<usize, PortalInstance>;

// ---------------------------------------------------------------------------
// Public entry point — dispatches on PortalTarget.
// ---------------------------------------------------------------------------

pub(crate) fn create(
    b: &mut AndroidBackend,
    target: PortalTarget,
    on_dismiss: Option<Rc<dyn Fn()>>,
    trap_focus: bool,
) -> GlobalRef {
    match target {
        PortalTarget::Viewport(placement) => {
            create_overlay_portal(b, placement, on_dismiss, trap_focus)
        }
        PortalTarget::Anchor {
            target,
            side,
            align,
            offset,
            collision_insets,
        } => create_anchored_portal(b, target, side, align, offset, collision_insets, on_dismiss, trap_focus),
        // Named slots: no backend mounting infrastructure yet.
        // Fall back to a viewport-centered overlay so authors don't
        // see a hard crash — same posture as the iOS skin's Named
        // fallback.
        PortalTarget::Named(_) => {
            create_overlay_portal(b, ViewportPlacement::Center, on_dismiss, trap_focus)
        }
    }
}

// ---------------------------------------------------------------------------
// View-overlay path (viewport-anchored)
// ---------------------------------------------------------------------------

fn create_overlay_portal(
    b: &mut AndroidBackend,
    placement: ViewportPlacement,
    on_dismiss: Option<Rc<dyn Fn()>>,
    trap_focus: bool,
) -> GlobalRef {
    // `placement` does not drive window gravity/size — the overlay always
    // fills the viewport. It drives the overlay's flex justify/align
    // (`viewport_container_rules`, below), which place the content child
    // where web and the other native backends put it. Every placement
    // used to render identically here (content at the top, full width),
    // so a `Bottom` toast host drew at the top on Android alone.

    let dismiss_cb_ptr = leak(OverlayDismissCallback {
        inner: RefCell::new(on_dismiss.clone()),
        back: RefCell::new(None),
    });

    let overlay = make_overlay_view(b, trap_focus, on_dismiss.is_some(), dismiss_cb_ptr);

    // Queue the overlay for reveal once the next `run_layout_pass` lays
    // out its content. See the INVISIBLE set in `make_overlay_view` for the bug this
    // prevents (one unlaid-out frame at the 0,0 origin on mount).
    b.pending_reveal.push(overlay.clone());

    let key = AndroidBackend::node_key_of(&overlay);
    b.portal_instances.insert(
        key,
        PortalInstance {
            host: PortalHost::ViewOverlay { overlay: overlay.clone(), placement },
            dismiss_cb_ptr,
            hidden: false,
            modal: trap_focus,
        },
    );

    // Register the overlay as a Taffy ROOT sized to the viewport. It's a
    // detached sub-root (not a child of the app tree's Taffy root) so it
    // lays out in viewport space — its children then position themselves
    // (the Modal's flex-center wrapper, the toast host's bottom align).
    // `layout_for_view` creates a fresh node with both axes `Auto`, which
    // `run_layout_pass` force-fills to the viewport because the node is a
    // root. No `set_root_axes_wrap` — that band-aid existed only to let a
    // WRAP_CONTENT Dialog window's gravity center the card; with a
    // full-bleed overlay, centering is pure flex inside the content.
    let node = b.layout_for_view(&overlay);
    b.layout.set_style(
        node,
        &runtime_shared::primitives::portal::viewport_container_rules(placement),
    );

    // The overlay's subtree is inserted by realize AFTER this returns;
    // `Host::insert` kicks a coalesced layout pass when it sees an
    // insert into a portal content holder (it checks `portal_instances`),
    // so the overlay's Taffy root gets `compute()`d once its children
    // exist. No deferred `show()` is needed — the overlay is already in
    // the view tree and simply paints on the next frame.

    sync_confinement(b);
    overlay
}

/// Build the window-filling overlay `FrameLayout` both portal flavors render
/// into, add it on top of the app content on the decor view (same window),
/// and leave it `INVISIBLE` until its first layout pass (the
/// caller queues it in `pending_reveal`). See the module docs for the
/// touch-modality / back-key posture `trap_focus` selects.
fn make_overlay_view(
    b: &AndroidBackend,
    trap_focus: bool,
    has_dismiss: bool,
    dismiss_cb_ptr: jlong,
) -> GlobalRef {
    with_env(|env| {
        // The overlay container IS the content holder: a FrameLayout the
        // realize inserts portal children into directly. FrameLayout (vs
        // LinearLayout) because the backend drives all child placement
        // through Taffy frames written onto FrameLayout.LayoutParams —
        // same shape as every other `view::create`d container.
        // A modal with an `on_dismiss` is a `RustModalOverlay` (a
        // FrameLayout subclass): it closes on a Back / Escape that nothing
        // inside it consumed, including while a field inside has focus.
        let overlay = if has_dismiss {
            let class = env.find_class("io/idealyst/runtime/RustModalOverlay").unwrap();
            let overlay = env
                .new_object(
                    &class,
                    "(Landroid/content/Context;J)V",
                    &[JValue::Object(&b.context.as_obj()), JValue::Long(dismiss_cb_ptr)],
                )
                .unwrap();
            let _ = env.call_method(&overlay, "setModal", "(Z)V", &[JValue::Bool(trap_focus as u8)]);
            overlay
        } else {
            let fl_class = env.find_class("io/idealyst/runtime/RustFrameLayout").unwrap();
            env.new_object(&fl_class, "(Landroid/content/Context;)V", &[JValue::Object(&b.context.as_obj())])
                .unwrap()
        };

        // MATCH_PARENT × MATCH_PARENT so the overlay fills the window. Use
        // FrameLayout.LayoutParams (the decor view is a FrameLayout) so the
        // child is laid out full-bleed by the parent — its own children are
        // then placed by Taffy frames in viewport space, offset by the
        // overlay's padding (`window_layout`).
        const MATCH_PARENT: i32 = -1;
        let lp_class = env
            .find_class("android/widget/FrameLayout$LayoutParams")
            .unwrap();
        let lp = env
            .new_object(
                &lp_class,
                "(II)V",
                &[JValue::Int(MATCH_PARENT), JValue::Int(MATCH_PARENT)],
            )
            .unwrap();
        let _ = env.call_method(
            &overlay,
            "setLayoutParams",
            "(Landroid/view/ViewGroup$LayoutParams;)V",
            &[JValue::Object(&lp)],
        );

        // Touch modality is content-driven (see module docs). For a
        // MODAL overlay we additionally:
        //   - make the overlay focusable-in-touch-mode so keys reach it
        //     (it takes focus at reveal — see the module docs for why not
        //     here); with an on_dismiss it is a RustModalOverlay (above),
        //     whose Back / Escape handling replaces
        //     Dialog.setOnCancelListener.
        // A NON-MODAL overlay stays non-focusable + non-clickable; a
        // FrameLayout with no consuming child returns false from
        // dispatchTouchEvent and the touch falls through to the app
        // content beneath it in the window — so a toast host can't make the
        // app untappable (the "hamburger dead" hazard). Back also falls
        // through to the app/navigator for non-modal overlays, which is
        // the desired behavior (a toast shouldn't swallow back).
        if trap_focus {
            set_focus_trap(env, &overlay, true);
        }

        // A scrim child overhangs the overlay's padding box, so neither the
        // overlay nor its padding may clip what it holds.
        for setter in ["setClipChildren", "setClipToPadding"] {
            let _ = env.call_method(&overlay, setter, "(Z)V", &[JValue::Bool(0)]);
        }

        // The container fills the window above the app but is never the hit
        // itself: hit slop must not count it as the topmost layer.
        crate::imp::hit_slop::mark_passive(env, &overlay);

        // Add the overlay on top of the app content in the SAME window.
        // FrameLayout paints children in add order, so this later child
        // paints above everything the decor view already holds: the content
        // frame with the app tree's root, and the system-bar backgrounds.
        // The root is the fallback for a host context with no window.
        let parent = window_decor_view(env, b.context.as_obj())
            .unwrap_or_else(|| env.new_local_ref(b.root.as_obj()).unwrap());
        let _ = env.call_method(
            &parent,
            "addView",
            "(Landroid/view/View;)V",
            &[JValue::Object(&overlay)],
        );

        // Hide the overlay until its first layout pass positions its
        // content (revealed at the END of `run_layout_pass` via
        // `pending_reveal`). The overlay stays INVISIBLE until its first
        // layout pass positions its content, else it paints one unlaid-
        // out frame at the 0,0 origin on mount (children not yet
        // centered) — a visible snap when the modal opens. View.INVISIBLE
        // = 4 (NOT GONE = 8, which would drop it from the layout pass
        // entirely; INVISIBLE keeps it laid out but unpainted).
        const INVISIBLE: i32 = 4;
        let _ = env.call_method(
            &overlay,
            "setVisibility",
            "(I)V",
            &[JValue::Int(INVISIBLE)],
        );

        env.new_global_ref(overlay).unwrap()
    })
}

/// The Activity window's decor view, or `None` when `context` has no window.
pub(crate) fn window_decor_view<'a>(env: &mut JNIEnv<'a>, context: &JObject) -> Option<JObject<'a>> {
    let window = env
        .call_method(context, "getWindow", "()Landroid/view/Window;", &[])
        .and_then(|v| v.l());
    let _ = env.exception_clear();
    let window = window.ok().filter(|w| !w.is_null())?;
    let decor = env
        .call_method(&window, "getDecorView", "()Landroid/view/View;", &[])
        .and_then(|v| v.l());
    let _ = env.exception_clear();
    decor.ok().filter(|d| !d.is_null())
}

/// What the layout pass does differently for portals: see
/// [`window_layout`].
#[derive(Default)]
pub(crate) struct WindowLayout {
    /// Overlays, keyed like `portal_instances`. They fill the window through
    /// `MATCH_PARENT`, so a viewport-sized Taffy frame must not overwrite
    /// their `LayoutParams`.
    pub(crate) hosts: HashSet<usize>,
    /// Scrim children and the px frame `[x, y, width, height]` that fills
    /// the window, in place of Taffy's viewport frame.
    pub(crate) fills: HashMap<usize, [i32; 4]>,
}

/// `getLocationInWindow`, or `None` when the JNI call fails.
fn location_in_window(env: &mut JNIEnv, view: &JObject) -> Option<(i32, i32)> {
    let out = env.new_int_array(2).ok()?;
    env.call_method(view, "getLocationInWindow", "([I)V", &[JValue::Object(&out)]).ok()?;
    let mut xy = [0; 2];
    env.get_int_array_region(&out, 0, &mut xy).ok()?;
    Some((xy[0], xy[1]))
}

fn view_size(env: &mut JNIEnv, view: &JObject) -> Option<(i32, i32)> {
    let w = env.call_method(view, "getWidth", "()I", &[]).and_then(|v| v.i()).ok()?;
    let h = env.call_method(view, "getHeight", "()I", &[]).and_then(|v| v.i()).ok()?;
    Some((w, h))
}

/// For this layout pass: pad each overlay by the host root's distance from
/// the window's edges, so its content keeps viewport coordinates, and find
/// the scrims. A scrim is an absolutely-positioned child covering a
/// `FullScreen` portal, directly or inside a wrapper at the portal's origin.
/// In-flow children never count, however large: a placement container has
/// to stay in viewport space, or the content it positions would move under
/// the bars. A scrim gets the same padding, so its own children (the tap
/// catcher) stay in viewport coordinates too.
///
/// The root's position is read here rather than cached because the bars come
/// and go (fullscreen, pinning, rotation); each of those resizes the root,
/// which runs a new pass.
pub(crate) fn window_layout(b: &AndroidBackend, viewport: (f32, f32)) -> WindowLayout {
    use crate::window_fill_policy::{covers_viewport, root_bleed_px, window_fill_frame_px};
    let mut out = WindowLayout::default();
    if b.portal_instances.is_empty() {
        return out;
    }
    let covers = |node| {
        let f = b.layout.frame_of(node);
        covers_viewport((f.x, f.y), (f.width, f.height), viewport)
    };
    with_env(|env| {
        for instance in b.portal_instances.values() {
            let (overlay, fullscreen) = match &instance.host {
                PortalHost::ViewOverlay { overlay, placement } => {
                    (overlay, *placement == ViewportPlacement::FullScreen)
                }
                PortalHost::Anchored { overlay, .. } => (overlay, false),
            };
            let key = AndroidBackend::node_key_of(overlay);
            out.hosts.insert(key);
            let Ok(parent) = env
                .call_method(overlay.as_obj(), "getParent", "()Landroid/view/ViewParent;", &[])
                .and_then(|v| v.l())
            else {
                let _ = env.exception_clear();
                continue;
            };
            if parent.is_null() {
                continue;
            }
            let root = b.root.as_obj();
            let (Some(root_at), Some(parent_at), Some(root_size), Some(parent_size)) = (
                location_in_window(env, root),
                location_in_window(env, &parent),
                view_size(env, root),
                view_size(env, &parent),
            ) else {
                let _ = env.exception_clear();
                continue;
            };
            let bleed = root_bleed_px(
                (root_at.0 - parent_at.0, root_at.1 - parent_at.1),
                root_size,
                parent_size,
            );
            let set_padding = |env: &mut JNIEnv, view: &JObject| {
                let [l, t, r, b] = bleed.map(JValue::Int);
                let _ = env.call_method(view, "setPadding", "(IIII)V", &[l, t, r, b]);
            };
            set_padding(env, overlay.as_obj());
            if !fullscreen {
                continue;
            }
            let Some((_, overlay_node)) = b.view_to_layout.get(&key) else { continue };
            let mut candidates = Vec::new();
            for child in b.layout.children_of(*overlay_node) {
                candidates.push(child);
                if covers(child) {
                    candidates.extend(b.layout.children_of(child));
                }
            }
            for node in candidates {
                if !b.layout.is_absolute(node) || !covers(node) {
                    continue;
                }
                let Some((fill_key, (view, _))) =
                    b.view_to_layout.iter().find(|(_, (_, n))| *n == node)
                else {
                    continue;
                };
                set_padding(env, view.as_obj());
                out.fills.insert(*fill_key, window_fill_frame_px(bleed, parent_size));
            }
        }
    });
    out
}

// ---------------------------------------------------------------------------
// Anchored path (element-anchored): same overlay, content re-placed
// ---------------------------------------------------------------------------

/// An anchored portal's side, align, offset and collision insets.
type Intent = (ElementSide, ElementAlign, f32, runtime_shared::EdgeInsets);

/// Live placement state of an anchored portal. Shared between the
/// `PortalInstance` (read by the layout pass) and the per-frame tracker.
pub(crate) struct AnchorState {
    target: AnchorTarget,
    /// The ONE `AnchoredPlacer` for this portal's placement intent (sticky
    /// side); replaced only when a live target changes the intent.
    tracker: RefCell<AnchorTracker>,
    /// What `tracker` was built from.
    intent: Cell<Intent>,
    /// The content child the placement moves: the LATEST child inserted
    /// into the overlay. Composition inserts `[backdrop, content]` with the
    /// content last, so re-pointing on every insert lands on the content —
    /// the same rule as iOS `portal_policy::anchored_insert_action`.
    content: RefCell<Option<GlobalRef>>,
    /// Content size (dp) from the last layout pass — the per-frame tracker
    /// re-places with it without re-running Taffy.
    content_size: Cell<(f32, f32)>,
    /// Viewport (overlay) size in dp from the last layout pass.
    viewport: Cell<(f32, f32)>,
}

fn create_anchored_portal(
    b: &mut AndroidBackend,
    target: AnchorTarget,
    side: ElementSide,
    align: ElementAlign,
    offset: f32,
    collision_insets: runtime_shared::EdgeInsets,
    on_dismiss: Option<Rc<dyn Fn()>>,
    trap_focus: bool,
) -> GlobalRef {
    let dismiss_cb_ptr = leak(OverlayDismissCallback {
        inner: RefCell::new(on_dismiss.clone()),
        back: RefCell::new(None),
    });
    // The same in-window overlay the viewport portal uses — NOT a
    // `PopupWindow` (a second window placed once, unmeasured; see
    // `crate::anchored_portal_policy` for the bugs that caused). A
    // non-`trap_focus` popover leaves the overlay non-clickable, so taps
    // outside its content fall through to the app (iOS's passthrough
    // container); a backdrop child, when the composition asks for one,
    // catches them instead.
    let overlay = make_overlay_view(b, trap_focus, on_dismiss.is_some(), dismiss_cb_ptr);
    b.pending_reveal.push(overlay.clone());

    let state = Rc::new(AnchorState {
        target,
        tracker: RefCell::new(AnchorTracker::new(side, align, offset).with_collision_insets(collision_insets)),
        intent: Cell::new((side, align, offset, collision_insets)),
        content: RefCell::new(None),
        content_size: Cell::new((0.0, 0.0)),
        viewport: Cell::new((0.0, 0.0)),
    });

    // Re-place every frame while open: the anchor can move without any
    // layout pass of ours (a scroll under the popover, an animation). The
    // layout pass covers content resizes and the first placement; this
    // covers anchor motion. Mirrors iOS's per-vsync `CADisplayLink`
    // tracker. Dropped (cancelled) with the `PortalInstance`.
    let per_frame = state.clone();
    let tracker = runtime_shared::raf_loop(move || track_anchor(&per_frame));

    let key = AndroidBackend::node_key_of(&overlay);
    b.portal_instances.insert(
        key,
        PortalInstance {
            host: PortalHost::Anchored { overlay: overlay.clone(), state, _tracker: tracker },
            dismiss_cb_ptr,
            hidden: false,
            modal: trap_focus,
        },
    );

    // Taffy ROOT sized to the viewport (like the viewport overlay), styled
    // so the content child sizes to its content instead of stretching —
    // the placer needs the content's real size.
    let node = b.layout_for_view(&overlay);
    b.layout
        .set_style(node, &anchored_container_rules(&runtime_shared::StyleRules::default()));
    sync_confinement(b);
    overlay
}

/// One frame of the anchor tracker: re-resolve the content's top-left and,
/// if it moved, write just that view's frame (one `applyFrames` call).
fn track_anchor(state: &AnchorState) {
    let Some(content) = state.content.borrow().clone() else { return };
    let (w, h) = state.content_size.get();
    let moved = state
        .tracker
        .borrow_mut()
        .replace_if_moved(state.target.rect(), (w, h), state.viewport.get());
    let Some((x, y)) = moved else { return };
    with_env(|env| {
        let d = crate::imp::cached_density(env, &content.as_obj());
        let px = |v: f32| (v * d).round() as i32;
        crate::imp::apply_frames_batch(env, &[&content], &[px(x), px(y), px(w), px(h)]);
    });
}

/// `insert(parent, child)` hook: when `parent` is an anchored portal's
/// overlay, `child` becomes the content the placement moves.
pub(crate) fn note_inserted_child(b: &AndroidBackend, parent: &GlobalRef, child: &GlobalRef) {
    let key = AndroidBackend::node_key_of(parent);
    if let Some(PortalInstance { host: PortalHost::Anchored { state, .. }, .. }) =
        b.portal_instances.get(&key)
    {
        *state.content.borrow_mut() = Some(child.clone());
    }
}

/// Layout-pass hook: for every anchored portal, place its content child
/// against the anchor with the content's freshly computed size, overriding
/// the in-flow `(x, y)` Taffy gave it. Called with the pass's frame
/// snapshot before it is applied, so the content lands placed on the same
/// pass that sized it (no frame at the overlay origin first).
pub(crate) fn place_anchored_contents(
    b: &AndroidBackend,
    viewport: (f32, f32),
    frames: &mut [(GlobalRef, runtime_layout::Frame)],
) {
    for instance in b.portal_instances.values() {
        let PortalHost::Anchored { state, .. } = &instance.host else { continue };
        let Some(content) = state.content.borrow().clone() else { continue };
        let ckey = AndroidBackend::node_key_of(&content);
        let Some((_, frame)) = frames
            .iter_mut()
            .find(|(v, _)| AndroidBackend::node_key_of(v) == ckey)
        else {
            continue;
        };
        state.content_size.set((frame.width, frame.height));
        state.viewport.set(viewport);
        if let Some((x, y)) = state.tracker.borrow_mut().place(
            state.target.rect(),
            (frame.width, frame.height),
            viewport,
        ) {
            frame.x = x;
            frame.y = y;
        }
    }
}

/// `apply_style` hook: a portal's overlay keeps its container rules (the
/// viewport placement, or the anchored content-sizing rules) under
/// whatever style the portal itself carries. Applying the portal's style
/// alone would reset the placement — `LayoutTree::set_style` turns an
/// unset `justify_content` into `FlexStart` — which is how a
/// click-through overlay's pointer-events-only style pulled a `Bottom`
/// toast host to the top on the other backends.
pub(crate) fn overlay_layout_style(
    b: &AndroidBackend,
    node: &GlobalRef,
    style: &runtime_shared::StyleRules,
) -> Option<runtime_shared::StyleRules> {
    match b.portal_instances.get(&AndroidBackend::node_key_of(node)) {
        Some(PortalInstance { host: PortalHost::Anchored { .. }, .. }) => {
            Some(anchored_container_rules(style))
        }
        Some(PortalInstance { host: PortalHost::ViewOverlay { placement, .. }, .. }) => Some(
            runtime_shared::primitives::portal::viewport_container_rules(*placement).merge(style),
        ),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Live setters
// ---------------------------------------------------------------------------

/// Make `overlay` hold focus (or stop): focusable in touch mode, without the
/// default highlight, which would wash the whole modal.
fn set_focus_trap(env: &mut JNIEnv, overlay: &JObject, trap: bool) {
    for method in ["setFocusable", "setFocusableInTouchMode"] {
        let _ = env.call_method(overlay, method, "(Z)V", &[JValue::Bool(trap as u8)]);
    }
    if trap {
        // API 26+; the throw below 26 is cleared.
        let _ = env.call_method(overlay, "setDefaultFocusHighlightEnabled", "(Z)V", &[JValue::Bool(0)]);
    }
    let _ = env.exception_clear();
}

/// A decor child shut out by a modal, with what to give it back.
struct Confined {
    view: GlobalRef,
    importance: i32,
    /// `None` for a view that isn't a `ViewGroup`.
    focusability: Option<i32>,
}

thread_local! {
    static CONFINED: RefCell<Vec<Confined>> = const { RefCell::new(Vec::new()) };
}

/// Make what is shut out match the portals as they are now: the window's
/// views under the topmost shown modal overlay
/// (`modal_confinement_policy`), everything else as it was.
fn sync_confinement(b: &AndroidBackend) {
    let modals: Vec<&GlobalRef> = b
        .portal_instances
        .values()
        .filter(|p| p.modal && !p.hidden)
        .map(PortalInstance::overlay)
        .collect();
    if modals.is_empty() && CONFINED.with(|c| c.borrow().is_empty()) {
        return;
    }
    with_env(|env| {
        // The parent `make_overlay_view` added the overlays to.
        let Some(parent) = window_decor_view(env, b.context.as_obj()).or_else(|| env.new_local_ref(b.root.as_obj()).ok())
        else {
            return;
        };
        let count = env.call_method(&parent, "getChildCount", "()I", &[]).and_then(|v| v.i()).unwrap_or(0);
        let mut children = Vec::with_capacity(count.max(0) as usize);
        let mut is_modal = Vec::with_capacity(count.max(0) as usize);
        for index in 0..count {
            let child = env
                .call_method(&parent, "getChildAt", "(I)Landroid/view/View;", &[JValue::Int(index)])
                .and_then(|v| v.l());
            let Ok(child) = child else { continue };
            is_modal.push(modals.iter().any(|m| env.is_same_object(&child, m.as_obj()).unwrap_or(false)));
            children.push(child);
        }
        let shut = &children[..crate::modal_confinement_policy::confined_below(&is_modal)];

        CONFINED.with(|confined| {
            let mut confined = confined.borrow_mut();
            confined.retain(|held| {
                let keep = shut.iter().any(|v| env.is_same_object(v, held.view.as_obj()).unwrap_or(false));
                if !keep {
                    write_reach(env, held.view.as_obj(), held.importance, held.focusability);
                }
                keep
            });
            for view in shut {
                if !confined.iter().any(|h| env.is_same_object(view, h.view.as_obj()).unwrap_or(false)) {
                    let importance = env
                        .call_method(view, "getImportantForAccessibility", "()I", &[])
                        .and_then(|v| v.i())
                        .unwrap_or(crate::a11y_policy::IMPORTANT_AUTO);
                    let focusability = env
                        .is_instance_of(view, "android/view/ViewGroup")
                        .unwrap_or(false)
                        .then(|| {
                            env.call_method(view, "getDescendantFocusability", "()I", &[])
                                .and_then(|v| v.i())
                                .ok()
                        })
                        .flatten();
                    let _ = env.exception_clear();
                    let Ok(view) = env.new_global_ref(view) else { continue };
                    confined.push(Confined { view, importance, focusability });
                }
            }
            // Written every time: a live accessibility update on a shut-out
            // overlay writes its importance again.
            for held in confined.iter() {
                write_reach(
                    env,
                    held.view.as_obj(),
                    crate::a11y_policy::IMPORTANT_NO_HIDE_DESCENDANTS,
                    held.focusability.map(|_| crate::modal_confinement_policy::FOCUS_BLOCK_DESCENDANTS),
                );
            }
        });
        let _ = env.exception_clear();
    });
}

/// Set how far keyboard focus and accessibility reach into `view`.
fn write_reach(env: &mut JNIEnv, view: &JObject, importance: i32, focusability: Option<i32>) {
    let _ = env.call_method(view, "setImportantForAccessibility", "(I)V", &[JValue::Int(importance)]);
    if let Some(focusability) = focusability {
        let _ = env.call_method(view, "setDescendantFocusability", "(I)V", &[JValue::Int(focusability)]);
    }
    let _ = env.exception_clear();
}

/// `PortalOps::update_portal_target`: place the portal again. The variant and
/// an anchor's target element stay the ones it was created with.
pub(crate) fn update_target(b: &mut AndroidBackend, node: &GlobalRef, target: PortalTarget) {
    let key = AndroidBackend::node_key_of(node);
    let Some(instance) = b.portal_instances.get_mut(&key) else { return };
    let rules = match (&mut instance.host, target) {
        (PortalHost::ViewOverlay { placement, .. }, PortalTarget::Viewport(next)) => {
            *placement = next;
            let base = runtime_shared::primitives::portal::viewport_container_rules(next);
            Some(match b.live.portal_styles.get(&key) {
                Some(style) => base.merge(style),
                None => base,
            })
        }
        (PortalHost::Anchored { state, .. }, PortalTarget::Anchor { side, align, offset, collision_insets, .. }) => {
            let intent = (side, align, offset, collision_insets);
            if state.intent.get() != intent {
                state.intent.set(intent);
                *state.tracker.borrow_mut() =
                    AnchorTracker::new(side, align, offset).with_collision_insets(collision_insets);
            }
            None
        }
        _ => None,
    };
    let layout = b.layout_for_view(node);
    if let Some(rules) = rules {
        b.layout.set_author_style(layout, &rules);
    }
    b.layout.mark_dirty(layout);
    crate::imp::scheduler::schedule_layout_pass_retry(0);
}

/// `PortalOps::set_portal_on_back`: `RustModalOverlay` sends
/// `KEYCODE_BACK` here and leaves `KEYCODE_ESCAPE` on `on_dismiss`. A
/// portal without an `on_dismiss` is no `RustModalOverlay` and hears no key.
pub(crate) fn set_on_back(b: &mut AndroidBackend, node: &GlobalRef, on_back: Rc<dyn Fn()>) {
    let key = AndroidBackend::node_key_of(node);
    let Some(instance) = b.portal_instances.get(&key) else { return };
    if instance.dismiss_cb_ptr == 0 {
        return;
    }
    // SAFETY: the box `create_portal` leaked, never freed.
    let cb = unsafe { &*(instance.dismiss_cb_ptr as *const OverlayDismissCallback) };
    if cb.inner.borrow().is_none() {
        log::warn!("a portal's on_back needs an on_dismiss on Android; the system Back passes the portal by");
    }
    *cb.back.borrow_mut() = Some(on_back);
}

/// `PortalOps::update_portal_trap_focus`.
pub(crate) fn update_trap_focus(b: &mut AndroidBackend, node: &GlobalRef, trap: bool) {
    let key = AndroidBackend::node_key_of(node);
    let Some(instance) = b.portal_instances.get_mut(&key) else { return };
    instance.modal = trap;
    // An overlay still waiting for its reveal takes focus there.
    let shown = !instance.hidden && !b.pending_reveal.iter().any(|o| AndroidBackend::node_key_of(o) == key);
    with_env(|env| {
        set_focus_trap(env, node.as_obj(), trap);
        if env.is_instance_of(node.as_obj(), "io/idealyst/runtime/RustModalOverlay").unwrap_or(false) {
            let _ = env.call_method(node, "setModal", "(Z)V", &[JValue::Bool(trap as u8)]);
        }
        let holds = env.call_method(node, "hasFocus", "()Z", &[]).and_then(|v| v.z()).unwrap_or(false);
        if trap && shown && !holds {
            let _ = env.call_method(node, "requestFocus", "()Z", &[]);
        }
        let _ = env.exception_clear();
    });
    sync_confinement(b);
}

// ---------------------------------------------------------------------------
// release — common path for both portal kinds
// ---------------------------------------------------------------------------

/// `PortalOps::set_portal_hidden`: a portal whose screen is behind the one
/// shown is neither drawn nor touched, and stays mounted. `INVISIBLE`, as
/// the first reveal uses: the overlay stays in the layout pass (so it
/// re-shows already placed), paints nothing, and `ViewGroup` dispatches no
/// touch to a child that is not `VISIBLE`, so a click-away catcher on the
/// hidden screen can't take the front screen's taps.
///
/// An overlay still waiting for its first reveal is only marked: making it
/// `VISIBLE` here would paint its one unlaid-out frame at 0,0, and the
/// reveal reads the mark.
pub(crate) fn set_hidden(b: &mut AndroidBackend, node: &GlobalRef, hidden: bool) {
    let key = AndroidBackend::node_key_of(node);
    let Some(instance) = b.portal_instances.get_mut(&key) else {
        return;
    };
    instance.hidden = hidden;
    sync_confinement(b);
    let awaiting_reveal = b.pending_reveal.iter().any(|o| AndroidBackend::node_key_of(o) == key);
    if awaiting_reveal {
        return;
    }
    const VISIBLE: i32 = 0; // View.VISIBLE
    const INVISIBLE: i32 = 4; // View.INVISIBLE
    with_env(|env| {
        let _ = env.call_method(
            node,
            "setVisibility",
            "(I)V",
            &[JValue::Int(if hidden { INVISIBLE } else { VISIBLE })],
        );
        let _ = env.exception_clear();
    });
}

pub(crate) fn release(b: &mut AndroidBackend, node: &GlobalRef) {
    let key = AndroidBackend::node_key_of(node);
    let Some(instance) = b.portal_instances.remove(&key) else {
        return;
    };

    // Step 1: blank the user closure so any in-flight dismiss event
    // (a back key already queued for the overlay) becomes a no-op for
    // user code. Without this the framework-driven teardown would
    // re-fire on_dismiss, flipping the open-state signal that's
    // already off, which is harmless but noisy.
    unsafe {
        if instance.dismiss_cb_ptr != 0 {
            let cb = &*(instance.dismiss_cb_ptr as *const OverlayDismissCallback);
            *cb.inner.borrow_mut() = None;
            *cb.back.borrow_mut() = None;
        }
    }

    // Step 2: tear down the host — both kinds are an overlay on the decor view:
    // remove it (so it stops painting + receiving input) and drop its
    // Taffy node + view-table entry so the next layout pass doesn't lay
    // out a detached subtree. Dropping an anchored instance also drops its
    // `RafLoop`, cancelling the per-frame tracker.
    let overlay = match &instance.host {
        PortalHost::ViewOverlay { overlay, .. } | PortalHost::Anchored { overlay, .. } => overlay.clone(),
    };
    with_env(|env| {
        let parent = env
            .call_method(overlay.as_obj(), "getParent", "()Landroid/view/ViewParent;", &[])
            .and_then(|v| v.l())
            .ok()
            .filter(|p| !p.is_null());
        if let Some(parent) = parent {
            let _ = env.call_method(
                &parent,
                "removeView",
                "(Landroid/view/View;)V",
                &[JValue::Object(&overlay.as_obj())],
            );
        }
        let _ = env.exception_clear();
    });
    // Before any focus restore: a shut-out view refuses `requestFocus`.
    sync_confinement(b);
    let layout_node = b.layout_for_view(&overlay);
    // The content realize inserted into the overlay is registered like any
    // other subtree. Queue it before `remove_node` orphans it, or every
    // open/close of a Modal would keep the whole card's views alive.
    let content = b.layout.logical_children_of(layout_node);
    b.released_subtrees.extend(content);
    crate::imp::scheduler::schedule_layout_pass_retry(0);
    b.layout.remove_node(layout_node);
    b.view_to_layout.remove(&AndroidBackend::node_key_of(&overlay));
    drop(instance.host);

    // Step 3: deliberately leak `instance.dismiss_cb_ptr` — Android
    // can dispatch a queued dismiss event after we've returned (a
    // back-key already in flight), and the
    // trampoline would dereference a freed pointer. Same posture as
    // `StateCallback`: leak rather than risk UAF.
}

// ---------------------------------------------------------------------------
// view::insert support
// ---------------------------------------------------------------------------

/// True if `node` is a registered portal's content holder. Used by
/// `view::insert` to skip the `addView` call — portal content holders
/// are already parented (the view overlay was added to the decor view),
/// and realize's
/// parent-side insert would throw
/// `IllegalStateException("specified child already has a parent")`.
pub(crate) fn is_portal_node(b: &AndroidBackend, node: &GlobalRef) -> bool {
    let key = AndroidBackend::node_key_of(node);
    b.portal_instances.contains_key(&key)
}
