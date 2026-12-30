//! The `text` primitive — a `<span>` so style application via `class`
//! works uniformly. A raw DOM text node has no `class`/`style`
//! attributes, so styling would be silently dropped.

use crate::WebBackend;
use std::rc::Rc;
use web_glue::JsCast;
use web_glue::dom::Node;

pub(crate) fn create(b: &mut WebBackend, content: &str) -> Node {
    if let Some(span) = b.hydrate_next("span") {
        // SSR already rendered this text; adopt the span as-is (same
        // author tree → same content). Reactive updates retarget it via
        // `update_text`.
        return span.unchecked_into::<Node>();
    }
    let span = b
        .doc
        .create_element("span")
        .expect("create_element span failed");
    span.set_text_content(Some(content));
    let node: Node = span.unchecked_into();
    b.hydrate_note_fresh(&node);
    node
}

/// Hydration-aware variant of [`create_with_inner_text`]: adopts the SSR
/// `<span>` (and its existing child Text node) when hydrating, so the
/// batched-text registry binds the real text node. Falls back to creating
/// fresh when not hydrating / on mismatch.
pub(crate) fn create_with_inner_text_hydrating(b: &mut WebBackend, content: &str) -> (Node, Node) {
    if let Some(span) = b.hydrate_next("span") {
        // The SSR span's first child is its Text node. If somehow absent
        // (empty text), synthesize one so the batched-update path has a
        // node to write.
        let text: Node = match span.first_child() {
            Some(n) => n,
            None => {
                let t = b.doc.create_text_node(content);
                let _ = span.append_child(&t);
                t.unchecked_into::<Node>()
            }
        };
        return (span.unchecked_into::<Node>(), text);
    }
    let (span, text) = create_with_inner_text(b, content);
    b.hydrate_note_fresh(&span);
    (span, text)
}

/// Variant of [`create`] that guarantees the returned span has a
/// child Text node — and returns it alongside so callers (the
/// batched-text path) can store the Text node directly in the
/// JS-side registry. Setting `.nodeValue` on a Text node is an
/// O(1) string-slot assignment; setting `.textContent` on an
/// Element clears all children + creates a new Text node + appends
/// it (the slow DOM-mutation path). At hierarchy scale (20 k
/// leaves fanning out on one signal), the difference is ~30 ms
/// per flush.
pub(crate) fn create_with_inner_text(b: &mut WebBackend, content: &str) -> (Node, Node) {
    let span = b
        .doc
        .create_element("span")
        .expect("create_element span failed");
    let text = b.doc.create_text_node(content);
    span.append_child(&text)
        .expect("append_child for text-node child failed");
    (span.unchecked_into::<Node>(), text.unchecked_into::<Node>())
}

pub(crate) fn update_text(node: &Node, content: &str) {
    // Works for both Element (e.g. our <span>) and Text node cases.
    node.set_text_content(Some(content));
}

// =============================================================================
// Styled runs — one paragraph as an outer <span> with one child <span>
// per run. The browser's inline formatting context does the paragraph
// flow: runs wrap mid-sentence as one unit, and unstyled runs inherit
// every font property from the outer span (which carries the node's
// paragraph style class via the regular apply_style path). Styled runs
// get an inline `style` attribute from the shared `css` emitter, so
// tokenized colors emit as `var(--token, fallback)` and theme swaps
// ride the CSS cascade — no JS/wasm work per swap.
// =============================================================================

/// Take [`mark_selectable`] back off, for a live `selectable` going false.
pub(crate) fn unmark_selectable(node: &Node) {
    if let Some(el) = node.dyn_ref::<web_glue::dom::HtmlElement>() {
        let style = el.style();
        let _ = style.remove_property("-webkit-user-select");
        let _ = style.remove_property("user-select");
    }
}

/// `text(selectable = true)`: inline `user-select: text` (and Safari's
/// prefixed spelling). Text is selectable by default on the web, so this
/// only matters under a `user-select: none` ancestor, which it overrides,
/// matching the platforms where text is unselectable by default. An inline
/// property, not a class: style application here writes classes and a
/// per-property inline layer, neither of which clears it.
pub(crate) fn mark_selectable(node: &Node) {
    if let Some(el) = node.dyn_ref::<web_glue::dom::HtmlElement>() {
        let style = el.style();
        let _ = style.set_property("-webkit-user-select", "text");
        let _ = style.set_property("user-select", "text");
    }
}

pub(crate) fn create_styled(b: &mut WebBackend, runs: &[runtime_shared::TextRun]) -> Node {
    if let Some(span) = b.hydrate_next_skip_subtree("span") {
        // SSR rendered the identical run structure (same author tree,
        // shared css emitter) — adopt the outer span wholesale,
        // children included. `_skip_subtree` because the run spans are
        // backend-built internals the scene never visits: a plain
        // `hydrate_next` would land the cursor on the first run span
        // and the next `create_*` would mismatch against it.
        return span.unchecked_into::<Node>();
    }
    let outer = b
        .doc
        .create_element("span")
        .expect("create_element span failed");
    let node: Node = outer.unchecked_into();
    append_runs(b, &node, runs);
    b.hydrate_note_fresh(&node);
    node
}

pub(crate) fn update_styled(b: &mut WebBackend, node: &Node, runs: &[runtime_shared::TextRun]) {
    // Rebuild the children. `set_text_content(None)` drops all child
    // spans in one call; the runs carry no listeners or registry entries
    // (a link's click listener sits on this outer span), so plain removal
    // is safe.
    node.set_text_content(None);
    append_runs(b, node, runs);
}

fn append_runs(b: &mut WebBackend, outer: &Node, runs: &[runtime_shared::TextRun]) {
    for run in runs {
        // `<span>`, or `<a href target=_blank rel=noopener>` for a link
        // run — the same markup SSR emits (`css::text_run_markup`).
        let markup = css::text_run_markup(run);
        let s = b
            .doc
            .create_element(markup.tag)
            .expect("create_element for a text run failed");
        s.set_text_content(Some(&run.text));
        for (name, value) in &markup.attrs {
            s.set_attribute(name, value).expect("set run attribute failed");
        }
        if let Some(decl) = &markup.style {
            s.set_attribute("style", decl).expect("set style attribute failed");
        }
        if run.link.is_some() {
            // A tap on a link inside a tappable card or row is the link's
            // alone, as on native (see `touch::swallow_ancestor_touch`).
            super::touch::swallow_ancestor_touch(&s);
        }
        outer
            .append_child(&s)
            .expect("append_child for run span failed");
    }
}

/// `TextOps::set_text_link_handler`: one `click` listener on the outer
/// span, for the node's life, so it keeps working when
/// [`update_styled`] rebuilds the runs. A plain primary click on a link
/// run's `<a>` is the app's (`preventDefault`, then `on_activate` with the
/// run's target, which opens it by default); a modified or middle click is
/// left to the browser (new tab, new window). Both claim the press, so an
/// enclosing pressable doesn't also fire — the `link` primitive's rule.
///
/// A run whose target the browser must not follow has no `href`
/// (`css::text_run_markup`): its click and Enter both go to `on_activate`,
/// with the target from `css::LINK_TARGET_ATTR`, and the browser does
/// nothing with either.
pub(crate) fn set_link_handler(node: &Node, on_activate: Rc<dyn Fn(&str)>) {
    let outer = node.clone();
    let activate = on_activate.clone();
    crate::glue_dom::listen_for_element_lifetime(node, "click", Default::default(), move |evt| {
        let Some(anchor) = link_anchor_of(&outer, &evt) else { return };
        if !crate::glue_dom::claim_press(&evt) {
            return;
        }
        let mouse: web_glue::dom::MouseEvent = web_glue::JsCast::unchecked_into(evt);
        if mouse.button() != 0 || mouse.meta_key() || mouse.ctrl_key() || mouse.shift_key() || mouse.alt_key() {
            return;
        }
        mouse.prevent_default();
        if let Some(target) = run_target(&anchor) {
            activate(&target);
        }
    });
    // An `<a href>` turns Enter into a click itself; one without needs this.
    let outer = node.clone();
    crate::glue_dom::listen_for_element_lifetime(node, "keydown", Default::default(), move |evt| {
        let key: &web_glue::dom::KeyboardEvent = web_glue::JsCast::unchecked_ref(&evt);
        if key.key() != "Enter" {
            return;
        }
        let Some(anchor) = link_anchor_of(&outer, &evt) else { return };
        let Some(target) = anchor.get_attribute(css::LINK_TARGET_ATTR) else { return };
        key.prevent_default();
        on_activate(&target);
    });
}

/// A link run's target exactly as written: `css::LINK_TARGET_ATTR` for a
/// run the browser must not follow, else the raw `href` attribute (the
/// `.href` property would resolve it against the page URL).
fn run_target(anchor: &web_glue::dom::Element) -> Option<String> {
    anchor.get_attribute(css::LINK_TARGET_ATTR).or_else(|| anchor.get_attribute("href"))
}

/// The link run's `<a>` an event inside `outer` landed in, if any.
fn link_anchor_of(outer: &Node, evt: &web_glue::dom::Event) -> Option<web_glue::dom::Element> {
    let target: web_glue::dom::Element = evt.target()?.dyn_into().ok()?;
    let anchor = target.closest(css::LINK_RUN_SELECTOR).ok()??;
    let anchor_node: &Node = anchor.as_ref();
    outer.contains(Some(anchor_node)).then_some(anchor)
}
