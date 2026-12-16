//! `design-mcp`: the design-model MCP server on stdio
//! (`docs/proposals/design-mcp.md`).
//!
//! ```text
//! design-mcp [--project <dir>] [--project-host]
//! ```
//!
//! Stock mode uses the directory directly. Only export and explicit
//! project mode discover a crate and build the native host.

mod browser;
mod service;

use std::path::PathBuf;

use anyhow::Result;
use rmcp::ServiceExt;

#[tokio::main]
async fn main() -> Result<()> {
    // stdout is the MCP channel: logs go to stderr.
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .try_init();
    let mut args = std::env::args().skip(1);
    let mut project_host = false;
    let mut dir = PathBuf::from(".");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--project-host" => project_host = true,
            "--project" => {
                dir = args
                    .next()
                    .map(Into::into)
                    .ok_or_else(|| anyhow::anyhow!("--project needs a directory"))?
            }
            "--help" | "-h" => {
                println!(
                    "design-mcp [--project <dir>] [--project-host]: the design-model MCP server on stdio"
                );
                return Ok(());
            }
            other => anyhow::bail!("unknown argument `{other}`"),
        }
    }
    let service = service::DesignService::new(dir, project_host)
        .serve(rmcp::transport::stdio())
        .await
        .inspect_err(|e| tracing::error!("serving error: {e:?}"))?;
    service.waiting().await?;
    Ok(())
}
