//! `design-mcp`: the design-model MCP server on stdio
//! (`docs/proposals/design-mcp.md`).
//!
//! ```text
//! design-mcp [--project <dir>]
//! ```
//!
//! The project is the crate at or above `--project` (default: the working
//! directory). Its preview host is built on first use, under the project's
//! target directory.

mod service;

use design_mcp::{host, project};

use anyhow::Result;
use rmcp::ServiceExt;

#[tokio::main]
async fn main() -> Result<()> {
    // stdout is the MCP channel: logs go to stderr.
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()))
        .try_init();
    let mut args = std::env::args().skip(1);
    let mut dir = std::env::current_dir()?;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--project" => dir = args.next().map(Into::into).ok_or_else(|| anyhow::anyhow!("--project needs a directory"))?,
            "--help" | "-h" => {
                println!("design-mcp [--project <dir>]: the design-model MCP server on stdio");
                return Ok(());
            }
            other => anyhow::bail!("unknown argument `{other}`"),
        }
    }
    let project = project::Project::discover(&dir)?;
    let service = service::DesignService::new(host::Host::new(project))
        .serve(rmcp::transport::stdio())
        .await
        .inspect_err(|e| tracing::error!("serving error: {e:?}"))?;
    service.waiting().await?;
    Ok(())
}
