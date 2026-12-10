# Proposal: idealyst.io as a promotional site, docs.idealyst.io, and finished idea-ui docs

LumiTask #2846. Nicho, 2026-12-10:

> It's dated and doesn't have many of the fixes, and honestly sucks at the
> promotional side of things. I'd like to revamp it, provide a clear
> philosophy, nicer animations/graphics that explain how things work, and more
> a broader focus on promoting it over justifying decisions. Documentation
> should come as a separate docs.idealyst.io site, and in the same pass we
> should try to release idea-ui docs in a similarly completed state.

This proposal splits the work into three sites' worth of content on two
domains:

- **idealyst.io** sells the framework. It states what idealyst is for, shows
  it working with animations that are themselves idealyst apps, and sends
  people to install it.
- **docs.idealyst.io** teaches and documents it. It is generated from the
  sources that already exist (the course, the MCP guides, the catalog, the
  architecture docs), so the docs and the agents' docs stay one text.
- **idea-ui's reference** moves under docs.idealyst.io and is brought to
  "finished": every exported component has a page, every page has the same
  parts, and the props come from the catalog.

All three stay idealyst apps. That is the strongest promotional fact we have.

> **Status: proposal.** Nothing here is built. It was written after reading
> `websites/website`, `websites/docs`, `websites/tutorial`,
> `websites/idea-ui-docs*`, `crates/tools/docs-app`, `crates/mcp/catalog/guides`,
> `crates/mcp/design-server`, `docs/*.md`, `crates/ui/*`,
> `websites/website/scripts/export-static.sh`, `scripts/provision-registry.sh`
> and the live idealyst.io distribution (read-only). The framework it
> describes is release `ce809a9aa` (2026-12-10). The brand, the domains and the
> public direction are Nicho's decisions; §10 lists them as open questions, each
> with a recommendation.

---

## 1. What exists today

### 1.1 The four sites in the repo

| Crate | What it is | State |
|---|---|---|
| `websites/website` | idealyst.io. 33 routes in a docs-style sidebar: Features (8 pages), Instructions (8), Reference (8), plus `/targets` and seven `/comparisons/*` pages. A live `Simulator` on the home page runs `examples/welcome` through the wgpu renderer inside an iOS or Android skin. SSR/SSG-capable, with a byte-exact SSG golden test (`tests/ssg_parity.rs`). | Code is current with the framework. The **live** site is not: CloudFront serves an S3 object last modified **2026-05-30**, so idealyst.io shows the framework as it was six months and many releases ago. |
| `websites/docs` | An older docs site, written with the `docs!` macro (`websites/docs-macro`): 30 hand-written pages (concepts, reference, tools, backends, advanced). | Never deployed. Kept compiling through refactors; its content overlaps the course, the guides and `docs/*.md`. |
| `websites/tutorial` | "The Idealyst Course": 13 chapters, 59 lessons (36 done, 3 to expand, 20 planned). Lessons pair prose with a workspace: a `Fiddle` (editor + live web preview, compiled by the `examples/fiddle` server running `idealyst build --web`) or a `Terminal` walkthrough. | Never deployed. The fiddle needs a compile server, which has no hosting. |
| `websites/idea-ui-docs` | The idea-ui component reference: 50 pages from one `CATALOG` table, 14 marked Detailed and 36 Preview. Light/Dark/Cyber theme toggle, per-page lazy chunks, a web-vs-native layout parity test (`tests/parity.rs`). Two siblings: `idea-ui-docs-branded` (the same app restyled as "Ink" from one boot hook) and `idea-ui-docs-gpu` (the same app on the wgpu backend in a desktop window). | Never deployed. |

### 1.2 The doc sources outside `websites/`

| Source | Audience today | Notes |
|---|---|---|
| `docs/*.md` (≈50 files) | contributors | Architecture (`ui-layer`, `primitives`, `reactivity`, `backend`, `registry`, `robot`, `hot-reload`, …), plus plans, inventories and baselines that are working papers, not documentation. |
| `crates/mcp/catalog/guides/*.md` (34 files) | agents, through the `idealyst` MCP's `get_docs` | The most current how-to text in the repo: getting started, concepts, reactivity, styling, theming, navigation, layouts, testing, SDKs, server functions, i18n, and a migration guide per release. |
| The catalog + `crates/tools/docs-app` (`idealyst docs`) | anyone running the CLI locally | Renders any project's catalog (components, primitives, utilities, recipes) as a site, with a live preview and one control per prop for every `#[component]`. |
| `crates/mcp/design-server` (`idealyst-design` MCP) | agents | 14 design skills and the recipes, each a module compiled and server-rendered at phone and desktop widths. |

### 1.3 How the site is deployed

By hand. `websites/website/scripts/export-static.sh` runs
`idealyst build --web --release --gzip` and copies the bundle to S3 one MIME
type at a time, then invalidates CloudFront. In the `idealyst` AWS account:

| Domain | Distribution | Origin | Viewer function |
|---|---|---|---|
| idealyst.io | `E30GPUC7HLX309` | `idealyst-static` (S3, ca-central-1) | `idealyst-websiter-spa-router` (**shared with nicho.me**) |
| crates.idealyst.io | `EWTO387ZA9GEV` | `idealyst-crates` | none |
| whiteboard.idealyst.io | `E1JNTHMLO29NOW` | its own bucket | none |

`www.idealyst.io` and `docs.idealyst.io` have no DNS records.
`scripts/provision-registry.sh` is an idempotent script that provisions a
private bucket, certificate, distribution and DNS for `crates.idealyst.io`; it
is the model for provisioning the docs domain.

### 1.4 What the current site gets wrong for its job

- It is a docs site with a landing page. Of 33 routes, about 20 teach or
  document. The sidebar is the navigation, so a first-time visitor lands in a
  manual.
- Much of the copy explains why a choice was made ("Why Rust", seven
  comparison pages, "When not to use Idealyst"). Nicho asked for the
  opposite emphasis.
- There is one moving thing on the page (the Simulator). Nothing shows how a
  tree reaches six toolkits, what a signal update touches, or what the Robot
  does.
- The live copy is six months old, so it misses the GPU renderer, the Robot
  on every platform, hot patching, idea-ui-layout, server functions on
  Lambda, the course, and the design MCP.

---

## 2. The philosophy

This is the text the home page opens with and `/philosophy` expands. It says
what idealyst is for. It does not compare, and it does not defend. It is a
draft for Nicho to rewrite in his own voice (§10, Q1).

> **Idealyst is for building an app once and shipping it everywhere people
> use software.**
>
> You write one tree of components in Rust. Idealyst renders it with each
> platform's own toolkit: UIKit on iPhone, Android views, AppKit on the Mac,
> the DOM in a browser, GTK, Win32, a terminal, or straight to the GPU. The
> app looks and behaves the same everywhere, and it is native everywhere.
>
> Five ideas hold it together:
>
> 1. **One tree, every screen.** The platform is a backend. Your app does not
>    branch on it.
> 2. **Change only what changed.** State lives in signals. When one changes,
>    the text, style or list that reads it updates, and nothing else runs.
> 3. **See it, drive it, test it.** Every running app can be inspected and
>    driven by the Robot: by you, by your tests, and by AI agents, on every
>    platform, the same way.
> 4. **A short loop.** Save a file and the running app changes in place,
>    keeping its state.
> 5. **A small core you can extend.** The framework ships the lowest
>    primitives. Maps, video, payments, your own widgets: each is an
>    extension that registers itself, the same way ours do.
>
> On top sits **idea-ui**, a design system that is yours to restyle: tokens,
> themes and component styles you change once, for the whole app.

What the text leaves out on purpose: performance numbers (the benchmark
embargo still stands, §10 Q6), "no virtual DOM" and every other claim stated
as another framework's weakness, and the Rust question. "Why Rust" becomes one
FAQ answer on the docs site.

---

## 3. idealyst.io: the site map and the story each page tells

A marketing layout, not a docs layout: a top bar (Philosophy, Platforms,
Features, idea-ui, Docs ↗, GitHub ↗, **Get started**), long scrolling pages,
and a footer. On a phone the top bar folds into a menu sheet. Every page ends
with the same two actions: **Get started** and **Read the docs**.

| Route | Page | The story it tells |
|---|---|---|
| `/` | Home | 1. The one-line promise and the hero animation (A1): one tree becoming six apps. 2. The five ideas, each a short block with its own graphic (A2–A5, A7). 3. "Try it": the live welcome app in the Simulator, switchable between phone skins. 4. idea-ui in one screen, with a live theme swap (A6). 5. "Built with idealyst": the apps (§10 Q5). 6. Five commands to a running app on three platforms. |
| `/philosophy` | Philosophy | The full text from §2, with one graphic per idea. The page a reader shares. |
| `/platforms` | Every platform | The backend map (A5): each target, the toolkit it drives, what ships today. Absorbs `/targets` and `/features/cross-platform`. |
| `/features/reactivity` | Reactivity | Signals, derived values, async resources and animation, shown with A2. What a reader can build, with the real syntax. |
| `/features/design` | Design and idea-ui | Tokens, themes, restyles, the layout kit, adaptive screens (A6, A8). Links to the idea-ui reference. |
| `/features/tools` | Tools | The CLI, hot reload (A3), the Robot and the MCP servers (A4), `idealyst test`, the inspector. The agent story lives here. |
| `/features/full-stack` | Full stack | `#[server]` functions (A7), SSR and static export, serverless deploy, OTA updates. Absorbs `/server-functions`, `/features/ssr`, `/code-splitting`. |
| `/features/extend` | Extend it | SDKs (camera, maps, video, payments, …), the scene `Registry`, writing a backend. The SDK gallery as a grid. |
| `/get-started` | Get started | Install, `idealyst new`, `idealyst dev` on web, iOS and Android. Then three doors into docs.idealyst.io: the Course, the Guides, the Reference. Absorbs `/install` and `/quickstart`. |
| `/changelog` | What's new | One entry per release, generated from `CHANGELOG.md` at build time. Shows that the project is alive, which the six-month-old site currently does not. |

Ten pages, against 33 today. Teaching content (`/concepts`, `/reactivity` as
a tutorial, `/styling`, `/navigation`, `/cli`, `/primitives`,
`/architecture`, `/backends`) moves to docs.idealyst.io. The redirect table is
§7.

Copy follows the house style ratified in 2026-07: state the mechanism, show
real syntax, no negatives about other frameworks, no "not X but Y", no
superlative titles, no benchmark numbers.

---

## 4. Animations and graphics

Every graphic is an idealyst component running on the page. None is a video
or a GIF. That is the dogfooding claim made visible: a reader who opens the
inspector finds `ui!` trees, signals and `AnimatedValue`s.

Rules for all of them:

- **Reduced motion.** Each reads `reduce_motion()` (already in the app-state
  surface, and the Robot can hold it) and shows its end state with a step
  control instead of motion.
- **Static first paint.** The sites are SSG'd for crawlers and link
  unfurlers. Each graphic's server render is its meaningful still frame; the
  motion starts after hydration.
- **Honest labels.** Where a graphic replays a script (A3), it says so in a
  caption and links to where the real thing can be tried.
- **Tokens only.** Colours, spacing and type come from the site's theme, so
  the graphics follow light and dark mode and the brand.

| # | Graphic | What it explains | How it is built | Framework pieces | Gaps |
|---|---|---|---|---|---|
| A1 | **One tree, every screen** (home hero) | The core promise: one component tree becomes a phone app, a desktop window, a web page and a terminal UI. | A short `ui!` snippet in a code panel. Its lines highlight in turn while connector lines (drawn with `graphics`) run to four device frames around it. Each frame runs the same small app (a counter or a to-do row); tapping one updates all four, because they share one signal. | `codeblock`, `graphics`, `AnimatedValue` + `stagger`, the website's `Simulator` (`host-wgpu`, `ios-sim`, `android-sim`) | **W1**: no desktop-window or terminal skin for the Simulator (only `ios-sim` and `android-sim` exist). **W2**: several wgpu canvases on one page; each `Simulator` sets up its own GPU surface today, and four at once must be measured before we commit to it. Fallback: one live frame plus three DOM-rendered frames of the same tree. |
| A2 | **Change only what changed** | Fine-grained reactivity: a signal write reaches only the nodes that read it. | A small app beside its own tree diagram. Each diagram node is a component whose own effect pulses it when it re-runs, so the diagram is driven by the real reactive graph, not by a script. Pressing the button pulses the signal, then the one text node that reads it. | `signal`, `effect!`, `memo`, style `Transition`s, `graphics` for edges | None required. **W3** (optional): a kernel flush observer would let the diagram show bindings that ran inside the framework, not only author effects. The course wants the same channel; one design serves both. |
| A3 | **Save, and it's there** | The hot-reload loop: edit, save, the running app changes and keeps its state. | A scripted replay: an editor panel types a change, a "saved" mark appears, the app beside it changes while a counter it holds keeps its value. Captioned as a replay, with a link to the Course's first lesson. | `codeblock`, timers (`scoped` timers), `presence` for the swap | None. Shows no timings (benchmark embargo). |
| A4 | **The Robot** | Any running app can be seen and driven by a test or an agent, on any platform. | Left: an agent transcript ("find the Save button", "tap it", "read the toast"). Right: a live app. Each step highlights the found element, shows its snapshot node, and performs the action on the real app in the page. | `idealyst::robot` in-process (`crates/runtime/vocabulary/src/robot.rs`), `anchored_overlay` for the highlight | **W4**: check that the in-process Robot API can find and act on elements of an app mounted inside the page. If it only speaks over the relay, the graphic needs an in-page entry point. |
| A5 | **The backend map** (`/platforms`) | How the layers fit: author tree → reactive world → scene → the `Host` seam → each backend and the toolkit it drives. | A layered diagram. Choosing a backend shows what one `view`, `text` and `button` become there (`UIView`/`UILabel`/`UIButton`, `<div>`, `NSView`, GTK widgets, wgpu draw calls, terminal cells). On a phone the diagram becomes a vertical list with the same choices. | `graphics` or the `svg` SDK, idea-ui `SegmentedControl`/`Tabs`, `HoverCard` | None. |
| A6 | **Your design system** | idea-ui is restyled once for the whole app. | One idea-ui screen (a settings form and a card) next to a small control panel: theme (light, dark, and the Ink brand from `idea-ui-docs-branded`), corner radius, density. The screen re-themes live. | `idea-theme`, `idea-theme-editor`, `install_theme`, the Ink `brand.rs` | None. |
| A7 | **One function, both sides** | `#[server]` functions: one typed Rust function, called from the client, run on the server. | A client panel and a server panel joined by a wire. Pressing "Save" sends a typed packet along the wire (position driven by an `AnimatedValue` over a curve), the server panel runs the body, and the typed result travels back. | `graphics`, `AnimatedValue`, `codeblock` | None. The page runs a local stand-in for the server and says so. |
| A8 | **Adaptive screens** | One route table, and patterns that change kind with width: push/pop becomes a split view, a sheet becomes a dialog, a drawer becomes a sidebar. | A framed idea-ui-layout app with a drag handle on its right edge. Dragging narrows the frame and the layout changes kind as it crosses each breakpoint. | idea-ui-layout (`AppFrame`, `SplitView`, adaptive overlays), container queries, `press_drag` | **W5**: the layout kit chooses its pattern from the window's breakpoints. A framed demo needs those breakpoints to come from the frame. Needed: a scoped viewport (a subtree whose breakpoint signal follows its own size). |
| A9 | **Reveal on scroll** (all long pages) | Not an explainer: sections and graphics start when they come into view, and stop when they leave. | Each graphic starts its loop when visible and pauses when off-screen (also saves battery). | `on_scroll` + `on_layout` can approximate it per page | **W6**: no "this element is in view" signal. Every backend has the mechanism (IntersectionObserver, `UIScrollView` visible rect, …). A `visible` signal on a view would serve this site and every feed or analytics use. |

Two more needs that are not graphics:

- **W7: client-side page titles.** `set_page_metadata` reaches the SSR
  backend's `<head>`, but the web backend does not yet set `document.title`
  and the meta tags on client navigation (its doc comment says "future"). Both
  sites need correct titles after in-app navigation.
- **W8: site search.** docs.idealyst.io needs a search box. No framework
  change: a build step writes a JSON index of headings and paragraphs, and
  the site searches it in wasm. Listed so it gets built once, as a reusable
  piece (an SDK or an idea-ui-layout block), not twice.

Each W item is filed as an idealyst Feature Request when Nicho approves this
proposal, and the site work that needs it waits on it or takes the named
fallback.

---

## 5. docs.idealyst.io

### 5.1 Site map

| Section | Route | Content | Source (single source of truth) |
|---|---|---|---|
| Home | `/` | Search, then four doors: Learn, Guides, Reference, idea-ui. "New in this release" from the changelog. | — |
| Learn | `/learn/…` | The Course: 13 chapters, numbered lessons, prev/next, "builds on". | `websites/tutorial` (moves in as a section, §5.2) |
| Guides | `/guides/…` | Task-oriented guides: getting started, concepts, components, reactivity (and in depth), styling, theming, design systems, layouts, navigation, media, i18n, lazy loading, server functions, SDKs, charts, testing, backends, external export. | `crates/mcp/catalog/guides/*.md`: the same files the `idealyst` MCP serves through `get_docs` |
| Reference | `/reference/…` | Every primitive, `#[component]`, utility, SDK and recipe in the framework: signature, props with types and defaults, the doc comment, a live preview with one control per prop. | The catalog, rendered by `crates/tools/docs-app` |
| CLI | `/reference/cli/…` | One page per `idealyst` subcommand with its flags. | Generated from the CLI's clap definitions (`idealyst help` output, or clap's own markdown) |
| idea-ui | `/ui/…` | The idea-ui reference (§6). | `websites/idea-ui-docs` |
| How it works | `/internals/…` | Architecture for people extending the framework: the UI layer, primitives, reactivity, the backend seam, the registry, the Robot, hot reload, remote components, OTA. | The architecture files in `docs/*.md` |
| Migrations | `/migrations/…` | One page per release step. | `crates/mcp/catalog/guides/migration-*.md` |
| FAQ | `/faq` | Short answers, including "Why Rust?" and "Is idealyst right for my app?" (what the comparison pages tried to say, without the comparisons). | New, short |

`docs/*.md` working papers stay in the repo and are not published:
`*-plan.md`, `bug-inventory-*`, `runtime-v2-deletion-baseline.md`,
`migrating-to-runtime-v2.md` and `docs/proposals/`. The `internals` section
has an explicit allow-list, so a new working paper is never published by
accident.

### 5.2 How it is generated

docs.idealyst.io is **one idealyst app** (`websites/docs`, rewritten: see
below) that pulls each section from its source at build time:

- **Markdown sections** (Guides, Internals, Migrations) are read with
  `include_str!` from their source files and rendered with the `markdown` SDK.
  A guide is edited in one place and both the MCP and the site change.
  Two things have to be fixed in the markdown path for this: `[[Name]]`
  wiki-links render literally today, and need to resolve to Reference pages;
  and code blocks need `codeblock` highlighting, which recipes already use.
- **Reference** mounts `docs_app` as a section. It is already an rlib with
  previews built from the framework catalog at build time (`build.rs` runs the
  catalog extraction on the host, which survives wasm dead-code elimination).
  The site's frame wraps its pages; docs-app keeps its own sidebar inside the
  section.
- **Learn** brings the Course's `course.rs` chapter table, lessons and shell
  in as a module of the docs app, or keeps `websites/tutorial` as a crate the
  docs app depends on (as `idea-ui-docs-branded` depends on `idea-ui-docs`).
  The second is less churn and is recommended.
- **The fiddle.** A lesson's Fiddle needs the compile server. Until it is
  hosted (§10 Q7), each Fiddle shows its starter code and the result of
  compiling it at build time (the starters already compile as tutorial
  modules, which is the compile gate), with a "Run it locally" command.
  Lessons stay usable without a server.
- **Search** (W8) indexes all sections at build time.
- **Static export.** The whole site is SSG'd (`idealyst build --web --ssg`),
  every route a real HTML file, then hydrated. Crawlers see real pages.

**The existing `websites/docs` crate** (30 hand-written `docs!` pages, never
deployed) is retired. Its pages are checked against the guides first; any
text the guides lack moves into the matching guide, so the MCP gains it too.
The crate name is reused for the new docs app. `websites/docs-macro` goes with
it unless the new app uses it.

### 5.3 Which release it documents

The docs document the **released** framework, not `master`. The build
records the release (`ce809a9aa` today) in the footer, and the deploy runs
after a release. Unreleased work, such as the idea theme surfaces, appears
when it ships. One version is online; older versions are served by the
migration guides (§10 Q9).

---

## 6. idea-ui docs: what "finished" means

### 6.1 The definition

A component page is finished when it has all of these, in this order:

1. **Lead.** One or two sentences on what it is for and when to choose it
   over its neighbours (Select vs RadioGroup vs SegmentedControl).
2. **Playground.** The live component with one control per prop, generated
   from the catalog's preview data (the same machinery as `idealyst docs`),
   not hand-written.
3. **Variants and states.** The matrix of variants × tones × sizes, and the
   interaction states (hover, focus, pressed, disabled, invalid, loading)
   that apply.
4. **Phone and desktop.** The component at a phone width and a desktop
   width, where it changes (a Select becomes a sheet).
5. **Usage.** Copyable code for the common cases, compiled as part of the
   docs build so it cannot rot.
6. **Restyle.** Its style slots and a short `restyle` example, with the Ink
   brand as the worked case.
7. **Accessibility.** Role, keyboard behaviour, what screen readers
   announce, and which labels come from `ui_labels()`.
8. **Design guidance.** The do and don't from the matching `idealyst-design`
   skill, quoted from it, not rewritten.
9. **Props.** The table from the catalog: name, type, default, doc comment.

And the reference as a whole is finished when:

- every exported component of `idea-ui`, `idea-ui-layout` and `idea-ui-nav`
  has a page (or is named on its parent's page, like `MenuItem` on Menu);
- the foundations cover colour, intents, scale, typography, icons (a
  searchable Lucide browser) and the theme editor;
- there is a **Brand your app** guide (the `brand` skill plus `brand.rs`,
  with Ink as the example) and an **Adaptive layouts** guide (the
  `adaptive` skill);
- `tests/parity.rs` passes for every route on web vs macOS and web vs Linux;
- the Detailed/Preview badge is gone, because no page is a preview.

### 6.2 Gap list

**Existing pages still marked Preview (36):** Theme editor, Icon, Image,
Divider, Spacer, Surface, Stack, Grid, Center, Spinner, Skeleton, Progress,
Tag, Chip, IconButton, Link, Avatar, Slider, Field, Textarea, Select,
Autocomplete, SegmentedControl, Calendar, DateInput, TimeInput, Tooltip,
Popover, HoverCard, Collapsible, Toast, Breadcrumbs, Pagination, Menu, List,
Table.

**Existing pages marked Detailed (14)**, which still need the parts no page
has today: the generated playground, props table, phone/desktop pair,
accessibility and design-guidance sections. Overview, Color, Intents,
Spacing & Radius, Typography, Button, Checkbox, Radio, Switch, DatePicker,
Modal, Alert, Tabs, Card.

**idea-ui components with no page of their own.** Each needs a page, or a
section on the parent page named here:

| Component | Where |
|---|---|
| Accordion | own page (with Collapsible) |
| RadioGroup | Radio page |
| GroupToggle | own page |
| DateRangePicker, RangeCalendar | DatePicker and Calendar pages |
| DateTimeInput, DateTimePicker | own page ("Date and time") |
| SubMenu, MenuItem, MenuLabel, MenuSeparator | Menu page |
| ToastHost, ToastCard | Toast page |
| Table parts (`TableRow`, `TableCell`, `TableGroup`, `TablePager`, `TableFooter`, `TableCards`, `ColumnResizeHandle`) | Table page, plus a "Tables on a phone" section for `TableCards` |
| ListItem | List page |

**idea-ui-layout: no pages at all.** A new "Layout kit" group:
`AppFrame`, `Page` + `PageHeader` (header crumbs, back, kept and trailing
regions), `SplitView`, `Flow` (steps), `Toolbar` (+ search, tabs, buttons),
`ActionBar` + `ActionMenu`, `Dialog`, `Sheet` + `DrillSheet`,
`AdaptivePopover`, `ListStates` + `StateMessage`, `StatGrid`, `FieldGrid`,
`LabelValue`, `Section` + `SectionHeading`, `HelpHint`. Its `RULES.md`
becomes the group's overview page.

**idea-ui-nav: no pages.** `AppShell`, `TabBar`, `Drawer`, `StackHeader`,
with the navigation skill's shell choices as the overview.

**Other gaps:** the Lucide icon browser; the Brand and Adaptive guides; the
theme editor page is a Preview; `idea-ui-mail` (email components) is
undocumented (§10 Q12).

### 6.3 How it is built

idea-ui-docs keeps its `CATALOG` table, shell and pages, and is mounted under
`docs.idealyst.io/ui` (§10 Q3). The playground and props table come from the
catalog previews, so the page frame grows a `Playground` and a `Props`
region fed by the component's catalog entry instead of hand-built controls.
The Ink variant becomes a theme choice in the header (Light, Dark, Ink)
rather than a separate app; the GPU variant stays a test target.

---

## 7. Existing pages and URLs

Every current idealyst.io route gets a `301` to its new home. The table
covers the routes in the current code. Because the live site is from
2026-05-30, its route set may differ: before cutover, crawl the live site and
add any route the table lacks.

| Current route | Goes to |
|---|---|
| `/` | `/` |
| `/features` | `/` (the five ideas section) |
| `/features/cross-platform`, `/targets` | `/platforms` |
| `/features/performance` | `/philosophy` |
| `/features/type-safety` | `/philosophy` |
| `/features/ssr`, `/server-functions`, `/code-splitting` | `/features/full-stack` |
| `/features/extensibility` | `/features/extend` |
| `/install`, `/quickstart` | `/get-started` |
| `/cli` | `docs.idealyst.io/reference/cli` |
| `/concepts` | `docs.idealyst.io/guides/concepts` |
| `/reactivity` | `/features/reactivity` |
| `/styling` | `docs.idealyst.io/guides/styling` |
| `/navigation` | `docs.idealyst.io/guides/navigation` |
| `/why-rust` | `docs.idealyst.io/faq` |
| `/demo` | `/` (the "Try it" section) |
| `/primitives` | `docs.idealyst.io/reference` |
| `/idea-ui` | `/features/design` |
| `/architecture`, `/backends` | `docs.idealyst.io/internals` |
| `/agentic` | `/features/tools` |
| `/roadmap` | `/changelog` (§10 Q10) |
| `/further-reading` | `docs.idealyst.io` |
| `/comparisons`, `/comparisons/*` | `docs.idealyst.io/faq` (§10 Q4) |

The redirects live in a **new** CloudFront viewer function for idealyst.io,
next to the rewrite of `/path` to `/path/index.html` that SSG output needs.
The current function, `idealyst-websiter-spa-router`, also serves nicho.me,
so it is left as it is and idealyst.io is moved off it.

Code that goes away with the old pages: the sidebar shell, the seven
comparison pages, `further_reading.rs` (the CLAUDE.md §9.4 cleanup item on #2846 is
resolved by removing the page; if Q10 keeps a reading list, it is written
with `for` inside `ui!`), and the `websites/docs` crate (§5.2).

---

## 8. Hosting, build and deploy

| Domain | Serves | Bucket | Distribution |
|---|---|---|---|
| `idealyst.io` | the promotional site | `idealyst-static` (existing) | `E30GPUC7HLX309` (existing), with the new viewer function |
| `www.idealyst.io` | `301` to `idealyst.io` | — | an alias on the same distribution, plus a DNS record |
| `docs.idealyst.io` | docs, including `/ui` | new, private, Origin Access Control | new; certificate in us-east-1 |

**Build.** Each site: `idealyst build --web --release --ssg --gzip`. Output
is content-hashed (long cache) except the HTML (revalidated). The upload
logic in `export-static.sh` moves to one `scripts/deploy-sites.sh` that
builds and uploads either site. A `scripts/provision-docs-site.sh`, modelled
on `provision-registry.sh` (idempotent: cert, bucket, distribution, DNS),
creates docs.idealyst.io.

**When it deploys.** After each framework release, because the docs document
the release (§5.3). Phase 1 deploys by hand with the script. Phase 4 moves it
to a GitHub Actions job that runs on release tags, with an OIDC role scoped
to the two buckets and invalidations (§10 Q8).

**Checks before a deploy.** The SSG golden test for the promotional site
(regenerated once for the new pages, then frozen again); the idea-ui parity
test; a link check over both sites' SSG output (every internal link resolves,
every redirect target exists); and a Robot screenshot pass of each page at a
phone and a desktop width.

**The fiddle server** (`examples/fiddle`) compiles Rust per request. It is
the one piece with running costs and a security surface (it builds
user-written code). It is out of this proposal's first phases (§10 Q7).

---

## 9. Phases

Docs first: the promotional site can only drop its teaching pages once they
have a home.

| Phase | Delivers | Done when |
|---|---|---|
| 0. Decisions | Nicho's answers to §10; the brand intake (§10 Q2); the W items filed as Feature Requests. | This proposal is approved or amended. |
| 1. docs.idealyst.io | The docs app with Guides, Reference, CLI, Internals, Migrations, FAQ, Learn (static fiddles) and search; the provision and deploy scripts; first manual deploy. `websites/docs` retired. | The site is live at docs.idealyst.io, SSG'd, link-checked, screenshot-checked at phone and desktop widths. |
| 2. idea-ui docs | Every page to the §6.1 definition; the layout-kit and nav groups; the icon browser; the Brand and Adaptive guides; mounted at `/ui`. | No Preview badges; parity tests pass on every route; deployed with the docs. |
| 3. idealyst.io | The ten pages; graphics A1–A9 (each taking its fallback where its W item has not landed); the changelog page. | Deployed to a preview path and reviewed by Nicho before cutover. |
| 4. Cutover | New viewer function with the redirect table; `www`; CI deploy on release tags. | Old URLs redirect (checked from a crawl of the live site); the deploy runs from a tag. |

---

## 10. Open questions for Nicho

Each has a recommendation; the answer decides the work.

1. **The philosophy text (§2).** Use the draft as the base, or write it
   yourself? *Recommendation:* you edit the draft. It is the one piece of the
   site that has to sound like you.

2. **The brand.** Today's site uses the lightbulb logo, Inter, and a yellow
   (`#EFDD74`) on the app icon. Is that the brand? If so: what are the primary
   colour's darker shades (that yellow fails 4.5:1 contrast as text, so it can
   be a fill but not text), the neutrals, the dark-mode colours, and the
   corner style? *Recommendation:* keep the logo and Inter, give us the
   palette, and keep idea-ui's defaults wherever the brand is silent. We will
   not invent colours, gradients or an illustration style.

3. **Where idea-ui's docs live.** `docs.idealyst.io/ui` or `ui.idealyst.io`?
   *Recommendation:* `/ui` on the docs site: one search, one deploy, one
   header, and idea-ui reads as part of idealyst.

4. **The comparison pages.** Drop them, or move them to the docs?
   *Recommendation:* drop all seven; keep one FAQ answer, "Is idealyst right
   for my app?", that says what it is good at and where it is still young.

5. **"Built with idealyst".** May the site name and show CrewForge,
   LumiTask, Lumiboard and the other apps (screenshots taken with the
   Robot)? *Recommendation:* yes, the apps you are happy to name publicly;
   it is the most convincing section the site can have.

6. **The benchmark embargo.** Still on? *Recommendation:* keep it. No
   numbers, no timings on the hot-reload graphic, no performance claims
   beyond what the mechanism shows.

7. **The course's fiddle.** Host the compile server now, or ship the course
   with build-time results? *Recommendation:* ship with build-time results
   and a "run it locally" command; hosting a server that compiles visitors'
   Rust is its own project (sandboxing, cost, abuse) and gets its own task.

8. **Deploys.** By hand with a script, or CI on release tags?
   *Recommendation:* the script first, CI in phase 4.

9. **Versioned docs.** Only the latest release, or a version picker?
   *Recommendation:* latest only, with the version in the footer and the
   migration guides for older code.

10. **The roadmap page.** Keep a public roadmap? *Recommendation:* no; the
    changelog shows momentum without promising dates. If you want one, it
    becomes a short `/roadmap` on idealyst.io.

11. **Native builds of the sites.** The website crate targets iOS and
    Android too. Keep them compiling? *Recommendation:* yes, keep web and
    macOS building in CI as a dogfood check, and say on the site that it
    builds natively; no store release.

12. **`idea-ui-mail`.** Document the email components in this pass?
    *Recommendation:* not in phase 2; add a page group once its API settles.

13. **One source for guides.** Making `crates/mcp/catalog/guides` the source
    for the docs site means a guide edit changes what agents read and what
    people read at once. Agree? *Recommendation:* yes. Two copies would drift,
    and the MCP's text is the more current today.

14. **The old content.** Retire `websites/docs` (never deployed) once its
    text is merged into the guides? *Recommendation:* yes.
