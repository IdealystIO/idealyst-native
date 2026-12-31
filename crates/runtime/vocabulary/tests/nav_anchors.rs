//! In-page anchors (#3864): `view(anchor = "team")` and the `#team` that
//! scrolls to it — through `navigate()`, an anchored route link, a warm
//! deep link and the launch URL — on the backend-neutral path every
//! backend shares (`handlers::nav_anchor`).
//!
//! The host mock reports the frames a test places (`shared.frames`) and
//! keeps scroll offsets (`shared.scroll_offsets`); its layout pass runs
//! when the test says so (`run_layout_pass`), so "before the pass" and
//! "after it" are both observable. An anchor is measured from window
//! frames: its scroller ends at `offset + (anchor.y - scroller.y) -
//! scroll_padding_top - scroll_margin_top`.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_macros::ui;
use runtime_scene::{Element, Realized};
use runtime_shared::primitives::navigator::{NavCommand, Route};
use runtime_shared::primitives::portal::ViewportRect;
use runtime_vocabulary::builders::{navigator_outlet, stack_navigator, swap_navigator};
use runtime_vocabulary::handlers::nav_url_sync::{
    clear_url_sync_service, install_url_sync_service, staging_fragment, CommittedKind,
    NavSyncRegistration, UrlSyncService,
};
use runtime_vocabulary::handlers::navigate;
use runtime_world::{signal, Signal};

const HOME: Route<()> = Route::new("home", "/");
const ABOUT: Route<()> = Route::new("about", "/about");

/// The page scroller's top edge, and the sticky-header band it keeps
/// clear.
const SCROLLER_TOP: f32 = 100.0;
const HEADER: f32 = 60.0;
/// Where a section sits below the scroller's top when the page is at 0.
const SECTION_AT: f32 = 900.0;
const MARGIN: f32 = 10.0;

fn rect(y: f32) -> ViewportRect {
    ViewportRect { x: 0.0, y, width: 300.0, height: 40.0 }
}

/// The nodes the backend was asked to name `name`, in mount order.
fn anchors_named(log: &[String], name: &str) -> Vec<u32> {
    log.iter()
        .filter_map(|l| l.strip_prefix("set_anchor n"))
        .filter_map(|rest| rest.split_once(' '))
        .filter(|(_, n)| *n == name)
        .map(|(id, _)| id.parse().unwrap())
        .collect()
}

fn scroll_views(h: &Harness) -> Vec<u32> {
    h.shared.kinds.borrow().iter().filter(|(_, k)| k.as_str() == "scroll_view").map(|(n, _)| *n).collect()
}

fn offset(h: &Harness, node: u32) -> (f32, f32) {
    h.shared.scroll_offsets.borrow().get(&node).copied().unwrap_or((0.0, 0.0))
}

/// Lay the scroller and `anchor` out, the page at `scrolled`.
fn place(h: &Harness, scroller: u32, anchor: u32, scrolled: f32) {
    h.shared.frames.borrow_mut().insert(scroller, rect(SCROLLER_TOP));
    h.shared.frames.borrow_mut().insert(anchor, rect(SCROLLER_TOP + SECTION_AT - scrolled));
}

/// Where the scroller must end for a section at `SECTION_AT`.
const TARGET: f32 = SECTION_AT - HEADER - MARGIN;

/// A screen with some text and the `team` section.
fn section_page(label: &'static str) -> impl Fn(()) -> Element + 'static {
    move |_| {
        ui! {
            view() {
                text { "{label}" }
                view(anchor = "team", scroll_margin_top = MARGIN) { text { "team" } }
            }
        }
    }
}

/// `view { scroll_view(scroll_padding_top = HEADER) { outlet } }`: one page
/// scroller under a sticky header, shared by every screen.
fn site_layout() -> Element {
    ui! {
        view() {
            text { "header" }
            scroll_view(scroll_padding_top = HEADER) { { navigator_outlet().build() } }
        }
    }
}

fn mount_swap(h: &Harness) -> Realized<u32> {
    let el = swap_navigator(&HOME)
        .screen(HOME, |_| ui! { view() { text { "home" } } })
        .screen(ABOUT, section_page("about"))
        .layout(site_layout)
        .build();
    h.mount(el)
}

fn mount_stack(h: &Harness) -> Realized<u32> {
    let el = stack_navigator(&HOME)
        .screen(HOME, section_page("home"))
        .screen(ABOUT, section_page("about"))
        .layout(site_layout)
        .build();
    h.mount(el)
}

/// The anchor's name, gap and the scroller's band reach the backend (web
/// and SSR write them as `id`, `scroll-margin-top`, `scroll-padding-top`),
/// and `navigate("#team")` scrolls this page with both offsets, once the
/// layout pass has run.
#[test]
fn anchor_on_this_page_scrolls_its_scroller_with_padding_and_margin() {
    let h = Harness::new();
    let el = h.world.enter(|| {
        ui! {
            scroll_view(scroll_padding_top = HEADER) {
                text { "intro" }
                view(anchor = "team", scroll_margin_top = MARGIN)
            }
        }
    });
    let _r = h.mount(el);
    let log = h.take_log();
    let [team] = anchors_named(&log, "team")[..] else { panic!("one anchor: {log:?}") };
    assert!(log.contains(&format!("set_scroll_margin_top n{team} {MARGIN}")), "{log:?}");
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    assert!(log.contains(&format!("set_scroll_padding_top n{page} {HEADER}")), "{log:?}");
    place(&h, page, team, 0.0);

    assert!(h.world.enter(|| navigate("#team")));
    assert_eq!(offset(&h, page), (0.0, 0.0), "waits for the layout pass");
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, TARGET));
}

/// The offsets are live: the band a header covers can change at a
/// breakpoint, and the scroll reads the value current when it happens.
#[test]
fn scroll_padding_top_is_read_when_the_scroll_happens() {
    let h = Harness::new();
    let header: Signal<f32> = h.world.enter(|| signal(HEADER));
    let el = h.world.enter(|| {
        ui! {
            scroll_view(scroll_padding_top = move || header.get()) {
                view(anchor = "team")
            }
        }
    });
    let _r = h.mount(el);
    let log = h.take_log();
    let [team] = anchors_named(&log, "team")[..] else { panic!("one anchor") };
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    place(&h, page, team, 0.0);

    header.set(20.0);
    h.flush();
    assert!(h.take_log().contains(&format!("set_scroll_padding_top n{page} 20")));
    h.world.enter(|| navigate("#team"));
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, SECTION_AT - 20.0));
}

/// Cross-page: the screen opens at its top (the navigator's forward reset),
/// and once the pass has laid it out the page scrolls to its anchor.
#[test]
fn navigate_to_another_screens_anchor_scrolls_after_it_mounts() {
    let h = Harness::new();
    let _r = mount_swap(&h);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    h.take_log();
    h.shared.scroll_offsets.borrow_mut().insert(page, (0.0, 400.0));

    assert!(navigate("/about#team"));
    h.flush();
    assert_eq!(offset(&h, page), (0.0, 0.0), "a new screen starts at its top");
    let log = h.take_log();
    let [team] = anchors_named(&log, "team")[..] else { panic!("about mounted its anchor: {log:?}") };
    place(&h, page, team, 0.0);
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, TARGET));
}

/// The same link arriving from outside (a universal link) lands on the same
/// section: `deliver` routes through the same path.
#[test]
fn warm_deep_link_with_a_fragment_scrolls_to_its_anchor() {
    let h = Harness::new();
    let _r = mount_swap(&h);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    h.take_log();

    assert!(runtime_shared::inbound_link::deliver("https://example.com/about#team"));
    h.flush();
    let [team] = anchors_named(&h.take_log(), "team")[..] else { panic!("about mounted") };
    place(&h, page, team, 0.0);
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, TARGET));
}

/// First load from a shared URL: the launch URL's fragment is armed before
/// the first build, and the anchor reveals itself once laid out.
#[test]
fn launch_url_fragment_scrolls_on_first_load() {
    runtime_shared::inbound_link::launch("myapp://about#team");
    let h = Harness::new();
    let _r = mount_swap(&h);
    let log = h.take_log();
    let [team] = anchors_named(&log, "team")[..] else { panic!("launched on about: {log:?}") };
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    place(&h, page, team, 0.0);
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, TARGET));
}

/// The screen already showing: nothing navigates (a stack would otherwise
/// push a second copy of it), the page only scrolls.
#[test]
fn navigate_to_the_showing_screens_anchor_only_scrolls() {
    let h = Harness::new();
    let _r = mount_stack(&h);
    let log = h.take_log();
    let [team] = anchors_named(&log, "team")[..] else { panic!("home's anchor") };
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    place(&h, page, team, 0.0);

    assert!(navigate("/#team"));
    h.flush();
    assert!(anchors_named(&h.take_log(), "team").is_empty(), "no second home mounted");
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, TARGET));
}

/// `link(route = …, anchor = …)`: the href carries `#team`; a link to the
/// screen showing only scrolls, one to another screen opens it there.
#[test]
fn anchored_route_link_scrolls_on_its_own_and_another_screen() {
    let h = Harness::new();
    let el = stack_navigator(&HOME)
        .screen(HOME, |_| {
            ui! {
                view() {
                    link(route = &HOME, anchor = "team") { text { "to team" } }
                    link(route = &ABOUT, anchor = "team") { text { "about team" } }
                    view(anchor = "team")
                }
            }
        })
        .screen(ABOUT, section_page("about"))
        .layout(site_layout)
        .build();
    let _r = h.mount(el);
    let log = h.take_log();
    assert!(
        h.shared.kinds.borrow().values().any(|k| k == "link route=\"home\" url=\"/#team\""),
        "the href carries the fragment: {:?}",
        h.shared.kinds.borrow().values().filter(|k| k.starts_with("link")).collect::<Vec<_>>()
    );
    let [home_team] = anchors_named(&log, "team")[..] else { panic!("home's anchor") };
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    place(&h, page, home_team, 0.0);

    let activate = h.shared.link_activations.borrow()[0].clone();
    activate();
    h.flush();
    assert!(anchors_named(&h.take_log(), "team").is_empty(), "same screen: no push");
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, SECTION_AT - HEADER));

    let activate = h.shared.link_activations.borrow()[1].clone();
    activate();
    h.flush();
    let [about_team] = anchors_named(&h.take_log(), "team")[..] else { panic!("about pushed") };
    place(&h, page, about_team, 0.0);
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, TARGET));
}

/// A section that shows after its data loads: the anchor isn't there at
/// the layout pass, stays armed, and reveals itself when it mounts.
#[test]
fn anchor_mounting_after_its_data_still_gets_scrolled_to() {
    let h = Harness::new();
    let loaded: Signal<bool> = h.world.enter(|| signal(false));
    let el = swap_navigator(&HOME)
        .screen(HOME, |_| ui! { view() { text { "home" } } })
        .screen(ABOUT, move |_| {
            ui! {
                view() {
                    if loaded.get() { view(anchor = "team") } else { text { "loading" } }
                }
            }
        })
        .layout(site_layout)
        .build();
    let _r = h.mount(el);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    h.take_log();

    navigate("/about#team");
    h.flush();
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, 0.0), "nothing to scroll to yet");

    loaded.set(true);
    h.flush();
    let [team] = anchors_named(&h.take_log(), "team")[..] else { panic!("loaded") };
    place(&h, page, team, 0.0);
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, SECTION_AT - HEADER));
}

/// A navigation without a fragment supersedes an armed anchor: a section
/// that mounts after the reader moved on never yanks the page.
#[test]
fn navigating_on_disarms_an_anchor_that_never_showed() {
    let h = Harness::new();
    let loaded: Signal<bool> = h.world.enter(|| signal(false));
    let el = swap_navigator(&HOME)
        .screen(HOME, move |_| {
            ui! {
                view() {
                    if loaded.get() { view(anchor = "team") } else { text { "…" } }
                }
            }
        })
        .screen(ABOUT, |_| ui! { view() { text { "about" } } })
        .layout(site_layout)
        .build();
    let _r = h.mount(el);
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };

    navigate("/about#team");
    h.flush();
    h.run_layout_pass();
    navigate("/");
    h.flush();
    h.run_layout_pass();
    h.take_log();

    loaded.set(true);
    h.flush();
    let [team] = anchors_named(&h.take_log(), "team")[..] else { panic!("loaded") };
    place(&h, page, team, 0.0);
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, 0.0), "disarmed by the later navigation");
}

/// An anchor inside a sideways carousel is brought into view by the page
/// scroller around it: a horizontal scroller can't move it vertically.
#[test]
fn anchor_in_a_horizontal_scroller_moves_the_vertical_one_around_it() {
    let h = Harness::new();
    let el = h.world.enter(|| {
        ui! {
            scroll_view() {
                scroll_view(horizontal = true) { view(anchor = "team") }
            }
        }
    });
    let _r = h.mount(el);
    let [team] = anchors_named(&h.take_log(), "team")[..] else { panic!("one anchor") };
    let [page, carousel] = scroll_views(&h)[..] else { panic!("two scrollers") };
    place(&h, page, team, 0.0);
    h.shared.frames.borrow_mut().insert(carousel, rect(SCROLLER_TOP + SECTION_AT));

    h.world.enter(|| navigate("#team"));
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, SECTION_AT), "the page scroller moved");
    assert_eq!(offset(&h, carousel), (0.0, 0.0), "the carousel didn't");
}

/// What a URL-sync service hears: a navigation to another screen's anchor
/// carries the fragment while it is dispatched (the address bar's push
/// gets `path#team`); one on the showing screen asks for it in place.
#[derive(Default)]
struct Heard {
    fragments: RefCell<Vec<Option<String>>>,
    shown: RefCell<Vec<String>>,
}

struct Service(Rc<Heard>);

impl UrlSyncService for Service {
    fn register(&self, _reg: NavSyncRegistration) -> Option<u64> {
        Some(1)
    }
    fn before_command(&self, _id: u64, _cmd: &NavCommand) -> bool {
        self.0.fragments.borrow_mut().push(staging_fragment());
        false
    }
    fn after_commit(&self, _id: u64, _kind: CommittedKind) {}
    fn deregister(&self, _id: u64) {}
    fn show_fragment(&self, fragment: &str) {
        self.0.shown.borrow_mut().push(fragment.to_string());
    }
}

#[test]
fn the_url_keeps_the_fragment() {
    let heard = Rc::new(Heard::default());
    install_url_sync_service(Rc::new(Service(heard.clone())));
    let h = Harness::new();
    let _r = mount_swap(&h);

    navigate("/about#a%20team");
    h.flush();
    assert_eq!(*heard.fragments.borrow(), vec![Some("#a%20team".to_string())], "decoded, then re-encoded");

    navigate("/about#team");
    h.flush();
    assert_eq!(*heard.shown.borrow(), vec!["#team".to_string()], "same screen: in place");

    navigate("/");
    h.flush();
    assert_eq!(heard.fragments.borrow().last(), Some(&None), "a plain navigation carries none");
    clear_url_sync_service();
}

/// `navigate_anchored` around a navigation made some other way (a route-id
/// callback, as design-live's links use): when it moves a navigator, the
/// anchor rides that dispatch, so the new screen scrolls once laid out and
/// the URL carries the fragment.
#[test]
fn navigate_anchored_carries_the_anchor_through_a_navigator_dispatch() {
    let heard = Rc::new(Heard::default());
    install_url_sync_service(Rc::new(Service(heard.clone())));
    let h = Harness::new();
    let slot: Rc<RefCell<Option<runtime_vocabulary::prims::NavHandle>>> = Rc::default();
    let fill = slot.clone();
    let el = swap_navigator(&HOME)
        .screen(HOME, |_| ui! { view() { text { "home" } } })
        .screen(ABOUT, section_page("about"))
        .layout(site_layout)
        .on_handle(move |nav| *fill.borrow_mut() = Some(nav))
        .build();
    let _r = h.mount(el);
    let nav = slot.borrow_mut().take().expect("on_handle filled at mount");
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    h.take_log();

    // A route-id callback, as a generated app frame's `go` is: a select
    // that names no fragment of its own.
    h.world.enter(|| runtime_vocabulary::handlers::navigate_anchored("team", || nav.select(&ABOUT, ())));
    h.flush();
    assert_eq!(heard.fragments.borrow().last(), Some(&Some("#team".to_string())), "the URL keeps the anchor");
    let [team] = anchors_named(&h.take_log(), "team")[..] else { panic!("about mounted its anchor") };
    place(&h, page, team, 0.0);
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, TARGET));
    clear_url_sync_service();
}

/// When the navigation moves no navigator (the host swaps screens itself,
/// or the route already shows), the anchor is revealed in place.
#[test]
fn navigate_anchored_without_a_navigator_dispatch_reveals_in_place() {
    let h = Harness::new();
    let el = h.world.enter(|| {
        ui! {
            scroll_view(scroll_padding_top = HEADER) {
                text { "intro" }
                view(anchor = "team", scroll_margin_top = MARGIN)
            }
        }
    });
    let _r = h.mount(el);
    let log = h.take_log();
    let [team] = anchors_named(&log, "team")[..] else { panic!("one anchor") };
    let [page] = scroll_views(&h)[..] else { panic!("one scroller") };
    place(&h, page, team, 0.0);

    let went = Rc::new(std::cell::Cell::new(false));
    let w = went.clone();
    h.world.enter(|| runtime_vocabulary::handlers::navigate_anchored("team", move || w.set(true)));
    assert!(went.get(), "the navigation ran");
    h.run_layout_pass();
    assert_eq!(offset(&h, page), (0.0, TARGET));
}

/// The href of a link to an anchor: the fragment percent-encoded.
#[test]
fn anchor_href_appends_an_encoded_fragment() {
    assert_eq!(runtime_vocabulary::handlers::anchor_href("/about", "team"), "/about#team");
    assert_eq!(runtime_vocabulary::handlers::anchor_href("/", "a team"), "/#a%20team");
}

// ---------------------------------------------------------------------------
// Adaptive screens share the fragment with anchors (BR-42, T-39 of
// docs/specs/4302-adaptive-presentation.md)
// ---------------------------------------------------------------------------

const PROFILE: Route<()> = Route::new("profile", "/settings/profile");

/// Home (with a `team` section) and a presented profile screen with a
/// `photo` section, each in its own scroller.
fn mount_adaptive(h: &Harness, depth: Rc<std::cell::Cell<usize>>) -> Realized<u32> {
    use runtime_vocabulary::builders::view;
    use runtime_vocabulary::prims::{Presentation, Presenter, StackNav};
    let section = |name: &'static str| {
        move |_: ()| {
            ui! {
                scroll_view(scroll_padding_top = HEADER) {
                    view(anchor = name, scroll_margin_top = MARGIN) { text { "section" } }
                }
            }
        }
    };
    let presenter = Presenter::new(|p| view().child(p.outlet()).build()).modal(false);
    let el = stack_navigator(&HOME)
        .screen(HOME, section("team"))
        .screen(PROFILE, section("photo"))
        .present(PROFILE, Presentation::adaptive(presenter))
        .layout(move || {
            let stack = runtime_world::inject::<StackNav>().expect("around the layout");
            let presented = (stack.presented)();
            let depth = depth.clone();
            let _count = runtime_world::effect(move || depth.set(stack.depth.get()));
            view().child(navigator_outlet()).child(presented).build()
        })
        .build();
    h.mount(el)
}

/// The depth, and where the anchor `name` scrolled its own scroller, after a
/// cold launch at `fragment`.
fn launched_at(fragment: &str, name: &str) -> (usize, Option<(f32, f32)>) {
    let h = Harness::new();
    h.shared.splice.set(true);
    runtime_shared::inbound_link::launch(&format!("https://example.com/#{fragment}"));
    let depth: Rc<std::cell::Cell<usize>> = Rc::default();
    let _r = mount_adaptive(&h, depth.clone());
    h.flush();
    let log = h.take_log();
    let scrolled = anchors_named(&log, name).first().map(|&anchor| {
        // Each screen has one scroller, mounted just before its section.
        let scroller = scroll_views(&h).into_iter().filter(|&n| n < anchor).max().expect("a scroller");
        place(&h, scroller, anchor, 0.0);
        h.run_layout_pass();
        offset(&h, scroller)
    });
    (depth.get(), scrolled)
}

#[test]
fn an_anchor_still_scrolls_beside_an_adaptive_route() {
    assert_eq!(launched_at("team", "team"), (1, Some((0.0, TARGET))));
}

#[test]
fn an_unclaimed_fragment_opens_nothing_and_scrolls_nothing() {
    assert_eq!(launched_at("settings", "team"), (1, Some((0.0, 0.0))));
}

#[test]
fn an_adaptive_screen_and_its_anchor_open_together() {
    assert_eq!(launched_at("settings/profile;photo", "photo"), (2, Some((0.0, TARGET))));
}

/// A claimed fragment is a screen: a section that happens to carry its name
/// isn't scrolled to.
#[test]
fn a_claimed_fragment_is_not_an_anchor() {
    assert_eq!(launched_at("settings/profile", "settings/profile").0, 2);
    assert_eq!(launched_at("settings/profile", "team"), (2, Some((0.0, 0.0))));
}
