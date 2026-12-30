//! `design-mcp`: the design-model MCP server on stdio
//! (`docs/proposals/design-mcp.md`).
//!
//! ```text
//! design-mcp [--project <dir>] [--project-host] [--no-preview]
//! design-mcp serve [--port <n>] [--project <dir>]
//! ```
//!
//! Stock mode uses the directory directly. Only export and explicit
//! project mode discover a crate and build the native host. The server
//! starts the project's live preview (`live.rs`) with the first result that
//! writes or shows a model, unless `--no-preview` or
//! `DESIGN_MCP_PREVIEW=off` (for CI) turns that off. `serve` runs the same
//! preview in the foreground instead of the MCP server, or names the one
//! already running for the project.

mod browser;
mod live;
mod service;
mod signatures;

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
    let mut serve = false;
    let mut port = None;
    let mut auto_preview = std::env::var("DESIGN_MCP_PREVIEW").map_or(true, |v| !matches!(v.as_str(), "off" | "0" | "false"));
    let mut dir = PathBuf::from(".");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--project-host" => project_host = true,
            "serve" | "--serve" => serve = true,
            "--no-preview" => auto_preview = false,
            "--port" => {
                port = Some(
                    args.next()
                        .and_then(|p| p.parse::<u16>().ok())
                        .ok_or_else(|| anyhow::anyhow!("--port needs a port number"))?,
                )
            }
            "--project" => {
                dir = args
                    .next()
                    .map(Into::into)
                    .ok_or_else(|| anyhow::anyhow!("--project needs a directory"))?
            }
            "--help" | "-h" => {
                println!(
                    "design-mcp [--project <dir>] [--project-host] [--no-preview]: the design-model MCP server on stdio. \
                     Results that write or show a model end with the project's live preview URL; --no-preview \
                     (or DESIGN_MCP_PREVIEW=off) leaves the preview off.\n\
                     design-mcp serve [--port <n>] [--project <dir>]: the project's live preview on 127.0.0.1 \
                     (default port {}), redrawn as its design files change; open the printed URL in a browser",
                    live::DEFAULT_PORT
                );
                return Ok(());
            }
            other => anyhow::bail!("unknown argument `{other}`"),
        }
    }
    anyhow::ensure!(port.is_none() || serve, "--port goes with serve");
    if serve {
        let service = service::DesignService::new(dir, false);
        // An explicit port is a promise to the person typing it: a taken
        // one fails rather than moving to another.
        let (url, live) = live::ensure(&service, live::Live::assets()?, port)?;
        let Some(_live) = live else {
            println!("Already serving this project: {url}");
            return Ok(());
        };
        println!("Live preview: {url}");
        println!("Open it in a browser and pick a design, or add #<file>. Ctrl-C stops it.");
        loop {
            std::thread::park();
        }
    }
    let service = service::DesignService::new(dir, project_host).with_auto_preview(auto_preview)
        .serve(rmcp::transport::stdio())
        .await
        .inspect_err(|e| tracing::error!("serving error: {e:?}"))?;
    service.waiting().await?;
    Ok(())
}
