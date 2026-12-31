# Proposal: docs as declarative components

> **Status: accepted** (2026-12-31); the spec is
> [4358](../specs/4358-docs-system.md), which wins where they differ. Nothing
> here is built. It replaces §5.2
> of [website-redesign.md](website-redesign.md) (how docs.idealyst.io is
> generated); that proposal's site map is still a useful reference.

Nicho's brief: document the core framework and every important SDK with
examples, on a layout system that makes a page nearly trivial to write, one
docs crate per SDK, compiled together into one site. "Documentation is your
MCP", but friendly to people too, with room for animations and live examples.

Decided on 2026-12-31:
- The first round is the kit plus three pilots: core reactivity, `storage`
  and `charts`.
- The MCP guides become the core docs. `websites/docs` is retired once
  anything only it says is merged in.

## 1 The idea

**A docs page is a `#[component(declarative)]`.** It is ordinary Rust, so it
compiles like any screen. It is also data, so tools can read it without
compiling. One source then serves three readers:

| Reader | How it reads the page | Compile |
|---|---|---|
| A person on the site | the compiled page, its heavy examples in lazy chunks | release build |
| The person writing it | `design-live` draws it from source on save | none for prose and layout |
| An agent, through the MCP | the page's definition, written out as markdown | none |

What needs real code (a live example, an animated diagram) is a normal
component placed in the page. It has the whole framework available.

```rust
/// Keep small values between launches.
#[component(declarative)]
pub fn StoragePage() -> Element {
    ui! {
        DocPage(title = "Storage", summary = "Keep small values between launches.") {
            Section(title = "Save a value") {
                Prose(md = r#"
Read it once with `get_now`, then write it in the handler.

- Values are strings. Encode anything else yourself.
- Nothing here is encrypted: use [credentials](/sdk/credentials) for secrets.
"#)
                Example { SavedCount() }
            }
            Section(title = "How a write travels") {
                WriteFlow(steps = 4)
            }
        }
    }
}
```

Prose stays markdown inside the page, so paragraphs, lists and tables cost
nothing to write. Everything around it is components.

### Why not the alternatives

- **Markdown files with fences for examples.** Easy to write and to serve to
  agents, but each new kind of block is a new fence syntax, and layout is
  fixed by the renderer.
- **Plain Rust pages.** All the freedom, but opaque: an agent or a preview
  has to compile them.
- **The `docs!` macro** (`websites/docs-macro`). Structured data, but inline
  code splits every sentence into arguments, and it is its own language.

## 2 The parts

**`docs-kit`** owns the layout, so a page only says what it contains.
Containers are declarative; anything that parses or runs is native.

| Component | Draws | As markdown for agents |
|---|---|---|
| `DocPage` | title, summary, contents list, previous/next | `#` and the summary |
| `Section` | a heading with its anchor | `##` |
| `Prose` | markdown, with highlighted code and resolved links | itself |
| `Example` | the component running, over its own source | the source, in a code fence |
| `Figure` | a diagram or animation, with a required `alt` | the `alt` text |
| `Platforms` | support per platform, and what each is built on | a table |
| `Api` | props and functions, from the catalog | a table |
| `Note` | an aside or a warning | a quote |

`Example` gets the source from the component placed inside it, so the code a
reader sees is always the code that is running.

**A docs crate per SDK**, beside the SDK:

```
crates/sdk/client/storage/docs/
  Cargo.toml              storage-docs
  src/lib.rs              the crate's pages, in order
  src/pages/overview.rs   declarative pages
  src/examples/           normal components, one per file
  src/main.rs             runs these docs alone
```

Running one crate alone keeps builds small while writing. It also puts
device-only examples (NFC, haptics, camera) on a real phone, since the docs
are an ordinary idealyst app.

**The site** lists the docs crates and nothing else. The kit builds the
sidebar, search index and routes from their pages. The core framework's docs
are one more crate in that list.

**An SDK page has a fixed outline:** what it is for, install and register,
the smallest example, one section per task, platforms, API, limits. A test
fails when a part is missing.

## 3 The look

- idea-ui with its stock near-white surfaces and gray neutrals.
- The lightbulb yellow (`#EFDD74`) only as a fill: the current page, link
  underlines, the active step in a figure. It is too light to be text.
- One reading column with examples as the most prominent thing in it. On a
  wide window the contents list sits to the right.
- Core pages' examples use primitives only, so they never suggest that
  idealyst needs idea-ui.

## 4 What was tested

A scratch crate with a small kit and two pages, read by `design-mcp` built on
2026-12-30:

- Pages and declarative kit components check clean from source, in 0.4 to
  1.5 s, with no compile.
- The page drew correctly at 900 px with idea-theme's values.
- Multi-paragraph markdown with a list and a table passes through as a
  string.
- A misspelled prop or component is an error that names the page and line.
- A native example is known by its path. The stock renderer draws a labelled
  box for it, since it doesn't link the crate.

**Not tested:** compiling the scratch crate with rustc, and a native example
running inside an interpreted page.

## 5 Risks for the pilot to answer

1. **Download size.** Every example of every SDK is in one web app. Examples
   need to be lazy chunks; page text stays eager, because static export
   doesn't render lazy components. Of the 14 client SDKs that register a
   scene handler, 10 can register from a chunk; `pull-refresh`, `rich-text`,
   `screen-recorder` and `toolbar` cannot yet.
2. **Interpreting on the released site.** On web, native components are found
   through a table of exported functions, which may keep them all in
   `main.wasm`. So the released site is compiled, and interpreting is for
   writing. Loading docs as data (another version, a third party's SDK) can
   come later without changing a page.
3. **Preview with live examples.** The no-compile preview needs a host that
   links the docs crate. `design-host` does this natively; hot reload of
   declarative items in `idealyst dev` (spec 3868, WP-X10) is not started.
4. **Declarative limits.** Pages have no local state. A page that needs it
   (a platform switch) puts it in a native component.

## 6 Order of work

1. `docs-kit` and the site shell, with `storage` as the first crate.
2. The markdown writer, and the MCP serving pages from it.
3. Core reactivity, from the `reactivity` and `reactivity-in-depth` guides.
4. `charts`, the visual SDK, with lazy chunks and a size measurement.
5. Nicho reviews the look and the voice.
6. The remaining guides move, `websites/docs` is retired, and the other SDKs
   are written in parallel, one crate each.
