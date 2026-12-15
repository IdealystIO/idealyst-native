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
  the author's style.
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

## Animated property writes

`WgpuViewOps` / `WgpuTextOps` **must override** `set_animated_f32` /
`set_animated_color`. The trait defaults are silent no-ops; without the
overrides, every `AnimatedValue::bind` write is dropped. See
`project_wgpu_viewops_animated` in memory.

## Debug-stats

The crate participates in the framework's `debug-stats` feature
(`runtime-core/debug-stats`). With it enabled, `PhaseTimer` calls report
microsecond durations into a thread-local map; `runtime_core::debug::take_phase_counters()`
drains them. See project CLAUDE.md §6 for the full timing-instrumentation
guide, including the **`install_time_source()` requirement** without which
durations come back as 0.

## Status

Listed as "In progress" in the root README's roadmap. The `Host` +
capability-trait implementation covers all 31 caps, but the GPU
side (skins, pipelines, text shaping) is still under active development.
Expect rough edges on advanced primitives until the rendering side
catches up to the structural side.
