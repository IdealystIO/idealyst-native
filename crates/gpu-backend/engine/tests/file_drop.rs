//! `on_file_drop` on the GPU engine: a file drag from outside the app,
//! reported by the shell through `Host::file_drag_over` / `file_dropped` /
//! `file_drag_left`, reaches the deepest drop zone under the pointer in its
//! own coordinates; a zone that refuses the drag gets no files.
//!
//! Laid out with no GPU (`render_wgpu::lay_out`), so this runs anywhere.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use render_wgpu::newcore::{self, NewCoreApp};
use render_wgpu::{Host, NativeSkin};
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::{ColorScheme, DroppedFile, FileDropPhase, Length, Platform, StyleRules, Tokenized, TouchResponse};
use runtime_vocabulary::glue::{view, IntoElement};

thread_local! {
    static MICROTASKS: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> = RefCell::new(VecDeque::new());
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

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

/// What a zone heard: its name, the phase (with file names for a drop) and
/// the local position.
type Log = Rc<RefCell<Vec<(&'static str, String, (f32, f32))>>>;

fn describe(phase: &FileDropPhase) -> String {
    match phase {
        FileDropPhase::Entered => "entered".to_string(),
        FileDropPhase::Exited => "exited".to_string(),
        FileDropPhase::Dropped(files) => {
            format!("dropped {}", files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(","))
        }
        _ => "other".to_string(),
    }
}

/// A view with an `on_file_drop` logging as `name` and answering `accept`.
fn zone(log: &Log, name: &'static str, accept: bool, style: StyleRules, children: Vec<runtime_scene::Element>) -> runtime_scene::Element {
    let log = log.clone();
    view(children)
        .with_style(style)
        .on_file_drop(move |ev| {
            log.borrow_mut().push((name, describe(&ev.phase), (ev.position.x, ev.position.y)));
            if accept { TouchResponse::CONSUMED } else { TouchResponse::default() }
        })
        .into_element()
}

fn file(name: &str) -> DroppedFile {
    DroppedFile { name: name.into(), mime: "image/png".into(), size: Some(1), path: None, source: None }
}

/// Outer zone at (0,0) 100×100 holding, at (20,20), an inner 60×60 zone.
fn mount(inner_accepts: bool) -> (Host, NewCoreApp, Log) {
    install_scheduler(Box::new(TestScheduler));
    let host = Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    let log: Log = Rc::default();
    let l = log.clone();
    let app = newcore::start(host.backend().clone(), |_| {}, move || {
        let inner = zone(
            &l,
            "inner",
            inner_accepts,
            StyleRules { width: px(60.0), height: px(60.0), ..Default::default() },
            vec![],
        );
        let outer = zone(
            &l,
            "outer",
            true,
            StyleRules { width: px(100.0), height: px(100.0), padding_left: px(20.0), padding_top: px(20.0), ..Default::default() },
            vec![inner],
        );
        view(vec![outer])
            .with_style(StyleRules { width: px(300.0), height: px(200.0), ..Default::default() })
            .into_element()
    });
    runtime_shared::scheduling::drain_buffered_microtasks();
    render_wgpu::lay_out(host.backend(), [300.0, 200.0]);
    (host, app, log)
}

fn take(log: &Log) -> Vec<(&'static str, String, (f32, f32))> {
    std::mem::take(&mut *log.borrow_mut())
}

/// `install_file_drop_handler` was the trait's no-op on the GPU engine, so
/// `on_file_drop` heard nothing on the desktop and browser GPU hosts.
#[test]
fn regression_gpu_on_file_drop_did_nothing() {
    let (mut host, _app, log) = mount(true);
    assert!(host.file_drag_over((10.0, 10.0)), "the outer zone accepts");
    assert_eq!(take(&log), vec![("outer", "entered".into(), (10.0, 10.0))]);

    assert!(host.file_drag_over((30.0, 35.0)));
    assert_eq!(
        take(&log),
        vec![("outer", "exited".into(), (0.0, 0.0)), ("inner", "entered".into(), (10.0, 15.0))],
        "moving onto the inner zone leaves the outer one; the deepest zone alone hears it, in its own coordinates"
    );

    assert!(host.file_dropped((31.0, 36.0), vec![file("a.png"), file("b.png")]));
    assert_eq!(
        take(&log),
        vec![("inner", "entered".into(), (11.0, 16.0)), ("inner", "dropped a.png,b.png".into(), (11.0, 16.0))]
    );

    assert!(!host.file_drag_over((250.0, 150.0)), "no zone out there");
    assert_eq!(take(&log), vec![]);
}

#[test]
fn a_zone_that_refuses_the_drag_gets_no_files() {
    let (mut host, _app, log) = mount(false);
    assert!(!host.file_drag_over((30.0, 30.0)));
    assert!(!host.file_dropped((30.0, 30.0), vec![file("a.png")]));
    let heard = take(&log);
    assert!(heard.iter().all(|(_, p, _)| !p.starts_with("dropped")), "{heard:?}");
    assert_eq!(heard.last().map(|h| h.1.as_str()), Some("exited"), "the refused drag ends with Exited");
}

#[test]
fn a_drag_that_leaves_the_window_exits_its_zone() {
    let (mut host, _app, log) = mount(true);
    host.file_drag_over((10.0, 10.0));
    take(&log);
    host.file_drag_left();
    assert_eq!(take(&log), vec![("outer", "exited".into(), (0.0, 0.0))]);
    host.file_drag_left();
    assert_eq!(take(&log), vec![], "a second leave reports nothing");
}
