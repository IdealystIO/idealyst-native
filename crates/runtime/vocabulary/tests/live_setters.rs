//! Live props (#3943) through the mount handlers, on host-mock: a change
//! after mount reaches the node that is already there. The per-prop writes
//! are tested on each backend; these are the handlers' own rules.

use std::cell::Cell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::image_src::{self, vectors};
use runtime_shared::ImageBytes;
use runtime_vocabulary::builders::{image, slider, text, view};
use runtime_vocabulary::glue::__static_repeat;
use runtime_vocabulary::a11y_prop::A11yProp;
use runtime_world::{signal, IntoValue, ReadSignal};

fn harness() -> Harness {
    let h = Harness::new();
    h.record_all();
    h
}

fn ops(log: &[String], names: &[&str]) -> Vec<String> {
    log.iter().filter(|l| names.iter().any(|n| l.starts_with(n))).cloned().collect()
}

fn live_label(label: ReadSignal<String>) -> A11yProp {
    let mut a11y = A11yProp::default();
    a11y.set(label.into_value(), |props, label| props.label = Some(label));
    a11y
}

/// REGRESSION (#3943 review): `mount_image` followed a live accessibility
/// prop only for an image made from encoded bytes. One with a `src`, or with
/// hints, kept the label it mounted with.
#[test]
fn regression_every_kind_of_image_follows_a_live_a11y_prop() {
    let bytes: ImageBytes = image_src::parse_data_uri(vectors::PNG_1X1_BASE64).unwrap().bytes.into();
    let kinds: [(&str, Box<dyn Fn() -> _>); 3] = [
        ("src", Box::new(|| image().src("a.png"))),
        ("hinted", Box::new(|| image().src("a.png").loading(runtime_shared::ImageLoading::Lazy))),
        ("bytes", Box::new(move || image().bytes(bytes.clone()))),
    ];
    for (kind, make) in kinds {
        let h = harness();
        let (realized, label) = h.world.enter(|| {
            let label = signal("before".to_string());
            let el = make().a11y(live_label(label.read_only())).build();
            (realize(&h.backend, &h.registry, el), label)
        });
        assert!(h.a11y_by_label("after").is_none());
        label.set("after".to_string());
        h.world.flush();
        assert!(h.a11y_by_label("after").is_some(), "{kind}: the label did not follow");
        assert_eq!(ops(&h.take_log(), &["create "]).len(), 1, "{kind}: the image was rebuilt");
        drop(realized);
    }
}

/// REGRESSION (#3943 review): a live `min` / `max` / `step` re-sends the
/// value, and a slider with a fixed `value` re-sent the one it mounted with,
/// so the thumb jumped back from where the user had dragged it.
#[test]
fn regression_a_live_slider_range_keeps_the_value_the_user_set() {
    let h = harness();
    let seen = Rc::new(Cell::new(0.0f32));
    let report = seen.clone();
    let (realized, max) = h.world.enter(|| {
        let max = signal(10.0f32);
        let el = slider().value(2.0).range(0.0, max).step(1.0).on_change(move |v| report.set(v)).build();
        (realize(&h.backend, &h.registry, el), max)
    });
    h.slider_change(0)(7.2);
    assert_eq!(seen.get(), 7.0, "snapped to the step");
    h.take_log();
    max.set(20.0);
    h.world.flush();
    let sent = ops(&h.take_log(), &["update_slider_value"]);
    assert_eq!(sent, ["update_slider_value n0 7"], "the dragged value, not the mounted 2");
    drop(realized);
}

/// REGRESSION (#3943 review): a batched row's text is a plain one, so a
/// `selectable` text in a `for` over a range lost its selection, and a live
/// one was never followed. Such rows take the per-node path.
#[test]
fn regression_selectable_text_rows_are_not_batched() {
    let h = harness();
    h.shared.batched_repeat.set(true);
    let (realized, on) = h.world.enter(|| {
        let on = signal(false);
        let rows = view()
            .children(__static_repeat(2, move |i| {
                view().children(vec![text().content(format!("row {i}")).selectable(on).build()]).build()
            }))
            .build();
        (realize(&h.backend, &h.registry, rows), on)
    });
    assert!(ops(&h.take_log(), &["execute_batch"]).is_empty());
    on.set(true);
    h.world.flush();
    assert_eq!(ops(&h.take_log(), &["set_text_selectable"]).len(), 2, "one per row");
    drop(realized);
}
