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
