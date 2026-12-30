# `svg`

An `Svg` primitive for the idealyst framework — render SVG markup
inside your native UI tree. A third-party scene primitive
extension mechanism, so it's not part of runtime-core: an app opts in by
depending on this crate and passing `svg::register` to the boot entry once
at bootstrap.

Single-crate, `cfg`-gated — one crate ships every backend, selected at
compile time. Renders the **same SVG spec** everywhere; only the
mechanism diverges (the browser's own SVG engine on web, a `usvg`-based
native vector renderer on iOS/Android).

```rust,ignore
use svg::prelude::*;
use idealyst::{signal, Ref};
use std::rc::Rc;

// App bootstrap — one line per third-party SDK. `register` IS the boot
// registration seam (it takes the scene `Registry`, not the backend):
// backend_web::newcore::start_in("#app", svg::register, app);

// Inside a `ui!` block. `Svg` is an external primitive, so it's
// interpolated as an expression:
let markup = signal(LOGO_SVG.to_string());
let r: Ref<SvgHandle> = Ref::new();
ui! {
    view {
        { svg::Svg(SvgProps {
            markup: svg::markup(move || markup.get()),
            on_load: Some(Rc::new(|| log::info!("svg parsed"))),
            ..Default::default()
        }).bind(r.clone()) }
    }
}

// Read the parsed SVG's natural dimensions (None until first render):
let size = r.with(|h| h.intrinsic_size());
```

## What you get

Every backend renders the same SVG document and converges on the same
output. The *mechanism* differs per platform:

| Target | Mechanism |
| --- | --- |
| Web (wasm32) | the markup, parsed as `innerHTML` would parse it and stripped of anything that runs script (see below), into a shadow root on a wrapper `<div>` (built with web-glue, the framework's own JS bindings) — the browser is the SVG renderer |
| iOS | `usvg` parse → replay into a `UIView` subclass's `drawRect:` `CGContext` (resolution-independent; only a filter's blurred layers are rasterized) |
| macOS | the same Core Graphics painter as iOS (`src/cg.rs`), from a flipped `NSView`'s `drawRect:`; redraws on resize and on a backing-scale change |
| Android | `usvg` parse → walk into a `Picture` → `PictureDrawable` on an `ImageView` (scales with bounds; only a filter's blurred layers are rasterized) |
| Linux (GTK4) | `resvg` raster into a `gtk::Picture` texture, supersampled 2× |
| Windows | one `image()` node whose `src` is the markup as a `data:image/svg+xml,` URI — the backend's own `resvg` path, re-rasterized at the displayed size and DPI. SVG `<text>` is not drawn (the native image decoder carries no fonts) |
| GPU backend (`render-wgpu`, with the `gpu` feature) | one `image()` node fed the markup as a `data:` URI, as on Windows — the engine's `resvg` path at the surface's pixel scale (`src/gpu.rs` says why not a vector path) |
| SSR / static export | the wrapper `<div>`, empty: the web leg adopts it on hydration and fills it with the markup, so the image appears when the bundle runs (`tests/hydration.rs`) |
| Other (terminal, the GPU backend without `gpu`, …) | the frozen External "not supported" placeholder |

An app on the GPU backend opts in with `svg = { …, features = ["gpu"] }`.

### Markup on web

Markup is often data, such as an uploaded avatar or a generated chart, so
the web leg runs nothing in it, as the native renderers don't. It keeps the
SVG and drops, before anything loads:

- any element outside the SVG namespace (an HTML `<img>`, `<iframe>` or
  `<style>` beside the `<svg>`), with its contents;
- `<script>` and `<foreignObject>`, with their contents;
- an `<animate>` or `<set>` that targets `href` or an `on…` attribute;
- every `on…` attribute;
- an `href` other than a relative or fragment URL or `http(s)`. A link may
  also be `mailto:`, `tel:` or `sms:`, and an `<image>` or `<feImage>` a
  `data:image/…` URL.

The SVG's own `<style>` stays. The markup is mounted in an open shadow root
on the wrapper, so its rules style that SVG only, as the native renderers
scope them, and two SVGs' class rules no longer style each other. The page's
CSS doesn't reach inside either; inherited properties such as `color` do, so
`currentColor` follows the app's text colour. To reach the drawing from
script, go through `wrapper.shadowRoot`. The web Robot's `dom` screenshot
copies the shadow tree into its capture.

## Filters

Web, Linux, Windows and the GPU backend draw every SVG filter (the
browser, resvg). On iOS, macOS and Android the vector walker draws the filters made of these primitives:

| Drawn natively | Notes |
| --- | --- |
| `feGaussianBlur` | `stdDeviation` (one or two values), on `SourceGraphic`, `SourceAlpha` or an earlier one-layer result; in linearRGB unless `color-interpolation-filters="sRGB"` |
| `feMerge` | layers in order — a blurred copy under `SourceGraphic` is a glow |
| `feOffset` | `dx` / `dy` |
| `feFlood` | the filter region in one colour |
| `feComposite` | `operator="in"` of a flood into a layer (a tinted silhouette) and `"over"` |
| `feDropShadow` | and the CSS `blur()` / `drop-shadow()` functions |

Anything else — `feColorMatrix`, `feComponentTransfer`, `feBlend`,
`feMorphology`, `feTurbulence`, the lighting primitives, `feImage`,
`feTile`, `feConvolveMatrix`, `feDisplacementMap`, other `feComposite`
operators, a primitive with its own `x`/`y`/`width`/`height` subregion, a
blur of a merged stack, or more than one filter in an element's `filter`
list — renders the filtered group's children **unfiltered**.

Lengths follow resvg: the filter region (default -10% / 120% of the
bounding box, so a glow isn't clipped) and `stdDeviation` are in the
element's user units, scaled by the drawing's transform. The source
layer of a glow stays vector; blurred layers are rasterized at the screen's
pixel density (iOS and macOS: the `drawRect:` context's scale; Android: the display
density, since the `Picture` is recorded in SVG units), at most 2048 px
on a side, and blurred by the SDK itself with the SVG-specified blur, so
every native painter produces the same pixels. `examples/svg-filters` draws a
glow, a drop shadow and an unsupported filter next to the same markup
rendered by resvg.

The native backends re-draw the parsed vector tree at the view's
current bounds every frame, so output stays crisp through resize,
scroll, transform, and retina/non-retina scale changes. A shared
`tree_walker` translates the parsed `usvg::Tree` into per-backend
vector primitive calls (iOS, macOS and Android); web hands markup straight
to the browser.

## Reactive markup

`markup` is reactive: pass a closure reading a `Signal`/`Source` and the
per-backend handler re-renders on change (it subscribes via an
`effect!` when it builds the native view). Use [`markup`] to
coerce a `&str`, `String`, or `Fn() -> String` into the stored closure
shape — static logo constants pass straight through.

`on_load` fires once per successful render; `on_error` fires with a
human-readable description on a parse failure (`resvg`'s parse error on
native; a stub on web, where the failure path isn't observable).

## Size

An `Svg` with no `width` / `height` in its style lays out at its document's
size — the `<svg>`'s `width` / `height`, else its `viewBox` — on every
backend (iOS and macOS report it as the view's `intrinsicContentSize`; Android
through `AndroidBackend::install_intrinsic_size_measure`, one dp per SVG
unit). A size in its style wins, and the drawing scales to fit
it, keeping its aspect ratio.

## Imperative ops

Through the bound `Ref<SvgHandle>`: `intrinsic_size()` returns the SVG's
natural pixel dimensions (from its `viewBox`, or `width`/`height`
attributes), or `None` until the first successful render — call it from
`on_load` if you need the value synchronously after mount. Bind a handle
with `.bind(my_ref.clone())` on the value `Svg(..)` returns.

[`markup`]: src/lib.rs

## Testing checklist

Manual verification per backend — an unchecked **native** box means the code
compiles for that target but isn't confirmed on real hardware yet. Tick each
item as you exercise it.

**Automated**
- [ ] `cargo build -p svg --target wasm32-unknown-unknown` — web target
- [x] `cargo test -p svg --target wasm32-unknown-unknown` (headless Chrome through the workspace runner) — `tests/web_svg.rs`: the wrapper mounts the markup, `intrinsic_size` reads viewBox / width+height through the host node, reactive markup re-renders and skips identical strings, no script in the markup runs, and an SVG's `<style>` styles only that SVG

**Rendering / behavior**
- [ ] **Web** — a known SVG renders crisp inline (the browser's own SVG
  engine); changing the reactive `markup` signal re-renders; `on_load` fires;
  `intrinsic_size()` returns the SVG's natural dimensions after first render.
- [ ] **iOS** — ⚠️ not yet device-confirmed. `usvg` parse → `drawRect:`/`CGContext`
  redraws the vector tree crisply at the view's current bounds through resize /
  scroll / retina scale changes (resolution-independent, no raster step);
  `on_load`/`on_error` fire; `intrinsic_size()` populated.
- [ ] **iOS / Android filters** — ⚠️ not yet device-confirmed.
  `examples/svg-filters`: the left (svg SDK) column matches the right
  (resvg) one for the glow and the drop shadow — present, same spread and
  softness, not clipped; the `feColorMatrix` row's left copy stays orange.
  Host tests cover the planning and the blur (`cargo test -p svg`); the
  iOS painter's tests (glow drawn, shadow direction, mask content, an
  unsized view's intrinsic size) run on the simulator: `cargo test -p svg
  --lib --target aarch64-apple-ios-sim --no-run`, then `xcrun simctl spawn
  <booted udid> <test binary>`. iOS glow / shadow checked on the iPhone Air
  simulator against resvg in `examples/svg-filters`.
- [ ] **Android** — ⚠️ not yet device-confirmed. `usvg` → `Picture` → `PictureDrawable`
  on an `ImageView` scales crisply with bounds; same observable output as iOS + web.
- [x] **Windows** — `tests/windows_svg.rs` on a real Windows 11 HWND (the
  UTM VM): lays out at the intrinsic size, `on_load` fires, `intrinsic_size()`
  populated, a markup change re-renders and re-lays out, bad markup reaches
  `on_error` and keeps the last image.
- [ ] **macOS / other** — no handler registered; verify the framework's `External`
  "not supported" placeholder renders cleanly (no layout artifact or crash).
