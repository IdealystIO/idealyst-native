# `gpu-backend/` — the composed wgpu Backend

Not every platform has a native UI toolkit to translate into. The
**GPU Backend** draws everything itself: pixels straight to a wgpu
surface, with its own input dispatch, layout, text shaping, and
accessibility bridge. With no native toolkit underneath, the GPU
Backend has to *provide* the substrate internally — so it ships as
three plug-and-play layers behind one `Host` + capability-trait
implementation.

```
                ┌────────────────────────────────┐
                │  Host + caps *Ops traits       │
                │      (the seam)                │
                └───────────────┬────────────────┘
                                │
                ┌───────────────┴────────────────┐
                │            engine/             │
                │  wgpu surface + pipeline +     │
                │  text shaping + input dispatch │
                │  (delegates "what to draw" to  │
                │   the Painter)                 │
                └───────────────┬────────────────┘
                                │
                ┌───────────────┴────────────────┐
                │            painter/            │
                │  Per-primitive geometry —      │
                │  "what does a Button look      │
                │  like?". Swappable per look.   │
                └────────────────────────────────┘

                ┌────────────────────────────────┐
                │            host/               │
                │  Window, drawing surface, OS   │
                │  events. One per platform.     │
                └────────────────────────────────┘

                ┌────────────────────────────────┐
                │            variant/            │
                │  Form-factor bundles —         │
                │  phone, tablet, tv. Picks the  │
                │  Host + Painter + viewport.    │
                └────────────────────────────────┘
```

| Layer | Path | Role |
| --- | --- | --- |
| Contract | [`api/`](./api) | `EventSink`, `DeviceProfile`, input vocabulary, the native-view seam — the small contract crate that lets any Host pair with any Engine without either knowing the other's internals. |
| Engine | [`engine/`](./engine) | The wgpu renderer itself. Implements `runtime_scene::Host` + the `runtime_vocabulary::caps` traits + `render_api::EventSink`. Owns the surface, pipeline, frame management, text shaping. Knows nothing about specific primitives — delegates to the Painter. |
| Text | [`text/`](./text) | `render-text`: fonts and fallback, shaping, bidi and line breaking, glyph images (outlines, color layers, emoji bitmaps). CPU only; the Engine owns the atlas and the draw. |
| Host | [`host/`](./host) | Platform integration. Owns window + drawing surface + event source; translates platform events into the api vocabulary. Window hosts: `winit`, `appkit`, `web`, `terminal`, plus `wgpu-accesskit` (the accessibility bridge). Full-screen phone hosts that run a whole app on the GPU with no native widget backend: `ios-gpu` (iOS, run from the Swift host's root view) and `android-gpu` (Android, run from the Kotlin activity, with its `SurfaceView` in `runtime/kotlin`); see [Whole apps on phones](#whole-apps-on-phones-ios-gpu-and-android-gpu), sharing frame pacing, viewport, finger ids and keyboard-edit rules through `phone-policy`. Embedding hosts that mount a live GPU preview inside a native idealyst app's `graphics` primitive: `ios-mobile`, `android-mobile`, `macos-desktop`, `linux-desktop`, `windows-desktop`, and `wgpu` (picks the right one for the target). |
| Painter | [`painter/`](./painter) | Per-primitive look. The Engine receives `create_button` from the capability traits and asks the Painter what a button looks like. Sub-crates: `ios-sim`, `android-sim`. Each defines the platform's chrome. |
| Variant | [`variant/`](./variant) | Form-factor bundles. `phone`, `tablet`, `tv` — each picks a (host, painter, profile) trio and exposes one `run(...)` entry point. |

## Viewport overlays

The engine lays out a viewport portal using the shared
`viewport_container_rules`. A `Bottom` overlay stretches across the viewport
at its natural height along the bottom edge. Paint, view measurements and
input use the same child frames.

With `click_through(true)`, content inherits the portal's
`PointerEvents::None`. A descendant can set `PointerEvents::Auto` to accept
input within its box. For example, a toast card receives presses and shields
the page under its padding, while empty space around the card passes presses
and hover through to the page.

## Native views over the surface

A few SDK payloads are a platform's own view (a web view) that the GPU
cannot draw. `render_api::native_view` lets one sit over the surface:

- The SDK registers a factory for its payload type
  (`register_native_view`) and mounts the payload through
  `ExternalOps::create_external`, as on any host it has no leg for.
- The window host says what views attach under (`set_native_parent`) and
  how many window points one logical px spans (`set_native_scale`). Only
  `host-winit` on macOS sets a parent today; every other host keeps the
  payload on the engine's placeholder.
- The engine builds the view through the factory and, after every frame,
  tells it where it stands: its frame, the part of it its scrolling
  ancestors leave visible, and the parts of that the engine painted over
  it (whatever paints after it: a later or higher-`z_index` sibling, the
  keyboard, a sliding screen, an overlay, a drawer), or `None` when it is
  off screen or transparent. A platform view always sits above the
  surface, so a view that can cut itself overrides
  `NativeView::place_covered` and masks those parts out (the macOS web
  view does); any other view is hidden while something covers it, rather
  than cover a panel or a menu. A soft drop shadow covers nothing: a
  cut-out shows the surface, never the view's content, so the shadow is
  dropped where it falls on the view and only the box that casts it is cut
  out. Releasing the node releases the view.

## Whole apps on phones: `ios-gpu` and `android-gpu`

These two hosts draw an entire app with the GPU engine, with no native
widget backend underneath. `idealyst dev --ios --gpu`, `--android --gpu`,
`idealyst run ios --gpu` and `run android --gpu` build the app on them:
the generated wrapper keeps the native target's Swift or Kotlin glue and
entry points, and mounts through `host_ios_gpu::run_in_view` from the
Swift host's root view or `host_android_gpu::attach` from the Kotlin
activity's root `FrameLayout`. A save rebuilds and relaunches the app (no
hot reload). With the `robot` feature (on in a dev build) each shell
answers the Robot's `screenshot` by drawing the current tree offscreen.

Checked on an iPhone 17 Simulator and a Pixel 7 API 34 emulator:

- the app fills the screen and stays inside the safe area;
- taps, typing, momentum scrolling and rotation;
- background and resume, keeping the app's state;
- the system keyboard: each shell reports how much of the view it
  covers, on the keyboard's own timing, to
  `Host::set_system_keyboard_height`, so `keyboard_avoiding_view` lifts
  the focused field clear. A hardware, hidden or floating keyboard covers
  nothing.
- selecting by touch: a long press on a field selects the word with
  handles and the platform's edit menu; Cut and Paste reach the OS
  clipboard (Android). Selecting read-only text by touch is covered by
  headless tests only.

On Android 11+ the window is laid out edge to edge; only then do the
bar and IME insets reach the view.

A hardware keyboard's modifiers reach the app too. Android passes each
key event's meta state, and iOS takes the keys `UIKeyInput` can't carry
in `pressesBegan:` (`phone-policy`'s `key_input_policy::hid_usage_key`).
So Cmd/Ctrl shortcuts (copy, paste, select all, undo), Shift+arrow
selection, word moves, Tab and Escape work as on a desktop. Plain typing
and Backspace still go through the platform's text path, keeping its
key repeat.

Text selects by touch too, in the engine, so every touch host behaves
the same. A long press on a text field, or on text the reader may select,
selects the word under the finger, and a double-tap in a field selects one
too. The selection draws a handle at each end to drag, and when the finger
lifts the platform's own edit menu opens over it: `UIEditMenuInteraction`
on iOS, the floating text toolbar on Android. It shows the platform's
words and the commands that apply (`Host::edit_menu`, kept in step by
`phone-policy`'s `edit_menu_policy`). The view answers UIKit's
`canPerformAction:` for the standard edit actions. With no field focused
it takes first responder with an empty input view, so no keyboard comes up.

A press on a text input that already has focus raises the keyboard
again (`Host::input_press_count`, `phone-policy`'s `ime_raise_policy`),
so a field whose keyboard the user closed (Android Back, the iPad's hide
key) brings it back when tapped. The shells reconcile the keyboard every
frame, so a focus set from code or by the Robot raises it as a tap does.

The shells request the GPU adapter and device on a worker thread and do
not wait for it: a cold Metal or Vulkan adapter request can take seconds
on a loaded machine (the iOS Simulator's Metal runs through the Mac's
GPU). The app mounts and takes input meanwhile, and the first frame
draws when the device arrives (`phone-policy`'s `device_request_policy`).

Open:

- **Fixed, not yet re-checked on a device:** the safe area at launch on
  Android (it was lost when the insets were known before mount), the
  bottom inset under the keyboard (a `keyboard_avoiding_view` with bottom
  safe area kept it, leaving a gap above the keyboard), and the keyboard
  re-raise above.
- **Not yet run:** a physical iPhone or Android device, Android below
  API 30 (where the window resizes for the IME instead).

## Frame pacing on the desktop (`host-winit`)

While the window is in front, `raf_loop` and `after_animation_frame` run
once per display refresh: 120 Hz on a ProMotion display. On macOS 14+ a
`CADisplayLink` on the window's view drives them, on the display's own
vsync; elsewhere (and on older macOS) a timer at the current monitor's
refresh rate, 60 Hz when the platform reports none. Both follow the window
to another monitor. A window behind another app's is paced at 20 frames a
second and a covered one at 1, for the battery.

A scene change asks for its own frame. When content changes outside the
scene (a worker thread finished something the app draws), call
`host_winit::request_redraw()` from any thread: the window redraws without
waiting for a tick. It runs no app code; for that, await the other thread
in `runtime_shared::driver::spawn_detached`, whose waker wakes the event
loop at once.

`cargo run -p host-winit --example idle_frames -- rate` prints the
`raf_loop` rate a window gets.

## Checking a desktop GPU build: screenshot runs

An agent or script checking a `host-winit` app (`host_winit::run` /
`run_with`, the variants) can take its screenshot without the window
getting in the user's way:

```text
IDEALYST_SCREENSHOT=out/shot.png IDEALYST_SCREENSHOT_DELAY_MS=2000 ./my-app
```

The app runs as it always does (timers, async work, image loads,
`on_layout`), but its window is created hidden and inactive and, on
macOS, the app never activates: no Dock icon, no menu bar, and the
user's focus and keystrokes stay where they are. After the delay (3000
ms by default) the host draws the tree offscreen at the window's size,
writes the PNG and exits: status 0 when written, 1 when it could not
be, 2 for a delay that is not whole milliseconds. It needs no Robot
setup.

## Why three layers instead of one crate

The wgpu Backend is the most complex Backend by far — it
reimplements everything a native toolkit gives you for free. Slicing
it into Engine + Painter + Host means each piece is small enough to
swap independently. Swap the Painter to change the look. Swap the
Host to change the platform. The Engine and api stay the same.

## Naming

The trait inside `engine/` is `Painter`; the concrete painters live in
`painter/` (`ios-sim`, `android-sim`). Some identifiers still say *skin*
(`NativeSkin`, `HeadlessSkin`) — the same concept.
