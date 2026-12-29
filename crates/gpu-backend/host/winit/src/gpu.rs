//! wgpu device / surface init wrapping a winit `Window`.

use std::sync::Arc;
use winit::window::Window;

pub struct Gpu {
    // Held so the surface stays valid (wgpu's surface borrows
    // internally from the instance) and so we can re-query limits
    // when reconfiguring after a device-lost event.
    #[allow(dead_code)]
    pub instance: wgpu::Instance,
    #[allow(dead_code)]
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub surface: wgpu::Surface<'static>,
    pub config: wgpu::SurfaceConfiguration,
    /// `Arc<Window>` keeps the underlying handle alive as long as
    /// the surface — wgpu's `'static` surface lifetime requires it.
    pub window: Arc<Window>,
    /// The alpha modes the surface offers, for [`Gpu::sync_transparency`].
    alpha_modes: Vec<wgpu::CompositeAlphaMode>,
}

/// The surface's alpha mode: the first the surface offers (opaque, where it
/// offers that), or for a see-through window
/// (`runtime_shared::host::window_transparent`, a backdrop behind the
/// content) the first that composites the frame's alpha over what is behind
/// the window. A surface with no such mode stays opaque.
pub(crate) fn alpha_mode(offered: &[wgpu::CompositeAlphaMode], transparent: bool) -> wgpu::CompositeAlphaMode {
    use wgpu::CompositeAlphaMode::{PostMultiplied, PreMultiplied};
    let see_through = transparent.then(|| offered.iter().copied().find(|m| matches!(m, PostMultiplied | PreMultiplied)));
    see_through.flatten().unwrap_or(offered[0])
}

/// The half of GPU start-up that runs off the main thread: the adapter
/// and device request. The first adapter request in a process is Metal's
/// (or Vulkan's) device discovery, measured at 3–14 s on a loaded Mac;
/// on the main thread it froze the new window for that long, so
/// [`Gpu::start`] makes the surface (which must be made on the main
/// thread on macOS) and hands this to a worker.
pub struct GpuRequest {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
}

/// What [`GpuRequest::run`] produces, for [`Gpu::finish`] on the main
/// thread.
pub struct GpuParts {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl GpuRequest {
    /// Request the adapter and device. Blocks; call it off the main thread.
    pub fn run(self) -> Result<GpuParts, String> {
        let GpuRequest { instance, surface } = self;
        let adapter = pollster::block_on(instance.request_adapter(
            &wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::default(),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
                compatible_surface: Some(&surface),
            },
        ))
        .map_err(|e| format!("no suitable GPU adapter: {e}"))?;

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("idealyst-wgpu-device"),
                required_features: wgpu::Features::empty(),
                required_limits: render_wgpu::device_limits(&adapter.limits()),
                memory_hints: wgpu::MemoryHints::default(),
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            },
        ))
        .map_err(|e| format!("request_device failed: {e}"))?;
        Ok(GpuParts { instance, surface, adapter, device, queue })
    }
}

impl Gpu {
    /// Make the instance and the window's surface (main thread; cheap).
    /// The returned request finishes start-up on another thread.
    pub fn start(window: &Arc<Window>) -> Result<GpuRequest, String> {
        // `InstanceDescriptor` has no `Default` impl; pass explicit
        // defaults for every field.
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: Default::default(),
            backend_options: wgpu::BackendOptions::default(),
            // Display handle: GLES/Wayland need it; on Vulkan /
            // Metal / DX12 it's ignored. `None` lets wgpu fall back
            // to the per-surface handle.
            display: None,
        });

        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| format!("create_surface failed: {e}"))?;
        Ok(GpuRequest { instance, surface })
    }

    /// Configure the surface for the window's current size (main thread).
    pub fn finish(parts: GpuParts, window: Arc<Window>) -> Self {
        let GpuParts { instance, surface, adapter, device, queue } = parts;
        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        // Prefer a NON-sRGB swapchain format so the GPU's alpha
        // blending happens in raw sRGB numbers (matching CSS / iOS
        // CAGradientLayer / UIView alpha behavior). On an sRGB
        // swapchain the blend hardware decodes dst to linear,
        // blends in linear, and re-encodes to sRGB — physically
        // correct, but visually MUCH brighter for low-alpha
        // overlays than every conventional UI toolkit produces.
        // The welcome vignette (4-band 0..0.06 alpha gradient)
        // was the symptom that flagged this: the warm haze
        // extended halfway to the screen centre on wgpu while
        // hugging the edge on iOS. With a non-sRGB swapchain,
        // sRGB-space numbers are blended directly and the result
        // matches iOS within a perceptual hair.
        //
        // Color values throughout the renderer stay in sRGB —
        // see [`crate::style_convert::srgb_rgba_to_linear`],
        // which is now an identity for the same reason.
        let format = render_wgpu::target_format(&caps.formats).unwrap_or(caps.formats[0]);
        log::debug!(
            "wgpu: adapter={:?} format={:?} (sRGB={}) size={}x{}",
            adapter.get_info().name,
            format,
            format.is_srgb(),
            size.width,
            size.height,
        );
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: alpha_mode(&caps.alpha_modes, runtime_shared::host::window_transparent()),
            view_formats: vec![],
        };
        surface.configure(&device, &config);
        #[cfg(target_os = "macos")]
        mac_layer::pin_contents_top_left(&surface);

        Self {
            instance,
            adapter,
            device,
            queue,
            surface,
            config,
            window,
            alpha_modes: caps.alpha_modes,
        }
    }

    /// Reconfigure the surface when the window was made see-through or
    /// opaque again since it was configured. Cheap when nothing changed:
    /// called before each frame.
    pub fn sync_transparency(&mut self) {
        let mode = alpha_mode(&self.alpha_modes, runtime_shared::host::window_transparent());
        if mode != self.config.alpha_mode {
            self.config.alpha_mode = mode;
            self.surface.configure(&self.device, &self.config);
        }
    }

    /// Present the next frame inside the current Core Animation
    /// transaction (`true`), or on the display link as usual
    /// (`false`). A frame drawn while the window resizes presents in
    /// the transaction that carries the window's new size, so the two
    /// land on screen together. Read by wgpu when the next frame's
    /// texture is acquired. No-op off macOS, where the surface has no
    /// separate compositor transaction to join.
    pub fn present_with_transaction(&self, on: bool) {
        #[cfg(target_os = "macos")]
        mac_layer::set_present_with_transaction(&self.surface, on);
        #[cfg(not(target_os = "macos"))]
        let _ = on;
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }
}

/// The `CAMetalLayer` behind a wgpu surface on macOS.
///
/// The layer's size follows the window's view at once, through
/// AppKit, while the frame on it is the last one the app drew. With
/// the default `kCAGravityResize`, Core Animation scales that frame to
/// the new size, so during a live resize every fixed-width region (a
/// sidebar) visibly grows and shrinks until the next frame arrives.
#[cfg(target_os = "macos")]
pub(crate) mod mac_layer {
    use objc2_quartz_core::kCAGravityTopLeft;

    /// Show a frame that does not match the layer's size at its natural
    /// size, pinned to the top-left, instead of scaling it.
    pub(crate) fn pin_contents_top_left(surface: &wgpu::Surface<'_>) {
        with_layer(surface, |layer| {
            // SAFETY: a CoreAnimation string constant, valid for the
            // process's lifetime.
            layer.setContentsGravity(unsafe { kCAGravityTopLeft });
        });
    }

    pub(crate) fn set_present_with_transaction(surface: &wgpu::Surface<'_>, on: bool) {
        with_layer(surface, |layer| layer.setPresentsWithTransaction(on));
    }

    fn with_layer(surface: &wgpu::Surface<'_>, f: impl FnOnce(&objc2_quartz_core::CAMetalLayer)) {
        // SAFETY: the layer is only read and its presentation flags set;
        // the hal surface is not destroyed through this handle.
        let Some(hal) = (unsafe { surface.as_hal::<wgpu::hal::api::Metal>() }) else {
            return;
        };
        let layer = hal.render_layer().lock();
        f(&layer);
    }

    /// Regression: a live resize on macOS stretched the last frame to the
    /// window's new size until the next one arrived, so the docs app's
    /// fixed-width sidebar jittered wider and narrower as the window was
    /// dragged. Builds a wgpu surface on a bare `CAMetalLayer` (no window,
    /// which `cargo test` cannot open) and checks the layer the shell
    /// configures never scales its contents.
    #[cfg(test)]
    mod tests {
        use objc2_quartz_core::{kCAGravityTopLeft, CAMetalLayer};

        #[test]
        fn regression_live_resize_stretched_the_last_frame() {
            let layer = CAMetalLayer::new();
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::METAL,
                flags: wgpu::InstanceFlags::default(),
                memory_budget_thresholds: Default::default(),
                backend_options: Default::default(),
                display: None,
            });
            // SAFETY: `layer` outlives `surface` (dropped first below).
            let surface = unsafe {
                instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
                    &*layer as *const CAMetalLayer as *mut std::ffi::c_void,
                ))
            }
            .expect("a wgpu surface on a CAMetalLayer");
            super::pin_contents_top_left(&surface);
            let gravity = layer.contentsGravity();
            // SAFETY: a CoreAnimation string constant.
            assert_eq!(&*gravity, unsafe { kCAGravityTopLeft }, "the frame must not be scaled to the layer");
            super::set_present_with_transaction(&surface, true);
            assert!(layer.presentsWithTransaction());
            super::set_present_with_transaction(&surface, false);
            assert!(!layer.presentsWithTransaction());
            drop(surface);
        }
    }
}

#[cfg(test)]
mod request_tests {
    use super::*;

    /// A backdrop needs the frame's alpha to reach the compositor: a
    /// see-through window takes the first alpha mode that composites, and
    /// stays opaque where the surface offers none.
    #[test]
    fn a_see_through_window_takes_a_compositing_alpha_mode() {
        use wgpu::CompositeAlphaMode::{Inherit, Opaque, PostMultiplied, PreMultiplied};
        let metal = [Opaque, PostMultiplied];
        assert_eq!(alpha_mode(&metal, false), Opaque);
        assert_eq!(alpha_mode(&metal, true), PostMultiplied);
        assert_eq!(alpha_mode(&[Opaque, PreMultiplied], true), PreMultiplied);
        assert_eq!(alpha_mode(&[Opaque, Inherit], true), Opaque, "nothing composites: stays opaque");
    }

    /// The worker thread owns the request and hands its result back, so
    /// both must cross threads.
    #[test]
    fn the_device_request_crosses_threads() {
        fn send<T: Send>() {}
        send::<GpuRequest>();
        send::<GpuParts>();
    }

    /// Bug: the first adapter request in a process (Metal's device
    /// discovery, 3–14 s on a loaded Mac) ran on the main thread, so the
    /// new window froze until it finished. `Gpu::start` makes the surface
    /// on the calling thread and the request finishes on another, which
    /// is what lets the window stay live meanwhile. The surface here is a
    /// bare `CAMetalLayer`'s, as no window opens under `cargo test`.
    #[cfg(target_os = "macos")]
    #[test]
    fn regression_device_request_runs_off_the_thread_that_made_the_surface() {
        use objc2_quartz_core::CAMetalLayer;
        let layer = CAMetalLayer::new();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: Default::default(),
            backend_options: Default::default(),
            display: None,
        });
        // SAFETY: `layer` outlives the surface (the parts are dropped first).
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
                &*layer as *const CAMetalLayer as *mut std::ffi::c_void,
            ))
        }
        .expect("a wgpu surface on a CAMetalLayer");
        let request = GpuRequest { instance, surface };
        let here = std::thread::current().id();
        let (parts, there) = std::thread::spawn(move || (request.run(), std::thread::current().id()))
            .join()
            .expect("the worker finishes");
        assert_ne!(here, there);
        match parts {
            Ok(parts) => assert!(parts.surface.get_capabilities(&parts.adapter).formats.len() > 0),
            Err(e) => eprintln!("[gpu test] no Metal adapter here: {e}"),
        }
    }
}
