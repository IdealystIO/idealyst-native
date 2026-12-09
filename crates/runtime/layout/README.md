# runtime-layout

Flex-layout helper for native backends (iOS, Android, macOS). Wraps
[`taffy`](https://crates.io/crates/taffy), a pure-Rust flex engine matching
CSS semantics, and translates `runtime_shared::StyleRules` into Taffy
styles. (This crate depends on `runtime-shared` only — backends do not
depend on `runtime-core`.)

The DOM gives the web backend layout for free. UIKit / AppKit / Android
don't, so each native backend builds a parallel layout tree alongside its
native node tree, runs Taffy when the tree is complete, and applies the
resulting frames to its native views.

## Typical backend integration

```rust
use runtime_layout::{LayoutTree, LayoutNode};

struct MyBackend {
    layout: LayoutTree,
    // (LayoutNode → native view) association is the backend's choice:
    // a Vec, a HashMap keyed by view pointer, or stored alongside the
    // native view in an enum variant.
}

// The structural seam (`runtime_scene::Host`) and the capability traits
// (`runtime_vocabulary::caps::*`) are separate impls over the same struct.
impl Host for MyBackend {
    type Node = MyNode;

    fn insert(&mut self, parent: &mut Self::Node, child: Self::Node) {
        self.layout.add_child(parent.layout(), child.layout());
        attach_native(parent.view(), child.view());
    }
    // … insert_at / remove_child / clear_children / create_anchor / supports_splice
}

impl caps::ViewOps for MyBackend {
    fn create_view(&mut self, _a11y: &AccessibilityProps) -> Self::Node {
        let layout = self.layout.new_node();
        let native = make_native_view();
        MyNode::View { view: native, layout }
    }
}

impl caps::StyleOps for MyBackend {
    fn apply_style(&mut self, node: &Self::Node, rules: &Rc<StyleRules>) {
        self.layout.set_author_style(node.layout(), rules);
        paint_native(node.view(), rules);
    }
}

impl caps::LifecycleOps for MyBackend {
    fn finish(&mut self, root: Self::Node) {
        let (w, h) = self.viewport_size();
        self.layout.compute(root.layout(), w, h);
        // walk and apply frames via the backend's own (LayoutNode → view) map
    }
}
```

## Per-backend gotchas worth knowing

These are documented here because they bite the *next* native backend the
same way:

- **`clear_children` must sync with Taffy.** Removing a child from the
  native parent (`removeFromSuperview`, `removeAllViews`, `removeFromParent`)
  without also calling `remove_child` + `mark_dirty(parent)` leaves Taffy
  with a stale child set and a cached parent size, producing ghost layout.
  See `project_ios_clear_children_taffy_sync` in memory.
- **Intrinsic sizes need `set_measure_fn`.** Native controls with their own
  intrinsic content size (UISwitch, UISlider, TextView, etc.) need a Taffy
  `measure_fn` that returns the platform's intrinsic content size,
  otherwise Taffy lays them out as `0×0` and they fail hit-testing. See
  `project_ios_intrinsic_size_measurer` and `project_android_taffy_layout`
  in memory.
- **Wrapping text takes `set_text_measure_fn`.** A label whose size
  depends only on the width it wraps at gets a `TextMeasureFn`, which is
  handed a `WrapWidth` (min-content, max-content or a definite width) and
  never the offered height. The tree keeps its answers per width until the
  node is next dirty, so the platform is asked once per width instead of at
  each of Taffy's inputs (about 3× fewer calls on list screens). Call
  `mark_dirty` when the text, font or attributes change. Anything that reads
  the offered height keeps a `MeasureFn`. macOS labels and wgpu text use it;
  iOS labels still pass the offered height to `sizeThatFits:`.
- **`bounds.origin` must be preserved on iOS scroll views.** A naive
  `apply_frames` writes to `frame`, which on UIKit resets `bounds.origin`
  (which is `contentOffset`); scroll position jumps to 0 on every layout
  pass. See `project_ios_scrollview_bounds_origin`.
- **iOS insert layout discriminator.** `insert()` decides sync vs deferred
  Taffy layout based on `parent.window != nil`, not a `mounted` flag.
  Mid-build inserts on floating parents would corrupt cached sizes. See
  `project_ios_insert_layout_discriminator`.
- **Android `setTranslationX/Y` is in device px, not dp.** Taffy frames are
  in dp; convert via `dp_to_px` before calling the View setters. See
  `project_android_setTranslation_device_px`.

If you're writing a new native backend, read `docs/backend.md` first and
then come back here. The gotchas above are what you'll hit if you don't.

## Profiling a pass

With the `debug-stats` feature (forwarded by each backend's own
`debug-stats`), `compute` records `layout_*` phase counters in
runtime-shared's debug module:

- `layout_compute`, and `layout_compute_clean` for one that found nothing
  to do
- `layout_taffy_pass`
- `layout_table_levels` and `layout_table_pin`
- `layout_capped_width_pass`
- `layout_text_measure`, `layout_text_measure_hit` and `layout_measure_fn`

On macOS, `IDEALYST_LAYOUT_TRACE=1` prints them after each pass as a
`[layout-phases]` line.

A `compute` of a root that is clean and laid out in the same space as last
time runs no Taffy pass at all.

## Style translation

`LayoutTree::set_author_style(node, rules)` and `LayoutTree::set_style(node,
rules)` share the single point where `runtime_shared::StyleRules` becomes a
Taffy `Style`. Both write the fields `rules` declares (and always `position`,
`display` and the grid fields, which an unset value resets).
`set_author_style` is for the node's complete author style (what
`StyleOps::apply_style` receives): a field the previous author style declared
and the new one leaves out reverts to its value from before the author
declared it, so leaving a stylesheet variant drops its properties as on web.
`set_style` merges a backend's own partial layer (a portal placement, a scroll
content seed) without touching the author's declarations. Adding new layout
properties to the shared style model means extending this translation
alongside whatever native paint changes the backend needs.

Layout-only properties (flex direction, justify, gap, padding, …) go
through Taffy. Paint properties (background color, border color and style,
shadow, …) are the backend's job; this crate has no opinion on them.

Border widths are both. They take layout space, as on web: the box model is
`box-sizing: border-box` on every backend, so a declared size includes the
border, an auto-sized box grows by it, and children start inside it
(`content_box_of`). A backend that insets a leaf's content natively (a
label's text inset, a list's section inset) uses
`StyleRules::content_insets`, which is border plus padding; one that folds
those insets into the leaf's measured size hands this crate
`StyleRules::without_content_insets` so they are not counted twice.

## Positioning and containing blocks

Positioning follows CSS. An unset `position` is `static`: in flow, insets
ignored, and not a containing block. `relative`, `absolute`, `sticky`, and
any box with a non-empty `transform` are containing blocks. A
`position: absolute` box resolves its insets and percentage sizes against
its nearest containing-block ancestor, else the layout root — not against
its direct parent. Taffy carries this natively (`Position::Static`, and
out-of-flow boxes hoisted to their containing block's `hoisted_children`).

`frame_of` is always relative to the node's layout parent (`parent_of`),
because native backends nest each view in its parent's view. Taffy reports
a hoisted box's location relative to its containing block, so `frame_of`
re-bases it by the offsets of the static ancestors in between. The result
can lie outside the parent's bounds (a negative `y` when the containing
block starts above the parent): a backend that clips subviews to their
parent, or hit-tests only inside the parent's frame, will clip or miss such
a box. See `tests/containing_block.rs`.
