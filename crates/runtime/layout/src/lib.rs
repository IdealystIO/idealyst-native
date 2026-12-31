//! Flex layout utility for native backends.
//!
//! Wraps [`taffy`] (a pure-Rust flex engine matching CSS semantics)
//! and translates `runtime_shared::StyleRules` into Taffy styles.
//! Backends that don't have a native layout system (iOS, Android,
//! macOS, Linux, Windows, terminal, CPU, GPU) build a parallel layout tree as they create native nodes, run
//! Taffy when the tree is complete, and apply the resulting frames
//! to their native views.
//!
//! ## Usage shape (typical backend)
//!
//! ```ignore
//! use runtime_layout::{LayoutTree, LayoutNode};
//!
//! struct MyBackend {
//!     layout: LayoutTree,
//!     // (LayoutNode → native view) association is the backend's
//!     // choice — a Vec, a HashMap keyed by view pointer, or stored
//!     // alongside the native view in an enum variant.
//! }
//!
//! impl runtime_scene::Host for MyBackend {
//!     type Node = MyNode;
//!     fn insert(&mut self, parent: &mut MyNode, child: MyNode) {
//!         self.layout.add_child(parent.layout(), child.layout());
//!         attach_native(parent.view(), child.view());
//!     }
//!     // ... the rest of the structural seam
//! }
//!
//! impl runtime_vocabulary::caps::ViewOps for MyBackend {
//!     fn create_view(&mut self, a11y: &AccessibilityProps) -> MyNode {
//!         let layout = self.layout.new_node();
//!         let native = make_native_view(a11y);
//!         MyNode::View { view: native, layout }
//!     }
//! }
//!
//! impl runtime_vocabulary::caps::StyleOps for MyBackend {
//!     fn apply_style(&mut self, node: &MyNode, rules: &Rc<StyleRules>) {
//!         self.layout.set_author_style(node.layout(), rules);
//!         paint_native(node.view(), rules);
//!     }
//! }
//!
//! impl MyBackend {
//!     // The backend's own layout pass, scheduled after a batch of mutations.
//!     fn run_layout(&mut self, root: &MyNode) {
//!         let (w, h) = self.viewport_size();
//!         self.layout.compute(root.layout(), w, h);
//!         // walk and apply frames via my own (LayoutNode → view) map
//!     }
//! }
//! ```
//!
//! Web backends ignore this crate entirely — CSS does layout.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

mod phase_timer;
use phase_timer::PhaseTimer;

use taffy::prelude::*;
use taffy::TaffyTree;
use taffy::{
    compute_leaf_layout, ExpandedDimension, ExpandedLengthPercentage, ExpandedLengthPercentageAuto,
    GridTemplateComponent, LayoutInput, LayoutOutput, MinMax,
};

// Re-export Taffy types backends need to write measure functions.
// Keeps `taffy` as a non-public dep of consumers.
pub use taffy::{AvailableSpace, Size};

use runtime_shared::{
    AlignContent as FwAlignContent, AlignItems as FwAlignItems, AlignSelf as FwAlignSelf,
    DisplayKind as FwDisplayKind, FlexDirection as FwFlexDirection, FlexWrap as FwFlexWrap,
    JustifyContent as FwJustifyContent, Length as FwLength, Position as FwPosition, StyleRules,
    TrackSize as FwTrackSize,
};

/// Measure function signature. Taffy calls this for nodes that have
/// no explicit size, passing the cross-axis constraint (e.g. "you can
/// be at most this wide") and asking for the intrinsic size in the
/// remaining axis: a native control's intrinsic size, a scroller's
/// content, a text view that reads the offered height. Text whose size
/// depends only on its wrap width takes a [`TextMeasureFn`] instead,
/// which the tree caches per width.
///
/// Arguments:
/// - `known_dimensions`: dimensions already pinned by ancestor layout.
///   `Some(w)` for width means "you must be exactly this wide". It is the
///   node's border box, padding and border included.
/// - `available_space`: the space the parent is offering. Definite,
///   MinContent, or MaxContent. It is the content box: when a dimension
///   is known it is `Definite` with that size less padding and border, so
///   content that lays itself out at a width (wrapping text) reads it
///   from here, not from `known_dimensions`.
///
/// Returns the size the node would like to be.
pub type MeasureFn =
    Rc<dyn Fn(Size<Option<f32>>, Size<AvailableSpace>) -> Size<f32>>;

/// Lay out a leaf the way Taffy's own leaf algorithm does — its size,
/// min/max and padding around the measured content — with the node's
/// [`MeasureFn`], if any, as the content measure. Taffy hands the
/// whole leaf to the closure passed to `compute_layout_with_measure`
/// (0.7 applied the style itself and only asked the closure for the
/// content), so every call site routes through here.
fn measure_leaf(inputs: LayoutInput, style: &Style, f: Option<&MeasureFn>) -> LayoutOutput {
    compute_leaf_layout(inputs, style, |_, _| 0.0, |known, available| match f {
        Some(f) => {
            let _t = PhaseTimer::start("layout_measure_fn");
            f(known, available)
        }
        None => Size::ZERO,
    })
}

/// The width a text measure lays its content out at.
///
/// A wrapping text's size is a function of this one width: how many lines
/// it breaks into. The height it is offered never changes the answer, so a
/// [`TextMeasureFn`] is never shown it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WrapWidth {
    /// The narrowest the text can be: its longest unbreakable run.
    MinContent,
    /// Unwrapped: every paragraph on one line.
    MaxContent,
    /// Wrap at this width, in points.
    Definite(f32),
}

/// A measure for wrapping text: the content's natural size when laid out
/// at a [`WrapWidth`]. Install it with [`LayoutTree::set_text_measure_fn`].
///
/// Taffy asks a leaf for its size under many inputs per pass (base size,
/// min-content, height at the flexed width, final layout, and again for
/// each measuring pass of every ancestor), and keys its own cache on all
/// of them, the offered height included. Only a few distinct widths are
/// behind those inputs, so the tree keeps this measure's answers per width
/// and calls it once for each: in a list screen, 2 calls per label on a
/// first layout where a [`MeasureFn`] gets 8.
///
/// The answers are dropped whenever the node is dirty at the start of a
/// compute, which is when Taffy drops its own: call
/// [`LayoutTree::mark_dirty`] when the text, font or attributes change.
pub type TextMeasureFn = Rc<dyn Fn(WrapWidth) -> Size<f32>>;

/// How many definite widths a text leaf remembers. Within one pass a leaf
/// is asked at one or two (the width its row offers, the width it flexes
/// to); a resize adds the new ones. Four covers a pass plus the last.
const TEXT_WIDTHS: usize = 4;

/// A [`TextMeasureFn`] and its answers since the node was last dirty.
struct TextMeasure {
    f: TextMeasureFn,
    min: Option<Size<f32>>,
    max: Option<Size<f32>>,
    /// `(width bits, size)`, filled in turn and overwritten oldest first.
    widths: [(u32, Size<f32>); TEXT_WIDTHS],
    len: usize,
    next: usize,
}

impl TextMeasure {
    fn new(f: TextMeasureFn) -> Self {
        Self { f, min: None, max: None, widths: [(0, Size::ZERO); TEXT_WIDTHS], len: 0, next: 0 }
    }

    fn clear(&mut self) {
        self.min = None;
        self.max = None;
        self.len = 0;
        self.next = 0;
    }

    fn size(&mut self, wrap: WrapWidth) -> Size<f32> {
        let cached = match wrap {
            WrapWidth::MinContent => self.min,
            WrapWidth::MaxContent => self.max,
            // Exact bits: a width differing in the last place is another
            // answer, as it is to Taffy.
            WrapWidth::Definite(w) => {
                self.widths[..self.len].iter().find(|(b, _)| *b == w.to_bits()).map(|(_, s)| *s)
            }
        };
        if let Some(size) = cached {
            phase_timer::count("layout_text_measure_hit");
            return size;
        }
        let size = {
            let _t = PhaseTimer::start("layout_text_measure");
            (self.f)(wrap)
        };
        match wrap {
            WrapWidth::MinContent => self.min = Some(size),
            WrapWidth::MaxContent => self.max = Some(size),
            WrapWidth::Definite(w) => {
                self.widths[self.next] = (w.to_bits(), size);
                self.next = (self.next + 1) % TEXT_WIDTHS;
                self.len = (self.len + 1).min(TEXT_WIDTHS);
            }
        }
        size
    }
}

/// Every leaf's content measure, taken out of the tree for a compute so
/// the closure Taffy calls doesn't borrow it. A leaf has at most one.
#[derive(Default)]
struct Measures {
    fns: HashMap<NodeId, MeasureFn>,
    text: HashMap<NodeId, TextMeasure>,
    /// Images whose author gave their size ([`LayoutTree::set_image_size_hint`]):
    /// that size is their content, in place of whatever their measure says.
    image_sizes: HashMap<NodeId, Size<f32>>,
}

impl Measures {
    fn contains(&self, id: NodeId) -> bool {
        self.fns.contains_key(&id) || self.text.contains_key(&id) || self.image_sizes.contains_key(&id)
    }

    fn remove(&mut self, id: NodeId) {
        self.fns.remove(&id);
        self.text.remove(&id);
        self.image_sizes.remove(&id);
    }

    /// Lay out leaf `id`: Taffy's leaf algorithm around its measure.
    fn leaf(&mut self, inputs: LayoutInput, id: NodeId, style: &Style) -> LayoutOutput {
        if let Some(&natural) = self.image_sizes.get(&id) {
            return compute_leaf_layout(inputs, style, |_, _| 0.0, |known, _| image_content_size(known, natural));
        }
        let Some(t) = self.text.get_mut(&id) else {
            return measure_leaf(inputs, style, self.fns.get(&id));
        };
        compute_leaf_layout(inputs, style, |_, _| 0.0, |known, available| {
            // The width a `MeasureFn` for text reads: the one the leaf is
            // pinned to, else the one it is offered.
            let wrap = match (known.width, available.width) {
                (Some(w), _) | (None, AvailableSpace::Definite(w)) => WrapWidth::Definite(w),
                (None, AvailableSpace::MinContent) => WrapWidth::MinContent,
                (None, AvailableSpace::MaxContent) => WrapWidth::MaxContent,
            };
            let size = t.size(wrap);
            Size {
                width: known.width.unwrap_or(size.width),
                height: known.height.unwrap_or(size.height),
            }
        })
    }
}

/// An image's content size from the author's intrinsic size: that size,
/// or, with one side pinned by the layout, the other side at the same
/// aspect ratio (a `<img width height>` styled `width: 100%`).
fn image_content_size(known: Size<Option<f32>>, natural: Size<f32>) -> Size<f32> {
    match (known.width, known.height) {
        (Some(w), Some(h)) => Size { width: w, height: h },
        (Some(w), None) => Size { width: w, height: w * natural.height / natural.width },
        (None, Some(h)) => Size { width: h * natural.width / natural.height, height: h },
        (None, None) => natural,
    }
}

/// The measure_fn every native `virtual_grid` installs on its scroller
/// node: the grid's intrinsic size
/// ([`GridMetrics::intrinsic_size`](runtime_shared::primitives::virtual_grid::GridMetrics::intrinsic_size))
/// with Taffy's known / available space mapped onto it.
///
/// One function rather than a copy per backend so every native grid
/// reports the same size by construction. `metrics` is the backend's
/// LIVE metrics cell — the one it rebuilds on a data change — so a
/// `mark_dirty` after the rebuild is all a re-measure needs. `gutter`
/// is the thickness one of the backend's scrollbars takes from the
/// box (`0.0` for overlay scrollers).
///
/// Only an axis the layout leaves free (`flex_basis: auto` on the main
/// axis, a non-stretched cross axis) uses the result; the default
/// viewport seeding (`set_overflow_scroll`) still makes the grid fill.
pub fn grid_intrinsic_measure(
    metrics: Rc<std::cell::RefCell<runtime_shared::primitives::virtual_grid::GridMetrics>>,
    gutter: f32,
) -> MeasureFn {
    grid_intrinsic_measure_live(metrics, Rc::new(std::cell::Cell::new(gutter)))
}

/// [`grid_intrinsic_measure`] for a backend whose scrollbar thickness can
/// change while the grid is mounted: `gutter` is read on every measure.
/// AppKit is the case — the "show scroll bars" preference switches a
/// scroll view between overlay scrollers (no room) and legacy ones (they
/// take their thickness from the clip view). The backend updates the
/// cell and `mark_dirty`s the node, exactly as it does on a data change.
pub fn grid_intrinsic_measure_live(
    metrics: Rc<std::cell::RefCell<runtime_shared::primitives::virtual_grid::GridMetrics>>,
    gutter: Rc<std::cell::Cell<f32>>,
) -> MeasureFn {
    Rc::new(move |known: Size<Option<f32>>, avail: Size<AvailableSpace>| {
        let gutter = gutter.get();
        let definite = |a: AvailableSpace| match a {
            AvailableSpace::Definite(v) => Some(v),
            AvailableSpace::MinContent | AvailableSpace::MaxContent => None,
        };
        let (width, height) = metrics.borrow().intrinsic_size(
            (known.width, known.height),
            (definite(avail.width), definite(avail.height)),
            gutter,
        );
        Size { width, height }
    })
}

// =============================================================================
// Public types
// =============================================================================

/// Opaque handle for a node in the layout tree. Mirrors Taffy's
/// `NodeId` but kept opaque so the engine can be swapped without
/// churning every backend.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct LayoutNode(NodeId);

/// Final computed frame of a node after layout, in points / CSS
/// pixels. Origin is top-left of the parent's content box.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

// =============================================================================
// LayoutTree
// =============================================================================

/// Which nodes lie under one root in the Taffy tree: the nodes a layout of
/// that root lays out. Each answer is kept, so the walk up from a node
/// stops at the first ancestor already answered.
struct Within {
    root: NodeId,
    known: HashMap<NodeId, bool>,
}

impl Within {
    fn new(root: NodeId) -> Self {
        Within { root, known: HashMap::new() }
    }

    fn contains(&mut self, tree: &TaffyTree<()>, node: NodeId) -> bool {
        let mut path = Vec::new();
        let mut at = Some(node);
        let answer = loop {
            match at {
                None => break false,
                Some(n) if n == self.root => break true,
                Some(n) => {
                    if let Some(&known) = self.known.get(&n) {
                        break known;
                    }
                    path.push(n);
                    at = tree.parent(n);
                }
            }
        };
        for n in path {
            self.known.insert(n, answer);
        }
        answer
    }
}

/// A flex layout tree. Owned by the backend; one instance per
/// backend typically suffices (or one per render root for
/// multi-window backends).
pub struct LayoutTree {
    tree: TaffyTree<()>,
    /// Taffy passes run, for tests that pin how much work a compute does.
    #[cfg(test)]
    taffy_passes: u32,
    /// Grids pinned since the tree was made.
    #[cfg(test)]
    table_pins: u32,
    /// Computes that found their root clean and did nothing.
    #[cfg(test)]
    clean_computes: u32,
    /// Set of `NodeId`s that have been freed via [`Self::remove_node`].
    /// Guards frame reads, lifecycle assertions and backend watchers even
    /// when the Taffy slot is temporarily held.
    dropped: HashSet<NodeId>,
    /// Portal roots laid out in a separate coordinate space by the backend.
    hoisted_portals: HashSet<NodeId>,
    /// Removed nodes whose Taffy slot is kept because a containing block
    /// still lists them as hoisted out-of-flow children. Taffy rebuilds a
    /// block's hoisted list only when the block lays out as a container:
    /// `compute_oof_layout` returns early for a leaf, so a block whose
    /// last child was the removed absolute box keeps the stale entry, and
    /// `round_layout` walks it — freeing the slot made the next `compute`
    /// panic ("invalid SlotMap key used", an abort behind a native
    /// backend's non-unwinding boundary). A held node is detached and
    /// childless; [`Self::release_held`] frees it once no list names it
    /// (see `tests/hoisted_removal.rs`).
    held: HashSet<NodeId>,
    /// Every block whose hoisted list may name a node no longer below it.
    /// A list goes stale only when a descendant is unlinked, so each
    /// unlink records the blocks above it ([`Self::note_stale_hoists`]).
    /// Recording the BLOCK, not a removed node's last place, keeps the
    /// answer right however the node moves between its unlink and its
    /// removal: re-linked under another block, or removed passes after its
    /// own parent. Pruned in `release_held` once a list is accurate again.
    stale_hoists: HashSet<NodeId>,
    /// Per-node measure functions for intrinsically-sized leaves
    /// (Text, etc.). Looked up during `compute` and forwarded to
    /// Taffy's `compute_layout_with_measure`.
    measures: Measures,
    /// Nodes whose width is author-intended `Auto`. `compute()` fills
    /// these with the viewport width on every call (so a viewport
    /// resize — orientation flip, iPad split-view — re-applies). Set
    /// on `new_node`; cleared by `set_style` when the author writes
    /// an explicit `width`.
    auto_width: HashSet<NodeId>,
    /// Same as `auto_width` for the height axis.
    auto_height: HashSet<NodeId>,
    /// Nodes whose `max_size.width` is the framework's *default*
    /// `100%` cross-axis clamp — NOT an author-set `max_width`. The
    /// clamp makes an un-stretched flex container wrap its text to the
    /// available width like CSS/web (a flex/block box never exceeds its
    /// parent's inline size), instead of sizing to single-line
    /// max-content and overflowing off-screen — the native-only,
    /// web-clean overflow bug. `set_style` re-derives the clamp on
    /// every apply and lifts it for nodes that legitimately exceed
    /// their parent (see `apply_default_max_width`). Cleared when the
    /// author sets an explicit `max_width`.
    auto_max_width: HashSet<NodeId>,
    /// Nodes with `width: <percent>` AND an author `max_width: <definite px>`.
    /// Taffy measures such a node's intrinsic HEIGHT at the percent-resolved
    /// width (ignoring the cap), then renders the WIDTH capped — so a wrapping
    /// child (a `text_area`, multi-line text) is measured at the wider pre-cap
    /// width (fewer lines → too short) while it renders at the narrower capped
    /// width (more lines → taller), and the ancestor clips the overflow.
    /// Browsers measure height at the used (capped) width; [`Self::compute`]
    /// restores that parity with a second pass over these nodes. Maintained by
    /// `set_style`; see the `capped_percent_width` handling in `compute`.
    capped_percent_width: HashSet<NodeId>,
    /// Nodes with an author percentage `width` or `max_width` (not the
    /// default `100%` clamp). When such a node's parent takes its width from
    /// its content, Taffy measures the parent's height before that width is
    /// known, so the percentage resolves against nothing and the child is
    /// measured unwrapped; laid out, the child resolves it, wraps and grows
    /// past the parent. Browsers lay the parent out at its fit-content width
    /// first. [`Self::compute`] restores that with a second pass; see the
    /// `percent_child` handling there. Maintained by `set_style`.
    percent_child: HashSet<NodeId>,
    /// Widths the CSS-parity passes in [`Self::compute`] pinned, each with
    /// the width to give back. A pin stays until its root is next laid out
    /// for real (a new space, or something under it changed), so the
    /// styles keep matching the frames the pass left and the root stays
    /// clean: giving the width back at once marked the root dirty after
    /// every compute, and the next one laid it out twice again. A style
    /// written to the node gives its pin back first ([`Self::write_style`]),
    /// as a backend width replaces it and removing the node drops it.
    parity_pins: HashMap<NodeId, Dimension>,
    /// Nodes marked as horizontal scroll viewports (`overflow-x:
    /// scroll`). Their direct children hold content that is *meant* to
    /// be wider than the viewport (so it can scroll), so those children
    /// are exempted from the `100%` width clamp.
    hscroll_parents: HashSet<NodeId>,
    /// Viewports given the fill seed by `mark_overflow_scroll`, with the
    /// axes it was seeded on (`x`, `y`): see [`Self::apply_fill_seed`].
    fill_seeded: HashMap<NodeId, (bool, bool)>,
    /// Nodes whose `flex_basis` / `flex_grow` a backend layer (`set_style`)
    /// set: theirs, like an author's, so the fill seed leaves them alone.
    /// An author's are read from `declared` instead, which forgets them when
    /// a restyle drops them.
    flex_set_by_layer: HashSet<NodeId>,
    /// Direct children of a [`hscroll_parents`](Self::hscroll_parents)
    /// node — exempt from the default width clamp, and sized
    /// `width: max-content` while the author leaves `width` unset, so
    /// horizontal-scroll content is as wide as what it holds (see
    /// [`apply_hscroll_content_width`](Self::apply_hscroll_content_width)).
    hscroll_content: HashSet<NodeId>,
    /// Author-set padding in px, per-node, per-side. Tracked
    /// separately from the Taffy node's effective padding so we can
    /// re-combine with `safe_area_extra` whenever either changes
    /// (style updates, orientation flips, dynamic-island changes).
    /// Only px is supported in the combine path; if the author
    /// declares `padding: 5%`, the safe-area extra is silently
    /// ignored for that side. Acceptable — percent paddings are
    /// rare in practice and the alternative (a Taffy
    /// `LengthPercentage` expression language) costs more than it
    /// buys.
    author_padding: HashMap<NodeId, [f32; 4]>, // top, right, bottom, left
    /// Safe-area-driven extra padding in px, per-node, per-side.
    /// Combined with `author_padding` to produce Taffy's effective
    /// `style.padding`.
    safe_area_extra: HashMap<NodeId, [f32; 4]>, // top, right, bottom, left
    /// Per-node bottom padding added by a `keyboard_avoiding_view`
    /// (`Padding` behavior): how much of that view the soft keyboard covers,
    /// in px. Combined into the node's effective bottom padding on top of
    /// author padding, and it also collapses bottom `safe_area_extra` on the
    /// node and its descendants (see [`Self::set_keyboard_padding`]): the
    /// home indicator / navigation bar that inset reserves room for is
    /// behind the keyboard, so keeping it would leave a gap the inset's
    /// height between the content and the keyboard's top edge.
    keyboard_padding: HashMap<NodeId, f32>,
    /// Direct children of a `Display::Grid` container. A grid item's CSS
    /// default `min-width: auto` resolves to its content's min size,
    /// which Taffy treats as the column's floor — so a wide cell can't
    /// shrink and its column overflows instead of wrapping (the
    /// `table-layout: auto` behavior every backend needs). We default
    /// these items to `min-width: 0` (overridable by an explicit author
    /// `min_width`) so `auto`/`fr` column tracks can size the column and
    /// wrap the content. Tracked so a reactive restyle keeps the reset.
    grid_items: HashSet<NodeId>,
    /// Grid containers that want content-PROPORTIONAL columns
    /// (`table-layout: auto`): each column's share of the width is
    /// proportional to its content, so a text-heavy column is wider than
    /// a short one instead of every column splitting the width evenly.
    /// Keyed by node → column count. A grid whose `grid_template_columns`
    /// are all `Auto` opts in (the `table` SDK's recipe). `compute` does a
    /// measure pass to learn each column's max-content, then assigns `fr`
    /// weights proportional to it — uniform `auto`/`fr` tracks can only
    /// split evenly. See [`compute`](Self::compute).
    table_grids: HashMap<NodeId, usize>,
    /// The space each root's tables were last resolved for, while nothing
    /// under it has changed since ([`Self::layout_with_tables`]).
    tables_settled: HashMap<NodeId, (f32, f32)>,
    /// The width each table's columns were last resolved for.
    table_widths: HashMap<NodeId, f32>,
    /// For a table in a horizontal scroller: the scroller and its width at
    /// the end of the last compute that laid the table out
    /// ([`Self::scroller_keeps`]).
    table_scrollers: HashMap<NodeId, (NodeId, f32)>,
    /// The exact cells holding their track's width instead of the one they
    /// declare (`declared_width`), with the `max_width` they had, which the
    /// track may have outgrown. [`Self::unstretch`] puts both back.
    stretched_cells: HashMap<NodeId, LengthPercentageAuto>,
    /// Each node's author-declared px `width`, when it has one. Read by
    /// the table-grid column sizing in [`compute`](Self::compute): a cell
    /// that declares a width holds its column at it (an "exact" column —
    /// it takes none of the spare width), the way a browser's auto table
    /// treats a cell `width`. Recorded here rather than read back off the
    /// Taffy style because the column pass REWRITES an exact cell's Taffy
    /// width when it stretches the column (see the stretch note there),
    /// and measuring the rewritten value would feed each compute's
    /// stretch into the next.
    declared_width: HashMap<NodeId, f32>,
    /// `display: contents` nodes — see [`Self::new_contents_node`]. A
    /// contents node has a Taffy slot (so it has a stable id) but is
    /// NEVER linked into the Taffy tree: its children link into the
    /// nearest real ancestor instead, at the position the contents node
    /// holds among its siblings.
    contents: HashSet<NodeId>,
    /// Every node's LOGICAL children, in order — the tree the backend's
    /// native views form, where a contents node is one entry with
    /// children of its own. Taffy holds the FLAT tree (contents nodes
    /// collapsed into their ancestor), and the two differ only under a
    /// parent that has a contents node somewhere below it. Kept for every
    /// node because it is the only place an EMPTY contents node's
    /// position among its siblings is recorded: with no Taffy footprint,
    /// the flat tree alone cannot say where a later child goes.
    logical_children: HashMap<NodeId, Vec<NodeId>>,
    /// Each node's LOGICAL parent (real or contents). Taffy's own
    /// `parent` knows only the real one.
    logical_parent: HashMap<NodeId, NodeId>,
    /// Each node's text-measure inputs as last applied (see
    /// [`text_measure_inputs`]). A font change moves a label's measured
    /// size without moving its Taffy `Style`, so `set_style` compares
    /// these to know the cached measurement is stale.
    measure_inputs: HashMap<NodeId, String>,
    /// Contents nodes given a box because they are a mounted root: see
    /// [`Self::blockify_root`].
    blockified: HashSet<NodeId>,
    /// Per node, the Taffy fields its style currently declares, with the
    /// value each held before the style declared it. `set_author_style`
    /// takes a node's COMPLETE author style: a field the previous one
    /// declared and the next leaves out goes back to that value (see
    /// [`Self::revert_undeclared`]), as a browser drops a declaration when
    /// its class goes away. The remembered value, not Taffy's initial one,
    /// because a node's starting style carries framework seeds — the
    /// `new_node` flex column, a scroller's `flex_grow: 1` fill, an
    /// intrinsic `min_size` floor — that must survive an author override
    /// coming and going. Without it a variant `off { width: 0, height: 0 }`
    /// left the node 0×0 after the flip back to an `on {}` that declares
    /// no size.
    declared: HashMap<NodeId, Declared>,
}

/// One node's entry in [`LayoutTree::declared`].
#[derive(Default)]
struct Declared {
    /// `DECL_*` bits of the fields the node's style declares.
    mask: u64,
    /// Each declared field's value from before the style declared it;
    /// fields whose bit is clear are unused.
    seed: Style,
    /// Whether the node was in `auto_width` / `auto_height` /
    /// `auto_max_width` before its style declared `width` / `height` /
    /// `max_width`, so dropping the declaration restores the membership.
    auto: AutoAxes,
}

/// A node's membership in the `auto_*` sets, captured at the start of a
/// `set_style` before its declarations remove it.
#[derive(Clone, Copy, Default)]
struct AutoAxes {
    width: bool,
    height: bool,
    max_width: bool,
}

const DECL_FLEX_DIRECTION: u64 = 1 << 0;
const DECL_FLEX_WRAP: u64 = 1 << 1;
const DECL_ALIGN_ITEMS: u64 = 1 << 2;
const DECL_ALIGN_CONTENT: u64 = 1 << 3;
const DECL_GAP_WIDTH: u64 = 1 << 4;
const DECL_GAP_HEIGHT: u64 = 1 << 5;
const DECL_FLEX_GROW: u64 = 1 << 6;
const DECL_FLEX_SHRINK: u64 = 1 << 7;
const DECL_FLEX_BASIS: u64 = 1 << 8;
const DECL_ALIGN_SELF: u64 = 1 << 9;
const DECL_WIDTH: u64 = 1 << 10;
const DECL_HEIGHT: u64 = 1 << 11;
const DECL_MIN_WIDTH: u64 = 1 << 12;
const DECL_MIN_HEIGHT: u64 = 1 << 13;
const DECL_MAX_WIDTH: u64 = 1 << 14;
const DECL_MAX_HEIGHT: u64 = 1 << 15;
const DECL_ASPECT_RATIO: u64 = 1 << 16;
const DECL_PADDING_TOP: u64 = 1 << 17;
const DECL_PADDING_RIGHT: u64 = 1 << 18;
const DECL_PADDING_BOTTOM: u64 = 1 << 19;
const DECL_PADDING_LEFT: u64 = 1 << 20;
const DECL_MARGIN_TOP: u64 = 1 << 21;
const DECL_MARGIN_RIGHT: u64 = 1 << 22;
const DECL_MARGIN_BOTTOM: u64 = 1 << 23;
const DECL_MARGIN_LEFT: u64 = 1 << 24;
const DECL_INSET_TOP: u64 = 1 << 25;
const DECL_INSET_RIGHT: u64 = 1 << 26;
const DECL_INSET_BOTTOM: u64 = 1 << 27;
const DECL_INSET_LEFT: u64 = 1 << 28;
const DECL_BORDER_TOP: u64 = 1 << 29;
const DECL_BORDER_RIGHT: u64 = 1 << 30;
const DECL_BORDER_BOTTOM: u64 = 1 << 31;
const DECL_BORDER_LEFT: u64 = 1 << 32;

/// A style value as the installed theme has it: a token reads the token
/// registry (`Tokenized::resolve`), a literal is itself. Every layout read
/// goes through this, never `Tokenized::value()`: `value()` is a token's
/// FALLBACK (its theme's default), so a theme that installs another value
/// would lay out at the default while paint and web's `var(--name)` use
/// the installed one (an app's 12pt `layout-gutter-desktop` padding by
/// the standard 32).
///
/// Inside a style effect the read also subscribes it to the theme, the
/// same as a paint-side resolve.
trait Installed {
    type Value;
    fn installed(&self) -> Self::Value;
}

impl Installed for runtime_shared::Tokenized<FwLength> {
    type Value = FwLength;
    fn installed(&self) -> FwLength {
        self.resolve()
    }
}

impl Installed for runtime_shared::Tokenized<f32> {
    type Value = f32;
    fn installed(&self) -> f32 {
        self.resolve()
    }
}

/// What a measured leaf's size depends on beyond its Taffy `Style`. A
/// typeface keys by its id: its faces carry their font bytes.
fn text_measure_inputs(rules: &StyleRules) -> String {
    let family = match rules.font_family.as_ref() {
        Some(runtime_shared::FontFamily::Typeface(t)) => format!("t{}", t.id.0),
        Some(runtime_shared::FontFamily::System(name)) => format!("s{name}"),
        // Resolves exactly as the `monospace` stack.
        Some(runtime_shared::FontFamily::Monospace) => "smonospace".to_string(),
        None => String::new(),
    };
    format!(
        "{family}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        rules.font_size.as_ref().map(Installed::installed),
        rules.font_weight,
        rules.font_style,
        rules.line_height.as_ref().map(Installed::installed),
        rules.letter_spacing.as_ref().map(Installed::installed),
        rules.text_transform,
        rules.max_lines,
    )
}

impl LayoutTree {
    /// Construct an empty tree.
    pub fn new() -> Self {
        Self {
            tree: TaffyTree::new(),
            dropped: HashSet::new(),
            hoisted_portals: HashSet::new(),
            held: HashSet::new(),
            stale_hoists: HashSet::new(),
            measures: Measures::default(),
            #[cfg(test)]
            taffy_passes: 0,
            #[cfg(test)]
            table_pins: 0,
            #[cfg(test)]
            clean_computes: 0,
            auto_width: HashSet::new(),
            auto_height: HashSet::new(),
            auto_max_width: HashSet::new(),
            capped_percent_width: HashSet::new(),
            percent_child: HashSet::new(),
            parity_pins: HashMap::new(),
            hscroll_parents: HashSet::new(),
            fill_seeded: HashMap::new(),
            flex_set_by_layer: HashSet::new(),
            hscroll_content: HashSet::new(),
            author_padding: HashMap::new(),
            safe_area_extra: HashMap::new(),
            keyboard_padding: HashMap::new(),
            grid_items: HashSet::new(),
            table_grids: HashMap::new(),
            tables_settled: HashMap::new(),
            table_widths: HashMap::new(),
            table_scrollers: HashMap::new(),
            stretched_cells: HashMap::new(),
            declared_width: HashMap::new(),
            contents: HashSet::new(),
            logical_children: HashMap::new(),
            measure_inputs: HashMap::new(),
            logical_parent: HashMap::new(),
            blockified: HashSet::new(),
            declared: HashMap::new(),
        }
    }

    /// Create a new leaf node (no children yet). Returns the handle
    /// the backend should associate with its native view.
    ///
    /// The seed style matches the framework's React-Native-like
    /// conventions: flex container, column flow, **stretch** in the
    /// cross axis. Taffy's `Style::default()` is `display: Block,
    /// flex_direction: Row, align_items: None` — that would arrange
    /// children of unstyled containers horizontally and size each to
    /// its intrinsic content width, leaving lots of empty space.
    /// `set_style` / `set_author_style` write only the properties a style
    /// declares (an author declaration that goes away reverts to the value
    /// from before it), so these seed values hold wherever the author's
    /// current style does not override them.
    pub fn new_node(&mut self) -> LayoutNode {
        let id = self
            .tree
            .new_leaf(Self::container_seed())
            .expect("taffy new_leaf");
        self.mark_auto(id);
        LayoutNode(id)
    }

    /// The style a node starts with: see [`Self::new_node`].
    fn container_seed() -> Style {
        let mut style = Style::default();
        style.display = Display::Flex;
        style.flex_direction = FlexDirection::Column;
        style.align_items = AlignItems::STRETCH;
        style.justify_content = JustifyContent::FLEX_START;
        // Default cross-axis clamp: never grow wider than the parent's
        // inline size. This is the CSS/web default a block/flex box
        // gets for free (it fills, and content wraps to the available
        // width); Taffy instead sizes an un-stretched flex container to
        // its single-line max-content and overflows. `set_style`
        // re-derives this clamp on every apply and lifts it for nodes
        // that legitimately exceed their parent (explicit `width`,
        // `position: absolute`, `aspect_ratio`, horizontal-scroll
        // content, an unshrinkable item in a flex row). Tracked in `auto_max_width` so an author-set
        // `max_width` overrides it. A `Percent` of an *indefinite*
        // parent resolves to no constraint, so this is a no-op until
        // some ancestor has a definite width — exactly when web clamps.
        style.max_size.width = LengthPercentageAuto::percent(1.0);
        style
    }

    /// Record the axes [`Self::container_seed`] leaves `Auto`, so a root
    /// is filled to the viewport on each `compute()`.
    fn mark_auto(&mut self, id: NodeId) {
        self.auto_width.insert(id);
        self.auto_height.insert(id);
        self.auto_max_width.insert(id);
    }

    /// Create a layout-TRANSPARENT node: CSS `display: contents`, which
    /// Taffy has no equivalent of.
    ///
    /// The node exists in the backend's native tree (a reactive hole's
    /// anchor is a real view there, because the scene holds it as the
    /// stable handle it swaps subtrees under) but must not exist for
    /// layout: the author never wrote it, and any flex item in its place
    /// changes the answer — a default item's `flex_grow: 0` stops a
    /// bounded height dead, its column direction stacks a row parent's
    /// children vertically, and a `gap` no longer separates them. Web
    /// gets this for free from `display: contents`; every native backend
    /// shares this crate, so the transparency lives here.
    ///
    /// Mechanism: the node has a Taffy slot (a stable id, so `frame_of`
    /// and the backend's node maps work) but is never linked into the
    /// Taffy tree. Children added to it link into the nearest REAL
    /// ancestor instead, at the flat position the contents node holds
    /// among its siblings — [`add_child`](Self::add_child) /
    /// [`add_child_at_index`](Self::add_child_at_index) /
    /// [`remove_child`](Self::remove_child) translate between the two
    /// trees. Its [`frame_of`](Self::frame_of) is the ancestor's box at
    /// the origin, so a backend that parents the children under the
    /// contents node's native view applies their Taffy frames unchanged.
    /// A style applied to it is ignored, as CSS ignores box properties on
    /// a `display: contents` element. It is not a layout root either,
    /// unless it is mounted as the app root
    /// ([`blockify_root`](Self::blockify_root)).
    pub fn new_contents_node(&mut self) -> LayoutNode {
        let id = self
            .tree
            .new_leaf(Style::default())
            .expect("taffy new_leaf");
        self.contents.insert(id);
        LayoutNode(id)
    }

    /// Give a mounted ROOT a box. Every backend calls this on its app root
    /// as it mounts; it acts only on a contents node with no parent, which
    /// is what an app rooted in several nodes or in a reactive region
    /// (`if` / `match` / `for`) hands over. Such a node has no ancestor for
    /// its children to join, so nothing would lay them out together. CSS
    /// computes `display: contents` on the root element to a box for the
    /// same reason.
    ///
    /// The box is the window, and lays its children out as the window
    /// would: a lone in-flow child fills it, as an app root does, and
    /// several stack in a column. Which one applies is re-read by each
    /// [`Self::compute`], since a reactive root swaps its children.
    pub fn blockify_root(&mut self, node: LayoutNode) {
        if !self.contents.contains(&node.0) || self.logical_parent.contains_key(&node.0) {
            return;
        }
        let flat = self.flat_nodes(node.0);
        self.contents.remove(&node.0);
        self.blockified.insert(node.0);
        self.mark_auto(node.0);
        let _ = self.tree.set_style(node.0, Self::container_seed());
        for n in flat {
            // A pass that ran before the mount computed each child as a
            // root, which writes the viewport into its `Auto` axes.
            if let Ok(existing) = self.tree.style(n) {
                let mut style = existing.clone();
                if self.auto_width.contains(&n) {
                    style.size.width = Dimension::auto();
                }
                if self.auto_height.contains(&n) {
                    style.size.height = Dimension::auto();
                }
                let _ = self.tree.set_style(n, style);
            }
            self.tree.add_child(node.0, n).expect("taffy add_child");
            self.refresh_default_max_width(n);
        }
    }

    /// Pick a blockified root's layout for the children it has now. A lone
    /// in-flow child goes in a one-cell grid, whose items stretch on both
    /// axes where they have no size of their own; the cell's tracks are
    /// `minmax(0, 1fr)` so tall content cannot grow it past the window.
    fn arrange_blockified(&mut self, root: NodeId) {
        let in_flow = self
            .tree
            .children(root)
            .unwrap_or_default()
            .into_iter()
            .filter(|n| {
                self.tree
                    .style(*n)
                    .is_ok_and(|s| !s.position.is_out_of_flow() && s.display != Display::None)
            })
            .count();
        let Ok(existing) = self.tree.style(root) else { return };
        let lone = in_flow == 1;
        if (existing.display == Display::Grid) == lone {
            return;
        }
        let mut style = existing.clone();
        if lone {
            let cell = || vec![minmax(length(0.0), fr(1.0))];
            style.display = Display::Grid;
            style.grid_template_columns = cell();
            style.grid_template_rows = cell();
        } else {
            let seed = Self::container_seed();
            style.display = seed.display;
            style.grid_template_columns = seed.grid_template_columns;
            style.grid_template_rows = seed.grid_template_rows;
        }
        let _ = self.tree.set_style(root, style);
    }

    /// Whether `node` is a [`new_contents_node`](Self::new_contents_node).
    pub fn is_contents(&self, node: LayoutNode) -> bool {
        self.contents.contains(&node.0)
    }

    /// The nearest non-contents ancestor of `node`, inclusive — the Taffy
    /// node a contents node's children actually link into. `None` while
    /// `node` hangs off a contents node that is itself unattached.
    fn real_ancestor(&self, node: NodeId) -> Option<NodeId> {
        let mut cur = node;
        // Bounded like `is_under`: a guard against a malformed cycle.
        for _ in 0..512 {
            if !self.contents.contains(&cur) {
                return Some(cur);
            }
            cur = *self.logical_parent.get(&cur)?;
        }
        None
    }

    /// The flat (Taffy) nodes `node` stands for: itself, or — for a
    /// contents node — its children's flat nodes, in order.
    fn flat_nodes(&self, node: NodeId) -> Vec<NodeId> {
        if !self.contents.contains(&node) {
            return vec![node];
        }
        let mut out = Vec::new();
        if let Some(kids) = self.logical_children.get(&node) {
            for k in kids {
                out.extend(self.flat_nodes(*k));
            }
        }
        out
    }

    fn flat_count(&self, node: NodeId) -> usize {
        if !self.contents.contains(&node) {
            return 1;
        }
        self.logical_children
            .get(&node)
            .map(|kids| kids.iter().map(|k| self.flat_count(*k)).sum())
            .unwrap_or(0)
    }

    /// Flat index, within `node`'s real ancestor, where `node`'s flat
    /// span starts: the flat width of everything logically before it,
    /// summed up through any contents parents.
    fn flat_base(&self, node: NodeId) -> usize {
        let Some(parent) = self.logical_parent.get(&node).copied() else {
            return 0;
        };
        let before: usize = self
            .logical_children
            .get(&parent)
            .map(|kids| {
                kids.iter()
                    .take_while(|k| **k != node)
                    .map(|k| self.flat_count(*k))
                    .sum()
            })
            .unwrap_or(0);
        if self.contents.contains(&parent) {
            self.flat_base(parent) + before
        } else {
            before
        }
    }

    /// Opt a root node out of the viewport auto-fill on the named axes,
    /// so `compute()` leaves those `Auto` axes alone and the root wraps to
    /// its content instead of filling the viewport.
    ///
    /// Used by content-sized portal roots that the platform sizes and
    /// positions itself — e.g. a centered modal-card Dialog on Android
    /// (`WRAP_CONTENT` + `gravity=CENTER`): if Taffy force-fills the
    /// holder to the viewport, the card lands top-left inside a fullscreen
    /// holder instead of being centered. Wrapping the holder lets the
    /// window gravity do the centering. Per-axis because edge sheets fill
    /// one axis and wrap the other (a Top sheet is full-width, wrap-height).
    pub fn set_root_axes_wrap(&mut self, node: LayoutNode, wrap_width: bool, wrap_height: bool) {
        if wrap_width {
            self.auto_width.remove(&node.0);
        }
        if wrap_height {
            self.auto_height.remove(&node.0);
        }
    }

    /// Add `child` to `parent`'s child list. Order matches insertion;
    /// the backend should call this in the same order it would
    /// `addSubview` / `addView`.
    pub fn add_child(&mut self, parent: LayoutNode, child: LayoutNode) {
        let end = self
            .logical_children
            .get(&parent.0)
            .map(|k| k.len())
            .unwrap_or(0);
        self.add_child_at_index(parent, child, end);
    }

    /// Insert `child` into `parent` at a specific `child_index` (clamped
    /// to the child count). Companion to [`add_child`](Self::add_child)
    /// for anchorless reactive regions that splice their rows at a stable
    /// base index instead of always appending.
    ///
    /// `index` counts LOGICAL siblings — the backend's native children,
    /// where a contents node is one — and is translated to the flat Taffy
    /// position here. A `child` that is already mounted somewhere is
    /// MOVED, with DOM `insertBefore` semantics (the reference sibling is
    /// the one at `index` before the move); Taffy's own
    /// `insert_child_at_index` never unlinks the old parent, so without
    /// this a keyed reorder would leave the row in the old position AND
    /// the new one, laid out twice.
    pub fn add_child_at_index(
        &mut self,
        parent: LayoutNode,
        child: LayoutNode,
        index: usize,
    ) {
        debug_assert!(
            !self.dropped.contains(&child.0) && !self.dropped.contains(&parent.0),
            "runtime-layout: add_child_at_index on a removed node"
        );
        // The reference sibling is resolved BEFORE the child is unlinked,
        // so moving a node later in its own list lands it before the
        // node that was at `index` — what `insertBefore` does.
        let reference = self
            .logical_children
            .get(&parent.0)
            .and_then(|kids| kids.get(index))
            .copied();
        if reference == Some(child.0) {
            return; // inserting a node before itself: already there
        }
        self.detach(child.0);
        // A node that was previously laid out as a ROOT has had its
        // `Auto` size axes overwritten with `Length(viewport)` by
        // `compute()` (so the root gets a definite size for Taffy). When
        // such a node is now reparented as a child, that baked-in
        // viewport width/height must revert to `Auto` — otherwise the
        // child carries a hardcoded full-viewport dimension into its new
        // parent's flex layout, overriding the cross-axis stretch.
        //
        // This bug surfaced on the iOS runtime-server drawer: dev-client
        // creates a sidebar "holder" view (Taffy root, auto_width), the
        // first layout pass computes it at the viewport width (393pt) and
        // bakes `Length(393)` into its style, then the chrome handler
        // adopts the holder as a child of the 280pt sidebar wrapper. The
        // baked 393 stuck → the holder (and its `width:100%` content)
        // rendered full-bleed past the 280pt panel. `auto_width` is the
        // signal that the node never had an author-set width, so the
        // baked viewport value is purely a root artifact to undo here.
        for n in self.flat_nodes(child.0) {
            self.revert_root_baked_size(LayoutNode(n));
        }
        let kids = self.logical_children.entry(parent.0).or_default();
        let idx = match reference {
            Some(r) => kids.iter().position(|k| *k == r).unwrap_or(kids.len()),
            None => kids.len(),
        };
        kids.insert(idx, child.0);
        self.logical_parent.insert(child.0, parent.0);
        self.link_flat(child.0);
    }

    /// Link `node`'s flat span into its real ancestor's Taffy children at
    /// the position its logical place dictates. No-op while the chain
    /// above `node` has no real ancestor yet (a subtree being assembled
    /// under an unattached contents node): the flat nodes stay Taffy roots
    /// until the contents node is attached, when this runs for it.
    fn link_flat(&mut self, node: NodeId) {
        let Some(ancestor) = self
            .logical_parent
            .get(&node)
            .copied()
            .and_then(|p| self.real_ancestor(p))
        else {
            return;
        };
        let base = self.flat_base(node);
        let flat = self.flat_nodes(node);
        // Every flat node here is a Taffy root (`detach` / never linked)
        // — see `add_child_at_index`, the only caller path.
        for (i, n) in flat.into_iter().enumerate() {
            let count = self.tree.children(ancestor).map(|c| c.len()).unwrap_or(0);
            self.tree
                .insert_child_at_index(ancestor, (base + i).min(count), n)
                .expect("taffy insert_child_at_index");
            if self.hscroll_parents.contains(&ancestor) {
                self.exempt_as_hscroll_content(n);
            }
            self.mark_grid_item_if_grid_parent(ancestor, n);
            self.refresh_default_max_width(n);
        }
    }

    /// Unlink `node` from its logical parent, and its flat span from the
    /// real ancestor's Taffy children. The flat nodes become Taffy roots;
    /// `node`'s own subtree (logical and flat) stays intact for a
    /// re-attach. No-op for a node with no logical parent.
    fn detach(&mut self, node: NodeId) {
        let Some(parent) = self.logical_parent.remove(&node) else {
            return;
        };
        if let Some(kids) = self.logical_children.get_mut(&parent) {
            kids.retain(|k| *k != node);
        }
        if let Some(ancestor) = self.real_ancestor(parent) {
            self.note_stale_hoists(ancestor);
            for n in self.flat_nodes(node) {
                let _ = self.tree.remove_child(ancestor, n);
                self.unstretch(n);
                if self.hscroll_content.contains(&n) {
                    self.unexempt_hscroll_content(n);
                }
            }
            let _ = self.tree.mark_dirty(ancestor);
        }
    }

    /// If `parent` is a grid container, reset `child` as a grid item.
    /// Covers the case where a child is inserted into an ALREADY-grid
    /// parent (reactive splice). The other order — children inserted
    /// before the parent's `display: grid` style lands, which is how
    /// `view` builds (children then style) — is handled in `set_style`,
    /// which resets a grid's existing children when its display becomes
    /// Grid.
    /// Is `node` inside the subtree rooted at `root` (inclusive)?
    ///
    /// Used to scope the table-grid repin to the root being computed —
    /// see the call site for why touching another root's grids corrupts
    /// them. Walks parents, so it is O(depth); the alternative (tracking
    /// a root per grid at registration) would go stale the moment a
    /// subtree is reparented, which navigation does constantly.
    fn is_under(&self, node: NodeId, root: NodeId) -> bool {
        if node == root {
            return true;
        }
        let mut cur = node;
        // Depth is bounded by the view tree; the guard is against a
        // malformed cycle, not expected input.
        for _ in 0..512 {
            match self.tree.parent(cur) {
                Some(p) if p == root => return true,
                Some(p) => cur = p,
                None => return false,
            }
        }
        false
    }

    fn mark_grid_item_if_grid_parent(&mut self, parent: NodeId, child: NodeId) {
        let parent_is_grid = self
            .tree
            .style(parent)
            .map(|s| s.display == Display::Grid)
            .unwrap_or(false);
        if parent_is_grid {
            self.reset_grid_item(child);
        }
    }

    /// Record `child` as a grid item and reset its `min-width` to 0 unless
    /// the author pinned one (the slot is still `Auto`) — never clobber an
    /// explicit author minimum. A grid item's CSS default `min-width:
    /// auto` floors the column at the cell's content size in Taffy, so a
    /// wide cell can't shrink and its column overflows instead of
    /// wrapping; `min-width: 0` restores `table-layout: auto` behavior.
    /// See [`grid_items`](Self::grid_items).
    fn reset_grid_item(&mut self, child: NodeId) {
        self.grid_items.insert(child);
        if let Ok(mut style) = self.tree.style(child).cloned() {
            if style.min_size.width == LengthPercentageAuto::auto() {
                style.min_size.width = LengthPercentageAuto::length(0.0);
                let _ = self.tree.set_style(child, style);
            }
        }
    }

    /// A node previously laid out as a ROOT has had its `Auto` size axes
    /// overwritten with `Length(viewport)` by `compute()`. When it's
    /// reparented as a child, revert those baked dimensions to `Auto`
    /// (only on axes the author never set), so the child doesn't carry a
    /// hardcoded full-viewport size into its new parent's flex layout.
    /// See [`add_child`](Self::add_child)'s history for the iOS drawer
    /// bug this guards against.
    fn revert_root_baked_size(&mut self, child: LayoutNode) {
        if self.auto_width.contains(&child.0) || self.auto_height.contains(&child.0) {
            if let Ok(mut style) = self.tree.style(child.0).cloned() {
                if self.auto_width.contains(&child.0) {
                    style.size.width = Dimension::auto();
                }
                if self.auto_height.contains(&child.0) {
                    style.size.height = Dimension::auto();
                }
                let _ = self.tree.set_style(child.0, style);
            }
        }
    }

    /// Remove `child` from `parent` (for dynamic mounts / unmounts).
    ///
    /// Tolerant of `child` not actually being a child of `parent`: Taffy's
    /// `remove_child` resolves the index with `children.position(..).unwrap()`
    /// and PANICS on a non-child — and that panic can't be caught by the
    /// `let _ =` below (it's an internal unwrap, not a returned `Err`). On a
    /// backend's non-unwinding FFI boundary (objc method / JNI callback) that
    /// panic becomes a whole-process abort. A portal / detached-window-root
    /// node is an orphan Taffy ROOT that was never wired as a child of
    /// `parent`, so the anchorless spliced-`when` unmount path
    /// (`Host::remove_child(parent, portal)`) would hit exactly this.
    /// Guard by membership; removing a non-child is a no-op.
    ///
    /// Regression: tapping a `Modal`'s backdrop to dismiss it crashed here on
    /// iOS and Android — `if open { Modal }`'s unmount calls `remove_child`
    /// with the Modal's portal node (an orphan root).
    pub fn remove_child(&mut self, parent: LayoutNode, child: LayoutNode) {
        if self.logical_parent.get(&child.0) == Some(&parent.0) {
            self.detach(child.0);
        }
    }

    /// Drop a node entirely (frees its slot in the tree). Its logical
    /// children are orphaned — each becomes a root of its own (a contents
    /// node's children were Taffy children of the real ancestor and are
    /// unlinked from it here), exactly as Taffy orphans a removed node's
    /// children.
    ///
    /// A node a containing block still lists as a hoisted out-of-flow
    /// child keeps its Taffy slot, detached and childless, until no list
    /// names it (see [`Self::release_held`]); to every caller it is gone.
    /// Retained handles see empty geometry, no tree links and no pending
    /// layout. Late measurement and animation updates are ignored. Attaching
    /// children or applying author styles to a freed node is a lifecycle error.
    pub fn remove_node(&mut self, node: LayoutNode) {
        if self.is_dropped(node) {
            return;
        }
        self.detach(node.0);
        // The children's flat nodes are already unlinked: a contents
        // node's by `detach` (they hung off the ancestor), a real node's
        // by Taffy's `remove` / `set_children` below (it orphans its
        // children).
        if let Some(kids) = self.logical_children.remove(&node.0) {
            for k in kids {
                self.logical_parent.remove(&k);
            }
        }
        if self.is_hoisted_by_stale(node.0) {
            // Its own list is stale from here on too: it lost its children
            // and is never laid out again.
            self.note_stale_hoists(node.0);
            let _ = self.tree.set_children(node.0, &[]);
            self.held.insert(node.0);
        } else {
            let _ = self.tree.remove(node.0);
            if self.stale_hoists.remove(&node.0) {
                self.free_unlisted_held();
            }
        }
        self.contents.remove(&node.0);
        self.blockified.remove(&node.0);
        self.measures.remove(node.0);
        self.measure_inputs.remove(&node.0);
        self.auto_width.remove(&node.0);
        self.auto_height.remove(&node.0);
        self.auto_max_width.remove(&node.0);
        self.capped_percent_width.remove(&node.0);
        self.percent_child.remove(&node.0);
        self.parity_pins.remove(&node.0);
        self.hscroll_parents.remove(&node.0);
        self.fill_seeded.remove(&node.0);
        self.flex_set_by_layer.remove(&node.0);
        self.hscroll_content.remove(&node.0);
        self.author_padding.remove(&node.0);
        self.safe_area_extra.remove(&node.0);
        self.keyboard_padding.remove(&node.0);
        self.grid_items.remove(&node.0);
        self.table_grids.remove(&node.0);
        self.tables_settled.remove(&node.0);
        self.table_widths.remove(&node.0);
        self.table_scrollers.remove(&node.0);
        self.stretched_cells.remove(&node.0);
        self.declared_width.remove(&node.0);
        self.declared.remove(&node.0);
        self.hoisted_portals.remove(&node.0);
        self.dropped.insert(node.0);
    }

    /// Record every block at or above `from` that lists hoisted children,
    /// as a descendant of `from` is being unlinked: the hoisted box may be
    /// in the unlinked subtree. Taffy hoists an out-of-flow box only to an
    /// ancestor, so the walk reaches every block that can list it.
    fn note_stale_hoists(&mut self, from: NodeId) {
        let mut cur = Some(from);
        while let Some(n) = cur {
            if self.tree.hoisted_children(n).is_ok_and(|list| !list.is_empty()) {
                self.stale_hoists.insert(n);
            }
            cur = self.tree.parent(n);
        }
    }

    /// Whether a block's hoisted list may still name the unlinked `node`.
    fn is_hoisted_by_stale(&self, node: NodeId) -> bool {
        self.stale_hoists
            .iter()
            .any(|block| self.tree.hoisted_children(*block).is_ok_and(|list| list.contains(&node)))
    }

    /// Drop the blocks whose list is accurate again (every box it names
    /// is below the block), then free the held nodes no list names.
    fn release_held(&mut self) {
        let accurate: Vec<NodeId> = self
            .stale_hoists
            .iter()
            .copied()
            .filter(|block| {
                self.tree
                    .hoisted_children(*block)
                    .is_ok_and(|list| list.iter().all(|n| self.is_under(*n, *block)))
            })
            .collect();
        for block in accurate {
            self.stale_hoists.remove(&block);
        }
        self.free_unlisted_held();
    }

    /// Free every held node no stale list names. Repeats, since freeing a
    /// held block frees what only it listed.
    ///
    /// Run after a layout pass and when a stale block's own slot goes, not
    /// per removed node: unmounting a block's many absolute rows would
    /// rescan the block's list for each one.
    fn free_unlisted_held(&mut self) {
        while !self.held.is_empty() {
            let listed: HashSet<NodeId> = self
                .stale_hoists
                .iter()
                .flat_map(|block| self.tree.hoisted_children(*block).unwrap_or_default().iter().copied())
                .collect();
            let free: Vec<NodeId> = self.held.difference(&listed).copied().collect();
            if free.is_empty() {
                return;
            }
            for node in free {
                self.held.remove(&node);
                self.stale_hoists.remove(&node);
                let _ = self.tree.remove(node);
            }
        }
    }

    /// How many nodes currently hold a slot in the tree (freed ones
    /// excluded). Lets a backend's teardown tests assert a released subtree
    /// gave its nodes back, rather than only unparenting them.
    pub fn live_node_count(&self) -> usize {
        self.tree.total_node_count()
    }

    /// Whether `node` was freed by [`Self::remove_node`]. The `set_style`
    /// / `set_safe_area_extra` asserts use the same set to name a
    /// lifecycle bug; this exposes it so callers and tests can ask
    /// without tripping the panic.
    pub fn is_dropped(&self, node: LayoutNode) -> bool {
        self.dropped.contains(&node.0)
    }

    /// Set per-side safe-area extra padding for a node. The Taffy
    /// node's effective padding becomes `author_padding +
    /// safe_area_extra` on each side. Called by the backend
    /// reactively whenever the platform reports a safe-area change
    /// (orientation, dynamic island, sheet adaptation) on nodes the
    /// author opted in via `.safe_area(...)`.
    ///
    /// Pass zeros for sides the node doesn't opt into — the backend
    /// is the one that masks per-side based on `SafeAreaSides`.
    pub fn set_safe_area_extra(
        &mut self,
        node: LayoutNode,
        top: f32,
        right: f32,
        bottom: f32,
        left: f32,
    ) {
        assert!(
            !self.dropped.contains(&node.0),
            "LayoutTree::set_safe_area_extra called on already-removed node {:?} — \
             a safe-area reactive effect outlived its `drop_subtree`. \
             Check the framework `Scope` ordering at the call site.",
            node.0
        );
        let extra = [top, right, bottom, left];
        // Skip the Taffy write if nothing changed — common during a
        // layout pass on every frame.
        if self.safe_area_extra.get(&node.0).copied() == Some(extra) {
            return;
        }
        self.safe_area_extra.insert(node.0, extra);

        let author = self.author_padding.get(&node.0).copied().unwrap_or([0.0; 4]);
        let mut style = self
            .tree
            .style(node.0)
            .cloned()
            .unwrap_or(Style::default());
        style.padding.top = LengthPercentage::length(author[0] + top);
        style.padding.right = LengthPercentage::length(author[1] + right);
        style.padding.bottom = LengthPercentage::length(author[2] + self.bottom_extra_of(node.0));
        style.padding.left = LengthPercentage::length(author[3] + left);
        self.tree.set_style(node.0, style).expect("taffy set_style");
    }

    /// Set the keyboard padding of a `keyboard_avoiding_view` node (`Padding`
    /// behavior): how much of that view the soft keyboard covers, in px
    /// (`0.0` when it covers none). The node's effective bottom padding
    /// becomes `author + collapsed safe-area extra + height`, and every
    /// bottom `safe_area_extra` on the node or below it collapses by
    /// `height` ([`runtime_shared::bottom_inset_under_keyboard`]) — so a
    /// `.safe_area(BOTTOM)` composer inside sits flush on the keyboard.
    ///
    /// Scoped to the node's subtree on purpose: nothing outside a
    /// keyboard-avoiding view re-lays out when the keyboard moves. Returns
    /// whether any padding changed (no-op for an unchanged value).
    pub fn set_keyboard_padding(&mut self, node: LayoutNode, height: f32) -> bool {
        assert!(
            !self.dropped.contains(&node.0),
            "LayoutTree::set_keyboard_padding called on already-removed node {:?}",
            node.0
        );
        let height = height.max(0.0);
        let before = self.keyboard_padding.get(&node.0).copied().unwrap_or(0.0);
        if before == height {
            return false;
        }
        if height > 0.0 {
            self.keyboard_padding.insert(node.0, height);
        } else {
            self.keyboard_padding.remove(&node.0);
        }
        // The node itself, plus every bottom-safe-area node in its subtree.
        let mut affected: Vec<NodeId> = vec![node.0];
        affected.extend(
            self.safe_area_extra
                .iter()
                .filter(|(id, e)| e[2] > 0.0 && **id != node.0)
                .map(|(id, _)| *id)
                .filter(|id| self.is_ancestor_or_self(node.0, *id)),
        );
        let mut changed = false;
        for id in affected {
            let Some(mut style) = self.tree.style(id).ok().cloned() else { continue };
            // A percent author padding never combined with the extras on this
            // side (see the `author_padding` field doc).
            let ExpandedLengthPercentage::Length(old) = style.padding.bottom.expand() else { continue };
            let author = self.author_padding.get(&id).map(|a| a[2]).unwrap_or(0.0);
            let new = author + self.bottom_extra_of(id);
            if old == new {
                continue;
            }
            style.padding.bottom = LengthPercentage::length(new);
            self.tree.set_style(id, style).expect("taffy set_style");
            changed = true;
        }
        changed
    }

    /// The keyboard padding currently set on `node` (px) — see
    /// [`Self::set_keyboard_padding`].
    pub fn keyboard_padding(&self, node: LayoutNode) -> f32 {
        self.keyboard_padding.get(&node.0).copied().unwrap_or(0.0)
    }

    /// Whether `ancestor` is `id` or one of its (Taffy) ancestors.
    fn is_ancestor_or_self(&self, ancestor: NodeId, id: NodeId) -> bool {
        let mut cur = Some(id);
        while let Some(n) = cur {
            if n == ancestor {
                return true;
            }
            cur = self.tree.parent(n);
        }
        false
    }

    /// How much of `id`'s bottom the keyboard covers, as seen by the safe
    /// area: the largest keyboard padding on `id` or any ancestor.
    fn keyboard_cover_of(&self, id: NodeId) -> f32 {
        if self.keyboard_padding.is_empty() {
            return 0.0;
        }
        let mut cover = 0.0f32;
        let mut cur = Some(id);
        while let Some(n) = cur {
            if let Some(h) = self.keyboard_padding.get(&n) {
                cover = cover.max(*h);
            }
            cur = self.tree.parent(n);
        }
        cover
    }

    /// Everything the framework adds to `id`'s bottom padding on top of the
    /// author's: its opted-in safe-area inset less whatever the keyboard
    /// covers, plus its own keyboard padding.
    fn bottom_extra_of(&self, id: NodeId) -> f32 {
        let extra = self.safe_area_extra.get(&id).map(|e| e[2]).unwrap_or(0.0);
        runtime_shared::bottom_inset_under_keyboard(extra, self.keyboard_cover_of(id))
            + self.keyboard_padding.get(&id).copied().unwrap_or(0.0)
    }

    /// A style dimension that is a definite pixel length, or `None` for
    /// `auto` / percentage / unset. Percentages are excluded on purpose: a
    /// percentage floor would resolve against the parent and could exceed the
    /// space the parent actually has.
    fn definite_length_of(
        dim: Option<&runtime_shared::Tokenized<runtime_shared::Length>>,
    ) -> Option<f32> {
        match dim.map(Installed::installed) {
            Some(runtime_shared::Length::Px(px)) if px.is_finite() && px >= 0.0 => Some(px),
            _ => None,
        }
    }

    /// Merge `rules` into the node's Taffy style: the fields `rules`
    /// declares are written and the others keep their value. Except
    /// `position`, `display`, the grid template and the grid placement,
    /// which are written whether declared or not: a layer that leaves one
    /// out resets it. For a backend's own layers on a node it places (a
    /// portal's placement, a scroll content seed); on a node the author
    /// styles, use a setter for the one field, as
    /// [`Self::set_flex_shrink`]. The author's style goes through
    /// [`Self::set_author_style`].
    ///
    /// Returns `true` iff this changed the node's **layout** geometry. The
    /// Taffy `Style` we build holds geometry only — flex / size / spacing /
    /// border widths / position / aspect-ratio. Paint properties (color,
    /// background, border-color, border-radius, box-shadow, opacity) never
    /// reach it. So a
    /// `false` return means a paint-only change (e.g. a `:hover` border-color
    /// swap): a backend can skip scheduling a layout pass for it. Text-measure
    /// inputs (font, line-height) also aren't in the Taffy `Style` — a node
    /// with a measure fn must gate on those separately (see the macOS
    /// backend's text-measure signature).
    pub fn set_style(&mut self, node: LayoutNode, rules: &StyleRules) -> bool {
        self.write_style(node, rules, false)
    }

    /// Write `flex_shrink` alone, leaving every other field (the author's
    /// `position` and `display` among them) as it is. A later author style
    /// that declares `flex_shrink` overrides it.
    pub fn set_flex_shrink(&mut self, node: LayoutNode, shrink: f32) {
        if self.is_dropped(node) {
            return;
        }
        let Ok(existing) = self.tree.style(node.0) else { return };
        if existing.flex_shrink == shrink {
            return;
        }
        let style = Style { flex_shrink: shrink, ..existing.clone() };
        let _ = self.tree.set_style(node.0, style);
    }

    /// Write one size, `width` when `horizontal` and `height` otherwise,
    /// as a backend layer, leaving every other field as it is: the slot a
    /// virtualizer gives a row whose size the author stated
    /// (`ItemSize::Known`). The author's own declaration of that size wins:
    /// while their style declares it, this becomes the value the size
    /// reverts to when the declaration goes away. `None` writes `auto`.
    pub fn set_backend_size(&mut self, node: LayoutNode, horizontal: bool, size: Option<f32>) {
        if self.is_dropped(node) || self.contents.contains(&node.0) {
            return;
        }
        let dim = size.map_or(Dimension::auto(), Dimension::length);
        let bit = if horizontal { DECL_WIDTH } else { DECL_HEIGHT };
        if let Some(d) = self.declared.get_mut(&node.0) {
            if d.mask & bit != 0 {
                if horizontal {
                    d.seed.size.width = dim;
                    d.auto.width = size.is_none();
                } else {
                    d.seed.size.height = dim;
                    d.auto.height = size.is_none();
                }
                return;
            }
        }
        // A stated size leaves the `auto_*` set as an author size does, so
        // the root fill and the revert of a dropped declaration keep it.
        let auto = if horizontal { &mut self.auto_width } else { &mut self.auto_height };
        if size.is_some() {
            auto.remove(&node.0);
        } else {
            auto.insert(node.0);
        }
        if horizontal {
            // The width written below replaces any parity pin.
            self.parity_pins.remove(&node.0);
        }
        let Ok(existing) = self.tree.style(node.0) else { return };
        let mut style = existing.clone();
        let slot = if horizontal { &mut style.size.width } else { &mut style.size.height };
        if *slot == dim {
            return;
        }
        *slot = dim;
        let _ = self.tree.set_style(node.0, style);
    }

    /// Apply the node's COMPLETE author style — what a backend's
    /// `StyleOps::apply_style` receives: the resolved base, variants and
    /// active overlays in one `StyleRules`. Like [`Self::set_style`] it
    /// writes the fields `rules` declares, and in addition a field the
    /// previous author style declared and `rules` leaves out reverts to
    /// its value from before the author declared it (see
    /// [`Self::declared`]) — the way a browser drops a declaration when
    /// its class goes away. Backend layers written with `set_style` are
    /// not author declarations, so an author restyle neither keeps nor
    /// drops them. Same return value as [`Self::set_style`].
    pub fn set_author_style(&mut self, node: LayoutNode, rules: &StyleRules) -> bool {
        self.write_style(node, rules, true)
    }

    fn write_style(&mut self, node: LayoutNode, rules: &StyleRules, author: bool) -> bool {
        if self.contents.contains(&node.0) {
            // No box: box properties are meaningless, as CSS ignores
            // them on a `display: contents` element. Nothing changed.
            return false;
        }
        // Surface lifecycle bugs cleanly: if a caller hands us a node
        // that was already freed via `remove_node`, panic *here* with a
        // backtrace pointing at the bad caller instead of letting
        // Taffy's SlotMap panic obscure the chain. The actual fix
        // belongs at the call site — keep cohort entries / reactive
        // style effects from outliving their layout node.
        assert!(
            !self.dropped.contains(&node.0),
            "LayoutTree::set_style called on already-removed node {:?} — \
             a `StyleHandle` or reactive style effect outlived its `drop_subtree`. \
             Check that the framework `Scope` owning this node is released \
             BEFORE the backend frees the Taffy slot.",
            node.0
        );
        let mut existing = self.tree.style(node.0).cloned().unwrap_or_default();
        // The author's own width and max, not its table's track or a parity
        // pass's pin.
        let unstretched = self.unstretch(node.0);
        let unpinned = self.unpin_parity(node.0);
        if unstretched || unpinned {
            existing = self.tree.style(node.0).cloned().unwrap_or_default();
        }
        let mut style = existing.clone();
        let auto_before = AutoAxes {
            width: self.auto_width.contains(&node.0),
            height: self.auto_height.contains(&node.0),
            max_width: self.auto_max_width.contains(&node.0),
        };

        // Display defaults to Flex (the framework's React-Native-like
        // convention); a style may opt a node into Grid, which is what
        // the `table` SDK uses for cross-row column alignment. We always
        // write the field so a node that loses its `display` on a
        // reactive re-apply reverts to Flex rather than keeping a stale
        // Grid.
        style.display = match rules.display {
            Some(FwDisplayKind::Grid) => Display::Grid,
            // Taffy's `None` lays the node AND its subtree out at zero
            // size, takes it out of its parent's flow (siblings close the
            // gap, `gap` doesn't count it), and hands every descendant a
            // zero layout, so no frame of the subtree can catch a hit.
            Some(FwDisplayKind::None) => Display::None,
            _ => Display::Flex,
        };
        // Grid column tracks. Only meaningful under `Display::Grid`;
        // harmless (ignored by the flex algorithm) otherwise, but we
        // clear it when absent so a reverted node doesn't keep stale
        // tracks. Rows stay implicit (`grid_auto_flow: Row` default) so
        // direct children fill the tracks left-to-right, wrapping every
        // `len()` cells — one grid row per table row.
        style.grid_template_columns = match rules.grid_template_columns.as_ref() {
            Some(cols) => cols.iter().map(track_sizing_function).collect(),
            None => Default::default(),
        };
        // Explicit grid-item placement (`grid-row` / `grid-column`).
        // Always written so a node whose placement is removed on a
        // reactive re-apply reverts to auto-flow instead of keeping a
        // stale explicit position — same revert policy as the track
        // list above. Meaningful only when the PARENT is a grid;
        // harmless otherwise (the flex algorithm ignores it).
        style.grid_row = grid_placement_line(rules.grid_row);
        style.grid_column = grid_placement_line(rules.grid_column);

        // Position — always written. An unset `position` is CSS `static`:
        // laid out in flow, insets ignored, and NOT a containing block, so
        // an absolute descendant resolves against the nearest positioned
        // ancestor (or the root), as on web. Taffy's `Static` carries
        // exactly that. A transform makes a box a containing block in CSS
        // whatever its `position`; `Relative` with no insets is the same
        // in-flow box that also claims absolute descendants.
        style.position = match rules.position {
            Some(FwPosition::Absolute) => Position::Absolute,
            Some(FwPosition::Relative) => Position::Relative,
            // Taffy lays a sticky box out in flow WITHOUT applying its
            // insets: they are the pin thresholds the backend's sticky
            // registry reads from the style (`runtime_shared::sticky`), not
            // offsets. It is a containing block, as in CSS.
            Some(FwPosition::Sticky) => Position::Sticky,
            None if rules.transform.as_ref().is_some_and(|t| !t.is_empty()) => Position::Relative,
            None => Position::Static,
        };

        // --- Flex container properties ---

        if let Some(d) = rules.flex_direction {
            style.flex_direction = match d {
                FwFlexDirection::Row => FlexDirection::Row,
                FwFlexDirection::Column => FlexDirection::Column,
                FwFlexDirection::RowReverse => FlexDirection::RowReverse,
                FwFlexDirection::ColumnReverse => FlexDirection::ColumnReverse,
            };
        }
        if let Some(w) = rules.flex_wrap {
            style.flex_wrap = match w {
                FwFlexWrap::NoWrap => FlexWrap::NoWrap,
                FwFlexWrap::Wrap => FlexWrap::Wrap,
                FwFlexWrap::WrapReverse => FlexWrap::WrapReverse,
            };
        }
        if let Some(jc) = rules.justify_content {
            style.justify_content = match jc {
                FwJustifyContent::FlexStart => JustifyContent::FLEX_START,
                FwJustifyContent::FlexEnd => JustifyContent::FLEX_END,
                FwJustifyContent::Center => JustifyContent::CENTER,
                FwJustifyContent::SpaceBetween => JustifyContent::SPACE_BETWEEN,
                FwJustifyContent::SpaceAround => JustifyContent::SPACE_AROUND,
                FwJustifyContent::SpaceEvenly => JustifyContent::SPACE_EVENLY,
            };
        } else {
            // No explicit rule. A grid container's tracks should FILL the
            // container — `justify-content: stretch` grows `auto` tracks
            // to absorb leftover space (the framework's flex `FlexStart`
            // seed would instead leave them hugging content with a gap on
            // the inline end). `stretch` also still lets a track shrink to
            // its `min-content` when space is tight, so content sizes the
            // column AND text wraps only when it genuinely can't fit —
            // matching `table-layout: auto`. Flex keeps the `FlexStart`
            // default. Set deterministically so a grid→flex revert can't
            // leave a stale `Stretch`.
            style.justify_content = if matches!(rules.display, Some(FwDisplayKind::Grid)) {
                JustifyContent::STRETCH
            } else {
                JustifyContent::FLEX_START
            };
        }
        if let Some(ai) = rules.align_items {
            style.align_items = match ai {
                FwAlignItems::FlexStart => AlignItems::FLEX_START,
                FwAlignItems::FlexEnd => AlignItems::FLEX_END,
                FwAlignItems::Center => AlignItems::CENTER,
                FwAlignItems::Stretch => AlignItems::STRETCH,
                FwAlignItems::Baseline => AlignItems::BASELINE,
            };
        }
        if let Some(ac) = rules.align_content {
            style.align_content = match ac {
                FwAlignContent::FlexStart => AlignContent::FLEX_START,
                FwAlignContent::FlexEnd => AlignContent::FLEX_END,
                FwAlignContent::Center => AlignContent::CENTER,
                FwAlignContent::Stretch => AlignContent::STRETCH,
                FwAlignContent::SpaceBetween => AlignContent::SPACE_BETWEEN,
                FwAlignContent::SpaceAround => AlignContent::SPACE_AROUND,
            };
        }
        if let Some(gap) = rules.gap.as_ref().map(Installed::installed) {
            let lp = length_to_lp(gap);
            style.gap = Size { width: lp, height: lp };
        }
        if let Some(g) = rules.row_gap.as_ref().map(Installed::installed) {
            style.gap.height = length_to_lp(g);
        }
        if let Some(g) = rules.column_gap.as_ref().map(Installed::installed) {
            style.gap.width = length_to_lp(g);
        }

        // --- Flex item properties ---

        if let Some(grow) = rules.flex_grow.as_ref().map(Installed::installed) {
            style.flex_grow = grow;
        }
        if let Some(shrink) = rules.flex_shrink.as_ref().map(Installed::installed) {
            style.flex_shrink = shrink;
        }
        if let Some(basis) = rules.flex_basis.as_ref().map(Installed::installed) {
            style.flex_basis = length_to_dim(basis);
        }
        if let Some(asf) = rules.align_self {
            style.align_self = match asf {
                FwAlignSelf::Auto => None,
                FwAlignSelf::FlexStart => Some(AlignSelf::FLEX_START),
                FwAlignSelf::FlexEnd => Some(AlignSelf::FLEX_END),
                FwAlignSelf::Center => Some(AlignSelf::CENTER),
                FwAlignSelf::Stretch => Some(AlignSelf::STRETCH),
                FwAlignSelf::Baseline => Some(AlignSelf::BASELINE),
            };
        }

        // --- Sizing ---

        if let Some(w) = rules.width.as_ref().map(Installed::installed) {
            style.size.width = length_to_dim(w);
            self.auto_width.remove(&node.0);
            // An absent `width` clears this in `revert_undeclared`.
            match Self::definite_length_of(rules.width.as_ref()) {
                Some(px) => {
                    self.declared_width.insert(node.0, px);
                }
                None => {
                    self.declared_width.remove(&node.0);
                }
            }
        }
        if let Some(h) = rules.height.as_ref().map(Installed::installed) {
            style.size.height = length_to_dim(h);
            self.auto_height.remove(&node.0);
        }
        if let Some(w) = rules.min_width.as_ref().map(Installed::installed) {
            style.min_size.width = length_to_lpa(Some(w));
        } else if self.grid_items.contains(&node.0) {
            // Grid item with no author min-width: reset the CSS `auto`
            // default (which Taffy floors at content size) to 0 so the
            // column can shrink and wrap. Re-applied here on every
            // restyle so a reactive cell keeps the reset.
            style.min_size.width = LengthPercentageAuto::length(0.0);
        } else if let Some(w) = Self::definite_length_of(rules.width.as_ref())
            // A scroll container is exempt: `set_overflow_scroll` seeds it
            // `flex_basis: 0` + `flex_grow: 1` so it FILLS its parent, and
            // flooring its declared size fights that seed (it collapsed a
            // seeded scroll box inside a hug parent).
            .filter(|_| {
                style.overflow.x != taffy::Overflow::Scroll
                    && style.overflow.y != taffy::Overflow::Scroll
            })
            .map(|w| match Self::definite_length_of(rules.max_width.as_ref()) {
                // Never floor above the author's own ceiling: `width: 800` with
                // `max_width: 500` must still resolve to 500, not be forced up
                // to 800 by its own floor.
                Some(max) => w.min(max),
                None => w,
            })
        {
            // An explicitly sized box does not shrink below its own size.
            //
            // Taffy leaves `min_size: Auto`, which for a flex item resolves to
            // the CONTENT-based automatic minimum — so a box declared 38x38
            // with a 19px icon inside shrinks to 19 whenever its row is
            // over-constrained, while the browser holds it at 38. Measured on
            // the docs app's Overview: the Principles cards' 38x38 icon boxes
            // rendered 20x38 on native and 38x38 on web (`frame.width web=38
            // linux=20`, found by the cross-platform parity sweep).
            //
            // Neither engine is *wrong* — CSS and Taffy both default
            // `flex-shrink: 1` / `min-width: auto` and differ in how they
            // resolve the automatic minimum. So the framework pins its OWN
            // default rather than inheriting either: a declared width is a
            // floor. That matches the box model the framework already commits
            // to on web (`BOX_SIZING_RESET`: "padding/border live INSIDE the
            // declared width/height") — a declared size means that size.
            //
            // Deliberately AFTER the grid-item arm: a grid item's min stays 0
            // so tracks can still shrink and wrap. Authors who want a sized
            // box to shrink say so with `min_width` or `flex_shrink`.
            style.min_size.width = LengthPercentageAuto::length(w);
        }
        if let Some(h) = rules.min_height.as_ref().map(Installed::installed) {
            style.min_size.height = length_to_lpa(Some(h));
        }
        // NOTE: deliberately NO height counterpart to the width floor above.
        // The cross axis already carries framework seeding of its own — a
        // `scroll_view` gets `flex_basis: 0` + `flex_grow: 1` so it fills its
        // parent, and flooring its declared height fought that (it collapsed a
        // seeded scroll box in a hug parent). The divergence this rule exists
        // to fix was measured on the main axis only; adding the cross axis
        // speculatively broke two existing regressions, so it stays out until
        // something actually measures a cross-axis divergence.
        if let Some(w) = rules.max_width.as_ref().map(Installed::installed) {
            style.max_size.width = length_to_lpa(Some(w));
            // Author owns max-width now — stop applying the default clamp.
            self.auto_max_width.remove(&node.0);
        }
        if let Some(h) = rules.max_height.as_ref().map(Installed::installed) {
            style.max_size.height = length_to_lpa(Some(h));
        }
        if let Some(ar) = rules.aspect_ratio {
            style.aspect_ratio = Some(ar);
        }

        // --- Padding (per-side, all optional) ---
        //
        // Author padding is tracked separately so safe-area extras
        // can be re-combined on every change. For each side: snapshot
        // the author value into `author_padding`, then write
        // `author + safe_area_extra` to Taffy. Only px is combined
        // (the common case); a percent author value falls back to a
        // pure author write — safe-area on the same side is silently
        // skipped in that mode.
        if let Some(v) = rules.padding_top.as_ref().map(Installed::installed) {
            if let FwLength::Px(px) = v {
                self.author_padding.entry(node.0).or_insert([0.0; 4])[0] = px;
                let extra = self.safe_area_extra.get(&node.0).map(|e| e[0]).unwrap_or(0.0);
                style.padding.top = LengthPercentage::length(px + extra);
            } else {
                style.padding.top = length_to_lp(v);
            }
        }
        if let Some(v) = rules.padding_right.as_ref().map(Installed::installed) {
            if let FwLength::Px(px) = v {
                self.author_padding.entry(node.0).or_insert([0.0; 4])[1] = px;
                let extra = self.safe_area_extra.get(&node.0).map(|e| e[1]).unwrap_or(0.0);
                style.padding.right = LengthPercentage::length(px + extra);
            } else {
                style.padding.right = length_to_lp(v);
            }
        }
        if let Some(v) = rules.padding_bottom.as_ref().map(Installed::installed) {
            if let FwLength::Px(px) = v {
                self.author_padding.entry(node.0).or_insert([0.0; 4])[2] = px;
                let extra = self.bottom_extra_of(node.0);
                style.padding.bottom = LengthPercentage::length(px + extra);
            } else {
                style.padding.bottom = length_to_lp(v);
            }
        }
        if let Some(v) = rules.padding_left.as_ref().map(Installed::installed) {
            if let FwLength::Px(px) = v {
                self.author_padding.entry(node.0).or_insert([0.0; 4])[3] = px;
                let extra = self.safe_area_extra.get(&node.0).map(|e| e[3]).unwrap_or(0.0);
                style.padding.left = LengthPercentage::length(px + extra);
            } else {
                style.padding.left = length_to_lp(v);
            }
        }

        // --- Border widths (per-side, all optional) ---
        //
        // A border takes layout space, as on web: the framework's box model
        // is `box-sizing: border-box` everywhere (`BOX_SIZING_RESET` on
        // web, Taffy's default here), so a declared size includes the
        // border, and an auto-sized box grows by it. Children start inside
        // the border, so a backend that paints the border inside its frame
        // never draws it over them. Web always pairs a width with a line
        // style, so a width alone is the space it takes.
        for (rule, side) in [
            (&rules.border_top_width, &mut style.border.top),
            (&rules.border_right_width, &mut style.border.right),
            (&rules.border_bottom_width, &mut style.border.bottom),
            (&rules.border_left_width, &mut style.border.left),
        ] {
            if let Some(w) = rule.as_ref().map(Installed::installed) {
                *side = LengthPercentage::length(w.max(0.0));
            }
        }

        // --- Margin (per-side, all optional) ---

        if let Some(v) = rules.margin_top.as_ref().map(Installed::installed) {
            style.margin.top = length_to_lpa(Some(v));
        }
        if let Some(v) = rules.margin_right.as_ref().map(Installed::installed) {
            style.margin.right = length_to_lpa(Some(v));
        }
        if let Some(v) = rules.margin_bottom.as_ref().map(Installed::installed) {
            style.margin.bottom = length_to_lpa(Some(v));
        }
        if let Some(v) = rules.margin_left.as_ref().map(Installed::installed) {
            style.margin.left = length_to_lpa(Some(v));
        }

        // --- Inset (top/right/bottom/left for position: absolute) ---

        if let Some(v) = rules.top.as_ref().map(Installed::installed) {
            style.inset.top = length_to_lpa(Some(v));
        }
        if let Some(v) = rules.right.as_ref().map(Installed::installed) {
            style.inset.right = length_to_lpa(Some(v));
        }
        if let Some(v) = rules.bottom.as_ref().map(Installed::installed) {
            style.inset.bottom = length_to_lpa(Some(v));
        }
        if let Some(v) = rules.left.as_ref().map(Installed::installed) {
            style.inset.left = length_to_lpa(Some(v));
        }

        // Properties the previous author style declared and this one does
        // not go back to their seed (see `declared`).
        if author {
            self.revert_undeclared(node.0, rules, &existing, &mut style, auto_before);
        }

        // Re-derive the default `max-width: 100%` cross-axis clamp from
        // the now-merged style. Runs last so it sees the final
        // `position` / `aspect_ratio` / explicit `width` this apply
        // produced, seeds included — read the merged result, not the
        // incoming `rules`.
        self.apply_default_max_width(node.0, &mut style);
        self.apply_hscroll_content_width(node.0, &mut style);

        // Track the `width: <percent>` + author `max_width: <definite px>`
        // pattern so `compute` can re-resolve its height at the capped width
        // (Taffy measures it at the pre-cap width — see the field docs). The
        // default `Percent(1.0)` clamp is NOT a definite cap, so it never
        // triggers this; only an author `Length` max-width does.
        if matches!(style.size.width.expand(), ExpandedDimension::Percent(_))
            && matches!(style.max_size.width.expand(), ExpandedLengthPercentageAuto::Length(_))
        {
            self.capped_percent_width.insert(node.0);
        } else {
            self.capped_percent_width.remove(&node.0);
        }
        let percent_max = matches!(style.max_size.width.expand(), ExpandedLengthPercentageAuto::Percent(_))
            && !self.auto_max_width.contains(&node.0);
        if matches!(style.size.width.expand(), ExpandedDimension::Percent(_)) || percent_max {
            self.percent_child.insert(node.0);
        } else {
            self.percent_child.remove(&node.0);
        }
        if !author && (rules.flex_basis.is_some() || rules.flex_grow.is_some()) {
            self.flex_set_by_layer.insert(node.0);
        }
        self.apply_fill_seed(node.0, &mut style);

        // Geometry-only diff: equal Taffy `Style` ⇒ a paint-only change.
        // A text with a line limit truncates rather than overflows, so like
        // CSS (`overflow: hidden`) it must be able to SHRINK below its
        // content width in a row: a flex item whose overflow isn't visible
        // has an automatic minimum size of 0. Taffy follows that rule only
        // for `Hidden` (a scroll container) — `Clip` keeps the content
        // minimum, as in CSS. Without it the one-line name in a table cell
        // keeps its full width and pushes its neighbour out of the cell.
        // Scroll nodes keep their own overflow (`set_overflow_scroll`).
        let truncates = matches!(rules.max_lines, Some(n) if n > 0);
        for axis in [&mut style.overflow.x, &mut style.overflow.y] {
            if *axis != taffy::Overflow::Scroll {
                *axis = if truncates { taffy::Overflow::Hidden } else { taffy::Overflow::Visible };
            }
        }

        let changed = style != existing;
        let axis_changed =
            style.display != existing.display || style.flex_direction != existing.flex_direction;
        // Only when it changed: Taffy marks the node and every ancestor
        // dirty on each `set_style`, so writing an identical style turned a
        // paint-only restyle (a hover tint) into a relayout of the subtree.
        if changed {
            self.tree
                .set_style(node.0, style)
                .expect("taffy set_style");
        }
        // A measured leaf whose font moved measures differently under the
        // same box: drop its cached measurement. A node's first style is
        // compared with no style, what it measured under until now: an
        // unstyled label can be measured for a whole session and get its
        // first style only when the OS text size changes, and treating that
        // first apply as a new node kept its old height (a new node is
        // dirty already, so marking it again costs nothing).
        // Recorded for every node: a measure fn can arrive after the
        // first style.
        let inputs = text_measure_inputs(rules);
        let prev = self
            .measure_inputs
            .insert(node.0, inputs.clone())
            .unwrap_or_else(|| text_measure_inputs(&StyleRules::default()));
        let remeasure = self.measures.contains(node.0) && prev != inputs;
        if remeasure {
            self.tree.mark_dirty(node.0).expect("taffy mark_dirty");
        }
        // The children's width clamp depends on this node's direction
        // (`apply_default_max_width`), and `view` attaches children before
        // their parent's style, so they were derived against the default.
        if axis_changed {
            for c in self.tree.children(node.0).unwrap_or_default() {
                self.refresh_default_max_width(c);
            }
        }

        // When this node IS (or just became) a grid, reset its existing
        // children as grid items. `view` builds children BEFORE attaching
        // the parent's style, so `add_child` ran while this node was still
        // the default Flex and missed them — catch them here. Idempotent.
        if matches!(rules.display, Some(FwDisplayKind::Grid)) {
            let children = self.tree.children(node.0).unwrap_or_default();
            for c in children {
                self.reset_grid_item(c);
            }
            // An all-`Auto` column grid is a content-proportional table:
            // record it so `compute` can weight the columns by content.
            // `compute` overwrites the actual Taffy tracks each pass, so
            // we don't pin them here.
            match rules.grid_template_columns.as_ref() {
                Some(cols) if !cols.is_empty() && cols.iter().all(|t| matches!(t, FwTrackSize::Auto)) => {
                    self.table_grids.insert(node.0, cols.len());
                }
                _ => self.forget_table(node.0),
            }
        } else {
            // No longer a grid: an unstated `display` is flex.
            self.forget_table(node.0);
        }
        changed || remeasure
    }

    /// The revert half of `set_author_style` (see [`Self::declared`]). `existing`
    /// is the node's Taffy style before this apply and `style` the one it
    /// is writing. A field declared now for the first time remembers its
    /// `existing` value; a field declared before and absent now gets that
    /// value back, along with the side-table state its declaration
    /// changed (`auto_*` membership, `declared_width`, `author_padding`).
    ///
    /// `min_size.width` counts as declared whenever this apply's
    /// min-width chain can write it — an author `min_width`, a grid item's
    /// reset, or the floor a definite `width` sets — so the floor goes
    /// away with the width that set it.
    fn revert_undeclared(
        &mut self,
        node: NodeId,
        rules: &StyleRules,
        existing: &Style,
        style: &mut Style,
        auto_before: AutoAxes,
    ) {
        let mut d = self.declared.remove(&node).unwrap_or_default();
        let mut released = 0u64;
        // `track!(BIT, declared_now, field.path)`: remember or restore one
        // Taffy field.
        macro_rules! track {
            ($bit:expr, $on:expr, $($f:ident).+) => {
                if $on {
                    if d.mask & $bit == 0 {
                        d.seed.$($f).+ = existing.$($f).+.clone();
                        d.mask |= $bit;
                    }
                } else if d.mask & $bit != 0 {
                    style.$($f).+ = d.seed.$($f).+.clone();
                    d.mask &= !$bit;
                    released |= $bit;
                }
            };
        }
        if rules.width.is_some() && d.mask & DECL_WIDTH == 0 {
            d.auto.width = auto_before.width;
        }
        if rules.height.is_some() && d.mask & DECL_HEIGHT == 0 {
            d.auto.height = auto_before.height;
        }
        if rules.max_width.is_some() && d.mask & DECL_MAX_WIDTH == 0 {
            d.auto.max_width = auto_before.max_width;
        }
        track!(DECL_FLEX_DIRECTION, rules.flex_direction.is_some(), flex_direction);
        track!(DECL_FLEX_WRAP, rules.flex_wrap.is_some(), flex_wrap);
        track!(DECL_ALIGN_ITEMS, rules.align_items.is_some(), align_items);
        track!(DECL_ALIGN_CONTENT, rules.align_content.is_some(), align_content);
        track!(DECL_GAP_WIDTH, rules.gap.is_some() || rules.column_gap.is_some(), gap.width);
        track!(DECL_GAP_HEIGHT, rules.gap.is_some() || rules.row_gap.is_some(), gap.height);
        track!(DECL_FLEX_GROW, rules.flex_grow.is_some(), flex_grow);
        track!(DECL_FLEX_SHRINK, rules.flex_shrink.is_some(), flex_shrink);
        track!(DECL_FLEX_BASIS, rules.flex_basis.is_some(), flex_basis);
        track!(DECL_ALIGN_SELF, rules.align_self.is_some(), align_self);
        track!(DECL_WIDTH, rules.width.is_some(), size.width);
        track!(DECL_HEIGHT, rules.height.is_some(), size.height);
        track!(
            DECL_MIN_WIDTH,
            rules.min_width.is_some()
                || self.grid_items.contains(&node)
                || Self::definite_length_of(rules.width.as_ref()).is_some(),
            min_size.width
        );
        track!(DECL_MIN_HEIGHT, rules.min_height.is_some(), min_size.height);
        track!(DECL_MAX_WIDTH, rules.max_width.is_some(), max_size.width);
        track!(DECL_MAX_HEIGHT, rules.max_height.is_some(), max_size.height);
        track!(DECL_ASPECT_RATIO, rules.aspect_ratio.is_some(), aspect_ratio);
        track!(DECL_PADDING_TOP, rules.padding_top.is_some(), padding.top);
        track!(DECL_PADDING_RIGHT, rules.padding_right.is_some(), padding.right);
        track!(DECL_PADDING_BOTTOM, rules.padding_bottom.is_some(), padding.bottom);
        track!(DECL_PADDING_LEFT, rules.padding_left.is_some(), padding.left);
        track!(DECL_MARGIN_TOP, rules.margin_top.is_some(), margin.top);
        track!(DECL_MARGIN_RIGHT, rules.margin_right.is_some(), margin.right);
        track!(DECL_MARGIN_BOTTOM, rules.margin_bottom.is_some(), margin.bottom);
        track!(DECL_MARGIN_LEFT, rules.margin_left.is_some(), margin.left);
        track!(DECL_INSET_TOP, rules.top.is_some(), inset.top);
        track!(DECL_INSET_RIGHT, rules.right.is_some(), inset.right);
        track!(DECL_INSET_BOTTOM, rules.bottom.is_some(), inset.bottom);
        track!(DECL_INSET_LEFT, rules.left.is_some(), inset.left);
        track!(DECL_BORDER_TOP, rules.border_top_width.is_some(), border.top);
        track!(DECL_BORDER_RIGHT, rules.border_right_width.is_some(), border.right);
        track!(DECL_BORDER_BOTTOM, rules.border_bottom_width.is_some(), border.bottom);
        track!(DECL_BORDER_LEFT, rules.border_left_width.is_some(), border.left);

        if released & DECL_WIDTH != 0 {
            self.declared_width.remove(&node);
            if d.auto.width {
                // Not the remembered value: `compute` bakes a root's
                // `Auto` width into a length, which this would restore.
                self.auto_width.insert(node);
                style.size.width = Dimension::auto();
            }
        }
        if released & DECL_HEIGHT != 0 && d.auto.height {
            self.auto_height.insert(node);
            style.size.height = Dimension::auto();
        }
        if released & DECL_MAX_WIDTH != 0 && d.auto.max_width {
            // `apply_default_max_width` re-derives the clamp's value.
            self.auto_max_width.insert(node);
        }
        // A dropped padding side is no author padding plus the side's
        // CURRENT safe-area / keyboard extra — the remembered value holds
        // the extra as it was when the padding was declared.
        let sides = [DECL_PADDING_TOP, DECL_PADDING_RIGHT, DECL_PADDING_BOTTOM, DECL_PADDING_LEFT];
        for (i, bit) in sides.into_iter().enumerate() {
            if released & bit == 0 {
                continue;
            }
            if let Some(author) = self.author_padding.get_mut(&node) {
                author[i] = 0.0;
            }
            let extra = if i == 2 {
                self.bottom_extra_of(node)
            } else {
                self.safe_area_extra.get(&node).map(|e| e[i]).unwrap_or(0.0)
            };
            let value = LengthPercentage::length(extra);
            match i {
                0 => style.padding.top = value,
                1 => style.padding.right = value,
                2 => style.padding.bottom = value,
                _ => style.padding.left = value,
            }
        }
        if d.mask != 0 {
            self.declared.insert(node, d);
        }
    }

    /// Re-derive the framework's default `max-width: 100%` cross-axis
    /// clamp for `node` against its merged Taffy `style`. No-op when the
    /// author set an explicit `max_width` (node not in `auto_max_width`).
    ///
    /// The clamp is LIFTED (back to `Auto`) for nodes that legitimately
    /// size wider than their parent's inline box — matching how CSS
    /// only fits-to-content/clamps normal-flow boxes:
    /// - **explicit `width`** (`!auto_width`): the author owns the size;
    ///   a `width: 600` carousel inside a 300 viewport must stay 600. Not
    ///   `FitContent`, which is content-sized and caps at the parent: Taffy
    ///   sums a flex container's item bases without capping them.
    /// - **`position: absolute`**: resolves against its containing block
    ///   and may exceed it (e.g. an `aspect_ratio` overlay sized from a
    ///   percentage height — the `aspect_ratio_resolves_width…` test).
    /// - **`aspect_ratio`**: width is derived from height and may exceed
    ///   the parent.
    /// - **horizontal-scroll content** (`hscroll_content`): content that
    ///   is meant to be wider than its scroll viewport so it can scroll.
    /// - **a negative side margin**: the node is pulled out through its
    ///   parent's padding (a list bleeding to the screen's edges through
    ///   the page gutter). CSS stretches such an item to the parent's
    ///   inner size MINUS its margins, so it comes out wider than the
    ///   parent's content box; `100%` resolves against that content box
    ///   and would cap it there, leaving the width the margins should
    ///   have added as a blank band on the end side.
    /// - **`flex_shrink: 0` in a flex row**: width is the row's MAIN axis,
    ///   and CSS keeps an unshrinkable item at its own width even past the
    ///   row's end (it overflows, or wraps to its own line and overflows
    ///   that). Capped at `100%`, a pill wrapped onto a narrow row's second
    ///   line came out squeezed to the row's width with its label wrapped,
    ///   so a row that measures its items to decide what fits read a width
    ///   that depended on its own limit and never settled. Depends on the
    ///   parent, so it is re-derived when the node is linked and when the
    ///   parent's direction changes (`refresh_default_max_width`).
    ///
    /// Otherwise the clamp is (re)asserted as `Percent(1.0)`.
    fn apply_default_max_width(&self, node: NodeId, style: &mut Style) {
        if !self.auto_max_width.contains(&node) {
            return;
        }
        let exempt = style.position == Position::Absolute
            || style.aspect_ratio.is_some()
            || (!self.auto_width.contains(&node) && style.size.width != Dimension::fit_content())
            || self.hscroll_content.contains(&node)
            || has_negative_side_margin(style)
            || (style.flex_shrink == 0.0 && self.parent_is_flex_row(node));
        style.max_size.width = if exempt {
            LengthPercentageAuto::auto()
        } else {
            LengthPercentageAuto::percent(1.0)
        };
    }

    /// Whether `node`'s layout parent is a flex container laid out in a
    /// row, so that width is the axis `flex_shrink` governs.
    fn parent_is_flex_row(&self, node: NodeId) -> bool {
        self.tree
            .parent(node)
            .and_then(|p| self.tree.style(p).ok())
            .is_some_and(|ps| {
                ps.display == Display::Flex
                    && matches!(ps.flex_direction, FlexDirection::Row | FlexDirection::RowReverse)
            })
    }

    /// Re-derive `node`'s default width clamp against its stored style,
    /// for a change that is not its own `set_style`: it was linked under
    /// a parent, or its parent's direction changed.
    fn refresh_default_max_width(&mut self, node: NodeId) {
        if !self.auto_max_width.contains(&node) {
            return;
        }
        let Ok(mut style) = self.tree.style(node).cloned() else { return };
        let before = style.max_size.width;
        self.apply_default_max_width(node, &mut style);
        if style.max_size.width != before {
            let _ = self.tree.set_style(node, style);
        }
    }

    /// Size horizontal-scroll content to its content along the scroll
    /// axis: `width: max-content` while the author leaves `width` unset.
    ///
    /// A scroll view's children stack in a flex column (as on the web), so
    /// a horizontal scroller's content is a CROSS-axis child, and
    /// `align-items: stretch` would make it exactly the viewport's width
    /// with everything past the viewport laid out outside its frame.
    /// AppKit and UIKit hit-test a view only inside its superview's
    /// bounds, so those children could not be clicked (a tab strip's
    /// later tabs). `max-content` makes the content's box cover what it
    /// holds on every backend; the web backend writes the same default
    /// (`css::HSCROLL_CONTENT_RESET`). An author who wants short content
    /// to fill the viewport adds `min_width: 100%`; an author `width` wins.
    fn apply_hscroll_content_width(&self, node: NodeId, style: &mut Style) {
        if self.hscroll_content.contains(&node) && self.auto_width.contains(&node) {
            style.size.width = Dimension::max_content();
        }
    }

    /// Mark `node` as horizontal-scroll content: exempt it from the
    /// default width clamp (so it can exceed its scroll viewport), clear
    /// any clamp already written to its Taffy style, and size it to its
    /// content ([`apply_hscroll_content_width`](Self::apply_hscroll_content_width)).
    fn exempt_as_hscroll_content(&mut self, node: NodeId) {
        self.hscroll_content.insert(node);
        if let Ok(mut style) = self.tree.style(node).cloned() {
            let before = style.clone();
            if self.auto_max_width.contains(&node) {
                style.max_size.width = LengthPercentageAuto::auto();
            }
            self.apply_hscroll_content_width(node, &mut style);
            if style != before {
                let _ = self.tree.set_style(node, style);
            }
        }
    }

    /// Undo [`exempt_as_hscroll_content`](Self::exempt_as_hscroll_content)
    /// for a node leaving its horizontal scroller: back to `width: auto`
    /// (when the author never set one) and the default width clamp.
    fn unexempt_hscroll_content(&mut self, node: NodeId) {
        self.hscroll_content.remove(&node);
        if let Ok(mut style) = self.tree.style(node).cloned() {
            let before = style.clone();
            if self.auto_width.contains(&node) {
                style.size.width = Dimension::auto();
            }
            self.apply_default_max_width(node, &mut style);
            if style != before {
                let _ = self.tree.set_style(node, style);
            }
        }
    }

    /// Install a measure function for a node, in place of any measure
    /// it had. Taffy calls it during layout when the node has no
    /// explicit size, passing the available cross-axis size and
    /// expecting the intrinsic main-axis size in return. Wrapping text
    /// that reads only its width takes [`Self::set_text_measure_fn`].
    pub fn set_measure_fn(&mut self, node: LayoutNode, f: MeasureFn) {
        if self.is_dropped(node) {
            return;
        }
        self.measures.text.remove(&node.0);
        self.measures.fns.insert(node.0, f);
        // Tell Taffy this leaf has a measure func so it doesn't
        // collapse to its `size`.
        let _ = self.tree.mark_dirty(node.0);
    }

    /// The author's intrinsic size for an image (`image(intrinsic_size =
    /// (w, h))`, `ImageHints::size`), or `None` to drop it. Until it is
    /// dropped the image lays out as if its picture were that size, decoded
    /// or not, and with that aspect ratio: unstyled it is `w × h`, with
    /// only a width styled its height follows the ratio. That reserves the
    /// image's space before its file arrives, so nothing below it moves,
    /// the same on every backend that lays out with this tree. It replaces
    /// the node's measure (a backend's decoded natural size) while set, as
    /// an `<img>`'s `width`/`height` attributes do in a browser. The aspect
    /// ratio is a backend layer: an author `aspect_ratio` wins, and the
    /// hint's comes back when the author's goes away. A size that isn't
    /// positive on both sides is dropped.
    pub fn set_image_size_hint(&mut self, node: LayoutNode, size: Option<(f32, f32)>) {
        if self.is_dropped(node) {
            return;
        }
        let size = size.filter(|&(w, h)| w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite());
        match size {
            Some((width, height)) => {
                self.measures.image_sizes.insert(node.0, Size { width, height });
            }
            None => {
                self.measures.image_sizes.remove(&node.0);
            }
        }
        let ratio = size.map(|(w, h)| w / h);
        let author_ratio = self.declared.get_mut(&node.0).filter(|d| d.mask & DECL_ASPECT_RATIO != 0);
        if let Some(d) = author_ratio {
            d.seed.aspect_ratio = ratio;
        } else if let Ok(existing) = self.tree.style(node.0) {
            let style = Style { aspect_ratio: ratio, ..existing.clone() };
            let _ = self.tree.set_style(node.0, style);
        }
        let _ = self.tree.mark_dirty(node.0);
    }

    /// Install a [`TextMeasureFn`] for a wrapping-text leaf, in place of
    /// any measure it had. Use it for content whose size depends only on
    /// the width it wraps at; anything that reads the offered height (a
    /// scroller, a control that fills) keeps a [`MeasureFn`].
    pub fn set_text_measure_fn(&mut self, node: LayoutNode, f: TextMeasureFn) {
        if self.is_dropped(node) {
            return;
        }
        self.measures.fns.remove(&node.0);
        self.measures.text.insert(node.0, TextMeasure::new(f));
        let _ = self.tree.mark_dirty(node.0);
    }

    /// Drop the text answers of every leaf Taffy will measure again: its
    /// content may have changed since (see [`TextMeasureFn`]). Run at the
    /// start of each public compute, before any Taffy pass cleans a node.
    fn refresh_text_measures(&mut self) {
        let tree = &self.tree;
        for (&id, t) in self.measures.text.iter_mut() {
            if tree.dirty(id).unwrap_or(true) {
                t.clear();
            }
        }
    }

    /// Mark a node as needing re-measure on the next layout pass.
    /// Used by native backends when the underlying widget's intrinsic
    /// content changed (e.g. `UILabel.text` swapped) but neither the
    /// layout style nor the children topology changed — Taffy would
    /// otherwise use its cached size.
    pub fn mark_dirty(&mut self, node: LayoutNode) {
        if self.is_dropped(node) {
            return;
        }
        // A contents node has no Taffy footprint; the real ancestor
        // owns its children's layout.
        if let Some(n) = self.real_ancestor(node.0) {
            let _ = self.tree.mark_dirty(n);
        }
    }

    /// True iff Taffy has marked this node (or any of its descendants
    /// via `mark_dirty` propagation) as needing recomputation. Backends
    /// use this to skip `compute()` on hidden persistent roots whose
    /// subtree hasn't been touched since the last layout pass — a
    /// stack navigator that keeps N screens mounted otherwise pays
    /// N × per-root layout cost on every refresh, even though only
    /// one root is active.
    pub fn is_dirty(&self, node: LayoutNode) -> bool {
        if self.is_dropped(node) {
            return false;
        }
        match self.real_ancestor(node.0) {
            Some(n) => self.tree.dirty(n).unwrap_or(true),
            None => true,
        }
    }

    /// Mark a node as a scroll container on the given axis. Maps to
    /// Taffy's `overflow.x` / `overflow.y` = `Overflow::Scroll`, which
    /// (a) — with the fill seed below — gives the node a definite main-axis size from its parent's
    /// constraint rather than from its children's content (so the
    /// scroll viewport doesn't grow to fit its content) and (b)
    /// disables children's contribution to the parent's intrinsic
    /// size on the scroll axis.
    ///
    /// Backends that render their own scroll machinery (terminal's
    /// cell-grid clip + offset; future hosts) call this at create
    /// time so the Taffy layout matches the rendered scroll-viewport
    /// behavior.
    ///
    /// Native scroll-view backends that parent the scroll content as a
    /// Taffy *child* of the scroll node — **iOS** (direct subviews of the
    /// UIScrollView), **Android** (inner FrameLayout), **macOS**
    /// (documentView) — MUST call this. Parenting the content under the
    /// scroll node makes the content's size contribute to the scroll node's
    /// automatic minimum size (a flex item's auto-min is its min-content),
    /// so without `overflow:scroll` a `flex_grow` scroll node grows to its
    /// content height instead of being bounded by its parent — it ends up as
    /// tall as its content and has nothing to scroll. The native scroll view
    /// still does its own pixel clipping + content-offset; this call only
    /// fixes the Taffy *sizing* of the viewport node.
    ///
    /// This one-axis spelling — the virtualizers' — seeds the fill on
    /// either axis: a list or grid viewport with no intrinsic size of its
    /// own fills its parent. A `scroll_view` goes through
    /// [`set_overflow_scroll_axis`](Self::set_overflow_scroll_axis), which
    /// seeds only a vertical scroller.
    pub fn set_overflow_scroll(&mut self, node: LayoutNode, horizontal: bool) {
        self.mark_overflow_scroll(node, runtime_shared::ScrollAxis::from_horizontal(horizontal), true);
    }

    /// [`set_overflow_scroll`](Self::set_overflow_scroll) for any
    /// [`ScrollAxis`](runtime_shared::ScrollAxis), including
    /// `Both`: every scrolling axis gets `Overflow::Scroll` (so the
    /// content's extent on it never feeds the viewport's size), and when X
    /// scrolls the direct children are exempt from the default
    /// `max-width: 100%` clamp and sized `width: max-content` unless the
    /// author gives them a width. A two-axis viewport's content is therefore
    /// unconstrained on both axes — what the author's own direction and
    /// alignment give it — and [`scroll_content_extent`](Self::scroll_content_extent)
    /// reports it unclipped on both.
    ///
    /// The `scroll_view` path: the fill seed is written only when the
    /// viewport scrolls vertically (see the note at the seed).
    pub fn set_overflow_scroll_axis(&mut self, node: LayoutNode, axis: runtime_shared::ScrollAxis) {
        self.mark_overflow_scroll(node, axis, axis.scrolls_y());
    }

    /// [`set_overflow_scroll_axis`](Self::set_overflow_scroll_axis) /
    /// [`set_overflow_scroll`](Self::set_overflow_scroll), with or without
    /// the fill seed.
    fn mark_overflow_scroll(&mut self, node: LayoutNode, axis: runtime_shared::ScrollAxis, seed_fill: bool) {
        if self.is_dropped(node) {
            return;
        }
        let _ = self.tree.set_style(node.0, {
            let mut style = self
                .tree
                .style(node.0)
                .cloned()
                .unwrap_or(Style::default());
            if axis.scrolls_x() {
                style.overflow.x = taffy::Overflow::Scroll;
            }
            if axis.scrolls_y() {
                style.overflow.y = taffy::Overflow::Scroll;
            }
            // The fill seed (`flex_basis: 0` + `flex_grow: 1`: "fill the
            // available main-axis space from the parent" rather than "be as
            // big as your content", which would leave no scrollable area) is
            // written below by `apply_fill_seed`, which gives way to an
            // author's own size on the scroll axis.
            //
            // A `scroll_view` is seeded only when it scrolls vertically
            // (`seed_fill`). A horizontal-only one (a tab strip) is
            // content-tall, as
            // on web, whose `overflow-x` box has no flex seed: seeded, it
            // grew into a column's leftover height (its row stretched
            // every tab to it), and inside a content-sized column its
            // zero basis left the column shorter than the content it then
            // laid out — the overflow a clipping parent cut off. Its width
            // needs no seed: a column stretches it, and in a row its
            // automatic minimum is 0 (`overflow.x: Scroll`), so it shrinks
            // to the space there is. Pinned by
            // `regression_horizontal_scroller_in_a_column_is_content_tall_not_seeded`.
            style
        });
        if seed_fill {
            let axes = self.fill_seeded.entry(node.0).or_insert((false, false));
            axes.0 |= axis.scrolls_x();
            axes.1 |= axis.scrolls_y();
            if let Ok(existing) = self.tree.style(node.0) {
                let mut style = existing.clone();
                self.apply_fill_seed(node.0, &mut style);
                let _ = self.tree.set_style(node.0, style);
            }
        }
        // A horizontal scroller's content is meant to exceed the
        // viewport (that's what scrolls), so its children opt out of the
        // default `max-width: 100%` clamp and are sized to their content
        // (`exempt_as_hscroll_content`). Record the parent and
        // exempt any children already attached; `add_child` exempts ones
        // added later. Called at scroll-view create time, so the child
        // list is usually empty here — the `add_child` hook does most of
        // the work.
        if axis.scrolls_x() {
            self.hscroll_parents.insert(node.0);
            if let Ok(children) = self.tree.children(node.0) {
                for child in children {
                    self.exempt_as_hscroll_content(child);
                }
            }
        }
    }

    /// The fill seed of a viewport `mark_overflow_scroll` seeded:
    /// `flex_basis: 0` + `flex_grow: 1`, so it fills its parent rather than
    /// growing to its content, unless the author sized it.
    ///
    /// A definite px size on the viewport's scroll axis (`height` on a
    /// vertical one, `width` on a horizontal-only one) means that size, as it
    /// does on the web, whose scroll boxes carry no seed: the seed gives way
    /// to `flex_basis: auto` + `flex_grow: 0`, so the size is the base size.
    /// Left in place, the seed's `flex_basis: 0` shadows `height` in a flex
    /// column (CSS's own rule), and a list styled 400 tall filled the screen
    /// (#901). An author's `flex_basis` or `flex_grow`, or one a backend
    /// layer set, is theirs and is never touched. A size on the cross axis
    /// leaves the seed alone: dropping it would collapse an unmeasured
    /// viewport to 0 on its scroll axis.
    ///
    /// Derived from the merged style on every write, so removing the size
    /// restores the fill. Pinned by `regression_a_sized_list_keeps_its_height_not_the_fill`.
    fn apply_fill_seed(&self, node: NodeId, style: &mut Style) {
        let Some(&(x, y)) = self.fill_seeded.get(&node) else { return };
        if self.flex_set_by_layer.contains(&node) {
            return;
        }
        let mask = self.declared.get(&node).map_or(0, |d| d.mask);
        let author_grow = mask & DECL_FLEX_GROW != 0;
        let author_basis = mask & DECL_FLEX_BASIS != 0;
        let scroll_size = if y { style.size.height } else if x { style.size.width } else { return };
        let sized = matches!(scroll_size.expand(), ExpandedDimension::Length(_));
        if !author_basis {
            style.flex_basis =
                if sized { taffy::Dimension::auto() } else { taffy::Dimension::from_length(0.0) };
        }
        if !author_grow {
            style.flex_grow = if sized { 0.0 } else { 1.0 };
        }
    }

    /// Set (or clear) an animated `max-height` cap on a node, bypassing
    /// the full `set_style` translation. Native backends call this to
    /// realize [`AnimProp::MaxHeight`](runtime_shared::animation::AnimProp::MaxHeight)
    /// per animation frame — the reference consumer is idea-ui's
    /// `Collapsible(transition = Measured)`, which tweens the body's
    /// max-height between `0` and its measured content height to
    /// collapse / expand. `Some(h)` clamps the node to `h` DIPs; `None`
    /// clears the cap back to Taffy `Auto` (matching the web backend
    /// clearing `style.maxHeight`).
    ///
    /// Why a dedicated setter rather than routing through `set_style`:
    /// the animated value updates ~60×/sec and carries no other style
    /// info, so building a `StyleRules` per frame would be wasteful.
    /// More importantly, the Collapsible's chrome (padding / opacity /
    /// border) animates via a *concurrent* variant swap that goes
    /// through `set_author_style` and does NOT declare `max_height`.
    /// Because a restyle leaves a Taffy field alone when neither it nor
    /// the previous author style declared it, the cap written here
    /// survives that restyle — this setter
    /// is the single writer of `max_size.height` for an animated node.
    /// Taffy's own `set_style` marks the node dirty, so the next
    /// `compute()` reflows it (and its siblings).
    pub fn set_animated_max_height(&mut self, node: LayoutNode, value: Option<f32>) {
        if self.is_dropped(node) {
            return;
        }
        let mut style = self
            .tree
            .style(node.0)
            .cloned()
            .unwrap_or(Style::default());
        style.max_size.height = match value {
            Some(h) => LengthPercentageAuto::length(h.max(0.0)),
            None => LengthPercentageAuto::auto(),
        };
        let _ = self.tree.set_style(node.0, style);
    }

    /// Set a node's intrinsic content size. Used by native backends
    /// to seed Text / Button / Image / etc. with the size their
    /// native widget would prefer (UIView.intrinsicContentSize,
    /// View.measure(...)).
    ///
    /// We write the intrinsic into `min_size` (a floor) AND
    /// `flex_basis` (the main-axis content size). We **deliberately
    /// leave `size` as `Auto`** so the CSS Flex `align-items: stretch`
    /// behavior applies — when the parent stretches its children in
    /// the cross axis, the child can only grow if its cross size is
    /// `auto`. If we wrote the intrinsic into `size.width`, a button
    /// inside a vertical column would be stuck at its content width
    /// instead of stretching to fill the column.
    ///
    /// Author styles that explicitly set `width`/`height` still
    /// override — `set_style` writes those into `size` directly.
    pub fn set_intrinsic_size(&mut self, node: LayoutNode, width: f32, height: f32) {
        if self.is_dropped(node) {
            return;
        }
        let mut style = self
            .tree
            .style(node.0)
            .cloned()
            .unwrap_or(Style::default());
        if width >= 0.0 {
            style.min_size.width = LengthPercentageAuto::length(width);
        }
        if height >= 0.0 {
            style.min_size.height = LengthPercentageAuto::length(height);
        }
        // flex_basis seeds the main-axis content size for flex items.
        // Without a measure_func, Taffy needs *some* hint of what the
        // content's natural main-axis extent is; using the larger of
        // width/height as a heuristic isn't right in general but works
        // for the common case (Text/Button placed in row or column).
        // Better: a real measure_func that reports per-axis content
        // size — already plumbed via `set_measure_fn`.
        self.tree
            .set_style(node.0, style)
            .expect("taffy set_style");
    }

    /// Run flex layout against the given viewport size. Frames are
    /// then readable via [`Self::frame_of`].
    ///
    /// Roots get their size forced to the viewport — without this,
    /// a root whose author style is `width: auto / height: auto`
    /// would collapse to its children's intrinsic size (often zero
    /// for empty subtrees), making the whole subtree invisible.
    /// Authors are presumed to want the root to fill its host area
    /// unless they explicitly override.
    pub fn compute(&mut self, root: LayoutNode, width: f32, height: f32) {
        if self.is_dropped(root) {
            return;
        }
        let _t = PhaseTimer::start("layout_compute");
        self.compute_inner(root, width, height);
        // The pass rebuilt the hoisted list of every block it laid out as
        // a container: free what those lists no longer name.
        self.release_held();
    }

    fn compute_inner(&mut self, root: LayoutNode, width: f32, height: f32) {
        if self.contents.contains(&root.0) {
            // Nothing to lay out: an unattached contents node's children
            // are roots of their own (see `is_root`).
            return;
        }
        if self.blockified.contains(&root.0) {
            self.arrange_blockified(root.0);
        }
        // Fill viewport on axes the author left as `Auto`, but
        // preserve explicit `width` / `height`. Without this fallback,
        // a root with `width: auto / height: auto` would collapse to
        // its children's intrinsic size (often zero for empty
        // subtrees), making the whole subtree invisible. With it, a
        // root that does set an explicit width (e.g. a 320pt drawer
        // sidebar) keeps that width and won't get expanded to the
        // full viewport.
        //
        // We consult `auto_width` / `auto_height` rather than reading
        // the current style — the previous `compute()` call already
        // overwrote the style's `Auto` axes with `Length(viewport)`,
        // so checking the style itself would falsely conclude that
        // the author had set them explicitly and skip refilling on
        // the next viewport change (orientation flip, etc.).
        // Read before the root's own style is written below, which marks it.
        let settled = self.tables_settled.get(&root.0) == Some(&(width, height))
            && !self.tree.dirty(root.0).unwrap_or(true);
        let current = self.tree.style(root.0).cloned().unwrap_or(Style::default());
        if settled && self.filled_root_style(root.0, &current, width, height) == current {
            // Nothing under the root changed since it was laid out in this
            // space: every frame stands, and so do the parity pins that made
            // them. Taffy would hit the root's cache, then still round every
            // node.
            #[cfg(test)]
            {
                self.clean_computes += 1;
            }
            phase_timer::count("layout_compute_clean");
            return;
        }
        // Laid out again: the parity passes below start from the author's
        // widths, and pin afresh where they still bind.
        let mut within = Within::new(root.0);
        self.release_parity_pins(&mut within);
        let current = self.tree.style(root.0).cloned().unwrap_or(Style::default());
        let style = self.filled_root_style(root.0, &current, width, height);
        // Only when it changed: `set_style` marks the root dirty, and an
        // unconditional write made every compute relay the root out.
        if style != current {
            self.tree.set_style(root.0, style).expect("taffy set_style");
        }

        let space = Size {
            width: AvailableSpace::Definite(width),
            height: AvailableSpace::Definite(height),
        };
        self.refresh_text_measures();
        // Take the measures out so the closure passed to
        // `compute_layout_with_measure` doesn't have to borrow `self`
        // (the closure runs *inside* `self.tree.compute_layout_with_measure`
        // which holds a mutable borrow on the tree).
        let mut measures = std::mem::take(&mut self.measures);

        self.layout_with_tables(root.0, space, &mut measures, settled);
        self.tables_settled.insert(root.0, (width, height));
        self.measures = measures;

        // --- CSS-parity second pass for `width: %` + `max_width: <px>` ---
        //
        // Taffy sized these nodes' WIDTH correctly (it caps to the max-width),
        // but it measured their content HEIGHT at the *pre-cap* percent width.
        // For a wrapping child (a `text_area`, multi-line `text`) the height is
        // therefore measured at a WIDER width than the box renders at → fewer
        // lines → an ancestor shorter than its content → the content below
        // clips. Browsers measure height at the used (capped) width.
        //
        // The width Taffy resolved IS the used width, so pin each node whose
        // cap actually BOUND to that definite width and recompute: now the
        // height is measured at the same width the box renders at. We only act
        // when a cap bound (resolved width == the px max), so a viewport
        // narrower than the cap — where the percent already governs and the
        // height is correct — pays nothing. The pin stays until the root is
        // laid out again (see `parity_pins`), which gives the percent back,
        // so a new viewport width re-resolves the cap fresh.
        if !self.capped_percent_width.is_empty() {
            let capped: Vec<NodeId> = self
                .capped_percent_width
                .iter()
                .copied()
                .filter(|&n| within.contains(&self.tree, n))
                .collect();
            let mut pinned_any = false;
            for n in capped {
                let (Ok(layout), Ok(style)) = (self.tree.layout(n), self.tree.style(n)) else {
                    continue;
                };
                let resolved_w = layout.size.width;
                // Cap bound iff the resolved width reached the definite max.
                let bound = matches!(style.max_size.width.expand(), ExpandedLengthPercentageAuto::Length(m)
                    if resolved_w + 0.5 >= m && resolved_w.is_finite());
                if bound {
                    let mut pinned = style.clone();
                    self.parity_pins.entry(n).or_insert(style.size.width);
                    pinned.size.width = Dimension::length(resolved_w);
                    let _ = self.tree.set_style(n, pinned);
                    pinned_any = true;
                }
            }
            if pinned_any {
                let _t = PhaseTimer::start("layout_capped_width_pass");
                let mut measures = std::mem::take(&mut self.measures);
                self.tree
                    .compute_layout_with_measure(root.0, space, |inputs, node_id, _ctx, style| {
                        measures.leaf(inputs, node_id, style)
                    })
                    .expect("taffy compute_layout (capped-width pass)");
                self.measures = measures;
            }
        }

        self.percent_child_pass(root.0, space, &mut within);
    }

    /// `current` with the root fill applied: the `Auto` axes take the
    /// viewport.
    fn filled_root_style(&self, root: NodeId, current: &Style, width: f32, height: f32) -> Style {
        let mut style = current.clone();
        if self.auto_width.contains(&root) {
            style.size.width = Dimension::length(width);
        }
        if self.auto_height.contains(&root) {
            style.size.height = Dimension::length(height);
        }
        style
    }

    /// CSS-parity pass for a percentage-width child of a shrink-to-fit
    /// parent (see the `percent_child` field). After the main pass, a parent
    /// with an `auto` width and height whose percentage child now runs past
    /// its content box is pinned to the width Taffy resolved for it (its
    /// used, fit-content width) and the tree is laid out again: with a
    /// definite width the child's percentage resolves while the parent's
    /// height is measured, as a browser does. The pins stay until the root
    /// is laid out again (see `parity_pins`), which gives each parent its
    /// `auto` width back to re-resolve from its content. Acts only where a
    /// child under `root` overflowed, so a tree without the pattern pays
    /// one set walk.
    fn percent_child_pass(&mut self, root: NodeId, space: Size<AvailableSpace>, within: &mut Within) {
        if self.percent_child.is_empty() {
            return;
        }
        let children: Vec<NodeId> =
            self.percent_child.iter().copied().filter(|&n| within.contains(&self.tree, n)).collect();
        let mut pins: Vec<(NodeId, Dimension)> = Vec::new();
        for child in children {
            let Some(parent) = self.tree.parent(child) else { continue };
            if pins.iter().any(|(p, _)| *p == parent) {
                continue;
            }
            let (Ok(cl), Ok(cs), Ok(pl), Ok(ps)) =
                (self.tree.layout(child), self.tree.style(child), self.tree.layout(parent), self.tree.style(parent))
            else {
                continue;
            };
            if cs.position == Position::Absolute
                || !ps.size.width.is_auto()
                || !ps.size.height.is_auto()
                || !pl.size.width.is_finite()
            {
                continue;
            }
            let content_bottom = pl.size.height - pl.padding.bottom - pl.border.bottom;
            let content_right = pl.size.width - pl.padding.right - pl.border.right;
            let overflows = cl.location.y + cl.size.height + cl.margin.bottom > content_bottom + 0.5
                || cl.location.x + cl.size.width + cl.margin.right > content_right + 0.5;
            if overflows {
                pins.push((parent, ps.size.width));
            }
        }
        if pins.is_empty() {
            return;
        }
        let _t = PhaseTimer::start("layout_percent_child_pass");
        for &(parent, original_w) in &pins {
            if let (Ok(layout), Ok(style)) = (self.tree.layout(parent), self.tree.style(parent)) {
                let mut pinned = style.clone();
                pinned.size.width = Dimension::length(layout.size.width);
                self.parity_pins.entry(parent).or_insert(original_w);
                let _ = self.tree.set_style(parent, pinned);
            }
        }
        let mut measures = std::mem::take(&mut self.measures);
        self.tree
            .compute_layout_with_measure(root, space, |inputs, node_id, _ctx, style| measures.leaf(inputs, node_id, style))
            .expect("taffy compute_layout (percent-child pass)");
        self.measures = measures;
    }

    /// Lay `root` out in `space`, resolving the tables under it.
    ///
    /// A table grid (see `table_grids`) gets `table-layout: auto` columns,
    /// as a browser sizes them. A pass gives each grid its width `W` (a
    /// bounded stretch child reports its container's width regardless of
    /// column content). For each all-`Auto` grid we measure every column's
    /// max-content (per cell, IN ISOLATION: a layout of the cell with
    /// MaxContent available — during normal layout Taffy measures a grid
    /// item at the GRID's width and clamps to it) and size columns:
    ///   - fits (Σmax ≤ W): column = max-content + a share of the
    ///     leftover proportional to max-content.
    ///   - over-full: WATER-FILL. Short columns keep their content; the
    ///     largest columns shrink to a common cap C with Σ min(max,C)=W.
    ///     For the common one-wide-column table this is the browser
    ///     result — the text column gives back the overflow and wraps,
    ///     short columns stay hugged to their content.
    /// We deliberately do NOT use the exact CSS min/max formula: the GPU
    /// backend's text engine reports min-content ≈ 0 for long/unbreakable
    /// strings (its `measure_min_content` returns ~0), which would let
    /// short columns collapse below their content. Water-fill needs only
    /// the reliable max-content. The widths are pinned as fixed px tracks
    /// and the tree is laid out again.
    ///
    /// The pins are this pass's answer, not the grid's style: left in place
    /// they are the table's content width to whatever measures it next (a
    /// shrink-to-fit table never left its first width, and an outer table
    /// measured a nested one at its old columns). So a pass starts by taking
    /// them all off. Not before it has to: when no table's content changed
    /// and each one's width comes from outside it ([`Self::width_is_given`]),
    /// a pass with the pins on shows whether any of those widths changed,
    /// and usually none did.
    ///
    /// Tables nest outermost first, with a layout per level, because each
    /// depends on the other one way: the outer's columns on the inner's
    /// content, the inner's width on the outer's columns.
    ///
    /// `settled`: nothing under `root` has changed since its tables were
    /// resolved for this `space`, so the pins still hold.
    fn layout_with_tables(
        &mut self,
        root: NodeId,
        space: Size<AvailableSpace>,
        measures: &mut Measures,
        settled: bool,
    ) {
        let levels = if settled {
            Vec::new()
        } else {
            let _t = PhaseTimer::start("layout_table_levels");
            self.table_levels(root)
        };
        // Grids whose width comes from outside them (or from the outer table
        // they follow): the same pinned or not, so re-pinning one needs no
        // unpinned pass to learn its width.
        let free: HashSet<NodeId> = levels
            .iter()
            .enumerate()
            .flat_map(|(level, grids)| grids.iter().map(move |&(grid, _)| (level, grid)))
            .filter(|&(level, grid)| {
                if level == 0 {
                    self.width_is_given(grid, root)
                } else {
                    self.follows_its_outer_table(grid)
                }
            })
            .map(|(_, grid)| grid)
            .collect();
        // A new width for the root moves (nearly) every table's width: lay
        // out once for them all instead of first with the old columns.
        let resized = matches!(space.width, AvailableSpace::Definite(w)
            if self.tables_settled.get(&root).is_some_and(|&(was, _)| was != w));
        // A grid keeps its pinned columns when nothing in it changed and its
        // width can't have: clean, and given from outside (or by the outer
        // table it follows). Only the others are unpinned and measured again.
        // Re-pinning a grid rewrites its style and lays each cell out in
        // isolation, which dirties the whole table, so one changed table on a
        // page must not send every table on it through that.
        let mut stale: HashSet<NodeId> = levels
            .iter()
            .flatten()
            .map(|&(grid, _)| grid)
            .filter(|&grid| {
                resized
                    || !(self.table_widths.contains_key(&grid)
                        && !self.tree.dirty(grid).unwrap_or(true)
                        && (free.contains(&grid) || self.scroller_keeps(grid, root)))
            })
            .collect();
        let mut laid_out = false;
        if stale.is_empty() {
            self.layout_pass(root, space, measures);
            laid_out = true;
            stale = levels
                .iter()
                .flatten()
                .filter(|&&(grid, _)| !self.kept_columns_hold(grid))
                .map(|&(grid, _)| grid)
                .collect();
            if stale.is_empty() {
                self.record_table_scrollers(root, &levels);
                return;
            }
        }
        // A table inside a re-measured one follows its new columns.
        let nested: Vec<NodeId> = levels
            .iter()
            .flatten()
            .map(|&(grid, _)| grid)
            .filter(|&grid| !stale.contains(&grid) && stale.iter().any(|&s| self.is_under(grid, s)))
            .collect();
        stale.extend(nested);
        if !self.repin_tables(root, space, measures, &levels, &stale, &free, laid_out) {
            // A kept grid's width moved after all (a new viewport together
            // with a changed table): measure every table again.
            let all: HashSet<NodeId> = levels.iter().flatten().map(|&(grid, _)| grid).collect();
            self.repin_tables(root, space, measures, &levels, &all, &free, true);
        }
        self.record_table_scrollers(root, &levels);
    }

    /// Whether a table in a horizontal scroller can keep its columns. Its
    /// columns are a function of what the scroller holds and the scroller's
    /// width alone. So they stand while nothing in the scroller changed
    /// (clean), and the scroller's width comes from outside it (so the
    /// table's own columns can't move it) and is what it was when they were
    /// last laid out, which [`Self::kept_columns_hold`] checks after the
    /// pass.
    fn scroller_keeps(&self, grid: NodeId, root: NodeId) -> bool {
        let Some(scroller) = self.scroller_of(grid, root) else { return false };
        self.table_scrollers.get(&grid).is_some_and(|&(s, _)| s == scroller)
            && !self.tree.dirty(scroller).unwrap_or(true)
            && self.width_is_given(scroller, root)
    }

    /// The horizontal scroller `grid` is laid out in, below `root`.
    fn scroller_of(&self, grid: NodeId, root: NodeId) -> Option<NodeId> {
        let mut cur = grid;
        // Bounded by the view tree; the guard is against a malformed cycle.
        for _ in 0..512 {
            if cur == root {
                return None;
            }
            let parent = self.tree.parent(cur)?;
            if self.hscroll_content.contains(&cur) && self.hscroll_parents.contains(&parent) {
                return Some(parent);
            }
            cur = parent;
        }
        None
    }

    /// After a pass that kept `grid`'s pinned columns: whether a fresh
    /// resolve would give the same ones. Its width is the one they were
    /// resolved for, and for a table in a scroller the scroller is still
    /// the width it was.
    fn kept_columns_hold(&self, grid: NodeId) -> bool {
        self.table_widths.get(&grid) == Some(&self.width_of(grid))
            && self
                .table_scrollers
                .get(&grid)
                .is_none_or(|&(s, w)| self.width_of(s) == w)
    }

    /// Note each table's scroller and its width as this compute leaves them.
    fn record_table_scrollers(&mut self, root: NodeId, levels: &[Vec<(NodeId, usize)>]) {
        for &(grid, _) in levels.iter().flatten() {
            match self.scroller_of(grid, root) {
                Some(s) => {
                    let w = self.width_of(s);
                    self.table_scrollers.insert(grid, (s, w));
                }
                None => {
                    self.table_scrollers.remove(&grid);
                }
            }
        }
    }

    /// Unpin the grids in `stale`, lay `root` out, and pin them again level
    /// by level. Whether every other grid in `levels` kept the width its
    /// columns were pinned for.
    ///
    /// A `free` grid's width doesn't depend on its columns, so it stays
    /// pinned until it is pinned again (unless it sits inside another stale
    /// grid, which measures it); when no grid needed unpinning and
    /// the tree was `laid_out` as it stands, that layout already holds every
    /// width to pin to.
    #[allow(clippy::too_many_arguments)]
    fn repin_tables(
        &mut self,
        root: NodeId,
        space: Size<AvailableSpace>,
        measures: &mut Measures,
        levels: &[Vec<(NodeId, usize)>],
        stale: &HashSet<NodeId>,
        free: &HashSet<NodeId>,
        laid_out: bool,
    ) -> bool {
        let mut unpinned = false;
        for &(grid, n) in levels.iter().flatten() {
            // One inside another re-measured table is unpinned all the same:
            // the outer table measures its cells' max-content, and a pinned
            // inner table would report its old columns.
            let inside_stale = || stale.iter().any(|&s| s != grid && self.is_under(grid, s));
            if stale.contains(&grid) && (!free.contains(&grid) || inside_stale()) {
                self.unpin_table(grid, n);
                unpinned = true;
            }
        }
        if unpinned || !laid_out {
            self.layout_pass(root, space, measures);
        }
        for level in levels {
            let mut pinned = false;
            for &(grid, n) in level {
                if !stale.contains(&grid) {
                    continue;
                }
                let w = self.width_of(grid);
                self.table_widths.insert(grid, w);
                pinned |= self.pin_table(grid, n, w, measures);
            }
            if pinned {
                // The per-cell isolation computes scrambled the tree's
                // layout; lay it out once more from the root with the pinned
                // px columns.
                self.layout_pass(root, space, measures);
            }
        }
        levels
            .iter()
            .flatten()
            .filter(|(grid, _)| !stale.contains(grid))
            .all(|&(grid, _)| self.kept_columns_hold(grid))
    }

    fn width_of(&self, node: NodeId) -> f32 {
        self.tree.layout(node).map(|l| l.size.width).unwrap_or(0.0)
    }

    /// Whether a nested table is in the flow of the one it is inside, whose
    /// columns are then all that changes its width. An out-of-flow box on the
    /// way is sized from its containing block instead.
    fn follows_its_outer_table(&self, grid: NodeId) -> bool {
        let mut cur = grid;
        for _ in 0..512 {
            let Ok(style) = self.tree.style(cur) else { return false };
            if !matches!(style.position, Position::Relative | Position::Static) {
                return false;
            }
            let Some(parent) = self.tree.parent(cur) else { return false };
            if self.table_grids.contains_key(&parent) {
                return true;
            }
            cur = parent;
        }
        false
    }

    /// Whether `node`'s width comes from outside it: no change to what is in
    /// it can change the width it is laid out at. A table's own columns then
    /// can't feed back into the width they are resolved for.
    ///
    /// Answers `true` only for the shapes it can be sure of: a chain of
    /// stretched items of unwrapped columns, and the one flexible item of a
    /// row of otherwise fixed items ([`Self::takes_the_rest_of_its_row`]),
    /// up to a root of a set width (a length, or a percent of the space it
    /// is laid out in). That is how a page holds a table; anything else is
    /// treated as measured.
    fn width_is_given(&self, node: NodeId, root: NodeId) -> bool {
        let mut cur = node;
        // Bounded by the view tree; the guard is against a malformed cycle.
        for _ in 0..512 {
            let Ok(style) = self.tree.style(cur) else { return false };
            if cur == root {
                // A root is laid out in a definite space, so a percent of it
                // is as fixed as a length.
                return matches!(
                    style.size.width.expand(),
                    ExpandedDimension::Length(_) | ExpandedDimension::Percent(_)
                );
            }
            let Some(parent) = self.tree.parent(cur) else { return false };
            let Ok(ps) = self.tree.style(parent) else { return false };
            let in_flow = matches!(style.position, Position::Relative | Position::Static);
            let width_of_its_own = style.aspect_ratio.is_some()
                || style.margin.left.is_auto()
                || style.margin.right.is_auto()
                || self.hscroll_parents.contains(&parent)
                || self.hscroll_content.contains(&cur);
            if !in_flow || width_of_its_own {
                return false;
            }
            let one_cell = self.blockified.contains(&parent) && ps.display == Display::Grid;
            let column = ps.display == Display::Flex
                && matches!(ps.flex_direction, FlexDirection::Column | FlexDirection::ColumnReverse)
                && ps.flex_wrap == FlexWrap::NoWrap;
            if !one_cell && !column {
                if self.takes_the_rest_of_its_row(cur, parent) {
                    cur = parent;
                    continue;
                }
                return false;
            }
            match style.size.width.expand() {
                // Never flexed on this axis: it is the column's cross axis.
                ExpandedDimension::Length(_) => return true,
                ExpandedDimension::Percent(_) => {}
                ExpandedDimension::Auto => {
                    let align = style.align_self.unwrap_or(ps.align_items);
                    if !matches!(align, AlignItems::STRETCH | AlignItems::NORMAL) {
                        return false;
                    }
                }
                _ => return false,
            }
            cur = parent;
        }
        false
    }

    /// Whether `item` is the one flexible item of a single-line flex row
    /// whose other items are all a fixed width: it then takes what the row
    /// has left, whatever it holds (the content column beside a sidebar).
    ///
    /// With one item flexing both ways by at least 1, all the free space,
    /// positive or negative, goes to it, so its width is the row's inner
    /// width minus the others', clamped by its own min and max. That holds
    /// only if none of those depends on content: the item's min width is
    /// set (an `auto` min is its min-content), and each other item neither
    /// grows nor shrinks and has a set basis (or width) and min width. A
    /// factor under 1 hands out only part of the free space (CSS), and an
    /// `auto` margin takes space first, so neither qualifies.
    fn takes_the_rest_of_its_row(&self, item: NodeId, row: NodeId) -> bool {
        let Ok(rs) = self.tree.style(row) else { return false };
        if rs.display != Display::Flex
            || !matches!(rs.flex_direction, FlexDirection::Row | FlexDirection::RowReverse)
            || rs.flex_wrap != FlexWrap::NoWrap
        {
            return false;
        }
        let set = |d: ExpandedDimension| {
            matches!(d, ExpandedDimension::Length(_) | ExpandedDimension::Percent(_))
        };
        let set_min = |d: ExpandedLengthPercentageAuto| {
            matches!(
                d,
                ExpandedLengthPercentageAuto::Length(_) | ExpandedLengthPercentageAuto::Percent(_)
            )
        };
        let no_auto_margin = |s: &Style| !s.margin.left.is_auto() && !s.margin.right.is_auto();
        for child in self.tree.children(row).unwrap_or_default() {
            let Ok(cs) = self.tree.style(child) else { return false };
            if cs.display == Display::None || cs.position == Position::Absolute {
                continue;
            }
            if !no_auto_margin(cs) {
                return false;
            }
            let fixed = if child == item {
                cs.flex_grow >= 1.0 && cs.flex_shrink >= 1.0 && set_min(cs.min_size.width.expand())
            } else {
                cs.flex_grow == 0.0
                    && cs.flex_shrink == 0.0
                    && set_min(cs.min_size.width.expand())
                    && (set(cs.flex_basis.expand())
                        || (cs.flex_basis.is_auto() && set(cs.size.width.expand())))
            };
            if !fixed {
                return false;
            }
        }
        true
    }

    fn layout_pass(
        &mut self,
        root: NodeId,
        space: Size<AvailableSpace>,
        measures: &mut Measures,
    ) {
        let _t = PhaseTimer::start("layout_taffy_pass");
        #[cfg(test)]
        {
            self.taffy_passes += 1;
        }
        self.tree
            .compute_layout_with_measure(root, space, |inputs, id, _ctx, style| {
                measures.leaf(inputs, id, style)
            })
            .expect("taffy compute_layout");
    }

    /// The table grids under `root` with their column counts, by how many
    /// other tables each is inside. In a fixed order: `table_grids` iterates
    /// differently in every tree.
    ///
    /// ONLY the grids under `root`: a host can have several Taffy ROOTS —
    /// iOS makes one per screen mounted into a `UIViewController`, and
    /// portals are orphan roots by construction — and drives them with one
    /// `compute` per root. The isolation measure lays each CELL out as its
    /// own root, which overwrites that cell's location with (0, 0); only the
    /// re-layout of `root` puts them back. A grid under a DIFFERENT root
    /// would be left scrambled: correct sizes, every cell stacked at the
    /// grid's origin.
    fn table_levels(&self, root: NodeId) -> Vec<Vec<(NodeId, usize)>> {
        let mut levels: Vec<Vec<(NodeId, usize)>> = Vec::new();
        for (&grid, &n) in &self.table_grids {
            if n == 0 || !self.is_under(grid, root) {
                continue;
            }
            let mut level = 0;
            let mut cur = grid;
            // Bounded like `is_under`, which just walked the same chain.
            while cur != root {
                let Some(parent) = self.tree.parent(cur) else { break };
                level += usize::from(self.table_grids.contains_key(&parent));
                cur = parent;
            }
            if levels.len() <= level {
                levels.resize_with(level + 1, Vec::new);
            }
            levels[level].push((grid, n));
        }
        for level in &mut levels {
            level.sort_unstable_by_key(|(grid, _)| u64::from(*grid));
        }
        levels
    }

    /// Give a table back its author's columns, and its exact cells the width
    /// they declared.
    fn unpin_table(&mut self, grid: NodeId, n: usize) {
        if let Ok(style) = self.tree.style(grid) {
            let auto: Vec<GridTemplateComponent<String>> =
                (0..n).map(|_| track_sizing_function(&FwTrackSize::Auto)).collect();
            if style.grid_template_columns != auto {
                let style = Style { grid_template_columns: auto, ..style.clone() };
                let _ = self.tree.set_style(grid, style);
            }
        }
        for cell in self.tree.children(grid).unwrap_or_default() {
            self.unstretch(cell);
        }
    }

    /// `node` is not a table grid (any more): its cells are nothing's exact
    /// columns.
    fn forget_table(&mut self, node: NodeId) {
        if self.table_grids.remove(&node).is_none() {
            return;
        }
        self.table_widths.remove(&node);
        self.table_scrollers.remove(&node);
        for cell in self.tree.children(node).unwrap_or_default() {
            self.unstretch(cell);
        }
    }

    /// Give an exact cell back the width and max it declares. Whether it was
    /// holding its track's.
    fn unstretch(&mut self, cell: NodeId) -> bool {
        let Some(max) = self.stretched_cells.remove(&cell) else { return false };
        let declared = self.declared_width.get(&cell).copied();
        if let Ok(mut style) = self.tree.style(cell).cloned() {
            style.size.width = declared.map_or(Dimension::auto(), Dimension::length);
            style.max_size.width = max;
            let _ = self.tree.set_style(cell, style);
        }
        true
    }

    /// Give a node back the width a parity pass pinned over (see
    /// `parity_pins`). Whether it held a pin.
    fn unpin_parity(&mut self, node: NodeId) -> bool {
        let Some(width) = self.parity_pins.remove(&node) else { return false };
        if let Ok(mut style) = self.tree.style(node).cloned() {
            style.size.width = width;
            let _ = self.tree.set_style(node, style);
        }
        true
    }

    /// Give back every parity pin under `within`'s root.
    fn release_parity_pins(&mut self, within: &mut Within) {
        if self.parity_pins.is_empty() {
            return;
        }
        let under: Vec<NodeId> =
            self.parity_pins.keys().copied().filter(|&n| within.contains(&self.tree, n)).collect();
        for n in under {
            self.unpin_parity(n);
        }
    }

    /// Size a table's columns from its cells' content and its width `w`, and
    /// pin them. Whether it did.
    fn pin_table(
        &mut self,
        grid: NodeId,
        n: usize,
        w: f32,
        measures: &mut Measures,
    ) -> bool {
        let _t = PhaseTimer::start("layout_table_pin");
        #[cfg(test)]
        {
            self.table_pins += 1;
        }
        let children = self.tree.children(grid).unwrap_or_default();
        if children.is_empty() || w <= 0.0 {
            return false;
        }
        let mut pinned = false;
        // Measure ONLY each column's max-content (the unwrapped
        // single-line width). It's measured per cell IN ISOLATION
        // (`compute_layout` on the cell with MaxContent available),
        // because during normal layout Taffy measures a grid item
        // at the GRID's width and clamps to it. We do NOT use
        // min-content: this backend's text engine reports ~0
        // min-content for long/unbreakable strings, so the CSS
        // min/max formula collapses short columns. max-content alone
        // is reliable and drives the water-fill below.
        let mut cols = vec![TableColumnInput::default(); n];
        // Exact cells, with the column each one sits in — their
        // Taffy width is rewritten to the final track below.
        let mut exact_cells: Vec<(NodeId, usize)> = Vec::new();
        // Column attribution. Auto-flow children map to columns
        // in document order (`auto_idx % n` — one grid row per
        // table row). An EXPLICITLY placed child (`grid_column:
        // Line(l)`) belongs to the column its start line names —
        // the table SDK places every cell explicitly the moment
        // a row carries a proxy backdrop or a spanning cell, and
        // index-order attribution would smear those cells across
        // the wrong columns (the backdrops occupy child slots
        // too). A child spanning multiple tracks (the `1 / -1`
        // row backdrop, a `colspan` cell) belongs to no single
        // column: it's skipped — both from attribution and from
        // the isolation measure. A browser spreads a spanning
        // cell's content over the columns it covers; the SDK
        // documents that a native spanning cell wraps inside the
        // width its columns already have instead.
        let mut auto_idx = 0usize;
        for c in children.iter() {
            use taffy::style::GridPlacement as Gp;
            let col: Option<usize> = match self.tree.style(*c).map(|s| s.grid_column.clone()) {
                Ok(gc) => match (gc.start, gc.end) {
                    (Gp::Line(l), Gp::Auto) => {
                        // 1-based CSS line → 0-based column;
                        // negative lines count from the end
                        // (line -1 is line n+1).
                        let line = l.as_i16();
                        let positive = if line > 0 {
                            line as i32
                        } else {
                            n as i32 + 2 + line as i32
                        };
                        usize::try_from(positive - 1).ok().filter(|i| *i < n)
                    }
                    (Gp::Auto, Gp::Auto) => {
                        let k = auto_idx % n;
                        auto_idx += 1;
                        Some(k)
                    }
                    // Any explicit end line or span: the item
                    // covers more than one column (or an
                    // unsupported shape) — never drives a
                    // single column's width.
                    _ => None,
                },
                Err(_) => None,
            };
            let Some(col) = col else { continue };
            // An author `min_width` floors its column (a browser
            // honours `min-width` on a cell the same way).
            if let Ok(ExpandedLengthPercentageAuto::Length(min)) =
                self.tree.style(*c).map(|s| s.min_size.width.expand())
            {
                cols[col].floor = cols[col].floor.max(min);
            }
            // A declared width is the column's content width, and
            // marks it exact. No isolation measure: the Taffy
            // width may hold last compute's stretch (see below).
            if let Some(dw) = self.declared_width.get(c).copied() {
                let e = cols[col].exact.get_or_insert(0.0);
                *e = e.max(dw);
                cols[col].max_content = cols[col].max_content.max(dw);
                exact_cells.push((*c, col));
                continue;
            }
            let _ = self.tree.compute_layout_with_measure(
                *c,
                Size {
                    width: AvailableSpace::MaxContent,
                    height: AvailableSpace::MaxContent,
                },
                |inputs, id, _c, style| measures.leaf(inputs, id, style),
            );
            cols[col].max_content = cols[col]
                .max_content
                .max(self.tree.layout(*c).map(|l| l.size.width).unwrap_or(0.0));
        }
        let widths = table_column_widths(w, &cols);
        // Stretch exact cells to their final track. A column held
        // at a declared width is wider than it only when EVERY
        // column is exact and the table is wider than their sum —
        // a browser then stretches the columns, and its `<td>`
        // always fills its column. A native cell with a definite
        // width would instead sit at that width inside a wider
        // track (borders and background stopping short), so the
        // cell's Taffy width follows the track. `declared_width`
        // keeps the author value for the next compute.
        for (cell, col) in exact_cells {
            if let Ok(mut cs) = self.tree.style(cell).cloned() {
                let track = widths[col];
                self.stretched_cells.entry(cell).or_insert(cs.max_size.width);
                cs.size.width = Dimension::length(track);
                if let ExpandedLengthPercentageAuto::Length(m) = cs.max_size.width.expand() {
                    if m < track {
                        cs.max_size.width = LengthPercentageAuto::length(track);
                    }
                }
                let _ = self.tree.set_style(cell, cs);
            }
        }
        if let Ok(mut s) = self.tree.style(grid).cloned() {
            s.grid_template_columns = widths
                .iter()
                .map(|px| {
                    GridTemplateComponent::Single(MinMax {
                        min: MinTrackSizingFunction::length(*px),
                        max: MaxTrackSizingFunction::length(*px),
                    })
                })
                .collect();
            let _ = self.tree.set_style(grid, s);
            pinned = true;
        }
        pinned
    }

    /// The main-axis size `root` lays out to when its cross axis is
    /// `cross` and its main axis may grow to fit its content — a
    /// virtualized row's natural height in a vertical list (`horizontal =
    /// false`: width `cross`, height measured), or width in a horizontal
    /// one. For `ItemSize::Measured` lists, whose rows are detached roots
    /// that [`Self::compute`] would force to the box they are given.
    ///
    /// The cross axis is pinned to `cross` when the author left it `Auto`
    /// (the row fills its lane, as `compute` would fill it); the main axis
    /// keeps the author's own size if they set one, else sizes to its
    /// content under max-content available space. Leaves the frames of
    /// the measuring layout behind: call `compute` with the final box
    /// before reading frames.
    pub fn measure_main(&mut self, root: LayoutNode, horizontal: bool, cross: f32) -> f32 {
        if self.is_dropped(root) || self.contents.contains(&root.0) {
            return 0.0;
        }
        let mut style = self.tree.style(root.0).cloned().unwrap_or_default();
        let (cross_auto, main_auto) = if horizontal {
            (self.auto_height.contains(&root.0), self.auto_width.contains(&root.0))
        } else {
            (self.auto_width.contains(&root.0), self.auto_height.contains(&root.0))
        };
        // `compute` overwrote the author's `Auto` axes with lengths; put
        // the main axis back to `Auto` so it can follow the content.
        let (cross_dim, main_dim) = if horizontal {
            (&mut style.size.height, &mut style.size.width)
        } else {
            (&mut style.size.width, &mut style.size.height)
        };
        if cross_auto {
            *cross_dim = Dimension::length(cross);
        }
        if main_auto {
            *main_dim = Dimension::auto();
        }
        self.tree.set_style(root.0, style).expect("taffy set_style");
        let space = if horizontal {
            Size { width: AvailableSpace::MaxContent, height: AvailableSpace::Definite(cross) }
        } else {
            Size { width: AvailableSpace::Definite(cross), height: AvailableSpace::MaxContent }
        };
        self.refresh_text_measures();
        let mut measures = std::mem::take(&mut self.measures);
        self.layout_with_tables(root.0, space, &mut measures, false);
        self.tables_settled.remove(&root.0);
        self.measures = measures;
        let size = self.tree.layout(root.0).map(|l| l.size).unwrap_or_default();
        if horizontal { size.width } else { size.height }
    }

    /// Read the most recently computed frame for `node`. Returns the
    /// zero frame before [`Self::compute`] or after [`Self::remove_node`].
    pub fn frame_of(&self, node: LayoutNode) -> Frame {
        // Taffy's layout() indexes the slot before it can return an error.
        if self.is_dropped(node) {
            return Frame::default();
        }
        if self.contents.contains(&node.0) {
            // No box of its own: report the real ancestor's box at the
            // origin. Its children's frames are relative to that
            // ancestor, so a backend parenting them under the contents
            // node's native view places them correctly with no
            // translation. Unattached: nothing to report.
            return match self.real_ancestor(node.0) {
                Some(a) if a != node.0 => {
                    let f = self.frame_of(LayoutNode(a));
                    Frame { x: 0.0, y: 0.0, width: f.width, height: f.height }
                }
                _ => Frame::default(),
            };
        }
        let layout = self.tree.layout(node.0).copied().unwrap_or_default();
        let (dx, dy) = self.containing_block_offset(node.0);
        Frame {
            x: layout.location.x - dx,
            y: layout.location.y - dy,
            width: layout.size.width,
            height: layout.size.height,
        }
    }

    /// `node`'s content box, in its own coordinates: `x`/`y` are its
    /// left and top border plus padding, `width`/`height` what is left of
    /// the frame inside them. A backend that draws content itself (text
    /// on the GPU backend) wraps and places it in this box. A contents
    /// node has no box of its own: its content box is its frame.
    pub fn content_box_of(&self, node: LayoutNode) -> Frame {
        if self.is_dropped(node) {
            return Frame::default();
        }
        if self.contents.contains(&node.0) {
            let f = self.frame_of(node);
            return Frame { x: 0.0, y: 0.0, width: f.width, height: f.height };
        }
        let l = self.tree.layout(node.0).copied().unwrap_or_default();
        let (left, top) = (l.border.left + l.padding.left, l.border.top + l.padding.top);
        let (right, bottom) = (l.border.right + l.padding.right, l.border.bottom + l.padding.bottom);
        Frame {
            x: left,
            y: top,
            width: (l.size.width - left - right).max(0.0),
            height: (l.size.height - top - bottom).max(0.0),
        }
    }

    /// Where `node`'s layout parent's border box sits inside the box
    /// Taffy positioned `node` against, when those differ; `(0, 0)`
    /// otherwise.
    ///
    /// Taffy lays an out-of-flow box out from its containing block — the
    /// nearest positioned ancestor, or the layout root when there is none
    /// — and its `location` is relative to THAT box. Native backends nest
    /// each view inside its parent's view, so [`Self::frame_of`] must be
    /// parent-relative: subtracting this offset re-bases the location.
    /// Every ancestor strictly between the parent and the containing block
    /// is `static`, hence in flow, so each one's `location` is relative to
    /// its own parent and the offsets simply add up.
    fn containing_block_offset(&self, node: NodeId) -> (f32, f32) {
        let out_of_flow = self.tree.style(node).is_ok_and(|s| s.position.is_out_of_flow());
        if !out_of_flow {
            return (0.0, 0.0);
        }
        let (mut dx, mut dy) = (0.0, 0.0);
        let mut cur = self.tree.parent(node);
        while let Some(p) = cur {
            let parent = self.tree.parent(p);
            let positioned = self.tree.style(p).is_ok_and(|s| s.position.is_positioned());
            if positioned || parent.is_none() {
                break;
            }
            let loc = self.tree.layout(p).map(|l| l.location).unwrap_or_default();
            dx += loc.x;
            dy += loc.y;
            cur = parent;
        }
        (dx, dy)
    }

    /// Whether `node`'s current Taffy style is `position: absolute` —
    /// i.e. it's taken out of normal flow and contributes no in-flow
    /// size to its parent.
    pub fn is_absolute(&self, node: LayoutNode) -> bool {
        if self.is_dropped(node) {
            return false;
        }
        self.tree
            .style(node.0)
            .map(|s| s.position == Position::Absolute)
            .unwrap_or(false)
    }

    /// Returns `true` if `node` has no parent in the layout tree —
    /// i.e. it's a root that the caller should run [`Self::compute`]
    /// against. Backends with multiple disconnected subtrees (iOS's
    /// per-screen mounts via `mount_screen_in_vc`) use this to find
    /// all roots after build.
    ///
    /// A contents node is never a root: it has nothing to compute. Its
    /// children are roots of their own while it is unattached, and link
    /// under the real ancestor once it is.
    pub fn is_root(&self, node: LayoutNode) -> bool {
        if self.is_dropped(node) {
            return false;
        }
        !self.contents.contains(&node.0) && self.tree.parent(node.0).is_none()
    }

    /// Debug: format a node's resolved Taffy style as a string, for
    /// log diagnostics. Includes the flex-container props that
    /// matter for "why isn't this view positioned where I expect"
    /// debugging.
    pub fn debug_style(&self, node: LayoutNode) -> String {
        if self.is_dropped(node) {
            return "removed".to_string();
        }
        if self.contents.contains(&node.0) {
            return "display=contents".to_string();
        }
        let s = self
            .tree
            .style(node.0)
            .cloned()
            .unwrap_or(Style::default());
        format!(
            "flex_dir={:?} justify={:?} align_items={:?} gap=({:?},{:?}) padding={:?},{:?},{:?},{:?} size=({:?},{:?}) min=({:?},{:?})",
            s.flex_direction,
            s.justify_content,
            s.align_items,
            s.gap.width, s.gap.height,
            s.padding.top, s.padding.right, s.padding.bottom, s.padding.left,
            s.size.width, s.size.height,
            s.min_size.width, s.min_size.height,
        ) + &format!(
            " grow={} shrink={} basis={:?} overflow=({:?},{:?})",
            s.flex_grow, s.flex_shrink, s.flex_basis, s.overflow.x, s.overflow.y
        )
    }

    /// Return the direct LOGICAL children of `node` — the backend's own
    /// child list, where a contents node is one entry with children of
    /// its own. Walking this from a root visits every registered node
    /// under it, contents nodes included; [`children_of`](Self::children_of)
    /// walks the flat layout tree and never reaches one.
    /// [`Self::logical_children_of`] without allocating, for walks a backend
    /// runs over the whole tree on every pass.
    pub fn for_each_logical_child(&self, node: LayoutNode, mut f: impl FnMut(LayoutNode)) {
        if let Some(kids) = self.logical_children.get(&node.0) {
            for &n in kids {
                f(LayoutNode(n));
            }
        }
    }

    /// [`Self::children_of`] without allocating, for walks a backend runs
    /// over the whole tree on every pass.
    pub fn for_each_child(&self, node: LayoutNode, mut f: impl FnMut(LayoutNode)) {
        if self.is_dropped(node) {
            return;
        }
        if self.contents.contains(&node.0) {
            self.for_each_logical_child(node, f);
            return;
        }
        for i in 0..self.tree.child_count(node.0) {
            if let Ok(child) = self.tree.child_at_index(node.0, i) {
                f(LayoutNode(child));
            }
        }
    }

    pub fn logical_children_of(&self, node: LayoutNode) -> Vec<LayoutNode> {
        self.logical_children
            .get(&node.0)
            .map(|k| k.iter().map(|n| LayoutNode(*n)).collect())
            .unwrap_or_default()
    }

    /// Return the direct LAYOUT children of `node` — the flat Taffy
    /// children, with contents nodes collapsed into their own children.
    /// Used by backends that need to walk a subtree's resolved frames
    /// (e.g. iOS's `scrollView.contentSize` sync, which sums child
    /// extents to determine the scrollable area); every frame returned
    /// is relative to `node`. A contents node reports its logical
    /// children (their frames are relative to its real ancestor, which
    /// is also what its own synthesized frame spans).
    pub fn children_of(&self, node: LayoutNode) -> Vec<LayoutNode> {
        if self.is_dropped(node) {
            return Vec::new();
        }
        if self.contents.contains(&node.0) {
            return self
                .logical_children
                .get(&node.0)
                .map(|k| k.iter().map(|n| LayoutNode(*n)).collect())
                .unwrap_or_default();
        }
        self.tree
            .children(node.0)
            .map(|cs| cs.into_iter().map(LayoutNode).collect())
            .unwrap_or_default()
    }

    /// Mark a portal that stays in the child list for ordering but whose
    /// backend lays it out against the viewport. Its entire subtree is
    /// outside the content space of ancestor scrollers until removal.
    pub fn mark_hoisted_portal(&mut self, node: LayoutNode) {
        if self.is_dropped(node) {
            return;
        }
        self.hoisted_portals.insert(node.0);
    }

    /// Compute the scrollable content extent of a scroll node — the
    /// `(width, height)` a backend should set as its scroll view's
    /// `contentSize` — by walking the node's descendants in its content
    /// coordinate space, **respecting clipping**. Absolute children count
    /// unless the backend marks them with [`Self::mark_hoisted_portal`].
    /// A removed scroller has zero extent on both axes.
    ///
    /// A naive "bounding box of every descendant frame on both axes" walk
    /// over-reports: it counts content that is clipped (never visible /
    /// reachable), inflating `contentSize` so the scroll view scrolls to
    /// dead space. Two clipping rules fix that:
    ///
    /// 1. **The scroll view clips its CROSS axis to its own frame.** A
    ///    vertical scroller can't scroll sideways, so a child wider than its
    ///    bounds is clipped — it must not extend `contentSize.width`. Only
    ///    the SCROLL axis is unbounded (that's what scrolls). Which axis is
    ///    which is read from the node's own Taffy `overflow` (set by
    ///    [`set_overflow_scroll`](Self::set_overflow_scroll)).
    /// 2. **A descendant that clips its overflow bounds its subtree to its
    ///    own frame** — e.g. a nested scroll view scrolls its own content;
    ///    that content must not leak into the outer scroller's extent.
    ///
    /// A node with `overflow: Visible` does NOT clip — its overflowing
    /// children legitimately extend the extent (e.g. a sidebar whose
    /// `min_height: 100%` container is clamped to the viewport but whose
    /// Spacer-pushed footer sits below must still drive `contentSize.height`;
    /// only the SCROLL axis benefits — the cross axis is clipped by rule 1).
    ///
    /// Note: `StyleRules { overflow: Hidden }` is a backend-level
    /// `clipsToBounds` not reflected in Taffy `overflow`, so rule 2 here only
    /// fires for nodes Taffy knows clip (scroll views). Rule 1 still bounds
    /// the cross axis regardless — which is what stops an over-wide child (a
    /// non-wrapping button row, a wide table) from turning a vertical
    /// scroller into a horizontal one.
    pub fn scroll_content_extent(&self, scroll: LayoutNode) -> (f32, f32) {
        if self.is_dropped(scroll) {
            return (0.0, 0.0);
        }
        let style = self.tree.style(scroll.0).cloned().unwrap_or(Style::default());
        let sf = self.frame_of(scroll);
        // The SCROLL axis is unbounded; the CROSS axis clips to the frame.
        let scrolls_x = style.overflow.x == taffy::Overflow::Scroll;
        let scrolls_y = style.overflow.y == taffy::Overflow::Scroll;
        let clip_right = if scrolls_x { f32::INFINITY } else { sf.width };
        let clip_bottom = if scrolls_y { f32::INFINITY } else { sf.height };

        let mut max_x = 0.0_f32;
        let mut max_y = 0.0_f32;
        // (node, accumulated origin x/y, inherited clip right/bottom).
        let mut stack: Vec<(LayoutNode, f32, f32, f32, f32)> = self
            .children_of(scroll)
            .into_iter()
            .map(|c| (c, 0.0, 0.0, clip_right, clip_bottom))
            .collect();
        while let Some((node, ox, oy, cr, cb)) = stack.pop() {
            if self.hoisted_portals.contains(&node.0) {
                continue;
            }
            let f = self.frame_of(node);
            let nx = ox + f.x;
            let ny = oy + f.y;
            // This node's extent, clamped to the clip rect it lives in.
            max_x = max_x.max((nx + f.width).min(cr));
            max_y = max_y.max((ny + f.height).min(cb));
            // If this node clips an axis, tighten that axis's clip bound for
            // its subtree. (`Visible` → no clip → children inherit cr/cb.)
            let s = self.tree.style(node.0).cloned().unwrap_or(Style::default());
            let child_cr = if s.overflow.x != taffy::Overflow::Visible {
                cr.min(nx + f.width)
            } else {
                cr
            };
            let child_cb = if s.overflow.y != taffy::Overflow::Visible {
                cb.min(ny + f.height)
            } else {
                cb
            };
            for child in self.children_of(node) {
                stack.push((child, nx, ny, child_cr, child_cb));
            }
        }
        (max_x, max_y)
    }

    /// Return `node`'s parent in the layout tree, or `None` if it's a
    /// root. Used by backends that need to walk a subtree's resolved
    /// frames upward — e.g. iOS's `Position::Sticky` impl sums Taffy
    /// frame Y values from a sticky child to its enclosing scroll
    /// view to derive the child's natural y in the scroll view's
    /// content coordinate space (unaffected by UIKit transforms).
    ///
    /// This is the LAYOUT parent — the node `frame_of` is relative to —
    /// so a contents node is skipped: a child of one reports the real
    /// ancestor, and a contents node reports its own real ancestor.
    pub fn parent_of(&self, node: LayoutNode) -> Option<LayoutNode> {
        if self.is_dropped(node) {
            return None;
        }
        if self.contents.contains(&node.0) {
            return self
                .logical_parent
                .get(&node.0)
                .and_then(|p| self.real_ancestor(*p))
                .map(LayoutNode);
        }
        self.tree.parent(node.0).map(LayoutNode)
    }
}

impl Default for LayoutTree {
    fn default() -> Self {
        Self::new()
    }
}

// =============================================================================
// Length conversion helpers (used by set_style)
// =============================================================================

fn length_to_lp(l: FwLength) -> LengthPercentage {
    match l {
        FwLength::Px(v) => LengthPercentage::length(v),
        FwLength::Percent(v) => LengthPercentage::percent(v / 100.0),
        // `Full` is a corner-radius concept (see `Length::resolve_radius`);
        // it describes a shape, not a layout size, so it has no meaning to
        // Taffy. Treated as the same "not a layout length" as `Auto`.
        FwLength::Auto | FwLength::Full | FwLength::FitContent => LengthPercentage::length(0.0),
        // Viewport units never reach layout: the style layer resolves them
        // to `Px` against the world's viewport before `apply_style`
        // (`runtime_vocabulary::viewport_units`). One that slips through
        // has no viewport here to resolve against, so it counts as unset.
        FwLength::Vw(_)
        | FwLength::Vh(_)
        | FwLength::Vmin(_)
        | FwLength::Vmax(_)
        | FwLength::Dvh(_)
        | FwLength::Svh(_)
        | FwLength::Lvh(_) => LengthPercentage::length(0.0),
    }
}

/// One table column's sizing inputs, gathered from its cells by the
/// table-grid pass in [`LayoutTree::compute`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct TableColumnInput {
    /// Widest max-content (unwrapped) width of the column's cells. For
    /// an exact column this includes the declared width.
    max_content: f32,
    /// The largest declared `width` among the column's cells. `Some`
    /// makes the column EXACT: held at this width, taking none of the
    /// table's spare width while any non-exact column can take it.
    exact: Option<f32>,
    /// The largest `min_width` among the column's cells — the column
    /// never resolves narrower (unless the table is over-full of floors,
    /// in which case the grid overflows exactly as a browser table does).
    floor: f32,
}

/// Resolve a `table-layout: auto` column set into px widths for a grid
/// `w` wide. Pure, so the arithmetic is unit-tested on its own.
///
/// Mirrors what Chrome's auto table layout does with the inputs the
/// framework can express (measured against a real `<table>` when this
/// was written):
///
/// - An EXACT column (a cell with a px `width`) sits at that width.
///   Spare width goes to the other columns, so a table whose columns are
///   all exact but one makes that one FILL — no separate "fill" concept
///   is needed, and none exists on web either (`width: 100%` on a cell
///   squeezes every other column down to its min-content).
/// - Every other column gets its max-content plus a share of what is
///   left, proportional to its content (wider columns get more).
/// - Over-full: water-fill the non-exact columns. Each resolves to
///   `max(floor, min(max_content, C))` for the one cap `C` that makes
///   them fit — short columns keep their content, the widest give width
///   back and wrap. With no floors this is exactly the earlier
///   sort-based water-fill.
/// - When every column is exact and they don't fill `w`, the browser
///   stretches them in proportion; so does this.
///
/// We deliberately avoid min-content (the GPU text engine reports ~0
/// for long unbreakable strings — see the call site), which is why the
/// over-full case does not reproduce the browser's min-content floor.
/// One known divergence: when the exact columns ALONE exceed `w`, a
/// browser shrinks them; this keeps them and lets the grid overflow,
/// because the alternative needs that same min-content.
fn table_column_widths(w: f32, cols: &[TableColumnInput]) -> Vec<f32> {
    let n = cols.len();
    let mut widths = vec![0.0_f32; n];
    let is_auto = |c: &TableColumnInput| c.exact.is_none();
    // Exact columns first: held at max(declared, floor).
    let mut exact_sum = 0.0;
    for (i, c) in cols.iter().enumerate() {
        if let Some(e) = c.exact {
            widths[i] = e.max(c.floor);
            exact_sum += widths[i];
        }
    }
    let autos: Vec<usize> = (0..n).filter(|i| is_auto(&cols[*i])).collect();
    let remaining = w - exact_sum;
    if autos.is_empty() {
        // Every column exact. Stretch proportionally when there is room
        // (browser behaviour); never shrink (see the divergence note).
        if remaining > 0.0 && exact_sum > 0.0 {
            for wi in widths.iter_mut() {
                *wi += remaining * *wi / exact_sum;
            }
        }
        return widths;
    }
    let content = |i: usize| cols[i].max_content.max(cols[i].floor);
    let sum_auto: f32 = autos.iter().map(|i| content(*i)).sum();
    if sum_auto <= remaining {
        // Fits: content plus a share of the leftover in proportion to
        // content (equal shares when every auto column is empty).
        let extra = remaining - sum_auto;
        for &i in &autos {
            widths[i] = content(i)
                + if sum_auto > 0.0 {
                    extra * content(i) / sum_auto
                } else {
                    extra / autos.len() as f32
                };
        }
        return widths;
    }
    // Over-full: find the cap C with Σ max(floor, min(content, C)) =
    // remaining. The sum is monotone in C, so bisect. When the floors
    // alone exceed what remains, C = 0 and every column sits at its floor.
    let at = |cap: f32| -> f32 {
        autos
            .iter()
            .map(|&i| cols[i].floor.max(content(i).min(cap)))
            .sum()
    };
    let (mut lo, mut hi) = (0.0_f32, autos.iter().map(|&i| content(i)).fold(0.0, f32::max));
    if at(lo) < remaining {
        // 48 halvings take any realistic table width below 1e-9 px.
        for _ in 0..48 {
            let mid = (lo + hi) / 2.0;
            if at(mid) > remaining {
                hi = mid;
            } else {
                lo = mid;
            }
        }
    }
    let cap = lo;
    for &i in &autos {
        widths[i] = cols[i].floor.max(content(i).min(cap));
    }
    widths
}

/// Whether a horizontal margin is a negative length: the node reaches
/// past its parent's content box on that side.
fn has_negative_side_margin(style: &Style) -> bool {
    [style.margin.left, style.margin.right]
        .into_iter()
        .any(|m| matches!(m.expand(), ExpandedLengthPercentageAuto::Length(v) if v < 0.0))
}

fn length_to_lpa(l: Option<FwLength>) -> LengthPercentageAuto {
    match l {
        Some(FwLength::Px(v)) => LengthPercentageAuto::length(v),
        Some(FwLength::Percent(v)) => LengthPercentageAuto::percent(v / 100.0),
        // Viewport units: resolved upstream (see `length_to_lp`).
        Some(_) | None => LengthPercentageAuto::auto(),
    }
}

fn length_to_dim(l: FwLength) -> Dimension {
    match l {
        FwLength::Px(v) => Dimension::length(v),
        FwLength::Percent(v) => Dimension::percent(v / 100.0),
        FwLength::FitContent => Dimension::fit_content(),
        // `Full` and viewport units (resolved upstream, see `length_to_lp`).
        _ => Dimension::auto(),
    }
}

// --- Grid track translation -------------------------------------------------
//
// A framework `TrackSize` becomes one Taffy `TrackSizingFunction::Single`
// = `minmax(min, max)`. We split min/max so the CSS single-value
// semantics come out right:
//   - `Fr(v)`  → `minmax(auto, <v>fr)`  (a bare `<flex>` track floors at
//                auto so the column never shrinks below its content)
//   - keyword  → `minmax(keyword, keyword)`
//   - `Px(v)`  → fixed both sides
//   - `Minmax(lo, hi)` takes lo's min and hi's max (the one nested form).
//   - `FitContent(v)` → `fit-content(v)`: auto min, content max clamped
//                to `v` (Taffy's `FitContent` max function).

fn track_min(t: &FwTrackSize) -> MinTrackSizingFunction {
    match t {
        FwTrackSize::Auto => MinTrackSizingFunction::auto(),
        FwTrackSize::MinContent => MinTrackSizingFunction::min_content(),
        FwTrackSize::MaxContent => MinTrackSizingFunction::max_content(),
        // `fr` has no min form in CSS; a bare flex track floors at auto.
        FwTrackSize::Fr(_) => MinTrackSizingFunction::auto(),
        FwTrackSize::Px(v) => MinTrackSizingFunction::length(*v),
        FwTrackSize::Minmax(lo, _) => track_min(lo),
        FwTrackSize::FitContent(_) => MinTrackSizingFunction::auto(),
    }
}

fn track_max(t: &FwTrackSize) -> MaxTrackSizingFunction {
    match t {
        FwTrackSize::Auto => MaxTrackSizingFunction::auto(),
        FwTrackSize::MinContent => MaxTrackSizingFunction::min_content(),
        FwTrackSize::MaxContent => MaxTrackSizingFunction::max_content(),
        FwTrackSize::Fr(v) => MaxTrackSizingFunction::fr(*v),
        FwTrackSize::Px(v) => MaxTrackSizingFunction::length(*v),
        FwTrackSize::Minmax(_, hi) => track_max(hi),
        FwTrackSize::FitContent(v) => MaxTrackSizingFunction::fit_content_px(*v),
    }
}

fn track_sizing_function(t: &FwTrackSize) -> GridTemplateComponent<String> {
    GridTemplateComponent::Single(MinMax {
        min: track_min(t),
        max: track_max(t),
    })
}

/// Lower a framework [`GridPlacement`](FwGridPlacement) to Taffy's
/// per-axis start/end line pair. `None` (auto-flow) maps to
/// `Auto / Auto`; a single line places the leading edge there and
/// spans one track (Taffy's `Auto` end after an explicit start —
/// CSS `grid-row: 3`); a line pair maps both edges, with negative
/// indices counting from the container's end exactly as CSS does
/// (`from_line_index` handles the sign).
fn grid_placement_line(
    p: Option<runtime_shared::GridPlacement>,
) -> taffy::geometry::Line<taffy::style::GridPlacement> {
    use runtime_shared::GridPlacement as FwGp;
    use taffy::style::GridPlacement as Gp;
    match p {
        None => taffy::geometry::Line { start: Gp::Auto, end: Gp::Auto },
        Some(FwGp::Line(l)) => taffy::geometry::Line {
            start: Gp::from_line_index(l),
            end: Gp::Auto,
        },
        Some(FwGp::Lines(a, b)) => taffy::geometry::Line {
            start: Gp::from_line_index(a),
            end: Gp::from_line_index(b),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::Tokenized;

    /// Regression: `position: Sticky` laid out as `Relative` WITH its
    /// insets, so Taffy shifted every sticky box by its pin threshold — a
    /// frozen column `left: 44` behind a 44px selection column rested at
    /// x 88 on native (web: 44), and a table group's band bar ran 44px past
    /// the viewport. A sticky box rests in flow; its sides are thresholds
    /// the backend's sticky registry applies while scrolling. Switching
    /// back to `Relative` restores the offsets.
    #[test]
    fn regression_sticky_insets_are_pin_thresholds_not_layout_offsets() {
        let mut t = LayoutTree::new();
        let row = t.new_node();
        t.set_style(row, &StyleRules { flex_direction: Some(FwFlexDirection::Row), ..Default::default() });
        let first = t.new_node();
        t.set_intrinsic_size(first, 44.0, 20.0);
        t.add_child(row, first);
        let frozen = t.new_node();
        let sticky = StyleRules {
            position: Some(FwPosition::Sticky),
            left: Some(runtime_shared::Tokenized::Literal(FwLength::Px(44.0))),
            top: Some(runtime_shared::Tokenized::Literal(FwLength::Px(32.0))),
            width: Some(runtime_shared::Tokenized::Literal(FwLength::Px(100.0))),
            height: Some(runtime_shared::Tokenized::Literal(FwLength::Px(20.0))),
            ..Default::default()
        };
        t.set_style(frozen, &sticky);
        t.add_child(row, frozen);
        t.compute(row, 390.0, 100.0);
        let f = t.frame_of(frozen);
        assert_eq!((f.x, f.y), (44.0, 0.0), "a sticky box rests in flow");

        let relative = StyleRules { position: Some(FwPosition::Relative), ..sticky };
        t.set_style(frozen, &relative);
        t.compute(row, 390.0, 100.0);
        let f = t.frame_of(frozen);
        assert_eq!((f.x, f.y), (88.0, 32.0), "a relative box is offset by its insets");
    }


    /// #3860: `display: none` takes a node and its subtree out of layout,
    /// so a sibling closes the gap (and `gap` doesn't count it), every
    /// descendant gets a zero frame (nothing left to catch a hit), and
    /// showing it again restores the layout. Every native and GPU backend
    /// lays out through this tree, so this is their layout half; the
    /// hiding half (input, accessibility) is per toolkit.
    #[test]
    fn regression_display_none_removes_the_node_from_layout_3860() {
        let px = |v| Some(Tokenized::Literal(FwLength::Px(v)));
        let mut t = LayoutTree::new();
        let row = t.new_node();
        t.set_style(row, &StyleRules { flex_direction: Some(FwFlexDirection::Row), gap: px(10.0), ..Default::default() });
        let bar = t.new_node();
        let bar_style = StyleRules { width: px(50.0), height: px(20.0), ..Default::default() };
        t.set_style(bar, &bar_style);
        t.add_child(row, bar);
        let inner = t.new_node();
        t.set_style(inner, &StyleRules { width: px(30.0), height: px(30.0), ..Default::default() });
        t.add_child(bar, inner);
        let next = t.new_node();
        t.set_style(next, &StyleRules { width: px(40.0), height: px(20.0), ..Default::default() });
        t.add_child(row, next);

        t.compute(row, 390.0, 100.0);
        assert_eq!(t.frame_of(next).x, 60.0, "visible: after the bar and the gap");

        t.set_style(bar, &StyleRules { display: Some(FwDisplayKind::None), ..bar_style.clone() });
        t.compute(row, 390.0, 100.0);
        let (b, i, n) = (t.frame_of(bar), t.frame_of(inner), t.frame_of(next));
        assert_eq!((b.width, b.height), (0.0, 0.0), "the hidden node takes no space");
        assert_eq!((i.width, i.height), (0.0, 0.0), "nor does its subtree");
        assert_eq!(n.x, 0.0, "the sibling closes the gap, with no gap counted for the hidden node");

        t.set_style(bar, &bar_style);
        t.compute(row, 390.0, 100.0);
        assert_eq!(t.frame_of(next).x, 60.0, "shown again");
        assert_eq!(t.frame_of(inner).width, 30.0);
    }

    /// The content box is the frame less padding on each side, placed at
    /// the top-left inset.
    #[test]
    fn content_box_of_insets_the_frame_by_border_and_padding() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let px = |v| Some(Tokenized::Literal(FwLength::Px(v)));
        t.set_style(
            root,
            &StyleRules {
                width: px(200.0),
                height: px(100.0),
                padding_left: px(10.0),
                padding_right: px(6.0),
                padding_top: px(4.0),
                padding_bottom: px(2.0),
                ..Default::default()
            },
        );
        t.compute(root, 400.0, 400.0);
        let c = t.content_box_of(root);
        assert_eq!((c.x, c.y, c.width, c.height), (10.0, 4.0, 200.0 - 16.0, 100.0 - 6.0));
    }

    /// REGRESSION: a border took no layout space on native backends, so a
    /// bordered box came out smaller than on web (a 1px-bordered sidebar row
    /// was 31px tall natively, 33px on web) and its children sat under the
    /// border. Like CSS `border-box`, an auto-sized box grows by its border,
    /// a sized one keeps its size, and children start inside the border.
    #[test]
    fn regression_border_took_no_layout_space() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let hug = t.new_node();
        let child = t.new_node();
        let sized = t.new_node();
        t.add_child(root, hug);
        t.add_child(hug, child);
        t.add_child(root, sized);
        let px = |v| Some(Tokenized::Literal(FwLength::Px(v)));
        let w = |v| Some(Tokenized::Literal(v));
        t.set_style(root, &StyleRules { align_items: Some(FwAlignItems::FlexStart), ..Default::default() });
        let bordered = StyleRules {
            border_top_width: w(1.0),
            border_bottom_width: w(2.0),
            border_left_width: w(3.0),
            border_right_width: w(4.0),
            padding_top: px(5.0),
            ..Default::default()
        };
        t.set_author_style(hug, &bordered);
        t.set_style(child, &StyleRules { width: px(30.0), height: px(20.0), ..Default::default() });
        t.set_style(
            sized,
            &StyleRules { width: px(50.0), height: px(40.0), ..bordered.clone() },
        );
        t.compute(root, 400.0, 400.0);

        let h = t.frame_of(hug);
        assert_eq!((h.width, h.height), (30.0 + 7.0, 20.0 + 3.0 + 5.0), "auto box grows by its border");
        let c = t.frame_of(child);
        assert_eq!((c.x, c.y), (3.0, 1.0 + 5.0), "child starts inside border and padding");
        let s = t.frame_of(sized);
        assert_eq!((s.width, s.height), (50.0, 40.0), "a declared size includes the border");
        let cb = t.content_box_of(sized);
        assert_eq!((cb.x, cb.y, cb.width, cb.height), (3.0, 6.0, 43.0, 40.0 - 8.0));

        // Dropping the border from the author style gives the space back.
        t.set_author_style(hug, &StyleRules::default());
        t.compute(root, 400.0, 400.0);
        let h = t.frame_of(hug);
        assert_eq!((h.width, h.height), (30.0, 20.0), "a dropped border takes no space");
    }

    /// A border-width change is a layout change; a border-color change is not.
    #[test]
    fn border_width_restyle_reports_a_layout_change() {
        let mut t = LayoutTree::new();
        let node = t.new_node();
        t.set_style(node, &StyleRules::default());
        let wide = StyleRules { border_top_width: Some(Tokenized::Literal(2.0)), ..Default::default() };
        assert!(t.set_style(node, &wide), "a new border width moves the content");
    }

    /// REGRESSION: a paint-only restyle (a row's hover tint, a tone)
    /// dirtied the node's layout. `set_style` reported "no layout change"
    /// but still handed the style to Taffy, and Taffy marks a node — and
    /// its ancestors — dirty on every `set_style`, so each hover step in a
    /// virtualized table re-laid out the hovered row's cells (on macOS, every
    /// pointer move while scrolling). An unchanged layout style must leave
    /// the node clean; a changed one must still dirty it.
    #[test]
    fn regression_a_paint_only_restyle_dirties_the_layout() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let cell = t.new_node();
        t.add_child(root, cell);
        let rules = StyleRules {
            width: Some(Tokenized::Literal(FwLength::Px(80.0))),
            height: Some(Tokenized::Literal(FwLength::Px(40.0))),
            ..Default::default()
        };
        t.set_style(cell, &rules);
        t.compute(root, 400.0, 400.0);
        assert!(!t.is_dirty(cell) && !t.is_dirty(root), "clean after a layout pass");

        let tinted = StyleRules {
            background: Some(runtime_shared::Color("red".into()).into()),
            ..rules.clone()
        };
        assert!(!t.set_style(cell, &tinted), "a background is not layout");
        assert!(!t.is_dirty(cell), "a paint-only restyle leaves the node clean");
        assert!(!t.is_dirty(root), "and its ancestors");

        let wider = StyleRules { width: Some(Tokenized::Literal(FwLength::Px(120.0))), ..rules };
        assert!(t.set_style(cell, &wider));
        assert!(t.is_dirty(cell), "a layout change still dirties the node");
    }

    // -----------------------------------------------------------------
    // Viewport seeding — what `set_overflow_scroll` is FOR.
    //
    // Every backend that renders a scroll viewport (`scroll_view`, the
    // virtualizer, the virtual grid) registers a Taffy node for it and
    // must seed that node. These pin what happens when one does not, so
    // the next viewport a backend grows cannot skip the call unnoticed.
    // The two failure modes are opposite in symptom and identical in
    // cause, which is why they went unrecognised as the same bug.
    // -----------------------------------------------------------------

    /// A bounded 725pt column with a 60pt header and the viewport below.
    /// `measure` is what the viewport reports as its own content size;
    /// the iOS virtualizer installs one (total item extent), the grids
    /// and the macOS/Android virtualizers install none.
    fn viewport_in_bounded_column(measure: Option<MeasureFn>, seed: impl Fn(&mut LayoutTree, LayoutNode)) -> Frame {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let mut rs = StyleRules::default();
        rs.width = Some(runtime_shared::Length::Px(390.0).into());
        rs.height = Some(runtime_shared::Length::Px(725.0).into());
        t.set_style(root, &rs);
        let header = t.new_node();
        let mut hs = StyleRules::default();
        hs.height = Some(runtime_shared::Length::Px(60.0).into());
        t.set_style(header, &hs);
        let viewport = t.new_node();
        if let Some(m) = measure {
            t.set_measure_fn(viewport, m);
        }
        seed(&mut t, viewport);
        t.add_child(root, header);
        t.add_child(root, viewport);
        t.compute(root, 390.0, 725.0);
        t.frame_of(viewport)
    }

    fn reports_content(total: f32) -> MeasureFn {
        Rc::new(move |known: Size<Option<f32>>, _: Size<AvailableSpace>| Size {
            width: known.width.unwrap_or(390.0),
            height: total,
        })
    }

    /// Regression (iOS virtualizer, 1700b1a3): a viewport that reports
    /// its content extent through a measure_fn and is NOT seeded takes
    /// that extent as its automatic minimum, grows to it, and pushes the
    /// page past its scrollport. A 50-row list in a 725pt parent took a
    /// 2330pt frame. Seeded, the parent bounds it and it scrolls itself.
    #[test]
    fn regression_unseeded_viewport_with_measure_fn_overflows_its_parent() {
        let unseeded = viewport_in_bounded_column(Some(reports_content(2330.0)), |_, _| {});
        assert_eq!(unseeded.height, 2330.0, "grows to its content and overflows the 725pt parent");

        let seeded = viewport_in_bounded_column(Some(reports_content(2330.0)), |t, n| {
            t.set_overflow_scroll(n, false)
        });
        assert_eq!(seeded.height, 665.0, "725 minus the 60pt header: bounded by the parent");
    }

    /// The other failure mode, same cause: a viewport with NO measure_fn
    /// (the virtual grids; the macOS and Android virtualizers) and no
    /// seeding has no content to grow to and no flex to fill with, so it
    /// collapses to 0pt and is invisible unless the author sizes it by
    /// hand. Seeded, it fills the parent exactly as the measured one
    /// does — the seeding is what makes every viewport size the same
    /// way regardless of how it reports content.
    #[test]
    fn regression_unseeded_viewport_without_measure_fn_collapses_to_zero() {
        let unseeded = viewport_in_bounded_column(None, |_, _| {});
        assert_eq!(unseeded.height, 0.0, "nothing to grow to, nothing to fill with");

        let seeded = viewport_in_bounded_column(None, |t, n| t.set_overflow_scroll(n, false));
        assert_eq!(seeded.height, 665.0);
    }

    /// A two-axis viewport (the virtual grids) is seeded once per axis.
    /// The second call must not disturb the cross-axis stretch or the
    /// fill the first call established.
    #[test]
    fn two_axis_viewport_is_seeded_on_both_and_still_fills() {
        let f = viewport_in_bounded_column(None, |t, n| {
            t.set_overflow_scroll(n, false);
            t.set_overflow_scroll(n, true);
        });
        assert_eq!((f.width, f.height), (390.0, 665.0));
    }

    /// The measure_fn a native backend installs on a `virtual_grid` —
    /// literally the same [`grid_intrinsic_measure`] the backends call.
    fn grid_measure(
        metrics: runtime_shared::primitives::virtual_grid::GridMetrics,
        gutter: f32,
    ) -> MeasureFn {
        grid_intrinsic_measure(Rc::new(std::cell::RefCell::new(metrics)), gutter)
    }

    /// 30 columns × 120 = 3600 wide, 3 rows × 40 = 120 tall: the
    /// CrewForge shape — a few rows, far more columns than fit.
    fn wide_grid_metrics() -> runtime_shared::primitives::virtual_grid::GridMetrics {
        runtime_shared::primitives::virtual_grid::GridMetrics::build(30, 3, &|_| 120.0, &|_| 40.0)
    }

    /// Regression (CrewForge: "a grid cannot fit its content"). A
    /// seeded grid with no measure_fn could not size to its rows on
    /// native at all — `flex_grow: 0` collapsed it to 0 and the only way
    /// out was pinning a parent to `rows × row_height` (which a classic
    /// scrollbar then ate into on web). With the grid's intrinsic size
    /// reported, the author's `flex_grow: 0` + `flex_basis: auto` makes
    /// it exactly as tall as its rows (+ the scrollbar a classic-scroller
    /// backend reserves) inside a bounded column with siblings.
    #[test]
    fn regression_seeded_grid_fits_its_rows_with_flex_basis_auto() {
        let fit = |measure: Option<MeasureFn>| {
            viewport_in_bounded_column(measure, |t, n| {
                t.set_overflow_scroll(n, false);
                t.set_overflow_scroll(n, true);
                let mut s = StyleRules::default();
                s.flex_grow = Some(0.0f32.into());
                s.flex_basis = Some(runtime_shared::Length::Auto.into());
                t.set_style(n, &s);
            })
        };
        assert_eq!(fit(None).height, 0.0, "without a measure_fn there is nothing to fit");
        let overlay = fit(Some(grid_measure(wide_grid_metrics(), 0.0)));
        assert_eq!((overlay.width, overlay.height), (390.0, 120.0));
        let classic = fit(Some(grid_measure(wide_grid_metrics(), 15.0)));
        assert_eq!(classic.height, 135.0, "rows + the horizontal scrollbar, so nothing scrolls vertically");
    }

    /// A live gutter is read at measure time: a scrollbar style that
    /// changes under a mounted grid (AppKit's overlay ↔ legacy) re-measures
    /// to the new thickness once the node is dirtied.
    #[test]
    fn live_gutter_is_read_on_every_measure() {
        let gutter = Rc::new(std::cell::Cell::new(0.0f32));
        let m = grid_intrinsic_measure_live(Rc::new(std::cell::RefCell::new(wide_grid_metrics())), gutter.clone());
        let avail = Size { width: AvailableSpace::Definite(390.0), height: AvailableSpace::Definite(725.0) };
        let known = Size { width: Some(390.0), height: None };
        assert_eq!(m(known, avail).height, 120.0);
        gutter.set(17.0);
        assert_eq!(m(known, avail).height, 137.0);
    }

    /// The same fit recipe in a parent with no height of its own (the
    /// grid's parent sizes to ITS content): the grid takes its rows'
    /// height. Without the intrinsic size there was no content to take,
    /// and the grid collapsed to 0 — while web, whose `overflow: auto`
    /// box always reports its content, hugged.
    #[test]
    fn regression_fit_content_grid_in_an_auto_height_parent_hugs_instead_of_collapsing() {
        let run = |measure: Option<MeasureFn>| {
            let mut t = LayoutTree::new();
            let root = t.new_node();
            let mut rs = StyleRules::default();
            rs.width = Some(runtime_shared::Length::Px(390.0).into());
            rs.height = Some(runtime_shared::Length::Px(725.0).into());
            rs.align_items = Some(runtime_shared::AlignItems::FlexStart);
            t.set_style(root, &rs);
            // `mid` has no height: its height comes from its content.
            let mid = t.new_node();
            let mut ms = StyleRules::default();
            ms.width = Some(runtime_shared::Length::Px(390.0).into());
            t.set_style(mid, &ms);
            let grid = t.new_node();
            if let Some(m) = measure {
                t.set_measure_fn(grid, m);
            }
            t.set_overflow_scroll(grid, false);
            t.set_overflow_scroll(grid, true);
            let mut gs = StyleRules::default();
            gs.flex_grow = Some(0.0f32.into());
            gs.flex_basis = Some(runtime_shared::Length::Auto.into());
            t.set_style(grid, &gs);
            t.add_child(mid, grid);
            t.add_child(root, mid);
            t.compute(root, 390.0, 725.0);
            t.frame_of(grid)
        };
        assert_eq!(run(None).height, 0.0, "the collapse this fixes");
        assert_eq!(run(Some(grid_measure(wide_grid_metrics(), 0.0))).height, 120.0);
        assert_eq!(run(Some(grid_measure(wide_grid_metrics(), 15.0))).height, 135.0);
    }

    /// Reporting an intrinsic size does not change the seeded default:
    /// an unstyled grid still FILLS a bounded parent.
    #[test]
    fn measured_grid_still_fills_a_bounded_parent_by_default() {
        let f = viewport_in_bounded_column(Some(grid_measure(wide_grid_metrics(), 0.0)), |t, n| {
            t.set_overflow_scroll(n, false);
            t.set_overflow_scroll(n, true);
        });
        assert_eq!((f.width, f.height), (390.0, 665.0));
    }

    /// A grid whose rows outgrow the bounded parent still shrinks to it
    /// under `flex_basis: auto` (a scroll container's automatic minimum
    /// is 0), so it scrolls instead of overflowing the page. Its bottom
    /// edge lands on the parent's. (The un-floored 60pt header shrinks
    /// too, in proportion to its base size — the same flex-shrink
    /// distribution CSS gives the web grid's `flex-basis: auto` box,
    /// whose base size is likewise its full content height.)
    #[test]
    fn fit_content_grid_taller_than_its_parent_shrinks_and_scrolls() {
        let tall = runtime_shared::primitives::virtual_grid::GridMetrics::build(30, 100, &|_| 120.0, &|_| 40.0);
        let f = viewport_in_bounded_column(Some(grid_measure(tall, 0.0)), |t, n| {
            t.set_overflow_scroll(n, false);
            t.set_overflow_scroll(n, true);
            let mut s = StyleRules::default();
            s.flex_grow = Some(0.0f32.into());
            s.flex_basis = Some(runtime_shared::Length::Auto.into());
            t.set_style(n, &s);
        });
        assert!(f.height < 725.0, "shrunk below its 4000pt content: {}", f.height);
        assert_eq!(f.y + f.height, 725.0, "bounded by the parent, not overflowing it");
    }

    /// REGRESSION (#901, Android): a `flat_list` styled `height: 400` filled
    /// the screen (725dp). The fill seed is `flex_basis: 0` + `flex_grow: 1`,
    /// and in a flex column `flex_basis` shadows `height` for the base size,
    /// so the author's height was ignored on every native backend while the
    /// web (no seed) honoured it. A definite size on the scroll axis now
    /// replaces the seed; `max_height` and an author `flex_basis` still work
    /// as before, and removing the size brings the fill back.
    #[test]
    fn regression_a_sized_list_keeps_its_height_not_the_fill() {
        fn seeded_with(f: impl Fn(&mut StyleRules)) -> f32 {
            viewport_in_bounded_column(None, |t, n| {
                t.set_overflow_scroll(n, false);
                let mut s = StyleRules::default();
                f(&mut s);
                t.set_author_style(n, &s);
            })
            .height
        }
        let px = |v: f32| Some(runtime_shared::Length::Px(v).into());

        assert_eq!(seeded_with(|s| s.height = px(200.0)), 200.0, "a height is that height");
        assert_eq!(seeded_with(|s| s.max_height = px(200.0)), 200.0, "max_height bounds it");
        assert_eq!(
            seeded_with(|s| {
                s.flex_basis = px(200.0);
                s.flex_grow = Some(0.0f32.into());
            }),
            200.0,
            "flex_basis + flex_grow: 0 pins it"
        );
        assert_eq!(
            seeded_with(|s| {
                s.height = px(200.0);
                s.flex_grow = Some(1.0f32.into());
            }),
            665.0,
            "the author's own flex_grow is theirs: it grows from its 200 basis"
        );
        assert_eq!(seeded_with(|_| {}), 665.0, "unsized, it fills");
        assert_eq!(seeded_with(|s| s.width = px(200.0)), 665.0, "a cross-axis size leaves the fill");
    }

    /// The seed is derived from the merged style, so dropping the size on a
    /// restyle brings the fill back, whichever order the seed and the
    /// author's style arrive in.
    #[test]
    fn a_viewport_fills_again_when_its_size_goes_away() {
        let px = |v: f32| Some(runtime_shared::Length::Px(v).into());
        let sized = || {
            let mut s = StyleRules::default();
            s.height = px(300.0);
            s
        };
        // Styled before it is seeded, then restyled without the height.
        let h = viewport_in_bounded_column(None, |t, n| {
            t.set_author_style(n, &sized());
            t.set_overflow_scroll(n, false);
        })
        .height;
        assert_eq!(h, 300.0, "a size styled before the seed still wins");
        let h = viewport_in_bounded_column(None, |t, n| {
            t.set_overflow_scroll(n, false);
            t.set_author_style(n, &sized());
            t.set_author_style(n, &StyleRules::default());
        })
        .height;
        assert_eq!(h, 665.0, "the height went away: it fills again");
    }

    /// A horizontal list (the virtualizers' one-axis seed) gives way to an
    /// author `width`, its scroll axis, and keeps filling on a `height`.
    #[test]
    fn a_horizontal_list_gives_way_to_its_width_only() {
        fn row_list(f: impl Fn(&mut StyleRules)) -> Frame {
            let mut t = LayoutTree::new();
            let root = t.new_node();
            let mut rs = StyleRules::default();
            rs.flex_direction = Some(runtime_shared::FlexDirection::Row);
            rs.width = Some(runtime_shared::Length::Px(390.0).into());
            rs.height = Some(runtime_shared::Length::Px(100.0).into());
            t.set_style(root, &rs);
            let list = t.new_node();
            t.set_overflow_scroll(list, true);
            let mut s = StyleRules::default();
            f(&mut s);
            t.set_author_style(list, &s);
            t.add_child(root, list);
            t.compute(root, 390.0, 100.0);
            t.frame_of(list)
        }
        let px = |v: f32| Some(runtime_shared::Length::Px(v).into());
        assert_eq!(row_list(|s| s.width = px(150.0)).width, 150.0);
        assert_eq!(row_list(|s| s.height = px(50.0)).width, 390.0, "a cross-axis height leaves the fill");
        assert_eq!(row_list(|_| {}).width, 390.0);
    }

    /// REGRESSION (CrewForge, iOS): idea-ui-layout's `SplitView` docks an
    /// inspector under a phone's content in a content-sized dock (`max_height:
    /// 45%`) holding a scroller. The native seed's `flex_basis: 0` made the
    /// scroller count as 0 tall when the dock sized itself, so the dock
    /// collapsed and the content above took the whole height, pushing the
    /// pane's fields below the screen. On the web the scroller's basis is its
    /// content. An author `flex_basis: auto` over the seed matches the web:
    /// the dock is its content, up to its cap, and the scroller shrinks
    /// inside it.
    #[test]
    fn regression_a_scroller_in_a_content_sized_dock_is_content_tall_with_basis_auto() {
        fn dock_and_first(content: f32, basis: Option<runtime_shared::Length>) -> (f32, f32) {
            let px = |v: f32| Some(runtime_shared::Length::Px(v).into());
            let mut t = LayoutTree::new();
            let root = t.new_node();
            t.set_style(root, &StyleRules { width: px(402.0), height: px(800.0), ..Default::default() });
            let first = t.new_node();
            t.set_style(
                first,
                &StyleRules {
                    flex_grow: Some(1.0f32.into()),
                    flex_shrink: Some(1.0f32.into()),
                    flex_basis: px(0.0),
                    min_height: px(0.0),
                    ..Default::default()
                },
            );
            let tall = t.new_node();
            t.set_style(tall, &StyleRules { height: px(2000.0), flex_shrink: Some(0.0f32.into()), ..Default::default() });
            t.add_child(first, tall);
            let dock = t.new_node();
            t.set_style(
                dock,
                &StyleRules {
                    max_height: Some(runtime_shared::Length::Percent(45.0).into()),
                    flex_grow: Some(0.0f32.into()),
                    flex_shrink: Some(0.0f32.into()),
                    min_height: px(0.0),
                    ..Default::default()
                },
            );
            let scroller = t.new_node();
            t.set_overflow_scroll(scroller, false);
            t.set_style(
                scroller,
                &StyleRules {
                    flex_grow: Some(1.0f32.into()),
                    flex_shrink: Some(1.0f32.into()),
                    min_height: px(0.0),
                    flex_basis: basis.map(Into::into),
                    ..Default::default()
                },
            );
            let body = t.new_node();
            t.set_style(body, &StyleRules { height: px(content), flex_shrink: Some(0.0f32.into()), ..Default::default() });
            t.add_child(scroller, body);
            t.add_child(dock, scroller);
            t.add_child(root, first);
            t.add_child(root, dock);
            t.compute(root, 402.0, 800.0);
            (t.frame_of(dock).height, t.frame_of(first).height)
        }
        let auto = Some(runtime_shared::Length::Auto);
        assert_eq!(dock_and_first(600.0, auto), (360.0, 440.0), "capped at 45% of 800; the content gives way");
        assert_eq!(dock_and_first(100.0, auto), (100.0, 700.0), "a short pane is its content");
        assert!(dock_and_first(600.0, None).0 < 1.0, "the bare seed collapses the dock");
    }

    /// `auto` grid columns with cells that measure like real text
    /// reproduce `table-layout: auto`: a content-heavy column takes the
    /// space it needs and the others stay tight — and the table fills its
    /// width without overflowing — because the engine resets a grid
    /// item's `min-width: auto` (which Taffy floors at content size) to 0
    /// so wide columns can shrink and wrap. This is the exact behavior
    /// the SDK's native table relies on; it regressed when columns were
    /// split evenly (`1fr`) or overflowed (`auto` without the reset).
    #[test]
    fn grid_text_columns_match_table_layout_auto() {
        // single-line (max-content) width and longest-word (min-content)
        // width per cell. Returns extra height when forced narrower than
        // its single-line width (i.e. it wraps).
        fn text_measure(longest_word: f32, single_line: f32) -> MeasureFn {
            Rc::new(move |known: Size<Option<f32>>, avail: Size<AvailableSpace>| {
                let w = known.width.unwrap_or(match avail.width {
                    AvailableSpace::MinContent => longest_word,
                    AvailableSpace::MaxContent => single_line,
                    AvailableSpace::Definite(aw) => single_line.min(aw).max(longest_word),
                });
                let lines = (single_line / w.max(1.0)).ceil().max(1.0);
                Size { width: w, height: lines * 16.0 }
            })
        }
        use runtime_shared::TrackSize as TS;

        // Over-full: a long Description (single-line 900 ≫ remaining
        // width) must shrink to fill the remainder and wrap; the short
        // columns stay near their content.
        {
            let mut t = LayoutTree::new();
            let grid = t.new_node();
            let mut gr = StyleRules::default();
            gr.display = Some(runtime_shared::DisplayKind::Grid);
            gr.grid_template_columns = Some(vec![TS::Auto; 3]);
            t.set_style(grid, &gr);
            // (longest_word, single_line): Prop, Type, Description.
            let specs = [(60.0_f32, 60.0_f32), (200.0, 200.0), (90.0, 900.0)];
            let mut cells = Vec::new();
            for (mn, mx) in specs {
                let c = t.new_node(); // no explicit min-width → engine resets to 0
                t.set_measure_fn(c, text_measure(mn, mx));
                t.add_child(grid, c);
                cells.push(c);
            }
            t.compute(grid, 1000.0, 400.0);
            let w: Vec<f32> = cells.iter().map(|c| t.frame_of(*c).width).collect();
            // Over-full water-fill: max-content=[60,200,900], W=1000.
            // Prop (60) and Type (200) are below their fair share so they
            // keep their content; Description is capped at the remainder
            // 1000−60−200 = 740 and wraps. (Same result a browser gives a
            // one-wide-column table.) Short columns never collapse.
            assert!((w[0] - 60.0).abs() < 1.5, "Prop = its content (60): {}", w[0]);
            assert!((w[1] - 200.0).abs() < 1.5, "Type = its content (200): {}", w[1]);
            assert!((w[2] - 740.0).abs() < 1.5, "Description gets the remainder (740): {}", w[2]);
            assert!(t.frame_of(cells[2]).height > 16.5, "Description wrapped to >1 line");
        }

        // Real build order: `view` inserts children BEFORE attaching the
        // parent's style, so cells are add_child'd while the grid is still
        // the default Flex. The grid-item min-width reset must still apply
        // (via set_style catching existing children) or wide columns
        // overflow. This is the exact order the bug reproduced at.
        {
            let mut t = LayoutTree::new();
            let grid = t.new_node();
            let specs = [(60.0_f32, 60.0_f32), (200.0, 200.0), (90.0, 900.0)];
            let mut cells = Vec::new();
            for (mn, mx) in specs {
                let c = t.new_node();
                t.set_measure_fn(c, text_measure(mn, mx));
                t.add_child(grid, c); // grid still Flex here — like `view`
                cells.push(c);
            }
            // Style the grid AFTER its children are inserted.
            let mut gr = StyleRules::default();
            gr.display = Some(runtime_shared::DisplayKind::Grid);
            gr.grid_template_columns = Some(vec![TS::Auto; 3]);
            t.set_style(grid, &gr);
            t.compute(grid, 1000.0, 400.0);
            let w: Vec<f32> = cells.iter().map(|c| t.frame_of(*c).width).collect();
            let total: f32 = w.iter().sum();
            assert!(
                (total - 1000.0).abs() < 1.0,
                "children-before-style order must still fill+wrap, not overflow: {w:?} total {total}",
            );
            assert!(w[2] > w[0] + 300.0, "Description still takes the most room: {w:?}");
        }

        // NESTED like the real SDK: outer passthrough view → inner grid →
        // cells. The flex parent must not let the grid size its tracks at
        // max-content and overflow; the inner grid still fills the outer
        // width and wraps the wide column.
        {
            let mut t = LayoutTree::new();
            let outer = t.new_node(); // passthrough flex view (the SDK's outer)
            let grid = t.new_node();
            let specs = [(60.0_f32, 60.0_f32), (200.0, 200.0), (90.0, 900.0)];
            let mut cells = Vec::new();
            for (mn, mx) in specs {
                let c = t.new_node();
                t.set_measure_fn(c, text_measure(mn, mx));
                t.add_child(grid, c);
                cells.push(c);
            }
            let mut gr = StyleRules::default();
            gr.display = Some(runtime_shared::DisplayKind::Grid);
            gr.grid_template_columns = Some(vec![TS::Auto; 3]);
            t.set_style(grid, &gr);
            t.add_child(outer, grid);
            t.compute(outer, 1000.0, 400.0);
            let gw = t.frame_of(grid).width;
            let w: Vec<f32> = cells.iter().map(|c| t.frame_of(*c).width).collect();
            let total: f32 = w.iter().sum();
            assert!(
                (total - 1000.0).abs() < 1.5,
                "nested grid must fill+wrap, not overflow: grid={gw} cols={w:?} total {total}",
            );
            assert!(w[2] > w[0] + 300.0, "nested: Description takes the most room: {w:?}");
        }

        // REAL idea-ui nesting: grid → cell VIEW (flex column + horizontal
        // padding, min-width reset by the engine) → text grandchild (the
        // node that actually measures/wraps). The cell must propagate the
        // text's small min-content so the column shrinks and the text
        // wraps — not clip.
        {
            let mut t = LayoutTree::new();
            let grid = t.new_node();
            let mut gr = StyleRules::default();
            gr.display = Some(runtime_shared::DisplayKind::Grid);
            gr.grid_template_columns = Some(vec![TS::Auto; 3]);
            // build cells (view + padding) with a text grandchild each
            let specs = [(60.0_f32, 60.0_f32), (200.0, 200.0), (90.0, 900.0)];
            let mut texts = Vec::new();
            let mut cells = Vec::new();
            for (mn, mx) in specs {
                let cell = t.new_node();
                let mut cr = StyleRules::default();
                cr.padding_left = Some(px(16.0));
                cr.padding_right = Some(px(16.0));
                t.set_style(cell, &cr);
                let text = t.new_node();
                t.set_measure_fn(text, text_measure(mn, mx));
                t.add_child(cell, text);
                t.add_child(grid, cell);
                texts.push(text);
                cells.push(cell);
            }
            t.set_style(grid, &gr); // display lands AFTER children (real order)
            t.compute(grid, 1000.0, 400.0);
            let cw: Vec<f32> = cells.iter().map(|c| t.frame_of(*c).width).collect();
            let total: f32 = cw.iter().sum();
            assert!(
                (total - 1000.0).abs() < 1.5,
                "cell-view nesting must fill+wrap, not overflow: cells={cw:?} total {total}",
            );
            assert!(cw[2] > cw[0] + 300.0, "Description cell takes the most room: {cw:?}");
            assert!(
                t.frame_of(texts[2]).height > 16.5,
                "Description text wrapped to >1 line (height {})",
                t.frame_of(texts[2]).height,
            );
        }

        // Water-fill with TWO wide columns: the short column keeps its
        // content; the two wide columns share the remaining width equally
        // (neither collapses below the other). max-content=[60,400,500],
        // W=800 → Prop keeps 60; the 400/500 columns can't fit their fair
        // share so both cap at (800−60)/2 = 370.
        {
            let mut t = LayoutTree::new();
            let grid = t.new_node();
            let mut gr = StyleRules::default();
            gr.display = Some(runtime_shared::DisplayKind::Grid);
            gr.grid_template_columns = Some(vec![TS::Auto; 3]);
            t.set_style(grid, &gr);
            let specs = [(60.0_f32, 60.0_f32), (120.0, 400.0), (140.0, 500.0)];
            let mut cells = Vec::new();
            for (mn, mx) in specs {
                let c = t.new_node();
                t.set_measure_fn(c, text_measure(mn, mx));
                t.add_child(grid, c);
                cells.push(c);
            }
            t.compute(grid, 800.0, 400.0);
            let w: Vec<f32> = cells.iter().map(|c| t.frame_of(*c).width).collect();
            assert!((w[0] - 60.0).abs() < 1.5, "short column keeps content (60): {}", w[0]);
            assert!((w[1] - 370.0).abs() < 1.5, "wide column 1 capped at 370: {}", w[1]);
            assert!((w[2] - 370.0).abs() < 1.5, "wide column 2 capped at 370: {}", w[2]);
        }

        // PROOF for the two-pass fix: per-column `fr` weights proportional
        // to each column's max-content give content-PROPORTIONAL columns
        // (Description dominant), unlike equal `auto`/`1fr`. min-width:0
        // lets the wide column wrap.
        {
            let mut t = LayoutTree::new();
            let grid = t.new_node();
            let specs = [(60.0_f32, 60.0_f32), (200.0, 200.0), (90.0, 900.0)];
            let mut cells = Vec::new();
            for (mn, mx) in specs {
                let c = t.new_node();
                t.set_measure_fn(c, text_measure(mn, mx));
                t.add_child(grid, c);
                cells.push(c);
            }
            let mut gr = StyleRules::default();
            gr.display = Some(runtime_shared::DisplayKind::Grid);
            // fr weights proportional to max-content: 60 / 200 / 900.
            gr.grid_template_columns = Some(vec![TS::Fr(60.0), TS::Fr(200.0), TS::Fr(900.0)]);
            t.set_style(grid, &gr);
            t.compute(grid, 1000.0, 400.0);
            let w: Vec<f32> = cells.iter().map(|c| t.frame_of(*c).width).collect();
            println!("[proportional-fr] columns={w:?} total {}", w.iter().sum::<f32>());
            assert!((w.iter().sum::<f32>() - 1000.0).abs() < 1.0, "fills: {w:?}");
            assert!(w[2] > w[1] * 2.0, "Description ≫ Type via proportional fr: {w:?}");
        }

        // Under-full: all columns short (total content < width). They fill
        // the table without any single column ballooning past the others
        // absurdly — the content-heavy one is still widest.
        {
            let mut t = LayoutTree::new();
            let grid = t.new_node();
            let mut gr = StyleRules::default();
            gr.display = Some(runtime_shared::DisplayKind::Grid);
            gr.grid_template_columns = Some(vec![TS::Auto; 3]);
            t.set_style(grid, &gr);
            let specs = [(60.0_f32, 60.0_f32), (120.0, 120.0), (140.0, 140.0)];
            let mut cells = Vec::new();
            for (mn, mx) in specs {
                let c = t.new_node();
                t.set_measure_fn(c, text_measure(mn, mx));
                t.add_child(grid, c);
                cells.push(c);
            }
            t.compute(grid, 1000.0, 400.0);
            let w: Vec<f32> = cells.iter().map(|c| t.frame_of(*c).width).collect();
            // EXACT CSS `table-layout: auto` (fits case): Min=Max=[60,120,140]
            // (no wrap), Σmax=320 ≤ W=1000, so the leftover (680) is split in
            // proportion to max-content: width = max + 680·max/320 →
            // [187.5, 375, 437.5]. Columns rank by content; never split evenly.
            assert!((w[0] - 187.5).abs() < 1.5, "Prop = 60 + share: {}", w[0]);
            assert!((w[1] - 375.0).abs() < 1.5, "Type = 120 + share: {}", w[1]);
            assert!((w[2] - 437.5).abs() < 1.5, "Description = 140 + share: {}", w[2]);
        }
    }

    /// Regression for the macOS toast bug: a column of `presence`-wrapped
    /// cards must STACK, which requires each presence placeholder to be
    /// IN-FLOW (size to its child), not `position: absolute; inset: 0`.
    ///
    /// Presence placeholders are `new_contents_node`s (no box at all —
    /// see `PresenceOps::create_presence_placeholder` and
    /// `runtime-vocabulary/tests/presence_layout.rs`); this test still pins
    /// the underlying flex shapes that made the absolute-fill wrapper wrong,
    /// plus the `is_absolute` getter. With in-flow wrappers the two
    /// cards lay out one below the other and the stack's height is their sum;
    /// with absolute inset:0 wrappers (the buggy placeholder shape) both
    /// collapse onto y=0 and overlap — exactly the "toasts don't stack, no
    /// bottom gap" symptom.
    #[test]
    fn presence_wrappers_stack_in_flow_but_overlap_when_absolute() {
        use runtime_shared::FlexDirection;

        // (column container, two wrappers, two 50×30 leaf cards), built with
        // `wrapper_style` applied to each wrapper.
        fn build(wrapper_style: StyleRules) -> (LayoutTree, LayoutNode, [LayoutNode; 2]) {
            let mut t = LayoutTree::new();
            let stack = t.new_node();
            let mut sr = StyleRules::default();
            sr.flex_direction = Some(FlexDirection::Column);
            t.set_style(stack, &sr);

            let mut wrappers = Vec::new();
            for _ in 0..2 {
                let w = t.new_node();
                t.set_style(w, &wrapper_style);
                let card = t.new_node();
                let mut cr = StyleRules::default();
                cr.width = Some(px(50.0));
                cr.height = Some(px(30.0));
                t.set_style(card, &cr);
                t.add_child(w, card);
                t.add_child(stack, w);
                wrappers.push(w);
            }
            (t, stack, [wrappers[0], wrappers[1]])
        }

        // In-flow wrappers (the fixed placeholder): each sizes to its card and
        // the second stacks below the first.
        {
            let (mut t, stack, [w0, w1]) = build(StyleRules::default());
            assert!(!t.is_absolute(w0), "default wrapper is in-flow");
            t.compute(stack, 400.0, 400.0);
            let f0 = t.frame_of(w0);
            let f1 = t.frame_of(w1);
            assert_eq!(f0.height, 30.0, "wrapper sizes to its card");
            assert!((f0.y - 0.0).abs() < 0.5, "first card at the top: y0={}", f0.y);
            assert!(
                (f1.y - 30.0).abs() < 0.5,
                "second card stacks one card-height below the first: y1={} (expected ~30)",
                f1.y
            );
        }

        // Absolute inset:0 wrappers (the OLD, buggy placeholder): both fill the
        // stack and pin to the same origin, so the cards overlap — they don't
        // stack (the reported macOS toast symptom).
        {
            let mut abs = StyleRules::default();
            abs.position = Some(runtime_shared::Position::Absolute);
            abs.top = Some(px(0.0));
            abs.left = Some(px(0.0));
            abs.right = Some(px(0.0));
            abs.bottom = Some(px(0.0));
            let (mut t, stack, [w0, w1]) = build(abs);
            assert!(t.is_absolute(w0), "absolute wrapper reports out-of-flow");
            t.compute(stack, 400.0, 400.0);
            let f0 = t.frame_of(w0);
            let f1 = t.frame_of(w1);
            assert_eq!(f0.y, f1.y, "absolute wrappers pin to the same y");
            assert_eq!(f0.y, 0.0, "both at inset:0 origin — they overlap, no stacking");
        }
    }

    /// `Length::FitContent` on a stretching column's child: hugs its content,
    /// isn't stretched, keeps to the start, and the parent's `align_items` still
    /// places it. Taffy's own keyword, so every native backend agrees with the
    /// CSS `fit-content` the web prints.
    #[test]
    fn fit_content_hugs_in_a_stretching_parent_and_follows_its_alignment() {
        use runtime_shared::AlignItems as Fw;
        for (align, x) in [(None, 0.0), (Some(Fw::FlexStart), 0.0), (Some(Fw::FlexEnd), 340.0), (Some(Fw::Center), 170.0)] {
            let mut t = LayoutTree::new();
            let column = t.new_node();
            t.set_style(column, &StyleRules { align_items: align, ..Default::default() });
            let child = t.new_node();
            t.set_style(
                child,
                &StyleRules {
                    width: Some(Tokenized::Literal(FwLength::FitContent)),
                    height: Some(Tokenized::Literal(FwLength::FitContent)),
                    ..Default::default()
                },
            );
            let content = t.new_node();
            t.set_style(content, &StyleRules { width: Some(px(60.0)), height: Some(px(20.0)), ..Default::default() });
            t.add_child(child, content);
            t.add_child(column, child);
            t.compute(column, 400.0, 400.0);
            let f = t.frame_of(child);
            assert_eq!((f.width, f.height), (60.0, 20.0), "hugs at {align:?}");
            assert_eq!(f.x, x, "the parent places it at {align:?}");
        }
    }

    /// A fit-content row holding long text stays inside its parent and leaves the
    /// text room to wrap. Taffy sums a flex container's item bases, so the cap comes
    /// from the default `max-width: 100%`, the same cap an auto-width box has.
    #[test]
    fn regression_fit_content_row_overflowed_its_parent() {
        let mut t = LayoutTree::new();
        let column = t.new_node();
        let row = t.new_node();
        t.set_style(
            row,
            &StyleRules {
                flex_direction: Some(runtime_shared::FlexDirection::Row),
                width: Some(Tokenized::Literal(FwLength::FitContent)),
                ..Default::default()
            },
        );
        let text = t.new_node();
        let measure: MeasureFn = std::rc::Rc::new(|known: Size<Option<f32>>, available: Size<AvailableSpace>| {
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(w) => w.min(1000.0),
                AvailableSpace::MinContent => 40.0,
                AvailableSpace::MaxContent => 1000.0,
            });
            Size { width, height: 20.0 }
        });
        t.set_measure_fn(text, measure);
        t.add_child(row, text);
        t.add_child(column, row);
        t.compute(column, 400.0, 400.0);
        assert_eq!(t.frame_of(row).width, 400.0, "the row stays inside its parent");
        assert_eq!(t.frame_of(text).width, 400.0, "and the text wraps at it");
    }

    /// Fit-content caps at the available width, where `max-content` overflows.
    #[test]
    fn fit_content_caps_at_the_available_width() {
        let mut t = LayoutTree::new();
        let column = t.new_node();
        let child = t.new_node();
        t.set_style(child, &StyleRules { width: Some(Tokenized::Literal(FwLength::FitContent)), ..Default::default() });
        let measure: MeasureFn = std::rc::Rc::new(|known: Size<Option<f32>>, available: Size<AvailableSpace>| {
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(w) => w.min(1000.0),
                _ => 1000.0,
            });
            Size { width, height: 20.0 }
        });
        t.set_measure_fn(child, measure);
        t.add_child(column, child);
        t.compute(column, 400.0, 400.0);
        assert_eq!(t.frame_of(child).width, 400.0);
    }

    fn px(v: f32) -> Tokenized<FwLength> {
        Tokenized::Literal(FwLength::Px(v))
    }
    fn autol() -> Tokenized<FwLength> {
        Tokenized::Literal(FwLength::Auto)
    }
    fn f32t(v: f32) -> Tokenized<f32> {
        Tokenized::Literal(v)
    }

    /// An explicitly-sized box must not shrink below its declared size.
    ///
    /// Taffy leaves `min_size: Auto`, which for a flex item resolves to the
    /// CONTENT-based automatic minimum — so a 38x38 box holding a 19px icon
    /// shrank to 19 whenever its row was over-constrained, while the browser
    /// held it at 38. Found by the cross-platform parity sweep on the docs
    /// app's Overview screen: the Principles cards' icon boxes measured 20x38
    /// on native against web's 38x38 (`frame.width web=38 linux=20`), which
    /// reads as a squished rectangle instead of a rounded square.
    ///
    /// Neither engine is wrong — both default `flex-shrink: 1` / `min-width:
    /// auto` and differ only in resolving the automatic minimum — so the
    /// framework pins its own default: a declared width is a floor.
    #[test]
    fn regression_explicitly_sized_box_does_not_shrink_below_its_size() {
        // The shape that reproduced it: a 468px row holding a fixed 38x38 box
        // and a grow+shrink text column whose content is far wider than the
        // row, so the flex algorithm has a deficit to distribute.
        let mut t = LayoutTree::new();
        let row = t.new_node();
        let mut rr = StyleRules::default();
        rr.flex_direction = Some(runtime_shared::FlexDirection::Row);
        rr.width = Some(px(468.0));
        t.set_style(row, &rr);

        let boxn = t.new_node();
        let mut br = StyleRules::default();
        br.width = Some(px(38.0));
        br.height = Some(px(38.0));
        t.set_style(boxn, &br);
        let icon = t.new_node();
        t.set_style(icon, &StyleRules::default());
        t.set_intrinsic_size(icon, 19.0, 19.0);
        t.add_child(boxn, icon);

        let col = t.new_node();
        let mut cr = StyleRules::default();
        cr.flex_grow = Some(Tokenized::Literal(1.0));
        cr.flex_shrink = Some(Tokenized::Literal(1.0));
        cr.min_width = Some(px(0.0));
        t.set_style(col, &cr);
        let text = t.new_node();
        t.set_style(text, &StyleRules::default());
        t.set_intrinsic_size(text, 900.0, 40.0);
        t.add_child(col, text);

        t.add_child(row, boxn);
        t.add_child(row, col);
        t.compute(row, 468.0, 800.0);

        let f = t.frame_of(boxn);
        assert_eq!(
            (f.width, f.height),
            (38.0, 38.0),
            "a box declared 38x38 must stay 38x38 — it shrank to its content \
             floor, which is what made the docs app's icon boxes render as \
             squished rectangles on native while web drew squares",
        );
    }

    /// …but an author who ASKS for shrinking still gets it, and a grid item's
    /// tracks can still collapse. The floor is a default, not a lock.
    #[test]
    fn an_explicit_min_width_or_flex_shrink_still_overrides_the_floor() {
        let build = |apply: &dyn Fn(&mut StyleRules)| -> f32 {
            let mut t = LayoutTree::new();
            let row = t.new_node();
            let mut rr = StyleRules::default();
            rr.flex_direction = Some(runtime_shared::FlexDirection::Row);
            rr.width = Some(px(100.0));
            t.set_style(row, &rr);
            let boxn = t.new_node();
            let mut br = StyleRules::default();
            br.width = Some(px(80.0));
            apply(&mut br);
            t.set_style(boxn, &br);
            let other = t.new_node();
            let mut or = StyleRules::default();
            or.width = Some(px(80.0));
            or.flex_shrink = Some(Tokenized::Literal(0.0));
            t.set_style(other, &or);
            t.add_child(row, boxn);
            t.add_child(row, other);
            t.compute(row, 100.0, 100.0);
            t.frame_of(boxn).width
        };
        // Default: holds its declared width.
        assert_eq!(build(&|_| {}), 80.0);
        // Explicit min_width lets it shrink to that floor instead.
        let shrunk = build(&|r| r.min_width = Some(px(10.0)));
        assert!(shrunk < 80.0, "an explicit min_width must win over the default floor (got {shrunk})");
    }

    /// `set_style` returns whether the change moved LAYOUT geometry. Paint-only
    /// restyles (color/background/border) must return `false` so a backend can
    /// skip a needless layout pass (the macOS scroll-jitter fix); a real
    /// geometry change (width) must return `true`.
    #[test]
    fn set_style_reports_only_geometry_changes() {
        use runtime_shared::Color;
        let mut t = LayoutTree::new();
        let node = t.new_node();

        let mut base = StyleRules::default();
        base.width = Some(px(100.0));
        base.background = Some(Tokenized::Literal(Color("#ffffff".into())));
        // First application establishes the style — geometry went from the
        // default to a definite 100px width, so it counts as a change.
        assert!(t.set_style(node, &base), "first apply sets geometry");

        // Re-applying the identical style is a no-op.
        assert!(!t.set_style(node, &base), "identical restyle is not a layout change");

        // A paint-only change (background + border color) must NOT report a
        // layout change — this is exactly the `:hover` scroll-jitter case.
        let mut painted = base.clone();
        painted.background = Some(Tokenized::Literal(Color("#000000".into())));
        painted.border_top_color = Some(Tokenized::Literal(Color("#cccccc".into())));
        assert!(
            !t.set_style(node, &painted),
            "color/background/border are not in the Taffy style → no layout change",
        );

        // A width change IS a layout change.
        let mut wider = painted.clone();
        wider.width = Some(px(200.0));
        assert!(t.set_style(node, &wider), "width change is a layout change");
    }

    /// Regression: a `Display::Grid` container aligns its columns across
    /// every row — column `i` has one x and one width no matter how the
    /// cells in that column differ row to row.
    ///
    /// This is the layout-engine guarantee the `table` SDK relies on for
    /// cross-platform parity. Laying each row out as an independent flex
    /// container lets a wide cell in row 0 widen only row 0's copy of that
    /// column, so columns drift between rows. The first half of this test
    /// reproduces that drift with two flex rows; the second half shows the grid fixes it with the SAME cell
    /// content. Cell widths are seeded as intrinsic sizes so the tracks
    /// have something to size to (a real cell's text measures similarly).
    #[test]
    fn grid_aligns_columns_across_rows_unlike_independent_flex_rows() {
        // Per-row, per-column intrinsic cell widths. Row 0's column 1 is
        // wide enough (220) to exceed its equal share of a 300px row
        // (100), so under independent flex rows it steals width from its
        // siblings and that column's x lands differently than in row 1
        // (where every cell fits the equal share) — the drift bug.
        let widths = [[20.0_f32, 220.0, 20.0], [80.0, 10.0, 50.0]];

        // --- Old behavior: two independent flex rows ---------------------
        // Each row is its own flex container; a cell claims equal share
        // (grow:1 / basis:0). The two rows therefore disagree on every
        // column's x — this is the bug.
        let flex_col1_x = {
            let mut t = LayoutTree::new();
            let root = t.new_node();
            let mut col1_cells = Vec::new();
            for row_widths in widths.iter() {
                let row = t.new_node();
                let mut rr = StyleRules::default();
                rr.flex_direction = Some(FwFlexDirection::Row);
                t.set_style(row, &rr);
                t.add_child(root, row);
                for (c, w) in row_widths.iter().enumerate() {
                    let cell = t.new_node();
                    let mut cr = StyleRules::default();
                    cr.flex_grow = Some(f32t(1.0));
                    cr.flex_basis = Some(px(0.0));
                    t.set_style(cell, &cr);
                    t.set_intrinsic_size(cell, *w, 10.0);
                    t.add_child(row, cell);
                    if c == 1 {
                        col1_cells.push(cell);
                    }
                }
            }
            t.compute(root, 300.0, 0.0);
            [t.frame_of(col1_cells[0]).x, t.frame_of(col1_cells[1]).x]
        };
        assert!(
            (flex_col1_x[0] - flex_col1_x[1]).abs() > 1.0,
            "independent flex rows MUST drift: row0 col1 x={} vs row1 col1 x={}",
            flex_col1_x[0],
            flex_col1_x[1],
        );

        // --- New behavior: one grid, columns shared across rows ----------
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let grid = t.new_node();
        let mut gr = StyleRules::default();
        gr.display = Some(runtime_shared::DisplayKind::Grid);
        // Predictable max-content tracks for the assertion: each column
        // sizes to its widest cell across both rows.
        gr.grid_template_columns = Some(vec![
            runtime_shared::TrackSize::MaxContent,
            runtime_shared::TrackSize::MaxContent,
            runtime_shared::TrackSize::MaxContent,
        ]);
        t.set_style(grid, &gr);
        t.add_child(root, grid);

        // Six cells, row-major auto-flow → row0 = cells 0..3, row1 = 3..6.
        let mut cells = Vec::new();
        for row_widths in widths.iter() {
            for w in row_widths.iter() {
                let cell = t.new_node();
                t.set_intrinsic_size(cell, *w, 10.0);
                t.add_child(grid, cell);
                cells.push(cell);
            }
        }
        t.compute(root, 300.0, 0.0);

        for col in 0..3 {
            let top = t.frame_of(cells[col]); // row 0
            let bot = t.frame_of(cells[col + 3]); // row 1
            assert!(
                (top.x - bot.x).abs() < 0.5,
                "grid column {col} must share one x across rows: {} vs {}",
                top.x,
                bot.x,
            );
            assert!(
                (top.width - bot.width).abs() < 0.5,
                "grid column {col} must share one width across rows: {} vs {}",
                top.width,
                bot.width,
            );
        }
        // And each column sized to its widest cell (max-content).
        let col0 = t.frame_of(cells[0]).width;
        let col1 = t.frame_of(cells[1]).width;
        assert!(col0 >= 80.0 - 0.5, "column 0 sizes to its widest cell (80): {col0}");
        assert!(col1 >= 220.0 - 0.5, "column 1 sizes to its widest cell (220): {col1}");
    }

    /// `auto` grid columns (the `table` SDK's recipe) fill the container
    /// width because a grid defaults to `justify-content: stretch`: a
    /// `width: 100%` HTML table fills, and the native grid must match.
    /// With equally narrow content the columns share the container evenly
    /// rather than hugging content and leaving a gap. Guards the
    /// grid-stretch default — without it, `auto` tracks hug content under
    /// the framework's `flex-start` seed and this fails.
    #[test]
    fn grid_fit_content_track_hugs_short_content_and_caps_long_content() {
        // `[fit-content(100px), 1fr]` in a 400px grid: the first column
        // takes its content's width up to 100 and the `fr` column the
        // rest. Not an all-`Auto` grid, so the table pass stays out.
        let lay = |content: f32| {
            let mut t = LayoutTree::new();
            let root = t.new_node();
            let grid = t.new_node();
            let mut gr = StyleRules::default();
            gr.display = Some(runtime_shared::DisplayKind::Grid);
            gr.grid_template_columns = Some(vec![
                runtime_shared::TrackSize::FitContent(100.0),
                runtime_shared::TrackSize::Fr(1.0),
            ]);
            t.set_style(grid, &gr);
            t.add_child(root, grid);
            let first = t.new_node();
            t.set_measure_fn(
                first,
                Rc::new(move |known: Size<Option<f32>>, avail: Size<AvailableSpace>| Size {
                    width: known.width.unwrap_or(match avail.width {
                        AvailableSpace::Definite(w) => content.min(w),
                        _ => content,
                    }),
                    height: 10.0,
                }),
            );
            t.add_child(grid, first);
            let second = t.new_node();
            t.set_intrinsic_size(second, 10.0, 10.0);
            t.add_child(grid, second);
            t.compute(root, 400.0, 0.0);
            assert!(!t.table_grids.contains_key(&grid.0), "a fit-content grid is not a table grid");
            (t.frame_of(first).width, t.frame_of(second).width)
        };
        let (a, b) = lay(40.0);
        assert!((a - 40.0).abs() < 0.5, "short content hugs: {a}");
        assert!((b - 360.0).abs() < 0.5, "the fr column takes the rest: {b}");
        let (a, b) = lay(300.0);
        assert!((a - 100.0).abs() < 0.5, "long content is capped at 100: {a}");
        assert!((b - 300.0).abs() < 0.5, "the fr column takes the rest: {b}");
    }

    #[test]
    fn grid_auto_tracks_fill_container_width() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let grid = t.new_node();
        let mut gr = StyleRules::default();
        gr.display = Some(runtime_shared::DisplayKind::Grid);
        gr.grid_template_columns = Some(vec![runtime_shared::TrackSize::Auto; 3]);
        t.set_style(grid, &gr);
        t.add_child(root, grid);
        // Three equally narrow cells (10px each) — total content 30 ≪ 300.
        let mut cells = Vec::new();
        for _ in 0..3 {
            let cell = t.new_node();
            t.set_intrinsic_size(cell, 10.0, 10.0);
            t.add_child(grid, cell);
            cells.push(cell);
        }
        t.compute(root, 300.0, 0.0);
        let total: f32 = cells.iter().map(|c| t.frame_of(*c).width).sum();
        assert!(
            total >= 300.0 - 1.0,
            "auto columns must stretch to fill the 300px container, got {total}",
        );
        // Equal content → equal share (~100 each).
        for c in &cells {
            let w = t.frame_of(*c).width;
            assert!(
                (w - 100.0).abs() < 1.0,
                "equal-content auto columns share the width evenly (~100), got {w}",
            );
        }
    }

    /// A table grid under a DIFFERENT root must survive a `compute` of
    /// this one.
    ///
    /// A host can have several Taffy roots — iOS makes one per screen
    /// mounted into a `UIViewController`, portals are orphan roots — and
    /// drives them with one `compute` per root. The table-grid pass
    /// measures each cell by laying it out as its OWN root, which
    /// overwrites the cell's location with (0, 0), and only the final
    /// re-layout of the computed root restores it. While that pass ran
    /// over every registered grid, computing root A left root B's cells
    /// stacked at the grid origin: correct sizes, no positions, and only
    /// whichever root ran last looked right.
    ///
    /// The user-visible shape was a table that rendered on first paint
    /// and collapsed into one overlapping pile after navigating between
    /// Unparenting a node makes it a ROOT, and a root is something
    /// `compute` runs against — so a backend that unparents a discarded
    /// subtree and stops there has not discarded it at all: every later
    /// pass re-lays-out the orphan against the viewport, forever. Only
    /// `remove_node` actually retires it.
    ///
    /// This is the invariant `backend-ios`'s `unregister_subtree` rests
    /// on. A `clear_children` that calls `remove_child` alone grows the
    /// app's root set by one per discarded child — measured at 478 roots
    /// and 10,425 registered views on a project screen, still climbing
    /// with every tab switch.
    #[test]
    fn unparenting_a_node_makes_it_a_root_until_it_is_removed() {
        let mut t = LayoutTree::new();
        let parent = t.new_node();
        let child = t.new_node();
        t.add_child(parent, child);

        assert!(!t.is_root(child), "a parented child is not a root");

        t.remove_child(parent, child);
        assert!(
            t.is_root(child),
            "unparenting alone leaves an orphan that every later compute() picks up"
        );

        t.remove_node(child);
        assert!(
            t.is_dropped(child),
            "remove_node is what actually retires the orphan"
        );
    }

    #[test]
    fn regression_released_scroll_handle_reads_stale_taffy_style() {
        let mut tree = LayoutTree::new();
        let node = tree.new_node();
        tree.set_overflow_scroll(node, false);
        tree.remove_node(node);
        assert_eq!(tree.scroll_content_extent(node), (0.0, 0.0));
    }

    #[test]
    fn regression_released_handle_late_measurement_writes_index_stale_slots() {
        let mut tree = LayoutTree::new();
        let node = tree.new_node();
        tree.remove_node(node);
        tree.set_intrinsic_size(node, 40.0, 20.0);
        tree.set_animated_max_height(node, Some(30.0));
        tree.set_backend_size(node, true, Some(40.0));
        tree.set_flex_shrink(node, 0.0);
        tree.set_overflow_scroll(node, false);
        tree.set_measure_fn(node, Rc::new(|_, _| Size::ZERO));
        tree.set_text_measure_fn(node, Rc::new(|_| Size::ZERO));
        assert!(!tree.measures.contains(node.0));
        tree.remove_node(node);
    }

    #[test]
    fn regression_released_handle_indexes_stale_content_box_and_tree_links() {
        let mut tree = LayoutTree::new();
        let node = tree.new_node();
        tree.remove_node(node);
        assert_eq!(tree.content_box_of(node), Frame::default());
        assert_eq!(tree.parent_of(node), None);
        assert!(!tree.is_root(node));
        assert!(!tree.is_absolute(node));
        assert_eq!(tree.debug_style(node), "removed");
        assert!(tree.children_of(node).is_empty());
        tree.for_each_child(node, |_| panic!("removed node has a child"));
        tree.mark_dirty(node);
        assert!(!tree.is_dirty(node));
        assert_eq!(tree.measure_main(node, false, 100.0), 0.0);
        tree.compute(node, 100.0, 100.0);
    }

    #[test]
    fn regression_frame_of_removed_node_does_not_index_stale_slot() {
        let mut tree = LayoutTree::new();
        let node = tree.new_node();
        tree.compute(node, 200.0, 100.0);
        assert_eq!(tree.frame_of(node).height, 100.0);
        tree.remove_node(node);
        assert_eq!(tree.frame_of(node), Frame::default());
    }

    /// screens — each screen adding another root.
    #[test]
    fn regression_table_grid_under_another_root_survives_a_foreign_compute() {
        let mut t = LayoutTree::new();

        // Root A: an ordinary box, nothing to do with the table.
        let root_a = t.new_node();
        let filler = t.new_node();
        t.set_intrinsic_size(filler, 50.0, 10.0);
        t.add_child(root_a, filler);

        // Root B: a 3-column auto table with one row.
        let root_b = t.new_node();
        let grid = t.new_node();
        let mut gr = StyleRules::default();
        gr.display = Some(runtime_shared::DisplayKind::Grid);
        gr.grid_template_columns = Some(vec![runtime_shared::TrackSize::Auto; 3]);
        t.set_style(grid, &gr);
        t.add_child(root_b, grid);
        let mut cells = Vec::new();
        for w in [60.0_f32, 40.0, 40.0] {
            let cell = t.new_node();
            t.set_intrinsic_size(cell, w, 10.0);
            t.add_child(grid, cell);
            cells.push(cell);
        }

        // Lay out B so its cells have real positions...
        t.compute(root_b, 300.0, 0.0);
        let placed: Vec<f32> = cells.iter().map(|c| t.frame_of(*c).x).collect();
        assert!(
            placed.windows(2).all(|w| w[0] < w[1]),
            "sanity: a laid-out row places its cells left to right, got {placed:?}",
        );

        // ...then compute the OTHER root, as a multi-root host does every
        // pass. B's cells must not move.
        t.compute(root_a, 300.0, 0.0);
        let after: Vec<f32> = cells.iter().map(|c| t.frame_of(*c).x).collect();
        assert_eq!(
            placed, after,
            "computing a foreign root must not disturb this grid's cells; \
             all-zero here is the bug — every cell stacked at the grid origin",
        );
        assert!(
            after.iter().any(|x| *x > 0.0),
            "at least one cell must be off the origin; {after:?} means the \
             isolation measure scrambled them and nothing repaired it",
        );
    }

    /// `auto` grid columns are CONTENT-sized, like `table-layout: auto`:
    /// a column with wider content is wider than its siblings instead of
    /// every column being forced equal (the user-reported regression of
    /// the earlier `1fr` recipe, which split width evenly and wrapped
    /// long text). Wide content "pushes the cell wider"; the leftover is
    /// still shared so the table fills its width.
    #[test]
    fn grid_auto_columns_are_content_sized_not_forced_equal() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let grid = t.new_node();
        let mut gr = StyleRules::default();
        gr.display = Some(runtime_shared::DisplayKind::Grid);
        gr.grid_template_columns = Some(vec![runtime_shared::TrackSize::Auto; 3]);
        t.set_style(grid, &gr);
        t.add_child(root, grid);
        // Column 0 has wide content (180); columns 1 and 2 are narrow (20).
        // Single row so each cell maps 1:1 to its column.
        let widths = [180.0_f32, 20.0, 20.0];
        let mut cells = Vec::new();
        for w in widths {
            let cell = t.new_node();
            t.set_intrinsic_size(cell, w, 10.0);
            t.add_child(grid, cell);
            cells.push(cell);
        }
        t.compute(root, 400.0, 0.0);
        let col0 = t.frame_of(cells[0]).width;
        let col1 = t.frame_of(cells[1]).width;
        assert!(
            col0 > col1 + 50.0,
            "the wide-content column must be substantially wider than a \
             narrow one (content pushes width), got col0={col0} col1={col1}",
        );
        assert!(
            col0 >= 180.0 - 1.0,
            "the wide column is at least its content width (180), got {col0}",
        );
        let total = col0 + col1 + t.frame_of(cells[2]).width;
        assert!(
            total >= 400.0 - 1.0,
            "columns still fill the 400px container, got total {total}",
        );
    }

    /// Regression: a table grid whose cells are EXPLICITLY placed
    /// (`grid_row`/`grid_column`) with a `1 / -1` spanning backdrop per
    /// row must produce the same column sizing as the plain auto-flow
    /// grid, and the backdrop must cover its whole row.
    ///
    /// This is the row-proxy shape the `table` SDK emits for
    /// interactive rows (drag & drop, row-level drop targets): the
    /// backdrop is a sibling of the cells occupying the same grid row.
    /// Two bugs this pins down:
    /// - the `table-layout: auto` water-fill attributed cells to
    ///   columns by CHILD INDEX (`i % n`), which the extra backdrop
    ///   children and explicit placement both scramble — column widths
    ///   came out wrong the moment a row had a proxy;
    /// - a spanning backdrop must not drive any single column's width
    ///   (nor be measured at all — it's an empty proxy).
    #[test]
    fn regression_table_grid_with_row_backdrops_keeps_column_sizing() {
        use runtime_shared::GridPlacement as Gp;

        // Two rows × three columns with distinct content widths.
        let widths = [[180.0_f32, 20.0, 40.0], [30.0, 160.0, 20.0]];

        // Reference: plain auto-flow grid (what a non-interactive
        // table lowers to).
        let mut auto_t = LayoutTree::new();
        let auto_root = auto_t.new_node();
        let auto_grid = auto_t.new_node();
        let mut gr = StyleRules::default();
        gr.display = Some(runtime_shared::DisplayKind::Grid);
        gr.grid_template_columns = Some(vec![runtime_shared::TrackSize::Auto; 3]);
        auto_t.set_style(auto_grid, &gr);
        auto_t.add_child(auto_root, auto_grid);
        let mut auto_cells = Vec::new();
        for row in &widths {
            for w in row {
                let cell = auto_t.new_node();
                auto_t.set_intrinsic_size(cell, *w, 12.0);
                auto_t.add_child(auto_grid, cell);
                auto_cells.push(cell);
            }
        }
        auto_t.compute(auto_root, 500.0, 0.0);

        // Proxy shape: same cells explicitly placed, plus one
        // backdrop per row spanning every column.
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let grid = t.new_node();
        t.set_style(grid, &gr);
        t.add_child(root, grid);
        let mut cells = Vec::new();
        let mut backdrops = Vec::new();
        for (r, row) in widths.iter().enumerate() {
            let backdrop = t.new_node();
            let mut br = StyleRules::default();
            br.grid_row = Some(Gp::Line(r as i16 + 1));
            br.grid_column = Some(Gp::SPAN_ALL);
            t.set_style(backdrop, &br);
            t.add_child(grid, backdrop);
            backdrops.push(backdrop);
            for (c, w) in row.iter().enumerate() {
                let cell = t.new_node();
                let mut cr = StyleRules::default();
                cr.grid_row = Some(Gp::Line(r as i16 + 1));
                cr.grid_column = Some(Gp::Line(c as i16 + 1));
                t.set_style(cell, &cr);
                t.set_intrinsic_size(cell, *w, 12.0);
                t.add_child(grid, cell);
                cells.push(cell);
            }
        }
        t.compute(root, 500.0, 0.0);

        // Column widths must match the auto-flow reference exactly.
        for i in 0..auto_cells.len() {
            let reference = auto_t.frame_of(auto_cells[i]).width;
            let placed = t.frame_of(cells[i]).width;
            assert!(
                (reference - placed).abs() < 1.0,
                "cell {i}: explicit placement + backdrops changed the column \
                 width (auto-flow {reference}, placed {placed})",
            );
        }
        // Cells land in their rows (row 1 below row 0).
        let row0_y = t.frame_of(cells[0]).y;
        let row1_y = t.frame_of(cells[3]).y;
        assert!(row1_y > row0_y, "second row must sit below the first");

        // Each backdrop covers its full row: full grid width, same y
        // as its row's cells.
        let grid_w = t.frame_of(grid).width;
        for (r, b) in backdrops.iter().enumerate() {
            let bf = t.frame_of(*b);
            assert!(
                bf.width >= grid_w - 1.0,
                "row {r} backdrop must span every column (got {} of {grid_w})",
                bf.width,
            );
            let row_y = t.frame_of(cells[r * 3]).y;
            assert!(
                (bf.y - row_y).abs() < 1.0,
                "row {r} backdrop must sit at its row's y (backdrop {} vs row {row_y})",
                bf.y,
            );
        }
    }

    /// Pure column arithmetic — each case is a Chrome `<table>`
    /// measurement it mirrors (see `table_column_widths`).
    #[test]
    fn table_column_widths_matches_browser_auto_table() {
        let auto = |m: f32| TableColumnInput { max_content: m, exact: None, floor: 0.0 };
        let exact = |e: f32| TableColumnInput { max_content: e, exact: Some(e), floor: 0.0 };
        let close = |a: &[f32], b: &[f32]| {
            assert_eq!(a.len(), b.len());
            for (x, y) in a.iter().zip(b) {
                assert!((x - y).abs() < 0.01, "{a:?} != {b:?}");
            }
        };
        // No exact columns: unchanged from the earlier algorithm —
        // proportional extra when it fits…
        close(&table_column_widths(400.0, &[auto(100.0), auto(100.0)]), &[200.0, 200.0]);
        // …and water-fill when over-full (short column keeps content).
        close(&table_column_widths(300.0, &[auto(50.0), auto(500.0)]), &[50.0, 250.0]);
        // An exact column holds; the spare goes to the auto ones.
        close(
            &table_column_widths(600.0, &[exact(100.0), auto(50.0), auto(150.0)]),
            &[100.0, 125.0, 375.0],
        );
        // All exact but one → that one fills.
        close(
            &table_column_widths(600.0, &[exact(100.0), exact(120.0), auto(10.0)]),
            &[100.0, 120.0, 380.0],
        );
        // Every column exact and room to spare → stretch in proportion.
        close(&table_column_widths(600.0, &[exact(100.0), exact(200.0)]), &[200.0, 400.0]);
        // A floor holds against the water-fill.
        let floored = TableColumnInput { max_content: 400.0, exact: None, floor: 220.0 };
        close(&table_column_widths(300.0, &[floored, auto(400.0)]), &[220.0, 80.0]);
        // Over-full of exact columns: kept (documented divergence).
        close(&table_column_widths(100.0, &[exact(80.0), exact(80.0)]), &[80.0, 80.0]);
    }

    fn table_grid(t: &mut LayoutTree, root: LayoutNode, n: usize) -> LayoutNode {
        let grid = t.new_node();
        let mut gr = StyleRules::default();
        gr.display = Some(runtime_shared::DisplayKind::Grid);
        gr.grid_template_columns = Some(vec![runtime_shared::TrackSize::Auto; n]);
        t.set_style(grid, &gr);
        t.add_child(root, grid);
        grid
    }

    fn tpx(v: f32) -> Option<runtime_shared::Tokenized<runtime_shared::Length>> {
        Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(v)))
    }

    /// Regression (idea-ui `TableCell(width = …)`): a cell with a declared
    /// width must hold its column at it on native, and the spare width
    /// must go to the other columns — what a browser does with a `<td
    /// style="width">`. Before, the declared width only fed the
    /// max-content measure and the column then took a proportional share
    /// of the leftover like any other, so a "fixed" 100px column rendered
    /// ~200px wide on native and exactly 100px on web.
    #[test]
    fn regression_table_exact_width_column_holds_and_others_fill() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let grid = table_grid(&mut t, root, 2);
        let mut cells = Vec::new();
        for _ in 0..2 {
            let fixed = t.new_node();
            let mut r = StyleRules::default();
            r.width = tpx(100.0);
            r.max_width = tpx(100.0);
            t.set_style(fixed, &r);
            t.set_intrinsic_size(fixed, 30.0, 12.0);
            t.add_child(grid, fixed);
            let fill = t.new_node();
            t.set_intrinsic_size(fill, 60.0, 12.0);
            t.add_child(grid, fill);
            cells.push((fixed, fill));
        }
        t.compute(root, 500.0, 0.0);
        for (fixed, fill) in cells {
            assert!((t.frame_of(fixed).width - 100.0).abs() < 0.5, "exact column holds 100");
            assert!((t.frame_of(fill).width - 400.0).abs() < 0.5, "auto column takes the rest");
        }
        // Stable across recomputes — the stretch rewrite must not feed
        // back into the next measure.
        t.compute(root, 500.0, 0.0);
        t.compute(root, 500.0, 0.0);
        assert!((t.frame_of(cells_first(&t, grid)).width - 100.0).abs() < 0.5);
    }

    /// A wrapping-text leaf: `single_line` wide unwrapped, taking any
    /// narrower definite width it is given (it wraps).
    fn wrapping_text(single_line: f32) -> MeasureFn {
        Rc::new(move |known: Size<Option<f32>>, avail: Size<AvailableSpace>| {
            let w = known.width.unwrap_or(match avail.width {
                AvailableSpace::MinContent => 0.0,
                AvailableSpace::MaxContent => single_line,
                AvailableSpace::Definite(aw) => single_line.min(aw),
            });
            Size { width: w, height: 12.0 * (single_line / w.max(1.0)).ceil().max(1.0) }
        })
    }

    fn cells_first(t: &LayoutTree, grid: LayoutNode) -> LayoutNode {
        LayoutNode(t.tree.children(grid.0).unwrap()[0])
    }

    /// When every column is exact and the table is wider than their sum,
    /// a browser stretches the columns and each `<td>` fills its column.
    /// The native CELLS must fill their stretched tracks too — a cell
    /// left at its declared width inside a wider track drew its divider
    /// and background short of the column edge.
    #[test]
    fn regression_table_all_exact_columns_stretch_with_their_cells() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let grid = table_grid(&mut t, root, 2);
        let mut cells = Vec::new();
        for w in [100.0, 200.0] {
            let c = t.new_node();
            let mut r = StyleRules::default();
            r.width = tpx(w);
            r.max_width = tpx(w);
            t.set_style(c, &r);
            t.add_child(grid, c);
            cells.push(c);
        }
        t.compute(root, 600.0, 0.0);
        assert!((t.frame_of(cells[0]).width - 200.0).abs() < 0.5);
        assert!((t.frame_of(cells[1]).width - 400.0).abs() < 0.5);
        // Recompute at a narrower width: the stretched value from the
        // first compute must not be mistaken for the declaration.
        t.compute(root, 300.0, 0.0);
        assert!((t.frame_of(cells[0]).width - 100.0).abs() < 0.5);
        assert!((t.frame_of(cells[1]).width - 200.0).abs() < 0.5);
    }

    /// A cell `min_width` floors its column through the over-full
    /// water-fill (a browser honours `min-width` on a cell).
    #[test]
    fn regression_table_min_width_floors_column_when_overfull() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let grid = table_grid(&mut t, root, 2);
        let a = t.new_node();
        let mut r = StyleRules::default();
        r.min_width = tpx(220.0);
        t.set_style(a, &r);
        t.set_measure_fn(a, wrapping_text(400.0));
        t.add_child(grid, a);
        let b = t.new_node();
        t.set_measure_fn(b, wrapping_text(400.0));
        t.add_child(grid, b);
        t.compute(root, 300.0, 0.0);
        assert!((t.frame_of(a).width - 220.0).abs() < 0.5, "floored at 220: a={:?} b={:?}", t.frame_of(a), t.frame_of(b));
        assert!((t.frame_of(b).width - 80.0).abs() < 0.5, "the other column gives way");
    }

    /// A spanning cell (the table SDK's `colspan`) is placed across its
    /// columns and never drives a single column's width.
    #[test]
    fn table_spanning_cell_covers_its_columns_without_sizing_them() {
        use runtime_shared::GridPlacement as Gp;
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let grid = table_grid(&mut t, root, 3);
        let mut head = Vec::new();
        for (c, w) in [40.0, 40.0, 40.0].iter().enumerate() {
            let cell = t.new_node();
            let mut r = StyleRules::default();
            r.grid_row = Some(Gp::Line(1));
            r.grid_column = Some(Gp::Line(c as i16 + 1));
            t.set_style(cell, &r);
            t.set_intrinsic_size(cell, *w, 12.0);
            t.add_child(grid, cell);
            head.push(cell);
        }
        let span = t.new_node();
        let mut r = StyleRules::default();
        r.grid_row = Some(Gp::Line(2));
        r.grid_column = Some(Gp::Lines(1, 4));
        t.set_style(span, &r);
        t.set_measure_fn(span, wrapping_text(2000.0));
        t.add_child(grid, span);
        t.compute(root, 300.0, 0.0);
        for c in &head {
            assert!((t.frame_of(*c).width - 100.0).abs() < 0.5, "columns share evenly");
        }
        assert!((t.frame_of(span).width - 300.0).abs() < 0.5, "span covers every column: {:?} head0={:?}", t.frame_of(span), t.frame_of(head[0]));
        assert!(t.frame_of(span).y > t.frame_of(head[0]).y, "span sits in its own row");
    }

    /// The table SDK's scroll-x width strategy at the layout level: a
    /// table surface inside a HORIZONTAL scroll container, floored at
    /// `min_width: 100%`, must fill the scroller when its columns are
    /// narrow and overflow it (content width, scrollable) when they are
    /// wide. If the percent floor failed to resolve against the scroll
    /// container, a narrow table would hug its content and leave a gap
    /// at the trailing edge; if the scroll containment failed, a wide
    /// table would squeeze instead of overflowing.
    #[test]
    fn regression_scroll_x_table_floors_at_scroller_width_and_overflows_past_it() {
        fn build(cell_w: f32) -> (LayoutTree, LayoutNode, LayoutNode, LayoutNode) {
            let mut t = LayoutTree::new();
            let root = t.new_node();
            // The styled table surface the SDK wraps AROUND the
            // scroller (border/radius stay put while columns scroll).
            // Content-sized vertically — exactly the shape that
            // collapses a fill-the-parent scroll node to zero height.
            let card = t.new_node();
            t.add_child(root, card);
            // The scroller: definite width from the constraint chain.
            let scroller = t.new_node();
            // A horizontal scroller lays its content on the X MAIN
            // axis: with the default Column direction the content is a
            // CROSS-axis child — stretch-clamped to the scroller's
            // width, never able to overflow it. The SDK's scroll-x
            // wrapper sets Row for exactly this reason — and
            // `flex_grow: 0` + `flex_basis: auto` so the scroller
            // takes its CONTENT height inside the content-sized card
            // (the fill-the-parent seed `set_overflow_scroll` writes
            // would collapse it to zero here, the Modal trap).
            let mut scr = StyleRules::default();
            scr.flex_direction = Some(runtime_shared::FlexDirection::Row);
            scr.flex_grow = Some(Tokenized::Literal(0.0));
            scr.flex_basis = Some(Tokenized::Literal(FwLength::Auto));
            t.set_overflow_scroll(scroller, true);
            t.set_style(scroller, &scr);
            t.add_child(card, scroller);
            // The scroll content: floored at the scroller's width.
            let surface = t.new_node();
            let mut sr = StyleRules::default();
            sr.min_width = Some(Tokenized::Literal(FwLength::Percent(100.0)));
            // Without shrink 0 the flex line squeezes the surface back
            // to the scroller's width and nothing ever overflows —
            // the same trap as a percent `min_height` scroll surface
            // without shrink 0 on the vertical axis.
            sr.flex_shrink = Some(Tokenized::Literal(0.0));
            t.set_style(surface, &sr);
            t.add_child(scroller, surface);
            // The grid: three auto columns, one row of cells.
            let grid = t.new_node();
            let mut gr = StyleRules::default();
            gr.display = Some(runtime_shared::DisplayKind::Grid);
            gr.grid_template_columns = Some(vec![runtime_shared::TrackSize::Auto; 3]);
            t.set_style(grid, &gr);
            t.add_child(surface, grid);
            for _ in 0..3 {
                let cell = t.new_node();
                t.set_intrinsic_size(cell, cell_w, 12.0);
                t.add_child(grid, cell);
            }
            t.compute(root, 400.0, 300.0);
            (t, scroller, surface, card)
        }

        // The content-sized card must take its content's height — the
        // scroller's fill-the-parent seed would otherwise collapse the
        // whole table to 0 tall inside it.
        let (t, _, _, card) = build(40.0);
        let card_h = t.frame_of(card).height;
        assert!(
            (card_h - 12.0).abs() < 1.0,
            "content-sized card must take the row's height (12), got {card_h}",
        );

        // Narrow columns (3 × 40 = 120 < 400): the floor wins — the
        // surface fills the scroller exactly.
        let (t, scroller, surface, _) = build(40.0);
        assert!(
            (t.frame_of(scroller).width - 400.0).abs() < 1.0,
            "scroller takes the constraint width"
        );
        assert!(
            t.frame_of(surface).width >= 400.0 - 1.0,
            "narrow table fills the scroller (min-width floor), got {}",
            t.frame_of(surface).width,
        );

        // Wide columns (3 × 200 = 600 > 400): content wins — the
        // surface overflows the scroller sideways (scroll range), and
        // the scroller itself stays at its constraint width.
        let (t, scroller, surface, _) = build(200.0);
        assert!(
            (t.frame_of(scroller).width - 400.0).abs() < 1.0,
            "scroller must NOT grow to its content"
        );
        assert!(
            t.frame_of(surface).width >= 600.0 - 1.0,
            "wide table overflows to its content width (got {})",
            t.frame_of(surface).width,
        );
    }

    /// Regression: the idea-ui `Modal` card must size to its content (up to a
    /// viewport cap) and scroll past the cap — not collapse to 0×0.
    ///
    /// The bug ("modal opens but nothing renders, only the backdrop"): the
    /// Modal's surface is a content-sized view (`max_height` cap, auto height)
    /// wrapping a `scroll_view`. `scroll_view` seeds its node with
    /// `flex_grow:1 / flex_basis:0` (the "fill a bounded parent" shape). With
    /// `overflow:scroll`, that node contributes 0 to its content-sized
    /// parent's intrinsic height, so the surface — and the whole card —
    /// collapsed to 0 height. Only the full-bleed backdrop stayed visible.
    ///
    /// The fix gives the scroller the "content-sized up to a cap" shape:
    /// `flex_grow:0 + flex_basis:auto + min_height:0 + max_height:cap` (the
    /// body keeps `flex_shrink:0` so tall content overflows the cap and
    /// scrolls). This test reproduces both: a short modal hugs its content; a
    /// tall one is capped (and its body keeps full height so the scroll view
    /// has something to scroll).
    fn modal_card_heights(content: f32, cap: f32) -> (f32, f32, f32) {
        let mut t = LayoutTree::new();
        let root = t.new_node();

        // Surface: content-sized, definite width, clips to rounded corners.
        let surface = t.new_node();
        let mut sr = StyleRules::default();
        sr.width = Some(px(300.0));
        sr.max_height = Some(px(cap));
        sr.overflow = Some(runtime_shared::Overflow::Hidden);
        t.set_style(surface, &sr);

        // Scroller: the real path — `scroll_view` seed, then the modal's
        // `modal_scroll_sheet` override (the fix under test).
        let scroller = t.new_node();
        t.set_overflow_scroll(scroller, false); // seeds grow:1/basis:0 + overflow.y scroll
        let mut scr = StyleRules::default();
        scr.flex_direction = Some(FwFlexDirection::Column);
        scr.flex_grow = Some(f32t(0.0));
        scr.flex_basis = Some(autol());
        scr.min_height = Some(px(0.0));
        scr.max_height = Some(px(cap));
        t.set_style(scroller, &scr);

        // Body: column, and crucially `flex_shrink:0` so it keeps full height.
        let body = t.new_node();
        let mut br = StyleRules::default();
        br.flex_direction = Some(FwFlexDirection::Column);
        br.flex_shrink = Some(f32t(0.0));
        br.height = Some(px(content));
        br.width = Some(px(300.0));
        t.set_style(body, &br);

        t.add_child(root, surface);
        t.add_child(surface, scroller);
        t.add_child(scroller, body);
        t.compute(root, 393.0, 852.0);
        (
            t.frame_of(surface).height,
            t.frame_of(scroller).height,
            t.frame_of(body).height,
        )
    }

    #[test]
    fn regression_modal_scroller_content_sized_then_capped() {
        let cap = 700.0;

        // Short content: the card hugs its content (NOT 0 → the collapse bug;
        // NOT the full cap → a giant empty box).
        let (surface, scroller, body) = modal_card_heights(200.0, cap);
        assert!(
            (surface - 200.0).abs() < 1.0,
            "short modal surface must size to its 200px content, got {surface} \
             (0 == the collapse bug; {cap} == always-cap-tall)"
        );
        assert!((scroller - 200.0).abs() < 1.0, "scroller hugs content, got {scroller}");
        assert!((body - 200.0).abs() < 1.0, "body at natural height, got {body}");

        // Tall content: the card caps at the viewport, and the body keeps its
        // full height so the scroll view has overflow to scroll.
        let (surface, scroller, body) = modal_card_heights(2000.0, cap);
        assert!(
            (surface - cap).abs() < 1.0,
            "tall modal surface must cap at {cap}, got {surface}"
        );
        assert!((scroller - cap).abs() < 1.0, "tall scroller caps at {cap}, got {scroller}");
        assert!(
            (body - 2000.0).abs() < 1.0,
            "tall body must keep its full 2000px height (so the scroll view \
             scrolls), got {body}"
        );
    }

    /// Regression (CrewForge): a long form in the idea-ui `Modal` scrolled
    /// its own title and Save button out of view, because the whole surface
    /// was one scroller. `Modal`'s `header` / `footer` are now siblings of
    /// the scroller inside the capped surface: the sections carry
    /// `flex_shrink:0`, the scroller `flex_shrink:1 + min_height:0` (the
    /// modal's `modal_scroll_sheet`). This pins that the CAP is then taken
    /// out of the scroller alone — the footer sits flush at the surface's
    /// bottom edge, fully visible — and that a short modal still hugs
    /// header + content + footer.
    fn sectioned_modal_frames(content: f32, cap: f32) -> (Frame, Frame, Frame, Frame) {
        let mut t = LayoutTree::new();
        let root = t.new_node();

        let surface = t.new_node();
        let mut sr = StyleRules::default();
        sr.flex_direction = Some(FwFlexDirection::Column);
        sr.width = Some(px(300.0));
        sr.max_height = Some(px(cap));
        sr.overflow = Some(runtime_shared::Overflow::Hidden);
        t.set_style(surface, &sr);

        let section = |t: &mut LayoutTree, h: f32| {
            let n = t.new_node();
            let mut r = StyleRules::default();
            r.flex_direction = Some(FwFlexDirection::Column);
            r.flex_shrink = Some(f32t(0.0));
            r.height = Some(px(h));
            t.set_style(n, &r);
            n
        };
        let header = section(&mut t, 60.0);

        let scroller = t.new_node();
        t.set_overflow_scroll(scroller, false);
        let mut scr = StyleRules::default();
        scr.flex_direction = Some(FwFlexDirection::Column);
        scr.flex_grow = Some(f32t(0.0));
        scr.flex_shrink = Some(f32t(1.0));
        scr.flex_basis = Some(autol());
        scr.min_height = Some(px(0.0));
        scr.max_height = Some(px(cap));
        t.set_style(scroller, &scr);

        let body = t.new_node();
        let mut br = StyleRules::default();
        br.flex_direction = Some(FwFlexDirection::Column);
        br.flex_shrink = Some(f32t(0.0));
        br.height = Some(px(content));
        t.set_style(body, &br);

        let footer = section(&mut t, 70.0);

        t.add_child(root, surface);
        t.add_child(surface, header);
        t.add_child(surface, scroller);
        t.add_child(scroller, body);
        t.add_child(surface, footer);
        t.compute(root, 393.0, 852.0);
        (t.frame_of(surface), t.frame_of(header), t.frame_of(scroller), t.frame_of(footer))
    }

    #[test]
    fn regression_modal_footer_outside_scroller_stays_in_view() {
        let cap = 700.0;

        // Tall content: the surface caps, header and footer keep their
        // height, and the scroller gives up exactly their share.
        let (surface, header, scroller, footer) = sectioned_modal_frames(2000.0, cap);
        assert!((surface.height - cap).abs() < 1.0, "surface caps at {cap}, got {}", surface.height);
        assert!((header.height - 60.0).abs() < 1.0, "header keeps 60, got {}", header.height);
        assert!((footer.height - 70.0).abs() < 1.0, "footer keeps 70, got {}", footer.height);
        assert!(
            (scroller.height - (cap - 130.0)).abs() < 1.0,
            "the scroller alone shrinks to {} (cap - header - footer), got {}",
            cap - 130.0,
            scroller.height
        );
        assert!(header.y.abs() < 1.0, "header pinned at the top, got y={}", header.y);
        assert!(
            (footer.y + footer.height - cap).abs() < 1.0,
            "footer ends at the surface's bottom edge ({cap}), not below it: y={} h={}",
            footer.y,
            footer.height
        );

        // Short content: everything hugs.
        let (surface, _, scroller, footer) = sectioned_modal_frames(200.0, cap);
        assert!(
            (surface.height - 330.0).abs() < 1.0,
            "short modal hugs header + content + footer (330), got {}",
            surface.height
        );
        assert!((scroller.height - 200.0).abs() < 1.0, "scroller hugs content, got {}", scroller.height);
        assert!((footer.y - 260.0).abs() < 1.0, "footer right under the content, got y={}", footer.y);
    }

    /// Regression: a `scroll_view` with an explicit `height` inside a
    /// hug-content column parent must honor that height — NOT collapse to ~0.
    ///
    /// Every native backend seeds a scroll node with `flex_grow:1 /
    /// flex_basis:0` (the "fill a bounded parent" shape) via
    /// `set_overflow_scroll`. Left in place under an explicit `height`, the
    /// seed made the node contribute 0 to a hug-content parent's main size,
    /// so the parent hugged its OTHER children and the node collapsed, where
    /// the web (no seed) gave it its height: seen on the primitives-demo
    /// scroll cell. A definite height on the scroll axis now replaces the
    /// seed (`apply_fill_seed`), so `height:160` drives the box on both
    /// engines, with or without the explicit `flex_grow:0 + flex_basis:auto`
    /// idea-ui's `modal_scroll_sheet` and `PrimScrollBox` spell out.
    #[test]
    fn regression_fixed_height_scroll_box_in_hug_parent_honors_height() {
        // `cell` = a hug-content column (the demo grid's card). `scroller` =
        // a `scroll_view` seed + explicit height 160, optionally with the
        // seed-undo. `label` = a fixed 40px stand-in for the card's tag/blurb.
        fn scroller_height(seed_undo: bool) -> (f32, f32) {
            let mut t = LayoutTree::new();
            let root = t.new_node();
            let mut rr = StyleRules::default();
            rr.height = Some(px(400.0));
            rr.flex_direction = Some(FwFlexDirection::Column);
            t.set_style(root, &rr);

            // Hug-content cell — no height, so its main size is its content.
            let cell = t.new_node();
            let mut cr = StyleRules::default();
            cr.flex_direction = Some(FwFlexDirection::Column);
            cr.width = Some(px(250.0));
            t.set_style(cell, &cr);

            let label = t.new_node();
            let mut lr = StyleRules::default();
            lr.height = Some(px(40.0));
            t.set_style(label, &lr);

            // Scroller: real path — `set_overflow_scroll` seeds
            // grow:1/basis:0 + overflow.y scroll, then the author style sets
            // height:160 (and, in the fixed state, undoes the seed).
            let scroller = t.new_node();
            t.set_overflow_scroll(scroller, false);
            let mut sr = StyleRules::default();
            sr.flex_direction = Some(FwFlexDirection::Column);
            sr.height = Some(px(160.0));
            if seed_undo {
                sr.flex_grow = Some(f32t(0.0));
                sr.flex_basis = Some(autol());
            }
            t.set_style(scroller, &sr);

            t.add_child(root, cell);
            t.add_child(cell, label);
            t.add_child(cell, scroller);
            t.compute(root, 500.0, 400.0);
            (t.frame_of(cell).height, t.frame_of(scroller).height)
        }

        for seed_undo in [false, true] {
            let (cell, scroller) = scroller_height(seed_undo);
            assert!(
                (scroller - 160.0).abs() < 1.0,
                "the scroll box honours height:160 (web parity), seed_undo {seed_undo}, got {scroller}"
            );
            assert!((cell - 200.0).abs() < 1.0, "cell hugs label + box (40+160), got {cell}");
        }
    }

    /// The AppShell-sidebar shape: a `scroll_view` (flex column, definite
    /// height) whose single body child sets `min_height: 100%` (so a short
    /// nav list still fills the viewport and a `Spacer` can pin its footer)
    /// PLUS `flex_shrink: 0`. A definite min-height REPLACES flexbox's
    /// content-size shrink floor, so with the default `flex_shrink: 1`
    /// the body shrinks to exactly the viewport height and its children
    /// overflow the body's own frame — the body's bottom padding lands
    /// mid-list instead of under the last child (website sidebar bug),
    /// and on iOS the out-of-frame children lose hit testing (the
    /// docs-app SidebarBody note, which blamed a "Taffy" quirk — it is
    /// spec behavior browsers share; web reproduced it identically).
    /// `flex_shrink: 0` restores content height on both engines; this
    /// pins the Taffy half.
    #[test]
    fn regression_min_height_pct_scroll_body_keeps_content_height_with_shrink_zero() {
        fn heights(shrink_zero: bool) -> (f32, f32) {
            let mut t = LayoutTree::new();
            let root = t.new_node();
            let mut rr = StyleRules::default();
            rr.height = Some(px(400.0));
            rr.flex_direction = Some(FwFlexDirection::Column);
            t.set_style(root, &rr);

            // Scroller: real path — `scroll_view` seed (grow:1/basis:0 +
            // overflow.y scroll) fills the 400px parent.
            let scroller = t.new_node();
            t.set_overflow_scroll(scroller, false);
            let mut scr = StyleRules::default();
            scr.flex_direction = Some(FwFlexDirection::Column);
            t.set_style(scroller, &scr);

            let body = t.new_node();
            let mut br = StyleRules::default();
            br.flex_direction = Some(FwFlexDirection::Column);
            br.min_height = Some(pct(100.0));
            br.padding_bottom = Some(px(16.0));
            if shrink_zero {
                br.flex_shrink = Some(f32t(0.0));
            }
            t.set_style(body, &br);

            // The tall nav list.
            let item = t.new_node();
            let mut ir = StyleRules::default();
            ir.height = Some(px(900.0));
            t.set_style(item, &ir);

            t.add_child(root, scroller);
            t.add_child(scroller, body);
            t.add_child(body, item);
            t.compute(root, 300.0, 400.0);
            (t.frame_of(scroller).height, t.frame_of(body).height)
        }

        // Default shrink: min-height 100% replaces the content floor and
        // the body clamps to the viewport (the bug being pinned).
        let (scroller, clamped) = heights(false);
        assert!((scroller - 400.0).abs() < 1.0, "scroller fills its parent, got {scroller}");
        assert!(
            (clamped - 400.0).abs() < 1.0,
            "default shrink clamps the min-height:100% body to the viewport \
             (shared spec behavior this test documents), got {clamped}"
        );

        // flex_shrink: 0 — the body wraps its content, so its bottom
        // padding sits under the last child inside the scrollable area.
        let (_, full) = heights(true);
        assert!(
            (full - 916.0).abs() < 1.0,
            "shrink 0 keeps content height + bottom padding (900 + 16), got {full}"
        );
    }

    /// Reproduction for the idea-ui adorned `Field` not filling its column on
    /// macOS. Structure: a definite-width surface > FieldGroup (default column,
    /// `align_items: stretch`) > shell (flex ROW, `width: 100%`) > [icon leaf,
    /// input leaf with a ~100pt intrinsic measure + `flex_grow: 1`]. The shell
    /// must stretch to the full surface width and the input must grow to fill
    /// the row; the symptom was the shell hugging the lone icon (~24pt).
    ///
    /// Control: a NON-adorned input (leaf directly in FieldGroup) fills via the
    /// seed's cross-axis stretch — so whatever's wrong is specific to the
    /// flex-row shell, not the column stretch in general.
    #[derive(Clone, Copy)]
    enum Fill {
        None,
        AlignSelfStretch,
    }

    fn field_widths(fill: Fill, scroll_wrapped: bool) -> (f32, f32, f32) {
        let intrinsic: MeasureFn = Rc::new(|known: Size<Option<f32>>, _avail| Size {
            width: known.width.unwrap_or(100.0),
            height: known.height.unwrap_or(17.0),
        });

        let mut t = LayoutTree::new();
        let root = t.new_node(); // window; compute() fills it to 600 wide

        // Optional vertical scroll wrapper (the docs page lives in one). A
        // vertical scroller seeds grow:1/basis:0 and overflow.y scroll; its
        // content width is the viewport width — the question is whether that
        // width stays *definite* for a percent-width grandchild.
        let host = if scroll_wrapped {
            let sc = t.new_node();
            t.set_overflow_scroll(sc, false);
            t.add_child(root, sc);
            sc
        } else {
            root
        };

        // The DemoSurface the docs page wraps every preview in: a column that
        // *centers* its children (`align_items: center`). This is the actual
        // reason the Field doesn't fill — a centering parent sizes a child to
        // its content and centers it, rather than stretching it. Modeling this
        // is what my first test omitted.
        let surface = t.new_node();
        let mut surf = StyleRules::default();
        surf.align_items = Some(runtime_shared::AlignItems::Center);
        surf.justify_content = Some(runtime_shared::JustifyContent::Center);
        t.set_style(surface, &surf);
        t.add_child(host, surface);

        let group = t.new_node(); // FieldGroup
        let mut gr = StyleRules::default();
        // The fix under test: a Field must fill its container width even when
        // the container centers. The shipped strategy on the FieldGroup is
        // `align_self: stretch` — it overrides the parent's `align_items:
        // center` for this child (the Divider precedent) and keeps width auto.
        match fill {
            Fill::None => {}
            Fill::AlignSelfStretch => {
                gr.align_self = Some(runtime_shared::AlignSelf::Stretch)
            }
        }
        t.set_style(group, &gr);
        t.add_child(surface, group);

        // Shell: flex row with the shipped `width: 100%` (resolves against the
        // FieldGroup; only fills once the group itself fills).
        let shell = t.new_node();
        let mut sr = StyleRules::default();
        sr.flex_direction = Some(FwFlexDirection::Row);
        sr.align_items = Some(runtime_shared::AlignItems::Center);
        sr.width = Some(Tokenized::Literal(FwLength::Percent(100.0)));
        t.set_style(shell, &sr);
        t.add_child(group, shell);

        // Icon leaf: fixed 24×24.
        let icon = t.new_node();
        let mut ir = StyleRules::default();
        ir.width = Some(px(24.0));
        ir.height = Some(px(24.0));
        t.set_style(icon, &ir);
        t.add_child(shell, icon);

        // Input leaf: flex_grow 1, intrinsic ~100 measure (mimics NSTextField).
        let input = t.new_node();
        let mut inr = StyleRules::default();
        inr.flex_grow = Some(f32t(1.0));
        t.set_style(input, &inr);
        t.set_measure_fn(input, intrinsic.clone());
        t.add_child(shell, input);

        t.compute(root, 600.0, 800.0);
        (
            t.frame_of(group).width,
            t.frame_of(shell).width,
            t.frame_of(input).width,
        )
    }

    #[test]
    fn adorned_field_shell_fills_column() {
        // Bug repro: under a CENTERING parent (DemoSurface), a Field with no
        // cross-axis fill hugs its content and gets centered — the icon-only
        // adorned field collapsed this way on macOS.
        let (group_n, _shell_n, _input_n) = field_widths(Fill::None, true);
        assert!(
            group_n < 200.0,
            "WITHOUT the fix a centering parent collapses the field to its \
             content width, got {group_n} (this is the bug)"
        );

        // The fix we ship — `align_self: stretch` on FieldGroup — must fill in
        // BOTH the plain and the scroll-wrapped tree (the docs page scrolls).
        for scroll in [false, true] {
            let (group_s, shell_s, input_s) = field_widths(Fill::AlignSelfStretch, scroll);
            assert!(
                (group_s - 600.0).abs() < 1.0,
                "align_self:stretch field must fill the 600px surface (scroll={scroll}), got {group_s}"
            );
            assert!(
                (shell_s - 600.0).abs() < 1.0,
                "shell fills once the group fills (scroll={scroll}), got {shell_s}"
            );
            assert!(input_s > 500.0, "input grows to fill the row (scroll={scroll}), got {input_s}");
        }
    }

    /// Build the docs-`forms` Bio tree and measure ancestor heights as the
    /// autosizing `text_area` leaf grows. Mirrors the LIVE structure that
    /// clipped the counter beneath a grown Bio:
    ///   scroll page → DemoSurface card (`align_items: center`)
    ///     → DemoSurfaceContent (`align_items: center`, `width: 100%`,
    ///        `max_width: 480`)
    ///       → Stack → [ FieldGroup (`align_self: stretch`)
    ///                     → label(16) + textarea-leaf(measure) + helper(16),
    ///                   counter(16) ]
    ///
    /// The text-area leaf measures like real prose: `lines = ceil(run / width)`
    /// (a WIDER offered width → FEWER lines → a SHORTER box), floored at 4 rows.
    /// `glyph_run` is the content's total advance width; each entry is one
    /// "edit" — set the run, `mark_dirty(leaf)`, recompute. `viewport_w` lets
    /// the test exercise BOTH a wide window (the cap binds at 480) and a narrow
    /// one (the percent governs). Returns `(surface_height, stack_height)` per
    /// edit so the test can assert the ancestor always CONTAINS its child.
    fn bio_surface_vs_stack(edits: &[f32], viewport_w: f32) -> Vec<(f32, f32)> {
        let glyph_run = Rc::new(std::cell::Cell::new(0.0f32));
        let gr = glyph_run.clone();
        const LINE_H: f32 = 14.25;
        const FLOOR_ROWS: f32 = 4.0;
        let measure: MeasureFn = Rc::new(move |known: Size<Option<f32>>, avail| {
            let definite_w = match avail.width {
                AvailableSpace::Definite(w) => Some(w),
                AvailableSpace::MaxContent => None,      // ∞ → single line
                AvailableSpace::MinContent => Some(1.0), // 0 → max wrapping
            };
            let w = known.width.unwrap_or(definite_w.unwrap_or(f32::INFINITY));
            let lines = match definite_w {
                Some(dw) if dw >= 1.0 => (gr.get() / dw).ceil().max(1.0),
                _ => 1.0,
            };
            let rows = lines.max(FLOOR_ROWS);
            Size { width: w, height: known.height.unwrap_or(rows * LINE_H) }
        });

        let mut t = LayoutTree::new();
        let root = t.new_node(); // window

        // The forms page lives inside a vertical scroll view.
        let host = t.new_node();
        t.set_overflow_scroll(host, false);
        t.add_child(root, host);

        // DemoSurface CARD: centers its content (the parent that clipped).
        let card = t.new_node();
        let mut card_s = StyleRules::default();
        card_s.align_items = Some(runtime_shared::AlignItems::Center);
        card_s.justify_content = Some(runtime_shared::JustifyContent::Center);
        t.set_style(card, &card_s);
        t.add_child(host, card);

        // DemoSurfaceContent: the EXACT shipped pattern — fill up to a 480 cap,
        // centered. This `width: 100%` + `max_width` combo is what Taffy
        // under-measured the height of (the bug this test guards).
        let surface = t.new_node();
        let mut surf = StyleRules::default();
        surf.align_items = Some(runtime_shared::AlignItems::Center);
        surf.width = Some(Tokenized::Literal(FwLength::Percent(100.0)));
        surf.max_width = Some(px(480.0));
        t.set_style(surface, &surf);
        t.add_child(card, surface);

        // Stack: the Textarea field + the character counter.
        let stack = t.new_node();
        t.add_child(surface, stack);

        // FieldGroup: align_self stretch overrides the centering parent.
        let group = t.new_node();
        let mut gr_s = StyleRules::default();
        gr_s.align_self = Some(runtime_shared::AlignSelf::Stretch);
        t.set_style(group, &gr_s);
        t.add_child(stack, group);

        let label = t.new_node();
        let mut lr = StyleRules::default();
        lr.height = Some(px(16.0));
        t.set_style(label, &lr);
        t.add_child(group, label);

        // The autosizing text_area chrome container (the Taffy leaf).
        let textarea = t.new_node();
        t.set_measure_fn(textarea, measure.clone());
        t.add_child(group, textarea);

        let helper = t.new_node();
        let mut hr = StyleRules::default();
        hr.height = Some(px(16.0));
        t.set_style(helper, &hr);
        t.add_child(group, helper);

        // The character counter — the element the live bug clipped.
        let counter = t.new_node();
        let mut cr = StyleRules::default();
        cr.height = Some(px(16.0));
        t.set_style(counter, &cr);
        t.add_child(stack, counter);

        let mut out = Vec::new();
        for &run in edits {
            glyph_run.set(run);
            t.mark_dirty(textarea);
            t.compute(root, viewport_w, 5000.0);
            out.push((t.frame_of(surface).height, t.frame_of(stack).height));
        }
        out
    }

    /// Regression for the macOS Bio `text_area` clipping its counter, root-caused
    /// to a Taffy/CSS divergence (NOT macOS-specific): a `width: 100%` +
    /// `max_width` container measures a wrapping child's intrinsic HEIGHT at the
    /// pre-cap percent width (fewer lines → too short), then renders the WIDTH
    /// capped (more lines → taller) — so the ancestor is shorter than its child
    /// and clips the content below. Confirmed live via the robot: the Bio
    /// textarea grew 72→170→184 while DemoSurfaceContent stayed sized to a
    /// 142-px-textarea height, clipping the "N characters" counter.
    ///
    /// `LayoutTree::compute`'s capped-percent-width second pass restores CSS
    /// parity (measure height at the used/capped width). The ancestor must
    /// CONTAIN its child at every growth step, in BOTH a wide window (the cap
    /// binds at 480) and a narrow one (the percent governs) — the latter guards
    /// against a fix that merely MOVES the bug to small viewports.
    #[test]
    fn regression_capped_percent_width_measures_height_at_used_width() {
        // glyph runs: empty, then two growth steps (≈880, then ≈980 chars × 7pt).
        let edits = [0.0, 6160.0, 6860.0];
        for viewport_w in [676.0_f32, 360.0] {
            let r = bio_surface_vs_stack(&edits, viewport_w);
            for (i, (surface, stack)) in r.iter().enumerate() {
                assert!(
                    surface + 0.5 >= *stack,
                    "viewport={viewport_w}, edit #{i}: ancestor surface ({surface}) \
                     must contain its child stack ({stack}) — a shorter parent \
                     clips the content below the text area",
                );
            }
            // It must also TRACK the growth, not freeze at the first measure.
            assert!(
                r.last().unwrap().0 > r.first().unwrap().0 + 1.0,
                "viewport={viewport_w}: surface must grow with the text area: {r:?}",
            );
        }
    }

    #[test]
    fn regression_hoisted_portal_inflates_scroll_extent_but_absolute_content_counts() {
        let mut t = LayoutTree::new();
        let scroll = t.new_node();
        t.set_overflow_scroll(scroll, false);
        let absolute = |height| StyleRules {
            position: Some(FwPosition::Absolute),
            top: Some(px(0.0)),
            height: Some(px(height)),
            ..Default::default()
        };
        let content = t.new_node();
        t.set_style(content, &absolute(180.0));
        t.add_child(scroll, content);
        let portal = t.new_node();
        t.set_style(portal, &absolute(240.0));
        t.add_child(scroll, portal);
        let panel = t.new_node();
        t.set_style(panel, &absolute(320.0));
        t.add_child(portal, panel);
        t.compute(scroll, 100.0, 100.0);
        assert_eq!(t.scroll_content_extent(scroll).1, 320.0);
        t.mark_hoisted_portal(portal);
        assert_eq!(t.scroll_content_extent(scroll).1, 180.0);
    }

    /// Regression: a VERTICAL scroll view's content extent must clip its
    /// CROSS axis to the scroll view's frame — an over-wide child (a
    /// non-wrapping button row, a wide table) must NOT turn it into a
    /// horizontal scroller.
    ///
    /// The bug: the iOS `contentSize` sync took the bounding box of every
    /// descendant frame on BOTH axes, so a child wider than the viewport
    /// drove `contentSize.width` past the bounds → a phantom horizontal
    /// scroll with dead space. [`scroll_content_extent`](LayoutTree::scroll_content_extent)
    /// clips the cross axis (rule 1): the width tracks the 393px frame, not
    /// the 800px child. (Verified load-bearing: a naive max-x/max-y walk
    /// reports 800.)
    #[test]
    fn scroll_content_extent_clips_cross_axis() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let mut rr = StyleRules::default();
        rr.flex_direction = Some(FwFlexDirection::Column);
        t.set_style(root, &rr);

        let scroller = t.new_node();
        t.set_overflow_scroll(scroller, false);
        let mut scr = StyleRules::default();
        scr.flex_direction = Some(FwFlexDirection::Column);
        scr.width = Some(pct(100.0));
        t.set_style(scroller, &scr);

        let wide = t.new_node();
        let mut wr = StyleRules::default();
        wr.width = Some(px(800.0));
        wr.height = Some(px(100.0));
        t.set_style(wide, &wr);

        t.add_child(root, scroller);
        t.add_child(scroller, wide);
        t.compute(root, 393.0, 852.0);

        let (w, h) = t.scroll_content_extent(scroller);
        assert!(
            (w - 393.0).abs() < 1.0,
            "vertical scroll content width must clip to the 393px viewport, \
             got {w} (≈800 == the cross-axis bleed)"
        );
        assert!((h - 100.0).abs() < 1.0, "scroll content height tracks the child, got {h}");
    }

    fn pct(v: f32) -> Tokenized<FwLength> {
        Tokenized::Literal(FwLength::Percent(v))
    }

    /// A two-axis viewport (`ScrollAxis::Both`) bounds ITSELF on both axes
    /// while its content keeps its natural size on both: an 800×1200 grid
    /// inside a 393-wide, 300-tall viewport must stay 800×1200 (neither
    /// the default width clamp nor the viewport's height squeezes it), and
    /// the content extent — what a native backend writes as
    /// `contentSize` / the documentView's size — reports both unclipped.
    /// A one-axis scroller would clip the other axis (see
    /// `scroll_content_extent_clips_cross_axis`).
    #[test]
    fn two_axis_scroll_content_is_unbounded_on_both_axes() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let mut rr = StyleRules::default();
        rr.flex_direction = Some(FwFlexDirection::Column);
        t.set_style(root, &rr);

        let scroller = t.new_node();
        t.set_overflow_scroll_axis(scroller, runtime_shared::ScrollAxis::Both);
        let mut scr = StyleRules::default();
        scr.width = Some(pct(100.0));
        // Cap the viewport the way an author does when short content should
        // hug (`max_height`; a `height` would fix it at 300).
        scr.max_height = Some(px(300.0));
        scr.align_items = Some(runtime_shared::AlignItems::FlexStart);
        t.set_style(scroller, &scr);

        // A row of four 200px columns, 1200 tall — wider AND taller than
        // the viewport, with no explicit width of its own.
        let grid = t.new_node();
        let mut gr = StyleRules::default();
        gr.flex_direction = Some(FwFlexDirection::Row);
        gr.flex_shrink = Some(Tokenized::Literal(0.0));
        t.set_style(grid, &gr);
        for _ in 0..4 {
            let col = t.new_node();
            let mut cr = StyleRules::default();
            cr.width = Some(px(200.0));
            cr.height = Some(px(1200.0));
            t.set_style(col, &cr);
            t.add_child(grid, col);
        }

        t.add_child(root, scroller);
        t.add_child(scroller, grid);
        t.compute(root, 393.0, 852.0);

        let viewport = t.frame_of(scroller);
        assert!((viewport.width - 393.0).abs() < 0.5, "viewport fills its width, got {}", viewport.width);
        assert!(
            (viewport.height - 300.0).abs() < 0.5,
            "viewport is bounded by its max_height, not grown to the content, got {}",
            viewport.height
        );
        let content = t.frame_of(grid);
        assert!(
            (content.width - 800.0).abs() < 0.5,
            "two-axis content keeps its 800px width (no max-width clamp), got {}",
            content.width
        );
        assert!(
            (content.height - 1200.0).abs() < 0.5,
            "two-axis content keeps its 1200px height (no shrink to the viewport), got {}",
            content.height
        );
        let (w, h) = t.scroll_content_extent(scroller);
        assert!((w - 800.0).abs() < 1.0, "extent width unclipped on a two-axis scroller, got {w}");
        assert!((h - 1200.0).abs() < 1.0, "extent height unclipped on a two-axis scroller, got {h}");
    }

    /// Regression (Android `robot-e2e-demo`): a horizontal `scroll_view`
    /// (a tab strip) in a column took the fill seed. In a bounded column
    /// it grew into the leftover height, stretching every tab with it;
    /// inside a content-sized column (a page's body in a vertical
    /// scroller) its zero basis left the column shorter than the content
    /// it laid out, so the rows below overflowed the column — and Android,
    /// whose `ViewGroup`s clip their children, cut them off where no
    /// scroll could reach. Web's `overflow-x` box is content-tall; so is
    /// this one now.
    #[test]
    fn regression_horizontal_scroller_in_a_column_is_content_tall_not_seeded() {
        use runtime_shared::ScrollAxis;
        let fixed = |h: f32| {
            let mut r = StyleRules::default();
            r.height = Some(px(h));
            r
        };
        let layout = |bounded: bool| {
            let mut t = LayoutTree::new();
            let root = t.new_node();
            let mut rs = StyleRules::default();
            rs.width = Some(px(390.0));
            rs.height = Some(px(800.0));
            rs.align_items = Some(runtime_shared::AlignItems::Stretch);
            t.set_style(root, &rs);
            // The body: content-tall, or filling the bounded root.
            let body = t.new_node();
            let mut bs = StyleRules::default();
            bs.flex_direction = Some(FwFlexDirection::Column);
            if bounded {
                bs.flex_grow = Some(Tokenized::Literal(1.0));
            } else {
                bs.flex_shrink = Some(Tokenized::Literal(0.0));
            }
            t.set_style(body, &bs);
            t.add_child(root, body);
            let above = t.new_node();
            t.set_style(above, &fixed(100.0));
            t.add_child(body, above);
            let strip = t.new_node();
            t.set_overflow_scroll_axis(strip, ScrollAxis::Horizontal);
            let mut ss = StyleRules::default();
            ss.flex_direction = Some(FwFlexDirection::Row);
            t.set_style(strip, &ss);
            t.add_child(body, strip);
            for _ in 0..10 {
                let tab = t.new_node();
                let mut tr = fixed(48.0);
                tr.width = Some(px(88.0));
                tr.flex_shrink = Some(Tokenized::Literal(0.0));
                t.set_style(tab, &tr);
                t.add_child(strip, tab);
            }
            let below = t.new_node();
            t.set_style(below, &fixed(48.0));
            t.add_child(body, below);
            t.compute(root, 390.0, 800.0);
            (t.frame_of(body), t.frame_of(strip), t.frame_of(below))
        };
        let (body, strip, below) = layout(false);
        assert_eq!(strip.height, 48.0, "content-tall: {strip:?}");
        assert_eq!(below.height, 48.0, "nothing shrinks: {below:?}");
        assert_eq!(below.y + below.height, body.height, "the body holds its content: {body:?} {below:?}");
        let (_, strip, _) = layout(true);
        assert_eq!(strip.height, 48.0, "no growing into the leftover height: {strip:?}");
        assert_eq!(strip.width, 390.0, "the column stretches it to its width");
    }

    /// `set_overflow_scroll(.., horizontal)` is the one-axis spelling of
    /// [`LayoutTree::set_overflow_scroll_axis`]: each marks exactly the
    /// axes it names, and `Both` marks both.
    #[test]
    fn overflow_scroll_axis_marks_exactly_the_scrolling_axes() {
        use runtime_shared::ScrollAxis;
        for (axis, x, y) in [
            (ScrollAxis::Vertical, false, true),
            (ScrollAxis::Horizontal, true, false),
            (ScrollAxis::Both, true, true),
        ] {
            let mut t = LayoutTree::new();
            let n = t.new_node();
            t.set_overflow_scroll_axis(n, axis);
            let style = t.tree.style(n.0).unwrap();
            assert_eq!(style.overflow.x == taffy::Overflow::Scroll, x, "{axis:?} x");
            assert_eq!(style.overflow.y == taffy::Overflow::Scroll, y, "{axis:?} y");
        }
    }

    /// The table SDK's `scroll_y` mode at the layout level: the author's
    /// `max_height` sits on the styled SURFACE around the scroller, and the
    /// scroller — content-sized (`flex_grow: 0`, `flex_basis: auto`) but
    /// shrinkable, since a scroll node's automatic minimum size is 0 — hugs
    /// a short table and is capped by the surface for a tall one. The
    /// table inside keeps its full height (so there is something to
    /// scroll) and, two-axis, floors at the scroller's width while wide
    /// rows overflow it. `two_axis = false` is the scroll-y-only shape: a
    /// column scroller whose content stretches to its width.
    #[test]
    fn two_axis_table_scroller_hugs_short_content_and_caps_tall_content() {
        fn heights(rows: usize, two_axis: bool) -> (f32, f32, f32) {
            let mut t = LayoutTree::new();
            let root = t.new_node();
            let mut rr = StyleRules::default();
            rr.flex_direction = Some(FwFlexDirection::Column);
            rr.align_items = Some(runtime_shared::AlignItems::FlexStart);
            t.set_style(root, &rr);
            // The styled surface: content-sized, as a table card is.
            let card = t.new_node();
            let mut cr = StyleRules::default();
            cr.width = Some(px(300.0));
            cr.max_height = Some(px(240.0));
            t.set_style(card, &cr);
            t.add_child(root, card);

            let scroller = t.new_node();
            let axis = if two_axis {
                runtime_shared::ScrollAxis::Both
            } else {
                runtime_shared::ScrollAxis::Vertical
            };
            t.set_overflow_scroll_axis(scroller, axis);
            let mut scr = StyleRules::default();
            if two_axis {
                scr.flex_direction = Some(FwFlexDirection::Row);
                scr.align_items = Some(runtime_shared::AlignItems::FlexStart);
            }
            scr.flex_grow = Some(Tokenized::Literal(0.0));
            scr.flex_basis = Some(Tokenized::Literal(FwLength::Auto));
            t.set_style(scroller, &scr);
            t.add_child(card, scroller);

            let surface = t.new_node();
            let mut sr = StyleRules::default();
            if two_axis {
                sr.min_width = Some(pct(100.0));
            }
            sr.flex_shrink = Some(Tokenized::Literal(0.0));
            t.set_style(surface, &sr);
            t.add_child(scroller, surface);
            for _ in 0..rows {
                let row = t.new_node();
                let mut rw = StyleRules::default();
                if two_axis {
                    rw.width = Some(px(500.0));
                }
                rw.height = Some(px(40.0));
                t.set_style(row, &rw);
                t.add_child(surface, row);
            }
            t.compute(root, 393.0, 852.0);
            (
                t.frame_of(scroller).height,
                t.frame_of(surface).height,
                t.frame_of(surface).width,
            )
        }
        for two_axis in [true, false] {
            let (scroller, surface, width) = heights(3, two_axis);
            assert!((scroller - 120.0).abs() < 0.5, "{two_axis}: short table hugs 3 rows, got {scroller}");
            assert!((surface - 120.0).abs() < 0.5, "{two_axis}: short table surface, got {surface}");
            let want_w = if two_axis { 500.0 } else { 300.0 };
            assert!(
                (width - want_w).abs() < 0.5,
                "{two_axis}: content width {want_w} (wide rows overflow two-axis; fill otherwise), got {width}"
            );
            let (scroller, surface, _) = heights(20, two_axis);
            assert!(
                (scroller - 240.0).abs() < 0.5,
                "{two_axis}: tall table's scroller is capped by the surface's max_height, got {scroller}"
            );
            assert!(
                (surface - 800.0).abs() < 0.5,
                "{two_axis}: tall table keeps its 800px so it scrolls, got {surface}"
            );
        }
    }


    /// The table SDK's edge-watch holder: a watched (plain `scroll_x`)
    /// table puts a viewport-measuring view between the bounded surface and
    /// the scroller. Unstyled, a node's automatic minimum size is its
    /// content, so the holder grew to every row and the scroller inside had
    /// nothing to scroll (CrewForge, table 4.0.0: a `scroll_y` plain table
    /// cut its rows off). With `table`'s `edge_watch_holder_rules` —
    /// column, content-sized, shrinkable, `min_*: 0` — the surface's cap
    /// reaches the scroller again.
    #[test]
    fn edge_watch_holder_passes_the_surface_cap() {
        fn scroller_height(styled_holder: bool) -> f32 {
            let mut t = LayoutTree::new();
            let root = t.new_node();
            let mut rr = StyleRules::default();
            rr.flex_direction = Some(FwFlexDirection::Column);
            t.set_style(root, &rr);
            let card = t.new_node();
            let mut cr = StyleRules::default();
            cr.height = Some(px(240.0));
            t.set_style(card, &cr);
            t.add_child(root, card);

            let holder = t.new_node();
            if styled_holder {
                let mut hr = StyleRules::default();
                hr.flex_direction = Some(FwFlexDirection::Column);
                hr.flex_grow = Some(Tokenized::Literal(0.0));
                hr.flex_shrink = Some(Tokenized::Literal(1.0));
                hr.flex_basis = Some(Tokenized::Literal(FwLength::Auto));
                hr.min_height = Some(px(0.0));
                hr.min_width = Some(px(0.0));
                t.set_style(holder, &hr);
            }
            t.add_child(card, holder);

            let scroller = t.new_node();
            t.set_overflow_scroll_axis(scroller, runtime_shared::ScrollAxis::Both);
            let mut scr = StyleRules::default();
            scr.flex_direction = Some(FwFlexDirection::Row);
            scr.align_items = Some(runtime_shared::AlignItems::FlexStart);
            scr.flex_grow = Some(Tokenized::Literal(0.0));
            scr.flex_basis = Some(Tokenized::Literal(FwLength::Auto));
            t.set_style(scroller, &scr);
            t.add_child(holder, scroller);

            let content = t.new_node();
            let mut sr = StyleRules::default();
            sr.flex_shrink = Some(Tokenized::Literal(0.0));
            t.set_style(content, &sr);
            t.add_child(scroller, content);
            for _ in 0..20 {
                let row = t.new_node();
                let mut rw = StyleRules::default();
                rw.height = Some(px(40.0));
                rw.width = Some(px(300.0));
                t.set_style(row, &rw);
                t.add_child(content, row);
            }
            t.compute(root, 393.0, 852.0);
            t.frame_of(scroller).height
        }
        let capped = scroller_height(true);
        assert!((capped - 240.0).abs() < 0.5, "styled holder: the scroller is capped at 240, got {capped}");
        let uncapped = scroller_height(false);
        assert!(uncapped > 700.0, "an unstyled holder grows to its 800px of rows: got {uncapped}");
    }

    /// Regression: the idea-ui `Modal`'s safe-area handling relies on two
    /// Taffy behaviors that must not silently change under an engine upgrade.
    ///
    /// The Modal pads its fullscreen centering container by the platform
    /// safe-area insets so the card centers within the SAFE rect (not the
    /// full window) — required because the insets are asymmetric (top notch ≠
    /// bottom home-indicator), so centering in the full window would leave the
    /// card under the larger inset. The dimming backdrop is a sibling with
    /// `position:absolute; inset:0`, and it must STILL fill the whole window
    /// (an absolute child resolves against its parent's padding box, which
    /// includes the padding region) — otherwise the notch/home-indicator
    /// strips wouldn't be dimmed.
    ///
    /// This pins both: backdrop == full window, and the card sits entirely
    /// inside the safe rect under realistic asymmetric insets.
    #[test]
    fn regression_modal_safe_area_backdrop_fullbleed_card_centered_in_safe_rect() {
        // iPhone-class viewport with a Dynamic Island (top) and home
        // indicator (bottom).
        let (vw, vh) = (393.0_f32, 852.0_f32);
        let (top, bottom) = (59.0_f32, 34.0_f32);
        let (card_w, card_h) = (300.0_f32, 200.0_f32);

        let mut t = LayoutTree::new();
        let root = t.new_node();

        // Centering container: fills the window, padded by the insets,
        // centers its in-flow child.
        let container = t.new_node();
        let mut cr = StyleRules::default();
        cr.width = Some(pct(100.0));
        cr.height = Some(pct(100.0));
        cr.padding_top = Some(px(top));
        cr.padding_bottom = Some(px(bottom));
        cr.align_items = Some(FwAlignItems::Center);
        cr.justify_content = Some(FwJustifyContent::Center);
        t.set_style(container, &cr);

        // Backdrop: absolute, inset 0 (sibling of the card, painted behind).
        let backdrop = t.new_node();
        let mut br = StyleRules::default();
        br.position = Some(FwPosition::Absolute);
        br.top = Some(px(0.0));
        br.left = Some(px(0.0));
        br.right = Some(px(0.0));
        br.bottom = Some(px(0.0));
        t.set_style(backdrop, &br);

        // Card: a fixed size standing in for the content-sized surface.
        let card = t.new_node();
        let mut kr = StyleRules::default();
        kr.width = Some(px(card_w));
        kr.height = Some(px(card_h));
        t.set_style(card, &kr);

        t.add_child(root, container);
        t.add_child(container, backdrop);
        t.add_child(container, card);
        t.compute(root, vw, vh);

        // Backdrop fills the WHOLE window despite the container padding.
        let bd = t.frame_of(backdrop);
        assert!(
            bd.x.abs() < 0.5
                && bd.y.abs() < 0.5
                && (bd.width - vw).abs() < 0.5
                && (bd.height - vh).abs() < 0.5,
            "backdrop must stay full-bleed (the scrim dims the whole window, \
             notch + home-indicator included), got {bd:?}"
        );

        // Card sits entirely within the safe rect [top, vh - bottom].
        let c = t.frame_of(card);
        assert!(
            c.y >= top - 0.5,
            "card top {} must clear the top inset {top}",
            c.y
        );
        assert!(
            c.y + c.height <= vh - bottom + 0.5,
            "card bottom {} must clear the bottom inset (safe edge {})",
            c.y + c.height,
            vh - bottom
        );
    }

    /// Regression: `remove_child` must NOT panic when `child` isn't
    /// actually a child of `parent`.
    ///
    /// The Modal-dismiss crash (iOS + Android): a `Modal` lowers to a
    /// `PortalPrim` item, which the backends register as an orphan Taffy
    /// ROOT (`insert`/`insert_at` deliberately skip wiring a portal as a
    /// child of its surrounding parent). When `if open { Modal }` flips
    /// false, the anchorless spliced-`when` unmount calls
    /// `Host::remove_child(parent, portal)` → `LayoutTree::remove_child`.
    /// Taffy's `remove_child` does `children.position(..).unwrap()` and
    /// panics because the portal isn't in `parent`'s child list; on the
    /// backend's non-unwinding FFI boundary that panic aborts the process
    /// ("panic in a function that cannot unwind" → SIGABRT). A non-child
    /// removal must be a no-op.
    #[test]
    fn regression_remove_child_ignores_non_child_no_panic() {
        let mut t = LayoutTree::new();
        let parent = t.new_node();
        let orphan = t.new_node(); // never added as a child of `parent`

        // Without the membership guard this aborts inside taffy's
        // `remove_child` (`called Option::unwrap() on a None value`).
        t.remove_child(parent, orphan);
        assert_eq!(
            t.children_of(parent).len(),
            0,
            "removing a non-child leaves the parent's child set untouched"
        );

        // A genuine child is still removed (the fix doesn't break the
        // normal path).
        let real_child = t.new_node();
        t.add_child(parent, real_child);
        assert_eq!(t.children_of(parent).len(), 1);
        t.remove_child(parent, real_child);
        assert_eq!(
            t.children_of(parent).len(),
            0,
            "a real child is detached as before"
        );
    }

    /// Reproduces the welcome example's sun-glare wrapper layout
    /// to verify Taffy resolves width from height + aspect_ratio
    /// for an absolutely-positioned child.
    ///
    /// Setup: page (100% × 100%, relative) → wrapper (abs, top:0,
    /// right:0, height: 60%, aspect_ratio: 1.0). With viewport
    /// 390 × 844, the wrapper's height should be 506.4 and width
    /// should also be 506.4 (from aspect_ratio).
    #[test]
    fn aspect_ratio_resolves_width_from_height_pct_on_abs_child() {
        let mut t = LayoutTree::new();

        let page = t.new_node();
        let mut page_rules = StyleRules::default();
        page_rules.position = Some(FwPosition::Relative);
        page_rules.width = Some(pct(100.0));
        page_rules.height = Some(pct(100.0));
        t.set_style(page, &page_rules);

        let wrapper = t.new_node();
        let mut wrapper_rules = StyleRules::default();
        wrapper_rules.position = Some(FwPosition::Absolute);
        wrapper_rules.top = Some(px(0.0));
        wrapper_rules.right = Some(px(0.0));
        wrapper_rules.height = Some(pct(60.0));
        wrapper_rules.aspect_ratio = Some(1.0);
        t.set_style(wrapper, &wrapper_rules);
        t.add_child(page, wrapper);

        t.compute(page, 390.0, 844.0);

        let pf = t.frame_of(page);
        let wf = t.frame_of(wrapper);
        eprintln!("page  : {:?}", pf);
        eprintln!("wrap  : {:?}", wf);

        let expected = 844.0 * 0.6;
        assert!(
            (wf.height - expected).abs() < 0.5,
            "wrapper height {} should be ~{}",
            wf.height,
            expected
        );
        assert!(
            (wf.width - expected).abs() < 0.5,
            "wrapper width {} should be ~{} (resolved from height via aspect_ratio)",
            wf.width,
            expected
        );
    }

    /// Regression: a node that was laid out as a ROOT (viewport-filled)
    /// and is later reparented as a child must NOT keep the baked-in
    /// viewport width — it should revert to flex/stretch sizing under
    /// its new parent.
    ///
    /// Mirrors the iOS runtime-server drawer bug: dev-client builds the
    /// sidebar "holder" as a standalone Taffy root (auto_width); the
    /// first layout pass computes it at viewport width and bakes
    /// `Length(viewport)` into its style; then the drawer handler adopts
    /// the holder as a child of a 280pt sidebar wrapper. The holder kept
    /// its 393pt root width and rendered full-bleed past the panel;
    /// `add_child` must revert the baked viewport width to `Auto` so the
    /// holder stretches to the 280pt wrapper.
    #[test]
    fn regression_reparented_root_drops_baked_viewport_width() {
        let mut t = LayoutTree::new();

        // Holder: a fresh node (no author width → auto_width) laid out
        // ONCE as a root against the full viewport. This bakes
        // Length(393) into its style — exactly what dev-client's
        // standalone `create_view` + first layout pass does.
        let holder = t.new_node();
        t.compute(holder, 393.0, 852.0);
        assert!(
            (t.frame_of(holder).width - 393.0).abs() < 0.5,
            "holder as a root should fill the viewport width (393), got {}",
            t.frame_of(holder).width
        );

        // Wrapper: explicit 280pt width, column flow, stretch children
        // (the iOS drawer's sidebar wrapper). Adopt the holder as its
        // child — this is the reparent that must drop the baked 393.
        let wrapper = t.new_node();
        let mut wrapper_rules = StyleRules::default();
        wrapper_rules.width = Some(px(280.0));
        wrapper_rules.height = Some(pct(100.0));
        wrapper_rules.flex_direction = Some(FwFlexDirection::Column);
        t.set_style(wrapper, &wrapper_rules);
        t.add_child(wrapper, holder);

        t.compute(wrapper, 393.0, 852.0);

        let wf = t.frame_of(wrapper);
        let hf = t.frame_of(holder);
        assert!(
            (wf.width - 280.0).abs() < 0.5,
            "wrapper should be its explicit 280pt, got {}",
            wf.width
        );
        assert!(
            (hf.width - 280.0).abs() < 0.5,
            "reparented holder should stretch to the 280pt wrapper, not \
             keep its baked 393pt root width — got {}",
            hf.width
        );
    }

    /// Regression for the Android portal view-overlay: a viewport portal
    /// is a full-bleed overlay registered as a fresh Taffy ROOT (both
    /// axes `Auto` → viewport-filled by `compute`), and the idea-ui
    /// `Modal` centers its card with a `width:100% height:100%`
    /// flex-center wrapper (`justify/align center`) holding the card.
    ///
    /// With a full-bleed overlay there is NO window gravity and NO
    /// root-wrap — centering must be pure flex inside the viewport-filled
    /// overlay. This test asserts that without any `set_root_axes_wrap`
    /// the overlay fills the viewport AND a fixed-size card centers
    /// inside it. If a future change reintroduces root-wrap for portals,
    /// the overlay would collapse to the card's size and the card would
    /// land top-left — this test catches that.
    #[test]
    fn regression_android_portal_overlay_centers_card_without_root_wrap() {
        let mut t = LayoutTree::new();
        let (vw, vh) = (393.0_f32, 852.0_f32);

        // Overlay: a fresh root (auto on both axes, NO set_root_axes_wrap).
        let overlay = t.new_node();

        // Flex-center wrapper: 100% × 100%, center on both axes. This is
        // the idea-ui Modal's content wrapper.
        let wrapper = t.new_node();
        let mut wrapper_rules = StyleRules::default();
        wrapper_rules.width = Some(pct(100.0));
        wrapper_rules.height = Some(pct(100.0));
        wrapper_rules.justify_content = Some(FwJustifyContent::Center);
        wrapper_rules.align_items = Some(FwAlignItems::Center);
        t.set_style(wrapper, &wrapper_rules);
        t.add_child(overlay, wrapper);

        // Card: a fixed 300 × 200 box (the modal surface).
        let card = t.new_node();
        let mut card_rules = StyleRules::default();
        card_rules.width = Some(px(300.0));
        card_rules.height = Some(px(200.0));
        t.set_style(card, &card_rules);
        t.add_child(wrapper, card);

        t.compute(overlay, vw, vh);

        let of = t.frame_of(overlay);
        let cf = t.frame_of(card);

        // 1. The overlay fills the viewport (root auto-fill still applies
        //    — no root-wrap collapsed it to the card).
        assert!(
            (of.width - vw).abs() < 0.5 && (of.height - vh).abs() < 0.5,
            "overlay root should fill the viewport {vw}x{vh}, got {}x{}",
            of.width,
            of.height
        );

        // 2. The card is centered by flex (NOT pinned top-left). Center
        //    x = (393-300)/2 = 46.5, center y = (852-200)/2 = 326.
        let expected_x = (vw - 300.0) / 2.0;
        let expected_y = (vh - 200.0) / 2.0;
        // Tolerance 1.0: Taffy rounds frames to the pixel grid, so the
        // 46.5 center lands at 47 — still centered, not top-left (0).
        assert!(
            (cf.x - expected_x).abs() < 1.0 && (cf.y - expected_y).abs() < 1.0,
            "card should center at ({expected_x}, {expected_y}) via flex, \
             got ({}, {}) — a top-left landing means the overlay collapsed \
             (root-wrap reintroduced) or the wrapper didn't fill",
            cf.x,
            cf.y
        );
    }

    /// Regression: a native scroll view whose content is parented as a
    /// Taffy CHILD of the scroll node (the Android ScrollView shape: outer
    /// node → inner FrameLayout child → content) must mark the scroll node
    /// `overflow: scroll`, or the scroll node grows to its content height
    /// and there is nothing to scroll.
    ///
    /// The bug ("I can't scroll the sidebar" on Android): the outer scroll
    /// node is a `flex_grow:1 / flex_basis:0` child of a bounded panel, so
    /// it *should* fill the panel and let its tall content overflow. But a
    /// flex item's automatic minimum size is its `min-content` — and the
    /// content (the inner + its children) is 800px tall — so flexbox cannot
    /// shrink the outer below 800. The outer grows to 800, ends up exactly
    /// as tall as its content, and the native ScrollView has zero scrollable
    /// overflow. Marking the outer `overflow:scroll` suppresses the
    /// automatic-minimum-size floor (CSS rule), letting the parent bound the
    /// outer to the panel height while the content overflows — exactly what
    /// makes a ScrollView scroll. This is why macOS/terminal call
    /// `set_overflow_scroll`; Android (which also parents content under the
    /// scroll node) needs it for the same reason.
    #[test]
    fn regression_scroll_node_bounded_by_overflow_scroll_not_content() {
        let panel_h = 300.0_f32;
        let child_h = 200.0_f32;
        let n_children = 4; // 4 * 200 = 800 content, well past the 300 panel

        // Build panel(fixed 300, Column) → outer scroll node
        // (flex_grow:1, flex_basis:0) → inner(Column) → N fixed children.
        // When `overflow_scroll` is true, mark the outer as a scroll node.
        // Returns the outer scroll node's computed height.
        let outer_height = |overflow_scroll: bool| -> f32 {
            let mut t = LayoutTree::new();

            let panel = t.new_node();
            let mut panel_rules = StyleRules::default();
            panel_rules.width = Some(px(260.0));
            panel_rules.height = Some(px(panel_h)); // bounded viewport
            panel_rules.flex_direction = Some(FwFlexDirection::Column);
            t.set_style(panel, &panel_rules);

            let outer = t.new_node();
            let mut outer_rules = StyleRules::default();
            outer_rules.flex_grow = Some(Tokenized::Literal(1.0));
            outer_rules.flex_basis = Some(px(0.0));
            outer_rules.flex_direction = Some(FwFlexDirection::Column);
            t.set_style(outer, &outer_rules);
            if overflow_scroll {
                t.set_overflow_scroll(outer, false);
            }
            t.add_child(panel, outer);

            let inner = t.new_node();
            let mut inner_rules = StyleRules::default();
            inner_rules.flex_direction = Some(FwFlexDirection::Column);
            inner_rules.align_items = Some(FwAlignItems::Stretch);
            t.set_style(inner, &inner_rules);
            t.add_child(outer, inner);

            for _ in 0..n_children {
                let child = t.new_node();
                let mut child_rules = StyleRules::default();
                child_rules.height = Some(px(child_h));
                child_rules.flex_shrink = Some(Tokenized::Literal(0.0));
                t.set_style(child, &child_rules);
                t.add_child(inner, child);
            }

            t.compute(panel, 260.0, panel_h);
            t.frame_of(outer).height
        };

        // The fix: overflow:scroll bounds the outer to the panel so its
        // content overflows and the ScrollView can scroll.
        let bounded = outer_height(true);
        assert!(
            (bounded - panel_h).abs() < 1.0,
            "outer scroll node with overflow:scroll should stay bounded to \
             the {panel_h} panel (content overflows → ScrollView scrolls), \
             got {bounded}"
        );

        // The bug: without overflow:scroll the outer's auto-min-size = its
        // 800px content, so it grows to content and there's nothing to
        // scroll. Documents what the fix prevents.
        let grown = outer_height(false);
        let content_h = child_h * n_children as f32; // 800
        assert!(
            (grown - content_h).abs() < 1.0,
            "outer scroll node WITHOUT overflow:scroll grows to its {content_h} \
             content (the bug: scroll node == content height, no overflow to \
             scroll), got {grown}"
        );
    }

    // -----------------------------------------------------------------
    // Default `max-width: 100%` cross-axis clamp (web-parity wrap) +
    // its exemptions.
    // -----------------------------------------------------------------

    /// Simulates a UILabel/TextView measure_fn: at a finite available
    /// width the text wraps (width = avail, height grows by line); at
    /// `MaxContent`/unbounded it reports its single-line width;
    /// `MinContent` reports the longest word.
    fn text_measure(single_line: f32, longest_word: f32, line_h: f32) -> MeasureFn {
        Rc::new(move |known, avail| {
            if let Some(w) = known.width {
                let lines = if w >= single_line { 1.0 } else { (single_line / w).ceil() };
                return Size { width: w, height: known.height.unwrap_or(lines * line_h) };
            }
            let avail_w = match avail.width {
                AvailableSpace::Definite(w) => w,
                AvailableSpace::MaxContent => f32::INFINITY,
                AvailableSpace::MinContent => longest_word,
            };
            if !avail_w.is_finite() || avail_w >= single_line {
                return Size { width: single_line, height: line_h };
            }
            let w = avail_w.max(longest_word);
            let lines = (single_line / w).ceil();
            Size { width: w, height: lines * line_h }
        })
    }

    /// Regression for the native-only, web-clean overflow bug: an
    /// un-stretched flex ROW (circle + long text) inside a bounded card.
    /// Web bounds the row to the card and wraps the text; native (Taffy)
    /// used to size the row to single-line max-content (376px) and run
    /// the text off the right edge of the 300px card.
    ///
    /// The default `max-width: 100%` clamp makes the row stay within the
    /// card and the text wrap — without the author writing `width: 100%`
    /// + `flex: 1` + `min-width: 0` by hand.
    #[test]
    fn regression_unstretched_flex_row_wraps_text_to_parent_width() {
        let mut t = LayoutTree::new();
        let card = t.new_node(); // 300-wide viewport

        // Pill: column whose `align-items: flex-start` removes the
        // cross-axis stretch — the exact shape that triggered the bug.
        let pill = t.new_node();
        let mut pr = StyleRules::default();
        pr.flex_direction = Some(FwFlexDirection::Column);
        pr.align_items = Some(runtime_shared::AlignItems::FlexStart);
        t.set_style(pill, &pr);

        let row = t.new_node();
        let mut rr = StyleRules::default();
        rr.flex_direction = Some(FwFlexDirection::Row);
        rr.align_items = Some(runtime_shared::AlignItems::Center);
        t.set_style(row, &rr);

        let circle = t.new_node();
        let mut cr = StyleRules::default();
        cr.width = Some(px(26.0));
        cr.height = Some(px(26.0));
        t.set_style(circle, &cr);

        let label = t.new_node();
        t.set_measure_fn(label, text_measure(350.0, 80.0, 20.0));

        t.add_child(card, pill);
        t.add_child(pill, row);
        t.add_child(row, circle);
        t.add_child(row, label);
        t.compute(card, 300.0, 800.0);

        let row_f = t.frame_of(row);
        let label_f = t.frame_of(label);
        assert!(
            row_f.width <= 300.5,
            "row must stay within the 300px card (was 376 single-line overflow), got {}",
            row_f.width
        );
        assert!(
            label_f.x + label_f.width <= 300.5,
            "label must not run past the card's right edge, ends at {}",
            label_f.x + label_f.width
        );
        assert!(
            label_f.height >= 39.0,
            "label must have wrapped to 2 lines (~40px), got height {}",
            label_f.height
        );
    }

    /// Regression (the "#1005 pushed out of the cell" report): a one-line,
    /// truncating name next to an employee number in a fixed-width row. A
    /// single-line label measures its whole text as its minimum width, so
    /// the name couldn't shrink and pushed the number out of the cell.
    /// `max_lines` makes it shrink like CSS `overflow: hidden` (automatic
    /// minimum 0); the platform label then truncates it with "…".
    #[test]
    fn regression_a_truncating_text_shrinks_so_its_neighbour_fits() {
        let mut t = LayoutTree::new();
        let cell = t.new_node();
        let row = t.new_node();
        let mut rr = StyleRules::default();
        rr.flex_direction = Some(FwFlexDirection::Row);
        t.set_style(row, &rr);

        // A one-line label: every measurement is its single line (400).
        let name = t.new_node();
        t.set_measure_fn(name, Rc::new(|known: Size<Option<f32>>, _avail| Size {
            width: known.width.unwrap_or(400.0),
            height: known.height.unwrap_or(20.0),
        }));
        let mut nr = StyleRules::default();
        nr.max_lines = Some(1);
        t.set_style(name, &nr);

        let number = t.new_node();
        let mut num = StyleRules::default();
        num.width = Some(px(60.0));
        num.height = Some(px(20.0));
        num.flex_shrink = Some(Tokenized::Literal(0.0));
        t.set_style(number, &num);

        t.add_child(cell, row);
        t.add_child(row, name);
        t.add_child(row, number);
        t.compute(cell, 300.0, 800.0);

        let (name_f, number_f) = (t.frame_of(name), t.frame_of(number));
        assert!((name_f.width - 240.0).abs() < 0.5, "the name shrinks to what's left, got {}", name_f.width);
        assert!(number_f.x + number_f.width <= 300.5, "the number stays in the cell, ends at {}", number_f.x + number_f.width);

        // Lifting the limit restores the content minimum: the bug's shape.
        t.set_style(name, &StyleRules::default());
        t.compute(cell, 300.0, 800.0);
        let number_f = t.frame_of(number);
        assert!(number_f.x + number_f.width > 300.5, "without a limit the name keeps its width and the number overflows");
    }

    /// Exemption: a node with an explicit `width` larger than its parent
    /// keeps that width (the clamp would otherwise shrink a 600px
    /// carousel track to its 300px parent). The author owns the size.
    #[test]
    fn max_width_default_exempts_explicit_wide_width() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let wide = t.new_node();
        let mut wr = StyleRules::default();
        wr.width = Some(px(600.0));
        wr.height = Some(px(40.0));
        t.set_style(wide, &wr);
        t.add_child(root, wide);
        t.compute(root, 300.0, 800.0);
        assert!(
            (t.frame_of(wide).width - 600.0).abs() < 0.5,
            "explicit width:600 must NOT be clamped to the 300px parent, got {}",
            t.frame_of(wide).width
        );
    }

    /// Exemption: horizontal-scroll content may exceed its viewport so
    /// it can scroll. A `set_overflow_scroll(.., horizontal: true)`
    /// node's children opt out of the clamp.
    #[test]
    fn max_width_default_exempts_horizontal_scroll_content() {
        let mut t = LayoutTree::new();
        let root = t.new_node();

        let scroller = t.new_node();
        t.set_overflow_scroll(scroller, true); // horizontal viewport
        // Don't stretch the content to the viewport, so its own
        // content-based width is what's under test.
        let mut sr = StyleRules::default();
        sr.align_items = Some(runtime_shared::AlignItems::FlexStart);
        t.set_style(scroller, &sr);

        // Content track: a row of two 200px items → wants 400px, wider
        // than the 300px viewport.
        let track = t.new_node();
        let mut tr = StyleRules::default();
        tr.flex_direction = Some(FwFlexDirection::Row);
        t.set_style(track, &tr);
        for _ in 0..2 {
            let item = t.new_node();
            let mut ir = StyleRules::default();
            ir.width = Some(px(200.0));
            ir.height = Some(px(50.0));
            t.set_style(item, &ir);
            t.add_child(track, item);
        }

        t.add_child(root, scroller);
        t.add_child(scroller, track); // exempts `track` from the clamp
        t.compute(root, 300.0, 800.0);

        assert!(
            (t.frame_of(track).width - 400.0).abs() < 0.5,
            "horizontal-scroll content must keep its 400px content width \
             (not clamp to the 300px viewport), got {}",
            t.frame_of(track).width
        );
    }

    /// Exemption: a stretched child with negative side margins reaches past
    /// its parent's content box, as on the web — a 300px parent padded 16 a
    /// side holds a 268px content box, and a child with `margin: 0 -16`
    /// comes out 300px wide at x=0, not 268px at x=0 with a 32px band on
    /// the right.
    #[test]
    fn max_width_default_exempts_negative_side_margins() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let mut rr = StyleRules::default();
        rr.padding_left = Some(px(16.0));
        rr.padding_right = Some(px(16.0));
        t.set_style(root, &rr);
        let bleed = t.new_node();
        let mut br = StyleRules::default();
        br.margin_left = Some(px(-16.0));
        br.margin_right = Some(px(-16.0));
        br.height = Some(px(40.0));
        t.set_style(bleed, &br);
        t.add_child(root, bleed);
        t.compute(root, 300.0, 800.0);
        let f = t.frame_of(bleed);
        assert!(
            f.x.abs() < 0.5 && (f.width - 300.0).abs() < 0.5,
            "a child pulled out through both gutters spans the parent's whole 300px, got x={} width={}",
            f.x,
            f.width
        );
    }

    /// A row `width` wide holding one auto-width child that wraps a fixed
    /// 160px box, with the child's `flex_shrink` and the row's direction
    /// set by the caller. Returns the child's laid-out width.
    fn unshrinkable_child_width(direction: FwFlexDirection, shrink: f32, style_parent_last: bool) -> f32 {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let row = t.new_node();
        let mut rr = StyleRules::default();
        rr.flex_direction = Some(direction);
        rr.flex_wrap = Some(FwFlexWrap::Wrap);
        rr.width = Some(px(100.0));
        let child = t.new_node();
        let mut cr = StyleRules::default();
        cr.flex_shrink = Some(runtime_shared::Tokenized::Literal(shrink));
        t.set_style(child, &cr);
        let inner = t.new_node();
        let mut ir = StyleRules::default();
        ir.width = Some(px(160.0));
        ir.height = Some(px(28.0));
        t.set_style(inner, &ir);
        t.add_child(child, inner);
        if !style_parent_last {
            t.set_style(row, &rr);
        }
        t.add_child(row, child);
        // `view` attaches children before the parent's own style.
        if style_parent_last {
            t.set_style(row, &rr);
        }
        t.add_child(root, row);
        t.compute(root, 300.0, 800.0);
        t.frame_of(child).width
    }

    /// Regression: an unshrinkable item in a wrapping row keeps its own
    /// width, as in CSS. The default clamp capped it at the row's width, so
    /// a 160px pill wrapped onto a 100px row's second line came out 100px
    /// wide — and a row measuring its pills to decide what fits read a
    /// width that depended on the limit it had just set, and never settled.
    #[test]
    fn regression_unshrinkable_item_in_a_row_keeps_its_width() {
        for parent_last in [false, true] {
            let w = unshrinkable_child_width(FwFlexDirection::Row, 0.0, parent_last);
            assert!(
                (w - 160.0).abs() < 0.5,
                "a flex_shrink: 0 item in a 100px row is its own 160px (parent styled last: {parent_last}), got {w}"
            );
        }
    }

    /// The exemption is for the row's main axis only: a shrinkable item in
    /// a row, and an unshrinkable one in a column (where width is the
    /// cross axis and CSS fits it to the parent), stay clamped.
    #[test]
    fn max_width_default_still_clamps_shrinkable_and_column_items() {
        let w = unshrinkable_child_width(FwFlexDirection::Row, 1.0, false);
        assert!((w - 100.0).abs() < 0.5, "a shrinkable item fits the 100px row, got {w}");
        let w = unshrinkable_child_width(FwFlexDirection::Column, 0.0, false);
        assert!((w - 100.0).abs() < 0.5, "an unshrinkable item in a column fits the 100px parent, got {w}");
    }

    /// Regression: a label restyled from regular to semibold kept its
    /// regular width — the weight moves the glyphs, not the Taffy `Style`,
    /// so the cached measurement stood and the bolder text wrapped its last
    /// word onto a clipped second line (an iOS sidebar's active row read
    /// "Cost" for "Cost items").
    #[test]
    fn regression_font_change_remeasures_the_leaf() {
        use std::cell::Cell;
        use std::rc::Rc;
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let mut row = StyleRules::default();
        row.flex_direction = Some(FwFlexDirection::Row);
        row.align_items = Some(runtime_shared::AlignItems::FlexStart);
        t.set_style(root, &row);
        let label = t.new_node();
        // Stands in for the backend label, which measures in its current font.
        let glyphs = Rc::new(Cell::new(70.0_f32));
        let read = glyphs.clone();
        t.set_measure_fn(label, Rc::new(move |_, _| Size { width: read.get(), height: 17.0 }));
        let mut regular = StyleRules::default();
        regular.font_weight = Some(runtime_shared::FontWeight::Normal);
        t.set_style(label, &regular);
        t.add_child(root, label);
        t.compute(root, 300.0, 100.0);
        assert!((t.frame_of(label).width - 70.0).abs() < 0.5);

        let mut semibold = regular.clone();
        semibold.font_weight = Some(runtime_shared::FontWeight::SemiBold);
        glyphs.set(74.0);
        assert!(t.set_style(label, &semibold), "a font change reports a change");
        t.compute(root, 300.0, 100.0);
        let w = t.frame_of(label).width;
        assert!((w - 74.0).abs() < 0.5, "the semibold label is re-measured, got {w}");

        // A paint-only restyle (a hover tint) still leaves layout alone.
        let mut tinted = semibold.clone();
        tinted.color = Some(runtime_shared::Color("#ff0000".into()).into());
        assert!(!t.set_style(label, &tinted), "a colour change is not a layout change");
    }

    /// Regression (#2835, seen on the iOS Simulator and Android emulator):
    /// an unstyled label is measured for its whole life with no style, and
    /// gets its first style only when the OS text size changes. That first
    /// apply was treated as a new node's (record, don't invalidate), so the
    /// label drew at the new size inside its old, clipping frame.
    #[test]
    fn regression_a_measured_nodes_first_style_remeasures_it() {
        use std::cell::Cell;
        use std::rc::Rc;
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let mut col = StyleRules::default();
        col.align_items = Some(runtime_shared::AlignItems::FlexStart);
        t.set_style(root, &col);
        let label = t.new_node();
        let font = Rc::new(Cell::new(17.0_f32));
        let read = font.clone();
        t.set_measure_fn(label, Rc::new(move |_, _| Size { width: read.get() * 3.0, height: read.get() * 1.2 }));
        t.add_child(root, label);
        t.compute(root, 300.0, 300.0);
        assert!((t.frame_of(label).height - 20.4).abs() < 0.5);

        // First style ever: a font size, the label's font grows with it.
        let mut scaled = StyleRules::default();
        scaled.font_size = Some(px(34.0));
        font.set(34.0);
        t.set_author_style(label, &scaled);
        t.compute(root, 300.0, 300.0);
        let h = t.frame_of(label).height;
        assert!((h - 40.8).abs() < 0.5, "the first style re-measures the label, got {h}");
    }

    /// A text-size change reaches layout: the vocabulary re-applies a
    /// label's rules scaled for the new setting
    /// (`runtime_shared::text_scale::scale_text_rules`), the effective
    /// size is in the measured leaf's key, so the label is re-measured and
    /// the row around it grows. Without the size in the key the label
    /// would keep its 1× measurement and clip its bigger glyphs.
    #[test]
    fn regression_text_scale_change_remeasures() {
        use runtime_shared::text_scale::{scale_text_rules, TextNode, TextScaler, TextScaling};
        use std::cell::Cell;
        use std::rc::Rc;
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let mut row = StyleRules::default();
        row.flex_direction = Some(FwFlexDirection::Row);
        row.align_items = Some(runtime_shared::AlignItems::FlexStart);
        t.set_style(root, &row);
        let label = t.new_node();
        // Stands in for the backend label: it measures in its current
        // font, 4px of width per px of font size.
        let font = Rc::new(Cell::new(15.0_f32));
        let read = font.clone();
        t.set_measure_fn(label, Rc::new(move |_, _| Size { width: read.get() * 4.0, height: read.get() * 1.4 }));
        let mut designed = StyleRules::default();
        designed.font_size = Some(px(15.0));
        t.set_style(label, &designed);
        t.add_child(root, label);
        t.compute(root, 300.0, 200.0);
        assert!((t.frame_of(label).width - 60.0).abs() < 0.5);

        let scaled = scale_text_rules(&designed, &TextScaler::linear(2.0), &TextScaling::follow(), 16.0, TextNode::Any)
            .expect("2x scales a 15px label");
        font.set(30.0);
        assert!(t.set_style(label, &scaled), "a scaled font size is a layout change");
        t.compute(root, 300.0, 200.0);
        let f = t.frame_of(label);
        assert!((f.width - 120.0).abs() < 0.5 && (f.height - 42.0).abs() < 0.5, "re-measured at 30px: {f:?}");
        assert!(t.frame_of(root).height >= 42.0 - 0.5, "the parent grows with it");
    }

    /// The author-set `max_width` still wins over the default clamp:
    /// setting `max_width: 500` on a node inside a 300px parent must
    /// produce a 500px cap, not the 300px default — proving the default
    /// is released (not merely widened) when the author opts in.
    #[test]
    fn author_max_width_overrides_default_clamp() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let child = t.new_node();
        let mut cr = StyleRules::default();
        cr.max_width = Some(px(500.0));
        cr.width = Some(px(800.0)); // wants 800, capped by max_width 500
        t.set_style(child, &cr);
        t.add_child(root, child);
        t.compute(root, 300.0, 800.0);
        assert!(
            (t.frame_of(child).width - 500.0).abs() < 0.5,
            "author max_width:500 must win over the 100% default clamp, got {}",
            t.frame_of(child).width
        );
    }

    /// Regression: a single-axis scroller (e.g. the codeblock external) must
    /// report ~0 for its MIN-content size — it scrolls, so it can shrink to
    /// nothing. Reporting its full CONTENT width for the MinContent query floors
    /// every flex ancestor at that width (Taffy's flex `min-width:auto`), so a
    /// navigator outlet couldn't shrink to its allotment and the page overflowed
    /// the window — the macOS "screen renders too wide until you resize" bug
    /// (only pages WITH a wide codeblock hit it; resize re-queried with a
    /// Definite width and it fit). Pins the layout principle behind the backends'
    /// `install_external_content_measure` fix (the ObjC `cellSizeForBounds`
    /// measure itself needs a live cell, so can't be unit-tested directly).
    #[test]
    fn scroller_min_content_zero_lets_flex_outlet_shrink() {
        use std::rc::Rc;
        // Content wider than the outlet's flex allotment (1024 - 252 = 772).
        const CONTENT_W: f32 = 900.0;

        // Build Row[ sidebar(fixed 252, no shrink), outlet(grow 1, basis 0) ]
        // → scroller(measure fn). `min_content_w` is the value under test.
        let outlet_width = |min_content_w: f32| -> f32 {
            let mut t = LayoutTree::new();
            let root = t.new_node();
            let mut rr = StyleRules::default();
            rr.flex_direction = Some(FwFlexDirection::Row);
            t.set_style(root, &rr);

            let sidebar = t.new_node();
            let mut sr = StyleRules::default();
            sr.width = Some(px(252.0));
            sr.flex_shrink = Some(Tokenized::Literal(0.0));
            t.set_style(sidebar, &sr);

            let outlet = t.new_node();
            let mut or = StyleRules::default();
            or.flex_grow = Some(Tokenized::Literal(1.0));
            or.flex_basis = Some(px(0.0));
            or.flex_direction = Some(FwFlexDirection::Column);
            t.set_style(outlet, &or);

            let scroller = t.new_node();
            t.set_measure_fn(
                scroller,
                Rc::new(move |known: Size<Option<f32>>, avail: Size<AvailableSpace>| {
                    let w = known.width.unwrap_or(match avail.width {
                        AvailableSpace::Definite(w) => w,
                        AvailableSpace::MinContent => min_content_w,
                        AvailableSpace::MaxContent => CONTENT_W,
                    });
                    Size { width: w, height: known.height.unwrap_or(40.0) }
                }),
            );

            t.add_child(root, sidebar);
            t.add_child(root, outlet);
            t.add_child(outlet, scroller);
            t.compute(root, 1024.0, 768.0);
            t.frame_of(outlet).width
        };

        // BUG: min-content = content width → outlet floored at 900, overflows
        // its 772 allotment.
        let buggy = outlet_width(CONTENT_W);
        assert!(
            buggy > 772.5,
            "with content-width min-content the outlet can't shrink (overflows), got {buggy}"
        );
        // FIX: min-content 0 → outlet shrinks to its 772 flex allotment.
        let fixed = outlet_width(0.0);
        assert!(
            (fixed - 772.0).abs() < 0.5,
            "with min-content 0 the outlet fits its 772 allotment, got {fixed}"
        );
    }

    /// Regression: `set_animated_max_height` must clamp a node's computed
    /// height (the AnimProp::MaxHeight path that drives idea-ui's Measured
    /// Collapsible), AND that cap must survive a concurrent `set_style`
    /// restyle that doesn't mention `max_height` (the Collapsible's
    /// padding/opacity/border variant swap). Before the macOS fix the
    /// animated max-height never reached Taffy, so a collapsed body kept
    /// its full natural height — "doesn't collapse all the way".
    #[test]
    fn regression_animated_max_height_clamps_and_survives_restyle() {
        // root(Column) → body(overflow:hidden, Column) → content(fixed 200
        // tall). As a flex child the body hugs its 200px content; an
        // animated max-height of 0 must collapse it to 0, and a later
        // restyle (no max_height) must not resurrect the 200px.
        let mut t = LayoutTree::new();

        let root = t.new_node();
        let mut root_rules = StyleRules::default();
        root_rules.flex_direction = Some(FwFlexDirection::Column);
        t.set_style(root, &root_rules);

        let body = t.new_node();
        let mut body_rules = StyleRules::default();
        body_rules.flex_direction = Some(FwFlexDirection::Column);
        body_rules.flex_shrink = Some(Tokenized::Literal(0.0));
        body_rules.overflow = Some(runtime_shared::Overflow::Hidden);
        t.set_style(body, &body_rules);
        t.add_child(root, body);

        let content = t.new_node();
        let mut content_rules = StyleRules::default();
        content_rules.height = Some(px(200.0));
        content_rules.flex_shrink = Some(Tokenized::Literal(0.0));
        t.set_style(content, &content_rules);
        t.add_child(body, content);

        // Baseline: body hugs its content (~200) with no cap.
        t.compute(root, 300.0, 800.0);
        let natural = t.frame_of(body).height;
        assert!(
            (natural - 200.0).abs() < 0.5,
            "uncapped body should hug its 200px content, got {natural}"
        );

        // Animate the cap to 0 (closed) — the body must collapse.
        t.set_animated_max_height(body, Some(0.0));
        t.compute(root, 300.0, 800.0);
        let collapsed = t.frame_of(body).height;
        assert!(
            collapsed < 0.5,
            "body capped to max-height 0 must collapse to ~0, got {collapsed}"
        );

        // A concurrent chrome restyle (the variant swap) re-runs `set_style`
        // with NO `max_height` — the animated cap must persist, NOT revert
        // the body to its 200px content height.
        let mut restyle = StyleRules::default();
        restyle.flex_direction = Some(FwFlexDirection::Column);
        restyle.overflow = Some(runtime_shared::Overflow::Hidden);
        restyle.padding_top = Some(px(0.0));
        t.set_style(body, &restyle);
        t.compute(root, 300.0, 800.0);
        let after_restyle = t.frame_of(body).height;
        assert!(
            after_restyle < 0.5,
            "animated max-height cap must survive a max_height-less restyle, \
             got {after_restyle}"
        );

        // Animate the cap back open (None clears it) — the body re-expands
        // to its natural content height.
        t.set_animated_max_height(body, None);
        t.compute(root, 300.0, 800.0);
        let reopened = t.frame_of(body).height;
        assert!(
            (reopened - 200.0).abs() < 0.5,
            "clearing the cap must re-expand the body to its 200px content, got {reopened}"
        );
    }

    // -----------------------------------------------------------------
    // `display: contents` — what `new_contents_node` is FOR.
    //
    // A reactive hole's anchor is a node the author never wrote, held by
    // the scene as the stable handle it swaps subtrees under. Web gives
    // it `display: contents`; native backends use a contents node because
    // a plain view is a flex item: it hugs a fill-me child,
    // stacks a row parent's children in a column, swallows the parent's
    // gap, and resolves a child's percent against nothing. Every shape
    // below is measured against the FLAT tree — what web computes — and
    // must match it exactly.
    // -----------------------------------------------------------------

    /// A bounded 390×725 container in the given direction; `gap` optional.
    fn bounded_box(t: &mut LayoutTree, dir: FwFlexDirection, gap: Option<f32>) -> LayoutNode {
        let root = t.new_node();
        let mut rs = StyleRules::default();
        rs.width = Some(px(390.0));
        rs.height = Some(px(725.0));
        rs.flex_direction = Some(dir);
        if let Some(g) = gap {
            rs.gap = Some(px(g));
        }
        t.set_style(root, &rs);
        root
    }

    fn sized(t: &mut LayoutTree, w: Option<f32>, h: Option<f32>) -> LayoutNode {
        let n = t.new_node();
        let mut rs = StyleRules::default();
        rs.width = w.map(px);
        rs.height = h.map(px);
        t.set_style(n, &rs);
        n
    }

    /// The virtualizer-collapse shape: header(60) → anchor → windowed
    /// list (`set_overflow_scroll`: basis 0 / grow 1). Under a plain-view
    /// anchor the list resolved to 0pt and rendered no rows; through a
    /// contents node it takes the 665pt the header leaves.
    #[test]
    fn regression_windowed_list_under_reactive_anchor_collapsed_to_zero() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Column, None);
        let header = sized(&mut t, None, Some(60.0));
        let list = t.new_node();
        t.set_overflow_scroll(list, false);
        let anchor = t.new_contents_node();
        t.add_child(root, header);
        t.add_child(anchor, list);
        t.add_child(root, anchor);
        t.compute(root, 390.0, 725.0);
        let f = t.frame_of(list);
        assert!((f.height - 665.0).abs() < 0.5, "list should fill below the header, got {}", f.height);
        assert!((f.y - 60.0).abs() < 0.5, "list should sit below the header, got y={}", f.y);
    }

    /// `if a { if b { view(flex_grow: 1) } }` — the inner branch root is
    /// an anchor. A plain-view anchor (`flex_grow: 0`) hugged the child to
    /// 0pt; web fills the column.
    #[test]
    fn contents_node_lets_a_flex_grow_child_fill_the_slot() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Column, None);
        let fill = t.new_node();
        let mut fs = StyleRules::default();
        fs.flex_grow = Some(f32t(1.0));
        t.set_style(fill, &fs);
        let anchor = t.new_contents_node();
        t.add_child(anchor, fill);
        t.add_child(root, anchor);
        t.compute(root, 390.0, 725.0);
        assert!((t.frame_of(fill).height - 725.0).abs() < 0.5, "got {}", t.frame_of(fill).height);
    }

    /// A keyed `for` at a branch root inside a ROW parent with a gap: the
    /// chips must lay out in the row with the gap between them, not
    /// stack vertically inside a column-flow anchor.
    #[test]
    fn contents_node_keeps_a_row_parents_direction_and_gap() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Row, Some(8.0));
        let c1 = sized(&mut t, Some(50.0), Some(30.0));
        let c2 = sized(&mut t, Some(50.0), Some(30.0));
        let anchor = t.new_contents_node();
        t.add_child(anchor, c1);
        t.add_child(anchor, c2);
        t.add_child(root, anchor);
        t.compute(root, 390.0, 725.0);
        let f = t.frame_of(c2);
        assert!((f.x - 58.0).abs() < 0.5 && f.y.abs() < 0.5, "chip2 should be at (58, 0), got ({}, {})", f.x, f.y);
    }

    /// Same in a column with a gap: the gap separates the anchor's
    /// children from each other, not just the anchor from its siblings.
    #[test]
    fn contents_node_keeps_a_column_parents_gap_between_its_children() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Column, Some(12.0));
        let r1 = sized(&mut t, None, Some(20.0));
        let r2 = sized(&mut t, None, Some(20.0));
        let after = sized(&mut t, None, Some(20.0));
        let anchor = t.new_contents_node();
        t.add_child(anchor, r1);
        t.add_child(anchor, r2);
        t.add_child(root, anchor);
        t.add_child(root, after);
        t.compute(root, 390.0, 725.0);
        assert!((t.frame_of(r2).y - 32.0).abs() < 0.5, "row2.y got {}", t.frame_of(r2).y);
        assert!((t.frame_of(after).y - 64.0).abs() < 0.5, "sibling after the anchor got y={}", t.frame_of(after).y);
    }

    /// A percent height resolves against the real ancestor, not against
    /// a content-sized (indefinite) anchor.
    #[test]
    fn contents_node_resolves_a_childs_percent_against_the_ancestor() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Column, None);
        let half = t.new_node();
        let mut hs = StyleRules::default();
        hs.height = Some(pct(50.0));
        t.set_style(half, &hs);
        let anchor = t.new_contents_node();
        t.add_child(anchor, half);
        t.add_child(root, anchor);
        t.compute(root, 390.0, 725.0);
        // Taffy rounds to whole px: 362.5 → 363.
        assert!((t.frame_of(half).height - 362.5).abs() <= 0.5, "got {}", t.frame_of(half).height);
    }

    /// The opposite failure a "grow: 1" anchor approximation has: a
    /// content-hugging region must NOT take the free space and push the
    /// sibling after it to the bottom. Transparency means the text hugs
    /// and the footer sits right under it, as it does with no anchor.
    #[test]
    fn contents_node_does_not_take_free_space_from_a_hugging_child() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Column, None);
        let text = sized(&mut t, None, Some(20.0));
        let footer = sized(&mut t, None, Some(40.0));
        let anchor = t.new_contents_node();
        t.add_child(anchor, text);
        t.add_child(root, anchor);
        t.add_child(root, footer);
        t.compute(root, 390.0, 725.0);
        assert!((t.frame_of(footer).y - 20.0).abs() < 0.5, "footer.y got {}", t.frame_of(footer).y);
    }

    /// The contents node's own frame is the ancestor's box at the
    /// origin, so a backend that keeps the children under the anchor's
    /// native view can apply their (ancestor-relative) frames unchanged.
    #[test]
    fn contents_node_frame_is_the_ancestors_box_at_the_origin() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Column, None);
        let header = sized(&mut t, None, Some(60.0));
        let body = sized(&mut t, None, Some(100.0));
        let anchor = t.new_contents_node();
        assert_eq!(t.frame_of(anchor), Frame::default(), "unattached: no box");
        t.add_child(root, header);
        t.add_child(anchor, body);
        t.add_child(root, anchor);
        t.compute(root, 390.0, 725.0);
        let af = t.frame_of(anchor);
        assert_eq!((af.x, af.y, af.width, af.height), (0.0, 0.0, 390.0, 725.0));
        // body is at y=60 relative to root == relative to the anchor's origin
        assert!((t.frame_of(body).y - 60.0).abs() < 0.5);
        assert_eq!(t.parent_of(body), Some(root), "layout parent skips the anchor");
        assert_eq!(t.parent_of(anchor), Some(root));
        assert!(!t.is_root(anchor), "a contents node is never a root");
        assert!(t.is_root(root));
        assert_eq!(t.children_of(root), vec![header, body], "flat children");
        assert_eq!(t.children_of(anchor), vec![body], "the anchor's own children");
    }

    /// An EMPTY anchor (a `when` whose branch is currently the absent
    /// arm) still holds its slot: a later indexed insert after it lands
    /// after it, and its first child lands where the slot is.
    #[test]
    fn empty_contents_node_holds_its_slot_for_later_inserts() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Column, None);
        let a = sized(&mut t, None, Some(10.0));
        let b = sized(&mut t, None, Some(10.0));
        let c = sized(&mut t, None, Some(10.0));
        let x = sized(&mut t, None, Some(10.0));
        let anchor = t.new_contents_node();
        t.add_child(root, a);
        t.add_child(root, anchor);
        t.add_child(root, b);
        // Logical index 2 is "after the anchor, before b".
        t.add_child_at_index(root, c, 2);
        assert_eq!(t.children_of(root), vec![a, c, b]);
        // The anchor's first child lands in the anchor's slot: after a.
        t.add_child(anchor, x);
        assert_eq!(t.children_of(root), vec![a, x, c, b]);
        t.compute(root, 390.0, 725.0);
        assert!((t.frame_of(x).y - 10.0).abs() < 0.5);
        assert!((t.frame_of(c).y - 20.0).abs() < 0.5);
    }

    /// The anchored driver builds the initial subtree INTO the anchor
    /// before the parent adopts the anchor: children first, attach last.
    /// Attaching must link the whole span at the anchor's position.
    #[test]
    fn contents_node_attached_after_its_children_links_them_in_place() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Column, None);
        let a = sized(&mut t, None, Some(10.0));
        let b = sized(&mut t, None, Some(10.0));
        let x = sized(&mut t, None, Some(10.0));
        let y = sized(&mut t, None, Some(10.0));
        let anchor = t.new_contents_node();
        t.add_child(anchor, x);
        t.add_child(anchor, y);
        assert!(t.is_root(x) && t.is_root(y), "unattached anchor: children are their own roots");
        t.add_child(root, a);
        t.add_child(root, b);
        t.add_child_at_index(root, anchor, 1);
        assert_eq!(t.children_of(root), vec![a, x, y, b]);
        assert!(!t.is_root(x));
        t.compute(root, 390.0, 725.0);
        assert!((t.frame_of(b).y - 30.0).abs() < 0.5);
    }

    /// `if a { if b { … } }` inside a `for` row: anchors nest. Every
    /// level collapses into the one real ancestor.
    #[test]
    fn nested_contents_nodes_flatten_into_the_real_ancestor() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Row, Some(8.0));
        let a = sized(&mut t, Some(50.0), Some(30.0));
        let b = sized(&mut t, Some(50.0), Some(30.0));
        let c = sized(&mut t, Some(50.0), Some(30.0));
        let outer = t.new_contents_node();
        let inner = t.new_contents_node();
        t.add_child(inner, b);
        t.add_child(outer, a);
        t.add_child(outer, inner);
        t.add_child(root, outer);
        t.add_child(root, c);
        assert_eq!(t.children_of(root), vec![a, b, c]);
        assert_eq!(t.parent_of(b), Some(root));
        assert_eq!(t.parent_of(inner), Some(root));
        t.compute(root, 390.0, 725.0);
        assert!((t.frame_of(b).x - 58.0).abs() < 0.5);
        assert!((t.frame_of(c).x - 116.0).abs() < 0.5);
        let inf = t.frame_of(inner);
        assert_eq!((inf.width, inf.height), (390.0, 725.0));
        // Adding to the inner anchor lands after b, before c.
        let d = sized(&mut t, Some(50.0), Some(30.0));
        t.add_child(inner, d);
        assert_eq!(t.children_of(root), vec![a, b, d, c]);
    }

    /// The anchored swap: `clear_children(anchor)` then insert the new
    /// subtree. The old flat nodes leave the ancestor; the new ones take
    /// the same slot.
    #[test]
    fn contents_node_children_swap_keeps_the_slot() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Column, None);
        let a = sized(&mut t, None, Some(10.0));
        let old = sized(&mut t, None, Some(10.0));
        let b = sized(&mut t, None, Some(10.0));
        let anchor = t.new_contents_node();
        t.add_child(root, a);
        t.add_child(anchor, old);
        t.add_child(root, anchor);
        t.add_child(root, b);
        t.remove_child(anchor, old);
        assert_eq!(t.children_of(root), vec![a, b]);
        assert!(t.is_root(old), "removed: its own root");
        let new1 = sized(&mut t, None, Some(10.0));
        let new2 = sized(&mut t, None, Some(10.0));
        t.add_child(anchor, new1);
        t.add_child(anchor, new2);
        assert_eq!(t.children_of(root), vec![a, new1, new2, b]);
        t.compute(root, 390.0, 725.0);
        assert!((t.frame_of(b).y - 30.0).abs() < 0.5);
        // Removing the anchor from the parent takes its whole span.
        t.remove_child(root, anchor);
        assert_eq!(t.children_of(root), vec![a, b]);
        assert!(t.is_root(new1) && t.is_root(new2));
        // …and re-adding it brings the span back, at the new position.
        t.add_child(root, anchor);
        assert_eq!(t.children_of(root), vec![a, b, new1, new2]);
    }

    /// `live_node_count` counts slots, not roots: unparenting keeps a node
    /// alive (it becomes a root), only `remove_node` gives it back. Backend
    /// teardown tests lean on exactly that distinction.
    #[test]
    fn live_node_count_drops_only_on_remove_node() {
        let mut t = LayoutTree::new();
        let base = t.live_node_count();
        let parent = t.new_node();
        let child = t.new_node();
        let anchor = t.new_contents_node();
        t.add_child(parent, child);
        assert_eq!(t.live_node_count(), base + 3);
        t.remove_child(parent, child);
        assert_eq!(t.live_node_count(), base + 3, "unparented is not freed");
        t.remove_node(child);
        t.remove_node(anchor);
        t.remove_node(parent);
        assert_eq!(t.live_node_count(), base);
    }

    /// Freeing a contents node orphans its children as roots (as Taffy
    /// orphans a removed node's children) and leaves the ancestor clean.
    #[test]
    fn remove_node_of_a_contents_node_orphans_its_children() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Column, None);
        let a = sized(&mut t, None, Some(10.0));
        let x = sized(&mut t, None, Some(10.0));
        let anchor = t.new_contents_node();
        t.add_child(root, a);
        t.add_child(anchor, x);
        t.add_child(root, anchor);
        t.remove_node(anchor);
        assert!(t.is_dropped(anchor));
        assert_eq!(t.children_of(root), vec![a]);
        assert!(t.is_root(x));
        // The reverse teardown order (child freed first) is equally clean.
        let anchor2 = t.new_contents_node();
        let y = sized(&mut t, None, Some(10.0));
        t.add_child(anchor2, y);
        t.add_child(root, anchor2);
        t.remove_node(y);
        assert_eq!(t.children_of(root), vec![a]);
        assert_eq!(t.children_of(anchor2), vec![]);
        t.remove_node(anchor2);
        assert_eq!(t.children_of(root), vec![a]);
    }

    /// A style on a contents node is ignored (no box to style), and the
    /// anchor's children are what a grid parent sees as its items.
    #[test]
    fn contents_node_ignores_style_and_exposes_children_to_a_grid_parent() {
        let mut t = LayoutTree::new();
        let grid = t.new_node();
        let mut gs = StyleRules::default();
        gs.width = Some(px(200.0));
        gs.display = Some(FwDisplayKind::Grid);
        gs.grid_template_columns = Some(vec![FwTrackSize::Fr(1.0), FwTrackSize::Fr(1.0)]);
        t.set_style(grid, &gs);
        let anchor = t.new_contents_node();
        let mut bogus = StyleRules::default();
        bogus.height = Some(px(500.0));
        assert!(!t.set_style(anchor, &bogus), "no geometry change on a contents node");
        let c1 = sized(&mut t, None, Some(20.0));
        let c2 = sized(&mut t, None, Some(20.0));
        t.add_child(anchor, c1);
        t.add_child(anchor, c2);
        t.add_child(grid, anchor);
        t.compute(grid, 200.0, 400.0);
        assert!((t.frame_of(c2).x - 100.0).abs() < 0.5, "c2 should take column 2, got x={}", t.frame_of(c2).x);
        assert!(t.frame_of(c2).y.abs() < 0.5, "same row, got y={}", t.frame_of(c2).y);
        assert_eq!(t.frame_of(anchor).height, t.frame_of(grid).height);
    }

    /// `insert_at` on a node that is already a child MOVES it (DOM
    /// `insertBefore`). Taffy's `insert_child_at_index` does not unlink the
    /// old parent, so without the unlink a keyed reorder leaves the row in
    /// both places — laid out twice, the second location winning and the
    /// parent's main-axis budget counting it twice.
    #[test]
    fn regression_insert_at_of_a_mounted_child_moves_it_instead_of_duplicating() {
        let mut t = LayoutTree::new();
        let root = bounded_box(&mut t, FwFlexDirection::Column, None);
        let a = sized(&mut t, None, Some(10.0));
        let b = sized(&mut t, None, Some(10.0));
        let c = sized(&mut t, None, Some(10.0));
        t.add_child(root, a);
        t.add_child(root, b);
        t.add_child(root, c);
        // Move c to the front.
        t.add_child_at_index(root, c, 0);
        assert_eq!(t.children_of(root), vec![c, a, b]);
        // Move a to the end: index == count → append.
        t.add_child_at_index(root, a, 3);
        assert_eq!(t.children_of(root), vec![c, b, a]);
        // insertBefore semantics: the reference is the node at `index`
        // BEFORE the move, so c goes before a.
        t.add_child_at_index(root, c, 2);
        assert_eq!(t.children_of(root), vec![b, c, a]);
        // Inserting before itself is a no-op.
        t.add_child_at_index(root, c, 1);
        assert_eq!(t.children_of(root), vec![b, c, a]);
        t.compute(root, 390.0, 725.0);
        assert!((t.frame_of(a).y - 20.0).abs() < 0.5, "three rows of 10, a last: y={}", t.frame_of(a).y);
        // Reparenting to another node unlinks from the old one.
        let other = t.new_node();
        t.add_child(other, b);
        assert_eq!(t.children_of(root), vec![c, a]);
        assert_eq!(t.children_of(other), vec![b]);
        assert_eq!(t.parent_of(b), Some(other));
    }

    // --- keyboard_avoiding_view padding vs. the bottom safe area ----------

    /// iPhone-class screen: root column → avoider (fills) → [flex-1 body,
    /// composer]. The composer has author padding 8 and opts into the
    /// bottom safe area (34 pt home indicator); the field inside is 28 tall.
    fn avoider_tree() -> (LayoutTree, LayoutNode, LayoutNode, LayoutNode) {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let mut rr = StyleRules::default();
        rr.width = Some(pct(100.0));
        rr.height = Some(pct(100.0));
        t.set_style(root, &rr);
        let avoider = t.new_node();
        let mut ar = StyleRules::default();
        ar.flex_grow = Some(1.0f32.into());
        t.set_style(avoider, &ar);
        let body = t.new_node();
        let mut br = StyleRules::default();
        br.flex_grow = Some(1.0f32.into());
        t.set_style(body, &br);
        let bar = t.new_node();
        let mut cr = StyleRules::default();
        cr.padding_bottom = Some(px(8.0));
        t.set_style(bar, &cr);
        t.set_safe_area_extra(bar, 0.0, 0.0, 34.0, 0.0);
        let field = t.new_node();
        let mut fr = StyleRules::default();
        fr.height = Some(px(28.0));
        t.set_style(field, &fr);
        t.add_child(bar, field);
        t.add_child(avoider, body);
        t.add_child(avoider, bar);
        t.add_child(root, avoider);
        (t, root, avoider, bar)
    }

    /// The avoider's keyboard padding makes its content end at the
    /// keyboard's top, and the composer's home-indicator inset collapses —
    /// otherwise a 34 pt dead band sits between composer and keyboard.
    /// Restored exactly once the keyboard hides.
    #[test]
    fn keyboard_padding_ends_content_at_the_keyboard_and_collapses_safe_area() {
        let (mut t, root, avoider, bar) = avoider_tree();
        let (vw, vh, kb) = (393.0_f32, 852.0_f32, 336.0_f32);
        t.compute(root, vw, vh);
        let resting = t.frame_of(bar);
        assert_eq!(resting.height, 28.0 + 8.0 + 34.0);
        assert!((resting.y + resting.height - vh).abs() < 0.5);

        assert!(t.set_keyboard_padding(avoider, kb));
        t.compute(root, vw, vh);
        let up = t.frame_of(bar);
        assert_eq!(up.height, 28.0 + 8.0, "home-indicator inset collapsed, author 8 kept");
        assert!((up.y + up.height - (vh - kb)).abs() < 0.5, "bar ends at the keyboard top");
        assert_eq!(t.frame_of(avoider).height, vh, "the avoider itself keeps its size");

        assert!(t.set_keyboard_padding(avoider, 0.0));
        t.compute(root, vw, vh);
        assert_eq!(t.frame_of(bar), resting);
    }

    /// Scoped: a bottom-safe-area node OUTSIDE the avoider keeps its inset —
    /// nothing outside a keyboard-avoiding view re-lays out.
    #[test]
    fn keyboard_padding_does_not_touch_safe_area_outside_the_avoider() {
        let (mut t, root, avoider, _bar) = avoider_tree();
        let outside = t.new_node();
        t.set_safe_area_extra(outside, 0.0, 0.0, 34.0, 0.0);
        t.add_child(root, outside);
        t.set_keyboard_padding(avoider, 300.0);
        assert_eq!(t.tree.style(outside.0).unwrap().padding.bottom, LengthPercentage::length(34.0));
    }

    /// Mid-move the keyboard covers less than the inset: only the uncovered
    /// remainder applies, so the content never jumps by the inset.
    #[test]
    fn keyboard_padding_partially_covering_the_inset_keeps_the_remainder() {
        let (mut t, _root, avoider, bar) = avoider_tree();
        t.set_keyboard_padding(avoider, 20.0);
        assert_eq!(t.tree.style(bar.0).unwrap().padding.bottom, LengthPercentage::length(8.0 + 14.0));
        assert_eq!(t.tree.style(avoider.0).unwrap().padding.bottom, LengthPercentage::length(20.0));
    }

    /// Styles and safe-area extras applied WHILE the keyboard is up already
    /// see the padding (a re-style mid-keyboard must not resurrect the inset
    /// or drop the avoider's padding).
    #[test]
    fn keyboard_padding_survives_later_style_and_safe_area_writes() {
        let (mut t, _root, avoider, bar) = avoider_tree();
        t.set_keyboard_padding(avoider, 300.0);
        let mut cr = StyleRules::default();
        cr.padding_bottom = Some(px(12.0));
        t.set_style(bar, &cr);
        assert_eq!(t.tree.style(bar.0).unwrap().padding.bottom, LengthPercentage::length(12.0));
        t.set_safe_area_extra(bar, 0.0, 0.0, 40.0, 0.0);
        assert_eq!(t.tree.style(bar.0).unwrap().padding.bottom, LengthPercentage::length(12.0));
        let mut ar = StyleRules::default();
        ar.padding_bottom = Some(px(4.0));
        t.set_style(avoider, &ar);
        assert_eq!(t.tree.style(avoider.0).unwrap().padding.bottom, LengthPercentage::length(304.0));
        t.set_keyboard_padding(avoider, 0.0);
        assert_eq!(t.tree.style(bar.0).unwrap().padding.bottom, LengthPercentage::length(52.0));
        assert_eq!(t.tree.style(avoider.0).unwrap().padding.bottom, LengthPercentage::length(4.0));
    }

    #[test]
    fn keyboard_padding_reports_no_change_for_the_same_value() {
        let (mut t, _root, avoider, _bar) = avoider_tree();
        assert!(!t.set_keyboard_padding(avoider, 0.0));
        assert!(t.set_keyboard_padding(avoider, 100.0));
        assert!(!t.set_keyboard_padding(avoider, 100.0));
        assert_eq!(t.keyboard_padding(avoider), 100.0);
    }

    /// The kiosk pin pad's tree. While sizing `plate` as a row item, Taffy
    /// lays its subtree out at min-content width. Taffy 0.7–0.11 cached that
    /// pass under a key without the available space, and the final
    /// definite-width layout reused it, so `pane` kept the text's
    /// min-content height (75 lines, 1275) while the text's own frame was
    /// correct: 5578 of scroll content against 1192 on device. Fixed in Taffy
    /// 0.12 ("cache key now includes the axis, parent size, and available
    /// space"). Each of these is needed to trigger it: `root` a row,
    /// `centre`'s and `step`'s `width: 100%`, `step`'s `max_width: 420`, and
    /// the fixed-size `pad` sibling.
    fn pin_pad_tree(min_content_width: f32) -> (LayoutTree, LayoutNode, [LayoutNode; 3]) {
        let mut t = LayoutTree::new();
        let node = |t: &mut LayoutTree, set: &dyn Fn(&mut StyleRules)| {
            let n = t.new_node();
            let mut r = StyleRules::default();
            set(&mut r);
            t.set_style(n, &r);
            n
        };
        let column = |r: &mut StyleRules| r.flex_direction = Some(FwFlexDirection::Column);
        let root = node(&mut t, &|r| {
            r.flex_direction = Some(FwFlexDirection::Row);
            r.width = Some(px(1280.0));
            r.height = Some(px(652.0));
        });
        let plate = node(&mut t, &|r| {
            column(r);
            r.flex_grow = Some(1.0f32.into());
            r.flex_shrink = Some(1.0f32.into());
            r.min_width = Some(px(0.0));
            r.min_height = Some(px(0.0));
        });
        let outer = node(&mut t, &|r| {
            column(r);
            r.flex_grow = Some(1.0f32.into());
            r.min_height = Some(px(0.0));
        });
        // What the Android scroller's `inner_content_rules(Vertical)` sets.
        let inner = node(&mut t, &|r| {
            column(r);
            r.align_items = Some(FwAlignItems::Stretch);
        });
        let body = node(&mut t, &|r| {
            column(r);
            r.width = Some(pct(100.0));
            r.align_items = Some(FwAlignItems::Center);
            r.flex_grow = Some(1.0f32.into());
            r.flex_shrink = Some(0.0f32.into());
        });
        let centre = node(&mut t, &|r| {
            column(r);
            r.width = Some(pct(100.0));
            r.flex_grow = Some(1.0f32.into());
            r.align_items = Some(FwAlignItems::Center);
        });
        let step = node(&mut t, &|r| {
            column(r);
            r.width = Some(pct(100.0));
            r.max_width = Some(px(420.0));
            r.flex_shrink = Some(0.0f32.into());
        });
        let pane = node(&mut t, &|r| {
            column(r);
            r.width = Some(pct(100.0));
            r.align_items = Some(FwAlignItems::Center);
        });
        let text = t.new_node();
        // A wrapping text view: 600 wide on one line, 17 per line, 8 per
        // character, its min-content width as given.
        t.set_measure_fn(
            text,
            Rc::new(move |known: Size<Option<f32>>, avail: Size<AvailableSpace>| {
                let w = known.width.unwrap_or(match avail.width {
                    AvailableSpace::Definite(w) => w,
                    AvailableSpace::MaxContent => f32::INFINITY,
                    AvailableSpace::MinContent => min_content_width,
                });
                let mw = 600f32.min(w).max(8.0);
                Size {
                    width: known.width.unwrap_or(mw),
                    height: known.height.unwrap_or((600.0 / mw).ceil() * 17.0),
                }
            }),
        );
        let pad = node(&mut t, &|r| {
            r.width = Some(px(420.0));
            r.height = Some(px(300.0));
        });
        let rail = node(&mut t, &|r| r.width = Some(px(360.0)));
        for (parent, child) in [
            (root, plate),
            (plate, outer),
            (outer, inner),
            (inner, body),
            (body, centre),
            (centre, step),
            (step, pane),
            (pane, text),
            (pane, pad),
            (root, rail),
        ] {
            t.add_child(parent, child);
        }
        t.compute(root, 1280.0, 652.0);
        (t, root, [pane, text, pad])
    }

    #[test]
    fn regression_a_min_content_pass_does_not_leak_its_height_into_the_final_layout() {
        let (t, _, [pane, text, pad]) = pin_pad_tree(0.0);
        let (pane, text, pad) = (t.frame_of(pane), t.frame_of(text), t.frame_of(pad));
        assert_eq!((text.width, text.height), (420.0, 34.0), "two lines at the 420 cap");
        assert_eq!(pad.height, 300.0);
        assert_eq!(pane.height, text.height + pad.height, "taffy 0.7.7: 1575 (1275 + 300)");
    }

    /// The leak is not only a width-0 min-content probe's: with a sane
    /// min-content width it shrinks (436 on Taffy 0.7.7) but stays.
    #[test]
    fn regression_the_min_content_leak_is_not_only_a_zero_width_probe() {
        let (t, _, [pane, text, pad]) = pin_pad_tree(80.0);
        let (pane, text, pad) = (t.frame_of(pane), t.frame_of(text), t.frame_of(pad));
        assert_eq!(pane.height, text.height + pad.height, "taffy 0.7.7: 436");
        assert_eq!(pane.height, 334.0);
    }

    /// A list screen: rows of `title | subtitle | button label` text leaves
    /// in a 390pt column, every text leaf measured by `install`. Returns
    /// the tree, the root and the leaves.
    fn text_list(
        rows: usize,
        install: &dyn Fn(&mut LayoutTree, LayoutNode, usize),
    ) -> (LayoutTree, LayoutNode, Vec<LayoutNode>) {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let mut rr = StyleRules::default();
        rr.width = Some(px(390.0));
        t.set_style(root, &rr);
        let mut leaves = Vec::new();
        for i in 0..rows {
            let row = t.new_node();
            let mut rs = StyleRules::default();
            rs.flex_direction = Some(runtime_shared::FlexDirection::Row);
            rs.padding_left = Some(px(16.0));
            rs.padding_right = Some(px(16.0));
            t.set_style(row, &rs);
            t.add_child(root, row);
            let col = t.new_node();
            let mut cs = StyleRules::default();
            cs.flex_grow = Some(f32t(1.0));
            cs.flex_shrink = Some(f32t(1.0));
            t.set_style(col, &cs);
            t.add_child(row, col);
            for (parent, chars) in [(col, 20 + i % 40), (col, 40 + (i * 7) % 90), (row, 6)] {
                let leaf = t.new_node();
                t.add_child(parent, leaf);
                install(&mut t, leaf, chars);
                leaves.push(leaf);
            }
        }
        (t, root, leaves)
    }

    /// Fake wrapping text: 7pt per character, 18pt lines, 8-character words.
    fn wrapped(chars: usize, wrap: WrapWidth) -> Size<f32> {
        let full = chars as f32 * 7.0;
        let w = match wrap {
            WrapWidth::Definite(w) => full.min(w),
            WrapWidth::MinContent => 56.0_f32.min(full),
            WrapWidth::MaxContent => full,
        };
        let lines = (full / w.max(1.0)).ceil().max(1.0);
        Size { width: w, height: lines * 18.0 }
    }

    /// The same text as a `MeasureFn` reads it: the pinned width, else the
    /// offered one.
    fn wrap_of(known: Size<Option<f32>>, available: Size<AvailableSpace>) -> WrapWidth {
        match (known.width, available.width) {
            (Some(w), _) | (None, AvailableSpace::Definite(w)) => WrapWidth::Definite(w),
            (None, AvailableSpace::MinContent) => WrapWidth::MinContent,
            (None, AvailableSpace::MaxContent) => WrapWidth::MaxContent,
        }
    }

    /// A text leaf measured with `set_text_measure_fn` lays out exactly as
    /// the same text measured with a `MeasureFn`, and is asked once per
    /// distinct width where the `MeasureFn` is asked at every Taffy input.
    #[test]
    fn text_measure_fn_matches_measure_fn_with_fewer_calls() {
        let calls = Rc::new(std::cell::Cell::new(0usize));
        let c = calls.clone();
        let (mut plain, proot, pleaves) = text_list(30, &|t, leaf, chars| {
            let c = c.clone();
            t.set_measure_fn(
                leaf,
                Rc::new(move |known, avail| {
                    c.set(c.get() + 1);
                    let s = wrapped(chars, wrap_of(known, avail));
                    Size { width: known.width.unwrap_or(s.width), height: known.height.unwrap_or(s.height) }
                }),
            );
        });
        plain.compute(proot, 390.0, 800.0);
        let plain_calls = calls.replace(0);

        let c = calls.clone();
        let (mut text, troot, tleaves) = text_list(30, &|t, leaf, chars| {
            let c = c.clone();
            t.set_text_measure_fn(
                leaf,
                Rc::new(move |wrap| {
                    c.set(c.get() + 1);
                    wrapped(chars, wrap)
                }),
            );
        });
        text.compute(troot, 390.0, 800.0);
        let text_calls = calls.get();

        for (p, q) in pleaves.iter().zip(&tleaves) {
            assert_eq!(plain.frame_of(*p), text.frame_of(*q));
        }
        assert_eq!(plain.frame_of(proot), text.frame_of(troot));
        assert!(
            text_calls * 2 <= plain_calls,
            "text measures: {text_calls} calls against {plain_calls} for MeasureFn"
        );
        assert!(text_calls <= 4 * tleaves.len(), "{text_calls} calls for {} leaves", tleaves.len());
    }

    /// A text leaf whose content changed and was marked dirty is measured
    /// again, and lays out as a fresh tree with that content does; a clean
    /// leaf keeps its answers across a compute of an ancestor.
    #[test]
    fn regression_text_measure_answers_drop_when_the_leaf_is_dirty() {
        let content: Rc<std::cell::RefCell<Vec<usize>>> = Rc::new(Default::default());
        let calls = Rc::new(std::cell::Cell::new(0usize));
        let install = |content: Rc<std::cell::RefCell<Vec<usize>>>, calls: Rc<std::cell::Cell<usize>>| {
            move |t: &mut LayoutTree, leaf: LayoutNode, chars: usize| {
                let i = {
                    let mut v = content.borrow_mut();
                    v.push(chars);
                    v.len() - 1
                };
                let (content, calls) = (content.clone(), calls.clone());
                t.set_text_measure_fn(
                    leaf,
                    Rc::new(move |wrap| {
                        calls.set(calls.get() + 1);
                        wrapped(content.borrow()[i], wrap)
                    }),
                );
            }
        };
        let (mut t, root, leaves) = text_list(10, &install(content.clone(), calls.clone()));
        t.compute(root, 390.0, 800.0);

        // A sibling row changes: the edited leaf is asked again, the others
        // answer from what they kept.
        let edited = leaves[4];
        content.borrow_mut()[4] = 300;
        t.mark_dirty(edited);
        calls.set(0);
        t.compute(root, 390.0, 800.0);
        assert!(calls.get() > 0, "the dirty leaf must be measured again");
        assert!(calls.get() <= 4, "only the dirty leaf is measured: {} calls", calls.get());

        let fresh_content: Rc<std::cell::RefCell<Vec<usize>>> = Rc::new(Default::default());
        let (mut fresh, froot, fleaves) =
            text_list(10, &install(fresh_content.clone(), Rc::new(Default::default())));
        fresh_content.borrow_mut()[4] = 300;
        fresh.mark_dirty(fleaves[4]);
        fresh.compute(froot, 390.0, 800.0);
        for (a, b) in leaves.iter().zip(&fleaves) {
            assert_eq!(t.frame_of(*a), fresh.frame_of(*b));
        }
        assert_eq!(t.frame_of(root), fresh.frame_of(froot));
    }

    /// #2970: a shrink-to-fit view (`align_self: FlexEnd`, `max_width:
    /// 85%`) holding a view whose own `max_width: 85%` resolves against the
    /// outer's shrunk width, so its one-line text wraps onto two lines. The
    /// outer kept the one-line height it was measured at while the inner
    /// grew; a browser grows the outer to contain it.
    #[test]
    fn regression_shrink_to_fit_parent_kept_its_childs_one_line_height() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let mut rr = StyleRules::default();
        rr.width = Some(px(400.0));
        rr.height = Some(px(300.0));
        t.set_style(root, &rr);
        let pct = |v: f32| Some(Tokenized::Literal(runtime_shared::Length::Percent(v)));
        let outer = t.new_node();
        let mut os = StyleRules::default();
        os.align_self = Some(runtime_shared::AlignSelf::FlexEnd);
        os.align_items = Some(runtime_shared::AlignItems::FlexEnd);
        os.min_width = Some(px(0.0));
        os.max_width = pct(85.0);
        t.set_style(outer, &os);
        t.add_child(root, outer);
        let inner = t.new_node();
        let mut is = StyleRules::default();
        is.min_width = Some(px(0.0));
        is.max_width = pct(85.0);
        t.set_style(inner, &is);
        t.add_child(outer, inner);
        let leaf = t.new_node();
        // 15 characters, 105 wide on one line: the inner's 85% of that
        // wraps it.
        t.set_text_measure_fn(leaf, Rc::new(|wrap| wrapped(15, wrap)));
        t.add_child(inner, leaf);
        t.compute(root, 400.0, 300.0);
        let (o, i, l) = (t.frame_of(outer), t.frame_of(inner), t.frame_of(leaf));
        assert_eq!(l.height, 36.0, "the text wraps onto two lines: {l:?}");
        assert_eq!(i.height, 36.0, "the inner holds both lines: {i:?}");
        assert_eq!(o.height, i.height, "the outer grows to contain the inner: {o:?}");
    }

    /// A compute with nothing changed since the last one in the same space
    /// runs no Taffy pass. It used to rewrite the root's style on every
    /// call, which marked the root dirty and relaid it out, then rounded
    /// every node.
    #[test]
    fn regression_unchanged_compute_runs_no_taffy_pass() {
        let (mut t, root, leaves) = text_list(5, &|t, leaf, chars| {
            t.set_text_measure_fn(leaf, Rc::new(move |wrap| wrapped(chars, wrap)));
        });
        t.compute(root, 390.0, 800.0);
        let before = t.frame_of(leaves[3]);
        let passes = t.taffy_passes;

        t.compute(root, 390.0, 800.0);
        assert_eq!(t.taffy_passes, passes, "an unchanged tree in the same space is not laid out again");
        assert_eq!(t.frame_of(leaves[3]), before);

        // A new space, or a dirty node, still lays it out.
        t.compute(root, 390.0, 700.0);
        assert_eq!(t.taffy_passes, passes + 1);
        t.mark_dirty(leaves[3]);
        t.compute(root, 390.0, 700.0);
        assert_eq!(t.taffy_passes, passes + 2);
    }

    /// A root that takes both CSS-parity passes: a `width: 100%` column
    /// capped at 300 holding wrapping text (the capped-width pass), and a
    /// shrink-to-fit parent whose percentage child wraps its label (the
    /// percent-child pass). Returns the root, the column, the parent and
    /// its label.
    fn parity_root(t: &mut LayoutTree) -> (LayoutNode, LayoutNode, LayoutNode, LayoutNode) {
        let root = t.new_node();
        let column = t.new_node();
        let cs = StyleRules { width: Some(pct(100.0)), max_width: Some(px(300.0)), ..Default::default() };
        t.set_style(column, &cs);
        t.add_child(root, column);
        let prose = t.new_node();
        // 1400 wide on one line.
        t.set_text_measure_fn(prose, Rc::new(|wrap| wrapped(200, wrap)));
        t.add_child(column, prose);

        let outer = t.new_node();
        let os = StyleRules {
            align_self: Some(runtime_shared::AlignSelf::FlexEnd),
            align_items: Some(runtime_shared::AlignItems::FlexEnd),
            min_width: Some(px(0.0)),
            max_width: Some(pct(85.0)),
            ..Default::default()
        };
        t.set_style(outer, &os);
        t.add_child(root, outer);
        let inner = t.new_node();
        let is = StyleRules { min_width: Some(px(0.0)), max_width: Some(pct(85.0)), ..Default::default() };
        t.set_style(inner, &is);
        t.add_child(outer, inner);
        let label = t.new_node();
        // 105 wide on one line: the inner's 85% of that wraps it.
        t.set_text_measure_fn(label, Rc::new(|wrap| wrapped(15, wrap)));
        t.add_child(inner, label);
        (root, column, outer, label)
    }

    /// The parity passes pinned widths, laid the root out again, then
    /// wrote the widths back with `set_style`, which marked the root dirty
    /// again. Every later compute of that root ran two full passes where it
    /// had nothing to do, a backend's skip of clean roots never applied,
    /// and another root's compute ran the passes over this root's nodes.
    #[test]
    fn regression_parity_passes_leave_their_root_clean() {
        let mut t = LayoutTree::new();
        let (b, column, outer, label) = parity_root(&mut t);
        let a = t.new_node();
        let leaf = t.new_node();
        t.set_text_measure_fn(leaf, Rc::new(|wrap| wrapped(10, wrap)));
        t.add_child(a, leaf);

        t.compute(b, 676.0, 800.0);
        // Both passes ran: the column's text is measured at the capped
        // width (5 lines), and the parent contains its wrapped label.
        assert_eq!((t.frame_of(column).width, t.frame_of(column).height), (300.0, 90.0));
        assert_eq!(t.frame_of(outer).height, 36.0);
        t.compute(a, 676.0, 800.0);
        assert!(!t.is_dirty(b), "the parity passes left their root dirty");
        assert!(!t.is_dirty(a));

        let (passes, cleans) = (t.taffy_passes, t.clean_computes);
        let frames = (t.frame_of(column), t.frame_of(outer), t.frame_of(label));
        t.compute(b, 676.0, 800.0);
        t.compute(a, 676.0, 800.0);
        assert_eq!(t.clean_computes, cleans + 2, "an unchanged root is laid out again");
        assert_eq!(t.taffy_passes, passes);
        assert_eq!((t.frame_of(column), t.frame_of(outer), t.frame_of(label)), frames);
    }

    /// The pins a parity pass leaves come off when the root is laid out
    /// in a new space: the column follows the viewport under its cap.
    #[test]
    fn parity_pins_come_off_for_a_new_space() {
        let mut t = LayoutTree::new();
        let (b, column, outer, _) = parity_root(&mut t);
        t.compute(b, 676.0, 800.0);
        t.compute(b, 200.0, 800.0);
        // The percent governs: 200 wide, 7 lines.
        assert_eq!((t.frame_of(column).width, t.frame_of(column).height), (200.0, 126.0));
        assert_eq!(t.frame_of(outer).height, 36.0);
        t.compute(b, 676.0, 800.0);
        assert_eq!((t.frame_of(column).width, t.frame_of(column).height), (300.0, 90.0));
    }

    /// A new author style on a pinned node replaces the pin, and the
    /// node's next layout is the new style's.
    #[test]
    fn restyling_a_parity_pinned_node_replaces_its_pin() {
        let mut t = LayoutTree::new();
        let (b, column, _, _) = parity_root(&mut t);
        t.compute(b, 676.0, 800.0);
        let cs = StyleRules { width: Some(pct(50.0)), max_width: Some(px(300.0)), ..Default::default() };
        t.set_style(column, &cs);
        t.compute(b, 400.0, 800.0);
        assert_eq!(t.frame_of(column).width, 200.0, "50% of 400, under the cap");
    }

    /// A shrink-to-fit parent pinned at its fit-content width takes its
    /// width from its content again once that content changes.
    #[test]
    fn a_fit_content_pin_follows_new_content() {
        let mut t = LayoutTree::new();
        let (b, _, outer, label) = parity_root(&mut t);
        t.compute(b, 676.0, 800.0);
        assert_eq!(t.frame_of(outer).width, 105.0);
        t.set_text_measure_fn(label, Rc::new(|wrap| wrapped(40, wrap)));
        t.mark_dirty(label);
        t.compute(b, 676.0, 800.0);
        assert_eq!(t.frame_of(outer).width, 280.0, "the parent fits its new label");
        assert_eq!(t.frame_of(outer).height, 36.0);
    }

    /// The root fill (`Auto` axes take the viewport) still follows the
    /// viewport now that an unchanged root style isn't rewritten.
    #[test]
    fn auto_root_follows_the_viewport_across_unchanged_computes() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        t.compute(root, 300.0, 500.0);
        t.compute(root, 300.0, 500.0);
        assert_eq!((t.frame_of(root).width, t.frame_of(root).height), (300.0, 500.0));
        t.compute(root, 320.0, 480.0);
        assert_eq!((t.frame_of(root).width, t.frame_of(root).height), (320.0, 480.0));
    }

    /// A column of two-column tables, each cell a text `widths[i]` wide on
    /// one line; `inner` puts a third table inside the first table's
    /// second cell.
    struct Tables {
        t: LayoutTree,
        root: LayoutNode,
        cells: Vec<LayoutNode>,
        texts: Vec<Rc<std::cell::Cell<f32>>>,
    }

    fn tables(widths: &[[f32; 2]], inner: Option<[f32; 2]>) -> Tables {
        use runtime_shared::{DisplayKind, FlexDirection, TrackSize};
        let mut t = LayoutTree::new();
        let root = t.new_node();
        t.set_author_style(
            root,
            &StyleRules { flex_direction: Some(FlexDirection::Column), ..Default::default() },
        );
        let grid = StyleRules {
            display: Some(DisplayKind::Grid),
            grid_template_columns: Some(vec![TrackSize::Auto; 2]),
            ..Default::default()
        };
        let mut cells = Vec::new();
        let mut texts = Vec::new();
        let mut leaf = |t: &mut LayoutTree, w: f32| {
            let n = t.new_node();
            let text = Rc::new(std::cell::Cell::new(w));
            let tw = text.clone();
            t.set_text_measure_fn(
                n,
                Rc::new(move |wrap| {
                    let w = tw.get();
                    let width = match wrap {
                        WrapWidth::Definite(x) => x.min(w),
                        WrapWidth::MinContent => w.min(20.0),
                        WrapWidth::MaxContent => w,
                    };
                    Size { width, height: (w / width.max(1.0)).ceil().max(1.0) * 10.0 }
                }),
            );
            cells.push(n);
            texts.push(text);
            n
        };
        for (i, pair) in widths.iter().enumerate() {
            let g = t.new_node();
            t.set_author_style(g, &grid);
            t.add_child(root, g);
            let a = leaf(&mut t, pair[0]);
            t.add_child(g, a);
            match (i, inner) {
                (0, Some(inner)) => {
                    let ig = t.new_node();
                    t.set_author_style(ig, &grid);
                    t.add_child(g, ig);
                    let b = leaf(&mut t, inner[0]);
                    let c = leaf(&mut t, inner[1]);
                    t.add_child(ig, b);
                    t.add_child(ig, c);
                }
                _ => {
                    let b = leaf(&mut t, pair[1]);
                    t.add_child(g, b);
                }
            }
        }
        Tables { t, root, cells, texts }
    }

    fn cell_frames(t: &Tables) -> Vec<(f32, f32, f32, f32)> {
        t.cells
            .iter()
            .map(|c| {
                let f = t.t.frame_of(*c);
                (f.x, f.y, f.width, f.height)
            })
            .collect()
    }

    /// REGRESSION: one table whose content changed re-pinned every table
    /// laid out from the same root: the docs app's Table page re-measured
    /// all 14 tables (a full ~45 ms relayout) when a few column cells of
    /// one changed. Only the changed table is pinned again, and the frames
    /// match a tree built fresh with the new content.
    #[test]
    fn regression_one_changed_table_repins_only_itself() {
        let widths = [[60.0, 90.0], [40.0, 120.0], [80.0, 30.0]];
        let mut t = tables(&widths, None);
        t.t.compute(t.root, 400.0, 600.0);
        let pins = t.t.table_pins;

        t.texts[3].set(200.0);
        t.t.mark_dirty(t.cells[3]);
        t.t.compute(t.root, 400.0, 600.0);
        assert_eq!(t.t.table_pins, pins + 1, "only the changed table is measured again");

        let mut fresh = tables(&[[60.0, 90.0], [40.0, 200.0], [80.0, 30.0]], None);
        fresh.t.compute(fresh.root, 400.0, 600.0);
        assert_eq!(cell_frames(&t), cell_frames(&fresh));
    }

    /// A changed inner table changes the outer table's column (the outer
    /// grid is dirty through it), so both are pinned again; a table beside
    /// them keeps its columns.
    #[test]
    fn changed_nested_table_repins_its_outer_table() {
        let mut t = tables(&[[50.0, 0.0], [40.0, 60.0]], Some([30.0, 40.0]));
        t.t.compute(t.root, 400.0, 600.0);
        let pins = t.t.table_pins;

        // cells: outer a, inner b, inner c, beside a, beside b.
        t.texts[2].set(150.0);
        t.t.mark_dirty(t.cells[2]);
        t.t.compute(t.root, 400.0, 600.0);
        assert_eq!(t.t.table_pins, pins + 2, "the inner and outer tables, not the one beside");

        let mut fresh = tables(&[[50.0, 0.0], [40.0, 60.0]], Some([30.0, 150.0]));
        fresh.t.compute(fresh.root, 400.0, 600.0);
        assert_eq!(cell_frames(&t), cell_frames(&fresh));
    }

    /// A new viewport together with one changed table: the kept tables'
    /// widths moved too, so every table is measured at the new width.
    #[test]
    fn changed_table_with_new_viewport_measures_every_table() {
        let mut t = tables(&[[60.0, 90.0], [40.0, 120.0]], None);
        t.t.compute(t.root, 400.0, 600.0);

        t.texts[0].set(100.0);
        t.t.mark_dirty(t.cells[0]);
        t.t.compute(t.root, 250.0, 600.0);

        let mut fresh = tables(&[[100.0, 90.0], [40.0, 120.0]], None);
        fresh.t.compute(fresh.root, 250.0, 600.0);
        assert_eq!(cell_frames(&t), cell_frames(&fresh));
    }

    /// A column of scroll-x tables in the table SDK's shape (card >
    /// row scroller > content floored at the scroller's width > grid),
    /// each a row of cells `widths[i]` wide on one line.
    fn scroll_tables(widths: &[Vec<f32>]) -> Tables {
        use runtime_shared::{DisplayKind, FlexDirection, TrackSize};
        let mut t = LayoutTree::new();
        let root = t.new_node();
        t.set_author_style(
            root,
            &StyleRules { flex_direction: Some(FlexDirection::Column), ..Default::default() },
        );
        let mut cells = Vec::new();
        let mut texts = Vec::new();
        for row in widths {
            let card = t.new_node();
            t.add_child(root, card);
            let scroller = t.new_node();
            t.set_overflow_scroll(scroller, true);
            t.set_style(
                scroller,
                &StyleRules {
                    flex_direction: Some(FlexDirection::Row),
                    flex_grow: Some(Tokenized::Literal(0.0)),
                    flex_basis: Some(Tokenized::Literal(FwLength::Auto)),
                    ..Default::default()
                },
            );
            t.add_child(card, scroller);
            let content = t.new_node();
            t.set_style(
                content,
                &StyleRules {
                    min_width: Some(Tokenized::Literal(FwLength::Percent(100.0))),
                    flex_shrink: Some(Tokenized::Literal(0.0)),
                    ..Default::default()
                },
            );
            t.add_child(scroller, content);
            let grid = t.new_node();
            t.set_author_style(
                grid,
                &StyleRules {
                    display: Some(DisplayKind::Grid),
                    grid_template_columns: Some(vec![TrackSize::Auto; row.len()]),
                    ..Default::default()
                },
            );
            t.add_child(content, grid);
            for &w in row {
                let n = t.new_node();
                let text = Rc::new(std::cell::Cell::new(w));
                let tw = text.clone();
                t.set_text_measure_fn(
                    n,
                    Rc::new(move |wrap| {
                        let w = tw.get();
                        let width = match wrap {
                            WrapWidth::Definite(x) => x.min(w),
                            WrapWidth::MinContent => w.min(20.0),
                            WrapWidth::MaxContent => w,
                        };
                        Size { width, height: (w / width.max(1.0)).ceil().max(1.0) * 10.0 }
                    }),
                );
                t.add_child(grid, n);
                cells.push(n);
                texts.push(text);
            }
        }
        Tables { t, root, cells, texts }
    }

    /// REGRESSION: a scroll-x table never kept its columns (its width
    /// follows them, so it is never "given"), so one changed table
    /// re-measured every scroll-x table on the page: all 14 on the docs
    /// app's Table page, each pass. A clean one in a scroller whose width
    /// is set from outside keeps them.
    #[test]
    fn regression_one_changed_scroll_x_table_repins_only_itself() {
        let rows = vec![vec![60.0, 90.0, 40.0], vec![200.0, 180.0, 90.0], vec![30.0, 30.0, 30.0]];
        let mut t = scroll_tables(&rows);
        t.t.compute(t.root, 400.0, 600.0);
        let pins = t.t.table_pins;

        // The middle table (overflowing its scroller) gets wider content.
        t.texts[4].set(260.0);
        t.t.mark_dirty(t.cells[4]);
        t.t.compute(t.root, 400.0, 600.0);
        assert_eq!(t.t.table_pins, pins + 1, "only the changed table is measured again");

        let mut changed = rows.clone();
        changed[1][1] = 260.0;
        let mut fresh = scroll_tables(&changed);
        fresh.t.compute(fresh.root, 400.0, 600.0);
        assert_eq!(cell_frames(&t), cell_frames(&fresh));
    }

    /// A new viewport moves every scroller's width: kept columns would be
    /// resolved for the old one, so every scroll-x table is measured again,
    /// whether it fits its scroller or overflows it.
    #[test]
    fn scroll_x_tables_follow_a_new_viewport() {
        let rows = vec![vec![60.0, 90.0, 40.0], vec![200.0, 180.0, 90.0]];
        let mut t = scroll_tables(&rows);
        t.t.compute(t.root, 400.0, 600.0);
        for (w, changed) in [(520.0, false), (300.0, true), (700.0, false)] {
            let mut rows = rows.clone();
            if changed {
                t.texts[0].set(120.0);
                t.t.mark_dirty(t.cells[0]);
            }
            if t.texts[0].get() == 120.0 {
                rows[0][0] = 120.0;
            }
            t.t.compute(t.root, w, 600.0);
            let mut fresh = scroll_tables(&rows);
            fresh.t.compute(fresh.root, w, 600.0);
            assert_eq!(cell_frames(&t), cell_frames(&fresh), "at {w}");
        }
    }

    /// The docs page's shape: a `100%` root, then a row of the content
    /// column (grows and shrinks, min 0) and a fixed 200 sidebar; the
    /// tables stack in the content column. `sidebar` styles the sidebar.
    fn page_of_tables(widths: &[[f32; 2]], sidebar: StyleRules) -> Tables {
        use runtime_shared::FlexDirection;
        let mut t = tables(widths, None);
        let page = t.root;
        let root = t.t.new_node();
        t.t.set_author_style(
            root,
            &StyleRules {
                width: Some(Tokenized::Literal(FwLength::Percent(100.0))),
                flex_direction: Some(FlexDirection::Column),
                ..Default::default()
            },
        );
        let row = t.t.new_node();
        t.t.set_author_style(
            row,
            &StyleRules { flex_direction: Some(FlexDirection::Row), ..Default::default() },
        );
        t.t.add_child(root, row);
        t.t.set_author_style(
            page,
            &StyleRules {
                flex_direction: Some(FlexDirection::Column),
                flex_grow: Some(Tokenized::Literal(1.0)),
                flex_shrink: Some(Tokenized::Literal(1.0)),
                min_width: Some(Tokenized::Literal(FwLength::Px(0.0))),
                ..Default::default()
            },
        );
        t.t.add_child(row, page);
        let side = t.t.new_node();
        t.t.set_author_style(side, &sidebar);
        t.t.add_child(row, side);
        t.root = root;
        t
    }

    fn fixed_sidebar() -> StyleRules {
        StyleRules {
            width: Some(Tokenized::Literal(FwLength::Px(200.0))),
            min_width: Some(Tokenized::Literal(FwLength::Px(200.0))),
            flex_shrink: Some(Tokenized::Literal(0.0)),
            ..Default::default()
        }
    }

    /// REGRESSION: the docs app's tables sit in a content column beside a
    /// fixed sidebar under a `100%` root, which `width_is_given` didn't
    /// recognise, so no table there ever kept its columns. The column takes
    /// what the row leaves whatever it holds, so one changed table re-pins
    /// only itself, here and across a new viewport.
    #[test]
    fn regression_table_beside_a_fixed_sidebar_keeps_its_columns() {
        let widths = [[60.0, 90.0], [40.0, 120.0], [80.0, 30.0]];
        let mut t = page_of_tables(&widths, fixed_sidebar());
        t.t.compute(t.root, 700.0, 600.0);
        let pins = t.t.table_pins;

        t.texts[3].set(260.0);
        t.t.mark_dirty(t.cells[3]);
        t.t.compute(t.root, 700.0, 600.0);
        assert_eq!(t.t.table_pins, pins + 1, "only the changed table is measured again");
        let mut fresh = page_of_tables(&[[60.0, 90.0], [40.0, 260.0], [80.0, 30.0]], fixed_sidebar());
        fresh.t.compute(fresh.root, 700.0, 600.0);
        assert_eq!(cell_frames(&t), cell_frames(&fresh));

        t.t.compute(t.root, 500.0, 600.0);
        fresh.t.compute(fresh.root, 500.0, 600.0);
        assert_eq!(cell_frames(&t), cell_frames(&fresh), "after a new viewport");
    }

    /// A sidebar sized by its content makes the content column's width
    /// depend on what the row holds: a changed table still measures every
    /// table, and the frames match a fresh tree.
    #[test]
    fn table_beside_a_content_sized_sidebar_is_measured_again() {
        let widths = [[60.0, 90.0], [40.0, 120.0]];
        let mut t = page_of_tables(&widths, StyleRules::default());
        t.t.compute(t.root, 700.0, 600.0);
        let pins = t.t.table_pins;

        t.texts[0].set(150.0);
        t.t.mark_dirty(t.cells[0]);
        t.t.compute(t.root, 700.0, 600.0);
        assert_eq!(t.t.table_pins, pins + 2);
        let mut fresh = page_of_tables(&[[150.0, 90.0], [40.0, 120.0]], StyleRules::default());
        fresh.t.compute(fresh.root, 700.0, 600.0);
        assert_eq!(cell_frames(&t), cell_frames(&fresh));
    }

    /// The allocation-free walks backends run every pass see exactly the
    /// children the allocating accessors return, through a contents node.
    #[test]
    fn for_each_child_matches_children_of() {
        let mut t = LayoutTree::new();
        let root = t.new_node();
        let a = t.new_node();
        let anchor = t.new_contents_node();
        let b = t.new_node();
        let c = t.new_node();
        t.add_child(root, a);
        t.add_child(anchor, b);
        t.add_child(anchor, c);
        t.add_child(root, anchor);
        t.compute(root, 300.0, 300.0);
        for n in [root, a, anchor, b] {
            let mut seen = Vec::new();
            t.for_each_child(n, |c| seen.push(c));
            assert_eq!(seen, t.children_of(n));
            let mut logical = Vec::new();
            t.for_each_logical_child(n, |c| logical.push(c));
            assert_eq!(logical, t.logical_children_of(n));
        }
    }

    /// REGRESSION: at a new width every table laid the whole tree out three
    /// times: with its old columns, unpinned, and pinned again. A table
    /// whose width comes from outside needs neither the first nor the
    /// unpinned one, so a resize costs two passes.
    #[test]
    fn regression_a_resize_lays_a_page_of_tables_out_twice() {
        let widths = [[60.0, 90.0], [40.0, 120.0], [80.0, 30.0]];
        let mut t = tables(&widths, None);
        t.t.compute(t.root, 400.0, 600.0);
        let passes = t.t.taffy_passes;
        t.t.compute(t.root, 300.0, 600.0);
        assert_eq!(t.t.taffy_passes, passes + 2);
        let mut fresh = tables(&widths, None);
        fresh.t.compute(fresh.root, 300.0, 600.0);
        assert_eq!(cell_frames(&t), cell_frames(&fresh));
    }

    /// Nested tables across resizes, narrower and wider, match a fresh tree:
    /// the inner table is unpinned even though its width comes from the
    /// outer one, which measures it.
    #[test]
    fn nested_tables_follow_resizes() {
        let mut t = tables(&[[50.0, 0.0], [40.0, 60.0]], Some([30.0, 140.0]));
        t.t.compute(t.root, 400.0, 600.0);
        for w in [180.0, 520.0, 260.0] {
            t.t.compute(t.root, w, 600.0);
            let mut fresh = tables(&[[50.0, 0.0], [40.0, 60.0]], Some([30.0, 140.0]));
            fresh.t.compute(fresh.root, w, 600.0);
            assert_eq!(cell_frames(&t), cell_frames(&fresh), "at {w}");
        }
    }
}
