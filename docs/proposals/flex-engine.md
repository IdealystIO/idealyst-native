# Proposal: an idealyst-owned flex layout engine

Native backends (macOS, iOS, Android, Linux, Windows, terminal, CPU and the
wgpu engine) lay out through `crates/runtime/layout` (`runtime-layout`),
which wraps Taffy 0.16.0. This proposal reviews Taffy and how idealyst
drives it, finds where the two fight, and proposes how idealyst can own
its layout engine.

> **Status: not adopted. Decided 2026-12-07: idealyst stays on Taffy for
> now.** The engine design below is parked. The wrapper and backend costs
> it found ([§4](#4-where-taffys-design-fights-idealyst), and option A in
> [§6](#a-keep-taffy-upstream-and-fix-around-it)) are fixable on Taffy and
> are the work to do instead.

The web DOM backend lays out with the browser's CSS and does not link
Taffy (`cargo tree` on `backend-web` and `runtime-core` shows neither
`runtime-layout` nor `taffy`). The only wasm build that ships Taffy is the
wgpu-on-web host. **Owning the engine does not change the DOM web bundle**;
the browser stays the reference every native engine must match.

---

## 1. Summary

- **Taffy is a good spec implementation with a generic memo, not an
  incremental engine.** Each node has a 9-slot measure cache plus one
  final-layout slot, keyed on exact float inputs. "Dirty" means "cache
  cleared", and it propagates to every ancestor. There are no relayout
  boundaries, no per-property dirty classes, and no list of changed frames.
  Every compute walks the whole tree in the rounding pass.
- **The flex algorithm itself is fast.** On an M3 Max, a cold layout of a
  351-node list screen takes 0.34 ms, and a one-leaf text change on a
  3,500-node tree takes 0.08 ms ([§4.1](#41-measurements)).
- **The cost idealyst pays is around the engine:**
  - Text is measured about 8 times per leaf per cold pass, but only 2
    distinct wrap widths are ever asked for. Android needed a memo to come
    down from 55–120 ms to 1–4 ms for a 24-row list.
  - A no-op compute of 3,856 views on macOS takes 41 ms, against 0.03 ms
    for a no-op Taffy pass of a similar tree. The wrapper and its extra
    passes cost that, not Taffy.
  - Backends walk every view after every pass to find what moved.
  - `runtime-layout` keeps **25 side tables** beside the `TaffyTree` to
    give it things it lacks: a logical tree for `display: contents`,
    hoisted-removal bookkeeping, a default `max-width: 100%` clamp,
    revert-on-restyle seeds, and table column sizing.
- **Recommendation: fork and own.** Vendor Taffy's flexbox algorithm, and
  freeze its grid, into an idealyst crate. Replace the tree, storage,
  style input, cache and dirty layers with an idealyst design built for
  fine-grained reactivity. Keep `LayoutTree` as the seam, so backends
  move one at a time.
  - First, build the conformance harness and the benchmark, which every
    option needs.
  - Don't do a clean-room rewrite: it costs months of re-finding spec edge
    cases Taffy already handles, and it buys nothing the fork doesn't.
  - Rough effort is 6–9 weeks to a forked engine at parity, with the new
    tree, cache and dirty model.

---

## 2. Taffy 0.16 as idealyst builds it

idealyst enables `std, flexbox, block_layout, grid, taffy_tree` with
default features off. So `calc` is off (a `calc()` length resolves to 0),
and `content_size`, `float_layout` and `detailed_layout_info` are off too.

### 2.1 Tree and dispatch

- Algorithms reach the tree through traits:
  - `TraversePartialTree`: children of a node.
  - `LayoutPartialTree`: style access, writing unrounded layout, and
    `compute_child_layout(node, LayoutInput) -> LayoutOutput`.
  - `CacheTree`, `RoundTree`, and one container trait per algorithm.
- Every recursion goes through `compute_child_layout`, which `TaffyTree`
  wraps in `compute_cached_layout` (`compute/mod.rs:333`).
- A node is dispatched by `(display, has_children)`. **A childless node
  always goes to the measure function, whatever its `display`.**
- `TaffyTree` storage is three parallel SlotMaps (node data, children
  `Vec<NodeId>`, parent), plus a hashed map for node contexts.
- Each node is about 1.1–1.2 KB: `Style` 552 B, `Cache` 392 B, and two
  `Layout`s (unrounded and final) at 76 B each.

### 2.2 Style

- `Style` is 552 B. About 240 B is the box model: inset, size, min/max,
  margin, padding, border and gap, each an 8-byte tagged `CompactLength`.
- **About 350 B is grid**: six heap `Vec`s, an optional `Vec`, and two
  64 B placement lines with `String` names. Every node carries it, and
  cloning a `Style` allocates when grid fields are set.
- `set_style` takes the whole `Style` by value and marks the node dirty
  **unconditionally**, even when the new style is equal
  (`taffy_tree.rs:906`). Changing one field means cloning 552 B and
  clearing caches up the tree. idealyst works around this by comparing
  before it calls.

### 2.3 Cache and invalidation

- Per node, the cache has **9 measure slots** (ComputeSize: size only,
  baselines are lost on a hit) and **1 final-layout slot**
  (PerformLayout).
- The key is the known dimensions, or else the available space, plus
  parent-size and definiteness bits. Floats compare bit for bit, so a
  0.01 px change in available width is a miss. There is no range reuse of
  the kind Yoga does ("a width of 300 fits, so any width above 300 gives
  the same answer").
- `mark_dirty` clears the node's whole cache and walks up, stopping at the
  first ancestor already empty. Siblings and descendants keep their
  caches.
- Beyond this memo there is **no incremental structure**: no relayout
  boundaries, no per-axis dirtiness, no "only my position changed"
  short-cut.
- A compute always starts at the root. Clean subtrees hit their final
  slot. Two whole-tree costs remain on every compute:
  - `round_layout` visits every node.
  - `display: none` subtrees are re-walked whenever an ancestor is dirty.

### 2.4 Flexbox

The algorithm follows CSS Flexbox §9 in order:

1. generate items
2. available space
3. flex base sizes
4. collect lines
5. container main size
6. resolve flexible lengths
7. hypothetical cross sizes
8. baselines
9. cross sizes, stretch, auto margins, alignment
10. final layout of each child, then absolute children

Worst case per in-flow child, per container run:

| Call | Why | When skipped |
|---|---|---|
| ComputeSize: base size | flex basis from content | definite basis |
| ComputeSize: min-content | automatic minimum (`min-size: auto`) | a min size is set, or overflow isn't visible |
| ComputeSize: intrinsic contribution | the container is itself being sized under min/max-content | usually a cache hit |
| ComputeSize: hypothetical cross size | cross size from content | stretched item, single line, definite cross size |
| PerformLayout: baseline | row baseline alignment | fewer than two baseline-aligned items |
| PerformLayout: final | place the child | never |

Every distinct question a parent asks of a container reruns the whole
algorithm over the container's children. Only the 9-slot memo keeps this
from being exponential in depth.

Each uncached run allocates a `Vec<FlexItem>` (about 260 B per item) and
a `Vec<FlexLine>`, plus more for absolute children. Nothing is pooled
across runs.

### 2.5 Measure path

`compute_leaf_layout` (`compute/leaf.rs`) applies padding, border and
min/max, then calls the content measure. Two things matter here:

- On PerformLayout it calls the measure with known dimensions cleared
  (`:139–146`), so **the final layout always measures again**.
- A leaf returns no baseline; a text measure has to supply one itself.

A text leaf in an auto-sized row typically gets about 4 measure calls per
parent run: max-content width, min-content width, height at the flexed
width, and final layout. Ancestors' own measure passes multiply that.

### 2.6 Grid, block, rounding

- **Grid** is about 4,800 code lines, plus 1,400 for grid style. Each run
  allocates 8 or more `Vec`s (and `String` clones) and reruns track
  sizing up to 4 times. There is no subgrid. In-place min/max-content
  tracks are clamped to the grid's width.
- **Block** layout is chosen only for `display: block`/`flow-root` with
  children. idealyst never uses either, because its seed makes every node
  flex.
- **Rounding** is Yoga-style: cumulative absolute positions are rounded,
  and sizes are derived from rounded edges, so neighbours never gap. It
  reads the unrounded layout, writes the final one, and visits every node
  on every run.

### 2.7 Size

`src/` is 30.5k lines. Counting code lines only:

| Part | Lines |
|---|---|
| flexbox | about 2,440 (1,950 without the balance module) |
| grid | about 4,800, plus 1,400 for grid style |
| block | 1,460 |
| absolute positioning | 650 |

A flex-only subset (flex, leaf, root/cache/round, alignment, sizing
keywords, tree types, a style subset, geometry) is about **5,000–6,000
code lines**, a quarter of Taffy. Taffy is MIT-licensed, so forking it
needs only the notice.

Known gaps against browsers:

- no `display: contents`
- flex basis floored by padding and border, deliberately against spec
- baseline alignment in rows only
- no `visibility: collapse`
- no writing modes
- no root auto margins

---

## 3. How idealyst drives Taffy

### 3.1 The seam

`LayoutTree` in `crates/runtime/layout/src/lib.rs` is the only place
Taffy is named. The one exception is a test in
`crates/ui/idea-ui/src/components/surface.rs` and its dev-dependency.

Only `AvailableSpace` and `Size` leak through the API. The seam is about
35 functions:

| Group | Functions |
|---|---|
| Create and remove | `new_node`, `new_contents_node`, `blockify_root`, `remove_node` |
| Children | `add_child`, `add_child_at_index` (moves, like `insertBefore`), `remove_child` |
| Queries | `children_of`, `logical_children_of`, `parent_of`, `is_root`, `is_absolute` |
| Style | `set_style` (merge), `set_author_style` (complete; dropped fields revert), `set_flex_shrink`, `set_intrinsic_size`, `set_animated_max_height`, `set_safe_area_extra`, `set_keyboard_padding`, `set_root_axes_wrap` |
| Scroll | `set_overflow_scroll`, `set_overflow_scroll_axis`, `mark_hoisted_portal`, `scroll_content_extent` |
| Measure and compute | `set_measure_fn`, `mark_dirty`, `is_dirty`, `compute(root, w, h)`, `measure_main`, `frame_of` |

`MeasureFn` is
`Rc<dyn Fn(Size<Option<f32>>, Size<AvailableSpace>) -> Size<f32>>`.

The busiest call sites across backends are `frame_of` (94), `new_node`
(79), `mark_dirty` (61) and `compute` (55).

### 3.2 Storage and style translation

Beside the `TaffyTree<()>`, `LayoutTree` keeps 25 side tables keyed by
`NodeId`:

- the `auto_width` / `auto_height` / `auto_max_width` intent sets
- a full logical tree (`logical_children`, `logical_parent`) and the
  contents nodes
- hoisted-removal bookkeeping (`held`, `stale_hoists`, `dropped`)
- author, safe-area and keyboard padding
- six table-grid tables
- the `measure_inputs` strings
- `declared`: a 29-bit mask plus a **full cloned `taffy::Style` seed per
  styled node**

A restyle (`write_style`, `:1317`) merges into a clone of the current
Taffy style one property at a time. `set_author_style` also reverts any
field the previous style declared and this one omits. Taffy's `set_style`
is called only when the style actually changed (`:1701`); that fixed
paint-only restyles dirtying layout.

Every restyle also builds a `text_measure_inputs` string with `format!`.
When it changes, the node is marked dirty so a font change re-measures
(3f23ca7a5). Tokens are resolved to values before they reach Taffy; a
theme change works because the backend's style effect runs again.

### 3.3 Compute, dirtiness and frames

- All dirtiness is Taffy's. `compute` always runs Taffy from the given
  root, and **rewrites the root's style on every call** (it bakes the
  viewport into `Auto` axes, `:2299`), so the root is always dirty.
- Extra full passes come from:
  - table grids: one per nesting level, plus an isolated compute per cell
  - the `width: %` with px `max_width` second pass, which also leaves
    those nodes dirty
- runtime-layout emits no list of changed frames. Each backend walks its
  own views after a compute, calls `frame_of`, and diffs against what it
  last applied. on_layout fires from that loop.

| Backend | When it computes | Frame apply | Text measure |
|---|---|---|---|
| macOS | coalesced, whole host root and portal roots | walks all reachable views, re-frames changed ones | `cellSizeForBounds:`, width only, no cache |
| iOS | coalesced, skips clean roots | iterates all views, skips unchanged | `UILabel sizeThatFits:`, no cache |
| Android | Choreographer frame, **every root every pass** | all views in one JNI batch, no diff | `RustLabel.measureSize` over JNI, per-pass memo on (view, wspec, hspec) |
| Linux | in `size_allocate`; host pumps `queue_allocate` **every 16 ms** | every node | GTK → Pango, GTK's own cache |
| Windows | lazily on paint and `WM_SIZE` | all frames stored | pure-Rust `WrapPlan` over word widths measured once |
| Terminal / CPU / GPU | every rendered frame | painter reads frames | cell math / none / text reshaped on every call |

**Animation.** Transforms, opacity and colour never enter layout.
`MaxHeight` is the only animated layout property. macOS runs a full
synchronous layout pass per tick for it; iOS snaps to the end value;
Android and the GPU engine ignore it. Anything that writes a layout style
from a signal every frame, such as drag-to-resize, pays a full pass per
frame.

### 3.4 The grid path

| Path | Who uses it | Engine |
|---|---|---|
| CSS grid | idea-ui `Grid`, `field_grid`, the portal FullScreen container, the one-cell grid from `blockify_root`, table SDK track modes (`Px`, `minmax`, `FitContent`, `MaxContent`) | Taffy grid; tracks translated at `:3236–3291` |
| Table grid (`table-layout: auto`) | the table SDK's default all-`Auto` mode | idealyst's own code: each cell measured max-content in isolation, a bisected water-fill (`table_column_widths`, `:3130`), columns pinned to px tracks, relayout outermost first |
| Native `virtual_grid` | virtualized tables | Taffy sees only the scroller (fill seed plus `grid_intrinsic_measure`); cell geometry is `GridMetrics` in runtime-shared |

The table path measures max-content because the GPU text engine reports a
min-content of about 0.

### 3.5 Workarounds idealyst carries

Each of these exists because Taffy's model differs from what idealyst
needs, or from the browser:

1. **The node seed.** Every node starts as a stretched flex column with
   a default `max-width: 100%` clamp, so text wraps the way it does on
   web. The clamp is lifted for:
   - absolute boxes
   - `aspect_ratio`
   - an explicit non-`FitContent` width
   - horizontal-scroll content
   - a negative side margin (a911e0e25)
   - `flex_shrink: 0` in a row (a87343556)

   It is re-derived when a style applies, when a node is linked, and when
   the parent's direction changes.
2. **Viewport baking.** The viewport is written into a root's `Auto` axes
   and reverted when the node is reparented.
3. **Width floor.** A declared px width becomes a `min_width` floor.
4. **Grid defaults.** Grid items get `min-width: 0`; grids get
   `justify: stretch`.
5. **`max_lines`.** It maps to `overflow: hidden`, so truncated text can
   shrink.
6. **Sticky boxes.** They lay out in flow; their insets are pin
   thresholds.
7. **Containing blocks.** `frame_of` re-bases absolute boxes into parent
   space, because Taffy positions them against their containing block
   (`:2860`).
8. **Dropped properties.** A property the new style omits reverts on
   restyle, because Taffy replaces the whole style.
9. **Hoisted removal.** A removed node stays "held" while Taffy's stale
   `hoisted_children` still names it; otherwise the next compute panics
   with a SlotMap error.
10. **Guarded child edits.** `remove_child` and moves are guarded against
    Taffy's panics and duplicate children.
11. **`display: contents`.** It is emulated: a contents node is a Taffy
    slot that is never linked, and its children are spliced into the
    nearest real ancestor. `blockify_root` gives a root anchor a box (a
    one-cell grid when it has one child). Keyed reorders used to
    duplicate children until this existed. wgpu, Linux, terminal and CPU
    don't have it yet.
12. **Horizontal-scroll content** is sized `max-content`.
13. **The scroll fill seed.** Scroll viewports get `overflow: scroll`
    plus `flex_basis: 0; flex_grow: 1`. This diverges from web, and it
    caused 028dddd12 and c9647fcd1.
14. **A second pass** for a capped percentage width.
15. **`FitContent`** keeps the clamp.
16. **Padding recombination.** Safe-area and keyboard padding are
    recombined with author padding.
17. **Table column sizing** lives outside Taffy ([§3.4](#34-the-grid-path)).
18. **Measure contracts** each backend learned the hard way:
    - An external scroller reports a min-content width of 0.
    - Android never sends `EXACTLY 0`.
    - macOS never passes a min-content height to the text cell (that
      flex-shrank every paragraph to a sliver).
    - Every native control needs a measure function, or it becomes a
      0×0 hit region.

The fix history of runtime-layout, about 26 commits, comes down to three
causes:

- Whole-style replacement: dropped properties, and the font re-measure.
- A flex item's automatic minimum being its content: the scroll seeds,
  and a table holder that grew to all its rows.
- Taffy's measure-cache key: the 0.7–0.11 min-content leak (dc494f509).

Two other entries were not Taffy's fault:

- The table-grid nondeterminism was a `HashMap` iteration order in
  idealyst's own table pass. A 600,000-step incremental-vs-fresh fuzz run
  proved Taffy exact.
- Recycled SlotMap ids broke the GPU text store.

---

## 4. Where Taffy's design fights idealyst

### 4.1 Measurements

The bench is a standalone release build of Taffy 0.16.0 with idealyst's
features, on an Apple M3 Max. Each row of the tree is
`icon | column(title, subtitle) | button(label)`. Text leaves use a fake
wrapping measure that counts its calls. Times are medians of 21–51 runs.
The source is in the session scratchpad; a committed version is part of
Phase 0.

| Scenario | 351 nodes | 3,501 nodes | Measure calls per pass (351 / 3,501) |
|---|---|---|---|
| Cold full layout | 342 µs | 3,543 µs | 1,200 / 12,000 |
| Warm, nothing dirty | 2.2 µs | 29.5 µs | 0 / 0 |
| One title's text changed (`mark_dirty`) | 10.3 µs | 77.5 µs | 6 / 6 |
| `set_style` with an **equal** style, one leaf | 10.2 µs | 77.5 µs | 6 / 6 |
| One row's padding animated | 29.0 µs | 290.5 µs | 0 / 0 |
| Root width animated | 261 µs | 2,758 µs | 850 / 8,542 |

- **Cold layout measures each text leaf 8 times, but only 2 distinct wrap
  widths are ever asked for.** 1,200 calls produce 300 distinct
  (leaf, width) text layouts. Taffy's cache keys on the full input,
  including available height, which text ignores. A text cache keyed by
  wrap width would cut text shaping by **4×**. On Android, each shaping
  is a JNI round-trip.
- **An equal `set_style` costs as much as a real change.** idealyst
  already guards against this; a per-property setter would make the guard
  structural.
- **A single change costs O(siblings along the dirty path).** A one-leaf
  change in the 3,501-node tree re-runs the root's flex over all 500 rows
  (as cache hits): 77 µs where 10 µs is the cost at 50 rows. Animating one
  row's padding costs 290 µs per frame at 500 rows, with zero measures.
  Every other row's position is recomputed through the root's algorithm.
- **A no-op compute is O(n)** (29.5 µs at 3,501 nodes) because rounding
  visits every node. That's small next to the 41 ms macOS no-op pass.
  **That gap is in the wrapper and backends, not in Taffy**: the root is
  rewritten every compute, table and percent passes run again, and frames
  are walked. It has not been attributed phase by phase yet; Phase 0 does
  that.

### 4.2 Points of friction

| Area | What Taffy does | What idealyst needs |
|---|---|---|
| Fine-grained reactivity | whole-`Style` setter; any change clears caches up to the root | per-property setters with equality built in, and dirty classes: a paint-only change goes nowhere; a change that moves only children (`justify_content`, `gap` in a definite box) relays out the node without invalidating ancestors' measure caches |
| Per-frame layout animation | each tick is a root-down pass whose cost grows with the siblings on the path | relayout boundaries: a box whose size can't depend on its content (definite width and height, a stretched item in a definite parent, a scroll viewport) stops invalidation; the next pass starts there |
| Measurement | about 8 calls per text leaf per cold pass, keyed on the full input; final layout always re-measures | a per-leaf cache keyed by wrap width (min-content, max-content, definite width) with a content generation, and a batch entry point for JNI |
| Cache granularity | 9+1 slots per node, exact float bits | separate intrinsic results (min/max-content, which don't depend on constraints) from height-for-width and final layout; an optional quantized key |
| Allocation | `Vec<FlexItem>`/`Vec<FlexLine>` per uncached run; 552 B style clones; grid `String`s | pooled scratch per depth; a compact flex-only style with grid boxed beside it |
| Tree ownership | Taffy owns the only tree; idealyst mirrors a logical tree, contents splicing and hoist bookkeeping in 25 side tables | one tree that knows `display: contents`, logical order, held removals and generational ids |
| Output | backends diff every frame themselves | compute returns the nodes whose rounded frame changed; on_layout and frame apply read that |
| No-op cost | O(n) rounding every pass | O(dirty): a clean tree computes in O(1) |
| Defaults | CSS initial values; idealyst seeds and re-derives its own | idealyst's defaults (flex column, stretch, the `max-width` clamp and its lift rules) built into the engine, not seeded per node |
| wasm size | not in the DOM bundle | no pressure; only wgpu-on-web ships it |
| Correctness | exact and deterministic (fuzz-proven); a few spec gaps | must keep exactness; that's the bar for any replacement |

---

## 5. Design

The engine is a new crate (working name `runtime-flex`) under
`crates/runtime/`, used only by `runtime-layout`. Backends keep calling
`LayoutTree`.

### 5.1 Scope: flex, plus grid behind it

- **Flex** is the engine's own, and it gets all the optimization work.
- **Grid** keeps its current behaviour: Taffy's grid algorithm vendored
  into the crate, adapted to the new tree trait, and otherwise frozen.
  - Grid is a quarter of the code, and idealyst uses it for a few
    containers (author grids, forms, tables, the one-cell blockify grid).
  - Rewriting it buys nothing measurable today.
  - The blockify grid should become a plain flex box. A one-cell
    `minmax(0, 1fr)` grid is a flex column with `min-height: 0` on its
    child.
- **Table column sizing** moves into the engine as a grid sizing mode
  (`table-layout: auto`). It works on the tree as it stands, rather than
  the current pin, isolate and relayout cycle. Cells keep being measured
  at max-content.
- **Block, float and calc are dropped.** idealyst never uses them.

### 5.2 Tree and storage

- **Generational ids.** An id is a `u32` index plus a `u32` generation.
  A stale id is caught and panics loudly, as the reactive kernel's
  handles do. This removes the recycled-SlotMap-id class of bugs.
- **Struct of arrays, by temperature:**
  - hot layout data: compact style, dirty bits, parent and child range
  - cache
  - output: unrounded and rounded frame, and a "frame changed" bit
  - cold data: grid style, measure function, debug name

  Iterating children in the flex loop touches only the hot arrays.
- **One tree with `display: contents` built in.** Contents nodes stay in
  the tree, and the algorithm iterates their children in place. This
  replaces `logical_children`, `logical_parent`, contents splicing and
  `blockify_root`'s re-linking.
- **Removal is explicit.** A node removed from the tree is freed at the
  end of the next compute. That replaces the `held`, `stale_hoists` and
  `dropped` bookkeeping, and the SlotMap panics it guards against.

### 5.3 Style input

- **A compact `FlexStyle`** (target about 128 B, measured in Phase 1)
  holds display, position, direction, wrap, the alignment keywords,
  grow/shrink/basis, size, min/max, margin, padding, border, inset, gap,
  aspect ratio and overflow. Lengths stay 8-byte tagged.
- **Grid style** is an `Option<Box<GridStyle>>` in the cold arrays.
- **Per-property setters**, generated from one table: `set(node, Prop,
  Value) -> Changed`. Each compares before writing and classifies the
  change:

| Class | Examples | Invalidates |
|---|---|---|
| none | equal value | nothing |
| children-only | `justify_content`, `align_items`, `align_content`, `gap` in a box with a definite size | the node's final layout only; its measure cache and its ancestors are kept |
| self-position | `inset` on a relative box, `align_self` in a definite parent | the parent's final layout only |
| size | width, padding, flex factors, content | the measure caches up to the nearest relayout boundary |

  This classification is the point of owning the style input. It is also
  where the conformance suite has to be strictest ([§5.7](#57-testing)):
  a property placed in a class too cheap for it is a stale-layout bug.
- **`set_author_style` stays a whole-style diff** at the seam, but it is
  lowered to per-property setter calls. The revert-on-drop rule becomes
  "an undeclared property is set back to the engine's default". That
  replaces the cloned seed per node.
- **idealyst's defaults move into the engine.** The default is a
  stretched flex column. The `max-width: 100%` clamp becomes an engine
  rule, `ClampToParent`, evaluated in the algorithm with today's lift
  conditions (explicit width, absolute, aspect ratio, negative side
  margin, `flex_shrink: 0` in a row, scroll content). It is no longer
  derived per node and re-derived on link and reparent, so `auto_*` and
  `declared` go away.
- **Tokens** are resolved before they reach the engine, as now. The
  engine takes px and percentages; theme changes keep flowing through the
  backend's style effect.

### 5.4 Incremental and dirty tracking

The engine stays independent of the reactive kernel: no signals inside
it. The kernel's job ends where it does today. A style effect calls a
setter, and the backend schedules a compute at the next flush.

The engine gives that flush what the kernel's fine grain already
promises:

- **Dirty bits per node:**
  - `LAYOUT`: relay out this node.
  - `MEASURE`: this node's intrinsic results are stale.
  - `DESCENDANT`: there is work below this node.
- **Relayout boundaries.** A `MEASURE` change walks up only to the nearest
  node whose outer size cannot depend on its content:
  - definite width and height
  - a stretched item in a definite parent
  - a scroll viewport
  - a root

  That node gets `LAYOUT`. This is Flutter's relayout boundary, decided
  per pass from resolved style.
- **A dirty-root list** replaces "start from the root". Compute visits
  dirty roots in tree order and relays out only them. A clean tree
  computes in O(1); a padding animation on one row costs that row,
  whatever its sibling count.
- **Compute returns the changed frames.** It gives back the nodes whose
  rounded, parent-relative frame changed in this pass. Backends apply
  those, and fire on_layout from them, instead of walking every view.
  This removes the walk-and-diff on every backend, including Android's
  apply-all and Linux's 16 ms pump.
- **The viewport is an input to compute**, not a style written into the
  root, so the root stops being dirty on every call.

### 5.5 The measure API across backends

`MeasureFn` keeps working, so that backends don't all change at once. A
second, richer contract is added for text:

```rust
pub trait ContentMeasure {
    /// Content changed (text, font, image): bump to invalidate.
    fn generation(&self) -> u64;
    /// Size for a wrap width; `None` is max-content.
    fn measure(&self, wrap: WrapWidth) -> Measured; // size + first baseline
}
pub enum WrapWidth { MinContent, MaxContent, Definite(f32) }
```

- **Cache by wrap width.** The engine caches per leaf: min-content and
  max-content once per generation, plus a small LRU of height-for-width
  results. Available height never reaches text. The bench says this turns
  8 calls per leaf into 2.
- **Generations replace the string compare.** A content generation
  replaces the `format!`-built `text_measure_inputs` compare on every
  restyle. Backends bump it when text, font or attributes change.
- **Batch measure.** Min-content and max-content widths don't depend on
  constraints, so the engine can collect every leaf that needs them
  before the flex pass and ask for them in one call:
  `measure_batch(&[(node, WrapWidth)])`. That lets Android cross JNI once
  per pass instead of once per leaf. Backends without a batch
  implementation get it looped.
- **Baselines** come back with the size, which is a prerequisite for
  baseline alignment across text leaves.
- **Measure contracts move into the engine.** The contracts in
  [§3.5](#35-workarounds-idealyst-carries) item 18 become engine rules,
  documented once:
  - Min-content height never reaches text.
  - An external scroller has a min-content width of 0.

  Native controls keep a plain fixed-size measure.

### 5.6 Caching and rounding

- **Three caches per node, not ten slots:**
  - intrinsic: min-content and max-content contribution per axis, valid
    until `MEASURE`
  - height-for-width: a few entries
  - final layout: one entry, keyed by the box size it was laid out at
- **Quantized keys are an option.** Snapping constraint inputs to 1/64 px
  would make near-equal widths hit, and keep results deterministic. It's
  adopted only if the conformance suite shows no difference against the
  browser at device pixel ratios 1, 2 and 3.
- **Pooled scratch.** `FlexItem` and `FlexLine` buffers come from a pool
  per tree depth, kept across passes. The only steady-state allocation
  is growth.
- **Rounding** stays Taffy's cumulative absolute-position algorithm, so
  adjacent boxes share edges, but it runs only over the subtrees laid out
  this pass and those whose absolute origin moved. It sets the "frame
  changed" bit the output list is built from.

### 5.7 Testing

Correctness is the bar. Taffy is exact and deterministic, so the
replacement has to be too.

1. **Differential harness against Taffy.** A random tree generator over
   the public `LayoutTree` seam builds a tree, runs it through both
   engines, and compares every frame within 0.01 px. It also generates
   random edit sequences (style, insert, move, remove, text change) and
   compares again after each one. It runs in CI with a fixed seed, and in
   long local runs. Known, intended differences (the scroll seed, or spec
   gaps the new engine fixes) are listed in the harness, not silently
   accepted.
2. **The incremental-vs-fresh oracle, committed this time.** After every
   edit, a freshly built tree in the same state must give the same frames
   as the edited one. Every dirty class in
   [§5.3](#53-style-input) is checked by this oracle, so a class that is
   too cheap fails. Today the oracle exists only in commit 97969b69c's
   message and in memory; the remnants in `tests/nested_tables.rs` show
   its shape.
3. **Browser fixtures.**
   - Taffy's repository generates about 1,000 of its tests from HTML
     fixtures rendered in headless Chrome (MIT). Import its flexbox and
     grid fixtures and their expectations.
   - Add the WPT `css-flexbox` reference tests the same way: Chrome
     renders each one, and a generator records the boxes.
   - Add a fixture for each workaround in
     [§3.5](#35-workarounds-idealyst-carries), so idealyst's
     web-matching defaults are pinned against the browser that defines
     them.
4. **The existing suite.** runtime-layout's ~110 unit tests and 10
   integration tests are written against the seam. They run unchanged
   against both engines.
5. **A committed benchmark.**
   - `crates/runtime/layout/benches` holds the scenarios in
     [§4.1](#41-measurements) plus real idea-ui trees mounted through
     `host-mock` (the `idea-ui-layout` test harness). It counts measure
     calls, nodes visited and allocations, as well as time.
   - It runs as separate binaries per engine. Linking both engines into
     one binary swung layout times by about 8% in the kernel bench.
   - `PhaseTimer` phases go in the engine (`flex_compute`,
     `flex_measure`, `flex_round`).
6. **Platform checks.** Before a backend flips, it runs:
   - the macOS All Components screen (41 ms baseline)
   - the Android 24-row roster and its label-parity test
   - the iOS `flat_list` sweep

   All are traced with the backend's existing phase timers.

### 5.8 Migration

The `LayoutTree` seam lets this land without backends moving at once.

1. **Engine behind the seam.** `runtime-layout` gets an internal `Engine`
   trait with two implementations: Taffy (today's code) and the new one.
   A cargo feature picks one, with Taffy as the default.
2. **Shadow mode.** In debug builds, `IDEALYST_LAYOUT_SHADOW=1` runs both
   engines on every compute and logs the first differing frame with its
   node path. Running real apps this way (CrewForge, Timely, the
   component screens) finds what fixtures miss.
3. **Additive APIs.** `compute` gains a changed-frames return,
   `ContentMeasure` and `measure_batch` are added, and the viewport
   becomes a compute argument. These are minor bumps; with the Taffy
   engine they run through adapters.
4. **Backends adopt one at a time**, each a separate change verified on
   its platform. The first is Android (largest measure and apply costs),
   then macOS (41 ms no-op), iOS, then the rest.
5. **Flip the default**, then delete the Taffy engine and the side tables
   the new tree makes unnecessary: the logical tree, hoist bookkeeping,
   `declared` seeds and the `auto_*` sets. That last step is a major bump
   of runtime-layout.

---

## 6. Alternatives

### A. Keep Taffy upstream and fix around it

Several wins need no new engine:

- stop rewriting the root's style every compute
- attribute and remove the extra table and percent passes
- add a wrap-width text cache in `runtime-layout` (above the measure
  function)
- add a changed-frames list computed by diffing in one place
- add a dirty-root skip on Android and Linux

That is perhaps **1–2 weeks**, and it probably recovers most of the 41 ms
macOS no-op cost and Android's measure cost.

What it can't do:

- per-property dirty classes or relayout boundaries (Taffy invalidates to
  the root)
- O(1) no-op compute (rounding walks the tree)
- removing the 25 side tables

Upstreaming those would mean redesigning Taffy's cache and tree traits,
which upstream has no reason to take: its users are browsers-in-Rust
(Blitz), Bevy and Zed, not reactive native UI.

**Verdict:** do the parts of this that Phase 0 shows are real, because
they're cheap and needed under any engine. It isn't the end state Nicho
asked for.

### B. Fork and trim Taffy, then own it (recommended)

Vendor flexbox, leaf, alignment, sizing keywords, rounding and grid into
`runtime-flex`, with Taffy's MIT notice. Drop block, float, calc and the
public `TaffyTree`. Then replace the layers that fight idealyst
([§5.2–5.6](#52-tree-and-storage)) while keeping the spec algorithm steps
that are already exact.

The algorithm carries five years of spec fixes. idealyst's own history
(the min-content leak, wrap-reverse, the automatic minimum) shows how
expensive re-finding those is.

| Phase | Work | Rough effort |
|---|---|---|
| 0 | Differential harness, committed oracle, benchmark, browser fixtures; attribute the macOS 41 ms; the cheap wrapper fixes from A | 1–1.5 weeks |
| 1 | Fork, trim, compile behind the `Engine` trait; pass harness and fixtures identically | 1 week |
| 2 | New tree and storage, `display: contents` native, generational ids, compact style, per-property setters | 2 weeks |
| 3 | Dirty classes, relayout boundaries, dirty roots, changed frames, incremental rounding | 1.5–2 weeks |
| 4 | `ContentMeasure`, wrap-width cache, batch measure, engine-native defaults and clamp, table sizing as a grid mode | 1.5 weeks |
| 5 | Shadow mode on real apps; backends adopt; flip default; delete Taffy and side tables | 1–2 weeks, plus platform checks |

That totals about 8–10 weeks of agent-paced work, including platform
verification; 6–9 without the cheap fixes from A.

### C. A new engine from scratch

This is the same architecture as B, with the flex algorithm written fresh
from the spec. It could be leaner, perhaps 3,000 lines for flex, and
free of Taffy's structure.

But the algorithm's structure isn't what costs idealyst. The layers
around it are, and B replaces those. C adds an estimated **6–10 weeks to
reach flex parity**, plus 6–8 for grid (or vendor grid anyway). It risks
regressions in exactly the edge cases the fix history is made of.

**Verdict:** not worth it. If, after B, the algorithm core is still the
bottleneck in the benchmark, rewrite that one module against the same
harness. B makes that a contained change.

---

## 7. Recommendation

**Go with B (fork and own), starting with Phase 0.**

Phase 0 is worth doing whatever is decided afterwards:

- The harness and benchmark decide every later step.
- The cheap fixes help all apps now.
- Attributing the 41 ms tells us how much of the problem is the wrapper
  rather than the engine.

If Phase 0 shows the wrapper fixes recover most of the cost, the case for
B rests on ownership and on removing the 25 side tables, not on speed.
That's still a real case: they're where most of runtime-layout's bugs
came from.

### Risks

- **Correctness drift.** A dirty class that's too cheap gives stale
  layout that only shows after a particular edit. Mitigation: the
  incremental-vs-fresh oracle runs on every class, and shadow mode runs on
  real apps.
- **Divergence from Taffy upstream.** Future spec fixes stop arriving for
  free. Mitigation: the flex steps stay recognizably Taffy's, so upstream
  fixes can be ported by hand; watch Taffy releases.
- **Grid frozen as forked code.** It's code idealyst owns but didn't
  write. Mitigation: it's isolated behind one container trait, and the
  browser fixtures cover it.
- **Platform verification is the slow part.** Each backend flip needs a
  device or simulator run. This is the schedule risk, not the engine.

### Open decisions for Nicho

1. Approve B, A, or Phase 0 only for now.
2. Grid: freeze Taffy's (recommended), or put it in scope for
   optimization too.
3. Whether the scroll fill seed (`flex_basis: 0; flex_grow: 1`) should
   stay as engine behaviour or move to web's model. It's a known
   divergence that has caused two fixes.
4. The crate name (`runtime-flex` is a placeholder).

---

## Appendix: sources

- Taffy 0.16.0 source, `~/.cargo/registry/src/*/taffy-0.16.0/src`:
  `tree/taffy_tree.rs`, `tree/cache.rs`, `compute/flexbox.rs`,
  `compute/leaf.rs`, `compute/mod.rs`, `style/*`.
- `crates/runtime/layout/src/lib.rs` and `crates/runtime/layout/tests/`.
- Backends: `crates/backend/macos/src/imp/mod.rs`,
  `crates/backend/ios/mobile/`, `crates/backend/android/mobile/`
  (`measure_memo_policy.rs`, `scheduler.rs`), `crates/backend/linux/`,
  `crates/backend/windows/`, `crates/gpu-backend/engine/`.
- `git log -- crates/runtime/layout`, especially 97969b69c, 281f47300,
  da0f99e48, 3f23ca7a5, a87343556, a911e0e25, dc494f509.
- `docs/macos-layout-pass-coalescing-plan.md`.
