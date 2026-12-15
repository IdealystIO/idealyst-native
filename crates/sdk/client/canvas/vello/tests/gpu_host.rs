#![cfg(not(target_arch = "wasm32"))]

//! A canvas on the GPU backend (render-wgpu, which host-winit drives),
//! drawn headlessly and read back from the host's own frame.
//!
//! Needs a wgpu adapter; skips without one.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use canvas_core::{Canvas, CanvasProps, Color, Paint, Path, Scene};
use runtime_scene::Element;
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};

thread_local! {
    static MICROTASKS: RefCell<VecDeque<Box<dyn FnOnce()>>> = RefCell::new(VecDeque::new());
    static TIMERS: RefCell<Vec<Box<dyn FnOnce()>>> = RefCell::new(Vec::new());
}

/// The headless harness's scheduler, except that timers and frame callbacks are
/// kept and run by [`run_timers`] instead of dropped: the canvas reports
/// its size through `after_ms(0)`, as a window host runs it. Installed
/// before the harness, which then keeps it. Charts measure their plot in
/// an after_animation_frame callback.
struct TestScheduler;

struct Inert;
impl ScheduleHandle for Inert {
    fn cancel(&mut self) {}
}

impl Scheduler for TestScheduler {
    fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
        MICROTASKS.with(|q| q.borrow_mut().push_back(f));
    }
    fn after_animation_frame(&self, f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        self.after_ms(0, f)
    }
    fn after_ms(&self, _delay_ms: i32, f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        TIMERS.with(|t| t.borrow_mut().push(f));
        Box::new(Inert)
    }
    fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(Inert)
    }
    fn drain_buffered_microtasks(&self) {
        while let Some(f) = MICROTASKS.with(|q| q.borrow_mut().pop_front()) {
            f();
        }
    }
}

fn run_timers() {
    for f in TIMERS.with(|t| std::mem::take(&mut *t.borrow_mut())) {
        f();
    }
    TestScheduler.drain_buffered_microtasks();
}

/// Charts drawn through canvas-vello showed their labels but an empty plot
/// area on the GPU host (#3344). The host draws a `graphics` node into its
/// own frame through a registered drawer and never fires the surface
/// `on_ready` that `register`'s window path waits for, so the canvas was
/// never rendered, and never learned its size either. This reads the
/// host's composed frame (what the Robot's screenshot returns), so it
/// fails whether the canvas is missing from the frame or only from a capture.
#[test]
fn regression_canvas_draws_on_the_gpu_host() {
    install_scheduler(Box::new(TestScheduler));
    let mut shot = match render_wgpu::headless::Screenshotter::new(64, 48) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[gpu] skipping: no usable wgpu adapter: {e}");
            return;
        }
    };
    let shade: Rc<Cell<Option<runtime_world::Signal<(u8, u8, u8)>>>> = Rc::new(Cell::new(None));
    let shade_out = shade.clone();
    let _app = render_wgpu::newcore::start(shot.backend(), |r| canvas_vello::register(r), move || {
        let fill = runtime_world::signal((220u8, 30u8, 40u8));
        shade_out.set(Some(fill));
        let canvas: Element = Canvas(CanvasProps {
            // Size-driven, as a chart's plot is: nothing shows until the
            // canvas has reported its laid-out size. Reads a signal, as a
            // chart reads its data.
            draw: canvas_core::draw(move |s: &mut Scene| {
                let (w, h) = s.size();
                let (r, g, b) = fill.get();
                s.fill_path(Path::rect(0.0, 0.0, w, h), Paint::solid(Color::new(r, g, b, 255)));
            }),
            ..Default::default()
        })
        .into();
        canvas
    });

    // The first frames report the size (deferred a tick) and repaint.
    let mut frames = || {
        let mut rgba = Vec::new();
        for _ in 0..4 {
            shot.tick();
            rgba = shot.capture_rgba();
            run_timers();
        }
        rgba
    };
    let w = 64;
    let check = |rgba: &[u8], want: (u8, u8, u8)| {
        for (x, y) in [(32u32, 24u32), (4, 4), (59, 43)] {
            // The scene's sRGB colour lands unchanged: vello writes sRGB
            // bytes and the copy into the host's sRGB target keeps them.
            let i = ((y * w + x) * 4) as usize;
            let got = (rgba[i], rgba[i + 1], rgba[i + 2]);
            let near = |a: u8, b: u8| a.abs_diff(b) <= 3;
            assert!(
                near(got.0, want.0) && near(got.1, want.1) && near(got.2, want.2),
                "canvas pixel ({x},{y}) is {want:?}, got {got:?}"
            );
        }
    };
    check(&frames(), (220, 30, 40));

    // New data repaints the canvas.
    shade.get().expect("the app ran").set((30, 160, 60));
    check(&frames(), (30, 160, 60));
}

#[test]
fn regression_chart_marks_reach_gpu_frame() {
    use charts::prelude::*;
    use runtime_core::ui;
    install_scheduler(Box::new(TestScheduler));
    let mut shot = match render_wgpu::headless::Screenshotter::new(320, 200) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[gpu] skipping: no usable wgpu adapter: {e}");
            return;
        }
    };
    let _app = render_wgpu::newcore::start(
        shot.backend(),
        |r| canvas_vello::register(r),
        || {
            let spec = ChartSpec::new(vec![Series::new(
                "bars",
                SeriesKind::bar(),
                Color::rgb(220, 30, 40),
                vec![datum(0.0, 4.0), datum(1.0, 6.0), datum(2.0, 5.0)],
            )]);
            ui! { Chart(spec = spec) }
        },
    );
    for _ in 0..4 {
        shot.tick();
        shot.capture_rgba();
        run_timers();
    }
    let rgba = shot.capture_rgba();
    let bars = rgba
        .chunks_exact(4)
        .enumerate()
        .filter(|(i, p)| {
            (60..280).contains(&(i % 320))
                && (50..160).contains(&(i / 320))
                && p[0] > 200
                && p[1] < 50
                && p[2] < 60
        })
        .count();
    assert!(bars > 500, "only {bars} red bar pixels in plot");
}
