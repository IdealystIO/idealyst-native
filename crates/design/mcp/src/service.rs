//! The tools (`docs/proposals/design-mcp.md` §3).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use design_model::{app::App, stock};
use crate::browser::{self,Browser};
use design_model::lower::from_control_value;
use design_model::spell::{SpellItem, Spelled};
use design_model::vocab::{binding_of, Binding, Tier};
use design_model::{apply, check, outside_kit, scaffold, snake_case, Diagnostic, Layout, Model, ModelKind, Op, Severity, Vocabulary};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::*;
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData as McpError, ServerHandler};
use serde::Deserialize;
use serde_json::{json, Value as Json};

use design_mcp::{host::Host, project};

#[derive(Clone)]
pub struct DesignService {
    tool_router: ToolRouter<DesignService>,
    dir: PathBuf,
    project_host: bool,
    browser: Arc<Mutex<Option<Browser>>>,
    host: Arc<OnceLock<anyhow::Result<Mutex<Host>>>>,
    vocab: Arc<Mutex<Option<Vocabulary>>>,
    /// This project's live preview (`live.rs`): started or found by the
    /// first result that writes or shows a model.
    preview: Arc<Mutex<Preview>>,
    /// Start the preview automatically (off: `--no-preview`,
    /// `DESIGN_MCP_PREVIEW=off`).
    auto_preview: bool,
    /// Each model file's content as this session last read or wrote it, to
    /// tell an agent that someone else changed it since.
    seen: Arc<Mutex<std::collections::HashMap<PathBuf, u64>>>,
}

/// Where this session's preview stands.
#[derive(Default)]
struct Preview {
    /// The server, when this session runs it.
    owned: Option<crate::live::Live>,
    /// The studio's address, this session's server or another's.
    base: Option<String>,
    /// Why it couldn't start, said once.
    failed: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct GuideRequest {
    /// skill, recipe, rule or search.
    pub kind: String,
    /// Exact slug. Omit to list.
    pub name: Option<String>,
    /// Required for search.
    pub query: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct VocabularyRequest {
    /// `component` (default), `server_fn`, `layout`, `primitive`, `sheet`, `token` or `icon`.
    pub kind: Option<String>,
    /// One entry in full (`idea_ui::Button`, `spacing.md`).
    pub name: Option<String>,
    /// Only entries whose name contains this.
    pub filter: Option<String>,
    /// Tiers to list: `kit` (default), `project`.
    pub palette: Option<Vec<String>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct NewRequest {
    /// Recipe slug or existing model .json path. App copies retain screen references.
    pub from: Option<String>,
    /// `screen` (default), `component` or `app`.
    pub kind: Option<String>,
    /// PascalCase name (`SettingsScreen`).
    pub name: String,
    /// `content` (a scrolling page of sections and forms; default), `table`
    /// (one scrolling table), `blank`, `split_nav`, `split_detail`, `inspector` or `flow`.
    pub layout: Option<String>,
    /// For an app, swap (default) or stack.
    pub navigator: Option<String>,
    /// App destinations in order, root first. Each has id, path, label and project-relative screen file.
    pub routes: Option<Vec<Json>>,
    /// Where to write it; default `design/<snake name>.json`.
    pub path: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct GetRequest {
    /// The model file, relative to the project.
    pub path: String,
    /// One node's subtree.
    pub node: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct EditRequest {
    pub path: String,
    /// Applied in order, all or none. Each is `{"op": …}`: insert {parent,
    /// region?, index?, else?, node}, remove {id}, move {id, parent, region?,
    /// index?}, wrap {ids, node}, set {id, prop, value}, unset {id, prop},
    /// restyle {id, slot, property, value?}, add_state {state: {id, type,
    /// init}}, remove_state {id}, add_derived {derived: {id, type, slot}},
    /// remove_derived {id}, add_handler {handler: {id, do | slot}},
    /// remove_handler {id}, rename {id, to}, set_file {field, value}. An
    /// op that doesn't parse is answered with a whole example of it.
    #[schemars(with = "Vec<serde_json::Value>")]
    pub ops: Json,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct PathRequest {
    pub path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct PreviewRequest {
    pub path: String,
    /// App route id or path (default first).
    pub route: Option<String>,
    /// Widths to render (default phone 390 and desktop 1280).
    pub widths: Option<Vec<f32>>,
    /// `light` (the app's theme, default) or `probe` (every token moved:
    /// lists escape nodes whose colours or sizes didn't change).
    pub theme: Option<String>,
    /// State or derived values to force, as model values
    /// (`{"confirm_delete": {"bool": true}}`).
    #[schemars(with = "Option<serde_json::Value>")]
    pub state: Option<Json>,
    /// Attach a PNG per width (default true).
    pub image: Option<bool>,
    /// Confirm a one-time preview of untargeted format 1 designs.
    pub try_legacy: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct AssetRequest {
    /// `list`: the project's images under `assets/`.
    pub op: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct GenerateRequest {
    pub path: String,
    /// Write the module (and the slot stub, if there is none) into the
    /// crate. Default false: return the code only.
    pub write: Option<bool>,
    /// Run `cargo check` on the crate after writing.
    pub check: Option<bool>,
}

fn content_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// What `design_edit` says when the file changed under this session.
const CHANGED_ON_DISK: &str = "Note: the file changed on disk since this session last read or wrote it (another agent or an editor); the ops were applied to the newer file. Re-read it with design_get before more edits.\n";

fn ok(text: impl Into<String>) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::success(vec![Content::text(text.into())]))
}

fn fail(text: impl Into<String>) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::error(vec![Content::text(text.into())]))
}

macro_rules! tri {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail(format!("{e:#}")),
        }
    };
}

impl DesignService {
    pub fn new(dir: PathBuf, project_host: bool) -> Self {
        let mut tool_router = Self::tool_router();
        for route in tool_router.map.values_mut() {
            mcp_server::schema_minify::minify(Arc::make_mut(&mut route.attr.input_schema));
        }
        DesignService {
            tool_router,
            dir,
            project_host,
            browser: Arc::default(),
            host: Arc::new(OnceLock::new()),
            vocab: Arc::new(Mutex::new(None)),
            preview: Arc::default(),
            auto_preview: false,
            seen: Arc::default(),
        }
    }

    /// Start (or find) the project's live preview with the first result
    /// that writes or shows a model.
    pub fn with_auto_preview(mut self, on: bool) -> Self {
        self.auto_preview = on;
        self
    }

    /// The line a result that writes or shows `path` ends with: where the
    /// live preview shows it. The project's server is started, or found
    /// running for this project, on the first call; a session whose server
    /// went away (its owner exited) starts its own on the same port.
    fn preview_line(&self, path: &str) -> String {
        if !self.auto_preview {
            return String::new();
        }
        let mut preview = self.preview.lock().unwrap();
        let stock = self.stock();
        let alive = preview.owned.is_some()
            || preview.base.as_deref().is_some_and(|base| stock.stock_root().is_ok_and(|root| crate::live::serves(base, &root)));
        if !alive {
            let started = crate::live::Live::assets().and_then(|assets| crate::live::ensure(&stock, assets, None));
            match started {
                Ok((base, owned)) => {
                    preview.base = Some(base);
                    preview.owned = owned;
                }
                Err(error) => {
                    if preview.failed.is_some() {
                        return String::new();
                    }
                    let note = format!("\nPreview unavailable: {error:#}");
                    preview.failed = Some(note.clone());
                    return note;
                }
            }
        }
        format!("\nPreview: {}", crate::live::page_url(preview.base.as_deref().unwrap_or_default(), Some(path)))
    }

    /// Note `file`'s content as this session's last view of it.
    fn saw(&self, file: &Path, text: &str) {
        self.seen.lock().unwrap().insert(file.to_owned(), content_hash(text));
    }

    /// Whether `file` holds something other than this session last read
    /// or wrote (another agent, or an editor, changed it since).
    fn changed_since_seen(&self, file: &Path) -> bool {
        let Some(seen) = self.seen.lock().unwrap().get(file).copied() else { return false };
        std::fs::read_to_string(file).map_or(false, |text| content_hash(&text) != seen)
    }

    fn host(&self) -> anyhow::Result<&Mutex<Host>> {
        // A project tool triggers discovery so the handshake and bundled advice
        // are available even when Cargo is unavailable or slow.
        self.host
            .get_or_init(|| project::Project::discover(&self.dir).map(Host::new).map(Mutex::new))
            .as_ref()
            .map_err(|error| anyhow::anyhow!("Project discovery failed: {error:#}"))
    }

    fn root(&self) -> anyhow::Result<PathBuf> {
        if !self.project_host {
            return Ok(self.dir.canonicalize()?);
        }
        Ok(self.host()?.lock().unwrap().project().dir.clone())
    }

    fn host_request(&self, request: Json) -> anyhow::Result<(Json, Option<String>)> {
        self.host()?.lock().unwrap().request(request)
    }

    /// Stock assets are immutable for this session. A native host rebuild
    /// invalidates the project vocabulary.
    fn vocab(&self) -> anyhow::Result<Vocabulary> {
        if !self.project_host {
            let mut cache = self.vocab.lock().unwrap();
            if let Some(v) = cache.as_ref() {
                return Ok(v.clone());
            }
            let path = browser::assets()?.join("vocabulary.json");
            let v = Vocabulary::parse(&std::fs::read_to_string(&path).map_err(|e| anyhow::anyhow!("install {}: {e}", path.display()))?)
                .map_err(anyhow::Error::msg)?;
            anyhow::ensure!(v.crates.get("idea_ui").map(String::as_str) == Some(stock::KIT), "wrong stock vocabulary, expected {}", stock::KIT);
            *cache = Some(v.clone());
            return Ok(v);
        }
        let (json, note) = self.host_request(json!({"op": "vocabulary"}))?;
        let mut cache = self.vocab.lock().unwrap();
        if note.is_some() || cache.is_none() {
            let mut vocab: Vocabulary = serde_json::from_value(json)?;
            vocab.surface = self.host()?.lock().unwrap().project().surface.clone();
            *cache = Some(vocab);
        }
        Ok(cache.clone().expect("set"))
    }

    pub(crate) fn file(&self, path: &str) -> anyhow::Result<PathBuf> {
        let root = self.root()?;
        let file = root.join(path);
        if !self.project_host {
            anyhow::ensure!(
                path.ends_with(".json") && Path::new(path).components().all(|part| matches!(part, std::path::Component::Normal(_))),
                "expected a relative JSON path under --project"
            );
            let mut parent = file.as_path();
            while !parent.exists() {
                parent = parent.parent().ok_or_else(|| anyhow::anyhow!("missing parent"))?;
            }
            anyhow::ensure!(parent.canonicalize()?.starts_with(&root), "path leaves --project");
            if file.exists() {
                anyhow::ensure!(file.metadata()?.len() <= stock::MAX_BYTES as u64, "design exceeds 4 MiB");
            }
        }
        Ok(file)
    }

    fn load(&self, path: &str) -> anyhow::Result<(PathBuf, Model)> {
        let file = self.file(path)?;
        let text = std::fs::read_to_string(&file).map_err(|e| anyhow::anyhow!("read {}: {e}", file.display()))?;
        Ok((file, Model::load(&text).map_err(|e| anyhow::anyhow!("{path}: {e}"))?))
    }

    fn app(&self, path: &str) -> anyhow::Result<Option<App>> {
        let file = self.file(path)?;
        let text = std::fs::read_to_string(&file).map_err(|e| anyhow::anyhow!("read {}: {e}", file.display()))?;
        let raw: Json = serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("{path}: {e}"))?;
        if raw["kind"] == "app" {
            Ok(Some(serde_json::from_value(raw)?))
        } else {
            Ok(None)
        }
    }

    fn screens(&self, app: &App) -> Result<Vec<Model>, String> {
        let mut remaining = stock::MAX_BYTES as u64;
        app.resolve(|path| {
            let route = app.routes.iter().find(|r| r.screen == path).unwrap();
            if !self.project_host {
                let file = self.file(path).map_err(|e| e.to_string())?;
                let len = file.metadata().map_err(|e| format!("route {}: {e}", route.id))?.len();
                remaining = remaining.checked_sub(len).ok_or("app screens exceed 4 MiB")?;
            }
            self.load(path).map(|(_, m)| m).map_err(|e| format!("route {}: {e}", route.id))
        })
    }

    /// The upload the stock page draws for `path`: the model itself, or an
    /// app as `{"app", "screens"}` with each screen keyed by its route's
    /// `screen` path, checked against the installed kit and the app theme.
    /// `design_preview` hands it to headless Chromium and the live preview
    /// (`live.rs`) pushes it to the browser, so both draw the same thing.
    pub(crate) fn stock_source(&self, path: &str, try_legacy: bool) -> anyhow::Result<String> {
        let source = if let Some(app) = self.app(path)? {
            let screens = self.screens(&app).map_err(anyhow::Error::msg)?;
            stock::app_theme(&app, &screens, &self.vocab()?, try_legacy).map_err(anyhow::Error::msg)?;
            let files = app.routes.iter().zip(screens).map(|(r, m)| (&r.screen, m)).collect::<std::collections::BTreeMap<_, _>>();
            json!({"app":app,"screens":files}).to_string()
        } else {
            let model = self.load(path)?.1;
            stock::target(model.format, model.kit.as_deref(), try_legacy).map_err(anyhow::Error::msg)?;
            serde_json::to_string(&model)?
        };
        anyhow::ensure!(source.len() <= stock::MAX_BYTES, "design exceeds 4 MiB");
        Ok(source)
    }

    /// The files [`Self::stock_source`] reads for `path`: the model, and for
    /// an app that parses, each route's screen. A file that is missing or
    /// unreadable is still listed, so its arrival is noticed.
    pub(crate) fn source_files(&self, path: &str) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = self.file(path).into_iter().collect();
        if let Ok(Some(app)) = self.app(path) {
            files.extend(app.routes.iter().filter_map(|r| self.file(&r.screen).ok()));
        }
        files
    }

    /// The JSON root and the stock vocabulary, as a stock-mode service sees
    /// them (the live preview always draws with the stock kit).
    pub(crate) fn stock_root(&self) -> anyhow::Result<PathBuf> {
        self.root()
    }

    pub(crate) fn stock_vocab(&self) -> anyhow::Result<Vocabulary> {
        self.vocab()
    }

    /// A stock-mode service over the same directory: what the live preview
    /// watches with, whatever mode this session runs in.
    pub(crate) fn stock(&self) -> DesignService {
        let mut stock = self.clone();
        if self.project_host {
            stock.project_host = false;
            stock.vocab = Arc::default();
        }
        stock
    }

    /// A stock-mode service whose vocabulary is `vocab` instead of the
    /// installed release's (tests run without packaged assets).
    #[cfg(test)]
    pub(crate) fn with_vocab(dir: PathBuf, vocab: Vocabulary) -> Self {
        let service = Self::new(dir, false);
        *service.vocab.lock().unwrap() = Some(vocab);
        service
    }

    fn checked(&self, root: &Path, model: &Model, vocab: &Vocabulary) -> String {
        if self.project_host {
            return Self::report(root, model, vocab).0;
        }
        let mut lines_out = vec![format!("Stock kit {}. Project signatures and source theme checks deferred.", stock::KIT)];
        match stock::check(model, vocab, true, &Default::default()) {
            Ok(checked) => lines_out.extend(checked.notes),
            Err(e) => lines_out.push(format!("error: {e}")),
        }
        for node in model.tree.walk() {
            if let Some(path) = &node.c {
                if stock::is_project_path(path) {
                    lines_out.push(format!("{}: project component {path}, prop types deferred", node.id));
                }
            }
        }
        for (id, tier) in outside_kit(model, vocab) {
            lines_out.push(format!("{id}: outside kit ({})", tier.as_str()));
        }
        lines_out.push(lines(&design_rules::rules(model, vocab)));
        lines_out.join("\n")
    }

    fn app_report(&self, root: &Path, app: &App, screens: &[Model], vocab: &Vocabulary) -> String {
        if !self.project_host {
            if let Err(e) = stock::app_theme(app, screens, vocab, true) {
                return format!("error: {e}");
            }
        }
        app.routes.iter().zip(screens).map(|(r, m)| format!("{}: {}", r.screen, self.checked(root, m, vocab))).collect::<Vec<_>>().join("\n")
    }

    /// Layers 1–5 and the escape list, as text an agent reads.
    fn report(root: &Path, model: &Model, vocab: &Vocabulary) -> (String, bool) {
        let mut found = check(model, vocab);
        found.extend(design_rules::rules(model, vocab));
        found.extend(Self::theme_only(root, model, vocab));
        if let Some(gap) = project::theme_install_gap(root) {
            found.push(Diagnostic::warning("theme-install", None, None, gap));
        }
        let escapes = outside_kit(model, vocab);
        let errors = found.iter().filter(|d| d.severity == Severity::Error).count();
        let mut out = if found.is_empty() {
            "No errors or warnings.".to_string()
        } else {
            format!("{errors} error(s), {} warning(s):\n{}", found.len() - errors, lines(&found))
        };
        let total = model.tree.walk().len();
        if !escapes.is_empty() {
            let list: Vec<String> = escapes.iter().map(|(id, tier)| format!("{id} ({})", tier.as_str())).collect();
            out += &format!("\n{} of {total} nodes are outside the kit: {}", escapes.len(), list.join(", "));
        }
        (out, errors > 0)
    }

    /// `theme-only` over the code a model's escape nodes reach: its project
    /// component files, sheet files and slot module. Errors under `strict_theme`.
    fn theme_only(root: &Path, model: &Model, vocab: &Vocabulary) -> Vec<Diagnostic> {
        let mut files: Vec<PathBuf> = outside_kit(model, vocab)
            .into_iter()
            .filter_map(|(id, _)| model.tree.find(&id).and_then(|n| n.c.clone()))
            .filter_map(|c| vocab.component(&c).map(|s| PathBuf::from(&s.file)))
            .chain(model.tree.walk().into_iter().filter_map(|n| {
                let design_model::Value::Sheet(path) = n.props.get("style")? else {
                    return None;
                };
                vocab.sheets.get(path).map(|s| PathBuf::from(&s.file))
            }))
            .map(|f| {
                if f.is_absolute() {
                    f
                } else {
                    root.ancestors().map(|a| a.join(&f)).find(|p| p.is_file()).unwrap_or(f)
                }
            })
            .collect();
        let slots = root.join(model.slots_path());
        files.push(slots.clone());
        files.sort();
        files.dedup();
        let mut out = Vec::new();
        for file in files {
            let path = file.strip_prefix(root).unwrap_or(&file).display();
            if file != slots && !file.is_file() {
                continue;
            }
            let result = lint::lint_file(&file, &lint::Config::default())
                .map(|parsed| parsed.map_err(|e| format!("cannot parse slot file: {e}")))
                .unwrap_or_else(|e| Err(format!("cannot read slot file: {e}")));
            let found = match result {
                Ok(found) => found,
                Err(reason) => {
                    if file == slots {
                        out.push(Diagnostic::warning("theme-check-skipped", None, None, format!("{path}: {reason}")));
                    }
                    continue;
                }
            };
            for d in found.into_iter().filter(|d| d.rule == "theme-only") {
                let message = format!("{path}:{}: {}", d.line_start, d.message);
                out.push(if model.strict_theme {
                    Diagnostic::error("theme-only", None, None, message)
                } else {
                    Diagnostic::warning("theme-only", None, None, message)
                });
            }
        }
        out
    }
}

/// A record type in model terms: its parts and what each accepts, its
/// callback, the props that take it, and an example value.
fn describe_record(record: &design_model::vocab::RecordSpec) -> String {
    let parts: Vec<Json> = record
        .parts
        .iter()
        .map(|(name, control)| {
            let field = design_model::FieldSpec {
                name: name.clone(),
                type_name: String::new(),
                control: control.clone(),
                initial: control.zero(),
                default: control.zero(),
                children: false,
            };
            json!({
                "name": name,
                // Bindings and slots go on the prop, never inside a record.
                "accepts": design_model::check::accepts(&field).into_iter().filter(|a| !matches!(*a, "read" | "bind" | "slot")).collect::<Vec<_>>(),
                "default": from_control_value(&control.zero()).to_json(),
            })
        })
        .collect();
    let mut example = serde_json::Map::new();
    example.insert("record".into(), json!(record.path));
    if let Some((name, control)) = record.parts.first() {
        let sample = match control {
            design_model::Control::Text => json!({"text": "Save"}),
            other => from_control_value(&other.zero()).to_json(),
        };
        example.insert(name.clone(), sample);
    }
    let out = json!({
        "record": record.path,
        "parts": parts,
        "callback": "a handler id under a key that is not a part (\"on_press\": {\"handler\": id}) is the record's callback, for a record whose type takes one",
        "left_out": "a part the record leaves out takes its default",
        "used_by": record.used_by,
        "example": example,
    });
    serde_json::to_string_pretty(&out).unwrap()
}

fn lines(found: &[Diagnostic]) -> String {
    found
        .iter()
        .map(|d| {
            let sev = if d.severity == Severity::Error { "error" } else { "warning" };
            let at = match (&d.node, &d.at) {
                (Some(n), Some(a)) => format!(" {n}.{a}"),
                (Some(n), None) => format!(" {n}"),
                (None, Some(a)) => format!(" {a}"),
                (None, None) => String::new(),
            };
            format!("- {sev} [{}]{at}: {}", d.code, d.message)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The host's speller, over the protocol.
struct HostSpeller<'a>(&'a DesignService);

impl design_codegen::Speller for HostSpeller<'_> {
    fn spell(&self, items: &[SpellItem]) -> Result<Vec<Spelled>, String> {
        let (json, _) = self.0.host_request(json!({"op": "spell", "items": items})).map_err(|e| format!("{e:#}"))?;
        serde_json::from_value(json).map_err(|e| e.to_string())
    }
}

#[tool_router]
impl DesignService {
    #[tool(description = "List or read design skills, recipe source and named layout rules. Use kind search with query to find all three.")]
    async fn design_guide(&self, Parameters(req): Parameters<GuideRequest>) -> Result<CallToolResult, McpError> {
        ok(tri!(design_mcp::guide::read(&req.kind, req.name.as_deref(), req.query.as_deref())))
    }

    #[tool(description = "Discover recipe, skill, rule and server_fn entries. What a design model can use, in model terms: components (default: the kit, idea-ui + idea-ui-layout), layouts, tokens or icons. With `name`, one component's props: what values each accepts (text, choice keys, read/bind, handler…), its default, its regions and restyle slots.")]
    async fn vocabulary(&self, Parameters(req): Parameters<VocabularyRequest>) -> Result<CallToolResult, McpError> {
        if let Some(kind @ ("recipe" | "skill" | "rule")) = req.kind.as_deref() {
            return ok(tri!(design_mcp::guide::read(kind, req.name.as_deref(), req.filter.as_deref())));
        }
        if req.kind.as_deref() == Some("primitive") {
            return ok(design_model::PRIMITIVES.join(", ") + " (opt in with primitives. view and scroll_view take children, text takes content, image takes src and alt, icon takes data. style accepts {\"sheet\": path})");
        }
        let vocab = tri!(self.vocab());
        let filter = req.filter.unwrap_or_default().to_lowercase();
        let kind = req.kind.as_deref().unwrap_or("component");
        match kind {
            "server_fn" => {
                let entries:Vec<_>=vocab.server_fns.iter().filter(|(path,_)| path.to_lowercase().contains(&filter) &&
                    req.name.as_ref().is_none_or(|name|name==*path))
                    .map(|(path,f)|json!({"path":path,"args":f.args,"collection":f.collection})).collect();
                if entries.is_empty() && req.name.is_some() {return fail("unknown server function");}
                return ok(json!(entries).to_string());
            }
            "sheet" => {
                return ok(vocab
                    .sheets
                    .iter()
                    .filter(|(path, _)| path.to_lowercase().contains(&filter))
                    .map(|(path, s)| format!("{path} ({})", s.vocabulary))
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "token" => {
                let list: Vec<String> = vocab
                    .tokens
                    .iter()
                    .filter(|t| t.path.to_lowercase().contains(&filter))
                    .filter(|t| req.name.as_ref().is_none_or(|n| &t.path == n))
                    .map(|t| format!("{} ({})", t.path, t.value_type))
                    .collect();
                return ok(list.join("\n"));
            }
            "icon" => {
                let list: Vec<&str> = vocab.icons.iter().map(|i| i.path.as_str()).filter(|p| p.contains(&filter)).take(200).collect();
                return ok(if list.is_empty() { "No icon sets in this project's catalog.".to_string() } else { list.join("\n") });
            }
            "component" | "layout" => {}
            other => return fail(format!("unknown kind `{other}`: component, layout, primitive, sheet, token or icon")),
        }
        if let Some(name) = &req.name {
            let Some(c) = vocab.component(name) else {
                if let Some(record) = vocab.record(name) {
                    return ok(describe_record(&record));
                }
                return fail(format!("no component `{name}`; did you mean {}?", vocab.suggest(name).join(" or ")));
            };
            let mut props = Vec::new();
            let mut regions = Vec::new();
            for f in &c.fields {
                if f.control.is_region() {
                    let optional = matches!(f.control, design_model::Control::Optional { .. });
                    regions.push(json!({"name": f.name, "optional": optional}));
                    continue;
                }
                if f.children {
                    continue;
                }
                let (binding, carries) = binding_of(&f.type_name);
                let binding = match binding {
                    Binding::TwoWay if c.edits_through(&f.name).is_some() => {
                        "bind (two-way state: the generated code writes the state from `on_change`; set `on_change` only for work beyond that, and it runs after the write)"
                    }
                    Binding::TwoWay => "bind (two-way state)",
                    Binding::Read => "read (follows state)",
                    Binding::Reactive => "value or read",
                    Binding::Plain => "value",
                };
                let choices = match &f.control {
                    design_model::Control::Choice(k) => Some(k.clone()),
                    design_model::Control::Optional { inner, .. } => match &**inner {
                        design_model::Control::Choice(k) => Some(k.clone()),
                        _ => None,
                    },
                    _ => None,
                };
                let mut p = json!({
                    "name": f.name,
                    "accepts": design_model::check::accepts(f),
                    "binding": binding,
                    "carries": carries,
                    "default": from_control_value(&f.default).to_json(),
                });
                if let Some(choices) = choices {
                    p["choices"] = json!(choices);
                }
                if let design_model::Control::List { item } = &f.control {
                    if let design_model::Control::Group(parts) = &**item {
                        p["record_parts"] = json!(parts.iter().map(|(n, _)| n).collect::<Vec<_>>());
                    }
                }
                if let Some(record) = design_model::vocab::record_name(&f.type_name).and_then(|n| vocab.record(&n)) {
                    p["record"] = json!(format!("{} (vocabulary with this name shows its parts)", record.path));
                }
                props.push(p);
            }
            let out = json!({
                "component": c.path,
                "tier": c.tier,
                "doc": c.doc.lines().take(6).collect::<Vec<_>>().join("\n"),
                "props": props,
                "regions": regions,
                "children": c.children_field().is_some(),
                "restyle_slots": c.styles.as_ref().map(|s| s.slots.iter().map(|s| s.name.clone()).collect::<Vec<_>>()),
            });
            return ok(serde_json::to_string_pretty(&out).unwrap());
        }
        let tiers: Vec<Tier> = match req.palette {
            Some(p) => p.iter().filter_map(|t| serde_json::from_value(json!(t)).ok()).collect(),
            None => vec![Tier::Kit],
        };
        let list: Vec<String> = vocab
            .components
            .iter()
            .filter(|c| tiers.contains(&c.tier))
            .filter(|c| kind != "layout" || c.path.starts_with("idea_ui_layout::"))
            .filter(|c| c.path.to_lowercase().contains(&filter))
            .map(|c| format!("{}: {}", c.path, c.doc.lines().next().unwrap_or("")))
            .collect();
        ok(list.join("\n"))
    }

    #[tool(
        description = "Pass from with a recipe slug or a model .json path to start from it. Start an app with routes or a new model on a kit layout: a Page with a PageHeader and a content, table, blank, split_nav, split_detail, inspector or flow body, written to design/<name>.json."
    )]
    async fn design_new(&self, Parameters(req): Parameters<NewRequest>) -> Result<CallToolResult, McpError> {
        let path = req.path.unwrap_or_else(|| format!("design/{}.json", snake_case(&req.name)));
        let root = tri!(self.root());
        let file = tri!(self.file(&path));
        if file.exists() {
            return fail(format!("{path} already exists"));
        }
        if let Some(from) = &req.from {
            if from.ends_with(".json") {
                tri!(self.file(from));
                if !self.project_host {
                    if let Some(app) = tri!(self.app(from)) {
                        let screens = tri!(self.screens(&app));
                        let vocab = tri!(self.vocab());
                        tri!(stock::app_theme(&app, &screens, &vocab, false));
                    }
                }
            }
            let files = tri!(design_mcp::starters::create(&root, from, &req.name, &path));
            for dest in files.keys() {
                tri!(self.file(dest));
            }
            if !self.project_host && from.ends_with(".json") {
                let copy: Json = tri!(serde_json::from_str(&files[&path]));
                if copy["kind"] != "app" {
                    let model = tri!(Model::load(&files[&path]));
                    tri!(stock::check(&model, &tri!(self.vocab()), false, &Default::default()));
                }
            }
            for (dest, body) in &files {
                let output = root.join(dest);
                tri!(std::fs::create_dir_all(output.parent().unwrap()));
                use std::io::Write;
                tri!(tri!(std::fs::File::create_new(&output)).write_all(body.as_bytes()));
                self.saw(&output, body);
            }
            let note = match from.as_str() {
                "brand_module" => " Edit the inline theme and mirror it in brand.rs for export. See design_guide recipe brand_module.",
                "collection_states" => " Fill each load_customers slot for the corresponding demo route.",
                _ => "",
            };
            return ok(format!("Wrote {}.{note}\n{}{}", files.keys().cloned().collect::<Vec<_>>().join(", "), files[&path], self.preview_line(&path)));
        }
        if req.kind.as_deref() == Some("app") {
            let app: App = tri!(serde_json::from_value(
                json!({"format":design_model::FORMAT,"kit":stock::KIT,"kind":"app","name":req.name,"navigator":req.navigator.as_deref().unwrap_or("swap"),"routes":req.routes})
            ));
            let screens = tri!(self.screens(&app));
            if !self.project_host {
                tri!(stock::app_theme(&app, &screens, &tri!(self.vocab()), false));
            }
            tri!(std::fs::create_dir_all(file.parent().unwrap()));
            tri!(std::fs::write(&file, app.save()));
            self.saw(&file, &app.save());
            return ok(format!("Wrote {path}.\n{}{}", app.save(), self.preview_line(&path)));
        }
        let kind = match req.kind.as_deref().unwrap_or("screen") {
            "screen" => ModelKind::Screen,
            "component" => ModelKind::Component,
            other => return fail(format!("unknown kind `{other}`: screen, component or app")),
        };
        let layout = tri!(Layout::parse(req.layout.as_deref().unwrap_or("content")));
        let model = tri!(scaffold(kind, &req.name, layout));
        tri!(std::fs::create_dir_all(file.parent().unwrap()));
        tri!(std::fs::write(&file, model.save()));
        self.saw(&file, &model.save());
        let regions = match layout {
            Layout::SplitNav | Layout::SplitDetail | Layout::Inspector => "split (SplitView), first and second (Stacks)",
            Layout::Flow => "flow (Flow), body and actions (Stacks)",
            _ => "body (Stack; insert sections here)",
        };
        ok(format!("Wrote {path}. Node ids: page (Page), header (PageHeader), {regions}.\n\n{}{}", model.save(), self.preview_line(&path)))
    }

    #[tool(description = "The project's images. op list: every image under assets/ (uploaded in the live preview's Images panel, or copied in) with its path (/assets/<name>, what an Image's or image primitive's src takes), pixel size, bytes, format and the nodes that already use it. A src may also be any https:// address.")]
    async fn design_asset(&self, Parameters(req): Parameters<AssetRequest>) -> Result<CallToolResult, McpError> {
        if req.op != "list" {
            return fail(format!("unknown op {:?}: design_asset takes op list", req.op));
        }
        let root = tri!(self.root());
        let assets = design_mcp::assets::list(&root, &crate::live::design_files(&root));
        let hint = if assets.is_empty() {
            "No images under assets/ yet. The person can drop one on the live preview's Images panel; any https:// address works as a src too."
        } else {
            "Set an Image's src (or an image primitive's src) to a path, as {\"text\": \"/assets/<name>\"}."
        };
        ok(format!("{}\n{hint}", serde_json::to_string_pretty(&json!({"assets": assets})).unwrap()))
    }

    #[tool(description = "Read a model, or one node's subtree, with its ids.")]
    async fn design_get(&self, Parameters(req): Parameters<GetRequest>) -> Result<CallToolResult, McpError> {
        let file = tri!(self.file(&req.path));
        if let Ok(text) = std::fs::read_to_string(&file) {
            self.saw(&file, &text);
        }
        let preview = self.preview_line(&req.path);
        if let Some(app) = tri!(self.app(&req.path)) {
            if req.node.is_some() {
                return ok(serde_json::to_string_pretty(tri!(app.route(req.node.as_deref()))).unwrap() + &preview);
            }
            return ok(app.save() + &preview);
        }
        let (_, model) = tri!(self.load(&req.path));
        match req.node {
            Some(id) => match model.tree.find(&id) {
                Some(n) => ok(serde_json::to_string_pretty(n).unwrap() + &preview),
                None => fail(format!("no node `{id}`")),
            },
            None => ok(model.save() + &preview),
        }
    }

    #[tool(
        description = "Use set_file for kit, theme, project_components or app routes, navigator and name. Set resources via set_file with [{id,query,fetch,preview,blank,failed_title,retry_label,no_match}]. Bind ListStates with node.resource and iterate its id in regions.rows using key self. Use vocabulary server_fn paths for fetch or a handler action {call, args: {name: value}, busy: bool_state, error: string_state, refresh?: resource}. Screen handlers may navigate by route id or back. Edit a model with ops (all or none) and save it; returns the check result. Values: {\"text\"}, {\"bool\"}, {\"number\"}, {\"choice\": key}, {\"some\"}, {\"none\": true}, {\"list\": […]}, {\"record\": type, part: value…}, {\"token\": path}, {\"icon\": set::name}, {\"read\": state}, {\"bind\": state}, {\"handler\": id}, {\"slot\": fn}. Nodes: {\"id\", \"c\": component path, \"props\", \"regions\": {name: node}, \"children\": […]}, or {\"id\", \"if\": {\"read\": s}, \"children\", \"else\"}, {\"id\", \"for\": list_state, \"as\", \"key\", \"children\"}, {\"id\", \"code\": slot}. Handlers: {\"id\", \"do\": [{\"set\": state, \"to\": value}, {\"toggle\": state}, {\"toast\": message}]} or {\"id\", \"slot\": fn}."
    )]
    async fn design_edit(&self, Parameters(req): Parameters<EditRequest>) -> Result<CallToolResult, McpError> {
        const EXAMPLE: &str = r#""ops":[{"op":"remove","id":"s1"}]"#;
        let Json::Array(batch) = req.ops else {
            return fail(format!("ops must be an array of objects. Remove quotes around the array. Example: {EXAMPLE}"));
        };
        if let Some(i) = batch.iter().position(|o| !o.is_object()) {
            return fail(format!("ops[{i}] must be an object. Remove quotes around the entry. Example: {EXAMPLE}"));
        }
        let root = tri!(self.root());
        let changed = if self.changed_since_seen(&tri!(self.file(&req.path))) { CHANGED_ON_DISK } else { "" };
        if let Some(app) = tri!(self.app(&req.path)) {
            let next = tri!(app.edit(batch));
            let screens = tri!(self.screens(&next));
            let vocab = tri!(self.vocab());
            if !self.project_host && (app.kit != next.kit || app.format != next.format) {
                tri!(stock::app_theme(&next, &screens, &vocab, false));
                for screen in &screens {
                    tri!(stock::check(screen, &vocab, false, &Default::default()));
                }
            }
            let file = tri!(self.file(&req.path));
            tri!(std::fs::write(&file, next.save()));
            self.saw(&file, &next.save());
            return ok(format!("{changed}{}{}", self.app_report(&root, &next, &screens, &vocab), self.preview_line(&req.path)));
        }
        let (file, model) = tri!(self.load(&req.path));
        let mut ops = Vec::new();
        for (i, raw) in batch.into_iter().enumerate() {
            match serde_json::from_value::<Op>(raw.clone()) {
                Ok(op) => ops.push(op),
                Err(e) => return fail(format!("op {i}: {}", design_model::op_parse_error(&raw, &e))),
            }
        }
        let next = match apply(&model, &ops) {
            Ok(m) => m,
            Err((i, e)) => return fail(format!("op {i} failed, nothing applied: {e}")),
        };
        let vocab = tri!(self.vocab());
        // An explicit upgrade promises that this release can open the file.
        // Ordinary edits may still save intermediate work with diagnostics.
        if !self.project_host && (model.kit != next.kit || model.format != next.format) {
            tri!(stock::check(&next, &vocab, false, &Default::default()));
        }
        tri!(std::fs::write(&file, next.save()));
        self.saw(&file, &next.save());
        let report = self.checked(&root, &next, &vocab);
        ok(format!("{changed}Applied {} op(s).\n{report}{}", ops.len(), self.preview_line(&req.path)))
    }

    #[tool(description = "Check a model: errors (won't generate: unknown props, wrong values, bad bindings, off-theme restyles), warnings (the kit's RULES.md rules and house rules, by name), theme-only findings in escape code, skipped slot checks, and the nodes outside the kit.")]
    async fn design_check(&self, Parameters(req): Parameters<PathRequest>) -> Result<CallToolResult, McpError> {
        let root = tri!(self.root());
        if let Some(app) = tri!(self.app(&req.path)) {
            return ok(self.app_report(&root, &app, &tri!(self.screens(&app)), &tri!(self.vocab())) + &self.preview_line(&req.path));
        }
        let (_, model) = tri!(self.load(&req.path));
        let vocab = tri!(self.vocab());
        let report = self.checked(&root, &model, &vocab);
        ok(report + &self.preview_line(&req.path))
    }

    #[tool(description = "Preview with the stock kit in Chromium (or native with --project-host) at phone and desktop width: an outline of which nodes' text rendered, notes on what only runs in the app, and a PNG per width, for you to read. theme=probe lists escape nodes whose look didn't follow the theme. The person watches the live preview URL instead.")]
    async fn design_preview(&self, Parameters(req): Parameters<PreviewRequest>) -> Result<CallToolResult, McpError> {
        if !self.project_host {
            let source = tri!(self.stock_source(&req.path, req.try_legacy.unwrap_or(false)));
            let probe = req.theme.as_deref() == Some("probe");
            let request = json!({"source":source,"route":req.route,"state":req.state.unwrap_or(json!({})),"probe":probe,"try_legacy":req.try_legacy.unwrap_or(false)});
            let mut content = Vec::new();
            let mut text = String::new();
            let mut browser = self.browser.lock().unwrap();
            if browser.is_none() {
                *browser = Some(tri!(Browser::launch(self.stock_root().ok())));
            }
            for w in req.widths.unwrap_or_else(|| vec![390., 1280.]) {
                let (outline, image) = match browser.as_mut().unwrap().render(&request, w as u32, !probe && req.image.unwrap_or(true)) {
                    Ok(data) => data,
                    Err(e) => {
                        *browser = None;
                        return fail(format!("{e:#}"));
                    }
                };
                text += &format!("== {w}px\n{outline}\n");
                if let Some(png) = image {
                    content.push(Content::image(png, "image/png"));
                }
            }
            text += self.preview_line(&req.path).trim_start();
            content.insert(0, Content::text(text));
            return Ok(CallToolResult::success(content));
        }
        let (model, frame) = if let Some(app) = tri!(self.app(&req.path)) {
            let r = tri!(app.route(req.route.as_deref()));
            let active = r.id.clone();
            let screens = tri!(self.screens(&app));
            let idx = app.routes.iter().position(|r| r.id == active).unwrap();
            (screens[idx].clone(), Some((app, active)))
        } else {
            (tri!(self.load(&req.path)).1, None)
        };
        let widths = req.widths.unwrap_or_else(|| vec![390.0, 1280.0]);
        let mut content = Vec::new();
        let mut text = String::new();
        let model_json: Json = serde_json::from_str(&model.save()).expect("a model is JSON");
        if req.theme.as_deref() == Some("probe") {
            for w in &widths {
                let (report, _) = tri!(self.host_request(json!({"op": "probe", "model": model_json, "width": w})));
                text += &format!("Probe at {w}: {}\n", serde_json::to_string_pretty(&report).unwrap());
            }
            return ok(text);
        }
        if let Some(gap) = project::theme_install_gap(&tri!(self.root())) {
            text += &format!("warning [theme-install]: {gap}\n");
        }
        let preview_dir = tri!(self.host()).lock().unwrap().project().preview_dir();
        let _ = std::fs::create_dir_all(&preview_dir);
        for w in widths {
            let request = json!({"width": w, "height": 900.0, "theme": "app", "state": req.state.clone().unwrap_or(json!({}))});
            let (rendered, note) =
                tri!(self.host_request(json!({"op": "render", "frame": frame, "model": model_json, "request": request})));
            if let Some(note) = note {
                text += &format!("{note}\n");
            }
            let outline: Vec<design_model_outline::Entry> = serde_json::from_value(rendered["outline"].clone()).unwrap_or_default();
            text += &format!("== {w}px\n{}", design_model_outline::text(&outline));
            for n in rendered["notes"].as_array().into_iter().flatten() {
                text += &format!("note: {}\n", n.as_str().unwrap_or_default());
            }
            if req.image.unwrap_or(true) {
                let html = preview_dir.join(format!("{}-{w}.html", snake_case(&model.name)));
                let png = html.with_extension("png");
                let _ = std::fs::write(&html, rendered["document"].as_str().unwrap_or_default());
                match screenshot(&html, &png, w as u32, 900) {
                    Ok(bytes) => {
                        text += &format!("image: {}\n", png.display());
                        content.push(Content::image(base64::engine::general_purpose::STANDARD.encode(bytes), "image/png"));
                    }
                    Err(e) => text += &format!("no image: {e}\n"),
                }
            }
        }
        text += self.preview_line(&req.path).trim_start();
        content.insert(0, Content::text(text));
        Ok(CallToolResult::success(content))
    }

    #[tool(description = "Generate the model's #[component] + ui! module (and, the first time, its slot stub: the hand-written functions it calls). write=true writes them into the crate; check=true then runs cargo check and returns its errors.")]
    async fn design_generate(&self, Parameters(req): Parameters<GenerateRequest>) -> Result<CallToolResult, McpError> {
        // Export always uses the real project vocabulary and source checks.
        let mut project = self.clone();
        project.project_host = true;
        if !self.project_host {
            project.vocab = Arc::default();
        }
        let root = tri!(project.root());
        let vocab = tri!(project.vocab());
        let app = tri!(project.app(&req.path));
        let screens = match &app {
            Some(app) => tri!(project.screens(app)),
            None => vec![tri!(project.load(&req.path)).1],
        };
        let mut outputs = Vec::new();
        for (i, model) in screens.iter().enumerate() {
            let path = app.as_ref().map_or(&req.path, |a| &a.routes[i].screen);
            let (report, errors) = Self::report(&root, model, &vocab);
            if errors {
                return fail(format!("{path}: {report}"));
            }
            outputs.push(tri!(design_codegen::generate(model, &vocab, &HostSpeller(self), path)));
        }
        if let Some(app) = app {
            outputs.push(design_codegen::Output {
                module: design_codegen::generate_app(&app, &screens, &vocab, &req.path),
                module_path: format!("src/design/{}.rs", snake_case(&app.name)),
                slots_path: String::new(),
                slots_stub: String::new(),
                slot_fns: vec![],
            });
        }
        let mut text = String::new();
        for out in outputs {
            if !req.write.unwrap_or(false) {
                text += &format!("// {}\n{}\n", out.module_path, out.module);
                if !out.slots_path.is_empty() {
                    text += &format!("// {} (written once, then yours)\n{}", out.slots_path, out.slots_stub);
                }
                continue;
            }
            let module_file = root.join(&out.module_path);
            let slots_file = root.join(&out.slots_path);
            tri!(std::fs::create_dir_all(module_file.parent().expect("a file in a directory")));
            tri!(std::fs::write(&module_file, &out.module));
            text += &format!("Wrote {}.\n", out.module_path);
            if out.slots_path.is_empty() {
                text += &register_modules(&root, &module_file, None);
                continue;
            }
            match std::fs::read_to_string(&slots_file) {
                Ok(existing) => {
                    let missing: Vec<&design_codegen::SlotFn> = out
                        .slot_fns
                        .iter()
                        .filter(|s| !existing.contains(&format!("fn {}(", s.item)))
                        .collect();
                    if !missing.is_empty() {
                        text += &format!("{} is missing these slot functions; add them:\n", out.slots_path);
                        for s in missing {
                            text += &format!("{}\n", s.stub);
                        }
                    }
                }
                Err(_) => {
                    tri!(std::fs::write(&slots_file, &out.slots_stub));
                    text += &format!("Wrote the slot stub {}: fill in each todo!() (it is yours from now on).\n", out.slots_path);
                }
            }
            text += &register_modules(&root, &module_file, Some(&slots_file));
        }
        if !req.write.unwrap_or(false) {
            return ok(text);
        }
        if let Some(gap) = project::theme_install_gap(&root) {
            text += &format!("{gap}\n");
        }
        if req.check.unwrap_or(false) {
            let package = tri!(self.host()).lock().unwrap().project().package.clone();
            let out = tri!(project::cargo_in(&root).args(["check", "--message-format", "short", "-p", &package]).output());
            let stderr = String::from_utf8_lossy(&out.stderr);
            let errors: Vec<&str> = stderr.lines().filter(|l| l.contains("error")).take(40).collect();
            text += &if out.status.success() { "cargo check: ok.\n".to_string() } else { format!("cargo check failed:\n{}\n", errors.join("\n")) };
        }
        ok(text)
    }
}

/// Make sure the crate declares the generated modules: `src/design/mod.rs`
/// lists each, and `src/lib.rs` needs `pub mod design;` (said, not edited:
/// the crate root is the developer's).
fn register_modules(root: &Path, module: &Path, slots: Option<&Path>) -> String {
    let Some(dir) = module.parent() else { return String::new() };
    let mod_rs = dir.join("mod.rs");
    let mut text = std::fs::read_to_string(&mod_rs).unwrap_or_else(|_| {
        "//! Screens designed as models (`design/*.json`). Each module is generated\n//! by design-mcp; each `*_slots` module is the hand-written half.\n\n".to_string()
    });
    let mut added = Vec::new();
    for file in std::iter::once(module).chain(slots) {
        let Some(stem) = file.file_stem().and_then(|s| s.to_str()) else { continue };
        let line = format!("pub mod {stem};");
        if !text.contains(&line) {
            text += &format!("{line}\n");
            added.push(stem.to_string());
        }
    }
    let mut out = String::new();
    if !added.is_empty() && std::fs::write(&mod_rs, &text).is_ok() {
        out += &format!("Declared {} in {}.\n", added.join(", "), mod_rs.strip_prefix(root).unwrap_or(&mod_rs).display());
    }
    let lib = std::fs::read_to_string(root.join("src/lib.rs")).unwrap_or_default();
    if !lib.contains("mod design") {
        out += "Add `pub mod design;` to src/lib.rs so the crate compiles the generated module.\n";
    }
    out
}

/// The narrowest window headless Chrome lays a page out at; anything
/// narrower is laid out at this width and cropped.
const MIN_WINDOW_WIDTH: u32 = 600;

/// A PNG of `html` at `width`×`height`, by a headless Chrome. The page is
/// loaded in a frame exactly `width` wide (so its media queries and
/// viewport units see the real width) inside a window at least
/// [`MIN_WINDOW_WIDTH`] wide, and the shot is cropped to the frame.
fn screenshot(html: &Path, png: &Path, width: u32, height: u32) -> anyhow::Result<Vec<u8>> {
    let browser = std::env::var("IDEALYST_BROWSER").ok().map(PathBuf::from).into_iter().chain(
        ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser", "/usr/bin/google-chrome"]
            .into_iter()
            .map(PathBuf::from),
    );
    let browser = browser.into_iter().find(|b| b.is_file()).ok_or_else(|| anyhow::anyhow!("no headless browser (set IDEALYST_BROWSER)"))?;
    let frame = html.with_extension("frame.html");
    let src = html.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    std::fs::write(
        &frame,
        format!("<!DOCTYPE html><html><body style=\"margin:0\"><iframe src=\"{src}\" style=\"border:0;display:block;width:{width}px;height:{height}px\"></iframe></body></html>"),
    )?;
    let _ = std::fs::remove_file(png);
    let status = std::process::Command::new(browser)
        .args(["--headless=new", "--disable-gpu", "--hide-scrollbars", "--no-first-run", "--no-sandbox", "--allow-file-access-from-files"])
        .arg(format!("--window-size={},{height}", width.max(MIN_WINDOW_WIDTH)))
        .arg(format!("--screenshot={}", png.display()))
        .arg(format!("file://{}", frame.display()))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if !status.success() || !png.is_file() {
        anyhow::bail!("the browser made no screenshot");
    }
    let bytes = crop(&std::fs::read(png)?, width, height)?;
    std::fs::write(png, &bytes)?;
    Ok(bytes)
}

/// The top-left `width`×`height` of a PNG.
fn crop(bytes: &[u8], width: u32, height: u32) -> anyhow::Result<Vec<u8>> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or_else(|| anyhow::anyhow!("PNG too large"))?];
    let info = reader.next_frame(&mut buf)?;
    let channels = info.color_type.samples();
    let (w, h) = (width.min(info.width), height.min(info.height));
    let mut out = Vec::with_capacity((w * h) as usize * channels);
    for row in 0..h as usize {
        let start = row * info.line_size;
        out.extend_from_slice(&buf[start..start + w as usize * channels]);
    }
    let mut png_out = Vec::new();
    let mut encoder = png::Encoder::new(&mut png_out, w, h);
    encoder.set_color(info.color_type);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&out)?;
    Ok(png_out)
}

/// The host's outline, read back for display (the host owns the type; the
/// server only prints it).
mod design_model_outline {
    #[derive(serde::Deserialize, Default)]
    pub struct Entry {
        pub depth: usize,
        pub id: String,
        pub what: String,
        pub texts: Vec<String>,
        pub shown: Option<bool>,
    }

    pub fn text(outline: &[Entry]) -> String {
        let mut s = String::new();
        for e in outline {
            let texts = if e.texts.is_empty() { String::new() } else { format!(" {:?}", e.texts) };
            let mark = if e.shown == Some(false) { "  (not shown)" } else { "" };
            s += &format!("{}{} {}{texts}{mark}\n", "  ".repeat(e.depth), e.id, e.what);
        }
        s
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for DesignService {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::from_build_env())
            .with_instructions(INSTRUCTIONS.to_string())
    }
}

const INSTRUCTIONS: &str = "design-mcp: design idealyst screens and apps as data, then generate their code.\n\
Use design_guide to search skills, recipes and layout rules. Use kind app to connect screens by route id with swap or stack. Each route has id, label, path and screen (file). Use navigate with a route id or back. A screen model (design/<name>.json) is a tree of idea-ui and idea-ui-layout components with stable node ids, \
in the framework's own vocabulary; it holds no Rust and no raw colours or sizes, so a screen built from \
it stays on the app's theme. Workflow: design_new (pick a layout) → vocabulary (props of a component) → \
design_edit (ops) → design_check → design_preview (stock kit in Chromium, --project-host for native project previews) → design_generate \
(write=true, check=true), then fill in the slot functions it names. Results that write or show a model end with \
`Preview: <url>`: the project's live preview, phone and desktop side by side, redrawn on every change and \
following the file just written; give the person that URL once. Logic the model can't hold (a \
validation, a save) is a slot: a named hand-written function taking the screen's `&State`. A code \
node's slot is a `#[component]` instead (slot `note_list` → `#[component] pub fn NoteList(#[prop(required)] \
state: State) -> Element`, built with `ui!`), which the generated module imports and calls in its `ui!` as `NoteList(state = \
state)`; keep that shape, since a plain `fn(&State) -> Element` trips `idealyst lint`. Opt into primitives for lowercase nodes styled with {\"sheet\": path}. Project components \
and code nodes are off until the model's palette lists \"project\" / \"code\". Images: an Image's (or image primitive's) src is a project \
image, /assets/<name> (design_asset list shows those the person uploaded in the preview, with their sizes), or any https:// address.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_theme_blocks_a_referenced_fixed_sheet() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixture");
        let mut model = Model::load(&std::fs::read_to_string(root.join("design/tile.screen.json")).unwrap()).unwrap();
        let mut vocab = Vocabulary::default();
        model.output = Some("src/design/settings_screen.rs".into());
        let key = "crate::fixed_tile::FixedTile";
        vocab.sheets.insert(
            key.into(),
            design_model::vocab::SheetSpec {
                module_path: "design_fixture::fixed_tile".into(),
                name: "FixedTile".into(),
                vocabulary: "IdeaThemeRef".into(),
                file: "src/fixed_tile.rs".into(),
            },
        );
        assert!(DesignService::theme_only(&root, &model, &vocab).is_empty());
        model.tree.props.insert("style".into(), design_model::Value::Sheet(key.into()));
        let found = DesignService::theme_only(&root, &model, &vocab);
        assert_eq!(found[0].severity, Severity::Warning);
        assert!(found[0].message.contains("fixed_tile.rs"));
        model.strict_theme = true;
        assert!(design_model::has_errors(&DesignService::theme_only(&root, &model, &vocab)));
    }

    #[test]
    fn regression_design_check_flags_hex_and_px_in_filled_slots() {
        let root = std::env::temp_dir().join(format!("design-mcp-slot-lint-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut model = Model::load(r#"{
            "format":1, "kind":"screen", "name":"SlotScreen", "palette":["kit","code"],
            "output":"slot_screen.rs", "tree":{"id":"chart","code":"chart"}
        }"#).unwrap();
        let vocab = Vocabulary::default();
        let slots = root.join(model.slots_path());
        let missing = DesignService::report(&root, &model, &vocab);
        std::fs::write(&slots, r##"
#[component]
pub fn Chart() -> Element {
    ui! {
        view(style = StyleRules {
            background: Some(Color::from("#ff6a00").into()),
            padding: Some(Length::Px(12.0).into()),
            min_width: Some(Length::Px(breakpoints().md_min).into()),
            margin: Some(Length::Px(breakpoints().md_min).into()),
            ..Default::default()
        })
    }
}
"##).unwrap();
        let warnings = DesignService::report(&root, &model, &vocab);
        model.strict_theme = true;
        let errors = DesignService::report(&root, &model, &vocab);
        std::fs::write(&slots, "fn {").unwrap();
        let unparseable = DesignService::report(&root, &model, &vocab);
        std::fs::remove_dir_all(root).unwrap();

        assert_eq!(warnings.0.matches("warning [theme-only]").count(), 2, "{}", warnings.0);
        assert!(warnings.0.contains("hard-coded colour") && warnings.0.contains("hard-coded size on `padding`"), "{}", warnings.0);
        assert!(warnings.0.contains("slot_screen_slots.rs:"));
        assert!(!warnings.1, "{}", warnings.0);
        assert_eq!(errors.0.matches("error [theme-only]").count(), 2, "{}", errors.0);
        assert!(errors.1, "{}", errors.0);
        for skipped in [missing, unparseable] {
            assert!(skipped.0.contains("warning [theme-check-skipped]") && skipped.0.contains("slot_screen_slots.rs"), "{}", skipped.0);
            assert!(!skipped.1, "{}", skipped.0);
        }
    }

    #[test]
    fn edit_notes_a_file_changed_on_disk_since_this_session_saw_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.screen.json");
        let service = DesignService::new(dir.path().to_owned(), false);
        std::fs::write(&file, "one").unwrap();
        assert!(!service.changed_since_seen(&file), "a file never read is not flagged");
        service.saw(&file, "one");
        assert!(!service.changed_since_seen(&file));
        std::fs::write(&file, "two").unwrap();
        assert!(service.changed_since_seen(&file), "another writer changed it");
        service.saw(&file, "two");
        assert!(!service.changed_since_seen(&file));
    }

    /// `vocabulary` answered "no component" for `idea_ui_layout::Action`,
    /// so an agent had no way to learn the record's parts in model terms.
    #[test]
    fn regression_vocabulary_describes_a_record_in_model_terms() {
        let record = design_model::vocab::RecordSpec {
            path: "idea_ui_layout::Action".into(),
            parts: vec![("label".into(), design_model::Control::Text), ("primary".into(), design_model::Control::Bool)],
            used_by: vec!["idea_ui_layout::PageHeader.actions".into()],
        };
        let out: Json = serde_json::from_str(&describe_record(&record)).unwrap();
        assert_eq!(out["record"], "idea_ui_layout::Action");
        assert_eq!(out["parts"][0]["name"], "label");
        assert_eq!(out["parts"][0]["accepts"], json!(["text"]));
        assert_eq!(out["parts"][1]["accepts"], json!(["bool"]));
        assert_eq!(out["used_by"], json!(["idea_ui_layout::PageHeader.actions"]));
        assert_eq!(out["example"], json!({"record": "idea_ui_layout::Action", "label": {"text": "Save"}}));
        assert!(out["callback"].as_str().unwrap().contains("handler"));
    }
}
