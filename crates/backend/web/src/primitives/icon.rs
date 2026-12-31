//! The `icon` primitive — inline `<svg>` with `<path>` children.
//!
//! Each icon renders as a self-contained SVG element sized via CSS
//! (defaults to `1em` so it scales with surrounding text). Color is
//! inherited via `currentColor` unless an explicit color is set.
//!
//! ## Stroke animation
//!
//! Uses the classic SVG dash trick: set `stroke-dasharray` to the
//! total path length, then animate `stroke-dashoffset` from that
//! length (nothing visible) to 0 (fully drawn). CSS transitions
//! handle the interpolation — smooth, hardware-accelerated, zero JS.
//!
//! The caps are round, so a dash that only touches the path still draws a dot
//! there. [`DRAWN_DASH`] and [`dash_offset`] keep every dash off both ends of
//! a line that hasn't started.

// `css_num`, not `f32: Display` — a bare `{}` on an f32 reinstates core's
// ~12-15 KB flt2dec float formatter in every bundle (see css::css_num).
use css::css_num;
use runtime_shared::primitives::icon::{FillRule, IconData};
use runtime_shared::{Color, Easing};
use web_glue::JsCast;
use web_glue::dom::Node;

use crate::WebBackend;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

/// The dash of a path whose stroke progress is set: the whole path, and a gap
/// of twice that. With an equal gap the next dash starts at the path's end
/// while nothing is drawn.
const DRAWN_DASH: &str = "1 2";
/// The dash offset at progress 0. Past 1, so the dash ends short of the path.
const UNDRAWN_OFFSET: f32 = 1.01;

/// The `stroke-dashoffset` that shows `progress` (0 to 1) of a path.
fn dash_offset(progress: f32) -> f32 {
    if progress <= 0.0 { UNDRAWN_OFFSET } else { 1.0 - runtime_shared::num::clamp_f32(progress, 0.0, 1.0) }
}

pub(crate) fn create(b: &mut WebBackend, data: &IconData, color: Option<&Color>) -> Node {
    let (vw, vh) = data.view_box;
    // Hydration adoption: if the cursor is on a matching `<svg>`, reuse
    // it. The SSR backend emits the same `<svg viewBox> <path d>` tree,
    // so the SSR content is correct as-is; we just hand it back and
    // skip rebuilding the children. `_skip_subtree` advances the
    // cursor PAST the icon (not into its `<path>` children) because
    // the scene never enters an icon's internals.
    if let Some(el) = b.hydrate_next_skip_subtree("svg") {
        return el.unchecked_into::<Node>();
    }
    let svg = b
        .doc
        .create_element_ns(Some(SVG_NS), "svg")
        .expect("create_element_ns svg failed");

    let view_box = format!("0 0 {} {}", vw, vh);
    let _ = svg.set_attribute("viewBox", &view_box);
    let _ = svg.set_attribute("xmlns", SVG_NS);
    // Size with em so icon scales with font-size context.
    let _ = svg.set_attribute("width", "1em");
    let _ = svg.set_attribute("height", "1em");
    // A block box, never an inline glyph on a line box — see css::ICON_STYLE.
    let _ = svg.set_attribute("style", css::ICON_STYLE);

    let fill_rule_str = match data.fill_rule {
        FillRule::NonZero => "nonzero",
        FillRule::EvenOdd => "evenodd",
    };

    // The colour SSR writes for the same icon (`css::color_value_css`).
    let icon_color = color.map(css::color_value_css).unwrap_or("currentColor");

    // Set the active paint on the <svg> element — SVG presentation
    // attributes cascade to child <path>s. Filled icons paint the
    // interior with the color and disable the stroke; outlined icons
    // (the default) stroke the outline and leave the interior empty.
    // `update_color` keys off which one is "none" to know which to
    // rewrite on a color change.
    if data.filled {
        let _ = svg.set_attribute("fill", icon_color);
        let _ = svg.set_attribute("stroke", "none");
    } else {
        let _ = svg.set_attribute("fill", "none");
        let _ = svg.set_attribute("stroke", icon_color);
        let _ = svg.set_attribute("stroke-width", "2");
        let _ = svg.set_attribute("stroke-linecap", "round");
        let _ = svg.set_attribute("stroke-linejoin", "round");
    }

    for path_d in data.paths {
        let path = b
            .doc
            .create_element_ns(Some(SVG_NS), "path")
            .expect("create_element_ns path failed");
        let _ = path.set_attribute("d", path_d);
        let _ = path.set_attribute("fill-rule", fill_rule_str);
        // Set pathLength="1" so stroke-dasharray/offset work in
        // normalized 0–1 space regardless of actual path geometry.
        let _ = path.set_attribute("pathLength", "1");
        // Default: fully drawn (dasharray covers full length, offset 0).
        let _ = path.set_attribute("stroke-dasharray", "1");
        let _ = path.set_attribute("stroke-dashoffset", "0");
        let _ = svg.append_child(&path);
    }

    let node: Node = svg.unchecked_into();
    // If we got here during hydration it's because the cursor was on a
    // non-`<svg>` (or hydration wasn't on at all). Register this fresh
    // node as a remount root so `insert` swaps it for the stale SSR
    // node and resumes adoption past it.
    b.hydrate_note_fresh(&node);
    node
}

/// Swap the icon geometry in place: update the viewBox, re-pick fill-vs-stroke
/// for the new `filled` flag (preserving the live paint color), and replace the
/// `<path>` children from the new data. Mirrors `create`'s path-building.
pub(crate) fn update_data(b: &WebBackend, node: &Node, data: &IconData) {
    let Ok(svg) = node.clone().dyn_into::<web_glue::dom::Element>() else { return };
    let (vw, vh) = data.view_box;
    let _ = svg.set_attribute("viewBox", &format!("0 0 {} {}", vw, vh));

    // Preserve whatever color is live (the `.color()` Effect may have set it).
    let is_filled_now = svg.get_attribute("stroke").as_deref() == Some("none");
    let color = if is_filled_now { svg.get_attribute("fill") } else { svg.get_attribute("stroke") }
        .unwrap_or_else(|| "currentColor".to_string());
    if data.filled {
        let _ = svg.set_attribute("fill", &color);
        let _ = svg.set_attribute("stroke", "none");
    } else {
        let _ = svg.set_attribute("fill", "none");
        let _ = svg.set_attribute("stroke", &color);
        let _ = svg.set_attribute("stroke-width", "2");
        let _ = svg.set_attribute("stroke-linecap", "round");
        let _ = svg.set_attribute("stroke-linejoin", "round");
    }

    // Replace the path children.
    while let Some(child) = svg.first_child() {
        let _ = svg.remove_child(&child);
    }
    let fill_rule_str = match data.fill_rule {
        FillRule::NonZero => "nonzero",
        FillRule::EvenOdd => "evenodd",
    };
    for path_d in data.paths {
        let Ok(path) = b.doc.create_element_ns(Some(SVG_NS), "path") else { continue };
        let _ = path.set_attribute("d", path_d);
        let _ = path.set_attribute("fill-rule", fill_rule_str);
        let _ = path.set_attribute("pathLength", "1");
        let _ = path.set_attribute("stroke-dasharray", "1");
        let _ = path.set_attribute("stroke-dashoffset", "0");
        let _ = svg.append_child(&path);
    }
}

pub(crate) fn update_color(node: &Node, color: &Color) {
    if let Ok(el) = node.clone().dyn_into::<web_glue::dom::Element>() {
        // A filled icon set `stroke="none"` at create time, so the live
        // paint is `fill`; an outlined icon set `fill="none"`. Rewrite
        // whichever one is active so reactive `.color()` works for both.
        let is_filled = el.get_attribute("stroke").as_deref() == Some("none");
        let color = css::color_value_css(color);
        if is_filled {
            let _ = el.set_attribute("fill", color);
        } else {
            let _ = el.set_attribute("stroke", color);
        }
    }
}

/// Set stroke progress immediately (no transition).
/// progress: 0.0 = nothing drawn, 1.0 = fully drawn.
pub(crate) fn update_stroke(node: &Node, progress: f32) {
    let offset_str = format!("{}", css_num(dash_offset(progress)));

    if let Ok(svg) = node.clone().dyn_into::<web_glue::dom::Element>() {
        // Apply to all <path> children by iterating child nodes.
        // Remove any transition so the snap is instant.
        let child = svg.first_element_child();
        let mut current = child;
        while let Some(el) = current {
            let _ = el.set_attribute("stroke-dasharray", DRAWN_DASH);
            let _ = el.set_attribute("stroke-dashoffset", &offset_str);
            let _ = el.set_attribute("style", "transition:none");
            current = el.next_element_sibling();
        }
    }
}

/// Animate stroke from→to over duration with easing.
pub(crate) fn animate_stroke(
    node: &Node,
    from: f32,
    to: f32,
    duration_ms: u32,
    easing: Easing,
    infinite: bool,
) {
    let from_str = format!("{}", css_num(dash_offset(from)));
    let to_str = format!("{}", css_num(dash_offset(to)));

    if let Ok(svg) = node.clone().dyn_into::<web_glue::dom::Element>() {
        let child = svg.first_element_child();
        let mut current = child;
        while let Some(el) = current {
            let _ = el.set_attribute("stroke-dasharray", DRAWN_DASH);
            if infinite {
                // CSS keyframes can't be inlined per-element, so we
                // use the transition + transitionend approach: set
                // stroke-dashoffset and use a CSS transition with
                // iteration. (A truly infinite version would need a
                // transitionend listener to flip the offset back —
                // backends that support true infinite (iOS/Android)
                // handle it natively, web's approximation is below.)
                let _ = el.set_attribute("stroke-dashoffset", &from_str);
                let _ = el.set_attribute("style", &format!(
                    "transition: stroke-dashoffset {}ms {}; stroke-dashoffset: {};",
                    duration_ms, css::easing_css(easing), to_str,
                ));
                // For true infinite, we'd need a transitionend listener.
                // Acceptable approximation: CSS animation property with
                // generated keyframe. For now, play once — backends that
                // support true infinite (iOS/Android) handle it natively.
                // Web gets one pass; full CSS keyframe injection is a
                // future enhancement.
            } else {
                // Single-shot: snap to from, then transition to to.
                let _ = el.set_attribute("stroke-dashoffset", &from_str);
                let _ = el.set_attribute("style", "transition:none");
                let _ = el.get_bounding_client_rect();
                let transition = format!(
                    "stroke-dashoffset {}ms {}",
                    duration_ms, css::easing_css(easing),
                );
                let _ = el.set_attribute("style", &format!("transition:{}", transition));
                let _ = el.set_attribute("stroke-dashoffset", &to_str);
            }
            current = el.next_element_sibling();
        }
    }
}


#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    /// An icon with one path, as [`create`] writes it.
    fn icon() -> (Node, web_glue::dom::Element) {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let svg = doc.create_element_ns(Some(SVG_NS), "svg").unwrap();
        let path = doc.create_element_ns(Some(SVG_NS), "path").unwrap();
        for (name, value) in [("d", "M2 2L20 20"), ("pathLength", "1"), ("stroke-dasharray", "1"), ("stroke-dashoffset", "0")] {
            path.set_attribute(name, value).unwrap();
        }
        svg.append_child(&path).unwrap();
        (svg.unchecked_into(), path)
    }

    /// Whether a dash covers or touches `at`, a point 0 to 1 along the path.
    /// A round cap draws a dot for a dash that only touches the path.
    fn inked(path: &web_glue::dom::Element, at: f32) -> bool {
        let number = |s: &str| s.trim().parse::<f32>().unwrap();
        let dashes = path.get_attribute("stroke-dasharray").unwrap();
        let mut dashes = dashes.split([' ', ',']).map(number);
        let on = dashes.next().unwrap();
        let every = on + dashes.next().unwrap_or(on);
        let offset = number(&path.get_attribute("stroke-dashoffset").unwrap());
        let into = (at + offset).rem_euclid(every);
        into <= on || into == every
    }

    /// The end of the path had a dot until the line was some way along (#4408).
    #[wasm_bindgen_test]
    fn regression_an_undrawn_stroke_leaves_no_dot_at_either_end() {
        let (svg, path) = icon();
        update_stroke(&svg, 0.0);
        assert!(!inked(&path, 0.0), "a dot at the start");
        assert!(!inked(&path, 1.0), "a dot at the end");

        update_stroke(&svg, 0.5);
        assert!(inked(&path, 0.0) && inked(&path, 0.49));
        assert!(!inked(&path, 0.51) && !inked(&path, 1.0));

        update_stroke(&svg, 1.0);
        assert!(inked(&path, 0.0) && inked(&path, 0.5) && inked(&path, 1.0));

        let (svg, path) = icon();
        animate_stroke(&svg, 0.0, 0.0, 100, Easing::Linear, false);
        assert!(!inked(&path, 0.0) && !inked(&path, 1.0), "a dot before the line starts");
        animate_stroke(&svg, 0.0, 1.0, 100, Easing::Linear, false);
        assert!(inked(&path, 0.0) && inked(&path, 1.0));
    }
}
