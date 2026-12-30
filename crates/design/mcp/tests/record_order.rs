//! `design_edit` over stdio keeps a record's fields in declared order.

use anyhow::{Context, Result};
use rmcp::{model::CallToolRequestParams, transport::TokioChildProcess, ServiceExt};
use serde_json::json;

/// Review finding 18: a record's fields were sorted by name, so any edit
/// rewrote the file with them sorted.
#[tokio::test]
async fn regression_review_18_design_edit_keeps_record_field_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir_all(dir.path().join("design"))?;
    let path = dir.path().join("design/row.component.json");
    std::fs::write(
        &path,
        r#"{"format": 3, "kind": "component", "name": "Row",
            "props": [{"name": "people", "type": {"list": {"record": {"name": "text", "age": "number"}}}, "default": {"list": []}}],
            "body": []}"#,
    )?;
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
    cmd.env("DESIGN_MCP_PREVIEW", "off").arg("--project").arg(dir.path());
    let client = ().serve(TokioChildProcess::new(cmd)?).await.context("design-mcp handshake")?;
    let args = json!({"path": "design/row.component.json", "ops": [{"op": "set_field", "field": "doc", "value": "People."}]});
    let result = client.call_tool(CallToolRequestParams::new("design_edit").with_arguments(args.as_object().unwrap().clone())).await?;
    let saved = std::fs::read_to_string(&path)?;
    assert!(saved.contains("People."), "{result:?}\n{saved}");
    let fields = &saved[saved.find("\"record\"").expect("the record")..];
    let at = |key: &str| fields.find(&format!("\"{key}\":")).unwrap_or_else(|| panic!("no {key} in {saved}"));
    assert!(at("name") < at("age"), "{saved}");
    client.cancel().await?;
    Ok(())
}

/// #4203: an op's arguments reach the server as a `serde_json::Value`, which
/// sorted each object's keys, so a record type, a sheet and its axes written
/// by an op came out alphabetical.
#[tokio::test]
async fn regression_4203_design_edit_ops_keep_the_order_sent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir_all(dir.path().join("design"))?;
    let path = dir.path().join("design/row.component.json");
    std::fs::write(&path, r#"{"format": 3, "kind": "component", "name": "Row", "body": []}"#)?;
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_design-mcp"));
    cmd.env("DESIGN_MCP_PREVIEW", "off").arg("--project").arg(dir.path());
    let client = ().serve(TokioChildProcess::new(cmd)?).await.context("design-mcp handshake")?;
    // Parsed from text: this must be the order on the wire.
    let args: serde_json::Value = serde_json::from_str(
        r#"{"path": "design/row.component.json", "ops": [
            {"op": "set_prop_decl", "decl": {"name": "people", "type": {"list": {"record": {"name": "text", "age": "number"}}}, "default": {"list": []}}},
            {"op": "set_sheet", "name": "root", "sheet": {"axes": {
                "tone": {"default": "warm", "arms": {"warm": {}, "cool": {}}},
                "size": {"default": "sm", "arms": {"sm": {}, "lg": {}}}}}}
        ]}"#,
    )?;
    let result = client.call_tool(CallToolRequestParams::new("design_edit").with_arguments(args.as_object().unwrap().clone())).await?;
    let saved = std::fs::read_to_string(&path)?;
    for keys in [["name\": \"text", "age\": \"number"], ["tone\": {", "size\": {"], ["warm\": {", "cool\": {"], ["sm\": {", "lg\": {"]] {
        let at = |key: &str| saved.find(&format!("\"{key}")).unwrap_or_else(|| panic!("no {key}: {result:?}\n{saved}"));
        assert!(at(keys[0]) < at(keys[1]), "{keys:?}: {saved}");
    }
    client.cancel().await?;
    Ok(())
}
