# Server-side rendering and static export

`backend-ssr` renders an app's tree to a complete HTML document (markup, the
scoped CSS its styles use, font links) for any route, with no browser. Three
ways to use it, all plain cargo:

| | Call | Feature |
|---|---|---|
| Static export (SSG) | `backend_ssr::newcore::export_site` | none |
| Production server, beside server functions | `backend_ssr::axum::router` | `axum` |
| Preview server | `backend_ssr::newcore::serve` (tiny_http, not for production) | `serve` |

`idealyst build --ssg` and `idealyst dev --ssr` generate a bin that makes the
same calls; nothing below needs the CLI.

## The rules that make the page hydrate

- **Register what the client registers.** Pass the app's
  `register_scene_extensions` (the same hook the web build calls), so every
  extension renders on the server as it does in the browser.
- **Scene extensions adopt the server's node.** An SDK's web handler must
  create its top element through `DocumentOps::create_element`, or hydration
  stalls on the server's copy and rebuilds every later sibling. See
  [Render on the server and hydrate](runtime-extensions.md#render-on-the-server-and-hydrate).
- **Build the client with `idealyst/hydrate`** (`idealyst = { features =
  ["hydrate"] }` on the web build), so the bundle adopts the server's DOM
  instead of replacing it.
- **Find the bundle with `resolve_bundle_module`.** A staged web build names
  its entry `pkg/<lib>.<hash>.js`; `resolve_bundle_module(dist, "<lib>")`
  returns that path for the boot script.
- **Premint builds** link `premint.css` from every page and arm the guard:
  `resolve_premint_css(dist)` gives the link (`premint_css` below), and
  `install_premint_classes(css.classes.clone())` must run once before
  rendering. The server must be compiled with the same `--cfg
  idealyst_premint*` flags as the wasm (see `docs/styling.md`).

**Presented routes render as pages.** A server has no window width, so a
stack route with a presentation
([Presented screens](primitives.md)) renders its screen as
a page, with no surface and nothing beneath it. The browser hydrates that
same node and, from its first animation frame, moves it into the surface on
a wide window. The screen is built once. A stack's default detail
(`default_detail`) isn't rendered on the server: the list is bare there, and
the default is there from the client's first animation frame.

## `src/bin/ssr.rs`

```rust
// [[bin]] name = "ssr", required-features = ["ssr"]
// [features] ssr = ["dep:backend-ssr", "dep:axum", "dep:tokio"]
// backend-ssr = { version = "…", features = ["axum"], optional = true }
use std::path::PathBuf;

use backend_ssr::newcore::export_site;
use backend_ssr::{resolve_bundle_module, ExportOptions, ServeConfig};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let dist = PathBuf::from("dist/web"); // the built web bundle
    let bundle_module = resolve_bundle_module(&dist, "my_app");

    // `ssr --export <dir>`: write a static site and exit.
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--export") {
        let out = PathBuf::from(&args[i + 1]);
        let report = export_site(
            &out,
            &ExportOptions { bundle_module, ..Default::default() },
            my_app::register_scene_extensions,
            my_app::app,
        )?;
        println!("wrote {} pages", report.written.len());
        return Ok(());
    }

    // Otherwise serve: pages rendered per request, the bundle's files, and
    // the app's server functions, from one process.
    let pages = backend_ssr::axum::router(
        ServeConfig { bundle_module, static_dir: Some(dist), extra_head: None, premint_css: None },
        my_app::register_scene_extensions,
        my_app::app,
    );
    let app = server::router().fallback_service(pages);
    axum::serve(tokio::net::TcpListener::bind("0.0.0.0:3000").await?, app).await
}
```

Drop `server::router()` (use `Router::new().fallback_service(pages)`, or
`pages` alone) when the app has no server functions.

## Overlays and animation on the server

The server runs no frames, so the page shows every animation where it
settles: a Modal open at render time is drawn at full opacity, not at its
enter fade's first frame. Its portal root is placed as the browser's is
(`position: fixed` plus the overlay's placement, marked
`data-ssr-portal`), so it covers the page instead of sitting in document
flow. Tests: `crates/backend/ssr/tests/open_overlay.rs`.

When the client hydrates, an overlay's content is built fresh under its
own root on `<body>`, where the browser keeps portals, and the server's
`data-ssr-portal` root leaves the page. Everything around the overlay
still adopts the server's DOM. An overlay that only the client opens is
built the same way, and the page around it adopts as usual. Tests:
`crates/backend/web/src/newcore_hydrate.rs` (the `overlay` cases), which
hydrate the markup `open_overlay.rs` pins.

## Presented screens and the fragment

A server never receives a URL's fragment, so for `/files#settings` it renders
`/files` alone. The client adopts that page and opens the presented screen in
its first animation frame, without the page being rebuilt. A screen's own
path renders it as a page, as before; keep a route in the path with
`Presentation::in_fragment(false)` when its server render is the point.

## `on_mount` runs on the client only

A view's `on_mount` means "realized on a live host", as React's
`useEffect` runs only in the browser: the server render (`render_*`,
`export_site`, `axum::router`) never runs it, and neither does the email
backend. The hydrating client runs it when it adopts the view. So a flag
`on_mount` sets gates content that should appear only once the page is
live, with no `cfg!(target_arch = "wasm32")`:

```rust
let live = signal(false);
ui! {
    view {
        if live.get() { LiveChart() } else { image(src = "/assets/chart.png") }
    }.on_mount(move |_| live.set(true))
}
```

The static HTML has the image; the client swaps in the chart after it
hydrates. `bind(ref)` and `on_handle` still receive the handle on the
server (the server's handle answers no geometry). The rule follows the
host's `caps::HostOutput`: a `Document` host (SSR, email) skips the hooks,
every other host runs them. Tests: `crates/backend/ssr/tests/on_mount.rs`.

## Accessibility in the static HTML

Every primitive writes the role and ARIA attributes the web backend writes
on its live element, from the same table
(`AccessibilityProps::dom_attributes`): a `text` with `a11y_role =
Role::Header` is `<span role="heading">` (with `aria-level` when it has
a `heading_level`), a view with `Role::List` and a
label is `<div role="list" aria-label="…">`, `a11y_hidden` is
`aria-hidden="true"`, and a primitive with an inferred role (toggle
`switch`, spinner `progressbar`, icon `img`, virtualizer `list`) carries it
with no authored role. Crawlers and readers without JavaScript get the
page's headings and landmarks, and hydration (which adopts by tag) finds
the attributes already in place. A bag replaced during the render (a
pressable's `a11y_state`) is written as it stands when the page is
serialized. Tests: `crates/backend/ssr/tests/a11y_attributes.rs`.

## Static export

`export_site` crawls every literal route the app's navigators declare and
writes `<out>/<path>/index.html` per page (`/` → `index.html`, `/about` →
`about/index.html`), so a static host that serves `index.html` as the index
document resolves deep links with no rewrite rule. Copy the web bundle's
files (`pkg/`, fonts) into the same directory. `ExportOptions::bundle_module:
None` writes pages with no boot script: a static site that never loads the
app.

Two limits: a route with a `:param` segment needs explicit values and is
skipped (listed in `ExportReport::skipped_parameterized`), and a route
reachable only inside a lazily loaded screen is not found, because the crawl
renders each page once and does not wait for lazy chunks.

`idealyst build --ssg` runs the export after the web bundle is staged and
compressed, then brings the pages' compressed forms up to date with
`build_web::precompress_pages`: every exported page gets a fresh `<page>.br`
on a release build (the same rule as the bundle: off with `--no-brotli`, off
in debug, where a `.br` left from an earlier build is removed instead), and
`--gzip` gzips each page in place. Without this, a host that serves
precompressed files (nginx `brotli_static`, Caddy `precompressed`, a CDN
edge) would send the staged shell for `/` and plain HTML for every other
page.

## Head tags

Each page preloads the fonts its `@font-face` rules link, or exactly the
app's `[package.metadata.idealyst.app.web].preload_fonts` when it lists
any: the CLI's SSR wrapper installs that list with
`install_preload_fonts`, and a hand-written server calls it at startup
(see [Fonts](fonts.md)).

Each page's `<head>` comes from the `PageMetadata` its screens set with
`set_page_metadata` (merged newest-first, field by field; see the
navigation guide's "Page title and metadata"). `render_document` writes:

| Field | Tags |
|---|---|
| `title` | `<title>`, `og:title` |
| `description` | `<meta name="description">`, `og:description` |
| `og_image` | `og:image` |
| `canonical_url` | `<link rel="canonical">` |
| `og_type` | `og:type` |
| `og_url` | `og:url` |
| `twitter_card` | `twitter:card`, plus `twitter:title`, `twitter:description` and `twitter:image` copied from the fields above |
| `noindex: true` | `<meta name="robots" content="noindex">` |

An unset field writes no tag, and every value is attribute-escaped.
Unfurlers need `og_image` and `og_url` absolute; the document writes them as
given.

`render_document(page, bundle_module, extra_head, premint_css)` writes
`<html lang="en">`. For another language, or to pass the inputs as one value,
call `render_document_with(page, &DocumentOptions { bundle_module,
extra_head, premint_css, lang, preload_fonts, app_head })`; `DocumentOptions::default()` is the
`render_document(page, None, None, None)` document. The web backend keeps
the same tags current as the app navigates, so a server-rendered page and
one reached in the browser carry the same head.

Tests: `render_document_with_writes_share_tags_lang_and_noindex` and its
neighbours in `crates/backend/ssr/src/lib.rs`.

### The app's `index.html` head

The dev server and the client-only web build serve the project's
`index.html`, so the `<style>`, `<meta>` and `<link>` tags in its `<head>`
apply there. Server-rendered and exported pages carry the same head: the
CLI's SSR wrapper (`idealyst build --ssg`, `build --ssr`, `dev --ssr`) bakes
the project's `index.html` and installs its head with
`install_app_head(head_inner(INDEX_HTML).to_string())`. A hand-written
server makes the same call at startup (`include_str!("../index.html")`), or
passes `DocumentOptions::app_head` for one document.

A project with no `index.html` is served a default one by dev and the client
build (`build_web::default_index_html`): a full-height `#app` column, a light
`body` background and the system UI font. The SSR wrapper bakes that same
default, so its pages carry the same head. A hand-written server with no
`index.html` carries no app head.

The document writer owns some of those tags, so the app head is
de-duplicated against each page:

- `<meta charset>` is always the writer's.
- The app's `<meta name="viewport">` replaces the writer's default.
- An app `<title>`, `<meta name=…>`, `<meta property=…>` or
  `<link rel="canonical">` is dropped on a page whose `PageMetadata` writes
  the same key (the table above), so the page's own value wins and the app's
  fills in only what the page leaves unset (an `index.html` `<title>` stays
  on pages that set none).
- A `<script>` that loads the web bundle (`pkg/` in its `src` or body) is
  dropped: the writer boots the bundle itself, or leaves it out of a static
  page. Other scripts stay; comments are dropped.

The kept tags go right after charset and viewport, before the framework's
font preloads and stylesheets, which is where they sit in the dev document
(the runtime appends its styles after the `index.html` head), so rules of
equal specificity resolve the same way in both.

This is the place for page-level CSS no style prop reaches: `:root {
color-scheme: dark }` (native scrollbars and form controls),
`-webkit-font-smoothing: antialiased`, a `body` background behind the app.
Put it in a `<style>` in `index.html` and it applies in dev, in the client
build, and on every exported page.

Tests: `ssg_export_drops_index_html_head_3898` and
`app_head_yields_to_page_metadata` in `crates/backend/ssr/tests/ssg_app_head.rs`,
`ssg_export_drops_index_html_head_3898_wrapper_bakes_it` and
`ssg_export_without_index_html_loses_default_head_3961` in
`crates/tools/build/ssr/src/lib.rs`.

## Production server

`axum::router` serves `static_dir`'s files and renders every other GET or
HEAD path, each render on a thread of its own (the renderer's per-render
state is thread-local, and a panicking render answers 500 without taking the
server down). Other methods get 405. As the fallback of `server::router()` it
answers what the server functions don't; see `docs/server-functions.md` §9.

Tests: `crates/backend/ssr/tests/export_site.rs` (the export layout and
contents) and `crates/api/server/tests/ssr_beside_router.rs` (one process
serving a page, a bundle file and a server function).
