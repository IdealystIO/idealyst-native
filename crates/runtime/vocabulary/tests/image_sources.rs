//! `image` with responsive sources, loading hints and an intrinsic size
//! (#3859), through the mount handler against the host mock.
//!
//! Two backend postures matter, and the mock plays both:
//!
//! - A backend that shows one file (every native one,
//!   `picks_image_candidates` false): the handler picks the candidate for
//!   the shown width times the display scale and sends it as the `src`,
//!   picking again when the viewport, the scale or the set changes, and
//!   sending only a pick that changed (a resize must not reload the image).
//! - A browser (web, SSR; `picks_image_candidates` true): the whole set
//!   goes to the backend as hints with the `src`, and the browser picks.
//!
//! The intrinsic size goes to every backend as a hint (the shared layout
//! reserves the space; `runtime-layout`'s `image_size_hint` tests cover
//! what it does there).

use host_mock::Harness;
use runtime_shared::{FetchPriority, ImageLoading, ImageSize, ImageSrcSet, ViewportSize};
use runtime_vocabulary::builders::image;
use runtime_vocabulary::viewport::viewport_ctx;
use runtime_world::signal;

const SRC: &str = "https://img.test/photo-400.jpg";

fn widths() -> ImageSrcSet {
    ImageSrcSet::new()
        .width("https://img.test/photo-400.jpg", 400)
        .width("https://img.test/photo-800.jpg", 800)
        .width("https://img.test/photo-1600.jpg", 1600)
}

/// A harness whose world viewport is `width` wide at `scale`.
fn harness(width: f32, scale: f32) -> Harness {
    let h = Harness::new();
    h.world.enter(|| {
        let vp = viewport_ctx();
        vp.set(ViewportSize::new(width, 800.0));
        vp.set_scale(scale);
    });
    h.flush();
    h
}

fn set_viewport(h: &Harness, width: f32) {
    h.world.enter(|| viewport_ctx().set(ViewportSize::new(width, 800.0)));
    h.flush();
}

fn set_scale(h: &Harness, scale: f32) {
    h.world.enter(|| viewport_ctx().set_scale(scale));
    h.flush();
}

// Each test holds the `Realized` `h.mount` returns: dropping it disposes
// the image's scope, and with it the effects that re-pick.

fn lines_with(h: &Harness, needle: &str) -> Vec<String> {
    h.take_log().into_iter().filter(|l| l.contains(needle)).collect()
}

#[test]
fn a_native_backend_shows_the_candidate_for_the_width_times_the_scale() {
    // 400 wide (no `sizes`: the slot is the viewport) at 2x wants 800
    // image pixels.
    let h = harness(400.0, 2.0);
    let _mounted = h.mount(image().src(SRC).srcset(widths()).build());
    h.flush();
    let log = h.take_log();
    assert!(
        log.iter().any(|l| l == "create n0 image \"https://img.test/photo-800.jpg\""),
        "created with the pick: {log:#?}"
    );
    assert!(
        !log.iter().any(|l| l.contains("image_hints")),
        "a native backend never gets the srcset (it was picked for it): {log:#?}"
    );
    assert!(
        !log.iter().any(|l| l.starts_with("update_image_src")),
        "the pick the node was created with is not sent again: {log:#?}"
    );
}

#[test]
fn sizes_narrows_the_slot_the_pick_is_made_for() {
    // 1000 wide, but `sizes` says 40vw above 900px: a 400px slot at 2x.
    let h = harness(1000.0, 2.0);
    let _mounted = h.mount(image().src(SRC).srcset(widths().sizes("(min-width: 900px) 40vw, 100vw")).build());
    h.flush();
    assert_eq!(
        lines_with(&h, "create n0"),
        ["create n0 image \"https://img.test/photo-800.jpg\""]
    );
}

#[test]
fn a_scale_change_picks_again_and_a_repeat_sends_nothing() {
    let h = harness(400.0, 1.0);
    let _mounted = h.mount(image().src(SRC).srcset(widths()).build());
    h.flush();
    assert_eq!(lines_with(&h, "create n0"), ["create n0 image \"https://img.test/photo-400.jpg\""]);

    // Dragged to a 2x screen.
    set_scale(&h, 2.0);
    assert_eq!(
        lines_with(&h, "update_image_src"),
        ["update_image_src n0 \"https://img.test/photo-800.jpg\""]
    );

    set_scale(&h, 2.0);
    assert!(lines_with(&h, "update_image_src").is_empty(), "the same scale again changes nothing");
}

#[test]
fn a_resize_that_keeps_the_pick_does_not_reload_the_image() {
    // Density candidates don't depend on the width at all.
    let set = ImageSrcSet::new()
        .density("https://img.test/logo.png", 1.0)
        .density("https://img.test/logo@2x.png", 2.0);
    let h = harness(400.0, 2.0);
    let _mounted = h.mount(image().src("https://img.test/logo.png").srcset(set).build());
    h.flush();
    assert_eq!(lines_with(&h, "create n0"), ["create n0 image \"https://img.test/logo@2x.png\""]);

    set_viewport(&h, 900.0);
    set_viewport(&h, 320.0);
    assert!(
        lines_with(&h, "update_image_src").is_empty(),
        "resizing past a pick that stays the same must send no src"
    );
}

#[test]
fn a_resize_that_changes_the_pick_sends_the_new_file() {
    let h = harness(400.0, 1.0);
    let _mounted = h.mount(image().src(SRC).srcset(widths()).build());
    h.flush();
    h.take_log();
    set_viewport(&h, 1200.0);
    assert_eq!(
        lines_with(&h, "update_image_src"),
        ["update_image_src n0 \"https://img.test/photo-1600.jpg\""]
    );
}

#[test]
fn a_live_srcset_picks_again_when_it_changes() {
    let h = harness(400.0, 1.0);
    let set = h.world.enter(|| signal(widths()));
    let _mounted = h.mount(image().src(SRC).srcset(set).build());
    h.flush();
    h.take_log();
    h.world.enter(|| {
        set.set(ImageSrcSet::new().width("https://img.test/other-400.jpg", 400));
    });
    h.flush();
    assert_eq!(
        lines_with(&h, "update_image_src"),
        ["update_image_src n0 \"https://img.test/other-400.jpg\""]
    );
}

#[test]
fn a_browser_gets_the_whole_set_and_every_hint_at_creation() {
    let h = harness(400.0, 2.0);
    h.shared.picks_image_candidates.set(true);
    let _mounted = h.mount(
        image()
            .src(SRC)
            .srcset(widths().sizes("50vw"))
            .loading(ImageLoading::Lazy)
            .fetch_priority(FetchPriority::High)
            .intrinsic_size((1600, 900))
            .build(),
    );
    h.flush();
    let log = h.take_log();
    let create = log.iter().position(|l| l == &format!("create n0 image {SRC:?}"));
    let hints = log.iter().position(|l| {
        l == "image_hints n0 \"https://img.test/photo-400.jpg 400w, https://img.test/photo-800.jpg 800w, \
https://img.test/photo-1600.jpg 1600w\" sizes=\"50vw\" Lazy High 1600x900"
    });
    assert!(create.is_some() && hints.is_some(), "the src stays, the set goes as hints: {log:#?}");
    assert!(
        !log.iter().any(|l| l.starts_with("update_image_src") && !l.contains(SRC)),
        "a browser is never sent a pick: {log:#?}"
    );
}

#[test]
fn a_native_backend_still_gets_the_intrinsic_size() {
    let h = harness(400.0, 1.0);
    let _mounted = h.mount(image().src(SRC).intrinsic_size(ImageSize::new(640.0, 480.0)).build());
    h.flush();
    assert_eq!(lines_with(&h, "image_hints"), ["image_hints n0 - Eager Auto 640x480"]);
}

#[test]
fn a_live_intrinsic_size_is_sent_again_only_when_it_changes() {
    let h = harness(400.0, 1.0);
    let size = h.world.enter(|| signal(ImageSize::new(640.0, 480.0)));
    let _mounted = h.mount(image().src(SRC).intrinsic_size(size).build());
    h.flush();
    assert_eq!(lines_with(&h, "image_hints"), ["image_hints n0 - Eager Auto 640x480"]);

    h.world.enter(|| size.set(ImageSize::new(800.0, 600.0)));
    h.flush();
    assert_eq!(lines_with(&h, "image_hints"), ["image_hints n0 - Eager Auto 800x600"]);
}

#[test]
fn an_image_without_hints_takes_the_plain_path() {
    let h = harness(400.0, 1.0);
    let _mounted = h.mount(image().src(SRC).build());
    h.flush();
    assert!(lines_with(&h, "image_hints").is_empty());
}

#[test]
fn a_live_alt_is_swapped_in_place() {
    let h = harness(400.0, 1.0);
    h.record_all();
    let alt = h.world.enter(|| signal(String::from("A photo")));
    let _mounted = h.mount(image().src(SRC).alt(alt).build());
    h.flush();
    h.take_log();
    h.world.enter(|| alt.set(String::from("The same photo, described better")));
    h.flush();
    assert_eq!(
        lines_with(&h, "update_image_alt"),
        ["update_image_alt n0 Some(\"The same photo, described better\")"]
    );
}
