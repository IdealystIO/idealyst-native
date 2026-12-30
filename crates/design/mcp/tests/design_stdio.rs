//! Exercise the installed command's protocol on format-3 projects in
//! temporary directories. These tools read local content and do not launch
//! a nested host build.
use anyhow::{Context, Result};
use rmcp::{model::CallToolRequestParams, transport::TokioChildProcess, ServiceExt};
use serde_json::json;

/// A design-mcp on stdio over `dir`, with the live preview off (it writes
/// .idealyst/ beside the designs).
async fn serve(dir: &std::path::Path) -> Result<rmcp::service::RunningService<rmcp::RoleClient, ()>> {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
    cmd.env("DESIGN_MCP_PREVIEW", "off");
    cmd.arg("--project").arg(dir);
    ().serve(TokioChildProcess::new(cmd)?).await.context("design-mcp handshake")
}

/// Call `tool`, returning its text and whether it was an error.
async fn call(client: &rmcp::service::RunningService<rmcp::RoleClient, ()>, tool: &'static str, args: serde_json::Value) -> Result<(String, bool)> {
    let result = client.call_tool(CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone())).await?;
    let text = result.content.iter().filter_map(|c| c.as_text().map(|t| t.text.as_str())).collect::<String>();
    Ok((text, result.is_error == Some(true)))
}

#[tokio::test]
async fn design_stdio_lists_its_tools_and_serves_advice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let client = serve(dir.path()).await?;
    let tools = client.list_all_tools().await?;
    for name in [
        "vocabulary",
        "design_guide",
        "design_new",
        "design_get",
        "design_edit",
        "design_check",
        "design_preview",
        "design_generate",
        "design_asset",
    ] {
        assert!(tools.iter().any(|t| t.name == name), "{name}");
    }
    for (tool, args, want) in [
        ("design_guide", json!({"kind":"skill","name":"states"}), "ListStates"),
        ("vocabulary", json!({"kind":"recipe","filter":"settings"}), "settings_form"),
        ("design_guide", json!({"kind":"rule","name":"failed-state"}), "retry"),
    ] {
        let (text, error) = call(&client, tool, args).await?;
        assert!(!error && text.to_lowercase().contains(&want.to_lowercase()), "{tool} {text}");
    }
    client.cancel().await?;
    Ok(())
}

/// WP-G (docs/specs/3868-design-primitives.md, Q5 answer): the first
/// design_new in an empty project also writes a starter token set and
/// theme, and every file it wrote checks clean.
#[tokio::test]
async fn design_new_on_an_empty_project_then_design_check_reports_clean() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let client = serve(dir.path()).await?;
    let (text, error) = call(&client, "design_new", json!({"name": "Home"})).await?;
    assert!(!error, "{text}");
    assert!(text.contains("design/tokens.json") && text.contains("design/themes/default.theme.json"), "{text}");
    for path in ["design/home.screen.json", "design/tokens.json", "design/themes/default.theme.json"] {
        assert!(dir.path().join(path).is_file(), "{path}");
        let (text, error) = call(&client, "design_check", json!({"path": path})).await?;
        assert!(!error && text.starts_with("No errors or warnings."), "{path}: {text}");
    }
    let (text, error) = call(&client, "design_new", json!({"kind": "component", "name": "Panel"})).await?;
    assert!(!error && text.contains("Check: No errors or warnings."), "{text}");
    assert!(!text.contains("starter"), "a second file writes no starters: {text}");
    let (text, error) = call(&client, "design_new", json!({"name": "Home"})).await?;
    assert!(error && text.contains("already exists"), "{text}");
    client.cancel().await?;
    Ok(())
}

/// The format-3 loop an agent runs: new, vocabulary, edit (definition,
/// token set, theme, app), check, get.
#[tokio::test]
async fn format_3_new_vocabulary_edit_check_and_get() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let client = serve(dir.path()).await?;
    let (text, error) = call(&client, "design_new", json!({"kind": "component", "name": "Badge"})).await?;
    assert!(!error, "{text}");

    for (args, want) in [
        (json!({}), "pressable"),
        (json!({"name": "pressable"}), "on_click"),
        (json!({"kind": "style", "name": "padding_top"}), "length"),
        (json!({"kind": "style"}), "flex_direction"),
        (json!({"kind": "type", "name": "FlexDirection"}), "Column"),
        (json!({"kind": "token"}), "color-primary (color)"),
        (json!({"kind": "component"}), "app::Badge (declarative"),
        (json!({"kind": "component", "name": "app::Badge"}), "children"),
    ] {
        let (text, error) = call(&client, "vocabulary", args.clone()).await?;
        assert!(!error && text.contains(want), "{args}: {want}: {text}");
    }
    let (text, error) = call(&client, "vocabulary", json!({"name": "graphics"})).await?;
    assert!(!error && text.contains("\"placeable\": \"no"), "graphics isn't placeable: {text}");

    let label = json!({"id": "label", "c": "text", "props": {"content": {"prop": "label"}}});
    let (text, error) = call(&client, "design_edit", json!({"path": "design/badge.component.json", "ops": [
        {"op": "set_prop_decl", "decl": {"name": "label", "type": "text", "default": {"text": ""}, "label": true}},
        {"op": "insert", "parent": "root", "index": 0, "node": label},
        {"op": "set", "id": "root", "prop": "style", "value": {"sheet": "root"}}
    ]})).await?;
    assert!(!error && text.contains("Applied 3 op(s).") && text.contains("No errors or warnings."), "{text}");
    let (text, error) = call(&client, "design_get", json!({"path": "design/badge.component.json", "node": "label"})).await?;
    assert!(!error && text.contains("\"prop\": \"label\""), "{text}");

    let (text, error) = call(&client, "design_edit", json!({"path": "design/badge.component.json", "ops": [
        {"op": "set_sheet", "name": "root", "sheet": {"base": {"background": {"token": "color-accent"}}}}
    ]})).await?;
    assert!(!error && text.contains("error") && text.contains("color-accent"), "unknown token: {text}");
    let (text, error) = call(&client, "design_edit", json!({"path": "design/tokens.json", "ops": [
        {"op": "set_token", "group": "color", "token": "accent", "kind": "color"}
    ]})).await?;
    assert!(!error && text.contains("color-accent"), "the theme now lacks a value: {text}");
    let (text, error) = call(&client, "design_edit", json!({"path": "design/themes/default.theme.json", "ops": [
        {"op": "set_token", "mode": "light", "token": "color-accent", "value": {"color": "#FF8800"}},
        {"op": "set_token", "mode": "dark", "token": "color-accent", "value": {"color": "#FFAA44"}}
    ]})).await?;
    assert!(!error && text.contains("No errors or warnings."), "{text}");
    let (text, error) = call(&client, "design_check", json!({"path": "design/badge.component.json"})).await?;
    assert!(!error && text.starts_with("No errors or warnings."), "{text}");

    let (text, error) = call(&client, "design_edit", json!({"path": "design/badge.component.json", "ops": [
        {"op": "remove", "id": "label"}, {"op": "remove", "id": "nope"}
    ]})).await?;
    assert!(error && text.contains("op 1 failed, nothing applied"), "{text}");
    let (text, _) = call(&client, "design_get", json!({"path": "design/badge.component.json"})).await?;
    assert!(text.contains("\"id\": \"label\""), "all or nothing: {text}");
    let (text, error) = call(&client, "design_edit", json!({"path": "design/badge.component.json", "ops": [{"op": "set", "id": "label"}]})).await?;
    assert!(error && text.contains("op 0") && text.contains("Example definition op"), "{text}");

    let (text, error) = call(&client, "design_new", json!({"name": "Home"})).await?;
    assert!(!error, "{text}");
    let (text, error) = call(&client, "design_new", json!({"kind": "app", "name": "Site",
        "routes": [{"id": "home", "path": "/", "label": "Home", "screen": "design/home.screen.json"}]})).await?;
    assert!(!error && text.contains("Check: No errors or warnings.") && text.contains("design/themes/default.theme.json"), "{text}");
    let (text, error) = call(&client, "design_edit", json!({"path": "design/site.app.json", "ops": [
        {"op": "set_route", "route": {"id": "about", "path": "/about", "label": "About", "screen": "design/about.screen.json"}}
    ]})).await?;
    assert!(!error && text.contains("about.screen.json: no such design file"), "{text}");
    let (text, error) = call(&client, "design_new", json!({"kind": "theme", "name": "night"})).await?;
    assert!(!error && text.contains("extends `default`") && text.contains("Check: No errors or warnings."), "{text}");
    client.cancel().await?;
    Ok(())
}

/// D-5: format-2 designs are retired with no migration; the format-3
/// tools refuse one by name and leave it untouched.
#[tokio::test]
async fn regression_format_2_files_are_refused_by_new_edit_check_and_get() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let before = r#"{"format": 2, "kit": "32.2.0", "kind": "screen", "name": "Settings", "tree": {"id": "page", "c": "idea_ui_layout::Page"}}"#;
    std::fs::write(dir.path().join("settings.json"), before)?;
    let client = serve(dir.path()).await?;
    for (tool, args) in [
        ("design_check", json!({"path": "settings.json"})),
        ("design_get", json!({"path": "settings.json"})),
        ("design_edit", json!({"path": "settings.json", "ops": [{"op": "set_field", "field": "doc", "value": "x"}]})),
        ("design_new", json!({"name": "Copy", "from": "settings.json"})),
    ] {
        let (text, error) = call(&client, tool, args).await?;
        assert!(error && text.contains("format-2 design") && text.contains("D-5"), "{tool}: {text}");
    }
    assert_eq!(std::fs::read_to_string(dir.path().join("settings.json"))?, before);
    client.cancel().await?;
    Ok(())
}

/// design_preview draws a format-3 file (live::source3's upload, through
/// the renderer's format-3 path); what it can't take is named.
#[tokio::test]
async fn design_preview_takes_format_3_and_names_what_it_refuses() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let client = serve(dir.path()).await?;
    let (text, error) = call(&client, "design_new", json!({"name": "Home"})).await?;
    assert!(!error, "{text}");
    // The mode comes from `theme`: an unknown one is refused by name, before
    // any browser starts.
    let (text, error) = call(&client, "design_preview", json!({"path": "design/home.screen.json", "theme": "sepia"})).await?;
    assert!(error && text.contains("light, dark or system"), "{text}");
    client.cancel().await?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn regression_broken_cargo_still_completes_the_handshake() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    // A Cargo shim reproduces a toolchain failure even on hosts whose
    // Cargo comes from a standalone installation instead of rustup.
    let dir = std::env::temp_dir().join(format!("design-mcp-broken-cargo-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let cargo = dir.join("cargo");
    std::fs::write(
        &cargo,
        "#!/bin/sh\necho 'test cargo: Rust toolchain unavailable' >&2\nexit 1\n",
    )?;
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755))?;

    let check = async {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
        // Tests never start the live preview (it writes .idealyst/ beside the models).
        cmd.env("DESIGN_MCP_PREVIEW", "off");
        cmd.arg("--project-host")
            .arg("--project")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/v3"))
            .env("PATH", &dir);
        let client = ().serve(TokioChildProcess::new(cmd)?).await.context("design-mcp handshake")?;
        let result = client
            .call_tool(
                CallToolRequestParams::new("design_get").with_arguments(
                    json!({"path": "design/home.screen.json"})
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
            )
            .await?;
        client.cancel().await?;
        Ok::<_, anyhow::Error>(result)
    };
    let result = check.await;
    std::fs::remove_dir_all(dir)?;

    let result = result?;
    assert_eq!(result.is_error, Some(true), "{result:?}");
    let text = &result.content[0]
        .as_text()
        .context("discovery error text")?
        .text;
    for expected in [
        "cargo metadata failed",
        "test cargo: Rust toolchain unavailable",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "MCP",
    ] {
        assert!(text.contains(expected), "expected {expected:?} in {text:?}");
    }
    Ok(())
}

#[tokio::test]
async fn regression_bundled_advice_works_without_a_project() -> Result<()> {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
    // Tests never start the live preview (it writes .idealyst/ beside the models).
    cmd.env("DESIGN_MCP_PREVIEW", "off");
    cmd.arg("--project").arg(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/no-such-project"
    ));
    let client = ().serve(TokioChildProcess::new(cmd)?).await.context("design-mcp handshake")?;
    for (tool, args, expected) in [
        (
            "design_guide",
            json!({"kind":"skill","name":"states"}),
            "ListStates",
        ),
        (
            "vocabulary",
            json!({"kind":"recipe","filter":"settings"}),
            "settings_form",
        ),
        (
            "design_guide",
            json!({"kind":"search","query":"failed-state"}),
            "rule failed-state",
        ),
        ("vocabulary", json!({"kind":"primitive"}), "scroll_view"),
    ] {
        let result = client
            .call_tool(
                CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone()),
            )
            .await?;
        assert_ne!(result.is_error, Some(true), "{result:?}");
        let text = &result.content[0]
            .as_text()
            .context("bundled advice text")?
            .text;
        assert!(text.contains(expected), "expected {expected:?} in {text:?}");
    }
    client.cancel().await?;
    Ok(())
}

/// Website builder UC-11: an image uploaded in the studio (stored under
/// `assets/`) is found by any agent through `design_asset list`, with the
/// path a `src` takes and the nodes already using it.
#[tokio::test]
async fn design_asset_lists_project_images_and_their_uses() -> Result<()> {
    use base64::Engine as _;
    let dir = tempfile::tempdir()?;
    std::fs::create_dir_all(dir.path().join("assets"))?;
    std::fs::create_dir_all(dir.path().join("design"))?;
    let pixel = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==")?;
    std::fs::write(dir.path().join("assets/hero.png"), &pixel)?;
    std::fs::write(dir.path().join("assets/notes.txt"), "not an image")?;
    let screen = json!({"format":3,"kind":"screen","name":"Home","body":[{"id":"root","c":"view","children":[{"id":"photo","c":"image","props":{"src":{"text":"/assets/hero.png"}}}]}]});
    std::fs::write(dir.path().join("design/home.screen.json"), screen.to_string())?;
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
    cmd.env("DESIGN_MCP_PREVIEW", "off");
    cmd.arg("--project").arg(dir.path());
    let client = ().serve(TokioChildProcess::new(cmd)?).await.context("design-mcp handshake")?;
    let call = |args: serde_json::Value| {
        client.call_tool(CallToolRequestParams::new("design_asset").with_arguments(args.as_object().unwrap().clone()))
    };
    let result = call(json!({"op":"list"})).await?;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let text = &result.content[0].as_text().context("text")?.text;
    let (listing, hint) = text.rsplit_once("\n").context("a listing and a hint")?;
    let mut listing: serde_json::Value = serde_json::from_str(listing)?;
    // The file's time, so only its type is pinned.
    let modified = listing["assets"][0].as_object_mut().context("an asset")?.remove("modified");
    assert!(modified.as_ref().is_some_and(serde_json::Value::is_u64), "{modified:?}");
    assert_eq!(
        listing,
        json!({"assets":[{"path":"/assets/hero.png","width":1,"height":1,"bytes":pixel.len(),"format":"png",
            "references":[{"file":"design/home.screen.json","node":"photo"}]}]})
    );
    assert!(hint.contains("src"), "{hint}");
    let result = call(json!({"op":"delete"})).await?;
    assert_eq!(result.is_error, Some(true), "{result:?}");
    client.cancel().await?;
    Ok(())
}

#[tokio::test]
async fn regression_quoted_ops_array_or_entry_explains_shape_without_writing() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("quoted-ops-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let file = dir.join("screen.json");
    let before = "{\"format\": 3, \"kind\": \"screen\", \"name\": \"S\", \"body\": [{\"id\": \"sw1\", \"c\": \"view\"}]}\n";
    std::fs::write(&file, before)?;
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
    // Tests never start the live preview (it writes .idealyst/ beside the models).
    cmd.env("DESIGN_MCP_PREVIEW", "off");
    cmd.arg("--project").arg(&dir);
    let client = ().serve(TokioChildProcess::new(cmd)?).await?;
    for (ops, expected) in [
        (
            json!(r#"[{"op":"remove","id":"sw1"}]"#),
            "ops must be an array",
        ),
        (
            json!([{"op":"set_field","field":"doc","value":"changed"}, r#"{"op":"remove","id":"sw1"}"#]),
            "ops[1]",
        ),
    ] {
        let args = json!({"path":"screen.json","ops":ops});
        let result = client
            .call_tool(
                CallToolRequestParams::new("design_edit")
                    .with_arguments(args.as_object().unwrap().clone()),
            )
            .await?;
        assert_eq!(result.is_error, Some(true));
        let text = &result.content[0].as_text().unwrap().text;
        assert!(
            text.contains(expected) && text.contains(r#""ops":[{"op":"remove","id":"s1"}]"#),
            "{text}"
        );
        assert_eq!(std::fs::read_to_string(&file)?, before);
    }
    client.cancel().await?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// G-12 (docs/specs/3868-design-primitives.md): `design_generate` with
/// `check=true` on every definition of the fixture, events included: the
/// modules and slot stubs it writes into an app compile there, beside the
/// functions and actions the app has. The last screen places a library's own
/// components, one from its definition and one as Rust (T-29.7).
#[tokio::test]
#[ignore = "runs cargo check on a scratch app, with a build directory of its own"]
async fn design_generate_check_passes_on_every_definition() -> Result<()> {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).context("the repo")?;
    let dir = tempfile::tempdir()?;
    let designs = dir.path().join("design");
    std::fs::create_dir_all(designs.join("themes"))?;
    std::fs::create_dir_all(dir.path().join("src"))?;
    let from = repo.join("crates/design/fixture/v3/design");
    let files = [
        "badge.component.json",
        "card.component.json",
        "chip.component.json",
        "panel.component.json",
        "picker.component.json",
        "row.component.json",
        "summary.component.json",
        "tabs.component.json",
        "home.screen.json",
        "overview.screen.json",
        "library.screen.json",
    ];
    let library = json!({"format": 3, "kind": "screen", "name": "Library", "body": [
        {"id": "line", "c": "idea_ui::Divider", "props": {"axis": {"choice": "vertical"}}},
        {"id": "gap", "c": "idea_ui::Spacer"},
        {"id": "go", "c": "idea_ui::Button", "native": true, "props": {"label": {"text": "Go"}}},
    ]});
    std::fs::write(designs.join("library.screen.json"), library.to_string())?;
    for f in files.iter().filter(|f| **f != "library.screen.json").chain(&["tokens.json", "themes/brand.theme.json"]) {
        std::fs::copy(from.join(f), designs.join(f))?;
    }
    let dep = |name: &str, path: &str| format!("{name} = {{ path = {:?} }}\n", repo.join(path));
    std::fs::write(
        dir.path().join("Cargo.toml"),
        format!(
            "[package]\nname = \"scratch-app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n[dependencies]\n{}{}{}{}",
            dep("runtime-core", "crates/runtime/core"),
            dep("runtime-vocabulary", "crates/runtime/vocabulary"),
            dep("idea-ui", "crates/ui/idea-ui"),
            dep("icons-lucide", "crates/ui/icons-lucide"),
        ),
    )?;
    std::fs::copy(repo.join("Cargo.lock"), dir.path().join("Cargo.lock"))?;
    // The framework's own manifests name its registry.
    std::fs::create_dir_all(dir.path().join(".cargo"))?;
    std::fs::write(
        dir.path().join(".cargo/config.toml"),
        "[registries.idealyst]\nindex = \"sparse+https://crates.idealyst.io/index/\"\n",
    )?;
    std::fs::write(dir.path().join("src/lib.rs"), "pub mod action;\npub mod actions;\npub mod design;\n")?;
    for f in ["action.rs", "actions.rs"] {
        std::fs::copy(repo.join("crates/design/fixture/src").join(f), dir.path().join("src").join(f))?;
    }

    let client = serve(dir.path()).await?;
    for f in files {
        let path = format!("design/{f}");
        let (text, error) = call(&client, "design_generate", json!({"path": path, "write": true, "check": true})).await?;
        assert!(!error && text.contains("cargo check: ok."), "{path}: {text}");
    }
    client.cancel().await?;
    Ok(())
}
