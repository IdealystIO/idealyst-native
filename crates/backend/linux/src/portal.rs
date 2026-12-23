//! `PortalPrim` — render a subtree in a window-level overlay above
//! the app content (modals, sheets, dropdowns, tooltips) rather than in
//! the normal layout flow.
//!
//! ## GTK mechanism
//!
//! The framework root is the window's single child. On the first portal
//! we wrap that child in a `gtk::Overlay`: the root stays the overlay's
//! main child (still driven by its own `size_allocate` layout pass) and
//! each portal's container is added via `Overlay::add_overlay`, so it
//! paints on top and escapes the app's flex flow + clipping. Subsequent
//! portals reuse the same overlay. `Overlay` stacks its overlay children
//! in add order — matching the portal primitive's mount-order stacking.
//!
//! ## Container = a full-viewport flex box
//!
//! The portal container is an [`IdealystView`] sized to the whole overlay
//! (`hexpand`/`vexpand` + `halign`/`valign` Fill). Its own flex style
//! places the single content child, mapped from [`PortalTarget`]:
//! `Center`/`Top`/`Bottom`/`Left`/`Right` become justify/align pairs and
//! `FullScreen` a one-column grid that fills the viewport (see
//! [`placement_style`]). This is the same
//! "container flex positions the content" model the macOS viewport-portal
//! path uses. An author/composition style on the portal element overrides
//! this default via `apply_style`.
//!
//! Because the container is a Taffy orphan (`LinuxBackend::insert` skips a
//! portal node realize inserts into its declaration parent), it runs
//! its own detached layout pass: the container installs the SAME layout
//! callback the framework root uses, calling
//! [`super::LinuxBackend::layout_detached_root`] from its `size_allocate`.
//!
//! ## Dismissal / focus
//!
//! `on_dismiss` fires on Escape (the desktop platform-dismiss gesture) via
//! a key controller on the container. Backdrop-tap dismissal is
//! composition-level (a `pressable` backdrop child), per the portal
//! contract. `trap_focus` is best-effort: the container is made focusable
//! and grabs focus on map, but GTK modal-style focus confinement (a real
//! grab that blocks the app behind) would need a `gtk::Window`-hosted
//! popup — a documented gap for the v1 overlay path.
//!
//! ## `PortalTarget::Anchor`
//!
//! Anchored portals (tooltips/popovers/dropdowns) ARE element-tracked.
//! The container keeps a neutral top-left flex — it exists only to supply
//! the viewport coordinate space — and the content child's frame is
//! overridden every layout pass from
//! [`runtime_shared::primitives::portal::AnchoredPlacer`], the ONE placement
//! algorithm every backend shares (collision flip + viewport clamp + a
//! sticky side, so a content resize re-places without flipping sides). See [`AnchorSpec`] and
//! [`LinuxBackend::anchor_override`].
//!
//! The re-pin rides the existing frame beat rather than a per-portal
//! `raf_loop`: [`LinuxBackend::pump`] queue-allocates every live portal
//! container each tick, which re-runs
//! [`LinuxBackend::layout_detached_root`], which re-resolves the
//! placement. So a popover follows its trigger through scrolling and
//! resizing without any extra scheduler handle to own or leak.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use gtk4::glib;
use gtk4::prelude::*;

use runtime_shared::primitives::portal::{
    AnchoredPlacer, AnchorTarget, ElementAlign, ElementSide, PortalTarget, ViewportPlacement,
};
use runtime_shared::{AlignItems, FlexDirection, JustifyContent, Length, StyleRules, Tokenized};

use crate::{IdealystView, LinuxBackend};

/// Minimum gutter kept between an anchored overlay and every viewport
/// edge. Matches the value the other backends pass to
/// `resolve_anchored_placement`, so a popover pinned near a window edge
/// lands in the same place on GTK as it does on web / AppKit.
pub(crate) const ANCHOR_EDGE_GAP: f32 = runtime_shared::primitives::portal::ANCHOR_EDGE_GAP;

/// What an anchored portal needs to re-pin itself: the trigger it tracks
/// plus the author's placement intent. Recorded by `create_portal` and
/// consumed by `LinuxBackend::anchor_override` on every layout pass.
///
/// The intent lives in an [`AnchoredPlacer`], held for the portal's whole
/// life, because the placer remembers the side it settled on: every pass
/// re-places with the CURRENT content size, and a content resize (a menu's
/// header search filtering its rows) must re-place on the side the
/// overlay is already on rather than re-pick from the requested side — a
/// flipped-above menu that shrinks keeps its bottom on the trigger instead
/// of jumping below it. `Cell` because `anchor_override` runs under `&self`.
pub(crate) struct AnchorSpec {
    pub target: AnchorTarget,
    pub placer: std::cell::Cell<AnchoredPlacer>,
    /// What the placer was built from, to tell a changed intent from a
    /// re-sent one.
    pub intent: (ElementSide, ElementAlign, f32, runtime_shared::EdgeInsets),
}

impl AnchorSpec {
    pub(crate) fn new(
        target: AnchorTarget,
        side: ElementSide,
        align: ElementAlign,
        offset: f32,
        collision_insets: runtime_shared::EdgeInsets,
    ) -> Self {
        Self {
            target,
            intent: (side, align, offset, collision_insets),
            placer: std::cell::Cell::new(
                AnchoredPlacer::new(side, align, offset, ANCHOR_EDGE_GAP).with_collision_insets(collision_insets),
            ),
        }
    }
}

/// Base Taffy style for a portal container: a full-viewport column flex
/// box whose justify/align place the content child where web puts it — the
/// mapping shared by every native backend (Rule #7). Anchored and named
/// targets use the neutral top-left container (see the module doc).
pub(crate) fn placement_style(target: &PortalTarget) -> StyleRules {
    use runtime_shared::primitives::portal::{anchored_container_rules, viewport_container_rules};
    let full = || Some(Tokenized::Literal(Length::Percent(100.0)));
    let rules = match target {
        PortalTarget::Viewport(p) => viewport_container_rules(*p),
        PortalTarget::Anchor { .. } | PortalTarget::Named(_) => anchored_container_rules(),
    };
    StyleRules { width: full(), height: full(), ..rules }
}

/// Wire the container widget: fill the overlay, install the detached
/// layout pass, the Escape→dismiss controller, optional focus grab, and
/// schedule attachment into the window overlay.
pub(crate) fn configure(
    view: &IdealystView,
    node_id: u64,
    anchored: bool,
    backend: Weak<RefCell<LinuxBackend>>,
    host_window: gtk4::Window,
    on_dismiss: Option<Rc<dyn Fn()>>,
    trap_focus: Rc<std::cell::Cell<bool>>,
) {
    // Fill the overlay so the container's flex has the whole viewport to
    // place content in.
    view.set_hexpand(true);
    view.set_vexpand(true);
    view.set_halign(gtk4::Align::Fill);
    view.set_valign(gtk4::Align::Fill);

    // An ANCHORED container is a coordinate space, not a surface: it is
    // full-viewport only so the resolved placement has somewhere to live, and
    // the framework lowers it expecting a root that "only covers what it
    // renders". Filling the viewport without this made it swallow every click
    // outside the panel — the dismiss-catcher overlay beneath it never saw
    // them, so click-outside did nothing while Escape still worked.
    if anchored {
        view.set_input_transparent(true);
    }

    // Detached layout pass — same mechanism the framework root uses, but
    // scoped to this orphan subtree.
    {
        let backend = backend.clone();
        view.set_layout_callback(Rc::new(move |w, h| {
            let Some(b) = backend.upgrade() else { return };
            // Resolve the trigger rect FIRST, under an immutable borrow: it
            // reaches back through the author's handle into this same
            // `RefCell`, so doing it inside the mutable borrow below fails and
            // the handle falls back to the zero rect — which the placement
            // algorithm reads as a real 0x0 target at the window origin, and
            // every popover lands in the top-left corner.
            let trigger = match b.try_borrow() {
                Ok(bref) => bref.anchor_trigger_rect(node_id),
                Err(_) => None,
            };
            let Ok(mut bmut) = b.try_borrow_mut() else { return };
            bmut.layout_detached_root(node_id, w as f32, h as f32, trigger);
        }));
    }

    // Escape → platform dismiss.
    if let Some(dismiss) = on_dismiss {
        let key = gtk4::EventControllerKey::new();
        key.connect_key_pressed(move |_, keyval, _, _| {
            if keyval == gtk4::gdk::Key::Escape {
                (dismiss)();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        view.add_controller(key);
    }

    // Best-effort: focusable + grab on map. Full modal confinement is the
    // documented gap (needs a popup window host). The flag is read at each
    // map, so a live `trap_focus` holds for a portal shown again.
    if trap_focus.get() {
        view.set_focusable(true);
    }
    view.connect_map(move |v| {
        if trap_focus.get() {
            v.grab_focus();
        }
    });

    // Attach into the window overlay. Deferred to idle so it runs after
    // the mount finishes and `finish` has set the framework root as the
    // window's child (a portal in the INITIAL tree is created before
    // `finish`; a reactively-opened one after it — idle covers both).
    let view = view.clone();
    glib::idle_add_local_once(move || {
        attach_to_overlay(&host_window, &view);
    });
}

/// Ensure the window's child is a `gtk::Overlay` and add `view` as an
/// overlay child. Wraps the existing child on first use; reuses the
/// overlay thereafter.
fn attach_to_overlay(window: &gtk4::Window, view: &IdealystView) {
    // Already attached (idempotent against a double-idle).
    if view.parent().is_some() {
        return;
    }
    let overlay = ensure_overlay(window);
    let Some(overlay) = overlay else {
        return;
    };
    overlay.add_overlay(view);
    restack(&overlay);
}

/// The widget-data key holding a portal container's stacking value (its
/// style's `z_index`, written by `apply_style`).
const PORTAL_Z_KEY: &str = "idealyst-portal-z";

/// Record a portal container's stacking value and restack its overlay.
pub(crate) fn set_z(view: &gtk4::Widget, z: f32) {
    // SAFETY: the key is only ever read back as `f32` (`z_of`).
    unsafe { view.set_data(PORTAL_Z_KEY, z) };
    if let Some(overlay) = view.parent().and_then(|p| p.downcast::<gtk4::Overlay>().ok()) {
        restack(&overlay);
    }
}

fn z_of(view: &gtk4::Widget) -> f32 {
    // SAFETY: `PORTAL_Z_KEY` only ever holds an `f32` (`set_z`).
    unsafe { view.data::<f32>(PORTAL_Z_KEY).map_or(0.0, |z| *z.as_ptr()) }
}

/// Order the overlay's portal containers by their `z_index`, ties in the
/// order they were added (mount order): the shared
/// `runtime_shared::style::z_paint_order` rule, which keeps a
/// `PortalLayer::Topmost` container above the normal ones added after it.
/// `Overlay` paints (and picks) its overlay children in child order, the
/// last on top; the main child stays first.
fn restack(overlay: &gtk4::Overlay) {
    let main = overlay.child();
    let mut portals = Vec::new();
    let mut next = overlay.first_child();
    while let Some(w) = next {
        next = w.next_sibling();
        if Some(&w) != main.as_ref() {
            portals.push(w);
        }
    }
    let zs: Vec<f32> = portals.iter().map(z_of).collect();
    let order = runtime_shared::style::z_paint_order(&zs);
    if order.iter().enumerate().all(|(i, &j)| i == j) {
        return;
    }
    for i in order {
        portals[i].insert_before(overlay, None::<&gtk4::Widget>);
    }
}

/// Return the window's `gtk::Overlay`, wrapping the current child in one
/// if needed. Returns `None` only if the window has no child yet (no root
/// to overlay — shouldn't happen post-`finish`).
fn ensure_overlay(window: &gtk4::Window) -> Option<gtk4::Overlay> {
    let child = window.child()?;
    if let Ok(overlay) = child.clone().downcast::<gtk4::Overlay>() {
        return Some(overlay);
    }
    // Wrap: pull the root out, make it the overlay's main child, reinstall
    // the overlay as the window child. `set_child` re-parents the root.
    let overlay = gtk4::Overlay::new();
    window.set_child(Some(&overlay));
    overlay.set_child(Some(&child));
    Some(overlay)
}

/// Detach a portal container from its overlay (called on
/// `release_portal`). Best-effort: no-op if it isn't overlay-parented.
pub(crate) fn release(view: &IdealystView) {
    if let Some(parent) = view.parent() {
        if let Ok(overlay) = parent.downcast::<gtk4::Overlay>() {
            overlay.remove_overlay(view);
        }
    }
}

#[cfg(test)]
mod tests {
    //! Pure-logic tests — placement mapping needs no GTK context.
    use super::*;

    #[test]
    fn viewport_center_maps_to_center_center() {
        let s = placement_style(&PortalTarget::Viewport(ViewportPlacement::Center));
        assert_eq!(s.justify_content, Some(JustifyContent::Center));
        assert_eq!(s.align_items, Some(AlignItems::Center));
        // Full-viewport container.
        assert!(matches!(
            s.width.as_ref().map(|t| t.resolve()),
            Some(Length::Percent(p)) if p == 100.0
        ));
    }

    #[test]
    fn viewport_top_bottom_pin_main_axis() {
        let top = placement_style(&PortalTarget::Viewport(ViewportPlacement::Top));
        assert_eq!(top.justify_content, Some(JustifyContent::FlexStart));
        let bottom = placement_style(&PortalTarget::Viewport(ViewportPlacement::Bottom));
        assert_eq!(bottom.justify_content, Some(JustifyContent::FlexEnd));
    }

    /// `FullScreen` is a one-column grid, which stretches its content over
    /// the whole viewport (the shared `viewport_container_rules` contract).
    #[test]
    fn fullscreen_fills_both_axes() {
        let s = placement_style(&PortalTarget::Viewport(ViewportPlacement::FullScreen));
        assert_eq!(s.display, Some(runtime_shared::DisplayKind::Grid));
        assert_eq!(s.grid_template_columns, Some(vec![runtime_shared::TrackSize::Fr(1.0)]));
    }

    #[test]
    fn anchor_and_named_use_neutral_top_left() {
        // The anchored CONTAINER stays neutral on purpose: it exists only
        // to supply the viewport coordinate space, and the content child's
        // frame is overridden from the shared placement resolver (see the
        // module doc + `LinuxBackend::anchor_override`). A centering flex
        // here would fight that override. `Named` shares the match arm, so
        // it exercises the mapping without `AnchorableHandle` scaffolding.
        let s = placement_style(&PortalTarget::Named("slot"));
        assert_eq!(s.justify_content, Some(JustifyContent::FlexStart));
        assert_eq!(s.align_items, Some(AlignItems::FlexStart));
    }
}
