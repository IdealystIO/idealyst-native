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
    // A text inside a rotated view: [cos, sin, dx, dy], applied in
    // logical px (`TextTurn`). [1, 0, 0, 0] when upright.
    @location(5) turn: vec4<f32>,
    // A turned glyph's clip in physical px [x0, y0, x1, y1], tested per
    // fragment; all zero for none.
    @location(6) clip: vec4<f32>,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) content: u32,
    @location(3) @interpolate(flat) turned: u32,
    @location(4) @interpolate(flat) clip: vec4<f32>,
};

struct Params {
    screen: vec2<f32>,
    // Physical px per logical px.
    scale: vec2<f32>,
};

@group(0) @binding(0) var mask_atlas: texture_2d<f32>;
@group(0) @binding(1) var color_atlas: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: Params;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VsOut {
    let corner = vec2<u32>(vi & 1u, (vi >> 1u) & 1u);
    let offset = inst.size * corner;
    var pos = vec2<f32>(inst.pos + vec2<i32>(offset));
    var uv = vec2<f32>(inst.uv + offset);
    var out: VsOut;
    let turned = any(inst.turn != vec4<f32>(1.0, 0.0, 0.0, 0.0));
    if turned {
        // Grow the quad a pixel each way so the bilinear lookup's soft
        // edge is not cut by the quad's own (now slanted) edge.
        let grow = vec2<f32>(corner) * 2.0 - 1.0;
        pos += grow;
        uv += grow;
        let p = pos / params.scale;
        let r = vec2<f32>(
            inst.turn.x * p.x - inst.turn.y * p.y,
            inst.turn.y * p.x + inst.turn.x * p.y,
        ) + inst.turn.zw;
        pos = r * params.scale;
    }
    let ndc = 2.0 * pos / params.screen - 1.0;
    out.position = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = uv;
    out.content = inst.content;
    out.turned = select(0u, 1u, turned);
    out.clip = inst.clip;
    let c = inst.color;
    out.color = vec4<f32>(
        f32((c >> 16u) & 0xffu) / 255.0,
        f32((c >> 8u) & 0xffu) / 255.0,
        f32(c & 0xffu) / 255.0,
        f32((c >> 24u) & 0xffu) / 255.0,
    );
    return out;
}

// An atlas texel, transparent outside the atlas.
fn texel_at(content: u32, t: vec2<i32>) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(mask_atlas));
    let cdims = vec2<i32>(textureDimensions(color_atlas));
    if content == 1u {
        if any(t < vec2<i32>(0)) || any(t >= cdims) {
            return vec4<f32>(0.0);
        }
        return textureLoad(color_atlas, t, 0);
    }
    if any(t < vec2<i32>(0)) || any(t >= dims) {
        return vec4<f32>(0.0);
    }
    return textureLoad(mask_atlas, t, 0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var sample: vec4<f32>;
    if in.turned == 1u {
        // A turned glyph's texels no longer line up with the target's
        // pixels: blend the four around the sample point. The atlas
        // keeps a blank gap between cells, so a neighbour never bleeds in.
        if in.clip.z > in.clip.x {
            let p = in.position.xy;
            if p.x < in.clip.x || p.y < in.clip.y || p.x >= in.clip.z || p.y >= in.clip.w {
                discard;
            }
        }
        let st = in.uv - 0.5;
        let base = vec2<i32>(floor(st));
        let f = fract(st);
        let a = texel_at(in.content, base);
        let b = texel_at(in.content, base + vec2<i32>(1, 0));
        let c = texel_at(in.content, base + vec2<i32>(0, 1));
        let d = texel_at(in.content, base + vec2<i32>(1, 1));
        sample = mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
    } else {
        // Each fragment sits at a pixel center, half a texel into the
        // glyph's cell: flooring finds the texel the quad maps to it.
        sample = texel_at(in.content, vec2<i32>(floor(in.uv)));
    }
    // A colour glyph keeps its own colours; its instance color carries
    // only the opacity the text is drawn at, in its alpha.
    if in.content == 1u {
        return vec4<f32>(sample.rgb, sample.a * in.color.a);
    }
    return vec4<f32>(in.color.rgb, in.color.a * sample.r);
}
