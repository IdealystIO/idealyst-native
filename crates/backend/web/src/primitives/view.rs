//! The `view` primitive — a `<div data-iv>`. Like every native backend's
//! view it is a flex column: the `data-iv` marker is matched by
//! `css::VIEW_FLEX_RESET`, a zero-specificity base-reset rule, so an
//! author `display` / `flex_direction` always wins.
//!
//! As a plain block, a child's `flex-grow` or percentage height does
//! nothing inside an unstyled view: the same layout fills on native and
//! collapses on web. A per-node class costs too much layout at 10k rows;
//! the marker measured mount + first layout unchanged, a full relayout of
//! ~3k otherwise-unstyled views 3.4 → 8 ms.

use crate::WebBackend;
use web_glue::JsCast;
use web_glue::dom::Node;

pub(crate) fn create(b: &mut WebBackend) -> Node {
    if let Some(el) = b.hydrate_next("div") {
        return el.unchecked_into::<Node>();
    }
    let el = b
        .doc
        .create_element("div")
        .expect("create_element failed");
    let _ = el.set_attribute(css::VIEW_MARKER_ATTR, "");
    let node: Node = el.unchecked_into();
    b.hydrate_note_fresh(&node);
    node
}

/// Placeholder `<div>` for reactive `when` / `switch` branches.
///
/// The scene creates this as a stable parent that survives across
/// branch swaps. It has no class (no stylesheet is ever attached),
/// so by default the browser treats it as a plain block-level
/// `<div>` — which collapses widths inside a flex column and
/// breaks `flex: 1` / `width: 100%` on the branch's children.
///
/// `display: contents` removes the placeholder from the layout
/// tree entirely: its children are promoted to direct children of
/// the surrounding parent, inheriting the parent's flex / sizing
/// context as if the anchor weren't there. The anchor still exists
/// in the DOM (so the scene can `clear_children` + reinsert on
/// each rebuild), it's just invisible to layout.
pub(crate) fn create_reactive_anchor(b: &mut WebBackend) -> Node {
    if let Some(el) = b.hydrate_next("div") {
        // SSR already stamped `display: contents`; adopt as-is.
        return el.unchecked_into::<Node>();
    }
    let el = b
        .doc
        .create_element("div")
        .expect("create_element failed");
    let _ = el.set_attribute("style", css::REACTIVE_ANCHOR_STYLE);
    let node: Node = el.unchecked_into();
    b.hydrate_note_fresh(&node);
    node
}

pub(crate) fn insert(parent: &mut Node, child: Node) {
    // Portals attach themselves to `<body>` inside
    // `portal::create`, so the framework's subsequent
    // `insert(surrounding_parent, overlay_node)` call would yank
    // the overlay back into the layout tree. The web backend
    // stamps overlay-content containers with
    // `data-overlay-skip-insert`; treat that attribute as a "do
    // not parent me" marker.
    if let Some(el) = child.dyn_ref::<web_glue::dom::Element>() {
        if el.has_attribute("data-overlay-skip-insert") {
            return;
        }
    }
    // A text sink stays the last child (`focusable`). `place` keeps the
    // focus inside a node that is already in the document and moves here.
    let sink: Option<Node> = super::focusable::text_sink(parent).map(|s| s.unchecked_into());
    crate::focus_keep::place(parent, &child, sink.as_ref());
}

/// Batched insertion. Builds a `DocumentFragment`, appends every
/// child to it (wasm→JS one FFI per child but no parent-side
/// layout invalidation per call — the parent only sees one
/// mutation when the fragment is finally appended), then appends
/// the fragment to the parent in a single `append_child` call.
///
/// `DocumentFragment` is a Real Browser Trick: appending a fragment
/// moves its children to the new parent and leaves the fragment
/// empty, all without firing per-child mutation observers or
/// triggering per-child layout reflow on the parent. The wasm→JS
/// boundary cost per child is unchanged, but the parent-side
/// browser work scales O(1) in the number of insertions rather
/// than O(N).
pub(crate) fn insert_many(b: &mut crate::WebBackend, parent: &mut Node, children: Vec<Node>) {
    if children.is_empty() {
        return;
    }
    // Filter out overlay-portaled nodes — they already live under
    // `<body>` and must not be moved into the surrounding parent.
    // See `insert` for the single-child rationale.
    let children: Vec<Node> = children
        .into_iter()
        .filter(|c| {
            c.dyn_ref::<web_glue::dom::Element>()
                .map(|el| !el.has_attribute("data-overlay-skip-insert"))
                .unwrap_or(true)
        })
        .collect();
    if children.is_empty() {
        return;
    }
    // A text sink stays the last child (`focusable`).
    let sink = super::focusable::text_sink(parent);
    let before: Option<Node> = sink.map(|s| s.unchecked_into());
    if children.len() == 1 {
        // No point paying for the fragment dance for a single child.
        // The repeat path can legitimately hit this when the loop
        // bound is 1 at runtime.
        crate::focus_keep::place(parent, &children[0], before.as_ref());
        return;
    }
    // A child already in the document leaves it when appended to the
    // fragment: keep the focus inside it across the trip.
    let kept: Vec<_> = children.iter().filter_map(crate::focus_keep::before_move).collect();
    let frag = b
        .doc
        .create_document_fragment()
        .unchecked_into::<Node>();
    for child in children {
        frag.append_child(&child).expect("append_child to fragment failed");
    }
    parent.insert_before(&frag, before.as_ref()).expect("append fragment to parent failed");
    for k in kept {
        crate::focus_keep::restore(Some(k));
    }
}

/// Splice one node into `parent` at child index `index` — the
/// `insert_at` half of child-splicing, used by keyed `Each`
/// reconciliation. It handles BOTH cases the reconciler needs: a node
/// not yet in the DOM is inserted, and a node already elsewhere in
/// `parent` is MOVED to the new position, keeping the focus inside it
/// (`focus_keep::place`). A reference of `None` (index past the end)
/// appends.
pub(crate) fn insert_at(parent: &mut Node, child: Node, index: usize) {
    // Same overlay guard as `insert`: portaled overlay content lives
    // under `<body>` and must not be yanked into the layout tree.
    if let Some(el) = child.dyn_ref::<web_glue::dom::Element>() {
        if el.has_attribute("data-overlay-skip-insert") {
            return;
        }
    }
    // `child_nodes()` counts 1:1 with the framework's inserted nodes
    // (the backend never injects stray text nodes; a focusable view's text
    // sink is always the LAST child, after every framework child, so an
    // index up to the child count lands before it), so `index` lines up
    // with the reconciler's running child index. `item(index)` past the
    // end returns `None` → `insert_before(child, None)` appends.
    //
    // A node already in `parent` is moved with `moveBefore` where the
    // browser has it, else focus inside it is put back (`focus_keep`).
    let reference = parent.child_nodes().item(index as u32);
    // The child is its own reference: it is already in place.
    if reference.as_ref().is_some_and(|r| r.is_same_node(Some(&child))) {
        return;
    }
    crate::focus_keep::place(parent, &child, reference.as_ref());
}

/// Detach exactly one child — the `remove_child` half of child-splicing.
/// Tolerant of a node that isn't currently a child (a no-op then) so a
/// reconciler that races an ancestor teardown can't panic.
pub(crate) fn remove_child(parent: &Node, child: &Node) {
    let _ = parent.remove_child(child);
}

pub(crate) fn clear_children(node: &Node) {
    // A focusable view's text sink is not a framework child: it survives
    // the clear (`focusable`).
    let sink = super::focusable::text_sink(node);
    // Single-FFI bulk detach. The previous per-child
    // `first_child` + `remove_child` loop was 2×N boundary crossings
    // — a 10k-row scope teardown crossed ~20,000 times and dominated
    // rebuild benchmarks (~2 seconds for the unmount half of a
    // `Switch` re-key at 10k rows).
    //
    // Casting Node → Element to use `set_inner_html("")` is safe for
    // our use sites: `clear_children` is only called on container
    // nodes (Views, ScrollViews, the root mount, etc.) the framework
    // created via `create_view` / `create_scroll_view` / etc., all
    // of which produce `Element`s. If `dyn_into` fails we fall back
    // to the per-child loop so a non-Element Node (a Text node, say,
    // if a caller ever passed one) still gets detached correctly.
    //
    // Rust-side state for the detached children (`node_ids`,
    // `dynamic` slots, `state_listeners`, etc.) is cleaned up
    // independently via the surrounding Scope's `StyleHandle` /
    // RAII guard drops — that path doesn't depend on the DOM
    // mutation order here.
    let cleared = node
        .clone()
        .dyn_into::<web_glue::dom::Element>()
        .map(|el| {
            el.set_inner_html("");
            true
        })
        .unwrap_or(false);
    if !cleared {
        while let Some(child) = node.first_child() {
            node.remove_child(&child).expect("remove_child failed");
        }
    }
    if let Some(sink) = sink {
        let _ = node.append_child(sink.as_ref());
    }
}
