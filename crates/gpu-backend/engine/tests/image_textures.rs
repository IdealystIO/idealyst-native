//! What the renderer keeps on the GPU for an image whose source keeps
//! changing — a live preview fed a new frame 10 times a second.
//!
//! Its own binary with its own device, like `capture.rs`: no scheduler is
//! installed, so image events run inline and a signal write commits at
//! [`commit`]. Needs a wgpu adapter; skips without one.

#![cfg(not(target_arch = "wasm32"))]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_shared::{ColorScheme, ImageBytes, Length, Platform, StyleRules, Tokenized};
use runtime_vocabulary::glue::{image, image_bytes, IntoElement};
use runtime_world::{signal, Signal};

const SIZE: f32 = 32.0;

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
}

/// A distinct `data:` SVG for frame `i` (a `w`×1 red bar).
fn frame_uri(i: u32) -> String {
    format!(
        "data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%22{w}%22%20height%3D%221%22%3E%3Crect%20width%3D%22{w}%22%20height%3D%221%22%20fill%3D%22red%22%2F%3E%3C%2Fsvg%3E",
        w = i + 1
    )
}

/// Commit staged signal writes (inline: no scheduler is installed).
fn commit() {
    render_wgpu::newcore::schedule_flush();
}

fn sized() -> StyleRules {
    StyleRules {
        width: Some(Tokenized::Literal(Length::Px(SIZE))),
        height: Some(Tokenized::Literal(Length::Px(SIZE))),
        ..Default::default()
    }
}

/// Lumicode #3651: each new `data:` frame is a new decode, and the
/// renderer kept every decode's texture until it sat undrawn for 600
/// frames — at 10 fps a minute of frames in VRAM. A texture now goes with
/// its decode, so a node streaming frames holds one.
#[test]
fn regression_replaced_data_src_textures_kept_600_frames() {
    let Some((device, queue)) = device() else {
        eprintln!("[image_textures] skipping — no usable wgpu adapter");
        return;
    };
    let mut host = render_wgpu::Host::new(Rc::new(render_wgpu::NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    host.set_viewport(SIZE, SIZE);
    let slot: Rc<Cell<Option<Signal<String>>>> = Rc::default();
    let widths: Rc<RefCell<Vec<f32>>> = Rc::default();
    let _app = {
        let (slot, widths) = (slot.clone(), widths.clone());
        render_wgpu::newcore::start(host.backend().clone(), |_| {}, move || {
            let src = signal(frame_uri(0));
            slot.set(Some(src));
            image(move || src.get())
                .on_load(move |e| widths.borrow_mut().push(e.width))
                .with_style(sized())
                .into_element()
        })
    };
    let src = slot.get().expect("build ran");
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = render_wgpu::Renderer::new(&device, &queue, format);
    let frame = |renderer: &mut render_wgpu::Renderer| {
        render_wgpu::capture::render_rgba(renderer, &host, &device, &queue, format, (SIZE, SIZE), (SIZE as u32, SIZE as u32))
    };
    for i in 0..30 {
        src.set(frame_uri(i));
        commit();
        assert_eq!(widths.borrow().last(), Some(&((i + 1) as f32)), "frame {i} loaded");
        let rgba = frame(&mut renderer);
        assert!(rgba.chunks(4).any(|p| p[0] > 200 && p[1] < 80), "frame {i} painted");
        assert_eq!(renderer.image_texture_count(), 1, "frame {i}: one texture for the one image");
    }
}

/// A `w`×`h` PNG of one colour.
fn png(w: u32, h: u32, rgb: [u8; 3]) -> ImageBytes {
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner().into()
}

/// A bytes image (`image(bytes = …)`) streaming frames keeps ONE texture:
/// each frame of the same pixel size is written into it (the screen shows
/// the new pixels), and only a frame of a new size allocates.
#[test]
fn bytes_frames_rewrite_one_texture() {
    let Some((device, queue)) = device() else {
        eprintln!("[image_textures] skipping — no usable wgpu adapter");
        return;
    };
    let mut host = render_wgpu::Host::new(Rc::new(render_wgpu::NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    host.set_viewport(SIZE, SIZE);
    let slot: Rc<Cell<Option<Signal<ImageBytes>>>> = Rc::default();
    let _app = {
        let slot = slot.clone();
        render_wgpu::newcore::start(host.backend().clone(), |_| {}, move || {
            let frame = signal(png(8, 8, [255, 0, 0]));
            slot.set(Some(frame));
            image_bytes(frame).with_style(sized()).into_element()
        })
    };
    let frame = slot.get().expect("build ran");
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = render_wgpu::Renderer::new(&device, &queue, format);
    let centre = |renderer: &mut render_wgpu::Renderer| {
        let rgba = render_wgpu::capture::render_rgba(renderer, &host, &device, &queue, format, (SIZE, SIZE), (SIZE as u32, SIZE as u32));
        let i = ((SIZE as usize / 2) * SIZE as usize + SIZE as usize / 2) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    assert_eq!(centre(&mut renderer), [255, 0, 0]);
    assert_eq!(renderer.image_texture_allocations(), 1);
    for i in 0..20u8 {
        let rgb = if i % 2 == 0 { [0, 0, 255] } else { [0, 255, 0] };
        frame.set(png(8, 8, rgb));
        commit();
        assert_eq!(centre(&mut renderer), rgb, "frame {i} shows its own pixels");
        assert_eq!(renderer.image_texture_count(), 1);
    }
    assert_eq!(renderer.image_texture_allocations(), 1, "every same-size frame reused the texture");

    // A new size needs a new texture; the old one goes with it.
    frame.set(png(4, 4, [255, 0, 0]));
    commit();
    assert_eq!(centre(&mut renderer), [255, 0, 0]);
    assert_eq!(renderer.image_texture_allocations(), 2);
    assert_eq!(renderer.image_texture_count(), 1);
}
