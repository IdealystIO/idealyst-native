//! Gradient stops for native gradient primitives that mix straight alpha.
//!
//! CSS Images 4 interpolates gradient stops in sRGB with **premultiplied**
//! alpha: a `transparent` stop (rgba 0,0,0,0) adds coverage and no colour,
//! so `transparent → #3366cc` is `#3366cc` fading in. `CAGradientLayer`,
//! Android's `GradientDrawable` and GDI+'s preset blend mix the straight
//! (un-premultiplied) channels instead, which pulls that fade toward the
//! transparent stop's black: its middle draws grey where the browser draws
//! a lighter blue.
//!
//! [`css_stops`] rewrites a gradient's stops so that straight-alpha
//! interpolation between the rewritten stops paints what CSS paints for the
//! original ones:
//!
//! - **A stop with alpha 0** takes the rgb of the neighbour on each side,
//!   still at alpha 0. Between an alpha-0 stop and a colour, premultiplied
//!   mixing keeps the colour constant while alpha ramps; a straight mix with
//!   both ends carrying that colour does exactly the same. When the two
//!   neighbours differ, the stop becomes two stops at the same offset (a
//!   hard edge nobody can see, since alpha is 0 there). Exact.
//! - **A segment between two different non-zero alphas** with different
//!   colours has a curved straight-colour path under premultiplied mixing
//!   (the colour weight is `f·a1 / ((1-f)·a0 + f·a1)`). It is split at
//!   extra stops placed on that exact curve until the straight-alpha chords
//!   stay within [`TOLERANCE`] of it, in premultiplied units.
//! - **Everything else** (equal alphas, equal colours) already interpolates
//!   identically either way and is copied.
//!
//! Every rewritten stop lies on the CSS premultiplied path, so a backend
//! that already mixes premultiplied (GSK, Direct2D) paints the same pixels
//! from the rewritten list as from the authored one: the rewrite is safe on
//! any backend, which is what lets every native backend feed every gradient
//! through it (CLAUDE.md §7).
//!
//! Backends keep the **authored** stops (what `AnimProp::GradientStopColor`
//! indexes) and rebuild the rewritten list whenever one changes; see
//! [`GradientStops`].

/// One resolved stop: `(offset, straight sRGB [r, g, b, a])`, every channel
/// in `0..=1`.
pub type SrgbStop = (f32, [f32; 4]);

/// Largest gap, in premultiplied 0..=1 units, between the CSS colour and a
/// straight-alpha chord of the rewritten stops. A quarter of one 8-bit step:
/// below anything an 8-bit surface can show.
pub const TOLERANCE: f32 = 0.25 / 255.0;

/// How many times a segment may be halved while chasing [`TOLERANCE`].
/// Halving is adaptive, so only the steep end of a segment goes deep: a
/// 0.02 → 1.0 alpha segment settles at about a dozen stops. The cap bounds a
/// pathological input (alpha 0.0001) at `2^8` pieces.
const MAX_DEPTH: u32 = 8;

/// Rewrite `stops` so straight-alpha interpolation reproduces CSS
/// premultiplied interpolation. `stops` are the authored stops in any
/// order; the result is sorted by offset (a stable sort, so equal offsets
/// keep their authored order and hard stops survive).
pub fn css_stops(stops: &[SrgbStop]) -> Vec<SrgbStop> {
    let mut sorted: Vec<SrgbStop> = stops.to_vec();
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if sorted.len() < 2 {
        return sorted;
    }
    let mut out: Vec<SrgbStop> = Vec::with_capacity(sorted.len() * 2);
    for pair in sorted.windows(2) {
        let (o0, c0) = pair[0];
        let (o1, c1) = pair[1];
        // An alpha-0 end borrows the other end's rgb, so the straight mix
        // holds the colour still while alpha ramps (what premultiplied does).
        let s = if c0[3] <= 0.0 && c1[3] > 0.0 { [c1[0], c1[1], c1[2], 0.0] } else { c0 };
        let e = if c1[3] <= 0.0 && c0[3] > 0.0 { [c0[0], c0[1], c0[2], 0.0] } else { c1 };
        push(&mut out, (o0, s));
        if o1 > o0 && s[3] > 0.0 && e[3] > 0.0 && s[3] != e[3] && s[..3] != e[..3] {
            subdivide(&mut out, (o0, s), (o1, e), 0);
        }
        push(&mut out, (o1, e));
    }
    out
}

/// The straight sRGB colour CSS paints at `t` along `stops` (authored, any
/// order): mix premultiplied, then un-premultiply. Outside the first/last
/// stop the end colour holds. `[0, 0, 0, 0]` with no stops.
pub fn css_color_at(stops: &[SrgbStop], t: f32) -> [f32; 4] {
    let mut sorted: Vec<SrgbStop> = stops.to_vec();
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    unpremultiply(premultiplied_at(&sorted, t))
}

/// `n >= 2` colours sampled at even spacing from `0.0` to `1.0` along the
/// CSS gradient of `stops`, for a native API that only takes evenly spaced
/// colours (Android's `GradientDrawable.setColors(int[])` before API 29).
/// An alpha-0 sample takes the rgb of the next visible sample (else the
/// previous one), so the straight mix out of it doesn't grey.
pub fn css_uniform_colors(stops: &[SrgbStop], n: usize) -> Vec<[f32; 4]> {
    let n = n.max(2);
    let mut colors: Vec<[f32; 4]> = (0..n).map(|i| css_color_at(stops, i as f32 / (n - 1) as f32)).collect();
    for i in 0..n {
        if colors[i][3] > 0.0 {
            continue;
        }
        let visible = colors[i + 1..].iter().find(|c| c[3] > 0.0).or_else(|| colors[..i].iter().rev().find(|c| c[3] > 0.0));
        if let Some(&[r, g, b, _]) = visible {
            colors[i] = [r, g, b, 0.0];
        }
    }
    colors
}

/// A view's gradient stops as a backend holds them: the authored list that
/// `AnimProp::GradientStopColor(idx)` indexes, and the rewritten list the
/// native primitive paints, rebuilt from the authored one on every change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GradientStops {
    authored: Vec<SrgbStop>,
    painted: Vec<SrgbStop>,
}

impl GradientStops {
    /// `authored` in the order the backend indexes them by.
    pub fn new(authored: Vec<SrgbStop>) -> Self {
        let painted = css_stops(&authored);
        Self { authored, painted }
    }

    /// Overwrite authored stop `idx`'s colour and rebuild the painted list.
    /// `false` (and no change) when `idx` is out of range, which happens when
    /// an author animates a stop the gradient doesn't have.
    pub fn set_color(&mut self, idx: usize, color: [f32; 4]) -> bool {
        let Some(stop) = self.authored.get_mut(idx) else {
            return false;
        };
        stop.1 = color;
        self.painted = css_stops(&self.authored);
        true
    }

    pub fn authored(&self) -> &[SrgbStop] {
        &self.authored
    }

    /// The stops to hand the native gradient primitive.
    pub fn painted(&self) -> &[SrgbStop] {
        &self.painted
    }

    pub fn is_empty(&self) -> bool {
        self.authored.is_empty()
    }
}

fn push(out: &mut Vec<SrgbStop>, stop: SrgbStop) {
    if out.last() != Some(&stop) {
        out.push(stop);
    }
}

fn premultiply(c: [f32; 4]) -> [f32; 4] {
    [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
}

fn unpremultiply(p: [f32; 4]) -> [f32; 4] {
    if p[3] <= 0.0 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]]
}

fn lerp4(a: [f32; 4], b: [f32; 4], f: f32) -> [f32; 4] {
    [0, 1, 2, 3].map(|k| a[k] + (b[k] - a[k]) * f)
}

/// The premultiplied colour CSS paints at `t` along `sorted` stops.
fn premultiplied_at(sorted: &[SrgbStop], t: f32) -> [f32; 4] {
    let (Some(first), Some(last)) = (sorted.first(), sorted.last()) else {
        return [0.0; 4];
    };
    if t <= first.0 {
        return premultiply(first.1);
    }
    if t >= last.0 {
        return premultiply(last.1);
    }
    // The last segment whose start is at or before `t`: at a hard stop
    // (two stops at one offset) the later colour wins, as in CSS.
    let i = sorted.windows(2).rposition(|w| w[0].0 <= t).unwrap_or(0);
    let (o0, c0) = sorted[i];
    let (o1, c1) = sorted[i + 1];
    let f = if o1 > o0 { (t - o0) / (o1 - o0) } else { 1.0 };
    lerp4(premultiply(c0), premultiply(c1), f)
}

/// Push the interior stops of segment `a → b` (both alpha > 0) that keep the
/// straight-alpha chords within [`TOLERANCE`] of the premultiplied path.
/// `a` and `b` themselves are on the path; the caller pushes them.
fn subdivide(out: &mut Vec<SrgbStop>, a: SrgbStop, b: SrgbStop, depth: u32) {
    let (pa, pb) = (premultiply(a.1), premultiply(b.1));
    let at = |f: f32| -> [f32; 4] { lerp4(pa, pb, f) };
    // The chord a → b, mixed straight, against the true path. The quarter
    // points catch the bulge on segments where the midpoint alone is close.
    let off = [0.25f32, 0.5, 0.75]
        .iter()
        .map(|&f| {
            let chord = premultiply(lerp4(a.1, b.1, f));
            let truth = at(f);
            (0..3).map(|k| (chord[k] - truth[k]).abs()).fold(0.0, f32::max)
        })
        .fold(0.0, f32::max);
    if off <= TOLERANCE || depth >= MAX_DEPTH {
        return;
    }
    let mid = (a.0 + (b.0 - a.0) * 0.5, unpremultiply(at(0.5)));
    subdivide(out, a, mid, depth + 1);
    push(out, mid);
    subdivide(out, mid, b, depth + 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRANSPARENT: [f32; 4] = [0.0, 0.0, 0.0, 0.0];

    /// What a straight-alpha primitive (CAGradientLayer, GradientDrawable,
    /// GDI+) paints at `t`: mix the straight channels. Premultiplied out.
    fn straight_at(stops: &[SrgbStop], t: f32) -> [f32; 4] {
        let first = stops[0];
        let last = stops[stops.len() - 1];
        if t <= first.0 {
            return premultiply(first.1);
        }
        if t >= last.0 {
            return premultiply(last.1);
        }
        let i = stops.windows(2).rposition(|w| w[0].0 <= t).unwrap();
        let (o0, c0) = stops[i];
        let (o1, c1) = stops[i + 1];
        let f = if o1 > o0 { (t - o0) / (o1 - o0) } else { 1.0 };
        premultiply(lerp4(c0, c1, f))
    }

    /// The browser's 8-bit pixel over a white page for premultiplied `p`
    /// (source-over: rgb + (1 - a)), as in render-wgpu's
    /// `gradient_css_parity` test.
    fn over_white(p: [f32; 4]) -> [i32; 3] {
        [0, 1, 2].map(|k| ((p[k] + (1.0 - p[3])) * 255.0).round() as i32)
    }

    fn max_gap(a: [f32; 4], b: [f32; 4]) -> f32 {
        (0..4).map(|k| (a[k] - b[k]).abs()).fold(0.0, f32::max)
    }

    /// Sample both paths densely and require the rewritten stops, mixed
    /// straight, to land on CSS's premultiplied path.
    fn assert_matches_css(label: &str, authored: &[SrgbStop]) {
        let mut sorted = authored.to_vec();
        sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let rewritten = css_stops(authored);
        for i in 0..=512 {
            let t = i as f32 / 512.0;
            let css = premultiplied_at(&sorted, t);
            let got = straight_at(&rewritten, t);
            assert!(
                max_gap(css, got) <= TOLERANCE + 1e-5,
                "{label} at t={t}: straight mix of the rewritten stops gives {got:?}, CSS gives {css:?}",
            );
        }
    }

    fn hex(rgb: u32, a: f32) -> [f32; 4] {
        [
            ((rgb >> 16) & 0xff) as f32 / 255.0,
            ((rgb >> 8) & 0xff) as f32 / 255.0,
            (rgb & 0xff) as f32 / 255.0,
            a,
        ]
    }

    /// #2987: `transparent → #3366cc` over white. Chrome draws the middle
    /// rgb(151, 177, 229); a straight mix of the authored stops draws it
    /// about rgb(141, 156, 185) (what macOS's CAGradientLayer measured).
    #[test]
    fn regression_2987_fade_from_transparent_is_not_darkened() {
        let authored = [(0.0, TRANSPARENT), (1.0, hex(0x3366cc, 1.0))];
        assert_matches_css("transparent → #3366cc", &authored);

        let mid = 0.5;
        let css = over_white(premultiplied_at(&authored, mid));
        let naive = over_white(straight_at(&authored, mid));
        assert!(css[2] - naive[2] > 20, "the authored stops mixed straight are the bug: {naive:?} vs {css:?}");
        assert_eq!(over_white(straight_at(&css_stops(&authored), mid)), css);
    }

    /// ade's chat-bottom fade, `transparent → background @0.35 →
    /// background`: the first band must fade straight from the page to the
    /// background, never through a darker grey.
    #[test]
    fn regression_2987_ade_chat_fade_matches_css() {
        let bg = hex(0x1e2430, 1.0);
        let authored = [(0.0, TRANSPARENT), (0.35, bg), (1.0, bg)];
        assert_matches_css("ade fade", &authored);
        // Exact case: only the transparent stop's rgb changes, no extra stops.
        assert_eq!(css_stops(&authored), vec![(0.0, [bg[0], bg[1], bg[2], 0.0]), (0.35, bg), (1.0, bg)]);
    }

    /// A transparent stop between two different colours splits into two
    /// alpha-0 stops at its offset, one carrying each neighbour's rgb.
    #[test]
    fn transparent_between_two_colours_splits_in_place() {
        let red = hex(0xff0000, 1.0);
        let blue = hex(0x0000ff, 1.0);
        let authored = [(0.0, red), (0.5, TRANSPARENT), (1.0, blue)];
        assert_matches_css("red → transparent → blue", &authored);
        assert_eq!(
            css_stops(&authored),
            vec![(0.0, red), (0.5, [1.0, 0.0, 0.0, 0.0]), (0.5, [0.0, 0.0, 1.0, 0.0]), (1.0, blue)],
        );
    }

    /// Two different non-zero alphas with different colours: the exact path
    /// curves, so the rewrite adds stops on it.
    #[test]
    fn half_alpha_stops_match_css() {
        let authored = [(0.0, hex(0xff0000, 1.0)), (1.0, hex(0x0000ff, 0.5))];
        assert_matches_css("red → rgba(0,0,255,0.5)", &authored);
        assert!(css_stops(&authored).len() > 2, "a curved segment needs interior stops");

        assert_matches_css(
            "rgba(255,0,0,0.25) → rgba(0,0,255,1)",
            &[(0.0, hex(0xff0000, 0.25)), (1.0, hex(0x0000ff, 1.0))],
        );
        let steep = [(0.0, hex(0xffffff, 0.02)), (0.4, hex(0x000000, 1.0)), (1.0, hex(0x00ff00, 0.3))];
        assert_matches_css("steep alpha ratio", &steep);
        let n = css_stops(&steep).len();
        assert!(n <= 40, "adaptive split stays small: {n} stops");
    }

    /// Radial gradients share the stop list (offset = fraction of the
    /// radius), so a vignette fading to transparent at the rim is the same
    /// rewrite.
    #[test]
    fn radial_vignette_matches_css() {
        let glow = hex(0xffcc33, 1.0);
        let authored = [(0.0, glow), (0.6, hex(0xffcc33, 0.4)), (1.0, TRANSPARENT)];
        assert_matches_css("radial glow", &authored);
        assert_eq!(css_stops(&authored).last(), Some(&(1.0, [glow[0], glow[1], glow[2], 0.0])));
    }

    /// Equal alphas, or equal colours, already interpolate identically
    /// either way and pass through unchanged.
    #[test]
    fn opaque_and_same_alpha_gradients_pass_through() {
        let opaque = [(0.0, hex(0xff0000, 1.0)), (0.3, hex(0x00ff00, 1.0)), (1.0, hex(0x0000ff, 1.0))];
        assert_eq!(css_stops(&opaque), opaque.to_vec());
        let same_rgb = [(0.0, hex(0x3366cc, 0.2)), (1.0, hex(0x3366cc, 0.9))];
        assert_eq!(css_stops(&same_rgb), same_rgb.to_vec());
    }

    /// A hard stop (two stops at one offset) stays a hard edge.
    #[test]
    fn hard_stops_survive() {
        let red = hex(0xff0000, 1.0);
        let blue = hex(0x0000ff, 1.0);
        let authored = [(0.0, red), (0.5, red), (0.5, blue), (1.0, blue)];
        assert_eq!(css_stops(&authored), authored.to_vec());
        assert_matches_css("hard stop", &authored);
    }

    /// Unsorted input is sorted (stable), single and empty lists pass.
    #[test]
    fn sorting_and_degenerate_lists() {
        let a = hex(0x3366cc, 1.0);
        assert_eq!(css_stops(&[(1.0, a), (0.0, TRANSPARENT)]), vec![(0.0, [a[0], a[1], a[2], 0.0]), (1.0, a)]);
        assert_eq!(css_stops(&[(0.2, a)]), vec![(0.2, a)]);
        assert!(css_stops(&[]).is_empty());
    }

    /// Every rewritten stop lies on the CSS path, so a backend that already
    /// mixes premultiplied (GSK, Direct2D) paints the same from either list.
    #[test]
    fn rewrite_is_a_no_op_under_premultiplied_mixing() {
        let lists: [&[SrgbStop]; 3] = [
            &[(0.0, TRANSPARENT), (1.0, hex(0x3366cc, 1.0))],
            &[(0.0, hex(0xff0000, 1.0)), (0.5, TRANSPARENT), (1.0, hex(0x0000ff, 1.0))],
            &[(0.0, hex(0xff0000, 1.0)), (1.0, hex(0x0000ff, 0.5))],
        ];
        for authored in lists {
            let rewritten = css_stops(authored);
            for i in 0..=256 {
                let t = i as f32 / 256.0;
                let a = premultiplied_at(authored, t);
                let b = premultiplied_at(&rewritten, t);
                assert!(max_gap(a, b) < 1e-5, "t={t}: {a:?} vs {b:?}");
            }
        }
    }

    /// `css_uniform_colors` samples the CSS path, not the authored stops.
    #[test]
    fn uniform_colors_sample_the_css_path() {
        let blue = hex(0x3366cc, 1.0);
        let colors = css_uniform_colors(&[(0.0, TRANSPARENT), (1.0, blue)], 3);
        assert_eq!(colors.len(), 3);
        // The middle sample keeps the colour; only alpha ramps.
        assert!(max_gap(colors[1], [blue[0], blue[1], blue[2], 0.5]) < 1e-6);
        assert_eq!(colors[2], blue);
        // The transparent end carries the colour, not black, so a straight
        // mix toward the next sample doesn't grey.
        assert!(max_gap(colors[0], [blue[0], blue[1], blue[2], 0.0]) < 1e-6, "{:?}", colors[0]);
        let fade_out = css_uniform_colors(&[(0.0, blue), (1.0, TRANSPARENT)], 5);
        assert!(max_gap(fade_out[4], [blue[0], blue[1], blue[2], 0.0]) < 1e-6, "{:?}", fade_out[4]);
    }

    /// `GradientStopColor(idx)` indexes the authored stops: writing stop 0
    /// of `transparent → blue` to opaque red repaints a red → blue ramp,
    /// and the painted list never exposes its extra stops to the index.
    #[test]
    fn animated_stop_override_hits_the_authored_stop() {
        let red = hex(0xff0000, 1.0);
        let blue = hex(0x0000ff, 1.0);
        let mut stops = GradientStops::new(vec![(0.0, hex(0xff0000, 0.0)), (0.5, TRANSPARENT), (1.0, blue)]);
        // Authored 1 is transparent; painted has it split in two.
        assert_eq!(stops.painted().len(), 4);
        assert!(stops.set_color(0, red));
        assert_eq!(stops.authored()[0], (0.0, red));
        assert_eq!(stops.authored().len(), 3);
        assert_eq!(
            stops.painted(),
            &[(0.0, red), (0.5, [1.0, 0.0, 0.0, 0.0]), (0.5, [0.0, 0.0, 1.0, 0.0]), (1.0, blue)],
        );
        // Index 2 is still the authored blue stop, not a painted split.
        assert!(stops.set_color(2, hex(0x00ff00, 0.5)));
        assert_eq!(stops.authored()[2].1, hex(0x00ff00, 0.5));
        assert_eq!(stops.painted().last(), Some(&(1.0, hex(0x00ff00, 0.5))));
        assert!(!stops.set_color(3, red), "out of range is a no-op");
    }
}
