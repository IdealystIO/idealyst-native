//! Drawing laid-out text: the glyph atlases and the glyph pipeline.
//!
//! Each glyph image (`render_text::render_glyph`) is packed once into an
//! atlas, the mask atlas for coverage or the color atlas for emoji, and
//! each glyph draws as one instanced quad. A frame's quads are built and
//! uploaded once ([`prepare_text`]) and drawn as ranges ([`draw_text`]). Placement follows the
//! layout's physical positions: the pen on a quarter pixel horizontally
//! (the image is rasterized at that offset), the baseline on a whole
//! pixel, the image on whole pixels from there. Glyphs are clipped to
//! their text's bounds on the CPU, by trimming the quad.
//!
//! An atlas that fills doubles, up to the device's texture limit, and
//! keeps every glyph where it was; at the limit both atlases are emptied
//! and the frame is prepared again, so a frame never draws a stale cell.

use std::collections::HashMap;
use std::num::NonZeroU64;

use render_text::{render_glyph, Content, FontSystem, GlyphKey};

use crate::text::{StagedText, TextBounds, TextTarget};

/// A glyph's cell in its atlas, and its image's offset from the pen.
#[derive(Clone, Copy)]
struct Cell {
    color: bool,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    left: i32,
    top: i32,
}

/// Rows of cells, filled left to right.
struct Shelves {
    size: u32,
    /// (top, height, next free x)
    rows: Vec<(u32, u32, u32)>,
    next_top: u32,
}

/// Room left between cells.
const CELL_GAP: u32 = 1;

impl Shelves {
    fn new(size: u32) -> Self {
        Self {
            size,
            rows: Vec::new(),
            next_top: 0,
        }
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let (w, h) = (w + CELL_GAP, h + CELL_GAP);
        // The shortest row the cell fits, without wasting more than a
        // third of the row's height.
        let mut best: Option<usize> = None;
        for (i, &(_, rh, x)) in self.rows.iter().enumerate() {
            if rh >= h
                && rh * 2 <= h * 3
                && x + w <= self.size
                && best.is_none_or(|b| self.rows[b].1 > rh)
            {
                best = Some(i);
            }
        }
        if let Some(i) = best {
            let row = &mut self.rows[i];
            let at = (row.2, row.0);
            row.2 += w;
            return Some(at);
        }
        if self.next_top + h > self.size || w > self.size {
            return None;
        }
        let top = self.next_top;
        self.rows.push((top, h, w));
        self.next_top += h;
        Some((0, top))
    }
}

struct Atlas {
    format: wgpu::TextureFormat,
    bytes_per_px: u32,
    size: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    shelves: Shelves,
    /// What the texture holds, so it can be copied into a larger one.
    pixels: Vec<u8>,
}

/// An atlas's first side, in texels.
const ATLAS_START: u32 = 512;

impl Atlas {
    fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        bytes_per_px: u32,
        size: u32,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph-atlas"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            format,
            bytes_per_px,
            size,
            texture,
            view,
            shelves: Shelves::new(size),
            pixels: vec![0; (size * size * bytes_per_px) as usize],
        }
    }

    fn write(&mut self, queue: &wgpu::Queue, x: u32, y: u32, w: u32, h: u32, data: &[u8]) {
        let bpp = self.bytes_per_px as usize;
        for row in 0..h as usize {
            let src = &data[row * w as usize * bpp..][..w as usize * bpp];
            let at = ((y as usize + row) * self.size as usize + x as usize) * bpp;
            self.pixels[at..at + src.len()].copy_from_slice(src);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * self.bytes_per_px),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Double the side, keeping every cell where it was. `false` at the
    /// device's limit.
    fn grow(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        let max = device.limits().max_texture_dimension_2d;
        if self.size >= max {
            return false;
        }
        let new_size = (self.size * 2).min(max);
        let mut grown = Atlas::new(device, self.format, self.bytes_per_px, new_size);
        grown.shelves.rows = std::mem::take(&mut self.shelves.rows);
        grown.shelves.next_top = self.shelves.next_top;
        let old = std::mem::take(&mut self.pixels);
        let size = self.size;
        grown.write(queue, 0, 0, size, size, &old);
        *self = grown;
        true
    }

    fn clear(&mut self, device: &wgpu::Device) {
        *self = Atlas::new(device, self.format, self.bytes_per_px, self.size);
    }
}

/// One glyph quad, as the shader reads it.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GlyphInstance {
    pos: [i32; 2],
    size: [u32; 2],
    uv: [u32; 2],
    color: u32,
    content: u32,
    /// The text's turn as `[cos, sin, dx, dy]` in logical px (see
    /// [`TextTurn`]); `[1, 0, 0, 0]` for upright text.
    turn: [f32; 4],
    /// A turned glyph's clip in physical px, `[x0, y0, x1, y1]`, tested
    /// per fragment after the turn; all zero for none. An upright glyph
    /// is trimmed to its clip on the CPU instead (`clip_quad`).
    clip: [f32; 4],
}

const UPRIGHT: [f32; 4] = [1.0, 0.0, 0.0, 0.0];

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    screen: [f32; 2],
    /// Physical px per logical px on each axis: a turn is applied in
    /// logical px.
    scale: [f32; 2],
}

/// How a text inside a rotated view is turned: a point `p` of its
/// upright layout, in logical px, draws at `R(angle) p + offset`, `R`
/// turning clockwise in y-down screen space. The renderer's
/// `rotate_staged` builds one per text a rotated subtree staged, and
/// [`prepare_text_turned`] applies it to each glyph quad in the vertex
/// shader.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextTurn {
    pub angle: f32,
    pub offset: (f32, f32),
    /// The clip in force outside the outermost rotated view, `(x, y, w,
    /// h)` in logical px: tested after the turn, in screen space.
    pub clip: (f32, f32, f32, f32),
}

impl TextTurn {
    /// Upright: no turn, nothing clipped.
    pub const NONE: TextTurn = TextTurn { angle: 0.0, offset: (0.0, 0.0), clip: (0.0, 0.0, 0.0, 0.0) };

    /// This turn followed by one of `angle` radians around `pivot`, with
    /// `clip` (the outer view's) taking over.
    pub fn then_around(self, angle: f32, pivot: (f32, f32), clip: (f32, f32, f32, f32)) -> TextTurn {
        let (sin, cos) = angle.sin_cos();
        let (dx, dy) = (self.offset.0 - pivot.0, self.offset.1 - pivot.1);
        TextTurn {
            angle: self.angle + angle,
            offset: (pivot.0 + dx * cos - dy * sin, pivot.1 + dx * sin + dy * cos),
            clip,
        }
    }

    /// Where the upright point `p` draws.
    pub fn apply(&self, p: (f32, f32)) -> (f32, f32) {
        let (sin, cos) = self.angle.sin_cos();
        (p.0 * cos - p.1 * sin + self.offset.0, p.0 * sin + p.1 * cos + self.offset.1)
    }
}

/// The turns of a frame's texts, keyed by the address of the text's
/// `Buffer` (each text node has its own).
pub type TextTurns = HashMap<usize, TextTurn>;

/// The key [`TextTurns`] files `buffer`'s turn under.
pub fn turn_key(buffer: &render_text::Buffer) -> usize {
    buffer as *const render_text::Buffer as usize
}

/// The text pipeline, its atlases and the glyphs packed in them.
pub struct TextCtx {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    instances: wgpu::Buffer,
    instance_capacity: u64,
    mask: Atlas,
    color: Atlas,
    bind_group: wgpu::BindGroup,
    /// `None` for a glyph with no ink (a space): nothing to draw.
    cells: HashMap<GlyphKey, Option<Cell>>,
    scratch: Vec<GlyphInstance>,
}

/// Instances the buffer starts with room for.
const INSTANCES_START: u64 = 1024;

impl TextCtx {
    pub fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("text-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/text.wgsl").into()),
        });
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("text-bgl"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(std::mem::size_of::<Params>() as u64),
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("text-pl"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        const STRIDE: u64 = std::mem::size_of::<GlyphInstance>() as u64;
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("text-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: STRIDE,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Sint32x2, 1 => Uint32x2, 2 => Uint32x2, 3 => Uint32, 4 => Uint32,
                        5 => Float32x4, 6 => Float32x4
                    ],
                })],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("text-params"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("text-instances"),
            size: INSTANCES_START * STRIDE,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mask = Atlas::new(device, wgpu::TextureFormat::R8Unorm, 1, ATLAS_START);
        let color = Atlas::new(device, wgpu::TextureFormat::Rgba8Unorm, 4, ATLAS_START);
        let bind_group = Self::bind(device, &layout, &mask, &color, &params);
        Self {
            pipeline,
            layout,
            params,
            instances,
            instance_capacity: INSTANCES_START,
            mask,
            color,
            bind_group,
            cells: HashMap::new(),
            scratch: Vec::new(),
        }
    }

    fn bind(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        mask: &Atlas,
        color: &Atlas,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("text-bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&mask.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&color.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
            ],
        })
    }

    /// The glyph's cell, rasterizing and packing it on first use. `Err`
    /// when its atlas is full at the device's limit.
    fn cell(
        &mut self,
        fs: &mut FontSystem,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: GlyphKey,
        rebind: &mut bool,
    ) -> Result<Option<Cell>, AtlasFull> {
        if let Some(c) = self.cells.get(&key) {
            return Ok(*c);
        }
        let cell = match render_glyph(fs, key) {
            Some(img) if img.width > 0 && img.height > 0 => {
                let color = img.content == Content::Color;
                let atlas = if color {
                    &mut self.color
                } else {
                    &mut self.mask
                };
                let (x, y) = loop {
                    if let Some(at) = atlas.shelves.alloc(img.width, img.height) {
                        break at;
                    }
                    if !atlas.grow(device, queue) {
                        return Err(AtlasFull);
                    }
                    *rebind = true;
                };
                atlas.write(queue, x, y, img.width, img.height, &img.data);
                Some(Cell {
                    color,
                    x,
                    y,
                    w: img.width,
                    h: img.height,
                    left: img.left,
                    top: img.top,
                })
            }
            _ => None,
        };
        self.cells.insert(key, cell);
        Ok(cell)
    }

    /// Build every glyph quad for the items of `batches`, in order,
    /// recording in `starts` where each item's quads begin.
    fn prepare(
        &mut self,
        fs: &mut FontSystem,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &TextTarget,
        batches: &[&[StagedText<'_>]],
        turns: &TextTurns,
        starts: &mut Vec<u32>,
        rebind: &mut bool,
    ) -> Result<(), AtlasFull> {
        self.scratch.clear();
        starts.clear();
        for item in batches.iter().flat_map(|b| b.iter()) {
            starts.push(self.scratch.len() as u32);
            let (left, top, scale, b) = physical_area(item, target);
            let turn = turns.get(&turn_key(item.buffer)).filter(|t| t.angle != 0.0);
            // A turned text is trimmed after its turn, per fragment, against
            // the outer clip; its own bounds would trim it upright.
            let (b, turn_fields, clip_fields) = match turn {
                Some(t) => {
                    let (sx, sy) = target.scale;
                    let (cx, cy, cw, ch) = t.clip;
                    let (sin, cos) = t.angle.sin_cos();
                    (
                        TextBounds { left: 0, top: 0, right: target.size[0] as i32, bottom: target.size[1] as i32 },
                        [cos, sin, t.offset.0, t.offset.1],
                        [cx * sx, cy * sy, (cx + cw) * sx, (cy + ch) * sy],
                    )
                }
                None => (
                    TextBounds {
                        left: b.left.max(0),
                        top: b.top.max(0),
                        right: b.right.min(target.size[0] as i32),
                        bottom: b.bottom.min(target.size[1] as i32),
                    },
                    UPRIGHT,
                    [0.0; 4],
                ),
            };
            let default_color = pack(item.color);
            let opacity = item.opacity.clamp(0.0, 1.0);
            for run in item.buffer.layout_runs() {
                let run_top = (top + run.line_top * scale) as i32;
                let run_bottom = run_top + (run.line_height * scale) as i32;
                if turn.is_none() && (run_top > b.bottom || run_bottom < b.top) {
                    continue;
                }
                for glyph in run.glyphs {
                    // A span's own colour never saw the node's opacity;
                    // the paragraph's ink already has it.
                    let color = glyph.color_opt.map_or(default_color, |c| with_alpha_scaled(c.0, opacity));
                    let mut phys = glyph.physical((left, top), run.line_y, scale);
                    phys.key.light_text = is_light(color);
                    let Some(cell) = self.cell(fs, device, queue, phys.key, rebind)? else {
                        continue;
                    };
                    // A colour glyph draws its own texels; the shader
                    // takes only the alpha of its color, the opacity.
                    let color = if cell.color { pack([1.0, 1.0, 1.0, opacity]) } else { color };
                    if let Some(mut inst) =
                        clip_quad(phys.x + cell.left, phys.y - cell.top, &cell, &b, color)
                    {
                        inst.turn = turn_fields;
                        inst.clip = clip_fields;
                        self.scratch.push(inst);
                    }
                }
            }
        }
        starts.push(self.scratch.len() as u32);
        Ok(())
    }
}

/// The text's atlas filled at the device's texture limit.
struct AtlasFull;

/// Whether a packed text color is lighter than mid-gray (sRGB luma),
/// the split macOS font smoothing makes: light text is thickened more.
fn is_light(argb: u32) -> bool {
    let ch = |shift: u32| ((argb >> shift) & 0xff) as f32 / 255.0;
    0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0) > 0.5
}

fn pack(c: [f32; 4]) -> u32 {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u32;
    (b(c[3]) << 24) | (b(c[0]) << 16) | (b(c[1]) << 8) | b(c[2])
}

/// A [`pack`]ed color with its alpha multiplied by `factor` (0 to 1).
fn with_alpha_scaled(packed: u32, factor: f32) -> u32 {
    let alpha = ((packed >> 24) as f32 * factor).round() as u32;
    (alpha.min(255) << 24) | (packed & 0x00ff_ffff)
}

/// The cell's quad at (`x`, `y`), trimmed to `b`; `None` if none of it is
/// inside.
fn clip_quad(x: i32, y: i32, cell: &Cell, b: &TextBounds, color: u32) -> Option<GlyphInstance> {
    let (x0, y0) = (x.max(b.left), y.max(b.top));
    let (x1, y1) = (
        (x + cell.w as i32).min(b.right),
        (y + cell.h as i32).min(b.bottom),
    );
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(GlyphInstance {
        pos: [x0, y0],
        size: [(x1 - x0) as u32, (y1 - y0) as u32],
        uv: [cell.x + (x0 - x) as u32, cell.y + (y0 - y) as u32],
        color,
        content: cell.color as u32,
        turn: UPRIGHT,
        clip: [0.0; 4],
    })
}

/// Where a staged text lands on `target`, in physical px: `(left, top,
/// glyph scale, clip)`. Glyphs rasterize at the glyph scale, so on a 2x
/// surface they are drawn at twice the size rather than stretched. A
/// non-uniform scale (a simulator canvas stretched to a window) places
/// on both axes and sizes glyphs by the smaller.
pub fn physical_area(item: &StagedText<'_>, target: &TextTarget) -> (f32, f32, f32, TextBounds) {
    let (sx, sy) = target.scale;
    let c = item.clip;
    let bounds = TextBounds {
        left: (c.left as f32 * sx).floor() as i32,
        top: (c.top as f32 * sy).floor() as i32,
        right: (c.right as f32 * sx).ceil() as i32,
        bottom: (c.bottom as f32 * sy).ceil() as i32,
    };
    (item.x * sx, item.y * sy, sx.min(sy), bounds)
}

/// Build and upload the glyph quads of every text in the frame, once:
/// `batches` are the frame's text lists (each layer's), in draw order.
/// Returns where each item's quads start, across the batches in order,
/// plus the total at the end, so item `i`'s quads are
/// `starts[i]..starts[i + 1]` for [`draw_text`]. One upload per frame
/// lets every text batch share one pass and one submit (see
/// `RectPipeline::upload`).
pub fn prepare_text(
    ctx: &mut TextCtx,
    font_system: &mut FontSystem,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: TextTarget,
    batches: &[&[StagedText<'_>]],
) -> Vec<u32> {
    prepare_text_turned(ctx, font_system, device, queue, target, batches, &TextTurns::new())
}

/// [`prepare_text`] with the turns of the texts inside rotated views: a
/// text filed in `turns` draws its glyphs turned (see [`TextTurn`]).
pub fn prepare_text_turned(
    ctx: &mut TextCtx,
    font_system: &mut FontSystem,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: TextTarget,
    batches: &[&[StagedText<'_>]],
    turns: &TextTurns,
) -> Vec<u32> {
    let mut starts = Vec::new();
    let mut rebind = false;
    if ctx
        .prepare(font_system, device, queue, &target, batches, turns, &mut starts, &mut rebind)
        .is_err()
    {
        // Full at the limit: start both atlases over and pack only what
        // this frame needs. A frame that alone overflows the limit drops
        // the glyphs that don't fit.
        ctx.mask.clear(device);
        ctx.color.clear(device);
        ctx.cells.clear();
        rebind = true;
        if ctx
            .prepare(font_system, device, queue, &target, batches, turns, &mut starts, &mut rebind)
            .is_err()
        {
            // `prepare` stopped at the glyph that did not fit: pad the
            // starts so every item still has a (possibly short) range.
            let total = batches.iter().map(|b| b.len()).sum::<usize>() + 1;
            let end = ctx.scratch.len() as u32;
            starts.resize(total, end);
        }
    }
    if rebind {
        ctx.bind_group = TextCtx::bind(device, &ctx.layout, &ctx.mask, &ctx.color, &ctx.params);
    }
    if ctx.scratch.is_empty() {
        return starts;
    }
    let needed = ctx.scratch.len() as u64;
    if needed > ctx.instance_capacity {
        let cap = needed.next_power_of_two();
        ctx.instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("text-instances"),
            size: cap * std::mem::size_of::<GlyphInstance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        ctx.instance_capacity = cap;
    }
    queue.write_buffer(
        &ctx.params,
        0,
        bytemuck::bytes_of(&Params {
            screen: [target.size[0] as f32, target.size[1] as f32],
            scale: [target.scale.0, target.scale.1],
        }),
    );
    queue.write_buffer(&ctx.instances, 0, bytemuck::cast_slice(&ctx.scratch));
    starts
}

/// Draw the glyph quads in `range`, as [`prepare_text`]'s starts give it.
pub fn draw_text(ctx: &TextCtx, pass: &mut wgpu::RenderPass<'_>, range: std::ops::Range<u32>) {
    if range.is_empty() {
        return;
    }
    pass.set_pipeline(&ctx.pipeline);
    pass.set_bind_group(0, &ctx.bind_group, &[]);
    pass.set_vertex_buffer(0, ctx.instances.slice(..));
    pass.draw(0..4, range);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelves_pack_rows_and_refuse_when_full() {
        let mut s = Shelves::new(16);
        assert_eq!(s.alloc(4, 4), Some((0, 0)));
        assert_eq!(s.alloc(4, 4), Some((5, 0)), "same row, past the gap");
        assert_eq!(s.alloc(4, 8), Some((0, 5)), "taller cell opens a row");
        assert_eq!(s.alloc(20, 2), None, "wider than the atlas");
    }

    #[test]
    fn clipped_quad_trims_size_and_shifts_uv() {
        let cell = Cell {
            color: false,
            x: 10,
            y: 20,
            w: 8,
            h: 8,
            left: 0,
            top: 0,
        };
        let b = TextBounds {
            left: 3,
            top: 0,
            right: 100,
            bottom: 6,
        };
        let q = clip_quad(0, 2, &cell, &b, 0).expect("partly inside");
        assert_eq!((q.pos, q.size, q.uv), ([3, 2], [5, 4], [13, 20]));
        assert!(clip_quad(0, 10, &cell, &b, 0).is_none(), "below the bounds");
    }
}
