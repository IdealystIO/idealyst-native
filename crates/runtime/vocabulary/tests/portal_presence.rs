//! Handler-level tests for the `portal` (+ overlay compositions) and
//! `presence` primitives — driven through the `host-mock` recording host
//! (the caps surface implemented natively), plus the manually pumped [`host_mock::pump`]
//! scheduler so the presence timing windows (pre-paint snap →
//! next-frame rest; exit animation → deferred detach-and-drop) are
//! observable instead of collapsing synchronously.
//!
//! Backend call streams are pinned separately by `scene-parity`'s
//! `full_portal_*` / `full_presence_*` goldens;
//! these tests pin vocabulary-local behavior in isolation.

use std::cell::Cell;
use std::rc::Rc;

// `pump_frames` aliased to the pre-host-mock suite's name `pump_frame`
// so the call sites' vocabulary is unchanged.
use host_mock::pump::{install_scheduler, pump_frames as pump_frame, pump_timers};
use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
use runtime_shared::primitives::presence::PresenceAnim;
use runtime_shared::Easing;
use runtime_scene::{dyn_keyed, realize};
use runtime_vocabulary::builders::{overlay, portal, presence, text, view};
use runtime_vocabulary::prims::ScreenNav;
use runtime_world::{effect, provide, signal};

fn harness() -> host_mock::Harness {
    install_scheduler(); // first call wins; later calls no-op
    let h = host_mock::Harness::new();
    // Spliced mode: a presence hole's child splices directly into the
    // placeholder, so assertions read naturally (the historical Mini's
    // `supports_child_splice() = true`).
    h.shared.splice.set(true);
    // The historical Mini logged bare `apply_style n{node}` (no field
    // digest) — keep the suite's expected lines byte-stable.
    h.set_style_line(|n, _| format!("apply_style n{n}"));
    h
}

/// The `ScreenNav` a navigator gives its `/home` screen, with `active` as
/// the navigator's active path: the screen is on show while it reads
/// `/home`.
fn home_screen(active: runtime_world::Signal<String>) -> ScreenNav {
    ScreenNav::new(
        signal("home").read_only(),
        "home",
        signal(Default::default()).read_only(),
        "/home".to_string(),
        active.read_only(),
        None,
    )
}

/// Register a probe effect in the CURRENT build scope whose cleanup
/// bumps `drops` — makes subtree teardown observable.
fn drop_probe(drops: &Rc<Cell<usize>>) {
    let drops = drops.clone();
    effect(move || {
        let drops = drops.clone();
        move || drops.set(drops.get() + 1)
    });
}

fn fade(ms: u32) -> PresenceAnim {
    PresenceAnim::fade(ms, Easing::Linear)
}

// ===========================================================================
// Portal
// ===========================================================================

#[test]
fn portal_mounts_children_and_releases_on_swap_out() {
    let h = harness();
    let open = h.world.enter(|| signal(true));
    let _root = h.mount(
        view()
            .child(dyn_keyed(
                move || open.get(),
                |&on| {
                    if on {
                        portal(PortalTarget::Viewport(ViewportPlacement::Center))
                            .child(text().content("inside"))
                            .build()
                    } else {
                        text().content("closed").build()
                    }
                },
            ))
            .build(),
    );
    assert_eq!(
        h.take_log(),
        [
            "create n0 view",
            "create n1 portal",
            "create n2 text \"inside\"",
            "insert n1 <- n2",
            "insert_at n0 <- n1 @ 0",
        ]
    );

    open.set(false);
    h.flush();
    let log = h.take_log();
    // Spliced dispose order: node out first, then the subtree's
    // teardown (which fires release_portal), then the replacement.
    //
    // `release_subtree` trails the portal's own teardown because the
    // region genuinely IS discarding this subtree — the generic signal
    // fires for every discarded node, and the portal's specialised
    // `release_portal` is what actually frees it. The second call is a
    // no-op by then: `release_portal` has already dropped the container
    // and its descendants from the host's registries, so the generic
    // walk finds nothing left to free (and `backend-ios` skips a live
    // portal container outright, which is what makes the ORDER safe
    // either way).
    assert_eq!(
        log,
        [
            "remove_child n0 -x n1",
            "release_portal n1",
            "release_subtree n1",
            "create n3 text \"closed\"",
            "insert_at n0 <- n3 @ 0",
        ]
    );
}

#[test]
fn portal_visibility_tracks_screen_nav_active_route() {
    let h = harness();
    let active = h.world.enter(|| signal("/home".to_string()));
    let _root = h.world.enter(|| {
        // What a navigator's mount_screen will do: provide the screen's
        // nav context so portals inside the screen can follow the
        // active route.
        provide(home_screen(active));
        realize(
            &h.backend,
            &h.registry,
            portal(PortalTarget::Viewport(ViewportPlacement::Center))
                .child(text().content("modal"))
                .build(),
        )
    });
    let log = h.take_log();
    assert!(
        log.contains(&"set_portal_hidden n0 false".to_string()),
        "mount applies the initial visibility: {log:?}"
    );

    active.set("/settings".to_string());
    h.flush();
    assert_eq!(h.take_log(), ["set_portal_hidden n0 true"]);

    active.set("/home".to_string());
    h.flush();
    assert_eq!(h.take_log(), ["set_portal_hidden n0 false"]);
}

/// The Escape stack (`escape_dismiss`) the key paths without their own
/// Escape handling use: a portal with an `on_dismiss` joins it while
/// mounted, a portal hidden because its screen is not the active route is
/// passed over, and a portal without `on_dismiss` is never on it.
#[test]
fn escape_stack_skips_hidden_portals_and_drops_released_ones() {
    use runtime_vocabulary::escape_dismiss::{dismiss_topmost, has_dismissable};
    let h = harness();
    let (active, open) = h.world.enter(|| (signal("/home".to_string()), signal(true)));
    let base_dismissed = Rc::new(Cell::new(0usize));
    let screen_dismissed = Rc::new(Cell::new(0usize));
    let (b, sd) = (base_dismissed.clone(), screen_dismissed.clone());
    let _root = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(
                    portal(PortalTarget::Viewport(ViewportPlacement::Center))
                        .on_dismiss(move || b.set(b.get() + 1))
                        .child(text().content("base"))
                        .build(),
                )
                .child(portal(PortalTarget::Viewport(ViewportPlacement::Center)).child(text().content("no dismiss")).build())
                .child(dyn_keyed(
                    move || open.get(),
                    move |&on| {
                        if !on {
                            return text().content("closed").build();
                        }
                        // A screen's portal: hidden while "home" is not active.
                        provide(home_screen(active));
                        let sd = sd.clone();
                        portal(PortalTarget::Viewport(ViewportPlacement::Center))
                            .on_dismiss(move || sd.set(sd.get() + 1))
                            .child(text().content("screen"))
                            .build()
                    },
                ))
                .build(),
        )
    });
    assert!(dismiss_topmost());
    assert_eq!((base_dismissed.get(), screen_dismissed.get()), (0, 1), "the topmost shown portal");

    active.set("/settings".to_string());
    h.flush();
    assert!(dismiss_topmost());
    assert_eq!((base_dismissed.get(), screen_dismissed.get()), (1, 1), "a hidden portal is passed over");

    active.set("/home".to_string());
    open.set(false);
    h.flush();
    assert!(dismiss_topmost());
    assert_eq!((base_dismissed.get(), screen_dismissed.get()), (2, 1), "a released portal leaves the stack");

    drop(_root);
    h.flush();
    assert!(!has_dismissable(), "nothing left once every portal is gone");
    assert!(!dismiss_topmost());
}

/// LumiTask #363: a backend's own Escape stack (web's window `keydown`
/// over `EscapeStack`) holds portals in mount order, so a dialog left
/// open on a screen that went behind can still be its topmost. Its
/// `on_dismiss` must not close that hidden dialog: the Escape belongs to
/// the topmost SHOWN portal, as on the shared stack.
#[test]
fn regression_a_backend_escape_on_a_hidden_portal_reaches_the_shown_one() {
    let h = harness();
    let active = h.world.enter(|| signal("/home".to_string()));
    let base_dismissed = Rc::new(Cell::new(0usize));
    let screen_dismissed = Rc::new(Cell::new(0usize));
    let (b, sd) = (base_dismissed.clone(), screen_dismissed.clone());
    let _root = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(
                    portal(PortalTarget::Viewport(ViewportPlacement::Center))
                        .on_dismiss(move || b.set(b.get() + 1))
                        .child(text().content("base"))
                        .build(),
                )
                .child(dyn_keyed(
                    || (),
                    move |_| {
                        // Provided inside the region's scope: only this
                        // portal belongs to the "home" screen.
                        provide(home_screen(active));
                        let sd = sd.clone();
                        portal(PortalTarget::Viewport(ViewportPlacement::Center))
                            .on_dismiss(move || sd.set(sd.get() + 1))
                            .child(text().content("screen"))
                            .build()
                    },
                ))
                .build(),
        )
    });
    // What the backend was handed, in mount order: its own stack's topmost
    // is the screen's portal.
    let backend_topmost = h.shared.portal_dismissals.borrow().last().cloned().flatten().expect("dismissable");

    active.set("/settings".to_string());
    h.flush();
    backend_topmost();
    assert_eq!(
        (base_dismissed.get(), screen_dismissed.get()),
        (1, 0),
        "the hidden portal hands the Escape to the shown one"
    );

    active.set("/home".to_string());
    h.flush();
    backend_topmost();
    assert_eq!((base_dismissed.get(), screen_dismissed.get()), (1, 1), "shown again: its own Escape");
}

/// A portal mounted AFTER the scope that provided `ScreenNav` has been
/// torn down must not abort the app.
///
/// The reported crash: `provide`/`inject` was an unowned world-level
/// map, so a navigator's `ScreenNav` — carrying `active_route`, a `Copy`
/// handle owned by the NAVIGATOR's scope — outlived the navigator. An
/// auth gate or route swap drops the navigator, freeing the slot; the
/// next portal to mount (an anchored menu in a persistent shell) injects
/// the surviving entry and `effect` runs its body immediately, so
/// `active_route.get()` hits a freed slot and aborts with
/// `stale-signal-handle` during that portal's own mount.
///
/// Both halves are pinned here: the entry must be retracted with its
/// scope, and a portal must survive being handed a dead one anyway.
#[test]
fn regression_portal_mounts_after_screen_nav_scope_is_torn_down() {
    let h = harness();

    // A navigator scope: owns `active_route` and publishes it.
    let (active, nav_scope) = h.world.enter(|| {
        runtime_world::collect_owned(|| {
            let active = signal("/home".to_string());
            provide(home_screen(active));
            active
        })
    });

    // The gate fires: the navigator is destroyed, freeing `active_route`.
    drop(nav_scope);
    assert!(!active.read_only().is_alive(), "the navigator's scope freed the route signal");

    // The shell (which outlived the navigator) now mounts a portal. This
    // is the ~200ms-after-login crash.
    let _root = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            portal(PortalTarget::Viewport(ViewportPlacement::Center))
                .child(text().content("menu"))
                .build(),
        )
    });

    // It mounted, and it installed no visibility effect — with no live
    // screen to track there is nothing to hide against.
    let log = h.take_log();
    assert!(
        !log.iter().any(|l| l.starts_with("set_portal_hidden")),
        "no visibility effect without a live ScreenNav: {log:?}"
    );
    assert!(log.iter().any(|l| l.ends_with("portal")), "the portal still mounts: {log:?}");
}

#[test]
fn overlay_composition_backdrop_first_then_content_wrapper() {
    let h = harness();
    let dismissed = Rc::new(Cell::new(0usize));
    let dismissed_c = dismissed.clone();
    let _root = h.mount(
        overlay()
            .on_dismiss(move || dismissed_c.set(dismissed_c.get() + 1))
            .child(text().content("body"))
            .build(),
    );
    // The backdrop's own full-screen portal mounts FIRST (paints behind):
    // its pressable fills it, carrying the secondary-press layer of a
    // wired `Dismiss` backdrop. Then the content's portal, whose wrapper
    // view hosts the caller's children. Every portal root is styled
    // `pointer-events: none`, the pressable and the wrapper `auto`. Two
    // portals are a fragment, which at a mount root nests under an anchor.
    assert_eq!(
        h.take_log(),
        [
            "create n0 anchor",
            "create n1 portal",
            "create n2 pressable",
            "create n3 view",
            "apply_style n3",
            "insert n2 <- n3",
            "apply_style n2",
            "insert n1 <- n2",
            "apply_style n1",
            "insert n0 <- n1",
            "create n4 portal",
            "create n5 view",
            "create n6 text \"body\"",
            "insert n5 <- n6",
            "apply_style n5",
            "insert n4 <- n5",
            "apply_style n4",
            "insert n0 <- n4",
        ]
    );
    let _ = dismissed;
}

// ===========================================================================
// Presence
// ===========================================================================

#[test]
fn presence_placeholder_is_bare_and_in_flow() {
    // The placeholder mounts through create_presence_placeholder with NO
    // style (and, for an empty a11y bag, no a11y write) from the handler,
    // in its siblings' order. It is layout-transparent (an anchor by
    // default — geometry pinned by `tests/presence_layout.rs`); forcing
    // `absolute; inset: 0` here is the bug that collapsed stacked toasts.
    let h = harness();
    let _root = h.mount(
        view()
            .child(text().content("before"))
            .child(presence(|| text().content("toast").build()).present(false))
            .child(text().content("after"))
            .build(),
    );
    let log = h.take_log();
    assert_eq!(
        log,
        [
            "create n0 view",
            "create n1 text \"before\"",
            "insert n0 <- n1",
            "create n2 presence_placeholder",
            "insert n0 <- n2",
            "create n3 text \"after\"",
            "insert n0 <- n3",
        ]
    );
    assert!(
        !log.iter().any(|op| op.starts_with("apply_style n2")),
        "handler must not style the placeholder: {log:?}"
    );
}

#[test]
fn presence_applies_a_non_default_a11y_bag_to_the_placeholder() {
    // The default placeholder is an anchor (`Host::create_anchor` takes no
    // a11y bag), so the handler owns applying the author's bag — otherwise
    // making presence layout-transparent would silently drop it.
    let h = harness();
    h.record_all(); // a11y writes are verbose-tier ops
    let _root = h.mount(
        presence(|| text().content("toast").build())
            .present(false)
            .a11y(runtime_shared::accessibility::AccessibilityProps {
                label: Some("Notifications".into()),
                ..Default::default()
            })
            .build(),
    );
    assert_eq!(
        h.take_log(),
        ["create n0 presence_placeholder", "update_accessibility n0"]
    );
}

#[test]
fn presence_enter_snaps_pre_paint_then_animates_to_rest() {
    let h = harness();
    let open = h.world.enter(|| signal(false));
    let _root = h.mount(
        presence(|| text().content("card").build())
            .present(open)
            .enter(fade(200))
            .build(),
    );
    assert_eq!(h.take_log(), ["create n0 presence_placeholder"]);

    open.set(true);
    h.flush();
    // Child mounts, snaps to the enter state with NO transition (the
    // pre-paint snap), and nothing else until the next frame.
    assert_eq!(
        h.take_log(),
        [
            "create n1 text \"card\"",
            "insert_at n0 <- n1 @ 0",
            "apply_presence n1 op=Some(0.0) ty=None snap",
        ]
    );

    pump_frame();
    // One frame later: animate to rest with the enter transition.
    assert_eq!(h.take_log(), ["apply_presence n1 rest 200ms"]);
}

#[test]
fn presence_exit_retires_animates_then_detaches_and_drops() {
    let h = harness();
    let open = h.world.enter(|| signal(true));
    let drops = Rc::new(Cell::new(0usize));
    let drops_c = drops.clone();
    let _root = h.mount(
        presence(move || {
            drop_probe(&drops_c);
            text().content("card").build()
        })
        .present(open)
        .exit(fade(150))
        .build(),
    );
    h.take_log();

    open.set(false);
    h.flush();
    // The exit transform applies with the node STILL ATTACHED (no
    // remove_child yet) and the child scope STILL ALIVE — the retire
    // hook holds the subtree open for the animation window.
    assert_eq!(h.take_log(), ["apply_presence n1 op=Some(0.0) ty=None 150ms"]);
    assert_eq!(drops.get(), 0, "child scope must stay alive during exit");

    pump_timers();
    // Timer fires: detach FIRST, then the scope drops (the spliced
    // dispose rule, now the retire hook's responsibility), then the host
    // is told the nodes are discarded.
    assert_eq!(h.take_log(), ["remove_child n0 -x n1", "release_subtree n1"]);
    assert_eq!(drops.get(), 1, "child scope drops after the exit window");
}

/// A presence that animated its child out detached it and dropped its
/// scope but never told the host the nodes were discarded, so a host
/// that keeps state per node (iOS: a retained view and a layout node;
/// web: listeners pinning the element) kept every closed dialog forever.
#[test]
fn regression_a_presence_releases_what_it_animated_out() {
    let h = harness();
    let open = h.world.enter(|| signal(true));
    let _root = h.mount(
        presence(move || portal(PortalTarget::Viewport(ViewportPlacement::Center)).child(text().content("card")).build())
            .present(open)
            .exit(fade(150))
            .build(),
    );
    open.set(false);
    h.flush();
    pump_timers();
    h.flush();
    assert!(h.take_log().iter().any(|l| l.starts_with("release_subtree")), "the exited subtree is released");
    assert_eq!(h.live_roots().len(), 1, "only the mount's own root is left: {:?}", h.live_roots());
}

#[test]
fn presence_without_exit_unmounts_immediately() {
    let h = harness();
    let open = h.world.enter(|| signal(true));
    let drops = Rc::new(Cell::new(0usize));
    let drops_c = drops.clone();
    let _root = h.mount(
        presence(move || {
            drop_probe(&drops_c);
            text().content("card").build()
        })
        .present(open)
        .build(),
    );
    h.take_log();

    open.set(false);
    h.flush();
    assert_eq!(h.take_log(), ["remove_child n0 -x n1", "release_subtree n1"]);
    assert_eq!(drops.get(), 1, "no exit animation: teardown is immediate");
}

#[test]
fn presence_quick_exit_cancels_pending_enter() {
    // Show then hide BEFORE the enter's animation frame fires: the
    // pending rest-apply must be cancelled (the child must not animate
    // toward rest while exiting).
    let h = harness();
    let open = h.world.enter(|| signal(false));
    let _root = h.mount(
        presence(|| text().content("card").build())
            .present(open)
            .enter(fade(200))
            .exit(fade(150))
            .build(),
    );
    h.take_log();

    open.set(true);
    h.flush();
    h.take_log(); // mount + snap

    open.set(false);
    h.flush();
    assert_eq!(h.take_log(), ["apply_presence n1 op=Some(0.0) ty=None 150ms"]);

    pump_frame();
    assert_eq!(
        h.take_log(),
        Vec::<String>::new(),
        "cancelled enter frame must not re-apply rest over the exit state"
    );
    pump_timers();
    assert_eq!(h.take_log(), ["remove_child n0 -x n1", "release_subtree n1"]);
}

#[test]
fn presence_re_present_mid_exit_builds_fresh_while_old_finishes() {
    // The retire-hook model's documented semantic: flipping back true
    // during an exit builds a FRESH child (enter applies) while the
    // retired one finishes its exit on its own timer. The exit timer is
    // deliberately NOT cancelled — cancelling would drop the retired
    // scope without detaching its nodes (a permanent ghost view).
    let h = harness();
    let open = h.world.enter(|| signal(true));
    let _root = h.mount(
        presence(|| text().content("card").build())
            .present(open)
            .enter(fade(200))
            .exit(fade(150))
            .build(),
    );
    h.take_log();

    open.set(false);
    h.flush();
    assert_eq!(h.take_log(), ["apply_presence n1 op=Some(0.0) ty=None 150ms"]);

    open.set(true);
    h.flush();
    // Fresh child n2 mounts (with its enter snap) while n1 is still
    // attached and fading.
    assert_eq!(
        h.take_log(),
        [
            "create n2 text \"card\"",
            "insert_at n0 <- n2 @ 0",
            "apply_presence n2 op=Some(0.0) ty=None snap",
        ]
    );

    pump_timers();
    // The old child's exit completes: only n1 is detached and released;
    // n2 stays.
    assert_eq!(h.take_log(), ["remove_child n0 -x n1", "release_subtree n1"]);

    pump_frame();
    assert_eq!(h.take_log(), ["apply_presence n2 rest 200ms"]);
}

/// Regression (CrewForge): open a menu with a submenu, then press Escape
/// twice a few ms apart. The first closed the flyout; the flyout stayed
/// mounted for its fade (an exit hold), still on top of the backend's
/// Escape stack, so the second Escape called the fading flyout's
/// `on_dismiss` (a no-op by then) and the menu under it stayed open. A
/// leaving portal hands Escape on to the live one beneath, on the
/// backend's stack and on the shared registry alike.
#[test]
fn regression_escape_passes_over_a_portal_held_for_its_exit() {
    use runtime_vocabulary::escape_dismiss::dismiss_topmost;
    let h = harness();
    let flyout_open = h.world.enter(|| signal(true));
    let menu_dismissed = Rc::new(Cell::new(0usize));
    let flyout_dismissed = Rc::new(Cell::new(0usize));
    let (md, fd) = (menu_dismissed.clone(), flyout_dismissed.clone());
    let _root = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            portal(PortalTarget::Viewport(ViewportPlacement::Center))
                .on_dismiss(move || md.set(md.get() + 1))
                .child(text().content("menu"))
                .child(dyn_keyed(
                    move || flyout_open.get(),
                    move |&on| {
                        if !on {
                            return text().content("no flyout").build();
                        }
                        // The flyout's fade-out, as `pop_in` asks for it.
                        runtime_scene::hold_on_exit(150, || {});
                        let fd = fd.clone();
                        portal(PortalTarget::Viewport(ViewportPlacement::Center))
                            .on_dismiss(move || {
                                fd.set(fd.get() + 1);
                                flyout_open.set(false);
                            })
                            .child(text().content("flyout"))
                            .build()
                    },
                ))
                .build(),
        )
    });
    h.flush();
    // The backend's stack: what it was handed, in mount order. The
    // flyout's is its topmost until the flyout is actually released.
    let backend_escape = || {
        let top = h.shared.portal_dismissals.borrow().iter().rev().flatten().next().cloned();
        top.expect("a dismissable portal")()
    };

    backend_escape(); // first Escape: the flyout closes, and starts fading
    h.flush();
    assert_eq!((flyout_dismissed.get(), menu_dismissed.get()), (1, 0));

    backend_escape(); // second Escape, mid-fade: still the backend's topmost
    h.flush();
    assert_eq!(
        (flyout_dismissed.get(), menu_dismissed.get()),
        (1, 1),
        "the second Escape closes the menu beneath the fading flyout"
    );

    assert!(dismiss_topmost(), "the registry's topmost live portal is the menu");
    assert_eq!(menu_dismissed.get(), 2, "the registry passes over the leaving flyout too");
    pump_timers(); // the fade ends; the flyout is released
    h.flush();
}

/// CrewForge (web): `Create` in a dialog navigated, and the push disposed
/// the screen whose state the dialog's `Select` label read, while the
/// dialog's exit animation still held its content. The robot's label
/// search then read that label through the freed signal and panicked the
/// app. A presence that tears down finishes its exits at once, so nothing
/// exiting outlives the scope that owned it.
#[test]
fn regression_a_presence_torn_down_mid_exit_drops_its_exiting_content() {
    use runtime_vocabulary::robot::{Query, Robot};
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let (screen_on, open) = h.world.enter(|| (signal(true), signal(true)));
    let drops = Rc::new(Cell::new(0usize));
    let drops_c = drops.clone();
    let _root = h.mount(
        view()
            .child(dyn_keyed(
                move || screen_on.get(),
                move |&on| {
                    if !on {
                        // Registers nothing, so no new entry reuses a freed
                        // slot the exiting content still names as its parent.
                        return runtime_scene::fragment(Vec::new());
                    }
                    // The screen's own state, read by the dialog's label.
                    let value = signal("Estimate".to_string());
                    let drops_c = drops_c.clone();
                    // A dialog: the presence holds a portal, as `Modal` does.
                    presence(move || {
                        drop_probe(&drops_c);
                        portal(PortalTarget::Viewport(ViewportPlacement::Center))
                            .child(text().content(move || value.get()))
                            .build()
                    })
                    .present(open)
                    .exit(fade(150))
                    .build()
                },
            ))
            .build(),
    );
    assert_eq!(robot.find_all(Query::label("Estimate")).len(), 1);

    open.set(false);
    h.flush();
    assert_eq!(drops.get(), 0, "the exit is playing");

    screen_on.set(false);
    h.flush();
    assert_eq!(drops.get(), 1, "the exiting content went with its screen");
    assert!(robot.find_all(Query::label("Estimate")).is_empty(), "and left the robot's registry");

    pump_timers();
    assert_eq!(drops.get(), 1, "the spent exit timer does nothing");
    robot.reset();
}
