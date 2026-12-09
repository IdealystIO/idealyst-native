//! An end-anchored (`ListAnchor::End`) `flat_list` on real UIKit: it opens
//! at its end, stays pinned while items arrive, keeps the reader's place
//! when rows above them change, pads short content to its end, and reports
//! its edges. The same cases as backend-web's `an_end_anchored_flat_list_*`
//! browser tests; the rules are `runtime_shared::primitives::virtualizer_anchor`'s.
//!
//! `harness = false`: UIKit is main-thread only. Build for the simulator and
//! run the binary there:
//!
//! ```sh
//! cargo test -p backend-ios-mobile --target aarch64-apple-ios-sim \
//!     --test flat_list_end_anchor --no-run
//! xcrun simctl spawn booted target/aarch64-apple-ios-sim/debug/deps/flat_list_end_anchor-<hash>
//! ```

#[cfg(not(target_os = "ios"))]
fn main() {}

#[cfg(target_os = "ios")]
fn main() {
    imp::run();
}

#[cfg(target_os = "ios")]
mod imp {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::rc::Rc;

    use backend_ios::{IosBackend, IosNode};
    use objc2::rc::Retained;
    use objc2::{msg_send, msg_send_id};
    use objc2::Encode as _;
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use objc2_ui_kit::{UIView, UIWindow};
    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::virtualizer::VirtualizerHandle;
    use runtime_shared::{
        Length, ListAnchor, StyleRules, VirtualLayout, VirtualizerAnchor, VirtualizerCallbacks,
    };
    use runtime_vocabulary::caps::{LifecycleOps, StyleOps, ViewOps, VirtualizerOps};

    const WIN_W: f64 = 400.0;
    const WIN_H: f64 = 600.0;
    const ROW: f32 = 50.0;

    fn px(v: f32) -> Option<runtime_shared::Tokenized<Length>> {
        Some(Length::Px(v).into())
    }

    fn view_of(node: &IosNode) -> Retained<UIView> {
        let v: &UIView = node.as_view();
        unsafe { Retained::retain(v as *const UIView as *mut UIView) }.expect("retain")
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct UIEdgeInsets {
        top: f64,
        left: f64,
        bottom: f64,
        right: f64,
    }

    unsafe impl objc2::Encode for UIEdgeInsets {
        const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
            "UIEdgeInsets",
            &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING],
        );
    }

    fn spin() {
        #[link(name = "CoreFoundation", kind = "framework")]
        extern "C" {
            static kCFRunLoopDefaultMode: *const std::ffi::c_void;
            fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, ret: u8) -> i32;
        }
        unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 0) };
    }

    struct Mounted {
        backend: Rc<RefCell<IosBackend>>,
        _window: Retained<UIWindow>,
        list: IosNode,
        cv: Retained<UIView>,
        handle: VirtualizerHandle,
        keys: Rc<RefCell<Vec<u64>>>,
        sizes: Rc<RefCell<HashMap<u64, f32>>>,
        at_end: Rc<RefCell<Vec<bool>>>,
        start_reached: Rc<Cell<u32>>,
    }

    impl Mounted {
        fn settle(&self) {
            for _ in 0..4 {
                spin();
                let _: () = unsafe { msg_send![&self.cv, layoutIfNeeded] };
                self.backend.borrow_mut().run_layout();
            }
        }

        fn change(&self, keys: Vec<u64>) {
            *self.keys.borrow_mut() = keys;
            self.backend.borrow_mut().virtualizer_data_changed(&self.list);
            self.settle();
        }

        /// The offset as the author sees it (the handle's).
        fn offset(&self) -> f64 {
            self.handle.scroll_offset().1 as f64
        }

        /// The reader scrolls (through the handle, as a drag would land).
        fn scroll(&self, y: f64) {
            self.handle.scroll_to(0.0, y as f32);
            self.settle();
        }

        /// The top inset UIKit adds itself (the safe area).
        fn system_top(&self) -> f64 {
            let adjusted: UIEdgeInsets = unsafe { msg_send![&self.cv, adjustedContentInset] };
            let own: UIEdgeInsets = unsafe { msg_send![&self.cv, contentInset] };
            adjusted.top - own.top
        }

        fn max_offset(&self) -> f64 {
            let s: CGSize = unsafe { msg_send![&self.cv, contentSize] };
            (s.height - WIN_H).max(0.0)
        }
    }

    fn mount(mtm: MainThreadMarker, count: u64) -> Mounted {
        let backend = Rc::new(RefCell::new(IosBackend::new(mtm)));
        backend_ios::install_global_self(Rc::downgrade(&backend));
        let frame = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: WIN_W, height: WIN_H },
        };
        let window: Retained<UIWindow> =
            unsafe { msg_send_id![mtm.alloc::<UIWindow>(), initWithFrame: frame] };
        let _: () = unsafe { msg_send![&window, setHidden: false] };
        let host: Retained<UIView> =
            unsafe { msg_send_id![mtm.alloc::<UIView>(), initWithFrame: frame] };
        unsafe { window.addSubview(&host) };

        let keys = Rc::new(RefCell::new((0..count).collect::<Vec<u64>>()));
        let sizes: Rc<RefCell<HashMap<u64, f32>>> = Rc::default();
        let next_scope = Rc::new(Cell::new(1u64));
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
                let backend = backend.clone();
                Rc::new(move |_| {
                    let row = backend.borrow_mut().create_view(&AccessibilityProps::default());
                    (row, next_scope.replace(next_scope.get() + 1))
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
        let a11y = AccessibilityProps::default();
        let (list, cv, handle) = {
            let mut b = backend.borrow_mut();
            b.set_host_root(host);
            let mut root = b.create_view(&a11y);
            let full = StyleRules {
                width: px(WIN_W as f32),
                height: px(WIN_H as f32),
                ..Default::default()
            };
            b.apply_style(&root, &Rc::new(full.clone()));
            let list = b.create_virtualizer(callbacks, 0.0, VirtualLayout::default(), &a11y);
            // As the vocabulary does: before the first data change.
            b.configure_virtualizer_anchor(&list, anchor);
            b.apply_style(&list, &Rc::new(full));
            let cv = view_of(&list);
            let handle = b.make_virtualizer_handle(&list);
            b.insert(&mut root, list.clone());
            b.finish(root);
            b.virtualizer_data_changed(&list);
            b.run_layout();
            (list, cv, handle)
        };
        let m = Mounted {
            backend,
            _window: window,
            list,
            cv,
            handle,
            keys,
            sizes,
            at_end,
            start_reached,
        };
        m.settle();
        m
    }

    fn opens_at_its_end(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        assert_eq!(m.offset(), 60.0 * ROW as f64 - WIN_H, "opened at the end");
        assert!(m.handle.is_at_end());
    }

    fn stays_pinned_while_items_arrive(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        m.change((0..65).collect());
        assert_eq!(m.offset(), 65.0 * ROW as f64 - WIN_H, "still pinned after an append");
        // A row in view grows: still pinned.
        m.sizes.borrow_mut().insert(64, 2.0 * ROW);
        m.change((0..65).collect());
        assert_eq!(m.offset(), m.max_offset(), "still pinned after a growth");
    }

    fn keeps_the_readers_place_when_scrolled_up(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        m.scroll(1200.0);
        assert_eq!(m.offset(), 1200.0);
        assert!(!m.handle.is_at_end());
        // A page of older items arrives above.
        m.change((100..110).chain(0..60).collect());
        assert_eq!(m.offset(), 1200.0 + 10.0 * ROW as f64, "the same rows stay in view");
        // A new message arrives below: the reader is not moved.
        m.change((100..110).chain(0..61).collect());
        assert_eq!(m.offset(), 1700.0);
    }

    fn grows_rows_in_view_upward(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        m.scroll(1200.0);
        // Rows 24..36 are in view; the last one (35) keeps its distance
        // from the bottom edge when row 30 grows.
        m.sizes.borrow_mut().insert(30, ROW + 40.0);
        m.change((0..60).collect());
        assert_eq!(m.offset(), 1240.0, "the growth goes upward");
    }

    fn lays_short_content_at_its_end(mtm: MainThreadMarker) {
        let m = mount(mtm, 3);
        let o: CGPoint = unsafe { msg_send![&m.cv, contentOffset] };
        assert_eq!(o.y, -(WIN_H - 3.0 * ROW as f64), "rows sit at the bottom");
        // The offset reads as a start-anchored list's at its top: minus
        // the system's own inset (the simulator's top safe area, which
        // UIKit adds through `contentInsetAdjustmentBehavior`), never the
        // pad.
        assert_eq!(m.offset(), -m.system_top(), "the pad is not reported");
        assert!(m.handle.is_at_end());
        // It grows past the viewport: the pad goes, the list is pinned.
        m.change((0..20).collect());
        assert_eq!(m.offset(), 20.0 * ROW as f64 - WIN_H);
        let o: CGPoint = unsafe { msg_send![&m.cv, contentOffset] };
        assert_eq!(o.y, m.offset(), "no pad left");
    }

    fn reports_its_edges(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        assert_eq!(*m.at_end.borrow(), vec![true], "opens at its end");
        m.scroll(1200.0);
        assert_eq!(*m.at_end.borrow(), vec![true, false], "left the end");
        assert_eq!(m.start_reached.get(), 0);
        // 50pt from the top of the scroll range, which starts the system
        // inset above `contentOffset` 0.
        let sys = m.system_top();
        m.scroll(50.0 - sys);
        assert_eq!(m.start_reached.get(), 1, "near index 0");
        m.scroll(40.0 - sys);
        assert_eq!(m.start_reached.get(), 1, "edge-triggered");
    }

    fn handle_scrolls_to_the_end(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        m.scroll(300.0);
        m.handle.scroll_to_end();
        m.settle();
        assert_eq!(m.offset(), m.max_offset());
        // Pinned again: an append follows.
        m.change((0..62).collect());
        assert_eq!(m.offset(), 62.0 * ROW as f64 - WIN_H);
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_ios::install_scheduler();
        opens_at_its_end(mtm);
        stays_pinned_while_items_arrive(mtm);
        keeps_the_readers_place_when_scrolled_up(mtm);
        grows_rows_in_view_upward(mtm);
        lays_short_content_at_its_end(mtm);
        reports_its_edges(mtm);
        handle_scrolls_to_the_end(mtm);
        println!("flat_list_end_anchor: 7 passed");
    }
}
