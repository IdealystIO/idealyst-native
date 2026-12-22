# `maps`

A `MapView` primitive for the idealyst framework — drop a native map
centered on a coordinate into your UI tree. Built on the framework's
scene-registry extension mechanism, so it's not part of the runtime: an
app opts in by depending on this crate and passing `maps::register` at
the boot seam.

This is the **canonical multi-crate split** of the third-party
primitive pattern (contrast `webview`, which is one `cfg`-gated crate):

- **`maps-core`** — the shared `MapViewProps` payload type. Pure data,
  no backend code, no FFI. Both the umbrella and the leaves depend on
  it without forming a cycle.
- **`maps`** (this crate) — the author-facing facade: the `MapView`
  constructor plus one generic `register` that type-dispatches on the
  registry and installs the leaf's handler for that backend (the
  placeholder elsewhere).
- **`maps-web` / `maps-ios`** (future `maps-android`) — per-backend leaf
  crates holding the actual FFI / native-SDK node builder against a
  concrete backend type.

Use this split when backends have independent maintainers or genuinely
heavy disjoint transitive deps. Otherwise prefer the single-crate
`webview` shape.

```rust,ignore
use maps::{MapView, MapViewProps};

// App bootstrap — one line per third-party SDK. `register` is generic,
// so it is also the app's `register_scene_extensions` under `entry!`
// (see `examples/maps-demo`):
pub use maps::register as register_scene_extensions;

// Inside a `ui!` block. `MapView` is a third-party primitive (a payload
// with a registered handler), so it's interpolated as an expression:
ui! {
    view {
        { MapView(MapViewProps { lat: 37.7749, lon: -122.4194, zoom: 12.0 }) }
    }
}
```

## What you get

`MapViewProps` is plain `Copy` data — `lat` / `lon` in decimal degrees
and a `zoom` on the OpenStreetMap tile convention (0 = world, 18 ≈
street). Unlike `webview`/`video`/`svg`, there are no reactive closures
or callbacks; a re-render with changed coordinates rebuilds the native
view rather than mutating it in place (acceptable for the current POC
leaves). The *mechanism* differs per platform:

| Target | Mechanism |
| --- | --- |
| Web (wasm32) | OpenStreetMap embed `<iframe>` (POC, built with web-glue; sized by the author's style; a production leaf would bind Leaflet/MapLibre through web-glue `import!` bindings) |
| iOS | native `MKMapView` via raw `msg_send`; `zoom` → camera altitude |
| SSR / static export | the embed `<iframe>` without its `src`, which the web leg adopts on hydration and points at the map (`tests/hydration.rs`) |
| Other (Android, macOS, wgpu desktop, terminal, …) | umbrella `register` installs the External-placeholder handler; the host's "not supported" box renders at mount |

## Adding a backend leaf

`cargo new` a `maps-<backend>` crate that depends on `maps-core` and the
concrete backend crate, then exposes a node builder
`pub fn build_map_view(&Rc<MapViewProps>, &mut <Backend>) -> <Node>`.
Add a `[target.'cfg(...)'.dependencies]` line in this crate's
`Cargo.toml` and a matching `#[cfg(...)]` downcast arm in `register`
(`src/lib.rs`) that installs a mount handler calling the builder then
`finish_mount`. App code keeps passing `maps::register` unchanged.

## Platform notes

The iOS leaf reaches `MKMapView` at the Obj-C runtime layer via
`AnyClass::get` + raw `msg_send` rather than `objc2-map-kit` — same
objc2-major-conflict rationale as the webview SDK. The host project must
link `MapKit.framework` so the class is registered at startup.

## Testing checklist

Manual verification per backend — an unchecked **native** box means the code
compiles for that target but isn't confirmed on real hardware yet. Tick each
item as you exercise it.

**Automated**
- [ ] `cargo test -p maps` — the placeholder-arm op-log suite
- [ ] `cargo check -p maps --target wasm32-unknown-unknown` — web target
- [x] `cargo test -p maps --target wasm32-unknown-unknown` (headless Chrome through the workspace runner) — `tests/web_maps.rs`: the embed iframe mounts as the host node and the author's width/height reach it
- [ ] `cargo check -p maps --target aarch64-apple-ios-sim` — iOS target

**Rendering / behavior**
- [ ] **Web** — `MapView` shows the OpenStreetMap embed `<iframe>` centered on the
  given `lat`/`lon` at the requested `zoom`; a re-render with changed coordinates
  rebuilds the view at the new center (no in-place mutation — confirm the new
  location shows).
- [ ] **iOS** — ⚠️ not yet device-confirmed. Native `MKMapView` renders centered on
  the coords with `zoom` mapped to camera altitude; native + web show the same place.
  Requires the host to link `MapKit.framework`.
- [ ] **Android / macOS / other** — no leaf crate; verify the External
  "not supported" placeholder renders cleanly (no layout artifact or crash).
