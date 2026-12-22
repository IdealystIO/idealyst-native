# Designing screens

Install `design-mcp` on PATH and register it with `idealyst mcp install --design`
in the project. Use `design-mcp --project DIR` to select another app.
For one release `idealyst mcp design` forwards to the same binary.

## Live preview

The first tool result that writes or shows a model (`design_new`,
`design_edit`, `design_get`, `design_check`, `design_preview`) starts the
project's live preview and ends with its address, for example
`Preview: http://127.0.0.1:4390/#design/settings.screen.json`. Open it in
a browser. Nothing else to run.

- **One server per project.** It listens on 127.0.0.1 only, port 4390 or
  the next free one, and records its address in
  `.idealyst/design-preview.url` (the directory gets a `.gitignore` of
  `*`). Another design-mcp session on the same project, or
  `design-mcp serve`, finds that server and reuses it. The server lives
  as long as the session that started it. When it goes, the next result
  from any session starts a new one on the same port, and an open tab
  reconnects by itself.
- **Layout.** The file list runs down the left; the renders take the
  rest of the window, top to bottom, with no title or header row. A
  one-line footer under the renders holds the view mode (Both, Phone,
  Desktop, Fit, Custom and Custom's width) and, for an app, the route
  picker at its left, and **Follow edits** at its right. While the
  server is unreachable the footer also says "Disconnected · retrying".
  Below 768 pixels wide the list and the renders take turns, as the
  kit's split view does.
- **Live.** The page redraws within about half a second of each save,
  from `design_edit` or any editor. The open render takes each revision
  in place, keeping its state, scroll and in-app route where the model
  still declares them. Changing an app's routes, navigator or theme
  draws it fresh.
- **Never blank.** A save that can't be drawn (JSON that doesn't parse, a
  missing screen, a failed stock check) shows why in a banner laid over
  the foot of the renders, just above the footer, and leaves the last
  good drawing up, dimmed. The banner covers the renders rather than
  taking a row, so they don't move or resize as it comes and goes. A
  design file that stops parsing stays in the sidebar, marked "can't read", and the mark follows the live
  push both ways: it appears when a save breaks the file and clears when
  the file parses again or is deleted. The renders' browser-only
  ResizeObserver warnings (a window resize) never raise the banner; real
  model and render errors do. When the open file is
  deleted, following moves to the project's first app or design. Pinned,
  the banner says the file no longer exists.
- **Follow edits.** The sidebar lists every screen, component and app
  under the project (four levels deep, skipping `target`, `node_modules`
  and hidden directories). By default the page opens each design file as
  it is written. When the open app's own screen changes, it shows that
  route instead. Turn off the **Follow edits** switch at the right of the
  footer to stay on one file (hover it for what it does). The URL
  hash names the open file, so back, reload and a shared link agree.
- **Widths.** The footer's view mode picks them. Both (the default)
  puts phone (390) and desktop (1280) side by side, framed and filling the window's height, scaled down together
  when the window is narrower than both (each caption shows the scale). Phone, Desktop, Fit and Custom show one render. Every render lays
  out at its real width and is clickable, like the drop page.
- **Apps.** Point it at an `*.app.json` and it assembles the route
  screens itself, exactly as `design_preview` does. The route picker
  chooses the first screen, and navigation inside the render works.
- **Images.** The renders draw images from the project's `assets/`
  folder, named `/assets/<name>` in a model, and from any `https://`
  address. Set either as an `Image`'s `src` or the `image` primitive's
  `src`, for example `{"text": "/assets/hero.jpg"}`. Plain `http://`
  images and other pages' scripts stay blocked. `design_preview` draws the
  same images, and waits up to 5 seconds for them before taking its PNGs.
- **Images panel.** Under the file list in the sidebar. Drop image files
  on it, or use **Add image**, and the server stores them in the
  project's `assets/` folder. Each image is listed with a thumbnail, its
  path, its pixel size and file size, a **Copy path** button and a **Copy
  reference for your agent** chip. The reference reads like
  `assets › hero.jpg (1600×900 jpg, 245 KB) · set an Image or image src
  to {"text": "/assets/hero.jpg"}`. Uploading only stores the image: the
  agent places it, from the pasted reference or from `design_asset`
  (`{"op":"list"}`), which lists every image under `assets/` with its
  size and the nodes that already use it. The panel follows the folder,
  so a file copied in by hand appears too. It sits in the sidebar, not
  the footer, because a thumbnail list with a drop zone needs height and
  the footer is one row of render controls.
- **Upload rules.** png, jpg, webp, gif, svg, avif and ico only, told by
  the file's content and not its name, at most 20 MiB. Names are
  lowercased, with every character outside `a-z 0-9 . _ -` turned into
  `-`, and get the real format's extension (a `.png` that holds a JPEG is
  stored as `.jpg`). Files land only in `assets/` itself: a name can't
  reach another folder, and an `assets` link that points outside the
  project is refused. A name already holding the same bytes is reused;
  different bytes get `-2`, `-3` and so on, so nothing is overwritten. A
  refused file shows why in the panel and nothing is stored.
- **Upload token.** Only the studio page can upload. Each server run
  writes a fresh token into the page it serves; uploads without it, or
  from another site's page, are refused. A page left open across a
  server restart reloads the token and retries once.

`design-mcp serve [--port N] [--project DIR]` runs the same preview in
the foreground and prints its address, or prints the address of the one
already running for the project. An explicit port that is taken fails
rather than moving. Pass `--no-preview` to the MCP server, or set
`DESIGN_MCP_PREVIEW=off` in its environment (for CI), to leave the
preview off. The preview always draws with the stock kit, also under
`--project-host`, so project components show as labelled placeholders.

`design_edit` starts with a note when the file changed on disk since
this session last read or wrote it (another agent, or an editor). The
ops still apply to the newer file. Re-read it before more edits.

The page is the `design-studio` web app (idea-ui and idea-ui-layout).
Each render is its own `<iframe>` of the stock renderer, because a
render must see its own viewport width for breakpoints, a design's theme
must not recolour the page, and on web a component panic ends only the
frame it happens in. Its server routes and event formats are documented
in [`mcp/src/live.rs`](mcp/src/live.rs).

## Stock web preview

Open the hosted kit page. Choose or drop a single JSON file and select
Phone (390), Desktop (1280) or Fit. The browser reads the file locally.
Each upload starts fresh. A screen or component is a single model.
For an app, put its JSON under `app` and put each screen object under
`screens`, keyed by the exact path in `routes[].screen`. For example,
assemble the fixture from the fixture directory with

```sh
jq -n --slurpfile app design/workspace.app.json \
  --slurpfile projects design/projects.screen.json \
  --slurpfile setup design/setup.screen.json \
  '{app:$app[0],screens:{"design/projects.screen.json":$projects[0],"design/setup.screen.json":$setup[0]}}' > workspace.json
```

New models use `"format":2,"kit":"32.2.0"`. A design for an earlier minor
or patch of the same major opens silently: a minor release only adds to
the kit. Other releases (a later kit, another major) require the matching
previewer or an explicit kit edit and recheck. To try an untargeted
format 1 design, confirm in the browser or pass `try_legacy:true` to
`design_preview`. Opening leaves the source alone. To pin it, use
`set_file` on `kit` and declare any custom paths in `project_components`
with the `project` palette tier in the same batch. A kit change checks
the resulting file before writing it. Pin the screens first, then the app.
Use one target across an app.

Set `theme` on a standalone model or on the app. A route can omit it
or repeat the same theme. For example,

```json
{"base":"light","tokens":{"color.surface":{"color":"#f8f9ff"},"spacing.md":{"px":16}}}
```

The base defaults to light. Dark is also available. Use catalog token
paths and typed `color` (#RRGGBB or #RRGGBBAA), `px` (0–10000) or
`number` values. Install the corresponding brand in Rust for export.
The player labels project components, code slots and images it can't
load: an `image` primitive draws `/assets/…` and `https://` sources, and
any other source shows a labelled placeholder. The hosted drop page has no
`assets/` folder behind it, so there only `https://` images draw.
It lists deferred server and slot checks, omitted project sheets and
unapplied restyles. Kit typos are errors. A handler slot reports its
name on press. The player never invokes project Rust, writes output
paths or fetches missing screens. Uploads are limited to 4 MiB, 2,000
nodes and 64 levels per screen with at most 10,000 expanded nodes.

The MCP defaults to these same assets. `--project DIR` sets the JSON
root (default current directory). It reads and checks files without
Cargo. For previews, including outlines and probes, install Chromium
or point `IDEALYST_BROWSER` at its executable. The MCP assembles app
files automatically. Use `route` and `state` to select a destination and
force values. `image:false` omits PNGs. A probe compares mounted nodes
that expose styles and skips placeholders.

For a release, run `crates/design/preview/package.sh` at the workspace
root with the Idealyst CLI on PATH. It builds the renderer and the live
preview's studio (`studio/`). Serve the resulting
`target/debug/preview/32.2.0/` as a static site and install the same
directory as `preview/32.2.0/` beside the design-mcp executable.
Serve wasm as `application/wasm`. The native vocabulary generator and
web renderer must use the same checkout. After packaging, exercise the
installed app with `cargo test -p design-mcp -- --ignored --nocapture`.

Pass an array of objects to `design_edit`, for example
`"ops":[{"op":"remove","id":"s1"}]`. Quoting the array or an entry
rejects the entire request before any file changes.

## Project mode

Use `design-mcp --project-host --project DIR` for the real app components,
sheets, source checks, theme and native SSR previews. Export always uses
the project host. The first project operation runs `cargo metadata`.
If discovery fails, project tools report the cause and include Cargo's
stderr when available. If the client launches with a reduced environment,
set `CARGO_HOME` and `RUSTUP_HOME` to your toolchain directories in the
client's MCP server `env` and ensure its `PATH` includes Cargo. Restart the
server after correcting the project path or environment.

## Screen layouts

Use `design_new` with `kind: "screen"`, a PascalCase name and a layout.
Each screen starts with a Page and a PageHeader. Use the stable node ids
below as targets for `design_edit`.

| Layout | Where to put content |
| --- | --- |
| `content` (default) | Add sections to `body`. The page scrolls. |
| `table` | Put a scrolling collection in `body`. |
| `blank` | Give `body` its own layout and scrolling. |
| `split_nav` | Put destinations in `first` and the selection in `second`. Set `split.open` to show the selection on phones. |
| `split_detail` | Put the record in `first` and its companion panel in `second`. |
| `inspector` | Put the canvas in `first` and its inspector in `second`. Drive `split.open` from the selection. |
| `flow` | Set `flow.steps` to a list of FlowStep records and `flow.current` to a zero-based index. Put the current step in `body` and its pinned controls in `actions`. |

SplitView and Flow occupy a Blank page. They control their own scrolling
and breakpoints. See the [layout rules](../ui/idea-ui-layout/RULES.md)
and the [fixture models](fixture/design).

Run `cargo test -p design-fixture --test records` to check the layout
models and generated screens. Set `DESIGN_FIXTURE_WRITE=1` to regenerate
these files from the test cases, then rerun without it to check the result.

## Apps

Create each screen first. Pass `kind: "app"`, a PascalCase name, a
`navigator` and `routes` to `design_new`. For example, the fixture's
[workspace](fixture/design/workspace.app.json) opens Projects first.

```json
{
  "kind": "app",
  "name": "Workspace",
  "navigator": "swap",
  "routes": [
    {"id":"projects", "path":"/", "label":"Projects", "screen":"design/projects.screen.json"},
    {"id":"setup", "path":"/setup", "label":"Setup", "screen":"design/setup.screen.json"}
  ]
}
```

Each route references a distinct screen under the project root, with
its default generated module in `src/design`. Use unique ids and static
paths. The first destination is the initial screen. A deep link selects
its matching screen. AppFrame pins the sidebar on desktop. On smaller
screens `swap` shows tabs and keeps selection history, while
[`stack`](fixture/design/portfolio.app.json) shows a drawer toggle and
pushes each selection.

A screen handler can use `{"navigate":"setup"}` or `{"navigate":"back"}`.
Check the app to validate the targets across files. A standalone screen
has no navigator. Use `design_edit` with `set_file` for the app's
`routes`, `navigator` or `name`, and edit screen nodes in their own file.
Pass a route id or path as `route` to `design_preview` for a still of the
selected screen in the frame. A theme probe inspects the selected screen.
Generating the app generates all referenced screens and the frame together,
preserving existing slot modules. The app crate needs `runtime-vocabulary`
for navigator builders alongside the kit and framework author surface.

Run `cargo test -p design-fixture --test apps --test input` to exercise
deep links, preview parity, invalid references and Back.

## Themed primitives

Opt in with `"palette":["kit","primitives"]`. Use `vocabulary` with
`kind: "sheet"` for project paths and their token vocabularies. Declare
a public or crate-visible `stylesheet!` in a module accessible from
`src/design`, over a registered vocabulary such as `IdeaThemeRef`.
The generated module calls the sheet's default builder.

```json
{
  "id": "title", "c": "text",
  "props": {
    "content": {"text": "Roadmap"},
    "style": {"sheet": "crate::tiles::ProjectTitle"}
  }
}
```

`view` and `scroll_view` accept children. `text` takes text in `content`,
`image` takes a URL in `src` (a project image `/assets/<name>`, or an
`https://` address; see Live preview, Images) and text in `alt`, and
`icon` takes a catalog icon in
`data` (for example `{"icon":"icons-lucide::house"}`). Include the icon
pack in the app's dependencies. Style is optional and accepts only a
sheet reference. Primitive nodes cannot use kit restyles or raw styles.
The host renders the real sheets and supports Lucide icons. A minimal
live build without `previews` omits the sheet registry and reports a
note when a sheet cannot be applied.

`design_check` applies `theme-only` to referenced project components,
sheets and the screen’s slot module. It reports hard-coded colors and
scale sizes such as pixel padding, including in inline `StyleRules`
inside `ui!`. Theme-derived lengths such as
`Length::Px(breakpoints().md_min)` pass. Set `strict_theme` to turn these
findings into errors that block generation. A missing, unreadable or
unparseable slot file produces a `theme-check-skipped` warning.

See the [tile model](fixture/design/tile.screen.json) and its
[sheets](fixture/src/tiles.rs). Run `cargo test -p design-fixture --test
primitives` for preview and generation checks.

## Collections

Use `set_file` on `resources` to declare a collection as in
[members](fixture/design/members.screen.json). Its `query` names String
state. Its `fetch` slot takes that String and asynchronously returns
`Result<Vec<String>, String>`. Return unique strings because the row
value is its key. Set `resource` on a ListStates node, put a list with
`for` over the resource id and `key: "self"` in `regions.rows`, and
optionally supply `regions.loading`. The declaration supplies the words
for blank, failed, retry and no results. ListStates owns its props.

Enable the author crate’s `async-driver` feature. The app fetches on mount and query changes, discards superseded results
and refetches on retry. Previews use only the declaration's `preview`
(`"loading"`, `{"failed":"Offline"}`, or `{"rows":["Ada"]}`). To see no
results use empty rows and force a nonempty query. The fixture tests
`resources` and `retry` cover previews, SSR and mounted input.

## Server calls

`vocabulary(kind: "server_fn")` discovers public and crate-visible
`#[server]` async functions in the app library's ordinary module tree.
It reads Rust signatures from source, so keep the functions and their
modules visible to the generated client. Feature conditions, re-exports,
custom module paths and type aliases aren't resolved. Use String, bool,
i32, u32 or f64 arguments. The host skips `#[ctx]` extractors.
Return a Result with a displayable error.

Use a function taking one String and returning a string list as the
resource's `fetch` path. For a mutation use a handler like this one from
[invite](fixture/design/invite.screen.json).

```json
{"id":"send","do":[{"call":"crate::directory::invite",
  "args":{"name":{"read":"name"},"notify":{"bool":true}},
  "busy":"busy","error":"failure","refresh":"members"}]}
```

The named arguments are literals or state reads. Declare bool `busy`
and String `failure` state. The screen ignores repeat presses while busy,
clears the error on retry and optionally refetches `refresh` on success.
Completion runs in the component scope. Other actions in the same handler
run immediately. Stock previews play the optional `preview` on a call, such as
`{"error":"Offline"}` or `{"ok":true,"rows":["Ada","Sam"]}`. Rows must
be unique and require a refresh target. Omitting a sample leaves state
alone and reports the unplayed call. Export ignores samples. Native
stills have inert handlers. The fixture
uses the server feature for local tests (`server` and `invite`).

## Design guidance

Use `design_guide` with `kind: "search"` and a query such as
`"ListStates"`. For `skill`, `recipe` or `rule`, omit `name` to list
entries or supply a slug to read one. Try the `states` skill,
`settings_form` and `collection_states` recipes, and the `failed-state`
rule. These kinds also work in `vocabulary` with a substring filter.
Guidance is embedded and needs no preview host build.

When changing the kit rules, copy `crates/ui/idea-ui-layout/RULES.md`
to `crates/design/mcp/RULES.md` for packaging. The fixture's `guide`
test checks the files match.

## Starting from a recipe or model

Pass `from` and a fresh PascalCase `name` to `design_new`. For example,
`{"from":"settings_form","name":"TeamSettings"}` creates an editable
settings screen. A screen or component copied from a project JSON path
starts with its own default output path. A copied app keeps references
to the original screens. To start with independent destinations, use
one of the app recipes. The tool checks all destination paths before
writing and never replaces existing models.

| Recipe | Starting model |
| --- | --- |
| `settings_form` | Profile fields, live notification switch and a confirmation dialog |
| `sign_in` | Sign-in form with secure password entry |
| `page_layout` | Billing page with plan and invoice sections |
| `dashboard` | Responsive StatGrid and account list |
| `brand_module` | Product demo with light ramp and radii. Install the brand in Rust at export. |
| `app_shell_sidebar` | Three stack destinations with a drawer on phones |
| `app_shell_tabs` | Three swap destinations and a pinned sidebar title on desktop |
| `list_detail_adaptive` | SplitView with project and missing-project routes |
| `collection_states` | Populated, empty and failed routes with a searchable ListStates |

These are design starting points. Wire product actions such as saving,
authentication and deletion before shipping. In collection_states fill
each generated fetch slot to match the sample data. Run the fixture's
`recipes` test for every recipe's declared render cases.
