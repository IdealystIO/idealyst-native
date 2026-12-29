//! Read the rendered app back as pixels: draw the current tree into an
//! offscreen texture with the caller's [`Renderer`], copy it to a buffer
//! and return tightly packed RGBA8.
//!
//! One path for both readers: the headless screenshotter (its own
//! device, an `Rgba8Unorm` target) and a windowed host answering the
//! Robot's `screenshot` verb (the window's device, its surface format).
//! A windowed host draws a fresh frame offscreen rather than reading
//! the swapchain back: a presented surface texture is gone, and on
//! Metal it is not `COPY_SRC`.

use crate::{Host, Renderer};

/// Render the tree `host` holds into an offscreen `format` texture of
/// `size` physical pixels, laid out at `logical`, and read it back as
/// RGBA8 (`width * height * 4` bytes, row-major, no padding).
///
/// `format` must be the one `renderer` was built for: its pipelines are
/// compiled against it. A BGRA format is swizzled to RGBA here, so the
/// caller always gets RGBA. The GPU is waited on before returning.
pub fn render_rgba(
    renderer: &mut Renderer,
    host: &Host,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    logical: (f32, f32),
    size: (u32, u32),
) -> Vec<u8> {
    let (w, h) = (size.0.max(1), size.1.max(1));
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("capture-target"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    renderer.render(host, device, queue, &view, logical, (0.0, 0.0, w as f32, h as f32));

    // copy_texture_to_buffer needs bytes_per_row to be a multiple of
    // 256, so the readback buffer is row-padded and the padding is
    // stripped after mapping.
    let unpadded_bpr = w * 4;
    let padded_bpr = unpadded_bpr.div_ceil(256) * 256;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("capture-readback"),
        size: (padded_bpr as u64) * (h as u64),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("capture-copy") });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded_bpr), rows_per_image: Some(h) },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);

    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    let _ = device.poll(wgpu::PollType::wait_indefinitely());

    let data = slice.get_mapped_range().expect("buffer was just mapped");
    let mut out = Vec::with_capacity((unpadded_bpr as usize) * (h as usize));
    for row in 0..h {
        let start = (row * padded_bpr) as usize;
        out.extend_from_slice(&data[start..start + unpadded_bpr as usize]);
    }
    drop(data);
    readback.unmap();
    if is_bgra(format) {
        for px in out.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
    }
    out
}

/// Encode RGBA8 pixels as PNG.
pub fn encode_png(rgba: Vec<u8>, width: u32, height: u32) -> Result<Vec<u8>, String> {
    let img = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "captured buffer size does not match dimensions".to_string())?;
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("PNG encode failed: {e}"))?;
    Ok(png)
}

fn is_bgra(format: wgpu::TextureFormat) -> bool {
    matches!(format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb)
}
