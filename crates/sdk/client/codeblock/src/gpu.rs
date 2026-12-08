//! GPU (`render-wgpu`) handler for the `code_block` payload.
//!
//! The GPU backend has no document flow: the portable `<pre>`/span
//! handler's `create_element("pre")` is a plain view there, and views are
//! flex columns, so each token stacked on its own line. The backend's
//! single rich-text node is its styled text (one cosmic-text buffer
//! with a color per run), so the block is one styled-text node, the
//! analogue of the native handlers' attributed-string label.
//!
//! It sits in a horizontal scroll view, as on macOS and iOS: a
//! horizontal scroller measures its content at max-content, so lines
//! keep their authored breaks and long ones scroll rather than wrap.
//! The author's `.with_style` lands on the text node, which is where its
//! font, size, line height and color apply; its padding is then inside
//! the scroll region and scrolls with the text, as the crate's contract
//! asks. A background in that style covers the text's own extent (at
//! least its longest line), not the scroller's full width.

use render_wgpu::{WgpuBackend, WgpuNode};
use runtime_scene::Host;
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::{Color, ScrollAxis, TextRun, TextRunStyle, Tokenized};
use runtime_vocabulary::caps::{ScrollOps, TextOps};

/// The horizontal scroller and, inside it, the one styled-text node the
/// author's style goes on.
pub(crate) fn build(spans: &[(String, Color)], b: &mut WgpuBackend) -> (WgpuNode, WgpuNode) {
    let a11y = AccessibilityProps::default();
    let mut scroll = b.create_scroll_view(ScrollAxis::Horizontal, None, &a11y);
    let runs: Vec<TextRun> = spans
        .iter()
        .map(|(text, color)| {
            TextRun::styled(
                text.clone(),
                TextRunStyle { color: Some(Tokenized::Literal(color.clone())), ..Default::default() },
            )
        })
        .collect();
    let text = b.create_styled_text(&runs, &a11y);
    b.insert(&mut scroll, text.clone());
    (scroll, text)
}
