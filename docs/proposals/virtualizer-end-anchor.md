# Proposal: an end-anchored virtualizer for chat-style lists

LumiTask #866. Builds on #842 (`8e4c4ec4a`), which keeps the first row
in view in place on web when rows above it change.

**Status:** approved and built. The sections below describe what was
built; "Decisions" records the two open points and how they were
settled.

## What a chat list needs

- Index 0 is the oldest item, and the list opens at its end.
- While the reader is at the end, it stays at the end: when items
  arrive, when the last row grows (a streamed reply), when rows above
  are measured, and when the viewport shrinks (a keyboard opening).
- When the reader has scrolled up, what they are reading stays where it
  is: when older pages are prepended, rows above are measured or grow,
  or new items arrive below.
- The app can tell when the reader nears the start (to page back) and
  whether the list is pinned to the end (to show a "jump to latest"
  button).

Today the app does this with timers (ade's `to_end`, `restore` and
`shown`), and it still jumps.

## API

A new layout setting with two values. It is an enum, not a bool,
because it names which edge the list keeps still:

```rust
/// Which edge of its content a virtualizer keeps still.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ListAnchor {
    /// The list opens at index 0. Today's behaviour.
    #[default]
    Start,
    /// The list opens at its last item and keeps to it: a chat.
    End,
}

flat_list(messages, key, FlatListItemSize::measured(..), render)
    .anchor(ListAnchor::End)
    .on_start_reached(load_older)      // page back
    .start_reached_threshold(600.0)
    .on_at_end(|pinned| show_jump.set(!pinned))
```

In `ui!` these are ordinary props: `anchor = ListAnchor::End`,
`on_start_reached = …`, `on_at_end = …`.

The new names:

- **`.anchor(ListAnchor)`**: on `virtualizer` and `flat_list`, default
  `Start`.
- **`.on_start_reached(Fn())` and `.start_reached_threshold(px)`**: the
  mirror of `on_end_reached`, fired near index 0. It is
  edge-triggered and re-arms the same way, through the shared
  `EndReach` rules applied to the leading edge. It works in both modes.
- **`.on_at_end(Fn(bool))`**: fires `true` when the reader arrives at
  the end and `false` when they leave. "At the end" means within
  `AT_END_TOLERANCE` (2 logical px, which absorbs fractional-pixel
  rounding and rubber-band settle). It works in both modes; in `End`
  mode it is exactly "pinned". It fires once at mount with the initial
  state.
- **`VirtualizerHandle::scroll_to_end()`**: scrolls to the end, which
  pins an `End` list again.
- **`VirtualizerHandle::is_at_end() -> bool`**: the same test as
  `on_at_end`, for a one-off read.

## Coordinates stay start-relative

The end-relative reading the item suggests would make every existing
call site mode-dependent. Instead, the coordinates stay where they are,
and the end is reached through the new names above.

| Surface | In `End` mode |
|---|---|
| `scroll_offset()`, `on_scroll`, `scroll_to(x, y)` | Unchanged: offset from the content's start, index 0 at the top, the same numbers as `Start` mode. |
| `scroll_to_index(i)` | Unchanged: item `i` at the leading edge, clamped to the scroll range. Scrolling to the last item therefore pins the list. |
| `on_end_reached` | Unchanged: near the last item. An `End` list opens there, and opening there is an arrival, so it can fire as the list opens. It is rarely useful in this mode; `on_at_end` is the chat signal. |
| `on_start_reached` (new) | Near index 0: page back. |

## The rules an `End` list follows

The same rules on every backend. They are captured before any change to
the list's geometry (data change, row measured, row resized, viewport
resized) and applied after it:

1. **Open at the end.** After the first window fill and measurement, the
   offset is the maximum. Mounting does not flash at offset 0: the first
   painted frame is already at the end.
2. **Pinned stays pinned.** If the reader was within `AT_END_TOLERANCE`
   of the end before the change, the offset is the new maximum after it.
3. **Otherwise, the last row in view stays put.** The anchor is the last
   mounted row in view, by key, with the distance from its trailing edge
   to the viewport's trailing edge. After the change the offset puts
   that edge at the same distance. If that row is gone, the anchor falls
   back to the next row up still in view. This is #842 mirrored: growth
   above the anchor, or inside it, pushes content upward, so the bottom
   of what the reader sees stays still. That is what `column-reverse` on
   web and `stackFromEnd` on Android do.
4. **Short content sits at the end.** When the content is shorter than
   the viewport, the rows are laid against the trailing edge, so a short
   chat starts at the bottom, next to its input. (`column-reverse` and
   `stackFromEnd` do this natively.) The padding is layout only:
   `scroll_offset()` reads 0 and nothing can be scrolled.
5. **The reader's own scrolling is never fought.** Rules 2 and 3 run
   only on geometry changes, never on scroll events. A reader who drags
   away from the end unpins, and one who returns to it pins again.

`Start` mode is unchanged: #842's first-row anchoring on web, and the
toolkit's own behaviour elsewhere, as documented today.

## Shared pure policy

`runtime_shared::primitives::virtualizer_anchor` holds the rules as pure
code, so every backend computes the same offset and the rules are tested
without a scroller. A backend supplies its own geometry through
`AnchorGeometry` (offset, viewport, content extent, the rows in view by
key and extent, and a surviving row's new trailing edge).

```rust
pub const AT_END_TOLERANCE: f32 = 2.0;
pub fn is_at_end(offset: f32, viewport: f32, content: f32) -> bool;
pub fn end_leading_pad(viewport: f32, content: f32) -> f32; // rule 4

/// The reader's place, captured from the rows in view (rule 3), or pinned
/// (rule 2); `restore` gives the offset after a change.
pub struct EndAnchor { .. }
/// Edge-triggered at-end transitions (`on_at_end`), and the start-edge
/// `EndReach` (`on_start_reached`), behind one `EdgeWatch`.
pub struct AtEndWatch { .. }
pub struct EdgeWatch { .. }

/// One list's anchor and observers, for a backend that hooks its
/// toolkit's change and scroll events: `before_change`, then
/// `restore_target` → scroll → `settled` (`restore_and_settle` does these
/// with the borrows in the right places), and `scroll_event` for the
/// reader's scrolls. Scroll events before the list first settles are the
/// toolkit's own (AppKit scrolls its clip while it loads the rows) and
/// are ignored.
pub struct AnchorDriver { .. }

/// The same, for a backend that windows its rows in one pass after every
/// change AND every scroll (GTK, the Win32 painted scene): a pass whose
/// content or viewport differs from the last settled one restores, any
/// other pass whose offset moved recaptures. A restore the scroller's
/// range cannot take yet (GTK allocates a new document size one pass
/// later) is owed to the next pass.
pub struct PassAnchor { .. }
/// `AnchorGeometry` over parallel offsets / sizes / keys.
pub struct OffsetsGeometry<'a> { .. }
```

## Wiring through the vocabulary

All of this is additive, so it ships as a minor:

- **The prim.** `VirtualizerPrim` gets `anchor`, `on_start_reached`,
  `start_reached_threshold` and `on_at_end`. The builder and the
  `flat_list` glue get the methods.
- **Backend calls.** `VirtualizerOps` (in `caps`) gets one defaulted
  method, called once after `create_virtualizer` and before the first
  data change, only when something is set:
  `configure_virtualizer_anchor(&mut self, node, VirtualizerAnchor { anchor, on_start_reached, start_threshold, on_at_end })`.
  The default is a no-op, so a third-party backend keeps compiling.
  Every built-in backend with a virtualizer implements it.
- **The handle.** The shared `VirtualizerOps` handle trait gets
  defaulted `scroll_to_end` and `is_at_end`.
- **The robot and remote wire.** The remote wire (`remote::Node::Virtualizer`,
  bundle, host) carries the new fields. The robot's virtualizer state
  reports `at_end`.

## Mechanism per backend

Each backend implements the five rules above, but with its own
mechanism. Seven backends have a virtualizer: web, iOS, Android and
macOS, plus Linux (GTK), Windows and wgpu. All seven apply the anchor.

Every backend delivers the observers through `schedule_flush`, and none
calls author code inside a toolkit callback: each defers them to a
microtask (or a glib idle on Linux). Scroll events that arrive while a
backend is applying a change are its own, not the reader's, and do not
recapture.

| Backend | Mechanism |
|---|---|
| **Web** (`virtualizer.js`) | Extends #842. `refresh()` and the container `ResizeObserver` capture an `EndAnchor` (rule 3 uses the last row in view, not the first) and restore it after the offsets are recomputed. Rule 4 puts a leading pad on the spacer (`paddingTop`). Rule 1 is met by the first `refresh` in the constructor microtask, after measurement, before paint. The absolute-positioned spacer stays; `column-reverse` is not used: its negative `scrollTop` would break `scroll_offset` / `on_scroll` parity with the other backends, and #842's anchoring code already does the work. |
| **iOS** (`UICollectionView`) | UIKit has no reverse layout. The data source runs an `AnchorDriver`: `before_change` before `reloadData` / `performBatchUpdates` / size invalidation, then `layoutIfNeeded` and a restore through `contentOffset`. A bounds change (keyboard, rotation) is caught in the collection view's `layoutSubviews` override. Rows come from `layoutAttributesForElementsInRect:`. Rule 4 uses `contentInset.top` (`.left` when horizontal); offsets are read relative to the adjusted inset, so `scroll_offset` stays start-relative. |
| **macOS** (`NSCollectionView` in `NSScrollView`) | Mirrors iOS: the driver runs around the batch updates and the measured-size drain, restores through the clip view's `scrollToPoint` + `reflectScrolledClipView`, and hears the reader through a `reflectScrolledClipView:` override. A resize is caught in `tile`, which runs under the backend's borrow, so its restore is deferred to a microtask. Rule 4 adds the pad to the flow layout's `sectionInset`. |
| **Android** (`RecyclerView`) | `stackFromEnd` is not used: `GridLayoutManager` throws on it. Each of the three layout managers wraps `onLayoutChildren`: before it, a pinned list whose last row is not laid out asks for it with `scrollToPosition`; after it, a snapshot of the laid-out rows goes to Rust (`list_anchor_policy`), which answers with a shift (rule 4: the rows move to the end) and a scroll (`scrollVerticallyBy` inside the pass, the way `LinearLayoutManager` closes its own end gap), so no frame shows the uncorrected layout. Scroll listener events with a nonzero delta recapture. |
| **Linux** (GTK, `Fixed` in `ScrolledWindow`) | A `PassAnchor` in the windowing pass, which knows every row's exact offset; restores go through the `Adjustment`. Rule 4 adds the pad to every row offset, so the `Fixed` exactly fills the viewport. GTK applies a new document size one allocation later, so a restore its old range clamps is owed to the next pass. |
| **Windows** (painted `ScrollInfo`) | A `PassAnchor` in `resync`, after the offsets and before windowing; the restore sets the `ScrollInfo` offset and fires `on_scroll` as a reader's scroll would. Rule 4 offsets the row slots (`virtual_rows::offsets_of`), also in the layout pass that applies measured sizes. |
| **wgpu** (a `ScrollView` over a windowed grid) | The engine owns its rows' geometry, like Linux and Windows. The renderer's layout step (`render_wgpu::lay_out`) mounts the window, lays out, then reads back the viewport and the measured rows; around each change the `AnchorDriver` captures, the offset is restored, and the frame is laid out again before it is drawn, so rule 1 holds in the first painted frame. Rule 4 is a leading pad on the content grid. The reader's scrolls are sampled once per frame (`scroll_event`); geometry changes are `settled`. |

## Tests

- **Shared policy.** Pure tests for `virtualizer_anchor`: pinned through
  append, row growth and viewport shrink; the last-row anchor through
  prepend and growth above; fallback when the anchor row is removed;
  the leading pad; `AtEndWatch` transitions; the start-edge `EndReach`;
  the driver ignoring the toolkit's scrolls before the list opens; and
  `PassAnchor` through a prepend and a range that lags one pass.
- **Vocabulary.** The builder and glue carry the settings; the handler
  calls `configure_virtualizer_anchor` only when something is set
  (host-mock); the remote round trip.
- **backend-web browser tests.** Each fails without the feature: opens
  at the end; stays pinned through appends and through a measured row
  growing; holds the reader's place through a prepended page and rows
  above being measured; short content at the bottom; `on_start_reached`
  and `on_at_end` fire.
- **iOS.** `tests/flat_list_end_anchor.rs`, run on the iOS Simulator:
  open, pin through an append and a growth, the reader's rows through a
  prepend and a growth above, short content, the edges, and
  `scroll_to_end`. Fails without the feature.
- **macOS.** `tests/virtualizer_end_anchor.rs`, the same scenarios
  against a real `NSCollectionView` in an off-screen window. Fails
  without the feature.
- **Android.** `list_anchor_policy`'s host tests run the policy over a
  model of `LinearLayoutManager`'s pass. `tests/end-anchor/run.sh`
  drives a probe app on an emulator and checks, from where rows sit on
  screen: open, pin through an append and a growth, the reader's row
  through a prepend and an arrival below, the edges, `scroll_to_end`,
  and short content. 8 of its 12 checks fail without the feature (the
  prepend ones hold either way: `RecyclerView` keeps its first child
  still on its own).
- **Linux.** `tests/virtualizer_end_anchor.rs`, the same scenarios
  against a real `ScrolledWindow`, in the Docker GTK harness. Fails
  without the feature.
- **Windows.** `tests/virtual_rows.rs` checks the pad on every host; a
  live-list test in `virtualizer::tests` compiles for
  `x86_64-pc-windows-gnu` and runs only on Windows (test runs there are
  on hold).

## Docs

- `runtime_shared::primitives::virtualizer` ("Scroll position across
  size and data changes") documents the rules.
- `docs/primitives.md` gets a flat_list "Chat lists" subsection.
- The CHANGELOG gets an Added entry. This is a minor.

## Decisions

1. Rule 4 (short content sits at the end) is always on in `End` mode,
   with no separate knob. That is what every chat does, and what
   `column-reverse` and Android's `stackFromEnd` do natively. An app
   that wants short content at the top uses `Start` mode.
2. Linux, Windows and wgpu are in scope (rule 7), and all three apply
   the anchor (see "Mechanism per backend").
