//! ASCII / terminal backend.
//!
//! Renders the framework's primitive tree into a character grid. The
//! companion `host-terminal` crate paints the grid to stdout (ANSI
//! escapes for color) and forwards mouse / keyboard events back into
//! the backend's hit-tester so `Pressable` / `Button` `on_click`
//! callbacks fire.
//!
//! Layout is delegated to `runtime-layout` (Taffy), same as iOS /
//! Android / macOS — flex containers, gap, padding, width/height,
//! `position: absolute` all work. The unit on this backend is
//! **terminal cell** (1 col x 1 row), not pixel — author stylesheets
//! that say `width: 40` get 40 columns wide.

//! # Boot path
//!
//! [`newcore::start`] mounts a scene-element tree on a
//! `runtime_world::World` through the vocabulary's builtin handlers,
//! with [`TerminalBackend`] implementing `runtime_scene::Host` + the
//! capability traits directly and a dispatch-hook flush driver (input
//! events → staged writes → one deduped flush before the next paint;
//! timers through the host scheduler, which fires [`dispatch_hook`]
//! after author callbacks). The rendered cells are pinned by the golden
//! snapshots in `tests/newcore_parity.rs`. The live crossterm loop is
//! `host_terminal::newcore::run`.

mod handles;
mod node;
mod pointer;
mod render;
mod scroll;

// Post-dispatch hook slot (the fire sites live in host-terminal's
// scheduler); a no-op single Cell read unless `newcore::start`
// installed the flush driver.
pub mod dispatch_hook;

/// `runtime_scene::Host` + the capability traits on
/// [`TerminalBackend`], plus the boot entry and flush driver.
pub mod newcore;

pub use node::{NodeKind, TermNode};
pub use render::{Cell, Grid};
pub use pointer::{TerminalPointer, TerminalPointerKind, WHEEL_NOTCH_CELLS};

/// Outcome of [`TerminalBackend::dispatch_click`]. The host pattern-
/// matches this and is responsible for invoking `HandlerFired`'s
/// closure *after* it releases its `&mut self` borrow on the
/// backend — otherwise the closure's `Signal::set` → effect →
/// `update_text` chain re-enters and panics with "RefCell already
/// borrowed".
pub enum ClickOutcome {
    /// Click landed on a clickable node. The handler is returned so
    /// the host can fire it once it's released its backend borrow.
    HandlerFired(Rc<dyn Fn()>),
    /// Click landed on a TextInput or a focusable view (or on something
    /// with no handler inside one); focus is now set on it.
    FocusedInput,
    /// Click landed somewhere with no handler / no input. Focus
    /// (if any) has been cleared.
    Unhandled,
}

impl std::fmt::Debug for ClickOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClickOutcome::HandlerFired(_) => f.write_str("HandlerFired"),
            ClickOutcome::FocusedInput => f.write_str("FocusedInput"),
            ClickOutcome::Unhandled => f.write_str("Unhandled"),
        }
    }
}

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use runtime_layout::{AvailableSpace, LayoutNode, LayoutTree, Size as TaffySize};

use node::NodeData;

/// ASCII backend. One per host. Owns the parallel layout tree and
/// every node's data (kind, content, style, click handler).
pub struct TerminalBackend {
    pub(crate) layout: LayoutTree,
    /// Per-node storage. `TermNode { id }` is the public handle;
    /// every backend op looks up data here.
    pub(crate) nodes: HashMap<u32, NodeData>,
    /// Monotonically increasing node id allocator.
    pub(crate) next_id: u32,
    /// Reverse map: layout-tree node → backend node id. Used by the
    /// reverse-lookup helpers, and during compute to mark every
    /// node's frame.
    pub(crate) layout_to_id: HashMap<LayoutNode, u32>,
    /// Last-known terminal viewport size in cells. The host updates
    /// this whenever it observes a resize.
    pub(crate) viewport: (u16, u16),
    /// Node id of the focused TextInput or focusable view, if any. Set by
    /// [`dispatch_click`] and `ViewHandle::focus`, cleared on clicks
    /// elsewhere, `ViewHandle::blur`, and a TextInput's `Escape` / `Tab` /
    /// `Enter`. Written only through [`Self::set_focus`], which tells a
    /// view's own-focus handler.
    pub(crate) focused_id: Option<u32>,
    /// Conversion factor between layout px (what Taffy + author
    /// stylesheets speak) and terminal cells (what we paint to).
    /// Default `(1.0, 1.0)` — author px values land in cells 1:1
    /// (works for terminal-native UIs like `hello-terminal`).
    /// For layouts targeting mobile/desktop pixel densities (the
    /// `welcome` example uses ~390pt-wide mobile viewports), the
    /// host sets it via [`set_cell_size`] to something like
    /// `(8.0, 16.0)` so `width: px(14)` lands at a sane ~2 cells
    /// instead of overflowing the viewport.
    pub(crate) cell_size: (f32, f32),
    /// App-level keyboard sink (every key down AND up before the
    /// focused-input path, plus `focus_lost`), installed by
    /// `set_keyboard_sink` while at least one app key listener is live.
    /// Always cloned out before it's called — see [`Self::dispatch_key_in`].
    pub(crate) keyboard_sink: Option<runtime_shared::primitives::key::KeyboardSink>,
    /// App-level pointer sink (mouse buttons / moves / wheel anywhere,
    /// plus `focus_lost`), installed by `set_pointer_sink` while the
    /// pointer dispatcher wants a source. Cloned out before it's called
    /// — see [`Self::dispatch_pointer_in`].
    pub(crate) pointer_sink: Option<runtime_shared::pointer_input::PointerSink>,
    /// Last mouse position delivered to the pointer sink (layout px) —
    /// the base for `Move` `dx`/`dy`.
    pub(crate) pointer_last: Option<(f32, f32)>,
}

impl Default for TerminalBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalBackend {
    pub fn new() -> Self {
        Self {
            layout: LayoutTree::new(),
            nodes: HashMap::new(),
            next_id: 1,
            layout_to_id: HashMap::new(),
            viewport: (80, 24),
            focused_id: None,
            cell_size: (1.0, 1.0),
            keyboard_sink: None,
            pointer_sink: None,
            pointer_last: None,
        }
    }

    /// Read the laid-out frame `(x, y, w, h)` of `node` in layout-px
    /// space. Helper for ad-hoc logging from SDK code that needs to
    /// inspect the resolved layout. Returns `(0, 0, 0, 0)` for an
    /// unknown node.
    pub fn frame_of_for_log(&self, node: TermNode) -> (f32, f32, f32, f32) {
        let Some(layout) = self.nodes.get(&node.id).map(|d| d.layout) else {
            return (0.0, 0.0, 0.0, 0.0);
        };
        let f = self.layout.frame_of(layout);
        (f.x, f.y, f.width, f.height)
    }

    /// Run Taffy's layout compute against the current root + viewport
    /// without actually painting. SDK code uses this to force the
    /// frame cache up-to-date before reading it for diagnostics —
    /// the normal cache update happens inside `render_to_grid`'s
    /// compute call, which runs AFTER the dispatcher's post-swap
    /// hook.
    pub fn compute_layout_for_log(&mut self) {
        let Some(root_id) = self.find_root() else { return };
        let Some(root_layout) = self.nodes.get(&root_id).map(|d| d.layout) else { return };
        let (cols, rows) = self.viewport;
        let (cw, ch) = self.cell_size;
        self.layout.compute(root_layout, cols as f32 * cw, rows as f32 * ch);
    }

    /// Return the direct child ids of `node`. Used by SDK code that
    /// needs to verify parent/child wiring after a mutation (e.g.
    /// the drawer-navigator's post-swap sidebar-integrity check).
    pub fn children_of_for_log(&self, node: TermNode) -> Vec<u32> {
        self.nodes.get(&node.id).map(|d| d.children.clone()).unwrap_or_default()
    }

    /// Read the static + animated opacity slots of `node`. Returns
    /// `(static, animated)` where `static` is the styled opacity (or
    /// 1.0 default) and `animated` is the in-flight animation override
    /// (or `None` when no animation is driving it). Used by SDK code
    /// to diagnose "paint skipped" symptoms — paint_node short-
    /// circuits when `effective_opacity <= 0.0`, so a stray animation
    /// pinning opacity to 0 is one of the few render-side
    /// invisibility causes.
    pub fn opacity_of_for_log(&self, node: TermNode) -> (f32, Option<f32>) {
        let Some(d) = self.nodes.get(&node.id) else {
            return (0.0, None);
        };
        (d.opacity, d.animated_opacity)
    }

    /// Dump a node + every descendant's frame + kind + content into a
    /// multi-line string. Used by SDK code to inspect what a subtree
    /// actually looks like after a layout pass.
    pub fn dump_subtree_for_log(&self, node: TermNode) -> String {
        let mut out = String::new();
        self.dump_subtree_into(node.id, 0, &mut out);
        out
    }

    fn dump_subtree_into(&self, id: u32, depth: usize, out: &mut String) {
        let Some(d) = self.nodes.get(&id) else {
            return;
        };
        let f = self.layout.frame_of(d.layout);
        let indent = "  ".repeat(depth);
        // Truncate by CHARS, not bytes — the dump fires on every
        // post-swap and the docs example has multi-byte text (box-
        // drawing glyphs in the Simulator section's ASCII art). A
        // byte slice can split inside a `─` (3 bytes) and panic
        // with "not a char boundary".
        let content = if d.content.is_empty() {
            String::new()
        } else {
            let preview: String = d.content.chars().take(40).collect();
            format!(" content={preview:?}")
        };
        let bg = match (d.bg, d.animated_bg) {
            (_, Some(ab)) => format!(" bg-anim=#{:02x}{:02x}{:02x}{:02x}", ab.r, ab.g, ab.b, ab.a),
            (Some(b), None) => format!(" bg=#{:02x}{:02x}{:02x}{:02x}", b.r, b.g, b.b, b.a),
            (None, None) => String::new(),
        };
        let op = if d.opacity != 1.0 || d.animated_opacity.is_some() {
            format!(" op={:.2}/anim={:?}", d.opacity, d.animated_opacity)
        } else {
            String::new()
        };
        out.push_str(&format!(
            "{indent}#{id} {:?} frame=({:.0},{:.0},{:.0},{:.0}){bg}{op}{content} children={}\n",
            d.kind,
            f.x,
            f.y,
            f.width,
            f.height,
            d.children.len(),
        ));
        for &cid in &d.children {
            self.dump_subtree_into(cid, depth + 1, out);
        }
    }

    /// Fully remove `node` and every descendant from the backend —
    /// drops the per-node data AND tears down the corresponding
    /// Taffy nodes. Use this when a navigator screen is released
    /// and won't be reattached. Without this, the screen's root
    /// stays in the Taffy tree as a parentless root, and
    /// [`find_root`] may pick it instead of the actual application
    /// root on subsequent compute / paint passes — which surfaced
    /// as "page content bleeds into sidebar" on the docs example
    /// (the old screen's tree got painted at viewport origin,
    /// overlaying everything including the sidebar).
    pub fn destroy_subtree(&mut self, node: TermNode) {
        if let Some(d) = self.nodes.remove(&node.id) {
            self.layout.remove_node(d.layout);
            self.layout_to_id.remove(&d.layout);
            self.drop_subtree(&d.children);
        }
    }

    /// Non-destructively remove `child` from `parent`. Unlike
    /// [`Backend::clear_children`] (which drops every removed child
    /// and its subtree), this just severs the Taffy edge — the
    /// child's NodeData stays in `self.nodes`, so it can be
    /// re-inserted later. Used by the stack navigator to detach
    /// the current screen on Push and re-attach it on Pop without
    /// re-mounting.
    pub fn detach_child(&mut self, parent: &TermNode, child: &TermNode) {
        let parent_layout = match self.nodes.get(&parent.id) {
            Some(d) => d.layout,
            None => return,
        };
        let child_layout = match self.nodes.get(&child.id) {
            Some(d) => d.layout,
            None => return,
        };
        self.layout.remove_child(parent_layout, child_layout);
        self.layout.mark_dirty(parent_layout);
        if let Some(p) = self.nodes.get_mut(&parent.id) {
            p.children.retain(|c| *c != child.id);
        }
    }

    /// Configure the layout-px-per-cell factor. Default is
    /// `(1.0, 1.0)`. Call BEFORE mounting if the author tree's
    /// stylesheet uses px values calibrated for a higher-DPI
    /// viewport (mobile / desktop). The backend tells Taffy that
    /// the viewport is `(cols * w, rows * h)` layout-px and
    /// divides every rendered frame by this factor on the way out
    /// to cells.
    pub fn set_cell_size(&mut self, w: f32, h: f32) {
        self.cell_size = (w.max(0.001), h.max(0.001));
    }

    /// Update the viewport size in cells. Next `render_to_grid` call
    /// uses the new size for the layout pass.
    pub fn set_viewport(&mut self, cols: u16, rows: u16) {
        self.viewport = (cols, rows);
        // Mirror into the framework's reactive viewport signal. The
        // terminal backend's "logical px" is one cell, so we push raw
        // cell counts. Cell-aware author code can multiply by
        // `cell_size` if it needs sub-cell math; the breakpoint use
        // case ("is the terminal wide enough for a sidebar?")
        // generally only cares about cell counts.
        runtime_shared::set_viewport_size(runtime_shared::ViewportSize {
            width: cols as f32,
            height: rows as f32,
        });
        // Forward the same cell counts into the mounted world's viewport
        // ctx (captured signal + deduped flush — the backend-web
        // resize-listener discipline). No-op unless an app is booted.
        newcore::forward_viewport(runtime_shared::ViewportSize {
            width: cols as f32,
            height: rows as f32,
        });
    }

    pub fn viewport(&self) -> (u16, u16) {
        self.viewport
    }

    /// Allocate a new node id and stash its data + layout-node mapping.
    fn alloc_node(&mut self, kind: NodeKind, content: String) -> TermNode {
        let id = self.next_id;
        self.next_id += 1;
        let layout = self.layout.new_node();
        self.layout_to_id.insert(layout, id);
        self.nodes.insert(
            id,
            NodeData {
                kind,
                content,
                on_click: None,
                style: None,
                layout,
                children: Vec::new(),
                fg: None,
                bg: None,
                gradient: None,
                opacity: 1.0,
                animated_opacity: None,
                translate_x: 0.0,
                translate_y: 0.0,
                animated_bg: None,
                animated_fg: None,
                prop_fg: None,
                static_translate_x: None,
                static_translate_y: None,
                toggle_value: false,
                disabled: false,
                anim_phase: 0.0,
                static_z: 0.0,
                animated_z: None,
                input: None,
                scroll_axis: runtime_shared::ScrollAxis::Vertical,
                scroll_x: 0.0,
                scroll_y: 0.0,
                on_scroll: None,
                focusable: false,
                view_input: node::ViewInput::default(),
            },
        );
        TermNode { id }
    }

    /// Walk the backend's nodes and find the root view (no parent
    /// edge in the layout tree). The application root is always the
    /// first node created (`id == 1`); any other parentless node is
    /// a transient orphan from a mid-flight tree mutation (e.g. a
    /// navigator screen that's been detached but not yet destroyed).
    /// Returns the LOWEST-id root so a stale orphan can't usurp the
    /// real root — `HashMap` iteration order is otherwise
    /// non-deterministic, which surfaced as the docs-on-terminal
    /// bug where alternating renders picked the orphan and painted
    /// it at viewport origin, overlaying the sidebar.
    pub(crate) fn find_root(&self) -> Option<u32> {
        let mut best: Option<u32> = None;
        for (id, data) in &self.nodes {
            if self.layout.is_root(data.layout) {
                best = Some(match best {
                    Some(b) => b.min(*id),
                    None => *id,
                });
            }
        }
        best
    }

    /// Dispatch a mouse-left click at terminal-cell coordinates
    /// `(col, row)`. Walks the laid-out tree deepest-first; the first
    /// hit (a) fires its `on_click` if it has one, OR (b) sets focus
    /// if it's a TextInput. A click that lands somewhere with no
    /// handler clears any active focus (the "click outside to blur"
    /// posture every desktop UI ships).
    ///
    /// Must be called after `render_to_grid` so the frame cache is
    /// populated.
    ///
    /// Hosts call this once per primary-button DOWN (the release is not
    /// an activation here), which is what makes it fire a pressable in
    /// either `PressActivation` mode exactly once, at the down.
    pub fn dispatch_click(&mut self, col: u16, row: u16) -> ClickOutcome {
        let Some(root) = self.find_root() else { return ClickOutcome::Unhandled };
        let mut hit: Option<HitTarget> = None;
        self.hit_test_walk(root, 0.0, 0.0, None, None, col as f32, row as f32, &mut hit);
        match hit {
            Some(HitTarget::Handler(h, view)) => {
                // Clicking a button blurs any focused input — same
                // posture as a browser focus-blur on outside-click —
                // unless the button sits inside a focusable view, which
                // takes focus instead (a press inside a view focuses it).
                self.set_focus(view);
                // Hand the handler back to the host instead of
                // firing it here: the host holds an `&mut` borrow on
                // the backend across this call, and the handler's
                // `Signal::set` → reactive effect → `update_text`
                // chain would re-enter the same borrow and panic.
                ClickOutcome::HandlerFired(h)
            }
            Some(HitTarget::FocusInput(id)) => {
                self.set_focus(Some(id));
                // Place the cursor at the end of the value on click
                // — best terminal-app default for short text inputs.
                if let Some(d) = self.nodes.get_mut(&id) {
                    if let Some(input) = d.input.as_mut() {
                        input.cursor = input.value.chars().count();
                    }
                }
                ClickOutcome::FocusedInput
            }
            Some(HitTarget::FocusView(id)) => {
                self.set_focus(Some(id));
                ClickOutcome::FocusedInput
            }
            // A click on a disabled control is a click on something
            // that can't take it: it blurs like a click on empty space
            // (or focuses the focusable view it sits in).
            Some(HitTarget::Inert(view)) => {
                self.set_focus(view);
                ClickOutcome::Unhandled
            }
            None => {
                self.set_focus(None);
                ClickOutcome::Unhandled
            }
        }
    }

    /// Native inert state for the `disabled` prop
    /// (`StyleOps::set_disabled`). Was the trait's no-op default, so a
    /// disabled `text_input` still took focus on click and every keystroke
    /// edited its `InputState` (cursor moved, value redrawn) even though
    /// the vocabulary's gate dropped the `on_change`.
    ///
    /// The flag is read by `hit_test_walk` (a disabled node is an inert
    /// hit) and `dispatch_key`; disabling the focused input releases focus
    /// right here, since this backend owns `focused_id`.
    pub(crate) fn set_disabled(&mut self, node: &TermNode, disabled: bool) {
        let Some(data) = self.nodes.get_mut(&node.id) else { return };
        data.disabled = disabled;
        if disabled && self.focused_id == Some(node.id) {
            self.set_focus(None);
        }
    }

    /// Move keyboard focus to `id` (a TextInput or a focusable view) or to
    /// nothing. A focusable view that loses or takes focus hears it through
    /// its own-focus handler on a microtask: this runs under the host's
    /// `borrow_mut` (a click, a key), and the handler writes signals whose
    /// effects come back into the backend.
    pub(crate) fn set_focus(&mut self, id: Option<u32>) {
        let old = self.focused_id;
        if old == id {
            return;
        }
        self.focused_id = id;
        for (nid, focused) in [(old, false), (id, true)] {
            let handler = nid.and_then(|n| self.nodes.get(&n)).and_then(|d| d.view_input.own_focus.clone());
            if let Some(h) = handler {
                runtime_shared::scheduling::schedule_microtask(move || h(focused));
            }
        }
    }

    /// `InputOps::set_focusable`. Turning it off while the view holds
    /// focus drops focus.
    pub(crate) fn set_view_focusable(&mut self, id: u32, focusable: bool) {
        let Some(data) = self.nodes.get_mut(&id) else { return };
        data.focusable = focusable;
        if !focusable && self.focused_id == Some(id) {
            self.set_focus(None);
        }
    }

    /// `ViewHandle::focus`: a no-op on a view that isn't focusable or is
    /// disabled.
    pub(crate) fn focus_view(&mut self, id: u32) {
        if self.nodes.get(&id).is_some_and(|d| d.focusable && !d.disabled) {
            self.set_focus(Some(id));
        }
    }

    /// `ViewHandle::blur`: drops focus if this view holds it.
    pub(crate) fn blur_view(&mut self, id: u32) {
        if self.focused_id == Some(id) {
            self.set_focus(None);
        }
    }

    /// The focused view's handlers, when focus is on an enabled focusable
    /// view.
    fn focused_view_input(&self) -> Option<node::ViewInput> {
        let data = self.nodes.get(&self.focused_id?)?;
        (data.focusable && !data.disabled).then(|| data.view_input.clone())
    }

    #[allow(clippy::too_many_arguments)]
    fn hit_test_walk(
        &self,
        id: u32,
        parent_x: f32,
        parent_y: f32,
        scroll: Option<scroll::EnclosingScroll>,
        view: Option<u32>,
        col: f32,
        row: f32,
        out: &mut Option<HitTarget>,
    ) {
        let Some(data) = self.nodes.get(&id) else { return };
        // A `display: none` subtree isn't painted, so nothing in it is hit.
        if data.style.as_ref().is_some_and(|s| s.is_display_none()) {
            return;
        }
        // The innermost enabled focusable view this node is in (or is).
        let view = if data.focusable && !data.disabled { Some(id) } else { view };
        let frame = self.layout.frame_of(data.layout);
        let (cw, ch) = self.cell_size;
        // Static + animated translate compose the same way at hit-
        // test as at paint, otherwise click rects drift away from
        // what the user can see.
        let static_tx = data
            .static_translate_x
            .as_ref()
            .map(|l| render::resolve_length_against(l, frame.width))
            .unwrap_or(0.0);
        let static_ty = data
            .static_translate_y
            .as_ref()
            .map(|l| render::resolve_length_against(l, frame.height))
            .unwrap_or(0.0);
        // Convert frame from layout px to cell space (parent_x/y are
        // already in cells, click coords are in cells). A sticky node's
        // pin shifts it exactly as the paint walk does.
        let (pin_x, pin_y) = self.sticky_shift(data, scroll);
        let x = parent_x + (frame.x + data.translate_x + static_tx) / cw + pin_x;
        let y = parent_y + (frame.y + data.translate_y + static_ty) / ch + pin_y;
        let w = frame.width / cw;
        let h = frame.height / ch;
        // Snap to whole-cell coverage that EXACTLY mirrors the paint
        // pass: `paint_text` uses `y0 = y.floor()` and
        // `max_rows = h.ceil()`, so painted rows are
        // `[floor(y), floor(y) + ceil(h))`. The earlier snap used
        // `ceil(y + h)` for the bottom — equivalent only when `y` is
        // integer-aligned. For a Link at `y=2.25, h=2.0`, that
        // computed `ceil(4.25)=5` and the hit area extended ONE ROW
        // BELOW the visible content. Clicking the bottom-edge cell
        // of one Link then hit-test-matched the NEXT Link (because
        // its top row was inside the phantom row), dispatching the
        // wrong route — which surfaced as "the sidebar disappears
        // when I click the bottom of a NavLink" since the wrong
        // Link's mount path put the navigator into an unexpected
        // state. Reproducing the paint snap closes the gap.
        let cell_left = x.floor();
        let cell_right = x.floor() + w.ceil();
        let cell_top = y.floor();
        let cell_bottom = y.floor() + h.ceil();
        let inside = col >= cell_left
            && col < cell_right
            && row >= cell_top
            && row < cell_bottom;
        if !inside {
            return;
        }
        // Apply the same scroll-offset, clip, AND per-level floor
        // semantics the renderer uses. The renderer floors
        // `parent_x/y` at each recursion so cumulative fractional
        // drift gets snapped per level (see paint_node). Without
        // mirroring that here, a fractional `scroll_y` (which
        // happens whenever `content_h - viewport_h` doesn't land on
        // a cell boundary — e.g. the docs sidebar's max scroll is
        // 64.75) causes the cumulative hit-test y to round up to a
        // different integer than the paint's floored cascade. The
        // symptom was the toggle appearing at row N visually but
        // only firing on a click at row N+1.
        let (child_off_x, child_off_y) = if matches!(data.kind, NodeKind::ScrollView) {
            (data.scroll_x, data.scroll_y)
        } else {
            (0.0, 0.0)
        };
        let next_parent_x = (x - child_off_x).floor();
        let next_parent_y = (y - child_off_y).floor();
        let child_scroll = self.child_scroll_context(data, scroll);
        // Children paint on top of the parent; visually-topmost wins
        // the hit. Walk siblings highest-z first so a planet-in-front
        // captures the click instead of a button behind it.
        let mut ordered = self.children_in_z_order(&data.children);
        ordered.reverse();
        for child in ordered {
            self.hit_test_walk(
                child,
                next_parent_x,
                next_parent_y,
                child_scroll,
                view,
                col,
                row,
                out,
            );
            if out.is_some() {
                return;
            }
        }
        if out.is_some() {
            return;
        }
        if data.disabled && (data.on_click.is_some() || matches!(data.kind, NodeKind::TextInput)) {
            *out = Some(HitTarget::Inert(view));
        } else if let Some(handler) = &data.on_click {
            *out = Some(HitTarget::Handler(handler.clone(), view));
        } else if matches!(data.kind, NodeKind::TextInput) {
            *out = Some(HitTarget::FocusInput(id));
        } else if view == Some(id) {
            *out = Some(HitTarget::FocusView(id));
        }
    }

    /// Dispatch a mouse-wheel scroll at `(col, row)`. `delta_y` is in
    /// cells (positive = scroll content up = reveal content below);
    /// `delta_x` is the horizontal counterpart. Walks the rendered
    /// tree deepest-first and adjusts the innermost
    /// [`NodeKind::ScrollView`] whose frame contains the point: each
    /// delta moves the offset of the axis it names when the scroller
    /// scrolls that axis (`ScrollAxis::Both` takes both), clamped
    /// against the laid-out content size.
    ///
    /// Returns `true` if a scroll view consumed the event. The host
    /// can use that to suppress fallback behavior (page-wide scroll
    /// gestures, etc.).
    ///
    /// Must be called after `render_to_grid` so the frame cache is
    /// populated — same precondition as [`Self::dispatch_click`].
    pub fn dispatch_scroll(
        &mut self,
        col: u16,
        row: u16,
        delta_x: f32,
        delta_y: f32,
    ) -> bool {
        let Some(root) = self.find_root() else { return false };
        let mut target: Option<u32> = None;
        self.scroll_hit_walk(root, 0.0, 0.0, None, col as f32, row as f32, &mut target);
        let Some(id) = target else { return false };
        self.apply_scroll_delta(id, delta_x, delta_y);
        true
    }

    /// Find the innermost ScrollView containing `(col, row)`. Mirrors
    /// `hit_test_walk` but matches on kind rather than on `on_click`
    /// presence — and keeps walking past intermediate ScrollViews so
    /// nested ones (e.g. a horizontal carousel inside a vertical
    /// page-scroll) resolve to the deepest match. Visually-topmost
    /// (highest z) wins, same posture as click hit-testing.
    #[allow(clippy::too_many_arguments)]
    fn scroll_hit_walk(
        &self,
        id: u32,
        parent_x: f32,
        parent_y: f32,
        scroll: Option<scroll::EnclosingScroll>,
        col: f32,
        row: f32,
        out: &mut Option<u32>,
    ) {
        let Some(data) = self.nodes.get(&id) else { return };
        let frame = self.layout.frame_of(data.layout);
        let (cw, ch) = self.cell_size;
        let static_tx = data
            .static_translate_x
            .as_ref()
            .map(|l| render::resolve_length_against(l, frame.width))
            .unwrap_or(0.0);
        let static_ty = data
            .static_translate_y
            .as_ref()
            .map(|l| render::resolve_length_against(l, frame.height))
            .unwrap_or(0.0);
        let (pin_x, pin_y) = self.sticky_shift(data, scroll);
        let x = parent_x + (frame.x + data.translate_x + static_tx) / cw + pin_x;
        let y = parent_y + (frame.y + data.translate_y + static_ty) / ch + pin_y;
        let w = frame.width / cw;
        let h = frame.height / ch;
        let inside = col >= x && col < x + w && row >= y && row < y + h;
        if !inside {
            return;
        }
        // Recurse into children with the scroll-offset applied so the
        // hit walk matches what the user sees. Without this, a nested
        // ScrollView would appear to "be" at its laid-out position
        // even after its parent has scrolled past it.
        let (child_off_x, child_off_y) = if matches!(data.kind, NodeKind::ScrollView) {
            (data.scroll_x, data.scroll_y)
        } else {
            (0.0, 0.0)
        };
        let child_scroll = self.child_scroll_context(data, scroll);
        let mut ordered = self.children_in_z_order(&data.children);
        ordered.reverse();
        for child in ordered {
            self.scroll_hit_walk(
                child,
                x - child_off_x,
                y - child_off_y,
                child_scroll,
                col,
                row,
                out,
            );
            if out.is_some() {
                return;
            }
        }
        // No child claimed it; if THIS node is a ScrollView, it
        // becomes the hit. Otherwise the walk unwinds and an outer
        // ScrollView (if any) may claim it.
        if matches!(data.kind, NodeKind::ScrollView) {
            *out = Some(id);
        }
    }

    /// Mutate the ScrollView's scroll offset on each axis it scrolls
    /// (`delta_x` → `scroll_x`, `delta_y` → `scroll_y`; `Both` takes
    /// both), each clamped to `[0, content - viewport]` on its own axis.
    /// A non-scrolling axis stays at 0. Content size is
    /// [`Self::scroll_content_cells`]. Fires `on_scroll` with both
    /// offsets after the change.
    fn apply_scroll_delta(&mut self, id: u32, delta_x: f32, delta_y: f32) {
        let Some(data) = self.nodes.get(&id) else { return };
        if !matches!(data.kind, NodeKind::ScrollView) {
            return;
        }
        let (cw, ch) = self.cell_size;
        let frame = self.layout.frame_of(data.layout);
        let (content_w, content_h) = self.scroll_content_cells(data);
        let max_x = (content_w - frame.width / cw).max(0.0);
        let max_y = (content_h - frame.height / ch).max(0.0);
        // Apply the clamped offset; capture the resulting values +
        // a clone of the callback so we can release the `&mut self`
        // borrow before invoking the user callback (which may
        // re-enter the backend through a Signal write).
        let (new_x, new_y, cb) = if let Some(d) = self.nodes.get_mut(&id) {
            let axis = d.scroll_axis;
            d.scroll_x = scroll::step_offset(axis.scrolls_x(), d.scroll_x, delta_x, max_x);
            d.scroll_y = scroll::step_offset(axis.scrolls_y(), d.scroll_y, delta_y, max_y);
            (d.scroll_x, d.scroll_y, d.on_scroll.clone())
        } else {
            return;
        };
        if let Some(cb) = cb {
            cb(new_x, new_y);
        }
    }

    /// Dispatch a key event: the app-level keyboard sink sees every press
    /// AND release; a press it doesn't claim then goes to the focused
    /// TextInput, if any. Returns `true` if the key was consumed (claimed
    /// by the sink or taken by an input) — the host should suppress its
    /// `on_key` callback in that case.
    ///
    /// While a focusable view holds focus, the view's handlers run first
    /// and the sink after them (see [`Self::dispatch_key_to_view`]).
    ///
    /// Hosts that hold the backend in a `RefCell` should call
    /// [`Self::dispatch_key_in`] instead: it runs the sink with the
    /// backend unborrowed. Through `&mut self` the sink runs while the
    /// caller's borrow is live, so a listener added/removed mid-dispatch
    /// finds the backend busy and the dispatcher applies the install
    /// change on its next microtask (`try_borrow_mut` + retry) — correct,
    /// just one tick later.
    pub fn dispatch_key(&mut self, key: &TerminalKey) -> bool {
        if key_is_activity(key) {
            report_user_activity();
        }
        if let Some(view) = self.focused_view_input() {
            return Self::dispatch_key_to_view(&view, self.keyboard_sink.clone(), key);
        }
        if let Some(sink) = self.keyboard_sink.clone() {
            if Self::run_sink(&sink, key) {
                return true;
            }
        }
        self.dispatch_key_to_input(key)
    }

    /// [`Self::dispatch_key`] for a `RefCell`-held backend (what the
    /// terminal host has). The sink is cloned out under a short shared
    /// borrow and called with NO borrow held: its listeners may add or
    /// remove listeners, which re-enters `set_keyboard_sink` on this
    /// backend through `try_borrow_mut`, and may write signals whose
    /// effects touch the backend. Only the focused-input path then
    /// borrows mutably.
    pub fn dispatch_key_in(backend: &RefCell<Self>, key: &TerminalKey) -> bool {
        if key_is_activity(key) {
            report_user_activity();
        }
        let (view, sink) = {
            let b = backend.borrow();
            (b.focused_view_input(), b.keyboard_sink.clone())
        };
        if let Some(view) = view {
            return Self::dispatch_key_to_view(&view, sink, key);
        }
        if let Some(sink) = sink {
            if Self::run_sink(&sink, key) {
                return true;
            }
        }
        backend.borrow_mut().dispatch_key_to_input(key)
    }

    /// A key while a focusable view holds focus: the view's `on_key_down`
    /// (or `on_key_up` for a release), then the app sink, which hears the
    /// key even when the view prevented it. A press neither prevented that
    /// types one character with no Ctrl or Meta becomes the view's
    /// `on_text` (`Typed`). `true` when the key was prevented or became
    /// text. Every handler is called with no backend borrow held (from
    /// [`Self::dispatch_key_in`]).
    fn dispatch_key_to_view(
        view: &node::ViewInput,
        sink: Option<runtime_shared::primitives::key::KeyboardSink>,
        key: &TerminalKey,
    ) -> bool {
        use runtime_shared::{KeyOutcome, TextEvent, TextEventSource};
        let handler = if key.pressed { view.down.clone() } else { view.up.clone() };
        let mut prevented = handler.is_some_and(|h| h(&view_key_event(key)) == KeyOutcome::PreventDefault);
        if let Some(sink) = sink {
            prevented |= Self::run_sink(&sink, key);
        }
        if prevented {
            return true;
        }
        if !key.pressed || key.ctrl || key.meta {
            return false;
        }
        let Some(on_text) = view.text.as_ref() else { return false };
        let mut chars = key.key.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if !c.is_control() => {
                on_text(&TextEvent::new(key.key.clone(), TextEventSource::Typed));
                true
            }
            _ => false,
        }
    }

    /// Text the terminal pasted (bracketed paste, crossterm
    /// `Event::Paste`). A focused view with `on_text` gets it whole as
    /// `Paste`; a focused TextInput inserts it at the caret, without line
    /// breaks or other control characters (it is one line). `true` when
    /// something took it. Same borrow discipline as
    /// [`Self::dispatch_key_in`].
    pub fn dispatch_paste_in(backend: &RefCell<Self>, text: &str) -> bool {
        use runtime_shared::{TextEvent, TextEventSource};
        report_user_activity();
        if text.is_empty() {
            return false;
        }
        let (has_focus, view) = {
            let b = backend.borrow();
            (b.focused_id.is_some(), b.focused_view_input())
        };
        if let Some(view) = view {
            return match view.text {
                Some(on_text) => {
                    on_text(&TextEvent::new(text, TextEventSource::Paste));
                    true
                }
                None => false,
            };
        }
        has_focus && backend.borrow_mut().insert_into_input(text)
    }

    /// Insert `text` at the focused TextInput's caret and report the new
    /// value through its `on_change` (on a microtask, as typing does).
    fn insert_into_input(&mut self, text: &str) -> bool {
        let Some(id) = self.focused_id else { return false };
        let Some(data) = self.nodes.get_mut(&id) else { return false };
        if data.disabled || !matches!(data.kind, NodeKind::TextInput) {
            return false;
        }
        let Some(input) = data.input.as_mut() else { return false };
        let insert: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
        if insert.is_empty() {
            return true;
        }
        let mut chars: Vec<char> = input.value.chars().collect();
        let at = input.cursor.min(chars.len());
        chars.splice(at..at, insert.iter().copied());
        input.value = chars.into_iter().collect();
        input.cursor = at + insert.len();
        let (value, on_change) = (input.value.clone(), input.on_change.clone());
        runtime_shared::scheduling::schedule_microtask(move || on_change(value));
        true
    }

    /// The terminal stopped receiving keys (focus-out). Releases for keys
    /// still held won't arrive, so the sink synthesizes them. Same borrow
    /// discipline as [`Self::dispatch_key_in`].
    ///
    /// Also the app-level pointer's focus loss (held buttons are
    /// released) and `AppState::focused = false`.
    pub fn focus_lost_in(backend: &RefCell<Self>) {
        let sink = backend.borrow().keyboard_sink.clone();
        if let Some(sink) = sink {
            sink.focus_lost();
        }
        let psink = backend.borrow().pointer_sink.clone();
        if let Some(psink) = psink {
            psink.focus_lost();
        }
        report_app_state(runtime_shared::app_state::AppStateChange::Focused(false));
    }

    /// The terminal regained focus (crossterm `FocusGained`):
    /// `AppState::focused = true`.
    pub fn focus_gained_in(_backend: &RefCell<Self>) {
        report_app_state(runtime_shared::app_state::AppStateChange::Focused(true));
    }

    /// Deliver one mouse event to the app-level pointer sink (see
    /// [`TerminalPointer`] for units). Returns `true` when a listener
    /// claimed it (`PreventDefault`) — the host then skips its own
    /// handling: the click dispatch for a `Down`, the scroll-view scroll
    /// for a `Wheel`. Returns `false` when no sink is installed.
    ///
    /// Also the terminal's `user_activity()` source: a `Down` or `Wheel`
    /// ticks the heartbeat whether or not a sink is installed or claims it.
    ///
    /// Same borrow discipline as [`Self::dispatch_key_in`]: the sink runs
    /// with the backend unborrowed.
    pub fn dispatch_pointer_in(backend: &RefCell<Self>, p: &TerminalPointer) -> bool {
        // Activity first, with no sink required: the host calls this for
        // EVERY mouse event (it is the front door ahead of
        // `dispatch_click` / `dispatch_scroll`), so this is the one place
        // a press or wheel is seen whether or not an app pointer listener
        // is live. Reporting from `dispatch_click` / `dispatch_scroll`
        // too would double-count each press.
        if pointer_is_activity(p) {
            report_user_activity();
        }
        let (sink, ev) = {
            let mut b = backend.borrow_mut();
            let Some(sink) = b.pointer_sink.clone() else { return false };
            let ev = pointer::app_pointer_event(p, b.cell_size, b.pointer_last);
            b.pointer_last = Some((ev.x, ev.y));
            (sink, ev)
        };
        matches!(sink.event(&ev), runtime_shared::KeyOutcome::PreventDefault)
    }

    /// Deliver one key to the app-level sink. `true` = claimed
    /// (`PreventDefault`).
    fn run_sink(sink: &runtime_shared::primitives::key::KeyboardSink, key: &TerminalKey) -> bool {
        use runtime_shared::primitives::key::{AppKeyEvent, KeyPhase};
        let ev = AppKeyEvent {
            phase: if key.pressed { KeyPhase::Down } else { KeyPhase::Up },
            key: key.key.clone(),
            code: key.code.clone(),
            repeat: key.pressed && key.repeat,
            shift: key.shift,
            ctrl: key.ctrl,
            alt: key.alt,
            meta: key.meta,
        };
        matches!(sink.key(&ev), runtime_shared::KeyOutcome::PreventDefault)
    }

    /// The focused-input half of [`Self::dispatch_key`]. Press-only: a
    /// release never edits.
    fn dispatch_key_to_input(&mut self, key: &TerminalKey) -> bool {
        if !key.pressed {
            return false;
        }
        let Some(id) = self.focused_id else { return false };
        let Some(data) = self.nodes.get(&id) else { return false };
        if !matches!(data.kind, NodeKind::TextInput) {
            return false;
        }
        // Belt to `set_disabled`'s focus release: a disabled input never
        // takes a keystroke, however it came to hold focus.
        if data.disabled {
            self.set_focus(None);
            return false;
        }
        // Compute the proposed mutation against a local copy first
        // so the `on_key_down` callback (which may read backend
        // state) doesn't see partially-updated text.
        let (key_name, ev) = make_key_event(key, data);
        let on_key_down = data.input.as_ref().and_then(|i| i.on_key_down.clone());

        if let Some(handler) = on_key_down {
            if matches!(handler(&ev), runtime_shared::KeyOutcome::PreventDefault) {
                return true;
            }
        }
        self.apply_key_default(id, &key_name);
        true
    }
}

/// What a click hit. The `Option<u32>` on `Handler` and `Inert` is the
/// innermost enabled focusable view the hit sits in: the click focuses it.
#[derive(Clone)]
enum HitTarget {
    Handler(Rc<dyn Fn()>, Option<u32>),
    FocusInput(u32),
    /// A focusable view, hit where nothing inside it handles the click.
    FocusView(u32),
    /// The click landed on a `disabled` control. It is still the hit —
    /// the walk stops here rather than falling through to an enabled
    /// ancestor's `on_click` (a disabled button inside a pressable card
    /// must not fire the card, matching a disabled `<button>` on web) —
    /// but it does nothing: no handler, no focus of its own.
    Inert(Option<u32>),
}

/// Report an app-situation change from a host callback and queue the
/// world flush that commits it into author signals.
fn report_app_state(change: runtime_shared::app_state::AppStateChange) {
    runtime_shared::app_state::report(change);
    newcore::schedule_flush();
}

/// Feed the app-wide `user_activity()` heartbeat
/// (`runtime_shared::user_activity`) and queue the flush that commits it
/// when it ticked. Observe-only: called from the input entry points
/// before (and regardless of) the sink / host handling, so a press a
/// listener claims with `PreventDefault` is still activity.
fn report_user_activity() {
    if runtime_shared::user_activity::report() {
        newcore::schedule_flush();
    }
}

/// Whether a key event is user activity: every press, auto-repeat
/// included (holding a key is using the app). Releases are not — they
/// follow a press that already counted, and a terminal that reports
/// releases would otherwise tick twice per keystroke.
fn key_is_activity(key: &TerminalKey) -> bool {
    key.pressed
}

/// Whether a mouse event is user activity: a button going down or a
/// wheel notch. Moves and releases are not (the activity contract is
/// press / key / wheel, the same set every backend reports — hover is
/// not "using the app").
fn pointer_is_activity(p: &TerminalPointer) -> bool {
    matches!(p.kind, TerminalPointerKind::Down(_) | TerminalPointerKind::Wheel(..))
}

/// Host-side key event. Re-defined here so the backend doesn't pull
/// in `crossterm` as a dep. The host converts.
#[derive(Clone, Debug)]
pub struct TerminalKey {
    /// Web `KeyboardEvent.key` vocabulary (`"a"`, `"Enter"`, `" "`).
    pub key: String,
    /// Web `KeyboardEvent.code` vocabulary (`"KeyA"`, `"Digit1"`,
    /// `"Space"`). Terminals report characters, not physical keys, so this
    /// is a best-effort derivation from the key ([`code_for_key`]) — it
    /// follows the layout (AZERTY "a" → `"KeyA"`) and can't tell left
    /// from right modifiers. Empty when there's no sensible code.
    pub code: String,
    /// `true` for a press (or auto-repeat), `false` for a release.
    /// Terminals only report releases under the kitty keyboard protocol;
    /// elsewhere the host sends a release right after every press.
    pub pressed: bool,
    /// Auto-repeat of a held key (kitty protocol `Repeat`).
    pub repeat: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

impl TerminalKey {
    /// A fresh press of `key` with no modifiers; `code` derived via
    /// [`code_for_key`].
    pub fn press(key: impl Into<String>) -> Self {
        let key = key.into();
        TerminalKey {
            code: code_for_key(&key).to_string(),
            key,
            pressed: true,
            repeat: false,
            shift: false,
            ctrl: false,
            alt: false,
            meta: false,
        }
    }

    /// The release matching this key (same key/code/modifiers).
    pub fn released(&self) -> Self {
        TerminalKey { pressed: false, repeat: false, ..self.clone() }
    }
}

/// Best-effort Web `KeyboardEvent.code` for a Web `key` value, assuming a
/// US layout — terminals don't report physical keys, so this is what a
/// terminal-hosted game gets. Letters → `KeyX` (either case), digits →
/// `DigitN`, US-layout punctuation → its key (shifted symbols map to the
/// key that types them: `"!"` → `"Digit1"`), named keys → themselves.
/// Empty when unknown.
pub fn code_for_key(key: &str) -> &'static str {
    const LETTERS: [&str; 26] = [
        "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK",
        "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV",
        "KeyW", "KeyX", "KeyY", "KeyZ",
    ];
    const DIGITS: [&str; 10] = [
        "Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8",
        "Digit9",
    ];
    const FKEYS: [&str; 24] = [
        "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14",
        "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
    ];
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphabetic() {
            return LETTERS[(c.to_ascii_lowercase() as u8 - b'a') as usize];
        }
        if c.is_ascii_digit() {
            return DIGITS[(c as u8 - b'0') as usize];
        }
        return match c {
            ' ' => "Space",
            '!' => "Digit1",
            '@' => "Digit2",
            '#' => "Digit3",
            '$' => "Digit4",
            '%' => "Digit5",
            '^' => "Digit6",
            '&' => "Digit7",
            '*' => "Digit8",
            '(' => "Digit9",
            ')' => "Digit0",
            '-' | '_' => "Minus",
            '=' | '+' => "Equal",
            '[' | '{' => "BracketLeft",
            ']' | '}' => "BracketRight",
            '\\' | '|' => "Backslash",
            ';' | ':' => "Semicolon",
            '\'' | '"' => "Quote",
            '`' | '~' => "Backquote",
            ',' | '<' => "Comma",
            '.' | '>' => "Period",
            '/' | '?' => "Slash",
            _ => "",
        };
    }
    if let Some(n) = key.strip_prefix('F').and_then(|n| n.parse::<usize>().ok()) {
        if (1..=24).contains(&n) {
            return FKEYS[n - 1];
        }
    }
    match key {
        "Enter" => "Enter",
        "Escape" => "Escape",
        "Tab" => "Tab",
        "Backspace" => "Backspace",
        "Delete" => "Delete",
        "Insert" => "Insert",
        "Home" => "Home",
        "End" => "End",
        "PageUp" => "PageUp",
        "PageDown" => "PageDown",
        "ArrowUp" => "ArrowUp",
        "ArrowDown" => "ArrowDown",
        "ArrowLeft" => "ArrowLeft",
        "ArrowRight" => "ArrowRight",
        "CapsLock" => "CapsLock",
        // Side unknowable from a terminal; report the left key.
        "Shift" => "ShiftLeft",
        "Control" => "ControlLeft",
        "Alt" => "AltLeft",
        "Meta" => "MetaLeft",
        _ => "",
    }
}

/// A focusable view's `KeyEvent`: no selection, the source a keyboard.
fn view_key_event(key: &TerminalKey) -> runtime_shared::primitives::key::KeyEvent {
    runtime_shared::primitives::key::KeyEvent {
        key: key.key.clone(),
        shift: key.shift,
        ctrl: key.ctrl,
        alt: key.alt,
        meta: key.meta,
        ..Default::default()
    }
}

fn make_key_event(
    key: &TerminalKey,
    data: &node::NodeData,
) -> (String, runtime_shared::primitives::key::KeyEvent) {
    let cursor = data
        .input
        .as_ref()
        .map(|i| i.cursor)
        .unwrap_or(0);
    let ev = runtime_shared::primitives::key::KeyEvent {
        key: key.key.clone(),
        shift: key.shift,
        ctrl: key.ctrl,
        alt: key.alt,
        meta: key.meta,
        // Single-line, no selection range — selection_start and
        // selection_end both report the caret. Char-indexed; the
        // framework docs say UTF-16 code units, but author code
        // that doesn't index into the string won't observe the
        // difference. Inputs > BMP are rare in terminal use.
        selection_start: cursor,
        selection_end: cursor,
        ..Default::default()
    };
    (key.key.clone(), ev)
}

// =========================================================================
// Backend trait impl
// =========================================================================


#[cfg(test)]
mod regression_tests {
    use super::*;
    use runtime_shared::{
        accessibility::AccessibilityProps, animation::AnimProp, StyleRules, Tokenized,
    };
    // The mechanism lives on the capability traits, so the unit tests
    // reach it through them.
    use runtime_vocabulary::caps::{AnimationOps, ExternalOps, StyleOps, ViewOps};
    use std::rc::Rc;

    /// `apply_style` replay must not clobber an in-flight animated
    /// opacity. Reproduces the hot-patch-on-terminal bug where the
    /// welcome wrapper's static `opacity: 0.0` (re-emitted by the
    /// dev-server's snapshot) overwrote the animation-driven
    /// `opacity: 1.0`, making every save flash the scene back to
    /// invisible until the next animation tick arrived.
    #[test]
    fn apply_style_does_not_overwrite_animated_opacity() {
        let mut be = TerminalBackend::new();
        let node = be.create_view(&AccessibilityProps::default());

        // Animation drives opacity up to 1.0.
        be.set_animated_f32(&node, AnimProp::Opacity, 1.0);

        // Now the dev-server replays the static stylesheet, which
        // declares `opacity: 0.0`. Pre-fix this overwrote the
        // animation-driven value; post-fix, the animated slot
        // wins.
        let style = Rc::new(StyleRules {
            opacity: Some(Tokenized::Literal(0.0)),
            ..Default::default()
        });
        be.apply_style(&node, &style);

        let data = be.nodes.get(&node.id).expect("node still present");
        assert_eq!(data.opacity, 0.0, "static slot must reflect stylesheet");
        assert_eq!(
            data.animated_opacity,
            Some(1.0),
            "animated slot must survive apply_style replay"
        );
    }

    /// A style with `opacity` flipping to one without it stayed at the old
    /// value: `opacity` alone was only written when stated.
    #[test]
    fn regression_terminal_dropped_opacity_kept_its_old_value() {
        let mut be = TerminalBackend::new();
        let node = be.create_view(&AccessibilityProps::default());
        be.apply_style(&node, &Rc::new(StyleRules {
            opacity: Some(Tokenized::Literal(0.5)),
            ..Default::default()
        }));
        assert_eq!(be.nodes[&node.id].opacity, 0.5);
        be.apply_style(&node, &Rc::new(StyleRules::default()));
        assert_eq!(be.nodes[&node.id].opacity, 1.0);
    }

    fn char_key(c: &str) -> TerminalKey {
        TerminalKey::press(c)
    }

    fn input_value(be: &TerminalBackend, node: &TermNode) -> String {
        be.nodes[&node.id].input.as_ref().expect("text_input state").value.clone()
    }

    /// Regression: `set_disabled` was the trait's no-op default here, so a
    /// disabled `text_input` still took focus on click and every keystroke
    /// edited it (value + cursor redrawn) — the vocabulary's gate only
    /// dropped the `on_change`. Fails pre-fix: the click focuses the field
    /// and the key lands in its value.
    #[test]
    fn regression_terminal_disabled_text_input_still_editable() {
        use runtime_vocabulary::caps::{LifecycleOps, TextInputOps};
        let mut be = TerminalBackend::new();
        be.set_viewport(20, 3);
        let input = be.create_text_input(
            "ab",
            None,
            Rc::new(|_| {}),
            None,
            None,
            false,
            &AccessibilityProps::default(),
        );
        be.finish(input);
        be.render_to_grid();

        be.set_disabled(&input, true);
        assert!(matches!(be.dispatch_click(0, 0), ClickOutcome::Unhandled), "no focus on click");
        assert_eq!(be.focused_id, None);
        be.dispatch_key(&char_key("x"));
        assert_eq!(input_value(&be, &input), "ab", "a disabled field is not edited");

        // Enabled again: the same click focuses and typing edits.
        be.set_disabled(&input, false);
        assert!(matches!(be.dispatch_click(0, 0), ClickOutcome::FocusedInput));
        be.dispatch_key(&char_key("x"));
        assert_eq!(input_value(&be, &input), "abx");

        // Disabling the FOCUSED field releases focus at once, and a key
        // that follows is not delivered.
        be.set_disabled(&input, true);
        assert_eq!(be.focused_id, None, "a field that goes disabled drops its focus");
        be.dispatch_key(&char_key("y"));
        assert_eq!(input_value(&be, &input), "abx");
    }

    /// A click on a disabled pressable is inert at the backend: its own
    /// handler is not handed back (pre-fix it was — only the vocabulary's
    /// press block stood between the click and the callback), AND it stops
    /// there rather than falling through to an enclosing card's `on_click`
    /// (a disabled `<button>` on web swallows the click too).
    #[test]
    fn regression_terminal_disabled_pressable_still_takes_the_click() {
        use runtime_scene::Host;
        use runtime_vocabulary::caps::{LifecycleOps, PressableOps};
        let mut be = TerminalBackend::new();
        be.set_viewport(20, 3);
        let card_fired = Rc::new(std::cell::Cell::new(false));
        let cf = card_fired.clone();
        let mut card = be.create_pressable(Rc::new(move || cf.set(true)), &AccessibilityProps::default());
        let inner_fired = Rc::new(std::cell::Cell::new(false));
        let inf = inner_fired.clone();
        let inner = be.create_pressable(Rc::new(move || inf.set(true)), &AccessibilityProps::default());
        be.apply_style(
            &inner,
            &Rc::new(StyleRules {
                width: Some(Tokenized::Literal(runtime_shared::Length::Px(5.0))),
                height: Some(Tokenized::Literal(runtime_shared::Length::Px(1.0))),
                ..Default::default()
            }),
        );
        be.insert(&mut card, inner);
        be.finish(card);
        be.render_to_grid();
        be.set_disabled(&inner, true);
        match be.dispatch_click(0, 0) {
            ClickOutcome::HandlerFired(h) => h(),
            _ => {}
        }
        assert!(!inner_fired.get(), "a disabled pressable's handler is not fired");
        assert!(!card_fired.get(), "the disabled child swallowed the click; the card must not fire");
    }

    /// `create_pressable_on_down` (whose trait default panics) builds a
    /// pressable the click hit-test fires once, and a down-mode pressable
    /// nested in a release-mode one fires alone — the outer never sees
    /// the click. Same with the modes swapped.
    #[test]
    fn down_pressable_fires_once_and_not_its_enclosing_pressable() {
        use runtime_scene::Host;
        use runtime_vocabulary::caps::{LifecycleOps, PressableOps};
        for (outer_down, inner_down) in [(false, true), (true, false), (true, true)] {
            let mut be = TerminalBackend::new();
            be.set_viewport(20, 3);
            let log: Rc<std::cell::RefCell<Vec<&'static str>>> = Rc::default();
            let mut make = |be: &mut TerminalBackend, down: bool, name: &'static str| {
                let l = log.clone();
                let f: Rc<dyn Fn()> = Rc::new(move || l.borrow_mut().push(name));
                if down {
                    be.create_pressable_on_down(f, &AccessibilityProps::default())
                } else {
                    be.create_pressable(f, &AccessibilityProps::default())
                }
            };
            let mut outer = make(&mut be, outer_down, "outer");
            let inner = make(&mut be, inner_down, "inner");
            be.apply_style(
                &inner,
                &Rc::new(StyleRules {
                    width: Some(Tokenized::Literal(runtime_shared::Length::Px(5.0))),
                    height: Some(Tokenized::Literal(runtime_shared::Length::Px(1.0))),
                    ..Default::default()
                }),
            );
            be.insert(&mut outer, inner);
            be.finish(outer);
            be.render_to_grid();
            let mut click = |col, row| {
                if let ClickOutcome::HandlerFired(h) = be.dispatch_click(col, row) {
                    h();
                }
            };
            click(0, 0);
            assert_eq!(log.borrow().as_slice(), &["inner"], "modes ({outer_down}, {inner_down})");
            click(0, 0);
            assert_eq!(log.borrow().as_slice(), &["inner", "inner"], "one fire per click");
        }
    }

    /// A disabled `toggle` is inert at the backend: the click that would
    /// flip it lands on an inert hit (its flip handler is not handed back).
    /// Before the vocabulary bound `toggle(disabled = …)`, `set_disabled`
    /// never reached a toggle, so this path was unreachable.
    #[test]
    fn disabled_toggle_is_not_flipped_by_a_click() {
        use runtime_vocabulary::caps::{LifecycleOps, ToggleOps};
        let mut be = TerminalBackend::new();
        be.set_viewport(20, 3);
        let flips = Rc::new(std::cell::Cell::new(0u32));
        let f = flips.clone();
        let toggle = be.create_toggle(false, Rc::new(move |_| f.set(f.get() + 1)), &AccessibilityProps::default());
        be.finish(toggle);
        be.render_to_grid();
        be.set_disabled(&toggle, true);
        assert!(matches!(be.dispatch_click(1, 0), ClickOutcome::Unhandled), "inert hit");
        be.set_disabled(&toggle, false);
        assert!(
            matches!(be.dispatch_click(1, 0), ClickOutcome::HandlerFired(_)),
            "re-enabled, the click reaches the toggle's flip handler"
        );
    }

    /// Regression: an unregistered external payload must render a
    /// placeholder, NOT panic. The caps DEFAULT `create_external` is
    /// `unimplemented!()`; the terminal backend has no external registry, so
    /// without the override every unsupported primitive family aborted the
    /// app at render time — the tutorial mounts `codeblock`, so local
    /// `--terminal` crashed with "create_external not implemented for this
    /// backend". The placeholder is the documented graceful-degradation
    /// path (mirrors macOS/iOS), and it is also what
    /// `missing_primitive_placeholder` routes through.
    #[test]
    fn create_external_renders_placeholder_instead_of_panicking() {
        let mut be = TerminalBackend::new();
        let node = be.create_external(
            std::any::TypeId::of::<()>(),
            "codeblock::CodeBlockProps",
            &(Rc::new(()) as Rc<dyn std::any::Any>),
            &AccessibilityProps::default(),
        );
        let data = be.nodes.get(&node.id).expect("placeholder node present");
        assert_eq!(data.kind, NodeKind::Text, "placeholder is a text node");
        assert!(
            data.content.contains("codeblock::CodeBlockProps")
                && data.content.contains("not supported"),
            "placeholder should name the unsupported external; got {:?}",
            data.content
        );
    }

    // -------------------------------------------------------------
    // App-level keyboard sink (key down + up, focus loss)
    // -------------------------------------------------------------

    use runtime_shared::key_input;
    use runtime_shared::primitives::key::{AppKeyEvent, KeyOutcome, KeyPhase, KeyboardSink};
    use std::cell::{Cell, RefCell};

    fn recording_sink(outcome: KeyOutcome) -> (KeyboardSink, Rc<RefCell<Vec<AppKeyEvent>>>, Rc<Cell<u32>>) {
        let log: Rc<RefCell<Vec<AppKeyEvent>>> = Rc::default();
        let lost = Rc::new(Cell::new(0));
        let (l, f) = (log.clone(), lost.clone());
        let sink = KeyboardSink::new(
            move |e| {
                l.borrow_mut().push(e.clone());
                outcome
            },
            move || f.set(f.get() + 1),
        );
        (sink, log, lost)
    }

    /// Regression: the terminal host dropped every non-press crossterm
    /// event and the backend's app-key hook was key-DOWN-only, so a game
    /// never learned a held key was released. Both phases now reach the
    /// sink, with a `code`.
    #[test]
    fn regression_terminal_app_keys_never_saw_releases() {
        use runtime_vocabulary::caps::AppEnvOps;
        let backend = RefCell::new(TerminalBackend::new());
        let (sink, log, lost) = recording_sink(KeyOutcome::Default);
        backend.borrow_mut().set_keyboard_sink(Some(sink));

        let w = TerminalKey::press("w");
        TerminalBackend::dispatch_key_in(&backend, &w);
        TerminalBackend::dispatch_key_in(&backend, &TerminalKey { repeat: true, ..w.clone() });
        TerminalBackend::dispatch_key_in(&backend, &w.released());
        TerminalBackend::focus_lost_in(&backend);

        let got: Vec<_> =
            log.borrow().iter().map(|e| (e.phase, e.key.clone(), e.code.clone(), e.repeat)).collect();
        assert_eq!(
            got,
            vec![
                (KeyPhase::Down, "w".to_string(), "KeyW".to_string(), false),
                (KeyPhase::Down, "w".to_string(), "KeyW".to_string(), true),
                (KeyPhase::Up, "w".to_string(), "KeyW".to_string(), false),
            ]
        );
        assert_eq!(lost.get(), 1, "focus loss reaches the sink");

        // `None` removes the sink: nothing more is delivered.
        backend.borrow_mut().set_keyboard_sink(None);
        TerminalBackend::dispatch_key_in(&backend, &w);
        TerminalBackend::focus_lost_in(&backend);
        assert_eq!(log.borrow().len(), 3);
        assert_eq!(lost.get(), 1);
    }

    /// A release reaches the sink but never edits a focused input; a key
    /// the sink claims never reaches the input at all.
    #[test]
    fn terminal_release_skips_input_and_prevent_default_claims() {
        use runtime_vocabulary::caps::{AppEnvOps, LifecycleOps, TextInputOps};
        let mut be = TerminalBackend::new();
        be.set_viewport(20, 3);
        let input = be.create_text_input("", None, Rc::new(|_| {}), None, None, false, &AccessibilityProps::default());
        be.finish(input.clone());
        be.render_to_grid();
        assert!(matches!(be.dispatch_click(0, 0), ClickOutcome::FocusedInput));

        let (sink, log, _) = recording_sink(KeyOutcome::Default);
        be.set_keyboard_sink(Some(sink));
        be.dispatch_key(&TerminalKey::press("a"));
        be.dispatch_key(&TerminalKey::press("a").released());
        assert_eq!(input_value(&be, &input), "a", "one press → one edit");
        assert_eq!(log.borrow().len(), 2);

        let (claiming, _, _) = recording_sink(KeyOutcome::PreventDefault);
        be.set_keyboard_sink(Some(claiming));
        assert!(be.dispatch_key(&TerminalKey::press("b")), "claimed → consumed");
        assert_eq!(input_value(&be, &input), "a");
    }

    /// Wire the real key dispatcher to `backend` the way
    /// `runtime_vocabulary::install_env_services` does (`try_borrow_mut`,
    /// `false` = busy → retry).
    fn wire_dispatcher(backend: &Rc<RefCell<TerminalBackend>>) {
        use runtime_vocabulary::caps::AppEnvOps;
        key_input::reset_for_tests();
        let weak = Rc::downgrade(backend);
        key_input::install_keyboard_host(Some(Rc::new(move |sink: Option<KeyboardSink>| {
            let Some(b) = weak.upgrade() else { return true };
            let Ok(mut b) = b.try_borrow_mut() else { return false };
            b.set_keyboard_sink(sink);
            true
        })));
    }

    /// Listeners that add/remove listeners while a key is being
    /// dispatched must not panic, through either entry point. Through
    /// `dispatch_key_in` (what the host uses) the backend is unborrowed
    /// while the sink runs, so the install change lands immediately.
    #[test]
    fn regression_terminal_listener_churn_during_key_dispatch() {
        let backend = Rc::new(RefCell::new(TerminalBackend::new()));
        wire_dispatcher(&backend);

        let held: Rc<RefCell<Vec<key_input::KeyListener>>> = Rc::default();
        let fired = Rc::new(Cell::new(0u32));
        let (h, f) = (held.clone(), fired.clone());
        // On every key: drop all held listeners (including itself) and
        // register a fresh one that does the same — maximal churn.
        fn churn(h: Rc<RefCell<Vec<key_input::KeyListener>>>, f: Rc<Cell<u32>>) -> key_input::KeyListener {
            key_input::add_listener(move |_e| {
                f.set(f.get() + 1);
                let old = std::mem::take(&mut *h.borrow_mut());
                drop(old);
                let next = churn(h.clone(), f.clone());
                h.borrow_mut().push(next);
                KeyOutcome::Default
            })
        }
        held.borrow_mut().push(churn(h, f));
        assert!(backend.borrow().keyboard_sink.is_some(), "installed on first listener");

        // RefCell entry point (the host's).
        TerminalBackend::dispatch_key_in(&backend, &TerminalKey::press("w"));
        TerminalBackend::dispatch_key_in(&backend, &TerminalKey::press("w").released());
        // `&mut self` entry point: the caller's borrow is live while the
        // sink runs; the dispatcher's install path must back off, not panic.
        backend.borrow_mut().dispatch_key(&TerminalKey::press("s"));
        backend.borrow_mut().dispatch_key(&TerminalKey::press("s").released());
        assert_eq!(fired.get(), 4, "the replacement listener sees each next key");
        assert!(backend.borrow().keyboard_sink.is_some());

        // The last listener removing itself mid-dispatch uninstalls the
        // sink right away through the RefCell entry point.
        let solo: Rc<RefCell<Option<key_input::KeyListener>>> = Rc::default();
        held.borrow_mut().clear();
        let s = solo.clone();
        *solo.borrow_mut() = Some(key_input::add_listener(move |_| {
            s.borrow_mut().take();
            KeyOutcome::Default
        }));
        TerminalBackend::dispatch_key_in(&backend, &TerminalKey::press("q"));
        assert!(backend.borrow().keyboard_sink.is_none(), "last listener gone → sink removed");
        key_input::reset_for_tests();
    }

    #[test]
    fn code_for_key_table() {
        let table = [
            ("a", "KeyA"),
            ("W", "KeyW"),
            ("0", "Digit0"),
            ("9", "Digit9"),
            ("!", "Digit1"),
            (" ", "Space"),
            ("-", "Minus"),
            ("+", "Equal"),
            ("[", "BracketLeft"),
            ("}", "BracketRight"),
            ("\\", "Backslash"),
            (";", "Semicolon"),
            ("'", "Quote"),
            ("`", "Backquote"),
            (",", "Comma"),
            (">", "Period"),
            ("?", "Slash"),
            ("Enter", "Enter"),
            ("Escape", "Escape"),
            ("Tab", "Tab"),
            ("Backspace", "Backspace"),
            ("ArrowUp", "ArrowUp"),
            ("PageDown", "PageDown"),
            ("F1", "F1"),
            ("F12", "F12"),
            ("F25", ""),
            ("Shift", "ShiftLeft"),
            ("é", ""),
            ("", ""),
        ];
        for (key, code) in table {
            assert_eq!(code_for_key(key), code, "{key:?}");
        }
    }

    // -------------------------------------------------------------
    // App-level pointer sink (through the real pointer dispatcher)
    // -------------------------------------------------------------

    use runtime_shared::pointer_input::{self, AppPointerEvent, MouseButton, PointerPhase};

    /// Wire the real pointer dispatcher to `backend` the way
    /// `runtime_vocabulary::install_env_services` does.
    fn wire_pointer(backend: &Rc<RefCell<TerminalBackend>>) {
        use pointer_input::PointerHostCommand as C;
        use runtime_vocabulary::caps::AppEnvOps;
        pointer_input::reset_for_tests();
        runtime_shared::app_state::reset_for_tests();
        let weak = Rc::downgrade(backend);
        pointer_input::install_pointer_host(Some(Rc::new(move |cmd: C| {
            let Some(b) = weak.upgrade() else { return true };
            let Ok(mut b) = b.try_borrow_mut() else { return false };
            match cmd {
                C::Sink(s) => b.set_pointer_sink(s),
                C::Lock(l) => b.set_pointer_lock(l),
                C::HideCursor(h) => b.set_cursor_hidden(h),
            }
            true
        })));
    }

    /// Mouse events reach app listeners with buttons, cell→px positions,
    /// move deltas and wheel amounts; `PreventDefault` reports claimed;
    /// focus loss releases held buttons; the last listener removes the
    /// sink.
    #[test]
    fn terminal_mouse_reaches_app_pointer_listeners() {
        let backend = Rc::new(RefCell::new(TerminalBackend::new()));
        backend.borrow_mut().set_cell_size(2.0, 4.0);
        wire_pointer(&backend);
        let seen: Rc<RefCell<Vec<AppPointerEvent>>> = Rc::default();
        let s = seen.clone();
        let listener = pointer_input::add_listener(move |e| {
            s.borrow_mut().push(e.clone());
            if e.phase == PointerPhase::Wheel {
                KeyOutcome::PreventDefault
            } else {
                KeyOutcome::Default
            }
        });
        assert!(backend.borrow().pointer_sink.is_some(), "installed for the listener");

        let d = |p: TerminalPointer| TerminalBackend::dispatch_pointer_in(&backend, &p);
        assert!(!d(TerminalPointer::new(TerminalPointerKind::Move, 1, 1)));
        assert!(!d(TerminalPointer::new(TerminalPointerKind::Down(MouseButton::Primary), 3, 2)));
        assert!(pointer_input::is_button_down(MouseButton::Primary));
        assert!(d(TerminalPointer::new(TerminalPointerKind::Wheel(0.0, 1.0), 3, 2)), "claimed wheel");
        TerminalBackend::focus_lost_in(&backend);
        assert!(!pointer_input::is_button_down(MouseButton::Primary), "focus loss releases buttons");
        assert!(!runtime_shared::app_state::current().focused);
        TerminalBackend::focus_gained_in(&backend);
        assert!(runtime_shared::app_state::current().focused);

        let got: Vec<_> = seen
            .borrow()
            .iter()
            .map(|e| (e.phase, e.button, e.x, e.y, e.dx, e.dy, e.wheel_dy, e.buttons))
            .collect();
        assert_eq!(
            got,
            vec![
                (PointerPhase::Move, None, 2.0, 4.0, 0.0, 0.0, 0.0, 0),
                (PointerPhase::Down, Some(MouseButton::Primary), 6.0, 8.0, 0.0, 0.0, 0.0, 1),
                (PointerPhase::Wheel, None, 6.0, 8.0, 0.0, 0.0, 12.0, 1),
                (PointerPhase::Up, Some(MouseButton::Primary), 6.0, 8.0, 0.0, 0.0, 0.0, 0),
            ]
        );

        drop(listener);
        assert!(backend.borrow().pointer_sink.is_none(), "last listener gone → sink removed");
        assert!(!TerminalBackend::dispatch_pointer_in(
            &backend,
            &TerminalPointer::new(TerminalPointerKind::Move, 0, 0)
        ));
        pointer_input::reset_for_tests();
        runtime_shared::app_state::reset_for_tests();
    }

    /// Terminals cannot lock the pointer: a request is accepted by the
    /// dispatcher but the backend never reports a lock.
    #[test]
    fn terminal_pointer_lock_is_never_granted() {
        let backend = Rc::new(RefCell::new(TerminalBackend::new()));
        wire_pointer(&backend);
        pointer_input::request_lock();
        pointer_input::set_cursor_hidden(true);
        assert!(!pointer_input::is_locked());
        assert!(!runtime_shared::app_state::current().pointer_locked);
        pointer_input::reset_for_tests();
    }

    /// Re-entrancy: a listener that drops itself mid-event (removing the
    /// sink through `try_borrow_mut`) succeeds immediately because the
    /// backend is unborrowed while the sink runs.
    #[test]
    fn terminal_pointer_sink_runs_with_backend_unborrowed() {
        let backend = Rc::new(RefCell::new(TerminalBackend::new()));
        wire_pointer(&backend);
        let solo: Rc<RefCell<Option<pointer_input::PointerListener>>> = Rc::default();
        let s = solo.clone();
        *solo.borrow_mut() = Some(pointer_input::add_listener(move |_| {
            s.borrow_mut().take();
            KeyOutcome::Default
        }));
        TerminalBackend::dispatch_pointer_in(&backend, &TerminalPointer::new(TerminalPointerKind::Move, 0, 0));
        assert!(backend.borrow().pointer_sink.is_none());
        pointer_input::reset_for_tests();
    }
}

/// `StyleRules::max_lines` on the terminal: the grid shows at most that
/// many lines of a text, the last cut with `…`, and the measured box is
/// that many rows tall so the next sibling sits right under it.
#[cfg(test)]
mod max_lines_tests {
    use super::*;
    use runtime_scene::Host;
    use runtime_shared::{accessibility::AccessibilityProps, Length, StyleRules, Tokenized};
    use runtime_vocabulary::caps::{LifecycleOps, StyleOps, TextOps, ViewOps};

    const LONG: &str = "alpha beta gamma delta epsilon zeta eta theta";

    fn limited(max_lines: Option<u32>) -> Rc<StyleRules> {
        Rc::new(StyleRules { max_lines, ..Default::default() })
    }

    /// A 12-cell-wide column holding the long text (styled by `text_style`)
    /// and a one-word marker under it. Returns the backend + text node so a
    /// test can restyle and re-render.
    fn scene(text_style: Rc<StyleRules>) -> (TerminalBackend, TermNode) {
        let mut be = TerminalBackend::new();
        be.set_viewport(20, 10);
        let a11y = AccessibilityProps::default();
        let mut root = be.create_view(&a11y);
        be.apply_style(
            &root,
            &Rc::new(StyleRules {
                width: Some(Tokenized::Literal(Length::Px(12.0))),
                ..Default::default()
            }),
        );
        let text = be.create_text(LONG, &a11y);
        be.apply_style(&text, &text_style);
        let marker = be.create_text("END", &a11y);
        be.insert(&mut root, text);
        be.insert(&mut root, marker);
        be.finish(root);
        (be, text)
    }

    /// Every grid row, trailing blanks trimmed, with the empty rows at the
    /// bottom dropped — but NOT the ones in between: a gap between the text
    /// and `END` is exactly what a stale (too tall) measure looks like.
    fn rows(be: &mut TerminalBackend) -> Vec<String> {
        let grid = be.render_to_grid();
        let mut rows: Vec<String> = (0..grid.rows)
            .map(|r| {
                let line: String =
                    (0..grid.cols).map(|c| grid.cell(c, r).map(|x| x.glyph).unwrap_or(' ')).collect();
                line.trim_end().to_string()
            })
            .collect();
        while rows.last().is_some_and(|l| l.is_empty()) {
            rows.pop();
        }
        rows
    }

    #[test]
    fn max_lines_one_draws_one_line_ending_in_ellipsis() {
        let (mut be, _) = scene(limited(Some(1)));
        assert_eq!(rows(&mut be), vec!["alpha beta\u{2026}", "END"]);
    }

    #[test]
    fn max_lines_two_wraps_then_cuts_the_second_line() {
        let (mut be, _) = scene(limited(Some(2)));
        // Unlimited this wraps to 4 lines; the second visible line gets the
        // ellipsis because text follows it, and `END` moves up under it.
        assert_eq!(rows(&mut be), vec!["alpha beta", "gamma delta\u{2026}", "END"]);
    }

    #[test]
    fn max_lines_zero_or_none_is_unlimited() {
        for limit in [None, Some(0)] {
            let (mut be, _) = scene(limited(limit));
            assert_eq!(
                rows(&mut be),
                vec!["alpha beta", "gamma delta", "epsilon zeta", "eta theta", "END"],
                "limit {limit:?}"
            );
        }
    }

    #[test]
    fn short_text_under_the_limit_has_no_ellipsis() {
        let mut be = TerminalBackend::new();
        be.set_viewport(20, 4);
        let a11y = AccessibilityProps::default();
        let mut root = be.create_view(&a11y);
        let text = be.create_text("short", &a11y);
        be.apply_style(&text, &limited(Some(1)));
        be.insert(&mut root, text);
        be.finish(root);
        assert_eq!(rows(&mut be), vec!["short"]);
    }

    /// Regression guard for the captured measure: dropping `max_lines` on a
    /// restyle must give the text its full height back (the measure_fn
    /// captured the limit and has to be re-installed), not keep one row
    /// and paint the wrapped lines over the marker below.
    #[test]
    fn restyle_without_max_lines_restores_unlimited() {
        let (mut be, text) = scene(limited(Some(1)));
        assert_eq!(rows(&mut be).len(), 2);
        be.apply_style(&text, &limited(None));
        assert_eq!(
            rows(&mut be),
            vec!["alpha beta", "gamma delta", "epsilon zeta", "eta theta", "END"]
        );
        be.apply_style(&text, &limited(Some(2)));
        assert_eq!(rows(&mut be), vec!["alpha beta", "gamma delta\u{2026}", "END"]);
    }
}

// ---------------------------------------------------------------------------
// Toggle press helper. The framework's controlled-toggle pattern is
// "on press, call `on_change(new_value)`; the parent flips its signal;
// the backend's `update_toggle_value` writes the value back". We
// need the closure passed to `Pressable`-style on_click to read the
// current value out of the backend at fire time, not at create time
// (since the value flips). Routing through a thread-local backend
// handle avoids capturing `&mut TerminalBackend` in the closure.
// ---------------------------------------------------------------------------

thread_local! {
    pub(crate) static GLOBAL_BACKEND:
        std::cell::RefCell<Option<std::rc::Weak<std::cell::RefCell<TerminalBackend>>>> =
            const { std::cell::RefCell::new(None) };
}

/// Install a self-handle for the toggle click + spinner raf paths.
/// The host calls this once after wrapping the backend in
/// `Rc<RefCell<>>`. Mirrors the pattern `backend-macos` /
/// `backend-ios` use.
pub fn install_global_self(weak: std::rc::Weak<std::cell::RefCell<TerminalBackend>>) {
    GLOBAL_BACKEND.with(|s| *s.borrow_mut() = Some(weak));
}

/// Run `f` with a mutable borrow on the host-installed backend
/// handle. SDK leaf crates use this from inside navigator-dispatch
/// closures (created in `NavigatorHandler::init`) that need to call
/// `Backend::insert` / [`TerminalBackend::detach_child`] / etc.
/// — those closures don't carry `&mut TerminalBackend` and have no
/// other way to reach the backend.
///
/// Silently no-ops if the host hasn't installed the self-handle yet
/// or the backend is already mutably borrowed. Mirrors how
/// `terminal_toggle_press` and `terminal_advance_spinner` reach back
/// into the backend from event-handler closures.
pub fn with_global_backend<F>(f: F)
where
    F: FnOnce(&mut TerminalBackend),
{
    let weak = GLOBAL_BACKEND.with(|s| s.borrow().clone());
    let Some(weak) = weak else { return };
    let Some(rc) = weak.upgrade() else { return };
    let Ok(mut b) = rc.try_borrow_mut() else { return };
    f(&mut *b);
}

fn terminal_toggle_press(id: u32, on_change: &Rc<dyn Fn(bool)>) {
    let weak = GLOBAL_BACKEND.with(|s| s.borrow().clone());
    let Some(weak) = weak else { return };
    let Some(rc) = weak.upgrade() else { return };
    let current = {
        let Ok(b) = rc.try_borrow() else { return };
        b.nodes.get(&id).map(|d| d.toggle_value).unwrap_or(false)
    };
    on_change(!current);
}

fn terminal_advance_spinner(id: u32) {
    let weak = GLOBAL_BACKEND.with(|s| s.borrow().clone());
    let Some(weak) = weak else { return };
    let Some(rc) = weak.upgrade() else { return };
    let Ok(mut b) = rc.try_borrow_mut() else { return };
    if let Some(d) = b.nodes.get_mut(&id) {
        d.anim_phase += 1.0;
    }
}

impl TerminalBackend {
    /// Install a Taffy measure_fn for a text-bearing node. Wraps the
    /// content at the available width (terminal cell units) and
    /// reports the resulting size to the layout engine.
    fn install_text_measure(&mut self, id: u32) {
        let layout = match self.nodes.get(&id) {
            Some(d) => d.layout,
            None => return,
        };
        let (content, max_lines) = self
            .nodes
            .get(&id)
            .map(|d| (d.content.clone(), render::line_limit(d)))
            .unwrap_or_default();
        // Capture the current cell_size by value. If the host
        // changes scale mid-session, existing measure_fns won't
        // update — fine, our convention is "set cell_size BEFORE
        // mount" (matches the viewport contract every other
        // backend ships).
        let (cw, ch) = self.cell_size;
        let f: runtime_layout::MeasureFn = Rc::new(move |known, avail| {
            measure_text(&content, max_lines, known, avail, cw, ch)
        });
        self.layout.set_measure_fn(layout, f);
    }

    /// Apply the platform-default behaviour for a key event hitting
    /// the focused TextInput. Mutates `input.value`, fires
    /// `on_change` with the new string, and (for some keys) clears
    /// focus.
    fn apply_key_default(&mut self, id: u32, key_name: &str) {
        // Take the on_change handler out so we can release the
        // borrow before invoking it (the user's closure may call
        // back into the backend — `Signal::set` mutates the arena,
        // which is fine, but holding a `&mut self` borrow would
        // panic on re-entry through another backend method).
        let (mut value, mut cursor, on_change) = {
            let Some(d) = self.nodes.get(&id) else { return };
            let Some(input) = d.input.as_ref() else { return };
            (input.value.clone(), input.cursor, input.on_change.clone())
        };

        let mut fire_change = false;
        let mut blur = false;

        match key_name {
            "Backspace" => {
                if cursor > 0 {
                    let mut chars: Vec<char> = value.chars().collect();
                    chars.remove(cursor - 1);
                    cursor -= 1;
                    value = chars.into_iter().collect();
                    fire_change = true;
                }
            }
            "Delete" => {
                let chars: Vec<char> = value.chars().collect();
                if cursor < chars.len() {
                    let mut chars = chars;
                    chars.remove(cursor);
                    value = chars.into_iter().collect();
                    fire_change = true;
                }
            }
            "ArrowLeft" => {
                cursor = cursor.saturating_sub(1);
            }
            "ArrowRight" => {
                let n = value.chars().count();
                if cursor < n {
                    cursor += 1;
                }
            }
            "Home" => cursor = 0,
            "End" => cursor = value.chars().count(),
            "Enter" | "Tab" | "Escape" => {
                blur = true;
            }
            other => {
                // Printable single character → insert at cursor.
                // We treat any single-char `key` value as printable,
                // including space (`" "`) and unicode letters.
                if other.chars().count() == 1 {
                    let ch = other.chars().next().unwrap();
                    if !ch.is_control() {
                        let mut chars: Vec<char> = value.chars().collect();
                        chars.insert(cursor, ch);
                        cursor += 1;
                        value = chars.into_iter().collect();
                        fire_change = true;
                    }
                }
                // Unknown named keys are quietly ignored — the
                // framework's other-backend posture (web: passes
                // through; iOS: best-effort).
            }
        }

        // Write the local mutation back before firing on_change. The
        // framework's controlled-value Effect will call
        // `update_text_input_value` after the parent's signal
        // changes — that path is a no-op when the value matches.
        if let Some(d) = self.nodes.get_mut(&id) {
            if let Some(input) = d.input.as_mut() {
                input.value = value.clone();
                input.cursor = cursor;
            }
        }
        if blur {
            self.set_focus(None);
        }
        if fire_change {
            // Defer the on_change fire to a microtask so we're not
            // still holding the `RefCell<TerminalBackend>` borrow
            // when the framework's controlled-value effect
            // re-enters the backend through
            // `update_text_input_value`. The host's per-frame
            // `scheduler::tick()` drains microtasks before
            // re-rendering, so the value lands the same frame.
            runtime_shared::scheduling::schedule_microtask(move || {
                on_change(value);
            });
        }
    }

    fn drop_subtree(&mut self, ids: &[u32]) {
        for id in ids {
            if let Some(d) = self.nodes.remove(id) {
                self.layout.remove_node(d.layout);
                self.layout_to_id.remove(&d.layout);
                self.drop_subtree(&d.children);
            }
        }
    }
}

/// Wrap a Button's raw label as `[ label ]` for the terminal
/// renderer. Centralised so create + update paths emit the same
/// shape and bracket-aware metrics flow through `install_text_measure`
/// unchanged. Mirrors the existing Toggle convention (`[ ● ]`).
fn format_button_label(label: &str) -> String {
    format!("[ {label} ]")
}

/// Measure a text string at the given width/height constraints. Wraps
/// on whitespace; counts each character as one terminal cell. Honors
/// `\n` as a hard line break.
///
/// `max_lines` (`StyleRules::max_lines`, `0` already normalised away)
/// caps the reported height at that many lines, matching what
/// `render::paint_text` draws: `1` measures the whole text as one
/// unwrapped line (its natural width; the layout lets it shrink and the
/// paint cuts it with `…`), `n > 1` wraps and keeps the first `n` lines.
///
/// All constraints and the returned size are in **layout px**, not
/// cells — Taffy operates in px throughout. `(cw, ch)` is the
/// active px-per-cell factor; we convert px constraints to cell
/// counts internally, then convert the cell-based result back to px
/// on return.
fn measure_text(
    content: &str,
    max_lines: Option<u32>,
    known: TaffySize<Option<f32>>,
    avail: TaffySize<AvailableSpace>,
    cw: f32,
    ch: f32,
) -> TaffySize<f32> {
    // Wrap-width constraint, converted from layout px to cell count.
    let max_w = match known.width {
        Some(w) => w / cw,
        None => match avail.width {
            AvailableSpace::Definite(w) => w / cw,
            AvailableSpace::MaxContent => f32::INFINITY,
            AvailableSpace::MinContent => 0.0,
        },
    };
    if max_lines == Some(1) {
        let w = render::single_line(content).chars().count() as f32;
        return TaffySize {
            width: known.width.unwrap_or(w * cw),
            height: known.height.unwrap_or(ch),
        };
    }
    // Width (in cells) of every wrapped line, in order — kept per line so
    // a line limit can drop the tail before the widest line is taken.
    let mut widths: Vec<u32> = Vec::new();
    for paragraph in content.split('\n') {
        // Empty paragraph still counts as one line.
        let words: Vec<&str> = paragraph.split_whitespace().collect();
        if words.is_empty() {
            widths.push(0);
            continue;
        }
        if max_w.is_infinite() {
            // No wrapping — single line of the full paragraph width.
            widths.push(paragraph.chars().count() as u32);
            continue;
        }
        let mut col: u32 = 0;
        let max_col = max_w.floor() as u32;
        let mut line_started = false;
        for word in words {
            let wlen = word.chars().count() as u32;
            let space_cost = if line_started { 1 } else { 0 };
            if line_started && col + space_cost + wlen > max_col {
                // Wrap to the next line.
                widths.push(col);
                col = wlen;
                line_started = true;
            } else {
                col += space_cost + wlen;
                line_started = true;
            }
        }
        if line_started {
            widths.push(col);
        }
    }
    if let Some(n) = max_lines {
        widths.truncate(n as usize);
    }
    let lines = (widths.len() as u32).max(1);
    let longest = widths.iter().copied().max().unwrap_or(0);
    // Convert the cell-count result back to layout px.
    TaffySize {
        width: known.width.unwrap_or(longest as f32 * cw),
        height: known.height.unwrap_or(lines as f32 * ch),
    }
}

#[cfg(test)]
mod user_activity_tests {
    //! The terminal's `user_activity()` source: key presses, mouse downs
    //! and wheel notches tick the heartbeat through the host's own entry
    //! points; moves, releases and key-ups do not.
    //!
    //! ## The bug this pins
    //!
    //! The terminal backend fed nothing into
    //! `runtime_shared::user_activity`, so a kiosk / session-timeout idle
    //! clock built on `user_activity()` expired while the person was
    //! typing and clicking in a terminal app.
    //!
    //! Each check starts from `reset_for_tests()`: the throttle reads the
    //! process-global clock, which another test in this binary may have
    //! installed, so two reports in one check could legitimately collapse
    //! into one tick.
    use super::*;
    use runtime_shared::pointer_input::{MouseButton, PointerOutcome, PointerSink};
    use runtime_shared::user_activity;
    use runtime_vocabulary::caps::AppEnvOps;

    /// One dispatch from a fresh counter; returns the ticks it produced.
    fn ticks(f: impl FnOnce()) -> u64 {
        user_activity::reset_for_tests();
        f();
        user_activity::count()
    }

    #[test]
    fn regression_terminal_input_never_reported_user_activity() {
        let backend = RefCell::new(TerminalBackend::new());
        let backend = &backend;
        let ptr = |kind| {
            let p = TerminalPointer::new(kind, 1, 1);
            move || {
                TerminalBackend::dispatch_pointer_in(backend, &p);
            }
        };
        // No pointer sink installed: activity still ticks (the source is
        // unconditional, not tied to an app pointer listener).
        assert_eq!(ticks(ptr(TerminalPointerKind::Down(MouseButton::Primary))), 1, "mouse down");
        assert_eq!(ticks(ptr(TerminalPointerKind::Wheel(0.0, 1.0))), 1, "wheel");
        assert_eq!(ticks(ptr(TerminalPointerKind::Move)), 0, "a move is not activity");
        assert_eq!(ticks(ptr(TerminalPointerKind::Up(MouseButton::Primary))), 0, "a release is not activity");

        let w = TerminalKey::press("w");
        assert_eq!(ticks(|| { TerminalBackend::dispatch_key_in(backend, &w); }), 1, "key press");
        assert_eq!(ticks(|| { backend.borrow_mut().dispatch_key(&w); }), 1, "key press (&mut path)");
        assert_eq!(ticks(|| { TerminalBackend::dispatch_key_in(backend, &w.released()); }), 0, "key up");
    }

    /// Observe-only: a press a listener claims (`PreventDefault`) is still
    /// activity, and reporting it does not change the claim.
    #[test]
    fn terminal_claimed_press_still_counts_as_activity() {
        let backend = RefCell::new(TerminalBackend::new());
        backend.borrow_mut().set_pointer_sink(Some(PointerSink::new(
            |_| PointerOutcome::PreventDefault,
            |_| {},
            || {},
        )));
        user_activity::reset_for_tests();
        let down = TerminalPointer::new(TerminalPointerKind::Down(MouseButton::Primary), 1, 1);
        assert!(TerminalBackend::dispatch_pointer_in(&backend, &down), "the listener's claim stands");
        assert_eq!(user_activity::count(), 1);
    }
}

#[cfg(test)]
mod activity_indicator_tests {
    use super::*;
    use runtime_shared::color::Rgba;
    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
    use runtime_vocabulary::caps::{ActivityIndicatorOps, LifecycleOps, StyleOps, ViewOps};

    /// `update_activity_indicator_size` was the trait default, so `size_dyn` was
    /// ignored after creation: the spinner kept the cells it was created with.
    #[test]
    fn regression_terminal_activity_indicator_ignored_a_live_size() {
        let mut be = TerminalBackend::new();
        be.set_viewport(20, 5);
        let a11y = AccessibilityProps::default();
        let mut root = be.create_view(&a11y);
        // The default stretches the child across the column, hiding its own width.
        be.apply_style(
            &root,
            &std::rc::Rc::new(runtime_shared::StyleRules {
                align_items: Some(runtime_shared::AlignItems::FlexStart),
                ..Default::default()
            }),
        );
        let spinner = be.create_activity_indicator(ActivityIndicatorSize::Small, None, &a11y);
        be.insert(&mut root, spinner.clone());
        be.finish(root);
        let layout = be.nodes[&spinner.id].layout;
        let width = |be: &mut TerminalBackend| {
            be.compute_layout_for_log();
            be.layout.frame_of(layout).width
        };
        let small = width(&mut be);
        be.update_activity_indicator_size(&spinner, ActivityIndicatorSize::Large);
        let large = width(&mut be);
        assert!(large > small, "Small {small}, Large {large}");
    }

    fn colored(color: Option<&str>) -> std::rc::Rc<runtime_shared::StyleRules> {
        std::rc::Rc::new(runtime_shared::StyleRules {
            color: color.map(|c| runtime_shared::Tokenized::Literal(runtime_shared::Color(c.into()))),
            ..Default::default()
        })
    }

    /// The spinner's painted cell: its glyph's foreground.
    fn spinner_fg(be: &mut TerminalBackend) -> Option<Rgba> {
        let grid = be.render_to_grid();
        grid.cells.iter().find(|c| ('\u{2800}'..='\u{28FF}').contains(&c.glyph)).expect("the spinner paints a braille cell").fg
    }

    fn spinner(color: Option<&str>) -> (TerminalBackend, TermNode) {
        let mut be = TerminalBackend::new();
        be.set_viewport(20, 5);
        let a11y = AccessibilityProps::default();
        let mut root = be.create_view(&a11y);
        let color = color.map(|c| runtime_shared::Color(c.into()));
        let spinner = be.create_activity_indicator(ActivityIndicatorSize::Small, color.as_ref(), &a11y);
        be.insert(&mut root, spinner.clone());
        be.finish(root);
        (be, spinner)
    }

    /// Regression: `apply_style` wrote the style's `color` over the spinner's
    /// foreground, and a style with no `color` wrote `None`, so any restyle
    /// erased the `color` prop and a sheet's colour beat it.
    #[test]
    fn regression_terminal_restyle_erased_the_spinner_color_prop() {
        let (mut be, spinner) = spinner(Some("#ff0000"));
        be.apply_style(&spinner, &colored(None));
        assert_eq!(spinner_fg(&mut be), Some(Rgba::new(255, 0, 0, 255)), "a restyle keeps the prop");
        be.apply_style(&spinner, &colored(Some("#0000ff")));
        assert_eq!(spinner_fg(&mut be), Some(Rgba::new(255, 0, 0, 255)), "the prop beats the sheet");
    }

    /// The spinner's own sheet tints it; dropping the colour restores the
    /// renderer's default.
    #[test]
    fn terminal_spinner_takes_its_own_sheet_color() {
        let (mut be, spinner) = spinner(None);
        let default = spinner_fg(&mut be);
        be.apply_style(&spinner, &colored(Some("#0000ff")));
        assert_eq!(spinner_fg(&mut be), Some(Rgba::new(0, 0, 255, 255)));
        be.apply_style(&spinner, &colored(None));
        assert_eq!(spinner_fg(&mut be), default);
    }
}

#[cfg(test)]
mod z_index_tests {
    use super::*;
    use runtime_shared::color::Rgba;
    use runtime_scene::Host;
    use runtime_shared::animation::AnimProp;
    use runtime_shared::{accessibility::AccessibilityProps, Length, StyleRules, Tokenized};
    use runtime_vocabulary::caps::{AnimationOps, LifecycleOps, PressableOps, StyleOps, ViewOps};
    use std::cell::RefCell;

    type Log = Rc<RefCell<Vec<&'static str>>>;
    const RED: Rgba = Rgba { r: 255, g: 0, b: 0, a: 255 };
    const BLUE: Rgba = Rgba { r: 0, g: 0, b: 255, a: 255 };

    /// A 4×2-cell absolute box at the origin — two of these overlap.
    fn boxed(bg: &str, z_index: Option<i32>) -> Rc<StyleRules> {
        let px = |v| Some(Tokenized::Literal(Length::Px(v)));
        Rc::new(StyleRules {
            background: Some(Tokenized::Literal(bg.into())),
            width: px(4.0),
            height: px(2.0),
            position: Some(runtime_shared::Position::Absolute),
            top: px(0.0),
            left: px(0.0),
            z_index,
            ..Default::default()
        })
    }

    /// `red` first in tree order, `blue` second, overlapping exactly.
    fn overlapping(red_z: Option<i32>) -> (TerminalBackend, TermNode, TermNode, Log) {
        let mut be = TerminalBackend::new();
        be.set_viewport(8, 4);
        let a11y = AccessibilityProps::default();
        let log: Log = Rc::new(RefCell::new(Vec::new()));
        let mut root = be.create_view(&a11y);
        be.apply_style(
            &root,
            &Rc::new(StyleRules {
                width: Some(Tokenized::Literal(Length::Px(8.0))),
                height: Some(Tokenized::Literal(Length::Px(4.0))),
                ..Default::default()
            }),
        );
        let l = log.clone();
        let red = be.create_pressable(Rc::new(move || l.borrow_mut().push("red")), &a11y);
        be.apply_style(&red, &boxed("rgb(255, 0, 0)", red_z));
        let l = log.clone();
        let blue = be.create_pressable(Rc::new(move || l.borrow_mut().push("blue")), &a11y);
        be.apply_style(&blue, &boxed("rgb(0, 0, 255)", None));
        be.insert(&mut root, red);
        be.insert(&mut root, blue);
        be.finish(root);
        (be, red, blue, log)
    }

    /// Paints, then returns the overlap cell's background and which
    /// sibling a click there fires.
    fn top_cell_and_click(be: &mut TerminalBackend, log: &Log) -> (Option<Rgba>, &'static str) {
        let grid = be.render_to_grid();
        match be.dispatch_click(1, 1) {
            ClickOutcome::HandlerFired(h) => h(),
            _ => panic!("the click must land on a pressable"),
        }
        let who = log.borrow_mut().pop().expect("a handler recorded its click");
        (grid.cell(1, 1).expect("cell in grid").bg, who)
    }

    /// Regression: the terminal backend only sorted by the animated
    /// `ZIndex`, so a static `StyleRules::z_index` on the earlier of two
    /// overlapping siblings was ignored — the later sibling painted the
    /// cell and took the click.
    #[test]
    fn regression_terminal_static_z_index_raises_earlier_sibling_paint_and_hit() {
        let (mut be, red, _blue, log) = overlapping(Some(1));
        assert_eq!(top_cell_and_click(&mut be, &log), (Some(RED), "red"));

        // Re-applying the style without `z_index` restores tree order.
        be.apply_style(&red, &boxed("rgb(255, 0, 0)", None));
        assert_eq!(top_cell_and_click(&mut be, &log), (Some(BLUE), "blue"));
    }

    /// #3860: a `display: none` node neither paints its cell nor takes
    /// the click, even stacked on top; showing it again restores it.
    #[test]
    fn regression_display_none_neither_paints_nor_hits_3860() {
        let (mut be, red, _blue, log) = overlapping(Some(1));
        let mut hidden = (*boxed("rgb(255, 0, 0)", Some(1))).clone();
        hidden.display = Some(runtime_shared::DisplayKind::None);
        be.apply_style(&red, &Rc::new(hidden));
        assert_eq!(top_cell_and_click(&mut be, &log), (Some(BLUE), "blue"));
        be.apply_style(&red, &boxed("rgb(255, 0, 0)", Some(1)));
        assert_eq!(top_cell_and_click(&mut be, &log), (Some(RED), "red"));
    }

    /// Static `z_index` and animated `ZIndex` share units: animated
    /// `2.0` against a static `2` is a tie (tree order wins), `3.0`
    /// beats it, and a style re-apply doesn't clobber the animated z.
    #[test]
    fn terminal_static_and_animated_z_index_order_identically() {
        let (mut be, red, blue, log) = overlapping(None);
        be.apply_style(&blue, &boxed("rgb(0, 0, 255)", Some(2)));
        be.set_animated_f32(&red, AnimProp::ZIndex, 2.0);
        assert_eq!(top_cell_and_click(&mut be, &log), (Some(BLUE), "blue"));

        be.set_animated_f32(&red, AnimProp::ZIndex, 3.0);
        assert_eq!(top_cell_and_click(&mut be, &log), (Some(RED), "red"));

        be.apply_style(&red, &boxed("rgb(255, 0, 0)", None));
        assert_eq!(top_cell_and_click(&mut be, &log), (Some(RED), "red"));
    }
}
