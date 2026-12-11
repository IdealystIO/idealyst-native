//! An end-anchored (`ListAnchor::End`) `flat_list` on real UIKit: it opens
//! at its end, stays pinned while items arrive, keeps the reader's place
//! when rows above them change, pads short content to its end, reports its
//! edges, keeps the reader's place without stopping a fling, and lands a
//! `scroll_to_index` jump on its row across rows still to be sized. The same
//! cases as backend-web's `an_end_anchored_flat_list_*` browser tests; the
//! rules are `runtime_shared::primitives::virtualizer_anchor`'s.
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
    use std::ffi::{c_char, c_void};
    use std::rc::Rc;

    use backend_ios::{IosBackend, IosNode};
    use objc2::rc::Retained;
    use objc2::{msg_send, msg_send_id};
    use objc2::Encode as _;
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use objc2_ui_kit::{UIView, UIWindow};
    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::virtualizer::{ContentInset, VirtualizerHandle};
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
        mount_with(mtm, count, None)
    }

    /// `mount`, with a content inset set before the first fill (as the
    /// vocabulary's handler sets it).
    fn mount_with(mtm: MainThreadMarker, count: u64, inset: Option<ContentInset>) -> Mounted {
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
            if let Some(inset) = inset {
                b.set_virtualizer_content_inset(&list, inset);
            }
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

    /// The anchor corrects `contentOffset` after rows change size, and rows
    /// are measured as they scroll in, so corrections land mid-fling.
    /// `setContentOffset:animated:` (even NO) stops a fling's deceleration,
    /// so a correction made that way ended every fling (#2874). A test
    /// process has no `UIApplication`, so no fling runs in it to watch
    /// stop; instead the list's class reports a deceleration in flight and
    /// records every `setContentOffset:animated:` the backend sends it.
    ///
    /// With no fling, the correction must still go through
    /// `setContentOffset:animated:NO`: that is what stops UIKit's own
    /// animated offset adjustment after measured rows shrink the content,
    /// which otherwise drags the list back from its end as it opens. That
    /// animation does not run here either, so this half checks the call.
    fn regression_an_anchor_correction_never_stops_a_fling(mtm: MainThreadMarker) {
        install_list_overrides();
        for (decelerating, stops) in [(true, 0), (false, 1)] {
            let m = mount(mtm, 60);
            m.scroll(1200.0);
            DECELERATING.with(|d| d.set(decelerating));
            STOPPING_SETS.with(|n| n.set(0));
            // A row above the viewport grows: the anchor shifts the offset
            // by its growth to keep the rows in view still.
            m.sizes.borrow_mut().insert(0, ROW + 40.0);
            m.change((0..60).collect());
            DECELERATING.with(|d| d.set(false));
            assert_eq!(m.offset(), 1240.0, "the anchor corrected (decelerating: {decelerating})");
            assert_eq!(
                STOPPING_SETS.with(|n| n.get()),
                stops,
                "setContentOffset:animated: calls by the correction (decelerating: {decelerating})",
            );
        }
    }

    thread_local! {
        static STOPPING_SETS: Cell<u32> = const { Cell::new(0) };
        static SUPER_SET: Cell<Option<SetOffsetAnimated>> = const { Cell::new(None) };
        static DECELERATING: Cell<bool> = const { Cell::new(false) };
    }

    unsafe extern "C" fn reported_decelerating(_this: *mut c_void, _sel: *const c_void) -> bool {
        DECELERATING.with(|d| d.get())
    }

    type SetOffsetAnimated = unsafe extern "C" fn(*mut c_void, *const c_void, CGPoint, bool);

    unsafe extern "C" fn counting_set_offset(this: *mut c_void, sel: *const c_void, to: CGPoint, animated: bool) {
        if sent_by_rust() {
            STOPPING_SETS.with(|n| n.set(n.get() + 1));
        }
        let inherited = SUPER_SET.with(|s| s.get()).expect("installed");
        inherited(this, sel, to, animated);
    }

    /// Whether the nearest caller past objc2's send glue is Rust (the
    /// backend) rather than an Objective-C method. UIKit sends
    /// `setContentOffset:animated:` itself when the content size changes
    /// (`-[UIScrollView _adjustContentOffsetIfNecessary]`), and skips that
    /// while the reader drags or a fling decelerates, so only the
    /// backend's own calls count.
    fn sent_by_rust() -> bool {
        let trace = std::backtrace::Backtrace::force_capture().to_string();
        let frames: Vec<&str> = trace
            .lines()
            .map(str::trim)
            .filter(|l| l.split_once(": ").is_some_and(|(n, _)| n.chars().all(|c| c.is_ascii_digit())))
            .map(|l| l.split_once(": ").map_or(l, |(_, f)| f))
            .collect();
        let me = frames.iter().position(|f| f.contains("counting_set_offset")).expect("own frame");
        frames[me + 1..]
            .iter()
            .find(|f| !f.contains("objc2"))
            .is_some_and(|f| !f.starts_with("-[") && !f.starts_with("+["))
    }

    /// Override two inherited methods on `IdealystCollectionView`:
    /// `setContentOffset:animated:` counts the backend's calls, then calls
    /// UIKit's; `isDecelerating` reports [`DECELERATING`].
    fn install_list_overrides() {
        extern "C" {
            fn objc_getClass(name: *const c_char) -> *mut c_void;
            fn sel_registerName(name: *const c_char) -> *const c_void;
            fn class_getMethodImplementation(cls: *mut c_void, sel: *const c_void) -> *const c_void;
            fn class_addMethod(cls: *mut c_void, sel: *const c_void, imp: *const c_void, types: *const c_char) -> bool;
        }
        if SUPER_SET.with(|s| s.get()).is_some() {
            return;
        }
        unsafe {
            let ours = objc_getClass(c"IdealystCollectionView".as_ptr());
            let uikit = objc_getClass(c"UICollectionView".as_ptr());
            assert!(!ours.is_null() && !uikit.is_null());
            let set = sel_registerName(c"setContentOffset:animated:".as_ptr());
            let inherited: SetOffsetAnimated = std::mem::transmute(class_getMethodImplementation(uikit, set));
            SUPER_SET.with(|s| s.set(Some(inherited)));
            let types = format!("v@:{}B\0", CGPoint::ENCODING);
            let added = class_addMethod(ours, set, counting_set_offset as *const c_void, types.as_ptr().cast());
            assert!(added, "IdealystCollectionView overrides setContentOffset:animated: itself");
            let decel = sel_registerName(c"isDecelerating".as_ptr());
            let added = class_addMethod(ours, decel, reported_decelerating as *const c_void, c"B@:".as_ptr());
            assert!(added, "IdealystCollectionView overrides isDecelerating itself");
        }
    }

    impl Mounted {
        fn set_inset(&self, start: f32, end: f32) {
            self.backend.borrow_mut().set_virtualizer_content_inset(&self.list, ContentInset::new(start, end));
            self.settle();
        }

        fn own_insets(&self) -> UIEdgeInsets {
            unsafe { msg_send![&self.cv, contentInset] }
        }
    }

    /// #2866: an end inset (room for a reply box) is scroll range after
    /// the last row. The list opens with its last row that far above the
    /// viewport's bottom and stays pinned while the inset grows.
    fn opens_with_its_last_row_clear_of_an_end_inset(mtm: MainThreadMarker) {
        let m = mount_with(mtm, 60, Some(ContentInset::new(0.0, 80.0)));
        let content = 60.0 * ROW as f64;
        assert_eq!(m.offset(), content + 80.0 - WIN_H, "the last row rests 80 above the edge");
        assert!(m.handle.is_at_end());
        // The reply box grows: still pinned, the last row rides up with it.
        m.set_inset(0.0, 140.0);
        assert_eq!(m.offset(), content + 140.0 - WIN_H);
        assert!(m.handle.is_at_end());
        // And shrinks back.
        m.set_inset(0.0, 80.0);
        assert_eq!(m.offset(), content + 80.0 - WIN_H);
    }

    /// A start inset moves every row down by itself; a reader scrolled up
    /// keeps the same rows in view. Offsets count from the inset's top.
    fn a_start_inset_keeps_a_scrolled_up_readers_rows(mtm: MainThreadMarker) {
        let m = mount(mtm, 60);
        m.scroll(1200.0);
        m.set_inset(30.0, 0.0);
        assert_eq!(m.offset(), 1230.0, "the rows in view moved down 30 with the inset, and so did the offset");
        assert!(!m.handle.is_at_end());
    }

    /// Short content sits against the end inset, with no scroll range.
    fn short_content_sits_against_the_end_inset(mtm: MainThreadMarker) {
        let m = mount_with(mtm, 3, Some(ContentInset::new(10.0, 100.0)));
        let own = m.own_insets();
        assert_eq!(own.bottom, 100.0, "the end inset");
        // Leading: the start inset plus the pad that sits the rows at the
        // end, which leaves out the system's own top inset (the safe area).
        let pad = WIN_H - m.system_top() - 10.0 - 3.0 * ROW as f64 - 100.0;
        assert_eq!(own.top, 10.0 + pad);
        assert!(m.handle.is_at_end());
    }

    /// Where row `index` of a MEASURED list (rows 18 tall, estimated at 60)
    /// starts, from the top of the viewport, after `scroll_to_index(index)`
    /// and the layout passes that follow.
    fn jumped_row_top(mtm: MainThreadMarker, anchor: ListAnchor, index: usize) -> f64 {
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
        let measured: Rc<RefCell<HashMap<u64, f32>>> = Rc::default();
        let scope_index: Rc<RefCell<HashMap<u64, usize>>> = Rc::default();
        let mounted: Rc<RefCell<HashMap<usize, IosNode>>> = Rc::default();
        let next_scope = Rc::new(Cell::new(1u64));
        let callbacks = VirtualizerCallbacks {
            item_count: Rc::new(|| 300),
            item_key: Rc::new(|i| i as u64),
            item_size: {
                let measured = measured.clone();
                Rc::new(move |i| measured.borrow().get(&(i as u64)).copied().unwrap_or(60.0))
            },
            measure_sizes: true,
            mount_item: {
                let (backend, scope_index, mounted) = (backend.clone(), scope_index.clone(), mounted.clone());
                Rc::new(move |i| {
                    let mut b = backend.borrow_mut();
                    let row = b.create_view(&AccessibilityProps::default());
                    b.apply_style(&row, &Rc::new(StyleRules { height: px(18.0), ..Default::default() }));
                    let id = next_scope.replace(next_scope.get() + 1);
                    scope_index.borrow_mut().insert(id, i);
                    mounted.borrow_mut().insert(i, row.clone());
                    (row, id)
                })
            },
            release_item: Rc::new(|_| {}),
            set_measured_size: {
                let (measured, scope_index) = (measured.clone(), scope_index.clone());
                Rc::new(move |id, size| {
                    if let Some(i) = scope_index.borrow().get(&id) {
                        measured.borrow_mut().insert(*i as u64, size);
                    }
                })
            },
            on_scroll: None,
            item_changed: None,
        };
        let a11y = AccessibilityProps::default();
        let (list, cv, handle) = {
            let mut b = backend.borrow_mut();
            b.set_host_root(host);
            let mut root = b.create_view(&a11y);
            let full = StyleRules { width: px(WIN_W as f32), height: px(WIN_H as f32), ..Default::default() };
            b.apply_style(&root, &Rc::new(full.clone()));
            let list = b.create_virtualizer(callbacks, 0.0, VirtualLayout::default(), &a11y);
            b.configure_virtualizer_anchor(&list, VirtualizerAnchor { anchor, ..Default::default() });
            b.apply_style(&list, &Rc::new(full));
            let cv = view_of(&list);
            let handle = b.make_virtualizer_handle(&list);
            b.insert(&mut root, list.clone());
            b.finish(root);
            b.virtualizer_data_changed(&list);
            b.run_layout();
            (list, cv, handle)
        };
        let settle = || {
            for _ in 0..6 {
                spin();
                let _: () = unsafe { msg_send![&cv, layoutIfNeeded] };
                backend.borrow_mut().run_layout();
            }
        };
        settle();
        handle.scroll_to_index(index);
        settle();
        let row = view_of(&mounted.borrow()[&index]);
        let at: CGPoint = unsafe { msg_send![&row, convertPoint: CGPoint { x: 0.0, y: 0.0 }, toView: &*cv] };
        let offset: CGPoint = unsafe { msg_send![&cv, contentOffset] };
        let adjusted: UIEdgeInsets = unsafe { msg_send![&cv, adjustedContentInset] };
        drop(list);
        at.y - offset.y - adjusted.top
    }

    /// REGRESSION (#2965): `scroll_to_index` across rows not sized yet.
    /// UIKit placed the row by the rows' 60 pt estimates and the rows then
    /// sized to 18, moving it 22 pt above the top; an end-anchored list
    /// then kept its LAST row in view still as they sized, which put the
    /// row 440 pt down a 600 pt list.
    fn regression_scroll_to_index_lands_on_a_measured_row(mtm: MainThreadMarker) {
        for anchor in [ListAnchor::Start, ListAnchor::End] {
            let top = jumped_row_top(mtm, anchor, 50);
            assert!(top.abs() < 0.5, "{anchor:?}: row 50 starts {top} pt from the top");
        }
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_ios::install_scheduler();
        regression_scroll_to_index_lands_on_a_measured_row(mtm);
        opens_at_its_end(mtm);
        stays_pinned_while_items_arrive(mtm);
        keeps_the_readers_place_when_scrolled_up(mtm);
        grows_rows_in_view_upward(mtm);
        lays_short_content_at_its_end(mtm);
        reports_its_edges(mtm);
        handle_scrolls_to_the_end(mtm);
        regression_an_anchor_correction_never_stops_a_fling(mtm);
        opens_with_its_last_row_clear_of_an_end_inset(mtm);
        a_start_inset_keeps_a_scrolled_up_readers_rows(mtm);
        short_content_sits_against_the_end_inset(mtm);
        println!("flat_list_end_anchor: 12 passed");
    }
}
