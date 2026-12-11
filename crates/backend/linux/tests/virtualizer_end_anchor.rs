//! `ListAnchor::End` on GTK: the five end-anchor rules (see
//! `runtime_shared::primitives::virtualizer_anchor`) against a real
//! `ScrolledWindow`, with the same scenarios the Apple and web backends
//! test: opens at the end, stays pinned while rows arrive or grow, keeps a
//! scrolled-up reader's rows in view across a prepend and a growth above,
//! lays short content at its end, reports its edges, re-pins from the
//! handle, and holds a `scroll_to_index` row at the leading edge.
//!
//! One GTK `#[test]` in this binary: GTK may only be driven from the
//! thread that ran `gtk::init`. Skips with no display.

#![cfg(target_os = "linux")]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use backend_linux::{gtk4, LinuxBackend, LinuxNode};
use gtk4::prelude::*;
use runtime_scene::Host;
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::virtualizer::{ContentInset, VirtualLayout, VirtualizerHandle};
use runtime_shared::{Length, ListAnchor, StyleRules, Tokenized, VirtualizerAnchor, VirtualizerCallbacks};
use runtime_vocabulary::caps::{LifecycleOps, StyleOps, ViewOps, VirtualizerOps};

const ROW: f32 = 50.0;
const LIST_W: f32 = 300.0;
const LIST_H: f32 = 300.0;

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

/// Run the main loop long enough for GTK to allocate the new document
/// size and the passes that follow it.
fn settle() {
    let ctx = gtk4::glib::MainContext::default();
    for _ in 0..30 {
        for _ in 0..200 {
            ctx.iteration(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

struct Mounted {
    backend: Rc<RefCell<LinuxBackend>>,
    window: gtk4::Window,
    list: LinuxNode,
    handle: VirtualizerHandle,
    keys: Rc<RefCell<Vec<u64>>>,
    sizes: Rc<RefCell<HashMap<u64, f32>>>,
    rows: Rc<RefCell<HashMap<u64, LinuxNode>>>,
    at_end: Rc<RefCell<Vec<bool>>>,
    start_reached: Rc<Cell<u32>>,
}

impl Mounted {
    fn change(&self, keys: Vec<u64>) {
        *self.keys.borrow_mut() = keys;
        self.backend.borrow_mut().virtualizer_data_changed(&self.list);
        settle();
    }

    fn offset(&self) -> f32 {
        self.handle.scroll_offset().1
    }

    fn scroll(&self, y: f32) {
        self.handle.scroll_to(0.0, y);
        settle();
    }

    fn content(&self) -> f32 {
        self.list
            .widget()
            .downcast_ref::<gtk4::ScrolledWindow>()
            .expect("a ScrolledWindow")
            .vadjustment()
            .upper() as f32
    }

    /// The slot top of the row with item key `key`, which must be mounted
    /// (in the window).
    fn slot_y(&self, key: u64) -> f32 {
        let id = self.rows.borrow()[&key].id();
        self.backend.borrow().node_frame(id).expect("row mounted and framed").1
    }

    fn close(self) {
        self.window.close();
        settle();
    }
}

fn mount(count: u64) -> Option<Mounted> {
    let window = gtk4::Window::new();
    window.set_default_size(LIST_W as i32, LIST_H as i32);
    let backend = Rc::new(RefCell::new(LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));
    let a11y = AccessibilityProps::default();

    let keys = Rc::new(RefCell::new((0..count).collect::<Vec<u64>>()));
    let sizes: Rc<RefCell<HashMap<u64, f32>>> = Rc::default();
    let rows: Rc<RefCell<HashMap<u64, LinuxNode>>> = Rc::default();
    let item_key: Rc<dyn Fn(usize) -> u64> = {
        let keys = keys.clone();
        Rc::new(move |i| keys.borrow()[i])
    };
    let callbacks = VirtualizerCallbacks {
        item_count: {
            let keys = keys.clone();
            Rc::new(move || keys.borrow().len())
        },
        item_key: item_key.clone(),
        item_size: {
            let (sizes, item_key) = (sizes.clone(), item_key.clone());
            Rc::new(move |i| sizes.borrow().get(&item_key(i)).copied().unwrap_or(ROW))
        },
        measure_sizes: false,
        mount_item: {
            let (backend, rows, item_key) = (backend.clone(), rows.clone(), item_key.clone());
            Rc::new(move |i| {
                let row = backend.borrow_mut().create_view(&AccessibilityProps::default());
                rows.borrow_mut().insert(item_key(i), row.clone());
                (row, item_key(i) + 1)
            })
        },
        release_item: Rc::new(|_| {}),
        set_measured_size: Rc::new(|_, _| {}),
        on_scroll: None,
        item_changed: None,
    };
    let at_end: Rc<RefCell<Vec<bool>>> = Rc::default();
    let start_reached = Rc::new(Cell::new(0u32));
    let anchor = VirtualizerAnchor {
        anchor: ListAnchor::End,
        on_start_reached: {
            let n = start_reached.clone();
            Some(Rc::new(move || n.set(n.get() + 1)))
        },
        start_reached_threshold: 100.0,
        on_at_end: {
            let log = at_end.clone();
            Some(Rc::new(move |v| log.borrow_mut().push(v)))
        },
    };

    let mut root = backend.borrow_mut().create_view(&a11y);
    let list = backend.borrow_mut().create_virtualizer(callbacks, 0.0, VirtualLayout::default(), &a11y);
    // As the vocabulary does: right after create, before the first data
    // change.
    backend.borrow_mut().configure_virtualizer_anchor(&list, anchor);
    backend.borrow_mut().apply_style(
        &list,
        &Rc::new(StyleRules { width: px(LIST_W), height: px(LIST_H), ..StyleRules::default() }),
    );
    let handle = backend.borrow().make_virtualizer_handle(&list);
    backend.borrow_mut().insert(&mut root, list.clone());
    backend.borrow_mut().finish(root.clone());
    window.set_child(Some(root.widget()));
    window.present();
    settle();
    if !root.widget().is_mapped() {
        eprintln!("SKIP: window never mapped in this environment");
        return None;
    }
    Some(Mounted { backend, window, list, handle, keys, sizes, rows, at_end, start_reached })
}

#[test]
fn end_anchored_list_follows_the_five_rules() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }

    // Rule 1: opens at its end.
    let Some(m) = mount(60) else { return };
    assert_eq!(m.offset(), 60.0 * ROW - LIST_H, "opened at the end");
    assert!(m.handle.is_at_end());
    m.close();

    // Rule 2: stays pinned while rows arrive and grow.
    let m = mount(60).unwrap();
    m.change((0..65).collect());
    assert_eq!(m.offset(), 65.0 * ROW - LIST_H, "still pinned after an append");
    m.sizes.borrow_mut().insert(64, 2.0 * ROW);
    m.change((0..65).collect());
    assert_eq!(m.offset(), m.content() - LIST_H, "still pinned after a growth");
    m.close();

    // Rule 3: a scrolled-up reader keeps the rows in view.
    let m = mount(60).unwrap();
    m.scroll(1200.0);
    assert_eq!(m.offset(), 1200.0);
    assert!(!m.handle.is_at_end());
    m.change((100..110).chain(0..60).collect());
    assert_eq!(m.offset(), 1200.0 + 10.0 * ROW, "the same rows stay in view after a prepend");
    m.change((100..110).chain(0..61).collect());
    assert_eq!(m.offset(), 1700.0, "an arrival below does not move the reader");
    m.close();

    let m = mount(60).unwrap();
    m.scroll(1200.0);
    // Rows 24..30 are in view; the last (29) keeps its distance from the
    // bottom edge when row 26 grows.
    m.sizes.borrow_mut().insert(26, ROW + 40.0);
    m.change((0..60).collect());
    assert_eq!(m.offset(), 1240.0, "the growth goes upward");
    m.close();

    // Rule 4: short content sits at the end, with no scroll range.
    let m = mount(3).unwrap();
    assert_eq!(m.slot_y(0), LIST_H - 3.0 * ROW, "rows sit at the bottom");
    assert_eq!(m.offset(), 0.0, "no scroll range");
    assert_eq!(m.content(), LIST_H);
    assert!(m.handle.is_at_end());
    m.change((0..20).collect());
    // Row 0 has scrolled out of the window; the last row shows the pad
    // is gone.
    assert_eq!(m.slot_y(19), 19.0 * ROW, "the pad goes once the content is long");
    assert_eq!(m.offset(), 20.0 * ROW - LIST_H, "and the list is pinned");
    m.close();

    // The edge observers.
    let m = mount(60).unwrap();
    assert_eq!(*m.at_end.borrow(), vec![true], "opens at its end");
    m.scroll(1200.0);
    assert_eq!(*m.at_end.borrow(), vec![true, false], "left the end");
    assert_eq!(m.start_reached.get(), 0);
    m.scroll(50.0);
    assert_eq!(m.start_reached.get(), 1, "near index 0");
    m.scroll(40.0);
    assert_eq!(m.start_reached.get(), 1, "edge-triggered");
    m.close();

    // The handle re-pins.
    let m = mount(60).unwrap();
    m.scroll(300.0);
    m.handle.scroll_to_end();
    settle();
    assert_eq!(m.offset(), m.content() - LIST_H);
    m.change((0..62).collect());
    assert_eq!(m.offset(), 62.0 * ROW - LIST_H, "pinned again");
    m.close();

    // #2866: a content inset is scroll range around the rows. Pinned, the
    // list rests its last row `end` above the edge and stays pinned as the
    // inset grows; a scrolled-up reader's rows stay put as the start inset
    // moves them.
    let m = mount(60).unwrap();
    let set = |m: &Mounted, start: f32, end: f32| {
        m.backend.borrow_mut().set_virtualizer_content_inset(&m.list, ContentInset::new(start, end));
        settle();
    };
    set(&m, 0.0, 80.0);
    assert_eq!(m.content(), 60.0 * ROW + 80.0);
    assert_eq!(m.offset(), 60.0 * ROW + 80.0 - LIST_H, "pinned past the end inset");
    set(&m, 0.0, 140.0);
    assert_eq!(m.offset(), 60.0 * ROW + 140.0 - LIST_H, "still pinned as it grew");
    m.scroll(1200.0);
    set(&m, 30.0, 140.0);
    assert_eq!(m.offset(), 1230.0, "the rows in view moved down 30, and so did the offset");
    m.close();

    // #2965: `scroll_to_index` holds its row at the leading edge while the
    // rows around it change size (here by a data change; a measured list's
    // rows do so as they size). The end anchor alone kept the LAST row in
    // view still, which moved row 30 down by what the rows above it shrank.
    let m = mount(60).unwrap();
    m.handle.scroll_to_index(30);
    settle();
    assert_eq!(m.slot_y(30) - m.offset(), 0.0, "row 30 starts the viewport");
    m.sizes.borrow_mut().extend((26..36).map(|k| (k, 20.0)));
    m.change((0..60).collect());
    assert_eq!(m.slot_y(30) - m.offset(), 0.0, "and holds there as the rows around it shrink");
    // The reader scrolling releases it: the last row in view holds again.
    m.scroll(m.offset() + 30.0);
    let last = 37;
    let before = m.slot_y(last) - m.offset();
    m.sizes.borrow_mut().insert(33, 60.0);
    m.change((0..60).collect());
    assert_eq!(m.slot_y(last) - m.offset(), before, "released, the last row in view holds");
    m.close();
}
