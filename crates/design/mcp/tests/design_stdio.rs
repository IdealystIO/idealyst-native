//! Exercise the installed command's protocol against an actual app crate.
//! These tools read local content and do not launch a nested host build.
use anyhow::{Context, Result};
use rmcp::{model::CallToolRequestParams, transport::TokioChildProcess, ServiceExt};
use serde_json::json;

#[tokio::test]
async fn design_stdio_serves_the_fixture_and_advice() -> Result<()> {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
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
    std::fs::write(&cargo, "#!/bin/sh\necho 'test cargo: Rust toolchain unavailable' >&2\nexit 1\n")?;
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755))?;

    let check = async {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
        cmd.arg("--project")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture"))
            .env("PATH", &dir);
        let client = ().serve(TokioChildProcess::new(cmd)?).await.context("design-mcp handshake")?;
        let result = client
            .call_tool(CallToolRequestParams::new("design_get").with_arguments(
                json!({"path": "design/members.screen.json"}).as_object().unwrap().clone(),
            ))
            .await?;
        client.cancel().await?;
        Ok::<_, anyhow::Error>(result)
    };
    let result = check.await;
    std::fs::remove_dir_all(dir)?;

    let result = result?;
    assert_eq!(result.is_error, Some(true), "{result:?}");
    let text = &result.content[0].as_text().context("discovery error text")?.text;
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
    cmd.arg("--project")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/no-such-project"));
    let client = ().serve(TokioChildProcess::new(cmd)?).await.context("design-mcp handshake")?;
    for (tool, args, expected) in [
        ("design_guide", json!({"kind":"skill","name":"states"}), "ListStates"),
        ("vocabulary", json!({"kind":"recipe","filter":"settings"}), "settings_form"),
        ("design_guide", json!({"kind":"search","query":"failed-state"}), "rule failed-state"),
        ("vocabulary", json!({"kind":"primitive"}), "scroll_view"),
    ] {
        let result = client
            .call_tool(CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone()))
            .await?;
        assert_ne!(result.is_error, Some(true), "{result:?}");
        let text = &result.content[0].as_text().context("bundled advice text")?.text;
        assert!(text.contains(expected), "expected {expected:?} in {text:?}");
    }
    client.cancel().await?;
    Ok(())
}
