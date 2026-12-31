//! T-29 (docs/specs/3868-design-primitives.md §12) through the tools: a
//! design placing components written in Rust, read from source.

use anyhow::{Context, Result};
use design_mcp::format3::{self, Catalogued, Project, TOKENS_FILE};
use design_mcp::rust::{by_namespace, imports, open, reach, settle, Opened, Start};
use design_model::v3::{Definition, LibraryTokens};
use design_model::vocab::{SourceCatalog, SourceComponent, SourceCrate, Vocabulary};
use rmcp::{model::CallToolRequestParams, transport::TokioChildProcess, ServiceExt};
use serde_json::{json, Value as Json};

type Client = rmcp::service::RunningService<rmcp::RoleClient, ()>;

async fn call(client: &Client, tool: &'static str, args: Json) -> Result<(String, bool)> {
    let result = client.call_tool(CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone())).await?;
    let text = result.content.iter().filter_map(|c| c.as_text().map(|t| t.text.as_str())).collect::<String>();
    Ok((text, result.is_error == Some(true)))
}

fn write(dir: &std::path::Path, path: &str, text: &str) {
    let file = dir.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

fn screen(name: &str, body: Json) -> String {
    json!({"format": 3, "kind": "screen", "name": name, "body": body}).to_string()
}

/// #4317: idea-ui's Divider is declarative, and a design placing it as one
/// was refused: the catalog said nothing of a library's definitions.
#[tokio::test]
async fn regression_4317_a_library_declarative_component_places_without_native() -> Result<()> {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).context("the repo")?;
    let dir = tempfile::tempdir()?;
    write(
        dir.path(),
        "Cargo.toml",
        &format!("[package]\nname = \"scratch-app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n[dependencies]\nidea-ui = {{ path = {:?} }}\n", repo.join("crates/ui/idea-ui")),
    );
    // The framework's own manifests name its registry.
    write(dir.path(), ".cargo/config.toml", "[registries.idealyst]\nindex = \"sparse+https://crates.idealyst.io/index/\"\n");
    std::fs::copy(repo.join("Cargo.lock"), dir.path().join("Cargo.lock"))?;
    write(dir.path(), "src/lib.rs", "");
    write(dir.path(), "design/home.screen.json", &screen("Home", json!([{"id": "line", "c": "idea_ui::Divider", "props": {"axis": {"choice": "vertical"}}}])));
    // Rust takes both with no props: each axis has a default.
    write(dir.path(), "design/bare.screen.json", &screen("Bare", json!([{"id": "line", "c": "idea_ui::Divider"}, {"id": "wait", "c": "idea_ui::Spinner"}])));
    write(dir.path(), "design/button.screen.json", &screen("Buttons", json!([{"id": "go", "c": "idea_ui::Button", "props": {"label": {"text": "Go"}}}])));

    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
    cmd.env("DESIGN_MCP_PREVIEW", "off").arg("--project").arg(dir.path());
    let client = ().serve(TokioChildProcess::new(cmd)?).await.context("design-mcp handshake")?;

    let (text, _) = call(&client, "design_check", json!({"path": "design/home.screen.json"})).await?;
    assert!(text.starts_with("0 error(s), 1 warning(s)") && text.contains("[library-token] line"), "{text}");
    let (text, _) = call(&client, "design_check", json!({"path": "design/bare.screen.json"})).await?;
    assert!(text.starts_with("0 error(s)") && !text.contains("missing-prop"), "{text}");
    let (text, _) = call(&client, "design_check", json!({"path": "design/button.screen.json"})).await?;
    assert!(text.contains("error [not-declarative] go"), "a Rust one still says it is: {text}");
    let (text, error) = call(&client, "design_check", json!({"path": "idea_ui::Divider"})).await?;
    assert!(!error && text.starts_with("No errors or warnings.") && text.contains("divider.rs:"), "{text}");

    let (text, _) = call(&client, "vocabulary", json!({"kind": "component", "name": "idea_ui::Divider"})).await?;
    let entry: Json = serde_json::from_str(&text)?;
    assert_eq!(entry["declarative"], json!(true), "{text}");
    assert!(entry["props"].as_array().is_some_and(|p| p.iter().any(|p| p["name"] == "axis")), "{text}");
    let (text, _) = call(&client, "vocabulary", json!({"kind": "declarative", "filter": "divider"})).await?;
    assert!(text.contains("idea_ui (idea-ui ") && text.contains("idea_ui::Divider (") && !text.contains("Spacer"), "{text}");

    // Its source is the only place it is edited.
    let (text, error) = call(&client, "design_edit", json!({"path": "idea_ui::Divider", "ops": []})).await?;
    assert!(error && text.contains("read only"), "{text}");

    let (text, error) = call(&client, "design_generate", json!({"path": "design/home.screen.json"})).await?;
    assert!(!error && text.contains("use idea_ui::{Divider, DividerAxis}") && text.contains("axis = DividerAxis::Vertical"), "{text}");
    client.cancel().await?;
    Ok(())
}

/// A library `kit` with a declarative `Rule`, which reads its tokens, a
/// private `Dot`, and `base`, a crate only `kit` depends on.
fn library() -> Catalogued {
    let rule = json!({"format": 3, "kind": "component", "name": "Rule",
        "sheets": {"line": {"base": {
            "background": {"token": "color-line"}, "height": {"token": "size-hair"}, "width": {"token": "size-line"}, "padding_top": {"token": "spacing-md"}}}},
        "body": [{"id": "n0", "c": "view", "props": {"style": {"sheet": "line"}}, "children": [{"id": "n1", "c": "kit::Dot"}, {"id": "n2", "c": "base::Gap"}]}]});
    let empty = |name: &str| json!({"format": 3, "kind": "component", "name": name, "body": [{"id": "n0", "c": "view"}]});
    let component = |krate: &str, name: &str, private: bool, def: Json| SourceComponent {
        path: format!("{krate}::{name}"),
        name: name.into(),
        krate: krate.into(),
        file: format!("{krate}/src/lib.rs"),
        line: 3,
        private,
        declarative: true,
        definition: Some(Definition::load(&def.to_string()).unwrap()),
        import: format!("{krate}::{name}"),
        ..Default::default()
    };
    let tokens: LibraryTokens = serde_json::from_value(json!({
        "kinds": {"color-line": "color", "size-hair": "length", "spacing-md": "length"},
        "values": {"color-line": {"color": "#111111"}, "size-hair": {"px": 1}, "spacing-md": {"px": 99}}
    }))
    .unwrap();
    let krate = |name: &str, direct: bool| SourceCrate { name: name.into(), package: format!("acme-{name}"), version: "1.0.0".into(), direct, tokens: tokens.clone(), ..Default::default() };
    let source = SourceCatalog {
        crates: vec![krate("base", false), krate("kit", true)],
        components: vec![component("base", "Gap", false, empty("Gap")), component("kit", "Dot", true, empty("Dot")), component("kit", "Rule", false, rule)],
        ..Default::default()
    };
    Catalogued::of(&Vocabulary { source, ..Default::default() })
}

fn project(files: &[(&str, String)]) -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    for (path, body) in files.iter().chain(&[
        (TOKENS_FILE, format3::starter_tokens().save()),
        ("design/themes/default.theme.json", format3::starter_theme().save()),
    ]) {
        write(dir.path(), path, body);
    }
    let p = Project::load(dir.path());
    (dir, p)
}

/// T-29 point 6: the design's value, the library's, none; and a design file
/// has no token only a library has.
#[test]
fn a_library_token_draws_with_the_designs_value_then_the_librarys_then_none() {
    const HOME: &str = "design/home.screen.json";
    let catalogued = library();
    let (_dir, p) = project(&[(HOME, screen("Home", json!([{"id": "line", "c": "kit::Rule"}, {"id": "again", "c": "kit::Rule"}])))]);
    let checked = format3::check(&p, HOME, &catalogued);
    let found: Vec<(&str, &str, Option<&str>)> = checked.problems.iter().map(|p| (p.severity, p.rule.as_str(), p.node.as_deref())).collect();
    assert_eq!(found, [("warning", "library-token", Some("line")), ("warning", "unread-token", Some("line"))], "once: {}", checked.text);
    assert!(checked.problems[0].message.ends_with("`color-line`, `size-hair`"), "{}", checked.text);
    assert!(checked.problems[1].message.ends_with("`size-line`"), "{}", checked.text);

    let Some(format3::File::Definition(home)) = p.files.get(HOME) else { panic!("{:?}", p.unreadable) };
    let reached = reach(&p, &catalogued, [Start::File(HOME, home)]);
    assert_eq!(reached.rust.iter().collect::<Vec<_>>(), ["base::Gap", "kit::Dot", "kit::Rule"], "what a library places, its own rules decide");
    let settled = settle(&reached.rust, &p.scope(HOME, &catalogued), &catalogued);
    let theme = design_model::v3::resolve("default", &p.library(), format3::manifest()).0.unwrap().with_library(&settled.tokens);
    for mode in &theme.modes {
        assert_eq!(mode.values["spacing-md"], json!({"px": 12}), "the design's own");
        assert_eq!(mode.values["color-line"], json!({"color": "#111111"}));
        assert_eq!(mode.values["size-line"], json!({"px": 0}));
    }

    let own = json!([{"id": "root", "c": "view", "props": {"style": {"sheet": "s"}}}]);
    let own = json!({"format": 3, "kind": "screen", "name": "Own", "sheets": {"s": {"base": {"background": {"token": "color-line"}}}}, "body": own});
    let (_dir, p) = project(&[(HOME, own.to_string())]);
    let checked = format3::check(&p, HOME, &catalogued);
    assert!(checked.errors && checked.text.contains("[unknown-token]"), "{}", checked.text);
}

/// 9.6 and D-83: what a design can't place says why, and still opens.
#[test]
fn a_component_the_design_cannot_place_says_why() {
    const HOME: &str = "design/home.screen.json";
    let catalogued = library();
    let (_dir, p) = project(&[(HOME, screen("Home", json!([{"id": "a", "c": "base::Gap"}, {"id": "b", "c": "kit::Dot"}])))]);
    let text = format3::check(&p, HOME, &catalogued).text;
    assert!(text.contains("add `acme-base` to Cargo.toml") && text.contains("`kit::Dot` is private to `acme-kit`"), "{text}");
    assert_eq!(imports(&p, &catalogued).keys().collect::<Vec<_>>(), ["kit::Rule"]);
    assert_eq!(by_namespace(&p, Vec::new(), &catalogued, None, |_| true), ["kit:", "  declarative: kit::Rule"]);
    assert!(matches!(open(&p, &catalogued, "kit::Dot"), Ok(Opened::Rust(c)) if c.name == "Dot"));
    assert!(matches!(open(&p, &catalogued, "kit/src/lib.rs::Dot"), Ok(Opened::Rust(_))));
    assert!(matches!(open(&p, &catalogued, HOME), Ok(Opened::File(f)) if f == HOME));
    assert!(open(&p, &catalogued, "kit::Gone").unwrap_err().contains("no component"));
}
