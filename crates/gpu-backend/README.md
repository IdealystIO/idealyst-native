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
| Host | [`host/`](./host) | Platform integration. Owns window + drawing surface + event source; translates platform events into the api vocabulary. Window hosts: `winit`, `appkit`, `web`, `terminal`, plus `wgpu-accesskit` (the accessibility bridge). Full-screen phone hosts that run a whole app on the GPU with no native widget backend: `ios-gpu` (iOS, driven from the CLI's Swift host) and `android-gpu` (Android, driven from the CLI's Kotlin activity, with its `SurfaceView` in `runtime/kotlin`), sharing frame pacing, viewport, finger ids and keyboard-edit rules through `phone-policy`. Embedding hosts that mount a live GPU preview inside a native idealyst app's `graphics` primitive: `ios-mobile`, `android-mobile`, `macos-desktop`, `linux-desktop`, `windows-desktop`, and `wgpu` (picks the right one for the target). |
| Painter | [`painter/`](./painter) | Per-primitive look. The Engine receives `create_button` from the capability traits and asks the Painter what a button looks like. Sub-crates: `ios-sim`, `android-sim`. Each defines the platform's chrome. |
| Variant | [`variant/`](./variant) | Form-factor bundles. `phone`, `tablet`, `tv` — each picks a (host, painter, profile) trio and exposes one `run(...)` entry point. |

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
