# mcp-catalog

The framework's catalog: the data layer behind `idealyst mcp` (the stdio MCP
server in [`../server`](../server)), `idealyst catalog-json`, the VS Code
extension's completions, and AI-assisted authoring. Design:
[`docs/framework-mcp-spec.md`](../../../docs/framework-mcp-spec.md) and
[`docs/catalog-scopes-spec.md`](../../../docs/catalog-scopes-spec.md).

## What this crate provides

- **Entry types** — `ComponentEntry` (one per `#[component]`: name,
  file/line, props, `composes` edges), plus the tool, type, value, recipe
  and scope entries the other catalog macros emit, a `StylesheetEntry` per
  `stylesheet!` (its token vocabulary, axes, overrides, states and the
  properties it sets, listed under `"stylesheets"`), a `ComponentStylesEntry`
  per `component_styles!` (its restyle slots and the properties each sets,
  under `"component_styles"`; `ResolvedCatalog::component_styles_of` finds
  a component's), the `StyleRules` properties with the kind of value each
  takes (`"style_properties"`), the declarative entries
  (docs/specs/3868-design-primitives.md §7, §9): a `DeclarativeVerdict` per
  `#[component]` (`"declarative_verdicts"`: whether a design can hold it as
  data, and if not the reasons), a `DeclarativeEntry` per
  `#[component(declarative)]` (`"declarative"`: its format-3 definition) and
  a `ChoiceTypeEntry` per `#[derive(PropControl)]` enum
  (`"choice_types"`: its snake choice keys, `Md` → `md`), a
  `DeclarativeSheetEntry` per `component_styles!` / `stylesheet!` whose
  rules are data (`"declarative_sheets"`: each slot's format-3 sheet and
  its token vocabulary), a `DeclarativeFnEntry` per `#[declarative_fn]`
  (`"declarative_fns"`: a function handlers may call, its doc, dotted
  action name and argument types) and a `DeclarativeCallsEntry` per
  component whose handlers call functions (`"declarative_calls"`), and a
  `ThemeEntry` per `#[theme]` fn (`"themes"`: its theme, mode and values as
  written, which `design-source` resolves);
  `ResolvedCatalog::declarative_verdict` and
  `declarative_definition` resolve choice and record types and called
  functions' paths, mark native
  children and attach the component's own sheets (`attach_sheets`), with
  token names given the vocabulary's `#[tokens(prefix)]`
  (`declarative_sheet_json`); and the locked
  framework tables (primitives, utilities, macros, states, guides, SDKs)
  only this crate can construct.
- **`inventory` distributed slices** — the catalog macros (under the
  `catalog` feature) emit an `inventory::submit!` per entry. `entries()`
  walks the components.
- **`catalog_json()` / `dump_catalog_json()`** — serialise everything
  registered (schema `catalog_version: 2`); `CatalogParts` reads a catalog
  back from JSON and merges catalogs from several sources (compiled
  dependencies + the source scan in [`../catalog-scan`](../catalog-scan)).
- **`resolve` module** — turns the bare idents recorded in `composes` edges
  into fully-qualified refs (same-module-first → closest ancestor →
  workspace-wide).
- **`guides/`** — the bundled framework guides `describe(kind: "guide")` serves.

## What this crate is *not*

This crate is the data plane. It does not enforce naming conventions, style
guidelines, or any other policy. Convention enforcement lives in
`.claude/audits/` (see `feedback_mcp_no_style_policy` in memory). The
catalog mirrors what exists.

The real downstream consumer of this catalog is the [idea-ui](../../ui/idea-ui)
component library and the docs site, not this repo's examples (see
`project_mcp_catalog_consumer` in memory).
