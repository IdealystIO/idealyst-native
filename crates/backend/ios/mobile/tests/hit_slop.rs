//! Hit slop on real UIKit: where a press that lands past a control's box
//! goes (`StyleRules::hit_slop_*`, `min_hit_size`). Simulator only; the
//! pure decisions are tested on any host in `src/hit_slop_policy.rs`, and
//! the rules in `runtime_shared::touch::hit_slop`.
//!
//! What a test process can't do is send UIKit a real touch (`UITouch` and
//! `UIEvent` have no public constructors with a phase and location), so
//! this drives the one thing slop changes, `hitTest:withEvent:` from the
//! window down, with a `UIEvent` subclass whose `type` is
//! `UIEventTypeTouches` (a bare `UIEvent` answers -1) standing for a press
//! and a nil event for everything else.
//!
//! # T-14: the checklist that needs a finger
//!
//! Run in a simulator or on a phone, on a screen with controls that have
//! `hit_slop` or `min_hit_size`. Each press must fire once; the pressed
//! style comes on at touch-down and goes off on release.
//!
//! `examples/hit-slop-demo` is the screen for this list: its sections 1 to 13 hold
//! every step below, each control with a press counter and a `test_id`.
//!
//! - UC-1: a 28 pt pressable with `min_hit_size: 44`. Press 6 pt below it,
//!   on empty space: it shows pressed and fires on release. Lift 6 pt
//!   below it too (still inside the tap area): fires. Lift 30 pt away:
//!   does not fire.
//! - UC-2: two such buttons 10 pt apart. 4 pt from the left one presses
//!   the left; a press on the right one's box presses the right.
//! - UC-3: a pressable row with a small trailing button. 5 pt from the
//!   button: the button fires, the row does not.
//! - UC-4: a button flush with a scroll view's bottom edge. A press below
//!   the scroll view presses nothing.
//! - UC-5: start a swipe in slop inside a list: the list scrolls, nothing
//!   fires.
//! - UC-6: a toast over a button. A press on the toast near the button
//!   does not press the button.
//! - A UIKit `button` (`UIButton`) and a `toggle` (`UISwitch`) with
//!   `min_hit_size`: pressed 6 pt outside their box they fire from slop.
//!   This is the one part only a device can prove: whether UIKit's own
//!   control decides "touch up inside" for a touch that began outside its
//!   bounds (UIControl tracking, the switch's own gesture).
//! - A text field and a text area with slop: a press 5 pt outside focuses
//!   it and raises the keyboard (UC-7), and the app-wide keyboard dismissal
//!   does not fire for that press.
//! - An unstyled screen, and a mouse secondary click or a hover over a
//!   slop area: behave as before.
//! - Press-down pressable, a press-and-hold (long press) and a drag that
//!   starts in slop: as on the box.
//!
//! With `idb`: a tap without `--duration` is too short for a `UISwitch`, on
//! its box too, so tap for about 0.1 s. A pressable's tap recognizer gives up
//! on a hold of several seconds, on the box as in slop. `idb` has no mouse.
//!
//! `harness = false`: UIKit is main-thread only. Build for the simulator
//! and run the binary there:
//!
//! ```sh
//! cargo test -p backend-ios-mobile --target aarch64-apple-ios-sim \
//!     --test hit_slop --no-run
//! xcrun simctl spawn booted target/aarch64-apple-ios-sim/debug/deps/hit_slop-<hash>
//! ```

#[cfg(not(target_os = "ios"))]
fn main() {}

#[cfg(target_os = "ios")]
fn main() {
    imp::run();
}

#[cfg(target_os = "ios")]
mod imp {
    use std::rc::Rc;

    use backend_ios::{IosBackend, IosNode};
    use objc2::rc::Retained;
    use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use objc2_ui_kit::{UIEvent, UIView, UIWindow};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::{Length, StyleRules};
    use runtime_vocabulary::caps::{PressableOps, StyleOps, ViewOps};

    /// `UIEventTypeTouches`, the `type` of UIKit's own touch events.
    const TOUCHES: isize = 0;

    declare_class!(
        /// The event of a touch, as far as `hitTest:withEvent:` can tell.
        struct TouchesEvent;

        unsafe impl ClassType for TouchesEvent {
            type Super = UIEvent;
            type Mutability = mutability::MainThreadOnly;
            const NAME: &'static str = "IdealystHitSlopTestTouchesEvent";
        }

        impl DeclaredClass for TouchesEvent {}

        unsafe impl TouchesEvent {
            #[method(type)]
            fn event_type(&self) -> isize {
                TOUCHES
            }
        }
    );

    fn frame(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } }
    }

    fn slop_style(min_hit_size: Option<f32>, top: Option<f32>) -> Rc<StyleRules> {
        Rc::new(StyleRules {
            min_hit_size: min_hit_size.map(|v| Length::Px(v).into()),
            hit_slop_top: top.map(|v| Length::Px(v).into()),
            ..Default::default()
        })
    }

    /// The window holds a framework `view` as its root, the outermost
    /// framework view on every touch's path, as in an app.
    struct Scene {
        window: Retained<UIWindow>,
        _root_node: IosNode,
        root: Retained<UIView>,
        press: Retained<TouchesEvent>,
    }

    fn scene(mtm: MainThreadMarker, backend: &mut IosBackend) -> Scene {
        let window: Retained<UIWindow> =
            unsafe { msg_send_id![mtm.alloc::<UIWindow>(), initWithFrame: frame(0.0, 0.0, 400.0, 800.0)] };
        let _: () = unsafe { msg_send![&window, makeKeyAndVisible] };
        let root_node = backend.create_view(&AccessibilityProps::default());
        let root: Retained<UIView> =
            unsafe { Retained::retain(root_node.as_view() as *const UIView as *mut UIView) }.expect("retain");
        let _: () = unsafe { msg_send![&*root, setFrame: frame(0.0, 0.0, 400.0, 800.0)] };
        let _: () = unsafe { msg_send![&window, addSubview: &*root] };
        let press: Retained<TouchesEvent> = unsafe { msg_send_id![mtm.alloc::<TouchesEvent>(), init] };
        Scene { window, _root_node: root_node, root, press }
    }

    fn pressable(backend: &mut IosBackend, scene: &Scene, parent: &UIView, rect: CGRect, style: Rc<StyleRules>) -> IosNode {
        let node = backend.create_pressable(Rc::new(|| {}), &AccessibilityProps::default());
        backend.apply_style(&node, &style);
        unsafe {
            let _: () = msg_send![node.as_view(), setFrame: rect];
            let _: () = msg_send![parent, addSubview: node.as_view()];
        }
        let _ = scene;
        node
    }

    fn hit(scene: &Scene, x: f64, y: f64, with_press: bool) -> Option<Retained<UIView>> {
        let p = CGPoint { x, y };
        if with_press {
            unsafe { msg_send_id![&scene.window, hitTest: p, withEvent: &*scene.press] }
        } else {
            let none: Option<&UIEvent> = None;
            unsafe { msg_send_id![&scene.window, hitTest: p, withEvent: none] }
        }
    }

    fn is(hit: &Option<Retained<UIView>>, view: &UIView) -> bool {
        hit.as_ref().is_some_and(|h| std::ptr::eq(&**h, view))
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("main thread");
        let mut backend = IosBackend::new(mtm);
        near_miss_goes_to_the_control(mtm, &mut backend);
        neighbours_split_the_gap(mtm, &mut backend);
        a_press_inside_the_owner_keeps_the_owner(mtm, &mut backend);
        slop_stops_at_a_clipping_ancestor(mtm, &mut backend);
        a_cover_blocks_slop(mtm, &mut backend);
        a_style_that_drops_slop_drops_it(mtm, &mut backend);
        println!("hit_slop: ok");
    }

    /// UC-1: 28 pt control, 44 pt tap area: 6 pt below is the control; a nil
    /// event (not a press) and 12 pt below are not.
    fn near_miss_goes_to_the_control(mtm: MainThreadMarker, backend: &mut IosBackend) {
        let s = scene(mtm, backend);
        let b = pressable(backend, &s, &s.root, frame(100.0, 100.0, 28.0, 28.0), slop_style(Some(44.0), None));
        assert!(is(&hit(&s, 114.0, 134.0, true), b.as_view()), "6 pt below, a press");
        assert!(!is(&hit(&s, 114.0, 134.0, false), b.as_view()), "a nil event uses the box");
        assert!(!is(&hit(&s, 114.0, 150.0, true), b.as_view()), "past the reach");
        assert!(is(&hit(&s, 114.0, 134.0, true), b.as_view()), "asking again gives the same answer");
    }

    /// UC-2: two buttons 10 pt apart; the gap splits down the middle.
    fn neighbours_split_the_gap(mtm: MainThreadMarker, backend: &mut IosBackend) {
        let s = scene(mtm, backend);
        let l = pressable(backend, &s, &s.root, frame(100.0, 100.0, 28.0, 28.0), slop_style(Some(48.0), None));
        let r = pressable(backend, &s, &s.root, frame(138.0, 100.0, 28.0, 28.0), slop_style(Some(48.0), None));
        assert!(is(&hit(&s, 131.0, 114.0, true), l.as_view()), "4 pt from the left one");
        assert!(is(&hit(&s, 135.0, 114.0, true), r.as_view()), "nearer the right one");
        assert!(is(&hit(&s, 145.0, 114.0, true), r.as_view()), "on the right one's box");
    }

    /// UC-3: a small button in a pressable row beats the row.
    fn a_press_inside_the_owner_keeps_the_owner(mtm: MainThreadMarker, backend: &mut IosBackend) {
        let s = scene(mtm, backend);
        let row = pressable(backend, &s, &s.root, frame(0.0, 0.0, 400.0, 60.0), Rc::new(StyleRules::default()));
        let b = pressable(backend, &s, row.as_view(), frame(340.0, 16.0, 28.0, 28.0), slop_style(Some(44.0), None));
        assert!(is(&hit(&s, 373.0, 30.0, true), b.as_view()), "5 pt from the button, in the row");
        assert!(is(&hit(&s, 100.0, 30.0, true), row.as_view()), "elsewhere in the row");
    }

    /// UC-4: a button flush with a clipping container's edge gets no slop
    /// outside it.
    fn slop_stops_at_a_clipping_ancestor(mtm: MainThreadMarker, backend: &mut IosBackend) {
        let s = scene(mtm, backend);
        let clip = backend.create_view(&AccessibilityProps::default());
        unsafe {
            let _: () = msg_send![clip.as_view(), setFrame: frame(0.0, 0.0, 400.0, 200.0)];
            let _: () = msg_send![clip.as_view(), setClipsToBounds: true];
            let _: () = msg_send![&*s.root, addSubview: clip.as_view()];
        }
        let b = pressable(backend, &s, clip.as_view(), frame(100.0, 172.0, 28.0, 28.0), slop_style(Some(44.0), None));
        assert!(is(&hit(&s, 114.0, 195.0, true), b.as_view()), "inside the container");
        assert!(!is(&hit(&s, 114.0, 206.0, true), b.as_view()), "below it");
    }

    /// UC-6: a view that takes presses over the probe point blocks slop.
    fn a_cover_blocks_slop(mtm: MainThreadMarker, backend: &mut IosBackend) {
        let s = scene(mtm, backend);
        let b = pressable(backend, &s, &s.root, frame(100.0, 100.0, 28.0, 28.0), slop_style(Some(44.0), None));
        let cover = pressable(backend, &s, &s.root, frame(90.0, 90.0, 60.0, 60.0), Rc::new(StyleRules::default()));
        assert!(is(&hit(&s, 114.0, 134.0, true), cover.as_view()), "the cover keeps its press");
        let _ = b;
    }

    /// A style that stops asking for slop leaves nothing behind.
    fn a_style_that_drops_slop_drops_it(mtm: MainThreadMarker, backend: &mut IosBackend) {
        let s = scene(mtm, backend);
        let b = pressable(backend, &s, &s.root, frame(100.0, 100.0, 28.0, 28.0), slop_style(None, Some(10.0)));
        assert!(is(&hit(&s, 114.0, 94.0, true), b.as_view()), "10 pt of top slop");
        backend.apply_style(&b, &Rc::new(StyleRules::default()));
        assert!(!is(&hit(&s, 114.0, 94.0, true), b.as_view()), "no slop once the style drops it");
    }
}
