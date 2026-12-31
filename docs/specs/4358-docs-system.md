# 4358 Docs system

| | |
|---|---|
| Status | Implementing (approved, D-8 and D-11) |
| Version | 0.4.1 |
| Author | "Idealyst docs system" session, Opus 5.6 |
| LumiTask | #4358 https://lumitask.app/lumi/idealyst/p/4358 |
| Design | Section 5, UI-1 to UI-7. [Mockups](https://claude.ai/artifact/3YcNejqKsTnSdV8yyndDhg), private to Nicho |
| Estimate | About 7 h of worker time and 1.5 h of review. A guess: builds and page writing dominate, and nothing similar has been measured. |

Proposal: [docs-system.md](../proposals/docs-system.md). Declarative
components: [spec 3868](3868-design-primitives.md).

## 1 Summary

**Problem.** Idealyst has no published docs. The text that exists is in
three overlapping sets (32 MCP guides, 29 pages in `websites/docs`, the
course), and most SDKs have only a README. Writing a page by hand means
rebuilding its layout each time, and nothing keeps its code samples working.

**Who it's for.** People learning and using idealyst; the people and agents
who write its docs; agents that read them through the MCP.

**Goals.**
- A docs page is a declarative component: compiled on the site, readable as
  data by tools, and written out as markdown for the MCP.
- A kit owns all layout, so a page only says what it contains.
- One docs crate per SDK, runnable alone, combined into one site by adding
  it to a list.
- Every Rust sample is compiled, and the live ones run on the page.
- Three finished pilots: core reactivity, `storage` and `charts`.

**Non-goals.**
- The other SDKs, and the other 29 guides. They follow once Nicho has
  reviewed the pilots.
- Retiring `websites/docs` and `websites/docs-macro`. Decided (D-4), but it
  waits for the remaining guides to move.
- Deploying to docs.idealyst.io: domain, hosting, CI.
- An interpreted site (D-3), versioned docs, and editing code on the page
  (the course's Fiddle).
- idea-ui's component reference, which stays in `websites/idea-ui-docs`.
- Publishing the kit for third-party SDKs.

## 2 Feature description

A docs crate has three kinds of file: `docs.toml`, which lists its pages;
declarative pages, built from `docs-kit` components; and examples, which are
normal components, one per file.

`docs-build` reads those files from the crate's `build.rs`, without compiling
them. It uses the same lowering as `#[component(declarative)]`
(`runtime_macros_declarative::lower_component`), checks the page rules, and
writes a Rust index: routes, titles, headings, search text and example
sources. The site and the single-crate runner draw their sidebar, contents
list and search from that index. The same reader writes pages out as
markdown, into the guide files the MCP already serves.

```rust
#[component(declarative)]
pub fn StoragePage() -> Element {
    ui! {
        DocPage(title = "Storage", summary = "Keep small values between launches.") {
            Install()
            Section(id = "save", title = "Save a value") {
                Prose(md = r#"Read it once with `get_now`, then write it in the handler."#)
                Example(file = "saved_count") { SavedCount() }
            }
            Platforms(web = "localStorage", ios = "NSUserDefaults")
        }
    }
}
```

### 2.1 Business rules

- **BR-1** Every page MUST be a `#[component(declarative)]` whose top node is
  `DocPage`. State, effects and SDK calls go in a normal component placed in
  the page.
- **BR-2** Rust shown to a reader MUST come from a compiled file under
  `src/examples/`. A `rust` fence inside `Prose` fails the build. Shell,
  TOML and output fences are allowed.
- **BR-3** The source under a live example MUST be the file that defines the
  component running above it.
- **BR-4** Page text MUST be in the site's static HTML. Pages are therefore
  not lazy. An example MAY be lazy, and MUST be when it brings in an SDK's
  drawing handler (D-5).
- **BR-5** A broken page fails the docs crate's build, with the file and line:
  a missing example, a duplicate section `id`, a link to a page or section
  that doesn't exist, a `Figure` with no `alt`.
- **BR-6** An SDK's first page MUST have `Install`, at least one `Example` or
  `Code`, `Platforms`, `Api`, and a section with the id `limits`.
- **BR-7** Text written for a guide has one source, the page. A guide file
  that no longer matches its pages fails a test.
- **BR-8** Core pages' examples MUST use only the framework's primitives. The
  site's own frame may use idea-ui.
- **BR-9** Copy follows the house style: say how it works, show real syntax,
  no comparisons at another framework's expense, no benchmark numbers.
- **BR-10** Docs crates, the kit and the site are `publish = false`.

### 2.2 Use cases

- **UC-1 Learn an SDK**
  - Actor: a reader on the site.
  - Steps: opens Storage from the sidebar or a search; reads; uses the live
    example; copies its code.
  - Result: the example works in the page, and the copied file compiles in an
    app that has the dependency.
  - Fails when: an example's chunk doesn't load → its box shows an error and
    a Retry button, and the text and source stay readable.
- **UC-2 Read an example that can't run here**
  - Actor: a reader on a platform the SDK doesn't support.
  - Result: the box names the platforms it runs on, above the same source.
- **UC-3 Write a page**
  - Actor: a person or an agent adding docs.
  - Steps: adds a page file and a `docs.toml` entry; checks it with
    `design_check`; runs the crate alone with `idealyst dev`.
  - Result: the page appears with its route, sidebar entry, contents list and
    search entries, with no layout code written.
  - Fails when: a rule in 2.1 is broken → BR-5's build error.
- **UC-4 Add an SDK to the site**
  - Steps: adds the crate to the site's dependencies and to its one list.
  - Result: its pages, routes and search entries are on the site.
- **UC-5 Read a page through the MCP**
  - Actor: an agent calling `describe(kind: "guide", name: "storage")`.
  - Result: markdown with the page's text, full example sources, the platform
    table and the API table. No layout names appear in it.
- **UC-6 Find a page**
  - Steps: types in the site's search box.
  - Result: matching pages and sections, titles ranked before body text.
  - Fails when: nothing matches → the box says so.

## 3 Data model

None.

## 4 API

### 4.1 Existing pieces

| Piece | Use | Change |
|---|---|---|
| `runtime_macros_declarative::lower_component` | page function → definition | Reused as is |
| `crates/tools/docs-app/src/source_extract.rs` | how to slice source from `syn` spans | Copied from for `Api` |
| `markdown::Markdown` (`code_block`, `on_link`, `MarkdownSlotStyles`) | draws `Prose` | Reused as is |
| `codeblock` (`code_block`, `rust::Palette`) | draws sources | Reused as is |
| `view(anchor)`, `link(anchor)` | section links | Reused as is |
| `idea_ui_nav::AppShell`, the swap navigator | the site frame | Reused as is |
| `websites/idea-ui-docs/src/shell.rs` scroll spy | the contents list's active entry | Copied from |
| `Registry::defer`, `canvas_native::register_from_chunk` | canvas handler out of `main.wasm` | Reused as is |
| `GuideEntry` and `crates/mcp/catalog/build.rs` | serve guides to agents | Reused as is |
| `idealyst build --web --ssg` | static export | Reused as is |

### 4.2 New and changed

- **API-1 `docs.toml`**, at the root of a docs crate.
  ```toml
  title = "Storage"
  group = "Data and files"      # sidebar group
  kind = "sdk"                  # "sdk" or "core"; "sdk" turns on BR-6
  sdk = ".."                    # path to the SDK crate, for Install and Api
  sdk_parts = ["../core"]       # optional: crates the SDK re-exports from
  path = "/sdk/storage"         # route prefix

  [[page]]
  component = "pages::overview::StoragePage"
  slug = ""                     # joined to path; "" is the first page
  guide = "storage"             # optional: the guide this page is written to
  guide_title = "Storage"       # on a guide's first page only
  guide_order = 76              # on a guide's first page only
  tags = ["persist", "key-value"]
  ```
  Pages are listed in reading order. Several pages MAY name one guide; they
  are joined in order. An unknown key is an error. `Api` finds an item in a
  crate of `sdk_parts` only if the SDK re-exports it (D-15).
  Serves: UC-3, UC-5.
- **API-2 `docs_build::generate()`**, called from a docs crate's `build.rs`.
  - Input: the crate's `docs.toml`, page files, example files, and the source
    of the crate `sdk` points at.
  - Output: `OUT_DIR/docs.rs` with `pub fn docs() -> docs_kit::DocsCrate`.
  - Errors: panics with every problem found, each as `file:line: message`.
  - It MUST emit `rerun-if-changed` for each file it read.
  - Serves: UC-3, BR-2, BR-3, BR-5, BR-6.
- **API-3 `docs_kit::include_docs!()`** includes that file in the crate's
  `lib.rs`. Serves: UC-3.
- **API-4 `DocsCrate`**: `title`, `group`, `kind`, and
  `pages: &'static [Page]`. `Page` has `route: Route<()>`, `title`, `summary`,
  `headings: &'static [(id, title)]`, `search: &'static str`,
  `sources: &'static [(file, text)]`, `api: &'static [ApiItem]`,
  `links` (the pages its text links to), `sdk` (the crate it documents),
  `platforms: Option<&'static [&'static str]>` (the props the page's
  `Platforms` sets; `None` when it has no `Platforms`, which means all) and
  `body: fn() -> Element`. The site provides the open `Page` to the
  components in it. Serves: UC-1, UC-2, UC-4, UC-6.
- **API-5 `docs_kit::site(crates: Vec<DocsCrate>, hero: Option<Hero>) ->
  Element`**: the whole site. `Hero { file, source, body: fn() -> Element }`
  is the example on the home page (UI-7). `websites/docs-site` calls it with
  every crate; a docs crate's `main.rs` calls it with its own and no hero.
  Serves: UC-3, UC-4.
- **API-6 Registration.** Each docs crate has a
  `register_scene_extensions<H>`, which on web defers the kinds its lazy
  examples install. `docs_kit::register` installs `markdown` and `codeblock`.
  The site's hook calls all of them. Serves: BR-4.
- **API-7 Kit components.** Props are `String` unless noted.

  | Component | Props | Kind | As markdown |
  |---|---|---|---|
  | `DocPage` | `title`, `summary`, children | declarative | `#`, then the summary |
  | `Section` | `id` (static), `title`, children | declarative | `##` |
  | `Prose` | `md` (static) | native | itself, links rewritten (API-9) |
  | `Example` | `file` (static), children: one component | declarative around a native source view | the file in a `rust` fence |
  | `Code` | `file` (static) | native | the same |
  | `Figure` | `alt` (static, required), children | declarative around a native frame (API-12) | the `alt` text |
  | `Platforms` | `web`, `ios`, `android`, `macos`, `windows`, `linux`, each `Option<String>` | declarative | a table; an unset one is "Not supported" |
  | `Install` | `register: Option<String>` (static) | native | a `toml` fence, and the registration line |
  | `Api` | `items` (static): comma-separated public names of the SDK | native | a heading, signature and doc per item |
  | `Note` | `kind` (`info`, `warning`), children | declarative | a quote |

  Serves: UC-1, UC-2, UC-5.
- **API-8 `ApiItem`.** `docs-build` finds each name in the SDK's source and
  keeps its signature and doc comment, plus a trait's methods, a struct's
  public fields, an enum's variants, or a component's props. A name that isn't
  public or doesn't exist is an error. Serves: UC-1, BR-5.
- **API-9 `cargo run -p docs-build -- export`** writes every page that names a
  guide to `crates/mcp/catalog/guides/<guide>.md`, with the front matter
  `build.rs` reads today and a `# generated from …` comment line inside it. A
  link to a page that has a guide becomes `[[guide]]`; a link to any other
  page becomes its text. `export --check` writes nothing and fails when a file
  differs. Serves: UC-5, BR-7.
- **API-10** `storage` in `crates/mcp/catalog/src/sdks.rs` names its own guide
  (`guide = "storage"`), as `charts` already does. Serves: UC-5.

- **API-11 `docs_kit::lazy_example!(revenue_chart::RevenueChart);`**, in
  `src/examples/mod.rs`. It defines a plain component of the same name that
  places the lazy one with the kit's loading and failed views (UI-3). Pages
  place that one. `docs-build` still matches the page's `file` to the lazy
  component's own file (BR-3). The example takes its own height (D-16).
  Serves: UC-1, BR-4 (D-9).
- **API-12 `docs_kit::figure_playing() -> ReadSignal<bool>`**, read by a
  figure's drawing. `Figure` provides it. It is false while paused, off screen
  or under reduced motion. `docs_kit::figure_caption(text)` sets the caption.
  Serves: UC-1 (D-10).

## 5 Design

Mockups: [Docs site mockups][mock], private to Nicho until he shares them. The
first frame works: open pages, use the examples, search, change the theme and
the width. Every other state is drawn below it. Where a frame and this text
differ, this text wins. Its code samples and platform details are drafts.

[mock]: https://claude.ai/artifact/3YcNejqKsTnSdV8yyndDhg

Sizes are logical px. Widths are the framework's breakpoints: phone below
640, tablet to 1023, desktop from 1024, wide from 1280.

**The idea.** The page is quiet, and examples are the loudest thing on it.
Yellow means "lit": the page you are on, the section you are reading, the
search result Enter will open, the step of a figure that just ran. It is used
for nothing else except the logo's tile.

**Theme** (`docs_kit::theme`)

- `app_theme!` over idea's `light_theme()` and `dark_theme()`, with these
  changes. Everything else is stock.

  | Token | Light | Dark |
  |---|---|---|
  | `intent.primary` `solid_bg`, `fg` | `#1a1a19` | `#f2f2f0` |
  | `intent.primary` `solid_text` | `#ffffff` | `#0e0e0e` |
  | `color.focus_ring` | `#1a1a19` | `#f2f2f0` |
  | `mark` (new, from a `tone!`) | `#EFDD74` | `#EFDD74` |
  | `on_mark` (new) | `#1a1a19` | `#1a1a19` |

- `mark` is only ever a fill or the 3 px bar in the contents list. Against the
  page it has 1.3:1 contrast, so whatever it marks also changes weight or text
  colour.
- Installed with `install_idea_theme_schemes`, so the static page paints right
  in light and dark. The theme button calls `set_idea_color_scheme`, saves the
  choice with `storage`, and keeps `data-theme` in step, as that function's
  docs describe. With nothing saved, the site follows the system.
- Face: Inter for text, the platform's monospace for code.
- Code colours: `rust::Palette::LIGHT` and `DARK`, with the light `comment`
  set to `#656d76`. The stock one is 2.8:1 on this ground. `Palette` is
  `#[non_exhaustive]`, so copy the constant and assign the field.

**UI-1 Site frame**

- Serves: UC-1, UC-4.
- Layout, desktop: `AppFrame` with a 264 px sidebar on `color.background` and
  the page on `color.surface`. There is no header bar. The sidebar holds, top
  to bottom: the logo tile and "idealyst docs" (opens home); a search button;
  the page list, which scrolls; and a foot with "GitHub" and the theme button.
- Layout, tablet and phone: a 56 px header with the menu button, the logo and
  name, search and theme. The sidebar is the drawer, 264 px wide. It leaves
  out the "/" hint.
- Page list: a heading per `group`, then its pages at 14 px, 32 px tall, 44 px
  in the drawer. A `core` crate lists its pages under the group. An `sdk`
  crate with one page is one row. With several, its title is a row that opens
  its first page, and its pages show indented under it while one of them is
  open.
- Folding: with six groups or fewer, headings are plain text. With more, each
  is a button with a chevron. Core and the current page's group start open.
- Order: core first, then groups and crates in the order the site lists them.

| State | What it shows |
|---|---|
| Current page | `mark` fill, `on_mark` text, medium weight, `aria-current` |
| Hover | `color.surface_alt` fill, full text colour |
| List taller than the window | It scrolls between the search button and the foot, with the current row in view on load |
| Drawer open | A scrim over the page. The scrim, Escape and opening a page close it |
| One docs crate alone | The same frame, with only that crate's pages |
| Unknown address | `StateMessage`: "Page not found", "It may have moved. Try searching for it.", button "Search the docs" |

| Control | Then |
|---|---|
| Search button, `/`, ⌘K or Ctrl K | UI-6 opens. `/` does nothing while a text field has focus |
| Theme button | Switches light and dark, and saves it |
| Menu button | The drawer opens |

- Copy: "Search", "GitHub". Accessible names: "Open the menu", "Search",
  "Change theme".

**UI-2 Page** (`DocPage`, `Section`, `Prose`)

- Serves: UC-1.
- Layout: one column, at most 720 px, padded 32 (16 on a phone). In order:
  the group name, muted, 14 px; the title, 40 px (32 on a phone); the summary,
  18 px, muted; the page's children; previous and next.
- Text is 16 px with a line height of 1.65, and at most 640 px wide. Examples,
  code, figures and tables use the full 720.
- `Section`: a 24 px heading with 48 px above it. 24 px separates blocks, 12 px
  separates paragraphs.
- Links in text keep the text's colour and are underlined. Yellow is not used
  for them, because it can't be seen as an underline.
- Contents list, wide: 200 px, to the right, staying in view. "On this page",
  then one link per section. The current one has a 3 px `mark` bar, full text
  colour and medium weight. Current is worked out as in
  `websites/idea-ui-docs/src/shell.rs`.
- Contents list, narrower: a closed `Collapsible` titled "On this page", after
  the summary. A page with fewer than two sections shows neither.
- Previous and next: links in reading order across the whole site, under a
  rule. The first page has no previous and the last has no next.

| State | What it shows |
|---|---|
| Before the app starts | The static page: all text and code, with examples in their loading state |
| Opened at a section's address | Scrolled to it, 24 px from the top |
| Link to a page in a crate this build doesn't have | Plain text, not a link. This happens when one crate runs alone |

- Copy: "On this page", "Previous", "Next".

**UI-3 Example** (`Example`, `Code`)

- Serves: UC-1, UC-2.
- Layout: one bordered box, 12 px corners. On top, the stage: `color.control`
  ground, at least 208 px tall, padded 32 by 20, the component centred. Below
  it on `color.surface_alt`: a row with the file name and "Copy", then the
  source at 13 px. Long lines scroll sideways inside the box.
- A component that has a width of its own is centred. One that fills, such as
  a chart, takes the stage's width.
- Source over 18 lines is folded to about 12, fading out, over a full-width
  button "Show all 32 lines". Opened, the button says "Show less".
- `Code` is the same box with no stage.

| State | What it shows |
|---|---|
| Running | The component |
| Loading | A `Skeleton` filling the stage. The source is already there |
| Failed to load | Icon, "This example didn't load", "Check your connection and try again.", outlined button "Retry". Retry calls `LazyError::retry` and shows loading |
| Not supported here | Icon, "This example doesn't run on Windows", "It runs on web, iOS and Android.", from API-4's `platforms` |
| Copied | The button shows a check and "Copied" for 2 seconds |
| Copy refused | The button shows "Couldn't copy" for 2 seconds |

- The stage keeps its height between loading, failed and running, so the page
  doesn't jump when a chunk arrives.
- Accessible names: the box is a group named after the file. The copy button
  is "Copy saved_count.rs".

**UI-4 Figure** (`Figure`)

- Serves: UC-1.
- Layout: a bordered box on `color.background`, 12 px corners. The drawing, then
  a row with a one-line caption for the current step and the play button.
- Boxes in a drawing are `color.control` with a `color.border_hover` line. The
  one that just ran turns `mark` with `on_mark` text, over 250 ms. Steps last
  1.5 seconds and repeat. Arrows run left to right, and top to bottom when the
  figure is under 560 px wide.
- WP-2's figure has three steps: "The handler writes to count.", "count holds
  the new value and knows who read it.", "Only the two readers of count run
  again." A third reader, of `name`, never lights.

| State | What it shows |
|---|---|
| Moving | Steps play. Button "Pause" |
| Paused | The current step holds. Button "Play" |
| Off screen | Steps stop, and go on when it is back in view |
| Reduced motion | The last step, still, with no button |
| Static page | The last step, still, with no button |

- The box is an image to a screen reader, named by `alt`. The caption isn't
  announced as it changes.

**UI-5 Reference blocks**

- Serves: UC-1.
- `Install`: the `Code` box with "Cargo.toml" as its name, and a second one,
  "src/lib.rs", when `register` is set.
- `Platforms`: a table with no header row, a rule between rows. Name in medium
  weight, then how it works there. Order: Web, iOS, Android, macOS, Windows,
  Linux. An unset one says "Not supported", muted. On a phone it keeps two
  columns.
- `Api`: per item, a rule, the signature in code colours, and its doc comment.
  Methods, fields or variants follow, indented beside a rule. An item with
  more than eight shows the first eight and "Show all 14".
- `Note`: a soft box with an icon, in the page's own text size. `info` and
  `warning` use idea's own tones.
- States: these are static text. `Api` on an item with no doc comment shows the
  signature alone.

**UI-6 Search**

- Serves: UC-6.
- Layout: a `Modal` 560 px wide and at most 480 px tall, 72 px from the top. On
  a phone it fills the screen and has a close button. The field, then results.
- A result is the title with the matched letters bold, then the group, or "In
  Storage" for a section. At most 20 are shown.
- The first result starts selected, with the `mark` fill. Up and Down move it
  and wrap, Enter opens it, Escape closes. Opening a result goes to the page
  or section and closes the dialog. The field is empty each time it opens.

| State | What it shows |
|---|---|
| Nothing typed | "Search the docs", "Try a page name, a function or a word from the text." |
| Results | Pages by title, then sections by title, then text matches |
| Nothing found | "No matches for “bluetooth”", "Check the spelling, or try a shorter word." |

- There is no loading or error state: the index is part of the app.

**UI-7 Home**

- Serves: UC-1.
- Layout, desktop: two columns. Left: the title, one sentence, a filled button
  and an outlined one. Right: a running example with its source open. Below,
  the title and summary of each page, in two columns under their group's name:
  every core page, and the first page of each SDK. On a tablet the example
  goes under the text; on a phone the list is one column.
- With no `hero` (API-5), the text takes the whole width.
- Copy: "Write one app in Rust and run it on every platform"; "How the
  framework works and what each SDK adds. The examples on these pages are
  running, so try them."; "Start with signals" (the first core page, or "Start
  with " and the first page's title when there is no core); "Find an SDK"
  (opens search).
- One docs crate alone has no home: `/` opens its first page.
- States: the example has UI-3's states. The rest is static.

## 6 Cross-cutting

- Permissions: None.
- Security and privacy: None. The site collects nothing.
- Performance: page text and example sources are in `main.wasm`. Measured in
  WP-3 on a release build (`idealyst build --web --ssg --release`), gzip -9:

  | Docs crates | Pages | `main.wasm` | gzip | brotli |
  |---|---|---|---|---|
  | storage | 1 | 2,904,704 | 1,012,773 | 698,151 |
  | storage, core | 7 | 3,160,441 | 1,090,830 | 745,321 |
  | storage, core, charts | 14 | 3,413,789 | 1,178,877 | 806,314 |

  - A page adds about 13 KB gzipped, or 8 KB with brotli: its text, its
    highlighted examples and its API tables. The text is stored twice, once
    for the page and once for search. The rest, about 1 MB, is the framework,
    idea-ui and the site itself.
  - The chart examples are in 20 chunks of their own, 15 to 57 KB gzipped
    each, plus one shared chunk of 99 KB with the canvas renderer. A core page
    downloads none of them. 17 of the 20 repeat about 40 KB of the same code
    (#4398).
  - Every page is prerendered, so it can be read before `main.wasm` arrives.
- Offline and sync: None.
- Logging: None.
- Accessibility: headings are real headings; an example's box is labelled with
  its file name; figures have their `alt` and follow `reduce_motion()`.
- Rollout and flags: nothing is deployed. The site runs locally, on a port in
  8000–8099.
- Existing data and users: the `reactivity`, `reactivity-in-depth` and
  `charts` guides keep their slugs and become generated files. Anything they
  say today MUST still be said. `storage` is a new guide.

## 7 Test plan

- **T-1** A page using every kit component is read and written as the
  expected markdown. Proves: UC-5. Level: unit. Passes when: it equals a
  checked-in file.
- **T-2** Each broken-page case reports its file and line. Proves: BR-1, BR-2,
  BR-3, BR-5, BR-6. Level: unit, one fixture per case.
- **T-3** `export --check` passes, and fails after a page is edited. Proves:
  BR-7. Level: unit.
- **T-4** The static export of every page contains its headings, prose and
  example sources. Proves: BR-4. Level: integration, over `--ssg` output.
- **T-5** The storage example counts up and keeps its value across a reload,
  in a browser. Proves: UC-1. Level: e2e.
- **T-6** The chart example's chunk is fetched only when a chart page opens,
  and the canvas handler is not in `main.wasm`. Proves: BR-4. Level: e2e.
- **T-7** A blocked chunk shows the error and Retry, and Retry works. Proves:
  UC-1's failure. Level: e2e.
- **T-8** Search finds a page by title and by a word in its text. Proves:
  UC-6. Level: unit on the ranking, e2e once.
- **T-9** `describe` for guide `storage` returns the exported text. Proves:
  UC-5. Level: integration.
- **T-10** `storage-docs` runs alone, and in the site with only a dependency
  and a list entry added. Proves: UC-3, UC-4. Level: integration.
- **T-12** An example on a page whose `Platforms` leaves out the running
  platform shows the not-supported state. Proves: UC-2. Level: unit.
- **T-13** With reduced motion on, a figure shows its last step and no button.
  Proves: UI-4. Level: unit.
- **T-11** Every page is clean at 390 and 1280 wide, light and dark. Proves:
  UI-1 to UI-7. Level: e2e, screenshots.

Unit-test suggestions: link rewriting; two sections with one id; an `Api` name
re-exported from another module; a component with inline props and one with a
props struct.

## 8 Work breakdown

Worker: one session runs WP-1, then WP-2 and WP-3 in either order. They own
different files, so a second worker MAY take one. Model: Opus, because the
work is page writing and new structure. A fresh session reviews at the end and
runs the integration and e2e tests.

- **WP-1 Kit, reader, site and storage**
  - Implements: API-1 to API-8, API-11, API-12, BR-1 to BR-6, BR-8 to BR-10,
    UC-1 to UC-4, UC-6, UI-1 to UI-3, UI-5 to UI-7, T-2, T-8 (unit), T-12
  - Owns: `crates/docs/kit` (`docs-kit`), `crates/docs/build` (`docs-build`),
    `crates/sdk/client/storage/docs` (`storage-docs`), `websites/docs-site`
    (`docs-site`), all new; the workspace `Cargo.toml` entries for them
  - Depends on: section 5
  - Done when: `storage-docs` and `docs-site` build for web; the unit tests
    pass; `lint_project` is clean
  - Notes:
    - Start with one page and one example, and compile it. The format was
      checked with the design tools only, never with rustc.
    - Verified syntax: `#[component(declarative, children)]` with
      `children: Vec<Element>`; each component has its own
      `component_styles!` (another component's sheet is `unknown-sheet`); the
      section id is `#[prop(static)]`, because `view` reads `anchor` once.
    - #4359: the design check refuses a native component that could have been
      declarative. Real `Prose`, `Code`, `Install` and `Api` parse something,
      so they aren't affected.
    - `Example` can't see which child it was given, which is why it takes
      `file`. `docs-build` checks that the file defines the placed component.
    - The home page's `hero` is storage's `SavedCount` until WP-2 adds the
      counter from the signals page.
    - The framework has no "is this on screen" event. Work out a figure's
      off-screen state from the page's scroll position and the figure's
      `absolute_frame()`, as the contents list does for sections.
    - Draft the text from the storage README. Check each claim against the
      source, and leave its testing checklist in the README.
- **WP-2 Markdown export and core reactivity**
  - Implements: API-9, API-10, BR-7, UC-5, UI-4, T-1, T-3, T-13
  - Owns: `crates/docs/build/src/export*`, `crates/docs/core` (`core-docs`,
    new), `crates/mcp/catalog/guides/{reactivity,reactivity-in-depth,storage}.md`;
    may touch `crates/mcp/catalog/src/sdks.rs` to change the storage entry,
    and `websites/docs-site` to add the crate
  - Depends on: WP-1
  - Done when: the unit tests pass; `export --check` passes; `mcp-catalog`'s
    tests pass
  - Notes:
    - Pages: signals, derived values, effects, lists and conditions, async
      and lifecycle, and in depth. The first five make the `reactivity`
      guide, the last makes `reactivity-in-depth`.
    - The two guides have 17 Rust fences to turn into example files. The
      tutorial's `src/samples/rx_*.rs` already compile and cover many.
    - One figure: a signal write reaching only the nodes that read it (UI-4).
    - Point the site's `hero` at the signals page's counter.
    - `.claude/skills/idealyst-reactivity/SKILL.md` links to both files, so
      their paths stay.
- **WP-3 Charts and the size measurement**
  - Implements: API-6 (deferral), BR-4
  - Owns: `crates/sdk/client/charts/docs` (`charts-docs`, new),
    `crates/mcp/catalog/guides/charts.md`; may touch
    `websites/docs-site` to add the crate
  - Depends on: WP-1; the guide export needs WP-2's `export`
  - Done when: `docs-site` builds for release web with chart examples in
    their own chunks; the sizes are recorded in this spec
  - Notes:
    - `canvas_native::register_from_chunk` exists only on wasm. Everywhere
      else, register eagerly.
    - A chart needs a container with a real height, or it draws blank.
    - The guide has 20 Rust fences. `charts-demo` shows every chart kind.

## 9 Decisions and questions

- **D-1** Pages are declarative components, with markdown for prose. Why: they
  can be read as data and still hold any component. By: Nicho, choosing "Yes,
  write the spec", after "docs can be interpreted rather than compiled, which
  opens up some options for how we could compile all the docs together".
- **D-2** The first round is the kit and three pilots. By: Nicho, "Kit + 3
  pilots".
- **D-3** The released site is compiled. By: Nicho, "Compiled".
- **D-4** The guides become the core docs, and `websites/docs` is retired once
  anything only it says is merged in. By: Nicho, "Guides become core docs".
- **D-5** Page text is eager and examples are lazy. The option Nicho chose in
  D-3 described a lazy chunk per page *and* static HTML, and those don't work
  together: the server keeps a lazy component at its loading state
  (`renders_lazy_chunks` in `crates/backend/ssr/src/newcore.rs`), so a lazy
  page would export with no text. By: author, confirmed by Nicho in D-8.
- **D-6** Guides stay as checked-in files, generated from pages. Why:
  `mcp-catalog` can't depend on docs crates (they depend on it, through the
  framework), and it is published with its guides inside. By: author.
- **D-7** `docs-build` reads pages with the lowering library, not the whole
  catalog. Why: it runs in every docs crate's build, and needs only the page's
  shape. By: author.
- **D-8** The spec is approved, with the D-5 correction stated in the question.
  Section 5 goes back to Nicho before any work package starts. By: Nicho,
  choosing "Approve", 2026-12-31.
- **D-9** Lazy examples are wrapped by `lazy_example!`. Why: `loading` and
  `error` are closures passed where a lazy component is placed, and a
  declarative page can't hold a closure. Without them a lazy example is blank
  while it loads and when it fails. By: author, while designing UI-3.
- **D-10** `Figure` owns play and pause, and the drawing reads it. Why: every
  figure then pauses, stops off screen and respects reduced motion the same
  way. By: author, while designing UI-4.
- **D-11** The design in section 5 is approved. By: Nicho, choosing "Build it"
  after seeing the mockup, 2026-12-31.
- **D-12** `Example` and `Figure` are thin declarative wrappers around native
  boxes, and `Note` is native. Why: a declarative component can't put a prop's
  value inside another prop ("Copy saved_count.rs") or use one twice, and
  `Alert` sets its own text size. Pages are written the same way. By: author,
  while building WP-1.
- **D-13** Sizes are the theme's own steps: 24 px between blocks instead of 20,
  and 14 px where the design drew 15. Why: a declarative component's sheet can
  only read theme tokens, and `lint_project` flags bare sizes. By: author,
  while building WP-1.
- **D-14** The site carries a copy of the kit's fonts in `websites/docs-site/fonts`.
  Why: on web only an app's own `fonts/` is served, not those of the crates it
  depends on. A docs crate running alone uses the system font. By: author,
  while building WP-1.
- **D-15** `docs.toml` has `sdk_parts`. Why: `charts` re-exports most of its
  types from `charts-core`, so `Api` found none of them in `charts` itself.
  By: author, while building WP-3.
- **D-16** `lazy_example!` gives the lazy component a style of its own. Why:
  the framework's default fills a screen and takes no height from its content,
  so a chart was drawn over the source below it. By: author, while building
  WP-3.
- **D-17** (answers Q-1) Page text stays in `main.wasm` for now. Measure again
  at about 40 pages, when it would be about 1.5 MB gzipped. Why: a page adds
  about 13 KB gzipped, and prerendered pages can be read before the file
  arrives. By: Nicho, choosing "Keep it for now".
- **D-18** (answers Q-2) No "Copy as markdown" button for now, and nothing is
  built for it. By: Nicho, "I think we may want to instead find a way to just
  parse out the docs from those components. Don't do it yet - we can hold off
  for now, but that would allow us to do other nice stuff later". A later
  design can start from `docs-build export` (API-9), which already reads page
  components into markdown, though only for pages that name a guide.
- ~~**Q-1** Should page text leave `main.wasm`?~~ Answered by D-17.
- ~~**Q-2** Should each page have a "Copy as markdown" button?~~ Answered by
  D-18.

## 10 Alternatives considered

- **Markdown files with fences for components**: every new block needs new
  fence syntax, and the renderer fixes the layout.
- **Plain Rust pages**: tools can't read them without compiling.
- **The `docs!` macro**: splits every sentence around inline code.
- **An interpreted site**: on web, native components are found through a table
  of exported functions, which may hold every example in `main.wasm`. Pages
  don't change if this is added later.
- **Pages inside each SDK crate**: puts idea-ui and the kit in the SDK's own
  dependencies.

## Changelog

- 0.1.0 2026-12-31: first draft.
- 0.1.1 2026-12-31: Nicho's approval recorded (D-8).
- 0.2.0 2026-12-31: design filled by Opus 5.6. API-11, API-12, D-9, D-10, T-12,
  T-13 and Q-2 added; API-4, API-5 and `Figure` changed.
- 0.2.1 2026-12-31: design approved (D-11); Q-2 waits for WP-3.
- 0.3.0 2026-12-31: changes from building WP-1 (D-12, D-13, D-14); API-4 gains
  `links` and `sdk`, and `platforms` holds prop names.
- 0.4.0 2026-12-31: changes from building WP-3 (D-15, D-16), and the measured
  sizes in section 6.
- 0.4.1 2026-12-31: Nicho answered Q-1 and Q-2 (D-17, D-18).
