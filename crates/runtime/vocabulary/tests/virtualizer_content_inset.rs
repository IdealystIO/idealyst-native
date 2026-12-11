//! `flat_list`'s `content_inset_start` / `content_inset_end`, spelled the
//! way an author spells them, all the way to the backend.
//!
//! Mounted through the real `realize` path against `host-mock`: the `ui!`
//! lowering → the `GlueFlatList` setter → the prim fields → the handler's
//! effect → `VirtualizerOps::set_virtualizer_content_inset`. What a backend
//! does with the inset (counting it in the scroll range and the anchor
//! geometry) is tested per backend and in
//! `runtime_shared::primitives::virtualizer_anchor`.

use host_mock::Harness;
use runtime_macros::ui;
use runtime_vocabulary::glue::{text, Element, IntoElement as _, ListAnchor};
use runtime_world::signal;

fn harness() -> Harness {
    let h = Harness::new();
    h.shared.splice.set(true);
    h
}

fn lines(h: &Harness, prefix: &str) -> Vec<String> {
    h.shared.log.borrow().iter().filter(|l| l.starts_with(prefix)).cloned().collect()
}

#[test]
fn a_reactive_end_inset_reaches_the_backend_before_the_first_fill_and_on_each_change() {
    let h = harness();
    let mut reply_box = None;
    let tree: Element = h.world.enter(|| {
        let items = signal(vec![1u32, 2, 3]);
        let height = signal(48.0f32);
        reply_box = Some(height);
        ui! {
            flat_list(
                data = items,
                render = |_i, n: &u32| text(format!("{n}")).into(),
                anchor = ListAnchor::End,
                content_inset_end = height,
            )
        }
    });
    let _realized = h.mount(tree);
    h.flush();

    let insets = lines(&h, "virtualizer_content_inset ");
    assert_eq!(insets.len(), 1, "sent once at mount; log:\n{:?}", h.shared.log.borrow());
    assert!(insets[0].ends_with("start=0 end=48"), "{}", insets[0]);
    let log = h.shared.log.borrow().clone();
    let inset_at = log.iter().position(|l| l.starts_with("virtualizer_content_inset ")).unwrap();
    let data_at = log.iter().position(|l| l.starts_with("virtualizer_data_changed ")).unwrap();
    assert!(inset_at < data_at, "the first fill already counts the inset: {log:?}");

    // The reply box grows a line.
    h.world.enter(|| reply_box.unwrap().set(68.0));
    h.flush();
    let insets = lines(&h, "virtualizer_content_inset ");
    assert_eq!(insets.len(), 2);
    assert!(insets[1].ends_with("start=0 end=68"), "{}", insets[1]);
}

#[test]
fn constant_insets_are_sent_once_and_never_negative() {
    let h = harness();
    let tree: Element = h.world.enter(|| {
        let items = signal(vec![1u32]);
        ui! {
            flat_list(
                data = items,
                render = |_i, n: &u32| text(format!("{n}")).into(),
                content_inset_start = 12.0,
                content_inset_end = -4.0,
            )
        }
    });
    let _realized = h.mount(tree);
    h.flush();
    let insets = lines(&h, "virtualizer_content_inset ");
    assert_eq!(insets, vec![insets[0].clone()]);
    assert!(insets[0].ends_with("start=12 end=0"), "{}", insets[0]);
}

#[test]
fn a_list_without_an_inset_never_calls_the_backend() {
    let h = harness();
    let tree: Element = h.world.enter(|| {
        let items = signal(vec![1u32]);
        ui! { flat_list(data = items, render = |_i, n: &u32| text(format!("{n}")).into()) }
    });
    let _realized = h.mount(tree);
    h.flush();
    assert!(lines(&h, "virtualizer_content_inset ").is_empty());
}
