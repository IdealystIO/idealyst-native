// One quad per glyph, drawn from the glyph atlases.
//
// Mask glyphs are coverage in the mask atlas, tinted with the glyph's
// color; color glyphs (emoji) are RGBA in the color atlas, drawn as is.
// Colors are the sRGB numbers as given, unconverted: the target stores
// sRGB values as-is, the same numbers rects and images write.

struct Instance {
    @location(0) pos: vec2<i32>,
    @location(1) size: vec2<u32>,
    @location(2) uv: vec2<u32>,
    // 0xAARRGGBB
    @location(3) color: u32,
    // 0 = mask, 1 = color
    @location(4) content: u32,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) content: u32,
};

struct Params {
    screen: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var mask_atlas: texture_2d<f32>;
@group(0) @binding(1) var color_atlas: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: Params;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VsOut {
    let corner = vec2<u32>(vi & 1u, (vi >> 1u) & 1u);
    let offset = inst.size * corner;
    let pos = vec2<f32>(inst.pos + vec2<i32>(offset));
    var out: VsOut;
    let ndc = 2.0 * pos / params.screen - 1.0;
    out.position = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = vec2<f32>(inst.uv + offset);
    out.content = inst.content;
    let c = inst.color;
    out.color = vec4<f32>(
        f32((c >> 16u) & 0xffu) / 255.0,
        f32((c >> 8u) & 0xffu) / 255.0,
        f32(c & 0xffu) / 255.0,
        f32((c >> 24u) & 0xffu) / 255.0,
    );
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // Each fragment sits at a pixel center, half a texel into the
    // glyph's cell: flooring finds the texel the quad maps to it.
    let texel = vec2<i32>(floor(in.uv));
    if in.content == 1u {
        return textureLoad(color_atlas, texel, 0);
    }
    let coverage = textureLoad(mask_atlas, texel, 0).r;
    return vec4<f32>(in.color.rgb, in.color.a * coverage);
}
