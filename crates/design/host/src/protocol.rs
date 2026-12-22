//! The host's stdio protocol: one JSON request per line in, one JSON
//! response per line out, in order.
//!
//! ```text
//! → {"id": 1, "op": "vocabulary"}
//! ← {"id": 1, "ok": {"format": 1, "components": [...], ...}}
//! → {"id": 2, "op": "render", "model": {...}, "request": {"width": 390}}
//! ← {"id": 2, "ok": {"html": "...", "outline": [...], ...}}
//! → {"id": 3, "op": "probe", "model": {...}, "width": 1280}
//! → {"id": 4, "op": "spell", "items": [{"component": "idea_ui::Button", "prop": "tone", "value": {...}}]}
//! ← {"id": 4, "error": "…"}
//! → {"id": 5, "op": "export_site", "app": {...}, "models": {"design/index.screen.json": {...}}, "out": "/abs/dist/site"}
//! ← {"id": 5, "ok": {"pages": [{"path": "/", "file": "index.html", "bytes": 5120, "ms": 40}], "total_bytes": 5120, "ms": 41, "notes": []}}
//! ```
//!
//! Every response carries the request's `id`. Nothing else is written to
//! stdout; the host's own diagnostics go to stderr.

use std::io::{BufRead, Write};

use design_model::{Model, Vocabulary};
use serde::Deserialize;
use serde_json::{json, Value as Json};

use crate::render::RenderRequest;
use crate::spell::SpellItem;
use crate::HostConfig;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Vocabulary,
    Render {
        model: Json,
        request: RenderRequest,
        frame: Option<(design_model::app::App, String)>,
    },
    Probe {
        model: Json,
        width: f32,
    },
    Spell {
        items: Vec<SpellItem>,
    },
    /// `models` maps each route's screen path to its model JSON; `out` is
    /// an absolute folder.
    ExportSite {
        app: design_model::app::App,
        models: std::collections::BTreeMap<String, Json>,
        out: std::path::PathBuf,
    },
}

/// Serve requests from stdin until it closes.
pub fn serve(config: HostConfig) {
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

fn model(json: Json) -> Result<Model, String> {
    Model::load(&json.to_string())
}

fn run(config: &HostConfig, vocab: &Vocabulary, req: Request) -> Result<Json, String> {
    Ok(match req {
        Request::Vocabulary => serde_json::to_value(vocab).expect("serializes"),
        Request::Render { model: m, request, frame } => {
            let m = model(m)?;
            match crate::render::render_route(&m, vocab, config.install_theme, &request, frame) {
                Ok(r) => serde_json::to_value(r).expect("serializes"),
                Err(e) => return Err(serde_json::to_string(&e).expect("serializes")),
            }
        }
        Request::Probe { model: m, width } => {
            let m = model(m)?;
            serde_json::to_value(crate::probe::compare(&m, vocab, config.install_theme, width)?).expect("serializes")
        }
        Request::Spell { items } => serde_json::to_value(crate::spell::spell(vocab, &items)?).expect("serializes"),
        Request::ExportSite { app, models, out } => {
            let screens = crate::site::StillScreens::new(&app, &models, vocab.clone(), config.install_theme)?;
            match crate::site::export_site(&app, std::sync::Arc::new(screens), config.install_theme, &out) {
                Ok(report) => serde_json::to_value(report).expect("serializes"),
                Err(e) => return Err(serde_json::to_string(&e).expect("serializes")),
            }
        }
    })
}
