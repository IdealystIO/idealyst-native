//! Per-primitive reactive-prop plumbing (icon data, image alt/src, link
//! url, activity-indicator size, text-input secure, `preserves_focus`,
//! text-input `on_blur`).
//!
//! Each reactive prop pins the same **triple**:
//!
//! 1. a **live** source pushes the in-place `update_*` on change, and does
//!    NOT rebuild the node;
//! 2. a **static** source installs **no effect at all** — mount emits the
//!    create and nothing else;
//! 3. the binding effect is **freed with the scope** — after teardown the
//!    source can be written without reaching the (released) backend, and
//!    the closure itself is dropped.
//!
//! `vocab.rs::{const,dyn}_button_label_*` covers the button label;
//! `caps_conformance.rs` only proves the caps are *callable*. Halves 2 and
//! 3 are the ones that
//! regress silently: a spurious effect install costs a wasted subscription
//! and an extra mount-time backend call that no op-log golden covers (the
//! goldens record what the handlers DO emit, not what they must not), and a
//! leaked effect keeps firing into a released node — neither turns any
//! other test red.
//!
//! Mechanism note (why half 2 is a real contract, not an accident):
//! `handlers::bind_dyn` installs nothing for `Value::Const` because
//! `create_*` already consumed the initial value, while
//! `handlers::bind_value` applies once even for `Const` (the props whose
//! `create_*` does NOT take them — image `src`, controlled `value`
//! write-backs). These tests pin which prop is on which side.
//!
//! Half 3 is asserted two ways: behaviourally (no further backend op) and
//! structurally (a `Weak` probe on an `Rc` moved into the source closure
//! upgrades to `None`, so the closure — and therefore the effect slot —
//! really was freed, not merely left inert). The world kernel has no
//! slot-census API, and the `Weak` probe is the stronger statement anyway
//! (it proves the captured state died, not just that a counter moved).

use std::rc::{Rc, Weak};

use host_mock::Harness;
// Paths are spelled `runtime_shared::…` (the permanent substrate the
// vocabulary depends on directly), not through any re-export.
use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
use runtime_shared::primitives::icon::IconData;
use runtime_shared::primitives::text_input::{BlurOutcome, KeyboardKind};
use runtime_shared::{Color, FillRule};
use runtime_scene::realize;
use runtime_vocabulary::builders::{
    activity_indicator, icon, image, link, pressable, text_area, text_input, view,
};
use runtime_world::signal;

// ===========================================================================
// Harness helpers
// ===========================================================================

/// host-mock records the in-place `update_*` family at the VERBOSE tier
/// (they are not part of the core structural op set), so every test here
/// opts in.
fn harness() -> Harness {
    let h = Harness::new();
    h.record_all();
    h
}

/// Ops in the log whose name is `op` (the log lines start with the op
/// name, so a prefix match is exact for these).
fn ops_named(log: &[String], op: &str) -> Vec<String> {
    log.iter()
        .filter(|l| l.starts_with(op))
        .cloned()
        .collect::<Vec<_>>()
}

/// A liveness probe for a value moved into a reactive source closure:
/// while the binding effect lives, `upgrade()` is `Some`; once the effect
/// slot is freed the closure — and this `Rc` with it — is dropped.
fn probe() -> (Rc<()>, Weak<()>) {
    let keep = Rc::new(());
    let weak = Rc::downgrade(&keep);
    (keep, weak)
}

const GLYPH_A: IconData = IconData {
    view_box: (24, 24),
    paths: &["M1 1"],
    fill_rule: FillRule::NonZero,
    filled: false,
};
const GLYPH_B: IconData = IconData {
    view_box: (24, 24),
    paths: &["M9 9"],
    fill_rule: FillRule::NonZero,
    filled: false,
};

// ===========================================================================
// icon `data`
// ===========================================================================

#[test]
fn reactive_icon_data_swaps_glyph_in_place_without_rebuild() {
    let h = harness();
    let world = h.world.clone();
    let (realized, toggled) = world.enter(|| {
        let toggled = signal(false);
        let realized = realize(
            &h.backend,
            &h.registry,
            icon()
                .data_dyn(move || if toggled.get() { GLYPH_B } else { GLYPH_A })
                .build(),
        );
        (realized, toggled)
    });
    h.take_log();

    toggled.set(true);
    world.flush();
    let log = h.take_log();
    assert_eq!(
        ops_named(&log, "update_icon_data"),
        vec![format!("update_icon_data n0 {:?}", GLYPH_B.paths)],
        "flipping the data source pushes the new glyph in place: {log:?}"
    );
    assert!(
        ops_named(&log, "create").is_empty(),
        "the icon node must NOT be rebuilt: {log:?}"
    );
    drop(realized);
}

#[test]
fn static_icon_data_installs_no_update_effect() {
    let h = harness();
    let realized = h
        .world
        .enter(|| realize(&h.backend, &h.registry, icon().data(GLYPH_A).build()));
    let log = h.take_log();
    assert!(
        ops_named(&log, "update_icon_data").is_empty(),
        "a static glyph is consumed by create_icon — no update effect: {log:?}"
    );
    // And nothing can make it fire later, because nothing subscribed.
    h.world.flush();
    assert!(h.take_log().is_empty(), "no post-mount work for a static glyph");
    drop(realized);
}

#[test]
fn reactive_icon_data_effect_is_freed_on_teardown() {
    let h = harness();
    let world = h.world.clone();
    let (keep, weak) = probe();
    let (realized, toggled) = world.enter(|| {
        let toggled = signal(false);
        let realized = realize(
            &h.backend,
            &h.registry,
            icon()
                .data_dyn(move || {
                    let _hold = &keep;
                    if toggled.get() {
                        GLYPH_B
                    } else {
                        GLYPH_A
                    }
                })
                .build(),
        );
        (realized, toggled)
    });
    assert!(weak.upgrade().is_some(), "the source closure is alive while mounted");
    h.take_log();

    drop(realized);
    assert!(
        weak.upgrade().is_none(),
        "dropping the realized subtree must free the binding effect (and its closure)"
    );

    toggled.set(true);
    world.flush();
    assert!(
        ops_named(&h.take_log(), "update_icon_data").is_empty(),
        "after teardown the freed effect must not reach the released node"
    );
}

// ===========================================================================
// image `alt`
// ===========================================================================

#[test]
fn reactive_image_alt_updates_in_place_without_rebuild() {
    let h = harness();
    let world = h.world.clone();
    let (realized, label) = world.enter(|| {
        let label = signal(String::from("first"));
        let realized = realize(
            &h.backend,
            &h.registry,
            image()
                .src("a.png")
                .alt_dyn(move || Some(label.get()))
                .build(),
        );
        (realized, label)
    });
    h.take_log();

    label.set("second".to_string());
    world.flush();
    let log = h.take_log();
    assert_eq!(
        ops_named(&log, "update_image_alt"),
        vec!["update_image_alt n0 Some(\"second\")".to_string()],
        "a live alt swaps the label in place: {log:?}"
    );
    assert!(
        ops_named(&log, "create").is_empty(),
        "the image node must NOT be rebuilt: {log:?}"
    );
    drop(realized);
}

#[test]
fn static_image_alt_installs_no_update_effect() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            image().src("a.png").alt("fixed").build(),
        )
    });
    let log = h.take_log();
    assert!(
        ops_named(&log, "update_image_alt").is_empty(),
        "a static alt is consumed by create_image — no update effect: {log:?}"
    );
    // `src` is on the other side of the bind_value/bind_dyn line: its
    // initial value is NOT consumed by create_image, so mount applies it
    // once even when static.
    assert_eq!(
        ops_named(&log, "update_image_src"),
        vec!["update_image_src n0 \"a.png\"".to_string()],
        "static src still applies once at mount: {log:?}"
    );
    drop(realized);
}

#[test]
fn reactive_image_alt_effect_is_freed_on_teardown() {
    let h = harness();
    let world = h.world.clone();
    let (keep, weak) = probe();
    let (realized, label) = world.enter(|| {
        let label = signal(String::from("first"));
        let realized = realize(
            &h.backend,
            &h.registry,
            image()
                .src("a.png")
                .alt_dyn(move || {
                    let _hold = &keep;
                    Some(label.get())
                })
                .build(),
        );
        (realized, label)
    });
    h.take_log();

    drop(realized);
    assert!(weak.upgrade().is_none(), "alt binding closure freed with the scope");
    label.set("second".to_string());
    world.flush();
    assert!(
        ops_named(&h.take_log(), "update_image_alt").is_empty(),
        "after teardown the alt effect must not fire"
    );
}

// ===========================================================================
// link `url`
// ===========================================================================

#[test]
fn reactive_link_url_updates_in_place_without_rebuild() {
    let h = harness();
    let world = h.world.clone();
    let (realized, url) = world.enter(|| {
        let url = signal(String::from("/one"));
        let realized = realize(
            &h.backend,
            &h.registry,
            // `on_activate` is required for a non-external link (the
            // handler refuses a silently-dead link); the assertion is on
            // the url binding.
            link().url(move || url.get()).on_activate(|| {}).build(),
        );
        (realized, url)
    });
    // The Dyn binding's first fire lands at mount.
    assert_eq!(
        ops_named(&h.take_log(), "update_link_url"),
        vec!["update_link_url n0 \"/one\"".to_string()],
        "the Dyn url binding re-applies at mount"
    );

    url.set("/two".to_string());
    world.flush();
    let log = h.take_log();
    assert_eq!(
        ops_named(&log, "update_link_url"),
        vec!["update_link_url n0 \"/two\"".to_string()],
        "a live url swaps the href in place: {log:?}"
    );
    assert!(
        ops_named(&log, "create").is_empty(),
        "the link node must NOT be rebuilt: {log:?}"
    );
    drop(realized);
}

#[test]
fn static_link_url_installs_no_update_effect() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            link().url("/fixed").on_activate(|| {}).build(),
        )
    });
    let log = h.take_log();
    assert!(
        ops_named(&log, "update_link_url").is_empty(),
        "a static url is consumed by create_link — no update effect: {log:?}"
    );
    drop(realized);
}

#[test]
fn reactive_link_url_effect_is_freed_on_teardown() {
    let h = harness();
    let world = h.world.clone();
    let (keep, weak) = probe();
    let (realized, url) = world.enter(|| {
        let url = signal(String::from("/one"));
        let realized = realize(
            &h.backend,
            &h.registry,
            link()
                .url(move || {
                    let _hold = &keep;
                    url.get()
                })
                .on_activate(|| {})
                .build(),
        );
        (realized, url)
    });
    h.take_log();

    drop(realized);
    assert!(weak.upgrade().is_none(), "url binding closure freed with the scope");
    url.set("/two".to_string());
    world.flush();
    assert!(
        ops_named(&h.take_log(), "update_link_url").is_empty(),
        "after teardown the url effect must not fire"
    );
}

// ===========================================================================
// activity_indicator `size`
// ===========================================================================

#[test]
fn reactive_activity_indicator_size_resizes_in_place_without_rebuild() {
    let h = harness();
    let world = h.world.clone();
    let (realized, big) = world.enter(|| {
        let big = signal(false);
        let realized = realize(
            &h.backend,
            &h.registry,
            activity_indicator()
                .size_dyn(move || {
                    if big.get() {
                        ActivityIndicatorSize::Large
                    } else {
                        ActivityIndicatorSize::Small
                    }
                })
                .build(),
        );
        (realized, big)
    });
    h.take_log();

    big.set(true);
    world.flush();
    let log = h.take_log();
    assert_eq!(
        ops_named(&log, "update_activity_indicator_size"),
        vec!["update_activity_indicator_size n0 Large".to_string()],
        "a live size resizes the spinner in place: {log:?}"
    );
    assert!(
        ops_named(&log, "create").is_empty(),
        "the spinner must NOT be rebuilt: {log:?}"
    );
    drop(realized);
}

#[test]
fn static_activity_indicator_size_installs_no_update_effect() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            activity_indicator()
                .size(ActivityIndicatorSize::Large)
                .build(),
        )
    });
    let log = h.take_log();
    assert!(
        ops_named(&log, "update_activity_indicator_size").is_empty(),
        "a static size is consumed by create_activity_indicator: {log:?}"
    );
    drop(realized);
}

#[test]
fn reactive_activity_indicator_size_effect_is_freed_on_teardown() {
    let h = harness();
    let world = h.world.clone();
    let (keep, weak) = probe();
    let (realized, big) = world.enter(|| {
        let big = signal(false);
        let realized = realize(
            &h.backend,
            &h.registry,
            activity_indicator()
                .size_dyn(move || {
                    let _hold = &keep;
                    if big.get() {
                        ActivityIndicatorSize::Large
                    } else {
                        ActivityIndicatorSize::Small
                    }
                })
                .build(),
        );
        (realized, big)
    });
    h.take_log();

    drop(realized);
    assert!(weak.upgrade().is_none(), "size binding closure freed with the scope");
    big.set(true);
    world.flush();
    assert!(
        ops_named(&h.take_log(), "update_activity_indicator_size").is_empty(),
        "after teardown the size effect must not fire"
    );
}

// ===========================================================================
// text_input `secure` + `placeholder`
// ===========================================================================

#[test]
fn reactive_text_input_secure_toggles_in_place_without_rebuild() {
    let h = harness();
    let world = h.world.clone();
    let (realized, masked) = world.enter(|| {
        let masked = signal(true);
        let realized = realize(
            &h.backend,
            &h.registry,
            text_input()
                .value("hunter2")
                .secure(move || masked.get())
                .build(),
        );
        (realized, masked)
    });
    // Dyn secure re-applies at mount.
    assert_eq!(
        ops_named(&h.take_log(), "update_text_input_secure"),
        vec!["update_text_input_secure n0 true".to_string()],
    );

    masked.set(false);
    world.flush();
    let log = h.take_log();
    assert_eq!(
        ops_named(&log, "update_text_input_secure"),
        vec!["update_text_input_secure n0 false".to_string()],
        "the mask toggles in place: {log:?}"
    );
    // The whole point of in-place: the typed text survives a mask toggle
    // because the input is never recreated.
    assert!(
        ops_named(&log, "create").is_empty(),
        "the input must NOT be rebuilt (that would drop the typed value): {log:?}"
    );
    drop(realized);
}

#[test]
fn static_text_input_secure_installs_no_toggle_effect() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            text_input().value("hunter2").secure(true).build(),
        )
    });
    let log = h.take_log();
    assert!(
        ops_named(&log, "update_text_input_secure").is_empty(),
        "a static mask is consumed by create_text_input: {log:?}"
    );
    drop(realized);
}

#[test]
fn reactive_text_input_secure_effect_is_freed_on_teardown() {
    let h = harness();
    let world = h.world.clone();
    let (keep, weak) = probe();
    let (realized, masked) = world.enter(|| {
        let masked = signal(true);
        let realized = realize(
            &h.backend,
            &h.registry,
            text_input()
                .value("hunter2")
                .secure(move || {
                    let _hold = &keep;
                    masked.get()
                })
                .build(),
        );
        (realized, masked)
    });
    h.take_log();

    drop(realized);
    assert!(weak.upgrade().is_none(), "secure binding closure freed with the scope");
    masked.set(false);
    world.flush();
    assert!(
        ops_named(&h.take_log(), "update_text_input_secure").is_empty(),
        "after teardown the secure effect must not fire"
    );
}

// ===========================================================================
// text_input `keyboard` (soft-keyboard hint)
// ===========================================================================

/// REGRESSION: `text_input` had no keyboard hint, so an email field opened
/// the default soft keyboard and a phone field got no digit pad. A static
/// kind reaches the backend as exactly one `update_text_input_keyboard`,
/// right after the create — before the style/focus wiring, and before
/// `autofocus` can raise the keyboard (iOS would need a reload to swap a
/// keyboard that is already up).
#[test]
fn regression_static_text_input_keyboard_reaches_backend_once_after_create() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            text_input()
                .value("a@b.c")
                .keyboard(KeyboardKind::Email)
                .autofocus(true)
                .build(),
        )
    });
    h.world.flush();
    let log = h.take_log();
    assert_eq!(
        ops_named(&log, "update_text_input_keyboard"),
        vec!["update_text_input_keyboard n0 Email".to_string()],
        "{log:?}"
    );
    let create = log.iter().position(|l| l == "create n0 text_input").expect("created");
    let kb = log.iter().position(|l| l.starts_with("update_text_input_keyboard")).unwrap();
    assert_eq!(kb, create + 1, "the hint lands right after the create: {log:?}");
    drop(realized);
}

/// `Default` is what every backend creates with, so a static `Default`
/// (the builder's default) makes no backend call and installs no effect.
#[test]
fn static_default_text_input_keyboard_makes_no_backend_call() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(&h.backend, &h.registry, text_input().value("x").build())
    });
    let log = h.take_log();
    assert!(ops_named(&log, "update_text_input_keyboard").is_empty(), "{log:?}");
    drop(realized);
}

#[test]
fn reactive_text_input_keyboard_updates_in_place_without_rebuild() {
    let h = harness();
    let world = h.world.clone();
    let (realized, kind) = world.enter(|| {
        let kind = signal(KeyboardKind::Default);
        let realized = realize(
            &h.backend,
            &h.registry,
            text_input().value("5").keyboard_dyn(move || kind.get()).build(),
        );
        (realized, kind)
    });
    // A live kind applies its initial value at mount (even `Default` — the
    // effect can't know the backend's create-time state is the same).
    assert_eq!(
        ops_named(&h.take_log(), "update_text_input_keyboard"),
        vec!["update_text_input_keyboard n0 Default".to_string()],
    );
    kind.set(KeyboardKind::Decimal);
    world.flush();
    let log = h.take_log();
    assert_eq!(
        ops_named(&log, "update_text_input_keyboard"),
        vec!["update_text_input_keyboard n0 Decimal".to_string()],
        "{log:?}"
    );
    assert!(ops_named(&log, "create").is_empty(), "no rebuild: {log:?}");
    drop(realized);
}

#[test]
fn reactive_text_input_keyboard_effect_is_freed_on_teardown() {
    let h = harness();
    let world = h.world.clone();
    let (keep, weak) = probe();
    let (realized, kind) = world.enter(|| {
        let kind = signal(KeyboardKind::Phone);
        let realized = realize(
            &h.backend,
            &h.registry,
            text_input()
                .keyboard_dyn(move || {
                    let _hold = &keep;
                    kind.get()
                })
                .build(),
        );
        (realized, kind)
    });
    h.take_log();
    drop(realized);
    assert!(weak.upgrade().is_none(), "keyboard binding closure freed with the scope");
    kind.set(KeyboardKind::Url);
    world.flush();
    assert!(
        ops_named(&h.take_log(), "update_text_input_keyboard").is_empty(),
        "after teardown the keyboard effect must not fire"
    );
}

/// A static content sensitivity reaches the backend once, before the style
/// and focus wiring (the node is not in a window yet, so a capture never
/// sees the default); `Auto` makes no call; a live one re-applies in place
/// and goes with its scope.
#[test]
fn text_input_content_sensitivity_reaches_the_backend() {
    use runtime_shared::primitives::text_input::ContentSensitivity as S;
    const OP: &str = "update_text_input_content_sensitivity";
    let h = harness();
    let world = h.world.clone();
    let (realized, live) = world.enter(|| {
        let live = signal(S::Auto);
        let tree = view()
            .child(text_input().secure(true).content_sensitivity(S::NotSensitive).autofocus(true))
            .child(text_input().secure(true))
            .child(text_input().content_sensitivity_dyn(move || live.get()))
            .build();
        (realize(&h.backend, &h.registry, tree), live)
    });
    let log = h.take_log();
    let ops = ops_named(&log, OP);
    assert_eq!(ops.len(), 2, "{log:?}");
    assert!(ops[0].ends_with(" NotSensitive") && ops[1].ends_with(" Auto"), "{ops:?}");
    let create = log.iter().position(|l| l.ends_with(" text_input")).expect("created");
    let applied = log.iter().position(|l| l.starts_with(OP)).unwrap();
    assert_eq!(applied, create + 1, "right after the create: {log:?}");

    live.set(S::Sensitive);
    world.flush();
    let log = h.take_log();
    let ops = ops_named(&log, OP);
    assert!(ops.len() == 1 && ops[0].ends_with(" Sensitive"), "{ops:?}");
    assert!(ops_named(&log, "create").is_empty(), "no rebuild: {log:?}");

    drop(realized);
    live.set(S::Auto);
    world.flush();
    assert!(ops_named(&h.take_log(), OP).is_empty(), "gone with the scope");
}

/// A text area's return key goes through the same backend seam as a text
/// input's: a static one right after the create, `Default` no call, a live
/// one re-applied in place and gone with its scope.
#[test]
fn text_area_return_key_reaches_the_backend() {
    use runtime_shared::primitives::text_input::ReturnKey as K;
    use runtime_vocabulary::glue::primitives::text_area::text_area as glue_text_area;
    use runtime_vocabulary::glue::IntoElement;
    const OP: &str = "update_text_input_return_key";
    let h = harness();
    let world = h.world.clone();
    let (realized, live) = world.enter(|| {
        let live = signal(K::Default);
        let tree = view()
            .child(text_area().return_key(K::Send).build())
            .child(text_area().build())
            .child(text_area().return_key_dyn(move || live.get()).build())
            // The `ui!` path: `text_area(return_key = …)` is the glue setter.
            .child(glue_text_area(String::new(), |_| {}).return_key(K::Go).into_element())
            .build();
        (realize(&h.backend, &h.registry, tree), live)
    });
    let log = h.take_log();
    let ops = ops_named(&log, OP);
    assert_eq!(ops.len(), 3, "Send, the live Default, and Go: {log:?}");
    assert!(ops[0].ends_with(" Send") && ops[1].ends_with(" Default") && ops[2].ends_with(" Go"), "{ops:?}");
    let create = log.iter().position(|l| l.contains(" text_area wrap=")).expect("created");
    let applied = log.iter().position(|l| l.starts_with(OP)).unwrap();
    assert_eq!(applied, create + 1, "right after the create: {log:?}");

    live.set(K::Send);
    world.flush();
    let log = h.take_log();
    let ops = ops_named(&log, OP);
    assert!(ops.len() == 1 && ops[0].ends_with(" Send"), "{ops:?}");
    assert!(ops_named(&log, "create").is_empty(), "no rebuild: {log:?}");

    drop(realized);
    live.set(K::Done);
    world.flush();
    assert!(ops_named(&h.take_log(), OP).is_empty(), "gone with the scope");
}

/// A static return key reaches the backend once, right after the create
/// (before anything can focus the field); `Default` makes no call; a live
/// one re-applies in place and goes with its scope.
#[test]
fn text_input_return_key_reaches_the_backend() {
    use runtime_shared::primitives::text_input::ReturnKey as K;
    const OP: &str = "update_text_input_return_key";
    let h = harness();
    let world = h.world.clone();
    let (realized, live) = world.enter(|| {
        let live = signal(K::Next);
        let tree = view()
            .child(text_input().return_key(K::Go).autofocus(true))
            .child(text_input())
            .child(text_input().return_key_dyn(move || live.get()))
            .build();
        (realize(&h.backend, &h.registry, tree), live)
    });
    let log = h.take_log();
    let ops = ops_named(&log, OP);
    assert_eq!(ops.len(), 2, "{log:?}");
    assert!(ops[0].ends_with(" Go") && ops[1].ends_with(" Next"), "{ops:?}");
    let create = log.iter().position(|l| l.ends_with(" text_input")).expect("created");
    let applied = log.iter().position(|l| l.starts_with(OP)).unwrap();
    assert!(applied > create, "after the create: {log:?}");
    let focus = log.iter().position(|l| l.contains("focus_text_input"));
    if let Some(focus) = focus {
        assert!(applied < focus, "before the autofocus: {log:?}");
    }

    live.set(K::Send);
    world.flush();
    let log = h.take_log();
    let ops = ops_named(&log, OP);
    assert!(ops.len() == 1 && ops[0].ends_with(" Send"), "{ops:?}");
    assert!(ops_named(&log, "create").is_empty(), "no rebuild: {log:?}");

    drop(realized);
    live.set(K::Done);
    world.flush();
    assert!(ops_named(&h.take_log(), OP).is_empty(), "gone with the scope");
}

/// The author surface: `ui!`'s `keyboard = …` lowers to the glue setter,
/// which takes a plain kind or a live source (`Signal`) through
/// `Into<Reactive<KeyboardKind>>`.
#[test]
fn glue_text_input_keyboard_accepts_plain_and_live_sources() {
    use runtime_vocabulary::glue::primitives::text_input::text_input as glue_text_input;
    use runtime_vocabulary::glue::IntoElement;
    let h = harness();
    let world = h.world.clone();
    let (realized, kind) = world.enter(|| {
        let kind = signal(KeyboardKind::Email);
        let tree = view()
            .child(
                glue_text_input(String::new(), |_| {})
                    .keyboard(KeyboardKind::Phone)
                    .into_element(),
            )
            .child(glue_text_input(String::new(), |_| {}).keyboard(kind).into_element())
            .build();
        (realize(&h.backend, &h.registry, tree), kind)
    });
    let ops = ops_named(&h.take_log(), "update_text_input_keyboard");
    assert_eq!(ops.len(), 2, "{ops:?}");
    assert!(ops[0].ends_with(" Phone") && ops[1].ends_with(" Email"), "{ops:?}");
    kind.set(KeyboardKind::Number);
    world.flush();
    let ops = ops_named(&h.take_log(), "update_text_input_keyboard");
    assert_eq!(ops.len(), 1, "only the live field re-applies: {ops:?}");
    assert!(ops[0].ends_with(" Number"), "{ops:?}");
    drop(realized);
}

#[test]
fn reactive_text_input_placeholder_updates_in_place_without_rebuild() {
    let h = harness();
    let world = h.world.clone();
    let (realized, hint) = world.enter(|| {
        let hint = signal(String::from("email"));
        let realized = realize(
            &h.backend,
            &h.registry,
            text_input().placeholder_dyn(move || Some(hint.get())).build(),
        );
        (realized, hint)
    });
    h.take_log();

    hint.set("e-mail address".to_string());
    world.flush();
    let log = h.take_log();
    assert_eq!(
        ops_named(&log, "update_text_input_placeholder"),
        vec!["update_text_input_placeholder n0 Some(\"e-mail address\")".to_string()],
        "a live placeholder updates in place: {log:?}"
    );
    assert!(
        ops_named(&log, "create").is_empty(),
        "the input must NOT be rebuilt: {log:?}"
    );
    drop(realized);
}

#[test]
fn static_text_input_placeholder_installs_no_update_effect() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            text_input().placeholder("email").build(),
        )
    });
    let log = h.take_log();
    assert!(
        ops_named(&log, "update_text_input_placeholder").is_empty(),
        "a static placeholder is consumed by create_text_input: {log:?}"
    );
    drop(realized);
}

// ===========================================================================
// `preserves_focus` — the focus-preserving press region (Autocomplete
// mouse-selection fix).
// ===========================================================================

#[test]
fn preserves_focus_marks_view_and_pressable() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .preserves_focus(true)
                .child(pressable(|| {}).preserves_focus(true).build())
                .build(),
        )
    });
    let log = h.take_log();
    let marks = ops_named(&log, "mark_preserves_focus");
    assert_eq!(
        marks.len(),
        2,
        "both the marked view and the marked pressable reach the backend: {log:?}"
    );
    drop(realized);
}

/// #4319: a phone-only mark, so it must not arrive as `preserves_focus`,
/// which web and desktop read.
#[test]
fn regression_4319_keeps_keyboard_marks_only_itself() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(&h.backend, &h.registry, view().keeps_keyboard(true).child(view().build()).build())
    });
    let log = h.take_log();
    assert_eq!(ops_named(&log, "mark_keeps_keyboard").len(), 1, "{log:?}");
    assert!(ops_named(&log, "mark_preserves_focus").is_empty(), "{log:?}");
    drop(realized);
}

#[test]
fn unmarked_nodes_are_not_marked() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(pressable(|| {}).build())
                .build(),
        )
    });
    let log = h.take_log();
    assert!(
        ops_named(&log, "mark_preserves_focus").is_empty(),
        "an unmarked view/pressable must not be marked: {log:?}"
    );
    drop(realized);
}

// ===========================================================================
// text_input `on_blur` — the cancelable `BlurOutcome`.
// ===========================================================================

#[test]
fn on_blur_keep_threads_to_backend() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            text_input().on_blur(|| BlurOutcome::Keep).build(),
        )
    });
    let handler = h
        .blur_handler(0)
        .expect("create_text_input received the author's on_blur");
    assert!(
        matches!(handler(), BlurOutcome::Keep),
        "the author's veto reaches the platform through the handler"
    );
    drop(realized);
}

#[test]
fn on_blur_allow_threads_to_backend() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            text_input().on_blur(|| BlurOutcome::Allow).build(),
        )
    });
    let handler = h.blur_handler(0).expect("on_blur threaded");
    assert!(matches!(handler(), BlurOutcome::Allow));
    drop(realized);
}

#[test]
fn no_on_blur_registers_no_handler() {
    let h = harness();
    let realized = h
        .world
        .enter(|| realize(&h.backend, &h.registry, text_input().build()));
    assert!(
        h.blur_handler(0).is_none(),
        "an input without on_blur must register no handler (the platform keeps its default)"
    );
    drop(realized);
}

/// REGRESSION: `on_blur` was unreachable from author code — the
/// `text_input` an app writes in `ui!` is the glue wrapper, which had no
/// `on_blur`, and `ui!` rejected the prop. Inline `on_blur = …` now lowers
/// to the glue setter: the backend gets the author's handler, it runs on a
/// blur, and its `Keep` comes back for the platform's veto.
#[test]
fn regression_ui_text_input_on_blur_reaches_the_backend_and_can_keep() {
    use runtime_macros::ui;
    use std::cell::Cell;
    let h = harness();
    let blurs = Rc::new(Cell::new(0));
    let keep = Rc::new(Cell::new(true));
    let realized = h.world.enter(|| {
        let (blurs, keep) = (blurs.clone(), keep.clone());
        let on_blur = move || {
            blurs.set(blurs.get() + 1);
            if keep.get() {
                BlurOutcome::Keep
            } else {
                BlurOutcome::Allow
            }
        };
        let tree: runtime_vocabulary::glue::Element = ui! {
            view() {
                text_input(value = String::new(), on_change = |_| {}, on_blur = on_blur)
            }
        };
        realize(&h.backend, &h.registry, tree)
    });
    let handler = h.blur_handler(0).expect("ui!'s on_blur reached create_text_input");
    assert_eq!(handler(), BlurOutcome::Keep, "the author's Keep is the platform's answer");
    assert_eq!(blurs.get(), 1, "the author's handler ran");
    keep.set(false);
    assert_eq!(handler(), BlurOutcome::Allow);
    assert_eq!(blurs.get(), 2);
    drop(realized);
}

/// The glue's chained `.on_blur(…)` (the builder form after a `text_input(…)`
/// call) threads the same handler.
#[test]
fn glue_text_input_on_blur_threads_to_backend() {
    use runtime_vocabulary::glue::primitives::text_input::text_input as glue_text_input;
    use runtime_vocabulary::glue::IntoElement;
    let h = harness();
    let realized = h.world.enter(|| {
        let tree = glue_text_input(String::new(), |_| {})
            .on_blur(|| BlurOutcome::Keep)
            .into_element();
        realize(&h.backend, &h.registry, tree)
    });
    let handler = h.blur_handler(0).expect("on_blur threaded");
    assert_eq!(handler(), BlurOutcome::Keep);
    drop(realized);
}

/// REGRESSION: the glue `text_area` had no `on_key_down` though its
/// builder does, so author code could not intercept Tab / Enter in a
/// text area.
#[test]
fn regression_glue_text_area_on_key_down_threads_to_backend() {
    use runtime_shared::{KeyEvent, KeyOutcome};
    use runtime_vocabulary::glue::primitives::text_area::text_area as glue_text_area;
    use runtime_vocabulary::glue::IntoElement;
    let h = harness();
    let realized = h.world.enter(|| {
        let tree = glue_text_area(String::new(), |_| {})
            .on_key_down(|e: &KeyEvent| {
                if e.key == "Tab" {
                    KeyOutcome::PreventDefault
                } else {
                    KeyOutcome::Default
                }
            })
            .into_element();
        realize(&h.backend, &h.registry, tree)
    });
    let handler = h.key_down_handler(0).expect("the text area's on_key_down reached the backend");
    let tab = KeyEvent {
        key: "Tab".into(),
        shift: false,
        ctrl: false,
        alt: false,
        meta: false,
        selection_start: 0,
        selection_end: 0,
        ..Default::default()
    };
    assert_eq!(handler(&tab), KeyOutcome::PreventDefault);
    drop(realized);
}

// ===========================================================================
// text_input / text_area `placeholder_color`
// ===========================================================================

/// REGRESSION: an editor's placeholder had no ink of its own, so a native
/// toolkit drew it in the OS appearance's color — near-invisible in a
/// dark-themed app on a light-mode phone. A static ink reaches the backend
/// once after the create; `None` (the default) makes no call.
#[test]
fn regression_static_placeholder_color_reaches_backend_once() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            text_input().placeholder("Name").placeholder_color(Color("#64748b".into())).build(),
        )
    });
    let log = h.take_log();
    assert_eq!(
        ops_named(&log, "update_text_input_placeholder_color"),
        vec![r##"update_text_input_placeholder_color n0 Some(Color("#64748b"))"##.to_string()],
        "{log:?}"
    );
    drop(realized);

    let h = harness();
    let realized = h.world.enter(|| realize(&h.backend, &h.registry, text_input().placeholder("Name").build()));
    assert!(ops_named(&h.take_log(), "update_text_input_placeholder_color").is_empty());
    drop(realized);
}

/// A live ink (a theme swap) re-applies in place, without a rebuild.
#[test]
fn reactive_placeholder_color_updates_in_place() {
    let h = harness();
    let world = h.world.clone();
    let (realized, ink) = world.enter(|| {
        let ink = signal(Color("#111111".into()));
        let realized = realize(
            &h.backend,
            &h.registry,
            text_input().placeholder_color_dyn(move || Some(ink.get())).build(),
        );
        (realized, ink)
    });
    assert_eq!(
        ops_named(&h.take_log(), "update_text_input_placeholder_color"),
        vec![r##"update_text_input_placeholder_color n0 Some(Color("#111111"))"##.to_string()],
    );
    ink.set(Color("#eeeeee".into()));
    world.flush();
    let log = h.take_log();
    assert_eq!(
        ops_named(&log, "update_text_input_placeholder_color"),
        vec![r##"update_text_input_placeholder_color n0 Some(Color("#eeeeee"))"##.to_string()],
        "{log:?}"
    );
    assert!(!log.iter().any(|l| l.starts_with("create")), "no rebuild: {log:?}");
    drop(realized);
}

/// The text area takes the same ink through its own op.
#[test]
fn text_area_placeholder_color_reaches_backend() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            text_area().placeholder("Notes").placeholder_color(Color("#64748b".into())).build(),
        )
    });
    let log = h.take_log();
    assert_eq!(
        ops_named(&log, "update_text_area_placeholder_color"),
        vec![r##"update_text_area_placeholder_color n0 Some(Color("#64748b"))"##.to_string()],
        "{log:?}"
    );
    drop(realized);
}
