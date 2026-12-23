---
name: mcp-catalog-drift
description: Check the locked MCP catalog tables (`PrimitiveEntry`, `UtilityEntry`, `MacroEntry`, `StateEntry`, `GuideEntry`, `SdkEntry`) against their underlying truth — the builtin primitive set, the framework's utility surface, the authoring-macro definitions, the `stylesheet!` parser's state whitelist, the guides directory, and the `crates/{sdk,api,ui}/*` crate roster.
targets:
  - crates/mcp/catalog/src/primitives.rs
  - crates/mcp/catalog/src/utilities.rs
  - crates/mcp/catalog/src/macros.rs
  - crates/mcp/catalog/src/states.rs
  - crates/mcp/catalog/src/sdks.rs
  - crates/mcp/catalog/guides
  - crates/runtime/macros-parse/src/primitives.rs
  - crates/runtime/vocabulary/src/handlers/mod.rs
  - crates/runtime/vocabulary/src/lib.rs
  - crates/runtime/macros/src/lib.rs
  - crates/runtime/macros-expand/src/stylesheet.rs
severity: medium
---

# MCP catalog drift audit

## Background

The framework's MCP catalog ships six **locked** slices — only `mcp-catalog` can construct entries (via a private `_seal: ()` field on each entry type). The lock means third parties can't add their own primitives/utilities/macros/states/guides/SDK-entries, which is what we want, but it also means the framework itself has to keep the hand-curated tables in sync with their underlying truth.

Five drift surfaces matter:

1. **Primitive tables vs. the builtin primitive set.** The primitives are the snake_case tags `canonical_primitive` recognizes (`crates/runtime/macros-parse/src/primitives.rs`), each backed by a payload in `crates/runtime/vocabulary/src/prims/` and a handler `register_builtins` installs (`crates/runtime/vocabulary/src/handlers/mod.rs`). Adding one without a corresponding `inventory::submit!` in `crates/mcp/catalog/src/primitives.rs` means the new primitive is invisible to AI/idea-ui/the doc-site. `primitives_table_includes_core_set` (`crates/dev/newcore-catalog/tests/shared/catalog_emission.rs`) catches missing core entries but isn't exhaustive. The PROPS of each tagged primitive are pinned: `regression_3902_catalog_props_match_the_inline_prop_surface` (`crates/runtime/macros-expand/src/ui.rs`) fails when a catalog prop isn't accepted by the `ui!` tag, or an inline prop is missing from the catalog. Prop TYPES and docs are not pinned: check that each `type_str` matches the glue setter's parameter (`crates/runtime/vocabulary/src/glue.rs`), because the design manifest classifies props by that string.

2. **Macro table vs. the actual macro definitions.** `crates/mcp/catalog/src/macros.rs` hand-curates one `MacroEntry` per authoring macro. The truth is the `macro_rules!` set the author surface re-exports (`effect!`, `rx!`, … in `crates/runtime/vocabulary/src/lib.rs`, re-exported through `runtime_core`) and the proc-macros in `crates/runtime/macros/src/lib.rs` (shims over `crates/runtime/macros-expand`). Adding/renaming/removing a macro without updating the table means the catalog documents a macro that doesn't exist (misleads AI authors) or omits one that does (the gap this slice was created to close — `effect!` was invisible, so authors fell back to a bare `Effect::new`). The `expansion` field must also still match what the macro lowers to.

3. **State table vs. the `stylesheet!` parser whitelist.** `crates/runtime/macros-expand/src/stylesheet.rs` hard-codes the four valid state names (`hovered`, `pressed`, `focused`, `disabled`). Changing either side without the other is a silent drift — the parser would accept a state the catalog doesn't document, or vice versa.

4. **Guide cross-references.** Each `guides/*.md` may reference catalog entries via `[[name]]`. If a primitive is renamed or removed, every dangling `[[name]]` becomes a broken link. Same for `[[memory]]` references that ship as part of in-repo memory-style cross-links.

5. **SDK table vs. the `crates/{sdk,api,ui}/*` roster.** `crates/mcp/catalog/src/sdks.rs` hand-curates one `SdkEntry` per opt-in crate (networking, persistence, the component library, …). The truth is the set of crate directories under `crates/sdk/{client,server}/`, `crates/api/`, and `crates/ui/`. Adding a crate without a table entry makes it undiscoverable from the MCP (the A1 gap this slice closed: `net`/`storage`/`credentials`/`server` were invisible); removing/renaming one without updating the table leaves a stale claim with a dep line that won't resolve. The `dep_line` must stay copy-pasteable and the `category`/`kind` accurate.

### Snippets on the macro / utility tables

Every entry in `crates/mcp/catalog/src/{macros,utilities}.rs` carries a `snippet` the editor inserts verbatim. It drifts two ways: the underlying signature changes (an argument added to `spawn_then`, `after_ms_scoped` taking `u64` instead of `i32`) and the snippet still spells the old call; or a new reactive fn lands in `runtime_world` / `runtime_vocabulary::glue` / `scoped_*` with no utility entry at all — `memo_with`, `untrack`, `on_cleanup`, `on_scope_drop`, `provide`, `inject`, `watch`, `reducer`, `resource`, `mutation`, `after_ms_scoped`, `raf_loop_scoped` were all missing once.

- [ ] For each `Reactive` utility, compare `params` and the `snippet` against the current `pub fn` signature (`grep -rn "pub fn <name>" crates/runtime/{world,vocabulary,shared}/src`). The snippet's placeholder count must match the arguments an author has to supply.
- [ ] List the `pub fn`s in `crates/runtime/world/src/lib.rs`, `crates/runtime/vocabulary/src/{glue,async_reactive,scoped_spawn,scoped_scheduling}.rs` that the reactivity guides name, and confirm each has a utility entry. `reactive_surface_carries_well_formed_snippets` pins the current list — extend it when you add one.

### Open-set prop values

The `values` slice is open, not locked, but has its own drift: every idea-theme marker that a `*Ref` prop accepts (`extensible/{tone,variant,typography,size,shape}.rs`, plus idea-ui's `card::variant`) must carry `#[derive(IdealystSchema)] #[schema(value_of = "<Ref>", via = "<alias>")]`, or it silently vanishes from `tone = │` completion and `list(kind: "value")`. The declaration macros `tone!` / `variant!` add it for app code; hand-written markers don't.

- [ ] For each `pub struct <Marker>;` implementing `Tone` / `Variant` / `TypographyKind` / `ButtonSize` / `Shape` in those files, confirm the `value_of` annotation is present and names the matching `*Ref` type, and that `via` matches the alias idea-ui re-exports (`tone`, `variant`, `typography_kind`, `size`, `shape`; `card::variant` for Card's).
- [ ] If a new open vocabulary was added (a new `*Ref` newtype in `extensible/mod.rs`), its markers need the same, and the `list` tool's docs for kind `value` should name the new type.

## Checklist

### Primitive coverage

- [ ] Open `crates/runtime/macros-parse/src/primitives.rs`. List every tag `canonical_primitive` accepts; cross-check against the handlers `register_builtins` installs.
- [ ] For each primitive, search `crates/mcp/catalog/src/primitives.rs` for an `inventory::submit!` whose `name` matches the snake_case tag.
- [ ] Flag any primitive with no matching entry. Suggest the matching `PrimitiveEntry { name, pascal_name, docs, props, category, backends, _seal: () }` block.

### Primitive PROP coverage

Entry existence is not enough. `scroll_view` had an entry for as long as the
table existed and advertised `children` + the three common fields — no
`horizontal`, no `on_scroll`, no `on_end_reached` — so an agent working from
the MCP could not learn that a scroller reports its end, and one commit
(47d014a2) exists because an author could not find a setter and reached for
a spelling that silently did nothing.

- [ ] For each `PrimitiveEntry`, open the prim struct it describes
  (`crates/runtime/vocabulary/src/prims/<name>.rs`) and list its `pub` fields.
- [ ] Every field an author sets — anything with a builder setter in
  `crates/runtime/vocabulary/src/glue.rs` on the matching `Glue*` type, or
  an inline prop the `ui!` emitter in `crates/runtime/macros-expand/src/ui.rs`
  lowers — must have a `PropFieldSpec` with a `doc` that says what it is
  FOR, not only what it is.
- [ ] A prop that only some backends answer (a defaulted no-op cap method,
  e.g. `ScrollOps::observe_scroll_end`) must name them in `constraint`
  (`backends: ios, web, macos`) and say in `doc` what happens elsewhere.
- [ ] A prop that is builder-only (the `ui!` emitter does not lower it) must
  say so in `constraint` — see `text_input.on_key_down` for the wording.
  Better: make the emitter lower it (`builder_calls` in `ui.rs` is a table
  for exactly this) and drop the caveat.
- [ ] Search must find a primitive by a prop name: `search("<prop>")` in
  `mcp-server` indexes prop names and docs into the primitive's body
  (`search_finds_a_primitive_by_one_of_its_props`). If a prop is in the table
  and a search for it returns nothing, that indexing regressed.

### Utility coverage

- [ ] Inspect `crates/mcp/catalog/src/utilities.rs`. For each entry, verify the named function actually exists in `runtime_core` (or the named module). Grep the codebase for `pub fn <name>` under `module_path`.
- [ ] Flag entries whose `module_path::name` resolves to nothing — those are stale catalog claims that will mislead AI authors.
- [ ] Flag *new* `pub fn`s in `runtime_core::{color, time, theme, layout}` that match the utility-shape contract (free function, returns a small framework type, not bound to a primitive) and are not yet in the table.

### Macro coverage

- [ ] Inspect `crates/mcp/catalog/src/macros.rs`. For each `MacroEntry`, verify the macro actually exists: a `macro_rules! <name>` reachable as `runtime_core::<name>!` (defined in `crates/runtime/vocabulary/src/lib.rs` or `crates/runtime/shared/src/lib.rs`, re-exported by the root; `module_path: "runtime_core"`), or a `#[proc_macro]` / `#[proc_macro_attribute]` / `#[proc_macro_derive]` `pub fn <name>` in `crates/runtime/macros/src/lib.rs` (for `module_path: "runtime_macros"`).
- [ ] Flag entries naming a macro that doesn't resolve — stale claims that mislead AI authors. A name with only a `fn` and no macro must NOT appear in this table: `signal` and `memo` are plain fns now (their macros were removed) and live in `utilities.rs` under `UtilityCategory::Reactive` instead.
- [ ] Flag *new* author-facing macros in those two files with no `MacroEntry` — especially reactive/markup/animation macros an author would type directly.
- [ ] Spot-check the `expansion` field against the macro body: it should name the primitive the macro lowers to (e.g. `effect!` → `let _effect = Effect::new(move || { … });`). A drifted expansion is worse than an empty one.

### State whitelist parity

- [ ] Read the allowlist in `crates/runtime/macros-expand/src/stylesheet.rs` (search for `let allowed = [`).
- [ ] Compare with the four `inventory::submit!` calls in `crates/mcp/catalog/src/states.rs`. They must be set-equal.
- [ ] Flag any mismatch as `severity: high` — a parser-accepted state without a catalog entry (or vice versa) breaks the cross-platform contract.

### SDK roster coverage

- [ ] List the crate directories under `crates/sdk/{client,server}/`, `crates/api/`, and `crates/ui/` (each with a `Cargo.toml`). Exclude internal/proc-macro-only helpers that aren't author-facing deps (e.g. `server-macros`, `offload-macro`). `crates/mcp/catalog/tests/sdk_roster.rs` does this walk in both directions and fails on a missing or stale entry; its `NOT_AUTHOR_FACING` list is the exclusion set, so review any name added there.
- [ ] For each author-facing crate, search `crates/mcp/catalog/src/sdks.rs` for an `sdk!("<crate>", …)` entry. Flag any crate with no entry — it's undiscoverable from `list(kind: "sdk")` / `describe(kind: "sdk")` / `search`.
- [ ] Flag any `SdkEntry` whose `name` no longer matches a directory under `crates/{sdk,api,ui}/` — a stale claim whose `dep_line` won't resolve.
- [ ] Spot-check `category` (data / media / ui / device) and `kind` (api vs external — does the crate expose plain functions/types, or a third-party `ui!` primitive registered on the scene `Registry`?). A `MapView`/`WebView`/`Video`-style primitive is `External`; `net`/`storage`/`server` are `Api`.
- [ ] Verify the `sdks` and `server-functions` guides still exist (`guides/sdks.md`, `guides/server-functions.md`) and that the `sdks` guide enumerates the data crates the structured slice indexes (the prose fallback for `describe(kind: "guide", name: "sdks")`).

### Guide link integrity

- [ ] For every `guides/*.md` file, grep for `[[name]]` references.
- [ ] Each reference's `name` should resolve to one of:
  - a primitive `name` or `pascal_name` (lower-cased) — e.g. `[[View]]`, `[[scroll_view]]`
  - a utility `name` (e.g. `[[platform]]`, `[[parse_color]]`)
  - a macro `name` (bare, no `!` — e.g. `[[effect]]`, `[[ui]]`, `[[component]]`)
  - a state name (`[[hovered]]`, `[[pressed]]`, `[[focused]]`, `[[disabled]]`)
  - a guide slug (e.g. `[[getting-started]]`) optionally followed by `|display text`
  - a known repo memory entry (e.g. `[[backend_owns_rendering]]`, `[[ios_scrollview_bounds_origin]]`).
- [ ] Flag broken links — fix the markdown or the catalog table to match.

### Build-graph dependencies

- [ ] Verify `crates/mcp/catalog/build.rs` still scans `guides/*.md` (`println!("cargo:rerun-if-changed=guides")` is present and the loop reads each `.md` file).
- [ ] Verify `crates/mcp/catalog/src/guides.rs` is the single-line `include!(concat!(env!("OUT_DIR"), "/guides_generated.rs"));`.

### Test coverage

- [ ] `cargo test -p mcp-catalog` should still pass. In particular: `catalog_json_v2_includes_every_new_slice`, `catalog_json_round_trips_through_build_from_json`, `primitives_table_includes_core_set`, the `scroll_props_advertised` suite, `states_table_has_exactly_the_four_interaction_states`, `utilities_table_includes_platform_accessor`, `macros_table_documents_effect_and_signal`, `guides_table_includes_getting_started`, `sdks_table_indexes_non_ui_capability_crates`, `sdks_guide_enumerates_the_data_crates`.
- [ ] `cargo test -p mcp-server` should still pass. In particular the server-tool regressions: `search_multi_word_query_tokenizes_and_ranks`, `search_covers_non_guide_slices`, `search_finds_a_primitive_by_one_of_its_props`, `list_and_describe_macros_are_populated`, `list_and_describe_sdks_expose_non_ui_crates`.

## Output format

Report findings as a Markdown list. For each finding include:

- **Severity**: low / medium / high (state-parity mismatches are always high)
- **Location**: `crate/src/file.rs:line` (or `crates/mcp/catalog/guides/<slug>.md:line` for guide links)
- **Issue**: one-line description (e.g. `Element variant Splat has no PrimitiveEntry`)
- **Why**: brief reasoning (1–3 sentences) — what feature regresses if this isn't fixed
- **Suggested fix**: actionable recommendation, or "needs design discussion"

End with a one-line summary: `Result: N high, M medium, K low findings.`
