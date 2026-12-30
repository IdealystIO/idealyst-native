//! Screens a navigator keeps alive behind the one on show.
//!
//! A swap navigator keeps one screen per URL it has visited and a stack
//! keeps the screens under its top. Several kept screens can share a
//! route (`/items/1`, `/items/2`), so the route name cannot say which one
//! is in front. These tests pin down that `ScreenNav::is_shown` can, and
//! that what depends on it follows: a screen's `active_query`, its
//! portals, and its `on_key` shortcuts.
//!
//! The bug they guard (LumiTask #29): every kept project screen thought it
//! was on show, so pressing `T` opened one add-task dialog per project
//! visited.
//!
//! A screen beneath a presented one is neither: it is on show, and not in
//! front.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use host_mock::Harness;
use runtime_shared::primitives::navigator::{QueryParams, Route, RouteParams, ScreenState};
use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
use runtime_shared::{AppKeyEvent, KeyOutcome, KeyPhase};
use runtime_scene::realize;
use runtime_vocabulary::builders::{portal, stack_navigator, swap_navigator, text, text_input, view};
use runtime_vocabulary::glue::on_key;
use runtime_vocabulary::prims::{NavHandle, Presentation, Presented, Presenter, ScreenNav};
use runtime_world::inject;

const INBOX: Route = Route::new("inbox", "/inbox");
const DETAIL: Route<ItemId> = Route::new("detail", "/items/:id");
/// Presented over the detail beneath.
const PREVIEW: Route<ItemId> = Route::new("preview", "/previews/:id");
const OUTER_A: Route = Route::new("outer-a", "/a");
const OUTER_B: Route = Route::new("outer-b", "/b");
const INNER: Route = Route::new("inner", "");

#[derive(Clone, PartialEq, Debug)]
struct ItemId(u32);

impl RouteParams for ItemId {
    fn to_path(&self, pattern: &str) -> String {
        pattern.replace(":id", &self.0.to_string())
    }
    fn from_segments(segs: &std::collections::HashMap<String, String>) -> Option<Self> {
        segs.get("id").and_then(|s| s.parse().ok()).map(ItemId)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Tab(String);

impl ScreenState for Tab {
    fn to_query(&self) -> QueryParams {
        QueryParams::new().with("tab", self.0.clone())
    }
    fn from_query(q: &QueryParams) -> Option<Self> {
        Some(Tab(q.get("tab").unwrap_or("all").to_string()))
    }
}

fn harness() -> Harness {
    runtime_shared::key_input::reset_for_tests();
    Harness::new()
}

fn press(code: &str) {
    runtime_shared::key_input::deliver(&AppKeyEvent::down("t", code));
}

fn release(code: &str) {
    runtime_shared::key_input::deliver(&AppKeyEvent::up("t", code));
}

/// What each detail screen built: its `ScreenNav`, and how many `T`
/// downs and ups its `on_key` heard. Keyed by item id.
#[derive(Clone, Default)]
struct Screens {
    navs: Rc<RefCell<BTreeMap<u32, ScreenNav>>>,
    presses: Rc<RefCell<BTreeMap<u32, u32>>>,
    releases: Rc<RefCell<BTreeMap<u32, u32>>>,
}

impl Screens {
    fn nav(&self, id: u32) -> ScreenNav {
        self.navs.borrow().get(&id).cloned().expect("screen built")
    }
    fn presses(&self) -> Vec<(u32, u32)> {
        self.presses.borrow().iter().map(|(k, v)| (*k, *v)).collect()
    }
    fn releases(&self) -> Vec<(u32, u32)> {
        self.releases.borrow().iter().map(|(k, v)| (*k, *v)).collect()
    }
}

/// A detail screen as an app writes one: it reads its `ScreenNav`, binds
/// `T` with `on_key`, and holds a portal (a modal it has open).
fn detail_screen(screens: &Screens, id: u32) -> runtime_scene::Element {
    screens.navs.borrow_mut().insert(id, inject::<ScreenNav>().expect("a screen has a ScreenNav"));
    screens.presses.borrow_mut().insert(id, 0);
    screens.releases.borrow_mut().insert(id, 0);
    let (presses, releases) = (screens.presses.clone(), screens.releases.clone());
    on_key(move |e| {
        if e.code == "KeyT" {
            let counts = if e.phase == KeyPhase::Down { &presses } else { &releases };
            *counts.borrow_mut().get_mut(&id).expect("counted") += 1;
        }
        KeyOutcome::Default
    });
    view()
        .child(text().content(format!("item {id}")))
        .child(
            portal(PortalTarget::Viewport(ViewportPlacement::Center))
                .child(text().content(format!("modal {id}")))
                .build(),
        )
        .build()
}

fn mount_swap(h: &Harness, screens: &Screens) -> (runtime_scene::Realized<u32>, NavHandle) {
    let handle_slot: Rc<RefCell<Option<NavHandle>>> = Rc::default();
    let element = {
        let screens = screens.clone();
        let handle_slot = handle_slot.clone();
        swap_navigator(&INBOX)
            .screen(INBOX, |_| text().content("inbox").build())
            .screen(DETAIL, move |ItemId(id)| detail_screen(&screens, id))
            .on_handle(move |handle| *handle_slot.borrow_mut() = Some(handle))
            .build()
    };
    let realized = realize(&h.backend, &h.registry, element);
    let handle = handle_slot.borrow_mut().take().expect("handle at mount");
    (realized, handle)
}

/// Two kept screens of one route: only the one in front is shown, and the
/// flag follows a switch back.
#[test]
fn regression_kept_screens_of_one_route_know_which_is_shown() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let screens = Screens::default();
        let (_realized, handle) = mount_swap(&h, &screens);

        handle.select(&DETAIL, ItemId(1));
        world.flush();
        handle.select(&DETAIL, ItemId(2));
        world.flush();

        assert!(!screens.nav(1).is_shown(), "item 1 is kept behind item 2");
        assert!(screens.nav(2).is_shown());

        handle.select(&DETAIL, ItemId(1));
        world.flush();
        assert!(screens.nav(1).is_shown(), "back to item 1");
        assert!(!screens.nav(2).is_shown());
        assert!(!screens.nav(2).is_shown_untracked());
    });
}

/// `is_shown` is tracked: an effect reading it re-runs when its screen
/// goes behind and comes back.
#[test]
fn is_shown_re_runs_an_effect_that_reads_it() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let screens = Screens::default();
        let (_realized, handle) = mount_swap(&h, &screens);
        handle.select(&DETAIL, ItemId(1));
        world.flush();

        let seen: Rc<RefCell<Vec<bool>>> = Rc::default();
        let nav = screens.nav(1);
        let s = seen.clone();
        let _effect = runtime_world::effect(move || s.borrow_mut().push(nav.is_shown()));
        world.flush();

        handle.select(&DETAIL, ItemId(2));
        world.flush();
        handle.select(&DETAIL, ItemId(1));
        world.flush();

        assert_eq!(*seen.borrow(), [true, false, true]);
    });
}

/// A kept screen does not take the shown screen's query for its own,
/// even when both are on the same route.
#[test]
fn regression_active_query_is_none_for_a_kept_screen_of_the_same_route() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let screens = Screens::default();
        let (_realized, handle) = mount_swap(&h, &screens);
        handle.select(&DETAIL, ItemId(1));
        world.flush();
        handle.select_with_state(&DETAIL, ItemId(2), Tab("starred".into()));
        world.flush();

        assert!(screens.nav(1).active_query().is_none(), "item 1 is behind");
        assert_eq!(
            screens.nav(2).active_query().as_ref().and_then(|q| q.get("tab")),
            Some("starred")
        );
    });
}

/// The LumiTask #29 shape: `T` reaches only the screen in front, however
/// many screens of the same route are kept.
#[test]
fn regression_on_key_in_a_kept_screen_stands_down() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let screens = Screens::default();
        let (_realized, handle) = mount_swap(&h, &screens);
        handle.select(&DETAIL, ItemId(1));
        world.flush();
        handle.select(&DETAIL, ItemId(2));
        world.flush();

        press("KeyT");
        assert_eq!(screens.presses(), [(1, 0), (2, 1)], "only item 2 is on show");

        handle.select(&DETAIL, ItemId(1));
        world.flush();
        press("KeyT");
        assert_eq!(screens.presses(), [(1, 1), (2, 1)], "only item 1 is on show");
    });
}

/// A key pressed on one screen and released after it went behind still
/// reaches that screen's release, so a listener tracking held keys does
/// not see the key stuck down.
#[test]
fn on_key_in_a_kept_screen_still_hears_releases() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let screens = Screens::default();
        let (_realized, handle) = mount_swap(&h, &screens);
        handle.select(&DETAIL, ItemId(1));
        world.flush();

        press("KeyT");
        handle.select(&DETAIL, ItemId(2));
        world.flush();
        release("KeyT");

        assert_eq!(screens.presses(), [(1, 1), (2, 0)]);
        assert_eq!(screens.releases(), [(1, 1), (2, 1)]);
    });
}

/// A modal left open on one screen hides when another screen of the same
/// route comes to the front.
#[test]
fn regression_a_kept_screens_portal_hides_behind_a_screen_of_the_same_route() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let screens = Screens::default();
        let (_realized, handle) = mount_swap(&h, &screens);
        handle.select(&DETAIL, ItemId(1));
        world.flush();
        h.take_log();

        handle.select(&DETAIL, ItemId(2));
        world.flush();
        let log = h.take_log();
        let hidden: Vec<_> = log.iter().filter(|op| op.starts_with("set_portal_hidden") && op.ends_with(" true")).collect();
        let shown: Vec<_> = log.iter().filter(|op| op.starts_with("set_portal_hidden") && op.ends_with(" false")).collect();
        assert_eq!(hidden.len(), 1, "item 1's modal hides: {log:?}");
        assert_eq!(shown.len(), 1, "item 2's modal mounts shown: {log:?}");
    });
}

/// A stack keeps the screens under its top; a pushed screen of the same
/// route covers the one below it.
#[test]
fn regression_a_covered_stack_screen_of_the_same_route_is_not_shown() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let screens = Screens::default();
        let handle_slot: Rc<RefCell<Option<NavHandle>>> = Rc::default();
        let element = {
            let screens = screens.clone();
            let handle_slot = handle_slot.clone();
            stack_navigator(&INBOX)
                .screen(INBOX, |_| text().content("inbox").build())
                .screen(DETAIL, move |ItemId(id)| detail_screen(&screens, id))
                .on_handle(move |handle| *handle_slot.borrow_mut() = Some(handle))
                .build()
        };
        let _realized = realize(&h.backend, &h.registry, element);
        let handle = handle_slot.borrow_mut().take().expect("handle at mount");

        handle.push(&DETAIL, ItemId(1));
        world.flush();
        handle.push(&DETAIL, ItemId(2));
        world.flush();
        assert!(!screens.nav(1).is_shown(), "item 1 is under item 2");
        assert!(screens.nav(2).is_shown());
        press("KeyT");
        assert_eq!(screens.presses(), [(1, 0), (2, 1)]);

        handle.pop();
        world.flush();
        assert!(screens.nav(1).is_shown(), "the pop revealed item 1");
        press("KeyT");
        assert_eq!(screens.presses(), [(1, 1), (2, 1)]);
    });
}

/// Under a presented screen: the detail keeps its portal up and its own
/// query, and hears its shortcuts unless the surface over it is modal.
#[test]
fn a_screen_beneath_a_presented_one_stays_on_show() {
    for modal in [false, true] {
        let h = harness();
        let world = h.world.clone();
        world.enter(|| {
            let screens = Screens::default();
            let handle_slot: Rc<RefCell<Option<NavHandle>>> = Rc::default();
            let element = {
                let (detail, preview) = (screens.clone(), screens.clone());
                let handle_slot = handle_slot.clone();
                let presenter = Presenter::new(|p: Presented| view().child(p.outlet()).build()).modal(modal);
                stack_navigator(&INBOX)
                    .screen(INBOX, |_| text().content("inbox").build())
                    .screen(DETAIL, move |ItemId(id)| detail_screen(&detail, id))
                    .screen(PREVIEW, move |ItemId(id)| detail_screen(&preview, id))
                    .present(PREVIEW, Presentation::over(presenter))
                    .on_handle(move |handle| *handle_slot.borrow_mut() = Some(handle))
                    .build()
            };
            let _realized = realize(&h.backend, &h.registry, element);
            let handle = handle_slot.borrow_mut().take().expect("handle at mount");
            handle.push_with_state(&DETAIL, ItemId(1), Tab("starred".into()));
            world.flush();
            h.take_log();

            handle.push_with_state(&PREVIEW, ItemId(2), Tab("notes".into()));
            world.flush();
            let (beneath, front) = (screens.nav(1), screens.nav(2));
            assert!(beneath.is_shown() && !beneath.is_front());
            assert!(front.is_shown() && front.is_front());
            let tab = |nav: &ScreenNav| nav.active_query().and_then(|q| q.get("tab").map(str::to_string));
            assert_eq!(tab(&beneath).as_deref(), Some("starred"));
            assert_eq!(tab(&front).as_deref(), Some("notes"));

            press("KeyT");
            assert_eq!(screens.presses(), [(1, u32::from(!modal)), (2, 1)], "modal: {modal}");
            release("KeyT");

            handle.pop();
            world.flush();
            assert!(beneath.is_shown() && beneath.is_front());
            press("KeyT");
            assert_eq!(screens.presses()[0], (1, 1 + u32::from(!modal)), "modal: {modal}");

            let log = h.take_log();
            assert!(
                !log.iter().any(|op| op.starts_with("set_portal_hidden") && op.ends_with(" true")),
                "no portal hid in between: {log:?}"
            );
        });
    }
}

/// A screen inside a nested navigator is hidden while the screen that
/// navigator sits in is hidden, though it is still the nested navigator's
/// active screen.
#[test]
fn regression_a_nested_screen_is_hidden_with_the_screen_around_it() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let inner_nav: Rc<RefCell<Option<ScreenNav>>> = Rc::default();
        let inner_presses = Rc::new(Cell::new(0u32));
        let handle_slot: Rc<RefCell<Option<NavHandle>>> = Rc::default();
        let element = {
            let inner_nav = inner_nav.clone();
            let inner_presses = inner_presses.clone();
            let handle_slot = handle_slot.clone();
            swap_navigator(&OUTER_A)
                .screen(OUTER_A, move |_| {
                    let inner_nav = inner_nav.clone();
                    let inner_presses = inner_presses.clone();
                    swap_navigator(&INNER)
                        .screen(INNER, move |_| {
                            *inner_nav.borrow_mut() = inject::<ScreenNav>();
                            let inner_presses = inner_presses.clone();
                            on_key(move |e| {
                                if e.is_press() {
                                    inner_presses.set(inner_presses.get() + 1);
                                }
                                KeyOutcome::Default
                            });
                            text().content("inner").build()
                        })
                        .build()
                })
                .screen(OUTER_B, |_| text().content("b").build())
                .on_handle(move |handle| *handle_slot.borrow_mut() = Some(handle))
                .build()
        };
        let _realized = realize(&h.backend, &h.registry, element);
        let handle = handle_slot.borrow_mut().take().expect("handle at mount");
        world.flush();

        let inner = inner_nav.borrow().clone().expect("the inner screen built");
        assert!(inner.is_shown());
        press("KeyT");
        assert_eq!(inner_presses.get(), 1);

        handle.select(&OUTER_B, ());
        world.flush();
        assert!(!inner.is_shown(), "screen A, and so the inner screen, is behind B");
        press("KeyT");
        assert_eq!(inner_presses.get(), 1, "the inner screen's T stands down");

        handle.select(&OUTER_A, ());
        world.flush();
        assert!(inner.is_shown());
    });
}

/// A field in a kept screen's dialog gives up keyboard focus when its
/// screen goes behind, before the dialog hides (LumiTask #84: a `p` typed
/// right after navigating landed in a hidden dialog's title field).
/// Focus is not given back when the screen returns.
#[test]
fn regression_a_focused_field_in_a_kept_screens_portal_blurs_when_its_screen_goes_behind() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        // Each detail screen's field's focus notifications, by item id.
        let focus_events: Rc<RefCell<Vec<(u32, bool)>>> = Rc::default();
        let handle_slot: Rc<RefCell<Option<NavHandle>>> = Rc::default();
        let element = {
            let focus_events = focus_events.clone();
            let handle_slot = handle_slot.clone();
            swap_navigator(&INBOX)
                .screen(INBOX, |_| text().content("inbox").build())
                .screen(DETAIL, move |ItemId(id)| {
                    let focus_events = focus_events.clone();
                    view()
                        .child(
                            portal(PortalTarget::Viewport(ViewportPlacement::Center))
                                .child(
                                    text_input()
                                        .on_focus(move |f| focus_events.borrow_mut().push((id, f)))
                                        .build(),
                                )
                                .build(),
                        )
                        .build()
                })
                .on_handle(move |handle| *handle_slot.borrow_mut() = Some(handle))
                .build()
        };
        let _realized = realize(&h.backend, &h.registry, element);
        let handle = handle_slot.borrow_mut().take().expect("handle at mount");
        handle.select(&DETAIL, ItemId(1));
        world.flush();

        // The user clicks into item 1's field.
        let (field, focus) = {
            let handlers = h.shared.focus_handlers.borrow();
            assert_eq!(handlers.len(), 1, "item 1's field is the only one");
            handlers[0].clone()
        };
        h.shared.toolkit_focus.borrow_mut().insert(field, true);
        focus(true);
        world.flush();
        h.take_log();

        handle.select(&DETAIL, ItemId(2));
        world.flush();
        assert_eq!(
            h.shared.toolkit_focus.borrow().get(&field),
            Some(&false),
            "item 1's field no longer holds focus"
        );
        assert_eq!(*focus_events.borrow(), [(1, true), (1, false)], "its blur ran");
        let log = h.take_log();
        let released = log.iter().position(|op| op.starts_with("portal_focus_release"));
        let hidden = log.iter().position(|op| op.starts_with("set_portal_hidden") && op.ends_with(" true"));
        assert!(
            matches!((released, hidden), (Some(r), Some(h)) if r < h),
            "focus is released, then the portal hides: {log:?}"
        );

        handle.select(&DETAIL, ItemId(1));
        world.flush();
        assert_eq!(*focus_events.borrow(), [(1, true), (1, false)], "focus stays released on return");
    });
}

/// A dialog at the app root, outside every navigator, opened after the
/// user went to a screen and came back. The screen left behind was the
/// last to provide a `ScreenNav`; while context was a per-type stack the
/// dialog injected that one, found its screen hidden, and hid itself (the
/// robot-e2e demo's dialog field on macOS: 0×0 and invisible). Context
/// follows the tree: the root has no `ScreenNav`.
#[test]
fn regression_a_root_dialog_opened_after_navigating_back_is_not_hidden() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let open = runtime_world::signal(false);
        let handle_slot: Rc<RefCell<Option<NavHandle>>> = Rc::default();
        let element = {
            let handle_slot = handle_slot.clone();
            view()
                .child(
                    swap_navigator(&OUTER_A)
                        .screen(OUTER_A, |_| text().content("a").build())
                        .screen(OUTER_B, |_| text().content("b").build())
                        .on_handle(move |handle| *handle_slot.borrow_mut() = Some(handle))
                        .build(),
                )
                .child(runtime_scene::dyn_element(move || {
                    if open.get() {
                        portal(PortalTarget::Viewport(ViewportPlacement::Center))
                            .child(text().content("dialog").build())
                            .build()
                    } else {
                        view().build()
                    }
                }))
                .build()
        };
        let _realized = realize(&h.backend, &h.registry, element);
        let handle = handle_slot.borrow_mut().take().expect("handle at mount");
        handle.select(&OUTER_B, ());
        world.flush();
        handle.select(&OUTER_A, ());
        world.flush();
        h.take_log();

        open.set(true);
        world.flush();
        let log = h.take_log();
        assert!(log.iter().any(|op| op.contains("dialog")), "the dialog mounted: {log:?}");
        assert!(
            !log.iter().any(|op| op.starts_with("set_portal_hidden") && op.ends_with(" true")),
            "a dialog outside every screen follows no screen: {log:?}"
        );
    });
}
