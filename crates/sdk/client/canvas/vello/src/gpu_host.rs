//! The canvas handler for the GPU backend (`render-wgpu`, which host-winit
//! drives).
//!
//! # Why not the window path
//!
//! [`crate::register`]'s ordinary handler mounts through
//! `gpu_surface::mount`, which builds its renderer when the `graphics`
//! node's `on_ready` hands it a window surface. The GPU backend draws every
//! node into its own frame and has no child window to give, so it never
//! fires `on_ready`. It offers a per-frame drawer instead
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
//!
//! # GPU memory
//!
//! A vello 0.12 `Renderer` sizes its working buffers for the busiest scene
//! vello's authors test (`vello_encoding::BufferSizes::new`: tiles, lines,
//! segments, PTCL), not for the canvas: about 165 MB of GPU memory once it
//! has rendered, whether the canvas is 64 px or full screen, kept in the
//! renderer's buffer pool until the renderer drops. So the canvases on one
//! device share ONE renderer for image-less scenes ([`shared_renderer`]),
//! held only by the mounted canvases: when the last one unmounts the
//! backend drops its drawer (render-wgpu's `release_subtree`) and the
//! memory goes back. A scene with images renders on the canvas's own
//! renderer instead: vello keeps one image atlas per renderer, and a
//! renderer that alternates between canvases with different images could
//! resize that atlas without re-uploading an image it believes is cached.
//! A renderer per canvas, never dropped, is how one chart page came to hold
//! ~335 MB for the life of the process (#3618).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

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
            shared: None,
            own: None,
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
    /// The device's shared renderer for image-less scenes, joined on the
    /// first frame.
    shared: Option<Rc<RefCell<CountedRenderer>>>,
    /// This canvas's own renderer, built the first time its scene holds
    /// an image (see the module docs).
    own: Option<CountedRenderer>,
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
        if self.shared.is_none() {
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
            self.shared = shared_renderer(frame.device);
            if self.shared.is_none() {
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
            let has_image = scene.ops().iter().any(|op| matches!(op, canvas_core::DrawOp::Image { .. }));
            if has_image && self.own.is_none() {
                self.own = CountedRenderer::new(frame.device);
            }
            let mut shared = self.shared.as_ref().expect("joined above").borrow_mut();
            let renderer = match self.own.as_mut() {
                Some(own) if has_image => own,
                _ => &mut *shared,
            };
            // Submits its own command buffer, ahead of the host's frame
            // encoder, so the copy below reads the finished render.
            if !renderer.renderer.render(frame.device, frame.queue, scene, view, size.0, size.1, scale as f64) {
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

thread_local! {
    /// The renderer the image-less canvases on one device share. Weak, so
    /// it (and the device it holds) drops with the last canvas using it.
    static SHARED: RefCell<Weak<RefCell<CountedRenderer>>> = const { RefCell::new(Weak::new()) };
    /// GPU-host vello renderers alive on this thread ([`live_renderers`]).
    static LIVE: Cell<usize> = const { Cell::new(0) };
}

/// The vello renderer the image-less canvases on `device` share, built when
/// none is alive on it. `None` when vello's pipeline can't be built there.
fn shared_renderer(device: &wgpu::Device) -> Option<Rc<RefCell<CountedRenderer>>> {
    SHARED.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(live) = slot.upgrade() {
            if live.borrow().device == *device {
                return Some(live);
            }
        }
        let fresh = Rc::new(RefCell::new(CountedRenderer::new(device)?));
        *slot = Rc::downgrade(&fresh);
        Some(fresh)
    })
}

/// A GPU-host renderer and the device it was built on, counted in [`LIVE`]
/// while it lives.
struct CountedRenderer {
    device: wgpu::Device,
    renderer: SceneRenderer,
}

impl CountedRenderer {
    fn new(device: &wgpu::Device) -> Option<Self> {
        let renderer = SceneRenderer::new(device, false)?;
        LIVE.with(|n| n.set(n.get() + 1));
        Some(CountedRenderer { device: device.clone(), renderer })
    }
}

impl Drop for CountedRenderer {
    fn drop(&mut self) {
        LIVE.with(|n| n.set(n.get() - 1));
    }
}

/// How many vello renderers the GPU-host canvases on this thread hold. Each
/// one that has rendered keeps vello's ~165 MB working set (module docs), so
/// tests use this to check that canvases share one and that unmounting the
/// last canvas frees it.
#[doc(hidden)]
pub fn live_renderers() -> usize {
    LIVE.with(Cell::get)
}
