# Designing screens

Install `design-mcp` on PATH and register it with `idealyst mcp install --design`
in the project. Use `design-mcp --project DIR` to select another app.
For one release `idealyst mcp design` forwards to the same binary.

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

New models use `"format":2,"kit":"32.0.0"`. A previous patch of the same
major and minor opens silently. Other releases require the matching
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
The player labels project components, code slots and unavailable images.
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
root with the Idealyst CLI on PATH. Serve the resulting
`target/debug/preview/32.0.0/` as a static site and install the same
directory as `preview/32.0.0/` beside the design-mcp executable.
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
`image` takes a URL such as `/logo.png` in `src` and text in `alt`, and `icon` takes a catalog icon in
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
