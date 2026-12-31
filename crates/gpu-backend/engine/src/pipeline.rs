//! Rounded-rect render pipeline.
//!
//! One instanced draw per frame: 6 vertices × N instances, where N
//! is the number of painted nodes. Each instance carries the rect's
//! screen-space `[x, y, w, h]`, background color, per-corner radius,
//! and a uniform border (color + width) for the MVP. The fragment
//! shader (`shaders/rect.wgsl`) does the SDF + AA.
//!
//! The instance buffer is grown on demand and reused across frames
//! — no per-frame allocation in the steady state. A small uniform
//! buffer carries the viewport size so the vertex shader can map
//! pixel coords → NDC.

use bytemuck::{Pod, Zeroable};
use std::num::NonZeroU64;

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct Instance {
    pub rect: [f32; 4], // x, y, w, h in px (top-left origin)
    pub bg: [f32; 4],
    pub corner_radius: [f32; 4], // tl, tr, br, bl
    pub border_color: [f32; 4],
    pub border_width: f32,
    /// Rotation around the rect's center, in radians. The vertex
    /// shader rotates the quad's screen-space corners; the SDF
    /// fragment math stays in the rect's axis-aligned local
    /// frame so corner radii / borders still work.
    pub rotation: f32,
    /// `> 0` marks this instance as a *shadow*: the quad covers
    /// the inflated shadow bounds (original rect + offset, then
    /// expanded by `shadow_blur` on every side), and the
    /// fragment shader produces a soft falloff around the
    /// rounded-rect SDF instead of the hard rect fill. `== 0`
    /// renders as a normal rect (legacy path, no perf hit).
    pub shadow_blur: f32,
    /// Legacy filler kept so existing `RectInstance { .., _pad: 0.0 }`
    /// literals scattered through `renderer.rs` keep compiling
    /// after the gradient fields were added below — the new
    /// `gradient_*` fields use the spread-with-zeroed pattern
    /// (`..bytemuck::Zeroable::zeroed()`) so call sites only need
    /// to learn about gradients when they're actually setting one.
    pub _pad: f32,
    /// Gradient mode discriminant. `0.0` = no gradient (use `bg`
    /// as a solid fill, legacy path). `1.0` = linear. `2.0` =
    /// radial. `3.0` = [`STROKE_SEGMENT`]: not a gradient, one
    /// segment of a stroked polyline, whose neighbouring vertices
    /// ride in the gradient fields (see `stroke_polyline` in the
    /// renderer and `shade_stroke_segment` in `shaders/rect.wgsl`).
    /// f32 instead of u32 so the vertex layout stays
    /// floats-only — keeps the format declaration uniform and
    /// dodges the few-driver-versions-old quirk where mixing
    /// `Sint32` / `Uint32` attributes between `Float32` ones
    /// triggers a re-layout cost in the GPU's vertex fetcher.
    pub gradient_kind: f32,
    /// Gradient axis parameters in rect-fraction space (`0..=1`
    /// across the box):
    /// - Linear: `(dir.x, dir.y, _, _)` — unit vector pointing the
    ///   way stops INCREASE (so `t = dot(p - 0.5, dir) + 0.5`).
    /// - Radial: `(cx, cy, rx, ry)` — center + elliptical radii
    ///   in rect-frac (matches CSS's default elliptical radial on
    ///   non-square boxes; square boxes degenerate to a circle).
    pub gradient_params: [f32; 4],
    /// Stop offsets in `0..=1`, ascending. Trailing slots
    /// (unused stops) carry `1.0` so the bracket ladder lands on
    /// the last real stop for all `t > last_offset`.
    ///
    /// Offsets 0-3 ride in `gradient_offsets` (vec4); offset 4
    /// rides in `gradient_offset_4` (scalar). The five-stop cap
    /// covers the welcome's sun glare exactly — bumping past five
    /// is a storage-buffer refactor (vertex attribute count is at
    /// WebGPU's portable minimum here).
    pub gradient_offsets: [f32; 4],
    pub gradient_offset_4: f32,
    pub _pad_g: [f32; 3],
    /// Per-stop colors. Trailing slots carry the last real stop's
    /// color so the mix degenerates to a constant past the last
    /// offset — see [`crate::style_convert::resolve_gradient`].
    pub gradient_stop0: [f32; 4],
    pub gradient_stop1: [f32; 4],
    pub gradient_stop2: [f32; 4],
    pub gradient_stop3: [f32; 4],
    pub gradient_stop4: [f32; 4],
    /// The rounded clip this instance is drawn inside, in screen px:
    /// `[x, y, w, h]`, from the nearest `overflow: hidden` or scroll
    /// view ancestor's padding box. A zero-sized clip (the zeroed
    /// default) means unclipped.
    pub clip_rect: [f32; 4],
    /// The clip's corner radii `[tl, tr, br, bl]` in px.
    pub clip_radii: [f32; 4],
}

/// [`Instance::gradient_kind`] of one segment of a stroked polyline.
pub const STROKE_SEGMENT: f32 = 3.0;

/// How many vertices a [`STROKE_SEGMENT`] instance carries: its own
/// segment's two and up to [`STROKE_NEIGHBOURS`] either side, two to
/// each of `border_color`, `gradient_params`, `gradient_offsets` and
/// the five `gradient_stop*`.
pub const STROKE_WINDOW: usize = 16;

/// Neighbouring vertices a [`STROKE_SEGMENT`] instance carries on each
/// side of its own segment.
pub const STROKE_NEIGHBOURS: usize = (STROKE_WINDOW - 2) / 2;

impl Instance {
    /// Whether [`Self::clip_rect`] is set.
    pub fn is_clipped(&self) -> bool {
        self.clip_rect[2] > 0.0 || self.clip_rect[3] > 0.0
    }

    /// Draw this instance `opacity` times as opaque. The fill's alpha
    /// carries it for every kind: a solid fill and a shadow draw in `bg`,
    /// a gradient's stops are multiplied by `bg`'s alpha in the shader,
    /// and a [`STROKE_SEGMENT`] draws in `bg`. The border's alpha takes it
    /// too, except on a stroke segment, whose `border_color` holds path
    /// vertices instead of a colour.
    pub fn fade(&mut self, opacity: f32) {
        self.bg[3] *= opacity;
        if self.gradient_kind != STROKE_SEGMENT {
            self.border_color[3] *= opacity;
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct Globals {
    viewport: [f32; 2],
    /// Where the pass's viewport starts in the target, in target pixels.
    frame_origin: [f32; 2],
    /// Target pixels per logical point, per axis.
    frame_scale: [f32; 2],
    _pad: [f32; 2],
}

pub struct RectPipeline {
    pipeline: wgpu::RenderPipeline,
    // Kept so we can rebuild the bind group on device-lost without
    // re-declaring its layout.
    #[allow(dead_code)]
    bind_group_layout: wgpu::BindGroupLayout,
    globals: wgpu::Buffer,
    instance_buffer: wgpu::Buffer,
    instance_capacity: u64,
    bind_group: wgpu::BindGroup,
}

impl RectPipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rect-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/rect.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rect-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(std::mem::size_of::<Globals>() as u64),
                },
                count: None,
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rect-pl"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rect-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(Self::instance_layout())],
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
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rect-globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let instance_capacity = 256;
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rect-instances"),
            size: instance_capacity * std::mem::size_of::<Instance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rect-bg"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });

        Self {
            pipeline,
            bind_group_layout,
            globals,
            instance_buffer,
            instance_capacity,
            bind_group,
        }
    }

    fn instance_layout<'a>() -> wgpu::VertexBufferLayout<'a> {
        // Manually-declared; the derive-via-bytemuck dance isn't
        // worth the dep when the layout is this short.
        const STRIDE: u64 = std::mem::size_of::<Instance>() as u64;
        wgpu::VertexBufferLayout {
            array_stride: STRIDE,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // border_width, rotation, shadow_blur and `_pad` sit
                // side by side (offsets 64..80), so they ride in one
                // vec4: WebGPU allows 16 vertex attributes, and the
                // two this saves carry the clip below.
                wgpu::VertexAttribute {
                    offset: 64,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 212,
                    shader_location: 5,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 228,
                    shader_location: 6,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 80,
                    shader_location: 7,
                    format: wgpu::VertexFormat::Float32,
                },
                wgpu::VertexAttribute {
                    offset: 84,
                    shader_location: 8,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 100,
                    shader_location: 9,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // gradient_offset_4 (scalar) — offset 116, then 12
                // bytes of `_pad_g` padding before the stop-4 vec4
                // (vec4 alignment isn't required for vertex
                // attributes but keeps the struct's offsets readable).
                wgpu::VertexAttribute {
                    offset: 116,
                    shader_location: 10,
                    format: wgpu::VertexFormat::Float32,
                },
                wgpu::VertexAttribute {
                    offset: 132,
                    shader_location: 11,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 148,
                    shader_location: 12,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 164,
                    shader_location: 13,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 180,
                    shader_location: 14,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 196,
                    shader_location: 15,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        }
    }

    /// Upload the frame's `instances` (every layer's rects, in draw
    /// order), the logical viewport size and where that viewport lands
    /// in the target (`frame`: its origin in target pixels and target
    /// pixels per point), once per frame; [`Self::draw`] then
    /// draws ranges of them. One upload per frame lets every batch share
    /// one pass and one submit: a queue applies all its buffer writes
    /// before the submit's commands run, so a second upload to the same
    /// buffer within a submit would replace the first batch's rects.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport: [f32; 2],
        frame: ([f32; 2], [f32; 2]),
        instances: &[Instance],
    ) {
        if instances.is_empty() {
            return;
        }

        // Grow if needed (round to next power of two).
        let needed = instances.len() as u64;
        if needed > self.instance_capacity {
            let mut new_cap = self.instance_capacity;
            while new_cap < needed {
                new_cap *= 2;
            }
            self.instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rect-instances"),
                size: new_cap * std::mem::size_of::<Instance>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instance_capacity = new_cap;
        }

        queue.write_buffer(
            &self.globals,
            0,
            bytemuck::bytes_of(&Globals {
                viewport,
                frame_origin: frame.0,
                frame_scale: frame.1,
                _pad: [0.0; 2],
            }),
        );
        queue.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(instances));
    }

    /// Draw the uploaded instances in `range`.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, range: std::ops::Range<u32>) {
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
        pass.draw(0..6, range);
    }
}

/// Suppress unused-field warnings — `bind_group_layout` is held so
/// future re-bind paths (resize, device-lost) can rebuild without
/// re-creating the layout. Same for `_pad` on the instance struct.
const _: () = {
    let _ = std::mem::size_of::<Instance>();
};

#[cfg(test)]
mod layout_tests {
    use super::Instance;
    use std::mem::offset_of;

    /// The vertex layout reads fields by hard-coded byte offsets; a
    /// field moved in `Instance` would feed the shader garbage.
    #[test]
    fn vertex_attribute_offsets_match_the_struct() {
        assert_eq!(offset_of!(Instance, border_width), 64);
        assert_eq!(offset_of!(Instance, rotation), 68);
        assert_eq!(offset_of!(Instance, shadow_blur), 72);
        assert_eq!(offset_of!(Instance, gradient_kind), 80);
        assert_eq!(offset_of!(Instance, gradient_offset_4), 116);
        assert_eq!(offset_of!(Instance, gradient_stop4), 196);
        assert_eq!(offset_of!(Instance, clip_rect), 212);
        assert_eq!(offset_of!(Instance, clip_radii), 228);
    }
}
