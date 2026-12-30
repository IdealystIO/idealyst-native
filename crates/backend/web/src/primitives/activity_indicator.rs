//! The `activity_indicator` primitive — a `<span>` with a CSS-animated
//! ring. Keyframes are injected once on first creation by
//! `ensure_spinner_keyframes`.

use crate::WebBackend;
use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
use web_glue::JsCast;
use web_glue::dom::Node;

pub(crate) fn create(
    b: &mut WebBackend,
    size: ActivityIndicatorSize,
    color: Option<&runtime_shared::Color>,
) -> Node {
    // Inject the keyframes rule once. Subsequent creations reuse the
    // same rule by checking a flag on the backend.
    b.ensure_spinner_keyframes();

    // Hydration adoption — see `text_input::create` for the rationale.
    let span = if let Some(el) = b.hydrate_next("span") {
        el
    } else {
        let fresh = b
            .doc
            .create_element("span")
            .expect("create_element span failed");
        let node: Node = fresh.clone().unchecked_into();
        b.hydrate_note_fresh(&node);
        fresh
    };
    let diameter = match size {
        ActivityIndicatorSize::Small => 16,
        ActivityIndicatorSize::Large => 36,
    };
    // `css::color_value_css`: the colour goes into the `style` string, where
    // a `;` in it would add declarations.
    let accent = color.map(css::color_value_css).unwrap_or("currentColor");
    // Inline style: thin ring, accent on top, animated rotation.
    // Authors can override via .with_style(...) — these are just
    // defaults so the spinner renders meaningfully without one.
    let style = format!(
        "display: inline-block; width: {d}px; height: {d}px; \
         border: 2px solid transparent; border-top-color: {c}; \
         border-radius: 50%; animation: ui-spin 0.8s linear infinite",
        d = diameter,
        c = accent
    );
    let _ = span.set_attribute("style", &style);
    span.unchecked_into::<Node>()
}

/// Re-color the spinner's arc for a live `color`.
pub(crate) fn update_color(node: &Node, color: Option<&runtime_shared::Color>) {
    if let Ok(el) = node.clone().dyn_into::<web_glue::dom::HtmlElement>() {
        let accent = color.map(css::color_value_css).unwrap_or("currentColor");
        let _ = el.style().set_property("border-top-color", accent);
    }
}

/// Resize the spinner in place when a reactive `size` source fires. Only
/// the `width`/`height` change between sizes (the ring border, color,
/// and animation are size-independent), so we set just those two CSS
/// properties via the style object — leaving the rest of the inline
/// style (and any author `.with_style` override) untouched.
pub(crate) fn update_size(node: &Node, size: ActivityIndicatorSize) {
    if let Ok(el) = node.clone().dyn_into::<web_glue::dom::HtmlElement>() {
        let diameter = match size {
            ActivityIndicatorSize::Small => 16,
            ActivityIndicatorSize::Large => 36,
        };
        let style = el.style();
        let _ = style.set_property("width", &format!("{diameter}px"));
        let _ = style.set_property("height", &format!("{diameter}px"));
    }
}
