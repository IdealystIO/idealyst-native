# 4358 Docs system

| | |
|---|---|
| Status | Review (approved except section 5, D-8) |
| Version | 0.1.1 |
| Author | "Idealyst docs system" session, Opus 5.6 |
| LumiTask | #4358 https://lumitask.app/lumi/idealyst/p/4358 |
| Design | Pending design (section 5 holds the direction) |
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
  are joined in order. An unknown key is an error. Serves: UC-3, UC-5.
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
  `sources: &'static [(file, text)]`, `api: &'static [ApiItem]` and
  `body: fn() -> Element`. Serves: UC-1, UC-4, UC-6.
- **API-5 `docs_kit::site(crates: Vec<DocsCrate>) -> Element`**: the whole
  site. `websites/docs-site` calls it with every crate; a docs crate's
  `main.rs` calls it with its own. Serves: UC-3, UC-4.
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
  | `Figure` | `alt` (static, required), children | declarative | the `alt` text |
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

## 5 Design

Pending design. The direction Nicho has seen:
- idea-ui's stock surfaces and gray neutrals. The yellow `#EFDD74` only as a
  fill (current page, link underline, active step), never as text.
- One reading column with examples as the most prominent thing in it. The
  contents list sits to the right on a wide window.
- Light and dark, at phone and desktop widths.

Screens and states to design:
- **UI-1 Site frame**: sidebar, header, search entry, drawer on a phone.
  Serves: UC-1, UC-4.
- **UI-2 Page**: title, install, sections, contents list, previous/next.
  Serves: UC-1.
- **UI-3 Example**: running, loading, failed, not supported here; source
  below, with copy and expand. Serves: UC-1, UC-2.
- **UI-4 Figure**: moving, paused, and still for reduced motion. Serves: UC-1.
- **UI-5 Reference blocks**: `Platforms`, `Api`, `Note`, `Code`. Serves: UC-1.
- **UI-6 Search**: empty, results, nothing found. Serves: UC-6.
- **UI-7 Home**: core and SDK groups. Serves: UC-1.

## 6 Cross-cutting

- Permissions: None.
- Security and privacy: None. The site collects nothing.
- Performance: page text and example sources are in `main.wasm`. For scale,
  all 32 guides are 467 KB of markdown before compression. WP-3 measures
  `main.wasm` and each chunk, gzipped, with one, two and three docs crates.
  The result decides whether page text must leave `main.wasm` before the
  remaining SDKs are written (Q-1).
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
  - Implements: API-1 to API-8, BR-1 to BR-6, BR-8 to BR-10, UC-1 to UC-4,
    UC-6, UI-1 to UI-3, UI-5 to UI-7, T-2, T-8 (unit)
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
    - Draft the text from the storage README. Check each claim against the
      source, and leave its testing checklist in the README.
- **WP-2 Markdown export and core reactivity**
  - Implements: API-9, API-10, BR-7, UC-5, UI-4, T-1, T-3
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
    - One figure: a signal write reaching only the nodes that read it.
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
- **Q-1** If page text makes `main.wasm` too large, should static export learn
  to render lazy pages, or should text be fetched per page? Owner: Nicho, with
  WP-3's numbers. Blocks: the SDKs after the pilots, no WP here.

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
