//! Page metadata through real navigators on the recording host: what the
//! backend is told as screens mount, swap, return from a kept-alive cache,
//! and pop. The ordering rules themselves are unit-tested in
//! `runtime_shared::page_meta`; these prove the navigator and the env host
//! drive them.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::primitives::navigator::Route;
use runtime_shared::{set_page_metadata, PageMetadata};
use runtime_vocabulary::builders::{navigator_outlet, stack_navigator, swap_navigator, text, view};
use runtime_vocabulary::prims::{MountPolicy, NavHandle, StackRetention};

const HOME: Route<()> = Route::new("home", "/");
const ABOUT: Route<()> = Route::new("about", "/about");

fn titled(title: &'static str) -> impl Fn(()) -> runtime_scene::Element + 'static {
    move |_| {
        set_page_metadata(PageMetadata { title: Some(title.into()), ..Default::default() });
        view().child(text().content(title)).build()
    }
}

/// The titles the backend was handed, in order.
fn titles(h: &Harness) -> Vec<String> {
    h.take_log()
        .into_iter()
        .filter_map(|l| l.strip_prefix("set_page_metadata ").map(str::to_owned))
        .collect()
}

fn harness() -> Harness {
    runtime_shared::page_meta::reset_for_tests();
    let h = Harness::new();
    h.record_all();
    runtime_vocabulary::backend::install_env_services(&h.backend);
    h
}

fn handle_slot() -> (Rc<RefCell<Option<NavHandle>>>, impl Fn(NavHandle) + 'static) {
    let slot: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
    let s = slot.clone();
    (slot, move |h| *s.borrow_mut() = Some(h))
}

fn swap(policy: MountPolicy, on_handle: impl Fn(NavHandle) + 'static) -> runtime_scene::Element {
    swap_navigator(&HOME)
        .screen(HOME, titled("Home"))
        .screen(ABOUT, titled("About"))
        .mount_policy(policy)
        .layout(|| view().child(navigator_outlet()).build())
        .on_handle(on_handle)
        .build()
}

#[test]
fn initial_screen_title_reaches_the_backend() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let (_slot, on) = handle_slot();
        let _r = realize(&h.backend, &h.registry, swap(MountPolicy::LazyDisposing, on));
        assert_eq!(titles(&h), vec![r#"Some("Home")"#]);
    });
}

#[test]
fn regression_swap_navigation_updates_the_title() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let (slot, on) = handle_slot();
        let _r = realize(&h.backend, &h.registry, swap(MountPolicy::LazyDisposing, on));
        let nav = slot.borrow_mut().take().unwrap();
        h.take_log();
        nav.select(&ABOUT, ());
        world.flush();
        assert_eq!(titles(&h).last().map(String::as_str), Some(r#"Some("About")"#));
        nav.select(&HOME, ());
        world.flush();
        assert_eq!(titles(&h).last().map(String::as_str), Some(r#"Some("Home")"#));
    });
}

#[test]
fn regression_returning_to_a_kept_alive_screen_restores_its_title() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let (slot, on) = handle_slot();
        let _r = realize(&h.backend, &h.registry, swap(MountPolicy::LazyPersistent, on));
        let nav = slot.borrow_mut().take().unwrap();
        nav.select(&ABOUT, ());
        world.flush();
        h.take_log();
        // Home is still mounted: it is shown again without a rebuild.
        nav.select(&HOME, ());
        world.flush();
        assert_eq!(titles(&h), vec![r#"Some("Home")"#]);
    });
}

#[test]
fn regression_stack_pop_restores_the_revealed_screens_title() {
    let h = harness();
    let world = h.world.clone();
    world.enter(|| {
        let (slot, on) = handle_slot();
        let el = stack_navigator(&HOME)
            .screen(HOME, titled("Home"))
            .screen(ABOUT, titled("About"))
            .retention(StackRetention::Retain)
            .layout(|| view().child(navigator_outlet()).build())
            .on_handle(on)
            .build();
        let _r = realize(&h.backend, &h.registry, el);
        let nav = slot.borrow_mut().take().unwrap();
        nav.push(&ABOUT, ());
        world.flush();
        assert_eq!(titles(&h).last().map(String::as_str), Some(r#"Some("About")"#));
        nav.pop();
        world.flush();
        assert_eq!(titles(&h), vec![r#"Some("Home")"#]);
    });
}
