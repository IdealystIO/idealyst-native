//! A live GPU app with no display connection. Only screenshots need wgpu.
use crate::{app::AppEvent, async_executor, scheduler};
use render_wgpu::{headless::Offscreen, newcore, Host, NativeSkin, WgpuBackend};
use runtime_shared::{__serde_json as json, robot::bridge, ColorScheme, Platform, ViewportSize};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::mpsc,
    time::Duration,
};

/// Entry point of the generated test wrapper. One app owns this thread
/// and its scheduler for the worker process's lifetime.
pub fn run(
    register: impl FnOnce(&mut newcore::SceneRegistry<WgpuBackend>),
    build: impl FnOnce() -> newcore::SceneElement,
) -> Result<(), String> {
    let (width, height) = std::env::var("IDEALYST_TEST_VIEWPORT")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))
        })
        .filter(|&(w, h)| w > 0 && h > 0)
        .ok_or("expected a positive IDEALYST_TEST_VIEWPORT")?;
    let platform = match std::env::var("IDEALYST_TEST_PLATFORM").as_deref() {
        Ok("android") => Platform::Android,
        Ok("linux") => Platform::Custom("linux"),
        Ok("macos") => Platform::MacOs,
        _ => return Err("missing GPU test platform".into()),
    };
    use runtime_shared::app_state::{report, AppStateChange, PointerKind};
    report(AppStateChange::PrimaryPointer(
        if platform == Platform::Android {
            PointerKind::Coarse
        } else {
            PointerKind::Fine
        },
    ));
    report(AppStateChange::Focused(true));
    report(AppStateChange::Visible(true));
    let (tx, rx) = mpsc::channel();
    scheduler::install_with(move |event| {
        let _ = tx.send(event);
    });
    runtime_world::leave_worlds_at_thread_end();
    let mut host = Host::new(Rc::new(NativeSkin::new(platform)), ColorScheme::Light);
    // Breakpoints can be read during the very first build.
    set_size(&mut host, width, height);
    if let Ok(link) = std::env::var("IDEALYST_GPU_LINK") {
        runtime_shared::inbound_link::launch(&link);
    }
    let _app = newcore::start(host.backend().clone(), register, build);
    let host = Rc::new(RefCell::new(host));
    let size = Rc::new(Cell::new((width, height)));
    register_resize(host.clone(), size.clone(), platform == Platform::Android);
    let capture_size = size.clone();
    let capture = host.clone();
    let surface = RefCell::new(None);
    runtime_shared::robot::screenshot::register_native_screenshot(move |done| {
        let shot = (|| {
            let mut slot = surface.borrow_mut();
            let gpu = match slot.as_mut() {
                Some(gpu) => gpu,
                None => slot.insert(Offscreen::new()?),
            };
            let (width, height) = capture_size.get();
            let png = gpu.png(&capture.borrow(), width, height)?;
            Ok(runtime_shared::Screenshot { png, width, height })
        })();
        done(shot);
    });
    bridge::register_async_command("load_url", |args, reply| {
        load_url(args.clone(), reply, std::time::Instant::now());
    });
    let (bridge, port) = bridge::start_on_port(0).map_err(|e| e.to_string())?;
    let ready = std::env::var_os("IDEALYST_GPU_READY").ok_or("missing IDEALYST_GPU_READY")?;
    let mut ready = Some(ready);
    loop {
        scheduler::drain_due();
        host.borrow_mut().tick();
        let (w, h) = size.get();
        render_wgpu::lay_out(host.borrow().backend(), [w as f32, h as f32]);
        if let Some(path) = ready.take() {
            std::fs::write(path, port.to_string()).map_err(|e| e.to_string())?;
        }
        bridge.poll();
        // The TCP bridge has its own reader and no window wakeup. Bound
        // command latency while still waking immediately for timers and IO.
        match rx.recv_timeout(Duration::from_millis(4)) {
            Ok(AppEvent::Poll(id)) => async_executor::poll(id),
            Ok(AppEvent::RafPulse) => scheduler::tick_rafs(),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("scheduler stopped".into()),
            _ => {}
        }
    }
}

/// A nested navigator can mount after a timer or fetch. Resume routing
/// between turns without delivering a second link to app observers.
fn load_url(mut args: json::Value, reply: bridge::CommandReply, start: std::time::Instant) {
    let progress = bridge::invoke_command("open_link", &args)
        .and_then(|raw| json::from_str::<json::Value>(&raw).map_err(|e| e.to_string()));
    match progress {
        Err(e) => reply.send(Err(e)),
        // Between mounts a resume can move nothing (`routed: false`).
        // Only the first delivery decides whether the app accepted the URL.
        Ok(v) if (args["resume"] == true || v["routed"] == true) && v["complete"] == false => {
            if start.elapsed() >= Duration::from_secs(4) {
                reply.send(Err(format!("load_url reached only {}", v["reached"])));
                return;
            }
            args["resume"] = json::Value::Bool(true);
            runtime_shared::after_ms_detached(25, move || load_url(args, reply, start));
        }
        Ok(_) => reply.send(Ok(json::json!({"url":args["url"]}).to_string())),
    }
}

fn set_size(host: &mut Host, width: u32, height: u32) {
    let size = ViewportSize::new(width as f32, height as f32);
    runtime_shared::set_viewport_size(size);
    host.set_viewport(size.width, size.height);
}

/// The offscreen window lives here. Resize it without remounting the app.
fn register_resize(host: Rc<RefCell<Host>>, size: Rc<Cell<(u32, u32)>>, touch: bool) {
    let resized = size.clone();
    let resize = move |w, h| {
        resized.set((w, h));
        set_size(&mut host.borrow_mut(), w, h);
        Ok(r#""ok""#.to_string())
    };
    let set = resize.clone();
    bridge::register_async_command("set_viewport", move |args, reply| {
        let dim = |key: &str| {
            args[key]
                .as_f64()
                .map(|v| v.round() as u32)
                .filter(|&v| v > 0)
        };
        reply.send(match (dim("width"), dim("height")) {
            (Some(w), Some(h)) => set(w, h),
            _ => Err("expected a positive width and height".into()),
        });
    });
    if touch {
        bridge::register_async_command("set_orientation", move |args, reply| {
            let (w, h) = size.get();
            reply.send(match args["orientation"].as_str() {
                Some("portrait") => resize(w.min(h), w.max(h)),
                Some("landscape") => resize(w.max(h), w.min(h)),
                _ => Err("expected portrait or landscape".into()),
            });
        });
    }
}
