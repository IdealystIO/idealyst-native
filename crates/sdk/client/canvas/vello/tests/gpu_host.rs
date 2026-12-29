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

fn red_bars() -> charts::prelude::ChartSpec {
    use charts::prelude::*;
    ChartSpec::new(vec![Series::new(
        "bars",
        SeriesKind::bar(),
        Color::rgb(220, 30, 40),
        vec![datum(0.0, 4.0), datum(1.0, 6.0), datum(2.0, 5.0)],
    )])
}

/// Mount two charts behind `show`, draw them, then unmount them. Returns
/// the screenshotter and app (kept alive by the caller) and the switch.
fn two_charts_behind_a_switch(
    shot: &mut render_wgpu::headless::Screenshotter,
) -> (impl Sized, runtime_world::Signal<bool>) {
    use charts::prelude::*;
    use runtime_core::ui;
    let shown: Rc<Cell<Option<runtime_world::Signal<bool>>>> = Rc::new(Cell::new(None));
    let shown_out = shown.clone();
    let app = render_wgpu::newcore::start(
        shot.backend(),
        |r| canvas_vello::register(r),
        move || {
            let show = runtime_world::signal(true);
            shown_out.set(Some(show));
            ui! {
                view {
                    if show.get() {
                        Chart(spec = red_bars())
                        Chart(spec = red_bars())
                    }
                }
            }
        },
    );
    (app, shown.get().expect("the app ran"))
}

fn draw_frames(shot: &mut render_wgpu::headless::Screenshotter) {
    for _ in 0..4 {
        shot.tick();
        shot.capture_rgba();
        run_timers();
    }
}

/// #3618: a vello 0.12 renderer keeps ~165 MB of working buffers on the GPU
/// whatever the canvas size. The GPU host built one per canvas and never
/// dropped it, since render-wgpu kept a released graphics node's drawer, so
/// one chart page held ~335 MB for the life of the process. Canvases on a
/// device share one renderer, and releasing the last canvas frees it along
/// with the nodes' offscreen targets.
#[test]
fn regression_3618_gpu_host_canvases_share_one_renderer_and_free_it_on_unmount() {
    install_scheduler(Box::new(TestScheduler));
    let mut shot = match render_wgpu::headless::Screenshotter::new(320, 400) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[gpu] skipping: no usable wgpu adapter: {e}");
            return;
        }
    };
    let (_app, show) = two_charts_behind_a_switch(&mut shot);
    draw_frames(&mut shot);
    assert_eq!(shot.graphics_targets(), 2, "both charts drew");
    assert_eq!(canvas_vello::gpu_host_live_renderers(), 1, "the two charts share one vello renderer");

    show.set(false);
    draw_frames(&mut shot);
    assert_eq!(canvas_vello::gpu_host_live_renderers(), 0, "the unmounted charts' renderer is freed");
    assert_eq!(shot.graphics_targets(), 0, "the unmounted charts' offscreen targets are freed");

    // Mounting again builds a fresh renderer, and the charts still draw.
    show.set(true);
    draw_frames(&mut shot);
    assert_eq!(canvas_vello::gpu_host_live_renderers(), 1);
    let red = shot.capture_rgba().chunks_exact(4).filter(|p| p[0] > 200 && p[1] < 50 && p[2] < 60).count();
    assert!(red > 500, "only {red} red bar pixels after remounting");
}

/// The process's GPU memory around mounting and unmounting two charts on the
/// GPU host, as `footprint` reports it (#3618's before/after numbers). macOS
/// only; run with
/// `cargo test -p canvas-vello --test gpu_host -- --ignored --nocapture measure_`.
#[test]
#[ignore = "measurement: prints the process's GPU footprint"]
#[cfg(target_os = "macos")]
fn measure_gpu_host_chart_footprint() {
    fn graphics_mb() -> f64 {
        let out = std::process::Command::new("footprint")
            .arg(std::process::id().to_string())
            .output()
            .expect("footprint runs");
        let text = String::from_utf8_lossy(&out.stdout);
        // "  <dirty> <unit>  ...  Owned physical footprint (unmapped) (graphics)"
        let line = text.lines().find(|l| l.contains("(graphics)")).unwrap_or("");
        let mut words = line.split_whitespace();
        let (n, unit) = (words.next().unwrap_or("0"), words.next().unwrap_or("B"));
        let n: f64 = n.parse().unwrap_or(0.0);
        match unit {
            "GB" => n * 1024.0,
            "MB" => n,
            "KB" => n / 1024.0,
            _ => n / (1024.0 * 1024.0),
        }
    }
    install_scheduler(Box::new(TestScheduler));
    let mut shot = render_wgpu::headless::Screenshotter::new(2200, 1320).expect("a wgpu adapter");
    draw_frames(&mut shot);
    let before = graphics_mb();
    let (_app, show) = two_charts_behind_a_switch(&mut shot);
    draw_frames(&mut shot);
    let mounted = graphics_mb();
    show.set(false);
    draw_frames(&mut shot);
    let unmounted = graphics_mb();
    eprintln!(
        "[3618] GPU footprint: {before:.1} MB at launch, {mounted:.1} MB with two charts, {unmounted:.1} MB after unmount; {} live renderer(s)",
        canvas_vello::gpu_host_live_renderers()
    );
}
