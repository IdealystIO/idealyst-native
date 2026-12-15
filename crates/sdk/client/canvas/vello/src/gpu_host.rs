//! The canvas handler for the GPU backend (`render-wgpu`, which host-winit
//! drives), behind the `gpu` feature.
//!
//! # Why not the window path
//!
//! [`crate::register`]'s ordinary handler mounts through
//! `gpu_surface::mount`, which builds its renderer when the `graphics`
//! node's `on_ready` hands it a window surface. The GPU backend draws every
//! node into its own frame and has no child window to give, so it never
//! fires `on_ready`: the canvas stayed blank and never reported its size
//! (#3344). It offers a per-frame drawer instead
//! (`render_wgpu::register_graphics_drawer`), handed the backend's own
//! device and the node's offscreen texture.
//!
//! # How a frame is drawn
//!
//! vello renders with compute shaders into a storage texture, and the
//! node's target is `Rgba8UnormSrgb`, which can't be one. So the scene
//! renders ([`SceneRenderer`], the same encoder the window path uses) into
//! a `Rgba8Unorm` texture owned here, holding sRGB-encoded straight-alpha
//! bytes, the storage contract of both textures, and each frame copies it
//! into the target. vello re-renders only when the painted scene or the
//! pixel size changed; the copy runs every frame, so the node is filled
//! even when the host reallocates its target.
//!
//! Texture layers and self-capture (`CanvasProps::layers` / `capture`) are
//! window-path features and are not drawn here.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use canvas_core::{CanvasPrim, Scene as CanvasScene, SizeReporter};
use render_wgpu::{GraphicsFrame, WgpuBackend, WgpuNode};
use runtime_scene::{Element, MountCx};
use runtime_shared::accessibility::AccessibilityProps;
use runtime_vocabulary::caps::GraphicsOps;

use crate::scene_renderer::SceneRenderer;

pub(crate) fn mount_canvas(
    cx: &mut MountCx<'_, WgpuBackend>,
    prim: &Rc<CanvasPrim>,
    _children: Vec<Element>,
) -> WgpuNode {
    let backend = cx.backend().clone();
    let scene: Rc<RefCell<Option<CanvasScene>>> = Rc::new(RefCell::new(None));
    let generation = Rc::new(Cell::new(0u64));

    // The painter runs in an effect owned by the component scope, so a
    // signal it reads repaints the canvas.
    {
        let (prim, scene, generation) = (prim.clone(), scene.clone(), generation.clone());
        runtime_world::effect(move || {
            *scene.borrow_mut() = Some(prim.paint());
            generation.set(generation.get() + 1);
            render_wgpu::request_redraw();
        });
    }

    let node = {
        let mut b = backend.borrow_mut();
        // The GPU backend drops these callbacks (see the module docs).
        let node = b.create_graphics(
            Box::new(|_| {}),
            Box::new(|_| {}),
            Box::new(|| {}),
            &AccessibilityProps::default(),
        );
        let handle = b.make_graphics_handle(&node);
        let mut drawer = Drawer {
            sizing: prim.size_reporter(),
            scene,
            generation,
            renderer: None,
            failed: false,
            target: None,
            rendered: None,
        };
        render_wgpu::register_graphics_drawer(&handle, Box::new(move |frame| drawer.draw(frame)));
        node
    };
    crate::render::finish_mount(&backend, &node, prim);
    node
}

struct Drawer {
    sizing: SizeReporter,
    /// The painter's latest scene, written by the effect.
    scene: Rc<RefCell<Option<CanvasScene>>>,
    /// Bumped on each paint, so the drawer knows the scene changed.
    generation: Rc<Cell<u64>>,
    /// Built on the first frame, on the backend's device.
    renderer: Option<SceneRenderer>,
    /// vello's pipeline can't be built on this device; draw nothing.
    failed: bool,
    /// vello's own target and its pixel size.
    target: Option<(wgpu::Texture, wgpu::TextureView, (u32, u32))>,
    /// The generation and pixel size last rendered into `target`.
    rendered: Option<(u64, (u32, u32))>,
}

impl Drawer {
    fn draw(&mut self, frame: &mut GraphicsFrame) {
        let scale = if frame.scale > 0.0 { frame.scale } else { 1.0 };
        let size = frame.size;
        self.sizing.report(size.0 as f32 / scale, size.1 as f32 / scale);
        if self.failed {
            return;
        }
        if self.renderer.is_none() {
            // vello's shader init panics on a device below these
            // (`render_wgpu::device_limits` asks for them when it can).
            if !render_wgpu::meets_webgpu_defaults(&frame.device.limits()) {
                log::warn!(
                    "{}: the GPU backend's device is below the WebGPU default limits vello needs; the canvas stays blank",
                    crate::LABEL
                );
                self.failed = true;
                return;
            }
            self.renderer = SceneRenderer::new(frame.device, false);
            if self.renderer.is_none() {
                log::warn!("{}: vello can't run on the GPU backend's device; the canvas stays blank", crate::LABEL);
                self.failed = true;
                return;
            }
        }
        if self.target.as_ref().is_none_or(|t| t.2 != size) {
            let texture = frame.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("canvas-vello-gpu-host"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: gpu_surface::TARGET_FORMAT,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.target = Some((texture, view, size));
            self.rendered = None;
        }
        let Some((texture, view, _)) = self.target.as_ref() else { return };
        let generation = self.generation.get();
        if self.rendered != Some((generation, size)) {
            let scene = self.scene.borrow();
            let Some(scene) = scene.as_ref() else { return };
            let renderer = self.renderer.as_mut().expect("built above");
            // Submits its own command buffer, ahead of the host's frame
            // encoder, so the copy below reads the finished render.
            if !renderer.render(frame.device, frame.queue, scene, view, size.0, size.1, scale as f64) {
                log::warn!("{}: vello render failed on the GPU backend", crate::LABEL);
                return;
            }
            self.rendered = Some((generation, size));
        }
        frame.encoder.copy_texture_to_texture(
            texture.as_image_copy(),
            frame.texture.as_image_copy(),
            wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
        );
    }
}
