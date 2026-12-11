//! `on_paste` on `text_input` / `text_area`: the mount handler hands the
//! author's handler to the backend only when one is set, guarded by the
//! field's `disabled` gate, and the backend delivers pasted files through
//! it (`runtime_shared::paste::deliver`, played here by the mock's
//! `paste_into`).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::{DroppedFile, FileBytes, PasteEvent};
use runtime_vocabulary::builders::{text_area, text_input};

fn png(name: &str) -> DroppedFile {
    DroppedFile {
        name: name.into(),
        mime: "image/png".into(),
        size: Some(4),
        path: None,
        source: Some(Rc::new(FileBytes(Arc::new(vec![0x89, b'P', b'N', b'G'])))),
    }
}

/// Every paste the author's handler saw: file names and `has_text`.
type Seen = Rc<RefCell<Vec<(Vec<String>, bool)>>>;

fn record(seen: &Seen, skip: bool) -> impl Fn(&PasteEvent) + 'static {
    let seen = seen.clone();
    move |e: &PasteEvent| {
        seen.borrow_mut().push((e.files.iter().map(|f| f.name.clone()).collect(), e.has_text()));
        if skip {
            e.skip_text();
        }
    }
}

#[test]
fn a_field_without_on_paste_never_installs_a_handler() {
    let h = Harness::new();
    h.record_all();
    let _r = h.world.enter(|| realize(&h.backend, &h.registry, text_input().build()));
    assert!(
        !h.ops().iter().any(|op| op.starts_with("set_text_input_paste_handler")),
        "no on_paste → no backend call: {:?}",
        h.ops()
    );
    assert!(host_mock::paste_into(0, vec![png("shot.png")], true), "the text inserts as before");
}

#[test]
fn text_input_on_paste_receives_files_and_text_still_inserts() {
    let h = Harness::new();
    let seen: Seen = Rc::default();
    let _r = h.world.enter(|| realize(&h.backend, &h.registry, text_input().on_paste(record(&seen, false)).build()));
    let insert = host_mock::paste_into(0, vec![png("shot.png")], true);
    assert!(insert, "mixed paste: the text still inserts");
    assert_eq!(*seen.borrow(), vec![(vec!["shot.png".to_string()], true)]);
}

#[test]
fn a_text_only_paste_does_not_reach_on_paste() {
    let h = Harness::new();
    let seen: Seen = Rc::default();
    let _r = h.world.enter(|| realize(&h.backend, &h.registry, text_input().on_paste(record(&seen, false)).build()));
    assert!(host_mock::paste_into(0, Vec::new(), true));
    assert!(seen.borrow().is_empty());
}

#[test]
fn text_area_on_paste_can_skip_the_text() {
    let h = Harness::new();
    let seen: Seen = Rc::default();
    let _r = h.world.enter(|| realize(&h.backend, &h.registry, text_area().on_paste(record(&seen, true)).build()));
    let insert = host_mock::paste_into(0, vec![png("a.png"), png("b.png")], true);
    assert!(!insert, "skip_text keeps the filename text out");
    assert_eq!(*seen.borrow(), vec![(vec!["a.png".to_string(), "b.png".to_string()], true)]);
}

#[test]
fn a_disabled_field_takes_no_paste() {
    let h = Harness::new();
    let seen: Seen = Rc::default();
    let _r = h.world.enter(|| {
        realize(&h.backend, &h.registry, text_input().on_paste(record(&seen, true)).disabled(true).build())
    });
    assert!(host_mock::paste_into(0, vec![png("shot.png")], false));
    assert!(seen.borrow().is_empty(), "the disabled gate drops the paste");
}
