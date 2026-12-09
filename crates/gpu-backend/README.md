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
| Contract | [`api/`](./api) | `EventSink`, `DeviceProfile`, input vocabulary — the small contract crate that lets any Host pair with any Engine without either knowing the other's internals. |
| Engine | [`engine/`](./engine) | The wgpu renderer itself. Implements `runtime_scene::Host` + the `runtime_vocabulary::caps` traits + `render_api::EventSink`. Owns the surface, pipeline, frame management, text shaping. Knows nothing about specific primitives — delegates to the Painter. |
| Text | [`text/`](./text) | `render-text`: fonts and fallback, shaping, bidi and line breaking, glyph images (outlines, color layers, emoji bitmaps). CPU only; the Engine owns the atlas and the draw. |
| Host | [`host/`](./host) | Platform integration. Owns window + drawing surface + event source; translates platform events into the api vocabulary. Window hosts: `winit`, `appkit`, `web`, `terminal`, plus `wgpu-accesskit` (the accessibility bridge). Full-screen phone hosts that run a whole app on the GPU with no native widget backend: `ios-gpu` (iOS, run from the Swift host's root view) and `android-gpu` (Android, run from the Kotlin activity, with its `SurfaceView` in `runtime/kotlin`); see [Whole apps on phones](#whole-apps-on-phones-ios-gpu-and-android-gpu), sharing frame pacing, viewport, finger ids and keyboard-edit rules through `phone-policy`. Embedding hosts that mount a live GPU preview inside a native idealyst app's `graphics` primitive: `ios-mobile`, `android-mobile`, `macos-desktop`, `linux-desktop`, `windows-desktop`, and `wgpu` (picks the right one for the target). |
| Painter | [`painter/`](./painter) | Per-primitive look. The Engine receives `create_button` from the capability traits and asks the Painter what a button looks like. Sub-crates: `ios-sim`, `android-sim`. Each defines the platform's chrome. |
| Variant | [`variant/`](./variant) | Form-factor bundles. `phone`, `tablet`, `tv` — each picks a (host, painter, profile) trio and exposes one `run(...)` entry point. |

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

On Android 11+ the window is laid out edge to edge; only then do the
bar and IME insets reach the view.

Open:

- **Safe area at launch.** Safe-area padding the engine applies at
  mount is lost when the insets are known before mount, so on Android
  an app opens with its top content under the status bar until the
  insets next change (a rotation). iOS reports its insets after mount
  and does not show it.
- **Re-raising a closed keyboard.** After the user closes the IME
  (Android Back) while a field keeps focus, tapping that field does not
  bring the keyboard back; the engine has no signal yet for a press on
  the already-focused input. Blurring and refocusing does.
- **Gap above the keyboard.** A `keyboard_avoiding_view` with bottom
  safe area keeps that inset under the keyboard, so the lifted field
  sits higher than on the native backends.
- **Not yet run:** a physical iPhone or Android device, Android below
  API 30 (where the window resizes for the IME instead).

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
