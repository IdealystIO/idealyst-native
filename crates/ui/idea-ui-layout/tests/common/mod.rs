//! Real-layout harness for idea-ui-layout integration tests (the same
//! harness idea-ui's `tests/common` is), with the window's width set so a
//! layout picks its phone or wide form.
//!
//! Mounts a tree through `realize` against `host-mock`, records every
//! node's applied `StyleRules`, mirrors the live node tree into
//! `runtime_layout::LayoutTree` (the Taffy wrapper the native backends lay
//! out with) and computes it in a pane. Text gets a deterministic
//! single-line measure (fixed advance per char), standing in for the
//! platform text measurer.
//!
//! Scrollers register their axis with the layout tree as the native
//! backends do, so horizontal-scroll content is laid out as it is there.
//!
//! Every node gets the browser's `min-width: auto` unless it sets its own
//! `min_width` — see `switch_flex_shrink_layout.rs` (WEB SEMANTICS) for why
//! that is the faithful default.

#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use idea_ui::{install_idea_theme, light_theme};
use runtime_core::{viewport_size, Element, Length, StyleRules, Tokenized, ViewportSize};
use runtime_layout::{AvailableSpace, Frame, LayoutNode, LayoutTree, Size};

pub const CHAR_ADVANCE: f32 = 8.0;
pub const LINE_HEIGHT: f32 = 20.0;
pub const SPINNER_SIDE: f32 = 20.0;

/// Single-line text measure: content width at a fixed advance, capped by a
/// definite width. Its min-content is the longest word, where a platform's text
/// would wrap, so a pill hugging a long label stays inside its parent.
fn text_measure(content: String) -> runtime_layout::MeasureFn {
    Rc::new(move |known: Size<Option<f32>>, avail: Size<AvailableSpace>| {
        let full = content.chars().count() as f32 * CHAR_ADVANCE;
        let width = match (known.width, avail.width) {
            (Some(w), _) => w,
            (None, AvailableSpace::Definite(w)) => full.min(w),
            (None, AvailableSpace::MinContent) => {
                content.split_whitespace().map(|w| w.chars().count()).max().unwrap_or(0) as f32 * CHAR_ADVANCE
            }
            (None, AvailableSpace::MaxContent) => full,
        };
        Size { width, height: known.height.unwrap_or(LINE_HEIGHT) }
    })
}

/// A laid-out tree: ABSOLUTE frames (pane coordinates) by host-mock id.
pub struct Laid {
    pub frames: HashMap<u32, Frame>,
    /// The last style applied to each node.
    pub styles: HashMap<u32, StyleRules>,
    /// The same, kept up to date by later flushes.
    pub live: Rc<RefCell<HashMap<u32, StyleRules>>>,
    pub h: host_mock::Harness,
    pub root: u32,
    pane: (f32, f32),
    /// The mounted tree: dropping it would stop its effects.
    _mounted: Box<dyn std::any::Any>,
}

impl Laid {
    /// The first node (pre-order) whose kind starts with `prefix`.
    pub fn find(&self, prefix: &str) -> Option<u32> {
        find(&self.h, self.root, prefix)
    }

    /// Lay the tree out again as it is now, after a flush changed it: fresh
    /// frames, from the styles each node has now.
    pub fn relaid(&self) -> HashMap<u32, Frame> {
        compute_frames(&self.h, &self.live.borrow(), self.root, self.pane, (0.0, 0.0))
    }

    /// Frame of the first node whose kind starts with `prefix`; panics
    /// with the tree when there is none.
    pub fn frame(&self, prefix: &str) -> Frame {
        let n = self
            .find(prefix)
            .unwrap_or_else(|| panic!("no `{prefix}` node:\n{}", self.h.tree(self.root)));
        self.frames[&n]
    }
}

pub fn find(h: &host_mock::Harness, node: u32, prefix: &str) -> Option<u32> {
    if h.kind_of(node).is_some_and(|k| k.starts_with(prefix)) {
        return Some(node);
    }
    h.children_of(node).into_iter().find_map(|c| find(h, c, prefix))
}

/// Mount `build`'s tree (idea's light theme installed) and lay it out in a
/// `pane_width` × `pane_height` pane.
pub fn lay_out(pane_width: f32, pane_height: f32, build: impl FnOnce() -> Element) -> Laid {
    lay_out_inset(pane_width, pane_height, (0.0, 0.0), build)
}

/// [`lay_out`] on a screen with a `(top, bottom)` safe area: every node
/// that takes the safe area is padded by it, as a native backend pads it.
/// The mock host doesn't record which sides a node asked for, so use it
/// only for a tree whose safe-area nodes take both.
pub fn lay_out_inset(
    pane_width: f32,
    pane_height: f32,
    inset: (f32, f32),
    build: impl FnOnce() -> Element,
) -> Laid {
    let h = host_mock::Harness::new();
    if inset != (0.0, 0.0) {
        // The mock logs safe-area calls only when recording everything.
        h.record_all();
    }
    let styles: Rc<RefCell<HashMap<u32, StyleRules>>> = Rc::default();
    {
        let styles = styles.clone();
        h.set_style_line(move |n, rules| {
            styles.borrow_mut().insert(n, rules.clone());
            format!("apply_style n{n}")
        });
    }
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(pane_width, pane_height));
        build()
    });
    h.flush();
    let realized = h.mount(tree);
    h.flush();
    let roots = h.live_roots();
    assert_eq!(roots.len(), 1, "one mounted root:\n{}", h.ops().join("\n"));
    let root = roots[0];
    let frames = compute_frames(&h, &styles.borrow(), root, (pane_width, pane_height), inset);
    let live = styles;
    let styles = live.borrow().clone();
    Laid { frames, styles, live, h, root, pane: (pane_width, pane_height), _mounted: Box::new(realized) }
}

/// Mirror the live node tree into a `LayoutTree` and compute it: absolute
/// frames by node.
fn compute_frames(
    h: &host_mock::Harness,
    styles: &HashMap<u32, StyleRules>,
    root: u32,
    (pane_width, pane_height): (f32, f32),
    inset: (f32, f32),
) -> HashMap<u32, Frame> {
    let mut layout = LayoutTree::new();
    let mut ids: HashMap<u32, LayoutNode> = HashMap::new();
    let mut parent: HashMap<u32, u32> = HashMap::new();
    fn mirror(
        h: &host_mock::Harness,
        styles: &HashMap<u32, StyleRules>,
        layout: &mut LayoutTree,
        ids: &mut HashMap<u32, LayoutNode>,
        parent: &mut HashMap<u32, u32>,
        node: u32,
    ) -> LayoutNode {
        let kind = h.kind_of(node).unwrap_or_default();
        // A reactive hole's anchor is layout-transparent on every native
        // backend (`display: contents` on web).
        let ln = if kind == "anchor" { layout.new_contents_node() } else { layout.new_node() };
        let mut rules = styles.get(&node).cloned().unwrap_or_default();
        if rules.min_width.is_none() {
            rules.min_width = Some(Tokenized::Literal(Length::Auto));
        }
        layout.set_style(ln, &rules);
        // A scroller registers its axis, as every native backend does at
        // create time: a horizontal one's children are then laid out as
        // scroll content (exempt from the width clamp, sized to their
        // content unless they set a width), not clamped to the viewport.
        if let Some(axis) = h.shared.scroll_axes.borrow().get(&node) {
            layout.set_overflow_scroll_axis(ln, *axis);
        }
        if let Some(content) = kind.strip_prefix("text ") {
            layout.set_measure_fn(ln, text_measure(content.trim_matches('"').to_string()));
        }
        if kind == "activity_indicator" {
            // The native spinner's own size, reported through a measure fn as
            // iOS, macOS and Linux do.
            layout.set_measure_fn(
                ln,
                Rc::new(|known: Size<Option<f32>>, _| Size {
                    width: known.width.unwrap_or(SPINNER_SIDE),
                    height: known.height.unwrap_or(SPINNER_SIDE),
                }),
            );
        }
        ids.insert(node, ln);
        for child in h.children_of(node) {
            parent.insert(child, node);
            let c = mirror(h, styles, layout, ids, parent, child);
            layout.add_child(ln, c);
        }
        ln
    }
    let root_ln = mirror(h, styles, &mut layout, &mut ids, &mut parent, root);
    if inset != (0.0, 0.0) {
        let insetted: Vec<u32> = ids
            .keys()
            .copied()
            .filter(|n| h.ops().iter().any(|op| *op == format!("apply_safe_area_padding n{n}")))
            .collect();
        assert!(!insetted.is_empty(), "no node takes the safe area:\n{}", h.tree(root));
        for n in insetted {
            let mut rules = styles.get(&n).cloned().unwrap_or_default();
            rules.padding_top = Some(Tokenized::Literal(Length::Px(inset.0)));
            rules.padding_bottom = Some(Tokenized::Literal(Length::Px(inset.1)));
            if rules.min_width.is_none() {
                rules.min_width = Some(Tokenized::Literal(Length::Auto));
            }
            layout.set_style(ids[&n], &rules);
        }
    }
    layout.compute(root_ln, pane_width, pane_height);

    let local: HashMap<u32, Frame> = ids.iter().map(|(n, ln)| (*n, layout.frame_of(*ln))).collect();
    local
        .iter()
        .map(|(n, f)| {
            let mut abs = *f;
            let mut cur = *n;
            while let Some(p) = parent.get(&cur) {
                abs.x += local[p].x;
                abs.y += local[p].y;
                cur = *p;
            }
            (*n, abs)
        })
        .collect()
}
