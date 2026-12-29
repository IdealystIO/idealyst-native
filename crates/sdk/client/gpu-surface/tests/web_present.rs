//! A frame presented through [`GpuSurface`] reaches the `<canvas>` with its
//! alpha intact, on WebGPU and (feature `webgl`) on WebGL2.
//!
//! The canvas composites over the page, so a surface configured opaque shows
//! unpainted pixels as black. `choose_alpha_mode` picks `PreMultiplied` from
//! what wgpu reports for the canvas, and this checks that report in a browser.
//!
//! The crate's `webdriver.json` turns the GPU on in headless Chrome. On a
//! machine with no WebGPU adapter that half prints a `skip` line and passes.
//! Chrome's software adapter is no stand-in: on macOS its canvas textures are
//! invalid.
//!
//! Run: `scripts/wasm-test-headless.sh -p gpu-surface --features webgl --test web_present`

#![cfg(target_arch = "wasm32")]

use gpu_surface::{FrameAlpha, GpuBackend, GpuSurface, Requirements, WebGpuProbe};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle,
    WebWindowHandle, WindowHandle,
};
use runtime_shared::primitives::graphics::{GraphicsSurface, GraphicsTarget, OnReadyEvent};
use std::sync::Arc;
use wasm_bindgen::JsCast;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

wasm_bindgen_test_configure!(run_in_browser);

const SIZE: u32 = 16;

/// The id form backend-web hands out: a canvas carrying `data-raw-handle`.
struct CanvasId(u32);

impl HasWindowHandle for CanvasId {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the canvas stays in the document for the whole test.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Web(WebWindowHandle::new(self.0))) })
    }
}

impl HasDisplayHandle for CanvasId {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::web())
    }
}

fn new_canvas() -> HtmlCanvasElement {
    let document = web_sys::window().unwrap().document().unwrap();
    let canvas: HtmlCanvasElement =
        document.create_element("canvas").unwrap().dyn_into().unwrap();
    canvas.set_width(SIZE);
    canvas.set_height(SIZE);
    canvas
}

fn ready_event(id: u32) -> OnReadyEvent {
    let canvas = new_canvas();
    canvas.set_attribute("data-raw-handle", &id.to_string()).unwrap();
    web_sys::window().unwrap().document().unwrap().body().unwrap().append_child(&canvas).unwrap();
    OnReadyEvent {
        target: GraphicsTarget::RawWindow(GraphicsSurface::new(Arc::new(CanvasId(id)))),
        size: (SIZE, SIZE),
        scale: 1.0,
    }
}

/// Present one half-transparent green frame and read the canvas back through a
/// 2D canvas, in the same task (the browser clears a presented canvas later).
fn present_and_read(gpu: &GpuSurface) -> [u8; 4] {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("fill"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: gpu.target_view(),
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.0, g: 0.5, b: 0.0, a: 0.5 }),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    let frame = gpu.begin_present(&mut encoder).expect("the canvas has a frame to draw");
    gpu.queue.submit([encoder.finish()]);
    gpu.finish_present(frame);

    let copy = new_canvas();
    let ctx: CanvasRenderingContext2d =
        copy.get_context("2d").unwrap().unwrap().dyn_into().unwrap();
    ctx.draw_image_with_html_canvas_element(gpu.canvas(), 0.0, 0.0).unwrap();
    let mid = f64::from(SIZE / 2);
    let px = ctx.get_image_data(mid, mid, 1.0, 1.0).unwrap().data();
    [px[0], px[1], px[2], px[3]]
}

fn assert_half_green(px: [u8; 4], backend: GpuBackend) {
    let near = |got: u8, want: u8| got.abs_diff(want) <= 3;
    assert!(
        near(px[0], 0) && near(px[1], 255) && near(px[2], 0) && near(px[3], 128),
        "{}: expected half-transparent green, got {px:?}",
        backend.name(),
    );
}

#[wasm_bindgen_test]
async fn webgpu_frame_keeps_its_alpha() {
    let Some(probe) = WebGpuProbe::run(Requirements::NONE, "web-present").await else {
        gpu_surface::marker("skip: this browser has no WebGPU adapter");
        return;
    };
    let gpu = probe.claim(ready_event(1), FrameAlpha::Premultiplied).expect("claims the canvas");
    assert_half_green(present_and_read(&gpu), gpu.backend());
}

#[cfg(feature = "webgl")]
#[wasm_bindgen_test]
async fn webgl_frame_keeps_its_alpha() {
    let gpu = gpu_surface::claim_webgl(ready_event(2), FrameAlpha::Premultiplied, "web-present")
        .await
        .expect("claims the canvas");
    assert_eq!(gpu.backend(), GpuBackend::WebGl2);
    assert_half_green(present_and_read(&gpu), gpu.backend());
}
