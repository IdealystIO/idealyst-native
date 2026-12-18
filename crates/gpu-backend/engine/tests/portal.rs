//! Portals on the GPU engine: where a named portal mounts, and releasing
//! keyboard focus from a portal that went behind. Laid out with
//! `render_wgpu::lay_out` (the renderer's layout step), so these need no
//! GPU.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use render_wgpu::newcore::{self, NewCoreApp};
use render_wgpu::{NativeSkin, NodeKind, WgpuBackend, WgpuNode};
use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
use runtime_shared::primitives::text_input::{BlurOutcome, TextInputHandle};
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::{ColorScheme, Length, Platform, StyleRules, Tokenized};
use runtime_vocabulary::builders::text_input;
use runtime_vocabulary::caps::{IntrospectionOps, PortalOps};
use runtime_vocabulary::glue::{view, IntoElement, Ref, ViewHandle};
use runtime_vocabulary::portal;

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

fn drain() {
    runtime_shared::scheduling::drain_buffered_microtasks();
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn pct(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Percent(v)))
}

const VIEWPORT: [f32; 2] = [200.0, 100.0];
const CONTENT: (f32, f32) = (40.0, 20.0);

/// A full-viewport page holding a portal at `target` whose one child is a
/// `CONTENT`-sized view bound to the returned ref.
fn mount(target: PortalTarget) -> (NewCoreApp, Rc<RefCell<WgpuBackend>>, Ref<ViewHandle>) {
    install_scheduler(Box::new(TestScheduler));
    let host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    let backend = host.backend().clone();
    let content: Ref<ViewHandle> = Ref::new();
    let app = newcore::start(backend.clone(), |_| {}, move || {
        let inner = view(vec![])
            .bind(content)
            .with_style(StyleRules { width: px(CONTENT.0), height: px(CONTENT.1), ..Default::default() })
            .into_element();
        view(vec![portal(target).child(inner).build()])
            .with_style(StyleRules { width: pct(100.0), height: pct(100.0), ..Default::default() })
            .into_element()
    });
    drain();
    render_wgpu::lay_out(&backend, VIEWPORT);
    drain();
    (app, backend, content)
}

fn frame_of(backend: &Rc<RefCell<WgpuBackend>>, r: &Ref<ViewHandle>) -> (f32, f32, f32, f32) {
    let node = r
        .with(|h| h.as_any().downcast_ref::<WgpuNode>().cloned())
        .flatten()
        .expect("the content view mounted");
    let f = backend.borrow().absolute_frame(&node).expect("laid out");
    (f.x, f.y, f.width, f.height)
}

/// `PortalTarget::Named` hit `unimplemented!` in the engine's
/// `create_portal`, so mounting one panicked and took the app down. Named
/// slots have no registry on any backend; the engine now mounts one as a
/// centered viewport portal, as Android does, at the same frame a
/// `Viewport(Center)` portal gets.
#[test]
fn regression_named_portal_target_panicked() {
    let (app, backend, content) = mount(PortalTarget::Named("slot"));
    let named = frame_of(&backend, &content);
    let expected = ((VIEWPORT[0] - CONTENT.0) / 2.0, (VIEWPORT[1] - CONTENT.1) / 2.0, CONTENT.0, CONTENT.1);
    assert_eq!(named, expected, "centered over the viewport");
    app.stop();

    let (app, backend, content) = mount(PortalTarget::Viewport(ViewportPlacement::Center));
    assert_eq!(frame_of(&backend, &content), named, "the same frame as a centered viewport portal");
    app.stop();
}

/// A page with a field outside a portal and one inside it, each reporting
/// its focus changes; the inside field's `on_blur` keeps focus while
/// `keep` is set.
struct FocusFixture {
    app: NewCoreApp,
    backend: Rc<RefCell<WgpuBackend>>,
    inside: Rc<RefCell<Option<TextInputHandle>>>,
    outside: Rc<RefCell<Option<TextInputHandle>>>,
    focus_log: Rc<RefCell<Vec<(&'static str, bool)>>>,
    keep: Rc<Cell<bool>>,
}

fn mount_focus() -> FocusFixture {
    install_scheduler(Box::new(TestScheduler));
    let host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    let backend = host.backend().clone();
    let inside: Rc<RefCell<Option<TextInputHandle>>> = Rc::default();
    let outside: Rc<RefCell<Option<TextInputHandle>>> = Rc::default();
    let focus_log: Rc<RefCell<Vec<(&'static str, bool)>>> = Rc::default();
    let keep = Rc::new(Cell::new(false));
    let app = {
        let (inside, outside, focus_log, keep) = (inside.clone(), outside.clone(), focus_log.clone(), keep.clone());
        newcore::start(backend.clone(), |_| {}, move || {
            let field = |name: &'static str, slot: Rc<RefCell<Option<TextInputHandle>>>| {
                let log = focus_log.clone();
                let keep = keep.clone();
                text_input()
                    .on_focus(move |on| log.borrow_mut().push((name, on)))
                    .on_blur(move || if keep.get() { BlurOutcome::Keep } else { BlurOutcome::Allow })
                    .on_handle(move |h| *slot.borrow_mut() = Some(h))
                    .style(StyleRules { width: px(100.0), height: px(20.0), ..Default::default() })
                    .build()
            };
            let portaled = portal(PortalTarget::Viewport(ViewportPlacement::Center))
                .child(field("inside", inside.clone()))
                .build();
            view(vec![field("outside", outside.clone()), portaled])
                .with_style(StyleRules { width: pct(100.0), height: pct(100.0), ..Default::default() })
                .into_element()
        })
    };
    drain();
    render_wgpu::lay_out(&backend, VIEWPORT);
    drain();
    FocusFixture { app, backend, inside, outside, focus_log, keep }
}

impl FocusFixture {
    fn portal(&self) -> WgpuNode {
        fn find(n: &WgpuNode) -> Option<WgpuNode> {
            if matches!(n.borrow().kind, NodeKind::Portal { .. }) {
                return Some(n.clone());
            }
            n.borrow().children.iter().find_map(find)
        }
        let root = self.backend.borrow().root().expect("mounted");
        find(&root).expect("the page holds the portal")
    }

    /// What the portal handler does when the portal's screen goes behind.
    fn release_portal_focus(&self) {
        let portal = self.portal();
        let release = self.backend.borrow().portal_focus_release(&portal).expect("the engine has keyboard focus");
        release();
        drain();
    }

    /// Whether the field last reported gaining focus.
    fn focused(&self, name: &str) -> bool {
        self.focus_log.borrow().iter().rev().find(|(n, _)| *n == name).is_some_and(|(_, on)| *on)
    }
}

/// `portal_focus_release` was the trait's default on the GPU engine
/// (`None`), so a field in a portal whose screen went behind another kept
/// keyboard focus and the keys typed on the screen in front landed in a
/// field nobody could see. The engine now blurs the field inside the
/// portal, firing its blur, and leaves focus elsewhere alone.
#[test]
fn regression_gpu_hidden_portal_field_kept_keyboard_focus() {
    let f = mount_focus();
    f.inside.borrow().as_ref().expect("mounted").focus();
    drain();
    assert!(f.focused("inside"));
    f.release_portal_focus();
    assert!(!f.focused("inside"), "the hidden portal's field lost focus");
    assert_eq!(f.focus_log.borrow().last(), Some(&("inside", false)), "its blur fired");

    // Focus outside the portal is not the portal's to release.
    f.outside.borrow().as_ref().expect("mounted").focus();
    drain();
    let before = f.focus_log.borrow().len();
    f.release_portal_focus();
    assert!(f.focused("outside"), "a field outside the portal keeps focus");
    assert_eq!(f.focus_log.borrow().len(), before, "no blur fired");
    f.app.stop();
}

/// The release is a user's blur, so the field's `on_blur` may keep focus,
/// as on the web (`blur()` then the handler's re-`focus()`) and macOS (the
/// cell's resign veto).
#[test]
fn portal_focus_release_honours_the_on_blur_veto() {
    let f = mount_focus();
    f.inside.borrow().as_ref().expect("mounted").focus();
    drain();
    f.keep.set(true);
    f.release_portal_focus();
    assert!(f.focused("inside"), "on_blur kept focus");
    f.app.stop();
}

/// `release_portal` keeps the trait's no-op on the GPU engine because a
/// portal here is an ordinary node in the tree: when it unmounts, the
/// scene's `release_subtree` frees its layout slot, its hoisted-portal
/// mark and its content like any other node's, and it leaves the tree the
/// dismiss and focus walks search. This pins that.
#[test]
fn an_unmounted_portal_is_released_with_its_content() {
    use runtime_vocabulary::glue::when;
    install_scheduler(Box::new(TestScheduler));
    let host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    let backend = host.backend().clone();
    let shown: Rc<Cell<Option<runtime_world::Signal<bool>>>> = Rc::default();
    let app = {
        let shown = shown.clone();
        newcore::start(backend.clone(), |_| {}, move || {
            let show = runtime_world::signal(true);
            shown.set(Some(show));
            let portaled = when(
                move || show.get(),
                || {
                    portal(PortalTarget::Viewport(ViewportPlacement::Center))
                        .child(
                            view(vec![])
                                .with_style(StyleRules { width: px(CONTENT.0), height: px(CONTENT.1), ..Default::default() })
                                .into_element(),
                        )
                        .build()
                },
                || view(vec![]).into_element(),
            );
            view(vec![portaled])
                .with_style(StyleRules { width: pct(100.0), height: pct(100.0), ..Default::default() })
                .into_element()
        })
    };
    drain();
    render_wgpu::lay_out(&backend, VIEWPORT);
    let find = || {
        fn find(n: &WgpuNode) -> Option<WgpuNode> {
            if matches!(n.borrow().kind, NodeKind::Portal { .. }) {
                return Some(n.clone());
            }
            n.borrow().children.iter().find_map(find)
        }
        find(&backend.borrow().root().expect("mounted"))
    };
    let portal_node = find().expect("the portal mounted");
    let content = portal_node.borrow().children.first().cloned().expect("the portal holds its content");

    shown.get().expect("the build ran").set(false);
    newcore::flush_sync();
    drain();
    render_wgpu::lay_out(&backend, VIEWPORT);
    assert!(find().is_none(), "the portal left the tree");
    assert!(backend.borrow().is_released(&portal_node), "its layout slot is freed");
    assert!(backend.borrow().is_released(&content), "and its content's");
    app.stop();
}
