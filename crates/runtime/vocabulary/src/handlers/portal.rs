//! Render-elsewhere handler: `portal` (which also serves the `overlay` /
//! `anchored_overlay` compositions,
//! since those lower to a portal item at build time — see
//! [`crate::builders::overlay`]).
//!
//! Sequence: `create_portal` → children →
//! attach_style → ref-fill → ScreenNav visibility effect →
//! `release_portal` teardown guard.

use runtime_scene::{Element, MountCx, Registry};
use runtime_shared::accessibility::{default_role, PrimitiveKind};
use runtime_shared::primitives::portal::{AnchorTarget, PortalTarget, ViewportRect};
use runtime_world::{effect, inject, Value};

use crate::caps::{A11yOps, PortalOps};
use crate::prims::{PortalPrim, PrimCell, ScreenNav};
use crate::style_attach::{attach_style, on_teardown, StyleServices};
use super::initial_of;

/// The trigger may disappear before the portal finishes fading. Keep the
/// measurement on this mount so a reused target starts fresh on reopen.
/// The mount itself keeps the memory across target updates
/// ([`remembering_anchor`]); this one-shot form is what the tests drive.
#[cfg(test)]
fn mounted_anchor(source: AnchorTarget) -> AnchorTarget {
    remembering_anchor(source, Default::default())
}

/// The last usable rect of one mount's anchor.
type LastRect = std::rc::Rc<std::cell::Cell<Option<ViewportRect>>>;

/// `source` over a memory the caller owns: the last usable rect outlives the
/// trigger, and a live target keeps it across updates.
fn remembering_anchor(source: AnchorTarget, last: LastRect) -> AnchorTarget {
    AnchorTarget::from_fn(move || {
        let current = source.rect();
        // A caret can have zero width and still supply a usable height.
        if current.is_some_and(|r| r.width > 0.0 || r.height > 0.0) {
            last.set(current);
        }
        last.get().or(current)
    })
}

/// Mount a `portal`.
pub fn mount_portal<H>(cx: &mut MountCx<'_, H>, mut prim: PortalPrim, children: Vec<Element>) -> H::Node
where
    H: PortalOps + StyleServices + A11yOps,
{
    let backend = cx.backend().clone();
    // Inside a sandboxed tree that may not draw over the app
    // ([`crate::sandbox`]): the portal mounts hidden and empty, so a
    // plugin's dialog never covers the app (a fake sign-in sheet is the
    // case this stops).
    if crate::sandbox::current().is_some_and(|p| !p.overlays) {
        crate::sandbox::denied("an overlay (portal)");
        drop(children);
        let target = initial_of(&prim.target);
        let node = backend.borrow_mut().create_portal(target, None, false, &prim.a11y);
        backend.borrow_mut().set_portal_hidden(&node, true);
        let (backend_c, node_c) = (backend.clone(), node.clone());
        on_teardown(move || release(backend_c, node_c));
        return node;
    }
    // `on_dismiss` is held by native chrome (an Escape controller, a
    // backdrop tap target) that can outlive the portal's scope.
    let alive = crate::callback_guard::ScopeAlive::current();
    let dismiss = alive.wrap0_opt(prim.on_dismiss.clone());
    let back = alive.wrap0_opt(prim.on_back.take());
    // The shared Escape stack (`crate::escape_dismiss`): the key paths with
    // no Escape-to-dismiss of their own (the robot's dispatch, iOS's
    // hardware keyboard) close the topmost portal through it. Same guarded
    // callback the backend holds.
    let hidden = std::rc::Rc::new(std::cell::Cell::new(false));
    let escape = std::rc::Rc::new(
        dismiss.clone().map(|dismiss| crate::escape_dismiss::register_with_back(dismiss, back.clone(), hidden.clone())),
    );
    // A portal held mounted for an exit animation (a submenu's flyout
    // fading after the first Escape) is on its way out: Escape passes
    // over it. The registry skips it; the backend's own stack (web, macOS,
    // Android's Back) still calls this portal's callback while it is
    // their topmost, so that callback hands the Escape on to the live
    // portal beneath (and does the same while the portal is hidden). Without it, the second of two quick Escapes landed
    // on the fading flyout, did nothing, and left the menu open.
    let leaving = std::rc::Rc::new(std::cell::Cell::new(false));
    if escape.is_some() {
        // Weak: the region keeps this request until it next swaps, which
        // can be after the portal went some other way, and the teardown
        // below must be what takes the portal off the stack.
        let (escape, leaving) = (std::rc::Rc::downgrade(&escape), leaving.clone());
        runtime_scene::hold_on_exit(0, move || {
            leaving.set(true);
            if let Some(reg) = escape.upgrade() {
                if let Some(reg) = reg.as_ref() {
                    reg.leave();
                }
            }
        });
    }
    // A portal whose screen is behind is passed over the same way. Its
    // backend hides it (`set_portal_hidden`), but a backend's own stack
    // (web's window `keydown` over its `EscapeStack`) still has it on
    // top when it mounted last, and an Escape typed on the screen in
    // front would close a dialog nobody can see.
    //
    // An Escape already spent elsewhere stops here: a navigator's surface
    // closed on it, or a field used it, and this backend runs its own
    // portal step regardless (macOS does). See `escape_dismiss`.
    //
    // A portal mounted over this one takes the key first: the backend may
    // have handed it here only because this one holds focus (Android, a
    // menu over a modal).
    let id = escape.as_ref().as_ref().map(crate::escape_dismiss::Registration::id);
    let taken_above = move |system_back| id.is_some_and(|id| crate::escape_dismiss::act_above(id, system_back));
    let hidden_for_backend = hidden.clone();
    let passed_over = move || leaving.get() || hidden_for_backend.get();
    let dismiss_for_backend = dismiss.map(|dismiss| {
        let passed_over = passed_over.clone();
        std::rc::Rc::new(move || {
            if !crate::escape_dismiss::claim() || taken_above(false) {
                return;
            }
            if passed_over() {
                crate::escape_dismiss::dismiss_topmost();
            } else {
                dismiss();
            }
        }) as std::rc::Rc<dyn Fn()>
    });
    let back_for_backend = back.map(|back| {
        std::rc::Rc::new(move || {
            if taken_above(true) {
                return;
            }
            if passed_over() {
                crate::escape_dismiss::back_topmost();
            } else {
                back();
            }
        }) as std::rc::Rc<dyn Fn()>
    });
    let last_rect = LastRect::default();
    let wrap = move |mut target: PortalTarget| {
        if let PortalTarget::Anchor { target, .. } = &mut target {
            *target = remembering_anchor(target.clone(), last_rect.clone());
        }
        target
    };
    let target = wrap(initial_of(&prim.target));
    let trap_focus = initial_of(&prim.trap_focus);
    let live_a11y = prim.a11y.resolve();
    let mut node = backend.borrow_mut().create_portal(
        target,
        dismiss_for_backend,
        trap_focus,
        &prim.a11y,
    );
    if let Some(back) = back_for_backend {
        backend.borrow_mut().set_portal_on_back(&node, back);
    }
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::Portal), |_| {});
    if let Value::Dyn(target) = prim.target {
        // `PortalTarget` has no equality: every change after the mount's
        // is sent.
        let (backend, node) = (backend.clone(), node.clone());
        let mut first = true;
        let _target = effect(move || {
            let next = target();
            if !std::mem::take(&mut first) {
                let next = wrap(next);
                runtime_world::untrack(|| backend.borrow_mut().update_portal_target(&node, next));
            }
        });
    }
    if let Value::Dyn(trap) = prim.trap_focus {
        let (backend, node) = (backend.clone(), node.clone());
        super::bind_changes(trap, move |&on| backend.borrow_mut().update_portal_trap_focus(&node, on));
    }

    // The content is drawn on the window, not inside the element that
    // opened it: the robot must not clip it to that element's ancestors
    // (a flyout opening left of its menu read as zero-width on the menu's
    // edge) or scroll them to reach it.
    crate::robot::drawn_elsewhere(|| cx.realize_children_into(&mut node, children));

    if let Some(style) = prim.style {
        attach_style(&backend, &node, style);
    }

    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_portal_handle(&node);
        fill(handle);
    }

    // Hide this portal while its owning screen isn't on show, and show
    // it again on return. A portal escapes its screen's view
    // tree to mount on the window, so it isn't detached when the
    // navigator swaps screens; with a persistent mount policy the
    // screen's scope (and thus this portal) also stays alive. Without
    // this, an overlay (modal / popover / click-away catcher) opened on
    // one screen keeps floating over the next. `ScreenNav` is provided
    // by the nearest navigator's screen mount; absent (a portal outside
    // any navigator) there's nothing to track, so we skip.
    //
    // The `is_alive` probe is the consumer-side half of the stale-context
    // fix (`realize_screen`'s owned `ctx_scope` is the other). `ScreenNav`
    // arrives by `inject`, so its `active_route` is a `Copy` handle from a
    // scope this portal has no relationship with, and `effect` runs its
    // body immediately — a dead handle here aborts the app during this
    // portal's own mount rather than at some later read. Provider-side
    // ownership should mean we never see one; probing anyway costs a
    // bounds+generation check at mount and downgrades any residual
    // provider bug from "app dies" to "this portal doesn't hide when its
    // screen goes inactive".
    if let Some(nav) = inject::<ScreenNav>().filter(|n| n.active_route.is_alive()) {
        let backend_c = backend.clone();
        let node_c = node.clone();
        let hidden_c = hidden.clone();
        let _visibility = effect(move || {
            // Not `active_route != route`: kept screens of one route
            // (`/items/1`, `/items/2`) share the name, and a screen inside
            // a nested navigator is hidden when the screen around it is.
            let hidden = !nav.is_shown();
            hidden_c.set(hidden);
            if hidden {
                // Hiding does not take keyboard focus from a field inside
                // (a hidden HWND, a display:none input keep it), so keys
                // typed on the screen now in front would go into it.
                // Released before the hide: AppKit hands a hidden first
                // responder's focus to its next key view, which can be a
                // field on another screen. Not given back on return; the
                // user clicks into the field again, as after any blur.
                // Run outside the borrow (author blur handlers may borrow
                // the backend) and untracked (they may read signals, which
                // must not become this effect's dependencies).
                let release = backend_c.borrow().portal_focus_release(&node_c);
                if let Some(release) = release {
                    runtime_world::untrack(release);
                }
            }
            backend_c.borrow_mut().set_portal_hidden(&node_c, hidden);
        });
    }

    // `release_portal` when the surrounding subtree drops (host's
    // open-state signal flipped, parent rebuilds, owner teardown).
    // Release goes through the
    // try-borrow-else-microtask dance because this teardown can run
    // while the backend is already mutably borrowed (e.g. a virtualizer
    // release synchronously dropping row scopes that contain a portal —
    // the iOS "SIGABRT already-borrowed navigating away from a docs
    // page" crash).
    let backend_c = backend.clone();
    let node_c = node.clone();
    on_teardown(move || {
        drop(escape);
        release(backend_c, node_c)
    });

    node
}

/// `release_portal`, deferred to a microtask when the backend is already
/// borrowed.
fn release<H: PortalOps + 'static>(backend_c: std::rc::Rc<std::cell::RefCell<H>>, node_c: H::Node) {
    match backend_c.try_borrow_mut() {
        Ok(mut b) => b.release_portal(&node_c),
        Err(_) => {
            let backend2 = backend_c.clone();
            let node2 = node_c.clone();
            runtime_shared::schedule_microtask(move || {
                if let Ok(mut b) = backend2.try_borrow_mut() {
                    b.release_portal(&node2);
                }
            });
        }
    }
}

/// Register the portal handler (also serving the overlay compositions,
/// which lower to `PortalPrim`). Called by
/// [`register_builtins`](crate::handlers::register_builtins); available
/// separately for backends assembling a custom registry.
pub fn register_portal<H>(registry: &mut Registry<H>)
where
    H: PortalOps + StyleServices + A11yOps + 'static,
{
    registry.register::<PrimCell<PortalPrim>, _>(|cx, p, children| {
        mount_portal(cx, p.take(), children)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::primitives::portal::ViewportRect;

    #[test]
    fn regression_missing_anchor_keeps_caret_only_for_its_own_mount() {
        let caret = ViewportRect { x: 30.0, y: 50.0, width: 0.0, height: 16.0 };
        let rect = std::rc::Rc::new(std::cell::Cell::new(Some(caret)));
        let measure = rect.clone();
        let source = AnchorTarget::from_fn(move || measure.get());
        let exiting = mounted_anchor(source.clone());
        assert_eq!(exiting.rect(), Some(caret));
        rect.set(None);
        assert_eq!(exiting.rect(), Some(caret));
        assert_eq!(source.rect(), None);
        assert_eq!(mounted_anchor(source).rect(), None);
    }
}
