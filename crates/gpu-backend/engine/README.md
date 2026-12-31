# render-wgpu

Custom rendering: a [`wgpu`](https://wgpu.rs/)-backed backend
(`runtime_scene::Host` + the `runtime_vocabulary::caps` traits) that paints
the entire UI through a GPU pipeline.

**No `winit`. No browser deps.** Any native shell that translates its
platform events into the [`render-api`](../api) event vocabulary and provides
a `wgpu::Surface` can drive this backend. The shells in
[`../../host/`](../../host) (`appkit`, `winit`, `web`) are reference
implementations; new platforms slot in next to them.

## Architecture

- **`backend_impl::WgpuBackend`**: the mechanism code. Builds and mutates
  the node tree + Taffy layout tree. Owns the animator and the shared
  text + font-system stores. `newcore.rs` carries the `impl Host` +
  `impl caps::*Ops` blocks over it.
- **`Host`**: interaction state (focus, press, drag, momentum, keyboard
  slide) + the `EventSink` impl. The native shell talks to the render side
  only through this trait.
- **`Renderer`**: wgpu pipeline + tree walker. Renders one frame into a
  `wgpu::TextureView`.
- **`animation::Animator`**: tween engine used by both widget animations
  (toggle thumb) and style-driven transitions (colors, transform and
  opacity). A stylesheet opacity fade multiplies through descendants and
  holds Robot settle until completion. An imperative opacity takes priority.
- **`Painter`**: the pluggable platform look contract. Concrete painters
  ([`ios-sim`](../painter/ios-sim), [`android-sim`](../painter/android-sim))
  live in their own crates; `NativeSkin` (in this crate) is the painter for
  native-looking output; the renderer holds an `Rc<dyn Painter>` and
  dispatches every widget + keyboard paint call through it. Form widgets
  (text field, toggle, slider, spinner) default to `widgets::standard`, so a
  skin overrides only the ones it restyles. A skin that draws a field's whole
  frame says so with `draws_widget_frames()`; otherwise the field's box comes
  from its style, like any view, with `text_input_defaults()` merged under
  the author's style. A skin paints at full opacity: once a widget's paint
  call returns, the renderer fades everything it staged by the node's
  opacity. So a field's text, caret and selection, a toggle, a slider or a
  spinner inside a fading sheet fade with it, and draw nothing at opacity 0.
  Scrollbar thumbs fade the same way.
- **Text**: `text::TextStore` keeps one laid-out `render_text::Buffer` per
  text node; [`render-text`](../text) does the fonts, shaping, line layout
  and glyph images. `text_draw` packs glyph images into a mask atlas and a
  color (emoji) atlas and draws one instanced quad per glyph, clipped to
  its text's bounds. Each `render_text` call rewrites one instance buffer,
  so the renderer gives each text phase its own queue submit.
- **`scheduler::install_redraw_hook`**: the shell installs its redraw
  closure here; render-side state changes call `request_redraw()` to wake
  it.

## What this lets you do

- **Look-alike rendering across desktops.** With the `ios-sim` or
  `android-sim` skin, a macOS / Windows / Linux build paints a UI that
  looks like the native mobile platform. Useful for designing on desktop
  without the simulator overhead.
- **Embed UI inside something else.** Because nothing here depends on a
  particular OS shell, the renderer can be embedded as a wgpu pass inside
  a larger application (a game engine, a CAD tool, an Electron alternative).
- **Drive a window-less render target.** Any `wgpu::TextureView` works.
  Useful for tests, snapshot diffing, server-side prerender.

## Per-frame pipeline (rough)

1. The realize pass has populated the node tree + Taffy layout tree via
   the `Host` + `caps::*Ops` impls on `WgpuBackend` (`src/newcore.rs`,
   over the mechanism code in `src/backend_impl.rs`).
2. Animator advances tween values for the current frame's timestamp.
3. Tree walker classifies each node, hands paint off to the active `Skin`,
   builds vertex buffers per pipeline (rect, image, text, gradient,
   shadow, device-frame, …).
4. wgpu encodes commands and submits. The shell presents.

The `host::Host` receives platform events between frames and updates
interaction state. `request_redraw` is what shells listen for to know a
frame is needed.

## Scroll views

After layout, the engine samples `on_end_reached` for scroll views and
virtualizers. Releasing a subtree retires its watchers on the next sample,
even when a callback still holds a scroll handle. A detached screen kept
for navigation retains its watchers. A released handle has no local or
absolute frame, and calling `scroll_to` on it leaves the offset alone
and fires no callback.

Scroll limits, scrollbar thumbs and end detection use the same content
extent. Ordinary absolute children count toward it. The renderer lays out
each portal against the viewport in a separate pass, so the extent walk
skips the portal and its descendants.

## Robot reads

The Robot's geometry and visibility reads (`src/robot_reads.rs`) ask the
walks the engine's own drawing and input use, as a native backend asks its
toolkit. `is_shown` is the subtree the renderer draws and the opacity it
draws with; `content_clip` is the clip it draws children with (a scroll
view scrolls, `overflow: hidden` cuts); `hit_contains` is the pointer path
a press at the point takes; `scroll_port`, `set_scroll_offset` and
`set_node_scroll` read and move a scroll view within the range a wheel
scrolls in. `set_orientation` runs the shell's
`Host::set_orientation_hook` (the iOS shell's scene request); without one
it is unsupported. The screenshot verb is the host's, since the host owns
the device and the surface. `keyboard_kind` (the Robot's `native_keyboard`)
is the kind a phone shell raises, under an iOS or Android skin.

## Phone shells: the system keyboard and screen sharing

A phone shell's one view stands in for every field, so the platform asks
the shell what an `EditText` or `UITextField` would tell it, and the shell
asks the engine:

- **`Host::focused_soft_keyboard`**: the focused field's keyboard kind,
  return key, mask and whether it is a text area (a `SoftKeyboard`). The
  iOS shell answers UIKit's `UITextInputTraits` with it, the Android shell
  builds its `EditorInfo` from it, each through the native backend's own
  table, and both restart a keyboard that is up when it changes
  (`host_phone_policy::keyboard_traits_policy`).
- **`Host::soft_key`**: an edit the on-screen keyboard made. The field's
  `on_key_down` hears `KeySource::SoftKeyboard`, so a text area's soft
  return key types a line break unless its return key is labelled, while a
  hardware Enter (`Host::key`) submits.
- **`Host::shows_sensitive_text(app)`**: whether a field a screen share
  must not show is on the painted tree (its own `content_sensitivity`, else
  the app's; a masked field under `Auto`). The Android shell marks its view
  with it (`View.setContentSensitivity`) before each frame. It walks the
  tree only while a field that could count exists.

## Device-preview skins: the drawn keyboard

A preview skin (`ios-sim`, `android-sim`) draws its own keyboard instead of
asking a platform for one. Its `Painter::keyboard_rows` is the text
keyboard; `keyboard::rows_for` reshapes it for the focused field's
`SoftKeyboard` (`Host::drawn_keyboard`), the same way under every skin: a
digit pad for `Number`, `Decimal`, `SignedDecimal` and `Phone` (with `.`,
`-` and `.`, or `+`), `@` and `.` beside the space bar for `Email`, `.`
and `/` in its place for `Url`, and the return key labelled by
`return_key` ("Go", "Next", "Done", "Send", "Search"; the skin's own label
for `Default`). The paint pass and the key hit-test lay out the same rows,
and the keyboard keeps its layout while it slides away after the field
blurs.

## Scroll bounce and work that waits for layout

A drag-pan pulls a scroll view past its edge and springs back
(`Host::drive_pan`), and does so on content that fits too, as UIKit's
`alwaysBounce*`. `bounces = false` clamps the drag
(`ScrollOps::apply_scroll_view_bounces`), and `always_bounce = false`
stops content that fits from springing; a drag the scroller can't take
goes on to the scroller around it. Wheel and momentum always clamp.

Layout runs in the frame (`renderer::lay_out`), so
`LifecycleOps::schedule_layout_pass` asks for a frame and
`after_next_layout_pass` queues its work (`runtime_shared::after_layout`)
until that frame's layout has run: a navigator's scroll restore lands
against the incoming screen's content, not the outgoing one's.

## Files dragged in from outside the app

A view's `on_file_drop` is stored on its node. The shell reports a file
drag over its window or canvas: `Host::file_drag_over(position)` on entry
and each move, `Host::file_dropped(position, files)` on the drop and
`Host::file_drag_left()` when it leaves. The deepest view under the
pointer with a handler hears it in its own coordinates, as on macOS, GTK
and Windows; moving to another zone exits the first. Only a zone whose last
`Entered` answered `consumed` gets the files. The browser host takes
`dragenter` / `dragover` / `dragleave` / `drop` on its canvas and calls
`preventDefault` when the zone accepts. winit 0.30 reports a desktop drag
only on entry (per file, no position) and on the drop, so host-winit asks
AppKit for the mouse on macOS and uses the last cursor position elsewhere.

## Virtualized lists and grids

`flat_list` / `virtualizer` (`src/virtualizer.rs`) and `virtual_grid`
(`src/virtual_grid.rs`, which idea-ui's virtualized `Table` is built on) are
scroll views whose rows or cells mount and release from the frame's layout
step (`renderer::lay_out`): the window is diffed before layout, the
viewport read back after it, and a change is laid out again before the frame
draws.

A grid cell sits in a backend-owned, absolutely positioned slot. Frozen rows
and columns (`FrozenPanes`) are placed at `GridMetrics::display_origin` for
the current scroll, so they are held at the viewport edges in layout, and
paint, hit-testing, the Robot and accessibility all see them where they are
drawn. A sortable header stays clickable after the rows scroll under it.
Frozen cells draw above scrolling ones, and corners draw above both. Cells
built with `virtual_grid_recycled` are rebound to new positions, and the
rebind is flushed before layout. Scrollbars overlay the content, so
`VirtualGridHandle::scrollport` is the scroller's content box with no
scrollbar thickness.

## Where a node takes the pointer

Every pointer walk places a node where the renderer draws it, with the same
fold (`src/placement.rs`). The walks are hit testing, the touch, wheel and
file-drop responder paths, the hover path, the scroll chain and a node's
origin. The fold covers the ancestors' scale, a sticky pin, the static and
animated transform and a keyboard avoider's lift. A rotation turns the
pointer back by the node's angle before the box test. So a pressable moved
by `translateX(100px)` takes presses 100px right of its layout box, and
nothing takes them in the space it left.

A touch, wheel or drop handler reads its point in the node's own layout px.
That is the point mapped back through the node's transforms, as UIKit's
`location(in:)` and Android's `MotionEvent` give it. A press 10px into a
pressable drawn at twice its size reads 5. A slider maps a drag along its
drawn track the same way.

## Animated property writes

`WgpuViewOps` / `WgpuTextOps` **must override** `set_animated_f32` /
`set_animated_color`. The trait defaults are silent no-ops; without the
overrides, every `AnimatedValue::bind` write is dropped.

## Debug-stats

Enable `render-wgpu/debug-stats` to forward to `runtime-shared/debug-stats`.
`PhaseTimer` records microseconds in a thread-local map. Drain it with
`runtime_core::debug::take_phase_counters()`. See the [profiling skill](../../../.claude/skills/profiling/SKILL.md).

## Status

Listed as "In progress" in the root README's roadmap. The `Host` +
capability-trait implementation covers all 31 caps, but the GPU
side (skins, pipelines, text shaping) is still under active development.
Expect rough edges on advanced primitives until the rendering side
catches up to the structural side.
