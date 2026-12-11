//! An end-anchored (`ListAnchor::End`) `flat_list` against a real AppKit
//! `NSCollectionView`: it opens at its end, stays pinned while items
//! arrive, keeps the reader's place when rows above them change, pads
//! short content to its end, and reports its edges. The same cases as
//! backend-web's `an_end_anchored_flat_list_*` browser tests; the rules are
//! `runtime_shared::primitives::virtualizer_anchor`'s.
//!
//! `harness = false` for the same reason as `focus_attach`: AppKit views and
//! windows are main-thread only. The window is never ordered front.
//!
//! ```sh
//! cargo test -p backend-macos --test virtualizer_end_anchor
//! ```

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    imp::run();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use backend_macos::{MacosBackend, MacosNode};
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, msg_send_id};
    use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::virtualizer::{ContentInset, VirtualLayout, VirtualizerHandle};
    use runtime_shared::{Length, ListAnchor, StyleRules, VirtualizerAnchor, VirtualizerCallbacks};
    use runtime_vocabulary::caps::{LifecycleOps, StyleOps, ViewOps, VirtualizerOps};

    #[allow(non_upper_case_globals)]
    extern "C" {
        static kCFRunLoopDefaultMode: *const std::ffi::c_void;
        fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, return_after: u8) -> i32;
    }

    const LIST_W: f64 = 400.0;
    const LIST_H: f64 = 300.0;
    const ROW: f32 = 50.0;

    fn pump_for(secs: f64) {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        while Instant::now() < end {
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.01, 1) };
        }
    }

    fn view_of(node: &MacosNode) -> Retained<NSView> {
        match node {
            MacosNode::View(v) => v.clone(),
            MacosNode::Label(l) => Retained::into_super(Retained::into_super(l.clone())),
        }
    }

    fn px(v: f32) -> Option<runtime_shared::Tokenized<Length>> {
        Some(Length::Px(v).into())
    }

    fn sized(w: f32, h: f32) -> Rc<StyleRules> {
        Rc::new(StyleRules { width: px(w), height: px(h), ..Default::default() })
    }

    struct Mounted {
        backend: Rc<RefCell<MacosBackend>>,
        window: Retained<NSWindow>,
        cv: Retained<NSView>,
        list: MacosNode,
        handle: VirtualizerHandle,
        keys: Rc<RefCell<Vec<u64>>>,
        sizes: Rc<RefCell<HashMap<u64, f32>>>,
        at_end: Rc<RefCell<Vec<bool>>>,
        start_reached: Rc<Cell<u32>>,
    }

    impl Mounted {
        fn settle(&self) {
            for _ in 0..4 {
                let _: () = unsafe { msg_send![&self.cv, layoutSubtreeIfNeeded] };
                pump_for(0.05);
            }
        }

        fn change(&self, keys: Vec<u64>) {
            *self.keys.borrow_mut() = keys;
            self.backend.borrow_mut().virtualizer_data_changed(&self.list);
            self.settle();
        }

        fn offset(&self) -> f64 {
            self.handle.scroll_offset().1 as f64
        }

        fn scroll(&self, y: f64) {
            self.handle.scroll_to(0.0, y as f32);
            self.settle();
        }

        fn content(&self) -> f64 {
            let layout: Retained<AnyObject> =
                unsafe { msg_send_id![&self.cv, collectionViewLayout] };
            let size: CGSize = unsafe { msg_send![&layout, collectionViewContentSize] };
            size.height
        }

        /// Row `idx`'s slot top as the flow layout places it.
        fn slot_y(&self, idx: usize) -> f64 {
            let layout: Retained<AnyObject> =
                unsafe { msg_send_id![&self.cv, collectionViewLayout] };
            let path: Retained<AnyObject> = unsafe {
                msg_send_id![
                    objc2::class!(NSIndexPath),
                    indexPathForItem: idx as isize,
                    inSection: 0isize
                ]
            };
            let attrs: Retained<AnyObject> =
                unsafe { msg_send_id![&layout, layoutAttributesForItemAtIndexPath: &*path] };
            let f: CGRect = unsafe { msg_send![&attrs, frame] };
            f.origin.y
        }

        fn close(self) {
            self.window.close();
        }
    }

    fn mount(mtm: MainThreadMarker, count: u64) -> Mounted {
        let backend = Rc::new(RefCell::new(MacosBackend::new(mtm)));
        backend_macos::install_global_self(Rc::downgrade(&backend));
        let rect = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: LIST_W, height: LIST_H },
        };
        let window: Retained<NSWindow> = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc::<NSWindow>(),
                rect,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::NSBackingStoreBuffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let content: Retained<NSView> =
            unsafe { msg_send_id![mtm.alloc::<NSView>(), initWithFrame: rect] };
        window.setContentView(Some(&content));
        backend.borrow_mut().set_host_root(content);

        let keys = Rc::new(RefCell::new((0..count).collect::<Vec<u64>>()));
        let sizes: Rc<RefCell<HashMap<u64, f32>>> = Rc::default();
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
                let (backend, item_key) = (backend.clone(), item_key.clone());
                Rc::new(move |i| {
                    let row = backend.borrow_mut().create_view(&AccessibilityProps::default());
                    (row, item_key(i) + 1)
                })
            },
            release_item: {
                let backend = backend.clone();
                Rc::new(move |_| drop(backend.borrow_mut()))
            },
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
        let a11y = AccessibilityProps::default();
        let (list, handle) = {
            let mut b = backend.borrow_mut();
            let mut root = b.create_view(&a11y);
            b.apply_style(&root, &sized(LIST_W as f32, LIST_H as f32));
            let list = b.create_virtualizer(callbacks, 0.0, VirtualLayout::default(), &a11y);
            // As the vocabulary does: before the first data change.
            b.configure_virtualizer_anchor(&list, anchor);
            b.apply_style(&list, &sized(LIST_W as f32, LIST_H as f32));
            let handle = b.make_virtualizer_handle(&list);
            b.insert(&mut root, list.clone());
            b.finish(root);
            b.virtualizer_data_changed(&list);
            b.run_layout_pass_now();
            (list, handle)
        };
        let scroll = view_of(&list);
        let _: () = unsafe { msg_send![&scroll, layoutSubtreeIfNeeded] };
        let cv: Retained<NSView> = unsafe { msg_send_id![&scroll, documentView] };
        let m = Mounted { backend, window, cv, list, handle, keys, sizes, at_end, start_reached };
        m.settle();
        m
    }

    fn opens_at_its_end(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        assert_eq!(m.offset(), 60.0 * ROW as f64 - LIST_H, "opened at the end");
        assert!(m.handle.is_at_end());
        m.close();
    }

    fn stays_pinned_while_items_arrive(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        m.change((0..65).collect());
        assert_eq!(m.offset(), 65.0 * ROW as f64 - LIST_H, "still pinned after an append");
        m.sizes.borrow_mut().insert(64, 2.0 * ROW);
        m.change((0..65).collect());
        assert_eq!(m.offset(), m.content() - LIST_H, "still pinned after a growth");
        m.close();
    }

    fn keeps_the_readers_place_when_scrolled_up(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        m.scroll(1200.0);
        assert_eq!(m.offset(), 1200.0);
        assert!(!m.handle.is_at_end());
        m.change((100..110).chain(0..60).collect());
        assert_eq!(m.offset(), 1200.0 + 10.0 * ROW as f64, "the same rows stay in view");
        m.change((100..110).chain(0..61).collect());
        assert_eq!(m.offset(), 1700.0, "an arrival below does not move the reader");
        m.close();
    }

    fn grows_rows_in_view_upward(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        m.scroll(1200.0);
        // Rows 24..30 are in view; the last one (29) keeps its distance
        // from the bottom edge when row 26 grows.
        m.sizes.borrow_mut().insert(26, ROW + 40.0);
        m.change((0..60).collect());
        assert_eq!(m.offset(), 1240.0, "the growth goes upward");
        m.close();
    }

    fn lays_short_content_at_its_end(mtm: MainThreadMarker) {
        let m = mount(mtm, 3);
        assert_eq!(m.slot_y(0), LIST_H - 3.0 * ROW as f64, "rows sit at the bottom");
        assert_eq!(m.offset(), 0.0, "no scroll range");
        assert_eq!(m.content(), LIST_H);
        assert!(m.handle.is_at_end());
        m.change((0..20).collect());
        assert_eq!(m.slot_y(0), 0.0, "the pad goes once the content is long");
        assert_eq!(m.offset(), 20.0 * ROW as f64 - LIST_H, "and the list is pinned");
        m.close();
    }

    fn reports_its_edges(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        assert_eq!(*m.at_end.borrow(), vec![true], "opens at its end");
        m.scroll(1200.0);
        assert_eq!(*m.at_end.borrow(), vec![true, false], "left the end");
        assert_eq!(m.start_reached.get(), 0);
        m.scroll(50.0);
        assert_eq!(m.start_reached.get(), 1, "near index 0");
        m.scroll(40.0);
        assert_eq!(m.start_reached.get(), 1, "edge-triggered");
        m.close();
    }

    fn handle_scrolls_to_the_end(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        m.scroll(300.0);
        m.handle.scroll_to_end();
        m.settle();
        assert_eq!(m.offset(), m.content() - LIST_H);
        m.change((0..62).collect());
        assert_eq!(m.offset(), 62.0 * ROW as f64 - LIST_H, "pinned again");
        m.close();
    }

    /// #2866: a content inset is scroll range around the rows. Pinned, the
    /// list rests its last row `end` above the edge and stays pinned as the
    /// inset grows; a scrolled-up reader's rows stay put as the start inset
    /// moves them; short content sits against the end inset.
    fn counts_its_content_inset(mtm: MainThreadMarker) {
        let set = |m: &Mounted, start: f32, end: f32| {
            m.backend.borrow_mut().set_virtualizer_content_inset(&m.list, ContentInset::new(start, end));
            m.settle();
        };
        let m = mount(mtm, 60);
        set(&m, 0.0, 80.0);
        assert_eq!(m.content(), 60.0 * ROW as f64 + 80.0);
        assert_eq!(m.offset(), 60.0 * ROW as f64 + 80.0 - LIST_H, "pinned past the end inset");
        set(&m, 0.0, 140.0);
        assert_eq!(m.offset(), 60.0 * ROW as f64 + 140.0 - LIST_H, "still pinned as it grew");
        m.scroll(1200.0);
        set(&m, 30.0, 140.0);
        assert_eq!(m.offset(), 1230.0, "the rows in view moved down 30, and so did the offset");
        m.close();

        let m = mount(mtm, 3);
        set(&m, 10.0, 50.0);
        assert_eq!(m.slot_y(2) + ROW as f64, LIST_H - 50.0, "the last row ends 50 above the edge");
        assert_eq!(m.content(), LIST_H, "no scroll range");
        m.close();
    }

    pub fn run() {
        extern "C" {
            fn pthread_main_np() -> std::os::raw::c_int;
        }
        assert!(unsafe { pthread_main_np() } != 0, "must run on the main thread (harness = false)");
        // SAFETY: checked just above — this is the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_macos::install_scheduler();
        let tests: [(&str, fn(MainThreadMarker)); 8] = [
            ("opens_at_its_end", opens_at_its_end),
            ("stays_pinned_while_items_arrive", stays_pinned_while_items_arrive),
            ("keeps_the_readers_place_when_scrolled_up", keeps_the_readers_place_when_scrolled_up),
            ("grows_rows_in_view_upward", grows_rows_in_view_upward),
            ("lays_short_content_at_its_end", lays_short_content_at_its_end),
            ("reports_its_edges", reports_its_edges),
            ("handle_scrolls_to_the_end", handle_scrolls_to_the_end),
            ("counts_its_content_inset", counts_its_content_inset),
        ];
        for (name, test) in tests {
            test(mtm);
            println!("test {name} ... ok");
        }
        println!("virtualizer_end_anchor: {} passed", tests.len());
    }
}
