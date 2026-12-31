//! Wgpu-bound render dispatch. Platform-agnostic (no winit, no
//! browser deps) — anything in here can be reused by the native
//! shell, a future web shell, or any other host that owns a wgpu
//! device + surface.
//!
//! Owns the per-pipeline GPU resources (the rect pipeline and the
//! glyph atlas and text pipeline, [`crate::text_draw`]). The shell creates the [`Renderer`] once
//! the wgpu device is up and drives [`Renderer::render`] per
//! frame against its surface texture.
//!
//! # Coordinate space
//!
//! Everything in this module operates in **logical** CSS pixels —
//! the same space Taffy lays out in and that the framework's
//! styling uses. The shell tells us the logical viewport size on
//! each call; the wgpu surface stays configured in physical px
//! (so HiDPI rasterizes at the right resolution), but the shader's
//! NDC mapping uses the logical viewport so geometry coordinates
//! line up with hit-test coordinates.

use std::cell::RefCell;
use std::rc::Rc;
// Framework clock (wasm32-safe) — see `crate::time` for the rationale.
use crate::time::Instant;

use crate::text::TextBounds;
use render_text::Buffer;
use runtime_layout::LayoutNode;

use crate::animation::{AnimProperty, TweenKey};
use crate::backend_impl::WgpuBackend;
use crate::host::{scrollview_content_extent, Host};
use crate::image_pipeline::{ImageDraw, ImageInstance, ImagePipeline};
use crate::keyboard;
use crate::node::{
    AnimatedOverrides, NodeKind, WgpuNode, ACTIVITY_INDICATOR_SPIN_PERIOD_SEC,
    CARET_BLINK_PERIOD_SEC, SCROLLBAR_INSET, SCROLLBAR_MIN_THUMB, SCROLLBAR_WIDTH,
    TEXT_INPUT_CARET_WIDTH,
};
use crate::pipeline::{Instance as RectInstance, RectPipeline, STROKE_NEIGHBOURS, STROKE_SEGMENT, STROKE_WINDOW};
use crate::style_convert::{srgb_rgba_to_linear, ResolvedGradient, ResolvedGradientKind};
use crate::text::{StagedText, TextStore};
use crate::text_draw::{draw_text, prepare_text_turned, turn_key, TextCtx, TextTurn, TextTurns};

/// The thickness of the underline under an input method's composition in a
/// field: a hairline, as AppKit and browsers draw marked text.
const COMPOSITION_UNDERLINE_PX: f32 = 1.0;

/// Zeroed `RectInstance` for the spread-syntax base in struct
/// literals that don't paint a gradient. Lets call sites omit
/// every gradient field instead of repeating the no-gradient
/// boilerplate at 16+ sites.
///
/// `RectInstance: Pod + Zeroable` (see [`crate::pipeline::Instance`]),
/// so `bytemuck::Zeroable::zeroed()` is safe. The result has
/// `gradient_kind = 0.0`, which is the shader's "skip the gradient
/// branch, fall back to `bg`" signal — exactly the right default.
fn no_gradient_fields() -> RectInstance {
    bytemuck::Zeroable::zeroed()
}

/// Project a resolved gradient + this node's animated stop overrides
/// onto the 7 gradient fields of `RectInstance`. Returns a tuple in
/// the same order as the struct fields for ergonomic spread at the
/// staging site.
///
/// `animated.gradient_stops` is `Vec<(stop_idx, sRGB rgba)>` — the
/// per-frame writes from the framework's animation system. When a
/// stop has an override, it replaces the resolved stop's color
/// before the sRGB → linear conversion; everything else flows through
/// the static `ResolvedGradient`.
///
/// `node_opacity` is NOT folded into stop alphas here. The shader
/// receives the gradient's authored alphas verbatim and multiplies
/// once by `in.bg.a` — which the staging site sets to
/// `node_opacity` for gradient instances. Multiplying in both
/// places squares the opacity (`0.06 * 0.5 → 0.015` instead of
/// `0.03`) and visibly dims the gradient during fade-in and the
/// pulse driver's steady-state writes.
/// Five-stop gradient staging. Returns the instance fields in
/// struct order so the call site can spread them ergonomically.
fn stage_gradient(
    resolved: Option<&ResolvedGradient>,
    animated: Option<&AnimatedOverrides>,
) -> StagedGradient {
    let Some(g) = resolved else {
        return StagedGradient::default();
    };
    let kind = match g.kind {
        ResolvedGradientKind::Linear { .. } => 1.0,
        ResolvedGradientKind::Radial { .. } => 2.0,
    };
    let params = match g.kind {
        ResolvedGradientKind::Linear { direction } => [direction[0], direction[1], 0.0, 0.0],
        ResolvedGradientKind::Radial { center, radii } => {
            [center[0], center[1], radii[0], radii[1]]
        }
    };
    let stop_for = |idx: usize| -> [f32; 4] {
        // Per-frame override wins over the static stop. Linear
        // scan is fine — gradients have <= 5 stops.
        let av_override = animated.and_then(|av| {
            av.gradient_stops
                .iter()
                .find(|(i, _)| *i as usize == idx)
                .map(|(_, c)| *c)
        });
        let srgb = av_override.unwrap_or(g.stops[idx]);
        srgb_rgba_to_linear(srgb)
    };
    StagedGradient {
        kind,
        params,
        offsets_03: [
            g.stop_offsets[0],
            g.stop_offsets[1],
            g.stop_offsets[2],
            g.stop_offsets[3],
        ],
        offset_4: g.stop_offsets[4],
        stops: [
            stop_for(0),
            stop_for(1),
            stop_for(2),
            stop_for(3),
            stop_for(4),
        ],
    }
}

/// Output of [`stage_gradient`]. Field names match
/// [`crate::pipeline::Instance`]'s gradient-related fields so the
/// call site can spread them by name.
#[derive(Default)]
struct StagedGradient {
    kind: f32,
    params: [f32; 4],
    offsets_03: [f32; 4],
    offset_4: f32,
    stops: [[f32; 4]; 5],
}

/// GPU-side rendering bundle. Holds the rect pipeline + the
/// text context + the textured-quad pipeline + per-src
/// image cache. One per surface.
pub struct Renderer {
    pub rect: RectPipeline,
    pub text: TextCtx,
    pub image: ImagePipeline,
    /// Paints opaque black outside the rounded display path.
    /// Runs last in the frame's pass so it composites over
    /// everything else (app, drawer, modals, chrome) — gives
    /// the simulator its "device sitting on a black table"
    /// look without needing per-skin corner-mask rects.
    pub device_frame: crate::device_frame_pipeline::DeviceFramePipeline,
    /// Uploaded image textures, keyed by the decoded image's id (and,
    /// for an SVG, the raster density). The backend loads + decodes
    /// (`crate::image_load`); the renderer only uploads what loaded.
    /// An entry goes as soon as its decode is dropped (no node shows it
    /// and the loader doesn't cache it: a replaced `data:` src), and
    /// otherwise after [`IMAGE_TEXTURE_IDLE_FRAMES`] frames unused, so a
    /// replaced src or a resized SVG doesn't pin VRAM.
    image_cache: std::collections::HashMap<ImageTexKey, ImageEntry>,
    /// Frames rendered — the clock `image_cache` eviction runs on.
    frame_counter: u64,
    /// Image textures created so far (a rewrite in place is not one).
    image_texture_allocations: u64,
    /// Per-`Graphics`-node offscreen render targets. Keyed by the
    /// node's Taffy id (stable across remounts of the same Rc).
    /// Allocated lazily on first encounter at the node's current
    /// pixel size; re-allocated when that size changes by more
    /// than one pixel on either axis. Freed when the node is
    /// released (`WgpuBackend::released_graphics`, drained at the start
    /// of each frame); Taffy recycles ids, so an entry left behind would
    /// leak until a later node reused the slot.
    graphics_cache: std::collections::HashMap<runtime_layout::LayoutNode, GraphicsTextureEntry>,
    /// Queue submits the last frame made: one for the frame, plus one
    /// before it when a `Graphics` node drew offscreen. Kept so a test
    /// can hold the frame to that.
    pub(crate) last_frame_submits: u32,
}

/// GPU resources backing one `NodeKind::Graphics` node:
/// the offscreen texture, a default 2D view over it, and the
/// pre-built bind group the image pipeline samples it with.
struct GraphicsTextureEntry {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    size: (u32, u32),
}

/// One uploaded image texture. Holds the GPU texture + the bind group
/// the pipeline binds at draw time.
pub struct ImageEntry {
    /// Written again in place when a bytes image's next frame has the
    /// same size (`Renderer::ensure_image_texture`).
    pub texture: wgpu::Texture,
    #[allow(dead_code)]
    pub view: wgpu::TextureView,
    pub bind_group: wgpu::BindGroup,
    pub size: (u32, u32),
    /// `Renderer::frame_counter` when last drawn.
    last_used: u64,
    /// The decode uploaded here. Ids are never reused, so once it is gone
    /// no draw can ask for this texture again and it is freed at the end
    /// of the frame, not [`IMAGE_TEXTURE_IDLE_FRAMES`] later: a node fed
    /// a new frame 10 times a second would otherwise hold 600 textures.
    source: std::rc::Weak<crate::image_load::DecodedImage>,
    /// `DecodedImage::id` of the decode the texture holds. Differs from
    /// the drawn decode's only for a bytes image's slot (`DecodedImage::slot`)
    /// after a new frame: the texture is then rewritten or replaced.
    decode_id: u64,
}

/// `(decoded image id — or a bytes image's slot —, SVG raster density
/// step)`; the step is `0` for a bitmap (one texture per decode, or per
/// bytes image).
type ImageTexKey = (u64, u32);

/// Frames an image texture survives undrawn before it's freed.
const IMAGE_TEXTURE_IDLE_FRAMES: u64 = 600;

/// SVG raster densities are rounded UP to a multiple of
/// `1 / SVG_SCALE_STEPS` px per point, so a view animating its size
/// reuses a handful of rasters instead of re-rasterizing every frame.
const SVG_SCALE_STEPS: f64 = 4.0;

/// The node's load state at walk time.
pub enum ImageDrawState {
    Loaded(Rc<crate::image_load::DecodedImage>),
    /// Fetch in flight — nothing is painted (the slot stays empty, as on
    /// every other backend).
    Pending,
    /// Load failed — the missing-image placeholder is painted.
    Failed,
}

/// One image draw recorded during the tree walk. Resolved in the
/// pre-render step — loaded images turn into
/// [`crate::image_pipeline::ImageDraw`]s for the textured-quad batch;
/// failures fall back to the missing-image placeholder rect.
pub struct ImageRequest {
    pub src: String,
    pub alt: Option<String>,
    pub state: ImageDrawState,
    /// Screen-space rect in logical px: `(x, y, w, h)`.
    pub rect: (f32, f32, f32, f32),
    /// The node's effective opacity: its ancestors' times its own
    /// (an animated value over the static style one), as the walk's
    /// `node_opacity`. The image shader applies it once.
    pub opacity: f32,
    /// How the bitmap fits `rect` — applied in `resolve_draws` against the
    /// loaded texture's natural size (adjusts the quad rect for Contain, the
    /// UVs for Cover; Fill stretches).
    pub fit: runtime_shared::ObjectFit,
    /// Where the fitted bitmap sits in `rect` (`object_position`).
    pub position: runtime_shared::ObjectPosition,
    /// The rounded clip in force where the image sits:
    /// `([x, y, w, h], [tl, tr, br, bl])`.
    pub clip: ([f32; 4], [f32; 4]),
    /// Radians clockwise around `rect`'s centre: the turn of the rotated
    /// ancestors it sits in (`rotate_staged`).
    pub rotation: f32,
    /// What its layer had staged before it: it draws over that and under
    /// what was staged after it (`crate::draw_plan`).
    pub(crate) slot: crate::draw_plan::PaintSlot,
}

/// One Graphics node recorded during the tree walk. Resolved
/// in the renderer's pre-pass: ensure the node's offscreen
/// texture exists at the right size, then invoke the user's
/// drawer to encode draw calls into it. The main UI pass then
/// composites the resulting texture as a textured quad through
/// the image pipeline.
pub struct GraphicsRequest {
    /// User's node Rc — needed both as the cache key for the
    /// offscreen texture (via `node.borrow().layout`) and to
    /// reach the registered drawer closure inside the
    /// `NodeKind::Graphics` variant.
    pub node: crate::node::WgpuNode,
    /// Screen-space rect in logical px: `(x, y, w, h)`. The
    /// composite stage paints into this rect; the offscreen
    /// texture is sized to `(w, h)` in physical px (rounded
    /// up to at least 1).
    pub rect: (f32, f32, f32, f32),
    /// Composited alpha multiplier: the walk's `node_opacity`, so
    /// the node fades with its ancestors and its animated opacity.
    pub opacity: f32,
    /// The rounded clip in force where the node sits, as on
    /// [`ImageRequest::clip`].
    pub clip: ([f32; 4], [f32; 4]),
    /// Radians clockwise around `rect`'s centre, as
    /// [`ImageRequest::rotation`].
    pub rotation: f32,
    /// Its place in its layer's paint order, as [`ImageRequest::slot`].
    pub(crate) slot: crate::draw_plan::PaintSlot,
}

/// Where a text field's line goes, relative to the field: `(x, y, w, h)`.
/// For the standard widgets that is the field's content box, inside its
/// border and padding. A skin that draws its own frame insets by its fixed
/// [`crate::widgets::TEXT_INPUT_HPAD`] / [`crate::widgets::TEXT_INPUT_VPAD`]
/// instead, as it always has.
pub(crate) fn text_field_room(
    layout: &runtime_layout::LayoutTree,
    node: runtime_layout::LayoutNode,
    skin_frames: bool,
) -> (f32, f32, f32, f32) {
    if skin_frames {
        let f = layout.frame_of(node);
        let (hp, vp) = (crate::widgets::TEXT_INPUT_HPAD, crate::widgets::TEXT_INPUT_VPAD);
        (hp, vp, (f.width - hp * 2.0).max(0.0), (f.height - vp * 2.0).max(0.0))
    } else {
        let c = layout.content_box_of(node);
        (c.x, c.y, c.width, c.height)
    }
}

/// What a frame clears its target to before anything draws: whatever
/// shows where the tree paints nothing (a root with no background, the
/// letterbox around the logical viewport, the safe-area edges).
///
/// The theme's app background (`AppEnvOps::set_app_background`) when one
/// is set, as the native backends paint their window behind the tree, so
/// a dark theme has no white edges; white before any theme, so default
/// text and idea-ui chrome read naturally instead of being lost on black.
/// A see-through window (a backdrop behind the content,
/// `runtime_shared::host::window_transparent`) clears to nothing, so the
/// app's own background decides what shows.
pub(crate) fn frame_clear_color(transparent_window: bool, app_background: Option<[f32; 4]>) -> wgpu::Color {
    match (transparent_window, app_background) {
        (true, _) => wgpu::Color::TRANSPARENT,
        (false, Some([r, g, b, a])) => wgpu::Color { r: r as f64, g: g as f64, b: b as f64, a: a as f64 },
        (false, None) => wgpu::Color::WHITE,
    }
}

/// The surface format a host should configure for the renderer: the
/// first non-sRGB format the surface offers.
///
/// The renderer's color contract is that the target stores sRGB numbers
/// unchanged and blends them in that space, like CSS (see
/// `style_convert::srgb_rgba_to_linear`). An sRGB target would encode
/// those numbers a second time on write and wash every color out.
/// Metal, Vulkan, DX12 and WebGPU all offer a non-sRGB swapchain
/// format; only if one doesn't does this fall back to the first.
pub fn target_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    formats
        .iter()
        .copied()
        .find(|f| !f.is_srgb())
        .or_else(|| formats.first().copied())
}

impl Renderer {
    /// Create the renderer's GPU resources. `format` must match
    /// the surface's color format; the rect + image pipelines
    /// are created against it. Pick it with [`target_format`]: an
    /// sRGB format washes colors out.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        if format.is_srgb() {
            log::warn!(
                "render-wgpu: target {format:?} is sRGB; colors will draw lighter than on web (use render_wgpu::target_format)"
            );
        }
        Self {
            rect: RectPipeline::new(device, format),
            text: TextCtx::new(device, queue, format),
            image: ImagePipeline::new(device, format),
            device_frame: crate::device_frame_pipeline::DeviceFramePipeline::new(device, format),
            image_cache: std::collections::HashMap::new(),
            image_texture_allocations: 0,
            frame_counter: 0,
            graphics_cache: std::collections::HashMap::new(),
            last_frame_submits: 0,
        }
    }

    /// How many `Graphics` offscreen targets are cached (headless tests).
    pub(crate) fn graphics_cache_len(&self) -> usize {
        self.graphics_cache.len()
    }

    /// Drop the per-tree caches that key off `LayoutNode` IDs from
    /// the tree the renderer was previously rendering, for a host
    /// that remounts into the same renderer (no in-repo host calls
    /// it today), so a subsequent mount doesn't hit stale entries pointing at freed Taffy IDs (which
    /// otherwise produces a permanently blank canvas — the cache
    /// hands back the wrong texture / no entry, the per-frame
    /// resolve skips the node).
    ///
    /// GPU pipelines (rect, text, image, device_frame) survive —
    /// they're per-format/per-device, not per-tree.
    pub fn reset_per_tree_caches(&mut self) {
        self.image_cache.clear();
        self.graphics_cache.clear();
    }

    /// Image textures currently uploaded. For tests that hold the
    /// renderer's VRAM to what is on screen.
    #[doc(hidden)]
    pub fn image_texture_count(&self) -> usize {
        self.image_cache.len()
    }

    /// Image textures created since the renderer was built; a bytes
    /// image's frame written into its existing texture doesn't count.
    #[doc(hidden)]
    pub fn image_texture_allocations(&self) -> u64 {
        self.image_texture_allocations
    }

    /// Ensure the cache holds a `GraphicsTextureEntry` for `layout`
    /// sized to `(w, h)` physical px. Reallocates if the cached
    /// size doesn't match (resize via parent layout). Returns
    /// `None` when `w == 0 || h == 0` — the caller should skip
    /// running the drawer in that case (no drawable surface).
    fn ensure_graphics_texture(
        &mut self,
        device: &wgpu::Device,
        layout: runtime_layout::LayoutNode,
        w: u32,
        h: u32,
    ) -> Option<&GraphicsTextureEntry> {
        if w == 0 || h == 0 {
            return None;
        }
        let needs_alloc = self
            .graphics_cache
            .get(&layout)
            .map(|e| e.size != (w, h))
            .unwrap_or(true);
        if needs_alloc {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("graphics-target"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                // Stored sRGB-encoded: authors write linear color from
                // their fragment shader into `view` (an sRGB view) and
                // the GPU encodes on write. The UI pass samples it
                // through a plain `Rgba8Unorm` view, so the encoded
                // bytes land unchanged on the target, which holds
                // sRGB numbers (the same contract as image textures).
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                // COPY_DST: a drawer may fill it by copy (`GraphicsFrame::texture`).
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let sample_view = texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(wgpu::TextureFormat::Rgba8Unorm),
                ..Default::default()
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("graphics-target-bg"),
                layout: &self.image.texture_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&sample_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.image.sampler),
                    },
                ],
            });
            self.graphics_cache.insert(
                layout,
                GraphicsTextureEntry {
                    texture,
                    view,
                    bind_group,
                    size: (w, h),
                },
            );
        }
        self.graphics_cache.get(&layout)
    }

    /// Ensure the texture for `req` (a loaded image) is uploaded and
    /// return its cache key. An SVG is rasterized at the density its
    /// on-screen rect needs (`px_scale` = physical px per logical px).
    /// `None` when the image can't be drawn (a degenerate SVG).
    fn ensure_image_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        img: &Rc<crate::image_load::DecodedImage>,
        rect: (f32, f32, f32, f32),
        px_scale: f32,
    ) -> Option<ImageTexKey> {
        use crate::image_load::DecodedKind;
        // A bytes image keeps one texture for its life, keyed on its slot.
        let base = img.slot.unwrap_or(img.id);
        let (key, svg_scale) = match &img.kind {
            DecodedKind::Raster(_) => ((base, 0), None),
            DecodedKind::Svg(svg) => {
                let need = runtime_shared::image_src::svg_raster_scale(
                    svg.intrinsic_size(),
                    (rect.2 as f64, rect.3 as f64),
                    px_scale as f64,
                );
                let step = (need * SVG_SCALE_STEPS).ceil().max(1.0);
                ((base, step as u32), Some(step / SVG_SCALE_STEPS))
            }
        };
        let current = self.image_cache.get(&key).is_some_and(|e| e.decode_id == img.id);
        if !current {
            let rastered;
            let rgba = match (&img.kind, svg_scale) {
                (DecodedKind::Raster(rgba), _) => rgba,
                (DecodedKind::Svg(svg), Some(scale)) => {
                    rastered = crate::image_load::rasterize_svg(svg, scale)?;
                    &rastered
                }
                (DecodedKind::Svg(_), None) => unreachable!("svg always has a scale"),
            };
            match self.image_cache.get_mut(&key) {
                // A bytes image's next frame at the size already allocated:
                // overwrite the pixels. The queue orders the write after
                // every frame already submitted that samples the old ones.
                Some(e) if e.size == rgba.dimensions() => {
                    write_image_pixels(queue, &e.texture, rgba);
                    e.decode_id = img.id;
                    e.source = Rc::downgrade(img);
                }
                _ => {
                    self.image_texture_allocations += 1;
                    let entry = upload_image(device, queue, &self.image, rgba);
                    self.image_cache
                        .insert(key, ImageEntry { source: Rc::downgrade(img), decode_id: img.id, ..entry });
                }
            }
        }
        if let Some(e) = self.image_cache.get_mut(&key) {
            e.last_used = self.frame_counter;
        }
        Some(key)
    }

    /// Render one frame of `host`'s tree into `target_view`.
    ///
    /// - Runs a Taffy layout pass against `logical_viewport`.
    /// - Walks the node tree, accumulating rect + text draw lists
    ///   (sampling the animator for any in-flight transitions).
    /// - Encodes one render pass that clears + paints + types.
    /// - Submits via `queue`.
    ///
    /// The shell's next step is to:
    /// 1. Present the surface texture.
    /// 2. Tick the animator via [`Host::tick_animations`] — if it
    ///    returns `true`, request another redraw.
    pub fn render(
        &mut self,
        host: &Host,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_view: &wgpu::TextureView,
        logical_viewport: (f32, f32),
        surface_viewport: (f32, f32, f32, f32),
    ) {
        let viewport = [logical_viewport.0, logical_viewport.1];
        self.last_frame_submits = 0;

        // Run Taffy layout against the logical viewport, then
        // a second compute pass for every overlay subtree.
        // Overlays render at the top z-layer with viewport-
        // sized geometry; doing a fresh compute against the
        // full viewport gives the overlay's children the
        // correct frames (Taffy on the main root would still
        // size absolute-positioned overlays against their
        // parent's containing block, which is the wrong
        // reference frame for a modal).
        let _frame = crate::phase_timer::PhaseTimer::start("frame_render");
        lay_out(host.backend(), viewport);
        // Content may have moved under a still mouse (a scroll, a screen
        // change): hover follows what is under it now.
        host.refresh_hover();
        let _paint = crate::phase_timer::PhaseTimer::start("frame_walk_and_submit");
        let root = host.backend().borrow().root();
        // Ahead of this frame's graphics pre-pass: a node created since at
        // a recycled id just gets a fresh target there.
        for id in std::mem::take(&mut host.backend().borrow_mut().released_graphics) {
            self.graphics_cache.remove(&id);
        }

        // Hold the immutable borrows for the rest of the frame.
        // The text store is its own `Rc<RefCell<>>` so text
        // buffer refs stay valid across the encode.
        let backend = host.backend().borrow();
        backend.native_views.borrow_mut().begin_frame();
        backend.text_turns.borrow_mut().clear();
        // Ahead of the read borrow: text areas align their lines inside a width
        // that only exists now layout has run.
        let skin_frames = host.skin().draws_widget_frames();
        host.text_store().borrow_mut().sync_text_area_widths(
            &mut host.font_system().borrow_mut(),
            |id| text_field_room(&backend.layout, id, skin_frames).2,
        );
        let text_store = host.text_store().borrow();
        // Hold the chrome-glyph cache for the full render — the
        // skin's `paint_device_chrome` pushes `&Buffer` refs
        // into `overlay_texts` that must outlive the encoder
        // submit below.
        let chrome_glyphs = host.chrome_glyphs.borrow();
        let skin = host.skin().clone();
        let focused_layout = host.focused_input_layout();
        let mut rects: Vec<RectInstance> = Vec::new();
        let mut texts: Vec<StagedText<'_>> = Vec::new();
        // Per-text rect-count barrier: `text_barriers[i]` is
        // `rects.len()` at the moment `texts[i]` was staged. Used
        // by the main pass to split the rect batch around each
        // text so DOM-order layering (planet front/back) survives.
        let mut text_barriers: Vec<usize> = Vec::new();
        let now = Instant::now();
        // Sample the keyboard's slide value once per frame.
        // While the keyboard is visible (even partially), narrow
        // the walker's viewport clip to exclude the area it
        // covers. Each text's `TextBounds` then clip app text
        // glyphs at the keyboard's top edge so they don't punch
        // through the keyboard's panel (the bug that was making
        // the keyboard look semi-transparent).
        let keyboard_slide = host.sample_keyboard(now);
        let keyboard_top = if host.keyboard_visible() {
            keyboard::keyboard_rect((viewport[0], viewport[1]), keyboard_slide)
                .map(|r| r.1)
                .unwrap_or(viewport[1])
        } else {
            viewport[1]
        };
        let viewport_clip = (0.0, 0.0, viewport[0], keyboard_top);
        // Caret blink phase (true = visible). Computed once per
        // frame so every visible TextInput's caret blinks in
        // unison — matches iOS.
        let caret_visible = caret_blink_visible(now);
        // Spinner rotation phase in `[0, 1)`, shared across every
        // visible ActivityIndicator so they all stay in lockstep.
        let spinner_phase = spinner_phase(now);
        // Overlays detected during the main walk get hoisted
        // here and painted in a second pass below, so they
        // composite above everything else (above the keyboard
        // too, on purpose — a modal that fired during typing
        // should sit on top of the on-screen keyboard).
        let mut deferred_overlays: Vec<(WgpuNode, (f32, f32))> = Vec::new();
        // Top screens of stack navigators with an in-flight
        // push/pop slide. Deferred so they paint in their own
        // render submit between the main pass and the overlay
        // pass — splitting them out is the only way to keep
        // the main pass's text writes from bleeding through
        // the slide-in screen's background.
        let mut deferred_nav_tops: Vec<DeferredNavTop> = Vec::new();
        // Drawer navigators in any state other than fully
        // closed. Painted in the overlay pass on top of the
        // body screen — the slide + scrim composite cleanly
        // there without re-batching the main draw.
        let mut deferred_drawers: Vec<DeferredDrawer> = Vec::new();
        // Image draws are collected by tree-walk and resolved
        // (decode + bind-group lookup) in a pre-render pass
        // below — that pass takes `&mut self` for the cache,
        // which the read-only walk can't.
        let mut image_requests: Vec<ImageRequest> = Vec::new();
        // Graphics nodes encountered during the walk; resolved in
        // a pre-pass below (allocate offscreen texture, run user's
        // drawer) before the main render encoder runs.
        let mut graphics_requests: Vec<GraphicsRequest> = Vec::new();
        // Clear the prior frame's header-hit registry before the
        // walk fills it. Pointer dispatch reads from this Vec on
        // the next press; rebuilding it every frame keeps it in
        // sync with layout shifts (orientation, theme reflow,
        // navigator transitions in flight).
        let mut header_hits: Vec<crate::host::HeaderHit> = Vec::new();
        // The walk records where it draws the active selection.
        backend.drawn_selection.set(Default::default());
        if let Some(root) = root.as_ref() {
            walk(
                &backend,
                &text_store,
                skin.as_ref(),
                focused_layout,
                caret_visible,
                spinner_phase,
                now,
                viewport_clip,
                [0.0; 4],
                root,
                0.0,
                0.0,
                1.0,
                1.0,
                1.0,
                None, // no enclosing scroll at the root
                &mut rects,
                &mut texts,
                &mut text_barriers,
                &mut deferred_overlays,
                &mut deferred_nav_tops,
                &mut deferred_drawers,
                &mut image_requests,
                &mut graphics_requests,
                &mut header_hits,
            );
        }
        // On-screen keyboard overlay. Painted *after* the tree
        // walk so it sits on top of regular content; deferred
        // Overlay subtrees paint after it again (modals stack
        // above the keyboard).
        if host.keyboard_visible() {
            keyboard::paint_for(
                skin.as_ref(),
                host.drawn_keyboard(),
                (viewport[0], viewport[1]),
                keyboard_slide,
                host.keyboard_pressed_label.get(),
                &host.keyboard_glyphs,
                &mut rects,
                &mut texts,
            );
        }

        // Nav-slide top-screen pass — same rationale as the
        // overlay split (text bleed-through), but specifically
        // for the incoming/outgoing top screen during a
        // navigator push/pop animation. Renders between the
        // main pass and the overlay pass so the slide composites
        // above content + keyboard but below modals.
        let mut nav_top_rects: Vec<RectInstance> = Vec::new();
        let mut nav_top_texts: Vec<StagedText<'_>> = Vec::new();
        let mut nav_top_image_requests: Vec<ImageRequest> = Vec::new();
        let mut nav_top_graphics_requests: Vec<GraphicsRequest> = Vec::new();
        // Sub-deferred overlays / nav-tops discovered while
        // walking a deferred top screen. Top screens can in
        // principle host overlays of their own; route those into
        // the existing overlay queue so they composite above the
        // slide too.
        let mut sub_deferred_overlays: Vec<(WgpuNode, (f32, f32))> = Vec::new();
        let mut sub_deferred_nav_tops: Vec<DeferredNavTop> = Vec::new();
        let mut sub_deferred_drawers: Vec<DeferredDrawer> = Vec::new();
        // Nav-top barriers go to a local sink — the nav-top
        // pass currently doesn't split rects around text (only
        // the main pass does), but the walk signature is shared.
        let mut nav_top_text_barriers: Vec<usize> = Vec::new();
        backend.native_views.borrow_mut().enter_pass(crate::native_views::Pass::NavTop);
        for top in &deferred_nav_tops {
            walk(
                &backend,
                &text_store,
                skin.as_ref(),
                focused_layout,
                caret_visible,
                spinner_phase,
                now,
                top.clip,
                [0.0; 4],
                &top.node,
                top.origin_x,
                top.origin_y,
                1.0,
                1.0,
                1.0,
                // Nav-top re-walks start at a screen root; the
                // enclosing scroll context from the main walk
                // doesn't apply here (the slide-in screen has
                // its own scroll containers, if any).
                None,
                &mut nav_top_rects,
                &mut nav_top_texts,
                &mut nav_top_text_barriers,
                &mut sub_deferred_overlays,
                &mut sub_deferred_nav_tops,
                &mut sub_deferred_drawers,
                &mut nav_top_image_requests,
                &mut nav_top_graphics_requests,
                &mut header_hits,
            );
        }
        // Publish the assembled hit-region list to the Host so
        // the next pointer-down can read it.
        *host.header_hits.borrow_mut() = header_hits;
        // Hoist any sub-deferred items into the outer queues
        // before the overlay walk so they get painted in the
        // right submit. Nested nav-tops (an in-flight nav inside
        // an already-sliding screen) are unusual but cheap to
        // support — they share the same pass.
        deferred_overlays.extend(sub_deferred_overlays);
        deferred_nav_tops.extend(sub_deferred_nav_tops);
        deferred_drawers.extend(sub_deferred_drawers);

        // Top-z overlay pass — collects into a *separate* batch
        // so its rects + texts paint AFTER the main batch
        // completes. Without this split, all rects (incl. the
        // overlay backdrop) would draw first, then all texts
        // (incl. underlying content text) would draw on top —
        // text would visibly bleed through the backdrop.
        let mut overlay_rects: Vec<RectInstance> = Vec::new();
        let mut overlay_texts: Vec<StagedText<'_>> = Vec::new();
        let mut overlay_image_requests: Vec<ImageRequest> = Vec::new();
        let mut overlay_graphics_requests: Vec<GraphicsRequest> = Vec::new();

        // Drawer pass — paints first so true `Overlay` /
        // `AnchoredOverlay` modals composite *over* the drawer
        // (modal on top of a drawer matches every native
        // platform's convention). For each open / animating
        // drawer: scrim across the navigator's rect, then the
        // sidebar at its sampled slide offset.
        let mut drawer_scrim_hits: Vec<crate::host::HeaderHit> = Vec::new();
        backend.native_views.borrow_mut().enter_pass(crate::native_views::Pass::Overlay);
        for drawer in &deferred_drawers {
            paint_drawer_overlay(
                &backend,
                &text_store,
                skin.as_ref(),
                focused_layout,
                caret_visible,
                spinner_phase,
                now,
                drawer,
                &mut overlay_rects,
                &mut overlay_texts,
                &mut overlay_image_requests,
                &mut overlay_graphics_requests,
                &mut drawer_scrim_hits,
            );
        }
        // Drawer-scrim taps re-use the header-hit dispatch
        // pipeline so a tap on the scrim runs the navigator's
        // CloseDrawer command. Append after the per-frame walk
        // so they're ordered against any normal header hits;
        // pointer dispatch iterates in reverse so the scrim hit
        // (added last) wins against under-screen header taps.
        host.header_hits.borrow_mut().extend(drawer_scrim_hits);

        // Portals paint by their root's `z_index`, ties in mount order — a
        // `PortalLayer::Topmost` portal (`TOPMOST_PORTAL_Z`) above the
        // normal ones whenever they mounted, as on every other backend.
        crate::node::sort_into_paint_order(&mut deferred_overlays, |(n, _)| n);
        for (overlay_node, _) in &deferred_overlays {
            walk_overlay(
                &backend,
                &text_store,
                skin.as_ref(),
                focused_layout,
                caret_visible,
                spinner_phase,
                now,
                (viewport[0], viewport[1]),
                &mut overlay_image_requests,
                &mut overlay_graphics_requests,
                overlay_node,
                &mut overlay_rects,
                &mut overlay_texts,
            );
        }

        // Place the platform views the walks reached. Done before the
        // device chrome: a view under a translucent status bar stays up,
        // as it would on the device.
        if backend.native_views.borrow().any() {
            use crate::native_views::Painted;
            let placements = backend.native_views.borrow_mut().finish_frame([
                Painted { rects: &rects, images: &image_requests, graphics: &graphics_requests },
                Painted { rects: &nav_top_rects, images: &nav_top_image_requests, graphics: &nav_top_graphics_requests },
                Painted { rects: &overlay_rects, images: &overlay_image_requests, graphics: &overlay_graphics_requests },
            ]);
            for (view, at, covered) in placements {
                view.place_covered(at, &covered);
            }
        }

        // Device chrome — status bar + home indicator. Painted
        // last so it sits on top of every other batch incl.
        // modals + the keyboard. Real iOS lets full-screen
        // modals optionally hide the status bar; for the
        // simulator we keep it pinned, matching design-tool
        // behavior. The skin reads `chrome_glyphs` (held above
        // for the full render) to grab the pre-shaped clock
        // buffer.
        skin.paint_device_chrome(
            (viewport[0], viewport[1]),
            skin.safe_area_insets(),
            now,
            &chrome_glyphs,
            &mut overlay_rects,
            &mut overlay_texts,
        );

        let (vx, vy, vw, vh) = surface_viewport;
        // Text rasterizes at the surface's density: the text pass gets the pass's
        // physical size and each area its physical position and scale. At
        // the logical size glyphs were drawn at 1x and the pass viewport
        // stretched them (blurry on a 2x display); rects are vector and
        // never showed it.
        let viewport_px = crate::text::TextTarget {
            size: [vw.max(1.0).round() as u32, vh.max(1.0).round() as u32],
            scale: (vw / viewport[0].max(1.0), vh / viewport[1].max(1.0)),
        };

        // Phase 1: upload a texture for every loaded image drawn
        // this frame. Each call mutably borrows `self.image_cache`,
        // so it runs as a separate pass before phase 2 collects
        // immutable references to the bind groups. Loading and
        // decoding already happened on the backend
        // (`crate::image_load`); the walk captured each node's state.
        self.frame_counter += 1;
        let px_scale = if logical_viewport.0 > 0.0 {
            surface_viewport.2 / logical_viewport.0
        } else {
            1.0
        };
        let texture_keys = |reqs: &[ImageRequest], this: &mut Self| -> Vec<Option<ImageTexKey>> {
            reqs.iter()
                .map(|req| match &req.state {
                    ImageDrawState::Loaded(img) => {
                        this.ensure_image_texture(device, queue, img, req.rect, px_scale)
                    }
                    _ => None,
                })
                .collect()
        };
        let main_keys = texture_keys(&image_requests, self);
        let nav_top_keys = texture_keys(&nav_top_image_requests, self);
        let overlay_keys = texture_keys(&overlay_image_requests, self);
        let frame = self.frame_counter;
        self.image_cache.retain(|_, e| {
            e.source.strong_count() > 0 && frame.saturating_sub(e.last_used) <= IMAGE_TEXTURE_IDLE_FRAMES
        });
        // Phase 2: resolve each request to either a textured-quad
        // draw (loaded) or the missing-image placeholder (failed).
        // A pending fetch paints nothing.
        let resolve_draws = |reqs: &[ImageRequest],
                             keys: &[Option<ImageTexKey>],
                             rects: &mut Vec<RectInstance>,
                             cache: &std::collections::HashMap<ImageTexKey, ImageEntry>|
         -> Vec<(crate::draw_plan::PaintSlot, Result<(ImageInstance, ImageTexKey), std::ops::Range<u32>>)> {
            let mut out = Vec::new();
            for (req, key) in reqs.iter().zip(keys) {
                match (&req.state, key.and_then(|k| cache.get(&k).map(|e| (k, e)))) {
                    (ImageDrawState::Loaded(_), Some((key, entry))) => {
                        let (rect, uv_rect) = fit_image(req.fit, req.position, req.rect, entry.size);
                        out.push((
                            req.slot,
                            Ok((
                                ImageInstance {
                                    rect,
                                    uv_rect,
                                    tint: [1.0, 1.0, 1.0, 1.0],
                                    rotation: req.rotation,
                                    opacity: req.opacity,
                                    _pad: [0.0; 2],
                                    clip_rect: req.clip.0,
                                    clip_radii: req.clip.1,
                                },
                                key,
                            )),
                        ));
                    }
                    (ImageDrawState::Pending, _) => {}
                    _ => {
                        // The placeholder's rects go past the layer's
                        // staged ones and draw at the image's slot.
                        let from = rects.len() as u32;
                        paint_image_placeholder(
                            req.rect.0,
                            req.rect.1,
                            req.rect.2,
                            req.rect.3,
                            &req.src,
                            req.alt.as_deref(),
                            req.opacity,
                            rects,
                        );
                        out.push((req.slot, Err(from..rects.len() as u32)));
                    }
                }
            }
            out
        };
        // How many rects each layer's walk staged, before placeholders.
        let main_staged_rects = rects.len() as u32;
        let nav_top_staged_rects = nav_top_rects.len() as u32;
        let overlay_staged_rects = overlay_rects.len() as u32;
        let main_image_specs =
            resolve_draws(&image_requests, &main_keys, &mut rects, &self.image_cache);
        let nav_top_image_specs = resolve_draws(
            &nav_top_image_requests,
            &nav_top_keys,
            &mut nav_top_rects,
            &self.image_cache,
        );
        let overlay_image_specs = resolve_draws(
            &overlay_image_requests,
            &overlay_keys,
            &mut overlay_rects,
            &self.image_cache,
        );

        // ----- Submit 0: Graphics offscreen renders -----
        //
        // For every `NodeKind::Graphics` node in the tree (across
        // main + nav-top + overlay layers), ensure an offscreen
        // texture exists at the node's current pixel size and
        // invoke the user-registered drawer to encode into it.
        // Submitted *before* the main pass so the main batch's
        // image-pipeline sample of the same texture reads a
        // fresh frame. One encoder + one submit total — each
        // drawer encodes its own render pass(es) on this shared
        // encoder.
        if !graphics_requests.is_empty()
            || !nav_top_graphics_requests.is_empty()
            || !overlay_graphics_requests.is_empty()
        {
            let mut encoder0 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("idealyst-graphics-pre"),
            });
            let all = graphics_requests
                .iter()
                .chain(nav_top_graphics_requests.iter())
                .chain(overlay_graphics_requests.iter());
            // Convert the node's logical-px rect to *physical* px
            // so the offscreen texture matches the surface's
            // device pixel ratio. Allocating at logical px and
            // composing into a 2x-or-greater logical rect makes
            // the drawer's output read as pixelated on Retina /
            // hi-DPI displays — bilinear upsampling at sample
            // time can't recover detail that wasn't rendered.
            let scale_x = if logical_viewport.0 > 0.0 {
                surface_viewport.2 / logical_viewport.0
            } else {
                1.0
            };
            let scale_y = if logical_viewport.1 > 0.0 {
                surface_viewport.3 / logical_viewport.1
            } else {
                1.0
            };
            // Cap the dynamic-borrow split: gather a snapshot of
            // (node, layout_id, size, created_at) up front so the
            // `node.borrow()` lifetime doesn't collide with the
            // later `borrow_mut()` on the drawer slot, which lives
            // *inside* the same `NodeData`.
            #[derive(Clone)]
            struct PendingGraphics {
                node: crate::node::WgpuNode,
                layout_id: runtime_layout::LayoutNode,
                size: (u32, u32),
                created_at: crate::time::Instant,
            }
            let mut pending: Vec<PendingGraphics> = Vec::new();
            for req in all {
                let (px_w, px_h) = (
                    (req.rect.2 * scale_x).round().max(1.0) as u32,
                    (req.rect.3 * scale_y).round().max(1.0) as u32,
                );
                let data = req.node.borrow();
                let layout_id = data.layout;
                let created_at = match &data.kind {
                    NodeKind::Graphics { created_at, .. } => *created_at,
                    _ => continue,
                };
                pending.push(PendingGraphics {
                    node: req.node.clone(),
                    layout_id,
                    size: (px_w, px_h),
                    created_at,
                });
            }
            for p in pending {
                // Allocate / resize the offscreen target. Holds an
                // immutable borrow on `self.graphics_cache` for the
                // duration of the drawer call so we can pass
                // `&entry.view` without cloning the un-cloneable
                // `wgpu::TextureView`.
                let entry =
                    match self.ensure_graphics_texture(device, p.layout_id, p.size.0, p.size.1) {
                        Some(e) => e,
                        None => continue,
                    };
                let mut frame = crate::node::GraphicsFrame {
                    device,
                    queue,
                    view: &entry.view,
                    texture: &entry.texture,
                    encoder: &mut encoder0,
                    size: p.size,
                    scale: scale_x,
                    elapsed: crate::time::Instant::now().saturating_duration_since(p.created_at),
                };
                if let NodeKind::Graphics { drawer, .. } = &p.node.borrow().kind {
                    if let Some(d) = drawer.borrow_mut().as_mut() {
                        d(&mut frame);
                    }
                }
            }
            queue.submit(std::iter::once(encoder0.finish()));
            self.last_frame_submits += 1;
        }

        // Build textured-quad specs for each Graphics node so the
        // main / nav-top / overlay batches composite them via
        // the image pipeline alongside regular images.
        type GraphicsSpec = (crate::draw_plan::PaintSlot, (ImageInstance, runtime_layout::LayoutNode));
        let mut main_graphics_specs: Vec<GraphicsSpec> = Vec::new();
        let mut nav_top_graphics_specs: Vec<GraphicsSpec> = Vec::new();
        let mut overlay_graphics_specs: Vec<GraphicsSpec> = Vec::new();
        let resolve_graphics_draws =
            |reqs: &[GraphicsRequest],
             out: &mut Vec<GraphicsSpec>,
             cache: &std::collections::HashMap<
                runtime_layout::LayoutNode,
                GraphicsTextureEntry,
            >| {
                for req in reqs {
                    let layout_id = req.node.borrow().layout;
                    if !cache.contains_key(&layout_id) {
                        continue;
                    }
                    out.push((
                        req.slot,
                        (
                            ImageInstance {
                                rect: [req.rect.0, req.rect.1, req.rect.2, req.rect.3],
                                uv_rect: [0.0, 0.0, 1.0, 1.0],
                                tint: [1.0, 1.0, 1.0, 1.0],
                                rotation: req.rotation,
                                opacity: req.opacity,
                                _pad: [0.0; 2],
                                clip_rect: req.clip.0,
                                clip_radii: req.clip.1,
                            },
                            layout_id,
                        ),
                    ));
                }
            };
        resolve_graphics_draws(
            &graphics_requests,
            &mut main_graphics_specs,
            &self.graphics_cache,
        );
        resolve_graphics_draws(
            &nav_top_graphics_requests,
            &mut nav_top_graphics_specs,
            &self.graphics_cache,
        );
        resolve_graphics_draws(
            &overlay_graphics_requests,
            &mut overlay_graphics_specs,
            &self.graphics_cache,
        );

        // ----- The frame's draw: one upload per pipeline, one pass -----
        //
        // Every layer's rects, images and glyphs are uploaded once, in
        // draw order, then one pass draws them as ranges: the main
        // content (with the keyboard), the nav-slide top screen over it,
        // then the overlays and the device frame on top. A queue applies
        // all its buffer writes before a submit's commands run, so
        // uploading once per frame is what lets every batch share a
        // submit; a submit per batch costs a pass, a command buffer and
        // a staging write each, and a docs page has hundreds of batches.
        let image_draw = |(inst, key): &(ImageInstance, _)| ImageDraw {
            instance: *inst,
            bind_group: match self.image_cache.get(key) {
                Some(e) => &e.bind_group,
                None => unreachable!("resolved-but-missing image texture in cache"),
            },
        };
        let graphics_draw = |(inst, layout_id): &(ImageInstance, runtime_layout::LayoutNode)| ImageDraw {
            instance: *inst,
            bind_group: &self.graphics_cache[layout_id].bind_group,
        };
        // Rects: main, then nav-top, then overlay, in one buffer.
        let nav_top_rect_base = rects.len() as u32;
        let overlay_rect_base = nav_top_rect_base + nav_top_rects.len() as u32;
        // Each layer's pictures (images, failed images' placeholders,
        // graphics) in staging order, as draws of the frame's buffers.
        let mut image_draws: Vec<ImageDraw<'_>> = Vec::new();
        let mut layer_pictures = |images: &[(crate::draw_plan::PaintSlot, Result<(ImageInstance, ImageTexKey), std::ops::Range<u32>>)],
                                  graphics: &[GraphicsSpec],
                                  rect_base: u32| {
            use crate::draw_plan::PictureDraw;
            let mut pictures: Vec<(crate::draw_plan::PaintSlot, PictureDraw)> = Vec::with_capacity(images.len() + graphics.len());
            let (mut i, mut g) = (0, 0);
            while i < images.len() || g < graphics.len() {
                let image_next = match (images.get(i), graphics.get(g)) {
                    (Some(a), Some(b)) => a.0 <= b.0,
                    (a, _) => a.is_some(),
                };
                if image_next {
                    let (slot, draw) = &images[i];
                    i += 1;
                    pictures.push((
                        *slot,
                        match draw {
                            Ok(spec) => {
                                image_draws.push(image_draw(spec));
                                PictureDraw::Quad(image_draws.len() as u32 - 1)
                            }
                            Err(r) => PictureDraw::Rects(rect_base + r.start..rect_base + r.end),
                        },
                    ));
                } else {
                    let (slot, spec) = &graphics[g];
                    g += 1;
                    image_draws.push(graphics_draw(spec));
                    pictures.push((*slot, PictureDraw::Quad(image_draws.len() as u32 - 1)));
                }
            }
            pictures
        };
        let main_pictures = layer_pictures(&main_image_specs, &main_graphics_specs, 0);
        let nav_top_pictures = layer_pictures(&nav_top_image_specs, &nav_top_graphics_specs, nav_top_rect_base);
        let overlay_pictures = layer_pictures(&overlay_image_specs, &overlay_graphics_specs, overlay_rect_base);

        let mut all_rects = rects;
        all_rects.extend_from_slice(&nav_top_rects);
        all_rects.extend_from_slice(&overlay_rects);
        // Where the logical viewport lands in the target, for shaders that
        // work from the fragment's target position (stroke segments).
        let frame = ([vx, vy], [vw / viewport[0].max(1.0), vh / viewport[1].max(1.0)]);
        self.rect.upload(device, queue, viewport, frame, &all_rects);
        self.image.upload(device, queue, viewport, &image_draws);
        // Glyphs: `text_starts[i]` is where the i-th text (main, then
        // nav-top, then overlay) begins.
        let text_starts = {
            let mut fs = host.font_system().borrow_mut();
            let turns = backend.text_turns.borrow();
            prepare_text_turned(
                &mut self.text,
                &mut fs,
                device,
                queue,
                viewport_px,
                &[&texts, &nav_top_texts, &overlay_texts],
                &turns,
            )
        };
        let text_range = |lo: usize, hi: usize| text_starts[lo]..text_starts[hi];
        let nav_top_text_base = texts.len();
        let overlay_text_base = nav_top_text_base + nav_top_texts.len();
        let text_count = overlay_text_base + overlay_texts.len();
        let device_corner_radius = skin.device_corner_radius();
        if device_corner_radius > 0.0 {
            self.device_frame.upload(queue, viewport, device_corner_radius);
        }

        // Each layer draws its rects, pictures and texts interleaved in
        // the order the walk staged them (`crate::draw_plan`). The main
        // layer's texts carry barriers (`text_barriers[i]` is how many
        // rects were staged before `texts[i]`); the nav-top and overlay
        // walks keep none, so their texts draw over the rest of the layer.
        use crate::draw_plan::{plan, Step};
        let main_plan = plan(0..main_staged_rects, 0..nav_top_text_base, Some(&text_barriers), &main_pictures);
        let nav_top_plan = plan(
            nav_top_rect_base..nav_top_rect_base + nav_top_staged_rects,
            nav_top_text_base..overlay_text_base,
            None,
            &nav_top_pictures,
        );
        let overlay_plan = plan(
            overlay_rect_base..overlay_rect_base + overlay_staged_rects,
            overlay_text_base..text_count,
            None,
            &overlay_pictures,
        );

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("idealyst-frame"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("idealyst-frame-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        // See `frame_clear_color`. The device silhouette
                        // (bezel + notch + rounded corners) is painted
                        // *opaque black on top* by the skin and the
                        // `device_frame` inverse-SDF draw.
                        load: wgpu::LoadOp::Clear(frame_clear_color(
                            runtime_shared::host::window_transparent(),
                            backend.app_background,
                        )),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_viewport(vx, vy, vw.max(1.0), vh.max(1.0), 0.0, 1.0);

            // Main content and the keyboard, then the nav-slide top
            // screen over it, then the overlays; the device frame (opaque
            // black outside the rounded display path) goes last so it
            // sits on top of every other layer and the skin's chrome
            // needs no corner masks.
            for step in main_plan.iter().chain(&nav_top_plan).chain(&overlay_plan) {
                match step {
                    Step::Rects(r) => self.rect.draw(&mut pass, r.clone()),
                    Step::Quads(r) => self.image.draw(&mut pass, &image_draws, r.clone()),
                    Step::Texts(r) => draw_text(&self.text, &mut pass, text_range(r.start, r.end)),
                }
            }
            if device_corner_radius > 0.0 {
                self.device_frame.draw(&mut pass);
            }
        }
        queue.submit(std::iter::once(encoder.finish()));
        self.last_frame_submits += 1;

        drop(text_store);
        drop(backend);
    }
}

// ---------------------------------------------------------------------------
// Tree walk
// ---------------------------------------------------------------------------

/// Recursive tree walk. Accumulates draw commands into `rects` and
/// `texts` in tree order (back-to-front).
///
/// - `now` is the frame's reference clock for sampling the animator
///   — passed through so every node in the frame sees the same
///   time and avoids one-pixel jitter from timestamp drift.
/// - `clip` is the current scissor rect in logical screen space —
///   narrowed when entering a `ScrollView`. Glyphs intersect it via
///   `TextBounds`; rects are frustum-culled if entirely outside.
///   Per-fragment partial rect clipping is a shader follow-up.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn walk<'a>(
    backend: &WgpuBackend,
    text_store: &'a TextStore,
    skin: &dyn crate::painter::Painter,
    focused_input_layout: Option<LayoutNode>,
    caret_visible: bool,
    spinner_phase: f32,
    now: Instant,
    clip: (f32, f32, f32, f32),
    // `clip`'s corner radii `[tl, tr, br, bl]`: the rounded clip an
    // `overflow: hidden` ancestor imposes (see `narrow_clip`).
    clip_radii: [f32; 4],
    node: &WgpuNode,
    parent_x: f32,
    parent_y: f32,
    // Accumulated multiplicative transform from animated ancestors.
    // `1.0` at the root call (no ancestor) and at every entry point
    // that re-starts a walk (overlay pass, nav-top pass, drawer
    // pass) — those have their own coord systems anchored to the
    // viewport, not to an in-flow chain of animated parents.
    acc_scale_x: f32,
    acc_scale_y: f32,
    acc_opacity: f32,
    // Nearest enclosing `ScrollView` ancestor at this depth, or
    // `None` if we're outside any scroll container. Set when the
    // walk enters a `ScrollView`; cleared (set to the new
    // enclosing scroll) at any re-entry point that doesn't
    // inherit the same scroll context (overlays, nav transitions,
    // drawer slots all render against the viewport, not a scroll
    // container). Used by the `Position::Sticky` branch to look
    // up its pin context — see `crate::sticky`.
    enclosing_scroll: Option<crate::sticky::EnclosingScroll>,
    rects: &mut Vec<RectInstance>,
    texts: &mut Vec<StagedText<'a>>,
    // Parallel to `texts`: `text_barriers[i]` records
    // `rects.len()` at the moment `texts[i]` was staged. The
    // renderer uses this to split the rect batch around each
    // text so DOM-order layering survives the pass-per-batch
    // submission model (welcome's planet front/back relies on
    // it — a planet view declared AFTER the text needs to
    // render ABOVE the text, not below).
    text_barriers: &mut Vec<usize>,
    deferred_overlays: &mut Vec<(WgpuNode, (f32, f32))>,
    deferred_nav_tops: &mut Vec<DeferredNavTop>,
    deferred_drawers: &mut Vec<DeferredDrawer>,
    image_requests: &mut Vec<ImageRequest>,
    graphics_requests: &mut Vec<GraphicsRequest>,
    header_hits: &mut Vec<crate::host::HeaderHit>,
) {
    // `display: none`: Taffy already zeroed the subtree, but a zero-size
    // node can still stage a shadow or an overflowing child; draw none of it.
    if crate::node::is_display_none(node) {
        return;
    }
    let data = node.borrow();
    let frame = backend.layout.frame_of(data.layout);
    // ---- Animated overrides ------------------------------------------
    //
    // The framework's animation system writes per-frame values into
    // `NodeData.animated` via `set_animated_*`. We read those
    // here and apply them on top of the static Taffy frame:
    //   1. Scale the layout-space rect by the accumulated ancestor
    //      scale (so a child of a scaled parent fits inside the
    //      parent's visible box).
    //   2. Apply this node's own (scale around center, then translate)
    //      transform — matches CSS `transform: translate() scale()`
    //      semantics with `transform-origin: 50% 50%`.
    //   3. Multiply opacity through the ancestor chain so a parent's
    //      animated fade dims the whole subtree.
    //
    // No animated overrides ⇒ all locals default to identity and the
    // math reduces to `x = parent_x + frame.x` (the pre-animation
    // behavior).
    let (local_tx, local_ty, local_sx, local_sy, local_opacity, local_rot, local_bg, local_fg) = {
        let av = data.animated.as_deref();
        (
            av.and_then(|a| a.translate_x).unwrap_or(0.0),
            // A `Translate` keyboard avoider's lift composes with the
            // author's own animated translate.
            av.and_then(|a| a.translate_y).unwrap_or(0.0) - data.keyboard_lift,
            av.and_then(|a| a.scale_x).unwrap_or(1.0),
            av.and_then(|a| a.scale_y).unwrap_or(1.0),
            av.and_then(|a| a.opacity),
            av.and_then(|a| a.rotate_z).unwrap_or(0.0),
            av.and_then(|a| a.background_color),
            av.and_then(|a| a.foreground_color),
        )
    };
    let base_w = frame.width * acc_scale_x;
    let base_h = frame.height * acc_scale_y;
    let base_x = parent_x + frame.x * acc_scale_x;
    let base_y_pre_sticky = parent_y + frame.y * acc_scale_y;
    // `Position::Sticky` pin shift. When the node is in the
    // sticky registry AND its enclosing scroll context matches
    // the one we're currently walking inside of, add the per-axis
    // pin translate from `runtime_shared::sticky::translate`. The
    // shift propagates to children too (sticky pins the whole
    // subtree, matching CSS).
    //
    // The translate is in pre-animation space (computed before
    // the centered scale + animation translate below), so a
    // sticky node can still carry a scale/opacity animation on
    // top of the pin. Pre-multiplying by `acc_scale_y` matches
    // how the layout-space `frame.y` was scaled into `base_y`.
    //
    // No-op when there's no scroll ancestor (registry entry's
    // `scroll_layout` is `None`) or when the node isn't in the
    // registry — matches the CSS "no scrolling parent ⇒
    // relative" fall-back and the non-sticky default.
    let (sticky_translate_x, sticky_translate_y) = if let Some(scroll) = enclosing_scroll {
        let key = std::rc::Rc::as_ptr(node) as usize;
        backend
            .sticky_registry
            .get(&key)
            .and_then(|child| {
                if child.scroll_layout == Some(scroll.scroll_layout) {
                    let (dx, dy) = runtime_shared::sticky::translate(
                        child.insets,
                        child.natural,
                        child.size,
                        scroll.scroll_offset,
                        scroll.scroll_extent,
                    );
                    // Each axis pre-multiplied by ITS OWN accumulated
                    // scale, matching how `frame.x` / `frame.y` were
                    // scaled into the base origin above. Using one
                    // scale for both would skew the pin under a
                    // non-uniform ancestor scale.
                    Some((dx * acc_scale_x, dy * acc_scale_y))
                } else {
                    None
                }
            })
            .unwrap_or((0.0, 0.0))
    } else {
        (0.0, 0.0)
    };
    let base_x = base_x + sticky_translate_x;
    let base_y = base_y_pre_sticky + sticky_translate_y;
    // Static transform from stylesheet `transform: [...]`. Translate
    // and scale only; percent translates resolve against the node's
    // pre-scale pixel size (`frame.width` / `frame.height`), matching
    // CSS's `transform: translateX(50%)` semantics. Static and
    // animated transforms compose multiplicatively (scale) /
    // additively (translate) — static first, then animated, mirroring
    // iOS's CGAffineTransform baking order.
    // Partway from the previous one while a `transform_transition` runs.
    let shown = data.drawn_transform(&backend.animator, now);
    let static_tx = shown.translate.x.map_or(0.0, |t| t.resolve(frame.width));
    let static_ty = shown.translate.y.map_or(0.0, |t| t.resolve(frame.height));
    let static_sx = shown.scale[0];
    let static_sy = shown.scale[1];
    let combined_sx = static_sx * local_sx;
    let combined_sy = static_sy * local_sy;
    let combined_tx = static_tx + local_tx;
    let combined_ty = static_ty + local_ty;
    let cx = base_x + base_w * 0.5;
    let cy = base_y + base_h * 0.5;
    let w = base_w * combined_sx;
    let h = base_h * combined_sy;
    let x = cx - w * 0.5 + combined_tx;
    let y = cy - h * 0.5 + combined_ty;
    // Effective per-node opacity. When the animation system has
    // written an `Opacity` value, it takes over from the static
    // stylesheet `r.opacity` (matches iOS / web semantics: the
    // animation supersedes the resting value). When unwritten,
    // sample the stylesheet fade once for the entire subtree.
    let local_opacity_eff = local_opacity.unwrap_or_else(|| {
        backend.animator.sample(TweenKey::new(data.layout, AnimProperty::Opacity), data.render.opacity, now)
    });
    let node_opacity = acc_opacity * local_opacity_eff;
    // Pre-compute child propagation values so we don't recompute
    // them in every recursion site. Local scale + opacity multiply
    // through to the subtree; local translate does NOT (it shifts
    // the rect once, not each descendant a second time — the
    // child's `parent_x` is already at `x`, this node's animated
    // origin).
    let child_acc_scale_x = acc_scale_x * combined_sx;
    let child_acc_scale_y = acc_scale_y * combined_sy;
    let child_acc_opacity = node_opacity;

    // A toggle, slider and spinner take their `background` style as
    // the tint of their active part, so it must not also fill the
    // node. A text field's box is drawn from its style here like any
    // view's, unless the skin draws the whole field itself
    // (`Painter::draws_widget_frames`).
    let is_native_widget = match data.kind {
        NodeKind::Toggle { .. } | NodeKind::Slider { .. } | NodeKind::ActivityIndicator { .. } => true,
        NodeKind::TextInput { .. } | NodeKind::TextArea { .. } => skin.draws_widget_frames(),
        _ => false,
    };

    let r = &data.render;
    // Portals are hoisted to the top-z viewport pass — they
    // must be deferred regardless of where their in-flow
    // position lands, otherwise scrolling the host content
    // (which shifts the portal's flow origin off-clip)
    // would silently drop the modal from the frame.
    if let NodeKind::Portal { hidden, .. } = &data.kind {
        // A hidden portal (its screen is behind) is not painted at all.
        if !hidden.get() {
            deferred_overlays.push((node.clone(), (parent_x, parent_y)));
        }
        return;
    }
    // A rotation (static `Transform::Rotate` plus an animated `RotateZ`)
    // turns everything this node and its subtree stage, around this
    // node's centre, once the subtree is walked (`rotate_staged`).
    let turn = (shown.rotate + local_rot).to_radians();
    let staged_from = (rects.len(), image_requests.len(), graphics_requests.len(), texts.len());
    let pivot = (x + w * 0.5, y + h * 0.5);
    // Cull entirely-out-of-clip rects. Doesn't handle partial
    // overlap (a half-visible row will still draw past the
    // scrollview's edge). Real per-fragment clipping is shader work.
    let in_clip = !(x + w < clip.0 || x > clip.0 + clip.2 || y + h < clip.1 || y > clip.1 + clip.3);
    if !is_native_widget && in_clip {
        let has_bg = r.background.is_some() || local_bg.is_some();
        let has_gradient = r.gradient.is_some();
        let any_border = r.border_width.iter().any(|w| *w > 0.0);
        // Painter-driven press feedback may add a background even
        // when the author's style didn't — M3's filled-button
        // state-layer paints an 8% on-primary overlay regardless
        // of the resolved bg. Resolve the overlay (if any) once
        // here so the `has_bg || any_border || press_overlay`
        // gate decides whether to stage a rect at all.
        let press_overlay = if matches!(data.kind, NodeKind::Button { .. }) {
            let t = backend.animator.sample(
                TweenKey::new(data.layout, AnimProperty::PressProgress),
                0.0,
                now,
            );
            if t > 0.0 {
                skin.button_press_visual(t).bg_overlay
            } else {
                None
            }
        } else {
            None
        };
        if has_bg || has_gradient || any_border || press_overlay.is_some() {
            // Drop shadow gets staged *first* so it paints
            // underneath the main rect. The shadow quad covers
            // the visual rect shifted by `(offset.x, offset.y)`
            // and expanded by `blur` on every side; the fragment
            // shader takes care of the soft falloff via the
            // `shadow_blur > 0` path.
            // The color samples the `shadow_transition` tween (see
            // `backend_impl::animate_shadow`); a fully faded-out
            // shadow stages nothing.
            let shadow = r.shadow.as_ref().map(|sh| {
                let c = backend.animator.sample_color(
                    TweenKey::new(data.layout, AnimProperty::ShadowColor),
                    sh.color,
                    now,
                );
                (sh, c)
            });
            if let Some((sh, c)) = shadow.filter(|(_, c)| c[3] > 0.0) {
                let bw = sh.blur.max(0.0);
                let shadow_color = srgb_rgba_to_linear([c[0], c[1], c[2], c[3] * node_opacity]);
                rects.push(RectInstance {
                    rect: [
                        x + sh.offset[0] - bw,
                        y + sh.offset[1] - bw,
                        w + bw * 2.0,
                        h + bw * 2.0,
                    ],
                    bg: shadow_color,
                    // Same corner radii as the visual rect — the
                    // shader compares against the *inner* SDF
                    // (half-extent inset by `bw`), so the shadow
                    // hugs whatever shape the rect itself has.
                    corner_radius: r.corner_radius,
                    border_color: [0.0; 4],
                    border_width: 0.0,
                    rotation: 0.0,
                    shadow_blur: bw,
                    ..no_gradient_fields()
                });
            }
            // Animated `BackgroundColor` (from `set_animated_color`)
            // takes precedence over both the animator-tween and the
            // static stylesheet value — same posture as iOS / web.
            let bg = if let Some(av_bg) = local_bg {
                av_bg
            } else {
                let bg_rest = r.background.unwrap_or([0.0; 4]);
                backend.animator.sample_color(
                    TweenKey::new(data.layout, AnimProperty::BackgroundColor),
                    bg_rest,
                    now,
                )
            };
            // Composite the skin's press overlay on top of the
            // resolved (possibly-tweening) background using
            // standard source-over alpha. The overlay's alpha is
            // already weighted by `t` inside the skin.
            let bg = if let Some(ov) = press_overlay {
                composite_over(bg, ov)
            } else {
                bg
            };
            // A dashed / dotted border can't be the shader's ring (it
            // has no pattern and no attribute left to carry one): the
            // node's rect is staged fill-only and the marks follow it
            // as their own instances — see `border_marks`.
            let patterned = r.border_style != runtime_shared::BorderStyle::Solid;
            // The shader's ring is uniform: it draws only a solid border
            // whose four sides match. Anything else is staged as marks.
            let ring = !patterned
                && r.border_width.iter().all(|bw| *bw == r.border_width[0])
                && r.border_color.iter().all(|c| *c == r.border_color[0]);
            let bw = if ring { r.border_width[0] } else { 0.0 };
            let bc = backend.animator.sample_color(
                TweenKey::new(data.layout, AnimProperty::BorderTopColor),
                r.border_color[0],
                now,
            );
            let bg_lin = srgb_rgba_to_linear([bg[0], bg[1], bg[2], bg[3] * node_opacity]);
            // The ring fades with the node like its fill does (the
            // shader mixes the ring in by `border_color.a`).
            let bc_lin = srgb_rgba_to_linear([bc[0], bc[1], bc[2], bc[3] * node_opacity]);
            // Gradient takes over the fill when present. The
            // gradient's per-stop alpha already encodes the
            // author's intent; we still multiply by `node_opacity`
            // through `bg.a` (passed to the shader as the gradient
            // post-mix multiplier), so an animated `Opacity` on a
            // gradient view fades the whole gradient correctly.
            let sg = stage_gradient(r.gradient.as_ref(), data.animated.as_deref());
            // For the gradient path, the shader reads `bg.a` as the
            // gradient's post-mix alpha multiplier (the rgb of `bg`
            // is ignored). Bake `node_opacity` in once so both
            // solid and gradient paths share the same staging
            // contract.
            let main_bg = if sg.kind > 0.5 {
                [1.0, 1.0, 1.0, node_opacity]
            } else {
                bg_lin
            };
            rects.push(RectInstance {
                rect: [x, y, w, h],
                bg: main_bg,
                corner_radius: r.corner_radius,
                border_color: bc_lin,
                border_width: bw,
                rotation: 0.0,
                shadow_blur: 0.0,
                _pad: 0.0,
                gradient_kind: sg.kind,
                gradient_params: sg.params,
                gradient_offsets: sg.offsets_03,
                gradient_offset_4: sg.offset_4,
                _pad_g: [0.0; 3],
                gradient_stop0: sg.stops[0],
                gradient_stop1: sg.stops[1],
                gradient_stop2: sg.stops[2],
                gradient_stop3: sg.stops[3],
                gradient_stop4: sg.stops[4],
                clip_rect: [0.0; 4],
                clip_radii: [0.0; 4],
            });
            if !ring && any_border {
                // Same per-side colour tweens the style diff drives
                // (`backend_impl::maybe_animate_color`), then the
                // node's opacity and the sRGB→linear step the fill and
                // the solid ring get.
                let props = [
                    AnimProperty::BorderTopColor,
                    AnimProperty::BorderRightColor,
                    AnimProperty::BorderBottomColor,
                    AnimProperty::BorderLeftColor,
                ];
                let mut srgb = [[0.0f32; 4]; 4];
                for side in 0..4 {
                    srgb[side] = if side == 0 {
                        bc
                    } else {
                        backend.animator.sample_color(
                            TweenKey::new(data.layout, props[side]),
                            r.border_color[side],
                            now,
                        )
                    };
                }
                let lin = srgb.map(|[cr, cg, cb, ca]| srgb_rgba_to_linear([cr, cg, cb, ca * node_opacity]));
                if patterned {
                    let marks = crate::border_marks::border_marks(
                        w,
                        h,
                        r.border_width,
                        srgb,
                        r.corner_radius,
                        r.border_style,
                    );
                    rects.extend(crate::border_marks::mark_instances(&marks, [x, y, w, h], 0.0, lin));
                } else {
                    // Solid sides that differ. Each side is a straight
                    // rect; clipping them to the node's rounded box
                    // (within any clip already in force) rounds their
                    // outer corners as the shader's ring would.
                    let marks = crate::border_marks::solid_side_marks(w, h, r.border_width);
                    let (side_clip, side_radii) = if r.corner_radius.iter().any(|c| *c > 0.0) {
                        narrow_clip((clip, clip_radii), (x, y, w, h), r.corner_radius)
                    } else {
                        (clip, clip_radii)
                    };
                    let mut sides = crate::border_marks::mark_instances(&marks, [x, y, w, h], 0.0, lin);
                    if (side_clip, side_radii) != (clip, clip_radii) {
                        for inst in &mut sides {
                            inst.clip_rect = [side_clip.0, side_clip.1, side_clip.2, side_clip.3];
                            inst.clip_radii = side_radii;
                        }
                    }
                    rects.extend(sides);
                }
            }
        }
    }

    if in_clip {
        match &data.kind {
            NodeKind::Text { .. } | NodeKind::Button { .. } => {
                if let Some(entry) = text_store.buffers.get(&data.layout) {
                    // Author-driven `ForegroundColor` override wins
                    // over the animator's `TextColor` tween, matching
                    // the bg branch above.
                    let mut color = if let Some(av_fg) = local_fg {
                        av_fg
                    } else {
                        backend.animator.sample_color(
                            TweenKey::new(data.layout, AnimProperty::TextColor),
                            r.color,
                            now,
                        )
                    };
                    // Inherit ancestor + own opacity into the
                    // glyph alpha. The shaped buffer is reused across
                    // frames, so we modulate alpha at stage time
                    // instead of re-shaping with a different color.
                    color[3] *= node_opacity;
                    // What the text's own colours (spans, emoji) are
                    // multiplied by: the same factors as `color`'s alpha.
                    let mut text_opacity = node_opacity;
                    // Painter-driven press feedback for Buttons:
                    // sample the press-progress tween and let the
                    // active skin convert it into a text-alpha
                    // factor + optional background overlay. Done
                    // here (post-color-tween, pre-stage) so theme
                    // crossfades and press feedback compose
                    // additively without interfering.
                    if matches!(data.kind, NodeKind::Button { .. }) {
                        let t = backend.animator.sample(
                            TweenKey::new(data.layout, AnimProperty::PressProgress),
                            0.0,
                            now,
                        );
                        if t > 0.0 {
                            let v = skin.button_press_visual(t);
                            color[3] *= v.text_alpha_factor;
                            text_opacity *= v.text_alpha_factor;
                        }
                    }
                    // A button centers its label in its frame: the label
                    // is shaped left-aligned at the content width, so it
                    // is offset by the slack on each axis. Text draws at
                    // its content box (inside padding); its buffer is
                    // shaped at that width with `text_align` on each
                    // line (`shape_text_to_layout`), so the layout has
                    // already placed a centered or right-aligned line
                    // and no offset is added here.
                    let (text_x, text_y) = match &data.kind {
                        NodeKind::Button { leading_icon, trailing_icon, .. }
                            if leading_icon.is_some() || trailing_icon.is_some() =>
                        {
                            let content = backend.layout.content_box_of(data.layout);
                            let row = button_icon_row(
                                (x + content.x, y + content.y, content.width, content.height),
                                data.style.as_ref().and_then(|s| s.justify_content),
                                entry,
                                leading_icon.is_some(),
                                trailing_icon.is_some(),
                            );
                            for (icon, at) in [(leading_icon, row.leading), (trailing_icon, row.trailing)] {
                                if let (Some(icon), Some([ix, iy])) = (icon, at) {
                                    // `currentColor`: the label's tint, press
                                    // and state styling included.
                                    let em = entry.font_size;
                                    paint_icon(
                                        ix, iy, em, em, icon.paths, icon.view_box, color, 1.0,
                                        icon.filled, rects,
                                    );
                                }
                            }
                            (row.label[0], row.label[1])
                        }
                        NodeKind::Button { .. } => {
                            let (tw, th) = measured_buffer_size(&entry.buffer);
                            (x + ((w - tw) * 0.5).max(0.0), y + ((h - th) * 0.5).max(0.0))
                        }
                        _ => {
                            let content = backend.layout.content_box_of(data.layout);
                            (x + content.x, y + content.y)
                        }
                    };
                    let tb = intersect_rect((x, y, w, h), clip);
                    // Run background chips for rich (styled-runs) text:
                    // the text layout has no background attribute, so paint a
                    // rect per contiguous same-metadata glyph group whose
                    // span declares one. Pushed BEFORE the barrier below so
                    // they render beneath this text's glyphs. Geometry comes
                    // from the shaped buffer itself (glyph x/w per layout
                    // run), so wrapping mid-chip paints one rect per line —
                    // the same visual web's inline spans produce.
                    if let Some(rich) = &entry.rich {
                        let any_bg = rich.iter().any(|sp| sp.background.is_some());
                        let any_line =
                            rich.iter().any(|sp| sp.underline.is_some() || sp.strike);
                        if any_bg || any_line {
                            for lrun in entry.buffer.layout_runs() {
                                let glyphs = lrun.glyphs;
                                let mut i = 0;
                                while i < glyphs.len() {
                                    let meta = glyphs[i].metadata;
                                    let start_gx = glyphs[i].x;
                                    let mut end_gx = glyphs[i].x + glyphs[i].w;
                                    let mut j = i + 1;
                                    while j < glyphs.len() && glyphs[j].metadata == meta {
                                        end_gx = glyphs[j].x + glyphs[j].w;
                                        j += 1;
                                    }
                                    let span = rich.get(meta);
                                    if let Some(bg) = span.and_then(|sp| sp.background) {
                                        rects.push(RectInstance {
                                            rect: [
                                                text_x + start_gx,
                                                text_y + lrun.line_top,
                                                end_gx - start_gx,
                                                lrun.line_height,
                                            ],
                                            bg: srgb_rgba_to_linear([
                                                bg[0],
                                                bg[1],
                                                bg[2],
                                                bg[3] * node_opacity,
                                            ]),
                                            corner_radius: [0.0; 4],
                                            border_color: [0.0; 4],
                                            border_width: 0.0,
                                            rotation: 0.0,
                                            shadow_blur: 0.0,
                                            ..no_gradient_fields()
                                        });
                                    }
                                    // Underline: the text layout has no
                                    // underline attribute either, so the
                                    // line is rect(s) under the baseline
                                    // off this same glyph group — which
                                    // is what makes it wrap correctly
                                    // (one group per line). Dotted/dashed
                                    // tile the run with the shared
                                    // on/off lengths, so the pattern
                                    // matches Android's hand-drawn one.
                                    // Strikethrough: a solid line through the
                                    // run at half the x-height, in the run's
                                    // own foreground, one rect per line.
                                    if span.is_some_and(|sp| sp.strike) {
                                        use runtime_shared::styled_text::underline_geometry as ug;
                                        let font_px = entry.font_size;
                                        let thickness =
                                            (font_px * ug::THICKNESS_RATIO).max(1.0);
                                        let y = text_y + lrun.line_y
                                            - font_px * ug::STRIKE_RAISE_RATIO
                                            - thickness / 2.0;
                                        let line_srgb = span
                                            .and_then(|sp| sp.color)
                                            .map(|[r, g, b, a]| {
                                                [
                                                    r as f32 / 255.0,
                                                    g as f32 / 255.0,
                                                    b as f32 / 255.0,
                                                    (a as f32 / 255.0) * node_opacity,
                                                ]
                                            })
                                            .unwrap_or(color);
                                        rects.push(RectInstance {
                                            rect: [text_x + start_gx, y, end_gx - start_gx, thickness],
                                            bg: srgb_rgba_to_linear(line_srgb),
                                            corner_radius: [0.0; 4],
                                            border_color: [0.0; 4],
                                            border_width: 0.0,
                                            rotation: 0.0,
                                            shadow_blur: 0.0,
                                            ..no_gradient_fields()
                                        });
                                    }
                                    if let Some((style, line_color)) =
                                        span.and_then(|sp| sp.underline.as_ref())
                                    {
                                        use runtime_shared::styled_text::underline_geometry as ug;
                                        let font_px = entry.font_size;
                                        let thickness =
                                            (font_px * ug::THICKNESS_RATIO).max(1.0);
                                        let y = text_y
                                            + lrun.line_y
                                            + (font_px * ug::BASELINE_GAP_RATIO).max(1.0);
                                        // No dedicated color ⇒ the run's
                                        // own foreground, falling back to
                                        // the node color for a run that
                                        // sets none. `color` has already
                                        // absorbed `node_opacity`; the two
                                        // explicit paths still have to.
                                        let line_srgb = line_color
                                            .map(|[r, g, b, a]| [r, g, b, a * node_opacity])
                                            .or_else(|| {
                                                span.and_then(|sp| sp.color).map(|[r, g, b, a]| {
                                                    [
                                                        r as f32 / 255.0,
                                                        g as f32 / 255.0,
                                                        b as f32 / 255.0,
                                                        (a as f32 / 255.0) * node_opacity,
                                                    ]
                                                })
                                            })
                                            .unwrap_or(color);
                                        let bg = srgb_rgba_to_linear(line_srgb);
                                        let mut push_segment = |x: f32, w: f32| {
                                            rects.push(RectInstance {
                                                rect: [text_x + x, y, w, thickness],
                                                bg,
                                                corner_radius: [0.0; 4],
                                                border_color: [0.0; 4],
                                                border_width: 0.0,
                                                rotation: 0.0,
                                                shadow_blur: 0.0,
                                                ..no_gradient_fields()
                                            });
                                        };
                                        match ug::dash_lengths(*style, thickness) {
                                            None => push_segment(start_gx, end_gx - start_gx),
                                            Some((on, off)) => {
                                                let period = on + off;
                                                let mut x = start_gx;
                                                while x < end_gx && period > 0.0 {
                                                    push_segment(x, on.min(end_gx - x));
                                                    x += period;
                                                }
                                            }
                                        }
                                    }
                                    i = j;
                                }
                            }
                        }
                    }
                    // A selection in this read-only text, beneath its
                    // glyphs as a browser draws one (`crate::text_select`).
                    if let Some(range) = backend.text_selection.as_ref().and_then(|s| s.range_in(node)) {
                        let range = crate::text_select::clamp_to_chars(entry.buffer.text(), range);
                        if !range.is_empty() {
                            let mut tint = skin.text_selection_color();
                            tint[3] *= node_opacity;
                            for [sx, top, sw, sh] in entry.buffer.selection_rects(range) {
                                rects.push(crate::widgets::rect_inst_rotated(
                                    text_x + sx,
                                    text_y + top,
                                    sw,
                                    sh,
                                    tint,
                                    [0.0; 4],
                                    [0.0; 4],
                                    0.0,
                                    0.0,
                                ));
                            }
                        }
                    }
                    // Record the rect count BEFORE this text — the
                    // renderer uses this to draw rects[0..barrier]
                    // beneath the text and rects[barrier..] above.
                    text_barriers.push(rects.len());
                    texts.push(StagedText {
                        buffer: &entry.buffer,
                        x: text_x,
                        y: text_y,
                        color,
                        clip: TextBounds {
                            left: tb.0 as i32,
                            top: tb.1 as i32,
                            right: (tb.0 + tb.2) as i32,
                            bottom: (tb.1 + tb.3) as i32,
                        },
                        opacity: text_opacity,
                    });
                    // Where this text holds the read-only selection, for its
                    // touch handles (over its glyphs) and the edit menu.
                    if let Some(sel) = backend.text_selection.as_ref() {
                        if let Some(range) = sel.range_in(node) {
                            let range = crate::text_select::clamp_to_chars(entry.buffer.text(), range);
                            let (first, last) = sel.holds_ends(node);
                            let caret = |i: usize| {
                                let c = entry.buffer.caret_at(i);
                                [text_x + c.x, text_y + c.top, c.height]
                            };
                            record_selection(
                                backend,
                                skin,
                                entry.buffer.selection_rects(range.clone()).into_iter().map(|[rx, ry, rw, rh]| (text_x + rx, text_y + ry, rw, rh)),
                                first.then(|| caret(range.start)),
                                last.then(|| caret(range.end)),
                                tb,
                                rects,
                            );
                        }
                    }
                }
            }
            NodeKind::Toggle { value, .. } => {
                let rest = if *value { 1.0 } else { 0.0 };
                let t = backend.animator.sample(
                    TweenKey::new(data.layout, AnimProperty::ToggleThumb),
                    rest,
                    now,
                );
                // Author-set `background` styles the ON-state
                // track tint. The current sample picks up any
                // animated background tween too, so theme
                // crossfades on the accent color still work.
                let tint = r.background.map(|bg_rest| {
                    backend.animator.sample_color(
                        TweenKey::new(data.layout, AnimProperty::BackgroundColor),
                        bg_rest,
                        now,
                    )
                });
                skin.paint_toggle(x, y, w, h, t, tint, rects);
            }
            NodeKind::Slider {
                value, min, max, ..
            } => {
                let tint = r.background.map(|bg_rest| {
                    backend.animator.sample_color(
                        TweenKey::new(data.layout, AnimProperty::BackgroundColor),
                        bg_rest,
                        now,
                    )
                });
                skin.paint_slider(x, y, w, h, *value, *min, *max, tint, rects);
            }
            NodeKind::ActivityIndicator { color, .. } => {
                // The tint (`runtime_shared::glyph_tint`): the `color` prop,
                // else the spinner's own style's `color` (already resolved
                // into `r.color`), else the skin's own. `r.color` defaults to
                // black, so it counts only when the style sets one.
                let own = data.style.as_ref().filter(|s| s.color.is_some()).map(|_| r.color);
                skin.paint_activity_indicator(x, y, w, h, spinner_phase, color.or(own), rects);
            }
            NodeKind::TextInput { value, edit, placeholder_color, .. }
            | NodeKind::TextArea { value, edit, placeholder_color, .. } => {
                let is_focused = focused_input_layout == Some(data.layout);
                let is_placeholder = value.is_empty();
                let multiline = matches!(data.kind, NodeKind::TextArea { .. });
                let secure = matches!(data.kind, NodeKind::TextInput { secure: true, .. });
                if let Some(entry) = text_store.buffers.get(&data.layout) {
                    let line_w = entry
                        .buffer
                        .layout_runs()
                        .next()
                        .map(|r| r.line_w)
                        .unwrap_or(0.0);
                    // An input moves its one line by an offset. A text area's
                    // buffer already places each of its lines
                    // (`TextStore::sync_text_area_widths`).
                    let content = text_field_room(&backend.layout, data.layout, skin.draws_widget_frames());
                    let content = (x + content.0, y + content.1, content.2, content.3);
                    let (caret, selection) =
                        crate::text_field::caret_and_selection(&entry.buffer, value, edit, secure);
                    let text_offset_x = if multiline {
                        0.0
                    } else {
                        let align = crate::widgets::text_input_text_offset(r.text_align, content.2, line_w);
                        align - input_scroll(edit, is_focused, align + caret[0], line_w, content.2)
                    };
                    // A text area held at its max height scrolls its lines.
                    let lines_h = crate::text_field::lines_height(&entry.buffer);
                    let text_offset_y = if multiline {
                        -area_scroll(edit, is_focused, value.len(), caret, lines_h, content.3)
                    } else {
                        0.0
                    };
                    // The caret hides while a selection shows, as on a Mac
                    // and in a browser's field.
                    let draw_caret = is_focused && caret_visible && !edit.has_selection();
                    let field_bg = r.background.map(|bg_rest| {
                        backend.animator.sample_color(
                            TweenKey::new(data.layout, AnimProperty::BackgroundColor),
                            bg_rest,
                            now,
                        )
                    });
                    let staged = texts.len();
                    skin.paint_text_field(
                        &crate::painter::TextFieldPaint {
                            frame: (x, y, w, h),
                            content,
                            multiline,
                            is_focused,
                            draw_caret,
                            is_placeholder,
                            buffer: &entry.buffer,
                            text_offset_x,
                            text_offset_y,
                            caret,
                            selection: if is_focused { selection.clone() } else { Vec::new() },
                            selection_color: skin.text_selection_color(),
                            text_color: r.color,
                            placeholder_color: *placeholder_color,
                            field_bg,
                        },
                        rects,
                        texts,
                    );
                    // Where the skin drew the text is what a press on the
                    // field measures from (`WgpuBackend::field_index_at`).
                    edit.drawn_origin.set(texts.get(staged).map(|t| (t.x, t.y)));
                    // Every staged text needs its barrier: the draw plan
                    // pairs `texts[i]` with `text_barriers[i]`, so one
                    // missing drops the frame's last text and draws each
                    // text after it with the wrong shapes beneath. What
                    // the skin drew for the field goes beneath its text.
                    text_barriers.extend(std::iter::repeat_n(rects.len(), texts.len() - staged));
                    // An input method's open composition draws underlined
                    // in the text color, after the barrier so it lies over
                    // the text, kept inside the field's content box.
                    if is_focused {
                        if let (Some(range), Some(t)) = (edit.composition_range(value), texts.get(staged)) {
                            let (tx, ty) = (t.x, t.y);
                            for [rx, ry, rw, rh] in entry.buffer.selection_rects(range) {
                                let left = (tx + rx).max(content.0);
                                let right = (tx + rx + rw).min(content.0 + content.2);
                                if right > left {
                                    rects.push(crate::widgets::rect_inst(
                                        left,
                                        ty + ry + rh - COMPOSITION_UNDERLINE_PX,
                                        right - left,
                                        COMPOSITION_UNDERLINE_PX,
                                        r.color,
                                        [0.0; 4],
                                        [0.0; 4],
                                        0.0,
                                    ));
                                }
                            }
                        }
                    }
                    // A text area whose lines overflow it shows the overlay
                    // scrollbar a scroll view does, over its text.
                    if multiline {
                        push_scrollbar_thumbs(
                            rects,
                            text_area_thumb((x, y, w, h), content.3, lines_h, -text_offset_y),
                            backend.scrollbar_thumb,
                        );
                    }
                    // The focused field's selection (or caret), for its
                    // touch handles and the edit menu.
                    if let (true, Some(t)) = (is_focused, texts.get(staged)) {
                        let (tx, ty) = (t.x, t.y);
                        let room = intersect_rect(content, clip);
                        if edit.has_selection() && !value.is_empty() {
                            let [start, end] = crate::text_field::selection_end_carets(&entry.buffer, value, edit, secure);
                            let at = |c: [f32; 3]| [tx + c[0], ty + c[1], c[2]];
                            record_selection(
                                backend,
                                skin,
                                selection.iter().map(|[rx, ry, rw, rh]| (tx + rx, ty + ry, *rw, *rh)),
                                Some(at(start)),
                                Some(at(end)),
                                room,
                                rects,
                            );
                        } else {
                            let mut drawn = backend.drawn_selection.get();
                            drawn.include((tx + caret[0], ty + caret[1], 0.0, caret[2]));
                            backend.drawn_selection.set(drawn);
                        }
                    }
                }
            }
            NodeKind::Image { src, alt, load } => {
                // The walk only *records* image draws — the
                // texture upload happens before the render pass
                // (see `Renderer::render`, pre-pass), which joins
                // each request with its bind group.
                image_requests.push(ImageRequest {
                    src: src.clone(),
                    alt: alt.clone(),
                    state: match &load.outcome {
                        Some(crate::image_load::ImageOutcome::Loaded(img)) => {
                            ImageDrawState::Loaded(img.clone())
                        }
                        Some(crate::image_load::ImageOutcome::Failed) => ImageDrawState::Failed,
                        None => ImageDrawState::Pending,
                    },
                    rect: (x, y, w, h),
                    opacity: node_opacity,
                    fit: r.object_fit,
                    position: r.object_position,
                    clip: ([clip.0, clip.1, clip.2, clip.3], clip_radii),
                    rotation: 0.0,
                    slot: crate::draw_plan::PaintSlot {
                        rects: rects.len(),
                        texts: texts.len(),
                        pictures: image_requests.len() + graphics_requests.len(),
                    },
                });
            }
            NodeKind::NativeView { .. } => {
                // Paints nothing: the platform view sits over the
                // surface. Record where it landed, and how much this
                // pass had staged by then (what is staged after it
                // paints over it), for placement after the frame; a
                // transparent one is not shown.
                if node_opacity > 0.0 {
                    let marks = crate::native_views::Marks {
                        rects: rects.len(),
                        images: image_requests.len(),
                        graphics: graphics_requests.len(),
                    };
                    backend.native_views.borrow_mut().sight(data.layout, (x, y, w, h), clip, marks);
                }
            }
            NodeKind::Graphics { .. } => {
                // Same shape as Image: just record. The
                // renderer's pre-pass ensures the offscreen
                // texture, invokes the user's drawer to encode
                // their commands into it, and the main pass
                // composites the resulting texture via the
                // image pipeline.
                let slot = crate::draw_plan::PaintSlot {
                    rects: rects.len(),
                    texts: texts.len(),
                    pictures: image_requests.len() + graphics_requests.len(),
                };
                graphics_requests.push(GraphicsRequest {
                    node: node.clone(),
                    rect: (x, y, w, h),
                    opacity: node_opacity,
                    clip: ([clip.0, clip.1, clip.2, clip.3], clip_radii),
                    rotation: 0.0,
                    slot,
                });
            }
            NodeKind::Icon {
                paths,
                view_box,
                color,
                stroke_progress,
                filled,
            } => {
                let mut tint = color.unwrap_or(r.color);
                tint[3] *= node_opacity;
                // Sample the animator first — `animate_icon_stroke`
                // drives the IconStroke property; falls back to the
                // node's stored progress if no tween is in flight.
                let progress = backend.animator.sample(
                    TweenKey::new(data.layout, AnimProperty::IconStroke),
                    stroke_progress.get(),
                    now,
                );
                paint_icon(x, y, w, h, paths, *view_box, tint, progress, *filled, rects);
            }
            NodeKind::Link { .. } => {
                // Hit-region is wired via Pressable-style press
                // detection in the host; the visible chrome is
                // whatever the user's children render. The Link
                // itself paints nothing extra here.
            }
            // Overlay/AnchoredOverlay are intentionally not
            // matched here — they're handled by the early
            // return above so the in-flow clip-cull doesn't
            // drop them when their flow position scrolls
            // off-screen.
            NodeKind::TabNavigator {
                active_tab,
                tab_count,
                bar_style,
                ..
            } => {
                // Paint the tab bar strip; the screens stack
                // through the child walk below. `bar_style` —
                // if the app set one via `.tab_bar_style(...)` —
                // overrides the default neutral gray.
                let bar_bg = bar_style
                    .borrow()
                    .as_ref()
                    .and_then(|s| s.background.as_ref())
                    .map(|t| crate::style_convert::parse_color(&t.resolve()));
                paint_tab_bar(x, y, w, h, active_tab.get(), tab_count.get(), bar_bg, rects);
            }
            NodeKind::DrawerNavigator { is_open, .. } => {
                // Body screens paint through the child walk
                // below; the sidebar (separately retained) is
                // walked in the deferred top-z pass so it
                // composites above the body. The drawer itself
                // paints nothing here.
                let _ = is_open;
            }
            NodeKind::Unsupported { label } => {
                paint_unsupported(x, y, w, h, label, rects);
            }
            _ => {}
        }
    }

    // Whether this node owns a navigator header to paint *after*
    // the children walk. Must be after, not in the per-kind paint
    // block: the renderer has no shader-side scissor (clip-culling
    // is whole-rect, not per-fragment), so scrolled-up content that
    // overlaps the header strip would paint *over* the header icons
    // unless the header rects are appended last. No header chrome is
    // painted on this backend today (see `paint_screen_header`), so
    // the flag is always false.
    let paint_header_after_children = false;

    // Determine child origin + clip. A ScrollView shifts children
    // by `-offset`. A ScrollView or an `overflow: hidden` node clips
    // its children to its padding box, rounded by its inner corner
    // radii, as CSS does; the clip narrows the inherited one.
    let (child_origin_x, child_origin_y) = match &data.kind {
        NodeKind::ScrollView {
            offset_x, offset_y, ..
        } => (x - *offset_x, y - *offset_y),
        _ => (x, y),
    };
    let clips_children =
        matches!(data.kind, NodeKind::ScrollView { .. }) || data.render.overflow_hidden;
    let (child_clip, child_clip_radii) = if clips_children {
        let (pad_box, pad_radii) =
            padding_box_clip((x, y, w, h), data.render.border_width, data.render.corner_radius);
        narrow_clip((clip, clip_radii), pad_box, pad_radii)
    } else {
        (clip, clip_radii)
    };

    // Determine the enclosing scroll context to pass down to
    // children. A ScrollView resets the context to itself (every
    // descendant up to a nested ScrollView pins against THIS
    // scroll, not the grandparent's); other kinds pass through
    // the inherited context. Sticky descendants of a non-scrolled
    // subtree carry `None` here, which is what makes
    // sticky-in-non-scrolling-parent fall back to relative.
    let child_enclosing_scroll = match &data.kind {
        NodeKind::ScrollView { offset_x, offset_y, .. } => {
            Some(crate::sticky::EnclosingScroll {
                scroll_layout: data.layout,
                scroll_offset: (*offset_x, *offset_y),
                // Layout-frame extent = the scrollport trailing-edge
                // pins measure against (layout space, like the offset).
                scroll_extent: (frame.width, frame.height),
            })
        }
        _ => enclosing_scroll,
    };

    // Capture scrollview offsets for the post-children scrollbar
    // overlay, computed before the borrow is released.
    let scrollbar_state: Option<(runtime_shared::ScrollAxis, f32, f32)> = match &data.kind {
        NodeKind::ScrollView {
            axis,
            offset_x,
            offset_y,
            ..
        } => Some((*axis, *offset_x, *offset_y)),
        _ => None,
    };

    let children: Vec<WgpuNode> = data.children.clone();
    // Navigator-style child filtering: stack navigators only
    // paint the topmost (last) screen; tab navigators only
    // paint the active tab; drawer navigators paint the body
    // (everything except the sidebar — that's mounted via a
    // separate slot and painted in the post-walk overlay pass).
    //
    // Each entry pairs a child with an x-translate (in px from
    // the natural child origin). The translate is non-zero only
    // for stack-navigator screens during a push/pop slide — see
    // `nav_transition_frame` below.
    let kind_ref = &data.kind;
    // Optional defer for the top screen of a stack navigator
    // mid-transition. Filled below in the Navigator branch and
    // drained at the end of `walk` (after the children loop) so
    // the inline walk only paints the under-screen.
    let mut pending_nav_top: Option<DeferredNavTop> = None;
    // (frame_x_translate, frame_y_translate) per visible child.
    // Filled per match arm; the loop below converts each into
    // an origin offset before recursing.
    let (mut visible_children, nav_in_transition): (Vec<(WgpuNode, ScreenXform)>, bool) =
        match kind_ref {
            NodeKind::Navigator {
                transition,
                transition_anim,
                ..
            } => {
                let frame = nav_transition_frame(transition, transition_anim, w, h, now);
                if let Some(frame) = frame {
                    // Painting both screens in one submit would let
                    // the under-screen's text bleed through the top
                    // screen's background (a submit draws all its text
                    // after its rects unless we split). Walk
                    // the under-screen inline with its sampled
                    // transform and defer the top screen to the
                    // dedicated nav-slide pass.
                    let len = children.len();
                    let mut out = Vec::with_capacity(1);
                    if len >= 2 {
                        out.push((children[len - 2].clone(), frame.under));
                    }
                    if let Some(last) = children.last() {
                        pending_nav_top = Some(DeferredNavTop {
                            node: last.clone(),
                            origin_x: x + frame.top.translate_x,
                            origin_y: y + frame.top.translate_y,
                            clip: intersect_rect((x, y, w, h), child_clip),
                        });
                    }
                    (out, true)
                } else {
                    (
                        children
                            .last()
                            .cloned()
                            .map(|c| vec![(c, ScreenXform::default())])
                            .unwrap_or_default(),
                        false,
                    )
                }
            }
            NodeKind::TabNavigator { active_tab, .. } => {
                let idx = active_tab.get().min(children.len().saturating_sub(1));
                (
                    children
                        .get(idx)
                        .cloned()
                        .map(|c| vec![(c, ScreenXform::default())])
                        .unwrap_or_default(),
                    false,
                )
            }
            // DrawerNavigator: paint only the active body screen
            // in the normal walk. The sidebar (held in its own
            // `sidebar` slot, but appended into the children Vec
            // too for Taffy parenting) gets hoisted to the
            // deferred drawer-overlay pass so it composites above
            // the body with the slide transform.
            NodeKind::DrawerNavigator {
                sidebar,
                active_screen,
                ..
            } => {
                let sidebar_node = sidebar.borrow().clone();
                let body: Vec<WgpuNode> = children
                    .iter()
                    .filter(|c| !sidebar_node.as_ref().is_some_and(|s| Rc::ptr_eq(s, c)))
                    .cloned()
                    .collect();
                let idx = active_screen.get().min(body.len().saturating_sub(1));
                (
                    body.get(idx)
                        .cloned()
                        .map(|c| vec![(c, ScreenXform::default())])
                        .unwrap_or_default(),
                    false,
                )
            }
            // Portal never reaches this match — the early-return at
            // the top of `walk` deferred it before any clip /
            // children logic ran. Listed for exhaustiveness so a
            // future variant can't fall into the default arm and
            // accidentally walk portal children inline.
            NodeKind::Portal { .. } => (Vec::new(), false),
            _ => (
                children
                    .iter()
                    .map(|c| (c.clone(), ScreenXform::default()))
                    .collect(),
                false,
            ),
        };
    // Sibling paint order: ascending effective z (static `z_index` /
    // sticky's implicit `1` / an animated `ZIndex` override — see
    // `NodeData::effective_z`), ties in document order. A pinned
    // sticky element (frozen table column, pinned header) must draw
    // over the content that slides beneath it, which its implicit z
    // gives it. The host's hit-walks use the same order reversed, so
    // the sibling painted on top takes the pointer.
    crate::node::sort_into_paint_order(&mut visible_children, |c| &c.0);

    // While a navigator transition is in flight, narrow the
    // children's clip to the navigator's own rect so neither
    // the under-screen's parallax slide nor the top screen's
    // entry/exit slide paints outside the navigator's bounds.
    let (child_clip, child_clip_radii) = if nav_in_transition {
        narrow_clip((child_clip, child_clip_radii), (x, y, w, h), [0.0; 4])
    } else {
        (child_clip, child_clip_radii)
    };
    // Drawer: queue the sidebar + scrim for the post-walk
    // overlay pass whenever the drawer is at least partly open
    // (fully open at rest, or animating in either direction).
    // `is_open` reflects the *target* state set by the
    // dispatcher; the renderer interpolates `progress` between
    // 0 and 1 based on `anim_started_at`.
    if let NodeKind::DrawerNavigator {
        is_open,
        sidebar,
        anim_started_at,
        ..
    } = kind_ref
    {
        if let Some(s) = sidebar.borrow().as_ref().cloned() {
            let target = if is_open.get() { 1.0 } else { 0.0 };
            let (progress, anim_alive) = sample_drawer_progress(anim_started_at.get(), target, now);
            // Clear the anim cell once the slide settles so the
            // host's tick doesn't keep redrawing forever.
            if !anim_alive && anim_started_at.get().is_some() {
                anim_started_at.set(None);
            }
            if progress > 0.0 {
                deferred_drawers.push(DeferredDrawer {
                    sidebar: s,
                    nav_rect: (x, y, w, h),
                    progress,
                    anim_alive,
                    navigator: node.clone(),
                });
            }
        }
    }
    drop(data);
    let children_rects_from = rects.len();
    for (child, xform) in &visible_children {
        walk(
            backend,
            text_store,
            skin,
            focused_input_layout,
            caret_visible,
            spinner_phase,
            now,
            child_clip,
            child_clip_radii,
            child,
            child_origin_x + xform.translate_x,
            child_origin_y + xform.translate_y,
            child_acc_scale_x,
            child_acc_scale_y,
            child_acc_opacity,
            child_enclosing_scroll,
            rects,
            texts,
            text_barriers,
            deferred_overlays,
            deferred_nav_tops,
            deferred_drawers,
            image_requests,
            graphics_requests,
            header_hits,
        );
    }
    if let Some(top) = pending_nav_top {
        deferred_nav_tops.push(top);
    }
    // Hand the clip to the rects the children staged. A deeper clip
    // was stamped first and is already the narrower one, so only the
    // unclipped rects take this node's.
    if (child_clip, child_clip_radii) != (clip, clip_radii) {
        for inst in &mut rects[children_rects_from..] {
            if !inst.is_clipped() {
                inst.clip_rect = [child_clip.0, child_clip.1, child_clip.2, child_clip.3];
                inst.clip_radii = child_clip_radii;
            }
        }
    }

    // Scrollbar overlay. Drawn after children so it sits on top
    // of the content. iOS-style overlay scrollbar: thin gray
    // translucent thumb pinned to the trailing edge of the
    // scrollview, one per scrolling axis (`Both` gets a vertical
    // and a horizontal thumb). Only painted when the content
    // overflows on that axis.
    if let Some((axis, off_x, off_y)) = scrollbar_state {
        paint_scrollbars(backend, node, x, y, w, h, axis, off_x, off_y, rects);
    }

    // Navigator header — painted *last* (see the note where
    // `paint_header_after_children` is decided above) so it
    // composites over any scrolled content that bleeds past the
    // screen's top edge.
    if paint_header_after_children {
        let data = node.borrow();
        paint_screen_header(skin, &data, x, y, w, rects, texts, text_store, header_hits);
    }

    if turn != 0.0 {
        rotate_staged(
            turn,
            pivot,
            &mut rects[staged_from.0..],
            &mut image_requests[staged_from.1..],
            &mut graphics_requests[staged_from.2..],
        );
        turn_texts(turn, pivot, clip, &texts[staged_from.3..], &mut backend.text_turns.borrow_mut());
    }
}

/// File the turn of each text a rotated node and its subtree staged:
/// `turn` radians clockwise around `pivot`, composed after any turn an
/// inner rotated node gave it (see [`TextTurn`]). The glyph pass turns
/// each glyph quad by it and clips it, after the turn, to `clip`: the
/// clip in force outside this node. A text's own bounds were taken
/// upright, so a turned text is not trimmed to them.
fn turn_texts(
    turn: f32,
    pivot: (f32, f32),
    clip: (f32, f32, f32, f32),
    texts: &[StagedText<'_>],
    turns: &mut TextTurns,
) {
    for text in texts {
        let entry = turns.entry(turn_key(text.buffer)).or_insert(TextTurn::NONE);
        *entry = entry.then_around(turn, pivot, clip);
    }
}

/// Turn what a rotated node and its subtree staged by `turn` radians
/// clockwise around `pivot` (the node's centre), as a CSS `rotate` turns
/// the element's whole painting: each rect, stroke segment, image and
/// graphics quad has its centre carried round the pivot and its own
/// rotation increased by `turn`, which is exact for a rigid rotation. A
/// rotated node inside another is turned first by its own pass, then
/// carried by its ancestor's, so the turns compose.
///
/// Text is turned by [`turn_texts`]. Clips stay axis-aligned in screen
/// space: one inherited from outside the rotated node is right as it is;
/// one an `overflow: hidden` view inside it sets is not turned with it.
fn rotate_staged(
    turn: f32,
    pivot: (f32, f32),
    rects: &mut [RectInstance],
    images: &mut [ImageRequest],
    graphics: &mut [GraphicsRequest],
) {
    let (sin, cos) = turn.sin_cos();
    let carry = |x: f32, y: f32| -> (f32, f32) {
        let (dx, dy) = (x - pivot.0, y - pivot.1);
        (pivot.0 + dx * cos - dy * sin, pivot.1 + dx * sin + dy * cos)
    };
    let carry_box = |[x, y, w, h]: [f32; 4]| -> [f32; 4] {
        let (cx, cy) = carry(x + w * 0.5, y + h * 0.5);
        [cx - w * 0.5, cy - h * 0.5, w, h]
    };
    for inst in rects.iter_mut() {
        inst.rect = carry_box(inst.rect);
        inst.rotation += turn;
        if inst.gradient_kind == STROKE_SEGMENT {
            // The segment's window of path vertices rides in these
            // fields as screen points, two per field (`stroke_polyline`).
            for pair in [
                &mut inst.border_color,
                &mut inst.gradient_params,
                &mut inst.gradient_offsets,
                &mut inst.gradient_stop0,
                &mut inst.gradient_stop1,
                &mut inst.gradient_stop2,
                &mut inst.gradient_stop3,
                &mut inst.gradient_stop4,
            ] {
                let (ax, ay) = carry(pair[0], pair[1]);
                let (bx, by) = carry(pair[2], pair[3]);
                *pair = [ax, ay, bx, by];
            }
        }
    }
    for req in images.iter_mut() {
        let [x, y, w, h] = carry_box([req.rect.0, req.rect.1, req.rect.2, req.rect.3]);
        req.rect = (x, y, w, h);
        req.rotation += turn;
    }
    for req in graphics.iter_mut() {
        let [x, y, w, h] = carry_box([req.rect.0, req.rect.1, req.rect.2, req.rect.3]);
        req.rect = (x, y, w, h);
        req.rotation += turn;
    }
}

/// The overlay scrollbar thumbs of a scroll view, as
/// `[x, y, w, h]` rects: a vertical thumb on the trailing edge when
/// `axis` scrolls Y and the content is taller than the frame, a
/// horizontal one on the bottom edge when it scrolls X and the
/// content is wider. Each thumb's length is the visible fraction of
/// its axis (floored at [`SCROLLBAR_MIN_THUMB`]) and its position
/// tracks that axis's offset.
pub(crate) fn scrollbar_thumbs(
    axis: runtime_shared::ScrollAxis,
    (x, y, w, h): (f32, f32, f32, f32),
    (content_w, content_h): (f32, f32),
    (offset_x, offset_y): (f32, f32),
) -> Vec<[f32; 4]> {
    // (viewport, content, offset) → (thumb length, thumb travel offset).
    let thumb = |viewport: f32, content: f32, offset: f32| -> Option<(f32, f32)> {
        if content <= viewport {
            return None;
        }
        let max_offset = content - viewport;
        let len = (viewport * (viewport / content)).max(SCROLLBAR_MIN_THUMB);
        let travel = (viewport - len).max(0.0);
        let t = (offset / max_offset).clamp(0.0, 1.0);
        Some((len, travel * t))
    };
    let mut out = Vec::with_capacity(2);
    if axis.scrolls_y() {
        if let Some((len, at)) = thumb(h, content_h, offset_y) {
            out.push([x + w - SCROLLBAR_WIDTH - SCROLLBAR_INSET, y + at, SCROLLBAR_WIDTH, len]);
        }
    }
    if axis.scrolls_x() {
        if let Some((len, at)) = thumb(w, content_w, offset_x) {
            out.push([x + at, y + h - SCROLLBAR_WIDTH - SCROLLBAR_INSET, len, SCROLLBAR_WIDTH]);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn paint_scrollbars(
    backend: &WgpuBackend,
    node: &WgpuNode,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    axis: runtime_shared::ScrollAxis,
    offset_x: f32,
    offset_y: f32,
    rects: &mut Vec<RectInstance>,
) {
    let content = scrollview_content_extent(backend, node);
    push_scrollbar_thumbs(
        rects,
        scrollbar_thumbs(axis, (x, y, w, h), content, (offset_x, offset_y)),
        backend.scrollbar_thumb,
    );
}

/// The overlay scrollbar thumb of a text area whose lines overflow it:
/// [`scrollbar_thumbs`] along the field's `frame`, as a `<textarea>`
/// draws its bar along its padding box. `room` is the content box's
/// height, `lines_h` the lines' and `scroll` how far they are scrolled,
/// so the thumb ends at the bottom exactly when the last line does.
fn text_area_thumb(frame: (f32, f32, f32, f32), room: f32, lines_h: f32, scroll: f32) -> Vec<[f32; 4]> {
    let overflow = crate::text_field::text_area_overflow(lines_h, room);
    if overflow == 0.0 {
        return Vec::new();
    }
    // The track's content: the frame plus what is out of view, so the
    // thumb's range is the scroll's.
    scrollbar_thumbs(runtime_shared::ScrollAxis::Vertical, frame, (frame.2, frame.3 + overflow), (0.0, scroll))
}

/// Push overlay scrollbar thumbs (`[x, y, w, h]`) as rects.
/// The overlay scrollbar thumb before a theme sets one: translucent
/// black, sRGB.
pub(crate) const DEFAULT_SCROLLBAR_THUMB: [f32; 4] = [0.0, 0.0, 0.0, 0.35];

/// Stage overlay scrollbar thumbs in `theme_thumb`, the theme's thumb
/// color (`AppEnvOps::set_scrollbar_theme`, resolved), or
/// [`DEFAULT_SCROLLBAR_THUMB`] before any. The default barely shows on a
/// dark theme, which is why the theme's is honoured. Overlay scrollbars
/// draw no track, so the theme's track color has nothing to paint, as on
/// the native overlay scrollbars.
fn push_scrollbar_thumbs(rects: &mut Vec<RectInstance>, thumbs: Vec<[f32; 4]>, theme_thumb: Option<[f32; 4]>) {
    let thumb = theme_thumb.unwrap_or(srgb_rgba_to_linear(DEFAULT_SCROLLBAR_THUMB));
    let radius = SCROLLBAR_WIDTH * 0.5;

    for rect in thumbs {
        rects.push(RectInstance {
            rect,
            bg: thumb,
            corner_radius: [radius; 4],
            border_color: [0.0; 4],
            border_width: 0.0,
            rotation: 0.0,
            shadow_blur: 0.0,
            ..no_gradient_fields()
        });
    }
}

use crate::nav_anim::ScreenXform;

/// A stack-navigator's top screen, queued for the dedicated
/// nav-slide render pass that runs between the main pass and
/// the overlay pass. Held aside so the slide's rects+text
/// composite cleanly on top of the under-screen (which painted
/// in the main pass) instead of interleaving in a single submit
/// — without this split, text writes from the under-screen
/// would visibly bleed through the top screen's background.
pub(crate) struct DeferredNavTop {
    pub node: WgpuNode,
    pub origin_x: f32,
    pub origin_y: f32,
    pub clip: (f32, f32, f32, f32),
}

/// An open (or animating) drawer navigator's sidebar + scrim,
/// queued for the overlay render pass. The scrim is a
/// translucent full-rect fill behind the sliding sidebar;
/// `progress` drives both the scrim alpha and the sidebar's
/// horizontal slide. `nav_rect` is the navigator's own box so
/// the scrim doesn't paint outside the navigator (nested
/// navigators), and `sidebar` is the WgpuNode to recursively
/// walk for the panel's content.
pub(crate) struct DeferredDrawer {
    pub sidebar: WgpuNode,
    pub nav_rect: (f32, f32, f32, f32),
    /// 0.0 = closed (offscreen left, scrim fully transparent),
    /// 1.0 = fully open (sidebar at left edge, scrim at max).
    pub progress: f32,
    /// `true` when an animation is still in flight — the host's
    /// tick uses this to keep redrawing. Once a transition
    /// finishes, the renderer clears the `anim_started_at` cell
    /// on the source node.
    #[allow(dead_code)] // see HeaderHitAction: nav chrome is seam-parked
    pub anim_alive: bool,
    /// Strong handle so the host's pointer dispatch can find
    /// the navigator a scrim tap belongs to.
    pub navigator: WgpuNode,
}

/// Paint a navigator-screen's header strip via the active
/// skin. Currently a no-op: no navigator handler on this backend
/// supplies per-screen header options. The intended contract:
/// resolve the per-screen options and the owning navigator's
/// chrome styles into a [`crate::painter::NavigatorHeaderChrome`]
/// bundle, call the skin's paint method, and translate each
/// emitted [`crate::painter::NavigatorHeaderHit`] into a
/// [`crate::host::HeaderHit`] tagged with the owning nav so
/// pointer dispatch routes back-button taps to the right stack.
///
/// `data` is the screen node's borrowed `NodeData`; `x` and `y`
/// are the screen's *content* origin (Taffy-laid below the
/// header inset). The header strip sits at `(x, y -
/// NAV_HEADER_HEIGHT, w, NAV_HEADER_HEIGHT)`.
#[allow(clippy::too_many_arguments, unused_variables)]
fn paint_screen_header<'a, 'b>(
    skin: &dyn crate::painter::Painter,
    data: &'b crate::node::NodeData,
    x: f32,
    y: f32,
    w: f32,
    rects: &mut Vec<RectInstance>,
    texts: &mut Vec<StagedText<'a>>,
    text_store: &'a TextStore,
    header_hits: &mut Vec<crate::host::HeaderHit>,
) {
}

/// Sample the drawer's `scrim_style.background` for its scrim
/// color. `None` means the renderer should fall back to the
/// default 32%-black Material guideline value. The full
/// `StyleRules` is stored on the navigator node but only
/// `background` is read here — other fields aren't meaningful
/// for the scrim's purpose.
fn scrim_color_from_navigator(navigator: &WgpuNode) -> Option<[f32; 4]> {
    if let NodeKind::DrawerNavigator { scrim_style, .. } = &navigator.borrow().kind {
        return scrim_style
            .borrow()
            .as_ref()
            .and_then(|s| s.background.as_ref())
            .map(|t| crate::style_convert::parse_color(&t.resolve()));
    }
    None
}

/// Paint a deferred drawer into the overlay batch: scrim
/// behind, sidebar in front. The sidebar's content walks
/// through the regular `walk` recursion with a slide-offset
/// applied to its origin, so the panel's own children (text,
/// buttons, theme bg) all paint correctly.
///
/// Scrim is a single rect across the navigator's box with alpha
/// proportional to slide progress. A
/// [`crate::host::HeaderHit`] is registered over the visible
/// portion of the body (the area NOT covered by the sidebar)
/// so a tap there fires `CloseDrawer` — matches Material /
/// iOS convention where tapping outside the panel dismisses
/// it.
#[allow(clippy::too_many_arguments)]
fn paint_drawer_overlay<'a>(
    backend: &WgpuBackend,
    text_store: &'a TextStore,
    skin: &dyn crate::painter::Painter,
    focused_input_layout: Option<LayoutNode>,
    caret_visible: bool,
    spinner_phase: f32,
    now: Instant,
    drawer: &DeferredDrawer,
    rects: &mut Vec<RectInstance>,
    texts: &mut Vec<StagedText<'a>>,
    image_requests: &mut Vec<ImageRequest>,
    graphics_requests: &mut Vec<GraphicsRequest>,
    scrim_hits: &mut Vec<crate::host::HeaderHit>,
) {
    let (nx, ny, nw, nh) = drawer.nav_rect;
    let sidebar_frame = backend.layout.frame_of(drawer.sidebar.borrow().layout);
    let sidebar_w = sidebar_frame.width;
    // Sidebar slides from the left edge: progress=0 → x = -w
    // (off-screen left), progress=1 → x = 0.
    let slide_x = -sidebar_w * (1.0 - drawer.progress);

    // Scrim rect — full navigator box, alpha scaled by progress.
    // Color comes from the navigator's `scrim_style.background`
    // when the app set one via `.scrim_style(...)`; otherwise
    // the default 32%-black Material guideline value.
    let scrim_rgba = scrim_color_from_navigator(&drawer.navigator).unwrap_or([
        0.0,
        0.0,
        0.0,
        crate::node::DRAWER_SCRIM_MAX_ALPHA,
    ]);
    let scrim_alpha = drawer.progress * scrim_rgba[3];
    if scrim_alpha > 0.001 {
        rects.push(crate::widgets::rect_inst(
            nx,
            ny,
            nw,
            nh,
            [scrim_rgba[0], scrim_rgba[1], scrim_rgba[2], scrim_alpha],
            [0.0; 4],
            [0.0; 4],
            0.0,
        ));
    }

    // Tap-outside-to-close: register the area to the *right* of
    // the sidebar (the visible body strip) as a scrim hit. We
    // reuse the existing header-hit dispatch path with a
    // synthetic `CloseDrawer` action that the host dispatches
    // through this navigator's control on press.
    let visible_x = nx + slide_x + sidebar_w;
    let visible_w = (nx + nw - visible_x).max(0.0);
    if visible_w > 0.0 && drawer.progress > 0.0 {
        scrim_hits.push(crate::host::HeaderHit {
            rect: (visible_x, ny, visible_w, nh),
            navigator: Rc::downgrade(&drawer.navigator),
            action: crate::host::HeaderHitAction::CloseDrawer,
        });
    }

    // Sidebar walk. Origin = navigator origin + slide offset;
    // clip = navigator's box so a sidebar wider than the
    // navigator stays inside. The drawer is conceptually the
    // top of the z-stack within its navigator, so it can host
    // its own deferred overlays / header hits but not nested
    // drawers — nested drawers would be a weird design choice
    // and go into a throwaway sink here.
    let mut sub_overlays = Vec::new();
    let mut sub_nav_tops = Vec::new();
    let mut sub_drawers = Vec::new();
    let mut sub_header_hits = Vec::new();
    // Drawer-pass barriers go to a local sink — the drawer pass
    // currently doesn't split rects around text; the walk
    // signature is shared with the main-pass case.
    let mut sub_text_barriers = Vec::new();
    walk(
        backend,
        text_store,
        skin,
        focused_input_layout,
        caret_visible,
        spinner_phase,
        now,
        (nx, ny, nw, nh),
        [0.0; 4],
        &drawer.sidebar,
        nx + slide_x,
        ny,
        1.0,
        1.0,
        1.0,
        // Drawer sidebar walks the sidebar subtree against the
        // navigator's rect; any sticky pinning inside lives
        // inside its own ScrollView descendants if it has them.
        None,
        rects,
        texts,
        &mut sub_text_barriers,
        &mut sub_overlays,
        &mut sub_nav_tops,
        &mut sub_drawers,
        image_requests,
        graphics_requests,
        &mut sub_header_hits,
    );
    // Sidebar header buttons (if any) join the outer hits.
    scrim_hits.extend(sub_header_hits);
    // Sub-overlays/sub-nav-tops/sub-drawers from inside the
    // sidebar are uncommon; surface a warning if dropped so
    // future authors notice.
    if !sub_overlays.is_empty() || !sub_nav_tops.is_empty() || !sub_drawers.is_empty() {
        // Quiet drop — a sidebar with a modal inside is rare;
        // if needed we can lift them into the outer queues.
    }
}

/// Compute the drawer's slide progress at `now`. `target` is
/// the dispatcher's most recent target (1.0 open, 0.0 closed).
/// Returns `(progress, anim_alive)`:
/// - `progress` is the eased visible amount in `[0, 1]`.
/// - `anim_alive` is `true` while the slide is still in
///   flight; the host's tick keeps redrawing on its strength.
///
/// With no `anim_started_at`, the drawer is at rest at `target`.
/// During a slide, progress eases from the *opposite* extreme
/// toward `target` over `DRAWER_ANIM_MS`. Ease-out cubic —
/// matches Material's emphasized-decelerate curve closely.
fn sample_drawer_progress(
    started: Option<crate::time::Instant>,
    target: f32,
    now: Instant,
) -> (f32, bool) {
    let Some(start) = started else {
        return (target, false);
    };
    let elapsed = now.saturating_duration_since(start).as_millis() as f32;
    let total = crate::node::DRAWER_ANIM_MS as f32;
    if elapsed >= total {
        return (target, false);
    }
    let t = (elapsed / total).clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - t).powi(3);
    let from = 1.0 - target; // opposite extreme
    let progress = from + (target - from) * eased;
    (progress, true)
}

/// Sample the navigator's transition animator for the current
/// frame. Returns `None` when no transition is in flight (the
/// nav is at rest); otherwise the under-screen and top-screen
/// transforms the renderer should apply.
fn nav_transition_frame(
    transition: &std::cell::RefCell<Option<crate::node::NavTransition>>,
    anim: &std::rc::Rc<dyn crate::nav_anim::ScreenTransition>,
    width: f32,
    height: f32,
    now: crate::time::Instant,
) -> Option<crate::nav_anim::TransitionFrame> {
    let t = transition.borrow();
    let nav = t.as_ref()?;
    let duration = anim.duration_ms().max(1) as f32;
    let elapsed = now.saturating_duration_since(nav.start).as_millis() as f32;
    let progress = (elapsed / duration).clamp(0.0, 1.0);
    let direction = match &nav.kind {
        crate::node::NavTransitionKind::Push => crate::nav_anim::TransitionDirection::Push,
        crate::node::NavTransitionKind::Pop { .. } => crate::nav_anim::TransitionDirection::Pop,
    };
    Some(anim.sample(direction, progress, width, height))
}

/// Intersect two axis-aligned rects, returning a possibly-zero
/// `(x, y, w, h)`. Used to narrow the active clip when descending
/// into a `ScrollView` and to clamp glyph `TextBounds`.
fn intersect_rect(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    let x = a.0.max(b.0);
    let y = a.1.max(b.1);
    let r = (a.0 + a.2).min(b.0 + b.2);
    let bot = (a.1 + a.3).min(b.1 + b.3);
    (x, y, (r - x).max(0.0), (bot - y).max(0.0))
}

/// The clip a node with `overflow: hidden` (or a scroll view) gives
/// its children: its padding box, with each corner radius reduced by
/// the thicker of the two borders meeting there (CSS's inner radius,
/// taken per corner rather than per axis).
fn padding_box_clip(
    rect: (f32, f32, f32, f32),
    border: [f32; 4],
    radii: [f32; 4],
) -> ((f32, f32, f32, f32), [f32; 4]) {
    let [bt, br, bb, bl] = border;
    let pad = (
        rect.0 + bl,
        rect.1 + bt,
        (rect.2 - bl - br).max(0.0),
        (rect.3 - bt - bb).max(0.0),
    );
    let [tl, tr, brr, blr] = radii;
    let inner = [
        (tl - bt.max(bl)).max(0.0),
        (tr - bt.max(br)).max(0.0),
        (brr - bb.max(br)).max(0.0),
        (blr - bb.max(bl)).max(0.0),
    ];
    (pad, inner)
}

/// Narrow `outer` (a rounded clip) by `rect` with its own corner
/// `radii`. One rounded rect stands for the intersection: each corner
/// keeps the radius of whichever clip's corner it is, the larger if
/// both. A corner that belongs to neither is square, which is exact
/// unless a rounded corner cuts across the other clip's edge.
fn narrow_clip(
    outer: ((f32, f32, f32, f32), [f32; 4]),
    rect: (f32, f32, f32, f32),
    radii: [f32; 4],
) -> ((f32, f32, f32, f32), [f32; 4]) {
    let (outer_rect, outer_radii) = outer;
    let out = intersect_rect(rect, outer_rect);
    let corners = |r: (f32, f32, f32, f32)| {
        [(r.0, r.1), (r.0 + r.2, r.1), (r.0 + r.2, r.1 + r.3), (r.0, r.1 + r.3)]
    };
    let same = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.5 && (a.1 - b.1).abs() < 0.5;
    let (c_out, c_rect, c_outer) = (corners(out), corners(rect), corners(outer_rect));
    let mut out_radii = [0.0f32; 4];
    for i in 0..4 {
        if same(c_out[i], c_rect[i]) {
            out_radii[i] = radii[i];
        }
        if same(c_out[i], c_outer[i]) {
            out_radii[i] = out_radii[i].max(outer_radii[i]);
        }
    }
    (out, out_radii)
}

/// Source-over alpha composite of `over` onto `under`, both in
/// straight-alpha sRGB. The skin's press overlay carries its
/// own alpha (already scaled by the press-progress `t`), so this
/// is the standard Porter–Duff "over" formula with no extra
/// premultiplication step. Per-channel; opacity from the
/// underlying author style still scales the final alpha
/// downstream of this composite.
fn composite_over(under: [f32; 4], over: [f32; 4]) -> [f32; 4] {
    let a = over[3] + under[3] * (1.0 - over[3]);
    if a <= f32::EPSILON {
        return [0.0; 4];
    }
    let blend = |c_under: f32, c_over: f32| -> f32 {
        (c_over * over[3] + c_under * under[3] * (1.0 - over[3])) / a
    };
    [
        blend(under[0], over[0]),
        blend(under[1], over[1]),
        blend(under[2], over[2]),
        a,
    ]
}

/// Pull the (width, height) of a text `Buffer`'s current
/// shaped layout. Iterates `layout_runs` rather than re-shaping
/// — the buffer was already shaped by the Taffy measure pass,
/// so this is a cheap read of cached state. Used to center
/// labels inside their parent's padded frame (Buttons today;
/// any future centered-text widget can call the same helper).
/// Where an icon button's parts draw.
struct ButtonIconRow {
    leading: Option<[f32; 2]>,
    /// The origin the label's buffer is drawn from.
    label: [f32; 2],
    trailing: Option<[f32; 2]>,
}

/// Lay out `leading · label · trailing` in the button's content box as web's
/// flex row does: items centred on the cross axis, placed along the main axis
/// by the button's `justify_content` (centred without one, as the web
/// `<button>` reset is). `entry`'s buffer is already shaped to the room the
/// icons leave.
fn button_icon_row(
    content: (f32, f32, f32, f32),
    justify: Option<runtime_shared::JustifyContent>,
    entry: &crate::text::BufferEntry,
    leading: bool,
    trailing: bool,
) -> ButtonIconRow {
    use runtime_shared::JustifyContent as Justify;
    let (cx, cy, cw, ch) = content;
    let em = entry.font_size;
    // The label box is the extent of its glyphs: a `text_align` other than
    // left offsets the lines inside the wider buffer, which `left` takes back.
    let (mut left, mut right, mut height) = (f32::MAX, 0.0f32, 0.0f32);
    if !entry.content.is_empty() {
        for run in entry.buffer.layout_runs() {
            let start = run.glyphs.iter().map(|g| g.x).fold(f32::MAX, f32::min);
            let start = if start == f32::MAX { 0.0 } else { start };
            left = left.min(start);
            right = right.max(start + run.line_w);
            height = height.max(run.line_top + run.line_height);
        }
    }
    let left = if left == f32::MAX { 0.0 } else { left };
    let label_w = (right - left).max(0.0);
    let items = 1 + usize::from(leading) + usize::from(trailing);
    let base_gap = em * crate::text::BUTTON_ICON_GAP_EM;
    let row_w = label_w + entry.icons_width();
    let free = (cw - row_w).max(0.0);
    let n = items as f32;
    let (start, spread) = match justify {
        Some(Justify::FlexStart) => (0.0, 0.0),
        Some(Justify::FlexEnd) => (free, 0.0),
        Some(Justify::SpaceBetween) => (0.0, free / (n - 1.0).max(1.0)),
        Some(Justify::SpaceAround) => (free / n * 0.5, free / n),
        Some(Justify::SpaceEvenly) => (free / (n + 1.0), free / (n + 1.0)),
        Some(Justify::Center) | None => (free * 0.5, 0.0),
    };
    let gap = base_gap + spread;
    let icon_y = cy + ((ch - em) * 0.5).max(0.0);
    let mut pen = cx + start;
    let leading = leading.then(|| {
        let at = [pen, icon_y];
        pen += em + gap;
        at
    });
    let label = [pen - left, cy + ((ch - height) * 0.5).max(0.0)];
    pen += label_w + gap;
    ButtonIconRow { leading, label, trailing: trailing.then_some([pen, icon_y]) }
}

fn measured_buffer_size(buffer: &Buffer) -> (f32, f32) {
    let mut w: f32 = 0.0;
    let mut h: f32 = 0.0;
    for run in buffer.layout_runs() {
        w = w.max(run.line_w);
        h = h.max(run.line_top + run.line_height);
    }
    (w, h)
}

/// Walk the tree once collecting every `Overlay` /
/// `AnchoredOverlay` subtree root. The walker uses the
/// resulting list to (a) compute each overlay against the full
/// viewport in a second Taffy pass and (b) defer rendering to
/// the top-z layer.
fn collect_overlays(root: &WgpuNode) -> Vec<WgpuNode> {
    fn recurse(node: &WgpuNode, out: &mut Vec<WgpuNode>) {
        let data = node.borrow();
        if matches!(data.kind, NodeKind::Portal { .. }) {
            out.push(node.clone());
        }
        let children: Vec<WgpuNode> = data.children.clone();
        drop(data);
        for child in &children {
            recurse(child, out);
        }
    }
    let mut out = Vec::new();
    recurse(root, &mut out);
    out
}

/// Paint a deferred Overlay subtree at the top-z layer. The
/// overlay's children render against the *viewport*, not the
/// parent's flow position — the overlay's pre-compute pass
/// gave it a viewport-sized frame, so child Taffy frames are
/// already in viewport-local coordinates.
#[allow(clippy::too_many_arguments)]
fn walk_overlay<'a>(
    backend: &WgpuBackend,
    text_store: &'a TextStore,
    skin: &dyn crate::painter::Painter,
    focused_input_layout: Option<LayoutNode>,
    caret_visible: bool,
    spinner_phase: f32,
    now: Instant,
    viewport: (f32, f32),
    image_requests: &mut Vec<ImageRequest>,
    graphics_requests: &mut Vec<GraphicsRequest>,
    node: &WgpuNode,
    rects: &mut Vec<RectInstance>,
    texts: &mut Vec<StagedText<'a>>,
) {
    let data = node.borrow();
    let frame = backend.layout.frame_of(data.layout);

    // Backdrop is not a backend concern — the composition
    // layer emits a backdrop primitive as a child of the portal,
    // so it just paints through the regular child walk below.
    let viewport_clip = (0.0, 0.0, viewport.0, viewport.1);

    // Viewport placement is in the child frames from viewport_container_rules.
    // Only an anchored portal needs a translation at paint time.
    let (content_x, content_y) = match &data.kind {
        NodeKind::Portal { target, placer, .. } => match target {
            runtime_shared::primitives::portal::PortalTarget::Viewport(_) => (0.0, 0.0),
            runtime_shared::primitives::portal::PortalTarget::Anchor { target, .. } => {
                // The portal root is viewport-sized; what gets placed is its
                // content, inserted last.
                let content = data.children.last().map_or((frame.width, frame.height), |child| {
                    let child = backend.layout.frame_of(child.borrow().layout);
                    (child.width, child.height)
                });
                match (target.rect(), placer) {
                    (Some(trigger), Some(placer)) => place_anchored(placer, trigger, content, viewport),
                    _ => (0.0, 0.0),
                }
            }
            runtime_shared::primitives::portal::PortalTarget::Named(_) => (0.0, 0.0),
        },
        _ => (0.0, 0.0),
    };
    if let NodeKind::Portal { origin, .. } = &data.kind {
        origin.set((content_x, content_y));
    }

    let children: Vec<WgpuNode> = data.children.clone();
    drop(data);
    let mut nested_overlays = Vec::new();
    // Throwaway sink — nav-top deferral is meaningful only at the
    // root tree walk; an overlay's child walk has no parent
    // navigator to defer paint for. WIP nav-transition work in
    // backend_impl.rs may revisit this once dispatchers mount
    // screens directly.
    let mut nested_nav_tops = Vec::new();
    // Drawer + header hits inside an overlay are unsupported
    // in V1 — overlays don't host drawer navigators or per-screen
    // headers in practice. Throw them into local sinks so the
    // recursion type-checks.
    let mut nested_drawers = Vec::new();
    let mut nested_header_hits = Vec::new();
    // Overlay-pass barriers go to a local sink — see the drawer
    // and nav-top sites above for the rationale.
    let mut nested_text_barriers = Vec::new();
    for child in &children {
        walk(
            backend,
            text_store,
            skin,
            focused_input_layout,
            caret_visible,
            spinner_phase,
            now,
            viewport_clip,
            [0.0; 4],
            child,
            content_x,
            content_y,
            1.0,
            1.0,
            1.0,
            // Overlay sub-tree is anchored to the viewport; the
            // outer walk's enclosing scroll doesn't extend here.
            None,
            rects,
            texts,
            &mut nested_text_barriers,
            &mut nested_overlays,
            &mut nested_nav_tops,
            &mut nested_drawers,
            image_requests,
            graphics_requests,
            &mut nested_header_hits,
        );
    }
    // Nested overlays paint in this same top-z pass against
    // the same viewport — further deferring would just hoist
    // them out of their declared composite order.
    for (child_overlay, _) in nested_overlays {
        walk_overlay(
            backend,
            text_store,
            skin,
            focused_input_layout,
            caret_visible,
            spinner_phase,
            now,
            viewport,
            image_requests,
            graphics_requests,
            &child_overlay,
            rects,
            texts,
        );
    }
}

/// An anchored overlay's content origin: the shared flip / align / clamp
/// every backend places through. `(x, y)` in screen-logical coords.
fn place_anchored(
    placer: &std::cell::Cell<runtime_shared::primitives::portal::AnchoredPlacer>,
    trigger: runtime_shared::primitives::portal::ViewportRect,
    content: (f32, f32),
    viewport: (f32, f32),
) -> (f32, f32) {
    let mut settled = placer.get();
    let placed = settled.place(trigger, content, viewport);
    placer.set(settled);
    (placed.x, placed.y)
}

// ---------------------------------------------------------------------------
// Placeholder paint helpers for primitives that aren't yet
// implemented end-to-end. Each draws an obvious "stand-in" rect
// so authors can see *where* the primitive lives in the tree
// even before the proper pipeline (texture sampling, SVG path
// rasterization, native overlay shell) lands.
// ---------------------------------------------------------------------------

const PLACEHOLDER_BG: [f32; 4] = [0.94, 0.94, 0.96, 1.0];
const PLACEHOLDER_BORDER: [f32; 4] = [0.78, 0.78, 0.82, 1.0];
const PLACEHOLDER_ACCENT: [f32; 4] = [0.55, 0.55, 0.58, 1.0];

/// Resolve `object-fit` into a `(rect, uv_rect)` pair for the textured quad.
///
/// - `Fill`: stretch the bitmap over the whole box — rect = box, UVs = full.
/// - `Contain`: shrink the quad to the largest box-fitting rect that keeps
///   the image's aspect, centered; UVs stay full (letterbox is the empty
///   space around the smaller quad).
/// - `Cover`: keep the quad = box, but crop the UVs to the box's aspect so
///   the bitmap fills and center-crops without distortion.
///
/// `natural` is the texture's `(w, h)` in pixels. Degenerate sizes (a 0-px
/// dimension) fall back to `Fill` to avoid a divide-by-zero.
///
/// An off-centre `position` takes the shared
/// [`runtime_shared::object_fit_rect`] / [`runtime_shared::object_fit_source_rect`]
/// math every native backend uses: the quad is the fitted rect for
/// `Contain`, the UVs the visible crop for `Cover`. `Center` keeps the
/// branches below; `fit_image_center_matches_the_shared_rect` pins that
/// both agree, so the two can't drift.
fn fit_image(
    fit: runtime_shared::ObjectFit,
    position: runtime_shared::ObjectPosition,
    box_rect: (f32, f32, f32, f32),
    natural: (u32, u32),
) -> ([f32; 4], [f32; 4]) {
    use runtime_shared::{ObjectFit, ObjectPosition};
    if position != ObjectPosition::Center {
        return fit_image_positioned(fit, position, box_rect, natural);
    }
    let (bx, by, bw, bh) = box_rect;
    let full_rect = [bx, by, bw, bh];
    let full_uv = [0.0, 0.0, 1.0, 1.0];
    let (iw, ih) = (natural.0 as f32, natural.1 as f32);
    if matches!(fit, ObjectFit::Fill) || iw <= 0.0 || ih <= 0.0 || bw <= 0.0 || bh <= 0.0 {
        return (full_rect, full_uv);
    }
    let image_aspect = iw / ih;
    let box_aspect = bw / bh;
    match fit {
        ObjectFit::Fill => (full_rect, full_uv),
        ObjectFit::Contain => {
            // Scale the image to fit inside the box; center the smaller quad.
            let scale = (bw / iw).min(bh / ih);
            let dw = iw * scale;
            let dh = ih * scale;
            let dx = bx + (bw - dw) * 0.5;
            let dy = by + (bh - dh) * 0.5;
            ([dx, dy, dw, dh], full_uv)
        }
        ObjectFit::Cover => {
            // Keep the quad = box; crop the UVs along the over-long axis.
            if image_aspect > box_aspect {
                // Image is wider than the box → crop left/right.
                let vis = box_aspect / image_aspect; // fraction of width shown
                let u0 = (1.0 - vis) * 0.5;
                (full_rect, [u0, 0.0, vis, 1.0])
            } else {
                // Image is taller than the box → crop top/bottom.
                let vis = image_aspect / box_aspect; // fraction of height shown
                let v0 = (1.0 - vis) * 0.5;
                (full_rect, [0.0, v0, 1.0, vis])
            }
        }
    }
}

/// [`fit_image`] for an off-centre `position`, from the shared fit math.
fn fit_image_positioned(
    fit: runtime_shared::ObjectFit,
    position: runtime_shared::ObjectPosition,
    box_rect: (f32, f32, f32, f32),
    natural: (u32, u32),
) -> ([f32; 4], [f32; 4]) {
    use runtime_shared::ObjectFit;
    let (bx, by, bw, bh) = box_rect;
    let nat = (natural.0 as f32, natural.1 as f32);
    match fit {
        ObjectFit::Cover => {
            let s = runtime_shared::object_fit_source_rect(fit, position, (bw, bh), nat);
            ([bx, by, bw, bh], [s.x, s.y, s.width, s.height])
        }
        _ => {
            let r = runtime_shared::object_fit_rect(fit, position, (bw, bh), nat);
            ([bx + r.x, by + r.y, r.width, r.height], [0.0, 0.0, 1.0, 1.0])
        }
    }
}

/// Image placeholder — light-gray box with a diagonal accent
/// stripe so it reads as "image missing" instead of an empty
/// rect. `src` and `alt` are accepted so a future build can
/// surface them as labels.
fn paint_image_placeholder(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    _src: &str,
    _alt: Option<&str>,
    opacity: f32,
    rects: &mut Vec<RectInstance>,
) {
    let fade = |[r, g, b, a]: [f32; 4]| srgb_rgba_to_linear([r, g, b, a * opacity]);
    rects.push(RectInstance {
        rect: [x, y, w, h],
        bg: fade(PLACEHOLDER_BG),
        corner_radius: [4.0; 4],
        border_color: fade(PLACEHOLDER_BORDER),
        border_width: 1.0,
        rotation: 0.0,
        shadow_blur: 0.0,
        ..no_gradient_fields()
    });
    // Diagonal "missing-image" stripe across the box.
    let stripe_w = w.hypot(h);
    let stripe_h = 2.0_f32;
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    rects.push(RectInstance {
        rect: [cx - stripe_w * 0.5, cy - stripe_h * 0.5, stripe_w, stripe_h],
        bg: fade(PLACEHOLDER_ACCENT),
        corner_radius: [0.0; 4],
        border_color: [0.0; 4],
        border_width: 0.0,
        rotation: (h / w).atan(),
        shadow_blur: 0.0,
        ..no_gradient_fields()
    });
}

/// Lucide stroke width in its native 24-unit viewBox.
const ICON_STROKE_VB: f32 = 2.0;
/// Bezier subdivision count. Higher = smoother curves; the
/// cost is `2*N` extra rects per curve. 8 segments per curve
/// is visually smooth at typical icon sizes.
const ICON_BEZIER_STEPS: usize = 8;
/// Arc subdivision count. Lucide uses arcs for circles + the
/// rounded corners of every gear/badge/dial icon — needs
/// enough segments that the curvature reads cleanly. 16 covers
/// a full circle (`a r r 0 1 1 ...`) at ~22° per segment.
const ICON_ARC_STEPS: usize = 16;

/// Render an icon by parsing its SVG path strings and stroking each
/// subpath as one polyline with round caps and joins
/// ([`stroke_polyline`]). Curves are flattened into polylines
/// ([`ICON_BEZIER_STEPS`], [`ICON_ARC_STEPS`]). A `filled` icon is
/// scanline-filled instead ([`fill_icon`]).
#[allow(clippy::too_many_arguments)]
pub fn paint_icon(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    paths: &[&str],
    view_box: (u16, u16),
    tint: [f32; 4],
    stroke_progress: f32,
    filled: bool,
    rects: &mut Vec<RectInstance>,
) {
    if w <= 0.0 || h <= 0.0 || view_box.0 == 0 || view_box.1 == 0 {
        return;
    }
    let progress = stroke_progress.clamp(0.0, 1.0);
    // A filled icon has no "draw-in" notion — stroke progress only
    // gates the stroked outline path below.
    if !filled && progress <= 0.0 {
        return;
    }
    let vb_w = view_box.0 as f32;
    let vb_h = view_box.1 as f32;
    // Uniform scale; preserve the icon's aspect by fitting
    // inside the smaller dimension. Centers within the slot.
    let scale = (w / vb_w).min(h / vb_h);
    let stroke_w = ICON_STROKE_VB * scale;
    let draw_w = vb_w * scale;
    let draw_h = vb_h * scale;
    let ox = x + (w - draw_w) * 0.5;
    let oy = y + (h - draw_h) * 0.5;
    let to_screen = |p: (f32, f32)| (ox + p.0 * scale, oy + p.1 * scale);

    if filled {
        // Filled / silhouette icons: scanline-fill the closed subpaths
        // with the tint. The GPU backend has no general path
        // rasterizer; this approximates fill with horizontal span rects
        // (even-odd coverage), which is exact for the polygons that
        // `path_segments` produces after curve flattening.
        fill_icon(paths, &to_screen, tint, rects);
        return;
    }

    // The segments to stroke, per path: all of them, or for a
    // stroke-reveal those that fit in `progress` of the total length,
    // the last one cut short so the reveal moves with 1-pixel
    // resolution. Lengths are in viewBox units, like the endpoints.
    let mut per_path: Vec<Vec<((f32, f32), (f32, f32))>> = paths.iter().map(|p| path_segments(p)).collect();
    if progress < 1.0 {
        let seg_len = |(a, b): ((f32, f32), (f32, f32))| (b.0 - a.0).hypot(b.1 - a.1);
        let total: f32 = per_path.iter().flatten().map(|s| seg_len(*s)).sum();
        if total <= 0.0 {
            return;
        }
        let mut budget = total * progress;
        for segments in &mut per_path {
            let mut keep = 0;
            for seg in segments.iter_mut() {
                if budget <= 0.0 {
                    break;
                }
                keep += 1;
                let len = seg_len(*seg);
                if len <= budget {
                    budget -= len;
                } else {
                    let ((ax, ay), (bx, by)) = *seg;
                    let t = budget / len;
                    seg.1 = (ax + (bx - ax) * t, ay + (by - ay) * t);
                    budget = 0.0;
                }
            }
            segments.truncate(keep);
        }
    }
    // Each path strokes as one outline, like an SVG `<path>`; separate
    // paths overlap as separate elements do.
    for segments in &per_path {
        for line in polylines(segments, &to_screen) {
            stroke_polyline(&line, stroke_w, tint, rects);
        }
    }
}

/// Scanline-fill the closed subpaths of an icon with `tint`.
///
/// `path_segments` flattens every curve into line segments, so each
/// subpath becomes a polygon (a contiguous run of segments whose
/// endpoints chain together). We collect the polygon vertices, then
/// rasterize using the even-odd scanline rule: for each 1px-tall scan
/// row we find polygon-edge crossings, sort them, and emit a filled
/// rect for each inside span (between crossing pairs). Even-odd matches
/// SVG's `fill-rule` for the holes Lucide-style icons use (e.g. a
/// filled ring). The rects go through the same instance batch the
/// rest of the renderer uses, so no new pipeline is needed.
///
/// `to_screen` maps path-space → screen-space; we fill directly in
/// screen space so the spans line up with the device pixel grid.
fn fill_icon(
    paths: &[&str],
    to_screen: &impl Fn((f32, f32)) -> (f32, f32),
    tint: [f32; 4],
    rects: &mut Vec<RectInstance>,
) {
    // Gather screen-space polygons, one per subpath.
    let mut polygons: Vec<Vec<(f32, f32)>> = Vec::new();
    for path in paths {
        let mut current: Vec<(f32, f32)> = Vec::new();
        let mut last_end: Option<(f32, f32)> = None;
        for (a, b) in path_segments(path) {
            let sa = to_screen(a);
            let sb = to_screen(b);
            // A gap between the previous segment's end and this
            // segment's start marks a new subpath.
            let new_subpath = match last_end {
                Some(prev) => (prev.0 - sa.0).abs() > 0.01 || (prev.1 - sa.1).abs() > 0.01,
                None => true,
            };
            if new_subpath {
                if current.len() >= 3 {
                    polygons.push(std::mem::take(&mut current));
                } else {
                    current.clear();
                }
                current.push(sa);
            }
            current.push(sb);
            last_end = Some(sb);
        }
        if current.len() >= 3 {
            polygons.push(current);
        }
    }
    if polygons.is_empty() {
        return;
    }

    // Vertical bounds across all polygons.
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for poly in &polygons {
        for &(_, py) in poly {
            min_y = min_y.min(py);
            max_y = max_y.max(py);
        }
    }
    if !min_y.is_finite() || !max_y.is_finite() || max_y <= min_y {
        return;
    }

    // Scan row-by-row at device-pixel resolution, sampling at the row
    // center. Crossings from ALL subpaths feed one sorted list so the
    // even-odd rule produces holes where subpaths overlap.
    let y_start = min_y.floor() as i32;
    let y_end = max_y.ceil() as i32;
    let mut crossings: Vec<f32> = Vec::new();
    for row in y_start..y_end {
        let sy = row as f32 + 0.5;
        crossings.clear();
        for poly in &polygons {
            let n = poly.len();
            for i in 0..n {
                let (x0, y0) = poly[i];
                let (x1, y1) = poly[(i + 1) % n];
                // Half-open edge test [min_y, max_y) avoids
                // double-counting a vertex shared by two edges.
                let (ya, yb) = (y0.min(y1), y0.max(y1));
                if sy >= ya && sy < yb {
                    let t = (sy - y0) / (y1 - y0);
                    crossings.push(x0 + t * (x1 - x0));
                }
            }
        }
        if crossings.len() < 2 {
            continue;
        }
        crossings.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut i = 0;
        while i + 1 < crossings.len() {
            let xa = crossings[i];
            let xb = crossings[i + 1];
            let span = xb - xa;
            if span > 0.0 {
                rects.push(RectInstance {
                    rect: [xa, row as f32, span, 1.0],
                    bg: srgb_rgba_to_linear(tint),
                    corner_radius: [0.0; 4],
                    border_color: [0.0; 4],
                    border_width: 0.0,
                    rotation: 0.0,
                    shadow_blur: 0.0,
                    ..no_gradient_fields()
                });
            }
            i += 2;
        }
    }
}

/// Chain `segments` (path space) into screen-space polylines: a new one
/// starts wherever a segment doesn't begin where the last ended (a new
/// subpath). Zero-length segments add no vertex, so a lone `M x y Z`
/// becomes a one-point polyline (a dot).
fn polylines(
    segments: &[((f32, f32), (f32, f32))],
    to_screen: &impl Fn((f32, f32)) -> (f32, f32),
) -> Vec<Vec<(f32, f32)>> {
    const SAME_POINT: f32 = 0.01;
    let near = |p: (f32, f32), q: (f32, f32)| (p.0 - q.0).abs() <= SAME_POINT && (p.1 - q.1).abs() <= SAME_POINT;
    let mut lines: Vec<Vec<(f32, f32)>> = Vec::new();
    for &(a, b) in segments {
        let (sa, sb) = (to_screen(a), to_screen(b));
        match lines.last_mut() {
            Some(line) if near(*line.last().expect("lines are never empty"), sa) => {}
            _ => lines.push(vec![sa]),
        }
        let line = lines.last_mut().expect("just pushed");
        if !near(*line.last().expect("lines are never empty"), sb) {
            line.push(sb);
        }
    }
    lines
}

/// Stroke a screen-space polyline `stroke_w` wide with round caps and
/// joins, as one outline: one [`STROKE_SEGMENT`] instance per segment.
///
/// Each instance is the segment's capsule (a rotated rect, extended
/// half the width past both ends) and carries up to
/// [`STROKE_NEIGHBOURS`] of the polyline's vertices either side of it,
/// in screen points. The shader paints a fragment only from the window
/// segment nearest to it, so the stroke's antialiased edge is drawn
/// once (see `shade_stroke_segment` in `shaders/rect.wgsl`). Capsules
/// drawn independently stack their soft edges wherever they overlap —
/// at every joint, and all along a flattened curve, whose segments are
/// much shorter than the stroke is wide — and a curved icon came out up
/// to 1.8× as heavy as the browser's (#2994).
///
/// A closed polyline (last vertex on the first) wraps its window around
/// the ring, never holding a segment twice.
fn stroke_polyline(points: &[(f32, f32)], stroke_w: f32, color: [f32; 4], rects: &mut Vec<RectInstance>) {
    let hw = stroke_w * 0.5;
    let bg = srgb_rgba_to_linear(color);
    if points.len() == 1 {
        let (x, y) = points[0];
        rects.push(RectInstance {
            rect: [x - hw, y - hw, stroke_w, stroke_w],
            bg,
            corner_radius: [hw; 4],
            ..no_gradient_fields()
        });
        return;
    }
    let (first, last) = (points[0], points[points.len() - 1]);
    let closed = points.len() >= 4 && (first.0 - last.0).hypot(first.1 - last.1) < 0.01;
    // Distinct vertices; segment `i` runs from vertex `i` to `i + 1`
    // (wrapping when closed).
    let ring = if closed { &points[..points.len() - 1] } else { points };
    let n = ring.len();
    let segments = if closed { n } else { n - 1 };
    let (prev_cap, next_cap) = if closed {
        let prev = STROKE_NEIGHBOURS.min((n - 1) / 2);
        (prev, STROKE_NEIGHBOURS.min(n - 1 - prev))
    } else {
        (STROKE_NEIGHBOURS, STROKE_NEIGHBOURS)
    };
    let vertex = |i: isize| -> (f32, f32) { ring[i.rem_euclid(n as isize) as usize] };
    for i in 0..segments {
        let (a, b) = (ring[i], vertex(i as isize + 1));
        let (n_prev, n_next) = if closed {
            (prev_cap, next_cap)
        } else {
            (prev_cap.min(i), next_cap.min(segments - 1 - i))
        };
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = dx.hypot(dy);
        // Atan2 gives the angle from +x, the pipeline's rotation
        // convention (clockwise positive in y-down screen space).
        let angle = dy.atan2(dx);
        let (cx, cy) = ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
        let extended = len + stroke_w;
        // The window, in path order and screen points: `n_prev`
        // vertices, this segment's two ends, `n_next` vertices.
        let mut window = [[0.0f32; 2]; STROKE_WINDOW];
        for (slot, k) in window.iter_mut().zip(i as isize - n_prev as isize..=i as isize + 1 + n_next as isize) {
            let (x, y) = vertex(k);
            *slot = [x, y];
        }
        let pair = |j: usize| [window[j][0], window[j][1], window[j + 1][0], window[j + 1][1]];
        rects.push(RectInstance {
            rect: [cx - extended * 0.5, cy - hw, extended, stroke_w],
            bg,
            corner_radius: [hw; 4],
            rotation: angle,
            border_color: pair(0),
            gradient_kind: STROKE_SEGMENT,
            gradient_params: pair(2),
            gradient_offsets: pair(4),
            gradient_stop0: pair(6),
            gradient_stop1: pair(8),
            gradient_stop2: pair(10),
            gradient_stop3: pair(12),
            gradient_stop4: pair(14),
            gradient_offset_4: (n_prev + 8 * n_next) as f32,
            ..no_gradient_fields()
        });
    }
}

/// Parse an SVG `d` attribute into a stream of `(start, end)`
/// line segments in path-space coordinates. Supports the
/// command subset used by Lucide and similar icon packs:
/// `M`/`m` move, `L`/`l` line, `H`/`h` / `V`/`v` axis-aligned
/// lines, `C`/`c` cubic bezier (subdivided), `S`/`s` smooth cubic,
/// `Q`/`q` quadratic bezier (subdivided), `T`/`t` smooth quadratic,
/// `A`/`a` elliptical arc (subdivided), `Z`/`z` close-subpath.
///
/// A smooth curve's first control point is the previous curve's last
/// control point reflected through the current point, when the previous
/// command was a cubic (`C`/`S`) for `S`, or a quadratic (`Q`/`T`) for
/// `T`; after any other command it is the current point (SVG 1.1
/// §8.3.6, §8.3.7). Brand marks use `s` (Qwen's has four), and a
/// reader that stops at the first one draws a sliver of the shape.
///
/// Arc-flag tokens (`large-arc-flag`, `sweep-flag`) are scanned
/// as single chars rather than greedy numbers — SVG allows
/// `a7 7 0 11-14 0` to mean "rx=7 ry=7 phi=0 flag=1 flag=1
/// dx=-14 dy=0", which a generic number tokenizer would
/// misread as `11` and `-14`.
fn path_segments(d: &str) -> Vec<((f32, f32), (f32, f32))> {
    let bytes = d.as_bytes();
    let mut scanner = Scanner { bytes, pos: 0 };
    let mut segments: Vec<((f32, f32), (f32, f32))> = Vec::new();
    let mut cursor = (0.0_f32, 0.0_f32);
    let mut subpath_start = (0.0_f32, 0.0_f32);
    let mut last_cmd: Option<u8> = None;
    // The last control point of the previous segment, kept only while
    // the previous command was a cubic / quadratic: `take()`n at the top
    // of every command, so any other command clears it.
    let mut cubic_ctrl: Option<(f32, f32)> = None;
    let mut quad_ctrl: Option<(f32, f32)> = None;

    loop {
        let prev_cubic_ctrl = cubic_ctrl.take();
        let prev_quad_ctrl = quad_ctrl.take();
        let reflect = |ctrl: Option<(f32, f32)>, cursor: (f32, f32)| match ctrl {
            Some(c) => (2.0 * cursor.0 - c.0, 2.0 * cursor.1 - c.1),
            None => cursor,
        };
        scanner.skip_separators();
        if scanner.peek().is_none() {
            break;
        }
        // Pick up either an explicit command letter or the
        // implicit continuation of the previous command. Per
        // SVG spec, additional coords after an `M`/`m` are
        // implicit `L`/`l`.
        let cmd = match scanner.peek() {
            Some(c) if c.is_ascii_alphabetic() => {
                scanner.pos += 1;
                last_cmd = Some(c);
                c
            }
            _ => match last_cmd {
                Some(b'M') => {
                    last_cmd = Some(b'L');
                    b'L'
                }
                Some(b'm') => {
                    last_cmd = Some(b'l');
                    b'l'
                }
                Some(other) => other,
                None => break,
            },
        };

        let ok = match cmd {
            b'M' => scanner.read_pair().map(|p| {
                cursor = p;
                subpath_start = cursor;
            }),
            b'm' => scanner.read_pair().map(|p| {
                cursor = (cursor.0 + p.0, cursor.1 + p.1);
                subpath_start = cursor;
            }),
            b'L' => scanner.read_pair().map(|p| {
                segments.push((cursor, p));
                cursor = p;
            }),
            b'l' => scanner.read_pair().map(|p| {
                let next = (cursor.0 + p.0, cursor.1 + p.1);
                segments.push((cursor, next));
                cursor = next;
            }),
            b'H' => scanner.next_number().map(|x| {
                let next = (x, cursor.1);
                segments.push((cursor, next));
                cursor = next;
            }),
            b'h' => scanner.next_number().map(|x| {
                let next = (cursor.0 + x, cursor.1);
                segments.push((cursor, next));
                cursor = next;
            }),
            b'V' => scanner.next_number().map(|y| {
                let next = (cursor.0, y);
                segments.push((cursor, next));
                cursor = next;
            }),
            b'v' => scanner.next_number().map(|y| {
                let next = (cursor.0, cursor.1 + y);
                segments.push((cursor, next));
                cursor = next;
            }),
            b'C' | b'c' => {
                let mut nums = [0.0_f32; 6];
                let mut got = true;
                for slot in &mut nums {
                    match scanner.next_number() {
                        Some(v) => *slot = v,
                        None => {
                            got = false;
                            break;
                        }
                    }
                }
                if !got {
                    None
                } else {
                    let (c1, c2, end) = if cmd == b'C' {
                        ((nums[0], nums[1]), (nums[2], nums[3]), (nums[4], nums[5]))
                    } else {
                        (
                            (cursor.0 + nums[0], cursor.1 + nums[1]),
                            (cursor.0 + nums[2], cursor.1 + nums[3]),
                            (cursor.0 + nums[4], cursor.1 + nums[5]),
                        )
                    };
                    sample_cubic(cursor, c1, c2, end, &mut segments);
                    cursor = end;
                    cubic_ctrl = Some(c2);
                    Some(())
                }
            }
            b'S' | b's' => scanner.read_pair().zip(scanner.read_pair()).map(|(c2, end)| {
                let (c2, end) = if cmd == b'S' {
                    (c2, end)
                } else {
                    ((cursor.0 + c2.0, cursor.1 + c2.1), (cursor.0 + end.0, cursor.1 + end.1))
                };
                let c1 = reflect(prev_cubic_ctrl, cursor);
                sample_cubic(cursor, c1, c2, end, &mut segments);
                cursor = end;
                cubic_ctrl = Some(c2);
            }),
            b'Q' | b'q' => {
                let mut nums = [0.0_f32; 4];
                let mut got = true;
                for slot in &mut nums {
                    match scanner.next_number() {
                        Some(v) => *slot = v,
                        None => {
                            got = false;
                            break;
                        }
                    }
                }
                if !got {
                    None
                } else {
                    let (c1, end) = if cmd == b'Q' {
                        ((nums[0], nums[1]), (nums[2], nums[3]))
                    } else {
                        (
                            (cursor.0 + nums[0], cursor.1 + nums[1]),
                            (cursor.0 + nums[2], cursor.1 + nums[3]),
                        )
                    };
                    sample_quadratic(cursor, c1, end, &mut segments);
                    cursor = end;
                    quad_ctrl = Some(c1);
                    Some(())
                }
            }
            b'T' | b't' => scanner.read_pair().map(|end| {
                let end = if cmd == b'T' { end } else { (cursor.0 + end.0, cursor.1 + end.1) };
                let c1 = reflect(prev_quad_ctrl, cursor);
                sample_quadratic(cursor, c1, end, &mut segments);
                cursor = end;
                quad_ctrl = Some(c1);
            }),
            b'A' | b'a' => {
                let rx = scanner.next_number();
                let ry = scanner.next_number();
                let phi = scanner.next_number();
                let large = scanner.next_flag();
                let sweep = scanner.next_flag();
                let ex = scanner.next_number();
                let ey = scanner.next_number();
                match (rx, ry, phi, large, sweep, ex, ey) {
                    (
                        Some(rx),
                        Some(ry),
                        Some(phi),
                        Some(large),
                        Some(sweep),
                        Some(ex),
                        Some(ey),
                    ) => {
                        let end = if cmd == b'A' {
                            (ex, ey)
                        } else {
                            (cursor.0 + ex, cursor.1 + ey)
                        };
                        sample_arc(cursor, rx, ry, phi, large, sweep, end, &mut segments);
                        cursor = end;
                        Some(())
                    }
                    _ => None,
                }
            }
            b'Z' | b'z' => {
                if cursor != subpath_start {
                    segments.push((cursor, subpath_start));
                }
                cursor = subpath_start;
                Some(())
            }
            _ => None,
        };
        if ok.is_none() {
            // Unknown command or truncated args — stop here
            // rather than spin.
            break;
        }
    }
    segments
}

fn sample_cubic(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    out: &mut Vec<((f32, f32), (f32, f32))>,
) {
    let mut prev = p0;
    for i in 1..=ICON_BEZIER_STEPS {
        let t = i as f32 / ICON_BEZIER_STEPS as f32;
        let u = 1.0 - t;
        let b = (
            u * u * u * p0.0 + 3.0 * u * u * t * p1.0 + 3.0 * u * t * t * p2.0 + t * t * t * p3.0,
            u * u * u * p0.1 + 3.0 * u * u * t * p1.1 + 3.0 * u * t * t * p2.1 + t * t * t * p3.1,
        );
        out.push((prev, b));
        prev = b;
    }
}

fn sample_quadratic(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    out: &mut Vec<((f32, f32), (f32, f32))>,
) {
    let mut prev = p0;
    for i in 1..=ICON_BEZIER_STEPS {
        let t = i as f32 / ICON_BEZIER_STEPS as f32;
        let u = 1.0 - t;
        let b = (
            u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0,
            u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1,
        );
        out.push((prev, b));
        prev = b;
    }
}

/// Streaming reader over an SVG `d` attribute. Distinguishes
/// number reads (greedy, signed, with fraction/exponent) from
/// flag reads (single `0`/`1` char) so the arc command's
/// concatenated flag pair (`a7 7 0 11-14 0`) parses correctly.
struct Scanner<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Scanner<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_separators(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_ascii_whitespace() || c == b',' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn next_number(&mut self) -> Option<f32> {
        self.skip_separators();
        let start = self.pos;
        if self.peek().map_or(false, |c| c == b'+' || c == b'-') {
            self.pos += 1;
        }
        let int_start = self.pos;
        while self.peek().map_or(false, |c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        let had_int = self.pos > int_start;
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while self.peek().map_or(false, |c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if self.peek().map_or(false, |c| c == b'e' || c == b'E') {
            self.pos += 1;
            if self.peek().map_or(false, |c| c == b'+' || c == b'-') {
                self.pos += 1;
            }
            while self.peek().map_or(false, |c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if self.pos == start
            || (!had_int
                && self.bytes[start..self.pos]
                    .iter()
                    .all(|&c| !c.is_ascii_digit()))
        {
            self.pos = start;
            return None;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        s.parse::<f32>().ok()
    }

    fn next_flag(&mut self) -> Option<bool> {
        self.skip_separators();
        match self.peek()? {
            b'0' => {
                self.pos += 1;
                Some(false)
            }
            b'1' => {
                self.pos += 1;
                Some(true)
            }
            _ => None,
        }
    }

    fn read_pair(&mut self) -> Option<(f32, f32)> {
        Some((self.next_number()?, self.next_number()?))
    }
}

/// Sample an SVG elliptical arc into a polyline. Implements
/// the W3C SVG implementation note's endpoint-to-center
/// parameterization, then walks the sweep at
/// [`ICON_ARC_STEPS`] subdivisions.
#[allow(clippy::too_many_arguments)]
fn sample_arc(
    start: (f32, f32),
    rx: f32,
    ry: f32,
    x_axis_rot_deg: f32,
    large_arc: bool,
    sweep: bool,
    end: (f32, f32),
    out: &mut Vec<((f32, f32), (f32, f32))>,
) {
    if (start.0 - end.0).abs() < 1e-4 && (start.1 - end.1).abs() < 1e-4 {
        return;
    }
    let mut rx = rx.abs();
    let mut ry = ry.abs();
    if rx < 1e-4 || ry < 1e-4 {
        out.push((start, end));
        return;
    }

    let phi = x_axis_rot_deg.to_radians();
    let cos_phi = phi.cos();
    let sin_phi = phi.sin();

    // Step 1: midpoint translation + rotation.
    let dx = (start.0 - end.0) * 0.5;
    let dy = (start.1 - end.1) * 0.5;
    let x1p = cos_phi * dx + sin_phi * dy;
    let y1p = -sin_phi * dx + cos_phi * dy;

    // Step 2: scale radii up if necessary.
    let radii_check = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if radii_check > 1.0 {
        let s = radii_check.sqrt();
        rx *= s;
        ry *= s;
    }

    // Step 3: compute (cx', cy').
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let denom = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let num = (rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p).max(0.0);
    let coef = sign * (num / denom.max(f32::EPSILON)).sqrt();
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * -(ry * x1p / rx);

    // Step 4: un-rotate + un-translate to find center.
    let cx = cos_phi * cxp - sin_phi * cyp + (start.0 + end.0) * 0.5;
    let cy = sin_phi * cxp + cos_phi * cyp + (start.1 + end.1) * 0.5;

    // Step 5: angles.
    fn vec_angle(ux: f32, uy: f32, vx: f32, vy: f32) -> f32 {
        let dot = ux * vx + uy * vy;
        let len = ((ux * ux + uy * uy) * (vx * vx + vy * vy))
            .sqrt()
            .max(f32::EPSILON);
        let mut a = (dot / len).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            a = -a;
        }
        a
    }
    let theta1 = vec_angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut delta = vec_angle(
        (x1p - cxp) / rx,
        (y1p - cyp) / ry,
        (-x1p - cxp) / rx,
        (-y1p - cyp) / ry,
    );
    if !sweep && delta > 0.0 {
        delta -= std::f32::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f32::consts::TAU;
    }

    let mut prev = start;
    for i in 1..=ICON_ARC_STEPS {
        let t = i as f32 / ICON_ARC_STEPS as f32;
        let theta = theta1 + t * delta;
        let ct = theta.cos();
        let st = theta.sin();
        let pt = (
            cos_phi * rx * ct - sin_phi * ry * st + cx,
            sin_phi * rx * ct + cos_phi * ry * st + cy,
        );
        out.push((prev, pt));
        prev = pt;
    }
}

/// Tab-bar strip at the bottom of a TabNavigator. Renders
/// `tab_count` evenly-spaced "tab buttons" with the active one
/// highlighted. The button hit-region is handled by the host's
/// pointer pipeline when wired; for now this is visual only.
fn paint_tab_bar(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    active_tab: usize,
    tab_count: usize,
    bar_bg_override: Option<[f32; 4]>,
    rects: &mut Vec<RectInstance>,
) {
    use crate::node::TAB_BAR_HEIGHT;
    let bar_y = y + h - TAB_BAR_HEIGHT;
    // Bar background — author override beats the neutral gray
    // default. The override comes from the navigator's
    // `bar_style` (set via `.tab_bar_style(...)`).
    let bar_bg = bar_bg_override.unwrap_or([0.96, 0.96, 0.97, 1.0]);
    rects.push(RectInstance {
        rect: [x, bar_y, w, TAB_BAR_HEIGHT],
        bg: srgb_rgba_to_linear(bar_bg),
        corner_radius: [0.0; 4],
        border_color: srgb_rgba_to_linear([0.86, 0.86, 0.88, 1.0]),
        border_width: 1.0,
        rotation: 0.0,
        shadow_blur: 0.0,
        ..no_gradient_fields()
    });
    if tab_count == 0 {
        return;
    }
    let tab_w = w / tab_count as f32;
    let active_w = tab_w * 0.6;
    let active_h = 4.0;
    let active_x = x + active_tab as f32 * tab_w + (tab_w - active_w) * 0.5;
    let active_y = bar_y + 4.0;
    rects.push(RectInstance {
        rect: [active_x, active_y, active_w, active_h],
        bg: srgb_rgba_to_linear([0.0, 0x7a as f32 / 255.0, 1.0, 1.0]),
        corner_radius: [active_h * 0.5; 4],
        border_color: [0.0; 4],
        border_width: 0.0,
        rotation: 0.0,
        shadow_blur: 0.0,
        ..no_gradient_fields()
    });
}

/// "Not supported in this simulator" panel for Graphics.
/// A striped warning-colored box with a horizontal caption stripe
/// across the middle; authors immediately see *what* would have
/// rendered.
fn paint_unsupported(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    _label: &'static str,
    rects: &mut Vec<RectInstance>,
) {
    rects.push(RectInstance {
        rect: [x, y, w, h],
        bg: srgb_rgba_to_linear([0.99, 0.95, 0.86, 1.0]),
        corner_radius: [6.0; 4],
        border_color: srgb_rgba_to_linear([0.88, 0.78, 0.45, 1.0]),
        border_width: 1.0,
        rotation: 0.0,
        shadow_blur: 0.0,
        ..no_gradient_fields()
    });
    // Horizontal accent stripe.
    let stripe_h = 3.0_f32;
    rects.push(RectInstance {
        rect: [
            x + 12.0,
            y + (h - stripe_h) * 0.5,
            (w - 24.0).max(0.0),
            stripe_h,
        ],
        bg: srgb_rgba_to_linear([0.78, 0.62, 0.20, 0.55]),
        corner_radius: [stripe_h * 0.5; 4],
        border_color: [0.0; 4],
        border_width: 0.0,
        rotation: 0.0,
        shadow_blur: 0.0,
        ..no_gradient_fields()
    });
}

thread_local! {
    /// First-frame `Instant`. Used as the epoch for caret blink
    /// phase math so the blink rhythm is stable across the
    /// session. Lazily initialized on first frame.
    static RENDER_EPOCH: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// `true` if a blinking caret should be visible at `now`.
/// On for the first half of [`CARET_BLINK_PERIOD_SEC`], off for
/// the second half. All focused inputs share the same phase.
/// How far a single-line input's text scrolls left so its caret stays in
/// view: kept from the last frame while the caret is visible, moved just
/// enough when it leaves the content box, and never past the text's end.
/// An unfocused input shows its start, as a browser's does after blur.
/// `caret_x` is the caret's x from the content box's left edge before
/// scrolling, `line_w` the text's width and `room` the content box's.
fn input_scroll(edit: &crate::text_edit::EditState, focused: bool, caret_x: f32, line_w: f32, room: f32) -> f32 {
    let max = (line_w + TEXT_INPUT_CARET_WIDTH - room).max(0.0);
    let mut scroll = if focused { edit.scroll_x.get() } else { 0.0 };
    if focused {
        if caret_x - scroll > room - TEXT_INPUT_CARET_WIDTH {
            scroll = caret_x - room + TEXT_INPUT_CARET_WIDTH;
        }
        if caret_x - scroll < 0.0 {
            scroll = caret_x;
        }
    }
    let scroll = scroll.clamp(0.0, max);
    edit.scroll_x.set(scroll);
    scroll
}

/// How far a text area's lines scroll up inside its content box: where
/// the wheel or a drag left them (`EditState::scroll_y`, moved by the
/// host's scroll chain), moved just enough to show the caret's line when
/// the caret or the text changed since the field was last drawn (typing,
/// an arrow key, a selection dragged past the edge), and never past the
/// last line, so text that shrinks or a box that grows scrolls back. A
/// still caret leaves the scroll alone: a wheel can scroll it out of
/// sight, as in a browser's `<textarea>`. `caret` is the buffer's
/// `[x, line top, line height]`, `lines_h` the lines' height and `room`
/// the content box's.
fn area_scroll(
    edit: &crate::text_edit::EditState,
    focused: bool,
    value_len: usize,
    caret: [f32; 3],
    lines_h: f32,
    room: f32,
) -> f32 {
    let max = crate::text_field::text_area_overflow(lines_h, room);
    let mut scroll = edit.scroll_y.get();
    let drawn = Some((edit.caret, value_len));
    if focused && edit.caret_drawn.replace(drawn) != drawn {
        let [_, top, h] = caret;
        if top + h - scroll > room {
            scroll = top + h - room;
        }
        if top - scroll < 0.0 {
            scroll = top;
        }
    }
    let scroll = scroll.clamp(0.0, max);
    edit.scroll_y.set(scroll);
    scroll
}

/// Record part of the active selection in `backend.drawn_selection`:
/// its highlight rects, and the caret at its start and end where this
/// node holds them (all in window coordinates). An end outside `room`
/// (the node's visible box) is scrolled out of sight: it gets no handle
/// and can't be taken. With the selection made by touch, each end in
/// sight draws its handle.
fn record_selection(
    backend: &WgpuBackend,
    skin: &dyn crate::painter::Painter,
    highlight: impl Iterator<Item = (f32, f32, f32, f32)>,
    start: Option<[f32; 3]>,
    end: Option<[f32; 3]>,
    room: (f32, f32, f32, f32),
    rects: &mut Vec<RectInstance>,
) {
    use crate::touch_select::SelectionEnd;
    let mut drawn = backend.drawn_selection.get();
    for rect in highlight {
        drawn.include(rect);
    }
    let in_sight = |c: [f32; 3]| {
        let (x, y) = crate::touch_select::caret_mid(c);
        x >= room.0 - 0.5 && x <= room.0 + room.2 + 0.5 && y >= room.1 && y <= room.1 + room.3
    };
    let handles = backend.touch_handles.get();
    let mut color = skin.text_selection_color();
    color[3] = 1.0;
    for (which, caret) in [(SelectionEnd::Start, start), (SelectionEnd::End, end)] {
        let Some(c) = caret.filter(|c| in_sight(*c)) else { continue };
        match which {
            SelectionEnd::Start => drawn.start = Some(c),
            SelectionEnd::End => drawn.end = Some(c),
        }
        if handles {
            skin.paint_selection_handle(c, which, color, rects);
        }
    }
    backend.drawn_selection.set(drawn);
}

fn caret_blink_visible(now: Instant) -> bool {
    let epoch = render_epoch(now);
    let phase = now.duration_since(epoch).as_secs_f32() % CARET_BLINK_PERIOD_SEC;
    phase < CARET_BLINK_PERIOD_SEC * 0.5
}

/// When the caret next turns on or off: the next half-period boundary
/// of the blink after `now`.
pub(crate) fn next_caret_flip(now: Instant) -> Instant {
    let half = CARET_BLINK_PERIOD_SEC * 0.5;
    let epoch = render_epoch(now);
    let secs = now.duration_since(epoch).as_secs_f32();
    let next = ((secs / half).floor() + 1.0) * half;
    epoch + std::time::Duration::from_secs_f32(next)
}

/// Spinner rotation phase in `[0.0, 1.0)`. Shared epoch with the
/// caret blink so the two stay in lockstep across the session.
fn spinner_phase(now: Instant) -> f32 {
    let epoch = render_epoch(now);
    let secs = now.duration_since(epoch).as_secs_f32();
    (secs / ACTIVITY_INDICATOR_SPIN_PERIOD_SEC).fract()
}

/// Lazily initialize and return the render epoch. The first frame
/// rendered seeds it; all later calls return the same instant so
/// time-based phase math stays stable.
fn render_epoch(now: Instant) -> Instant {
    RENDER_EPOCH.with(|e| match e.get() {
        Some(t) => t,
        None => {
            e.set(Some(now));
            now
        }
    })
}

// ---------------------------------------------------------------------------
// Image decode + upload
// ---------------------------------------------------------------------------

/// Upload straight-alpha sRGB RGBA pixels to a GPU texture and build
/// the bind group the `ImagePipeline` samples it with. A bitmap larger
/// than the device's texture limit is downscaled to fit (aspect kept) —
/// creating the oversized texture would be a wgpu validation error.
fn upload_image(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &crate::image_pipeline::ImagePipeline,
    rgba: &image::RgbaImage,
) -> ImageEntry {
    let max = device.limits().max_texture_dimension_2d;
    let resized;
    let decoded = if rgba.width() > max || rgba.height() > max {
        let k = max as f64 / rgba.width().max(rgba.height()) as f64;
        resized = image::imageops::resize(
            rgba,
            ((rgba.width() as f64 * k) as u32).max(1),
            ((rgba.height() as f64 * k) as u32).max(1),
            image::imageops::FilterType::Triangle,
        );
        &resized
    } else {
        rgba
    };
    let (w, h) = decoded.dimensions();

    // Plain `Rgba8Unorm`, not `Rgba8UnormSrgb`: the decoded bytes are
    // sRGB and the target stores sRGB numbers as-is, so sampling must
    // hand them over unchanged. An sRGB texture would decode them to
    // linear on sample and the image would draw darker than on web.
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("image-texture"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    write_image_pixels(queue, &texture, decoded);
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("image-texture-bg"),
        layout: &pipeline.texture_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&pipeline.sampler),
            },
        ],
    });
    ImageEntry {
        texture,
        view,
        bind_group,
        size: (w, h),
        last_used: 0,
        source: std::rc::Weak::new(),
        decode_id: 0,
    }
}

/// Write `rgba` over the whole of `texture`, which is exactly its size.
fn write_image_pixels(queue: &wgpu::Queue, texture: &wgpu::Texture, rgba: &image::RgbaImage) {
    let (w, h) = rgba.dimensions();
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba.as_raw(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * w),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
}

#[cfg(test)]
mod place_anchored_tests {
    use super::place_anchored;
    use runtime_shared::primitives::portal::{
        AnchoredPlacer, ElementAlign, ElementSide, ViewportRect, ANCHOR_EDGE_GAP,
    };
    use runtime_shared::EdgeInsets;
    use std::cell::Cell;

    /// Without the shared placer the GPU backend neither flipped nor clamped:
    /// a dropdown low in the window ran off the bottom, and collision insets
    /// had nothing to apply to.
    #[test]
    fn regression_gpu_anchored_overlay_flips_inside_collision_insets() {
        let viewport = (800.0, 600.0);
        let trigger = ViewportRect { x: 10.0, y: 500.0, width: 100.0, height: 20.0 };
        let placer = |insets| {
            Cell::new(
                AnchoredPlacer::new(ElementSide::Below, ElementAlign::Start, 0.0, ANCHOR_EDGE_GAP)
                    .with_collision_insets(insets),
            )
        };
        let bare = place_anchored(&placer(EdgeInsets::ZERO), trigger, (100.0, 60.0), viewport);
        assert_eq!(bare, (10.0, 520.0), "fits below the trigger in the bare window");
        let bar = EdgeInsets { bottom: 57.0, ..EdgeInsets::ZERO };
        let over = place_anchored(&placer(bar), trigger, (100.0, 60.0), viewport);
        assert_eq!(over, (10.0, 440.0), "flips above a sticky bar");
        let tall = place_anchored(&placer(EdgeInsets::ZERO), trigger, (100.0, 200.0), viewport);
        assert_eq!(tall, (10.0, 300.0), "flips above the window edge too");
    }
}

#[cfg(test)]
mod fit_image_tests {
    use super::fit_image;
    use runtime_shared::{ObjectFit, ObjectPosition};

    // Cover + Top keeps the image's top edge: the UVs start at v = 0 and
    // show the top half of a square image in a 2:1 box (T-25's
    // "background_position: top" on the GPU backend).
    #[test]
    fn cover_top_keeps_the_top_edge() {
        let (rect, uv) = fit_image(ObjectFit::Cover, ObjectPosition::Top, (5.0, 5.0, 100.0, 50.0), (200, 200));
        assert_eq!(rect, [5.0, 5.0, 100.0, 50.0]);
        assert_eq!(uv, [0.0, 0.0, 1.0, 0.5]);
        let (_, uv) = fit_image(ObjectFit::Cover, ObjectPosition::BottomRight, (0.0, 0.0, 100.0, 50.0), (200, 200));
        assert_eq!(uv, [0.0, 0.5, 1.0, 0.5]);
    }

    // Contain + Left puts the quad at the box's left edge (offset by the
    // box origin); Right at its right edge.
    #[test]
    fn contain_left_and_right_move_the_quad() {
        let (rect, uv) = fit_image(ObjectFit::Contain, ObjectPosition::Left, (10.0, 0.0, 100.0, 50.0), (200, 200));
        assert_eq!(rect, [10.0, 0.0, 50.0, 50.0]);
        assert_eq!(uv, [0.0, 0.0, 1.0, 1.0]);
        let (rect, _) = fit_image(ObjectFit::Contain, ObjectPosition::Right, (10.0, 0.0, 100.0, 50.0), (200, 200));
        assert_eq!(rect, [60.0, 0.0, 50.0, 50.0]);
    }

    // The centred branches give what the shared math gives for Center, so
    // the old path and the positioned path can't drift apart.
    #[test]
    fn fit_image_center_matches_the_shared_rect() {
        let boxes = [(0.0, 0.0, 100.0, 50.0), (3.0, 7.0, 50.0, 100.0), (0.0, 0.0, 64.0, 64.0)];
        let naturals = [(200, 200), (200, 100), (30, 90)];
        for fit in [ObjectFit::Fill, ObjectFit::Contain, ObjectFit::Cover] {
            for b in boxes {
                for n in naturals {
                    let old = fit_image(fit, ObjectPosition::Center, b, n);
                    let shared = super::fit_image_positioned(fit, ObjectPosition::Center, b, n);
                    for i in 0..4 {
                        assert!((old.0[i] - shared.0[i]).abs() < 1e-4, "{fit:?} {b:?} {n:?} rect");
                        assert!((old.1[i] - shared.1[i]).abs() < 1e-4, "{fit:?} {b:?} {n:?} uv");
                    }
                }
            }
        }
    }

    // Fill stretches: quad = box, UVs full — regardless of aspect mismatch.
    #[test]
    fn fill_stretches_to_box() {
        let (rect, uv) = fit_image(ObjectFit::Fill, ObjectPosition::Center, (10.0, 20.0, 100.0, 50.0), (200, 200));
        assert_eq!(rect, [10.0, 20.0, 100.0, 50.0]);
        assert_eq!(uv, [0.0, 0.0, 1.0, 1.0]);
    }

    // Contain fits a square image into a wide box: the quad shrinks to the
    // box height (the limiting axis) and centers horizontally; UVs stay full.
    #[test]
    fn contain_letterboxes_square_in_wide_box() {
        let (rect, uv) = fit_image(ObjectFit::Contain, ObjectPosition::Center, (0.0, 0.0, 100.0, 50.0), (200, 200));
        // scale = min(100/200, 50/200) = 0.25 → 50×50 quad, centered in 100 wide.
        assert_eq!(rect, [25.0, 0.0, 50.0, 50.0]);
        assert_eq!(uv, [0.0, 0.0, 1.0, 1.0]);
    }

    // Cover fills a wide box with a square image by cropping top/bottom:
    // quad = box, UV height shrinks to box_aspect/image_aspect, centered.
    #[test]
    fn cover_crops_square_into_wide_box() {
        let (rect, uv) = fit_image(ObjectFit::Cover, ObjectPosition::Center, (0.0, 0.0, 100.0, 50.0), (200, 200));
        assert_eq!(rect, [0.0, 0.0, 100.0, 50.0]);
        // image_aspect = 1.0, box_aspect = 2.0 → image is taller → crop vertically.
        // vis = image_aspect/box_aspect = 0.5, v0 = 0.25.
        assert_eq!(uv, [0.0, 0.25, 1.0, 0.5]);
    }

    // Cover with a wide image in a tall box crops left/right instead.
    #[test]
    fn cover_crops_wide_image_into_tall_box() {
        let (rect, uv) = fit_image(ObjectFit::Cover, ObjectPosition::Center, (0.0, 0.0, 50.0, 100.0), (200, 100));
        assert_eq!(rect, [0.0, 0.0, 50.0, 100.0]);
        // image_aspect = 2.0, box_aspect = 0.5 → image wider → crop horizontally.
        // vis = box_aspect/image_aspect = 0.25, u0 = 0.375.
        assert_eq!(uv, [0.375, 0.0, 0.25, 1.0]);
    }

    // A degenerate 0-px natural dimension falls back to Fill (no divide-by-zero).
    #[test]
    fn zero_natural_size_falls_back_to_fill() {
        let (rect, uv) = fit_image(ObjectFit::Contain, ObjectPosition::Center, (0.0, 0.0, 100.0, 50.0), (0, 0));
        assert_eq!(rect, [0.0, 0.0, 100.0, 50.0]);
        assert_eq!(uv, [0.0, 0.0, 1.0, 1.0]);
    }
}

#[cfg(test)]
mod scrollbar_tests {
    use super::{scrollbar_thumbs, text_area_thumb, SCROLLBAR_INSET, SCROLLBAR_MIN_THUMB, SCROLLBAR_WIDTH};

    /// #3277: a text area's thumb runs along its frame, sized to the
    /// share of its lines in view, at the top unscrolled and at the
    /// bottom once its last line is; none while its lines fit.
    #[test]
    fn text_area_thumb_tracks_its_lines() {
        // A 60 px field with 50 px of room (5 px padding each side) and
        // 150 px of lines: 100 px to scroll.
        let frame = (10.0, 20.0, 200.0, 60.0);
        assert!(text_area_thumb(frame, 50.0, 40.0, 0.0).is_empty(), "lines that fit draw no thumb");
        assert!(
            text_area_thumb(frame, 50.0, 50.4, 0.0).is_empty(),
            "lines a rounded box cut by under half a pixel fit"
        );
        let top = text_area_thumb(frame, 50.0, 150.0, 0.0);
        let [x, y, w, h] = top[0];
        assert_eq!((x, w), (10.0 + 200.0 - SCROLLBAR_WIDTH - SCROLLBAR_INSET, SCROLLBAR_WIDTH));
        assert_eq!(y, 20.0, "unscrolled, at the top");
        assert_eq!(h, (60.0 * 60.0 / 160.0_f32).max(SCROLLBAR_MIN_THUMB));
        let bottom = text_area_thumb(frame, 50.0, 150.0, 100.0)[0];
        assert!((bottom[1] + bottom[3] - 80.0).abs() < 0.01, "scrolled to the end, at the bottom: {bottom:?}");
    }
    use runtime_shared::ScrollAxis;

    const FRAME: (f32, f32, f32, f32) = (10.0, 20.0, 100.0, 100.0);

    /// A two-axis scroller overflowing on both axes paints two thumbs:
    /// a vertical one on the trailing edge tracking `offset_y` and a
    /// horizontal one on the bottom edge tracking `offset_x`.
    #[test]
    fn two_axis_scroller_paints_a_thumb_per_axis() {
        // 400×200 content in a 100×100 frame, scrolled halfway on both.
        let thumbs = scrollbar_thumbs(ScrollAxis::Both, FRAME, (400.0, 200.0), (150.0, 50.0));
        assert_eq!(thumbs.len(), 2, "one thumb per scrolling axis: {thumbs:?}");
        let edge = |extent: f32| extent - SCROLLBAR_WIDTH - SCROLLBAR_INSET;

        // Vertical: visible fraction 1/2 → 50 long, halfway along 50 of travel.
        let v = thumbs[0];
        assert_eq!(v, [10.0 + edge(100.0), 20.0 + 25.0, SCROLLBAR_WIDTH, 50.0]);

        // Horizontal: visible fraction 1/4 → 25 long (or the floor),
        // halfway along the remaining travel.
        let len = 25.0_f32.max(SCROLLBAR_MIN_THUMB);
        let h = thumbs[1];
        assert_eq!(h, [10.0 + (100.0 - len) * 0.5, 20.0 + edge(100.0), len, SCROLLBAR_WIDTH]);
    }

    /// Each axis's thumb is painted only when the content overflows on
    /// that axis, and a single-axis scroller never paints the cross
    /// axis's thumb even when its content overflows there.
    #[test]
    fn thumbs_follow_the_scrolling_axes_and_overflow() {
        let overflow_y_only = scrollbar_thumbs(ScrollAxis::Both, FRAME, (100.0, 300.0), (0.0, 0.0));
        assert_eq!(overflow_y_only.len(), 1);
        assert_eq!(overflow_y_only[0][2], SCROLLBAR_WIDTH, "the vertical thumb");

        let vertical = scrollbar_thumbs(ScrollAxis::Vertical, FRAME, (300.0, 300.0), (0.0, 0.0));
        assert_eq!(vertical.len(), 1);
        assert_eq!(vertical[0][2], SCROLLBAR_WIDTH, "only the vertical thumb");

        let horizontal = scrollbar_thumbs(ScrollAxis::Horizontal, FRAME, (300.0, 300.0), (0.0, 0.0));
        assert_eq!(horizontal.len(), 1);
        assert_eq!(horizontal[0][3], SCROLLBAR_WIDTH, "only the horizontal thumb");

        assert!(scrollbar_thumbs(ScrollAxis::Both, FRAME, (100.0, 100.0), (0.0, 0.0)).is_empty());
    }
}

#[cfg(test)]
mod target_format_tests {
    use super::target_format;
    use wgpu::TextureFormat as F;

    /// Bug: the macOS, iOS, web, Windows and Linux hosts picked the sRGB
    /// swapchain format, so the GPU re-encoded the renderer's sRGB
    /// numbers and every rect drew lighter than on web.
    #[test]
    fn regression_hosts_picked_srgb_surface_format() {
        assert_eq!(target_format(&[F::Bgra8UnormSrgb, F::Bgra8Unorm]), Some(F::Bgra8Unorm));
        assert_eq!(target_format(&[F::Rgba8Unorm, F::Rgba8UnormSrgb]), Some(F::Rgba8Unorm));
        assert_eq!(target_format(&[F::Bgra8UnormSrgb]), Some(F::Bgra8UnormSrgb));
        assert_eq!(target_format(&[]), None);
    }
}

/// The most extra layout passes one frame runs for its virtualizers: a
/// measured row changes the window, the new rows are measured, and that
/// settles; a list that is still moving after this many finishes on the
/// next frame.
const VIRTUALIZER_LAYOUT_PASSES: usize = 4;

/// Lay out the mounted tree for one frame against the logical
/// `viewport`, as [`Renderer::render`] does before it draws: no GPU
/// needed, so a test can run a frame's layout on its own.
///
/// Virtualizers mount the rows near their viewport before layout and read
/// the result back after it; a change (a row measured, a re-window) is
/// laid out again before anything is drawn, so no row is painted at its
/// estimate. `virtual_grid`s do the same with their cells (a new viewport
/// re-windows them before the frame draws). The passes converge: one
/// changes nothing once sizes and the window are stable. Then the
/// scroll-end watchers are sampled and the
/// `on_layout` subscribers whose view changed size are told
/// (`crate::layout_subs`), and the work queued for after the next layout
/// pass runs (`runtime_shared::after_layout`).
///
/// Call with `backend` unborrowed: rows mount and author callbacks run
/// from here.
pub fn lay_out(backend: &Rc<RefCell<crate::WgpuBackend>>, viewport: [f32; 2]) {
    let _t = crate::phase_timer::PhaseTimer::start("frame_lay_out");
    {
        let _t = crate::phase_timer::PhaseTimer::start("virtualizer_before_layout");
        crate::virtualizer::before_layout(backend);
    }
    {
        let _t = crate::phase_timer::PhaseTimer::start("virtual_grid_before_layout");
        crate::virtual_grid::before_layout(backend);
    }
    layout_pass(backend, viewport);
    for _ in 0..VIRTUALIZER_LAYOUT_PASSES {
        let more = {
            let _t = crate::phase_timer::PhaseTimer::start("virtualizer_after_layout");
            crate::virtualizer::after_layout(backend)
        };
        let more = {
            let _t = crate::phase_timer::PhaseTimer::start("virtual_grid_after_layout");
            crate::virtual_grid::after_layout(backend)
        } || more;
        if !more {
            break;
        }
        layout_pass(backend, viewport);
    }
    crate::scroll_end::sample(backend);
    crate::layout_subs::fire(backend);
    // `LifecycleOps::after_next_layout_pass`: work that waited for these
    // frames (a navigator's scroll restore), with the backend unborrowed.
    runtime_shared::after_layout::run_queued();
}

/// Run the frame's layout ([`lay_out`]) now if the tree changed since the
/// last one, at the viewport that one used. A no-op with nothing to lay
/// out, or no viewport yet. Returns whether it laid out.
///
/// Geometry the Robot reads comes from the last layout, and a windowed
/// shell lays out only when it draws a frame. A window the OS reports
/// covered draws none (its surface answers `Occluded`), so a node added or
/// a text changed after the window was covered kept its old frame, zero
/// for a new one, while a `screenshot`, which draws offscreen, showed it
/// (#3510). Robot verbs call this first, as a browser lays out before
/// answering a geometry read.
pub fn lay_out_if_stale(backend: &Rc<RefCell<crate::WgpuBackend>>) -> bool {
    let viewport = {
        let Ok(b) = backend.try_borrow() else { return false };
        let (Some(viewport), Some(root)) = (b.layout_viewport, b.root()) else { return false };
        let stale = |n: &WgpuNode| b.layout.is_dirty(n.borrow().layout);
        if !stale(&root) && !collect_overlays(&root).iter().any(stale) {
            return false;
        }
        viewport
    };
    lay_out(backend, viewport);
    true
}

/// Lay out the tree against the logical viewport: the root, then every
/// overlay subtree against the full viewport, then the sticky positions
/// and text shaping that read the result.
fn layout_pass(rc: &Rc<RefCell<crate::WgpuBackend>>, viewport: [f32; 2]) {
    let root = rc.borrow().root();
    if let Some(root) = root.as_ref() {
        let _t = crate::phase_timer::PhaseTimer::start("layout_pass");
        let mut backend = rc.borrow_mut();
        // Texts created since the last pass are shaped once, now their
        // style has set their size and face (`TextStore::shape_pending`).
        {
            let backend_ref: &mut crate::WgpuBackend = &mut backend;
            backend_ref.text.borrow_mut().shape_pending(&mut backend_ref.font_system.borrow_mut());
        }
        backend.layout_viewport = Some(viewport);
        let root_layout = root.borrow().layout;
        {
            let _t = crate::phase_timer::PhaseTimer::start("layout_compute");
            backend.layout.compute(root_layout, viewport[0], viewport[1]);
        }
        let overlays = collect_overlays(root);
        for overlay in &overlays {
            let id = overlay.borrow().layout;
            backend.layout.compute(id, viewport[0], viewport[1]);
        }
        // Refresh cached natural-y values for every
        // `Position::Sticky` child now that Taffy has settled
        // on this frame's frames. Without this step, the
        // walker reads stale natural-y values after a tree
        // rebuild (branch swap, hot patch, screen push) and
        // pins to the wrong place — most visibly when the
        // user scrolls a freshly-mounted screen for the first
        // time. Mirrors iOS's `refresh_layout_positions`
        // call at the end of its layout pass. Cheap; the
        // sticky registry is tiny by construction.
        let backend_ref: &mut crate::WgpuBackend = &mut backend;
        crate::sticky::refresh_layout_positions(
            &mut backend_ref.sticky_registry,
            &backend_ref.layout,
        );
        let _t = crate::phase_timer::PhaseTimer::start("shape_text_to_layout");
        backend_ref.shape_text_to_layout();
    }
}

#[cfg(test)]
mod clip_tests {
    use super::{narrow_clip, padding_box_clip};

    /// A full-bleed child (the docs page's scroll view inside the
    /// raised content card) keeps the card's rounded corners: its
    /// clip's corners are the card's, so it takes their radii.
    #[test]
    fn full_bleed_child_inherits_the_rounded_corners() {
        let card = padding_box_clip((10.0, 10.0, 200.0, 100.0), [1.0; 4], [12.0; 4]);
        assert_eq!(card, ((11.0, 11.0, 198.0, 98.0), [11.0; 4]));
        let scroller = narrow_clip(card, (11.0, 11.0, 198.0, 98.0), [0.0; 4]);
        assert_eq!(scroller, card);
    }

    /// A child inset from the card on every side keeps its own
    /// (square) corners: none of the card's rounding reaches it.
    #[test]
    fn inset_child_keeps_its_own_corners() {
        let card = ((0.0, 0.0, 200.0, 100.0), [12.0; 4]);
        let inner = narrow_clip(card, (20.0, 20.0, 50.0, 50.0), [0.0; 4]);
        assert_eq!(inner, ((20.0, 20.0, 50.0, 50.0), [0.0; 4]));
    }
}

#[cfg(test)]
mod path_segments_tests {
    use super::path_segments;

    fn assert_same(a: &str, b: &str) {
        let (sa, sb) = (path_segments(a), path_segments(b));
        assert_eq!(sa.len(), sb.len(), "segment count: {a:?} vs {b:?}");
        for (x, y) in sa.iter().zip(&sb) {
            let close = |p: (f32, f32), q: (f32, f32)| (p.0 - q.0).abs() < 1e-3 && (p.1 - q.1).abs() < 1e-3;
            assert!(close(x.0, y.0) && close(x.1, y.1), "{x:?} vs {y:?}");
        }
    }

    /// The reader stopped at the first `s`, so a filled brand mark
    /// (Qwen's uses four) drew as a sliver on the GPU host (#3288).
    /// Each `s` reflects the previous cubic's second control point, so
    /// it reads exactly as the `c` it abbreviates.
    #[test]
    fn regression_smooth_cubic_is_read_not_dropped() {
        // c1 of each `s` = cursor + (cursor - previous c2), relative.
        assert_same(
            "M10 10 c5 -5 15 -5 20 0 s15 5 20 0 s10 -10 5 -12 z",
            "M10 10 c5 -5 15 -5 20 0 c5 5 15 5 20 0 c5 -5 10 -10 5 -12 z",
        );
        // Absolute `S`, and an implicit repeat of it.
        assert_same(
            "M0 0 C0 10 10 10 10 0 S20 -10 20 0 30 10 30 0",
            "M0 0 C0 10 10 10 10 0 C10 -10 20 -10 20 0 C20 10 30 10 30 0",
        );
    }

    /// With no cubic before it, an `S`'s first control point is the
    /// current point; a quadratic before it does not count.
    #[test]
    fn smooth_cubic_without_a_previous_cubic_starts_at_the_cursor() {
        assert_same("M0 0 L10 0 S20 10 30 0", "M0 0 L10 0 C10 0 20 10 30 0");
        assert_same("M0 0 Q5 5 10 0 S20 10 30 0", "M0 0 Q5 5 10 0 C10 0 20 10 30 0");
    }

    #[test]
    fn regression_smooth_quadratic_is_read_not_dropped() {
        assert_same("M0 0 Q5 10 10 0 T20 0 t10 0", "M0 0 Q5 10 10 0 Q15 -10 20 0 Q25 10 30 0");
        // No quadratic before it: the control point is the cursor (a line).
        assert_same("M0 0 L10 0 T20 0", "M0 0 L10 0 Q10 0 20 0");
        // A cubic before it does not count either.
        assert_same("M0 0 C0 5 5 5 10 0 T20 0", "M0 0 C0 5 5 5 10 0 Q10 0 20 0");
    }
}
