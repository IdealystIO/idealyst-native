# `image()` sources

One `src` behaves the same on every backend. This page is the contract;
`runtime_shared::image_src` is its parser, and every backend routes through
it.

## What a `src` can be

| `src` | Loads |
|---|---|
| `https://…`, `http://…` | Fetched off the UI thread. `on_load` on success; `on_error` on a network error, a non-2xx status, or bytes that don't decode. Plain `http` still needs the platform's cleartext exception (iOS ATS, Android network-security config). |
| `data:…` | Decoded in place. Base64 (`data:image/png;base64,…`) or percent-encoded (`data:image/svg+xml,%3Csvg…`), scheme in any case. |
| `image_asset(asset)` | The asset's bytes. `embed_asset!` (bytes compiled in) and `asset!` (a file the build ships, see below) both work everywhere. idea-ui's `Image` and `Avatar` take an asset as their `src`. |
| `/path` (root-relative) | Resolved against the image base, see below. |

Bytes the app already holds are not a `src`: pass them as `bytes` (see
[Bytes](#bytes)).

### Root-relative paths

A `src` starting with a single `/` (`/uploads/x.png`) is joined to the image
base before any backend sees it: `https://api.example.com` + `/uploads/x.png`
→ `https://api.example.com/uploads/x.png`, on every platform.
`server::configure(ClientConfig::new(url))` sets the base; an app without a
server sets it with `idealyst::set_image_base_url(url)`. Only an absolute
`http(s)://` base counts.

With no base set (`server::configure` with `""`, the usual same-origin web
setup, or nothing configured):

- web, SSR and the wgpu renderer in the browser hand the path to the browser,
  which resolves it against the page origin;
- every other backend rejects it, with a warning naming the src.

A file that ships with the app belongs in `asset!`, not at a `/path`: an asset
loads on every platform with no base.

### Rejected

Anything else is **rejected**: `on_error` fires and a warning is logged
(`image(): rejected src "logo.png": …`), once per distinct src, in release
builds too. That covers:

- document-relative paths — `logo.png`, `./a.png`, `../a.png`. On web they
  would resolve against the current route, so they mean something different
  on every screen. Use a root-relative `/path`, an absolute URL, or an asset.
- a root-relative path with no base, outside a browser (see above).
- scheme-relative `//host/x.png` — spell out `https://`.
- `file:`, `blob:`, `content:`, `ftp:` and every other scheme — each is
  readable on some platforms only.
- an empty `src`.

Image formats: PNG, JPEG, GIF (first frame), WebP and SVG, on every backend.
SVG is rasterized at the size it is displayed, at the screen's pixel density
(re-rasterized when either changes); SVG `<text>` is not drawn on
native (convert text to outlines). In the browser — the DOM web backend and
the wgpu renderer running on the web — the browser decodes every format
(the wgpu renderer draws the decoded image into a canvas and uploads the
pixels), so no Rust decoder ships in the web bundle and SVG `<text>` is
drawn there. Because browser decoding is asynchronous, a `data:` or embedded
`src` settles a moment after mount on the web, as it does for `<img>`.

## Bytes

For encoded image bytes the app already holds — a camera frame, a remote
screen, a thumbnail from a database — skip the URL and pass the bytes:

```rust
let frame: Signal<Rc<[u8]>> = signal(first_jpeg);
ui! { image(bytes = frame) }
// any component that takes an `ImageSource`:
ui! { Image(src = frame, width = Some(270.0f32)) }
```

`bytes` takes an `Rc<[u8]>` (static), or a signal, memo or closure of one
(live). In code, `image_bytes(…)` or an `ImageSource` built from the bytes
(`ImageSource::from(rc)`, `ImageSource::from(vec)`,
`ImageSource::from(signal)`) does the same. The formats are the ones above,
sniffed from the bytes.

Each new value decodes and replaces the image in place, with `on_load` /
`on_error` per value, as a changed `src` does; the image keeps showing the
previous bytes until the new ones decode. A value in the same allocation as
the one showing (`Rc::ptr_eq`) is not reloaded. Bytes are never cached by
key, so a source that changes 10 times a second holds one frame:

- the wgpu renderer decodes in place and writes a new frame of the same
  pixel size into the texture already on the GPU;
- the web DOM backend wraps the bytes in a `Blob` and points the `<img>` at
  its URL, revoking the previous one (and the last when the image is
  removed);
- every other backend receives the bytes as a base64 `data:` URI through its
  `data:` path, which decodes per value and keeps nothing.

A `data:` `src` that changes every frame also works, at the cost of a base64
encode per frame; the wgpu renderer keeps a `data:` decode only while an
image shows it. A remote component (a streamed bundle) can't pass bytes to
the host yet: encoding an image with `bytes` there panics, naming the field.

## Events

- `on_load` fires once per successful load with the natural size; `on_error`
  once per failure. A handler installed after the outcome still receives it.
- Changing `src` supersedes the previous load: a slow earlier response never
  replaces a newer `src`.
- Headless renderers (SSR, email, terminal, CPU) fire no events.

## Bundled assets (`asset!`)

`asset!("images/logo.png")` names `assets/images/logo.png` in the crate that
declares it. The build copies that directory into the app, and each platform
reads it from the same relative place:

| Platform | Location |
|---|---|
| Web | `/assets/<path>` (root-absolute, so nested routes resolve it) |
| iOS, macOS | `assets/<path>` in the app bundle's resources (`NSBundle.mainBundle`) |
| Android | `assets/<path>` in the APK (`AssetManager`) |
| Linux, Windows, wgpu (native) | `<exe dir>/assets/<path>`, then `<cwd>/assets/<path>` (`cargo run` from the project root) |
| wgpu in the browser | `/assets/<path>`, like web |
| SSR | `/assets/<path>` |
| Email | inlined as a `data:` URI, read from the same desktop locations (some clients, Gmail among them, strip `data:` images — an image every reader must see belongs at an `https://` URL) |

An asset path may not be absolute or contain `..`.

What the CLI copies, and where (`build_ios::app_assets` does the copying):

- Only the **app** crate's `assets/` ships. Files in a library crate's
  `assets/` are not copied: paths have no crate prefix, so two crates'
  `images/logo.png` would collide. A library that needs a file at runtime
  uses `embed_asset!`.
- Web: `idealyst build --web` and the full-stack `dev` bundle copy `assets/`
  into the bundle root, even when `[package.metadata.idealyst.app.web].assets`
  is an allowlist that doesn't name it. Plain `idealyst dev --web` serves the
  project root, so `/assets/<path>` already resolves.
- iOS: the simulator `.app` gets `<App>.app/assets/`. Device and App Store
  builds reference the staged folder in the generated Xcode project, and
  xcodebuild copies it to the same place.
- macOS: `<App>.app/Contents/Resources/assets/`. When the app has an
  `assets/` folder, `idealyst run`/`dev --macos` always wraps the binary in
  a `.app`. The bare binary from `idealyst build --macos` gets
  `<exe dir>/assets/`. A bare executable's `NSBundle.mainBundle` resource
  path is its own directory.
- Android: APK entries `assets/<path>`, which the app opens as
  `AssetManager.open("<path>")`. Media formats that are already compressed
  (png, jpg, webp, mp4, …) are stored uncompressed, so `openFd` works on them.
- Linux, Windows, wgpu: `<exe dir>/assets/` next to the built binary.

On native platforms a copy only rewrites files whose size or modification
time changed, and it removes files deleted from `assets/`. The web bundle is
rebuilt from scratch on each build. Symlinks inside `assets/` are skipped,
so a link can't pull a file from outside the folder into an app.

`embed_asset!` needs none of this — the bytes are in the binary — so it is the
right choice for small images, and `asset!` for large ones.

## Fit and position

Two style properties place the bitmap in the image's box, the same on every
backend:

- `object_fit` (`Fill`, `Contain` default, `Cover`) scales it: stretched,
  fitted inside with a letterbox gap, or filling the box and cropped.
- `object_position` (`Center` default, `Top`, `Bottom`, `Left`, `Right`,
  `TopLeft`, `TopRight`, `BottomLeft`, `BottomRight`) moves the scaled
  bitmap. Under `Cover` it picks the edge that is kept (`Top` keeps the top
  of a hero photo and crops the bottom); under `Contain` it picks where the
  gap goes; `Fill` ignores it. A one-edge value centres the other axis, as
  CSS `object-position: top` does.

```rust
stylesheet! {
    pub HeroPhoto<()> {
        base(_t) {
            width: Length::pct(100.0),
            height: 320.0,
            object_fit: ObjectFit::Cover,
            object_position: ObjectPosition::Top,
        }
    }
}
```

The rect the bitmap draws into is one shared computation,
`runtime_shared::object_fit_rect`, so every backend crops the same pixels.
Web and SSR write CSS `object-fit` / `object-position`. GPU and Windows
draw into the rect. A centred image keeps each platform's own fit (iOS
`contentMode`, macOS layer `contentsGravity`, Android `ScaleType`, GTK
`content-fit`). Those can scale or align but not both, and a layer's
`contentsRect` can only crop (outside the unit square it smears the edge
pixels), so an off-centre image draws at the rect instead: a content subview
on iOS, a content sublayer on macOS, a `ScaleType.MATRIX` matrix on Android,
and a wrapping paintable on GTK. The image measures the same either way.

## Not a `src`

Per-image headers: `image()` takes none. For an API behind sign-in, set the
headers once for its origin and every native load sends them:

```rust
origin_headers::set("https://api.example.com", "Authorization", &format!("Bearer {token}"));
// sign-out:
origin_headers::clear("https://api.example.com");
```

The image fetch on iOS, macOS, Android, Linux, Windows and every GPU host
sends them, as do a `webview`'s URL load (iOS, macOS, Windows; the top-level
load only) and every `net` request (where the request's own header of the
same name wins). A header goes to that exact origin (`scheme://host[:port]`)
only, read as the URL Standard reads it, which is how the hosts' clients pick
the server: `https://evil.com\@api.example.com/` loads from `evil.com` and
gets none of `api.example.com`'s headers, and a URL that parsers read
differently gets no headers at all. On web a browser `<img>` can't carry headers: there the same-origin
cookie covers it, or serve such images through signed URLs, or fetch the
bytes yourself and pass them as [`bytes`](#bytes). A change applies to loads that start
after it; an image already showing is not fetched again.
