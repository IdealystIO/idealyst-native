//! Exercise the installed command's protocol against an actual app crate.
//! These tools read local content and do not launch a nested host build.
use anyhow::{Context, Result};
use rmcp::{model::CallToolRequestParams, transport::TokioChildProcess, ServiceExt};
use serde_json::json;

#[tokio::test]
async fn design_stdio_serves_the_fixture_and_advice() -> Result<()> {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
    // Tests never start the live preview (it writes .idealyst/ beside the models).
    cmd.env("DESIGN_MCP_PREVIEW", "off");
    cmd.arg("--project")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture"));
    let client = ().serve(TokioChildProcess::new(cmd)?).await.context("design-mcp handshake")?;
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
        (
            "design_get",
            json!({"path":"design/members.screen.json"}),
            "fetch_members",
        ),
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
            json!({"kind":"rule","name":"failed-state"}),
            "retry",
        ),
    ] {
        let result = client
            .call_tool(
                CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone()),
            )
            .await?;
        let text = result
            .content
            .iter()
            .filter_map(|c| c.as_text().map(|t| t.text.as_str()))
            .collect::<String>();
        assert!(
            text.to_lowercase().contains(want.to_lowercase().as_str()),
            "{tool} {text}"
        );
    }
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
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture"))
            .env("PATH", &dir);
        let client = ().serve(TokioChildProcess::new(cmd)?).await.context("design-mcp handshake")?;
        let result = client
            .call_tool(
                CallToolRequestParams::new("design_get").with_arguments(
                    json!({"path": "design/members.screen.json"})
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
    let screen = json!({"kind":"screen","tree":{"id":"root","children":[{"id":"photo","c":"idea_ui::Image","props":{"src":{"text":"/assets/hero.png"}}}]}});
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
    let listing: serde_json::Value = serde_json::from_str(listing)?;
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
    let before = include_str!("../../fixture/design/settings.screen.json");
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
            json!([{"op":"set_file","field":"doc","value":"changed"}, r#"{"op":"remove","id":"sw1"}"#]),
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

#[tokio::test]
#[ignore = "requires packaged sibling assets and headless Chromium"]
async fn stock_edit_and_render_without_cargo() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("Cargo.toml"), "broken [")?;
    let source = include_str!("../../fixture/design/settings.screen.json");
    let file = dir.path().join("settings.json");
    std::fs::write(&file, source)?;
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
    // Tests never start the live preview (it writes .idealyst/ beside the models).
    cmd.env("DESIGN_MCP_PREVIEW", "off");
    cmd.arg("--project").arg(dir.path()).env("PATH", dir.path());
    let client = ().serve(TokioChildProcess::new(cmd)?).await?;
    let call = |name: &'static str, args: serde_json::Value| {
        client.call_tool(
            CallToolRequestParams::new(name).with_arguments(args.as_object().unwrap().clone()),
        )
    };
    let r = call("design_preview", json!({"path":"settings.json"})).await?;
    assert!(r.content[0].as_text().unwrap().text.contains("try_legacy"));
    assert_eq!(std::fs::read_to_string(&file)?, source);
    for run in 0..2 {
        let r=call("design_edit",json!({"path":"settings.json","ops":[{"op":"set_file","field":"doc","value":format!("revision {run}")}]})).await?;
        assert_ne!(r.is_error, Some(true), "{r:?}");
        assert!(std::fs::read_to_string(&file)?.contains(&format!("revision {run}")));
        let start = std::time::Instant::now();
        let r=call("design_preview",json!({"path":"settings.json","try_legacy":true,"state":{"confirm_delete":{"bool":true}}})).await?;
        eprintln!("stock preview {run}: {:?}", start.elapsed());
        let text = &r.content[0].as_text().unwrap().text;
        assert_ne!(r.is_error, Some(true), "{text}");
        assert_eq!(r.content.len(), 3, "{text}");
        for label in [
            "390px",
            "1280px",
            "UsageChart",
            "name_note",
            "Delete this workspace?",
        ] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }
    let probe = call(
        "design_preview",
        json!({
            "path":"settings.json","try_legacy":true,"theme":"probe","widths":[390],"image":false
        }),
    )
    .await?;
    assert_eq!(probe.content.len(), 1);
    let text = &probe.content[0].as_text().unwrap().text;
    assert!(
        text.contains("Probe compared ") && !text.contains("Probe compared 0 "),
        "{text}"
    );
    let before = std::fs::read_to_string(&file)?;
    let pin = json!({"op":"set_file","field":"kit","value":design_model::stock::KIT});
    let rejected = call("design_edit", json!({"path":"settings.json","ops":[pin]})).await?;
    assert_eq!(
        rejected.is_error,
        Some(true),
        "the chart still needs a project declaration"
    );
    assert_eq!(std::fs::read_to_string(&file)?, before);
    let upgraded = call(
        "design_edit",
        json!({"path":"settings.json","ops":[pin,
            {"op":"set_file","field":"project_components","value":["design_fixture::UsageChart"]}
        ]}),
    )
    .await?;
    assert_ne!(upgraded.is_error, Some(true), "{upgraded:?}");
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    assert_eq!(saved["format"], 2);
    assert_eq!(saved["kit"], design_model::stock::KIT);
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 2);
    client.cancel().await?;
    Ok(())
}
