//! A `flat_list` or `scroll_view` with a box shadow keeps clipping its
//! content on real UIKit, so its rows can't draw over the views around it
//! (#2898). Both are `UIScrollView`s, which clip with no style; the shadow
//! goes on a sibling layer in the parent rather than costing the clip, as for
//! `overflow: hidden` (`backend_apple_core::shadow::shadow_placement`).
//!
//! `harness = false`: UIKit is main-thread only. Build for the simulator and
//! run the binary there:
//!
//! ```sh
//! cargo test -p backend-ios-mobile --target aarch64-apple-ios-sim \
//!     --test scroll_clip_under_shadow --no-run
//! xcrun simctl spawn <udid> target/aarch64-apple-ios-sim/debug/deps/scroll_clip_under_shadow-<hash>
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
    use std::rc::Rc;

    use backend_ios::{IosBackend, IosNode};
    use objc2::rc::Retained;
    use objc2::runtime::NSObject;
    use objc2::{msg_send, msg_send_id};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use objc2_ui_kit::{UIView, UIWindow};
    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::{
        Color, Length, ScrollAxis, Shadow, StyleRules, VirtualLayout, VirtualizerCallbacks,
    };
    use runtime_vocabulary::caps::{LifecycleOps, ScrollOps, StyleOps, ViewOps, VirtualizerOps};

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

    fn spin() {
        #[link(name = "CoreFoundation", kind = "framework")]
        extern "C" {
            static kCFRunLoopDefaultMode: *const std::ffi::c_void;
            fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, ret: u8) -> i32;
        }
        unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 0) };
    }

    fn clips(view: &UIView) -> bool {
        unsafe { msg_send![view, clipsToBounds] }
    }

    fn shadow_opacity(layer: &NSObject) -> f32 {
        unsafe { msg_send![layer, shadowOpacity] }
    }

    /// Whether some layer other than `view`'s own, among its parent's
    /// sublayers, paints a shadow: the sibling.
    fn sibling_paints_a_shadow(view: &UIView) -> bool {
        let own: Retained<NSObject> = unsafe { msg_send_id![view, layer] };
        let parent: Retained<UIView> = unsafe { msg_send_id![view, superview] };
        let parent_layer: Retained<NSObject> = unsafe { msg_send_id![&parent, layer] };
        let subs: Option<Retained<objc2_foundation::NSArray<NSObject>>> =
            unsafe { msg_send_id![&parent_layer, sublayers] };
        subs.map(|subs| {
            subs.iter().any(|l| !std::ptr::eq(&*l, &*own) && shadow_opacity(&l) > 0.0)
        })
        .unwrap_or(false)
    }

    fn shadowed() -> StyleRules {
        StyleRules {
            width: px(WIN_W as f32),
            height: px(WIN_H as f32 / 2.0),
            shadow: Some(Shadow {
                x: 0.0,
                y: 4.0,
                blur: 12.0,
                color: Color::from("rgba(0,0,0,0.25)").into(),
            }),
            ..Default::default()
        }
    }

    fn callbacks(backend: &Rc<RefCell<IosBackend>>) -> VirtualizerCallbacks<IosNode> {
        let next_scope = Rc::new(Cell::new(1u64));
        let backend = backend.clone();
        VirtualizerCallbacks {
            item_count: Rc::new(|| 100),
            item_key: Rc::new(|i| i as u64),
            item_size: Rc::new(|_| ROW),
            measure_sizes: false,
            mount_item: Rc::new(move |_| {
                let row = backend.borrow_mut().create_view(&AccessibilityProps::default());
                (row, next_scope.replace(next_scope.get() + 1))
            }),
            release_item: Rc::new(|_| {}),
            set_measured_size: Rc::new(|_, _| {}),
            on_scroll: None,
            item_changed: None,
        }
    }

    /// Mount `make`'s node with `style` under a full-window root, and return
    /// it with its view.
    fn mount(
        mtm: MainThreadMarker,
        style: StyleRules,
        make: impl FnOnce(&Rc<RefCell<IosBackend>>) -> IosNode,
    ) -> (Rc<RefCell<IosBackend>>, Retained<UIWindow>, IosNode, Retained<UIView>) {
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
        let node = make(&backend);
        {
            let mut b = backend.borrow_mut();
            b.set_host_root(host);
            let a11y = AccessibilityProps::default();
            let mut root = b.create_view(&a11y);
            let full = StyleRules {
                width: px(WIN_W as f32),
                height: px(WIN_H as f32),
                ..Default::default()
            };
            b.apply_style(&root, &Rc::new(full));
            b.apply_style(&node, &Rc::new(style));
            b.insert(&mut root, node.clone());
            b.finish(root);
            b.run_layout();
        }
        for _ in 0..4 {
            spin();
            backend.borrow_mut().run_layout();
        }
        let view = view_of(&node);
        (backend, window, node, view)
    }

    /// Regression (#2898): the own-layer shadow branch cleared the
    /// collection view's `clipsToBounds`, and the list's rows drew over the
    /// views above and below it.
    fn regression_a_shadowed_flat_list_clips_its_rows(mtm: MainThreadMarker) {
        let (backend, _window, list, cv) = mount(mtm, shadowed(), |b| {
            let cbs = callbacks(b);
            let list = b.borrow_mut().create_virtualizer(
                cbs,
                0.0,
                VirtualLayout::default(),
                &AccessibilityProps::default(),
            );
            b.borrow_mut().virtualizer_data_changed(&list);
            list
        });
        assert!(clips(&cv), "a flat_list with a shadow still clips its rows");
        assert!(sibling_paints_a_shadow(&cv), "the shadow is painted, on the sibling");
        // A row scrolled above the list is outside its bounds; the clip is
        // what keeps it from being drawn there.
        backend.borrow().make_virtualizer_handle(&list).scroll_to(0.0, 10.0 * ROW);
        spin();
        assert!(clips(&cv), "still clipped after a scroll");

        // The shadow goes: still clipped, and no shadow left on any layer.
        let plain = StyleRules { shadow: None, ..shadowed() };
        backend.borrow_mut().apply_style(&list, &Rc::new(plain));
        assert!(clips(&cv), "a flat_list with no shadow clips");
        assert!(!sibling_paints_a_shadow(&cv), "the sibling's shadow is cleared");
    }

    fn regression_a_shadowed_scroll_view_clips_its_content(mtm: MainThreadMarker) {
        let (_backend, _window, _scroll, view) = mount(mtm, shadowed(), |b| {
            b.borrow_mut().create_scroll_view(
                ScrollAxis::Vertical,
                None,
                &AccessibilityProps::default(),
            )
        });
        assert!(clips(&view), "a scroll_view with a shadow still clips its content");
        assert!(sibling_paints_a_shadow(&view), "the shadow is painted, on the sibling");
    }

    /// A plain view with a shadow and no `overflow` stays unmasked, with the
    /// shadow on its own layer.
    fn a_shadowed_plain_view_stays_unmasked(mtm: MainThreadMarker) {
        let (_backend, _window, _node, view) = mount(mtm, shadowed(), |b| {
            b.borrow_mut().create_view(&AccessibilityProps::default())
        });
        assert!(!clips(&view), "a plain view does not clip");
        let own: Retained<NSObject> = unsafe { msg_send_id![&view, layer] };
        assert!(shadow_opacity(&own) > 0.0, "its shadow is on its own layer");
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_ios::install_scheduler();
        regression_a_shadowed_flat_list_clips_its_rows(mtm);
        regression_a_shadowed_scroll_view_clips_its_content(mtm);
        a_shadowed_plain_view_stays_unmasked(mtm);
        println!("scroll_clip_under_shadow: 3 passed");
    }
}
