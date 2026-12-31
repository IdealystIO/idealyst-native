# Designing screens

Install `design-mcp` on PATH and register it with `idealyst mcp install --design`
in the project. Use `design-mcp --project DIR` to select another app.
For one release `idealyst mcp design` forwards to the same binary.

## Format 3

design-mcp writes and checks format 3: components, screens, token sets,
themes and apps as data, in the framework's own vocabulary
(docs/specs/3868-design-primitives.md). Format 2 and its kit tier are
retired with no migration (D-5): every tool refuses a format-2 file by
name. `design_preview` and the live preview draw with design-live's
interpreter. `design_preview`'s `theme` picks the mode (`light`, `dark` or `system`)
and `state` sets a component's props as model literals
(`{"checked": {"bool": true}}`). `design_preview --project-host` draws the file
natively: the project host's render op takes the same upload and controls
and draws it with the project's own components linked.

The files live under `design/`. Each file's kind comes from its `kind`
field, not its name.

| File | Kind | Holds |
| --- | --- | --- |
| `design/tokens.json` | `tokens` | The project's one token set: groups of `color`, `length` and `number` tokens. A style reads `{"token": "<group>-<token>"}` (`color-text-muted`). |
| `design/themes/<name>.theme.json` | `theme` | Values for the token set: shared `tokens`, `modes` (light and dark override what differs), `extends`, tone `tones` and `derive` formulas. |
| `design/<name>.component.json` | `component` | A declarative component: typed `props`, `sheets`, and a `body` of primitives, `app::<Name>` components, slots, `if`, `match` and `for` nodes. |
| `design/<name>.screen.json` | `screen` | A definition with no props that a route mounts. |
| `design/<name>.app.json` | `app` | `routes` (`id`, `path`, `label`, `screen`), `navigator` (`swap` or `stack`), `tokens` (the token set file), `themes` (theme files, or Rust themes by path) and `default_theme` (a theme's name; the first theme when absent). |

**Component names.** The first segment of a component path is its
namespace: `app` is this project, and every other namespace is a crate the
app depends on, spelled as Rust spells it, under the name the app's
`Cargo.toml` gives it (`idea_ui::Button`; with `ui = { package = "idea-ui" }`,
`ui::Button`, and `idea_ui::Button` names nothing). A bare name (`Badge`)
means only the project's component. The project's crate name is no
namespace of its own: with a crate `my_app`, its components and functions are
`app::Card` and `app::actions::save`, and `my_app::Card` is refused with a
message naming `app::Card`. `vocabulary` lists the project once, under `app`.
Every lookup takes the full path: an
`app::Card` that places `idea_ui::Card` is not a component placing itself. A
crate with two components of one name lists each by its full module path,
and `crate::Card` is then an error (`ambiguous-component`) naming both.
Generated code imports the second `Card` of a module under its namespace
(`use idea_ui::Card as IdeaUiCard;`).

**Components written in Rust.** In a Cargo project every tool reads the
components of the project and its dependencies from their source, with no
build (`design-source`). Only `cargo metadata` runs, for the dependency
graph. A folder with no `Cargo.toml` has the kit's, from the stock
vocabulary.
- A `#[component(declarative)]` one is placed like a design file's, without
  `"native": true`: `{"c": "idea_ui::Divider"}`. The previews draw it from
  its definition, in the project's theme. A placement may leave out what a
  Rust call may: a prop with no default that isn't `#[prop(required)]` starts
  from its type's `Default` (a sheet axis's `#[default]`). Where only code
  knows that default (a struct, a hand-written `impl Default`), the check
  asks for the prop (`missing-prop`).
- Any other is placed with `"native": true` (`not-declarative` without it).
  The stock renderer draws the kit's. The rest draw as the **native node
  box**: a dashed box with the path over "This node is native and not in the
  native node catalog." (`docs/design-live.md`). `vocabulary` with kind
  `component` marks each native component `draws` or `box` for the preview
  in use.
- A placement can name a public component of a direct dependency. A private
  one, or one in a crate the project has only through another, is refused
  with what to do about it.
- When a design file and a Rust component of the project have one name, the
  design file's is drawn and the check notes the duplicate.
- Rust is read only here. `design_check`, `design_preview` and the live
  preview take a component's path (`idea_ui::Divider`, or
  `src/ui/badge.rs::Badge`), `vocabulary` lists them, and `design_edit`
  sends you to the source file.
- A library's definition may read tokens the project's token set lacks. They
  draw at the library's own value in every mode, with one warning that names
  them (`library-token`); one with no such value draws as nothing
  (`unread-token`). A design file still has only its own token set.
- Source that can't be read is an error at its file and line (`rust-source`)
  for the designs that reach it.

**Themes written in Rust.** A theme whose modes are `#[theme]` fns
([styling](../../docs/styling.md)) is read the same way, from the project or
any crate in its dependency graph, with every mode it has.
- A design names it by path: `app::acme` for the project's,
  `idea_theme::idea` for idea-ui's. An app's `themes` and a theme file's
  `extends` take that path beside a file's name.
- It brings its own token set, so a theme file that extends one needs no
  `design/tokens.json`.
- With no theme file, the project's own Rust themes are the ones a design
  runs under. With theme files they are left out, being what
  `design_generate` made from those.
- It is read only here: `design_edit` can't change it. `vocabulary` with
  kind `theme` lists them with their files and lines.
- A value that isn't data (a call, arithmetic, `if`) is a `rust-source`
  error at its line, and the theme is missing until it is fixed.
- A theme with no `#[theme]` isn't seen. A definition that names its tokens
  gets `unread-token`, or `unknown-token` in a design file.

**`design_new`** takes `kind` `screen` (default), `component`, `app`,
`tokens` or `theme`.
- A screen or component starts from the primitives scaffold: one `view`
  with one sheet (`body` for a screen, `root` for a component), and a
  component's `view` places its `children`. The scaffold uses only tokens
  the token set has with the right kind, so it checks clean on any token
  set.
- The first file in a project with no token set and no theme also writes
  the starter `design/tokens.json` and `design/themes/default.theme.json`
  (light and dark modes, following the OS).
- A new theme extends the app's starting theme, or the project's first.
- `from` copies an existing format-3 file of the same kind under the new
  name.
- Nothing replaces an existing file.

**`design_edit`** applies ops all or none, and what an op adds (a record
type's fields, a sheet and its axes) is written in the order sent. The
file's kind picks the op set:
- Definitions take node ops: `insert`, `remove`, `move`,
  `wrap`, `set`, `unset`, `rename`, `set_field`. Whole parts change with
  `set_prop_decl`, `remove_prop_decl`, `set_sheet`, `remove_sheet` and
  `set_restyle`. The edit keeps `uses` filled with the registered actions
  the body calls.
- Token sets: `set_token`, `remove_token`, `set_name`.
- Themes: `set_token` and `unset_token` (shared, or with `mode`),
  `set_mode`, `remove_mode`, `set_tone_group`, `remove_tone_group`,
  `set_tone`, `unset_tone`, `remove_tone_member`, `set_derive`,
  `unset_derive`, and `set_field` (`name`, `extends`, `default_mode`).
- Apps: `set_route`, `remove_route`, `move_route`, `add_theme`,
  `remove_theme`, and `set_field` (`name`, `navigator`, `tokens`,
  `default_theme`).
An op that doesn't parse is answered with an example of that kind's ops.

**`design_check`** checks a definition against the framework manifest
and the project. It covers primitives, props, values, expressions,
tokens, sheets, slots, actions and routes, plus pass 1's limits: no
local state. Raw colours and sizes pass with a `theme-only` warning;
literal text in a body gets a `hard-coded-text` warning.
- Tokens and tone groups come from the theme the definition runs under:
  - the starting theme of the app that mounts it, or of the project's
    only app;
  - with no app and one theme, that theme;
  - with several themes and no app, only the tone groups and members
    every theme defines. The report says which.
- A token set's check also resolves every theme that fills it.
- A theme's check covers every token in every mode, `extends`, tone
  completeness and `derive`.
- An app's check covers its routes, screens, token set and themes, and
  checks each screen.
- A `call` or an `action` is checked against the project's
  `#[declarative_fn]` functions, with its argument types, read from the
  source. A folder with no Cargo project has none to check against, so an
  unknown function there is a warning.
- A data prop named `on_*` is refused (`data-prop-name`): wherever it is
  passed, an `on_` prop is read as an event's handler.
- A number given to a function is checked in the argument's Rust type
  (`number-type`): an `integer` prop is an `i32` and any other number an
  `f32`, and a literal must be one the type holds (`3` for a `u32`, not
  `2.5`). Nothing converts, so give the function the type it is passed.
  With no Cargo project, `design_generate` reads those types from the
  `#[declarative_fn]` markers under `src/`, following `mod` declarations
  from `lib.rs` or `main.rs`. A function reached only through a re-export
  or written by a macro isn't found there, and a number passed to it is
  written as a float.
- A native component's event carries what its field type says
  (`Event<(f32, f32)>` is two values, `payload.0` and `payload.1`). Where
  the catalog's type doesn't say, a handler that reads or passes on those
  values is refused (`native-payload`). The live drawing passes what the
  linked component passes, whatever the catalog says
  (`docs/design-live.md`).
- A choice, or a list of records, passed to a placed component has one
  Rust type on both sides. Where there can't be one, the pass is refused
  (`shared-type`):
  - both definitions pick a sheet arm with it, so each sheet makes its
    own axis type;
  - their keys differ, or are in another order. A choice otherwise goes
    to a prop that has all its keys and more, but one `enum` has one list.

  Instead, put a `match` node on the value and give the component a
  literal choice in each arm. The interpreter draws the refused pass;
  only the generated Rust can't say it.

An event prop holds one action, or a list run in order:

| Action | Does |
|---|---|
| `{"emit": "on_remove"}` | calls the definition's own event, passing the payload on as it is |
| `{"emit": "on_change", "args": [{"not": {"prop": "checked"}}]}` | calls it with a payload built here |
| `{"navigate": "settings"}`, `{"open_url": {"prop": "url"}}` | goes to a route id, opens a URL |
| `{"action": "toast.show", "args": [{"text": "Saved"}]}` | runs a registered action, listed in `uses` |
| `{"call": "app::actions::save", "args": [{"prop": "id"}]}` | calls a Rust function marked `#[declarative_fn]`; one segment (`"save"`) is a function of the definition's own functions file |

`args` read props, loop items, and the event's own payload: `{"arg": 0}`,
or `{"arg": 0, "field": "id"}` for a record. The drawing does nothing for
a function or action it doesn't link, and notes it. An event is declared
as the caller binds it (`on_change`), and one with several arguments names
them: `{"name": "on_drag", "type": {"event": ["number", "number"]},
"args": ["x", "y"]}`. Files written before `call` say `slot_fn`, which
still loads and is saved as `call`.

**`vocabulary`** reads the framework manifest and the project:
- `primitive` (default): the placeable primitives, and with `name` one
  primitive's props, events and what isn't data;
- `style`: style properties, states and breakpoints, and with `name` one
  property's value shape;
- `type`: an enum's variants or a struct's fields;
- `token`: the token set and the tone groups;
- `theme`: the themes, files by name and Rust ones by path, with their
  modes;
- `component`: the components a definition can place, grouped by namespace:
  the project's (`app::<Name>`), and its dependencies' declarative ones and
  those placed with `"native": true`, each marked `draws` or `box`: whether
  the preview's renderer (the stock one, or the project host) has it. With
  `name`, one component's props, its file and line, whether it is declarative,
  and for a native one the same mark as `preview`;
- `declarative`: every declarative component of the project and of all its
  dependencies, direct or not, grouped by crate, each with its file and line
  (`filter` narrows it);
- `icon`: icon names.
`skill`, `recipe` and `rule` read the Rust design advice, as
`design_guide` does.

**`design_generate`** writes a format-3 design as Rust under
`src/design/` (`design_codegen::v3`), after the file checks clean:
- A definition gives one module (`badge.rs`): a `#[component(declarative)]`
  fn in the simple subset the lowering reads back, with inline props,
  one `ui!` body, `if let Some(x) = x`, `match`, `for … , key = …`,
  f-strings in `text` and every `select` written inline as `if … else …`.
  Its sheets become one `component_styles!` (each sheet a slot, each axis
  declared once with its keys). A choice prop takes the axis type it
  drives (`BadgeTone`) or its own `#[derive(PropControl)]` enum
  (`BadgeSize`); a list of records takes a `#[derive(IdealystSchema)]`
  struct (`TabsTabsItem`). The project components it places are
  generated too. A choice or record list one definition passes to another
  is declared by one module and imported by the rest: the one whose sheet
  makes it, or else the placed component's.
- Every generate also writes the token module (`app_tokens.rs`): a
  `#[derive(Tokens)]` struct per group and per tone group, the set's
  struct with `#[tokens(tones)] ToneGroup` fields, a `#[theme]` fn per
  theme mode (`brand_light()`) and `install_<theme>()`. Values every mode
  shares are written once: the other modes, and a theme that extends
  another, take the rest with `..`. A `derive` formula is `derived!`, so its
  field is a `Derived<Color>`. A theme that extends a Rust one has every
  value written out. A token set or theme file on its own generates only
  this module.
- An event prop `on_change` is the parameter `change: Event<bool>`, or
  `on_change` when `change` is another prop, a function a handler calls
  or a Rust keyword. Its payload keeps the type its value has (a tab's
  record is `TabsTabsItem`, a placed component's payload is that
  component's), and gets one of its own only when no value gives it one.
- A handler is written as data: `on_click = remove`,
  `change(checked.not())`, `rename(id, payload)`, `[save(id), close]`.
  `payload` is what the event carries, `payload.0` one of several values,
  `payload.id` a record's field.
- `navigate` and a one-segment `call` are imported from the definition's
  slot module (`badge_slots.rs`), written once as stubs marked
  `#[declarative_fn]` and yours from then on. `app::actions::save` is
  called as `crate::actions::save`, and a registered action as
  `crate::action::<area>::<name>`; you write both.
- An app generates its routed screens as components; the app's own
  navigator has no format-3 codegen yet, and the result says so.
- What has no Rust spelling that reads back the same is refused with the
  node or prop named: local state, a token-typed prop, a number prop's
  `min`/`max`, a single record prop, literal images, colours and tokens
  in a body, a `{tone}` template in a sheet, a per-instance restyle, a
  payload inside a larger value, and one value passed to two events or
  components whose generated Rust types differ.
- `check=true` compiles the result. The round trip,
  `lower(codegen(D)) == D`, is tested on `crates/design/fixture/v3/`
  (`tests/round_trip.rs`), whose modules are part of that crate.

## Live preview

The first tool result that writes or shows a model (`design_new`,
`design_edit`, `design_get`, `design_check`, `design_preview`) starts the
project's live preview and ends with its address, for example
`Preview: http://127.0.0.1:4390/#design/settings.screen.json`. The session
that starts the server also opens that page in your default browser
(`open`, `xdg-open` or `start`). Nothing else to run.

- **Opens once.** A session opens the page only when it starts the server
  itself, and at most once. Finding a server already running opens
  nothing. If the browser can't be launched, the result says so and the
  tool call still succeeds. Pass `--no-open`, or set `DESIGN_MCP_OPEN=off`
  (also `0` or `false`), to keep the preview without opening it.

- **One server per project.** It listens on 127.0.0.1 only, port 4390 or
  the next free one, and records its address in
  `.idealyst/design-preview.url` (the directory gets a `.gitignore` of
  `*`). Another design-mcp session on the same project, or
  `design-mcp serve`, finds that server and reuses it. The server lives
  as long as the session that started it. When it goes, the next result
  from any session starts a new one on the same port, and an open tab
  reconnects by itself.
- **Frame.** Three panes: the file side (240 wide), the stage with its
  footer, and the settings pane (320). The footer's two panel buttons hide
  and show the side panes. Below 1024 pixels the settings pane starts
  closed and lies over the stage, which keeps its size (below 640 it takes
  the whole screen). Below 768 the file list and the stage take turns: the
  list first when no file is open, and the footer's files button goes back
  to it. The panes meet at one rule each. When the footer's two ends don't
  fit on a row the pickers wrap under the widths, and on a phone they are
  always the second row and share it: no control covers another, and a
  picker's value is cut with an ellipsis before that would happen.
- **File list.** The **Files** tab lists apps, screens, components and
  theme files under `design/` in groups (up to 500, from four levels deep
  below it, skipping
  `target`, `node_modules` and hidden directories), with a filter field.
  Arrow keys move over the rows, Enter opens one and Escape clears the
  filter. Opening a row or moving the cursor keeps keyboard focus where it
  is. A row carries one mark, the first that applies: **Can't read**,
  **Format 1** or **2**, **Error**, **JSON** (a JSON component in a project
  whose components are Rust), or a dot for a file written since it was
  last open here. The URL hash names the open file, so back, reload and a
  shared link agree. A hash naming a file that isn't listed says so and
  stays.
- **Dependency crates.** Between Components and Themes, a group for each
  crate the designs can place from, under the name `Cargo.toml` gives it,
  with its public components. They start closed, the browser remembers which
  you opened, and a filter match opens its group. A row opens the component
  by the path that places it (`#idea_ui::Divider`), its tooltip adds the file
  and line, and **Copy for your agent** copies that path. **Rust** marks one
  with no declarative definition: it draws as itself, or as a labelled box
  when the renderer doesn't link it. Props whose type the format lacks are
  named under the others ("Set in Rust: `on_layout`"). Follow edits never
  opens a library's component.
- **Stage.** One `<iframe>` of the renderer per width, each laid out at its
  real width and scaled down to fit, with a caption such as `Phone · 390 ·
  50%`. Behind a design that paints no page of its own, a frame shows the
  theme's page colour (the `color-background` token) in the mode it draws.
  When nothing can be drawn the stage says why: no file open, an
  empty project, a deleted file, a format 1 or 2 design, a renderer that
  won't start (with **Try again**; opening another file tries again too),
  or errors on the first load. A theme
  file has no frames.
- **Errors.** A save that can't be drawn leaves the last good drawing up,
  dimmed, with an alert over its foot that moves nothing. The alert lists
  up to three errors with their places, counts the warnings, offers **Copy
  for your agent**, and **Open** for the file the errors are in when it is
  another. The renders' browser-only ResizeObserver warnings never raise it.
- **Live.** The page redraws within about half a second of each save, from
  `design_edit` or any editor. That includes a `.rs` file of the project, a
  workspace member or a path dependency, with no compile; one that can't be
  read raises the alert with its line and leaves the last good drawing. An open render takes each revision in
  place, keeping its state, scroll and in-app route where the model still
  declares them. Changing an app's routes, navigator or theme draws it
  fresh. When the server stops answering for two seconds the footer says
  "Disconnected · retrying", and everything reloads once it is back.
- **Follow edits** (at the foot of the file side, on by default). The page
  opens each design as it is written: an app before a screen before a
  component. It stays on the open design when that was one of them, or
  when what was written is a component it places, and shows the open app's
  route when that route's screen changed. It holds still while a control in
  the settings pane has focus and for five seconds after a render is used.
  After a jump, a toast at the top of the window offers **Go back**, which returns and turns Follow
  edits off.
- **Widths.** The footer offers **Both** (the default: phone 390 and
  desktop 1280 side by side, one scale), **Phone**, **Desktop**, **Fit** and
  **Custom**, whose field takes 240 to 3840 pixels and applies on Enter or
  on leaving it. On a phone, Both stacks the frames and **Fit** is the
  starting choice.
- **Modes and themes.** When the theme has a light and a dark mode, the
  footer's mode select offers **System** (the default, following the OS),
  **Light**, **Dark**, **Light + dark** and then, under a rule, any other
  modes of the theme by name. All but Light + dark re-tint the renders in place, so
  state and scroll stay. Light + dark draws each width in both modes. When
  the design offers several themes (the app's, or every theme in a project
  without an app), a theme select joins it and also switches in place. Each
  select leads with an icon (`sun-moon`, `palette`).
- **Apps.** Point the page at an `*.app.json` and it assembles the route
  screens itself, exactly as `design_preview` does. The footer's route
  picker chooses the screen. There is one current route for the page: a
  `navigate` or `back` pressed in any render, the picker and Follow edits
  each move every render and the picker together. A renderer with no page to
  tell (`design_preview`'s) navigates itself.
- **What the browser keeps.** Per project: the width choice, Custom's
  width, which side panes are open, Follow edits, and the revisions last
  seen. The mode, theme and prop values last while the page is open.
- **Drawing.** A file draws with design-live's interpreter, with
  the project's token set and themes. The upload the page gets holds the
  file, every declarative component it places (the project's and its
  libraries'), the library tokens they read, the app it runs under, the
  token set, the themes and the framework manifest, and the page watches
  every file under `design/` and the Rust it reads. It also holds `field_order`, the declared
  order of the root's record fields, which the sorted JSON of the
  definitions loses.
- **Copy for your agent.** The settings pane's head, the error alert and a
  format 1 or 2 file each copy a reference naming the file and definition,
  an app by its own name (with its theme and mode, Light + dark as
  `light and dark`, or its errors). When the clipboard refuses, a toast shows the
  text to select.
- **Props.** The settings pane's **Props** tab lists the open component's
  props in the definition's order, each with a control for its type: a field
  (`text`), a switch (`bool`; an optional one is Unset, On or Off), a number
  field with the prop's limits, segments or a select (`choice`, the picked
  theme's `tone` members, `token`), a searchable list of lucide names or of
  the project's images (`icon`, `image`; any other text is taken too), the
  fields of a `record` in their declared order, and a `list` of items that
  open one at a time. A value set there goes to every render and is kept for that file while the
  page is open; **Reset** returns one prop to unset and **Reset all** every
  prop and event. A screen or app has no props; **Placed here** lists the
  project components the open file places.
- **Samples.** On at first. A prop that would otherwise draw nothing (a
  `text` or `list` with an empty default, `label` props included, or a
  required prop) holds a value made from its name, such as "Remove label" or three list items. A set value wins
  over a sample, and **Copy for your agent** leaves samples out. When a
  drawing shows nothing and samples are off, the stage offers **Turn samples
  on**.
- **Events it sends.** Each optional event has a switch, all on at first:
  off draws the component with nobody listening, as `is_set` reads it. A
  required event is always bound. Below both tabs, **Events** logs what a
  render reports, newest first, as `on_change(true)`, with `→ checked` when
  the event's `updates` prop took the value (so a placed controlled
  component responds to clicks), "not run here" for a call into Rust, and
  `×n` for repeats. It keeps 100 lines.
- **Theme tab.** The settings pane's other tab shows the picked theme's
  values, grouped by the token set's groups in the file's order, then its
  tone groups (a tone opens to its tokens). A colour has a swatch per
  light and dark mode and shows the hex of the mode being drawn; a spacing
  length has a bar, a radius a box with that corner (`{"full": true}`, or 999
  and up, reads `full`), a type length "Aa" at its size. A colour with
  alpha sits on a checkerboard. A derived value shows its formula, and one
  that changed while the page was open says what it was. Over 60 tokens a
  field finds one. Pressing a row copies `<theme file> › <token> = <value>
  (<mode>)` for your agent; nothing can be edited. A theme that no longer
  checks shows its last good values under an alert like the stage's: three
  errors, each its place over its message, **Copy for your agent**, **Open**
  the file an error is in when that is another one, and the warnings' count.
- **Token and theme pages.** Opening a row under Themes draws a page on the
  stage: colours as cards split by mode, other groups as columns of the
  tab's rows, and the tone groups. A theme's page shows its summary and
  token counts (and **Default** on the project's default theme); the token
  set's page shows the default theme's values and names a theme that gives
  a token none ("Not set in night"), though that makes the theme fail its
  check. A default theme with errors and no earlier good save shows its
  values as they resolve, under "AppTokens has errors". Each value copies as it does in the
  tab, and **Copy for your agent** copies the file's path.
- **Images.** The renders draw images from the project's `assets/`
  folder, named `/assets/<name>` in a model, and from any `https://`
  address. Set either as an `Image`'s `src` or the `image` primitive's
  `src`, for example `{"text": "/assets/hero.jpg"}`. Plain `http://`
  images and other pages' scripts stay blocked. `design_preview` draws the
  same images, and waits up to 5 seconds for them before taking its PNGs.
- **Images panel.** The file side's **Images** tab. Drop image files
  anywhere on the page (the tab opens), or use **Add image**; a phone has no
  drop zone. Files upload one at a time into the project's `assets/` folder,
  and each refusal stays until dismissed. Images are listed newest first,
  each with a thumbnail, its name, pixel size and file size, who uses it
  ("Used by Home" opens Home; several open a menu), and under them **Copy for
  your agent** and a **Copy path** button. The reference reads like
  `/assets/hero.jpg (1600×900)`. Over 20 images a field finds one.
  Uploading only stores the image: the agent places it, from the pasted
  reference or from `design_asset` (`{"op":"list"}`), which lists every
  image under `assets/` with its size and the nodes that already use it.
  The panel follows the folder, so a file copied in by hand appears too.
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
preview off; then nothing opens either. `serve` never opens a browser.

**The project's own components.** Declarative ones draw from their source as
soon as they are saved. One written in Rust that isn't declarative has to be
compiled, so it shows as a labelled box until the page's **Build** is
pressed. That builds a copy of the renderer with the project linked, for the
web, with the project's `idealyst` command.

- The first build takes minutes and a few gigabytes of disk (a small app: 96
  seconds and 1.5 GB), so it is never started for you. Deleting the project's
  `target` asks again.
- After that, a save that changes hand-written Rust, a `Cargo.toml` or the
  lockfile builds by itself while a page shows a design that needs it (a small
  app: 3 to 8 seconds). The old drawing stays until the new one is ready, and
  the frames then reload with the same props, route, theme and mode. An edit
  to a declarative component, a sheet or a theme builds nothing.
- When it doesn't compile, the page lists the errors and the last good
  renderer keeps drawing. A component that panics is boxed with its message,
  and the rest of the design draws; **Try again** draws it as itself.
- The server needs `idealyst` on its `PATH` and Rust's
  `wasm32-unknown-unknown` target. The page says which is missing and the
  command that installs it.
- The renderer comes from the project's framework release and the page from
  design-mcp's. When they are too far apart, the page says which to update and
  the stock renderer draws.
- A generic component, or one from a crate that no Rust in the project uses,
  stays a box after a build.
- A file that Rust includes by macro (`include_str!`), or that a build script
  reads, starts no build by itself.

The components run in the page, their handlers and timers too, but can't reach
a server: the frame fetches nothing outside the preview's own origin except
`https://` images.

`design_edit` starts with a note when the file changed on disk since
this session last read or wrote it (another agent, or an editor). The
ops still apply to the newer file. Re-read it before more edits.

### What the server and renderer give the page

The data behind the studio design (spec 3868 §5.15, S-1 to S-11).

- **The project renderer** (`/live/project`). A `renderer` event says how it
  is: `state` (`none`, `building`, `ready`, `behind`, `failed` or
  `unavailable`), the `id` of the newest finished build, whether the next
  build is the `first`, the last build's `error` and `problems`, and
  `old_inside`, the hand-written components with an older copy of a
  declarative one in them. `POST /renderer/build` asks for a build, with the
  upload token. A build is served at `/renderer/<id>/render.html`, with the
  stock renderer's content policy.
- **The native node catalog.** The `renderer` event's `natives`,
  `{"stock": […], "project": […]}`, lists what each renderer the studio can
  draw with has, by the paths a placement uses. The project's is read from the
  built module.
- **Which renderer a design needs.** A `revision` event's `renderer` is
  `project` when the drawing reaches a native node the stock renderer lacks,
  else `stock`.
- **The file list** (`/live/project`). Each design entry also has `name`,
  `format`, `errors` and `revision` (it changes on each save). The token set
  and theme files are listed apart, each with its problems, a theme with its
  resolved values and the token set with its `groups` in the file's order.
  Each image in an `assets` event has its file's `modified` time. `crates`
  lists the dependency crates: `name`, `package`, `version` and the public
  `components`, each with its `path`, `file`, `line`, `errors` and whether it
  is `declarative`.
- **A Rust component's upload** has `rust`: its `path`, `file`, `line`,
  whether it is `declarative`, and `rust_props`, the props the format has no
  type for.
- **Theme values.** A format-3 upload carries `resolved`: for every offered
  theme, each mode's values, which theme of the `extends` chain set each one
  and the `derive` formula of a computed one.
- **Problems.** A `problem` event also carries `problems`, one record per
  finding (`severity`, `rule`, `file`, `node` or `line`/`col`, `message`),
  warnings included.
- **Events.** A frame's `control` takes `{"events": {name: bool}}`. `true`
  binds a listener to the component's optional event (its `is_set` reads
  true), `false` leaves it unset and unheard, and a required event is always
  bound. A frame starts with the optional events unbound unless its request
  binds them, which is also how `design_preview` draws.
- **Calls.** A call the interpreter can't make (a Rust function, an action
  it doesn't register) reaches the page as `{"call", "args"}` each time it
  runs.
- **Nothing to see.** After each draw a frame reports `{"visible": bool}` to
  the page's `design_drawn` hook: whether anything in it shows with an area.
- **Seat.** The studio's upload draws a component with 24 px of padding.
  Screens, apps and `design_preview` are edge to edge.
- **Paper.** A format-3 frame with a theme paints its page with the
  `color-background` token of the mode showing, so a mode or theme switch
  repaints it. A token set without that token leaves it clear, and a screen
  or app with no theme keeps the renderer page's own colour.
- **Routes.** A `navigate` or `back` in a frame reaches the page's
  `design_event` hook as `{"navigate": id}` and changes nothing in the frame.
  The page keeps the current route and the ones left for it, and sends
  `{"route": id}` to every frame's `control`.

The page is the `design-studio` web app (idea-ui and idea-ui-layout). Its
words are [`DesignLabels`](studio/src/labels.rs), with the Images panel's
`AssetsLabels` and the theme surfaces' `ThemeLabels` among its fields.
Each render is its own `<iframe>` of a renderer, the stock one or the
project's, because a
render must see its own viewport width for breakpoints, a design's theme
must not recolour the page, and on web a component panic ends only the
frame it happens in. Its server routes and event formats are documented
in [`mcp/src/live.rs`](mcp/src/live.rs).

## Arguments, project mode and the preview's assets

Pass an array of objects to `design_edit`, for example
`"ops":[{"op":"remove","id":"title"}]`. Quoting the array or an entry
rejects the entire request before any file changes.

`--project DIR` sets the project (default current directory). Without
`--project-host` the tools build nothing: they read the components of a
Cargo project from source, and elsewhere know the stock kit's. `design_preview` needs Chromium: install it or
point `IDEALYST_BROWSER` at its executable. It takes `path`, and
optionally `route` (an app's route id or path), `widths` (default 390 and
1280), `theme` (the mode), `state` (the opened component's props) and
`image:false` to leave out the PNGs.

Use `design-mcp --project-host --project DIR` for the real app
components, source checks, theme and native previews. It compiles a small
host crate with the project linked, and compiles it again only when
hand-written Rust changed in any crate of the workspace, or a `Cargo.toml` or
the lockfile did. An edit to a declarative component, its sheet or a
`#[theme]` draws with the host that is running. The first project
operation runs `cargo metadata`. If discovery fails, project tools report
the cause and include Cargo's stderr when available. If the client
launches with a reduced environment, set `CARGO_HOME` and `RUSTUP_HOME` to
your toolchain directories in the client's MCP server `env` and ensure its
`PATH` includes Cargo. Restart the server after correcting the project
path or environment.

The renderer's drop page takes one format-3 upload (the JSON the live
preview sends its renders); the browser reads the file locally.

For a release, run `crates/design/preview/package.sh` at the workspace
root with the Idealyst CLI on PATH. It builds the renderer and the live
preview's studio (`studio/`), writes the kit's own definitions into the
vocabulary (`preview/src/stock.rs`), and fails when the vocabulary lists a
component whose preview the renderer's wasm doesn't export (its crate must
be named in `preview/src/web.rs`). Serve the resulting
`target/debug/preview/<kit>/` as a static site and install the same
directory as `preview/<kit>/` beside the design-mcp executable, where
`<kit>` is the idea-ui release (`design_model::stock::KIT`). Serve wasm as
`application/wasm`. The native vocabulary generator and web renderer must
use the same checkout. After packaging, exercise the installed app with
`cargo test -p design-mcp -- --ignored --nocapture`. The Chromium tests
among them (`src/browser.rs`, `src/live.rs`) read the assets at
`target/debug/preview/<kit>/`, so package into the default output
directory first, and again after changing the studio or renderer. They
drive headless Chromium (`IDEALYST_BROWSER` picks one).

The renderer's page (`render.html`) draws uploaded designs, so it has a
Content-Security-Policy with no eval: `new Function` and `eval` throw there.
`mcp/page/render-head.html` holds the policy and the page's error hooks, and
`mcp/page/frame.js` the page script that `preview/src/web.rs` calls;
`preview/stage.py` puts both into the stock renderer. A change to what the
renderer and the page around it say to each other raises
`design_model::stock::PROTOCOL`, which each frame reports.

## Design guidance

The guidance is Rust design advice for hand-written idea-ui apps. Use `design_guide` with `kind: "search"` and a query such as
`"ListStates"`. For `skill`, `recipe` or `rule`, omit `name` to list
entries or supply a slug to read one. Try the `states` skill,
`settings_form` and `collection_states` recipes, and the `failed-state`
rule. These kinds also work in `vocabulary` with a substring filter.
Guidance is embedded and needs no preview host build.

When changing the kit rules, copy `crates/ui/idea-ui-layout/RULES.md`
to `crates/design/mcp/RULES.md` for packaging. The fixture's `guide`
test checks the files match.
