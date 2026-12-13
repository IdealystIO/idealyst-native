//! Pre-resolve `StyleRules` into render-friendly values.
//!
//! `StyleRules` is shaped for the framework's needs — `Tokenized<T>`,
//! `Length` enums, `Color` as a string. The renderer wants concrete
//! f32 px sizes and `[f32; 4]` RGBA. We cache that projection on each
//! node so the per-frame walk is cheap (just read fields).

use runtime_shared::{
    BorderStyle, Color, FontFamily, FontStyle, FontWeight, Gradient, GradientKind, Length, ObjectFit,
    RadialExtent, StyleRules, TextAlign, TextTransform, Tokenized, Transform,
};

/// Render-time projection of a node's style. Default = "no painted
/// background, no border, fully opaque, no rounding."
#[derive(Clone, Debug)]
pub struct RenderStyle {
    pub background: Option<[f32; 4]>,
    pub color: [f32; 4], // text color; default is black

    /// Per-corner radius in px. `[tl, tr, br, bl]`.
    pub corner_radius: [f32; 4],
    /// Per-side border width in px. `[top, right, bottom, left]`.
    pub border_width: [f32; 4],
    /// Per-side border color. Defaults to transparent if unset.
    pub border_color: [[f32; 4]; 4],
    /// Line pattern for every side (`StyleRules::border_style`, `None`
    /// → solid). Dashed / dotted borders are staged as extra mark
    /// instances by `border_marks`; the shader's ring only draws solid.
    pub border_style: BorderStyle,

    pub font_size: f32,
    pub opacity: f32,

    /// How an `image`'s bitmap fits its box (CSS `object-fit`). The
    /// renderer adjusts the textured quad's rect (Contain) or UVs (Cover)
    /// against the image's natural size; `Fill` stretches to the box. The
    /// framework-wide default is `Contain`.
    pub object_fit: ObjectFit,

    /// Resolved drop shadow, if the author set `shadow: ...` on the
    /// node. The renderer emits a shadow rect instance underneath
    /// the node's main rect via the `shadow_blur > 0` path on the
    /// rounded-rect pipeline. `offset` is `(x, y)`; `blur` controls
    /// the falloff width; `color` is the shadow's RGBA in sRGB.
    pub shadow: Option<ResolvedShadow>,

    /// Resolved background gradient (linear or radial). Replaces
    /// the solid `background` fill when present — the rect shader
    /// gates on `gradient_kind` and uses the gradient stops instead.
    /// Capped at four stops; stylesheets with more truncate at
    /// resolve time (sufficient for the welcome page's
    /// 4-stop sun-glare; widen if a future design needs more).
    pub gradient: Option<ResolvedGradient>,

    /// Static transform from the stylesheet's `transform: [...]`
    /// list. Resolved into a (translate, scale, rotation) triple —
    /// `TranslateX` / `TranslateY` accumulate in `translate`,
    /// `Scale` / `ScaleXY` multiply into `scale`, `Rotate` degrees add
    /// into `rotate`. The renderer resolves the translate's percents
    /// against the box's actual size at stage time. Skew is dropped.
    ///
    /// Composes with the framework's animation system: the renderer
    /// reads these AND `AnimatedOverrides.translate_* / scale_* /
    /// rotate_z` per frame, then combines (static first, then animation
    /// on top — matching iOS's `CGAffineTransform` baking order).
    pub static_translate: runtime_shared::StaticTranslate,
    pub static_scale: [f32; 2],
    /// Clockwise degrees; the renderer turns the node's whole subtree
    /// by it around the node's centre.
    pub static_rotate: f32,

    /// Resolved font family name. `None` keeps the renderer's
    /// fallback (the generic `Family::SansSerif`). `Some(name)`
    /// is passed to `Attrs::family(Family::Name(...))`. For
    /// [`FontFamily::Typeface`] this is the typeface's
    /// `family_name`; the framework registers the font bytes via
    /// `register_asset` before the first `apply_style` references
    /// the family, so the font database resolves it by name.
    pub font_family: Option<String>,
    pub font_weight: FontWeight,
    pub font_style: FontStyle,
    pub text_align: TextAlign,
    /// `line_height` in px; `None` is `normal` (the face's own).
    pub line_height: Option<f32>,
    /// `letter_spacing` in px.
    pub letter_spacing: f32,
    pub text_transform: TextTransform,
    /// `overflow: hidden`: children are clipped to the padding box.
    pub overflow_hidden: bool,
}

/// Backend-resolved counterpart of [`runtime_shared::Gradient`].
///
/// The shader supports up to five stops; entries past
/// `stop_count` carry the last real stop's color repeated so the
/// interpolation degenerates safely without a per-fragment branch.
/// Five stops is exactly what the welcome's sun-glare needs (core
/// → warm corona → halo → faint halo → transparent edge); fewer
/// would force truncation of the transparent fade-out and leave a
/// visible warm ring at the disc's edge.
///
/// The cap also lands at WebGPU's `maxVertexAttributes = 16`
/// minimum — extending past 5 stops would require switching the
/// gradient data to a storage buffer (vertex attribute count is
/// already saturated by the existing rect / border / 5-stop
/// fields).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ResolvedGradient {
    pub kind: ResolvedGradientKind,
    /// Stop colors as sRGB `[r, g, b, a]`. Slots `stop_count..5` hold
    /// the last real stop's color (or transparent if there are zero
    /// stops, which the resolver filters out).
    pub stops: [[f32; 4]; 5],
    /// Stop offsets in `0..=1`. Slots `stop_count..5` hold `1.0` so
    /// the shader's bracket search lands on `stop[stop_count - 1]`
    /// for every `t` past the last real stop.
    pub stop_offsets: [f32; 5],
    /// Number of real stops the author declared. `1..=5`.
    pub stop_count: u8,
}

/// Render-side projection of `GradientKind`. Radial bakes in the
/// resolved `(center, radius)` so the shader doesn't need access
/// to `RadialExtent` or the multiplier; the resolver does that math
/// in rect-fraction space (0..1 across the box).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ResolvedGradientKind {
    /// Direction of the gradient axis (unit vector pointing the way
    /// stops INCREASE), in rect-fraction space. For CSS-style
    /// `angle_deg`: `(sin θ, -cos θ)` so `0deg = bottom→top`,
    /// `90deg = left→right`.
    Linear { direction: [f32; 2] },
    /// Center in rect-fraction (0..=1), elliptical radii in the
    /// same space. The stop at offset 1.0 sits on the ellipse
    /// `(p.x-cx)²/rx² + (p.y-cy)²/ry² = 1`. For `ClosestSide`
    /// the radii are `(min(cx, 1-cx), min(cy, 1-cy)) * multiplier`;
    /// `FarthestCorner` picks the max corner distance.
    Radial { center: [f32; 2], radii: [f32; 2] },
}

/// Backend-resolved counterpart of `runtime_shared::Shadow` —
/// hex strings parsed to RGBA, no `Tokenized` indirection so the
/// renderer can read it on the hot path.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ResolvedShadow {
    pub offset: [f32; 2],
    pub blur: f32,
    pub color: [f32; 4],
}

/// The size, in px, the engine draws text, and a text field's line, whose
/// style sets no `font_size`. The OS text size scales it from here
/// (`StyleOps::unstyled_font_size`, and `unstyled_input_font_size`, which
/// keeps its default of the same size).
pub const UNSTYLED_FONT_SIZE: f32 = 14.0;

impl Default for RenderStyle {
    fn default() -> Self {
        Self {
            background: None,
            color: [0.0, 0.0, 0.0, 1.0],
            corner_radius: [0.0; 4],
            border_width: [0.0; 4],
            border_color: [[0.0, 0.0, 0.0, 0.0]; 4],
            border_style: BorderStyle::Solid,
            font_size: UNSTYLED_FONT_SIZE,
            opacity: 1.0,
            object_fit: ObjectFit::Contain,
            shadow: None,
            gradient: None,
            static_translate: Default::default(),
            static_scale: [1.0, 1.0],
            static_rotate: 0.0,
            font_family: None,
            font_weight: FontWeight::Normal,
            font_style: FontStyle::Normal,
            text_align: TextAlign::Left,
            line_height: None,
            letter_spacing: 0.0,
            text_transform: TextTransform::None,
            overflow_hidden: false,
        }
    }
}

impl RenderStyle {
    /// Project from the framework's `StyleRules`. `apply_style` hands over
    /// the node's full merged rules every time (state overlays included), so
    /// a property they leave unset was dropped, not "unchanged": it goes back
    /// to [`RenderStyle::default`], the value of a node with no style, the
    /// way a class swap resets it on web.
    pub fn apply(&mut self, rules: &StyleRules) {
        *self = Self::default();

        // `.resolve()` subscribes the enclosing apply-style Effect to
        // the per-token signal for each referenced token. Token swaps
        // re-fire only nodes that touched the changed token.
        if let Some(bg) = rules.background.as_ref() {
            self.background = Some(parse_color(&bg.resolve()));
        }
        if let Some(c) = rules.color.as_ref() {
            self.color = parse_color(&c.resolve());
        }
        if let Some(fs) = rules.font_size.as_ref() {
            if let Length::Px(px) = fs.resolve() {
                self.font_size = px;
            }
        }
        // Font family / weight / style — passed through to the text
        // shaper. `FontFamily::Typeface` resolves to the typeface's
        // family_name (the framework has called `register_asset` for
        // each face's bytes by the time this style applies, so
        // the font database can resolve the name).
        if let Some(fam) = rules.font_family.as_ref() {
            self.font_family = Some(match fam {
                FontFamily::System(name) => name.clone(),
                FontFamily::Typeface(t) => t.family_name.to_string(),
            });
        }
        if let Some(w) = rules.font_weight.as_ref() {
            self.font_weight = *w;
        }
        if let Some(s) = rules.font_style.as_ref() {
            self.font_style = *s;
        }
        if let Some(fit) = rules.object_fit {
            self.object_fit = fit;
        }
        // `Left` is the renderer's natural, not a stated left
        // (`text::text_align_to_buffer`), so right-to-left text keeps its start.
        self.text_align = rules.text_align.unwrap_or(TextAlign::Left);
        self.line_height = rules.line_height.as_ref().map(|lh| lh.resolve());
        self.letter_spacing = rules.letter_spacing.as_ref().map_or(0.0, |ls| ls.resolve());
        self.text_transform = rules.text_transform.unwrap_or_default();
        self.overflow_hidden = rules.overflow == Some(runtime_shared::Overflow::Hidden);
        if let Some(o) = rules.opacity.as_ref() {
            self.opacity = o.resolve();
        }

        // Border radius: per-corner. Percent is interpreted at draw
        // time against the rect's min(width, height) — but the MVP
        // shader only handles px, so we collapse percent to 0 for
        // now and revisit when we add percent support.
        self.corner_radius[0] = px(rules.border_top_left_radius.as_ref());
        self.corner_radius[1] = px(rules.border_top_right_radius.as_ref());
        self.corner_radius[2] = px(rules.border_bottom_right_radius.as_ref());
        self.corner_radius[3] = px(rules.border_bottom_left_radius.as_ref());

        // Border widths.
        self.border_width = [
            &rules.border_top_width,
            &rules.border_right_width,
            &rules.border_bottom_width,
            &rules.border_left_width,
        ]
        .map(|w| w.as_ref().map(|t| t.resolve()).unwrap_or(0.0));

        if let Some(c) = rules.border_top_color.as_ref() {
            self.border_color[0] = parse_color(&c.resolve());
        }
        if let Some(c) = rules.border_right_color.as_ref() {
            self.border_color[1] = parse_color(&c.resolve());
        }
        if let Some(c) = rules.border_bottom_color.as_ref() {
            self.border_color[2] = parse_color(&c.resolve());
        }
        if let Some(c) = rules.border_left_color.as_ref() {
            self.border_color[3] = parse_color(&c.resolve());
        }
        if let Some(bs) = rules.border_style {
            self.border_style = bs;
        }

        // Drop shadow — author sets `Shadow { x, y, blur, color }`
        // on the rules; we project to RGBA + concrete f32s so the
        // renderer can stage a shadow rect instance without
        // touching the framework's `Tokenized` types on the hot
        // path.
        self.shadow = rules.shadow.as_ref().map(|sh| ResolvedShadow {
            offset: [sh.x, sh.y],
            blur: sh.blur,
            color: parse_color(&sh.color.resolve()),
        });

        // Background gradient. Resolved into rect-fraction-space so
        // the shader's per-fragment math doesn't need the pixel
        // size — clamp / project happens in 0..1 across the box.
        self.gradient = rules.background_gradient.as_ref().and_then(resolve_gradient);

        // Static transform — `TranslateX(50%)` etc. from the
        // stylesheet. Translates add up, percents resolved against the
        // box's pixel size at stage time (the box hasn't been laid out
        // yet here); `Scale` / `ScaleXY` multiply into
        // the per-axis scale; `Rotate` degrees add up. Skew is dropped.
        if let Some(transforms) = rules.transform.as_ref() {
            self.static_translate = runtime_shared::StaticTranslate::of(Some(transforms));
            for t in transforms {
                match t {
                    // Summed above.
                    Transform::TranslateX(_) | Transform::TranslateY(_) => {}
                    Transform::Scale(v) => {
                        self.static_scale[0] *= v;
                        self.static_scale[1] *= v;
                    }
                    Transform::ScaleXY { x, y } => {
                        self.static_scale[0] *= x;
                        self.static_scale[1] *= y;
                    }
                    Transform::Rotate(deg) => self.static_rotate += deg,
                    Transform::SkewX(_) | Transform::SkewY(_) => {}
                }
            }
        }
    }
}

/// A node's static transform (`RenderStyle::static_translate`,
/// `static_scale`, `static_rotate`): what `transform_transition` tweens
/// from and to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticTransform {
    pub translate: runtime_shared::StaticTranslate,
    pub scale: [f32; 2],
    pub rotate: f32,
}

impl StaticTransform {
    pub fn of(render: &RenderStyle) -> Self {
        StaticTransform { translate: render.static_translate, scale: render.static_scale, rotate: render.static_rotate }
    }

    /// The transform `t` of the way from `self` to `to`: each part
    /// linearly, a translate's px and percent apart (an axis one side
    /// leaves unstated is zero there), degrees as numbers, as CSS
    /// interpolates matching transform lists.
    pub fn lerp(self, to: Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let axis = |a: Option<runtime_shared::AxisTranslate>, b: Option<runtime_shared::AxisTranslate>| {
            if a.is_none() && b.is_none() {
                return None;
            }
            let (a, b) = (a.unwrap_or_default(), b.unwrap_or_default());
            Some(runtime_shared::AxisTranslate { px: mix(a.px, b.px), percent: mix(a.percent, b.percent) })
        };
        StaticTransform {
            translate: runtime_shared::StaticTranslate {
                x: axis(self.translate.x, to.translate.x),
                y: axis(self.translate.y, to.translate.y),
            },
            scale: [mix(self.scale[0], to.scale[0]), mix(self.scale[1], to.scale[1])],
            rotate: mix(self.rotate, to.rotate),
        }
    }
}

/// Project a framework `Gradient` into the renderer's
/// [`ResolvedGradient`]. Returns `None` for degenerate inputs
/// (zero stops) — the caller should treat that as "no gradient,
/// fall back to the solid `background` color."
fn resolve_gradient(g: &Gradient) -> Option<ResolvedGradient> {
    if g.stops.is_empty() {
        return None;
    }
    // Cap at 5 stops. Truncation is silent — the shader can't bind
    // more stop slots than its layout declares. Most natural
    // gradients (linear vignettes, radial bloom) use 2-5 stops;
    // five covers the welcome's sun-glare exactly. Overflow past
    // five is an authoring concern, and the shader's vertex
    // attribute count is at WebGPU's portable minimum here.
    let n = g.stops.len().min(5);
    let mut stops = [[0.0_f32; 4]; 5];
    let mut offsets = [1.0_f32; 5];
    for (i, s) in g.stops.iter().take(n).enumerate() {
        stops[i] = parse_color(&s.color.resolve());
        offsets[i] = s.offset.clamp(0.0, 1.0);
    }
    // Pad trailing slots with the last real color. The shader uses
    // `t > offsets[i]` ladders to pick the bracket — when `t` lands
    // past the last real stop, both endpoints of the mix are the
    // same color and the result is constant. Skips a per-fragment
    // `count` branch.
    if n < 5 {
        let last = stops[n - 1];
        for slot in stops.iter_mut().skip(n) {
            *slot = last;
        }
    }
    let kind = match &g.kind {
        GradientKind::Linear { angle_deg } => {
            // CSS convention: 0deg = bottom→top. Direction vector
            // points the way stops INCREASE.
            let theta = angle_deg.to_radians();
            let dx = theta.sin();
            let dy = -theta.cos();
            ResolvedGradientKind::Linear {
                direction: [dx, dy],
            }
        }
        GradientKind::Radial {
            center,
            radius,
            extent,
        } => {
            let (cx, cy) = *center;
            // Reference distance in rect-fraction space. For
            // `ClosestSide` the reference is the closest edge
            // midpoint distance from `center`; for `FarthestCorner`
            // it's the farthest corner. Both are computed independent
            // of the rect's pixel aspect, so the gradient ends up
            // elliptical on non-square boxes — matches CSS's default
            // (`radial-gradient` without explicit `ellipse` keyword
            // collapses to circle for square boxes; the welcome's
            // sun-glare wrapper carries `aspect_ratio: 1.0` so the
            // distinction doesn't matter visually there).
            let (rx_base, ry_base) = match extent {
                RadialExtent::ClosestSide => (cx.min(1.0 - cx), cy.min(1.0 - cy)),
                RadialExtent::FarthestCorner => {
                    let dx = cx.max(1.0 - cx);
                    let dy = cy.max(1.0 - cy);
                    // Farthest corner: pythagorean distance from
                    // center to the farthest corner of the unit box,
                    // applied to both axes (gives a circle in rect-
                    // fraction space).
                    let d = (dx * dx + dy * dy).sqrt();
                    (d, d)
                }
            };
            ResolvedGradientKind::Radial {
                center: [cx, cy],
                radii: [rx_base * radius, ry_base * radius],
            }
        }
    };
    Some(ResolvedGradient {
        kind,
        stops,
        stop_offsets: offsets,
        stop_count: n as u8,
    })
}

fn px(t: Option<&Tokenized<Length>>) -> f32 {
    match t.map(|x| x.resolve()) {
        Some(Length::Px(v)) => v,
        // Resolved before the box is known; the painter clamps. See
        // `Length::FULL_RADIUS_FALLBACK_PX`.
        Some(Length::Full) => Length::FULL_RADIUS_FALLBACK_PX,
        _ => 0.0,
    }
}

/// Best-effort CSS color parse. Delegates to `runtime_shared::color`;
/// unknown strings render as opaque magenta so missing-color bugs are
/// visible at a glance (vs. silently rendering black like the
/// platform backends, where the surrounding CSS class still
/// produces correct output).
pub fn parse_color(c: &Color) -> [f32; 4] {
    const MAGENTA: [f32; 4] = [1.0, 0.0, 1.0, 1.0];
    runtime_shared::color::parse(&c.0)
        .map(|c| c.to_srgb_f32())
        .unwrap_or(MAGENTA)
}

// Identity conversion. The wgpu sim swapchain runs in a non-sRGB
// format (see `crates/gpu-backend/host/winit/src/gpu.rs`) so the GPU blend
// equation operates on raw sRGB-numbers — same posture as
// CAGradientLayer / CSS / standard UI compositors. We keep the
// `srgb_rgba_to_linear` name (rather than removing 27 call sites)
// because the function still has SEMANTIC meaning: "convert the
// stylesheet's sRGB value into whatever colorspace the swapchain
// expects." When the swapchain is non-sRGB and we want naive
// alpha blending, that conversion is identity. If the renderer is
// ever ported to a target that mandates a linear pipeline, this
// becomes the natural single place to re-enable the gamma decode.
pub use runtime_shared::color::srgb_channel_to_linear;
pub fn srgb_rgba_to_linear(c: [f32; 4]) -> [f32; 4] {
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::{GradientStop, Shadow};

    fn glow() -> StyleRules {
        StyleRules {
            shadow: Some(Shadow { x: 0.0, y: 2.0, blur: 12.0, color: Color::from("#ff00ff").into() }),
            background_gradient: Some(Gradient {
                kind: GradientKind::Linear { angle_deg: 90.0 },
                stops: vec![
                    GradientStop { offset: 0.0, color: Color::from("#000000").into() },
                    GradientStop { offset: 1.0, color: Color::from("#ffffff").into() },
                ],
            }),
            ..Default::default()
        }
    }

    /// `apply` receives the node's full merged rules every time, so a
    /// shadow or gradient missing from them means the style dropped it —
    /// a hover glow leaving. The merge used to keep the previous value
    /// for these two fields like the keep-previous ones, so the GPU
    /// backends went on painting a shadow / gradient the style removed.
    #[test]
    fn regression_dropping_shadow_or_gradient_clears_it() {
        let mut style = RenderStyle::default();
        style.apply(&glow());
        assert!(style.shadow.is_some() && style.gradient.is_some());

        style.apply(&StyleRules::default());
        assert!(style.shadow.is_none(), "a dropped shadow must stop painting");
        assert!(style.gradient.is_none(), "a dropped gradient must stop painting");
    }

    #[test]
    fn a_shadow_resolves_its_literal_color() {
        let mut style = RenderStyle::default();
        style.apply(&glow());
        let sh = style.shadow.expect("shadow");
        assert_eq!(sh.color, parse_color(&Color::from("#ff00ff")));
        assert_eq!((sh.offset, sh.blur), ([0.0, 2.0], 12.0));
    }

    /// Regression: `RenderStyle::apply` kept the last `text_align` when a style
    /// dropped it, so a `Field(text_align)` going back to `Natural` or a variant
    /// without an alignment stayed where it was. `Left` is what the renderer
    /// treats as natural (see `text::text_align_to_buffer`).
    #[test]
    fn regression_gpu_removed_text_align_keeps_alignment() {
        let mut style = RenderStyle::default();
        style.apply(&StyleRules { text_align: Some(TextAlign::Right), ..Default::default() });
        assert_eq!(style.text_align, TextAlign::Right);
        style.apply(&StyleRules::default());
        assert_eq!(style.text_align, TextAlign::Left, "a dropped alignment goes back to natural");
    }
}
