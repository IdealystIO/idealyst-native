// End-to-end catalog-emission suite.
//
// A `#[component]`-annotated function in this file should appear in
// `catalog::entries()` at runtime, with its doc comment captured and
// its `composes` edges extracted from any `ui!` / `jsx!` invocations in
// the body. Validates the full emission + `inventory` distributed-slice
// round-trip.
//
// Test components return `Element` so the real `ui!` / `jsx!`
// expansions inside the host components actually typecheck — the
// macro emission has to walk a parseable, compilable AST. Stubs
// return an empty view; bodies are never invoked at runtime.
//
// # Why this file is `include!`d rather than a test target
//
// Two test targets compile this same source:
//
// - `crates/mcp/catalog/tests/registers_component.rs`
//   (`cargo test -p mcp-catalog`), which adds the JSON round-trip and
//   source-scanner parity tests on top;
// - `crates/dev/newcore-catalog/tests/registers_component.rs`
//   (`cargo test -p newcore-catalog`).
//
// Both are named `registers_component` because the inventory
// fingerprint compares `module_path!()`s, which for an integration test
// is the target name.
//
// The catalog has **two** inventory anchors: `#[component]`'s emission
// is retargeted to `::runtime_vocabulary::glue::__mcp`, while the
// NON-retargeted emissions (`#[derive(IdealystSchema)]`,
// `#[idealyst_tool]`, `recipe!`, `doc_scope!`) resolve
// `::runtime_core::__mcp` through the facade root. Both anchors
// re-export the same `mcp-catalog` instance, so a single inventory must
// result — pinned by [`catalog_inventory_is_identical_across_cores`],
// whose expected value is a literal in this source.
//
// The catalog surface is reached through the `__mcp` anchor rather than
// a direct `mcp-catalog` dep, so the suite needs nothing beyond the
// author-facing facade.

use runtime_core::{
    component, idealyst_tool, jsx, recipe, ui, ChildList, Element, IdealystSchema, IntoElement,
};

/// The catalog crate, reached through the facade's `__mcp` anchor — the
/// anchor the emissions themselves resolve.
use runtime_core::__mcp as catalog;

/// Stub body for components whose only job is to register.
///
/// Deliberately NOT a `ui!` body — `democomponent` asserts an EMPTY
/// `composes` list, so the stub must contribute no component-position
/// idents.
fn stub_view() -> Element {
    IntoElement::into_element(runtime_core::view(::std::vec::Vec::new()))
}

#[allow(dead_code)]
#[derive(Default)]
pub struct DemoProps {}

/// Doc comment whose text we'll look for in the catalog.
#[component]
pub fn democomponent(_props: &DemoProps) -> Element {
    // Stub body — never invoked; the tests assert only on catalog metadata.
    stub_view()
}

// ---------------------------------------------------------------------
// Stub child components used by the ui!/jsx! host bodies below. They
// take no props so the generated invocation macros use the zero-arg
// shape (`child_a!()` → `child_a()`) and the macro expansion stays
// self-contained without needing a real props struct. They register
// in the catalog as legitimate `#[component]` entries with empty
// composes.

// Dispatch is transform-free: a call site `ChildA()` lowers to
// `ChildA!()` → `ChildA()`, so the fn name equals the call ident
// verbatim. Components are PascalCase; `#[component]` suppresses the
// `non_snake_case` lint.
#[component]
pub fn ChildA() -> Element {
    stub_view()
}

#[component]
pub fn ChildB() -> Element {
    stub_view()
}

#[component]
pub fn ChildC() -> Element {
    stub_view()
}

// JSX dispatch is transform-free too. These keep snake_case names to
// prove a lowercase tag still resolves verbatim: `<jsx_outer>` →
// `jsx_outer!()` → `jsx_outer()`.
/// Container variant — holds children so the jsx host can nest
/// `<jsx_inner/>` inside `<jsx_outer>…</jsx_outer>`. (Container
/// components move `children` out of props via `#[component(children)]`.)
#[derive(Default)]
pub struct JsxOuterProps {
    pub children: Vec<Element>,
}

#[component(children)]
pub fn jsx_outer(props: JsxOuterProps) -> Element {
    let mut kids: Vec<Element> = Vec::with_capacity(props.children.len());
    for c in props.children {
        ChildList::append_to(c, &mut kids);
    }
    ui! { view() { kids } }
}

#[component]
pub fn jsx_inner() -> Element {
    stub_view()
}

#[component]
pub fn jsx_fragmented() -> Element {
    stub_view()
}

/// Generic container used by `nested_host` to exercise the `composes`
/// extractor's recursion into a component's children block (`Nest() { ChildA() … }`).
#[derive(Default)]
pub struct NestProps {
    pub children: Vec<Element>,
}

#[component(children)]
pub fn Nest(props: NestProps) -> Element {
    let mut kids: Vec<Element> = Vec::with_capacity(props.children.len());
    for c in props.children {
        ChildList::append_to(c, &mut kids);
    }
    ui! { view() { kids } }
}

fn nondescript_helper() -> u32 {
    0
}

// ---------------------------------------------------------------------
// Host components — the ones whose `composes` edges the test asserts on.

/// Host with a `ui!` body. The macro should walk the body, find the
/// `ui!`, and record every component-position ident. `nondescript_helper()`
/// is in expression position (a Rust statement, not a JSX child) and
/// must NOT show up — see spec §6.3.
///
/// PascalCase call sites: `ui!`'s parser requires an uppercase first
/// letter to recognize an ident as a component invocation (lowercase
/// idents fall through to plain Rust expressions — see
/// `next_is_component_invocation` in `ui.rs`). The component name
/// recorded in `composes` is the *exact* ident written here.
#[component]
pub fn ui_host() -> Element {
    let _ = nondescript_helper();
    let _ = ui! {
        ChildA()
        ChildB()
        ChildC()
    };
    stub_view()
}

/// Host with a `jsx!` body. Element names from `<name ...>` should be
/// captured; the fragment `<>...</>` has no name and is skipped, but
/// its children are still walked.
#[component]
pub fn jsx_host() -> Element {
    let _ = jsx! {
        <jsx_outer>
            <jsx_inner />
        </jsx_outer>
        <>
            <jsx_fragmented />
        </>
    };
    stub_view()
}

/// Host that nests children inside a ui! component slot
/// (`ChildA() { ChildB() ChildC() }`). The collector should recurse
/// into the children block and capture all three idents.
#[component]
pub fn nested_host() -> Element {
    let _ = ui! {
        Nest() {
            ChildA()
            ChildB()
            ChildC()
        }
    };
    stub_view()
}

/// Host whose `ui!` body uses `for` to iterate. The visitor walks
/// `UiNode::For.body` so the iterated `ChildA()` is captured.
/// `View` wraps the for-loop because the top-level coercion expects
/// a single `Element`, not a `Vec<Element>`.
#[component]
pub fn for_host() -> Element {
    let _ = ui! {
        view() {
            for _i in 0..3 {
                ChildA()
            }
        }
    };
    stub_view()
}

/// Host with TWO separate `ui!` invocations. The visitor recurses
/// through the block-statement list and both calls should contribute
/// edges, in source order.
#[component]
pub fn multi_ui_host() -> Element {
    let _ = ui! { ChildA() };
    let _ = ui! { ChildB() };
    stub_view()
}

/// Host whose `ui!` lives at statement position with a trailing
/// semicolon and no `let _ = ...` wrapper. `syn` represents this as
/// `Stmt::Macro`, which the visitor handles via its
/// `visit_stmt_macro` override (separate from `visit_expr_macro`).
#[component]
pub fn stmt_macro_host() -> Element {
    ui! { ChildA() };
    stub_view()
}

// The `docless` component has no `///` lines; the catalog should
// record an empty docs string. Use `//` here so this explanatory
// note doesn't become the fn's docs.
#[component]
pub fn docless() -> Element {
    stub_view()
}

/// Component
/// with three
/// doc lines.
///
/// Including a blank-line paragraph break.
#[component]
pub fn multiline_docs() -> Element {
    stub_view()
}

// ---------------------------------------------------------------------
// Cross-module proximity: real `module_path!()` values inside a real
// submodule. Verifies the resolver picks the same-module candidate
// over the root-level duplicate when both share a name.

mod submodule {
    use super::stub_view;
    use runtime_core::{component, ui, Element};

    // Dispatched via the generated type alias inside `ui!`, never called
    // as a fn — only registered in the catalog. Same for the host below.
    #[allow(dead_code)]
    #[component]
    pub fn Ambiguousname() -> Element {
        stub_view()
    }

    #[allow(dead_code)]
    #[component]
    pub fn submodule_host() -> Element {
        let _ = ui! { Ambiguousname() };
        stub_view()
    }
}

/// Root-level duplicate of `submodule::Ambiguousname`. Resolver must
/// disambiguate per spec §6.
#[component]
pub fn Ambiguousname() -> Element {
    stub_view()
}

#[component]
pub fn root_host_with_dupe() -> Element {
    let _ = ui! { Ambiguousname() };
    stub_view()
}

// ---------------------------------------------------------------------
// doc_scope! — the catalog spine. A two-level scope tree with a
// component in each level exercises the ambient module-proximity join
// (`ResolvedCatalog::scope_for`): same-module wins, else nearest ancestor.

mod scoped {
    use super::stub_view;
    use runtime_core::{component, doc_scope, Element};

    doc_scope!(Demo = "Demo Feature", docs = "Scope for demo components.", order = 5);

    #[allow(dead_code)]
    #[component]
    pub fn DemoLeaf() -> Element {
        stub_view()
    }

    pub mod inner {
        use crate::stub_view;
        use runtime_core::{component, doc_scope, Element};

        // Custom slug here to prove the `slug =` override path. Scopes are
        // flat — a nearer-module scope just wins assignment, no parent.
        doc_scope!(Inner = "Inner Feature", slug = "inner-feature");

        #[allow(dead_code)]
        #[component]
        pub fn InnerLeaf() -> Element {
            stub_view()
        }
    }
}

#[test]
fn doc_scope_registers_with_slug_and_title() {
    let demo = catalog::lookup_scope("demo").expect("demo scope registered");
    assert_eq!(demo.title, "Demo Feature");
    assert!(demo.docs.contains("demo components"), "docs = {:?}", demo.docs);
    assert_eq!(demo.order, 5);

    // Explicit `slug =` override is honored.
    let inner = catalog::lookup_scope("inner-feature")
        .expect("inner scope registered under its custom slug");
    assert_eq!(inner.title, "Inner Feature");
}

#[test]
fn scope_for_picks_nearest_enclosing_scope() {
    let cat = catalog::ResolvedCatalog::build();

    // Same-module declaration wins for the inner leaf.
    let inner_leaf = find_entry("InnerLeaf");
    let s = cat
        .scope_for(inner_leaf.module_path)
        .expect("InnerLeaf resolves to a scope");
    assert_eq!(s.slug, "inner-feature", "nearest (same-module) scope wins");

    // The outer leaf falls to the outer scope.
    let demo_leaf = find_entry("DemoLeaf");
    let s = cat
        .scope_for(demo_leaf.module_path)
        .expect("DemoLeaf resolves to a scope");
    assert_eq!(s.slug, "demo");

    // A component at the crate root with no `doc_scope!` ancestor has no
    // scope — the default/root fallback lives at a higher layer, not here.
    let unscoped = find_entry("democomponent");
    assert!(
        cat.scope_for(unscoped.module_path).is_none(),
        "unscoped module should yield None, got {:?}",
        cat.scope_for(unscoped.module_path).map(|s| s.slug),
    );
}

// ---------------------------------------------------------------------
// Assertions.

#[test]
fn democomponent_registers_in_catalog() {
    let entries: Vec<_> = catalog::entries().collect();
    let demo = entries.iter().find(|e| e.name == "democomponent");
    let names: Vec<&str> = entries.iter().map(|e| e.name).collect();
    assert!(demo.is_some(), "expected 'democomponent' in catalog; found: {:?}", names);

    let demo = demo.unwrap();
    assert!(
        demo.docs.contains("Doc comment whose text we'll look for"),
        "doc comment not captured: {:?}",
        demo.docs
    );
    assert!(!demo.module_path.is_empty(), "module_path empty");
    assert!(!demo.file.is_empty(), "file empty");
    assert!(demo.line > 0, "line was {}", demo.line);
    assert!(
        demo.composes.is_empty(),
        "democomponent has no ui!/jsx! body, expected empty composes; got {:?}",
        demo.composes
    );
}

#[test]
fn catalog_json_has_versioned_envelope() {
    let json = catalog::catalog_json();
    // v2 — added primitives, utilities, states, guides, methods,
    // animations, types, tools alongside the original components
    // slice. Bumped in the catalog-extension work.
    assert_eq!(json["catalog_version"], 2);
    let components = json["components"].as_array().expect("components is an array");
    let found_demo = components.iter().any(|c| c["name"] == "democomponent");
    assert!(found_demo, "democomponent missing from catalog json: {}", json);
    // Locked slices the framework ships unconditionally — should
    // appear in every catalog regardless of the consumer crate's
    // contents.
    assert!(
        json["primitives"].as_array().map_or(false, |a| !a.is_empty()),
        "primitives slice missing/empty: {}",
        json,
    );
    assert!(
        json["utilities"].as_array().map_or(false, |a| !a.is_empty()),
        "utilities slice missing/empty: {}",
        json,
    );
    assert!(
        json["states"].as_array().map_or(false, |a| a.len() == 4),
        "states slice should have exactly 4 entries; got: {:?}",
        json["states"],
    );
    assert!(
        json["guides"].as_array().map_or(false, |a| !a.is_empty()),
        "guides slice missing/empty: {}",
        json,
    );
}

/// Locked slices are framework-supplied and visible to every
/// consuming crate via `inventory`. These tests verify the
/// hand-curated tables landed and the entries carry the expected
/// metadata.
#[test]
fn primitives_table_includes_core_set() {
    let names: Vec<&str> = catalog::primitives().map(|p| p.name).collect();
    for required in &["view", "text", "button", "scroll_view", "toggle", "when"] {
        assert!(
            names.contains(required),
            "primitives table missing {:?}; got {:?}",
            required,
            names,
        );
    }
}

#[test]
fn states_table_has_exactly_the_four_interaction_states() {
    let mut names: Vec<&str> = catalog::states().map(|s| s.name).collect();
    names.sort();
    assert_eq!(names, vec!["disabled", "focused", "hovered", "pressed"]);
}

#[test]
fn utilities_table_includes_platform_accessor() {
    let utils: Vec<&catalog::UtilityEntry> = catalog::utilities().collect();
    let platform = utils
        .iter()
        .find(|u| u.name == "platform")
        .expect("`platform` utility registered");
    assert_eq!(platform.return_type_short, "Platform");
}

/// Every reactive utility and every author-typed macro carries an
/// insertable snippet, and every snippet is well-formed LSP snippet
/// syntax — the editor inserts these verbatim, so a stray `${` or a
/// missing `}` turns into garbage in the author's buffer.
#[test]
fn reactive_surface_carries_well_formed_snippets() {
    fn well_formed(s: &str) -> bool {
        // `${n:text}` and `${n}` placeholders must balance; `$n` is fine.
        let mut depth = 0i32;
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '$' if chars.peek() == Some(&'{') => {
                    chars.next();
                    depth += 1;
                    // a placeholder opens with an index
                    if !chars.peek().map_or(false, |d| d.is_ascii_digit()) {
                        return false;
                    }
                }
                '}' if depth > 0 => depth -= 1,
                _ => {}
            }
        }
        depth == 0
    }

    let reactive: Vec<&catalog::UtilityEntry> = catalog::utilities()
        .filter(|u| u.category == catalog::UtilityCategory::Reactive)
        .collect();
    for name in [
        "signal", "memo", "memo_with", "spawn_then", "untrack", "on_cleanup", "on_scope_drop",
        "provide", "inject", "watch", "reducer", "resource", "mutation", "after_ms_scoped",
        "raf_loop_scoped",
    ] {
        let u = reactive
            .iter()
            .find(|u| u.name == name)
            .unwrap_or_else(|| panic!("reactive utility `{name}` missing from the table"));
        assert!(!u.snippet.is_empty(), "`{name}` has no snippet");
        assert!(u.snippet.contains(name), "`{name}` snippet doesn't spell its own call: {:?}", u.snippet);
    }
    for u in catalog::utilities() {
        assert!(well_formed(u.snippet), "utility `{}` snippet malformed: {:?}", u.name, u.snippet);
    }
    for m in catalog::macros() {
        assert!(well_formed(m.snippet), "macro `{}` snippet malformed: {:?}", m.name, m.snippet);
        let typed_by_hand = matches!(
            m.kind,
            catalog::MacroKind::Reactive | catalog::MacroKind::Styling | catalog::MacroKind::Animation
        ) || m.name == "ui" || m.name == "component" || m.name == "props";
        if typed_by_hand {
            assert!(!m.snippet.is_empty(), "macro `{}` has no snippet", m.name);
        }
    }
    // The macro table now documents `#[props]` next to `#[component]`.
    assert!(catalog::lookup_macro("props").is_some(), "`props` missing from the macro table");

    // Round trip: the snippet survives the JSON reload the MCP server uses.
    let json = catalog::catalog_json();
    let cat = catalog::ResolvedCatalog::build_from_json(&json.to_string()).expect("rebuild");
    let effect = cat.macros().iter().find(|m| m.name == "effect").expect("effect in rebuilt catalog");
    assert_eq!(effect.snippet, "effect!({\n\t$0\n});");
    let signal = cat.utilities().iter().find(|u| u.name == "signal").expect("signal in rebuilt catalog");
    assert_eq!(signal.snippet, "let ${1:name} = signal(${2:value});");
}

#[test]
fn guides_table_includes_getting_started() {
    let getting = catalog::lookup_guide("getting-started")
        .expect("getting-started guide registered");
    assert!(getting.body.contains("Idealyst"));
    assert!(getting.order < 999, "front-matter `order` should be parsed");
}

#[test]
fn macros_table_documents_effect_and_signal() {
    // Regression for the gap this slice closes: the authoring macros
    // were undocumented in the catalog, so `effect!` was invisible and
    // authors fell back to a bare `Effect::new`. `describe` (kind `macro`) must
    // surface `effect`, mark it the recommended form, and show what it
    // expands to (the primitive underneath).
    let effect = catalog::lookup_macro("effect").expect("`effect!` macro registered");
    assert_eq!(effect.module_path, "idealyst");
    assert_eq!(effect.kind, catalog::MacroKind::Reactive);
    assert!(
        effect.expansion.contains("Effect::scoped"),
        "effect! expansion should name the primitive it lowers to: {:?}",
        effect.expansion,
    );
    assert!(
        effect.docs.contains("watch"),
        "effect! docs should document the out-of-tree counterpart (`watch`) so authors \
         don't fall back to the sealed `Effect::new`",
    );

    // A trailing `!` resolves the same entry — `list` / `describe` consumers
    // pass either spelling.
    assert!(catalog::lookup_macro("effect!").is_some());

    // Signal creation is a plain FUNCTION now — the `signal!` macro was
    // removed, so it must NOT resolve as a macro; it lives in the
    // utilities table instead (an agent asking about state creation
    // finds `signal(value)` there).
    assert!(catalog::lookup_macro("signal").is_none(), "signal! macro was removed");
    let sig = catalog::lookup_utility("signal").expect("`signal` fn documented as utility");
    assert_eq!(sig.module_path, "idealyst");
    assert_eq!(sig.category, catalog::UtilityCategory::Reactive);
    assert!(
        sig.docs.contains("macro was removed"),
        "signal docs must warn old-form users: {:?}",
        sig.docs,
    );

    // The attribute macros live here too, keyed by bare name.
    let component = catalog::lookup_macro("component").expect("`#[component]` registered");
    assert_eq!(component.invocation, "#[component]");
    assert_eq!(component.kind, catalog::MacroKind::Component);
}

#[test]
fn sdks_table_indexes_non_ui_capability_crates() {
    // A1 regression: non-UI SDK crates (net / storage / credentials /
    // server) were invisible to every catalog surface, so an agent
    // couldn't discover how to make a network request or persist data.
    // The `sdks` slice closes that — assert the data-layer crates are
    // present with a usable dep line and the right classification.
    let by_name = |needle: &str| {
        catalog::sdks()
            .find(|s| s.name == needle)
            .unwrap_or_else(|| panic!("`{needle}` SDK registered; got {:?}",
                catalog::sdks().map(|s| s.name).collect::<Vec<_>>()))
    };

    let net = by_name("net");
    assert_eq!(net.category, catalog::SdkCategory::Data);
    assert_eq!(net.kind, catalog::SdkKind::Api);
    assert!(net.dep_line.contains("net ="), "dep line is copy-pasteable: {:?}", net.dep_line);
    assert!(net.summary.to_lowercase().contains("http"), "net summary names HTTP");

    // The other capabilities the field report flagged as undiscoverable.
    for required in &["storage", "credentials", "server", "files"] {
        let s = by_name(required);
        assert_eq!(s.category, catalog::SdkCategory::Data, "{required} is a data crate");
    }

    // The component library + a scene-registry extension SDK are tagged.
    assert_eq!(by_name("idea-ui").category, catalog::SdkCategory::Ui);
    assert_eq!(by_name("webview").kind, catalog::SdkKind::External);

    // Regression (2026-08): the server-tier crates existed in the workspace
    // but had no SdkEntry, so an agent looking for centralized caching or
    // cross-instance pub/sub couldn't discover them from the MCP at all.
    for required in &["cache", "pubsub", "jobs", "email", "idealyst-config", "server-kit"] {
        let s = by_name(required);
        assert_eq!(s.category, catalog::SdkCategory::Server, "{required} is server-tier");
        assert!(
            s.dep_line.contains("optional = true"),
            "{required}'s dep line must flag the optional/server-feature gating: {:?}",
            s.dep_line
        );
    }
    assert!(by_name("pubsub").summary.contains("Topic"), "pubsub summary shows the Topic API");
    assert!(by_name("cache").summary.contains("TTL"), "cache summary names TTL");

    // Lookup helper resolves by crate name.
    assert!(catalog::lookup_sdk("net").is_some());
    assert!(catalog::lookup_sdk("no-such-crate").is_none());
}

#[test]
fn sdks_guide_enumerates_the_data_crates() {
    // The structured slice's prose home: the `sdks` guide must exist and
    // name the data crates so `describe(kind: "guide", name: "sdks")` is a real fallback.
    let guide = catalog::lookup_guide("sdks").expect("sdks guide registered");
    for required in &["net", "storage", "credentials", "server", "cache", "pubsub", "jobs"] {
        assert!(
            guide.body.contains(required),
            "sdks guide should mention `{required}`; body len {}",
            guide.body.len(),
        );
    }
    // And the server-functions guide exists for the #[server] flow.
    let srv = catalog::lookup_guide("server-functions")
        .expect("server-functions guide registered");
    assert!(srv.body.contains("#[server]"), "server-functions guide covers the macro");
}

#[test]
fn primitive_entry_is_construct_locked_to_this_crate() {
    // Compile-time check: external callers can read every pub field
    // but cannot construct one. This test asserts the read surface
    // works; the lock itself is enforced by `_seal: ()` being a
    // private field (struct-literal construction is rejected at
    // compile time from outside `mcp_catalog`).
    let view = catalog::lookup_primitive("view").expect("view primitive registered");
    let _name: &str = view.name;
    let _docs: &str = view.docs;
    let _category = view.category;
    let _backends: &[&str] = view.backends;
    // The seal exists. Construction from this crate's own integration
    // test isn't blocked (the test compiles inside `mcp_catalog`'s
    // test target — same crate, same privacy boundary).
}

#[test]
fn ui_host_records_composed_idents() {
    let entries: Vec<_> = catalog::entries().collect();
    let host = entries
        .iter()
        .find(|e| e.name == "ui_host")
        .expect("ui_host registered");

    let edge_names: Vec<&str> = host.composes.iter().map(|e| e.name).collect();
    assert!(
        edge_names.contains(&"ChildA"),
        "expected ChildA edge; got {:?}",
        edge_names
    );
    assert!(
        edge_names.contains(&"ChildB"),
        "expected ChildB edge; got {:?}",
        edge_names
    );
    assert!(
        edge_names.contains(&"ChildC"),
        "expected ChildC edge; got {:?}",
        edge_names
    );
    assert!(
        !edge_names.contains(&"nondescript_helper"),
        "nondescript_helper is in expression position, must NOT be captured; got {:?}",
        edge_names
    );

    // Per-edge line numbers: on stable Rust the proc_macro crate
    // doesn't expose source spans, so `Span::start().line` is always
    // 0 from inside a real proc-macro. The field is still populated
    // (the catalog shape is forward-compatible) — just don't assert
    // a specific value here. Future stable Rust will light this up.
    for edge in host.composes {
        let _ = edge.line;
    }
}

#[test]
fn jsx_host_records_element_idents() {
    let entries: Vec<_> = catalog::entries().collect();
    let host = entries
        .iter()
        .find(|e| e.name == "jsx_host")
        .expect("jsx_host registered");

    let edge_names: Vec<&str> = host.composes.iter().map(|e| e.name).collect();
    assert!(
        edge_names.contains(&"jsx_outer"),
        "expected jsx_outer edge; got {:?}",
        edge_names
    );
    assert!(
        edge_names.contains(&"jsx_inner"),
        "expected jsx_inner edge (child of jsx_outer); got {:?}",
        edge_names
    );
    assert!(
        edge_names.contains(&"jsx_fragmented"),
        "expected jsx_fragmented edge (child of fragment); got {:?}",
        edge_names
    );
}

#[test]
fn resolver_links_ui_host_to_actual_child_entries() {
    // End-to-end: the real global catalog (populated by `#[component]`
    // emissions) goes through `ResolvedCatalog::build()`. Each edge
    // from `ui_host` should resolve to a real entry, and the reverse
    // lookup on a child should mention `ui_host` as a user.
    let cat = catalog::ResolvedCatalog::build();

    let ui_host = cat
        .entries()
        .iter()
        .find(|e| e.name == "ui_host")
        .copied()
        .expect("ui_host in catalog");
    let ui_host_ref = catalog::EntryRef::of(ui_host);

    let edges = cat.dependencies(&ui_host_ref);
    assert!(!edges.is_empty(), "ui_host has composes edges");
    for edge in edges {
        match &edge.status {
            catalog::EdgeStatus::Resolved { target } => {
                // Transform-free dispatch: the call-site ident equals
                // the target entry name verbatim. Exact match, no case
                // folding.
                assert_eq!(
                    target.name, edge.raw_name,
                    "edge {:?} resolved to wrong target {:?}",
                    edge.raw_name, target.name,
                );
            }
            other => panic!(
                "edge {:?} expected Resolved (stub component is in same crate), got {:?}",
                edge.raw_name, other
            ),
        }
    }

    // Reverse: `ChildA` should report `ui_host` among its users.
    let child_a = cat
        .entries()
        .iter()
        .find(|e| e.name == "ChildA")
        .copied()
        .expect("ChildA in catalog");
    let users = cat.uses(&catalog::EntryRef::of(child_a));
    assert!(
        users.iter().any(|r| r.name == "ui_host"),
        "expected ui_host in ChildA's reverse adjacency; got {:?}",
        users
    );
}

/// `democomponent` has a single `&DemoProps` parameter — the macro
/// should record one `ParamSpec` whose `type_str` names the struct.
#[test]
fn single_struct_param_captured() {
    let entry = find_entry("democomponent");
    assert_eq!(entry.params.len(), 1, "expected one param; got {:?}", entry.params);
    let p = &entry.params[0];
    assert_eq!(p.name, "_props");
    // `quote!` stringifies a borrow with a space; tolerate both
    // forms so future formatter changes don't break the test.
    let normalized: String = p.type_str.chars().filter(|c| !c.is_whitespace()).collect();
    assert_eq!(normalized, "&DemoProps", "got {:?}", p.type_str);
}

/// Zero-arg components should record an empty `params` slice — not
/// panic, not record a sentinel entry.
#[test]
fn zero_arg_records_empty_params() {
    let entry = find_entry("ChildA");
    assert!(entry.params.is_empty(), "expected empty; got {:?}", entry.params);
}

/// Positional multi-parameter signature — record every parameter in
/// declaration order. Declared inside this test for tight locality;
/// it registers in the global catalog like any other `#[component]`.
#[allow(non_snake_case)]
#[component]
pub fn positional_host(idx: u32, _label: &'static str) -> Element {
    let _ = (idx, _label);
    stub_view()
}

#[test]
fn positional_params_captured_in_order() {
    let entry = find_entry("positional_host");
    assert_eq!(entry.params.len(), 2, "got {:?}", entry.params);
    assert_eq!(entry.params[0].name, "idx");
    assert_eq!(entry.params[1].name, "_label");
    assert!(
        entry.params[0].type_str.contains("u32"),
        "type_str {:?}",
        entry.params[0].type_str
    );
    assert!(
        entry.params[1].type_str.contains("str"),
        "type_str {:?}",
        entry.params[1].type_str
    );
}

/// `IdealystSchema` derive should produce a
/// `PropsSchemaEntry` whose fields carry per-field docs + the
/// `#[schema(constraint = "...")]` hint.
#[allow(dead_code)]
#[derive(Default, IdealystSchema)]
pub struct BadgeProps {
    /// Visible label text.
    pub label: String,
    pub count: u32,
    #[schema(constraint = "valid CSS color")]
    pub color: String,
}

#[test]
fn props_schema_records_fields_with_docs_and_constraints() {
    let s = catalog::lookup_schema("BadgeProps")
        .expect("BadgeProps schema registered");
    assert_eq!(s.fields.len(), 3);

    let label = s.fields.iter().find(|f| f.name == "label").unwrap();
    assert!(
        label.doc.contains("Visible label"),
        "got {:?}",
        label.doc
    );

    let color = s.fields.iter().find(|f| f.name == "color").unwrap();
    assert_eq!(color.constraint, "valid CSS color");

    let count = s.fields.iter().find(|f| f.name == "count").unwrap();
    assert_eq!(count.doc, "", "no doc → empty string");
    assert_eq!(count.constraint, "");
}

/// `ParamSpec.type_short_name` should give the bare ident of the
/// parameter type so the catalog can join `&BadgeProps` →
/// `BadgeProps` → its schema fields.
#[allow(non_snake_case)]
#[component]
pub fn badge_host(_props: &BadgeProps) -> Element {
    stub_view()
}

#[test]
fn param_records_type_short_name_for_join() {
    let entry = find_entry("badge_host");
    assert_eq!(entry.params.len(), 1);
    assert_eq!(entry.params[0].type_short_name, "BadgeProps");
}

/// A `#[idealyst_tool]` fn should land in the
/// `ToolEntry` slice with its parameters captured the same way a
/// `#[component]` records them.
#[idealyst_tool]
/// Returns a hex color darkened by `amount` (linear-light).
pub fn darken(_hex: &str, _amount: f32) -> String {
    String::new()
}

#[test]
fn idealyst_tool_registers_with_params_and_return() {
    let entry = catalog::tools()
        .find(|t| t.name == "darken")
        .expect("darken tool registered");
    assert!(entry.docs.contains("hex color darkened"));
    assert_eq!(entry.params.len(), 2);
    assert_eq!(entry.params[0].name, "_hex");
    assert_eq!(entry.params[1].name, "_amount");
    assert!(entry.return_type.contains("String"));
}

#[test]
fn catalog_json_inlines_schema_for_param() {
    let json = catalog::catalog_json();
    let components = json["components"].as_array().unwrap();
    let host = components
        .iter()
        .find(|c| c["name"] == "badge_host")
        .expect("badge_host in JSON");
    let param = &host["params"][0];
    assert_eq!(param["type_short_name"], "BadgeProps");
    let schema = param["schema"].as_array().expect("schema inlined");
    assert_eq!(schema.len(), 3);
    let names: Vec<&str> = schema.iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"label"));
    assert!(names.contains(&"count"));
    assert!(names.contains(&"color"));
}

#[test]
fn catalog_json_includes_params_array() {
    let json = catalog::catalog_json();
    let components = json["components"].as_array().expect("components");
    let demo = components
        .iter()
        .find(|c| c["name"] == "democomponent")
        .expect("democomponent in JSON");
    let params = demo["params"].as_array().expect("params is an array");
    assert_eq!(params.len(), 1);
    assert_eq!(params[0]["name"], "_props");
    assert!(params[0]["type"].is_string());
}

#[test]
fn catalog_json_includes_composes_array() {
    let json = catalog::catalog_json();
    let components = json["components"].as_array().expect("components is an array");
    let host = components
        .iter()
        .find(|c| c["name"] == "ui_host")
        .expect("ui_host present in JSON");

    let composes = host["composes"].as_array().expect("composes is an array");
    assert!(!composes.is_empty(), "ui_host composes should be non-empty in JSON");
    let first = &composes[0];
    assert!(first["name"].is_string(), "edge name should be a string");
    // `line` field is present but value is 0 on stable Rust (see note
    // in `ui_host_records_composed_idents`).
    assert!(first["line"].is_number(), "edge line should be a number");
}

/// `Foo() { Bar() }` in a `ui!` body — the collector must recurse
/// into nested children to catch `Bar`.
#[test]
fn nested_children_are_captured() {
    let entry = find_entry("nested_host");
    let names: Vec<&str> = entry.composes.iter().map(|e| e.name).collect();
    assert!(names.contains(&"ChildA"), "got {:?}", names);
    assert!(names.contains(&"ChildB"), "nested child not captured: {:?}", names);
    assert!(names.contains(&"ChildC"), "nested child not captured: {:?}", names);
}

/// `for i in iter { Foo() }` — visitor must descend into `UiNode::For.body`.
#[test]
fn for_loop_body_is_captured() {
    let entry = find_entry("for_host");
    let names: Vec<&str> = entry.composes.iter().map(|e| e.name).collect();
    assert!(
        names.contains(&"ChildA"),
        "for-body child not captured: {:?}",
        names
    );
}

/// Two separate `ui!` blocks in one body — both should contribute edges.
#[test]
fn multiple_ui_invocations_all_captured() {
    let entry = find_entry("multi_ui_host");
    let names: Vec<&str> = entry.composes.iter().map(|e| e.name).collect();
    assert!(names.contains(&"ChildA"), "first ui! lost: {:?}", names);
    assert!(names.contains(&"ChildB"), "second ui! lost: {:?}", names);
}

/// `ui! { ... };` at statement position (no `let _ = ...` wrapper)
/// must still be picked up — the visitor has a `visit_stmt_macro`
/// arm for this case.
#[test]
fn stmt_macro_position_is_captured() {
    let entry = find_entry("stmt_macro_host");
    let names: Vec<&str> = entry.composes.iter().map(|e| e.name).collect();
    assert!(
        names.contains(&"ChildA"),
        "stmt-position ui! lost: {:?}",
        names
    );
}

/// A `#[component]` with no `///` lines should produce an empty docs
/// string — no panic, no placeholder text.
#[test]
fn docless_component_records_empty_docs() {
    let entry = find_entry("docless");
    assert_eq!(entry.docs, "", "expected empty docs; got {:?}", entry.docs);
}

/// Multi-line doc comments — the macro joins them with `\n`. The
/// trailing-space stripper trims the rustc-injected leading space on
/// each line but preserves the line break.
#[test]
fn multiline_docs_preserve_newlines() {
    let entry = find_entry("multiline_docs");
    assert!(entry.docs.contains('\n'), "expected newlines; got {:?}", entry.docs);
    assert!(entry.docs.contains("Component"));
    assert!(entry.docs.contains("with three"));
    assert!(entry.docs.contains("doc lines"));
    // The blank-line paragraph break round-trips as `\n\n`.
    assert!(
        entry.docs.contains("\n\n"),
        "expected blank-line in docs; got {:?}",
        entry.docs
    );
}

/// Real cross-module proximity: root and `submodule` each declare
/// `ambiguousname`. The host inside `submodule` should resolve to
/// `submodule::ambiguousname`, the root host to the root one. This
/// exercises the resolver's same-module-wins rule against actual
/// `module_path!()` values rather than the unit tests' synthetic
/// entries.
#[test]
fn cross_module_resolution_picks_same_module() {
    let cat = catalog::ResolvedCatalog::build();

    let root_host = find_entry("root_host_with_dupe");
    let root_edges = cat.dependencies(&catalog::EntryRef::of(root_host));
    let resolved = match &root_edges[0].status {
        catalog::EdgeStatus::Resolved { target } => *target,
        other => panic!("root host edge not resolved: {:?}", other),
    };
    assert_eq!(
        resolved.module_path, root_host.module_path,
        "root host should resolve to same-module ambiguousname"
    );

    let sub_host = find_entry("submodule_host");
    let sub_edges = cat.dependencies(&catalog::EntryRef::of(sub_host));
    let resolved = match &sub_edges[0].status {
        catalog::EdgeStatus::Resolved { target } => *target,
        other => panic!("submodule host edge not resolved: {:?}", other),
    };
    assert_eq!(
        resolved.module_path, sub_host.module_path,
        "submodule host should resolve to same-module ambiguousname"
    );

    // The two `ambiguousname` entries should be distinct.
    assert_ne!(root_host.module_path, sub_host.module_path);
}

/// `dependencies()` for an entry the catalog never saw should be
/// empty, not panic.
#[test]
fn dependencies_for_unknown_host_is_empty() {
    let cat = catalog::ResolvedCatalog::build();
    let bogus = catalog::EntryRef {
        module_path: "no_such_module",
        name: "no_such_name",
    };
    assert!(cat.dependencies(&bogus).is_empty());
    assert!(cat.uses(&bogus).is_empty());
}

/// Resolver must accept an empty entry list and produce an empty
/// catalog — covers startup before any component has registered.
#[test]
fn empty_catalog_builds() {
    let cat = catalog::ResolvedCatalog::build_from(Vec::new());
    assert!(cat.entries().is_empty());
}

fn find_entry(name: &str) -> &'static catalog::ComponentEntry {
    catalog::entries()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("entry {:?} not in catalog", name))
}

// =============================================================================
// New-slice emission tests — added with the catalog v2 extension.
// =============================================================================

/// `#[derive(IdealystSchema)]` on an enum produces a `TypeEntry`
/// with shape `Enum`, including per-variant docs and payload.
#[allow(dead_code)]
#[derive(IdealystSchema)]
/// Outer enum doc that should land on `TypeEntry.docs`.
pub enum DemoSize {
    /// The smallest variant.
    Small,
    Medium,
    /// Tuple variant — payload is positional.
    Custom(u32),
    /// Struct variant — payload has named fields.
    Named {
        /// The width override.
        width: u32,
        height: u32,
    },
}

#[test]
fn enum_schema_emits_type_entry_with_variants() {
    let t = catalog::lookup_type("DemoSize").expect("DemoSize TypeEntry registered");
    let variants = match &t.shape {
        catalog::TypeShape::Enum { variants } => *variants,
        _ => panic!("expected enum shape; got {:?}", t.shape),
    };
    let names: Vec<&str> = variants.iter().map(|v| v.name).collect();
    assert_eq!(names, vec!["Small", "Medium", "Custom", "Named"]);

    let small = variants.iter().find(|v| v.name == "Small").unwrap();
    assert!(small.docs.contains("smallest"), "small.docs = {:?}", small.docs);
    assert!(small.payload.is_empty(), "unit variant has empty payload");

    let custom = variants.iter().find(|v| v.name == "Custom").unwrap();
    assert_eq!(custom.payload.len(), 1);
    assert_eq!(custom.payload[0].name, "", "tuple variant payload uses empty names");
    assert_eq!(custom.payload[0].type_str.trim(), "u32");

    let named = variants.iter().find(|v| v.name == "Named").unwrap();
    let field_names: Vec<&str> = named.payload.iter().map(|f| f.name).collect();
    assert_eq!(field_names, vec!["width", "height"]);
    let width = named.payload.iter().find(|f| f.name == "width").unwrap();
    assert!(width.doc.contains("width override"), "got {:?}", width.doc);
}

/// `#[schema(value_of = …)]` on a marker registers a `ValueEntry`
/// (and NO empty `TypeEntry` for the marker) — the open-set analogue of
/// an enum's variants, which is what makes `tone = │` completable.
#[allow(dead_code)]
#[derive(IdealystSchema)]
#[schema(value_of = "DemoToneRef", via = "demo_ui::tone")]
/// A loud demo tone.
pub struct Hype;

/// Without `via`, the spelling falls back to the defining module.
#[allow(dead_code)]
#[derive(IdealystSchema)]
#[schema(value_of = "DemoToneRef")]
pub struct Calm;

#[test]
fn value_of_marker_emits_value_entry_not_type_entry() {
    let vals: Vec<&catalog::ValueEntry> = catalog::values()
        .filter(|v| v.value_of == "DemoToneRef")
        .collect();
    let hype = vals.iter().find(|v| v.short_name == "Hype").expect("Hype registered");
    assert_eq!(hype.via, "demo_ui::tone");
    assert_eq!(hype.spelled(), "tone::Hype");
    assert_eq!(hype.import(), "demo_ui::tone");
    assert!(hype.docs.contains("loud"), "docs = {:?}", hype.docs);
    assert_eq!(hype.module_path, module_path!());

    let calm = vals.iter().find(|v| v.short_name == "Calm").expect("Calm registered");
    assert_eq!(calm.via, "");
    // `module_path!()` of an integration test is the target name.
    assert_eq!(calm.spelled(), format!("{}::Calm", module_path!().rsplit("::").next().unwrap()));
    assert_eq!(calm.import(), module_path!());

    assert!(
        catalog::lookup_type("Hype").is_none(),
        "a marker's empty TypeEntry is noise next to its ValueEntry"
    );
    // And it reaches the JSON document under `values`.
    let json = catalog::catalog_json();
    assert!(
        json["values"].as_array().unwrap().iter().any(|v| v["spelled"] == "tone::Hype"),
        "values slice missing from catalog_json"
    );
}

/// `#[derive(IdealystSchema)]` on a struct still emits the legacy
/// `PropsSchemaEntry` AND a new `TypeEntry` with shape `Struct`.
#[test]
fn struct_schema_also_emits_type_entry() {
    let t = catalog::lookup_type("BadgeProps")
        .expect("BadgeProps registered as TypeEntry too (alongside PropsSchemaEntry)");
    let fields = match &t.shape {
        catalog::TypeShape::Struct { fields } => *fields,
        _ => panic!("BadgeProps should be Struct shape"),
    };
    assert_eq!(fields.len(), 3);
}

// -----------------------------------------------------------------------------
// MethodEntry — emitted from `#[method] fn name(…) { … }` declarations
// inside `#[component]` bodies.
// -----------------------------------------------------------------------------

/// Counter component with two imperative methods. The catalog should
/// pick up both `reset` and `bump_by` with their docs and parameters.
///
/// **Inline props, not `props: &CounterProps`** — deliberately: the
/// explicit-props `#[method]` shape is a named compile error
/// (`crates/runtime/macros-expand/src/lib.rs`, the `#[method]` shape
/// check); `#[method]` requires the inline-props form.
#[component]
pub fn counter(initial: i32) -> Element {
    let _ = initial;
    let value = runtime_core::signal(0_i32);
    /// Reset the counter to zero.
    #[method]
    fn reset() {
        value.set(0);
    }
    /// Bump the counter by `n` (positive or negative).
    #[method]
    fn bump_by(n: i32) {
        value.set(value.get() + n);
    }

    stub_view()
}

#[test]
fn methods_block_emits_method_entries() {
    let methods: Vec<&catalog::MethodEntry> = catalog::methods()
        .filter(|m| m.parent_name == "counter")
        .collect();
    let names: Vec<&str> = methods.iter().map(|m| m.name).collect();
    assert!(names.contains(&"reset"), "missing reset; got {:?}", names);
    assert!(names.contains(&"bump_by"), "missing bump_by; got {:?}", names);

    let reset = methods.iter().find(|m| m.name == "reset").unwrap();
    assert!(reset.docs.contains("Reset the counter"), "got {:?}", reset.docs);
    assert_eq!(reset.params.len(), 0);

    let bump = methods.iter().find(|m| m.name == "bump_by").unwrap();
    assert_eq!(bump.params.len(), 1);
    assert_eq!(bump.params[0].name, "n");
    assert_eq!(bump.params[0].type_str.trim(), "i32");
}

// -----------------------------------------------------------------------------
// AnimationEntry — emitted from `animated!(...)` calls inside
// `#[component]` bodies.
// -----------------------------------------------------------------------------

#[component]
pub fn fader_demo() -> Element {
    let _opacity = runtime_core::animated!(0.0_f32);
    let _scale = runtime_core::animated!(1.0_f32);
    stub_view()
}

#[test]
fn animated_macros_emit_animation_entries() {
    let anims: Vec<&catalog::AnimationEntry> = catalog::animations()
        .filter(|a| a.parent_name == "fader_demo")
        .collect();
    let bindings: Vec<&str> = anims.iter().map(|a| a.binding).collect();
    assert!(
        bindings.contains(&"_opacity"),
        "expected `_opacity` binding; got {:?}",
        bindings,
    );
    assert!(
        bindings.contains(&"_scale"),
        "expected `_scale` binding; got {:?}",
        bindings,
    );

    let opacity = anims.iter().find(|a| a.binding == "_opacity").unwrap();
    assert!(
        opacity.initial.contains("0.0") && opacity.initial.contains("f32"),
        "initial should capture the literal; got {:?}",
        opacity.initial,
    );
}

// -----------------------------------------------------------------------------
// Recipes target ANY entity — not just components. A recipe
// for a free function must surface via `recipes_for`, and the cross-kind
// `resolve_entity` must tag names with their kind.
// -----------------------------------------------------------------------------

// stylesheet! — a sheet registers its axes, overrides, states and the
// properties it sets (shorthands expanded).
runtime_core::stylesheet! {
    /// A card's surface.
    pub CardSheet<()> {
        base(_t) { padding: 4.0, opacity: 1.0 }
        variant size {
            #[default]
            small(_t) {}
            large(_t) { padding: 8.0 }
        }
        override padding: f32
        state hovered(_t) { opacity: 0.9 }
    }
}

// component_styles! — a component's restyle slots, with the properties
// each sets, and its axes (each value also a marker).
runtime_core::component_styles! {
    /// A chip's slots.
    pub DemoChip<()> {
        /// The pill.
        slot root {
            base(_t) { padding: 4.0 }
            variant size { #[default] sm(_t) {} lg(_t) { padding: 8.0 } }
            state pressed(_t) { opacity: 0.8 }
        }
        slot label { base(_t) { opacity: 1.0 } }
    }
}

/// A free function (not a component) that a recipe can target.
#[allow(dead_code)]
pub fn compute_thing(x: u32) -> u32 {
    x * 2
}

recipe!(
    compute_thing,
    /// Doubling helper — call it with the input you want doubled.
    fn compute_thing_example() {
        let _ = compute_thing(21);
    }
);

#[test]
fn recipe_can_target_a_free_function() {
    let cat = catalog::ResolvedCatalog::build();
    let recs = cat.recipes_for("compute_thing");
    let r = recs
        .iter()
        .find(|r| r.name == "compute_thing_example")
        .unwrap_or_else(|| {
            panic!(
                "recipe targeting a free fn should surface via recipes_for; got {:?}",
                recs.iter().map(|r| r.name).collect::<Vec<_>>(),
            )
        });
    assert_eq!(r.target, "compute_thing", "recipe target should be the fn name");
    assert!(r.docs.contains("Doubling helper"), "recipe docs = {:?}", r.docs);
}

#[test]
fn resolve_entity_tags_kinds() {
    use catalog::EntityKind;
    let cat = catalog::ResolvedCatalog::build();

    // A component resolves as Component.
    let m = cat.resolve_entity("ui_host");
    assert!(
        m.iter().any(|e| e.kind == EntityKind::Component && e.name == "ui_host"),
        "ui_host should resolve as Component; got {:?}",
        m,
    );

    // The framework `platform` utility resolves as Utility.
    let m = cat.resolve_entity("platform");
    assert!(
        m.iter().any(|e| e.kind == EntityKind::Utility),
        "platform should resolve as Utility; got {:?}",
        m,
    );

    // A primitive resolves as Primitive (snake_case or pascal name).
    let m = cat.resolve_entity("view");
    assert!(
        m.iter().any(|e| e.kind == EntityKind::Primitive),
        "view should resolve as Primitive; got {:?}",
        m,
    );

    // An unknown name yields no matches (not a panic).
    assert!(cat.resolve_entity("definitely_not_a_thing_xyz").is_empty());
}

// -----------------------------------------------------------------------------
// catalog_version + cross-slice presence.
// -----------------------------------------------------------------------------

#[test]
fn catalog_json_v2_includes_every_new_slice() {
    let json = catalog::catalog_json();
    for slice in &[
        "primitives",
        "utilities",
        "macros",
        "states",
        "guides",
        "methods",
        "animations",
        "types",
        "values",
        "tools",
        "scopes",
        "sdks",
        "icon_sets",
    ] {
        assert!(
            json[slice].is_array(),
            "catalog v2 missing `{}` slice: {}",
            slice,
            json,
        );
    }
}

// -----------------------------------------------------------------------------
// Round-trip guard: catalog_json() → build_from_json() must reproduce every
// slice the in-process `build()` sees. This pins the *equivalence* of the
// serialize (to_json) and deserialize (leak-from-json) halves so the
// CatalogSlice trait migration is provably behavior-preserving — if either
// half drifts, the per-slice counts or the spot-checked fields diverge.
// -----------------------------------------------------------------------------

#[test]
fn catalog_json_round_trips_through_build_from_json() {
    use catalog::ResolvedCatalog;

    // `Value: Display` renders JSON, so the round-trip needs no
    // serde_json dep of its own (the suite reaches the catalog only
    // through the `__mcp` anchor).
    let json_str = catalog::catalog_json().to_string();
    let rebuilt = ResolvedCatalog::build_from_json(&json_str)
        .expect("build_from_json should accept catalog_json output");
    let direct = ResolvedCatalog::build();

    // Every slice must survive the round-trip with the same cardinality.
    assert_eq!(
        rebuilt.entries().len(),
        direct.entries().len(),
        "component count drifted through JSON round-trip",
    );
    assert_eq!(rebuilt.primitives().len(), direct.primitives().len(), "primitives");
    assert_eq!(rebuilt.utilities().len(), direct.utilities().len(), "utilities");
    assert_eq!(rebuilt.macros().len(), direct.macros().len(), "macros");
    assert_eq!(rebuilt.states().len(), direct.states().len(), "states");
    assert_eq!(rebuilt.guides().len(), direct.guides().len(), "guides");
    assert_eq!(rebuilt.methods().len(), direct.methods().len(), "methods");
    assert_eq!(rebuilt.animations().len(), direct.animations().len(), "animations");
    assert_eq!(rebuilt.types().len(), direct.types().len(), "types");
    assert_eq!(rebuilt.tools().len(), direct.tools().len(), "tools");
    assert_eq!(rebuilt.recipes().len(), direct.recipes().len(), "recipes");
    assert_eq!(rebuilt.scopes().len(), direct.scopes().len(), "scopes");
    assert_eq!(rebuilt.sdks().len(), direct.sdks().len(), "sdks");
    assert_eq!(rebuilt.icon_sets().len(), direct.icon_sets().len(), "icon_sets");

    // A scope survives the JSON boundary with its fields intact.
    let rebuilt_inner = rebuilt
        .scopes()
        .iter()
        .find(|s| s.slug == "inner-feature")
        .expect("inner scope survives round-trip");
    assert_eq!(rebuilt_inner.title, "Inner Feature", "scope title lost in round-trip");

    // A recipe keeps its target across the boundary.
    let rebuilt_recipe = rebuilt
        .recipes()
        .iter()
        .find(|r| r.name == "compute_thing_example")
        .expect("recipe survives round-trip");
    assert_eq!(rebuilt_recipe.target, "compute_thing", "recipe target lost in round-trip");

    // An SDK keeps its dep line + classification across the wire — the
    // fields an agent needs to actually add the crate.
    let rebuilt_net = rebuilt
        .sdks()
        .iter()
        .find(|s| s.name == "net")
        .expect("net SDK survives round-trip");
    assert!(rebuilt_net.dep_line.contains("net ="), "sdk dep_line lost in round-trip");
    assert_eq!(rebuilt_net.category, catalog::SdkCategory::Data, "sdk category lost");
    assert_eq!(rebuilt_net.kind, catalog::SdkKind::Api, "sdk kind lost");

    // Field-level fidelity: a component carries its docs, composes, and
    // params across the boundary intact.
    let demo = rebuilt
        .entries()
        .iter()
        .find(|e| e.name == "democomponent")
        .expect("democomponent survives round-trip");
    assert!(!demo.docs.is_empty(), "component docs lost in round-trip");
    assert_eq!(demo.params.len(), 1, "component params lost in round-trip");

    let ui_host = rebuilt
        .entries()
        .iter()
        .find(|e| e.name == "ui_host")
        .expect("ui_host survives round-trip");
    assert!(
        !ui_host.composes.is_empty(),
        "composes edges lost in round-trip",
    );

    // An enum TypeEntry keeps its variants through the boundary.
    let direct_enum_variants: usize = direct
        .types()
        .iter()
        .filter_map(|t| match &t.shape {
            catalog::TypeShape::Enum { variants } => Some(variants.len()),
            _ => None,
        })
        .sum();
    let rebuilt_enum_variants: usize = rebuilt
        .types()
        .iter()
        .filter_map(|t| match &t.shape {
            catalog::TypeShape::Enum { variants } => Some(variants.len()),
            _ => None,
        })
        .sum();
    assert_eq!(
        rebuilt_enum_variants, direct_enum_variants,
        "enum variants lost in round-trip",
    );

    // A tool keeps its params + return type.
    if let Some(direct_tool) = direct.tools().first() {
        let rebuilt_tool = rebuilt
            .tools()
            .iter()
            .find(|t| t.name == direct_tool.name)
            .expect("tool survives round-trip");
        assert_eq!(
            rebuilt_tool.params.len(),
            direct_tool.params.len(),
            "tool params lost in round-trip",
        );
        assert_eq!(
            rebuilt_tool.return_type, direct_tool.return_type,
            "tool return type lost in round-trip",
        );
    }
}

// -----------------------------------------------------------------------------
// Inventory identity across the two anchors.
//
// The emissions go through DIFFERENT anchors (`runtime_vocabulary::glue::__mcp`
// for `#[component]`, the facade root's `runtime_core::__mcp` for the
// non-retargeted derive/tool/recipe/scope emissions). Both must land in the
// one `mcp-catalog` inventory, and because the expected value below is a
// literal in this shared source, both host crates assert the SAME string. A
// retarget that dropped, duplicated, or reshaped any emission moves this
// fingerprint.
//
// Deliberately excluded from the fingerprint: `file` and `line`. `file!()`
// reports the path by which this file was `include!`d, which differs
// between the two host crates (relative vs. CARGO_MANIFEST_DIR-anchored);
// their non-emptiness is asserted by
// `democomponent_registers_in_catalog`.
// -----------------------------------------------------------------------------

/// Every macro-EMITTED slice, rendered as sorted, stable lines. The
/// framework's hand-curated static tables (primitives / utilities /
/// macros / states / guides / sdks / icon_sets) live inside the catalog
/// crate itself and are independent of the emission path, so they are
/// covered by the per-slice tests above rather than pinned here (adding a
/// primitive must not have to touch this literal).
fn emitted_inventory_fingerprint() -> String {
    fn params(ps: &[catalog::ParamSpec]) -> String {
        ps.iter()
            .map(|p| format!("{}:{}", p.name, p.type_short_name))
            .collect::<Vec<_>>()
            .join(",")
    }
    fn fields(fs: &[catalog::PropFieldSpec]) -> String {
        fs.iter().map(|f| f.name).collect::<Vec<_>>().join(",")
    }

    let cat = catalog::ResolvedCatalog::build();
    let mut lines: Vec<String> = Vec::new();

    for e in cat.entries() {
        let composes = e
            .composes
            .iter()
            .map(|c| c.name)
            .collect::<Vec<_>>()
            .join(",");
        lines.push(format!(
            "component {}::{} params=[{}] composes=[{}] docs={}",
            e.module_path,
            e.name,
            params(e.params),
            composes,
            e.docs.trim().is_empty() as u8,
        ));
    }
    for s in cat.scopes() {
        lines.push(format!(
            "scope {} title={:?} order={} module={}",
            s.slug, s.title, s.order, s.module_path
        ));
    }
    for t in cat.types() {
        let shape = match &t.shape {
            catalog::TypeShape::Struct { fields: f } => format!("struct[{}]", fields(f)),
            catalog::TypeShape::Enum { variants } => format!(
                "enum[{}]",
                variants
                    .iter()
                    .map(|v| format!("{}({})", v.name, fields(v.payload)))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        };
        lines.push(format!("type {}::{} {}", t.module_path, t.short_name, shape));
    }
    for v in cat.values() {
        lines.push(format!(
            "value {}::{} of={} via={:?}",
            v.module_path, v.short_name, v.value_of, v.via
        ));
    }
    for s in catalog::schemas() {
        lines.push(format!(
            "schema {}::{} [{}]",
            s.module_path,
            s.short_name,
            fields(s.fields)
        ));
    }
    for t in cat.tools() {
        lines.push(format!(
            "tool {}::{} params=[{}] -> {}",
            t.module_path,
            t.name,
            params(t.params),
            t.return_type.trim()
        ));
    }
    for m in cat.methods() {
        lines.push(format!(
            "method {}::{}::{} params=[{}]",
            m.parent_module_path,
            m.parent_name,
            m.name,
            params(m.params)
        ));
    }
    for a in cat.animations() {
        lines.push(format!(
            "animation {}::{}::{} initial={}",
            a.parent_module_path,
            a.parent_name,
            a.binding,
            a.initial.replace(' ', "")
        ));
    }
    for r in cat.recipes() {
        lines.push(format!(
            "recipe {} target={} uses=[{}] source_bytes={}",
            r.name,
            r.target,
            r.uses.join(","),
            r.source.len()
        ));
    }
    for v in cat.declarative_verdicts() {
        let kinds = v.reasons.iter().map(|r| r.kind).collect::<Vec<_>>().join(",");
        lines.push(format!("verdict {}::{} declarative={} reasons=[{}]", v.module_path, v.name, v.declarative as u8, kinds));
    }
    for d in cat.declarative_entries() {
        lines.push(format!("declarative {}::{} json_bytes={}", d.module_path, d.name, d.json.len()));
    }
    for c in cat.choice_types() {
        lines.push(format!("choice {}::{} keys=[{}]", c.module_path, c.name, c.keys.join(",")));
    }
    for f in cat.declarative_fns() {
        let args = f.args.iter().map(|a| format!("{}:{}", a.name, a.ty)).collect::<Vec<_>>().join(",");
        lines.push(format!("declarative_fn {}::{} action={} args=[{}]", f.module_path, f.name, f.action, args));
    }
    for c in cat.declarative_calls() {
        lines.push(format!("calls {}::{} [{}]", c.module_path, c.name, c.calls.join(",")));
    }
    for s in cat.declarative_sheets() {
        lines.push(format!("sheets {}::{} json_bytes={}", s.module_path, s.name, s.json.len()));
    }

    lines.sort();
    lines.join("\n")
}

/// The pinned inventory, one line per emitted entry, sorted. Regenerate
/// ONLY when an emission genuinely changed, and only after confirming
/// every leg produces the new value — a diff here that appears on ONE
/// leg is a retarget bug, not a stale literal.
const EXPECTED_EMITTED_INVENTORY: &[&str] = &[
    "animation registers_component::fader_demo::_opacity initial=0.0_f32",
    "animation registers_component::fader_demo::_scale initial=1.0_f32",
    "calls registers_component::DropChip [drop_chip]",
    "choice registers_component::ChipTone keys=[neutral,danger]",
    "component registers_component::Ambiguousname params=[] composes=[] docs=0",
    "component registers_component::ChildA params=[] composes=[] docs=1",
    "component registers_component::ChildB params=[] composes=[] docs=1",
    "component registers_component::ChildC params=[] composes=[] docs=1",
    "component registers_component::Chip params=[label:Reactive,tone:Reactive] composes=[text] docs=0",
    "component registers_component::DropChip params=[label:Reactive,on_dropped:Event] composes=[button] docs=0",
    "component registers_component::Nest params=[props:NestProps] composes=[view] docs=1",
    "component registers_component::Seat params=[tone:Reactive,styles:SeatSlotStyles,test_id:Option] composes=[view] docs=0",
    "component registers_component::badge_host params=[_props:BadgeProps] composes=[] docs=0",
    "component registers_component::counter params=[initial:Reactive,bind_to:Option] composes=[] docs=0",
    "component registers_component::democomponent params=[_props:DemoProps] composes=[] docs=0",
    "component registers_component::docless params=[] composes=[] docs=1",
    "component registers_component::fader_demo params=[] composes=[] docs=1",
    "component registers_component::for_host params=[] composes=[view,ChildA] docs=0",
    "component registers_component::jsx_fragmented params=[] composes=[] docs=1",
    "component registers_component::jsx_host params=[] composes=[jsx_outer,jsx_inner,jsx_fragmented] docs=0",
    "component registers_component::jsx_inner params=[] composes=[] docs=1",
    "component registers_component::jsx_outer params=[props:JsxOuterProps] composes=[view] docs=1",
    "component registers_component::multi_ui_host params=[] composes=[ChildA,ChildB] docs=0",
    "component registers_component::multiline_docs params=[] composes=[] docs=0",
    "component registers_component::nested_host params=[] composes=[Nest,ChildA,ChildB,ChildC] docs=0",
    "component registers_component::positional_host params=[idx:Reactive,_label:str] composes=[] docs=0",
    "component registers_component::root_host_with_dupe params=[] composes=[Ambiguousname] docs=1",
    "component registers_component::scoped::DemoLeaf params=[] composes=[] docs=1",
    "component registers_component::scoped::inner::InnerLeaf params=[] composes=[] docs=1",
    "component registers_component::stmt_macro_host params=[] composes=[ChildA] docs=0",
    "component registers_component::submodule::Ambiguousname params=[] composes=[] docs=1",
    "component registers_component::submodule::submodule_host params=[] composes=[Ambiguousname] docs=1",
    "component registers_component::ui_host params=[] composes=[ChildA,ChildB,ChildC] docs=0",
    "declarative registers_component::Chip json_bytes=243",
    "declarative registers_component::DropChip json_bytes=381",
    "declarative registers_component::Seat json_bytes=397",
    r#"declarative_fn registers_component::drop_chip action= args=[label:"text"]"#,
    r#"declarative_fn registers_component::keep_chip action=chips.keep args=[label:"text",tones:{"list":{"record_type":"ChipTone"}}]"#,
    "method registers_component::counter::bump_by params=[n:i32]",
    "method registers_component::counter::reset params=[]",
    "recipe animated_toast target=presence uses=[button,text,view] source_bytes=2263",
    "recipe compute_thing_example target=compute_thing uses=[] source_bytes=127",
    "recipe confirm_dialog_overlay target=overlay uses=[button,overlay,text,view] source_bytes=2933",
    "recipe input_with_submit target=text_input uses=[button,text,text_input,view] source_bytes=1723",
    "recipe keyboard_game_controls target=on_key uses=[text,view] source_bytes=1746",
    "recipe keyed_list_add_remove target=ui uses=[button,text,view] source_bytes=1668",
    "recipe pointer_lock_game_controls target=on_pointer uses=[button,text,view] source_bytes=2659",
    "recipe stack_two_screens target=StackNavigator uses=[button,text,view] source_bytes=6234",
    "recipe swap_three_screens_tab_bar target=SwapNavigator uses=[button,text,view] source_bytes=5113",
    "schema registers_component::BadgeProps [label,count,color]",
    "schema registers_component::ChipProps [label,tone]",
    "schema registers_component::DropChipProps [label,on_dropped]",
    "schema registers_component::SeatProps [tone,styles,test_id]",
    "schema registers_component::counterProps [initial,bind_to]",
    "schema registers_component::positional_hostProps [idx,_label]",
    "scope core title=\"Core\" order=0 module=idealyst",
    "scope demo title=\"Demo Feature\" order=5 module=registers_component::scoped",
    "scope inner-feature title=\"Inner Feature\" order=0 module=registers_component::scoped::inner",
    "sheets registers_component::DemoChip json_bytes=435",
    "sheets registers_component::Seat json_bytes=195",
    "tool registers_component::darken params=[_hex:str,_amount:f32] -> String",
    "type registers_component::BadgeProps struct[label,count,color]",
    "type registers_component::ChipProps struct[label,tone]",
    "type registers_component::DemoSize enum[Small(),Medium(),Custom(),Named(width,height)]",
    "type registers_component::DropChipProps struct[label,on_dropped]",
    "type registers_component::SeatProps struct[tone,styles,test_id]",
    "type registers_component::counterProps struct[initial,bind_to]",
    "type registers_component::positional_hostProps struct[idx,_label]",
    "value registers_component::Calm of=DemoToneRef via=\"\"",
    r#"value registers_component::Calm of=SeatTone via="SeatTone""#,
    "value registers_component::Hype of=DemoToneRef via=\"demo_ui::tone\"",
    "value registers_component::Lg of=DemoChipSize via=\"DemoChipSize\"",
    r#"value registers_component::Loud of=SeatTone via="SeatTone""#,
    "value registers_component::Sm of=DemoChipSize via=\"DemoChipSize\"",
    "verdict registers_component::Ambiguousname declarative=0 reasons=[shape]",
    "verdict registers_component::ChildA declarative=0 reasons=[shape]",
    "verdict registers_component::ChildB declarative=0 reasons=[shape]",
    "verdict registers_component::ChildC declarative=0 reasons=[shape]",
    "verdict registers_component::Chip declarative=1 reasons=[]",
    "verdict registers_component::DropChip declarative=1 reasons=[]",
    "verdict registers_component::Nest declarative=0 reasons=[impure_let,shape,code_expression]",
    "verdict registers_component::Seat declarative=1 reasons=[]",
    "verdict registers_component::badge_host declarative=0 reasons=[shape,shape]",
    "verdict registers_component::counter declarative=0 reasons=[impure_let,needs_signals,handle,handle,shape]",
    "verdict registers_component::democomponent declarative=0 reasons=[shape,shape]",
    "verdict registers_component::docless declarative=0 reasons=[shape]",
    "verdict registers_component::fader_demo declarative=0 reasons=[animation,animation,shape]",
    "verdict registers_component::for_host declarative=0 reasons=[impure_let,shape]",
    "verdict registers_component::jsx_fragmented declarative=0 reasons=[shape]",
    "verdict registers_component::jsx_host declarative=0 reasons=[impure_let,shape]",
    "verdict registers_component::jsx_inner declarative=0 reasons=[shape]",
    "verdict registers_component::jsx_outer declarative=0 reasons=[impure_let,shape,code_expression]",
    "verdict registers_component::multi_ui_host declarative=0 reasons=[impure_let,impure_let,shape]",
    "verdict registers_component::multiline_docs declarative=0 reasons=[shape]",
    "verdict registers_component::nested_host declarative=0 reasons=[impure_let,shape]",
    "verdict registers_component::positional_host declarative=0 reasons=[impure_let,shape]",
    "verdict registers_component::root_host_with_dupe declarative=0 reasons=[impure_let,shape]",
    "verdict registers_component::scoped::DemoLeaf declarative=0 reasons=[shape]",
    "verdict registers_component::scoped::inner::InnerLeaf declarative=0 reasons=[shape]",
    "verdict registers_component::stmt_macro_host declarative=0 reasons=[shape,shape]",
    "verdict registers_component::submodule::Ambiguousname declarative=0 reasons=[shape]",
    "verdict registers_component::submodule::submodule_host declarative=0 reasons=[impure_let,shape]",
    "verdict registers_component::ui_host declarative=0 reasons=[impure_let,impure_let,shape]",
];

#[test]
fn catalog_inventory_is_identical_across_cores() {
    let actual = emitted_inventory_fingerprint();
    assert_eq!(
        actual,
        EXPECTED_EMITTED_INVENTORY.join("\n"),
        "\n--- catalog emission inventory drifted ---\nIf this fails on ONE core only, the \
         retarget lost/gained an emission — fix the lowering, not this literal.\nactual:\n{actual}\n"
    );
}

// ── `#[component(declarative)]` (docs/specs/3868-design-primitives.md §9.1)
//
// Every component registers a `DeclarativeVerdict`; `Chip` opts in, so it
// also registers its definition, whose choice prop resolves to the keys
// `ChipTone`'s `derive(PropControl)` registers.

#[derive(Clone, Copy, PartialEq, Default, runtime_core::PropControl)]
pub enum ChipTone {
    #[default]
    Neutral,
    Danger,
}

/// A small label.
#[component(declarative)]
#[allow(unused_variables)]
pub fn Chip(label: String, tone: ChipTone) -> Element {
    ui! { text { "{label}" } }
}

/// Keep a chip.
#[runtime_core::declarative_fn(name = "chips.keep")]
#[allow(unused_variables)]
pub fn keep_chip(label: String, tones: Vec<ChipTone>) {}

/// Drop a chip.
#[runtime_core::declarative_fn]
#[allow(unused_variables)]
pub fn drop_chip(label: String) {}

/// A chip that goes away.
#[component(declarative)]
#[allow(unused_variables)]
pub fn DropChip(label: String, dropped: runtime_core::Event<ChipTone>) -> Element {
    ui! { button(label = "x", on_click = [drop_chip(label), dropped(ChipTone::Danger)]) }
}

#[test]
fn a_declarative_component_registers_its_definition_and_verdict() {
    let cat = catalog::ResolvedCatalog::build();
    let find = |name: &str| *cat.entries().iter().find(|e| e.name == name).unwrap_or_else(|| panic!("no {name}"));

    let chip = cat.declarative_verdict(find("Chip")).expect("a verdict for Chip");
    assert!(chip.declarative && chip.reasons.is_empty(), "{:?}", chip.to_json());
    assert_eq!(chip.placement(), "declarative");
    let def = cat.declarative_definition(find("Chip")).expect("Chip's definition");
    assert_eq!(def["name"], "Chip");
    let tone = def["props"].as_array().unwrap().iter().find(|p| p["name"] == "tone").unwrap();
    assert_eq!(tone["type"]["choice"][0], "neutral");
    assert_eq!(tone["type"]["choice"][1], "danger");

    // What a handler calls is named by its full path, from the marked
    // function's own entry, whose choice argument resolves too.
    let def = cat.declarative_definition(find("DropChip")).expect("DropChip's definition");
    let press = &def["body"][0]["props"]["on_click"];
    assert_eq!(press[0]["call"], "registers_component::drop_chip");
    assert_eq!(press[1]["emit"], "on_dropped");
    assert_eq!(def["props"][1]["type"]["event"][0]["choice"][1], "danger");
    let keep = cat.declarative_fn_named("chips.keep", "registers_component").expect("the action's function");
    assert_eq!((keep.name, keep.doc, keep.args[1].name), ("keep_chip", "Keep a chip.", "tones"));
    let args = cat.declarative_fn_args(keep).unwrap();
    assert_eq!((args[0].as_str(), args[1]["list"]["choice"][0].as_str()), (Some("text"), Some("neutral")));

    // A component that didn't opt in still has a verdict, and no definition.
    assert!(cat.declarative_verdict(find("ui_host")).is_some());
    assert!(cat.declarative_definition(find("ui_host")).is_none());
}

// ── a declarative component with `styles` and `test_id` (#4238, #4239) ──

runtime_core::component_styles! {
    pub Seat<()> {
        slot root { base(_t) { opacity: 1.0 } variant tone { #[default] calm(_t) {} loud(_t) { opacity: 0.5 } } }
    }
}

/// A place for a control, restyled and found like any other component.
#[component(declarative)]
pub fn Seat(
    #[prop(default = SeatTone::Calm)] tone: SeatTone,
    #[prop(static)] styles: SeatSlotStyles,
    #[prop(static)] test_id: Option<&'static str>,
) -> Element {
    ui! { view(style = SeatStyles::root().set(tone).overridden(styles.root.as_ref()), test_id = test_id) }
}

/// The verdict is declarative, and the definition has `test_id` and no word
/// of `styles`.
#[test]
fn bug_4238_4239_styles_and_test_id_leave_the_verdict_declarative() {
    let cat = catalog::ResolvedCatalog::build();
    let seat = *cat.entries().iter().find(|e| e.name == "Seat").expect("Seat");
    let verdict = cat.declarative_verdict(seat).expect("a verdict");
    assert!(verdict.declarative && verdict.reasons.is_empty(), "{:?}", verdict.to_json());
    let def = cat.declarative_definition(seat).expect("a definition");
    let props: Vec<&str> = def["props"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(props, ["tone", "test_id"]);
    let root = &def["body"][0]["props"];
    assert_eq!(root["test_id"]["prop"], "test_id");
    assert_eq!(root["style"]["sheet"], "root");
    assert_eq!(root["style"].as_object().unwrap().len(), 2, "the sheet and its axes: {root}");
}

/// A theme's token set and its two modes: each `#[theme]` fn registers a
/// `ThemeEntry` with its values as data.
#[allow(dead_code)]
mod demo_theme {
    use runtime_core::{derived, theme, Color, Derived, Tokens};

    #[derive(Tokens, Clone)]
    pub struct DemoTokens {
        pub ink: Color,
        pub edge: Derived<Color>,
    }

    #[theme(name = "demo", mode = "light", scheme = "light", default_mode = "system")]
    pub fn demo_light() -> DemoTokens {
        DemoTokens { ink: "#111111".into(), edge: derived!(alpha(ink, 50%)) }
    }

    #[theme(name = "demo", mode = "dark", scheme = "dark")]
    pub fn demo_dark() -> DemoTokens {
        DemoTokens { ink: "#EEEEEE".into(), ..demo_light() }
    }
}

#[test]
fn a_theme_fn_registers_its_values() {
    let themes: Vec<_> = catalog::declarative::themes().filter(|t| t.module_path.ends_with("::demo_theme")).collect();
    let json = |name: &str| themes.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no {name}")).json;
    assert_eq!(themes.len(), 2);
    for part in [r#""theme":"demo""#, r#""mode":"light""#, r#""default_mode":"system""#, r#""returns":"DemoTokens""#, "alpha(ink, 50%)"] {
        assert!(json("demo_light").contains(part), "{part}: {}", json("demo_light"));
    }
    assert!(json("demo_dark").contains(r#""call":"demo_light""#), "{}", json("demo_dark"));
}
