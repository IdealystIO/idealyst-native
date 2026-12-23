//! Navigators move the scroll surface around their outlet (#2852): a new
//! screen starts at its top, going back or forward to a history entry
//! restores the offset that entry was left at (#3923), a kept screen
//! shown again keeps its place, and `scroll_restoration(false)` leaves the
//! surface alone.
//!
//! The surface is the nearest `scroll_view` around the outlet, else the
//! outlet node itself. The host mock's scroll handle moves the offset its
//! `node_scroll` reports, so "the user scrolled" is a write to
//! `scroll_offsets` and "where it is" a read of it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use host_mock::{take_handle_log, Harness};
use runtime_scene::{dyn_element, realize, Element, Realized};
use runtime_shared::primitives::navigator::{NavCommand, Route};
use runtime_vocabulary::builders::{
    navigator_outlet, scroll_view, stack_navigator, swap_navigator, text, view,
};
use runtime_vocabulary::handlers::nav_url_sync::{
    clear_url_sync_service, install_url_sync_service, CommittedKind, HistoryWalk, NavSyncRegistration,
    UrlSyncService,
};
use runtime_vocabulary::prims::{MountPolicy, NavHandle};
use runtime_world::signal;

const HOME: Route<()> = Route::new("home", "/");
const ABOUT: Route<()> = Route::new("about", "/about");
const DETAIL: Route<()> = Route::new("detail", "/detail");
const TAB_A: Route<()> = Route::new("tab_a", "/a");
const TAB_B: Route<()> = Route::new("tab_b", "/b");

fn page(label: &'static str) -> impl Fn(()) -> Element + 'static {
    move |_| text().content(label).build()
}

/// `view { text("chrome") scroll_view { navigator_outlet() } }`: the
/// shape of a website, one page scroller shared by every screen.
fn scrolled_layout() -> Element {
    view()
        .child(text().content("chrome"))
        .child(scroll_view().child(navigator_outlet()).build())
        .build()
}

/// The mock nodes created as scroll views, in creation order.
fn scroll_views(h: &Harness) -> Vec<u32> {
    h.shared
        .kinds
        .borrow()
        .iter()
        .filter(|(_, k)| k.as_str() == "scroll_view")
        .map(|(n, _)| *n)
        .collect()
}

fn offset(h: &Harness, node: u32) -> (f32, f32) {
    h.shared.scroll_offsets.borrow().get(&node).copied().unwrap_or((0.0, 0.0))
}

/// The reader scrolling: what a real scroller's offset would read after.
fn user_scrolls(h: &Harness, node: u32, y: f32) {
    h.shared.scroll_offsets.borrow_mut().insert(node, (0.0, y));
}

struct Mounted {
    _realized: Realized<u32>,
    handle: NavHandle,
}

fn capture_handle() -> (Rc<RefCell<Option<NavHandle>>>, impl FnOnce(NavHandle) + 'static) {
    let slot: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
    let fill = {
        let slot = slot.clone();
        move |h| *slot.borrow_mut() = Some(h)
    };
    (slot, fill)
}

fn mount_swap(h: &Harness, policy: MountPolicy, back_history: bool, restore: bool) -> Mounted {
    let (slot, fill) = capture_handle();
    let el = swap_navigator(&HOME)
        .screen(HOME, page("home"))
        .screen(ABOUT, page("about"))
        .mount_policy(policy)
        .back_history(back_history)
        .scroll_restoration(restore)
        .layout(scrolled_layout)
        .on_handle(fill)
        .build();
    let realized = h.world.enter(|| realize(&h.backend, &h.registry, el));
    let handle = slot.borrow_mut().take().expect("on_handle filled at mount");
    Mounted { _realized: realized, handle }
}

fn mount_stack(h: &Harness) -> Mounted {
    let (slot, fill) = capture_handle();
    let el = stack_navigator(&HOME)
        .screen(HOME, page("home"))
        .screen(ABOUT, page("about"))
        .screen(DETAIL, page("detail"))
        .layout(scrolled_layout)
        .on_handle(fill)
        .build();
    let realized = h.world.enter(|| realize(&h.backend, &h.registry, el));
    let handle = slot.borrow_mut().take().expect("on_handle filled at mount");
    Mounted { _realized: realized, handle }
}

// ===========================================================================
// swap_navigator
// ===========================================================================

/// The bug: scrolling one page 2000 px down and selecting another landed
/// 2000 px down the new page, because the page scroller is shared.
#[test]
fn regression_swap_selecting_a_new_screen_starts_it_at_the_top() {
    let h = Harness::new();
    let fx = mount_swap(&h, MountPolicy::LazyPersistent, false, true);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 2000.0);

    fx.handle.select(&ABOUT, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0), "a screen never shown starts at its top");
}

/// Tabs: a kept (`LazyPersistent`) screen shown again comes back where it
/// was left, not at the top.
#[test]
fn swap_kept_screen_shown_again_returns_to_its_offset() {
    let h = Harness::new();
    let fx = mount_swap(&h, MountPolicy::LazyPersistent, false, true);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 300.0);

    fx.handle.select(&ABOUT, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0));
    user_scrolls(&h, page, 50.0);

    fx.handle.select(&HOME, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 300.0), "home kept its place");

    fx.handle.select(&ABOUT, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 50.0), "about kept its place");
}

/// A disposing screen is built fresh when selected again: a new screen,
/// so the top.
#[test]
fn swap_disposed_screen_selected_again_starts_at_the_top() {
    let h = Harness::new();
    let fx = mount_swap(&h, MountPolicy::LazyDisposing, false, true);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 300.0);

    fx.handle.select(&ABOUT, ());
    h.flush();
    fx.handle.select(&HOME, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0));
}

/// Back (`back_history`) returns to the offset the screen was left at,
/// even when the screen itself was rebuilt.
#[test]
fn swap_back_restores_the_offset_it_left() {
    let h = Harness::new();
    let fx = mount_swap(&h, MountPolicy::LazyDisposing, true, true);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 300.0);

    fx.handle.select(&ABOUT, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0));

    fx.handle.pop();
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 300.0), "Back restores where home was left");
}

/// A URL-sync service that reports every dispatch made while `walking`
/// as its own echo: the platform walking its history (web popstate), in
/// the direction `walk` says.
#[derive(Default)]
struct Walker {
    walking: Cell<bool>,
    walk: Cell<HistoryWalk>,
}

impl Walker {
    /// Run `act` as the platform walking its history in direction `walk`.
    fn walks(&self, walk: HistoryWalk, act: impl FnOnce()) {
        self.walking.set(true);
        self.walk.set(walk);
        act();
        self.walking.set(false);
        self.walk.set(HistoryWalk::Unknown);
    }
}

struct WalkerService(Rc<Walker>);

impl UrlSyncService for WalkerService {
    fn register(&self, _reg: NavSyncRegistration) -> Option<u64> {
        Some(1)
    }
    fn before_command(&self, _id: u64, _cmd: &NavCommand) -> bool {
        self.0.walking.get()
    }
    fn after_commit(&self, _id: u64, _kind: CommittedKind) {}
    fn deregister(&self, _id: u64) {}
    fn history_walk(&self) -> HistoryWalk {
        self.0.walk.get()
    }
}

/// Web Back on a swap without `back_history`: URL sync replays the
/// browser's history as a `Select`, and that returns to the screen's
/// offset, as the browser itself would.
#[test]
fn swap_platform_history_walk_restores_the_offset() {
    let h = Harness::new();
    let walker: Rc<Walker> = Rc::default();
    install_url_sync_service(Rc::new(WalkerService(walker.clone())));
    let fx = mount_swap(&h, MountPolicy::LazyDisposing, false, true);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 300.0);

    fx.handle.select(&ABOUT, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0), "an app selection is a new screen");

    walker.walking.set(true);
    fx.handle.select(&HOME, ());
    h.flush();
    walker.walking.set(false);
    assert_eq!(offset(&h, page), (0.0, 300.0), "the browser's Back returns to home's offset");
    clear_url_sync_service();
}

/// #3923: Back restored the LATEST offset a URL was left at, so the
/// first of two entries for one page came back where the second was
/// left. Each entry now keeps its own.
#[test]
fn regression_back_to_a_page_visited_twice_restores_each_entrys_offset() {
    let h = Harness::new();
    let fx = mount_swap(&h, MountPolicy::LazyDisposing, true, true);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 500.0);
    fx.handle.select(&ABOUT, ());
    h.flush();
    user_scrolls(&h, page, 40.0);
    fx.handle.select(&HOME, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0), "selecting home again is a new entry, at its top");
    user_scrolls(&h, page, 100.0);
    fx.handle.select(&ABOUT, ());
    h.flush();

    fx.handle.pop();
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 100.0), "the second home entry");
    fx.handle.pop();
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 40.0), "the first about entry");
    fx.handle.pop();
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 500.0), "the first home entry, not where the second was left");
}

/// Web Back and Forward on a website's swap (no `back_history`): each
/// walk lands on the entry the browser reached, and gets that entry's
/// offset, forward included.
#[test]
fn swap_platform_walks_back_and_forward_restore_each_entry() {
    let h = Harness::new();
    let walker: Rc<Walker> = Rc::default();
    install_url_sync_service(Rc::new(WalkerService(walker.clone())));
    let fx = mount_swap(&h, MountPolicy::LazyDisposing, false, true);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 500.0);
    fx.handle.select(&ABOUT, ());
    h.flush();
    user_scrolls(&h, page, 40.0);
    fx.handle.select(&HOME, ());
    h.flush();
    user_scrolls(&h, page, 100.0);

    // Back: about. Back: the first home. Then Forward twice.
    walker.walks(HistoryWalk::Back, || fx.handle.select(&ABOUT, ()));
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 40.0));
    user_scrolls(&h, page, 60.0);
    walker.walks(HistoryWalk::Back, || fx.handle.select(&HOME, ()));
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 500.0), "the first home entry");
    walker.walks(HistoryWalk::Forward, || fx.handle.select(&ABOUT, ()));
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 60.0), "Forward returns to where about was left going back");
    walker.walks(HistoryWalk::Forward, || fx.handle.select(&HOME, ()));
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 100.0), "Forward onto the second home entry");
    clear_url_sync_service();
}

/// Home, about, home, then Back to about: home is both behind and ahead.
/// Forward must land on the entry ahead (the second home), which only the
/// platform's direction tells apart from the one behind.
#[test]
fn swap_walk_forward_onto_a_page_also_behind_lands_ahead() {
    let h = Harness::new();
    let walker: Rc<Walker> = Rc::default();
    install_url_sync_service(Rc::new(WalkerService(walker.clone())));
    let fx = mount_swap(&h, MountPolicy::LazyDisposing, false, true);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 500.0);
    fx.handle.select(&ABOUT, ());
    h.flush();
    fx.handle.select(&HOME, ());
    h.flush();
    user_scrolls(&h, page, 100.0);
    walker.walks(HistoryWalk::Back, || fx.handle.select(&ABOUT, ()));
    h.flush();

    walker.walks(HistoryWalk::Forward, || fx.handle.select(&HOME, ()));
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 100.0), "the home entry ahead");
    walker.walks(HistoryWalk::Back, || fx.handle.select(&ABOUT, ()));
    h.flush();
    walker.walks(HistoryWalk::Back, || fx.handle.select(&HOME, ()));
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 500.0), "the home entry behind");
    clear_url_sync_service();
}

#[test]
fn swap_scroll_restoration_off_leaves_the_surface_alone() {
    let h = Harness::new();
    let fx = mount_swap(&h, MountPolicy::LazyPersistent, true, false);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 300.0);
    take_handle_log();

    fx.handle.select(&ABOUT, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 300.0));
    fx.handle.pop();
    h.flush();
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, 300.0));
    let writes: Vec<_> = take_handle_log().into_iter().filter(|l| l.starts_with("scroll_to")).collect();
    assert!(writes.is_empty(), "no scroll writes at all: {writes:?}");
}

/// Re-selecting the screen on show (a query change) is not a navigation.
#[test]
fn swap_reselecting_the_shown_screen_keeps_the_offset() {
    let h = Harness::new();
    let fx = mount_swap(&h, MountPolicy::LazyPersistent, false, true);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 300.0);

    fx.handle.select(&HOME, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 300.0));
}

// ===========================================================================
// stack_navigator
// ===========================================================================

#[test]
fn stack_push_starts_at_the_top_and_pop_restores() {
    let h = Harness::new();
    let fx = mount_stack(&h);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 400.0);

    fx.handle.push(&ABOUT, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0), "a pushed screen starts at its top");
    user_scrolls(&h, page, 90.0);

    fx.handle.push(&DETAIL, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0));

    fx.handle.pop();
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 90.0), "about comes back where it was covered");
    fx.handle.pop();
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 400.0), "home comes back where it was covered");
}

/// Web Forward after a pop: URL sync replays it as a `Push`, which lands
/// where the popped screen was left, not at its top. An app push drops
/// what is ahead.
#[test]
fn stack_walk_forward_restores_the_popped_screens_offset() {
    let h = Harness::new();
    let walker: Rc<Walker> = Rc::default();
    install_url_sync_service(Rc::new(WalkerService(walker.clone())));
    let fx = mount_stack(&h);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    fx.handle.push(&ABOUT, ());
    h.flush();
    user_scrolls(&h, page, 90.0);
    fx.handle.push(&DETAIL, ());
    h.flush();
    user_scrolls(&h, page, 30.0);

    walker.walks(HistoryWalk::Back, || fx.handle.pop());
    h.flush();
    walker.walks(HistoryWalk::Back, || fx.handle.pop());
    h.flush();
    walker.walks(HistoryWalk::Forward, || fx.handle.push(&ABOUT, ()));
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 90.0), "Forward lands where about was popped");
    walker.walks(HistoryWalk::Forward, || fx.handle.push(&DETAIL, ()));
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 30.0), "and detail");

    fx.handle.pop();
    h.flush();
    fx.handle.push(&HOME, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0), "an app push starts at the top");
    fx.handle.pop();
    h.flush();
    walker.walks(HistoryWalk::Forward, || fx.handle.push(&DETAIL, ()));
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0), "the app push dropped what was ahead");
    clear_url_sync_service();
}

#[test]
fn stack_replace_and_reset_start_at_the_top() {
    let h = Harness::new();
    let fx = mount_stack(&h);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };

    user_scrolls(&h, page, 400.0);
    fx.handle.replace(&ABOUT, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0), "replace");

    user_scrolls(&h, page, 400.0);
    fx.handle.reset(&DETAIL, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0), "reset");
}

#[test]
fn stack_scroll_restoration_off_leaves_the_surface_alone() {
    let h = Harness::new();
    let (slot, fill) = capture_handle();
    let el = stack_navigator(&HOME)
        .screen(HOME, page("home"))
        .screen(ABOUT, page("about"))
        .scroll_restoration(false)
        .layout(scrolled_layout)
        .on_handle(fill)
        .build();
    let _r = h.world.enter(|| realize(&h.backend, &h.registry, el));
    let handle = slot.borrow_mut().take().unwrap();
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 400.0);

    handle.push(&ABOUT, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 400.0));
    user_scrolls(&h, page, 10.0);
    handle.pop();
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 10.0));
}

// ===========================================================================
// Where the surface comes from
// ===========================================================================

/// Docs-site shape: an outer navigator scrolls the page; a navigator nested
/// in one of its screens has no scroller of its own. Each acts on the page
/// only when it is the one that changed.
#[test]
fn nested_navigator_scrolls_the_page_only_when_it_changes() {
    let h = Harness::new();
    let (outer_slot, outer_fill) = capture_handle();
    let inner_slot: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
    let el = {
        let inner_slot = inner_slot.clone();
        swap_navigator(&HOME)
            .screen(HOME, move |_| {
                let inner_slot = inner_slot.clone();
                swap_navigator(&TAB_A)
                    .screen(TAB_A, page("tab a"))
                    .screen(TAB_B, page("tab b"))
                    .on_handle(move |h| *inner_slot.borrow_mut() = Some(h))
                    .build()
            })
            .screen(ABOUT, page("about"))
            .layout(scrolled_layout)
            .on_handle(outer_fill)
            .build()
    };
    let _r = h.world.enter(|| realize(&h.backend, &h.registry, el));
    let outer = outer_slot.borrow_mut().take().unwrap();
    let inner = inner_slot.borrow_mut().take().expect("nested navigator mounted");
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };

    user_scrolls(&h, page, 500.0);
    inner.select(&TAB_B, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0), "the nested navigator scrolls the page it sits in");

    user_scrolls(&h, page, 120.0);
    take_handle_log();
    outer.select(&ABOUT, ());
    h.flush();
    let writes: Vec<_> = take_handle_log().into_iter().filter(|l| l.starts_with("scroll_to")).collect();
    assert_eq!(writes.len(), 1, "only the navigator that changed writes: {writes:?}");
    assert_eq!(offset(&h, page), (0.0, 0.0));

    outer.select(&HOME, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 120.0), "the kept outer screen returns to its offset");
}

/// A navigator a reactive region mounts after the scroll view built (a
/// section that appears once its data lands) still finds the scroller.
#[test]
fn navigator_mounted_later_in_a_region_finds_the_scroller_around_it() {
    let h = Harness::new();
    let ready = h.world.enter(|| signal(false));
    let slot: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
    let el = {
        let slot = slot.clone();
        scroll_view()
            .child(dyn_element(move || {
                if !ready.get() {
                    return text().content("loading").build();
                }
                let slot = slot.clone();
                swap_navigator(&HOME)
                    .screen(HOME, page("home"))
                    .screen(ABOUT, page("about"))
                    .on_handle(move |h| *slot.borrow_mut() = Some(h))
                    .build()
            }))
            .build()
    };
    let _r = h.world.enter(|| realize(&h.backend, &h.registry, el));
    h.world.enter(|| ready.set(true));
    h.flush();
    let handle = slot.borrow_mut().take().expect("navigator mounted by the region");
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };

    user_scrolls(&h, page, 250.0);
    handle.select(&ABOUT, ());
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0));
}

/// No scroll view around the outlet: the outlet node itself is the
/// surface (on web an author can style it as its own scroll box).
#[test]
fn outlet_is_the_surface_when_no_scroll_view_encloses_it() {
    let h = Harness::new();
    let (slot, fill) = capture_handle();
    let el = swap_navigator(&HOME)
        .screen(HOME, page("home"))
        .screen(ABOUT, page("about"))
        .on_handle(fill)
        .build();
    let _r = h.world.enter(|| realize(&h.backend, &h.registry, el));
    let handle = slot.borrow_mut().take().unwrap();
    assert!(scroll_views(&h).is_empty());
    let outlet = *h
        .shared
        .kinds
        .borrow()
        .iter()
        .filter(|(_, k)| k.as_str() == "view")
        .map(|(n, _)| n)
        .nth(1)
        .expect("navigator root, then the outlet");
    h.shared.scroll_offsets.borrow_mut().insert(outlet, (0.0, 75.0));
    h.take_log();

    handle.select(&ABOUT, ());
    h.flush();
    assert!(
        h.take_log().contains(&format!("set_node_scroll n{outlet} 0 0")),
        "the outlet was scrolled to the top"
    );
    handle.select(&HOME, ());
    h.flush();
    assert_eq!(offset(&h, outlet), (0.0, 75.0), "and home returned to its offset on it");
}

// ===========================================================================
// After the layout pass
// ===========================================================================

/// A scroller clamps an offset to the content it has when written, and
/// until the layout pass that is still the outgoing screen's. A restore is
/// written again once the pass has run.
#[test]
fn a_restore_is_written_again_after_the_layout_pass() {
    let h = Harness::new();
    let fx = mount_stack(&h);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 400.0);
    fx.handle.push(&ABOUT, ());
    h.flush();
    h.run_layout_pass();
    take_handle_log();

    fx.handle.pop();
    h.flush();
    h.run_layout_pass();
    let log: Vec<_> = take_handle_log()
        .into_iter()
        .filter(|l| l.starts_with("scroll_to") || l == "layout_pass")
        .collect();
    assert_eq!(
        log,
        [
            format!("scroll_to 0 400 n{page}"),
            "layout_pass".to_string(),
            format!("scroll_to 0 400 n{page}"),
        ]
    );
}

/// A navigation that lands before the pass supersedes the deferred write
/// of the one before it.
#[test]
fn a_later_navigation_cancels_the_deferred_restore() {
    let h = Harness::new();
    let fx = mount_stack(&h);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    user_scrolls(&h, page, 400.0);
    fx.handle.push(&ABOUT, ());
    h.flush();
    h.run_layout_pass();

    fx.handle.pop();
    h.flush();
    fx.handle.push(&DETAIL, ());
    h.flush();
    take_handle_log();
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, 0.0), "the push's top wins");
    let writes: Vec<_> = take_handle_log().into_iter().filter(|l| l.starts_with("scroll_to")).collect();
    assert!(writes.is_empty(), "the stale restore did not land: {writes:?}");
}
