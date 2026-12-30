# Website builder on the design tool

> Formats 1 and 2, `design-rules` and their preview path are removed
> ([3868-design-primitives.md](3868-design-primitives.md), WP-Z). Text here
> that names them describes code that is gone.

| | |
|---|---|
| Status | Draft |
| Version | 0.3.1 |
| Author | Website builder scoping session (Opus), 2026-12-21 |
| LumiTask | None yet. No item found in the `idealyst` workspace; create a feature project on approval and rename this file `NNNN-website-builder.md`. Track B is LumiTask #3833 |
| Design | Pending design (the studio panels in section 5) |
| Superseded in part | The model parts are replaced by [3868-design-primitives.md](3868-design-primitives.md) (its section 11.1 gives each WP's fate) |

## 1 Summary

**Problem.** The design tool (`crates/design/*`) can already build app
screens through design-mcp, with a live preview. It can't produce a
website:
- Its model has no page metadata and no layout shared across pages.
- Nothing in the model varies with screen width.
- Images don't show in the preview, and nothing publishes.
- It assumes idea-ui: a model without the kit has no way to style what
  it draws.

A person who asks their agent for "a landing page with pricing" gets an
app screen with an app title row. That screen crushes on phones, and
there is no way to put it on the web.

**Who it's for.** Anyone with an MCP-capable agent who wants a real
marketing or brochure website, built by talking and watching the live
preview. Second audience: idealyst's own sites (`websites/site`,
`websites/website`, the redesign in `docs/proposals/website-redesign.md`),
which today hand-roll their heroes, top bars and footers.

**Goals.**
- **Build a site.** An agent builds a multi-page site out of design
  models. The preview shows it as a website at phone and desktop width:
  one layout around every page (nav bar, page, footer), then sections.
- **Publish it.** One command publishes a folder of static HTML that any
  static host can serve.
  - Every page is real HTML before any script runs.
  - Pages carry titles, descriptions, Open Graph tags and canonical links.
  - The folder includes a sitemap, robots.txt, a 404 page and redirects.
  - Publishing takes seconds and needs no Rust toolchain.
- **Keep both publish paths.** The same model files also publish through
  generated Rust and `idealyst build --ssg`. That is the route for sites
  that need actions and wasm (D-7).
- **Brand.** Brand (colours now, fonts in phase 2) comes from the model's
  theme. The preview and the published site look the same.
- **Images.** A design can use images imported into the project or taken
  from the web. The person can upload images in the preview studio and see
  them drawn (D-11).
- **No idea-ui required.** A model built only from framework primitives
  and SDK components works everywhere the kit does: palette, vocabulary,
  preview, publish and codegen (D-14).
- **The SDK set (#3833).** Every base idealyst SDK that draws UI in a page
  is in the preview as one fixed set. Each model lists the SDKs it uses in
  an `sdks` field, so turning it into a full app bundle later knows what
  to include. The set after D-13 is charts, table, markdown, codeblock,
  svg, qr, maps, video, rich-text and pdf.
- **Order.** The order of work gets a publishable site out soonest. Phase 1
  alone is enough to ship a static marketing site.

**Non-goals.** Things a reader might assume are included but aren't:
- **Content and data.** CMS collections, blog-post lists, or binding pages
  to server data. Nicho will scope these separately. Section 6 notes where
  phase 1 must leave room for them.
- **Visual drag-and-drop editing.** The agent edits, and the person points
  and comments (artifact-tool phase 2). Uploading an image in the studio
  stores it; the agent places it (UC-11).
- **User-defined components with params.** The layout component (DB-6) is
  the first piece of componentification, shaped so it can grow into that.
  Params, instance nodes inside pages and overrides are later (section
  2.3).
- **A site component kit.** There is no idea-ui-site crate (D-10). Hero,
  nav bar and footer are compositions the agent builds, offered as
  recipes.
- **Hosting.** Hosting, custom domains and accounts. Phase 3 deploys to
  hosts the user already has.
- **Script on published pages in phase 1.** It is required later (D-8).
  Phase 1 publishes static pages and must not rule out any of the phase 2
  options (BR-14).
- **Parameterised routes** (`/blog/:slug`). These belong to CMS work.
- Analytics, A/B tests and localisation.

## 2 Feature description

**Sites.** A site is an app model (`*.app.json`) whose navigator is
`site`. Its routes are pages. It gains a `site` block with site-wide
settings:
- base URL, language and title template;
- default description and image, and the favicon;
- the 404 page and redirects;
- the **layout**: a layout component model that wraps every page. A
  route may name a different layout, or none.

Each route gains optional page metadata and a draft flag.

**The layout component** is a `kind:"component"` model with an `outlet`
node where the page goes (DB-6). It is defined once and drawn around
every page. A typical one is an idea-ui-layout `Page` with:
- a nav bar composed in its header region;
- its body holding the outlet and then a footer composition.

The preview and the publisher both assemble a page the same way:
1. Instantiate the layout.
2. Fill its outlet with the route's screen tree.
3. Prefix the layout's node ids with `layout/`, so the two id spaces never
   collide.

App chrome (AppFrame sidebar and tabs) is never drawn for a site.

**Building blocks.** Pages are composed from:
- idea-ui-layout, idea-ui and the SDK set;
- or from framework primitives styled by **model sheets** (DB-7).

idea-ui-layout gains the one thing a site needs that it lacks: `Band`, a
full-width section with a centred, capped column. A Band can also carry a
background image with fit and position, a scrim, and its content layered
on top: the standard hero (WP-5, D-15). Primitives get the same through
model sheets (position, offsets, z-index, opacity, object fit and
position), so a hero works with no idea-ui. idea-ui gains
small additions: responsive Grid columns, link-shaped buttons, same-tab
internal links (D-12), and image fit and aspect. Hero, nav bar, footer,
pricing and the rest are recipes. Each recipe comes as a kit composition
and as an idea-ui-free twin.

**No idea-ui required (D-14).** Today the primitives opt-in gives `view`,
`scroll_view`, `text`, `image` and `icon`
(`crates/design/model/src/check.rs:415-466`). Their only style is a
reference to a project Rust `stylesheet!`. The stock preview omits such
sheets (`crates/design/model/src/stock.rs:320`), so a kit-free model
draws unstyled. Three additions close that:
- **Model sheets (DB-7):** named styles declared in the model, written
  in theme tokens, with hover, focus and pressed states and breakpoint
  overlays. They lower at render time to the runtime's `StyleSheet`
  builder (`crates/runtime/shared/src/style.rs:3043`,
  `crates/runtime/shared/src/component_styles.rs:257`), and in codegen to
  `stylesheet!`.
- **A `link` primitive in the palette (DB-8).**
- **A primitives screen scaffold.**

Generated code for such a model never depends on idea-ui or
idea-ui-layout.

**The SDK set (#3833).** Today the stock tier is `idea_ui`,
`idea_ui_layout` and `idea_ui_nav` (`crates/design/model/src/vocab.rs:110`).
The stock preview, the stock vocabulary and the stock site host all gain
one fixed set of base SDKs that draw UI in a page (DB-5). There are no
per-project tiers. Upkeep works like this:
- A model names the SDKs it uses in `sdks`.
- `design_edit` adds an entry when an op inserts a component from an
  SDK.
- The check refuses a model that uses an unlisted SDK.
- Codegen reads `sdks` to name the dependencies.

Chart and table data in a model is literal sample data. The preview draws
it, and codegen turns it into a slot for apps (Q-11 covers sites).

**Two publish paths, one set of files (D-7, BR-13).**
- **Static path (phase 1):** a prebuilt stock site host renders the
  models directly over the SSR backend. The design host already does this
  for one model (`crates/design/host/src/render.rs:119-145`,
  `backend_ssr::render_document`). Publishing writes `index.html` per
  route plus the site files, with no Rust toolchain. design-mcp exposes it
  as `design_publish` and `design-mcp publish`.
- **Rust path (supported):** `design_generate` turns the same files into
  a Rust crate (site frame, layout component, screens, model sheets), and
  `idealyst build --web --ssg` exports it. Phase 1 makes it compile and
  export (WP-12). Phase 2 wires it into `design_publish` as `mode:"rust"`
  (P2-0). That is where actions, server calls, slots and wasm come in.

Both paths write the same site files (sitemap, robots, redirects, 404)
through one writer, from the same `site` block.

**Static pages and width.** Published pages in phase 1 carry no script.
All width behaviour is CSS: `@media` rules from stylesheet `breakpoint`
blocks, which the SSR head CSS already emits
(`crates/backend/ssr/src/lib.rs:473-487`). The server renders at a fixed
1280x800 (`lib.rs:1007`), so anything that reads the breakpoint in code
would be frozen at desktop on a phone. Two parts:
- **BR-3:** width behaviour comes from CSS only.
- **API-6:** a publish check refuses the components that read the
  breakpoint in code. Verified in source: AppFrame, ActionBar,
  PageHeader, ToolbarButton, SplitView and the overlay family in
  idea-ui-layout; Pagination, the table card form and picker sheets in
  idea-ui; AppShell in idea-ui-nav. `Page` itself does not read the
  breakpoint.

### 2.1 Business rules

- **BR-1** A published page MUST contain its full text content and
  internal links as HTML before any script runs.
- **BR-2** A site's published output MUST be a self-contained folder: no
  absolute file paths, and no references to the design tool, the preview
  server or files outside the folder. The one exception is `https://`
  image URLs the model names itself (D-11).
- **BR-3** On site pages, width-dependent layout MUST come only from
  stylesheet `breakpoint` blocks, container queries, or model-sheet
  breakpoint overlays. That covers idea-ui-layout and idea-ui components,
  SDK components and model sheets. Components that read
  `current_breakpoint()` or `viewport_size()` during build MUST NOT be
  allowed on site pages until they stop doing so.
- **BR-4** The preview of a site MUST draw the same tree and theme that
  publishing writes: the same layout instance around the same route
  screen, with the same tokens and model sheets.
- **BR-5** A route marked `draft: true` MUST appear in the preview and
  MUST NOT be written or listed in the sitemap by `design_publish`, unless
  `drafts: true` is passed.
- **BR-6** Publishing MUST refuse (error, nothing written) a site with
  any failing check from API-6.
- **BR-7** Publishing MUST only write inside its output directory, and
  MUST replace that directory's previous contents only after the new
  output is fully rendered (render to a sibling temp dir, then swap).
- **BR-8** Every visible and accessibility string in new or changed
  components and in the site recipes MUST be settable by the model
  (CLAUDE.md §9). No component may draw fixed English text such as "Menu"
  or "Skip to content" that a site can't change.
- **BR-9** Every new model field MUST be optional and default to today's
  behaviour, so existing app and screen models load and check unchanged.
- **BR-10** A model's `sdks` MUST list every SDK whose component appears
  in its tree, and only SDKs from the fixed set. `design_edit` MUST add
  missing entries in the same write as the op that needs them.
  `design_check` MUST report an unlisted or unknown SDK as an error.
- **BR-11** The stock preview, the stock vocabulary and the stock site
  host MUST link the same SDK set at the same versions, so a component
  that checks also renders and publishes. An SDK component that can't
  render without a script, or draws nothing over SSR, goes on API-6's
  script-only list.
- **BR-12** The design tool MUST NOT require idea-ui. A model whose tree
  uses only primitives, model sheets and SDK components MUST check,
  appear in `vocabulary`, draw in the stock preview and the live studio,
  publish, and generate. Its generated code MUST NOT depend on idea-ui,
  idea-ui-layout or idea-ui-nav.
- **BR-13** Both publish paths MUST read the same model files (site app,
  layout component, screens, model sheets, assets). No field may exist
  for only one path. Both MUST write the same set of output paths and the
  same site files, through one site-file writer.
- **BR-14** Phase 1 MUST NOT rule out script on published pages later:
  - **Same tree as a client would build.** The static path renders the
    tree a client walker in live mode would build, in the same order, and
    keeps the SSR backend's hydration anchors.
  - **Layout state.** A layout component MAY declare state (a menu's open
    flag), even though phase 1 has no script to change it.
  - **The list only shrinks.** The script-only check is a list that
    enabling script removes entries from; nothing else changes.
- **BR-15** The studio's upload route MUST only accept requests that carry
  the preview server's per-run token. It MUST store files under the
  project's `assets/` with the same type sniffing, size limit and dedupe
  rules as `design_asset`.
- **BR-16** A model MUST be able to style primitives with no project Rust,
  through its own model sheets (DB-7). The stock preview, the live studio,
  the static publish path and codegen MUST all apply the same model sheet
  the same way. Codegen emits it as a `stylesheet!`; the walker builds it
  as a runtime `StyleSheet`.

### 2.2 Use cases

- **UC-1 Start a site**
  - Actor: the person's agent, through design-mcp.
  - Starts with: an empty project directory.
  - Steps:
    1. `design_new` with `{"from":"landing_site","name":"Acme"}`
       (recipe), or `kind:"app", navigator:"site"` with routes.
    2. The tool writes the app, a home screen on the `site` layout, and
       `design/site_layout.component.json`, a layout component holding a
       nav bar, the outlet and a footer. It sets `site.layout`.
  - Result: the preview URL shows the home page inside the layout at 390
    and 1280.
  - Fails when: the name isn't PascalCase, or a target path exists. Same
    errors as today's `design_new`.
- **UC-2 Compose a marketing page**
  - Actor: agent.
  - Starts with: a site from UC-1.
  - Steps: `design_edit` inserts sections into the page:
    - Bands holding a hero composition;
    - a Grid of Cards with `columns: 3, columns_compact: 1`;
    - pricing Cards, a testimonial and a CTA band.
    Each can be copied from a section recipe.
  - Result: on the phone render the grid is one column. On desktop it is
    three, inside the Band's capped column, and the band backgrounds run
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
  - Fails when: `base_url` isn't an absolute `https?://` URL, or a local
    image path doesn't exist under the project. Both are check errors.
- **UC-4 Use an image (agent)**
  - Actor: agent.
  - Steps: either of these.
    - Import it: `design_asset {"op":"import","from":"<local path or https URL>"}`
      copies the file to `assets/<name>` and returns `/assets/<name>`,
      its pixel size and bytes. The agent sets `Image.src` (or the
      `image` primitive's `src`) to that path.
    - Use the web address: set `src` to an `https://` URL directly.
  - Result: the live preview and `design_preview` draw the image. Publish
    copies local images and keeps remote URLs as they are, with a warning
    (API-6).
  - Fails when:
    - the type isn't an image;
    - the file is over the size limit;
    - the URL can't be fetched;
    - the name is taken by a different file. The tool returns the
      existing path when the bytes are the same; otherwise it adds a
      suffix.
- **UC-5 Publish (static path)**
  - Actor: agent, or the person running `design-mcp publish` in a
    terminal or CI.
  - Starts with: a site that passes its checks.
  - Steps: `design_publish {"app":"design/site.app.json"}`.
  - Result: `dist/site/` holds:
    - one `index.html` per non-draft route;
    - `404.html`, `sitemap.xml` (when `base_url` is set) and `robots.txt`;
    - `_redirects` and `redirects.json`;
    - the favicon links and files, and the copied local assets.
    The tool reports pages, bytes, elapsed time, and a local URL that
    serves the folder from the preview server.
  - Fails when:
    - checks fail: it lists them and writes nothing (BR-6);
    - the output path is outside the project;
    - the stock site host isn't installed: it names the expected path
      and the packaging command.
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
- **UC-8 Publish through Rust**
  - Actor: a developer, or later `design_publish mode:"rust"` (P2-0).
  - Steps: `design_generate` on the site app with `--project-host`, then
    `idealyst build --web --ssg`.
  - Result:
    - it compiles;
    - it exports every non-draft route, with the layout around each page;
    - the site-file writer produces the same site files as the static
      path (BR-13).
    Byte equality with the static path is not promised. Path equality and
    per-page text equality are (T-21).
  - Fails when: the project lacks a dependency the generated code needs.
    `design_generate` lists the missing lines (API-10).
- **UC-9 Use an SDK component**
  - Actor: agent.
  - Starts with: any screen model, in an app or a site.
  - Steps:
    1. `vocabulary` lists SDK components beside the kit, for example a
       chart, a video and markdown (exact names from WP-14's audit).
    2. `design_edit` inserts a chart with literal sample series.
  - Result:
    - the edit's write adds `"charts"` to `sdks`;
    - the live preview and `design_preview` draw the chart from the
      sample data;
    - `design_generate` names the `charts` dependency and turns the
      sample data into a slot for an app.
  - Fails when:
    - the component isn't in the set (unknown-component, as today);
    - a hand-edited file uses an SDK not in `sdks` (check error, BR-10);
    - the sample data has the wrong shape (type-mismatch, as today).
- **UC-10 Build a site without idea-ui**
  - Actor: agent.
  - Starts with: an empty project.
  - Steps:
    1. `design_new` with `{"from":"landing_site_primitives","name":"Plain"}`.
       It is the idea-ui-free twin of `landing_site`: palette
       `["primitives"]`, a layout component and pages built from `view`,
       `text`, `image`, `link` and model sheets.
    2. Edit, preview, publish and generate as in UC-2 to UC-8.
  - Result:
    - the preview draws the model sheets' colours, spacing and type;
    - at 390 the sheets' breakpoint overlays apply as CSS;
    - the published pages carry the same CSS;
    - the generated crate builds without idea-ui in its dependencies.
  - Fails when: a model sheet names an unknown style property or token,
    or a value of the wrong kind (check errors, DB-7).
- **UC-11 Upload an image in the studio**
  - Actor: the person.
  - Starts with: the live preview open.
  - Steps:
    1. Drop an image on the studio's assets panel, or pick one with its
       file button.
    2. The studio uploads it. The panel shows it with its path
       (`/assets/hero.jpg`), a copy button and a "copy reference for your
       agent" chip, in the same style as artifact-tool phase 2 node
       references.
  - Result:
    - the file is in `assets/`;
    - `design_asset {"op":"list"}` reports it to any agent;
    - once the agent sets it on a node, every render draws it.
  - Fails when:
    - not an image or too large: an inline error on the panel, nothing
      stored;
    - the server restarted and the token is stale: the studio refetches
      the token and retries once.

- **UC-12 A hero with a background image**
  - Actor: agent.
  - Starts with: a site page and an image (imported, uploaded or
    `https://`).
  - Steps: either of these.
    - Kit: insert a Band with `background_image`,
      `background_fit: cover`, `background_position: center`,
      `scrim: dark` and `tone: inverse`. The heading, text and buttons go
      inside it.
    - Without idea-ui: a `view` with a `relative` model sheet holding an
      `image` (sheet: `absolute`, all offsets `0`, fit cover), a scrim
      `view` (sheet: `absolute`, offsets `0`, `color.overlay`, opacity)
      and a content `view` (sheet: `relative`, z-index 1).
  - Result: at 390 and 1280 the image fills the section behind the text,
    the scrim keeps the text readable, and the content sets the section's
    height. The published page draws the same, with CSS only.
  - Fails when: the image is missing (`site-alt` and the broken-link
    check apply as for any image), or a sheet property has the wrong kind
    (DB-7 errors).

### 2.3 Componentification: the layout component now, the rest later

**The need.** Sites repeat things across pages. The whole frame (nav bar,
footer) repeats on every page, and sections (a CTA band, a logo cloud, a
pricing table) repeat on several. Editing one copy should edit all of
them.

**The first piece, in phase 1 (D-9): a layout component.** A
`kind:"component"` model declares named outlets (`"outlets":["page"]`).
Its tree holds exactly one `{"id":"…","outlet":"page"}` node per
declared outlet. The site names it in `site.layout`, and a route may name
another or none.

Assembly is one function, `design_model::component::instantiate(component,
key, fills)`, where `fills` maps outlet names to node trees. It returns:
- the component's tree, with each outlet node replaced by its fill;
- the component's node ids prefixed with `key/` (`layout/nav_links`);
- its state, handlers and model sheets carried with the instance.

The preview, the publisher and codegen all call it.

**The general shape it grows into, later** (each item needs Nicho's
componentification discussion first):
1. **Params:** a component model declares `params` (typed like state),
   and its nodes read them with `{"param": name}`.
2. **Instance nodes inside pages:**
   `{"id":"cta","use":"design/cta.component.json","props":{…},"fill":{"body":[…]}}`.
   This resolves through the same `instantiate`, with key = the instance
   node id.
3. **Overrides** of an inner node's text or props by inner id
   (Figma and Builder.io symbols), if wanted.
4. **Nested layouts:** a layout component used inside another's outlet,
   for a `/docs` section with its own sidebar.

**What phase 1 does so as not to block any of these:**
- One instantiate function, already keyed and already filling named
  outlets.
- No site-specific fields on the component model: `outlets` is a general
  component field.
- The node keys `use`, `param`, `params` and `fill` are reserved: the
  check rejects them now with "reserved for components".
- Prefixed ids flow through outlines, test ids and the studio's node
  references, so a comment on a nav link names
  `site_layout.component.json › nav_links`.

## 3 Data model

There is no database. "Data model" here means the design model files.
DB items are format changes in `crates/design/model`. All are additive,
optional fields in format 2 (BR-9). Older design-mcp builds reject files
that use them, because the structs are `deny_unknown_fields`
(`crates/design/model/src/app.rs:8-20`). The `kit` field moves to the
release that ships them, which is the existing gate for "needs a newer
previewer".

```
site.app.json ──routes[]──▶ page.screen.json        (layout: site; root = Stack of sections)
      │ site.layout ─────▶ site_layout.component.json (outlets: [page]; Page + nav + outlet + footer)
      │ routes[].layout ─▶ another layout component, or null for none
      │ site.not_found ──▶ not_found.screen.json
      └ favicon / og_image / meta.image / Image.src ──▶ assets/*  or https://…
any model ── sheets{} ──▶ model sheets used by primitives' style
any model ── sdks[] ────▶ the SDK set (DB-5)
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
      `"{page} · Acme"`. A route's own title is used verbatim when
      `meta.title_exact` is true.
    - `description: Option<String>`. The default meta description.
    - `og_image: Option<String>`. `/assets/...` or `https://`.
    - `favicon: Option<String>`. A local `/assets/...` PNG or SVG. Publish
      writes the `<link rel=icon>` tags.
    - `layout: Option<String>`. Project path to a component model with an
      outlet named `page` (DB-6). When absent, pages draw with no layout.
    - `not_found: Option<String>`. Path to a screen model, published as
      `404.html` inside the site layout. When absent, publish writes a
      404 from the layout with the text from `not_found_text`.
    - `not_found_text: Option<String>`. Default `"Page not found"`; only
      used without `not_found`.
    - `redirects: Vec<Redirect{from: String, to: String, status: u16}>`.
      `from` is a static path. `to` is a path or an absolute URL. `status`
      is 301 or 302, default 301.
    - `robots: Robots{index: bool}`, default `index: true`.
      `index: false` writes `Disallow: /` and a `noindex` meta on every
      page, for staging sites.
  - Route fields (`app.rs:37-42`), all optional:
    - `meta: RouteMeta{title, title_exact: bool, description, image,
      canonical, noindex: bool}`;
    - `draft: bool`;
    - `sitemap: bool`, default true;
    - `layout: Option<Option<String>>`. Absent means the site's layout; a
      path means that layout; `null` means none.
  - Validation, as check errors:
    - `navigator: site` requires `site`;
    - redirect `from` must be unique and must not equal a route path;
    - referenced models must exist and be the right kind: a layout is a
      component with a `page` outlet, and not_found is a screen;
    - local image paths must exist;
    - route paths stay static (`app.rs:106-113`).
  - Serves: UC-1, UC-3, UC-5, UC-7, BR-5, BR-9.
- **DB-2 Screen scaffolds `site` and `primitives`**
  - `site` (`scaffold.rs`): the tree is
    `{"id":"body","c":"idea_ui::Stack","props":{"gap":{"choice":"none"}}}`,
    with no Page and no PageHeader; the layout supplies the frame.
  - `primitives`: the tree is `{"id":"body","c":"view","props":{"style":{"model_sheet":"body"}}}`,
    with `palette: ["primitives"]` and a starter `sheets.body`
    (column, background token).
  - A screen on either records `layout` in a new optional
    `Model.layout: Option<String>` field. `header-per-screen` and
    `one-scroller` (`crates/design/rules/src/lib.rs:26-35`) skip models
    whose `layout` is `site` or `primitives`, and layout components.
  - Serves: UC-1, UC-2, UC-10.
- ~~**DB-3 Component models as header/footer**~~. Removed in 0.2.0 by
  D-9. Replaced by DB-6.
- **DB-4 Theme unchanged in phase 1** (no work package; it records that
  phase 1 changes nothing here)
  - `Theme{base, tokens}` (`stock.rs:14-34`) already carries colours,
    spacing, radius and type sizes.
  - Fonts are phase 2 (P2-3). Phase 1 leaves room for a `theme.fonts`
    field.
- **DB-5 Model `sdks` field and the fixed SDK set**
  - Changes:
    - `Model` (`crates/design/model/src/model.rs:16-52`) gains
      `sdks: Vec<String>`. It defaults to empty, and `save` omits it when
      empty, so existing files stay byte-identical.
    - An app's set is the union of its screens' and layout components'
      sets. The app file doesn't repeat it.
  - Values: crate names from one constant, `SDK_CRATES`, in
    `crates/design/model/src/vocab.rs` beside `KIT_CRATES`. The set is
    `charts`, `table`, `markdown`, `codeblock`, `svg`, `qr`, `maps`,
    `video`, `rich-text` and `pdf` (D-13). WP-14 confirms each crate
    draws UI in a page and reports any it drops.
  - Tier: SDK components get `Tier::Sdk` in the vocabulary. They need no
    palette opt-in, because the set is fixed for every model.
  - Sample data:
    - chart and table data props take literal `list` and `record` values
      (`crates/design/model/src/value.rs:17-51` already has both);
    - each such prop carries `"sample": true` in the vocabulary, so
      codegen knows to emit a slot (WP-17).
  - Migration: none. No existing model has SDK components, so an empty
    `sdks` is correct.
  - Serves: UC-9, BR-10, BR-11.
- **DB-6 Component outlets (the layout component)**
  - Changes:
    - `NodeKind` (`model.rs:164-201`) gains `Outlet(String)`, written
      `{"id":"page_outlet","outlet":"page"}`. It takes no props,
      regions, children or restyle.
    - `Model` gains `outlets: Vec<String>`. It is only valid when
      `kind == component`, defaults to empty, and is omitted when empty.
  - Validation, as check errors:
    - every declared outlet appears exactly once in the tree;
    - no outlet node is undeclared;
    - outlet nodes only appear in components;
    - outlet names are snake_case;
    - the reserved keys `use`, `param`, `params` and `fill` are rejected
      on nodes with "reserved for components".
  - Instancing: `design_model::component::instantiate(&Model, key: &str,
    fills: BTreeMap<String, Node>) -> Instance{tree, state, handlers,
    sheets}`. It prefixes component ids with `key/`. Fill trees keep their
    ids. Instance state and handlers are namespaced the same way, so a
    layout's `menu_open` never collides with a page's state.
  - Generated code: a component with outlets becomes
    `#[component] pub fn SiteLayout(#[prop(required)] page: Element) -> Element`,
    one `Element` prop per outlet (WP-12).
  - Serves: UC-1, BR-4, BR-13, BR-14, section 2.3.
- **DB-7 Model sheets**
  - Why: in Nicho's live test, building the image hero from `view`,
    `image` and `text` with `{"sheet": …}` styles got "unknown project
    sheet", and all three nodes were listed as outside the kit. A sheet is
    a Rust `stylesheet!` in the project, so without a project host a
    design file can place primitives but cannot style them. Model sheets
    let a model carry its own styles, in the framework's style vocabulary
    and tokens. The preview and publish read them, and codegen emits one
    `stylesheet!` each.
  - Changes: `Model` gains
    `sheets: BTreeMap<String, ModelSheet>`, omitted when empty.
    `ModelSheet{base: Rules, hovered?: Rules, pressed?: Rules,
    focused?: Rules, sm?: Rules, md?: Rules, lg?: Rules, xl?: Rules}`.
    `Rules` maps a style property name to a model value. The breakpoint
    keys are the framework's min-width overlays; `Xs` is the base
    (`crates/runtime/shared/src/breakpoint.rs:58-72`).
  - Property names: the `style_properties` table the vocabulary already
    carries (`crates/design/model/src/vocab.rs:151`). `vocabulary
    kind:"style"` lists them with the value kind each takes (API-12).
  - Values:
    - `{"token": path}` for colours, spacing, radius, type sizes and the
      content widths (WP-5's tokens);
    - `{"choice": key}` for enumerated properties (direction, alignment,
      justify, wrap, text align, font weight, object fit, object position
      (WP-25), position `relative|absolute`, display flex or grid);
    - `{"number": n}` for unitless values (flex grow and shrink, opacity,
      z-index, aspect ratio, grid column count, which lowers to
      `repeat(n, 1fr)`);
    - `{"percent": n}` for widths, heights and the `top`/`right`/`bottom`/`left`
      offsets (`0` lets a layer fill its parent);
    - `{"vh": n}` for `height` and `min_height` only, 1–100, for
      screen-tall heroes.
    - No raw pixel or colour values, keeping the model's rule that
      designs stay on the theme (D-16, Q-14).
  - Use: a primitive's `style` accepts `{"model_sheet": name}` beside
    today's `{"sheet": path}`. A node may not use both.
  - Tokens: the token vocabularies registered in the stock package
    (today `IdeaThemeRef` and `LayoutTheme`, from the stock vocabulary's
    `tokens`). idea-theme draws nothing, so using its tokens doesn't
    force idea-ui (Q-13).
  - Validation, as check errors: unknown property; wrong value kind;
    unknown token; a sheet name used but not declared. An unused sheet is
    a warning.
  - Serves: UC-10, BR-3, BR-12.
- **DB-8 `link` in the primitives palette**
  - Changes: the primitives palette (`check.rs:431-436`) gains
    `link{to: text, children}`.
    - `to` starting with `/` or `#` → the framework `link` primitive,
      same tab;
    - `https://` → `external_link`, new tab;
    - `{"route": id}` is also accepted, resolved to the route's path in a
      site.
    `link` takes `style` like the others.
  - Serves: UC-10, BR-12.

## 4 API

### 4.1 Existing endpoints

| Endpoint | Use | Change |
|---|---|---|
| `design_new` (`crates/design/mcp/src/service.rs:722-794`) | writes screens, components, apps, recipe copies | Extended: site apps, `site` and `primitives` scaffolds, site recipes (API-1) |
| `design_edit` + `set_file` (`model/src/ops.rs:16-62,273`, `app.rs:49-53`) | edits models and app fields | Extended: `set_file` accepts `site`, `sheets` and `outlets`; route objects accept `meta`, `draft`, `sitemap` and `layout`; `sdks` upkeep (API-10) |
| `design_check` | model checks + RULES warnings | Extended: site checks, publish checks, outlet and sheet checks (API-6, DB-6, DB-7) |
| `design_preview` (`service.rs:912-961`, `mcp/src/browser.rs:233`) | stock Chromium stills at 900px tall | Extended: layout assembly, `full_page` (API-4) |
| live preview server (`mcp/src/live.rs`, `crates/design/studio`) | live studio, app assembly | Extended: layout assembly, `/assets/` and `/published/` routes, upload (API-5, API-11) |
| `vocabulary` (`service.rs:594-635`) and the stock vocabulary (`target/debug/preview/<kit>/vocabulary.json`, built by `crates/design/preview/package.sh`) | kit components, tokens, icons, style properties | Extended: SDK tier (API-9), `kind:"style"` and the `link` primitive (API-12) |
| design-host `render` (`host/src/render.rs:126-179`, `host/src/protocol.rs:29-43`) | renders one model over SSR | Reused; gains `export_site` (API-3) |
| `backend_ssr::render_document` (`crates/backend/ssr/src/lib.rs:882-1002`) | full HTML document with head CSS and metadata | Extended: `lang`, extra meta (API-7) |
| `runtime_shared::set_page_metadata` (`crates/runtime/shared/src/page_meta.rs:39-48,112`) | title, description, og:image, canonical; SSR + web | Extended: `og_type`, `og_url`, `noindex`, twitter card (API-7) |
| `StyleSheet` builder (`crates/runtime/shared/src/style.rs:3043`, `component_styles.rs:225-275`) | runtime sheets with state and breakpoint arms | Reused as is by model-sheet lowering (WP-20) |
| `backend_ssr::newcore::export_site` (`newcore.rs:291-310`) | crawl a navigator app and write `<path>/index.html` | Static path: not used; it copies the path→file mapping (`lib.rs:1044-1056`). Rust path: used as is by `idealyst build --ssg` |
| `design_generate` + `idealyst build --web --ssg` (`crates/tools/cli/src/cmd/build.rs:85-93,912-976`) | Rust codegen; SSG crawl | The supported Rust path: codegen learns the site frame, layout components, model sheets (WP-12, WP-22), SDK dependencies and sample slots (API-10) |

### 4.2 New and changed

- **API-1 `design_new` site forms**
  - Input:
    - `kind:"app", navigator:"site", routes:[...]` writes the app with a
      default `site` block. It also writes
      `design/site_layout.component.json` unless that exists, and sets
      `site.layout`. The layout is an idea-ui-layout `Page` (bleed) with a
      nav bar composition in `header`, and a body holding the outlet then
      a footer composition.
    - `layout:"site"` and `layout:"primitives"` for a screen write the
      DB-2 scaffolds.
    - New recipes. Each has an idea-ui-free twin with the suffix
      `_primitives`.
      - `landing_site`: an app plus home, pricing and about pages, the
        layout component and a 404.
      - `site_layout`: a layout component on its own.
      - `hero_section` (a background-image Band and a centred-text
        variant), `feature_grid`, `pricing_section`,
        `testimonial_section`, `cta_band` and `faq_section`: screens on
        the `site` layout, for copying sections out of.
  - Output: the paths written and their node ids, as today.
  - Errors: as today's `design_new`.
  - Serves: UC-1, UC-2, UC-10. Touches: DB-1, DB-2, DB-6, DB-7.
- **API-2 `design_asset` (new MCP tool)**
  - Input:
    - `{op:"import", from: String, name?: String}`. `from` is an absolute
      local path, a project-relative path, or an `https://` URL.
    - `{op:"list"}`.
  - Output:
    - import: `{path:"/assets/<name>", width, height, bytes, format}`;
    - list: every file under `assets/` with the same fields, plus the
      model nodes that reference it.
  - Validation:
    - Formats: png, jpg/jpeg, webp, gif, svg, avif and ico, sniffed from
      the bytes and not the extension.
    - At most 20 MiB per file.
    - URL fetch: https only, 30 s timeout, at most 5 redirects.
    - Names are lowercased; spaces and other characters become `-`.
  - Errors: not an image; too large; fetch failed; path escapes the
    project.
  - Side effects: writes `assets/<name>`. Never overwrites a different
    file (UC-4).
  - Implementation: the import rules live in one module that API-11's
    upload route also calls (BR-15).
  - Serves: UC-4, UC-11.
- **API-3 design-host op `export_site` and the stock site host binary**
  - Input, a JSON line:
    `{"op":"export_site","app":<App JSON>,"models":{path: Model JSON},"out":"<abs dir>","drafts":false}`.
  - Behaviour:
    1. For each route (skipping drafts unless `drafts`), build the page:
       `instantiate(layout, "layout", {page: route screen tree})`, or the
       bare screen when the route has no layout.
    2. Render it with `render_path_with(route.path, …)`. The model theme
       is installed through the stock-theme lowering moved out of
       `preview/src/web.rs:61-148` (WP-2). Model sheets lower through
       WP-20.
    3. Set page metadata from `site` and `route.meta`, applying
       `title_template`.
    4. Write `render_document_with(page, …)` to the path mapping of
       `lib.rs:1044-1056`.
    5. Call the shared site-file writer (`design_model::site::files`) for
       `404.html`, `sitemap.xml`, `robots.txt`, `_redirects` and
       `redirects.json`.
    6. Copy every local `/assets/...` path referenced by a written page or
       by `site`.
    7. Write to `<out>.tmp-<pid>` first, then rename (BR-7).
  - Output: `{"pages":[{"path","file","bytes","ms"}],"skipped_drafts":[...],"assets":[...],"remote_images":[...],"total_bytes","ms","notes":[...]}`.
  - The stock site host is a binary, `design-site`:
    - It is design-host's `serve`, linked with the stock kit (`KIT_CRATES`)
      and the SDK set (`SDK_CRATES`), plus a theme install that reads the
      request's model theme instead of a project `brand::install`.
    - `preview/package.sh` builds it in release and installs it beside
      the design-mcp executable as `preview/<kit>/design-site`, next to
      the stock web assets.
  - Errors:
    - any render panic, with the node id from the existing culprit search
      (`render.rs:110-115`);
    - an unreadable model;
    - an I/O error, naming the path.
  - Serves: UC-5, UC-10, BR-13. Touches: DB-1, DB-2, DB-6, DB-7.
- **API-4 `design_preview` changes**
  - On a site app, it assembles the route through `instantiate` exactly
    as API-3 does (BR-4).
  - New input `full_page: bool`, default false. When true, the PNG covers
    the whole document height (Chromium `captureBeyondViewport`). The
    height is capped at 12,000 px, and the outline says when the cap cut
    it.
  - Serves: UC-2, UC-3, UC-10.
- **API-5 Live preview server routes and image policy**
  - `GET /assets/<path>`: serves the project's `assets/` read-only, with
    path-traversal refusal.
  - `GET /published/<path>`: serves the last `design_publish` output
    directory as static files, with `index.html` resolution and
    `404.html` for misses. This is a local check only. Its address is
    recorded in `.idealyst/design-preview.url` beside the preview address.
  - CSP: the renderer page's policy (`crates/design/preview/stage.py:13`,
    and the live renderer's equivalent) becomes
    `img-src 'self' data: blob: https:`, with `font-src 'self' data:`.
  - Stock walker: the "Image unavailable" placeholder for the `image`
    primitive (`crates/design/model/src/stock.rs:302-308`) is removed for
    `/assets/` and `https://` sources.
  - Studio, for a site app:
    - the route picker lists pages with a draft marker;
    - a "Published" entry opens `/published/` when an output exists.
    Layout is pending design (UI-1, UI-2).
  - Serves: UC-4, UC-6, UC-7.
- **API-6 Site and publish checks** (in `design_check` on a site app, and
  run by API-8 before writing)
  - Errors (block publish):
    - `site-slot`: slot values, `code` nodes and handler slots, on the
      static path. The Rust path (P2-0) allows them.
    - `site-server`: `call` actions and `resources`, on the static path.
    - `site-script-only`: a component on a list of components whose
      behaviour needs a script, or that draws nothing over SSR.
      - Kit, phase 1: Modal, Popover, HoverCard, Tooltip, Menu, SubMenu,
        Select, Autocomplete, the date and time pickers, Tabs, Accordion,
        Collapsible, Sheet, Dialog, Toast*, Slider and Switch.
      - SDK: every SDK component WP-14's audit doesn't find drawing
        complete HTML over SSR.
    - `site-breakpoint-reader`: AppFrame, ActionBar, PageHeader,
      ToolbarButton, SplitView, the idea-ui-layout overlay family
      (AdaptivePopover, Sheet, ActionMenu, DrillSheet), Pagination, the
      Table card form, picker sheets and AppShell. These are verified as
      reading the breakpoint in code: `crates/ui/idea-ui-layout/src/width.rs`
      and its users, `split_view.rs`, `overlay/mod.rs`;
      `crates/ui/idea-ui/src/components/{pagination.rs,picker_sheet.rs,table/cards.rs}`;
      `crates/ui/idea-ui-nav/src/app_shell.rs`.
    - `site-handler`: any handler action other than `navigate`. A
      `navigate` is allowed only on Link, the `link` primitive, and
      Button with `url`, so it becomes an href.
    - Broken internal links: a Link, `link` or Button `url` starting with
      `/` that is not a route path, a redirect `from` or a local asset.
  - Warnings:
    - `site-meta`: a route without `meta.title`, or with neither its own
      nor the site's description.
    - Duplicate titles across routes.
    - `site-alt`: an image without alt text.
    - `site-base-url`: no `base_url`, so no sitemap and no canonical
      links.
    - A draft route linked from a published page.
    - `site-remote-image`: an `https://` image, kept as a remote
      reference that the site doesn't control.
  - Serves: UC-3, UC-5, BR-3, BR-6.
- **API-7 Framework head tags**
  - `PageMetadata` (`page_meta.rs:39-48`) gains optional `og_type`,
    `og_url`, `twitter_card` (`summary` or `summary_large_image`) and
    `noindex: bool`.
  - `render_document` writes `og:type`, `og:url`, `twitter:card`
    (mirroring og:title, og:description and og:image into twitter:*), and
    `<meta name="robots" content="noindex">`.
  - It also gains a `lang` input. To avoid a breaking signature change,
    add `render_document_with(page, &DocumentOptions)` with
    `DocumentOptions{bundle_module, extra_head, premint_css, lang}`;
    `render_document` keeps its signature and passes `lang: "en"`.
  - The web backend's `page_meta.rs` updates the same new tags on
    navigation.
  - Serves: UC-3. Semver: minor for runtime-shared and backend-ssr if
    every `PageMetadata` is built with `..Default::default()`; WP-7
    verifies.
- **API-8 `design_publish` (new MCP tool) and `design-mcp publish` (CLI)**
  - Input:
    - `app: String`, the site app path;
    - `out: Option<String>`, a project-relative directory, default
      `dist/site`;
    - `drafts: bool`, default false;
    - `mode: "static"`, the only value in phase 1. `"rust"` is reserved
      for P2-0, and is answered "comes in phase 2" until then.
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
  - `vocabulary` lists components from `SDK_CRATES` with `tier: "sdk"`:
    props, regions, restyle slots and `sample` markers, from the same
    catalog the kit comes from (`crates/design/host/src/vocabulary.rs:44`
    assigns tiers).
  - The stock renderer (`crates/design/preview`) and `design-site` link
    every SDK in the set.
  - The renderer loads each SDK lazily, as a `#[component(lazy)]` /
    wasm-split chunk, so a design without charts never downloads charts.
  - Packaging builds the renderer in release.
  - Serves: UC-9, BR-11.
- **API-10 `sdks` upkeep and codegen dependencies**
  - `design_edit`: after the ops apply, compute the SDKs used by the tree.
    Add any missing ones to `sdks` in the same write, and say so in the
    result (`Added "charts" to sdks`). Never remove entries automatically;
    an unused entry is a check warning (`unused-sdk`).
  - `design_generate`:
    - imports SDK components from their crates;
    - for each SDK in the union of the generated models' `sdks` that the
      project's `Cargo.toml` lacks, lists the exact dependency line, in
      the registry form the project already uses for idealyst crates;
    - with `write=true`, adds the lines under `[dependencies]`, and says
      it did;
    - turns each `sample` prop value into a slot
      `fn <node>_<prop>(state: &State) -> <type>`, whose stub returns the
      sample data;
    - names no idea-ui crate for a model that uses none (BR-12).
  - Serves: UC-9, UC-10, BR-10, BR-12.
- **API-11 Studio upload route**
  - Route: `POST /assets?name=<file name>` on the live preview server.
    The body is the raw file bytes. It needs the header
    `X-Design-Token: <token>`.
  - The token is created per server run and handed to the studio page
    only, in the page's own HTML. A page from another origin can't read
    it, and that is the guard against other sites posting to localhost
    (BR-15).
  - Validation, errors and dedupe: exactly API-2's import rules, through
    the same module.
  - Output: `{path, width, height, bytes, format}`.
  - `GET /assets?list` returns the same list as `design_asset list`.
  - A successful upload pushes an `assets` event on the existing live
    event stream, so every open studio refreshes its panel.
  - Serves: UC-11, BR-15.
- **API-12 `vocabulary kind:"style"` and the `link` primitive**
  - `kind:"style"` lists each style property usable in a model sheet, with
    its value kind (token group, choice keys, number or percent).
  - `kind:"primitive"` lists `link` with `to` and children.
  - Serves: UC-10, DB-7, DB-8.

## 5 Design

Filled by the design agent. Implementation of the studio parts of WP-9
and WP-23 does not start until this section is filled.

- **UI-1 Site in the studio**
  - Serves: UC-1, UC-2, UC-7.
  - Covers: the page list with drafts; the layout shown around the page;
    a node reference for a layout node naming the layout file.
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
- **UI-4 Assets panel and upload**
  - Serves: UC-11, UC-4.
  - Covers: a panel listing project images as thumbnails with path, size
    and a copy-reference chip; a drop zone and a file button.
  - States: empty ("No images yet" plus the drop hint, all text
    replaceable per BR-8); uploading with progress; upload failed (why);
    a list with many images (scrolls).
  - Built in idea-ui like the rest of the studio (artifact-tool decision,
    2026-12-18).
  - Pending design.

## 6 Cross-cutting

- **Permissions:** none. design-mcp runs as the user on their own project.
- **Security and privacy:**
  - `design_asset` URL import is https-only, size- and time-capped, and
    content-sniffed, with no credentials sent.
  - The preview server stays on 127.0.0.1. Its upload route needs the
    per-run token (BR-15), so a web page the person visits can't write
    into their project.
  - `/assets/` and `/published/` refuse `..` and symlinks that escape the
    project.
  - Remote images in published pages make visitors' browsers fetch from
    third parties; `site-remote-image` warns.
  - Published HTML escapes every model string (T-15).
  - No telemetry is added.
- **Performance:**
  - Targets, measured and reported, not gated in CI:
    - a 20-page fixture site publishes in under 5 s on the dev Mac with
      the release `design-site` host (T-13);
    - a page is under 150 KB of HTML+CSS before compression;
    - the release previewer's first draw is under 5 s (T-18).
  - Each page inlines its own head CSS. A shared stylesheet is a phase 3
    optimisation (P3-4).
  - Per CLAUDE.md §6, measure with PhaseTimer only if a target is missed.
- **Offline and sync:** publish works offline. Asset URL import and remote
  images need the network.
- **Logging:** the publish report is the log. There is no other output.
- **Rollout and flags:**
  - No flags. The new fields and tools ship with a design-mcp and kit
    release.
  - The SDK set ships with the stock package at the same versions as the
    kit (BR-11). Adding an SDK to the set later is a minor release.
  - Semver, by Nicho's levels: all additive, so minor bumps for
    design-model, design-live, design-host, design-mcp, idea-ui,
    idea-ui-layout, idea-theme (content-width tokens), runtime-shared and
    backend-ssr.
  - The idea-ui Link change (D-12) is a minor release with the behaviour
    change written in CHANGELOG and the idea-ui docs.
- **Existing data and users:**
  - Existing models load unchanged (BR-9).
  - App models with swap or stack navigators behave as today.
  - Existing apps using `Link(url="/path")` start opening it in the same
    tab (D-12).
- **Must not block later work (CMS, bindings, drag and drop, script):**
  - Route paths stay static in phase 1. The route struct stays open to a
    later `collection` field instead of overloading `path` syntax.
  - Publish takes all models as data in one request (API-3), so a later
    step can feed it generated pages.
  - All edits remain `design_edit` ops, so a canvas can send the same ops
    (`docs/proposals/design-mcp.md` §7).
  - BR-14 keeps each phase 2 script option open.

## 7 Test plan

- **T-1** Site app round-trips and checks.
  - Proves: DB-1, DB-2, BR-9. Level: unit (`design-model`).
  - Passes when:
    - a site app with every field saves and loads byte-equal;
    - each validation error in DB-1 fires on a crafted bad file;
    - every existing fixture app and screen still loads and checks
      unchanged.
- **T-2** Publish writes the site.
  - Proves: UC-5, BR-2, BR-5. Level: integration (`design-host`, fixture
    site).
  - Passes when:
    - `out/index.html`, `out/pricing/index.html`, `out/404.html`,
      `sitemap.xml` (listing exactly the non-draft, sitemap-true routes
      under `base_url`), `robots.txt`, `_redirects` and `redirects.json`
      exist;
    - the draft route's file is absent;
    - no file contains the project's absolute path or `127.0.0.1`.
- **T-3** Pages are crawlable.
  - Proves: BR-1. Level: integration.
  - Passes when every published page contains each text string of its
    route and its layout, links each nav link as `<a href="/path">`, and
    contains no `<script`.
- **T-4** Head tags.
  - Proves: UC-3, API-7. Level: unit (`backend-ssr`) + integration.
  - Passes when the pricing page has:
    - `<html lang="en">` and `<title>Pricing · Acme</title>`;
    - meta description, og:title, og:description and og:image (absolute,
      from base_url);
    - og:url, canonical and twitter:card.
  - A `robots.index:false` site has `noindex` on every page and
    `Disallow: /`.
- **T-5** Responsive in CSS.
  - Proves: BR-3, UC-2. Level: integration (Chromium, the browser
    `design_preview` uses).
  - Passes when, for the published landing page loaded from disk:
    - at 390, the feature Grid's cards share one x position and no text
      node is narrower than 120 px;
    - at 1280, three cards sit in one row inside the Band's column, and
      the band background spans 1280.
- **T-6** Links and link buttons.
  - Proves: UC-2, D-12. Level: unit (`idea-ui`) + SSR snapshot.
  - Passes when:
    - `Link(url="/pricing")` renders `<a href="/pricing">` without
      `target`;
    - `Link(url="https://x.y")` keeps `target=_blank rel=noopener`;
    - `Button(url="/signup")` renders an `<a href="/signup">` with the
      button's classes.
- **T-7** Publish checks.
  - Proves: API-6, BR-6. Level: unit (`design-model`) + integration.
  - Passes when each listed error fires on a crafted model, and
    `design_publish` on it writes nothing and returns the errors.
- **T-8** Stock icon choices.
  - Proves: the icon bug (WP-3). Level: unit (fixture). Named
    `regression_stock_icon_choices_empty`.
  - Passes when the stock vocabulary's `idea_ui::Icon.data` lists the
    Lucide choices, and a model with `{"icon":"icons-lucide::zap"}` on
    `Icon.data` and `Button.leading_icon` checks clean.
- **T-9** Preview draws local and remote images.
  - Proves: UC-4, API-5, D-11. Level: integration (`design-mcp`,
    Chromium).
  - Passes when a screen with an `Image` on `/assets/pixel.png`, and an
    `image` primitive on an `https://` URL served by a local test server
    over TLS (or a stub the browser accepts), previews both with a
    non-zero natural size, with no broken-image alt and no "Image
    unavailable".
- **T-10** Preview equals publish.
  - Proves: BR-4. Level: integration.
  - Passes when, for the fixture landing page:
    - the visible-text outline from `design_preview` (with layout) equals
      the published `index.html` text in order;
    - a token colour overridden in the model appears in both.
- **T-11** Full-page preview.
  - Proves: API-4. Level: integration.
  - Passes when `full_page:true` on the landing page returns a PNG taller
    than 900 px whose outline reaches the footer text.
- **T-12** `design_publish` over MCP.
  - Proves: UC-5, UC-6. Level: integration (`design-mcp`, stdio, an
    ignored test like the existing packaged-app tests).
  - Passes when publish returns a report, and `GET /published/pricing/`
    on the preview server returns the page.
- **T-13** Publish speed.
  - Proves: the section 6 target. Level: measured, ignored test.
  - Passes when the 20-page fixture publishes in under 5 s, with the time
    printed and recorded in the WP report.
- **T-14** Asset import.
  - Proves: UC-4, API-2. Level: unit + integration.
  - Passes when:
    - local import copies the file and reports its size;
    - the same bytes return the same path;
    - different bytes under the same name get a suffix;
    - a text file is refused;
    - `file://` and `http://` URLs are refused.
- **T-15** Escaping.
  - Proves: section 6 security. Level: unit.
  - Passes when a route title and a body text of
    `</title><script>alert(1)</script>` publish escaped.
- **T-16** `sdks` upkeep.
  - Proves: BR-10, API-10. Level: unit + integration.
  - Passes when:
    - inserting a chart adds `"charts"` to `sdks` in the same write;
    - a hand-written file with a chart and empty `sdks` fails the check;
    - an unknown SDK name fails the check;
    - an unused entry warns;
    - existing fixtures save byte-identical.
- **T-17** SDK components draw in the stock preview.
  - Proves: UC-9, API-9, BR-11. Level: integration (Chromium).
  - Passes when, for each SDK in the final set, a fixture screen with one
    of its components and sample data previews with no placeholder note
    and a non-empty box.
- **T-18** Preview first draw and size.
  - Proves: API-9. Level: measured, ignored test.
  - Passes when the release renderer's first draw of a kit-only screen is
    under 5 s on the dev Mac (about 20 s today, per the manager), with
    the base wasm and per-SDK chunk sizes (brotli) recorded.
- **T-19** Codegen for SDK components.
  - Proves: API-10. Level: integration (scratch crate under `/tmp`).
  - Passes when generating the T-17 chart screen names or adds the
    `charts` dependency, emits the sample slot, and compiles with
    `check=true`.
- **T-20** A site without idea-ui, end to end.
  - Proves: BR-12, UC-10, DB-7, DB-8. Level: integration.
  - Uses the `landing_site_primitives` fixture: palette `["primitives"]`,
    no kit node anywhere, one chart from the SDK set.
  - Passes when:
    - (a) `design_check` is clean;
    - (b) `design_preview` at 390 and 1280 shows a sheet background colour
      overridden in the model theme, and the phone render applies a
      `sm`-overlay difference (row at 1280, column at 390);
    - (c) published pages contain the matching `@media (min-width: 640px)`
      rule and no `<script`;
    - (d) generating it into a scratch crate whose `Cargo.toml` names no
      idea-ui crate compiles, and `cargo tree` on it lists no `idea-ui*`
      package.
- **T-21** Both publish paths agree.
  - Proves: BR-13, UC-8. Level: integration (scratch crate under `/tmp`;
    ignored test, it builds).
  - Passes when, for the fixture site, the static path and the Rust path
    (`design_generate` + `idealyst build --web --ssg`) write the same set
    of HTML paths and identical site files (sitemap, robots, redirects),
    and each page's visible text matches in order.
- **T-22** Layout component instancing.
  - Proves: DB-6, BR-4. Level: unit (`design-model`) + integration.
  - Passes when:
    - instantiate replaces the outlet with the fill and prefixes
      component ids with `layout/`, while fill ids are unchanged;
    - a missing or duplicate outlet, an outlet in a screen, and a
      reserved key each fail the check;
    - `route.layout: null` renders the bare screen;
    - an edit to the layout file redraws every open page in the live
      preview with the page's state kept.
- **T-23** Studio upload.
  - Proves: UC-11, API-11, BR-15. Level: integration (`design-mcp`).
  - Passes when:
    - a POST without the token gets 403 and writes nothing;
    - a POST with it stores the file and returns its size;
    - a text file gets 415;
    - the file appears in `design_asset list` and in the `assets` event;
    - a screen pointing at it draws it.
- **T-24** Model-sheet lowering.
  - Proves: DB-7, BR-3. Level: unit (`design-live`, native) + SSR
    snapshot.
  - Passes when a sheet with base, `hovered` and `md` rules lowers to a
    runtime `StyleSheet` whose SSR head CSS holds the base rule, a
    `:hover` rule and an `@media (min-width: 768px)` rule, all with
    token-resolved values.

- **T-25** Background-image hero.
  - Proves: UC-12, D-15, BR-3. Level: SSR snapshot + integration
    (Chromium), kit and primitives.
  - Passes when, for a Band with a background image, a dark scrim and a
    heading, and for its primitives twin:
    - the published HTML holds an `<img>` before the scrim and the
      content, with the image and scrim absolutely positioned;
    - at 390 and 1280 the heading's box lies inside the image's box;
    - the image's box equals the section's box;
    - the scrim colour is the overlay token's value;
    - `background_position: top` gives `object-position: top` (after
      WP-25).

Unit-test suggestions:
- Path → file mapping for `/`, `/a`, `/a/b`, and trailing slashes.
- `title_template` with and without `{page}`, and `title_exact`.
- Sitemap XML escaping of `&` in paths. Redirect file formats for 301 and
  302.
- Grid compact-columns overlay at each breakpoint edge (639, 640, 1023,
  1024).
- Instance id prefixing for nested nodes and for `for`/`if` nodes in the
  layout.

## 8 Work breakdown

### 8.1 Gap analysis

Size: **S** ≤ 1 day, **M** 2–4 days, **L** 1–2 weeks, **XL** more, for
one implementer.

| Area | Exists (refs) | Missing | Size | Phase |
|---|---|---|---|---|
| Page metadata / SEO | `set_page_metadata` title, description, og:image, canonical (`crates/runtime/shared/src/page_meta.rs:39-48`); SSR writes them (`crates/backend/ssr/src/lib.rs:956-973`); web updates them on navigation | No metadata in the design model (`crates/design/model/src/app.rs:37-42`); no og:type, og:url, twitter, robots meta or `lang` (`<html lang="en">` hard-coded, `lib.rs:889`) | M | 1 |
| Sitemap, robots, 404, redirects | robots.txt copied if present in the project root (`crates/tools/build/web/src/lib.rs:1815-1821`) | No sitemap; no 404 (unknown paths fall back to the initial screen, `crates/runtime/vocabulary/src/handlers/navigator.rs:1483-1486`); no redirects | S | 1 |
| Favicon | manifest icon block → head links (`crates/tools/build/ssr/src/lib.rs:163-174`) | Nothing in the model | S | 1 |
| Layout around every page (first piece of componentification) | Only AppFrame sidebar and tabs (`crates/design/codegen/src/frame.rs:5-56`); every screen has its own Page + PageHeader (`crates/design/model/src/scaffold.rs:90-96`); component models have no params or outlets (`crates/design/codegen/src/lib.rs:685-691`) | Layout component with outlets, instancing, preview and publish assembly, codegen | L (WP-18 M, plus about 1 day each inside WP-6 and WP-9, and 2 days inside WP-12) | 1 |
| Site navigation | App navigators `swap`/`stack` draw app chrome (verified: desktop sidebar with letter monograms, phone tabs) | A website nav bar as a composition in the layout; a hamburger menu needs script (D-8) | S (recipe) / M (menu) | 1 / 2 |
| Section vocabulary | Atoms: Typography (display 40px, `crates/ui/idea-ui/src/components/typography.rs:56`), Card, Grid, Stack, Surface, Button, Avatar, Accordion, Tabs, Tag | Composed as recipes (D-10). `websites/site/src/shell.rs:22,150` and `websites/website/src/pages/home.rs:42` show the shapes | S–M (recipes, inside WP-8) | 1 |
| Full-width band with a capped column | `Page` has no width prop (`crates/ui/idea-ui-layout/src/page/page.rs:60-91`); verified: content runs 32→1248 at 1280; `bleed` is page-wide only | idea-ui-layout `Band` and content-width tokens | S–M | 1 |
| Responsive per breakpoint | Stylesheet `breakpoint` blocks → `@media` (SSR head CSS, `lib.rs:473-487`); container queries (`crates/runtime/shared/src/container_query.rs`); runtime `StyleSheet` builder with breakpoint arms (`component_styles.rs:257`) | `Grid.columns` is one number (verified: three columns crush text on a phone). No per-breakpoint values on kit props; no hide/show (`DisplayKind` is Flex/Grid only, `style.rs:580-588`); no `order` | S (Grid) / L (prop values + hide/show) | 1 / 2 |
| Models without idea-ui | Primitives opt-in: view, scroll_view, text, image, icon (`crates/design/model/src/check.rs:415-466`); style only via project Rust sheets (`check.rs:446-457`), omitted by the stock preview (`stock.rs:320`); scaffolds always add Page + PageHeader | Model sheets; `link` primitive; primitives scaffold; codegen with no idea-ui import; idea-ui-free recipes and an end-to-end test | L | 1 |
| Background image sections (hero) | `position`, offsets, `z_index` and `opacity` styles (`crates/runtime/shared/src/style.rs:1679-1765`); `color.overlay` token (`crates/ui/idea-theme/src/theme.rs:250`); `background_gradient` (`style.rs:1311-1400`) | Found in Nicho's live test (Moran Group page): no background image on any kit container (Surface, Card, Stack take theme colours only); idea-ui `Image` has no overlay; no `object_position` style anywhere; primitives can't style at all in stock mode | M (Band) + M (framework `object_position`) | 1 |
| Links and CTAs | `Link(url)` always `target=_blank` (`crates/ui/idea-ui/src/components/link.rs:11-13`); `link(route)` primitive | Same-tab internal links (D-12); Button as a link; in-page `#anchors` | S / M (anchors) | 1 / 2 |
| Icons in the stock tier | Lucide icons in the stock vocabulary (`vocabulary kind:icon`) | **Bug:** `Icon.data` and `Button.leading_icon` have no choices, so `{"icon":…}` fails with "this prop does not take icons" (`crates/design/model/src/lower.rs:47-52`) | S | 1 |
| Images in preview | `Image(src, alt, width, height, rounded)` | CSP `img-src data: blob:` (`crates/design/preview/stage.py:13`); the stock walker swaps the `image` primitive for "Image unavailable" (`stock.rs:302-308`); no `fit`/`aspect` | S | 1 |
| Asset storage and upload | Staging copies `assets/` etc. (`crates/tools/build/web/src/lib.rs:2563`); `asset!` (`docs/image-src.md`) | Import tool; studio upload with an assets panel (D-11); reference tracking | S (tool) + M (upload: route S, panel M) | 1 |
| Image optimisation | none | Resizing, webp/avif, srcset/sizes, `loading=lazy`, width/height attributes (SSR writes only src/alt, `crates/backend/ssr/src/newcore.rs:660-672`) | L (framework, all backends) | 3 |
| Brand colours | Model `theme{base,tokens}` (`stock.rs:14-34`), drawn by the stock preview (`crates/design/preview/src/web.rs:61-148`) | Under `--project-host` the model theme is ignored, only `brand.rs` (`crates/design/host/src/render.rs:147-150`); codegen emits no theme | S | 1 |
| Fonts | Compile-time `typeface!` (`crates/runtime/shared/src/assets.rs:261-284`); SSR @font-face + preload (`lib.rs:894-914`) | Runtime-registered fonts; font tokens in the model; one family per theme (`crates/ui/idea-theme/src/theme.rs:453`); remote fonts | M–L | 2 |
| Brand switch | none | Several brands per project, switch in studio (artifact "Later 12") | M | 2 |
| Rich text / prose | markdown SDK; site-local `Prose` (`websites/website/src/components/prose.rs`) | Site-styled prose on top of the SDK set's markdown | M | 2 |
| Embeds | SDK Video, WebView (iframe), MapView (`crates/sdk/client/{video,webview,maps}`) | Video and maps arrive with the SDK set (phase 1); YouTube/Vimeo and an iframe allowlist in phase 2 | M | 1 (SDK) / 2 |
| SDK components in models (#3833) | Stock tier is `idea_ui`, `idea_ui_layout`, `idea_ui_nav` only (`crates/design/model/src/vocab.rs:110`) | SDK tier, `sdks` field, codegen dependencies. Of the 10 SDKs left after D-13, 8 define `#[component]`s; rich-text and pdf define none and need surfaces. Sample data for charts and tables | S (field) + M (surfaces, preview) + S (samples) | 1 |
| Preview bundle size and first draw | Renderer packaged from `target/debug` (`crates/design/preview/package.sh:8`); installed wasm 21 MB (`~/.cargo/bin/preview/<kit>/pkg`); first draw about 20 s (manager) | Release packaging; lazy per-SDK chunks | M | 1 |
| Publishing | Model → HTML through SSR in design-host (`crates/design/host/src/render.rs:119-145`); `idealyst build --ssg` / `--ssg-static` (`crates/tools/cli/src/cmd/build.rs:85-93,945`) | Static path: publish command, stock site host, site files. Rust path: site frame, layout and model-sheet codegen, theme emission | L + M | 1 |
| Script on published pages | Hydration adopts SSR DOM (`crates/backend/web/src/newcore_hydrate.rs`) | Required later (D-8); options in P2-1 | L | 2 |
| Output size | `--ssg-static` pages have no script; release web bundles about 0.8–1.9 MB brotli (`CHANGELOG.md:2075-2081,2703`) | Shared CSS; size budget; script size once P2-1 lands | M | 3 |
| Deploy | Reference S3 script for the SPA (`websites/website/scripts/export-static.sh`) | One-command deploy | M per host | 3 |
| Drafts, history, rollback | none (`docs/proposals/design-mcp.md:1001-1004` lists undo as unbuilt) | Draft flag (phase 1); releases and rollback; per-edit history is artifact-tool phase 2 item 7 | S / M | 1 / 3 |
| Many pages, copy editing | Sidebar lists every file; route picker | Page operations; site-wide text tools; link checker | M | 4 |
| Reusable sections with params | — | Params, instance nodes, overrides, nested layouts (section 2.3) | L | after Nicho's componentification discussion |
| Full-page previews for agents | `design_preview` fixed at 900 px tall (`crates/design/mcp/src/browser.rs:233`, `service.rs:938-953`) | `full_page` option | S | 1 |

### 8.2 Phases

**Phase 1: publish a static site, from the kit or without it, with the
SDK set in the preview.** Three tracks:
- **Track A, the site (WP-1 to WP-12, WP-18, WP-23, WP-25).** A multi-page
  marketing site with a layout component, sections, metadata, images
  (imported, remote and uploaded) and links, published as static HTML.
  The Rust path compiles and exports.
- **Track B, the SDK set (WP-13 to WP-17, #3833).**
- **Track C, no idea-ui required (WP-19 to WP-22, WP-24).** Model sheets,
  the `link` primitive, the primitives scaffold, codegen with no idea-ui,
  and the end-to-end test.

The tracks share design-model files; the order in 8.3 sequences them.

**Phase 2: script, actions and richer content (script is required,
D-8).**
- **P2-0** The Rust path as a publish mode: `design_publish mode:"rust"`
  runs `design_generate` plus `idealyst build --web --ssg --release` into
  the same output layout, through the shared site-file writer. This is
  where actions, server calls, slots, project components and wasm come in
  (D-7). The static path's `site-slot` and `site-server` errors don't
  apply in this mode.
- **P2-1** Script on published pages. Pick one or combine (Q-2 answered
  "needed later"; BR-14 keeps every option open):
  - (a) a "site player" wasm that adopts the static HTML: design-live's
    walker in live mode with the stock kit and the model's `sdks`, release
    and split, loaded deferred, only on pages that need it;
  - (b) the SSR backend lowers a disclosure primitive to
    `<details>`/`<summary>`, for menus and FAQs with no script (a new
    builtin primitive, §3);
  - (c) the Rust path's own wasm (P2-0).
  Unlocks the hamburger menu, Accordion/FAQ, Tabs, Modal and toasts.
- **P2-2** Forms MVP (Q-6): a form composition that lowers to a real
  `<form method="post" action>` with named fields in SSR, a honeypot
  field, an endpoint from `site.forms.endpoint`, and a thank-you route.
  It works without script and submits in place with P2-1.
- **P2-3** Fonts (Q-7):
  - `theme.fonts{body, heading, mono}`, each
    `{family, faces:[{src:"/assets/fonts/x.woff2", weight, style}]}`;
  - a runtime `Typeface` source in runtime-shared;
  - an idea-theme heading-font token;
  - SSR @font-face and preload of the used faces.
- **P2-4** Per-breakpoint values on kit props:
  - `{"responsive":{"base":v,"sm":v,"lg":v}}` on props whose components
    declare a CSS-lowerable responsive form;
  - `hidden_below` / `hidden_from` backed by a new `DisplayKind::None` on
    every backend (§7);
  - an `order` style.
  Model sheets already give primitives all three once these style
  properties exist.
- **P2-5** Long-form prose on the SDK set's markdown: site-styled
  headings, lists, links and blockquote through the theme; semantic HTML
  in SSR; inline-code chips as in `websites/website/src/components/prose.rs`.
- **P2-6** Embeds on the SDK set's video and maps: YouTube/Vimeo URLs
  (privacy-enhanced iframe), and a generic Embed with an iframe allowlist.
- **P2-7** More section recipes: logo cloud, stats, gallery (lightbox
  needs P2-1), CTA variants.
- **P2-8** Brand switch: `design/brands/*.theme.json`, site `theme_ref`,
  and a studio switch (artifact "Later 12").
- **P2-9** In-page anchors: `anchor` on Band and on `view`, plus `#id`
  links.

**Phase 3: publishing operations.**
- **P3-1** Deploy adapters (Q-5): `design_deploy` /
  `design-mcp deploy --to <target>`. Credentials come from the environment
  or the host's own CLI login, never the model.
- **P3-2** Releases, drafts vs published, rollback:
  - each publish is a release under `.idealyst/site-releases/<n>/`: model
    hashes plus the output;
  - publish diffs against the last release;
  - `rollback` redeploys an earlier one;
  - it shares the snapshot store with artifact-tool history.
- **P3-3** Image optimisation:
  - width variants in webp (and avif when cheap) at publish;
  - `srcset`/`sizes`, intrinsic `width`/`height` and a `loading` hint on
    the framework image primitive, on every backend;
  - remote images optionally localised at publish.
- **P3-4** Size and speed: shared head CSS in one hashed file, a size
  report per page, a budget warning.
- **P3-5** Stale-publish detection in the studio (UI-2's stale state).

**Phase 4: editing at scale.**
- **P4-1** Page operations: add, duplicate, and rename a path with an
  automatic redirect.
- **P4-2** Copy tools: `design_copy` exports every text prop across a
  site and applies batches, plus find and replace.
- **P4-3** Link checker and an accessibility pass over the published
  output.
- **P4-4** Reusable sections with params, once section 2.3's later items
  are decided.

### 8.3 Phase 1 work packages

Order. WPs that run at the same time own disjoint files.
- **design-model chain.** These all edit `crates/design/model`'s
  `model.rs` and `check.rs`, so they run one after another: WP-1 →
  WP-18 → WP-19 → WP-21 → WP-13.
- **Free to start any time:** WP-2, WP-3, WP-4, WP-5, WP-7, WP-14 and
  WP-25. WP-5's `background_position` waits for WP-25.
- **WP-20** needs WP-19.
- **WP-6** needs WP-1, WP-2, WP-5, WP-7, WP-18 and WP-20.
- **WP-8** needs WP-6 and WP-21.
- **WP-9** needs WP-1 and WP-18; its `/published/` part needs WP-8, and
  T-10 needs WP-6.
- **WP-23** needs WP-8 (the shared import module) and UI-4.
- **WP-10 and WP-11** need WP-8.
- **WP-22** needs WP-21.
- **WP-12** needs WP-18 and WP-22.
- **WP-24** needs WP-6, WP-12 and WP-20.
- **WP-15** needs WP-6, WP-13 and WP-14. Then WP-16.
- **WP-17** needs WP-12, WP-13 and WP-14.
- **Shared files.**
  - `crates/design/preview/package.sh`: WP-3, WP-6, WP-15 and WP-16, in
    that order.
  - `crates/design/codegen/src/lib.rs`: WP-21, WP-22 and WP-17, in that
    order.
  - `crates/design/mcp/src/live.rs` and `studio/`: WP-9, then WP-23.

Every WP updates the docs that describe what it changes (CLAUDE.md §2),
meaning `crates/design/README.md` and the design_guide skills unless it
says otherwise. Every WP checks its crates with `cargo test -p <crates>`,
under the shared-tree build rules.

**Track A: the site**

- **WP-1 Site model format and checks**. Size M, 2–3 days.
  - Implements: DB-1, DB-2, the model half of API-6 (all its checks
    except broken-link resolution against assets), BR-5, BR-6 (checks),
    BR-9, and the model side of UC-1, UC-3 and UC-7.
  - Owns:
    - `crates/design/model/src/{app.rs,scaffold.rs,model.rs,check.rs}`;
    - new `crates/design/model/src/site.rs` (`Site`, `RouteMeta`,
      `Redirect`, `Robots`, and `files`, the shared site-file writer);
    - `crates/design/rules/src/lib.rs`;
    - fixture models under `crates/design/fixture/design/site/` (new).
  - Depends on: none.
  - Done when: T-1 and T-7's check half pass. Existing `design-model`,
    `design-rules` and `design-fixture` tests pass.
  - Notes:
    - Keep `deny_unknown_fields`.
    - The script-only and breakpoint-reader lists are constants in
      `site.rs`, one line of reason each, copied from API-6.
    - `files` is pure: site + routes in, `(path, bytes)` pairs out, so
      both publish paths call it (BR-13).
- **WP-2 Stock theme lowering shared between wasm and native**. Size S,
  1 day.
  - Implements: the theme part of API-3, and BR-4.
  - Owns: `crates/design/preview/src/web.rs` (call site only), new
    `crates/design/live/src/theme.rs`.
  - Depends on: none.
  - Done when: a native unit test installs a model theme (dark base, one
    colour and one px token) and reads both back through idea-theme, and
    existing preview tests pass.
  - Notes: move the body of `preview/src/web.rs:61-148`, free of wasm
    imports. Project hosts keep calling `brand::install`.
- **WP-3 Stock icon choices bug**. Size S, half a day to a day.
  - Implements: T-8.
  - Owns: the code that builds the stock vocabulary's icon choices. Start
    at `crates/design/host/src/vocabulary.rs` and the vocabulary step of
    `crates/design/preview/package.sh`. Plus
    `crates/design/model/src/lower.rs` only if the fault is there.
  - Depends on: none.
  - Done when: `regression_stock_icon_choices_empty` fails before and
    passes after (§8). Existing design tests pass.
  - Notes: reproduced 2026-12-21. `{"c":"idea_ui::Icon","props":{"data":{"icon":"icons-lucide::zap"}}}`
    gives "`data` (a choice of ): this prop does not take icons", while
    `vocabulary kind:"icon"` lists `icons-lucide::zap`.
- **WP-4 idea-ui additions for sites**. Size M, 2–3 days.
  - Implements: the idea-ui parts of UC-2, D-12, and T-6.
  - Owns: `crates/ui/idea-ui/src/components/{grid,button,link,image}.rs`,
    their tests, and the idea-ui docs pages for them
    (`websites/idea-ui-docs`).
  - Depends on: none.
  - Done when:
    - T-6 passes, plus a Grid stylesheet test at 639/640 and 1023/1024;
    - idea-ui tests and lint pass;
    - §§9.1–9.7 are met;
    - the CHANGELOG entry states the Link behaviour change.
  - Notes:
    - `Grid` gains `columns_compact` (below `Sm`) and `columns_medium`
      (`Sm` up to `Lg`), both `Option<u32>`. They lower to `breakpoint`
      blocks in Grid's stylesheet; never read `current_breakpoint()`.
    - `Button` gains `url: Option<String>`. Paths starting with `/` or
      `#` use the `link` primitive; absolute URLs use `external_link`.
      It is styled identically, and `on_click` is ignored when `url` is
      set.
    - `Link` with a `/` or `#` url uses the `link` primitive (same tab).
    - `Image` gains `fit` (`cover|contain|fill`) and `aspect`
      (`Option<f32>`), lowered to `object_fit` and `aspect_ratio`
      (`crates/runtime/shared/src/style.rs:1117,1632`).
- **WP-5 idea-ui-layout `Band`, background images and content-width
  tokens**. Size M, 3–4 days. (0.2.0: this was the idea-ui-site crate,
  removed by D-10. 0.3.0: background images added by D-15.)
  - Implements: UC-2's band, UC-12's kit form, BR-3, BR-8, T-25's kit
    half.
  - Owns:
    - new `crates/ui/idea-ui-layout/src/blocks/band.rs` plus its
      export, previews, tests and RULES.md entry (copied to
      `crates/design/mcp/RULES.md` per the fixture `guide` test);
    - a `content_width.{narrow,regular,wide}` token group in
      `crates/ui/idea-theme/src/theme.rs`.
  - Depends on: none.
  - Done when:
    - SSR snapshots at 390 and 1280 show a full-width background with a
      centred capped column, from CSS only;
    - T-25's kit half passes;
    - the tokens appear in the stock vocabulary;
    - idea-ui-layout tests and lint pass;
    - §§9.1–9.7 are met.
  - Notes:
    - Props: `background` (`background|surface|surface_alt|primary_soft|primary_solid`),
      `padding` (vertical, `md|lg|xl`), `width`
      (`narrow|regular|wide|full`), `align` (`start|center`).
    - Band owns its side gutter, so pages under `Page(bleed=true)` keep
      text off the screen edge.
    - Reuse the readable widths RULES.md already names (Regular = 1120).
      If they are idea-ui-layout constants, move the values into the new
      idea-theme group, so Band and model sheets read the same tokens.
    - `primary_solid` flips text to `text_inverse` through the theme, not
      per child.
    - Background image props:
      - `background_image: Option<ImageSource>`;
      - `background_fit` (`cover|contain`, default cover);
      - `background_position` (`center|top|bottom|left|right` and the
        four corners; needs WP-25, and until it lands only `center` is
        accepted);
      - `background_alt: Option<String>`. Empty means decorative:
        `alt=""` and hidden from assistive tech.
      - `scrim` (`none|light|dark|primary`), drawn from the `color.overlay`
        and intent tokens with an opacity token;
      - `tone` (`default|inverse`) for the text over it.
    - Draw it as three layers, in this order:
      1. the image primitive, absolutely positioned with all offsets 0
         and object-fit;
      2. the scrim view, absolutely positioned;
      3. the content column, relative, above both.
      The content sets the height, plus an optional `min_height`
      (`none|sm|md|lg|screen`, tokens).
    - Use no `background-image` CSS. A real image node keeps alt text and
      lazy loading (P3-3) possible, and it renders on every backend.
- **WP-6 Stock site host and `export_site`**. Size L, 4–5 days.
  - Implements: API-3, API-7's use, BR-1, BR-2, BR-7, BR-13 (static
    side), BR-14, and the rendering side of UC-3, UC-5 and UC-10.
  - Owns:
    - `crates/design/host/src/{protocol.rs,render.rs}`;
    - new `crates/design/host/src/site.rs`;
    - new `crates/design/site-host/` (the `design-site` binary crate);
    - the site-host step of `crates/design/preview/package.sh`;
    - `crates/design/fixture/tests/site.rs` (new).
  - Depends on: WP-1, WP-2, WP-5, WP-7, WP-18, WP-20.
  - Done when: T-2, T-3, T-4 (integration), T-5, T-13 and T-15 pass.
    Existing host tests pass.
  - Notes:
    - Render each route with `render_path_with`, in a 32 MiB-stack thread
      as `render.rs:126-179` does.
    - Build the page tree with `design_model::component::instantiate`,
      then one `Walker::still` over it.
    - Call `set_page_metadata` before returning the element.
    - Absolute og:image and canonical come from `base_url + path`.
    - `_redirects` lines are `from to status`; `redirects.json` is
      `[{from,to,status}]`. Also write `<from>/index.html` meta-refresh
      stubs with a canonical to `to`, for hosts that ignore `_redirects`.
    - No `bundle_module`, and keep SSR's hydration anchors (BR-14).
    - About 1 day of this WP is the layout assembly.
  - **Status (0.3.1): split; the skeleton landed in 2f23568c4, not
    pushed.**
    - Landed: the `export_site` op (API-3's request and report), one
      SSR page per route on its own large-stack thread with the route's
      label as title, `lang` and no script, BR-7's sibling temp folder
      and swap, and the report. A page's element comes through
      `design_host::site::PageSource`; today that is the format-2 still
      walker, and the architecture spec's WP-E supplies the format-3
      source without touching the export loop.
    - Remaining, waiting on WP-1, WP-2, WP-18 and WP-20 (or their
      replacements in the architecture spec): redirects (`_redirects`,
      `redirects.json`, meta-refresh stubs), site files (`sitemap.xml`,
      `robots.txt`, `404.html`), site metadata (title template, share
      tags from the site block, absolute og:image and canonical), drafts
      and assets, layout assembly, the `design-site` binary crate, the
      `package.sh` step, and T-5.
    - Tests: T-2 partial (one page per route and the BR-7 swap; no
      sitemap, robots, redirects, 404 or draft check), T-3 partial (each
      route's text and no `<script`; nav links wait for layout
      assembly), T-4's integration half partial (`lang` and title only;
      share tags wait for the site block), T-13 in place as an ignored,
      measured test (its time goes in the WP report), T-15 partial (the
      route title is escaped; body text waits for the format-3 page
      source), T-5 not started.
- **WP-7 Framework head tags and document options**. Size S–M, 1.5 days.
  - Implements: API-7.
  - Owns:
    - `crates/runtime/shared/src/page_meta.rs`;
    - `crates/backend/ssr/src/lib.rs` (`render_document_with`,
      `DocumentOptions`, the new tags);
    - `crates/backend/web/src/page_meta.rs`;
    - `docs/ssr.md` (head section).
  - Depends on: none.
  - Done when:
    - T-4's unit half passes;
    - a web-backend unit test sets and clears each new tag on navigation;
    - existing SSR and web tests pass;
    - `cargo check` passes for every crate constructing `PageMetadata`.
  - Notes: first grep every `PageMetadata {` literal. If one lacks
    `..Default::default()`, stop and report.
  - **Status (0.3.1): done in 0d71ad2b8, not pushed.** T-4's unit half
    passes. Deviation, approved by the manager for runtime-server parity
    (AGENTS.md §7): the WP also carried the new head fields over the dev
    wire (`WirePageMetadata` in `crates/dev/wire`, the conversions in
    `crates/dev/server` and `crates/dev/client`) as optional fields, so
    older peers still decode. That is additive and outside the WP's
    Owns list. The dev-client `PageMetadata` literal now uses
    `..Default::default()`.
- **WP-8 design-mcp tools: `design_publish`, `design_asset`, site
  `design_new`, recipes**. Size M, 3–4 days.
  - Implements: API-1, API-2, API-8, the tool half of API-6, BR-6, UC-1,
    UC-4, UC-5 and UC-7.
  - Owns:
    - `crates/design/mcp/src/service.rs` (tool definitions and handlers);
    - new `crates/design/mcp/src/publish.rs` and
      `crates/design/mcp/src/assets.rs` (the import rules module API-11
      reuses);
    - `crates/design/mcp/src/main.rs` (the `publish` subcommand);
    - recipe twins under `crates/mcp/design-server/content/recipes/` and
      their checked models: the site recipes and their `_primitives`
      twins.
  - Depends on: WP-6, WP-21 (the primitives twins need `link`).
  - Done when: T-12, T-14 and T-7's publish half pass. The fixture
    `recipes` test covers the new recipes. Existing design-mcp tests pass.
  - Notes:
    - Locate `design-site` beside the executable under `preview/<kit>/`.
    - Keep one long-lived child per project, like the project host.
    - The recipes compose nav bar, hero, footer and so on from
      idea-ui-layout and idea-ui (D-10). The `_primitives` twins use only
      primitives and model sheets.
- **WP-9 Live preview and design_preview for sites**. Size M, 3–4 days.
  - Implements: API-4, API-5, BR-4 in the preview, UC-4 (preview), UC-6,
    UI-1 and UI-2.
  - Owns:
    - `crates/design/mcp/src/live.rs` and `browser.rs`;
    - the app assembly in `crates/design/preview/src/web.rs`;
    - `crates/design/preview/stage.py`;
    - `crates/design/model/src/stock.rs:302-308` (the image placeholder);
    - the site parts of `crates/design/studio/`.
  - Depends on: WP-1 and WP-18. `/published/` needs WP-8, and T-10 needs
    WP-6.
  - Done when: T-9, T-10, T-11 and T-22's live half pass. Studio
    behaviour matches UI-1 and UI-2. Existing live and studio tests pass.
  - Notes:
    - About 1 day of this WP is layout assembly and live patching of
      prefixed ids.
    - The artifact-tool phase 2 worker may be editing `studio/` and
      `live.rs`. Check `git log` on those paths first, and coordinate
      through the manager.
- **WP-10 Site guide and docs**. Size S, 1–1.5 days.
  - Implements: §2 for the phase.
  - Owns:
    - a new design_guide skill `site`, in model terms with this MCP's
      tool names (layout component, Band, model sheets, publishing, the
      idea-ui-free route);
    - `crates/design/README.md` sections "Sites", "Layout components",
      "Model sheets" and "Publishing";
    - CHANGELOG entries.
  - Depends on: WP-8.
  - Done when: the fixture `guide` test passes, and the skill's example
    ops apply cleanly to the fixture site.
- **WP-11 Section recipes visual check**. Size S, 1 day.
  - Implements: UC-2 acceptance.
  - Owns: the site recipe models (fixes found while checking).
  - Depends on: WP-8.
  - Done when:
    - each section recipe and twin previews at 390 and 1280 with no text
      narrower than 120 px;
    - the band backgrounds span the width;
    - `design_check` is clean apart from documented warnings.
    Attach the PNGs to the WP report.
- **WP-12 The Rust path: codegen for sites and layout components**. Size
  M, 3–4 days.
  - Implements: UC-8, BR-13 (Rust side), DB-6's generated form, T-21.
  - Owns: `crates/design/codegen/src/{app.rs,frame.rs}` and a new
    `crates/design/codegen/src/component.rs`, plus the theme emission
    described in the notes.
  - Depends on: WP-18, WP-22.
  - Done when:
    - generating the fixture site into a scratch crate under `/tmp`
      compiles (`check=true`);
    - T-21 passes.
  - Notes:
    - Site frame: a swap navigator with no chrome, wrapped once in the
      layout component (`SiteLayout(page = <navigator outlet>)`), with
      `set_page_metadata` per route. Each route's layout override picks
      its own wrapper.
    - The Rust path writes its site files through
      `design_model::site::files` after `idealyst build --ssg` (BR-13).
      In phase 1 that is a small post-step the test runs; P2-0 puts it
      inside `design_publish`.
    - Emit `src/design/brand.rs` from the model theme only when the
      project has no `src/brand.rs`. Never overwrite it.
    - Probe builds go under `/tmp` and are deleted after.
- **WP-18 Layout component in the model**. Size M, 3 days.
  - Implements: DB-6 and T-22's model half.
  - Owns:
    - `crates/design/model/src/{model.rs,check.rs}` (outlet node kind,
      `outlets`, reserved keys);
    - new `crates/design/model/src/component.rs` (`instantiate`);
    - `crates/design/model/src/ops.rs` (`set_file outlets`; insert of
      outlet nodes).
  - Depends on: WP-1 (same files).
  - Done when: T-22's unit half passes. Existing design-model tests pass.
  - Notes:
    - Prefixing must cover `if`, `for`, `code` and region nodes, state ids,
      handler ids and `read`/`bind`/`handler` references inside the
      component, so a prefixed tree checks on its own.
    - Fill trees keep their ids.
    - Keep `instantiate` general (key, any number of outlets): section
      2.3's instance nodes will call it unchanged.
- **WP-23 Studio image upload**. Size M, 3–4 days (route about 1 day,
  panel 2–3 days).
  - Implements: API-11, UC-11, UI-4, BR-15, T-23.
  - Owns: `crates/design/mcp/src/live.rs` (the upload route and assets
    event only), and the assets panel in `crates/design/studio/`.
  - Depends on: WP-8 (the import module), WP-9 (same files: land WP-9
    first), and UI-4.
  - Done when: T-23 passes. The panel matches UI-4. Existing studio tests
    pass.
  - Notes:
    - The token goes in the studio page's HTML at serve time. Reject
      uploads whose `Origin` header is present and not the server's own,
      as a second guard.
    - Panel text is all replaceable (§9).

**Track B: the SDK set (#3833)**

- **WP-13 `sdks` field, check and auto-add**. Size S, 1 day.
  - Implements: DB-5 (field, `SDK_CRATES`, `Tier::Sdk`), BR-10, the
    `design_edit` half of API-10, and the model side of UC-9.
  - Owns: `crates/design/model/src/{model.rs,vocab.rs,check.rs,ops.rs}`,
    and the edit result line in `crates/design/mcp/src/service.rs`.
  - Depends on: WP-21 (end of the design-model chain).
  - Done when: T-16 passes. Existing design-model and design-mcp tests
    pass.
  - Notes: a component path's SDK is the crate before `::`, with `_`
    mapped back to `-` (`rich_text::…` → `rich-text`). An app's set
    includes its layout components' sets.
- **WP-14 SDK component audit and surfaces**. Size M, 2–3 days.
  - Implements: the vocabulary half of API-9, and DB-5's set
    confirmation.
  - Owns: the component files of the SDKs in the set under
    `crates/sdk/client/<sdk>/src/` (only to add or adjust `#[component]`
    surfaces and preview entries), and a new "SDK set" table in
    `crates/design/README.md`.
  - Depends on: none.
  - Done when:
    - every SDK in the set has at least one `#[component]` whose props are
      all model-expressible, with data props marked `sample`;
    - the audit table records, per SDK: its components, which props are
      sample data, whether it draws complete HTML over SSR (a
      `backend_ssr` unit test), whether it draws with idea-ui absent, and
      its brotli wasm size;
    - each SDK's own tests pass.
  - Notes:
    - charts, table, markdown, codeblock, svg, qr, maps and video define
      `#[component]`s; check their prop types against the model values.
    - rich-text and pdf define none: write a thin component over the
      existing API. pdf renders through a canvas Scene, so its SSR row
      will likely say script-only. Ask the manager before designing new
      API surface.
    - An SDK that needs idea-ui to draw breaks BR-12 for that SDK: record
      it, and don't fix it in this WP.
- **WP-15 Stock preview and site host link the SDK set**. Size S–M, 1–2
  days.
  - Implements: the preview and host half of API-9, BR-11, and the
    preview side of UC-9.
  - Owns: `crates/design/preview/Cargo.toml` and its registration file
    (not `web.rs`'s assembly), `crates/design/site-host/Cargo.toml`, and
    the stock vocabulary step of `package.sh`.
  - Depends on: WP-6, WP-13, WP-14.
  - Done when: T-17 passes. The stock vocabulary lists SDK components with
    `tier: "sdk"`. Fixture `recipes` and preview tests pass.
  - Notes:
    - Reference every SDK crate (`use charts as _;`), as `host_main` does
      for the kit (`crates/design/mcp/src/project.rs`).
    - SDKs the audit marks script-only go on WP-1's constant.
- **WP-16 Release packaging and lazy SDK chunks**. Size M, 2 days.
  - Implements: T-18, and the size half of API-9.
  - Owns: `crates/design/preview/package.sh` (release profile) and the
    renderer's lazy wrappers.
  - Depends on: WP-15.
  - Done when: T-18 passes, or the report explains the miss with
    measurements. The packaged-app tests (`cargo test -p design-mcp --
    --ignored`) pass against the release package.
  - Notes: measure release before splitting; the 21 MB is a debug build.
    Read `crates/tools/wasm-split/README.md`. Debug-stats off (§6).
- **WP-17 Sample data and codegen**. Size S–M, 1–1.5 days.
  - Implements: the codegen half of API-10, T-19, and DB-5's sample data.
  - Owns: `crates/design/codegen/src/lib.rs` (sample-prop slots, SDK
    imports) and the generate path's dependency lines in `service.rs`.
  - Depends on: WP-12, WP-13, WP-14.
  - Done when: T-19 passes. Existing codegen and fixture tests pass.
  - Notes: copy the slot-stub pattern (`service.rs:1018-1035`: stubs are
    written once and never overwritten). Site behaviour waits on Q-11.

**Track C: no idea-ui required (D-14)**

- **WP-19 Model sheets in the model**. Size S–M, 2 days.
  - Implements: DB-7 (format and checks), BR-16 (model side), and
    API-12's `kind:"style"`.
  - Owns: `crates/design/model/src/{model.rs,check.rs,value.rs}`, new
    `crates/design/model/src/sheets.rs`, and the vocabulary handler in
    `crates/design/mcp/src/service.rs` for `kind:"style"`.
  - Depends on: WP-18 (same files).
  - Done when:
    - unit tests cover every DB-7 error and warning;
    - a sheet round-trips byte-equal;
    - existing fixtures save byte-identical;
    - a regression test named `regression_stock_primitive_sheet_unknown_project_sheet`
      reproduces the live-test model (view, image, text with
      `{"sheet": …}` in stock mode), shows the old message before the
      fix, and shows the new message and no "outside kit" listing after.
  - Size check: model sheets as a whole are WP-19 (2 days), WP-20 (3
    days) and WP-22 (2–3 days), about 7–8 implementer-days.
  - Notes:
    - Value kinds per property come from the vocabulary's
      `style_properties` table (`vocab.rs:151`). If that table lacks the
      kind, extend the host's vocabulary build to record it, and say so
      in the report.
    - `{"percent": n}` and `{"vh": n}` are new `Value` variants, valid
      only inside model sheets.
    - Fix the live-test errors:
      - In stock mode, a `{"sheet": …}` style on a primitive answers
        "project sheets need --project-host; declare the style in this
        model's `sheets` and use {"model_sheet": name}". It no longer
        answers "unknown project sheet".
      - `design_check`'s list of nodes outside the kit no longer lists
        primitives styled by model sheets, or unstyled primitives: they
        are their own tier, reported as "primitives". Only `code` nodes
        and project components stay "outside the kit".
    - The property set must include what UC-12's primitives hero needs:
      `position`, `top`/`right`/`bottom`/`left`, `z_index`, `opacity`,
      `object_fit` and `object_position` (the last once WP-25 lands).
- **WP-20 Model-sheet rendering**. Size M, 3 days.
  - Implements: DB-7's lowering, BR-16 (render side), T-24, and BR-3 for
    primitives.
  - Owns: new `crates/design/live/src/sheets.rs`, and the style handling
    for primitives in `crates/design/live/src/walk.rs`.
  - Depends on: WP-19.
  - Done when: T-24 passes. A stock preview of a primitives fixture
    draws sheet colours (checked in WP-24). Existing design-live tests
    pass.
  - Notes:
    - Build a runtime `StyleSheet` per model sheet with the builder
      (`component_styles.rs:225-275`): base, `state(...)` for the three
      states, `breakpoint(...)` for `sm`–`xl`, with values resolved from
      tokens through the installed theme.
    - First prove with a unit test that a runtime-built sheet's breakpoint
      arms reach SSR head CSS as `@media`. If they don't, stop and report:
      it is a framework gap, and the spec changes before you go on.
    - One walker serves the stock wasm preview and the native hosts, so
      this lands in both.
- **WP-21 `link` primitive and the primitives scaffold**. Size S–M, 2
  days.
  - Implements: DB-8, DB-2's `primitives` scaffold, API-12's primitive
    entry.
  - Owns: `crates/design/model/src/{check.rs,scaffold.rs}` (the
    primitives arm), `crates/design/live/src/walk.rs` (the link
    primitive only; sequence after WP-20), and
    `crates/design/codegen/src/lib.rs` (link emission only).
  - Depends on: WP-19 and WP-20 (same files).
  - Done when:
    - unit tests show `link` checks, renders `<a href>` over SSR (same
      tab for `/` and `#`; new tab for `https://`; `{"route": id}`
      resolved in a site), and generates the matching `link` /
      `external_link` call;
    - `design_new layout:"primitives"` writes a screen that checks clean.
- **WP-22 Codegen for model sheets and kit-free models**. Size M, 2–3
  days.
  - Implements: DB-7's generated form, BR-16 (codegen side), BR-12's
    codegen half, and API-10's "no idea-ui import" rule.
  - Owns: new `crates/design/codegen/src/sheets.rs`, and the import
    collection in `crates/design/codegen/src/lib.rs` (sequence with WP-21
    and WP-17, which touch the same file).
  - Depends on: WP-21.
  - Done when: T-20(d) passes on the WP-24 fixture, or on a minimal
    primitives screen if WP-24 isn't there yet. Existing codegen tests
    pass.
  - Notes:
    - Emit one `stylesheet!` per model sheet over the token vocabulary
      its tokens belong to, with `state` and `breakpoint` blocks.
    - Imports are collected from what the tree uses, so a kit-free model
      names no idea-ui crate.
    - The theme check (`theme-only`) must pass on the emitted sheets.
- **WP-24 A site without idea-ui, end to end**. Size S, 1–1.5 days.
  - Implements: T-20, UC-10, UC-12's primitives form, BR-12's
    acceptance, and T-25's primitives half.
  - Owns: the `landing_site_primitives` fixture under
    `crates/design/fixture/design/site_primitives/` (new) and its test
    file.
  - Depends on: WP-6, WP-12, WP-20 and WP-15 (the chart; if WP-15 isn't
    in, drop the chart and add it when it lands).
  - Done when: T-20 (a)–(d) and T-25's primitives half pass. The fixture
    home page opens with a background-image hero.

- **WP-25 Framework `object_position` style**. Size M, 2–3 days.
  - Implements: the position half of UC-12 on every backend (§7), and
    T-25's framework half.
  - Owns:
    - `crates/runtime/shared/src/style.rs` (an `object_position:
      Option<ObjectPosition>` field and its enum: center, top, bottom,
      left, right, and the four corners);
    - its CSS lowering in the shared CSS path (web and SSR);
    - each native backend's image content alignment;
    - `docs/image-src.md`.
  - Depends on: none.
  - Done when:
    - unit tests on the CSS lowering pass;
    - per-backend unit tests map each value to the platform's alignment
      (UIImageView content mode or a layer `contentsRect`, Android
      `ImageView` matrix, AppKit, GPU);
    - existing style tests pass.
  - Notes:
    - It must look the same everywhere: cover with `top` keeps the top
      edge on every backend (§7, §5).
    - Platform runs (simulators, emulators) need Nicho's go per the house
      rules. Without it, cover each backend with the closest unit or
      snapshot test, and say so in the report (§8).
    - Add `object_position` to the vocabulary's `style_properties` so
      model sheets get it (DB-7).
  - **Status (0.3.1): done in 9a77992e6, not pushed.** T-25's framework
    half passes. Deviation from the Done-when list: UIImageView content
    modes and a layer `contentsRect` can't do contain or cover together
    with a position (a content mode scales or aligns, not both, and
    `contentsRect` only crops). So one shared function,
    `object_fit_rect`, computes the rect the bitmap draws into, and every
    backend draws at that rect. A centred image keeps each platform's
    existing fit path; off centre, macOS uses a content sublayer, iOS a
    content subview, Android a `ScaleType.MATRIX` matrix and GTK a
    wrapping paintable, while GPU and Windows draw into the rect.
    Per-backend unit tests cover each backend's policy (Android
    `image_policy.rs`, iOS `image_position_policy.rs`, Linux, Windows,
    the GPU renderer, and macOS `tests/object_position.rs`). The dev wire
    carries the field as well.

**Phase 1 size.** Track A is about 34–42 implementer-days (including
WP-25 and the larger WP-5), track B about 7–10 and track C about 10–12. With three implementers on the tracks in
parallel, the design-model chain (WP-1 → WP-18 → WP-19 → WP-21 → WP-13,
about 10–11 days) and WP-6 are the critical path.

## 9 Decisions and questions

- **D-1** Phase 1 publishes static HTML rendered directly from the models
  by a prebuilt stock host.
  - Why: the render path exists (`host/src/render.rs`), takes
    milliseconds per page, and needs no toolchain.
  - By: author. Confirmed by D-7.
- **D-2** A site is an app with `navigator:"site"`.
  - Why: routes, path checks, `navigate` by route id, the route picker and
    app assembly already exist for apps.
  - By: author.
- **D-3** Width behaviour on site pages is CSS only (BR-3).
  - Why: SSR renders at a fixed 1280x800 (`lib.rs:1007`).
  - By: author. The script half is settled by D-8.
- ~~**D-4** Header and footer are component-model references.~~ Removed
  in 0.2.0 by D-9.
- **D-5** Local assets live in the project's `assets/` and are referenced
  as `/assets/<name>`.
  - Why: the web build already stages `assets/`
    (`crates/tools/build/web/src/lib.rs:2563`), so the Rust path finds
    the same files at the same URLs.
  - By: author.
- **D-6** One fixed SDK set for every model, with no per-project tiers.
  Each model declares the SDKs it uses in `sdks`.
  - Why: Nicho, relayed by the manager on 2026-12-21: "The preview bundle
    includes every base idealyst SDK that draws UI, as one fixed set with
    no per-project tiers." This replaces #3833's original per-project
    tiers.
  - By: Nicho.
- **D-7** Both publish paths are supported.
  - The static path is phase 1.
  - The Rust path (codegen + `idealyst build --ssg`) is a planned route.
    It compiles in phase 1 (WP-12), becomes a publish mode in P2-0, and
    is where actions and wasm come in.
  - Both read the same files (BR-13).
  - By: Nicho, relayed by the manager: "Both ideally. Eventually it will
    need to support Rust because we will be supporting actions and such
    that require actual wasm."
- **D-8** Script on published pages is required, but not in phase 1.
  Phase 1 stays static; P2-1 keeps options (a), (b) and (c); BR-14 keeps
  them open.
  - By: Nicho: "Not immediately but we will need it sometime."
- **D-9** A layout component, defined once, wraps every page through an
  outlet. It is the first piece of componentification, built on one
  general `instantiate` (DB-6, section 2.3). It replaces the header and
  footer references (D-4, DB-3).
  - By: Nicho: "This goes into componentification: we should be able to
    define a layout component that loads on each screen."
- **D-10** No idea-ui-site crate.
  - Sites build from idea-ui-layout plus the layout component.
    idea-ui-layout gains only what it truly lacks for sites (`Band`,
    WP-5).
  - Hero, nav bar, footer and other sections are compositions, offered as
    recipes.
  - By: Nicho: "What do we need this for? idea-ui-layout handles broad
    layout decisions that the site builder can implement, if we want
    anything else that's probably outside of the scope of this project."
- **D-11** Images are supported from project assets and from `https://`
  URLs. The studio uploads images into `assets/` and shows them.
  - The CSP allows `'self'` and `https:`.
  - Publish keeps remote URLs, with a warning.
  - By: Nicho: "Yes image support is necessary, the preview tool should
    support uploading images and showing them back."
- **D-12** Internal-path Links open in the same tab, and Buttons can link.
  It ships as a minor release, with the behaviour change documented.
  - By: Nicho: "Yes links are necessary." Minor per the manager.
- **D-13** The SDK set drops `menu` (the OS menu bar) and `datetime`
  (wall-clock time and time zones), since neither draws UI in a page.
  - By: Nicho, through the manager.
  - The author also dropped `toolbar` by the same test: it is window
    chrome (NSToolbar, GTK header bar, Win32 toolbar) and draws nothing on
    web or phones (`crates/sdk/client/toolbar/src/lib.rs:1-12`). Flagged
    to the manager.
- **D-14** The design tool must not assume idea-ui. A model of primitives,
  model sheets and SDK components works in palette, vocabulary, preview,
  publish and codegen (BR-12, track C).
  - By: Nicho: "We don't want to force idea-ui, but we should support the
    underlying crates so people can make their own implementations."
- **D-15** Phase 1 supports a section with a background image (fit and
  position), a scrim, and content layered on top:
  - on idea-ui-layout's Band (WP-5);
  - for primitives through model sheets (WP-19, WP-24);
  - with a framework `object_position` style (WP-25).
  There is no new crate.
  - By: Nicho, from his live test of a real marketing page (Moran
    Group), relayed by the manager on 2026-12-21.
- **D-16** Model sheets take theme tokens, choices, unitless numbers,
  percentages and (for heights only) `vh`. They take no raw pixels or
  colours.
  - Why: the model's standing rule that a design stays on the theme.
  - By: author, pending Q-14.
- ~~**Q-1** Publish path.~~ Answered by D-7.
- ~~**Q-2** Script on published pages.~~ Answered by D-8.
- ~~**Q-3** Site chrome shape.~~ Answered by D-9.
- ~~**Q-4** Where site components live.~~ Answered by D-10.
- **Q-5** Deploy targets for phase 3, in order. Candidates: Cloudflare
  Pages, Netlify, GitHub Pages, S3+CloudFront (a reference script exists),
  or idealyst-hosted.
  - Owner: Nicho. Blocks: P3-1 only.
- **Q-6** Where form submissions go (phase 2 MVP):
  - (a) a third-party form endpoint (Formspree, Basin, Netlify Forms);
  - (b) an idealyst-hosted collector;
  - (c) the user's own `#[server]` function, through the Rust path (P2-0).
  - Owner: Nicho. Blocks: P2-2.
- **Q-7** Web fonts: self-hosted only (font files downloaded into
  `assets/fonts/`), or also Google Fonts links (third-party requests on
  every page view)?
  - Owner: Nicho. Blocks: P2-3.
- ~~**Q-8** Remote image URLs.~~ Answered by D-11.
- ~~**Q-9** Link behaviour change.~~ Answered by D-12.
- **Q-10** Output location and git: `dist/site/` ignored by default, or
  committed (some hosts deploy from the repo)?
  - Owner: Nicho. Blocks: WP-8's default only.
- **Q-11** Sample data on sites. On an app, chart and table data is
  sample data that codegen turns into a slot. On a published site, the
  same data is the content. The proposal: publish uses it as is, and only
  codegen for apps makes slots. Is that right, or should site data be
  marked separately?
  - Owner: Nicho. Blocks: WP-17's site behaviour only.
- ~~**Q-12** SDK set membership.~~ Answered by D-13.
- **Q-13** Tokens in idea-ui-free models. Model sheets use the stock
  package's token vocabularies (idea-theme's `IdeaThemeRef` and
  `LayoutTheme`). idea-theme draws nothing, so this doesn't force idea-ui.
  Is that enough for "make their own implementations", or should a model
  later be able to declare its own token set?
  - Owner: Nicho. Blocks: nothing in phase 1. The answer shapes a later
    `theme.tokens` extension.

- **Q-14** Raw values in model sheets. Should a model sheet accept raw
  pixel lengths or colours in some cases? For example, a hero
  `min_height` of 640 px, or a brand colour the theme doesn't have.
  - Recommendation: no. Add theme tokens instead: a site can set any
    catalog token in its `theme`, and `vh` covers screen-tall sections.
  - If yes, allow `{"px": n}` only for sizes, behind a check warning
    (`raw-value`), so `design_check` can list every escape.
  - Owner: Nicho. Blocks: nothing. WP-19 builds the no-raw form; a yes
    adds one value variant later.

**Overlap with artifact-tool phase 2** (`design-playground/ARTIFACT-TOOL.md`):
- **Item 6, comments and references.** This is how a person points at a
  section. Clicks inside the layout must resolve to the layout file
  through the `layout/` prefix (UI-1). The upload panel's reference chip
  (UI-4) uses the same reference style.
- **Item 7, history.** P3-2 releases share its snapshot store and format.
- **Item 9, check panel.** It shows the site and publish checks if it
  lists `design_check` results for the open app.
- **Item 10, code tab.** For a site, a "published HTML" view may be more
  useful than Rust; consider showing either.
- **"Later" item 11** (a static HTML export) is `design_publish`; build it
  once, here.
- **"Later" item 12** (brand switch) is P2-8.
- **Shared files.** WP-9, WP-23 and the phase 2 worker all touch
  `studio/` and `mcp/src/live.rs`; sequence them through the manager.

## 10 Alternatives considered

- **Screenshot or DOM capture from the stock wasm previewer in Chromium:**
  - it gives HTML with no hydration anchors and styles trapped in the
    CSSOM;
  - it needs a browser at publish time;
  - the SSR backend already produces the right document.
- **App navigators with a "hide chrome" flag:** AppFrame and AppShell
  decide layout in code from the breakpoint, so static HTML would be
  desktop-only (D-3).
- **Header and footer references (0.1.0):** narrower than a layout
  component, and a dead end for componentification. Replaced by D-9.
- **An idea-ui-site crate of site components (0.1.0):** rejected by
  Nicho (D-10). Compositions as recipes keep the kit small and leave room
  for authors' own components.
- **Inline style rules on each primitive node:** simpler than named model
  sheets, but every repeated style is copied, and states and breakpoints
  get verbose per node. Named sheets match how `stylesheet!` is written,
  so codegen maps one to one.
- **Raw pixel and colour values in model sheets:** would make kit-free
  styling easier, but breaks the model's "stays on the theme" rule.
  Tokens plus percent cover phase 1; Q-13 covers custom token sets.
- **Per-breakpoint values on every kit prop now:** prop values are
  reactive Rust values. Lowering them per breakpoint means reading the
  breakpoint in code, which breaks in static HTML. They wait for P2-4,
  limited to props a component can lower to CSS.
- **`repeat(auto-fit, minmax(...))` grids:** `TrackSize` has no `repeat`
  form (`crates/runtime/shared/src/style.rs:594-616`), so it would be a
  cross-backend style addition. Breakpoint columns cover phase 1.

## Changelog

- 0.1.0 2026-12-21: first draft. It includes LumiTask #3833 as phase 1
  track B, at the manager's request.
- 0.2.0 2026-12-21: Nicho's answers to Q-1, Q-2, Q-3, Q-4, Q-8, Q-9 and
  Q-12, relayed by the manager, recorded as D-7 to D-14.
  - Added: the layout component (DB-6, WP-18); model sheets, the `link`
    primitive and track C (DB-7, DB-8, WP-19 to WP-22, WP-24); the studio
    upload route (API-11, WP-23); BR-12 to BR-15, UC-10, UC-11, UI-4 and
    T-20 to T-24.
  - Changed: WP-5 shrank to idea-ui-layout `Band`; WP-12 became the
    supported Rust path.
  - Removed: DB-3 and D-4 (header and footer references). The SDK set
    drops menu, datetime and toolbar.
- 0.3.0 2026-12-21: background-image sections from Nicho's live test
  (D-15):
  - Band gains a background image, scrim and layering (WP-5 grows to
    3–4 days);
  - new WP-25 (framework `object_position`), UC-12 and T-25;
  - model-sheet properties for layering.
  - From the live test: DB-7 now records why model sheets exist, the `vh`
    value, and the fixed stock-mode error and outside-kit listing
    (WP-19, with a regression test); D-16 and Q-14 cover raw values.
- 0.3.1 2026-12-22: bookkeeping for landed work; no scope change.
  - WP-7 done (0d71ad2b8), with the head fields also carried over the
    dev wire (`WirePageMetadata`, dev-server, dev-client), additive and
    approved by the manager for runtime-server parity (§7).
  - WP-25 done (9a77992e6). `contentsRect` and UIImageView modes can't do
    contain or cover with a position, so every backend draws at a rect
    from one shared function, and native takes its own path only when
    the position isn't centre.
  - WP-6 split: the skeleton landed (2f23568c4): `export_site`, the
    per-route render (format 2, behind a `PageSource` seam), BR-7's swap
    and the report. Redirects, site files, site metadata, drafts and
    assets, layout assembly, the `design-site` binary, `package.sh` and
    T-5 remain, waiting on WP-1, WP-2, WP-18 and WP-20 or their
    replacements in [3868-design-primitives.md](3868-design-primitives.md).
    T-2, T-3, T-4 (integration) and T-15 are partial; T-13 is in place.
  - The architecture spec supersedes this spec's model parts (header
    link); its D-11 supersedes D-16 and Q-14 here.
