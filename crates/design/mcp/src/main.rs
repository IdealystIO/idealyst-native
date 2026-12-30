//! `design-mcp`: the design-model MCP server on stdio
//! (`docs/proposals/design-mcp.md`).
//!
//! ```text
//! design-mcp [--project <dir>] [--project-host] [--no-preview] [--no-open]
//! design-mcp serve [--port <n>] [--project <dir>]
//! ```
//!
//! Stock mode uses the directory directly. Only export and explicit
//! project mode discover a crate and build the native host. The server
//! starts the project's live preview (`live.rs`) with the first result that
//! writes or shows a model, unless `--no-preview` or
//! `DESIGN_MCP_PREVIEW=off` (for CI) turns that off. A session that starts
//! the server also opens the page in the default browser, once; `--no-open`
//! or `DESIGN_MCP_OPEN=off` keeps the preview and opens nothing, and with no
//! preview there is nothing to open. `serve` runs the same preview in the
//! foreground instead of the MCP server, or names the one already running
//! for the project. It opens nothing.

mod browser;
mod live;
mod service;
mod signatures;

use std::path::PathBuf;

use anyhow::Result;
use rmcp::ServiceExt;

/// The command line and the environment switches.
#[derive(Debug)]
struct Options {
    project_host: bool,
    serve: bool,
    port: Option<u16>,
    /// Start the live preview with the first model result.
    preview: bool,
    /// Open the page when this session starts that preview.
    open: bool,
    dir: PathBuf,
}

impl Options {
    /// `None` for `--help`.
    fn parse(mut args: impl Iterator<Item = String>, env: impl Fn(&str) -> Option<String>) -> Result<Option<Options>> {
        let on = |name: &str| !matches!(env(name).as_deref(), Some("off" | "0" | "false"));
        let mut options = Options {
            project_host: false,
            serve: false,
            port: None,
            preview: on("DESIGN_MCP_PREVIEW"),
            open: on("DESIGN_MCP_OPEN"),
            dir: PathBuf::from("."),
        };
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--project-host" => options.project_host = true,
                "serve" | "--serve" => options.serve = true,
                "--no-preview" => options.preview = false,
                "--no-open" => options.open = false,
                "--port" => {
                    options.port = Some(
                        args.next()
                            .and_then(|p| p.parse::<u16>().ok())
                            .ok_or_else(|| anyhow::anyhow!("--port needs a port number"))?,
                    )
                }
                "--project" => {
                    options.dir = args
                        .next()
                        .map(Into::into)
                        .ok_or_else(|| anyhow::anyhow!("--project needs a directory"))?
                }
                "--help" | "-h" => return Ok(None),
                other => anyhow::bail!("unknown argument `{other}`"),
            }
        }
        options.open &= options.preview;
        Ok(Some(options))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    // stdout is the MCP channel: logs go to stderr.
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .try_init();
    let Some(Options { project_host, serve, port, preview, open, dir }) =
        Options::parse(std::env::args().skip(1), |name| std::env::var(name).ok())?
    else {
        println!(
            "design-mcp [--project <dir>] [--project-host] [--no-preview] [--no-open]: the design-model MCP \
             server on stdio. Results that write or show a model end with the project's live preview URL; \
             --no-preview (or DESIGN_MCP_PREVIEW=off) leaves the preview off. The session that starts the \
             preview opens it in the default browser once; --no-open (or DESIGN_MCP_OPEN=off) stops that.\n\
             design-mcp serve [--port <n>] [--project <dir>]: the project's live preview on 127.0.0.1 \
             (default port {}), redrawn as its design files change; open the printed URL in a browser",
            live::DEFAULT_PORT
        );
        return Ok(());
    };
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
    let mut service = service::DesignService::new(dir, project_host).with_auto_preview(preview);
    if open {
        service = service.with_opener(std::sync::Arc::new(browser::open_page));
    }
    let service = service
        .serve(rmcp::transport::stdio())
        .await
        .inspect_err(|e| tracing::error!("serving error: {e:?}"))?;
    service.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str], env: &[(&str, &str)]) -> Options {
        let env = |name: &str| env.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string());
        Options::parse(args.iter().map(|a| a.to_string()), env).unwrap().unwrap()
    }

    #[test]
    fn no_open_and_its_env_var_turn_opening_off() {
        assert!(parse(&[], &[]).open);
        assert!(parse(&[], &[("DESIGN_MCP_OPEN", "1")]).open);
        let flag = parse(&["--no-open"], &[]);
        assert!(!flag.open && flag.preview, "the preview stays on");
        for value in ["off", "0", "false"] {
            let env = parse(&[], &[("DESIGN_MCP_OPEN", value)]);
            assert!(!env.open && env.preview, "{value}");
        }
        assert!(!parse(&["--no-preview"], &[]).open);
        assert!(!parse(&[], &[("DESIGN_MCP_PREVIEW", "off")]).open);
    }
}
