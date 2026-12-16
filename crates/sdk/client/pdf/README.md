# `pdf` — render PDF pages on the GPU

Renders a PDF page into the UI through the [`canvas`](../canvas/) primitive, so
it inherits the GPU pipeline ([`vello`](../canvas/vello/) on Metal / Vulkan /
WebGPU) where available and the CPU renderer ([`canvas-native`](../canvas/native/))
where not. **Pure Rust** — PDF parsing + interpretation is
[`hayro`](https://github.com/LaurenzV/hayro); there's no native pdfium/mupdf blob
and no JNI.

```rust
let bytes = std::fs::read("doc.pdf").unwrap();
let element = pdf::Pdf(pdf::PdfView { bytes, page: 0, width: 800.0 });
```

## How it works

```
hayro-syntax (parse) ─▶ hayro-interpret::interpret_page(page, &mut SceneDevice)
                                                            │
   SceneDevice : hayro_interpret::Device  ── records ──▶  canvas_core::Scene
                                                            │
                            canvas-vello (GPU) / canvas-native (CPU)
                                                            │
                                       vello → Metal / Vulkan / WebGPU
```

[`SceneDevice`] implements `hayro_interpret::Device` and records every drawing
instruction into a renderer-agnostic [`canvas_core::Scene`]:

| PDF instruction        | Scene op                                            |
| ---------------------- | --------------------------------------------------- |
| paths (fill/stroke)    | `Fill` / `Stroke` (wrapped in `Save·Transform`)     |
| text (embedded sfnt)   | `DrawOp::Glyphs` runs — vello's GPU glyph pipeline   |
| text (Type1 / no sfnt) | glyph outline → `Fill` (same pixels, no atlas)      |
| Type3 glyphs           | re-interpreted into path ops                        |
| images                 | `Image` blit                                        |
| clips / groups         | `Save`+`Clip`…`Restore` / `Layer`                   |

Text from **embedded** TrueType/OpenType/CID fonts (the common case) becomes
`DrawOp::Glyphs` runs that hit vello's cached-outline GPU glyph path. Standard-14
fonts (resolved from the bundled fallbacks) and Type1 fonts fall back to
outlining each glyph into a `Fill` — identical output, no glyph atlas.

The glyph-space invariant: an outline is normalized to **upem = 1000**, and every
renderer drives its glyph machinery at that nominal em (vello `font_size = 1000`,
skrifa `Size::new(1000.0)`), so the GPU and CPU paths converge to the same pixels
([AGENTS.md](../../../../AGENTS.md) §7).

## Fidelity

Rendered faithfully: vector fills/strokes, text (embedded + standard fonts),
images, clipping, transforms, and:

- **Shadings / gradients** — axial, radial, function-based, and mesh shading
  patterns are sampled (via `hayro`'s encoder) into a texture clipped to the fill.
- **All 16 blend modes** — the full PDF separable + non-separable set (Multiply,
  Screen, Overlay, Darken, ColorDodge, Difference, Hue, Luminosity, …) map 1:1
  onto vello/CoreGraphics/Canvas2D.
- **Soft masks / transparency groups** — `/Luminosity` soft masks (and masked
  groups) render exactly via vello's luminance-mask layer (a `DrawOp::MaskGroup`).
- **Dashed strokes** — dash arrays + phase flow through to every renderer.
- **Color** — ICC, Separation/spot, and CMYK are handled by `hayro`'s color
  management.

Remaining gaps (tracked in [`Warnings`], never silently dropped):

- **Tiling patterns** (`pattern_paints`) draw as nothing — only *shading*
  patterns are modeled; tiling cells aren't yet.
- **`/Alpha` soft masks** (`soft_masks`) render via the luminance path (vello has
  no alpha-mask primitive in 0.9), so they're approximate. `/Luminosity` is exact.
- On the **CPU** fallback (`canvas-native`, sim/emulator only) soft masks draw
  their content unmasked — the GPU path masks correctly.
- Encrypted PDFs are unsupported (a `hayro` limitation).

## Loading a file at runtime

`Pdf` interprets its bytes once, when built. For a document chosen at runtime
(e.g. a file picker), use `PdfReactive`, which reads a closure inside the canvas
`draw` scope and re-interprets only when the document identity (`Rc`) changes —
so updating the signal it reads swaps the page with no remount:

```rust
use std::rc::Rc;
let doc: Signal<Option<Rc<Vec<u8>>>> = signal(None);
let viewer = pdf::PdfReactive(move || doc.get(), /*page*/ 0, /*w*/ 520.0, /*h*/ 680.0);
// from a file picker: doc.set(Some(Rc::new(file_bytes)));
```

The page is fit (aspect-preserved, centered) into the `width × height` box.

### Zooming and knowing when the page is painted

`width` and `height` take a plain `f32` or a live source (`Signal<f32>`,
`rx!(…)`). Zoom by changing that signal, not by rebuilding the element:

```rust
let zoom: Signal<f32> = signal(1.0);
let viewer = pdf::PdfReactive(
    move || doc.get(),
    0,
    rx!(520.0 * zoom.get()),
    rx!(680.0 * zoom.get()),
)
.on_painted(|p: pdf::PdfPainted| log::info!("painted at {}×{} ({}x)", p.width, p.height, p.scale));
```

The same canvas resizes in place: the page is not re-interpreted, and every
canvas renderer keeps showing its last frame across the resize until the page
is painted at the new size, so there is no blank frame. A rebuilt element is a
new canvas, which shows nothing until its drawing surface comes up and the
document has been parsed again (tens of milliseconds on a GPU canvas).

The painter fits the page into the canvas's laid-out size, so `.with_style(…)`
(which replaces the `width × height` sizing) still fits the page to whatever
box layout gives it.

`.on_painted(…)` is called after each paint into a new box: once when a
document first draws, after a document change, and after each resize — never
for a repaint at an unchanged size, and never for a document that fails to
load. It receives the box size and the points-to-pixels scale, and runs from
the scheduler just after the renderer has the new scene, so it may write
signals. (On a GPU canvas's very first paint the drawing surface may still be
coming up when it runs.)
[`examples/pdf-demo`](./examples/pdf-demo/) wires this to the
[`file-picker`](../file-picker/) SDK — **Open PDF…** loads a file from disk and
renders it on the GPU, or on the CPU renderer where the GPU can't run vello. The
app registers both renderers — `canvas_native::register` first, then
`canvas_vello::register`, which steps aside when the GPU can't run it — because
a canvas with no registered renderer panics at mount. Run it with
**`idealyst dev --macos`**, in local mode (the default): the canvas carries a
`draw` closure in its payload that can't cross the dev-server wire, so
canvas-based SDKs don't work with `--runtime-server`.

## Lower-level API

`Document::load(bytes)` → `Document::render_page(i)` returns a `RenderedPage`
{ `scene`, `width`, `height`, `warnings` } if you want the `canvas_core::Scene`
directly (to scale/compose it yourself) rather than a ready-made element.

## Testing checklist

Manual verification per backend — an unchecked **native** box means the code
compiles for that target but isn't confirmed on real hardware yet. PDF renders
through the `canvas` primitive, so behavior tracks the active canvas renderer:
`vello` (GPU) where available, `canvas-native` (CPU) otherwise. Run the
`pdf-demo` example with **`idealyst dev --macos`**, in local mode (the canvas
`draw` closure can't cross the dev-server wire, so not with `--runtime-server`).
Tick each item as you exercise it.

**Rendering / behavior**

A multi-page PDF should render with correct text (embedded sfnt → GPU glyph runs;
standard-14/Type1 → outlined fills), vector fills/strokes, images, clips,
transforms, shadings/gradients, blend modes, and soft masks; the page fits
(aspect-preserved, centered) into the `width × height` box; `PdfReactive`
swaps the document when its signal changes with no remount, and resizes in
place (no blank frame) when its size signals change.

- [ ] **macOS** — verified on Metal (GPU/vello): open a real multi-page PDF via the
  `pdf-demo` + file-picker, confirm text/vectors/images render and pages swap.
- [ ] **iOS** — ⚠️ not yet device-confirmed (compile-checked). Real devices run vello
  on Metal; the **simulator** falls back to `canvas-native` (CPU) where soft masks
  draw content unmasked.
- [ ] **Android** — ⚠️ not yet device-confirmed (compile-checked). Vello on Vulkan on
  real devices; emulator uses the CPU fallback.
- [ ] **Web** — Canvas2D CPU fallback confirmed (2026-09-29, Chromium with WebGPU
  hidden, release build with code splitting and data pruning): the built-in sample's
  box, Type1 title and body text render. The WebGPU (vello) path and a real
  multi-page PDF are not yet confirmed.
- [ ] **Approximations** — confirm the documented gaps surface in `Warnings` and never
  panic: tiling patterns draw as nothing, `/Alpha` soft masks are approximate,
  encrypted PDFs are unsupported.
