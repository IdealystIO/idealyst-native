//! The host's stdio protocol: one JSON request per line in, one JSON
//! response per line out, in order.
//!
//! ```text
//! → {"id": 1, "op": "vocabulary"}
//! ← {"id": 1, "ok": {"format": 1, "components": [...], ...}}
//! → {"id": 2, "op": "render", "source": "{\"format\": 3, ...}", "route": "home", "mode": "dark", "props": {}, "request": {"width": 390}}
//! ← {"id": 2, "ok": {"html": "...", "outline": [...], "showing": {"theme": "brand", "mode": "dark"}, ...}}
//! ```
//!
//! `source` is design-mcp's format-3 upload as text, and `route`, `mode`,
//! `theme` and `props` are the stock renderer's frame controls
//! ([`crate::v3`]).
//!
//! Every response carries the request's `id`. Nothing else is written to
//! stdout; the host's own diagnostics go to stderr.

use std::io::{BufRead, Write};

use design_model::Vocabulary;
use serde::Deserialize;
use serde_json::{json, Value as Json};

use crate::render::RenderRequest;
use crate::HostConfig;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Vocabulary,
    Render {
        /// A format-3 upload, as text, and its frame controls.
        source: String,
        #[serde(default)]
        route: Option<String>,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        theme: Option<String>,
        #[serde(default)]
        props: std::collections::BTreeMap<String, Json>,
        request: RenderRequest,
    },
}

/// Serve requests from stdin until it closes.
pub fn serve(config: HostConfig) {
    // `app::` in a design names the project's own components.
    crate::rename_crates(&[("app", config.project)]);
    let mut vocab = crate::vocabulary::build(config.project);
    crate::exports::fill(&mut vocab, std::path::Path::new(config.root));
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let response = handle(&config, &vocab, &line);
        let _ = writeln!(stdout, "{response}");
        let _ = stdout.flush();
    }
}

/// One request line's response.
pub fn handle(config: &HostConfig, vocab: &Vocabulary, line: &str) -> Json {
    let raw: Json = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return json!({"id": null, "error": format!("not JSON: {e}")}),
    };
    let id = raw.get("id").cloned().unwrap_or(Json::Null);
    let result = serde_json::from_value::<Request>(raw).map_err(|e| format!("bad request: {e}")).and_then(|req| run(config, vocab, req));
    match result {
        Ok(ok) => json!({"id": id, "ok": ok}),
        Err(error) => json!({"id": id, "error": error}),
    }
}

fn run(config: &HostConfig, vocab: &Vocabulary, req: Request) -> Result<Json, String> {
    Ok(match req {
        Request::Vocabulary => serde_json::to_value(vocab).expect("serializes"),
        Request::Render { source, route, mode, theme, props, request } => {
            let v3 = crate::v3::Request { source, route, mode, theme, props };
            if !crate::v3::is_format3(&v3.source) {
                return Err("`source` isn't a format-3 upload (\"format\": 3)".into());
            }
            match crate::v3::render(&v3, &request, config.install_theme) {
                Ok(r) => serde_json::to_value(r).expect("serializes"),
                Err(e) => return Err(serde_json::to_string(&e).expect("serializes")),
            }
        }
    })
}
