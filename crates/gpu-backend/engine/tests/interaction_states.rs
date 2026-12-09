//! `state hovered` / `state pressed` on the GPU engine: the host drives a
//! node's interaction states from the pointer as web's `:hover` / `:active`
//! do. Each state here sets a different width, so a frame's layout shows
//! which states the node's style holds; no GPU needed.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use render_wgpu::api::{PointerButton, PointerEvent, PointerId};
use render_wgpu::newcore::{self, NewCoreApp};
use render_wgpu::{Host, NativeSkin, WgpuNode};
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::{ColorScheme, Length, Platform, StyleRules, StyleSheet};
use runtime_vocabulary::{pressable, view};

thread_local! {
    static MICROTASKS: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> =
        RefCell::new(VecDeque::new());
}

struct TestScheduler;
struct InertHandle;
impl ScheduleHandle for InertHandle {
    fn cancel(&mut self) {}
}
// SAFETY: zero-sized; all state is thread-local.
unsafe impl Send for TestScheduler {}
unsafe impl Sync for TestScheduler {}

impl Scheduler for TestScheduler {
    fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
        MICROTASKS.with(|q| q.borrow_mut().push_back(f));
    }
    fn after_animation_frame(&self, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn after_ms(&self, _ms: i32, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn drain_buffered_microtasks(&self) {
        while let Some(f) = MICROTASKS.with(|q| q.borrow_mut().pop_front()) {
            f();
        }
    }
}

const VIEWPORT: f32 = 200.0;
const REST: f32 = 100.0;
const HOVERED: f32 = 110.0;
const PRESSED: f32 = 120.0;

/// Rest, hovered and pressed widths. Height is fixed so a node stays
/// under the pointer whatever its width.
fn stateful() -> Rc<StyleSheet> {
    let r = |w: f32| StyleRules {
        width: Some(Length::Px(w).into()),
        height: Some(Length::Px(50.0).into()),
        ..Default::default()
    };
    Rc::new(
        StyleSheet::new(move |_| r(REST))
            .variant("__state_hovered", "on", move |_| r(HOVERED))
            .variant("__state_pressed", "on", move |_| r(PRESSED)),
    )
}

struct Fixture {
    app: NewCoreApp,
    host: Host,
}

fn mount(build: impl FnOnce() -> runtime_scene::Element + 'static) -> Fixture {
    install_scheduler(Box::new(TestScheduler));
    let mut host = Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    host.set_viewport(VIEWPORT, VIEWPORT);
    let app = newcore::start(host.backend().clone(), |_| {}, build);
    let f = Fixture { app, host };
    f.frame();
    f
}

impl Fixture {
    fn frame(&self) {
        self.app.world().flush();
        runtime_shared::scheduling::drain_buffered_microtasks();
        render_wgpu::lay_out(self.host.backend(), [VIEWPORT, VIEWPORT]);
    }

    /// The width of the `n`th node (depth first) styled by the sheet.
    fn width(&self, n: usize) -> f32 {
        fn collect(node: &WgpuNode, out: &mut Vec<WgpuNode>) {
            if node.borrow().state_setter.is_some() {
                out.push(node.clone());
            }
            for c in node.borrow().children.clone() {
                collect(&c, out);
            }
        }
        let root = self.host.backend().borrow().root().expect("root");
        let mut nodes = Vec::new();
        collect(&root, &mut nodes);
        let node = nodes.get(n).unwrap_or_else(|| panic!("styled node {n}"));
        self.host.backend().borrow().layout_frame(node).width
    }

    fn mouse(&mut self, x: f32, y: f32) {
        self.host.pointer_move(PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: (x, y) });
        self.frame();
    }

    fn down(&mut self, x: f32, y: f32) {
        self.host.pointer_down(PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: (x, y) });
        self.frame();
    }

    fn up(&mut self, x: f32, y: f32) {
        self.host.pointer_up(PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: (x, y) });
        self.frame();
    }
}

fn sized(w: f32, h: f32) -> StyleRules {
    StyleRules { width: Some(Length::Px(w).into()), height: Some(Length::Px(h).into()), ..Default::default() }
}

#[test]
fn regression_gpu_pressable_was_never_hovered() {
    let mut f = mount(|| view().child(pressable(|| {}).style(stateful()).build()).build());
    assert_eq!(f.width(0), REST);
    f.mouse(10.0, 10.0);
    assert_eq!(f.width(0), HOVERED, "under the mouse");
    f.mouse(10.0, 150.0);
    assert_eq!(f.width(0), REST, "the mouse left");
}

#[test]
fn a_pressable_is_pressed_while_held() {
    let mut f = mount(|| view().child(pressable(|| {}).style(stateful()).build()).build());
    f.down(10.0, 10.0);
    assert_eq!(f.width(0), PRESSED);
    f.up(10.0, 10.0);
    assert_eq!(f.width(0), HOVERED, "released, still under the mouse");
}

/// `:hover` applies to any element, not only pressable ones.
#[test]
fn regression_gpu_plain_view_was_never_hovered() {
    let mut f = mount(|| view().child(view().style(stateful()).build()).build());
    f.mouse(10.0, 10.0);
    assert_eq!(f.width(0), HOVERED);
}

/// `:active` applies to any element under a press, as on web.
#[test]
fn regression_gpu_plain_view_was_never_pressed() {
    let mut f = mount(|| view().child(view().style(stateful()).build()).build());
    f.down(10.0, 10.0);
    assert_eq!(f.width(0), PRESSED);
    f.up(10.0, 10.0);
    assert_eq!(f.width(0), HOVERED);
}

/// A styled container around a pressable is hovered and pressed with it,
/// as `:hover` / `:active` match ancestors.
#[test]
fn regression_gpu_ancestor_of_the_pressed_node_was_not_pressed() {
    let mut f = mount(|| {
        view()
            .child(
                view()
                    .style(stateful())
                    .child(pressable(|| {}).style(sized(40.0, 40.0)).build())
                    .build(),
            )
            .build()
    });
    f.mouse(5.0, 5.0);
    assert_eq!(f.width(0), HOVERED, "hover reaches the ancestor");
    f.down(5.0, 5.0);
    assert_eq!(f.width(0), PRESSED, "press reaches the ancestor");
    f.up(5.0, 5.0);
    assert_eq!(f.width(0), HOVERED, "released");
}

/// `on_hover` hears the mouse enter and leave, including leaving the
/// window.
#[test]
fn regression_gpu_on_hover_never_fired() {
    let seen: Rc<RefCell<Vec<bool>>> = Rc::default();
    let s = seen.clone();
    let mut f = mount(move || {
        view()
            .child(view().style(sized(50.0, 50.0)).on_hover(move |h| s.borrow_mut().push(h)).build())
            .build()
    });
    f.mouse(10.0, 10.0);
    f.mouse(20.0, 20.0);
    f.mouse(10.0, 150.0);
    f.mouse(10.0, 10.0);
    f.host.pointer_left();
    f.frame();
    assert_eq!(*seen.borrow(), [true, false, true, false]);
}

#[test]
fn leaving_the_window_ends_hover() {
    let mut f = mount(|| view().child(view().style(stateful()).build()).build());
    f.mouse(10.0, 10.0);
    assert_eq!(f.width(0), HOVERED);
    f.host.pointer_left();
    f.frame();
    assert_eq!(f.width(0), REST);
}

/// A finger has no hover: a touch press sets pressed, never hovered.
#[test]
fn a_touch_presses_without_hovering() {
    let mut f = mount(|| view().child(view().style(stateful()).build()).build());
    let touch = PointerEvent { id: PointerId(7), button: PointerButton::Primary, position: (10.0, 10.0) };
    f.host.pointer_down(touch);
    f.frame();
    assert_eq!(f.width(0), PRESSED);
    f.host.pointer_up(touch);
    f.frame();
    assert_eq!(f.width(0), REST, "nothing hovered after a touch");
}

/// A press that turns into a scroll stops being pressed, as a browser
/// drops `:active` once a touch scroll starts.
#[test]
fn a_press_that_becomes_a_scroll_is_no_longer_pressed() {
    let mut f = mount(|| {
        runtime_vocabulary::scroll_view()
            .style(sized(200.0, 200.0))
            .child(view().style(stateful()).build())
            .child(view().style(sized(10.0, 1000.0)).build())
            .build()
    });
    let at = |y| PointerEvent { id: PointerId(7), button: PointerButton::Primary, position: (10.0, y) };
    f.host.pointer_down(at(30.0));
    f.frame();
    assert_eq!(f.width(0), PRESSED);
    f.host.pointer_move(at(10.0));
    f.frame();
    assert_eq!(f.width(0), REST, "dragged into a scroll");
}

/// Content that scrolls under a still mouse is hovered or not by where it
/// is now: hover is re-checked after each frame's layout.
#[test]
fn hover_follows_content_scrolled_under_a_still_mouse() {
    let mut f = mount(|| {
        runtime_vocabulary::scroll_view()
            .style(sized(200.0, 200.0))
            .child(view().style(stateful()).build())
            .child(view().style(sized(10.0, 1000.0)).build())
            .build()
    });
    f.mouse(10.0, 10.0);
    assert_eq!(f.width(0), HOVERED);
    f.host.scroll(render_wgpu::api::ScrollEvent {
        position: (10.0, 10.0),
        delta: (0.0, 300.0),
        phase: render_wgpu::api::ScrollPhase::Unknown,
    });
    f.frame();
    f.host.refresh_hover();
    f.frame();
    assert_eq!(f.width(0), REST, "scrolled out from under the mouse");
}

/// A reactive branch (`if`, `for`) mounts a box-less anchor whose frame is
/// its parent's whole box. Mounted after the styled item, it covered it:
/// the walk stopped at the anchor and nothing under it was ever hovered or
/// pressed (the docs sidebar, whose items are followed by a reactive
/// section).
#[test]
fn regression_gpu_reactive_sibling_hid_the_item_from_hover_and_press() {
    let mut f = mount(|| {
        view()
            .child(view().style(stateful()).build())
            .child(runtime_scene::dyn_element(|| view().style(sized(10.0, 10.0)).build()))
            .build()
    });
    f.mouse(50.0, 20.0);
    assert_eq!(f.width(0), HOVERED);
    f.down(50.0, 20.0);
    assert_eq!(f.width(0), PRESSED);
}

/// The same anchor hid a node's `on_touch`: the touch path stopped at it.
#[test]
fn regression_gpu_reactive_sibling_hid_on_touch() {
    let touched = Rc::new(std::cell::Cell::new(0));
    let t = touched.clone();
    let mut f = mount(move || {
        let handler: runtime_shared::TouchHandler = Rc::new(move |_| {
            t.set(t.get() + 1);
            runtime_shared::TouchResponse::CONSUMED
        });
        view()
            .child(view().style(sized(100.0, 50.0)).on_touch(handler).build())
            .child(runtime_scene::dyn_element(|| view().style(sized(10.0, 10.0)).build()))
            .build()
    });
    f.down(50.0, 20.0);
    assert!(touched.get() > 0, "the touch reached the node under the anchor's box");
}
