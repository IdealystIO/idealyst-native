# Changelog

Notable changes. Upgrade instructions live in `docs/` — each entry links
to its migration guide.

Crates are versioned and published to the registry individually, so the
entries above `## 1.0.1` are not grouped by version: they are grouped by
kind (behaviour changes, added, changed, fixed), and each names the crates
it touches. The sections from `## 1.0.1` down are the older workspace-wide
releases.

### Behaviour changes — read before upgrading

- **`AppShell` rules its sidebar panel off from the page** (`idea-ui-nav`
  minor, `idea-ui-layout` patch; #4311). The new `panel_edge` prop draws the
  theme's border colour down the panel's trailing side, pinned and as a
  drawer, under the status bar and home indicator. It is on by default: a
  sidebar with its own trailing border passes `panel_edge = false`, or
  drops the border. `AppFrame`'s rule moved there, so it now runs the full
  height and shows on a `Raised` drawer too.

- **Adaptive presentation: a stack route can open over the screen beneath**
  (`runtime-vocabulary` major, `stack-navigator` major, `idea-ui` and
  `idea-ui-nav` minor; #4302). A route with a `Presentation` is pushed on a
  compact window and drawn by a presenter on a wide one, over one stack and
  one URL. See [Presented screens](docs/primitives.md).
  - New: `Presentation` (`push`, `over`, `adaptive`, `.compact`,
    `.wide_from`), `Presenter` and `Presented`,
    `StackNavigatorBuilder::present` / `StackBuilder::present`,
    `show` on the navigator and stack handles, and
    `StackContext::presented`, the layout's slot.
  - New in `idea-ui-nav`: `present::{modal, sheet, full_screen, drawer,
    inline}` and `Edge`. In `idea-ui`: `Modal` takes `on_back` (Back apart
    from Escape) and `mount_at_rest`, reads `accessibility_label` live and
    has `modal_exit_ms`; `UiLabels` gains `close` and `back`.
  - Focus returns where it was when a surface closes (web, iOS, Android,
    macOS), and Android Back goes through `on_back`.
  - **Breaking.** `StackNav`, `StackContext`, `StackNavigatorPrim`,
    `NativePushHandle` and `NavSyncRegistration` have new public fields, so
    code that builds one itself no longer compiles. `NavCaps` now requires
    `PortalOps`. `StackBuilder` has a new required method. Apps that use the
    navigators through their builders change nothing.
  - Apps that present nothing see two changes: a reload of a pushed screen
    no longer adds a browser history entry, and `active_query` is correct
    after a pop.
  - **Release together:** the Android Kotlin runtime and native library
    changed as a pair (`restack`, `nativeBack`, `nativeBackOverride`). The
    CLI that stages the runtime has to ship with the `backend-android` and
    navigator-helper releases; a stale CLI panics on a restack.

- **`Center`, `Spacer`, `Divider` and `Spinner` are declarative** (`idea-ui`
  major; #3887, #3888). The design tools can read them as data. Their look and
  `ui!` calls are unchanged. Each function now takes its props as parameters,
  so code that calls one outside `ui!` (`Spinner(&SpinnerProps { .. })`,
  `Spacer(&SpacerProps)`) has to use `ui!`, and `SpacerProps` is a struct with
  a `styles` field, no longer a unit value. `SpinnerSize` derives
  `PropControl`, so its keys in an `idealyst docs` or design preview are
  `Small` and `Large` (were `small` and `large`). The catalog prints a live
  prop's type as `runtime_core::Reactive<T>`, the same type it printed as
  `runtime_vocabulary::glue::Reactive<T>`. Three private `idea-ui-layout` rows
  (the flow step and the two menu headings) are declarative too, with nothing
  to change.

- **Design formats 1 and 2 are removed** (`design-model`, `design-codegen`,
  `design-host`, `design-live`, `design-preview` and `design-mcp` major;
  #4278). Format 3 is the only design format. There is no migration:
  `design_new`, `design_edit`, `design_check`, `design_get` and
  `design_preview` refuse a format-2 file. `design-rules` and
  `design-live-web` are removed, and `design-rules` is no longer published.
  - `design-model`: the format-2 model, check, ops, scaffold, lowering,
    migration and spelling (`Model`, `Node`, `Op`, `Value`, `check`,
    `rules`, `lower`, `migrate`, `scaffold`, `spell`) and the `app` types
    except `Navigator`. `Diagnostic`, `Severity`, `has_errors`,
    `snake_case` and `Vocabulary` remain.
  - `design-codegen`: `generate`, `generate_app`, `Speller`, `Output`,
    `SlotFn`, `GENERATED_MARK` and `FRAME`.
  - `design-host`: `render`'s format-2 functions, `ThemeChoice`,
    `RenderRequest::theme` and its `state`, the `probe`, `spell` and
    server-fn modules, and the `probe`, `spell`, `export_site` and format-2
    `render` protocol ops.
  - `design-live`: `DesignView`, `Palette`, `problems` and the kit walker.
  - `design-preview`: the format-2 renderer.
  - `design-mcp`: the starters, `try_legacy` and `theme=probe`.
  - The studio and the live preview list only the files under `design/`, as
    every tool reads them.
  - The live preview server refuses a path outside `--project` before it
    reads the file.

- **`markdown` and `codeblock` text takes the theme's colour and font on a
  native host** (`runtime-vocabulary` minor, `markdown` and `codeblock`
  patch; #4291). Both styled their text on the backend, past the theme fill,
  so markdown drew in the system font, a code block's spans too where one
  handler draws the `<pre>`, and neither followed a font swap. Their text
  now follows the OS text size as well, which the code editor's drawn layer
  did not while its editing layer did. Colours and fonts a slot, token or
  span names are kept. `style_attach` gains `attach_text_style`,
  `style_text` and `themed_text_rules` for other handlers.

- **`Button` and `IconButton` are their natural size on a phone**
  (`idea-ui` minor; #4297). Both were floored at 44 × 44 below `md` by
  growing the real box, which moved the layout around them. Neither is now,
  at any size or variant, so on a phone a button is as tall as on a desktop
  and so is its tap area: `IconButton` is 24/32/48. This includes the ones
  other components are built from, such as a calendar's month chevrons.
  Checkbox, radio, switch, field, list, select, menu, pagination and
  segmented control keep the floor. To put it back at boot:
  `ButtonStyles::restyle(|s| idea_ui::touch::touch_target(&mut s.root()))`,
  and the same on `IconButtonStyles`. The design server's platform guide
  (`mcp-design-server` patch) says so.

- **A link opens only a web, mail or phone URL by default**
  (`runtime-shared`, `runtime-vocabulary`, `css`, `backend-web`,
  `backend-ssr`, `backend-email`, `url-opener`, `markdown`; #4250). A link's
  target is often text from people or a model. The default handed any target
  to the system, so a styled-text run or markdown link to `file:///…/x.exe`,
  `C:\…` or an OS handler such as `ms-msdt:` started a program, and a web
  `<a>` carried `javascript:` as its `href`.
  - When the framework handles the link, it now opens only an `http`,
    `https`, `mailto`, `tel`, `sms` or relative URL
    (`runtime_shared::primitives::link::link_opens_by_default`). That covers
    `LinkAction::Open`, an external `link` with no `on_activate` and
    markdown with no `on_link`. It logs any other target as a warning and
    opens nothing.
  - On web, SSR and email such a link has no `href`. Web and SSR keep the
    target in `data-ilink`, with `role="link"` and `tabindex="0"`, so a
    click or Enter still reaches the app's `on_link` or the link's
    `on_activate`.
  - On native hosts `url_opener::open` refuses a URL with no scheme or a
    drive letter (`C:\…`), since the system would take it for a file path.
  - An app that wants another scheme opens it itself: call
    `url_opener::open` and return `LinkAction::Handled` from `on_link`, or
    give the `link` an `on_activate`.

  See "Styled runs" and "`link`" in `docs/primitives.md`.

- **A native `text` takes the theme's colour and font wherever its style
  names none** (`runtime-vocabulary`; #4283, finishing #4245). On GPU, Linux,
  Windows, CPU and Roku a styled text with no `color` drew in the toolkit's
  own colour, and on every native host a reactively styled text with no
  `font_family` kept the system font. A static style now picks up a new theme
  font on a swap too.

- **A `text` with no style takes the theme's colour and font on every native
  host** (`runtime-vocabulary`, `backend-macos`; #4245). On iOS and Android it
  kept the toolkit's own label colour (white in dark mode) and the system
  font. A theme swap re-applies both. A third-party backend gets the new
  `apply_style` unless it answers `StyleOps::keeps_own_text_defaults`.

- **The Robot bridges and the relay no longer obey web pages**
  (`runtime-shared` patch, `robot-relay` minor; #4248). Any page open in the
  developer's browser could drive a dev app. A `fetch` to a bridge port had
  its HTTP request line and headers skipped as bad lines and its body run as
  a verb. A `WebSocket` to the relay's app side from any origin became the
  default app and read and answered every forwarded verb.
  - A line that isn't JSON now closes a bridge connection without a reply.
    An in-app bridge used to answer `parse error` and keep reading.
  - The relay takes an app only from a client with no `Origin` (native apps),
    a page on loopback, or a page at the IP address it dialled (a LAN phone).
    Any other page is closed with code 1008:
    `origin not allowed: add it to IDEALYST_ROBOT_ALLOWED_ORIGINS`.
  - A dev page served from a DNS name, such as Codespaces'
    `*.app.github.dev`, must list its origins in
    `IDEALYST_ROBOT_ALLOWED_ORIGINS` (`robot_relay::ALLOWED_ORIGINS_ENV`).

  See "Who may connect" in `docs/robot.md`.

- **Generated format-3 components change: each one with sheets takes
  `styles`** (`design-codegen`, `design-mcp`; #4238). `design_generate` now
  writes `#[prop(static)] styles: <Name>SlotStyles` and applies it on every
  style binding, so a caller can restyle a generated component as it does any
  other. Regenerate; every module with a `component_styles!` has a diff. A
  definition with sheets and a prop named `styles` is refused: rename the
  prop.

- **`design-mcp` opens the live preview in your browser** (`design-mcp`;
  #4235). The session that starts the project's preview server opens the page
  once, in the default browser; before, it only ended results with the link.
  A headless or scripted run should pass `--no-open` or set
  `DESIGN_MCP_OPEN=off`; the preview itself stays on. Turning the preview off
  (`--no-preview`, `DESIGN_MCP_PREVIEW=off`) opens nothing, and `serve` never
  opens a browser.

- **`design_edit` writes what an op adds in the order sent** (`design-mcp`,
  `idealyst-cli`; #4203). A record type's fields, a sheet and its axes
  arrived sorted by name. `design-mcp` now turns on `serde_json`'s
  `preserve_order`, which reaches every crate linked with it, the
  `idealyst` CLI included (from its next release): JSON objects they write keep the order they were
  built in. The starter token set and its generated module list their
  groups and tokens in declared order, and were sorted by name.

- **A component in a build script's output keeps its table name**
  (`runtime-macros-expand`; #4205). Its registration export was named from a
  hash of the file's path, and `OUT_DIR` changes with a version, feature or
  dependency change, so the next web build printed an undefined
  `__idealyst_table_…` symbol before linking again without the table.

- **A two-mode colour card on the studio's theme page holds its swatches**
  (`design-studio`, unpublished; #4204). They ran up to 4 px past the card,
  which hid the second one's right border. Package the preview again
  (`crates/design/preview/package.sh`).

- **`design_generate` types an app function's numbers without
  `--project-host`** (`design-mcp`; #4210). A whole number passed to a
  `u32` or `i32` argument was written `3.0`, so the generated module didn't
  compile. The standalone server now reads those types from the
  `#[declarative_fn]` markers under `src/`.

- **`SelectOption` has two new fields, and the stock kit is idea-ui 35.0.0**
  (`idea-ui` major, `design-model`, `design-mcp`, `design-preview`).
  `SelectOption` gained `icon` and `rule_before`, so a struct literal
  `SelectOption { id, label }` no longer compiles. *Migration:* use
  `SelectOption::new(id, label)`. New design files pin kit 35.0.0, and a
  format 1 or 2 design pinned to 34.x is refused: set its `kit` and recheck
  it. The preview assets live in `preview/35.0.0/`, so package them again
  (`crates/design/preview/package.sh`).

- **A navigation in the design studio moves every frame** (`design-preview`,
  `design-studio`; spec 3868 UI-3, #4193). A link or `back` in one frame
  now takes the other frames and the route picker with it: the page holds
  the current route and sends it to each frame. Each frame also paints the
  theme's page colour (`color-background`) behind a design that paints no
  page of its own, in the mode it shows; it was a fixed light grey.

- **A record prop's fields keep their declared order** (`design-model`,
  `design-mcp`, `design-codegen`, `design-studio`; spec 3868 UI-7, #4190).
  **Breaking:** `design_model::v3::PropType::Record` holds an
  `OrderedMap<PropType>` where it held a `BTreeMap<String, PropType>`. A
  design file is no longer rewritten with a record's fields sorted, the
  studio draws a control per field in that order, and the generated struct
  declares them in it (it was sorted by name).

- **The design studio samples a `label` prop with an empty default**, and
  its settings pane reads in the window (`design-studio`; spec 3868 UI-7,
  UI-9, #4190). With Samples on, a Badge whose `label` defaults to `""` now
  draws one. An empty event log is a line of text under its heading (it was
  pushed under the window's edge), and a set list's **Reset** sits on the
  list's title line.

- **A renamed dev or build dependency is no namespace** (`idealyst-cli`;
  #4191). The catalog's scan plan took renames from every dependency kind, so
  a dev dependency's alias could name a crate in `list`. Only normal
  dependencies count now, as in `design-mcp`.

- **The project's components answer to `app::` alone** (`design-mcp`,
  `design-live`; spec 3868 D-63, #4191). A path under the project's own crate
  name (`my_app::Card`, `my_app::actions::save`) used to work beside
  `app::Card`; it is now refused with a message naming the `app::` path, so
  rewrite any that a design holds. `vocabulary` lists the project once, under
  `app`, and takes a bare component name as the project's own.

- **The studio's theme surfaces and thumbnails, as the browser draws them**
  (`design-studio`, unpublished; #4189). Thumbnails and colours with alpha no
  longer draw over the Files tab and the theme's title. "Not set in {theme}"
  shows for a theme that lacks a value, `{"full": true}` reads "full" with a
  round sample, token names line up, and a theme's errors are listed one by
  one with **Open**. `ThemeLabels` gains `has_errors`. Package the preview
  again (`crates/design/preview/package.sh`).

- **Format 3 designs draw in the browser again** (`design-preview`,
  `design-mcp`; #4183). The renderer's frame ran `new Function` for its
  drawn report and seat background, which the page's Content-Security-Policy
  refuses, so the studio and `design_preview` answered every format 3 file
  with "The preview can't start". That script is now `preview/frame.js`; the
  policy still allows no eval. Package the preview again
  (`crates/design/preview/package.sh`).

- **`create-in-handler` flags a `Reactive`, and looks into timers and tasks**
  (`lint` minor; #4177). `Reactive::Static` / `Dynamic` / `derive` / `from` /
  `default`, `let x: Reactive<…> = ….into()` and a same-file fn returning
  either are errors in a handler not made with `handle(…)`: a `Reactive` is a
  slot the world holds, and making one there panics. Use `rx!(…)`, a
  `LiveValue` or the plain value. Every creation the rule knows (`signal()`,
  `memo()`, `inject()`, …) is now also flagged in what a timer or task runs
  (`after_ms`, `raf_loop`, `spawn_then`, `spawn_detached` and their variants),
  inside `handle` too, because the callback runs after it. Code that already
  panics there may lint with new errors.
  [Lint rules](crates/tools/lint/README.md).

- **BREAKING: an `i18n!` message returns `LiveValue<String>`, so any code
  can read one** (`i18n`, `i18n-macros` major, `runtime-vocabulary` minor;
  #4177). A message function returned a `Reactive`, which since #3942 is a
  slot in the ambient world. `t::saved().get()` in an event handler, a
  request continuation or a timer compiled and then panicked with
  `idealyst[created-outside-build]`. A `LiveValue` (what `rx!` makes) takes
  no slot. It still goes straight into a text prop, `text(…)`, a `{…}` text
  hole and `rx!`, and now into data too: `SelectOption::new(id, t::red())`.
  - A message can also be read before any world has read a locale, and after
    the last one dropped: a first toast from a handler, labels filled in
    before mounting, a server thread between requests. Those panicked before
    #3942 as well. It answers in the locale last set.
  - A `LiveValue<String>` fills an optional-text prop
    (`Reactive<Option<String>>`, `LiveValue<Option<String>>`), so
    `Field(error = t::required())` and `error = rx!(message.get())` need no
    `Some`.
  - *Migration:*

    | Before | Error | After |
    |---|---|---|
    | `let x: Reactive<String> = t::a()`, or a fn, match arm or struct field giving `Reactive<String>` from a message | E0308 | `t::a().into()` in a build, or declare it `LiveValue<String>` |
    | one message value moved into several closures | E0382 | `.clone()` it (an `Rc`), or call the function again |
    | `t::a().eq(…)`, `.is_empty()` and the other combinators | E0599, E0308 | `Reactive::from(t::a()).is_empty()`, or `rx!(t::a().get().is_empty())` |
    | `rx!(x.into())` for an optional-text prop, with nothing else saying what `.into()` makes | E0283 | name it: `rx!(Some(x.to_string()))` |

    [i18n](crates/mcp/catalog/guides/i18n.md).

- **The stock kit is idea-ui 34.0.0** (`design-model`, `design-mcp`,
  `design-preview`; #4160). `design_model::stock::KIT` still said 32.2.0
  after idea-ui 33 and 34. New files pin 34.0.0, and a format 1 or 2 design
  pinned to 32.x is refused with `requested kit …, installed 34.0.0`: set its
  `kit` and recheck it. The preview assets live in `preview/34.0.0/`, so
  package them again (`crates/design/preview/package.sh`).

- **The design studio's props and events** (`design-studio`; spec 3868
  UI-7 to UI-9, D-59, D-60, #4151). The settings pane's Props tab has a
  control for every prop type, including records and lists; sample values
  (on by default) for props that would draw nothing, with **Turn samples
  on** under an empty drawing; an **Events it sends** section that binds
  and unbinds optional root events; **Placed here**; and an event log at
  the pane's foot that counts repeats and marks calls the preview can't
  run. `DesignLabels` moved the harness words into its `props`
  (`PropsLabels`) field. Fixes #4147's blank empty-default components (5),
  always-unset root events (6), tone choices read from the starting theme
  (7) and dropped bool and choice docs (10).

- **The design studio shows themes, and its Images panel is rebuilt**
  (`design-studio`, `design-mcp`; spec 3868 §5.15, #4152). The settings
  pane's **Theme** tab and a token or theme file's page show the server's
  resolved values, grouped as the token set writes them, with derive
  formulas, what changed while the page was open, and copy references. The
  Images tab lists images newest first with the designs that use them, takes
  files dropped anywhere on the studio, uploads one at a time and keeps each
  refusal with its reason. The copied image reference is now
  `/assets/hero.jpg (1600×900)`. The project stream's token set entry gains
  `groups` (the file's order) and each listed image gains `modified` (ms).
  `AssetsLabels` has new fields, `uploading` takes the file's place in the
  run, and it and the new `ThemeLabels` are fields of `DesignLabels`
  (`assets`, `theme_words`).

- **The design studio's new frame** (`design-studio`; spec 3868 §5.15,
  #4150). The page is three panes: the file side (**Files | Images**, a
  filter, designs grouped with status marks, **Follow edits** at its foot),
  the stage with its footer, and a settings pane with **Copy for your
  agent** and the props harness. The mode switch is a select (System,
  Light, Dark, Light + dark, then the theme's other modes), Both now means
  only phone and desktop, and the width, open panes and Follow edits are
  kept per project in the browser. Follow edits gives a **Go back** toast
  and holds still while a setting has focus or a render was just used.
  `DesignLabels` has new fields and no longer has `theme_option` or
  `theme_placeholder`. Fixes #4147's footer cut-off (1), missing way back
  to the files on a phone (2), "Waiting" under the error banner (3), errors
  mixed with warnings (4), the mode switch reading the wrong theme (7),
  Follow edits jumping from a missing file (8), old-format files showing
  tool advice with no mark (9) and the shifting open row (11).

- **A component path's first segment is its namespace** (`design-model`,
  `design-codegen`, `design-live`, `design-host`, `design-mcp`, `mcp-catalog`,
  `catalog-scan`, `mcp-server`, `idealyst-cli`; spec 3868 D-63, #4155).
  `app` is the project; any other segment is a crate the app depends on,
  under the name its `Cargo.toml` gives it, so a renamed dependency's
  components are no longer named by the crate's own name. Lookups take the
  full path: a bare name is the project's component, an `app::Card` placing
  `idea_ui::Card` is no longer refused as recursive, and two components
  answering to one path are an error naming both. MCP `list` returns
  `{namespace: [rows]}` instead of a flat array, and `vocabulary` groups
  components by namespace. `catalog_scan::ScanCrate` gains `renames`, and
  `design_mcp::project::Project` gains `renames`.

- **The design preview's data for the studio** (`design-mcp`, `design-live`;
  spec 3868 S-1 to S-8, #4149). The studio's live upload now draws a
  component with 24 px of padding (`design_preview` draws it edge to edge,
  as before). `/live/project` entries gain `name`, `format`, `errors` and
  `revision`, and list the token set and theme files apart; `problem` events
  gain `problems` records; uploads gain `resolved` theme values. A frame's
  `control` binds or unbinds a component's events (`{"events": {…}}`),
  reports calls it can't make (`{"call", "args"}`) and says whether it drew
  anything (`design_drawn`). A component's *required* events are now always
  bound, so `is_set` of one reads true in a preview. New in `design-live`:
  `v3::Host::events` and `v3::Host::on_call`. A struct literal of `Host`
  without `..Default::default()` no longer compiles.

- **A focused `host-winit` window animates at its display's refresh rate**
  (`host-winit`; #4141). `raf_loop` and `after_animation_frame` were paced by
  a fixed 16 ms timer, about 60 Hz on a 120 Hz display. On macOS 14+ a
  `CADisplayLink` drives them (measured: 117-120 frames a second on a
  ProMotion display); elsewhere the current monitor's refresh rate does.
  `after_animation_frame` now runs on the next frame instead of 16 ms later.
  Unfocused and covered windows keep their slower pacing. New:
  `host_winit::request_redraw()`, to ask for a frame from any thread.

- **BREAKING: the GPU crates move from wgpu 29 to wgpu 30, and
  `canvas-vello` from vello 0.9 to 0.12** (`render-wgpu`, `gpu-surface`,
  `canvas-vello`, `canvas3d-wgpu` and the GPU hosts, major; #4133). An app
  that draws with its own pipelines on `GpuSurface::device`,
  `GraphicsFrame::device` or `MeshRenderer` sets its own `wgpu` dependency
  to `"30"`; two wgpu majors don't share types. What such an app changes:
  - `VertexState::buffers` takes `Some(layout)` entries;
  - `SurfaceConfiguration` has a `color_space` field (`Auto` keeps the old
    choice), `RequestAdapterOptions` an `apply_limit_buckets` field
    (`false`);
  - `surface_texture.present()` is `queue.present(surface_texture)`;
  - `get_mapped_range()` returns a `Result`;
  - WGSL integer varyings need an explicit `@interpolate(flat)`;
  - `create_texture_from_hal` takes the texture's initial `TextureUses`.

  `gpu_surface::choose_alpha_mode` loses its `force_premultiplied`
  argument: wgpu now lists `PreMultiplied` for WebGPU canvases.
  On Apple platforms wgpu now tags the Metal layer sRGB, where it was
  untagged, so GPU-drawn colours are no longer oversaturated on a
  wide-gamut Mac display. wgpu 31 waits for a vello release that supports it.

- **The slot-publishing mechanism is renamed to regions; the old names are
  deprecated and go at the next major** (`runtime-vocabulary`; #4077).
  `Slot` is now `Region`, `fill_slot` / `fill_slot_at` are `fill_region` /
  `fill_region_at`, `slot_outlet` is `region_outlet`, `slot_is_filled` is
  `region_is_filled`, and the module `slots` is `regions`. Existing code,
  `impl Slot for Marker {}` included, compiles and behaves as before with a
  deprecation warning naming the new name, so a `-D warnings` build needs
  the rename now. "Slot" now means UI passed into a component. See
  [`docs/component-patterns.md`](docs/component-patterns.md) §8.

- **A bare `cargo test` of a robot suite drives only its own project's
  app, and fails without one** (`robot-test`, `robot-test-macros`; #3981).
  With its own app not running, a suite attached to whichever idealyst app
  was, and drove another project's dev session. `robot_test::discover`
  no longer falls back to another app (`None` for the project finds
  nothing), and an `#[idea_test]` with no app of its project, or one that
  doesn't answer, fails naming the project instead of printing `SKIP`. A
  suite in a package of its own needs `[package.metadata.idealyst.test]
  app`; `IDEALYST_ROBOT_BRIDGE=host:port` still names a bridge outright.
  See [`docs/robot.md`](docs/robot.md).

- **BREAKING: `Reactive<T>` is a `Copy` handle owned by the scope that
  made it; data fields and `rx!` use the new owned `LiveValue<T>`**
  (`runtime-vocabulary`, `runtime-world`, `idea-ui`, `idea-ui-layout`
  major; #3942). A prop used to be an enum holding its value or an `Rc`
  closure, `Clone` only. It is now a generation-checked handle into a
  per-world, per-type slab (`runtime_world::Stored<T>`), `Copy` for every
  `T`, so a component moves one prop into several closures without
  `.clone()`. `Reactive::Static(v)`, `Reactive::Dynamic(f)`,
  `Reactive::derive(f)` and every `.into()` still compile.
  - Making a `Reactive` outside a world panics with
    `idealyst[created-outside-build]`, like `signal()`. Reading one after
    its scope dropped panics with `idealyst[stale-signal-handle]`; this
    includes a prop handle kept in a signal that outlives the build. Tests
    that build props by hand wrap them in `World::new().enter(…)`.
  - Matching on the variants becomes matching on `r.live()`, which returns
    the contents as a `LiveValue` (`LiveValue::Static(v)` /
    `LiveValue::Dynamic(f)`): `match props.tone.live() { … }`. A
    `Reactive` has no `==`; compare `.get()` values.
  - `LiveValue<T>` is the old enum under a new name: owned, `Clone`, with
    no world or scope. Data that is built outside a build or kept past one
    holds it. Changed fields: `SelectOption.label` / `description`,
    `RadioOption.label`, `SegmentOption.label`, `Tab.label`,
    `MenuEntry.label` / `checked`, `Crumb.label`, `AccordionItem.title`
    (`idea-ui`), and `Action` `selected` / `busy` / `disabled`,
    `Blank.title`, `SidebarCount.value` (`idea-ui-layout`). Their
    constructors take `impl Into<LiveValue<T>>`, built from a value,
    `&str`, `Signal`, `ReadSignal`, `Memo` or `rx!`, so
    `SelectOption::new("id", "Label")` is unchanged. Passing a prop through
    takes `props.x.live()`. There is no `From<Reactive>` for `LiveValue`.
  - `rx!(expr)` now builds a `LiveValue` (`LiveValue::derive`), which turns
    into a prop's `Reactive` through `.into()`. It works outside a build
    and allocates no slot until a prop takes it. `let x: Reactive<T> =
    rx!(…)`, a fn returning `Reactive<T>` from `rx!`, and a props-struct
    literal field add `.into()`.
  - *Migration:* four forms stop compiling. Each is a small fix.

    | Before | Error | After |
    |---|---|---|
    | `let x: Reactive<T> = rx!(…)`, or a fn or match arm giving `Reactive<T>` from `rx!` | E0308 | `rx!(…).into()` |
    | `Some(rx!(…))` for an `Option<Reactive<T>>` prop | E0277 | `Some(Reactive::from(rx!(…)))`; `.into()` inside `Some` can't always infer its target |
    | `match &props.tone { Reactive::Static(v) => …, Reactive::Dynamic(f) => … }` | E0164 | `match props.tone.live() { LiveValue::Static(v) => …, LiveValue::Dynamic(f) => … }` |
    | `Reactive::derive(f)` for a `LiveValue<T>`, as in `SegmentOption::new(id, …)` | E0277 | `LiveValue::derive(f)`; for a prop you already hold, `prop.live()` |

    A match whose other arms are now `LiveValue` (from `rx!`) takes
    `LiveValue::Static(v)` where it had `Reactive::Static(v)`. `LiveValue` is
    exported beside `Reactive`. Turning one into a `Reactive` needs a world,
    so not in a fetch continuation.
  - Cost (best of 9, median of 3 alternating rounds, ns/op; native =
    opt 3, web proxy = opt z, cgu 1). Static `get`: 0.31 → 3.0 native,
    1.6 → 7.5 web. Making a static prop: 0.40 → 22.6 native, 1.35 → 28.7
    web. Dynamic `get`: 7.9 → 12.0 native, 17.0 → 24.3 web. A real
    table build (idea-ui `Table`, 1,000 rows × 5 cells on `host-mock`):
    build 8.16 → 9.07 ms native (+11%), 10.1 → 12.4 ms web (+23%); build, mount and drop together 49.0 → 48.5 ms native (−1%), 81.4 → 84.3 ms web (+3.5%). The build cost is the slot each prop now takes (one slab push, no `Box`); a read is a generation-checked slab lookup in place of a field read.
    [Reactivity in depth](crates/mcp/catalog/guides/reactivity-in-depth.md#rx--an-inline-reactive-prop-value).

- **A CPU-backend `scroll_view` fills its parent and scrolls; a terminal
  `ViewHandle::absolute_frame` is the window frame** (`backend-cpu`,
  `backend-terminal` minor; #3925). The CPU backend laid a scroll view
  out at its content's size, so there was nothing to scroll. It now
  takes CSS `overflow: scroll` on its axes as every other backend does:
  it fills the space its parent gives it (an author's own size on the
  scroll axis still wins) and its content keeps its own size, clipped.
  On the terminal, `ViewHandle::absolute_frame` returned the node's frame
  relative to its parent. It now returns where the last frame drew the
  node, in layout px, scroll offsets, translates and sticky pins
  included. [In-page anchors](docs/primitives.md#in-page-anchors--viewanchor-and-fragment-links).

- **An inbound link's router receives the URL's fragment**
  (`runtime-shared` minor; #3864). `inbound_link`'s router (the
  navigators', or one installed with `install_router`) used to get the
  path and query only. It now gets `path?query#fragment` when the URL has
  a fragment, so a deep link to `/about#team` can scroll to that
  section. A custom router that matches the whole string should split off
  the `#…` first. [Deep links](docs/deep-links.md#3-how-a-url-maps-to-a-screen).

- **A navigator outlet in a scroll view grows with its screen**
  (`runtime-vocabulary`, `runtime-shared` minor; #3855). An outlet with
  no style of its own always took `flex: 1 1 0` with `min-height: 0`.
  That fills a bounded parent, but inside a page scroller with a footer
  after the outlet it sized the outlet to 0 (or to the viewport's
  leftover), so the footer drew over the page, in SSR and on the client.
  An unstyled outlet in scroll content (a vertical or two-axis
  `scroll_view` around it, or a parent navigator whose outlet grows) now
  takes `outlet_scroll_content_rules()` (`flex: 1 0 auto`): as tall as its
  screen, filling the page when the screen is short. A stack screen's
  flow fill and a multi-root screen's wrapper follow the outlet
  (`screen_scroll_content_rules()`). An outlet in a bounded parent is
  unchanged, and a style on the outlet still replaces the default; style
  the outlet yourself when a fixed-height box sits between the scroller
  and it. [Navigation](docs/primitives.md#navigation--swap--stack--the-outlet).

- **Navigator screens see what their layout provides** (`runtime-vocabulary`
  minor; `backend-web` patch; #3856). A navigator built its first screen
  before its layout, and later screens in its own context, so a screen's
  `inject` of something the layout `provide`s (an app shell's state, a
  theme override around the outlet) came back `None`, and the first
  screen couldn't inject `SwapNav` / `StackNav` either. Now the layout
  builds first and every screen builds in the context its outlet sits in.
  If the layout provides a type that is also provided above the
  navigator, screens now get the layout's value. Effects in the chrome are
  created before those in the first screen. A root navigator still keeps
  the launch path from a navigator in its chrome. `LifecycleOps` gains
  `hydrate_nav_outlet_reserve` (no-op default), which the web backend uses
  to keep hydration lined up with the new order.
  [Navigation](docs/primitives.md#navigation--swap--stack--the-outlet).

- **Generated design modules compile wherever `design_check` is clean, and
  the catalog resolves a handler's call by the file's imports** (`design-model`,
  `design-codegen`, `design-host`, `design-mcp`, `mcp-catalog`,
  `catalog-scan`, `runtime-macros-declarative`, `runtime-macros-expand`;
  #4120, #4121, #4122).
  - A choice or record list passed to a placed component is one Rust type,
    declared by one module and imported by the rest.
  - `design_check` refuses what has no Rust form: a choice two sheets each
    pick an arm with, or whose keys differ or are reordered
    (`shared-type`); a number of another Rust type than a
    `#[declarative_fn]` argument (`number-type`); reading the values of a
    native event whose type the catalog lacks (`native-payload`); a data
    prop named `on_*` (`data-prop-name`). A native event with several
    values is read as `payload.0`, `payload.1`.
  - `DeclarativeFnArg` records a number's Rust type (`number`), and a
    literal argument is written in it (`take_u32(3)`).
  - A component that calls a renamed import (`use a::save as keep`) or a
    renamed module is now listed as declarative, and one that calls its
    own unmarked `save()` no longer passes because another module marks a
    `save`. A catalog with no source to read answers `function_unresolved`
    (unknown) instead of matching by name.

- **design-mcp designs in format 3; format 2 and the kit tier are
  retired** (`design-mcp` major, `design-model` minor; #3879).
  `design_new`, `design_get`, `design_edit`, `design_check` and
  `vocabulary` now work on format-3 files under `design/`: the token set
  (`design/tokens.json`), themes (`design/themes/*.theme.json`),
  declarative components and screens (`*.component.json`,
  `*.screen.json`) and apps (`*.app.json`, routes plus the token set and
  themes, now `design_model::v3::app`).
  - The first `design_new` in a project also writes a starter token set
    and a light and dark theme.
  - A new screen or component starts from the primitives scaffold.
  - `design_edit` takes each file kind's ops, all or none.
  - `design_check` checks against the framework manifest and the theme
    the definition runs under.
  - `vocabulary` lists primitives, style properties, types, tokens, and
    declarative and native components.
  - Format-2 files (with a `kit` or `tree`) are refused by name, with no
    migration.
  - The Page layouts, recipe starters and the `kit` palette are gone.
  - `design_preview` and `design_generate` still take format 2 only, and
    refuse a format-3 file until the format-3 interpreter and codegen
    land.
  [Design README](crates/design/README.md#format-3).

- **Links: `mailto:`, `tel:` and `sms:` open in the same tab on web, and
  every link takes a `target`** (`runtime-shared`, `runtime-vocabulary`,
  `runtime-macros-expand`, `idea-ui`, `wire` minor; `backend-web`,
  `backend-ssr`, `backend-email`, `url-opener`, `css`, `dev-server`,
  `dev-client`, `mcp-catalog`, `design-manifest` patch; #3863). An external
  link always got `target="_blank"`, so a contact page's `mailto:` and
  `tel:` links opened an empty tab that stayed behind once the mail or
  phone app took over. `open_url` did the same on web, and so did a text
  run's link. Now `LinkTarget::Auto` (the default) keeps
  `mailto:` / `tel:` / `sms:` in this tab and still opens other external
  links in a new one. `link(…, target = LinkTarget::SameWindow | NewTab)`
  and idea-ui's `Link(target = …)` choose for any link, in-app ones
  included. Server rendering, static export and the email renderer write
  the same `target`. Native backends are unchanged: they hand the URL to
  the OS. `LinkConfig` gains `new_tab`, the resolved choice, which a
  third-party backend that builds one must now set; the remote codec
  moves to version 30. [Primitives](docs/primitives.md#link--in-app-and-external-links).

- **`ui!` rejects a `{ … }` block that opens on the line below an
  element** (`runtime-macros-parse` minor; #3853). `view(…)` followed by
  `{ expr }` on the next line took the block as the view's children: a
  list item's text rendered inside its hidden bullet, with no diagnostic,
  and a component got a `children` prop it has no field for. That shape
  is now a compile error naming both fixes: open the block on the
  element's line for children (`view(…) {`), or close the element with
  `view(…) {}` to keep the block a sibling. No code in this repo used it.
  A `ui!` parse error also no longer comes with two extra errors after it
  ("missing angle brackets in associated item path" and "ambiguous
  associated type"). [The `ui!` layer](docs/ui-layer.md).

- **idea-theme: muted text gets darker in the light theme** (`idea-theme`
  patch; #3783). `color-text-muted` moves from `#737370` to `#686866`
  in the light theme, same gray: the old value was 4.21:1 on the page
  background and 4.36:1 on the hover and active wash, under WCAG AA's
  4.5:1. It now meets 4.5:1 on every surface muted text sits on,
  including a table's highlight, warning and danger rows and their hover
  steps. In the dark theme it moves a step lighter, `#a1a19e` to
  `#a4a4a1`, which it needed to reach 4.5:1 on a hovered warning row.
  An app that sets its own `text_muted` is unaffected.

- **idea-ui: phone apps get 44 pt tap targets on Field, Select, Switch,
  SegmentedControl, Pagination and pressable list rows, and ActionBar's
  focus order follows what it draws** (`idea-ui` minor, `idea-ui-layout`
  patch; #3778). This changes how apps look on a
  phone: below `Md` (or wherever `touch::set_touch_target_release` puts
  the release) these controls grow to the kit's 44 pt floor, as Button,
  IconButton, Radio and Checkbox rows, and Select and Menu rows already
  did. Sizes from `Md` up are unchanged.
  - `Field` and `Textarea`: the input is at least 44 tall (a default field
    was 35). In an adorned field the input inside the row takes the floor,
    so the row is that input plus its border, 2 pt taller than a plain
    field. `FieldAppearance::Inline` is not floored.
  - `Select` and the date pickers' trigger: at least 44 tall, as a Field
    is. `SegmentedControl`'s track: at least 44 tall, so it keeps the
    height of a Select beside it; its segments stretch to fill it.
  - `Switch`: a tap on its label now flips it, as on `Checkbox` and
    `Radio`, and the labelled row is at least 44 square. The track keeps
    its size. A switch with no `label` is still its bare 38 × 22 track.
  - `Pagination`: page numbers are 44 square like the steppers, the cells
    touch, and the window narrows to `‹ 1 … 10 … 20 ›` (every page up to
    five) so the row fits a 360 pt phone.
  - `ListItem` with an `on_press`, and so idea-ui-layout's `SidebarItem`
    in the drawer, is at least 44 tall. A plain row is unchanged.
  - idea-ui-layout's `ActionBar`: keyboard focus follows the drawing at
    every width (WCAG 2.4.3). Tab went Save, then Cancel, right to left
    along the row; it now goes left to right, ending on the primary, and
    top to bottom down the phone's stack. The bar builds its verbs in the
    order each form draws them, so crossing `Sm` rebuilds it in the other
    order. It looks the same.
  - `SidebarItem`'s initial letter (drawn when an item has no `icon`) is
    in the text color an icon takes, not muted: muted text measured
    4.36:1 on the active row, under WCAG AA.

  Opt one control out with its slot override: `no_touch_target()` for
  Pagination's `button` / `nav` and Switch's `row`, and the new
  `touch::no_touch_target_height()` for `FieldSlotStyles::input`,
  `SelectSlotStyles::trigger`, `SegmentedControlSlotStyles::track` and
  `ListItemSlotStyles::root`. [touch](crates/ui/idea-ui/src/touch.rs).

- **`window` 4.0.0: `DragRegionProps.style` is a `RegionStyle`, and
  `system_button_insets()` reads zero in full screen** (`window` major).
  `DragRegion(style = ..)` calls under `ui!` keep compiling, `Some(rules)`
  included: the prop takes anything a view's style takes, through
  `.into()`. Code that reads `props.style` or writes a `DragRegionProps`
  literal by hand needs a `RegionStyle` (`rules.into()`). In full screen
  the macOS traffic lights sit in the system's slide-down bar, so the
  insets read zero there and a custom header needs no room for them.
  [window](crates/sdk/client/window/README.md).

- **Toasts have their own styles, an Inverse look and a host-level
  renderer** (`idea-ui` minor; #3649). A standard toast is now drawn by
  `StandardToast` through `ToastStyles`' own slots (`banner`, `main`,
  `icon`, `text`, `title`, `body`, `action`, `action_label`, `close`,
  `glyph`) on Alert's `tone` × `variant` axes, so the default look is
  unchanged and `ToastStyles::restyle` changes toasts without touching
  inline Alerts. The `variant` axis adds `ToastVariant::Inverse`: the
  theme's text colour as the surface (near-black, near-white in the dark
  theme), `text_inverse` text, ✕ and action label, the tone's colour on
  the icon alone. `ToastHost(variant = Some(ToastVariant::Inverse))` (or
  `ToastStyles::set_default`) sets the variant of every toast that names
  none; `ToastHost(render = |toast: ToastSpec| …)` draws every standard
  toast your own way without touching call sites, and can fall back to
  `StandardToast(spec = toast)`. `Toast::action_button(label, on_press)`
  draws a text action readable on every variant and dismisses the toast
  after it runs. `push_toast` no longer fixes the variant to Soft (it goes
  through the new `push_tone_toast` host function; add it to a remote
  app's allowlist through `idea_ui::host_fns()`). The ✕ has an accessible
  name, `UiLabels::dismiss`. **Migration:** an `AlertStyles` restyle no
  longer reaches toasts; restate it on `ToastStyles` (same slot names,
  with `root` → `banner` and `content` → `text`). `Toast::variant` takes
  `impl Into<ToastVariant>`; Alert variants and the `variant::*` markers
  convert. [Toast](crates/ui/idea-ui/src/components/toast.rs).

- **A `resource` drops its fetch when it cancels, so the request aborts**
  (`runtime-vocabulary` minor, `runtime-shared` minor). On a dep change,
  `refetch()` or unmount, the in-flight fetch future is dropped at its next
  poll instead of running until the server answers. A `net` request or
  `#[server]` call inside it aborts on every target, a `robot::busy` guard
  held in it is released, and the robot stops counting the request, so a
  superseded search no longer holds `wait_settled`. A fetcher may now stop
  at any `.await`. **Migration:** keep writes out of fetchers (a cache
  write after the request, a save): move them into a `mutation` or a
  `spawn_then` from the code that triggers the load. The
  `net::cancel_token` + `on_cancel` wiring and `server::with_cancel` inside
  a fetcher are no longer needed and can be deleted; they still compile.
  [Migrating to request cancellation](docs/migrating-to-request-cancellation.md).

- **A Table's current cell clears when the reader leaves the table**
  (`idea-ui` minor, `table` minor; #3637). With `Table(cells = …)`, a mouse press
  outside the table and Escape on a selected cell set `current` to
  `None`, as a click away does in a spreadsheet. The press clears once
  its click has run, and only if nothing moved the cell meanwhile, so a
  toolbar button outside the table still reads the cell. An open editor
  is left alone (Escape closes it first). A finger tap outside does not
  clear it: the runtime has no app-level touch listener. A built table
  now knows its own box for this (the `table` SDK's new
  `TableBound::bind_surface`); before, every press counted as outside it.
  **Migration:** pass `TableCells::clear_on_leave(false)` to keep the
  cell, for a toolbar whose menu acts on it over a second press.
  [Table](crates/ui/idea-ui/src/components/table/mod.rs).

- **IconButton, and Select and Autocomplete rows, meet the 44 pt phone
  tap target** (`idea-ui` minor; #3638, #3612). Below the touch release
  (`Md`, or the app's `set_touch_target_release`) an `IconButton` of any
  size is at least 44 × 44 pt, as `Button` already was, and a dropdown's
  option row is at least 44 pt tall, as a `Menu` row already was, with
  its label centred. Wider layouts are unchanged.
  **Migration:** opt one IconButton out with
  `styles = IconButtonSlotStyles::default().root(no_touch_target())`.
  [Touch targets](crates/ui/idea-ui/src/touch.rs).

- **Unknown keys in `dev.toml` stop `idealyst dev`** (`idealyst-cli`
  minor; #3594, #3598). The top level and the `[cache]`, `[pubsub]` and
  `[jobs]` tables reject fields they don't know, and the error names the
  file and lists the accepted fields. A misspelt key used to be ignored.
  **Migration:** fix or remove the keys the error names. Use snake_case.
  [Hot reload](docs/hot-reload.md#configuring-dev-listeners).

- **`idealyst mcp design` moved to `design-mcp`** (`idealyst-cli` minor,
  `design-mcp` major). Install `design-mcp` on `PATH` and register it with
  `idealyst mcp install --design`. For one release `idealyst mcp design`
  forwards its arguments and stdio to `design-mcp` and prints a
  migration notice. [MCP README](crates/mcp/README.md).

- **`idealyst test` removes its native wrappers after the run**
  (`idealyst-cli` minor, `build-ios` minor, `build-web` minor, the other
  `build-*` patches). Generated wrappers for `idealyst test`, and for
  packages with a `smoke`, `probe` or `test` name segment, are deleted on
  exit, including failures, and the GPU tier removes its
  `idealyst-gpu-test` cache. Each native build keeps only its latest
  variant per app and platform, and a web build keeps the current
  `idealyst-web-<key>` plus the most recently used other key.
  **Migration:** pass `idealyst test --keep-build` to reuse native builds
  between runs. [Registry: generated wrappers](docs/registry.md#generated-wrappers).

- **Robot test ids must be unique for a single lookup** (#3370, #3368).
  Scope repeated ids with `within` or `nth`. Robot-test locators now support
  `find`, `part` and `wait_settled`. Runtime-vocabulary accepts owned ids and
  tracks component work through runtime-world and runtime-shared. Global
  and subtree waits include running stylesheet transitions on interactive
  backends. [Robot guide](docs/robot.md#waiting-on-a-component).

- **`idealyst test` builds its web app lean** (`idealyst-cli` minor, `build-web` minor; #3354).
  The run's web session is `idealyst dev --lean`: no hot-patch tier (no `hot-reload` feature,
  no function promoted into the table, so dead code is dropped), no debug info, and the served
  module without its `name` section. `robot` and the dev overlay stay in; panic messages keep
  their `file:line`; browser stack frames read `wasm-function[N]`. Every test loads the app, and
  a `--workers` page fetches and compiles the wasm on each load. Measured: `websites/website`
  served wasm 37.6 MB → 12.8 MB, load to first render 186–201 ms → 131–144 ms, build after an
  app-crate edit 4.4–6.1 s → 2.4–3.0 s; the robot-e2e demo 16.5 MB → 3.7 MB, its suite at
  `--workers 4` 10.1–11.4 s → 9.5–9.7 s. The lean build has a target directory of its own, so
  the first run after upgrading compiles the dependencies once. `idealyst test --dev-build`
  builds as before. `idealyst dev --lean` is new (conflicts with `--debuginfo`).
  `--debuginfo none` now also drops the `name` section from a dev build whose hot-patch tier is
  off; a hot-patch base keeps it. build-web: `strips_name_section`.
  **Migration:** none; pass `--dev-build` for named stack frames. See `docs/robot.md`.

- **`idealyst test --workers` shares one Chromium** (`idealyst-cli` minor, `robot-relay` major;
  #3285). Each worker's page was a whole headless Chromium of its own, about 1 GB, three
  quarters of it the browser's fixed processes (CrewForge). The run now starts one Chromium and
  gives each worker's page a browser context of its own (`Target.createBrowserContext`): its own
  cookies, storage, renderer process and device emulation. Every test browser launches with
  background and occlusion throttling off and without Chrome's built-in extensions that run a
  background page (17 of 44 renderers at 12 workers), and a page that reports itself hidden fails
  the size. Measured on the robot-e2e demo (33 tests, three device sizes), peak RSS of the
  browsers: 4 workers 4.6 GB → 2.1 GB, 8 workers 8.3 GB → 3.3 GB, 12 workers 12.3 GB → 4.6 GB.
  The runner tells each worker's relay its context with
  `runner_control {addr, engine, devtools: {port, context}}`, and the relay serves `load_url`, the
  cookie verbs, `open_page` and `screenshot` inside that context only; `clear_cookies` empties
  that context's jar alone. A run without `--workers` still drives a browser of its own. What a
  worker gives up: a context's HTTP cache is in memory and keeps no large entry, so a worker's
  page fetches the app's wasm on every load. Chrome caches no entry past 256 MiB in any tab
  (an eighth of the flag's ceiling), so a larger bundle was fetched on every load before as
  well: a load of a 752 MB wasm (stream, instantiate, call) from a debug `ServeDir` on loopback
  took 0.64–0.76 s in a context against 0.89–1.26 s in a browser's own tab. Under the cap a
  263 MB wasm loads in 0.19–0.22 s from a context against 0.14–0.17 s from a tab's cache.
  robot-relay: `cdp::capture`, `with_page`, `with_held_page` and `open_target` take
  `&[cdp::Reach]` (`cdp::profile_reach(dir)` is the old profile scan); `open_target` also
  returns the context an isolated tab was given; `runner::RunnerControl` gains `devtools`.
  **Migration:** none for a suite; code calling `robot_relay::cdp` passes
  `profile_reach(&dir)` where it passed `browser_ports(&dir)`. See `docs/robot.md`.

- **Robot actions wait until the app has settled** (`runtime-vocabulary` minor, `runtime-shared`
  minor, `net` minor, `test-net` minor, `robot-test` minor, every native backend patch; #3291). A
  screen draws first and fills in its data later, so a tap aimed where a control was landed on
  whatever slid into its place (CrewForge's `sheet_options_group_and_export_on_a_phone`). Over a
  transport, `click`, `tap_native`, `press_native`, `context_click`, `hover_native`,
  `drag_native`, `drag`, `key`, `type_text`, `set_toggle`, `set_slider` and `focus` now wait in
  the app until no `robot::busy` work, `net` request or finite animation is pending and the
  element held still for a frame, then act where it rests. Each action takes at least one frame
  longer. A wait that runs out (3 s by default) answers `not settled …` naming what is pending,
  without acting; robot-test sends it again until the test's timeout, asking each wait for no
  longer than the test has left and the call's I/O timeout allows. **Migration:** a test that
  taps mid-load on purpose adds `.no_settle()` (`"wait": false` over the bridge); work that
  never finishes and is not a socket or a timer (a long-poll request, an app's own forever
  loop) is marked `.background()`. See `docs/robot.md`, "Waiting until the app has settled".

- **Breaking: `ControlValue` gains `HandlerId`, and records carry their handler**
  (`runtime-vocabulary` major, `idea-ui` and `idea-ui-layout` minor, `design-model` minor; Nicho's
  call on 2026-12-14; #3193). A design model's handler lowers to `ControlValue::HandlerId(id)`,
  which a handler prop builds as what `runtime_core::previews::with_handlers`' resolver returns
  for the id (a no-op outside one), so a live design's press runs its model's actions.
  `idea_ui_layout::Action` and `idea_ui::Crumb` gain an `on_press` handler part in their preview
  control, so a handler inside a header's actions or a trail reaches them too. **Migration:** an
  exhaustive `match` on `ControlValue` outside the framework needs a `HandlerId(_)` arm (treat it
  as `Handler`); a `#[prop_control]` record that reads `Action`'s or `Crumb`'s group by position
  gains the trailing part.

- **Breaking: `ListStates` and `StateMessage` lines are `Reactive<String>`** (`idea-ui-layout`
  major; #3282). `StateMessageProps::title`, `ListStatesProps::no_match` and
  `ListStatesProps::failed_title` were `String` and are now `Reactive<String>`, so a line can
  follow a signal. A retyped pub field breaks code that builds or reads the props struct
  directly. Call sites in `ui!` (`StateMessage(title = "…")`, `ListStates(no_match = …)`) are
  unchanged. **Migration:** code that reads one of those fields as a `String` calls `.get()`; a
  struct literal that sets one passes `"…".into()` or a `Reactive`.

- **Breaking: every app's `Provides::id` changes once** (`remote-host` and `remote-bundle`
  major, Nicho's call on 2026-12-14; #3191). The compatibility
  rule gained plugin-point problems, so `remote_bundle::RULE` is 2. An OTA index answers per
  rule and id, so an app built with this version asks for fresh answers; nothing else changes
  for an app without points (`Provides::points` is left out of the id's JSON when empty).
  `Problem` gains `MissingPoint` and `PointShape` (an exhaustive enum: a `match` on it outside
  the framework needs arms for them), and `remote_host::remote::Options` gains `points`: an
  `Options { host_fns, trust }` literal needs `..Options::default()`.

- **Breaking: markdown is styled from theme-token slots, and `MdTheme` is gone** (`markdown`
  major; #2875, #2935). Markdown took a struct of literal hex colors and sizes, so an app
  restated its theme by hand, a theme switch didn't reach it, and spacing, line height and the
  heading and bold weights were fixed. Every element is now a slot of `MarkdownStyles`
  (`component_styles!`, written in the idea theme's tokens): `root` (its `gap` is the space
  between blocks), `paragraph`, `heading` (a `level` axis, h1–h6), `list` (gap between items),
  `list_item` (marker gap; `margin_left` is the indent per level), `list_marker`, `code_block`,
  `quote`, `table`, `table_header_cell`, `table_cell`, `rule`, and inline `strong`, `emphasis`,
  `strikethrough`, `code_inline`, `link`. Markdown follows the app's idea theme and re-tints in
  place on a theme switch on every host. A block's margins add to the gap around it.
  `MarkdownStyles::restyle(|s| …)` restyles a slot app-wide; `styles =
  MarkdownSlotStyles::default().heading(…)` per instance. The heading weight is the `heading`
  slot's `font_weight`, the bold weight the `strong` slot's. `line_height = Some(1.5)` sets the
  line height as a multiple of each element's font size. The defaults use the idea theme's sizes
  (body 14, h1 32), not markdown's old 16 base. **Migration:** drop `theme = …` (and
  `MdTheme::light()` / `dark()`); markdown follows the installed idea theme. `markdown(src, theme)`
  is `markdown(src)`, and `.with_style(rules)` is `.styles(MarkdownSlotStyles::default().root(rules))`.
  `MdTheme` fields map to slots: `text` → `root` color, `muted` → `list_marker` / `rule` /
  `table_*_cell` border colors, `heading` → `heading` color, `link` → `link` color,
  `code_fg`/`code_bg` → `code_inline` and `code_block` color/background, `quote_fg` → `quote`
  color, `base_size` → `root` font size, `heading_scale` → `heading` font sizes per `level` arm,
  `mono_family` → `code_inline` / `code_block` font family. `markdown::register` (and `defer`,
  `register_from_chunk`) also needs `IntrospectionOps`, which every backend has.

- **Android draws a child past its parent unless that parent states `overflow: hidden`**
  (`backend-android-mobile` minor; #2842). Android clipped each child to the child's own bounds
  unless every wrapper above it declared `overflow: visible`, so a word wider than its label, a
  badge, a shadow or a transformed child was cut where iOS and web draw it, and a rounded corner
  clipped children even with no `overflow` stated. Every container the backend builds is now
  unclipped, and a view that states `overflow: hidden` clips its own content to its outline
  (rounded when it has a radius); a radius alone clips nothing. Scrollers and lists still cut at
  their viewport, an image still crops its picture to its box, and a stack navigator keeps its
  transitions inside itself. `content_clip` (the Robot's clip read) reports `Hidden` only for a
  view that clips. **Migration:** a view that relied on Android's clip to hide an overhang states
  `overflow: hidden`, as it already had to on iOS and web; `overflow: visible` written only for
  Android can go.

- **A link in a selectable styled text opens on iOS and Android** (`backend-ios-mobile`,
  `backend-android-mobile` minor; #2900). A `selectable` styled text kept its links inert on both:
  only a label hit-tested its link runs. iOS adds a tap recognizer beside the `UITextView`'s
  selection gestures that takes only a touch starting on a link; Android's selectable text is now a
  `RustSelectableText` (a `TextView`) that watches the touch after `TextView` has it. On both, a
  tap on a link opens it through `on_link`, and a long press still selects. TalkBack's links menu
  reaches a selectable text's links too. On Android a write from any text's `on_link` now commits
  right away; it waited for the next unrelated event, because the link handler was the one
  author callback not wrapped to flush.

- **Breaking: markdown tables render as tables** (`markdown` major; #2905). The parser ignored
  GFM tables, so every cell's text ran together into one paragraph on every host
  ("KindOpened byExampleaskThe agent calls…"), joined to the text after the table. A table is now
  `MdBlock::Table { align, head, rows }` (with `MdAlign { None, Left, Center, Right }`) and mounts
  as one grid with a text node per cell: header bold, columns aligned across rows on every host,
  `:-:` / `--:` aligning a column's text, a long cell wrapping. A short row is padded and a long one
  cut to the columns, so a half-streamed table keeps its shape. `MdBlock` and `MdAlign` are now
  `#[non_exhaustive]`. **Migration:** a `match` on `MdBlock` adds a `_` arm. Also on web: a list
  marker no longer touches its item ("•First"; the space is the row's gap, not trailing spaces
  HTML collapsed), and `---` draws a full-width rule instead of a dot (the browser's `auto` side
  margins on `hr`).

- **Breaking: `KeyEvent` says whether an IME is composing and where the key came from**
  (`runtime-shared` major, and a major for each crate that re-exports `KeyEvent`:
  `runtime-vocabulary`, `runtime-core`, the backends; #2832). A field's `on_key_down` couldn't tell
  an Enter that confirms a Japanese or Chinese conversion from one that ends a line, or a phone's
  soft keyboard return from a physical Enter, and on iOS it saw no modifiers (Shift+Enter looked
  like Enter). `KeyEvent` gains `composing: bool` and `source: KeySource { Keyboard, SoftKeyboard }`
  (`#[non_exhaustive]`), and derives `Default`, `PartialEq` and `Eq`. **Migration:** a hand-written
  `KeyEvent { .. }` (usually in a test) adds `..KeyEvent::new(key)` or `..Default::default()`;
  `KeyEvent::new(key)` is the base for struct update from now on, so later fields are additive.
  Every backend fills both: web from `isComposing` or `keyCode` 229 (Safari's composition-ending
  Enter); macOS from the field editor's `hasMarkedText`; iOS from `markedTextRange`; Android from
  the composing span, with the source from `FLAG_SOFT_KEYBOARD` and the soft keyboard's editor
  actions; GTK from the widget's preedit; Windows from `VK_PROCESSKEY`. A browser can't tell a soft
  keyboard apart, so web always reports `Keyboard`; the GPU host has no IME yet and reports
  `composing: false`. iOS now reports a hardware keyboard's press from the field's `pressesBegan:`
  with its real modifiers (`PreventDefault` keeps it from the field), and the soft keyboard's
  edits from `shouldChangeText…` as `SoftKeyboard`, each key once. web-glue gains
  `KeyboardEvent::key_code` and `KeyboardEventInit::set_is_composing`. The remote codec carries
  the new fields (`CODEC_VERSION` 23).

- **Breaking: a styled text's run can be a link** (`runtime-shared` major, riding the same major
  as #2832's `KeyEvent`; #2883). `TextRun` gains `link: Option<String>` and now derives `Default`
  and `PartialEq`. **Migration:** a hand-written `TextRun { text, style }` adds
  `..TextRun::new(text)` or `..Default::default()`; `TextRun::new(text)` is the base for struct
  update from now on, so later fields are additive. `plain` / `styled` are unchanged. The remote
  codec carries the field and a text's `on_link` (`CODEC_VERSION` 24).

- **Text follows the OS text size on iOS and Android** (`runtime-shared` minor,
  `runtime-vocabulary` minor, `backend-ios-mobile` minor, `backend-android-mobile` minor; #2835,
  phase 2). Text drew at its designed size whatever the user had set in Dynamic Type or Android's
  Font size, except Android's unstyled labels, which Android scaled by itself, so one screen scaled
  half its text. Every `text` now follows the setting, live, with no rebuild: iOS through each
  size's nearest Apple text style (`UIFontMetrics`), Android through `Configuration.fontScale` and
  API 34's nonlinear curve. The default caps text at 2× its designed size with no floor; line height
  and letter spacing scale with it, padding and sizes don't. An unstyled text scales from 17pt
  (iOS) or 14dp (Android); Android's unstyled default is now dp, not sp, so only the framework
  scales it. Styled runs scale their own sizes. **To opt out**, call
  `set_text_scaling(TextScaling::fixed())` in the root component; to tighten the cap,
  `TextScaling::follow().max(1.5)`, or `font_scale: FontScale::Max(m)` on one text's style. See
  [docs/accessibility.md](docs/accessibility.md#text-size).

- **Buttons follow the OS text size, and a label's first style re-measures it** (`runtime-layout`
  patch, `runtime-vocabulary` minor, `backend-ios-mobile` minor, `backend-android-mobile` minor;
  #2835). A `button` with no style, or a style without a size, kept its label size; it now scales
  from the new `StyleOps::unstyled_button_font_size` (UIKit's 15pt title on iOS; Android's `Button`
  is now 14dp, not 14sp). And a node measured with no style that got its first style later (an
  unstyled label when the text size first changed) kept its old measured height, so its bigger
  text was clipped: `LayoutTree` now compares a node's first style with no style, not with nothing.

- **Text fields follow the OS text size too** (`runtime-vocabulary` minor, `backend-ios-mobile`
  minor, `backend-android-mobile` minor; #2835). A `text_input` or `text_area` with no style, or a
  style without a size, stayed at its designed size while the labels around it scaled. Fields now
  scale like text, from the new `StyleOps::unstyled_input_font_size` (default: the label size).
  Android's unstyled field is now 18dp, not 18sp, so only the framework scales it. An unstyled iOS
  text area now starts at 17pt, a text field's size, instead of `UITextView`'s 12pt.

- **Web text follows the browser's text size, and text CSS is written through `--iy-ts`**
  (`css` minor, `backend-web` minor, `runtime-vocabulary` minor; #2835, phase 4). Every px
  `font-size`, `line-height` and `letter-spacing` the web and SSR emit is now
  `calc(<px> * var(--iy-ts, 1))`, theme-token sizes included, and a `font_scale` writes the node's
  own `--iy-ts`. The web backend measures the browser's default font size live and sets `--iy-ts`
  and the root `font-size` on `<html>` under the app's `set_text_scaling` clamp, so a change is
  one variable write. Minted class hashes and SSG output change wherever text is styled; an
  unhydrated SSR page draws the designed sizes. Email keeps plain px. New `StyleOps::apply_text_scale`
  for a backend that `scales_text_itself`. See [docs/accessibility.md](docs/accessibility.md#text-size).

- **iOS scroll views measure their offset from the top of the scroll range**
  (`backend-ios-mobile` minor; #2852). UIKit insets a scroll view that sits under the status bar
  by the safe area, so at its top `contentOffset.y` is minus that inset (-68 under a Dynamic
  Island). `scroll_view`'s `on_scroll`, its handle's `scroll_to`, `ScrollOps::node_scroll` /
  `set_node_scroll` and the Robot's scroll port used that raw offset, so the top read -68 on iOS
  and 0 everywhere else. A navigator resetting a page to the top put its first 68 points under
  the status bar. They now add the leading `adjustedContentInset`, as the virtualizer already
  did: the top reads 0 on iOS as on every other backend. An app that compensated for the
  negative offset on iOS can drop the compensation.

- **Navigators reset and restore the scroll around their outlet** (`runtime-vocabulary` minor,
  `runtime-shared` minor, `web-glue` minor, `swap-navigator` / `stack-navigator` minor,
  `backend-web` / `backend-macos` / `backend-ios-mobile` / `backend-android-mobile` minor,
  `host-mock` minor; #2852). In a layout that wraps the outlet in a scroll view (`scroll_view {
  navigator_outlet() footer }`, one page scroller shared by every screen), opening a screen kept
  the previous screen's offset, and Back didn't return to where you were. Now every navigator
  moves the nearest `scroll_view` around its outlet (else the outlet itself), on every backend. A
  new screen starts at its top: a push, replace or reset, or a swap selection of a screen that
  isn't kept. A pop, a swap's Back (`back_history`), the browser's Back/Forward, and a kept
  (`LazyPersistent`) swap screen shown again each restore the offset that screen was left at.
  Re-selecting the shown screen leaves the scroll alone. A navigator nested in a screen scrolls the
  page its parent scrolls, and only the navigator that changed acts. A stack with a native
  presenter leaves scroll alone. Opt out per navigator with `.scroll_restoration(false)` (new on
  `swap_navigator` / `stack_navigator` and the `SwapBuilder` / `StackBuilder` SDK traits) for
  screens that keep their own position (a chat, a feed). An app that scrolled its page to the top
  from `on_defer(active_route, …)` can drop that. A restore is written again after the next
  layout pass, through the new `LifecycleOps::after_next_layout_pass`. It defaults to a
  microtask; macOS, iOS and Android run it after their deferred pass, through the new
  `runtime_shared::after_layout` queue, because their scrollers clamp an offset to the outgoing
  screen's content size until then. The web URL-sync service no longer keeps scroll offsets
  itself. It sets `history.scrollRestoration = "manual"` (new `History::scroll_restoration` /
  `set_scroll_restoration` in web-glue) so the browser doesn't restore the document's scroll on
  top. Android's `ScrollOps` now answers `node_scroll` / `set_node_scroll`. The remote codec's
  navigator nodes carry the flag (`CODEC_VERSION` 22). The host mock's scroll handle now moves
  the offset `node_scroll` reports, and it gains `Harness::run_layout_pass`.

- **One registration hook for every target, and lint for an SDK left out of it**
  (`runtime-vocabulary` minor, `runtime-core` minor, `runtime-scene` minor, `backend-ssr` /
  `backend-email` / `dev-server` patch, `canvas-native` / `canvas-vello` / `canvas3d-wgpu` /
  `canvas-core` / `canvas3d-core` / `svg` / `form` minor, `build-ios` / `build-ssr` /
  `build-runtime-server` / `lint` / `idealyst-cli` minor; #2853). An app now registers its SDKs in
  one function, `pub fn register_scene_extensions<H: AllCaps + 'static>(registry: &mut
  Registry<H>)` (`runtime_core::{AllCaps, Registry}`, also on `idealyst::`), and every boot path
  calls it: web, native, GPU, the SSR/SSG wrapper and the runtime-server sidecar. Each SDK's
  `register` picks the handler a host supports. A native leaf is picked by registry type, as
  before. The kind of host comes from the new `caps::AppEnvOps::OUTPUT: HostOutput`
  (`#[non_exhaustive]`): `Live` (the default), `Document` (`SsrBackend`, `EmailBackend`) or
  `Recorded` (the dev recorder). `canvas_native::register` and `canvas_vello::register` install
  canvas-core's bare-`<canvas>` handler on a `Document` host, and so does
  `canvas3d_wgpu::register` with canvas3d-core's; none of them probes the GPU there, and
  canvas-vello steps aside on `Recorded`. `svg::register` and `form::register` are generic on
  wasm32 too, so a generic hook can call them. Catching a missed SDK early: `idealyst lint` and
  the MCP's `lint_project` have a crate-level `unregistered-sdk` rule (warn). It names each
  payload SDK in `[dependencies]` that a definition of `register_scene_extensions` never
  registers, following local helper calls and `use … as register_scene_extensions`. The realize
  panic for an unregistered payload now names the SDK crate (from the payload's type path, or a
  `name_registration` hint; canvas and canvas3d record theirs) and says to call
  `<sdk>::register(registry)` from `register_scene_extensions`. `idealyst new` scaffolds no
  `sidecar` feature and no `dev-server` dependency, and `idealyst new --library` generates one
  generic `register`. **The old hooks keep working for this release.** The SSR wrapper calls
  `register_ssr_scene_handlers`, and the sidecar calls `register_scene_extensions_recorder`,
  when the app still exports one. The wrappers detect a hook by parsing the app's lib root
  (`[lib] path`, default `src/lib.rs`) with `syn` at wrapper-generation time: a top-level
  `pub fn` with that name, or a `pub use … as` that exports it (`build_ios::app_hooks`).
  Otherwise they call `register_scene_extensions`. They enable the app's `ssr` / `sidecar`
  feature only when the app declares it, so a one-hook app needs neither.
  **Migrating an app:**
  (1) Make `register_scene_extensions` generic with `H: AllCaps + 'static`, and give it every
  `register` call the other hooks made.
  (2) Delete `register_ssr_scene_handlers`, `register_scene_extensions_recorder` and any
  cfg-gated `register_extensions(&mut Backend)`; no wrapper has called the last since the scene
  registry replaced the backend extension table.
  (3) Drop `canvas_core::register_ssr` / `canvas3d_core::register_ssr` calls; the renderer's
  `register` covers SSR now.
  (4) Remove the `sidecar = ["dep:dev-server"]` feature and the optional `dev-server`
  dependency. Keep an `ssr` feature only if the app's own code uses it.
  (5) Run `idealyst lint`.
  A hand-written entry point (no CLI) passes the same hook to each target's host function; see
  `docs/registration.md`. Checks: the wrapper tests `wrapper_falls_back_to_a_legacy_ssr_hook` /
  `wrapper_uses_newcore_entries_and_the_one_hook` (build-ssr) and
  `sidecar_wrapper_falls_back_to_a_legacy_recorder_hook` / `sidecar_wrapper_calls_the_one_hook`
  (build-runtime-server); `build_ios::app_hooks` tests; codeblock's
  `one_hook_ssr` (an SSR render with only the one hook renders the code block); canvas-native's
  and canvas-vello's `regression_one_hook_ssr_renders_a_canvas_element`, and the no-GPU-probe tests
  in canvas-vello and canvas3d-wgpu; lint's `sdk_registration` tests and
  `lint_path_reports_an_unregistered_payload_sdk`; runtime-scene's
  `regression_unregistered_payload_advice_names_the_sdk_and_the_hook` and
  `unregistered_framework_payload_panic_points_at_the_builtin_set` (a missing builtin gets the
  builtin-set advice, not an SDK name); dev-server's
  `the_one_hook_coerces_to_the_recorder_seam`.

- **The GPU window draws only when something changed, and slows down in the background**
  (`host-winit` minor, `render-wgpu` patch; #2840). A timer or async continuation no longer
  redraws the window by itself: a frame is drawn when a scene write asks for one, so an app with a
  polling timer draws nothing while idle. A blinking caret and a spinner book the frame they next
  need (the next blink; a spinner step every 33 ms) instead of keeping every display refresh
  drawing. A window behind another app's draws and pulses `raf_loop` at most 20 times a second, and
  a covered one once a second (its `raf_loop` pulse stays at 20 a second, so animations keep real
  time); input to the window, Robot input included, lifts the limit for 250 ms. `raf_loop` clients
  also stopped running on every timer wake, where a loop's own flush timer ran it again as fast as
  the main thread could spin. Measured on an M-series Mac with `cargo run -p host-winit --example
  idle_frames`: an idle 250 ms timer 5.5 → 0 frames/s; a focused caret 118 → 2 frames/s (GPU 55 →
  1.6 ms/s); a spinner 118 → 22 frames/s (56 → 13 ms/s); an animated opacity 118 → 52 frames/s
  (60 → 39 ms/s), and 18 frames/s while unfocused. Upgrading: a backend write that changes what
  draws must call `render_wgpu::request_redraw()` (every built-in one does); code that relied on a
  timer tick to repaint something drawn from outside the scene must ask too. Checks: host-winit's
  `pacing` and `frame_request_tests` and `scheduler::regression_timer_wake_ticked_raf_loops`, and
  render-wgpu's `regression_focused_caret_redraws_every_display_frame` /
  `regression_spinner_redraws_every_display_frame`.

- **Menu bar and toolbar on every desktop host, the GPU host included** (`menu` major, `toolbar`
  major, `runtime-shared` minor, `host-winit` minor, every backend patch). Both SDKs now find the
  window through `runtime_shared::host::main_window()`, which host-winit records too, so a menu bar
  and a toolbar show on `--gpu` on macOS and Windows. Their clicks flush through the new
  `runtime_shared::host::request_flush()`, which each backend installs at start: a menu item that
  set a signal used to leave the write staged until something else flushed. Upgrading: write
  `menu::install(spec)` and `menu::install_reactive(|| spec)`, without the backend argument or the
  `with_global_backend` wrapper. `toolbar::flush_pending` is gone (delete the call); the toolbar's
  in-tree node is an empty view, which on Windows takes the toolbar's height, so mount it first in
  the root column. Checks: the `menu` and `toolbar` unit tests, and `menu-demo` / `toolbar-demo`
  clicked on macOS with and without `--gpu`. Design: `docs/proposals/desktop-chrome-sdk.md`.

- **A word too long for its box stays whole on iOS, Android and macOS** (`backend-ios-mobile`,
  `backend-android-mobile`, `backend-macos` minor; `backend-apple-core` minor). UIKit, Android's
  `StaticLayout` and AppKit split a word wider than its line between characters, so a narrow
  upper-case table header drew "ACTIV" / "E" (#994). A label now breaks lines only where line
  breaking allows (spaces, after a hyphen, between CJK ideographs): a longer word stays on one
  line and overflows the box's end edge, as on web and the GPU renderer. Its text measures that
  wide (min-content is the longest word), and the native label widens to it at the end edge, so
  a background on such a label covers the word. A label with `max_lines` still truncates in its
  box. Whether the overflow shows past the parent is the parent's `overflow`: on Android a parent
  clips unless the whole chain above the label declares `overflow: visible`, as for any overhang.
  Upgrading: a narrow label that relied on breaking mid-word now overflows instead; give its box
  room or a `max_lines`. Checks: `backend-apple-core`'s `word_overflow` tests, `backend-macos`'s
  `word_overflow` AppKit test, and `crates/backend/android/mobile/tests/word-overflow/run.sh` on
  a device.

- **A phone header keeps two verb glyphs, the primary's counted** (`idea-ui-layout` minor).
  `HEADER_MAX_KEPT_ON_PHONE` (one kept glyph, whatever else was in the row) gives way to
  `HEADER_MAX_PHONE_GLYPHS` (2): beside a primary a phone keeps one `keep_on_phone` verb as
  before, and a header with no primary now keeps two. `HEADER_MAX_KEPT_ON_PHONE` is deprecated.
  Upgrading: a primary-less header that marked a second verb `keep_on_phone` now shows it
  as a glyph; drop the mark to keep it in the ⋮.

- **A Content page rules its header once the body has scrolled** (`idea-ui-layout` minor).
  Content scrolled under a `Content` page's header with no edge between them. While the page
  scroller is off the top, a 1 px rule in `color.border` (a table head row's) now fades in along
  the foot of the header block (header and toolbar) over 250 ms, and fades out back at the
  top. A body that fits never shows it, nor does an overscroll bounce; it lies over the
  block's last pixel, so nothing shifts. `Table` and `Blank` pages are unchanged. Upgrading:
  drop a screen's own scrolled-header border.

- **The kit's way back is a back arrow at phone width on every platform** (`idea-ui-layout`
  minor). `HeaderWayBack` with `WayBack::Auto` drew the trail on the web and the desktop at
  every width, folded into "…" on a phone, so going back took two presses (open the sheet,
  pick the crumb). Below 640 it now draws the back arrow on every platform, as on iOS and
  Android; from 640 up the web and the desktop keep the trail, and crossing 640 swaps them.
  An arrow with no `on_back` (an `Auto` one, or `form = WayBack::Arrow`) draws the trail
  instead of an empty view. Upgrading: drop a breakpoint switch that passed
  `form = WayBack::Arrow` below `Sm`; pass `form = WayBack::Trail` to keep the folded trail on
  a phone.

- **A web app fills the visible viewport and ignores double taps** (`css` minor, `backend-web`
  minor, `backend-ssr` minor, `build-web` patch, `idealyst-cli` patch). Two phone-browser
  defaults the web backend now owns, seen in iOS Safari. `html, body` are `100dvh` tall (with
  a `100%` fallback): `100%` is the large viewport there, and since an app scrolls inside its
  own `scroll_view` the toolbar never collapses, so it covered the bottom of every screen. And
  every element gets `touch-action: manipulation` (zero specificity): iOS ignores
  `user-scalable=no` and zoomed the page when a button was pressed twice quickly. Panning and
  pinch zoom are unchanged, and a node with a touch handler keeps its `touch-action: none`.
  The backend installs both rules in its own sheet, after the page's `<style>`, so an app's
  own `index.html` `height: 100%` is replaced; the SSR shell and the default and scaffolded
  `index.html` carry the same rules for the first paint (the SSR mount is `height: 100%`, no
  longer `100vh`). The default and scaffolded `index.html` viewport meta also carries
  `maximum-scale=1`, so iOS no longer zooms the page when a field under 16px takes focus (the
  user can still pinch). Upgrading: drop an app-wide `100dvh` or `touch-action` workaround,
  and add `maximum-scale=1` to the viewport meta of your own `index.html`.

- **A sized scroll viewport keeps its size on native** (`runtime-layout` major). A
  `flat_list`, virtual grid or vertical `scroll_view` given a `height` (a horizontal list: a
  `width`) is that size on iOS, macOS, Android, Linux, Windows and wgpu, as it already was on
  web. The fill seed native backends give a viewport (`flex_basis: 0` + `flex_grow: 1`) shadowed a
  bare `height`, so a list styled 400 tall filled the screen; it now gives way to a definite px
  size on the scroll axis unless the author sets `flex_basis` or `flex_grow` themselves. An
  unsized viewport still fills its parent, `max_height` still caps it, and a cross-axis size
  leaves the fill alone. Upgrading: an app that set `height` and relied on it being ignored (the
  viewport filling) drops the `height`; an app that wrote `flex_basis` + `flex_grow: 0` or
  `min_height` = `max_height` to pin a size can use `height`.

- **A GPU `flat_list` / `virtualizer` scrolls and is windowed** (`render-wgpu` minor,
  `runtime-layout` minor). It mounted every row into a container that did not scroll; it is now
  a scroll view over a grid of the rows near the viewport, with the same behaviour as the other
  backends: `VirtualizerHandle` (`scroll_to_index`, `scroll_to`, `scroll_offset`,
  `scroll_to_end`, `is_at_end`), `on_scroll`, `on_end_reached`, lanes and the horizontal axis,
  `Known` sizes as row slots and `Measured` rows measured before the frame that shows them. The
  first row in view keeps its place when rows above it change, as on web, and
  `ListAnchor::End` (`on_at_end`, `on_start_reached`) applies. Rows mount from the frame's
  layout step, now public as `render_wgpu::lay_out`, so a headless test runs it to mount rows
  without a GPU. `WgpuBackend::layout_frame` reads a node's laid-out frame.
  `LayoutTree::set_backend_size` sets a backend's size slot under the author's style. Row state
  still does not survive a data change on this backend (a full refill).

- **A web `flat_list` keeps what is in view where it is** (`backend-web` patch). A row above
  the viewport that is measured or changes size, and rows inserted or removed above it, now move
  the scroll offset by the same amount, so the first row in view stays put; the list's rows are
  absolutely positioned, which turns off the browser's own scroll anchoring. A list at its end
  stays at its end when rows above it change. A `Measured` row is measured in a microtask after
  it mounts, before the frame paints, so the first frame after `scroll_to_index` (or a scroll
  into unmeasured rows) shows rows at their real sizes instead of their estimates. Code that
  compensated by hand (re-scrolling after older items load, revealing a list a few frames after
  a jump) can drop it. The scroll offset an anchoring move produces is reported to `on_scroll`.
  A hidden `Measured` list (under `display: none`, or detached) keeps its rows' sizes instead of
  measuring every row as 0.

- **The GPU backend lays out and draws text with its own text layer** (new crate `render-text`,
  `render-wgpu` major, `ios-sim` and `android-sim` patch). glyphon and cosmic-text are gone:
  `render-text` shapes (harfrust), breaks lines and bidi-orders (the Unicode tables), and
  rasterizes outlines, color glyphs and emoji bitmaps (skrifa) itself, and `render-wgpu` owns
  the glyph atlas and the glyph draw (`text_draw`). Variable fonts now take their optical size
  from the font size, as browsers do (`font-optical-sizing: auto`), so San Francisco body text is
  as wide as web's (it was about 6% narrower) and headings as tight. A line wider than its box
  stays at its start and overflows the far side, as CSS lays it out. Breaking for code outside
  the engine: `Painter` methods and `StagedText` take `render_text::Buffer`, `TextBounds` is
  `render_wgpu::text::TextBounds`, and `TextCtx`/`render_text` moved to
  `render_wgpu::text_draw`. A buffer is laid out when it is set (`set_text`, `set_size`,
  `set_align`), so there is no `shape_until_scroll` and no `Shaping` argument.

- **The GPU backend picks which scroll view a wheel or drag moves, as browsers do**
  (`render-wgpu` patch). A new gesture goes to the innermost scroll view under the pointer that
  can move along the gesture's main axis, passing outward over one at its end, one with nothing
  to scroll, or one on the other axis, and then stays with that scroll view until the wheel is
  idle for 300 ms or the drag ends. Scrolling a page no longer stops when a code block or table
  slides under the cursor, and a vertical wheel over a horizontal scroller scrolls the page
  instead of the scroller. Shift turns a vertical wheel horizontal on every platform.
  A trackpad gesture follows its phases (`render-api` major: `ScrollEvent` has a `phase`, a
  `ScrollPhase`, which the winit shell fills from macOS and the web shell leaves `Unknown`):
  the fingers going down start a new gesture where they are, even while the last one is still
  coasting, and the momentum after a fling stays with the scroll view the fingers moved. A
  shell that builds `ScrollEvent` must set `phase`.

- **Context follows the tree** (`runtime-world` and `runtime-scene` minor, `runtime-vocabulary`
  and `remote-host` patch). A `provide` made while a tree builds is visible to what is built
  inside its provider: the rest of the providing body, the components it builds, the nodes
  they mount, regions among them when they rebuild later, and effects created there. A sibling
  built after the provider returns no longer sees it, and nor does a part of the tree built
  elsewhere. Before, context was a per-type stack and `inject` returned the newest live
  provision anywhere. So after a deep link into a nested screen, a dialog at the app root
  injected the hidden screen's `ScreenNav` and hid itself (its field was 0×0 on macOS), and a
  screen region rebuilt later could read another kept screen's nav. A provision with no owner
  (`unscoped(|| provide(v))`, `World::provide`) or made outside any tree (app setup, a test)
  stays world-wide, below any tree provision of the type. Outside a tree (an event handler, a
  timer) `inject` still returns the newest live provision. `provide_overlay_insets` now reaches
  only the overlays its provider builds: a screen pushed above no longer inherits it. New:
  `runtime_world::ContextFrame`, `context_frame()` and `context_scope()`, for code that builds
  part of a tree outside a component body. A remote bundle built against this kernel needs a
  host with the three new `ctx_frame_*` kernel imports.

- **A short tap on a Tooltip or HoverCard trigger reaches the row around it** (`runtime-shared`
  major, `backend-web`, `backend-macos`, `backend-ios-mobile`, `backend-android-mobile`,
  `backend-windows`, `render-wgpu`, `runtime-vocabulary` and `host-mock` minor, `idea-ui` and
  `gesture` patch). A handler can now watch a press without owning it: `TouchResponse` has an
  `observe` flag (`TouchResponse::OBSERVED`). An unconsumed `Began` with it makes the view an
  observer. An observer hears each later phase before the owner above it, and takes the press
  over by consuming a `Moved` or `Ended`, after which the owner and the other observers hear
  `Cancelled` instead. `LongPressRecognizer` observes until it fires and then consumes. Before,
  it consumed `Began`, so the long-press on a Tooltip or HoverCard trigger owned every press, and
  a short tap never reached a tappable table row around it. Buttons, links, pressables and
  toggles still swallow an ancestor's tap; tap and pan are unchanged. Every backend routes the
  rule, and the robot's `click` and held presses do too. `runtime_shared::touch::router::TouchRouter`
  is the rule as data, for backends that walk the chain themselves. **Breaking:** a
  `TouchResponse { consumed, claim }` struct literal no longer compiles. Use the constants, or
  `a.or(b)` to merge two replies. Linux has no touch ownership at all (every `on_touch` widget
  hears every press), so a long-press there doesn't cancel the row.

- **Maps and canvas apps on web build without the wasm-bindgen CLI** (`maps-web` major,
  `canvas-native` major, `maps` minor, `canvas-vello` patch, `web-glue` patch). `maps-web` no
  longer has the deprecated `build_map_iframe -> web_sys::Element` or a web-sys dependency; use
  `build_map_element`, which returns a `web_glue::dom::Element`. `maps::register` is one generic
  `register<H>` on every target that picks the web, iOS or placeholder handler by the registry's
  type, so it works as an app's `register_scene_extensions` under `idealyst::entry!` (new
  example: `crates/sdk/client/maps/examples/maps-demo`); `start_in("#app", maps::register, app)`
  still compiles. `canvas-native` drops the `web-sys-canvas` feature: `make_2d_rasterizer` and
  `publish_capture_stream` are always public on web and take a `web_glue::dom::HtmlCanvasElement`.
  A caller holding a web-sys canvas crosses it with `web_glue::bridge::from_bindgen`, as
  canvas-vello now does. Neither crate links wasm-bindgen, so their apps build in own mode.
  Internal: the website's standalone wasm-pack entry (`standalone-web`, `standalone.html`) is
  gone and its own DOM calls use web-glue; the conformance example drops an unused wasm-bindgen
  dependency; the `newcore-web-smoke` and `newcore-canvas-smoke` crates are retired (backend-web's
  and canvas-native's browser suites cover them).

- **A screen kept behind the one on show knows it is not shown** (`runtime-vocabulary`).
  Navigators keep visited screens alive, and several can share a route (`/items/1` behind
  `/items/2`). `ScreenNav::is_shown()` (tracked) and `is_shown_untracked()` say whether a screen
  is the one in front, inside a screen that is itself in front. Three things now follow it
  instead of comparing route names: `active_query()` is `None` for a kept screen of the same
  route; a screen's portals hide while it is behind, including inside a nested navigator
  whose screen is behind; and an `on_key` registered in a screen ignores key downs while the
  screen is behind (key ups still arrive). Before, every kept screen of the shown route
  answered, so a `T` shortcut opened one dialog per project page visited. `ScreenNav` now has a
  private field, so it can no longer be built with a struct literal; only navigators make one.
- **`idealyst dev` runs in local mode by default** (`idealyst-cli` major, `mcp-server` minor).
  Each platform builds and runs the app itself, which is what `--local` used to ask for; on web
  the page runs the real wasm build. `--runtime-server` runs through the sidecar instead, and
  `local = false` in `[package.metadata.idealyst.dev]` makes that the project's default.
  `--local` is still accepted, names the default, and overrides a project's `local = false`;
  the two flags conflict. The MCP's `run_dev` takes local mode unless told `local: false`, and
  always names the mode to the CLI (`--local` or `--runtime-server`), so an older CLI still
  launches local mode from it.

- **Menu rows are 44 pt tall on a phone, and `Menu` can open in a bottom sheet** (`idea-ui`
  minor, `idea-ui-layout` patch). Menu rows (`MenuItem`, flyout and sheet rows) are now at least
  44 pt tall below `Md`. `Menu` takes `sheet_on_phone` (default `false`): set it and, below `Sm`,
  the rows open in a bottom sheet instead of a panel anchored to the trigger, with `header` pinned
  at the top, `footer` at the bottom, and the scrim, Escape and back closing it even without
  `on_dismiss`. A sheet menu needs no `target`. A `SubMenu` in that sheet opens on a press and
  shows its entries in a second sheet over the menu's, under a back row; hover opens nothing
  there. A menu without it keeps the anchored panel, with its press-drag and hover flyouts, at
  every width. `ActionMenu` and `ActionMenuSurface` are now a `Menu` with the sheet on, so their
  phone rows follow the menu's (44 pt, 16 px icons), and a closed one no longer keeps a sheet
  mounted.

- **A target dir no build has used for 30 days is removed automatically** (`idealyst-cli` minor,
  `build-ios` minor). Every build the CLI runs now lists its target dir in
  `~/.idealyst/build-dirs/` with when it was last used, and a listed dir unused for 30 days is
  deleted the next time any build on the machine runs. This is what finally removes an isolated
  session's copy under `target/isolated/<key>/`, or the builds of a checkout you stopped working
  in; the cost is a cold build if you come back later. Only dirs built by this CLI or newer are
  listed, a dir a build holds is skipped, and a listed path that is not a cargo target dir is
  never deleted. Set `IDEALYST_BUILD_DIR_TTL_DAYS` to change the age (`0` turns it off) and
  `IDEALYST_BUILD_BUDGET_GB` to also cap what all listed dirs hold together (off by default;
  least recently used first, never a dir used in the last day).

- **Navigators take Back before the app's `on_back` handlers, and the desktop back shortcut pops
  a stack** (`runtime-shared` minor, `runtime-vocabulary` minor). A stack navigator with no native
  presenter took Android's Back through an ordinary app handler, so an `on_back` registered after
  it (a screen's) ran first; navigators now register in their own band, offered Back before every
  app handler, as a native presenter takes it in the platform. On macOS, Windows and Linux,
  Cmd+[ / Alt+Left, the Browser Back key and a mouse's back button now go to those navigator
  handlers (and only them — app `on_back` handlers still never run on a desktop): a stack with a
  pushed screen pops it there, which it did not before. The web is unchanged (the browser owns
  those keys). `SwapNav` gained `can_go_back` and `back`, and the remote wire's swap-navigator node
  and `SwapNav` carry them, so a struct literal of `SwapNav`, and a remote bundle built against the
  previous wire, need updating.

- **On web, a portal root's `z_index` orders it among the portals** (`backend-web` minor, `css`
  minor). The web portal root carried an inline `z-index: 1000` that beat any `z_index` in the
  portal's style, so a portal's `z_index` did nothing on web while iOS, macOS and Android stacked
  portals by it. The base `z-index: 1000` is now a zero-specificity rule
  (`css::PORTAL_ROOT_RESET`), so a portal style's `z_index` replaces it. A portal whose style sets a
  `z_index` below 1000 can now sit under app content that sets a higher one; give it 1000 or more,
  or leave `z_index` unset.

- **iOS text breaks lines as every other backend does** (`backend-ios-mobile` patch). A `UILabel`
  moved a word down so the last line never held one word alone; the web, Android and iOS text
  views never do. Text on iOS now keeps a lone last word where the others do, so a paragraph wraps
  the same on every backend, and plain and styled text wrap alike. It also keeps a `code_editor`'s
  caret on the word it edits after a wrap. Expect a one-time re-wrap wherever a line ended on a
  single word.

- **`Notification` has new public fields** (`notifications` major). `actions`, `priority`, `sound`,
  `group`, `image` and `alert_once` joined it, so a struct literal of `Notification` no longer
  compiles; build one with `Notification::new(title, body)` and its setters. On web, re-posting an
  id now shows a new banner each time, as on every native platform, including after the user
  swiped the previous one into macOS Notification Center.

- **With no `assets` list, a web bundle ships only the conventional web folders** (`build-web`,
  `idealyst-cli`). `assets/`, `public/`, `static/`, `fonts/`, `images/`, `img/`, `icons/` and
  `media/` ship, plus top-level files of a web type (`favicon.ico`, `robots.txt`, css,
  `manifest.json`). Every other folder stays out, and the build names each one it left out. Every
  folder the denylist didn't name used to ship, so a workspace's `crates/` (its `.rs`), `docs/` and a
  `deploy/terraform` with its tfvars went into the public bundle. To ship another folder, list it in
  `[package.metadata.idealyst.app.web].assets`.

- **On a phone, pickers and popovers open in a bottom sheet** (`idea-ui` minor). Below `Sm`,
  `Select` lists its options, `Autocomplete` searches (its own input at the top of the sheet),
  `DateInput`, `DateTimeInput`, `DatePicker`, `DateTimePicker` and `DateRangePicker` show their
  calendar, and `Popover` shows its contents in a bottom sheet instead of a panel anchored to the
  trigger, where a thumb could not reach it and the screen's edge clipped it. The width at the
  moment it opens decides. Each takes `sheet_on_phone = false` to keep the anchored panel at every
  width.
  The sheet exists only while open, slides in and out like any sheet, and takes no presses while it
  leaves. Its scrim, Escape and back close it; a `Popover`'s sheet closes even without
  `on_dismiss`.

- **`LocationError` has `ServicesOff` and is `#[non_exhaustive]`** (`location` major). Location
  switched off for the whole device is told apart from "no fix yet" on Android, iOS and macOS. An
  exhaustive `match` needs a `_` arm.

- **On native, an unset `position` is CSS `static`** (`runtime-layout` minor, every Taffy backend
  patch). A `position: absolute` box resolved against its direct parent on native and against its
  nearest positioned ancestor on web. Native now does what web does: `relative`, `absolute`,
  `sticky` or a non-empty `transform` makes a box a containing block, an unset `position` does not,
  and `top` / `left` on an unset `position` do nothing. An absolute box that relied on an unstyled
  parent moves to where web already put it; give that parent `position: relative` to keep it.
  On macOS and iOS a box that now lies outside its parent's frame paints there but takes no
  presses there, since both hit-test inside the parent. See `crates/runtime/layout/README.md`.

- **On native, leaving a variant drops the layout properties it declared** (`runtime-layout` minor,
  every Taffy backend patch). A variant `off { width: 0, height: 0 }` left the node 0×0 after the
  flip to an `on {}` that says nothing about size. Each restyle is now the node's complete style,
  as a class is on web: a property it leaves out goes back to the value from before the author
  declared it. A navigator given a style keeps only what that style declares, as on web. Custom
  backends call `LayoutTree::set_author_style` for the author's style and keep `set_style` for
  their own layers.

- **A theme in Auto follows the OS while the app runs** (`runtime-shared` minor,
  `runtime-vocabulary` minor, `idea-theme` minor, `backend-web`, `backend-macos`,
  `backend-ios-mobile`, `backend-android-mobile`, `backend-windows`, `backend-linux` patch).
  `color_scheme()` was read once at mount, so an app in `ColorScheme::Auto` kept its launch
  theme when the OS switched (the macOS sunset schedule, iOS Control Centre, Android's dark
  theme, a browser following the OS) until it reloaded. Now:
  - `install_idea_theme_schemes(light, dark)` and `set_idea_color_scheme(ColorScheme::Auto)`
    swap to the matching member when the OS switches. `Light` / `Dark` stay put, and installing
    a theme of the app's own (`install_idea_theme`, `set_idea_theme`,
    `install_idea_theme_reactive`) ends the following.
  - `Tokens::follow_system(light, dark)` follows the same way; an explicit `install`, `set` or
    `install_reactive` of that theme ends it.
  - New `system_color_scheme() -> ReadSignal<ColorScheme>` for app-local colours (tokens pushed
    with `update_tokens`): read it in an effect.
  - Backends report changes with the new `runtime_shared::backend::report_color_scheme`
    (observers: `runtime_shared::host::observe_color_scheme`): web on the media query's
    `change`, macOS by observing `NSApp.effectiveAppearance`, iOS from a host view's trait
    changes (ignored in the background, where iOS renders its snapshots in both styles), Android
    from `onConfigurationChanged`, Windows on `WM_SETTINGCHANGE`, Linux from the desktop portal.
  - Windows and Linux report a scheme at all for the first time (both said `Auto`): Windows reads
    `AppsUseLightTheme`, Linux the portal's `org.freedesktop.appearance` `color-scheme`. An app
    there with `follow_system` or `Auto` now launches dark on a dark desktop.
  - `install_current_color_scheme` is now a report: observers hear it when the value differs.

- **`Colors` gains `table_surface`** (`idea-theme` major, `idea-ui`). A new `color-table-surface`
  token is a framed `Table`'s own fill: its frame, its frozen body cells, its rows behind a drag,
  and its `TableCards` cards. It follows the theme's `surface` (the stock themes set it to the
  `color-surface` token), so nothing looks different until an app sets it, a custom `surface`
  included; a `Plain` table keeps `surface`. Setting it is how an app fills framed tables
  apart from the page. Before, that took a restyle compound on the frozen cells, which beat the
  row tones (restyle compounds land after the sheet's), so every tone and the footer had to be
  restated after it. Code that builds a `Colors { .. }` literal must add the field, and
  `CANONICAL_NEUTRAL_TOKENS` has 20 entries.

- **The idea theme has a control fill, a near-white primary surface, gray neutrals, and round buttons**
  (`idea-theme` major, `idea-ui` minor). Every app on the stock theme looks different after
  upgrading:
  - `Colors` gains a field, `control` (`color-control`): the fill of an uncoloured control. A
    `Field`, `Select` and `Autocomplete` box now paints it where it painted `surface`, and an
    `Outlined` `Button` / `IconButton` rests on it where it was transparent, and a `Regular`
    `Card` and a `SegmentedControl`'s selected segment paint it where they painted `surface`
    (the segmented track is now `background`). An outlined `Tag`,
    `Chip` or `Alert` is unchanged. Code that builds a `Colors { .. }` literal must add the field.
  - The light theme's `surface` is `#fcfcfb` (was `#ffffff`) and its `background` `#f1f1f0` (was
    `#f6f7f9`): the white `control` is a subtle step on the surface, and the ground a clear step
    behind it. The dark theme's `control` is `#1e1e1d`, a step lighter than its surface.
  - Both themes' neutrals are grays with a trace of warmth where they were blue-leaning slate:
    surfaces, text, borders, the overlay, the shadow, the table header, the dark table row tones,
    and the `secondary` and `neutral` intents. The other intents and the palette are unchanged.
  - `Button`'s default `shape` is `Pill` (was `Md`). Pass `shape = shape::Md` for the old corners,
    or restyle the default once: `ButtonStyles::restyle(|s| s.root().arm(ButtonShape::Pill, …))`.
  - To keep the old look app-wide, set the old values back on your theme, starting with
    `surface = #ffffff`, `background = #f6f7f9` and `control = #ffffff`.

- **The idealyst MCP advertises 44 tools instead of 87: families are one tool with an argument**
  (`mcp-server` major, `mcp-catalog` patch, CLI). The tool definitions a client loads into
  context go from 32,146 to 18,170 characters. No capability is removed, but the folded tools'
  old names are no longer served, so anything that names them (skills, agent instructions,
  permission allowlists such as `mcp__idealyst__describe_component`) must move to the new call:

  | Before | Now |
  |---|---|
  | `list_components`, `list_primitives`, `list_macros`, `list_utilities`, `list_types`, `list_values`, `list_tokens`, `list_states`, `list_recipes`, `list_sdks`, `list_icon_sets`, `list_guides`, `list_scopes`, `list_tools`, `list_methods`, `list_animations` | `list(kind, filter?, app?)`, `kind` the singular (`component`, `icon_set`, …; the plural is accepted) |
  | `describe_component`, `describe_primitive`, `describe_macro`, `describe_utility`, `describe_type`, `describe_token`, `describe_recipe`, `describe_sdk`, `describe_icon_set`, `describe_scope`, `describe_tool` | `describe(kind, name, app?)` (`offset` / `limit` for `icon_set`) |
  | `read_guide(slug)` | `describe(kind: "guide", name: <slug>)` |
  | `find_uses`, `find_dependencies` | `find_references(name, direction: "uses" \| "dependencies")` |
  | `find_all_elements`, `count_elements` | `find_element` with `mode: "all"` / `"count"` (default `first`) |
  | `get_state`, `get_frame`, `get_absolute_frame`, `get_children`, `get_parent`, `introspect_native` | `inspect_element(element_id, what: "state" \| "frame" \| "absolute_frame" \| "children" \| "parent" \| "native")` |
  | `tap_native`, `drag_native` | `pointer_native` with `action: "tap"` / `"drag"` (+ `points`), beside its `hover`, `press`, `release`, `context_click` |
  | `list_dev_sessions`, `dev_status`, `wait_for_build`, `read_dev_log`, `read_build_metrics`, `rebuild_dev`, `stop_dev` | `dev_session(action: "list" \| "status" \| "wait" \| "log" \| "metrics" \| "rebuild" \| "stop", …)`, each action's arguments unchanged |
  | `configure_devcontainer`, `configure_vscode` | `configure_project(target: "devcontainer" \| "vscode", items?, …)`; `services` / `aspects` are `items` |

  The other 36 tools keep their names and arguments. The Robot bridge verbs each tool sends are
  unchanged, so apps already built answer the new server. Differences beyond the names: `list`
  with kind `method` or `animation` narrows with `filter` (a substring of the name or parent
  component) where `list_methods` / `list_animations` took the parent's exact `name`, and
  honours `app`; kinds `token`, `state` and `guide` take `filter` too. `get_docs` gives a folded
  tool one subsection per `kind` / `action` / `what`, and a `query` returns the matching
  subsection rather than the whole section. Advertised schemas inline their enums (no `$defs`)
  and drop empty defaults. The server's own hints (`next` in a build wait, error messages) and
  the bundled guides name the new calls; `idealyst dev`'s "a session already runs here" message
  does too. The surface budget test now holds the definitions under 19,000 characters.

- **A virtualized idea-ui `Table` is a table to assistive tech and locators** (`runtime-shared`
  minor, `backend-web` minor, `idea-ui` minor; role mappings in `backend-macos`,
  `backend-ios-mobile`, `host-wgpu-accesskit`). The dev wire carries the new roles as `Unknown`
  (no role override) in runtime-server mode. It read as a
  flat `list` of `generic` cells, so `getByRole('row')` found nothing. `Role` gains `Table`, `Row`,
  `Cell` and `ColumnHeader`; the virtual Table's grid takes `Role::Table`, and the web grid then
  gives each mounted row `role=row` (`aria-rowindex`), header cells `columnheader` and the rest
  `cell` (`aria-colindex`), and the grid `aria-rowcount` / `aria-colcount`. **Web `virtual_grid`
  DOM change, for every grid:** each mounted row is now one element holding its cells in column
  order, frozen rows sit in sticky top/bottom bands and frozen columns' cells stick within their
  row (formerly separate sticky layers). The frozen-pane geometry is unchanged. Native backends map
  the new roles but do not yet expose row structure for the grid.

- **A fresh page in `idealyst dev --web` mounts with the session's hot patch already applied**
  (`backend-web` minor, `dev-http` minor, CLI). A page loaded after a hot patch mounted the base
  bundle and then took the replayed patch, rebuilding the tree 50-100 ms in; every input
  remounted and lost what had been typed (a login form's email came back empty). The reload
  stream now ends its replay with a `replayed` event, and a dev bundle holds its first mount
  until then, applying the replayed patch first. An overlay patch queued ahead of a hot patch is
  dropped, as the patch carries it. Release bundles are unchanged.

- **Escape passes over an overlay that is fading out** (`runtime-vocabulary` minor,
  `runtime-scene` patch). An overlay held mounted for its exit animation stayed on top of the
  Escape stack, so a second quick Escape (a submenu's flyout fading after the first) landed on
  it, did nothing, and left the menu beneath open. A portal now steps off the stack the moment
  its subtree is switched out, and an Escape a backend still delivers to it goes to the live
  overlay beneath. `escape_dismiss::Registration` gains `leave()`. A `hold_on_exit(0, …)` with
  no longer hold beside it now tears its subtree down in the same turn instead of a timer tick
  later.

- **`spawn_then`'s callback reads what its future wrote** (`runtime-vocabulary` patch,
  `runtime-world` minor). A `set` made inside the future stayed staged until the host flushed
  after the poll, and the callback runs inside that same poll, so it read the old value (a
  CrewForge kiosk matched against a board the future had just loaded and found it empty).
  `spawn_then` now commits the future's writes before its liveness check: their effects run
  first, and a write that tears the spawning scope down skips the callback. `runtime-world`
  adds `record_staged` / `StagedWorlds`, which report and flush the worlds a stretch of code
  staged into.

- **Wire protocol 28: a dev build frees what the app discards** (`wire`, `dev-server`,
  `dev-client` minor; `backend-web` patch). Under `idealyst dev` (the runtime-server path) every
  screen left, branch swapped, row removed or grid cell scrolled away stayed alive on the
  client: in a web dev build `Memory.getDOMCounters` nodes climbed a fixed amount per round trip
  between two routes while the live document stayed flat. The recorder ignored
  `Host::release_subtree`, so the client's node table kept a backend handle to every node it had
  replayed, and its backend's own release (the web listener fix in backend-web 10.3.2) never
  ran. The recorder now sends `Command::ReleaseSubtree { root, nodes }` after the update that
  discarded the subtree; the client releases `root` in its backend and forgets every listed
  node, and the recorder's scene model forgets them too. The dev server also frees the handler
  closures a node owns (its press, change and accessibility-action callbacks, and whatever they
  captured) when the node is released; it kept every one for the life of the session, and an
  accessibility update added a new set of action handlers each time without dropping the old.
  A dev client must match the new protocol: upgrade the `idealyst` CLI with the framework
  crates.

- **Wire protocol 27 and remote codec 15: an editor's placeholder takes an ink**
  (`runtime-vocabulary`, `wire`, `dev-server`, `dev-client`, `backend-ios-mobile`,
  `backend-android-mobile`, `backend-macos`, `backend-web`, `idea-ui` minor). `text_input` and
  `text_area` gain `placeholder_color` (a `Color` or a live source), and `TextInputOps` gains
  `update_text_input_placeholder_color` / `update_text_area_placeholder_color` (default no-op).
  Left unset, each toolkit draws its own placeholder color, and a native toolkit's follows the
  OS appearance, not the app's theme: dark gray on a dark-themed app on iOS. idea-ui's `Field`,
  `Textarea` and `Autocomplete` now set the theme's `color.text_muted`. A dev client and a
  remote bundle must match the new versions. Along the way, iOS gained two things it lacked: a
  live placeholder text update on `text_input` (`update_text_input_placeholder` was a no-op
  there), and any placeholder at all on `text_area` (UITextView has none; it now draws one).

- **An untinted idea-ui `Icon` paints in the theme's text color** (`idea-ui` minor). With neither
  `tone` nor `color`, `Icon` left its color to inheritance, which only the web has: on iOS it fell
  back to the OS label color, frozen at creation and following the phone's appearance rather than
  the app's theme (black icons in an app themed dark). It now paints `color.text()` on every
  backend and re-tints on a theme swap. On the web an untinted `Icon` inside colored text no
  longer picks up that color: pass `tone` or `color` where it should.

- **`screen-recorder` on Android captures CPU frames only on demand, and `RecordingConfig` has a
  new field** (`screen-recorder` major). A whole-screen stream renders into an `ImageReader` only
  while someone wants CPU frames: an active `subscribe`, or `latest()` polled at least every two
  seconds. A one-off `latest()` right after `start` now answers `None` (and starts the capture);
  use `screenshot()` for a single frame. While a consumer holds the stream's `PreviewSource` (the
  `video-codec` encoder, the `video` SDK's display), CPU subscribers get no frames.
  - **`RecordingConfig` gains `max_edge`.** A `RecordingConfig { .. }` struct literal must name it
    (`max_edge: None`); the builder (`RecordingConfig::new()…`) needs no change.
  - **Android consent opens from the SDK's own activity** in a task of its own, not the app's
    activity. An app in the background may open it only when Android exempts it (the device
    owner, an app that may draw over other apps); otherwise `start` fails with `Platform` after
    5 s. The capture size is now `RecordingConfig::output_size(display)`, each side rounded down
    to a multiple of 8.

- **idea-ui's `Badge` is gone; `Tag` is the one status pill** (`idea-ui` major). `Badge` and
  `Tag` drew the same tone × variant pill, and a `Tag` with no `on_remove` already was a static
  label. `Badge`, `BadgeProps`, `BadgeStyles`, `BadgeVariant`, `BadgeRestyle` and
  `BadgeSlotStyles` are removed.
  - **Rename every `Badge(` to `Tag(`.** `label`, `tone` and `variant` mean the same on both, so
    the call site needs no other change. `BadgeVariant` becomes `TagVariant`.
  - **The pill looks slightly different.** A Badge label was uppercase at caption size; a Tag
    label is as written, at the small body size. Uppercase the string where that look mattered.
  - **A `BadgeStyles` restyle moves to `TagStyles`,** and the text color moves with it: Badge was
    one text node, so `root` carried both fill and color; Tag's label, leading icon and close `×`
    are their own nodes, so set the color on the `label`, `icon` and `glyph` slots.
  - The `badge_status` and `badge_tones` recipes are `tag_status` and `tag_tones`.

- **An Android camera displays through a native surface, and makes CPU frames only on demand**
  (`camera`, `media-stream`, `video`, `video-compose` minor). `Video` showing a camera stream is
  now a `TextureView` Camera2 fills with no copy into the process, and the `ImageReader` is a
  target of the repeating request only while something wants CPU frames. So a stream only being
  displayed costs no conversion, on any device, and the preview no longer runs at the pace of the
  CPU path.
  - **Check any code that reads frames.** `subscribe` works as before. A lone `latest` with
    nobody subscribed now answers `None` and starts the frames (a pull is demand for two seconds,
    on every platform), so a one-off read wants `MediaStream::screenshot().await`, which waits for
    a new frame. A frame from before an idle spell is never returned as current.
  - **Drop any do-nothing `subscribe` held to feed `latest`.** It still works, and it puts a
    conversion back on every frame.
  - `FrameWriter::on_cpu_demand_change` tells a producer with no frame to poll from;
    `FrameWriter::end_of_stream` lets a pending `screenshot` resolve `None` when the device goes
    away (Android does this on a disconnect); `MediaStream::has_importable_source` says whether a
    native source holds frames a GPU layer can import, which is what `video-compose` now asks.
  - A device that refuses the preview, or shows nothing for four seconds, falls back to the CPU
    path. Two `Video`s on one camera: the first gets the surface, the second shows CPU frames and
    takes over when the first lets go.

- **Several nodes in `ui!` or `jsx!` add no `view`** (`runtime-macros-expand`,
  `runtime-scene`, `runtime-vocabulary` major). A multi-node root (`ui! { A() B() }`),
  a multi-node reactive `if` or `match` branch and a `jsx!` `<>` are now fragments: their
  nodes join the parent, on every backend, where they used to share a `view` that stacked
  vertically on native and was a block on web. A row of `if open.get() { A() B() }` is now
  a row. Layout moves with no compile error wherever code relied on that column: add the
  `view` it relied on, with its style. An empty branch and an empty `ui! {}` add no node
  either. `glue::one_or_view` is gone; `one_or_fragment` replaces it.
  - A multi-node root with no parent to join (an app root, a navigator screen) mounts under
    the host's layout-transparent anchor, so its children lay out as that slot's own.
  - A `flat_list` row or `virtual_grid` cell with several nodes still gets a real `view`:
    the engine measures and positions one box. A bare `fragment` there used to panic.
  - `presence` with several children is a compile error: it animates one child, so wrap
    them in the `view` that says what enters and exits together.

- **A style that drops a prop resets it on every native backend** (`render-wgpu`,
  `backend-macos`, `backend-ios-mobile`, `backend-ios-core` major: `apply_text_style`
  takes `color_animated` and `apply_style_to_view` no longer writes opacity,
  `backend-android-mobile`, `backend-windows`, `backend-terminal`, `backend-cpu`).
  A view returns to what it had with no style, as a class swap does on web:
  font, colour, opacity, transform, radius, gradient, overflow, background,
  border and `object_fit`. On iOS, macOS and Android a restyle no longer
  overwrites an animated opacity, and a `presence` rests on the stylesheet's
  opacity rather than 1.0.
- **A rounded view on macOS no longer clips its children unless it asks to**
  (`backend-macos`). State `overflow: Hidden` to clip, as on web and iOS. Own-layer
  shadows paint from mount, so an elevated Card can gain a shadow it never had,
  and a rounded gradient follows its radius on macOS and iOS.
- **`--local` and full-stack local web bundles move to a new `idealyst-web-<key>`
  once, one cold build** (`idealyst-cli`). The CLI now needs an `idealyst` with
  the `dev` feature, so upgrade them together.
- **A known-size `flat_list` row fills its slot on web** (`backend-web`), as on
  native. A row that sets its own size keeps it, and measured rows are unchanged.

- **TableCards with `selection` draws its own select-all line** (`idea-ui`). Remove
  any hand-rolled select-all header above it, or pass `selection_header = false`
  to keep yours; with both, a phone table shows two.
- **Hugging components follow their parent's alignment** (`idea-ui` major,
  `runtime-shared` major: `Length::FitContent`, `runtime-layout`, wire protocol
  26). Button, Tag, Chip, Badge, IconButton, Avatar and Spinner no longer set
  `align_self: Center`, and SegmentedControl and Calendar no longer set
  `FlexStart`, so a parent's `align` now applies to them. In a default column
  they move from centred to the start; in a default stretching row, from
  vertically centred to the top. Use `align = Center` on the parent for the old
  look. A pill restyled with `align_self: Stretch` needs a `width` to stretch.
  Dev and app builds must move to wire protocol 26 together.
- **Tooltip and HoverCard triggers land where they would bare** (`idea-ui`
  major). The wrapper no longer centres its trigger in a stretching row. In a
  default column the wrapper is the line's width, so the bubble centres on the
  line and hovering the line's empty space opens it; `Stack(align = Start)` or
  `align = ElementAlign::Start` on the trigger's parent avoids both.
- **`build-metrics.jsonl`'s `total_ms` under `--no-watch` starts at the rebuild
  request** (`idealyst-cli`). The queue wait is the new `queued_ms`.

- **SDK `androidx` entries need a version unless the library is pinned**
  (`run-android`, `idealyst-cli`). Android builds now link one pinned
  AndroidX set (see the Fixed entry "Android builds on a clean machine").
  In `[package.metadata.idealyst.android] androidx`, a two-element
  `["group", "artifact"]` entry is accepted only for a pinned library; any
  other library must be `["group", "artifact", "version"]`, and declaring a
  pinned library at a different version fails the build. No SDK in this
  repository declares `androidx` entries.

- **Robot: scroll into view reaches every scroller (the web page too);
  text fields report their keyboard kind; `get_style` reads an element's
  resolved style** (`runtime-vocabulary` MAJOR: `ScrollMove` gains `page`,
  `ElementState` gains `keyboard` / `native_keyboard`, `apply_sheet` takes a
  style record; new `IntrospectionOps::scroll_port` / `set_scroll_offset` /
  `keyboard_kind` / `computed_style` with `None` defaults and the
  `ScrollTarget` / `ScrollPort` / `ResolvedStyle` types; `host-mock` minor;
  `robot-test` minor; `backend-web`, `backend-macos`, `backend-ios-mobile`,
  `backend-android-mobile`, `backend-windows`, `backend-linux` patch;
  `mcp-server` patch, docs only). `click()` on a button below the fold of a
  page no `scroll_view` holds failed with "outside the window": on the web
  the document itself scrolls there, and the robot only knew `scroll_view`s
  (CrewForge B1). `scroll_into_view` now moves every registered ancestor
  the toolkit scrolls (a virtualizer's scroller, a CSS-`overflow` element),
  then the page (`page: true` in the answer), each within its range,
  passing over a `scroll_view` with nothing to scroll. Text inputs report
  `state.keyboard` (`"email"`, …) and, on web/iOS/Android, the kind the
  native widget holds as `native_keyboard` (CrewForge B6); robot-test
  `Locator::keyboard()`, `assert_keyboard`. New verb `get_style
  {element_id}` → `{source, style}`: the browser's computed style on web,
  the rules the framework handed the backend elsewhere (CrewForge B7);
  robot-test `Locator::style()` → `Style`, `assert_style(|s| …)`,
  `TextDecoration`. Verified live on web (390x844) and macOS
  (`robot-e2e-demo`).

- **Robot: right click and long press on every platform** (`runtime-vocabulary`
  MAJOR: new `PointerStepPhase::SecondaryClick` on an exhaustive enum, and
  `Robot::press_native` / `release_native` return
  `Result<TapMechanism, _>`; `robot-test` minor; `mcp-server` minor;
  `backend-web`, `backend-macos`, `backend-windows`,
  `backend-android-mobile` patch; `robot-e2e` patch). A row's context menu
  could not be tested: no verb sent a right click, and on iOS
  `press_native` answered "unsupported", so no test could hold a long
  press either (CrewForge B5). New verb `context_click {element_id}`
  (MCP: `pointer_native` `action: "context_click"`): web sends the right
  button's sequence with `contextmenu`, macOS posts right-mouse events,
  Windows posts `WM_RBUTTONDOWN`/`UP`; elsewhere the robot sends a
  `PointerButton::Secondary` `Began` through the framework's touch
  handlers. `press_native` / `release_native` fall back the same way where
  the backend can't inject input, holding the press for the real time
  between them, so a `long_press` recognizer fires on iOS; on Android one
  held gesture keeps one `downTime`. robot-test: `Locator::context_click()`
  (a right click on web and desktop, an 800 ms long press on iOS and
  Android), `long_press(hold)`, `secondary_click()`, `LONG_PRESS`. Every
  real-input action — `long_press`, `context_click`, `press_native`,
  `hover_native`, `drag_native` — scrolls its element into view first, as
  `click()` does (`.no_scroll()` / `App::set_auto_scroll(false)` opt out;
  `release_native` lifts where the press went down). `robot-e2e-demo`'s
  screen is a vertical `scroll_view`: a native window doesn't scroll, so
  its rows below a phone's fold were out of reach. A horizontal-only
  `scroll_view` no longer takes the fill seed (`flex_grow: 1`,
  `flex_basis: 0`) on the native backends (`runtime-layout` patch): it is
  content-tall, as on web. Seeded, a tab strip in a column grew into the
  leftover height and, inside a content-sized column, left the column
  shorter than its content, so Android clipped the rows below it.
  Virtualizers keep the seed on either axis. Verified live on web,
  macOS, the iOS simulator and the Android emulator (`robot-e2e-demo`).

- **idea-ui `Typography` takes `spans`: text in several styles flows as
  one paragraph; styled runs are reactive and follow a theme swap on
  native** (`idea-ui` MAJOR: new `TypographyProps` field;
  `runtime-vocabulary` MAJOR: `TextSourceProp::Runs` holds a
  `Value<Vec<TextRun>>` and `StyledText` is an alias of `GlueText`; remote
  `CODEC_VERSION` 9; `host-mock` minor; `backend-macos`, `backend-ios`,
  `backend-android` patch). A roster card's bold name and muted employee
  number were two sibling Typography nodes in a row, so a wrapped name
  left the number beside the two-line block instead of after the last
  word (CrewForge A8). `Typography(spans = vec![TextSpan::new(name).bold(),
  TextSpan::new(" #1234").muted()])` renders ONE text node whose runs the
  platform text engine wraps together (nested spans in one element on
  web/SSR, an attributed string on Apple, a `SpannableString` on Android,
  rich spans on GPU). `TextSpan` sets `weight` / `bold()`, `tone(…)`,
  `muted()`, `italic()`, `mono()` (`idea_ui::MONO_FONT_STACK`) and
  `size(kind)` over the paragraph's style; colors and sizes are theme
  tokens. `spans = rx!(vec![…])` re-renders in place; `lines` truncates
  the whole paragraph; non-empty `spans` replaces `content`. Framework:
  `text().runs(…)` / `styled_text(…)` take a `Vec<TextRun>` or a
  `Fn() -> Vec<TextRun>` closure (`IntoTextRuns`) — a reactive list
  re-realizes through `update_styled_text` — and `styled_text` returns the
  `text` wrapper, so it gains the `a11y_*` setters. **Fixed:** a
  styled-text node joins the theme cohort, so on every backend without the
  web `var()` cascade a token-colored run re-resolves on a theme swap (it
  kept the old theme's color); macOS, iOS and Android `update_styled_text`
  mark the label's layout node dirty, so new runs re-measure instead of
  keeping the previous height. **Remote components:** rebuild bundles — a
  reactive run list crosses as a getter. Tests: vocabulary `vocab`
  `reactive_styled_text_runs_rerealize_in_place`,
  `regression_styled_text_runs_rerealize_on_theme_swap`,
  `reactive_styled_text_theme_swap_uses_current_runs`; `remote_elements`
  leaf parity (a reactive run list); backend-macos
  `regression_update_styled_text_remeasures_through_layout`,
  `max_lines_survives_a_styled_text_update`; idea-ui
  `tests/typography_spans.rs`, `span_sizes_match_the_kind_arms`,
  `lines_applies_to_a_spans_paragraph`.

- **A group band's title truncates before its actions in a `scroll_x`
  table, and a sticky box rests where it is laid out on native**
  (`idea-ui` minor, `table` minor, `runtime-layout` patch; every native
  backend through `runtime-layout`). A `TableGroup` band spans the whole
  table, wider than a phone, and nothing held its content to the visible
  width: a one-line title ran under the band's ⋯ instead of truncating
  (CrewForge /settings/employee-fields at 390 pt). The band's lead,
  spacer and actions now sit in one sticky bar (new `band_bar` slot,
  `TableStyles::band_bar()`) pinned past the columns the table adds and
  capped at the scroller's viewport past them; the lead and title shrink
  (`min_width: 0`), and the actions end at the viewport's right edge.
  **Restyles:** `band_lead` and `band_trail` are no longer sticky
  themselves — a restyle that set their `left` / `right` belongs on
  `band_bar`. The viewport comes from the new
  `table::TableBound::on_viewport_width(f)`: a zero-height probe placed
  across the scroller (the split head's viewport probe), reporting each
  changed width; idea-ui listens only when a `scroll_x` table has a
  band. `runtime-layout` no longer offsets a `position: Sticky` box by
  its `top` / `right` / `bottom` / `left` — those are the sticky
  registry's pin thresholds, and Taffy laid the box out as `Relative`
  shifted by them (a frozen column `left: 44` behind the 44 px selection
  column rested at x 88 on native, 44 on web; a `top: 32` table of
  contents sat 32 px low until scrolled). Tests: `runtime-layout`
  `regression_sticky_insets_are_pin_thresholds_not_layout_offsets`;
  `table` `regression_viewport_listener_probes_the_scrollers_visible_width`,
  `viewport_watch_reports_changed_widths_only_and_stops_when_disarmed`;
  idea-ui
  `regression_band_title_truncates_before_its_actions_in_a_phone_width_scroll_x_table`
  (laid out at 390 px).

- **idea-ui `Button` is a 44 pt tap target on phones, and takes an
  `accessibility_label`** (`idea-ui`, MAJOR: new `ButtonProps` field).
  Below the `Md` breakpoint every Button box now carries
  `min_width` / `min_height` = `idea_ui::touch::MIN_TOUCH_TARGET_PX`
  (44 — Apple HIG / WCAG 2.5.5), whatever its `size`; from `Md` up an
  `@media` / breakpoint overlay releases both to `auto`, so wider layouts
  are unchanged. Previously a default-size Button measured 23–26 pt tall
  at a 390 pt viewport and `size::Lg` ~42 pt, with no way to floor it on
  phones only. The rule is the new `idea_ui::touch` module —
  `touch_target(slot)` (call from a slot's `extend` hook),
  `touch_target_rules()`, `no_touch_target()`, `TOUCH_TARGET_RELEASE` —
  for other interactive controls to adopt. Opt out per Button with
  `styles = ButtonSlotStyles::default().root(no_touch_target())`, or for
  every Button with `ButtonStyles::restyle(|s| { s.root().base(|_| no_touch_target()); })`.
  `accessibility_label: Option<String>` names the pressable for screen
  readers and robot `label` queries without changing the drawn label
  (a `"⌫"` key announced as "Backspace"); a struct-literal `ButtonProps`
  without `..Default::default()` must add it. Tests: idea-ui `button`
  `regression_button_touch_target_floor_on_phones_only`,
  `accessibility_label_names_the_pressable_not_the_text`;
  `tests/button_touch_target.rs` (native apply at 390 / 1024 px, resize
  across `Md`, opt-out, preminted `@media` release);
  `tests/button_accessibility_label.rs` (robot find + click by the name,
  across a `loading` rebuild).
- **idea-ui glyph-only controls are named, and the pager steppers and
  field adornment buttons are 44 pt tap targets on phones** (`idea-ui`,
  MAJOR: new props fields, a new `DateLabels` field set, and
  `Adornment::Button` becomes a struct variant). Screen readers announced
  nothing and robot `label` queries found nothing for these, which were
  glyphs with no name:
  - `Checkbox` / `Radio` take `accessibility_label: Option<String>` (as
    `Switch` already did), naming the box / ring without drawing text — a
    table row's tick box: `Checkbox(value = done, on_change = f,
    accessibility_label = Some("Mark Update ADP done".into()))`. Defaults
    to `label`; the override wins.
  - `Calendar` / `RangeCalendar` (and every date picker's popup): the step
    chevrons are named for what they step — "Previous month" / "Next
    month" over days, "Previous year" / "Next year" over months,
    "Previous 12 years" / "Next 12 years" over a year page. The strings
    live on `DateLabels` (`previous_month`, `next_month`,
    `previous_year`, `next_year`, `previous_years`, `next_years`), the
    date components' existing localization hook; a `DateLabels` built by
    struct literal must add them.
  - `DateInput` / `DateTimeInput`: the clear ✕ and calendar button are
    named from `DateLabels::clear_date` / `pick_date` ("Clear date",
    "Pick a date").
  - `Adornment::Button` is now `Button { icon, label, on_press }`;
    `Adornment::labeled_button(icon, "Show password", on_press)` builds a
    named one (`Adornment::button(icon, on_press)` still builds an unnamed
    one). A `Field` / `SegmentedControl` puts the label on the pressable.
    Code that constructs or matches `Adornment::Button(icon, f)` must
    switch to the struct form. Below the `Md` breakpoint a Field
    adornment button is floored at `idea_ui::touch::MIN_TOUCH_TARGET_PX`
    square (the `adornment` slot, through `touch_target`), with a negative
    vertical margin of half the floor so the field keeps its height; the
    glyph sits centered in the larger box, so on phones it moves inward
    by the extra width.
  - `Pagination` takes `previous_label` / `next_label` (default "Previous
    page" / "Next page", `pagination::PREVIOUS_PAGE_LABEL` /
    `NEXT_PAGE_LABEL`), and `TablePager` forwards the same two props. The
    ‹ › steppers draw from a new `nav` slot (`PaginationSlotStyles::nav`;
    a `button` restyle no longer reaches them) that is 44 pt square below
    `Md` and the compact 32 from `Md` up; the page numbers keep their
    32 pt width so a windowed row still fits a 390 pt phone.
  - `Autocomplete`'s disclosure chevron is named "Show options"
    (`AUTOCOMPLETE_TOGGLE_LABEL`; the ✕ keeps "Clear",
    `AUTOCOMPLETE_CLEAR_LABEL`).
  Tests: `tests/a11y_names_and_touch_targets.rs` (robot find-by-name for
  every control above, Calendar names across zoom levels, Pagination and
  DateInput adornment frames laid out at 390 and 1280 px); `checkbox`
  `regression_checkbox_accessibility_label_names_a_label_less_box`;
  `radio` `regression_radio_accessibility_label_names_a_label_less_ring`.
- **`open_link` opens the whole path, through nested navigators that
  mount late, and answers how far it got** (`runtime-vocabulary`,
  `robot-test`, `mcp-server`). The router moves only navigators that
  exist; one inside a `#[component(lazy)]` screen, or one a screen builds
  once its data arrives, mounted after the link's commit and opened its
  configured initial — so `open_link("/projects/7/schedule")` stopped at
  `/projects`, answered `true`, and each further call went one level
  deeper. **Wire change:** the verb now answers
  `{"reached": "/projects", "complete": false, "routed": true}` instead of
  a bare boolean — `routed` is the old answer, `reached` the deepest path
  the SHOWN navigator chain resolved, `complete` whether that is the
  link's whole path (and query). Within one call it keeps routing while
  that moves the chain (a navigator mounted in the same flush);
  `open_link {url, resume: true}` routes the same link again without
  re-running observers or interceptors, for navigators that come up on a
  later event-loop turn. `robot-test`'s `App::open_link` waits (up to the
  app timeout) until the path is complete and panics naming the reached
  path otherwise; it still returns `false` for a link no navigator took.
  New `App::try_open_link` → `LinkOutcome { routed, reached, complete }`.
  The MCP `open_link` tool resumes for up to 5 s. Upgrade `robot-test`
  with the framework — an older client reads the object as `false`; the
  new client still understands an older app's boolean. Navigator state
  (`list_navigators` / `get_navigator_state`) gains `query` (the active
  screen's decoded query parameters) and `href` (`active_path` plus the
  encoded query) — `active_path` stays path-only — with `robot-test`
  `NavigatorInfo::{query, href}` and `App::assert_query(key, value)` /
  `App::assert_href(href)`. Tests: vocabulary `inbound_links`
  `regression_open_link_resolves_the_whole_path_through_lazy_navigators`,
  `regression_open_link_reaches_a_navigator_mounted_after_the_commit_in_one_call`,
  `open_link_reports_an_intercepted_link_as_not_routed`,
  `navigator_state_reports_the_active_query_and_href`; robot-test
  `app_mock` `regression_open_link_waits_for_the_whole_nested_path` (+2).
- **A horizontal scroller's content is as wide as what it holds, so every
  tab in a scrolling strip takes a click** (`runtime-layout`, `css`,
  `backend-web`, `backend-ssr`, `table`, `idea-ui`; every native backend
  through `runtime-layout`). A `scroll_view`'s children stack in a flex
  column, so a horizontal scroller's row was a cross-axis child that
  `align-items: stretch` made exactly the viewport's width; its children
  past the viewport were laid out outside the row's box. The browser
  still delivers clicks there, but AppKit and UIKit only hit-test a view
  inside its superview's bounds (and Android's inner `FrameLayout` was
  likewise viewport-wide), so on macOS the robot-e2e demo's off-screen
  tab took no real click, and idea-ui's `Tabs` needed
  `align_self: FlexStart` to work on iOS. Every child of an X-scrolling
  scroller (horizontal or two-axis) without a `width` of its own is now
  `width: max-content` on every backend: Taffy `size.width = max-content`
  in `runtime-layout`, and on web/SSR a zero-specificity base-reset rule
  (`css::HSCROLL_CONTENT_RESET`) on the new `data-ihx` scroller marker,
  through up to two `display: contents` anchors. **Layout change:** short
  content no longer stretches to the viewport — add `min_width: 100%` to
  make it fill; an author `width` still wins. An absolutely placed child
  that should span the scroller needs `width: 100%` rather than
  `left: 0` + `right: 0` (the `table` split head's viewport probe moved to
  that). SSR goldens re-baselined: one rule appended to every
  `.head.css`. Tests: `runtime-layout`
  `regression_hscroll_row_is_as_wide_as_its_tabs_not_the_viewport` (+4),
  backend-macos `hscroll_hit_test` (real AppKit: the last tab takes the
  click), backend-web `regression_hscroll_content_is_as_wide_as_its_children`,
  backend-ssr `regression_horizontal_scroll_view_marks_its_content_axis`,
  backend-android `regression_horizontal_scroll_content_spans_its_children_not_the_viewport`,
  idea-ui `a_tab_is_tappable_however_far_along_the_strip_it_sits` (now a
  layout test).

- **The robot's `visible` accounts for clipping, and reports what is left
  on screen** (`runtime-vocabulary`, minor; every native backend +
  `backend-web`). An element an `overflow: hidden` ancestor cuts away
  entirely (text in a drawer collapsed to 0 pt) is not visible — it passed
  `assert_visible` on a blank screen. Every element now carries
  `visible_frame` (its window frame cut by the window and every clipping
  ancestor; `Robot::visible_frame`), and `in_viewport` is whether that is
  non-empty, so a row scrolled out of its scroll view or list is visible
  but not in the viewport. New `IntrospectionOps::content_clip` →
  `ContentClip {Visible, Hidden, Scroll}` (default `None`), implemented on
  web, macOS, iOS, Android, Linux and Windows; `Visibility::clipped`.

- **Virtualized rows register under their list** (`runtime-vocabulary`,
  minor). `flat_list` / `virtualizer` / `virtual_grid` are robot elements
  (`ElementKind::Virtualizer`; `flat_list(test_id = …)` is no longer
  dropped) and their rows nest under them: each row realized detached in
  its own native cell and was a registry root, so `get_parent` stopped at
  the row, `within(list)` never matched one, and a refused `tap_native`
  named the list's container as "on top" of its own row.
  `mount_virtualizer` / `mount_virtual_grid` now also require
  `IntrospectionOps` (part of `AllCaps`, as `mount_view` already did).

- **iOS `tap_native` reaches a text** (`backend-ios-mobile`, patch). UIKit's
  hit test never returns a label (`userInteractionEnabled = NO`), so every
  native tap on a `text` was refused as covered; a tap that lands on the
  label's interactive ancestor through inert views now reaches it, as the
  event bubbles there on web. A hit-test tap (iOS) over content
  with nothing pressable at or above it now lands and runs nothing, as a
  native tap does on web, instead of failing with "action 'click' not
  available" (`runtime-vocabulary`).

- **robot-test's `click()` / `tap_native()` scroll the element into view
  first** (`robot-test`, minor; `runtime-vocabulary`). An element outside
  the window, or clipped by its scroll view so the tap landed on a
  neighbour, is scrolled into view through every scroll view it sits in
  before the tap, as Playwright does; it used to wait, then fail with
  "outside the window" / "covers the point". A test that asserted such a
  refusal opts out with `.no_scroll()` or `App::set_auto_scroll(false)`.

- **A `FullScreen` overlay's content is the whole viewport** (`runtime-shared`,
  `runtime-vocabulary`, `backend-web`, and every Taffy backend through the
  shared `viewport_container_rules`). It had the full width and its
  natural height, so an `absolute; inset: 0` child pinned to the fixed
  portal root on web (and filled the window) but to the 0-tall content box
  on iOS, macOS, Linux, Windows and Android, and drew nothing: CrewForge's
  side drawer was blank on iOS while the robot reported its text visible.
  The container is now a one-column grid on every backend (web: `display:
  grid; grid-template-columns: 1fr` on the root), which stretches the
  content over both axes. Because the content now covers the screen, it
  takes every tap: a `FullScreen` overlay with content over a `Dismiss`
  backdrop no longer dismisses on a tap beside the content — put a scrim
  in the content (as `Modal` does) or use `click_through`. An overlay with
  NO children takes no taps, so the `overlay(vec![])` + `Dismiss` click-away
  catchers (`Select`, `Popover`, `Menu`, `DatePicker`) work as before. A
  `width/height: 100%` style that worked around this is now redundant but
  harmless.

- **Robot element queries combine their criteria** (`runtime-vocabulary`,
  `mcp-server`). `find_element` / `find_all_elements` / `count_elements`
  used only the first field present (test_id › label › label_contains ›
  kind), so `{kind: "TextInput", label: "Email"}` also returned the
  "Email" caption text. Every field given must now match, and a new
  `within` field (an element id, or a nested query with an optional `nth`)
  scopes the search to a container's descendants. A query that relied on
  the extra fields being ignored now matches less. `robot::Query` gains
  `Id`, `And` and `Within` variants and is `#[non_exhaustive]`.

- **idea-ui test ids work in dev builds, on every interactive component**
  (`idea-ui`). Components forwarded `test_id` only under idea-ui's own
  `robot` feature, which `idealyst dev` / `idealyst test` never enable, so
  `app.test_id("submit").click()` found nothing for `Button`, `Switch`,
  `Checkbox` or `Link`. The forwarding is now unconditional (inert outside
  a robot build); `idea-ui/robot` stays as an alias for
  `runtime-core/robot`. A `Button` with a live `loading` / `disabled` /
  icon keeps its id on the pressable in every state instead of a wrapper
  `View` (iOS `tap_native` refused the wrapper). New `test_id:
  Option<&'static str>` props on `Field`, `Textarea`, `Autocomplete`,
  `DateInput`, `DateTimeInput`, `TimeInput`, `Select`, `DatePicker`,
  `DateTimePicker`, `DateRangePicker`, `IconButton`, `Radio`, `Slider`,
  `Chip`, `Tag`, `Collapsible`, `MenuItem`, `SubMenu` and `ListItem`, and a
  `test_id` field + `.test_id("…")` builder on `SelectOption`,
  `SegmentOption`, `Tab`, `RadioOption` and `MenuEntry` (struct literals of
  those five need the new field; their constructors don't). The testing
  guide §1 lists where each id lands.

- **A `#[server]` fn keeps its wire signature on the server build too**
  (`server-macros`, `server`). A fn with extractors (`Auth<_>`, `State<_>`,
  `#[ctx]` …) used to be `me(user: Auth<Principal>)` under the `server`
  feature and `me()` without it, so any client crate compiled in the same
  cargo invocation as the server binary (`cargo check --workspace`,
  rust-analyzer: Cargo unifies features) failed at every call site. It is
  now `me()` on both builds; on the server it resolves the extractors from
  the current request and runs the body in-process (an unresolvable
  extractor fails the call with the same error a remote caller gets).
  **Server code that called such a fn with explicit extractor arguments no
  longer compiles** — call it with the wire args, or factor the body into a
  plain fn. `#[channel]` / `#[subscription]` / `#[sse]` names are the client
  hooks on every build; their bodies are reachable only through the route.

Shipped on the 1.x line as fixes and additions, but each changes
behaviour an app can observe, and the `ui!` one stops code that compiled
(and silently did nothing) from compiling. Each names its migration.

- **`idealyst test` runs its own server on a free port, on every
  platform** (`idealyst-cli`). `--port` reached `idealyst dev` only on
  web, so on iOS/Android/macOS a full-stack project's server bound
  `[app].server_port` — the port the developer's own `idealyst dev`
  holds — and `IDEALYST_SERVER_URL` pointed the test app at the
  developer's server and database (a suite that resets data wiped it).
  `--port` is now passed on every platform, and with no `--port` a run
  picks a free port instead of `8765`. Tests and hooks read it as
  `IDEALYST_TEST_PORT`. The suite target is compiled before the app
  launches and its binary run directly (no `cargo test` per run).
  *Migration:* a script that opened `http://127.0.0.1:8765` during a run
  passes `--port 8765`.

- **A two-axis `scroll_view` locks a wheel or trackpad gesture to its
  axis on the web** (`backend-web`). A gesture that starts mostly along one
  axis (2:1 or more) stays on it, so a vertical trackpad swipe down a wide
  table no longer drifts it sideways; a diagonal one pans freely. iOS,
  Android and macOS already locked; browsers rail a touch drag but not a
  wheel. At the end of the locked axis the event goes to the page (or an
  outer scroller) as before.

- **`<pre>` has no browser margin on the web** (`css`, `backend-web`): a
  `code_block` sits flush like on native. The base reset gained
  `css::PRE_MARGIN_RESET`.

- **Root-relative `image()` srcs load again** (`runtime-shared`,
  `runtime-vocabulary`, `runtime-core`, `backend-web`, `backend-ssr`,
  `render-wgpu`, `server`, `idea-ui`). Since the shared src contract
  (`backend-web` 2.9.1), `/assets/logo.svg` or `/uploads/x.png` was
  rejected on web, so same-origin images that had always loaded showed as
  broken, with no log in release builds. Now a root-relative src is joined
  to the image base before any backend sees it, so it means the same URL
  everywhere. `server::configure` sets that base, and an app without a
  server calls `set_image_base_url`. With no base, web, SSR and wgpu in the
  browser resolve the path against the page, and native backends reject it.
  Document-relative paths (`logo.png`, `./x.png`) are still rejected
  everywhere. A rejected src is now logged once per src in release builds
  too. **idea-ui `Image.src` is now an `ImageSource`**, so it takes an
  `asset!`/`embed_asset!` image as well as a string, `Signal`, `memo` or
  `rx!` URL. A literal `ImageProps { src: Reactive::Static(..), .. }` no
  longer compiles; write `src: "…".into()`. `runtime_core` now re-exports
  `asset!` and `embed_asset!`. *Migration:* none for same-origin web. For a
  native app, call `server::configure` with an absolute URL (or
  `set_image_base_url`), or ship bundled files with `asset!`. See
  `docs/image-src.md`.

- **`CameraConfig` and `AudioStreamConfig` gained a `device` field**
  (`camera` 4.0, `microphone` 4.0). A struct literal that names every field
  stops compiling; add `..Default::default()` or use the builders.

- **`device_admin::PackageInfo` gained `has_launcher` and is
  `#[non_exhaustive]`** (`device-admin` 2.0). `has_launcher` is `true` for
  a package with an app-launcher activity (an app a person opens), `false`
  for the parts of Android a console should not hide; a hidden or removed
  app still reads `true`. Only the SDK builds a `PackageInfo`, so reading
  one is unaffected; a struct literal or a pattern without `..` stops
  compiling, and a later field is a minor.

- **Windows: `Back` on a webcam is `NoCamera`** (`camera`). Media
  Foundation opened the first camera for every facing, so `back()` on a
  laptop silently opened the front webcam. It now follows the
  `CameraFacing` rule every other backend already did: a webcam reports no
  facing, so `Default` and `Front` open it and `Back` is `NoCamera`.

- **`mcp_server::DevLaunch` is `#[non_exhaustive]`** (`mcp-server` 4.0).
  Build one with `DevLaunch::default()` and set its fields; a struct
  literal no longer compiles. A new launch option is then a minor.

- **`dev_events::DevEvent` is `#[non_exhaustive]`** (`dev-events` 2.0).
  New event types are additive on the wire, and now in Rust too: a
  `match` on `DevEvent` outside the crate needs a `_` arm that ignores
  types it does not know. In exchange, a future event type ships as a
  minor instead of a major that drags every dev-tooling crate along.

- **A table's leading added column takes the edge inset** (`idea-ui`).
  With `Table(inset_x = …)` or `inset_left`, the selection or grip column
  the table adds at the leading edge used to keep its compact padding and
  sit in the page gutter. It now takes the inset like any first cell, so
  its box starts at the page margin with the text below it. Its track
  grows by what the inset adds over its compact padding, so the box keeps
  its room, and the frozen columns and band titles past it move with it.
  A live inset (`TableInset::by_breakpoint`) re-sizes it in place. An
  author's icon column at an edge (`TableColumn::actions`) still keeps its
  compact padding. Migration: drop any restyle that pushed the selection
  column in by the gutter, or it is inset twice.

- **idea-ui components are styled through `component_styles!` slots; the
  shared modifier refs and sheet builders are gone** (`idea-ui`,
  `idea-theme`, `runtime-shared`, `runtime-vocabulary`, `runtime-macros`).
  Every idea-ui component declares its styled sections as named slots
  (`ButtonStyles`, `FieldStyles`, `TableStyles`, …). An app restyles any
  slot app-wide at boot (`ButtonStyles::restyle(|s| …)`); the restyle is
  composed into the slot's sheet, so it premints. Variant axes are open
  and per component: `ButtonVariant`, `CardVariant`, `FieldAppearance`,
  `TableDensity`, … each take built-in values (`ButtonVariant::Ghost`, or
  the `variant::Ghost` marker) and app values
  (`ButtonVariant::define("raised")` plus a restyle arm). A value of one
  component's axis does not compile on another's. Every component takes a
  `styles` prop overriding its slots on one instance. See the
  design-systems guide.

  Removed, with their replacements:
  - `VariantRef`, `ButtonSizeRef`, `ShapeRef`, `TypographyKindRef` and
    their `ButtonSize` / `Shape` / `TypographyKind` traits →
    the component's own axis types (`ButtonVariant`, `ButtonSize`,
    `ButtonShape`, `TypographyKind`, `CardVariant`, `BadgeVariant`, …).
    The `variant::*`, `size::*`, `shape::*` and `typography_kind::*`
    markers still convert, so `ui!` call sites are unchanged; code that
    named the ref types (`let v: VariantRef = variant::Soft.into()`)
    names the component's type (`ButtonVariant::Soft`).
  - Every `*SheetBuilder`, `install_*_sheet`, `installed_*_sheet` and
    `install_default_idea_sheets` → a restyle of the component's slots;
    an extra tone is `register_tone(…)` or `app_theme! { tones: [...] }`
    (it now reaches every tone-aware component with no per-sheet step);
    the Gradient variant is
    `ButtonStyles::restyle(|s| s.tone_variant(ButtonVariant::Gradient, &variant::Gradient))`.
  - The `variant!` macro and idea-theme's own variant markers → a recipe
    is a plain `Variant` impl, applied with `tone_variant_arms` (or
    Button's `tone_variant`).
  - `idea_ui::stylesheets` (every public sheet, including `TabPanel`) →
    the component's slot (`TabsStyles::panel()`, `SelectStyles::menu()`).
  - Per-slot style props (`SegmentedControl(style / segment_style /
    selected_segment_style)`, `Card(style)`, `Button(label_style)`,
    `Modal(backdrop_style / surface_style / content_style)`, …) and
    `install_segmented_control_style` / the `slot_override` module → the
    `styles` prop (`styles = ModalSlotStyles::default().body(rules)`) or a
    restyle. A per-instance override is rules, optionally with per-value
    arms (`SlotOverride::from(rules).arm(SegmentedControlSelected::On, …)`).
  - `TableDensity`, `TableVariant` and `RowTone` are the table's open axis
    types (`RowTone` is an alias of `TableTone`); a `match` on them needs a
    wildcard arm. The table's `frame` axis is now named `variant`.
  - `DISABLED_CONTROL_OPACITY` moved from `idea_theme::extensible` to
    `idea_ui`.

  *Migration:* replace each removed name with the item listed; register
  restyles inside `app()` before the tree is built (a later restyle warns
  once in debug builds). Look and premint behaviour of an unrestyled app
  are unchanged.

- **Collapsible's measured body is three views deep** (`idea-ui`). The
  clip (animated `max-height`) holds an unpadded measured column, which
  holds the padded `body_animated` slot. The body's padding and border no
  longer animate on open/close — the clip reveals them — and only its
  opacity fades. A restyled body padding is now inside the measured
  height. *Migration:* none, unless a test walked the old two-view shape.

- **Nested presses fire only the innermost target on web**
  (`backend-web`). A pressable, button or link inside a pressable used
  to fire inner then outer, because `click` bubbles; native backends
  already delivered the tap to the innermost view only. The innermost
  press target now claims the click and enclosing pressables skip it;
  document-level click listeners still see it.

  Migration: drop any guard that made an outer press handler stand down
  after an inner one (a press timestamp, a "handled" flag). An outer
  handler that relied on running after an inner one needs the inner
  handler to call it.
- **Tables: new prop fields, a reactive `inset_x`, header z-order**
  (`idea-ui`, `table`). `TableProps` gained `columns`, `column_widths`,
  `on_column_resize`, `selection`, `on_reorder` and `empty`;
  `TableRowProps` gained `id`, `selectable`, `draggable`,
  `reorder_group` (and its `Default` is hand-written: `selectable` and
  `draggable` default to `true`); `TableCellProps` gained `padding`,
  `tone`, `sort` and `on_sort`. `Table(inset_x)` is now
  `Reactive<TableInset>` — a `ui!` call site is unchanged, a struct
  literal wraps it in `Reactive::Static`. The pinned header row stacks at
  `z_index` 4 and a frozen header corner at 5 (were 2 and 3), leaving 2–3
  for a row lifted by a reorder drag. On the SDK, `TableProps` gained
  `columns` and `TableRowPrim` gained `data`. *Migration:* fill the new
  fields from `Default`; nothing to change at `ui!` call sites.

- **`table` SDK payload changes** (`table`). For code that builds
  tables below idea-ui: `CellSpanMarker` is now `CellMarker` (it also
  carries a cell's `ColumnSpec`, so a native cell that sizes its column
  is wrapped in one; the old name stays as a deprecated alias);
  `TableFootPrim` is a struct with a `grid` field
  (`TableFootPrim::default()`); `TableRowPrim` / `TableCellPrim` gained
  `grid` (and the cell `column`); `TableCellProps` gained `column`.
  *Migration:* fill new fields from `Default`, use `CellMarker`.

- **Menu labels are one line; `MenuEntry` has two more fields**
  (`idea-ui`). Every `MenuItem` / `SubMenu` label is a single line ending
  in "…" when its row is narrower than it. A menu panel is sized to its
  longest row, so this only shows in a panel capped by the new
  `max_width`, or one narrowed by the viewport, where a label used to
  wrap. `MenuEntry` gained `leading` and `trailing` (see Added), so a
  `MenuEntry { label, on_select, checked }` struct literal no longer
  compiles. *Migration:* build entries with `MenuEntry::new` /
  `MenuEntry::checkable`.

- **Token sets own their names; idea's theme is a `#[derive(Tokens)]`
  set** (`runtime-vocabulary`, `runtime-macros-expand`, `idea-theme`).
  A token set installing a name another, unrelated set already installed
  now panics — in release builds too — naming both sets and the token,
  instead of silently overwriting it. `IdeaThemeDefaults` derives
  `Tokens` (same token names, same install order, byte-identical CSS —
  the website's SSG corpus is unchanged), so `install_idea_theme` claims
  idea's names: an app `#[derive(Tokens)]` set naming `spacing-md`,
  `color-surface` (…) now fails at install. Untyped `install_tokens` /
  `update_tokens` writes are not checked. New derive attributes:
  `#[tokens(flatten)]` (embed another set — an app theme built on idea's
  keeps idea's names and accessors, and may share them), `rename`, `as`,
  `computed(…)`, `vocabulary`; and `AppTheme::current()` /
  `try_current()` read the active theme struct reactively.
  idea's vocabulary types (`IdeaTokens`, `ColorTokens`, `PrimaryTokens`,
  `SpacingTokens`, …) are now aliases of the derived accessor types: every
  accessor (`t.color.surface()`, `t.radius.pill()`) is unchanged, but the
  seven intent and twelve hue aliases are ONE type, and the per-namespace
  `NAMES` / `DESCRIPTORS` consts, `RadiusTokens::PILL` and
  `RadiusTokens::PILL_DESCRIPTOR` are gone. *Migration:* give a colliding
  app set `#[tokens(prefix = "app")]`, or build it on idea's with
  `#[tokens(flatten)] idea: IdeaThemeDefaults`; read names from
  `IdeaThemeDefaults::NAMES` (`use runtime_core::TokenTheme`) or
  `idea_theme::token_descriptors()` instead of the removed consts.

- **Overlays take taps the same way on every backend** (`runtime-vocabulary`,
  `backend-ios-mobile`). What an `overlay()` blocked differed per backend:
  a native portal container spans the viewport, so on macOS an overlay
  with no backdrop swallowed every click on the page; web's root is the
  content's box, so a default overlay's `Dismiss` backdrop covered only
  the content there and a tap beside it reached the page; on iOS nothing
  covered it. Now, per the `BackdropMode` contract: a portal's root never
  takes a tap (`pointer-events: none`) and its content does; a `Dismiss`
  / `Opaque` backdrop is its own `FullScreen` portal behind the content,
  filling the viewport whatever the placement; with no backdrop the page
  stays usable around the content. `backdrop_style` now paints a layer
  INSIDE the backdrop (fill it with `position: absolute; inset: 0`, as
  idea-ui's sheets do). iOS pressables are `IdealystTouchView`s, so an
  `Auto` opt-in under a `none` root takes taps (it was dropped). An
  overlay lowers to two portals when it has a backdrop. *Migration:* an
  app that relied on a backdrop-less overlay blocking the page should ask
  for a backdrop (`BackdropMode::Opaque` blocks without dismissing).

- **`if let` in `ui!` is reactive** (`runtime-macros-expand`). `if let
  Some(x) = sig.get() { … }` lowered to a plain Rust `if let`: it ran
  once and froze at the first value, silently. It now lowers as `match
  EXPR { PAT => …, _ => … }` under the same gate as `match` (a
  signal-free scrutinee stays a plain `if let`). Its bindings are owned,
  as in a plain `if let` — the value is cloned per rebuild; a non-`Clone`
  scrutinee binds by reference — so a closure in the branch can keep one
  (`if let Some(id) = pending.get() { button(on_click = move || … id …) }`).
  A reactive branch is a `'static` `Fn`, so it cannot borrow a local or
  move a capture out; a scrutinee that may read a signal must be written
  with that in mind. Inert value adapters — `.clone()`, `.cloned()`,
  `.copied()`, `.to_owned()`, `.as_ref()`, `.as_deref()` with no arguments
  — count as signal-free when their receiver is, so `if let Some(cb) =
  props.on_add.clone()` stays a plain `if let` (it briefly lowered
  reactively in `runtime-macros-expand` 1.3.0 and failed to compile). A
  reactive `match` / `if let` no longer needs a `PartialEq` scrutinee
  (`runtime-vocabulary`): a comparable value keeps its arm mounted across
  an equal re-fire, and any other value rebuilds its arm on every change.

- **The robot works on Android, and `idealyst test` runs on every platform**
  (`backend-android-mobile`, `build-android`, `run-android`, `run-ios`,
  `run-windows`, `idealyst-cli`, `robot-test`, `runtime-vocabulary`,
  `idealyst`). Android had no robot at all: no `robot` feature, nothing
  installed the driver env or started the bridge, so element verbs answered
  from an empty registry and `idealyst test --android` timed out. It now
  mirrors iOS (driver env, verb router, `screenshot`, `absolute_frame`,
  `is_shown`). `idealyst test` gains `--linux` / `--windows`; it waits for
  its OWN app's fresh registration (it took any live app — another dev
  session's — and pinged it for four minutes), kills the dev session's whole
  process group, and logs the session's output. Remote Windows apps bind a
  per-app bridge port (a second app couldn't bind the shared 9718, and the
  forward reached the first). `IDEALYST_TEST_DRIVER` reaches Android, iOS,
  remote Windows and web apps; read it with
  `runtime_vocabulary::robot::is_test_driven()`. The robot-e2e demo suite
  passes on web, macOS, iOS, Android and Windows. *Migration:* an app that
  read `std::env::var("IDEALYST_TEST_DRIVER")` calls `is_test_driven()`.

- **Robot actions behave like a user** (`runtime-vocabulary`, dev builds
  only). `click`, `type_text`, `set_toggle`, `set_slider` and `focus` on a
  disabled control now fail (`action '…' refused: the element is
  disabled`) instead of calling the author's callback. `set_toggle`,
  `set_slider` and `type_text` move the native widget, then report through
  its own change callback: `set_slider` clamps to the track and snaps to
  `step` (it handed the raw value through). Elements also carry their
  `state` (`value`, `checked`, `disabled`, `focused`), with a new
  `get_state` verb, and `text_area` takes `focus` / `blur`. See
  `docs/robot.md`. *Migration:* a test that drove a disabled control, or
  expected an unsnapped slider value, asserts the refusal / snapped value.

- **robot-test actions and assertions auto-wait** (`robot-test`). As in
  Playwright, an action waits for its element to exist and accept it (a
  disabled control is waited out), and an assertion retries until it holds,
  up to `App::set_timeout` (5 s); both panic with the last thing seen. New:
  element state reads and assertions (`state`, `assert_value`,
  `assert_checked`, `assert_enabled` / `assert_disabled`, `assert_focused`,
  `assert_count`), `label` / `nth` locators, `fill`, `focus` / `blur`,
  `scroll_to`, navigation (`navigate`, `back`, `assert_path`), components
  (`component(name).invoke` / `.prop`), `signal(..).set`, `logs`, and raw
  `call`. The MCP server gains `get_state`, `set_scroll`, the navigator,
  watched-signal and component-instance tools, and `call_verb`.
  *Migration:* a test that asserted a failure right away (expecting a
  missing element to fail fast) now fails after the timeout; failure
  messages read "still failing after …: <last seen>".

- **The robot reads real visibility and scroll offsets** (`runtime-vocabulary`,
  every desktop/web/iOS backend, `robot-test`, `robot-e2e`). Elements carry
  `visible` (the toolkit shows it and its box isn't empty — Playwright's
  rule) and `in_viewport`; scroll views report `state.scroll`. New
  `IntrospectionOps::is_shown` (default `None`), implemented for web
  (`checkVisibility`), macOS, iOS, Linux and Windows; Linux and Windows gain
  `ScrollOps::node_scroll` (Linux also `set_node_scroll`, so the navigator's
  scroll restore works there). robot-test `assert_visible` / `assert_hidden`
  and robot-e2e `to_be_visible` / `not_to_be_visible` now mean visible, not
  mounted, and `assert_in_viewport` / `is_visible` are new. *Migration:*
  a test that asserted `assert_visible` on content behind a closed overlay
  or a navigated-away screen now fails, as it should.

- **`text_input` `secure` masks on Android; remote and dev-wire versions
  bumped** (`backend-android-mobile`, `runtime-vocabulary`, `wire`).
  Android ignored `secure` (a password field showed its text); it now sets
  the `EditText` input type to the password variation, live toggles
  included, keeping the field's typeface. The new `keyboard` hint (below)
  crosses remote bundles as a `Node::TextInput` field, so `CODEC_VERSION`
  is 5 and an app refuses bundles built against 4; and it crosses
  runtime-server dev as `Command::UpdateTextInputKeyboard`
  (`PROTOCOL_VERSION` 24). *Migration:* rebuild remote bundles; update the
  CLI and the dev client together.

- **Robot `drag` moves a slider** (`runtime-vocabulary`, `mcp-server`). A
  `slider` is a native widget with no touch handler, so `drag` on one
  answered "not available", although the tool description said it could
  drag a thumb. Now each point's x across the slider's width sets the value
  (left edge = `min`, right edge = `max`). The value goes through the same
  step-snapped change callback the native control reports to, and the
  native thumb moves with it. A disabled slider, or one with no laid-out
  frame, returns an error instead. The tool description now also says that
  the whole path is sent in one call. A long-press pickup (the dnd SDK's
  default on iOS/Android) therefore never activates. *Migration:* none.

- **Windows stack on windows-rs 0.62** (`backend-windows` major, and the
  crates that build on it). `backend-windows` takes and returns
  `windows::Win32::Foundation::HWND` in its public API
  (`WindowsBackend::new`, `hwnd`, `host_hwnd`, `register_external_view`),
  and that type changed with the 0.58 → 0.62 move. *Migration:* a crate that
  passes HWNDs to or from `backend-windows` moves to `windows = "0.62"` too.

- **`gpu-surface` 2.0: `Requirements::hardware`, `Unsupported::Software`,
  `AdapterFacts::device_type`** (`gpu-surface`, `canvas-vello`). vello now
  steps aside on a software adapter: the WARP shipped with Windows 11
  crashed in vello's pipeline and took the app down on a GPU-less machine.
  `canvas-native` (Direct2D) keeps the canvas there; `canvas3d`
  (`Requirements::NONE`) still runs on WARP. The structs and enum are
  exhaustive, so the new field and variant are breaking. *Migration:* code
  that builds `Requirements` / `AdapterFacts` as a struct literal adds the
  field (or uses `..Default::default()` / `Requirements::NONE`); a `match` on
  `Unsupported` handles `Software`.

- **`build_runtime_server::BuildOptions::app_features`** (`build-runtime-server`
  major, `idealyst-cli`). `idealyst dev --features a,b` turns on the app's own
  features in every mode — native wrappers, the `--local` web bundle, and the
  runtime-server sidecar's dependency on the app (it carried only `sidecar`,
  so `--features vello` did nothing there). `BuildOptions` has no `Default`,
  so the new field breaks struct literals. *Migration:* set `app_features`
  (empty for none).

- **A plain `Table` rounds its corners on web** (`table`, `idea-ui`). A
  table without `scroll_x` or a slot took its style on the `<table>`
  itself, whose `border-collapse: collapse` makes browsers ignore
  `border-radius`, so idea-ui's rounded frame drew square. The table SDK
  now puts a styled table's style on a surface view around the `<table>`
  (as native already did around its grid, and as slotted / scroll-x
  tables already did); an unstyled table stays a bare `<table>`. idea-ui's
  `Table` sheet clips to its rounded frame on every table (the
  `scrolling` axis is gone; the clip is in `base`). *Migration:* none —
  every plain table rounds with no app change.

- **Tabs: the active underline covers the divider; `padding_horizontal`**
  (`idea-ui`). The divider was a border on the bar with 1px of padding
  above it, so the active tab's 2px underline sat just above the line
  instead of on it (a native layer draws its border over every subview,
  so it could not be covered). The divider is now `TabBarRule`, a 1px rule
  the tabs paint over on every backend, and the underline covers it.
  Every tab now sits on the divider, so an inactive tab's hover / focus /
  press draws a 2px gray underline over it (otherwise its state background
  would hide the line). That needs a sheet per selection state:
  `TabButton` (inactive) and the new `TabButtonActive`; `TabButton` loses
  its `active` axis. New `Tabs(padding_horizontal = StackPadding::…)`
  insets the tabs while the divider keeps the bar's full width.
  *Migration:* code that styles with `TabButton` and selects
  `.with("active", "on")` uses `TabButtonActive` instead.

- **Robot drag-and-drop on iOS/Android: `hold_ms`** (`dnd`,
  `runtime-vocabulary`, `mcp-server`, `robot-test`, `robot-e2e`). A
  `Draggable` picks up after a 200 ms long press on phones and tablets,
  timed by an `after_ms` timer. The robot sends a whole `drag` in one
  synchronous call, so that timer never ran and the robot could not
  drag-to-reorder there. `drag` now takes an optional `hold_ms`
  (`Robot::drag_with_hold`, `Locator::drag_with_hold`): after `Began` it
  sends a stationary `Moved` stamped `hold_ms` later. The dnd recognizer
  now also commits a long press when a `Moved` arrives stamped past the
  hold (still within slop) — the timer stays the path for a finger held
  still, which sends no events. For a real finger this only matters when
  the event loop delivers a move before the due timer; the drag then
  begins at the hold point, as the timer would have. *Migration:* none;
  pass `hold_ms: 200` (or more) to drive a mobile reorder.

- **A web file pick never opens a second dialog** (`file-picker`). When
  `showOpenFilePicker()` rejected with anything but `AbortError`, `pick()`
  fell back to a hidden `<input type=file>`. If the rejection came after the
  dialog, as in VS Code's embedded Electron browser where the user's choice
  can be refused after the pick, the user saw a second dialog, their first
  choice was dropped, and cancelling the second resolved as `Cancelled`. Now
  the fallback runs only when the File System Access picker is missing, the
  page is a cross-origin iframe, or the rejection is one the spec raises
  before any dialog (`SecurityError`, `TypeError`). Any other rejection, or a
  failing `getFile()` on a picked handle, returns `PickError::Backend` with
  the browser's reason. The reason is also logged with `log_warn!`. A
  `getFile()` refused for lack of a read grant asks once for
  `requestPermission({ mode: 'read' })` and reads again. *Migration:* none
  needed; handle `Err` from `pick()` as you already must.

- **Robot `click` reaches touch handlers, and a new `drag` verb**
  (`runtime-vocabulary`, `table`, `mcp-server`). `click` used to work only
  on buttons, pressables and links, so a tap recognizer on a view's
  `on_touch` could not be pressed. That covers an idea-ui Table's clickable
  rows. `click` now taps the way a finger does: it goes to the nearest
  element at or above the target that takes a press, and drives an
  `on_touch` handler with a synthesized `Began` → `Ended`. Clicking a Text
  inside a clickable row therefore presses the row, where it used to fail.
  `drag(element_id, points)` sends one pointer along element-relative
  points (`Began`, `Moved`…, `Ended`) for signature pads, pan handles and
  drag-to-reorder. Scene-Registry extensions register their nodes with
  `runtime_vocabulary::robot_ext::register_extension_node`. The Table SDK's
  web cells now do, which adds an `IntrospectionOps` bound to
  `table::register` / `defer` / `register_from_chunk`; every backend
  implements it. *Migration:* a test that expected `click` on a non-pressable
  element to fail may now press an ancestor.

- **Robot queries return document order; text inputs carry a label**
  (`runtime-scene`, `runtime-vocabulary`, `idea-ui`). `find_all_elements`
  returned elements in registry-slot order, and slots are recycled.
  Content a reactive region realized after mount (a step switch, a new
  keyed row) also registered with no parent. Together, a form's inputs
  came back shuffled. Queries now walk the tree top to bottom. Regions carry
  the robot's parent into later realizations through a new scene seam,
  `runtime_scene::install_region_context`. A text input reports its
  accessible name as `label` (its a11y label, else its placeholder).
  idea-ui `Field` and `Textarea` name their input from `label`, or from a
  new `accessibility_label` prop when the visible label is drawn outside
  the component. This also fixes screen readers announcing those inputs
  unnamed. *Migration:* a test that relied on `find_all` order should
  expect screen order.

- **`log_info!` and friends reach the robot's `get_logs`** (`runtime-shared`).
  The log macros wrote only to the platform logger. Nothing fed the robot
  buffer, because no backend installs stdio capture, so `get_logs` was
  empty on every backend. Each line is now also recorded with source
  `"log"` and text `"[LEVEL] msg"` in robot builds.

- **Overlay placement is the same on every backend, matching web**
  (`runtime-shared`, `backend-ios-mobile`, `backend-macos`,
  `backend-linux`, `backend-android-mobile`, `backend-web`). Each native
  backend had its own placement mapping, and they disagreed with web and
  each other. One shared mapping,
  `runtime_shared::primitives::portal::viewport_container_rules`, now
  places the content: `Top` / `Bottom` / `FullScreen` at full width and
  natural height, `Left` / `Right` at natural size in the top corner,
  `Center` at natural size in the middle. What moves: Linux no longer
  centers edge-placed content; iOS drops its 16pt `Center` inset; Android
  honors placement at all (every overlay used to lay out like `Top`); web
  `Center` content no longer wraps at half the viewport width.
  *Migration:* none needed; an overlay that relied on the old per-platform
  position should style its own content.

- **A click-through overlay no longer swallows taps or loses its
  placement** (`backend-ios-mobile`, `backend-macos`, `backend-linux`,
  `backend-android-mobile`). `overlay().click_through(true)` (idea-ui
  `ToastHost`) marks the portal root `pointer_events: None`. On iOS that
  style landed on the portal container, which never read it, so an idle
  toast strip made a band across the screen dead to taps. On iOS, macOS,
  Linux and Android the same style also REPLACED the container's
  placement layout, so a `Bottom` toast host drew at the top. On Linux
  the `None` disabled the whole subtree, so the toast cards themselves
  could not be clicked. All three are fixed: the empty strip passes
  input through, `Auto` children keep it, and placement holds.

- **Overlays mounted in an app's first build are visible on Android**
  (`backend-android-mobile`). The app root was added AFTER them, so an
  opaque root painted over every overlay present at launch (an
  always-mounted `ToastHost`, for one). The root now goes underneath.

- **Windows is per-monitor DPI aware** (`backend-windows`, `host-win32`).
  The backend was DPI-unaware: layout ran on device pixels, native
  controls used 96-DPI fonts and SVGs rasterized at 1x, so on a high-DPI
  monitor everything was small and blurry. Layout, painting, pointer /
  wheel input and graphics surfaces now work in logical px (device px only
  at the Win32/GDI+ edge), SVGs rasterize at the monitor's scale, and a
  move between monitors re-lays out at the new DPI. *Migration:*
  `host_win32::RunOptions` `width`/`height` are now LOGICAL px, so a window
  opens at the same physical size as on other platforms (larger in device
  px on a high-DPI monitor); pointer and graphics coordinates an app
  receives are logical too.

- **Dropping a request future aborts it on Apple and Android** (`net`).
  The desktop and web transports already did; on Apple a dropped future
  let the `NSURLSessionDataTask` download to completion, and on Android
  the worker stayed blocked in the connection (and an abort that landed
  before the connection was published was lost). Dropping the future now
  cancels the task / disconnects, as a `CancelToken` win already did.

- **Views are flex columns on web, as on native** (`backend-web`,
  `backend-ssr`, `css`). On native every view is a flex column. On web a
  view (or pressable, scroll view, link) was a block box unless its own
  style set a flex-container property, so a child's `flex_grow` or
  percentage height did nothing inside it and the same layout filled on
  native but collapsed on web. These elements now carry a `data-iv`
  attribute that one zero-specificity base-reset rule makes a flex
  column; an author `display` or `flex_direction` still wins. SSR emits
  the attribute and the rule. Cost, measured: mount and first layout
  unchanged; a full relayout of ~3,000 otherwise-unstyled views
  3.4 → 8 ms. *Migration:* a web layout that relied on block flow
  inside an unstyled view (children overflowing a fixed-height parent
  instead of shrinking into it, inline-flowing children) now lays out
  as it already did on native. Give such a child `flex_shrink: 0`, or
  set `display`/`flex_direction` on the parent.

- **A tab bar no longer grows by default** (`idea-ui` `Tabs`,
  `idea-ui-nav` `TabBar`). Its host carried `flex-grow: 1` so a bar in a
  row would take the row's leftover width. `flex-grow` grows along the
  parent's main axis, so a bottom tab bar in a column grew in height and
  split the screen with the content above it, on every backend. The host
  now sizes to its tabs (a column stretches it across; in a row it still
  shrinks below its tabs and scrolls). *Migration:* a tab bar in a ROW
  that should take the row's leftover width passes `fill = true`
  (`Tabs(.., fill = true)` / `TabBar(.., fill = true)`). CrewForge: check
  the `Tabs` in row hosts (settings automations/templates, header tabs).

- **`StackHeader` no longer grows** (`idea-ui-nav`). Its bar was a
  `Surface(grow = 1.0)`, i.e. `flex: 1 1 0`. In the usual stack layout (a
  column of header, then the outlet's growing region) it took height
  instead of width and split the screen with the outlet, so screens
  started halfway down and were cut off. The bar now sizes to its content;
  the column stretches it across. *Migration:* none, unless a layout put
  `StackHeader` in a row and relied on it filling the row: wrap it in a
  view with `flex_grow`.

- **Stack `replace` animates on iOS, and Android stacks get native
  transitions and system Back** (`ios-navigator-helpers`,
  `android-navigator-helpers`, `stack-navigator`, `backend-android-mobile`).
  On iOS, `StackHandle::replace` to a different screen now plays the push
  transition (`setViewControllers:animated:YES`) instead of cutting; the
  stack below is kept, so Back still skips the replaced screen. A
  query-only `replace_with_state` still updates in place. On Android,
  stacks were a plain outlet swap with no transition, and system Back left
  the app from any depth. They now get a presenter (`RustStackPresenter`)
  that plays Material's shared-axis transition for push, pop and replace,
  and system Back pops the stack while more than one screen is stacked.
  After a native Back or swipe-back the header now updates to the revealed
  screen on both platforms (it could keep showing the popped one).
  *Migration:* none. To keep a cut between screens, use `reset`.
  On Android a stack screen is laid out against the outlet's size and no
  longer gives the outlet a content height, so a layout that sized the
  outlet by its content should size it explicitly (the default outlet style
  already fills).

- **`image()` takes the same `src` on every platform** (every backend,
  `runtime-shared`, `css`, the CLI). One contract, `docs/image-src.md`:
  `http(s)://` URLs, `data:` URIs (base64 or percent-encoded) and
  `image_asset(..)`. Everything else — a relative path (`/files/abc`,
  `logo.png`), `//host`, `file:`, `blob:` — is rejected on every backend,
  **web included**, with `on_error` and a debug-build warning. Before, web
  resolved a relative path against the page, Linux/Windows/wgpu read it from
  the working directory, and iOS/Android rejected it (CrewForge's kiosk drew
  a blank photo tile on iOS for a `/attachments/<id>` that rendered on web).
  Also: http(s) now loads on Windows and wgpu (was silently blank);
  percent-encoded `data:` works on Linux/Windows/wgpu; PNG, JPEG, GIF, WebP
  and SVG decode everywhere; `on_load`/`on_error` fire on Windows and wgpu
  (never did) and once per outcome everywhere (web fired `on_load` twice for
  a cached image); a non-2xx response is an error; a slow earlier load never
  replaces a newer `src`. Bundled `asset!` images load on every platform:
  the CLI now copies the app crate's `assets/` into each bundle, and web
  serves them at root-absolute `/assets/<path>` (was document-relative,
  broken under nested routes). *Migration:* build absolute URLs
  (`format!("{}{path}", server::base_url().unwrap())`) or ship the file with
  `asset!`/`embed_asset!`; a library ships images with `embed_asset!` (only
  the app crate's `assets/` is copied).
  The wgpu renderer in the browser decodes with the browser
  (`createImageBitmap`, `<img>` + canvas for SVG) instead of linking resvg
  and the `image` decoders: −893 KB of wasm (−350 KB gzip) on the fiddle
  simulator bundle. There a `data:`/embedded `src` settles a tick after
  mount, like `<img>`.

- **The soft keyboard no longer shrinks the app** (`backend-ios-mobile`,
  `backend-android-mobile`). iOS used to cut the layout viewport by the
  keyboard's height and Android let the system resize the window, so
  every screen reflowed (in one jump) when a keyboard opened. Nothing
  avoids the keyboard now unless it sits in the new
  `keyboard_avoiding_view` (see Added), which moves with the keyboard's
  own animation. On Android the window is now laid out edge to edge with
  the system bars re-applied as margins on the host root, so app layout
  between the bars is unchanged. *Migration:* wrap the app root in
  `keyboard_avoiding_view { … }`, and wrap the content of any portal with
  text fields (idea-ui's `Modal` already does). `docs/keyboard.md`.
- **The framework routes inbound links itself** (`deep-link` 2.0). A
  link arriving while the app runs now moves the navigators on its own
  (and a launch link opens its screen on the first mount), and
  `feed_link` routes the link as well as notifying observers (it now
  returns whether the link landed). An app that navigated from inside
  `on_link(|link| …)` — the pattern the SDK used to recommend — will now
  navigate twice. *Migration:* delete your own routing from `on_link`;
  keep `on_link` for observing (analytics, a toast), use `intercept` to
  hold or rewrite a link before the navigators see it, and don't feed
  `popstate` / in-app navigations through `feed_link`.
  `docs/deep-links.md`.
- **Remote bundles must be rebuilt again** (`runtime-vocabulary`,
  `remote::CODEC_VERSION` 3). `Node::View` carries the new
  `keyboard_avoid` field; an older bundle is refused with
  `LoadError::IncompatibleCodec`. `ViewPrim` gains a public
  `keyboard_avoid` field, so a `ViewPrim { .. }` literal needs it
  (`keyboard_avoid: None`); the builders are unaffected.

- **Remote bundles must be rebuilt** (`runtime-vocabulary`). A list of
  numbers (`Vec<u32>`, `[f64; N]`, …) now crosses between an app and a
  remote bundle as one little-endian byte run instead of element by
  element, and the bundle's receive buffer is reused instead of being
  cleared byte by byte. Sorting 200k numbers through a `#[host_fn]` took
  339 ms before, slower than sorting inside the bundle, and takes 7.8 ms
  now (2.0 ms natively).
  A bundle reports the codec version it was built with
  (`remote::CODEC_VERSION`, now 2), and the app refuses one that reports
  another version or none with `LoadError::IncompatibleCodec`, so an old
  bundle can't have its lists misread. *Migration:* rebuild your bundles
  against the new framework version.

- **`DateLabels` gains a `weekdays` field** (`idea-ui` 3.0). The full
  weekday names back the new `dddd` date-format token, which sits beside
  the other new name tokens `ddd`, `MMM` and `MMMM`. The struct's fields
  are public, so code that builds a `DateLabels { .. }` literal no longer
  compiles. *Migration:* add `weekdays: [..; 7]` (full names, Monday
  first) to the literal, or start from `DateLabels::english()`.
- **A non-dismissable `Modal` ignores Escape and back** (`idea-ui`). With
  `dismissable = false`, Escape and Android's back key no longer reach
  `on_dismiss`, which is what the prop's doc always said. The modal still
  consumes the gesture, so on Android back does not pop the screen
  under it. *Migration:* close a non-dismissable modal from its own
  content by setting `open` to false.
- **Pressable chips reserve their focus border** (`idea-theme`). A `Chip`
  with an `on_select` keeps a transparent 1px border at rest, so focus
  only changes the border's colour. Before, pressing a chip grew it 2px
  and shifted the layout. Soft, solid and ghost pressable chips are
  therefore 2px larger at rest than before. Badges, Alerts and chips
  without `on_select` keep their size. *Migration:* none needed.

- **`sync`: getting a partition is synchronous** (`sync`).
  `SyncEngine::partition` and `SharedPartition::open` were `async fn`s
  that created their signals when the task first resumed, and a tab
  becoming leader created the owner partition's signals from the Web
  Lock callback. Neither place has the reactive world entered, so both
  panicked with `signal()/effect() called outside World::enter` on every
  platform — `todo-sync-demo` could not start. Both now return the
  handle at once, with its signals created and empty, and load in the
  background; every async operation waits for the load. New:
  `loaded()`, `ready()` and (on `Partition`) `load_error()`. *Migration:*
  drop the `.await?` and the surrounding `spawn_async`, and call them in
  a component body or `app()` instead of from a task or event handler;
  read the load outcome from `loaded()` / `ready()`.
- **Release web builds move lazy-only data out of the main bundle**
  (`wasm-carve`, `build-web`, `idealyst-cli`). Data only lazy code reads —
  an SDK's embedded tables, a lazy area's constants — is zeroed in
  `main.wasm` and put back by the lazy module that reads it when it loads,
  or once by the shared chunk when several modules read it. This was
  `--data-prune`, off by default since the walrus splitter's guess at what
  main reads corrupted apps. The choice is now exact: everything main's
  own code can reach, per the linker's relocation records, stays; a module
  whose relocations don't account for every address it holds is not
  pruned at all; and a function main holds a pointer to keeps its table
  slot in main. On CrewForge the main bundle went from 1.94 MB to 1.25 MB
  brotli'd (−36%), the PDF area's module growing by the PDF data it
  alone reads. *Migration:* none needed; `idealyst build --web --release
  --no-data-prune` keeps all data in main, and `--data-prune` is accepted
  and does nothing.
- **`ui!` / `jsx!` reject props a primitive does not accept** (`runtime-macros`).
  A typo, a prop the primitive never had, a duplicate, a conflicting pair
  (`image` `src`+`asset`, `icon` `animate`+`draw_in`, `link`
  `external`+`route`, `flat_list` `gap`+spacing, `text` `content` plus a
  body), a lone slider `min`/`max`, or children on a childless primitive
  is now a compile error on the prop name, listing the valid props and the
  closest match. All of these used to compile and be silently dropped.
  The flip side is also observable: props that were dropped now take
  effect — `view(on_touch / on_wheel / on_hover / on_file_drop / safe_area
  / preserves_focus / bind)`, `image(on_load / on_error)`,
  `text_input(on_focus / on_key_down)`, `icon(size)`, `link(url /
  on_activate)`, `bind` on every primitive. *Migration:* fix the prop the
  error names, or chain the builder method it suggests; re-check any
  inline handler you had written that never fired, because now it does.
- **Navigator route ties resolve deterministically** (`runtime-vocabulary`).
  When several patterns match a URL, the one consuming more segments
  wins, then the one with more literal segments (`/projects/new` beats
  `/projects/:id`), then the first registered. Equal-length ties used to
  follow `HashMap` order and could differ between runs of the same
  binary; the stack's cold re-mount path had no ranking at all.
  `NavScreenEntry` gains a public `order` field, so a struct-literal
  construction must add it. *Migration:* a `from_segments` that rejected
  a sibling's literal to force the tie can go; with two `:param`
  patterns of equal length, registration order now decides.
- **`Dismiss` backdrops dismiss on any mouse button** (`runtime-vocabulary`,
  `backend-macos`, `render-wgpu`). A right- or middle-click on a
  popover, menu, select or modal backdrop now calls `on_dismiss` and
  suppresses the native context menu. To carry it, macOS and the wgpu
  engine now deliver secondary presses to `on_touch` as a single
  `Began`, as web already did. GTK and Windows still report primary
  only. *Migration:* a hand-written `on_touch` that should ignore
  right-clicks checks `pointer_button().is_primary()`.
- **`flat_list` re-renders a row whose item changed under the same key**
  (`runtime-shared`, `runtime-vocabulary`, `backend-web`,
  `backend-android-mobile`). On web and Android a surviving key kept its
  row as-is, so an edited item showed stale content. Each surviving key's
  item is now compared (`==`) with the item its row was rendered from; a
  changed row is rebuilt, an unchanged row keeps its native node (focus
  and row state survive edits elsewhere). iOS, macOS, GTK and wgpu
  already rebuilt every visible row. `VirtualizerCallbacks` gains an
  `item_changed` field, so a third-party backend constructing it must
  pass it through. *Migration:* a row that edits its own item (a
  `text_input` writing back into `data`) now remounts on each edit — keep
  such fields as signals inside the item so the `Vec` does not change.
- **`idea-ui` `Chip` without `on_select` is a plain view**, not a no-op
  pressable, so it no longer swallows taps meant for what is behind or
  around it. The `tag` / `tag.label` premint identities gained a size
  axis (class names regenerate).
- **`Modal`'s `width` above 560 takes effect** (`idea-ui`). The sheet's
  `max_width: 560` silently capped every centered modal; an author width
  now wins, still capped to the viewport. Modals that set a large width
  and relied on the cap get wider.
- **Cookie deletions mirror the cookie they clear** (`server`,
  `server-kit`). New `Cookie::clearing()` copies name, Path, Domain,
  Secure, HttpOnly and SameSite onto an empty, `Max-Age=0`, past-`Expires`
  cookie; `Sessions::end` sends its own session cookie's clearing form, so
  logout works for non-`Secure` or custom-Path/Domain session cookies.
  `clear_cookie(name)` is now `#[must_use]` (calling it without
  `set_cookie` never cleared anything) and every deletion carries
  `Expires`. *Migration:* for a cookie set with non-default attributes,
  replace `clear_cookie(name)` with `the_same_cookie("").clearing()`.
- **Frame and timer handles are `f64`** (`web-glue`; fixes in
  `backend-web`, `camera`, `screen-recorder`). `Window::request_animation_frame`
  and `Window::set_timeout` return, and `cancel_animation_frame` /
  `clear_timeout` take, the host's id as an `f64` instead of an `i32`. A
  fake clock issues ids an `i32` can't hold: Playwright's `page.clock`
  (`install()` and `setFixedTime()`) numbers its timers from `1e12`. The
  truncated id made every cancel miss, so a cancelled frame or timeout
  still fired into its dropped closure and logged `web-glue: callback #N
  called after its Rust owner dropped it`. The camera's teardown in a
  pinned-clock e2e run hit this, and so did the web scheduler's cancelled
  `after_ms` / `after_animation_frame` / `raf_loop` and the screen
  recorder's frame interval. *Migration:* code that stores one of these
  handles changes its type from `i32` to `f64`.
- **`ota-index` 0.2 and `ota-macros` 0.2 need `ota` 0.2** (`ota-index`,
  `ota-macros`, `ota`). `Index` gains a pub `generation` field and
  `Bundle` a pub `pinned` field, and `Bundle::withdrawn` changes from
  `Vec<Release>` to `Vec<Withdrawn>` (the release, plus when it was taken
  down, whether with the kill switch, and why; the release itself is
  `.release`). Code that builds an `Index { .. }` or `Bundle { .. }`
  literal, or reads a withdrawn entry as a `Release`, no longer compiles.
  Indexes already written still parse: a missing `generation` reads as 0
  and an old withdrawn entry as a `Withdrawn`. `ota::config!()` now
  expands to an `ota::Config` with `resolver` and `host_fns`, so
  `ota-macros` 0.2 only works with `ota` 0.2. *Migration:* take both
  together, add `generation: 0` / `pinned: None` to literals (or start
  from `Index::new()` / `Bundle::default()`), and read
  `withdrawn[i].release` where you read `withdrawn[i]`.
- **Canvas renderers draw layers only where the scene places them**
  (`canvas-core`, `canvas-native`, `canvas-vello` 2.0). `paint_scene`
  now hands a renderer a placed scene: each texture layer sits at the top
  level with the transform and clip reset around it, and a layer the
  scene never placed is appended at the end, so an app sees the same
  picture as before. A renderer fed a raw `Scene` is what changes:
  `canvas_native::make_2d_rasterizer` no longer draws the layers after
  it, so a scene that did not come from `paint_scene` /
  `CanvasPrim::paint` must go through `place_textures(scene, n)` first
  or its layers are not drawn. On wasm32,
  `canvas_vello::build_canvas` now takes `&Rc<CanvasPrim>` instead of
  `&Rc<CanvasProps>`. *Migration:* pass the scene through
  `place_textures`; build a `CanvasPrim` for `build_canvas`.
- **Shadow and gradient-stop colors are tokens** (`runtime-shared`,
  `css`, every backend, `idea-theme`). `Shadow::color` and
  `GradientStop::color` are `Tokenized<Color>`, like `background`, so a
  theme-driven shadow or gradient re-tints on a swap — on web through
  `var()`, including premint-minted classes. Literal colors render and key
  exactly as before. `StyleRules` gains `shadow_transition`, and the
  `IdeaTheme` trait gains a required `effects()` (with an `effects` field on
  `IdeaThemeDefaults`). *Migration:* write `color: Color(..).into()` in a
  `Shadow` / `GradientStop` literal; add `shadow_transition` (or
  `..Default::default()`) to an exhaustive `StyleRules` literal; a
  hand-written `impl IdeaTheme` returns its `Effects` (start from
  `light_theme().effects`). `app_theme!` forwards it for you.

- **`scroll_view` takes a `ScrollAxis`** (`runtime-shared`,
  `runtime-vocabulary`, every backend). For backend authors and code that
  builds scroll payloads by hand: `ScrollOps::create_scroll_view` takes
  `axis: ScrollAxis` instead of `horizontal: bool`, and
  `ScrollViewPrim::horizontal` is now `axis`. The remote element codec
  carries the axis (`CODEC_VERSION` 7), so a remote bundle must be
  rebuilt against it. The `table` SDK's `TableProps` and `TablePrim`
  gained `scroll_y`. *Migration:* pass `ScrollAxis::from_horizontal(h)`
  (or match `axis.scrolls_x()` where you read the field); fill
  `scroll_y` from `Default`.

### Added

- **Style fields for a tap area past the box** (`runtime-shared`,
  `runtime-vocabulary`, `runtime-macros-expand`,
  `runtime-macros-declarative`, `design-model`, `wire`, `dev-client`,
  `dev-server`: minor; #3956). `StyleRules` gains `hit_slop_top`,
  `hit_slop_right`, `hit_slop_bottom`, `hit_slop_left` and `min_hit_size`
  (`Length`s, unset by default), and `stylesheet!`, declarative components
  and design files take the shorthands `hit_slop`, `hit_slop_horizontal` and
  `hit_slop_vertical`. They never change layout, painting or scroll extents.
  `runtime_shared::touch::hit_slop` holds the press decision every backend
  will share (`HitSlop::of`, `probe_point`, `resolve` over a `HitSlopTree`).
  No backend acts on the fields yet, so a press still lands on the box; web,
  iOS and Android follow. The remote codec carries the fields
  (`CODEC_VERSION` 34: rebuild remote bundles); the wire protocol version is
  unchanged, an older peer decodes the style without them. *Migration:* add
  the five fields (or `..Default::default()`) to an exhaustive `StyleRules`
  literal or destructure. [Styling](docs/styling.md).

- **Web presses a control through its hit slop** (`css`, `backend-web`:
  minor; #3956). A press that lands past a control's box but inside its tap
  area (`hit_slop_*`, `min_hit_size`) goes to the control as a press on its
  box, once, for a pressable, a press-down pressable, a button, a link and a
  text field, by mouse, finger or pen. `rules_to_css` writes the five fields
  to the custom properties `--iy-hit-t`, `--iy-hit-r`, `--iy-hit-b`,
  `--iy-hit-l` and `--iy-hit-min`; `css::HIT_SLOP_PROPERTY_RULES` registers
  them as lengths (the web backend inserts them, SSR's reset is unchanged) and
  `rules_to_css_resolved` (email) leaves them out. The pressed state is
  `:is(:active,[data-iy-pressed]):not([disabled])`, so a style sheet that
  matched the old `:active:not([disabled])` spelling in CSS it wrote by hand
  needs the new one. iOS and Android don't act on the fields yet. A drag
  handle pressed in its slop by a finger inside a scroller can't stop the
  browser's scroll, and a browser without `@property` uses boxes only.
  [Styling](docs/styling.md#hit_slop--a-tap-area-past-the-box).

- **iOS presses a control through its hit slop** (`backend-ios-mobile`:
  minor; #3956). A primary press (finger, pen or mouse) that lands past a
  control's box but inside its tap area (`hit_slop_*`, `min_hit_size`) goes
  to the control as a press on its box, for a pressable, a press-down
  pressable, a link, a `UIButton`, a toggle and a text field or area. The
  outermost framework `hitTest:withEvent:` decides once per touch and UIKit
  delivers the touch to the control with its real location, so the pressed
  state, focus, long press and an ancestor's scroll work as on the box.
  Hover, nil-event and secondary-click hit tests use the box. Android doesn't
  act on the fields yet. Whether UIKit's own controls count a lift in the tap
  area as "inside" is checked on a device.
  [Styling](docs/styling.md#hit_slop--a-tap-area-past-the-box).

- **A phone `PageHeader` can draw its primary as a bare glyph**
  (`idea-ui-layout`; #4276). `install_layout_defaults(LayoutDefaults {
  phone_primary: PhonePrimary::Bare })` sets it for the app, and
  `PageHeader(phone_primary = …)` for one header: a ghost icon button in the
  primary's tone, the size of the filled one. The default stays filled.

- **A `#[component(declarative)]` takes `styles` and an optional `test_id`**
  (`runtime-macros-declarative`, `runtime-macros-expand`,
  `runtime-vocabulary`, `design-model`, `design-codegen`; #4238, #4239).
  Declare `#[prop(static)] styles: PillSlotStyles` and apply it on every
  binding of an own slot with `.overridden(styles.root.as_ref())`, inside
  `if`, `match` and `for` too; a binding that misses it doesn't compile. A
  primitive's `test_id` setter now also takes an `Option`, so `test_id =
  test_id` forwards an optional id, and a design may write
  `"test_id": {"prop": "test_id"}` over an optional text prop.
  [Component patterns](docs/component-patterns.md).

- **The design studio's frame, files and footer after review**
  (`design-studio`; spec 3868 UI-1, 2, 4, 5, 6, 14, #4188). No footer
  control covers another at any width, a phone's footer is two rows, and the
  mode and theme selects lead with their icons, named modes under a rule. The
  filter and the file rows keep keyboard focus; a renderer error no longer
  stays over the next design; an app is headed and copied by its own name,
  and Light + dark as `light and dark`; the panes' rules meet and toasts sit
  at the top.

- **A bare Nav `SplitView` pads nothing beside its rule** (`idea-ui-layout`
  minor; #4188). `bare = true`, which only an Inspector read, now also drops
  the room a Nav split's list and destination keep on each side of the rule,
  for content that brings its own padding and rules.

- **`Select` takes a `leading_icon` and rules between rows** (`idea-ui`
  minor; #4188). `leading_icon` puts a glyph before the value and keeps the
  chevron (`icon` replaces the chevron). `SelectOption::rule_before()` draws a
  rule above a row, in `Select` and `Autocomplete`.

- **`AppFrame`'s sidebar is resized by dragging its edge**
  (`idea-ui-layout`, `idea-ui-nav` minor; #3951).
  `resize = Some(SplitResize::new(width))` gives the pinned sidebar the
  handle a resizable `SplitView` has: drag, arrow keys, double press to
  reset, `on_end` to save the width, between `min` (200) and `max`
  (`SIDEBAR_RESIZE_MAX`, 480). `sidebar_width` now also takes a signal; an
  `AppFrameProps` built as a struct literal wraps it in `Reactive::Static`.
  `LayoutLabels` gains `resize_sidebar`, and `AppShellProps` gains
  `resizing` and `sheet_width`.
  [Layouts guide](crates/mcp/catalog/guides/layouts.md#a-sidebar-the-reader-resizes).

- **`SelectOption::with_icon`** (`idea-ui` minor; #4151). A menu row in
  `Select` and `Autocomplete` can lead with an icon, hidden from assistive
  technology since the label names the row. The trigger and the input still
  show the label alone. `SelectOption` gained the public field `icon`.

- **Slots: `Slot<T>`, `Children` and `slot name(arg) { … }`**
  (`runtime-vocabulary`, `runtime-macros`, `runtime-macros-parse`,
  `runtime-macros-expand`, `runtime-macros-declarative`, `idealyst`
  minor; #4079). `Slot<T>` (`idealyst::slot::Slot`, by path until the next
  major frees the name) is UI a component is handed: a `Copy` builder,
  unset by default, with `is_set()`, `build(data)`, `#[prop(required)]`
  and `#[prop(args(…))]`. A `Slot` with no data is placed by naming it.
  `Children` names `Vec<Element>`, the default slot. A call fills a slot
  inside the component's block with `slot name { … }` or
  `slot name(arg) { … }`; the same syntax fills `Element`,
  `Option<Element>`, `Rc<dyn Fn() -> Element>` and builder types such as
  idea-ui-layout's `Slot`. Under hot reload an edit inside a fill is shown
  in place; adding, removing, renaming or reordering fills rebuilds. A
  declarative component lowers a fill with no data into `slots`; one with
  data is refused. See
  [component patterns](docs/component-patterns.md#slots-ui-passed-in).
  *Migration:* an inline prop whose own data type is named `Slot` or
  `Children` is no longer wrapped in `Reactive`; mark it
  `#[prop(reactive)]`. Code that matches `runtime_macros_parse::UiNode`
  exhaustively adds its `Fill` variant.

- **`#[component(declarative)]` can pass and call events**
  (`runtime-macros`, `runtime-macros-expand`,
  `runtime-macros-declarative`, `runtime-vocabulary`, `mcp-catalog`,
  `catalog-scan`, `design-host`, `design-model`, `design-mcp` minor;
  #4080). Its props may be `Event<T>`, and a handler is written as data:
  `on_click = remove`, `change(checked.not())`, `rename(id, payload)`,
  `save(id)`, `navigate("home")`, or a list. A function it calls is marked
  `#[declarative_fn]` (or `#[declarative_fn(name = "toast.show")]` for an
  action): owned arguments, no return value, not `async` or generic. A
  call to an unmarked one is a compile error, and the catalog's verdict
  gives the reason `function_not_declarative`. The catalog lists marked
  functions (`declarative_fns`) with their arguments, and design-mcp
  checks a design's `call` and `action` against them; without
  `--project-host` an unknown one is a warning. `design_generate`
  (`design-codegen` minor) writes these forms and `Event<T>` props, so a
  definition with events compiles; it can hold a list of actions. An
  event's payload takes the type its value has, and a hand-written fn's
  stub is marked. `open.toggle()` and `query.set(…)` are reserved.
  *Migration:* regenerate a definition that has events and add
  `#[declarative_fn]` to the functions in its slot module; do the same
  for the functions a hand-written `declarative` component calls; add
  `functions` to an exhaustive `design_model::Vocabulary` literal.

- **A declarative design's handlers can be lists, pass a payload on, read
  a record payload by field, and call Rust functions by path**
  (`design-model`, `design-live` minor; #4080). In a format-3 file an event
  prop takes a list of actions run in order; `{"emit": "on_change"}` with
  no `args` hands the payload on as it is (it was an `emit-args` error);
  `{"arg": 0, "field": "id"}` reads a record payload. `{"call": "save"}`
  replaces `{"slot_fn": "save"}`: old files load and save as `call`, and a
  longer path (`app::actions::save`) names a function marked
  `#[declarative_fn]`. An event names its arguments with `"args": ["x",
  "y"]`; one with several and no names, or a name without `on_`, gets a
  warning. A live drawing does nothing for an action it doesn't link and
  notes it, where it refused to draw. `Expr::Arg` is now a struct variant
  and `Action::SlotFn` is `Action::Call`.

- **`Event<T>`, a component's typed output** (`runtime-vocabulary`,
  `runtime-macros-expand`, `runtime-macros-declarative` minor; #4078).
  Declare `change: Event<bool>`, call `change.emit(v)`, and the caller
  binds `on_change = …`: a closure (a tuple payload whole or by field, or
  ignored), an `Rc<dyn Fn(T)>` or an `Option` of one, or its own event. An
  event also fills such a callback prop and a primitive's handler. It is
  unset until bound, `Copy`, and `#[prop(required)]` makes an unbound one
  a compile error. `#[prop(args(x, y))]` names the payload. Existing
  callback props are unchanged. Previews and design tools attach or unset
  one as they do an optional callback, and a remote component can bind the
  events of the app's components. A remote bundle that doesn't send an app
  component's required event fails that component with the error any other
  required prop gives (#4126). A parameter you already type as your own
  generic `Event<…>` is now read as an output: spell it by an alias. `Event`
  joins the `idealyst::*` and `runtime_core::*` globs, where a second glob
  that also exports an `Event` makes the name ambiguous; import the one you
  mean. [Events](docs/component-patterns.md#events-data-going-up).

- **`handler!`, an event handler written as data** (`runtime-macros`,
  `runtime-macros-expand`, `runtime-vocabulary`, `runtime-core` minor;
  #4078). `on_click = handler!(change(checked.not()))` emits with a mapped
  payload, `handler!(rename(id, payload))` uses the incoming one, and
  `handler!([save(form_id), close])` calls each in order; `navigate("id")`
  and `open_url(url)` too. It fills an `Event`, a callback prop or a
  primitive's handler, in `ui!` and `jsx!`. Values are read when the event
  fires. Inside `ui!` and `jsx!` a bare `handler!` is this one, so an app's
  own macro of that name is written with a path there (`my::handler!`,
  #4126). [Events](docs/component-patterns.md#events-data-going-up).

- **A callback prop fills a primitive's handler** (`runtime-vocabulary`,
  `runtime-macros-expand` minor; #4078). `pressable(on_click = on_remove)`
  takes an `Rc<dyn Fn()>` or an `Option` of one. `None` leaves an optional
  handler unattached.

- **`jsx!` infers a closure's types from the prop**
  (`runtime-macros-expand` minor; #4078). `<Tabs on_change={move |id| …}/>`
  compiles as it does in `ui!`, made with `handle`.

- **Generated declarative components compile, events excepted**
  (`design-codegen` minor; #3909). `design_generate` writes conditions and
  picked values as combinators, marks list props `#[prop(reactive)]`, and
  drops `#[prop(required)]` where the prop's type has a default, so its
  modules compile and follow their caller. Leaving such a prop out is no
  longer a compile error: it takes the default. Refused, with a reason: a
  live value given to an icon, image or choice prop that has no default; a
  comparison whose first operand is plain and whose second follows a prop;
  text that `ui!` would read as a hole; and a loop item that a live branch
  would have to give up twice (put that row in its own component). A
  definition that uses an event still only round-trips.

- **Combinators on `Reactive`, and `ui!` control flow that follows a prop**
  (`runtime-vocabulary`, `runtime-macros-expand` minor; #3909). A body runs
  once, so `!checked` or `a == b` on a prop had no form that followed the
  caller. `a.not()`, `.and(b)`, `.or(b)`, `.eq(b)`, `.ne(b)`, `.is_some()`,
  `.is_empty()` and `.select(x, y)` now make a handle from handles, plain
  values and signals. In `ui!`, `if let Some(x) = prop` on an optional prop
  builds its branch while there is a value, with `x` a handle that follows
  it; `match prop { … }` switches arms by the prop's value; and `for x in
  prop, key = …` follows a `#[prop(reactive)]` list. The same spellings on
  plain values are plain Rust, as before, and so are their borrows and
  moves in a closure (#4119). `match` and `if let` go by the names
  `#[component]` knows are handles: its props, and `let`s typed
  `Reactive<…>` or bound to a handle or a combinator. In a helper fn or on
  a field, write `match kind.get() { … }`. A handle on a `T` also fills
  another component's `Option<T>` prop. [Reactivity](docs/reactivity.md).

- **A setter per axis on `SlotStyle`** (`runtime-macros-expand`,
  `runtime-vocabulary` minor; #3909). For a sheet `Row` whose slot has
  `variant active { off(_t) {} on(_t) {} }`, `component_styles!` generates
  `RowStyles::root().active(v)`. It takes what `.set` takes for that axis; an
  `off`/`on` axis also takes a `bool`, a signal or a handle on one. The
  setters are methods of the generated `RowAxes` trait, so another module
  that uses them imports it. An axis named like a `SlotStyle` method (`set`,
  `raw`) gets none.

- **A declarative body follows its props** (`runtime-macros-declarative`
  minor; `runtime-macros`, `mcp-server`, `idealyst-cli` patch; #3909). An
  expression over a prop in a `#[component(declarative)]` body is a
  combinator, and lowers to the design format's form. `.get()`, `!x`, `a ==
  b`, `x.is_none()`, an `if` value or any other method on a prop is refused
  with the new `reactive_read`, which writes out the spelling to use; a prop
  given to a primitive prop that is read once, at mount (`autofocus`), is
  refused with `set_once_reactive`, which asks for `#[prop(static)]`.
  `.clone()` on a loop item is a read of it. Text that `ui!` draws as
  written, such as `"a {{ b"`, now lowers as written too.
  [Design primitives spec](docs/specs/3868-design-primitives.md#92-the-subset-as-rust).

- **Linux applies a `button`'s style `color` and font** (`backend-linux`
  patch; #4074). Both were ignored: the label and icons stayed in the desktop
  theme's colour and font. The button's measured size follows its font.

- **macOS applies a `button`'s style `color` and font** (`backend-macos`
  patch; #4074). Both were ignored: the label and icons stayed in the system
  colour and font. The button's measured size follows its font.

- **Linux draws `button`'s `leading_icon` / `trailing_icon`** (`backend-linux`
  patch; #3982). Both were ignored. Each is 1em with a 0.4em gap, follows the
  button's CSS colour, and swaps in place on a live change.

- **iOS draws `button`'s `trailing_icon`** (`backend-ios-mobile` patch; #3982).
  Only the leading icon was drawn. Both are now 1em of the title font (they were
  20pt) with a 0.4em gap, follow the title colour, and swap in place on a live
  change.

- **Android draws `button`'s `leading_icon` / `trailing_icon`**
  (`backend-android-mobile` patch; #3982). Both were ignored. Each is 1em of the
  label's text size with a 0.4em gap, follows the text colour and disabled
  state, and swaps in place on a live change.

- **SSR renders `button`'s `leading_icon` / `trailing_icon`** (`backend-ssr`
  patch; #3982, the SSR part of #3977). The server output dropped both. It now
  emits the web backend's markup (icon, label `<span>`, icon), and a live change
  swaps the icon in place.
- **Web hydrates and relabels icon buttons** (`backend-web` patch; #3982).
  Hydration skips the server's icon children, and a live label change writes the
  label `<span>` where it used to replace the button's text and drop both icons.

- **macOS draws `button`'s `leading_icon` / `trailing_icon`** (`backend-macos`
  patch; #3982). Both were ignored, at creation and on a live change. The
  `NSButton` draws each 1em of its font with a 0.4em gap either side of the
  title, in the title's colour, and a change swaps it in place.

- **The GPU backend draws `button`'s `leading_icon` / `trailing_icon`**
  (`render-wgpu` minor; #3982). Both were ignored, at creation and on a live
  change. As on web, each is 1em of the button's font with a 0.4em gap, in
  the label's colour, and a change swaps it in place. `NodeKind::Button`
  carries the two icons.

- **A live `icon` `data` swaps the glyph on macOS, iOS and Android**
  (`backend-macos`, `backend-ios-mobile`, `backend-android-mobile` patch;
  #4029). `icon(data = signal)` drew the first glyph and never changed it.
  The swap keeps the icon's colour, size and stroke progress, including
  between an outlined and a filled glyph. On macOS and iOS the tint is now
  written to the glyph layer by name: on an icon with a
  `background_gradient` the first sublayer is the gradient.

- **Live primitive setters on macOS, iOS and the GPU backend**
  (`backend-macos`, `backend-ios-mobile`, `render-wgpu`, `runtime-shared`
  minor; #3943). A change to any live prop now updates the mounted view
  instead of panicking. `AnchorDriver`, `PassAnchor` and `EdgeWatch` gain
  `set_start_threshold`. Values a backend cannot show at all, such as a
  link's `target` or macOS's `selectable`, stay as at mount:
  [Live and set-once props](docs/primitives.md#live-and-set-once-props).

- **Live primitive setters on Android, Linux and Windows**
  (`backend-android-mobile`, `backend-linux`, `backend-windows`,
  `runtime-vocabulary` minor; #3943). A change to `preserves_focus`,
  `activation`, `selectable`, keyboard avoiding, the scroll end and
  virtualizer thresholds, the virtualizer's layout, `text_area`
  `placeholder` / `wrap` / rows, the slider's range, the spinner's
  `color` or a portal's target and `trap_focus` now updates the mounted
  view instead of panicking. `TextOps::create_switchable_text` and
  `create_switchable_styled_text` let a backend choose the node for a live
  `selectable`; both default to the node a fixed value gets. Also fixed: a
  slider bound to a signal ignored changes from code on Android and
  Windows, and a press inside a combobox blurred its text input on Linux.
  A few values have nothing to show them with and stay as at mount:
  [Live and set-once props](docs/primitives.md#live-and-set-once-props).

- **`selectable` text works in a `for` over a range**
  (`runtime-vocabulary` patch; #3943). A backend that mounts such rows in
  one batch made plain text of it. Rows with a selectable text now mount one
  by one.

- **A live `text_input` `placeholder` updates on Android**
  (`backend-android-mobile` minor; #3943). The change was ignored.

- **One press on Linux is one action when its handler switches `activation`**
  (`backend-linux` patch; #3943). A down-mode press whose handler switched
  the pressable to release mode fired again when the button came up. A press
  now keeps the mode it began with.

- **Primitive setters are live** (`runtime-world`, `runtime-shared`,
  `runtime-vocabulary`, `backend-web`, `backend-ssr`, `wire`,
  `dev-server`, `dev-client`, `host-mock`, `mcp-catalog`,
  `design-manifest` minor; `runtime-macros-expand` patch; #3943). Every value prop in spec 3868 §9.5's
  live rows, and the accessibility setters, take `impl IntoValue<T>`; a
  signal or closure updates the mounted widget in place, and plain
  values compile as before. The set-once props are listed in
  `mcp_catalog::SET_ONCE_PROPS`, say so in their docs and carry
  `set_once` in the design manifest. The remote codec is version 33 and
  the dev wire protocol 39. Web, SSR and runtime-server implement the
  updates; the native backends implement theirs in the two entries above.
  Code that reads these fields off a `prims` struct now finds a
  `Value<T>`. A hand-written partial backend also needs
  `impl caps::A11yOps for X {}` before it can call `register_view`,
  `register_text` and the other per-primitive registrations. A setter
  argument written as `x.into()` no longer infers its type: drop the
  `.into()`.
  [Live and set-once props](docs/primitives.md#live-and-set-once-props).

- **`text(runs = v)`: styled text runs in `ui!` and `jsx!`**
  (`runtime-macros-expand` minor; `mcp-catalog`, `design-manifest`,
  `runtime-macros-declarative` patch; #3920). The `text` tag takes a
  `runs` prop (a `Vec<TextRun>` or a closure returning one), which lowers
  to `styled_text(v)` with the tag's usual setters (`selectable`,
  `on_link`, `style`, accessibility). With `content` or a `{ … }` body it
  is a compile error, since the runs are the whole text. The catalog
  lists the spelling. A `#[component(declarative)]` body that uses it is
  refused (`code_expression`) until the design model has a form for
  styled runs. [Styled runs](docs/primitives.md#styled-runs--inline-styled-ranges-in-one-paragraph).

- **Text f-strings read one field of a binding: `"Tab {tab.label}"`**
  (`runtime-macros-expand`, `runtime-vocabulary` minor; `mcp-catalog`,
  `runtime-shared` patch). A `ui!`/`jsx!` text hole may be a binding plus
  one field (`{item.field}`, with a spec too: `{row.total:>6}`). It
  borrows the field, so it works on loop items and references, and is
  typed like a bare binding: a `Display` field bakes in, a
  `Signal`/`ReadSignal`/`Memo`/`Reactive` field stays live (the slot
  traits gain `&Signal`, `&ReadSignal`, `&Memo` and `&Reactive` arms).
  This is the form design codegen writes for a template hole that reads
  a loop item's field (G-3), so that text now compiles. Deeper paths
  (`{a.b.c}`), indexing and method calls are still a compile error that
  names the fix. The keyed-list recipes use the new form.
  [Text f-strings](docs/ui-layer.md#text-f-strings).

- **In-page anchors scroll on the terminal, the CPU backend and under
  `idealyst dev`, and design-live links take `anchor`**
  (`runtime-vocabulary`, `wire`, `backend-terminal`, `backend-cpu` minor;
  `dev-server`, `dev-client`, `design-live` patch; #3925). The terminal
  and CPU backends now answer `IntrospectionOps::absolute_frame` (where
  the last frame drew the node), `ScrollOps::node_scroll`,
  `set_node_scroll` and the scroll view handle (both clamp to the
  content, and a write reports through `on_scroll` as a wheel scroll
  does), and hold `after_next_layout_pass` work until the host's next
  `render_to_grid` / `render`, so `navigate("#team")` and anchored links
  scroll there and a navigator's scroll restore works. Under `idealyst
  dev`, work waiting for a layout pass asks the client for a layout
  report: the dev wire gains `Command::ReportLayout` and
  `AppToDev::LaidOut` (`PROTOCOL_VERSION` 38), carrying the window frames
  of every anchor and scroll view, and the recorder answers
  `absolute_frame` from them. A format-3 `link` with `route` and
  `anchor` writes `path#name` as its href and scrolls to the anchor when
  clicked. New `runtime_vocabulary::handlers::navigate_anchored(anchor,
  go)` runs a navigation made by other means (a route-id callback)
  carrying an anchor, and `anchor_href(url, anchor)` builds the href.
  Roku still reports no frames. *Migration:* restart `idealyst dev`
  clients. [In-page anchors](docs/primitives.md#in-page-anchors--viewanchor-and-fragment-links).

- **Back and Forward restore each history entry's scroll position**
  (`runtime-vocabulary`, `wire` minor; `backend-web`, `backend-ios-mobile`,
  `backend-macos`, `dev-server`, `dev-client` patch; #3923, part 2 of
  #3864). A navigator kept one offset per URL, so with two history entries
  for one page (list → detail → list → detail), going Back to the first
  list entry landed where the second was left. Each entry now keeps its
  own offset: a stack's pop, a swap's Back, the platform's Back and the
  browser's Back all restore it. The browser's Forward now restores too
  (a stack started the page at its top). A swap navigator without
  `back_history` keeps the same record for the browser's walks, capped at
  50 entries behind; Back in the app still doesn't walk its tabs.
  `UrlSyncService` gains a defaulted `history_walk` (new `HistoryWalk`),
  and on web URL sync reads the direction off its entry tags, so a page
  both behind and ahead lands on the right entry. A page that comes back
  shorter stops at the end of its content: `ScrollOps::set_node_scroll`
  is documented to clamp, and iOS and macOS now do (UIKit's
  `setContentOffset:` left blank space past the content), through the new
  `ScrollPort::clamp`. Web keeps `history.scrollRestoration = "manual"`
  (the reasons are in the docs). Under `idealyst dev` a scroll view's
  offset now crosses the wire, so navigator scroll works there and a
  scroll view's `on_scroll` runs: the dev wire gains
  `Command::SetNodeScroll` and `AppToDev::ScrollViewScrolled`
  (`PROTOCOL_VERSION` 37). *Migration:* restart `idealyst dev` clients.
  [Navigation](docs/primitives.md#navigation--swap--stack--the-outlet).

- **In-page anchors: `view(anchor)`, `#fragment` links and `navigate()`**
  (`runtime-vocabulary`, `runtime-macros-expand`, `wire` minor;
  `runtime-shared`, `backend-ssr`, `backend-web`, `backend-linux`,
  `backend-windows`, `dev-server`, `dev-client`, `host-mock`,
  `mcp-catalog`, `design-live` patch; #3864). `view(anchor = "team")`
  names a section, and a URL ending in `#team` scrolls the nearest
  vertical scroller around it until the section's top sits at the
  scroller's top. That works on the same screen and across screens, on
  first load and from a warm deep link, on every backend that reports
  frames. `link(route = …, anchor = "team")` carries the
  fragment (web `href` `/about#team`; a compile error on an `external`
  link), and the new `navigate(url)` takes `path`, `path#name` or
  `#name`. The offset has CSS's meaning and the two parts add up:
  `scroll_view(scroll_padding_top = px)` is the sticky-header band and
  `view(scroll_margin_top = px)` the section's own gap. Both are reactive.
  SSR and web write `id="team"`, `scroll-padding-top` and
  `scroll-margin-top`, so the browser's own jump before hydration agrees.
  The URL keeps the fragment: another screen's anchor pushes
  `/about#team`, while an anchor on the showing screen only scrolls and
  replaces the current entry. The scroll waits until the anchor's screen
  has mounted and laid out, and a later navigation without a fragment
  cancels it. `UrlSyncService` gains a defaulted `show_fragment`, and
  `ViewOps` / `ScrollOps` gain defaulted `set_anchor`,
  `set_scroll_margin_top` and `set_scroll_padding_top`. Web, Linux and
  Windows now answer `IntrospectionOps::absolute_frame` in every build,
  not only robot builds. The terminal, CPU and Roku backends report no
  frames, so an anchor there sets the URL but does not scroll. In
  `idealyst dev` the anchor's name and offsets reach the client, but the
  scroll does not run there. The dev wire gains `SetAnchor`,
  `SetScrollMarginTop` and `SetScrollPaddingTop` (`PROTOCOL_VERSION` 36),
  and the remote-component codec carries the new props (`CODEC_VERSION`
  32). *Migration:* rebuild remote bundles and restart `idealyst dev`
  clients. [In-page anchors](docs/primitives.md#in-page-anchors--viewanchor-and-fragment-links).

- **The MCP catalog lists every primitive prop, and `view(container =
  true)` is an inline prop** (`runtime-macros-expand` minor;
  `mcp-catalog`, `design-manifest`, `runtime-macros-declarative` patch;
  #3902). The catalog's primitive table, which `describe`/`list` and the
  design manifest read, gains the props it was missing: `view`'s
  `container`, `focusable`, `on_key_down`, `on_key_up`, `on_text`,
  `on_focus_change` and `on_mount`; `text`'s `on_link` and `runs` (set
  through `styled_text(runs)`); `image`'s `bytes` and `alt_reactive`;
  `text_input`'s `placeholder_reactive`, `placeholder_color` and
  `content_sensitivity`; `text_area`'s `placeholder_color`; the overlays'
  `layer`, `anchored_overlay`'s `collision_insets`; and `presence`'s
  accessibility bag. It drops the `ref` row from primitives whose tag
  takes no `bind` (toggle, slider, activity_indicator, link, flat_list,
  graphics, the overlays), lists `text_input`/`text_area`'s `ref` once,
  and corrects the types of `text_input`'s `placeholder` (a `String`) and
  `button`'s `disabled`. A test now fails when the catalog and a tag's
  inline props disagree. In `ui!` and `jsx!`, `view(container = true)`
  lowers to `.container()` and `false` to nothing. A non-literal is a
  compile error, because the mark is fixed at mount. The design manifest
  traces `ContentSensitivity`, `PortalLayer` and `EdgeInsets`. Styled
  runs, `bytes`, `alt_reactive`, `placeholder_reactive` and the new
  handlers that return a value or borrow their event are not design data.
  [Container queries](docs/styling.md#container-queries).

- **Images take responsive sources, loading hints, an intrinsic size and a
  live `alt`** (`runtime-shared`, `runtime-vocabulary`, `runtime-layout`,
  `runtime-macros-expand`, `idea-ui`, `wire`, `dev-server`, `dev-client`,
  `runtime-server-shell-native` minor; `backend-web`, `backend-ssr`,
  `backend-email`, `backend-macos`, `backend-ios-mobile`,
  `backend-android-mobile`, `backend-linux`, `backend-windows`,
  `host-win32`, `render-wgpu`, `host-winit`, `host-ios-gpu`,
  `host-android-gpu`, `host-mock`, `mcp-catalog`, `design-manifest`,
  `runtime-macros-declarative` patch; #3859). `image(srcset = …)` takes
  width or density candidates plus an HTML `sizes` (`ImageSrcSet`). Web
  and SSR emit `srcset`/`sizes` and let the browser pick. Every other
  backend shows the candidate the framework picks for the shown width ×
  display scale, picked again on resize or on a move to a screen of another
  density, with only a changed pick sent. Each backend now reports its
  display scale into the world's viewport ctx (`ViewportCtx::scale_signal`):
  `backingScaleFactor`, `displayScale`, `DisplayMetrics.density`, GTK
  `scale_factor`, the Windows DPI, and GPU surface pixels per logical
  pixel. `loading = ImageLoading::Lazy` and
  `fetch_priority = FetchPriority::High | Low` are the `<img>` attributes
  on web and in SSR, written before `src`, and no-ops natively.
  `intrinsic_size = (w, h)` reserves the image's space and aspect ratio
  before it decodes: as `width`/`height` attributes on web, SSR and email,
  and in the shared layout (`LayoutTree::set_image_size_hint`) on every
  native backend. A style size still wins. `alt` now takes a string,
  signal or closure. The `ImageOps` trait gains `create_image_hinted`,
  `update_image_hints` and `picks_image_candidates`, all defaulted. The
  remote codec moves to version 31. The dev wire moves to protocol 35: a
  new `UpdateImageHints` command, plus `CreateImage.hints` and the client's
  `display_scale` on `Hello` and `ViewportChanged`.
  [Primitives](docs/primitives.md#image--raster-image-content).

- **idea's theme as design data, and its tones under both tone groups**
  (`idea-theme` minor, `design-model` minor; #3885). idea's token set,
  light and dark theme and its two tone groups (`intent`: the seven
  intents; `palette`: the twelve hues, plus the intents) now exist as
  format-3 files in `crates/ui/idea-theme/design/`, written from the Rust
  themes by the new `idea_theme::design_data`; a design project extends
  them with `"extends": "idea"`. Resolved through `extends` and `derive`,
  every token equals what the Rust themes install, light and dark
  (`tests/theme_data.rs`). The derive formulas gain a fifth function,
  `over(top, bottom)`, a straight-alpha source-over composite (D-21),
  which reproduces idea's soft-fill hover and pressed steps byte for
  byte. idea also installs new token names, and no existing value
  changes (`tests/installed_tokens.rs` pins all 180 per theme): each
  intent's six colours under the palette group (`palette-primary-solid-bg`,
  listed in `CANONICAL_TONE_ALIAS_TOKENS`), and for every tone registered
  with `register_tone` its `intent-<key>-*` and `palette-<key>-*`
  tokens, so a declarative component's tone template reaches an app tone.
  [Styling](docs/styling.md#ideas-tone-groups-and-its-theme-as-design-data).

- **The live studio and `design_preview` draw format 3, with a mode
  switch, theme picker, props harness and event log** (`design-studio`,
  `design-preview`, `design-mcp`; unpublished; #3878). The live preview
  pushes a format-3 upload for a format-3 file: the file, the project
  components it places, its app, the token set, the themes and the
  manifest. design-preview's renderer draws it with design-live's
  interpreter (`design_preview::v3::Frame`). Each frame takes a mode,
  theme or props from the page in place, and reports each root `emit`.
  The studio's footer gains a mode switch (Light, Dark, Both side by
  side, System) when the theme has a light and a dark mode, and a theme
  picker when the design offers several themes. Its sidebar gains a props
  harness and an event log for an opened component. An event whose prop
  declares `updates` sets that prop in the harness, so placed controlled
  components respond to clicks. `design_preview` draws a format-3 file
  in headless Chromium (`theme` = light, dark or system; `state` = the
  component's props), and natively with `--project-host` through
  design-host's format-3 render op.
  [Live preview](crates/design/README.md#live-preview).

- **design_generate writes format 3 as Rust** (`design-codegen` minor,
  `design-mcp` minor; #3882). `design_codegen::v3` generates a
  definition as a `#[component(declarative)]` fn in the subset the
  lowering reads back, plus one `component_styles!` for its sheets, a
  `#[derive(PropControl)]` enum per choice prop that no sheet axis types,
  and a struct per list-of-records prop. It also generates the token set
  and themes as one `#[derive(Tokens)]` module, with a constructor per
  theme mode whose derived values are literals and an `install_<theme>()`.
  `design_mcp::format3::generate` collects what a file needs: the
  definition, the project components it places, the token module, and a
  slot stub written once. `design_generate` now takes format 3 only,
  after `design_check` passes; its format-2 `theme-only` precheck is gone.
  - Values with no spelling that lowers back the same are refused by
    name (local state, token props, `min`/`max`, a single record prop,
    literal images/colours/tokens in a body, `{tone}` sheet templates,
    restyles, multi-action handlers).
  - The definition modules round-trip (`lower(codegen(D)) == D`, tested
    on `crates/design/fixture/v3/`) but don't compile yet: the subset
    needs `#[component(declarative)]` to emit reactive Rust. The token
    module compiles.

- **design-host draws format 3** (`design-host` minor; #3910). The host's
  `render` op takes a format-3 upload as `source`, with the stock
  renderer's `route`, `mode`, `theme` and `props` controls, and draws it
  with design-live's interpreter in still mode over SSR, with the
  project's own components linked (`design_host::v3::render`). The result
  is the format-2 `Rendered` plus `showing` (the theme and mode drawn).
  A `render` with a format-2 `model` is unchanged.

- **`idealyst catalog gaps` and the declarative gap list** (`idealyst-cli`
  minor; #3886). `idealyst catalog gaps --crate <name>` lists a crate's
  components whose catalog verdict is "not declarative", grouped by
  reason kind, as Markdown. It reads the catalog `idealyst mcp` serves, so
  it matches `describe`'s `declarative_reasons`. `--doc FILE` rewrites the
  part of FILE between its `catalog gaps` markers. The new
  `docs/declarative-gaps.md` lists every idea-ui component that stays
  Rust, why, and the model extension that would move it, with idea-ui's
  verdicts generated below. [Declarative gap list](docs/declarative-gaps.md).

- **The format-3 interpreter draws definitions live and publishes them**
  (`design-live` minor, `design-host` minor, `design-model` patch;
  #3877). `design_live::v3` draws declarative components and screens with
  no generated Rust:
  - one builder per primitive the manifest allows;
  - instances with a memo per bound prop;
  - compiled expressions, including `select`;
  - `emit`, `navigate`, `open_url` and registered actions;
  - native components through their previews.

  `DefinitionView` updates a root prop in place, and patches a revision
  by node and by changed definition. `Interpreter::still` draws once.
  `design_host::site::export_site_v3` publishes a format-3 app through
  the same export loop as format 2, with each page's text and both mode
  palettes in the HTML and no script. Mounting measures about 1.7× the
  same screens as Rust. [Live design models](docs/design-live.md#format-3).

- **`#[component(declarative)]` and declarative verdicts in the catalog**
  (`runtime-macros`, `runtime-macros-expand` minor, new
  `runtime-macros-declarative`, `runtime-vocabulary` minor, `mcp-catalog`
  minor, `catalog-scan` minor, `mcp-server` minor; #3880). A component
  made of pure `let`s and one `ui!` call over data props lowers to a
  format-3 definition a design can hold as data. `#[component(declarative)]`
  makes that a requirement: each reason it can't (a closure child, an
  element handle, a `let` that runs code, a choice prop whose type isn't a
  `#[derive(PropControl)]` enum or `component_styles!` axis, …) is a
  compile error at its cause. A catalog build registers a verdict for
  every component, the definition of each opted-in one, and the keys of
  each `PropControl` enum, from the compiled macros and the source scan
  alike. The idealyst MCP's `list` rows carry `declarative`, `list` takes
  `declarative=true`/`false` for components, and `describe` adds
  `placement` and `declarative_reasons`. `#[prop(…)]` accepts `label`,
  `updates = prop` and `tone_group = "…"` for the definition.
  [Design primitives spec](docs/specs/3868-design-primitives.md#7-declarative-classification-as-a-catalog-feature).

- **Sheets as data for declarative components** (`runtime-macros-declarative`,
  `runtime-macros-expand`, `runtime-vocabulary`, `mcp-catalog`,
  `catalog-scan`, `design-manifest` minor; #3881). `component_styles!` and
  `stylesheet!` lower each slot to a format-3 sheet: base, breakpoints,
  containers, axes with their arms (and arm breakpoints), states,
  compounds and transitions, with token reads as token names
  (`t.color.text_muted()` → `color-text-muted`, a tone read
  `t.intent("brand").solid_bg()` → `intent-brand-solid-bg`). When every
  slot lowers, the styles type implements the new
  `runtime_vocabulary::declarative::DeclarativeSheets`, and
  `#[component(declarative)]` requires it of every styles type it binds,
  so binding a sheet whose rules are code (a computed value, an
  `extend(fn)` hook, an `override` line, a computed tone key) is a
  `sheet_not_data` compile error. A catalog build registers the sheets
  (`DeclarativeSheetEntry`), and a declarative component's definition is
  served with its own sheets attached and its token names prefixed by the
  vocabulary's `#[tokens(prefix)]`. A style binding sets an axis with
  `.set(value)` (the axis read from the value's type), `.raw("axis",
  "key")` or a per-axis setter, all lowering to the same JSON. Choice keys
  in the format-3 catalog and definitions are snake case (`Size::Md` →
  `md`, the key a sheet axis uses), through
  `design_manifest::{choice_key, pascal_case}`; a variant whose name
  doesn't round-trip (`Two_Words`) has no key and is refused. Format-2
  preview controls keep variant names.
  [Design primitives spec](docs/specs/3868-design-primitives.md#94-rust-to-json-the-full-mapping).

- **Tone groups in `#[derive(Tokens)]`** (`runtime-vocabulary`,
  `runtime-macros-expand` minor, `idea-theme` minor; #3874). A theme
  field `#[tokens(tones)] intent: ToneGroup<Intent>` holds one `Intent`
  per tone key, with the keys open (a theme can add a tone its default
  lacks). Each member installs `<prefix-><group>-<key>-<token>`
  (`intent-brand-solid-bg`), and a sheet reads one with
  `t.intent(tone).solid_bg()`, where `tone` is a `&str` or idea-theme's
  `ToneRef` (now a `ToneKey`). A key the default theme lacks falls back
  to the group's first tone until a theme defining it is installed; a
  debug build warns once when a key is in neither, so a misspelled key
  doesn't quietly paint the first tone. Tone names are interned once per
  name, so switching themes allocates none. `TokenField::read`/`slot`
  now take a `TokenBase` and `TokenNode` has a `tones` field: derive
  plumbing, written only by the derive.
  [Tone groups](docs/styling.md#tone-groups-tokenstones).

- **Viewport units** (`runtime-shared`, `css`, `runtime-vocabulary`, every
  backend; #3866). `Length::Vw`, `Vh`, `Vmin`, `Vmax`, `Dvh`, `Svh` and
  `Lvh` (constructors `Length::vw(…)` …) size against the window:
  `min_height: Length::vh(100.0)` is a full-screen hero. They work in
  every length property, in tokens and in breakpoint blocks. Web, SSR and
  email emit the CSS unit, so a server-rendered page is right before any
  script runs. Native and GPU backends get `Px`: the style layer resolves
  each unit against the world's viewport and re-applies when the window
  resizes or rotates (`StyleOps::resolves_viewport_units_itself` says
  which kind a backend is). On native, `dvh`, `svh` and `lvh` equal `vh`.
  The theme-only lint treats them as relative sizes, never magic numbers;
  the theme editor reads and writes them. There is no `calc()`: for "the
  screen minus a bar", use a `min_height: vh(100)` column with a
  `flex_grow: 1` body. Dev wire protocol 34.

- **A framework manifest for the design model** (`design-manifest` new;
  #3871). The new crate lists the design model's vocabulary the way the
  framework defines it. It covers every builtin primitive: whether it has
  a `ui!` tag, whether a model may place it, and each prop's kind, plus
  why it isn't data when it isn't. It also covers every `StyleRules`
  property with the shape of its value; the variants of every enum and
  the fields of every struct those shapes use; the style states,
  breakpoints and token kinds; and flags for framework features that may
  not exist yet (breakpoints inside a variant arm, viewport units,
  `display: none`). `generate()` reads it all from the framework,
  including the style types' serde form, so a variant the framework adds
  shows up and a flag flips with no edit. Without its default `generate`
  feature the crate is plain data types.
  [Design primitives spec](docs/specs/3868-design-primitives.md#31-where-the-vocabulary-comes-from).

- **Format 3 design definitions** (`design-model` minor; #3872). The new
  `design_model::v3` module holds a declarative component or screen as
  data: typed props with defaults, named sheets in the framework's own
  style vocabulary (base, breakpoints, container queries, axes with arms,
  states, compounds and transitions), and a body of primitives,
  components, slots, `if`, `match` and `for` nodes with stable ids.
  `v3::check()` validates a definition against the framework manifest and
  the project: every primitive, prop, style property and value shape
  comes from `design-manifest`, and tokens, tone groups, components,
  actions and routes come from a `Scope`. Expressions and actions are
  type-checked against the props. The forms that need declarative
  signals (state, derived values, operators) parse and are refused by
  name. `v3::ops` edits a definition all-or-nothing. Format 2 is
  unchanged.
  [Design primitives spec](docs/specs/3868-design-primitives.md#5-the-declarative-component-format).

- **Format 3 token sets and themes** (`design-model` minor; #3873).
  `design_model::v3::theme` reads a project's token set (`tokens.json`:
  groups of `color`, `length` and `number` tokens, named
  `<group>-<token>` at run time) and its themes. A theme sets shared
  values once and per-mode overrides (`light`, `dark`, or a mode only an
  explicit switch reaches). It can extend another theme and inherit its
  values, modes, tone groups and formulas. Tone groups name the tokens
  every tone must define (`intent-brand-solid-bg`), and `derive` computes
  colours with `mix`, `alpha`, `lighten` and `darken`, in sRGB bytes with
  round-half-up (`v3::derive`). `resolve()` checks a theme and gives each
  mode's values, formulas computed. It refuses a token with no value in a
  mode, a value of the wrong kind, an `extends` cycle and an unknown
  function. The resolved theme is what the definition check reads tokens
  and tone groups from. `apply_theme` and `apply_token_set` edit them
  all-or-nothing.
  [Design primitives spec](docs/specs/3868-design-primitives.md#4-tokens-themes-and-modes).

- **Format 3 sheets at run time** (`design-live` minor; #3875).
  `design_live::sheet` turns a format-3 model sheet into the runtime
  `StyleSheet` a `stylesheet!` slot builds: base, breakpoints, container
  blocks, variant axes with their defaults, breakpoints inside an arm
  (#3861), states, compounds, transitions, and a node's `restyle` over
  base and arms. Each model value converts through the shape the
  framework manifest traced for its property, so every `StyleRules`
  property converts, viewport units and `display: none` included. Tokens
  keep their names, so web writes `var(--name, fallback)` with the
  starting mode's value as the fallback. Each sheet's premint identity is
  a hash of its content, and a server render writes its rules and
  `@media` blocks into the page head.
  [Design primitives spec](docs/specs/3868-design-primitives.md#54-sheets).

- **Format 3 themes and modes at run time** (`design-live` minor;
  #3876). `design_live::theme` installs a resolved format-3 theme through
  core's own token calls, as a `#[derive(Tokens)]` theme's
  `follow_system` does: every mode becomes a `ThemePalette` of plain
  tokens (tone tokens and derived colours included), the starting mode
  is installed (the OS's when the theme's default is `system`), and every
  mode is declared, so a static render writes a `prefers-color-scheme`
  block and a published page follows the reader's OS with no script. The
  returned handle follows the OS scheme, selects a named mode, returns to
  `System`, and swaps themes. A switch writes only the tokens whose value
  changes, so mounted nodes re-tint in place and keep their state and
  scroll.
  [Design primitives spec](docs/specs/3868-design-primitives.md#42-the-model).

- **`display: none`** (`runtime-shared` minor, `runtime-layout` minor,
  `css` minor, `wire` minor, `dev-client` / `dev-server` patch,
  `backend-ios-core` / `backend-ios-mobile` / `backend-macos` /
  `backend-android-mobile` / `backend-linux` / `backend-windows` /
  `render-wgpu` / `backend-terminal` / `backend-cpu` minor; #3860).
  `DisplayKind::None` takes a node out of the page while it stays
  mounted: it and its subtree leave layout (siblings close the gap),
  take no input and leave the accessibility tree, on every backend. It
  works in any layer, so `breakpoint md { display: DisplayKind::Flex }`
  over a hidden base shows a bar only on wide screens, and SSR emits it
  in the `@media` rule so a static page is right at every width. A
  higher layer that sets only a flex-container property (`gap`,
  `align_items`) keeps a hidden node hidden on web and in premint CSS
  too: an overlay's or arm's inferred `display: flex` now rides its
  zero-specificity `:where()` companion (`css::layer_companion`), which
  every explicit `display` beats, as native's merge does. Native
  backends hide the view (UIKit/AppKit `hidden`, Android `INVISIBLE`,
  GTK unmapped) and never show one they didn't hide, so a portal behind
  another screen stays hidden; Windows, GPU, terminal and CPU skip the
  subtree in paint, hit testing and their accessibility trees. iOS now
  also relayouts when `display` or the grid placement changes. The dev
  wire carries it (`PROTOCOL_VERSION` 33).
  [Styling: hiding an element per width](docs/styling.md#hiding-an-element-per-width-display-none).

- **Breakpoints inside a variant arm** (`runtime-shared` minor,
  `runtime-macros-expand` minor, `premint-dump` minor; #3861). Every
  variant arm outranks every top-level `breakpoint` block, so an arm's
  rules could not change with width. An arm now nests its own:
  `text_right(t) { flex_direction: FlexDirection::RowReverse, breakpoint
  lg { … } }`, in `stylesheet!` and `component_styles!` slots, or
  `StyleSheet::variant_breakpoint(axis, value, Breakpoint::Lg, …)`. The
  nested block applies in the arm's own place: after the arm (its
  breakpoints mobile-first), before the next axis, below states,
  compounds and overrides. The existing layer order is unchanged. Web and
  SSR emit it as `@media` on the arm's class, premint right after the
  arm's rule; native resolves it on width change. The remote sheet shape
  carries it (`SheetPart::ArmBreakpoint`; an older bundle still decodes).
  [Styling: breakpoints inside a variant arm](docs/styling.md#breakpoints-inside-a-variant-arm).

- **`pressable` and `text_area` are `ui!` tags** (`runtime-macros-parse`
  minor, `runtime-macros-expand` minor, `mcp-catalog` minor, `lint` minor;
  #3857). `pressable(on_click = f, disabled = busy) { … }` writes a
  clickable box around any children (a menu row, an image tile, an icon
  button) inside `ui!`. `on_click` takes the same shapes as on `button`,
  and the props are `disabled`, `activation` (`PressActivation::Down`
  fires on the press), `a11y_state`, `preserves_focus`, `on_hover`,
  `on_focus`, `bind` and the common style, test-id and a11y props.
  `text_area(value = v, on_change = f, placeholder = "Notes", min_rows = 3,
  max_rows = 8, wrap = false)` is the multi-line field, with
  `text_input`'s shape. Before, `pressable(on_click = f) { … }` failed
  with "missing angle brackets in associated item path", and both needed
  the builder inside a `{ … }` splat; the builders still compile. A test
  ties the MCP catalog's primitive table to the tag table, so a catalogued
  primitive without a tag fails. `idealyst lint`'s `prefer-ui-macro` now
  reports hand calls to `pressable(…)` and `text_area(…)`, as it does for
  the other tagged constructors.
  [Primitives](docs/primitives.md#pressable--a-tappable-container).

- **`RunUnderline` and `UnderlineStyle` from `idealyst`**
  (`runtime-vocabulary` minor; #3865). `TextRunStyle::underline`'s types
  are re-exported next to `TextRunStyle`, at the root and in
  `styled_text::`, so an app can underline a link run without depending
  on `runtime-shared`.
  [Styled runs](docs/primitives.md#styled-runs--inline-styled-ranges-in-one-paragraph).

- **Heading levels** (`runtime-shared` minor, `runtime-vocabulary`
  minor, `runtime-macros-expand` / `runtime-macros-parse` minor,
  `backend-ssr` minor, `wire` minor, `host-wgpu-accesskit` minor,
  `idea-ui` minor, `idea-ui-layout` patch; #3862).
  `AccessibilityProps::heading_level` (1–6) places a heading in the page
  outline, set with `a11y_heading_level = 2` on any primitive (it makes
  the element a heading unless `a11y_role` names another role). Web and
  SSR write `aria-level` beside `role="heading"`, the GPU engine sets
  AccessKit's `level`, and the dev wire carries it; UIKit, Android and
  AppKit have only a heading flag, so there it stays a plain heading.
  idea-ui's `Typography` gives `h1`…`h6` their number and takes an
  `a11y_heading_level` override; `PageHeader`'s title is level 1. The
  remote codec moves to version 29 (bundles must be rebuilt).
  [Accessibility](docs/accessibility.md#heading-levels).

- **design-host renders an app's routes to a static site** (`design-host`
  minor). The host's new `export_site` request takes an app, its screen
  models and an absolute output folder. It writes one `index.html` per
  route path (`/pricing` → `pricing/index.html`), each a whole document
  titled with the route's label, with `lang="en"`, SSR's hydration
  anchors and no script. It answers with each page's file, bytes and
  time. Pages render into a sibling `<out>.tmp-<pid>` folder that
  replaces `out` only after every page is written, so a failed export
  leaves the previous output as it was and names the route and node that
  broke. `design_host::site::PageSource` is where a page's element comes
  from: today the still walker over format-2 screens. Site metadata,
  site files, redirects and layouts come later with the app's site block.
  [design-mcp](docs/proposals/design-mcp.md).

- **`object_position` places an image's fitted bitmap, on every backend**
  (`runtime-shared` minor, `runtime-vocabulary` minor, `css` minor,
  `wire` minor, `dev-server` minor, `dev-client` minor, `render-wgpu`
  minor, `backend-macos` minor, `backend-ios-mobile` minor,
  `backend-android-mobile` minor, `backend-linux` minor,
  `backend-windows` minor). `object_position: ObjectPosition::Top` (or
  `Bottom`, `Left`, `Right`, a corner, or `Center`, the default) moves the
  bitmap `object_fit` sized: under `Cover` it picks the edge kept (`Top`
  keeps a hero photo's top), under `Contain` where the gap goes. Web and
  SSR write CSS `object-position`; every other backend draws the shared
  `runtime_shared::object_fit_rect`, so all of them crop the same pixels. A
  centred image keeps each platform's own fit unchanged, and an image
  measures the same with or without a position. The vocabulary's
  `style_properties` lists it. [Fit and position](docs/image-src.md#fit-and-position).

- **Page metadata: share and indexing tags, and the document `lang`**
  (`runtime-shared` minor, `backend-ssr` minor, `backend-web` minor,
  `wire` minor, `dev-server` minor, `dev-client` minor). `PageMetadata`
  gains `og_type`, `og_url`, `twitter_card` (`TwitterCard::Summary` or
  `SummaryLargeImage`) and `noindex`. SSR writes `og:type`, `og:url`,
  `twitter:card` with `twitter:title`, `twitter:description` and
  `twitter:image` copied from the page's values, and
  `<meta name="robots" content="noindex">`; the web backend sets and
  clears the same tags as the app navigates, and runtime-server apps carry
  them over the dev wire (optional fields, so older peers still decode).
  `noindex` is on while any screen on show sets it.
  `backend_ssr::render_document_with(page, &DocumentOptions { lang, .. })`
  sets `<html lang>`; `render_document` is unchanged and writes `en`.
  Build `PageMetadata` with `..Default::default()`.
  [SSR head tags](docs/ssr.md#head-tags).

- **Accessibility: a `Navigation` landmark role and a `CURRENT` state,
  used by idea-ui's sidebar and pagination** (`runtime-shared` minor;
  `backend-ssr`, `backend-ios-mobile`, `backend-macos`,
  `backend-android-mobile`, `host-wgpu-accesskit`, `host-mock`,
  `idea-ui`, `idea-ui-layout` patch; #3782). `Role::Navigation` is the
  landmark holding an app's page links: web and SSR write
  `role="navigation"`, iOS makes the view a landmark container
  (`accessibilityContainerType = .landmark`), macOS a group with the
  `AXLandmarkNavigation` subrole, AccessKit `Role::Navigation`; Android
  has no landmarks and keeps it a container named by its pane title.
  `AccessibilityTraits::CURRENT` marks where the user is in a set of
  navigation items: web and SSR write `aria-current="page"`, AccessKit
  `AriaCurrent::Page`, and iOS, macOS and Android, which have no
  "current" attribute, report it as selected, as their own tab bars and
  sidebars do. idea-ui-layout's `AppFrame` sidebar is a `Navigation`
  landmark and an active `SidebarItem` is `CURRENT`, following a live
  `active`; idea-ui's `Pagination` marks its current page `CURRENT`.
  An SSR view now writes its accessibility attributes (it dropped them,
  so a labelled or landmark view was bare until hydration).
  `AccessibilityProps::dom_attributes` returns 17 entries (it was 16).
  `Navigation` does not cross the dev wire (no `WireRole` variant, like
  `Table`). [accessibility](docs/accessibility.md).

- **`DragRegion` takes the style a view takes** (`window` major,
  `runtime-vocabulary` minor). `DragRegion(style = ..)` accepts resolved
  rules, a `stylesheet!` entry or a bare sheet, or a `move ||` closure
  over signals and style tokens, and a closure re-applies when they
  change, a theme swap included. Before, `style` was a build-time
  `Option<StyleRules>`, so a stylesheet or token style needed a styled
  view inside the region. `style = Some(rules)` keeps compiling:
  `runtime-vocabulary` now implements `IntoStyleProp` for `Option<T>`,
  with `None` as the empty rules, so `view(style = Some(rules))` works
  too. The `window-bars` example styles its regions directly.

- **Custom window bars: close, window state, traffic-light placement,
  a tinted title bar** (`window` major, with the `DragRegion` change). `window::close()` closes the
  main window through the system's should-close path, with any frame
  (`performClose:` on macOS, `WM_CLOSE` on Windows, `close-request` on
  GTK). `is_maximized()`, `is_fullscreen()` and `is_active()` are
  `ReadSignal<bool>`s that follow the system, for a custom bar that swaps
  its maximise icon and dims while the window is inactive; where nothing
  can be followed they rest at not maximised, not full screen, active.
  `set_system_button_placement(Some(SystemButtonPlacement::centered_in(52.0)))`
  centres the macOS traffic lights in a hidden title bar taller than the
  system's, kept through resizes, full screen and appearance changes;
  `system_button_insets()` reports the moved buttons, and now reads zero
  in full screen, where the buttons are in the system's slide-down bar.
  `set_title_bar_color` / `use_title_bar_color` tint the standard title
  bar (macOS; Windows 11 `DWMWA_CAPTION_COLOR`), with light or dark title
  text to match; the `use_` form follows a style token or the colour
  scheme. A double-click in a `DragRegion` now does what a double-click
  on the title bar does: zoom or minimise by the macOS setting
  (`AppleActionOnDoubleClick`), maximise / restore on Windows,
  `gtk-titlebar-double-click` on GTK. New `Capability::{Close, State,
  SystemButtonPlacement, TitleBarColor}`. The example
  `crates/sdk/client/window/examples/window-bars` shows a coloured hidden
  title bar, a frameless bar with its own window buttons, and a tinted
  standard bar.

- **Images in the design preview, and image upload in the live studio**
  (`design-mcp` minor, `design-model` minor, `design-preview` and
  `design-studio` unpublished). The live preview and `design_preview`
  draw images from the project's `assets/` folder (`/assets/<name>` in an
  `Image`'s or the `image` primitive's `src`) and from any `https://`
  address. The `image` primitive no longer shows "Image unavailable" for
  those. The studio's sidebar gains an Images panel: drop image files on
  it or use Add image, and each stored image is listed with a thumbnail,
  its path and size, Copy path and a Copy reference for your agent chip.
  Uploads go to a token-guarded `POST /assets` on the 127.0.0.1 server
  (png, jpg, webp, gif, svg, avif or ico by content, at most 20 MiB,
  cleaned flat names, never overwriting). The new `design_asset` tool
  (`{"op":"list"}`) lists the project's images, with their sizes and the
  nodes that use them, so an agent can place what the person uploaded.
  [Live preview](crates/design/README.md#live-preview).

- **Stock kit 32.2.0; a design for an earlier minor opens silently**
  (`design-model` minor, `design-mcp` minor). The stock previewer is now
  labelled with the idea-ui release it is built from (32.2.0), and it
  installs as `preview/32.2.0/` beside design-mcp. A design pinned to an
  earlier minor or patch of the same major (`"kit":"32.0.0"`) opens
  without a retarget, since a minor release only adds to the kit. A later
  kit or another major still needs the matching previewer. design-mcp's
  packaged layout rules are back in step with idea-ui-layout's.
  [Designing screens](crates/design/README.md#stock-web-preview).

- **A live design preview in the browser** (`design-mcp` minor,
  `design-preview` and the new `design-studio`, both unpublished). The
  first design tool result that writes or shows a model starts the
  project's preview on 127.0.0.1 and ends with
  `Preview: http://127.0.0.1:4390/#<file>`. There's one server per
  project: other sessions and `design-mcp serve [--port N]` reuse it
  through `.idealyst/design-preview.url`. `--no-preview` or
  `DESIGN_MCP_PREVIEW=off` turns it off. The page is an idea-ui web app.
  It lists the project's designs, follows each file as it is written
  (pin it with Follow edits), and shows phone and desktop side by side
  (or Phone, Desktop, Fit, Custom). Each save is drawn in place, keeping
  state, scroll and route. A save that can't be drawn keeps the last
  good drawing under a banner. Apps are assembled from their routes,
  with a route picker. `design_edit` notes a file that changed on disk
  since the session last read it, and a JSON error from an app file
  names the file. [Live preview](crates/design/README.md#live-preview).

- **Phone GPU apps raise the field's keyboard and label its return key;
  the Android one keeps sensitive fields out of a screen share**
  (`render-wgpu` minor, `host-phone-policy` minor, `host-ios-gpu` minor,
  `host-android-gpu` minor, `backend-apple-core` minor,
  `backend-android-mobile` minor, `backend-ios` patch). On the iOS and
  Android GPU shells every field raised the default keyboard: a
  `text_input`'s `keyboard` and `return_key`, and a `text_area`'s
  `return_key`, now reach the system keyboard as on the native backends.
  The iOS shell answers UIKit's `UITextInputTraits` from the table the
  UIKit backend uses, now shared as `backend_apple_core::keyboard_traits`;
  the Android shell builds its `EditorInfo` from the Android backend's,
  now public as `backend_android::editor_info_policy`. A live kind changing
  while the keyboard is up restarts it. Edits from the on-screen keyboard
  reach `on_key_down` as `KeySource::SoftKeyboard`, so idea-ui's
  `Textarea` types a line break on the soft newline key there instead of
  submitting, and a hardware Enter still submits. On Android 15+ the GPU
  shell marks its view sensitive (`View.setContentSensitivity`) while a
  field that counts is on screen: a masked field, unless the field or the
  app's `content_sensitivity` says `not_sensitive`, or any field marked
  `Sensitive`. The Robot's `native_keyboard` reads the kind on a phone
  skin. A shell reads these from `Host::focused_soft_keyboard`,
  `Host::soft_key` and `Host::shows_sensitive_text`.
- **Robot tests read a GPU app as they read a native one** (`render-wgpu`
  minor, `backend-apple-core` minor, `backend-ios` patch, `host-ios-gpu`
  minor, `backend-web` minor, `host-web` patch). On the GPU engine the
  Robot's `visible` and `visible_frame` now follow what the renderer draws:
  an element at opacity 0 (or under one) is not visible, and an
  `overflow: hidden` box or a scroll view cuts the frame. `tap_native` and
  the other real-input actions refuse a point something else covers, naming
  it, instead of sending a press the cover takes. `scroll_into_view` reads
  each scroll view's offset and range, and `ScrollOps::set_node_scroll`
  moves a GPU scroll view (a navigator's scroll restore did nothing there).
  `set_orientation` turns an iPhone app on the iOS GPU shell through the
  window-scene request the UIKit backend makes, now shared as
  `backend_apple_core::scene_orientation`; a shell installs it with
  `Host::set_orientation_hook`, and elsewhere the verb stays unsupported. In
  a browser page the `dom` screenshot shows the GPU canvas: the canvas
  registers with the new `backend_web::canvas_capture`, which draws its
  frame again and reads it before the browser clears it.
- **`virtual_grid` and the virtualized Table work on the GPU backend**
  (`render-wgpu` minor, `runtime-vocabulary` minor). On the GPU host every
  `virtual_grid`, and so every idea-ui `Table(virtualized = …)`, drew
  `External "virtual_grid …" not registered on wgpu` instead of its cells.
  The engine now has a grid engine: a two-axis scroll view that mounts the
  cells near its viewport in the frame's layout step and holds `FrozenPanes`
  rows and columns at its edges, where they also take clicks. It rebinds
  `virtual_grid_recycled` cells and implements every `VirtualGridHandle`
  method (`scroll_to`, `scroll_to_cell`, `scroll_offset`,
  `keep_row_mounted`, `keep_col_mounted`, `scrollport`, `on_scrollport`). A
  built-in primitive the GPU backend lacks now reads `Primitive "…" is not
  implemented on the GPU backend yet`. The "SDK leaf must register a scene
  handler" text remains for a third-party payload with no handler, and
  `runtime_vocabulary::caps::is_missing_primitive` tells the two cases apart
  in a backend's `create_external`. Linux and Windows still have no grid
  engine.

- **A page header's phone row can tighten its inset and gap** (`idea-ui-layout`
  minor; #3668). `LayoutTheme` has a `header` group:
  `layout-header-phone-inset` (the phone gutter, 16, by default) pads the
  phone title row, and `layout-header-phone-gap` (8) spaces its seats and
  verbs, so an app whose row starts and ends with ghost glyph buttons can
  stand the glyphs on the body's edge
  (`t.header.phone_inset = 8.0.into()`). From 640 the row keeps the
  gutter and the theme's `sm` gap. A phone row with no verbs no longer
  draws a Spacer after the title, and the title's seat takes the rest of
  the row, so a `title_content` runs to its end instead of stopping a gap
  short. Today's look is the default. [Layouts](crates/mcp/catalog/guides/layouts.md#changing-the-gutter).

- **A list's first load can keep the table header and show one spinner**
  (`idea-ui-layout` minor, `design-model` minor, `design-live` minor;
  #3679). `ListStates(loading_mode = ListLoading::Spinner)` builds the
  rows during the load, so a table draws its header row with no body
  rows, and puts one large spinner just under it, near the top however
  tall the page (the rows sit in a box that does not grow, so a
  `scroll_y` table no longer pushes the spinner down). The default,
  `ListLoading::Placeholder`, is unchanged. Rule `loading-state` now
  prefers the spinner for a table and keeps placeholder rows for lists
  without a header; a design model may set `loading_mode` on a
  resource-bound `ListStates`.
  [ListStates](crates/ui/idea-ui-layout/src/list_states.rs).

- **One cancel token shared by `net` and the runtime** (new `cancel` 0.1,
  `net` minor, `server` minor, `runtime-vocabulary` minor, `runtime-shared`
  minor). `CancelHandle` / `CancelToken` / `Cancelled` / `cancel_token()`
  moved to the dependency-free `cancel` crate; `net` re-exports them, so
  `net::cancel_token()` is unchanged. New: `CancelToken::run_until_cancelled(fut)`
  (drops `fut` when the token fires) and `CancelHandle::token()`.
  `ResourceCancel` holds the same token: `cancel.token()`, `cancel.cancelled()`,
  and `From<&ResourceCancel>` / `From<ResourceCancel> for CancelToken`, so
  `RequestBuilder::cancel_on(&cancel)` and `server::with_cancel(&cancel, fut)`
  take it in one argument (both now accept `impl Into<CancelToken>`).
  [Migrating to request cancellation](docs/migrating-to-request-cancellation.md).

- **`mutation(…).concurrency(…)`: what a second trigger does**
  (`runtime-vocabulary` minor). `Concurrency::All` (the default, unchanged:
  every trigger runs, none is ever cut off), `Latest` (a newer trigger or
  unmount drops the run in flight, aborting its request), `IgnoreWhileBusy`
  (a trigger while a run is in flight is ignored, from any path), `Queue`
  (one run at a time, in order; at unmount the queued runs that haven't
  started are dropped). `.named(id)` makes the action pending robot work
  until its runs settle (`wait_settled(&["order-submit"])`).
  `try_trigger(input) -> bool` and `try_run(input) -> Option<Result<…>>`
  report an ignored or dropped run; `trigger` and `run` keep their
  signatures. `mutation_with_cancel(|input, cancel| …)` hands the handler
  the run's `ResourceCancel`. `async_reducer` takes the same
  `.concurrency` / `.named` / `try_*`. `run` now drives its run in the
  caller's future through the shared machinery; under `All` it behaves as
  before. [Reactivity in depth](crates/mcp/catalog/guides/reactivity-in-depth.md).

- **`spawn_scoped(fut)`: a loop or stream that stops with its screen**
  (`runtime-vocabulary` minor). Runs `fut` while the spawning scope lives
  and drops it when the scope ends (unmount, the handler's node going
  away, or the re-run of the effect that spawned it); the returned
  `ScopedTask::abort()` stops it early. The future is never polled after
  its scope ends, so it may write signals after an `.await`; the
  `signal-across-await` lint does not scan it. For raw `EventSource` /
  `WebSocket` read loops, long polls and polling loops; never for saves.
  [spawn_scoped](crates/runtime/vocabulary/src/scoped_spawn.rs).

- **Lint `load-in-effect`** (`lint` minor). Warns on `spawn_then` /
  `spawn_then_in` / `spawn_detached` called directly in an `effect!` /
  `effect(…)` / `Effect::new(…)` body that reads a signal: a re-run starts
  another request without stopping the one already out, and an older
  answer can land last. The fix is `resource(deps, |v, _| load(v))` with
  `.refetch()`. `docs/server-functions.md` no longer teaches that shape.
  [lint README](crates/tools/lint/README.md).

- **Images from bytes: `image(bytes = …)` and `ImageSource::Bytes`**
  (`runtime-shared` minor, `runtime-world` minor, `runtime-vocabulary`
  minor, `runtime-macros-expand` minor, `render-wgpu` minor, `backend-web`
  minor, `idea-ui` patch, `lint` patch; #3654). An image can show encoded
  bytes the app already holds (a live frame, a thumbnail from a database)
  with no URL: `image(bytes = frame)` in `ui!`, `image_bytes(…)` in code, or
  an `ImageSource` built from an `Rc<[u8]>`, a `Vec<u8>` or a signal of
  bytes, so idea-ui's `Image(src = frame)` and `Avatar` take bytes too.
  Each new value replaces the image in place and nothing is cached by key.
  The wgpu renderer writes a same-size frame into the texture it already
  has; the web DOM backend shows a Blob URL and revokes the previous one;
  every other backend receives a `data:` URI through the new
  `ImageOps::create_image_bytes` / `update_image_bytes` defaults. A remote
  component can't pass bytes to the host yet.
  [Image sources](docs/image-src.md#bytes).

- **`Debounce`: a debounced action the robot's settle waits for**
  (`runtime-vocabulary` minor, `runtime-core`; #3626).
  `Debounce::new(ms, action)` runs the action once its `trigger()`s stop
  for `ms`, and holds a robot busy guard from each trigger until the
  action has run or is cancelled. `wait_settled_all()` and every action's
  own wait therefore wait for a debounced save, so "nothing was saved" is
  a settle plus one read instead of a fixed window. `.named(id)` lets a
  test wait for it by name; `.background()` leaves it out of everything.
  Plain timers still never count. [Robot](docs/robot.md#waiting-until-the-app-has-settled).

- **A deep link that stops short by design comes back once the app has
  settled** (`robot-test` minor, `mcp-server` minor, `runtime-vocabulary`
  minor; #3625). `App::try_open_link` and the MCP `open_link` wait for the
  app to settle between resumes, and return as soon as the app has settled
  and a resume moves the link no further. A retired URL that lands on an
  area's root used to take the whole timeout (20 s a call in CrewForge).
  A `#[component(lazy)]` chunk that is still loading now counts as pending
  work for the robot's settle, held by the component it sits in, so
  actions wait for the screen it carries. An app without `wait_settled`
  is resumed until the timeout, as before.
  [Robot](docs/robot.md#robot-test-idea_test).

- **A closure literal reaches a component's handler prop under `ui!`**
  (`runtime-macros-expand` minor, `runtime-vocabulary` minor; #3511).
  `Tabs(on_change = move |key| active.set(key.to_uppercase()))` and
  `Button(on_click = move || …)` compile without `Rc::new` or a written
  parameter type: a closure literal written for a prop whose field is
  `Rc<dyn Fn(A…) -> R>` (up to three arguments) becomes `handle(…)` of
  it with the signature inferred, so it may create state its component
  owns, and `Option<…>` of one `Some(…)`. Every other
  field keeps the `.into()` it had. A handler taking a reference
  (`Fn(&KeyEvent)`) still needs `Rc::new`.

- **Style a Table's current cell on the cell itself** (`idea-ui` minor;
  #3643). `body_cell` has a `cursor` axis (`TableCursor::Off`,
  `Selected`, `Editing`) on every cell that can be current, so a restyle
  can give the selected cell a fill behind its value or an inset ring
  that composes with the row's hover, tone and frozen column.
  `TableCells::ring(false)` turns off the table's own ring and the fill
  behind an open editor. A fill goes in compounds with `TableRowHovered`,
  which sorts after `cursor`. The ring stays the default look.

- **Robot waits for the Nth held request and for a signal to move**
  (`robot-test` minor; #3629). `app.net().wait_held_count(rule, n)`
  waits until a rule holds `n` requests and returns them, oldest first;
  `wait_held_after(rule, &seen)` waits for one sent after a request
  already seen. `app.signal(name).wait_ne(&before)` waits until a watched
  signal is no longer `before` and returns the new value. All are traced
  and bounded by the app's timeout. [Robot](docs/robot.md#the-network-net).

- **Robot selectors for the copy a person sees** (`robot-test` minor,
  `mcp-server` minor; #3627). `Selector::visible()` / `Locator::visible()`
  keep only the elements a person can see, and `.last()` takes the last
  match (the most recently mounted copy), composable with `with_label`,
  `with_text`, `within` and `nth`: `app.label("Save").visible().last().click()`
  is the Save on the top screen of a stack, not a copy under it. robot-test
  applies both to the query's answer, so they work with every app; a
  container that has them is found first and searched by id. The MCP
  `find_element` takes `visible: true` and `mode: "last"`.
  [Robot](docs/robot.md#robot-test-idea_test).

- **`App::first_of` waits for whichever of several selectors shows**
  (`robot-test` minor; #3630). `app.first_of(&[Selector::label("Continue"),
  Selector::label("Submit")])` returns the index of the first selector
  that matches a visible element (the earlier one when both show),
  traced and bounded by the app's timeout. A flow that ends one of two
  ways no longer waits out a fixed window for one of them.
  [Robot](docs/robot.md#robot-test-idea_test).

- **`App::wait_until` for a suite's own waits** (`robot-test` minor;
  #3628). `app.wait_until("the stored rule", |app| …)` runs the closure
  until it returns `Ok(value)`, every 50 ms up to the app's timeout, and
  returns the value or panics with the description and the last `Err`.
  `IDEALYST_ROBOT_TRACE` writes its polls and calls under the
  description, where a hand-written `sleep` loop counted as `host_ms`.
  [Robot](docs/robot.md#robot-test-idea_test).

- **Dev listener settings** (`idealyst-cli` minor, `server` minor,
  `dev-http` minor; #3594, #3598). `dev.toml` takes `port`, `ssr_port`,
  `static_port` and `host`. The flags `--port`, `--ssr-port`,
  `--static-port`, `--host`, `--control-port` and `--events-port`
  override them for one run. The CLI passes `HOST` and `PORT` to a
  full-stack server, and the new `server::bind_host()` reads `HOST`
  (default `127.0.0.1` on the host, `0.0.0.0` in a container).
  dev-http: `serve_bound_events`. [Hot reload](docs/hot-reload.md),
  [server functions](docs/server-functions.md).

- **Design models** (design-model, design-codegen, design-host,
  design-live, design-mcp majors; #2785). Resource collections bind to
  `ListStates` with preview data, loading and retry. `#[server]`
  functions are discovered as `vocabulary(kind: "server_fn")` and used as
  resource fetches and scoped mutation handlers. `design_guide` serves
  the design skills, recipe sources and layout rules, with search.
  `design_new` starts from an existing model or one of nine checked
  recipe twins (`from`). A stock wasm previewer renders an uploaded
  design JSON at phone or desktop width. Models gain `kit`, `theme`,
  `resources`, `project_components`, `sidebar_title` and
  `Action::Call`, so design-model 4 is a major and its dependents
  follow. [Design README](crates/design/README.md).

- **`idealyst test --optimized`** (`idealyst-cli` minor, `build-web` minor; #3381).
  Builds the web wasm and a full-stack server with dependencies at `opt-level = 3`
  and the project's own crates at 1 (`--optimized=2`, `=3`; `optimized = true` or a
  level in `[package.metadata.idealyst.test]`), keeping debug assertions and overflow
  checks, so each test spends less CPU and more `--workers` pay off on one machine.
  The session runs `idealyst dev --optimized=LEVEL` (new). The server builds in
  `idealyst-dev-server-opt<LEVEL>`; the wasm's optimized build is a slot of its own
  (`<app>.dev.optimized`) that lean builds of the same app no longer retire, so both
  stay warm and a CI box can cache it. build-web: `DevOpt::App(level)`.
  [Robot guide](docs/robot.md#optimized-test-builds).

- **Robot resizes a GPU app's window** (`render-wgpu` minor, `host-winit` minor; #3509).
  `set_viewport {width, height}` (robot-test `set_viewport`, the MCP `viewport` tool)
  now sizes the window of an app on the GPU engine's windowed host (`idealyst dev
  --gpu`, macOS and the other winit desktops) in logical px, and the app reflows
  through its ordinary resize. A fixed device screen, a full-screen or a maximized
  window refuses. New: `Host::set_window_resize_hook`, `render_wgpu::WindowResizeHook`;
  a shell without the hook (the headless screenshotter) answers unsupported as before.
  [Robot guide](docs/robot.md).

- **design-mcp, design-model, design-codegen, design-host, design-live,
  runtime-macros-expand, runtime-vocabulary** (#2785). The opt-in
  [primitives palette](crates/design/README.md#themed-primitives) accepts
  named project sheets over registered token vocabularies. Native preview
  builds register sheet factories through `PreviewSheet`. The theme check
  includes the sheet files referenced by a model.

- **idea-ui** — `VirtualRows::row_opacity` and `row_opacity_transition`
  fade existing body cells or narrow cards without wrapping their content.
  Reused cells track their current row (#3298).

- **design-mcp, design-model, design-codegen, design-host, design-live** (#2785).
  App files link screen models through an AppFrame with swap or stack navigation.
  Preview a route by path or id, and use `navigate` in a screen handler to
  open a destination or go back. See [design apps](crates/design/README.md#apps).

- **charts, charts-core** — Cap bars with `BarStyle::max_width`, separate
  segments with `gap`, and thin category labels with `Axis::label_every`.
  Cartesian legends wrap measured names in theme text color beside swatches.
  Exhaustive `BarStyle` and `Axis` literals need the new fields or
  `..Default::default()` (#3343).

- **backend-ios-mobile** — The keyed-focus simulator test checks that a
  moved editor keeps first responder and the keyboard stays visible (#3358).

- **Run Robot tests on a headless GPU host** (`idealyst-cli`, `host-winit`,
  `render-wgpu` minor, #3289). [`idealyst test --gpu --workers N`](docs/robot.md#headless-gpu-tests)
  runs web matrix sizes on Linux and macOS with a direct bridge per app.
  Only screenshots need a graphics adapter.

- **Wait on a component by its test id** (#3299). In `idea-ui` 31.1,
  `idea-ui-layout` 10.1 and `idea-ui-nav` 28.1, loading and finite motion
  hold the surface id. Parts such as `editor_panel` can be waited on
  separately. Table and TableCards accept reactive `loading`, including
  virtual rows. Existing `ui!` calls keep their defaults. Exhaustive Rust
  props literals need the new fields or `..Default::default()`.
  `runtime-core` 15.1 and `runtime-vocabulary` 16.1 expose the guard and
  tagging helpers through the author API. See [robot waits](docs/robot.md#waiting-on-a-component).

- **Run web device sizes concurrently** (`idealyst-cli` minor, #3286).
  [`idealyst test --workers N`](docs/robot.md) shares one build and N workers
  across the matrix and reports each size separately.

- **Wait for named work, or for the whole app, to settle** (`runtime-vocabulary` minor,
  `runtime-shared` minor, `net` minor, `test-net` minor, `robot-test` minor; #3291). App code
  holds `robot::busy("sheet-period-load")` across work (an empty guard in a build without the
  robot), `.background()` for work only a named wait waits on. New bridge verb
  `wait_settled {ids?, timeout_ms?}`; actions take `settle: [ids]` and `wait: false`.
  robot-test: `App::wait_settled(&[ids])`, `App::wait_settled_all()`,
  `Locator::after_settled(&[ids])`, `Locator::no_settle()`. `net::RequestBuilder::background()`
  leaves a request out of the count. `runtime_shared::animation::settling_count()` counts the
  `AnimatedValue`s running an animation that finishes, and `Animator::endless()` (default
  `false`; `LoopAnimator` with `Repeat::Forever` and a sequence running one answer `true`) tells
  them apart. `test_net::{track_in_flight, begin, in_flight, started, InFlight}` count requests on the
  network. `runtime_shared::robot::bridge::install_async_verb_router` lets a host answer a
  built-in verb later; `runtime_vocabulary::robot::bridge::{invoke_command_with_reply,
  answers_later, route_settling, SETTLING_VERBS}` are what the hosts install.

- **`IDEALYST_ROBOT_TRACE`: where a robot test's time goes** (`robot-test` minor, `idealyst-cli`
  minor; #3287). With the variable set to a directory, robot-test writes each test's bridge
  calls (verb, target, round trip, `ok`/`busy`/`error`), its poll sleeps between a waiting
  action's attempts (after `not_yet` or `busy`) and its long-press holds to
  `<dir>/<test>.jsonl`, tagging the calls a wait retried, and ends the file with a summary:
  total, calls, retries, and the time in round trips, polls, holds and the test's own work.
  `idealyst test` traces each run into `<dir>/<run label>` and prints the per-test summaries,
  slowest first. New public module `robot_test::trace` (`TRACE_ENV`, `file_name`,
  `read_summaries`, `format_summaries`, `TraceSummary`). See `docs/robot.md`.

- **SDK recipes compile only with their crate's `catalog` feature** (`clipboard`, `audio`,
  `audio-engine`, `location`, `permissions`, `notifications`, `synth`, `share` patch; #3346).
  `recipe!` bodies compile whenever `runtime-core`'s `catalog` is on anywhere in the graph, but
  the recipes that spawn async work need `runtime-core/async-driver`, which only the SDK's own
  `catalog` turns on: `cargo check -p docs-app` failed on `runtime_core::driver` in clipboard's
  recipe. Each `mod recipes` is now under its crate's `catalog`, as accessibility-service's and
  device-admin's already were; `mcp-catalog`'s `tests/sdk_recipes_gate.rs` holds every SDK to it.

- **Design models set a `Flow`'s steps and a `RadioGroup`'s, `Select`'s and `SegmentedControl`'s
  options** (`idea-ui`, `idea-ui-layout` minor; #3345). `FlowStep`, `RadioOption`, `SelectOption`
  and `SegmentOption` gain a preview control (`#[prop_control]`), so `Flow.steps` and each
  `options` prop reach the catalog and a design model's vocabulary as a list of records, and the
  generated code spells their builder chains. Before, the check answered "Flow has no prop steps"
  and design-model users hand-wrote those screens. A test id, a segment's adornments and the
  like stay the app's to set in code.

- **Live designs on web: preview builders in the generated table** (`runtime-vocabulary`,
  `runtime-macros-expand`, `build-web` minor; #3193). A wasm bundle drops `inventory`, so with
  `design-live` on each component's preview builder is also a path-named export
  (`__idealyst_table_preview__…`, `__preview_fn_entry!`), and `idealyst build/dev --web` lists
  them in the app's table (`previews: [...]`, table format 3), which `__remote_table!` installs
  into `runtime_vocabulary::previews` (`install_table`) with or without `remote`. Measured on the
  settings fixture (release main wasm): generated code 1.80 MB, drawn live 4.92 MB, drawn live
  with all of `previews` 6.26 MB. Test: `crates/design/live/web` (wasm-bindgen-test, headless
  Chrome) draws the fixture and opens its dialog on a press.

- **A slim `design-live` feature: build components from values without the catalog**
  (`runtime-core`, `runtime-vocabulary`, `runtime-macros`, `runtime-macros-expand` minor; #3193,
  decision 5 of `docs/proposals/plugins.md`). The builder half of `previews`: props structs'
  `PreviewProps`, each component's preview fn and its `PreviewFn` registration, and
  `#[prop_control]` impls, with no catalog, docs or controls JSON. `previews` implies it;
  the `design-live` crate turns on only this. `runtime_vocabulary::previews` builds under it, and
  `controls_json` stays `previews`-only.

- **`idealyst design vocabulary`** (`idealyst-cli` minor, `design-mcp` minor; #3193). Writes a
  project's design vocabulary as JSON (`--project <dir>`, `--out <file>`): its preview host is
  built as design-mcp builds it and asked for every component the project links. A live design
  palette (`design_live::Palette`) and anything that checks models for that app read it.
  design-mcp gains a library target (`design_mcp::vocabulary`, `host`, `project`).

- **`design-live`: a design model drawn live in an app** (new crate `design-live`;
  `runtime-vocabulary` minor; #3193, phase 4 of `docs/proposals/plugins.md`). `DesignView(model,
  palette, state)` draws a design model with the components the app links, on any backend: real
  state signals, the closed actions `set`/`toggle`/`toast` on press, a `bind` on a controlled
  component written back through its `on_change`, each component node tagged with its model id as
  its `test_id`, and a new revision rebuilding only the nodes whose own content changed (state
  kept). `Palette::new(ComponentSet, Vocabulary)` is what a model may use; a revision is checked
  against it and limited (2000 nodes, depth 64) before anything builds, and shows its errors in
  place otherwise. In `runtime-vocabulary`'s previews: `State::writer`, and a one-argument
  handler built from bound state (`PropControl::from_bound`) writes into it. Tests: host-mock
  (`tests/live.rs`) and render-wgpu headless (`tests/gpu.rs`). See `docs/design-live.md`.

- **`robot::with_test_id(element, id)`: a test id for an element built elsewhere**
  (`runtime-vocabulary` minor; #3193). A component's built element can't take `.test_id(…)`
  after the fact; wrapped, the first node registered inside it takes `id` (over an id of its
  own). It adds no node or layout, and an id with nothing to land on is dropped rather than
  handed to a sibling. Without the `robot` feature it returns the element unchanged. See
  `docs/robot.md`.

- **Design models: a `toast` action** (`design-model`, `design-codegen`, `design-mcp` minor;
  #3193). A handler's closed actions gain `{"toast": "Saved"}`, which the generated code runs
  as idea-ui's `push_toast("Saved", tone::Neutral)`; the check refuses a toast without a
  message. The fixture's settings screen uses it for its Export action. `navigate` stays out
  until models have routes.

- **Plugins on web: name the components plugins may build, and the rest drops out of the wasm**
  (`build-web`, `build-ios`, `idealyst-cli`, `runtime-vocabulary`, `runtime-macros-expand`
  minor; #3300). A web app that loads plugins compiled every component it linked into its wasm,
  because each one's registration was an export and the component table named all of them
  (idea-ui alone is about 1.4 MB). An app now lists what its plugins may build:
  `[package.metadata.idealyst.app.web] plugin_components = ["idea_ui::components::card", …]`,
  the same entries `ComponentSet::crates` / `ComponentSet::paths` take. The table then names
  only those, and the build links the app through its own linker shim
  (`build_web::link_shim`: the `idealyst` binary under the name `rust-lld`, which takes the
  registrations' `--export`s out of the app's link), so whatever the table leaves out is dead
  code at the link. Measured on the #3190 test app (`idealyst build --web --release`, a plugin
  building a Card, Tag and Button): main wasm 5.84 MB → 3.26 MB (brotli 1.21 MB →
  0.83 MB); the same app without `remote` is 1.15 MB. Without the list nothing
  changes. A plugin asking for a component outside the list gets what it gets for one the app
  doesn't have: its tree shows why in its place. The registration exports are now named
  `__idealyst_table_<kind>__<hash>__<module_path>::<Name>` (the format is new in this release),
  and the generated table names them as strings; a table file in the earlier format is ignored
  and rewritten. An app with the list builds in a web target directory of its own (cargo puts
  the linker in every unit's fingerprint), and a `CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER` of
  the app's own is refused with the list on. See `docs/remote-components.md` ("Plugins in a web app").

- **Plugins on web: a web app loads signed bundles at runtime and mounts them through points**
  (`runtime-vocabulary`, `runtime-world`, `runtime-macros`, `runtime-core`, `remote-host`,
  `remote-bundle`, `idealyst`, `idealyst-macros`, `idea-theme`, `build-web`, `dev-events`
  minor; #3190, phase 3 of `docs/proposals/plugins.md`). remote-host and wasmi compile into the
  app's wasm, so `install_empty`, `set_sandboxed`, `implementations` and `mount::<Point>` work in
  a web build as they do natively: the same signed `.wasm`, the same trust and `requires` checks,
  the same sandbox and limits (wasmi's fuel, `StoreLimits` and quotas run in the app's wasm). The
  app fetches the bytes with its own HTTP client; `remote_host::fetch` stays native-only. On
  wasm32 every app component, keyed value and `#[derive(Remote)]` context registers as an
  exported function (`__idealyst_table_<kind>__…`), and `idealyst build/dev --web` writes the
  table naming them from the module it just linked: `idealyst::entry!` includes it
  (`IDEALYST_REMOTE_TABLE`) and installs it from `main`; when the table changed, only the bin
  relinks; a table naming a registration since deleted is dropped and the link retried. An app
  without `remote` on exports nothing and gets no table. A host booting without `entry!` installs
  one with `runtime_vocabulary::remote::table::install`; until it does, a bundle asking for an app
  component shows why in that place. `remote::table::{app_components, keyed, contexts,
  remote_mounts}` read the app's registrations on every target (natively still the `linkme`
  slices). `#[component(remote)]` on web is unchanged: its body compiles in. Also:
  `remote_bundle::SigningKey::generate` is native-only (getrandom would need wasm-bindgen on
  web); `dev_events::process::CargoSummary` gains `error_texts`. Tests:
  `crates/streaming/spike/web` mounts one signed plugin on web (headless Chrome) and on the GPU
  backend host-winit drives (headless), and both must produce the tree in `tests/panel.tree`;
  it also reruns the fuel and memory limits in the browser. Costs measured in
  `docs/remote-components-internals.md`.

- **Lint rule `prefer-list-states`** (`lint` minor; #3282). Warns when one `ui!` / `jsx!` body
  draws a list's states by hand (two `StateMessage`s, or one beside a `Spinner`) without
  `ListStates`: the shape every #2785 challenge run wrote.

- **`ListStates` takes the screen's own words, live** (`idea-ui-layout` major, see Behaviour changes;
  #3282). In the
  #2785 challenge runs every agent read `ListStates` and then drew the loading, empty, error and
  no-results states by hand, because the screen's words didn't fit. New props: `retry_label`
  (the failed state's button, default the new `LayoutLabels::retry`; it was a literal "Retry")
  and `no_match_action` (one `Action` in the no-results state that clears the narrowing, "Clear
  search"). `no_match` and `failed_title` are `Reactive<String>`, and `Blank::new` takes
  `impl Into<Reactive<String>>`, so a line can follow a signal ("No members match “zed”.");
  `StateMessage`'s `title` is `Reactive<String>` too. Call sites in `ui!` are unchanged; code
  that read those fields as `String` calls `.get()`. A `ListPhase::Failed` with an empty reason
  draws the title alone, and `ListPhase::of(loading, error)` maps a `resource` onto a phase
  (`rx!(ListPhase::of(r.loading(), r.error()))`). Rule `empty-state` now allows that one
  clearing action.

- **The design MCP teaches `ListStates`** (`mcp-design-server` minor; #3282). The `states` skill
  and the `collection_states` recipe drew a list's states by hand (a `match` on
  `network_state()`, an `Alert`, a recipe-local `EmptyState`); both now use `ListStates`, and
  `search_design` for "empty state", "loading", "no results", "error retry" or "list" lands on
  them. The recipe checker compiles against idea-ui-layout.

- **Plugin points: bundles the app has never seen implement components it declares**
  (`runtime-macros`, `runtime-core`, `runtime-vocabulary`, `build-remote` minor; `remote-host`
  and `remote-bundle` major, see Behaviour changes; #3191, phase 2 of `docs/proposals/plugins.md`). `#[plugin_point]` on a
  body-less signature in a crate the app and its plugins share,
  `pub fn PreviewTab(session: Head, title: ReadSignal<String>);`, makes the unit type
  `PreviewTab` (a `PluginPoint`; `PreviewTab::def()`) and `PreviewTabProps`. In a plugin,
  `#[implements(PreviewTab, name = "pr")]` on a function with the point's parameters (same
  names, same order; a mismatch fails to compile) implements it under a name of its own, any
  number of times. The app offers points per bundle (`Sandbox::points([..])`,
  `Options::points`), lists a loaded bundle's implementations (`RemoteApp::implementations`:
  point, name, parameters) and mounts one:
  `plugins.mount::<PreviewTab>("acme", "pr", props).fallback(|why| …)`. The element follows its
  bundle (reloaded, it remounts with the app's signals intact; installed later, it mounts then),
  and falls back with an `Unavailable` (no bundle, point not offered, no such implementation,
  built against other parameters, stopped). A release bundle lists the points it implements
  (`Requires::points`, a new site record), and one implementing a point the app doesn't offer,
  or offers with other parameters, is refused at load (`Provides::points`,
  `remote_host::remote::provides_with(&host_fns, &points)`). A bundle implementing one point
  twice under one name is refused (`LoadError::DuplicateImplementations`). See
  [remote components](docs/remote-components.md#plugin-points).

- **Sandboxed remote bundles: plugins from anyone, with limits** (`remote-host` minor,
  `runtime-vocabulary` minor; #3192, phase 1 of `docs/proposals/plugins.md`).
  `RemoteApp::set_sandboxed(name, &wasm, Sandbox)` loads a bundle the app didn't build under a
  policy of its own: its host functions and `Trust` (each plugin pins its author's key), the
  app components it may build (`ComponentSet::crates([..])` / `paths([..])`), the contexts its
  `inject` may read, and whether its links open (`.open_url(|url| …)`), which hosts its images
  load from (`.image_hosts([..])`) and whether it may draw overlays (`.overlays(true)`); all
  closed by default. The link, image and overlay rules hold for everything inside the plugin's
  tree, the app components it builds included, so an allowed idea-ui `Modal` stays hidden
  without `.overlays(true)`; a denial degrades (a denied image loads as a failed one, a
  denied link opens nothing) instead of stopping the plugin. `Limits` bound fuel per call
  into the bundle (wasmi fuel on an engine of its own; the app's own bundles keep an
  unmetered one), linear memory, recursion depth, the signals, effects, context provisions and
  callbacks it holds in the app, nodes per tree, reply size and async calls in flight. Over a limit the bundle
  is stopped as a panicked one is, with a `StopReason` (`OutOfFuel`, `Memory`, `Stack`,
  `Quota(..)`, `Fault(..)`, `Panic(..)`), its async host calls are cancelled, and
  `RemoteApp::on_stopped(|bundle, reason| …)` is told, for any bundle that stops. A sandboxed
  bundle never serves the app's own `#[component(remote)]`s, so a plugin exporting one of
  their names can't take it over. A release bundle naming an app component outside its
  sandbox is refused at load (`LoadError::Denied`). A plugin's components are mounted through
  plugin points (above). New in `runtime-vocabulary`: `sandbox::PrimPolicy` (the
  primitive policy the `image`, `link`, text-link and portal handlers check),
  `remote::sandbox::{ComponentSet, TreeSandbox}`, `Link::sandbox` / `Link::quota` (defaulted),
  and `DecodeError::Denied` / `DecodeError::TooLarge` (new variants of an exhaustive enum: a
  `match` on `DecodeError` outside the framework needs an arm for them). A stopped bundle's
  components now read "the remote component's bundle was stopped: …" instead of "…
  panicked: …", and a trusted bundle that overflows wasmi's stack reports
  `StopReason::Stack`. See [remote components](docs/remote-components.md#bundles-from-someone-else-sandboxes).

- **Markdown code blocks take actions, such as a copy button on hover** (`markdown` minor;
  #3182). `Markdown(code_block = Some(Rc::new(|info: CodeBlockInfo, block: Element| …)))`
  renders each code block yourself: the override gets the block's code and fence language
  (`info.code`, `info.lang`) and the block markdown draws, and returns what goes in its place,
  such as that block in a `view` with an `on_hover` and a copy button over its corner. It runs
  while the document builds, so its element keeps its own state. Every code block gets it, one
  in a list or quote too, and the document stays one (reference links resolve across it, a
  selection runs across the blocks). The builder form is `markdown(src).code_block(render)`.
  Apps that split the source around code blocks to add a button can drop that.

- **`WebView` on the macOS AppKit backend, on Android, and over the iOS and Android GPU shells**
  (`webview` minor, `render-api` major, `host-ios-gpu` minor, `host-android-gpu` minor; #3127).
  These showed the "not supported" placeholder. The AppKit backend lays out the same `WKWebView`
  iOS uses. Android gets `android.webkit.WebView` with a Kotlin client and message bridge
  (`runtime/kotlin`, staged by `idealyst build android`), laid out by the native backend. The
  GPU shells place the OS web view over their surface through `render_api::native_view`, as the
  macOS GPU host does: cut to its scrollers, with what the engine painted over the page cut out
  of it and taking its own touches. Every one has the same callbacks and ops (`on_load`,
  `on_error`, `on_message`, `post_message`, `reload`) and sends the app's per-origin headers with
  a URL load. `render_api::native_view::NativeParent` gains `UiKit` and `Android` and is
  `#[non_exhaustive]`: a factory matches the parents of the platforms it supports. On Android a
  URL page's `window.postMessage` is heard from the moment the page starts, so one posted by an
  inline script before that is missed (shown markup is heard from the start).

- **`WebView` over the web canvas GPU host** (`webview` minor, `host-web` minor, `render-api`
  minor, `render-wgpu` patch; #3127). A web view in an app running on the in-page canvas host
  showed the "not supported" placeholder. It is now the web leaf's `<iframe>` (same callbacks and
  ops) laid over the canvas, at the node's frame scaled to the canvas's CSS size, cut to its
  scrollers, with what the engine painted over it cut out by a `clip-path`, and re-placed on page
  scroll and resize. `host_web::mount_with` takes the embedded app's scene extensions (pass
  `webview::register`); `mount` installs none, as before. `NativeParent` gains `WebCanvas` (the
  canvas's `data-native-parent` id and logical size) and `Win32`. A render backend keeps the
  native-view parent set when it was made, so embedded apps over several canvases on one page each
  place their views over their own canvas.

- **`WebView` over the Windows GPU host** (`webview` minor, `host-winit` minor; #3127). On
  host-winit (`--gpu`) a web view showed the "not supported" placeholder. host-winit now sets its
  window as the `NativeParent::Win32` parent, and the webview places the same WebView2 host window
  the Win32 backend uses over the surface through `render_api::native_view`: cut to its scrollers,
  with what the engine painted over the page cut out of the window region. Same callbacks, ops and
  per-origin headers as the Win32 backend. Cross-compiled; not yet run on Windows.

- **A table's current cell can skip columns and refuse to edit single cells** (`idea-ui` minor;
  #3117, #3118). `TableCells::skip_column(column)` keeps a column out of the current cell: the
  arrows, Home / End and Tab pass over it, its cells draw no ring, and a press on one is the
  cell's and the row's own (a label column, a filler, the row actions). `TableCells::editable(|row,
  column| …)` says which cells of the editor columns open their editor; a refused cell stays
  selectable and behaves as a cell of a column with no editor. Both work in the built and the
  virtualized table.

- **The web canvas GPU host hears the keyboard** (`host-web` minor, `render-wgpu` minor; #3034).
  It had no key input at all, so neither its text fields nor a focusable view could be typed
  into. The canvas takes DOM focus on a press and forwards `keydown` / `keyup` to `Host::key`,
  and a hidden `<textarea>` beside it holds focus while the engine wants text, so an input
  method's composition (`Host::ime_preedit` / `ime_commit`), a paste and a phone keyboard's text
  arrive. New `Host::paste_text(text)`: the platform's pasted text into the focused field, or a
  focused view's `on_text` as `Paste` (a page can't read the clipboard on the shortcut).

- **A focusable view on the terminal backend** (`backend-terminal` minor, `host-terminal` minor;
  #3034). A focusable view shares the text inputs' focus slot: a click on it (or on anything in it
  that isn't a text input) focuses it, `ViewHandle::focus` / `blur` move focus, and turning
  `focusable` off drops it. Its `on_key_down` / `on_key_up` run before the app's keys, which still
  hear a key the view prevented; an unprevented single character with no Ctrl or Meta becomes
  `on_text` (`Typed`). The host now turns on bracketed paste, and the new
  `TerminalBackend::dispatch_paste_in` delivers a paste whole: `Paste` to a focused view, inserted
  on one line into a focused text input, dropped with nothing focused (it used to arrive as one
  key per character, so a pasted `q` quit the app).

- **A focusable view on the GPU engine** (`render-wgpu` minor; #3034). A focusable view takes the
  engine's focus slot, the one text fields use: a press on it (or on anything in it that isn't a
  field) focuses it, it is a Tab stop, `ViewHandle::focus` / `blur` move focus, and turning
  `focusable` off drops it. Its `on_key_down` / `on_key_up` run before the app's keys; an
  unprevented key's text becomes `on_text` (`Typed`), `Host::ime_commit` becomes `Ime` (a
  preedit is taken and not drawn), and the platform's paste shortcut reads the clipboard into it
  (`Paste`). `Host::ime_wanted` and `Host::focused_input_layout` count a view with `on_text`, so
  winit turns its input method on and the iOS and Android shells raise their keyboard; a
  keys-only view raises none.

- **A focusable view under runtime-server** (`wire` major, `dev-server` minor, `dev-client` minor;
  #3034). New commands `SetFocusable`, `InstallViewKeyHandlers`, `InstallViewTextHandler`,
  `InstallOwnFocusHandler`, `FocusView`, `BlurView`, and `EventArgs::{Key, Text}` (with
  `WireKeyEvent`, `WireTextEvent`, `WireTextEventSource`). `EventArgs` is not
  `#[non_exhaustive]`, so the new variants make `wire` a major; `PROTOCOL_VERSION` must be bumped
  in the release. The client prevents a focusable view's keys by policy
  (`dev_client::view_key_policy`: all but Tab, Ctrl/Meta chords and composing keys), and the
  sidecar types a character the app's `on_key_down` didn't prevent into its `on_text`. The
  scene snapshot replays a view's handlers and focusability; focus moves are not replayed.

- **A focusable view on web** (`backend-web` minor; #3034). `view(focusable = true)` is a tab
  stop that a press focuses, its `on_key_down` / `on_key_up` run from listeners on its `<div>`
  (before the app's `on_key`, which still hears a prevented key), and `ViewHandle::focus` /
  `blur` are attach-safe. With `on_text` the view holds one hidden `<textarea>` as its last child
  that takes focus, so typing, an input method's commit and a paste reach `on_text` (`Typed`,
  `Ime`, `Paste`); Enter stays a key. `on_focus_change` reports the view's own focus.

- **A focusable view on Windows** (`backend-windows` minor, `host-win32` minor; #3034). Views have
  no HWNDs, so the backend holds the view's focus: a primary press on or inside it focuses it
  (taking focus back from a field), a field taking focus blurs it, and `ViewHandle::focus` /
  `blur` move it. The host's message pump offers keys to the focused view first
  (`focus_view::pre_dispatch`): its `on_key_down` / `on_key_up`, then the app's `on_key`
  listeners, and a prevented key is never translated or dispatched. With `on_text`, an
  unprevented key's `WM_CHAR` is `Typed`, a dead key's character `Ime`, an input method's result
  string one `Ime` event, and Ctrl+V or Shift+Insert `Paste`. No Tab stop: the backend has no Tab
  traversal for any control. Cross-compiled only; not run on Windows.
- **A focusable view on Linux** (`backend-linux` minor; #3034). `view(focusable = true)` is a
  focusable GTK widget (a Tab stop), a primary press on or inside it grabs focus, and
  `ViewHandle::focus` before the window maps waits for it. While it is the focus widget its
  capture-phase key controller runs `on_key_down` / `on_key_up`, then the app's `on_key`
  listeners (the window's own key controller steps aside for it), and a prevented key stops
  there. With `on_text` the view has its own input method context: unprevented characters
  arrive as `Typed`, a dead key's letter or an input method's commit as `Ime`, and Ctrl+V,
  Ctrl+Shift+V or Shift+Insert as `Paste`; text copied from a field of the same app pastes too
  (from GTK's own selection, which a read through another display connection would wait on).
- **A focusable view on Android** (`backend-android-mobile` minor; #3034). Every `view` is now
  a `RustView` (a `FrameLayout` that acts as before until a view asks for focus).
  `view(focusable = true)` is focusable in touch mode, a press on or inside it focuses it, and
  `ViewHandle::focus` before attach waits for the window. While it holds focus its key downs and
  releases run its `on_key_down` / `on_key_up`, then the app's `on_key` listeners; a prevented
  key is swallowed with its release, and an unprevented Escape still closes the modal around it.
  With `on_text` the view is a `TYPE_NULL` text editor to the input method: focus raises the
  soft keyboard, unprevented characters arrive as `Typed` (a dead key's accented letter as
  `Ime`), a commit that ends a composition as `Ime`, the keyboard's return and delete as
  `Enter` / `Backspace` keys, and Ctrl+V or the input method's Paste as `Paste`.
- **A focusable view on iOS** (`backend-ios-mobile` minor, `clipboard` patch; #3034).
  `view(focusable = true)` can become first responder, a touch on it (or bubbling up to it)
  focuses it, and `ViewHandle::focus` before attach waits for the window. While it holds focus
  its `pressesBegan:` runs its `on_key_down`, then the app's `on_key` listeners, then Escape's
  overlay dismissal, and a prevented press never reaches UIKit; `pressesEnded:` runs
  `on_key_up`. With `on_text` the view answers `UIKeyInput` (only then, so pressables and
  keys-only views never raise a keyboard): taking focus raises the soft keyboard, its keys and
  unprevented hardware keys arrive as `Typed` text, its return and delete as `Enter` /
  `Backspace` key downs with `KeySource::SoftKeyboard`, and the edit menu's Paste as `Paste`.
  On iOS `clipboard::text()` and `text_now()` now read a test's pasteboard too
  (`use_pasteboard_for_tests`).
- **A focusable view on macOS** (`backend-macos` minor, `clipboard` minor; #3034).
  `view(focusable = true)` accepts first responder, is a tab stop (like a text field, not gated
  on Full Keyboard Access), and a press on or inside it focuses it; `ViewHandle::focus` before
  attach waits for the window. Its `on_key_down` / `on_key_up` run in the backend's one key
  monitor, before the app's `on_key` listeners, and a prevented key is swallowed (no Escape
  dismissal, no text). With `on_text` the view is an `NSTextInputClient`: unprevented keys go
  through `interpretKeyEvents:`, so a character arrives as `Typed` and an input method's commit
  as one `Ime` event (the composition is held, not drawn); the Edit menu's Paste reads the
  pasteboard as `Paste`. A keys-only view has no input context. `clipboard::text_now()` is a
  synchronous text read for a backend's own paste, and `use_pasteboard_for_tests` now covers
  macOS.
- **A view can take focus and hear keys and text: `focusable`, `on_key_down`, `on_key_up`,
  `on_text`, `on_focus_change`, `ViewHandle::focus`/`blur`** (`runtime-shared` minor,
  `runtime-vocabulary` minor, `runtime-macros-expand` minor, `host-mock` minor; #3034). A
  terminal, a canvas editor or a game board needed a hidden `text_area` to hold focus and hear
  keys. `view(focusable = true)` makes the view a tab stop that a press focuses (a `Value<bool>`).
  Its `on_key_down` / `on_key_up` take the fields' `KeyEvent` and `KeyOutcome` and run before the
  app's `on_key` listeners; `PreventDefault` stops Tab's focus move, Escape's overlay dismissal
  and the key becoming text. `on_text(TextEvent { text, source: Typed | Ime | Paste | Dictation })`
  makes it a text client (soft keyboard, input method, paste), and `text_entry_focused()` is true
  while it holds focus. `on_focus_change(bool)` is its own focus (`on_focus` stays focus-within).
  New seams, all default no-ops: `InputOps::{set_focusable, install_key_handlers,
  install_text_handler, install_own_focus_handler}` and `runtime_shared::ViewOps::{focus, blur}`;
  new types `runtime_shared::{TextEvent, TextEventSource, TextHandler, KeyUpHandler}`. The Robot
  focuses such a view on `click` / `focus`, runs its handlers on `key`, and `type_text` delivers
  one `Typed` event. The remote codec carries the new props (`CODEC_VERSION` 27). Backends follow
  one by one; until a backend implements the seam, a focusable view renders as a plain view there.
  See `docs/primitives.md`.

- **Per-origin request headers: images and webviews from an API behind sign-in** (new
  `origin-headers` crate; `net`, `webview`, `backend-apple-core`, `backend-android-mobile`,
  `backend-linux`, `backend-windows`, `runtime-vocabulary` minor; #3048). An `image()` with an
  http(s) source and a `webview` URL were fetched with no way to add `Authorization`, so on a
  native host every picture from an API behind sign-in was a 401.
  `origin_headers::set("https://api.example.com", "Authorization", "Bearer …")` (re-exported at
  the author root; `remove`, `clear` for sign-out) now sends the header with every load the
  framework makes for that exact origin: the image fetch on iOS, macOS, Android, Linux, Windows
  and every GPU host; a webview's top-level URL load on iOS, macOS and Windows; every `net`
  request (its own header of the same name wins). Web is unchanged: an `<img>` or `<iframe>`
  can't carry headers, and the same-origin cookie covers it. Not yet for the Linux WebKitGTK
  webview. See `docs/image-src.md`.

- **`DeepLink::fragment`: the app reads a link's `#fragment`** (`deep-link` minor; #3046).
  `DeepLink::parse` dropped everything after `#`, so `current_url()` could not give a web app a
  code a link carried there (`https://example.com/pair#K7QM2XPA`, kept in the fragment so it never
  reaches a server's logs). `DeepLink` now has `fragment: Option<String>` (raw, not decoded), set
  on every link `on_link`, `intercept`, `initial_link` and `current_url` hand out, on every
  target; it never routes. `replace_url("/pair")` clears it from the address bar. Code that builds
  a `DeepLink` by struct literal adds `fragment: None`.

- **`font_metrics(spec)`: a face's advance and line height as `text` lays it out** (`runtime-shared`
  minor, `runtime-vocabulary` minor, `backend-apple-core` minor, `backend-macos` minor,
  `backend-ios-mobile` minor, `backend-web` minor, `render-wgpu` minor, `backend-terminal` minor,
  `backend-linux` minor, `backend-windows` minor, `backend-android-mobile` minor, `wire` minor,
  `dev-server` minor, `dev-client` minor, `host-mock` minor; #3034). `font_metrics(FontSpec { family, size, weight, style })` returns
  a `ReadSignal<Option<FontMetrics>>` (`advance` of one `M`, `line_height`, `ascent`, `descent`,
  `monospace`, `resolved_family`), `None` until the backend answers and updated when its fonts
  change, for a grid of fixed-width cells (a terminal). The size is scaled like a `text`'s
  `font_size`. New backend seam `TextOps::font_metrics` (default `None`), installed by
  `install_env_services`, which now also requires `TextOps`;
  `runtime_shared::backend::{fonts_changed, report_font_metrics}` for answers that change or arrive
  late. Answered on web, iOS, macOS, Android, Linux (GTK4), Windows, the GPU engine, the terminal
  backend and runtime-server; registering a typeface on Android asks again. Over runtime-server the client's own backend
  measures: the session's recorder sends `Command::QueryFontMetrics { id, spec }`, the client
  answers `AppToDev::FontMetrics`, and every scene snapshot asks again, so a client that joins or
  reconnects re-measures. These are new wire variants: `PROTOCOL_VERSION` must be bumped in the
  release. Each answering backend's test holds the numbers to its own laid-out text. See
  `docs/fonts.md`.

- **`FontFamily::Monospace`, one font-stack parser, and a bundled mono face for the GPU engine**
  (`runtime-shared` minor, `css` minor, `backend-apple-core` major, `backend-ios-core` patch,
  `backend-ios-mobile` patch, `backend-macos` patch, `backend-android-mobile` patch,
  `backend-linux` patch, `backend-windows` patch, `render-wgpu` minor, `host-web` patch,
  `host-ios-gpu` patch, `host-android-gpu` patch, `runtime-layout` patch, `runtime-vocabulary`
  patch, `dev-server` patch; #3034). `FontFamily::Monospace` is the platform's fixed-pitch face,
  the typed spelling of the `"monospace"` stack (`font_family: FontFamily::Monospace`); it crosses
  the wire as `"monospace"`. Every backend now walks a stack with one parser,
  `runtime_shared::font_stack::parse`, and takes the first entry it resolves. That fixes a plain
  `text` with a stack such as `"ui-monospace, SFMono-Regular, Menlo, monospace"`, which drew in
  the proportional system face on macOS, iOS and Android (each handed the whole string to a
  one-name lookup); styled runs already resolved it. Linux re-spells the generics as fontconfig's
  aliases (`ui-monospace` → `monospace`). The GPU engine gains a `bundled-mono` feature: a 37 KB
  JetBrains Mono NL subset (OFL, licence shipped beside it) as the last `monospace` face, on for
  the web canvas host and the iOS and Android GPU shells, where no system fixed-pitch face may
  load; desktop GPU hosts use the system face. See `docs/fonts.md`. **Migration:**
  `backend_apple_core::styled_text::{parse_font_stack, StackEntry}` are gone; use
  `runtime_shared::font_stack::{parse, StackEntry}` (which adds a `Serif` entry) or
  `backend_apple_core::font::resolve_font_stack`.

- **Restyle slots in the catalog** (`mcp-catalog` minor, `runtime-macros-expand` minor,
  `catalog-scan` minor, `runtime-shared` minor, `idealyst-cli` patch; #2785, phase 0 item 7). Each `component_styles!`
  registers a `ComponentStylesEntry`, listed under `"component_styles"`: its vocabulary, its
  `FieldStyles` / `FieldSlotStyles` types, its merged axes, and each slot (`StyleSlotSpec`) with
  the axes it has arms for, the states it styles and the `StyleRules` properties it sets.
  `ResolvedCatalog::component_styles_of(entry)` finds a component's slots from its `styles` prop.
  `"style_properties"` lists every `StyleRules` property with the kind of value it takes (`Color`,
  `Length`, `Number`, `Bool` or the value type's name), read off the field types by the new
  `runtime_shared::style_properties::style_property_kinds()`, so a design model checks a token
  restyle (a token's `value_type` against the property's) without a hand-kept list. The source
  scan expands `component_styles!` too, so a scanned crate's axis value markers are now listed as
  a compiled one's are.

- **Stylesheets in the catalog** (`mcp-catalog` minor, `runtime-macros-expand` minor,
  `catalog-scan` minor, `idealyst-cli` patch; #2785, phase 0 item 6). Each `stylesheet!`
  registers a `StylesheetEntry`, listed under the catalog document's new `"stylesheets"` key and read with
  `ResolvedCatalog::stylesheets()`: its token vocabulary (the `<…>` type's last segment, the name
  its tokens are listed under; empty for `<()>`), its variant axes (`StyleAxisSpec`: values, the
  `CardSize`-style type, the default), its `override` lines, the states it styles, and every
  `StyleRules` property it sets, shorthands expanded. A design model checks a primitive's sheet
  reference against it. The source scan (`idealyst catalog-json --scan`) expands `stylesheet!`
  too, and reads the same entry. A `#[cfg]` on a sheet now also reaches its macro-item output.

- **Overlays in previews** (`runtime-vocabulary` minor, `idea-ui` minor, `docs-app` patch; #2785,
  phase 0 item 4). An overlay component previews closed or held open. A `Modal` (and the kit's
  `Dialog`) is held open by its `open` value or by state bound to it. An anchored overlay (`Menu`,
  `Popover`, the kit's `AdaptivePopover` and `ActionMenuSurface`) is open while its
  `Option<AnchorTarget>` is set: an `AnchorTarget` previews as the new `Control::Anchor` (value
  `ControlValue::Anchor`), held open against a stand-in at the viewport's corner
  (`previews::preview_anchor`), or against a design model's trigger node with
  `Fill::Anchor(target)` (`PropControl::from_anchor`). idea-ui's `ModalContent`, `ModalSection` and
  `HoverCardContent` are lazy regions, so a modal's body, header and footer and a hover card's body
  take content. `previews::region_from_value` / `region_value_code` give a crate's own region types
  the docs page's text editing and their `move || ui! { … }` spelling. The docs page still shows
  overlays without a live preview, since a portal escapes its preview box.

- **List and record props in previews** (`runtime-vocabulary` minor, `idea-ui` minor,
  `idea-ui-layout` minor, `docs-app` patch; #2785, phase 0 item 3). A `Vec<T>` prop whose entries
  have a control previews as `Control::List { item }` (value `ControlValue::List`), written as
  `vec![…]` of the entries' own spellings. idea-ui-layout's `Action` and idea-ui's `Crumb` get
  record controls (`Control::Group` of their label, icon, emphasis, tone / link), so a header's
  actions and a trail's crumbs show in the docs and a design model can edit them; their code is the
  builder chain (`Action::new("Save", Rc::new(|| {})).primary()`, `Crumb::linked(…)`). The docs
  page edits a list entry by entry. *Migration:* a `match` on `Control` / `ControlValue` needs
  `List` arms. Checks: runtime-core's `a_list_prop_is_a_list_of_its_entries`, idea-ui-layout's
  `actions_and_crumbs_are_lists_of_records`, docs-app's lib tests.

- **Shared state in previews: `Fill::Bound` and `Preview::new_state`** (`runtime-vocabulary` minor;
  #2785, phase 0 item 5). `Preview::render_filled(values, &[(field, fill)])` takes
  `Fill::Region(build)` (content for a region, the children included) or `Fill::Bound(state)`, and
  `Preview::new_state(field, value)` makes the `previews::State` a field's value type binds to (a
  signal and a reader, type-erased). A two-way prop bound to it gets that signal, so what one node
  writes another reads; a `Reactive` or read-signal prop follows it. `PropControl` gains
  `from_bound` and `new_state` (both default `None`). Checks: runtime-core's
  `a_bound_prop_shares_the_models_state`.

- **Region props in previews: `Control::Element` and filled regions**
  (`runtime-vocabulary` minor, `idea-ui-layout` minor, `docs-app` patch; #2785, phase 0 item 2).
  An `Element` prop previews as `Control::Element { lazy: false }` (it was `Control::Text`), a
  layout's `Slot` as `Control::Element { lazy: true }`, and `Option<Element>` / `OptionalSlot` as
  `Control::Optional` around it. The docs page still edits one as the text of an element. A
  design model fills regions with real content: `PropControl::from_region(build)` (default `None`)
  and `Preview::render_filled` with `Fill::Region(build)` (see shared state above), the children
  included.
  idea-ui-layout's `Slot` and `OptionalSlot` gain `#[prop_control]` impls, so the layout kit's
  regions appear in its docs previews, plus a `previews` feature that forwards to
  `runtime-core/previews` for its preview test. *Migration:* a `match` on
  `runtime_core::previews::Control` needs a `Control::Element { .. }` arm. Checks: runtime-core's
  `region_props_are_element_controls_and_take_content`, idea-ui-layout's
  `slots_are_regions_a_model_fills_with_its_content`, docs-app's lib tests.

- **The catalog records each component's preview controls as data** (`mcp-catalog` minor,
  `runtime-vocabulary` minor, `runtime-macros-expand` minor, `runtime-core` patch; #2785, phase 0
  item 1 of `docs/proposals/design-mcp.md`). In a `previews` build (`idealyst docs`' extractor)
  `#[component]` registers a `PreviewControlsEntry` beside its `PreviewEntry`, and the catalog
  document writes it as the component's `"controls"` key: one `{name, type, control, initial,
  default, children}` per controlled prop. `Control` and `ControlValue` serialize as
  `{"kind": …, "of": …}` (`previews::controls_json`), and `ResolvedCatalog::component_controls`
  reads them back. A build without previews writes no `"controls"` key, as before. Checks:
  runtime-core's `catalog_records_each_components_controls_as_data`, mcp-catalog's
  `controls_are_written_on_their_component_and_read_back`.

- **Phone GPU apps follow the OS text size** (`render-wgpu` minor, `host-ios-gpu` minor,
  `host-android-gpu` minor; #2835). Under `--ios --gpu` and `--android --gpu`, text ignored Dynamic
  Type and Android's font scale. The shells now read the setting at boot through the same reader as
  the native backends (`backend_apple_core::text_size`, `backend_android::install_text_scale`), and
  read it again when it changes (`UIContentSizeCategoryDidChangeNotification`, a configuration
  change), then flush, so every text restyles in place. render-wgpu reports its unstyled size,
  14 px, from `StyleOps::unstyled_font_size`. Unstyled text scales from the size it draws at, not
  the trait's 16 px. host-winit on macOS stays at 1×, as the native macOS backend does.

- **`window::set_backdrop`: a material behind the app's transparent content** (`window` minor;
  #2813, phase 6). `Backdrop::Material` (the window-background material), `Backdrop::Blur` (the HUD
  material) or `Backdrop::None`: on macOS an `NSVisualEffectView` under the content view with a
  clear, non-opaque window, on the AppKit host and the GPU host (whose surface turns see-through,
  above). It shows wherever the app's background is transparent. Windows (Mica, Acrylic) and GTK
  answer unsupported for now: the Win32 host paints its client area opaque. Checks:
  `cargo test -p window`, `macos_window` (the effect view, its material and the window's opacity
  read back).

- **A see-through window on the GPU host** (`runtime-shared` minor, `render-wgpu` minor,
  `host-winit` minor; #2813, phase 6). `runtime_shared::host::set_window_transparent(bool)` asks the
  host to draw the main window's surface see-through where the app draws nothing (what a backdrop
  behind the content needs); `window_transparent()` reads it and hosts hear changes through
  `install_window_transparency_changed`. host-winit then configures its surface with the first
  compositing alpha mode it offers (post- or pre-multiplied) and the renderer clears to transparent
  instead of white. Checks: runtime-shared's
  `set_window_transparent_stores_the_answer_and_tells_the_host_once_per_change`, host-winit's
  `a_see_through_window_takes_a_compositing_alpha_mode`, render-wgpu's
  `a_see_through_window_clears_to_transparent_where_nothing_draws` (offscreen).

- **`app-icon` progress and attention, and Linux launcher counts** (`app-icon` major: `Capability`
  gains `Progress` and `Attention` and is now `#[non_exhaustive]`; #2813, phase 5).
  `set_progress(Option<f32>)` / `use_progress(fraction)` put a bar on the app's icon (clamped to
  `0..=1`, not-a-number hides it; stacks like the badge): the dock tile drawn as the icon with an
  `NSProgressIndicator` on macOS, `ITaskbarList3` progress on Windows. `request_attention(Attention::
  Once | UntilFocused)` bounces the dock icon or flashes the taskbar button, and does nothing while
  the app is in front. Linux gets a leg: the count badge and progress go out as
  `com.canonical.Unity.LauncherEntry.Update` on the session bus for `<GApplication id>.desktop`
  (KDE, Plank, Dash to Dock; stock GNOME shows nothing). *Migration:* a `match` on
  `app_icon::Capability` needs a `_` arm. Checks: `cargo test -p app-icon` (progress stacking,
  attention swallowed in front), `macos_dock` (the tile's bar read back), `linux_launcher` (the
  signals read back off a real session bus, in Docker).

- **`window` frames, drag regions and system-button insets** (`window` minor; #2813, phase 4).
  `set_frame(Frame::Standard | HiddenTitleBar | Frameless)`; `system_button_insets()`, a
  `ReadSignal<Insets>` of the space the system buttons take over the content (the macOS traffic
  lights' corner); and `DragRegion { … }`, a component whose press starts the platform's own window
  drag while controls inside keep their presses. macOS (AppKit and the GPU host): a full-size
  content view under a transparent, untitled title bar, with the traffic lights hidden for
  frameless; the window stays titled, so it still takes keys and keeps its corners and shadow.
  Windows: frameless (`WS_CAPTION` off) and drag regions; the hidden title bar answers unsupported
  until its DWM custom frame can be run on Windows. GTK: frameless (undecorated) and a hidden title
  bar that is a header bar of window controls only (a `toolbar` header bar is left alone). Checks:
  `cargo test -p window` (insets signal, drag region on host-mock), `macos_window` and
  `gtk_window` read-backs.

- **app-icon, svg and webview declare their iOS frameworks** (`app-icon`, `svg`, `webview` patch;
  #3039). Each linked an iOS framework (UserNotifications, ImageIO, WebKit) through
  `#[link(kind = "framework")]` only, which a staticlib drops, so the framework reached the link
  only through Swift autolinking, and `idealyst-pack xcode build`'s xcconfig left it out. Each now
  lists it in `[package.metadata.idealyst.ios] frameworks`; run-ios's
  `regression_sdk_framework_links_are_declared_for_ios` passes again.

- **Android without the CLI: `idealyst::android_entry!`, `boot::android`, `IdealystActivity` and
  `idealyst-pack gradle`** (`idealyst` minor, `backend-android-mobile` minor, `run-android` minor,
  `build-android` minor, `build-ios` minor, `pack` minor; #2865 slice 7).
  `idealyst::android_entry!(my_app)` emits the natives of the framework's fixed-package
  `io.idealyst.runtime.NativeBridge` (`attach`, `detach`, `notifyConfigChanged`, `setLaunchUrl`,
  `deliverLink`) over the new `idealyst::boot::android`, which does the backend's install
  sequence and mounts with Android views, or with the GPU renderer under the facade's `gpu`
  feature; no export carries the app's package. The Kotlin runtime gains `NativeBridge` and
  `IdealystActivity`, a `FragmentActivity` that loads the library named by its
  `io.idealyst.native_lib` meta-data and forwards links, configuration changes and activity and
  permission results. `idealyst-pack gradle project` writes a Gradle project whose app module
  launches `IdealystActivity` and runs `idealyst-pack gradle build` before every build: it
  generates a cdylib shim under the app's target dir, builds it per ABI with the NDK, and writes a
  Gradle library module (Kotlin runtime, SDK Kotlin and Java, manifest fragments, resources, the
  pinned AndroidX closure as Gradle dependencies, `jniLibs/`) (`run_android::gradle`). The iOS and
  Android shims share `build_ios::shim`. The CLI's Android wrappers (views and `--gpu`) boot
  through `boot::android` too, and mount `app()` like every other platform (they mounted
  `scene_app()`); their per-package `NativeBridge` and `MainActivity` are unchanged.
  `docs/android-without-cli.md` covers the path.

- **iOS without the CLI: `idealyst::ios_entry!`, `boot::ios` and `idealyst-pack xcode`**
  (`idealyst` minor, `run-ios` minor, `build-ios` minor, `pack` minor; #2865 slice 6).
  `idealyst::ios_entry!(my_app)` emits the four C functions a Swift host calls (`ios_main`,
  `ios_teardown`, `ios_launch_url`, `ios_open_url`) over the new `idealyst::boot::ios`, which
  mounts with UIKit widgets, or with the GPU renderer under the facade's `gpu` feature; the
  facade now carries the iOS backends itself. `idealyst-pack xcode project` writes a ready Xcode
  project (the Swift host in `host/`, a target based on a generated xcconfig) whose first build
  phase runs `idealyst-pack xcode build`: it generates a shim staticlib under the app's target dir
  (pinned to the `idealyst` the app resolves, lock seeded from the app's), builds it for Xcode's
  platform and archs, and writes `idealyst.xcconfig` (the link line with the base and SDK
  frameworks, Info.plist, bundle id, entitlements, team), `Info.plist`, entitlements, the asset
  catalog, `assets/` and the SDK Swift files (`run_ios::xcode`). The CLI's iOS wrappers (UIKit and
  `--gpu`) boot through `boot::ios` too and keep only the Robot wiring. The `cargo metadata` calls
  behind framework, Swift and capability discovery run from the manifest's directory, so a
  registry named in that project's `.cargo/config.toml` resolves. `docs/ios-without-cli.md`
  covers the path.

- **`idealyst-pack macos` and `windows`: package a desktop app built with plain cargo** (`pack`,
  `run-macos` minor, `build-macos` minor, `build-windows` minor; #2865 slice 5).
  `idealyst-pack macos <binary>` wraps it in a signed `<Name>.app` (plist with the capabilities'
  usage strings and URL types, icon, `Contents/Resources/assets`, the SDKs' nested bundles) through
  the new `run_macos::bundle_app`, which shares its assembly and signing with `idealyst run
  --macos` (`--sign development|adhoc|none|<identity>`). `idealyst-pack windows <exe>` puts the
  assets, the runtime files the dependencies declare and the SDK-built artifacts beside it,
  through the new `build_windows::ship_beside_exe`, which `idealyst build --windows` runs too.
  `build_macos::build_sdk_bundles` takes any manifest's graph. `docs/desktop-without-cli.md`
  covers the desktop path.

- **`idealyst-pack`: package a web app built with plain cargo** (`pack` 1.0.0, new; `build-web`
  minor; #2865 slice 3). `idealyst-pack web <module>.wasm` turns the module `cargo build
  --target wasm32-unknown-unknown` wrote into a page that loads and a deployable bundle: the
  web-glue pass, the split (or the inline loader), `wasm-opt` on release, then `index.html`,
  content-addressed `pkg/`, the service worker, `.well-known` files, icons and compression. It
  finds the app by its bin name, so it works as the wasm32 target's cargo `runner`
  (`runner = "idealyst-pack web --serve"`), and it refuses a module linked with neither
  `--emit-relocs` nor `--export-table` when it has lazy code, naming the line to add.
  `--premint <bin>` builds and runs the app's own premint-dump bin; `idealyst-pack premint`
  writes the stylesheet alone. The steps are `build_web::package_wasm` and
  `build_web::stage_web_bundle`, which `idealyst build --web` runs too. `docs/web-without-cli.md`
  is the walkthrough.

- **Server-side rendering and static export without the CLI** (`backend-ssr` minor, `build-ssr`
  patch; #2865 slice 2). `backend_ssr::newcore::export_site(out, &ExportOptions, register, app)`
  writes every literal route to `<out>/<path>/index.html`, the layout `idealyst build --ssg`
  writes (which now calls it), and returns an `ExportReport`. The new `axum` feature adds
  `backend_ssr::axum::router(config, register, app)`, production SSR as an axum `Router`: as the
  fallback of `server::router()`, one process serves rendered pages, the bundle's files and the
  app's server functions, each render on its own thread (a panicking render answers 500).
  `docs/ssr.md` shows both in a hand-written `src/bin/ssr.rs`; `docs/serverless.md` and
  `docs/server-functions.md` §9 now lead with the hand-written Lambda and server bins.

- **The `window` SDK: the main window's title, edited dot, represented file, size limits and
  more** (`window` 1.0.0, new; `runtime-shared` minor, `host-win32` minor; #2813, phase 3 of
  `docs/proposals/desktop-chrome-sdk.md`). `set_title` / `use_title`, `set_edited` / `use_edited`
  (both stack: the last mounted shows), `set_represented_file`, `set_size_limits(min, max)` (content
  size, logical px; a window outside is resized into them), `set_resizable`, `set_always_on_top`,
  `set_fullscreen`, `minimize` / `maximize` / `restore`, and `is_supported(Capability)`. NSWindow on
  any macOS host; the main HWND on Windows (size limits by chaining `WM_GETMINMAXINFO`); the
  GtkWindow on Linux (minimum size only, no keep-above); `document.title` on the web; a no-op on
  phones and the terminal. On the GPU host's simulator skins, size limits and resizable are
  refused. `runtime_shared::host::has_fullscreen_setter()` says whether `set_fullscreen` does
  anything. The Win32 host now shows its window after the app mounts, so what the root component
  sets on the window never flashes the defaults. Checks: `cargo test -p window` (policy and
  host-mock mounts), `macos_window` (AppKit read-back), `gtk_window` (GTK read-back, under Xvfb in
  Docker); Windows is a cross-compile check only.

- **Touch text selection and the edit menu in GPU apps** (`render-wgpu` minor, `render-api` minor,
  `clipboard` minor, `host-phone-policy` minor, `host-ios-gpu` minor, `host-android-gpu` minor;
  #3018). On a touch screen the GPU engine had no way to select text: a finger only placed the
  caret, and copy, cut and paste needed a hardware keyboard. Now a long press on a text field, or
  on read-only text the reader may select, selects the word under the finger. Dragging on extends
  the selection by words, and a double-tap in a field selects a word too. A selection made by
  touch draws a handle at each end, and dragging one moves that end; in read-only text it crosses
  into the next texts. When the finger lifts, the platform's own edit menu opens over the
  selection, with its own words: `UIEditMenuInteraction` on iOS,
  Android's floating text toolbar. It offers Cut, Copy, Paste and Select All, as they apply. A
  second tap on a focused field's caret opens it with Paste. New on `render_wgpu::Host`, for
  shells: `edit_menu()` (where the menu goes and its commands, polled each frame),
  `run_edit_command` and `edit_menu_dismissed`. Also new: `Painter::paint_selection_handle` (with
  a default), `render_api::Clipboard::has_text` (Paste is offered without reading the clipboard,
  so iOS shows no "pasted from" banner and Android 12+ no toast) and
  `host_phone_policy::edit_menu_policy`. `clipboard::has_text` now answers on Android, Linux and
  Windows too. Text fields on the GPU engine are created at the 14 px their style resolves to
  (the skin's field defaults already replaced the 17 px they were created at), and a test shows an
  unstyled field following the OS text size as one styled at 14 px does.

- **Phone GPU apps copy and paste through the OS clipboard** (`render-wgpu` minor, `host-ios-gpu`,
  `host-android-gpu` and `host-winit` patch; #3015). On `--ios --gpu` and `--android --gpu`, copy,
  cut and paste used a clipboard inside the app, so nothing moved to or from other apps. The
  `clipboard` SDK adapter that host-winit kept to itself is now `render_wgpu::SystemClipboard`
  (feature `system-clipboard`), and all three shells install it: one copy over the SDK, which holds
  each OS's pasteboard code. The headless screenshotter leaves it off.

- **A hardware keyboard's shortcuts work in phone GPU apps** (`host-phone-policy` minor,
  `host-ios-gpu` minor, `host-android-gpu` minor; #3015). On `--ios --gpu` and `--android --gpu`
  a hardware keyboard's modifiers were dropped: Cmd+C or Ctrl+C typed a "c", and Shift+arrow moved
  without selecting. Android now passes each key event's meta state, and iOS takes the keys
  `UIKeyInput` can't carry in `pressesBegan:`. A Command/Control letter is a shortcut (copy, cut,
  paste, select all, undo), and named keys (arrows, Tab, Escape, Home/End, Page Up/Down, forward
  delete, and Backspace/Return with a modifier) carry their modifiers. Plain typing and Backspace
  still go through the platform's text path, keeping its key repeat. New in `host-phone-policy`:
  `key_input_policy::hid_usage_key`, `uikit_modifiers` and `modified_key`.

- **A read-only selection on the GPU host runs across texts** (`render-wgpu` minor; #2876). A
  selection couldn't leave the text it started in, and markdown draws one text per block, so a chat
  message copied one paragraph at a time. A drag now carries on into the selectable texts it
  reaches, in reading order, in either direction. Every text between its ends is selected, the end
  ones in part, and each draws its highlight. A drag into the gap between two paragraphs selects to
  the next one's start. Copy joins the parts with line breaks. With a selection, Cmd+A (Ctrl+A off
  Apple) now selects every selectable text on screen, not only the one the selection was in.

- **A `SplitView` the reader resizes: `resize = Some(SplitResize::new(width))`** (`idea-ui-layout`
  minor; #2979). A split's panes were fixed, so an app that wanted a widenable preview built its own
  drag strip. With `resize`, the rule between the regions is a handle while they sit beside each
  other: an 8 px strip over the 1 px rule with the column-resize cursor, a line in the focus-ring
  colour while hovered, dragged or focused, and `Role::Separator` named by the new
  `LayoutLabels::resize_split` (or `SplitResize::label`). Dragging it writes the app's width signal
  live; a double press, or Enter on the focused handle, resets to the starting width (`reset_to`);
  Tab reaches it, and Left/Right step 16 px (64 with Shift), Home/End jump to the ends. The width
  stays between `min` (default 200) and `max` and leaves the other region `keep_other` (default 320)
  of the split's measured width. `on_end` reports once a drag, step or reset is over. Below the
  beside width there is no handle. Checks: `a_resizable_split_drags_resets_and_steps_its_side_width`
  (mount), `a_resizable_split_draws_its_side_at_the_signals_width_with_the_handle_on_the_rule`
  (layout), and `split_resize`'s unit tests.

- **Input methods compose in GPU text fields** (`render-wgpu` minor, `host-winit` minor; #2876). The
  GPU host had no IME path, so a Japanese or Chinese conversion, or a dead key's accent (Option+E,
  E), couldn't reach a field. host-winit now turns the window's IME on while a non-password field is
  focused, keeps the candidate window at the caret, and forwards its preedit and commit. As on web
  and the native backends, the marked text is part of the value: `on_change` hears each step, it
  draws underlined, `on_key_down` sees `KeyEvent::composing` while it is open, and keys leave it
  alone. The commit replaces it, and the whole conversion is one undo step. A click, an editing key
  or focus moving ends it, keeping its text. New on `render_wgpu::Host` for window shells:
  `ime_wanted`, `ime_cursor_area`, `ime_preedit` and `ime_commit`. Not reachable through winit:
  macOS spell check, Look Up and dictation.

- **A list row can grow downward from under the pointer: `VirtualizerHandle::hold_leading(key)`**
  (`runtime-shared` minor, `runtime-vocabulary` minor, `backend-web`, `backend-macos`,
  `backend-ios-mobile`, `backend-android-mobile`, `backend-linux`, `backend-windows`,
  `render-wgpu` minor; #2967). In a pinned end-anchored list (a chat), a row the reader expanded
  grew upward: the list kept its end still, so the row they pressed and everything above it moved
  up and away from the pointer. Call `hold_leading(key)` just before the change and that row's
  leading edge stays where it is until the reader scrolls (rule 7, `AnchorDriver::hold_in_place`):
  the rows below move down, nothing above moves, through every measure that follows. While it
  holds, arrivals don't pull the reader along; a change that leaves the list at its end (a
  collapse, or growth that still fits) ends it and pins the list again. Works in either
  `ListAnchor` mode on every backend with a virtualizer, and over a remote bundle
  (`HandleCall::HoldLeading`, handle-call level 6). Checks: runtime-shared's
  `regression_a_row_held_in_place_grows_downward_in_a_pinned_list` and its siblings, web's
  `regression_web_end_anchored_row_held_in_place_grows_downward`, render-wgpu's
  `regression_gpu_end_mode_row_held_in_place_grows_downward`, Android's
  `list_anchor_policy` tests, runtime-vocabulary's `the_handle_holds_a_row_in_place` and
  `a_virtualizer_hold_crosses_exactly_like_the_native_one`.

- **Tab moves focus between fields on the GPU host** (`render-wgpu` minor; #2876). Tab did nothing
  there. Tab and Shift+Tab now move focus to the next or previous enabled `text_input` / `text_area`
  in tree order, skipping fields under `pointer_events: none`, with an open overlay's fields after
  the page's, wrapping past either end. With nothing focused, Tab starts at the first field. A text
  input reached this way has its value selected, and a field below a scroll view's fold is scrolled
  into view (`on_scroll` hears it). A field's `on_key_down` returning `PreventDefault` for Tab keeps
  focus, and Control/Alt/Command+Tab are left to the app.

- **A GPU desktop app can take its own screenshot without getting in the way** (`host-winit`
  minor; #2985). `IDEALYST_SCREENSHOT=<path>` starts a check run: the app runs as usual, but its
  window is hidden and inactive and, on macOS, the app never activates (no Dock icon, no focus or
  keystrokes taken). After `IDEALYST_SCREENSHOT_DELAY_MS` (3000 by default) the host draws the
  tree offscreen at the window's size, writes the PNG and exits (0 written, 1 not, 2 for a
  malformed delay). Checks no longer need `screencapture` over a window popped in front.

- **A Robot test can drop files on a `FileDropZone`** (`file-picker`, `runtime-vocabulary`,
  `robot-test` minor; #2891). `file_picker.drop {test_id | element_id, files, phase?}` drags files
  onto the view, or onto its nearest ancestor with an `on_file_drop` handler, as an OS drag over its
  center would. With no `phase`, or `"drop"`, it delivers `Entered` and then `Dropped(files)`;
  `"enter"` and `"leave"` deliver that one phase, so a test can check the zone's `active` state. The
  files take `file_picker.queue`'s in-memory form, so `PickedFile::read_all` works on them, and it
  works on every backend, including iOS and Android, where no OS drag exists. Underneath,
  `Robot::file_drop(element, phase)` delivers a phase into the view's own scope-guarded handler.
  `robot-test` adds `app.file_picker().drop_files(test_id, paths)`.

- **Text can follow the OS text-size setting: `set_text_scaling`, `font_scale`, `text_scale()`**
  (`runtime-shared` minor, `runtime-vocabulary` minor, `runtime-core` minor; #2835, phase 1).
  The framework side of following Dynamic Type, Android's Font size, Windows' Text size and the
  browser's default font size. `set_text_scaling(TextScaling::follow().max(1.5))` sets how a world's
  text follows the setting (the default follows, with no floor and a 2× ceiling; `fixed()` ignores
  it); the `font_scale` style property (`FontScale::Max(m)`, `FontScale::Fixed`) tightens it for one
  text and can't loosen the app's ceiling; `text_scale()` and `text_scaling()` are the setting and
  the app's choice as signals, and `scaled_font_size(size, cap)` sizes text an app draws itself.
  Only text scales: `font_size`, with `line_height` and `letter_spacing` by the same ratio. A
  change restyles every mounted text with no rebuild. The vocabulary applies the effective size at
  its style apply seam through `runtime_shared::text_scale::scale_text_rules`, so native backends
  receive text at the size to draw; a backend reports its platform's setting, curve included, with
  `report_text_scale` (`StyleOps::scales_text_itself` opts a backend out,
  `StyleOps::unstyled_font_size` names its default size). The Robot's `set_text_scale {factor}`
  holds the setting, and `get_app_state` reports it. iOS and Android report their setting (see
  *Text follows the OS text size on iOS and Android* above); web, Windows, Linux and the GPU hosts
  don't report one yet. See [docs/accessibility.md](docs/accessibility.md#text-size).

- **An `Icon` turns, scales and mirrors itself, with a tween** (`idea-ui` minor; #2882). `Icon`
  takes `rotate` (degrees, clockwise), `scale`, `flip_x` and `flip_y`, each of which may be live:
  `Icon(data = CHEVRON_RIGHT, rotate = rx!(if open.get() { 90.0 } else { 0.0 }))` turns a disclosure
  chevron with no wrapper view or `AnimatedValue`. A change tweens over `transition_ms` (150 by
  default, ease-out; `0` jumps) and jumps under `reduce_motion()`. The transform is about the
  glyph's center and never moves layout. It lowers to the root slot's `transform` and
  `transform_transition`: it draws on every host, and tweens where the backend animates
  `transform_transition` (web, iOS, Android, macOS; Linux, Windows and the GPU engine jump, #3027).
  An icon without these props renders exactly as before.

- **idea-ui caps the OS text size where text sits in a fixed box** (`idea-ui` minor; #2835,
  phase 3). The slots whose text sits in a box of fixed height or a fixed grid carry a
  `font_scale` cap: `Avatar` initials `Fixed`; `Tabs` labels (and so idea-ui-nav's `TabBar`) and
  `Calendar` numerals and headings `Max(1.3)`; `Pagination`, `Tag`, `Chip`, `SegmentedControl`
  labels and `Table` cell, header and band text `Max(1.5)`. Restyle the slot to change one. A
  virtualized `Table` takes its row height from the cell line at the text size it mounts at.
  Every other component grows with its text.

- **An inline field for renaming in place** (`idea-ui` minor; #2879). `FieldAppearance::Inline`, on
  `Field` and `Textarea`: no padding, border or focus ring, Typography's line for the size's font
  (`Md` is `body`'s 22px), and the theme's control fill behind the text while focused, so swapping
  a title for the field moves nothing. A title in other type matches it through `styles` (`input`:
  font size, weight, line height). An adorned inline field (a ✓ after the name) is unpadded inside
  and out.

- **`Textarea` takes `on_key_down`** (`idea-ui` minor; #2922). The same prop as `Field`'s: it sees
  every key before the text area types it, with the caret in the event (`selection_start` /
  `selection_end`), so Up in an empty chat box can take back the last message. It runs before
  `on_submit`'s Enter check, which runs only for a key the handler returned `KeyOutcome::Default`
  for. The `text_area` primitive already delivered every key on each backend; only the component
  kept them to itself.

- **A small, solid sidebar count** (`idea-ui`, `idea-ui-layout` minor; #2981). `Tag` takes a
  `size` (`TagSize::Sm` / `Md`, default `Md`): `Sm` is a count's pill, caption type on a 16px line
  with no vertical inset, never narrower than it is tall, so one digit sits in a circle.
  `SidebarCount` gains `.variant(..)` and `.size(..)` for the tag at an open row's end:
  `SidebarCount::new(waiting, tone::Info).variant(variant::Solid).size(TagSize::Sm)`. Defaults are
  unchanged (Soft, Md); the icon rail's dot still takes only the tone.

- **`clipboard::html()` reads pasted HTML** (`clipboard` minor, `rich-text` patch; #2995). A
  synchronous read of the clipboard's `public.html`, for a rich-text field's paste: macOS
  `NSPasteboard`, iOS `UIPasteboard` (a string or UTF-8 data), `None` elsewhere (web and Android
  fields read the paste event's own HTML). The rich-text editor's macOS and iOS paste now read
  through it instead of carrying their own pasteboard code; what a paste inserts is unchanged.

- **The Robot sees inside markdown** (`runtime-vocabulary` minor, `mcp-server` minor, `markdown`
  minor; #2919). Markdown's handler builds host nodes directly, so `find_element` and
  `get_snapshot` saw none of a document's words and an E2E couldn't press a link in it. The handler
  now registers its tree: each block by its role (`Header`, `Text` for a paragraph,
  `List`/`ListItem`, `Table`/`ColumnHeader`/`Cell`, `Separator`, `Group`), each text node as a
  `Text` labelled with its words, and each link as a `Link` inside its text that `click` opens
  through `on_link`. The Robot gains an optional element `role` (in element and snapshot JSON
  when set, `Query::role`, `find_element`'s `role`), and `robot_ext::ExtensionElement`
  (`view()` / `text(..)` / `link(.., on_click)`, `.role(..)`, `.test_id(..)`, `.register(..)`)
  lets any scene-`Registry` extension register its nodes the same way. `markdown::register`,
  `defer` and `register_from_chunk` now also need `IntrospectionOps`, which every backend has.

- **The clipboard SDK reads pasted images and files** (`clipboard` minor; `host-winit`,
  `backend-ios-mobile` patch; #2992). `clipboard::files()` returns the clipboard's images and
  files as `DroppedFile`s (a copied file as its path, a copied image as its bytes; copied files
  win), and `has_files()` / `has_text()` tell what it holds without reading it (no "Allow Paste"
  prompt on iOS). They are synchronous, for a text field's paste hook. On macOS it reads
  `NSPasteboard` (file URLs, else `public.png`, else `public.tiff` re-encoded as PNG), on iOS
  `UIPasteboard` (file URLs, else PNG or JPEG data, else the `UIImage` as PNG); elsewhere it reads
  nothing. The GPU host's `on_paste` on macOS (`host-winit`) and the iOS fields' `paste:` now read
  through it instead of carrying their own pasteboard code, so every backend on an OS shares one
  implementation; what they deliver is unchanged. The crate now links AppKit on macOS, so its
  `NSPasteboard` reads run under `cargo test`.

- **`on_wheel` on the GPU host, with trackpad pinch and ctrl+wheel as zoom** (`render-api`,
  `render-wgpu`, `host-winit`, `host-web`, `runtime-shared` minor; `backend-web`, `backend-windows`,
  `runtime-vocabulary`, `zoom` patch; #2968). The GPU engine never installed a view's `on_wheel`,
  so the zoom SDK's `wheel_handler()` (and any wheel-driven canvas) heard nothing there, and a
  macOS trackpad pinch was dropped. A view's `on_wheel` now gets every wheel under the pointer as
  `WheelKind::Scroll`, deepest view first until one answers `consumed` (or `claim`), and a consumed
  wheel no longer scrolls the scroll view under it, as web's `preventDefault` stops the page. A
  trackpad pinch (winit `PinchGesture`) arrives as `WheelKind::Zoom` with `scale = 1 + delta`, and
  a rotation (`RotationGesture`) as `WheelKind::Rotate` in radians, clockwise positive: the same
  values the AppKit backend sends for `magnify:` / `rotateWithEvent:`. Ctrl+wheel is a
  `WheelKind::Zoom` and never scrolls, as in a browser; the browser GPU host (`host-web`) sends a
  browser's pinch, which reaches it as ctrl+wheel, the same way. `render-api` gains `GestureEvent`
  / `GestureKind` and `EventSink::gesture` (no-op default). `runtime-shared` gains
  `wheel::zoom_scale_from_wheel` with `ZOOM_PER_WHEEL_PX` / `MAX_ZOOM_WHEEL_PX`, the ctrl+wheel
  conversion web and Windows now share with the GPU engine (values unchanged).

- **Pasted images and files reach a text field's `on_paste`** (`runtime-shared`,
  `runtime-vocabulary`, `runtime-core`, `backend-web`, `web-glue`, `file-picker`, `idea-ui` minor;
  #2890). `text_input` and `text_area` (and idea-ui's `Field` and `Textarea`) take `on_paste`, which
  gets a `PasteEvent` whose `files` are the same `DroppedFile`s a file drop delivers;
  `file_picker::pasted_files(e)` turns them into `PickedFile`s, so a pasted screenshot uploads
  through the same path as a picked or dropped file. It runs only for a paste that carries an image
  or a file: a text-only paste never calls it, and a field without it pastes as before. Text in the
  same paste still inserts (`e.has_text()` says so) unless the handler calls `e.skip_text()`. An
  item with no file behind it arrives as `FileBytes` and becomes an in-memory `PickedFile`. Web reads
  `ClipboardEvent.clipboardData.files` in the field's `paste` event (`web-glue` gains
  `ClipboardEvent`). Backends gain `TextInputOps::set_text_input_paste_handler` (no-op default), and
  the remote codec carries it (`CODEC_VERSION` 26). See `docs/primitives.md`.

- **A pasted screenshot reaches `on_paste` on the macOS GPU host** (`render-api`, `render-wgpu`,
  `host-winit`, `runtime-shared` minor; #2890). Cmd+V in a GPU text field read only the clipboard's
  text. `render_api::Clipboard` gains `read_files` (default: none), the field's paste command hands
  its files to `on_paste` before the text, and `host-winit` reads macOS's `NSPasteboard`: copied
  files as paths, else `public.png`, else `public.tiff` re-encoded as PNG, an image named
  `image.png` as a browser names it. `runtime_shared::file_drop` gains `dropped_file_at` and
  `mime_for_path` (the extension table the native macOS drop now shares).

- **A pasted image reaches `on_paste` on iOS** (`backend-ios-mobile`, `runtime-shared` minor;
  #2890). `text_input` and `text_area` override `paste:` and read `UIPasteboard`: file URLs as
  paths, else the image's PNG or JPEG data, else the `UIImage` as PNG, then UIKit pastes the text
  unless the handler skipped it. A field with `on_paste` also offers Paste in the edit menu while
  the pasteboard holds only an image (a stock field greys it out). `runtime_shared::paste` gains the
  rules the native backends share: `clipboard_files` (copied files win over the image) and
  `offers_paste`.

- **A pasted image reaches `on_paste` on Android** (`backend-android-mobile` minor; #2890). A
  field's Paste (the menu, or a hardware Ctrl+V) reads the clip: each item whose content URI isn't
  text is read into memory at paste time, while the clip grants access, and named by its provider.
  The field then inserts only the clip's text, unless the handler skipped it. With no `on_paste`,
  the stock paste runs; it types an image's `content://` URI in as text, as before. An image
  inserted by a soft keyboard (`commitContent`) doesn't reach `on_paste`.

- **Read-only text can be selected and copied on the GPU host** (`render-wgpu` minor; #2876). A
  `text(selectable = true)`, or text under a `user_select: Text` / `All` style, takes a mouse drag,
  a double-click (word) and a triple-click (paragraph); the selection draws under the glyphs, and
  Cmd+C (Ctrl+C off Apple) copies it, Cmd+A widening it to the whole text. `user_select` inherits
  as in CSS, and the prop counts as the text's own `user-select: text`, as on web. One selection
  at a time, within one text.

- **Links in styled text and markdown open** (`runtime-shared`, `runtime-vocabulary`, `css`,
  `markdown`, `backend-web`, `backend-ssr`, `backend-macos`, `backend-ios-mobile`,
  `backend-android-mobile`, `backend-linux`, `backend-apple-core`, `render-wgpu`, `host-mock`
  minor; #2883). Markdown links rendered in the link colour but could not be opened on any host:
  the run dropped its URL, and web drew a `<span>`. A `TextRun` can now carry a link
  (`TextRun::new("docs").with_link(url)`), and every host renders it as a real link: an `<a href
  target=_blank rel=noopener>` on web and SSR (only a plain primary click goes to the app;
  middle-click, modified clicks and "copy link address" stay the browser's), and a pressable range
  with the pointing-hand cursor and the accessible link role on macOS, iOS, Android, GTK and the
  GPU host. Activating a link opens its target with `open_url` unless the app handles it:
  `styled_text(runs).on_link(handle(|target| …))` (also `text().on_link(…)` and `text(on_link =
  …)` in `ui!`) and `Markdown(on_link = …)` / `markdown(..).on_link(…)` take a `LinkHandler`
  returning `LinkAction::Handled` or `LinkAction::Open` (`#[non_exhaustive]`). Backends implement
  `TextOps::set_text_link_handler` (default: no-op, links stay inert). GTK gains styled text
  itself: a `GtkLabel` with one Pango attribute range per run, where it drew every run as plain
  text before. Known gaps: Windows has no styled text, so a link there is its plain words; a
  `selectable` styled text on iOS and Android keeps its links inert.

- **Send on Enter in a `Textarea`, and a return key on `text_area`** (`idea-ui` minor,
  `runtime-vocabulary` minor, `backend-ios-mobile` / `backend-android-mobile` minor; #2832).
  `Textarea` gains `on_submit: Option<Handler>`: when set, Enter (and Ctrl/Cmd+Enter) calls it and
  types no line break, Shift+Enter and Alt/Option+Enter start a new line, and an Enter that
  confirms an IME composition goes to the input method. It also gains `return_key: ReturnKey`
  (reactive). On a phone the soft keyboard keeps its newline key while it is `Default`; any other
  value (`ReturnKey::Send`) labels the key and makes it send too. With neither set, a `Textarea`
  behaves as before. Underneath, `text_area(..)` takes `.return_key(..)` / `.return_key_dyn(..)`
  (and `return_key = ..` in `ui!`) through the existing `update_text_input_return_key`: iOS labels
  the text view; Android clears the `IME_FLAG_NO_ENTER_ACTION` every multi-line field gets, so the
  labelled key shows and reports Enter (it types the line break when `on_key_down` lets it through).
  The remote codec's `TextArea` carries it (`CODEC_VERSION` 23).

- **Room for a reply box at the end of a `flat_list`** (`runtime-shared` minor,
  `runtime-vocabulary` minor, `runtime-macros-expand` minor, `mcp-catalog` minor, and a minor for
  each backend with a virtualizer: `backend-web`, `backend-ios-mobile`, `backend-android-mobile`,
  `backend-macos`, `backend-linux`, `backend-windows`, `render-wgpu`; #2866). An end-anchored chat
  whose reply box floats over its bottom edge had no way to keep its last message clear of the
  box. `flat_list` gains `content_inset_end` and `content_inset_start` (`impl IntoValue<f32>`, so a
  `Signal` can follow the box's height): empty scroll range after the last row and before the
  first. Rows scroll under it and the scrollbar runs the whole list. The anchor counts it, so an
  end-anchored list opens with its last row that far from the edge, stays pinned while the inset
  grows, and leaves a scrolled-up reader's rows where they are. Offsets count from the top of the
  start inset. New: `ContentInset` (`runtime_shared::primitives::virtualizer`) and
  `VirtualizerOps::set_virtualizer_content_inset` (default no-op). The `ui!` props and the catalog
  entry are `content_inset_start` / `content_inset_end`. Android draws it as a `RecyclerView` item
  decoration, iOS as `contentInset`, macOS as the flow layout's `sectionInset`, and the web shim
  in its spacer. The remote codec carries it (`CODEC_VERSION` 25).

- **A dialog that fills its height, for panes** (`idea-ui` minor, `idea-ui-layout` minor; #2889).
  `Dialog` gains `height: DialogHeight { Content, Fill }` (non-exhaustive) and `max_height:
  Option<f32>`. A `Fill` dialog's card is as tall as the window allows, up to `max_height`, and
  the whole screen on a phone; its body is not scrolled by the dialog and fills the height between
  head and foot, so a `SplitView` can sit in it with each pane scrolling itself. Underneath, idea-ui
  `Modal` gains `fill: bool` (the surface is its height cap tall) and `max_height: Option<f32>`
  (lowers a card's cap; sheets and the full screen ignore it).

- **Icon chevron and a plain appearance for `Collapsible`** (`idea-ui` minor; #2881). The chevron
  is lucide's chevron-right, turning 90° to point down while open (it was the text `›` / `⌄`).
  `appearance: CollapsibleAppearance { Card, Plain }` (non-exhaustive) on `Collapsible` and
  `Accordion`: `Plain` draws no surface, border or rule, with the header and body flush with the
  column. Tests that found the chevron as a text node find an `icon` now.

- **Disabled menu rows, and grouped action menus** (`idea-ui` minor, `idea-ui-layout` minor;
  #2880). `MenuItem` gains `disabled: Reactive<bool>`: the row dims, doesn't light under hover,
  focus or a dragged press, isn't picked by a press, drag-release or the keyboard, and reads as
  disabled to assistive tech. An `ActionMenu`, a `PageHeader`'s ⋮ and the phone's action sheet
  now draw a `disabled` or `busy` `Action` as a disabled row (only its press was guarded before),
  with a spinner at the end of a busy one, named by idea-ui's `loading` label. `Action::separator()`
  and `Action::section(label, items)` group a menu's verbs into rules and headed sections; where
  verbs are buttons (a wide header's actions, an `ActionBar`) a separator is skipped and a
  section's verbs stand in its place.

- **Desktop shells on the `idealyst` facade: `cargo run` without the CLI** (`idealyst` minor,
  `idealyst-macros` patch, `backend-apple-core` minor; #2865 slice 1). `idealyst::boot` gains
  `appkit`, `winit`, `gtk` and `win32`, selected by the facade's new `appkit` / `gpu` (macOS),
  `gtk` (Linux) and `win32` (Windows) features beside `terminal`. A shell counts only on the OS it
  runs on, so one manifest can select a shell per OS with `[target.'cfg(target_os = …)']`
  dependency blocks; `src/main.rs` stays `idealyst::entry!(my_app)`. Each opens a 1024×768 window
  titled with the manifest's app name (the Win32 shell also sets the app identity toasts need).
  Two shells active on one target now fail with a `compile_error!` naming the cause (the facade's
  manifest claimed this check before it existed). The CLI's generated macOS (AppKit and `--gpu`),
  Linux, Windows and terminal wrappers boot through the same functions, keeping only their dev
  wiring. On macOS an `asset!` file is read from the `.app` bundle, then from `<exe dir>/assets`
  and `<cwd>/assets` (`image_load_policy::asset_candidates`), the order Linux, Windows and the GPU
  renderer already used, so an unbundled `cargo run` shows its images. `examples/desktop-shells`
  runs every shell this way. See `docs/registration.md`.

- **`premint-dump` is published, with the whole dump as `premint_dump::run`** (`premint-dump`
  1.0.0, first release; #2865 slice 4). `run(register, app, out)` mounts the app at every literal
  route on `host-mock`, resolves lazy boundaries, writes the preminted CSS and exits;
  `crawl(register, app)` returns the CSS and the route counts instead. The CLI's generated dump
  crate is now that one call, and an app can premint without the CLI from its own
  `src/bin/premint-dump.rs` (`docs/styling.md`, "Preminted styles").

- **Text editing and selection in GPU text fields** (`render-wgpu` minor, `render-api` minor,
  `render-text` minor, `host-winit` minor, `ios-sim` / `android-sim` patch; #2861 phases 1 and
  2). A `text_input` or `text_area` on the GPU host had its caret pinned to the end and took only
  typing and Backspace. It now has a caret and a selection, and the keys a browser's field takes,
  with Command as the shortcut modifier on Apple platforms and Control elsewhere (the skin's
  platform): select all, copy, cut and paste, undo and redo (Cmd+Shift+Z; Ctrl+Y or
  Ctrl+Shift+Z elsewhere), arrows by character, Option+arrows (Ctrl+arrows elsewhere) by word,
  Cmd+arrows to the line's and the text's ends, Home/End (the text's ends on a Mac, the line's
  elsewhere, Ctrl+Home/End the text's), Delete, word and line deletion (Option/Ctrl+Backspace and
  Delete, Cmd+Backspace), up and down between a text area's lines, Shift with any of them to
  extend, and Enter typing a line break in a text area. Typing or pasting replaces the selection;
  a run of typing undoes as one step. A password field can't be copied or cut, and moves by word
  across its whole value. With the mouse: click to place the caret, drag to select, double-click
  for a word, triple-click for a line, Shift+click to extend; a double- or triple-click drag
  grows by words or lines. A finger places the caret. The selection draws in
  `Painter::text_selection_color()` (new, defaulted: the skin's accent, translucent) while the
  field is focused; the caret hides while text is selected, draws on its own line in a text
  area, and a single-line input scrolls to keep it in view. A field's `on_key_down` now runs on
  the GPU host (it was dropped), before the app's `on_key` listeners, and `PreventDefault` stops
  the edit, so Enter-to-send works from a field. Copy and paste go through the new
  `render_api::Clipboard`, which a window shell installs with `Host::set_clipboard`; host-winit
  installs the system clipboard (the `clipboard` SDK), and without one the engine keeps an
  in-process clipboard. Skins draw a field through the new `Painter::paint_text_field(&TextFieldPaint)`,
  which carries the caret's line and the selection; `paint_text_input` is deprecated, and the new
  method's default forwards to it, so a skin that overrides only the old one keeps its look (no
  selection, caret on the first line). `render_text::Buffer` gains `caret_at`, `hit`,
  `hit_line`, `line_at`, `line_range`, `line_count` and `selection_rects`. The Robot's `key` verb
  is `native` on the GPU host (`IntrospectionOps::native_key`), through `Host::key`, and its
  `ControlOrMeta` follows the skin's platform. `NodeKind::TextInput` / `TextArea` (the harness
  seam) carry `on_key_down` and `edit`. Not yet: selecting read-only text, IME composition, Tab
  focus traversal, and soft wrap in a GPU text area.

- **Fullscreen on Windows, GTK and the GPU host** (`backend-windows` minor, `backend-linux`
  minor, `render-wgpu` minor, `host-winit` minor). `set_fullscreen(true)` covers the monitor
  on Windows (a borderless window, restored to its old place after), calls
  `gtk::Window::fullscreen` on GTK, and goes borderless-fullscreen on host-winit, which hands
  the engine its setter through the new `Host::set_fullscreen_hook`. It did nothing on these
  hosts before.

- **A badge and a new icon for the app at run time** (`app-icon` new, `runtime-shared` minor,
  `host-appkit` minor, `host-win32` minor, `host-gtk` minor). `app_icon::set_badge(Some(Badge::Count(3)))`,
  or `use_badge(signal)` for a badge a component's scope owns, shows a badge on the app's icon:
  the dock badge on macOS (the AppKit host and the GPU host), a taskbar overlay the crate draws on
  Windows (`set_badge_image` replaces it), the home-screen count on iOS, and
  `navigator.setAppBadge` for an installed web app. `set_icon(Some(Icon::from_rgba(w, h, rgba)))`
  replaces the dock icon on macOS, the window and taskbar icon on Windows, and the favicon on
  the web. Every call does nothing where the platform can't, and `is_supported(Capability)` says
  so. Hosts now record the window they make, `runtime_shared::host::main_window()`, for chrome
  SDKs to reach. Design and later phases: `docs/proposals/desktop-chrome-sdk.md`.

- **`WebView` on iOS** (`webview` minor). The `webview` SDK mounts a `WKWebView` on iOS where it
  showed the "not supported" placeholder (#993). A `url` loads the page; markup in `url` is shown
  as a document; `on_load`, `on_error` and `on_message` fire; `post_message` reaches the page as a
  `message` event on `window`, and the page's `window.postMessage(text)` reaches `on_message`, as
  on web; `reload` reloads a page, or shows the markup again. `execute_js` returns its
  unsupported error on iOS: WebKit only runs scripts asynchronously. The WebKit code is shared in
  `src/apple.rs`, so a macOS leaf hosts the same view. Android still shows the placeholder.

- **`WebView` on the macOS GPU desktop host** (`webview` minor). On `--gpu` on macOS a `WebView`
  is now the iOS leaf's `WKWebView` (`src/apple.rs`), placed over the GPU surface through
  render-api's native views (#932): it follows its node's frame, is cut to its scrollers, and
  hides while a menu, dialog, drawer or sliding screen covers it. Same callbacks and ops as on
  iOS. The AppKit backend still shows the placeholder.

- **Native views over the GPU surface** (`render-api` minor, `render-wgpu` minor, `host-winit`
  minor). An SDK can now place a platform view (a web view) over the pixels the GPU backend
  draws: it registers a factory for its payload type with
  `render_api::native_view::register_native_view`, the window host sets the parent view and
  scale (`host-winit` does so on macOS), and the engine places the view at its node's frame
  after every frame, cut to its scrolling ancestors. The view hides while it is off screen or
  under a keyboard, sliding screen, overlay or drawer the engine painted, and is released with
  its node. Hosts that set no parent keep the placeholder.

- **A rich text editor can carry an accessible name** (`rich-text` minor, `host-mock` patch).
  `rich_text_editor(value, on_change).a11y_label("Notes")` names the editor for screen readers
  and robot lookups: `aria-label` on web, the text view's accessibility label on iOS, Android,
  macOS and Linux. It had none on any backend. host-mock now keeps a text area's
  accessibility bag, so `Harness::a11y_by_label` finds one.

- **A virtualized Table draws its rows as cards on a phone by itself** (`idea-ui` minor).
  `Table(cards_below = Some(Breakpoint::Sm), virtualized = Some(rows))` draws `TableCards`
  under that width and the grid from there up, from the same columns (placed by their
  `card` slot) and the same `VirtualRows`, and switches as the viewport crosses it.
  `card_presentation` picks framed cards or hairline lines; the card-only knobs are
  `VirtualRows::card_max_cells`, `cell_empty` and `cell_caption`. The table's `selection`,
  `scroller` and text `empty` carry over. An app no longer branches on the breakpoint itself.
  It needs `virtualized` (built `TableRow`s mount once), and an element prop
  (`header_slot`, `footer_slot`, an element `empty`) belongs beside the table, since a switch
  rebuilds the form: both are debug-build panics.

- **A plain-table row can highlight on hover without being clickable** (`idea-ui` minor).
  `TableRow(highlight_on_hover = true)` tints the row under the pointer as a clickable row is
  tinted, with no pointer cursor and no press: the plain-table twin of
  `VirtualRows::highlight_on_hover()`. A read-only table no longer has to pick the
  `row_hovered` axis by string through `table::map_cell_style`.

- **Pick an axis on a built style by its typed value** (`runtime-shared` minor, `idea-ui`
  patch). `StyleApplication::set_axis(TableRowHovered::On)` takes any `component_styles!`
  axis value and writes the same pair as `with("row_hovered", "on")`, so a renamed axis or
  arm fails to compile instead of silently matching nothing. idea-ui's table picks its own
  axes this way now.

- **A header verb can be a glyph at every width and show it is on** (`idea-ui-layout` minor).
  `Action::glyph()` draws a verb as its glyph alone (a ghost icon button named by its label) at
  every width: before the labelled verbs from 640 up, and first among the glyphs a phone keeps.
  `Action::selected(rx)` marks a toggle on: its glyph takes the icon button's selected fill, and
  in a menu or a phone's sheet its row carries a check. An `ActionBar` draws a glyph verb as
  its glyph too. For a panel toggle, a screen no longer has to switch the header on the
  breakpoint between `trailing` and kept verbs.

- **A split's side region can leave scrolling to its content, and its width can change**
  (`idea-ui-layout` minor). `SplitView(side_scrolls = false)` makes the side region (Nav's
  list, Detail's panel, an Inspector's pane) a plain column that its content fills, at every
  width, instead of a scroller: a `webview` or a chat log with its own scroller gets the pane's
  height. `scroller` and `on_scroll` are then left unset. `width` is now
  `Reactive<Option<f32>>`: a new width restyles the pane, beside the canvas and as a tablet's
  overlay, and remounts neither region. A `ui!` call passing `width = Some(…)` is unchanged; a
  hand-built `SplitViewProps` writes `width: Some(…).into()`.

- **An uncontrolled `text_input` keeps what is typed on the GPU backend** (`render-wgpu` patch).
  A field with no `value` kept only the last key ("abc" read back "c") and went on drawing its
  placeholder: typed keys and `TextInputHandle::insert_text` reported the edit to `on_change` but
  never stored it. The field now stores each edit before reporting it, as a native widget does;
  a controlled field is unchanged, since its pushed-back value overwrites the stored one.
  `insert_text` now also edits a `text_area`.

- **`keyboard_inset()` follows the system keyboard on the phone GPU shells** (`host-ios-gpu`
  patch, `host-android-gpu` patch). The shells reported the keyboard to the engine without
  scheduling a flush, so the staged `keyboard_inset()` write waited for whatever flushed next: on
  Android author code read the keyboard one move late, and on iOS it stayed "hidden". Layout
  avoidance was unaffected. Each report now schedules the flush, as the safe-area report does.

- **The phone GPU shells no longer block the main thread on the GPU device** (`host-ios-gpu`
  patch, `host-android-gpu` patch, `host-phone-policy` minor). The adapter and device were
  requested on the main thread inside the first layout or surface callback, and a cold Metal
  adapter request (the iOS Simulator's runs through the Mac's GPU) froze a launch for up to 19 s.
  Both shells now request them on a worker thread from startup, mount the app at once, and draw
  the first frame when the device arrives; teardown before then drops the late device, and a
  rotation or a background trip meanwhile is applied when it arrives. A Robot `screenshot` taken
  before the first frame waits for it. The hand-off is
  `host_phone_policy::device_request_policy`.

- **A tap on a focused field brings back a closed keyboard on the phone GPU shells**
  (`host-ios-gpu` patch, `host-android-gpu` patch, `host-phone-policy` minor). Both shells raise
  the system keyboard on every press that lands on the focused text input
  (`Host::input_press_count`), not only when focus changes, so a field whose keyboard the user
  closed (Android Back, the iPad's hide key) gets it back. On Android the re-raise only shows
  the IME (`RustGpuView.raiseKeyboard`), keeping a composition in progress. The shells reconcile
  the keyboard every frame, so a focus set from code or by the Robot raises it too, and focus
  moving to another input starts a new edit session for it. The decision is
  `host_phone_policy::ime_raise_policy::ImeRaise`, now keyed by the focused input.

- **`Host::input_press_count` tells a GPU shell a text input was pressed** (`render-wgpu` minor).
  It counts presses that land on a text input, the focused one included. A press on the input
  that already has focus changes nothing else a shell can see, so after the user dismissed the
  system keyboard (Android's Back) a tap on the field could not bring it back (#940). A shell
  compares the count with the one it last saw and raises the keyboard when it has grown.

- **`--ios --gpu` and `--android --gpu`: run an app on the GPU renderer on a phone**
  (`idealyst-cli` minor, `build-ios` minor, `build-android` minor, `run-ios` minor,
  `run-android` minor, `host-ios-gpu` minor, `host-android-gpu` minor). `idealyst dev --ios
  --gpu`, `dev --android --gpu`, `run ios --gpu` and `run android --gpu` build the app on
  `host-ios-gpu` / `host-android-gpu` with the platform's native skin. The generated wrapper
  (`build_ios::BuildOptions::gpu`, `build_android::BuildMode::Gpu`) keeps the native target's
  Swift / Kotlin glue and entry points, so links and the dev environment reach the app as
  before; it builds in its own wrapper directory. `dev` rebuilds and relaunches the app on
  each save (no hot reload). The new `robot` feature on each shell, on in a dev build, points
  the bridge at the registry the mount fills and answers `screenshot` by drawing the current
  tree offscreen. `run ios --device --gpu` and `--gpu` with `--runtime-server` are refused:
  the GPU renderer hasn't run on a physical iPhone, and the runtime-server client draws with
  the platform's widgets.

- **`idealyst dev --gpu`: run an app on the GPU renderer in a desktop window** (`idealyst-cli`
  minor, `build-macos` minor, `host-winit` minor, `render-wgpu` minor). `--gpu` is a modifier
  on a target: `dev --macos --gpu` (bare `dev --gpu` means the desktop you're on) and
  `run macos --gpu` build the app on `host-winit` with the macOS native skin
  (`build_macos::BuildMode::Gpu`). On the desktop it runs on macOS only for now; targets
  `--gpu` doesn't apply to are refused with the reason. There is no hot reload: `dev` rebuilds and restarts
  the app on each save (and on the panel's `r`), keeping the old app up until the new build
  succeeds. The Robot reaches it like the AppKit app: the new `render-wgpu/robot` feature points
  the bridge at the registry the mount fills, and `host-winit/robot` registers a live
  `screenshot` verb that draws a fresh frame offscreen (`render_wgpu::capture`, which the
  headless screenshotter now shares). `host_winit::on_main_loop_start` runs work once the window
  is up, as `host_gtk`'s and `host_appkit`'s do.

- **Whole app drawn by the GPU backend on iOS and Android** (new crates `host-ios-gpu`,
  `host-android-gpu`, `host-phone-policy`). On iOS, `host-ios-gpu` is the phone shell for the
  wgpu engine (`render-wgpu`): `run_in_view(root_view, skin, register, build)` puts one
  Metal-backed view over the host's root view and draws the app into it at the screen's native
  scale. A `CADisplayLink` drives frames and pauses when there's nothing to draw.
  Touches go to the engine's pointer input, one id per finger, so taps, presses and
  scroll-with-momentum work as on the phone simulator. The safe area is pushed on every change.
  Text comes from the system keyboard through `UIKeyInput`, which raises and lowers with input
  focus. Moving to the background stops drawing and cancels live touches. On Android,
  `host-android-gpu`'s `attach(env, context, root, skin, register, build)` does the same with a
  `SurfaceView` (`io.idealyst.gpu.RustGpuView`, shipped in the crate's `runtime/kotlin` and
  compiled into the APK by `idealyst build android`) over Vulkan, drawing from `Choreographer`:
  touches per pointer, the soft keyboard through an `InputConnection`, hardware keys, the
  window's bar and cutout insets as the safe area, and a surface rebuilt on return to the
  screen. `host-phone-policy` holds the rules both shells share (frame pacing, viewport, finger
  ids, keyboard edits, how much of the view the system keyboard covers). Both shells report
  that coverage to `Host::set_system_keyboard_height` with the keyboard's own timing (iOS
  `UIKeyboardWillChangeFrameNotification`, Android's IME insets animation), so
  `keyboard_avoiding_view` and `keyboard_inset()` follow the real keyboard; a hardware, hidden
  or floating keyboard covers nothing. On Android 11+ the window is laid out edge to edge,
  since only then do the bar and IME insets reach the view. Both shells are checked on a
  Simulator / emulator (iPhone 17, Pixel 7 API 34).
- **`Svg` draws on macOS and on the GPU backend** (`svg` minor, `backend-macos` minor,
  `mcp-catalog` patch). macOS mounted the "not supported" placeholder for `svg::SvgProps`; it now
  draws through the same Core Graphics painter as iOS, from a flipped `NSView` that redraws on
  resize and when the window moves between a 1× and a 2× display, with the same fills,
  gradients, strokes, opacity, clip paths, masks, embedded images and filters. The painter
  (`src/cg.rs`) is now plain Core Graphics shared by iOS and macOS. On the GPU backend
  (`render-wgpu`), enable the new `gpu` feature (`svg = { …, features = ["gpu"] }`): an `Svg` is
  one `image()` of its markup, drawn by the engine's resvg path at the surface's pixel scale, as
  on Windows. `backend-macos` gains `install_intrinsic_content_measure` and
  `intrinsic_content_size_changed`, the iOS backend's helpers for an external view with a
  natural size.

- **End-anchored lists for chats: `flat_list(..).anchor(ListAnchor::End)`** (`runtime-shared`,
  `runtime-vocabulary`, `runtime-macros-expand`, `mcp-catalog` minor; `backend-web`,
  `backend-ios-mobile`, `backend-android-mobile`, `backend-macos`, `backend-linux`,
  `backend-windows` minor; the remote wire codec moves to v21, so a remote host and its server
  update together). Index 0 stays the oldest item. The list opens at its end and stays pinned
  while items arrive, the last row grows or the viewport shrinks. Once the reader scrolls up, a
  prepended page or rows above being measured leave the rows in view where they are. Content
  shorter than the viewport sits at its end. The same rules run on every backend through
  `runtime_shared::primitives::virtualizer_anchor`. New on the builder, the glue and `ui!`:
  `anchor`, `on_start_reached` with `start_reached_threshold`, and `on_at_end(Fn(bool))`. New
  on `VirtualizerHandle`: `scroll_to_end()` and `is_at_end()`. Backends receive the settings
  through the defaulted `VirtualizerOps::configure_virtualizer_anchor`. Scroll coordinates
  stay start-relative. Linux's `flat_list` now has a handle (`scroll_to_index`,
  `scroll_offset`, `scroll_to` did nothing there before). The gpu engine's list does not scroll
  yet, so the anchor does not apply there. See `docs/primitives.md` ("Chat lists") and
  `docs/proposals/virtualizer-end-anchor.md`.

- **`net`'s WebSocket is a feature, `ws`** (`net` minor, `render-wgpu` patch). It is on by
  default, so nothing changes for existing users. A crate that only makes HTTP requests can
  depend on `net` with `default-features = false` and leave out `tungstenite` and its TLS stack.
  The GPU engine does: it fetches images and opens no WebSocket, so its dependency graph is 51
  crates smaller on iOS, 39 on Android and 14 on desktop.

- **The GPU backend draws form widgets on every skin** (`render-wgpu` minor, `ios-sim` and
  `android-sim` patch). The desktop and headless skins drew nothing for a text field, toggle,
  slider or spinner. `Painter`'s widget methods now default to `widgets::standard`, so a skin
  overrides only what it restyles. On the standard path a field's box (fill, border, radius)
  comes from its style like any view, with a default border, radius and padding merged under
  the author's style, and its text sits in the content box. A field takes its font size,
  family and weight from its style instead of a fixed 17px, and its height is its line plus
  padding and border (the 36px floor stays on skins that draw the whole field,
  `Painter::draws_widget_frames`). Fixed with it: text a skin staged for a field had no
  barrier, so the frame's last text was dropped and later texts layered over the wrong rects.

- **The Robot holds the app's dark mode, reduce-motion, focus and visibility** (`runtime-shared`,
  `runtime-vocabulary`, `robot-test`, `mcp-server` minor). New bridge verbs `get_app_state`,
  `set_appearance {color_scheme?, reduce_motion?}` and `set_app_state {focused?, visible?}` hold
  what the app sees over the platform's reports, and `null` releases a value. robot-test gains
  `set_color_scheme`, `set_reduce_motion`, `set_app_focused`, `set_app_visible` and `app_state()`,
  released after each test, and the MCP gains an `app_state` tool. The value is answered inside
  the app, the same on every backend, device and simulator: `color_scheme()`,
  `system_color_scheme()`, a theme that follows the system, `reduce_motion()`, `app_focused()` and
  `app_visible()` follow it, and the OS does not change (`runtime_shared::host::force_color_scheme`,
  `runtime_shared::app_state::set_overrides`).
- **Web pages resize and turn for the Robot** (`robot-relay`, `robot-test`, `idealyst-cli` minor).
  When a page refuses `set_viewport` or `set_orientation`, the relay asks the `idealyst test`
  runner to resize the browser, or, in an `idealyst dev --headless-client` session, resizes the
  tab itself over a DevTools session it keeps open, so the size holds through `load_url`. The MCP
  `viewport` tool and robot-test reach the same answerer.

- **A Flow can stand inside a dialog** (`idea-ui-layout` minor, `idea-ui` minor).
  `Flow(host = FlowHost::Dialog { title, on_close }, …)` inside
  `Dialog(frame = DialogFrame::Bare, …)` is the same walk as a screen's `Flow`, over the screen:
  the dialog's head row (the walk's title and its ✕) at the top, the step line ("Step 2 of 3 ·
  Shifts ▾", which opens the steps as a sheet) at every width, the step scrolling, and the
  flow's pinned `ActionBar`, which folds under the keyboard as at the foot of any `Flow`. Each
  screen of a walk returns its own `Flow`, so the title and verbs change with it and nothing is
  lifted into the dialog. `DialogFrame::Bare` draws only the surface and leaves the body
  unscrolled; `Framed` is the default and unchanged. A `Flow` with no `steps` draws no step line or
  list, for a walk's receipt or a hold in the same frame. Behind it, `Modal(scrolls = false)` lays
  `content` in the surface's column without the modal's scroller, for content that scrolls
  itself between its own pinned rows; the default, `true`, is unchanged. `layout-demo` shows it
  on its Check in screen.

- **A Flow's step list mutes the steps ahead and tags optional ones** (`idea-ui-layout` minor).
  The rows after the step on show draw their numbers and titles muted, and
  `FlowStep::new("Crew").optional()` draws an "Optional" tag on the step's row
  (`FlowLabels::optional` translates it). `FlowStep` and `FlowLabels` each gain a field, so a
  struct literal of either needs it; `FlowStep::new` and `FlowLabels::english()` are unchanged.

- **An Inspector split can swap its canvas and pane on a phone** (`idea-ui-layout` minor).
  `SplitView(mode = SplitMode::Inspector, phone = InspectorPhone::Swap, …)`: below `Sm` the
  canvas fills the split while `open` is false and the pane fills it while `open` is true, with
  ✕ when the split has an `on_close`. Neither region remounts when `open` flips. The tablet
  overlay and the pane beside the canvas from `Lg` are unchanged, and the default,
  `InspectorPhone::Dock`, keeps the pane docked under the canvas (at most 45% of the height,
  whatever `open` says). For a screen whose canvas and pane each need the whole phone, such as a
  document and every field it prints; it replaces mounting the pane a second time over the canvas.
  `layout-demo` shows it on its Document screen.

- **A dialog can take the whole phone screen** (`idea-ui` minor, `idea-ui-layout` minor).
  `ModalPresentation::FullScreen` fills the viewport with no scrim, no corner radius and no
  border; the safe-area insets are the surface's padding, the `header` sits at the top, the
  `footer` on the bottom edge, and `content` scrolls in all the height between. The keyboard
  shrinks it (a `Padding` avoider) rather than lifting it, so the header stays on screen and the
  footer sits on the keyboard. idea-ui-layout's `Dialog` takes `phone = DialogPhone::FullScreen`
  for it: below `Sm` the whole screen with the title, ✕ and back arrow at the top and the verbs at
  the foot, and from `Sm` the top-anchored card as before. The default, `DialogPhone::Sheet`,
  keeps the bottom sheet. For a long or multi-step form; `layout-demo` shows it on its Overlays
  screen ("Crew report").

- **`Table` has a spreadsheet-style current cell** (`idea-ui` minor, `table` minor).
  `Table(cells = Some(TableCells::new(current)))` makes a press select a body cell (a ring, no
  editor) and a second press, Enter, F2 or typing open the column's editor, typing replacing the
  value. The arrows, Tab / Shift-Tab and Home / End move the cell; while editing, Enter saves and
  moves down (or stays, `EnterMove::Stay`), Tab saves and moves right, and Escape cancels.
  Delete / Backspace and Space call the column's `on_clear` and `on_activate`. Editors are
  registered per column on `TableCells` and hand the table their save through `CellEdit::on_save`;
  a save that returns `false` keeps the editor open. An editor with a text field passes
  `CellEdit::field_keys()` as the field's `on_key_down`: on iOS and Android the focused field keeps
  Return from the app's key listener. The current cell is a
  `Signal<Option<CurrentCell>>` keyed by row and column id, so it survives a reload, and a cell
  moved to by the keyboard scrolls into view past the frozen header and columns. Works on the
  built and the virtualized table; the ring and editor layer are the new `cell_cursor` style slot.
  The `table` SDK's `TableBound::bind_viewport` hands out the scroller's visible box, which the
  built table measures the reveal against.

- **`rich-text`: a Markdown mode, edited as it shows** (`rich-text` minor). `.markdown()` makes the
  editor's value Markdown, drawn with its formatting and without its markup: bold is bold and its
  `**` are not shown, `- ` is a bullet, `# ` a heading, `> ` a quote bar, a task's `[ ]` a
  checkbox a press ticks. The value stays the text byte for byte; an edit changes only the bytes
  it touches, so Markdown the editor does not style passes through untouched. Formatting keys
  (Cmd/Ctrl+B, I, Shift+X, E, K), list and quote keys (Enter, Backspace, Tab), block shortcuts typed
  at a line's start, and a `Formatting` handle for an app's toolbar with the selection's `Format`.
  Pasted HTML becomes Markdown (`html::html_to_markdown`). New builder options `max_rows`,
  `autofocus`, `on_focus_change`. Drawn natively on the web, macOS, iOS, Android and Linux; elsewhere (Windows) the editor
  shows the Markdown as text. `RustStyleSpan` joins the Android runtime for it.


- **`rich_text_editor` has its own undo history** (`rich-text` minor). Cmd/Ctrl+Z, Shift+Cmd/Ctrl+Z
  and Ctrl+Y, and Undo and Redo from the browser's menus, step through a history the editor keeps
  in source terms. A step restores the text, its chips and the selection, and reports through
  `on_change`. Typing groups into words. A paste, a cut, a `replace_range` or a deleted chip is
  one step; so is a value the app writes. Before, undo was the native widget's, which recorded
  edits to the display text and went wrong after the editor's own redraws (a chip appearing, the
  app setting the value). The widget's undo is now off on macOS and GTK, and cleared at each
  redraw on iOS, where the shake and three-finger gestures can't be routed to the editor.
  `.bind_history(Ref<History>)` / `.on_history(..)` give `undo()`, `redo()`, reactive
  `can_undo()` / `can_redo()`, and `clear()` for loading a different document.

- **`rich-text`: editable text with inline objects** (`rich-text` 0.1.0, new; `backend-linux`,
  `backend-android-mobile` minor). `rich_text_editor(value, on_change).objects(|text| ..)` draws
  each `InlineObject` (a byte range of the text, a label and a `ChipStyle` with background, color,
  padding and radius) as a chip and edits it as one unit. The caret never lands inside a chip; the
  arrow keys step over it and Backspace or Delete remove all of it. A selection takes it whole,
  and copy and cut put the text it stands for on the clipboard. `on_object_press` reports a
  pressed chip. `.bind(..)` gives a `TextAreaHandle` in source byte ranges, so a typeahead works
  as on `text_area`. Each object is one U+FFFC in the native text view, drawn as the chip:
  `contenteditable` on web, `NSTextAttachment` on macOS and iOS, a `ReplacementSpan`
  (`RustChipSpan`) on Android, and a GTK child anchor on Linux. A Windows `EDIT` control
  cannot draw a chip, so Windows and the drawn backends show the plain text area with each
  chip's U+FFFC. The Linux text area now reads its buffer with child anchors included. Android's
  `RustEditText` reports chip taps and copies to the editor that installed it.

- **A text area's caret and selection** (`runtime-shared` minor, `runtime-vocabulary` minor,
  `backend-web`, `backend-macos`, `backend-ios-mobile`, `backend-android-mobile`, `backend-linux`,
  `backend-windows`, `host-win32`, `web-glue`, `codeblock` minor). `TextAreaHandle` gains
  `value()`, `selection()`, `set_selection(range)`, `replace_range(range, text)`, `caret_rect()`
  and `caret_anchor()`, and `text_area(..)` / `code_editor(..)` take `on_selection_change`. Every
  range is a byte range into the value, the index space of `str` and of `codeblock` decorations;
  the backends speak UTF-16 and the handle converts. `replace_range` is one edit through the
  change path, with the caret after the new text, and `caret_anchor()` opens an
  `anchored_overlay` at the caret: together, a typeahead. Remote components reach them at
  handle-call level 4 (an older app answers the trait defaults) and `CODEC_VERSION` 19.
  `AnchorTarget::from_fn` is public: an anchor for a point inside a node.

- **A virtualized `Table` moves columns by their headers** (`idea-ui` minor).
  `Table(on_column_reorder = …)` with `virtualized = Some(…)` no longer panics: dragging a movable
  column's header moves every mounted cell of the column with the pointer, slides the columns it
  passes aside, scrolls sideways near either edge of the scrolling columns, and calls
  `on_column_reorder(id, to)` on the drop, as on the built table. The held column stays mounted
  while held (`VirtualGridHandle::keep_col_mounted`); frozen and icon columns stay put.
- **A virtual grid can keep a column mounted** (`runtime-shared` minor, `runtime-vocabulary` minor,
  `backend-web`, `backend-macos`, `backend-ios-mobile`, `backend-android-mobile` minor,
  `host-mock`). `VirtualGridHandle::keep_col_mounted(Some(c))` keeps column `c`'s cells mounted in
  every mounted row, header included, however far the grid scrolls sideways — the column twin of
  `keep_row_mounted`, for a drag that starts in a column's header. `MountedWindow` gains
  `kept_col` and `keeping_col`. A bundle sends the call only to an app at handle-call level 3
  (`HANDLE_CALL_LEVEL`); an older app gets the trait default, a no-op.
- **Required props: an inline-props component can take a type with no `Default`**
  (`runtime-macros-expand` minor, `runtime-vocabulary` minor). `#[prop(required)]` on a parameter
  (`#[component] fn MemberRow(#[prop(required)] member: Member, …)`) stores it as `Option<T>`,
  hands the fn `T`, and lists it in the new `BuildElement::REQUIRED`. Every `ui!` / `jsx!` component
  call now carries `const _: () = __req::<Foo>(&[…]);`, so a call that leaves a required prop out is
  a compile error naming the prop and the component, under `cargo check` and rust-analyzer too. A
  required prop is static and takes no `default`; on a `#[props]` struct field the attribute is
  an error (use an `Option<T>` field). A prop type with no `Default` and neither attribute now
  gets an error that names both fixes instead of a bare `Member: Default` bound. The check adds
  about 78 characters of expansion per component call.

- **`idea_ui` re-exports `register_tone` and `registered_tones`** (`idea-ui` minor). An app that adds
  its own tone no longer needs a direct `idea-theme` dependency to register it:
  `idea_ui::register_tone(Brand)` at boot. `tone!`, `app_theme!` and `ToneRef` were already there.

- **The host's MCP server drives a dev session running in a devcontainer** (`idealyst-cli` minor,
  `dev-events` minor, `mcp-server` minor, `configure` minor). A session in a container registered
  only in the container's home, on random loopback ports, so `dev_session` `status`, `log`,
  `rebuild` and `wait` could not reach it. `control_port` and `events_port` in `dev.toml` pin its
  control endpoint and event stream; in a container they bind every interface and the session
  writes `<project>/.idealyst/dev-session.json`. The MCP server reads that file in its working
  directory and above, and in every relay-catalog directory, while the control port answers, and
  reports the session with host paths. `dev_session` `stop` refuses a container session (its pid
  is the container's). `idealyst configure devcontainer` forwards both ports.

- **Drag a table column's header to move the column** (`idea-ui` minor). `Table(on_column_reorder =
  Some(cb))`: the held column (header and body cells) follows the pointer above the others, which
  slide aside by its width, and the drop calls `cb(id, to)` with its new index among `columns`.
  With a mouse the drag starts once the pointer moves a few px, so a click still sorts; a finger
  holds first. Frozen columns and icon columns (the actions column) stay put and are never dropped
  past. Needs `columns`; a virtualized table refuses it.

- **`idealyst` is the one import and the one dependency for app code** (`idealyst` minor,
  `runtime-macros-expand` minor, `idealyst-cli`). `idealyst` re-exports `runtime_core::*` at its
  root, so an app writes `use idealyst::{component, signal, ui, Element, handle};`, and the
  registration seam's types are `idealyst::scene::{Host, Registry}`. An app's `Cargo.toml` can name
  `idealyst` alone: the framework macros read the crate's manifest and, when it depends on
  `idealyst` but not on `runtime-vocabulary`, root their output at `::idealyst::__private` instead
  of `::runtime_vocabulary`. Nothing existing changes: a crate that lists the runtime crates (every
  app so far, the framework's crates, idea-ui, the SDKs) keeps the paths it had, and its
  `runtime_core::` imports keep working. `idealyst new` now scaffolds the one-dependency form.
  The vocabulary paths app code names outside `ui!` come through too: `idealyst::{caps, prims,
  style_attach, escape_dismiss, builders, robot, robot_fn}`, the `portal` / `overlay` /
  `anchored_overlay` builders and the `robot_only!` / `robot_select!` macros; and `idealyst`
  forwards the `strict-docs`, `remote` and `remote-inline` features, so an app turns them on
  without naming `runtime-macros` or `runtime-vocabulary`. idea-ui and the other SDKs stay
  separate dependencies.
- **A virtualized table takes hover, per-column styles, header content and folded rows**
  (`idea-ui` minor). `VirtualRows` gains `highlight_on_hover()` (the row hover tint without
  `on_row_click`), `hovered_row(signal)` (the app's signal holds the row under the pointer, for a
  ⋯ shown on row hover), `column_styles(|col| …)` (a column's `body_cell` / `cell_inner`
  overrides, so a value can span its cell), `header_cell(|col| …)` (a column header's own content,
  such as a + over the actions column) and `hidden(|i| …)` (rows folded in place: no height, no
  change to the row count or identities, so a fold is a signal write). `hidden` refuses
  `on_reorder`. `TableDensity::Dense` gives rows tighter than `Compact` (about 32px for one line),
  on every table.

- **A header verb can open a menu of verbs** (`idea-ui-layout` minor). `Action::menu(label,
  items)` is a verb whose press opens `items` instead of running one handler:
  `Action::menu("Add", vec![Action::new("Unit", …), Action::new("Type", …)]).icon(PLUS).primary()`.
  Wherever a verb is drawn as a button (a `PageHeader`'s verbs and primary, including a phone's
  glyph, an `ActionBar`, a `ListStates` blank action) it opens the items anchored under it, as an
  action sheet below `Sm`, on press-down with a fine pointer. Folded into a menu (a phone header's
  ⋮, an `ActionMenu`), its items stand in its place. `Action::items()` reads them.

- **A ⋮ menu opens as the pointer goes down** (`idea-ui` minor, `idea-ui-layout` minor).
  `IconButton` takes `activation`, as `Button` does: `PressActivation::Down` fires `on_click` as
  the primary pointer goes down. `ActionMenu`'s trigger uses it where the primary pointer is a
  mouse, trackpad or pen, so a person can press the ⋮, drag to an entry and release on it in one
  motion; with a finger it keeps opening on release, so a scroll that starts on the ⋮ does not
  open it. `ActionMenu(activation = Some(…))` chooses either everywhere.

- **`handle(…)` and the `Handler` type** (`runtime-vocabulary` minor, `runtime-world` minor,
  `runtime-shared` minor, `runtime-macros-expand` patch). `handle(move || …)`, called in a
  component body, makes an event handler that may create reactive state: it remembers the
  component, and what the handler creates belongs to that component, freed when it unmounts. So a
  handler can build a list whose items each keep their own signal. `Handler` (`Handler`,
  `Handler<dyn Fn(String)>`, …) is an alias of `Rc<dyn Fn…>` for declaring handler props; existing
  `Rc<dyn Fn…>` props accept `handle(…)` unchanged, and the props macros leave `Handler` props
  unwrapped. A `Handler` also goes where a primitive takes a closure action
  (`button(on_click = …)`). Cost, against `Rc::new`, under the shipped profiles: about 25 ns (web)
  / 12 ns (native) more per handler made, shared per component, and 50 ns / 12 ns more per call.
  The kernel gains `WorldRef` (re-enter a world later) and `collector_id()` (which collection is
  innermost), which cost nothing measurable on ordinary builds.
- **`create-in-handler` lint** (`lint`, an error by default). Flags reactive state created
  (`signal()`, `memo()`, `Signal::new()`, …) in an event handler not made with `handle(…)`, and
  effects, `watch` and context (`provide` / `inject`) in any handler: an `on_*` prop in `ui!`, an
  `on_*` builder method or struct field, a local handed to one of those by name, or an `on_key` /
  `on_pointer` listener. It follows same-file fns, methods and associated fns (`draft.pick()` →
  `OptionDraft::new()` → `signal()`). Its fix is `handle(…)`. State made inside `unscope(…)` /
  `world_local(…)` is app-lifetime on purpose and is not flagged.
- **Creating state outside a build names the call and the fix** (`runtime-world`). The panic is
  now `idealyst[created-outside-build] signal() called outside World::enter: …` (or `effect()`,
  `provide()`, `inject()`), explaining that this is usually a call in an event handler and that
  `handle(…)` is the fix. Before, `inject()` and `provide()` reported themselves as
  `signal()/effect()`, and nothing said what to change.
- **The Robot relay catalog** (`mcp-server` minor, `idealyst-cli` minor). `list_apps` reads
  `~/.idealyst/relays.toml`, one `[[relay]]` per devcontainer app (`app`, `dir`, `port`), and
  lists every live relay in it to every session on the host, with `dir` as its `project_root`.
  It covers what `robot.json` in the MCP's working directory or above cannot: an app in a
  workspace member below the root (`idealyst dev crates/app`), and other projects' container
  apps. See `docs/devcontainer.md`.

- **Named time zones** (`datetime` minor). `Zone::named("Europe/Paris")` and
  `zone_offset_at(name, at)` give any IANA zone's UTC offset at any instant, past rules and
  today's carried forward, from the platform's own zone database, so an app bundles no zone data
  and follows the system's updates: `Intl` on the web, `CFTimeZone` on Apple, the system `tzdata`
  on Android, TZif files on Linux, ICU on Windows 10 1903 and later. `Zone::to_chrono` (with
  `chrono`) stands in for `chrono_tz`. A name is checked the same way on every platform before
  the platform sees it; past that, aliases and case spellings depend on the platform's database.

- **`idealyst clean` works across projects, and covers isolated sessions** (`idealyst-cli` minor,
  `build-ios` minor). `clean --builds` lists every target dir the CLI has built into on the
  machine with its size, how long it has been idle and what built it; `clean --older-than <DAYS>`
  and `clean --budget <GB>` remove the least recently used of them now (`--dry-run` reports
  only). `clean`, `clean --deep` and `clean --stale` also reach the copies `idealyst dev
  --isolated <key>` and `idealyst test` keep under `target/isolated/<key>/`, which they never
  looked at (CrewForge: 30 GB under one key). The list is `build_ios::build_dirs`.

- **Remote push: the `push` server crate, and push on web, Apple and Android** (`push` and
  `notifications-fcm` new at 0.1.0, `notifications` minor, `build-ios` minor, `run-ios` minor,
  `run-android` minor). `push::Pusher` sends a
  `PushMessage` (title, body, id, payload, buttons, priority) to a device's token over Web Push
  (RFC 8030/8291/8292), APNs (`.p8` key) or FCM HTTP v1 (service account), and reports a token the
  device no longer holds as `PushError::Gone`. On the device, `notifications::configure_push`
  takes the web VAPID public key, `push_token()` now returns the browser's `PushSubscription`
  (web) or the APNs device token (iOS, macOS) instead of `NotSupported`, and
  `register_push_actions` registers the button sets a push may carry for Apple, which shows a
  push's buttons only from a set registered beforehand. A push is shown like a local notification
  and its response reaches `on_response` with its id and payload; on web the service worker's new
  `push` handler shows it. A new `push` capability, declared by the app, signs the iOS
  `aps-environment` entitlement into device builds, and simulator builds with entitlements are
  now signed locally with them. On Android, the new `notifications-fcm` crate (0.1.0) brings
  Firebase messaging: with it `push_token()` returns the FCM token, and its messaging service
  posts each push through the same builder as a local post; the app fills in four Firebase
  strings from `google-services.json`. Without it `push_token()` stays `NotSupported`. The
  Android build now merges the children of a component several libraries declare (`run-android`
  minor), as Gradle does: Firebase's discovery service carries one registrar per library. See
  the `notifications` README's "Remote push", and the `push` and `notifications-fcm` READMEs.

- **`svg` draws blur filters on iOS and Android** (`svg` minor). A filter made of
  `feGaussianBlur`, `feOffset`, `feMerge`, `feFlood`, `feComposite` (`in` / `over`) and
  `feDropShadow`, which covers a glow (a blurred copy merged under the source) and a drop shadow,
  now draws on the native vector renderer instead of rendering the group unfiltered, so a logo's
  glow no longer vanishes there while resvg (a splash, `image()`) draws it. The filter region
  (default -10% / 120% of the bounding box) and `stdDeviation` scale with the drawing's transform
  as in resvg; the sharp source stays vector, and the blurred layers are rasterized at the screen's
  density and blurred with the SVG-specified blur, in linearRGB by default. Every other primitive
  (`feColorMatrix`, `feBlend`, `feMorphology`, lighting, …), a primitive subregion, or two filters
  on one element still render unfiltered; the crate README lists exactly what is drawn.
  `examples/svg-filters` draws each case next to resvg's rendering.

- **`IDEALYST_CHROME_ARGS` adds arguments to the headless Chromium the CLI launches**
  (`idealyst-cli`). Both `idealyst dev`'s headless web client and `idealyst test --web` append
  them after their own flags. Whitespace separates arguments, single or double quotes keep spaces
  inside one (`IDEALYST_CHROME_ARGS='--lang=fr --user-agent="My Agent"'`), there are no backslash
  escapes, an unclosed quote is an error, and an empty value adds nothing.

- **An email can carry extra headers** (`email` minor). `Email` has a new public field, `headers`;
  a struct literal that names every field by hand needs it added, while `..Default::default()` and
  the builder are unaffected.
  `Email::header(name, value)` adds a message header, such as the RFC 8058 one-click unsubscribe
  pair (`List-Unsubscribe`, `List-Unsubscribe-Post: List-Unsubscribe=One-Click`) Gmail and Yahoo
  require of bulk senders. The memory provider keeps them on each captured message
  (`Email::header_value`), and SES sends them in the simple message's `Headers` list; a message
  without headers sends as before. `email::send` refuses a header with a CR or LF (or any other
  byte outside printable ASCII) in its name or value, one over the length limits, and one the crate
  or SES sets itself (`From`, `To`, `Subject`, `Content-Type`, `MIME-Version`, …; see
  `email::RESERVED_HEADERS`). The `ses` feature needs `aws-sdk-sesv2` 1.123 or later.

- **A swap navigator can keep a back history** (`runtime-vocabulary` minor, `swap-navigator`
  minor, `runtime-shared` minor). `swap_navigator(..).back_history(true)` (`SwapBuilder::back_history`)
  remembers the screen each selection leaves, and Back returns to it: Android's Back button and
  gesture, Cmd+[ on macOS, Alt+Left on Windows and Linux, the Browser Back key and a mouse's back
  button there, `NavHandle::pop` and `SwapNav::back` / `SwapContext::back`. With nothing behind,
  Back passes on as before. Off by default, so tab bars keep their behaviour. `can_go_back` (on
  `SwapNav`, `SwapContext` and the robot's navigator snapshot, whose stack is the history) follows
  it. On web the browser's Back already walks the selections (URL sync pushes an entry for each),
  and the history follows the browser: a popstate onto the previous screen is that step back; an
  in-app back replaces the URL instead of pushing one. `system_back::add_navigator_handler` and
  `dispatch_navigators` are the substrate for any navigator.

- **A header verb can stay on a phone** (`idea-ui-layout` minor). `Action::keep_on_phone()` keeps
  a verb in a phone `PageHeader`'s row as its glyph, before the primary (`Search  (+)  ⋮`),
  instead of folding it into the ⋮. It needs an `icon` (without one it folds as before), and a
  header keeps at most `HEADER_MAX_KEPT_ON_PHONE` (1) so the title keeps room; the rest fold.
  Wide headers are unchanged. `HEADER_MAX_ACTIONS` is now exported from the crate root too.

- **A portal can stack above every other overlay** (`runtime-shared` minor, `runtime-vocabulary`
  minor; `backend-windows`, `backend-linux` and `render-wgpu` patch). `PortalLayer::Topmost` on
  `portal()`, `overlay()` and `anchored_overlay()` (`.layer(…)`) gives the portal's root
  `z_index: TOPMOST_PORTAL_Z`, so it stays above every normal portal, including ones mounted after
  it; topmost portals among themselves keep mount order. Every backend orders portal roots by
  `z_index`, then mount order (`portal_paint_order` is the shared rule): web by `z-index`, iOS and
  macOS by `zPosition` and the window-subview reorder, Android by `translationZ` among the decor
  view's children, and Windows and GTK now sort their portal roots the same way. The GPU renderer
  paints its portals in that order; its pointer hit-test still walks the tree, as it always has
  for portals, so there a later overlay still takes a press over a topmost one.

- **`splash_dismissed()` says when the launch screen gave way to the app** (`runtime-shared`
  minor, `runtime-vocabulary` minor, `backend-ios-mobile` minor, `backend-android-mobile` minor).
  A `ReadSignal<bool>` beside `app_focused()` that turns `true` once the app's first frame is on
  screen and never goes back. On iOS it flips on the display-link tick after the first one that
  finds the host view in a visible window; on Android right after the root view's first draw,
  which is when the system splash (API 31+ `SplashScreen`, the theme's `windowBackground` below)
  goes. Web, desktop, SSR, GPU, terminal and the runtime-server sidecar have it `true` from the
  start. A loading screen that continues the launch screen times its hold and animation from it,
  where `app_focused()` could flip while the launch screen was still up. Backends report it with
  `runtime_shared::app_state::report_splash_dismissed`.

- **`open_url_in_place(url)` leaves the app in its own tab** (`runtime-shared` minor,
  `runtime-vocabulary` minor, `web-glue` minor, `backend-web` minor, `robot-test` minor,
  `mcp-catalog` minor). On web the app's tab navigates to the URL (`location.assign`), so a hosted
  checkout, billing portal or sign-in page sends the person back to the app in the same tab instead
  of leaving them with two copies of it. On every native backend it does what `open_url` does (the
  system browser or handler). It rides a new optional `AppEnvOps::url_in_place_opener`; a backend
  that leaves it at the default gets its `url_opener`. While a test captures URLs it is recorded
  like `open_url`, and the new robot function `urls.opened_in_place` (`App::opened_urls_in_place()`)
  lists the in-place ones. `web-glue` gains `Location::assign`. Under runtime-server it is a no-op,
  as `open_url` is there.

- **Native pull-to-refresh around any scrolling child** (`pull-refresh` new crate;
  `backend-android-mobile` minor). `Refreshable(refreshing = loading, on_refresh = reload,
  tint = …) { flat_list(…) }` gives the scroll view its child renders the platform's own control:
  a `UIRefreshControl` on the first vertical `UIScrollView` in the child's tree on iOS, androidx
  `SwipeRefreshLayout` around the child on Android. Every other backend renders the child
  unchanged. The wrapper takes no part in layout, so the child lays out as it would unwrapped.
  Set `refreshing` true in `on_refresh` and false when done; a pull the app leaves at false ends
  the spinner at once. Install with `pull_refresh::register`. The SDK declares
  `androidx.swiperefreshlayout` itself. `AndroidBackend::register_contents_view` is the new SDK
  helper behind it: it registers an SDK-built `ViewGroup` as a layout-transparent node, as
  `create_anchor` does for its own.

- **Notification actions, replies and responses on every platform** (`notifications` major).
  `Action::new(id, title)` adds a button, with `.text_input(...)` for a reply field,
  `.opens_app(false)` to handle it without opening the app, `.destructive()` and
  `.requires_unlock()`. `on_response` hears every tap, action, reply and dismissal as a
  `NotificationResponse`, including the tap that launched the app; call `init()` (or `on_response`)
  at boot, before the first screen mounts. `Notification` also takes `.priority(...)`,
  `.sound(...)`, `.group(...)`, `.image(...)`, and `.alert_once()`, which updates a still-shown
  notification with that id without a banner or sound. Per-platform hooks (`.apple`, `.android`,
  `.windows`, `.linux`, `.web`) hand over the platform's own notification object before it is
  posted. The words for each priority come from `set_labels`. On web, notifications go through
  the app's service worker: buttons, dismissals and clicks with no tab open are delivered. The
  README's tables say what each platform does with each field.

- **`return_key` on `text_input` and `Field`** (`runtime-shared`, `runtime-vocabulary`, `idea-ui`
  minor; `backend-web`, `backend-ios-mobile`, `backend-android-mobile`, `backend-ssr`, the dev wire).
  `ReturnKey::Next | Go | Done | Send | Search` labels the soft keyboard's return key: web
  `enterkeyhint`, iOS `returnKeyType`, Android `imeOptions`. It is a label only, so pressing the key
  still reaches `on_key_down` as Enter. Static or reactive. Wire PROTOCOL_VERSION 30, remote
  CODEC_VERSION 17.
- **An app theme's own tokens install with it** (`idea-theme` minor). New
  `IdeaTheme::extension_tokens`, which `app_theme!` fills in from its tones' `tokens = [...]`.
  Installing the theme registers them, and swapping themes swaps their values. Before this, a
  custom token never reached the registry and its sheets drew the fallback.
- **iOS SDKs can ship Swift** (`run-ios`, `idealyst-cli`). `runtime_swift = [...]` in
  `[package.metadata.idealyst.ios]` compiles the files into the app in the simulator and device
  builds, so an SDK can reach a Swift-only API (StoreKit 2) through `@_cdecl` functions. See
  `crates/sdk/README.md`.
- **Android library manifests are merged** (`run-android`, `idealyst-cli`). A Maven library an SDK
  declares beyond the pinned set brings the permissions, `<queries>` and components its own
  `AndroidManifest.xml` declares, as Gradle's merger would. See `docs/android-packaging.md`.
- **`#[sse]` streams send a keep-alive** (`server` minor). A quiet stream writes a `:` comment every
  15 seconds (`SSE_KEEP_ALIVE`), so CloudFront and load balancers don't close it as idle.

- **`runtime_core::mark_overlay()`** (`runtime-vocabulary` minor). An overlay component built
  from primitives calls it in its body to keep replies owed to controls inside it, as idea-ui's
  overlays do.

- **Teardown brackets in the kernel** (`runtime-world` minor). `teardown(f)` drops what `f`
  drops as one teardown, freeing the signals when it ends; `retain_teardown()` keeps them until its
  handles drop; `teardown_epoch()` and `on_teardown_end(f)` let code see a teardown as a whole.
  `runtime-scene` (minor) runs every `if`/`match` swap as one, and adds `enclosing_region()`,
  `isolated(f)` and `RegionAlive`, the liveness of the region a build runs in.

- **`ActionBar(phone = PhoneActions::Row)`** (`idea-ui-layout` minor). A phone's verbs stay on
  one line, the primary last with twice the width of each other, for a walk's Back / Skip / Next.
  `PhoneActions::Stacked` (the default) keeps them full width and stacked. From `Sm` both are the
  same right-aligned row. Rule `action-bar`.

- **`idealyst dev --no-server` / `--server-url <URL>`** (`idealyst-cli` minor). The project's server
  already runs elsewhere: it is not built or started, and apps get its address. Native targets only.

- **Location with nobody at the device** (`device-admin` minor, `build-ios` minor). `device_admin`
  has `set_location_enabled` / `is_location_enabled` (device owner, API 30) and
  `permission::ACCESS_FINE_LOCATION`, `ACCESS_COARSE_LOCATION` and `ACCESS_BACKGROUND_LOCATION`.
  The `location_background` capability, declared by the app in its own
  `[package.metadata.idealyst]`, adds Android's background permission and iOS's "Always" usage
  string; `location` alone adds neither.

- **`location::watch` works on Android** (`location`). It never fired.

- **Shortcuts can tell when keys are typing: `text_entry_focused()`** (`runtime-shared` minor,
  `runtime-vocabulary` minor). An app-wide `on_key` listener sees keys typed into fields too,
  and nothing said where focus was, so a shortcut on a bare key (`T` for a new task) fired while
  typing unless every screen wired each of its fields' focus by hand. `text_entry_focused()`
  (`runtime_core::text_entry_focused`) is `true` while a `text_input` or `text_area` holds
  keyboard focus. Every field reports with no opt-in (a `text_input` through its focus notifier,
  a `text_area` through the focus-within channel on its own node, registered by
  `register_builtins` as the new `register_text_area_with_focus`), and a field unmounted while
  focused releases its claim. `TextEntryFocus` lets an editor not built on those primitives
  report its own focus. See `docs/keyboard-input.md`.

- **`keep-awake`: keep the display on while the app needs it** (`keep-awake` new, `mcp-catalog`
  patch). An app had no way to stop the screen dimming and sleeping. `keep_screen_on()` is a
  counted guard; `use_keep_screen_on(on)` holds while `on` is true and the calling component is
  mounted. A hold applies only while the app is on screen, outlives an Android Activity
  recreation, and needs no permission. Android, iOS, macOS, Windows, Linux and web;
  `is_supported()` is `false` elsewhere.

- **`device-admin`: wake the screen, hear it turn on and off, and set the screen's system settings**
  (`device-admin` minor). `wake_screen()` turns a sleeping device's screen on from the background
  with whatever was in front left there (a kiosk stays in lock task); `is_screen_on()`;
  `Event::ScreenOn` / `Event::ScreenOff`, once per change. `set_system_setting(key, value)` for
  the three keys Android allows a device owner (`setting::SCREEN_OFF_TIMEOUT`,
  `SCREEN_BRIGHTNESS`, `SCREEN_BRIGHTNESS_MODE`), and `system_setting(key)` to read one so it can
  be put back.

- **A password field need not blank a screen share on Android 15+** (`runtime-shared` minor,
  `runtime-vocabulary` minor, `runtime-macros-expand` minor, `idea-ui` minor,
  `backend-android-mobile` minor, `build-ios` minor, `run-android` minor, `wire` major,
  `dev-server`, `dev-client`). Android counts every password field as sensitive, and a window
  holding one is black in any other app's capture. `content_sensitivity = "not_sensitive"` in
  `[package.metadata.idealyst.app.android]` turns that off for the app's fields;
  `text_input(content_sensitivity = ContentSensitivity::NotSensitive)` and `Field`'s prop do it
  for one. The default leaves Android's rule. Wire `PROTOCOL_VERSION` 29, remote `CODEC_VERSION`
  16.

- **The words components and SDKs draw themselves can be translated** (`idea-ui` minor,
  `idea-ui-layout` minor, `camera` minor, `microphone` minor, `file-picker` minor). A `Dialog`'s ✕
  was always "Close" and a `ToolbarSearch` always said "Search", with no way to change either from
  the app; the same held for about thirty other words. Each crate now reads a labels set that is
  English until the app installs its own, once at boot:
  - `idea_ui::install_ui_labels(UiLabels)`: an autocomplete's "Clear", "Show options", "No
    results", "Loading…"; a date picker's "Select date" and Clear; "Invalid date" / "Invalid time";
    the pager's "Previous page" / "Next page", "Rows" and count ("of 312 projects", now
    `UiLabels::pager_count`); a table's "Select all rows" / "Select row", the card list's "3
    selected", a group toggle's "Expand Drilling". `UiLabels::date` is the default of every date
    component's `labels`, and what `format_date` / `parse_date` read.
  - `idea_ui_layout::install_layout_labels(LayoutLabels)`: "Close" and "Back" on `Dialog`,
    `DrillSheet`, `SplitView` and `PageHeader`; `ToolbarSearch`'s "Search" and "Clear search";
    `SidebarToggle`'s "Menu" / "Collapse sidebar" / "Expand sidebar"; `ActionMenu`'s "More
    actions"; `ListStates`' and `Blank`'s default lines; `Flow`'s "Step 2 of 5" (`FlowLabels`
    gains `english()`, and its `Default` is the installed one).
  - `camera::install_camera_labels`, `microphone::install_mic_labels`: the names given a device
    the platform leaves unnamed ("Back camera", "Built-in microphone").
    `file_picker::install_picker_labels`: the Linux portal's title and the Windows and Linux filter
    names ("Images", "All files").

  A prop that names the same thing on one instance still wins. The sets are read when a component
  builds; after a language switch, install the new sets and rebuild what shows them. The English
  constants (`SELECT_ALL_NAME`, `PREVIOUS_PAGE_LABEL`, `AUTOCOMPLETE_CLEAR_LABEL`, …) stay, as the
  English defaults. See the `i18n` guide.

- **A test keeps the app in front when it opens a URL** (`runtime-shared` minor, `runtime-vocabulary`
  minor, `robot-test` minor, `robot-relay` minor). New robot functions `urls.capture {on}`,
  `urls.opened` and `urls.clear`: while capturing, `open_url` records the URL instead of handing it
  to the system. The `#[idea_test]` harness turns it on and clears it before each test, and
  `App::opened_urls()` / `App::wait_opened_url(substring)` assert on it. A native app also tells the
  relay when it goes to the background, and a timeout on such an app says "the app is in the
  background" where it said "busy or hung". CrewForge's iOS critical run froze halfway: a form test
  opened a generated PDF, iOS handed it to Safari and suspended the app, and every later call timed
  out as if the app were hung in its layout pass. An MCP session does not capture.

- **`TableCards(content_sized = true)` for a short list inside a scrolling page** (`idea-ui`
  minor). `TableCards` is a windowed list that takes its height from a bounded parent; inside a
  page that scrolls as a whole there is none, and on iOS the list resolved 0 tall and drew no rows
  (`virtualizer-collapsed`), while the web sized it to its cards. `content_sized` draws every card
  in a plain column as tall as its cards, so the page scrolls; `on_end_reached` and `scroller` are
  not used. CrewForge: a timesheet day's crews and Absent list, an equipment type's linked
  templates, a report's share page.

- **`Table(drag_from_row = true)`: drag a whole row to reorder, without a grip** (`idea-ui` minor,
  `table` minor). The row's cells start the reorder drag, composed over the row's own press, and
  no grip column is added; plain and virtualized tables both. With a mouse the row picks up once
  the pointer moves past the slop, so a click still opens the row and a right-click its menu. On
  a touch screen a swipe still scrolls: a hold picks the row up, and on a virtualized table with
  `on_row_menu` the hold opens the menu and moving on from it picks the row up. The new
  `on_row_drag_start(row)` hears every drag start (grip or row), so an app can close that menu.
  `drag_from_row` needs `on_reorder` and can't be combined with `on_group_reorder`. The `table`
  SDK gains `map_cell_touch`, which composes a cell's touch handler over the one it has.

- **`DragContext::cancel` and `DragContext::pointer_position`** (`dnd` minor). `cancel` ends the
  drag in flight from outside: nothing is delivered, and a `Draggable` whose drag it ends reports
  `DropOutcome::Cancelled` when its pointer lifts. `pointer_position` is where the pointer is in
  the drag, in window coordinates, so an edge auto-scroll can run from the pointer itself.

- **`Tooltip` waits before it shows, then shows at once while warm** (`idea-ui` minor). Two new
  props: `delay_ms` (default `TOOLTIP_DELAY_MS`, 500) is how long the pointer rests on a trigger
  before the first tooltip shows, so sweeping across a toolbar shows nothing; once one has shown,
  every tooltip of the app shows the moment the pointer enters its trigger. That lasts until the
  pointer has left a shown tooltip for `skip_delay_ms` (default `TOOLTIP_SKIP_DELAY_MS`, 300)
  without entering another; `0` makes every tooltip wait. Long-press on touch is unchanged. A
  tooltip removed while showing closes the warm window behind it, and a long-press dismiss timer
  no longer writes a tooltip that has unmounted.
- **`view(..).on_mount(|handle| …)`** (`runtime-vocabulary` minor). Runs
  with the node's handle in its mount handler, before the first paint. A view's `on_handle`
  receivers now compose: `bind(ref)` and `on_mount` on one view both get the handle (a second
  receiver used to replace the first). `world_local` is re-exported through `runtime_core`.
- **`ScheduledTask::detach()` and `#[must_use]`** (`runtime-shared` minor). Dropping the handle
  `after_animation_frame` / `after_ms` return cancels the callback, so `after_animation_frame(..);`
  as a statement never ran. The handle is `#[must_use]` now, and `.detach()` lets a callback run
  with nothing holding it. `after_ms_detached(ms, f)` is `after_ms(ms, f).detach()`.

- **A virtualized `Table`'s row drag can leave the table** (`idea-ui` minor, `dnd` minor).
  `Table(row_drag = Some(RowDrag::new(&ctx, |row| payload)))` offers the grip drag to a
  `DragContext` outside the table. Inside the table it reorders as before; over one of the
  context's drop targets the target gets `is_over` and takes the row through `on_drop`, and
  `on_reorder` is not called; let go outside the table on nothing, the row goes back. The dragged
  row is drawn by the context's `dnd::drag_layer` — a copy of the row that follows the pointer
  over the whole page, above the sticky header and frozen columns and unclipped by the table —
  while the row's own cells are hidden and the others slide to show where it would land. Mount
  `drag_layer(&ctx)` once, last in the app's root.
- **`dnd`: a drag a component drives itself** (`dnd` minor). `DragContext::start_drag(payload, at,
  preview)` opens the session a `Draggable` opens and returns a `DragSession`: `moved` says
  whether a drop target is under the pointer, `finish` delivers the payload, and dropping it
  cancels. `DragContext::is_over_target` and `DragPreview` come with it.

- **`idea-ui-layout`: hints, a section action, a carded inspector pane** (`idea-ui-layout` minor).
  - `Section` and `SectionHeading` take `hint` (a `?` beside the title whose tooltip explains it)
    and `action` (a verb at the heading's right end). `LabelValue` takes `hint` beside its label.
    `HelpHint(text)` is the glyph on its own.
  - `SplitView(mode = Inspector, card = true)`: beside the canvas the pane is a card in a well
    (the control fill, rounded, lifted, a gap in place of its rule).

- **`idea-ui-layout`: a pick row, a find shortcut, a compact toolbar button, `Rc` builders as
  slots** (`idea-ui-layout` minor).
  - `SheetPickRow(label, selected, on_press)`: one of a set (a theme, a team). The chosen row has
    a check at its end; every row keeps the check's room.
  - `ToolbarSearch` takes Ctrl-F / ⌘F while mounted (the glyph's field opens, the inline field
    takes focus) and stops the browser's find. `find_shortcut = false` turns it off; `open =
    Some(signal)` lets the app open the glyph's field.
  - `ToolbarButton(compact = true)`: the glyph at every width, the count a number on its corner.
  - `Slot` and `OptionalSlot` are `From<Rc<dyn Fn() -> Element>>` (`OptionalSlot` from the
    `Option` of one too), so a shared or stored builder passes without a wrapping closure.

- **`SidebarItem` takes a `count`** (`idea-ui-layout` minor). `count =
  Some(SidebarCount::new(value, tone))` — a number, a signal or an `rx!` — draws the number as a
  tag at the row's end while the sidebar is open or a drawer, and a dot in the count's tone on the
  glyph in the icon rail. Nothing is drawn at zero. An app no longer lays a badge of its own over
  the item.

- **`idealyst test` runs a suite held by another workspace package** (`idealyst-cli` minor,
  `robot-test` minor). An integration test of the app package builds the app's library for the
  host, so a suite that only needs the robot client paid a host build of every UI crate (444 for
  CrewForge's main app) and a rebuild after app edits. The app's
  `[package.metadata.idealyst.test] package = "<crate>"` (and `test = "<target>"`), or
  `--test-package` / `--test`, points the runner at another package's test target: it builds that
  with `cargo test -p`, and runs it in that package's directory, its `CARGO_MANIFEST_DIR`. The
  suite package names the app a bare `cargo test` of it drives in its own
  `[package.metadata.idealyst.test] app` (a path, or a table by test target when one package holds
  several apps' suites); without it, its directory matched no running app's and it drove whichever
  was up. `idealyst test --plan` no longer needs a test target.

- **`idealyst test --workers N`: a web suite on N copies of the app at once** (`idealyst-cli`
  minor). The app builds once; each worker has its own port, robot relay, browser and, for a
  full-stack project, its own server (started from the dev session's own server command, serving a
  hard-linked copy of the staged bundle with its own `index.html`). Every test runs as its own
  test-binary process on whichever worker is free, and the results go into the run's one summary
  and JUnit report. `{worker}` in an `--env` value becomes the worker's number, which tests and
  hooks also get as `IDEALYST_TEST_WORKER` (0 in a plain run); `--before` / `--after` run once per
  worker. Web only (a native app is one per device); not with `--attach`, `--parity` or webkit.

- **E2E test suites, and `#[robot_test]` is now `#[idea_test]`** (`robot-test-macros` minor,
  `robot-test` minor, `idealyst-cli` minor). `#[idea_test(suites = [smoke, checkout])]` puts a test
  in named suites; `idealyst test --suite smoke,checkout` runs only their tests (with `--filter` and
  the platform rules still applying; an unknown name fails the run listing the suites), and
  `idealyst test --list-suites` prints each suite with its tests. A suite member's libtest name
  carries its suites (`<fn>::idea_suites_checkout__smoke`, read back by
  `robot_test::suites_of_test`), so its body sits in a module like a platform-bound test's: write
  `crate::…` paths. The attribute is renamed `#[idea_test]` (import `robot_test::idea_test`);
  `#[robot_test]` still expands the same and warns that it is deprecated. The skip / n/a lines
  print `[idea_test]`.

- **Robot tests turn the device** (`runtime-vocabulary` minor, `backend-ios-mobile` minor,
  `robot-test` minor, `idealyst-cli` minor). `app.set_orientation(Orientation::Landscape)` turns
  the screen and waits for the app to reflow: an iPhone app turns itself (robot verb
  `set_orientation`, `IntrospectionOps::set_orientation`); under `idealyst test` the runner turns an
  Android display over adb, an iPad simulator from Simulator.app and a web page. Whatever a test
  resized or turned (`set_viewport` too) is put back after it, also after a failure. Phone and
  tablet rows start upright, so a `pixel_tablet` row is a tablet (`md`) like the iPad's.

- **Robot suites run in Firefox and WebKit too** (`idealyst-cli` minor, `robot-test` minor,
  `robot-relay` minor). A device matrix web spec takes an engine: `firefox:ipad-air` runs headless
  Firefox over WebDriver BiDi (no geckodriver), `webkit:1280x800` runs Safari through `safaridriver`
  on macOS (a real window, viewport-only emulation). The runner drives every engine behind one
  interface and, for Firefox and WebKit, answers `load_url`, cookies, `open_page` and screenshots
  itself; `robot-test` routes them there (`IDEALYST_TEST_ENGINE`), and the relay's new
  `expect_secondary` keeps a runner-opened tab secondary. A missing engine is a plan skip naming
  what to install.

- **Device classes and a device matrix for robot tests** (`idealyst-cli`, `robot-test` and
  `robot-test-macros` minor, `runtime-vocabulary` patch). A project declares
  `[package.metadata.idealyst.test.devices]` (class → platform → device: `phone = { web =
  "chromium:iphone-15", ios = "iPhone 17 @ iOS 26", android = "Pixel_6_Pro_API_34" }`), and
  `idealyst test` runs every class on every platform this machine can, narrowed by `--devices` /
  `--platforms`. The plan is printed first; a class × platform that can't run here is a `SKIP`
  with the reason (not in the app's `targets`, wrong host, not installed with the command that
  installs it, wrong CPU architecture). `--plan` prints it and exits. Tests target classes:
  `#[robot_test(form = phone)]`, `input = touch`, checked against the app's own breakpoint and
  pointer when they run; a test that doesn't apply is listed as `n/a` with why. The robot's
  `get_viewport` also reports the primary pointer. A matrix simulator or AVD that doesn't exist is
  created from the installed runtime / system image when its row runs (`xcrun simctl create`,
  `avdmanager create avd` for a `<profile> @ <api>` spec, which runs only on that
  `idealyst_<profile>_<api>` AVD, never another sharing the profile), and a device the run booted is shut
  down after its row (`--no-create`, `--keep-devices`). The web rows share one launch; the summary
  names each failed run's failing tests; `--junit <path>` writes a JUnit report; `--jobs N` runs up
  to N platforms at once. See "Device matrix" in `docs/robot.md`.

- **A Table's selection boxes have accessible names and robot test ids** (`idea-ui` minor). Every
  row's box was an unnamed checkbox with no test id, so a screen reader couldn't say which row it
  ticks and a test could find one only by position. A row's box is now named by the new
  `select_row_label(&RowId) -> String` (on `Table` and `TableCards`; "Select Ice on the ramp"),
  else "Select row", and carries `table-select-row`; the header's is "Select all rows",
  `table-select-all`. On a virtualized table a reused cell's box is rebuilt when its row's name
  changes. Constants: `SELECT_ROW_TEST_ID`, `SELECT_ALL_TEST_ID`, `SELECT_ROW_NAME`,
  `SELECT_ALL_NAME`.

- **One robot test can drive two apps** (`robot-relay` minor, `robot-test` minor). The relay
  serves `apps`, `select_app {app}` (this connection drives that app) and `open_page {url,
  isolated?}` (another tab of the web app over CDP, in its own browser context by default, joining
  as a secondary app that never becomes the default). `robot-test`: `app.open_page(url)` /
  `open_page_shared(url)` return an `App` driving the new tab, `app.apps()` / `select_app(id)`,
  and `App::connect_project(dir)` connects to another project's running app. A pinned app's
  disconnect fails only its own connection's requests.

- **A robot test can feed the app's camera from an image** (`camera` minor, `robot-test` minor).
  `camera::register_robot_controls()` adds `camera.fake {width, height, rgba}` (every `open`
  streams the image: no device, no prompt, `devices()` lists a "Robot test camera"),
  `camera.clear` and `camera.status`. On web the fake is a canvas-backed browser stream through
  the real pipeline, so `<video>` previews play it; natively a thread writes the frames.
  `robot-test` has `app.camera()` (`fake_image(path)` decodes PNG/JPEG on the test's side,
  `fake_rgba`, `opened`, `clear`). New default-on `robot-controls` feature and a `robot` feature
  for the crate's own robot tests.

- **A robot test can hand the app files instead of the OS picker** (`file-picker` minor,
  `robot-test` minor). `file_picker::register_robot_controls()` adds `file_picker.queue {files:
  [{name, mime?, base64? | text?}]}` (the next `pick` returns them with no dialog),
  `file_picker.cancel_next`, `file_picker.requests` and `file_picker.clear`; `robot-test` has
  `app.file_picker()` (`queue_files(paths)`, `queue_bytes`, `cancel_next`, `requests`, `clear`).
  New default-on `robot-controls` feature (the controls' framework deps) and a `robot` feature
  for the crate's own robot tests.

- **The robot can hold, delay or fail the app's HTTP requests** (`runtime-vocabulary` minor, `net`
  minor, `robot-test` minor, new crate `test-net`). `net.intercept {url, method?, action:
  hold|delay|fail, …}`, `net.held`, `net.release`, `net.remove`, `net.clear`, in every robot build;
  `robot-test` has `app.net()` (`hold`, `delay`, `fail_status`, `fail_error`, `wait_held`,
  `release`, `clear`). Every request the `net` SDK sends is matched before the platform, server
  functions included. See `docs/robot.md`.

- **The robot can set the app's clock** (`runtime-vocabulary` minor, `runtime-shared` minor,
  `datetime` minor, `robot-test` minor, new crate `test-clock`). `clock.set {epoch_ms, frozen?}`,
  `clock.advance {ms}`, `clock.freeze`, `clock.zone {offset_minutes?}`, `clock.clear` and
  `clock.now`, in every robot build with nothing to register; `robot-test` has `app.clock()`
  (`set_utc("2026-11-17T22:30:00Z")`, `freeze`, `advance`, `zone`, `clear`). Both wall clocks
  follow the fake: `runtime_shared::time::epoch_millis` / `local_offset_minutes` (and the new
  `real_epoch_millis`, past the fake) and the `datetime` SDK's `SystemClock`. Timers keep real
  time. See `docs/robot.md`.

- **`Breadcrumbs(current_role = …)`: the current crumb can be the page's heading** (`idea-ui`
  minor). `Some(Role::Header)` gives the last crumb the heading role, for a page whose title is
  the trail itself; without it such a page had no heading for screen readers or
  `getByRole('heading')`. Default `None` leaves it plain text.

- **`video-codec`: live hardware video encoding and decoding** (new crate). `Encoder::start(&stream,
  EncoderConfig::realtime(), on_event)` encodes a capture stream with Android's MediaCodec H.264,
  fed through its input surface (the capture renders straight into the encoder), and emits each
  frame, keyframes with SPS/PPS in front, keyframes on `request_keyframe()`. `Decoder::new(Codec::
  H264)` decodes on the web with WebCodecs into a `MediaStream` the `video` SDK plays.
  `h264::codec_string` reads a keyframe's WebCodecs codec string. Other platforms are
  `Unsupported`.
- **`screen-recorder`: a zero-copy Android source, `max_edge`, pre-granted consent, display size.**
  A whole-screen stream's native source is a `media_stream::PreviewSource` a consumer claims for
  its own `Surface`. `RecordingConfig::max_edge(px)` scales the output down in shape, and
  `output_size(source)` reports the result. `ScreenRecorder::consent_pregranted()` reads the
  `PROJECT_MEDIA` app op; `ScreenRecorder::display_size()` the display's real size.

- **`accessibility-service`: type and press keys in the focused field** (minor). `type_text`
  commits text at the focused field's cursor, replacing the selection, and `press_key(Key)`
  presses Backspace, Delete, Enter, Tab, the arrows, Home, End or Escape there, through the
  service's own input method (`flagInputMethodEditor`, API 33; `Unsupported` below it). Unlike
  `set_focused_text` they edit rather than replace, and work in password fields; Enter in a
  single-line field runs its action (Search, Go, Next, Done). The service's config gains
  `flagInputMethodEditor`, so an app picks it up on its next build.

- **`accessibility-service`: find and press elements, and watch windows** (minor). For an
  unattended device's agent that has to press a system prompt's button (Android's "Start
  recording?" before each MediaProjection session) or react to system UI appearing over a kiosk.
  - `find(&Query)` returns every element on screen matching a view id, text or content
    description (exact or contains, ignoring case), package and class, across every interactive
    window; `wait_for(&Query, timeout)` waits for one (`Error::Timeout`). Each `Node` carries its
    bounds, text, description, view id, package, class, `clickable` and `enabled`.
  - `click(&Node)` clicks the element with `ACTION_CLICK`, falling back to a tap at the centre of
    its current bounds; an element that has left the screen is `Error::StaleNode`.
  - `windows()` lists the windows on screen (kind, layer, bounds, package, title, focus, display),
    and `on_window_change(f)` reports `TYPE_WINDOWS_CHANGED` (with what changed) and
    `TYPE_WINDOW_STATE_CHANGED` (with the package and class).
  - The service config adds `flagReportViewIds` and the two window event types, and Android now
    delivers events after 100 ms instead of 1 s.

- **robot-test's `set_viewport` works on web under `idealyst test --web`** (`robot-test` minor,
  `idealyst-cli`). A page cannot resize its own window, so the runner does it: it serves a control
  socket for the run (`robot_test::browser_control`, named to the suite in
  `IDEALYST_TEST_BROWSER_CONTROL`) and resizes the page in place through its own DevTools session,
  keeping the run's pixel ratio, touch and user agent, with no reload. It must be that session:
  Chrome drops a metrics override when the DevTools connection that set it closes, so a resize
  from a short-lived connection lasts only until that connection closes, and the page falls back
  to the window's own size (500 px wide in headless Chrome), not to the runner's emulation.

- **Table rows open a menu on a right-click or a hold** (`idea-ui` minor).
  `VirtualRows::on_row_menu(|i, point| …)` and `TableCards(on_row_menu = …)` call back with the row
  and the press point in window coordinates. The hook shares the row's press handler with
  `on_row_click`, so a hold opens the menu and not the row. A virtual table's cells had no way to
  take a menu, and a `long_press` wrapped around a `TableCards` list never saw a hold, because the
  row's own tap takes the touch.
- **`Textarea(leading = …, trailing = …)`** (`idea-ui` minor) take `Field`'s `Adornment`s inside the
  border. `leading` sits at the top edge and `trailing` at the bottom, so a mic or send button stays
  beside the last line as the box grows; the text wraps clear of both. The columns are the new
  `FieldStyles::edge_adornment` slot.
- **`idea_ui::touch::set_touch_target_release(Breakpoint)`** (`idea-ui` minor) moves the width at
  which the 44 pt touch floor lets go (default `Md`). Call it once at boot so controls change size at
  the same width as the rest of the app's layout.

- **`accessibility-service`: an app's own Android accessibility service** (new crate). An app that
  depends on it ships an `AccessibilityService`; once someone switches it on (Settings or `adb`),
  `screenshot(ImageFormat::Rgba | Jpeg { quality })` captures whatever is on screen, other apps
  included, and `tap` / `long_press` / `swipe` / `global_action` / `set_focused_text` operate
  anywhere on it — remote support of an unattended kiosk with nobody there to approve each session.
  Screenshots and gestures share the display's current-rotation pixel space. `is_enabled` and
  `on_enabled_change` follow the switch; `TooSoon { retry_after_ms }` reports Android's
  three-a-second screenshot limit, and on API 34+ a secure window is `SecureWindow` rather than a
  black frame. Off Android every call is `Unsupported`. `examples/remote-control` drives it over an
  `adb`-forwarded command port. See the crate README.

- **`device_admin::set_permitted_accessibility_services` / `permitted_accessibility_services`**
  (`device-admin` minor). A device or profile owner limits which accessibility services may be
  switched on (`Some(&[pkg])`), or allows every one again (`None`), so a locked tablet runs its own
  agent's service and no other.

- **An app replaces an SDK's Android strings** (`build-ios`, `run-android`, `idealyst-cli`).
  `[package.metadata.idealyst.app.android.strings]` overrides, by name, a `<string>` an SDK declares
  in a `res/values*/` file, such as `accessibility_service_label`. The build links the app's values
  after the SDKs'; a name no SDK declares fails the build and lists the declared ones. See
  `docs/android-packaging.md`, "SDK strings".

- **A table's header shows when rows have scrolled beneath it** (`idea-ui` minor). In a
  `Table(scroll_y = true)` and a virtualized table, the cells of the last header row select the
  `head_cell` sheet's new `head_edge` axis: `hidden` at the top of the list, `scrolled` once rows
  have scrolled under the pinned header. It is the vertical counterpart of `pin_edge` and flips
  only as the rows leave or reach the top. Both arms are empty, so nothing changes until an app
  gives `scrolled` a look — once, for every table:
  `TableStyles::restyle(|s| { s.head_cell().arm(TableHeadEdge::Scrolled, |t| StyleRules { shadow:
  …, ..Default::default() }); })`. Keep it to paint (a shadow, a border colour) so the header does
  not move. `TableHeadEdge` is exported from `idea_ui`.

- **A virtualized `Table` reorders rows by drag** (`runtime-shared`, `runtime-vocabulary`,
  `backend-web`, `backend-macos`, `backend-ios-mobile`, `backend-android-mobile`, `host-mock`,
  `idea-ui` minor). `Table(on_reorder = …, virtualized = …)` used to panic; it now adds a grip
  column frozen at the left. The held row follows the pointer while the rows it passes slide
  aside, the table autoscrolls while the row is held near its top (under the header) or bottom
  edge, and the drop calls `on_reorder(from, to)` with row indices — apply the move there with
  `move_in_place`. The dropped row keeps its highlight while it springs into its new slot, and
  the cells at its old index lose it at once (no background fade while a row is held or
  landing). `grip_on_hover` works as on a plain table; `on_group_reorder` and children
  are still refused. Underneath, `VirtualGridHandle::keep_row_mounted(Some(row))` keeps one
  row's cells mounted however far the grid scrolls from it, so a gesture that started in a cell
  outlives the cell scrolling away: a reused cell is otherwise moved to another row, and on
  the web re-inserting it drops its pointer capture. `PaneWindow::keeping_row` returns the
  new `MountedWindow` (the pane window plus the kept row; `PaneWindow` is unchanged), and remote bundles send the call to apps at handle-call level 2. Demo:
  `examples/virtual-table-reorder-demo`.

- **Virtualized tables and grids reuse cells as they scroll** (`runtime-shared`,
  `runtime-vocabulary`, `backend-web`, `backend-macos`, `backend-ios-mobile`,
  `backend-android-mobile`, `host-mock`, `idea-ui` minor). `virtual_grid_recycled(…, reuse_class,
  render)` builds a grid whose cells read their position from a signal: a cell that scrolls out
  is parked and pointed at a position of the same `reuse_class` that scrolls in, keeping its
  native views, and the update is flushed before the frame draws. A virtualized `Table` builds
  every cell this way — box, style, selection box, tone and hover follow the row. Content from
  `VirtualRows::new` is rebuilt inside the kept box; content from the new
  `VirtualRows::reusing(count, id, cell)`, whose `cell(row, column)` reads its row through a
  `Memo<usize>`, is never rebuilt, only its text changes. On macOS (release) a fast flick went
  from building 140–150 cells in one frame (45–95 ms) to rebinding them (under 8 ms for 99% of
  scroll steps). Backends implement the new defaulted `GridOps::set_virtual_grid_recycling`;
  one that doesn't mounts fresh cells with the same renderer, which renders the same.

- **Virtualized tables keep their column layout and frozen columns** (`idea-ui` minor).
  `Table(virtualized = Some(VirtualRows::new(count, id, cell)))` lays the rows out on the
  two-axis `virtual_grid`: only the cells in view are built and mounted, so a 100,000-row
  table costs about a screenful of cells, and the header row plus the edge-pinned columns stay
  put while the rest scrolls on both axes. Rows come from `VirtualRows` — a reactive count, row
  `i`'s id, and row `i`'s content per column (the renderer `TableCards` takes) — and the header
  from `columns`. Every row is one height and every cell of a column one width: a `width`
  column keeps it, the rest share what's left within `min_width` / `max_width`, and the table
  scrolls sideways once the minimums don't fit. Selection (select-all covers every row), row
  tones, clickable rows, sort headers, resizable columns, density, `variant`, the edge inset,
  frame slots, `empty`, `scroller` and `on_end_reached` paging carry over. Drag-to-reorder and
  row groups need every row mounted, so a virtualized table panics if given `on_reorder`,
  `on_group_reorder` or children. Web, iOS, Android and macOS; the backends without a two-axis
  grid engine (Linux, Windows, terminal, CPU, SSR, and `idealyst dev` without `--local`) show
  the unsupported-primitive placeholder.

- **`virtual_grid` freezes rows and columns at its edges** (`runtime-shared`,
  `runtime-vocabulary`, `backend-web`, `backend-ios-mobile`, `backend-android-mobile`,
  `backend-macos`, `host-mock` minor). `.frozen(FrozenPanes { top: 1, left: 1, ..FrozenPanes::NONE })`
  holds header rows, footer rows and left/right columns still while the rest scrolls: a frozen
  row still scrolls sideways, a frozen column vertically, and a corner holds still — CSS
  `position: sticky` geometry, from one shared implementation (`GridMetrics::pane_window`,
  `display_origin`, `scroll_target`). Frozen cells draw and take touches above the scrolling
  ones, and `scroll_to_cell` lands a cell just past the frozen header and columns. Web pins with
  sticky layers on the compositor; the native backends re-place frozen cells inside the scroll
  callback, before the frame draws. Backends implement the new `GridOps::set_virtual_grid_frozen`.
  The remote codec carries it (`CODEC_VERSION` 13 → 14: rebuild remote bundles).

- **A grid's column widths and row heights are reactive** (`runtime-vocabulary` minor). The size
  closures passed to `virtual_grid` subscribe like the counts do, so a width read from a signal —
  columns sharing the visible width — re-lays the grid out when it changes. Cells that survive the
  change are re-placed on every backend.

- **A `Field` adornment can show only while a condition holds** (`idea-ui` minor).
  `Field(trailing_when = Some(Rc::new(move || !q.get().is_empty())))` shows the `trailing`
  adornment only while the closure returns `true` — a clear ✕ that exists only while the field
  has text; `leading_when` does the same for `leading`. The closure is read reactively, and the
  field keeps its adorned layout as the adornment comes and goes, so the input is never rebuilt.

- **A pressable can fire as the pointer goes down** (`runtime-shared`, `runtime-vocabulary`,
  `runtime-core`, `idea-ui`, every backend minor; `wire` / `dev-server` / `dev-client` minor).
  `pressable(..).activation(PressActivation::Down)` and `Button(activation =
  PressActivation::Down)` fire the action at the primary pointer-down instead of the release,
  so a button that opens a `Menu` has it open before the button is released. The rest of that
  press fires nothing more; a secondary press fires nothing; keyboard, screen-reader and robot
  activation fire once in either mode. The default stays `PressActivation::Release`.
  - **Press, drag, release picks a menu row** (`idea-ui`). The press that opened a `Menu` can be
    dragged onto a `MenuItem` (or through a `SubMenu` into a flyout row) and released there to
    pick it. Nothing to opt into. Mouse, trackpad and pen on every backend; a finger on iOS and Android,
    through the new `on_held_press` / `runtime_shared::held_press` channel a press-down
    pressable reports its held touch to.
  - **`Popover` and menu panels animate in and out** (`idea-ui`). `Popover`, `Menu`, `SubMenu`
    flyouts and the `Select` dropdown arrive with a 120 ms fade and a slight scale up, and leave
    with a 90 ms fade; reduced motion keeps the fades and drops the scale. Call sites do not
    change: `if open.get() { Menu(…) { … } }` now animates the close too. A menu row is inert
    while its menu fades out, and a popover's content is out of hit testing. `Popover` gains one
    wrapper view around its surface to carry the animation.
  - **`hold_on_exit(ms, start)`** (`runtime-scene`, `runtime-vocabulary`, `runtime-core`): a
    component asks the nearest `if` / `match` / `when` / `switch` region to keep it mounted for
    `ms` after it is switched out, and to call `start` at that moment — the hook for an exit
    animation on conditionally shown content. The region's new content mounts at once; the old
    subtree is detached and freed when the hold ends. Only that region's own swap is held.
  - Android `ViewHandle::absolute_frame()` now reports the view's viewport rect; it returned
    `None`, so any hit test of a moving point against a view (a drag-and-drop target) missed.
  - `pointer_root_origin()` (`runtime-shared`, `runtime-vocabulary`, `runtime-core`) converts an
    `on_pointer` position to the viewport space handle rects are measured in.
  - On macOS and iOS a `PressableHandle::click()` and screen-reader activation now fire a
    pressable's action in both modes; they were no-ops there.
  - **Backend authors:** `PressableOps::create_pressable_on_down` is new and its default
    panics. A third-party backend that mounts a press-down pressable without implementing it
    fails at mount, where it used to have no way to see the mode at all.
  - The remote element codec is `CODEC_VERSION` 13 (`Node::Pressable` carries `activation`), so
    a bundle and an app must be rebuilt together. The runtime-server wire's `CreatePressable`
    gains a defaulted `on_down` field; older recordings read as release.

- **Docs previews can stand in for context and server data** (`runtime-macros-expand`,
  `runtime-vocabulary`, `server`, `mcp-catalog` minor). `#[component(preview_setup = …)]` names a `Fn()` the
  preview runs before each build of the component: `provide` the context it injects there, and
  register canned replies for the `#[server]` functions it calls. Builds without previews
  type-check the setup and emit nothing for it.
  - `server::mock::on(path, handler)` answers a `#[server]` call without a server, and
    `server::mock::pending(path)` leaves it loading; `remove` and `clear` undo them. Usable from
    component tests as well as previews. A client that installs none pays one atomic load per
    call. See `docs/server-functions.md` §6.
  - `Preview::with_setup` is what the attribute emits.
  - `examples/login-demo` gains `AccountCard`, which reads a `Session` from context and calls
    `me()`, with a setup that mocks both.

- **`idealyst docs` previews are fuller, and the sidebar shows one library at a time**
  (`runtime-macros` / `runtime-macros-expand` / `runtime-core` / `runtime-vocabulary` /
  `mcp-catalog` / `idealyst-cli` minor). `#[prop(example = …)]` now also works on a prop with
  no control (a `Vec` of rows, `options`, `items`) and on `children`, and the Usage snippet
  spells it as written, with its imports. `#[derive(PropControl)]` gives a unit-only enum a
  picker (nothing in non-docs builds); `ElementSide` / `ElementAlign` get one too. Recipe and
  example source is captured as the author wrote it — comments and `ui!` layout kept — where it
  used to be reflowed by `prettyplease` into one paragraph per `ui!` body. In the docs site: a
  library switcher (the project crate, the crates it depends on, the framework) with a searchable
  popover, opening on the crate `idealyst docs` ran against; Tooltip, HoverCard and IconButton get
  live playgrounds; the props panel scrolls beside the canvas; imports and usage are two copyable
  blocks at the foot of the playground. A library's docs list only the components it exports.
  See `component-previews` guide.

- **idea-ui ships preview examples and 20 more recipes** (`idea-ui` minor). Accordion,
  Breadcrumbs, RadioGroup, SegmentedControl, Tabs, Select, Autocomplete, Stack, Grid, List, Card,
  Table, Tooltip, HoverCard, IconButton and others start their docs playgrounds on realistic data;
  new recipes compare variants, tones, sizes and states, and cover ListItem, TableFooter,
  TableGroup, TablePager, DateTimeInput, DateTimePicker and SubMenu.

- **`#[server]` calls can time out, and one hook sees every failure** (`server` minor).
  `ClientConfig::with_timeout(Duration)` fails a call whose HTTP exchange outlasts the deadline
  with `ServerError::Network("timeout")`, on every target (calls coalesced by `server::batch`
  share one deadline; streams are not bounded). There is still no default: without it a call waits
  as long as the platform transport does, which on a link that drops packets can be forever.
  `ClientConfig::with_reply_observer` (or `reply_observer_from_fn`) is told the path and error of
  every call that ends in `Err` — a domain `Failed`, a non-2xx status, a timeout, a decode failure —
  before the caller sees it, so an app can react to any "not signed in" in one place. Cancelled
  calls are not reported. See `docs/server-functions.md` §6.

- **`Video` says when the first frame is on screen** (`video` minor). `VideoProps::on_first_frame`
  fires once per source, after its first frame is displayed — `loadeddata` on web, the first
  enqueued sample or `isReadyForDisplay` on iOS and macOS, the preview's first update or
  `MEDIA_INFO_VIDEO_RENDERING_START` on Android, the first texture on Linux and Windows — and again
  after the source changes. It runs from the scheduler, so it may write signals. On iOS the sample
  layer stays hidden until a frame of the current stream has arrived, so the empty layer no longer
  covers what is underneath. A `VideoProps` literal needs `..Default::default()` or the new field.
- **`PdfReactive` zooms in place and reports its paints** (`pdf` minor). `width` and `height` take
  any `Into<Reactive<f32>>`, and a change restyles the same canvas, which redraws its last scene at
  the new size, so a zoom shows no blank frame and the page is not parsed again.
  `.on_painted(|p| …)` fires once per document and size with the painted `width`, `height` and
  `scale`. It returns `PdfReactiveBound` (`.with_style`, `.on_painted`, `.into_element()`).

- **`HoverCard` takes `disabled`** (`idea-ui` minor). While it is `true` nothing opens the
  card, and turning it on closes an open one. Bind it to state that would make the card stale:
  `disabled = dragging` keeps a row's card from showing the row where it was during a drag.

- **`KeyboardKind::SignedDecimal`** (`runtime-shared`, the mobile and web backends, `backend-ssr`,
  `wire`, `runtime-vocabulary`). A keyboard for a number that can go negative: `Number` and
  `Decimal` have no minus key on iOS. The closest each platform offers, not one keyboard:
  iOS's `numbersAndPunctuation` can switch to letters, so check the value. See
  `docs/primitives.md`. Remote `CODEC_VERSION` is now 11, so remote bundles need rebuilding.
- **`Textarea` takes `field_ref` and `on_focus_change`** (`idea-ui`), as `Field` does, to insert at
  the caret and to save on blur.
- **`Axis::tick_format`** (`charts-core`, `charts`) writes an axis's tick labels, for a whole number
  or a percent that the default draws as `4000.0` or `100.0`.
- **`[workspace.metadata.idealyst.dev]`** (`idealyst-cli`) sets every member's dev build, with a
  member's own table over it key by key. See `docs/hot-reload.md`.
- **`DragContext::scrolled_by` and `refresh_rects`** (`dnd`). Drop zones are measured at drag
  start, so a scroller under a drag must say it moved: see "Scrolling during a drag" in the crate's
  README. `Table(on_reorder)` does not call them yet.
- **`SwapHandle::select_with_state`** (`swap-navigator`), and "A screen that owns a Back entry" in
  the navigation guide.

- **`idealyst dev --no-open` leaves the default browser shut** (`idealyst-cli`). A
  behaviour flag: the session, its cache and the configured-build warning are
  unchanged.
- **Checks through a dev session** (`idealyst-cli`, `dev-reload`, `dev-events`,
  `build-web`, `mcp-server`). `idealyst check --session [DIR]`, `rebuild_dev` with
  `apply: false` and `POST /check` run the session's own build and apply nothing:
  no restart, no reload, saves stay queued, and the next rebuild finds those
  crates fresh. `idealyst check --session --tests -p <crate>` compiles a crate's
  test modules in the session's server target directory.
- **`[package.metadata.idealyst.dev]` declares a session's build settings**
  (`idealyst-cli`, `build-web`). A differing cache-affecting flag warns before
  building, a one-off override no longer retires the configured build's directory,
  and `--no-config` ignores the table.
- **`idealyst` `dev` feature** forwarding `runtime-core/dev`, so `idealyst dev --web`
  builds an app naming only `idealyst`.
- **`introspect_native` reads the real widget on iOS and Android**, and painter
  state on the GPU backend (`backend-ios-mobile`, `backend-android-mobile`,
  `render-wgpu`, `runtime-vocabulary` major: `Robot::introspect_native` returns
  `ActionNotAvailable` on a backend with no read, and a backend overriding it must
  also override `supports_native_introspection`). `robot-e2e` gains
  `to_have_native_opacity` and `to_have_native_length`.
- **Robot `set_scroll` works on a `flat_list`** (`runtime-vocabulary`).

- **idea-ui additions** (`idea-ui` major, `table` major): `leading` on Tag and
  Chip; `group` headings on `SelectOption`, in Select and Autocomplete;
  Autocomplete remote mode (`filter`, `on_query`, `loading`, `loading_text`,
  `allow_free_text`); TableCards `CardPresentation::Hairline`,
  `CardSlot::FieldWide`, `Meta` and `Trailing`, `cell_empty`, `cell_caption`,
  a select-all line and `selection_label`; `TableScroller` (a table needs
  `scroll_y`, or TableCards, for it to scroll); `Field(text_align)`;
  `TableRow(test_id)`; `Checkbox(indeterminate)`.
- **Live checked state on pressables** (`runtime-vocabulary` major,
  `runtime-shared`, every backend with an a11y layer). `a11y_state` reports
  checked and other state on the same node as it changes. A checkbox, radio or
  switch role now says unchecked; SSR writes the authored role.
- **`anchored_overlay` stays clear of sticky bars** (`runtime-vocabulary` major,
  `runtime-shared`, backends). `.collision_insets(..)`, the inline `ui!` prop,
  and `provide_overlay_insets(..)`, which Select, Menu and Autocomplete inherit.
  The most recent live provision applies, not the nearest ancestor. Remote
  `CODEC_VERSION` is 10, so remote bundles must be rebuilt.
- **`idealyst dev` arms one experimental tier at a time** (`idealyst-cli`,
  `mcp-server`). `--experimental-server-patch` and
  `--experimental-web-additive`; `run_dev` has `experimental_server_patch`.
  `--experimental-build` still arms both.
- **`build-metrics.jsonl` records `queued_ms` and `concurrent_ms`**
  (`idealyst-cli`, `mcp-server`).
- **Server in-place patches on arm64 Linux** (`idealyst-cli` minor;
  `build-runtime-server` minor: `HostBinCache::format`,
  `HostBinCache::tls_block_offset`). `idealyst dev
  --experimental-build` now patches a full-stack session's running server
  on arm64 Linux too — a dev container on an Apple silicon Mac — as it
  does on macOS: the patch links as an ELF shared object, reaches the
  server's statics through cells holding their addresses and its
  thread-locals at their fixed thread-pointer offsets, and the agent
  (`LD_PRELOAD`) stops the other threads with a signal while it writes
  the jumps. Still off without the flag. Docs: "The server is patched in
  place" in `docs/hot-reload.md`.

- **`idealyst dev --experimental-build` patches the running server in place** (`idealyst-cli`
  minor; `build-runtime-server` minor: `hotpatch::detour`, `link_patch`;
  `dev-overlay` minor: `native`; `runtime-macros-parse` minor:
  `detour_facts`; `dev-reload` minor: `start_watch_patching`, `Patched`,
  a public `Supersede`). In a full-stack session on macOS on Apple
  silicon under the flag, a body edit in a crate the server is built from no longer
  rebuilds and respawns the server: the session replays only the edited
  crates, links a patch, and an agent `idealyst run-linked` loads into
  the server redirects the running binary's functions to it (each
  function's first instruction becomes a branch, swapped in by remapping
  the page). Dependents of the edited crate are not recompiled, so a save
  in a shared crate no longer waits on everything between it and the
  server binary (proposal: 13–23 s per CrewForge server save). Shape
  edits, generic / inline / `async` / `impl Trait` bodies, closures and
  `async` blocks, `main`, const values and anything that fails on the way
  still rebuild and respawn, reported as `decided` / `patch_failed` for
  target `server`; a patch is a `patch_built`, and `build-metrics.jsonl`
  records `hot patch: N function(s) redirected`. Experimental and off by
  default: `--experimental-build` turns it on together with the web's
  additive patches, and without it every server save rebuilds. Docs: "The server is patched in place" in
  `docs/hot-reload.md`.

- **Robot: `load_url` and cookies** (`robot-relay` minor, but a
  `RelayConfig` struct literal needs the new `relaunch` field;
  `run-android` minor: `RunArtifact::launched` and `relaunch_with_link`;
  `robot-test` minor; `idealyst-cli` patch). A test can boot the app at a
  URL and set the cookies the server sees on that boot (CrewForge B4).
  The relay serves `load_url {url}`, `set_cookie`, `get_cookies` and
  `clear_cookies` itself, so `call_verb` reaches them too: on web it
  drives the tab over DevTools (navigate, `Network.setCookie`, HttpOnly
  included) and answers once the new instance has connected; on Android
  `idealyst dev` relaunches the app with the link (`am start -S`). iOS and
  desktop answer that the session can't relaunch them, and the cookie
  verbs are web only. robot-test: `App::load_url` / `try_load_url`,
  `set_cookie(Cookie)`, `cookies()`, `clear_cookie(name)`,
  `clear_cookies()`, `LOAD_URL_TIMEOUT`. `idealyst test --web` keeps its
  browser's profile in the session's state directory
  (`.idealyst[/isolated/<key>]`), where the relay finds the tab, and
  removes it afterwards. Verified in real headless Chrome and with
  `idealyst test --web` on `robot-e2e-demo`. On Android the relaunched app
  stopped at the first navigator: the root cleared the one-shot launch
  slot once its synchronous mount was up, and a nested navigator that
  mounts after its screen's data loads opened its own initial — web reads
  the address bar there, a native host had nothing. The root now holds an
  unreached launch path on a host with no URL surface until a navigator
  resolves its end, or any navigation supersedes it, so a cold deep link
  opens the same screen on every platform (`runtime-vocabulary` patch;
  `docs/deep-links.md`). Verified with `idealyst test --android` on
  `robot-e2e-demo`.

- **Tab / Shift+Tab move focus on every platform, and a hardware Escape
  closes an iOS overlay with nothing focused** (`runtime-vocabulary`,
  `backend-linux`, `backend-ios-mobile`, `backend-android-mobile`,
  `backend-macos`, `host-mock`). New `IntrospectionOps::move_focus(node, forward)`: the
  platform's own focus traversal, which the robot's key `dispatch`
  mechanism (iOS, Linux) runs for a Tab nothing consumed — a `text_area`
  still types a plain Tab, as `UITextView` and GTK's `TextView` do. Linux
  emits `move-focus` on the GTK window (what its Tab bindings emit); iOS
  moves first responder among the window's enabled text inputs in tree
  order, wrapping (`imp::focus_traversal`) — the same stops a real
  hardware Tab moves between on iPhone, which UIKit does unaided (verified
  with `idb ui key 43`). Android's `native` key injection enters
  `dispatchKeyEvent` below `ViewRootImpl`'s input stage, so an unhandled
  Tab never got that stage's focus navigation; the injection now runs it
  (`focusSearch` + `requestFocus`), and `tab_moves_focus_between_fields`
  passes there too. macOS posted the robot's Shift+Tab as `"\t"` with the
  Shift flag, which the field editor reads as `insertTab:` — focus moved
  forward; it is now the back-tab character (U+0019) AppKit types for
  Shift+Tab (`backend-macos`). iOS: UIKit gathers key commands only from the first
  responder, so with no field focused and no app key listener an Escape
  reached no view of ours and an open overlay stayed open; while a
  dismissable portal is open the backend now makes its own invisible
  responder (or the app key responder) first responder whenever nothing
  holds it — on open and when a field resigns — never taking focus from a
  field. Tests: vocabulary `regression_dispatch_tab_moves_focus_in_the_
  platform_order`, `tab_that_is_consumed_or_typed_moves_no_focus`;
  backend-linux `robot_tab_traversal` (Xvfb); backend-ios-mobile
  simulator test `key_focus`; backend-android-mobile
  `tab_moves_focus_forward_and_shift_tab_backward_only`; backend-macos
  `regression_shift_tab_types_the_back_tab_character`; robot-e2e demo
  `tab_moves_focus_between_fields` on web, macOS, iOS and Android.

- **`on_focus` on `view` and `pressable`: keyboard focus within**
  (`runtime-shared`, `runtime-vocabulary`, `runtime-macros-expand`,
  `backend-web`, `backend-macos`, `backend-linux`, `backend-windows`,
  `backend-ios-mobile`, `backend-android-mobile`, `web-glue`, `host-mock`,
  minor; **wire:** `CODEC_VERSION` 8). `view(on_focus = |focused| …)` and
  `pressable(..).on_focus(..)` fire `true` when keyboard focus lands on the
  node or anything inside it and `false` when it leaves — focus-WITHIN, so
  a wrapping view hears the buttons it holds without becoming a tab stop.
  Only keyboard focus counts (Tab, programmatic focus: the `:focus-visible`
  rule the `FOCUSED` style state uses); a click that focuses a button does
  not, a text field counts on any focus. Each call is a transition. New
  capability `InputOps::install_focus_handler` (no-op default), type
  `runtime_shared::FocusWithinHandler`. Web: `focusin`/`focusout` +
  `:focus-visible`. macOS: first-responder changes of pressables and text
  inputs, reported up the superview chain. Linux: the window's
  `focus-widget` / `focus-visible`. Windows, iOS: the text inputs inside
  the view (pressables are not focus targets there). Android: the window's
  global focus listener (`RustFocusWithinListener`, new Kotlin class);
  pressables count under keyboard / D-pad focus. Not on the GPU, terminal
  and SSR backends. `ViewPrim` / `PressablePrim` gain an `on_focus` field
  (struct literals must add it); a bundle built against codec 7 is refused
  by an app on 8 and vice versa.

- **Robot `key` verb: press keys through each platform's real key path**
  (`runtime-vocabulary`, `runtime-shared`, `robot-test`, minor;
  `backend-web`, `backend-macos`, `backend-windows`,
  `backend-android-mobile`, `backend-ios-mobile`, minor; `host-mock`). `key {key, modifiers?,
  element_id?}` presses a key (Playwright names: `"Enter"`, `"Escape"`,
  `"Tab"`, `"ArrowDown"`, `"a"`, `"Meta+K"`, `"ControlOrMeta+K"`) to the
  focus, focusing `element_id` first, and answers `{mechanism}`: `native`
  on web (DOM `KeyboardEvent`s plus the default actions untrusted events
  lack: typing, Backspace, caret keys, Tab traversal, Enter/Space on
  buttons), macOS (posted `NSEvent`s), Windows (posted `WM_KEY*`) and
  Android (`KeyEvent`s to the decor view); `dispatch` on iOS and Linux,
  where the focused field's `on_key_down`, the app's `on_key` listeners
  and the field's text edit run instead, and an unconsumed Escape closes
  the topmost overlay with an `on_dismiss` as it does on every native
  backend — through `runtime_vocabulary::escape_dismiss`, the stack of open
  dismissable portals the portal handler keeps. robot-test gains `App::press_key` and
  `Locator::press_key` (and `parse_key`); MCP agents reach it through
  `call_verb`. New `IntrospectionOps::native_key` /
  `shortcut_modifier_is_meta` (defaults: none / Apple),
  `caps::{KeyChord, KeyPress}`, `Robot::press_key` → `KeyMechanism`, and
  `runtime_shared::key_input::deliver`. Fixed on macOS along the way: a
  `text_input` / `text_area`'s `on_key_down` never fired (Enter could not
  submit), and Escape never closed an overlay with an `on_dismiss`. Fixed
  on iOS: a `text_input`'s `on_focus` never ran (iOS installed no focus
  notifier — and so the robot saw no field focused and a window-level
  Backspace edited nothing), and a hardware-keyboard Escape (iPad, the
  simulator's keyboard) never closed an overlay — a focused field now
  offers an Escape key command while one is open, and the app key
  responder closes one for an Escape its listeners leave. See
  `docs/robot.md` → Keys.

- **Declare which platforms a robot test runs on** (`robot-test`,
  `robot-test-macros`, `idealyst-cli`, minor; `runtime-vocabulary`).
  `#[robot_test(platforms = [ios, android])]` (or `mobile` / `desktop` /
  `native`) marks a test that only means something there. Elsewhere it is
  never reported passed: the test is `<fn>::robot_only_ios_android`,
  `#[ignore]`d with the reason, and `idealyst test` asks the app its
  platform and runs exactly the ignored tests that belong there, so the
  rest count as `filtered out` (or stay `ignored`). The body moves into a
  module named for the fn, with `use super::*`. `App::platform()` /
  `try_platform()` return the app's `Platform`, over a new `get_platform`
  robot verb.
- **`scroll_into_view`: scroll nested scroll views to show an element**
  (`runtime-vocabulary`, `robot-test`, minor). A robot verb and
  `Robot::scroll_into_view` move every scroll view an element sits in, along
  the axes each scrolls, by the least that shows it in each and in the
  window; implemented once over the frames and scroll offsets every backend
  already reports. `Locator::scroll_into_view()` and `Locator::no_scroll()`
  in robot-test.

- **`HoverCard`: rich content on hover** (`idea-ui`, minor). `HoverCard(content
  = move || ui! { … }) { trigger }` wraps its trigger like `Tooltip` and
  opens a card of any content anchored to it (`side` / `align` / `offset`;
  kept on screen wherever `Tooltip` and `Popover` are). It opens after the
  pointer rests on the trigger for `open_delay_ms` (default
  `HOVER_CARD_OPEN_DELAY_MS`, 400) and closes after the pointer has left
  both trigger and card for `close_delay_ms` (default
  `HOVER_CARD_CLOSE_DELAY_MS`, 200), which lets the pointer cross the gap
  into the card. A hover-opened card has no backdrop, so the trigger and
  the page stay live; driving a `Popover` from hover flickered shut because
  its click-away layer covered the trigger. On touch a long-press opens it
  and a tap outside closes it; Escape closes it. The card has
  `Role::Tooltip`; `test_id` lands on the trigger wrapper and
  `card_test_id` on the card. Restyle the card through the `card` slot
  (`HoverCardStyles` / `HoverCardSlotStyles`). Keyboard focus on the
  trigger (Tab onto the button it wraps, through the new `view.on_focus`)
  opens it at once, and focus leaving closes it after `close_delay_ms`
  unless focus moved into the card; a click that focuses the trigger does
  not count. New docs page `/overlays/hover-card`.

- **`idealyst dev` says when the server's `cargo run` recompiles, and
  why** (`dev-events`, `idealyst-cli`, `dev-tui`, `dev-http`, `dev-reload`,
  `build-ios`, `mcp-server`). A new `server_recompiling` event fires when
  a full-stack server's `cargo run` compiles after the session's own build
  of it. The panel row and the page badge read `starting · cargo run is
  recompiling` instead of a bare `starting` with a growing clock, and
  `dev_status` shows `recompiling` on the target. At session start, every
  target dir is checked for a filesystem that drops the fraction of a
  second from a file time that is set (Docker Desktop's bind mount of a
  macOS folder). On such a filesystem cargo treats build-script output as
  newer than the build and recompiles most of the graph on every
  invocation. The session warns, names the dir and the fix (a
  container-local volume), and carries the same text as the event's
  `cause`. New `build_ios::target_gc::set_mtime_loses_subsecond`,
  `rounds_set_mtimes` and `rounded_mtime_cause`.

- **Chainable locator filters, fixtures, viewport control and patient
  waits in robot-test** (`robot-test`, `robot-test-macros`,
  `runtime-vocabulary`, `robot-relay`, `runtime-shared`, `backend-macos`,
  `backend-windows`, `backend-linux`, `mcp-server`).
  `app.role("TextInput").with_label("Email").within(Selector::test_id("login"))`
  — `with_label` / `with_text` / `with_role` / `with_test_id` / `within`,
  and a detached `Selector` — resolve as one `find_all_elements` query.
  `#[robot_test]` takes fixtures as parameters (`fn t(app: &mut App, user:
  &SignedIn)`, `robot_test::Fixture`: setup before the body, teardown after
  it, also on failure). New verbs `get_viewport` (`{width, height,
  breakpoint}`) and `set_viewport {width, height}` (desktop backends resize
  their window through the new `IntrospectionOps::resize_window`; elsewhere
  an error naming the runner's `--viewport` / a device), with
  `App::viewport` / `set_viewport` / `try_set_viewport` and the MCP
  `viewport` tool. `App::set_io_timeout` sets the per-call wait; each
  request carries it as `timeout_ms`, which the relay and the app's bridge
  honour. See docs/robot.md and the testing guide.

- **`idealyst dev --isolated <key>`: a second session beside the project's
  own** (`idealyst-cli`, `build-ios`, `dev-events`). Its target dirs and
  wrappers, server build, log, lock, metrics, staged bundle and
  `.idealyst/` port files move under `isolated/<key>/`, so a test runner
  or an agent runs beside the developer's session instead of being
  refused, at the cost of its own (per-key, reused) build cache. One
  session per key; the registry entry carries `isolated`. Refused for
  `--web` on a project without a server, whose `pkg/` every session
  shares. See docs/hot-reload.md, "A second session beside it".

- **`idealyst dev --app-env KEY[=VALUE]` and `--emulator <AVD|serial>`**
  (`idealyst-cli`, `run-android`, `build-web`). `--app-env` (repeatable)
  hands the app a variable on every platform — environment on desktop and
  the sidecar, `SIMCTL_CHILD_*` on the iOS simulator, `IdealystEnv` on
  Android, `window.IDEALYST_APP_ENV` in the browser
  (`build_web::app_env_script_tag`); app code reads one on any platform
  with `runtime_core::app_env("KEY")` (`runtime-shared`,
  `runtime-vocabulary`, `idealyst`). `--emulator` picks the Android
  device: `run-android`'s device choice now matches a requested serial or
  running AVD before taking the first online device, and waits for the
  emulator it booted rather than any device that is up. A full-stack web
  page under `idealyst test` now also gets `window.IDEALYST_TEST_DRIVER`.

- **`idealyst test`: several sizes, phone emulation, simulators, env and
  hooks in one run** (`idealyst-cli`, `backend-web`). `--viewport` takes a
  list (`390x844,820x1180,1440x900`) and the suite runs once per size,
  with a per-size summary and a non-zero exit if any fails; web builds and
  launches once and resizes the page between sizes, desktop apps relaunch
  at each size. The headless browser's page is sized over the DevTools
  protocol (`Emulation.setDeviceMetricsOverride`), so `--viewport 390x844`
  gives `innerWidth` 390 (headless Chrome's window stops at 500).
  `--device iphone-14` (and other presets) or `--mobile` emulate a phone:
  pixel ratio, touch input, mobile viewport and user agent, held for the
  whole run. On a page with touch input, web `tap_native` sends
  `touchstart`/`touchend` with the pointer events and the compatibility
  mouse events and click after them, suppressed by a prevented touch, as
  a mobile browser does. `--simulator A,B` (iOS) and `--emulator A,B`
  (Android) run the suite once per device. The test session runs as
  `idealyst dev --isolated test` by default (`--isolated <key>`,
  `--no-isolated`), beside the developer's own session of the project,
  and the runner drives the registration its own dev process wrote; a
  `--web` run of a project without a server stays unisolated.
  `--env KEY=VALUE` reaches the app on every platform (as `--app-env`),
  the dev session (a full-stack server) and the tests; `--before` /
  `--after` run shell hooks around the run. Tests read `IDEALYST_TEST_VIEWPORT`,
  `IDEALYST_TEST_DEVICE` and `IDEALYST_TEST_PORT`.

- **`on_back` / `add_back_handler`: the app sees Android's system Back**
  (`runtime-shared`, `runtime-vocabulary`, `runtime-core`,
  `backend-android-mobile`). `on_back(|| BackOutcome::Consume)` in a
  component keeps Back from leaving the app while it is mounted (a kiosk);
  `BackOutcome::Default` passes it on, and when every handler passes the
  platform does its default. Navigators take Back first, so a handler sees
  only the Back that would otherwise leave the app. Wired through the
  Activity's `OnBackPressedDispatcher` by the backend itself (no generated
  code changes); the callback is enabled only while a handler is
  registered and removed when the app stops. No-op on platforms without a
  system Back. New capability method `AppEnvOps::set_system_back_wanted`
  (default no-op) for backends that have one.

- **`keep_alive = true` keeps a backgrounded Android app running**
  (`run-android`, `build-ios`). In `[package.metadata.idealyst.app.android]`
  it adds a `specialUse` foreground service (with its permissions) that the
  Activity starts on create and that ends when the user removes the app's
  task. Without it Android's cached-apps freezer stops every thread of a
  backgrounded app within about a minute — timers, `server::Socket`, the
  async executor — until it is in front again. Device owners can still use
  `device_admin::start_keep_alive`, which also runs after boot.

- **`Modal` fixed `header` and `footer`** (`idea-ui`). Two optional
  closure props, `header = move || ui! { … }` and `footer = move || ui! { … }`
  (type `ModalSection`), render outside the modal's scroller, pinned to the
  top and bottom of the surface in every presentation. Once the content is
  taller than the height cap only `content` scrolls, so a long form no longer
  scrolls its title, close button and Save button out of view. Their looks
  are the new `header` / `footer` slots of `ModalSlotStyles`. The height cap
  is public as `modal_max_height(presentation, safe_height, top_offset)`,
  along with `MODAL_EDGE_MARGIN`, `MODAL_MIN_HEIGHT_FIT` and
  `SHEET_MAX_HEIGHT_FRACTION`. A modal without the new props renders as
  before.

- **`nfc` SDK** (`nfc`, new). Read and write NFC tags: `NfcSession::begin`,
  `next_tag().await`, then `Tag::read_ndef` / `write_ndef` / `transceive`,
  with a pure-Rust NDEF codec (`NdefMessage`, `NdefRecord::text` / `uri` /
  `mime` / `external`). Core NFC on iOS, `NfcAdapter` reader mode on
  Android, Web NFC on Chrome for Android, and USB PC/SC readers on macOS /
  Windows (Linux behind `linux-pcsc`). Example: `nfc-demo`.

- **The `nfc` capability and `[package.metadata.idealyst.app.nfc]`**
  (`build-ios`, `run-ios`). An app depending on `nfc` gets the Android `NFC`
  permission, the iOS `NFCReaderUsageDescription` and the Core NFC
  `com.apple.developer.nfc.readersession.formats` entitlement, and the macOS
  `com.apple.security.smartcard` entitlement. The new app block lists the ISO
  7816 application ids and FeliCa system codes iOS reports. Capabilities can
  now carry iOS entitlements, merged into `App.entitlements` with the
  associated-domains one; `LinksMetadata::entitlements_plist` is replaced by
  `LinksMetadata::entitlement` + `capabilities::entitlements_plist`.

- **`resizeable` and `screen_orientation` in
  `[package.metadata.idealyst.app.android]`** (`build-ios`'s app metadata,
  `run-android`). They set the main activity's `android:resizeableActivity`
  and `android:screenOrientation`; left out, Android's defaults apply.
  `resizeable = false` keeps a kiosk out of split screen and free-form
  windows, and so removes the desktop-window handle Android 16 tablets put
  on resizable apps, which could close an app even in lock task.

- **`device_admin::start_keep_alive` / `stop_keep_alive`** (`device-admin`).
  A `systemExempted` foreground service that keeps a device-owner app's
  process out of Android's cached-apps freezer, so its timers, server socket
  and reconnects keep running while it is in the background. Without it a
  backgrounded process is frozen within about a minute.

- **Hide, suspend and restore bundled system apps** (`device-admin`,
  `idealyst-cli`, `run-android`). `set_application_hidden` /
  `is_application_hidden`, `set_packages_suspended` /
  `is_package_suspended`, `enable_system_app` and
  `installed_packages(include_system)` (hidden apps and system apps removed
  at provisioning stay listed). Device or profile owner. Hiding or
  suspending the app itself, a lock-task package or the home screen fails
  with the new `Error::ProtectedPackage`; a missing package is the new
  `Error::NotInstalled` (both new variants, so exhaustive matches on
  `device_admin::Error` need arms). `idealyst android provisioning-qr
  --leave-system-apps` keeps bundled apps at enrolment.

- **Style setters take `signal()` / `memo()` handles** (`runtime-shared`).
  A variant or override source can be a kernel `Signal`, `ReadSignal` or
  `Memo`, and re-resolves the style when it changes.

- **`codeblock::rust`** (`codeblock`): a Rust lexer (`tokens`), a light
  and dark `Palette`, and `decorations` for a `code_editor`, so a Rust
  snippet highlights without a syntax-highlighting dependency.

- **`idealyst build --web --events-file <path>`** (`idealyst-cli`): writes
  the build's events, compiler diagnostics with file/line/column included,
  as JSON lines, the same objects `idealyst dev --events-file` writes.

- **`webview::register` is generic over the registry** (`webview`). A
  wasm32 host that is not the DOM backend (the wgpu simulator), or an
  app's generic `register_scene_extensions<H>`, gets the "not supported"
  placeholder instead of a compile error.

- **List and choose cameras and microphones** (`camera`, `microphone`).
  `Camera::devices()` returns every attached camera as
  `CameraDevice { id, label, facing }` and
  `CameraConfig::with_device(id)` opens one; `Microphone::devices()`
  returns `MicDevice { id, label }` and `AudioStreamConfig::with_device(id)`
  captures from one. Every backend behaves alike: listing requests the
  permission first (browsers hide devices until it is granted), labels are
  never empty and repeated names are numbered, and an id no device has is
  `NoCamera` / `NoInputDevice` rather than a fallback. Apple lists through
  `AVCaptureDeviceDiscoverySession`, Android through Camera2 /
  `AudioManager.getDevices` (+ `AudioRecord.setPreferredDevice`), web
  through `enumerateDevices` + an exact `deviceId` constraint, Linux
  through GStreamer's device monitor, Windows through
  `MFEnumDeviceSources`, and desktop microphones through cpal.

- **`wait_for_build`: an agent waits for a save to land** (`mcp-server`,
  `dev-events`, `dev-reload`, `idealyst-cli`). It reads the session's typed
  event stream instead of its log, answers at once when the build asked
  for is already in, and always returns by its timeout (`building` with
  progress if still running). Builds are tracked by a `cursor` (the
  event `seq`), since patches move no page generation. A failed build
  reports cargo's error, the rustc errors located, and the session's
  `dev.log`. New event `watcher_ready` says a watcher is taking saves, so
  a wait does not call a save `idle` while the watcher is still starting.

- **`rebuild_dev` returns a request number, and `wait_for_build` waits on
  it** (`mcp-server`, `dev-events`, `dev-reload`, `dev-server`,
  `idealyst-cli`). `POST /rebuild` answers `{ request, targets, … }`; each
  watcher reports the work that applies a request (new events
  `rebuild_requested` and `rebuild_taken`), so `wait_for_build` with
  `request: n` ends when that request's builds do. Two agents' requests
  no longer wait on each other: a request made while another's build runs
  is applied by the next build, which the first agent does not wait for.
  The runtime-server host takes the number on a `rebuild-request <n>`
  line before its `rebuild` line, which an older host ignores.
  `dev_server::spawn_change_loop_numbered` is the change loop taking
  numbered requests.

- **`run_dev` takes `metrics` / `metrics_diffs`, and `read_build_metrics`
  reads the records** (`mcp-server` 4). By session or by project
  directory; a summary per save by default, the full records with
  `detail`.

- **Hot patches report where their time went** (`dev-events`,
  `dev-reload`, `build-web`, `idealyst-cli`). New event `patch_step`
  reports each step (`decide`, `base-index`, `seed-wait`, `cargo`,
  `link`, `resolve`, `jump-table`, `scan-wait`, `install`, …) as it
  ends, so a patch that fails or is superseded still says what it spent.
  `patch_built.steps` now lists the same steps and sums to about its `ms`;
  waiting on seeds is `seed-wait`, no longer counted in `cargo`. Build
  metrics keep a hot patch's steps whatever its outcome and show them in
  `build-metrics.md`. `WasmPatchBuilder::build_crates_reporting` takes a
  callback for each step.

- **`device-admin` SDK: Android device-owner policy, and an iOS subset**
  (`device-admin` 0.1). An app that is the device owner can lock a kiosk
  app onto the screen (`set_lock_task_packages`, `set_lock_task_features`,
  `start_lock_task`), make it the persistent home screen, disable the
  keyguard and status bar, set user restrictions and global settings,
  install and uninstall APKs silently after checking the signing
  certificate (`install_apk`), reboot, wipe, and relinquish device owner.
  OS events (provisioning, admin, lock task, installs, boot) are queued on
  the device while the app's Rust side is not running and replayed to
  `events` listeners. On iOS, `start_lock_task` requests Single App Mode,
  and `managed_config` / `set_managed_feedback` exchange the MDM's app
  configuration. `examples/kiosk-agent` and `examples/kiosk-app` are a
  working pair; see the crate README.

- **SDKs can add manifest components and resources on Android**
  (`run-android`). New `[package.metadata.idealyst.android]` keys:
  `manifest_application` and `manifest_root` (XML fragments spliced
  inside `<application>` / `<manifest>`, validated at build time) and
  `res` (resource files compiled into the APK). See
  `docs/android-packaging.md`.

- **Android release signing, versionCode and kiosk attributes**
  (`build-ios`, `run-android`, `idealyst-cli`).
  `[package.metadata.idealyst.app.android]` takes a `signing` block
  (keystore, alias, password env vars), `version_code`, `lock_task_mode`
  and `home_launcher`. Every APK now carries a versionCode and versionName.
  The code is derived from `app.version` as major × 1,000,000 +
  minor × 1,000 + patch unless set explicitly, so `0.0.1` stays `1`.
  `idealyst build --android` now produces a signed APK at
  `dist/android/<name>-<version>.apk` with cleartext HTTP off; it used to
  stop at the `.so`. New `idealyst android provisioning-qr` prints the QR
  code that provisions a device-owner app, reading the receiver and
  certificate from the APK.

- **Android keeps cookies** (`backend-android-mobile`). `net`'s Android
  transport is a bare `HttpURLConnection`, which drops cookies unless a
  default `java.net.CookieHandler` is installed. The backend installs one
  (`RustCookies`) before the app mounts, so session cookies work as they
  do on the other platforms.

- **`idealyst dev --metrics` records what every save cost**
  (`idealyst-cli`, `dev-events`). One record per save and per initial
  build, appended across sessions to
  `target/idealyst/<package>/build-metrics.md` and `.jsonl`: the files
  saved and their kind, the tier chosen and why, each stage's time, every
  crate cargo recompiled with its compile time and cargo's reason, and the
  root causes (a changed file, a features/flags change, a first build at a
  new hash) apart from crates rebuilt only because a dependency was.
  `--metrics-diffs` adds each save's diff. New events `unit_built` (every
  session) and `unit_dirty` (under `--metrics`). See "Build metrics" in
  `docs/hot-reload.md`.

- **wgpu on a `graphics` view works on Linux (GTK4)** (`gpu-surface` 4.1.0).
  `gpu_surface::connect(ev, req, alpha, label).await` brings up a GPU on any
  `graphics` target — a swapchain natively, GTK4's lent GL context on Linux,
  WebGPU then WebGL2 on web — and the app presents with `begin_present` /
  `finish_present` the same way everywhere. A `GpuSurface` built on a GTK
  context now registers its framebuffer blit in GTK's render signal itself;
  before, only `gpu_surface::mount` did, so an app running its own wgpu loop
  on a plain `graphics` view stayed on the placeholder clear. The web
  `GpuSurface` gains `resize(size, scale)` to match native.

- **`idealyst mcp design` — an idea-ui design MCP** (`mcp-design-server`,
  `idealyst-cli`, `mcp-server`). A second stdio server with opinionated
  guidance for apps built on idea-ui: fourteen design skills (house rules,
  adaptive layouts, navigation, screens, layout, color and type, forms,
  states, overlays, brand, stylesheets, platform conventions, review),
  nine whole-screen recipes and four prompts (`design_screen`,
  `brand_theme`, `plan_navigation`, `design_review`). Every recipe is
  compiled against idea-ui and server-rendered at phone and desktop widths
  by `mcp-design-recipes-check`, so a served recipe can't drift from the
  API. Register it with `idealyst mcp install --design`. `mcp-server`'s
  `schema_minify` module is now public so both servers advertise the same
  trimmed schemas.

- **Agents drive the dev sessions a person started; `idealyst dev
  --no-watch` builds only on request** (`idealyst-cli`, `mcp-server`,
  `dev-events`, `dev-reload`, `dev-server`, `host-terminal`, `dev-tui`).
  Every `idealyst dev` registers in `~/.idealyst/dev-sessions/` with a
  token-guarded loopback control endpoint. `idealyst mcp`'s
  `list_dev_sessions` lists them all, new `dev_status` and `rebuild_dev`
  read and rebuild any of them, `read_dev_log` takes a `pid`, and
  `stop_dev` stops a person's session by signal with `include_external:
  true` (graceful, then SIGKILL after 10 s — for a hung one). Under
  `--no-watch` saves queue, and a rebuild request (`r`, `rebuild_dev`)
  applies them as one save. `run_dev` gains `no_watch` and
  `experimental_build`. The interactive panel now quits cleanly on an
  external SIGINT. See "Rebuilding only on request" and "Every session is
  reachable" in `docs/hot-reload.md`.
- **`idealyst dev --web --local --experimental-build`: a save that only
  ADDS items hot patches instead of rebuilding** (`idealyst-cli`,
  `dev-reload`, `dev-overlay`, `runtime-macros-parse`, `build-web`,
  `build-runtime-server`, `backend-web`). A new helper and the edit that
  first calls it, a new `#[component]`, a new type with its impls, a
  `stylesheet!`, a name added to an import list: nothing outside the
  edited crate can name them yet, so the patch carries them like any new
  code. Checked twice, and anything either check cannot prove rebuilds as
  before — from source (every existing item unchanged and in order, each
  new item of a kind that cannot change existing code, each new name
  unused wherever it can reach; a later save using the item from another
  crate rebuilds), and after the compile against the running module (no
  existing function renumbered by the insertion, no new writable
  `static`). On CrewForge: a `pub fn` added to `crewforge-core` 34 s →
  10–13 s, to `app-kit` 16.5 s → ~2 s, to a screen crate 8.9 s → ~1.9 s.
  Off by default; web `--local` only. See "Adding items" in
  `docs/hot-reload.md`.
 (`runtime-macros`,
  `runtime-core`). `axis_values! { impl ChipLook { Glow } }` (in the axis
  type's crate) or `axis_values! { pub trait AppLooks for ButtonVariant
  { Raised } }` (from any crate) adds values named like the built-ins —
  `ChipLook::Glow`, `ButtonVariant::Raised` — with each key derived from
  its name (`PillShape` → `"pill_shape"`), so no key string is written by
  hand. They work in props, restyle arms and `match` patterns. idea-ui's
  `ButtonVariant::Gradient`, the docs site's values and the Ink brand use
  it.
- **`Link(on_press = …)`** (`idea-ui`): a link that runs an in-app action
  ("Show 1 archived") instead of opening a URL. It draws as underlined text
  in the body color (`LinkStyles::text`'s new `action` axis) and renders as
  a `pressable` — a button to assistive tech, Tab-focusable and pressed by
  Enter / Space on web, with a soft tint while focused (the new `action`
  slot). A static `label` names it; a live one leaves the name to the text.
  `on_press` wins over `url`. Link also takes `test_id`, and idea-ui now
  exports `LinkStyles`, `LinkRestyle`, `LinkSlotStyles` and `LinkAction`.
- **`Switch(accessibility_label = …)`** (`idea-ui`): the switch's accessible
  name, defaulting to `label` — as Field's does. A labelled Switch is now
  named by its label too; before, its track had no accessible name.
- **`IconButtonRestyle::tone_variant`** (`idea-ui`): Button's helper for
  IconButton — an app variant value gets a recipe's fill per tone, the
  hover / press feedback and the glyph foreground, and `selected` keeps its
  accent fill over it.
- **Table row groups** (`idea-ui`, `table`). `TableGroup(id, title,
  header, actions, collapsed, tone, density, draggable) { TableRow … }`
  puts rows under a band row: one cell spanning the table in the new
  `RowTone::Group` tint, a collapse toggle (announced expanded /
  collapsed) when `collapsed = Some(signal)`, and trailing `actions`. In
  a `scroll_x` table the band's title stays at the scroller's left edge
  (past the frozen added columns) and its actions at the right edge.
  Collapsing keeps the rows in place at zero height — no rebuild. Each
  group is a row group (`<tbody role="rowgroup" aria-label>` on web). A
  group's rows reorder only among themselves; `Table(on_group_reorder =
  Some(cb))` puts a grip on each draggable band and drags the band with
  its rows (`cb(from, to)` over the draggable groups). Also:
  `Table(grip_on_hover = true)` reveals each row's grip on row hover
  (always shown where the primary pointer cannot hover);
  `TableRow(density = Some(…))` overrides the table's density for one
  row. Reorder already grabbed by the grip only, so a clickable first
  cell works on a reorderable row. SDK: `table_group` /
  `TableGroupPrim`, `is_group`, `set_row_collapsed` (a live zero-height
  row collapse; `TableCellClipPrim` clips the content of an auto-layout
  web `<table>`'s cells, which ignore `max-height`).

- **One-sided table inset** (`idea-ui`). `Table(inset_left = …)` /
  `Table(inset_right = …)` pad one edge of every row (and of the frame
  slots), overriding `inset_x` on that side; a side left at
  `TableInset::None` follows `inset_x`. Reactive, like `inset_x`. An icon
  column at an edge (`TableColumn::actions`, the selection and grip
  columns, any `CellPadding::Icon` cell) now keeps its compact padding
  instead of taking the inset, which squeezed its icon out of the fixed
  width.

- **`component_styles!`** (`runtime-macros`, `runtime-shared`,
  `runtime-vocabulary`): declare a component's styled sections once as
  named slots with component-level open axes; generates the registry key
  (`restyle`, `set_default`, `values`), typed axis keys with `define`, a
  restyle wrapper and per-instance `*SlotStyles` (`#[props(styles = …)]`
  adds the field). Restyles compose into slot sheets and premint; every
  linked component composes in the premint dump; `composed_slots()` names
  them for tooling. Guide: design-systems.
- **`websites/idea-ui-docs-branded`**: the idea-ui docs under a second
  design language installed only through restyles — the worked example of
  branding idea-ui (`idealyst dev --web --local` from its directory).
- **`ButtonRestyle::tone_variant`**, **`idea_ui_docs::app_with`** (a boot
  hook for a branded build) and the docs pages' restyle / app-value demos.

- **The table suite** (`idea-ui`, `table`). Every data table builds from
  `Table` / `TableRow` / `TableCell` alone:
  - **Column model** — `Table(columns = vec![TableColumn::new("name")…])`
    applies each column's width, `min_width`/`max_width`, `fill`,
    `resizable`, `pinned`, `align`, `truncate` and `padding` to every
    cell of the column, header and body. Frozen columns inset by the
    widths before them, and only the innermost draws the frozen edge.
  - **Resizable columns** — a header drag handle, revealed on hover,
    resizes the whole column live through a screen-owned
    `Signal<ColumnWidths>` (`column_widths`); `on_column_resize(id,
    Some(w))` on release, `None` on a double-click reset.
  - **Selection column** — `Table(selection = Some(set))` adds a
    tri-state select-all over the visible selectable rows and a box per
    `TableRow(id = …)`.
  - **Drag to reorder** — `Table(on_reorder = …)` adds a grip column and
    lift/slide/drop on the `dnd` SDK; `on_reorder(from, to)` over the
    draggable rows (`move_in_place`), within `reorder_group`. Frozen
    columns stay frozen while a row is lifted.
  - **Actions column** — `TableColumn::actions(id)` (fixed width, frozen
    right, `CellPadding::Icon`); `TableCell(padding = CellPadding::Icon)`
    without a column model.
  - **Empty state** — `Table(empty = Some("…".into()))` spans one row
    past the added columns.
  - **Sort headers** — `TableCell(sort = Some(SortState::Asc), on_sort =
    …)` draws the direction and asks for `SortState::next`.
  - **Cell tone** — `TableCell(tone = CellTone::Danger)` colours one value.
  - **Pager** — `TablePager` ("26–50 of 312 projects", a Rows picker,
    page numbers) for the footer slot.
  - **Live inset** — `TableInset::by_breakpoint(base, md, lg)`; the table
    re-pads in place instead of rebuilding.
  - **Narrow form** — `TableCards` lays rows out as cards from the same
    column specs (`CardSlot`: title, opposite, actions, labelled fields
    up to a cap, the rest behind "+N more"), virtualized with measured
    heights and `on_end_reached` paging.
  - SDK seams: `TableProps::columns` (a table-level `ColumnSpec` per
    column), `set_row_data`/`row_data`, `visit_rows_mut`,
    `row_cells_mut`, `push_cell_content`, `visit_cell_content`,
    `set_cell_hover`, `is_footer`, and `cell_span` is public.

- **`label_hint` on Field and Textarea** (`idea-ui`). A short muted note
  beside the label ("Full name  Optional"). The Field docs page now shows
  the `variant` shells (`Outline`, the filled `Contained`, `Bare`) side by
  side.

- **`z_index` style property** (`runtime-shared`, `css`, `wire`,
  `dev-client`, `dev-server`, `backend-web`, `backend-ios-mobile`,
  `backend-macos`, `backend-apple-core`, `backend-android-mobile`,
  `backend-linux`, `backend-windows`, `backend-cpu`, `backend-terminal`,
  `render-wgpu`). `StyleRules::z_index: Option<i32>` orders a node among
  its siblings: higher paints on top, ties keep tree order. It needs no
  `position`, a node with one contains its subtree (a descendant's
  `z_index` never lifts it past its ancestor's siblings), and where
  siblings overlap the one on top receives the pointer on every backend.
  Negative values count as `0`. `StyleRules::stacking_z()` is the
  effective value every backend writes (`position: Sticky` without a
  `z_index` stacks at `1`, the existing sticky raise), and
  `runtime_shared::style::z_paint_order` is the shared sibling order.
  Mechanism: CSS `z-index` on web/SSR; `layer.zPosition` with
  z-ordered `hitTest:` walks on iOS/macOS (sticky pins now also take
  the pointer where they cover content); `setTranslationZ` at 0.01 px
  per unit on Android; z-sorted paint and hit-test walks on GTK, Win32,
  CPU, terminal and the GPU engine. Animated `AnimProp::ZIndex` uses the
  same channel and scale; on Android that changes it from dp to the new
  0.01 px step. On Android, `button` no longer carries the Material
  theme's 2dp elevation and press lift (they painted every button above
  later siblings and overwrote its Z on press), so it loses that native
  shadow. On iOS/macOS a reactive anchor's layer is a
  `CATransformLayer`, so `z_index` on its children stacks against the
  anchor's siblings as web's `display: contents` does; portal containers
  are kept in paint order; macOS robot screenshots render in Core
  Animation paint order; a raised card's sibling shadow layer follows its
  zPosition; and macOS now drops a released subtree's animation state.
  A `z_index` on a virtualized item's root orders that row against its
  neighbouring rows on every backend, equal-z rows stacking in row order
  (on web and Windows rows used to stack in the order they scrolled in;
  on Android the per-row container no longer clips a row to its slot).
  An exhaustive `StyleRules` struct literal or destructure needs
  the new field (or `..Default::default()`).

- **`pressable` takes `on_hover`** (`runtime-vocabulary`). Pointer
  enter/leave on the pressable itself, installed like a view's, and
  carried over the remote-component wire (codec version 6). A hoverable
  row no longer needs a view wrapped around its pressable.
- **IconButton `label` and `tooltip`** (`idea-ui`). `label` is the
  button's accessible name, which screen readers announce and robot/e2e
  lookups match. `tooltip` wraps the button in a `Tooltip` and doubles as
  the name when `label` is unset (a Tooltip wrapped around an IconButton
  from outside cannot name it, because the button is built first).
- **`max_width` on Select and Autocomplete** (`idea-ui`). Caps the
  dropdown; option labels and descriptions wrap inside it. An
  Autocomplete's field-width floor never exceeds the cap.
- **SegmentedControl restyling** (`idea-ui`). `style` (the track),
  `segment_style` and `selected_segment_style` slot overrides per
  control, and `install_segmented_control_style` for the whole app (a
  prop wins over the installed slot). The selected slot's `color` also
  reaches the label on native.
- **Plain tables** (`idea-ui`, `table`). `Table(variant =
  TableVariant::Plain)` drops the card — no frame, rounded corners,
  header band or fill of its own — so the table sits on the surface
  around it with row dividers as its only lines. In a `scroll_x` table a
  frozen column draws its inner edge only while columns are scrolled
  beneath it (left once the offset passes 0, right while columns run on
  past the edge); only the frozen cells re-style, every other cell stays
  a static selection. Frozen cells paint `color-surface`, so a plain
  table belongs on that surface. `Framed` (the default) is unchanged.
  Underneath: `TableBound::on_scroll_edges` reports `table::ScrollEdges`
  for a scroll-x table, and `table::cell_application` reads a built
  cell's static application. `TablePrim` gained `ref_fill` (fill it with
  `None` if you build the payload yourself).

- **Table columns that fill the rest and truncate** (`idea-ui`, `table`,
  `runtime-shared`, `runtime-layout`, `css`, `backend-ssr`).
  `TableCell(flex = Some(1.0), truncate = true)` gives a column the width
  the others leave and ends its text in "…"; `max_width` caps a column.
  Either one on any column lays the table out as CSS grid columns on
  every backend: `width` columns fixed, `flex` columns sharing the
  leftover, `max_width` columns content-sized up to the cap, every other
  column at its content width. On web the table stays a `<table>` (grid
  display, `display: contents` rows and an explicit `<tbody>`, table
  roles). Tables that set neither keep the browser auto-table layout. New
  `TrackSize::FitContent` grid track and `table::ColumnTrack` /
  `ColumnSpec` / `TableCellProps::column`.

- **Collapsible takes a custom header, a trailing element and a chevron
  side** (`idea-ui`). `header = Some(el)` replaces the title inside the
  toggle (an icon, a name over a count). `trailing = Some(el)` sits at the
  end of the header row OUTSIDE the toggle, so its presses don't open or
  close the body (an "open in new tab" `IconButton`).
  `chevron_side = CollapsibleChevronSide::Start` puts the chevron first;
  `End` stays the default.

- **Menus can cap their width, and SubMenu entries carry a leading or
  trailing element** (`idea-ui`). `Menu(max_width = Some(px))` and
  `SubMenu(max_width = Some(px))` cap the panel, and labels longer than
  the cap end in "…". `MenuEntry::leading(|| …)` and
  `MenuEntry::trailing(|| …)` put an element before the label or at the
  row's end (a status mark), matching `MenuItem`'s `leading` /
  `trailing`. They are builders because a flyout rebuilds its rows on
  every open.

- **Robot hover and press, and Windows' missing capabilities**
  (`runtime-vocabulary`, `runtime-shared`, `robot-test`, `mcp-server`,
  `backend-web`, `backend-macos`, `backend-android-mobile`,
  `backend-windows`, `host-win32`). `ElementState` reports `hovered` and
  `pressed`, mirrored from the style state machine; `Robot` gains
  `hover_native` / `press_native` / `release_native` (MCP
  `pointer_native`), which drive the toolkit's own pointer events. Android
  refuses hover, since it has none. `runtime_shared::can_open_urls()` says
  whether the platform can open a link. On Windows, `flat_list`
  virtualizes, `text_area` is a multi-line field, and `text_input` takes
  values from code, a placeholder, live `secure`, `on_focus`, `state
  focused` and `on_key_down`. Links open, `observe_scroll_end` fires, and
  scroll and virtualizer handles work. See `docs/system-check.md` for
  the capability coverage gate and the conformance app's System check
  screen.

- **Web screenshots from the browser's own pixels** (`robot-relay`,
  `backend-web`, `dev-http`, `mcp-server`, `idealyst-cli`). The Robot's
  `screenshot` on web takes a `source`: `dom` (the DOM copied into an SVG;
  no user step), `tab` (a frame of the tab's screen-share stream, which the
  user starts once from the dev overlay's "Share this tab with the agent"
  button), `cdp` (the relay captures a tab in a browser the dev session
  launched, such as the headless web client, over the DevTools Protocol),
  or `auto` (`cdp`, else a shared `tab`, else `dom`). Each result names
  its `source`. The `dom` path now also carries `<canvas>` pixels, which
  came out blank. See `docs/robot.md`.

- **Windows Arm64 builds** (`build-windows`, `idealyst-cli`). `idealyst build
  --windows --arch arm64` cross-builds a native Arm64 app (and its SDK
  artifacts) with llvm-mingw, linking the C runtime statically; it fails up
  front with an install hint when the toolchain is missing. See
  `docs/windows.md`.

- **SDK-declared build products** (`build-ios`, `build-macos`, `run-macos`,
  `build-windows`). An SDK can name a dependency package the app must ship
  as a separate build product, and the CLI builds it for the app's target
  (features and env applied, in a shim workspace under the wrapper —
  `build_ios::sdk_products`) and places it. Windows:
  `[[package.metadata.idealyst.windows.artifacts]]` (`kind = "cdylib"`)
  ships `<lib>.dll` beside the `.exe`, and `run --windows` copies it with
  it. macOS: `[[package.metadata.idealyst.macos.bundles]]` (`cdylib` or
  `bin`) is wrapped into `<App>.app/<place>/<bundle>/Contents/{Info.plist,
  MacOS/…}` from templates in the package (`{{bundle_id}}`,
  `{{team_id}}`, a stable `{{uuid:<salt>}}`, …), universal when the app
  is, and `[package.metadata.idealyst.macos] app-entitlements` are added to
  the app's signature. Nested bundles are signed first with their own
  entitlements and the hardened runtime, and an app holding one is no
  longer signed `--deep` (dev `run` and `publish macos`). A declared
  bundle forces the dev run's `.app`. Documented in `crates/sdk/README.md`.

- **`#[derive(Tokens)]` — an app's own theme as plain structs**
  (`runtime-macros`, `runtime-macros-expand`, `runtime-vocabulary`,
  `runtime-core`, `mcp-catalog`, `catalog-scan`). Each field is a token
  (`Color`, `Length`, `f32`, or a `TokenLeaf` newtype) named by its
  kebab-case path (`accent.soft_bg` → `accent-soft-bg`), or a nested
  derived struct (a namespace, reusable under several fields). With
  `#[tokens(default = light)]` the struct is a theme: `AppTheme::install`,
  `set`, `follow_system(light, dark)` (declares both palettes for static
  render), `install_reactive(|| …)`, `.with(|t| …)` for variants, and
  `stylesheet! { pub Card<AppTheme> { base(t) { background: t.surface() } } }`.
  A misspelled token, an incomplete theme, or two fields colliding on one
  name fail to compile; fallbacks come from the `default` theme, so no
  value is restated. Every token is listed by the MCP catalog. See
  `docs/styling.md` ("Your own tokens").

- **Slider `thumb_icon`, Popover `min_width`, SegmentedControl `block`**
  (`idea-ui`, `idea-theme`). `Slider(thumb_icon = Some(ICON))` draws the
  icon centred in the thumb, tinted with the variant foreground; an icon
  thumb is 20 / 24 / 28 px (Sm / Md / Lg, `SLIDER_ICON_THUMB_DIMS`).
  `SliderSheets` gains `thumb_icon_sheet` — code that builds `SliderSheets`
  by struct literal must add it. `Popover(min_width = …)` replaces the
  hard-coded 180px floor (default still 180; `0.0` sizes to content).
  `SegmentedControl(block = true)` fills its container and splits it evenly
  between the segments, like Button's `block`.

- **Permissions robot controls** (`permissions`, dev builds only).
  `permissions::register_robot_controls()` adds `permissions.set
  {permission, status}` — `status()` reports the fake and `request()`
  resolves to it with no system prompt — `permissions.clear` and
  `permissions.requests` (what the app asked for).

- **Native input for the robot: `tap_native` / `drag_native`**
  (`runtime-vocabulary`, `backend-web`, `backend-macos`,
  `backend-ios-mobile`, `backend-android-mobile`, `backend-windows`,
  `host-mock`, `robot-test`, `mcp-server`; dev builds only). New
  `IntrospectionOps::hit_contains` and `native_pointer`: a tap through the
  platform's real event path (DOM events on web, posted `NSEvent`s on
  macOS, `MotionEvent`s on Android, posted window messages on Windows; on
  iOS, UIKit's hit test then the element's press). The verb refuses an
  invisible element, a point outside the window, and a covered element
  (naming what covers it). **`robot-test`'s `Locator::click()` now taps
  natively first** and falls back to the handler only where the backend
  has no native input; `dispatch_click()` is the old behaviour. MCP:
  `tap_native`, `drag_native`. Linux has no native tier yet.

- **Robot functions: tests call app and SDK code by name**
  (`runtime-vocabulary`, `runtime-macros`, `runtime-macros-expand`,
  `runtime-core`, `robot-test`, `mcp-server`, `location`, `connectivity`,
  `notifications`; dev builds only). `#[robot_fn]` on a free function adds
  `<name>::robot()`, registered with `runtime_vocabulary::robot_fn::register`;
  a test calls it with `call_function {name, args}` (arguments by parameter
  name, decoded with serde; a `Result`'s `Err` fails the call), and an
  `async fn` answers `pending` and is collected with `poll_function`, so a
  long call never holds the bridge. `list_functions` lists them with their
  docs and signatures. SDK test controls, registered with each SDK's
  `register_robot_controls()`: `location.set` / `location.clear` (a fake fix
  for `current()` and every `watch`, no permission prompt),
  `connectivity.set` / `connectivity.clear` (a fake network for `current()`
  and every `watch`), `notifications.log` / `notifications.clear_log` (what
  the app posted, with each outcome). While faked, the platform's own
  updates are dropped. The fakes compile only into robot builds
  (`robot_only!` / `robot_select!`). New verb `open_link {url}` delivers a
  deep link as the OS does. `robot-test`: `App::call_function` /
  `try_call_function` / `functions` / `open_link`, and re-exports `json!`;
  MCP: `list_functions`, `call_function`, `open_link`. The vocabulary's
  `robot` feature now enables `async-driver`. The demo suite calls a sync
  and an async function on web, macOS, iOS, Android and Windows. See
  `docs/robot.md` ("Functions").

- **`random` SDK: random numbers that are the same on every platform**
  (`random`, new). `random::range(1..=6)`, `float`, `bool`, `chance`,
  `shuffle`, `choose` and `u64` draw from a per-thread xoshiro256++
  generator seeded from OS entropy; `random::seed(n)` (or an owned
  `random::Rng::seeded(n)`) makes them reproducible, and a seed yields the
  identical sequence on iOS, Android, desktop and web — the generator and
  every derived operation are the crate's own integer arithmetic, not
  `Math.random` / `arc4random` / `java.util.Random`. `secure_bytes` /
  `secure_u64` read the OS cryptographic source (`getentropy`,
  `getrandom(2)`, `ProcessPrng`, `crypto.getRandomValues`) for tokens and
  keys. On web, entropy goes through web-glue, so using it keeps an app out
  of the hybrid (wasm-bindgen) build.

- **Theme effects: glows, colored shadows, an accent gradient**
  (`idea-theme`, `idea-ui`). `theme.effects` carries a resting shadow color
  (`effect-shadow`, read by `Card` `Elevated`), a hover/press glow per intent
  (`effect-glow-*`, cast by Filled `Button` / `IconButton` and faded in and
  out by the new `shadow_transition`), and an accent gradient
  (`effect-gradient-*`). The stock themes leave every glow transparent, so
  nothing changes until a theme lights them. `variant::Gradient` (opt-in via
  `ButtonSheetBuilder::add_variant`) paints the gradient, `Tone::glow` lets a
  custom tone glow, and stylesheets name the tokens as `t.effect.*`. See the
  theming guide.
- **`shadow_transition`** (`runtime-shared`, `css`, `backend-apple-core`,
  `render-wgpu`): `transitions { shadow: … }` animates a box shadow on web,
  iOS, macOS and the GPU backends, fading one in from or out to transparent.
  See `docs/styling.md`.
- **A Cyber theme on idea-ui-docs**: a Light / Dark / Cyber header toggle;
  Cyber is a neon theme built only from theme fields (colors, effects,
  radius, type, a monospace font).

- **Windows backend** (`backend-windows`, `host-win32`, `gpu-surface`): a
  Direct2D/DirectWrite scene renderer on a DirectComposition swapchain
  (opt-in, `IDEALYST_WINDOWS_RENDERER=d2d`); painted views get `on_touch`,
  `on_wheel` and `on_hover` with mouse capture for drags; OS file
  drag-and-drop; `ViewHandle::rect` / `on_layout`; reactive regions are
  `display: contents`; graphics surfaces and painted overlays stack in tree
  order. The host coalesces scheduler wakes behind queued input (the window
  went Not Responding behind slow frames).
- **Windows SDK backends**: `canvas-native` draws with Direct2D (every canvas
  and chart drew nothing); `codeblock` mounts one painted colored-runs leaf;
  `svg` renders through the backend's SVG image path; `clipboard` via
  `arboard` (shared with Linux); `connectivity` via WinRT
  `NetworkInformation`.
- **`spawn_async` no longer blocks the Windows UI thread** (`host-win32`,
  `connectivity`). Windows installed no `AsyncExecutor`, so every async SDK
  call ran to completion on the UI thread (a frozen window, or a hang when
  the future waited on another thread). The Win32 host now runs a
  cooperative executor on its scheduler, like the Apple and web ones; the
  Windows `connectivity` watch delivers on the UI thread through it.
- **The rest of the client SDKs on Windows**: `notifications` (toasts, with
  an AppUserModelID the host registers from the app's bundle id),
  `permissions` (notifications, location, camera, microphone), `webview`
  (WebView2; `WebView2Loader.dll` ships beside the exe through the new
  `build-windows` runtime-files metadata), `video` and `audio` (Media
  Foundation's Media Engine), `location` (`Geolocator`), `share`
  (`DataTransferManager`), `camera` (an MF source reader), `video-decode`
  (Media Engine frames), `screen-recorder` (`Windows.Graphics.Capture`) and
  `media-writer` (the MF Sink Writer). `examples/sdk-gallery` has a panel
  for each. Mechanisms per SDK: `docs/windows.md`.
- **`screen_recorder::PrivateLayer` on Windows** (`backend-windows`,
  `host-win32`, `screen-recorder`). It mounted inline, so every recording
  showed it. Its content now paints into a layered popup over the app's
  window, which a capture of the app never contains; while a recording runs
  the popups also carry `WDA_EXCLUDEFROMCAPTURE`, so full-screen and picked
  captures leave them out — and so does every other capture, screenshots
  included, for that time. Native controls inside the layer are still child
  windows of the app's and are recorded. The private layer is marked for
  re-review: its only user is the screenshare demo.
- **`video-decode` delivers a clip's audio on Windows and Linux**. `audio()`
  was `None` on both, so a recording of a clip had no sound. Windows taps it
  with a second (source-reader) decoder that follows the Media Engine's
  clock; Linux tees the GStreamer audio branch into a clock-synced appsink.
  Either way the PCM arrives as played, nothing while paused, the new
  position after a seek, unaffected by the player's mute; at rates other
  than 1× the samples are unstretched.
  `runtime_shared::driver::async_executor_installed()` reports whether a
  backend installed one.
- **Run Windows apps off Windows** (`run-windows`, `build-windows`,
  `idealyst-cli`): `idealyst run/dev --windows` cross-compiles and runs under
  Wine (`IDEALYST_WINE`) or on a real Windows machine over SSH
  (`IDEALYST_WINDOWS_REMOTE`), tunnelling the robot bridge back. Wine apps
  register in `~/.idealyst/apps-wine`; `idealyst test`, `#[robot_test]`, the
  MCP server's `list_apps` and `idealyst inspect` all search it, checking
  liveness by port (a Wine pid means nothing on the host). See
  `docs/windows.md`.
- **Robot `screenshot` on local-mount iOS, Linux and macOS apps** (only the
  dev-server sidecar answered it); `native-parity` pairs anonymous views by
  content rather than position; `zone-offset` falls back to the per-year
  rule where `SystemTimeToTzSpecificLocalTimeEx` is missing (Wine).


- **`text_input` `keyboard` hint** (`runtime-vocabulary`, every mobile and
  HTML backend, `idea-ui`). `keyboard = KeyboardKind::Email` (or `Phone`,
  `Number`, `Decimal`, `Url`) picks the on-screen keyboard: `UIKeyboardType`
  + `textContentType` on iOS, `InputType` on Android, `inputmode` +
  `autocomplete` on web and in SSR HTML. `Email`/`Url` also turn off
  auto-capitalize and auto-correct. Static or live; composes with `secure`;
  desktop backends ignore it. idea-ui `Field` forwards it as `keyboard`.
  See the `TextInput` section of `docs/primitives.md`.

- **`SelectOption` descriptions** (`idea-ui`). A Select or Autocomplete
  row can show a muted second line under its label: a hint, or a note on
  what picking the row does. Build it with
  `SelectOption::new(id, label).with_description(text)` (static or live).
  The line uses the muted text color and the small body size, like a
  Field's help text, and switches to the row's solid text color on the
  committed row. The Select trigger, the Autocomplete input and the
  multi-select summary still show only the label. Autocomplete's filter
  matches the description as well as the label. *Migration:* the new
  public field `description: Option<Reactive<String>>` breaks code that
  builds `SelectOption { id, label }` as a struct literal; use
  `SelectOption::new(id, label)` or add `description: None`.

- **`user_activity()` — an app-wide "the person is using the app"
  signal** (`runtime-shared`, `runtime-vocabulary`, every backend). A
  `ReadSignal<u64>` that ticks on any touch, click, key press, scroll,
  wheel or typing anywhere in the app, portals and modals included, so
  an idle clock (a kiosk's "Still there?", a session timeout, auto-lock)
  can be built from one effect. `add_user_activity_listener(f)` is the
  non-reactive form. Each backend observes input at the window level and
  never consumes, delays or reorders an event; ticks are throttled to one
  per frame; releases, pointer motion and hover don't count. Under
  runtime-server dev the device sends `AppToDev::UserActivity`
  (**wire protocol 23**). See `docs/user-activity.md` (per-backend
  mechanism and known limits) and `examples/user-activity`.

- **`Autocomplete(clearable = true)`** (`idea-ui`) — an ✕ left of the
  chevron that clears the selection: `on_change("")` in single-select,
  `on_selection_change(vec![])` in multi-select, and the typed text
  empties either way. It shows only while something is selected or
  typed. Before this there was no way back to "nothing selected", since
  leaving the field puts the selected label back. Default `false`.
  The disclosure caret is now lucide's `chevron-down` (Select's glyph,
  through the same shared helper) and flips 180° while the menu is
  open, as Select's does; it used to be a static `▾` text glyph. The
  input reserves a little more right padding at every size to fit it.
- **`SegmentedControl(size = …)`** (`idea-ui`) — `Sm`, `Md` (default) or
  `Lg`. Each size is the same height and font size as a Select, Field or
  outlined Button at that size, so the control lines up beside them in a
  toolbar; segment icons scale with it as Field's adornments do.
- **`idealyst catalog-json --scan`** — the full catalog without
  compiling the workspace: dependencies compiled (`--deps-only`), members
  read from source (see Changed). `catalog-json` also takes several
  project directories now.
- **`catalog-scan`** (crate) — reads a workspace's catalog entries from
  source by running `runtime-macros-expand` on the items carrying catalog
  macros, `macro_rules!` that expand to them included (an interpreter
  handles idea-theme's `tone!` and an app's own). It refuses, by name,
  what it cannot reproduce rather than dropping it.
- **`mcp_catalog::CatalogParts`** — a catalog as lists of entries from
  any source: read back from JSON, merged (`extend_replacing`), written
  by the same serializer `catalog_json()` uses.

- **The CLI installs from the registry, and `idealyst update` updates it**
  (`idealyst-cli` 1.6.0, `registry`). `idealyst-cli` and the 35 tooling
  crates it builds on are now published to `crates.idealyst.io`:
  `cargo install idealyst-cli --index sparse+https://crates.idealyst.io/index/ --locked`
  needs no environment variable or `.cargo/config.toml`. `idealyst update`
  checks the registry and, when a newer release exists, rebuilds it into the
  running binary's install root (`--check` only reports, `--version` picks a
  release). The CLI now versions on its own. `idealyst configure devcontainer` installs the CLI
  from the registry too. The release tool gained
  `[package.metadata.registry] also-watch` / `prepackage` for a crate built
  from files outside its directory (the CLI embeds `examples/welcome` and the
  Inspector). `README.md` "Installing the CLI", `docs/registry.md`.

- **`toggle(disabled = …)` and `slider(disabled = …)`**
  (`runtime-vocabulary`, `runtime-macros`, `render-wgpu`, `mcp-catalog`).
  The two primitives had no `disabled` input, so the vocabulary never
  called the host's `set_disabled` for them and every backend's native
  branch (`UISwitch` / `UISlider.enabled`, `NSSwitch` / `NSSlider`
  `setEnabled:`, GTK `set_sensitive`, Win32 `EnableWindow`, Android
  `setEnabled`, `<input type=checkbox|range disabled>`) was unreachable.
  They now take a `bool` or a live source, like `text_input`: the native
  inert state, the `DISABLED` style state bit, and a gate that drops
  `on_change` on every backend. On wgpu a slider disabled mid-drag stops
  tracking. Crosses to remote bundles (`CODEC_VERSION` 4, shared with
  `text_input` / `text_area` `disabled`).

- **`keyboard_avoiding_view` — content that stays clear of the soft
  keyboard, moving with the platform's own keyboard animation**
  (`runtime-shared`, `runtime-layout`, `runtime-vocabulary`,
  `runtime-macros`, `backend-ios-mobile`, `backend-android-mobile`,
  `backend-web`, `idea-ui`). A core primitive (a `view` plus `behavior`
  and `animated`): it measures how much of its own box the keyboard
  covers and either pads its bottom by it (`Padding`, default — the
  content area ends at the keyboard and `.safe_area(BOTTOM)` insets
  inside collapse, so a composer sits flush) or lifts itself (`Translate`,
  no relayout). iOS applies the change inside UIKit's keyboard animation
  block; Android drives `translationY` from the system IME animation's
  frames in Kotlin and lays out once per keyboard move; mobile web uses a
  CSS transition estimating the keyboard (browsers expose no keyboard
  animation). `keyboard_inset()` reports the keyboard's height and
  animation timing to app code. idea-ui's `Modal` wraps its card in a
  `Translate` avoider. Runtime-server dev relays it
  (`Command::MarkKeyboardAvoiding`, `AppToDev::KeyboardChanged`,
  PROTOCOL_VERSION 22). Android adds the Kotlin classes
  `RustKeyboardInsets` and `RustKeyboardAvoider`, so reinstall the CLI.
  New `Easing::control_points()`. `docs/keyboard.md`,
  `examples/keyboard-avoid`.
- **Inbound deep links on every target** (`runtime-shared`,
  `runtime-vocabulary`, `backend-ios-mobile`, `backend-android-mobile`,
  `backend-macos`, `backend-web`, `deep-link`). A link that launches the
  app opens the linked screen on the first mount; a link arriving while
  it runs goes through `runtime_shared::inbound_link` (observers,
  interceptors, then the navigators) and moves the navigators the way a
  web URL would. The run/build tools declare the app's links from
  `Cargo.toml`. `docs/deep-links.md`.
- **`spawn_then_in(&alive, future, callback)`** (`runtime-vocabulary`):
  `spawn_then` bound to an explicit `ScopeAlive`, for a handler whose own
  write rebuilds the control it is mounted on (the result used to be
  dropped). The new `spawn-then-handler-anchor` lint flags the
  unanchored shape.
- **`autofocus` on `text_input` and `text_area`, and `focus()` works
  before the field is on screen** (`runtime-shared`,
  `runtime-vocabulary`, `runtime-macros`, `backend-web`,
  `backend-macos`, `backend-ios-mobile`, `backend-android-mobile`,
  `backend-linux`, `idea-ui`). `TextInputHandle::focus()` /
  `TextAreaHandle::focus()` used to do nothing when called before the
  native field was in a window or document — which is exactly when an
  `on_handle` fill runs, since realize builds a subtree before inserting
  it, and a `Modal`'s content mounts into a portal later still. Apps
  worked around it with a timer (CrewForge's command palette waited
  100 ms). Now every backend focuses an attached field immediately and
  otherwise remembers the request and applies it once the field is
  attached: the DOM insert on web, `viewDidMoveToWindow` on macOS,
  `didMoveToWindow` on iOS, `onViewAttachedToWindow` on Android, `map`
  on GTK. A `blur()` first cancels it, and the latest request wins (one
  shared state machine, `runtime_shared::primitives::text_input::PendingFocus`).
  The macOS fields and the iOS text view are now framework subclasses
  (`IdealystTextField`, `IdealystSecureTextField`, `IdealystTextView`)
  for that hook; Android adds the Kotlin class `RustAttachFocus`, so
  reinstall the CLI. The wgpu, terminal and Windows backends still have
  no text-input handle. New `autofocus: bool` (builder `.autofocus(..)`,
  `ui!` `text_input(autofocus = true)`) focuses a field once right after
  mount, through the same `focus()`; the last autofocus field mounted
  wins. idea-ui's `Field`, `Textarea` and `Autocomplete` take an
  `autofocus` prop. Over a remote bundle `autofocus` crosses as a
  `focus()` call on the app's handle, which every app already answers,
  so no wire change.

- **A `virtual_grid`'s handle reports its scrollport** (`runtime-shared`,
  `runtime-vocabulary`, `backend-web`, `backend-macos`,
  `backend-ios-mobile`, `backend-android-mobile`, `host-mock`).
  `VirtualGridHandle::scrollport()` returns the box the cells show
  through and the thickness of each scrollbar that takes room from it
  (`Scrollport { width, height, scrollbar_width, scrollbar_height }`), and
  `on_scrollport(f)` calls `f` with it now and again whenever the grid
  resizes or a scrollbar appears, hides or changes style. Before this an
  app measured a wrapper view for the grid's visible width, which on a
  browser with classic scrollbars counts the vertical bar as visible
  content. Every backend reports it the same way: where scrollbars overlay
  the content (iOS, Android, macOS's default) the thicknesses are 0 and the
  scrollport is the whole box. The web reads `clientWidth` /
  `clientHeight` and follows a `ResizeObserver`; macOS reads the clip
  view's frame, which legacy scrollers shrink, and follows its frame
  notification. It crosses to remote bundles too (two `HandleCall`
  variants, appended). An app now tells a bundle which handle calls it
  answers (`remote::handles::HANDLE_CALL_LEVEL`, sent with each handle it
  fills), so a new bundle in an app built before this change answers
  `None` itself instead of sending a call the app can't decode, which
  would stop the bundle. Older bundles read the new fill unchanged. To fit a grid to its content, keep using
  `flex_grow: 0` + `flex_basis: auto` rather than a height computed from
  the scrollport.

- **Canvas layers in the draw order, and the canvas's size** (`canvas`,
  `canvas-core`). `Scene::texture(i)` draws layer `i` at that point in the
  scene, so anything drawn after it lands on top (an outline over a camera
  frame). Every renderer follows it, and Linux's Cairo renderer gains
  texture layers. A painter reads the laid-out size with `Scene::size()`
  and repaints on resize; renderers report it through
  `CanvasPrim::size_reporter()` (`SizeReporter`).
- **`qr` 0.1.0** — QR codes on every target, in three features. `scan`
  reads codes out of any live `MediaStream` (camera, screen) without
  opening a camera of its own, decoding off the main thread (a Web Worker
  on web, a thread on native) with the same pure-Rust decoder everywhere;
  `decode_rgba8` / `decode_luma8` read a still image. `generate` encodes a
  `QrMatrix` and exports it as an `.svg`, with no UI dependency, so server
  code can use it. `component` adds `QrCode`, the code drawn as vector
  rectangles in a `canvas`, square and centered in whatever box it gets.
- **`--simulator <NAME|UDID>`** (`idealyst-cli`, `run-ios`) on
  `idealyst run ios` and `idealyst dev --ios` picks the target
  simulator; without it the first booted one is used, as before.
- **`Switch(disabled = …)`** (`idea-ui`, `idea-theme`). The same shape as
  `Button`'s `disabled`: a `bool` that also takes a `Signal`/`rx!`. A
  disabled Switch never calls `on_change`, its track dims to the Button's
  disabled opacity (the Switch sheet's new `dimmed` axis, both reading
  `DISABLED_CONTROL_OPACITY`), and the host is told the track is disabled
  (native disabled and accessibility state). A live value enables and
  disables the switch in place.

- **`Checkbox(disabled = …)`** (`idea-ui`, `idea-theme`). The same as
  Switch's: a `bool` that also takes a `Signal`/`rx!`. A disabled Checkbox
  never calls `on_change`, whether the box or its label is pressed, its box
  (and the checkmark inside it) dims to `DISABLED_CONTROL_OPACITY` through
  the box sheet's new `dimmed` axis, and the host is told the box is
  disabled. A live value enables and disables it in place.

- **`Radio(disabled = …)` and `RadioGroup(disabled = …)`** (`idea-ui`,
  `idea-theme`). The same as Switch's. A disabled Radio never calls
  `on_select` and a disabled RadioGroup never calls `on_change`, whether the
  ring or the label is pressed. The ring (and its dot) dims through the ring
  sheet's new `dimmed` axis, and the host is told the ring is disabled. On
  a RadioGroup the prop applies to every option. A live value enables and
  disables them in place.

- **Update answers per app build** (`remote-bundle`, `ota-index`,
  `ota-publish`, `ota`, `ota-macros`, `ota-console`, `idealyst ota`). An app
  build's manifest (what it offers bundles) has an id, `Provides::id()`: a
  hash of the manifest and the compatibility rule's version
  (`remote_bundle::RULE`). Compatibility problems now serialize to JSON.
  - **`ota_index::resolve`** gives one build's whole answer: per bundle, what
    to run, the kill-switched releases, and why each release can or can't
    run. `choose` is now built on it.
  - **`idealyst ota manifest`** captures a build's manifest by linking the
    app's library. It registers the manifest at the release location
    (`manifests/<id>.json`, listed in `manifests.json`) and writes the
    build's precomputed answer (`resolved/<id>.json`). Every index change
    rewrites that answer, and an older answer never overwrites a newer one,
    because the index now records a `generation`. `idealyst ota resolve`
    repairs answers that a failed change left behind.
  - **Where `ota` gets its answer**, in order: the resolver
    (`resolver` in the settings: the id first, the full manifest
    only when it's unknown), then the build's precomputed answer, then the
    index. `Checks::answered_by` says which.
  - **Declaring the host functions** in the settings (`host_fns = "app::host_fns"`)
    gives the app and its registered manifest the same list.
  - **`idealyst ota publish`** names the registered builds a release won't
    reach, and **`status`** lists the builds and what each runs.
  - **The console** lists the app builds and shows a compatibility grid
    per bundle: each build against each live release, with the reason
    behind every ✗. It also names the builds a take-down moves.
  - **`ota-resolver`** (`crates/ota/resolver`) serves `POST /v1/resolve`,
    as a server or on AWS Lambda (`--features lambda`). A build reported
    through it writes files of its own (`reported/<id>.json`), so a burst
    of reports never contends for a shared file. The registry is read by
    listing, and `ota-publish` can now list objects over the `aws` CLI and
    signed HTTP. Each instance reuses the index for a few seconds.

  Breaking for code that builds `ota::Config` by hand: it gains `resolver`
  and `host_fns`.
- **The OTA console, take-downs, the kill switch and pinning**
  (`ota-console`, `ota-publish`, `ota-index`, `ota`). `crates/ota/console`
  is a self-hosted web page (an idealyst app with `#[server]` functions)
  over a release location in any S3-compatible store: each bundle's
  releases in the order apps choose them, with what each newly requires;
  take any release down, optionally with the kill switch (apps running it
  replace it at once, whatever their `apply` setting, falling back to their
  built-in copy or nothing); restore; pin a release ahead of newer ones;
  and an audit log of every action and CLI publish (`audit.json`). It only
  edits the index: apps never talk to it, and signing keys stay with the
  CLI. `ota-publish` gains these operations (`take_down`, `restore`, `pin`,
  `unpin`, `read_audit`) and S3 over signed HTTP for servers (`S3Http`,
  feature `s3-http`; checked against AWS's documented SigV4 example and
  MinIO). A pin is the order of `releases`, so older clients follow it;
  the kill switch needs `ota` 0.2.
- **`ota` status for apps** (`ota`): `Ota::bundles()` (each bundle's
  running release and where it came from, the newest it can run, what the
  updater is doing), `Ota::checks()`, and `Options::check_every` for
  scheduled checks. `crates/ota/demo` shows them: a macOS window whose
  bottom half is a remote component updated from a local MinIO.

- **Over-the-air remote components** (`ota`, `ota-index`, `ota-macros`,
  `ota-publish`, `idealyst ota`). `idealyst ota init` writes an app's
  release location and signing key into its `Cargo.toml`; `idealyst ota
  publish` builds, signs and publishes its bundles to an S3 prefix (or a
  directory), saying first what a release starts to require that older
  apps may lack; `rollback` and `status` manage them. In the app,
  `ota::start(ota::config!(), …)` runs the cached bundles at launch,
  downloads the newest release each bundle has that this app can run (from
  the next launch by default), fetches a component's bundle the first time
  it's shown, and reports `Status::AppUpdateRequired` when a release needs
  a newer app. Releases are static files behind a CDN: there's no server,
  and each app picks what it can run from the requirements every release
  lists. See `docs/ota.md`.
- **Several bundles in one app** (`remote-host`). `install_empty` and
  `RemoteApp::set(name, bytes)` / `remove` / `bundles` / `provides`: each
  remote component mounts from the bundle that exports it, and replacing
  one bundle remounts only its components. `RemoteApp::on_missing` hears
  about a component no bundle provides yet, which holds an empty place
  until one is set. `Loader::generation_of` (`runtime-vocabulary`) is the
  per-component remount counter this needs; it defaults to `generation`.

- **A release bundle lists what it requires of an app, and the app checks
  it before running the bundle** (`runtime-vocabulary`, `runtime-macros`,
  `remote-bundle`, `remote-host`, `idealyst build --remote`). The list holds
  each app component the bundle's reachable code builds and each prop it
  sets, each host function it calls, and each remote component it provides,
  with every type's structure (`Invoice{lines:list<…>,tax_percent:u32}`).
  Before, a `#[derive(Remote)]` struct that gained a field kept its host
  function's fingerprint and was misread; a prop the app lacked failed only
  when the screen mounted. Now the loader refuses the bundle at load with
  `LoadError::Incompatible`, naming every problem.
  `remote_host::remote::provides(&host_fns)` and `remote_bundle::check` let
  an update server or client pick a bundle an app can run before
  downloading it, and `idealyst remote inspect` prints the list. The code
  that computes the list is stripped from the release afterwards: the
  showcase's release is the same size brotli'd (130.9 KB) and 6% smaller raw.
  Bundles are now linked with `--export-table`. `LoadError` is now
  `#[non_exhaustive]`.

- **Release builds and signatures for remote-component bundles**
  (`remote-host`, `remote-bundle`, `remote-abi`, `runtime-vocabulary`,
  CLI). `idealyst build --remote` builds every bundle an app declares
  under `[package.metadata.idealyst.remote]`, each a library crate in its
  workspace, the app's own included:
  - checks it imports only what the loader provides (web bindings or
    native code are named);
  - stamps its name, crate, version and codec version;
  - signs it with `--sign-key`;
  - writes `<name>.wasm` and `<name>.json` (size, SHA-256, signing key).

  `idealyst remote keygen|sign|verify|inspect` handle the keys and
  bundles built elsewhere. A signature is an Ed25519 custom section
  covering every other byte. An app opts in with
  `remote_host::remote::install_with_options(.., Options { trust, .. })`:
  `Trust::default().key(..).require_signature()` refuses unsigned,
  foreign-key and tampered bundles at install and at every reload. The
  loader is now published, renamed `remote-host` (it was `stream-host`),
  with `remote-bundle` and `remote-abi`. See "Shipping bundles" in
  `crates/streaming/README.md`.

- **The dev session shows who is connected to the Robot relay** (`idealyst
  dev`, `robot-relay`, `dev-events`, `dev-tui`). The relay now tracks
  every app connected to it, not only the one it drives. When the active
  app disconnects, requests go to the newest app still connected; before,
  a second tab that stayed open was left unreachable. Three new events,
  all additive to schema v1: `robot_relay` (the bridge port, or why the
  relay could not start), `robot_apps` (the apps connected now, each with
  its platform and browser) and `server_down`. In the `--interactive`
  panel, the header shows the bridge port, and on a terminal at least 128
  columns wide the apps sit in a second column to the right of the build
  rows; on a narrower one they go under the saves. Native apps now report
  their real platform (`macos`, `ios`, …) to the relay instead of
  `native`. Web apps report their browser instead of the crate name
  `backend-web`.
- **`--robot-port` / `robot_port` pins the Robot relay's bridge**
  (`idealyst dev`, `configure`, `mcp-server`). For devcontainers: inside
  a container the pinned bridge listens on every interface, and
  `idealyst configure devcontainer` forwards the port (labelled `idealyst
  robot bridge`). The session also writes `<project>/.idealyst/robot.json`,
  and `idealyst mcp` reads it from its working directory or any directory
  above. The MCP server on the host can then find the app in the
  container, checking that the port answers rather than the container's
  pid. If the port is taken, the session warns and falls back to a random
  port. See `docs/devcontainer.md`.
- **A web page reaches the Robot relay on its own origin** (`backend-web`,
  `dev-http`, `server`, `idealyst dev`). The relay listens on a random
  loopback port of the dev process, and the page used to dial only that
  `ws://127.0.0.1:<port>` — unreachable from a host browser when
  `idealyst dev` runs in a devcontainer that forwards just the app's
  port, so every robot verb answered "no app connected to the relay".
  The page now dials `/__idealyst/relay` on its own origin first (`ws:`
  or `wss:` from the page's scheme), then the injected URL. The dev web
  server (`--web --local`) and a full-stack server built on
  `server::router()` (told the relay's address in `IDEALYST_DEV_RELAY`)
  splice that path to the relay. Native apps, `idealyst test`, the
  Inspector and the MCP server are unchanged: they still use the relay's
  TCP bridge (`--robot-port`, `robot.json`). A server not built on
  `server::router()` has no proxy, so its page falls back to the
  loopback URL. See "The Robot relay" in `docs/devcontainer.md`.
- **The page shows its Robot connection** (`backend-web`, `dev-http`).
  The dev overlay gets a line above its badge: connected, connecting, or
  the URLs the page tried with their close codes and when it retries.
  Before, a page that could not reach the relay showed nothing, and the
  only sign was the MCP server's "no app connected to the relay".

- **Generic host functions** (`runtime-vocabulary`, `runtime-macros`,
  `runtime-core`). A `#[host_fn]` can now be generic, and a remote
  bundle can call it with types the app has never compiled. A parameter
  bounded by `Key` (compare, hash, clone) runs in the app as the key's
  order-preserving bytes, one compiled copy for every key type. A
  parameter bounded by `Opaque`, or not bounded at all, is carried
  unread. A `Numeric` parameter is compiled for each number type. The
  new `#[derive(Key)]` gives a struct or enum `Key` together with
  `Eq`, `Ord` and `Hash` from the same fields. A parameter bounded by
  another trait runs for the app types the app lists with the new
  `host_fn_instances!`. A bundle calling an unlisted one is stopped, with
  an error naming it. Closures are refused at compile time, with the
  reason. Sorting 200k items by a
  two-field key through the app takes 67 ms from a bundle, against
  196 ms in the bundle itself. See "Generic host functions" in
  `crates/streaming/README.md`; the showcase's Tools tab calls one of
  each kind.

- **A `virtual_grid` can fit its content** (`runtime-shared`,
  `runtime-layout`, `backend-ios-mobile`, `backend-macos`,
  `backend-android-mobile`). On iOS, macOS and Android the grid now
  reports its content size to layout, the way the browser already did
  for the web grid. Styled `flex_grow: 0` and `flex_basis: auto`, the grid
  is exactly as tall as its rows on every backend. A browser with
  classic scrollbars adds the horizontal scrollbar to that height, so the
  last row is never covered and the grid does not scroll vertically. You
  no longer pin a parent to `rows × row_height` with a scrollbar
  allowance. Before this change a native grid had no content size, so
  `flex_grow: 0` made it 0 tall. Unstyled grids still fill their parent.
  The shared helper is `GridMetrics::intrinsic_size`; native backends
  install it with `runtime_layout::grid_intrinsic_measure` and measure
  again when the data changes.

- **`idea-ui`: `ModalPresentation::Top`, a top-anchored modal.** The
  card's top edge sits a fixed distance below the top of the safe area,
  and the card grows downward as its content grows. A `Centered` modal
  re-centers on every height change, so in a command palette the search
  field moved under the caret as the results filtered (35px of growth
  moved it up about 17px). The new `ModalProps::top_offset` sets the
  distance in DIPs. It defaults to 15% of the safe height and shrinks on
  a viewport too short to fit it. A top card is width-capped like a
  centered one, is capped to the height below the offset, then scrolls,
  and drops a few DIPs into place. Recipe: `modal_command_palette`. Code
  that `match`es `ModalPresentation` exhaustively needs a `Top` arm.

- **`runtime_core` re-exports `GridPlacement` and `OverscrollBehavior`**,
  so `StyleRules::grid_row` / `grid_column` / `overscroll_behavior` can be
  filled without a direct `runtime-shared` dependency. A compile test
  destructures `StyleRules` exhaustively through `runtime_core`, so a
  future field whose type is not re-exported fails the build.
- **`idea-ui`: `typography_kind::H4`, `H5`, `H6`**, continuing the heading
  ramp on the theme's body size tokens (no new theme fields), with
  `Role::Header` like H1–H3.
- **`idea-ui`: an optional tone takes a bare marker** — `tone =
  tone::Danger` in `ui!`, `tone::Danger.into()` in a struct literal — for
  built-in and `tone!`-declared tones. `Some(tone::X.into())` still works.
- **`idea_ui::{AnchorTarget, ElementSide, ElementAlign}`** re-exported
  next to the Popover API.
- **`server::base_url()`** returns the configured server base URL
  (trailing `/` removed; `None` before `configure`), for building
  download or open links to the app's server.
- **`stylesheet!` accepts `///` doc comments** (they land on the
  generated builder) and `#[cfg]` / lint attributes (applied to every
  generated item). Generated items carry docs, so sheets compile under
  `deny(missing_docs)`. Editing a sheet's doc comment changes its premint
  class hash, consistently at dump and runtime.

- **`idealyst check` checks the server half.** A full-stack project
  (`server_bin` / `server_manifest`) now gets one more check after the
  per-triple client sweep: its server, on the host, with the `server`
  feature — the `#[server]` bodies and the db layer behind them, which no
  client triple ever compiled. Until this there was no single command
  that checked such a project. `--server` asks for it under a narrowed
  `--platform`; `--no-server` skips it. The selection (package, manifest,
  feature, bin) is the one function `idealyst dev` builds from, so the
  check cannot be green about a binary the dev loop does not run.

- **`idealyst dev --shared-target`** builds the project's server into the
  workspace's own `target/` instead of the isolated
  `target/idealyst-dev-server/`, so the dev server, `cargo test` and
  `cargo check` hold one copy of every dependency and warm each other.
  The isolated default stays: it keeps an IDE's background `cargo check`
  off the dev server's build lock. On an unattended box that lock is a
  feature — it serialises the only two builds in the tree instead of
  letting them run concurrently into swap — and the isolation had cost
  every CrewForge box a second and third cold compile of the same crate.
  "Workspace" is the CARGO workspace the app sits in, resolved through
  `cargo metadata` — for a member crate that is the root's `target/`,
  never `<app crate>/target/`, which is a third cold directory that
  nothing else builds into.

- **`server`'s client surface is present on every build — the `server`
  feature is now additive.** `configure`, `ClientConfig`, `use_socket`,
  `use_sse`, `batch`, `with_cancel` and `Socket::connect` no longer
  disappear when the feature is on; the feature ADDS the axum router,
  `accept`, the extractors and the rest, and takes nothing away.

  Why it matters: cargo unifies features across a workspace, so a
  project whose server binary and app crates shared one saw
  `server::configure` stop resolving in any combined host check —
  `cargo check --workspace`, rust-analyzer. The only defence was to exile
  the server binary into a second workspace with its own lockfile and its
  own target directory, and the price of THAT was every host dependency
  compiled twice: measured on CrewForge, 92 of 384 shared crates resolved
  to different versions across the two lockfiles, so nothing one build
  produced ever warmed the other, and every fresh cloud box paid a
  344-crate cold build before its first test ran.

  `Socket` is one type over either transport now (an internal enum) rather
  than two definitions behind opposite cfgs. One consequence:
  `Socket::sender()` exists on a server build and panics if called on a
  socket handed to an `accept` handler — that socket has no detached send
  half, and asking for one is a programming error rather than a runtime
  condition. Nothing that compiled before can reach it.

- **`on_end_reached` on `scroll_view` and the virtualizer** — a scroller
  can now say when the reader has arrived at its end, which no app could
  previously work out: `on_scroll` reports the content OFFSET, and "how
  much is left" needs the viewport and content extents too, neither of
  which is reachable. Load-on-scroll, a progress rail, a sticky "you are
  here" were all unbuildable on top of a scroller. `end_reached_threshold`
  (logical px from the end, `0` by default; a screenful is the usual
  choice for prefetching) says how early to fire.

  The arm/re-arm rule lives in `runtime_shared` as `EndReach`, not in the
  backends, so all three cannot disagree about it. It is EDGE-TRIGGERED —
  a scroller resting at its end delivers an event per rubber-band twitch,
  and firing on each turns "load the next page" into a request storm — and
  it RE-ARMS on leaving, which is what serves a list that grew because of
  the last arrival. Content that fits its viewport never fires.

  Answered today by the **iOS-mobile, web and macOS** backends — macOS
  observes the same clip-view bounds notification `on_scroll` rides, as
  its own observer (NSNotificationCenter takes any number, so unlike
  iOS's single `UIScrollView.delegate` nothing has to be shared), and
  one observer serves both `scroll_view` and the virtualizer since both
  wrap an `NSScrollView`. `ScrollOps::observe_scroll_end` is a defaulted
  no-op on Android, Linux and Windows, so there this never fires and a
  list that ONLY grows this way stops growing rather than degrading. The
  primitive's docs name which backends answer.

- **`flat_list().safe_area(sides)` — a windowed list can inset its own
  content.** `scroll_view` has had `safe_area` since the inset work; the
  virtualizer never did, so a list reaching the bottom of a phone screen
  had two bad choices: lay it out ABOVE the home indicator and leave a
  dead band it stops short of, or lay it out under one with no inset and
  hide the last row behind it. What a native list does is neither — it
  occupies the whole screen and insets its CONTENT, so rows scroll under
  the indicator and the last one is still reachable.

  Same three-state contract as its `scroll_view` counterpart (`None` is
  silence, `Some(NONE)` an explicit opt-out) and the same mechanism on
  iOS: `contentInsetAdjustmentBehavior`, delegating to the scroll-view
  implementation rather than restating it. A virtualizer's node IS a
  `UICollectionView`, which IS a `UIScrollView` — the same fact that
  lets the two report identical offsets for one gesture — so the two
  surfaces cannot drift into different answers about what a safe-area
  inset means. A documented no-op elsewhere.

- **`scroll_view().always_bounce(false)` — no spring when there is
  nothing to scroll.** UIKit splits the question in two (`bounces` /
  `alwaysBounceVertical`) and the framework only exposed the first. It
  also turns `alwaysBounce*` ON for every scroller it makes, so short
  content still feels live — right for a PAGE, wrong for a bounded pane
  whose content usually fits, which then rubber-bands under the finger
  and says "this scrolls" when it does not.

  Three-state like its neighbours (`None` is silence, the backend's
  default stands), additive, and independent of `bounces`: a scroller
  that says `always_bounce(false)` keeps the platform spring for content
  that genuinely overflows. Implemented on iOS, a documented no-op
  elsewhere — no other backend bounces an unscrollable pane in the first
  place.

- **A modal no longer bounces when its content fits.** `Modal` sets
  `always_bounce(false)` on its scroller. The case that named it is a
  bottom sheet: sized to its content and capped, its usual state is
  nothing to scroll, and a downward drag on a sheet is the gesture a
  reader expects to dismiss it — so the bounce read as that gesture
  failing. A modal whose content IS taller than the cap still springs at
  its ends.

- **`ModalProps::sheet_slide` — an app can drive the sheet surface
  itself.** Hand the modal an `AnimatedValue<f32>` and it uses that as
  the surface's translate-Y instead of making its own: drag-to-dismiss,
  a snap point, a peek state. The modal keeps the enter and exit tweens
  and resets the value to the entry offset at the start of each open
  cycle; between those, whatever the app writes lands on the surface.
  Units are DIPs below the resting position, so positive is down, toward
  the edge a sheet leaves by — and because the exit tween starts from
  wherever the value is, releasing a drag past your own threshold and
  flipping `open` false continues the travel instead of snapping back
  first. `None` (the default) is unchanged behaviour.

- **Two-axis `scroll_view`** (`runtime-shared`, `runtime-vocabulary`,
  `runtime-layout`, `runtime-macros-expand`, `backend-web`,
  `backend-ios-mobile`, `backend-macos`, `backend-android-mobile`,
  `backend-linux`, `backend-windows`, `backend-terminal`, `render-wgpu`,
  `backend-ssr`, `wire`, `dev-client`, `dev-server`, `mcp-catalog`).
  `scroll_view(axis = ScrollAxis::Both)` scrolls content that overflows in
  both directions: the content is laid out unconstrained on both axes
  (`LayoutTree::set_overflow_scroll_axis`), `on_scroll` reports both
  offsets, and `Position::Sticky` children pin on both axes at once, so a
  `top: 0` + `left: 0` corner stays put whichever way the reader scrolls.
  `.horizontal(bool)` is still the one-axis spelling. Mechanisms:
  `overflow: auto` on both axes (web), a `UIScrollView` with directional
  lock (iOS), an `NSScrollView` with both scrollers (macOS), a new
  two-axis `RustTwoAxisScrollView` (Android), a two-way
  `GtkScrolledWindow` (Linux), and the painted scrollers on Windows, the
  GPU engine and the terminal. The terminal backend now implements
  `Position::Sticky` (it rendered sticky as relative), and the GPU engine
  pins a sticky node from its first mount (it pinned only after a later
  restyle).
- **`Table(scroll_y = true)` — a pinned header** (`idea-ui`, `table`). The
  rows scroll inside the table's own height and the leading header rows
  stick to the top. Bound it with `max_height = Some(px)` or let it fill
  a bounded parent. With `scroll_x` the table owns ONE two-axis scroller,
  so the header pins to the top while frozen columns keep pinning to the
  sides, and a frozen header cell (the corner) pins both ways, stacked
  above the header row, which is stacked above the body (`z_index` 3 / 2
  / sticky's 1). In the SDK: `TableProps::scroll_y`, a vertical or
  two-axis scroller, and the separate border model on web.
- **`Table(inset_x = …)` — an edge inset** (`idea-ui`). Sets the outer
  padding of every row's first and last cell (and the frame slots) so
  the row dividers run the table's full width while the text keeps a
  page margin: `TableInset::{Xs, Sm, Md, Lg, Xl, Xxl}` (spacing tokens,
  preminted) or `TableInset::Px(f32)` for an exact margin.

### Changed

- **Seven `idea-ui-layout` components are declarative** (`idea-ui-layout`;
  #4246). `FieldGrid`, `FieldGridRow`, `Toolbar`, `DialogFooter` and
  `SheetHeading`, with two private toolbar badges, are
  `#[component(declarative)]`, so the design tools can read them as data.
  Their look, props, defaults and docs are the same and `ui!` calls need no
  edit. Each function now takes its props as parameters, so code that calls
  one outside `ui!` with a props struct (`Toolbar(ToolbarProps { .. })`) has
  to use `ui!`.

- **`idealyst run android` / `dev --android` apps run in the runtime's `IdealystActivity`**
  (`backend-android-mobile` minor, `build-android` minor, `run-android` minor; #3040). The CLI
  generated its own `MainActivity` and a `NativeBridge` in the app's package, a second copy of
  every Activity dispatch (launch link, `onNewIntent`, activity and permission results,
  configuration changes, `onDestroy`) beside `IdealystActivity`'s. Its `MainActivity` now
  subclasses `io.idealyst.runtime.IdealystActivity`, adding only the launch-screen theme, the
  keep-alive service and the status-bar color, and the local and GPU wrappers export the
  fixed-package `Java_io_idealyst_runtime_NativeBridge_*` natives, the ones
  `idealyst::android_entry!` emits. `IdealystActivity` sets the `IDEALYST_*` pairs of the
  application's `io.idealyst.env` meta-data (`KEY=VALUE;…`) in the process environment before
  `attach`; the CLI's dev env, the Robot relay URL included, rides it, replacing the
  `IdealystEnv` / `IdealystRobotRelayUrl` meta-data and the `setEnv` / `setRobotRelayUrl`
  natives. `BuildArtifact::jni_package` is `io_idealyst_runtime` for a local or GPU build. The
  runtime-server client keeps its own Activity and bridge.

- **A pinned `ActionBar` stays at the screen's foot while the keyboard is up** (`idea-ui-layout`
  minor). It folds away under the keyboard instead of riding on it inside a
  `keyboard_avoiding_view`, where it read as the next field. Rule `action-bar`.

- **A `Flow` step's heading sits closer to the page header, and a step without a description
  draws no line for one** (`idea-ui-layout` minor). `FlowHead` is padded `sm` above, not `lg`.

- **idea-ui's Alert, Tag and Toast are redesigned** (`idea-ui` minor).
  - **Alert** draws a leading icon picked from its tone (a check for Success, a triangle for
    Warning, an exclamation circle for Danger, an `i` circle otherwise). The new `icon: AlertIcon`
    prop turns it off (`AlertIcon::None`) or swaps the glyph (`AlertIcon::Custom(data)`); a live
    `tone` swaps the glyph in place. The banner stretches across a column parent instead of
    hugging its title. Its tree is now `root → [main → [icon, content → [title, body]], action,
    close]`: a restyle of `content` still reaches the title/body column, and the new `main` and
    `icon` slots style the row and the glyph.
  - **Tag and Alert draw a 1px border on every variant.** Soft is edged in the tone's border
    color (its 50-shade tint alone barely showed on a white page), Filled in its own fill, Ghost
    in transparent, so Filled, Soft and Outlined pills in one row are the same height.
  - **The built-in close is a vector ✕** on Tag and Alert, dimmed until hovered. The `glyph`
    slot now styles an icon: set `width`/`height` and `color` there, not a font size.
  - **A Tag pill is taller** (an 18px label line), so its label and ✕ aren't cramped.
  - **A toast sits on an opaque, shadowed card** (the new `ToastStyles::surface` slot), inside
    the enter/exit animation. In the dark theme a Soft toast's fill is a 16%-alpha wash, so the
    page used to show through it. `Toast::new` now defaults to the neutral tone its docs promised
    (it was Primary).

- **`idealyst dev` builds a full-stack project's server at lower CPU
  priority** (`idealyst-cli` minor). A save in a crate the web bundle and
  the server share started the web hot patch and the server's `cargo
  build` in the same second, and the two split the cores (CrewForge: the
  server's build 12–49% slower than alone, the hot patch slowed too). The
  server's build now runs under `nice` +10 on macOS/Linux (cargo, rustc
  and the linker inherit it) and at `BELOW_NORMAL_PRIORITY_CLASS` on
  Windows, with cargo's default `-j`: it takes the cores the web build
  leaves idle, and all of them when nothing competes. On `login-demo`
  with an `idea-ui` edit (14 cores) the web hot patch went from 2.08 s to
  1.88 s median and the server's build from 4.18 s to 3.95 s.
  `IDEALYST_SERVER_BUILD_NICE=<n>` sets the increment, `0` turns it off.
  See "The server builds at lower CPU priority" in `docs/hot-reload.md`.

- **`ui!`, `#[component]`, `#[props]` and `stylesheet!` generate a third
  less code** (`runtime-macros-expand` / `runtime-macros`, `runtime-vocabulary`
  minor; performance only, no behaviour change). On `websites/website`
  (wasm32) the framework macros' output fell from 2.41 MB to 1.39 MB
  (`-Zmacro-stats`), the expanded crate from 1.81 MB to 1.51 MB, and the
  post-expansion AST / HIR by 15% / 14%; on `idea-ui` the expanded crate
  fell from 4.19 MB to 3.74 MB (HIR −10%). What changed:
  - a `ui!` component call is `glue::__site(Props { .. },
    __remote_site!([..]))`: only the set of prop names passes through the
    vocabulary's per-build macro, so a call site's child tree is no longer
    re-copied through a `macro_rules!` once per nesting level
    (`__remote_site!` was 34% of the website's macro output);
  - child lists are `glue::__children().child(a).child(b).done()` instead of
    a `Vec` block with one `ChildList::append_to` statement per child;
  - the inspector registration (`__inspect_component!`) and `#[props]`'s
    `InspectProps` impl are expanded only when the vocabulary's `robot`
    feature is on; elsewhere the probes are dropped unexpanded;
  - `__apply_literal` / `__apply_children` are generated only under
    `runtime-macros/ui-overlay`, the one feature whose emission calls them;
  - a component body passes through `__remote_guest_split!` as one token
    tree (`app_expr:`), not token by token;
  - a `stylesheet!` builder's `into_style_prop` closure calls the same
    body as `into_style_application` instead of carrying a copy, and the
    generated items lost their multi-paragraph doc comments.

  The new macros emit names only this `runtime-vocabulary` defines
  (`glue::__site`, `glue::__children`, `__inspect_component!`,
  `__inspect_enabled!`, `__remote_guest_split!`'s `app_expr:` arm): release
  `runtime-vocabulary` with them and raise `runtime-core`'s floor on it. The
  vocabulary keeps the forms `runtime-macros` 1.22 and older emit, so older
  macros still expand against it.

- **`spawn_async` is now `spawn_detached`; the old name is deprecated**
  (`runtime-shared`, `lint`, and the SDKs and examples that called it).
  The task was always detached: it keeps running after the component,
  screen or Activity that started it is gone, and a signal it touches after
  an `.await` may belong to a torn-down scope (`stale-signal-handle`). The
  old name read as "the way to run async code", so handlers reached for it
  to call an async API and update the screen. Use
  `spawn_then(future, |result| …)` for that (or `resource` / `mutation`),
  and `spawn_detached` for work that must outlive its caller (a storage
  write-through, a sync loop, a background upload). `spawn_async` still
  compiles, with a deprecation warning that names both. The
  `signal-across-await` lint checks both names.

- **The dev overlay collapses, and its capture button is a chip**
  (`dev-http`, `backend-web`, `mcp-server`). A "–" on the status line
  collapses the overlay to one status glyph in the corner, remembered for
  the page; the glyph expands it again, and lights up when an agent asks
  for capture. A failed build's panel still opens while collapsed. The
  robot line and the status line now stack in one column instead of three
  separately placed boxes, and the full-width "Share this tab with the
  agent" button is an "allow capture" chip on the robot line ("agent
  wants capture · allow" when asked, "◉ capturing · stop" while
  capturing); its tooltip says the click opens the browser's permission
  prompt. The Robot's `tab` screenshot error names the new chip.

- **The release planner raises breaking API changes to a major on its own**
  (`registry`). `plan` / `build` / `publish` parse each changed crate's
  library at its last release and at HEAD and raise the crate to a major
  for: a field added to an exported all-`pub`, non-`#[non_exhaustive]`
  struct (a new prop on a `FooProps` struct or an inline-props
  `#[component]` included — `table` 3.1.0 shipped `TableCellProps::column`
  as a minor and broke a downstream literal); a variant added to an
  exhaustive exported enum; anything exported removed, made non-`pub` or
  retyped. Findings print under the crate. `--skip-api-check <CRATE>`
  waives a false positive. `docs/registry.md` "The API check".

- **`idealyst mcp`'s tool list is a third of its size; detail moved to
  `get_docs`** (`mcp-server`). Every tool definition sits in an MCP client's
  context for the whole session, and the 80 definitions came to 90.9 KB
  (~25 k tokens) before any call. Descriptions and parameter docs are now
  one line each, the schemars noise in input schemas (`$schema`, `null`
  unions, integer formats, struct titles and Rust doc comments) is
  stripped, and the server instructions no longer repeat the tool list:
  27.4 KB on the wire. Return shapes, caveats and workflows live in
  `crates/mcp/server/docs/*.md`, served by the new `get_docs(name?,
  query?)` tool. `tool_surface_tests` pins a size budget and one docs
  section per tool.

- **`idealyst mcp` no longer builds the app to refresh its catalog**
  (`idealyst-cli`, new `catalog-scan`, new `runtime-macros-expand`). The
  catalog refresh that runs on every save used to rebuild a binary
  linking the whole project — on a large workspace minutes of several
  cores, competing with `idealyst dev`. It now runs `idealyst
  catalog-json --scan`: the workspace's own crates are read from source
  by running the catalog macros' own expansion on them, and only the
  dependencies are compiled, rebuilt only when they change and cached
  against the lockfile when they all come from a registry. The document
  is the same, byte for byte (pinned by a parity test against the
  compiled macros). On CrewForge a warm refresh went from a rebuild of
  the app to about four CPU-seconds on one core. A workspace crate whose
  catalog entries only exist at run time (style tokens registered with
  `register_style_token!`) is compiled with the dependencies instead,
  and the refresh says so on stderr. The watcher now covers every
  workspace crate the catalog reads, not only the projects.
- **`idealyst catalog-scan` reports exactly what the compiled catalog
  holds** (VS Code extension's scan-on-save). It used to approximate the
  macros with its own `syn` walk; it now runs their expansion, so types
  read as the compiled catalog spells them
  (`:: runtime_core :: Reactive < String >`, `Rc < dyn Fn() >`, not
  `Reactive<String>`), a `#[props]` struct only has a schema when it
  derives `IdealystSchema` (as compiled), and recipes, scopes, tools,
  methods and animations are listed too. `cfg` gates are honoured, and a
  module is found the way rustc finds it rather than by file layout.
- **`runtime-macros` is a shim over `runtime-macros-expand`.** Every
  macro's expansion moved, unchanged, into a plain library so tools can
  run it outside rustc; the proc-macro crate converts token streams and
  calls in. Same features, forwarded.

- **Dev errors are shown, not only logged** (`idealyst dev`, `dev-tui`).
  - A full-stack server that exits is reported with the cause read from
    its output (`exited (exit status: 1) · Error: Address already in
    use`). The panel shows it on the server's row, the page shows it in
    the error panel, and the plain terminal prints it on one line. Before,
    the server's row read `build failed · … — its output is in server.log`
    for a build that had succeeded.
  - The session checks the server's port before starting it. If another
    process holds the port, the server is not started, and the row names
    that process. Before, the old process answered in the new server's
    place.
  - An `error` from any source now reaches the panel's row or error pane.
    `launch failed`, a failed server respawn and a server whose first
    build failed are now `error` events; before, they were log lines the
    panel hid.

- **`idea-ui`: `SegmentedControl` has its own look** (`idea-ui`). It
  used to reuse the `Tabs` stylesheets, so a three-way setting rendered
  as a second tab strip on the page. It is now a bordered, tinted track
  (`SegmentedGroup`) with the selected segment filled in
  (`SegmentButton`): tabs navigate, and a segmented control picks a
  value. Same props.

- **The idea-ui docs cover the segmented look and the top-anchored
  modal** (`idea-ui-docs`). The SegmentedControl page describes the
  track, the selected fill, focus, and seating the control in a
  horizontal `scroll_view` where its options can outgrow the screen; its
  second demo now shows the two options it describes. The Modal page
  lists `presentation` and `top_offset` and adds a live command-palette
  demo of `ModalPresentation::Top`.

- **Style layers stack the same way on every backend, and each one only
  adds the properties it sets** (`runtime-shared`, `runtime-vocabulary`,
  `css`, `backend-web`, `backend-ssr`, `premint-dump`). The order is
  base < breakpoints < containers < variants < states < compounds
  (`docs/styling.md#layer-order`). Three bugs came from layers that
  re-stated the base:
  - On web and SSR, a sheet with `base { min_height: 44 }`,
    `breakpoint sm { min_height: 0 }` and a `state hovered` block measured
    0 at 1440px until the element was hovered or pressed, then snapped
    back to 44: the `:hover` rule repeated the base's values at a higher
    CSS specificity than the `@media` rule.
  - On every backend, a wider breakpoint reset the narrower ones'
    properties to the base: with `sm { min_height: 0 }` and
    `md { padding: 8 }`, min-height went back to 44 from 768px up. A
    container block did the same to an active breakpoint on web.
  - On premint builds only, a variant beat a state that set the same
    property (`state pressed { background }` under a variant's
    background), because the dump emitted states before variants.

  The overlays a CSS backend receives through
  `StyleOps::apply_styled_variants` now hold only their own block's
  properties (same signature). New public API: `StyleSheet::layer_mask`,
  `StyleRules::restrict_to`, and the `css` helpers `layer_css`,
  `state_layer_css`, `layer_needs_column_pin`, `display_locked` and
  `COLUMN_PIN`. Live web and SSR classes for sheets with breakpoint,
  container or state blocks get new hashes.

- **The `on_cleanup called outside an effect` panic points at
  `on_scope_drop(f)`** and explains that component bodies, mount handlers
  and the initial realize are not effect bodies. The leading sentence is
  unchanged.

- **`idealyst dev` starts a save's build as soon as the save arrives.**
  The watcher used to wait 400 ms for the filesystem to go quiet before
  every build, which was most of a small app's save-to-replay time. Now
  the work starts at once. A save that lands while it runs supersedes it:
  a hot patch's replays are killed, and a rebuild runs to its end but
  pages are not reloaded onto it. The watcher then starts over on every
  file changed since, so a burst of saves still applies one result, from
  the final contents. On the lab, save to replay start went from 476 ms
  to 70 ms, and save to a built patch from 621 ms to 228 ms. A new
  `superseded` dev event (schema v1, additive) reports each overtaken
  attempt. See `docs/hot-reload.md#what-a-save-costs-on-the-web`.

- **`idealyst dev --web --local` raises the CLI's memory cap itself.**
  With the hot-patch tier armed, the cap becomes min(8192 MB, half of
  physical RAM), and never less than the 4096 MB default. A large app's
  base prep (~3.7 GB on CrewForge) no longer needs
  `IDEALYST_MEMORY_LIMIT_MB=8192` set by hand. The variable still wins
  when set.

- **A sheet no longer carries a grabber, or a drag gesture.**
  `ModalPresentation::Sheet` used to grow a pill at its top edge; briefly
  that pill also dragged the surface down to dismiss. Both are gone, and
  a sheet's surface now holds its scroller alone, exactly like a centered
  card's.

  Three reasons, and the first one is why the decorative version was
  never right either: on every platform that shape means "drag me", so a
  bar that ignores the drag reads as broken rather than as
  backdrop-only. The gesture that would have earned it stuttered on iOS —
  a single recognizer receiving one touch through two paths whose local
  origins sit `DEFAULT_PAN_SLOP_PX` apart, so the deltas interleave two
  series 8px apart and the surface is driven to two positions on
  consecutive frames. And what a downward drag MEANS is a screen's
  decision: dismiss on one sheet, collapse to a peek on another.

  Migration: a sheet that wants a handle builds one in `content` and
  drives the surface through the new `ModalProps::sheet_slide`, with its
  own threshold and its own idea of what crossing it means. A sheet that
  only wants the enter/exit animation needs no change.

### Added

- **Catalog `values` slice + `#[schema(value_of = …)]`.** The MCP
  catalog can now answer "what can I write for this prop?" for the
  open-set vocabularies. A closed enum already listed its variants
  through `TypeEntry`; idea-theme's `ToneRef` / `VariantRef` /
  `TypographyKindRef` / `ButtonSizeRef` / `ShapeRef` props take any
  marker implementing an open trait, which nothing enumerated. A marker
  annotated `#[derive(IdealystSchema)] #[schema(value_of = "ToneRef",
  via = "tone")]` registers a `ValueEntry` — type it coerces into, and
  its call-site spelling (`tone::Primary`) — in a new `values` slice
  (`catalog_json()["values"]`, `ResolvedCatalog::values()`). The
  built-in markers ship annotated, Card's local variants too, and the
  `tone!` / `variant!` declaration macros annotate app-defined markers
  (and now pass doc comments through to the struct). See
  `docs/framework-mcp-spec.md` §4.3.1.

- **Catalog `snippet` on macros and utilities; the reactive surface is
  fully tabled.** `MacroEntry` and `UtilityEntry` gain `snippet` — the
  invocation in LSP snippet syntax (`let ${1:name} = signal(${2:value});`,
  `effect!({\n\t$0\n});`) — served by `describe_macro` /
  `describe_utility` and the catalog JSON. The utility table now covers
  the whole reactive surface the reactivity guides describe — `memo_with`,
  `untrack`, `on_cleanup`, `on_scope_drop`, `provide`, `inject`, `watch`,
  `reducer`, `resource`, `mutation`, `after_ms_scoped`, `raf_loop_scoped`
  were undocumented to the MCP — and the macro table documents `#[props]`
  beside `#[component]`. A test pins that every reactive utility carries a
  well-formed snippet that spells its own call.

- **VS Code extension offers authoring hints outside `ui!`.** In a fn body
  (a `#[component]`, a handler closure inside `ui!`, an `impl` method) the
  popup offers the reactive vocabulary above with the catalog snippet and
  docs; at item level it offers `#[component]` / `#[props]` /
  `stylesheet!` skeletons. Attribute labels filter on the bare word, so
  `comp` finds `#[component]`. On the right-hand side of an assignment
  the author already began (`let count = sig│`), a snippet drops its
  own `let … = ` head so the binding isn't doubled.

- **`catalog-json --deps-only`; the extension compiles only what you
  use.** The wrapper's second flavour links none of the workspace's own
  crates — only the non-member crates in the projects' transitive graph
  that depend on `runtime-core` (idea-ui, icon packs, SDKs), walking
  through members without linking them and skipping target-gated edges
  (a `cfg(wasm32)`-only dep is not a host dep). Registry dep lines now
  carry the crate's own resolved version rather than the framework's.
  The extension uses it for the compiled half and `catalog-scan` for
  every framework-dependent crate in the workspace, merging into each
  crate's catalog the scans of the crates it depends on — so an app
  compile error can no longer blank the catalog, and the compiled build
  re-runs only when the dependency graph changes.

- **Tag completion imports and scaffolds.** Accepting a component from
  another crate adds `use <module_path>::Name;` (or `crate::…`) the way
  a value does, and inserts `Name(│)` — `Name(│) { }` for a container —
  so the next keystroke is in the prop list.

- **`idealyst catalog-scan` + scan-on-save in the extension.** A new
  component only reached completion after the next compiled catalog
  build — minutes, and none at all while any file in the crate failed
  to compile. `catalog-scan DIR` parses the crate's sources with `syn`
  (no compile, ~1 s) and emits its `#[component]`s (inline params, or
  the props struct's fields with `#[props]` wrapping mirrored),
  `IdealystSchema` enums and `value_of` markers in catalog JSON shape,
  spelled through the same `value_route` the compiled catalog uses; a
  file that doesn't parse is skipped and reported, the rest still
  scan. The extension runs it at warm-up and on every save and merges
  it over the compiled catalog, replacing that crate's compiled
  entries, so a saved component completes, hovers and takes prop
  values immediately. Dependencies still come from `catalog-json`.

- **VS Code extension hovers.** Inside `ui!`/`jsx!`, hovering a tag
  shows the component's doc comment plus every prop with type and doc;
  a prop name shows that prop's type and doc; a value
  (`typography_kind::Body`) shows its docs and the `use` it needs.

- **VS Code extension completes prop values.** After `tone = ` the
  popup offers the catalog's registered values, `IdealystSchema` enum
  variants, `true`/`false`, an arity-correct `Rc::new(move |…| { … })`
  snippet for callback props, and icon constants for `IconData` props;
  `Option<…>` props get `Some(…)`-wrapped values plus `None`. `=` is a
  trigger character. Only a bare `name = <path>` position completes —
  nested expressions stay rust-analyzer's.

### Fixed

- **A remote bundle can no longer grow the app's memory with token names**
  (`runtime-shared`, feature `remote-serde`; #4301). Decoding a bundle's
  styles copied every new token name it sent for the life of the process, and
  resolving one added a token signal that was never freed. A name the app
  registered now decodes to the app's own string. Up to 4096 other names of
  at most 256 bytes are kept; past that a name decodes as its fallback value.

- **A branch's bindings no longer run on the state that closes the branch**
  (`runtime-world`; #4254). In `if user.get().is_some() { text {
  user.get().unwrap().name } }`, setting `user` to `None` ran the text binding
  before the branch's driver could switch it away, and the `unwrap` panicked.
  A round ran its effects in the order their signal woke them, and a binding
  that a driver builds subscribes before the driver does. Effects now run
  outermost first: one created during another effect's run, a branch's
  bindings included even when the scene builds the branch `unanchored`, runs
  after its creator. Unrelated effects keep the order they were woken in. A
  `memo` inside a branch still runs once on the closing state, since memos
  settle before every effect (#4310).

- **A memo no longer sees one input fresh and another stale, and a long
  memo chain no longer panics as a cycle** (`runtime-world`; #4253). A flush
  ran every dirty memo against the same snapshot, so a memo reading a signal
  and a memo of that signal first ran with the new signal and the old memo,
  then again. `sel = memo(clamp(raw, items.len()))` with `memo(items[sel])`
  indexed past the end when the list shrank. Every memo in a chain also counted
  against the flush's 100-round limit, so 100 or more chained memos panicked with
  "flush did not settle … cyclic signal updates?". Memos now run in rank order,
  their creation order, corrected when a memo reads a newer one. Each memo's
  value commits before the next memo runs, so a memo body runs once per flush
  with settled inputs. The exception is the one run in which a memo first reads
  a memo created after it: it may see that memo's previous value, and it runs
  again once that memo settles. The 100-round limit counts rounds only, and a memo that
  sets a signal it reads panics after 100 runs in one round. Measured against
  the old kernel: a diamond flush is 28–32% faster and a 50-memo chain 24–30%
  faster. A hundred memos of one signal are 6–10% slower to flush, and making a
  memo is 7% slower. See "`flush` — the turn boundary" in
  `docs/automatic-batching.md`.

- **Script in SVG markup no longer runs on web** (`svg`; #4252). The web leg
  wrote the markup as `innerHTML`, so an uploaded avatar's `onload`, an
  `<image onerror>`, an HTML `<img onerror>` beside the `<svg>` or a
  `javascript:` link ran in the app's page. The native renderers run
  nothing. The markup now parses the same way in an inert `<template>` and
  loses, before anything loads: elements outside the SVG namespace,
  `<script>`, `<foreignObject>`, `on…` attributes, an `<animate>` or `<set>`
  aimed at `href` or `on…`, and an `href` other than a relative URL,
  `http(s)`, `mailto:`/`tel:`/`sms:` on a link, or `data:image/…` on an
  image. `currentColor`, `overflow: visible`, the SVG's `<style>` and its
  animations work as before. See "Markup on web" in the svg README.

- **A colour, token name or font from data can't break out of CSS**
  (`css`, `backend-web`, `backend-ssr`, `backend-email`; #4251). Each went
  into CSS text as written. A stored accent colour of
  `red}</style><script>…</script>` ended an SSR or SSG page's `<style>` and
  ran in every visitor's browser. `red;position:fixed;inset:0` added
  declarations. On web the theme's `:root` rule and the app-background
  rule went in through `insertRule(...).expect(...)`, so such a value
  aborted the app.
  - A colour goes out as written when it is safe CSS
    (`css::is_css_safe_color`: every colour CSS accepts, `currentColor`
    and `var()` included), else as `unset`.
  - Token names are escaped (`css::custom_property_name_css`), so a name
    such as `color.surface` now also resolves in `var()`.
  - `System` font stacks quote any family that isn't plain identifiers;
    typeface names and font URLs are quoted and escaped (`css::css_string`).
  - SSR writes its `<style>` text with every `</` as `<\/`.
  - Web inserts both rules without panicking. Email's `<body>` background
    goes through the same colour check.

  See "Colours, token names and fonts from data" in `docs/styling.md`.

- **A pill radius follows the size layout gives the view on iOS, tvOS and
  macOS** (`backend-apple-core` minor, `backend-ios-core` and
  `backend-macos` patch; #4293). The radius was clamped to half the style's
  `width` / `height`, ignoring `min_*`, `max_*` and flex, so a view with
  `width` 34 and `min_width` 44 drew as a rounded square. Once laid out the
  view's bounds now set the clamp; before that the declared size does,
  limited by `min_*` / `max_*`. The decision moved to
  `backend_apple_core::corner_radius`, and
  `backend_ios_core::style_diff` re-exports it.

- **A sandboxed bundle's image can't pass `image_hosts` with a backslash**
  (`runtime-vocabulary`; #4250). `PrimPolicy::image_allowed` read the host
  of `https://evil.com\@avatars.example.com/x.png` as `avatars.example.com`,
  while the browser and the native fetchers end an `http(s)` authority at
  `\` and fetch it from `evil.com`. The host is now read as they read it,
  through `origin_headers::origin_of`.

- **A dev app reopened from the iOS home screen keeps its dev server and
  robot** (`run-ios` patch, `idealyst-cli` patch; #4284). The launch
  environment (`IDEALYST_SERVER_URL`, `IDEALYST_ROBOT_RELAY_URL`,
  `IDEALYST_BRIDGE_PORT_FILE` and the rest) reached only `simctl launch`. The
  dev bundle now carries it in Info.plist (`IdealystDevEnv`) and the app's
  `main` sets what the launch did not, before UIKit starts. Release builds
  carry none of it.
- **A native target that fails to compile under `idealyst dev` now says why**
  (`dev-events` minor, `build-ios` minor, `mcp-server` patch, `idealyst-cli`
  patch; #4279). The iOS, Android, macOS, Linux and Windows wrapper builds
  let cargo write rustc's errors to the CLI's own stderr, so the session's
  `dev.log` had only `cargo build exited with exit status: 101` and
  `dev_session` `wait` had no `errors`. They now go through the web build's
  cargo runner: diagnostics reach the log, `wait` and `status`. A failed
  `wait`'s `next` names a log filter that matches (`failed` when there are no
  compile errors). New: `dev_events::process::in_build_scope`.
- **A component whose props are its parameters keeps their docs in the
  catalog** (`runtime-macros-expand`, `mcp-server` patch; #4280). The catalog
  had only each prop's name and type, so moving a component to
  `#[component(declarative)]` dropped its prop docs from `describe`. The
  macro now registers the generated `<Name>Props` struct, as
  `#[derive(IdealystSchema)]` does for a hand-written one, and `describe`
  puts each prop's doc on its parameter.

- **The drawer's colour runs through the safe areas** (`idea-ui-nav` minor,
  `idea-ui-layout` patch, `mcp-catalog` patch; #3948). A `Raised` `AppFrame`
  sidebar stopped at the safe area and left lighter bands under the status bar
  and over the home indicator. `AppShell` takes the panel's colour as the new
  `panel_background` prop (default `SurfaceColor::Surface`) and `AppFrame`
  passes its surface's colour. A custom sidebar with its own colour names it
  there.

- **A URL with a `\` before its `@` no longer gets another origin's
  headers** (`origin-headers` patch; #4249). `https://evil.com\@api.example.com/`
  loads from `evil.com`, because a `\` ends the authority in `http(s)`,
  `ws(s)`, `ftp` and `file` URLs just as `/` does. `for_url` read its origin as
  `api.example.com`, so a native image, webview or `net` load sent that
  origin's `Authorization` to `evil.com`. Origins are now read as the URL
  Standard reads them. A URL that parsers read differently gets no headers:
  one whose authority holds a space or a control character, or a `\` in any
  other scheme.

- **Text in a new design project no longer draws wrapped lines on top of each
  other** (`design-mcp`). The starter theme set `type-body-line` to 1.45, but
  `line_height` is in points; it is now 22. Only newly written starter themes
  change: in an existing one, edit `design/themes/*.theme.json` and set
  `type-body-line` to 22.

- **A `Select` or `Autocomplete` with live `options` no longer logs a
  `staged-read` warning as it mounts** (`idea-ui` patch; #4196). It published
  the rows it had just started with a second time, so a debug build warned
  about the trigger label's read and every reader of the list ran twice.

- **A drag that a view claims no longer presses the pressable around it
  on web** (`backend-web` patch; #3951). The release's `click` bubbled to
  an enclosing `pressable`, so every drag of a resizable `SplitView`'s
  handle put its width straight back. A press the claiming view handles
  itself, and a click with no pointer behind it, still fire.
  [Pressable](docs/primitives.md#pressable--a-tappable-container).

- **The Robot finds a node by the label an overlay patch gave it**
  (`runtime-vocabulary`, `runtime-scene`; #4065). After a hot-reload
  overlay patch changed a text, a button label or a placeholder,
  `find_element(label = …)` still answered with the mounted one. With
  `ui-overlay`, `runtime-scene` gains `MountCx::annotate_live` and
  `LiveOrigin::annotation`.

- **`wait_settled` waits for a component's work in `remote-loopback`
  builds** (`runtime-world`, `runtime-scene`, `runtime-vocabulary`; #3972).
  The bridged engine has no `collector_id`, so no component had a Robot
  owner there and a wait for one element reported settled with its work
  pending. `robot_owner::Owner` now numbers components itself
  (`Owner::id`, formerly `collector`), and `Owner::component` always
  returns one.

- **An app built against the framework checkout sees no framework warnings**
  (`runtime-world`, `runtime-shared`, `runtime-vocabulary`,
  `runtime-macros-expand`, `css`, `backend-web`, `dev-client`, `idealyst`;
  #4071, #4138). A path dependency reports its rustc warnings (a registry one
  caps them), so `cargo check` of such an app listed dead code and unused
  imports from these crates, more of them for wasm32 and with
  `dev-session`. Code only one target or feature uses is now gated on it,
  and dead code is gone.

- **A `text_area` with no width style has a default width on the GPU
  engine** (`render-wgpu` patch; #4040). In a row it was laid out as wide as
  its padding and border, and its text wrapped a glyph at a time. Its content
  box now takes `DEFAULT_WIDTH_PX` (200), as a `text_input` does; a styled
  width or a column's stretch still wins.

- **Android icons follow `IconData::fill_rule`** (`backend-android-mobile`
  patch; #4032). An even-odd glyph filled as non-zero there, so its holes
  were filled in.

- **`idealyst init` no longer overwrites existing files without `--force`**
  (`idealyst-cli` patch; #4073). Its check named a hand-kept subset of what
  it writes, so an existing `src/main.rs`, `src/app.rs`, `dev.toml`,
  `.mcp.json`, `.cargo/config.toml` or font was replaced silently. The check
  now reads the same file list the scaffold writes: if any of them exists,
  `init` writes nothing and lists them all. It also writes nothing, with or
  without `--force`, when a path can't be written (a file where a directory
  goes, a directory where a file goes, a dangling symlink, or with `--force`
  a read-only file).

- **A fresh `idealyst init` app is lint-clean** (`idealyst-cli` patch;
  #4041). `idealyst dev` lints the project as it starts, and the generated
  app (a copy of `examples/welcome`) opened with seven `theme-only`
  warnings. Its colours and theme-scale sizes are now in `src/brand.rs`.

- **Editing the text of a node with a `.bind(…)` hot reloads**
  (`runtime-macros-parse`, `runtime-template`, `dev-overlay`, CLI; #4042).
  `idealyst dev` answered a save of the generated app's headline
  (`text { "Welcome to Idealyst" }.bind(r)`) with "no UI or code change in
  this save, no rebuild" and left the old text on screen: a node with a
  trailing `.method(…)` chain was recorded without its props. Literals on a
  primitive with `.bind`, `.on_handle` or `.on_mount` now patch live; under
  any other chain they hot patch. The same silence covered an edit to a
  chain, a `match` pattern or guard, a `for` pattern, an `=>` target, a child
  added inside or moved between `if` / `match` branches, and spaces inside a
  string in an expression; those hot patch. The dev loop also compares each
  site's source, so an edit it can't describe is compiled, never dropped.
  See [`docs/hot-reload.md`](docs/hot-reload.md).

- **A `text_input` with no width style has a default width on the GPU
  engine** (`render-wgpu` patch; #3660). In a row it was laid out as wide as
  its padding and border (18 px), so its text didn't show. Its content box now
  takes `DEFAULT_WIDTH_PX` (200), as the macOS and iOS fields do; a styled
  width or a column's stretch still wins.

- **`on_end_reached` fires under a dev session** (`wire`, `dev-server`,
  `dev-client` patch; #3977). The wire carried neither the end observer nor a
  live `end_reached_threshold`. Dev wire protocol 40: restart the dev session
  and the app together.

- **The robot's label follows a live `a11y_label`** (`runtime-vocabulary`
  patch; #3977). The registry entry is built once at mount, so a view,
  pressable, text input, text area or virtualizer named by a signal or closure
  kept its first name in `find(label = …)`. A text area's live placeholder is
  followed too.

- **A `Reactive` made in an effect's body is reported** (`runtime-world`
  patch, `lint` and CLI minor; #3990). No scope owns what an effect's re-run
  makes, so each run added a slot that lasted until the world dropped, and
  nothing said so. Debug builds now warn once per call site
  (`idealyst[reactive-in-effect]`), and the new `reactive-in-effect` lint
  (default `warn`) flags the spellings it can see in an effect that reads a
  signal. Make the `Reactive` once outside the effect, or use the plain value
  or `rx!(…)`. Ownership is unchanged.

- **A bundle that reads data holding a `Reactive` no longer grows its world**
  (`runtime-vocabulary` patch; #3990). A bundle decodes an app signal's value
  on every read, and each decode of a `Reactive<T>` inside it took a new slot
  that lasted until the world dropped when the read was in an effect or a
  handler. Decodes of equal bytes outside a scope now share one slot. Data
  that changes a lot should still hold a `LiveValue`, which takes none.

- **A handle kept past its thread's end can't reach another world on Android**
  (`runtime-world` patch; #3990). Android's thread-locals start afresh when
  touched after their destructor, and the world count started at 1 again with
  them. A world made while the thread ended took a dead world's id, so an old
  handle read the new world's values, and dropping the old `World` ended the
  new one. World ids are now unique in the process.

- **Signal handles no longer coerce to a subtype they can't read**
  (`runtime-world` patch; #4067). `Signal`, `ReadSignal`, `WriteSignal` and
  `Memo` had the hole described for `Stored<T>` below: a
  `Signal<for<'a> fn(&'a u8)>` converted to `Signal<fn(&'static u8)>`, and
  using the result panicked. The conversion is now a compile error; coerce
  the value before making the signal.

- **A `Stored<T>` handle no longer coerces to a subtype it can't read**
  (`runtime-world` patch; #3990). `Stored<for<'a> fn(&'a u8)>` converted to
  `Stored<fn(&'static u8)>`, and reading the result panicked in debug builds
  and in bundles, because the value is found by the type it was stored under.
  The conversion is now a compile error; coerce the value before storing it.
  The same goes for a `Reactive<T>` prop.

- **Editing a type or const inside a function body rebuilds instead of hot
  patching** (`runtime-macros-parse` patch; #3990). Dev builds only. Values
  made before a patch are found again by `TypeId`, which doesn't cover the
  types of a struct's fields, so after `width: u32` became `width: f32` in a
  struct declared in a component's body, a carried `signal()` or a context
  value was read at the wrong type. Other edits to such a body still patch.
  See [Types inside a body](docs/hot-reload.md#types-inside-a-body).

- **A hot patch that resizes a local type no longer corrupts memory**
  (`runtime-world` patch; #3990). Dev builds only. Changing a field's type in
  a struct declared inside a function body keeps the type's `TypeId`, so
  patched code put `Reactive` values of the new layout into storage made for
  the old one and wrote past its end, and a `signal()` of such a type was
  carried across the patch and read at the wrong layout. Each compile of a
  type now has its own storage, a carried signal whose size or alignment
  changed starts from its declared value, and a `Reactive` handle kept across
  such a patch panics with `idealyst[hot-patch-layout]` when read.

- **An overlay open at first render is on top of the app on macOS**
  (`backend-macos` patch; #4033). An `overlay`, `anchored_overlay` or
  `portal` (so also a modal, sheet or popover) already open when the app
  launched was drawn under the app, and clicks on it went to the views below.
  The app root is now inserted below the portals built with it. Overlays
  opened later were not affected.

- **Linux and macOS clear a live accessibility state too** (`backend-linux`,
  `backend-macos` patch; #4034). On Linux, clearing a mounted widget's
  accessibility `label` or `hint` left the old text for screen readers. On
  macOS, a cleared `role` (with its subrole) and a dropped `EXPANDED` trait
  stayed on the view.

- **A live accessibility state that clears is cleared** (`backend-android-mobile`,
  `backend-ios-mobile` patch; #4030). On Android, dropping the `DISABLED`
  trait from a mounted view's `a11y_traits` left it disabled for good; it is
  now enabled again unless `disabled` also holds it (and `disabled = false`
  no longer re-enables a view that still has the trait). On iOS, a view whose
  label or role was cleared stayed an accessibility element, so VoiceOver
  kept stopping on it.

- **A component with a `#[prop(required)]` prop compiles when it is
  `lazy` or when the app uses remote bundles** (`runtime-macros` patch;
  #3967). A required prop is an `Option` in the generated props struct,
  and the remote app registration, the lazy chunk body and the bundle
  import stub passed it to the component as it was (E0308). All three
  now unwrap it the same way the normal build does. A bundle that leaves
  out a required prop gets a `BadProps` error from the host instead of a
  panic.
- **Two apps with the same crate name no longer get each other's web
  build** (`build-web` patch; #3777). With the framework as a path
  dependency every app's web build shares the checkout's
  `target/idealyst-web-<key>`, and cargo hashes an app crate by its path
  relative to its own workspace root, so two same-named projects got
  identical unit hashes and the second build shipped the first app's code.
  Each web target dir now records which project last built each package
  name (`.idealyst-app-owners/`). On a change of owner, or with no record,
  the build first runs `cargo clean -p <app>` there, removing only that
  crate's units. Dependencies stay shared and no directory is added; a
  dev session's resume refuses and rebuilds when the record names another
  project. [Same-named apps](docs/hot-reload.md#same-named-apps-in-a-shared-web-target-dir).

- **SSG pages of a project with no `index.html` get the default head dev
  serves** (`build-ssr` patch; #3961). They carried only the document
  writer's own tags, so the body background and system font of the dev
  page were missing. The SSR wrapper now bakes the same
  `build_web::default_index_html` that dev and the client build serve.
  [The app's `index.html` head](docs/ssr.md#the-apps-indexhtml-head).

- **Exported and server-rendered pages carry the project's `index.html`
  head** (`backend-ssr` minor, `build-ssr` patch; #3898). `idealyst build
  --ssg` (and `build --ssr`, `dev --ssr`) wrote each page's `<head>`
  itself, so a `<style>`, `<meta>` or `<link>` in the project's
  `index.html` applied in dev and the client build but vanished from every
  exported page (a site lost `color-scheme: dark`, font smoothing and its
  body background). The SSR wrapper now bakes `index.html` and installs
  its head with the new `backend_ssr::install_app_head` (a hand-written
  server makes the same call, or passes the new
  `DocumentOptions::app_head`; `head_inner` extracts it). The document
  writer de-duplicates it per page: its own charset wins, the app's
  viewport replaces the default, an app `<title>`, `<meta name|property>`
  or canonical link yields to the page's `PageMetadata` for the same key,
  and a script loading the bundle is dropped. The rest goes before the
  framework's stylesheets, where it sits in the dev document.
  [The app's `index.html` head](docs/ssr.md#the-apps-indexhtml-head).

- **`idealyst catalog-json` no longer hangs on a stalled extractor, nor
  outlives the MCP that started it** (`idealyst-cli` patch; #3835). It ran
  the catalog extractor with no time limit, and macOS can hold a newly
  linked binary at exec while its security scan runs, so `catalog-json
  --scan` waited on it forever and stayed behind, reparented, after
  `idealyst mcp` exited (13 such processes held disk-guard's prunes off
  for a week). The extractor is now killed after two minutes with an
  error naming that cause, and on unix `catalog-json` stops, killing its
  extractor (and its process group when it leads one), as soon as the
  process that started it exits.

- **Linux text inputs and text areas follow every colour and font change**
  (`backend-linux` patch; #3933). Their text, caret and placeholder colour
  and their font lived under one fixed CSS class whose stylesheet was
  reloaded on each change, the same pattern as the spinner below. Before
  the window's first present GTK never applied that reload, even after
  presenting, so a field whose colour or font changed during mount kept
  its first paint. The class name now carries a hash of the rules, so each
  change swaps the class and repaints, presented or not.

- **A Linux spinner follows every tint change** (`backend-linux` patch;
  #3931). A `GtkSpinner`'s tint was one fixed CSS class whose stylesheet
  was reloaded on each change. Before its window's first present GTK
  never applied that reload, even after presenting, so a spinner whose
  `color` changed during mount kept its first tint, and dropping the
  colour left it tinted. The class name now carries the colour, so each
  change swaps the class and repaints, presented or not.

- **Under `--no-watch`, a save made while the watcher starts is not lost**
  (`dev-server`, `dev-reload` patch; #3926). A `--no-watch` loop recorded
  the files on disk once its watch had started, and starting an FSEvents
  watch can block for over 500 ms while `fseventsd` registers the stream.
  A save in that window was missed by the stream and already in the
  record, so the next request found nothing moved and its late event was
  dropped as a duplicate. The record is now taken before the watch
  starts. dev-server's `change_loop` tests no longer race the watch's
  start (a fixed 500 ms sleep) or the root directory's own creation event;
  they wait for the loop to take a request first.

- **The design studio draws the route it picked** (`design-studio`
  unpublished; #3912). Picking a route, following an agent's write to a
  route's screen, or a revision that changed the chosen route set the
  route and then read it back in the same turn. Signal writes stage until
  the turn's flush, so the read saw the previous route and the renders
  drew that one (an app's first revision drew no route). The request is
  now built from the route just chosen, and two remounts in one turn both
  count.

- **Token groups and tokens named after Rust keywords generate**
  (`design-codegen`, `runtime-macros-declarative` patch; spec 3868 G-7).
  A format-3 token set with a `type` group, as `design_new`'s starter set
  has, made codegen refuse the token module. A keyword group or token is
  now a raw field (`pub r#type: AppTokensType`), which `#[derive(Tokens)]`
  names without the `r#` (`type-body-size`), and sheets read it as
  `t.r#type.body_size()`. The sheet lowering drops the `r#` the same way,
  so the token comes back as `type-body-size`, not `r#type-body-size`.
  `self`, `super` and `crate`, which have no raw form, are refused by
  name.

- **Format-3 template holes can read a loop item's field**
  (`design-codegen`, `runtime-macros-declarative` patch; spec 3868 G-3).
  A definition's `{"template": [{"item": "tab", "field": "label"}]}` now
  generates as `text { "{tab.label}" }`, and the lowering reads an
  `item.field` f-string hole back as the field, so the round trip holds.
  Before, codegen refused the hole, and the lowering built an identifier
  from the hole's text and panicked inside the macro on anything that
  wasn't one; a hole that is neither a name nor `item.field` (a format
  spec, a call, an index) is now refused by name. `ui!` itself still
  takes identifier holes only, so this spelling lowers but doesn't
  compile yet.

- **Icons and spinners take `color` from their own style on every
  backend** (`runtime-shared` minor; `backend-macos`,
  `backend-ios-mobile`, `backend-android-mobile`, `backend-windows`,
  `backend-linux`, `backend-terminal`, `render-wgpu` patch; #3870). Web
  paints an icon's SVG and a spinner's ring in `currentColor`, so a
  sheet's `color` tinted them there; the native backends never read
  `color` on an icon or spinner, so idea-ui resolved its styles in Rust
  and passed the colour as a prop. Now every backend follows one rule
  (`runtime_shared::glyph_tint`): the `color` prop, else the node's own
  style `color` (state and variant arms and theme tokens included), else
  the backend's default, which a style that drops its colour brings
  back. Linux icons used the parent's text colour ahead of their own;
  the terminal spinner lost its `color` prop on any restyle. Spinners
  that ignored even the prop now take it: macOS through a Core Image
  `CIFalseColor` filter on the native indicator, Windows by switching the
  marquee bar's visual-styles theme off while a colour is set (a flatter
  bar), GTK through CSS `color`.
  [Glyph colour](docs/primitives.md#glyph-colour-icon-and-activity_indicator).

- **An image's `on_load` / `on_error` no longer panic when the load
  lands after the image's component is gone** (`runtime-vocabulary`
  minor; #3806). A component rebuilt or dropped while its image was still
  loading left the web `<img>`'s `load` listener in place; the handler
  then wrote a signal the dropped scope owned and panicked with
  `stale-signal-handle`, leaving the screen half-updated. Both handlers
  are now guarded by the mounting scope, like every other author callback
  handed to a backend, so a late load runs nothing. New
  `ScopeAlive::wrap_ref` guards a callback that borrows its argument.
  An app's own `Signal::is_alive` guard in `on_load` can go.
  [Primitives](docs/primitives.md#image--raster-image-content).

- **Server-rendered canvas, form, svg, webview and maps hydrate in place**
  (`canvas-native`, `form`, `svg`, `webview`, `maps` minor, `maps-web`
  minor, `backend-ssr` patch; #3850). Each web leg built its top node
  straight from `document`, so hydration never claimed the server's node:
  the cursor stalled on it and every later sibling was rebuilt, as with
  the video player. They now create it through `DocumentOps::create_element`
  and adopt the server's node. SSR and static export write the node each
  web leg builds: a `<form>` holding its children, svg's empty host
  `<div>` (the markup arrives with the bundle), and an `<iframe>` without
  its `src` for webview and maps (the client sets it, after wiring
  `on_load` for webview). The canvas already rendered its `<canvas>`. New
  `maps_web::configure_map_element`, which sets `src` after
  `referrerpolicy` and `loading`.
  [Extending the scene vocabulary](docs/runtime-extensions.md#render-on-the-server-and-hydrate).

- **Server-rendered pages honor `preload_fonts`** (`backend-ssr` minor,
  `build-ssr` patch; #3858). With
  `[package.metadata.idealyst.app.web].preload_fonts` set, every page
  `build --ssr`, `build --ssg` and `dev --ssr` render now preloads exactly
  that list, as the web bundle's `index.html` does. Before, SSR preloaded
  every font a page's `@font-face` rules linked and only the web build and
  the dev server read the setting. The generated wrapper calls the new
  `backend_ssr::install_preload_fonts` at startup; a hand-written server
  calls it too, or sets the new `DocumentOptions::preload_fonts` per
  document. Without the list, pages keep preloading every linked font.
  [Fonts](docs/fonts.md).

- **`build --ssg --release` precompresses every exported page**
  (`idealyst-cli` patch, `build-web` minor; #3851). The web stage wrote
  `index.html.br` from the empty shell, then the SSG export overwrote
  `index.html` and wrote the other pages with no `.br`, so a host serving
  precompressed files sent the shell for `/`. After the export the CLI now
  calls the new `build_web::precompress_pages`: a fresh `.br` for every page
  on release, a stale one removed when brotli is off, and `--gzip` applied
  to the pages too (before, they stayed plain in a bundle served as gzip).
  [SSR](docs/ssr.md#static-export).

- **A server-rendered video hydrates in place** (`video` minor,
  `backend-ssr` patch; #3850). SSR and static export now write a real
  `<video>` with the clip's `src`, `autoplay`, `muted`, `controls`,
  `loop`, `playsinline` and `object-fit`, and the web leg creates its
  element through `DocumentOps::create_element`, so hydration adopts the
  server's node. Before, the server wrote a placeholder the browser leg
  never claimed: the hydration cursor stalled on it and every later
  sibling was rebuilt, and the page showed no video until the bundle ran.
  `on_first_frame` fires for a clip that painted before hydration.
  [Extending the scene vocabulary](docs/runtime-extensions.md#render-on-the-server-and-hydrate).

- **A server render never runs `on_mount`** (`runtime-vocabulary` minor,
  `backend-ssr` minor, `backend-email` patch; #3854). A view's `on_mount`
  means "realized on a live host", as React's `useEffect` runs only in
  the browser: SSR, SSG and the email backend skip it, and the hydrating
  client runs it. A flag it sets now gates client-only content, which was
  already in the exported HTML because the hook ran on the server.
  `bind(ref)` and `on_handle` still receive the handle everywhere. The
  rule follows the host's `caps::HostOutput`: a `Document` host skips the
  hooks. The remote codec carries `on_mount` apart from the handle fill
  (part of version 29).
  [SSR](docs/ssr.md#on_mount-runs-on-the-client-only).

- **backend-ssr** — Server-rendered and exported pages carry the role and
  ARIA attributes the web backend writes, on every primitive (#3852). A
  `text` with `Role::Header` was a bare `<span>`, so an SSG page had no
  headings, and forms, icons, links, images and spinners dropped their
  labels, hints and roles until the bundle hydrated. Each `create_*` now
  writes the web backend's table (`AccessibilityProps::dom_attributes`,
  same inferred role per primitive: toggle `switch`, spinner
  `progressbar`, icon `img`, virtualizer `list`), and
  `update_accessibility` rewrites them. Hydration adopts by tag, so it is
  unaffected. [SSR](docs/ssr.md#accessibility-in-the-static-html).

- **design-mcp** — The live preview's studio keeps a design file that
  stops parsing in its sidebar, marked "can't read", and clears the mark
  when the file is fixed, without a reload. A deleted file says
  "<path> no longer exists" and following moves to the first app or
  design. Each render fills the window's height in a bordered frame, a
  caption shows the scale when the renders are shrunk to fit, and the
  browser's ResizeObserver loop warning no longer shows as a failed
  render. [Live preview](crates/design/README.md#live-preview).

- **render-wgpu** — The GPU engine closes four more gaps with the native
  backends. Icon and link refs work: `IconHandle::set_stroke_progress` /
  `replay` / `reverse` drive the icon's stroke reveal and
  `LinkHandle::activate` navigates (they were inert handles). A scroll
  view with `bounces = false` no longer rubber-bands under a drag, and
  `always_bounce = false` stops content that fits from springing (the
  engine bounced both). `after_next_layout_pass` waits for the frame's
  layout pass instead of a microtask, so a navigator's restored scroll
  offset is no longer clamped to the outgoing screen's content, and
  `schedule_layout_pass` asks for that frame.

- **render-wgpu, host-web, backend-web** — `open_url_in_place` replaces
  the tab under the GPU engine's browser host, as on the DOM backend; it
  opened a new tab. The engine takes an in-place opener from its shell
  (`Host::set_url_in_place_opener`, answered through
  `AppEnvOps::url_in_place_opener`), and the browser host installs
  `backend_web::open_url_in_place` (`location.assign`, new and shared with
  the DOM backend). Desktop and phone GPU shells install none and keep
  opening the system browser.

- **render-wgpu, host-winit, host-web, backend-web** — `on_file_drop`
  works on the GPU engine's desktop window and browser canvas
  (`install_file_drop_handler` was the trait's no-op). The hosts report a
  file drag to the new `Host::file_drag_over` / `file_dropped` /
  `file_drag_left`, and the deepest view under the pointer with a handler
  hears `Entered`, `Exited` and `Dropped` in its own coordinates; only a
  zone that accepted the drag gets the files. The browser host
  `preventDefault`s an accepted drag on its canvas and hands over
  `web_glue::dom::File` sources through the new `backend_web::dropped_files`,
  so `FileDropZone` reads them as on the DOM backend. winit 0.30 reports a
  desktop drag only on entry and on the drop, without a position, so
  host-winit asks AppKit for the mouse on macOS and uses the last cursor
  position elsewhere.

- **render-wgpu** — A text area's `on_selection_change` fires on the GPU
  engine (`set_text_area_selection_listener` was the trait's no-op).
  Typing, arrow keys, a press or drag, an input method, a paste, the
  handle's `set_selection` / `select_all` / `insert_text` and a value the
  app writes each report the new range, once.
  [Primitives](docs/primitives.md).

- **render-wgpu** — The keyboard a device-preview skin draws follows the
  focused field's `keyboard` and `return_key`. It was always the text
  keyboard with a "return" key. Now a number, decimal or phone field gets
  a digit pad, an email field `@` and `.` beside the space bar, a URL
  field `.` and `/`, and the return key says "Go", "Next", "Done", "Send"
  or "Search". The layout is shared by every skin (`keyboard::rows_for`,
  `layout_for`, `hit_test_for`, `paint_for`, `Host::drawn_keyboard`;
  additive), and a press lands on the key drawn there.
  [Keyboard](docs/keyboard.md).

- **host-web, runtime-shared, backend-web, backend-ssr** — The GPU
  engine's browser host opens the focused field's keyboard. A phone
  browser always showed the default keyboard and return key, because the
  hidden `<textarea>` the host types through carried none of the field's
  `.keyboard` / `.return_key`. It now gets the same `inputmode`,
  `autocomplete`, `autocapitalize`, `autocorrect`, `spellcheck` and
  `enterkeyhint` the web backend puts on an `<input>`, and is refocused
  when focus moves to a field with another keyboard. The attribute table
  moved to `KeyboardKind::html_attrs` / `KeyboardKind::HTML_ATTRS` in
  runtime-shared (additive), the one copy backend-web, backend-ssr and
  host-web read. [Primitives](docs/primitives.md).

- **render-wgpu** — `autofocus` and a handle's `focus()` are attach-safe
  on the GPU engine, as on every other backend. A `focus()` on a field
  realize had not inserted yet acted at once, so when several autofocus
  fields mounted together each took and lost focus in turn, and no
  container's focus-within `on_focus` heard it. The engine now keeps the
  request (the shared `PendingFocus` slot) and focuses the field once an
  insert puts it in the mounted tree: the last autofocus field wins, a
  `blur()` before then cancels it, and a field in a dialog that opens
  later takes focus when it mounts. [Primitives](docs/primitives.md).

- **render-wgpu** — The GPU engine's overlay scrollbar thumb takes the
  theme's thumb color (`set_scrollbar_theme`); its own translucent black
  all but disappeared on a dark theme. Overlay scrollbars draw no track,
  so the track color has nothing to paint.

- **render-wgpu, render-text, host-web** — Declared typefaces work on
  the GPU engine. `register_typeface` was a no-op, and text looked a
  typeface up by its declared family name among the loaded fonts' own
  names, so a font whose file names another family ("Inter Display"
  declared as "Brand") fell back to the system font. The engine now adds
  each declared face to its font database under the declared name, at the
  declared weight and style, when both the typeface and the face's bytes
  are there (the web GPU host hands fetched fonts back by URL,
  `Host::load_font_bytes_from`). A typeface whose faces never loaded
  draws in its declared `fallback` role. `unregister_typeface` and
  `unregister_asset` release the faces (`FontSystem::alias_face`,
  `remove_face`). [Fonts](docs/fonts.md).

- **render-wgpu** — A field in a portal whose screen went behind
  another no longer keeps keyboard focus on the GPU engine
  (`portal_focus_release` was the trait's default), so keys typed on the
  screen in front stop landing in a field nobody can see. The field's blur
  fires, and its `on_blur` may keep focus, as on the web and macOS.

- **render-wgpu, painter-ios-sim, painter-android-sim** — On the GPU
  engine a live placeholder updates (`update_text_input_placeholder`), and
  text inputs and text areas draw their placeholder in the ink the app
  gives (`placeholder_color`, a theme's placeholder token). Both were the
  trait's no-op: a `Field` kept its first placeholder and every skin drew
  its own gray. Skins read the ink from the new
  `TextFieldPaint::placeholder_color` (`None`: the skin's own).
  [Placeholder color](docs/primitives.md).

- **render-wgpu** — The GPU engine clears each frame to the theme's app
  background (`set_app_background`, the `#[tokens(app_background)]`
  field) and follows a theme swap. It always cleared to white, so a dark
  theme showed white edges wherever the tree painted nothing: the
  letterbox, the safe-area edges, a root with no background.
  [Styling](docs/styling.md).

- **render-wgpu** — A portal with `PortalTarget::Named` no longer panics
  the GPU engine (`unimplemented!`). Named slots have no registry on any
  backend; the engine mounts one as a centered viewport portal, as
  Android does, and logs it once.

- **render-wgpu, host-android-gpu, backend-android-mobile** — Android's
  hardware Back and back gesture reach the app on the GPU host. The engine
  took the default `set_system_back_wanted` (a no-op), so the GPU shell
  never intercepted Back: it closed the app even with stack history, and
  `on_back` never ran. The engine now forwards the switch to a shell hook
  (`Host::set_system_back_hook`) and offers each Back to the handlers in
  the mounted world (`render_wgpu::newcore::dispatch_system_back`).
  `host-android-gpu` installs the Android backend's `RustSystemBack`
  through the new public `backend_android::SystemBack`, the one
  implementation on Android, so stack navigators pop and a Back nobody
  takes still finishes the Activity.
  [System Back](docs/android-packaging.md#system-back).

- **idea-ui** — A framed `scroll_x` table's frozen columns hide their
  inner-edge hairline until columns scroll beneath them, as a plain
  table's do (#3646). Only `TableVariant::Plain` watched its scroller, so
  a framed card with a frozen name column and a ⋯ column drew two
  vertical lines even when it could not scroll. Static and virtualized
  tables both follow the scroll edges now (the left edge once the offset
  passes 0, the right while columns run on past the right), and a band's
  bar continues the edges in a framed table too. A table without
  `scroll_x` keeps its frozen edges. Patch.
  [Table](crates/ui/idea-ui/src/components/table/mod.rs).

- **runtime-vocabulary** — The Robot's `scroll_into_view` now shows the
  whole element when the offset that would show it falls between pixels.
  On a phone, a CrewForge timesheet day's module-card row ended 0.3 px past
  the bottom of the page's scroller. The robot asked for that exact
  fractional offset, the browser kept whole CSS pixels and left the row
  0.3 px out, and every retry asked for the same offset and moved nothing,
  so tests that wait for the row to be wholly on screen timed out. A moved
  scroller now lands on a whole logical pixel, rounded toward the side
  that shows the whole element, so it may move up to a pixel more than the
  least (#3665). Patch. [Robot](docs/robot.md#scrolling-into-view).

- **backend-ios-mobile** — The Robot's `tap_native` on iOS no longer
  refuses a plain text as covered. A tap on a Table body cell's text was
  refused as covered by the cell around it, so the row never opened on
  the iPad while `click` opened it. The reach check read a label's
  `pointInside:`, which answers yes only over a link run, as whether the
  point lies inside the label. It now reads containment from the view's
  bounds, and a view declines the touch when it takes none or its
  `pointInside:` refuses the point. A tap on a linked text off its links
  now reaches the row behind it too (#3680). Patch.

- **backend-web** — A remounted component's breakpoint rules no longer
  lose to the old instance's. On a screen swap the old instance released
  its class and the new one minted a second copy of the same class into
  lower stylesheet slots. The old copy's slots were then recycled one at a
  time, and while its `(min-width: 640px)` rule outlived its
  `(min-width: 1024px)` rule it beat the new copy's, so CrewForge's page
  toolbar gutter dropped from 28 to 24px on tab switches. A released class
  now stays live until the class flush, so a remount in the same turn
  reuses the one copy, and a retired rule group's slots are all blanked
  together before reuse (#3671). Patch.

- **host-winit** — Minimizing a GPU-host window on Windows no longer lays
  the app out at a 1×1 viewport. Windows resizes a minimized window to
  0×0; the host passed that on, so every breakpoint went to `xs` (and back
  on restore, rebuilding what depends on it) and the Robot measured text
  at 0×0. The window keeps its last size while it has none (#3656). Patch.

- **backend-windows** — A press on painted content blurs a focused text
  field or focusable view, as on web, macOS and Android. Win32 leaves
  keyboard focus in the child `EDIT` when its parent's client area is
  clicked, so the field stayed focused (the conformance suite's "a tap
  outside a text input blurs it" failed there). A press inside a subtree
  marked with `InputOps::mark_preserves_focus` (a combobox's option menu)
  keeps the focus; Windows now implements that mark (#3655). Patch.
  [Windows](docs/windows.md).

- **idea-ui-layout** — `FieldGrid` columns stay equal on the web when a
  field has fixed-width adornments (#3611). The tracks were `1fr`, whose
  CSS minimum is the widest field's min-content, so a time field's AM/PM
  chips widened their column and pushed the next one past the grid's
  edge. They are `minmax(0, 1fr)` now. Patch.

- **render-wgpu** — An image whose `data:` src keeps changing holds only
  its current frame (#3654). The image loader cached every `data:` decode
  under its whole URI for the life of the process — for a live preview at
  10 fps, about 25 MB a second of 540×1170 RGBA frames and their keys —
  and the renderer kept each decode's texture until it had gone 600
  frames undrawn. A `data:` decode is now shared only while an image shows
  it, and an image texture is freed with its decode. Remote and asset
  srcs are still cached by src. render-wgpu patch.

- **canvas-vello, render-wgpu** — Canvases on the GPU host no longer hold
  about 165 MB of GPU memory each (#3618). A vello renderer sizes its
  working buffers for vello's busiest test scenes, whatever the canvas
  size, and each canvas built its own: a page with two charts held
  ~390 MB. The canvases on a device now share one renderer for scenes
  without images, freed when the last canvas unmounts. render-wgpu drops a
  released `Graphics` node's drawer and its offscreen target, which it
  kept until the slot was reused. `Screenshotter::graphics_targets`
  counts those targets. canvas-vello patch, render-wgpu minor.

- **render-wgpu** — A popover's soft drop shadow over a native view (the
  macOS web view on the GPU host) no longer blanks the page out to the
  shadow's bounds (#3521). The shadow counted as paint covering the view,
  so the view cut out the whole blur and the app's background showed
  there. Only the box that casts the shadow is cut out now; the shadow is
  dropped where it falls on the view. Patch.

- **build-web, build-android, idealyst-cli** — A hybrid web build whose
  locked `wasm-bindgen` differs from the CLI on PATH now installs the
  locked version once into `~/.idealyst/tools/wasm-bindgen/<version>/`
  and runs it, instead of asking you to `cargo install -f` over every
  other project's CLI (#3604). The generated Android wrapper's
  `.cargo/config.toml` sets `CC_<triple>` / `AR_<triple>` through `[env]`,
  so C build scripts (`ring`) find the NDK clang as the Gradle path does
  (#3613). `idealyst dev --help` and `idealyst mcp install` no longer
  claim an 8080 full-stack default or `bridge.port` discovery (#3610).
  Patch.

- **mcp-server** — The `screenshot` tool's capture argument is now
  `capture`. Some OpenAI-compatible gateways read any tool parameter
  named `source` as an image source and rejected every request that
  listed the tool (HTTP 400, "images must be sent inline…"). `source` is
  still accepted, and the Robot `screenshot` verb keeps its `source`
  key. Patch.

- **runtime-macros-expand** — With `previews` on, `recipe!` for a
  function that returns `()` (`recipe!(compute_thing, fn example() { … })`)
  no longer exports a render symbol that failed to compile (`()` is no
  `IntoElement`). Cargo feature unification triggered it, for example
  `mcp-catalog`'s tests built together with `design-host`. Patch.

- **render-wgpu, runtime-layout, runtime-vocabulary** — A released GPU
  node answers the Robot with `ElementGone`. Frame queries and
  `scroll_into_view` return it even while teardown still holds the node's
  registration, and no ancestor scrolls. The node's scroll-end watchers
  are retired with it (#3512). New: the provided
  `IntrospectionOps::is_released` (default `false`).

- **render-wgpu, runtime-layout** — Opening a hoisted portal (a menu or
  popover panel drawn in the viewport overlay) no longer stretches its
  anchor's scroll range or scrollbar thumb. New:
  `LayoutTree::mark_hoisted_portal` (#3507).

- **dev-reload** — A dev-only dependency of a non-root package no longer
  triggers app rebuilds. A renderer used only by a UI library's tests is
  skipped. A normal or build dependency on the same crate is still
  watched. [Hot reload](docs/hot-reload.md).

- **design-mcp, design-codegen, lint** — Optional tones generate code
  that compiles. `design_check` applies `theme-only` to referenced
  project components, sheets and the screen's slot module, including
  inline `StyleRules` inside `ui!`. The MCP handshake and the bundled
  guidance work without a project, and project discovery runs on the
  first project tool call. A discovery failure reports Cargo's stderr.

- **idealyst-cli** — Dev listeners: a web-only server on the wildcard
  bind opens the browser at `localhost` again. `127.0.0.1` is a separate
  origin with its own storage, so the app had lost its saved state. A pinned events port that a loopback
  listener already holds falls back to an ephemeral loopback port on
  macOS too (#3594, #3598).

- **render-wgpu** — Robot geometry on the GPU engine follows the tree, not
  the last drawn frame. A windowed host lays out only when it draws, and a
  covered window draws nothing, so text set after that (an error panel's
  message) reported zero size in `get_snapshot` and `find_element` while
  `screenshot` showed it. Every Robot verb now lays out a changed tree
  first; `render_wgpu::lay_out_if_stale` is new (#3510).
  [Robot guide](docs/robot.md).

- **robot-relay, mcp-server** — A running app no longer drops out of MCP
  discovery ("no live apps") between scans. The relay rewrote its
  `~/.idealyst/apps` and `robot.json` registrations in place (truncate,
  then write) on every app `hello`, and a scan in between read an empty
  file. The relay now writes them to a temporary file and renames it over
  the old one. The MCP scanner keeps the app it last read from a file
  that doesn't parse, which covers relays published before this (#3597).

- **runtime-vocabulary** — An async robot function's call id is numbered
  from the app instance's start time, not from 1. A `poll_function` that
  reaches a newer instance (a web page that reloaded mid-call) now fails
  with "call N did not start in this app instance: the app restarted
  after the call began …" instead of "no pending call N (already
  collected, or never started)", and can no longer collect the new
  instance's own call N. A collected call says "call N was already
  collected" (#3394). [Robot guide](docs/robot.md).

- **idealyst-cli** — `idealyst test` picks its sessions' and workers' ports
  below the OS's ephemeral range, never twice in one run, so a listener on
  port 0 (the runner's control socket, the session's relay) can no longer
  take the server's port before the session binds it. A test session whose
  server port another process holds exits naming the holder, and the run
  fails with that at once instead of waiting 600 s for a page (#3410).

- **idealyst-cli** — On a host with no display, `idealyst test` no longer
  lets `idealyst dev`'s own headless browser join worker 0's relay beside
  the runner's page, which ran the first tests against an 800×600,
  signed-out page. The test session runs with `--no-headless-client` on
  every platform (#3461).

- **idealyst-cli** — `idealyst test` no longer fails to attach to a busy
  Chromium with "DevTools websocket handshake: Interrupted handshake
  (WouldBlock)". The DevTools handshake waits up to 30 s, as a command does;
  the 500 ms read timeout applies only once the session is open (#3455).

- **net 2.3.0** — Uses test-net 0.3.0, so runtime-vocabulary 17.0.0's robot
  request holds and in-flight tracking share the SDK's request registry
  (#3458). [Robot guide](docs/robot.md#the-network-net).

- **render-wgpu** — Stylesheet opacity changes animate with the requested
  easing and duration. Robot waits for the fade to finish (#3298).

- **backend-android-mobile** — Reordering keyed rows keeps the focused
  editor attached without calling `addView` on an already-parented row (#3357).

- **ToastHost leaves the header clickable on GPU** (`render-wgpu` patch,
  #3361). Click-through overlays pass input through empty space while
  individual cards can opt back in. Viewport overlays use the shared
  placement rules, so bottom toasts paint and receive presses at the
  bottom of the window.

- **Menus stay in place when their trigger disappears during exit**
  (`runtime-vocabulary` patch, #3373). Each mounted anchored overlay reuses
  its last nonempty anchor rectangle until the trigger can be measured again
  or the overlay unmounts.

- **Charts and canvases draw on the GPU host without a feature flag**
  (`canvas-vello` patch, #3377). Native builds include `render-wgpu` and
  `canvas_vello::register` selects its frame drawer automatically. The
  window renderer waited for a surface that this host never supplies.
  Existing `gpu` feature selections remain valid.

- **Removing a row during a menu exit safely cancels nested timers and animation
  frames** (`host-winit`, `host-terminal` patch, #3369). Winit releases the queue
  before dropping callback captures. Terminal keeps each cancellation flag alive
  until the scheduler visits the entry, even when a later tick owns the timer.

- **Web: moving a row of a keyed list keeps the focus inside it** (`backend-web` patch,
  `web-glue` minor; #3350). The keyed reconciler moves a mounted row with `insertBefore`, which
  removes the node and inserts it again, and the remove blurred whatever had focus inside the
  row: a list reordered from the keyboard (Alt+Up on the focused row) left focus on `<body>`, so
  the next key did nothing. A node already in the document now moves with `Element.moveBefore`
  where the browser has it (focus, selection and scroll offsets survive, no blur/focus events);
  elsewhere the backend records the focused element inside the moving node, with a text field's
  selection, and focuses it again once the move lands. web-glue: `Node::move_before`.

- **Canvases draw on the GPU host** (`canvas-vello` minor, `render-wgpu` major, `host-winit`,
  `host-macos-desktop`, `host-linux-desktop`, `host-windows-desktop`, `host-ios-gpu`,
  `host-ios-mobile` patch; #3344). On render-wgpu (host-winit and the other GPU shells) a
  canvas drew nothing, so a chart showed its labels and legend around an empty plot. That
  host draws a `graphics` node into its own frame and never fires the `on_ready` surface
  that canvas-vello's window path waits for, and canvas-native has no handler for it. The
  bars were missing from the window itself; the Robot's capture was not the cause.
  canvas-vello's new `gpu` feature (`canvas-vello = { features = ["gpu"] }`) installs a
  handler for that host. It renders through the host's per-frame drawer: vello renders into
  its own texture, which is copied into the node's target, and the canvas reports its size
  so size-driven painters lay out. `GraphicsFrame` gains `texture` and `scale` for that.
  Native GPU hosts now request the WebGPU default limits when the adapter has them
  (`render_wgpu::device_limits`), because vello's shaders need more storage buffers per
  stage than the downlevel defaults allow.

- **GPU icon paths read smooth curves** (`render-wgpu` patch; #3288). The icon path reader
  handled `M L H V C Q A Z` and stopped at the first `S`/`s` or `T`/`t`, so a filled mark
  using a smooth curve (Qwen's uses `s` four times) drew as a sliver on the GPU host while
  web drew it whole. `S`/`s` now reflect the previous cubic's second control point and
  `T`/`t` the previous quadratic's control point through the current point, per the SVG
  spec. When the previous command was not a curve of the same kind, the current point is
  the control point.

- **The robot relay forwards a request the moment it is queued** (`robot-relay` patch,
  `idealyst-cli` patch; #3284). The relay's app connection was one thread alternating a
  20 ms WebSocket read with draining the request queue, so a request queued during the read
  waited for it to time out: every robot call through the relay (web apps, and native apps
  that dial it) paid up to ~20 ms before the app saw it. A writer thread now sends each
  request as it is queued while the session thread reads the app's replies. A ping through
  the relay to an app that answers at once went from a 21 ms median to 0.13 ms.

- **The MCP `search` ranks a phrase and a guide's tags** (`mcp-server` patch; #3282). Entries
  that matched the same number of query words were ordered by kind and name, so "empty state"
  put the `charts` guide above the `layouts` guide that documents list states. Among equal
  matches an entry holding the query as a phrase (camelCase, `-` and `_` read as spaces) now
  ranks first, then one whose name holds more of the words; a guide's front-matter `tags` count
  as its name.

- **design-mcp errors say what was expected** (`design-model`, `design-mcp`; #3282). A
  `design_edit` op that doesn't parse is answered with a whole example of that op (serde named
  one missing field per call, so an agent learned `add_state`'s shape in four calls); the
  `remove_derived` op exists, and `remove_state` on a derived value says to use it. A preview
  host that doesn't build quotes the errors and their locations, not every warning's location
  in framework files.

- **A remote component can set `Button(activation)`, `Field(leading_when / trailing_when)` and
  `on_paste`** (`runtime-vocabulary` minor, `host-mock` patch; #3269). idea-ui's
  `PressActivation`, a `Fn() -> bool` predicate and a `Fn(&PasteEvent)` handler had no crossing,
  so a bundle that set one showed an error in the component's place. The activation crosses as
  a value, the predicate as a live getter into the bundle (the app re-reads it as the signals it
  reads change), and the paste handler runs in the bundle as the primitives' `on_paste` does,
  its `skip_text` coming back. `CODEC_VERSION` is 28: an app refuses a bundle built before this.
  The virtualized `Table`'s model props (rows, cells, current cell, scroller, row drag, phone
  cards) stay app-side by decision, since the column model they hang off can't cross; a bundle
  builds a `Table` from `TableRow` / `TableCell` children. Separately, host-mock's
  `forget_handlers` now drops its harness's text-area models and paste handlers, which kept
  whatever their handlers captured alive after a test unmounted (a remote `Textarea`'s whole
  bundle tree, in stream-spike's `idea_ui::forms`).

- **The OTA guide and demo start a store that can be pulled** (docs and the unpublished
  `ota-demo`; #3267). `docs/ota.md` and `crates/ota/demo/setup.sh` still ran `minio/minio`, which
  left Docker Hub in 2026-09. Both now start `rustfs/rustfs:1.0.7`, the store
  `configure devcontainer --minio` generates (#3149), and the `ota-publish` S3 tests pass against
  it. The demo's credentials file is `crates/ota/demo/s3.env` (was `minio.env`) and its container
  `idealyst-ota-rustfs`; the RustFS console is at `http://localhost:9001/rustfs/console/`.

- **A scrolling GPU text area draws a scrollbar** (`render-wgpu` patch; #3277). A text area held
  at its max height scrolled (#3273) but showed no scrollbar, where a `<textarea>` does. It draws
  the `scroll_view`'s overlay thumb along its trailing edge, sized to the share of its lines in
  view, on every skin. An area whose lines overflow its box by under half a pixel (layout rounds
  a box to whole pixels, a line height isn't) counts as fitting: it neither scrolls nor draws a
  thumb.

- **A GPU text area at its max height scrolls** (`render-wgpu` minor, `ios-sim`, `android-sim`
  patch; #3273). A text area that grew to `max_rows` stopped growing, but its lines ran on past the
  bottom edge, clipped, with the caret out of sight and nothing to scroll them. It now scrolls its
  lines inside its box as a `<textarea>` does: the wheel, a trackpad and a finger drag scroll it
  (through the same chain as a `scroll_view`, so a wheel over an area that fits or is at its end
  goes on to the scroller around it), and typing, arrow keys and a selection dragged past the edge
  keep the caret's line in view. A finger drag that starts on any text field now scrolls the
  scroller around it, and a tap there still keeps the field focused. A skin's `paint_text_field`
  receives the scroll as `TextFieldPaint::text_offset_y` and clips its caret and selection with
  `TextFieldPaint::rows_in_frame`; a skin that builds its own `TextFieldPaint` sets the new field.

- **A `SubMenu` opens from the keyboard** (`idea-ui` patch; #3266). The keys that drive an open
  menu (#3184) passed over a `SubMenu`'s own row, so a keyboard user could not open the submenu.
  The row is now one of the menu's rows: the arrows highlight it, ArrowRight, Enter or Space
  opens its flyout with the flyout's first entry highlighted, and ArrowLeft (or Escape, which
  already closed the topmost overlay) closes the flyout with the highlight back on the row. While
  a search field in the flyout's header holds the keyboard, ArrowLeft and ArrowRight stay the
  field's.

- **A gesture press suppresses text selection in Safari too** (`backend-web` patch; #3265).
  While an `on_touch` handler owns a press, the web backend cancels `selectstart` unless the
  press landed on something that owns its selection: a field, or a subtree the author opted
  back in. That opt-in was read from the computed `user-select`, and WebKit computes
  `-webkit-user-select: text` for every element (Blink computes `auto`), so in Safari every
  label counted as opted in and a press that failed to become a drag swept a highlight. An
  opt-in is now an inline `user-select` on the path to the gesture element
  (`text(selectable = true)`), a computed `text`/`all` that differs from the page root's, or one
  under a gesture element that is not selectable itself. A selection that starts in a text node
  is judged by its element. The backend-web leak tests collect garbage before reading their
  closure baseline, so a collection freeing earlier tests' listeners no longer fails them in a
  full run.

- **`idealyst dev` finds a Playwright Chromium on arm64 Linux and under `PLAYWRIGHT_BROWSERS_PATH`**
  (`idealyst-cli` patch; #3150). The headless web client's last-resort probe looked only in
  `~/.cache/ms-playwright` and only for the x86-64 `chrome-linux/` layout, so an arm64
  devcontainer (any on an Apple Silicon Mac) with Playwright's Chromium installed, or one
  installed under `PLAYWRIGHT_BROWSERS_PATH`, logged "no headless browser found". It now searches
  `$PLAYWRIGHT_BROWSERS_PATH` first, then `~/.cache/ms-playwright`, and matches the per-arch
  directories (`chrome-linux-arm64/chrome`,
  `chrome-headless-shell-linux-arm64/chrome-headless-shell`) as well as the x86-64 ones.

- **`configure devcontainer --minio` writes a store that can be pulled** (`configure` patch,
  shipped in the `idealyst` CLI; #3149). It named `minio/minio`, which left Docker Hub in
  2026-09, so a devcontainer built on a machine without the image cached failed to start. The
  service is now RustFS (`rustfs/rustfs:1.0.7`, health-checked), still named `minio` with the same
  `MINIO_*` env. RustFS does not read MinIO's data: it starts from a new `idealyst-rustfs-data`
  volume, and a project upgrading keeps its old `idealyst-minio-data` volume until it removes it.

- **A Menu or Select is driven from the keyboard** (`idea-ui` minor; #3184). An open menu took
  no focus and handled no key, so one opened from the keyboard (a table cell's pick editor,
  opened by Enter) could only be picked with a pointer. Now ArrowDown and ArrowUp move a
  highlight over the open menu's rows (wrapping; on-screen order; disabled rows passed over),
  Home and End jump to the ends, and Enter or Space picks the highlighted row, scrolling a capped
  list to keep it in view. Only the topmost open menu acts, and the panel still takes no focus.
  In `Menu`, `SubMenu` flyouts and `Select`. A `SubMenu`'s own row is not reached by the keys
  yet. Apps that drove a menu's rows with their own `on_key` (CrewForge's `PickEditor`) should
  drop it, or each key moves twice.

- **The capability-coverage gate is green again** (`capability-coverage`, unpublished dev
  crate; #3264). Nothing runs `cargo test -p capability-coverage` automatically, so since
  2026-11-13 new default-bodied caps methods (placeholder ink, content sensitivity, return
  key, `open_url_in_place`, `set_orientation`, paste, text-area selection, portal focus
  release, the layout-pass hook, the unstyled font sizes) landed without entries, and gaps
  closed since (fullscreen on Linux, Windows and the GPU backend, the GPU backend's handles,
  focus and robot keys, portal hiding, Android's robot scroll, Linux styled text) left stale
  ones. `coverage.toml` lists each new flag as `na` or `gap` and drops what is implemented;
  a `checks` GitHub Actions workflow runs the gate on every push and pull request, the
  release skill's verify step runs it too, and the `caps` module docs and
  `docs/system-check.md` say when to run it.

- **A code block inside a list item or a quote is drawn where it sits** (`markdown` patch;
  #3263). A list was pushed as one block when the whole list closed, and a quote when the quote
  closed, but a code block inside either was pushed at its own end, so `- step one` with a
  fenced block under it drew the block first and the item after it. A code block, table or rule
  inside a list or quote now splits it: the items (or quote text) before the block, the block,
  then the rest, with numbering and depth carried on. The item's own text after the block is a
  row with an empty marker at the item's depth.

- **A Table rebuilt over a surviving current cell keeps its keys** (`idea-ui` patch; #3214).
  A table's keys count only after a press lands in it, and that was a flag on the table's
  cursor, which every build makes anew. So a table rebuilt over a current cell kept above the
  rebuild (a reload) showed the ring but ignored Enter and typing until the next press. The
  table the last press landed in is now known by its `current` signal, so a rebuilt table over
  the same signal keeps the keys, and a press outside still takes them away.

- **A swipe that starts on a tappable node scrolls on web** (`backend-web` patch, `css` patch;
  #3218). The web backend wrote inline `touch-action: none` on every node with an `on_touch`
  handler, so a virtual table whose rows have a menu (every cell a tap-and-hold handler) could
  not be scrolled on a phone by a swipe that started on a cell. As on every native backend, a
  touch now goes to the scroller unless its handler claims it: such nodes keep the page's
  `touch-action: manipulation`, the browser cancels the pointer when it pans (the handler hears
  `Cancelled`), and a claimed pointer (`claim: true`, or the closure from `active_touch_claim`,
  now published on web too) stops the browser's pan and pinch by cancelling `touchmove`. A raw
  `on_touch` handler that must keep a swipe from scrolling the page has to claim it, as pan,
  pinch, drag and the slider already do.

- **`open_url` opens the browser from the GPU host and on Linux** (new `url-opener` 1.0.0;
  `render-wgpu` minor, `backend-linux` minor, `host-winit`, `host-ios-gpu`, `host-android-gpu`,
  `host-web`, `backend-macos`, `backend-ios-mobile`, `backend-android-mobile`, `backend-windows`
  and `backend-web` patch; #3181). `WgpuBackend` and the GTK backend had no URL opener, so
  `open_url` was a logged no-op and `can_open_urls()` false there. The opener is now one OS
  service, the new `url-opener` SDK (NSWorkspace, UIApplication, an `ACTION_VIEW` intent,
  `ShellExecuteW`, `xdg-open`, a `noopener` tab on web), which every native backend uses in
  place of its own copy. A GPU shell installs it with the new `Host::set_url_opener` (host-winit,
  host-ios-gpu and host-android-gpu do); a canvas mounted by host-web no longer leaves the
  page's `open_url` dead. Apps keep calling `open_url`; a workaround that installs its own
  opener after boot can go.

- **`connectivity::watch` calls back on the main thread on iOS and macOS** (`connectivity`
  patch; #3221). The `NWPathMonitor` handler ran the callback on the monitor's dispatch queue,
  so a callback that read or wrote a signal panicked (`dead-world-read`), right at launch: the
  monitor reports the current path when it starts, and that report was delivered too, against
  `watch`'s contract. Changes now go to a task on the host's executor, which runs the callback
  on the main thread and flushes after it (the path Windows already took), and the start report
  is not delivered.

- **A GTK app reads its own copied text from the clipboard at once** (`clipboard` patch,
  `backend-linux` patch; #3112). When this process's GTK owned the selection (text copied from
  one of the app's fields), a read on GTK's thread (`text_now()`, `text().await` polled there,
  `has_text()`) went through arboard's own display connection and waited for GTK to answer from
  the main loop the read was blocking: 24 s under Xvfb, then nothing. The clipboard SDK's Linux
  arm now reads GTK's in-process copy there; it finds GDK at run time, so it links no GTK. A
  focusable view's paste on Linux reads through the SDK again, with no GTK case of its own.

- **An open `Modal` (and so `Dialog`, `Sheet`) is a named modal dialog to assistive tech**
  (`idea-ui` minor, `idea-ui-layout` patch, `runtime-shared` minor, `backend-ios-mobile` and
  `backend-android-mobile` patch; #3114). The surface is a pressable (it swallows taps on the
  card), so it read as a button, and the backdrop's tap target was a second, unnamed button. The
  surface now has `Role::Dialog`, named by the new `ModalProps::accessibility_label` (`Dialog`
  passes its title), and the backdrop's tap target is hidden from assistive tech. The web writes
  `aria-modal="true"` for `Dialog` and `AlertDialog`. New `Role::labels_a_container()`: a
  labelled dialog, drawer or popover stays a container on iOS (the label no longer forces
  `isAccessibilityElement`) and Android (the label is the pane title, not the
  `contentDescription`), so its content stays readable.

- **Enter in a table cell editor's field saves once and leaves the editor closed** (`idea-ui`
  patch; #3120). On the web and desktop a text field's `on_key_down` runs first and the
  app-level key listener hears the same press after it. With `CellEdit::field_keys()` wired,
  Enter saved in the field and the listener's copy then reopened the editor (on the cell below
  with `EnterMove::Down`); Tab saved, moved, and moved again. The table now lets the listener's
  copy of a key the field acted on pass. Apps that passed `field_keys()` only on iOS and Android
  to dodge this can pass it everywhere.

- **Keyed lists on the GPU host keep the rows whose key survives** (`render-wgpu` minor; #3104).
  The engine's scene tree could not splice (its `insert_at` appended and ignored the index), so
  every reactive region nested under an anchor and a keyed list rebuilt every row on any change:
  row-local signals, hover state and running animations reset. `insert_at` now places at the
  index and moves a mounted child (DOM `insertBefore`), in the node list and the layout tree
  alike, and `supports_splice()` is `true`: regions splice into their parent, and a kept key keeps
  its row without rendering it again, as on web, iOS, macOS and Android.

- **A control inside an `on_touch` view owns its press on the GPU host** (`render-wgpu` patch;
  #3097). Only a `PressActivation::Down` pressable kept an ancestor's consuming `on_touch` from
  taking its press, so a release-mode pressable (a fold chevron in a clickable row), a button,
  a toggle or a link inside such a view never acted. Any enabled one of them now owns a primary
  press, as on web and the native backends; handlers inside it still respond first.

- **Images and graphics on the GPU host draw in paint order** (`render-wgpu` patch; #3093).
  Every image and `graphics` node drew after all of its layer's rects, so a picture in a list
  showed through an absolutely positioned dock or panel that came after the list. A layer now
  draws its rects, pictures and texts interleaved in walk order, so a later or higher-`z_index`
  sibling covers an image, as on every other backend. A failed image's placeholder draws in the
  image's place too. Texts a layer stages after its last barrier (the phone skins' keyboard key
  labels) draw over the layer; they were dropped.

- **A native view on the GPU host no longer covers what is drawn above it** (`render-wgpu`
  patch, `render-api` minor, `webview` minor; #3098). The engine counted only a later pass
  (overlay, drawer, sliding screen, keyboard) as covering a native view, so a later or
  higher-`z_index` sibling (a floating panel over a `WebView`) sat under the `WKWebView`. Now
  whatever paints after the view in walk order covers it too. New `NativeView::place_covered(at,
  covered)`: the engine hands a view the parts of its visible area it painted over; the default
  hides the view while anything covers it, as before. New `NativeRect::subtract(holes)`: the
  disjoint pieces left. The macOS `WebView` masks those parts out of the page, so a panel, menu
  or dialog shows through it as on web.

- **A server-rendered page draws an overlay that is open at render time** (`backend-ssr`,
  `runtime-shared`, `runtime-vocabulary`, `css` minor; `backend-web` patch; #3047). A Modal held
  open during SSR was in the HTML but invisible: its portal root sat in document flow, and its
  backdrop and card kept `opacity: 0`, the enter fade's first frame, because the server runs no
  frames. The SSR portal root is now placed as the web one is (`position: fixed` plus its
  placement, marked `data-ssr-portal`), and on a scheduler that runs no frames
  (`Scheduler::runs_frames`, new, `false` on SSR) `AnimatedValue::animate` lands on where the
  animation settles, written inline through the SSR view's handle
  (`tests/open_overlay.rs`).

- **An empty Linux text area is as tall as its placeholder, and the placeholder wraps**
  (`backend-linux` patch; #3041). The placeholder overlay didn't wrap, so a long one ran off the
  box's right edge, and the measure laid out only the empty buffer, so the box stayed one line
  tall. The label now wraps at the text width, and while the buffer is empty the measure counts
  the placeholder's wrapped height (`runtime_shared::text_area_content_height`), as iOS, macOS,
  Android, the GPU engine and web do. Checked under Xvfb in Docker (`tests/text_area_parity.rs`).

- **A web video from a URL plays in the page on iPhone Safari** (`video` patch; #3031). Only a
  live-stream source set `playsinline` on the `<video>`, so a `url(…)` clip went to Safari's
  fullscreen player on play and never autoplayed inline. Every `<video>` the crate builds now has
  `playsinline`; desktop browsers ignore it.

- **Server-rendered styled text renders its runs once** (`backend-ssr` patch; #3036). Styled runs
  re-apply from the theme cohort, which can run during a server render (a theme installed in the
  app's build). The SSR backend had no `update_styled_text`, and the trait default wrote the plain
  text into the outer `<span>` beside the runs, so every styled paragraph rendered twice. On the
  website that was every page's prose. It now replaces the runs in place, as the web backend does.

- **An empty text area is as tall as its placeholder** (`runtime-shared` minor,
  `backend-ios-mobile` and `backend-macos` patch; #3035). An empty `text_area` measured one line,
  so a placeholder that wraps (a long hint, a narrow phone, a larger OS text size) was cut off
  below its first line. While the value is empty the box now takes the placeholder's wrapped
  height, within `min_rows` / `max_rows`, through the new shared
  `text_area_content_height`. On macOS the placeholder also wraps now; it was drawn as one line
  that ran off the right edge. Android, the GPU engine and web already counted the placeholder.
  Linux is #3041.

- **A transform tweens over `transform_transition` on Linux and Windows** (`runtime-shared` minor,
  `backend-linux` minor, `backend-windows` minor, `render-wgpu` patch, `idea-ui` patch; #3027).
  GTK and Win32 drew a changed `transform` at once, so an Icon's `rotate` or a turning chevron
  snapped there. Both now tween it as the other backends do, from where it stands, with the
  math in one place: `runtime_shared::transform_transition` (`FoldedTransform`, the fold and its
  interpolation, and `TransformTransition`, a node's tween over its restyles). GTK steps a tween
  from its per-frame `pump`; Win32 repaints each animation frame while one runs. The GPU engine
  uses the same fold. Linux also keeps px and percent on one axis together now
  (`translateX(100%) translateX(-24px)` was its percent alone). Checks: the shared tests, the
  backend-linux tests under Xvfb in Docker; Windows is a cross-compile check only.

- **A transform tweens over `transform_transition` on the GPU engine** (`render-wgpu` minor,
  `idea-ui` patch; #3027). The engine drew a static `transform` but never read
  `transform_transition`, so a changed transform jumped where web, iOS, Android and macOS tween it:
  an Icon's `rotate`, or a style turning a chevron. Translate (px and percent), scale and rotation
  now tween together from where the transform stands on screen, so a change mid-tween reverses
  smoothly. Without a transition the transform still jumps. New: `AnimProperty::Transform`.
  Linux and Windows still jump.

- **SDKs work in an Android app on the GPU host** (`host-android-gpu` patch, `backend-android-mobile`
  minor; #3015). Under `--android --gpu` nothing published the activity to `ndk_context`. Only the
  native backend did, when it was created. So the first call into an SDK that reaches the platform
  through it (clipboard, camera, storage, net…) panicked, and `io.idealyst.*` classes could not be
  found off the main thread. The GPU shell now publishes its activity before the app mounts,
  through the backend's new `backend_android::publish_context`.

- **A `flat_list` renders over the runtime-server wire, anchored and inset** (`wire` major,
  `dev-server` major, `dev-client` major, `backend-web` patch; #2916, #2901). In
  `idealyst dev --runtime-server` a virtualized list showed nothing: the dev side dropped its
  callbacks and the client never built it. The client now builds a real backend virtualizer over
  the dev side's data, and each row it asks for is mounted on the dev side and lands in the empty
  slot the client handed its backend, sized to the row until the row arrives. Data changes,
  measured sizes, scrolls, the anchor (`ListAnchor::End`, `on_start_reached`, `on_at_end`), the
  content inset and the list's handle (scroll, scroll to an index or the end, hold a row's leading
  edge) all cross. `PROTOCOL_VERSION` is 32: `CreateVirtualizer`
  gains `item_diff`, `VirtualizerDataChanged` carries keys, sizes and changed keys instead of a
  count, the mount and attach messages name a client slot, and there are new anchor, inset,
  handle, scroll and edge messages. `Command`, `AppToDev` and dev-client's `ReplayError` are now
  `#[non_exhaustive]`; a command newer than the client is skipped and named
  (`ReplayError::Unsupported`).

- **The MCP's catalog refresh no longer holds up other cargo commands** (`idealyst-cli` patch;
  #3012). Generating the catalog wrapper ran a resolving `cargo metadata` per project, so a
  refresh over a workspace of 105 apps (idealyst-native's) ran 108 of them, each taking cargo's
  global package-cache lock. With several `idealyst mcp` sessions refreshing on every save, the lock
  was almost never free and a `cargo test` elsewhere waited on "Blocking waiting for file lock on
  package cache". The wrapper now runs one `cargo metadata` per cargo workspace and reads every
  member's dependencies from it: that refresh makes 4 cargo metadata calls and takes 27 s instead
  of 194 s.

- **A macOS Robot screenshot shows gradients as the screen does** (`backend-macos` patch; #3009).
  The screenshot rasterizes layers with `renderInContext:`, which draws a `CAGradientLayer` unlike
  Core Animation's compositor: an opaque white → black ramp came out 144 at the middle where the
  window shows 126, and `#ff0000` as `[255, 38, 0]`. For the shot, each gradient layer now shows an
  image of itself drawn with the CSS arithmetic, and is put back before the screen sees it.

- **GPU renderer in a browser: the wheel scrolls the right way** (`host-web` patch; #2982). The
  browser host negated both wheel axes against the engine's sign (the browser's own: positive
  `deltaY` scrolls content down, which `host-winit` already converts to), so wheeling down scrolled
  content up and `on_wheel` saw the opposite sign from every other backend. The delta now passes
  through unchanged, and a line-mode wheel (Firefox's mouse wheel) scrolls 16 CSS px a line and a
  page-mode one a canvas height, as the DOM backend does, where both were taken as single pixels.

- **A theme's default font loads when it is a bundled typeface** (`runtime-vocabulary` patch;
  #3007). A typeface was registered with the backend only when a stylesheet's rules named it, and
  the theme's default font (`set_default_text_font`, which `idea-theme` calls with
  `IdeaThemeDefaults.font`) takes neither path, so `font = FontFamily::Typeface(…)` alone put the
  family name on every Typography while web inserted no `@font-face` and drew the fallback (the GPU
  host likewise never fetched the faces). The theme font now registers its faces and family when
  the theme reaches the backend, once per world. An app that named the typeface in a never-used
  style variant to force registration can drop it.

- **Rich text (Safari): Enter at the end of the text puts the caret on the new line** (`rich-text`
  patch; #2921). The editor set the caret after the new break before the trailing `<br>` that
  holds the empty last line existed, and WebKit moved it back to the line above, so "after",
  Enter, "paused" gave `afterpaused`. The caret is now placed once the `<br>` is there, and a point
  just after a break that ends a text node goes before the next node, which every engine puts on
  the new line.

- **Web: a scroll view keeps its offset while its screen is hidden** (`backend-web` patch; #2933).
  A browser drops an element's scroll position when it leaves the document, and a swap navigator
  detaches a kept screen while another is shown, so a `scroll_view` inside a kept screen came back
  at the top on web (through Back and through selecting the screen again) while native kept it. A
  keyed row moved with `insertBefore` lost its scrollers' offsets the same way. The backend now
  records the offset of each scroller (`scroll_view`, `flat_list`, virtual grid) in a subtree
  that leaves the document and writes it back when the subtree returns.

- **GPU desktop apps follow the OS light/dark appearance live** (`host-winit` minor,
  `render-wgpu` minor, `idealyst` patch; #2931). host-winit took its colour scheme from the boot
  profile only, so `color_scheme()`, `system_color_scheme()` and a theme that follows the system
  never moved when the OS appearance changed, and an app had to read the appearance itself at
  launch. With a profile of `ColorScheme::Auto`, host-winit now reports the window's theme before
  the app mounts and each `ThemeChanged` while it runs; `Light` or `Dark` still pins the scheme.
  **Behaviour change:** idealyst's GPU boot (the `gpu` feature) now boots with `Auto`, so an app
  follows the OS as it does under the AppKit backend; it used to be pinned to `Light`. Adds
  `render_wgpu::Host::color_scheme_changed`, which any GPU shell calls to report the appearance.

- **GPU: a key press after its focused field was removed no longer aborts the app**
  (`render-wgpu` patch; #3006). Removing a text field or text area that had the keyboard focus (a
  reply box rebuilt while focused, a session switch) left it the key target. The next key press
  edited the removed field, marked its freed layout slot dirty, and panicked in Taffy ("invalid
  SlotMap key"), which aborted the app from inside the window's key handler. Releasing a subtree
  now drops the focus it held, in both release paths (the scene's and a `flat_list` row leaving
  the window). Ancestors still mounted that follow focus within them hear `false`.

- **GPU: text inside a rotated view turns with it** (`render-wgpu` minor; #3005). A rotated view
  turned its boxes, icons and images, but its text still drew upright. Each glyph quad of a text
  inside a rotated view now turns around the view's centre in the vertex shader (a turned glyph is
  sampled bilinearly, since its texels no longer line up with the screen's pixels), and is clipped
  after the turn against the clip outside the rotated view. Nested rotations compose. Adds
  `text_draw::prepare_text_turned`, `TextTurn`, `TextTurns` and `turn_key`; `prepare_text` is
  unchanged.

- **A shrink-to-fit view grows when its percentage-width child wraps** (`runtime-layout` patch;
  #2970). On every Taffy-laid-out host (GPU, macOS, iOS, Android, Linux, Windows), a view that
  takes its width from its content (no width, `align_self: FlexEnd`), holding a child with a
  percentage `max_width` or `width`, kept the height of its child's one-line text: Taffy measures
  the parent's height before its width is known, so the percentage resolves against nothing. Laid
  out, the child resolved it, wrapped onto a second line and spilled out of the parent (ade's
  nested chat bubble). A browser lays the parent out at its fit-content width first. The layout now
  does the same: where such a child overflows its parent, the parent is pinned to its resolved
  width and the tree laid out again, as the existing pass for a capped percentage width does.

- **GPU: a text area grows on the keystroke that wraps** (`render-wgpu` patch; #3004). Typing into
  a wrapping text area, the caret dropped onto the second line a couple of characters before the
  field grew, and until then the second line drew clipped below the field. The area's measure laid
  its text out at the field's border box (Taffy's `known` width) while the draw used the content
  box, so a padded field measured its lines wider than they drew. It now measures at the content
  box. The `runtime-layout` `MeasureFn` docs now say which box each argument is.

- **GPU: a rotated view turns its children** (`render-wgpu` patch; #2984). An animated `RotateZ`
  landed only on the view's own rect, and in radians where it was given in degrees, so idea-ui's
  `Select` chevron and any icon wrapped in a turning view stayed still. A static
  `Transform::Rotate` was dropped. Both now turn the view's whole subtree around its centre, as a
  CSS `rotate` does on web: boxes, borders, shadows, icon strokes, images and `graphics`, with
  nested rotations composing. Text inside a rotated view still draws unturned, and an
  `overflow: hidden` clip set inside one stays axis-aligned.

- **GPU: `ViewHandle::on_layout` reports a view's size** (`render-wgpu` patch; #2980, #2895). The
  GPU engine had no `subscribe_layout`, so the trait's no-op ran and an `on_layout` callback never
  fired: not at mount, not on a resize. Anything sized from a measured box kept its first guess. In
  ade, a chat picture sized from its column's width stayed at its first-frame size, and the reply
  box's height never reached the list's `content_inset_end`, so the last message (a pasted
  screenshot) sat under the floating reply box. A subscriber now hears the view's content box after
  the frame's layout (once the lists in it have measured their rows), again whenever a layout leaves
  it at a different size, and not after its subscription drops, as a `ResizeObserver` reports on
  web; what the callback writes commits without waiting for another event. A measured `flat_list`
  row whose content then grows is measured again with the rows below moved down, as before.

- **GPU: icon strokes weigh what they do on web** (`render-wgpu` patch; #2994). The GPU engine
  stroked each segment of an icon's path as its own capsule with its own antialiased edge, and
  where capsules overlap (every joint, and all along a curve, which flattens into segments much
  shorter than the stroke is wide) those soft edges stacked: at 14–20px Lucide's `eye` drew
  1.15–1.32× the ink of headless Chrome's render and `circle-dashed` 1.19–1.80×. A path now
  strokes as one outline: each segment carries its neighbouring vertices and a pixel is painted
  only by the segment nearest it, so the edge is antialiased once. Both icons now land at
  0.96–1.13× Chrome's ink, the same as a single straight line. Straight single-segment strokes
  and borders were already in line and are unchanged.

- **GPU: a menu anchored to a pressable or a button opens beside it, not at the top left**
  (`render-wgpu` patch; #2989). The GPU engine gave a `pressable` and a `button` the trait's no-op
  handle, whose rect is zero, so every `anchored_overlay` targeting one was placed against (0, 0):
  a `Menu` on an idea-ui `IconButton(bind_to)` (a ⋯ or right-click menu) opened at the window's top
  left, pressed against its edges. Their handles now measure the node's absolute frame as a view's
  does, and `click()` runs the node's press, as on macOS and web.

- **GPU: a text field reports focus and blur, so an Autocomplete closes on a click outside**
  (`render-wgpu` patch; #2990). The GPU engine never called a field's focus handler, so a
  `text_input`'s `on_focus` never ran there and `text_entry_focused()` stayed `false`: idea-ui's
  `Autocomplete`, which opens on its field's focus and closes on its blur, never closed on a click
  outside. Every focus change (a press, Escape, a field going inert, a handle's `focus()` /
  `blur()`) now notifies the field that lost focus and the one that gained it. A tap on plain page
  (nothing pressable, no scroll view) now blurs the focused field, as a tap on a pressable already
  did, and `mark_preserves_focus` is honored: a press inside a combobox's option menu or on its
  chevron keeps the field focused, as on web and macOS.

- **GPU: a container's `on_focus` hears focus within it, and a field's `on_blur` can keep focus**
  (`render-wgpu` patch; #2993). The GPU engine had no `install_focus_handler`, so a `view` or
  `pressable` `on_focus` never ran there, and it ignored a `text_input`'s cancelable `on_blur`.
  A container now hears `true` when focus lands on a field inside it and `false` when focus
  leaves its subtree, and nothing for a move between two fields inside it, as web's `focusin` /
  `focusout`; content in an overlay is not inside the containers that opened it, as a web portal's
  isn't. A press outside, Escape and the handle's `blur()` ask the field's `on_blur` first, and
  `BlurOutcome::Keep` leaves the field focused with its caret, as on macOS; a press on another
  field still moves focus. A `text_area`'s focus now feeds `text_entry_focused()` on the GPU
  engine too.

- **GPU and CPU gradients from `transparent` no longer draw darker than the web** (`render-wgpu`,
  `backend-cpu` patch; #2986). Both mixed gradient stops in straight alpha, so a `transparent`
  (rgba 0,0,0,0) stop pulled the colours beside it toward black, and a fade to the page colour (a
  chat's bottom fade) looked darker and heavier than in a browser. They now mix stops premultiplied,
  as CSS does: a stop's colour counts in proportion to its alpha. Linear and radial gradients both
  match headless Chrome to within two 8-bit steps. Opaque stops are unchanged; they already mixed in
  sRGB like CSS. The native backends followed in #2987 (next entry).

- **Native gradients from `transparent` no longer draw darker than the web** (`runtime-shared`
  minor; `backend-macos`, `backend-ios-mobile`, `backend-android-mobile`, `backend-linux`,
  `backend-windows` patch; `backend-ios-core` minor: new `install_gradient_stops` and
  `update_gradient_stop` take and return `runtime_shared::gradient::GradientStops`, and
  `install_gradient` / `set_animated_gradient_stop` keep their colour-list signatures, deprecated,
  painting the same CSS mix; #2987).
  `CAGradientLayer` (iOS, macOS), Android's `GradientDrawable` and GDI+ mix gradient stops in
  straight alpha, so a fade from `transparent` greyed toward black where CSS keeps the colour (macOS
  drew the middle of `transparent → #3366cc` as rgb(141,156,185); a browser draws about
  rgb(151,177,229)). New `runtime_shared::gradient::css_stops` rewrites a gradient's stops so a
  straight-alpha mix paints CSS's premultiplied one: an alpha-0 stop takes its neighbours' rgb
  (split in two at its offset when they differ), and a segment between two different non-zero
  alphas gets extra stops on the exact curve. The rewritten stops sit on the CSS curve, so
  backends that already mix premultiplied (GSK, Direct2D) paint the same as before. Every native
  backend now paints through it; `GradientStopColor(idx)` still indexes the authored stops, and the
  painted list is rebuilt from them on each write. Android before API 29 (no stop offsets) gets
  evenly spaced samples of the CSS gradient, so non-uniform offsets now hold there too.

- **macOS notifications work from a bundle that isn't certificate-signed** (`notifications`,
  `permissions`, `build-ios`, `run-macos` minor; #2983). macOS's notification service never
  registers an app whose bundle signature doesn't seal its Info.plist, as with a binary carrying only
  the Rust linker's signature in a hand-made `.app` (a GPU-host app). `authorize()` then came back
  `Undetermined` with no prompt, and every post failed, with no reason given. Now the permission
  request logs the system's reason to stderr, and a post the user hasn't allowed returns
  `NotifyError::NotAuthorized` on Apple too (it was `Backend("… UNErrorDomain error 1")`).
  `idealyst run --macos` signs the dev bundle ad hoc when no Apple Development certificate is
  installed (it kept the linker signature), and an app using `notifications` or `push` now always
  runs as a `.app` (`Capability::macos_needs_bundle`, `Resolved::macos_needs_bundle`), because the
  capability has no plist key to force one. A GPU-host app bundled by hand needs
  `codesign --force --sign - <App>.app`. `host-winit`'s `examples/notify_probe.sh` runs the check.

- **Icons and images fade with their parent on the GPU host** (`render-wgpu` patch; #2934). An
  icon drew its tint at full strength, and an image or `graphics` node took only its own static
  opacity, so neither followed a parent's opacity or an opacity animation: dismissing an idea-ui
  modal slid its icons away fully opaque instead of fading them. All three now paint at the
  ancestors' opacity times their own (animated or static), as fills and text already did; so does
  a failed image's placeholder, and a native view under an animated fade-out to 0 is hidden.

- **A GPU text area wraps long lines** (`render-wgpu` patch; #2925). A long line in a text area ran
  off its right edge on the GPU host. It now wraps at the field's width unless the area is
  `wrap(false)`, the area grows a row per wrapped line up to `max_rows`, and the caret, selection
  and arrow keys follow the wrapped lines.

- **`max_lines` truncates on the GPU host** (`render-wgpu` patch, `render-text` minor; #2926). A
  text with `max_lines` wrapped onto as many lines as it needed. It now shows at most that many,
  the last one cut to end in "…", and measures only those lines. `render-text`'s `Buffer` gains
  `set_max_lines` / `max_lines`.

- **A fling keeps going through a measured list on the web** (`backend-web` patch; #2897). A
  `flat_list` keeps the reader's place as rows scrolling in are measured, and it did that by
  writing `scrollTop`, which stops a fling on iOS Safari (and Chrome on Android): a flick toward
  older messages in a chat went about eight rows and stopped. While a touch or wheel gesture is
  scrolling, the list now moves its content instead and writes `scrollTop` once, when the reader
  stops (or sooner, near the top of the list). Offsets the list reports are unchanged.

- **A GPU scroll view scrolls on command** (`render-wgpu` patch; #2923). The engine had no
  scroll-view handle, so `scroll_ref.scroll_to`, a navigator's scroll restore and the Robot's
  `set_scroll` did nothing on a plain `scroll_view`, and the Robot read its offset as `(0, 0)`. The
  handle now moves the content, clamped to the scroller's range, and `on_scroll` hears it.

- **A GPU app rooted in a reactive region draws** (`render-wgpu` patch; #2920). An app whose root
  is a `switch`, `if` or `for` region, or several nodes, laid out at 0×0 on the GPU host: every
  frame was empty, its text clipped away and the window stayed blank (only code-chip fills and
  underlines showed). The engine now gives that root the window's box, as every native backend
  does (`LayoutTree::blockify_root`).

- **A timer set after a signal write sees the write on the GPU host** (`host-winit` patch;
  #2870). The winit scheduler kept microtasks, the flush among them, as 0 ms timers in the same
  map as `after_ms` timers and ran a drain in the map's order. An app that wrote a signal and
  then set `after_ms(0, f)` often got `f` before the flush, so `f` read the old value: ade's
  notifications each lagged one event behind. Microtasks now wait in their own queue and run
  before any timer and again after each, as in a browser; timers due together run in the order
  they were set, a timer cancelled earlier in the same drain doesn't run, and one set during a
  drain waits for the next wake, so a self-renewing 0 ms timer can't hold the main thread.

- **A web build with rich-text 7 extracts its glue again** (`wasm-carve` and `idealyst-cli`
  patch, `web-glue` patch; #2917). `web_glue::import!` named each import
  `<key>\n<flags>\n<js>`, with the key stringified in one piece, and rustc wraps a long token
  stream at about 80 columns: rich-text 7's 15-argument `js_rte_mount` got a line break inside its
  key, and every web build that rendered rich text failed with `unknown flag "u32)"`. The build
  pass (and the page's hot-patch `compileImport`) now reads a key until its parentheses balance,
  across a wrapped `->`, so apps on rich-text 7 + web-glue 2.9 build with only a CLI update.
  `import!` now builds the key one `stringify!` per type, so it stays on one line.

- **`scroll_to_index` aligns the row to the leading edge on Android** (`backend-android-mobile`
  patch; #2902). It used `scrollToPosition`, which only brings a row into view, so a row below
  the viewport landed at the bottom edge where web, iOS and macOS put it at the top. It now
  scrolls to the row's leading edge, just past the start inset, as they do; near the end the list
  stops at its end.

- **`scroll_to_index` lands on its row in a measured list on Android** (`backend-android-mobile`
  patch; #2930). A row was measured by its views' own size when bound (a label's text height)
  and grown to its layout size a pass later, and its size only reached the list after it was laid
  out. An end-anchored list moved by each row's growth, and a jump through rows not measured yet
  counted them at their estimate: with rows a third of their estimate it swung between the list's
  ends and never reached the row. A row now measures to its layout size when the list first
  measures it, and counts at that size at once.

- **`scroll_to_index` keeps its row at the top while the rows around it measure** (`runtime-shared`
  minor; `backend-web`, `backend-ios-mobile`, `backend-macos`, `backend-android-mobile`,
  `backend-linux` and `backend-windows` patch; #2965). The rows a jump brings in arrive at their
  estimates and then measure. An end-anchored list kept its last row in view still through that,
  which moved the row jumped to: rows a third of their estimate left it near the bottom (168 px
  down a 200 px list on web, 440 pt down 600 on iOS). On iOS a start-anchored list missed too
  (22 pt), placed by the estimates. The row now holds the leading edge until the reader
  scrolls, in either anchor mode (`AnchorDriver::hold_row`, rule 6 of `virtualizer_anchor`);
  `AnchorGeometry` gains a provided `row_start`.

- **A list or scroll view with a shadow clips its content on iOS** (`backend-ios-mobile`,
  `backend-ios-core` and `backend-macos` patch, `backend-apple-core` major; #2898). A box shadow
  on a `flat_list` or `scroll_view` with no `overflow` cleared the `UIScrollView`'s clip so the
  shadow could show, and the rows then drew over the views around the list. A view that clips
  with no style keeps clipping, and its shadow is painted on a sibling layer, as for
  `overflow: hidden`. `backend_apple_core::shadow::shadow_placement` takes whether the view
  clips on its own (`style_reset::natural_clip`).

- **A text area's handle works on the GPU host** (`render-wgpu` patch; #2903). The engine had
  no text-area handle, so an app's `field_ref` `focus`, `blur` and `insert_text`, and the Robot's
  focus and blur, did nothing on a `text_area` (inputs worked). The handle now does all of them,
  and answers `value`, `selection`, `set_selection` and `caret_rect`.

- **A fling keeps going through an end-anchored list on iOS** (`backend-ios-mobile` patch;
  #2874). An end-anchored `flat_list` (a chat) restores the reader's place after each measured
  row, and rows are measured as they scroll in, so those corrections land mid-fling. They went
  through `setContentOffset:animated:NO`, which stops a deceleration, so a flick toward older
  messages stopped within a frame or two. While the reader touches the list or a fling
  decelerates, the correction now moves `contentOffset` directly and the fling coasts on; at
  other times it still cancels UIKit's own animated offset adjustment, which would otherwise pull
  a measured chat away from its end as it opens. `examples/chat-list` reproduces it.

- **A toolbar's `start` keeps only what its content needs** (`idea-ui-layout` patch; #2873). The
  start seat reserved a fixed 200 px, so a short start (a list's count) pushed the controls at the
  right onto a line of their own on a phone. The line now breaks on start's own minimum;
  `ToolbarTabs` keeps `TOOLBAR_START_MIN` as its minimum, so tabs still get one pill and "N more".

- **A word wider than its line breaks on the web, as on native** (`css` minor, `backend-web`
  patch, `backend-ssr` patch; #2872). A path or id with no space ran past its column (a
  `LabelValue` in a narrow panel) and a clipping ancestor cut it off. The new base reset
  `css::TEXT_WRAP_RESET` (`overflow-wrap: break-word` on `html`) breaks it the way UIKit, AppKit,
  Android and Pango already do; it never changes a text's min-content width, and an author's own
  `overflow-wrap` wins.

- **The Robot's `click` on a text field focuses it** (`runtime-vocabulary` patch; #2868). A
  `text_input` or `text_area` registered no press, so `click` bubbled to whatever ancestor took
  one: a dialog's surface (the field never got it), or nothing in a drawer, where it failed with
  "action 'click' not available on this element". A click now focuses the field, as a tap does
  (an `Autocomplete` opens its list), and a disabled field refuses it.

- **The web and SSR code block scrolls a long line sideways** (`codeblock` patch; #2869). The
  portable handler built a bare `<pre>`, so a frame that clips cut a long line off on the web while
  every native handler scrolls it. The `<pre>` carries an inline `overflow-x: auto`; author
  padding stays inside the scroll region.

- **`--premint` works for an app that takes the framework from the registry** (`premint-dump`
  1.0.0, `build-web` patch, `build-ios` minor, CLI patch; #2864). `premint-dump` was unpublished,
  so generating the dump crate for any app outside this repository panicked ("is not a published
  framework crate"). The dump also aborted after writing its CSS on macOS, where `exit()` runs
  the exiting thread's thread-local destructors and the crawl's leaked trees panic in them, so
  the CLI saw a failed dump; the crawl now runs on a thread that never exits. `build_ios` gains
  `FrameworkVersions::from_workspace_manifest`, the CLI's published-crate table, now shared.

- **One terminal `cell_size` default** (`idealyst-macros` patch, `build-terminal` patch). Absent
  from the manifest, `cell_size` is 8×16 px when `targets` names any platform besides `terminal`
  and 1px = 1 cell otherwise, in both `idealyst::entry!` and `idealyst dev --terminal`. `entry!`
  ignored `targets`, and the CLI ignored the manifest's own `cell_size`, so the same app laid
  out differently depending on which built it.

- **Scrolling a long list on the GPU host shapes each new text once** (`render-wgpu` minor; #2830).
  Profiled with the new `scroll_profile` example (a `flat_list` of 400 markdown rows, scrolled
  headlessly at Retina scale, with render-wgpu's new `debug-stats` phase timers): nearly all of a
  frame's CPU went to mounting rows as they entered the window, and half of that was shaping each
  text twice, first at the 17 px placeholder size `create` used and again when the style set the
  real size and face. A new text is now shaped once, when the layout pass first needs it, with the
  style it has by then. Over 600 frames, render CPU dropped from 803 to 586 ms with three-paragraph
  rows (peak frame 5.1 → 2.6 ms) and from 1318 to 850 ms with eight-paragraph rows. A long row still
  shapes all its text on the frame it enters (about 4 ms for eight paragraphs at Retina scale).
  Upgrading: code that reads a `TextStore` buffer's glyphs straight after creating a text must call
  `TextStore::shape_pending` (or measure it) first; the renderer and layout already do. Check:
  render-wgpu's `text::regression_new_text_shaped_twice_on_mount`.

- **The GPU host shows the `cursor` style** (`render-wgpu` minor, `host-winit` patch; #2829). The
  pointer stayed an arrow everywhere: nothing read `cursor`. `Host::cursor()` now gives the shape
  for what the mouse is over, the nearest set `cursor` up the tree as CSS inherits it, the I-beam
  over a text field, and the arrow elsewhere. host-winit sets it on the window after each mouse move
  and each frame (content can move under a still mouse). Checks: render-wgpu's
  `regression_cursor_style_ignored` and host-winit's `style_cursors_map_to_their_winit_icons`.

- **An icon with live data redraws on the GPU host** (`render-wgpu` patch; #2828). The backend
  had no `IconOps::update_icon_data`, so the trait's no-op ran and an icon whose glyph follows a
  signal (`Icon(data = rx!(…))`, `icon().data_dyn(…)`) kept its first glyph: a chevron toggled
  open never turned. The node's paths, view box and fill mode now swap in place. Check:
  render-wgpu's `newcore::regression_reactive_icon_data_never_redrew`.

- **A text area on the GPU host is as tall as its rows** (`render-wgpu` patch; #2860). The
  renderer ignored `min_rows` / `max_rows` and gave every text area a fixed 144 px height, so a
  one-row `Textarea` stood several lines tall where web drew one. It now measures its lines and
  clamps them between the row bounds with `resolve_text_area_height`, the rule the other backends
  use, and grows as lines are added: one row is a text input's height. Lines still don't soft-wrap
  on this backend, so only typed line breaks grow the box. Check: render-wgpu's
  `regression_gpu_one_row_text_area_taller_than_web`.

- **Keyframe loops run on the GPU host, at the frame rate they need** (`render-wgpu` minor,
  `host-winit` example only; #2862). `ViewHandle::install_keyframe_animation` returned `false` on
  the GPU backend, so a loop with no per-frame fallback (ade's status dot) never moved, and one with
  a fallback (the indeterminate `Progress` sweep) drove an `AnimatedValue` every display frame. The
  engine now runs the loop itself for opacity, translate, scale, rotation and z-index, with the
  timing macOS and web use (each segment eased in and out, `autoreverse` plays forward then back,
  a finite loop holds its last value). It draws one frame per step the value needs to look smooth:
  the time its value takes, at its fastest, to move by a visible amount (0.05 of opacity, one
  logical pixel, 1 % of scale, one degree). A loop that needs a step under 12 ms draws every display
  frame. Measured focused on an M-series Mac with `cargo run -p host-winit --example idle_frames --
  fade` (opacity 1 → 0.25 over 900 ms, autoreversed): 26 frames/s, against 55 for the same dot
  driven by a `raf_loop` (`-- pulse`). Checks: render-wgpu's `keyframes` tests and
  `host::tests::regression_slow_keyframe_fade_redraws_every_display_frame`.

- **A GPU window launched in front draws its first frame** (`host-winit` patch; #2863). When the
  surface gives a frame no drawable (`Occluded`, `Timeout`, or a reconfigure), the frame stays owed:
  it is retried 50 ms later (a covered window after its 1 s period) and drawn at once when the
  window is shown or comes to the front. Since #2840 an idle scene asks for no other frame, so a
  window that asked for its first drawable while still opening stayed an empty gray pane until the
  scene changed. A window coming back on screen also always draws once. Checks: host-winit's
  `pacing::regression_skipped_first_frame_is_never_redrawn` and
  `frame_request_tests::regression_skipped_first_frame_stays_gray`.

- **A toggle button says on and off to screen readers: `aria-pressed` on web** (`runtime-shared`
  and `backend-apple-core` minor, `idea-ui`, `backend-ios-mobile`, `backend-macos`,
  `backend-android-mobile`, `backend-linux` and `host-wgpu-accesskit` patch). A selected
  `IconButton` (and the PageHeader toggle verb built on it) wrote `aria-selected`, which ARIA does
  not define on a button, so browser screen readers said nothing (#2788). New
  `AccessibilityTraits::PRESSED` / `UNPRESSED`, set like `EXPANDED` / `COLLAPSED`, mark a toggle
  button on or off: web writes `aria-pressed="true"` / `"false"`, iOS and macOS an
  accessibility value of "on" / "off" (now one shared `backend_apple_core::a11y_value`), Android
  the same words in its description, the GPU host AccessKit's `toggled`, and GTK `State::Pressed`
  on a `ToggleButton` role. `IconButton(selected)` sets them, off as well as on for a live
  `selected`; a static `false` stays a plain button. Web now writes `aria-selected` only on a
  tab, a row or a column header. Upgrading: a test or Robot check that looked for `SELECTED` on a
  selected `IconButton` looks for `PRESSED`. Checks: backend-web's
  `regression_web_toggle_button_writes_aria_pressed`, runtime-shared's
  `regression_toggle_button_says_aria_pressed_not_aria_selected`, apple-core's and Android's
  `regression_toggle_button_says_on_and_off`, host-wgpu-accesskit's
  `regression_toggle_button_reports_toggled_on_and_off`, idea-ui's
  `regression_icon_button_selected_reaches_assistive_tech`.

- **A text taller than its lines draws from the top on iOS and Android** (`backend-ios-mobile`
  and `backend-android-mobile` patch). A label stretched past its text by `align-items: stretch`
  centred its text vertically on iOS and Android, where web draws it from the top; a markdown list
  marker sat mid-row beside a multi-line item (#2839, #2859). iOS's label now draws into the top
  band of its content rect, and Android's label and selectable text default to `TOP | START`
  gravity. macOS already drew from the top. A label whose frame wraps its text tightly is
  unchanged. Checks: backend-ios-mobile's `label_rect_policy` tests, backend-android-mobile's
  `regression_tall_label_draws_text_from_the_top`, backend-macos's
  `label_taller_than_its_text_draws_at_the_top` (`--test text_align`).

- **A focused text input on macOS puts its caret at the end** (`backend-macos` patch). `focus()`
  and `autofocus` left AppKit's whole-text selection on an `NSTextField`, so the first key replaced
  its value instead of appending, unlike web, iOS and Android (#2814). A `select_all()` after the
  focus still selects everything; Tab focus is AppKit's own. Check: backend-macos's
  `regression_focus_puts_the_caret_at_the_end` (`--test focus_attach`).

- **Italic text draws italic on iOS and macOS without a font family** (`backend-apple-core`
  and `backend-ios-core` minor, `backend-ios-mobile` and `backend-macos` patch). `font_style: Italic`
  on a text or styled text with no `font_family` (markdown blockquotes, for one) drew upright,
  because the system-font fallback ignored the style (#2838). Every label, field and styled-text
  base font now resolves through `styled_uifont` / `styled_nsfont`, which apply the style after
  the face is found, by the shared `backend_apple_core::styled_text::with_font_style`. A named
  system family takes italic the same way. Check: backend-macos's
  `regression_italic_without_family_draws_italic`.

- **A code block takes the author's font on iOS, macOS and Android** (`codeblock` minor,
  `runtime-shared` minor, `backend-ios-mobile`, `backend-macos`, `backend-android-mobile`
  minor). A native code block drew in a fixed 13pt monospace whatever `font_size`,
  `font_family`, `font_weight` or `font_style` its `.with_style` set (#2837). The backends
  now divert those facets from the scroller to its text label, as they already divert padding:
  `set_external_content_font(node, base)` gives the label its SDK's base face, and each
  restyle layers the author's facets over it (`StyleRules::typography_over`), so a size alone
  keeps the monospace face. 13pt monospace stays the default; on Android it is now 13dp
  monospace rather than the TextView default. Span colours are unchanged: every span carries
  its own, as on web.

- **Pagination and IconButton text take their size on iOS and Android** (`idea-ui` minor).
  A page number, a ‹ › stepper and an `IconButton` glyph were text inside a styled pressable,
  and native text inherits nothing from its parent, so they drew at the platform default size
  and weight, and the active page's number lost its on-fill color (#2836). Pagination has a new
  `label` slot (color, size, Medium weight, the `active` arm's on-fill color) that styles those
  texts, and the IconButton `glyph` slot now carries the size step's font size and the SemiBold
  weight. Upgrading: restyle a page number's text through `label`, not `button`.

- **Markdown text takes the theme's size on iOS and Android** (`markdown` patch). Paragraph,
  list, quote and code text drew at the platform default size (~17pt on iOS) whatever
  `MdTheme.base_size` said (#2833). The size was set on the root and the block elements, and
  native nodes don't inherit text style from their parents. Every text node now carries its
  block's whole look: colour, size, weight, slant, and the mono face for code.

- **A kept screen's dialog hides with its screen on every backend** (`runtime-vocabulary`,
  `backend-web`, `backend-ios-mobile`, `backend-android-mobile`, `render-wgpu` patch; `css`,
  `wire`, `dev-server`, `dev-client` minor). A navigator asks the backend to
  hide the portals of a screen it keeps behind the one shown (`PortalOps::set_portal_hidden`),
  but only macOS, Linux and Windows did; on web, iOS, Android, wgpu and over the
  runtime-server proxy a dialog or popover left open on that screen stayed drawn over the
  screen in front and took its clicks (#363). Each now hides it without tearing it down:
  neither drawn nor hit-tested, shown again as it was when its screen returns. An Escape
  that a backend's own stack hands to a hidden portal now goes to the topmost shown one, as
  on the shared stack. Wire `PROTOCOL_VERSION` 31 (`SetPortalHidden`). Upgrading: rebuild
  the dev client with the server.

- **An Android text field's caret starts at the end of its text** (`backend-android-mobile`
  patch). `EditText.setText` leaves the caret at 0, so a field mounted on existing text, or one
  the app wrote a new value into, typed in front of the text: an autofocused inline editor
  opened on "team-payments" turned "billing" into "billingteam-payments" (#467). A value the app
  writes now leaves the caret after it on Android as on web and iOS, `text_input` and
  `text_area` both. On-device check: `crates/backend/android/mobile/tests/text-caret/run.sh`.

- **The sidebar clears the status bar and home indicator** (`idea-ui-nav` patch; reaches
  `idea-ui-layout`'s `AppFrame`). `AppShell`'s panel runs the full height of the leading edge,
  but its content took no safe area, so on a phone or iPad the drawer's (and a docked
  sidebar's) first row sat under the status bar while the page beside it was inset (#992).
  The sidebar's content now takes the top, bottom and leading safe-area insets as padding,
  inside its surface: the background still runs under the system chrome. Upgrading: drop any
  top spacer a sidebar added to clear the status bar itself.

- **A selected IconButton tells assistive tech it is on** (`idea-ui` patch). `selected`
  drew the accent fill but the button reported no state, so a screen reader could not hear
  that a toggle glyph (a toolbar tool, a PageHeader toggle action) was on. It now reports
  the selected state, and a live `selected` updates it in place.

- **A phone Autocomplete's sheet opens with an empty search and marks one row**
  (`idea-ui` patch). With a value set, the sheet's search box held the committed label while
  every row was listed under it, which read as a search that hadn't filtered. It opens
  empty, and a pick or a dismissal puts the label back in the field (free text keeps its
  text). Typing there also left a keyboard-cursor wash on the top row beside the solid
  committed row, though the sheet's search takes no arrow keys: the sheet draws no cursor.

- **A ListItem without `on_press` no longer washes on hover or focus** (`idea-ui` patch). The
  hover and focus background applied to every row, so a static row looked clickable. Only a
  pressable row shows it now.

- **`idealyst dev --gpu` relaunches when the GPU shell changes, from a framework checkout**
  (`idealyst-cli` patch). The watch covered only the app's crates; the shell
  (`host-ios-gpu`, `host-android-gpu`, `host-winit`) is a dependency of the generated
  wrapper, so a save to it, or to the renderer, did nothing.

- **Robot `set_scroll` and `get_state`'s `scroll` work on a `virtual_grid`** (`runtime-vocabulary`
  patch). The grid (an endless idea-ui `Table`) registered with the Robot with no actions, so a
  test could not scroll it sideways to mount a far column; it now scrolls through its handle on
  both axes, and `scroll_into_view` can move it.

- **A web hot patch compiles with the app's compile-time variables** (`idealyst-cli` patch,
  `build-runtime-server` minor, `build-web` minor, `dev-reload` patch). The rustc capture kept
  only `CARGO*`/`RUST*`/`IDEALYST*` variables and the replay clears the rest, so an
  `option_env!("API")` read as unset in every patch. The capture now records the variables
  rustc's dep-info says the crate reads (`env_deps`), and a restarted session no longer
  resumes a base built with other values for them.

- **`idealyst dev` rebuilds when a `Cargo.toml` changes beside an unchanged `.rs` file**
  (`dev-reload` patch). The decision only read `.rs` files, so a batch of a manifest edit and a
  re-saved file with identical bytes was "no UI or code change": a `--no-watch` rebuild request
  after a dependency bump left the page on the old dependencies. Any saved file the archives
  can't judge (a manifest, `Cargo.lock`, a non-Rust file, a deleted file) now makes the save a
  rebuild, as it already did alone.

- **`idealyst dev` sees edits in a directory made after it started, in a devcontainer**
  (`dev-events` minor, `dev-reload` patch, `dev-server` patch, `mcp-server` patch). Docker
  Desktop reports a directory created on the macOS host as a bare `IN_CREATE`, without
  `IN_ISDIR`, so notify's inotify backend never watched it and no save inside it rebuilt.
  The dev loop's watchers (and the MCP's catalog watcher) now share `dev_events::watch`
  (feature `watch`), which re-watches every new directory under a recursive root on Linux.

- **A Tooltip whose screen goes behind another closes** (`idea-ui` patch). A navigator that
  keeps a screen (a swap navigator, a stack's covered screens) hid the bubble with it, but
  the Tooltip still counted itself open, so the bubble came back with the screen and nothing
  took it down: no pointer leave reports a trigger that went away. It now closes as its
  screen goes behind, and a pending show is dropped. A Tooltip removed with its screen
  already took its bubble with it.

- **`idealyst build --robot` with no web target is refused, pointing at `idealyst run`**
  (`idealyst-cli` patch). The flag only builds the Robot bridge into a web bundle; on
  `build --macos --robot` it did nothing, silently. It now fails and names `idealyst run
  <macos|linux|windows|terminal> --robot` (which takes `--release`), and `build --help` says so.

- **`host-windows-desktop` builds again** (`host-windows-desktop` major, `backend-windows`
  minor). The Windows wgpu embed still called the mount API removed with runtime v2, so it did
  not compile. It now realizes the preview into the embedding app's world
  (`backend_windows::newcore::mounted_world`, new), as `host-macos-desktop` does, and requests the
  DX12 adapter and device on a worker thread so the app keeps pumping messages while the GPU
  starts. `mount` returns `MountError::NoHostWorld` when called before the app has booted.
  `WindowsHostHandle::pause` and `resume` are no-ops, as on macOS: drop the handle to tear the
  preview down.

- **A scaled `<image>` inside an `Svg` draws at its size on iOS and Android** (`svg` patch).
  An embedded bitmap shown at any size other than its own drew that many times too large: a 4×4
  PNG in a 120×60 `<image>` covered 3600×900, because usvg's `abs_bounding_box` for an image
  applies its transform twice. The walker now draws the bitmap at its own size under the
  image's transform.

- **A GPU app shows hover and press states** (`render-wgpu` minor, `render-api` minor, `host-winit`
  and `host-web` patch). Nothing was ever `state hovered`, and `on_hover` never fired; only the
  pressable a press hit was `state pressed`. The host now tracks the path under the mouse as
  web's `:hover` and `:active` do: the node under the pointer and every ancestor, interactive
  or not, are hovered (re-checked after each frame's layout, so content scrolling under a
  still mouse updates) and, while held, pressed. A press that turns into a scroll stops being
  pressed, a touch never hovers, and `EventSink::pointer_left` (called by the winit and web
  hosts when the cursor leaves) ends hover. `Host::refresh_hover` and `Host::pointer_left` are
  public.

- **An `if` or `for` no longer hides the content beside it from the GPU's pointer**
  (`render-wgpu` patch). A reactive branch mounts a box-less anchor whose frame is its parent's
  whole box; mounted after its siblings, it claimed every point over them, so nothing under it
  was hovered, pressed or sent `on_touch` (the docs sidebar, whose items are followed by a
  reactive section). Only an anchor's descendants claim a point now.

- **A GPU window keeps running while async work waits** (`host-winit` patch). host-winit
  installed no async executor, so `spawn_detached` ran a future to completion on the main
  thread: a socket receive loop froze the window for good, and a slow request stalled it
  (#927). A main-thread executor now polls each future up to its next `.await`; a wake from any
  thread posts the next poll through the event loop. An app's own workaround executor can go.

- **A GPU window stays live while its graphics device starts** (`host-winit` patch,
  `host-macos-desktop` patch). The first GPU adapter request in a process (Metal's device
  discovery) took 3–14 s on a loaded Mac and ran on the main thread, so a new `dev --gpu` window,
  or a desktop GPU embed, froze until it finished. The request now runs on a worker thread:
  host-winit shows the window, mounts the app and takes input meanwhile, then draws the first
  frame (and answers any Robot screenshot asked for meanwhile) when the device arrives.

- **The Robot's real input reaches a GPU app** (`render-wgpu` minor). `pointer_native` (tap,
  press, release, hover, drag) answered "this backend has no native input" on the GPU backend,
  so E2E could not touch a GPU app on the phone shells, where `tap` is adb-only (#940). The
  backend now queues the Robot's pointer steps and the host replays them through its own
  `pointer_down` / `pointer_move` / `pointer_up` on the next frame, the path a shell's real
  events take, so no shell hook is needed: one finger under a touch skin (which refuses hover
  and a secondary click, as the touch backends do), the mouse under a desktop one.
  `headless::Screenshotter::tick` runs a frame's work without drawing, and
  `Host::pump_injected_input` lets a shell deliver the input when woken, as host-winit does: a
  covered window gets no frames.

- **A GPU text input reports and takes focus from the Robot and its handle** (`render-wgpu`
  patch). `find_element` read `focused: false` for a GPU text input even right after the
  Robot's own `focus`: the backend had no text-input handle, so `focus`, `blur` and
  `insert_text` did nothing, and it gave no `is_focused` answer (#940). Focus now lives on the
  backend, the handle moves it, and the host raises or lowers the keyboard for the change on
  its next frame, as for a press.

- **GPU safe-area padding survives the author's padding and collapses under the keyboard**
  (`render-wgpu` patch). The GPU backend wrote a `.safe_area(...)` inset as one combined padding,
  so an author padding applied after it replaced the inset: with the insets known before mount
  (every Android GPU launch), a padded root container drew under the status bar until a rotation.
  The same write kept a `.safe_area(BOTTOM)` composer's home-indicator inset under the keyboard,
  leaving a gap that tall above it. The inset now goes in the layout's safe-area layer, as on
  UIKit and Android: it adds to the author's padding whenever either changes, and a `Padding`
  avoider's keyboard collapses a bottom inset it covers.

- **A native-skinned GPU host no longer reserves a keyboard band** (`render-wgpu` minor). With an
  input focused, the simulated on-screen keyboard clipped the bottom of the screen and swallowed
  taps there even under `NativeSkin`, which draws no keyboard: the iOS GPU shell showed a blank
  band (#962). Only a skin with key rows raises the simulated keyboard now. Under a native skin
  the shell reports the system keyboard with the new `Host::set_system_keyboard_height`, which
  publishes `keyboard_inset()`, scrolls the focused input clear, and moves every
  `keyboard_avoiding_view` (until now inert on the GPU backend): `Padding` pads by the overlap,
  `Translate` lifts on the keyboard's timing and takes taps where it is drawn. With a hardware
  keyboard the shell reports nothing and nothing is reserved.

- **GPU text keeps a word too long for its line whole** (`render-wgpu` patch). A word wider than
  its line broke across lines, so a narrow upper-case table header drew "NOTIFICATIO / NS"
  (#931). Text now breaks only between words, and a longer word overflows its box, as CSS's
  default `overflow-wrap: normal` does on web.

- **Markdown inline code and links stay inside their paragraph** (`markdown` patch,
  `runtime-shared` minor, `css` minor, `backend-apple-core` minor, `backend-macos`,
  `backend-ios-mobile`, `backend-android-mobile` and `render-wgpu` patch). Each inline run was
  its own text node, so on the GPU and native hosts, which have no inline formatting context,
  a paragraph with inline code or a link stacked into a column, one run per line (#930). A
  block's runs are now one styled-text node that the platform text engine wraps as a unit.
  Code chips lose their 4px side padding, which styled runs can't express on every host.
  `TextRunStyle` has a new `strikethrough` field so `~~strike~~` keeps its line; every
  backend draws it, and Apple's `RunAttrs` has a matching `strikethrough` field.

- **GPU text on a 1x display is as heavy as a browser's** (`render-text` minor, `render-wgpu`
  patch). Text on a non-Retina monitor looked thin and soft next to the same app in a browser.
  Core Text's font smoothing grows every outline slightly, light text on dark about twice as much
  as dark text on light; the GPU drew the bare outline. Glyph outlines are now grown by Core
  Text's amounts (the factors WebRender and Pathfinder use), keyed on whether the text is light,
  which brings the ink within 7% of Chrome's at 1x and 2x in both polarities. `GlyphKey` has a
  new `light_text` field.

- **Rotated GPU shapes are antialiased; icons no longer look pixelated at 1x** (`render-wgpu`
  patch). A rect's quad covered exactly the rect, so the outer half of every edge's
  antialiasing ramp was never drawn: edges on the pixel grid were unaffected, but a rotated
  shape (every icon stroke is a rotated capsule) drew stair-stepped. The quad now reaches one
  point past the rect so the edge fades out.

- **GPU edges are crisp on a Retina screen** (`render-wgpu` patch). Rect, border and clip edges
  were antialiased over one point, which is two device pixels at 2x, so an edge lying on a pixel
  boundary still left its outer device row and column a quarter uncovered (a red box's edge
  came out `[255, 64, 64]`, and an `image()` blended its top row with the page). The ramp is
  now one device pixel at any scale.

- **A GPU colour transition from `transparent` no longer flashes gray** (`render-wgpu` patch).
  `lerp_color` blended each channel straight, so the midpoint of `transparent → white` was a
  half-opaque gray. It now blends premultiplied, as CSS and the macOS backend do: the midpoint
  is the target colour at half alpha.

- **A GPU app on macOS no longer jitters while its window is resized** (`host-winit` patch).
  During a live resize the window showed the last frame stretched to the new size until the next
  one arrived, so fixed-width content (a sidebar) seemed to grow and shrink. The Metal layer now
  pins its contents top-left instead of stretching them, and each resize draws a frame at the
  new size inside the resize's own Core Animation transaction.

- **The GPU backend draws a frame in one pass and one submit** (`render-wgpu` patch). It used to
  start a render pass and a queue submit, each with its own buffer upload, wherever a rect was
  drawn after text, which on a docs page is hundreds of times a frame: 15–20 ms of main-thread
  time on every frame, idle ones included, in the size-optimized build. Each pipeline now
  uploads the frame's instances once and the pass draws them as ranges, in the same order, so
  output is pixel-identical and a frame costs about 2 ms of CPU.

- **An `Autocomplete`'s phone sheet shows its `header` and `footer` slots** (`idea-ui` patch;
  #785). Below `Sm` the sheet built only its search and rows, so a footer action such as
  "New contact" was gone on phones. The header now sits under the sheet's search and the footer
  is its pinned foot, built per open with the same `AutocompleteSlotCx`: `query` is what was
  typed in the sheet, and `dismiss` closes the sheet.

- **Table rows from a reactive `for` or `if` line up with the written rows** (`idea-ui` patch,
  `table` minor, `runtime-scene` minor, `runtime-vocabulary` minor; #591). The table styled and
  placed its rows once, at build, and a region that reads a signal builds its rows later, so
  those rows missed it: on web, in a table with a `flex` or `max_width` column, they piled into
  one grid item under the first column; on native they panicked (`no handler registered for …
  TableRowPrim`). The table now lowers each row as a region builds it, the way it lowered the
  written rows: column model, density, inset, `Plain`, cell styles, frozen and pinned columns,
  `ColSpan::Rest`. On native, every cell of a table with a region is placed by column only.
  Features worked out from the rows at build (`selection`, `on_reorder`, `on_group_reorder`,
  `cells`, `empty`, `scroller`, a row's `bind_to`) panic at build in such a table, with a message
  saying to rebuild the table in a `match` instead. `runtime_scene::map_region_builds` and
  `is_region` let a container transform what a region builds.
- **`for c in 0..n` writes out table cells and rows** (`idea-ui` patch, `table` minor,
  `runtime-vocabulary` minor; #364). A `for` over a range whose body is one node becomes one
  repeat item, which the table read as a single opaque child: cells written that way panicked
  (`no handler registered for … CellMarker`). The table and its rows and sections now expand it
  with `runtime_core::expand_repeats`.
- **A missing `table::register` says what to call** (`runtime-scene` minor, `table` minor). The
  realize panic for a web table without its handlers named only an internal payload type; it now
  reads ``call `table::register(registry)` in the registration function the app passes at
  boot``. Any SDK can do the same with `runtime_scene::name_registration::<Payload>(call)`.
- **A hot patch of code that clones or drops a `JsValue` no longer blanks the page on
  wasm-bindgen 0.2.130** (`build-web` patch, `backend-web` patch, `dev-reload` patch, `dev-events` patch; #564).
  wasm-bindgen 0.2.130 added `__wbindgen_externref_statics_end`, a run-time intrinsic its CLI
  lowers to a constant, called from `JsValue`'s inlined `Clone`/`Drop`. The hot-patch planner
  took it for a bindgen-time descriptor and made it a trap, so the first `JsValue` drop in
  patched code threw; a page reloaded after the patch threw during its first mount and stayed
  blank, every reload and every resumed session after it too. The base now carries a trampoline
  for it that the CLI lowers to the same constant. A throw out of patched code during the first
  mount or a rebuild is now reported to the console, the Robot's `get_logs` (source `hot-patch`)
  and the dev session, which drops the patch from what it replays to reloaded pages and rebuilds;
  a plain terminal now prints a failed page ack (`[web page] hot_patch failed: …`). Before, the
  Robot showed a connected app with empty logs and the terminal said nothing.
- **A Flow's step list no longer scrolls with the step** (`idea-ui-layout` patch). From `Md` the
  list was a sticky child of the step's scroller, so it rode up with the step for the first
  stretch of a scroll before it caught. It is now a column of its own beside the step's column:
  it never moves, and scrolls itself only when it is taller than the window. The step's heading
  now sits over the step alone, not over the list. Below `Md`, and with a companion, nothing
  changes.

- **A Flow's done step shows its check** (`idea-ui-layout` patch). The check was drawn in the text
  colour on the text-coloured badge, so a done step's badge was a blank dark circle. It is drawn
  in the badge's foreground, the surface colour.

- **A full-screen modal covers the strip above the keyboard in iOS Safari** (`idea-ui` patch).
  `ModalPresentation::FullScreen` (and so `Dialog(phone = DialogPhone::FullScreen)`) shrinks its
  content for the keyboard by padding the layer around the surface, and that padding was
  unpainted: Safari's translucent keyboard bar and URL pill sit inside the keyboard's measured
  height, so about 100 pt of the page under the modal showed through them. The padding now takes
  the surface's background, with any app restyle of the `surface` slot, so the modal reads as
  filling the screen while its content still ends at the keyboard.

- **Removing a focused text field takes the keyboard with it on Android** (`backend-android-mobile`
  patch). A field unmounted while typed into (an inline cell editor that saved, a dialog that
  closed) left the soft keyboard up, serving nothing, and after a hardware or emulator key the
  whole app looked dimmed. The field now hides the keyboard as it leaves the window while the
  keyboard still serves it, as on iOS. The dim was Android's default focus highlight on the app
  root that took the field's focus; the root, the app-level key listener's root, the pointer-lock
  root and a focus-trapping modal no longer draw one.

- **A bottom sheet stays on screen when the keyboard opens in iOS Safari** (`backend-web`
  patch). Safari pans the visual viewport up to the focused field, which carries a fixed sheet
  up with the layout viewport, and the keyboard avoider then lifted the sheet by the whole
  keyboard on top of that: a phone `Dialog` with a field went off the top of the screen, field
  and all. Avoiders now measure the keyboard's top past the pan (`visualViewport.offsetTop`) and
  follow it as it changes. Once the keyboard settles, the focused field also scrolls into its
  nearest scroller's view, since a sheet that shrinks for the keyboard does so after the field
  took focus.

- **A virtualized `Table` no longer aborts a macOS app when it goes away mid-scroll**
  (`backend-macos` patch). The AppKit observers behind `on_scroll`, scrollport and frame
  reports, key-value changes and end-of-travel defer their callback a turn; removing the
  observer stopped new notifications but not a turn already queued. A table rebuilt or left
  while its scroll view settled then took a scrollport report after its scope was gone, and the
  write to a disposed signal aborted the app (`stale-signal-handle`). A queued turn now runs
  only while its observer is still registered.

- **The rich-text editor counts as a text entry** (`rich-text` patch). `text_entry_focused()`
  stayed `false` while the editor had focus, so an app's bare-key shortcuts (Enter opening a
  row, Space ticking it) took the keys typed into it. The editor now claims it while focused on
  every backend, whether or not the app listens to `on_focus_change`, and lets go when it is
  removed.

- **Enter at the end of the rich-text editor's text puts the caret on the new line** (`rich-text`
  patch, web). The line break went in, but with no line after it to hold the caret, the browser
  put the caret back before it, so the next words joined the line above, about every other
  Enter. A line the reader empties with Backspace also no longer leaves a line break at the end
  of the value: the `<br>` the browser keeps in that line is not read as one.

- **A text area reports focus changes on macOS** (`backend-macos` patch).
  `TextInputOps::set_text_input_focus_handler` on a `text_area` node did nothing: it reached only
  a text field's cell. It now also reaches the text area's own text view, whose first-responder
  changes are its focus events, alongside the `FOCUSED` state driver. The rich-text editor's
  `on_focus_change` uses it.

- **A virtualized `Table` scrolled down no longer builds cells for columns off screen**
  (`runtime-shared` minor, `runtime-vocabulary` minor, `idea-ui` patch, `backend-web`,
  `backend-macos`, `backend-ios-mobile`, `backend-android-mobile` and `host-mock` patch). A
  grid's overscan was one factor for both axes, and the table asked for half a viewport, so
  every row a vertical scroll brought in was also built for the columns half a viewport past
  each side edge. Overscan is now per axis: `GridOverscan { x, y }` in `runtime-shared`, which
  `GridMetrics::visible_window` / `pane_window` and `GridOps::create_virtual_grid` take (a bare
  `f32` still converts to both axes for the metrics). The grid builder keeps `.overscan(f)`
  for both axes and adds `.overscan_axes(x, y)`; the table now asks for half a viewport of rows
  and a tenth of one in columns, so the next column is already built when a sideways scroll
  starts and the rest mount as it reaches them. A backend that implements
  `create_virtual_grid` takes `GridOverscan` in place of `f32`. The remote codec moves to
  version 20: `Node::VirtualGrid` carries the per-axis overscan.

- **A built `Table` keeps its scroll position when it is rebuilt from new rows** (`idea-ui`
  minor, additive; `host-mock`). A built table takes its rows at mount, so an app showing changed
  data rebuilds it, and the new scroller started at 0: the horizontal and vertical position were
  lost after every save. A `Table(scroll_x)` or `Table(scroll_y)` handed a `TableScroller` now
  records its scroll offset into it, and a table that mounts later with the same scroller starts at
  that offset once its rows first lay out. `TableScroller::offset()` reads it and
  `set_offset(x, y)` moves the table there (`set_offset(0.0, 0.0)` starts the next table at the
  top). Before, the scroller did nothing without `scroll_y`. host-mock's `fire_layouts` delivers a
  layout to every live `on_layout` subscription.

- **Scrolling a virtualized grid lays the page out once per scroll event** (`backend-web` patch,
  `idea-ui` patch). The web grid's scroll handler re-windowed (mounting, placing and parking
  cells) and then read `scrollLeft` / `scrollTop` again for `on_scroll`, so the browser laid the
  page out a second time inside the event; the sideways-scrollbar check read the box again
  after the spacer's writes too. The handler now reads the offsets and the viewport once,
  before any write, hands the same numbers to the window and to `on_scroll`, and skips the
  scrollbar check while the content size and viewport are unchanged. The virtualized `Table`'s
  own scroll handler asked the grid for its scrollport on every scroll, which on web reads the
  box and its computed borders after those writes; it now keeps the scrollport the grid
  reports through `on_scrollport`.

- **The light theme's neutral and secondary Soft fills are visible** (`idea-theme` patch).
  Light `neutral.soft_bg` was the opaque `#f5f5f4`: 1.06:1 on `surface`, and lighter than the
  `background` ground, so a neutral Soft button (and the default `Avatar` disc) all but
  disappeared. Light neutral and secondary Soft fills are now translucent grays
  (`rgba(82, 82, 80, 0.12)` and `0.14`), about 1.2:1 on `surface` and on `background` like the
  dark theme's, and they darken a surface an app recolours by the same step. Their hover and
  pressed steps follow.

- **A field in a dialog on a screen that went behind gives up keyboard focus**
  (`runtime-vocabulary` minor, `host-mock`, `backend-web`, `backend-macos`, `backend-ios-mobile`,
  `backend-android-mobile`, `backend-linux`, `backend-windows`). A portal whose screen a navigator
  keeps behind the one on show hides, but a text field inside it kept focus, so keys typed right
  after navigating went into a field nobody could see. The portal handler now releases focus held
  inside the portal before hiding it, through the new `PortalOps::portal_focus_release` (the
  field's blur runs as a user's would). Focus is not given back when the screen returns.

- **A ⌘ shortcut fires every time, not once per page load, on a Mac browser**
  (`runtime-shared` patch). macOS browsers send no `keyup` for a key released while ⌘ is held,
  so after ⌘Z the app-level key dispatcher kept `KeyZ` held and marked every later ⌘Z
  `repeat: true`; an `on_key` shortcut checking `is_press()` fired once until the window lost
  focus. The first event that reports Meta up (the Meta key's own release) now releases every
  key pressed while Meta was held, with a synthesized `Up` before that event. Modifier keys keep
  their own releases. On every backend, a key still physically held after ⌘ comes up is
  released early and its next auto-repeat arrives as a fresh press.

- **An open menu no longer makes page scrolling wait on the main thread** (`runtime-shared`,
  `runtime-vocabulary`, `backend-web`, `idea-ui`, `dnd`; minor, additive). Any app-level pointer
  listener installed the web source's `wheel` listener non-passive, so Chrome held every wheel
  and trackpad scroll until the main thread answered — and idea-ui's menu rows (press-drag and
  flyout hover), a `DragContext` and `pointer_state()` keep such a listener for as long as they
  live. A listener now says whether it may cancel a wheel: `WheelDefault::Cancelable` (what
  `on_pointer` / `add_pointer_listener` register, unchanged) or `WheelDefault::Passive`, through
  the new `on_pointer_with` / `add_pointer_listener_with` (`pointer_input::add_listener_with` in
  `runtime-shared`). The sink carries the answer (`PointerSink::cancels_wheel`) and is re-sent
  when it changes; web listens passively while no live listener may cancel. A passive
  listener's `PreventDefault` for a `Wheel` is ignored on every backend. The framework's own
  watchers (menu rows, `DragContext`, `pointer_state`, the desktop Back-button listener) are
  passive.

- **A virtualized `Table` of text reuses its cells' content** (`idea-ui` minor). The grid
  keeps a cell's box when it points the cell at another row, but `VirtualRows::new` content is
  built for one row, so every rebind rebuilt it: a scene realize, its styles and new native
  nodes for each cell a scroll brings in. The new `VirtualRows::text(count, id, text)` draws
  each cell as a plain `Table`'s text cell (body text style, the column's `align` and
  `truncate`) and builds it once; a rebind changes only its text, building no node (a one-text
  `new` cell builds one per rebind in the test table, more for richer content). Richer content
  keeps `VirtualRows::reusing`, which hands the cell its row as a `Memo<usize>`.

- **The next page of a virtualized `Table` no longer rebuilds the rows on screen** (`idea-ui`
  minor). Every change to the rows moved one version for every row, and a `VirtualRows::new`
  cell rebuilds its content when its row's version moves, so each page landing from
  `on_end_reached` rebuilt every mounted cell (80 of 80 in the test table; about 560 cells and
  175–196 ms in a 28-column list). The page `on_end_reached` asked for now keeps the versions
  of the rows before it when it only appends rows, and none of their cells is rebuilt. Any other
  update, an append the app makes on its own included, still rebuilds every mounted cell: it may
  carry edits to rows already shown, and the table can't tell which row it touched. The new
  `VirtualRows::row_version(|i| …)` says so: a cell is then rebuilt exactly when its row's
  version moves, including an edit that arrives with a page.

- **An opened toolbar search draws one box, the field** (`idea-ui-layout` patch, `idea-ui`
  minor, `runtime-shared` minor). `ToolbarSearch` opened its field in a `Popover` with the
  surface's padding, border and fill stripped. The surface kept its corner radius, shadow and
  180 px width floor, so a squarer shadowed panel stuck out round the pill-shaped field. The
  field now opens in a `Popover(bare = true)`, a new mode with no surface of its own, and the
  field's own box casts the popover's shadow (`popover_shadow()`) in the field's shape.
  Building it turned up a `Field` bug: an adorned field draws its box on a row shell around a
  flat input, but a per-instance `input` override reached both, so a shadow or fill drew twice.
  The inner input now takes the override without what paints a box (fill, border, radius,
  shadow), using the new `SlotOverride::map_rules`.

- **A full-stack server's `cargo run` no longer builds the server a second time**
  (`idealyst-cli`). `idealyst dev` builds the server, then starts it with `cargo run`. When the
  tree moved in between (another agent's save in a shared checkout), `cargo run` compiled it
  again with the port closed, raced the watcher's build of the same save in the same target
  dir, and exited 101 when that save was half done. It now runs with the CLI as a rustc
  wrapper that refuses to compile. A stale run stops at once, and the session rebuilds the
  server through its watcher and starts that build. The start after a refusal may compile, so a
  target dir where cargo finds every build stale still gets a server.

- **A full-stack server that exited is started again by the next build** (`idealyst-cli`,
  `mcp-server`). With the server hot-patch tier on, a save made while the server was down went
  to the patch step. When the save matched the last build, the patch step applied nothing, so
  no build ran and nothing restarted the server. While the server is down, saves are now always
  built, and that build starts it. A spawn failure also marks the server down. The MCP's dev
  status drops the server's `server_down` once it answers again, instead of showing the last
  exit forever.

- **A virtualized `Table`'s header labels stay on their columns on web** (`backend-web` patch).
  After a sideways scroll and back, header cells showed other columns' labels. The web grid
  handed a cell's reuse class to JavaScript as a number, and a JS number cannot tell apart the
  classes `Table` gives its header cells (`u64::MAX - column`). Every header cell then went into
  one recycle pool and was reused for whichever column came next, keeping its old label. The
  class now crosses as its exact decimal string.

- **`insert_text` and `replace_range` on a web text area can be undone** (`backend-web`,
  `web-glue` patch). They spliced the text with `setRangeText`, which never enters the browser's
  undo history, so Cmd+Z after a typeahead pick did nothing or undid the typing before it. On a
  focused field they now edit through `execCommand('insertText')`, one undo step like the other
  backends'.

- **`insert_text` on a text area leaves the caret after the text everywhere** (`backend-web`,
  `backend-android-mobile`, `backend-windows` patch). Web's `setRangeText` left a collapsed caret
  before the inserted text; Android counted the inserted text in characters where Java counts
  UTF-16 units, so after an emoji the caret landed short; a Windows text area took a `\n` in
  the inserted text as a bare line feed, which a multi-line `EDIT` does not break on.

- **A `#[component]` body may end in a bare `.into()`** (`runtime-macros-expand` patch). The
  macro wraps the body's last expression in `IntoElement::into_element(…)`, which left a trailing
  `view(..).with_style(s).into()` with no target type (E0283), though the same body compiled in a
  plain fn returning `Element`. A bare `.into()` tail is now converted to `Element`. The components
  guide also says what to do when an inline `String` prop (a `Reactive<String>`) is passed on to a
  plain `String` field.
- **The "target dir drops sub-second file times" warning says what it measured** (`build-ios`
  patch). The warning that cargo will rebuild everything on a filesystem that rounds the file times
  it sets now names the two fractions it read back and the mount the directory is really on, and
  says that a volume configured there is not mounted at that path when its mount point was removed
  from the host side. It fired, correctly, for a target dir whose compose volume had been shadowed
  that way, and its old text sent the reader to check a setting that was already right.

- **A dragged table row stays under the pointer as it crosses other rows** (`idea-ui` patch). The
  held row's slide spring, on the same translate as its pointer-follow offset, was re-aimed at the
  0 it rested at each time the landing slot changed, and a spring re-aimed at rest still writes a
  frame: the row snapped back to its slot until the pointer next moved, flickering at every row it
  crossed (row and group drags in a plain `Table`). The springs are now only re-aimed when their
  target moves.

- **A web hot patch reaches the app root and the plain functions it calls** (`idealyst-cli`,
  `build-web`, `backend-web`, `runtime-vocabulary`, `idealyst-macros`). A patch took effect only
  in code reached through a `#[component]`: an edit in a plain root `fn app()` or a function it
  calls, an `effect!` or `spawn_then` callback set up there included, was built, reported as
  "N function(s) redirected" and never ran, through reloads and restarts too. `idealyst::entry!`
  now boots through `glue::__hot_root`, the build finds the root from that instantiation's name,
  exports it from the patch, and the page slots it (a plan at version 4, which a page that reads
  only version 3 refuses, so it rebuilds). A change some path reaches from neither a component
  nor the root (an app that boots without `entry!`) no longer patches silently: the build names
  it and the session rebuilds. An app picks up the hot root when it moves to the new `idealyst`.
- **A table group's band lines up with the rows' actions under a pixel edge inset** (`idea-ui`
  patch). With `inset_x` / `inset_right` set to `TableInset::Px`, the band's spanning cell took
  the trailing inset as inline padding, which its `row_kind: band` arm cannot zero: in a table
  that fits, the band's trailing `⋯` stood one inset left of the rows' `⋯` in
  `TableColumn::actions`; in a `scroll_x` table, where the band's bar is capped at the viewport,
  the actions ran one inset past the viewport's edge and were clipped. The band's cell now takes
  no trailing inset. Its actions keep the actions column's compact padding over an icon column,
  and take the trailing inset over a text column, ending where the rows' text ends.
- **A collapsible table group's rows indent under its band** (`idea-ui` minor). The band's title
  sits past its collapse toggle, while the rows' first cell started at the plain cell padding,
  so a child row read further left than its band. A collapsible group's rows now start one
  `group_row` step (`spacing.md`, restyleable) past the band's title. `TableGroup(indent_rows =
  Some(…))` turns it on or off for any group; a group with no toggle keeps its rows where they
  were unless it asks.
- **A table group's band continues the frozen columns' scroll-edge hairline** (`idea-ui` patch).
  In a plain `scroll_x` table, each frozen cell draws its inner-edge line while columns scroll
  beneath it; a band is one spanning cell with no frozen cell, so the line broke at every band.
  The band's bar now draws both edges at the frozen blocks' widths, across the row's full height,
  from the same scroll state (`band_edge` slot).
- **Resetting a resized column brings its header back with the rows** (`table` patch). In a
  `scroll_y` table, the split head's sizer floored each body column at the header's width as first
  laid out. For a column with a fixed width, that floor is just the column's width at that moment,
  so a table laid out at a resized width (334px, say), then reset to its spec (280px), kept a
  334px floor that overflowed the 280px track. The header followed the overflow and stood 54px out
  of line with the rows. A fixed-width column's sizer now takes no floor.
- **A table's actions column keeps its width when no column fills** (`idea-ui` patch). With every
  column given a width and none `fill`, a table wider than its columns stayed a browser auto table,
  which shares the spare width among every column: the 52px actions column grew to 105px in a 1280px
  table, and its menu buttons left a group band's. The unfrozen, non-icon columns now share the spare
  width in proportion to their widths, and frozen and icon columns keep theirs. A table with a
  content-sized column is unchanged.
- **A typeface's text falls back to its own generic family on web, not the browser's serif**
  (`css` patch, `backend-web` patch, `backend-ssr` patch). A `Typeface`'s `font-family` named only
  its family and its `@font-face` rules left `font-display` at the browser's default, so until a
  weight's file arrived its text was invisible, then set in Times. The family now carries its
  declared `SystemFallback` as a generic stack (`system-ui, sans-serif` for sans or none, `serif`,
  `ui-monospace, monospace`), and every `@font-face` declares `font-display: swap`.
- **The Robot's `get_logs` shows panics** (`runtime-shared` patch, `backend-web` patch,
  `backend-apple-core` patch). A panic went only to the platform log (`console.error` on web,
  NSLog on Apple); on web the page kept running, so an agent driving it saw a click do nothing
  and no error anywhere it could read. The panic hooks now also record the report in the Robot's
  log buffer under source `"panic"` (`runtime_shared::logging::record_panic`). A web Robot build
  also records uncaught JS errors and unhandled promise rejections (source `"js-error"`).
- **The MCP says when a driven app has panicked** (`runtime-shared` patch, `mcp-server` minor). The
  bridge's new `health` verb reports the app's first panic. `wait_for_app` lists it as `panicked`,
  and every Robot call adds a warning naming it, so an action that silently did nothing in a
  half-updated page is explained. Apps built before `health` simply report nothing.
- **`overlay(layer = …)` and `anchored_overlay(layer = …)` work in `ui!`**
  (`runtime-macros-expand` patch). `PortalLayer` came with a `.layer(…)` setter on both overlays
  but no entry in the macro's prop tables, so the inline form was rejected and a toast could only
  be lifted above a modal with the builder chain.
- **`describe` and `search` find the `push` and `notifications-fcm` SDKs** (`mcp-catalog`
  2.7.2). Both crates shipped without catalog entries; the `notifications` entry also no
  longer says server-side push delivery is the app's job.
- **A web recording asks for H.264 `avc3`, not `avc1`** (`media-writer` patch). On Chromium,
  `MediaRecorder` turns a bare `video/mp4` into avc1, which fixes the codec parameters once for
  the whole file. Recording a GPU surface's capture, Chrome logged `When using "avc1" for mp4
  encoding, the codec description is not supposed to change` at the start of every take, with
  no resize in the app. The writer now asks for `video/mp4;codecs=avc3` first; it keeps the
  parameters in the stream, so the file is still MP4 and plays the same. Browsers without
  `avc3` fall back to `video/mp4`, then WebM, as before.

- **`idealyst dev --web` names the version gap on a project older than idealyst 6.0.0**
  (`idealyst-cli` patch). A local web dev session builds with the facade's `dev` feature, which
  idealyst 6.0.0 introduced, so a project locked to an older idealyst stopped in its first
  build with cargo's bare "does not have that feature". The CLI now reads the project's
  `Cargo.lock` first and says which idealyst it found, and that the way out is to bump it to
  6.0.0 or later or to run CLI 1.29 or older.

- **A table group's band lines up with the rows' text under a pixel edge inset** (`idea-ui`
  patch). With `inset_x` (or `inset_left`) set to `TableInset::Px`, a `TableGroup` band's
  toggle and title sat one inset further in than the rows' text: the pixel inset padded the
  band's cell inline, which the band's own `row_kind: band` arm cannot override, and the band's
  lead took the inset as well. The band's cell now leaves the leading inset to its lead. Token
  insets were not affected.

- **Generated wrappers build with the app workspace's debug-info settings** (`build-ios` minor,
  `build-android` patch, `build-macos` patch, `build-linux` patch, `build-windows` patch,
  `build-terminal` patch, `build-sim` patch, `build-ssr` patch). A wrapper is its own cargo
  workspace, so the `[profile.*]` of the app's workspace never applied to it and every crate
  compiled with cargo's default full debug info. With `debug = false` for dependencies, CrewForge's
  iOS wrapper still held a 412 MB `libruntime_layout` (42 MB in the workspace's own target) and a
  7.4 GB `deps/`. The generated manifest now carries `debug`, `split-debuginfo` and `incremental`
  from the app workspace's `dev` and `release` profiles (`build_ios::with_app_profiles`); settings
  that change the program (`opt-level`, `panic`, `lto`, …) are not carried. The first build after
  upgrading recompiles the wrapper's graph once if your workspace sets any of the three.

- **A build no longer leaves a dead incremental session per crate** (`build-ios` minor,
  `build-runtime-server` patch). From a crate's second compile on, rustc keeps the session it
  copied from beside the new one until the crate's next compile, each with its own dependency
  graph and query cache. On CrewForge that was 2.2 GB of the web build's 4.9 GB `incremental/`,
  2.0 GB of its 4.6 GB `incremental-hotpatch/` and 1.8 GB of the dev server's 4.5 GB. The
  post-build prune, `idealyst clean --stale` and every hot-patch replay now remove it
  (`target_gc::prune_superseded_sessions`), under the session's own rustc lock.

- **An `svg` with no size of its own lays out at its document's size on iOS and Android** (`svg`
  patch, `backend-ios-mobile` minor, `backend-android-mobile` minor). Neither native view had a
  layout measure, so an `Svg` without a `width` / `height` in its style collapsed to 0×0 and drew
  nothing; web and Windows sized it from the document. iOS now reports the document's size as the
  view's `intrinsicContentSize`, measured through the new
  `IosBackend::install_intrinsic_content_measure` (re-measured with
  `intrinsic_content_size_changed` when new markup changes the size); Android sizes it through the
  new `AndroidBackend::install_intrinsic_size_measure` (one dp per SVG unit, re-measured with
  `backend_android::intrinsic_size_changed`). A `width` / `height` in the style still wins. The same fix also covers
  SVG masks on iOS, which drew their mask content onto the view and hid the masked content: the
  offscreen a mask (or a filter layer) renders into is now UIKit's current context, which
  `UIBezierPath` draws into. Strokes no longer panic objc2's encoding check in debug builds
  (`CGLineCap` / `CGLineJoin` are 32-bit).

- **`idealyst test --web` starts Chromium on Linux hosts that restrict user namespaces**
  (`idealyst-cli`). On Ubuntu 24.04 (`kernel.apparmor_restrict_unprivileged_userns = 1`) and in
  most containers, Chromium's sandbox aborts at startup ("No usable sandbox!"), so every device
  class failed with "the headless browser never opened DevTools" before a test ran. On Linux the
  runner now passes `--no-sandbox --disable-dev-shm-usage`, from the same source as `idealyst
  dev`'s headless web client. That client now passes them on Linux only, so on macOS and Windows
  it keeps Chromium's sandbox, as the test runner always has.

- **A long page title no longer squeezes the header's buttons** (`idea-ui-layout` patch). A flex
  row shrinks its items together, so on a phone a long title (a trail's last crumb) squeezed the
  primary's glyph button to its content's width (26 of 32 px) beside the ⋮. A `PageHeader`'s verbs
  now sit in one seat that keeps its size, at every width; the title truncates instead.

- **Toasts show above modals and drawers** (`idea-ui` patch). Portals stacked by mount order and
  `ToastHost` mounts first, so a modal's scrim dimmed a toast pushed while it was open (and it
  could not be dismissed) and a drawer hid it. The host's overlay is in the topmost portal layer
  now; it stays click-through outside its cards.

- **A `scroll_y` table's header takes its columns' widths** (`idea-ui` patch). The header lays out
  above the rows' scroller in a grid whose tracks follow the body's measured column widths, but each
  header cell also kept its column's own `width` / `max-width`. When the body stretched fixed columns
  to the table's width (they sum to less than it), a header cell stayed at its spec width inside the
  wider track, so its band, divider and resize handle, and any right- or centre-aligned label, sat
  left of its column. Header cells of a split head now take their width from the tracks alone.

- **A scrolled `virtual_grid` tells Android it can scroll** (`backend-android-mobile` patch).
  `RustVirtualGrid` scrolls itself with `scrollTo` but kept `View`'s default scroll range, so
  `canScrollVertically` and `canScrollHorizontally` answered `false` at every offset and its
  scrollbars had no range. A parent that asks before taking a gesture, such as `SwipeRefreshLayout`,
  took every downward drag of a scrolled grid as a pull.

- **A page header with nothing to fold draws no empty ⋮** (`idea-ui-layout` patch). A phone header
  holding only its primary action, and a wide header with no record menu, still mounted an empty
  `ActionMenu`. It drew nothing but took the row's gap, so the primary stopped a gap short of the
  gutter, off the edge the toolbar and body keep.

- **The first frame on iOS has the real safe-area insets** (`backend-ios-mobile` patch). The tree
  mounts before its view joins a window, where the safe area reads zero, so every `safe_area`
  container and `safe_area_insets()` started without the insets and jumped to them a frame later.
  They now start from the insets of the window the view is about to join.

- **A `text_area` lays its text out where its padding says on iOS** (`backend-ios-mobile`,
  `backend-ios-core` patch). Its `padding_*` now insets the text, as a label's and a text field's
  do, in place of UIKit's own 8 pt top and bottom and 5 pt side insets. A `code_editor`'s caret now
  sits on the text it edits, and a `Textarea` insets its text as the `Field` beside it does. A bare
  `text_area` with no padding now has its text at its edge, as on the other backends.

- **A `code_editor` draws its text in its own font on native** (`codeblock` patch). The editor's
  font, size, line height and colour sat on the drawn layer's wrapper, which CSS passes down on web
  but a native view never does: on iOS the text drew in the system font at 17 pt while the editing
  layer used the editor's font, so the caret ran off the glyphs further along each line. The drawn
  text now carries them itself.

- **A bottom sheet fits above the keyboard** (`idea-ui` patch). The keyboard lifts a `Modal` sheet
  by its height, but the sheet's height cap was measured against the whole screen, so a tall sheet
  rose past the top edge and took its first rows with it. The cap is now the room above the
  keyboard, and the sheet no longer pads for a home indicator the keyboard covers.

- **A phone `Autocomplete`'s search stays above its rows, with a ✕ beside it** (`idea-ui` patch).
  The sheet's search is its pinned head, so it no longer scrolls away with the rows, and the ✕
  closes the sheet without picking.

- **A phone `Autocomplete`'s sheet stays open on iOS** (`idea-ui` patch). The field hands focus to
  the sheet by blurring itself, and iOS reports that blur in the same turn, before the sheet's mode
  was flushed: the field read it as a departure and closed the sheet as it opened, leaving nothing
  to type into.

- **A date picker's calendar sits centred in its phone sheet** (`idea-ui` patch). Its cells are a
  fixed size, so the grid is narrower than the sheet and sat against its start.

- **A pinned `ActionBar` folds under the keyboard on a phone with a home indicator**
  (`idea-ui-layout` patch). The bottom safe-area inset is padding on the bar, which held it open
  against the fold's zero height, so the verbs still rode on the keyboard. The fold now clips a
  view around the bar.

- **A press that closes its own dialog, menu or popover keeps its `spawn_then` reply**
  (`runtime-vocabulary` minor, `idea-ui`). A "Hand in" that closed its confirmation dialog lost
  its reply, because the reply was tied to the pressed control and the control left with the dialog:
  the request landed and the screen's busy flag stayed set. idea-ui's `Modal`, `Menu` and `Popover`
  now call `mark_overlay`. When an `if`, `match` or `presence` removes them, a reply owed to a
  control inside still runs while whatever opened the overlay stays mounted. The removed scopes'
  signals stay allocated until that reply has run, so one that writes the closed overlay's own state
  writes harmlessly. A reply whose opener has also gone, or whose screen a navigator popped, is
  still dropped. `examples/spawn-anchor-repro` shows the cases side by side.

- **`ToolbarSearch` keeps its field under the glyph on a phone** (`idea-ui-layout` patch). idea-ui's
  `Popover` opens as a bottom sheet below `Sm`, whose scrim would cover the list the search narrows.
  `AdaptivePopover` keeps `sheet_serves()` as its one switch.

- **A `presence` releases what it animated out** (`runtime-vocabulary` patch). It detached the
  exiting nodes and dropped their scope but never told the host they were discarded, so every
  `Modal` that closed left its views behind: on iOS a retained view and a layout node per view, on
  web the listeners pinning the detached element.

- **A view with hover or press styling no longer aborts at mount on Linux** (`backend-linux`).
  Looking up its controllers asserted on the list's item type. A press-down pressable (a menu
  button) also stays pressed only until its release; its press-state gesture was never grouped
  with the one that claims the press.

- **An app rooted in several nodes, or in an `if` / `match` / `for`, is laid out on native**
  (`runtime-layout` minor, `backend-macos`, `backend-ios-mobile`, `backend-android-mobile`,
  `backend-linux`, `backend-windows`). The root had no layout box: the window was empty on macOS
  and Linux, and several root nodes sat on top of one another on iOS, Android and Windows. Several
  stack in the window and a lone one fills it. Backends call the new
  `LayoutTree::blockify_root` as they mount.

- **Native tables resolve the same way every time** (`runtime-layout`). A table (a grid of `auto`
  columns) inside another table's cell was laid out in a random order, wrong in about half of all
  runs and different again on the next pass; a table sized by its content kept its first width
  whatever its cells became; and a cell with a width kept its column's after leaving the table.
  A pass in which no table changed no longer resolves them again (2.2 to 0.04 ms for 1600 cells);
  one that changes a table costs up to about 1.9 times what it did.

- **A `wrap-reverse` box whose lines overflow keeps them at its start on native**
  (`runtime-layout`, taffy 0.16). They overflowed the far edge; CSS and web overflow the near one.

- **`location::current` asks Android for a fix** (`location`). It only read the last known one, null
  or old where no other app uses location. It now asks the best provider that is on (the fused one
  from Android 12) for a fix made after the call, with the newest known one after 30 s, and needs no
  Activity.

- **Asking for location works on Android 12+** (`permissions`). Precise location was asked for alone,
  which Android ignores without a dialog, and a user who chose approximate read as not granted.
  `LocationAlways` asks for the foreground grant first, as Android 11+ requires, and is that grant
  alone below Android 10, where it could never be granted. A request made when the Activity is gone
  resolves instead of hanging.

- **`Table(drag_from_row)` without `on_reorder` is a plain table** (`idea-ui`). It panicked, so a
  table whose reordering is off while it is sorted another way, or for a user who can't edit,
  crashed the app.

- **An iOS stack shows the navigator's screen after back-to-back moves** (`ios-navigator-helpers`).
  UIKit drops a move made in the turn of a `reset`, and one made during a slide, so a reset and two
  pushes left the wrong screen on show. The presenter hands UIKit the whole stack, waits for a slide
  in flight, and hands it over again when it was dropped; several moves in one turn land as one
  transition.

- **Swiping back from the left edge works on iOS** (`ios-navigator-helpers`). UIKit refuses the
  gesture while its navigation bar is hidden, which it is in every stack.

- **`svg` builds for iOS** (`svg`). A chained mask recursed through a new closure type each time, and
  the compiler never finished instantiating it. `cargo check` did not show it.

- **A table that changes while it grows no longer aborts** (`backend-ios-mobile`, `backend-macos`,
  `backend-android-mobile`). The layout pass resized the grid, the platform reported a scroll from
  inside it, and the grid mounted cells under the pass's borrow.

- **Android: rows added to a table show without a scroll** (`backend-android-mobile`). The layout
  pass did not run the cell mounts a data change queues, so a row added to a table that fits never
  came, however it was added.

- **A dev session outlives its server** (`idealyst-cli`). On a native-only session the server's exit
  ended the session and the Robot relay with it; it is reported and the session goes on.

- **macOS nested scrollers chain a gesture they cannot scroll** (`backend-macos`). A horizontal
  trackpad pan over a vertical list inside a horizontal `scroll_view` (a Kanban board's column)
  stayed with the list, so the board never moved: AppKit gives a gesture to the innermost
  `NSScrollView` and it kept it. Now, as on the web, a `scroll_view`, `flat_list` or virtual grid
  that cannot scroll the axis a gesture starts along (no scroller on it, or content that fits)
  passes it to the enclosing scroll view, for the whole gesture and its momentum. A mouse wheel
  is vertical and shift+wheel horizontal. `overscroll-behavior: contain` / `none` keep every
  gesture, as in CSS. The scroll views keep responsive scrolling.

- **macOS animations tick at the display's refresh rate** (`backend-apple-core`, `backend-macos`).
  The animation clock behind `raf_loop` and `after_animation_frame` was a 60 Hz NSTimer, so a
  120 Hz ProMotion display got half the frames it can show, unevenly spaced against vsync, and
  tweens juddered. On macOS 14+ the clock is one `CADisplayLink` from the host root view
  (`-[NSView displayLinkWithTarget:selector:]`), which follows the window between screens; it is
  paused when nothing animates, and an NSTimer backstop ticks while the window is not on any
  display. On macOS 11–13 the timer drives the clock at the screen's `maximumFramesPerSecond`.
  Several loops share one tick, and the flush after it runs once per frame.

- **A `flat_list` data change on macOS and iOS keeps the rows that did not change**
  (`backend-macos`, `backend-ios-mobile`, `runtime-shared` minor:
  `primitives::virtualizer_diff`). Every change rebuilt every visible row.
  It is now one keyed batch, as on web and Android: surviving rows keep their view and state, a
  row whose item changed is rebuilt, and a change it can't batch (repeated keys, nothing left,
  more than 128 steps) still reloads.

- **A scrolled macOS `flat_list` keeps its offset** (`backend-macos`) through a layout pass or a
  data change; a `scroll_to` made as it mounts holds. Its rows follow a cross-axis resize, and it
  uses overlay scrollers whatever the "Show scroll bars" setting, as `scroll_view` does.

- **A percent translate animates under `transitions { transform }` on macOS** (`backend-macos`).
  Only px translates did; a panel going from `translateX(100%)` to `translateX(0%)` jumped. Percent
  translates also apply inside portals.

- **A child that stands out of its parent takes clicks on macOS and iOS** (`backend-macos`,
  `backend-ios-mobile`), unless an ancestor clips it, as on web. Directly overflowing children
  only: not one reached through a child that stays inside.

- **A transformed view is hit and measured where it paints on macOS** (`backend-macos`). Hit tests
  undid only the translate of a layer's transform, so a 36pt button turned 180° took clicks 36pt
  off. `absolute_frame`, the robot's rects and a touch's `position` count every ancestor's
  translate, scale and rotation.

- **A transform list's translates add up everywhere** (`backend-ios-mobile`,
  `backend-android-mobile`, `render-wgpu`, `backend-cpu`, `backend-macos`; `runtime-shared` minor:
  `StaticTranslate`). In `[translateX(100%), translateX(-24px)]` the percent replaced the px on iOS
  and Android, and the last entry won on wgpu and CPU. Web, Linux and Windows added them already.

- **Quitting a macOS app no longer aborts** (`host-appkit`, `backend-macos` minor:
  `NewCoreApp::stop_at_quit`, `runtime-world` minor: `leave_worlds_at_thread_end`, `host-winit`).
  The app is unmounted when it is told to terminate. Its cleanups ran from a thread-local's
  destructor, where one reaching another thread-local already destroyed aborted the process.

- **`scrollbar: Hidden` hides the bars on macOS** (`backend-macos`), on a `scroll_view`, a
  `flat_list` and a virtual grid. It was ignored.

- **A Robot screenshot can't abort the app on macOS or iOS** (`backend-macos`,
  `backend-ios-mobile`). Taken under the backend's borrow, it made the toolkit lay out and mount
  list rows, which borrow it again. The capture runs on the next turn.

- **`idealyst run <platform> --robot`** (`idealyst-cli` minor; macOS, Linux, Windows, terminal)
  builds the app with the Robot, without `idealyst dev`'s watcher and server.

- **Removing many styled views on macOS no longer takes time proportional to the views alive**
  (`backend-macos`).

- **`replace` onto another screen of a swap navigator shows it** (`runtime-vocabulary`). The route
  moved and the old screen stayed, so a redirect from an alias screen was a blank page.

- **A layout property given as a token lays out at the installed value** (`runtime-layout`). Native
  read a token's fallback, so an app that installed a 12pt page gutter still got the theme's 32.
  Paint and web already used the installed value.

- **Removing an absolutely positioned box no longer aborts native layout** (`runtime-layout`). A
  containing block left with no children kept the removed box in Taffy's hoisted list and the next
  pass panicked with "invalid SlotMap key used". The removed box's slot is kept until no list names
  it, whatever order the box and its ancestors are removed or moved in.

- **On wgpu, a scroll view's child keeps its `position` and `display`** (`render-wgpu`,
  `runtime-layout` `set_flex_shrink`). Pinning the child's `flex_shrink` reset both.

- **Padding on a `flat_list` insets its rows on macOS and iOS** (`backend-macos`,
  `backend-ios-mobile`). Rows ran edge to edge. They sit inside the padding, lanes divide what is
  left, and the main-axis padding is part of the scroll extent, as on web.

- **A padded multi-lane `flat_list` no longer overflows on web** (`backend-web`). Lane widths
  counted the list's padding, so the last lane ran past the edge by that much.

- **A `flat_list` whose data changes, or that is removed, no longer aborts on macOS**
  (`backend-macos`). Rows were released while the backend was borrowed. The reload and the releases
  run on a later turn. The list is also transparent, as on web, where AppKit's defaults covered
  what its parent painted.

- **A view placed by a translate as it mounts shows there in its first frame on macOS**
  (`backend-macos`). AppKit wrote the identity transform over it while building the layer tree, so
  a drag ghost flashed at the window's top-left.

- **Ctrl-F selects the term already in a `ToolbarSearch`** (`idea-ui-layout`). The find chord went
  to the field and left the caret in the old term, so typing added to it. The term is selected,
  inline, under the glyph or already open; a press on the glyph leaves it be.

- **`select_all()` on a text input no longer aborts the app on macOS** (`backend-macos`). It sent
  `selectAll:` to the `NSTextField`, which does not respond to it. It goes to the field editor; on
  a field that is not being edited it does nothing.

- **An `autofocus` field's `on_focus` runs after its `Ref` is filled on Windows**
  (`backend-windows`). The field took focus inside its own mount, so a handler reaching for the
  handle found none. Focus asked of a field that is still mounting lands once it is inserted, as
  on every other backend.

- **A `virtual_grid` scrolled as it opens lands where it was asked on iOS, macOS and Android**
  (`runtime-shared` minor, `backend-ios-mobile`, `backend-macos`, `backend-android-mobile`). A
  scroll issued in the flush that gave the grid its data (a schedule seeking to today) was clamped
  against a content size the grid had not written yet, so the grid stayed at offset 0. An app
  whose own header and footer follow the offset it asked for then showed other columns than the
  body: CrewForge's schedule read Mon 16 – Fri 20 over the cells for Nov 5–9. The backends now hold
  the request and land it once the content is sized and the grid has a viewport, clamped as the
  web clamps (`GridMetrics::landed_offset`).

- **`SplitView`'s inspector shows on a phone** (`idea-ui-layout`). At phone width the inspector
  docks under the content in a dock sized to its content (up to 45%). Native layout seeds a
  vertical scroller with a 0 flex basis, so the pane's scroller counted as 0 tall, the dock
  collapsed, and the content took the whole screen; the pane's fields sat below it on iOS. The
  pane's scroller now sets `flex_basis: auto`, which is what the web already did.

- **A screen built as several roots no longer lets a closed overlay cover it on iOS**
  (`runtime-vocabulary`). A `Page` with overlays returns a fragment, which a navigator mounted
  under a layout-less anchor: the stack's flow-fill found no node to land on, and iOS laid each
  root out as its own full-screen root, so an overlay drawing an empty `view {}` while closed sat
  over the whole screen and took every touch. A screen with no node of its own is now wrapped in
  one view, which takes the flow-fill and lays its roots out as a column, as the web does.

- **A Soft button shows its hover and press** (`idea-theme`, `idea-ui`). Soft took the filled
  variants' opacity dim (0.92 / 0.85), which does not show on a pale wash. On the seven intents it
  now steps its fill to `intent-<intent>-soft-bg-hover` / `-pressed`: the intent's `soft_bg` with
  the theme's `hover_overlay` / `pressed_overlay` over it, computed as the theme installs, so they
  follow a theme swap. The 14 names are canonical (`CANONICAL_SOFT_STATE_TOKENS`,
  `canonical_color`); `Tone` gains `soft_bg_state`, which a custom tone can implement and which
  defaults to `None` (the dim).

- **Action menus draw an entry in its `Action::tone`** (`idea-ui-layout`). `ActionMenu` and
  `ActionMenuSurface` passed only the label, icon, handler and test id to each row, so
  `Action::new(..).tone(tone::Danger)` drew a destructive verb in the default ink. The row's label
  and icon now take the tone's ink in the anchored menu and in the phone's sheet;
  `SheetActionRow` gains a `tone` prop for it.

- **A field in a popover opened from a modal takes focus on the web** (`backend-web`). The modal's
  portal traps focus with a document `focusin` listener that sent focus back whenever it landed
  outside the modal's portal, and a `Popover` (or menu) opened from inside the modal is a later
  portal, so its field lost focus the moment it took it. Focus that lands in a portal opened after
  the trapping one is now left alone; focus that escapes to the page or a layer below is still
  sent back.

- **Every `TableStyles` axis is a typed key at `idea_ui`'s root** (`idea-ui`). Only `TableVariant`
  and `TableHeadEdge` were re-exported, so an app restyle naming a cell's state (`TablePinned`,
  `TableRowHovered`, `TableSection`, `TableTone`'s neighbours, …) fell back to `raw_compound`
  strings. All of the sheet's axes are exported now.

- **A tab's label takes its tab's weight** (`idea-ui`). The `label` slot set `font_weight: Medium`
  itself, so restyling `tab` / `tab_active` / `tab_dot` to another weight left the text Medium.
  The label now takes its tab slot's weight (by the cascade on the web, copied on native), and a
  weight restyled onto `label` still wins. The default look is unchanged.

- **The layout kit's scrollers are in reach of a drag** (`idea-ui-layout`). `PinnedPane` and
  `SplitView` take `scroller: Option<Ref<ScrollViewHandle>>` and `on_scroll` for the region they
  scroll, and `Page` takes `on_scroll` for its own scroller (`PageFrame::scroll_to` already moved
  it). A list that reorders by drag in a pinned pane can now scroll the pane near its edges and
  report each scroll, the page's included, to its drag context (`DragContext::scrolled_by`). dnd's
  "Scrolling during a drag" docs say which scrollers to report.

- **Exiting `presence` content no longer outlives its owner** (`runtime-vocabulary`). A presence
  playing its exit when its own scope dropped (a dialog closing as `Create` navigated, which
  disposed the screen) kept the exiting content alive until the exit timer, though the state that
  content read had been freed with the screen. The robot's label search then read a label through
  the freed signal and panicked the app (`stale-signal-handle`), aborting the web module. A
  presence that tears down now finishes its exits at once: detaches their nodes and drops them.

- **`idealyst test` tests one build of the tree** (`idealyst-cli`). Its dev session watched the
  sources like any other, so in a shared checkout another session's saves rebuilt and reloaded
  the app mid-run, and every test until the rebuild landed failed at its first call. The session
  now runs with `--no-watch`; saves made during a run wait for the next one.

- **A fragment screen in a swap navigator fills its slot again** (`runtime-vocabulary`). The view
  wrapped around a screen with no node of its own took the flow-fill only from the navigator's
  placement, and a swap navigator passes none, so the wrapper was content-sized and a
  `flex_grow` page in it collapsed to its header: a virtualized body in it was 0 tall and drew no
  rows. The wrapper now carries the flow-fill on every navigator.

- **`tap_native` refuses a control its scroller clips away** (`runtime-vocabulary`). The point
  check looked at the window only, so on iOS a sheet's button below the sheet's fold (in the
  window, clipped to zero height by the sheet's scroll view) "tapped" with `{"mechanism":
  "hit_test"}` while nothing was pressed. Every native action (`tap_native`, `press_native`,
  `hover_native`, `drag_native`) now refuses a point outside the element's visible part with the
  same "outside the window … (scroll the element into view)" error, which `robot-test` already
  answers by scrolling the element into view and retrying.

- **`idealyst test` no longer tells a device row it runs in a browser** (`idealyst-cli`). A
  phone or tablet row serves its screen's control socket, and the runner set
  `IDEALYST_TEST_ENGINE` whenever a control socket existed, so every iOS and Android suite read
  `chromium`. The engine is now set on web rows only, and every row's suite gets its platform as
  `IDEALYST_TEST_PLATFORM`.
- **`idealyst test` waits out a cold native build** (`idealyst-cli`). The 240 s readiness wait
  started before the build, so a cold iOS build longer than four minutes failed with "app not
  ready within 240s". `idealyst dev` now reports each native target's first build
  (`build_started` / `build_finished` for `ios`, `android`, `macos`, `linux`, `windows`), and the
  runner waits for that `build_finished` before it starts the clock. A failed build ends the wait
  with the build's error.
- **A drag no longer sticks when a scroll unmounts its source** (`dnd`). Auto-scrolling a
  virtualized list far enough unmounted the dragged item, and its view took the drag's moves and
  release with it: the ghost stayed up, `dragging()` stayed true, and an auto-scroll driven by an
  edge target's `is_over` never stopped. When a `Draggable`'s scope drops mid-drag, its
  `DragContext` now carries a mouse or pen drag on from the app-wide pointer, so the release
  drops the payload where it lands, and cancels a finger drag, which has no app-wide channel. The
  unmounted source's `on_release` is not called. Each `DragContext` now listens to the app-wide
  pointer for its life, so it knows whether the button is down at that moment.

- **No fades on the wrong row after a virtualized `Table` drop** (`idea-ui`). Cells are
  positional, so after a drop the row that took the held row's index faded its grip out
  (`grip_on_hover`) and, with `row_drag`, faded its cells in from nothing. The grip and cell
  opacity fades are now off with the background fade while a row is held or lands, and for one
  frame after a drop target takes the row; they come back for ordinary hover.
- **The drag ghost no longer flashes at the window's top-left** (`dnd`). Its position was
  re-applied on a microtask that could run before the ghost mounted; it is now written as the
  ghost mounts, before its first paint.
- **Toolbar tab pills taller than idea-ui's are no longer cut off** (`idea-ui-layout`). The pill
  row's clip was a fixed 28 px line, so an app that restyled its controls taller (34 px pills)
  lost every pill's bottom edge. The line is now the tallest pill's measured height.
- **A wide drag ghost no longer widens the page** (`dnd`). `drag_layer` puts the ghost in a box
  pinned to the window's four edges that clips what overhangs and ignores the pointer, so a row
  ghost carried to the edge no longer adds a horizontal scrollbar. The app root needs no
  `overflow` or positioning for it.

- **`dnd::drag_layer` draws over an app shell** (`dnd`). The ghost relied on being the last
  sibling, and content with a `z_index` of its own (an `AppShell`'s page and drawer) painted
  over it: the preview was mounted and invisible. The layer now has `DRAG_LAYER_Z`.
- **A held row stacks over the rows it crosses in a virtualized table** (`backend-web` patch).
  `virtual_grid` sets a frozen cell's `z-index` inline, so the lifted row's frozen cells could
  not rise over another row's and slid under them. The row kept mounted for a drag
  (`keep_row_mounted`) is now raised as a whole, under the frozen bands.

- **Collapsing `AppFrame`'s sidebar to its icon rail no longer pops the labels or moves the icons**
  (`idea-ui-layout` minor, `idea-ui-nav` minor, `idea-ui` minor). `SidebarItem` swapped a list
  row for an icon button when the sidebar collapsed, so the label vanished and the glyph changed
  size and place on the first frame of the slide. It is now one row in both forms: the glyph
  holds its size and place, the label fades over the slide, and the row's tooltip is on only in
  the rail. `AppShell` eases a live sidebar width with the content's offset (it snapped), and
  exports the duration as `SIDEBAR_SLIDE_MS`. `Tooltip` gains `disabled`. A sidebar's content
  should be inset `SIDEBAR_INSET` (8) for the glyphs to stand in the middle of the rail; an
  item with no icon now shows its initial in both forms.
- **`SidebarToggle` is named for what a press does** (`idea-ui-layout`). "Menu" for the drawer,
  "Collapse sidebar" and "Expand sidebar" on a desktop (was "Menu" for all three), the desktop
  forms with a tooltip. `collapse_label` / `expand_label` change the words.
- **A `Dialog`'s head keeps its height when the back arrow appears** (`idea-ui-layout`). The arrow
  was a size larger than the ✕, so the title and rule moved down about 8 px.
- **`ListStates`' Retry has the test id `list-retry`** (`idea-ui-layout`).
- **A virtualized `Table`'s grip and row tint follow a reordered row** (`idea-ui` patch). The
  hovered row is held by index and a drop did not update it, so with `grip_on_hover` the grip
  showed on whichever row took the dragged row's old index until the pointer left.

- **A restyled view no longer flashes unstyled when another view is styled in the same turn**
  (`backend-web` patch). A restyle released the node's old CSS rule while its class swap was still
  queued for the batched flush; a class minted for another node in the same turn recycled that
  rule's slot, deleting the rule under an element that still carried its class. Any style recalc
  before the flush rendered the element with no rules, and its `transition` then ran from there:
  an `AppFrame` collapsing to its icon rail snapped the content to `margin-left: 0` and slid it
  back out. A released class rule's slot is now held until the queued swaps are applied.
- **A virtualized `Table` whose columns fit shows no horizontal scrollbar while its container
  resizes** (`backend-web` patch). Columns that share the scrollport are sized from a measured
  width, so the layout a narrowing produces still has the content at the width before; with
  `overflow-x: auto` that layout carried a bar on every step of an animated resize. `virtual_grid`
  holds the axis at `hidden` while its content fits and gives it back when the content is wider.
- **`idealyst dev` does not serve a page staged under another `--app-env`** (`idealyst-cli`
  patch). A full-stack session's server starts before its first bundle is staged and served the
  previous launch's `index.html`; with the wasm unchanged the app booted on the old environment,
  and `idealyst test --workers` stopped before any test with "the staged index.html holds no
  …IDEALYST_APP_ENV…". A staged page whose environment differs from the launch's is removed at
  start.
- **`LayoutTheme`'s doc example compiles** (`idea-ui-layout`). `install` and `with` are `Tokens`
  methods; the example imports the trait and is now a compiled doctest.

- **`load_url` waits for a slow navigation, and a busy tab is no longer reported missing**
  (`robot-relay` patch). The relay gave every DevTools command 3 s. On a debug build a
  navigation took longer to commit (`load_url: Page.navigate: … Resource temporarily
  unavailable`), and the check of the tab's pairing nonce — which runs on the page's main thread —
  timed out while the app was busy and read as "the driven tab is not in a browser this dev
  session launched (1 tab(s) searched)", test after test, while the app kept answering. Commands
  on the tab now wait as long as the request (`load_url`: 60 s by default; an explicit `cdp`
  screenshot likewise, `auto` still falls back after 3 s), and a failed search names what each
  tab answered.

- **A page loaded again under `idealyst test` no longer re-downloads and recompiles a large debug
  wasm before it can join the robot relay** (`idealyst-cli` patch). A debug build's wasm is hundreds of MB (CrewForge's: 225 MB), more than
  Chromium's default cache keeps, so the runner's browser fetched and compiled it again on every
  page load — after first waiting, up to Chromium's 20 s cache lock, for the previous load's
  write of the same entry — and the app mounts, and its page dials the relay, only after that.
  Every Chromium the CLI launches (`idealyst test`, the dev session's headless client) now gets
  `--disk-cache-size` at its maximum, and the runner's Firefox profile the matching cache prefs, so
  a load after the first is served from the cache.

- **Web robot builds no longer keep every screen they leave** (`backend-web` patch, `web-glue`
  minor). With the `robot` feature (every `idealyst dev --web` build unless `--no-robot`, and
  `idealyst build --web --robot`), each primitive's root element went into a strong JS `Set`
  the backend keeps for native introspection, and nothing removed it. One member pins its
  element and, through parent links, the whole detached screen: CrewForge still measured ~3,000
  DOM nodes per round trip between two virtualized-Table screens on backend-web 10.3.3 after a
  forced GC. The set is a `WeakSet` now. Builds without `robot` were not affected. `web-glue`
  adds `js::WeakSet`. backend-web's browser tests now start Chrome with
  `--js-flags=--expose-gc` (`webdriver.json`) for the regression test's `window.gc`.

- **Web: a discarded subtree's elements are freed** (`backend-web` patch, `web-glue` minor). Leaving
  a screen, swapping an `if`/`match` branch, removing a list row or scrolling a virtual grid's cells
  away kept every element of the old subtree for the life of the page: CrewForge measured +3,560
  DOM nodes and +5,640 listeners per visit to a virtualized `Table` screen, ~370 nodes per form
  screen, and a robot suite stalling near 100k nodes. A listener an element owns for its lifetime
  (press, touch, hover, focus, scroll, wheel, link, image load) usually holds a handle to that
  element, and a handle is a slot in the JS handle table, which is a GC root: element, listener
  and closure kept each other alive, and the detached subtree with them. `Host::release_subtree`
  was a no-op on web; it now drops those closures (after detaching the listeners) for the whole
  subtree, and the tracked listeners of unstyled inputs, toggles and sliders, which no style
  teardown removed. `web-glue` adds `Closure::into_owned_by`, `release_owned` and `Released`;
  `Listener::into_target_owned` records its owner. No app change is needed. A screen a navigator
  keeps mounted (`LazyPersistent`) is not released, as before.

- **Closing a modal on Android no longer focuses a field of the page** (`backend-android-mobile`
  patch). When the focused view went away (a modal closed with its field focused), Android
  re-requested focus from the window root and landed on the first visible text field: its
  `on_focus` ran and the keyboard could come up, where iOS and web leave focus nowhere. The host
  root is now the window's resting focus.

- **Robot taps and Tab focus behave in Firefox** (`backend-web` patch). Two web robot paths
  broke in a browser whose page has no window focus, or that scrolls on `focus()`:
  - A native tap gives the pressed element focus as a click does. That focus now passes
    `preventScroll`, since a click's focus never scrolls. A plain `focus()` let Firefox scroll a
    button resting against the scroll view's edge, so the release landed beside it and the press
    never ran.
  - A view's `on_focus` heard nothing when the robot Tabbed into it in a page without window
    focus (headless Firefox's, always). The robot delivers the `focusin` the browser withholds,
    and the listener asked `:focus-visible`, which matches nothing in an unfocused document. The
    robot's own delivery now says the focus is visible, as it would be for a Tab or a text field.

- **A label whose font changes is re-measured on native** (`runtime-layout` patch). A font
  weight, size, family, style, line height, letter spacing, transform or line limit changes a
  label's measured size without changing its layout box, so the cached measurement stood: a
  label restyled from regular to semibold kept its regular width, and on iOS and Android its
  last word wrapped onto a clipped second line ("Cost" for "Cost items" in an active sidebar
  row). `LayoutTree::set_style` now re-measures a measured node when those inputs move, for
  every backend; a paint-only restyle (a hover tint) still leaves layout alone.

- **idea-ui labels carry their own ink and type on native** (`idea-ui` minor). The Select and
  date-picker trigger, a `ListItem`, a `Collapsible` text title and a linked `Breadcrumbs` crumb
  drew their text as a bare `text` relying on the container's color and font size, which native
  text does not inherit: iOS drew it in the system's black at 17pt (unreadable on a dark theme).
  Each label now wears a slot of its own from the theme — `Select`'s `label` (sized with the
  trigger, used by the date pickers too), `ListItem`'s `label`, `Collapsible`'s `title`,
  `Breadcrumbs`' `crumb_label` (brightened on the crumb's hover and focus). On the web, a
  `trigger` / `root` / `header` / `crumb` override that set `color` or `font_size` for the text
  must move to the new slot.

- **A tap on a button inside a tappable row no longer also taps the row on iOS**
  (`backend-ios-mobile` patch). A release-mode pressable's tap recognizer does not cancel touches
  in its view, so the raw touch went on up the responder chain to an ancestor's `on_touch` — a
  table row's tap — and a row's menu button opened the menu and navigated. The pressable now
  consumes its raw touches, as the press-down pressable already did.

- **An unshrinkable item in a flex row keeps its own width on native** (`runtime-layout` patch).
  The default `max-width: 100%` clamp also capped a `flex_shrink: 0` item in a row, where width is
  the main axis and CSS lets the item overflow. A pill wrapped onto a narrow row's second line came
  out squeezed to the row's width with its label wrapped, so a row that measures its items to
  decide what fits read widths that depended on its own limit and flipped forever. A
  `flex_shrink: 0` item whose parent is a flex row is now exempt from the clamp; in a column, or
  shrinkable, it is still clamped.

- **A `fill` column in `Table(scroll_x = true)` takes the space left on native** (`table` patch).
  As horizontal-scroll content the table was laid out at its max-content width, which sized the
  `fill` column to its whole one-line content: a long name pushed the table past a 945px
  scroller (1240px) instead of truncating, and a frozen fill column on a phone kept its content
  width instead of its `min_width`. With a fill column the scroll content is now the scroller's
  width, floored at its min-content width, as on the web: the table overflows only once the other
  columns plus the fill column's `min_width` no longer fit. idea-ui's native layout tests now
  register scrollers' axes as the backends do; they passed before only because they did not.

- **`idealyst dev --local` on iOS and Android takes rebuild requests** (`idealyst-cli` patch). The
  one-shot build had no watcher behind it, so the panel's `r`, the control endpoint and the MCP's
  `rebuild_dev` reached nothing and a change meant stopping the session. A request now rebuilds,
  reinstalls and relaunches the app, reported as a build of `ios` / `android`; one arriving
  mid-run gets a run of its own after it. Saves still do not relaunch on their own.

- **Two sessions of one app on one platform each get a robot selector** (`mcp-server` minor).
  `list_apps` gave both the same `name:platform`, and every robot tool refused it as ambiguous.
  A selector takes an `@pid` suffix (`todo:ios@4812`, or `todo@4812`), and `list_apps` shows it
  when two sessions share a name and platform.

- **The robot finds a screen's page scroller** (`runtime-vocabulary`). A navigator's screens
  registered under the navigator element (the first screen) or as detached roots (screens shown
  after a navigation), never under the scroller the layout wraps around the outlet, so
  `scroll_into_view` on a row below the fold of a page moved nothing. Screens now register where the
  layout put the outlet.
- **The robot measures a portal's content where it is drawn** (`runtime-vocabulary`). A menu flyout,
  sheet or popover registers under the element that opened it, and the robot clipped it to that
  element's scrolling or `overflow: hidden` ancestors: a submenu that flipped to open left of its
  menu read as zero-wide on the menu's edge, and `click` refused it. The visibility walk and
  `scroll_into_view` now stop at a portal's content. The tree is unchanged: the content is still
  the opener's descendant.

- **`VirtualRows::on_end_reached` fires when the first page fits** (`idea-ui`). The end check ran
  only on scroll, so a first page shorter than the viewport never asked for the next one. It now
  also runs once the table is laid out and whenever the row count changes; a fetch that adds no
  rows stays quiet.
- **A virtual table's select-all box lines up with the row boxes** (`idea-ui`). It sat 3.5 px to
  their left, outside the column-aligned wrapper the row boxes use.
- **Autocomplete multi-select rows put the checkbox beside the label** (`idea-ui`). The row was a
  column; the `option` slot's new `multi` axis lays it out as a centred row.
- **A leaving menu's or popover's backdrop lets clicks through** (`idea-ui`). For the exit
  animation the invisible full-screen catcher stayed hit-testable, so a click on the trigger right
  after Escape landed on it.
- **`stack-navigator` no longer pulls in `backend-linux` or `backend-macos`** (`stack-navigator`).
  Neither was used, and `backend-linux` made every host build of a UI crate compile GTK 4, which
  fails on Ubuntu 24.04's pango.
- **`idealyst lint`: another crate's `prelude` is not the framework's** (`lint`). With
  `use diesel::prelude::*;` in a file, `prefer-ui-macro` read every bare `text(…)` as the
  framework's. And `snapshot-loop` now catches `.get()` inside a call in a `for` header
  (`for x in filter(&q.get()).iter()`), which renders once and never updates; iterate a `memo`.

- **A provisioned kiosk app starts on its own** (`device-admin` minor, `build-ios`, `run-android`,
  `idealyst-cli`). After QR provisioning a device-owner app never ran: setup ended on the maker's
  launcher, so the app could not enrol, lock down or hide the maker's setup apps until someone
  opened it. At the last provisioning step the SDK now makes a `home_launcher = true` app the
  persistent home app, so setup ends in it and `ProvisioningComplete` arrives on that first start,
  and hides the packages named by the new `[package.metadata.idealyst.app.android]
  provisioning_hide` list and the QR code's `idealyst.hide_packages` admin extra (missing packages
  skipped). Neither step can fail provisioning. Regression run:
  `crates/sdk/client/device-admin/regression/provisioning-home/run.sh` on a throwaway emulator.

- **An Android build no longer links SDK resources from an earlier build** (`run-android`). When
  the dependency graph stopped contributing resources (an SDK removed), the compiled
  `sdk-res.flata` from the previous build stayed on disk and was linked again. A flat whose input
  is gone is now deleted before linking.

- **A layout transition animates on iOS** (`backend-ios-mobile` patch). A `transitions { left: … }`
  (or `top`, `right`, `bottom`, `width`, `height`, a margin or a padding) moved the box on the web
  through CSS and snapped on iOS: the frame pass wrote every Taffy frame at once, so a drawer
  sliding on `left` teleported in and out while its scrim, on an `opacity` transition, faded. A view
  whose style declares a layout transition now takes its frame changes inside a UIView animation of
  that duration and curve (the longest declared, so the box arrives as one). The first frame still
  snaps, as a CSS transition fires only on a change, and the keyboard's own frame block is left
  alone.

- **A fill column keeps filling a virtualized `Table` once it has a width** (`idea-ui` patch).
  With a live width — a resize saved in `column_widths`, or a `width` — a `TableColumn::fill`
  column became a fixed column in a virtualized table, so with the other columns sized too the
  row stopped short and the rest of the table stayed empty. Its width is now its floor, as on a
  plain table: it keeps taking the spare room and stays resizable.

- **A tab's label is the tab's size and weight on native** (`idea-ui` patch). `Tabs` kept
  `font_size` and `font_weight` on the tab's pressable and drew the label as a bare text node,
  which the web's cascade styled and native text, inheriting nothing, drew at the platform
  default: 17pt regular on iOS beside a 14px Medium web tab. The label is now its own `label`
  slot carrying the tab's type; its per-state colour is stamped as before. Restyle it through
  `TabsSlotStyles::label`.

- **A negative side margin reaches past the parent on native** (`runtime-layout` patch). The
  layout crate caps every normal-flow node at `max-width: 100%` of its parent's content box so
  text wraps as on the web. A stretched child with `margin_left` / `margin_right` negative — a
  list bleeding to the screen's edges through the page gutter — is meant to be wider than that
  box, so the cap held it at the content width and shifted it to the start edge, leaving a band
  the size of both gutters on the end side (a phone table whose rows stopped 32pt short of the
  right edge, on iOS, Android, macOS and the other Taffy backends; the web was right). A
  negative side margin now lifts the cap, as an explicit `width` or `position: absolute` does.

- **An Android `virtual_grid` cell whose content changed is rebuilt** (`backend-android-mobile`
  patch). The Android grid diffed cells by position only, so after a data change that rewrote a
  cell (a sorted table: same row and column, another record) the old content stayed on screen
  until the cell scrolled out and back. It now compares each cell's key, as web, iOS and macOS do.

- **`Table(styles = …)` styles every cell of the table** (`idea-ui` patch). The table's
  `head_cell` / `body_cell` overrides reached only the scrollbar corner; the cells the table
  adds (the select-all box, each row's selection box, the reorder grip) were built with default
  styles, so a per-table "no rule under the header" left a short line under the checkbox. Both
  overrides are now the default for every head / body cell, added ones included, with a cell's
  own `styles` layered over them — no need to repeat the override on each `TableCell`.

- **`Progress` renders inside a centering parent** (`idea-ui` patch). Its track sat in a bare
  wrapper view with no width, so in `Center`, an `align = Center` stack, or any shrink-to-content
  parent the wrapper — and the bar — collapsed to zero width. The track is now the root.

- **`idealyst docs` imports name public paths** (`idealyst-cli` via docs-app). Imports were read
  from the crate root's `pub use` items only, so an item re-exported in two hops (`TableGroup`,
  `TablePager`, `TableCards`) was imported from a private module and didn't compile. Imports now
  resolve each item's shortest public path through the module tree.

- **The catalog builds when the project's lock conflicts with the catalog's dependencies**
  (`idealyst-cli` patch). The catalog wrapper starts from the project's `Cargo.lock`, which was
  resolved with `catalog` off; the wrapper turns `catalog` on, and those edges can need newer
  versions than the project pinned (idea-ui 20.1.0's needs mcp-catalog ^1.39 where icons-lucide
  had pinned 1.38). Cargo won't move a pin both ends have locked, so every catalog build failed
  and every catalog tool came back empty (CrewForge). After a failed build the CLI now checks the
  resolve, unlocks just the package cargo names (`cargo update -p`, every other pin kept), and
  retries; if that doesn't settle it, it resolves fresh. The wrapper's lock is also re-seeded when
  the project's lock content changes, not when its file looks newer: in a devcontainer the two are
  written under different clocks.

- **idea-ui's `docs` feature, `DocControls` and `RefBuiltins` are gone; `idealyst docs` previews
  replace them** (`idea-ui`, `idea-ui-nav`, `idea-theme` major; `idea-ui-docs-derive` removed).
  The `DocControls` derive had no caller left. Drop `features = ["docs"]` from an `idea-ui` or
  `idea-ui-nav` dependency. An app type that implemented `RefBuiltins` for a picker implements
  `runtime_core::previews::PropControl` inside `#[prop_control]` instead (see the "Generated docs
  and live component previews" guide).
  - **`#[prop(...)]` on a `#[props]` struct field is parsed like the inline-props form**
    (`runtime-macros` minor). Arguments combine (`#[prop(static, example = 3)]`); before, anything
    but a lone `static` / `reactive` was silently ignored, so `#[prop(static, …)]` lost its
    `static`. `default = …` on a struct field is now a compile error: a struct's defaults are its
    `Default` impl.
  - **A growing `Surface` can shrink below its content in a column** (`idea-ui`). `grow` zeroed
    only `min-width`, so in a column (`AppShell`'s sidebar panel) the surface kept its content
    height and a scroll view inside it never scrolled; it now zeroes `min-height` too, as its docs
    said.

- **`idealyst docs` shows every component live, with a control per prop** (`runtime-core`,
  `runtime-vocabulary`, `runtime-macros`, `mcp-catalog` minor; `idea-ui`, `idea-theme`; `docs-app`,
  `idealyst-cli`). Each component page stacks a Playground (the component on a canvas at full or
  phone width, a props panel, Reset, and a Usage snippet: the `ui!` call the controls make, ready
  to copy), its Props and its Recipes, with "View source" showing the component as written. A
  prop gets a control from its type — text, switches, numbers, axis-enum and tone pickers, images,
  icons, optional values, attachable callbacks, element slots — and `#[prop(example = …)]` sets
  what a preview starts at. A type of your own implements `runtime_core::previews::PropControl`
  inside `#[prop_control]`. All of it is behind the new `runtime-core/previews` feature, which
  only the docs build turns on: dev and release builds compile no preview and no `PropControl`
  impl. Each component exports its preview under a symbol the catalog records (a `PreviewEntry`
  of its own, read with `ResolvedCatalog::component_preview` / `recipe_preview`, and written as the
  entry's `"preview"` key in the catalog document), which is how the docs site reaches components
  in private modules and past the web build's dead-code pass; a project's own zero-argument
  recipes now render live too. See the "Generated docs and live component previews" guide.

- **A `Modal` reads `presentation`, `dismissable` and `width` when it opens** (`idea-ui` patch).
  It read them once, when the component was built, so a presentation chosen by breakpoint
  (`rx!(if sheet_serves() { Sheet } else { Top })`) kept whatever the viewport said at build. On
  a cold Android boot the viewport is 0 until the first layout pass, so a tablet screen built its
  closed Modal at `Xs` and the modal opened as a `Sheet` for good: a 560dp card pinned to the
  bottom-left, whose full-width touch layer swallowed taps on the scrim in the middle of the
  screen (CrewForge kiosk). A change while the modal is open still waits for it to close. With a
  reactive `presentation` the portal is held mounted for the longest exit (a sheet's 240ms), so a
  card closing that way unmounts 90ms after its fade ends.

- **A `Sheet` modal on a wide screen is centered, and the scrim beside it dismisses**
  (`idea-ui` patch). A sheet takes the viewport's width up to the `surface` slot's `max_width`
  (560), but it sat flush left once the viewport was wider than that, and the card's
  touch-consuming layer spanned the whole width, so taps on the scrim either side of it did
  nothing. The surface itself is now the pressable that swallows taps on the card; the wrappers
  around it take no hits (`pointer_events: None`) and center it. On a phone the sheet still runs
  edge to edge, and centered and top-anchored cards lay out as before.

- **`idealyst mcp` no longer grows by a catalog copy on every query** (`mcp-catalog` patch).
  `ResolvedCatalog::build_from_json` leaked every entry it parsed, and the MCP server rebuilds
  the catalog on each catalog query to a running app and on every batch of source saves: one
  serving CrewForge held ~2.9 GB of catalog copies after a day, pushing its container into swap
  and the OOM killer. Entries are now memoized by their JSON text, so a rebuild allocates only
  the entries that changed. 300 rebuilds of the framework's own catalog grew the process by
  175 MB before and 0.5 MB after.
- **A killed `idealyst dev` no longer leaves its server holding the app's port** (`server`,
  `idealyst-cli` minor). A dev process SIGKILLed by a container's OOM killer left the project
  server running under init, so the next session could not bind the port and the browser talked
  to a stale server. A server on `server::router()` now exits when the dev process is gone: dev
  sets `IDEALYST_DEV_PARENT=stdin` and gives it a stdin pipe it never writes to, so the pipe
  closes when dev dies (`server::dev_parent`). Every server dev starts is also recorded in
  `target/idealyst/<package>/server.pid`, and the next session stops one still running (matched
  by pid and start time) before it binds the port.
- **`text(selectable = true)` selects on iOS** (`backend-ios-mobile`, `backend-ios-core`). It
  rendered an ordinary `UILabel`, which has no selection. A selectable text is now a read-only
  `UITextView` (`IdealystSelectableText`) with UIKit's own selection (long-press, handles, the edit
  menu), set up to render as the label does: the label's default font and colour, no insets or
  line-fragment padding, TextKit 1, and its text centred vertically in its frame as a label's is.
  It measures to the same size as the label for every style checked, and its glyphs land within a
  pixel of the label's (the two text engines' line heights differ by a fraction of a point).
  Padding, `max_lines`, alignment, styled runs, text transforms, text updates and the animated
  text colour reach it as they reach a label. A selectable text takes its own touches, so inside
  a pressable a press on it selects rather than presses.
- **`text(selectable = true)` lets the reader select and copy text** (`runtime-vocabulary`,
  `runtime-macros-expand`, `backend-android-mobile`, `backend-web`, `backend-ssr`, `wire`,
  `dev-server`, `dev-client` minor). No text could be selected on Android. The new prop asks for
  the platform's own selection:
  - Android builds a selectable text as a `TextView` with `setTextIsSelectable(true)` (long-press,
    handles, the copy menu), rendered as a label is. Other text stays on the fast self-drawing
    label, so only selectable text costs a `TextView`.
  - Web and SSR add `user-select: text`, which also overrides a `user-select: none` ancestor (web
    text is selectable by default otherwise).
  - macOS doesn't select yet: its labels stay unselectable, and they decline hit-testing, so
    `user_select: Text` can't select there either. (iOS selects as of the entry above.)
  - The prop is read when the text mounts, because Android has to choose the widget then. A
    backend opts in through the new `TextOps::create_selectable_text` /
    `create_selectable_styled_text`, which default to the ordinary creates. The runtime-server
    wire's `CreateText` carries the flag (`selectable`, defaulting to `false` for older
    recordings).
- **An Android `text` is a lightweight label that draws its own text** (`backend-android-mobile`).
  A `text` was a `TextView`, Android's whole text widget (editing, selection, autofill, autosize),
  whose constructor resolves the theme's text style for every label: 45–100 µs a label on an
  emulator, most of the cost of mounting a list. It is now `RustLabel`, a `View` that lays out
  and draws its paragraph itself (`BoringLayout` / `StaticLayout`) and caches the layout per
  width, so creating one costs about a tenth as much and the layout engine's measure probes are
  direct calls.
  - It renders as the `TextView` did: theme defaults are copied from a real `TextView` (one per
    theme and font scale), and measuring, line limits, ellipsis, alignment, spans, shadows and
    padding follow `TextView`'s rules. `tests/label-parity/run.sh` checks 22 cases on a device,
    content-sized and at a fixed width, for identical size and pixels.
  - Accessibility reads it as before: its text, the class name `android.widget.TextView`, and a
    text-changed event on every update (a `live_region` label is still announced).
  - On a 24-row roster mount (emulator medians), the build went from 21 ms to 8–10 ms, label
    creation from about 9 ms to 1 ms, and measuring labels in the layout pass from 2.9 to 1.9 ms.
  - Code that called `TextView` methods on a `text` node by JNI should use `RustLabel`: it keeps
    `TextView`'s names for `setText`, `getText`, `setTextColor`, `getCurrentTextColor`,
    `setTextSize`, `getTextSize`, `setTypeface`, `getTypeface`, `setGravity`, `getGravity`,
    `setMaxLines`, `setEllipsize`, `setShadowLayer`, `getPaint` and `getLayout`.
- **Styling and inserting views on Android is about twice as fast again** (`backend-android-mobile`).
  The style and insert paths called each View setter by name, which looks the method up on every
  call (1.5–7 µs on an emulator, against 0.1–0.2 µs through a cached method id). They now go through
  a per-call-site cached id (`jcall!`). A new view or label no longer has its zero padding written
  back to it. On a 24-row roster mount (emulator medians), style application went from 13.4 to
  5.8 ms, inserts from 4.8 to 2.0 ms, and the whole build from 29.5 to 21.2 ms. Behaviour is
  unchanged: a call on a receiver that lacks the method fails as a by-name call would.
- **Mounting views on Android costs about a third of what it did** (`backend-android-mobile`).
  Building a 24-row roster (about 160 views) took a median 87 ms on the main thread before its
  layout pass, now 30 ms, on an emulator. Most of it was JNI calls looked up by name:
  - A `view` or `text` is built and configured in one call (`RustViewFactory`), not about ten.
  - A view or label with no accessibility props skips the seven accessibility setters on
    create, which only restated a new view's defaults. Updates still write every value.
  - Style application reads the cached display density, looks its classes up once, writes the
    three scroll-surface setters in one call (`RustViewStyle`), and stops clearing a text
    shadow the label never had.
  - An insert no longer walks the inserted subtree's Java views when no sticky view is pending.

  Behaviour is unchanged. With `debug-stats`, the new `scheduled_task` and `host_*` phases
  break the build down by `Host` call.
- **Mounting a list of labels on Android no longer stalls the layout pass**
  (`backend-android-mobile`). Taffy asks a text leaf for its size about eight times while it
  resolves a flex layout, and each question was a fresh `TextView.measure` costing about eight JNI
  calls. A 24-row roster spent 55–120 ms in the layout pass after it mounted, almost all of it
  measuring text. Within a layout pass a repeated `MeasureSpec` is now answered from the pass's
  first measurement, and a measurement is one call into the JVM (`RustViewMeasure.probe`). The
  same mount's layout pass takes 1–4 ms. External views measured through `View.measure` share the
  path.
- **Content in a navigator screen slides with the Android keyboard** (`backend-android-mobile`). A
  `keyboard_avoiding_view` (`Padding`, animated) slides the views the keyboard moves, found by
  walking up the layout tree to the avoider. A stack screen is its own layout root, laid out against
  its outlet, so that walk stopped at the screen: everything inside one held still while the
  keyboard animated, then jumped to its final place in one frame. The walk now steps from a screen
  to the view hosting it.
- **`MediaStream::screenshot()` gets a frame on iPhone Safari** (`media-stream`). The detached
  `<video>` it reads from lacked `playsinline` and `muted`, without which iOS Safari may never
  decode a frame for it.
- **A float literal in an `f32` prop no longer trips `float_literal_f32_fallback`**
  (`runtime-macros-expand`). `ui! { Comp(inset = 16.0) }` coerced the literal with `.into()`,
  leaving its type to inference; rustc 1.97 warns about the `f32` fallback that settles it, and the
  lint is slated to become a hard error. `ui!`, `jsx!`, inline `#[prop(default = …)]` and
  `#[component(default(…))]` now give an unsuffixed float literal the suffix the field takes
  (`f64` when it accepts one, else `f32`), so no value changes.
- **`#[server]` accepts `mut` and pattern arguments** (`server-macros`). `fn f(mut input: String)`
  failed with "expected expression, found keyword `mut`", because the client stub reused each
  parameter pattern as an expression. The stub now binds plain names; the server fn keeps the
  author's pattern. Same for `#[channel]`, `#[subscription]` and `#[sse]`.
- **A resumed `idealyst dev --no-watch` applies edits made while no session ran** (`dev-reload`).
  They were held in the queue for saves made during the session, so the page ran the old code
  until a rebuild request while the server half, always built from scratch, ran the new code.

- **Escape closes only the topmost overlay on web** (`backend-web`). Every dismissable portal had
  its own window `keydown` listener, so with an `overlay(…, on_dismiss)` open above a dismissable
  `Modal` one Escape ran both handlers and closed the Modal too. One listener now calls the
  most recently mounted portal's `on_dismiss`, as macOS, iOS and Android's system Back do.

- **Android frees the views a rebuild throws away** (`backend-android-mobile`). The backend never
  implemented `Host::release_subtree`, so every view it created kept its registration (a JNI global
  reference and a layout node) after a reactive branch, keyed row, popped screen or closed modal
  removed it. The JVM could never collect those views, and every layout pass wrote a frame to each
  one: a kiosk rebuilding one list a minute held 16,000 views after 2.6 days, with p95 frames of
  93 ms. Discarded subtrees and a released portal's content are now freed at the next layout pass.
- **Android no longer keeps every scheduled callback alive** (`backend-android-mobile`). A
  microtask (one per signal flush), each raf-loop tick and each layout-pass retry held its
  `RustScheduledRunnable` through a JNI global reference that was never released. Posts nothing can
  cancel now hold no reference; the looper's queue owns the runnable until it runs.
- **`shadow` draws on Android** (`backend-android-mobile`). It was ignored, so menus, selects,
  popovers and raised surfaces drew flat. It is now an elevation shadow following the view's
  outline, its alpha corrected for the theme's shadow multiplier so it matches the opacity web and
  iOS show. Android lights shadows from above, so `x` has no effect and the shadow always falls
  downward. A stacking `z_index` still casts none.

- **A modal's card slides in whole on Android** (`backend-android-mobile`, `idea-ui`). Android
  clips a view to its bounds by default, and the wrappers around the card are exactly its size, so
  the card's bottom edge held still while its contents slid up inside it. Android now honours an
  explicit `overflow` as `clipChildren` (`Visible` turns it off, `Hidden` on; unstated leaves the
  default), and `Modal` states `overflow: visible` on its placement container and keyboard avoider.
  The clip is one level off from CSS: a parent's flag clips each child to that child's own bounds,
  so every wrapper above a moving view has to state it.
- **A scrim covers the whole screen on Android, system bars included** (`backend-android-mobile`).
  Portal overlays were children of the host root, which sits between the status and navigation
  bars, so a modal's scrim left both undimmed (and a one-pixel column at the right edge, from dp
  rounding at a fractional density). Overlays now live on the decor view, fill the window, and are
  padded by the root's offset, so their content keeps viewport coordinates as before. An
  absolutely-positioned child covering a `FullScreen` portal — a scrim — takes the window's frame,
  as it already does on iOS and web.
- **Android camera frames convert in vectorized blocks, straight into the stream's frame buffer**
  (`camera`, `media-stream` minor). `android_yuv` runs one block loop LLVM vectorizes, with the
  same arithmetic, rotations and output as the scalar loop it replaces, writing through the new
  `FrameWriter::write_rgba8_with`: a 1080p frame on a Mac takes 1-2 ms against 4-7 ms. The loop is
  fast only when optimized, and only CPU frames (a photo, a QR scan) pay for it, not a native
  preview. A dev build at `opt-level` 0 takes about 96-126 ms a frame;
  `profile.dev.package.camera` with `opt-level = 3` brings it to 4-6 ms. A release sized with
  `opt-level = "s"` or `"z"` should set `profile.release.package.camera` to `3`: the loop does not
  vectorize there and takes 10-12 ms at `"z"`.
- **A mounted screen can hear its own query change** (`runtime-vocabulary`): `ScreenNav` carries
  the query, read with `inject::<ScreenNav>()` and `active_query()`. `SwapNav` and `StackNav` are
  not provided yet when the first screen builds, so that screen could not follow a query-only
  navigation, which does not rebuild it.
- **Android: a radius arriving after a background keeps the background**
  (`backend-android-mobile`). The new drawable replaced the painted colour and was left empty, so
  the view went transparent.
- **Android: the keyboard avoider lets go of the views it moves** (`backend-android-mobile`). What
  author code does about `keyboard_inset()` is now in the layout it measures, and a view it
  predicted wrongly or dropped no longer stays translated.
- **A press on a text field or slider stays out of an ancestor `on_touch`** (`backend-web`), so a
  field in a clickable table row no longer fires `on_row_click`. The field keeps its context menu.
- **The save after a failed build always builds** (`dev-reload`). It could answer "no UI or code
  change", or take a hot patch, with the failed save's other files never built.
- **Android camera frames convert in Rust** (`camera`). The Kotlin per-pixel loop pinned the camera
  thread: 2.9 FPS at 960x1280 on an emulator in a release build is now 10-13. An unoptimized dev
  build is a little slower than before, about 2.5 FPS against 3.1.

- **A device owner can grant a runtime permission without a prompt** (`device-admin`):
  `set_permission_grant_state`, with `permission::CAMERA` and `RECORD_AUDIO`. Android's prompt
  is another app that lock task will not open, so a kiosk asking for one was refused unseen.
- **A tap outside a text input closes the keyboard on Android** (`backend-android-mobile`).
  The focused input kept focus and the keyboard stayed up, where iOS and macOS dismiss on an
  outside tap and the web blurs. A tap now blurs it and still presses what it landed on; a
  scroll, a tap on another input and a tap inside a `preserves_focus` region keep it, and
  `preserves_focus` now means something on Android.
- **An open Menu or Popover no longer flickers on macOS when the window lays out**
  (`backend-macos`). Each layout pass wrote the panel's unplaced fallback frame, and
  its tracker moved it back a tick later, so the frame between was committed. A pass
  now keeps a placed panel's origin and re-places it in the same pass when it resizes.
- **A view inserted by a timer or async update is laid out before macOS first shows
  it** (`backend-macos`). The only layout pass for such an update was a main-queue
  block, which could run after Core Animation's commit, so a rebuilt row could blink
  at zero size. The pass now also runs from a run-loop observer ahead of that commit,
  as on iOS.
- **A `--no-watch` rebuild request applies a save the watcher has not reported
  yet** (`dev-reload`, `dev-server`, `dev-events`: `disk_stamps`). A request sent
  right after a save forced a rebuild, and the next one answered "no change that
  reaches the program" from the earlier save with the new edit still queued. A
  request now also takes what moved on disk, on the web, server and runtime-server
  watchers, so a save with no gap before its request patches like any other.
- **Server patches reach more of a real app** (`build-runtime-server`, `dev-reload`,
  `idealyst-cli`; `--experimental-build` or `--experimental-server-patch`). Under
  `--no-watch`, a rebuild request that releases queued saves can patch the running
  server. Objects with more than 65,280 sections parse, and a static the linker
  stripped from the binary no longer refuses a patch, so large crates such as
  `api-server` patch. A generic instantiation named only by stripped code no longer
  refuses one, and one live code needs comes from the upstream rlib when that runs
  the same code. A session check that relinks the server no longer misleads the
  unchanged-function check for short functions.
- **A server patch's replay continues the build's incremental session, and is killed
  past `IDEALYST_SERVER_PATCH_BUDGET_SECS`** (default 60, `0` for no limit), after
  which the save rebuilds (`build-runtime-server`, `idealyst-cli`).
- **Android primitives** (`backend-android-mobile`). `activity_indicator` is visible
  and follows `size` and `color`. `on_end_reached` fires on `scroll_view` and
  `flat_list`. `flat_list` rows sit in their slot and honour `fixed_size`, so a
  list follows its data instead of stopping after the first row, and a torn-down
  list releases its adapter, rows and watcher.
- **`activity_indicator` follows a live size** on iOS, Android, macOS, Linux, Windows,
  the GPU backend and terminal, and layout follows it. Windows honours size at
  creation, so a `Large` spinner there is 32 tall.
- **Robot `press_native` lights `state pressed`** on backends without input injection
  (`runtime-vocabulary`). **iOS `is_shown`** no longer squares the opacity, and
  **macOS native opacity readback** no longer squares it.
- **Going to another web build configuration and back no longer serves the other
  configuration's bundle** (`build-web`).

- **A body edit reached only through a closure reaches the page** (`build-web`).
  A patch redirected only changed functions and their direct callers, but its
  jump table is read only by a component's hot call. So an edit that runs in a
  closure a component only boxes (a reactive `text`, an `on_click`), or in a
  function only such a closure calls, reported a hot patch and left the page
  running the old code. The plan now follows addresses and vtables up to the
  component.
- **Adding a component hot patches** (`runtime-macros`, `runtime-macros-expand`,
  `build-web`, `dev-overlay`, `runtime-macros-parse`; `--experimental-build` or
  `--experimental-web-additive`). Under `hot-reload` a component's impls live in
  a const named for it, so a new one renames no neighbour's symbol, and a
  renumbered function is paired with its base name, which covers derives and
  author impls. A new file patches when other files change only by `mod` and
  `use` lines and body edits. New writable state in an added body is refused
  before the replay. A refused save names each item that changed and says the
  comparison is with the last build. A name a file defines for itself no longer
  blocks a save.
- **Less generated code per macro use** (`runtime-macros-expand`,
  `runtime-vocabulary`). `website` −15%, `idea-ui` −7% by `-Zmacro-stats`.
  `runtime-macros-expand` now needs the matching `runtime-vocabulary`.
- **A failed first web build no longer leaves the server API-only**
  (`idealyst-cli`). The first good bundle restarts a server that started with
  none.
- **A server patch's replay runs at the server build's priority**
  (`build-runtime-server`, `idealyst-cli`; `IDEALYST_SERVER_BUILD_NICE`).
- **`idealyst dev` deletes dead sessions' registry entries when it starts**
  (`idealyst-cli`, `mcp-server`).
- **Robot `blur`, `focus` and `key Tab` run focus handlers in a page without
  window focus** (`backend-web`), so commit-on-blur fields save under MCP.
- **GPU anchored overlays flip and clamp** (`render-wgpu` major:
  `Painter::paint_text_input` gains a parameter).
- **`text_align` is the same on every backend** (`backend-macos`,
  `backend-ios-mobile`, `backend-ios-core`, `backend-apple-core`,
  `backend-android-mobile`, `backend-linux`, `backend-windows`, `render-wgpu`).
  It reaches text inputs on Linux, Windows and the GPU sim skins, and text areas
  on Linux and the GPU backend. A style that drops it, such as `Field` going back
  to `FieldAlign::Natural`, restores natural alignment on iOS, macOS, Android,
  the GPU backend and Windows `text`. On Apple Silicon Macs, `Right` and `Center`
  no longer swap. On macOS, an aligned field no longer loses its edit on focus,
  and styled text honours alignment. On Android an aligned input stays vertically
  centred.
- **Radio and Checkbox rows meet the 44pt phone tap target; Checkbox, Radio and
  Switch report checked state** (`idea-ui`).
- **`docs-app` compiles again** (`docs-app`).
- **Remote components using idea-ui load again: `&'static str` and
  `ImageSource` props cross** (`runtime-vocabulary` minor, `runtime-shared`
  patch, `runtime-macros-expand` minor, `idea-ui` patch). idea-ui 16 gave
  every interactive component and the row items (`Tab`, `MenuEntry`,
  `RadioOption`, `SelectOption`, `SegmentOption`) a `test_id:
  Option<&'static str>`, and idea-ui's `Image.src` became an `ImageSource`
  (idea-ui 14.1); neither type crossed the remote boundary, so a bundle
  using `Button`, `Stack`, `Tabs`, `Menu`, `RadioGroup` or `Image` showed
  "a prop of type `Option<&str>` can't cross from a remote component yet"
  (or trapped: "can't cross as plain data") in place of its screen. A
  `&'static str` now crosses as a string and the receiving side interns it
  (one leak per distinct string, inside the existing 64 MB interning
  budget); an `ImageSource` URL crosses as its `Reactive<String>` (a live
  one stays live), an asset as its id and source with embedded bytes. Also
  crossing now: `KeyboardKind` (`Field(keyboard = …)`) and idea-ui's
  `TextSpan` (`Typography(spans = …)`). Every app component's props can be
  checked up front with `remote::host::uncrossable_app_props()` (each
  `ImportArg` / `RemoteValue` reports what inside it can't cross;
  `#[derive(Remote)]` checks field by field) — the spike's idea-ui test
  asserts idea-ui's list, so a new prop type that can't cross fails CI.
  Within codec version 9 (unreleased): a field of these types, which a
  bundle sent as nothing, now carries its value.

- **Android builds on a clean machine: AndroidX is pinned, and Gradle
  module metadata is read** (`run-android` minor, `idealyst-cli` minor).
  With an empty `~/.idealyst/maven` and no gradle cache (a fresh Ubuntu
  24.04 box), `idealyst dev --local --android` picked the newest AndroidX
  — core 1.19.1 → lifecycle 2.11.0 — whose base artifacts are
  Kotlin-multiplatform umbrellas: the AAR holds only a manifest, so
  `unzip … classes.jar` failed (exit 11), and with those swapped by hand
  kotlinc failed on `NavigationEventDispatcherOwner`, because
  `androidx.navigationevent` is declared only in the `-android` variant's
  `.module` (CrewForge want_32aa547e). Every build now links one pinned
  closure, `PINNED_ANDROIDX` (fragment 1.6.2, activity 1.8.2, core 1.12.0,
  lifecycle 2.6.2, savedstate 1.2.1, recyclerview 1.3.2, drawerlayout
  1.2.0, coroutines 1.7.3 — 29 libraries, each an exact version and SHA-1,
  byte-identical to what the development machines' gradle caches held), so
  nothing is ever resolved as "newest". SDK `androidx` entries take a
  version (`["group", "artifact", "version"]`) and resolve with their
  transitive closure: where the POM defers to Gradle module metadata the
  resolver follows `available-at` to the `-android`/`-jvm` variant and
  takes that variant's dependencies, every download sha1-verified. **SDK
  authors:** a two-element entry is now accepted only for a pinned library;
  any other needs a version, and declaring a pinned library at another
  version fails the build. An AAR without `classes.jar` contributes no
  classes instead of failing. New `IDEALYST_MAVEN_CACHE` (moves the cache)
  and `IDEALYST_NO_GRADLE_CACHE=1` (ignores Android Studio's cache) let a
  build reproduce a clean machine. See `docs/android-packaging.md`
  ("Android libraries"). Tests: `run-android`
  `regression_kmp_umbrella_resolves_to_its_android_variant`,
  `regression_dependencies_declared_only_by_the_variant_are_resolved`,
  `regression_umbrella_aar_without_classes_jar_contributes_nothing`,
  `every_pin_is_fetched_at_its_exact_coordinate_and_nothing_else`, and
  (network, `--ignored`) `pinned_closure_is_complete_against_published_metadata`.

- **A field that prevents Escape keeps its overlay open on web and
  Android** (`backend-web`, `backend-android-mobile`). When the focused
  field's `on_key_down` returned `PreventDefault` for Escape (e.g. a field
  closing its own dropdown), web's window Escape listener still dismissed
  the overlay, and Android's `RustModalOverlay` — which saw the claimed
  key-down but not a claimed key-up — dismissed on the up. iOS and macOS
  already kept it open. Web now skips a prevented Escape; Android skips
  the up of a down a field claimed. robot-e2e
  `a_field_that_claims_escape_keeps_its_dialog_open` (all platforms) fails
  without the fixes; `backend-android-mobile`
  `regression_a_claimed_escape_down_keeps_the_modal_open` pins the Kotlin.

- **macOS: `on_key` hears a key a text field's `on_key_down` prevented**
  (`backend-macos` patch). The field's `on_key_down` and Escape's overlay
  dismissal ran from their own `NSEvent` local monitor, beside the
  app-level key monitor, and swallowed a prevented key; AppKit runs local
  monitors in no defined order, so `on_key` listeners lost the key-down of
  Enter in a field that submits on Enter (and of any key a field refused)
  whenever that monitor ran first. One monitor now runs the field's
  handler, then the app-level listeners (always), then Escape's dismissal,
  as the web delivers them. Covered by `tests/robot_native_key.rs`.

- **The macOS robot screenshot is upright** (`backend-macos` patch). Under
  the framework's own flipped host (`create_host_root`, what
  `idealyst dev --macos` mounts into) the `screenshot` verb returned the
  app upside down, text included: `renderInContext:` draws a layer in its
  own y-up space and skips the flip the compositor applies to a
  `geometryFlipped` layer. The capture now mirrors each layer-tree root by
  its `contentsAreFlipped`. Test: backend-macos `screenshot_orientation`
  (unflipped / flipped / layer-backed hosts, vertical and horizontal
  `scroll_view`, text).

- **Server-rendered and GTK pressables carry their accessible name**
  (`backend-ssr`, `backend-linux`). Both dropped a pressable's
  `AccessibilityProps`, so a glyph-only `Button(accessibility_label = …)`
  or a labelled `IconButton` had no name for a screen reader there. SSR
  now writes `aria-label` / `title` (hint) / `aria-hidden`, matching the
  live web pressable; GTK sets the accessible `Label` and `Description`
  (GTK owns the `HIDDEN` state, so `hidden` isn't written there).
  Windows, CPU and terminal still apply no a11y — they have no
  accessibility tree (`docs/accessibility.md`). Tests: backend-ssr
  `regression_ssr_pressable_carries_accessible_name`; backend-linux
  `regression_gtk_layout_behaviors` §23.
- **A navigator inside a reactive region's later branch sits under its
  screen's base** (`runtime-vocabulary`). `mount_screen` pushes the
  navigator base / screen state / route guards only for the synchronous
  screen build; a `ui!` `if` (any `Dyn` / keyed region) that realized a
  nested navigator on a later run — `if loaded { … }` once data arrived —
  did so with those stacks empty, so the navigator took itself for the
  root: it reported `/` as its path and resolved the whole URL against
  its own routes, and no link could reach it. The navigator handlers now
  install a `runtime_scene` region-context provider that captures the
  ambient navigator context when a region is created and re-enters it
  around each later realize (what `lazy` already did for its chunk body).
  Test: vocabulary `inbound_links`
  `regression_navigator_in_a_late_region_branch_keeps_the_screen_base`.
- **The `idealyst` CLI compiles for Windows again** (`mcp-server`).
  `dev-events` was declared only for unix hosts while the dev-session,
  build-wait and status modules use it everywhere, so `mcp-server` — and
  the CLI that embeds it — failed to build on Windows. It is a plain
  dependency now; `tests/manifest_platforms.rs` keeps it out of
  target-gated tables.

- **Escape closes an Android modal while a field in it has focus, on API
  37 too** (`backend-android-mobile`). From API 37 `TextView` takes an
  unmodified Escape itself — it blurs the field and reports the key
  handled — so the modal's `RustModalOverlay` never saw it and stayed
  open, and the app's key listeners never heard it. Fields are now a
  `RustEditText`, which passes that Escape on (after the field's own
  `on_key_down`, which can still claim it), as on API 36 and below and
  on every other backend.
- **Nothing else drives the app of an `idealyst test` run**
  (`robot-relay`, `robot-test`, `idealyst-cli`, `mcp-server`,
  `dev-events`). A bare `cargo test` of the suite discovered the app the
  run had launched (any live registration of the project would do) and
  drove it beside the run's own suite, and so could an agent's robot
  tools. Each reset state the other was asserting on: on Android the
  robot-e2e demo failed intermittently with a tapped count back at 0, a
  greeting already typed, an overlay left open. `idealyst test` now
  starts its session with `IDEALYST_DEV_LAUNCHED_BY=test`; the session's
  relay writes `"under_test": true` into its registrations;
  `robot_test::discover` skips such an app, and the MCP's robot tools
  refuse it with a message pointing at `run_dev` (`list_apps` shows the
  flag).
- **Two `idealyst test` runs of one project no longer drive each other's
  app** (`idealyst-cli`). Both ran their session as `idealyst dev
  --isolated test`; the second's `idealyst dev` was refused (one session
  per key), and the runner, which had snapshotted the project's
  registrations before the first run's relay registered, adopted that
  relay as "new" — so it ran its suite against the other run's app,
  concurrently with it, until the other run tore it down (broken pipe).
  Without that overlap it waited out 300 s for an app that never came.
  Now the runner refuses before building when a live session holds its
  key, naming its pid, launcher and age; takes only the registration its
  own `idealyst dev` (or a process it started) wrote, waiting for it
  rather than falling back to the first new one (`--windows`, whose
  Wine/remote app registers under no local pid, still falls back, but
  never to another live `idealyst dev`'s); and ends the wait with the
  refusal when its own session exits before registering. New
  `--isolated auto` takes the first free key of `test`, `test-2`, … for
  runs in parallel. A crashed run's entry (dead pid) holds nothing.
  Tests: `regression_a_run_whose_key_a_live_session_holds_is_refused_up_front`,
  `regression_a_launch_never_adopts_another_sessions_registration`,
  `regression_a_refused_dev_session_ends_the_wait_with_its_reason`,
  `isolated_auto_takes_the_first_free_test_key`,
  `a_crashed_sessions_key_is_free`.

- **`idealyst dev --android` builds again in its default (runtime-server)
  mode** (`build-android`). The generated runtime-server wrapper still
  depended on `crates/sdk/client/navigators/drawer` after that crate was
  deleted, so cargo failed before compiling anything; only `--local`
  worked. The dependency was dead — the wrapper registers nothing
  client-side — and is gone. `build-android`
  `regression_runtime_server_wrapper_names_only_crates_that_exist` checks
  every workspace path either wrapper names.

- **Content scrolled out of a scroller is visible to the robot even when a
  clipping container holds the scroller** (`runtime-vocabulary`, patch).
  `Visibility::clipped` cut the element by every `overflow: hidden`
  ancestor, including ones outside a scroller, so on Android — where every
  `ViewGroup` clips its children — a horizontal tab strip's last tab, far
  right of the screen-wide column holding the strip, was "not visible" and
  `click()` waited on it instead of scrolling to it (robot-e2e demo
  `click_scrolls_an_off_screen_tab_into_view`). A clipping ancestor outside
  a scroller now judges the scroller's box, which scrolling brings the
  content into; `clips` is innermost first. `visible_frame` is unchanged.
  Test: `robot_visibility_clip`
  `regression_tab_scrolled_out_of_a_strip_in_a_clipping_column_is_visible`.

- **A `text_input`'s cancelable `on_blur` is reachable from `ui!` and runs on
  macOS `blur()` and on Windows** (`runtime-vocabulary`, `runtime-macros`,
  `runtime-shared` docs, `backend-macos`, `backend-windows`, `mcp-catalog`).
  The `text_input` an app writes in `ui!` is the glue wrapper, which had no
  `on_blur` (only the builder did), and `ui!` rejected the prop — so
  `on_blur` could not be used at all. `text_input(on_blur = || …)` and the
  chained `.on_blur(…)` now work, and `BlurOutcome` is exported at the root
  (`runtime_core::BlurOutcome`). The glue `text_area` gained the
  `.on_key_down(…)` its builder already had. macOS: a programmatic or robot
  `blur()` resigned the field without asking `on_blur` (only an outside
  click did); it now asks while the field holds focus, and `Keep` leaves it
  editing, as on iOS. Windows dropped `on_blur` at create: the `EDIT`'s
  `EN_KILLFOCUS` now runs it, and `Keep` takes focus back on the next turn
  unless focus moved to another field or another app (`blur_policy.rs`).
  Tests: runtime-vocabulary
  `regression_ui_text_input_on_blur_reaches_the_backend_and_can_keep`,
  `glue_text_input_on_blur_threads_to_backend`,
  `regression_glue_text_area_on_key_down_threads_to_backend`; backend-macos
  `focus_attach` `regression_blur_asks_on_blur_and_keep_keeps_focus`;
  backend-windows `blur_policy` (3, any host) and
  `regression_text_input_on_blur_keep_takes_focus_back` (Windows / Wine);
  the robot-e2e demo's name field counts its blurs
  (`focusing_a_field_reports_it_focused`, web / macOS / iOS).

- **Robot `focused` is true for a focused web field from the first focus**
  (`runtime-vocabulary`, `backend-web`, `host-mock`). Under
  `idealyst test --web` (and by hand in a browser window that wasn't the
  OS's focused window) `assert_focused(true)` failed on a field that held
  `document.activeElement`: Chrome fires no `focus` event for
  `element.focus()` in a window without OS focus — which a headless test
  browser never has — and `focused` was replayed from those events. The
  robot now asks the toolkit at query time through the new
  `IntrospectionOps::is_focused` (web: `document.activeElement`), falling
  back on the field's focus notifications on backends that don't answer
  it. A `text_area` reports `focused` where the backend answers it.

- **A `text_input`'s `on_focus` runs on Android, and every backend reads
  the robot's `focused` from the toolkit** (`backend-android-mobile`,
  `backend-ios-mobile`, `backend-macos`, `backend-linux`,
  `backend-windows`, `idealyst-cli`). Android installed no focus notifier,
  so a field's `on_focus` never ran there and `focused` was always false;
  its cancelable `on_blur` (the builder's) was dropped at create too. Every
  Android `EditText` now carries a `RustFocusListener` (new Kotlin runtime
  class — an older staged runtime soft-fails to the old behaviour) that
  runs both and takes focus back on `Keep` when no other view took it; the
  style states' focus listener chains behind it instead of replacing it.
  iOS: blurring a field that wasn't focused (or whose `on_blur` kept
  focus) no longer reports `on_focus(false)`. `IntrospectionOps::is_focused`
  is answered on iOS (`isFirstResponder`), Android (`View.isFocused()`),
  macOS (the window's first responder / field editor), Linux (the window's
  focus widget, kept while the window is inactive) and Windows
  (`GetFocus()`), for `text_area` too. `idealyst test --web` turns on
  DevTools focus emulation, so the headless page gets `focus` / `blur`
  events and an app's `on_focus` runs under test as it does for a user.
  Tests: backend-android `text_focus_policy` (4), backend-ios
  `text_input_focus` (simulator), backend-macos `focus_attach`
  `is_focused_reads_the_first_responder`, backend-linux `robot_focus`,
  backend-windows `regression_windows_disabled_text_input_still_editable`
  (now also checks `is_focused`), idealyst-cli
  `regression_headless_page_emulates_window_focus`, and the robot-e2e
  demo's `focusing_a_field_reports_it_focused` asserting the field's own
  `on_focus` (web, macOS, iOS, Android).

- **iOS: a text field with a typed keyboard no longer aborts the app**
  (`backend-ios-mobile`). Every `Email`, `Phone`, `Number`, `Decimal` or
  `Url` field panicked in debug builds as it mounted — "invalid message
  send to -[IdealystTextField setKeyboardType:]: method not found". On
  iOS 26 `UITextField` forwards its text-input-trait setters to an
  internal object, and objc2's debug-build check looks for the method on
  the field's own class. Each trait now goes to the receiver the
  Objective-C runtime itself picks (the field when it implements the
  selector, else its forwarding target), including `secureTextEntry`.
  Covered on the simulator for every kind, plain and secure
  (`tests/keyboard_kinds.rs`).

- **iOS: `flat_list` rows are laid out at their cell's width**
  (`backend-ios-mobile`). Each row was laid out against the window, so in
  a list padded 16pt each side a card was 402pt wide in a 370pt cell and
  its right 32pt — where `TableCards` puts the actions menu — was off
  screen. A row is now laid out against its `UICollectionViewCell`'s
  content view.

- **`ItemSize::Measured` lists are spaced by their rows' rendered size on
  iOS, macOS, Linux and Windows** (`runtime-layout`, `runtime-shared`,
  `backend-ios-mobile`, `backend-macos`, `backend-linux`,
  `backend-windows`). These backends treated `Measured` as `Known`, so
  every row kept the author's estimate: `TableCards`' 132pt-estimated
  cards were 200pt tall and each overlapped the next by 58pt. Each backend
  now measures a mounted row at its cell's cross size
  (`LayoutTree::measure_main`, new), reports it through
  `set_measured_size`, and respaces the list — and measures again when the
  row's content changes, as web and Android already did.

- **macOS and Linux: a change inside a mounted `flat_list` row lays the
  row out again** (`backend-macos`, `backend-linux`). Rows are detached
  layout roots the main pass never reached, so a restyle, text change or
  new child inside a visible row kept its mount-time frames (a child grown
  from 80 to 150pt still drew 80pt) until the row scrolled out and back.
  The layout pass now re-lays out any mounted row whose subtree changed,
  in `Known` and `Measured` lists alike.

- **The robot finds an icon-only button by its accessibility label**
  (`runtime-vocabulary`). A `pressable` (or `view`) registered no label of
  its own, so `IconButton(label = "Open menu")` — announced as "Open menu"
  by VoiceOver — came back `label: null` and `find_element(label = "Open
  menu")` found nothing, on every backend. An author's a11y label is now
  the element's robot label.

- **robot-test waits out a busy app instead of panicking** (`robot-test`,
  `robot-relay`, `runtime-shared`). A locator with a 20 s timeout failed at
  the first `find_all_elements failed: app response timed out`: the lookup
  inside every wait loop (locating, assertions, `count()`, `label()`,
  `assert_path`) panicked on any bridge error. A busy or briefly absent app
  is now "not yet" until the timeout; an unanswered action is not resent
  (it may still run) and fails at once. The relay's timeout error says the
  app is the slow side and names the verb and wait; the native bridge's
  "timeout: UI thread polling not running" now reads the same way; a
  client-side timeout says the client gave up (`robot_test::CallError`).
  A reply arriving after the client timed out was read as the answer to
  the next call; replies are now matched by id.

- **`idealyst dev` hands a simulator / emulator app every variable it
  advertises** (`run-ios`, `run-android`, `idealyst-cli`). The iOS
  simulator launch forwarded only the robot relay URL and
  `IDEALYST_TEST_DRIVER` as `SIMCTL_CHILD_*`, so a full-stack app never
  received `IDEALYST_SERVER_URL`: `server::dev_base_url()` was `None` and
  with `--port` every server call went to the app's compiled-in port
  ("The network connection was lost"). The Android app got only the
  test-driver flag. Both launchers now take the session's list
  (`RunOptions::env_vars`, new on both crates): iOS passes each as
  `SIMCTL_CHILD_<name>` (`run_ios::simctl_launch_env`), Android bakes them
  into the `IdealystEnv` manifest meta-data and `adb reverse`s every
  loopback port among them (`run_android::loopback_reverse_ports`).

- **A dev session nothing vouches for is no longer "started by a person"**
  (`idealyst-cli`, `dev-events`, `mcp-server`). Every session without
  `idealyst mcp`'s marker was recorded as `launched_by: "user"`, so one an
  agent started through `nohup` was refused as a person's. `user` now
  means stdin was a terminal; otherwise it is `unknown`
  (`dev_events::sessions::LAUNCHED_BY_UNKNOWN`), and `list_dev_sessions`
  and the refusal say so.

- **iOS: `tap_native` on a wrapper presses what is under its center**
  (`runtime-vocabulary`). The hit-test tier (iOS, any backend with a hit
  test and no input injection) checked the point and then pressed the
  element the test addressed, so a test id on a transparent wrapper around
  a pressable (idea-ui `Button` with a reactive `loading`) answered "action
  'click' not available" where web's real input pressed the pressable. It
  now presses the deepest element whose hit test contains the point, as a
  finger does. The covered / not-visible / outside-window refusals are
  unchanged.

- **Android: `back_enabled(false)` on a stack's root holds without a native
  presenter** (`runtime-vocabulary`). The lock only ever reached a stack
  presenter; a stack without one (the outlet-swap path) let Back finish the
  Activity. It now takes Back through the app's system-Back handlers: a
  locked top keeps it and a pushed screen pops.

- **Android: an Activity re-created before the old one stopped reads as
  visible** (`backend-android-mobile`). The old Activity's late `onStop` /
  focus loss reported into the new app, leaving `app_visible()` and
  `app_focused()` false while it was on screen. Only the newest Activity's
  observer reports now.

- **Web: a lazy chunk that fails to load no longer crashes the app**
  (`wasm-splitter`, `wasm-split-macro`, `wasm-carve`, `build-web`,
  `runtime-macros`). The `#[component(lazy)]` wrapper panicked
  (`Failed to load wasm-split module` → `RuntimeError: unreachable`) when its
  chunk fetch failed — for example in a tab still running a build whose
  `pkg/` files a deploy had removed. Now: the loader retries a brief network
  failure (no response, 408 / 429 / 5xx) twice; a 404 / 410 (the running
  build's chunk is gone) reloads the page once, guarded per chunk URL in
  `sessionStorage`; any remaining failure renders the component's `error`
  UI, and `LazyError::retry()` fetches again — on every lazy component, not
  only `retryable` ones. `#[wasm_split(module, fallible)]` is the new macro
  form that returns `Result` instead of panicking. The loader JS ships with
  the CLI (`build-web`), so apps pick it up on their next build with a new
  CLI.

- **`permissions`, `file-export` and `file-picker` require the
  `backend-android-mobile` their Kotlin needs.** `permissions 3.0.1`'s
  Kotlin named `io.idealyst.runtime.RustPermissionsResult` (added in
  `backend-android-mobile 4.1.2`) without depending on the backend, so
  `cargo update -p permissions` on a lock holding backend 4.1.1 failed in
  kotlinc. The three SDKs now depend on the backend for Android, and a
  run-android test fails for any crate whose Kotlin names a runtime class
  without that dependency.

- **Server-only saves no longer wake the web dev loop** (`build-web`,
  `dev-overlay`, `dev-reload`). `idealyst dev` took the web watcher's
  crates from `cargo metadata`, which unifies features across every
  workspace member. When the server binary is a member, the server-only
  crates it pulls in were watched and treated as hot-patchable, although
  the wasm build never compiles them. A save there planned a hot patch of
  the crate and all its dependents (38 crates on CrewForge) or rebuilt a
  bundle that could not change. The web loop now watches and patches only
  the local crates its own build compiled (read from cargo's
  `compiler-artifact` messages; only crates compiled for wasm can be
  patched), drops files of other crates before deciding, and keeps that
  set in its resume record.

- **`back_enabled(false)` holds on a stack's root screen on Android**
  (`backend-android-mobile`). The stack presenter turned its Back callback
  off at the root, so Back finished the Activity: on a kiosk, the way out.
  A locked root now consumes Back, as the native navigator path already did.

- **SDKs reach the live Activity after it is re-created in the same
  process** (`backend-android-mobile`). The host published only the first
  Activity to `ndk_context`, so after Back finished it and the home app
  relaunched it, `permissions`, `device-admin` (`start_lock_task`), `camera`
  and every other SDK called into the destroyed one. Every attach now
  publishes the current Activity.

- **A re-created Activity keeps working when Android destroys the old one
  late** (`backend-android-mobile`, `build-android`, `run-android`). Android
  can create a new Activity before it destroys the old one (a finish
  followed at once by a start, or a HOME relaunch after a kiosk task ends).
  The old Activity's `onDestroy` then unmounted the new app. Its screen
  stayed drawn, or stayed blank if it had not been laid out yet, but no
  async result or tap took effect until the process died. `detach` now
  receives the destroyed Activity and unmounts only the app mounted in it.
  Both cases are logged (`attach: a new Activity replaces …`,
  `detach: ignored a destroyed Activity …`). Rebuild with the new CLI: it
  regenerates both `NativeBridge.detach(Context)` and its JNI wrapper. A
  hand-written Activity must call `NativeBridge.detach(this)`.

- **Android apps are 16 KB page-aligned** (`build-android`). A device with
  16 KB memory pages ran every idealyst app in compatibility mode behind a
  warning dialog; Google Play requires the alignment for API 35+ targets.

- **`wss://` WebSockets connect on Android** (`net`). The Android arm had
  no TLS, so every `wss://` connect — `server::Socket`, `#[channel]` —
  failed with `InvalidUrl`. It now runs over the platform's `SSLSocket`:
  the system certificate store and the app's network security config, with
  the host name verified.

- **Android `permissions::request` resolves on the first ask**
  (`permissions`, `run-android`, `backend-android-mobile`). The generated
  `MainActivity` never forwarded `onRequestPermissionsResult`, so the first
  `Camera::open` / `Microphone::open` after a fresh install waited forever
  after the user tapped Allow. Needs the CLI, `backend-android-mobile` and
  `permissions` from this release together; a custom host Activity must
  forward to `io.idealyst.runtime.RustPermissionsResult.dispatch`.

- **A web `dom` screenshot shows open dialogs** (`backend-web`). Portals
  (dialogs, menus, popovers, toasts) mount on `<body>` beside `#app`, and
  the Robot's `dom` capture serialized `#app` alone, so every open dialog
  was missing from the picture. The capture now paints each open portal
  root over the page where it is on screen.

- **A picker's commit keeps a `spawn_then` alive** (`idea-ui`). `Select`,
  `Autocomplete`, `DatePicker`, `DateTimePicker`, `DateRangePicker`,
  `DateInput` and `DateTimeInput` fire `on_change` from inside their popup,
  and the pick closes it; a `spawn_then` from the handler anchored to that
  popup, so its callback was dropped and a `busy` flag stayed set. The
  commit now runs in the picker's own scope, as `Button`'s `on_click` does:
  it survives the popup closing and still dies with the picker.

- **An app-defined row tone paints frozen cells and keeps the hover**
  (`idea-ui`). `TableRestyle::row_tone(tone, resting, hovered)` styles a
  `TableTone::define` tone the way the built-in tones are styled. A plain
  `body_cell().arm(MY_TONE, …)` left a frozen cell on its opaque surface
  and beat the clickable-row hover; use `row_tone` instead.

- **A card field alone on its line takes the whole line** (`idea-ui`).
  `TableCards` laid every field out half-width, so a card's only field (or
  the last of an odd count) clipped its control or wrapped beside an empty
  half.

- **`TablePager` reads as a count when everything fits** (`idea-ui`). One
  page shows "6 projects" with no page numbers; an empty set shows "No
  projects", never "0 of 0"; the Rows picker shows only while a page size
  would change what is shown. `pager_count_text` / `rows_picker_matters`
  are the rules.

- **Wrapped table cell text has leading** (`idea-ui`). A cell's `text`
  states `line_height: 20` at 14px instead of `normal`; tables are a few
  pixels taller per row.

- **The dev overlay leaves an automated browser's corner clear**
  (`dev-http`). Under `navigator.webdriver` the badge, robot line, chips
  and collapsed glyph are not shown, so a Playwright click on app content
  in the bottom-right corner is no longer intercepted. A failed build's
  panel still opens.

- **A web app with no theme font renders in the platform UI font**
  (`idealyst-cli`). The generated `index.html` set no font, so text fell
  back to the browser's serif default on the web only.

- **`idealyst mcp` dev tooling stays within bounds** (`mcp-server`,
  `dev-events`, `idealyst-cli`). `read_build_metrics` answers under 24K
  (oldest records dropped first and counted), names each record's `kind`,
  and a query by session reads only that session's records. `dev_status`
  returns a per-target summary (`detail` for the raw snapshot). `stop_dev`
  stops a session left by an exited `idealyst mcp`. A second `idealyst dev`
  in a directory with a live session is refused, so two never share a
  target dir. A no-op rebuild keeps an uncompressed bundle's staged `pkg/`
  instead of re-copying it.

- **A save made while the first build ran is no longer lost**
  (`dev-reload`, `idealyst-cli`). The watches are registered after the
  first build, so such a save raised no event, and the workspace scan read
  its new bytes as the baseline: the page kept the old code and nothing
  said so. The web loop now rebuilds with every watched file modified
  since the build began, and a full-stack server's watcher rebuilds the
  server for them.

- **An Android scroll view's alignment arranges its content**
  (`backend-android-mobile`). The author's `align_items`,
  `justify_content`, `gap` and `flex_wrap` landed on the outer scroller,
  whose only child is the inner content node, so `align_items: center`
  centred the inner and it hugged its content: a `width: 100%` column
  collapsed to its narrowest word. They now arrange the children, as on
  web, and the inner always spans the scroller across its axis.

- **A registry-sourced app builds for Android locally** (`build-android`,
  `idealyst-cli`). The generated wrapper asked the registry for the drawer
  navigator, which is not published, and panicked before compiling. The
  runtime-server-only SDKs are now resolved only for a runtime-server
  build.

- **A column no longer keeps a text's min-content height** (`runtime-layout`).
  Taffy 0.7–0.11 cached a flex item's min-content layout under a key that
  ignored the available space, so the final layout reused it: a column
  took the height of its text measured at min-content width, while the
  text's own frame was right (a kiosk pin pad's scroll content measured
  5578 against 1192). `runtime-layout` now uses Taffy 0.15, whose cache key
  includes the available space.

- **Scroll content that fits fills its scroller** (`backend-android-mobile`).
  A vertical scroller's inner container was exactly its content's height,
  so a `flex_grow` child had nowhere to grow and `margin: auto` content sat
  at the top. The inner now floors at the viewport on each axis it
  scrolls, and still grows past it for content that scrolls.

- **Android min-content text measures at its widest word**
  (`backend-android-mobile`). A `MinContent` probe measured a multi-line
  `TextView` at width 0, which breaks inside words: one glyph per line and
  an enormous height. It now measures at the widest whitespace-separated
  run, as CSS min-content does. A single-line label keeps measuring to its
  ellipsis.

- **A screen-pinned Android app fills the screen**
  (`backend-android-mobile` 4.0.1). Pinning empties the status bar and
  the tablet taskbar but keeps reporting both insets, so the app sat
  between a blank top strip and a black 60dp slab. The app now hides the
  system bars while pinned and gets them back when unpinned, unless
  `set_fullscreen(true)` is on. Pick it up with
  `cargo update -p backend-android-mobile`.

- **Android `.safe_area(...)` no longer insets a second time**
  (`backend-android-mobile` 4.0.2). The host root already sits inside the
  system bars, but safe-area views padded by the bars again — a tablet's
  taskbar left a band its own height above it — and fell back to guessed
  24dp insets. A safe-area view now owes only the part of a display cutout
  the bars do not cover, which is zero while the bars are shown.

- **Android labels no longer render cut to their first word after the
  keyboard closes** (`backend-android-mobile` 4.0.2). Sizing a label
  measures it at a probe width; when the following layout left its frame
  unchanged, Android's measure cache skipped re-measuring and the label
  kept the probe's wrapped layout. The probe is now undone at the label's
  laid-out frame.

- **`codeblock::rust` tints raw and byte strings correctly** (`codeblock`).
  `r#"a"b"#` closed at its inner `"`, and the closing `"#` opened a string
  that tinted the rest of the file. Raw strings (any number of `#`), byte
  strings and byte chars are now lexed as literals. `Token` and `Palette`
  are `#[non_exhaustive]`: build a custom palette from `Palette::LIGHT` /
  `DARK` and set its fields.

- **`idealyst build --web` checks the wasm-bindgen CLI before compiling**
  (`build-web`). A hybrid build (the app links wasm-bindgen on wasm32 —
  wgpu, web-sys) needs the wasm-bindgen CLI at exactly the locked library's
  version, and an ordinary `cargo update` moves only the library; the
  mismatch used to surface after the whole compile ("rust Wasm file schema
  version: 0.2.129 / this binary schema version: 0.2.125"). The build now
  asks `cargo tree -p <app>` (per-package features, like the build) whether
  wasm-bindgen is in the wasm32 graph and, when the CLI differs or is
  missing, stops at once with the install command. Own-mode builds are
  unaffected.

- **Debug builds say when `spawn_then` / `after_ms_scoped` drop work**
  (`runtime-vocabulary`). A `spawn_then` whose scope ended before its task
  finished drops the result, and `after_ms_scoped` / `raf_loop_scoped`
  outside an effect, build or scoped timer (e.g. in a `spawn_then`
  callback) do nothing — both by design, both silent, both read as "the
  request succeeded but the handler never ran". A debug build now logs one
  warning per call site naming it and the alternative (`spawn_then_in`,
  `after_ms_detached`); `spawn_then_in` dying with the scope it names stays
  silent. Release builds are unchanged.

- **The Robot `screenshot` verb answers on Linux** (`runtime-shared`). GTK
  hands back a capture on a later main-loop turn, and the bridge verb read
  its result straight after calling the capture, so on GTK it always failed
  with "capture_screenshot did not complete synchronously" — no picture of a
  running Linux app for the MCP robot tools or `idealyst test --parity`. The
  bridge gains async verbs (`robot::bridge::register_async_command`, answered
  through a `CommandReply`); the TCP and relay transports hold the request
  open until the reply is sent, and `screenshot` is one.

- **Generated platform wrappers follow the app's framework for crates only
  they add** (`build-ios`, used by every `idealyst build` / `run` target).
  The wrapper pinned every framework crate the app's graph resolved, but a
  crate only the WRAPPER names — a host shell like `host-gtk` — kept the
  CLI's own requirement, so an app on runtime-core 2.x got `host-gtk =
  "3.0"`, a second `runtime-vocabulary` and 28 × E0277. Such a crate now
  takes the newest release whose framework dependencies accept the app's
  resolved versions (read from the registry index, only when the app's
  majors differ from the CLI's), and when none does the build says which
  release needs what. Note for apps that stay on runtime-core 2.x: that
  selects host-gtk 2.0 / backend-linux 2.0.x, which do not carry the
  `create_anchor` layout fix (backend-linux 3.0.1).

- **Linux: a long-lived async task no longer freezes the window**
  (`host-gtk`). host-gtk installed no async executor, so `spawn_async`
  fell back to blocking the GTK main thread until the future finished; a
  `use_socket` / `use_sse` receive loop never finishes, so the window
  stopped drawing for good the moment a live connection opened. host-gtk
  now installs a main-thread executor (from `install_scheduler`, like the
  Apple and Android hosts): futures run to their next `.await`, wakers from
  any thread re-poll on the main loop, and each poll flushes staged writes.

- **Linux: `on_key_down` on a `text_input` / `text_area` sees Enter**
  (`backend-linux` 3.0.2). The author's key controller ran in GTK's bubble
  phase, after the entry's inner `GtkText` had consumed Enter as its
  `activate` action (and after a text view had inserted the newline), so
  submit-on-Enter fields did nothing and `PreventDefault` could not stop a
  newline. The controller now runs in the capture phase.

- **Linux: a panel under an `if` / `for` lays out as on web, and native
  controls have a size** (`backend-linux` 3.0.1). Every reactive region's anchor
  was a plain flex box sized to its content, so inside a full-window
  `position: absolute; inset: 0` layer a `height: 100%` panel under
  `if open { … }` came out at content height and a `top: 0; bottom: 0`
  panel at 0. Anchors (and presence placeholders) are now `display:
  contents` — a `runtime_layout` contents node on a click-transparent
  view — as on iOS, macOS and Android. Separately, `button`, `slider`,
  `toggle` and `activity_indicator` had no intrinsic measure, so a button
  laid out 0×0 and sliders 0 tall; they now measure the native widget
  (activity indicator: 16 / 32 px, the macOS control sizes).

- **A `TableGroup` band's trailing action centres over the actions
  column** (`idea-ui`). The band's trailing box padded only its right side
  (8px), so a 24px + centred 20px from the table's edge while the rows' ⋯
  in `TableColumn::actions` centred at 26px. The box now takes the actions
  column's geometry: its width, its compact padding on both sides, its
  content centred, so one icon button of any size lines up with the
  column.

- **A table that only scrolls sideways shows no vertical scrollbar**
  (`table`, web). A split-head table's rows scroller was sized to its
  rows, and a classic horizontal scrollbar is drawn inside that height,
  so the bar covered the last rows and brought up a vertical scrollbar
  with nothing to scroll. The scroller's starting height now takes the
  bar too (its outer height past its client height, measured by a
  holder and a column probe); it still shrinks under a bounded table.
  Overlay scrollbars and native are unchanged.
- **A split-head table's header reaches over the vertical scrollbar**
  (`table`, web). A classic scrollbar narrows the body's viewport, and the
  head strip ended at the viewport, so the header's band and divider
  stopped short of the scrollbar, leaving the corner above it unpainted.
  The strip still ends at the viewport (so a right-frozen column pins at
  the body's x), and a new `TableProps::head_corner` style fills the rest
  of the head row beside it — idea-ui's `Table` passes its head cells'
  band and divider. The corner is a classic scrollbar's width, zero with
  an overlay one; no column moves. (6.0.1 instead widened the head's last
  column by the scrollbar's width, which misaligned a right-frozen
  column's header and dropped its divider at the far scroll end.)
- **iOS device builds of apps using `microphone` link** (`microphone`,
  `audio-engine`). cpal's CoreAudio host calls AudioToolbox
  (`AudioComponentInstanceNew`, `AudioUnitRender`, …), which `coreaudio-sys`
  links from its build script — a request the staticlib drops, and the iOS
  link only takes the frameworks SDKs declare. `microphone` declared only
  AVFoundation, so a device build failed with those symbols undefined;
  both cpal SDKs now declare AudioToolbox, and run-ios's declarations test
  checks SDKs that pull such a crate.
- **`Microphone::open` with a sample rate no longer deadlocks a real iPad,
  and delivers that rate on every native target** (`microphone`). The
  native backends passed a requested rate to cpal, which asked the device
  for it. On a 1st-gen iPad Pro a 16 kHz request deadlocked: the first
  RemoteIO buffer had an unexpected size, coreaudio-rs's input proc called
  `AudioUnitGetProperty` from the IO thread while `AudioUnitStart` held the
  unit's lock on the main thread, and the watchdog killed the app
  (`0x8BADF00D`). On macOS the same request retuned the input device's rate
  for every app. iOS, macOS, Windows and Linux now open the device at its
  own format and convert in the SDK — a channel remap and a windowed-sinc
  resample filtered at the lower Nyquist — so `with_sample_rate(16_000)`
  yields 16 kHz buffers everywhere, as the web and Android backends already
  did through their platforms' resamplers. `UnsupportedConfig` from a
  native `open` now means only a zero rate or channel count.
- **A failed first web build no longer ends `idealyst dev`** (`dev-reload`,
  `idealyst-cli`). `dev_reload::start_with` returned the first build's
  error, so a session launched on an app that did not compile exited —
  in a full-stack session stopping the server with it — and fixing the
  code meant starting `idealyst dev` again. The failure is now reported
  and the watcher starts anyway: the next save (under `--no-watch`, the
  next rebuild request) builds again until one succeeds, and that build
  becomes the session's first bundle. Under `--premint` the stylesheet
  link is served even when the failed build left no CSS yet.
- **The panel shows a `--no-watch` session's saves as queued, not as
  deciding** (`dev-tui` — `RunOptions::no_watch`, `State::Held` and
  `Model::no_watch` are new, a major for `dev-tui`, whose only consumer is
  the CLI). A queued save is reported as `change_detected`, which the panel
  took for a save in flight: its status read `change: … · deciding` until
  `r`, and every save opened another `…` row. It now reads
  `queued: <files> · r applies`, with one `queued` row that the rebuild
  request's decision turns into the save's result.
- **A save by rename no longer rebuilds the runtime-server sidecar**
  (`dev-server`). `sed -i` and editors' atomic writes put the new contents
  in a temp file and rename it over the original; the temp file's events
  can arrive as a batch of their own. The change loop showed that batch as
  an empty `changed:` and still handed it to the host, which rebuilt, and
  the real save then waited behind the rebuild. Scratch files are now
  dropped as each batch arrives, so the save is decided like any other —
  usually a hot patch — and `--no-watch` no longer queues them.
- **Wire-mode hot patches of a crate with a `#[component]` in it apply
  instead of respawning** (`build-runtime-server`). Every component's
  catalog entry declares an `inventory` constructor that reads its node
  with a load folded into the page offset, which the native static binder
  cannot redirect to the running binary, so it refused the patch and the
  sidecar respawned (a rebuild). The binary already ran that constructor
  and the patch never calls it, so references from inside it now stay on
  the patch's own copy; the same load in code that does run still refuses.
- **`idealyst mcp` exits when its client goes, and compiles the catalog once
  at start** (`mcp-server`). The catalog extractor ran in tokio's blocking
  pool, and a runtime's shutdown waits for blocking tasks, so after the
  client closed stdin the server stayed up — still compiling — until the
  extraction finished: minutes on a large workspace. Extractors are now
  child processes in their own process group, killed with everything they
  started when the client goes; the dev sessions `run_dev` started are
  stopped at the same point. A watched start also ran two extractions at
  once (the background preload and the watcher's own first reload); it
  runs one.
- **A hot patch of a crate many others depend on no longer falls back to a
  rebuild on macOS** (`build-web`). The patch link passed every object on
  wasm-ld's command line; an untrimmed patch of a crate ~30 others depend
  on is thousands of objects, past macOS's `ARG_MAX` (`Argument list too
  long`), so every patch of such a crate rebuilt instead. The objects now
  go in a response file.
- **Hot patches stay trimmed when a save races the background seeds**
  (`build-web`, `dev-reload`). A crate a patch only carries whose seed
  never delivered a baseline now gets one from the patch's own compile, so
  the patch redirects only what changed instead of every function
  (35,059 on a CrewForge library patch). A save no longer waits for the
  running seed of a crate it edited (it compiles sources that are gone;
  the wait cost up to 18 s). A rebuild pauses the seeds rather than racing
  them for the CPU and the rlibs it rewrites. A patch that still has to
  redirect everything names the crate that has no baseline.
- **New projects lock the runtime-server dev build's packages**
  (`idealyst-cli`). The `idealyst new` template's `dev-session` feature
  list named only the `--local` web features, so the default
  runtime-server `idealyst dev --web` re-resolved `idealyst/runtime-server`'s
  packages from the registry on every build and warned about it. Existing
  projects: add `"idealyst/runtime-server"` to `dev-session`.
- **A runtime-server app styles like `--local`: every style property
  crosses the wire** (`wire`, `dev-server`, `dev-client`). Under plain
  `idealyst dev` the recorder sent only part of `StyleRules`, so a
  button's `align_self: FlexStart` was ignored (it stretched full width),
  `text_transform: Uppercase` rendered as typed, grids collapsed to flex
  and nothing eased. `WireStyleRules` now carries every property —
  `caret_color`, `display` and the grid placement family, `flex_wrap`,
  `align_content`, `align_self`, `row_gap` / `column_gap`, `font_style`,
  `underline`, `strikethrough`, `text_transform`, `overscroll_behavior`,
  `scrollbar`, `transform_origin`, `user_select`, `pointer_events` and
  all 36 `*_transition`s. Two lossy values are exact now too: a pill
  radius (`Length::Full`) crosses as a pill rather than a 999px radius,
  and an `Easing::Ease` transition keeps the CSS `ease` curve rather than
  `ease-in-out`. Both conversions destructure `StyleRules` without `..`,
  so a property added later does not compile until the wire carries it.
  `PROTOCOL_VERSION` is 25: upgrade the `idealyst` CLI and the app's
  framework crates together.
- **Hover, press and focus styles and container queries work in a
  runtime-server browser session** (`wire`, `dev-server`, `dev-client`,
  `runtime-server-shell-native`, `backend-web`). The sidecar's recorder
  answered `handles_states_natively() == false` for every client, so the
  style engine applied each node's base rules and waited for state
  reports — which a browser never sends, because its CSS switches
  `:hover` / `:active` / `:focus-visible` itself. Container overlays
  resolved at width 0. A client now reports `native_style_states` in its
  `AppToDev::Hello`; for a browser the recorder answers `true` and ships
  every state, breakpoint and container overlay
  (`Command::ApplyStyledVariants`, `Command::MarkContainer`), so the page
  styles as it does under `--local`. Native clients keep the event-driven
  path. Same `PROTOCOL_VERSION` 25.
- **file-picker reads a picked file in Chrome on macOS** (`file-picker`).
  A web pick went through `showOpenFilePicker()`, and Chrome on macOS
  refused the chosen handle's `getFile()` with `NotAllowedError` (a fresh
  Desktop screenshot), so `pick()` failed with "could not read the picked
  file". A pick only reads, and `PickedFile` never exposes a handle, so the
  web picker now uses a hidden `<input type=file>` in every browser: no
  handle step that can fail after the dialog, one dialog per pick. The API
  is unchanged.
- **An adorned Field's text sits 2px from its adornment at every size**
  (`idea-ui`). The input inside the adorned shell took the `size` axis's
  horizontal padding (12px at `md`) over the shell's 2px inset, because
  `size` arms merge after `placement` arms. `(placement: shell, size)`
  compounds restate the inset for `sm`, `md` and `lg`; an app-defined
  `FieldSize` whose arm sets horizontal padding adds its own compound.
- **A plain table's pinned header is opaque** (`idea-ui`). In
  `Table(variant = Plain, scroll_y = true)` the header cells kept the
  plain variant's transparent fill, so header text overprinted whatever
  passed behind it; `TableStyles` now states `background: surface` for
  `(variant: plain, sticky_header: on)`.
- **A `scroll_y` table's scrollbar runs under its header** (`table`,
  `idea-ui`, `backend-ssr`). The header was a sticky row inside the rows'
  scroller, so the vertical scrollbar ran the table's full height beside
  it. The header rows now lay out in a strip above the rows' scroller:
  the strip keeps the body's column tracks (each grid leads with a
  zero-height sizer row; the head measures and follows the body's, and
  floors the body at its own first widths) and follows the body's
  horizontal scroll both ways, frozen columns frozen in both. On web the
  two `<table>`s sit in one `role="table"` frame, each
  `role="presentation"` with explicit row and cell roles. *Structure
  change:* a `scroll_y` table with a header is surface > frame > [head
  strip, rows' scroller]; code that walks the built tree (tests) reads
  the head cells from the strip. The `table` SDK gained `table_head` /
  `TableHeadPrim` (`<thead>`), `TableFramePrim`, `is_head`, and
  `TablePrim::framed`, `TableRowPrim::{presentational, roles}`,
  `TableCellPrim::roles`; `bind_row` / `bind_cell` binders now compose.
  The SSR backend serializes `aria-label` and `aria-hidden`.
- **A fill column in a `scroll_x` table takes the rest and truncates**
  (`table`). On web the scrolled `<table>` was `width: max-content`, and
  a `1fr` track's max-content contribution is its content, so one long
  name widened the table past its scroller and `truncate` never applied.
  A grid table with a `flex` column is now the scroller's width, floored
  at its min-content width — the fill column's `min_width` plus every
  other column — so it scrolls only once those no longer fit. The
  `TablePrim` payload gained `fills`.
- **A focused text input removed by navigation no longer aborts the app**
  (`runtime-vocabulary`). Its `on_focus` handler is scope-guarded like the
  input's other callbacks; the blur fired during teardown wrote a freed
  signal (`stale-signal-handle`). Field's focus ring was the common trigger.
- **The table pager's "Rows" picker no longer shows a stray `‹`**
  (`idea-ui`). The Select trigger's `min_width` beat the picker's box, so
  the trigger spilled under the page numbers; the pager now sets the
  trigger's floor through its slot override.

- **`idealyst dev --web` builds again outside the framework workspace**
  (`backend-web`). The runtime-server transport's command-name match had
  no arm for `wire::Command::MarkKeyboardAvoiding`, so `backend-web` 4.1.0
  failed to compile with its `runtime-server` feature — the one a plain
  (non-`--local`) web dev session turns on.
- **Tables render in a `--premint-only` bundle** (`table`, `idea-ui`,
  `runtime-shared`). A column width (fixed or following a resize), a
  frozen column's offset, a pixel `inset_x`, a `scroll_y` table's
  `max_height` and grid placement rode the override layer, and a
  grid-column table's node styled itself with a raw rules closure, so
  every sized, frozen or `fill`-column table panicked at mount without the
  runtime style engine. That geometry now rides the inline layer over
  preminted classes, and the grid node is a premintable sheet. New
  `StyleApplication::with_inline_merged` layers rules onto the inline
  layer instead of replacing it. The table's geometry wins over a cell
  `styles` slot override for the fields it sets.
- **A header row with reactive cell styles pins in a `scroll_y` table**
  (`table`, `idea-ui`). `table::cell_application` returned `None` for a
  cell styled with `StyleProp::SheetDynamic`, so idea-ui never counted
  the row as a header and it scrolled away with the body. It now
  evaluates a reactive sheet once, untracked, and reports the cell's
  current selection.
- **A plain `scroll_y` table scrolls its rows again** (`table`). A table
  that watches its scroll edges (idea-ui's plain variant with `scroll_x`,
  to draw frozen-column edges) wraps its scroller in a viewport-measuring
  view. That view was unstyled, so its automatic minimum size was its
  content: it grew to every row, the scroller inside had nothing to
  scroll, and the surface's bound cut the rows off. The view now passes
  the bound through (content-sized, shrinkable to 0), on web and native.

- **Linux virtualizer rows draw at their own slot** (`backend-linux`).
  Every row was framed at the list origin: the layout pass wrote a
  detached row root's Taffy frame at (0,0) as its `GtkFixed` transform,
  replacing the position the virtualizer gave it, so all rows overlapped
  the first. Rows now keep their slot through every layout pass.

- **A hot patch uses the running program's statics** (`build-runtime-server`,
  `build-web`, `backend-web`, `runtime-macros-parse`). A patch re-emits
  the edited crate, so it defined every `static` and `thread_local!` of
  that crate a second time: patched code wrote one copy while the code
  still running read the other — CrewForge's kiosk stored the report
  sign-in from a patched screen and its request headers, built by
  unpatched code, read "Not signed in". The patch's references to a
  writable static or thread-local the program already has now reach the
  program's storage (native: rewritten to GOT loads of the program's
  address and TLV descriptor; web: the definition becomes a `GOT.mem`
  import, and memory-relative addressing an `idealyst.static` import the
  page fills, import plan version 3). Only a static the program does not
  have gets storage of its own; an immutable static keeps a fresh copy,
  which `stylesheet!`'s cache key relies on. A static whose symbol name
  could match a different static of the program (a same-named sibling or
  an enclosing closure added ahead of it) refuses the patch, and editing,
  adding or removing a `static` or `thread_local!` inside a function body
  now rebuilds. A thread-local the patch only referenced also reads the
  program's slot instead of a fresh one, and a native patch no longer
  re-runs a constructor the program already ran (an `inventory` node
  pushed twice would make its list a cycle). The native tier also links again
  for a crate compiled in more than one codegen unit: the stub no longer
  redefines a function another unit of the patch defines (`duplicate
  symbol`). A page from before this change refuses a new patch and
  reloads. See
  [Statics are the running program's](docs/hot-reload.md#statics-are-the-running-programs).

- **AppShell's pinned sidebar no longer paints over the content**
  (`idea-ui-nav`). The panel is absolutely positioned at every width and
  was the last sibling, so with stacking left to tree order the pinned
  column covered the page: a page's shadow was cut off along the rail,
  and a page sliding back while the rail widened slid under it. The shell
  now stacks with `z_index`: pinned, the column sits under the content;
  as a drawer it sits over the scrim, over the content. The content
  always contains its subtree, so a sticky frozen table column inside the
  page no longer paints over the open drawer and its scrim. `pin_at =
  Breakpoint::Xs` (pinned at every width) now shows the panel and keeps
  the scrim inert; it used to offset the content for a column that stayed
  parked off-canvas.

- **Re-applying a gradient no longer crashes iOS** (`backend-ios-core`,
  `backend-apple-core`, `backend-macos`). Replacing a view's old
  `idealyst_gradient` sublayer removed it while walking the layer's live
  `sublayers` array, so the walk ran past the shrunk end and Core
  Animation aborted (`-[CALayerArray objectAtIndex:]`). A theme re-render
  that re-applied a gradient sheet hit it, and `idea-ui-docs` crashed at
  launch on iPad. Both Apple backends now share
  `backend_apple_core::sublayers::remove_named_sublayers`, which collects
  the matches before detaching them.
- **The selected Select row's label is readable on native** (`idea-ui`).
  The row set its solid-primary text color on the pressable, which only
  web's CSS cascade passes to the label; on iOS the label kept the plain
  text color, black on a black primary. Select, Autocomplete and the
  DatePicker footer rows now style their label text directly
  (`SelectOptionLabel`).
- **A Tooltip no longer moves its trigger** (`idea-ui`). The wrapper
  around the trigger hugged with `align_self: Center`, which overrides
  the parent's `align_items`: in a column the trigger was centred
  horizontally, and `Stack(align = StackAlign::Start)` could not pull it
  back. The wrapper now follows the parent's alignment, so the trigger
  sits exactly where it would without a Tooltip, and a hugging trigger
  (Button, Badge) still stays vertically centred in a stretched row.

- **iOS: screens in a navigator are laid out at their container's size**
  (`backend-ios-mobile`). A screen in a native view controller (stack
  pushes, tab and drawer screens, modals) was laid out at the window's
  height while UIKit held it at the controller's, so inside an app-level
  `safe_area` the bottom of every stack screen was clipped by the inset
  total. It is now laid out at the controller view's size and re-laid out
  when UIKit resizes that view (rotation, safe-area padding arriving after
  mount). Android already did this.

- **Hover and press styles, and `cursor`, work on Windows**
  (`backend-windows`, `host-win32`). `state hovered` / `state pressed`
  variants never lit on Windows (idea-ui buttons had no hover highlight or
  press feedback), and `cursor` was ignored. Hovered follows the same
  enter/leave rule as `on_hover`; a primary press marks every stateful node
  on the hit chain pressed until the release or a lost capture, as CSS
  `:active` does. The cursor comes from the nearest node on the hit chain
  that sets one; `Grab` / `Grabbing` fall back to the hand. `state focused`
  is still not driven on Windows.

- **A dev app the MCP can't see says why** (`robot-relay`, `mcp-server`,
  `idealyst-cli`). A relay that could not write its registration under
  `~/.idealyst/apps` (a root-owned `~/.idealyst`, say) discarded the error:
  the app served, `list_apps` never showed it, and `wait_for_app` ran its
  full timeout blaming the build. Failures are now kept as
  `RelayHandle::registration_errors()`, `idealyst dev` warns in the dev log
  naming the path, and the `wait_for_app` timeout tells "registered but never
  answered" from "nothing registered" — describing the apps directory as
  missing, uncreatable, unwritable or empty.

- **`idealyst run --macos` no longer requires a `bundle_id`** (`run-macos`).
  A dev run signs the `.app` whenever an Apple Development identity exists,
  and resolving the signature's bundle id demanded
  `[package.metadata.idealyst.app].bundle_id` — so an app without one failed
  outright on any Mac with a development certificate, though its Info.plist
  falls back to `com.example.<executable>`. Signing now resolves the id the
  same way, so the signature's `application-identifier` and the bundle's
  `CFBundleIdentifier` always agree.

- **Out-of-tree apps build for Windows and Linux against a local framework
  checkout** (`build-windows`, `build-linux`). Their wrappers never emitted
  the framework patch block the macOS / iOS wrappers do, so the app's own
  framework deps stayed on the registry while the wrapper used the checkout:
  two of every runtime crate ("expected `Element`, found `Element`").
- **A dev run no longer SIGKILLs an app whose SDK declares a restricted
  entitlement** (`run-macos`). Restricted `com.apple.developer.*` app
  entitlements are signed only with a provisioning profile
  (`IDEALYST_MACOS_PROVISIONING_PROFILE`), which is then embedded; without
  one they are left out with a warning.

- **A clip's audio reaches its `AudioStream` on macOS / iOS** (`video-decode`).
  `audio()` was always `None` on Apple targets: the `MTAudioProcessingTap`
  was switched off because creating it crashed (SIGBUS). The SDK packs its
  callback table to 4 bytes (`#pragma pack(4)`) and the Rust mirror did
  not, so MediaToolbox read a garbage `init` pointer. With the tap on, two
  more fixes make it match Windows and Linux: nothing is delivered while
  paused (AVPlayer keeps calling the tap with silence), and after a seek
  the old position's tail, the pre-roll silence and the crossfade chunk are
  dropped. `tests/clip_audio.rs` now runs on macOS too (on the main thread,
  pumping the run loop AVFoundation loads assets on).

- **`count_elements` ignored every criterion but `kind`** (`runtime-shared`,
  `runtime-vocabulary`). The Robot verb counted ALL elements when asked by
  `test_id`, `label` or `label_contains`, and an unknown `kind` counted
  everything too, while `idealyst mcp` advertised those criteria. It now
  uses the same criteria as `find_all_elements` (one of them, first
  present, in that order), and an unknown kind is an error.

- **Animations on Windows ran flat out and leaked memory** (`host-win32`).
  The scheduler ticked every `raf_loop` on every drain — and a tick
  schedules the reactive flush, a microtask whose wake is another drain —
  so any animation (a video, a camera preview, a spinner) ticked thousands
  of times a second, pinning a core; each of those microtasks also leaked
  the cancel handle `schedule_microtask` boxed and forgot. The SDK gallery
  grew to 10.8 GB in a few hours. Rafs now tick once per 16 ms frame
  pulse, and a microtask allocates no handle.

- **Overlays work on Windows** (`backend-windows`, `host-win32`).
  `create_portal` was a placeholder: an overlay, popover, menu or toast
  rendered inline where it was written and covered nothing. A portal is now
  a detached layout root laid out against the client area with the shared
  placement rules, painted over the page and hit-tested before it
  (wheel included); anchored portals sit next to their anchor through the
  shared placer (flip, align, clamp), placed on the turn after each layout
  or scroll and not painted until then; Escape calls the topmost
  overlay's `on_dismiss`; `release_portal` frees the subtree.

- **Android apps aborted once they had touched enough of the framework**
  (`runtime-tls` new; `runtime-world`, `runtime-shared`, `runtime-scene`,
  `runtime-vocabulary`, `backend-android-mobile`, `idea-theme`, `idea-ui`,
  `idealyst` and 18 client SDKs). Rust's Android target has no native
  thread-locals, so std gives every `thread_local!` static its own pthread
  key — `const`, destructor-free ones too — and bionic aborts the process
  past 128. The framework declares about 250; the robot-e2e demo aborted
  on its first real touch. Every framework thread-local is now declared
  with `runtime_tls::thread_local!`: std's off Android, and on Android a
  slot in one per-thread table (two keys in all). A test fails on a std
  `thread_local!` in any Android-linked crate. *Migration:* an SDK or app
  crate that declares its own thread-locals for Android should do the
  same (`runtime-tls = { … }`, `runtime_tls::thread_local! { … }`).

- **`idealyst test --web` could test code that was no longer the source**
  (`idealyst-cli`). The launched dev session resumed the last session's
  bundle and replayed its hot patches, and a patch only reaches code the
  page calls after it lands — the suite ran against an overlay the source
  had changed. The test session now sets `IDEALYST_DEV_NO_RESUME` and
  builds.

- **A Card sheet built from some variants no longer drops the built-ins**
  (`idea-ui`). `build_card_sheet(variants, tones)` registered only the
  variants passed, so an app that passed just its restyled `regular` lost
  `Flat` / `Outline` / `Elevated`, which then drew as the bare base style (a
  transparent box with a 1px border) with no warning. The four built-ins
  are always registered now; a passed variant with a built-in's key
  replaces that one. Debug builds warn once per key when a Card resolves a
  variant its sheet has no arm for.

- **`denoise` no longer forces the hybrid web build** (`denoise`, `random`).
  tract reaches getrandom 0.2, which has no default wasm backend; denoise
  enabled getrandom's `js` backend, which links wasm-bindgen, so every app
  using denoise built in hybrid mode. `random`'s new `getrandom-0-2` feature
  registers a getrandom 0.2 backend fed by web-glue entropy, and denoise
  uses it — its wasm32 graph now has no wasm-bindgen. Other SDKs whose
  dependencies need getrandom 0.2 on web enable the same feature (and name
  the crate: `use random as _;`).

- **The GPU backends kept a dropped shadow or gradient** (`render-wgpu`).
  A restyle that removed `shadow` or `background_gradient` kept painting
  the old one; both now clear.

- **`idealyst new --lib` scaffolds a library that builds on web**
  (`idealyst-cli`). The web leaf returned `web_sys::Node`, but
  `WebBackend`'s node is `web_glue::dom::Node`, so a fresh library failed
  to compile for wasm32 — and its `web-sys` dependency would have put every
  app using it into the hybrid (wasm-bindgen) build. It now builds on
  `web-glue`. A scaffold sourced from a framework path or git checkout also
  writes `.cargo/config.toml` with the `idealyst` registry, which the
  framework crates' own dependencies need — without it, a scaffold outside
  the framework tree failed with "registry index was not found".
- **Linux `video-decode` opens audio-only clips, and plays with no audio
  output.** The video appsink was always in the pipeline and waited forever
  for a first frame an audio-only clip never has; and on a box with no
  audio device (a container, CI) the `autoaudiosink` that couldn't open one
  stalled the clip, video included. The video chain is now built only for a
  clip with video, and the sound goes to a synced `fakesink` when no output
  opens.
- **`share` on Windows: a second share while the sheet is open says so**
  (`ShareError::Backend("a share sheet is already open")`) instead of
  Windows' "the share flow is not available"; the open sheet is untouched.
- **`media-writer` on Windows names a sharing violation** ("the output file
  is open in another program (a player?)") instead of the raw Windows text.
- **`screen-recorder` `ThisApp` on Windows records the app's window**, not
  a window the app owns above it (a private-layer popup, a tooltip).
- **A hot patch redirects only the functions that changed** (`build-web`,
  `dev-reload`). Every function of every re-emitted crate whose address the
  patch took got a jump-table entry — 32,195 for a one-line edit in a
  widely used CrewForge crate, ~1.6 s of a 3.6 s save in link, resolve,
  strip and the page's table install. Each patch's functions are now
  compared with the background seed's replay of the base sources (digests
  that replace every relocation by what it refers to), and only those that
  differ, or reach one by direct calls, are redirected; only the object
  files they need are linked. Any crate without a trusted baseline, or a
  result that cannot be verified, falls back to redirecting everything.
  Seeds also skip crates built only for the host. See `docs/hot-reload.md`.

- **Less fixed cost on every web rebuild** (`build-web`, `dev-reload`).
  The hot-patch base prep read cargo's whole module a second time and parsed
  its symbol tables serially; it now reads it once and pulls the tables on
  their own threads. Indexing the new base (~1 s on CrewForge) moved off the
  watch thread, so the next save no longer waits for it. Favicons are
  rendered into a cache that outlives the stage (the stage is cleared on
  every build, so icon-gen's cache never hit and every rebuild rasterized
  them again), and the cache file is no longer served from the bundle root.

- **A library crate's first hot patch no longer replays its dependents
  cold** (`build-web`, `build-runtime-server`, `dev-reload`). Only the app
  crate's replay cache was seeded after a base build, so the first patch
  of a widely used library replayed each of its dependents from cold
  (CrewForge: 30.5–35.0 s, then 3.6 s once warm). Every workspace crate is
  seeded now, in the background at the lowest CPU priority, a few at a
  time (`IDEALYST_HOTPATCH_SEED_JOBS`), and a patch carrying a seeded crate
  unchanged reuses its objects. A save comes first: seeds it needs are
  waited for, the rest are killed and resumed after it.

- **A hot patch rescans only the files a save moved** (`dev-overlay`,
  `dev-reload`). After each hot patch the dev loop rescanned every file of
  the crates the save edited, beside the compile (3.4 s for CrewForge's
  app crate). The scan now copies each file whose bytes match the
  session's previous scan of that crate, so the rescan after a rebuild
  gets the same saving.

- **A web rebuild no longer re-runs `cargo metadata` before the next save
  can start** (`dev-reload`). After every rebuild the watch thread
  re-resolved the watched package set, serially. It now does so only when
  a manifest moved — a watched package's `Cargo.toml`, or the workspace
  root's `Cargo.toml`, `Cargo.lock` or `.cargo/config.toml` (by
  modification time, since the root is not watched) — or the rebuild was
  forced.

- **`idealyst dev` says when Cargo.lock misses what its features pull in**
  (`dev-events`, `idealyst-cli`). The dev session's `--features
  idealyst/hot-reload,…,runtime-core/dev` are dependency features, which
  cargo never writes into the lock unless a feature of the app names them;
  every wasm build then re-resolved their packages from the registry
  (CrewForge: `Updating crates.io index` on every rebuild, ~1.7 s and a
  network round trip). The build's existing `cargo metadata` call now
  compares its resolve against the lock and warns once with the
  `[features] dev-session = […]` line that closes the gap, and `idealyst
  new` declares that feature. *Existing apps:* add the line the warning
  prints.

- **Cargo-config rustflags reach the web build, and
  `IDEALYST_WASM_RUSTFLAGS` sets flags for it alone** (`build-web`). The CLI
  hands cargo its flags as `CARGO_ENCODED_RUSTFLAGS`, which makes cargo
  ignore every other source, and it folded in only env `RUSTFLAGS`: a
  `[target.wasm32-unknown-unknown]` or `[build] rustflags` in
  `.cargo/config.toml` was silently dropped, and the only route was env
  `RUSTFLAGS`, which also lands on host builds (a cranelift flag for the
  server failed the wasm build). The base flags now follow cargo's own
  precedence, cfg tables included, and `IDEALYST_WASM_RUSTFLAGS` is appended
  to the web build only. See `docs/hot-reload.md`.

- **The full-stack server builds once per save** (`dev-reload`). Its
  watcher took the temp half of a temp-then-rename save (most editors,
  `sed -i`) as a change, started a full server cargo build with no saved
  path (`[server] changed:`), and built again when the real file arrived;
  a duplicate event built a third time. It now applies the bundle
  watcher's filters: scratch-only batches and repeated bytes are not saves.

- **The headless web client survives a stale profile lock, and says when
  it dies** (`idealyst-cli`). `idealyst dev`'s headless Chromium keeps its
  profile in the project; after the project volume moved to a new host,
  the profile's `SingletonLock` named the dead host, Chromium exited at
  once, and with its output sent to null the session never said why — hot
  patches built and were never applied. The CLI now clears the profile's
  `Singleton*` files before launching (it owns that per-port profile), keeps
  the browser's stderr in `.idealyst/headless-client-profile-<port>.log`,
  and logs the browser's last lines when it exits within 30 s of launch.

- **Editing a `#[server]` body no longer rebuilds the bundle in `idealyst
  dev`** (`runtime-macros-parse`, `dev-overlay`). The dev loop treated a
  `#[server]` fn as a body every dependent compiles (it is `async`), so
  each endpoint edit in a library crate rebuilt the wasm bundle and
  reloaded the page (about 14 s and the page state on CrewForge); in the
  app crate it built a hot patch. The client build compiles only the stub
  generated from the signature, so a save that moves only server code —
  a `#[server]`/`#[channel]`/`#[subscription]`/`#[sse]` body, or an item
  under `#[cfg(feature = "server")]` — now leaves the client alone, and
  only the server rebuilds and restarts. The macro is recognised when it
  is written `#[server::server]` or imported from the `server` crate.
  See `docs/hot-reload.md`.

- **`net` works on Linux and Windows apps** (`net`, `render-wgpu`). The
  desktop HTTP transport awaited async `reqwest` on the caller's executor,
  and reqwest's I/O needs a tokio reactor that no framework executor
  provides — every request from an app on the Linux or Windows backend
  (including `server` function calls) panicked with "there is no reactor
  running". Requests now run on one process-wide tokio runtime thread that
  `net` starts on first use, and any executor can await them; a cancel or a
  dropped request future aborts the exchange there and closes its
  connection. The wgpu renderer's private per-fetch tokio runtime for
  `http(s)://` images is gone. Pinned by `net/tests/foreign_executor.rs`
  on macOS, Linux and Windows.

- **Linux frees what a discarded subtree held** (`backend-linux`,
  `runtime-layout`). The GTK backend never implemented
  `Host::release_subtree`, and `release_portal` / virtualizer recycling
  only detached, so every swapped-out branch, removed row, popped screen,
  closed portal and scrolled-out list cell kept its widget, its Taffy
  node and its entries in every per-node table for the life of the app.
  One helper now clears all of them, and a released subtree is also
  taken out of its parent. `LayoutTree::live_node_count` is new (used by
  the regression test).
- **Linux: changing a list's data no longer panics** (`backend-linux`).
  The GTK virtualizer reloaded inside `virtualizer_data_changed`, which
  the framework calls with the backend borrowed; releasing a mounted row
  and realizing its replacement both re-borrow it, so the first data
  change on a `flat_list`/`virtualizer` with rows on screen panicked
  "already borrowed". The reload now runs from a high-priority idle, as
  web and iOS already defer theirs, before the next frame paints.
- **macOS: every bitmap `image()` aborted debug builds** (`backend-macos`).
  `CGImageForProposedRect:` was read back as an object pointer; objc2's
  debug message-type check aborted on the first PNG/JPEG. Now read as a
  `CGImageRef`.
- **`safe_area` padding follows the real insets on iOS**
  (`runtime-vocabulary`, `backend-ios-mobile`, `render-wgpu`). A
  container's safe-area padding was applied once, at mount, and iOS mounts
  from `viewDidLoad`, before the host view is in a window. A view outside a
  window reports zero insets, so `view(safe_area = …)` and
  `keyboard_avoiding_view(safe_area = …)` padded by nothing and an iPad
  header drew under the status bar. Every `safe_area` container (view,
  keyboard avoider, scroll view, `flat_list`) now re-applies whenever the
  insets change: the first real report, rotation, the status bar showing
  or hiding. `safe_area_insets()` is now a per-world signal that UIKit's
  `safeAreaInsetsDidChange` feeds, so author code reading it re-runs too.
  Before, it read a value from the old reactive core, which never
  re-fired in an app. It returns `ReadSignal<EdgeInsets>` (was the old
  core's `Signal`); `.get()` call sites are unchanged.
- **iOS: no abort from `contentSize` sent to a text field**
  (`backend-ios-mobile`). Releasing a `scroll_view` left its pointer in
  the set the post-layout `contentSize` sync walks. Once UIKit freed the
  scroll view, a new view allocated at the same address (an
  `IdealystTextField`) got `contentSize`, and the unrecognized selector
  aborted the app from inside `layoutSubviews`. Teardown now clears the
  pointer from every pointer-keyed table in one place, and the sync checks
  the class before it sends.
- **MCP `search_icons` accepts the family name for `set`** (`mcp-server`).
  `set = "lucide"` matched no pack (only `icons-lucide` did) and returned
  nothing. The crate name, title, import path or bare family now all
  match, an unknown pack is an error that lists the packs, and `qr-code`,
  `QR_CODE` and `qr code` all find `qr-code`.
- **MCP: a failed catalog rebuild reports the error, not the first
  warning** (`mcp-server`). The STALE reason dropped `warning:` lines
  but kept the rest of each warning block, which filled its four lines
  before the real error. Whole warning blocks (and ANSI colour) are now
  skipped, and a build that fails without printing an error (killed by a
  signal or the memory cap) reports its exit status.
- **`idealyst run ios --device` no longer launches the app under a
  debugger** (`run-ios`, `idealyst-cli`). The launch went through
  ios-deploy's `--justlaunch`, i.e. lldb; on an iPadOS 16.7.8 iPad the
  app died ~0.1 s after the run printed `installed + launched` (SIGTRAP in
  `lldb_image_notifier`, a breakpoint lldb left behind when it detached).
  ios-deploy now only installs. On iOS 17 and later the app is launched
  with `xcrun devicectl device process launch` (no debugger); below 17
  Apple's tools have no debugger-free launch, so the run prints
  `installed — open the app on the device` instead of claiming a launch.
  The target device, its iOS version and the launch plan are printed
  before the build, and with several devices connected the others are
  listed with the `--udid` flag that picks one. Offline (paired but
  unreachable) devices are no longer picked implicitly.
- **`idealyst run ios` / `idealyst dev --ios` say which simulator they
  will use before building** (`run-ios`, `idealyst-cli`). With an iPhone
  and an iPad both booted the run silently installed onto whichever
  `simctl` listed first. The chosen simulator (name, UDID, iOS version)
  is now printed up front, and when it was picked implicitly the other
  booted simulators are listed with `--simulator <NAME|UDID>`. `run ios
  --udid <UDID>` now picks a simulator too when `--device` is absent.
  A mistyped `--simulator` now fails before the build instead of after.
- **iOS no longer drops fast taps on a button that just appeared or is
  animating** (`backend-ios-mobile`, `backend-ios-core`). Two causes,
  both reproduced in the simulator with real HID taps on a pin-pad
  shaped screen (a backspace tapped 50–300 ms after the digit that
  enabled it never fired; it took 300–500 ms). (1) Every Pressable and
  Link refused taps for 0.35 s after its view was created — a guard
  against a mount-time "phantom" tap — so any button REBUILT by a press
  (a Button whose live `disabled`/`loading` flips) ignored the next tap.
  The guard now refuses only a touch that began before the control
  existed, which a person cannot do. (2) Stylesheet and presence
  transitions ran without `AllowUserInteraction`, so UIKit made a view
  untouchable for the length of its transition (Button's 200 ms opacity
  one included). Every UIView animation now shares one options mask
  (`backend_ios_core::uiview_animation`) that keeps views touchable, as
  CSS transitions and the existing transform transitions already did.
  After both, the same backspace registers 50 ms after the digit.

- **`Select` and `Autocomplete` follow options that change after mount**
  (`idea-ui`). `options` was read once when the component was built, so
  rows loaded later never appeared: an Autocomplete fed by a search kept
  its mount-time (often empty) menu, and a Select whose value's option
  loaded late never showed its label. `options` is now reactive. Pass a
  `Signal<Vec<SelectOption>>` (the signal itself, not `opts.get()`, which
  is read once like any prop) and new rows show in the trigger label, the
  Autocomplete input's label, and the menu, even while it is open.
  Autocomplete rows now identify their option by id, so a row kept across
  a list change commits its own option. `SelectOption` gains `PartialEq`
  so it can live in a signal. **Breaking for struct-literal callers:**
  `SelectProps::options` / `AutocompleteProps::options` are now
  `Reactive<Vec<SelectOption>>`; write `options: vec![…].into()`. `ui!`
  call sites are unchanged. (CrewForge report 2026-10-13. The report's
  remote-search asks — no client-side filter, an `on_query` hook,
  `loading`, free text — are features, not part of this fix.)
- **`camera`: `Front` / `Back` that can't be satisfied is `NoCamera` on
  web and desktop Linux too.** The contract on `CameraFacing` says so, and
  iOS/macOS/Android honoured it, but web sent `facingMode` as a
  preference (the browser fell back to whatever camera existed) and Linux
  ignored facing. On a one-camera laptop `open(back())` silently opened
  the webcam, so a front/back switch did nothing. A camera that reports
  no facing (a desktop webcam) now counts as user-facing everywhere:
  `Front` and `Default` open it, `Back` is `NoCamera`.

- **A `Table`'s bottom edge is no longer a double line** (`idea-ui`,
  `table`). Every cell drew a 1px row divider, the last row's included,
  and the table frame drew its own 1px border right under it, so the
  bottom read 2px against 1px everywhere else; a `TableFooter` totals row
  doubled the same way. The row that renders last (the footer's, when
  there is one, wherever it is written) now drops its divider, through
  a new `divider` axis on `TableHeadCell` / `TableBodyCell`, so the
  cells still premint. A table with a `footer_slot` keeps the divider,
  because there it separates the rows from the slot. New table SDK
  helper `visit_last_rendered_row`. Apps that zeroed the last row's
  `border_bottom_width` by hand to work around this can drop that code.

- **A component's props are documented from its own props struct, not
  a same-named one elsewhere** (`mcp-catalog`, `mcp-server`, docs-app).
  A param names its props struct by bare ident, and the catalog joined it
  to the first struct with that name in link order; CrewForge has 151
  components whose props struct shares its name with another (two
  `BlockerRowProps`), and those were documented with the other struct's
  fields. The join now takes the struct registered nearest the component
  (`mcp_catalog::nearest_schema`).
- **The dependency catalog includes SDKs reached through a target-gated
  dependency that applies to the host** (`idealyst-cli`: `catalog-json`,
  `--deps-only`, `idealyst mcp`). Every `[target.'cfg(…)'.dependencies]`
  edge was skipped as if it were for another target, so an SDK an app
  depends on under `cfg(not(target_os = "linux"))` was never force-linked
  on a Mac, and what it registers itself (the `permissions` SDK's recipe)
  was missing. The dependency walk now resolves for the host and follows
  the gated edges that apply there.

- **Every generated wrapper builds the app's own lock and stops piling
  up generations on disk** (`build-ios`, `build-android`, `build-macos`,
  `build-linux`, `build-windows`, `build-terminal`, `build-sim`, `build-ssr`;
  also `idealyst-cli`). The generated wrapper deleted its `Cargo.lock` on every run, so every
  `idealyst dev` / `build` / `run` re-resolved against the registry: the
  wrapper built the newest releases rather than what the app locked, and each
  framework release became a fresh generation of every crate above it, beside
  the old one, times two for `dev` on/off (CrewForge: 25 framework crates at
  two versions in one iOS wrapper target, 4.2 GB reclaimed by an outside GC).
  Now the wrapper's lock is seeded from the app's and re-seeded only when the
  app's lock content changes (or something else rewrote the wrapper's), so a
  run with nothing changed does no resolution at all; generated files are
  written only when their content changes (an identical rewrite of
  `src/lib.rs` re-archived the ~1 GB debug staticlib every run); and after each
  build the wrapper's private target dir is pruned to exactly the units the
  current dev and non-dev builds use. A wrapper requirement is never lowered
  below the CLI's own version within one major (the template calls API that
  exists only from there — e.g. `deliver_inbound_link`, backend-ios-mobile
  1.14), so an app lock behind the CLI gets that one crate bumped in the
  wrapper instead of a wrapper that fails to compile. Every wrapper now
  builds into its own `target/` (`<wrapper>/target`; SSR's premint posture
  in `<wrapper>/target-premint`) instead of the project's — the Android,
  macOS, terminal, sim and SSR wrappers used the project's shared target,
  Windows a `<target>/win32` bucket — so the first build of each after
  upgrading compiles from scratch once. The shared dir bought little: for
  `examples/inspector` on macOS, building the wrapper into a target the
  project's own `cargo build` had just filled reused 39 of 222 units (all
  third-party; path crates hash against their own workspace root, and the
  workspace's `[profile.dev]` does not apply inside the wrapper), 17.8 s
  against 32.4 s cold — once per graph change — while it ruled out both the
  seeded lock and the prune. A no-op rebuild takes 0.4 s and the target
  stays at 1.93 GB. `docs/registry.md` "Generated wrappers".

- **CLI-run builds prune exactly what they superseded** (`build-ios`
  `target_gc`, `build-web`, `dev-events`, `idealyst-cli`). Cargo never
  deletes a unit it stopped using, so every framework release, `cargo
  update` or feature change left the previous generation in the web build's
  `idealyst-web-<key>`, the dev server's `idealyst-dev-server` and the MCP
  catalog's `idealyst-mcp` (CrewForge: 12 and 19 dead incremental caches for
  one crate, ~10 GB per dir; 174 caches / 33 GB in one catalog sidecar).
  Every build the CLI runs now records the units it consists of, under the
  app's (or server's, or extractor's) own name, and prunes the dir to the
  union of the recorded builds — exact where "keep the newest N" deleted a
  sibling app's live units or kept superseded ones. A record not refreshed
  for 30 days stops counting in these shared dirs; an app whose web config
  moves off a dir another app still uses drops its record there. Only the
  hot-patch replay's `incremental-hotpatch/` (written outside cargo) is
  still trimmed by recency. `idealyst clean --stale` prunes recorded dirs —
  now including the wrappers' private targets — by their records, and falls
  back to keep-newest only for dirs a CLI from before the records built.
  `dev-events`' `CargoSummary` gains `unit_messages`. `--shared-target`
  server builds are never pruned. `docs/hot-reload.md` "Builds trim their
  own superseded output".

- **Registry projects pin each framework crate at its own version**
  (`build-ios`, `idealyst-cli`). A registry-sourced project's dependencies
  were written with ONE version for every framework crate: a fresh
  `idealyst new --lib` wrote `backend-web = "1.5"` (it is on 2.x), and the
  wrappers for an existing project copied runtime-core's `1.11` onto
  `runtime-world` (at 1.8) — neither resolves. `FrameworkSource::Registry`
  now carries a per-crate table: each crate the app's graph already resolved
  is pinned to that version, and everything else to its entry in the
  framework's `[workspace.dependencies]` as of the CLI's build. The
  `IDEALYST_REGISTRY_VERSION` override (one number for every crate) is gone.

- **`RustUnderlineSpan` is in the APK** (`run-android`). The backend's Kotlin
  runtime was a hand-kept `include_str!` list in `run-android`, and
  `RustUnderlineSpan.kt` (which `text`'s underline drawing loads with
  `find_class`) was never added to it. `run-android` now compiles the
  `runtime/kotlin` tree of the `backend-android-mobile` the app resolves, so
  every file is included and the Kotlin always matches the app's backend
  version rather than the commit the CLI was built from.

- **Linux `text_area` reports edits** (`backend-linux`). It connected
  nothing to its `GtkTextBuffer`: `on_change` never fired, so the app never
  saw typed text; a controlled `value` never reached the widget
  (`update_text_area_value` was the no-op default); `on_key_down` was
  dropped; `wrap` was ignored; and its `Ref<TextAreaHandle>` (and
  `autofocus`) did nothing. All are wired now, with the same echo guard
  the entry uses, so a programmatic write is not reported as an edit.
  Linux `toggle` / `slider` also follow their controlled `value` now (both
  `update_*_value` were missing), and a slider's keyboard step is the
  author's `step` (or 1% of the range) instead of a fixed `1.0`.

- **`image()` loads on Android** (`backend-android-mobile`, new
  `backend-image-source`). The Android image view ignored `src`: no
  `asset://`, `data:` URI or network load, no SVG, a 0×0 box when unsized,
  and `on_load` / `on_error` never fired. It now loads embedded assets,
  `data:` URIs and `http(s)://` URLs (fetched off the UI thread), decodes
  bitmaps with `BitmapFactory` and SVG with resvg (re-rasterized at the
  displayed size), measures at the natural size, and fires `on_load` /
  `on_error` like iOS and macOS. The `data:` URI + SVG decoding moved from
  `backend-apple-core::image_source` into the platform-neutral
  `backend-image-source` crate, shared by iOS, macOS and Android
  (`backend-apple-core::image_source` keeps only the CoreGraphics glue).
  Remote images on Android need the app's `android.permission.INTERNET`.
- **Android popovers and menus place like every other backend**
  (`backend-android-mobile`). An `anchored_overlay` was a `PopupWindow`
  placed once with an unmeasured (0×0) size: a menu opened near the bottom
  ran off the screen instead of flipping above its trigger, nothing was
  clamped to the screen edges, `Center`/`End` alignment was off, and it
  never moved when its content resized or its anchor scrolled. It is now
  the same in-window overlay modals use, placed through the shared
  `AnchoredPlacer` on every layout pass and every frame while open. A
  `Ref<ViewHandle>` / `Ref<PressableHandle>` can now anchor one on Android
  (their `rect()` was a zero rect), and `rect()` reports viewport dp like
  the other backends (it was screen pixels).

- **A fitted `virtual_grid` on macOS keeps its last row under legacy
  scrollers** (`backend-macos`, `runtime-layout`). A grid styled to fit its
  rows (`flex_grow: 0` + `flex_basis: auto`) was measured as if scrollers
  never take room. With "Show scroll bars: Always" (or a mouse attached
  under "Automatic") the horizontal scroller took 17pt from the clip view,
  so the 120pt of rows sat in a 103pt clip and the grid scrolled
  vertically: the web bug fixed for the browser, back on macOS. The grid
  now measures with the legacy scroller's width while its style is legacy
  and re-measures when the preference changes
  (`NSPreferredScrollerStyleDidChangeNotification`). New:
  `runtime_layout::grid_intrinsic_measure_live`, which reads the gutter on
  every measure.

- **A `signal_class` style keeps its sheet's breakpoint, container and
  state blocks on web** (`runtime-vocabulary`). Web's fast path for
  `signal_class` minted one class per value from the base and variants
  alone, so with `base { min_height: 44 }` and
  `breakpoint sm { min_height: 0 }` the element measured 44px at every
  width, whatever value the signal held, and its hover and press
  styling never applied. A sheet that declares any of those blocks now
  takes the per-node path, which emits each layer as its own rule. A
  sheet without them keeps the fast path. Reactive `stylesheet!`
  styles never went through `signal_class`. Their side of the CrewForge
  report (a chip losing its `sm` arm when hovered or pressed) was fixed
  by the layer-order change above, and a browser test now covers a
  variant flip too. See `docs/styling.md#layer-order`.
- **An icon no longer sits about 2px low in a plain view** (`css`,
  `backend-web`, `backend-ssr`, `backend-email`). The web `<svg>` was `display:
  inline-block; vertical-align: middle`, which only worked while every
  view was a flex box. Inside a view whose sheet names no flex property
  (a CSS block), the icon sat on a line box: the view grew to the
  inherited line-height and the glyph was pushed down inside it. The icon
  is now `display: block` (`css::ICON_STYLE`; `ICON_INLINE_STYLE` remains
  as a deprecated alias), a box the size of its glyph, as on the native
  backends. Icons in flex rows are unchanged, since flex already made
  them blocks. SSR and SSG pages emit the same style, and so does the
  email backend, whose views are always plain `<div>`s and which still
  emitted the old inline style.
- **A `Field`'s live `error` shows in the Danger tone** (`idea-ui`). With
  `error = rx!(err.get())` starting at `None`, the help line's tone was
  chosen once when the Field was built ("default", the muted help grey),
  so the first validation error appeared in grey while only the border
  turned red. The help line now follows the same live tone as the border
  when `tone` or `error` is live, both into and out of the error.
- **`Switch`, `Checkbox` and `Radio` keep their size in a squeezed row**
  (`idea-theme`, `idea-ui`). Beside long wrapping text in a narrow row
  (`Stack(axis = Row) { Switch(..) Typography(..) }` in a 260px pane) the
  browser shrank the Switch track to its padding plus thumb (22px instead
  of 38) while the thumb's slide stayed 16px, so the thumb came off the
  track. The Checkbox box and the Radio ring shrank the same way. The
  track, the thumb, the box and the ring now never shrink
  (`flex_shrink: 0`); the text wraps instead.
- **Canvas layer fixes** (`canvas-native`, `canvas-vello`). The CPU
  renderers honour `src_crop` (they drew the whole frame), and a fractional
  crop is no longer snapped to whole pixels on Android. On the GPU, the
  rounded-corner mask of a `Fit::Contain` layer follows the drawn,
  letterboxed rect rather than the whole layer rect. On Android a layer's
  border fades with its `opacity`, as on web and vello. On Apple a
  translucent texture is read as straight alpha, so it no longer draws
  too bright.
- **A web `graphics` canvas takes the size its style gives it** (`css`,
  `backend-web`). Its fill-the-parent default was an inline
  `width:100%;height:100%`, which beats any class rule, so a
  `.with_style` size was ignored (a `QrCode` drew full-width at 2:1). The
  default is now a zero-specificity sheet rule,
  `css::GRAPHICS_FILL_RESET`; an unstyled canvas still fills its parent.
- **The layout grows back after the soft keyboard closes on iOS**
  (`backend-ios-mobile`). When a flush removed the focused text input,
  UIKit posted the keyboard's closing frame while the backend was
  borrowed, and the event was dropped, so every later screen stayed
  short by the keyboard's height until restart. A keyboard frame is now
  kept until it can be applied: at once when the backend is free,
  otherwise on the next layout pass, which also applies any waiting
  frame before measuring the viewport.
- **A keyed `for` row whose key changes stays in its position**
  (`runtime-scene`). A list spliced into its parent remembered where it
  started at mount, so once an earlier sibling region (another keyed
  list, a branch) changed how many nodes it held, a row remounted under
  a new key landed one position too high or too low until a full
  rebuild. Each spliced region's start is now worked out from the live
  node counts before it, every time it splices.
- **A spliced keyed list releases the rows it removes**
  (`runtime-scene`). Removed rows were detached but never passed to
  `Host::release_subtree`, so on iOS each kept its `UIView` and layout
  node alive. The anchored keyed list and both `when` paths already
  released theirs.
- **Camera frames follow the screen's rotation on iOS and Android**
  (`camera`). iOS pinned the capture to portrait when the session
  opened, and Android rotated only by the sensor's mounting angle, so
  the preview and the RGBA frames from `MediaStream::latest` came out
  90° off in landscape (180° upside down on Android). Both now follow
  the interface/display rotation and re-apply on rotation. Frames stay
  unmirrored on both cameras, as on web.
- **iOS SDKs declare the frameworks they link** (`connectivity`,
  `biometrics`, `file-picker`, `location`, `media-stream`,
  `media-writer`, `permissions`, `video`, `run-ios`). Xcode drops a
  staticlib's `#[link(kind = "framework")]`, so `connectivity` failed to
  link on a device (`_nw_path_monitor_create` undefined) and seven other
  SDKs linked only by luck. Each now lists its frameworks under
  `[package.metadata.idealyst.ios]`, and the iOS base set gains CoreText
  and CoreFoundation, which the backend itself links. A test in
  `run-ios` scans every SDK and framework crate and fails on a link
  that nothing declares.
- **`idealyst run ios --device` fails when the launch fails**
  (`run-ios`, `idealyst-cli`). It reported "installed + launched" and
  exited 0 whenever the install succeeded, even when ios-deploy's lldb
  said the app could not launch. It now reads the launch result, exits
  non-zero, and for an untrusted developer profile says to trust it in
  Settings → General → VPN & Device Management.
- **The iOS simulator app runs full-size on iPad** (`run-ios`). The
  simulator Info.plist had no `UIDeviceFamily`, so an iPad simulator ran
  the app in iPhone compatibility mode. The simulator and device builds
  now take the device family (`[1, 2]`) from one constant. With no
  simulator booted, the CLI now boots an iPhone on the newest runtime
  rather than the oldest.
- **`backend-apple-core`'s frame-pacing trace no longer panics without
  AppKit**. It looked up `NSScreen` with `class!`, which panics when
  AppKit is not linked, as in `backend-ios-mobile`'s host test binary;
  it now skips the trace, and does nothing off the main thread, as its
  docs already said.

- **Racing publishes from one process lost a download** (`ota-publish`).
  The `aws` CLI's scratch files were named from the process id and the
  clock, and macOS's clock has microsecond resolution: two publishes got the
  same name and one deleted the other's file mid-read. Named with a counter
  now.

- **An unknown tone or variant in a host function's argument no longer stops
  the bundle** (`runtime-vocabulary`). A value crossing by key (`ToneRef`,
  `VariantRef`, …) that the app has no key for, passed to a `#[host_fn]` (as
  idea-ui's `push_standard_toast` takes a tone), failed to decode, which
  traps the call and stopped every remote component the bundle served. As
  plain data (a host function's argument, a signal's value, a callback's
  argument) it now becomes the type's default, with a warning naming the
  key. As an app component's prop it still fails in the remote component's
  place, naming the key.
- **Publishing with several people at once** (`ota-publish`): a publish
  gave up after 5 index conflicts; with several publishing together the last
  can lose more. It now retries up to 16 times with a jittered pause.
  Verified against MinIO: eight racing publishes all land (`tests/s3.rs`,
  `docs/ota.md` "Testing against S3").
- **Precomputed OTA answers recover after an older CLI writes the index**
  (`ota-publish`). `ota-publish` 0.1 rewrites `index.json` without its
  `generation`, so the next write counted up from 0 and every answer it
  made was refused as older than the stored one: apps of registered
  builds, which read their answer first, kept a stale one for good. A
  write that finds generation 0 now continues past the newest stored
  answer, and `idealyst ota resolve` does the same before rewriting.
  The older CLI still drops pins and kill switches and rewrites no answer,
  so `docs/ota.md` now says to upgrade every CLI that publishes to a
  location before registering builds there, and how to recover.
- **`ota-resolver` checks the manifest id before reading** (`ota-resolver`,
  `ota-index`). The id named a file (`manifests/<id>.json`) unchecked, so
  on a directory location an id with `../` read outside it. An id that
  isn't 64 lowercase hex characters (`ota_index::is_manifest_id`, the form
  `Provides::id()` gives) now gets `400` before anything is read. The
  resolver also caches only the manifests the location stores: every
  manifest posted was kept in memory for good, so a client posting many
  distinct ones grew it without bound. With reports off, or past
  `OTA_RESOLVE_MAX_REPORTED`, an app now sends its manifest again on its
  next check.
- **The OTA tests that need S3 or the demo's MinIO show as ignored**
  (`ota-publish`, `ota-demo`). They returned early and reported as passed
  when their environment wasn't set. They're `#[ignore]`d now, and run
  with `-- --ignored` (`docs/ota.md`, "Testing against S3").

- **The local timezone is right on every native backend**
  (`runtime-shared`, new `zone-offset` crate). `runtime_core::time::
  local_offset_minutes()` was `0` (UTC) on Android, Linux, Windows,
  terminal, CPU, Roku and the GPU hosts, so idea-ui's `CivilDate::today()`
  / `CivilDateTime::now()` — the calendar's "today", a date picker's
  `min = today` — gave the UTC date there. The default native wall clock
  (`SystemWallClockSource`, which every non-web backend installs at
  mount) now reads the OS zone database through `zone-offset` (libc
  `localtime_r` on unix, `SystemTimeToTzSpecificLocalTimeEx` on Windows),
  DST-correct per call. macOS and iOS drop their own `NSTimeZone` sources
  for the same shared one; web keeps its `js Date` source. The `datetime`
  SDK uses the same crate, so `datetime::local_offset()` and core agree.
  The GPU hosts' simulator status-bar clock also applies the offset now
  (it showed UTC on every platform).

- **A right-click menu no longer closes the instant it opens on web**
  (`backend-web`). Since `Dismiss` backdrops answer right-clicks (above),
  every menu opened from a secondary press dismissed itself: the press's
  `pointerdown` opened the menu, the browser hit-tested the same click's
  `contextmenu` onto the menu's new outside-click catcher, and that
  element — which had heard no `pointerdown` — synthesized a second
  Secondary `Began` for it (the path meant for browsers that withhold the
  `pointerdown`). Whether a press was already delivered is now tracked
  for the page rather than per element, so one press is one `Began`
  wherever its `contextmenu` lands. The same change stops a row's note
  from outliving its press and eating the row's next pointerdown-less
  Ctrl-click.

- **A release web build's memory no longer grows with the core count**
  (`wasm-split-cli`, `build-web`, `idealyst-cli`). wasm-split built every
  split module at once, one per core, and each one starts from a full
  parse of the module. On CrewForge (17 split points, an 80 MB module)
  that peaked at 12.3 GB on 14 cores, and the CLI's cap aborted the build
  after cargo had finished. The splitter now builds at most 4 at a time,
  and fewer when the cap is lower: 5.5 GB on the same module, and 3.5 GB
  with one worker. More than 4 workers was slower as well as larger.
  `Splitter::with_emit_workers` and `BuildOptions::memory_budget_mb` are
  new; `build_web::split_emit_workers` picks the count.

- **A release web build needs a third less memory and half the time**
  (`wasm-split-cli`, `build-web`). On CrewForge the peak went from
  5.0 GB to 3.7 GB, and a cold `idealyst build --web --release` from
  306 s to 197 s. The bundle is byte-identical. Three changes:
  - Each lazy module and the shared chunk is now built from a copy of
    the module that holds only its own function bodies, so it no longer
    parses the whole program. If a body it needed was left out, that
    module is rebuilt from the full parse and a `[wasm-split]` line says
    so. The rustc module the call graph is read from is parsed the same
    way, since only the relocations are needed from it. On CrewForge the
    split fell from 4.6 GB / 35 s to 3.5 GB / 10 s, and adding workers no
    longer adds a whole program each.
  - Release builds carry no DWARF (`debug = 0`; it was `"limited"`), and
    the split path no longer passes wasm-bindgen `--keep-debug`. The
    splitter never read DWARF, and the neutralize pass had been
    dropping it. It was 146 MB of CrewForge's 232 MB rustc module.
    Without it wasm-bindgen went from 2.5 GB / 7.4 s to 1.5 GB / 1.5 s,
    and cargo from 167 s to 85 s.
  - Split output is deterministic. A lazy module's data and table
    segments followed hash order, so two builds of the same input
    shipped different bytes and different content hashes.

- **The splitter is our own, and a release web build's tail is less than
  half** (`wasm-carve`, `build-web`, `idealyst-cli`, `dev-reload`). The
  post-link splitter is now `wasm-carve`, replacing Dioxus's walrus-based
  `wasm-split-cli` (removed, with `wasm-used`). It computes the same
  partition from the rustc module's relocations and the bindgened
  module's call operands, and builds every output by copying byte ranges
  instead of parsing the program into walrus IR once per output. The
  command-export neutralize pass is byte-level too, and leaves the file
  untouched on wasm-bindgen 0.2.128, which emits no such wrappers.
  wasm-opt and brotli now run on up to 6 files at once, largest first.
  On CrewForge (17 split points): the split 9.5 s / 3.1 GB → 1.5 s /
  0.34 GB, neutralize 1.3 s / 1.4 GB → 0.04 s, everything after cargo
  77.6 s → 35.6 s, and the whole build's peak 3.7 GB → 1.55 GB, which is
  now wasm-bindgen's own. The shipped bundle is within 0.01% of the old
  splitter's per file after wasm-opt. `--data-prune` behaves as before.
  `BuildOptions::memory_budget_mb` (and its `dev-reload` twin) and
  `build_web::split_emit_workers` are gone: they sized the old
  splitter's worker pool, and the new one's peak does not depend on it.

- **Lazy modules no longer ship a second copy of main's data**
  (`wasm-carve`). Every split module and the shared chunk re-wrote its
  own data symbols (strings, constants, tables) into memory on load —
  bytes main had already shipped and initialized. They now carry data
  only under `--data-prune`, the one case where main's copy was zeroed
  and has to be put back. On CrewForge the lazy side of the bundle went
  from 4.11 MB to 3.17 MB brotli'd (−23%; the whole bundle 6.05 MB →
  5.11 MB), the PDF area's module from 1.03 MB to 352 KB. Main is
  unchanged.

- **Drawing a chart no longer ships a font parser** (`canvas-core`,
  `canvas-native`). canvas-native's renderers outlined PDF glyph runs with
  skrifa inside the same function that draws every canvas op, so any app
  drawing a canvas — a chart — carried skrifa and read-fonts (~400 KB of
  wasm) in its main bundle. The outliner now lives in canvas-core
  (`canvas_core::expand_glyph_run`) and is linked through `FontResource`:
  creating one (`FontResource::new`, or deserializing a scene) installs it.
  An app that makes no font doesn't ship it; one whose glyph runs come from
  a lazy component (a PDF viewer) ships it in that component's module. On
  CrewForge the main bundle went from 1.25 MB to 1.14 MB brotli'd.
  `canvas-native` no longer depends on skrifa. A `FontResource` built with
  a struct literal (its fields are public) bypasses the install: its text
  doesn't draw on the CPU renderers, with a one-time warning.

- **Pruning never zeroes a live byte** (`wasm-carve`). Data symbols
  overlap — a constant nested inside a larger one — and pruning zeroed a
  dead symbol's whole range, live bytes inside it included: 317 KB of
  them on CrewForge, and on the website the `@font-face` URL table, so
  every custom font failed to load. Only bytes no live symbol covers are
  zeroed now, and a lazy module restores only those, never a live byte
  main may already have written. This affected every `--data-prune` build
  before this release.

- **Changing `--no-data-prune` or `--no-split` rebuilds the bundle**
  (`build-web`). With the app's wasm unchanged since the last build, the
  post-link passes were skipped and the previous bundle restaged, so
  toggling either flag silently did nothing. The skip now also requires
  the same pass options.

- **The memory cap fits the machine for web builds, and names the stage
  it stopped** (`idealyst-cli`). `build --web`, `run`, `docs` and `dev`
  with a web target raise the cap to half of the machine's memory,
  never below 4096 MB. "The machine's memory" is the cgroup limit when
  one is lower than physical RAM, as it usually is in a container. The
  hot-patch raise's fixed 8192 MB ceiling is gone. The abort message now
  says which stage was running (`memory cap exceeded during
  web/wasm-split: …`). `idealyst build --web` ends with each stage's
  peak RSS (`[build web] peak RSS by stage: wasm-split 5.1 GB · …`), and
  a child process's peak when that stage's subprocess set one.
  `IDEALYST_MEMORY_LIMIT_MB` still wins when set.

- **A freed effect never runs again in the same flush** (`runtime-world`).
  A structural driver freed during a flush — an `if` / `match` region
  re-keyed by a control inside it — let its subtree's already-queued
  effects run against freed signals and crash with
  `idealyst[stale-signal-handle]`. `free_effect` now drops the effect's
  body (and everything it captures) at free time instead of when the
  flush releases its queued reference; an effect that frees itself
  mid-run releases its body as soon as that run returns.
- **A second `install_tokens` no longer drops the first.** Pending
  installs before one flush merge by name (later value wins, first
  position kept), and the SSR and email backends now merge across
  flushes too, matching the web backend's `:root` `setProperty`.
- **`on_layout` writes commit on their own.** A signal set inside
  `ViewHandle::on_layout` waited for an unrelated event to flush it on
  web, macOS, iOS and Android; every backend now schedules the flush
  after delivering layout callbacks.
- **`idea-ui`: `Chip`'s documented `size` prop now sizes the pill**
  (Sm/Md/Lg; Md unchanged), and a lit chip's label carries its tone
  colour on native backends.
- **`stylesheet!` no longer warns that its `<ThemeType>` import is unused**
  when no block reads the theme binding.
- **Zero-argument `#[server]` functions accept `[]`** as well as `null`
  (single calls, batches, and stream open args). The Rust client still
  sends `null`, so mixed versions keep working.
- **Lint precision:** `prefer-ui-macro` no longer flags third-party
  builder constructors (`Pool::builder()`, `reqwest::Client::builder()`),
  and `prefer-keyed-list` no longer flags `Option::map(|x| ui!{…})` —
  only a `.map` over a visible iterator or a `.collect()`ed one.
- **Docs:** the `idiomatic-components` guide's test example ran against
  element types that no longer exist; it is rewritten and lives as a real
  test (`idea-ui/tests/guide_test_example.rs`). The reactivity guide said
  `on_cleanup` outside an effect is a no-op; it panics. The guides no
  longer teach `ui! { … }.into_element()`.

- **Completed prop values bring their `use`.** Accepting
  `typography_kind::Body` inserted the value and nothing else; the file
  stopped compiling — and with it the catalog build, which compiles that
  file. `ValueEntry::via` is now the `use` path call sites reach a value
  through (`"idea_ui::tone"`; brace form
  `"idea_ui::components::{card::variant}"` for a two-segment spelling),
  the catalog precomputes `spelled` + `import`, `list_values` returns
  both, and the extension adds the `use` via an additional edit when
  the file has no `use`/glob/`mod` that already brings the module in
  (`crate::…` inside the defining crate; enum variants import
  `module::Type`). idea-theme and idea-ui now declare `mcp-catalog`
  under their `catalog` feature so their published manifests carry the
  catalog version their annotations are written for, instead of
  reaching it through runtime-core's floors.

- **The extension warms every file on open, and a library crate is
  its own catalog.** A file in a library member used to route to the
  merged every-member catalog, which the extension refused to start on
  open (in the framework repo it would wrap 73 examples) — so nothing
  happened until a completion inside `ui!`. A framework-dependent
  library crate is now handed to `catalog-json` as itself (its wrapper
  links the library plus its own dependencies, the lightest catalog
  usable from inside it) and warms on open; a crate with no framework
  dependency, or a file outside any crate, never spawns the CLI.

- **The catalog wrapper's `Cargo.lock` follows the project's.** The
  wrapper is its own cargo package; a `cargo update` in the project
  never reached its lock, so the catalog silently linked whatever the
  wrapper first resolved (crewforge: mcp-catalog 1.5.8 while the
  workspace built 1.7.0 — no values, no snippets, no error). The nearest
  `Cargo.lock` above the anchor project is copied in whenever it is
  newer than the wrapper's.

- **`idealyst catalog-json` accepts a workspace root, and the VS Code
  extension resolves its catalog per file.** The command called the
  single-project wrapper generator directly, so pointed at a cargo
  workspace it failed to parse the root as a project — while the
  extension's own gate read only the workspace root's `Cargo.toml` and
  returned nothing, silently, in every monorepo (apps under `crates/`).
  Together that meant no tag/prop/token completion at all in real
  projects. `catalog-json` now expands a workspace root through the same
  `resolve_project_roots` as `idealyst mcp`; the extension walks up from
  the edited file to the nearest crate with `[package.metadata.idealyst]`
  (warmed on open), falling back to the merged workspace catalog for a
  shared-library member (built lazily, on a completion attempt). CLI
  output and load failures now go to an `Idealyst` output channel.

- **Catalog wrapper force-links a project's local path dependencies in
  git and registry mode.** `dep_line_for` returned `None` for any dep
  whose `source` wasn't the framework's, which also caught the project's
  own `path`/workspace crates — so a monorepo's shared component library
  was skipped (with a "foreign source" warning) whenever the app pinned
  the framework from the registry, and its components reached the
  catalog only if the linker happened to keep their `inventory` ctors.
  A local crate is now always re-declared by `path`, as workspace mode
  already did; a path is the package's one identity, so it can't fork
  the graph.

- **idea-ui `SubMenu`: the trigger row opens on press as well as
  hover.** The trigger was a hover-tracking view and nothing else, so on
  any touch surface the chevron row did nothing — no hover, no flyout,
  no way to reach what was behind it. The row is now a `pressable`
  inside the hover view: the view keeps the hover channel and the
  anchor, the pressable opens on press. A press only ever opens (on a
  pointer the row is already open when clicked, and macOS does not
  collapse a submenu for clicking its row); closing stays with
  hover-out, Escape, a pick, and the catcher.

- **idea-ui `Calendar`: the selected day's numeral inverts on native.**
  `CalendarDay` and `CalendarZoomCell` carried the numeral's `color` on
  the CELL and left the `text` child unstyled — CSS inheritance carried
  it on web and nothing did on UIKit, where a `UILabel` draws its own
  `textColor`, so the selected day's solid fill kept a dark numeral
  (measured on an iPhone 17 Pro Max simulator). The colour and size now
  live on the numeral's own sheets, `CalendarDayLabel` (`sel` / `muted`)
  and `CalendarZoomLabel` (`active`), the way `Button` splits its box
  from `ButtonLabel`; the cell sheets keep only the box. `muted` is
  declared ahead of `sel` on the label so a selected day of an adjacent
  month reads as selected rather than dimmed. A style bound to
  `CalendarDay`'s `color` from outside was reading a web-only fact and
  should bind the label sheet instead.

- **A reactive anchor is `display: contents` on every native backend.**
  `Host::create_anchor` — the node the scene swaps a hole's subtree
  under: a `when` branch whose body is another `when`/`for`, a keyed or
  virtualizer row rooted in one, a navigator screen or portal rooted in
  one — was a plain view on iOS, macOS and Android. The author never
  wrote it, but a plain view is a flex item, and a default flex item hugs
  a `flex_grow` child to nothing, stacks a row parent's children
  vertically and swallows its `gap`. The case that named it: a windowed
  list under a reactive anchor resolved to a 0pt viewport and rendered
  no rows, with no error and no empty state — it had every item and no
  height to window them against. Web never saw any of this because its
  anchor is `display: contents`.

  `runtime_layout::LayoutTree::new_contents_node` is the native
  equivalent taffy has none of: the node has a stable id but is never
  linked into the Taffy tree — its children link into the nearest real
  ancestor at the position it holds among its siblings, and its own
  frame is that ancestor's box at the origin, so the children's frames
  apply unchanged under the anchor's native view. iOS and macOS also
  make the anchor's view hit-transparent for itself (`hitTest:` tries
  the subviews, ignoring the anchor's own bounds, and never answers with
  the anchor — a full-size anchor above an earlier sibling used to take
  that sibling's clicks); Android needs nothing, a non-clickable
  `ViewGroup` falls through. `is_contents` and `logical_children_of`
  expose the two trees. Pinned by fourteen layout tests, three
  real-AppKit hit tests, and the iOS simulator smoke app's self-test,
  which reads live frames and hit-tests through the anchor.

- **`if sig.peek() > 3` inside `ui!` lowers to a static `if`.** The
  macro honoured `.get_untracked()` as the declared-intent snapshot
  escape but not `.peek()`, the spelling every current guide gives — so
  the condition became a reactive `when` that forced `'static` move
  captures and never fired. Both spellings now lower identically. The
  `prefer-ui` lint also catches a primitive constructor called directly
  (`runtime_core::view(…)`, `builders::…`, or a bare `view(…)` the file
  imports from the framework).

- **`AppShell` honours a reactive `width` after build.** The prop was
  typed `Reactive<f32>`, so a signal compiled — and was read once and
  baked into the preminted sheets, so a collapsible rail passing
  `rx!(if collapsed { 64 } else { 256 })` narrowed its contents while
  the panel kept its load-time width; a preference saved as collapsed
  left a 64px drawer around a full-width rail. The sheets stay keyed on
  the first value; a live width rides the inline layer, and because an
  inline rule beats the `@media` pin overlay the pinned-or-not read for
  panel width, slide and content offset moves into Rust — only when the
  width is actually a signal. A static width takes exactly the path it
  took before. Trade, documented on the module: a reactive-width
  shell's SSR first paint is laid out for the dump's viewport until
  hydration.

- **A grid cell whose content changed re-mounts.** `cell_key` is
  content-addressed so a pooled cell cannot outlive its data, and the
  engines ignored it: `mounted` was keyed by `(col, row)` and any
  filled slot was skipped, so a cell whose content changed kept its old
  view until it scrolled out of the window. CrewForge's schedule
  applied a shift, refetched, toasted, and still showed an em dash. A
  mounted cell now carries its key; the window diff leaves an unchanged
  cell alone and releases a changed one before mounting its
  replacement. iOS (verified on the simulator) and macOS (pinned by a
  host test against real AppKit views). Android has the same positional
  diff and could not be run from here; it is unchanged.

- **iOS: an absent background clears.** `apply_style_to_view` only
  ever wrote a background, so one could be set but never withdrawn — a
  deselected schedule cell kept its selection tint until recycled. It
  now resets to `clearColor`, deliberately not `nil`: several UIKit
  classes answer `nil` with the OS default, which put a black box
  behind every text node in dark mode. No host test is possible for a
  `msg_send` on a `UIView`; verified on the simulator.

- **A two-axis grid no longer aborts the app the moment it mounts.**
  `mount_cell` realizes a subtree and `release_cell` drops one; both
  re-enter the backend, and every path into a grid sync — the layout
  pass, `data_changed`, the scroll observer — already held the backend
  borrow. The first `virtual_grid` to mount on iOS died with `RefCell
  already borrowed`; macOS and Android carried the identical latent
  bug. Each engine's sync now does only the registry lookup under the
  borrow and queues the rest, drained at the seams where the borrow is
  provably gone. Queueing deliberately arms no layout pass: `sync_all`
  queues every grid on every pass, and a schedule there made each pass
  arm the next — 25,488 passes in 90 s. On macOS the whole path runs
  against real AppKit views in the host tests, which pin that a sync
  mounts nothing until the drain, a release drops no scope until the
  drain, and queueing arms no pass.

- **A grid cell lays out inside its cell, not inside the screen.** A
  mounted cell's root view has no Taffy parent — the engine places it
  in content space — so the pass computed it against the viewport and
  then wrote (0, 0, w, h) over the engine's frame: 40×44 cells came
  back 40×956, stacked in one column. The pass now computes a cell root
  against its own recorded box and leaves its frame to the engine; the
  children still get theirs, relative to the cell. iOS and Android;
  the decision is a host-tested policy fn on each.

- **`idealyst build` refreshes the wrapper's lockfile.** The generated
  wrapper is its own `[workspace]` and kept its own lock, so bumping a
  framework crate in the app rebuilt clean and changed nothing —
  `backend-ios-mobile` pinned at 1.8.5 while the app said 1.8.8. Every
  builder that writes a standalone wrapper now refreshes it.

- **`backend-roku` compiles again against `Length::Full`.** The same
  missed arm as `dev-server`, in `style::length`: the crate's other
  converter got the pill and this one did not, and 1.5.2 shipped unable
  to build. It reaches the wire as `FULL_RADIUS_FALLBACK_PX`, with a
  test that keeps the two converters agreeing.

- **`virtual_grid` works on iOS and Android.** Both mobile backends
  carried a complete two-axis grid engine behind an EMPTY `GridOps`
  impl — valid Rust, no warning — so every `virtual_grid` on a phone
  drew the "not supported" placeholder. The four methods now delegate to
  the engines with the same world-entered, flush-behind glue the
  virtualizer uses. `tests/grid_caps_wired.rs` reads the source: a
  backend that names `create_virtual_grid_impl` must override
  `create_virtual_grid`.

- **`dev-server` compiles again against `Length::Full`.** The pill
  radius reached every style-time backend but not the wire converter, so
  `idealyst dev` stopped building. It reaches the client as the same
  `FULL_RADIUS_FALLBACK_PX` sentinel the other backends use; an
  exhaustive match plus a test makes the NEXT variant fail in one place.

- **`IconButton` tints its own glyph, instead of assuming it inherits.**
  A vector `icon` and a text `glyph` now both carry the container's
  resolved `tone x variant` foreground on their OWN node. They used to
  carry nothing, on the stated assumption that the icon "inherits the
  button's tone text color" — which is a web-only truth. CSS `color`
  inherits into the glyph; native backends have no cascade at all, so an
  icon with no explicit color resolved a SYSTEM constant
  (`UIColor.labelColor` on iOS) bearing no relation to the disc its
  ancestor had painted. A `Filled` IconButton therefore drew a dark
  glyph on its own dark disc: measured on iOS 26.5, container
  `(24, 24, 27)` under a glyph of `(0, 0, 0)` — a control present,
  sized, pressable and invisible.

  One resolve of the container's `StyleApplication` covers every input,
  because the application already encodes all of them: the appearance
  arm, the `selected` accent overlay, and an author `color` override.
  Web preminting is unaffected and deliberately so — when the container
  attaches a preminted class its CSS carries the fill's `color` and the
  child still inherits `currentColor`, which additionally tracks
  `:hover` in a way a build-time snapshot cannot.

  `Button` has stamped its leading/trailing icons this way for exactly
  this reason, and every other icon-bearing component in `idea-ui`
  (`Select`, `Switch`, `Slider`, `Checkbox`, `Breadcrumbs`,
  `DatePicker`) sets an explicit color. `IconButton` was the last
  holdout. No app-side change is needed; a call site passing `color`
  keeps overriding as before.

- **`state` arms actually win the properties they state.** A state
  overlay reaches `StyleSheet::resolve` as a reserved `__state_*` axis
  — the event-driven backends fold the active bits into the variant set
  and resolve normally — and `resolve` merged every axis in one pass
  over a `BTreeMap`, i.e. in alphabetical axis-name order. `_` sorts
  before every lowercase letter, so a state arm merged FIRST and any
  ordinary axis touching the same property painted straight over it.

  A `state pressed { background }` on a sheet whose `variant` / `form` /
  `tone` axis also sets `background` was therefore dead on arrival. The
  recognizer fired, the bit flipped, the binding effect re-ran — and the
  merge threw the result away. The state arms that did work were the
  ones setting `opacity`, which no variant happened to touch; that is
  why this survived as long as it did, and why several sheets carry
  comments choosing opacity over a background "because states are
  appearance-blind".

  `resolve` now walks ordinary axes first and state axes second. The
  alphabetical rule between two ORDINARY axes is unchanged and still
  pinned by `axis_merge_precedence_is_alphabetical_not_declaration_order`;
  `__bp_*` / `__cq_*` are untouched, because breakpoint and container
  overlays already fold in after `resolve` returns on the native path.

  Found from a CrewForge list row whose press feedback never appeared on
  a phone: the row declared `state pressed { background: surface_alt }`
  next to a `form` axis that sets `background`, and resolved identically
  pressed and at rest. Fixing it also brought back the pressed wash on
  idea-ui's own icon buttons, which had the same hole under them.

- **A pan that moves its own view now tracks the finger.**
  `PanEvent`'s `delta` and `velocity` are measured in WINDOW space; they
  used to come from the view-local position, and the view-local origin
  travels with the view. A handler applying `delta` as a translate —
  which is what `pan`'s own SDK does, `x.set(base + delta.x)` — was
  therefore measuring each delta against a frame its previous write had
  just displaced.

  That is an oscillation, not a wobble: the offsets follow
  `t(n) = u(n) - t(n-1)` for a finger at `u(n)`, so a steady
  1px-per-event drag reports 9, 1, 10, 2, 11, 3 … — two interleaved
  series, the view driven to two different places on consecutive frames.
  Measured on iOS, where it read as a bottom sheet that "jumps back to
  the top before moving back down to my finger"; the unit test now
  reproduces those exact numbers.

  The macOS backend had already hit this from the other side and says so
  where it builds `window_position` ("a drag handler that moves its own
  view … would feed the moving frame back into the delta"), and both the
  tap handler and the dnd SDK were already using window space. `Pan` was
  the one recognizer left measuring in a frame it was moving.

  `PanEvent::position` is unchanged and stays view-local — it answers
  "where ON the view is the finger", which is what a grab offset needs.
  Use `delta` for movement. Existing handlers need no change; ones that
  were fighting this can drop their workarounds.

- **A sheet leaves by the edge it came from.** Its exit was a card's —
  a 32px nudge plus an opacity fade over 150ms — and a fade that short
  reads as a vanishing rather than a departure; the reported symptom was
  "it just disappears". A sheet now slides its full height cap back down
  over 240ms at full opacity (only the backdrop fades), and `presence`
  holds the portal mounted that long so the travel is not cut off
  halfway.

  The easing is `ease_out`, and `ease_in` was measured and is wrong
  here: slowed to 2s to watch, the sheet's top edge went 655 → 666 →
  684 → 709 → 745 → 793 — three quarters of the way through the
  animation it had covered an eighth of the distance. At the real 240ms
  that is a few pixels of creep and then an unmount with the sheet still
  on screen, which is the bug it was meant to fix.

- **iOS: scrolling a `flat_list` no longer leaks every row it passes.**
  Rows mount detached, so each row's layout node is its own Taffy root —
  and releasing a cell only did `removeFromSuperview()`, never dropping
  the `view_to_layout` registration that holds a strong reference. Every
  row ever scrolled past stayed alive, registered, and re-examined by
  every layout pass. Measured on a phone over a 50-row list: registered
  views 161 → 13,801 and Taffy roots 3 → 123, both monotonic, worst frame
  438ms. All three release paths (reuse, end-of-display, teardown) now
  unregister the row's subtree before detaching it: ~240 views, 6 roots,
  35ms worst frame across the same sweep.

- **iOS: a `flat_list` scrolled up and down no longer leaves blank
  rows.** UIKit delivers `didEndDisplayingCell:` for a cell it has
  ALREADY handed back out through `cellForItemAt` for the same index
  path — reproducibly, when a fast scroll reverses and the window refills
  from the other end. Releasing the mount there tore the freshly mounted
  child out of an on-screen cell, leaving a correctly-sized hole with no
  accessibility element in it, until the cell was recycled. The mount is
  now released only where the cell's contents are actually replaced: on
  reuse and at teardown. There is no usable in-callback test for "is this
  cell still live" — `indexPathForCell:` and `cellForItemAtIndexPath:`
  both answer the same in the healthy and the stale case, over 613
  callbacks — so the method is empty rather than guarded. The cost is
  promptness: a row keeps its scope until its cell is reused, bounded by
  the reuse pool. Ten down-and-up sweeps: 0 gaps.

- **`scroll_view(on_end_reached = …)` inside `ui!` now works.** The
  emitter lowered only `horizontal`; every other attribute — `on_scroll`,
  `on_end_reached`, `end_reached_threshold`, `bounces`, `safe_area` — was
  dropped in silence, no warning, no error, and the prop simply stayed
  `None`. `flat_list` dropped its three scroll props the same way. Both
  now lower every setter on their builder; the table they lower from is
  the one place to add a new one. The MCP catalog's `scroll_view` and
  `virtualizer` entries advertise these props for the first time (they
  listed only their content and the common fields), each says which
  backends answer `on_end_reached`, and `search` indexes primitive prop
  names and docs, so `search("on_end_reached")` — or `"infinite paging"`
  — surfaces both. The catalog-drift audit now checks props, not only
  entries.

- **A navigator inside a `#[component(lazy)]` body now resolves the URL
  relative to the screen it sits in.** A lazy boundary realizes its chunk
  from a callback, long after the screen build that contains it has
  returned — and with it the RAII guards `mount_screen` pushes for the
  duration of that build: the nav base a nested navigator reads, the
  query `screen_state()` decodes, the route name `current_screen_route()`
  / `use_focus()` report. A nested navigator therefore read an EMPTY
  base, believed it was the root, and matched the whole address bar
  against its own routes: CrewForge's Projects area at `/projects` opened
  its `/:id` detail screen with `id = "projects"` ("Project not found"),
  and every one of its 14 sidebar areas with a nested navigator failed
  the same way the moment the areas went lazy — 122 of 308 e2e specs.
  Only the areas without a navigator inside survived, which is what
  pointed at the base. Authors could not work around it: the guards are
  not on the author surface, and they would have to be held around the
  REALIZE, not the body build.

  The lazy handler now captures the ambient navigator context at mount —
  the lazy primitive is an ordinary item in the screen body, so it
  realizes synchronously inside `mount_screen` where all three values
  are present — and re-enters it around every deferred build + realize,
  the same shape as its robot-registry parent capture. `AmbientNavContext`
  (the capture reactive regions use for the same reason) grew the nav
  base. The author's body is built INSIDE the re-entered scope, not just
  mounted there, because `component_scope` runs the body eagerly and
  that body is where `screen_state()` / `current_screen_route()` read.
  No new API; `#[component(lazy)]` is unchanged. Regression trio in
  `runtime-vocabulary`'s `tests/lazy.rs::nav_scope` — a lazy body holding
  a stack with `""` and `/:id` routes, under a swap at `/section`, with a
  live URL of `/section`: index, not `/:id`; route name and query seen;
  a deep link below the section still reaches the detail.

- **A lazy boundary's container now fills its flex parent, and
  `#[component(lazy)]` gained a `style` prop for it.** The boundary
  mounts a wrapper view around whichever of loading / body / error is
  showing, and that wrapper is what the parent's flex chain sees. It
  received no style at all — `LazyPrim.style` was never set and the
  generated props offered no way to set it — so on web it was a plain
  `display: block; flex: 0 1 auto` box, and every `flex: 1 1 0;
  min-height: 0` route body inside collapsed to 0 px while its toolbar
  overflowed into an ancestor that intercepted every click. CrewForge
  (FRAMEWORK-NOTES #116): 69 of 308 specs, every one that clicks inside a
  lazily-loaded area; only a body with explicit pixel dimensions
  survived. The container now defaults to
  `runtime_shared::primitives::lazy::lazy_boundary_fill_rules()` — the
  outlet's bounded-fillable-column contract (`flex: 1 1 0; min-height:
  0; width: 100%`, explicit column), which degrades to content height in
  an unbounded parent, so widget-sized boundaries are not stretched.
  Same rules on every backend; no per-platform branch. `#[component(lazy)]`
  props gain `style` (`LazyBoundaryStyle`, accepting anything a
  builder's `.style(...)` does), which REPLACES the default; a component
  that declares its own `style` parameter keeps it for the body and the
  container stays on the default. `LazyBuilder::with_style` is
  unchanged in meaning. The stack navigator's flow-fill screen overlay
  also now reaches a lazy screen root: `fold_style_overrides` enumerates
  the payloads it can fold into and silently skipped `LazyPrim`.
  Regressions in `runtime-vocabulary`'s `tests/lazy.rs::container_sizing`
  (default fill applied at mount; author style replaces it; the stack
  overlay lands on a lazy root) and the macro's
  `lazy_author_style_param_suppresses_the_container_style_slot`.

- **`idealyst dev` no longer stages its bundle into `dist/web`.** The
  dev loop built and restaged its debug, dev-reload-wired bundle at
  `<project>/dist/web` on every save — the same directory
  `idealyst build --web --release` writes and a deploy script snapshots.
  A save landing in the minutes between the release build returning and
  the upload replaced the release bundle with the dev one, and nothing in
  a pipeline could tell: CrewForge shipped an 83 MB debug wasm whose
  `index.html` dialled `ws://127.0.0.1` (2026-09-10), and the same race
  overwrote its SSG output mid-deploy on 2026-08-19. The full-stack and
  SSR / static dev shapes now stage at
  `<project>/target/idealyst/dev/dist/web` — beside the static path's
  existing overlay scratch — and hand that dir to the server as
  `WEB_DIST` (the SSR binary as `--static-dir`). `dist/web` is written
  only by `build` and `run server`. Every in-tree full-stack server
  already resolved `WEB_DIST` before its baked fallback (pinned by
  `full_stack_example_servers_serve_where_the_cli_stages`), so no
  server changed; one that ignores the variable will 404 under dev,
  which is its bug. `idealyst build --web --out-dir <path>` remains
  available for pipelines that want the release bundle somewhere of
  their own.

- **The Android backend compiles for `aarch64-linux-android` again.**
  `Length::Full` was added without three matches in `imp/style.rs`
  learning about it — two resolving `width`/`height` to `LayoutParams`,
  one over `Transform::Translate*` — so the whole backend had been dark
  since 2026-08-28. `cargo test` could not see it: `imp/` is
  `target_os = "android"`, so a host build skips the file entirely.
  `Full` folds in with `Auto` at all three, which is what the
  framework's own shared mapping already does
  (`runtime_layout`: `FwLength::Auto | FwLength::Full => Dimension::Auto`)
  and what iOS and macOS already do for transforms. The `LayoutParams`
  arms moved into the un-gated `layout_policy` so they are one arm-set
  rather than two, and are covered from any host.

- **Every virtualizer and virtual grid is now seeded as a scroll
  viewport, on every native backend.** None called `set_overflow_scroll`,
  whose own docs make it mandatory for a viewport. The consequence
  depended on whether the node reported a content size: the iOS
  virtualizer does (a measure_fn returning the total item extent), so it
  took its content as its automatic minimum and grew to it — a 50-row
  list in a 725pt parent took a 2330pt frame, pushed the page past its
  scrollport, and windowed against a viewport the size of its own content,
  so virtualizing bought nothing. The iOS grid and the macOS and Android
  virtualizers and grids report none, so they went the other way: 0pt
  tall in a flex column, invisible unless the author sized them by hand.
  Same cause, opposite symptoms, which is why they went unrecognised as
  one bug. Seeded, both shapes converge on filling the parent — the iOS
  list now takes 694pt and scrolls itself at 57fps.

  The mechanism is pure Taffy and is pinned in `runtime-layout` for both
  shapes, the two-axis grids, and the override rule: an author pins a
  seeded viewport with `max_height`, or `flex_basis` + `flex_grow: 0`. A
  bare `height` is shadowed by the `flex_basis: 0` seed, as CSS specifies
  — `scroll_view` has always behaved this way, and the virtualizers now
  match. **On macOS and Android this is a behaviour change**: a list that
  was given `height: N` to work around the 0pt collapse will now fill its
  parent; use `max_height` to keep the bound. (`set_overflow_scroll`'s
  own comment used to claim a bare `height` overrode the seed. It does
  not, and never did.)

- **`observe_scroll_end` could empty a collection view.** It installed its
  own delegate unconditionally, and a `UICollectionView`'s delegate is
  also its DATA SOURCE, so the first caller to use it on a `flat_list`
  would have got a list with no cells and no diagnostic. It now dispatches
  on the delegate's class and leaves one it does not recognise alone.

- **`text_transform` renders on iOS** — `uppercase` / `lowercase` /
  `capitalize` now reach UILabel. UIKit has no text-transform property,
  so the transform is applied to the STRING, and the untransformed text
  is pinned as the label's `accessibilityLabel` — CSS treats
  `text-transform` as presentational and a screen reader should hear
  what the author wrote, not a shout. An explicit `a11y.label` still
  wins. `TextTransform::apply` is public on `runtime_shared` so any
  backend without a native property can share the semantics; it follows
  CSS `capitalize`, which upcases each word's first letter and leaves
  the rest alone ("iOS release" → "IOS Release", never "Ios Release").
  macOS and Android still ignore the property.

- **Dev web builds trim debug info and disable thin-local LTO** — a
  debug wasm no longer carries cargo's default `debug = 2`, which on wasm
  (no split-debuginfo, no sidecar) meant a *dev* bundle held more DWARF
  than a release one, and every post-cargo pass re-processed it. Dev now
  builds at `line-tables-only` with `lto = "off"`. Measured on
  `websites/website`: rustc's wasm 273.6 MB → 114.3 MB, and the whole
  post-cargo packaging pass (wasm-bindgen + wasm-split + fingerprint +
  stage) 14.9–18.4s → 7.4–7.9s. The *served* bundle is unchanged
  (6,675,436 B → 6,669,272 B) because wasm-split already stripped debug
  info from what ships, and panic messages still name their `file:line`
  at every level — those are `.rodata`, not debug info. `--debuginfo
  full` restores cargo's default for a session with a wasm-aware
  debugger; `--debuginfo none` drops line tables too. Release is
  untouched.

- **`idealyst dev` no longer splits; `--split` opts back in.** Lazy
  loading is a deploy-time optimization, and in dev the splitter was a
  fixed per-save cost that scaled with the whole module (~10 s on a
  217 MB dev wasm for a 410-byte chunk, on an app that declares no lazy
  boundaries). `idealyst build --web` still splits by default — a deploy
  bundle wants its chunks — and `--no-split` opts out there; on `dev` the
  flag is accepted, hidden, and now a no-op.

  A non-splitting build no longer merely skips the pass, it stops
  building *for* it: no `--emit-relocs` from rustc, and wasm-bindgen
  without `--keep-debug` / `--no-demangle`, so its debug strip runs and
  stack traces get demangled names. It does keep `--keep-lld-exports`:
  the inline lazy loader wakes each future through the main module's
  `__indirect_function_table`, which is an LLD export, and bindgen's gc
  drops every one it is not told to keep — without it every
  `#[component(lazy)]` in a dev session sat on its loading UI forever
  (CrewForge, the day its 14 sidebar areas went lazy). That inverts the old trade — skipping used to
  serve 113.7 MB against 68.7 MB split; it now serves 79.1 MB, with the
  post-cargo tail down from 21–42 s to 6–10 s (measured on a large app,
  interleaved UI-edit rebuilds on one loaded machine).

  Not splitting does **not** drop lazy boundaries: the build emits an
  inline `__wasm_split.js` whose loaders resolve on a microtask and whose
  bodies forward to the `_export_` twins already in the main module, so a
  `#[component(lazy)]` still mounts — its body just ships in the main
  bundle. The target dir is keyed on the flag, so the two postures never
  share a cache.

- **Web rebuilds skip the packaging passes when cargo left the wasm
  untouched.** Everything after `cargo` — wasm-bindgen, wasm-split,
  wasm-opt — is O(module size) and ran unconditionally, so a save to
  server-only code in the app crate triggered a bundle rebuild in which
  cargo did nothing and the passes still ran over the identical module:
  19–24 s per save (53 s under contention), on roughly half of one
  afternoon's 52 rebuilds. Now 0.56 s. The module's identity is its
  `(len, mtime)` taken around the cargo step; a stamp records that the
  passes last finished over that exact module with this tooling version,
  and is written only after every pass succeeds, so a build that died
  mid-bindgen is never mistaken for a finished one. The stamp carries the
  crate version, so a CLI upgrade never inherits an older bindgen's
  output, and any doubt runs the passes. The dev loop reads the flag: an
  unchanged module bumps no generation, so the browser is not asked to
  reload a bundle it already has — except in premint sessions, where
  `pkg/premint.css` is regenerated each rebuild and can move on its own.

- **`TouchPhase::Hovered`** — unpressed pointer motion (mouse/trackpad
  hover) now flows through `on_touch`: the web backend forwards
  unpressed mouse/pen `pointermove`s (with a throttled element-origin
  cache, so the drag hot path's no-layout-read rule still holds), and
  macOS opts touch-handler views into `NSTrackingMouseMoved` and
  forwards `mouseMoved:`. Touch devices never produce it. Recognizers
  (tap/pan/swipe/long-press/pinch/dnd) ignore it by construction — a
  hover can never advance or reset gesture state. Exists for
  presence-style consumers (e.g. broadcasting a live cursor while the
  user merely points at a canvas).

### Added

- **Wall clock (`runtime_core::time`)** — calendar-time counterpart to
  the monotonic `TimeSource`: `WallClockSource { epoch_millis,
  local_offset_minutes }`, installed per backend at mount. Native
  defaults to a UTC `SystemTime` source via the same
  `install_default_time_source` hook; the web backend installs a
  `js Date`-backed source during bootstrap (real local offset,
  DST-aware per call) and macOS an `NSTimeZone`-backed one. Exists so
  UI can know the user's civil date ("today" in a date picker) —
  something a monotonic delta can never provide.
- **idea-ui date components** — `Calendar` / `RangeCalendar` (inline
  month grids with month/year zoom navigation, min/max/per-day
  disabling), `DatePicker` / `DateTimePicker` / `DateRangePicker`
  (anchored popup pickers on a `Select`-shaped trigger), `DateInput` /
  `DateTimeInput` (typed `Field` entry with lenient token parsing,
  blur canonicalization, and a calendar-button popup), and `TimeInput`.
  Backed by a new chrono-free `idea_ui::date` module: `CivilDate` /
  `CivilTime` / `CivilDateTime` (Hinnant civil-day math), token
  formatting/parsing (`YYYY-MM-DD`, `h:mm A`, …), and overridable
  `DateLabels` for i18n.
- **`Field.on_focus_change`** — optional `Rc<dyn Fn(bool)>` observing
  the input's focus transitions (the Field already bridged `on_focus`
  internally for its focus ring; this forwards the same signal to the
  host). The typed date/time inputs use it to normalize on blur.
- **Smart typing in the typed date/time inputs** — `DateInput` /
  `DateTimeInput` / `TimeInput` now mask appended keystrokes against
  their token format (`idea_ui::date_mask`): delimiters insert
  themselves (`07031994` → `07/03/1994`), a digit no segment can
  extend jumps ahead on its own (month `2` → `02/`), Tab completes an
  ambiguous partial segment in place (month `1` + Tab → `01/`), and an
  uncommittable partial (a bare `0` month) swallows the Tab. Deletions,
  mid-string edits and pasted non-conforming text bypass the mask and
  fall back to the lenient parser.
- **`Field.on_key_down`** — optional `Rc<dyn Fn(&KeyEvent) ->
  KeyOutcome>` forwarded to the inner `text_input`, so composed inputs
  can intercept keys before the platform default (the smart-typing Tab
  handling rides this).
- **`clearable` on the typed date/time inputs** — `DateInput` /
  `DateTimeInput` gain a `clearable` prop (default `false`) rendering
  an ✕ button left of the calendar button that empties the field and
  commits `None` — the input-side sibling of the pickers' `Clear`
  footer action. Backed by a new `Adornment::Group` on `Field`:
  several adornments side by side in one leading/trailing slot, spaced
  by the shell row's existing size-derived gap.
- **`idealyst serve --precompressed`** — serves the `.br` sidecars a
  release `idealyst build --web` already stages (and `.gz` sidecars,
  if present) with `Content-Encoding` + `Vary: Accept-Encoding` when
  the browser accepts them, keeping the original file's Content-Type.
  Mirrors nginx `brotli_static` / Caddy `precompressed`, so release
  bundle transfer sizes and load times can be measured in a local
  browser. Files without a sidecar (and clients without the encoding)
  get the uncompressed bytes as before; the flag is off by default and
  other `serve_static` consumers (`idealyst dev`, `idealyst docs`) are
  unchanged.

- **Premint × SSR/SSG.** `--premint`/`--premint-only`/`--premint-report`
  now compose with `--ssg` and `--ssr` (the build previously refused the
  combination). The server binary compiles with the same
  `--cfg idealyst_premint*` posture as the wasm bundle, so the generic
  `Preminted` attach arm stamps the same deterministic `iy-*` classes
  server-side that the hydrating client stamps — and since the client's
  preminted re-stamp is `classList.add`, adoption meets them already
  present and no-ops. The generated SSR wrapper resolves the staged
  `premint.css` (`backend_ssr::resolve_premint_css`), links it from
  every rendered document BEFORE the inline engine CSS (cascade order:
  `ui-*` fall-through/override rules beat premint rules on source
  order), and arms the minted-class guard per render thread from the
  asset's scanned classes (`runtime_shared::scan_minted_classes`, the
  text twin of the web boot's JS stylesheet scan) — so server and
  client make identical premint-vs-fallback decisions. Premint server
  builds use an isolated `target-premint/` dir (the cfg RUSTFLAGS would
  invalidate the shared native cache). Works in `--ssg-static` (the
  link is the page's only CSS — required, not optional) and in
  `idealyst dev --ssr --premint*`.

### Changed

- **`idea_ui::Progress` grew a `mode` prop** (`Reactive<ProgressMode>`:
  `Value` default / `Indeterminate` / `Simulated`) and the
  `indeterminate: bool` prop is gone — migrate `indeterminate = true`
  to `mode = ProgressMode::Indeterminate`. The three modes: `Value`
  follows the `value` prop and now ANIMATES every change (a `width`
  transition on the fill sheet's `determinate` arm); `Indeterminate`
  replaced the opacity pulse with the standard left→right sweep — a
  constant-fraction segment (`PROGRESS_SWEEP_FRACTION`) translated
  across the clipped track, ranged by the uniform layout-measurement
  seam (`rect()` seed + `on_layout` re-measure), render-server
  keyframes on macOS (`transform.translation.x`, new keyPath mapping)
  with the per-frame animator as the uniform fallback; `Simulated`
  fakes a load — creeps from empty toward a ceiling it never crosses
  in irregular, geometrically-shrinking steps (deterministic jitter),
  for when nothing measurable is loading but a parked bar reads wrong.
  End caps are now SQUARE by default — the new `cap: ProgressCap` prop
  (`cap` variant axis on the track + fill sheets) restores the old
  pill look with `ProgressCap::Rounded`.
- **Old-arena `after_ms_scoped` / `raf_loop_scoped` are no longer
  public.** The pre-World scoped timer helpers (reachable as
  `runtime_core::scheduling::after_ms_scoped` via the module
  re-export) re-enter only the old reactive arena, never the World
  session, so a world-signal timer chain registered through them died
  silently — exactly how Progress's Simulated mode first shipped
  broken. They're `pub(crate)` in `runtime-shared` now (still used
  internally by `animation::binding`'s post-mount re-applies, which
  touch no signals); author code uses the World-anchored
  `runtime_core::after_ms_scoped` / `raf_loop_scoped`, which shadow
  them unchanged in name and shape — most call sites just drop the
  `scheduling::` path segment.

### Changed

- **The wasm global allocator is now selectable per app, and defaults to
  `dlmalloc` instead of a free list.** Web apps got `lol_alloc`'s
  `FreeListAllocator` unconditionally, on the reasoning that it cost "a
  few cycles per allocation in exchange for a few KB off the bundle".
  The second half was true and the first was not: a free list is a
  LINEAR SCAN, so its cost grows with fragmentation — precisely what a
  UI runtime produces as it mounts a subtree, tears it down, and mounts
  a differently-shaped one. Measured in a real app (a schedule grid
  re-slicing ~1400 cells per scroll step, debug wasm) it was **62% of a
  scroll frame**, and still 44% after two rounds of cutting the app's
  own hot path. `std`'s wasm32 default, `dlmalloc`, is size-binned and
  roughly O(1) for the common case, and is what an app now gets unless
  it asks otherwise:

  ```toml
  [package.metadata.idealyst.app]
  allocator = "small"      # "default" (dlmalloc) | "small" (free list)
  ```

  `entry!` reads the key and emits the matching `#[global_allocator]`
  into the app's `main.rs` (`cfg`'d to wasm32 — native shells use the
  system allocator and ignore it); `idealyst::alloc` holds the types for
  a hand-written `main`. Keeping the free list costs one line and buys
  ~8.7 KB of pre-`wasm-opt` wasm back, which is the right trade for a
  size-bound, mostly-static bundle and the wrong one for anything that
  allocates on a frame. **Not a cargo feature** on purpose: a
  `#[global_allocator]` is process-wide and features unify across a
  workspace, so a feature would let one crate silently pick the
  allocator for every app built alongside it — manifest metadata is read
  from the crate that owns `main`, which is the granularity the
  allocator actually has. Carrying `lol_alloc` unselected costs nothing
  (`examples/baseline` release wasm is byte-identical with the dep
  present-and-unused and with it deleted). See the `lazy-loading` guide.

- **Interactive repeat rows now use the one-FFI batched path.** A row
  carrying `on_touch` / `on_wheel` / `on_hover` / `on_file_drop` used to
  fail the batchable-shape check, and because the decision is
  all-or-nothing per expansion, a single handler pushed EVERY row onto
  the per-call path — so a clickable table or grid, the case that most
  needs bulk mounting, was structurally excluded from it. Handlers can't
  ride in the batch (a `BatchOp` stream is serializable; a handler is a
  Rust closure), so they are installed on the nodes
  `execute_batch_with_attach` hands back, the same way static styles
  already reach theirs. The per-row install is a cost the fallback pays
  too; batching still removes the per-row create/insert/style traffic
  around it. Safe with the `BatchOps` no-`on_node_unstyled` contract
  because every backend stores a handler on the node itself, so it dies
  with the node; the `ScopeAlive` guard is taken once for the expansion,
  which is also the right granularity for rows that live and die as a
  unit. Reactive/non-static-sheet styles still take the fallback — those
  DO need per-node teardown.

### Added

- **`code_editor(..).min_rows(n)`** — keep the editable area at least
  `n` lines tall. A `min_height` in author style cannot do this: it
  sizes the author's box, and CSS gives a plain block box no way to pass
  that height to a descendant, so the editable area stayed the text's
  height and the rest of the rectangle was inert — it looked like a text
  field and no click could focus it. `min_rows` raises the decorated
  layer's measurement instead, which is the one thing both layers are
  sized from, and rows are the unit that cannot drift out of step with
  `EditorMetrics::line_height`. The stack also grows into a
  flex-container author box (`flex_grow`), which covers the case CSS
  does propagate.

### Changed

- **`spawn_then`'s docs name the busy-control trap and its remedy.**
  Handler anchoring means a task dies if the handler's own first write
  destroys the node that mounted it — which is what a control reporting
  its own progress does (`busy.set(true)` then `spawn_then(io, done)`).
  The completion was dropped with no error anywhere: request sent, reply
  discarded, spinner forever. `idea-ui`'s `Button` has re-anchored its
  `on_click` to the component's scope since 1.5.2, so the busy button
  works there; a control built out of primitives has to do the same, and
  the module docs now spell out the two-line
  `ScopeAlive::current()` + `wrap0` remedy. Regression:
  `handler_spawn_reanchored_to_the_component_survives_its_own_rebuild`.

### Fixed

- **Published crates no longer under-declare their framework
  dependencies.** The release tool wrote internal requirements as a caret
  on `major.minor` and moved them only for a *major* bump. Neither holds
  here: a bump level is classified from the commit subject, so a `fix:`
  that adds a method ships as a patch — and skipping the rewrite means a
  crate packaged in that same release records a floor below the sibling
  it was compiled against. `gesture 1.5.3` shipped
  `runtime-shared = "1.5"` while calling `Recognizer::drive`, which
  landed in runtime-shared **1.7.1**; a consumer whose `Cargo.lock`
  already held 1.7.0 kept it, since the requirement was satisfied, and
  the build failed inside `gesture`. Floors now name the sibling's full
  version and follow every bump, in `[workspace.dependencies]` and in
  the literal `path = …` deps a few members spell directly — the latter
  had frozen `crates/idealyst` at `backend-web = "1.5"` against 1.6.1.
  New `--force <CRATE>` on `registry plan`/`build`/`publish` republishes
  a crate whose source is right and whose published manifest is not,
  which no source diff can ever trigger.

- **A right-click on a tappable element reaches the context menu behind
  it.** Every gesture recognizer consumes from `Began` — it has to, to be
  sure of hearing the motion it measures — and consuming is what commits
  the bubble decision for the whole interaction. So a secondary press
  landing on a recognizer was swallowed, found not to be the gesture, and
  dropped: nothing further out ever heard it. Anything that installed a
  recognizer therefore blocked its own context menu. A clickable table
  row (`TableRow(on_row_click = …)` puts a tap on every cell) could not
  open a menu over itself, while the header row beside it — no
  `on_row_click`, so no recognizer — could.

  The gate now lives on the trait, in the new `Recognizer::drive`: a
  `Began` from any button other than `PointerButton::Primary` is ignored
  rather than consumed, and `drive` is what the standalone `tap`/`pan`/…
  factories and the `gesture` arbiter call. Every recognizer gets it,
  including third-party ones — implementors still write only `update`.
  `Slider`, whose drag handler is hand-rolled rather than
  recognizer-backed, carries the same check.

  The same press also leaked state: a non-primary press is `Began`-only
  by contract (no `Ended` ever follows), so a recognizer that started
  tracking one sat in that state indefinitely, and a `GestureGroup`
  recorded a finger in `active_touches` that never lifted — the group
  then never reset, and every gesture after it was arbitrated against a
  phantom.

  Touch and pen contact always report `Primary`, so nothing on a
  touch-only backend changes.

- **Robot-on-web works for a full-stack project.** `idealyst dev --web
  --local` on a project declaring `server_bin` / `server_manifest` built
  its wasm bundle with NO cargo features and never advertised the relay,
  so `idealyst::boot::web`'s dial-out — gated behind `#[cfg(feature =
  "robot")]` — was not compiled in and had no URL to dial even if it had
  been. Every Robot tool answered `no app connected to the relay`, on
  every such project, since the full-stack dev path was added.

  The failure looked like the opposite of what it was: `run()` still
  started the relay and registered it in `~/.idealyst/apps/`, so
  `list_apps` reported a healthy app with a `bridge_addr` — registration
  proves a relay exists, not that a client is on the other end. The
  static path was unaffected throughout, which is what made the gap easy
  to miss.

  Both halves now match the static path: the bundle builds with
  `runtime-core/dev` + `robot` (`--no-robot` still opts out), and the
  relay URL is injected into the STAGED `index.html` — a full-stack
  project's own server hands that file out and never runs `dev-http`, so
  there is no serve-time injection to hook. The headless web client
  auto-launches here too, so a container / CI / SSH session with no
  display gets a live client instead of a relay nothing ever dials.

- **The MCP server no longer reports its Robot tools as disabled when
  they work.** The instructions string read `self.robot`, which holds
  only the pinned bridge of `--robot-port` and is `None` in the default
  discovery mode — where the tools are fully live, routing per call
  through `~/.idealyst/apps/`. Every discovery-mode session was told
  "Robot tools present but disabled". It now reports the actual
  `RobotMode`, and names `--no-robot` as the off switch it is.

- **Unmounting a live `use_socket` / `use_sse` no longer aborts the
  module.** Both hooks create their `incoming`/`status`/`sender` signals
  in the calling scope and drive the connection from a fully detached
  task (`driver::spawn_async`, which carries no liveness token) — and
  closing the connection is exactly what scope teardown does, so the
  ordinary unmount path woke that task into `status.set(…)` against
  slots the dropped `Owned` had already freed:
  `idealyst[stale-signal-handle]`, which on web aborts the wasm module.
  It fired on every page load of an app whose socket URL carries a
  credential read from storage (the key hydrates a microtask after
  mount, the `switch` keyed on it re-keys, the first branch's socket
  closes), and there was no app-side fix — the signals belong to a scope
  the author does not own. Both hooks now take a `ScopeAlive` at hook
  time and guard every write with it, so a post-teardown status report
  is a no-op instead of an abort; a live scope still sees every status
  change and message. Regression:
  `server/tests/hook_scope_teardown.rs`.

- **A failed WebSocket / EventSource connect no longer throws
  `closure invoked recursively or after being dropped` into the browser
  event loop.** Dropping a `wasm_bindgen::Closure` invalidates the JS
  shim that forwards into wasm but does not unregister it from the
  object it was assigned to, and both web arms dropped their event
  closures on the connect-failure path while the JS object was still
  live and still about to emit — `close` for the socket, an auto-retry
  `error` for the stream (an unclosed `EventSource` retries forever, so
  it threw once per retry). Nothing user-visible broke; it buried the
  console in exceptions on exactly the connections someone was
  debugging. The closures now live in a guard whose `Drop` clears the
  JS handler slots, so every path — the `?` early return, teardown, a
  panic between them — detaches on the way out. The web `WebSocket` also
  gained the close-on-drop its docs and the native arm always had.
  Regression: `net/tests/web_closure_lifetime.rs` (headless Chrome).

- **`code_editor`'s two layers no longer desync in an ordinary
  ancestor.** The primitive stretches an editing `text_area` over a
  decorated `<pre>` that measures the text, so neither layer is meant to
  scroll. But the web backend pinned `overflow: auto` INLINE on every
  no-wrap `text_area`, which outranks any class rule and put the
  property out of the style layer's reach entirely: where the ancestor
  refused to let the box take the content's width (a block or
  flex-column parent, including a plain vertical `scroll_view`), the
  `<textarea>` scrolled itself while the highlight underneath stayed
  put — two scrollbars, the highlight sliding off the glyphs, the caret
  walking away from the text. The inline pin is gone (the UA default is
  already `auto`, so nothing else changes) and both layers now declare
  `Overflow::Hidden`, clipping in lockstep. The module docs state the
  ancestor the contract needs (`scroll_view(horizontal = true)` → flex
  row) and, honestly, the one hole a clip cannot close: a platform text
  control still scrolls ITSELF to reveal its caret, and that offset is
  not mirrored onto the decorated layer. Regressions:
  `backend-web`'s `code_shape_textarea_overflow_is_styleable`
  (browser) and `codeblock`'s editor style tests.

- **A multi-line `code_editor` placeholder no longer clips.** The
  editing layer is sized by the decorated layer, which measured the
  (empty) buffer as one row — so a two-line placeholder was guaranteed
  to clip, 46px of box against 68px of content. While the buffer is
  empty the decorated layer now lays the placeholder out in transparent
  glyphs: it reserves the real width and height, and the visible
  placeholder is still the editing layer's own native one in the
  platform's placeholder color.

- **A text input inside a `Popover` or `Menu` can be focused and typed
  into.** The overlay family's fullscreen "click outside to close"
  catcher is an `overlay()` portal, and `overlay()` defaults its focus
  trap ON — a default that exists for `Modal`, whose card lives INSIDE
  the trapping portal. A catcher's portal is empty and is a SIBLING of
  the anchored surface, so the trap's document-level `focusin` bounce
  fired on every press inside the surface and pulled focus back to the
  catcher root: the input took the click and lost focus in the same
  frame, so it could never be typed into. All three catchers
  (`Popover`/`Menu`'s shared one, `Select`'s, `DatePicker`'s) now build
  with `trap_focus(false)`; a catcher is a tap target and must never own
  focus. `Modal` keeps its trap. idea-ui's `test_support` models
  `Portal::trap_focus` so each catcher pins the invariant in a test.

- **`spawn_then` from an effect RE-RUN no longer anchors to nothing.**
  The standard data-loading shape — an effect reads a reload counter and
  fetches — was guarded correctly on the effect's first run (a build has
  an ownership collector) and unguarded on every re-run: a re-run is not
  a build (`run_effect` pushes no collector) and, under a host-driven
  flush, no guarded callback is on the stack either, so
  `ScopeAlive::current()` fell through to a fresh `on_owned_drop` anchor
  — which with no ambient collector registers a WORLD-ROOT-owned
  keepalive, a token that never flips. Anything that disposed the
  component between the re-run and the response then let the callback run
  anyway, and its first `Signal::set` aborted the app with
  `idealyst[stale-signal-handle]`. On web the ordinary "create a record,
  then open its detail screen" flow supplies the disposal every time
  (`StackRetention` rebuilds covered screens there), which is why the
  same code never crashed on a device. `ScopeAlive::current` now has the
  rung it was missing: an effect body anchors to the running effect's own
  slot, which its owning `Owned` frees on teardown. Deliberately not
  `on_cleanup` (what the scoped timers use): that also fires before the
  effect's next re-run, and cancelling an in-flight fetch because its
  effect re-ran is a behaviour change, not a fix. New in `runtime-world`:
  `current_effect()` and `effect_depth()`.

- **Web: mounting `on_touch` elements dynamically no longer grows
  `window`'s listener list forever.** The web backend's release safety
  net — the `pointerup` / `pointercancel` pair on `window` that
  finishes a gesture whose release never reaches its element — was
  installed *per subscribed element*. An element's own listeners are
  collected with the element, but `window`'s are not, and nothing on
  the touch path removed them, so any app that mounts `on_touch`
  elements dynamically (virtualized list, table, grid re-slicing as it
  scrolls) added two permanent `window` listeners per cell per slice
  and dispatched every later `pointerup` anywhere on the page into all
  of them — monotonically slower the longer the user scrolled. There is
  now ONE shared pair for the page, dispatching through a registry
  keyed by live pointer id (bounded by fingers on the glass, not by
  elements ever mounted). Off-element release, capture-didn't-hold, and
  no-double-delivery behavior are unchanged and covered by tests.
- **Web: element listener closures are no longer pinned for the
  process lifetime.** Touch, hover, wheel, file-drop and image
  `load`/`error` closures were parked in a backend-owned `Vec`
  (`_touch_closures`) that was never cleared, which kept the JS
  function — and the Rust closure box behind it — alive long after the
  element was detached. `add_event_listener` already makes the element
  the keepalive, so the closures are now handed to it (`own_listener`)
  and become collectable with the element.
- **Typed inputs no longer sit taller than a plain `Field`.** The typed
  date/time inputs route a LIVE parse-error channel into `Field`, and
  the shared optional-text helper's dynamic arm always mounted the
  help-line text node — rendering `""` (a caption line box plus a slot
  in the group's gap) while there was no error, so every
  `DateInput`/`DateTimeInput`/`TimeInput` (and any Field/Textarea with
  a live `error`/`help` source) carried a permanent phantom help line.
  The dynamic arm is now a guarded hole mirroring the `Static(None)`
  no-node semantics: the styled text mounts only while the source is
  `Some`, collapsing to the layout-neutral empty branch otherwise.
  Behavior note: dynamic `label`/`body` sources on
  Switch/Checkbox/Radio/Alert now also collapse while `None` instead
  of holding an empty line — consistent with their static `None` form.
- **Scoped timers registered while a subtree is built inside a live
  effect now die with the subtree.** `after_ms_scoped` /
  `raf_loop_scoped` anchored ONLY to the running effect's re-run when
  `in_effect()` — but a navigator swap effect realizes screens whose
  lazy-loading fallbacks schedule timers, and the fallback subtree
  tears down (chunk landed) without the effect ever re-running, so a
  pending shot fired into the subtree's freed signals (kernel
  stale-signal-handle abort — reproducible on the docs' lazy route
  loader once it gained a Simulated Progress bar). The anchor now
  ALSO parks a kill-guard in the enclosing ownership collector (new
  `runtime_world::in_collector()` probe); whichever lifetime ends
  first wins. Regression:
  `regression_timer_in_subtree_built_inside_live_effect_dies_with_the_subtree`.
- **Hydration boots never armed the minted-class guard.**
  `hydrate_in_with` skipped the `install_minted_class_guard()` call
  `start_in_with` makes, so premint hydrated pages ran with the guard
  disarmed: a sheet whose class had no CSS in the shipped asset stamped
  it anyway (silently unstyled) instead of falling back to the engine
  with the once-per-class warning. Regression test:
  `regression_hydrate_boot_arms_minted_class_guard`.

- **Premint dump now executes `#[component(lazy)]` bodies.** The
  build-time CSS dump crawled every literal route but stopped at each
  lazy boundary's loading placeholder: its generated wrapper never
  enabled `async-driver` (so `mount_lazy` compiled the placeholder-only
  SSR branch) and pumped no executor (and with the feature unified on by
  an app dep, `spawn_async`'s `pollster::block_on` fallback could hang
  the dump on a pending-forever mount-time future). Styles constructed
  inside lazy screen bodies never minted, and `--premint-only` panicked
  at the uncrawled-sheet diagnostic on first navigation — idea-ui-docs'
  per-page splits hit this on all 50 pages. The dump wrapper now
  enables `async-driver` (matching the shipped web wrapper's posture),
  installs host-mock's queue executor, and pumps+flushes each route to
  a fixed point, resolving lazy generations by nesting depth. Regression
  pair: `premint-dump::lazy_body_styles_mint_after_pump` (mechanism) +
  `build-web`'s `dump_wrapper_resolves_lazy_boundaries` (wiring).

- **wasm-split call-graph misclassification under duplicate mangled
  names.** LLVM under `opt-level=z` emits distinct functions sharing one
  mangled name (small alloc/core/hashbrown monomorphizations; the
  idea-ui-docs release module carried 42 such names, including
  `alloc::fmt::format`). `wasm-split-cli` correlated the
  relocation-bearing pre-bindgen module with the bindgened module via
  name-keyed maps, so same-named copies collided: call-graph edges landed
  on an arbitrary copy, the other was classified chunk-only and gutted
  from the main bundle even though main-resident fmt vtables (function
  pointers in data segments) still referenced its table slot. Release
  builds with enough `#[component(lazy)]` split points then trapped at
  boot with `RuntimeError: function signature mismatch` before the first
  chunk request. One or two split points (the existing fixtures) never
  triggered it; the idea-ui-docs site with a lazy chunk per page did,
  reliably. Relocation targets now resolve by function *index* from the
  linking section (exact), the old→new function mapping unions all
  same-named copies (over-approximating reachability — a duplicate stays
  in main if any copy is main-reachable), and the reparented
  recovered-children edges are actually merged into the call graph
  (previously dropped). `emit_main_module` now also carries a tripwire —
  it refuses to gut a function that a main-reachable data symbol still
  points at, so any future classification regression fails the build
  loudly instead of emitting corrupt output. New fixture:
  `tests/lazy-many-splits` — 30 `#[component(lazy)]` pages behind a
  static fn-pointer catalog, wired into the `prune-regression` browser
  suite.

### Fixed

- **A horizontal scroller no longer swallows the page's vertical wheel
  (web)** — `scroll_view(...).bounces(false)` wrote the
  `overscroll-behavior` shorthand, which sets BOTH axes, on a `<div>`
  that is still a scroll container on its cross axis
  (`overflow-y: hidden`). Every vertical wheel that started over a
  `Table(scroll_x = true)` was contained by the table's column scroller
  and the page behind it stopped moving. `apply_bounces` now writes the
  two longhands: the scroller's own axis carries the `bounces` verdict
  and the cross axis is always `auto`, so a gesture the pane cannot use
  chains to the page. The decision is a pure `overscroll_declarations`
  with host-side tests in `backend-web`.

## 1.0.1

### Added

- **`canvas_vello::register_from_chunk`** — registers the web canvas
  renderer from a lazily-loaded chunk, so the vello painter can stay out
  of the main bundle. Without it the canvas renderer is anchored at
  boot and the lazy split is not expressible.

### Fixed

- **`runtime_core::log_debug!` / `log_info!` / `log_warn!` / `log_error!`
  were unresolvable.** The macros live in `runtime-shared` and were not
  re-exported through the facade, so the spelling apps have used since
  0.5.x stopped resolving.
- **`MediaStream` had no `PartialEq`**, which the world kernel requires
  of any signal payload — so a camera or screen-share stream could not
  be held in state at all. Now compares by pointer identity
  (`Rc::ptr_eq`), the same shape used for other handle-like payloads.
- **`GlueTextArea` did not expose `wrap` / `code_mode`**, which the
  underlying builder supports.

## 1.0.0

**The rendering core was replaced.** The reactive arena, the render
walker, the `Element` enum and the 159-method `Backend` trait are gone,
succeeded by four crates: `runtime-world` (per-world signal arenas with
staged commits), `runtime-scene` (structural element model, `realize`,
`Host`, `Registry`), `runtime-vocabulary` (per-capability backend traits
and the builtin primitive handlers), and `runtime-shared` (the substrate
that outlived the walker — style engine, assets, animation, scheduling,
robot). `runtime-core` remains as the author-facing facade.

→ **[Upgrade guide: 0.5.x to 1.0](docs/migration-0.5-to-1.0.md)**

### Breaking

- **Writes stage until flush.** `set` no longer makes the value visible
  to the next `get()` in the same turn. Read-modify-write must go
  through `update`, whose closure now takes `&T` and returns the new
  value. This changes behaviour *without* a compile error — the upgrade
  guide's step 4 covers how to audit for it.
- **`T: PartialEq` bounds the whole signal handle**, not just the
  guarded `set` — creation and `get` included. Payloads without
  meaningful value equality need a pointer-identity impl.
- `Signal::new(v)` → the free `signal(v)`; `get_untracked()` → `peek()`;
  `batch(…)` and `update_if_changed(…)` removed.
- **`on_cleanup` in a component body now panics** — return the cleanup
  from an effect. Likewise creating signals/effects/memos, or calling
  free theme functions, inside an event handler: handlers run outside
  the world.
- **19 names removed from the `runtime_core` author surface** (of 396;
  the other 377 are unchanged). Full inventory in the upgrade guide —
  External-SDK authoring, custom-navigator authoring, `Owner` /
  detached-scope building, and three payload-serde functions that
  *moved* to `wire::payload_serde` rather than being removed.
- **`idealyst build --primitives=<list>` is a hard error**, and the
  `prim-*` cargo feature families are gone. Per-primitive registration
  in `handlers::register_builtins` replaces them.

### Added

- **Deferred handler registration** — `registry.defer::<P>()` at boot,
  `registry.register_deferred::<P, _>(handler)` from a lazily-loaded
  chunk, plus a `defer_registration` mailbox. Lets a heavy extension SDK
  stay out of the main bundle: measured 1278 KiB → 766 KiB on the
  in-tree fixture. Parking is opt-in per payload kind; an *undeclared*
  unknown payload still panics.
- `runtime_scene::realize_detached` for detached subtree construction.

### Fixed

- **The dev-server sidecar installed no monotonic clock**, so
  `now_micros()` read `0` and every tween resolved against t=0 —
  animations emitted a constant value forever while the wire flooded
  with updates. Affected `idealyst dev` in its default (runtime-server)
  mode only; `--local` was unaffected.
- Test files gated on a deleted cargo feature compiled to **zero tests**
  silently rather than erroring; the affected suites were restored.

### Unchanged

- **Wire protocol stays at `PROTOCOL_VERSION = 17`** — 742 declarations,
  byte-identical to 0.5.2. No dev/app lockstep upgrade needed.
- `ui!`, `jsx!`, `#[component]`, `stylesheet!`, the primitive set, and
  the `idea-ui` component library keep their spelling.

## 0.5.2 and earlier

See the version-pair guides in `docs/`:
[0.1 → 0.2](docs/migration-0.1-to-0.2.md) (navigation moved to the
outlet model) and [0.2 → 0.3](docs/migration-0.2-to-0.3.md) (reactive
surface unification).
