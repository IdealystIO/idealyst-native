//! `render_wgpu::capture` reads any target format back as RGBA.
//!
//! A windowed host answers the Robot's `screenshot` with its surface's
//! format, which on macOS is BGRA. Read back as is, a red app came out
//! blue in every screenshot; `render_rgba` swizzles BGRA to RGBA.
//!
//! Its own binary with its own device: the headless `Screenshotter`
//! installs a process-wide scheduler, which the lib's `image_load` tests
//! must not see. Needs a wgpu adapter; skips without one.

#![cfg(not(target_arch = "wasm32"))]

use std::rc::Rc;

use runtime_shared::{Color, ColorScheme, Length, Platform, StyleRules, Tokenized};

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
}

#[test]
fn regression_bgra_window_capture_swapped_red_and_blue() {
    let Some((device, queue)) = device() else {
        eprintln!("[capture test] skipping — no usable wgpu adapter");
        return;
    };
    let mut host = render_wgpu::Host::new(Rc::new(render_wgpu::NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    host.set_viewport(32.0, 32.0);
    let _app = render_wgpu::newcore::start(host.backend().clone(), |_| {}, || {
        runtime_vocabulary::view()
            .style(StyleRules {
                width: Some(Tokenized::Literal(Length::Percent(100.0))),
                height: Some(Tokenized::Literal(Length::Percent(100.0))),
                background: Some(Tokenized::Literal(Color("#dd2222".to_string()))),
                ..Default::default()
            })
            .build()
    });
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let mut renderer = render_wgpu::Renderer::new(&device, &queue, format);
    let rgba = render_wgpu::capture::render_rgba(&mut renderer, &host, &device, &queue, format, (32.0, 32.0), (32, 32));
    let i = (16 * 32 + 16) * 4;
    let (r, b) = (rgba[i], rgba[i + 2]);
    assert!(r > 200 && b < 80, "red stays red through a BGRA capture: r={r} b={b}");
}
