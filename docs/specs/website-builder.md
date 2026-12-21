# Website builder on the design tool

| | |
|---|---|
| Status | Draft |
| Version | 0.1.0 |
| Author | Website builder scoping session (Opus), 2026-12-21 |
| LumiTask | None yet. No item found in the `idealyst` workspace; create a feature project on approval and rename this file `NNNN-website-builder.md` |
| Design | Pending design (the studio panels in section 5) |

## 1 Summary

**Problem.** The design tool (`crates/design/*`) can already build app
screens through design-mcp, with a live preview. It can't produce a
website. Its model has no page metadata, no site header or footer, and no
marketing vocabulary. Nothing in the model varies with screen width.
Images and fonts don't work in the preview, and nothing publishes. A person
who asks their agent for "a landing page with pricing" gets an app screen
with an app title row. That screen crushes on phones, and there is no way
to put it on the web.

**Who it's for.** Anyone with an MCP-capable agent who wants a real
marketing or brochure website, built by talking and watching the live
preview. Second audience: idealyst's own sites (`websites/site`,
`websites/website`, the redesign in `docs/proposals/website-redesign.md`),
which today hand-roll their heroes, top bars and footers.

**Goals.**
- An agent builds a multi-page site out of design models, and the preview
  shows it as a website (site header, sections, footer) at phone and
  desktop width.
- One command publishes a folder of static HTML that any static host can
  serve. Every page is real HTML before any script runs. Pages carry
  titles, descriptions, Open Graph tags and canonical links. The folder
  includes a sitemap, robots.txt, a 404 page and redirects.
- Publishing takes seconds and needs no Rust toolchain.
- Brand (colours now, fonts in phase 2) comes from the model's theme. The
  preview and the published site look the same.
- Every base idealyst SDK that draws UI is in the preview as one fixed
  set. Examples: charts, table, markdown, codeblock, svg, qr, datetime,
  menu, toolbar, maps, video, rich-text and pdf. Each model lists the SDKs
  it uses in an `sdks` field, so turning it into a full app bundle later
  knows what to include. This is LumiTask #3833, added to this spec by the
  manager at Nicho's request on 2026-12-21.
- The order of work gets a publishable site out soonest. Phase 1 alone is
  enough to ship a static marketing site.

**Non-goals.** Things a reader might assume are included but aren't:
- CMS collections, blog-post lists, or binding pages to server data. Nicho
  will scope these separately. Section 6 notes where phase 1 must leave
  room for them.
- Visual drag-and-drop editing. The agent edits, and the person points and
  comments (artifact-tool phase 2).
- A general reusable-component system ("componentification"). Nicho wants
  to discuss it separately. Section 2.3 records the need and the options.
  Phase 1 reuses only the site-wide header and footer.
- Hosting, custom domains and accounts. Phase 3 deploys to hosts the user
  already has.
- Scripted interactivity on published pages in phase 1. Accordions, tabs,
  modals and a hamburger menu come in phase 2 (Q-2).
- Parameterised routes (`/blog/:slug`). These belong to CMS work.
- Analytics, A/B tests and localisation.

## 2 Feature description

A **site** is an app model (`*.app.json`) whose navigator is `site`. Its
routes are pages. It gains a `site` block with site-wide settings: base
URL, language, title template, default description and image, favicon,
header and footer models, 404 page and redirects. Each route gains
optional page metadata and a draft flag.

The live preview draws a site the way the published site will look. Each
page sits inside a `SitePage`, with the site's header model above and its
footer model below, all in one scroller. App chrome (AppFrame sidebar and
tabs) is never drawn for a site.

Sections are composed from the kit plus a new site kit crate,
`idea-ui-site` (Q-4). It provides SitePage, SiteSection, SiteHeader,
SiteFooter and Hero. idea-ui also gets small additions: responsive Grid
columns, link-shaped buttons, same-tab internal links, and image fit and
aspect.

**Publishing renders the models directly, without generating Rust**
(Q-1). The design host already renders a model to a full HTML document
over the SSR backend, with no codegen
(`crates/design/host/src/render.rs:119-145`,
`backend_ssr::render_document`). A prebuilt **stock site host** does the
same for every page, using the stock kit and the model's theme. It writes
`index.html` per route plus the site files. design-mcp exposes this as
`design_publish` and as `design-mcp publish`. `design_generate` plus
`idealyst build --web --ssg` stays the way out (an "eject") for a site
that needs project Rust.

**The SDK set.** Today the stock tier is `idea_ui`, `idea_ui_layout`
and `idea_ui_nav` (`crates/design/model/src/vocab.rs:110`). The stock
preview, the stock vocabulary and the stock site host all gain one fixed
set of base SDKs that draw UI, listed in DB-5. There are no per-project
tiers. A model names the SDKs it uses in `sdks`. `design_edit` adds an
entry when an op inserts a component from an SDK, and the check refuses
a model that uses an unlisted SDK. Codegen reads `sdks` to name the
dependencies. Chart and table data in a model is literal sample data:
the preview draws it, and codegen turns it into a slot for apps (Q-11
covers sites). Static publishing is unaffected by the size of the set,
because published pages carry no wasm in phase 1. A later site player or
eject build includes only the SDKs in `sdks`.

Published pages in phase 1 carry **no script**. All width behaviour is CSS
(`@media` rules from stylesheet `breakpoint` blocks, which the SSR head
CSS already emits: `crates/backend/ssr/src/lib.rs:473-487`). The server
renders at a fixed 1280x800 (`lib.rs:1007`), so anything that reads the
breakpoint in code would be frozen at desktop on a phone. That makes
"width behaviour in CSS only" a hard rule for site components (BR-3), and
a publish check enforces it.

### 2.1 Business rules

- **BR-1** A published page MUST contain its full text content and
  internal links as HTML before any script runs.
- **BR-2** A site's published output MUST be a self-contained folder: no
  absolute file paths, and no references to the design tool, the preview
  server or files outside the folder. The only exceptions are remote URLs
  the model names itself (Q-8).
- **BR-3** Site-tier components (idea-ui-site, plus the idea-ui pieces a
  site page may use) MUST express width-dependent layout only through
  stylesheet `breakpoint` blocks or container queries. They MUST NOT read
  `current_breakpoint()` or `viewport_size()` during build.
- **BR-4** The preview of a site MUST draw the same tree and theme that
  publishing writes. A route's screen is wrapped in the same SitePage,
  header and footer, using the same theme tokens.
- **BR-5** A route marked `draft: true` MUST appear in the preview and
  MUST NOT be written, linked from the sitemap, or listed in redirects
  targets by `design_publish`, unless `drafts: true` is passed.
- **BR-6** Publishing MUST refuse (error, nothing written) a site with
  any failing check from section 4.2 API-6. That includes slot or code
  nodes, server calls, resources, and components marked script-only.
- **BR-7** Publishing MUST only write inside its output directory, and
  MUST replace that directory's previous contents only after the new
  output is fully rendered (render to a sibling temp dir, then swap).
- **BR-8** Every visible and accessibility string in the new components
  MUST be settable by the model (CLAUDE.md §9). No component may draw
  fixed English text such as "Menu" or "Skip to content" that a site
  can't change.
- **BR-9** Every new model field MUST be optional and default to today's
  behaviour, so existing app and screen models load and check unchanged.
- **BR-10** A model's `sdks` MUST list every SDK whose component appears
  in its tree, and only SDKs from the fixed set. `design_edit` MUST add
  missing entries in the same write as the op that needs them.
  `design_check` MUST report an unlisted or unknown SDK as an error.
- **BR-11** The stock preview, the stock vocabulary and the stock site
  host MUST link the same SDK set at the same versions, so a component
  that checks also renders and publishes. If an SDK component can't
  render without a script, it goes on the publish check's script-only
  list (API-6).

### 2.2 Use cases

- **UC-1 Start a site**
  - Actor: the person's agent, through design-mcp.
  - Starts with: an empty project directory.
  - Steps:
    1. `design_new` with `{"from":"landing_site","name":"Acme"}`
       (recipe), or `kind:"app", navigator:"site"` with routes.
    2. The tool writes the app, a home screen on the `site` layout, and
       header and footer component models.
  - Result: the preview URL shows the home page with header and footer at
    390 and 1280.
  - Fails when: the name isn't PascalCase, or a target path exists. Same
    errors as today's `design_new`.
- **UC-2 Compose a marketing page**
  - Actor: agent.
  - Starts with: a site from UC-1.
  - Steps: `design_edit` inserts SiteSection bands holding a Hero, a Grid
    of Cards with `columns: 3, columns_compact: 1`, pricing Cards, a
    testimonial and a CTA band.
  - Result: on the phone render the grid is one column. On desktop it is
    three, inside the site's content width, and the band backgrounds run
    full width.
  - Fails when: a prop value is invalid. Same check errors as today.
- **UC-3 Set page and site metadata**
  - Actor: agent.
  - Steps:
    1. `set_file` on `site` sets `base_url`, `title_template`,
       `description`, `og_image`, `favicon` and `lang`.
    2. `set_file` on `routes` gives a route `meta.title` and
       `meta.description`.
  - Result: `design_check` on the app reports pages missing a title or
    description as warnings. The published `<head>` carries the tags.
  - Fails when: `base_url` isn't an absolute `https?://` URL, or a meta
    image path doesn't exist under the project. Both are check errors.
- **UC-4 Use an image**
  - Actor: agent.
  - Steps:
    1. `design_asset` with `{"op":"import","from":"<local path or https URL>"}`.
    2. The tool copies the file to `assets/<name>`, and returns its path
       `/assets/<name>`, pixel size and bytes.
    3. The agent sets `Image.src` to that path.
  - Result: the live preview and `design_preview` draw the image. Publish
    copies it.
  - Fails when:
    - The type isn't an image.
    - The file is over the size limit.
    - The URL can't be fetched.
    - The name is taken by a different file. The tool returns the
      existing path when the bytes are the same; otherwise it adds a
      suffix.
- **UC-5 Publish**
  - Actor: agent, or the person running `design-mcp publish` in a
    terminal or CI.
  - Starts with: a site that passes its checks.
  - Steps: `design_publish {"app":"design/site.app.json"}`.
  - Result: `dist/site/` holds:
    - one `index.html` per non-draft route;
    - `404.html`, `sitemap.xml` (when `base_url` is set) and `robots.txt`;
    - `_redirects` and `redirects.json`;
    - the favicon links and files, and the copied assets.
    The tool reports pages, bytes, elapsed time, and a local URL that
    serves the folder from the preview server.
  - Fails when:
    - Checks fail. The tool lists them and writes nothing (BR-6).
    - The output path is outside the project.
    - The stock site host isn't installed. The tool names the expected
      path and the packaging command.
- **UC-6 Review the published result**
  - Actor: the person.
  - Steps: open the "Published" link from the publish result, or the
    studio's Published entry.
  - Result: the static folder is served by the preview server under
    `/published/`. Links between pages work by full page loads, with no
    script.
- **UC-7 Keep a page out of the release**
  - Actor: agent.
  - Steps: `set_file` routes with `draft: true` on a route.
  - Result: the preview marks the page as a draft. Publish skips it
    (BR-5), and the result lists skipped drafts.
- **UC-8 Eject to code**
  - Actor: a developer.
  - Steps: `design_generate` on the site app with `--project-host`, then
    `idealyst build --web --ssg`.
  - Result: phase 1 makes no promise that this matches `design_publish`
    byte for byte. It MUST compile, and it MUST render the same routes
    with the header and footer. See WP-12.

- **UC-9 Use an SDK component**
  - Actor: agent.
  - Starts with: any screen model, in an app or a site.
  - Steps:
    1. `vocabulary` lists SDK components beside the kit, for example
       `charts::LineChart`, `video::Video` and `markdown::Markdown` (the
       exact names come from WP-14's audit).
    2. `design_edit` inserts a chart with literal sample series.
  - Result:
    - the edit's write adds `"charts"` to `sdks`;
    - the live preview and `design_preview` draw the chart from the
      sample data;
    - `design_generate` names the `charts` dependency and turns the
      sample data into a slot (`fn sales_series(&State) -> …`) for an
      app.
  - Fails when:
    - the component isn't in the set (unknown-component, as today);
    - a hand-edited file uses an SDK not in `sdks` (check error, BR-10);
    - the sample data has the wrong shape (type-mismatch, as today).

### 2.3 Shared sections ("componentification"): need and options, not decided here

**Need.** Sites repeat whole sections across pages: a CTA band, a logo
cloud, a pricing table. Editing one copy should edit all of them. Phase 1
covers only the site-wide header and footer, through `site.header` and
`site.footer` references to `kind:"component"` models (DB-1).

**Options for Nicho's discussion:**
1. **Instance nodes**, `{"id":"cta","use":"design/cta.component.json","props":{...}}`.
   A component model declares params, and the instance passes values.
   Node ids inside an instance would be namespaced as `cta/title`. This is
   closest to Webflow's components.
2. **Instances with overrides**: option 1, plus per-instance overrides of
   any inner node's text or props by inner id (Figma/Builder.io symbols).
3. **Copy from section recipes**: no live link. Simple, but edits don't
   propagate.
4. **Project Rust components**: already possible through the `project`
   palette tier. They draw as placeholders in the stock preview and can't
   publish model-direct.

**What phase 1 does so as not to block any of these:**
- `site.header` and `site.footer` take the same path form an instance
  would.
- The preview's assembly (WP-9) and the publisher (WP-6) resolve
  referenced models through one function, `design_model::site::resolve`,
  which a later `use` node can call.
- Node ids stay unique per file. Assembly never merges id spaces; it
  prefixes ids of a referenced model with `<ref-key>/` in the outline and
  in test ids.

## 3 Data model

There is no database. "Data model" here means the design model files.
DB items are format changes in `crates/design/model`. All are additive,
optional fields in format 2 (BR-9). Older design-mcp builds reject files
that use them, because the structs are `deny_unknown_fields`
(`crates/design/model/src/app.rs:8-20`). The `kit` field moves to the
release that ships them, which is the existing gate for "needs a newer
previewer".

```
site.app.json ──routes[]──▶ page.screen.json   (layout: site, root = Stack of SiteSections)
      │ site.header ─────▶ header.component.json (root = SiteHeader)
      │ site.footer ─────▶ footer.component.json (root = SiteFooter)
      │ site.not_found ──▶ not_found.screen.json
      └ site.favicon / og_image / route meta.image ──▶ assets/*
```

- **DB-1 App: `navigator: "site"` and a `site` block**
  - Changes:
    - `Navigator` gains `Site` (`app.rs:30-33`).
    - `App` gains `site: Option<Site>`, which is required when
      `navigator == site` and an error otherwise.
  - `Site` fields:
    - `base_url: Option<String>`. Absolute `http(s)://` URL with no
      trailing slash. Used for canonical links, `og:url` and the sitemap.
    - `lang: String`, default `"en"`. BCP 47 tag, written to `<html lang>`.
    - `title_template: Option<String>`. Must contain `{page}`, for example
      `"{page} · Acme"`. The home route uses its own title verbatim when
      `meta.title_exact` is true.
    - `description: Option<String>`. The default meta description.
    - `og_image: Option<String>`. A project-relative `/assets/...` path,
      or an https URL (Q-8).
    - `favicon: Option<String>`. A `/assets/...` PNG or SVG. Publish
      writes the `<link rel=icon>` tags.
    - `header: Option<String>` and `footer: Option<String>`. Project
      paths to `kind:"component"` models.
    - `not_found: Option<String>`. Path to a screen model, published as
      `404.html`. When absent, publish writes a minimal 404 from the
      layout with the text from `not_found_text`.
    - `not_found_text: Option<String>`. Default `"Page not found"`; only
      used without `not_found`.
    - `redirects: Vec<Redirect{from: String, to: String, status: u16}>`.
      `from` is a static path. `to` is a path or an absolute URL. `status`
      is 301 or 302, default 301.
    - `robots: Robots{index: bool}`, default `index: true`.
      `index: false` writes `Disallow: /` and a `noindex` meta on every
      page, for staging sites.
    - `content_width: Choice`, `narrow|regular|wide`, default `regular`.
      The default width cap for SiteSection.
  - Route fields (`app.rs:37-42`), all optional:
    - `meta: RouteMeta{title, title_exact: bool, description, image,
      canonical, noindex: bool}`;
    - `draft: bool`;
    - `sitemap: bool`, default true.
  - Validation, as check errors:
    - `navigator: site` requires `site`.
    - Redirect `from` must be unique and must not equal a route path.
    - Referenced models must exist and be the right kind: header and
      footer are components; not_found is a screen.
    - `og_image` and `favicon` paths must exist.
    - Route paths stay static (`app.rs:106-113`).
  - Serves: UC-1, UC-3, UC-5, UC-7, BR-5, BR-9.
- **DB-2 Screen layout `site`**
  - Changes:
    - `scaffold.rs` gains a `site` layout. The tree is
      `{"id":"body","c":"idea_ui::Stack","props":{"gap":{"choice":"none"}}}`
      with no Page and no PageHeader. The site's SitePage supplies the
      frame, the scroller and the header.
    - A screen on this layout records `"layout":"site"` in a new optional
      `Model.layout: Option<String>` field, so rules can tell site pages
      apart. `header-per-screen` and `one-scroller` (from
      `crates/design/rules/src/lib.rs:26-35`) skip models with
      `layout == "site"`.
  - Serves: UC-1, UC-2.
- **DB-3 Component models as header/footer**
  - No format change: `kind:"component"` exists (`model.rs:87-92`).
  - New check: a component referenced as `site.header` must have
    `idea_ui_site::SiteHeader` as its root. A `site.footer` must have
    `idea_ui_site::SiteFooter` as its root.
  - Serves: UC-1, section 2.3.
- **DB-4 Theme unchanged in phase 1** (no work package; it records that
  phase 1 changes nothing here)
  - `Theme{base, tokens}` (`stock.rs:14-34`) already carries colours,
    spacing, radius and type sizes.
  - Fonts are phase 2 (P2-3). The format there is sketched in section 8
    so phase 1 leaves room: `theme.fonts`.
  - Serves: UC-2.
- **DB-5 Model `sdks` field and the fixed SDK set**
  - Changes:
    - `Model` (`crates/design/model/src/model.rs:16-52`) gains
      `sdks: Vec<String>`. It defaults to empty, and `save` omits it when
      empty, so existing files stay byte-identical.
    - An app's set is the union of its screens' sets. The app file
      doesn't repeat it.
  - Values: crate names from one constant, `SDK_CRATES`, in
    `crates/design/model/src/vocab.rs` beside `KIT_CRATES`. The initial
    set is Nicho's list: `charts`, `table`, `markdown`, `codeblock`,
    `svg`, `qr`, `datetime`, `menu`, `toolbar`, `maps`, `video`,
    `rich-text` and `pdf`. WP-14 confirms each crate draws UI and
    reports any it drops.
  - Tier:
    - SDK components get `Tier::Sdk` in the vocabulary;
    - they need no palette opt-in, because the set is fixed for every
      model;
    - `palette` keeps gating only `primitives`, `project` and `code`.
  - Sample data:
    - chart and table data props take literal `list` and `record` values
      (`crates/design/model/src/value.rs:17-51` already has both);
    - each such prop carries `"sample": true` in the vocabulary, so
      codegen knows to emit a slot (WP-17).
  - Migration: none. Every existing model has no SDK components, so an
    empty `sdks` is correct.
  - Serves: UC-9, BR-10, BR-11.

## 4 API

### 4.1 Existing endpoints

| Endpoint | Use | Change |
|---|---|---|
| `design_new` (`crates/design/mcp/src/service.rs:722-794`) | writes screens, components, apps, recipe copies | Extended: `navigator: "site"`, layout `site`, site recipes (API-1) |
| `design_edit` + `set_file` (`model/src/ops.rs:16-62,273`, `app.rs:49-53`) | edits models and app fields | Extended: `set_file` accepts `site`; route objects accept `meta`, `draft`, `sitemap` (DB-1) |
| `design_check` | model checks + RULES warnings | Extended: site checks and publish checks (API-6) |
| `design_preview` (`service.rs:912-961`, `mcp/src/browser.rs:233`) | stock Chromium stills at 900px tall | Extended: site assembly, `full_page` (API-4) |
| live preview server (`mcp/src/live.rs`, `crates/design/studio`) | live studio, app assembly | Extended: site assembly, `/assets/` and `/published/` routes (API-5) |
| design-host `render` (`host/src/render.rs:126-179`, `host/src/protocol.rs:29-43`) | renders one model over SSR | Reused; gains `export_site` (API-3) |
| `backend_ssr::render_document` (`crates/backend/ssr/src/lib.rs:882-1002`) | full HTML document with head CSS and metadata | Extended: `lang`, extra meta (API-7) |
| `runtime_shared::set_page_metadata` (`crates/runtime/shared/src/page_meta.rs:39-48,112`) | title, description, og:image, canonical; SSR + web | Extended: `og_type`, `og_url`, `noindex`, twitter card (API-7) |
| `backend_ssr::newcore::export_site` (`newcore.rs:291-310`) | crawl a navigator app and write `<path>/index.html` | Not used directly. The publisher renders the model's routes itself with `render_path_with` and copies its path→file mapping (`lib.rs:1044-1056`) |
| `design_generate` + `idealyst build --web --ssg` (`crates/tools/cli/src/cmd/build.rs:85-93,912-976`) | Rust codegen; SSG crawl | Kept as the eject path; codegen learns the site frame (WP-12), SDK dependencies and sample-data slots (API-10) |
| `vocabulary` (`service.rs:594-635`) and the stock vocabulary (`target/debug/preview/32.2.0/vocabulary.json`, built by `crates/design/preview/package.sh`) | kit components, tokens, icons | Extended: SDK components with `tier: "sdk"` (API-9) |

### 4.2 New and changed

- **API-1 `design_new` site forms**
  - Input:
    - `kind:"app", navigator:"site", routes:[...]` writes the app with a
      default `site` block. It also writes `design/site_header.component.json`
      and `design/site_footer.component.json` unless those exist, and sets
      `site.header` and `site.footer`.
    - `layout:"site"` for a screen writes the DB-2 scaffold.
    - New recipes:
      - `landing_site`: an app plus home, pricing and about pages, header,
        footer and 404.
      - `site_header` and `site_footer`.
      - `hero_section`, `feature_grid`, `pricing_section`,
        `testimonial_section`, `cta_band` and `faq_section`: screens on
        the `site` layout, for copying sections out of.
  - Output: the paths written and their node ids, as today.
  - Errors: as today's `design_new`.
  - Serves: UC-1, UC-2. Touches: DB-1, DB-2, DB-3.
- **API-2 `design_asset` (new MCP tool)**
  - Input:
    - `{op:"import", from: String, name?: String}`. `from` is an absolute
      local path, a project-relative path, or an `https://` URL.
    - `{op:"list"}`.
  - Output:
    - import: `{path:"/assets/<name>", width, height, bytes, format}`.
    - list: every file under `assets/` with the same fields, plus the
      model nodes that reference it.
  - Validation:
    - Formats: png, jpg/jpeg, webp, gif, svg, avif and ico, sniffed from
      the bytes and not the extension.
    - At most 20 MiB per file.
    - URL fetch: https only, 30 s timeout, redirects up to 5.
    - Names are lowercased; spaces and other characters become `-`.
  - Errors: not an image; too large; fetch failed; path escapes the
    project.
  - Side effects: writes `assets/<name>`. Never overwrites a different
    file (UC-4).
  - Serves: UC-4.
- **API-3 design-host op `export_site` and the stock site host binary**
  - Input, a JSON line:
    `{"op":"export_site","app":<App JSON>,"models":{path: Model JSON},"out":"<abs dir>","drafts":false}`.
  - Behaviour:
    1. For each route (skipping drafts unless `drafts`), render the
       assembly
       `SitePage(header = header model, body = route screen, footer = footer model)`
       with `render_path_with(route.path, …)`.
    2. The theme is installed from the model's `theme`. This uses the
       stock-theme lowering moved out of `preview/src/web.rs:61-148` into
       a shared function (WP-2).
    3. Page metadata is set from `site` + `route.meta`, with
       `title_template` applied.
    4. Write `render_document(page, None, extra_head, None)` to the path
       mapping of `lib.rs:1044-1056`.
    5. Then write `404.html`, `sitemap.xml`, `robots.txt`, `_redirects`
       and `redirects.json`, and copy every `/assets/...` path referenced
       by any written page or by `site`.
    6. Write to `<out>.tmp-<pid>` first, then rename (BR-7).
  - Output: `{"pages":[{"path","file","bytes","ms"}],"skipped_drafts":[...],"assets":[...],"total_bytes","ms","notes":[...]}`.
  - The stock site host is a binary, `design-site`. It is design-host's
    `serve` linked with the stock kit (`KIT_CRATES` plus idea-ui-site) and
    a theme install that reads the request's model theme, instead of a
    project `brand::install`. `preview/package.sh` builds it in release
    and installs it beside the design-mcp executable as
    `preview/<kit>/design-site`, next to the stock web assets.
  - Errors:
    - Any render panic: the node id via the existing culprit search
      (`render.rs:110-115`).
    - An unreadable model.
    - An I/O error, naming the path.
  - Serves: UC-5. Touches: DB-1..DB-3.
- **API-4 `design_preview` changes**
  - On a site app, it assembles SitePage, header and footer around the
    route, the same way API-3 does (BR-4).
  - New input `full_page: bool`, default false. When true, the PNG covers
    the whole document height (Chromium `captureBeyondViewport`). The
    height is capped at 12,000 px, and the outline says when the cap cut
    it.
  - Serves: UC-2, UC-3.
- **API-5 Live preview server routes**
  - `GET /assets/<path>`: serves the project's `assets/` read-only, with
    path-traversal refusal.
  - `GET /published/<path>`: serves the last `design_publish` output
    directory as static files, with `index.html` resolution and
    `404.html` for misses. This is a local check only. Its address is
    recorded in `.idealyst/design-preview.url` beside the preview address.
  - The renderer page's CSP (`crates/design/preview/stage.py:13`, and the
    live studio's equivalent) gains `img-src 'self' data: blob:`, plus
    `https:` if Q-8 allows remote images. It also gains `font-src 'self'`.
  - Studio, for a site app:
    - the route picker lists pages with a draft marker;
    - a "Published" entry opens `/published/` when an output exists.
    Layout is pending design (UI-1, UI-2).
  - Serves: UC-4, UC-6, UC-7.
- **API-6 Site and publish checks** (in `design_check` on a site app, and
  run by API-8 before writing)
  - Errors (block publish):
    - `site-slot`: slot values, `code` nodes, handler slots.
    - `site-server`: `call` actions and `resources`.
    - `site-script-only`: a component on a list of kit and SDK
      components whose behaviour needs a script, or that draws nothing
      under SSR.
      - Kit, phase 1: Modal, Popover, HoverCard, Tooltip, Menu, SubMenu,
        Select, Autocomplete, the date and time pickers, Tabs, Accordion,
        Collapsible, Sheet, Dialog, Toast*, Slider and Switch.
      - SDK: every SDK component WP-14 doesn't find drawing complete
        HTML over SSR.
    - `site-breakpoint-reader`: components that read the breakpoint in
      code: AppFrame, AppShell, Drawer, SplitView, Flow, PageHeader and
      Page. Use SitePage and SiteSection instead.
    - `site-handler`: any handler action other than `navigate`. A
      `navigate` is allowed only on Link and Button with `url`, so it
      becomes an href.
    - Broken internal links: a Link or Button `url` starting with `/` that
      is not a route path, a redirect `from` or an asset.
  - Warnings:
    - `site-meta`: a route without `meta.title`, or with neither its own
      nor the site's description.
    - Duplicate titles across routes.
    - `site-alt`: an Image without alt text.
    - `site-base-url`: no `base_url`, so no sitemap and no canonical
      links.
    - A draft route linked from a published page.
  - Serves: UC-3, UC-5, BR-6.
- **API-7 Framework head tags**
  - `PageMetadata` (`page_meta.rs:39-48`) gains optional `og_type`,
    `og_url`, `twitter_card` (`summary` or `summary_large_image`) and
    `noindex: bool`.
  - `render_document` writes `og:type`, `og:url`, `twitter:card`
    (mirroring og:title, og:description and og:image into twitter:*),
    and `<meta name="robots" content="noindex">`.
  - `render_document` gains a `lang` input. To avoid a breaking
    signature change, add `render_document_with(page, &DocumentOptions)`,
    where `DocumentOptions{bundle_module, extra_head, premint_css, lang}`.
    `render_document` keeps its signature and calls it with `lang: "en"`.
  - The web backend's `page_meta.rs` updates the same new tags on
    navigation.
  - Serves: UC-3. Semver: minor for runtime-shared and backend-ssr if
    PageMetadata is built with `..Default::default()` everywhere. WP-7
    verifies that, and if not, adds `#[non_exhaustive]` plus a
    constructor and flags the change for Nicho.
- **API-8 `design_publish` (new MCP tool) and `design-mcp publish` (CLI)**
  - Input:
    - `app: String`, the site app path.
    - `out: Option<String>`, a project-relative directory, default
      `dist/site`.
    - `drafts: bool`, default false.
  - Behaviour:
    1. Load the app and the models it references.
    2. Run API-6, and stop on errors.
    3. Start or reuse the `design-site` host and send `export_site`.
    4. Record the output dir for API-5.
    5. Answer with the report and the `/published/` URL.
  - CLI: `design-mcp publish --project DIR --app PATH [--out DIR] [--drafts]`
    prints the same report. It exits non-zero on check errors.
  - Errors: as UC-5.
  - Serves: UC-5, UC-6, UC-7.

- **API-9 SDK tier in the vocabulary, the stock preview and the stock
  site host**
  - `vocabulary` lists components from `SDK_CRATES` with `tier: "sdk"`.
    That covers props, regions, restyle slots and `sample` markers, from
    the same catalog the kit comes from (`crates/design/host/src/vocabulary.rs:44`
    assigns tiers).
  - The stock renderer (`crates/design/preview`) and `design-site` (WP-6)
    link every SDK in the set.
  - The renderer loads each SDK lazily, as a `#[component(lazy)]` /
    wasm-split chunk, so a design without charts never downloads charts.
  - Packaging builds the renderer in release.
  - Output: `vocabulary kind:"component"` entries for the SDKs, and stock
    previews that draw them.
  - Errors: as today for unknown components.
  - Serves: UC-9, BR-11.
- **API-10 `sdks` upkeep and codegen dependencies**
  - `design_edit`: after the ops apply, compute the SDKs used by the tree.
    Add any missing ones to `sdks` in the same write, and say so in the
    result (`Added "charts" to sdks`). Never remove entries automatically.
    An unused entry is a check warning (`unused-sdk`).
  - `design_generate`:
    - imports SDK components from their crates;
    - for each SDK in the union of the generated models' `sdks` that the
      project's `Cargo.toml` lacks, lists the exact dependency line to
      add, in the registry form the project already uses for idealyst
      crates;
    - with `write=true`, adds the lines under `[dependencies]`, and says
      it did.
    - turns each `sample` prop value into a slot
      `fn <node>_<prop>(state: &State) -> <type>`, whose stub returns the
      sample data, so the app starts out looking like the preview.
  - Serves: UC-9, BR-10.

## 5 Design

Filled by the design agent. These UCs need studio screens. Implementation
of WP-9's studio part does not start until this section is filled.

- **UI-1 Site in the studio**
  - Serves: UC-1, UC-2, UC-7.
  - Covers: the page list with drafts, and the header and footer shown
    around the page.
  - Pending design.
- **UI-2 Published entry**
  - Serves: UC-5, UC-6.
  - Covers: the last publish (time, pages, bytes) and its link.
  - States: never published; published; published but stale (models
    changed since).
  - Pending design.
- **UI-3 Page metadata and search preview**
  - Serves: UC-3.
  - Covers: a read-only panel with title, description, a Google-style
    snippet and an OG card.
  - Phase 2 candidate; pending design. No phase 1 work package.

## 6 Cross-cutting

- **Permissions:** none. design-mcp runs as the user on their own project.
- **Security and privacy:**
  - `design_asset` URL import is https-only, size- and time-capped, and
    content-sniffed, with no credentials sent.
  - The preview server stays on 127.0.0.1.
  - `/assets/` and `/published/` refuse `..` and symlinks that escape the
    project.
  - Published HTML escapes every model string. `render_document` already
    escapes metadata; WP-6 adds a test with `<script>` in a title and in
    body text.
  - No telemetry is added.
- **Performance:**
  - Targets, measured in WP-6 and reported, not gated in CI:
    - a 20-page fixture site publishes in under 5 s on the dev Mac with
      the release `design-site` host;
    - a page is under 150 KB of HTML+CSS before compression.
  - Each page inlines its own head CSS. A shared stylesheet is a phase 3
    optimisation (P3-4).
  - Per CLAUDE.md §6, measure with PhaseTimer only if the 5 s target is
    missed.
- **Offline and sync:** publish works offline. Asset URL import needs the
  network.
- **Logging:** the publish report is the log. There is no other output.
- **Rollout and flags:**
  - No flags. The new fields and tools ship with a design-mcp and kit
    release.
  - idea-ui-site joins `KIT_CRATES` (`crates/design/model/src/vocab.rs:110`)
    and the stock vocabulary.
  - The SDK set ships with the stock package at the same versions as the
    kit (BR-11). Adding an SDK to the set later is a minor release of
    design-model and the package.
  - Semver, following Nicho's levels: all additive, so minor bumps for
    design-model, design-host, design-mcp, idea-ui, runtime-shared and
    backend-ssr, plus a new idea-ui-site.
  - The idea-ui Link change (WP-4) changes behaviour for existing apps;
    see Q-9.
- **Existing data and users:**
  - Existing models load unchanged (BR-9).
  - App models with swap or stack navigators behave as today.
- **Must not block later work (CMS, bindings, drag and drop):**
  - Route paths stay static in phase 1. Keep the route struct open to a
    later `collection` field instead of overloading `path` syntax.
  - Publish takes all models as data in one request (API-3), so a later
    step can feed it generated pages.
  - Keep all edits as `design_edit` ops, so a canvas can send the same
    ops (`docs/proposals/design-mcp.md` §7).

## 7 Test plan

- **T-1** Site app round-trips and checks.
  - Proves: DB-1, DB-2, BR-9. Level: unit (`design-model`).
  - Passes when:
    - A site app with every field saves and loads byte-equal.
    - Each validation error in DB-1 fires on a crafted bad file.
    - Every existing fixture app and screen still loads and checks
      unchanged.
- **T-2** Publish writes the site.
  - Proves: UC-5, BR-2, BR-5. Level: integration (`design-host`, using
    the fixture site).
  - Passes when:
    - `out/index.html`, `out/pricing/index.html`, `out/404.html`,
      `sitemap.xml` (listing exactly the non-draft, sitemap-true routes
      under `base_url`), `robots.txt`, `_redirects` and `redirects.json`
      exist.
    - The draft route's file is absent.
    - No file contains the project's absolute path or `127.0.0.1`.
- **T-3** Pages are crawlable.
  - Proves: BR-1. Level: integration.
  - Passes when every published page:
    - contains each Typography content string of its route, header and
      footer;
    - links each nav link as `<a href="/path">`;
    - contains no `<script`.
- **T-4** Head tags.
  - Proves: UC-3, API-7. Level: unit (`backend-ssr`) + integration.
  - Passes when the pricing page has:
    - `<html lang="en">`;
    - `<title>Pricing · Acme</title>`;
    - meta description, og:title, og:description, og:image (absolute,
      from base_url), og:url, canonical and twitter:card.
  - A `robots.index:false` site has `noindex` on every page and
    `Disallow: /`.
- **T-5** Responsive in CSS.
  - Proves: BR-3, UC-2. Level: integration (Chromium, the same browser
    `design_preview` uses).
  - Passes when, for the published landing page loaded from disk:
    - At 390 wide, the feature Grid's cards share one x position (one
      column) and no text node is narrower than 120 px.
    - At 1280, three cards sit in one row inside the content width, and
      the band background spans 1280.
- **T-6** Links and link buttons.
  - Proves: UC-2, API-6. Level: unit (`idea-ui`) + SSR snapshot.
  - Passes when:
    - `Link(url="/pricing")` renders `<a href="/pricing">` without
      `target`.
    - `Link(url="https://x.y")` keeps `target=_blank rel=noopener`.
    - `Button(url="/signup")` renders an `<a href="/signup">` with the
      button's classes.
- **T-7** Publish checks.
  - Proves: API-6, BR-6. Level: unit (`design-model` / rules).
  - Passes when each listed error fires on a crafted model, and
    `design_publish` on it writes nothing and returns the errors.
- **T-8** Stock icon choices.
  - Proves: the icon bug in section 8 notes (WP-3). Level: unit
    (fixture). Named `regression_stock_icon_choices_empty`.
  - Passes when:
    - the stock vocabulary's `idea_ui::Icon.data` lists the Lucide icon
      choices;
    - a model with `{"icon":"icons-lucide::zap"}` on `Icon.data` and
      `Button.leading_icon` checks clean.
- **T-9** Preview draws project images.
  - Proves: UC-4, API-5. Level: integration (`design-mcp`, Chromium).
  - Passes when a screen with `Image.src="/assets/pixel.png"` previews
    with the image's natural size reported by `on_load` (or a non-zero
    rendered box), instead of the broken-image alt.
- **T-10** Preview equals publish.
  - Proves: BR-4. Level: integration.
  - Passes when, for the fixture landing page:
    - the visible-text outline from `design_preview` (site assembly)
      equals the text of the published `index.html` in order;
    - one themed token colour (`intent.primary.solid_bg` overridden in
      the model) appears in both.
- **T-11** Full-page preview.
  - Proves: API-4. Level: integration.
  - Passes when `full_page:true` on the landing page returns a PNG taller
    than 900 px whose bottom rows contain footer text, per the outline.
- **T-12** `design_publish` over MCP.
  - Proves: UC-5, UC-6. Level: integration (`design-mcp`, stdio, ignored
    test like the existing packaged-app tests).
  - Passes when publish returns a report, and `GET /published/pricing/`
    on the preview server returns the page.
- **T-13** Publish speed.
  - Proves: the section 6 performance target. Level: measured, ignored
    test.
  - Passes when the 20-page fixture publishes in under 5 s. Its timing is
    printed and recorded in the WP report.
- **T-14** Asset import.
  - Proves: UC-4, API-2. Level: unit + integration.
  - Passes when:
    - local import copies the file and reports its size;
    - a second import of the same bytes returns the same path;
    - different bytes under the same name get a suffix;
    - a text file is refused;
    - a `file://` or `http://` URL is refused.
- **T-15** Escaping.
  - Proves: section 6 security. Level: unit.
  - Passes when a route title and a body text of
    `</title><script>alert(1)</script>` publish escaped.

- **T-16** `sdks` upkeep.
  - Proves: BR-10, API-10. Level: unit (`design-model`) + integration
    (`design-mcp`).
  - Passes when:
    - inserting a chart node adds `"charts"` to `sdks` in the same write;
    - a hand-written file with a chart and an empty `sdks` fails the
      check;
    - an unknown SDK name fails the check;
    - an unused entry warns;
    - an existing fixture model saves byte-identical.
- **T-17** SDK components draw in the stock preview.
  - Proves: UC-9, API-9, BR-11. Level: integration (Chromium).
  - Passes when, for each SDK in the final set, a fixture screen with one
    of its components and sample data previews with no "unavailable" or
    placeholder note, and with a non-empty rendered box.
- **T-18** Preview first draw and size.
  - Proves: API-9. Level: measured, ignored test.
  - Passes when, with the release renderer, a kit-only screen's first
    draw in the live preview is under 5 s on the dev Mac (about 20 s
    today, per the manager). It records the base wasm size and each SDK
    chunk's brotli size in the WP report.
- **T-19** Codegen for SDK components.
  - Proves: API-10. Level: integration (scratch crate under `/tmp`).
  - Passes when generating the T-17 chart screen:
    - names or adds the `charts` dependency;
    - emits the sample slot returning the sample data;
    - compiles with `check=true`.

Unit-test suggestions:
- Path → file mapping for `/`, `/a`, `/a/b`, and trailing slashes.
- `title_template` with and without `{page}`, and `title_exact`.
- Sitemap XML escaping of `&` in paths. Redirect file formats for 301 and
  302.
- Grid compact-columns stylesheet overlay at each breakpoint edge (639,
  640, 1023, 1024).

## 8 Work breakdown

### 8.1 Gap analysis

Size: **S** ≤ 1 day, **M** 2–4 days, **L** 1–2 weeks, **XL** more, for
one implementer.

| Area | Exists (refs) | Missing | Size | Phase |
|---|---|---|---|---|
| Page metadata / SEO | `set_page_metadata` title, description, og:image, canonical (`crates/runtime/shared/src/page_meta.rs:39-48`); SSR writes them (`crates/backend/ssr/src/lib.rs:956-973`); web updates them on navigation | No metadata in the design model (`crates/design/model/src/app.rs:37-42`). No og:type, og:url, twitter, robots meta or `lang` (`<html lang="en">` hard-coded, `lib.rs:889`) | M | 1 |
| Sitemap, robots, 404, redirects | robots.txt copied if present in project root (`crates/tools/build/web/src/lib.rs:1815-1821`) | No sitemap, no 404 (unknown paths fall back to the initial screen, `crates/runtime/vocabulary/src/handlers/navigator.rs:1483-1486`), no redirects | S | 1 |
| Favicon | manifest icon block → head links (`crates/tools/build/ssr/src/lib.rs:163-174`) | Nothing in the model | S | 1 |
| Shared header/footer, layouts | Only AppFrame sidebar and tabs (`crates/design/codegen/src/frame.rs:5-56`); every screen has its own Page + PageHeader (`crates/design/model/src/scaffold.rs:90-96`) | Site chrome around every page; nested per-section layouts (later) | M | 1 |
| Site navigation | App navigators `swap`/`stack` draw app chrome (verified: desktop sidebar with letter monograms, phone tabs) | A website top bar. A hamburger menu needs a script (phase 2) | M (bar) / M (menu) | 1 / 2 |
| Section vocabulary | Atoms: Typography (display 40px, `crates/ui/idea-ui/src/components/typography.rs:56`), Card, Grid, Stack, Surface, Button, Avatar, Accordion, Tabs, Tag | No Hero, section band, site header, footer, CTA band, logo cloud, testimonial, pricing, stat. `websites/site/src/shell.rs:22,150` and `websites/website/src/pages/home.rs:42` hand-roll them | L | 1 (core) / 2 (rest) |
| Width / content cap | `Page` has no width prop (`crates/ui/idea-ui-layout/src/page/page.rs:60-91`); verified: content runs 32→1248 at 1280; `bleed` is page-wide only | A section band with a full-width background and a capped inner column | S | 1 |
| Responsive per breakpoint | Stylesheet `breakpoint` blocks → `@media` (SSR head CSS, `lib.rs:473-487`); container queries (`crates/runtime/shared/src/container_query.rs`) | `Grid.columns` is one number (verified: three columns crush text on a phone). No per-breakpoint model values, no hide/show (`DisplayKind` is Flex/Grid only, `style.rs:580-588`), no `order` | S (Grid) / L (model values + hide/show) | 1 / 2 |
| Links and CTAs | `Link(url)` always `target=_blank` (`crates/ui/idea-ui/src/components/link.rs:11-13`); `link(route)` primitive | Same-tab internal links; Button as a link (a pressable with no href does nothing without script); in-page `#anchors` | S / M (anchors) | 1 / 2 |
| Icons in the stock tier | Lucide icons are in the stock vocabulary (`vocabulary kind:icon`) | **Bug:** `Icon.data` and `Button.leading_icon` have no choices in the stock vocabulary, so `{"icon":…}` fails with "this prop does not take icons" (`crates/design/model/src/lower.rs:47-52`) | S | 1 |
| Images in preview | `Image(src, alt, width, height, rounded)` | Stock preview CSP is `img-src data: blob:` (`crates/design/preview/stage.py:13`), so neither project files nor URLs draw (verified). The stock walker swaps the `image` primitive for "Image unavailable" (`crates/design/model/src/stock.rs:302-308`). No `fit` or `aspect` props | S | 1 |
| Asset storage | Staging copies `assets/`, `public/`, `images/` … (`crates/tools/build/web/src/lib.rs:2563`); `asset!` macro (`docs/image-src.md`) | No import or upload tool, no asset listing, no reference tracking | S | 1 |
| Image optimisation | none | No resizing, webp/avif, srcset/sizes, `loading=lazy`, width/height attributes (SSR writes only src/alt, `crates/backend/ssr/src/newcore.rs:660-672`) | L (framework: all backends) | 3 |
| Brand colours | Model `theme{base,tokens}` (`crates/design/model/src/stock.rs:14-34`), drawn by the stock preview (`crates/design/preview/src/web.rs:61-148`) | Under `--project-host` the model theme is ignored, only `brand.rs` (`crates/design/host/src/render.rs:147-150`); codegen emits no theme | S (publish path) | 1 |
| Fonts | Compile-time `typeface!` (`crates/runtime/shared/src/assets.rs:261-284`); SSR @font-face + preload (`lib.rs:894-914`) | No runtime-registered fonts, no font tokens in the model, one family per theme (no heading font, `crates/ui/idea-theme/src/theme.rs:453`), no remote fonts | M–L | 2 |
| Brand switch | none | Several brands per project, switch in studio (artifact "Later 12") | M | 2 |
| Rich text / prose | SDK `markdown` (`crates/sdk/client/markdown/src/lib.rs`); site-local `Prose` (`websites/website/src/components/prose.rs`) | No kit-tier prose or markdown; Typography text is plain (`crates/design/model/src/value.rs:18-19`); no inline links | M | 2 |
| Embeds | SDK Video, WebView (iframe), MapView (`crates/sdk/client/{video,webview,maps}`) | Not in the kit tier, so the model can't place them. Video and maps arrive with the SDK set (phase 1); YouTube/Vimeo and the iframe allowlist stay phase 2 | M | 1 (SDK) / 2 |
| SDK components in models (#3833) | Stock tier is `idea_ui`, `idea_ui_layout`, `idea_ui_nav` only (`crates/design/model/src/vocab.rs:110`); everything else is project or code tier (`vocab.rs:88-97`) | No SDK tier, no `sdks` field, no codegen dependencies. Of Nicho's 13 SDKs, charts, table, markdown, codeblock, svg, qr, menu, maps and video define `#[component]`s; datetime, toolbar, rich-text and pdf define none, so they need component surfaces before a model can place them. Chart and table data need sample values and a codegen slot | S (field) + L (surfaces, preview) + S (samples) | 1 |
| Preview bundle size and first draw | Stock renderer packaged from `target/debug` (`crates/design/preview/package.sh:8`); installed wasm is 21 MB (`~/.cargo/bin/preview/32.2.0/pkg`); first draw is about 20 s (manager) | Release packaging; per-SDK lazy chunks so the SDK set doesn't add to every first draw | M | 1 |
| Forms | Kit Field/Textarea/Select/Checkbox; SDK `Form` (`crates/sdk/client/form`); server fns as JSON RPC (`docs/server-functions.md`) | No SSR `<form>` lowering, no endpoint, no static submit, no spam guard | M | 2 |
| Galleries, logo clouds, carousels | Grid + Image | Lightbox, carousel | M | 4 |
| Publishing | Model→HTML through SSR already exists in design-host (`crates/design/host/src/render.rs:119-145`); `idealyst build --ssg` / `--ssg-static` (`crates/tools/cli/src/cmd/build.rs:85-93,945`) | No publish command, no stock (no-Rust) renderer, no site files; codegen emits no theme and no site frame | L | 1 |
| Output size | `--ssg-static` pages have no script; release web bundles ~0.8–1.9 MB brotli (`CHANGELOG.md:2075-2081,2703`); stock previewer wasm is 21 MB debug (`~/.cargo/bin/preview/32.2.0/pkg`) | Size budget; shared CSS; hydration size if phase 2 uses the stock player | M | 3 |
| Deploy | Reference S3 script for the SPA (`websites/website/scripts/export-static.sh`) | One-command deploy to a host | M per host | 3 |
| Drafts, history, rollback | none (`docs/proposals/design-mcp.md:1001-1004` lists undo as unbuilt) | Draft flag (phase 1); releases, rollback; per-edit history is artifact-tool phase 2 item 7 | S / M | 1 / 3 |
| Many pages, copy editing | Sidebar lists every file; route picker | Site page list; site-wide text export/import and find/replace; link checker | M | 4 |
| Shared sections (componentification) | `kind:"component"` models with no params (`crates/design/codegen/src/lib.rs:685-691`); project tier placeholders | See section 2.3 | L | after Nicho's discussion |
| Full-page previews for agents | `design_preview` fixed at 900 px tall (`crates/design/mcp/src/browser.rs:233`, `crates/design/mcp/src/service.rs:938-953`) | `full_page` option | S | 1 |

### 8.2 Phases

**Phase 1: publish a static site from the stock kit, and put the SDK set
in the preview.**
- **Track A (WP-1 to WP-12)** puts a multi-page marketing site with
  header, footer, hero, features, pricing, testimonial and CTA online, as
  static HTML with brand colours and project images.
- **Track B (WP-13 to WP-17, #3833)** adds the `sdks` field and the
  fixed SDK set to the vocabulary, the preview and the stock site host,
  with sample data and release packaging.
- The tracks share files at three points, and the WP dependencies order
  them: `model.rs`, `vocab.rs` and `preview/package.sh`.
- Work packages are in 8.3.

**Phase 2: interactivity, brand and content richness.**
- **P2-1** Script on published pages (Q-2): the hamburger menu,
  Accordion/FAQ, Tabs, Modal. With the recommended option, a "site
  player" wasm adopts the static HTML. It is design-live's walker in live
  mode with the stock kit, built in release with splitting, loaded
  deferred, and only on pages whose models use a script-only component.
- **P2-2** Forms MVP (Q-6):
  - a `SiteForm` that lowers to a real `<form method="post" action>` with
    named fields in SSR;
  - a honeypot field;
  - an endpoint from `site.forms.endpoint`;
  - a thank-you route.
  It works without script. With P2-1 it submits in place.
- **P2-3** Fonts (Q-7):
  - `theme.fonts{body, heading, mono}`, each `{family, faces:[{src:"/assets/fonts/x.woff2", weight, style}]}`;
  - a runtime `Typeface` source in runtime-shared, so the stock host and
    player can register faces from data;
  - an idea-theme heading-font token;
  - SSR @font-face and preload of the used faces.
- **P2-4** Per-breakpoint values in the model:
  - `{"responsive":{"base":v,"compact":v}}` on props whose components
    declare CSS-lowerable responsive props;
  - `hidden_below` / `hidden_from` on site nodes, backed by a new
    `DisplayKind::None` across backends (§7: every backend);
  - reorder via a CSS `order` style.
- **P2-5** Long-form prose on sites, built on the markdown SDK component
  from the SDK set:
  - site-styled headings, lists, links and blockquote through the
    theme;
  - semantic HTML in SSR;
  - inline-code chips as in `websites/website/src/components/prose.rs`.
- **P2-6** Embeds on sites, built on the SDK set's video and maps: Video
  with YouTube/Vimeo URLs (privacy-enhanced iframe), and a generic Embed
  with an iframe allowlist.
- **P2-7** More sections: LogoCloud, Testimonial, PricingCard, StatCell,
  FAQ (on Accordion), CTA band variants, Gallery (grid; lightbox needs
  P2-1).
- **P2-8** Brand switch: `design/brands/*.theme.json`, site
  `theme_ref`, and a studio switch (artifact "Later 12").
- **P2-9** In-page anchors: `id` anchors on SiteSection and `#id` links.

**Phase 3: publishing operations.**
- **P3-1** Deploy adapters (Q-5): `design_deploy` /
  `design-mcp deploy --to <target>`. Credentials come from the
  environment or the host's own CLI login, never the model.
- **P3-2** Releases, drafts vs published, rollback:
  - Each publish is a release: a manifest of model hashes plus the output
    folder, under `.idealyst/site-releases/<n>/`.
  - `design_publish` diffs pages against the last release.
  - `rollback` redeploys an earlier release.
  - The release store shares its snapshot format with artifact-tool
    history (overlap, section 9).
- **P3-3** Image optimisation:
  - publish writes width variants (640/1024/1600/2400) in webp (and avif
    when cheap) plus the original;
  - the framework image primitive gains `srcset`/`sizes`, intrinsic
    `width`/`height` and a `loading` hint;
  - SSR and web write them; native picks the best variant (§7: one
    behaviour per backend).
- **P3-4** Size and speed:
  - extract the shared head CSS to one hashed stylesheet;
  - a size report per page in the publish result;
  - a budget warning.
- **P3-5** Stale-publish detection in the studio (UI-2 stale state).

**Phase 4: editing at scale.**
- **P4-1** Site page list and page operations: add, duplicate, rename
  path with an automatic redirect.
- **P4-2** Copy tools: `design_copy` exports every text prop across a
  site as a table, and applies a batch of text edits, plus find/replace.
- **P4-3** Link checker and an accessibility pass over the published
  output.
- **P4-4** Shared sections, once section 2.3 is decided.

### 8.3 Phase 1 work packages

WPs that can run at the same time own disjoint files. Order:
- WP-1, WP-2, WP-3, WP-4 and WP-7 can start together.
- WP-5 needs WP-4.
- WP-6 needs WP-1, WP-2, WP-5 and WP-7.
- WP-8, WP-9 and WP-10 need WP-6 (WP-9 needs WP-1 only for its preview
  part).
- WP-11 needs WP-5 and WP-8.
- WP-12 is last.

Every WP updates the docs that describe what it changes (CLAUDE.md §2).
That means `crates/design/README.md` and the design_guide skills, unless
the WP says otherwise. Every WP checks its own crates with
`cargo test -p <crates>`, following the shared-tree build rules.

- **WP-1 Site model format and checks**
  - Implements: DB-1, DB-2, DB-3, the model half of API-6 (all its checks
    except broken-link resolution against assets), BR-5, BR-6 (the
    checks), BR-9, and the model side of UC-1, UC-3 and UC-7.
  - Owns:
    - `crates/design/model/src/app.rs`, `scaffold.rs`, `model.rs`
      (`layout` field), `check.rs` (site checks);
    - new `crates/design/model/src/site.rs` (`Site`, `RouteMeta`,
      `Redirect`, `Robots`, `resolve` for header/footer/not_found
      references);
    - `crates/design/rules/src/lib.rs` (skip header-per-screen and
      one-scroller on `layout:"site"`);
    - fixture models under `crates/design/fixture/design/site/` (new).
  - Depends on: none.
  - Done when: T-1 passes, and T-7's check half passes (WP-8 adds the
    publish half). Existing `design-model`, `design-rules` and
    `design-fixture` tests pass.
  - Notes:
    - Keep `deny_unknown_fields`.
    - `navigator:"site"` without `site` is an error, and `site` with
      swap or stack is an error.
    - The script-only and breakpoint-reader component lists are constants
      in `site.rs`, each entry with a one-line reason, so WP-5 can delete
      entries as components become site-safe.
    - Component paths in the checks are model paths (`idea_ui::Modal`).
- **WP-2 Stock theme lowering shared between wasm and native**
  - Implements: the theme part of API-3 and BR-4.
  - Owns:
    - `crates/design/preview/src/web.rs` (call the shared function);
    - the new function's home: `crates/design/live/src/theme.rs` (new),
      exported from design-live.
  - Depends on: none.
  - Done when:
    - a native unit test installs a model theme (dark base plus a colour
      and a px token) and reads both tokens back through idea-theme;
    - the stock preview behaves as before (existing preview tests).
  - Notes:
    - Move the body of `preview/src/web.rs:61-148` (base → `light_theme`
      / `dark_theme`, tokens → `TokenEntry`/`TokenValue`). Keep it free
      of wasm imports.
    - The host's `ThemeChoice::App` path keeps calling `brand::install`
      for project hosts; only the stock site host uses the new function.
- **WP-3 Stock icon choices bug**
  - Implements: T-8.
  - Owns: whatever builds the stock vocabulary's icon choices. Start at
    `crates/design/host/src/vocabulary.rs` and the preview packaging's
    vocabulary step (`crates/design/preview/package.sh`). Plus
    `crates/design/model/src/lower.rs` only if the fault is there.
  - Depends on: none.
  - Done when: `regression_stock_icon_choices_empty` fails before the fix
    and passes after (§8). Existing design tests pass.
  - Notes:
    - Reproduced 2026-12-21: inserting
      `{"c":"idea_ui::Icon","props":{"data":{"icon":"icons-lucide::zap"}}}`
      gives "`data` (a choice of ): this prop does not take icons".
      `vocabulary kind:"icon"` lists `icons-lucide::zap`, so the icon set
      is registered but the prop's choice list is empty.
    - Find out whether the stock vocabulary is generated without the
      icon pack's preview choices registered.
- **WP-4 idea-ui additions for sites**
  - Implements: the idea-ui parts of UC-2 and T-6. Grid compact columns,
    Button `url`, Link same-tab rule (pending Q-9), Image `fit` and
    `aspect`.
  - Owns:
    - `crates/ui/idea-ui/src/components/{grid,button,link,image}.rs`;
    - their docs and tests;
    - the idea-ui docs pages for them (`websites/idea-ui-docs`).
  - Depends on: Q-9 answered, for the Link part only.
  - Done when: T-6 passes, plus a Grid stylesheet test at 639/640 and
    1023/1024. idea-ui tests and lint pass. The components meet
    idea-components §§9.1–9.7.
  - Notes:
    - `Grid` gains `columns_compact: Option<u32>` (below `Sm`) and
      `columns_medium: Option<u32>` (`Sm` up to `Lg`). They are lowered
      as `breakpoint` blocks in Grid's stylesheet, overriding
      `grid_template_columns`. Never read `current_breakpoint()` (BR-3).
    - `Button` gains `url: Option<String>`. When set, Button builds the
      framework `link` primitive for paths starting with `/` or `#`, and
      `external_link` for absolute URLs. It is styled identically, and
      `on_click` is ignored.
    - `Link` with a url starting with `/` or `#` uses the `link`
      primitive (same tab).
    - `Image` gains `fit` (`cover|contain|fill`) and `aspect`
      (`Option<f32>`), lowered to the existing `object_fit` and
      `aspect_ratio` style rules (`crates/runtime/shared/src/style.rs:1117,1632`).
    - Add `previews` entries so the vocabulary lists the new props.
- **WP-5 idea-ui-site kit crate**
  - Implements: the vocabulary half of UC-2, BR-3, BR-8.
  - Owns:
    - new `crates/ui/idea-ui-site/` (components, stylesheets, previews,
      README, tests);
    - `crates/design/model/src/vocab.rs` (add `idea_ui_site` to
      `KIT_CRATES`);
    - workspace `Cargo.toml` member line.
  - Depends on: WP-4.
  - Done when:
    - each component has an SSR snapshot test at 390 and 1280 showing
      CSS-only width behaviour;
    - lint passes;
    - the components meet §§9.1–9.7;
    - the stock vocabulary lists them.
  - Notes, component by component:
    - `SitePage`: regions `header`, `body`, `footer`. It is the one
      scroller, applies safe areas, and has `sticky_header: bool`.
    - `SiteSection`:
      - props `background` (`background|surface|surface_alt|primary_soft|primary_solid`),
        `padding` (`md|lg|xl|xxl` vertical), `width`
        (`narrow|regular|wide|full`, default from the theme) and
        `align`;
      - the band spans full width, and children sit in a centred column
        capped by a new `site.content_width.*` token group;
      - a `primary_solid` background flips text to `text_inverse`
        through the theme, not per child.
    - `SiteHeader`:
      - props `brand` (text) and `brand_logo` (src, optional);
      - region `links` (Links), region `actions` (Buttons);
      - from `Md` up, one row. Below `Md`, the brand row and then the
        links wrapping in a second row. Static, no menu (Q-2 decides the
        menu).
      - `nav_label` text (a11y), with no default English beyond what the
        model sets.
    - `SiteFooter`: region `columns` (Stacks of Links with a heading),
      `fine_print` text, region `bottom`. Columns stack below `Sm`.
    - `Hero`:
      - props `eyebrow`, `title`, `subtitle`, `layout` (`centered|split`),
        `title_size` (`display|display_lg`);
      - regions `actions` and `media`;
      - `split` puts media beside the text from `Lg` and under it below;
      - `display_lg` needs a new `typography.display_lg_size` token (56)
        in idea-theme. That is the one idea-theme edit; add it in this
        WP.
    - Copy shapes from `websites/site/src/shell.rs` (TopBar, Footer)
      where useful. That site stays as it is.
- **WP-6 Stock site host and `export_site`**
  - Implements: API-3, API-7's use (not its framework change), BR-1,
    BR-2, BR-7, and the rendering side of UC-3 and UC-5.
  - Owns:
    - `crates/design/host/src/{protocol.rs,render.rs}`;
    - new `crates/design/host/src/site.rs` (assembly, metadata, file
      writing, sitemap/robots/redirects/404, asset copy);
    - new `crates/design/site-host/` (the `design-site` binary crate);
    - `crates/design/preview/package.sh` (build and install it);
    - the fixture site's integration tests in
      `crates/design/fixture/tests/site.rs` (new).
  - Depends on: WP-1, WP-2, WP-5, WP-7.
  - Done when: T-2, T-3, T-4 (integration half), T-5, T-13 and T-15
    pass. Existing host tests pass.
  - Notes:
    - Render each route with `backend_ssr::newcore::render_path_with`,
      inside a thread with a 32 MiB stack, exactly as `render.rs:126-179`
      does.
    - Wrap with `Walker::still` for each of header, body and footer.
      SitePage takes them as regions.
    - Call `set_page_metadata` before returning the element. Outside a
      navigator it anchors to the scope (`page_meta.rs` module docs).
    - Absolute og:image and canonical come from `base_url + path`.
    - `_redirects` lines are `from to status` (Netlify/Cloudflare
      format). `redirects.json` is `[{from,to,status}]`, for hosts
      configured by the deploy step later.
    - Redirect stubs: also write `<from>/index.html` with
      `<meta http-equiv="refresh" content="0; url=to">` and a canonical
      to `to`, so a host that ignores `_redirects` still redirects.
    - No `bundle_module`: pages have no script in phase 1.
    - Measure and report T-13 in the WP report.
- **WP-7 Framework head tags and document options**
  - Implements: API-7.
  - Owns:
    - `crates/runtime/shared/src/page_meta.rs`;
    - `crates/backend/ssr/src/lib.rs` (`render_document_with`,
      `DocumentOptions`, new tags);
    - `crates/backend/web/src/page_meta.rs`;
    - `docs/ssr.md` (head section).
  - Depends on: none.
  - Done when:
    - T-4's unit half passes (`backend-ssr`);
    - a web-backend unit test sets and clears each new tag on navigation;
    - existing SSR and web tests pass;
    - `cargo check` passes for every crate constructing `PageMetadata`.
  - Notes:
    - First grep every `PageMetadata {` literal in the workspace. If any
      lacks `..Default::default()`, stop and report; don't add
      `#[non_exhaustive]` unasked.
    - Escape every value as the existing tags do.
- **WP-8 design-mcp tools: `design_publish`, `design_asset`, site `design_new`**
  - Implements: API-1, API-2, API-8, the tool half of API-6 (running
    checks before publish), BR-6, UC-1, UC-4, UC-5 and UC-7.
  - Owns:
    - `crates/design/mcp/src/service.rs` (tool definitions and handlers);
    - new `crates/design/mcp/src/publish.rs` and
      `crates/design/mcp/src/assets.rs`;
    - `crates/design/mcp/src/main.rs` (the `publish` subcommand);
    - recipe twins under the design-server content
      (`crates/mcp/design-server/content/recipes/`) for the site recipes,
      plus their checked model twins.
  - Depends on: WP-6.
  - Done when: T-12 and T-14 pass. The fixture `recipes` test covers the
    new recipes. Existing design-mcp tests pass.
  - Notes:
    - Locate `design-site` the way the preview assets are located (beside
      the executable under `preview/<kit>/`).
    - Keep one long-lived child process per project, like the project
      host.
    - Write the server instructions' sentence for publishing in the same
      plain style as today's.
- **WP-9 Live preview and design_preview for sites**
  - Implements: API-4, API-5, BR-4 in the preview, UC-4 (preview),
    UC-6, UI-1 and UI-2.
  - Owns:
    - `crates/design/mcp/src/live.rs`, `crates/design/mcp/src/browser.rs`;
    - the stock renderer's app assembly in `crates/design/preview/src/web.rs`
      (site frame), and `crates/design/preview/stage.py` (CSP);
    - the stock walker's image handling in `crates/design/model/src/stock.rs:302-308`;
    - `crates/design/studio/` for UI-1 and UI-2 once section 5 is filled.
  - Depends on: WP-1. The site frame needs WP-5's SitePage. T-10 needs
    WP-6's output. `/published/` needs WP-8's output record.
  - Done when: T-9, T-10 and T-11 pass. Studio behaviour matches UI-1
    and UI-2. Existing live and studio tests pass.
  - Notes:
    - The artifact-tool phase 2 worker may be editing `studio/` and
      `live.rs` at the same time. Check `git log` on those paths before
      starting, and coordinate through the manager.
    - Remote images depend on Q-8.
- **WP-10 Site guide and docs**
  - Implements: §2 for the whole phase.
  - Owns:
    - a new design_guide skill `site`, in model terms with this MCP's
      tool names (answers ROUGH-EDGES 1 and 3 for sites);
    - `crates/design/README.md` sections "Sites" and "Publishing";
    - `crates/ui/idea-ui-layout/RULES.md` + `crates/design/mcp/RULES.md`
      (a site rule entry, kept identical per the fixture `guide` test);
    - CHANGELOG entries.
  - Depends on: WP-6, WP-8.
  - Done when: the fixture `guide` test passes, and the skill's example
    ops apply cleanly to the fixture site.
- **WP-11 Section recipes visual check**
  - Implements: UC-2 acceptance.
  - Owns: the site recipe models only (fixes found while checking).
  - Depends on: WP-5, WP-8.
  - Done when:
    - each section recipe previews at 390 and 1280 with no text narrower
      than 120 px;
    - the band backgrounds span the width;
    - `design_check` is clean apart from documented warnings.
    Attach the PNGs to the WP report.
- **WP-12 Eject path: codegen for site apps**
  - Implements: UC-8.
  - Owns: `crates/design/codegen/src/{app.rs,frame.rs}` (site frame:
    SitePage with header and footer, a swap navigator with no chrome,
    `set_page_metadata` per route), and the theme emission described in
    the notes.
  - Depends on: WP-1, WP-5.
  - Done when:
    - generating the fixture site into a scratch crate under `/tmp`
      compiles (`check=true`);
    - an SSG export of it contains every route with header and footer
      text.
  - Notes:
    - Emit `src/design/brand.rs` from the model theme only when the
      project has no `src/brand.rs`. Never overwrite it.
    - Shared-tree build rules apply. Probe builds go under `/tmp` and are
      deleted afterwards.

- **WP-13 `sdks` field, check and auto-add**
  - Implements: DB-5 (field, `SDK_CRATES`, `Tier::Sdk`), BR-10, the
    `design_edit` half of API-10, and the model side of UC-9.
  - Owns:
    - `crates/design/model/src/{model.rs,vocab.rs,check.rs,ops.rs}`;
    - `crates/design/mcp/src/service.rs`, only the edit result line.
  - Depends on: WP-1, which owns the same model files first. WP-5 also
    edits `vocab.rs` (`KIT_CRATES`): land WP-5's one-line change first,
    or do both in whichever WP lands second.
  - Done when: T-16 passes. Existing design-model and design-mcp tests
    pass.
  - Notes:
    - The SDK of a component path is the crate before `::`, with `_`
      mapped back to `-` (`rich_text::…` → `rich-text`).
    - `save` omits an empty `sdks`.
    - Manager's sizing: about 1 day. Agreed.
- **WP-14 SDK component audit and surfaces**
  - Implements: the vocabulary half of API-9, and DB-5's set
    confirmation.
  - Owns:
    - the component files of the SDKs in the set under
      `crates/sdk/client/<sdk>/src/`, only to add or adjust
      `#[component]` surfaces and their preview entries;
    - a new audit table in `crates/design/README.md`, "SDK set".
  - Depends on: none for the audit. Q-12 blocks dropping or adding
    members.
  - Done when:
    - every SDK in the set has at least one `#[component]` whose props are
      all model-expressible (text, number, bool, choice, list, record,
      handler, slot);
    - each data prop is marked `sample` in its preview entry;
    - the audit table records, per SDK: its components, which props are
      sample data, whether it draws complete HTML over SSR (rendered
      through `backend_ssr` in a unit test), and its brotli wasm size;
    - each SDK's own tests pass.
  - Notes:
    - charts, table, markdown, codeblock, svg, qr, menu, maps and video
      already define `#[component]`s. Check their prop types against the
      model value set; a prop typed as a Rust closure or a custom
      non-record type needs a model-shaped alternative or a slot.
    - datetime, toolbar, rich-text and pdf define no `#[component]`.
      Write a thin component over the SDK's existing builder or API.
      Ask the manager before designing a new API surface; if one is
      needed, the spec gets a D item first.
    - menu and datetime overlap idea-ui's Menu and date pickers. Record
      the overlap in the audit; Q-12 decides whether they stay in the
      set.
    - Follow idea-components §§9.1–9.7 for every component touched.
      Text must be replaceable (§9).
    - If this WP proves too large for one session, the manager splits it
      per SDK (WP-14a…) with the audit table as the shared output.
- **WP-15 Stock preview and site host link the SDK set**
  - Implements: the preview and host half of API-9, BR-11, and the
    preview side of UC-9.
  - Owns:
    - `crates/design/preview/Cargo.toml` and the registration file in
      `crates/design/preview/src/` (not `web.rs`'s assembly, which WP-9
      owns);
    - `crates/design/site-host/Cargo.toml` (after WP-6 creates it);
    - the stock vocabulary step of `crates/design/preview/package.sh`.
  - Depends on: WP-13, WP-14 and WP-6 (they share `package.sh` and the
    site host).
  - Done when: T-17 passes. The stock vocabulary lists the SDK
    components with `tier: "sdk"`. The fixture `recipes` and preview
    tests still pass.
  - Notes:
    - Link every SDK in one place, mirroring the host's
      `use idea_ui as _;` pattern (`crates/design/mcp/src/project.rs`
      `host_main`). A crate nothing references drops its registrations.
    - SDKs that don't render fully under SSR go on WP-1's script-only
      constant, citing the audit row.
- **WP-16 Release packaging and lazy SDK chunks**
  - Implements: T-18, and the size half of API-9.
  - Owns:
    - `crates/design/preview/package.sh` (release profile, output path);
    - the renderer's lazy-loading wrappers for SDK components.
  - Depends on: WP-15.
  - Done when: T-18 passes, or the WP report shows the measured first
    draw and sizes with the reason the 5 s target was missed. Existing
    packaged-app tests (`cargo test -p design-mcp -- --ignored`) pass
    against the release package.
  - Notes:
    - Read `crates/tools/wasm-split/README.md` for `#[component(lazy)]`.
    - Measure before and after, with debug-stats off (§6).
    - The 21 MB installed wasm comes from `target/debug`; release alone
      may account for most of the 20 s. Measure release before splitting.
- **WP-17 Sample data and codegen**
  - Implements: the codegen half of API-10, T-19, and DB-5's sample
    data.
  - Owns: `crates/design/codegen/src/lib.rs` (sample-prop slots, SDK
    imports) and `crates/design/mcp/src/service.rs` (only the generate
    path's dependency lines).
  - Depends on: WP-13, WP-14 and WP-12 (they share codegen files; land
    WP-12 first). Q-11 decides the site behaviour only.
  - Done when: T-19 passes. Existing codegen and fixture tests pass.
  - Notes:
    - Copy the slot-stub pattern from today's slot generation
      (`service.rs:1018-1035`: stubs are written once and never
      overwritten).
    - Manager's sizing: 1 to 1.5 days. Agreed for apps. Site behaviour
      waits on Q-11.

Phase 1 order, both tracks:
- WP-13 after WP-1.
- WP-14 any time.
- WP-15 after WP-6, WP-13 and WP-14.
- WP-16 after WP-15.
- WP-17 after WP-12, WP-13 and WP-14.

## 9 Decisions and questions

- **D-1** Phase 1 publishes static HTML rendered directly from the
  models by a prebuilt stock host.
  - Why: the render path exists (`host/src/render.rs`), and it takes
    milliseconds per page. It needs no Rust toolchain, so it works from
    any agent.
  - Codegen + `idealyst build --ssg` stays as the eject path.
  - By: author; proposed, pending Q-1.
- **D-2** A site is an app with `navigator:"site"`.
  - Why:
    - routes, path checks, `navigate` by route id, the route picker and
      app assembly all exist for apps already;
    - a separate `kind:"site"` would duplicate them.
  - By: author.
- **D-3** Width behaviour on site pages is CSS only (BR-3), and published
  pages have no script in phase 1.
  - Why: SSR renders at a fixed 1280x800 (`lib.rs:1007`), so any code
    branch on the breakpoint is frozen at desktop in static HTML.
  - By: author; the script half is pending Q-2.
- **D-4** Header and footer are component-model references
  (`site.header`, `site.footer`), resolved through one function that a
  later shared-section feature reuses (section 2.3).
  - By: author; pending Q-3.
- **D-5** Assets live in the project's `assets/` and are referenced as
  `/assets/<name>`.
  - Why: the web build already stages `assets/` (`crates/tools/build/web/src/lib.rs:2563`),
    so the eject path finds the same files at the same URLs.
  - By: author.
- **Q-1** Publish path: confirm D-1. The alternative is codegen plus
  `idealyst build --web --ssg --release` per publish: minutes per build,
  a toolchain on the user's machine, but full framework reach.
  - Owner: Nicho. Blocks: WP-6, WP-8.
- **Q-2** Script on published pages.
  - Phase 1 is recommended static-only. The header's links wrap to a
    second row on phones, and script-only components are refused.
  - For phase 2, pick one:
    - (a) a "site player" wasm that adopts the HTML. It is the stock kit
      in release; today's debug previewer is 21 MB, so a release
      measurement comes first.
    - (b) the SSR backend lowers a disclosure primitive to
      `<details>`/`<summary>`, so menus and FAQs work with no script.
      That needs a new builtin primitive (§3).
    - (c) a per-site compiled wasm via the eject path.
  - Owner: Nicho. Blocks: WP-5's SiteHeader phone form (it is built
    static either way; this decides whether a menu follows) and P2-1.
- **Q-3** Site chrome shape: header and footer references (recommended),
  or a layout model with an `outlet` node now. An outlet gives nested
  layouts (a `/docs` section with its own sidebar) sooner, but adds a node
  kind before the componentification discussion.
  - Owner: Nicho. Blocks: WP-1.
- **Q-4** Where site components live: a new `idea-ui-site` crate in the
  kit tier (recommended: keeps idea-ui-layout's app rules separate from
  site rules), or inside idea-ui-layout.
  - Owner: Nicho. Blocks: WP-5.
- **Q-5** Deploy targets for phase 3, in order. Candidates: Cloudflare
  Pages, Netlify, GitHub Pages, S3+CloudFront (a reference script exists),
  or idealyst-hosted.
  - Owner: Nicho. Blocks: P3-1 only.
- **Q-6** Where form submissions go (phase 2 MVP):
  - (a) a third-party form endpoint (Formspree, Basin, Netlify Forms):
    plain HTML POST, no backend;
  - (b) an idealyst-hosted collector;
  - (c) the user's own `#[server]` function on an SSR deploy, which is
    out of static publishing.
  - Owner: Nicho. Blocks: P2-2.
- **Q-7** Web fonts: self-hosted only (the tool downloads font files into
  `assets/fonts/`), or also link Google Fonts (third-party requests from
  every page view).
  - Owner: Nicho. Blocks: P2-3.
- **Q-8** Remote image URLs in models: allow `https://` in `src` (the
  preview CSP gains `https:`; publish warns), or require `design_asset`
  import.
  - Owner: Nicho. Blocks: WP-9's CSP line and BR-2's exception.
- **Q-9** idea-ui `Link(url="/path")` changes from a new tab to the same
  tab. That is a behaviour change for existing apps. Ship as a minor
  (treated as a fix), or add an explicit `target` prop and leave the
  default alone.
  - Owner: Nicho. Blocks: WP-4's Link part.
- **Q-10** Output location and git: `dist/site/` ignored by default, or
  committed (some hosts deploy from the repo)?
  - Owner: Nicho. Blocks: WP-8's default only.

- **D-6** One fixed SDK set for every model, with no per-project tiers.
  Each model declares the SDKs it uses in `sdks`.
  - Why: Nicho, relayed by the manager on 2026-12-21. "The preview bundle
    includes every base idealyst SDK that draws UI, as one fixed set with
    no per-project tiers."
  - This replaces #3833's original "each SDK the project depends on
    becomes a palette tier".
  - By: Nicho.
- **Q-11** Sample data on sites. On an app, chart and table data is
  sample data that codegen turns into a slot (API-10). On a published
  site, the same literal data is the content: a pricing table or a chart
  on a landing page. The proposal is that publish uses it as is, and
  only codegen makes slots. Is that right, or should site data be marked
  separately from sample data?
  - Owner: Nicho. Blocks: WP-17's site behaviour only.
- **Q-12** SDK set membership. menu and datetime overlap idea-ui's Menu
  and date pickers, and pdf is likely the heaviest chunk. Keep all 13 as
  listed, or drop the overlaps? WP-14's audit table gives sizes and
  overlaps to decide from.
  - Owner: Nicho. Blocks: WP-14's final set and WP-15.

**Overlap with artifact-tool phase 2** (`design-playground/ARTIFACT-TOOL.md`):
- **Item 6, comments and references.** This is the main way a person
  points at "this section" on a site. A site needs the same sidecar per
  page, plus header and footer files. There is no extra design here, but
  the studio must attribute a click inside the header to the header's
  model (the `<ref-key>/` prefix, section 2.3).
- **Item 7, history.** Per-edit snapshots under `.idealyst/design-history/`.
  P3-2 releases should use the same snapshot store and format. A release
  is a named set of model snapshots plus an output folder.
- **Item 9, check panel.** The site and publish checks (API-6) appear
  there with no extra work if the panel lists `design_check` results for
  the open app.
- **Item 10, code tab.** For a site, a "published HTML" view of the open
  page is more useful than Rust. Consider making the tab show either.
- **"Later" items 11 and 12.** Item 11, a static HTML export, is
  `design_publish`; build it once (here). Item 12, the brand switch, is
  P2-8.
- **Shared files.** WP-9 and the phase 2 worker both touch `studio/` and
  `mcp/src/live.rs`; sequence them through the manager.

## 10 Alternatives considered

- **Codegen + cargo for every publish:** slow, needs a toolchain, and the
  output is a full wasm app. It is kept as the eject path (UC-8, WP-12).
- **Screenshot or DOM capture from the stock wasm previewer in Chromium:**
  - it would give HTML with no hydration anchors and styles trapped in
    the CSSOM;
  - it needs a browser at publish time;
  - the SSR backend already produces the right document.
- **Using the app navigators with a "hide chrome" flag:** AppFrame and
  AppShell decide layout in code from the breakpoint (`idea-ui-nav/src/app_shell.rs:57`),
  so they render desktop-only in static HTML (D-3). A site frame built
  for CSS-only width behaviour is simpler than retrofitting them.
- **Per-breakpoint values on every prop now:** prop values are reactive
  Rust values. Lowering them per breakpoint means code reading the
  breakpoint, which breaks in static HTML. They wait for P2-4, limited to
  props a component can lower to CSS.
- **`repeat(auto-fit, minmax(...))` grids instead of breakpoint
  columns:** intrinsically responsive, but `TrackSize` has no `repeat`
  form (`crates/runtime/shared/src/style.rs:594-616`). It would be a
  cross-backend style addition. Breakpoint columns cover phase 1.

## Changelog

- 0.1.0 2026-12-21: first draft. It includes LumiTask #3833 (the SDK set
  in the preview, and the model `sdks` field) as phase 1 track B, at the
  manager's request.
